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
}

struct Session {
    agent: String,
    allow_all: bool,
}

/// Executes agent requests against the data and the runner.
pub struct Host {
    /// The data folder.
    pub store: Store,
    /// The run manager.
    pub manager: RunManager,
    /// Settings shared with the window.
    pub settings: Arc<RwLock<Settings>>,
    ui: Arc<dyn AgentUi>,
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
        Arc::new(Self {
            store,
            manager,
            settings,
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
        let access = self.settings.read().unwrap().mcp_access;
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
        let always = tool == "delete_app";
        let needs_confirmation =
            always || (!def.read_only && access == McpAccess::AskFirst && !allow_all);
        if needs_confirmation {
            let operation = tools::describe(self, tool, &args);
            let decision = self.ui.confirm(ConfirmRequest {
                agent: agent.clone(),
                operation: operation.clone(),
                single_only: always,
            });
            match decision {
                Decision::Allow => {}
                Decision::AllowAll => {
                    if let Some(s) = self.sessions.lock().unwrap().get_mut(session) {
                        s.allow_all = true;
                    }
                }
                Decision::Deny => {
                    bail!("The user denied the request in RunBay: {operation}")
                }
            }
        }
        tools::execute(self, &agent, tool, &args, emit)
    }

    /// Reports an agent change to the GUI.
    pub(super) fn changed(&self, agent: &str, description: String, undo: Undo) {
        self.ui.changed(agent, description, Some(undo));
    }

    /// Reports an agent operation without offering Undo.
    pub(super) fn announce(&self, agent: &str, description: String) {
        self.ui.changed(agent, description, None);
    }

    /// Captures the files of an app (without history).
    pub fn snapshot(&self, app_id: &str) -> Result<AppSnapshot> {
        let dir = self.store.app_dir(app_id);
        let mut files = Vec::new();
        for entry in fs::read_dir(&dir)?.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            if path.is_file() {
                files.push((PathBuf::from(&name), fs::read(&path)?));
            } else if name == "actions" {
                for script in fs::read_dir(&path)?.flatten() {
                    if script.path().is_file() {
                        files.push((
                            PathBuf::from("actions").join(script.file_name()),
                            fs::read(script.path())?,
                        ));
                    }
                }
            }
        }
        Ok(AppSnapshot { files })
    }

    /// Reverses an agent change.
    pub fn undo(&self, undo: Undo) -> Result<()> {
        let _mutation = self.store.app_mutation();
        match undo {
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
                self.store.save_settings(&settings)?;
                *self.settings.write().unwrap() = *settings;
                Ok(())
            }
        }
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
                action
                    .script
                    .as_deref()
                    .is_some_and(|script| path == std::path::Path::new(script))
            })
        });
        for action in live {
            if restored.action(&action.id).is_some() {
                bail!(
                    "finish the single-use action \"{}\" before undoing",
                    action.name
                );
            }
            if let Some(script) = &action.script {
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

fn write_reply(out: &mut File, reply: &Reply) -> Result<()> {
    let mut line = serde_json::to_string(reply)?;
    line.push('\n');
    out.write_all(line.as_bytes())?;
    out.flush()?;
    Ok(())
}
