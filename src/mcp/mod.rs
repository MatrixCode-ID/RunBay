//! Opaque MCP JSON-line bridge with cached discovery and reconnect across GUI updates.

pub mod cache;
pub mod catalog;
pub(crate) mod help;
pub mod server;

use crate::ipc::pipe;
use crate::ipc::pipe::PipeFile as File;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HANDLE_FLAG_INHERIT, HANDLE_FLAGS, SetHandleInformation};
use windows::Win32::System::Console::{
    GetStdHandle, STD_ERROR_HANDLE, STD_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS,
};

pub(crate) const START_TIMEOUT: Duration = Duration::from_secs(10);
const RESTART_ERROR: &str = "RunBay restarted; retry the call";

/// Options used to locate or start the GUI.
#[derive(Debug, Clone)]
pub struct BridgeOptions {
    /// Per-user pipe, isolated for an explicit data directory.
    pub pipe_name: String,
    /// GUI launch arguments, including an explicit data directory when selected.
    pub gui_args: Vec<String>,
}

struct Bridge {
    options: BridgeOptions,
}
impl Bridge {
    fn start_gui(&self, deadline: Instant) -> Result<File> {
        self.options.start_gui(deadline)
    }
}

impl BridgeOptions {
    /// Starts the GUI and connects to it; shared with the command-line interface.
    pub(crate) fn start_gui(&self, deadline: Instant) -> Result<File> {
        let mut exe = std::env::current_exe()?;
        if exe
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("old"))
        {
            let replacement = exe.with_extension("");
            if replacement.is_file() {
                exe = replacement;
            }
        }
        // The GUI must not inherit the stdio of the agent or terminal.
        for std in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            set_not_inheritable(std);
        }
        // Do not keep the folder of the agent or terminal in use.
        let folder = exe.parent().context("RunBay has no folder")?;
        let spawn = |flags| {
            Command::new(&exe)
                .current_dir(folder)
                .args(&self.gui_args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(flags)
                .spawn()
        };
        let base = DETACHED_PROCESS.0 | CREATE_NEW_PROCESS_GROUP.0;
        // Leave the agent's job when allowed, so closing the agent does not close RunBay.
        spawn(base | CREATE_BREAKAWAY_FROM_JOB.0)
            .or_else(|_| spawn(base))
            .context("cannot start RunBay")?;
        while Instant::now() < deadline {
            if let Some(pipe) = pipe::connect(&self.pipe_name, pipe::remaining_ms(deadline))? {
                return Ok(pipe);
            }
            std::thread::sleep(
                deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(150)),
            );
        }
        bail!("RunBay did not start within 10 seconds")
    }
}

fn set_not_inheritable(which: STD_HANDLE) {
    // SAFETY: plain handle queries on this process's standard handles.
    unsafe {
        if let Ok(handle) = GetStdHandle(which)
            && !handle.is_invalid()
        {
            let _ = SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));
        }
    }
}

enum Event {
    Input(String),
    Output(u64, String),
    Closed(u64),
    Eof,
}

fn write_line(out: &mut impl Write, line: &str) -> Result<()> {
    out.write_all(line.as_bytes())?;
    if !line.ends_with('\n') {
        out.write_all(b"\n")?;
    }
    out.flush()?;
    Ok(())
}

fn restart_error(out: &mut impl Write, id: Value) -> Result<()> {
    write_line(
        out,
        &json!({"jsonrpc":"2.0", "id":id, "error":{"code":-32000,"message":RESTART_ERROR}})
            .to_string(),
    )
}

fn open_stream(
    bridge: &Bridge,
    session: &str,
    resume: bool,
    generation: u64,
    init: Option<&Value>,
    initialized: Option<&str>,
    tx: &mpsc::Sender<Event>,
) -> Result<File> {
    let deadline = Instant::now() + START_TIMEOUT;
    // Give the replacement process time to bind before starting another GUI.
    if resume {
        std::thread::sleep(Duration::from_millis(250));
    }
    // A bound pipe can be busy while the host is still starting. Give it the
    // same deadline as launching a host and replaying initialization.
    let mut file = match pipe::connect(&bridge.options.pipe_name, pipe::remaining_ms(deadline))? {
        Some(file) => file,
        None => bridge.start_gui(deadline)?,
    };
    file.set_deadline(Some(deadline));
    write_line(
        &mut file,
        &json!({"type":"stream", "protocol":2, "session":session,"resume":resume}).to_string(),
    )?;
    // Replayed initialization must complete before forwarding new requests.
    let mut reader = BufReader::new(file.try_clone()?);
    if let Some(init) = init {
        let mut replay = init.clone();
        replay["id"] = json!(format!("runbay-replay-{session}"));
        write_line(&mut file, &replay.to_string())?;
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            bail!("RunBay closed during initialization");
        }
        let response: Value = serde_json::from_str(&line)?;
        if response["jsonrpc"] != "2.0"
            || response["id"] != replay["id"]
            || response.get("error").is_some()
            || !response["result"]["protocolVersion"].is_string()
            || !response["result"]["serverInfo"].is_object()
        {
            bail!("RunBay initialization failed: {response}");
        }
        if let Some(initialized) = initialized {
            write_line(&mut file, initialized)?;
        }
    }
    file.set_deadline(None);
    reader.get_mut().set_deadline(None);
    let tx = tx.clone();
    std::thread::spawn(move || {
        loop {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(n) if n > 0 => {
                    if tx.send(Event::Output(generation, line)).is_err() {
                        return;
                    }
                }
                _ => break,
            }
        }
        let _ = tx.send(Event::Closed(generation));
    });
    Ok(file)
}

/// Pumps opaque MCP messages until the client closes stdin.
pub fn run_bridge(options: BridgeOptions) -> Result<()> {
    let isolated = options
        .gui_args
        .windows(2)
        .find(|w| w[0] == "--data-dir")
        .map(|w| PathBuf::from(&w[1]));
    let roots = match isolated {
        Some(root) => vec![root],
        None => crate::data::profiles::Profiles::runtime_root()
            .into_iter()
            .chain([crate::data::Store::configured_root()])
            .collect(),
    };
    // Cached discovery is an optimization; the live GUI remains authoritative.
    let cached = roots.into_iter().find_map(|root| {
        crate::data::atomic::read_json::<Value>(&root.join("meta/mcp-cache.json"))
            .ok()
            .filter(|v| {
                v["serverInfo"].is_object()
                    && v["tools"].is_array()
                    && v["capabilities"].is_object()
            })
    });
    let bridge = Bridge { options };
    let session = format!(
        "{}-{}",
        std::process::id(),
        chrono::Local::now()
            .timestamp_nanos_opt()
            .unwrap_or_default()
    );
    let (tx, rx) = mpsc::channel();
    let input_tx = tx.clone();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            match line {
                Ok(line) => {
                    if input_tx.send(Event::Input(line)).is_err() {
                        return;
                    }
                }
                Err(_) => break,
            }
        }
        let _ = input_tx.send(Event::Eof);
    });
    let mut out = std::io::stdout().lock();
    let mut connection: Option<File> = None;
    let mut generation = 0;
    let mut ever_connected = false;
    let mut init = None;
    let mut initialized: Option<String> = None;
    let mut pending: HashMap<String, Value> = HashMap::new();
    while let Ok(event) = rx.recv() {
        match event {
            Event::Eof => break,
            Event::Closed(g) if g == generation => {
                drop(connection.take());
                for (_, id) in pending.drain() {
                    restart_error(&mut out, id)?;
                }
                generation += 1;
                connection = open_stream(
                    &bridge,
                    &session,
                    true,
                    generation,
                    init.as_ref(),
                    initialized.as_deref(),
                    &tx,
                )
                .ok();
                if connection.is_none() {
                    // Lines queued during the failed reconnect belong to that attempt.
                    for held in rx.try_iter() {
                        match held {
                            Event::Input(line) => {
                                if let Ok(envelope) = serde_json::from_str::<Value>(&line)
                                    && envelope.get("method").is_some()
                                    && let Some(id) = envelope.get("id")
                                {
                                    restart_error(&mut out, id.clone())?;
                                }
                            }
                            Event::Eof => return Ok(()),
                            _ => {}
                        }
                    }
                }
            }
            Event::Output(g, line) if g == generation => {
                if let Ok(envelope) = serde_json::from_str::<Value>(&line)
                    && envelope.get("method").is_none()
                    && let Some(id) = envelope.get("id")
                {
                    pending.remove(&id.to_string());
                }
                write_line(&mut out, &line)?;
            }
            Event::Input(line) => {
                let envelope: Value =
                    serde_json::from_str(&line).context("invalid MCP JSON line")?;
                let method = envelope["method"].as_str().unwrap_or_default();
                let id = envelope.get("id").cloned();
                if method == "initialize" {
                    init = Some(envelope.clone());
                    let version = envelope["params"]["protocolVersion"]
                        .as_str()
                        .unwrap_or_default();
                    if connection.is_none()
                        && !ever_connected
                        && ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"]
                            .contains(&version)
                        && let Some(cache) = &cached
                    {
                        write_line(&mut out, &json!({"jsonrpc":"2.0", "id":id,"result":{
                            "protocolVersion":version,"serverInfo":cache["serverInfo"],
                            "instructions":cache["instructions"],"capabilities":cache["capabilities"]}}).to_string())?;
                        continue;
                    }
                }
                if method == "notifications/initialized" {
                    initialized = Some(line.clone());
                    if connection.is_none() && !ever_connected && cached.is_some() {
                        continue;
                    }
                }
                if method == "tools/list"
                    && connection.is_none()
                    && !ever_connected
                    && let Some(cache) = &cached
                {
                    write_line(
                        &mut out,
                        &json!({"jsonrpc":"2.0","id":id,"result":{"tools":cache["tools"]}})
                            .to_string(),
                    )?;
                    continue;
                }
                if connection.is_none() {
                    generation += 1;
                    // A first initialize is forwarded unchanged; cached/reconnected sessions replay it.
                    match open_stream(
                        &bridge,
                        &session,
                        ever_connected,
                        generation,
                        if method == "initialize" {
                            None
                        } else {
                            init.as_ref()
                        },
                        initialized.as_deref(),
                        &tx,
                    ) {
                        Ok(file) => {
                            connection = Some(file);
                            ever_connected = true;
                        }
                        Err(_) => {
                            if let Some(id) = id {
                                restart_error(&mut out, id)?;
                            }
                            continue;
                        }
                    }
                }
                if !method.is_empty()
                    && let Some(id) = &id
                {
                    pending.insert(id.to_string(), id.clone());
                }
                if write_line(connection.as_mut().unwrap(), &line).is_err() {
                    connection = None;
                    for (_, id) in pending.drain() {
                        restart_error(&mut out, id)?;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Arguments for starting the GUI from the bridge: `--autostart` (last mode and position)
/// plus the development data folder when one is used.
pub fn gui_args(custom_data_dir: Option<&PathBuf>) -> Vec<String> {
    let mut args = vec!["--autostart".to_string()];
    if let Some(dir) = custom_data_dir {
        args.push("--data-dir".into());
        args.push(dir.to_string_lossy().into_owned());
    }
    args
}
