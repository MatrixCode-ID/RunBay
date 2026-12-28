//! GUI side of the pipe: sessions of connected agents, access control and confirmation,
//! tool execution, and undo of agent changes.

use crate::ipc::pipe::PipeFile as File;
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use anyhow::{Context, Result, bail};
use serde_json::Value;

use super::PROTOCOL_VERSION;
use super::protocol::{Hello, Reply, mismatch_error};
use super::tools;
use crate::data::profiles::{ProfileEdit, Profiles, Runtime, Target};
use crate::data::{McpAccess, Settings, Store};
use crate::mcp::catalog;
use crate::runner::RunManager;

/// Answer to a confirmation request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Allow this call.
    Allow,
    /// Allow this call and every later call of the same agent until it disconnects.
    AllowAll,
    /// Deny (also the answer when nobody answers within 2 minutes).
    Deny,
}

/// What an agent asks to do, in plain words.
#[derive(Debug, Clone)]
pub struct ConfirmRequest {
    /// Agent name.
    pub agent: String,
    /// The operation, e.g. `Run "Build" of My App`.
    pub operation: String,
    /// Profile whose identity was captured before the request.
    pub target: Option<Target>,
    /// `Allow all` is not offered (used for `delete_app`).
    pub single_only: bool,
}

/// The files of an app (without its history) captured before an agent changed it.
#[derive(Debug, Clone, Default)]
pub struct AppSnapshot {
    files: Vec<(PathBuf, Vec<u8>)>,
}

/// How to reverse one agent change.
#[derive(Debug, Clone)]
pub enum Undo {
    /// Retains ownership across asynchronous delivery and activation.
    Scoped {
        /// Context that produced the change.
        target: Target,
        /// Inverse operation.
        change: Box<Undo>,
    },
    /// Restore an app's files; `None` removes an app the agent created.
    App {
        /// App id.
        app_id: String,
        /// The previous state.
        before: Option<AppSnapshot>,
    },
    /// Move a deleted app back from the trash.
    Deleted {
        /// App id.
        app_id: String,
        /// Where the app folder was moved.
        trash: PathBuf,
    },
    /// Restore the previous settings.
    Settings(Box<Settings>),
}

/// What the GUI does for agents; implemented by the window controller (and by tests).
pub trait AgentUi: Send + Sync {
    /// Shows the confirmation dialog and blocks until it is answered or 2 minutes pass.
    fn confirm(&self, request: ConfirmRequest) -> Decision;
    /// The set of connected agents changed.
    fn agents_changed(&self, agents: Vec<String>);
    /// An agent changed an app, action, script, or setting.
    fn changed(&self, agent: &str, description: String, undo: Option<Undo>);
    /// Reports the owning context to the GUI without changing older adapters.
    fn profile_changed(
        &self,
        _target: &Target,
        agent: &str,
        description: String,
        undo: Option<Undo>,
    ) {
        self.changed(agent, description, undo);
    }
    /// Coordinates transitions with GUI drafts, or executes directly in headless mode.
    fn transition(
        &self,
        service: Arc<Profiles>,
        target: Target,
        edit: Option<ProfileEdit>,
        reload: bool,
        stop: bool,
    ) -> Result<Value> {
        let _operation = service.operation()?;
        Ok(serde_json::to_value(
            service.transition(&target, edit, reload, stop)?,
        )?)
    }
}

struct Session {
    agent: String,
    allow_all: bool,
}

/// Executes agent requests against the data and the runner.
pub struct Host {
    /// Shared profile service.
    pub profiles: Arc<Profiles>,
    pub(super) ui: Arc<dyn AgentUi>,
    sessions: Mutex<HashMap<String, Session>>,
    runtime: OnceLock<tokio::runtime::Runtime>,
}

impl Host {
    /// Creates the host.
    pub fn new(
        store: Store,
        manager: RunManager,
        settings: Arc<RwLock<Settings>>,
        ui: Arc<dyn AgentUi>,
    ) -> Arc<Self> {
        Self::with_profiles(Profiles::isolated(store, manager, settings), ui)
    }

    /// Starts the stable agent host for a replaceable profile context.
    pub fn with_profiles(profiles: Arc<Profiles>, ui: Arc<dyn AgentUi>) -> Arc<Self> {
        Arc::new(Self {
            profiles,
            ui,
            sessions: Mutex::new(HashMap::new()),
            runtime: OnceLock::new(),
        })
    }

    /// Names of the connected agents.
    pub fn agents(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .sessions
            .lock()
            .unwrap()
            .values()
            .map(|s| s.agent.clone())
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// Handles a session or call connection whose first message was `hello`.
    pub fn serve(self: &Arc<Self>, hello: Hello, reader: BufReader<File>) {
        if !hello.accepted() {
            let protocol = hello.protocol().unwrap_or_default();
            let mut file = reader.into_inner();
            let _ = write_reply(
                &mut file,
                &Reply::Refused {
                    error: mismatch_error(protocol),
                },
            );
            return;
        }
        match hello {
            Hello::Activate => {}
            Hello::Stream {
                session, resume, ..
            } => {
                let runtime = self.runtime.get_or_init(|| {
                    tokio::runtime::Builder::new_multi_thread()
                        .worker_threads(2)
                        .enable_all()
                        .build()
                        .expect("cannot start MCP runtime")
                });
                if let Err(e) = runtime.block_on(crate::mcp::server::serve(
                    self.clone(),
                    session,
                    resume,
                    reader,
                )) {
                    log::debug!("MCP stream closed: {e:#}");
                }
            }
            Hello::Session { session, agent, .. } => self.session(session, agent, reader),
            Hello::Call {
                session,
                tool,
                args,
                progress,
                ..
            } => {
                let mut file = reader.into_inner();
                let reply = self.call(&session, &tool, args, progress, &mut file);
                let _ = write_reply(&mut file, &reply);
            }
            Hello::Cli { command, .. } => {
                let mut file = reader.into_inner();
                let result =
                    super::cli::execute(self, &command, &mut |reply| write_reply(&mut file, reply));
                let reply = match result {
                    Ok(value) => Reply::Result { value },
                    Err(e) => Reply::Error {
                        message: format!("{e:#}"),
                    },
                };
                let _ = write_reply(&mut file, &reply);
            }
        }
    }

    fn session(&self, id: String, agent: String, mut reader: BufReader<File>) {
        self.register_session(id.clone(), agent);
        if write_reply(
            reader.get_mut(),
            &Reply::Welcome {
                protocol: PROTOCOL_VERSION,
            },
        )
        .is_ok()
        {
            let mut sink = String::new();
            while matches!(reader.read_line(&mut sink), Ok(n) if n > 0) {
                sink.clear();
            }
        }
        self.unregister_session(&id);
    }

    /// Registers a legacy pipe session for access control and agent chips.
    pub fn register_session(&self, id: String, agent: String) {
        self.sessions.lock().unwrap().insert(
            id,
            Session {
                agent,
                allow_all: false,
            },
        );
        self.ui.agents_changed(self.agents());
    }

    /// Registers the handshake name without clearing grants already given on this stream.
    pub(crate) fn initialize_session(&self, id: &str, agent: String) {
        {
            let mut sessions = self.sessions.lock().unwrap();
            match sessions.entry(id.to_owned()) {
                std::collections::hash_map::Entry::Occupied(mut entry) => {
                    if entry.get().agent == agent {
                        return;
                    }
                    entry.get_mut().agent = agent;
                }
                std::collections::hash_map::Entry::Vacant(entry) => {
                    entry.insert(Session {
                        agent,
                        allow_all: false,
                    });
                }
            }
        }
        self.ui.agents_changed(self.agents());
    }

    /// Registers a stream session that skipped `initialize` (MCP 2026-07-28 and later
    /// carry client info per request), keeping any grants an existing session holds.
    pub(crate) fn ensure_session(&self, id: &str, agent: impl FnOnce() -> String) {
        {
            let mut sessions = self.sessions.lock().unwrap();
            if sessions.contains_key(id) {
                return;
            }
            sessions.insert(
                id.to_string(),
                Session {
                    agent: agent(),
                    allow_all: false,
                },
            );
        }
        self.ui.agents_changed(self.agents());
    }

    /// Removes the connection's grants when the agent disconnects.
    pub fn unregister_session(&self, id: &str) {
        self.sessions.lock().unwrap().remove(id);
        self.ui.agents_changed(self.agents());
    }

    fn call(
        &self,
        session: &str,
        tool: &str,
        args: Value,
        progress: bool,
        out: &mut File,
    ) -> Reply {
        match self.call_inner(session, tool, args, progress, out) {
            Ok(value) => Reply::Result { value },
            Err(e) => Reply::Error {
                message: format!("{e:#}"),
            },
        }
    }

    fn call_inner(
        &self,
        session: &str,
        tool: &str,
        args: Value,
        progress: bool,
        out: &mut File,
    ) -> Result<Value> {
        self.execute_call(session, tool, args, &mut |count, lines| {
            if progress {
                let _ = write_reply(
                    out,
                    &Reply::Progress {
                        progress: count,
                        lines,
                    },
                );
            }
        })
    }

    /// Shared access, confirmation, and execution path for all pipe protocols.
    pub fn execute_call(
        &self,
        session: &str,
        tool: &str,
        args: Value,
        emit: &mut dyn FnMut(u64, Vec<String>),
    ) -> Result<Value> {
        let access = self.profiles.current().settings.read().unwrap().mcp_access;
        if access == McpAccess::Off {
            bail!("MCP access is turned off in RunBay");
        }
        let def = catalog::find(tool).with_context(|| format!("unknown tool \"{tool}\""))?;
        let (agent, allow_all) = {
            let sessions = self.sessions.lock().unwrap();
            let s = sessions
                .get(session)
                .context("unknown session; reconnect the MCP server")?;
            (s.agent.clone(), s.allow_all)
        };
        if tool == "help" {
            return crate::mcp::help::get(args.get("topic").and_then(Value::as_str));
        }
        let management = tools::is_profile_tool(tool);
        let id = args
            .get("profile_id")
            .map(|id| id.as_str().context("profile_id must be a string"))
            .transpose()?;
        let target = if tool == "reload_profile" {
            Some(self.profiles.capture(id)?)
        } else if management {
            tools::management_target(tool, &args)?
                .map(|id| self.profiles.capture(Some(id)))
                .transpose()?
        } else {
            Some(self.profiles.capture(id)?)
        };
        let removal = if tool == "delete_profile" {
            let _operation = self.profiles.operation()?;
            Some(self.profiles.removal(
                target.as_ref().unwrap(),
                args["delete_folder"].as_bool().unwrap_or(false),
            )?)
        } else {
            None
        };
        let always = matches!(tool, "delete_app" | "delete_profile");
        let needs_confirmation =
            always || (!def.read_only && access == McpAccess::AskFirst && !allow_all);
        if needs_confirmation {
            let operation = if let Some((profile, deletion)) = &removal {
                if deletion.is_some() {
                    format!(
                        "Remove profile \"{}\" ({}) and permanently delete {} and every file inside it, including .git. This cannot be undone.",
                        profile.name,
                        profile.id,
                        profile.folder.display()
                    )
                } else {
                    format!(
                        "Unregister profile \"{}\" ({}) at {}",
                        profile.name,
                        profile.id,
                        profile.folder.display()
                    )
                }
            } else if management {
                tools::describe_profile(tool, &args, &self.profiles, target.as_ref())?
            } else {
                let _operation = self.profiles.operation()?;
                let target = target.as_ref().unwrap();
                let runtime = self.profiles.resolve(target)?;
                let tool_host = ToolHost {
                    host: self,
                    runtime,
                };
                let details = tools::describe(&tool_host, tool, &args);
                let profile = self.profiles.get(&target.id)?.profile;
                format!("{details} · Profile \"{}\" ({})", profile.name, profile.id)
            };
            let decision = self.ui.confirm(ConfirmRequest {
                agent: agent.clone(),
                operation: operation.clone(),
                single_only: always,
                target: target.clone(),
            });
            match decision {
                Decision::Allow => {}
                Decision::AllowAll => {
                    if !always && let Some(s) = self.sessions.lock().unwrap().get_mut(session) {
                        s.allow_all = true;
                    }
                }
                Decision::Deny => {
                    bail!("The user denied the request in RunBay: {operation}")
                }
            }
        }
        if self.profiles.current().settings.read().unwrap().mcp_access == McpAccess::Off {
            bail!("MCP access is turned off in RunBay");
        }
        if management {
            return tools::execute_profile(
                self,
                &agent,
                tool,
                &args,
                target,
                removal.and_then(|(_, identity)| identity),
            );
        }
        let gate = self.profiles.operation()?;
        let target = target.unwrap();
        if matches!(tool, "run_action" | "run_once" | "run_pipeline")
            && !self.profiles.get(&target.id)?.active
        {
            bail!(
                "Profile \"{}\" is inactive. Activate it explicitly with activate_profile before running actions.",
                target.id
            );
        }
        let runtime = self.profiles.resolve(&target)?;
        let tool_host = ToolHost {
            host: self,
            runtime,
        };
        let mut value = tools::execute(&tool_host, &agent, tool, &args, emit, gate)?;
        if let Some(object) = value.as_object_mut() {
            object.insert("profile_id".into(), Value::String(target.id));
        }
        Ok(value)
    }

    /// Reverses an agent change in the current context.
    pub fn undo(&self, undo: Undo) -> Result<()> {
        let _operation = self.profiles.operation()?;
        let runtime = self.profiles.current();
        let undo = match undo {
            Undo::Scoped { target, change } => {
                anyhow::ensure!(
                    runtime.target == target && self.profiles.is_current(&target),
                    "The change belongs to a previous profile context."
                );
                *change
            }
            _ => undo,
        };
        ToolHost {
            host: self,
            runtime,
        }
        .undo(undo)
    }
}

/// Context-pinned view of the host for the existing app and run tools.
pub(super) struct ToolHost<'a> {
    host: &'a Host,
    runtime: Runtime,
}

impl std::ops::Deref for ToolHost<'_> {
    type Target = Runtime;

    fn deref(&self) -> &Runtime {
        &self.runtime
    }
}

impl ToolHost<'_> {
    /// Reports an agent change to the GUI.
    pub(super) fn changed(&self, agent: &str, description: String, undo: Undo) {
        self.host.ui.profile_changed(
            &self.target,
            agent,
            description,
            Some(Undo::Scoped {
                target: self.target.clone(),
                change: Box::new(undo),
            }),
        );
    }

    /// Reports an agent operation without offering Undo.
    pub(super) fn announce(&self, agent: &str, description: String) {
        self.host
            .ui
            .profile_changed(&self.target, agent, description, None);
    }

    /// Captures the files of an app (without history).
    pub(super) fn snapshot(&self, app_id: &str) -> Result<AppSnapshot> {
        let dir = self.store.app_dir(app_id);
        let mut files = Vec::new();
        for entry in fs::read_dir(&dir)?.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            if path.is_file() {
                files.push((PathBuf::from(&name), fs::read(&path)?));
            } else if name == "actions" {
                for script in fs::read_dir(&path)?.flatten() {
                    let relative = PathBuf::from("actions").join(script.file_name());
                    if script.path().is_file() {
                        files.push((relative, fs::read(script.path())?));
                        continue;
                    }
                    // The inline step scripts of a pipeline.
                    for step in fs::read_dir(script.path())?.flatten() {
                        if step.path().is_file() {
                            files.push((relative.join(step.file_name()), fs::read(step.path())?));
                        }
                    }
                }
            }
        }
        Ok(AppSnapshot { files })
    }

    /// Reverses an agent change.
    fn undo(&self, undo: Undo) -> Result<()> {
        let _mutation = self.store.app_mutation();
        match undo {
            Undo::Scoped { .. } => bail!("Invalid nested Undo."),
            Undo::App {
                app_id,
                before: None,
            } => {
                if !self.manager.active_for_app(&app_id).is_empty() {
                    bail!("stop the app's active runs before undoing its creation");
                }
                self.store.delete_app(&app_id)
            }
            Undo::App {
                app_id,
                before: Some(mut snapshot),
            } => {
                let dir = self.store.app_dir(&app_id);
                self.preserve_single_use_actions(&app_id, &mut snapshot)?;
                let _ = fs::remove_dir_all(dir.join("actions"));
                if let Ok(entries) = fs::read_dir(&dir) {
                    for entry in entries.flatten() {
                        if entry.path().is_file() {
                            let _ = fs::remove_file(entry.path());
                        }
                    }
                }
                for (relative, bytes) in snapshot.files {
                    crate::data::atomic::write_atomic(&dir.join(relative), &bytes)?;
                }
                Ok(())
            }
            Undo::Deleted { app_id, trash } => {
                let dir = self.store.app_dir(&app_id);
                if dir.exists() {
                    bail!("an app with id \"{app_id}\" exists again");
                }
                fs::rename(&trash, &dir).context("cannot restore the app from the trash")
            }
            Undo::Settings(settings) => {
                let before = self.settings.read().unwrap().clone();
                self.save_settings(&before, &settings)
            }
        }
    }

    pub(super) fn save_settings(&self, before: &Settings, settings: &Settings) -> Result<()> {
        self.host
            .profiles
            .save_settings(&self.runtime, before, settings)
    }

    fn preserve_single_use_actions(&self, app_id: &str, snapshot: &mut AppSnapshot) -> Result<()> {
        use crate::data::{AppDef, LoadedApp};

        let Some(index) = snapshot
            .files
            .iter()
            .position(|(path, _)| path == std::path::Path::new("app.json"))
        else {
            return Ok(());
        };
        let mut restored: AppDef = serde_json::from_slice(&snapshot.files[index].1)?;
        let stale: Vec<_> = restored
            .actions
            .items
            .extract_if(.., |action| action.single_use)
            .collect();
        let current = match self.store.load_app(app_id) {
            LoadedApp::Ok(app) => Some(app),
            LoadedApp::Errored { .. } => None,
        };
        let live: Vec<_> = current
            .iter()
            .flat_map(|app| app.actions.items.iter())
            .filter(|a| a.single_use)
            .collect();
        if stale.is_empty() && live.is_empty() {
            return Ok(());
        }
        snapshot.files[index].1 = Vec::new();
        snapshot.files.retain(|(path, _)| {
            !stale.iter().any(|action| {
                action_scripts(action).any(|script| path == std::path::Path::new(script))
            })
        });
        for action in live {
            if restored.action(&action.id).is_some() {
                bail!(
                    "finish the single-use action \"{}\" before undoing",
                    action.name
                );
            }
            for script in action_scripts(action) {
                let path = PathBuf::from(script);
                let bytes = fs::read(self.store.app_dir(app_id).join(&path))?;
                snapshot.files.push((path, bytes));
            }
            restored.actions.items.push(action.clone());
        }
        restored.validate().map_err(anyhow::Error::msg)?;
        let saved = snapshot
            .files
            .iter_mut()
            .find(|(path, _)| path == std::path::Path::new("app.json"))
            .unwrap();
        saved.1 = serde_json::to_vec_pretty(&restored)?;
        Ok(())
    }
}

/// The script of an action and the inline scripts of its pipeline steps.
fn action_scripts(action: &crate::data::ActionDef) -> impl Iterator<Item = &String> {
    action
        .script
        .iter()
        .chain(action.pipeline_steps().filter_map(|s| s.script.as_ref()))
}

fn write_reply(out: &mut File, reply: &Reply) -> Result<()> {
    let mut line = serde_json::to_string(reply)?;
    line.push('\n');
    out.write_all(line.as_bytes())?;
    out.flush()?;
    Ok(())
}
