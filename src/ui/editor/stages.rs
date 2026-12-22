//! The stage list of a pipeline in the app editor: adding, moving, grouping, and removing
//! steps in the draft, and the fields of the selected step.

use std::collections::HashMap;

use anyhow::{Context, Result, bail};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use super::{Controller, Draft, env_of, env_rows};
use crate::data::{
    ActionDef, ActionKind, AppDef, LoadedApp, ParallelGroup, Stage, Step, Store, ids, pipeline,
};
use crate::{EditorBridge, EnvRow, StageRow};

/// Inline scripts of the draft by pipeline id and step id.
pub(super) type StepScripts = HashMap<(String, String), String>;

/// Dropdown options as `(id, label)`.
type Choices = Vec<(String, String)>;

/// An entry of the stage list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum StageKey {
    /// A step, by id.
    Step(String),
    /// A parallel group, by its position in the stages.
    Group(usize),
}

impl StageKey {
    fn parse(key: &str) -> Option<StageKey> {
        let (kind, value) = key.split_once(':')?;
        match kind {
            "s" => Some(StageKey::Step(value.into())),
            "g" => Some(StageKey::Group(value.parse().ok()?)),
            _ => None,
        }
    }

    fn text(&self) -> String {
        match self {
            StageKey::Step(id) => format!("s:{id}"),
            StageKey::Group(index) => format!("g:{index}"),
        }
    }
}

/// Position of a step: its stage, and its place in the group when it belongs to one.
fn locate(stages: &[Stage], id: &str) -> Option<(usize, Option<usize>)> {
    stages.iter().enumerate().find_map(|(index, stage)| {
        let place = stage.steps().iter().position(|step| step.id == id)?;
        Some((index, matches!(stage, Stage::Parallel(_)).then_some(place)))
    })
}

fn exists(stages: &[Stage], key: &StageKey) -> bool {
    match key {
        StageKey::Step(id) => locate(stages, id).is_some(),
        StageKey::Group(index) => matches!(stages.get(*index), Some(Stage::Parallel(_))),
    }
}

/// Takes an entry out and leaves an empty group in its place, so the positions of the other
/// stages do not change. [`drop_empty_groups`] removes it afterwards.
fn take(stages: &mut [Stage], key: &StageKey) -> Option<Stage> {
    let hole = || {
        Stage::Parallel(ParallelGroup {
            parallel: Vec::new(),
            fail_fast: false,
        })
    };
    match key {
        StageKey::Group(index) => {
            exists(stages, key).then(|| std::mem::replace(&mut stages[*index], hole()))
        }
        StageKey::Step(id) => match locate(stages, id)? {
            (stage, None) => Some(std::mem::replace(&mut stages[stage], hole())),
            (stage, Some(place)) => match &mut stages[stage] {
                Stage::Parallel(group) => Some(Stage::Step(group.parallel.remove(place))),
                Stage::Step(_) => None,
            },
        },
    }
}

fn drop_empty_groups(stages: &mut Vec<Stage>) {
    stages.retain(|stage| !stage.steps().is_empty());
}

/// Moves an entry next to (`before`, `after`) or `into` another one, or to the end without a
/// target. A step dropped beside a step of a group joins that group; a group never enters
/// another group. A group that loses its last step disappears. Returns the entry's new key,
/// or `None` when nothing can move.
pub(super) fn move_stage(
    stages: &mut Vec<Stage>,
    source: &StageKey,
    target: Option<&StageKey>,
    zone: &str,
) -> Option<StageKey> {
    if target == Some(source) || !target.is_none_or(|target| exists(stages, target)) {
        return None;
    }
    if let (StageKey::Group(group), Some(StageKey::Step(id))) = (source, target)
        && locate(stages, id)?.0 == *group
    {
        return None;
    }
    let moved = take(stages, source)?;
    let first = moved.steps().first()?.id.clone();
    let after = usize::from(zone != "before");
    let end = stages.len();
    // The stage to insert at, or the group and the place in it.
    let (stage, place) = match target {
        None => (end, None),
        Some(StageKey::Group(index)) if zone == "into" => {
            (*index, Some(stages[*index].steps().len()))
        }
        // Below a group's header is the start of the group.
        Some(StageKey::Group(index)) if after == 1 => (*index, Some(0)),
        Some(StageKey::Group(index)) => (*index, None),
        Some(StageKey::Step(id)) => match locate(stages, id)? {
            (stage, Some(place)) => (stage, Some(place + after)),
            (stage, None) => (stage + after, None),
        },
    };
    match (moved, place) {
        (Stage::Step(step), Some(place)) => {
            if let Stage::Parallel(group) = &mut stages[stage] {
                group.parallel.insert(place, step);
            }
        }
        (moved, Some(_)) => stages.insert(stage + after, moved),
        (moved, None) => stages.insert(stage, moved),
    }
    drop_empty_groups(stages);
    Some(match source {
        StageKey::Step(id) => StageKey::Step(id.clone()),
        StageKey::Group(_) => StageKey::Group(locate(stages, &first)?.0),
    })
}

/// Moves an entry one place up (`-1`) or down (`1`), into and out of the groups it passes.
pub(super) fn nudge(stages: &mut Vec<Stage>, key: &StageKey, delta: i32) -> Option<StageKey> {
    let up = delta < 0;
    let (stage, place) = match key {
        StageKey::Group(index) => (*index, None),
        StageKey::Step(id) => locate(stages, id)?,
    };
    let step_key = |step: &Step| StageKey::Step(step.id.clone());
    if let Some(place) = place {
        let group = stages[stage].steps();
        let next = if up {
            place.checked_sub(1)
        } else {
            Some(place + 1)
        };
        if let Some(neighbor) = next.and_then(|next| group.get(next)) {
            let target = step_key(neighbor);
            return move_stage(
                stages,
                key,
                Some(&target),
                if up { "before" } else { "after" },
            );
        }
        // Leaves the group: above its header, or below its last step.
        if group.len() == 1 {
            let step = stages[stage].steps()[0].clone();
            stages[stage] = Stage::Step(step);
            return Some(key.clone());
        }
        let moved = take(stages, key)?;
        stages.insert(stage + usize::from(!up), moved);
        return Some(key.clone());
    }
    let neighbor = if up { stage.checked_sub(1)? } else { stage + 1 };
    let enters =
        matches!(key, StageKey::Step(_)) && matches!(stages.get(neighbor)?, Stage::Parallel(_));
    if enters {
        let zone = if up { "into" } else { "after" };
        return move_stage(stages, key, Some(&StageKey::Group(neighbor)), zone);
    }
    if neighbor >= stages.len() {
        return None;
    }
    stages.swap(stage, neighbor);
    Some(match key {
        StageKey::Step(id) => StageKey::Step(id.clone()),
        StageKey::Group(_) => StageKey::Group(neighbor),
    })
}

/// Gives steps that are not saved yet an id made from their final name, and returns the
/// inline scripts to write as `(pipeline id, step id, script)`.
pub(super) fn finish(
    app: &mut AppDef,
    previous: &AppDef,
    scripts: &StepScripts,
) -> Result<Vec<(String, String, String)>> {
    let mut result = Vec::new();
    for action in &mut app.actions.items {
        if action.kind != ActionKind::Pipeline {
            continue;
        }
        let saved = previous.action(&action.id);
        let is_saved = |id: &str| saved.is_some_and(|saved| saved.step(id).is_some());
        let mut used: Vec<String> = action
            .pipeline_steps()
            .filter(|step| is_saved(&step.id))
            .map(|step| step.id.clone())
            .collect();
        let (pipeline_id, pipeline_name) = (action.id.clone(), action.name.clone());
        for step in action.stages.iter_mut().flat_map(|stage| stage.steps_mut()) {
            let script = scripts.get(&(pipeline_id.clone(), step.id.clone()));
            if !is_saved(&step.id) {
                let name = step.name.as_deref().or(step.action.as_deref());
                step.id = ids::unique_slug(name.unwrap_or("step"), |id| {
                    used.iter().any(|other| other == id)
                });
                used.push(step.id.clone());
            }
            if step.script.is_some() {
                let script = script
                    .filter(|script| !script.trim().is_empty())
                    .with_context(|| {
                        format!(
                            "the script of step \"{}\" in {pipeline_name} is empty",
                            step.label()
                        )
                    })?;
                step.script = Some(pipeline::step_script(&pipeline_id, &step.id));
                result.push((pipeline_id.clone(), step.id.clone(), script.clone()));
            }
        }
    }
    Ok(result)
}

impl Draft {
    /// The selected action when it is a pipeline.
    fn pipeline(&self) -> Option<&ActionDef> {
        self.app
            .actions
            .items
            .get(self.selected)
            .filter(|a| self.selected_structure.is_none() && a.kind == ActionKind::Pipeline)
    }

    fn pipeline_mut(&mut self) -> Option<&mut ActionDef> {
        let id = self.pipeline()?.id.clone();
        self.app.action_mut(&id)
    }

    fn selected_step(&self) -> Option<&Step> {
        match self.selected_stage.as_ref()? {
            StageKey::Step(id) => self.pipeline()?.step(id),
            StageKey::Group(_) => None,
        }
    }

    fn selected_step_mut(&mut self) -> Option<&mut Step> {
        match self.selected_stage.clone()? {
            StageKey::Step(id) => self.pipeline_mut()?.step_mut(&id),
            StageKey::Group(_) => None,
        }
    }

    /// Loads the inline scripts of a pipeline from disk.
    pub(super) fn load_step_scripts(
        scripts: &mut StepScripts,
        store: &Store,
        app: &AppDef,
        action: &ActionDef,
    ) {
        for step in action.pipeline_steps().filter(|step| step.script.is_some()) {
            scripts.insert(
                (action.id.clone(), step.id.clone()),
                store.read_step_script(app, &action.id, &step.id),
            );
        }
    }

    /// Changes the stages of the selected pipeline and selects the returned entry. An
    /// invalid result is undone.
    fn edit_stages(
        &mut self,
        edit: impl FnOnce(&mut Vec<Stage>) -> Option<StageKey>,
    ) -> Result<()> {
        let action = self.pipeline_mut().context("no pipeline is selected")?;
        let before = action.stages.clone();
        let Some(key) = edit(&mut action.stages) else {
            action.stages = before;
            return Ok(());
        };
        if let Err(error) = self.app.validate() {
            if let Some(action) = self.pipeline_mut() {
                action.stages = before;
            }
            bail!(error);
        }
        self.selected_stage = Some(key);
        Ok(())
    }

    /// Adds an `action` step, a `script` step, or a parallel `group` with one step, after
    /// the selected entry.
    fn add_stage(&mut self, kind: &str) -> Result<()> {
        let pipeline = self.pipeline().context("no pipeline is selected")?;
        let taken = |id: &str| pipeline.step(id).is_some();
        let target = self
            .app
            .actions
            .items
            .iter()
            .find(|a| a.kind != ActionKind::Pipeline && !a.single_use);
        let step = match target {
            Some(target) if kind != "script" => Step {
                id: ids::unique_slug(&target.id, taken),
                action: Some(target.id.clone()),
                ..Step::default()
            },
            _ => {
                let name = (1..)
                    .map(|number| match number {
                        1 => "Script".to_owned(),
                        number => format!("Script {number}"),
                    })
                    .find(|name| {
                        !pipeline
                            .pipeline_steps()
                            .any(|step| step.name.as_ref() == Some(name))
                    })
                    .context("no free step name")?;
                let id = ids::unique_slug(&name, taken);
                Step {
                    script: Some(pipeline::step_script(&pipeline.id, &id)),
                    id,
                    name: Some(name),
                    ..Step::default()
                }
            }
        };
        let script = step
            .script
            .is_some()
            .then(|| (pipeline.id.clone(), step.id.clone()));
        let selected = self
            .selected_stage
            .clone()
            .filter(|key| exists(&pipeline.stages, key));
        self.edit_stages(|stages| {
            let last = stages.len();
            let key = if kind == "group" {
                stages.push(Stage::Parallel(ParallelGroup {
                    parallel: vec![step],
                    fail_fast: false,
                }));
                StageKey::Group(last)
            } else {
                let key = StageKey::Step(step.id.clone());
                stages.push(Stage::Step(step));
                key
            };
            let zone = match selected {
                Some(StageKey::Group(_)) => "into",
                _ => "after",
            };
            move_stage(stages, &key, selected.as_ref(), zone)
        })?;
        if let Some(key) = script {
            self.step_scripts.insert(key, String::new());
        }
        Ok(())
    }

    fn remove_stage(&mut self, key: &StageKey) {
        let Some(action) = self.pipeline_mut() else {
            return;
        };
        let id = action.id.clone();
        let Some(removed) = take(&mut action.stages, key) else {
            return;
        };
        drop_empty_groups(&mut action.stages);
        for step in removed.steps() {
            self.step_scripts.remove(&(id.clone(), step.id.clone()));
        }
        if self.selected_stage.as_ref() == Some(key) {
            self.selected_stage = None;
        }
    }

    /// The draft as it would be saved, for checking references: actions have a script when
    /// their script field is not empty.
    fn as_owner(&self, name: &str) -> AppDef {
        let mut app = self.app.clone();
        app.name = name.trim().to_owned();
        for action in &mut app.actions.items {
            action.script = self
                .scripts
                .get(&action.id)
                .filter(|script| !script.trim().is_empty())
                .map(|_| String::new());
        }
        app
    }

    /// Names of the draft's pipelines that use what the delete button removes.
    pub(super) fn pipelines_losing_selection(&self) -> Vec<String> {
        let Some(key) = self.selection() else {
            return Vec::new();
        };
        let removed = self.app.actions.clone().remove(&key);
        let ids: Vec<&str> = removed.iter().map(|action| action.id.as_str()).collect();
        self.app
            .dependent_pipelines(&ids)
            .into_iter()
            .map(str::to_owned)
            .collect()
    }
}

/// The apps and actions a step can target as `(id, label)`. A missing current value stays in
/// the list, so opening the editor never changes it.
fn step_choices(draft: &Draft, apps: &[LoadedApp], step: &Step) -> (Choices, Choices) {
    let owner = &draft.app.id;
    let mut app_choices = vec![(owner.clone(), "This app".to_owned())];
    app_choices.extend(apps.iter().filter_map(|loaded| match loaded {
        LoadedApp::Ok(app) if draft.is_new || app.id != *owner => {
            Some((app.id.clone(), app.name.clone()))
        }
        _ => None,
    }));
    let keep = |choices: &mut Choices, id: &str| {
        if !choices.iter().any(|(choice, _)| choice == id) {
            choices.push((id.to_owned(), format!("{id} (missing)")));
        }
    };
    let app_id = step.app_id(owner);
    keep(&mut app_choices, app_id);
    let target = if app_id == owner {
        Some(&draft.app)
    } else {
        find(apps, app_id)
    };
    let mut actions: Vec<_> = target
        .into_iter()
        .flat_map(|app| &app.actions.items)
        .filter(|a| a.kind != ActionKind::Pipeline && !a.single_use)
        .map(|a| (a.id.clone(), a.name.clone()))
        .collect();
    if let Some(action) = step.action.as_deref().filter(|id| !id.is_empty()) {
        keep(&mut actions, action);
    }
    (app_choices, actions)
}

fn find<'a>(apps: &'a [LoadedApp], id: &str) -> Option<&'a AppDef> {
    apps.iter().find_map(|loaded| match loaded {
        LoadedApp::Ok(app) if app.id == id => Some(app),
        _ => None,
    })
}

fn labels(choices: &[(String, String)]) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(
        choices
            .iter()
            .map(|(_, label)| SharedString::from(label))
            .collect::<Vec<_>>(),
    ))
}

impl Controller {
    /// Shows the stages of the selected pipeline and the fields of its selected step.
    pub(super) fn load_stages(&self, d: &Draft) {
        let ui = self.ui();
        let g = ui.global::<EditorBridge>();
        let pipeline = d.pipeline();
        g.set_action_is_pipeline(pipeline.is_some());
        let state = self.state.borrow();
        let owner = d.as_owner(&g.get_name());
        let mut rows = Vec::new();
        if let Some(action) = pipeline {
            let row = |step: &Step, nested: bool| {
                let (name, target, warning) = match &step.action {
                    None => {
                        let script = d.step_scripts.get(&(action.id.clone(), step.id.clone()));
                        let empty = script.is_none_or(|script| script.trim().is_empty());
                        (
                            step.label().to_owned(),
                            "Inline script".to_owned(),
                            if empty { "The script is empty." } else { "" }.to_owned(),
                        )
                    }
                    Some(id) => {
                        let app_id = step.app_id(&owner.id);
                        let app = if app_id == owner.id {
                            Some(&owner)
                        } else {
                            find(&state.apps, app_id)
                        };
                        let action = app.and_then(|app| app.action(id));
                        let name = action.map_or(id.as_str(), |action| action.name.as_str());
                        let app_name = app.map_or(app_id, |app| app.name.as_str());
                        let result =
                            pipeline::resolve_step(&owner, step, |id| find(&state.apps, id));
                        let warning = result.err().map_or(String::new(), |e| {
                            // The other reasons start with the name of an app.
                            format!("{}.", e.replacen("there is", "There is", 1))
                        });
                        (
                            step.name.clone().unwrap_or_else(|| name.to_owned()),
                            if app_id == owner.id {
                                name.to_owned()
                            } else {
                                format!("{app_name} › {name}")
                            },
                            warning,
                        )
                    }
                };
                let mut detail = vec![target];
                if step.continue_on_error {
                    detail.push("continues on error".into());
                }
                if step.always {
                    detail.push("always runs".into());
                }
                if let Some(seconds) = step.timeout_seconds {
                    detail.push(format!("{seconds} s limit"));
                }
                StageRow {
                    key: StageKey::Step(step.id.clone()).text().into(),
                    nested,
                    script: step.script.is_some(),
                    name: name.into(),
                    detail: detail.join(" · ").into(),
                    warning: warning.into(),
                    ..StageRow::default()
                }
            };
            for (index, stage) in action.stages.iter().enumerate() {
                if let Stage::Parallel(group) = stage {
                    rows.push(StageRow {
                        key: StageKey::Group(index).text().into(),
                        group: true,
                        name: "Parallel group".into(),
                        detail: format!(
                            "{} at the same time{}",
                            match group.parallel.len() {
                                1 => "1 step".to_owned(),
                                count => format!("{count} steps"),
                            },
                            if group.fail_fast {
                                " · stops at the first failure"
                            } else {
                                ""
                            }
                        )
                        .into(),
                        ..StageRow::default()
                    });
                }
                let nested = matches!(stage, Stage::Parallel(_));
                rows.extend(stage.steps().iter().map(|step| row(step, nested)));
            }
        }
        let selected = d
            .selected_stage
            .as_ref()
            .filter(|key| pipeline.is_some_and(|action| exists(&action.stages, key)));
        let selected_key = selected.map(StageKey::text).unwrap_or_default();
        g.set_stage_warning(
            rows.iter()
                .find(|row| row.key == selected_key.as_str())
                .map(|row| row.warning.clone())
                .unwrap_or_default(),
        );
        // Update rows in place, so the list keeps its keyboard focus.
        let model = g.get_stages();
        match model.as_any().downcast_ref::<VecModel<StageRow>>() {
            Some(model) if model.row_count() == rows.len() => {
                for (index, row) in rows.into_iter().enumerate() {
                    if model.row_data(index).as_ref() != Some(&row) {
                        model.set_row_data(index, row);
                    }
                }
            }
            _ => g.set_stages(ModelRc::new(VecModel::from(rows))),
        }
        g.set_selected_stage(selected_key.into());
        let step = selected.and_then(|_| d.selected_step());
        let entry = match (selected, step) {
            (Some(StageKey::Group(index)), _) => {
                if let Some(Stage::Parallel(group)) =
                    pipeline.and_then(|action| action.stages.get(*index))
                {
                    g.set_group_fail_fast(group.fail_fast);
                }
                "group"
            }
            (_, Some(step)) if step.script.is_some() => "script",
            (_, Some(_)) => "action",
            _ => "",
        };
        g.set_stage_entry_type(entry.into());
        let (Some(action), Some(step)) = (pipeline, step) else {
            d.step_env.set_vec(Vec::new());
            return;
        };
        g.set_step_name(step.name.as_deref().unwrap_or_default().into());
        g.set_step_continue_on_error(step.continue_on_error);
        g.set_step_always(step.always);
        g.set_step_timeout(
            step.timeout_seconds
                .map_or(String::new(), |s| s.to_string())
                .into(),
        );
        g.set_step_working_directory(step.working_directory.as_deref().unwrap_or_default().into());
        d.step_env.set_vec(env_rows(&step.env));
        let script = d.step_scripts.get(&(action.id.clone(), step.id.clone()));
        g.set_step_script(script.cloned().unwrap_or_default().into());
        let (apps, actions) = step_choices(d, &state.apps, step);
        let index = |choices: &[(String, String)], id: &str| {
            choices
                .iter()
                .position(|(choice, _)| choice == id)
                .map_or(-1, |index| index as i32)
        };
        let action_index = index(&actions, step.action.as_deref().unwrap_or_default());
        g.set_step_name_hint(
            actions
                .get(action_index.max(0) as usize)
                .map(|(_, label)| SharedString::from(label))
                .unwrap_or_default(),
        );
        g.set_step_app_labels(labels(&apps));
        g.set_step_app_index(index(&apps, step.app_id(&d.app.id)));
        g.set_step_action_labels(labels(&actions));
        g.set_step_action_index(action_index);
    }

    /// Copies the fields of the selected step or group from the page into the draft.
    pub(super) fn commit_stage(&self, d: &mut Draft) -> Result<()> {
        let ui = self.ui();
        let g = ui.global::<EditorBridge>();
        if let Some(StageKey::Group(index)) = d.selected_stage {
            if let Some(Stage::Parallel(group)) = d
                .pipeline_mut()
                .and_then(|action| action.stages.get_mut(index))
            {
                group.fail_fast = g.get_group_fail_fast();
            }
            return Ok(());
        }
        let env = env_of(&d.step_env)?;
        let pipeline_id = d.pipeline().map(|action| action.id.clone());
        let Some(step) = d.selected_step_mut() else {
            return Ok(());
        };
        let timeout = g.get_step_timeout();
        let timeout = match timeout.trim() {
            "" => None,
            text => Some(text.parse::<u32>().ok().filter(|s| *s > 0).with_context(|| {
                format!(
                    "the time limit of step \"{}\" must be a whole number of at least 1 second",
                    step.label()
                )
            })?),
        };
        let text = |value: SharedString| {
            let value = value.trim();
            (!value.is_empty()).then(|| value.to_owned())
        };
        let name = text(g.get_step_name());
        // An inline step needs a name, so an empty field keeps the previous one.
        if name.is_some() || step.script.is_none() {
            step.name = name;
        }
        step.continue_on_error = g.get_step_continue_on_error();
        step.always = g.get_step_always();
        step.timeout_seconds = timeout;
        step.working_directory = text(g.get_step_working_directory());
        step.env = env;
        if step.script.is_some()
            && let Some(pipeline_id) = pipeline_id
        {
            let key = (pipeline_id, step.id.clone());
            d.step_scripts.insert(key, g.get_step_script().to_string());
        }
        Ok(())
    }

    pub(super) fn bind_stages(self: &std::rc::Rc<Self>) {
        let ui = self.ui();
        let g = ui.global::<EditorBridge>();
        let weak = std::rc::Rc::downgrade(self);
        g.on_stage_select(move |key| {
            if let Some(c) = weak.upgrade() {
                c.edit_tree(|d| {
                    d.selected_stage = StageKey::parse(&key);
                    Ok(())
                });
            }
        });
        let weak = std::rc::Rc::downgrade(self);
        g.on_stage_add(move |kind| {
            if let Some(c) = weak.upgrade() {
                c.edit_tree(|d| d.add_stage(&kind));
            }
        });
        let weak = std::rc::Rc::downgrade(self);
        g.on_stage_remove(move |key| {
            if let (Some(c), Some(key)) = (weak.upgrade(), StageKey::parse(&key)) {
                c.edit_tree(|d| {
                    d.remove_stage(&key);
                    Ok(())
                });
            }
        });
        let weak = std::rc::Rc::downgrade(self);
        g.on_stage_drop(move |source, target, zone| {
            if let (Some(c), Some(source)) = (weak.upgrade(), StageKey::parse(&source)) {
                let target = StageKey::parse(&target);
                c.edit_tree(|d| {
                    d.edit_stages(|stages| move_stage(stages, &source, target.as_ref(), &zone))
                });
            }
        });
        let weak = std::rc::Rc::downgrade(self);
        g.on_stage_nudge(move |key, delta| {
            if let (Some(c), Some(key)) = (weak.upgrade(), StageKey::parse(&key)) {
                c.edit_tree(|d| d.edit_stages(|stages| nudge(stages, &key, delta)));
            }
        });
        let weak = std::rc::Rc::downgrade(self);
        g.on_step_app_selected(move |index| {
            if let Some(c) = weak.upgrade() {
                c.edit_tree(|d| {
                    let state = c.state.borrow();
                    let step = d.selected_step().context("no step is selected")?;
                    let mut step = step.clone();
                    let (apps, _) = step_choices(d, &state.apps, &step);
                    let (app, _) = apps.get(index as usize).context("no such app")?;
                    if step.app_id(&d.app.id) == app {
                        return Ok(());
                    }
                    step.app = (*app != d.app.id).then(|| app.clone());
                    step.action = Some(String::new());
                    // The action of the previous app does not exist here; take the first one.
                    let (_, actions) = step_choices(d, &state.apps, &step);
                    let (action, _) = actions.first().context("this app has no actions")?;
                    step.action = Some(action.clone());
                    *d.selected_step_mut().context("no step is selected")? = step;
                    Ok(())
                });
            }
        });
        let weak = std::rc::Rc::downgrade(self);
        g.on_step_action_selected(move |index| {
            if let Some(c) = weak.upgrade() {
                c.edit_tree(|d| {
                    let state = c.state.borrow();
                    let step = d.selected_step().context("no step is selected")?;
                    let (_, actions) = step_choices(d, &state.apps, step);
                    let (action, _) = actions.get(index as usize).context("no such action")?;
                    let action = action.clone();
                    d.selected_step_mut().context("no step is selected")?.action = Some(action);
                    Ok(())
                });
            }
        });
        let env = |edit: fn(&VecModel<EnvRow>, i32, EnvRow)| {
            let weak = std::rc::Rc::downgrade(self);
            move |index: i32, row: EnvRow| {
                if let Some(c) = weak.upgrade()
                    && let Some(d) = c.editor.borrow().as_ref()
                {
                    edit(&d.step_env, index, row);
                }
            }
        };
        let edited = env(|rows, index, row| {
            if (index as usize) < rows.row_count() {
                rows.set_row_data(index as usize, row);
            }
        });
        g.on_step_env_edited(move |index, key, value| edited(index, EnvRow { key, value }));
        let removed = env(|rows, index, _| {
            if (index as usize) < rows.row_count() {
                rows.remove(index as usize);
            }
        });
        g.on_step_env_removed(move |index| removed(index, EnvRow::default()));
        let added = env(|rows, _, row| rows.push(row));
        g.on_step_env_added(move || added(0, EnvRow::default()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::Settings;

    fn step(id: &str) -> Step {
        Step {
            id: id.into(),
            action: Some("build".into()),
            ..Step::default()
        }
    }

    /// `a (b c) d` for a step, a group of two, and a step.
    fn stages(text: &str) -> Vec<Stage> {
        let mut stages = Vec::new();
        for part in text.split_inclusive([')', ' ']) {
            let part = part.trim();
            if let Some(first) = part.strip_prefix('(') {
                stages.push(Stage::Parallel(ParallelGroup {
                    parallel: vec![step(first.trim_end_matches(')'))],
                    fail_fast: part.ends_with(')'),
                }));
                continue;
            }
            let id = part.trim_end_matches(')');
            if id.is_empty() {
                continue;
            }
            match stages.last_mut() {
                Some(Stage::Parallel(group)) if !group.fail_fast => {
                    group.parallel.push(step(id));
                    group.fail_fast = part.ends_with(')');
                }
                _ => stages.push(Stage::Step(step(id))),
            }
        }
        stages
    }

    fn text(stages: &[Stage]) -> String {
        let ids = |stage: &Stage| {
            let ids: Vec<_> = stage.steps().iter().map(|step| step.id.as_str()).collect();
            ids.join(" ")
        };
        let parts: Vec<_> = stages
            .iter()
            .map(|stage| match stage {
                Stage::Parallel(_) => format!("({})", ids(stage)),
                Stage::Step(_) => ids(stage),
            })
            .collect();
        parts.join(" ")
    }

    #[test]
    fn entries_move_between_stages_and_groups() {
        for (before, source, target, zone, after) in [
            ("a b c", "s:a", "s:c", "after", "b c a"),
            ("a b c", "s:c", "s:a", "before", "c a b"),
            ("a (b c) d", "s:a", "g:1", "into", "(b c a) d"),
            ("a (b c) d", "s:d", "g:1", "after", "a (d b c)"),
            ("a (b c) d", "s:d", "g:1", "before", "a d (b c)"),
            ("a (b c) d", "s:a", "s:b", "after", "(b a c) d"),
            ("a (b c) d", "s:b", "s:d", "after", "a (c) d b"),
            ("a (b) d", "s:b", "s:a", "before", "b a d"),
            ("a (b c) d", "g:1", "s:a", "before", "(b c) a d"),
            ("(a b) (c d)", "g:0", "s:d", "after", "(c d) (a b)"),
            ("(a b) (c d)", "g:1", "g:0", "into", "(a b) (c d)"),
            ("a (b c)", "s:b", "", "after", "a (c) b"),
            // Nothing to do.
            ("a (b c) d", "g:1", "s:c", "after", "a (b c) d"),
            ("a b", "s:a", "s:a", "after", "a b"),
            ("a b", "s:a", "g:1", "into", "a b"),
        ] {
            let mut list = stages(before);
            assert_eq!(text(&list), before);
            let source = StageKey::parse(source).unwrap();
            let target = StageKey::parse(target);
            let key = move_stage(&mut list, &source, target.as_ref(), zone);
            assert_eq!(text(&list), after, "{before}: {source:?} {zone} {target:?}");
            assert!(key.is_none_or(|key| exists(&list, &key)));
        }
    }

    #[test]
    fn a_nudge_passes_through_groups() {
        let walk = |start: &str, key: &str, delta: i32| {
            let mut list = stages(start);
            let mut key = StageKey::parse(key).unwrap();
            let mut seen = Vec::new();
            while let Some(next) = nudge(&mut list, &key, delta) {
                key = next;
                seen.push(text(&list));
            }
            seen
        };
        assert_eq!(
            walk("a (b c) d", "s:a", 1),
            [
                "(a b c) d",
                "(b a c) d",
                "(b c a) d",
                "(b c) a d",
                "(b c) d a"
            ]
        );
        assert_eq!(
            walk("(b c) a", "s:a", -1),
            ["(b c a)", "(b a c)", "(a b c)", "a (b c)"]
        );
        assert_eq!(walk("(a) b", "s:a", -1), ["a b"]);
        assert_eq!(walk("a (b c) d", "g:1", 1), ["a d (b c)"]);
    }

    /// Creates, reorders, saves, and reopens a pipeline through the page, without a native
    /// window.
    #[test]
    fn a_pipeline_is_edited_and_saved_offscreen() {
        use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
        use slint::platform::{Key, Platform, PointerEventButton, WindowAdapter, WindowEvent};
        use slint::{LogicalPosition, PhysicalSize, Rgb8Pixel};
        use std::rc::Rc;

        struct Offscreen(Rc<MinimalSoftwareWindow>);
        impl Platform for Offscreen {
            fn create_window_adapter(
                &self,
            ) -> std::result::Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
                Ok(self.0.clone())
            }
        }
        const WIDTH: usize = 1400;
        const HEIGHT: usize = 1300;
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Offscreen(window.clone()))).unwrap();
        let render = |name: &str| {
            for _ in 0..2 {
                std::thread::sleep(std::time::Duration::from_millis(140));
                slint::platform::update_timers_and_animations();
                window.request_redraw();
                window.draw_if_needed(|renderer| {
                    renderer.render(&mut vec![Rgb8Pixel::default(); WIDTH * HEIGHT], WIDTH);
                });
            }
            let mut pixels = vec![Rgb8Pixel::default(); WIDTH * HEIGHT];
            window.request_redraw();
            window.draw_if_needed(|renderer| {
                renderer.render(&mut pixels, WIDTH);
            });
            let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../.artefacts/RunBay/gui/pipelines");
            std::fs::create_dir_all(&folder).unwrap();
            let bytes: Vec<_> = pixels.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
            image::save_buffer(
                folder.join(format!("{name}.png")),
                &bytes,
                WIDTH as u32,
                HEIGHT as u32,
                image::ColorType::Rgb8,
            )
            .unwrap();
            pixels
        };

        let ui = crate::MainWindow::new().unwrap();
        window.set_size(PhysicalSize::new(WIDTH as u32, HEIGHT as u32));
        ui.invoke_set_theme(1);
        let folder = tempfile::tempdir().unwrap();
        let c = Controller::for_test(&ui, folder.path());
        c.bind_editor();
        ui.show().unwrap();
        let settings = Settings::default();
        for name in ["Alpha", "Beta"] {
            let mut app = c.store().create_app(name, &settings).unwrap();
            c.store().write_script(&mut app, "build", "exit 0").unwrap();
            c.store().save_app(&app).unwrap();
        }
        c.reload_apps();
        let g = ui.global::<EditorBridge>();
        let rows = || -> Vec<String> {
            g.get_stages()
                .iter()
                .map(|row| {
                    let indent = if row.nested { "  " } else { "" };
                    format!("{indent}{} [{}] {}", row.name, row.detail, row.warning)
                        .trim_end()
                        .to_owned()
                })
                .collect()
        };

        c.open_editor(Some("alpha".into()));
        g.invoke_add_action("pipeline".into());
        assert!(g.get_action_is_pipeline());
        g.set_action_name("Release".into());
        g.invoke_stage_add("action".into());
        assert_eq!(rows(), ["Build [Build]"]);
        g.invoke_stage_add("group".into());
        g.set_group_fail_fast(true);
        g.invoke_stage_add("script".into());
        assert_eq!(
            rows(),
            [
                "Build [Build]",
                "Parallel group [2 steps at the same time · stops at the first failure]",
                "  Build [Build]",
                "  Script [Inline script] The script is empty.",
            ]
        );
        // An empty script is refused before anything is written.
        g.invoke_save();
        assert!(g.get_error().contains("\"Script\""), "{}", g.get_error());
        g.set_step_name("Pack Files".into());
        g.set_step_script("Write-Output 'one'\nWrite-Output 'two'".into());
        g.set_step_timeout("0".into());
        g.invoke_stage_select("g:1".into());
        assert!(g.get_error().contains("whole number"), "{}", g.get_error());
        g.set_step_timeout("30".into());
        g.set_step_always(true);
        g.set_error("".into());
        g.invoke_step_env_added();
        g.invoke_step_env_edited(0, "MODE".into(), "fast".into());

        // The second step targets another app; its Run action has no script.
        let nested = g.get_stages().row_data(2).unwrap().key;
        g.invoke_stage_select(nested.clone());
        assert_eq!(g.get_step_app_labels().row_count(), 2);
        g.invoke_step_app_selected(1);
        g.invoke_step_action_selected(1);
        assert_eq!(rows()[2], "  Run [Beta › Run] Beta › Run has no script.");
        assert!(!g.get_stage_warning().is_empty());
        render("editor-stages-warning");
        g.invoke_step_action_selected(0);
        assert_eq!(rows()[2], "  Build [Beta › Build]");
        assert_eq!(
            rows()[3],
            "  Pack Files [Inline script · always runs · 30 s limit]"
        );

        // Drag the first step into the group by its icon. The selected row marks its position.
        let selected = ui.global::<crate::Theme>().get_secondary_container();
        let first = g.get_stages().row_data(0).unwrap().key;
        g.invoke_stage_select(first);
        let pixels = render("editor-stages");
        let is_selected = |x: usize, y: usize| {
            let p = pixels[y * WIDTH + x];
            (p.r, p.g, p.b) == (selected.red(), selected.green(), selected.blue())
        };
        let (left, top) = (0..HEIGHT)
            .find_map(|y| {
                let run = (600..WIDTH - 400).find(|&x| (x..x + 300).all(|x| is_selected(x, y)))?;
                Some((run as f32, y as f32))
            })
            .expect("the selected step is visible");
        let position = |row: f32| LogicalPosition::new(left + 8.0, top + row * 44.0);
        let button = PointerEventButton::Left;
        for event in [
            WindowEvent::PointerMoved {
                position: position(0.5),
            },
            WindowEvent::PointerPressed {
                position: position(0.5),
                button,
            },
            WindowEvent::PointerMoved {
                position: position(1.0),
            },
            WindowEvent::PointerMoved {
                position: position(1.5),
            },
        ] {
            window.dispatch_event(event);
        }
        render("editor-stages-drag");
        window.dispatch_event(WindowEvent::PointerReleased {
            position: position(1.5),
            button,
        });
        assert_eq!(g.get_stages().row_count(), 4);
        assert_eq!(
            rows()[0],
            "Parallel group [3 steps at the same time · stops at the first failure]"
        );
        assert_eq!(rows()[3], "  Build [Build]");
        // Alt+Down moves the focused step out of the group again.
        window.dispatch_event(WindowEvent::PointerMoved {
            position: position(3.5),
        });
        window.dispatch_event(WindowEvent::PointerPressed {
            position: position(3.5),
            button,
        });
        window.dispatch_event(WindowEvent::PointerReleased {
            position: position(3.5),
            button,
        });
        for (key, down) in [
            (Key::Alt, true),
            (Key::DownArrow, true),
            (Key::DownArrow, false),
            (Key::Alt, false),
        ] {
            let text: SharedString = key.into();
            window.dispatch_event(if down {
                WindowEvent::KeyPressed { text }
            } else {
                WindowEvent::KeyReleased { text }
            });
        }
        assert_eq!(
            rows()[0],
            "Parallel group [2 steps at the same time · stops at the first failure]"
        );
        assert_eq!(rows()[3], "Build [Build]");
        assert_eq!(g.get_error(), "");

        g.invoke_save();
        assert_eq!(g.get_error(), "");
        assert_eq!(ui.get_page(), "");
        let LoadedApp::Ok(app) = c.store().load_app("alpha") else {
            panic!("the app loads");
        };
        let action = app.action("pipeline").unwrap();
        let ids: Vec<_> = action
            .pipeline_steps()
            .map(|step| step.id.as_str())
            .collect();
        assert_eq!(ids, ["build", "pack-files", "build-2"]);
        let pack = action.step("pack-files").unwrap();
        assert_eq!((pack.timeout_seconds, pack.always), (Some(30), true));
        assert_eq!(pack.env["MODE"], "fast");
        assert_eq!(
            c.store().read_step_script(&app, "pipeline", "pack-files"),
            "Write-Output 'one'\r\nWrite-Output 'two'"
        );

        // The card offers it, until a referenced action disappears.
        let button = |id: &str| {
            let apps = ui.get_apps();
            let row = apps.iter().find(|row| row.id == "alpha").unwrap();
            row.actions.iter().find(|a| a.id == id).unwrap()
        };
        render("card-pipeline");
        assert!(button("pipeline").enabled);
        assert_eq!(button("pipeline").kind, "pipeline");
        c.store().delete_app("beta").unwrap();
        c.reload_apps();
        assert!(!button("pipeline").enabled);
        assert_eq!(
            button("pipeline").note,
            "Step \"build\": there is no app \"beta\"."
        );

        // Reopening shows the missing app and changes nothing.
        c.open_editor(Some("alpha".into()));
        assert!(!c.profile_draft_dirty());
        g.invoke_tree_select("a:pipeline".into());
        let first = g.get_stages().row_data(1).unwrap().key;
        g.invoke_stage_select(first);
        assert!(!c.profile_draft_dirty());
        assert_eq!(
            g.get_step_app_labels()
                .row_data(g.get_step_app_index() as usize)
                .unwrap(),
            "beta (missing)"
        );
        // Deleting an action names the pipelines that use it.
        g.invoke_tree_select("a:run".into());
        assert_eq!(g.get_removal_warning(), "");
        g.invoke_tree_select("a:build".into());
        assert!(g.get_removal_warning().contains("Release"));
        g.invoke_tree_remove();
        g.invoke_tree_select("a:pipeline".into());
        assert!(rows()[3].contains("has no action"), "{:?}", rows());
        g.invoke_tree_remove();
        g.invoke_save();
        assert_eq!(g.get_error(), "");
        assert!(
            !c.store()
                .app_dir("alpha")
                .join("actions/pipeline.steps")
                .exists()
        );
    }

    #[test]
    fn new_steps_get_ids_from_their_final_names() {
        let settings = Settings::default();
        let mut previous = AppDef::new("demo", "Demo", &settings);
        let mut action = ActionDef::new(ActionKind::Pipeline, &settings);
        action.position.index = Some(80);
        action.stages = vec![Stage::Step(step("kept"))];
        previous.actions.items.push(action);
        let mut app = previous.clone();
        let action = app.action_mut("pipeline").unwrap();
        action.stages[0].steps_mut()[0].name = Some("Renamed".into());
        let inline = |id: &str, name: &str| {
            Stage::Step(Step {
                id: id.into(),
                name: Some(name.into()),
                script: Some(pipeline::step_script("pipeline", id)),
                ..Step::default()
            })
        };
        action.stages.push(inline("script", "Kept"));
        action.stages.push(inline("script-2", "Pack Files"));
        let key = |id: &str| ("pipeline".to_owned(), id.to_owned());
        let mut scripts = StepScripts::from([(key("script"), "one".into())]);
        let error = finish(&mut app.clone(), &previous, &scripts).unwrap_err();
        assert!(error.to_string().contains("Pack Files"), "{error}");
        scripts.insert(key("script-2"), "two".into());
        let written = finish(&mut app, &previous, &scripts).unwrap();
        app.validate().unwrap();
        let ids: Vec<_> = app
            .action("pipeline")
            .unwrap()
            .pipeline_steps()
            .map(|step| step.id.as_str())
            .collect();
        assert_eq!(ids, ["kept", "kept-2", "pack-files"]);
        assert_eq!(written[1].1, "pack-files");
        assert_eq!(written[1].2, "two");
    }
}
