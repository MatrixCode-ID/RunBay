//! Execution of the MCP tools inside the GUI process.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value, json};

use super::host::{Host, ToolHost, Undo};
use crate::ansi;
use crate::data::profiles::{
    AddKind, CopySelection, Deletion, ProfileEdit, Profiles, Runtime, StartupMode, Target,
};
use crate::data::{
    ActionDef, ActionKind, ActionPosition, AppDef, ChildProcesses, EntryKey, History, IconSize,
    LoadedApp, ParallelGroup, Retention, RunRecord, RunStatus, Shell, Source, Stage, Step,
    StepRecord, Store, ThemePref, WhenRunning, action_tree, ids, pipeline,
};
use crate::runner::{Run, RunInfo, RunRequest, StartOutcome};

/// Default number of output lines returned with a finished run.
const DEFAULT_TAIL: usize = 200;
/// Default wait for `run_action` with `wait` and for `wait_run`.
const DEFAULT_TIMEOUT: u64 = 600;

fn arg_str<'a>(args: &'a Value, name: &str) -> Result<&'a str> {
    args.get(name)
        .and_then(Value::as_str)
        .with_context(|| format!("missing string argument \"{name}\""))
}

fn opt_str<'a>(args: &'a Value, name: &str) -> Option<&'a str> {
    args.get(name).and_then(Value::as_str)
}

fn opt_u64(args: &Value, name: &str) -> Option<u64> {
    args.get(name).and_then(Value::as_u64)
}

fn opt_bool(args: &Value, name: &str) -> Option<bool> {
    args.get(name).and_then(Value::as_bool)
}

fn opt_env(args: &Value, name: &str) -> Result<Option<BTreeMap<String, String>>> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => Ok(Some(
            serde_json::from_value(v.clone())
                .with_context(|| format!("\"{name}\" must map names to strings"))?,
        )),
    }
}

fn parse<T: serde::de::DeserializeOwned>(args: &Value, name: &str) -> Result<Option<T>> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => Ok(Some(
            serde_json::from_value(v.clone())
                .with_context(|| format!("invalid value for \"{name}\""))?,
        )),
    }
}

fn load_app(host: &ToolHost<'_>, id: &str) -> Result<AppDef> {
    match host.store.load_app(id) {
        LoadedApp::Ok(app) => Ok(app),
        LoadedApp::Errored { error, .. } if host.store.app_dir(id).exists() => {
            bail!("app \"{id}\" cannot be loaded: {error}")
        }
        LoadedApp::Errored { .. } => bail!("there is no app \"{id}\""),
    }
}

fn app_name(host: &ToolHost<'_>, id: &str) -> String {
    match host.store.load_app(id) {
        LoadedApp::Ok(app) => app.name,
        _ => id.to_string(),
    }
}

/// Inline scripts by step id.
type StepScripts = Vec<(String, String)>;

/// Reads the `stages` argument. Inline scripts are returned as `(step id, script)`; their
/// steps already hold the path the script is written to.
fn parse_stages(
    owner: &str,
    pipeline_id: &str,
    stages: &Value,
) -> Result<(Vec<Stage>, StepScripts)> {
    let list = |value: &Value, what: &str| -> Result<Vec<Value>> {
        value
            .as_array()
            .filter(|items| !items.is_empty())
            .cloned()
            .with_context(|| format!("{what} must be a nonempty array"))
    };
    let stages = list(stages, "stages")?;
    let mut inputs = Vec::new();
    for (index, stage) in stages.iter().enumerate() {
        let number = index + 1;
        if stage.get("parallel").is_some() {
            known_fields(stage, &["parallel", "fail_fast"])
                .with_context(|| format!("stage {number}"))?;
            inputs.extend(list(
                &stage["parallel"],
                &format!("\"parallel\" of stage {number}"),
            )?);
        } else {
            inputs.push(stage.clone());
        }
    }
    let mut used: Vec<String> = inputs
        .iter()
        .filter_map(|step| opt_str(step, "id").map(str::to_owned))
        .collect();
    let mut scripts = Vec::new();
    let mut steps = Vec::new();
    for (index, input) in inputs.iter().enumerate() {
        let (step, script) =
            parse_step(owner, pipeline_id, input, &mut used).with_context(|| {
                let name = ["name", "id", "action_id"]
                    .iter()
                    .find_map(|key| opt_str(input, key));
                match name {
                    Some(name) => format!("step {} (\"{name}\")", index + 1),
                    None => format!("step {}", index + 1),
                }
            })?;
        scripts.extend(script.map(|script| (step.id.clone(), script)));
        steps.push(step);
    }
    let mut steps = steps.into_iter();
    let stages = stages
        .iter()
        .enumerate()
        .map(|(index, stage)| {
            Ok(match stage.get("parallel").and_then(Value::as_array) {
                Some(group) => Stage::Parallel(ParallelGroup {
                    parallel: steps.by_ref().take(group.len()).collect(),
                    fail_fast: parse(stage, "fail_fast")
                        .with_context(|| format!("stage {}", index + 1))?
                        .unwrap_or(false),
                }),
                None => Stage::Step(steps.next().context("a stage has no step")?),
            })
        })
        .collect::<Result<_>>()?;
    Ok((stages, scripts))
}

/// The stages of a saved pipeline in the form the `stages` argument accepts. With `store`,
/// inline steps carry their script, so the result can be sent back after a change.
fn stages_json(app: &AppDef, action: &ActionDef, store: Option<&Store>) -> Value {
    let step_json = |step: &Step| {
        let mut value = json!({ "id": step.id });
        let mut set = |name: &str, field: Value| {
            if !field.is_null() {
                value[name] = field;
            }
        };
        set("name", json!(step.name));
        set("app_id", json!(step.app));
        set("action_id", json!(step.action));
        if step.script.is_some()
            && let Some(store) = store
        {
            let script = store.read_step_script(app, &action.id, &step.id);
            set("script", json!(script));
        }
        set(
            "continue_on_error",
            json!(step.continue_on_error.then_some(true)),
        );
        set("always", json!(step.always.then_some(true)));
        set("timeout_seconds", json!(step.timeout_seconds));
        set("working_directory", json!(step.working_directory));
        set("env", json!((!step.env.is_empty()).then_some(&step.env)));
        value
    };
    action
        .stages
        .iter()
        .map(|stage| match stage {
            Stage::Step(step) => step_json(step),
            Stage::Parallel(group) => json!({
                "parallel": group.parallel.iter().map(step_json).collect::<Vec<_>>(),
                "fail_fast": group.fail_fast,
            }),
        })
        .collect()
}

/// An action for clients: its saved definition, with pipeline stages as in [`stages_json`].
fn action_json(app: &AppDef, action: &ActionDef, store: &Store) -> Result<Value> {
    let mut value = serde_json::to_value(action)?;
    if action.kind == ActionKind::Pipeline {
        value["stages"] = stages_json(app, action, Some(store));
    }
    Ok(value)
}

fn known_fields(value: &Value, fields: &[&str]) -> Result<()> {
    let object = value.as_object().context("must be an object")?;
    if let Some(key) = object.keys().find(|key| !fields.contains(&key.as_str())) {
        bail!("unknown field \"{key}\"; use {}", fields.join(", "));
    }
    Ok(())
}

fn parse_step(
    owner: &str,
    pipeline_id: &str,
    input: &Value,
    used: &mut Vec<String>,
) -> Result<(Step, Option<String>)> {
    known_fields(
        input,
        &[
            "id",
            "name",
            "app_id",
            "action_id",
            "script",
            "continue_on_error",
            "always",
            "timeout_seconds",
            "working_directory",
            "env",
        ],
    )?;
    let text = |name: &str| -> Result<Option<String>> {
        Ok(parse::<String>(input, name)?
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty()))
    };
    let name = text("name")?;
    let action = text("action_id")?;
    let app = text("app_id")?;
    let script = parse::<String>(input, "script")?;
    match (&action, &script) {
        (Some(_), Some(_)) => bail!("give either action_id or script, not both"),
        (None, None) => bail!("needs an action_id or a script"),
        (None, Some(script)) => {
            if script.trim().is_empty() {
                bail!("the script is empty");
            }
            if name.is_none() {
                bail!("an inline script needs a name");
            }
            if app.as_deref().is_some_and(|app| app != owner) {
                bail!("an inline script runs in the owner app; remove app_id");
            }
        }
        (Some(_), None) => {}
    }
    let id = match text("id")? {
        Some(id) => id,
        None => {
            let base = name.as_deref().or(action.as_deref()).unwrap_or_default();
            let id = ids::unique_slug(base, |id| used.iter().any(|other| other == id));
            used.push(id.clone());
            id
        }
    };
    Ok((
        Step {
            script: script
                .is_some()
                .then(|| pipeline::step_script(pipeline_id, &id)),
            id,
            name,
            app: app.filter(|app| app != owner),
            action,
            continue_on_error: parse(input, "continue_on_error")?.unwrap_or(false),
            always: parse(input, "always")?.unwrap_or(false),
            timeout_seconds: parse(input, "timeout_seconds")?,
            working_directory: text("working_directory")?,
            env: opt_env(input, "env")?.unwrap_or_default(),
        },
        script,
    ))
}

/// Every stage of a pipeline call with its targets, options, and inline scripts, for the
/// confirmation dialog.
fn describe_stages(host: &ToolHost<'_>, args: &Value) -> String {
    let owner = opt_str(args, "app_id").unwrap_or_default();
    let (stages, scripts) = match parse_stages(owner, "pipeline", &args["stages"]) {
        Ok(parsed) => parsed,
        Err(error) => return format!("The stages are not valid: {error:#}"),
    };
    let variables = |env: &BTreeMap<String, String>| {
        env.iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut lines = Vec::new();
    if let Ok(Some(env)) = opt_env(args, "env")
        && !env.is_empty()
    {
        lines.push(format!("Environment: {}", variables(&env)));
    }
    let describe_step = |lines: &mut Vec<String>, step: &Step, bullet: &str, indent: &str| {
        let app_id = step.app_id(owner);
        let (name, target) = match &step.action {
            Some(id) => {
                let app = host.store.load_app(app_id);
                let (app, action) = match &app {
                    LoadedApp::Ok(app) => (
                        app.name.as_str(),
                        app.action(id).map_or(id.as_str(), |a| a.name.as_str()),
                    ),
                    LoadedApp::Errored { .. } => (app_id, id.as_str()),
                };
                (
                    step.name.clone().unwrap_or_else(|| action.to_owned()),
                    format!("{app} › {action}"),
                )
            }
            None => (step.label().to_owned(), "inline script".to_owned()),
        };
        let mut details = vec![target];
        if step.continue_on_error {
            details.push("continue on error".into());
        }
        if step.always {
            details.push("always run".into());
        }
        if let Some(seconds) = step.timeout_seconds {
            details.push(format!("timeout {seconds} s"));
        }
        if let Some(dir) = &step.working_directory {
            details.push(format!("in {dir}"));
        }
        if !step.env.is_empty() {
            details.push(variables(&step.env));
        }
        lines.push(format!("{bullet} {name} ({})", details.join("; ")));
        if let Some((_, script)) = scripts.iter().find(|(id, _)| *id == step.id) {
            lines.extend(script.lines().map(|line| format!("{indent}{line}")));
        }
    };
    for (index, stage) in stages.iter().enumerate() {
        let number = format!("{}.", index + 1);
        match stage {
            Stage::Step(step) => describe_step(&mut lines, step, &number, "      "),
            Stage::Parallel(group) => {
                let mode = if group.fail_fast { ", fail fast" } else { "" };
                lines.push(format!("{number} In parallel{mode}:"));
                for step in &group.parallel {
                    describe_step(&mut lines, step, "   •", "         ");
                }
            }
        }
    }
    lines.join("\n")
}

/// Names of the app's pipelines that use what a `delete_action` call removes.
fn removed_from_pipelines(host: &ToolHost<'_>, args: &Value) -> Vec<String> {
    let key = match (opt_str(args, "action_id"), opt_str(args, "folder_path")) {
        (Some(id), _) => EntryKey::Action(id.into()),
        (None, Some(path)) if path != "/" => EntryKey::Folder(path.into()),
        _ => return Vec::new(),
    };
    let LoadedApp::Ok(app) = host
        .store
        .load_app(opt_str(args, "app_id").unwrap_or_default())
    else {
        return Vec::new();
    };
    let removed = app.actions.clone().remove(&key);
    let removed: Vec<&str> = removed.iter().map(|a| a.id.as_str()).collect();
    app.dependent_pipelines(&removed)
        .into_iter()
        .map(str::to_owned)
        .collect()
}

/// The operation of a tool call in plain words, for the confirmation dialog.
pub(super) fn describe(host: &ToolHost<'_>, tool: &str, args: &Value) -> String {
    let app = || {
        opt_str(args, "app_id")
            .map(|id| app_name(host, id))
            .unwrap_or_default()
    };
    let action = || {
        if let Some(path) = opt_str(args, "folder_path")
            .or_else(|| opt_str(args, "separator_path"))
            .or_else(|| {
                opt_str(args, "type")
                    .filter(|kind| *kind != "action")
                    .and_then(|_| opt_str(args, "path"))
            })
        {
            return path.to_owned();
        }
        let app_id = opt_str(args, "app_id").unwrap_or_default();
        let action_id = opt_str(args, "action_id").unwrap_or_default();
        match host.store.load_app(app_id) {
            LoadedApp::Ok(a) => a
                .action(action_id)
                .map(|x| x.name.clone())
                .unwrap_or_else(|| opt_str(args, "name").unwrap_or(action_id).to_string()),
            _ => action_id.to_string(),
        }
    };
    let run = || {
        opt_str(args, "run_id")
            .and_then(|id| host.manager.find(id))
            .map(|r| {
                let i = r.info();
                format!("{} › {}", i.app_name, i.action_name)
            })
            .unwrap_or_else(|| opt_str(args, "run_id").unwrap_or_default().to_string())
    };
    let fields = || {
        args.as_object()
            .map(|o| {
                o.keys()
                    .filter(|k| !matches!(k.as_str(), "app_id" | "action_id"))
                    .map(|k| k.replace('_', " "))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default()
    };
    match tool {
        "run_action" => format!("Run \"{}\" of {}", action(), app()),
        "run_once" => format!(
            "Run a single-use action \"{}\" in {}\n\n{}",
            opt_str(args, "name").unwrap_or_default(),
            app(),
            opt_str(args, "script").unwrap_or_default()
        ),
        "run_pipeline" => format!(
            "Run the pipeline \"{}\" in {}\n\n{}",
            opt_str(args, "name").unwrap_or_default(),
            app(),
            describe_stages(host, args)
        ),
        "wait_run" => format!("Wait for {}", run()),
        "stop_run" => format!("Stop {}", run()),
        "create_app" => format!(
            "Add the app \"{}\"",
            opt_str(args, "name").unwrap_or_default()
        ),
        "update_app" => format!("Change {} ({})", app(), fields()),
        "delete_app" => format!("Remove {} and its whole history", app()),
        "set_app_icon" => format!("Change the icon of {}", app()),
        "set_action_icon" => format!("Change the icon of {} › {}", app(), action()),
        "set_action" if args.get("stages").is_some() => format!(
            "Change the pipeline {} › {} ({})\n\n{}",
            app(),
            action(),
            fields(),
            describe_stages(host, args)
        ),
        "set_action" => format!("Change {} › {} ({})", app(), action(), fields()),
        "delete_action" => {
            let mut text = format!("Remove {} › {}", app(), action());
            let pipelines = removed_from_pipelines(host, args);
            if !pipelines.is_empty() {
                text.push_str(&format!(
                    "\n\nThese pipelines use it and stop working: {}",
                    pipelines.join(", ")
                ));
            }
            text
        }
        "update_settings" => format!("Change settings ({})", fields()),
        other => other.to_string(),
    }
}

/// Executes a tool; `progress` receives new output lines while a run is waited on.
pub(super) fn execute(
    host: &ToolHost<'_>,
    agent: &str,
    tool: &str,
    args: &Value,
    progress: &mut dyn FnMut(u64, Vec<String>),
    gate: std::sync::MutexGuard<'_, ()>,
) -> Result<Value> {
    let mutation = matches!(
        tool,
        "create_app"
            | "update_app"
            | "set_app_icon"
            | "set_action_icon"
            | "set_action"
            | "delete_action"
    )
    .then(|| host.store.app_mutation());
    match tool {
        "help" => crate::mcp::help::get(opt_str(args, "topic")),
        "list_apps" => list_apps(host),
        "get_app" => get_app(host, arg_str(args, "app_id")?),
        "list_runs" => list_runs(host, args),
        "get_run" => {
            let id = arg_str(args, "run_id")?;
            let (record, app_id) = find_run(host, id)?;
            Ok(run_details(host, &app_id, &record))
        }
        "read_output" => Ok(qualified(read_output(host, args)?, host)),
        "get_settings" => {
            let mut value = serde_json::to_value(&*host.settings.read().unwrap())?;
            value["profile_id"] = json!(host.target.id);
            Ok(value)
        }
        "run_action" | "run_once" | "run_pipeline" => {
            let run = match tool {
                "run_action" => {
                    start_action(host, agent, args, arg_str(args, "action_id")?, false)?
                }
                "run_once" => run_once(host, agent, args)?,
                _ => run_pipeline(host, agent, args)?,
            };
            drop(mutation);
            drop(gate);
            Ok(qualified(run_response(&run, args, progress), host))
        }
        "wait_run" => {
            let id = arg_str(args, "run_id")?;
            let Some(run) = host.manager.find(id) else {
                let (record, app) = find_run(host, id)?;
                let mut value = run_details(host, &app, &record);
                value["finished"] = json!(record.status != RunStatus::Running);
                let tail = opt_u64(args, "tail").map_or(DEFAULT_TAIL, |t| t as usize);
                if tail > 0 {
                    value["tail"] =
                        read_output(host, &json!({"run_id": id, "tail": tail}))?["lines"].clone();
                }
                return Ok(value);
            };
            drop(mutation);
            drop(gate);
            let timeout = opt_u64(args, "timeout_seconds").unwrap_or(DEFAULT_TIMEOUT);
            let tail = opt_u64(args, "tail").map_or(DEFAULT_TAIL, |t| t as usize);
            Ok(qualified(wait(&run, timeout, tail, progress), host))
        }
        "stop_run" => {
            let id = arg_str(args, "run_id")?;
            let run = host
                .manager
                .find(id)
                .with_context(|| format!("run \"{id}\" is not running"))?;
            if !host.manager.stop(id) {
                bail!("run \"{id}\" is not running");
            }
            drop(mutation);
            drop(gate);
            run.wait(Duration::from_secs(10));
            Ok(qualified(run_json(&run, 0, run.is_done()), host))
        }
        "create_app" => create_app(host, agent, args),
        "update_app" => update_app(host, agent, args),
        "delete_app" => delete_app(host, agent, args),
        "set_app_icon" => set_app_icon(host, agent, args),
        "set_action_icon" => set_action_icon(host, agent, args),
        "set_action" => set_action(host, agent, args),
        "delete_action" => delete_action(host, agent, args),
        "update_settings" => update_settings(host, agent, args),
        other => bail!("unknown tool \"{other}\""),
    }
}

fn last_status(host: &ToolHost<'_>, app_id: &str) -> Option<String> {
    if !host.manager.active_for_app(app_id).is_empty() {
        return Some("running".into());
    }
    let memory = host.manager.last_for_app(app_id).map(|r| r.info());
    let disk = host
        .store
        .history(app_id)
        .read()
        .ok()
        .and_then(|r| r.last().cloned());
    match (memory, disk) {
        (Some(m), Some(d)) if d.start > m.start => Some(d.status.as_str().into()),
        (Some(m), _) => Some(m.status.as_str().into()),
        (None, Some(d)) => Some(d.status.as_str().into()),
        (None, None) => None,
    }
}

fn list_apps(host: &ToolHost<'_>) -> Result<Value> {
    let apps: Vec<Value> = host
        .store
        .load_apps()
        .into_iter()
        .map(|loaded| match loaded {
            LoadedApp::Ok(app) => json!({
                "id": app.id,
                "name": app.name,
                "description": app.description,
                "group": app.group,
                "order": app.order,
                "last_status": last_status(host, &app.id),
                "actions": app.actions.items.iter().map(|a| {
                    let mut value = json!({
                        "id": a.id,
                        "name": a.name,
                        "description": a.description,
                        "kind": a.kind,
                        "icon": a.icon,
                        "has_script": a.script.is_some(),
                        "path": a.position.path,
                        "visible": a.position.visible,
                        "singleUse": a.single_use,
                    });
                    if a.kind == ActionKind::Pipeline {
                        value["stages"] = stages_json(&app, a, None);
                    }
                    value
                }).collect::<Vec<_>>(),
            }),
            LoadedApp::Errored { id, error } => json!({ "id": id, "error": error }),
        })
        .collect();
    Ok(json!({ "apps": apps }))
}

fn get_app(host: &ToolHost<'_>, id: &str) -> Result<Value> {
    let app = load_app(host, id)?;
    let mut value = serde_json::to_value(&app)?;
    for entry in value["actions"].as_array_mut().into_iter().flatten() {
        if let Some(action) = entry["id"].as_str().and_then(|id| app.action(id))
            && action.kind == ActionKind::Pipeline
        {
            entry["stages"] = stages_json(&app, action, Some(&host.store));
        }
    }
    let scripts: Map<String, Value> = app
        .actions
        .items
        .iter()
        .filter(|a| a.script.is_some())
        .map(|a| {
            let text = host.store.read_script(&app, &a.id);
            (
                a.id.clone(),
                Value::String(text.trim_start_matches('\u{feff}').to_string()),
            )
        })
        .collect();
    value["scripts"] = Value::Object(scripts);
    value["profile_id"] = json!(host.target.id);
    value["dataFolder"] = Value::String(host.store.app_dir(id).to_string_lossy().into_owned());
    Ok(value)
}

fn info_record(info: &RunInfo) -> RunRecord {
    RunRecord {
        archived: false,
        pipeline: info.kind == ActionKind::Pipeline,
        run_id: info.run_id.clone(),
        action_id: info.action_id.clone(),
        action_name: Some(info.action_name.clone()),
        single_use: info.single_use,
        start: info.start,
        end: info.end,
        exit_code: info.exit_code,
        status: info.status,
        source: info.source,
        agent: info.agent.clone(),
        log: String::new(),
    }
}

/// Finds a run in memory or in any app's history. Returns the record and its app id.
fn find_run(host: &ToolHost<'_>, run_id: &str) -> Result<(RunRecord, String)> {
    if let Some(run) = host.manager.find(run_id) {
        let info = run.info();
        let mut record = info_record(&info);
        if let Some(path) = &info.log_path {
            record.log = path.to_string_lossy().into_owned();
        }
        return Ok((record, info.app_id));
    }
    for loaded in host.store.load_apps() {
        let id = loaded.id().to_string();
        if let Ok(records) = host.store.history(&id).read()
            && let Some(r) = records.into_iter().find(|r| r.run_id == run_id)
        {
            return Ok((r, id));
        }
    }
    bail!("there is no run \"{run_id}\"")
}

/// The log of a run, absent when its action keeps no history.
fn log_path(host: &ToolHost<'_>, app_id: &str, r: &RunRecord) -> Option<PathBuf> {
    // Joining an absolute path, as records from memory have, returns that path.
    (!r.log.is_empty()).then(|| host.store.history(app_id).log_path(r))
}

/// The steps of a pipeline run, from memory while it is there and else from its log folder.
fn run_steps(host: &ToolHost<'_>, app_id: &str, r: &RunRecord) -> Vec<StepRecord> {
    if !r.pipeline {
        return Vec::new();
    }
    match host.manager.find(&r.run_id) {
        Some(run) => run.info().steps.to_vec(),
        None => log_path(host, app_id, r)
            .map(|log| History::read_steps(&log))
            .unwrap_or_default(),
    }
}

fn steps_json(steps: &[StepRecord]) -> Value {
    steps
        .iter()
        .map(|step| {
            json!({
                "id": step.id,
                "name": step.name,
                "group": step.group,
                "app_id": step.app_id,
                "action_id": step.action_id,
                "status": step.status_name(),
                "exit_code": step.exit_code,
                "start": step.start,
                "end": step.end,
            })
        })
        .collect()
}

/// A run summary with the steps of a pipeline.
fn run_details(host: &ToolHost<'_>, app_id: &str, r: &RunRecord) -> Value {
    let mut value = record_json(host, app_id, r);
    if r.pipeline {
        value["steps"] = steps_json(&run_steps(host, app_id, r));
    }
    value
}

fn record_json(host: &ToolHost<'_>, app_id: &str, r: &RunRecord) -> Value {
    let log = log_path(host, app_id, r);
    json!({
        "run_id": r.run_id,
        "app_id": app_id,
        "profile_id": host.target.id,
        "action_id": r.action_id,
        "actionName": r.action_name,
        "singleUse": r.single_use,
        "pipeline": r.pipeline,
        "status": r.status,
        "exit_code": r.exit_code,
        "start": r.start,
        "end": r.end,
        "source": r.source,
        "agent": r.agent,
        "log_path": log,
    })
}

/// Every run known on disk or in memory (memory wins: it has the live status and includes
/// runs without history), with its app id. `app_filter` limits it to one app.
pub(crate) fn all_runs(host: &Runtime, app_filter: Option<&str>) -> Vec<(RunRecord, String)> {
    let mut runs: Vec<(RunRecord, String)> = Vec::new();
    for loaded in host.store.load_apps() {
        let id = loaded.id().to_string();
        if app_filter.is_some_and(|f| f != id) {
            continue;
        }
        for r in host.store.history(&id).read().unwrap_or_default() {
            runs.push((r, id.clone()));
        }
    }
    // Runs in memory have the live status and include runs without history (retention off).
    let mut memory: Vec<Run> = host.manager.active();
    for loaded in host.store.load_apps() {
        if let Some(r) = host.manager.last_for_app(loaded.id()) {
            memory.push(r);
        }
    }
    for run in memory {
        let info = run.info();
        if app_filter.is_some_and(|f| f != info.app_id) {
            continue;
        }
        let mut record = info_record(&info);
        if let Some(p) = &info.log_path {
            record.log = p.to_string_lossy().into_owned();
        }
        match runs.iter_mut().find(|(r, _)| r.run_id == info.run_id) {
            Some(existing) => existing.0 = record,
            None if !record.single_use || record.status == RunStatus::Running => {
                runs.push((record, info.app_id.clone()))
            }
            None => {}
        }
    }
    runs
}

fn list_runs(host: &ToolHost<'_>, args: &Value) -> Result<Value> {
    let app_filter = opt_str(args, "app_id");
    let action_filter = opt_str(args, "action_id");
    let status_filter = opt_str(args, "status")
        .map(|s| RunStatus::parse(s).with_context(|| format!("unknown status \"{s}\"")));
    let status_filter = status_filter.transpose()?;
    let source_filter: Option<Source> = parse(args, "source")?;
    let limit = opt_u64(args, "limit").unwrap_or(50) as usize;

    let mut runs = all_runs(host, app_filter);
    runs.retain(|(r, _)| {
        action_filter.is_none_or(|f| f == r.action_id)
            && status_filter.is_none_or(|f| f == r.status)
            && source_filter.is_none_or(|f| f == r.source)
    });
    runs.sort_by(|a, b| b.0.start.cmp(&a.0.start).then(b.0.run_id.cmp(&a.0.run_id)));
    runs.truncate(limit);
    Ok(json!({
        "runs": runs.iter().map(|(r, app)| record_json(host, app, r)).collect::<Vec<_>>()
    }))
}

fn read_output(host: &ToolHost<'_>, args: &Value) -> Result<Value> {
    let id = arg_str(args, "run_id")?;
    let tail = opt_u64(args, "tail").map(|t| t as usize);
    let offset = opt_u64(args, "offset");
    let limit = opt_u64(args, "limit").map(|l| l as usize);
    if let Some(step) = parse::<String>(args, "step")? {
        return read_step_output(host, id, &step, tail, offset, limit);
    }

    if let Some(run) = host.manager.find(id) {
        let total = run.total_lines();
        let (first, _) = run.lines();
        let in_memory = offset.is_none_or(|o| o >= first);
        if in_memory {
            let (start, lines) = match (tail, offset) {
                (_, Some(o)) => (o, run.range(o, limit.unwrap_or(DEFAULT_TAIL))),
                (Some(t), None) => (total.saturating_sub(t as u64), run.tail(t)),
                (None, None) => (
                    total.saturating_sub(DEFAULT_TAIL as u64),
                    run.tail(DEFAULT_TAIL),
                ),
            };
            return Ok(json!({
                "run_id": id,
                "status": run.info().status,
                "offset": start,
                "total": total,
                "lines": lines.iter().map(|l| ansi::strip(&l.text)).collect::<Vec<_>>(),
            }));
        }
    }
    let (record, app_id) = find_run(host, id)?;
    let text = read_log(host, &app_id, &record)?;
    let all: Vec<&str> = text.lines().collect();
    let total = all.len() as u64;
    let (start, slice) = match (tail, offset) {
        (_, Some(o)) => {
            let o = (o as usize).min(all.len());
            let end = (o + limit.unwrap_or(DEFAULT_TAIL)).min(all.len());
            (o, &all[o..end])
        }
        (t, None) => {
            let t = t.unwrap_or(DEFAULT_TAIL).min(all.len());
            (all.len() - t, &all[all.len() - t..])
        }
    };
    Ok(json!({
        "run_id": id,
        "status": record.status,
        "offset": start,
        "total": total,
        "lines": slice,
    }))
}

fn read_log(host: &ToolHost<'_>, app_id: &str, record: &RunRecord) -> Result<String> {
    let path = log_path(host, app_id, record)
        .filter(|path| path.exists())
        .with_context(|| {
            format!(
                "the output of run \"{}\" is no longer available (history retention)",
                record.run_id
            )
        })?;
    std::fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))
}

/// The output of one pipeline step. Offsets count only the lines of that step.
fn read_step_output(
    host: &ToolHost<'_>,
    id: &str,
    step_id: &str,
    tail: Option<usize>,
    offset: Option<u64>,
    limit: Option<usize>,
) -> Result<Value> {
    let (record, app_id) = find_run(host, id)?;
    if !record.pipeline {
        bail!("run \"{id}\" is not a pipeline; omit step");
    }
    let steps = run_steps(host, &app_id, &record);
    let index = steps
        .iter()
        .position(|step| step.id == step_id)
        .with_context(|| {
            if steps.is_empty() {
                return "the steps of this run were not stored; omit step".to_owned();
            }
            let ids: Vec<_> = steps.iter().map(|step| step.id.as_str()).collect();
            format!(
                "run \"{id}\" has no step \"{step_id}\"; its steps are {}",
                ids.join(", ")
            )
        })?;
    let memory = host.manager.find(id).map(|run| {
        let (first, lines) = run.step_lines(index as u8 + 1);
        let lines: Vec<_> = lines.iter().map(|line| ansi::strip(&line.text)).collect();
        (first, lines)
    });
    // Lines that left memory are read from the log, whose step ranges are stored when the
    // run ends. Until then the oldest line in memory is the first one available.
    let stored = || -> Result<(u64, Vec<String>)> {
        let ranges = log_path(host, &app_id, &record)
            .map(|log| History::read_steps(&log))
            .and_then(|steps| steps.into_iter().nth(index))
            .context("the output of this step is no longer available (history retention)")?
            .lines;
        let text = read_log(host, &app_id, &record)?;
        let all: Vec<&str> = text.lines().collect();
        let lines = ranges
            .iter()
            .flat_map(|&[from, to]| {
                let to = (to as usize).min(all.len());
                &all[(from as usize).min(to)..to]
            })
            .map(|line| (*line).to_owned())
            .collect();
        Ok((0, lines))
    };
    let (first, lines) = match memory {
        Some((first, lines)) if first == 0 || offset.is_none_or(|offset| offset >= first) => {
            (first, lines)
        }
        Some(memory) => stored().unwrap_or(memory),
        None => stored()?,
    };
    let total = first + lines.len() as u64;
    let (start, count) = match offset {
        Some(offset) => (offset.clamp(first, total), limit.unwrap_or(DEFAULT_TAIL)),
        None => {
            let tail = tail.unwrap_or(DEFAULT_TAIL).min(lines.len());
            (total - tail as u64, tail)
        }
    };
    let lines: Vec<_> = lines
        .into_iter()
        .skip((start - first) as usize)
        .take(count)
        .collect();
    Ok(json!({
        "run_id": id,
        "status": record.status,
        "step": step_id,
        "step_status": steps[index].status_name(),
        "offset": start,
        "total": total,
        "lines": lines,
    }))
}

fn run_json(run: &Run, tail: usize, finished: bool) -> Value {
    let info = run.info();
    let mut value = json!({
        "run_id": info.run_id,
        "app_id": info.app_id,
        "action_id": info.action_id,
        "status": info.status,
        "exit_code": info.exit_code,
        "duration_seconds": info.duration().num_milliseconds() as f64 / 1000.0,
        "finished": finished,
        "log_path": info.log_path,
        "pipeline": info.kind == ActionKind::Pipeline,
    });
    if info.kind == ActionKind::Pipeline {
        value["steps"] = steps_json(&info.steps);
    }
    if tail > 0 {
        value["tail"] = Value::from(
            run.tail(tail)
                .iter()
                .map(|l| ansi::strip(&l.text))
                .collect::<Vec<_>>(),
        );
    }
    if !finished {
        value["message"] =
            Value::from("The run is still running; use wait_run or read_output to follow it.");
    }
    value
}

/// Waits for a run, sending new lines to `progress` every 250 ms.
fn wait(
    run: &Run,
    timeout_seconds: u64,
    tail: usize,
    progress: &mut dyn FnMut(u64, Vec<String>),
) -> Value {
    let deadline = Instant::now() + Duration::from_secs(timeout_seconds);
    let mut sent = run.total_lines();
    loop {
        let finished = run.wait(Duration::from_millis(250));
        let total = run.total_lines();
        if total > sent {
            let lines = run
                .range(sent, (total - sent) as usize)
                .iter()
                .map(|l| ansi::strip(&l.text))
                .collect();
            progress(total, lines);
            sent = total;
        }
        if finished || Instant::now() >= deadline {
            return run_json(run, tail, finished);
        }
    }
}

fn start_action(
    host: &ToolHost<'_>,
    agent: &str,
    args: &Value,
    action_id: &str,
    single_use: bool,
) -> Result<Run> {
    let decision = match opt_str(args, "if_running") {
        None => None,
        Some("restart") => Some(WhenRunning::Restart),
        Some("parallel") => Some(WhenRunning::Parallel),
        Some(other) => bail!("if_running must be \"restart\" or \"parallel\", not \"{other}\""),
    };
    let request = RunRequest {
        app_id: arg_str(args, "app_id")?.to_string(),
        action_id: action_id.to_string(),
        source: Source::Mcp,
        agent: Some(agent.to_string()),
        decision,
        override_rule: false,
        single_use,
    };
    let active_list = |active: &[RunInfo]| {
        active
            .iter()
            .map(|i| format!("{} ({} › {})", i.run_id, i.app_name, i.action_name))
            .collect::<Vec<_>>()
            .join(", ")
    };
    match host.manager.start(request)? {
        StartOutcome::Started(run) => Ok(run),
        StartOutcome::NeedsDecision { active } => bail!(
            "app is running: {}. Pass if_running \"restart\" or \"parallel\".",
            active_list(&active)
        ),
        StartOutcome::Rejected { active } => bail!(
            "app is running and this action rejects starting while it runs: {}",
            active_list(&active)
        ),
    }
}

fn run_response(run: &Run, args: &Value, progress: &mut dyn FnMut(u64, Vec<String>)) -> Value {
    if opt_bool(args, "wait").unwrap_or(false) {
        let timeout = opt_u64(args, "timeout_seconds").unwrap_or(DEFAULT_TIMEOUT);
        let tail = opt_u64(args, "tail").map_or(DEFAULT_TAIL, |t| t as usize);
        wait(run, timeout, tail, progress)
    } else {
        json!({ "run_id": run.id(), "status": "running" })
    }
}

fn run_once(host: &ToolHost<'_>, agent: &str, args: &Value) -> Result<Run> {
    let script = arg_str(args, "script")?;
    if arg_str(args, "name")?.trim().is_empty() || script.trim().is_empty() {
        bail!("run_once requires a name and a nonempty PowerShell script");
    }
    let run = run_single_use(host, agent, args, ActionKind::Custom, |app, action_id| {
        app.action_mut(action_id)
            .context("the action exists")?
            .working_directory = opt_str(args, "working_directory")
            .map(str::trim)
            .filter(|dir| !dir.is_empty())
            .map(str::to_owned);
        host.store.write_script(app, action_id, script)
    })?;
    host.announce(
        agent,
        format!("{agent} ran a single-use action in {}", run.info().app_name),
    );
    Ok(run)
}

fn run_pipeline(host: &ToolHost<'_>, agent: &str, args: &Value) -> Result<Run> {
    let app_id = arg_str(args, "app_id")?;
    if arg_str(args, "name")?.trim().is_empty() {
        bail!("run_pipeline requires a name");
    }
    if args.get("working_directory").is_some() {
        bail!("a pipeline has no working_directory; set it on the steps that need it");
    }
    let run = run_single_use(host, agent, args, ActionKind::Pipeline, |app, action_id| {
        let (stages, scripts) = parse_stages(app_id, action_id, &args["stages"])?;
        app.action_mut(action_id)
            .context("the action exists")?
            .stages = stages;
        app.validate().map_err(anyhow::Error::msg)?;
        for (step, script) in scripts {
            host.store
                .write_step_script(app, action_id, &step, &script)?;
        }
        Ok(())
    })?;
    host.announce(
        agent,
        format!("{agent} ran a pipeline in {}", run.info().app_name),
    );
    Ok(run)
}

/// Creates a hidden single-use action, lets `prepare` write its scripts, and starts it. The
/// action is removed when its run ends or when it cannot start.
fn run_single_use(
    host: &ToolHost<'_>,
    agent: &str,
    args: &Value,
    kind: ActionKind,
    prepare: impl FnOnce(&mut AppDef, &str) -> Result<()>,
) -> Result<Run> {
    let app_id = arg_str(args, "app_id")?;
    let name = arg_str(args, "name")?.trim();
    let action_id = {
        let _mutation = host.store.app_mutation();
        let mut app = load_app(host, app_id)?;
        let settings = host.settings.read().unwrap().clone();
        let action_id = ids::unique_slug(name, |id| app.action(id).is_some());
        let action = ActionDef {
            id: action_id.clone(),
            name: name.into(),
            position: ActionPosition {
                index: Some(app.actions.next_index("/")),
                visible: false,
                ..ActionPosition::default()
            },
            single_use: true,
            env: opt_env(args, "env")?.unwrap_or_default(),
            ..ActionDef::new(kind, &settings)
        };
        app.actions.items.push(action);
        if let Err(error) = prepare(&mut app, &action_id).and_then(|()| host.store.save_app(&app)) {
            if let Some(path) = host.store.script_path(&app, &action_id) {
                let _ = std::fs::remove_file(path);
            }
            host.store.remove_step_scripts(app_id, &action_id);
            return Err(error);
        }
        action_id
    };
    match start_action(host, agent, args, &action_id, true) {
        Ok(run) => Ok(run),
        Err(error) => {
            let _mutation = host.store.app_mutation();
            if let Ok(mut app) = load_app(host, app_id)
                && let Err(cleanup) = host.store.remove_single_use(&mut app, Some(&action_id))
            {
                log::warn!("cannot remove temporary action after a rejected start: {cleanup:#}");
            }
            Err(error)
        }
    }
}

fn create_app(host: &ToolHost<'_>, agent: &str, args: &Value) -> Result<Value> {
    let settings = host.settings.read().unwrap().clone();
    let mut app = host.store.create_app(arg_str(args, "name")?, &settings)?;
    let result = (|| -> Result<()> {
        apply_app_fields(&mut app, args)?;
        host.store.save_app(&app)
    })();
    if let Err(e) = result {
        let _ = host.store.delete_app(&app.id);
        return Err(e);
    }
    host.changed(
        agent,
        format!("{agent} added the app {}", app.name),
        Undo::App {
            app_id: app.id.clone(),
            before: None,
        },
    );
    Ok(json!({ "app": app }))
}

fn description_update(args: &Value) -> Result<Option<Option<String>>> {
    match args.get("description") {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(text)) => Ok(Some(crate::data::optional_description(text))),
        Some(_) => bail!("description must be a string or null"),
    }
}

fn apply_app_fields(app: &mut AppDef, args: &Value) -> Result<()> {
    if let Some(description) = description_update(args)? {
        app.description = description;
    }
    if let Some(group) = opt_str(args, "group") {
        app.group = group.trim().to_string();
    }
    if let Some(order) = args.get("order").and_then(Value::as_i64) {
        app.order = order as i32;
    }
    if let Some(dir) = opt_str(args, "working_directory") {
        app.working_directory = dir.trim().to_string();
    }
    if let Some(shell) = parse::<Shell>(args, "shell")? {
        app.shell = shell;
    }
    if let Some(env) = opt_env(args, "env")? {
        app.env = env;
    }
    Ok(())
}

fn update_app(host: &ToolHost<'_>, agent: &str, args: &Value) -> Result<Value> {
    let id = arg_str(args, "app_id")?;
    let mut app = load_app(host, id)?;
    let before = host.snapshot(id)?;
    if let Some(name) = opt_str(args, "name") {
        let name = name.trim();
        if name.is_empty() {
            bail!("the app name is empty");
        }
        host.store.ensure_unique_name(name, Some(id))?;
        app.name = name.to_string();
    }
    apply_app_fields(&mut app, args)?;
    host.store.save_app(&app)?;
    host.changed(
        agent,
        format!("{agent} updated {}", app.name),
        Undo::App {
            app_id: id.to_string(),
            before: Some(before),
        },
    );
    Ok(json!({ "app": app }))
}

fn delete_app(host: &ToolHost<'_>, agent: &str, args: &Value) -> Result<Value> {
    let id = arg_str(args, "app_id")?;
    let gate = host.manager.start_gate(id);
    let _start = gate.lock().unwrap();
    let name = app_name(host, id);
    if !host.store.app_dir(id).exists() {
        bail!("there is no app \"{id}\"");
    }
    for run in host.manager.active_for_app(id) {
        run.stop();
        run.wait(Duration::from_secs(10));
    }
    let _mutation = host.store.app_mutation();
    let trash = host.store.trash_app(id)?;
    host.changed(
        agent,
        format!("{agent} removed {name}"),
        Undo::Deleted {
            app_id: id.to_string(),
            trash,
        },
    );
    Ok(json!({ "deleted": id }))
}

fn set_app_icon(host: &ToolHost<'_>, agent: &str, args: &Value) -> Result<Value> {
    let id = arg_str(args, "app_id")?;
    let source = std::path::PathBuf::from(arg_str(args, "path")?);
    let ext = crate::data::icon_extension(&source)
        .context("the icon must be a .png, .ico, or .svg file")?;
    let mut app = load_app(host, id)?;
    let before = host.snapshot(id)?;
    host.store.set_icon(&mut app, &source, &ext)?;
    host.store.save_app(&app)?;
    host.changed(
        agent,
        format!("{agent} changed the icon of {}", app.name),
        Undo::App {
            app_id: id.to_string(),
            before: Some(before),
        },
    );
    Ok(json!({ "icon": app.icon }))
}

fn set_action_icon(host: &ToolHost<'_>, agent: &str, args: &Value) -> Result<Value> {
    let app_id = arg_str(args, "app_id")?;
    let action_id = arg_str(args, "action_id")?;
    let mut app = load_app(host, app_id)?;
    let action = app
        .action(action_id)
        .with_context(|| format!("{} has no action \"{action_id}\"", app.name))?;
    if action.single_use {
        bail!("single-use actions cannot have an image icon");
    }
    let action_name = action.name.clone();
    let before = host.snapshot(app_id)?;
    match opt_str(args, "path").filter(|p| !p.trim().is_empty()) {
        Some(path) => {
            let source = std::path::PathBuf::from(path);
            let ext = crate::data::icon_extension(&source)
                .context("the icon must be a .png, .ico, or .svg file")?;
            host.store
                .set_action_icon(&mut app, action_id, &source, &ext)?;
        }
        None => host.store.remove_action_icon(&mut app, action_id),
    }
    host.store.save_app(&app)?;
    host.changed(
        agent,
        format!("{agent} changed the icon of {} › {action_name}", app.name),
        Undo::App {
            app_id: app_id.to_string(),
            before: Some(before),
        },
    );
    Ok(json!({ "iconFile": app.action(action_id).and_then(|a| a.icon_file.clone()) }))
}

fn set_action(host: &ToolHost<'_>, agent: &str, args: &Value) -> Result<Value> {
    if args.get("singleUse").is_some() || args.get("single_use").is_some() {
        bail!("use run_once to create and start a single-use action");
    }
    let app_id = arg_str(args, "app_id")?;
    let mut app = load_app(host, app_id)?;
    let before = host.snapshot(app_id)?;
    let settings = host.settings.read().unwrap().clone();
    let index = parse::<i32>(args, "index")?;
    let visible = parse::<bool>(args, "visible")?;
    let entry_type = opt_str(args, "type").unwrap_or("action");
    let path = opt_str(args, "path");
    if let Some(path) = path {
        action_tree::validate_path(path).map_err(anyhow::Error::msg)?;
    }

    if entry_type != "action" {
        if args.get("description").is_some() {
            bail!("description is available for executable actions");
        }
        let path = arg_str(args, "path")?;
        let row = match entry_type {
            "folder" => {
                if path == "/" {
                    bail!("the root folder cannot be created or renamed");
                }
                let new_path = if let Some(new_path) = opt_str(args, "new_path") {
                    app.actions
                        .rename_folder(path, new_path)
                        .map_err(anyhow::Error::msg)?;
                    new_path
                } else {
                    path
                };
                let key = EntryKey::Folder(new_path.into());
                let folder_index = if let Some(index) = index {
                    index
                } else if action_tree::parent(new_path) == action_tree::parent(path)
                    && let Some(saved) = app.actions.position_mut(&key).and_then(|pos| pos.index)
                {
                    saved
                } else {
                    app.actions.next_index(action_tree::parent(new_path))
                };
                app.actions
                    .check_index(action_tree::parent(new_path), folder_index, &key)
                    .map_err(anyhow::Error::msg)?;
                app.actions
                    .folders
                    .entry(new_path.into())
                    .or_insert_with(|| ActionPosition {
                        path: new_path.into(),
                        ..ActionPosition::default()
                    })
                    .index = Some(folder_index);
                if let Some(visible) = visible {
                    app.actions.set_visible(&key, visible);
                }
                let position = &app.actions.folders[new_path];
                json!({"type":"folder","path":new_path,"index":folder_index,"visible":position.visible})
            }
            "separator" => {
                let index = index.unwrap_or_else(|| app.actions.next_index(path));
                let key = EntryKey::Separator(path.into(), index);
                app.actions
                    .check_index(path, index, &key)
                    .map_err(anyhow::Error::msg)?;
                if app.actions.position_mut(&key).is_none() {
                    app.actions.separators.push(ActionPosition {
                        path: path.into(),
                        index: Some(index),
                        visible: true,
                    });
                }
                json!({"type":"separator","path":path,"index":index})
            }
            _ => bail!("type must be action, folder, or separator"),
        };
        host.store.save_app(&app)?;
        host.changed(
            agent,
            format!("{agent} updated {} › {path}", app.name),
            Undo::App {
                app_id: app_id.into(),
                before: Some(before),
            },
        );
        return Ok(json!({"action":row}));
    }

    let requested = opt_str(args, "action_id").map(str::to_string);
    let requested_kind = parse::<ActionKind>(args, "kind")?;
    let exists = requested
        .as_deref()
        .is_some_and(|id| app.action(id).is_some());
    let action_id = if exists {
        if requested_kind
            .is_some_and(|kind| app.action(requested.as_deref().unwrap()).unwrap().kind != kind)
        {
            bail!("an existing action's kind cannot be changed");
        }
        requested.unwrap()
    } else {
        let kind = requested_kind.unwrap_or(match requested.as_deref() {
            Some("build") => ActionKind::Build,
            Some("run") => ActionKind::Run,
            Some("build-run") => ActionKind::BuildRun,
            _ => ActionKind::Custom,
        });
        if kind == ActionKind::Pipeline && args.get("stages").is_none() {
            bail!("a new pipeline needs stages");
        }
        if kind.is_standard() && app.action_of(kind).is_some() {
            bail!("the app already has a {kind:?} action");
        }
        let default = ActionDef::new(kind, &settings);
        let name = opt_str(args, "name")
            .or(requested.as_deref())
            .or(kind.is_standard().then_some(default.name.as_str()))
            .context("a new custom action or pipeline needs a name or an action_id")?
            .to_string();
        let id = match requested {
            Some(id) if ids::is_slug(&id) => id,
            Some(id) => {
                bail!("\"{id}\" is not a valid action id (lowercase letters, digits, dashes)")
            }
            None => ids::unique_slug(&name, |s| app.action(s).is_some()),
        };
        app.actions.items.push(ActionDef {
            id: id.clone(),
            name,
            ..default
        });
        id
    };
    if app
        .action(&action_id)
        .is_some_and(|action| action.single_use)
        && (visible == Some(true) || path.is_some_and(|path| path != "/"))
    {
        bail!("a single-use action stays hidden at the root until it is kept in the editor");
    }
    let is_pipeline = app
        .action(&action_id)
        .is_some_and(|action| action.kind == ActionKind::Pipeline);
    if is_pipeline {
        for name in ["script", "working_directory", "child_processes"] {
            if args.get(name).is_some() {
                bail!("a pipeline has no {name}; its steps have their own");
            }
        }
    } else if args.get("stages").is_some() {
        bail!("stages are only available for pipelines (kind \"pipeline\")");
    }
    let stages = args
        .get("stages")
        .map(|stages| parse_stages(app_id, &action_id, stages))
        .transpose()?;
    let description = description_update(args)?;
    let mut changed = Vec::new();
    let key = EntryKey::Action(action_id.clone());
    let old_position = &app.action(&action_id).unwrap().position;
    let path = path.unwrap_or(&old_position.path).to_owned();
    let index = index
        .or_else(|| {
            (exists && old_position.path == path)
                .then_some(old_position.index)
                .flatten()
        })
        .unwrap_or_else(|| app.actions.next_index(&path));
    app.actions
        .check_index(&path, index, &key)
        .map_err(anyhow::Error::msg)?;
    {
        let action = app.action_mut(&action_id).expect("the action exists");
        if action.position.path != path || action.position.index != Some(index) {
            changed.push("position");
        }
        action.position.path = path;
        action.position.index = Some(index);
        if let Some(description) = description {
            action.description = description;
            changed.push("description");
        }
        if let Some(icon) = args.get("icon") {
            action.icon = match icon {
                Value::Null => None,
                Value::String(name) if name.is_empty() => None,
                Value::String(name) => Some(name.clone()),
                _ => bail!("icon must be a Material Symbol name or null"),
            };
            changed.push("icon");
        }
        if let Some(name) = opt_str(args, "name") {
            if name.trim().is_empty() {
                bail!("the action name is empty");
            }
            action.name = name.trim().to_string();
            changed.push("name");
        }
        if let Some(dir) = args.get("working_directory") {
            action.working_directory = dir
                .as_str()
                .map(str::trim)
                .filter(|d| !d.is_empty())
                .map(str::to_string);
            changed.push("working directory");
        }
        if let Some(env) = opt_env(args, "env")? {
            action.env = env;
            changed.push("environment");
        }
        if let Some(rule) = parse::<WhenRunning>(args, "when_running")? {
            action.when_running = rule;
            changed.push("when running");
        }
        if let Some(policy) = parse::<ChildProcesses>(args, "child_processes")? {
            action.child_processes = policy;
            changed.push("child processes");
        }
        if let Some(persistent) = parse::<bool>(args, "persistent")? {
            if action.kind != ActionKind::Custom {
                bail!("persistent is only available for Custom actions");
            }
            action.persistent = persistent;
            changed.push("running indicator");
        }
        if let Some(retention) = parse::<Retention>(args, "retention")? {
            action.retention = retention;
            changed.push("retention");
        }
    }
    if let Some(visible) = visible {
        app.actions.set_visible(&key, visible);
        changed.push("visibility");
    }
    let mut step_scripts = Vec::new();
    if let Some((stages, scripts)) = stages {
        let action = app.action_mut(&action_id).expect("the action exists");
        let old = action.clone();
        action.stages = stages;
        if action.lost_inline_step(&old)
            && host
                .manager
                .active_for_app(app_id)
                .iter()
                .any(|run| run.info().is_action(app_id, &action_id))
        {
            bail!("stop the pipeline before removing its inline steps");
        }
        step_scripts = scripts;
        changed.push("stages");
    }
    app.validate().map_err(anyhow::Error::msg)?;
    if let Some(script) = opt_str(args, "script") {
        host.store.write_script(&mut app, &action_id, script)?;
        changed.push("script");
    }
    for (step, script) in &step_scripts {
        host.store
            .write_step_script(&mut app, &action_id, step, script)?;
    }
    host.store.save_app(&app)?;
    if changed.contains(&"stages") {
        host.store.prune_step_scripts(&app, &action_id);
    }
    if changed.contains(&"retention") {
        // A smaller retention shrinks the history right away.
        let _ = host.manager.apply_history_retention(&app);
    }
    let action = app.action(&action_id).expect("the action exists");
    let what = if exists {
        changed.join(", ")
    } else {
        "new action".to_string()
    };
    host.changed(
        agent,
        format!("{agent} updated {} › {} ({what})", app.name, action.name),
        Undo::App {
            app_id: app_id.to_string(),
            before: Some(before),
        },
    );
    Ok(json!({ "action": action_json(&app, action, &host.store)? }))
}

fn delete_action(host: &ToolHost<'_>, agent: &str, args: &Value) -> Result<Value> {
    let app_id = arg_str(args, "app_id")?;
    let original = load_app(host, app_id)?;
    let mut app = original.clone();
    let key = match (
        opt_str(args, "action_id"),
        opt_str(args, "folder_path"),
        opt_str(args, "separator_path"),
    ) {
        (Some(id), None, None) => EntryKey::Action(id.into()),
        (None, Some(path), None) if path != "/" => EntryKey::Folder(path.into()),
        (None, None, Some(path)) => EntryKey::Separator(
            path.into(),
            parse(args, "index")?.context("a separator needs an index")?,
        ),
        _ => bail!("supply an action_id, a non-root folder_path, or a separator_path with index"),
    };
    app.actions
        .position_mut(&key)
        .with_context(|| format!("{} has no such action tree entry", app.name))?;
    let label = app.actions.name(&key);
    let removed = app.actions.remove(&key);
    if removed.iter().any(|action| action.single_use) {
        bail!(
            "stop the single-use run to remove its action, or keep the action in the editor first"
        );
    }
    if host.manager.active_for_app(app_id).iter().any(|run| {
        let info = run.info();
        removed.iter().any(|action| info.uses(&original, action))
    }) {
        bail!("stop the action before removing it");
    }
    let before = host.snapshot(app_id)?;
    host.store.save_app(&app)?;
    for action in removed {
        for path in [
            host.store.script_path(&original, &action.id),
            host.store.action_icon_path(&original, &action.id),
        ]
        .into_iter()
        .flatten()
        {
            if let Err(error) = std::fs::remove_file(&path) {
                log::warn!("cannot remove {}: {error}", path.display());
            }
        }
        host.store.remove_step_scripts(app_id, &action.id);
    }
    host.changed(
        agent,
        format!("{agent} removed {} › {label}", app.name),
        Undo::App {
            app_id: app_id.to_string(),
            before: Some(before),
        },
    );
    Ok(json!({ "deleted": match key {
        EntryKey::Action(id) | EntryKey::Folder(id) => json!(id),
        EntryKey::Separator(path, index) => json!({"path":path,"index":index}),
    } }))
}

fn update_settings(host: &ToolHost<'_>, agent: &str, args: &Value) -> Result<Value> {
    if args.get("mcp_access").is_some() {
        bail!("MCP access can only be changed in RunBay itself");
    }
    let before = host.settings.read().unwrap().clone();
    let mut s = before.clone();
    if let Some(v) = parse::<ThemePref>(args, "theme")? {
        s.theme = v;
    }
    if let Some(v) = parse::<crate::data::ConsoleThemePref>(args, "console_theme")? {
        s.console_theme = v;
    }
    if let Some(v) = parse::<crate::data::Renderer>(args, "renderer")? {
        s.renderer = v;
    }
    if let Some(v) = opt_bool(args, "autostart") {
        s.autostart = v;
    }
    if let Some(v) = opt_bool(args, "start_minimized") {
        s.start_minimized = v;
    }
    if let Some(v) = parse::<IconSize>(args, "icon_size")? {
        s.icon_size = v;
    }
    if let Some(v) = opt_bool(args, "always_on_top_compact") {
        s.always_on_top_compact = v;
    }
    if let Some(v) = opt_bool(args, "always_on_top_icon") {
        s.always_on_top_icon = v;
    }
    if let Some(v) = opt_bool(args, "taskbar_full") {
        s.taskbar_full = v;
    }
    if let Some(v) = opt_bool(args, "taskbar_compact") {
        s.taskbar_compact = v;
    }
    if let Some(v) = opt_u64(args, "output_line_limit") {
        if v < 100 {
            bail!("output_line_limit must be at least 100");
        }
        s.output_line_limit = u32::try_from(v).context("output_line_limit is too large")?;
    }
    if let Some(v) = parse::<WhenRunning>(args, "default_when_running")? {
        s.default_when_running = v;
    }
    if let Some(retention) = args.get("default_retention") {
        if !retention.is_object() {
            bail!("default_retention must be an object");
        }
        for (key, slot) in [
            ("build", &mut s.default_retention.build),
            ("run", &mut s.default_retention.run),
            ("build_run", &mut s.default_retention.build_run),
            ("custom", &mut s.default_retention.custom),
            ("pipeline", &mut s.default_retention.pipeline),
        ] {
            if let Some(value) = parse::<Retention>(retention, key)? {
                if matches!(value, Retention::Last { count: 0 }) {
                    bail!("Retention count must be at least 1");
                }
                *slot = value;
            }
        }
    }
    if let Some(limit) = parse::<u32>(args, "single_use_history")? {
        if !(1..=1000).contains(&limit) {
            bail!("single_use_history must be between 1 and 1000");
        }
        s.single_use_history = limit;
    }
    if let Some(v) = opt_bool(args, "auto_update") {
        s.auto_update = v;
    }
    host.save_settings(&before, &s)?;
    let restart = if s.renderer == before.renderer {
        ""
    } else {
        ". The rendering mode changes after a restart"
    };
    host.changed(
        agent,
        format!("{agent} changed the settings{restart}"),
        Undo::Settings(Box::new(before)),
    );
    Ok(serde_json::to_value(&s)?)
}

fn qualified(mut value: Value, host: &Runtime) -> Value {
    value["profile_id"] = json!(host.target.id);
    value
}

pub(super) fn is_profile_tool(tool: &str) -> bool {
    matches!(
        tool,
        "list_profiles"
            | "get_profile"
            | "add_profile"
            | "copy_profile"
            | "update_profile"
            | "activate_profile"
            | "reload_profile"
            | "delete_profile"
            | "set_profile_startup"
    )
}

pub(super) fn management_target<'a>(tool: &str, args: &'a Value) -> Result<Option<&'a str>> {
    Ok(match tool {
        "get_profile" | "update_profile" | "activate_profile" | "delete_profile" => {
            Some(arg_str(args, "profile_id")?)
        }
        "reload_profile" => opt_str(args, "profile_id"),
        "copy_profile" => Some(arg_str(args, "source_profile_id")?),
        "set_profile_startup" if opt_str(args, "mode") == Some("default") => {
            Some(arg_str(args, "profile_id")?)
        }
        _ => None,
    })
}

pub(super) fn describe_profile(
    tool: &str,
    args: &Value,
    profiles: &Profiles,
    target: Option<&Target>,
) -> Result<String> {
    let target = target.map(|target| profiles.get(&target.id)).transpose()?;
    let label = target.map(|status| {
        format!(
            "{} ({}) at {}",
            status.profile.name,
            status.profile.id,
            status.profile.folder.display()
        )
    });
    let text = match tool {
        "add_profile" | "copy_profile" => format!(
            "{} profile \"{}\" at {}{}",
            if tool == "add_profile" {
                "Add"
            } else {
                "Copy to"
            },
            arg_str(args, "name")?,
            arg_str(args, "folder")?,
            label
                .map(|label| format!(" from {label}"))
                .unwrap_or_default()
        ),
        "activate_profile" | "reload_profile" | "update_profile" => {
            let verb = match tool {
                "activate_profile" => "Activate",
                "reload_profile" => "Reload",
                _ => "Edit",
            };
            let label = label.unwrap_or_else(|| "the current profile".into());
            let folder = opt_str(args, "folder")
                .map(|path| format!("; new folder: {path}"))
                .unwrap_or_default();
            let stop = if opt_bool(args, "stop_running") == Some(true) {
                " (stop active runs if required)"
            } else {
                ""
            };
            format!("{verb} profile {label}{folder}{stop}")
        }
        "set_profile_startup" => format!(
            "Set profile startup to {}",
            label.unwrap_or_else(|| "Load last profile".into())
        ),
        _ => tool.replace('_', " "),
    };
    Ok(text)
}

pub(super) fn execute_profile(
    host: &Host,
    agent: &str,
    tool: &str,
    args: &Value,
    target: Option<Target>,
    deletion: Option<Deletion>,
) -> Result<Value> {
    let profiles = &host.profiles;
    if matches!(
        tool,
        "activate_profile" | "reload_profile" | "update_profile"
    ) {
        let target = match target {
            Some(target) => target,
            None => profiles.capture(None)?,
        };
        let edit = if tool == "update_profile" {
            let current = profiles.get(&target.id)?.profile;
            Some(ProfileEdit {
                name: opt_str(args, "name").map_or(current.name, str::to_owned),
                description: description_update(args)?.unwrap_or(current.description),
                folder: opt_str(args, "folder").map_or(current.folder, std::path::PathBuf::from),
            })
        } else {
            None
        };
        return host.ui.transition(
            profiles.clone(),
            target,
            edit,
            tool == "reload_profile",
            opt_bool(args, "stop_running").unwrap_or(false),
        );
    }
    let _gate = profiles.operation()?;
    if let Some(target) = &target
        && tool != "get_profile"
    {
        profiles.validate_target(target)?;
    }
    let value = match tool {
        "list_profiles" => {
            let config = profiles.configuration();
            return Ok(
                json!({"profiles": profiles.list(), "startupMode": config.startup_mode, "defaultProfileId": config.default_profile_id, "error": profiles.error(), "fixed": profiles.fixed()}),
            );
        }
        "get_profile" => return Ok(serde_json::to_value(profiles.get(&target.unwrap().id)?)?),
        "add_profile" | "copy_profile" => {
            let edit = ProfileEdit {
                name: arg_str(args, "name")?.to_owned(),
                folder: arg_str(args, "folder")?.into(),
                description: description_update(args)?.flatten(),
            };
            let kind = if tool == "copy_profile" {
                AddKind::Copy(
                    arg_str(args, "source_profile_id")?,
                    parse::<CopySelection>(args, "categories")?.unwrap_or_default(),
                )
            } else {
                match arg_str(args, "mode")? {
                    "new" => AddKind::New,
                    "existing" => AddKind::Existing,
                    _ => bail!("mode must be new or existing"),
                }
            };
            serde_json::to_value(profiles.add(edit, kind)?)?
        }
        "delete_profile" => {
            let target = target.unwrap();
            profiles.remove(&target, deletion)?;
            json!({"profile_id": target.id, "removed": true})
        }
        "set_profile_startup" => {
            let mode = match arg_str(args, "mode")? {
                "last" => StartupMode::Last,
                "default" => StartupMode::Default,
                _ => bail!("mode must be last or default"),
            };
            profiles.set_startup(mode, target.as_ref().map(|t| t.id.as_str()))?;
            let config = profiles.configuration();
            json!({"startupMode": config.startup_mode, "defaultProfileId": config.default_profile_id})
        }
        _ => bail!("unknown profile tool {tool}"),
    };
    let current = profiles.current();
    host.ui.profile_changed(
        &current.target,
        agent,
        format!(
            "{agent}: {}",
            describe_profile(tool, args, profiles, None).unwrap_or_else(|_| tool.replace('_', " "))
        ),
        None,
    );
    Ok(value)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retention_and_rules_parse_from_agent_json() {
        let args =
            json!({ "retention": { "mode": "last", "count": 3 }, "when_running": "restart" });
        assert_eq!(
            parse::<Retention>(&args, "retention").unwrap(),
            Some(Retention::Last { count: 3 })
        );
        assert_eq!(
            parse::<WhenRunning>(&args, "when_running").unwrap(),
            Some(WhenRunning::Restart)
        );
        assert!(parse::<Shell>(&json!({ "shell": "bash" }), "shell").is_err());
    }
}
