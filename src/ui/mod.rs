//! The GUI process: window setup, the controller that maps data and runs to the Slint
//! models, and the pipe server for single instance activation and agents.

mod agent;
mod convert;
mod editor;
mod groups;
mod history;
mod home;
mod lifecycle;
mod mcp_setup;
mod modes;
mod native;
mod output_model;
mod output_selection;
mod profiles;
mod renderer;
mod selection;
mod settings;
mod steps;
mod updates;
#[cfg(test)]
mod window_tests;

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{BufReader, Write};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use anyhow::{Context, Result};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::data::profiles::{Profiles, Runtime};
use crate::data::{ActionKind, AppDef, Groups, LoadedApp, RunRecord, Settings, Store, ThemePref};
use crate::ipc::host::Host;
use crate::ipc::{self, Hello, pipe::PipeListener};
use crate::platform;
use crate::runner::{OutputLine, Run, RunEvent, RunManager, RunRequest, StartOutcome};
use crate::{ActionButton, AppRow, MainWindow, RunRow};

/// How RunBay was started.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// The data folder.
    pub data_dir: PathBuf,
    /// Started by Windows or an agent (`--autostart`), not by the user.
    pub autostart: bool,
    /// Restarted by RunBay itself (`--updated`), for an update or another rendering mode.
    pub restarted: bool,
    /// Development option for tests: serve the pipe without a window.
    pub headless: bool,
    /// `data_dir` was given with `--data-dir` (kept when restarting after an update).
    pub custom_data_dir: bool,
    /// Rendering mode of this session (`--renderer`), as typed.
    pub renderer: Option<String>,
    /// Development option: windows open without taking the focus.
    pub no_activate: bool,
    /// Development option: show every mode once after startup.
    pub visit_modes: bool,
}

/// Runs the GUI until the window closes. `listener` is the bound single instance pipe.
pub fn run(options: Options, listener: PipeListener) -> Result<()> {
    let profiles = if options.custom_data_dir {
        let store = Store::open(&options.data_dir)?;
        store.empty_trash();
        store.repair_tied_app_order();
        let settings = store.load_settings();
        let manager = RunManager::new(store.clone(), settings.output_line_limit);
        manager.startup_cleanup();
        Profiles::isolated(store, manager, Arc::new(RwLock::new(settings)))
    } else {
        Profiles::open(
            Box::new(platform::profile_registry::Registry::production()),
            &Store::default_root(),
            Profiles::runtime_root()?,
            std::env::current_exe()?,
        )
    };
    if let Err(e) = crate::mcp::cache::refresh(profiles.runtime_path()) {
        log::warn!("cannot refresh MCP discovery cache: {e:#}");
    }
    if options.headless {
        let host = Host::with_profiles(profiles, Arc::new(agent::HeadlessAgent));
        listener.serve(move |pipe| handle_connection(&host, pipe));
        return Ok(());
    }
    let marker = renderer::StartMarker::new(profiles.runtime_path());
    let failed_start = marker.take_failed();
    let saved_renderer = profiles.current().settings.read().unwrap().renderer;
    let choice = renderer::choose(options.renderer.as_deref(), failed_start, saved_renderer);
    platform::set_no_activate(options.no_activate);
    let active_renderer = renderer::select_backend(choice.renderer, options.no_activate);
    log::info!(
        "{} rendering{}",
        active_renderer.label(),
        if choice.fallback {
            " after a failed hardware start"
        } else {
            ""
        }
    );
    let host = Host::with_profiles(profiles.clone(), Arc::new(agent::UiAgent));
    let window = MainWindow::new().context("cannot create the window")?;
    window.set_version(crate::VERSION.into());
    let window_state = profiles.window_state();
    let controller = Rc::new_cyclic(|this| Controller {
        this: this.clone(),
        window: window.as_weak(),
        runtime: RefCell::new(profiles.current()),
        profile_ui: RefCell::new(profiles::ProfileUi::default()),
        host: host.clone(),
        editor: RefCell::new(None),
        tray: RefCell::new(None),
        modes: modes::ModeWindows::default(),
        popup_timer: RefCell::new(None),
        update: RefCell::new(updates::UpdateUi::default()),
        update_timer: RefCell::new(None),
        clock_timer: RefCell::new(None),
        renderer: renderer::Session::new(active_renderer, options.renderer.clone(), marker),
        pending_front: std::cell::Cell::new(None),
        restart_args: if options.custom_data_dir {
            vec![
                "--data-dir".to_string(),
                options.data_dir.to_string_lossy().into_owned(),
            ]
        } else {
            Vec::new()
        },
        icon_timer: RefCell::new(None),
        state: RefCell::new(State {
            output: Rc::default(),
            recovering: profiles.error().is_some(),
            expanded_folders: window_state.expanded_folders,
            home: home::HomeView::new(window_state.home_group, window_state.collapsed_groups),
            ..State::default()
        }),
    });
    controller.apply_theme();
    window.set_output(ModelRc::from(controller.state.borrow().output.clone()));
    CONTROLLER.with(|c| *c.borrow_mut() = Some(controller.clone()));
    controller.reload_apps();
    controller.bind_callbacks(&window);
    controller.bind_editor();
    controller.bind_app_drag(window.global());
    controller.bind_home();
    controller.bind_groups();
    controller.bind_action_tree(window.global());
    controller.bind_settings();
    controller.bind_profiles();
    controller.refresh_profiles();
    controller.bind_history();
    controller.bind_close();
    controller.bind_native_window(modes::Surface::Full);
    controller.bind_modes();
    controller.bind_output_bridge(window.global());
    controller.bind_updates();
    controller.restore_full_window();
    controller.state.borrow_mut().mode = profiles.window_state().mode;
    controller.create_tray();
    if !options.custom_data_dir && controller.settings().read().unwrap().autostart {
        // Keeps the registry path right when the executable moved.
        controller.sync_autostart();
    }

    controller.subscribe_profile();
    if profiles.error().is_some() {
        controller.open_profiles(false);
    }

    std::thread::Builder::new()
        .name("runbay-pipe".into())
        .spawn(move || listener.serve(move |pipe| handle_connection(&host, pipe)))
        .context("cannot start the pipe server")?;

    if profiles.error().is_none() {
        let start_minimized = controller.settings().read().unwrap().start_minimized;
        let has_tray = controller.tray.borrow().is_some();
        if starts_in_tray(
            start_minimized,
            options.restarted,
            has_tray,
            choice.fallback,
        ) {
            controller.start_in_tray();
        } else {
            controller.show_window();
        }
    }
    if choice.fallback {
        controller.explain_fallback();
    }
    if options.visit_modes {
        controller.visit_modes();
    }
    controller.start_update_checks();
    // A window that cannot be created ends the process with the failed-start marker in
    // place, so the next start uses Software.
    let shown = match controller.renderer.take_failure() {
        Some(e) => Err(anyhow::anyhow!(e)),
        None => slint::run_event_loop_until_quit()
            .context("the event loop failed")
            .and_then(|()| match controller.renderer.take_failure() {
                Some(e) => Err(anyhow::anyhow!(e)),
                None => Ok(()),
            }),
    };
    profiles.current().manager.stop_all(Duration::from_secs(5));
    shown.context("RunBay cannot draw its window")?;
    controller.renderer.finished();
    Ok(())
}

/// Whether RunBay starts without a window. A restart from within RunBay returns to the
/// window, and so does a start that has something to explain or no tray icon to open
/// RunBay from.
fn starts_in_tray(
    start_minimized: bool,
    restarted: bool,
    has_tray: bool,
    renderer_fallback: bool,
) -> bool {
    start_minimized && !restarted && has_tray && !renderer_fallback
}

fn handle_connection(host: &Arc<Host>, pipe: crate::ipc::pipe::PipeFile) {
    let mut reader = BufReader::new(pipe);
    match ipc::read_hello(&mut reader) {
        Ok(Some(Hello::Activate)) => {
            let _ = slint::invoke_from_event_loop(|| with_controller(|c| c.show_window()));
            let _ = reader.get_mut().write_all(b"{\"ok\":true}\n");
        }
        Ok(Some(hello)) => host.serve(hello, reader),
        Ok(None) => {}
        Err(e) => log::warn!("bad pipe message: {e:#}"),
    }
}

thread_local! {
    static CONTROLLER: RefCell<Option<Rc<Controller>>> = const { RefCell::new(None) };
}

fn with_controller(f: impl FnOnce(&Rc<Controller>)) {
    let controller = CONTROLLER.with(|c| c.borrow().clone());
    if let Some(c) = controller {
        f(&c);
    }
}

#[derive(Default)]
struct State {
    /// Startup recovery temporarily shows Full before opening the saved mode.
    recovering: bool,
    apps: Vec<LoadedApp>,
    expanded_folders: std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
    action_filters: HashMap<String, String>,
    images: RefCell<HashMap<PathBuf, Option<slint::Image>>>,
    history_action_keys: Vec<(bool, String)>,
    groups: Groups,
    home: home::HomeView,
    /// History records per app, newest last (cache).
    history: HashMap<String, Vec<RunRecord>>,
    /// The run shown in the output panel.
    displayed: Option<String>,
    output: Rc<output_model::OutputModel>,
    /// The step list beside the output.
    steps: steps::StepPanel,
    /// Steps of finished pipeline runs by run id (cache).
    stored_steps: HashMap<String, Arc<Vec<crate::data::StepRecord>>>,
    selection_click: Option<(std::time::Instant, bool, i32, i32, u8)>,
    /// A request waiting for the "ask" dialog.
    pending_ask: Option<RunRequest>,
    /// The app waiting for the remove confirmation.
    confirm_app: Option<String>,
    /// Log file of the displayed run when it is not in memory.
    displayed_log: Option<PathBuf>,
    snackbar_generation: u64,
    /// Undo of the agent change shown in the snackbar.
    undo: Option<crate::ipc::host::Undo>,
    /// Agent confirmations waiting to be shown; the first one is visible.
    confirmations: std::collections::VecDeque<agent::PendingConfirmation>,
    /// Aggregated badge of all apps: running > failed > success.
    aggregate: String,
    /// At least one active app is building or running a custom action.
    aggregate_busy: bool,
    /// Connected agents.
    agents: Vec<String>,
    /// The active display mode.
    mode: crate::data::Mode,
    /// Maximize the Full window when it is shown the first time.
    full_maximized: bool,
    /// The output popup of Compact and Icon mode.
    popup: modes::PopupState,
    /// The Full window is shown only for a dialog while another mode is active.
    full_for_dialog: bool,
    /// The floating icon sits on the right edge (its popup opens to the left).
    icon_right: bool,
    /// What the exit dialog asks about.
    exit_reason: renderer::ExitReason,
}

struct Controller {
    /// This controller, for the callbacks of windows that are created later.
    this: std::rc::Weak<Controller>,
    window: slint::Weak<MainWindow>,
    runtime: RefCell<Runtime>,
    profile_ui: RefCell<profiles::ProfileUi>,
    host: Arc<Host>,
    state: RefCell<State>,
    editor: RefCell<Option<editor::Draft>>,
    tray: RefCell<Option<platform::tray::Tray>>,
    modes: modes::ModeWindows,
    icon_timer: RefCell<Option<Rc<slint::Timer>>>,
    popup_timer: RefCell<Option<Rc<slint::Timer>>>,
    update: RefCell<updates::UpdateUi>,
    update_timer: RefCell<Option<Rc<slint::Timer>>>,
    /// Advances `Clock.now` once a second while runs are active; `None` while idle.
    clock_timer: RefCell<Option<slint::Timer>>,
    /// The rendering mode of this session.
    renderer: renderer::Session,
    /// A window to bring to the front once its native window exists.
    pending_front: std::cell::Cell<Option<modes::Surface>>,
    /// Arguments passed again when RunBay restarts itself, and in MCP client setups.
    restart_args: Vec<String>,
}

impl Controller {
    fn store(&self) -> Store {
        self.runtime.borrow().store.clone()
    }

    fn manager(&self) -> RunManager {
        self.runtime.borrow().manager.clone()
    }

    fn settings(&self) -> Arc<RwLock<Settings>> {
        self.runtime.borrow().settings.clone()
    }

    fn ui(&self) -> MainWindow {
        self.window
            .upgrade()
            .expect("the window lives as long as the controller")
    }

    fn apply_theme(&self) {
        let ui = self.ui();
        let mode = match self.settings().read().unwrap().theme {
            ThemePref::System => 0,
            ThemePref::Light => 1,
            ThemePref::Dark => 2,
        };
        ui.set_theme_mode(mode);
        ui.global::<crate::SettingsBridge>().set_theme_index(mode);
        ui.invoke_set_theme(mode);
        self.refresh_renderer();
        if let Some(compact) = self.modes.compact() {
            compact.set_theme_mode(mode);
            compact.invoke_set_theme(mode);
        }
        if let Some(icon) = self.modes.icon() {
            icon.invoke_set_theme(mode);
        }
        if let Some(popup) = self.modes.popup() {
            popup.invoke_set_theme(mode);
        }
        self.apply_console_theme();
    }

    fn bind_callbacks(self: &Rc<Self>, ui: &MainWindow) {
        let weak = Rc::downgrade(self);
        let c = move || weak.upgrade();
        {
            let c = c.clone();
            ui.on_cycle_theme(move || {
                if let Some(c) = c() {
                    c.cycle_theme();
                }
            });
        }
        {
            let c = c.clone();
            ui.on_run_action(move |app, action| {
                if let Some(c) = c() {
                    c.start(RunRequest::ui(&app, &action));
                }
            });
        }
        {
            let c = c.clone();
            ui.on_select_run(move |run| {
                if let Some(c) = c() {
                    c.display(Some(run.to_string()));
                    c.refresh_nav();
                }
            });
        }
        {
            let c = c.clone();
            ui.on_stop_run(move |run| {
                if let Some(c) = c() {
                    c.manager().stop(&run);
                }
            });
        }
        {
            let c = c.clone();
            ui.on_stop_app(move |app| {
                if let Some(c) = c() {
                    c.stop_app(&app);
                }
            });
        }
        {
            let c = c.clone();
            ui.on_copy_output(move || {
                if let Some(c) = c() {
                    c.copy_output();
                }
            });
        }
        {
            let c = c.clone();
            ui.on_open_log(move || {
                if let Some(c) = c() {
                    c.open_log();
                }
            });
        }
        {
            let c = c.clone();
            ui.on_clear_output(move || {
                if let Some(c) = c() {
                    let output = c.state.borrow().output.clone();
                    output.clear();
                    c.ui().set_output_columns(0);
                    c.refresh_selection(false);
                    c.ui().invoke_scroll_to_end();
                }
            });
        }
        {
            let c = c.clone();
            ui.on_add_app(move || {
                if let Some(c) = c() {
                    c.open_editor(None);
                }
            });
        }
        {
            let c = c.clone();
            ui.on_edit_app(move |id| {
                if let Some(c) = c() {
                    c.open_editor(Some(id.to_string()));
                }
            });
        }
        {
            let c = c.clone();
            ui.on_remove_app(move |id| {
                if let Some(c) = c() {
                    c.ask_remove(&id);
                }
            });
        }
        {
            let c = c.clone();
            ui.on_confirm_remove(move || {
                if let Some(c) = c() {
                    c.remove_confirmed();
                }
            });
        }
        {
            let c = c.clone();
            ui.on_ask_answer(move |answer| {
                if let Some(c) = c() {
                    c.answer_ask(&answer);
                }
            });
        }
        {
            let c = c.clone();
            ui.on_open_working_directory(move |id| {
                if let Some(c) = c()
                    && let Some(app) = c.app(&id)
                {
                    let dir = PathBuf::from(app.working_directory.trim());
                    c.report(platform::open_path(&dir));
                }
            });
        }
        {
            let c = c.clone();
            ui.on_open_data_folder(move |id| {
                if let Some(c) = c() {
                    let dir = c.store().app_dir(&id);
                    c.report(platform::open_path(&dir));
                }
            });
        }
        {
            let c = c.clone();
            ui.on_version_clicked(move || {
                if let Some(c) = c() {
                    c.show_about();
                }
            });
        }
        {
            let c = c.clone();
            ui.on_about_notices(move || {
                if let Some(c) = c() {
                    c.open_notices();
                }
            });
        }
        {
            let c = c.clone();
            ui.on_check_updates(move || {
                if let Some(c) = c() {
                    c.check_updates(true);
                }
            });
        }
        {
            let c = c.clone();
            ui.on_open_settings(move || {
                if let Some(c) = c() {
                    c.open_settings();
                }
            });
        }
        {
            let c = c.clone();
            ui.on_toggle_history(move || {
                if let Some(c) = c() {
                    c.toggle_history();
                }
            });
        }
        {
            let c = c.clone();
            ui.on_exit_answer(move |answer| {
                if let Some(c) = c() {
                    c.exit_answer(&answer);
                }
            });
        }
        {
            let c = c.clone();
            ui.on_move_app(move |id, delta| {
                if let Some(c) = c() {
                    c.move_app(&id, delta);
                }
            });
        }
        {
            let c = c.clone();
            ui.on_agent_ask_answer(move |answer| {
                if let Some(c) = c() {
                    c.answer_confirmation(&answer);
                }
            });
        }
        {
            let c = c.clone();
            ui.on_undo_clicked(move || {
                if let Some(c) = c() {
                    c.undo();
                }
            });
        }
    }

    fn report(&self, result: Result<()>) {
        if let Err(e) = result {
            self.snackbar(format!("{e:#}"));
        }
    }

    /// Shows a short message at the bottom of the window for a few seconds.
    fn snackbar(&self, text: String) {
        self.snackbar_for(text, Duration::from_secs(4));
    }

    /// Shows a snackbar for `duration`; returns its generation.
    fn snackbar_for(&self, text: String, duration: Duration) -> u64 {
        let generation = {
            let mut st = self.state.borrow_mut();
            st.snackbar_generation += 1;
            st.snackbar_generation
        };
        self.state.borrow_mut().undo = None;
        let ui = self.ui();
        ui.set_snackbar_undo(false);
        ui.set_snackbar(text.clone().into());
        self.each_mini(|g| {
            g.set_snackbar(text.clone().into());
            g.set_snackbar_undo(false);
        });
        let icon_mode = self.state.borrow().mode == crate::data::Mode::Icon;
        if icon_mode && !self.popup_shows("apps") {
            self.show_icon_popup("snackbar");
        }
        let weak = self.window.clone();
        slint::Timer::single_shot(duration, move || {
            with_controller(|c| {
                let current = c.state.borrow().snackbar_generation == generation;
                if current && let Some(ui) = weak.upgrade() {
                    ui.set_snackbar(SharedString::new());
                    ui.set_snackbar_undo(false);
                    c.each_mini(|g| {
                        g.set_snackbar(SharedString::new());
                        g.set_snackbar_undo(false);
                    });
                    if c.popup_shows("snackbar") {
                        c.hide_icon_popup();
                    }
                    c.state.borrow_mut().undo = None;
                }
            });
        });
        generation
    }

    fn app(&self, id: &str) -> Option<AppDef> {
        self.state.borrow().apps.iter().find_map(|a| match a {
            LoadedApp::Ok(app) if app.id == id => Some(app.clone()),
            _ => None,
        })
    }

    /// Reloads apps and groups from disk and refreshes the navigation.
    fn reload_apps(&self) {
        if self.host.profiles.error().is_some() {
            self.refresh_nav();
            return;
        }
        let apps = self.store().load_apps();
        let groups = self.store().load_groups();
        let mut history = HashMap::new();
        for app in &apps {
            if let LoadedApp::Ok(app) = app {
                history.insert(
                    app.id.clone(),
                    self.store().history(&app.id).read().unwrap_or_default(),
                );
            }
        }
        {
            let mut st = self.state.borrow_mut();
            st.images.borrow_mut().clear();
            st.apps = apps;
            st.groups = groups;
            st.history = history;
        }
        self.refresh_nav();
    }

    fn start(&self, mut request: RunRequest) {
        let result = (|| {
            let _gate = self.profile_data_operation()?;
            let runtime = self.runtime.borrow();
            runtime.manager.start(request.clone())
        })();
        match result {
            Ok(StartOutcome::Started(run)) => {
                self.display(Some(run.id()));
            }
            Ok(StartOutcome::NeedsDecision { active }) => {
                let names: Vec<String> = active.iter().map(|r| r.action_name.clone()).collect();
                let app_name = active
                    .first()
                    .map(|r| r.app_name.clone())
                    .unwrap_or_default();
                let agent_active = active
                    .iter()
                    .any(|run| run.source == crate::data::Source::Mcp);
                request.override_rule = agent_active;
                self.state.borrow_mut().pending_ask = Some(request);
                self.show_full_for_dialog();
                let ui = self.ui();
                ui.set_ask_text(if agent_active {
                    format!("An agent is running a script in {app_name}. Stop all active runs and run this action, or run it in parallel?").into()
                } else {
                    format!(
                        "{app_name} is still running ({}). Stop it and run, or run in parallel?",
                        names.join(", ")
                    )
                    .into()
                });
                ui.set_ask_visible(true);
            }
            Ok(StartOutcome::Rejected { active }) => {
                let app_name = active
                    .first()
                    .map(|r| r.app_name.clone())
                    .unwrap_or_default();
                self.snackbar(format!("{app_name} is still running."));
            }
            Err(e) => self.snackbar(format!("{e:#}")),
        }
        self.refresh_nav();
    }

    fn stop_app(&self, app_id: &str) {
        for run in self.manager().active_for_app(app_id) {
            run.stop();
        }
    }

    fn answer_ask(&self, answer: &str) {
        let ui = self.ui();
        ui.set_ask_visible(false);
        let pending = self.state.borrow_mut().pending_ask.take();
        self.end_full_for_dialog();
        let Some(mut request) = pending else {
            return;
        };
        request.decision = match answer {
            "restart" => Some(crate::data::WhenRunning::Restart),
            "parallel" => Some(crate::data::WhenRunning::Parallel),
            _ => return,
        };
        self.start(request);
    }

    fn on_event(&self, event: RunEvent) {
        match event {
            RunEvent::Started(info) => {
                if info.single_use {
                    self.reload_apps();
                    self.sync_single_use_editor(&info.app_id);
                }
                if self.state.borrow().displayed.is_none() {
                    self.display(Some(info.run_id.clone()));
                }
                self.refresh_nav();
                self.refresh_header();
                self.refresh_history();
            }
            RunEvent::Output { run_id, .. } => {
                if self.state.borrow().displayed.as_deref() == Some(run_id.as_str()) {
                    self.append_pending_lines(&run_id, false);
                }
                if self.state.borrow().popup.run_id.as_deref() == Some(run_id.as_str()) {
                    self.append_pending_lines(&run_id, true);
                }
            }
            RunEvent::PhaseChanged(_) | RunEvent::StepChanged(_) => {
                self.refresh_nav();
                self.refresh_header();
                self.refresh_popup_header();
                self.refresh_history();
            }
            RunEvent::Finished(info) => {
                if info.single_use {
                    self.reload_apps();
                    self.sync_single_use_editor(&info.app_id);
                } else if info.log_path.is_some() {
                    let records = self
                        .store()
                        .history(&info.app_id)
                        .read()
                        .unwrap_or_default();
                    self.state
                        .borrow_mut()
                        .history
                        .insert(info.app_id.clone(), records);
                }
                self.refresh_nav();
                self.refresh_header();
                self.refresh_history();
                self.refresh_popup_header();
            }
        }
    }

    fn append_lines(&self, lines: &[OutputLine]) {
        let limit = self.settings().read().unwrap().output_line_limit.max(100) as usize;
        let output = self.state.borrow().output.clone();
        output.append(lines, limit);
        self.ui().set_output_columns(output.columns());
        self.refresh_selection(false);
    }

    /// Shows the output of a run (live when active) in the output panel.
    fn display(&self, run_id: Option<String>) {
        let log = run_id
            .as_deref()
            .filter(|id| self.manager().find(id).is_none())
            .and_then(|id| self.find_record(id))
            .map(|(_, path)| path);
        {
            let mut st = self.state.borrow_mut();
            st.displayed = run_id;
            st.displayed_log = log;
            st.steps.selected = 0;
        }
        self.load_output();
        self.refresh_header();
    }

    /// Fills the output panel with the shown step of the displayed run.
    fn load_output(&self) {
        let (output, run_id, step) = {
            let st = self.state.borrow();
            (st.output.clone(), st.displayed.clone(), st.steps.selected)
        };
        let limit = self.settings().read().unwrap().output_line_limit.max(100) as usize;
        let (first, lines) = run_id
            .map(|id| self.output_lines(&id, step, limit))
            .transpose()
            .unwrap_or_else(|error| {
                self.snackbar(format!("{error:#}"));
                None
            })
            .unwrap_or_default();
        output.show_step(step);
        output.reset(first);
        self.ui().set_output_columns(0);
        self.append_lines(&lines);
        self.refresh_selection(false);
        self.ui()
            .set_output_generation(self.ui().get_output_generation().wrapping_add(1));
        self.ui().invoke_scroll_to_end();
    }

    fn find_record(&self, run_id: &str) -> Option<(RunRecord, PathBuf)> {
        let st = self.state.borrow();
        for (app_id, records) in &st.history {
            if let Some(r) = records.iter().find(|r| r.run_id == run_id) {
                let path = self.store().history(app_id).log_path(r);
                return Some((r.clone(), path));
            }
        }
        None
    }

    fn displayed_run(&self) -> Option<Run> {
        let id = self.state.borrow().displayed.clone()?;
        self.manager().find(&id)
    }

    /// Sets `Clock.now` in every window, and keeps it ticking only while runs are active so
    /// an idle RunBay neither polls nor redraws.
    fn sync_clock(&self) {
        let set_clock = {
            let this = self.this.clone();
            move || {
                let Some(c) = this.upgrade() else { return };
                let now = convert::clock_now();
                c.ui().global::<crate::Clock>().set_now(now);
                if let Some(w) = c.modes.compact() {
                    w.global::<crate::Clock>().set_now(now);
                }
                if let Some(w) = c.modes.popup() {
                    w.global::<crate::Clock>().set_now(now);
                }
            }
        };
        set_clock();
        let mut timer = self.clock_timer.borrow_mut();
        if self.manager().active().is_empty() {
            *timer = None;
        } else if timer.is_none() {
            let t = slint::Timer::default();
            t.start(
                slint::TimerMode::Repeated,
                std::time::Duration::from_secs(1),
                set_clock,
            );
            *timer = Some(t);
        }
    }

    /// Updates the output header and the tab strip.
    fn refresh_header(&self) {
        let ui = self.ui();
        let displayed = self.state.borrow().displayed.clone();
        let (title, status, agent, has_log, duration, started) = match self.displayed_run() {
            Some(run) => {
                let info = run.info();
                (
                    format!("{} · {}", info.app_name, info.action_name),
                    info.status.as_str().to_string(),
                    info.agent.clone().unwrap_or_default(),
                    info.log_path.as_ref().is_some_and(|p| p.exists()),
                    convert::final_duration(&info.start, info.end.as_ref()),
                    convert::clock_seconds(&info.start),
                )
            }
            None => match displayed.as_deref().and_then(|id| self.find_record(id)) {
                Some((record, path)) => {
                    let app_name = self
                        .app_name_of_record(&record)
                        .unwrap_or_else(|| "?".into());
                    (
                        format!(
                            "{app_name} · {}",
                            record.action_name.as_deref().unwrap_or(&record.action_id)
                        ),
                        record.status.as_str().to_string(),
                        record.agent.clone().unwrap_or_default(),
                        path.exists(),
                        convert::final_duration(&record.start, record.end.as_ref()),
                        convert::clock_seconds(&record.start),
                    )
                }
                None => Default::default(),
            },
        };
        ui.set_output_title(title.into());
        ui.set_output_duration(duration.into());
        ui.set_output_started(started);
        ui.set_output_status(status.into());
        ui.set_output_busy(self.displayed_run().is_some_and(|run| run.info().is_busy()));
        ui.set_output_agent(agent.into());
        ui.set_output_has_log(has_log);
        ui.set_output_run_id(displayed.clone().unwrap_or_default().into());
        self.refresh_steps(false);

        let mut tabs: Vec<RunRow> = self
            .manager()
            .active()
            .iter()
            .map(|r| convert::run_row(&r.info(), displayed.as_deref(), true))
            .collect();
        if let Some(id) = &displayed
            && !tabs.iter().any(|t| t.run_id.as_str() == id)
        {
            if let Some(run) = self.manager().find(id) {
                tabs.push(convert::run_row(&run.info(), displayed.as_deref(), true));
            } else if let Some((record, _)) = self.find_record(id)
                && record.single_use
            {
                let name = self.app_name_of_record(&record).unwrap_or_default();
                let mut tab = convert::record_row(&record, &record.action_id, displayed.as_deref());
                tab.title = format!("{name} · {}", tab.title).into();
                tabs.push(tab);
            }
        }
        ui.set_tabs(ModelRc::new(VecModel::from(tabs)));
    }

    fn app_name_of_record(&self, record: &RunRecord) -> Option<String> {
        let st = self.state.borrow();
        st.history.iter().find_map(|(app_id, records)| {
            records
                .iter()
                .any(|r| r.run_id == record.run_id)
                .then(|| {
                    st.apps.iter().find_map(|a| match a {
                        LoadedApp::Ok(app) if &app.id == app_id => Some(app.name.clone()),
                        _ => None,
                    })
                })
                .flatten()
        })
    }

    /// Rebuilds the navigation model.
    fn refresh_nav(&self) {
        let st = self.state.borrow();
        let displayed = st.displayed.clone();
        let group_rank = |id: &str| -> usize {
            if id.is_empty() {
                return 0;
            }
            st.groups
                .groups
                .iter()
                .position(|g| g.id == id)
                .map_or(usize::MAX, |p| p + 1)
        };
        let mut apps: Vec<&LoadedApp> = st.apps.iter().collect();
        apps.sort_by_key(|a| match a {
            LoadedApp::Ok(app) => (group_rank(&app.group), app.order),
            LoadedApp::Errored { .. } => (usize::MAX, i32::MAX),
        });
        let mut rows = Vec::new();
        for loaded in apps {
            let row = match loaded {
                LoadedApp::Ok(app) => {
                    let history = st.history.get(&app.id).map(Vec::as_slice).unwrap_or(&[]);
                    self.app_row(app, history, displayed.as_deref())
                }
                LoadedApp::Errored { id, error } => AppRow {
                    id: id.into(),
                    name: id.into(),
                    initial: convert::initial(id).into(),
                    error: format!("This app cannot be loaded: {error}").into(),
                    ..AppRow::default()
                },
            };
            rows.push(row);
        }
        drop(st);
        let aggregate = ["running", "failed", "success"]
            .into_iter()
            .find(|status| rows.iter().any(|r| r.status.as_str() == *status))
            .unwrap_or_default();
        self.state.borrow_mut().aggregate = aggregate.to_string();
        let busy = rows.iter().any(|row| row.status_busy);
        self.state.borrow_mut().aggregate_busy = busy;
        let model = ModelRc::new(VecModel::from(rows));
        self.ui().set_apps(model.clone());
        self.each_mini(|g| g.set_apps(model.clone()));
        self.refresh_home();
        self.sync_clock();
        self.refresh_icon_status();
        self.refresh_tray();
    }

    fn cached_profile_image(&self, path: PathBuf) -> Option<slint::Image> {
        self.state
            .borrow()
            .images
            .borrow_mut()
            .entry(path)
            .or_insert_with_key(|path| convert::load_image(path))
            .clone()
    }

    /// Why an action of `app` cannot be started, or `None` when it can. Only a pipeline
    /// explains its reason; for other kinds a script is missing and the text is empty.
    fn unavailable(&self, app: &AppDef, action: &crate::data::ActionDef) -> Option<String> {
        let ready = match action.kind {
            ActionKind::Pipeline => {
                let state = self.state.borrow();
                return crate::data::pipeline::unavailable(app, action, |id| {
                    state.apps.iter().find_map(|loaded| match loaded {
                        LoadedApp::Ok(other) if other.id == id => Some(other),
                        _ => None,
                    })
                });
            }
            ActionKind::BuildRun => [ActionKind::Build, ActionKind::Run]
                .iter()
                .all(|kind| app.action_of(*kind).is_some_and(|a| a.script.is_some())),
            _ => action.script.is_some(),
        };
        (!ready).then(String::new)
    }

    fn app_row(&self, app: &AppDef, history: &[RunRecord], displayed: Option<&str>) -> AppRow {
        let active = self.manager().active_for_app(&app.id);
        let active_infos: Vec<_> = active.iter().map(Run::info).collect();
        let button = |action: &crate::data::ActionDef| -> ActionButton {
            let mut button = convert::button_state(&app.id, action, &active_infos);
            let unavailable = self.unavailable(app, action);
            button.enabled = unavailable.is_none();
            if button.note.is_empty() {
                button.note = unavailable.unwrap_or_default().into();
            }
            let image = self
                .store()
                .action_icon_path(app, &action.id)
                .and_then(|path| self.cached_profile_image(path));
            button.has_image = image.is_some();
            button.image = image.unwrap_or_default();
            button
        };
        let buttons: HashMap<_, _> = app
            .actions
            .items
            .iter()
            .map(|a| (a.id.as_str(), button(a)))
            .collect();
        let state = self.state.borrow();
        let expanded = state.expanded_folders.get(&app.id);
        let get_button = |id: &str| buttons.get(id).cloned().unwrap_or_default();
        let tree = convert::action_tree_rows(&app.actions, expanded, Some(""), get_button);
        let visible_entries = tree.len() as i32;
        let visible_folders = tree.iter().any(|row| row.entry_type == "folder");
        let actions: Vec<_> = tree
            .iter()
            .filter(|row| row.top_level && row.entry_type != "folder")
            .map(|row| row.action.clone())
            .collect();
        let bar_width = actions.last().map_or(0, |a| {
            a.bar_offset + if a.kind == "separator" { 8 } else { 32 }
        });
        let tree = match state.action_filters.get(&app.id).filter(|s| !s.is_empty()) {
            Some(filter) => {
                convert::action_tree_rows(&app.actions, expanded, Some(filter), get_button)
            }
            None => tree,
        };
        let mut tree = tree;
        for row in &mut tree {
            if row.top_level
                && row.entry_type == "action"
                && let Some(action) = actions.iter().find(|action| action.id == row.action.id)
            {
                row.action.bar_offset = action.bar_offset;
            }
        }
        tree.retain(|row| row.shown);
        let hidden: Vec<_> = active_infos
            .iter()
            .filter(|info| {
                info.single_use
                    || info.app_id != app.id
                    || app
                        .action(&info.action_id)
                        .is_some_and(|a| !a.position.visible || a.position.path != "/")
            })
            .collect();
        // Pipelines of other apps with a step in this app name their owner.
        let run_name = |info: &crate::runner::RunInfo| {
            if info.app_id == app.id {
                info.action_name.clone()
            } else {
                format!("{} · {}", info.app_name, info.action_name)
            }
        };
        let hidden_tooltip = hidden
            .iter()
            .map(|info| match &info.agent {
                Some(agent) => format!("{} ({agent})", run_name(info)),
                None => run_name(info),
            })
            .collect::<Vec<_>>()
            .join("\n");

        // Runs below the app: every active run, then the newest finished ones, up to 3.
        let mut runs: Vec<RunRow> = active_infos
            .iter()
            .map(|i| convert::run_row(i, displayed, i.app_id != app.id))
            .collect();
        let mut seen: Vec<String> = active_infos.iter().map(|i| i.run_id.clone()).collect();
        if let Some(last) = self.manager().last_for_app(&app.id) {
            let info = last.info();
            if !seen.contains(&info.run_id) {
                seen.push(info.run_id.clone());
                runs.push(convert::run_row(&info, displayed, false));
            }
        }
        for record in history.iter().rev() {
            if runs.len() >= 3.max(active_infos.len()) {
                break;
            }
            if seen.contains(&record.run_id) {
                continue;
            }
            let action_name = app
                .action(&record.action_id)
                .map_or(record.action_id.clone(), |a| a.name.clone());
            runs.push(convert::record_row(record, &action_name, displayed));
        }
        runs.truncate(3.max(active_infos.len()));

        let badge_info = active_infos
            .iter()
            .find(|info| info.is_busy())
            .or_else(|| active_infos.last());
        let (status, status_agent, agent) = match badge_info {
            Some(info) => (
                "running".to_string(),
                info.agent.is_some(),
                info.agent.clone(),
            ),
            None => match runs.first() {
                Some(r) => (
                    r.status.to_string(),
                    !r.agent.is_empty(),
                    Some(r.agent.to_string()),
                ),
                None => (String::new(), false, None),
            },
        };

        let (icon, has_icon) = match &app.icon {
            Some(file) => match self.cached_profile_image(self.store().app_dir(&app.id).join(file))
            {
                Some(image) => (image, true),
                None => (slint::Image::default(), false),
            },
            None => (slint::Image::default(), false),
        };

        let status_detail = if let Some(info) = badge_info {
            format!(
                "{}: {} ({} active)",
                run_name(info),
                if info.is_busy() {
                    "Working"
                } else {
                    "Application running"
                },
                active_infos.len()
            )
        } else if let Some(run) = runs.first() {
            let result = match run.status.as_str() {
                "success" => "Succeeded",
                "failed" => "Failed",
                "stopped" => "Stopped",
                _ => run.status.as_str(),
            };
            format!("Last run: {} · {result} · {}", run.title, run.time)
        } else {
            String::new()
        };

        AppRow {
            id: app.id.clone().into(),
            name: app.name.clone().into(),
            initial: convert::initial(&app.name).into(),
            icon,
            has_icon,
            description: app.description.as_deref().unwrap_or_default().into(),
            group_id: app.group.clone().into(),
            status: status.into(),
            status_agent,
            status_busy: active_infos.iter().any(|info| info.is_busy()),
            status_detail: status_detail.into(),
            agent: agent
                .filter(|a| !a.is_empty() && status_agent)
                .unwrap_or_default()
                .into(),
            error: SharedString::new(),
            warning: app.actions.warnings.join("\n").into(),
            actions: ModelRc::new(VecModel::from(actions)),
            tree: ModelRc::new(VecModel::from(tree)),
            bar_width,
            visible_entries,
            visible_folders,
            hidden_count: hidden.len() as i32,
            hidden_agent: hidden.iter().any(|run| run.agent.is_some()),
            hidden_tooltip: hidden_tooltip.into(),
            hidden_runs: ModelRc::new(VecModel::from(
                hidden
                    .iter()
                    .map(|run| convert::run_row(run, None, run.app_id != app.id))
                    .collect::<Vec<_>>(),
            )),
            hidden_run: hidden
                .last()
                .map_or_else(SharedString::new, |run| run.run_id.clone().into()),
            runs: ModelRc::new(VecModel::from(runs)),
        }
    }

    fn copy_output(&self) {
        let (displayed, step) = {
            let st = self.state.borrow();
            (st.displayed.clone(), st.steps.selected)
        };
        let text = match self.displayed_run() {
            _ if step != 0 => displayed
                .and_then(|id| self.output_lines(&id, step, usize::MAX).ok())
                .unwrap_or_default()
                .1
                .iter()
                .filter(|line| line.step == step)
                .map(|line| crate::ansi::strip(&line.text))
                .collect::<Vec<_>>()
                .join("\r\n"),
            Some(run) => run
                .lines()
                .1
                .iter()
                .map(|l| crate::ansi::strip(&l.text))
                .collect::<Vec<_>>()
                .join("\r\n"),
            None => {
                let path = self.state.borrow().displayed_log.clone();
                path.and_then(|p| std::fs::read_to_string(p).ok())
                    .unwrap_or_default()
            }
        };
        self.report(platform::copy_text(&text));
    }

    fn open_log(&self) {
        let path = match self.displayed_run() {
            Some(run) => run.info().log_path,
            None => self.state.borrow().displayed_log.clone(),
        };
        if let Some(path) = path {
            self.report(platform::open_path(&path));
        }
    }

    fn ask_remove(&self, id: &str) {
        let name = self.app(id).map_or(id.to_string(), |a| a.name);
        self.state.borrow_mut().confirm_app = Some(id.to_string());
        let ui = self.ui();
        ui.set_confirm_text(
            format!(
                "\"{name}\" and its whole run history will be deleted. Active runs are stopped."
            )
            .into(),
        );
        ui.set_confirm_visible(true);
    }

    fn remove_confirmed(&self) {
        let _operation = match self.profile_data_operation() {
            Ok(gate) => gate,
            Err(e) => {
                self.snackbar(format!("{e:#}"));
                return;
            }
        };
        let ui = self.ui();
        ui.set_confirm_visible(false);
        let Some(id) = self.state.borrow_mut().confirm_app.take() else {
            return;
        };
        let gate = self.manager().start_gate(&id);
        let _start = gate.lock().unwrap();
        for run in self.manager().active_for_app(&id) {
            run.stop();
            run.wait(Duration::from_secs(10));
        }
        let store = self.store();
        let _mutation = store.app_mutation();
        self.report(self.store().delete_app(&id));
        self.reload_apps();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_minimized_needs_a_tray_icon_and_no_reason_to_show_the_window() {
        assert!(starts_in_tray(true, false, true, false));
        assert!(
            !starts_in_tray(false, false, true, false),
            "the setting is off"
        );
        assert!(
            !starts_in_tray(true, true, true, false),
            "restarted by RunBay"
        );
        assert!(!starts_in_tray(true, false, false, false), "no tray icon");
        assert!(
            !starts_in_tray(true, false, true, true),
            "a message to show"
        );
    }
}
