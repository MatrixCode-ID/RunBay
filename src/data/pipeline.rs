//! Pipelines: ordered stages of steps, their validation, and the per-step record of a run.

use std::collections::{BTreeMap, HashSet};

use chrono::{DateTime, FixedOffset};
use serde::{Deserialize, Serialize};

use super::history::RunStatus;
use super::ids;
use super::model::{ActionDef, ActionKind, AppDef};

/// Most steps in one pipeline.
pub const MAX_STEPS: usize = 64;
/// Most steps in one parallel group.
pub const MAX_GROUP_STEPS: usize = 16;

/// One entry of a pipeline's ordered stage list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Stage {
    /// Steps that run at the same time. Groups do not nest.
    Parallel(ParallelGroup),
    /// One step that runs alone.
    Step(Step),
}

/// Steps of a parallel group.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParallelGroup {
    /// The steps started together.
    pub parallel: Vec<Step>,
    /// Stops the other steps of the group as soon as one fails.
    #[serde(default)]
    pub fail_fast: bool,
}

/// One step: a reference to an action, or an inline script stored with the pipeline.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    /// Slug, unique within the pipeline.
    pub id: String,
    /// Display name; `None` uses the referenced action's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// App of the referenced action; `None` is the app that owns the pipeline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    /// Referenced action id. Exactly one of `action` and `script` is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// Inline script path relative to the owner app's folder
    /// (`actions/<pipeline-id>.steps/<step-id>.ps1`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
    /// A failure of this step does not fail the pipeline.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub continue_on_error: bool,
    /// Run the step even after an earlier failure.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub always: bool,
    /// Terminates the step after this many seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_seconds: Option<u32>,
    /// Overrides the working directory of the step's target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_directory: Option<String>,
    /// Overrides environment variables of the target and the pipeline.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}

impl Stage {
    /// The steps of the stage; a single step counts as one.
    pub fn steps(&self) -> &[Step] {
        match self {
            Stage::Parallel(group) => &group.parallel,
            Stage::Step(step) => std::slice::from_ref(step),
        }
    }

    /// The steps of the stage, mutably.
    pub fn steps_mut(&mut self) -> &mut [Step] {
        match self {
            Stage::Parallel(group) => &mut group.parallel,
            Stage::Step(step) => std::slice::from_mut(step),
        }
    }
}

impl Step {
    /// The app the step runs in when the pipeline belongs to `owner`.
    pub fn app_id<'a>(&'a self, owner: &'a str) -> &'a str {
        self.app.as_deref().unwrap_or(owner)
    }

    /// The name to show without resolving the reference.
    pub fn label(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id)
    }
}

/// The folder of a pipeline's inline scripts, relative to the app folder.
pub fn steps_folder(pipeline_id: &str) -> String {
    format!("actions/{pipeline_id}.steps")
}

/// The path of an inline step script, relative to the app folder.
pub fn step_script(pipeline_id: &str, step_id: &str) -> String {
    format!("{}/{step_id}.ps1", steps_folder(pipeline_id))
}

impl ActionDef {
    /// Every step of a pipeline in stage order; empty for other kinds.
    pub fn pipeline_steps(&self) -> impl Iterator<Item = &Step> {
        self.stages.iter().flat_map(|stage| stage.steps())
    }

    /// Whether this pipeline, compared with its `old` definition, lost an inline script. A
    /// running pipeline may still need that script.
    pub fn lost_inline_step(&self, old: &ActionDef) -> bool {
        old.pipeline_steps().any(|step| {
            step.script.is_some() && self.step(&step.id).is_none_or(|new| new.script.is_none())
        })
    }

    /// Finds a pipeline step by id.
    pub fn step(&self, id: &str) -> Option<&Step> {
        self.pipeline_steps().find(|step| step.id == id)
    }

    /// Finds a pipeline step by id, mutably.
    pub fn step_mut(&mut self, id: &str) -> Option<&mut Step> {
        self.stages
            .iter_mut()
            .flat_map(|stage| stage.steps_mut())
            .find(|step| step.id == id)
    }
}

/// Checks the rules that need only the owner app. Missing references are allowed, so a
/// saved pipeline stays editable after its target was removed; see [`resolve_step`].
pub(super) fn validate(app: &AppDef, action: &ActionDef) -> Result<(), String> {
    if action.kind != ActionKind::Pipeline {
        return if action.stages.is_empty() {
            Ok(())
        } else {
            Err(format!("only a pipeline has stages, not \"{}\"", action.id))
        };
    }
    let name = &action.name;
    if action.script.is_some() {
        return Err(format!(
            "pipeline \"{name}\" cannot have a script of its own"
        ));
    }
    let count = action.pipeline_steps().count();
    if count > MAX_STEPS {
        return Err(format!(
            "pipeline \"{name}\" has {count} steps; the limit is {MAX_STEPS}"
        ));
    }
    for stage in &action.stages {
        if let Stage::Parallel(group) = stage {
            match group.parallel.len() {
                0 => {
                    return Err(format!(
                        "pipeline \"{name}\" has a parallel group without steps"
                    ));
                }
                n if n > MAX_GROUP_STEPS => {
                    return Err(format!(
                        "a parallel group of pipeline \"{name}\" has {n} steps; the limit is {MAX_GROUP_STEPS}"
                    ));
                }
                _ => {}
            }
        }
    }
    let mut seen = HashSet::new();
    for step in action.pipeline_steps() {
        let fail = |what: &str| Err(format!("step \"{}\" of \"{name}\" {what}", step.id));
        if !ids::is_slug(&step.id) {
            return fail("has an invalid id");
        }
        if !seen.insert(step.id.as_str()) {
            return fail("uses the id of another step");
        }
        if step.name.as_ref().is_some_and(|n| n.trim().is_empty()) {
            return fail("has an empty name");
        }
        if step.timeout_seconds == Some(0) {
            return fail("needs a timeout of at least 1 second");
        }
        match (&step.action, &step.script) {
            (Some(_), Some(_)) => return fail("has both an action and a script"),
            (None, None) => return fail("needs an action or a script"),
            (Some(target), None) => {
                if step.app.as_ref().is_some_and(|id| !ids::is_slug(id)) {
                    return fail("references an invalid app id");
                }
                if step.app_id(&app.id) == app.id
                    && (*target == action.id
                        || app
                            .action(target)
                            .is_some_and(|a| a.kind == ActionKind::Pipeline))
                {
                    return fail("references a pipeline; pipelines do not nest");
                }
            }
            (None, Some(script)) => {
                if step.app.is_some() {
                    return fail("has a script and an app; scripts run in the owner app");
                }
                if step.name.is_none() {
                    return fail("needs a name");
                }
                if *script != step_script(&action.id, &step.id) {
                    return fail("has an invalid script path");
                }
            }
        }
    }
    Ok(())
}

/// Finds the action a step references, or explains why the step cannot run. `find` looks
/// up an app by id. Inline steps resolve to `None`.
pub fn resolve_step<'a>(
    owner: &'a AppDef,
    step: &Step,
    find: impl FnOnce(&str) -> Option<&'a AppDef>,
) -> Result<Option<(&'a AppDef, &'a ActionDef)>, String> {
    let Some(target) = step.action.as_deref() else {
        return Ok(None);
    };
    let app_id = step.app_id(&owner.id);
    let app = if app_id == owner.id {
        owner
    } else {
        find(app_id).ok_or_else(|| format!("there is no app \"{app_id}\""))?
    };
    let action = app
        .action(target)
        .ok_or_else(|| format!("{} has no action \"{target}\"", app.name))?;
    let label = format!("{} › {}", app.name, action.name);
    if action.single_use {
        return Err(format!("{label} is a single-use action"));
    }
    let missing = |kind: ActionKind| app.action_of(kind).is_none_or(|a| a.script.is_none());
    match action.kind {
        ActionKind::Pipeline => Err(format!("{label} is a pipeline; pipelines do not nest")),
        ActionKind::BuildRun if missing(ActionKind::Build) => {
            Err(format!("{label} needs a Build script"))
        }
        ActionKind::BuildRun if missing(ActionKind::Run) => {
            Err(format!("{label} needs a Run script"))
        }
        ActionKind::Build | ActionKind::Run | ActionKind::Custom if action.script.is_none() => {
            Err(format!("{label} has no script"))
        }
        _ => Ok(Some((app, action))),
    }
}

/// Why a saved pipeline cannot start: it has no steps, or a step has a broken reference.
/// `None` when it can start.
pub fn unavailable<'a>(
    owner: &'a AppDef,
    action: &ActionDef,
    find: impl Fn(&str) -> Option<&'a AppDef>,
) -> Option<String> {
    if action.stages.is_empty() {
        return Some("It has no steps.".into());
    }
    action.pipeline_steps().find_map(|step| {
        resolve_step(owner, step, &find)
            .err()
            .map(|error| format!("Step \"{}\": {error}.", step.label()))
    })
}

impl AppDef {
    /// Names of this app's pipelines that stop working when the actions in `removed` (ids)
    /// are removed. Pipelines that are removed too are left out.
    pub fn dependent_pipelines(&self, removed: &[&str]) -> Vec<&str> {
        let needs = |id: &str| {
            let is = |id: &str| removed.contains(&id);
            let build_run = || {
                [ActionKind::Build, ActionKind::Run]
                    .iter()
                    .any(|kind| self.action_of(*kind).is_some_and(|a| is(&a.id)))
            };
            is(id)
                || self
                    .action(id)
                    .is_some_and(|a| a.kind == ActionKind::BuildRun && build_run())
        };
        self.actions
            .items
            .iter()
            .filter(|a| !removed.contains(&a.id.as_str()))
            .filter(|a| {
                a.pipeline_steps().any(|step| {
                    step.app_id(&self.id) == self.id && step.action.as_deref().is_some_and(needs)
                })
            })
            .map(|a| a.name.as_str())
            .collect()
    }
}

/// State of one step in a pipeline run, also stored in the `.steps.json` file of its log.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepRecord {
    /// Step id.
    pub id: String,
    /// Display name at start.
    pub name: String,
    /// 1-based number of the parallel group, absent for a step that runs alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<u32>,
    /// App the step runs in.
    pub app_id: String,
    /// Referenced action, absent for an inline script.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_id: Option<String>,
    /// Readable target: `App › Action`, or `Inline script`.
    pub target: String,
    /// Status, absent until the step starts or is skipped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<RunStatus>,
    /// Exit code, absent when the step was skipped, timed out, or did not start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// Start time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<DateTime<FixedOffset>>,
    /// End time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<DateTime<FixedOffset>>,
    /// Line ranges of the step in the log, each `[first, end)`, counted from 0. Filled in
    /// when the run ends.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<[u64; 2]>,
}

impl StepRecord {
    /// Status name for clients; a step that has not started is `pending`.
    pub fn status_name(&self) -> &'static str {
        self.status.map_or("pending", RunStatus::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::Settings;

    fn reference(id: &str, action: &str) -> Step {
        Step {
            id: id.into(),
            action: Some(action.into()),
            ..Step::default()
        }
    }

    fn inline(id: &str) -> Step {
        Step {
            id: id.into(),
            name: Some(id.into()),
            script: Some(step_script("pipeline", id)),
            ..Step::default()
        }
    }

    fn app(stages: Vec<Stage>) -> AppDef {
        let settings = Settings::default();
        let mut app = AppDef::new("demo", "Demo", &settings);
        let mut action = ActionDef::new(ActionKind::Pipeline, &settings);
        action.stages = stages;
        action.position.index = Some(app.actions.next_index("/"));
        app.actions.items.push(action);
        app
    }

    #[test]
    fn stages_round_trip_and_other_actions_stay_unchanged() {
        let mut deploy = reference("deploy", "run");
        deploy.app = Some("other".into());
        deploy.always = true;
        deploy.continue_on_error = true;
        deploy.timeout_seconds = Some(30);
        deploy.working_directory = Some("C:\\src".into());
        deploy.env.insert("MODE".into(), "fast".into());
        let app = app(vec![
            Stage::Step(reference("build", "build")),
            Stage::Parallel(ParallelGroup {
                parallel: vec![inline("lint"), inline("test")],
                fail_fast: true,
            }),
            Stage::Step(deploy),
        ]);
        app.validate().unwrap();
        let json = serde_json::to_value(&app).unwrap();
        let actions = json["actions"].as_array().unwrap();
        assert!(actions[0].get("stages").is_none());
        let stages = &actions[3]["stages"];
        assert_eq!(actions[3]["kind"], "pipeline");
        assert_eq!(
            stages[0],
            serde_json::json!({"id":"build","action":"build"})
        );
        assert_eq!(stages[1]["failFast"], true);
        assert_eq!(
            stages[1]["parallel"][0]["script"],
            "actions/pipeline.steps/lint.ps1"
        );
        assert_eq!(stages[2]["timeoutSeconds"], 30);
        let restored: AppDef = serde_json::from_value(json).unwrap();
        assert_eq!(restored, app);
    }

    #[test]
    fn a_new_pipeline_has_its_defaults() {
        let action = ActionDef::new(ActionKind::Pipeline, &Settings::default());
        assert_eq!(action.icon_name(), "account_tree");
        assert_eq!(
            action.retention,
            Settings::default().default_retention.build_run
        );
        let group: Stage =
            serde_json::from_str(r#"{"parallel":[{"id":"a","action":"build"}]}"#).unwrap();
        assert!(matches!(group, Stage::Parallel(g) if !g.fail_fast));
    }

    #[test]
    fn validation_rules() {
        let single = |step: Step| app(vec![Stage::Step(step)]).validate();
        app(Vec::new()).validate().unwrap();
        single(reference("a", "missing")).unwrap();

        let error = |step: Step| single(step).unwrap_err();
        assert!(error(reference("Not a slug", "build")).contains("invalid id"));
        assert!(error(reference("a", "pipeline")).contains("do not nest"));
        assert!(
            error(Step {
                id: "a".into(),
                ..Step::default()
            })
            .contains("needs an action")
        );
        let mut both = inline("a");
        both.action = Some("build".into());
        assert!(error(both).contains("both"));
        let mut foreign = inline("a");
        foreign.app = Some("other".into());
        assert!(error(foreign).contains("owner app"));
        let mut unnamed = inline("a");
        unnamed.name = None;
        assert!(error(unnamed).contains("needs a name"));
        let mut escaping = inline("a");
        escaping.script = Some("../a.ps1".into());
        assert!(error(escaping).contains("script path"));
        let mut timeout = inline("a");
        timeout.timeout_seconds = Some(0);
        assert!(error(timeout).contains("timeout"));

        let duplicate = app(vec![
            Stage::Step(reference("a", "build")),
            Stage::Parallel(ParallelGroup {
                parallel: vec![reference("a", "run")],
                fail_fast: false,
            }),
        ]);
        assert!(duplicate.validate().unwrap_err().contains("another step"));

        let group = |count: usize, offset: usize| {
            Stage::Parallel(ParallelGroup {
                parallel: (0..count)
                    .map(|n| reference(&format!("s{}", n + offset), "build"))
                    .collect(),
                fail_fast: false,
            })
        };
        assert!(app(vec![group(0, 0)]).validate().is_err());
        app(vec![group(16, 0)]).validate().unwrap();
        assert!(
            app(vec![group(17, 0)])
                .validate()
                .unwrap_err()
                .contains("16")
        );
        let full: Vec<_> = (0..4).map(|n| group(16, n * 16)).collect();
        app(full.clone()).validate().unwrap();
        let mut over = full;
        over.push(Stage::Step(reference("last", "build")));
        assert!(app(over).validate().unwrap_err().contains("64"));

        let mut scripted = app(Vec::new());
        scripted.action_mut("pipeline").unwrap().script = Some("actions/pipeline.ps1".into());
        assert!(scripted.validate().is_err());
        let mut misplaced = app(Vec::new());
        misplaced.action_mut("build").unwrap().stages = vec![Stage::Step(reference("a", "run"))];
        assert!(misplaced.validate().is_err());
        let nested = r#"{"parallel":[{"parallel":[{"id":"a","action":"build"}]}]}"#;
        assert!(serde_json::from_str::<Stage>(nested).is_err());
    }

    #[test]
    fn references_resolve_or_explain_the_problem() {
        let settings = Settings::default();
        let mut owner = app(Vec::new());
        owner.action_mut("build").unwrap().script = Some("actions/build.ps1".into());
        let mut other = AppDef::new("other", "Other", &settings);
        other.action_mut("run").unwrap().script = Some("actions/run.ps1".into());
        let mut temporary = ActionDef::new(ActionKind::Custom, &settings);
        temporary.single_use = true;
        other.actions.items.push(temporary);
        other
            .actions
            .items
            .push(ActionDef::new(ActionKind::Pipeline, &settings));
        let resolve = |app: Option<&str>, action: &str| {
            let mut step = reference("s", action);
            step.app = app.map(str::to_owned);
            resolve_step(&owner, &step, |id| (id == "other").then_some(&other))
                .map(|found| found.map(|(app, action)| format!("{}/{}", app.id, action.id)))
        };
        assert_eq!(resolve(None, "build").unwrap().unwrap(), "demo/build");
        assert_eq!(resolve(Some("other"), "run").unwrap().unwrap(), "other/run");
        assert!(
            resolve_step(&owner, &inline("x"), |_| None)
                .unwrap()
                .is_none()
        );
        for (app, action, message) in [
            (Some("gone"), "run", "no app"),
            (None, "gone", "no action"),
            (None, "run", "no script"),
            (None, "build-run", "Run script"),
            (Some("other"), "build-run", "Build script"),
            (Some("other"), "custom", "single-use"),
            (Some("other"), "pipeline", "do not nest"),
        ] {
            let error = resolve(app, action).unwrap_err();
            assert!(error.contains(message), "{error}");
        }
    }
}
