//! Profile selectors, settings forms, and the GUI side of context transitions.

use std::rc::Rc;
use std::sync::MutexGuard;
use std::sync::mpsc::Sender;

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use super::{Controller, modes::PopupState, with_controller};
use crate::data::Mode;
use crate::data::profiles::{
    AddKind, CopySelection, Deletion, ProfileEdit, ProfileStatus, Reservation, StartupMode, Target,
};
use crate::{ProfileBridge, ProfileRow};

type Reply = Sender<Result<Value>>;

#[derive(Default)]
pub(super) struct ProfileUi {
    rows: Vec<ProfileStatus>,
    edit: Option<Target>,
    pending: Option<Transition>,
    remove: Option<(Target, Option<Deletion>)>,
    busy: bool,
}

impl ProfileUi {
    pub(super) fn is_busy(&self) -> bool {
        self.busy
    }
}

struct Transition {
    target: Target,
    edit: Option<ProfileEdit>,
    reload: bool,
    stop: bool,
    affected: String,
    runs: usize,
    reservation: Reservation,
    reply: Option<Reply>,
}

impl Controller {
    pub(super) fn profile_operation(&self) -> Result<MutexGuard<'_, ()>> {
        ensure!(
            !self.profile_ui.borrow().busy,
            "A profile operation is pending."
        );
        self.host.profiles.operation()
    }

    pub(super) fn profile_data_operation(&self) -> Result<MutexGuard<'_, ()>> {
        let gate = self.profile_operation()?;
        self.host
            .profiles
            .check_open(&self.runtime.borrow().target)?;
        Ok(gate)
    }

    fn profile_bridges(&self, f: impl Fn(ProfileBridge<'_>)) {
        f(self.ui().global());
        if let Some(window) = self.modes.compact() {
            f(window.global());
        }
        if let Some(window) = self.modes.popup() {
            f(window.global());
        }
    }

    /// Copies the profile selector of the Full window to a new Compact window or popup.
    pub(super) fn fill_profile_bridge(&self, surface: super::modes::Surface) {
        use super::modes::Surface;
        let bridge: ProfileBridge<'_> = match surface {
            Surface::Compact => match self.modes.compact() {
                Some(window) => window.global(),
                None => return,
            },
            Surface::Popup => match self.modes.popup() {
                Some(window) => window.global(),
                None => return,
            },
            Surface::Full | Surface::Icon => return,
        };
        let ui = self.ui();
        let full = ui.global::<ProfileBridge>();
        bridge.set_fixed(full.get_fixed());
        bridge.set_active_name(full.get_active_name());
        bridge.set_names(full.get_names());
        bridge.set_folders(full.get_folders());
        bridge.set_menu_labels(full.get_menu_labels());
        bridge.set_menu_details(full.get_menu_details());
        bridge.set_active_index(full.get_active_index());
        bridge.set_opened(full.get_opened());
        bridge.set_selected_index(full.get_active_index().max(0));
        bridge.set_startup_mode(full.get_startup_mode());
        bridge.set_startup_index(full.get_startup_index());
        bridge.set_can_restore(full.get_can_restore());
        bridge.set_error(full.get_error());
        bridge.set_busy(full.get_busy());
    }

    pub(super) fn refresh_profiles(&self) {
        let profiles = &self.host.profiles;
        let rows = profiles.list();
        let active = rows.iter().position(|p| p.active).map_or(-1, |i| i as i32);
        let active_name = rows
            .iter()
            .find(|p| p.active)
            .map_or("Choose profile", |p| p.profile.name.as_str());
        let startup = rows
            .iter()
            .position(|p| p.startup_default)
            .map_or(active.max(0), |i| i as i32);
        let names: Vec<SharedString> = rows
            .iter()
            .map(|p| p.profile.name.as_str().into())
            .collect();
        let folders: Vec<SharedString> = rows
            .iter()
            .map(|p| p.profile.folder.to_string_lossy().as_ref().into())
            .collect();
        let mut labels = names.clone();
        labels.push("Reload profile".into());
        labels.push("Manage profiles…".into());
        if !profiles.fixed() {
            labels.push("Add profile…".into());
        }
        let detail: Vec<SharedString> = rows
            .iter()
            .map(|p| {
                match (p.startup_default, p.available) {
                    (true, true) => "Startup default",
                    (true, false) => "Default · Unavailable",
                    (false, false) => "Unavailable",
                    _ => "",
                }
                .into()
            })
            .collect();
        let error = profiles.error().unwrap_or_default();
        let config = profiles.configuration();
        self.profile_bridges(|bridge| {
            bridge.set_fixed(profiles.fixed());
            bridge.set_active_name(active_name.into());
            bridge.set_names(model(names.clone()));
            bridge.set_folders(model(folders.clone()));
            bridge.set_menu_labels(model(labels.clone()));
            bridge.set_menu_details(model(detail.clone()));
            bridge.set_active_index(active);
            bridge.set_opened(active >= 0);
            bridge.set_selected_index(active.max(0));
            bridge.set_startup_mode(i32::from(config.startup_mode == StartupMode::Default));
            bridge.set_startup_index(startup);
            bridge.set_can_restore(profiles.can_restore());
            bridge.set_error(error.as_str().into());
        });
        self.profile_ui.borrow_mut().rows = rows;
        self.filter_profiles(&self.ui().global::<ProfileBridge>().get_query());
    }

    fn filter_profiles(&self, query: &str) {
        let query = query.trim().to_lowercase();
        let ui = self.ui();
        let bridge = ui.global::<ProfileBridge>();
        let fixed = self.host.profiles.fixed();
        let state = self.profile_ui.borrow();
        let rows = state
            .rows
            .iter()
            .filter(|p| {
                p.profile.name.to_lowercase().contains(&query)
                    || p.profile
                        .description
                        .as_deref()
                        .unwrap_or_default()
                        .to_lowercase()
                        .contains(&query)
                    || p.profile
                        .folder
                        .to_string_lossy()
                        .to_lowercase()
                        .contains(&query)
            })
            .map(|p| {
                let mut operations = Vec::new();
                if !fixed {
                    operations.push(if p.available { "Edit" } else { "Locate folder" });
                }
                if p.available {
                    operations.push("Reload");
                    if !p.active {
                        operations.push("Set as active");
                    }
                    if !fixed {
                        operations.push("Copy from this profile");
                    }
                }
                if !fixed && !p.active && !p.startup_default && state.rows.len() > 1 {
                    operations.push("Remove");
                }
                ProfileRow {
                    id: p.profile.id.as_str().into(),
                    name: p.profile.name.as_str().into(),
                    description: p.profile.description.as_deref().unwrap_or_default().into(),
                    folder: p.profile.folder.to_string_lossy().as_ref().into(),
                    available: p.available,
                    active: p.active,
                    startup_default: p.startup_default,
                    error: p.error.as_deref().unwrap_or_default().into(),
                    operations: model(operations.into_iter().map(SharedString::from).collect()),
                }
            })
            .collect();
        bridge.set_rows(model(rows));
    }

    fn profile_busy(&self, busy: bool) {
        self.profile_ui.borrow_mut().busy = busy;
        self.profile_bridges(|bridge| bridge.set_busy(busy));
    }

    pub(super) fn open_profiles(&self, add: bool) {
        // Keep a draft reachable through its Save/Discard/Cancel prompt.
        if self.editor.borrow().is_some() {
            self.snackbar("Finish editing the app before opening profile settings.".into());
            return;
        }
        if self.host.profiles.error().is_some() {
            self.show_full_for_dialog();
        } else if self.state.borrow().mode != Mode::Full {
            self.switch_mode(Mode::Full);
        }
        self.ui().global::<ProfileBridge>().set_category(3);
        self.open_settings();
        if add {
            self.profile_form(None, None);
        }
    }

    fn profile_form(&self, id: Option<&str>, copy: Option<&str>) {
        let ui = self.ui();
        let bridge = ui.global::<ProfileBridge>();
        let result = (|| -> Result<()> {
            ensure!(
                !self.host.profiles.fixed(),
                "The profile inventory is fixed by --data-dir."
            );
            let active_index = bridge.get_active_index().max(0);
            self.profile_ui.borrow_mut().edit = id
                .map(|id| self.host.profiles.capture(Some(id)))
                .transpose()?;
            bridge.set_form_kind(if copy.is_some() { 2 } else { 0 });
            let source = copy
                .and_then(|id| {
                    self.profile_ui
                        .borrow()
                        .rows
                        .iter()
                        .position(|p| p.profile.id == id)
                })
                .map_or(active_index, |i| i as i32);
            bridge.set_source_index(source);
            let pick = CopySelection::default();
            bridge.set_copy_settings(pick.settings);
            bridge.set_copy_apps(pick.apps);
            bridge.set_copy_actions(pick.actions);
            bridge.set_copy_scripts(pick.scripts);
            bridge.set_copy_groups(pick.groups);
            bridge.set_copy_icons(pick.icons);
            bridge.set_copy_history(pick.history);
            bridge.set_form_error("".into());
            if let Some(id) = id {
                let p = self.host.profiles.get(id)?.profile;
                bridge.set_form("edit".into());
                bridge.set_form_context(format!("{} ({})", p.name, p.id).into());
                bridge.set_form_name(p.name.into());
                bridge.set_form_description(p.description.unwrap_or_default().into());
                bridge.set_form_folder(p.folder.to_string_lossy().as_ref().into());
            } else {
                bridge.set_form("add".into());
                bridge.set_form_context("".into());
                bridge.set_form_name("".into());
                bridge.set_form_description("".into());
                bridge.set_form_folder("".into());
            }
            Ok(())
        })();
        self.report(result);
    }

    fn save_profile_form(&self) {
        let ui = self.ui();
        let bridge = ui.global::<ProfileBridge>();
        let edit = ProfileEdit {
            name: bridge.get_form_name().to_string(),
            description: crate::data::optional_description(&bridge.get_form_description()),
            folder: bridge.get_form_folder().as_str().into(),
        };
        let form_target = self.profile_ui.borrow().edit.clone();
        if let Some(target) = form_target {
            self.request_profile(target, Some(edit), false, None, None);
            return;
        }
        let kind = bridge.get_form_kind();
        let source = self.profile_id(bridge.get_source_index());
        let apps = bridge.get_copy_apps();
        let actions = apps && bridge.get_copy_actions();
        let selection = CopySelection {
            settings: bridge.get_copy_settings(),
            apps,
            actions,
            scripts: actions && bridge.get_copy_scripts(),
            groups: bridge.get_copy_groups(),
            icons: apps && bridge.get_copy_icons(),
            history: apps && bridge.get_copy_history(),
        };
        let service = self.host.profiles.clone();
        self.profile_busy(true);
        std::thread::spawn(move || {
            let result = (|| {
                let _gate = service.operation()?;
                let kind = match kind {
                    1 => AddKind::Existing,
                    2 => AddKind::Copy(
                        source.as_deref().context("Choose a source profile.")?,
                        selection,
                    ),
                    _ => AddKind::New,
                };
                service.add(edit, kind)
            })();
            let _ = slint::invoke_from_event_loop(move || {
                with_controller(|c| c.finish_profile_edit(result.map(|p| p.profile.id)))
            });
        });
    }

    fn finish_profile_edit(&self, result: Result<String>) {
        self.profile_busy(false);
        let ui = self.ui();
        let bridge = ui.global::<ProfileBridge>();
        self.refresh_profiles();
        match result {
            Ok(id) => {
                bridge.set_form("".into());
                let index = self
                    .profile_ui
                    .borrow()
                    .rows
                    .iter()
                    .position(|p| p.profile.id == id);
                if let Some(index) = index {
                    bridge.set_selected_index(index as i32);
                }
            }
            Err(e) => bridge.set_form_error(format!("{e:#}").into()),
        }
    }

    fn profile_id(&self, index: i32) -> Option<String> {
        self.profile_ui
            .borrow()
            .rows
            .get(index as usize)
            .map(|p| p.profile.id.clone())
    }

    fn choose_profile(&self, id: Option<&str>, reload: bool) {
        let result = self.host.profiles.capture(id);
        match result {
            Ok(target) => self.request_profile(target, None, reload, None, None),
            Err(e) => self.snackbar(format!("{e:#}")),
        }
    }

    pub(super) fn request_profile(
        &self,
        target: Target,
        edit: Option<ProfileEdit>,
        reload: bool,
        stop: Option<bool>,
        reply: Option<Reply>,
    ) {
        if self.profile_ui.borrow().busy {
            self.profile_error(
                anyhow::anyhow!("A profile operation is pending."),
                reply,
                edit.is_some(),
            );
            return;
        }
        let service = self.host.profiles.clone();
        let reservation = match service.reserve() {
            Ok(reservation) => reservation,
            Err(e) => {
                self.profile_error(e, reply, edit.is_some());
                return;
            }
        };
        self.profile_busy(true);
        std::thread::spawn(move || {
            let checked = service.preflight(&target, edit.as_ref(), reload).and_then(|(affected, runs, replaces)| {
                if stop == Some(false) && !runs.is_empty() {
                    bail!("Profile \"{affected}\" has {} active run(s): {}. Pass stop_running: true to stop them.", runs.len(), runs.join(", "));
                }
                Ok((affected, runs.len(), replaces))
            });
            let _ = slint::invoke_from_event_loop(move || {
                with_controller(|c| match checked {
                    Ok((affected, runs, replaces)) => c.after_profile_preflight(
                        Transition {
                            target,
                            edit,
                            reload,
                            stop: stop.unwrap_or(false),
                            affected,
                            runs,
                            reservation,
                            reply,
                        },
                        replaces,
                    ),
                    Err(e) => {
                        drop(reservation);
                        c.profile_busy(false);
                        c.profile_error(e, reply, edit.is_some());
                    }
                })
            });
        });
    }

    fn after_profile_preflight(&self, transition: Transition, replaces: bool) {
        if replaces && self.profile_draft_dirty() {
            let ui = self.ui();
            let bridge = ui.global::<ProfileBridge>();
            bridge.set_dialog("draft".into());
            bridge.set_dialog_message(
                format!(
                    "Save or discard the changes in {} before changing profiles.",
                    transition.affected
                )
                .into(),
            );
            bridge.set_dialog_action("Save".into());
            self.profile_ui.borrow_mut().pending = Some(transition);
            self.show_full_for_dialog();
        } else {
            self.confirm_or_transition(transition);
        }
    }

    fn confirm_or_transition(&self, transition: Transition) {
        if transition.runs > 0 && !transition.stop {
            let ui = self.ui();
            let bridge = ui.global::<ProfileBridge>();
            bridge.set_dialog("stop".into());
            bridge.set_dialog_message(
                format!(
                    "{} has {} active run(s). Stop all managed processes before continuing?",
                    transition.affected, transition.runs
                )
                .into(),
            );
            bridge.set_dialog_action(
                if transition.reload {
                    "Stop all and reload"
                } else {
                    "Stop all and switch"
                }
                .into(),
            );
            self.profile_ui.borrow_mut().pending = Some(transition);
            self.show_full_for_dialog();
            return;
        }
        let service = self.host.profiles.clone();
        std::thread::spawn(move || {
            let Transition {
                target,
                edit,
                reload,
                stop,
                reservation,
                reply,
                ..
            } = transition;
            let editing = edit.is_some();
            let result = service
                .reserved_operation(&reservation)
                .and_then(|_gate| service.transition(&target, edit, reload, stop));
            let runtime = service.current();
            drop(reservation);
            let _ = slint::invoke_from_event_loop(move || {
                with_controller(|c| {
                    c.profile_busy(false);
                    match result {
                        Ok(status) => {
                            if runtime.target != c.runtime.borrow().target {
                                c.replace_profile(runtime);
                            }
                            if editing && reply.is_none() {
                                c.finish_profile_edit(Ok(status.profile.id.clone()));
                            }
                            c.refresh_profiles();
                            if let Some(reply) = reply {
                                let _ = reply.send(Ok(serde_json::to_value(status).unwrap()));
                            }
                        }
                        Err(e) => c.profile_error(e, reply, editing),
                    }
                    c.end_full_for_dialog();
                })
            });
        });
    }

    fn profile_error(&self, error: anyhow::Error, reply: Option<Reply>, editing: bool) {
        if let Some(reply) = reply {
            let _ = reply.send(Err(error));
        } else if editing {
            self.ui()
                .global::<ProfileBridge>()
                .set_form_error(format!("{error:#}").into());
        } else {
            self.snackbar(format!("{error:#}"));
        }
    }

    fn answer_profile(&self, answer: &str) {
        let ui = self.ui();
        let bridge = ui.global::<ProfileBridge>();
        let dialog = bridge.get_dialog();
        bridge.set_dialog("".into());
        if dialog == "remove" {
            self.answer_remove(answer);
            return;
        }
        let pending = self.profile_ui.borrow_mut().pending.take();
        let Some(mut transition) = pending else {
            return;
        };
        if answer == "cancel" {
            self.profile_busy(false);
            if let Some(reply) = transition.reply {
                let _ = reply.send(Err(anyhow::anyhow!("Profile transition cancelled.")));
            }
            self.end_full_for_dialog();
            return;
        }
        if dialog == "draft"
            && answer == "confirm"
            && let Err(e) = self.save_profile_draft()
        {
            self.profile_busy(false);
            self.profile_error(e, transition.reply, false);
            self.end_full_for_dialog();
            return;
        }
        if dialog == "stop" {
            transition.stop = true;
        }
        self.confirm_or_transition(transition);
    }

    fn replace_profile(&self, runtime: crate::data::profiles::Runtime) {
        let ui = self.ui();
        let settings_were_open = ui.get_page() == "settings";
        *self.runtime.borrow_mut() = runtime;
        let recovered = std::mem::take(&mut self.state.borrow_mut().recovering);
        self.editor.borrow_mut().take();
        let window = self.host.profiles.window_state();
        {
            let mut state = self.state.borrow_mut();
            state.expanded_folders = window.expanded_folders;
            state.home = super::home::HomeView::new(window.home_group, window.collapsed_groups);
            state.action_filters.clear();
            state.history_action_keys.clear();
            state.pending_ask = None;
            state.confirm_app = None;
            state.selection_click = None;
            state.undo = None;
            state.confirmations.clear();
            state.popup = PopupState::default();
            state.stored_steps.clear();
            state.snackbar_generation = state.snackbar_generation.wrapping_add(1);
        }
        ui.set_ask_visible(false);
        ui.set_confirm_visible(false);
        ui.set_agent_ask_visible(false);
        ui.set_history_open(false);
        ui.set_snackbar_undo(false);
        ui.set_snackbar("".into());
        ui.invoke_clear_profile_view();
        self.each_mini(|bridge| {
            bridge.set_output(ModelRc::from(self.state.borrow().popup.output.clone()));
            bridge.set_snackbar_undo(false);
            bridge.set_snackbar("".into());
        });
        if settings_were_open {
            self.open_settings();
        } else {
            ui.set_page("".into());
        }
        self.display(None);
        self.refresh_popup_header();
        self.reload_apps();
        self.apply_theme();
        self.apply_mode_settings();
        self.sync_clock();
        self.subscribe_profile();
        if recovered {
            self.show_window();
        }
    }

    pub(super) fn subscribe_profile(&self) {
        let runtime = self.runtime.borrow();
        let target = runtime.target.clone();
        runtime.manager.subscribe(move |event| {
            let event = event.clone();
            let target = target.clone();
            let _ = slint::invoke_from_event_loop(move || {
                with_controller(|c| {
                    if c.runtime.borrow().target == target {
                        c.on_event(event);
                    }
                })
            });
        });
    }

    fn open_remove(&self, id: &str) -> Result<()> {
        let service = &self.host.profiles;
        let _gate = self.profile_operation()?;
        let target = service.capture(Some(id))?;
        let (profile, _) = service.removal(&target, false)?;
        self.profile_ui.borrow_mut().remove = Some((target, None));
        let ui = self.ui();
        let bridge = ui.global::<ProfileBridge>();
        bridge.set_form_error("".into());
        bridge.set_delete_folder(false);
        bridge.set_dialog("remove".into());
        bridge.set_dialog_action("Unregister".into());
        bridge.set_dialog_message(
            format!(
                "{} ({})\n{}",
                profile.name,
                profile.id,
                profile.folder.display()
            )
            .into(),
        );
        Ok(())
    }

    fn remove_choice(&self, choice: bool) {
        let ui = self.ui();
        let bridge = ui.global::<ProfileBridge>();
        let mut state = self.profile_ui.borrow_mut();
        let Some((target, deletion)) = &mut state.remove else {
            return;
        };
        if choice {
            let result = self
                .host
                .profiles
                .operation()
                .and_then(|_gate| self.host.profiles.removal(target, true));
            match result {
                Ok((_, identity)) => {
                    *deletion = identity;
                    bridge.set_dialog_action("Delete folder".into());
                }
                Err(e) => {
                    bridge.set_delete_folder(false);
                    bridge.set_form_error(format!("{e:#}").into());
                }
            }
        } else {
            *deletion = None;
            bridge.set_dialog_action("Unregister".into());
            bridge.set_form_error("".into());
        }
    }

    fn answer_remove(&self, answer: &str) {
        let removal = self.profile_ui.borrow_mut().remove.take();
        if answer != "confirm" {
            return;
        }
        let Some((target, deletion)) = removal else {
            return;
        };
        let service = self.host.profiles.clone();
        self.profile_busy(true);
        std::thread::spawn(move || {
            let result = service
                .operation()
                .and_then(|_gate| service.remove(&target, deletion));
            let _ = slint::invoke_from_event_loop(move || {
                with_controller(|c| {
                    c.profile_busy(false);
                    c.refresh_profiles();
                    c.report(result);
                })
            });
        });
    }

    /// Connects the profile selector of one window.
    pub(super) fn bind_profile_menu(self: &Rc<Self>, bridge: ProfileBridge<'_>) {
        let weak = Rc::downgrade(self);
        bridge.on_menu(move |index| {
            let Some(c) = weak.upgrade() else {
                return;
            };
            let count = c.profile_ui.borrow().rows.len() as i32;
            if let Some(id) = c.profile_id(index) {
                c.choose_profile(Some(&id), false);
            } else if index == count {
                c.choose_profile(None, true);
            } else if index == count + 1 {
                c.open_profiles(false);
            } else if index == count + 2 {
                c.open_profiles(true);
            }
        });
    }

    pub(super) fn bind_profiles(self: &Rc<Self>) {
        let ui = self.ui();
        self.bind_profile_menu(ui.global());
        let bridge = ui.global::<ProfileBridge>();
        let weak = Rc::downgrade(self);
        bridge.on_activate(move |index| {
            if let Some(c) = weak.upgrade()
                && let Some(id) = c.profile_id(index)
            {
                c.choose_profile(Some(&id), false);
            }
        });
        let weak = Rc::downgrade(self);
        bridge.on_search(move |query| {
            if let Some(c) = weak.upgrade() {
                c.filter_profiles(&query);
            }
        });
        let weak = Rc::downgrade(self);
        bridge.on_add(move || {
            if let Some(c) = weak.upgrade() {
                c.profile_form(None, None);
            }
        });
        let weak = Rc::downgrade(self);
        bridge.on_row_action(move |id, action| {
            let Some(c) = weak.upgrade() else {
                return;
            };
            match action.as_str() {
                "Edit" | "Locate folder" => c.profile_form(Some(&id), None),
                "Reload" => c.choose_profile(Some(&id), true),
                "Set as active" => c.choose_profile(Some(&id), false),
                "Copy from this profile" => c.profile_form(None, Some(&id)),
                "Remove" => c.report(c.open_remove(&id)),
                _ => {}
            }
        });
        let weak = Rc::downgrade(self);
        bridge.on_choose_folder(move || {
            if let Some(c) = weak.upgrade()
                && let Some(path) = crate::platform::dialogs::pick_folder(
                    super::convert::hwnd(c.ui().window()),
                    "Data folder",
                )
            {
                c.ui()
                    .global::<ProfileBridge>()
                    .set_form_folder(path.to_string_lossy().as_ref().into());
            }
        });
        let weak = Rc::downgrade(self);
        bridge.on_save_form(move || {
            if let Some(c) = weak.upgrade() {
                c.save_profile_form();
            }
        });
        let weak = Rc::downgrade(self);
        bridge.on_cancel_form(move || {
            if let Some(c) = weak.upgrade() {
                c.profile_ui.borrow_mut().edit = None;
                c.ui().global::<ProfileBridge>().set_form("".into());
            }
        });
        let weak = Rc::downgrade(self);
        bridge.on_startup(move |mode, index| {
            if let Some(c) = weak.upgrade() {
                let id = c.profile_id(index);
                let result = c.profile_operation().and_then(|_gate| {
                    c.host.profiles.set_startup(
                        if mode == 0 {
                            StartupMode::Last
                        } else {
                            StartupMode::Default
                        },
                        id.as_deref(),
                    )
                });
                c.refresh_profiles();
                c.report(result);
            }
        });
        let weak = Rc::downgrade(self);
        bridge.on_answer(move |answer| {
            if let Some(c) = weak.upgrade() {
                c.answer_profile(&answer);
            }
        });
        let weak = Rc::downgrade(self);
        bridge.on_delete_choice(move |enabled| {
            if let Some(c) = weak.upgrade() {
                c.remove_choice(enabled);
            }
        });
        let weak = Rc::downgrade(self);
        bridge.on_restore(move || {
            if let Some(c) = weak.upgrade() {
                let result = c
                    .profile_operation()
                    .and_then(|_gate| c.host.profiles.restore());
                c.refresh_profiles();
                c.report(result);
            }
        });
    }
}

fn model<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(rows))
}
