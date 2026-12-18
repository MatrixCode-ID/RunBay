//! Starts an action's shell inside the run's job with piped output.
//!
//! `std::process::Command` cannot pass process creation attributes on stable Rust, and
//! the shell needs one: a Microsoft Store (MSIX-packaged) PowerShell starts its child
//! processes outside the job of the run unless the shell itself was created with the
//! desktop app policy `PROCESS_CREATION_DESKTOP_APP_BREAKAWAY_DISABLE_PROCESS_TREE`.
//! Without it, Stop and the `wait` child-process policy would not see those children
//! (specification §5.1).

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString, c_void};
use std::fs::File;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::Path;
use std::sync::Mutex;

use anyhow::{Context, Result};
use windows::Win32::Foundation::{
    CloseHandle, GENERIC_READ, HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAGS, SetHandleInformation,
    WAIT_OBJECT_0,
};
use windows::Win32::Security::SECURITY_ATTRIBUTES;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
    DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, INFINITE,
    InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_DESKTOP_APP_POLICY, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess,
    UpdateProcThreadAttribute, WaitForSingleObject,
};
use windows::core::{PCWSTR, PWSTR};

use super::job::Job;

/// `PROCESS_CREATION_DESKTOP_APP_BREAKAWAY_DISABLE_PROCESS_TREE` from `WinBase.h`.
const DESKTOP_APP_BREAKAWAY_DISABLE_PROCESS_TREE: u32 = 0x2;

/// Serializes the short window in which the child's pipe ends are inheritable.
static SPAWN_LOCK: Mutex<()> = Mutex::new(());

/// What to start: the program, its arguments, working directory, and full environment.
pub struct Spec<'a> {
    /// Absolute path of the executable.
    pub program: &'a Path,
    /// Arguments after the program name.
    pub args: &'a [OsString],
    /// Working directory of the new process.
    pub current_dir: &'a Path,
    /// Complete environment of the new process.
    pub env: &'a [(OsString, OsString)],
}

/// A started process with its output pipes.
pub struct Spawned {
    /// The process handle, to wait for the exit code or to kill it.
    pub process: Process,
    /// Read end of the standard output pipe.
    pub stdout: File,
    /// Read end of the standard error pipe.
    pub stderr: File,
}

/// An owned process handle.
pub struct Process(OwnedHandle);

impl Process {
    fn raw(&self) -> HANDLE {
        use std::os::windows::io::AsRawHandle;
        HANDLE(self.0.as_raw_handle())
    }

    /// Blocks until the process exits and returns its exit code (-1 when unknown).
    pub fn wait(&self) -> i32 {
        // SAFETY: the handle is owned by self and valid.
        unsafe {
            if WaitForSingleObject(self.raw(), INFINITE) != WAIT_OBJECT_0 {
                return -1;
            }
            let mut code = 0u32;
            match GetExitCodeProcess(self.raw(), &mut code) {
                Ok(()) => code as i32,
                Err(_) => -1,
            }
        }
    }

    /// Terminates the process.
    pub fn kill(&self) {
        // SAFETY: the handle is owned by self and valid.
        let _ = unsafe { TerminateProcess(self.raw(), 1) };
    }
}

/// The current environment with `remove` dropped and `set` applied, sorted by name
/// without regard to case as `CreateProcessW` expects.
pub fn environment(remove: &[&str], set: &BTreeMap<String, String>) -> Vec<(OsString, OsString)> {
    let mut vars: BTreeMap<String, (OsString, OsString)> = BTreeMap::new();
    for (name, value) in std::env::vars_os() {
        vars.insert(name.to_string_lossy().to_uppercase(), (name, value));
    }
    for name in remove {
        vars.remove(&name.to_uppercase());
    }
    for (name, value) in set {
        vars.insert(name.to_uppercase(), (name.into(), value.into()));
    }
    vars.into_values().collect()
}

/// Appends `arg` to a command line, quoted by the rules `CommandLineToArgvW` and the
/// Microsoft C runtime use to split it again.
fn append_arg(line: &mut Vec<u16>, arg: &OsStr, force_quotes: bool) {
    let units: Vec<u16> = arg.encode_wide().collect();
    let quote = force_quotes
        || units.is_empty()
        || units
            .iter()
            .any(|&c| c == b' ' as u16 || c == b'\t' as u16 || c == b'"' as u16);
    if !quote {
        line.extend_from_slice(&units);
        return;
    }
    line.push(b'"' as u16);
    let mut backslashes = 0usize;
    for &c in &units {
        if c == b'\\' as u16 {
            backslashes += 1;
        } else {
            if c == b'"' as u16 {
                // Escape the preceding backslashes and the quote itself.
                line.extend(std::iter::repeat_n(b'\\' as u16, backslashes + 1));
            }
            backslashes = 0;
        }
        line.push(c);
    }
    // Backslashes before the closing quote must be doubled.
    line.extend(std::iter::repeat_n(b'\\' as u16, backslashes));
    line.push(b'"' as u16);
}

/// The full command line for `program` and `args`.
pub fn command_line(program: &Path, args: &[OsString]) -> Vec<u16> {
    let mut line = Vec::new();
    append_arg(&mut line, program.as_os_str(), true);
    for arg in args {
        line.push(b' ' as u16);
        append_arg(&mut line, arg, false);
    }
    line
}

fn environment_block(env: &[(OsString, OsString)]) -> Vec<u16> {
    let mut block = Vec::new();
    for (name, value) in env {
        block.extend(name.encode_wide());
        block.push(b'=' as u16);
        block.extend(value.encode_wide());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}

/// A handle closed on drop.
struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: the handle is owned by self.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

impl Owned {
    fn into_file(self) -> File {
        let handle = self.0;
        std::mem::forget(self);
        // SAFETY: ownership of a valid pipe handle moves into the file.
        unsafe { File::from_raw_handle(handle.0) }
    }
}

fn pipe() -> Result<(Owned, Owned)> {
    let mut read = HANDLE::default();
    let mut write = HANDLE::default();
    // SAFETY: valid out pointers; the handles are not inheritable.
    unsafe { CreatePipe(&mut read, &mut write, None, 0) }.context("CreatePipe failed")?;
    Ok((Owned(read), Owned(write)))
}

fn null_input() -> Result<Owned> {
    let name = wide(OsStr::new("NUL"));
    // SAFETY: valid arguments; the handle is not inheritable.
    let handle = unsafe {
        CreateFileW(
            PCWSTR(name.as_ptr()),
            GENERIC_READ.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None::<*const SECURITY_ATTRIBUTES>,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .context("cannot open NUL")?;
    Ok(Owned(handle))
}

/// A process thread attribute list with room for `count` attributes.
struct AttributeList(Vec<usize>);

impl AttributeList {
    fn new(count: u32) -> Result<Self> {
        let mut size = 0usize;
        // SAFETY: querying the size only; this call reports an error by design.
        let _ = unsafe { InitializeProcThreadAttributeList(None, count, None, &mut size) };
        let mut buffer = vec![0usize; size.div_ceil(size_of::<usize>())];
        let list = LPPROC_THREAD_ATTRIBUTE_LIST(buffer.as_mut_ptr().cast());
        // SAFETY: the buffer has the size reported above.
        unsafe { InitializeProcThreadAttributeList(Some(list), count, None, &mut size) }
            .context("InitializeProcThreadAttributeList failed")?;
        Ok(Self(buffer))
    }

    fn list(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        LPPROC_THREAD_ATTRIBUTE_LIST(self.0.as_mut_ptr().cast())
    }

    /// Sets `attribute` to `value`; `value` must outlive the process creation call.
    fn set<T>(&mut self, attribute: u32, value: &T, size: usize) -> Result<()> {
        // SAFETY: `value` points to `size` readable bytes that outlive CreateProcessW.
        unsafe {
            UpdateProcThreadAttribute(
                self.list(),
                0,
                attribute as usize,
                Some(value as *const T as *const c_void),
                size,
                None,
                None,
            )
        }
        .with_context(|| format!("UpdateProcThreadAttribute({attribute:#x}) failed"))
    }
}

impl Drop for AttributeList {
    fn drop(&mut self) {
        // SAFETY: the list was initialized in `new`.
        unsafe { DeleteProcThreadAttributeList(self.list()) };
    }
}

/// Starts `spec` without a console window, assigns it to `job` before it runs any code,
/// and returns its process handle and output pipes. Standard input reads from `NUL`.
///
/// The process inherits only its three standard handles, and it keeps the processes it
/// starts in `job` even when it is a packaged (Microsoft Store) desktop app.
pub fn spawn_in_job(spec: &Spec, job: &Job) -> Result<Spawned> {
    let (stdout_read, stdout_write) = pipe()?;
    let (stderr_read, stderr_write) = pipe()?;
    let stdin = null_input()?;
    let inherited = [stdin.0, stdout_write.0, stderr_write.0];

    let mut attributes = AttributeList::new(2)?;
    attributes.set(
        PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
        &inherited,
        size_of_val(&inherited),
    )?;
    let policy = DESKTOP_APP_BREAKAWAY_DISABLE_PROCESS_TREE;
    if let Err(error) = attributes.set(
        PROC_THREAD_ATTRIBUTE_DESKTOP_APP_POLICY,
        &policy,
        size_of::<u32>(),
    ) {
        // Older Windows versions do not know the attribute; nothing breaks away there.
        log::warn!("{error:#}");
    }

    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = stdin.0;
    startup.StartupInfo.hStdOutput = stdout_write.0;
    startup.StartupInfo.hStdError = stderr_write.0;
    startup.lpAttributeList = attributes.list();

    let application = wide(spec.program.as_os_str());
    let mut line = command_line(spec.program, spec.args);
    line.push(0);
    let directory = wide(spec.current_dir.as_os_str());
    let block = environment_block(spec.env);
    let flags = CREATE_NO_WINDOW
        | CREATE_SUSPENDED
        | CREATE_UNICODE_ENVIRONMENT
        | EXTENDED_STARTUPINFO_PRESENT;

    let mut info = PROCESS_INFORMATION::default();
    {
        // The handle list only accepts inheritable handles. They become inheritable just
        // for this call; other spawns in this process wait for the lock or, when made
        // by the standard library, may at worst briefly see them.
        let _guard = SPAWN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for handle in inherited {
            // SAFETY: valid handles owned above.
            unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }
                .context("cannot make a standard handle inheritable")?;
        }
        // SAFETY: every pointer refers to a live, NUL-terminated buffer or structure.
        let created = unsafe {
            CreateProcessW(
                PCWSTR(application.as_ptr()),
                Some(PWSTR(line.as_mut_ptr())),
                None,
                None,
                true,
                flags,
                Some(block.as_ptr() as *const c_void),
                PCWSTR(directory.as_ptr()),
                &startup.StartupInfo,
                &mut info,
            )
        };
        for handle in inherited {
            // SAFETY: valid handles owned above.
            let _ = unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0)) };
        }
        created.with_context(|| format!("cannot start {}", spec.program.display()))?;
    }
    drop(attributes);
    // The child holds its own copies of the write ends; dropping ours lets EOF arrive.
    drop((stdin, stdout_write, stderr_write));

    // SAFETY: CreateProcessW returned owned process and thread handles.
    let process = Process(unsafe { OwnedHandle::from_raw_handle(info.hProcess.0) });
    let thread = Owned(info.hThread);
    if let Err(error) = job.assign_handle(process.raw()) {
        process.kill();
        return Err(error);
    }
    // SAFETY: the thread handle is valid; the process was created suspended.
    if unsafe { ResumeThread(thread.0) } == u32::MAX {
        process.kill();
        return Err(std::io::Error::last_os_error()).context("ResumeThread failed");
    }
    Ok(Spawned {
        process,
        stdout: stdout_read.into_file(),
        stderr: stderr_read.into_file(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(program: &str, args: &[&str]) -> String {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        String::from_utf16(&command_line(Path::new(program), &args)).unwrap()
    }

    #[test]
    fn command_line_quotes_like_the_c_runtime() {
        assert_eq!(
            line(r"C:\Program Files\pwsh.exe", &["-NoLogo", "", "a b"]),
            r#""C:\Program Files\pwsh.exe" -NoLogo "" "a b""#
        );
        assert_eq!(line("p", &[r#"say "hi""#]), r#""p" "say \"hi\"""#);
        assert_eq!(line("p", &[r"C:\a b\"]), r#""p" "C:\a b\\""#);
        assert_eq!(line("p", &[r"C:\a\b"]), r#""p" C:\a\b"#);
        assert_eq!(line("p", &[r#"a\"b"#]), r#""p" "a\\\"b""#);
    }

    #[test]
    fn environment_applies_removals_and_overrides_case_insensitively() {
        let mut set = BTreeMap::new();
        set.insert("Path".to_string(), "custom".to_string());
        set.insert("RUNBAY_SPAWN_TEST".to_string(), "1".to_string());
        let env = environment(&["SystemRoot"], &set);
        let find = |name: &str| {
            env.iter()
                .filter(|(n, _)| n.to_string_lossy().eq_ignore_ascii_case(name))
                .map(|(_, v)| v.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(find("PATH"), ["custom"]);
        assert_eq!(find("RUNBAY_SPAWN_TEST"), ["1"]);
        assert!(find("SYSTEMROOT").is_empty());
        let keys: Vec<String> = env
            .iter()
            .map(|(n, _)| n.to_string_lossy().to_uppercase())
            .collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted);
    }
}
