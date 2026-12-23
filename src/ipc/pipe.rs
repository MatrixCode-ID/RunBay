//! The per-user named pipe `\\.\pipe\RunBay-<user SID>`, restricted to the current user.

use std::ffi::c_void;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED,
    ERROR_TIMEOUT, GENERIC_READ, GENERIC_WRITE, HANDLE, HLOCAL, LocalFree, WAIT_OBJECT_0,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    TokenUser,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE,
    OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, WaitNamedPipeW,
};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, OpenProcessToken, WaitForSingleObject,
};
use windows::core::{HSTRING, PCWSTR, PWSTR};

/// Duplex pipe handle using independent overlapped operations, so a blocked read never
/// prevents a response or progress notification from being written on another thread.
pub struct PipeFile(File, Option<Instant>);

impl PipeFile {
    /// Duplicates ownership of this connection for an independent reader or writer.
    pub fn try_clone(&self) -> io::Result<Self> {
        self.0.try_clone().map(|file| Self(file, self.1))
    }

    pub(crate) fn set_deadline(&mut self, deadline: Option<Instant>) {
        self.1 = deadline;
    }
}

fn overlapped(
    handle: HANDLE,
    deadline: Option<Instant>,
    operation: impl FnOnce(*mut OVERLAPPED, *mut u32) -> windows::core::Result<()>,
) -> windows::core::Result<u32> {
    // SAFETY: event, OVERLAPPED, and buffers stay alive until completion. Each operation
    // has its own event, even when the file handle is duplicated for duplex use.
    unsafe {
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Err(ERROR_TIMEOUT.to_hresult().into());
        }
        let event = CreateEventW(None, true, false, None)?;
        let mut state = OVERLAPPED {
            hEvent: event,
            ..Default::default()
        };
        let mut count = 0;
        let result = match operation(&mut state, &mut count) {
            Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {
                if let Some(deadline) = deadline
                    && WaitForSingleObject(event, remaining_ms(deadline)) != WAIT_OBJECT_0
                {
                    let _ = CancelIoEx(handle, Some(&state));
                    // Cancellation is asynchronous. Drain the operation before freeing its buffer.
                    let _ = GetOverlappedResult(handle, &state, &mut count, true);
                    Err(ERROR_TIMEOUT.to_hresult().into())
                } else {
                    GetOverlappedResult(handle, &state, &mut count, true)
                }
            }
            result => result,
        };
        let _ = CloseHandle(event);
        result.map(|_| count)
    }
}

pub(crate) fn remaining_ms(deadline: Instant) -> u32 {
    let remaining = deadline.saturating_duration_since(Instant::now());
    remaining
        .as_nanos()
        .div_ceil(Duration::from_millis(1).as_nanos()) as u32
}

impl Read for PipeFile {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        let handle = HANDLE(self.0.as_raw_handle());
        // SAFETY: the borrowed buffer remains alive until overlapped completes.
        match overlapped(handle, self.1, |state, count| unsafe {
            ReadFile(handle, Some(bytes), Some(count), Some(state))
        }) {
            Ok(n) => Ok(n as usize),
            Err(e) if e.code() == ERROR_BROKEN_PIPE.to_hresult() => Ok(0),
            Err(e) => Err(io::Error::from_raw_os_error(e.code().0 & 0xffff)),
        }
    }
}

impl Write for PipeFile {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let handle = HANDLE(self.0.as_raw_handle());
        // SAFETY: the borrowed buffer remains alive until overlapped completes.
        overlapped(handle, self.1, |state, count| unsafe {
            WriteFile(handle, Some(bytes), Some(count), Some(state))
        })
        .map(|n| n as usize)
        .map_err(|e| io::Error::from_raw_os_error(e.code().0 & 0xffff))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The string SID of the current user, e.g. `S-1-5-21-…`.
pub fn current_user_sid() -> Result<String> {
    // SAFETY: standard token query; buffers are sized by the first call.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
            .context("OpenProcessToken failed")?;
        let mut len = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut len);
        let mut buf = vec![0u8; len as usize];
        let result = GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr() as *mut c_void),
            len,
            &mut len,
        );
        let _ = CloseHandle(token);
        result.context("GetTokenInformation failed")?;
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut sid = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut sid).context("ConvertSidToStringSidW failed")?;
        let text = sid.to_string().unwrap_or_default();
        let _ = LocalFree(Some(HLOCAL(sid.0 as *mut c_void)));
        Ok(text)
    }
}

/// The pipe name for the current user. A custom data folder (development option
/// `--data-dir`) gets its own pipe, so a test instance never talks to the real one.
pub fn pipe_name(custom_data_dir: Option<&std::path::Path>) -> Result<String> {
    let base = format!(r"\\.\pipe\RunBay-{}", current_user_sid()?);
    Ok(match custom_data_dir {
        None => base,
        Some(dir) => {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            dir.to_string_lossy().to_lowercase().hash(&mut hasher);
            format!("{base}-{:016x}", hasher.finish())
        }
    })
}

/// Server side of the pipe. Each accepted connection is handed to `handler` on its own thread.
pub struct PipeServer;

impl PipeServer {
    /// Creates the first pipe instance. Fails when another process already owns the name,
    /// which means another RunBay instance is running.
    pub fn bind(name: &str) -> Result<PipeListener> {
        let sid = current_user_sid()?;
        let first = create_instance(name, &sid, true)?;
        Ok(PipeListener {
            name: name.to_string(),
            sid,
            next: Some(first),
        })
    }
}

/// A bound pipe that accepts connections.
pub struct PipeListener {
    name: String,
    sid: String,
    next: Option<HANDLE>,
}

// SAFETY: the pending handle is only used by the thread that owns the listener.
unsafe impl Send for PipeListener {}

impl PipeListener {
    /// Accepts connections forever on the calling thread.
    pub fn serve(mut self, handler: impl Fn(PipeFile) + Send + Sync + 'static) {
        let handler = std::sync::Arc::new(handler);
        loop {
            let handle = match self.next.take() {
                Some(h) => h,
                None => match create_instance(&self.name, &self.sid, false) {
                    Ok(h) => h,
                    Err(e) => {
                        log::error!("cannot create a pipe instance: {e:#}");
                        std::thread::sleep(std::time::Duration::from_secs(1));
                        continue;
                    }
                },
            };
            // SAFETY: valid pipe handle; blocking connect.
            let connected = overlapped(handle, None, |state, _| unsafe {
                ConnectNamedPipe(handle, Some(state))
            });
            // Open the next instance before this connection can end. Without any instance, a
            // client would conclude that RunBay is not running.
            match create_instance(&self.name, &self.sid, false) {
                Ok(next) => self.next = Some(next),
                Err(e) => log::error!("cannot create a pipe instance: {e:#}"),
            }
            if let Err(e) = connected
                && e.code() != ERROR_PIPE_CONNECTED.to_hresult()
            {
                log::warn!("ConnectNamedPipe failed: {e}");
                // SAFETY: owned handle.
                unsafe {
                    let _ = CloseHandle(handle);
                }
                continue;
            }
            // SAFETY: the handle is owned and transferred to the File.
            let file = PipeFile(unsafe { File::from_raw_handle(handle.0) }, None);
            let handler = handler.clone();
            std::thread::spawn(move || handler(file));
        }
    }
}

fn create_instance(name: &str, sid: &str, first: bool) -> Result<HANDLE> {
    // Only the current user (and nobody else, not even administrators) may connect.
    let sddl = HSTRING::from(format!("D:P(A;;GA;;;{sid})"));
    // SAFETY: the descriptor is freed after the pipe is created.
    unsafe {
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl.as_ptr()),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
        .context("cannot build the pipe security descriptor")?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        let mut open_mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
        if first {
            open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
        }
        let handle = CreateNamedPipeW(
            &HSTRING::from(name),
            open_mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            64 * 1024,
            64 * 1024,
            0,
            Some(&attributes),
        );
        let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        if handle.is_invalid() {
            bail!(
                "cannot create the pipe {name}: {}",
                windows::core::Error::from_thread()
            );
        }
        Ok(handle)
    }
}

/// Connects to the pipe; `Ok(None)` when no instance is listening.
pub fn connect(name: &str, wait_ms: u32) -> Result<Option<PipeFile>> {
    let wide = HSTRING::from(name);
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(wait_ms as u64);
    loop {
        // SAFETY: plain CreateFileW on a pipe name.
        let result = unsafe {
            CreateFileW(
                &wide,
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                None,
            )
        };
        match result {
            // SAFETY: the handle is owned by the File from here on.
            Ok(handle) => {
                return Ok(Some(PipeFile(
                    unsafe { File::from_raw_handle(handle.0) },
                    None,
                )));
            }
            Err(e) if e.code() == ERROR_PIPE_BUSY.to_hresult() => {
                if std::time::Instant::now() >= deadline {
                    bail!("the RunBay pipe is busy");
                }
                // SAFETY: plain wait call.
                unsafe {
                    let _ = WaitNamedPipeW(&wide, remaining_ms(deadline));
                }
            }
            Err(_) => return Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A client that disconnects at once must not leave the name without an instance:
    /// the next client would conclude that RunBay is not running.
    #[test]
    fn listener_stays_reachable_after_clients_that_disconnect_at_once() {
        let dir = std::env::temp_dir().join(format!("runbay-pipe-test-{}", std::process::id()));
        let name = pipe_name(Some(&dir)).unwrap();
        let listener = PipeServer::bind(&name).unwrap();
        std::thread::spawn(move || listener.serve(drop));
        for attempt in 0..5_000 {
            assert!(
                connect(&name, 10_000).unwrap().is_some(),
                "no pipe instance at attempt {attempt}"
            );
        }
    }
}
