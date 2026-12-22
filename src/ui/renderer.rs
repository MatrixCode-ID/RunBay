//! Rendering mode: the choice at startup, recovery from a failed hardware start, and the
//! restart that applies a changed preference.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use slint::{ComponentHandle, RenderingState};

use super::modes::Surface;
use super::{Controller, convert, native, with_controller};
use crate::data::Renderer;
use crate::platform;
use crate::{SettingsBridge, Theme};

/// Present in the runtime `meta` folder from the first hardware window until its first
/// frame, so a driver that crashes or hangs RunBay is recognized at the next start.
const MARKER: &str = "hardware-rendering-starting";

/// Explains a session that uses Software because the last hardware start failed.
const FALLBACK_MESSAGE: &str = "The last start with Hardware rendering did not finish, so this \
     session uses Software. Change it in Settings > Appearance > Rendering.";

const DEFAULT_HINT: &str = "Use Software when windows look wrong or stay blank. Takes effect \
     after a restart.";

/// The rendering mode of this session and why it was chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Choice {
    pub renderer: Renderer,
    /// Software replaces Hardware because the last start failed.
    pub fallback: bool,
}

/// Chooses the rendering mode: the command line, then a failed start, then the saved
/// preference. An unknown command line value is ignored.
pub(super) fn choose(argument: Option<&str>, failed_start: bool, saved: Renderer) -> Choice {
    let requested = argument.and_then(|value| {
        let renderer = Renderer::parse(value);
        if renderer.is_none() {
            log::warn!("ignoring the invalid --renderer value {value:?}");
        }
        renderer
    });
    match requested {
        Some(renderer) => Choice {
            renderer,
            fallback: false,
        },
        None => Choice {
            renderer: if failed_start {
                Renderer::Software
            } else {
                saved
            },
            fallback: failed_start && saved == Renderer::Hardware,
        },
    }
}

/// The failed-start marker of one instance.
pub(super) struct StartMarker {
    path: PathBuf,
    written: Cell<bool>,
}

impl StartMarker {
    pub(super) fn new(runtime: &Path) -> Self {
        Self {
            path: runtime.join("meta").join(MARKER),
            written: Cell::new(false),
        }
    }

    /// Reports a marker left by a failed start and removes it.
    pub(super) fn take_failed(&self) -> bool {
        match std::fs::remove_file(&self.path) {
            Ok(()) => true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => {
                log::warn!("cannot remove {}: {e}", self.path.display());
                true
            }
        }
    }

    fn write(&self) {
        let result = self
            .path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&self.path, b""));
        match result {
            Ok(()) => self.written.set(true),
            Err(e) => log::warn!("cannot write {}: {e}", self.path.display()),
        }
    }

    /// Records that this session rendered, or ended normally.
    pub(super) fn clear(&self) {
        if self.written.replace(false)
            && let Err(e) = std::fs::remove_file(&self.path)
        {
            log::warn!("cannot remove {}: {e}", self.path.display());
        }
    }
}

/// The rendering state of this session.
pub(super) struct Session {
    /// The mode the windows really use.
    pub active: Cell<Renderer>,
    /// `--renderer`, passed on when restarting for an update.
    pub argument: Option<String>,
    marker: Rc<StartMarker>,
    /// The first window still has to be shown.
    first: Cell<bool>,
    /// The first window could not be shown.
    failed: RefCell<Option<String>>,
}

impl Session {
    pub(super) fn new(active: Renderer, argument: Option<String>, marker: StartMarker) -> Self {
        Self {
            active: Cell::new(active),
            argument,
            marker: Rc::new(marker),
            first: Cell::new(true),
            failed: RefCell::new(None),
        }
    }

    /// The error that kept the first window from being shown.
    pub(super) fn take_failure(&self) -> Option<String> {
        self.failed.borrow_mut().take()
    }

    /// Ends the session normally; nothing is left for the next start.
    pub(super) fn finished(&self) {
        self.marker.clear();
    }

    /// Guards the first hardware window until it has drawn a frame.
    fn watch_first_frame(&self, window: &slint::Window) {
        self.marker.write();
        let marker = self.marker.clone();
        let watched = window.set_rendering_notifier(move |state, _| {
            if matches!(state, RenderingState::AfterRendering) {
                marker.clear();
            }
        });
        if let Err(e) = watched {
            // Slint replaced the missing OpenGL renderer with its software renderer.
            log::warn!("the window does not render with OpenGL ({e}); using Software");
            self.marker.clear();
            self.active.set(Renderer::Software);
        }
    }
}

/// Selects the windowing backend with the renderer of `choice`; returns the mode in use.
pub(super) fn select_backend(renderer: Renderer, no_activate: bool) -> Renderer {
    let select = |name: &str| {
        slint::BackendSelector::new()
            .backend_name("winit".into())
            .renderer_name(name.into())
            .with_winit_window_attributes_hook(move |attributes| {
                if no_activate {
                    attributes.with_active(false)
                } else {
                    attributes
                }
            })
            .select()
    };
    if renderer == Renderer::Hardware {
        match select("femtovg") {
            Ok(()) => return Renderer::Hardware,
            Err(e) => {
                log::warn!("hardware rendering is unavailable ({e}); using software rendering");
            }
        }
    }
    if let Err(e) = select("software") {
        log::error!("cannot select the software renderer: {e}");
    }
    Renderer::Software
}

/// Why the exit dialog is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum ExitReason {
    /// Exit from the tray or the Icon menu.
    #[default]
    Exit,
    /// Restart into a downloaded update.
    Update,
    /// Restart to apply the rendering preference.
    Renderer,
}

impl Controller {
    /// Calls `f` with a window, when that window exists.
    pub(super) fn with_window<R>(
        &self,
        surface: Surface,
        f: impl FnOnce(&slint::Window) -> R,
    ) -> Option<R> {
        match surface {
            Surface::Full => Some(f(self.ui().window())),
            Surface::Compact => self.modes.compact().map(|window| f(window.window())),
            Surface::Icon => self.modes.icon().map(|window| f(window.window())),
            Surface::Popup => self.modes.popup().map(|window| f(window.window())),
        }
    }

    /// The native handle of a window that is shown.
    pub(super) fn native_handle(&self, surface: Surface) -> Option<isize> {
        self.with_window(surface, convert::hwnd).flatten()
    }

    /// Calls `f` with the theme of every existing window.
    pub(super) fn each_theme(&self, f: impl Fn(Theme<'_>)) {
        f(self.ui().global());
        if let Some(window) = self.modes.compact() {
            f(window.global());
        }
        if let Some(window) = self.modes.icon() {
            f(window.global());
        }
        if let Some(window) = self.modes.popup() {
            f(window.global());
        }
    }

    /// Lets the timers of a window run only while it is open.
    fn set_on_screen(&self, surface: Surface, shown: bool) {
        match surface {
            Surface::Full => self.ui().global::<Theme>().set_on_screen(shown),
            Surface::Compact => {
                if let Some(window) = self.modes.compact() {
                    window.global::<Theme>().set_on_screen(shown);
                }
            }
            Surface::Icon => {
                if let Some(window) = self.modes.icon() {
                    window.global::<Theme>().set_on_screen(shown);
                }
            }
            Surface::Popup => {
                if let Some(window) = self.modes.popup() {
                    window.global::<Theme>().set_on_screen(shown);
                }
            }
        }
    }

    /// Leaves every window closed at startup; the tray icon opens the active mode.
    pub(super) fn start_in_tray(&self) {
        self.set_on_screen(Surface::Full, false);
        log::info!("started in the system tray");
    }

    /// Shows a window; the first one is guarded and ends RunBay when it cannot be shown.
    pub(super) fn show_native(&self, surface: Surface) {
        let first = self.renderer.first.replace(false);
        if first && self.renderer.active.get() == Renderer::Hardware {
            self.with_window(surface, |window| self.renderer.watch_first_frame(window));
            self.refresh_renderer();
        }
        self.set_on_screen(surface, true);
        if let Some(Err(e)) = self.with_window(surface, slint::Window::show) {
            log::error!("cannot show a window: {e}");
            if first {
                *self.renderer.failed.borrow_mut() = Some(e.to_string());
                let _ = slint::quit_event_loop();
            }
        }
    }

    /// Hides a window and releases its native window. Its position, size, and maximized
    /// state apply again when it is shown.
    pub(super) fn hide_native(&self, surface: Surface) {
        self.set_on_screen(surface, false);
        if self.pending_front.get() == Some(surface) {
            self.pending_front.set(None);
        }
        let placement = self.with_window(surface, |window| {
            let placement = matches!(surface, Surface::Full | Surface::Compact)
                .then(|| super::modes::placement(window))
                .flatten();
            if let Err(e) = native::release(window) {
                log::warn!("cannot hide a window: {e}");
            }
            if let Some((rect, _)) = placement {
                window.set_position(slint::PhysicalPosition::new(rect.x, rect.y));
                window.set_size(slint::PhysicalSize::new(rect.width, rect.height));
            }
            placement
        });
        if surface == Surface::Full
            && let Some(Some((_, maximized))) = placement
        {
            self.state.borrow_mut().full_maximized = maximized;
        }
    }

    /// Brings a window to the front, now or when its native window is created.
    pub(super) fn bring_to_front(&self, surface: Surface) {
        match self.native_handle(surface) {
            Some(hwnd) => platform::bring_to_front(hwnd),
            None => self.pending_front.set(Some(surface)),
        }
    }

    /// Applies the native policy to a window that was just created.
    pub(super) fn native_created(&self, surface: Surface, hwnd: isize) {
        match surface {
            Surface::Full => {
                self.apply_taskbar_buttons();
                self.restore_full_maximized();
            }
            Surface::Compact => self.apply_taskbar_buttons(),
            Surface::Icon | Surface::Popup => platform::set_tool_window(hwnd),
        }
        if self.pending_front.get() == Some(surface) {
            self.pending_front.set(None);
            platform::bring_to_front(hwnd);
        }
    }

    /// Explains a session that fell back to Software.
    pub(super) fn explain_fallback(&self) {
        self.snackbar_for(FALLBACK_MESSAGE.into(), Duration::from_secs(15));
    }

    fn saved_renderer(&self) -> Renderer {
        self.settings().read().unwrap().renderer
    }

    /// Updates the Settings selector, its hint, and the look of every window.
    pub(super) fn refresh_renderer(&self) {
        let saved = self.saved_renderer();
        let active = self.renderer.active.get();
        self.each_theme(|theme| theme.set_software(active == Renderer::Software));
        let ui = self.ui();
        let bridge = ui.global::<SettingsBridge>();
        bridge.set_renderer_index(i32::from(saved == Renderer::Software));
        bridge.set_renderer_hint(
            if saved == active {
                DEFAULT_HINT.to_string()
            } else {
                format!("{DEFAULT_HINT} This session uses {}.", active.label())
            }
            .into(),
        );
    }

    /// The question shown before a restart for the rendering preference.
    fn renderer_question(&self) -> String {
        let mut text = format!(
            "{} rendering takes effect after RunBay restarts.",
            self.saved_renderer().label()
        );
        let active = self.active_names();
        if !active.is_empty() {
            text.push_str(&format!(
                "\n\n{} action(s) are still running and will be stopped: {}.",
                active.len(),
                active.join(", ")
            ));
        }
        let agents = self.state.borrow().agents.join(", ");
        if !agents.is_empty() {
            text.push_str(&format!(
                "\n\nConnected agents must reconnect after the restart: {agents}."
            ));
        }
        text
    }

    /// Asks in the Full window whether to restart now for the changed preference.
    pub(super) fn ask_renderer_restart(&self) {
        if self.saved_renderer() == self.renderer.active.get() {
            return;
        }
        let ui = self.ui();
        ui.set_exit_title("Restart RunBay now?".into());
        ui.set_exit_button("Restart now".into());
        ui.set_exit_cancel("Later".into());
        ui.set_exit_text(self.renderer_question().into());
        self.state.borrow_mut().exit_reason = ExitReason::Renderer;
        ui.set_exit_visible(true);
        self.show_full_for_dialog();
    }

    /// Toggles Software rendering from the tray. The question is a native message box,
    /// because RunBay's own windows may be unreadable.
    pub(super) fn toggle_software_rendering(&self) {
        static ASKING: AtomicBool = AtomicBool::new(false);
        let before = self.saved_renderer();
        let mut settings = self.settings().read().unwrap().clone();
        settings.renderer = match before {
            Renderer::Hardware => Renderer::Software,
            Renderer::Software => Renderer::Hardware,
        };
        self.apply_settings(settings);
        // The menu item toggles itself; show the preference that was really saved.
        self.refresh_tray();
        let saved = self.saved_renderer();
        if saved == before
            || saved == self.renderer.active.get()
            || ASKING.swap(true, Ordering::SeqCst)
        {
            return;
        }
        let text = format!(
            "{}\n\nRestart now? Choose No to restart later.",
            self.renderer_question()
        );
        // A modal box on the UI thread would stop every window and timer.
        std::thread::spawn(move || {
            let restart = platform::ask_box("RunBay", &text);
            ASKING.store(false, Ordering::SeqCst);
            if restart {
                let _ = slint::invoke_from_event_loop(|| {
                    with_controller(|c| c.restart_for_renderer());
                });
            }
        });
    }

    /// Restarts to apply the saved rendering preference, without `--renderer`.
    pub(super) fn restart_for_renderer(&self) {
        if self.saved_renderer() == self.renderer.active.get() {
            return;
        }
        let result = self.restart(None, |_| Ok(()), |_| {});
        if let Err(e) = result {
            log::error!("cannot restart for the rendering mode: {e:#}");
            self.snackbar(format!(
                "RunBay could not restart: {e:#}. The rendering mode changes at the next start."
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_argument_wins_over_a_failed_start_and_the_saved_preference() {
        use Renderer::{Hardware, Software};
        for (argument, failed, saved, renderer, fallback) in [
            (None, false, Hardware, Hardware, false),
            (None, false, Software, Software, false),
            (None, true, Hardware, Software, true),
            (None, true, Software, Software, false),
            (Some("hardware"), true, Software, Hardware, false),
            (Some("software"), false, Hardware, Software, false),
            (Some("SOFTWARE"), false, Hardware, Software, false),
            // Invalid values fall through to the next source.
            (Some("vulkan"), false, Hardware, Hardware, false),
            (Some(""), true, Hardware, Software, true),
        ] {
            assert_eq!(
                choose(argument, failed, saved),
                Choice { renderer, fallback },
                "{argument:?}, failed start {failed}, saved {saved:?}"
            );
        }
    }

    #[test]
    fn a_marker_survives_a_crash_but_not_a_rendered_frame() {
        let folder = tempfile::tempdir().unwrap();
        let first = StartMarker::new(folder.path());
        assert!(!first.take_failed());
        first.write();
        // The process ends here without rendering; the next start finds the marker once.
        let second = StartMarker::new(folder.path());
        assert!(second.take_failed());
        assert!(!second.take_failed());
        second.write();
        second.clear();
        second.clear();
        assert!(!StartMarker::new(folder.path()).take_failed());

        // Another instance has its own marker.
        let other = tempfile::tempdir().unwrap();
        first.write();
        assert!(!StartMarker::new(other.path()).take_failed());
    }
}
