//! Windows integration: theme, clipboard, opening files and folders, window focus,
//! pickers, autostart, monitors, and the tray.

pub mod autostart;
pub mod chrome;
pub mod console;
pub mod dialogs;
pub mod monitors;
mod owner;
pub mod profile_registry;
pub mod tray;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, IDYES, IsIconic, MB_ICONERROR, MB_ICONQUESTION, MB_OK,
    MB_SETFOREGROUND, MB_YESNO, MessageBoxW, SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE, SW_SHOWNORMAL,
    SetForegroundWindow, ShowWindow,
};
use windows::core::{HSTRING, w};

/// True when Windows apps use the dark theme.
pub fn system_is_dark() -> bool {
    let mut value = 1u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: reading a DWORD registry value into a local.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    result.is_ok() && value == 0
}

/// Lets any process take the foreground (called before asking another instance to show).
pub fn allow_foreground() {
    // SAFETY: plain Win32 call.
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
}

/// Makes Slint destroy a native window when it is hidden. RunBay sets it only while it
/// hides a window; no started program may inherit it.
pub const RELEASE_ON_HIDE: &str = "SLINT_DESTROY_WINDOW_ON_HIDE";

/// Marks a native window and returns true the first time. The mark ends with the window.
pub fn mark_window(hwnd: isize) -> bool {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::UI::WindowsAndMessaging::{GetPropW, SetPropW};
    let hwnd = HWND(hwnd as *mut _);
    let name = w!("RunBay.Ready");
    // SAFETY: plain property access on a window owned by this process.
    unsafe {
        if !GetPropW(hwnd, name).is_invalid() {
            return false;
        }
        if let Err(e) = SetPropW(hwnd, name, Some(HANDLE(std::ptr::dangling_mut()))) {
            log::warn!("cannot mark a window: {e}");
        }
    }
    true
}

static NO_ACTIVATE: AtomicBool = AtomicBool::new(false);

/// Keeps `bring_to_front` from taking the focus (development option `--no-activate`).
pub fn set_no_activate(enabled: bool) {
    NO_ACTIVATE.store(enabled, Ordering::Relaxed);
}

/// True when windows open without taking the focus.
pub fn no_activate() -> bool {
    NO_ACTIVATE.load(Ordering::Relaxed)
}

/// Shows, restores, and focuses a window.
pub fn bring_to_front(hwnd: isize) {
    let hwnd = HWND(hwnd as *mut _);
    // SAFETY: plain Win32 calls on a window handle owned by this process.
    unsafe {
        if no_activate() {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            return;
        }
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

/// Hides a window from the taskbar and Alt+Tab (used for the floating icon).
pub fn set_tool_window(hwnd: isize) {
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongPtrW, SetWindowLongPtrW, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
    };
    let hwnd = HWND(hwnd as *mut _);
    // SAFETY: plain style change on a window owned by this process.
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let new = (style | WS_EX_TOOLWINDOW.0 as isize) & !(WS_EX_APPWINDOW.0 as isize);
        if new != style {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new);
        }
    }
}

/// Shows or hides a Full/Compact taskbar button using a never-visible owner, keeping
/// the regular frame and window-manager eligibility. Refreshes without activation.
pub fn set_taskbar_button(hwnd: isize, visible: bool) {
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GWLP_HWNDPARENT, GetWindowLongPtrW, IsWindowVisible, SW_HIDE, SW_SHOWNA,
        SetWindowLongPtrW, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
    };
    let hwnd = HWND(hwnd as *mut _);
    let owner = if visible {
        0
    } else {
        let Some(owner) = owner::hidden_owner() else {
            return;
        };
        owner
    };
    // SAFETY: plain style change on a window owned by this process.
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let new = if visible {
            (style | WS_EX_APPWINDOW.0 as isize) & !(WS_EX_TOOLWINDOW.0 as isize)
        } else {
            style & !((WS_EX_TOOLWINDOW.0 | WS_EX_APPWINDOW.0) as isize)
        };
        if new == style && GetWindowLongPtrW(hwnd, GWLP_HWNDPARENT) == owner {
            return;
        }
        let shown = IsWindowVisible(hwnd).as_bool();
        if shown {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new);
        SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, owner);
        if shown {
            let _ = ShowWindow(hwnd, SW_SHOWNA);
        }
    }
}

/// The window that has the keyboard focus.
pub fn foreground_window() -> isize {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    // SAFETY: plain query.
    unsafe { GetForegroundWindow().0 as isize }
}

/// True when `hwnd` belongs to this process.
pub fn same_process(hwnd: isize) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let mut pid = 0u32;
    // SAFETY: plain query; a stale handle only yields 0.
    unsafe {
        GetWindowThreadProcessId(HWND(hwnd as *mut _), Some(&mut pid));
    }
    pid == std::process::id()
}

/// True while the left mouse button is held down.
pub fn left_button_down() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
    // SAFETY: plain state query.
    unsafe { (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0 }
}

/// Opens a file or folder with its Windows association (Explorer for folders).
pub fn open_path(path: &Path) -> Result<()> {
    if !path.exists() {
        bail!("{} does not exist", path.display());
    }
    // SAFETY: plain ShellExecuteW call with valid strings.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(path.as_os_str()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    if result.0 as isize <= 32 {
        bail!("cannot open {}", path.display());
    }
    Ok(())
}

/// Opens a web page in the default browser.
pub fn open_url(url: &str) -> Result<()> {
    if !url.starts_with("https://") {
        bail!("refusing to open {url}");
    }
    // SAFETY: plain ShellExecuteW call with valid strings.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(url),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    if result.0 as isize <= 32 {
        bail!("cannot open {url}");
    }
    Ok(())
}

/// Opens a file in its editor association (`edit` verb), falling back to `open`.
pub fn edit_path(path: &Path) -> Result<()> {
    // SAFETY: plain ShellExecuteW call with valid strings.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("edit"),
            &HSTRING::from(path.as_os_str()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    if result.0 as isize <= 32 {
        return open_path(path);
    }
    Ok(())
}

/// Copies text to the clipboard.
pub fn copy_text(text: &str) -> Result<()> {
    const CF_UNICODETEXT: u32 = 13;
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: standard clipboard sequence; the memory is owned by the clipboard after
    // SetClipboardData succeeds and freed by us otherwise.
    unsafe {
        OpenClipboard(None).context("cannot open the clipboard")?;
        let result = (|| -> Result<()> {
            EmptyClipboard()?;
            let mem = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2)?;
            let ptr = GlobalLock(mem) as *mut u16;
            if ptr.is_null() {
                let _ = GlobalFree(Some(mem));
                bail!("cannot lock clipboard memory");
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
            let _ = GlobalUnlock(mem);
            if let Err(e) = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(mem.0))) {
                let _ = GlobalFree(Some(HGLOBAL(mem.0)));
                return Err(e.into());
            }
            Ok(())
        })();
        let _ = CloseClipboard();
        result
    }
}

/// Asks a Yes/No question in a native message box and returns whether Yes was chosen.
/// It blocks the calling thread, which must not be the UI thread.
pub fn ask_box(title: &str, text: &str) -> bool {
    // SAFETY: plain MessageBoxW call with valid strings.
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(text),
            &HSTRING::from(title),
            MB_YESNO | MB_ICONQUESTION | MB_SETFOREGROUND,
        ) == IDYES
    }
}

/// Shows a modal error message (used when RunBay cannot start).
pub fn error_box(title: &str, text: &str) {
    // SAFETY: plain MessageBoxW call with valid strings.
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(text),
            &HSTRING::from(title),
            MB_OK | MB_ICONERROR,
        );
    }
}
