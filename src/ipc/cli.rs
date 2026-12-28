//! GUI side of the command-line interface: runs, lists, and stops the user's saved actions.
//!
//! A command line request is the user's own request, like a click. The MCP access setting
//! and its confirmations are for agents and do not apply; in return the command line can
//! only use saved actions and cannot send scripts or change anything.

use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

use super::host::Host;
use super::protocol::{CliCommand, OutputText, Reply};
use crate::data::{ActionDef, AppDef, LoadedApp, Source, WhenRunning};
use crate::runner::{Run, RunInfo, RunManager, RunRequest, StartOutcome};

/// How often new output is sent while a run is followed.
const OUTPUT_INTERVAL: Duration = Duration::from_millis(100);
/// How long `stop` waits for the process trees to end.
const STOP_WAIT: Duration = Duration::from_secs(10);

/// Executes one command. `send` delivers what happens before the final result and fails when
/// the terminal went away; a run that already started then continues in RunBay.
pub(super) fn execute(
    host: &Host,
    command: &CliCommand,
    send: &mut dyn FnMut(&Reply) -> Result<()>,
) -> Result<Value> {
    let gate = host.profiles.operation()?;
    let target = host.profiles.capture(None)?;
    ensure!(
        host.profiles.get(&target.id)?.active,
        "The selected profile is not open. Open RunBay to choose a profile."
    );
    let runtime = host.profiles.resolve(&target)?;
    let manager = &runtime.manager;
    match command {
        CliCommand::List { app } => {
            let loaded = runtime.store.load_apps();
            if let Some(wanted) = app {
                return Ok(json!({ "apps": [app_json(manager, find_app(&loaded, wanted)?)] }));
            }
            let apps: Vec<Value> = loaded
                .iter()
                .map(|loaded| match loaded {
                    LoadedApp::Ok(app) => app_json(manager, app),
                    LoadedApp::Errored { id, error } => json!({ "id": id, "error": error }),
                })
                .collect();
            Ok(json!({ "apps": apps }))
        }
        CliCommand::Run {
            app,
            action,
            if_running,
            wait,
        } => {
            let loaded = runtime.store.load_apps();
            let app = find_app(&loaded, app)?;
            let action = find_action(app, action)?;
            let run = start(manager, app, action, if_running.as_deref())?;
            drop(gate);
            send(&Reply::Started {
                run_id: run.id(),
                app: app.name.clone(),
                action: action.name.clone(),
            })?;
            if *wait {
                follow(&run, send)?;
            }
            Ok(run_json(&run.info()))
        }
        CliCommand::Stop { app, action } => {
            let loaded = runtime.store.load_apps();
            let app = find_app(&loaded, app)?;
            let action = action
                .as_ref()
                .map(|wanted| find_action(app, wanted))
                .transpose()?;
            let runs: Vec<Run> = manager
                .active_for_app(&app.id)
                .into_iter()
                .filter(|run| {
                    let info = run.info();
                    info.app_id == app.id && action.is_none_or(|a| a.id == info.action_id)
                })
                .collect();
            runs.iter().for_each(Run::stop);
            drop(gate);
            for run in &runs {
                ensure!(
                    run.wait(STOP_WAIT),
                    "{} is still stopping",
                    run.info().action_name
                );
            }
            let runs: Vec<Value> = runs.iter().map(|run| run_json(&run.info())).collect();
            Ok(json!({ "app": app.name, "runs": runs }))
        }
    }
}

fn app_json(manager: &RunManager, app: &AppDef) -> Value {
    let active: Vec<RunInfo> = manager
        .active_for_app(&app.id)
        .iter()
        .map(Run::info)
        .collect();
    json!({
        "id": app.id,
        "name": app.name,
        "actions": app.actions.items.iter().filter(|a| !a.single_use).map(|a| json!({
            "id": a.id,
            "name": a.name,
            "running": active.iter().any(|run| run.is_action(&app.id, &a.id)),
        })).collect::<Vec<_>>(),
    })
}

fn run_json(info: &RunInfo) -> Value {
    json!({
        "run_id": info.run_id,
        "app": info.app_name,
        "action": info.action_name,
        "status": info.status,
        "exit_code": info.exit_code,
        "duration_seconds": info.duration().num_milliseconds() as f64 / 1000.0,
    })
}

/// Finds an item by id, or else by name; both ignore case.
fn find<'a, T>(
    items: impl Iterator<Item = &'a T> + Clone,
    wanted: &str,
    key: impl Fn(&'a T) -> (&'a str, &'a str),
) -> Result<Option<&'a T>> {
    let folded = wanted.trim().to_lowercase();
    if let Some(item) = items
        .clone()
        .find(|item| key(item).0.to_lowercase() == folded)
    {
        return Ok(Some(item));
    }
    let named: Vec<&T> = items
        .filter(|item| key(item).1.trim().to_lowercase() == folded)
        .collect();
    if named.len() > 1 {
        let ids: Vec<&str> = named.iter().map(|item| key(item).0).collect();
        bail!(
            "\"{wanted}\" is ambiguous; use one of the ids {}",
            ids.join(", ")
        );
    }
    Ok(named.first().copied())
}

fn find_app<'a>(loaded: &'a [LoadedApp], wanted: &str) -> Result<&'a AppDef> {
    let apps = loaded.iter().filter_map(|loaded| match loaded {
        LoadedApp::Ok(app) => Some(app),
        LoadedApp::Errored { .. } => None,
    });
    if let Some(app) = find(apps, wanted, |app| (&app.id, &app.name))? {
        return Ok(app);
    }
    for loaded in loaded {
        if let LoadedApp::Errored { id, error } = loaded
            && id.eq_ignore_ascii_case(wanted.trim())
        {
            bail!("app \"{id}\" cannot be loaded: {error}");
        }
    }
    bail!("there is no app \"{wanted}\"; the list command shows every app")
}

fn find_action<'a>(app: &'a AppDef, wanted: &str) -> Result<&'a ActionDef> {
    let actions = app.actions.items.iter().filter(|action| !action.single_use);
    find(actions, wanted, |action| (&action.id, &action.name))?.with_context(|| {
        format!(
            "{} has no action \"{wanted}\"; the list command shows its actions",
            app.name
        )
    })
}

fn start(
    manager: &RunManager,
    app: &AppDef,
    action: &ActionDef,
    if_running: Option<&str>,
) -> Result<Run> {
    let decision = match if_running {
        None => None,
        Some("restart") => Some(WhenRunning::Restart),
        Some("parallel") => Some(WhenRunning::Parallel),
        Some(other) => bail!("--if-running must be restart or parallel, not \"{other}\""),
    };
    let active_list = |active: &[RunInfo]| {
        active
            .iter()
            .map(|run| format!("{} of {}", run.action_name, run.app_name))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let request = RunRequest {
        source: Source::Cli,
        decision,
        ..RunRequest::ui(&app.id, &action.id)
    };
    match manager.start(request)? {
        StartOutcome::Started(run) => Ok(run),
        StartOutcome::NeedsDecision { active } => bail!(
            "already running: {}. Add --if-running restart or --if-running parallel.",
            active_list(&active)
        ),
        StartOutcome::Rejected { active } => bail!(
            "already running: {}. This action does not start while the app is running.",
            active_list(&active)
        ),
    }
}

/// Sends the output of a run from its first line until it ends.
fn follow(run: &Run, send: &mut dyn FnMut(&Reply) -> Result<()>) -> Result<()> {
    let mut next = 0;
    loop {
        let finished = run.wait(OUTPUT_INTERVAL);
        let (first, lines) = run.lines_from(next);
        // A run can write faster than the terminal reads; RunBay keeps a limited number of
        // lines in memory and the whole output in the log.
        let skipped = first - next;
        next = first + lines.len() as u64;
        if skipped > 0 || !lines.is_empty() {
            send(&Reply::Output {
                skipped,
                lines: lines
                    .into_iter()
                    .map(|line| OutputText {
                        text: line.text,
                        stderr: line.stderr,
                    })
                    .collect(),
            })?;
        }
        if finished {
            return Ok(());
        }
    }
}
