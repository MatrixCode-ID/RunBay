//! Window lifecycle: tray, hide to tray, exit, window state, About, and app order.

use std::rc::Rc;
use std::time::Duration;

use slint::{ComponentHandle, Model, PhysicalPosition, PhysicalSize, VecModel};

use super::modes::Surface;
use super::renderer::ExitReason;
use super::{Controller, convert, with_controller};
use crate::data::{LoadedApp, Mode};
use crate::platform::chrome::{self, Event, Kind, Metrics};
use crate::platform::{self, monitors, tray::Tray, tray::TrayCommand};

/// The command line of a restarted instance.
fn restart_arguments(kept: &[String], renderer: Option<&str>) -> Vec<String> {
    let mut args = vec!["--updated".to_string()];
    args.extend(kept.iter().cloned());
    if let Some(renderer) = renderer {
        args.extend(["--renderer".to_string(), renderer.to_string()]);
    }
    args
}

// Win32 may call back while Slint/winit is already borrowing its window adapter.
// Defer every UI access until that native message has returned.
pub(super) fn chrome_event(kind: Kind, event: Event) {
    let _ = slint::invoke_from_event_loop(move || {
        with_controller(|c| match event {
            Event::Minimize => c.caption_minimize(kind),
            Event::MetricsChanged => c.sync_caption_metrics(kind),
            Event::Appearance(a) => match kind {
                Kind::Full => {
                    let ui = c.ui();
                    ui.set_window_active(a.active);
                    ui.set_window_maximized(a.maximized);
                    ui.set_max_hover(a.hover);
                    ui.set_max_pressed(a.pressed);
                }
                Kind::Compact => {
                    let ui = &c.modes.compact;
                    ui.set_window_active(a.active);
                    ui.set_window_maximized(a.maximized);
                    ui.set_max_hover(a.hover);
                    ui.set_max_pressed(a.pressed);
                }
            },
        })
    });
}

impl Controller {
    pub(super) fn bind_action_trees(self: &Rc<Self>) {
        for bridge in [
            self.ui().global::<crate::ActionTreeBridge>(),
            self.modes.compact.global::<crate::ActionTreeBridge>(),
            self.modes.popup.global::<crate::ActionTreeBridge>(),
        ] {
            let weak = Rc::downgrade(self);
            bridge.on_toggle(move |app, folder| {
                if let Some(c) = weak.upgrade()
                    && let Some(crate::data::EntryKey::Folder(path)) =
                        convert::parse_entry_key(&folder)
                {
                    c.toggle_action_folder(&app, &path);
                }
            });
            let weak = Rc::downgrade(self);
            bridge.on_filter(move |app, text| {
                if let Some(c) = weak.upgrade() {
                    let old = c
                        .state
                        .borrow_mut()
                        .action_filters
                        .insert(app.to_string(), text.to_string());
                    if old.as_deref().unwrap_or_default() != text.as_str() {
                        c.refresh_action_tree(&app);
                    }
                }
            });
        }
    }

    pub(super) fn toggle_action_folder(&self, app: &str, folder: &str) {
        let Ok(_gate) = self.profile_data_operation() else {
            return;
        };
        let expanded = {
            let mut state = self.state.borrow_mut();
            let expanded = state.expanded_folders.entry(app.into()).or_default();
            if !expanded.remove(folder) {
                expanded.insert(folder.into());
            }
            state.expanded_folders.clone()
        };
        let mut window_state = self.host.profiles.window_state();
        window_state.expanded_folders = expanded;
        if let Err(error) = self.host.profiles.save_window_state(&window_state) {
            log::warn!("cannot save action folder expansion: {error:#}");
        }
        self.refresh_action_tree(app);
    }

    fn refresh_action_tree(&self, app: &str) {
        let Some(definition) = self.app(app) else {
            return;
        };
        let model = self.ui().get_apps();
        let Some(rows) = model.as_any().downcast_ref::<VecModel<crate::AppRow>>() else {
            return;
        };
        let Some((index, _)) = rows.iter().enumerate().find(|(_, row)| row.id == app) else {
            return;
        };
        let state = self.state.borrow();
        let updated = self.app_row(
            &definition,
            state
                .history
                .get(app)
                .map(Vec::as_slice)
                .unwrap_or_default(),
            state.displayed.as_deref(),
        );
        drop(state);
        rows.set_row_data(index, updated);
    }

    /// Apply native policy only once the backend has actually created each HWND.
    pub(super) fn bind_native_windows(&self) {
        for surface in [
            Surface::Full,
            Surface::Compact,
            Surface::Icon,
            Surface::Popup,
        ] {
            self.with_window(surface, |window| {
                super::native::on_created(window, move |hwnd| {
                    with_controller(|c| c.native_created(surface, hwnd));
                });
            });
        }
    }

    pub(super) fn restore_full_maximized(&self) {
        let ui = self.ui();
        if ui.window().is_visible()
            && convert::hwnd(ui.window()).is_some()
            && self.state.borrow().full_maximized
        {
            self.state.borrow_mut().full_maximized = false;
            ui.window().set_maximized(true);
        }
    }

    pub(super) fn sync_caption_metrics(&self, kind: Kind) {
        let full = self.ui();
        let (window, metrics) = match kind {
            Kind::Full => (
                full.window(),
                Metrics {
                    height: full.get_caption_height(),
                    drag_end: full.get_drag_end(),
                    max_x: full.get_max_button_x(),
                    max_width: full.get_max_button_width(),
                },
            ),
            Kind::Compact => {
                let compact = &self.modes.compact;
                (
                    compact.window(),
                    Metrics {
                        height: compact.get_caption_height(),
                        drag_end: compact.get_drag_end(),
                        ..Default::default()
                    },
                )
            }
        };
        if let Some(hwnd) = convert::hwnd(window) {
            chrome::set_metrics(hwnd, metrics, window.scale_factor());
        }
    }

    pub(super) fn caption_minimize(&self, kind: Kind) {
        let ui = self.ui();
        let settings = self.settings().read().unwrap().clone();
        let (window, visible) = match kind {
            Kind::Full => (ui.window(), settings.taskbar_full),
            Kind::Compact => (self.modes.compact.window(), settings.taskbar_compact),
        };
        if let Some(hwnd) = convert::hwnd(window) {
            chrome::minimize(hwnd, visible);
        }
    }

    pub(super) fn install_full_chrome(&self, hwnd: isize) {
        chrome::install(hwnd, Kind::Full, |event| chrome_event(Kind::Full, event));
        self.sync_caption_metrics(Kind::Full);
    }

    /// Creates the tray icon.
    pub(super) fn create_tray(&self) {
        let tray = Tray::new(|command| {
            let _ = slint::invoke_from_event_loop(move || {
                with_controller(|c| c.tray_command(command));
            });
        });
        match tray {
            Ok(tray) => *self.tray.borrow_mut() = Some(tray),
            Err(e) => log::error!("cannot create the tray icon: {e:#}"),
        }
        self.refresh_tray();
    }

    fn tray_command(&self, command: TrayCommand) {
        match command {
            TrayCommand::Show => self.show_window(),
            TrayCommand::Mode(mode) => self.switch_mode(mode),
            TrayCommand::AlwaysOnTop => self.toggle_always_on_top(),
            TrayCommand::Autostart => {
                let mut s = self.settings().read().unwrap().clone();
                s.autostart = !s.autostart;
                self.apply_settings(s);
            }
            TrayCommand::SoftwareRendering => self.toggle_software_rendering(),
            TrayCommand::Update => self.update_command(),
            TrayCommand::Exit => self.request_exit(),
        }
    }

    /// Updates the tray badge, agent dot, tooltip, and check marks.
    pub(super) fn refresh_tray(&self) {
        let tray = self.tray.borrow();
        let Some(tray) = tray.as_ref() else { return };
        let st = self.state.borrow();
        let update = self.update_ready_version();
        tray.set_status(
            &st.aggregate,
            st.aggregate_busy,
            &st.agents,
            update.as_deref(),
        );
        let s = self.settings().read().unwrap().clone();
        let on_top = match st.mode {
            Mode::Full => false,
            Mode::Compact => s.always_on_top_compact,
            Mode::Icon => s.always_on_top_icon,
        };
        tray.set_checks(
            st.mode,
            on_top,
            s.autostart,
            s.renderer == crate::data::Renderer::Software,
        );
    }

    /// The active runs as "app · action".
    pub(super) fn active_names(&self) -> Vec<String> {
        self.manager()
            .active()
            .iter()
            .map(|r| {
                let i = r.info();
                format!("{} · {}", i.app_name, i.action_name)
            })
            .collect()
    }

    /// Exit through the tray: asks first when actions are running.
    pub(super) fn request_exit(&self) {
        let names = self.active_names();
        if names.is_empty() {
            self.exit_now();
            return;
        }
        let ui = self.ui();
        ui.set_exit_text(
            format!(
                "{} action(s) are still running: {}. They will be stopped.",
                names.len(),
                names.join(", ")
            )
            .into(),
        );
        self.state.borrow_mut().exit_reason = ExitReason::Exit;
        ui.set_exit_visible(true);
        self.switch_mode(Mode::Full);
    }

    pub(super) fn exit_answer(&self, answer: &str) {
        let ui = self.ui();
        ui.set_exit_visible(false);
        ui.set_exit_title("Exit RunBay?".into());
        ui.set_exit_button("Stop all and exit".into());
        ui.set_exit_cancel("Cancel".into());
        let reason = std::mem::take(&mut self.state.borrow_mut().exit_reason);
        self.end_full_for_dialog();
        if answer == "exit" {
            match reason {
                ExitReason::Exit => self.exit_now(),
                ExitReason::Update => self.install_update(),
                ExitReason::Renderer => self.restart_for_renderer(),
            }
        }
    }

    /// Starts RunBay again in the same mode and position, then ends this process. `prepare`
    /// runs after the active runs have stopped; `undo` runs when the new process cannot
    /// start, and RunBay stays open. `renderer` is passed on as `--renderer`.
    pub(super) fn restart(
        &self,
        renderer: Option<&str>,
        prepare: impl FnOnce(&std::path::Path) -> anyhow::Result<()>,
        undo: impl FnOnce(&std::path::Path),
    ) -> anyhow::Result<()> {
        let current = std::env::current_exe()?;
        self.save_window_state();
        self.manager().stop_all(Duration::from_secs(10));
        prepare(&current)?;
        let started = std::process::Command::new(&current)
            .args(restart_arguments(&self.restart_args, renderer))
            .spawn();
        if let Err(e) = started {
            undo(&current);
            return Err(e.into());
        }
        *self.tray.borrow_mut() = None;
        // Release the pipe so the new instance can take it over.
        let _ = slint::quit_event_loop();
        Ok(())
    }

    fn exit_now(&self) {
        self.save_window_state();
        self.manager().stop_all(Duration::from_secs(5));
        *self.tray.borrow_mut() = None;
        let _ = slint::quit_event_loop();
    }

    /// Restores the Full window position and size (moved onto a monitor when needed).
    pub(super) fn restore_full_window(&self) {
        let state = self.host.profiles.window_state();
        let ui = self.ui();
        if let Some(rect) = state.full {
            let rect = monitors::fit(rect, &monitors::work_areas());
            ui.window()
                .set_position(PhysicalPosition::new(rect.x, rect.y));
            ui.window()
                .set_size(PhysicalSize::new(rect.width, rect.height));
        }
        self.state.borrow_mut().full_maximized = state.full_maximized;
    }

    /// Writes the position and size of the Full window and the current mode.
    pub(super) fn save_window_state(&self) {
        let Ok(_gate) = self.profile_operation() else {
            return;
        };
        let ui = self.ui();
        let mut state = self.host.profiles.window_state();
        {
            let current = self.state.borrow();
            state.mode = current.mode;
            state.home_group = current.home.selected.clone();
            state.collapsed_groups.clone_from(&current.home.collapsed);
        }
        if let Some((rect, maximized)) = super::modes::placement(ui.window()) {
            state.full = Some(rect);
            state.full_maximized = maximized;
        }
        self.save_mode_windows(&mut state);
        if let Err(e) = self.host.profiles.save_window_state(&state) {
            log::warn!("cannot save the window state: {e:#}");
        }
    }

    /// Hides the Full window to the tray instead of closing it.
    pub(super) fn bind_close(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.ui().on_caption_minimize(move || {
            if let Some(c) = weak.upgrade() {
                c.caption_minimize(Kind::Full);
            }
        });
        let ui = self.ui().as_weak();
        self.ui().on_caption_close(move || {
            if let Some(ui) = ui.upgrade()
                && let Some(hwnd) = convert::hwnd(ui.window())
            {
                chrome::close(hwnd);
            }
        });
        let ui = self.ui().as_weak();
        self.ui().on_caption_maximize(move || {
            if let Some(ui) = ui.upgrade()
                && let Some(hwnd) = convert::hwnd(ui.window())
            {
                chrome::toggle_maximize(hwnd);
            }
        });
        let weak = Rc::downgrade(self);
        self.ui().on_caption_metrics_changed(move || {
            if let Some(c) = weak.upgrade() {
                c.sync_caption_metrics(Kind::Full);
            }
        });
        let weak = Rc::downgrade(self);
        self.ui().window().on_close_requested(move || {
            if let Some(c) = weak.upgrade() {
                c.save_window_state();
                c.hide_native(Surface::Full);
            }
            slint::CloseRequestResponse::KeepWindowShown
        });
    }

    pub(super) fn show_about(&self) {
        let ui = self.ui();
        ui.set_update_text(self.update_text().into());
        ui.set_about_visible(true);
    }

    /// Writes the bundled third-party notices next to the data and opens them.
    pub(super) fn open_notices(&self) {
        let path = self
            .host
            .profiles
            .runtime_path()
            .join("meta/THIRD-PARTY-NOTICES.md");
        let result = std::fs::write(&path, include_str!("../../THIRD-PARTY-NOTICES.md"))
            .map_err(anyhow::Error::from)
            .and_then(|_| platform::open_path(&path));
        self.report(result);
    }

    /// Connects icon drag-and-drop in every app list to the persisted app order.
    pub(super) fn bind_app_drag(self: &Rc<Self>) {
        let ui = self.ui();
        for drag in [
            ui.global::<crate::AppDrag>(),
            self.modes.compact.global::<crate::AppDrag>(),
            self.modes.icon.global::<crate::AppDrag>(),
            self.modes.popup.global::<crate::AppDrag>(),
        ] {
            let weak = Rc::downgrade(self);
            drag.on_reordered(move |source, target, after| {
                if let Some(c) = weak.upgrade() {
                    c.reorder_app(&source, &target, after);
                }
            });
        }
    }

    /// Inserts a dragged app before or after another app in the same group.
    fn reorder_app(&self, source: &str, target: &str, after: bool) {
        if source == target {
            return;
        }
        let Some(app) = self.app(source) else { return };
        let Some(destination) = self.app(target) else {
            return;
        };
        if app.group != destination.group {
            return;
        }
        let mut apps: Vec<_> = self
            .state
            .borrow()
            .apps
            .iter()
            .filter_map(|row| match row {
                LoadedApp::Ok(a) if a.group == app.group => Some(a.clone()),
                _ => None,
            })
            .collect();
        apps.sort_by_key(|a| a.order);
        let Some(index) = apps.iter().position(|a| a.id == source) else {
            return;
        };
        let moved = apps.remove(index);
        let Some(index) = apps.iter().position(|a| a.id == target) else {
            return;
        };
        apps.insert(index + usize::from(after), moved);
        self.persist_group_order(&apps);
    }

    /// Moves an app up (`-1`) or down (`1`) within its group.
    pub(super) fn move_app(&self, id: &str, delta: i32) {
        let Some(app) = self.app(id) else { return };
        let mut same: Vec<_> = self
            .state
            .borrow()
            .apps
            .iter()
            .filter_map(|a| match a {
                LoadedApp::Ok(x) if x.group == app.group => Some(x.clone()),
                _ => None,
            })
            .collect();
        same.sort_by_key(|a| a.order);
        let Some(pos) = same.iter().position(|a| a.id == id) else {
            return;
        };
        let target = pos as i64 + delta as i64;
        if target < 0 || target as usize >= same.len() {
            return;
        }
        same.swap(pos, target as usize);
        self.persist_group_order(&same);
    }

    fn persist_group_order(&self, apps: &[crate::data::AppDef]) {
        let Ok(_gate) = self.profile_data_operation() else {
            return;
        };
        let store = self.store();
        let _mutation = store.app_mutation();
        for (index, entry) in apps.iter().enumerate() {
            let LoadedApp::Ok(mut app) = self.store().load_app(&entry.id) else {
                continue;
            };
            let order = (index as i32 + 1) * 10;
            if app.order != order {
                app.order = order;
                if let Err(error) = self.store().save_app(&app) {
                    self.snackbar(format!("{error:#}"));
                    break;
                }
            }
        }
        self.reload_apps();
    }

    /// Gives the Full window keyboard focus in front of other windows.
    pub(super) fn focus_full(&self) {
        self.with_window(Surface::Full, |window| {
            if !window.is_visible() && convert::hwnd(window).is_none() {
                // The monitors may have changed while the window was hidden.
                let rect = super::modes::window_rect(window);
                let fitted = monitors::fit(rect, &monitors::work_areas());
                if rect.width > 0 && fitted != rect {
                    window.set_position(PhysicalPosition::new(fitted.x, fitted.y));
                    window.set_size(PhysicalSize::new(fitted.width, fitted.height));
                }
            }
        });
        self.show_native(Surface::Full);
        self.apply_taskbar_buttons();
        self.restore_full_maximized();
        self.bring_to_front(Surface::Full);
    }
}

#[cfg(test)]
mod tests {
    use super::restart_arguments;

    #[test]
    fn a_restart_keeps_the_data_folder_and_only_a_given_renderer() {
        let kept = ["--data-dir".to_string(), "data".to_string()];
        assert_eq!(
            restart_arguments(&kept, None),
            ["--updated", "--data-dir", "data"]
        );
        assert_eq!(
            restart_arguments(&kept, Some("software")),
            ["--updated", "--data-dir", "data", "--renderer", "software"]
        );
    }
}
