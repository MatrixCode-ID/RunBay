//! Tests of the Compact and Icon windows that are created on first use.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, WindowAdapter};
use slint::{ComponentHandle, Model};

use super::Controller;
use super::modes::Surface;
use crate::data::{AppDef, ConsoleThemePref, IconSize, Mode, ThemePref};
use crate::runner::OutputLine;
use crate::{Clock, CompactWindow, IconPopup, IconWindow, MainWindow, MiniBridge, OutputBridge};
use crate::{ProfileBridge, Theme};

impl Controller {
    /// A controller over the data folder `folder`, without callbacks, tray, or agents.
    pub(super) fn for_test(ui: &MainWindow, folder: &Path) -> Rc<Controller> {
        let store = crate::data::Store::open(folder).unwrap();
        let settings =
            std::sync::Arc::new(std::sync::RwLock::new(crate::data::Settings::default()));
        let manager = crate::runner::RunManager::new(store.clone(), 1000);
        let host = crate::ipc::host::Host::new(
            store,
            manager,
            settings,
            std::sync::Arc::new(super::agent::HeadlessAgent),
        );
        Rc::new_cyclic(|this| Controller {
            this: this.clone(),
            window: ui.as_weak(),
            runtime: RefCell::new(host.profiles.current()),
            profile_ui: RefCell::new(Default::default()),
            host,
            state: RefCell::new(super::State::default()),
            editor: RefCell::new(None),
            tray: RefCell::new(None),
            modes: super::modes::ModeWindows::default(),
            icon_timer: RefCell::new(None),
            popup_timer: RefCell::new(None),
            update: RefCell::new(super::updates::UpdateUi::default()),
            update_timer: RefCell::new(None),
            clock_timer: RefCell::new(None),
            renderer: super::renderer::Session::new(
                crate::data::Renderer::Software,
                None,
                super::renderer::StartMarker::new(folder),
            ),
            pending_front: std::cell::Cell::new(None),
            restart_args: Vec::new(),
        })
    }
}

struct Offscreen;

impl Platform for Offscreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
    }
}

const SURFACES: [Surface; 3] = [Surface::Compact, Surface::Icon, Surface::Popup];

fn exists(c: &Controller) -> [bool; 3] {
    SURFACES.map(|surface| c.with_window(surface, |_| ()).is_some())
}

fn visible(c: &Controller, surface: Surface) -> bool {
    c.with_window(surface, slint::Window::is_visible)
        .unwrap_or_default()
}

/// The shared values of a window as text, so two windows can be compared.
fn mini(bridge: MiniBridge<'_>) -> Vec<String> {
    let apps: Vec<_> = bridge
        .get_apps()
        .iter()
        .map(|app| (app.id.to_string(), app.name.to_string()))
        .collect();
    let output: Vec<_> = bridge
        .get_output()
        .iter()
        .map(|row| {
            (
                row.plain_text.to_string(),
                row.selected_from,
                row.selected_to,
            )
        })
        .collect();
    vec![
        format!("{apps:?}"),
        format!("{output:?}"),
        bridge.get_output_columns().to_string(),
        bridge.get_output_title().to_string(),
        bridge.get_output_status().to_string(),
        bridge.get_output_duration().to_string(),
        bridge.get_output_started().to_string(),
        bridge.get_output_busy().to_string(),
        bridge.get_output_agent().to_string(),
        bridge.get_output_run_id().to_string(),
        bridge.get_version().to_string(),
        bridge.get_update_badge().to_string(),
        bridge.get_agents().to_string(),
        bridge.get_snackbar().to_string(),
        bridge.get_snackbar_undo().to_string(),
    ]
}

fn theme(theme: Theme<'_>) -> Vec<String> {
    vec![
        format!("{:?}", theme.get_primary()),
        format!("{:?}", theme.get_surface()),
        theme.get_console_mode().to_string(),
        theme.get_software().to_string(),
        theme.get_on_screen().to_string(),
    ]
}

fn output(bridge: OutputBridge<'_>) -> Vec<String> {
    vec![
        bridge.get_popup_selected().to_string(),
        bridge.get_popup_focus().to_string(),
        bridge.get_popup_generation().to_string(),
    ]
}

fn profile(bridge: ProfileBridge<'_>) -> Vec<String> {
    let text = |model: slint::ModelRc<slint::SharedString>| {
        format!("{:?}", model.iter().collect::<Vec<_>>())
    };
    vec![
        bridge.get_fixed().to_string(),
        bridge.get_active_name().to_string(),
        text(bridge.get_names()),
        text(bridge.get_folders()),
        text(bridge.get_menu_labels()),
        text(bridge.get_menu_details()),
        bridge.get_active_index().to_string(),
        bridge.get_opened().to_string(),
        bridge.get_selected_index().to_string(),
        bridge.get_startup_mode().to_string(),
        bridge.get_startup_index().to_string(),
        bridge.get_can_restore().to_string(),
        bridge.get_error().to_string(),
        bridge.get_busy().to_string(),
    ]
}

fn compact_state(window: &CompactWindow) -> Vec<Vec<String>> {
    vec![
        mini(window.global()),
        theme(window.global()),
        output(window.global()),
        profile(window.global()),
        vec![
            window.get_pinned().to_string(),
            window.get_theme_mode().to_string(),
        ],
    ]
}

fn icon_state(window: &IconWindow) -> Vec<Vec<String>> {
    vec![
        mini(window.global()),
        theme(window.global()),
        vec![
            window.get_pinned().to_string(),
            window.get_size().to_string(),
            window.get_status().to_string(),
            window.get_status_busy().to_string(),
            window.get_status_agent().to_string(),
        ],
    ]
}

fn popup_state(window: &IconPopup) -> Vec<Vec<String>> {
    vec![
        mini(window.global()),
        theme(window.global()),
        output(window.global()),
        profile(window.global()),
        vec![window.get_pinned().to_string()],
    ]
}

/// Changes everything that the Compact and Icon windows show. `early` creates the windows
/// before the changes, otherwise they are created afterwards.
fn window_states(folder: &Path, early: bool) -> Vec<Vec<Vec<String>>> {
    let ui = MainWindow::new().unwrap();
    let c = Controller::for_test(&ui, folder);
    let create = || {
        for surface in SURFACES {
            assert!(c.ensure_window(surface));
        }
    };
    if early {
        create();
    }
    let settings = crate::data::Settings::default();
    for name in ["Alpha", "Beta"] {
        let app = AppDef::new(&name.to_lowercase(), name, &settings);
        c.store().save_app(&app).unwrap();
    }
    c.reload_apps();
    {
        let mut state = c.state.borrow_mut();
        state.aggregate = "failed".into();
        state.aggregate_busy = true;
    }
    c.refresh_icon_status();
    let mut settings = c.settings().read().unwrap().clone();
    settings.theme = ThemePref::Dark;
    settings.console_theme = ConsoleThemePref::Light;
    settings.always_on_top_compact = !settings.always_on_top_compact;
    settings.always_on_top_icon = !settings.always_on_top_icon;
    settings.icon_size = IconSize::Large;
    *c.settings().write().unwrap() = settings;
    c.apply_theme();
    c.apply_mode_settings();
    c.show_agents(vec!["Agent".into()]);
    c.snackbar("Saved".into());
    c.refresh_profiles();
    c.open_output("alpha", "");
    c.append_popup_lines(&["first", "the longest line"].map(|text| OutputLine {
        text: text.into(),
        stderr: false,
        step: 0,
    }));
    let output = c.state.borrow().popup.output.clone();
    output.select(|selection| selection.all());
    c.refresh_selection(true);
    // The clock counts from the first use in the process.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    c.sync_clock();
    if !early {
        assert_eq!(exists(&c), [false; 3], "an update must not create a window");
        create();
    }
    let now = ui.global::<Clock>().get_now();
    assert!(now > 0);
    let compact = c.modes.compact().unwrap().global::<Clock>().get_now();
    let popup = c.modes.popup().unwrap().global::<Clock>().get_now();
    assert_eq!([compact, popup], [now; 2]);
    vec![
        compact_state(c.modes.compact().unwrap()),
        icon_state(c.modes.icon().unwrap()),
        popup_state(c.modes.popup().unwrap()),
    ]
}

/// One test, because a platform belongs to one thread and process-wide state is shared.
#[test]
fn mode_windows_are_created_on_first_use_with_the_complete_state() {
    slint::platform::set_platform(Box::new(Offscreen)).unwrap();

    let folder = tempfile::tempdir().unwrap();
    let early = window_states(folder.path(), true);
    let late = window_states(folder.path(), false);
    assert_eq!(early, late);
    let text = format!("{late:?}");
    for expected in [
        "alpha",
        "the longest line",
        "Agent",
        "Saved",
        "failed",
        crate::VERSION,
    ] {
        assert!(text.contains(expected), "missing {expected}: {text}");
    }

    let modes = [Mode::Full, Mode::Compact, Mode::Icon];
    for first in modes {
        for second in modes {
            for third in modes {
                let folder = tempfile::tempdir().unwrap();
                let ui = MainWindow::new().unwrap();
                let c = Controller::for_test(&ui, folder.path());
                let mut visited = Vec::new();
                for mode in [first, second, third] {
                    c.switch_mode(mode);
                    visited.push(mode);
                    assert_eq!(
                        exists(&c),
                        [
                            visited.contains(&Mode::Compact),
                            visited.contains(&Mode::Icon),
                            false
                        ],
                        "windows after {visited:?}"
                    );
                    assert_eq!(visible(&c, Surface::Full), mode == Mode::Full);
                    assert_eq!(visible(&c, Surface::Compact), mode == Mode::Compact);
                    assert_eq!(visible(&c, Surface::Icon), mode == Mode::Icon);
                }
                if third == Mode::Icon {
                    c.show_icon_popup("apps");
                    assert!(c.popup_shows("apps"));
                    c.switch_mode(Mode::Full);
                    assert!(!visible(&c, Surface::Popup));
                }
            }
        }
    }
}
