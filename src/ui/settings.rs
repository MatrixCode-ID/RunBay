//! The settings page and applying settings (theme, line limit, autostart, data folder).

use std::rc::Rc;

use slint::ComponentHandle;

use super::editor::{parse_retention, retention_controls, when_running_index, when_running_of};
use super::{Controller, convert};
use crate::SettingsBridge;
use crate::data::{
    ConsoleThemePref, DataLocation, IconSize, McpAccess, Settings, Store, ThemePref,
};
use crate::platform::{self, autostart};

impl Controller {
    fn detect_clients(&self) {
        let ui = self.ui();
        let g = ui.global::<SettingsBridge>();
        if g.get_clients_busy() {
            return;
        }
        g.set_clients_busy(true);
        let extra = self.restart_args.clone();
        std::thread::spawn(move || {
            let rows = connection_rows(&crate::agents::Roots::current(), &extra);
            let _ = slint::invoke_from_event_loop(move || {
                super::with_controller(|c| {
                    let ui = c.ui();
                    let g = ui.global::<SettingsBridge>();
                    g.set_clients(slint::ModelRc::new(slint::VecModel::from(rows)));
                    g.set_clients_busy(false);
                })
            });
        });
    }

    fn connect_client(&self, index: i32) {
        let Some(client) = crate::agents::Client::ALL.get(index as usize).copied() else {
            return;
        };
        let ui = self.ui();
        let g = ui.global::<SettingsBridge>();
        if g.get_clients_busy() {
            return;
        }
        g.set_clients_busy(true);
        let extra = self.restart_args.clone();
        std::thread::spawn(move || {
            let roots = crate::agents::Roots::current();
            let result = crate::agents::Registration::current(&extra)
                .and_then(|setup| crate::agents::connect(&roots, client, &setup));
            let message = match result {
                Ok(message) => message,
                Err(e) => format!("{e:#}\nUse Copy MCP setup for manual setup."),
            };
            let rows = connection_rows(&roots, &extra);
            let _ = slint::invoke_from_event_loop(move || {
                super::with_controller(|c| {
                    let ui = c.ui();
                    let g = ui.global::<SettingsBridge>();
                    g.set_clients(slint::ModelRc::new(slint::VecModel::from(rows)));
                    g.set_clients_busy(false);
                    g.set_connection_result(message.into());
                    g.set_connection_result_open(true);
                })
            });
        });
    }
    /// Cycles the saved application theme from either window's theme button.
    pub(super) fn cycle_theme(&self) {
        let mut settings = self.settings.read().unwrap().clone();
        settings.theme = match settings.theme {
            ThemePref::System => ThemePref::Light,
            ThemePref::Light => ThemePref::Dark,
            ThemePref::Dark => ThemePref::System,
        };
        self.apply_settings(settings);
    }

    /// Applies the console palette to every window without rebuilding output or selection.
    pub(super) fn apply_console_theme(&self) {
        let mode = match self.settings.read().unwrap().console_theme {
            ConsoleThemePref::Follow => 0,
            ConsoleThemePref::Light => 1,
            ConsoleThemePref::Dark => 2,
        };
        let ui = self.ui();
        ui.global::<crate::Theme>().set_console_mode(mode);
        self.modes
            .compact
            .global::<crate::Theme>()
            .set_console_mode(mode);
        self.modes
            .icon
            .global::<crate::Theme>()
            .set_console_mode(mode);
        self.modes
            .popup
            .global::<crate::Theme>()
            .set_console_mode(mode);
        ui.global::<SettingsBridge>().set_console_theme_index(mode);
    }

    pub(super) fn open_settings(&self) {
        let s = self.settings.read().unwrap().clone();
        let ui = self.ui();
        let g = ui.global::<SettingsBridge>();
        self.apply_console_theme();
        g.set_theme_index(match s.theme {
            ThemePref::System => 0,
            ThemePref::Light => 1,
            ThemePref::Dark => 2,
        });
        g.set_autostart(s.autostart);
        g.set_icon_size_index(match s.icon_size {
            IconSize::Small => 0,
            IconSize::Medium => 1,
            IconSize::Large => 2,
        });
        g.set_top_compact(s.always_on_top_compact);
        g.set_top_icon(s.always_on_top_icon);
        g.set_taskbar_full(s.taskbar_full);
        g.set_taskbar_compact(s.taskbar_compact);
        g.set_line_limit(s.output_line_limit.to_string().into());
        g.set_single_use_history(s.single_use_history.to_string().into());
        g.set_when_running_index(when_running_index(s.default_when_running));
        let r = &s.default_retention;
        let (i, c) = retention_controls(r.build);
        g.set_retention_build(i);
        g.set_count_build(c.into());
        let (i, c) = retention_controls(r.run);
        g.set_retention_run(i);
        g.set_count_run(c.into());
        let (i, c) = retention_controls(r.build_run);
        g.set_retention_build_run(i);
        g.set_count_build_run(c.into());
        let (i, c) = retention_controls(r.custom);
        g.set_retention_custom(i);
        g.set_count_custom(c.into());
        g.set_auto_update(s.auto_update);
        g.set_mcp_index(match s.mcp_access {
            McpAccess::Off => 0,
            McpAccess::AskFirst => 1,
            McpAccess::Unrestricted => 2,
        });
        self.refresh_data_location();
        ui.set_page("settings".into());
    }

    /// Shows the data location setting. An instance started with `--data-dir` cannot change
    /// it, because the file lives in the default data folder of the real instance.
    fn refresh_data_location(&self) {
        let ui = self.ui();
        let g = ui.global::<SettingsBridge>();
        let in_use = self.store.root().display().to_string();
        let locked = !self.restart_args.is_empty();
        let location = Store::load_location(&Store::default_root());
        let hint = if locked {
            format!("Set by --data-dir: {in_use}")
        } else {
            let next = location
                .custom_root()
                .map(std::path::Path::to_path_buf)
                .unwrap_or_else(Store::default_root);
            if next == self.store.root() {
                format!("In use: {in_use}")
            } else {
                format!(
                    "In use: {in_use}. Restart RunBay to use {}; existing data is not moved.",
                    next.display()
                )
            }
        };
        g.set_data_locked(locked);
        g.set_data_custom(location.custom);
        g.set_data_hint(hint.into());
    }

    /// Saves the data location; it takes effect when RunBay starts again.
    fn save_data_location(&self, location: &DataLocation) {
        self.report(Store::save_location(&Store::default_root(), location));
        self.refresh_data_location();
    }

    /// Asks for the data folder; `None` when cancelled.
    fn pick_data_folder(&self) -> Option<std::path::PathBuf> {
        let owner = convert::hwnd(self.ui().window());
        platform::dialogs::pick_folder(owner, "Data folder")
    }

    /// Reads the page; invalid numbers keep the previous value until they are valid.
    fn settings_from_page(&self) -> Settings {
        let ui = self.ui();
        let g = ui.global::<SettingsBridge>();
        let mut s = self.settings.read().unwrap().clone();
        s.theme = match g.get_theme_index() {
            1 => ThemePref::Light,
            2 => ThemePref::Dark,
            _ => ThemePref::System,
        };
        s.console_theme = match g.get_console_theme_index() {
            1 => ConsoleThemePref::Light,
            2 => ConsoleThemePref::Dark,
            _ => ConsoleThemePref::Follow,
        };
        s.autostart = g.get_autostart();
        s.icon_size = match g.get_icon_size_index() {
            0 => IconSize::Small,
            2 => IconSize::Large,
            _ => IconSize::Medium,
        };
        s.always_on_top_compact = g.get_top_compact();
        s.always_on_top_icon = g.get_top_icon();
        s.taskbar_full = g.get_taskbar_full();
        s.taskbar_compact = g.get_taskbar_compact();
        if let Ok(limit) = g.get_line_limit().trim().parse::<u32>()
            && limit >= 100
        {
            s.output_line_limit = limit;
        }
        s.default_when_running = when_running_of(g.get_when_running_index());
        if let Ok(limit) = g.get_single_use_history().trim().parse::<u32>()
            && (1..=1000).contains(&limit)
        {
            s.single_use_history = limit;
        }
        let r = &mut s.default_retention;
        if let Ok(v) = parse_retention(g.get_retention_build(), &g.get_count_build()) {
            r.build = v;
        }
        if let Ok(v) = parse_retention(g.get_retention_run(), &g.get_count_run()) {
            r.run = v;
        }
        if let Ok(v) = parse_retention(g.get_retention_build_run(), &g.get_count_build_run()) {
            r.build_run = v;
        }
        if let Ok(v) = parse_retention(g.get_retention_custom(), &g.get_count_custom()) {
            r.custom = v;
        }
        s.auto_update = g.get_auto_update();
        s.mcp_access = match g.get_mcp_index() {
            0 => McpAccess::Off,
            2 => McpAccess::Unrestricted,
            _ => McpAccess::AskFirst,
        };
        s
    }

    /// Stores new settings and applies what changed.
    pub(super) fn apply_settings(&self, new: Settings) {
        let old = self.settings.read().unwrap().clone();
        if new == old {
            return;
        }
        if let Err(e) = self.store.save_settings(&new) {
            self.snackbar(format!("{e:#}"));
            return;
        }
        *self.settings.write().unwrap() = new.clone();
        if new.autostart != old.autostart {
            self.sync_autostart();
        }
        self.manager.set_line_limit(new.output_line_limit);
        if new.theme != old.theme {
            self.apply_theme();
        } else if new.console_theme != old.console_theme {
            self.apply_console_theme();
        }
        self.apply_mode_settings();
        self.refresh_tray();
    }

    /// Makes the registry match the autostart setting.
    pub(super) fn sync_autostart(&self) {
        let enabled = self.settings.read().unwrap().autostart;
        let result = if enabled {
            autostart::command_line()
                .and_then(|cmd| autostart::set(autostart::VALUE_NAME, Some(&cmd)))
        } else {
            autostart::set(autostart::VALUE_NAME, None)
        };
        self.report(result);
    }

    pub(super) fn bind_settings(self: &Rc<Self>) {
        let ui = self.ui();
        for bridge in [
            ui.global::<crate::OutputBridge>(),
            self.modes.compact.global::<crate::OutputBridge>(),
            self.modes.popup.global::<crate::OutputBridge>(),
        ] {
            let weak = Rc::downgrade(self);
            bridge.on_cycle_console_theme(move || {
                if let Some(c) = weak.upgrade() {
                    let mut settings = c.settings.read().unwrap().clone();
                    settings.console_theme = match settings.console_theme {
                        ConsoleThemePref::Follow => ConsoleThemePref::Light,
                        ConsoleThemePref::Light => ConsoleThemePref::Dark,
                        ConsoleThemePref::Dark => ConsoleThemePref::Follow,
                    };
                    c.apply_settings(settings);
                }
            });
        }
        let g = ui.global::<SettingsBridge>();
        let weak = Rc::downgrade(self);
        g.on_detect_clients(move || {
            if let Some(c) = weak.upgrade() {
                c.detect_clients();
            }
        });
        let weak = Rc::downgrade(self);
        g.on_connect_client(move |index| {
            if let Some(c) = weak.upgrade() {
                c.connect_client(index);
            }
        });
        let weak = Rc::downgrade(self);
        g.on_changed(move || {
            if let Some(c) = weak.upgrade() {
                let new = c.settings_from_page();
                c.apply_settings(new);
            }
        });
        let weak = Rc::downgrade(self);
        g.on_data_custom_toggled(move || {
            if let Some(c) = weak.upgrade() {
                let mut location = Store::load_location(&Store::default_root());
                location.custom = c.ui().global::<SettingsBridge>().get_data_custom();
                if location.custom && location.path.is_none() {
                    match c.pick_data_folder() {
                        Some(path) => location.path = Some(path),
                        None => return c.refresh_data_location(),
                    }
                }
                c.save_data_location(&location);
            }
        });
        let weak = Rc::downgrade(self);
        g.on_choose_data_folder(move || {
            if let Some(c) = weak.upgrade()
                && let Some(path) = c.pick_data_folder()
            {
                let location = DataLocation {
                    custom: true,
                    path: Some(path),
                };
                c.save_data_location(&location);
            }
        });
        let weak = Rc::downgrade(self);
        g.on_check_updates(move || {
            if let Some(c) = weak.upgrade() {
                c.check_updates(true);
            }
        });
        let weak = Rc::downgrade(self);
        g.on_copy_mcp_setup(move || {
            if let Some(c) = weak.upgrade() {
                c.copy_mcp_setup();
            }
        });
    }
}

fn connection_rows(roots: &crate::agents::Roots, extra: &[String]) -> Vec<crate::AgentConnection> {
    let expected = crate::agents::Registration::current(extra).ok();
    crate::agents::detect(roots).into_iter().map(|status| {
        let different = status.registration.as_ref().is_some_and(|s|Some(s) != expected.as_ref());
        let mut detail = format!("{} · {}",if status.detected { "Detected" } else { "Not detected" },
            if status.registration.is_some() { "Registered" } else { "Not registered" });
        if let Some(setup) = status.registration { detail.push_str(&format!("\n{}", setup.display())); }
        if different { detail.push_str("\nWarning: registration differs from this executable or its --data-dir arguments."); }
        if let Some(error) = status.error { detail.push_str(&format!("\n{error}")); }
        crate::AgentConnection { name:status.client.name().into(),detail:detail.into(),reconnect:different }
    }).collect()
}
