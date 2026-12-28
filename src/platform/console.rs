//! Console access for the command-line interface. RunBay is a windowed program, so Windows
//! gives it no console of its own; it borrows the one of the terminal that started it.

use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TYPE_UNKNOWN,
    GetFileType, OPEN_EXISTING,
};
use windows::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, CONSOLE_MODE, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
    GetConsoleMode, GetStdHandle, STD_ERROR_HANDLE, STD_HANDLE, STD_OUTPUT_HANDLE, SetConsoleMode,
    SetStdHandle,
};
use windows::core::w;

fn usable(which: STD_HANDLE) -> Option<HANDLE> {
    // SAFETY: plain queries on this process's standard handles.
    unsafe {
        let handle = GetStdHandle(which).ok()?;
        (!handle.is_invalid() && GetFileType(handle) != FILE_TYPE_UNKNOWN).then_some(handle)
    }
}

/// Connects stdout and stderr to the console of the terminal. Streams that the caller
/// redirected to a file or pipe stay redirected.
pub fn attach_to_terminal() {
    let streams = [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE].map(|which| (which, usable(which)));
    // SAFETY: plain console calls; the opened handles live as long as the process.
    unsafe {
        // Fails when the process already has a console, as debug builds do, or when no
        // terminal started it. Both leave the standard handles as they are.
        if AttachConsole(ATTACH_PARENT_PROCESS).is_err() {
            return;
        }
        for (which, redirected) in streams {
            let handle = redirected.or_else(|| {
                CreateFileW(
                    w!("CONOUT$"),
                    (GENERIC_READ | GENERIC_WRITE).0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAGS_AND_ATTRIBUTES(0),
                    None,
                )
                .ok()
            });
            if let Some(handle) = handle {
                let _ = SetStdHandle(which, handle);
            }
        }
    }
}

/// Whether stdout or stderr is a console that shows ANSI colors; turns them on if needed.
pub fn enable_colors(stderr: bool) -> bool {
    let which = if stderr {
        STD_ERROR_HANDLE
    } else {
        STD_OUTPUT_HANDLE
    };
    let Some(handle) = usable(which) else {
        return false;
    };
    let mut mode = CONSOLE_MODE::default();
    // SAFETY: plain console calls on a valid handle; they fail when it is not a console.
    unsafe {
        GetConsoleMode(handle, &mut mode).is_ok()
            && (mode.contains(ENABLE_VIRTUAL_TERMINAL_PROCESSING)
                || SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING).is_ok())
    }
}
