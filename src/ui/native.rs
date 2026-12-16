//! Native-window readiness: Slint can defer HWND creation until its event loop starts.

use slint::winit_030::{EventResult, WinitWindowAccessor};

use super::convert;
use crate::platform;

/// Runs setup on the first native event, before Slint processes that event.
/// A recreated native window gets its own setup; ordinary events do no extra work.
pub(super) fn on_created(window: &slint::Window, setup: impl Fn(isize) + 'static) {
    window.on_winit_window_event(move |window, _| {
        // The mark lives on the native window: Windows may reuse a handle value.
        // Mark first: setup can cause more native size/style messages.
        if let Some(hwnd) = convert::hwnd(window)
            && platform::mark_window(hwnd)
        {
            setup(hwnd);
        }
        EventResult::Propagate
    });
}

/// Hides a window and releases its native window, with the graphics context and buffers.
/// The component keeps its state; showing it creates a new native window.
pub(super) fn release(window: &slint::Window) -> Result<(), slint::PlatformError> {
    if window.is_visible()
        && let Some(hwnd) = convert::hwnd(window)
    {
        platform::chrome::uninstall(hwnd);
    }
    // Slint reads the variable only while it hides a window. Setting it just for that
    // moment keeps it away from the programs that RunBay starts.
    // SAFETY: Windows guards the process environment with a lock.
    unsafe { std::env::set_var(platform::RELEASE_ON_HIDE, "1") };
    let result = window.hide();
    // SAFETY: as above.
    unsafe { std::env::remove_var(platform::RELEASE_ON_HIDE) };
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    use crate::platform::{self, chrome, chrome::Kind};
    use crate::{CompactWindow, MainWindow};
    use slint::ComponentHandle;
    use slint::winit_030::winit::platform::windows::EventLoopBuilderExtWindows;
    use windows::Win32::Foundation::{HWND, POINT, RECT};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::WindowsAndMessaging::*;

    #[test]
    fn deferred_native_creation_applies_captions_without_a_settings_change() {
        let mut event_loop = slint::winit_030::winit::event_loop::EventLoop::with_user_event();
        event_loop.with_any_thread(true);
        slint::BackendSelector::new()
            .backend_name("winit".into())
            .renderer_name("software".into())
            .with_winit_event_loop_builder(event_loop)
            .with_winit_window_attributes_hook(|attributes| attributes.with_active(false))
            .select()
            .unwrap();

        // Leave every window hidden: exercise the actual backend lifecycle without
        // taking desktop focus, generating taskbar buttons, or sending input.
        let full = [MainWindow::new().unwrap(), MainWindow::new().unwrap()];
        let compact = [CompactWindow::new().unwrap(), CompactWindow::new().unwrap()];
        let setups = Rc::new(Cell::new(0));
        for (kind, window, taskbar) in [
            (Kind::Full, full[0].window(), false),
            (Kind::Full, full[1].window(), true),
            (Kind::Compact, compact[0].window(), false),
            (Kind::Compact, compact[1].window(), true),
        ] {
            assert!(convert::hwnd(window).is_none());
            let setups = setups.clone();
            on_created(window, move |hwnd| {
                setups.set(setups.get() + 1);
                chrome::install(hwnd, kind, |_| {});
                platform::set_taskbar_button(hwnd, taskbar);
            });
        }
        let verified = Rc::new(Cell::new(false));
        let done = verified.clone();
        let count = setups.clone();
        slint::Timer::single_shot(Duration::from_millis(300), move || {
            assert_eq!(
                count.get(),
                4,
                "setup must run after deferred HWND creation"
            );
            for (kind, window, taskbar) in [
                (Kind::Full, full[0].window(), false),
                (Kind::Full, full[1].window(), true),
                (Kind::Compact, compact[0].window(), false),
                (Kind::Compact, compact[1].window(), true),
            ] {
                let hwnd = HWND(convert::hwnd(window).unwrap() as *mut _);
                // SAFETY: these HWNDs belong to this thread, and stay hidden.
                unsafe {
                    assert!(!IsWindowVisible(hwnd).as_bool());
                    let mut bounds = RECT::default();
                    GetWindowRect(hwnd, &mut bounds).unwrap();
                    let mut origin = POINT::default();
                    assert!(ClientToScreen(hwnd, &mut origin).as_bool());
                    assert_eq!(origin.y, bounds.top, "native caption must be removed");
                    assert!(origin.x > bounds.left, "native resize frame must remain");
                    assert_eq!(
                        GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_TOOLWINDOW.0 as isize,
                        0
                    );
                    assert_eq!(GetWindowLongPtrW(hwnd, GWLP_HWNDPARENT) == 0, taskbar);
                    if kind == Kind::Compact {
                        assert_eq!(
                            GetWindowLongPtrW(hwnd, GWL_STYLE) & WS_MAXIMIZEBOX.0 as isize,
                            0
                        );
                    }
                }
                window.set_size(slint::PhysicalSize::new(900, 600));
            }
            assert_eq!(count.get(), 4, "ordinary events must not rerun setup");
            release_and_show_again(full, compact, count, done);
        });
        slint::run_event_loop_until_quit().unwrap();
        assert!(verified.get());
    }

    /// Shows one Full and one Compact window far outside every monitor and without the
    /// focus, hides them, and shows them again.
    fn release_and_show_again(
        full: [MainWindow; 2],
        compact: [CompactWindow; 2],
        setups: Rc<Cell<i32>>,
        done: Rc<Cell<bool>>,
    ) {
        let place = slint::PhysicalPosition::new(-30_000, -30_000);
        let size = slint::PhysicalSize::new(880, 620);
        for window in [full[0].window(), compact[0].window()] {
            window.set_position(place);
            window.set_size(size);
            window.show().unwrap();
        }
        full[0].set_page("settings".into());
        let after = |time: u64, step: Box<dyn FnOnce()>| {
            slint::Timer::single_shot(Duration::from_millis(time), step);
        };
        after(
            300,
            Box::new(move || {
                let windows = [full[0].window(), compact[0].window()];
                let old = windows.map(|window| convert::hwnd(window).unwrap());
                for (window, hwnd) in windows.into_iter().zip(old) {
                    // SAFETY: plain query.
                    assert!(unsafe { IsWindowVisible(HWND(hwnd as *mut _)).as_bool() });
                    let size = window.size();
                    release(window).unwrap();
                    window.set_position(place);
                    window.set_size(size);
                }
                assert!(
                    std::env::var_os(platform::RELEASE_ON_HIDE).is_none(),
                    "started programs must not inherit the variable"
                );
                after(
                    300,
                    Box::new(move || {
                        let windows = [full[0].window(), compact[0].window()];
                        for (window, hwnd) in windows.into_iter().zip(old) {
                            assert!(convert::hwnd(window).is_none());
                            // SAFETY: plain query; the handle is expected to be stale.
                            assert!(
                                !unsafe { IsWindow(Some(HWND(hwnd as *mut _))).as_bool() },
                                "hiding must destroy the native window"
                            );
                        }
                        assert_eq!(chrome::installed(), 2, "caption state must be released");
                        assert_eq!(setups.get(), 4);
                        let sizes = windows.map(|window| window.size());
                        for window in windows {
                            window.show().unwrap();
                        }
                        after(
                            300,
                            Box::new(move || {
                                assert_eq!(setups.get(), 6, "a new window needs its setup");
                                assert_eq!(chrome::installed(), 4);
                                let windows = [full[0].window(), compact[0].window()];
                                for (window, size) in windows.into_iter().zip(sizes) {
                                    let hwnd = HWND(convert::hwnd(window).unwrap() as *mut _);
                                    let mut bounds = RECT::default();
                                    let mut origin = POINT::default();
                                    // SAFETY: the new window belongs to this thread.
                                    unsafe {
                                        assert!(IsWindowVisible(hwnd).as_bool());
                                        GetWindowRect(hwnd, &mut bounds).unwrap();
                                        assert!(ClientToScreen(hwnd, &mut origin).as_bool());
                                    }
                                    assert_eq!(origin.y, bounds.top, "the caption is custom again");
                                    assert_eq!(window.position(), place);
                                    assert_eq!(window.size(), size, "the size must not grow");
                                }
                                assert_eq!(full[0].get_page(), "settings");
                                done.set(true);
                                slint::quit_event_loop().unwrap();
                                // Keep the second pair alive until every check has run.
                                drop((full, compact));
                            }),
                        );
                    }),
                );
            }),
        );
    }
}
