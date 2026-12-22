//! The app editor page: a draft of the app with its actions and scripts, committed on Save.

mod stages;

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use anyhow::{Context, Result, bail};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use self::stages::{StageKey, StepScripts};
use super::{Controller, convert, groups::GroupOptions};
use crate::data::{
    ACTION_ICONS, ActionDef, ActionKind, ActionPosition, AppDef, ChildProcesses, EntryKey,
    Retention, Shell, Visibility, WhenRunning, action_tree, icon_extension, ids,
    optional_description,
};
use crate::platform;
use crate::{ActionButton, ActionTreeRow, EditorAction, EditorBridge, EnvRow};

/// Change of the icon in the draft.
#[derive(Clone)]
enum IconChange {
    Set(PathBuf),
    Remove,
}

/// The app being edited.
pub struct Draft {
    app: AppDef,
    is_new: bool,
    scripts: HashMap<String, String>,
    step_scripts: StepScripts,
    selected: usize,
    selected_structure: Option<EntryKey>,
    /// Selected entry in the stage list of the selected pipeline.
    selected_stage: Option<StageKey>,
    icon: Option<IconChange>,
    /// Pending custom image changes per action id.
    action_icons: HashMap<String, IconChange>,
    app_env: Rc<VecModel<EnvRow>>,
    action_env: Rc<VecModel<EnvRow>>,
    step_env: Rc<VecModel<EnvRow>>,
    baseline: Option<DraftBaseline>,
}

struct DraftBaseline {
    app: AppDef,
    scripts: HashMap<String, String>,
    step_scripts: StepScripts,
    disk: Option<DraftFiles>,
}

#[derive(PartialEq)]
struct DraftFiles {
    app: AppDef,
    files: Vec<(PathBuf, Option<Vec<u8>>)>,
}

fn draft_files(store: &crate::data::Store, id: &str) -> Result<DraftFiles> {
    let crate::data::LoadedApp::Ok(mut app) = store.load_app(id) else {
        bail!("The app changed on disk or is no longer available.");
    };
    app.actions.items.retain(|a| !a.single_use);
    let files = app
        .icon
        .iter()
        .chain(app.actions.items.iter().flat_map(|a| {
            let steps = a.pipeline_steps().filter_map(|step| step.script.as_ref());
            a.script.iter().chain(a.icon_file.iter()).chain(steps)
        }))
        .map(|file| {
            let path = store.app_dir(id).join(file);
            let bytes = match std::fs::read(&path) {
                Ok(bytes) => Some(bytes),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(e),
            };
            Ok((path, bytes))
        })
        .collect::<std::io::Result<_>>()?;
    Ok(DraftFiles { app, files })
}

impl Draft {
    fn selection(&self) -> Option<EntryKey> {
        self.selected_structure.clone().or_else(|| {
            self.app
                .actions
                .items
                .get(self.selected)
                .map(|action| EntryKey::Action(action.id.clone()))
        })
    }

    fn select(&mut self, key: EntryKey) {
        match key {
            EntryKey::Action(id) => {
                if let Some(index) = self
                    .app
                    .actions
                    .items
                    .iter()
                    .position(|action| action.id == id)
                {
                    self.selected = index;
                    self.selected_structure = None;
                }
            }
            key => self.selected_structure = Some(key),
        }
    }

    fn selected_folder(&mut self) -> String {
        let Some(key) = self.selection() else {
            return "/".into();
        };
        self.app
            .actions
            .position_mut(&key)
            .map_or_else(|| "/".into(), |position| position.path.clone())
    }

    fn add_action(&mut self, kind: ActionKind, settings: &crate::data::Settings) -> Result<()> {
        if kind.is_standard() && self.app.action_of(kind).is_some() {
            bail!("the app already has a {kind:?} action");
        }
        let mut action = ActionDef::new(kind, settings);
        let path = self.selected_folder();
        action.position.index = Some(self.app.actions.next_index(&path));
        action.position.path = path;
        action.id = ids::unique_slug(&action.id, |id| self.app.action(id).is_some());
        if kind.has_script() {
            self.scripts.insert(action.id.clone(), String::new());
        }
        self.app.actions.items.push(action);
        self.selected = self.app.actions.items.len() - 1;
        self.selected_structure = None;
        Ok(())
    }

    fn remove_selected(&mut self) {
        if let Some(key) = self.selection() {
            for removed in self.app.actions.remove(&key) {
                self.scripts.remove(&removed.id);
                self.step_scripts
                    .retain(|(pipeline, _), _| *pipeline != removed.id);
                self.action_icons.remove(&removed.id);
            }
            self.selected = self
                .selected
                .min(self.app.actions.items.len().saturating_sub(1));
            self.selected_structure = None;
        }
    }

    fn add_structure(&mut self, kind: &str) -> Result<()> {
        let selection = self.selection();
        if kind == "folder" {
            let folders = self.app.actions.all_folders();
            let path = match &selection {
                Some(EntryKey::Folder(path)) => path.as_str(),
                _ => "/",
            };
            let base = path.trim_end_matches('/');
            let path = (1..)
                .map(|number| {
                    if number == 1 {
                        format!("{base}/New folder")
                    } else {
                        format!("{base}/New folder {number}")
                    }
                })
                .find(|path| !folders.contains_key(path))
                .unwrap();
            let index = self.app.actions.next_index(action_tree::parent(&path));
            self.app.actions.folders.insert(
                path.clone(),
                ActionPosition {
                    path: path.clone(),
                    index: Some(index),
                    visible: true,
                },
            );
            self.select(EntryKey::Folder(path));
        } else {
            let path = match &selection {
                Some(EntryKey::Folder(path)) => action_tree::parent(path).to_owned(),
                _ => self.selected_folder(),
            };
            let index = self.app.actions.next_index(&path);
            let key = EntryKey::Separator(path.clone(), index);
            self.app.actions.separators.push(ActionPosition {
                path: path.clone(),
                index: Some(index),
                visible: true,
            });
            let key = if let Some(target) = selection {
                self.app
                    .actions
                    .move_entry(&key, &target, "after")
                    .map_err(anyhow::Error::msg)?
            } else {
                key
            };
            self.select(key);
        }
        Ok(())
    }
}

/// Parses the retention controls (`Off`, `Keep the last runs`, `Forever`).
pub fn parse_retention(index: i32, count: &str) -> Result<Retention> {
    Ok(match index {
        0 => Retention::Off,
        2 => Retention::Forever,
        _ => {
            let count: u32 = count
                .trim()
                .parse()
                .ok()
                .filter(|c| *c >= 1)
                .context("the number of runs to keep must be a whole number of at least 1")?;
            Retention::Last { count }
        }
    })
}

/// The retention controls for a value.
pub fn retention_controls(retention: Retention) -> (i32, String) {
    match retention {
        Retention::Off => (0, String::new()),
        Retention::Last { count } => (1, count.to_string()),
        Retention::Forever => (2, String::new()),
    }
}

/// `whenRunning` ↔ combo box index.
pub fn when_running_index(rule: WhenRunning) -> i32 {
    match rule {
        WhenRunning::Ask => 0,
        WhenRunning::Reject => 1,
        WhenRunning::Restart => 2,
        WhenRunning::Parallel => 3,
    }
}

/// Combo box index ↔ `whenRunning`.
pub fn when_running_of(index: i32) -> WhenRunning {
    match index {
        1 => WhenRunning::Reject,
        2 => WhenRunning::Restart,
        3 => WhenRunning::Parallel,
        _ => WhenRunning::Ask,
    }
}

fn env_rows(env: &std::collections::BTreeMap<String, String>) -> Vec<EnvRow> {
    env.iter()
        .map(|(k, v)| EnvRow {
            key: k.into(),
            value: v.into(),
        })
        .collect()
}

/// Reads an env table; rows with an empty name are ignored, duplicate names are an error.
fn env_of(model: &VecModel<EnvRow>) -> Result<std::collections::BTreeMap<String, String>> {
    let mut env = std::collections::BTreeMap::new();
    for row in model.iter() {
        let key = row.key.trim().to_string();
        if key.is_empty() {
            continue;
        }
        if key.contains('=') {
            bail!("the variable name \"{key}\" contains '='");
        }
        if env.insert(key.clone(), row.value.to_string()).is_some() {
            bail!("the variable \"{key}\" is defined twice");
        }
    }
    Ok(env)
}

impl Controller {
    /// Opens the editor for an app, or for a new app when `id` is `None`.
    pub(super) fn open_editor(&self, id: Option<String>) {
        if self.host.profiles.error().is_some() {
            self.open_profiles(false);
            return;
        }
        let settings = self.settings().read().unwrap().clone();
        let (app, is_new) = match id {
            Some(id) => match self.store().load_app(&id) {
                crate::data::LoadedApp::Ok(app) => (app, false),
                crate::data::LoadedApp::Errored { error, .. } => {
                    self.snackbar(error);
                    return;
                }
            },
            None => (AppDef::new("new", "", &settings), true),
        };
        let scripts = app
            .actions
            .items
            .iter()
            .filter(|a| a.kind.has_script())
            .map(|a| {
                let text = if is_new {
                    String::new()
                } else {
                    self.store()
                        .read_script(&app, &a.id)
                        .trim_start_matches('\u{feff}')
                        .to_string()
                };
                (a.id.clone(), text)
            })
            .collect();
        let mut step_scripts = StepScripts::new();
        for action in &app.actions.items {
            Draft::load_step_scripts(&mut step_scripts, &self.store(), &app, action);
        }
        let draft = Draft {
            step_scripts,
            selected_stage: None,
            step_env: Rc::new(VecModel::default()),
            app_env: Rc::new(VecModel::from(env_rows(&app.env))),
            action_env: Rc::new(VecModel::default()),
            app,
            is_new,
            scripts,
            selected: 0,
            selected_structure: None,
            icon: None,
            action_icons: HashMap::new(),
            baseline: None,
        };
        let ui = self.ui();
        let g = ui.global::<EditorBridge>();
        g.set_is_new(is_new);
        g.set_action_icon_options(ModelRc::new(VecModel::from(
            std::iter::once(SharedString::from("Default for action"))
                .chain(
                    ACTION_ICONS
                        .iter()
                        .map(|(_, label)| SharedString::from(*label)),
                )
                .collect::<Vec<_>>(),
        )));
        g.set_action_icon_names(ModelRc::new(VecModel::from(
            std::iter::once(SharedString::new())
                .chain(
                    ACTION_ICONS
                        .iter()
                        .map(|(name, _)| SharedString::from(*name)),
                )
                .collect::<Vec<_>>(),
        )));
        g.set_error(SharedString::new());
        g.set_name(draft.app.name.clone().into());
        g.set_app_description(draft.app.description.as_deref().unwrap_or_default().into());
        let groups = self.store().load_groups();
        let options = GroupOptions::app_choices(&groups, &draft.app.group);
        let group_index = options.index_of(&draft.app.group);
        g.set_group_labels(ModelRc::new(VecModel::from(options.labels)));
        g.set_group_indents(ModelRc::new(VecModel::from(options.indents)));
        g.set_group_ids(ModelRc::new(VecModel::from(options.ids)));
        g.set_group_index(group_index);
        g.set_working_directory(draft.app.working_directory.clone().into());
        g.set_shell_index(match draft.app.shell {
            Shell::Auto => 0,
            Shell::Pwsh => 1,
            Shell::Powershell => 2,
        });
        g.set_app_env(ModelRc::from(draft.app_env.clone()));
        g.set_action_env(ModelRc::from(draft.action_env.clone()));
        g.set_step_env(ModelRc::from(draft.step_env.clone()));
        *self.editor.borrow_mut() = Some(draft);
        self.refresh_editor_icon();
        self.load_selected_action();
        let _ = self.commit_action();
        if let Some(draft) = self.editor.borrow_mut().as_mut() {
            draft.baseline = Some(DraftBaseline {
                app: draft.app.clone(),
                scripts: draft.scripts.clone(),
                step_scripts: draft.step_scripts.clone(),
                disk: (!is_new)
                    .then(|| draft_files(&self.store(), &draft.app.id).ok())
                    .flatten(),
            });
        }
        ui.set_page("editor".into());
    }

    fn refresh_editor_icon(&self) {
        let ui = self.ui();
        let g = ui.global::<EditorBridge>();
        let editor = self.editor.borrow();
        let Some(d) = editor.as_ref() else { return };
        let image =
            match &d.icon {
                Some(IconChange::Set(path)) => convert::load_image(path),
                Some(IconChange::Remove) => None,
                None => d.app.icon.as_ref().and_then(|file| {
                    convert::load_image(&self.store().app_dir(&d.app.id).join(file))
                }),
            };
        g.set_has_icon(image.is_some());
        g.set_icon(image.unwrap_or_default());
        g.set_initial(convert::initial(&g.get_name()).into());
    }

    /// The custom image of a draft action, including a pending change.
    fn draft_action_image(&self, d: &Draft, action: &ActionDef) -> Option<slint::Image> {
        match d.action_icons.get(&action.id) {
            Some(IconChange::Set(path)) => convert::load_image(path),
            Some(IconChange::Remove) => None,
            None => action
                .icon_file
                .as_ref()
                .and_then(|file| convert::load_image(&self.store().app_dir(&d.app.id).join(file))),
        }
    }

    /// Shows the selected action of the draft.
    fn load_selected_action(&self) {
        let ui = self.ui();
        let g = ui.global::<EditorBridge>();
        let editor = self.editor.borrow();
        let Some(d) = editor.as_ref() else { return };
        let selected = d.selection();
        let expanded = self.state.borrow();
        let active: Vec<_> = self
            .manager()
            .active_for_app(&d.app.id)
            .iter()
            .map(crate::runner::Run::info)
            .collect();
        let saved = self.app(&d.app.id);
        let mut tree = convert::action_tree_rows(
            &d.app.actions,
            expanded.expanded_folders.get(&d.app.id),
            None,
            |id| {
                let Some(action) = d.app.action(id) else {
                    return ActionButton::default();
                };
                let image = self.draft_action_image(d, action);
                let mut button = convert::button_state(&d.app.id, action, &active);
                // The run button starts the saved version of the action.
                let unavailable = saved
                    .as_ref()
                    .and_then(|app| Some(self.unavailable(app, app.action(id)?)));
                button.enabled = unavailable == Some(None) && !action.single_use;
                if button.note.is_empty() {
                    button.note = unavailable.flatten().unwrap_or_default().into();
                }
                button.has_image = image.is_some();
                button.image = image.unwrap_or_default();
                button
            },
        );
        tree.retain(|row| row.shown);
        drop(expanded);
        let model = g.get_tree();
        if let Some(rows) = model.as_any().downcast_ref::<VecModel<ActionTreeRow>>()
            && rows.row_count() == tree.len()
        {
            for (index, row) in tree.into_iter().enumerate() {
                if rows.row_data(index).as_ref() != Some(&row) {
                    rows.set_row_data(index, row);
                }
            }
        } else {
            g.set_tree(ModelRc::new(VecModel::from(tree)));
        }
        g.set_selected_key(
            selected
                .as_ref()
                .map(convert::entry_key)
                .unwrap_or_default()
                .into(),
        );
        g.set_selected_entry_type(
            match &selected {
                Some(EntryKey::Action(_)) => "action",
                Some(EntryKey::Folder(path)) => {
                    g.set_folder_name(d.app.actions.name(&EntryKey::Folder(path.clone())).into());
                    g.set_folder_action_count(d.app.actions.counts(path).0 as i32);
                    "folder"
                }
                Some(EntryKey::Separator(..)) => "separator",
                None => "",
            }
            .into(),
        );
        let actions = d
            .app
            .actions
            .items
            .iter()
            .map(|a| {
                let image = self.draft_action_image(d, a);
                EditorAction {
                    id: a.id.clone().into(),
                    name: a.name.clone().into(),
                    kind: format!("{:?}", a.kind).to_lowercase().into(),
                    icon_name: a.icon_name().into(),
                    has_image: image.is_some(),
                    image: image.unwrap_or_default(),
                    has_script: d.scripts.get(&a.id).is_some_and(|s| !s.trim().is_empty()),
                }
            })
            .collect::<Vec<_>>();
        // Keep delegates (and keyboard focus) alive while switching actions.
        let model = g.get_actions();
        if let Some(rows) = model.as_any().downcast_ref::<VecModel<EditorAction>>() {
            if rows.row_count() == actions.len() {
                for (index, action) in actions.into_iter().enumerate() {
                    if rows.row_data(index).as_ref() != Some(&action) {
                        rows.set_row_data(index, action);
                    }
                }
            } else {
                rows.set_vec(actions);
            }
        } else {
            g.set_actions(ModelRc::new(VecModel::from(actions)));
        }
        self.load_stages(d);
        g.set_removal_warning(match d.pipelines_losing_selection() {
            names if names.is_empty() => SharedString::new(),
            names => format!(
                "These pipelines use it and stop working: {}.",
                names.join(", ")
            )
            .into(),
        });
        g.set_can_add_build(d.app.action_of(ActionKind::Build).is_none());
        g.set_can_add_run(d.app.action_of(ActionKind::Run).is_none());
        g.set_can_add_build_run(d.app.action_of(ActionKind::BuildRun).is_none());
        let Some(action) = d
            .app
            .actions
            .items
            .get(d.selected)
            .filter(|_| d.selected_structure.is_none())
        else {
            g.set_selected_action(-1);
            g.set_action_is_custom(false);
            g.set_action_has_script_file(false);
            g.set_action_has_image(false);
            g.set_action_name(SharedString::new());
            g.set_action_description(SharedString::new());
            g.set_script(SharedString::new());
            d.action_env.set_vec(Vec::new());
            return;
        };
        g.set_selected_action(d.selected as i32);
        g.set_action_name(action.name.clone().into());
        g.set_action_description(action.description.as_deref().unwrap_or_default().into());
        g.set_action_icon_index(
            action
                .icon
                .as_ref()
                .and_then(|icon| ACTION_ICONS.iter().position(|(name, _)| name == icon))
                .map_or(0, |i| i as i32 + 1),
        );
        let image = self.draft_action_image(d, action);
        g.set_action_has_image(image.is_some());
        g.set_action_image(image.unwrap_or_default());
        g.set_script(
            d.scripts
                .get(&action.id)
                .cloned()
                .unwrap_or_default()
                .into(),
        );
        g.set_action_working_directory(action.working_directory.clone().unwrap_or_default().into());
        d.action_env.set_vec(env_rows(&action.env));
        g.set_when_running_index(when_running_index(action.when_running));
        g.set_child_processes_index(match action.child_processes {
            ChildProcesses::Wait => 0,
            ChildProcesses::Terminate => 1,
            ChildProcesses::Keep => 2,
        });
        g.set_persistent(action.persistent);
        g.set_single_use(action.single_use);
        let (index, count) = retention_controls(action.retention);
        g.set_retention_index(index);
        g.set_retention_count(count.into());
        g.set_action_is_custom(action.kind == ActionKind::Custom);
        g.set_action_is_build_run(action.kind == ActionKind::BuildRun);
        g.set_action_has_script_file(
            !d.is_new && self.store().script_path(&d.app, &action.id).is_some(),
        );
    }

    /// Copies the action fields from the page into the draft.
    fn commit_action(&self) -> Result<()> {
        let ui = self.ui();
        let g = ui.global::<EditorBridge>();
        let mut editor = self.editor.borrow_mut();
        let Some(d) = editor.as_mut() else {
            return Ok(());
        };
        if d.selected_structure.is_some() {
            return Ok(());
        }
        self.commit_stage(d)?;
        let Some(action) = d.app.actions.items.get_mut(d.selected) else {
            return Ok(());
        };
        let env = env_of(&d.action_env)?;
        let retention = parse_retention(g.get_retention_index(), &g.get_retention_count());
        action.icon = g
            .get_action_icon_index()
            .checked_sub(1)
            .and_then(|i| ACTION_ICONS.get(i as usize))
            .map(|(name, _)| name.to_string());
        action.description = optional_description(&g.get_action_description());
        let name = g.get_action_name().trim().to_string();
        if !name.is_empty() {
            action.name = name;
        }
        if action.kind.has_script() {
            d.scripts
                .insert(action.id.clone(), g.get_script().to_string());
        }
        let dir = g.get_action_working_directory().trim().to_string();
        // The steps of a pipeline have their own.
        if action.kind != ActionKind::Pipeline {
            action.working_directory = (!dir.is_empty()).then_some(dir);
            action.child_processes = match g.get_child_processes_index() {
                1 => ChildProcesses::Terminate,
                2 => ChildProcesses::Keep,
                _ => ChildProcesses::Wait,
            };
        }
        action.persistent = action.kind == ActionKind::Custom && g.get_persistent();
        action.env = env;
        action.when_running = when_running_of(g.get_when_running_index());
        action.retention = retention?;
        Ok(())
    }

    fn editor_error(&self, e: anyhow::Error) {
        self.ui()
            .global::<EditorBridge>()
            .set_error(format!("{e:#}").into());
    }

    pub(super) fn bind_editor(self: &Rc<Self>) {
        let ui = self.ui();
        let g = ui.global::<EditorBridge>();
        let weak = Rc::downgrade(self);
        let with = move |f: fn(&Controller)| {
            let weak = weak.clone();
            move || {
                if let Some(c) = weak.upgrade() {
                    f(&c);
                }
            }
        };
        self.bind_stages();
        g.on_script_line_count(|script| {
            (script.bytes().filter(|&byte| byte == b'\n').count() + 1) as i32
        });
        g.on_cancel(with(|c| {
            *c.editor.borrow_mut() = None;
            c.ui().set_page("".into());
        }));
        g.on_save(with(|c| {
            if let Err(e) = c.save_editor() {
                c.editor_error(e);
            }
        }));
        g.on_choose_icon(with(|c| {
            let owner = convert::hwnd(c.ui().window());
            if let Some(path) = platform::dialogs::pick_file(
                owner,
                "Choose an icon",
                "Images (png, ico, svg)",
                "*.png;*.ico;*.svg",
            ) {
                if let Some(d) = c.editor.borrow_mut().as_mut() {
                    d.icon = Some(IconChange::Set(path));
                }
                c.refresh_editor_icon();
            }
        }));
        g.on_remove_icon(with(|c| {
            if let Some(d) = c.editor.borrow_mut().as_mut() {
                d.icon = Some(IconChange::Remove);
            }
            c.refresh_editor_icon();
        }));
        g.on_choose_action_image(with(|c| {
            if let Err(e) = c.commit_action() {
                return c.editor_error(e);
            }
            let owner = convert::hwnd(c.ui().window());
            if let Some(path) = platform::dialogs::pick_file(
                owner,
                "Choose an action icon",
                "Images (png, ico, svg)",
                "*.png;*.ico;*.svg",
            ) {
                if icon_extension(&path).is_none() {
                    return c.editor_error(anyhow::anyhow!(
                        "the icon must be a .png, .ico, or .svg file"
                    ));
                }
                if let Some(d) = c.editor.borrow_mut().as_mut()
                    && let Some(action) = d.app.actions.items.get(d.selected)
                {
                    d.action_icons
                        .insert(action.id.clone(), IconChange::Set(path));
                }
                c.load_selected_action();
            }
        }));
        g.on_remove_action_image(with(|c| {
            if let Err(e) = c.commit_action() {
                return c.editor_error(e);
            }
            if let Some(d) = c.editor.borrow_mut().as_mut()
                && let Some(action) = d.app.actions.items.get(d.selected)
            {
                d.action_icons.insert(action.id.clone(), IconChange::Remove);
            }
            c.load_selected_action();
        }));
        g.on_choose_folder(with(|c| {
            let owner = convert::hwnd(c.ui().window());
            if let Some(path) = platform::dialogs::pick_folder(owner, "Working directory") {
                c.ui()
                    .global::<EditorBridge>()
                    .set_working_directory(path.to_string_lossy().as_ref().into());
            }
        }));
        let weak = Rc::downgrade(self);
        g.on_add_action(move |kind| {
            let Some(c) = weak.upgrade() else {
                return;
            };
            if let Err(e) = c.commit_action() {
                return c.editor_error(e);
            }
            let result = (|| -> Result<()> {
                let kind: ActionKind =
                    serde_json::from_value(serde_json::Value::String(kind.to_string()))?;
                let settings = c.settings().read().unwrap().clone();
                if let Some(d) = c.editor.borrow_mut().as_mut() {
                    d.add_action(kind, &settings)?;
                }
                Ok(())
            })();
            if let Err(e) = result {
                return c.editor_error(e);
            }
            c.load_selected_action();
        });
        g.on_folder_name_input(|text| {
            text.chars()
                .filter(|c| !matches!(c, '/' | '\\') && !c.is_ascii_control())
                .skip_while(|c| c.is_whitespace())
                .take(64)
                .collect::<String>()
                .into()
        });
        let weak = Rc::downgrade(self);
        let with_key = move |f: fn(&Controller, SharedString)| {
            let weak = weak.clone();
            move |key| {
                if let Some(c) = weak.upgrade() {
                    f(&c, key);
                }
            }
        };
        g.on_tree_add(with_key(|c, kind| {
            c.edit_tree(|draft| draft.add_structure(&kind));
        }));
        g.on_tree_remove(with(|c| {
            c.edit_tree(|draft| {
                if let Some(EntryKey::Action(id)) = draft.selection()
                    && draft
                        .app
                        .action(&id)
                        .is_some_and(|action| action.single_use)
                    && c.manager()
                        .active_for_app(&draft.app.id)
                        .iter()
                        .any(|run| run.info().is_action(&draft.app.id, &id))
                {
                    bail!("Stop the single-use action before removing it");
                }
                draft.remove_selected();
                Ok(())
            });
        }));
        g.on_tree_select(with_key(|c, key| {
            if let Some(key) = convert::parse_entry_key(&key) {
                c.edit_tree(|draft| {
                    draft.select(key);
                    Ok(())
                });
            }
        }));
        g.on_tree_eye(with_key(|c, key| {
            if let Some(key) = convert::parse_entry_key(&key) {
                c.edit_tree(|draft| {
                    if let EntryKey::Action(id) = &key
                        && draft.app.action(id).is_some_and(|action| action.single_use)
                    {
                        return Ok(());
                    }
                    let shown = draft.app.actions.visibility(&key) != Visibility::Visible;
                    draft.app.actions.set_visible(&key, shown);
                    Ok(())
                });
            }
        }));
        g.on_keep_single_use(with(|c| {
            if let Err(error) = c.keep_single_use() {
                c.editor_error(error);
            }
        }));
        g.on_tree_toggle(with_key(|c, key| {
            let Some(EntryKey::Folder(path)) = convert::parse_entry_key(&key) else {
                return;
            };
            let app = c.editor.borrow().as_ref().map(|draft| draft.app.id.clone());
            if let Some(app) = app {
                c.toggle_action_folder(&app, &path);
                c.load_selected_action();
            }
        }));
        g.on_tree_run(with_key(|c, id| {
            let app = c.editor.borrow().as_ref().map(|draft| draft.app.id.clone());
            if let Some(app) = app {
                c.start(crate::runner::RunRequest::ui(&app, &id));
            }
        }));
        let weak = Rc::downgrade(self);
        g.on_tree_drop(move |source, target, placement| {
            let Some(c) = weak.upgrade() else { return };
            if let (Some(source), Some(target)) = (
                convert::parse_entry_key(&source),
                convert::parse_entry_key(&target),
            ) {
                c.edit_tree(|draft| {
                    if let EntryKey::Action(id) = &source
                        && draft.app.action(id).is_some_and(|action| action.single_use)
                        && placement == "into"
                    {
                        bail!("Keep the single-use action before moving it into a folder");
                    }
                    let before = draft.app.actions.clone();
                    let key = draft
                        .app
                        .actions
                        .move_entry(&source, &target, &placement)
                        .map_err(anyhow::Error::msg)?;
                    if let Err(error) = draft.app.validate() {
                        draft.app.actions = before;
                        bail!(error);
                    }
                    draft.select(key);
                    Ok(())
                });
            }
        });
        g.on_folder_rename(with(|c| {
            let name = c.ui().global::<EditorBridge>().get_folder_name();
            c.edit_tree(|draft| {
                let Some(EntryKey::Folder(path)) = draft.selection() else {
                    return Ok(());
                };
                let new_path = format!(
                    "{}/{}",
                    action_tree::parent(&path).trim_end_matches('/'),
                    name.trim_end()
                );
                draft
                    .app
                    .actions
                    .rename_folder(&path, &new_path)
                    .map_err(anyhow::Error::msg)?;
                draft.select(EntryKey::Folder(new_path));
                Ok(())
            });
        }));
        g.on_remove_action(with(|c| {
            if let Some(d) = c.editor.borrow_mut().as_mut() {
                d.remove_selected();
            }
            c.load_selected_action();
        }));
        g.on_open_external(with(|c| {
            let result = (|| -> Result<()> {
                c.commit_action()?;
                let mut editor = c.editor.borrow_mut();
                let d = editor.as_mut().context("no draft")?;
                let action_id = d
                    .app
                    .actions
                    .items
                    .get(d.selected)
                    .context("no selected action")?
                    .id
                    .clone();
                // The script must exist on disk for the external editor.
                let _gate = c.profile_data_operation()?;
                let store = c.store();
                let _mutation = store.app_mutation();
                let crate::data::LoadedApp::Ok(mut app) = c.store().load_app(&d.app.id) else {
                    bail!("save the app first");
                };
                if app.action(&action_id).is_none() {
                    bail!("save the app first to create this action");
                }
                let text = d.scripts.get(&action_id).cloned().unwrap_or_default();
                let text = if text.trim().is_empty() {
                    "# PowerShell\r\n".to_string()
                } else {
                    text
                };
                c.store().write_script(&mut app, &action_id, &text)?;
                c.store().save_app(&app)?;
                d.scripts.insert(action_id.clone(), text);
                d.app.action_mut(&action_id).unwrap().script =
                    app.action(&action_id).unwrap().script.clone();
                let path = c
                    .store()
                    .script_path(&app, &action_id)
                    .context("no script file")?;
                drop(editor);
                c.load_selected_action();
                platform::edit_path(&path)
            })();
            if let Err(e) = result {
                c.editor_error(e);
            }
        }));
        g.on_reload_script(with(|c| {
            let editor = c.editor.borrow();
            if let Some(d) = editor.as_ref()
                && let Some(app) = c.app(&d.app.id)
                && let Some(action) = d.app.actions.items.get(d.selected)
            {
                let action_id = action.id.clone();
                let text = c.store().read_script(&app, &action_id);
                c.ui()
                    .global::<EditorBridge>()
                    .set_script(text.trim_start_matches('\u{feff}').into());
            }
        }));

        let weak = Rc::downgrade(self);
        g.on_select_action(move |index| {
            if let Some(c) = weak.upgrade() {
                if let Err(e) = c.commit_action() {
                    return c.editor_error(e);
                }
                if let Some(d) = c.editor.borrow_mut().as_mut() {
                    d.selected =
                        (index.max(0) as usize).min(d.app.actions.items.len().saturating_sub(1));
                    d.selected_structure = None;
                }
                c.load_selected_action();
            }
        });
        let weak = Rc::downgrade(self);
        g.on_move_action(move |delta| {
            if let Some(c) = weak.upgrade() {
                if let Err(e) = c.commit_action() {
                    return c.editor_error(e);
                }
                if let Some(d) = c.editor.borrow_mut().as_mut() {
                    let target = d.selected as i64 + delta as i64;
                    // Custom actions move among adjacent custom actions.
                    if target >= 0
                        && d.app
                            .actions
                            .items
                            .get(d.selected)
                            .is_some_and(|a| a.kind == ActionKind::Custom)
                        && (target as usize) < d.app.actions.items.len()
                        && d.app.actions.items[target as usize].kind == ActionKind::Custom
                    {
                        d.app.actions.items.swap(d.selected, target as usize);
                        d.selected = target as usize;
                    }
                }
                c.load_selected_action();
            }
        });
        for app_table in [true, false] {
            let weak = Rc::downgrade(self);
            let model = move |c: &Controller| {
                c.editor.borrow().as_ref().map(|d| {
                    if app_table {
                        d.app_env.clone()
                    } else {
                        d.action_env.clone()
                    }
                })
            };
            let edited = {
                let weak = weak.clone();
                move |i: i32, k: SharedString, v: SharedString| {
                    if let Some(c) = weak.upgrade()
                        && let Some(m) = model(&c)
                    {
                        m.set_row_data(i as usize, EnvRow { key: k, value: v });
                    }
                }
            };
            let removed = {
                let weak = weak.clone();
                move |i: i32| {
                    if let Some(c) = weak.upgrade()
                        && let Some(m) = model(&c)
                        && (i as usize) < m.row_count()
                    {
                        m.remove(i as usize);
                    }
                }
            };
            let added = move || {
                if let Some(c) = weak.upgrade()
                    && let Some(m) = model(&c)
                {
                    m.push(EnvRow::default());
                }
            };
            if app_table {
                g.on_app_env_edited(edited);
                g.on_app_env_removed(removed);
                g.on_app_env_added(added);
            } else {
                g.on_action_env_edited(edited);
                g.on_action_env_removed(removed);
                g.on_action_env_added(added);
            }
        }
    }

    fn edit_tree(&self, edit: impl FnOnce(&mut Draft) -> Result<()>) {
        let result = self.commit_action().and_then(|()| {
            if let Some(draft) = self.editor.borrow_mut().as_mut() {
                edit(draft)?;
            }
            Ok(())
        });
        match result {
            Ok(()) => self.load_selected_action(),
            Err(error) => self.editor_error(error),
        }
    }

    fn keep_single_use(&self) -> Result<()> {
        let _gate = self.profile_data_operation()?;
        let store = self.store();
        let _mutation = store.app_mutation();
        {
            let mut draft = self.editor.borrow_mut();
            let draft = draft.as_mut().context("no app is being edited")?;
            let Some(EntryKey::Action(id)) = draft.selection() else {
                bail!("no action is selected");
            };
            let crate::data::LoadedApp::Ok(mut app) = self.store().load_app(&draft.app.id) else {
                bail!("the app no longer exists");
            };
            let action = app
                .action_mut(&id)
                .filter(|action| action.single_use)
                .context("the single-use action has already finished")?;
            action.single_use = false;
            action.position.visible = false;
            self.store().save_app(&app)?;
            if let Some(action) = draft.app.action_mut(&id) {
                action.single_use = false;
                action.position.visible = false;
            }
        }
        self.reload_apps();
        self.load_selected_action();
        Ok(())
    }

    pub(super) fn sync_single_use_editor(&self, app_id: &str) {
        let Some(app) = self.app(app_id) else { return };
        if !self
            .editor
            .borrow()
            .as_ref()
            .is_some_and(|draft| draft.app.id == app_id)
        {
            return;
        }
        if self.commit_action().is_err() {
            return;
        }
        if let Some(draft) = self.editor.borrow_mut().as_mut() {
            let selection = draft.selection();
            draft.app.actions.items.retain(|action| {
                !action.single_use || app.action(&action.id).is_some_and(|saved| saved.single_use)
            });
            for action in app.actions.items.iter().filter(|action| action.single_use) {
                if draft.app.action(&action.id).is_none() {
                    if action.kind.has_script() {
                        draft.scripts.insert(
                            action.id.clone(),
                            self.store().read_script(&app, &action.id),
                        );
                    }
                    let store = self.store();
                    Draft::load_step_scripts(&mut draft.step_scripts, &store, &app, action);
                    draft.app.actions.items.push(action.clone());
                }
            }
            draft.selected = draft
                .selected
                .min(draft.app.actions.items.len().saturating_sub(1));
            if let Some(key) = selection {
                draft.select(key);
            }
        }
        self.load_selected_action();
    }

    pub(super) fn profile_draft_dirty(&self) -> bool {
        if self.editor.borrow().is_none() {
            return false;
        }
        if self.commit_action().is_err() {
            return true;
        }
        let editor = self.editor.borrow();
        let draft = editor.as_ref().unwrap();
        let Some(baseline) = &draft.baseline else {
            return true;
        };
        let ui = self.ui();
        let g = ui.global::<EditorBridge>();
        let mut app = draft.app.clone();
        app.name = g.get_name().trim().to_owned();
        app.description = optional_description(&g.get_app_description());
        app.working_directory = g.get_working_directory().trim().to_owned();
        app.shell = match g.get_shell_index() {
            1 => Shell::Pwsh,
            2 => Shell::Powershell,
            _ => Shell::Auto,
        };
        app.group = g
            .get_group_ids()
            .row_data(g.get_group_index() as usize)
            .unwrap_or_default()
            .into();
        let Ok(env) = env_of(&draft.app_env) else {
            return true;
        };
        app.env = env;
        let mut before = baseline.app.clone();
        before.actions.items.retain(|a| !a.single_use);
        app.actions.items.retain(|a| !a.single_use);
        app != before
            || app
                .actions
                .items
                .iter()
                .any(|a| draft.scripts.get(&a.id) != baseline.scripts.get(&a.id))
            || app.actions.items.iter().any(|a| {
                a.pipeline_steps().any(|step| {
                    let key = (a.id.clone(), step.id.clone());
                    draft.step_scripts.get(&key) != baseline.step_scripts.get(&key)
                })
            })
            || draft.icon.is_some()
            || !draft.action_icons.is_empty()
    }

    pub(super) fn save_profile_draft(&self) -> Result<()> {
        self.save_editor_inner(true)
    }

    /// Validates the draft and writes it to disk.
    fn save_editor(&self) -> Result<()> {
        let _gate = self.profile_data_operation()?;
        self.save_editor_inner(false)
    }

    fn save_editor_inner(&self, check_external: bool) -> Result<()> {
        self.commit_action()?;
        let store = self.store();
        let _mutation = store.app_mutation();
        let ui = self.ui();
        let g = ui.global::<EditorBridge>();
        let mut editor = self.editor.borrow_mut();
        let d = editor.as_mut().context("no draft")?;
        if check_external && !d.is_new {
            let saved = d
                .baseline
                .as_ref()
                .and_then(|baseline| baseline.disk.as_ref());
            let current = draft_files(&store, &d.app.id).ok();
            if saved.is_none() || saved != current.as_ref() {
                let error = "The app or its files changed on disk after editing began. Review the external changes or discard the draft before reloading.";
                self.editor_error(anyhow::anyhow!("{error}"));
                bail!("{error}");
            }
        }
        let name = g.get_name().trim().to_string();
        if name.is_empty() {
            bail!("the app name is empty");
        }
        let env = env_of(&d.app_env)?;
        let group = g
            .get_group_ids()
            .row_data(g.get_group_index() as usize)
            .context("Choose a valid app group.")?;
        let change_group = d.is_new || group.as_str() != d.app.group;
        if change_group
            && !group.is_empty()
            && !self
                .store()
                .load_groups()
                .groups
                .iter()
                .any(|saved| saved.id == group.as_str())
        {
            bail!("This group no longer exists.");
        }

        if d.is_new {
            // Report an incomplete pipeline before the app's folder is created.
            stages::finish(&mut d.app.clone(), &d.app, &d.step_scripts)?;
        }
        let mut app = if d.is_new {
            let settings = self.settings().read().unwrap().clone();
            self.store().create_app(&name, &settings)?
        } else {
            self.store().ensure_unique_name(&name, Some(&d.app.id))?;
            match self.store().load_app(&d.app.id) {
                crate::data::LoadedApp::Ok(app) => app,
                _ => bail!("the app no longer exists"),
            }
        };
        // Keep the draft actions but the real id and the scripts known on disk.
        let previous = app.clone();
        app.name = name;
        app.description = optional_description(&g.get_app_description());
        if change_group {
            app.group = group.to_string();
        }
        app.working_directory = g.get_working_directory().trim().to_string();
        app.shell = match g.get_shell_index() {
            1 => Shell::Pwsh,
            2 => Shell::Powershell,
            _ => Shell::Auto,
        };
        app.env = env;
        app.actions = d.app.actions.clone();
        app.actions.items.retain(|action| {
            !action.single_use
                || previous
                    .action(&action.id)
                    .is_some_and(|saved| saved.single_use)
        });
        for action in previous
            .actions
            .items
            .iter()
            .filter(|action| action.single_use)
        {
            if app.action(&action.id).is_none() {
                app.actions.items.push(action.clone());
            }
        }
        for action in &mut app.actions.items {
            let old = previous.action(&action.id);
            action.script = old.and_then(|p| p.script.clone());
            action.icon_file = old.and_then(|p| p.icon_file.clone());
        }
        let step_scripts = stages::finish(&mut app, &previous, &d.step_scripts)?;
        app.validate().map_err(anyhow::Error::msg)?;
        for old in &previous.actions.items {
            if app
                .action(&old.id)
                .is_some_and(|action| action.lost_inline_step(old))
                && self
                    .manager()
                    .active_for_app(&app.id)
                    .iter()
                    .any(|run| run.info().is_action(&app.id, &old.id))
            {
                bail!("stop {} before removing its scripts", old.name);
            }
            if app.action(&old.id).is_none()
                && self
                    .manager()
                    .active_for_app(&app.id)
                    .iter()
                    .any(|run| run.info().uses(&previous, old))
            {
                bail!("stop {} before removing it", old.name);
            }
        }
        for (action_id, text) in &d.scripts {
            if app.action(action_id).is_some() {
                let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
                self.store().write_script(&mut app, action_id, &text)?;
            }
        }
        for (pipeline, step, text) in &step_scripts {
            let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
            self.store()
                .write_step_script(&mut app, pipeline, step, &text)?;
        }
        // Scripts and images of removed actions.
        for old in &previous.actions.items {
            if app.action(&old.id).is_none() {
                if let Some(path) = self.store().script_path(&previous, &old.id) {
                    let _ = std::fs::remove_file(path);
                }
                if let Some(path) = self.store().action_icon_path(&previous, &old.id) {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        for (action_id, change) in &d.action_icons {
            if app.action(action_id).is_none() {
                continue;
            }
            match change {
                IconChange::Set(path) => {
                    let ext = icon_extension(path)
                        .context("the icon must be a .png, .ico, or .svg file")?;
                    self.store()
                        .set_action_icon(&mut app, action_id, path, &ext)?;
                }
                IconChange::Remove => self.store().remove_action_icon(&mut app, action_id),
            }
        }
        match d.icon.clone() {
            Some(IconChange::Set(path)) => {
                let ext =
                    icon_extension(&path).context("the icon must be a .png, .ico, or .svg file")?;
                self.store().set_icon(&mut app, &path, &ext)?;
            }
            Some(IconChange::Remove) => {
                if let Some(old) = app.icon.take() {
                    let _ = std::fs::remove_file(self.store().app_dir(&app.id).join(old));
                }
            }
            None => {}
        }
        self.store().save_app(&app)?;
        for old in &previous.actions.items {
            if old.kind == ActionKind::Pipeline {
                self.store().prune_step_scripts(&app, &old.id);
            }
        }
        let _ = self.manager().apply_history_retention(&app);
        *editor = None;
        drop(editor);
        ui.set_page("".into());
        self.reload_apps();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_keeps_single_clicks_and_keyboard_focus() {
        use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
        use slint::platform::{Key, Platform, PointerEventButton, WindowAdapter, WindowEvent};
        use slint::{LogicalPosition, PhysicalSize, Rgb8Pixel};
        use std::cell::RefCell;

        thread_local! {
            static TEST_WINDOW: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
            static TEST_WINDOWS: RefCell<Vec<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(Vec::new()) };
        }
        struct Offscreen;
        impl Platform for Offscreen {
            fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
                let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
                TEST_WINDOWS.with(|windows| windows.borrow_mut().push(window.clone()));
                TEST_WINDOW.with(|slot| {
                    if slot.borrow().is_none() {
                        *slot.borrow_mut() = Some(window.clone());
                    }
                });
                Ok(window)
            }
        }
        fn render(ui: &crate::MainWindow) -> Vec<Rgb8Pixel> {
            std::thread::sleep(std::time::Duration::from_millis(140));
            slint::platform::update_timers_and_animations();
            let mut pixels = vec![Rgb8Pixel::default(); 1100 * 736];
            ui.window().request_redraw();
            TEST_WINDOW.with(|slot| {
                slot.borrow().as_ref().unwrap().draw_if_needed(|renderer| {
                    renderer.render(&mut pixels, 1100);
                });
            });
            let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../.artefacts/RunBay/gui/navigation");
            std::fs::create_dir_all(&folder).unwrap();
            let rgb: Vec<_> = pixels.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
            image::save_buffer(
                folder.join("latest.png"),
                &rgb,
                1100,
                736,
                image::ColorType::Rgb8,
            )
            .unwrap();
            pixels
        }
        fn key(ui: &crate::MainWindow, key: Key) {
            let text: SharedString = key.into();
            ui.window()
                .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            ui.window()
                .dispatch_event(WindowEvent::KeyReleased { text });
        }
        fn click(ui: &crate::MainWindow, x: f32, y: f32) {
            let position = LogicalPosition::new(x, y);
            for event in [
                WindowEvent::PointerMoved { position },
                WindowEvent::PointerPressed {
                    position,
                    button: PointerEventButton::Left,
                },
                WindowEvent::PointerReleased {
                    position,
                    button: PointerEventButton::Left,
                },
            ] {
                ui.window().dispatch_event(event);
            }
            ui.window().dispatch_event(WindowEvent::PointerMoved {
                position: LogicalPosition::new(180.0, 100.0),
            });
        }
        fn matches(pixel: Rgb8Pixel, color: slint::Color) -> bool {
            (pixel.r, pixel.g, pixel.b) == (color.red(), color.green(), color.blue())
        }
        fn selected_y(pixels: &[Rgb8Pixel], color: slint::Color, x: usize) -> f32 {
            let ys: Vec<_> = (100..690)
                .filter(|y| matches(pixels[y * 1100 + x], color))
                .collect();
            assert!(!ys.is_empty(), "Selected navigation row must be visible");
            ys.iter().sum::<usize>() as f32 / ys.len() as f32
        }
        fn focus_row(ui: &crate::MainWindow, x: std::ops::Range<usize>, y: std::ops::Range<usize>) {
            let color = ui.global::<crate::Theme>().get_secondary();
            for _ in 0..80 {
                key(ui, Key::Tab);
                let pixels = render(ui);
                let count = y
                    .clone()
                    .flat_map(|y| x.clone().map(move |x| y * 1100 + x))
                    .filter(|&i| matches(pixels[i], color))
                    .count();
                if count > 150 {
                    return;
                }
            }
            panic!("Tab must reach a navigation row");
        }

        slint::platform::set_platform(Box::new(Offscreen)).unwrap();
        let ui = crate::MainWindow::new().unwrap();
        TEST_WINDOW.with(|slot| {
            slot.borrow()
                .as_ref()
                .unwrap()
                .set_size(PhysicalSize::new(1100, 736))
        });
        ui.invoke_set_theme(1);
        let folder = tempfile::tempdir().unwrap();
        let controller = Controller::for_test(&ui, folder.path());
        controller.bind_editor();
        ui.show().unwrap();
        ui.set_page("settings".into());
        render(&ui);
        // The selected Settings category shows a primary indicator bar at its left edge;
        // categories are 36 px rows with 4 px spacing.
        let indicator = ui.global::<crate::Theme>().get_primary();
        let (bar_x, row_step) = (13, 40.0);
        let first_y = selected_y(&render(&ui), indicator, bar_x);
        for index in [3, 0, 4, 1, 2] {
            let target = first_y + index as f32 * row_step;
            click(&ui, 100.0, target);
            assert!(
                (selected_y(&render(&ui), indicator, bar_x) - target).abs() < 2.0,
                "Settings category {index} must select with one click"
            );
        }
        focus_row(&ui, 12..196, 110..320);
        key(&ui, Key::Return);
        key(&ui, Key::DownArrow);
        assert!((selected_y(&render(&ui), indicator, bar_x) - (first_y + row_step)).abs() < 2.0);
        key(&ui, Key::UpArrow);
        key(&ui, Key::Space);
        assert!((selected_y(&render(&ui), indicator, bar_x) - first_y).abs() < 2.0);
        let selected = ui.global::<crate::Theme>().get_secondary_container();

        controller.open_editor(None);
        let bridge = ui.global::<EditorBridge>();
        // Action rows live in the middle editor panel; x = 380 is in the row select area,
        // left of the run and visibility buttons.
        let tree_x = 380;
        let first_y = selected_y(&render(&ui), selected, tree_x);
        click(&ui, tree_x as f32, first_y + 36.0);
        assert_eq!(
            bridge.get_selected_action(),
            1,
            "Action must select with one click"
        );
        for _ in 0..20 {
            bridge.invoke_add_action("custom".into());
        }
        // Return selection to the first row without changing the list model.
        bridge.invoke_select_action(0);
        render(&ui);
        focus_row(&ui, 252..468, 110..670);
        key(&ui, Key::Return);
        assert_eq!(bridge.get_selected_action(), 0);
        let model = bridge.get_actions();
        for index in 1..23 {
            key(&ui, Key::DownArrow);
            assert_eq!(
                bridge.get_selected_action(),
                index,
                "Down must retain focus"
            );
            assert_eq!(
                bridge.get_actions(),
                model,
                "Selecting must preserve the model"
            );
            assert!(selected_y(&render(&ui), selected, tree_x) < 680.0);
        }
        key(&ui, Key::DownArrow);
        assert_eq!(bridge.get_selected_action(), 22);
        for index in (0..22).rev() {
            key(&ui, Key::UpArrow);
            assert_eq!(bridge.get_selected_action(), index, "Up must retain focus");
            render(&ui);
        }
        key(&ui, Key::UpArrow);
        key(&ui, Key::Space);
        assert_eq!(bridge.get_selected_action(), 0);
        assert_eq!(bridge.get_error(), "");

        // Exercise real icon hit targets and persistence through the controller.
        controller.bind_app_drag(ui.global());
        let settings = crate::data::Settings::default();
        for (index, name) in ["Alpha", "Beta", "Gamma"].into_iter().enumerate() {
            let mut app = AppDef::new(&name.to_lowercase(), name, &settings);
            app.order = (index as i32 + 1) * 10;
            controller.store().save_app(&app).unwrap();
        }
        ui.set_page("".into());
        controller.reload_apps();
        let pixels = render(&ui);
        let icon_color = ui.global::<crate::Theme>().get_primary_container();
        let mut icon_centers = Vec::new();
        let mut band = Vec::new();
        for y in 100..650 {
            let count = (22..54)
                .filter(|x| matches(pixels[y * 1100 + x], icon_color))
                .count();
            if count > 10 {
                band.push(y);
            } else if !band.is_empty() {
                icon_centers.push(band.iter().sum::<usize>() as f32 / band.len() as f32);
                band.clear();
            }
        }
        assert_eq!(
            icon_centers.len(),
            3,
            "Each card must have one icon drag handle"
        );
        let order = || {
            ui.get_apps()
                .iter()
                .map(|a| a.id.to_string())
                .collect::<Vec<_>>()
        };
        let drag = |x: f32, from: f32, to: f32| {
            ui.window().dispatch_event(WindowEvent::PointerPressed {
                position: LogicalPosition::new(x, from),
                button: PointerEventButton::Left,
            });
            ui.window().dispatch_event(WindowEvent::PointerMoved {
                position: LogicalPosition::new(x, to),
            });
            render(&ui);
            ui.window().dispatch_event(WindowEvent::PointerReleased {
                position: LogicalPosition::new(x, to),
                button: PointerEventButton::Left,
            });
            render(&ui);
        };
        drag(110.0, icon_centers[0], icon_centers[2] + 20.0);
        assert_eq!(
            order(),
            ["alpha", "beta", "gamma"],
            "Dragging text must not reorder"
        );
        click(&ui, 38.0, icon_centers[0]);
        assert_eq!(
            order(),
            ["alpha", "beta", "gamma"],
            "An icon click must not reorder"
        );
        drag(38.0, icon_centers[0], icon_centers[2] + 20.0);
        assert_eq!(order(), ["beta", "gamma", "alpha"]);
        controller.reload_apps();
        assert_eq!(
            order(),
            ["beta", "gamma", "alpha"],
            "Dropped order must survive reload"
        );
        render(&ui);
        drag(38.0, icon_centers[2], icon_centers[0] - 10.0);
        assert_eq!(order(), ["alpha", "beta", "gamma"]);
        drag(38.0, icon_centers[0], 730.0);
        assert_eq!(
            order(),
            ["alpha", "beta", "gamma"],
            "Outside drop must cancel"
        );
        let mut cards = ui.get_apps().iter().collect::<Vec<_>>();
        cards[0].agent = "A coding agent with a very long display name".into();
        cards[0].name = "An application with a very long display name".into();
        cards[0].status = "failed".into();
        cards[1].status = "stopped".into();
        ui.set_apps(ModelRc::new(VecModel::from(cards)));
        let pixels = render(&ui);
        let color = ui.global::<crate::Theme>().get_on_surface_variant();
        let more_x = |center: f32| {
            let xs = ((center as usize - 14)..(center as usize + 14))
                .flat_map(|y| (245..295).map(move |x| (x, y)))
                .filter(|&(x, y)| matches(pixels[y * 1100 + x], color))
                .map(|(x, _)| x)
                .collect::<Vec<_>>();
            assert!(!xs.is_empty(), "More icon must stay visible");
            xs.iter().sum::<usize>() as f32 / xs.len() as f32
        };
        // Both headers keep their More icon at the same trailing position.
        // The second card shifts down by 8 px because the first now has a chip.
        assert!((more_x(icon_centers[0]) - more_x(icon_centers[1] + 8.0)).abs() < 1.0);

        for surface in [
            super::super::modes::Surface::Compact,
            super::super::modes::Surface::Popup,
        ] {
            assert!(controller.ensure_window(surface));
        }
        ui.invoke_set_theme(1);
        let compact = controller.modes.compact().unwrap();
        let popup = controller.modes.popup().unwrap();
        compact.invoke_set_theme(1);
        popup.invoke_set_theme(1);
        compact.show().unwrap();
        popup.show().unwrap();
        for index in [1, 2] {
            let window = TEST_WINDOWS.with(|windows| windows.borrow()[index].clone());
            window.set_size(PhysicalSize::new(360, 420));
            let draw = || {
                slint::platform::update_timers_and_animations();
                let mut pixels = vec![Rgb8Pixel::default(); 360 * 420];
                window.request_redraw();
                window.draw_if_needed(|renderer| {
                    renderer.render(&mut pixels, 360);
                });
                pixels
            };
            let pixels = draw();
            let mut centers = Vec::new();
            let mut band = Vec::new();
            for y in 36..380 {
                let count = (8..50)
                    .filter(|x| matches(pixels[y * 360 + x], icon_color))
                    .count();
                if count > 10 {
                    band.push(y);
                } else if !band.is_empty() {
                    centers.push(band.iter().sum::<usize>() as f32 / band.len() as f32);
                    band.clear();
                }
            }
            assert_eq!(
                centers.len(),
                3,
                "Mini app list must expose three icon handles"
            );
            let mut expected = order();
            expected.rotate_left(1);
            window.dispatch_event(WindowEvent::PointerPressed {
                position: LogicalPosition::new(30.0, centers[0]),
                button: PointerEventButton::Left,
            });
            window.dispatch_event(WindowEvent::PointerMoved {
                position: LogicalPosition::new(30.0, centers[2] + 25.0),
            });
            draw();
            window.dispatch_event(WindowEvent::PointerReleased {
                position: LogicalPosition::new(30.0, centers[2] + 25.0),
                button: PointerEventButton::Left,
            });
            draw();
            assert_eq!(
                order(),
                expected,
                "Mini icon drag must persist and synchronize app order"
            );
        }

        controller.bind_home();
        let groups: crate::data::Groups = serde_json::from_value(serde_json::json!({"groups":[
            {"id":"work","name":"Work"},
            {"id":"child","name":"Child","parentId":"work"},
            {"id":"nested","name":"Nested","parentId":"child"},
            {"id":"outside","name":"Outside"}
        ]}))
        .unwrap();
        controller.store().save_groups(&groups).unwrap();
        for (index, (id, name)) in [
            ("alpha", "Find alpha"),
            ("beta", "Hidden beta"),
            ("gamma", "Find gamma"),
            ("delta", "Hidden delta"),
        ]
        .into_iter()
        .enumerate()
        {
            let mut app = AppDef::new(id, name, &settings);
            app.group = "nested".into();
            app.order = (index as i32 + 1) * 10;
            controller.store().save_app(&app).unwrap();
        }
        controller.reload_apps();
        ui.invoke_home_group_selected(1);
        ui.invoke_home_find("Find".into());
        let visible_apps = || {
            ui.get_home_rows()
                .iter()
                .filter(|row| !row.header)
                .map(|row| ui.get_apps().row_data(row.app_index as usize).unwrap().id)
                .collect::<Vec<_>>()
        };
        assert_eq!(visible_apps(), ["alpha", "gamma"]);
        let mini = || {
            controller
                .modes
                .compact()
                .unwrap()
                .global::<crate::MiniBridge>()
                .get_apps()
                .row_count()
        };
        assert_eq!(mini(), 4);
        // The Full drop target is Gamma even though its visible index is 1.
        ui.global::<crate::AppDrag>()
            .invoke_reordered("alpha".into(), "gamma".into(), true);
        assert_eq!(visible_apps(), ["gamma", "alpha"]);
        assert_eq!(order(), ["beta", "gamma", "alpha", "delta"]);
        for mode in [
            crate::data::Mode::Compact,
            crate::data::Mode::Icon,
            crate::data::Mode::Full,
        ] {
            controller.switch_mode(mode);
            assert_eq!(visible_apps(), ["gamma", "alpha"]);
            assert_eq!(mini(), 4);
            assert_eq!(
                controller
                    .modes
                    .popup()
                    .unwrap()
                    .global::<crate::MiniBridge>()
                    .get_apps()
                    .row_count(),
                4
            );
        }
        ui.invoke_home_find("".into());

        let mut app = controller.app("gamma").unwrap();
        controller
            .store()
            .write_script(&mut app, "run", "Start-Sleep -Seconds 20")
            .unwrap();
        controller.store().save_app(&app).unwrap();
        controller.reload_apps();
        let crate::runner::StartOutcome::Started(run) = controller
            .manager()
            .start(crate::runner::RunRequest::ui("gamma", "run"))
            .unwrap()
        else {
            panic!("the fixture run must start");
        };
        let id = run.info().run_id;
        controller.display(Some(id.clone()));
        controller.refresh_nav();
        ui.invoke_home_toggle_group("child".into());
        assert!(visible_apps().is_empty());
        assert_eq!(ui.get_output_run_id(), id.as_str());
        assert_eq!(controller.state.borrow().aggregate, "running");
        run.stop();
        run.wait(std::time::Duration::from_secs(5));
        let saved = controller.store().load_window_state();
        assert_eq!(
            saved.home_group,
            crate::data::HomeGroup::Named("work".into())
        );
        assert!(saved.collapsed_groups.contains("child"));
        controller.state.borrow_mut().home =
            super::super::home::HomeView::new(saved.home_group, saved.collapsed_groups);
        controller.reload_apps();
        assert_eq!(ui.get_home_group_index(), 1);
        assert!(visible_apps().is_empty());
        ui.invoke_home_find("gamma".into());
        assert_eq!(visible_apps(), ["gamma"]);

        controller.open_editor(Some("gamma".into()));
        let child = bridge
            .get_group_ids()
            .iter()
            .position(|id| id == "child")
            .unwrap();
        bridge.set_group_index(child as i32);
        bridge.set_app_description("First line.\nSecond line.".into());
        bridge.set_action_description("Build documentation.".into());
        bridge.invoke_save();
        assert_eq!(bridge.get_error(), "");
        let saved_app = controller.app("gamma").unwrap();
        assert_eq!(saved_app.group, "child");
        assert_eq!(
            saved_app.description.as_deref(),
            Some("First line.\nSecond line.")
        );
        assert_eq!(
            saved_app.action("build").unwrap().description.as_deref(),
            Some("Build documentation.")
        );
        controller.bind_groups();
        render(&ui);
        click(&ui, 186.0, 668.0);
        assert_eq!(ui.get_page(), "groups");
        let groups_ui = ui.global::<crate::GroupBridge>();
        let child = groups_ui
            .get_group_ids()
            .iter()
            .position(|id| id == "child")
            .unwrap();
        groups_ui.invoke_select(child as i32);
        assert_eq!(
            groups_ui.get_parent_ids().iter().collect::<Vec<_>>(),
            ["", "work", "outside"]
        );
        groups_ui.set_parent_index(2);
        groups_ui.set_name("Renamed child".into());
        groups_ui.invoke_save();
        assert_eq!(groups_ui.get_error(), "");
        let groups = controller.store().load_groups();
        assert_eq!(groups.groups[1].name, "Renamed child");
        assert_eq!(groups.groups[1].parent_id.as_deref(), Some("outside"));
        assert_eq!(groups.groups[2].parent_id.as_deref(), Some("child"));
        assert_eq!(controller.app("gamma").unwrap().group, "child");
        groups_ui.invoke_remove();
        assert_eq!(groups_ui.get_error(), "");
        assert_eq!(controller.app("gamma").unwrap().group, "outside");
        assert_eq!(controller.app("alpha").unwrap().group, "nested");
        assert_eq!(
            controller.store().load_groups().groups[1]
                .parent_id
                .as_deref(),
            Some("outside")
        );
        assert!(
            !controller
                .store()
                .load_window_state()
                .collapsed_groups
                .contains("child")
        );

        controller.bind_settings();
        controller.open_settings();
        let settings = ui.global::<crate::SettingsBridge>();
        settings.set_when_running_index(3);
        settings.set_retention_build(2);
        settings.set_single_use_history("73".into());
        settings.invoke_changed();
        let saved = controller.store().load_settings();
        assert_eq!(saved.default_when_running, WhenRunning::Parallel);
        assert_eq!(saved.default_retention.build, Retention::Forever);
        assert_eq!(saved.single_use_history, 73);

        // The session renders in Software: saving that choice needs no restart, and
        // another choice asks for one. Later keeps the choice.
        assert!(settings.get_renderer_hint().contains("uses Software"));
        settings.set_renderer_index(1);
        settings.invoke_changed();
        assert!(!ui.get_exit_visible());
        assert!(!settings.get_renderer_hint().contains("This session"));
        settings.set_renderer_index(0);
        settings.invoke_changed();
        assert!(ui.get_exit_visible());
        assert_eq!(ui.get_exit_button(), "Restart now");
        assert_eq!(ui.get_exit_cancel(), "Later");
        controller.exit_answer("cancel");
        assert!(!ui.get_exit_visible());
        assert_eq!(ui.get_exit_cancel(), "Cancel");
        assert_eq!(
            controller.store().load_settings().renderer,
            crate::data::Renderer::Hardware
        );

        settings.set_single_use_history("1001".into());
        settings.invoke_changed();
        assert_eq!(controller.store().load_settings().single_use_history, 73);

        let mut external = AppDef::new("draft-conflict", "Original", &saved);
        controller.store().save_app(&external).unwrap();
        controller.open_editor(Some(external.id.clone()));
        assert!(!controller.profile_draft_dirty());
        ui.global::<EditorBridge>().set_name("Local edits".into());
        assert!(controller.profile_draft_dirty());
        external.name = "External edits".into();
        controller.store().save_app(&external).unwrap();
        assert!(controller.save_profile_draft().is_err());
        assert_eq!(ui.global::<EditorBridge>().get_name(), "Local edits");
        let crate::data::LoadedApp::Ok(on_disk) = controller.store().load_app(&external.id) else {
            panic!("app should still be readable");
        };
        assert_eq!(on_disk.name, "External edits");
    }

    #[test]
    fn remove_last_action_and_restore_defaults_without_duplicate_roles() {
        let settings = crate::data::Settings::default();
        let mut draft = Draft {
            step_scripts: StepScripts::new(),
            selected_stage: None,
            step_env: Rc::new(VecModel::default()),
            app: AppDef::new("a", "A", &settings),
            is_new: true,
            scripts: HashMap::from([("build".into(), "old script".into())]),
            selected: 0,
            selected_structure: None,
            icon: None,
            action_icons: HashMap::new(),
            baseline: None,
            app_env: Rc::new(VecModel::default()),
            action_env: Rc::new(VecModel::default()),
        };
        for _ in 0..3 {
            draft.remove_selected();
        }
        assert!(draft.app.actions.items.is_empty());
        assert!(draft.scripts.is_empty());
        draft.remove_selected();
        draft.app.validate().unwrap();
        for kind in [ActionKind::Build, ActionKind::Run, ActionKind::BuildRun] {
            draft.add_action(kind, &settings).unwrap();
            let action = draft.app.action_of(kind).unwrap();
            assert_eq!(action.retention, settings.default_retention(kind));
            assert_eq!(action.when_running, settings.default_when_running);
            assert!(action.script.is_none());
            assert!(draft.add_action(kind, &settings).is_err());
        }
        draft.add_action(ActionKind::Custom, &settings).unwrap();
        draft.app.actions.items[draft.selected].id = "custom-build".into();
        draft.app.validate().unwrap();
    }

    #[test]
    fn retention_controls_round_trip() {
        assert_eq!(parse_retention(0, "").unwrap(), Retention::Off);
        assert_eq!(parse_retention(2, "x").unwrap(), Retention::Forever);
        assert_eq!(
            parse_retention(1, " 7 ").unwrap(),
            Retention::Last { count: 7 }
        );
        assert!(parse_retention(1, "0").is_err());
        assert!(parse_retention(1, "abc").is_err());
        assert_eq!(
            retention_controls(Retention::Last { count: 3 }),
            (1, "3".into())
        );
    }

    #[test]
    fn when_running_mapping() {
        for rule in [
            WhenRunning::Ask,
            WhenRunning::Reject,
            WhenRunning::Restart,
            WhenRunning::Parallel,
        ] {
            assert_eq!(when_running_of(when_running_index(rule)), rule);
        }
    }

    #[test]
    fn env_table_validation() {
        let model = VecModel::from(vec![
            EnvRow {
                key: "A".into(),
                value: "1".into(),
            },
            EnvRow {
                key: " ".into(),
                value: "ignored".into(),
            },
        ]);
        assert_eq!(env_of(&model).unwrap().len(), 1);
        model.push(EnvRow {
            key: "A".into(),
            value: "2".into(),
        });
        assert!(env_of(&model).is_err());
    }
}
