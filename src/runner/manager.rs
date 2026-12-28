//! The run manager: starts runs on their own threads, tracks active and recent runs, and
//! reports events to listeners.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, FixedOffset, Local, SubsecRound};
use windows::Win32::Foundation::{ERROR_BROKEN_PIPE, HANDLE};
use windows::Win32::System::Pipes::PeekNamedPipe;

use super::job::Job;
use super::output::OutputBuffer;
use super::shell;
use super::spawn;
use crate::ansi;
use crate::data::{
    ActionDef, ActionKind, AppDef, ChildProcesses, History, LoadedApp, Retention, RunRecord,
    RunStatus, Settings, Source, Stage, Step, StepRecord, Store, WhenRunning, ids, pipeline,
};

/// Interval at which output lines are delivered to listeners.
const BATCH_INTERVAL: Duration = Duration::from_millis(50);
/// Finished runs kept in memory per app (their output is the "last run").
const RECENT_PER_APP: usize = 5;
/// How long a restart waits for the app's active runs to end.
const RESTART_WAIT: Duration = Duration::from_secs(10);

/// One line of output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputLine {
    /// The text, possibly with ANSI escape sequences.
    pub text: String,
    /// The line came from stderr (or is a RunBay error message).
    pub stderr: bool,
    /// 1-based pipeline step that wrote the line; 0 for lines without a step.
    pub step: u8,
}

impl OutputLine {
    fn out(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            stderr: false,
            step: 0,
        }
    }

    fn err(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            stderr: true,
            step: 0,
        }
    }
}

/// A snapshot of a run's state.
#[derive(Debug, Clone, PartialEq)]
pub struct RunInfo {
    /// App id.
    pub app_id: String,
    /// App display name at start.
    pub app_name: String,
    /// Action id.
    pub action_id: String,
    /// Action display name at start.
    pub action_name: String,
    /// Action kind.
    pub kind: ActionKind,
    /// Current execution step; Build + Run changes from Build to Run after a successful build.
    pub phase: ActionKind,
    /// Use a steady lamp while a persistent Custom action runs.
    pub persistent: bool,
    /// Whether the launch came from a single-use definition.
    pub single_use: bool,
    /// Run id.
    pub run_id: String,
    /// Status.
    pub status: RunStatus,
    /// Who started it.
    pub source: Source,
    /// Agent name for MCP runs.
    pub agent: Option<String>,
    /// Start time.
    pub start: DateTime<FixedOffset>,
    /// End time once finished.
    pub end: Option<DateTime<FixedOffset>>,
    /// Exit code once finished (absent when the process did not start).
    pub exit_code: Option<i32>,
    /// Absolute log path, absent when retention is off.
    pub log_path: Option<PathBuf>,
    /// Steps of a pipeline run in stage order; empty for other kinds.
    pub steps: Arc<Vec<StepRecord>>,
}

impl RunInfo {
    /// Whether an active run is doing work that should show a spinner instead of a run lamp.
    pub fn is_busy(&self) -> bool {
        self.status == RunStatus::Running
            && self.phase != ActionKind::Run
            && !(self.phase == ActionKind::Custom && self.persistent)
    }

    /// Whether the run belongs to `app_id` or is a pipeline with a step in that app.
    pub fn involves(&self, app_id: &str) -> bool {
        self.app_id == app_id || self.steps.iter().any(|step| step.app_id == app_id)
    }

    /// Whether the run is of this action itself, not of a pipeline that uses it.
    pub fn is_action(&self, app_id: &str, action_id: &str) -> bool {
        self.app_id == app_id && self.action_id == action_id
    }

    /// Whether the run needs `action` of `app`: it runs the action, a Build + Run made of
    /// it, or a pipeline with a step that does either.
    pub fn uses(&self, app: &AppDef, action: &ActionDef) -> bool {
        let needs = |id: &str| {
            id == action.id
                || (matches!(action.kind, ActionKind::Build | ActionKind::Run)
                    && app
                        .action(id)
                        .is_some_and(|other| other.kind == ActionKind::BuildRun))
        };
        (self.app_id == app.id && needs(&self.action_id))
            || self
                .steps
                .iter()
                .any(|step| step.app_id == app.id && step.action_id.as_deref().is_some_and(needs))
    }

    fn record(&self, history: &History) -> RunRecord {
        RunRecord {
            archived: false,
            pipeline: self.kind == ActionKind::Pipeline,
            run_id: self.run_id.clone(),
            action_id: self.action_id.clone(),
            single_use: self.single_use,
            action_name: Some(self.action_name.clone()),
            start: self.start,
            end: self.end,
            exit_code: self.exit_code,
            status: self.status,
            source: self.source,
            agent: self.agent.clone(),
            log: self
                .log_path
                .as_ref()
                .and_then(|p| p.strip_prefix(history.dir()).ok())
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|| History::relative_log(&self.run_id, &self.start)),
        }
    }

    /// Duration until now or until the end.
    pub fn duration(&self) -> chrono::Duration {
        let end = self.end.unwrap_or_else(|| Local::now().fixed_offset());
        end - self.start
    }
}

/// Something that happened to a run.
#[derive(Debug, Clone)]
pub enum RunEvent {
    /// A run started.
    Started(RunInfo),
    /// The execution moved to another step, such as Build + Run entering its Run step.
    PhaseChanged(RunInfo),
    /// A pipeline step started, ended, or was skipped.
    StepChanged(RunInfo),
    /// New output lines (batched).
    Output {
        /// App id.
        app_id: String,
        /// Run id.
        run_id: String,
        /// The new lines, in arrival order.
        lines: Vec<OutputLine>,
    },
    /// A run finished; the info carries its final status.
    Finished(RunInfo),
}

struct RunShared {
    info: Mutex<RunInfo>,
    output: Mutex<OutputBuffer<u8>>,
    /// Lines produced by each pipeline step, including lines dropped from memory.
    step_totals: Mutex<Vec<u64>>,
    /// One per pipeline step, or a single one for other kinds.
    controls: Vec<Control>,
    stop: AtomicBool,
    done: Mutex<bool>,
    done_cv: Condvar,
}

/// Cancels the process tree of one step without a race against its start.
#[derive(Default)]
struct Control {
    cancelled: AtomicBool,
    job: Mutex<Option<Arc<Job>>>,
}

impl Control {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Some(job) = self.job.lock().unwrap().clone() {
            job.terminate();
        }
    }

    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

/// A handle to an active or recently finished run.
#[derive(Clone)]
pub struct Run(Arc<RunShared>);

impl Run {
    /// Current state.
    pub fn info(&self) -> RunInfo {
        self.0.info.lock().unwrap().clone()
    }

    /// Run id.
    pub fn id(&self) -> String {
        self.0.info.lock().unwrap().run_id.clone()
    }

    /// Number of lines produced so far (including lines dropped from memory).
    pub fn total_lines(&self) -> u64 {
        self.0.output.lock().unwrap().total()
    }

    /// Lines still held in memory, with the index of the first one.
    pub fn lines(&self) -> (u64, Vec<OutputLine>) {
        let out = self.0.output.lock().unwrap();
        (out.first(), out.get(0..out.len()))
    }

    /// A consistent snapshot starting at `offset`, with the actual first index when
    /// the ring buffer has already discarded the requested lines.
    pub fn lines_from(&self, offset: u64) -> (u64, Vec<OutputLine>) {
        let out = self.0.output.lock().unwrap();
        let first = offset.clamp(out.first(), out.total());
        (first, out.get((first - out.first()) as usize..out.len()))
    }

    /// The last `n` lines held in memory.
    pub fn tail(&self, n: usize) -> Vec<OutputLine> {
        let out = self.0.output.lock().unwrap();
        out.get(out.len().saturating_sub(n)..out.len())
    }

    /// Lines `offset .. offset + limit`, as far as they are still in memory.
    pub fn range(&self, offset: u64, limit: usize) -> Vec<OutputLine> {
        let out = self.0.output.lock().unwrap();
        let start = offset.saturating_sub(out.first()) as usize;
        out.get(start..start.saturating_add(limit))
    }

    /// The lines of a pipeline step (1-based) still held in memory, with the index of the
    /// first one among all lines of that step.
    pub fn step_lines(&self, step: u8) -> (u64, Vec<OutputLine>) {
        let out = self.0.output.lock().unwrap();
        let lines = out.get_step(step);
        let total = (step as usize)
            .checked_sub(1)
            .and_then(|index| self.0.step_totals.lock().unwrap().get(index).copied())
            .unwrap_or_default();
        (total.saturating_sub(lines.len() as u64), lines)
    }

    /// True once the run has finished.
    pub fn is_done(&self) -> bool {
        *self.0.done.lock().unwrap()
    }

    /// Waits until the run finishes or `timeout` passes; returns true when finished.
    pub fn wait(&self, timeout: Duration) -> bool {
        let done = self.0.done.lock().unwrap();
        let (done, _) = self
            .0
            .done_cv
            .wait_timeout_while(done, timeout, |d| !*d)
            .unwrap();
        *done
    }

    /// Requests a stop: kills the whole process tree and prevents later steps.
    pub fn stop(&self) {
        self.0.stop.store(true, Ordering::SeqCst);
        for control in &self.0.controls {
            control.cancel();
        }
    }

    fn stopping(&self) -> bool {
        self.0.stop.load(Ordering::SeqCst)
    }
}

/// A request to start an action.
#[derive(Debug, Clone)]
pub struct RunRequest {
    /// App id.
    pub app_id: String,
    /// Action id.
    pub action_id: String,
    /// Who starts it.
    pub source: Source,
    /// Agent name for MCP requests.
    pub agent: Option<String>,
    /// Answer to an `ask` rule or to the warning about active agent runs.
    pub decision: Option<WhenRunning>,
    /// Applies the GUI warning's answer even if the agent run finished meanwhile.
    pub override_rule: bool,
    /// Authorizes the initial launch of a newly created single-use action.
    pub single_use: bool,
}

impl RunRequest {
    /// A request from a click in the GUI.
    pub fn ui(app_id: &str, action_id: &str) -> Self {
        Self {
            app_id: app_id.into(),
            action_id: action_id.into(),
            source: Source::Ui,
            agent: None,
            decision: None,
            override_rule: false,
            single_use: false,
        }
    }
}

/// Result of [`RunManager::start`].
#[derive(Clone)]
pub enum StartOutcome {
    /// The run started.
    Started(Run),
    /// The action's rule is `ask` and no decision was given.
    NeedsDecision {
        /// The app's active runs.
        active: Vec<RunInfo>,
    },
    /// The action's rule is `reject` and the app is running.
    Rejected {
        /// The app's active runs.
        active: Vec<RunInfo>,
    },
}

type Listener = Arc<dyn Fn(&RunEvent) + Send + Sync>;

struct Inner {
    store: Store,
    line_limit: AtomicU32,
    active: Mutex<Vec<Run>>,
    recent: Mutex<VecDeque<Run>>,
    listeners: Mutex<Vec<Listener>>,
    history_lock: Mutex<()>,
    starts: Mutex<HashMap<String, Weak<Mutex<()>>>>,
}

/// Starts and tracks runs. Cheap to clone.
#[derive(Clone)]
pub struct RunManager {
    inner: Arc<Inner>,
}

impl RunManager {
    /// Creates a manager over `store` with an on-screen line limit per run.
    pub fn new(store: Store, line_limit: u32) -> Self {
        Self {
            inner: Arc::new(Inner {
                store,
                line_limit: AtomicU32::new(line_limit.max(100)),
                active: Mutex::new(Vec::new()),
                recent: Mutex::new(VecDeque::new()),
                listeners: Mutex::new(Vec::new()),
                history_lock: Mutex::new(()),
                starts: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// The data store.
    pub fn store(&self) -> &Store {
        &self.inner.store
    }

    /// Changes the line limit for runs started from now on.
    pub fn set_line_limit(&self, limit: u32) {
        self.inner
            .line_limit
            .store(limit.max(100), Ordering::Relaxed);
    }

    /// Applies the current retention limits without racing history writes from active runs.
    pub fn apply_history_retention(&self, app: &AppDef) -> Result<()> {
        let _history = self.inner.history_lock.lock().unwrap();
        let limit = self.inner.store.load_settings().single_use_history;
        self.inner
            .store
            .history(&app.id)
            .apply_retention(app, limit)
    }

    /// Registers a listener called (on runner threads) for every event.
    pub fn subscribe(&self, listener: impl Fn(&RunEvent) + Send + Sync + 'static) {
        self.inner
            .listeners
            .lock()
            .unwrap()
            .push(Arc::new(listener));
    }

    /// Repairs stale `running` history entries of every app and applies retention.
    pub fn startup_cleanup(&self) {
        let single_use_limit = self.inner.store.load_settings().single_use_history;
        for app in self.inner.store.load_apps() {
            if let LoadedApp::Ok(mut app) = app {
                let history = self.inner.store.history(&app.id);
                let _guard = self.inner.history_lock.lock().unwrap();
                if let Err(e) = history.fix_stale(&|id| self.find(id).is_some_and(|r| !r.is_done()))
                {
                    log::warn!("cannot repair the history of {}: {e:#}", app.id);
                }
                self.inner.store.remove_pipeline_folders(&app.id, &|id| {
                    self.find(id).is_some_and(|r| !r.is_done())
                });
                if let Err(e) = self.inner.store.remove_single_use(&mut app, None) {
                    log::warn!("cannot remove temporary actions of {}: {e:#}", app.id);
                }
                if let Err(e) = history.apply_retention(&app, single_use_limit) {
                    log::warn!("cannot apply retention for {}: {e:#}", app.id);
                }
            }
        }
    }

    /// Active runs of every app, oldest first.
    pub fn active(&self) -> Vec<Run> {
        self.inner.active.lock().unwrap().clone()
    }

    /// Active runs of one app, including pipelines of other apps with a step in it.
    pub fn active_for_app(&self, app_id: &str) -> Vec<Run> {
        self.active()
            .into_iter()
            .filter(|r| r.0.info.lock().unwrap().involves(app_id))
            .collect()
    }

    /// Finds an active or recent run.
    pub fn find(&self, run_id: &str) -> Option<Run> {
        let matches = |r: &&Run| r.0.info.lock().unwrap().run_id == run_id;
        if let Some(r) = self.inner.active.lock().unwrap().iter().find(matches) {
            return Some(r.clone());
        }
        self.inner
            .recent
            .lock()
            .unwrap()
            .iter()
            .find(matches)
            .cloned()
    }

    /// The most recent run that belongs to an app (active first), if any is in memory.
    /// Pipelines of other apps are not included.
    pub fn last_for_app(&self, app_id: &str) -> Option<Run> {
        let own = |run: &&Run| run.0.info.lock().unwrap().app_id == app_id;
        if let Some(r) = self.inner.active.lock().unwrap().iter().rev().find(own) {
            return Some(r.clone());
        }
        self.inner
            .recent
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(own)
            .cloned()
    }

    /// Stops a run; returns false when it is not active.
    pub fn stop(&self, run_id: &str) -> bool {
        match self.find(run_id) {
            Some(r) if !r.is_done() => {
                r.stop();
                true
            }
            _ => false,
        }
    }

    /// Stops every active run and waits up to `timeout` for them to end.
    pub fn stop_all(&self, timeout: Duration) {
        let runs = self.active();
        for r in &runs {
            r.stop();
        }
        let deadline = Instant::now() + timeout;
        for r in &runs {
            r.wait(deadline.saturating_duration_since(Instant::now()));
        }
    }

    /// Starts an action, applying its `whenRunning` rule. A pipeline applies its rule to
    /// every app it involves and starts nothing when one of them refuses.
    pub fn start(&self, request: RunRequest) -> Result<StartOutcome> {
        loop {
            // Definitions can change until the gates are held, so the set is checked again.
            let involved = self.resolve(&request)?.involved();
            // Every start takes its gates in app-id order, which rules out a deadlock.
            let gates: Vec<_> = involved.iter().map(|id| self.start_gate(id)).collect();
            let _starts: Vec<_> = gates.iter().map(|gate| gate.lock().unwrap()).collect();
            let resolved = self.resolve(&request)?;
            if resolved.involved() == involved {
                return self.start_resolved(resolved, &involved, &request);
            }
        }
    }

    fn start_resolved(
        &self,
        resolved: Resolved,
        involved: &BTreeSet<String>,
        request: &RunRequest,
    ) -> Result<StartOutcome> {
        let active: Vec<Run> = self
            .active()
            .into_iter()
            .filter(|run| {
                let info = run.0.info.lock().unwrap();
                involved.iter().any(|id| info.involves(id))
            })
            .collect();
        if !active.is_empty() {
            let infos: Vec<_> = active.iter().map(Run::info).collect();
            let agent_warning =
                request.source != Source::Mcp && infos.iter().any(|r| r.source == Source::Mcp);
            let step_rejects = || {
                resolved.steps().any(|step| {
                    step.launch.action.when_running == WhenRunning::Reject
                        && step.def.action.is_some()
                        && infos.iter().any(|run| run.involves(&step.launch.app.id))
                })
            };
            let rule = match if agent_warning || request.override_rule {
                WhenRunning::Ask
            } else if step_rejects() {
                WhenRunning::Reject
            } else {
                resolved.action.when_running
            } {
                WhenRunning::Ask => match request.decision {
                    Some(d @ (WhenRunning::Restart | WhenRunning::Parallel)) => d,
                    _ => return Ok(StartOutcome::NeedsDecision { active: infos }),
                },
                rule => rule,
            };
            match rule {
                WhenRunning::Reject => return Ok(StartOutcome::Rejected { active: infos }),
                WhenRunning::Restart => {
                    for r in &active {
                        r.stop();
                    }
                    for (r, info) in active.iter().zip(&infos) {
                        if !r.wait(RESTART_WAIT) {
                            bail!(
                                "the active runs of \"{}\" did not stop in time",
                                info.app_name
                            );
                        }
                    }
                }
                _ => {}
            }
        }

        let run = self.spawn(resolved, request)?;
        Ok(StartOutcome::Started(run))
    }

    /// Loads the requested action and everything it runs, without starting anything.
    fn resolve(&self, request: &RunRequest) -> Result<Resolved> {
        let app = self.load(&request.app_id)?;
        let action = app
            .action(&request.action_id)
            .with_context(|| {
                if request.action_id.starts_with('/') {
                    return "folders and separators cannot run; supply a runnable action id".into();
                }
                format!("app \"{}\" has no action \"{}\"", app.id, request.action_id)
            })?
            .clone();
        if action.single_use != request.single_use {
            bail!(
                "single-use actions are started only when they are created by run_once or run_pipeline"
            );
        }
        let work = if action.kind == ActionKind::Pipeline {
            Work::Pipeline(self.resolve_pipeline(&app, &action)?)
        } else {
            Work::Scripts(self.scripts(&app, &action)?)
        };
        Ok(Resolved { app, action, work })
    }

    fn load(&self, id: &str) -> Result<AppDef> {
        match self.inner.store.load_app(id) {
            LoadedApp::Ok(app) => Ok(app),
            LoadedApp::Errored { error, .. } => bail!("app \"{id}\" cannot be loaded: {error}"),
        }
    }

    /// Serializes a start or app removal with other starts for the same app.
    pub(crate) fn start_gate(&self, app_id: &str) -> Arc<Mutex<()>> {
        let mut starts = self.inner.starts.lock().unwrap();
        starts.retain(|_, gate| gate.strong_count() != 0);
        if let Some(gate) = starts.get(app_id).and_then(Weak::upgrade) {
            return gate;
        }
        let gate = Arc::new(Mutex::new(()));
        starts.insert(app_id.into(), Arc::downgrade(&gate));
        gate
    }

    /// The scripts an action runs, in order.
    fn scripts(&self, app: &AppDef, action: &ActionDef) -> Result<Vec<(String, PathBuf)>> {
        let script_of = |a: &ActionDef| -> Result<PathBuf> {
            self.inner
                .store
                .script_path(app, &a.id)
                .with_context(|| format!("{} › {} has no script", app.name, a.name))
        };
        Ok(match action.kind {
            ActionKind::BuildRun => {
                let build = app
                    .action_of(ActionKind::Build)
                    .context("no build action")?;
                let run = app.action_of(ActionKind::Run).context("no run action")?;
                vec![
                    (build.name.clone(), script_of(build)?),
                    (run.name.clone(), script_of(run)?),
                ]
            }
            _ => vec![(action.name.clone(), script_of(action)?)],
        })
    }

    /// Resolves every step of a pipeline, or names the first step that cannot run.
    fn resolve_pipeline(&self, app: &AppDef, action: &ActionDef) -> Result<Vec<ResolvedStage>> {
        if action.stages.is_empty() {
            bail!("the pipeline \"{}\" has no steps", action.name);
        }
        let mut others: HashMap<&str, AppDef> = HashMap::new();
        for step in action.pipeline_steps() {
            let id = step.app_id(&app.id);
            if step.action.is_some() && id != app.id && !others.contains_key(id) {
                let loaded = if self.inner.store.app_dir(id).exists() {
                    self.load(id)
                } else {
                    Err(anyhow::anyhow!("there is no app \"{id}\""))
                };
                others.insert(
                    id,
                    loaded.with_context(|| format!("step \"{}\" cannot run", step.label()))?,
                );
            }
        }
        let mut index = 0;
        let mut groups = 0;
        let mut stages = Vec::new();
        for stage in &action.stages {
            let group = matches!(stage, Stage::Parallel(_)).then(|| {
                groups += 1;
                groups
            });
            let mut steps = Vec::new();
            for step in stage.steps() {
                index += 1;
                let context = || format!("step \"{}\" cannot run", step.label());
                let target = pipeline::resolve_step(app, step, |id| others.get(id))
                    .map_err(anyhow::Error::msg)
                    .with_context(context)?;
                steps.push(
                    self.resolve_step(app, action, step, target, index, group)
                        .with_context(context)?,
                );
            }
            stages.push(ResolvedStage {
                parallel: group.is_some(),
                fail_fast: matches!(stage, Stage::Parallel(group) if group.fail_fast),
                steps,
            });
        }
        Ok(stages)
    }

    /// Combines a step with its target: the target's own values, then the pipeline's
    /// environment, then the step's overrides.
    fn resolve_step(
        &self,
        owner: &AppDef,
        pipeline: &ActionDef,
        step: &Step,
        target: Option<(&AppDef, &ActionDef)>,
        index: u8,
        group: Option<u32>,
    ) -> Result<ResolvedStep> {
        let (app, mut action, scripts, name, label) = match target {
            Some((app, action)) => (
                app.clone(),
                action.clone(),
                self.scripts(app, action)?,
                step.name.clone().unwrap_or_else(|| action.name.clone()),
                format!("{} › {}", app.name, action.name),
            ),
            None => {
                let script = step.script.as_deref().context("it has no script")?;
                let path = self.inner.store.app_dir(&owner.id).join(script);
                let name = step.label().to_owned();
                // Inline scripts behave like a new Custom action of the owner app.
                let action = ActionDef {
                    id: pipeline.id.clone(),
                    ..ActionDef::new(ActionKind::Custom, &Settings::default())
                };
                (
                    owner.clone(),
                    action,
                    vec![(name.clone(), path)],
                    name,
                    "Inline script".to_owned(),
                )
            }
        };
        for (_, script) in &scripts {
            if !script.is_file() {
                bail!("the script \"{}\" does not exist", script.display());
            }
        }
        action.env.extend(pipeline.env.clone());
        action.env.extend(step.env.clone());
        if let Some(dir) = step
            .working_directory
            .as_ref()
            .filter(|dir| !dir.trim().is_empty())
        {
            action.working_directory = Some(dir.clone());
        }
        Ok(ResolvedStep {
            index,
            record: StepRecord {
                id: step.id.clone(),
                name,
                group,
                app_id: app.id.clone(),
                action_id: step.action.clone(),
                target: label,
                ..StepRecord::default()
            },
            def: step.clone(),
            launch: Launch {
                app,
                action,
                scripts,
            },
        })
    }

    fn spawn(&self, resolved: Resolved, request: &RunRequest) -> Result<Run> {
        let (app, action) = (&resolved.app, &resolved.action);
        let now = Local::now();
        let run_id = ids::run_id(now, &action.id);
        let start = now.fixed_offset().trunc_subsecs(0);
        let history = self.inner.store.history(&app.id);
        let log_path = (action.single_use || action.retention != Retention::Off)
            .then(|| history.dir().join(History::relative_log(&run_id, &start)));
        let steps: Vec<_> = resolved.steps().map(|step| step.record.clone()).collect();
        let step_count = steps.len();
        let info = RunInfo {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            action_id: action.id.clone(),
            action_name: action.name.clone(),
            kind: action.kind,
            phase: if action.kind == ActionKind::BuildRun {
                ActionKind::Build
            } else {
                action.kind
            },
            persistent: action.persistent,
            single_use: action.single_use,
            run_id,
            status: RunStatus::Running,
            source: request.source,
            agent: request.agent.clone(),
            start,
            end: None,
            exit_code: None,
            log_path,
            steps: Arc::new(steps),
        };
        let run = Run(Arc::new(RunShared {
            info: Mutex::new(info.clone()),
            output: Mutex::new(OutputBuffer::new(
                self.inner.line_limit.load(Ordering::Relaxed) as usize,
            )),
            step_totals: Mutex::new(vec![0; step_count]),
            controls: (0..step_count.max(1)).map(|_| Control::default()).collect(),
            stop: AtomicBool::new(false),
            done: Mutex::new(false),
            done_cv: Condvar::new(),
        }));

        let (start, ready) = mpsc::channel();
        let manager = self.clone();
        let thread_run = run.clone();
        let log_history = info.log_path.is_some();
        std::thread::Builder::new()
            .name("runbay-run".into())
            .spawn(move || {
                if ready.recv().is_ok() {
                    manager.execute(thread_run, resolved);
                }
            })
            .context("cannot start the run thread")?;
        if log_history {
            let history = self.inner.store.history(&info.app_id);
            let _guard = self.inner.history_lock.lock().unwrap();
            if let Err(e) = history.append(&info.record(&history)) {
                log::warn!("cannot record the run in the history: {e:#}");
            }
        }
        self.inner.active.lock().unwrap().push(run.clone());
        self.emit(&RunEvent::Started(info));
        let _ = start.send(());
        Ok(run)
    }

    fn emit(&self, event: &RunEvent) {
        let listeners = self.inner.listeners.lock().unwrap().clone();
        for listener in listeners {
            listener(event);
        }
    }

    /// Body of the run thread.
    fn execute(&self, run: Run, resolved: Resolved) {
        let info = run.info();
        let app_id = info.app_id.clone();
        let sink = Mutex::new(Sink::new(self, &run, info.log_path.as_deref()));
        let out = StepOutput::new(&sink);
        let result = match &resolved.work {
            Work::Scripts(scripts) => self.execute_scripts(
                &run,
                &Launch {
                    app: resolved.app.clone(),
                    action: resolved.action.clone(),
                    scripts: scripts.clone(),
                },
                &out,
            ),
            Work::Pipeline(stages) => self.execute_pipeline(&run, stages, &sink),
        };
        let (status, exit_code) = match result {
            Ok(outcome) => outcome,
            Err(e) => {
                out.line(OutputLine::err(format!("RunBay: {e:#}")));
                (RunStatus::Failed, None)
            }
        };
        let status = if run.stopping() && status != RunStatus::Success {
            RunStatus::Stopped
        } else {
            status
        };
        let mut sink = sink.into_inner().unwrap();
        sink.flush();
        sink.close();
        run.0.output.lock().unwrap().finish();

        let final_info = {
            let mut info = run.0.info.lock().unwrap();
            info.status = status;
            info.exit_code = exit_code;
            info.end = Some(Local::now().fixed_offset().trunc_subsecs(0));
            info.clone()
        };
        if final_info.kind == ActionKind::Pipeline {
            self.inner.store.remove_pipeline_folders(&app_id, &|id| {
                id != final_info.run_id && self.find(id).is_some_and(|r| !r.is_done())
            });
        }
        if let Some(log) = &final_info.log_path {
            let history = self.inner.store.history(&app_id);
            let _app = self.inner.store.app_mutation();
            let _guard = self.inner.history_lock.lock().unwrap();
            // Retention follows the app as it is now; a deleted app has no history left.
            if let LoadedApp::Ok(mut current) = self.inner.store.load_app(&app_id) {
                if final_info.kind == ActionKind::Pipeline
                    && let Err(e) = History::write_steps(log, &sink.steps(&final_info.steps))
                {
                    log::warn!("cannot store the pipeline steps: {e:#}");
                }
                if final_info.single_use
                    && let Err(e) = self
                        .inner
                        .store
                        .remove_single_use(&mut current, Some(&final_info.action_id))
                {
                    log::warn!("cannot remove the completed temporary action: {e:#}");
                }
                let limit = self.inner.store.load_settings().single_use_history;
                if let Err(e) = history.finish(&final_info.record(&history), &current, limit) {
                    log::warn!("cannot update the history: {e:#}");
                }
            }
        }

        {
            let mut active = self.inner.active.lock().unwrap();
            active.retain(|r| !Arc::ptr_eq(&r.0, &run.0));
            let mut recent = self.inner.recent.lock().unwrap();
            recent.push_back(run.clone());
            let same_app = recent
                .iter()
                .filter(|r| r.0.info.lock().unwrap().app_id == app_id)
                .count();
            if same_app > RECENT_PER_APP
                && let Some(pos) = recent
                    .iter()
                    .position(|r| r.0.info.lock().unwrap().app_id == app_id)
            {
                recent.remove(pos);
            }
        }
        *run.0.done.lock().unwrap() = true;
        run.0.done_cv.notify_all();
        self.emit(&RunEvent::Finished(final_info));
    }

    /// Runs the scripts of a plain action one after another until one fails.
    fn execute_scripts(
        &self,
        run: &Run,
        launch: &Launch,
        out: &StepOutput,
    ) -> Result<(RunStatus, Option<i32>)> {
        let context = self.context(run, launch)?;
        let control = &run.0.controls[0];
        let steps = &launch.scripts;
        let sections = steps.len() > 1;
        let mut last_code = None;
        for (index, (name, script)) in steps.iter().enumerate() {
            if run.stopping() {
                return Ok((RunStatus::Stopped, last_code));
            }
            if !script.is_file() {
                bail!("the script \"{}\" does not exist", script.display());
            }
            if launch.action.kind == ActionKind::BuildRun && index == 1 {
                let info = {
                    let mut info = run.0.info.lock().unwrap();
                    info.phase = ActionKind::Run;
                    info.clone()
                };
                self.emit(&RunEvent::PhaseChanged(info));
            }
            if sections {
                out.line(OutputLine::out(format!("── {name} ──")));
            }
            let code = self
                .run_process(control, &context, script, None, out)?
                .context("the script ended without an exit code")?;
            last_code = Some(code);
            if run.stopping() {
                return Ok((RunStatus::Stopped, last_code));
            }
            if code != 0 {
                if sections && index + 1 < steps.len() {
                    out.line(OutputLine::err(format!(
                        "── {} skipped: {name} failed with exit code {code} ──",
                        steps[index + 1].0
                    )));
                }
                return Ok((RunStatus::Failed, last_code));
            }
        }
        Ok((RunStatus::Success, last_code))
    }

    /// The shell, working directory, and environment an action's scripts start with.
    fn context(&self, run: &Run, launch: &Launch) -> Result<ProcessContext> {
        let Launch { app, action, .. } = launch;
        let app_dir = self.inner.store.app_dir(&app.id);
        let working_dir = match action.working_directory.as_deref().map(str::trim) {
            Some(dir) if !dir.is_empty() => PathBuf::from(dir),
            _ if !app.working_directory.trim().is_empty() => {
                PathBuf::from(app.working_directory.trim())
            }
            _ => app_dir.clone(),
        };
        if !working_dir.is_dir() {
            bail!(
                "the working directory \"{}\" does not exist",
                working_dir.display()
            );
        }
        let mut env = app.env.clone();
        env.extend(action.env.clone());
        env.insert("RUNBAY_APP_ID".into(), app.id.clone());
        env.insert("RUNBAY_ACTION_ID".into(), action.id.clone());
        env.insert("RUNBAY_RUN_ID".into(), run.id());
        env.insert(
            "RUNBAY_APP_DIR".into(),
            app_dir.to_string_lossy().into_owned(),
        );
        Ok(ProcessContext {
            shell: shell::resolve(app.shell)?,
            working_dir,
            env,
            child_processes: action.child_processes,
        })
    }

    /// Runs the stages of a pipeline in order; see the specification, §5.5.
    fn execute_pipeline(
        &self,
        run: &Run,
        stages: &[ResolvedStage],
        sink: &Mutex<Sink>,
    ) -> Result<(RunStatus, Option<i32>)> {
        let info = run.info();
        let folder = self
            .inner
            .store
            .create_pipeline_folder(&info.app_id, &info.run_id);
        let folder = match folder {
            Ok(folder) => plain_path(&folder),
            Err(error) => {
                for step in stages.iter().flat_map(|stage| &stage.steps) {
                    self.end_step(run, step, StepEnd::SKIPPED);
                }
                return Err(error);
            }
        };
        // The first failure without `continue_on_error`, which decides the result.
        let mut failure: Option<(String, StepEnd)> = None;
        let mut previous: Option<StepEnd> = None;
        for stage in stages {
            let selected: Vec<&ResolvedStep> = stage
                .steps
                .iter()
                .filter(|step| !run.stopping() && (failure.is_none() || step.def.always))
                .collect();
            for step in &stage.steps {
                if selected.iter().any(|other| other.index == step.index) {
                    continue;
                }
                self.end_step(run, step, StepEnd::SKIPPED);
                let reason = match &failure {
                    Some((name, end)) if !run.stopping() => match end.exit_code {
                        Some(code) => format!("{name} failed with exit code {code}"),
                        None => format!("{name} failed"),
                    },
                    _ => "the pipeline was stopped".into(),
                };
                StepOutput::step(sink, step, false).line(OutputLine::err(format!(
                    "── {} skipped: {reason} ──",
                    step.record.name
                )));
            }
            let environment = |step: &ResolvedStep| {
                let previous_code = previous.and_then(|end| end.exit_code);
                BTreeMap::from([
                    ("RUNBAY_PIPELINE_DIR".to_owned(), folder.clone()),
                    ("RUNBAY_STEP_ID".into(), step.record.id.clone()),
                    ("RUNBAY_STEP_INDEX".into(), step.index.to_string()),
                    ("RUNBAY_STEP_COUNT".into(), info.steps.len().to_string()),
                    (
                        "RUNBAY_PIPELINE_STATUS".into(),
                        if failure.is_some() {
                            RunStatus::Failed
                        } else {
                            RunStatus::Success
                        }
                        .as_str()
                        .into(),
                    ),
                    (
                        "RUNBAY_PREVIOUS_STEP_STATUS".into(),
                        previous.map_or("", |end| end.status.as_str()).into(),
                    ),
                    (
                        "RUNBAY_PREVIOUS_STEP_EXIT_CODE".into(),
                        previous_code.map_or_else(String::new, |code| code.to_string()),
                    ),
                ])
            };
            let ends: Vec<(&ResolvedStep, StepEnd)> = if stage.parallel && !selected.is_empty() {
                let names: Vec<_> = selected.iter().map(|s| s.record.name.as_str()).collect();
                StepOutput::new(sink).line(OutputLine::out(format!(
                    "── parallel: {} ──",
                    names.join(", ")
                )));
                let ended = Mutex::new(Vec::new());
                std::thread::scope(|scope| {
                    for &step in &selected {
                        let (ended, selected) = (&ended, &selected);
                        let environment = environment(step);
                        scope.spawn(move || {
                            let out = StepOutput::step(sink, step, true);
                            let end = self.run_step(run, step, environment, &out);
                            // Pushed in completion order: the first failure comes first.
                            ended.lock().unwrap().push((step, end));
                            if stage.fail_fast
                                && end.status == RunStatus::Failed
                                && !step.def.continue_on_error
                            {
                                for other in selected.iter().filter(|s| !s.def.always) {
                                    run.0.controls[other.index as usize - 1].cancel();
                                }
                            }
                        });
                    }
                });
                ended.into_inner().unwrap()
            } else {
                selected
                    .into_iter()
                    .map(|step| {
                        let out = StepOutput::step(sink, step, false);
                        out.line(OutputLine::out(format!("── {} ──", step.record.name)));
                        (step, self.run_step(run, step, environment(step), &out))
                    })
                    .collect()
            };
            let failed = ends
                .iter()
                .find(|(step, end)| end.status == RunStatus::Failed && !step.def.continue_on_error);
            previous = Some(match (stage.parallel, failed, ends.first()) {
                (_, _, None) => StepEnd::SKIPPED,
                (false, _, Some((_, end))) => *end,
                (true, Some((_, end)), _) => *end,
                (true, None, _) => StepEnd {
                    status: RunStatus::Success,
                    exit_code: Some(0),
                },
            });
            if failure.is_none()
                && let Some((step, end)) = failed
            {
                failure = Some((step.record.name.clone(), *end));
            }
        }
        // A stop that arrives after the last step ended changes nothing.
        let interrupted =
            run.stopping()
                && run.info().steps.iter().any(|step| {
                    matches!(step.status, Some(RunStatus::Stopped | RunStatus::Skipped))
                });
        Ok(match failure {
            _ if interrupted => (RunStatus::Stopped, None),
            Some((_, end)) => (RunStatus::Failed, end.exit_code),
            None => (RunStatus::Success, Some(0)),
        })
    }

    /// Runs one pipeline step. Problems of the step are written to its output and fail
    /// only that step.
    fn run_step(
        &self,
        run: &Run,
        step: &ResolvedStep,
        variables: BTreeMap<String, String>,
        out: &StepOutput,
    ) -> StepEnd {
        self.update_step(run, step, |record| {
            record.status = Some(RunStatus::Running);
            record.start = Some(Local::now().fixed_offset().trunc_subsecs(0));
        });
        let control = &run.0.controls[step.index as usize - 1];
        let result = (|| -> Result<StepEnd> {
            let mut context = self.context(run, &step.launch)?;
            context.env.extend(variables);
            let limit = step.def.timeout_seconds;
            let deadline =
                limit.map(|seconds| Instant::now() + Duration::from_secs(seconds.into()));
            let mut code = 0;
            for (_, script) in &step.launch.scripts {
                if !script.is_file() {
                    bail!("the script \"{}\" does not exist", script.display());
                }
                let ended = if control.cancelled() {
                    None
                } else {
                    self.run_process(control, &context, script, deadline, out)?
                };
                if control.cancelled() && ended != Some(0) {
                    return Ok(StepEnd {
                        status: RunStatus::Stopped,
                        exit_code: None,
                    });
                }
                let Some(ended) = ended else {
                    out.line(OutputLine::err(format!(
                        "── {} timed out after {} s ──",
                        step.record.name,
                        limit.unwrap_or_default()
                    )));
                    return Ok(StepEnd {
                        status: RunStatus::Failed,
                        exit_code: None,
                    });
                };
                code = ended;
                if code != 0 {
                    break;
                }
            }
            Ok(StepEnd {
                status: if code == 0 {
                    RunStatus::Success
                } else {
                    RunStatus::Failed
                },
                exit_code: Some(code),
            })
        })();
        let end = result.unwrap_or_else(|error| {
            out.line(OutputLine::err(format!("RunBay: {error:#}")));
            StepEnd {
                status: RunStatus::Failed,
                exit_code: None,
            }
        });
        self.end_step(run, step, end);
        end
    }

    fn end_step(&self, run: &Run, step: &ResolvedStep, end: StepEnd) {
        self.update_step(run, step, |record| {
            record.status = Some(end.status);
            record.exit_code = end.exit_code;
            if record.start.is_some() {
                record.end = Some(Local::now().fixed_offset().trunc_subsecs(0));
            }
        });
    }

    fn update_step(&self, run: &Run, step: &ResolvedStep, change: impl FnOnce(&mut StepRecord)) {
        let info = {
            let mut info = run.0.info.lock().unwrap();
            let steps = Arc::make_mut(&mut info.steps);
            change(&mut steps[step.index as usize - 1]);
            info.clone()
        };
        self.emit(&RunEvent::StepChanged(info));
    }

    /// Runs one script and waits for it according to the child-process policy. Returns
    /// `None` when `deadline` passed and the process tree was terminated.
    fn run_process(
        &self,
        control: &Control,
        context: &ProcessContext,
        script: &Path,
        deadline: Option<Instant>,
        out: &StepOutput,
    ) -> Result<Option<i32>> {
        let job = Arc::new(Job::new()?);
        let args = shell::script_args(script);
        let environment = spawn::environment(&[crate::platform::RELEASE_ON_HIDE], &context.env);
        let spawn::Spawned {
            process,
            stdout,
            stderr,
        } = spawn::spawn_in_job(
            &spawn::Spec {
                program: &context.shell,
                args: &args,
                current_dir: &context.working_dir,
                env: &environment,
            },
            &job,
        )?;
        *control.job.lock().unwrap() = Some(job.clone());
        if control.cancelled() {
            job.terminate();
        }

        enum Msg {
            Line(OutputLine),
            Eof,
            Exited(i32),
        }
        let (tx, rx) = mpsc::channel::<Msg>();
        let policy = context.child_processes;
        let script_exited = Arc::new(AtomicBool::new(false));
        let stdout_handle = stdout.as_raw_handle() as usize;
        let stderr_handle = stderr.as_raw_handle() as usize;
        for (stream, handle, is_err) in [
            (
                Box::new(stdout) as Box<dyn Read + Send>,
                stdout_handle,
                false,
            ),
            (Box::new(stderr), stderr_handle, true),
        ] {
            let tx = tx.clone();
            let script_exited = script_exited.clone();
            std::thread::spawn(move || {
                let stream: Box<dyn Read> = if policy == ChildProcesses::Keep {
                    Box::new(DetachableOutput {
                        stream,
                        handle,
                        script_exited,
                        drain: None,
                    })
                } else {
                    stream
                };
                let mut reader = BufReader::new(stream);
                let mut buf = Vec::new();
                loop {
                    buf.clear();
                    match reader.read_until(b'\n', &mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            while matches!(buf.last(), Some(b'\n' | b'\r')) {
                                buf.pop();
                            }
                            let text = String::from_utf8_lossy(&buf).into_owned();
                            let line = OutputLine {
                                text,
                                stderr: is_err,
                                step: 0,
                            };
                            if tx.send(Msg::Line(line)).is_err() {
                                break;
                            }
                        }
                    }
                }
                let _ = tx.send(Msg::Eof);
            });
        }
        {
            let tx = tx.clone();
            let job = job.clone();
            std::thread::spawn(move || {
                let code = process.wait();
                match policy {
                    ChildProcesses::Wait => job.wait_empty(),
                    ChildProcesses::Terminate => {
                        job.terminate();
                        job.wait_empty();
                    }
                    ChildProcesses::Keep => script_exited.store(true, Ordering::Release),
                }
                let _ = tx.send(Msg::Exited(code));
            });
        }
        drop(tx);

        let mut eofs = 0;
        let mut exit: Option<(i32, Instant)> = None;
        let mut timed_out = false;
        loop {
            let mut timeout = match (out.flush_due(), exit) {
                (Some(due), _) => due,
                (None, Some((_, at))) => Duration::from_secs(2).saturating_sub(at.elapsed()),
                (None, None) => Duration::from_secs(3600),
            };
            if let Some(deadline) = deadline
                && exit.is_none()
                && !timed_out
            {
                timeout = timeout.min(deadline.saturating_duration_since(Instant::now()));
            }
            match rx.recv_timeout(timeout) {
                Ok(Msg::Line(line)) => out.line(line),
                Ok(Msg::Eof) => eofs += 1,
                Ok(Msg::Exited(code)) => exit = Some((code, Instant::now())),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            out.flush_if_due();
            if !timed_out
                && exit.is_none()
                && deadline.is_some_and(|deadline| Instant::now() >= deadline)
            {
                timed_out = true;
                job.terminate();
            }
            if let Some((_, at)) = exit
                && (eofs == 2 || at.elapsed() >= Duration::from_secs(2))
            {
                break;
            }
        }
        out.flush();
        let mut active_job = control.job.lock().unwrap();
        let release = if policy == ChildProcesses::Keep && !control.cancelled() && !timed_out {
            job.preserve_children()
        } else if control.cancelled() || timed_out {
            job.terminate();
            Ok(())
        } else {
            Ok(())
        };
        *active_job = None;
        release?;
        Ok((!timed_out).then(|| exit.map_or(-1, |(code, _)| code)))
    }
}

/// An action and the scripts it starts, resolved before the run begins.
struct Launch {
    app: AppDef,
    action: ActionDef,
    scripts: Vec<(String, PathBuf)>,
}

/// A pipeline step with its target and merged settings.
struct ResolvedStep {
    /// 1-based position among all steps, as stored with each output line.
    index: u8,
    def: Step,
    record: StepRecord,
    launch: Launch,
}

struct ResolvedStage {
    parallel: bool,
    fail_fast: bool,
    steps: Vec<ResolvedStep>,
}

enum Work {
    Scripts(Vec<(String, PathBuf)>),
    Pipeline(Vec<ResolvedStage>),
}

/// A requested action whose references were checked.
struct Resolved {
    app: AppDef,
    action: ActionDef,
    work: Work,
}

impl Resolved {
    fn steps(&self) -> impl Iterator<Item = &ResolvedStep> {
        let stages = match &self.work {
            Work::Scripts(_) => &[][..],
            Work::Pipeline(stages) => stages,
        };
        stages.iter().flat_map(|stage| &stage.steps)
    }

    /// The owner app and every app a step runs in, sorted by id.
    fn involved(&self) -> BTreeSet<String> {
        std::iter::once(&self.app.id)
            .chain(self.steps().map(|step| &step.launch.app.id))
            .cloned()
            .collect()
    }
}

/// How a pipeline step or stage ended.
#[derive(Clone, Copy)]
struct StepEnd {
    status: RunStatus,
    exit_code: Option<i32>,
}

impl StepEnd {
    const SKIPPED: Self = Self {
        status: RunStatus::Skipped,
        exit_code: None,
    };
}

/// What every process of an action or step starts with.
struct ProcessContext {
    shell: PathBuf,
    working_dir: PathBuf,
    env: BTreeMap<String, String>,
    child_processes: ChildProcesses,
}

/// `path` without the `\\\\?\\` prefix of a drive path: PowerShell treats its `?` as a
/// wildcard, which would break scripts that use the path.
fn plain_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(drive) if drive.as_bytes().get(1) == Some(&b':') => drive.to_owned(),
        _ => text.into_owned(),
    }
}

// A retained child may inherit a pipe and never close it. Drain the output
// already queued when the script exits, then close our reader.
struct DetachableOutput {
    stream: Box<dyn Read + Send>,
    handle: usize,
    script_exited: Arc<AtomicBool>,
    drain: Option<usize>,
}

impl Read for DetachableOutput {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        loop {
            let mut available = 0;
            // SAFETY: the pipe handle is owned by stream throughout this call.
            let peek = unsafe {
                PeekNamedPipe(
                    HANDLE(self.handle as *mut _),
                    None,
                    0,
                    None,
                    Some(&mut available),
                    None,
                )
            };
            if let Err(error) = peek {
                if error.code() == ERROR_BROKEN_PIPE.to_hresult() {
                    return Ok(0);
                }
                return Err(std::io::Error::from_raw_os_error(error.code().0 & 0xffff));
            }
            let mut count = buffer.len().min(available as usize);
            if self.script_exited.load(Ordering::Acquire) {
                let remaining = self.drain.get_or_insert(available as usize);
                count = count.min(*remaining);
                if count == 0 {
                    return Ok(0);
                }
                let read = self.stream.read(&mut buffer[..count])?;
                *remaining -= read;
                return Ok(read);
            }
            if count > 0 {
                return self.stream.read(&mut buffer[..count]);
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    }
}

/// Writes the output of one script to the run's shared sink, marked with its step.
struct StepOutput<'a, 'b> {
    sink: &'a Mutex<Sink<'b>>,
    step: u8,
    /// Label in front of every line of a step in a parallel group.
    prefix: Option<String>,
}

impl<'a, 'b> StepOutput<'a, 'b> {
    /// Output that belongs to no step.
    fn new(sink: &'a Mutex<Sink<'b>>) -> Self {
        Self {
            sink,
            step: 0,
            prefix: None,
        }
    }

    fn step(sink: &'a Mutex<Sink<'b>>, step: &ResolvedStep, labeled: bool) -> Self {
        Self {
            sink,
            step: step.index,
            prefix: labeled.then(|| format!("[{}] ", step.record.name)),
        }
    }

    fn line(&self, mut line: OutputLine) {
        line.step = self.step;
        if let Some(prefix) = &self.prefix {
            line.text.insert_str(0, prefix);
        }
        self.sink.lock().unwrap().line(line);
    }

    /// Time until pending lines must be delivered; `None` when there are none.
    fn flush_due(&self) -> Option<Duration> {
        let sink = self.sink.lock().unwrap();
        (!sink.pending.is_empty()).then(|| BATCH_INTERVAL.saturating_sub(sink.last_flush.elapsed()))
    }

    fn flush_if_due(&self) {
        let mut sink = self.sink.lock().unwrap();
        if sink.last_flush.elapsed() >= BATCH_INTERVAL {
            sink.flush();
        }
    }

    fn flush(&self) {
        self.sink.lock().unwrap().flush();
    }
}

/// Collects output of a run: memory buffer, log file, and batched events.
struct Sink<'a> {
    manager: &'a RunManager,
    run: &'a Run,
    app_id: String,
    run_id: String,
    log: Option<BufWriter<fs::File>>,
    pending: Vec<OutputLine>,
    last_flush: Instant,
    /// Number of lines written, which is also the index of the next one in the log.
    lines: u64,
    /// Log line ranges of each pipeline step.
    ranges: Vec<Vec<[u64; 2]>>,
}

impl<'a> Sink<'a> {
    fn new(manager: &'a RunManager, run: &'a Run, log_path: Option<&Path>) -> Self {
        let info = run.info();
        let log = log_path.and_then(|path| {
            let open = || -> Result<fs::File> {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent)?;
                }
                Ok(fs::File::create(path)?)
            };
            match open() {
                Ok(f) => Some(BufWriter::new(f)),
                Err(e) => {
                    log::warn!("cannot create the log {}: {e:#}", path.display());
                    None
                }
            }
        });
        Self {
            manager,
            run,
            app_id: info.app_id,
            run_id: info.run_id,
            log,
            pending: Vec::new(),
            last_flush: Instant::now(),
            lines: 0,
            ranges: vec![Vec::new(); info.steps.len()],
        }
    }

    fn line(&mut self, line: OutputLine) {
        if let Some(log) = self.log.as_mut() {
            let _ = writeln!(log, "{}", ansi::strip(&line.text));
        }
        let mut output = self.run.0.output.lock().unwrap();
        output.push(&line.text, line.stderr, line.step);
        if let Some(index) = (line.step as usize).checked_sub(1) {
            self.run.0.step_totals.lock().unwrap()[index] += 1;
            match self.ranges[index].last_mut() {
                Some(range) if range[1] == self.lines => range[1] += 1,
                _ => self.ranges[index].push([self.lines, self.lines + 1]),
            }
        }
        self.lines += 1;
        drop(output);
        self.pending.push(line);
    }

    /// `steps` with the log line ranges of their output.
    fn steps(&self, steps: &[StepRecord]) -> Vec<StepRecord> {
        steps
            .iter()
            .zip(&self.ranges)
            .map(|(step, lines)| StepRecord {
                lines: lines.clone(),
                ..step.clone()
            })
            .collect()
    }

    fn flush(&mut self) {
        self.last_flush = Instant::now();
        if self.pending.is_empty() {
            return;
        }
        let lines = std::mem::take(&mut self.pending);
        self.manager.emit(&RunEvent::Output {
            app_id: self.app_id.clone(),
            run_id: self.run_id.clone(),
            lines,
        });
    }

    fn close(&mut self) {
        if let Some(mut log) = self.log.take() {
            let _ = log.flush();
        }
    }
}
