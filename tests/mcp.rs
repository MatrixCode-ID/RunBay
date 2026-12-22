//! MCP integration test: a headless RunBay instance with a temporary data folder, driven
//! through `runbay.exe --mcp` over stdio.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const EXE: &str = env!("CARGO_BIN_EXE_runbay");
/// How long a raw pipe client waits for a free pipe instance. The host opens
/// the next instance only after it accepted the previous client, which can take
/// longer than a fraction of a second on a loaded machine.
const CONNECT_WAIT_MS: u32 = 10_000;

struct Instance {
    child: Child,
}

impl Instance {
    /// Starts a headless instance on `data` with the given MCP access.
    fn start(data: &Path, access: &str) -> Self {
        std::fs::create_dir_all(data.join("meta")).unwrap();
        std::fs::write(
            data.join("meta").join("settings.json"),
            json!({ "mcpAccess": access }).to_string(),
        )
        .unwrap();
        let child = Command::new(EXE)
            .args(["--headless", "--data-dir"])
            .arg(data)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let name = runbay::ipc::pipe::pipe_name(Some(data)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if runbay::ipc::pipe::connect(&name, 200).unwrap().is_some() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the headless instance did not start"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        Self { child }
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Client {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
    notifications: Vec<Value>,
}

impl Client {
    fn start(data: &Path) -> Self {
        let mut child = Command::new(EXE)
            .args(["--mcp", "--headless", "--data-dir"])
            .arg(data)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            stdout,
            next_id: 1,
            notifications: Vec::new(),
        }
    }

    fn connect(data: &Path) -> Self {
        let mut client = Self::start(data);
        client.initialize("Test Agent");
        client
    }

    fn initialize(&mut self, name: &str) {
        let init = self.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": name, "version": "1.0" }
            }),
        );
        assert_eq!(init["result"]["serverInfo"]["name"], "RunBay", "{init}");
        self.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
    }

    fn send(&mut self, message: Value) {
        let mut line = message.to_string();
        line.push('\n');
        self.stdin.write_all(line.as_bytes()).unwrap();
        self.stdin.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        loop {
            let mut line = String::new();
            assert!(
                self.stdout.read_line(&mut line).unwrap() > 0,
                "the bridge closed stdout"
            );
            let message: Value = serde_json::from_str(&line).unwrap();
            if message["id"] == id {
                return message;
            }
            self.notifications.push(message);
        }
    }

    /// Calls a tool; returns (is_error, structured result or error text).
    fn call(&mut self, tool: &str, args: Value) -> (bool, Value) {
        self.call_with_meta(tool, args, None)
    }

    fn call_with_meta(&mut self, tool: &str, args: Value, meta: Option<Value>) -> (bool, Value) {
        let mut params = json!({ "name": tool, "arguments": args });
        if let Some(meta) = meta {
            params["_meta"] = meta;
        }
        let response = self.request("tools/call", params);
        let result = &response["result"];
        assert!(result.is_object(), "no result: {response}");
        let is_error = result["isError"].as_bool().unwrap_or(false);
        if is_error {
            (true, result["content"][0]["text"].clone())
        } else {
            (false, result["structuredContent"].clone())
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn agent_can_manage_and_run_apps() {
    let dir = tempfile::tempdir().unwrap();
    let data = std::path::absolute(dir.path().join("data")).unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let _instance = Instance::start(&data, "unrestricted");
    let mut client = Client::connect(&data);

    let tools = client.request("tools/list", json!({}));
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"run_action") && names.contains(&"update_settings"));

    let (err, created) = client.call(
        "create_app",
        json!({ "name": "Agent App", "working_directory": work.to_string_lossy() }),
    );
    assert!(!err, "{created}");
    let app_id = created["app"]["id"].as_str().unwrap().to_string();

    let (err, updated) = client.call(
        "set_action",
        json!({ "app_id": app_id, "action_id": "build", "icon": "rocket_launch" }),
    );
    assert!(!err, "{updated}");
    assert_eq!(updated["action"]["icon"], "rocket_launch");
    let (err, loaded) = client.call("get_app", json!({ "app_id": app_id }));
    assert!(!err, "{loaded}");
    assert_eq!(loaded["actions"][0]["icon"], "rocket_launch");
    let (err, _) = client.call(
        "set_action",
        json!({ "app_id": app_id, "action_id": "build", "icon": "unknown_symbol" }),
    );
    assert!(err);
    let (err, reset) = client.call(
        "set_action",
        json!({ "app_id": app_id, "action_id": "build", "icon": null }),
    );
    assert!(!err, "{reset}");
    assert!(reset["action"]["icon"].is_null());

    let (err, _) = client.call(
        "set_action",
        json!({ "app_id": app_id, "action_id": "build",
                "script": "Write-Output 'agent build'\nWrite-Output \"by $env:RUNBAY_ACTION_ID\"" }),
    );
    assert!(!err);
    let (err, _) = client.call(
        "set_action",
        json!({ "app_id": app_id, "action_id": "run", "script": "1..3 | % { Write-Output \"line $_\"; Start-Sleep -Milliseconds 300 }" }),
    );
    assert!(!err);

    // A build with wait=true returns status, exit code, and the tail.
    let (err, result) = client.call(
        "run_action",
        json!({ "app_id": app_id, "action_id": "build", "wait": true }),
    );
    assert!(!err, "{result}");
    assert_eq!(result["status"], "success");
    assert_eq!(result["exit_code"], 0);
    let tail: Vec<&str> = result["tail"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(
        tail.contains(&"agent build") && tail.contains(&"by build"),
        "{tail:?}"
    );

    // An asynchronous run: start, then read its output and wait for it with progress.
    let (err, started) = client.call(
        "run_action",
        json!({ "app_id": app_id, "action_id": "run" }),
    );
    assert!(!err, "{started}");
    let run_id = started["run_id"].as_str().unwrap().to_string();

    // While it runs, the ask rule needs if_running.
    let (err, text) = client.call(
        "run_action",
        json!({ "app_id": app_id, "action_id": "build" }),
    );
    assert!(
        err && text.as_str().unwrap().contains("app is running"),
        "{text}"
    );

    let (err, waited) = client.call_with_meta(
        "wait_run",
        json!({ "run_id": run_id, "timeout_seconds": 30 }),
        Some(json!({ "progressToken": "p1" })),
    );
    assert!(!err, "{waited}");
    assert_eq!(waited["status"], "success");
    assert!(
        client
            .notifications
            .iter()
            .any(|n| n["method"] == "notifications/progress"),
        "no progress notifications"
    );

    let (err, output) = client.call("read_output", json!({ "run_id": run_id, "tail": 2 }));
    assert!(!err);
    assert_eq!(output["lines"], json!(["line 2", "line 3"]));

    let (err, run) = client.call("get_run", json!({ "run_id": run_id }));
    assert!(!err);
    assert_eq!(run["source"], "mcp");
    assert_eq!(run["agent"], "Test Agent");

    let (err, runs) = client.call("list_runs", json!({ "app_id": app_id, "source": "mcp" }));
    assert!(!err);
    assert_eq!(runs["runs"].as_array().unwrap().len(), 2);

    let (err, apps) = client.call("list_apps", json!({}));
    assert!(!err);
    assert_eq!(apps["apps"][0]["last_status"], "success");

    let (err, app) = client.call("get_app", json!({ "app_id": app_id }));
    assert!(!err);
    assert!(
        app["scripts"]["build"]
            .as_str()
            .unwrap()
            .contains("agent build")
    );

    // Settings: MCP access cannot be changed by an agent.
    let (err, text) = client.call("update_settings", json!({ "mcp_access": "off" }));
    assert!(err && text.as_str().unwrap().contains("only be changed in RunBay"));
    let (err, settings) = client.call("update_settings", json!({ "output_line_limit": 5000 }));
    assert!(!err);
    assert_eq!(settings["outputLineLimit"], 5000);

    let (err, settings) = client.call(
        "update_settings",
        json!({ "theme": "light", "console_theme": "dark" }),
    );
    assert!(!err);
    assert_eq!(settings["theme"], "light");
    assert_eq!(settings["consoleTheme"], "dark");
    let (err, settings) = client.call("get_settings", json!({}));
    assert!(!err);
    assert_eq!(settings["consoleTheme"], "dark");
    let (err, _) = client.call("update_settings", json!({ "console_theme": "system" }));
    assert!(err);
    let (err, settings) = client.call("update_settings", json!({ "console_theme": "follow" }));
    assert!(!err);
    assert_eq!(settings["consoleTheme"], "follow");
    assert_eq!(settings["theme"], "light");
    assert_eq!(settings["taskbarFull"], true);
    assert_eq!(settings["taskbarCompact"], true);
    let (err, settings) = client.call(
        "update_settings",
        json!({ "taskbar_full": false, "taskbar_compact": false }),
    );
    assert!(!err);
    assert_eq!(settings["taskbarFull"], false);
    assert_eq!(settings["taskbarCompact"], false);
    assert_eq!(settings["startMinimized"], false);
    let (err, settings) = client.call("update_settings", json!({ "start_minimized": true }));
    assert!(!err);
    assert_eq!(settings["startMinimized"], true);
    assert_eq!(settings["autostart"], false);

    // History on disk records the agent.
    let index = std::fs::read_to_string(
        data.join("apps")
            .join(&app_id)
            .join("history")
            .join("index.jsonl"),
    )
    .unwrap();
    assert!(index.contains("\"source\":\"mcp\"") && index.contains("\"agent\":\"Test Agent\""));
}

#[test]
fn descriptions_preserve_omitted_values_and_clear_explicitly() {
    let dir = tempfile::tempdir().unwrap();
    let data = std::path::absolute(dir.path().join("data")).unwrap();
    let _instance = Instance::start(&data, "unrestricted");
    let mut client = Client::connect(&data);
    let description = "First line.\n  Second line.";
    let (error, _) = client.call("create_app", json!({"name":"Invalid","description":7}));
    assert!(error);
    let (error, result) = client.call(
        "create_app",
        json!({"name":"Example","description":description}),
    );
    assert!(!error, "{result}");
    assert_eq!(result["app"]["description"], description);

    let (error, _) = client.call("update_app", json!({"app_id":"example","name":"Renamed"}));
    assert!(!error);
    for args in [
        json!({"app_id":"example","type":"folder","path":"/Checks"}),
        json!({"app_id":"example","type":"separator","path":"/Checks"}),
        json!({"app_id":"example","action_id":"build","description":description,"path":"/Checks"}),
        json!({"app_id":"example","action_id":"build","name":"Compile","path":"/"}),
    ] {
        let (error, result) = client.call("set_action", args);
        assert!(!error, "{result}");
    }
    let (_, list) = client.call("list_apps", json!({}));
    assert_eq!(list["apps"].as_array().unwrap().len(), 1);
    assert_eq!(list["apps"][0]["description"], description);
    assert_eq!(list["apps"][0]["actions"][0]["description"], description);
    let (_, app) = client.call("get_app", json!({"app_id":"example"}));
    assert_eq!(app["description"], description);
    let entries = app["actions"].as_array().unwrap();
    assert!(entries.iter().any(|entry| entry["type"] == "folder"));
    assert!(entries.iter().any(|entry| entry["type"] == "separator"));
    for invalid in [
        json!({"app_id":"example","action_id":"build","description":false}),
        json!({"app_id":"example","type":"separator","path":"/","description":"No"}),
    ] {
        assert!(client.call("set_action", invalid).0);
    }
    assert!(
        client
            .call("update_app", json!({"app_id":"example","description":{}}))
            .0
    );
    assert!(
        !client
            .call("update_app", json!({"app_id":"example","description":null}))
            .0
    );
    assert!(
        !client
            .call(
                "set_action",
                json!({"app_id":"example","action_id":"build","description":"  \n "})
            )
            .0
    );
    let (_, app) = client.call("get_app", json!({"app_id":"example"}));
    assert!(app.get("description").is_none());
    assert!(
        app["actions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry.get("description").is_none())
    );
}

#[test]
fn access_off_refuses_every_tool() {
    let dir = tempfile::tempdir().unwrap();
    let data = std::path::absolute(dir.path().join("data")).unwrap();
    let _instance = Instance::start(&data, "off");
    let mut client = Client::connect(&data);
    let (err, text) = client.call("list_apps", json!({}));
    assert!(err);
    assert_eq!(text, "MCP access is turned off in RunBay");
}

#[test]
fn agents_can_remove_and_restore_standard_actions() {
    let dir = tempfile::tempdir().unwrap();
    let data = std::path::absolute(dir.path().join("data")).unwrap();
    let _instance = Instance::start(&data, "unrestricted");
    let mut client = Client::connect(&data);
    let (err, created) = client.call("create_app", json!({"name": "Flexible App"}));
    assert!(!err, "{created}");
    let id = created["app"]["id"].as_str().unwrap();
    for action in ["build", "run", "build-run"] {
        let (err, value) = client.call("delete_action", json!({"app_id": id, "action_id": action}));
        assert!(!err, "{value}");
    }
    let (err, empty) = client.call("get_app", json!({"app_id": id}));
    assert!(!err, "{empty}");
    assert_eq!(empty["actions"], json!([]));
    let (err, build) = client.call(
        "set_action",
        json!({"app_id": id, "kind": "build", "script": "Write-Output 'restored'"}),
    );
    assert!(!err, "{build}");
    assert_eq!(build["action"]["kind"], "build");
    let (err, _) = client.call(
        "set_action",
        json!({"app_id": id, "action_id": "another-build", "kind": "build"}),
    );
    assert!(err);
    let (err, _) = client.call(
        "set_action",
        json!({"app_id": id, "action_id": "build", "kind": "run"}),
    );
    assert!(err);
    let (err, run) = client.call(
        "set_action",
        json!({"app_id": id, "action_id": "run", "script": "Start-Sleep -Seconds 30"}),
    );
    assert!(!err, "{run}");
    assert_eq!(run["action"]["kind"], "run");
    let (err, started) = client.call("run_action", json!({"app_id": id, "action_id": "run"}));
    assert!(!err, "{started}");
    let run_id = started["run_id"].as_str().unwrap();
    let (err, blocked) = client.call("delete_action", json!({"app_id": id, "action_id": "run"}));
    assert!(
        err && blocked.as_str().unwrap().contains("stop the action"),
        "{blocked}"
    );
    let (err, _) = client.call("stop_run", json!({"run_id": run_id}));
    assert!(!err);
    let (err, _) = client.call("wait_run", json!({"run_id": run_id, "timeout_seconds": 10}));
    assert!(!err);
    let (err, _) = client.call("delete_action", json!({"app_id": id, "action_id": "run"}));
    assert!(!err);
    let (err, composite) = client.call("set_action", json!({"app_id": id, "kind": "buildRun"}));
    assert!(!err, "{composite}");
    let (err, missing) = client.call(
        "run_action",
        json!({"app_id": id, "action_id": "build-run"}),
    );
    assert!(
        err && missing.as_str().unwrap().contains("no run action"),
        "{missing}"
    );
    let (err, folder) = client.call("set_action", json!({"app_id": id, "action_id": "open-dist", "name": "Open dist folder", "icon": "folder_open", "script": "Write-Output 'folder'"}));
    assert!(!err, "{folder}");
    assert_eq!(folder["action"]["icon"], "folder_open");

    // A custom image lives next to the scripts and replaces the symbol.
    let logo = data.join("logo.svg");
    std::fs::write(&logo, "<svg xmlns=\"http://www.w3.org/2000/svg\"/>").unwrap();
    let (err, icon) = client.call(
        "set_action_icon",
        json!({"app_id": id, "action_id": "open-dist", "path": logo}),
    );
    assert!(!err, "{icon}");
    assert_eq!(icon["iconFile"], "actions/open-dist.icon.svg");
    let icon_path = data
        .join("apps")
        .join(id)
        .join("actions/open-dist.icon.svg");
    assert!(icon_path.exists());
    let (err, bad) = client.call(
        "set_action_icon",
        json!({"app_id": id, "action_id": "open-dist", "path": data.join("logo.txt")}),
    );
    assert!(err, "{bad}");
    let (err, _) = client.call(
        "delete_action",
        json!({"app_id": id, "action_id": "open-dist"}),
    );
    assert!(!err);
    assert!(!icon_path.exists());

    let (err, completed) = client.call(
        "run_action",
        json!({"app_id": id, "action_id": "build", "wait": true}),
    );
    assert!(!err, "{completed}");
    assert_eq!(completed["exit_code"], 0);
    let (err, app) = client.call("get_app", json!({"app_id": id}));
    assert!(!err, "{app}");
    assert!(app["scripts"].get("run").is_none());
}

#[test]
fn ask_first_runs_read_tools_and_asks_for_others() {
    let dir = tempfile::tempdir().unwrap();
    let data = std::path::absolute(dir.path().join("data")).unwrap();
    let _instance = Instance::start(&data, "askFirst");
    let mut client = Client::connect(&data);
    let (err, _) = client.call("list_apps", json!({}));
    assert!(!err);
    // The headless instance cannot show the dialog, so the request is denied.
    let (err, text) = client.call("create_app", json!({ "name": "Nope" }));
    assert!(err);
    assert!(text.as_str().unwrap().contains("denied"), "{text}");
    assert!(!data.join("apps").join("nope").exists());
}

#[test]
fn help_is_discoverable_and_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let data = std::path::absolute(dir.path().join("data")).unwrap();
    let _instance = Instance::start(&data, "askFirst");
    let mut client = Client::connect(&data);
    let before = std::fs::read(data.join("meta/settings.json")).unwrap();
    let (error, overview) = client.call("help", json!({}));
    assert!(!error, "{overview}");
    assert!(
        overview["tools"]
            .as_array()
            .unwrap()
            .contains(&json!("help"))
    );
    for tool in runbay::mcp::catalog::TOOLS {
        let (error, help) = client.call("help", json!({"topic":tool.name}));
        assert!(!error, "{help}");
        assert_eq!(help["arguments"], (tool.schema)());
    }
    let (error, message) = client.call("help", json!({"topic":"not-a-topic"}));
    assert!(error && message.as_str().unwrap().contains("valid topics"));
    assert_eq!(
        before,
        std::fs::read(data.join("meta/settings.json")).unwrap()
    );
    assert_eq!(std::fs::read_dir(data.join("apps")).unwrap().count(), 0);
}

#[test]
fn cached_discovery_does_not_start_gui() {
    let dir = tempfile::tempdir().unwrap();
    let data = std::path::absolute(dir.path().join("data")).unwrap();
    runbay::mcp::cache::refresh(&data).unwrap();
    let mut client = Client::connect(&data);
    let tools = client.request("tools/list", json!({}));
    assert!(
        tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "help")
    );
    let name = runbay::ipc::pipe::pipe_name(Some(&data)).unwrap();
    assert!(runbay::ipc::pipe::connect(&name, 100).unwrap().is_none());
}

fn modern_meta(name: &str) -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
        "io.modelcontextprotocol/clientInfo": { "name": name, "version": "1.0" }
    })
}

/// A modern client stays connected to the bridge while the GUI is replaced.
#[test]
fn client_without_initialize_can_call_tools() {
    let dir = tempfile::tempdir().unwrap();
    let data = std::path::absolute(dir.path().join("data")).unwrap();
    let instance = Instance::start(&data, "unrestricted");
    let mut client = Client::start(&data);
    let meta = modern_meta("Modern Agent");
    let discover = client.request("server/discover", json!({ "_meta": meta }));
    assert!(discover["result"].is_object(), "{discover}");
    let listed = client.request("tools/list", json!({ "_meta": meta }));
    let tools = listed["result"]["tools"].as_array().unwrap();
    let cache = runbay::mcp::cache::build();
    for expected in cache["tools"].as_array().unwrap() {
        let actual = tools
            .iter()
            .find(|tool| tool["name"] == expected["name"])
            .unwrap_or_else(|| panic!("inline discovery omitted {}", expected["name"]));
        assert_eq!(
            actual["inputSchema"], expected["inputSchema"],
            "schema for {}",
            expected["name"]
        );
    }
    assert_eq!(tools.len(), cache["tools"].as_array().unwrap().len());
    let (error, apps) = client.call_with_meta("list_apps", json!({}), Some(meta.clone()));
    assert!(!error, "{apps}");
    let (error, profiles) = client.call_with_meta("list_profiles", json!({}), Some(meta.clone()));
    assert!(!error, "{profiles}");
    assert_eq!(profiles["profiles"][0]["id"], "default");
    drop(instance);
    let _replacement = Instance::start(&data, "unrestricted");
    let (error, profile) = client.call_with_meta(
        "get_profile",
        json!({"profile_id":"default"}),
        Some(meta.clone()),
    );
    assert!(!error, "{profile}");
    assert_eq!(profile["id"], "default");
    assert_eq!(profile["active"], true);
    let (error, help) = client.call_with_meta("help", json!({}), Some(meta));
    assert!(!error, "{help}");
}

#[test]
fn late_initialize_updates_agent_name_and_keeps_grants_until_disconnect() {
    use runbay::data::{Settings, Store};
    use runbay::ipc::{
        host::{AgentUi, ConfirmRequest, Decision, Host, Undo},
        pipe, read_hello,
    };
    use runbay::runner::RunManager;
    use std::sync::{Arc, RwLock, mpsc};

    struct ConfirmingUi {
        agents: mpsc::Sender<Vec<String>>,
        confirmations: mpsc::Sender<String>,
    }

    impl AgentUi for ConfirmingUi {
        fn confirm(&self, request: ConfirmRequest) -> Decision {
            self.confirmations.send(request.agent).unwrap();
            Decision::AllowAll
        }

        fn agents_changed(&self, agents: Vec<String>) {
            let _ = self.agents.send(agents);
        }

        fn changed(&self, _: &str, _: String, _: Option<Undo>) {}
    }

    let dir = tempfile::tempdir().unwrap();
    let data = std::path::absolute(dir.path()).unwrap();
    let store = Store::open(&data).unwrap();
    let manager = RunManager::new(store.clone(), 1000);
    let (agents_tx, agents) = mpsc::channel();
    let (confirmations_tx, confirmations) = mpsc::channel();
    let host = Host::new(
        store,
        manager,
        Arc::new(RwLock::new(Settings::default())),
        Arc::new(ConfirmingUi {
            agents: agents_tx,
            confirmations: confirmations_tx,
        }),
    );
    let listener = pipe::PipeServer::bind(&pipe::pipe_name(Some(&data)).unwrap()).unwrap();
    std::thread::spawn(move || {
        listener.serve(move |file| {
            let mut reader = BufReader::new(file);
            if let Some(hello) = read_hello(&mut reader).unwrap() {
                host.serve(hello, reader);
            }
        });
    });

    let timeout = Duration::from_secs(5);
    let meta = modern_meta("Modern Agent");
    let mut client = Client::start(&data);
    let discover = client.request("server/discover", json!({ "_meta": meta }));
    assert!(discover["result"].is_object(), "{discover}");
    assert!(matches!(agents.try_recv(), Err(mpsc::TryRecvError::Empty)));
    let tools = client.request("tools/list", json!({ "_meta": meta }));
    assert!(tools["result"]["tools"].is_array(), "{tools}");
    assert_eq!(agents.recv_timeout(timeout).unwrap(), ["Modern Agent"]);

    let (error, created) =
        client.call_with_meta("create_app", json!({"name": "First"}), Some(meta.clone()));
    assert!(!error, "{created}");
    assert_eq!(confirmations.recv_timeout(timeout).unwrap(), "Modern Agent");

    client.initialize("Initialized Agent");
    assert_eq!(agents.recv_timeout(timeout).unwrap(), ["Initialized Agent"]);
    let (error, created) =
        client.call_with_meta("create_app", json!({"name": "Second"}), Some(meta));
    assert!(!error, "{created}");
    assert!(matches!(
        confirmations.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    drop(client);
    assert!(agents.recv_timeout(timeout).unwrap().is_empty());

    let mut client = Client::start(&data);
    client.initialize("Initialized Agent");
    assert_eq!(agents.recv_timeout(timeout).unwrap(), ["Initialized Agent"]);
    let (error, created) = client.call("create_app", json!({"name": "Third"}));
    assert!(!error, "{created}");
    assert_eq!(
        confirmations.recv_timeout(timeout).unwrap(),
        "Initialized Agent"
    );
}

#[test]
fn legacy_bridge_can_still_call_tools() {
    use runbay::ipc::{Hello, Reply, pipe};
    let dir = tempfile::tempdir().unwrap();
    let data = std::path::absolute(dir.path().join("data")).unwrap();
    let _instance = Instance::start(&data, "unrestricted");
    let name = pipe::pipe_name(Some(&data)).unwrap();
    let mut session = BufReader::new(pipe::connect(&name, CONNECT_WAIT_MS).unwrap().unwrap());
    writeln!(
        session.get_mut(),
        "{}",
        serde_json::to_string(&Hello::Session {
            protocol: 1,
            session: "legacy".into(),
            agent: "Old bridge".into()
        })
        .unwrap()
    )
    .unwrap();
    session.get_mut().flush().unwrap();
    let mut line = String::new();
    session.read_line(&mut line).unwrap();
    assert!(matches!(
        serde_json::from_str::<Reply>(&line).unwrap(),
        Reply::Welcome { protocol: 1 }
    ));
    let mut call = BufReader::new(pipe::connect(&name, CONNECT_WAIT_MS).unwrap().unwrap());
    writeln!(
        call.get_mut(),
        "{}",
        serde_json::to_string(&Hello::Call {
            protocol: 1,
            session: "legacy".into(),
            tool: "help".into(),
            args: json!({}),
            progress: false
        })
        .unwrap()
    )
    .unwrap();
    call.get_mut().flush().unwrap();
    line.clear();
    call.read_line(&mut line).unwrap();
    assert!(matches!(
        serde_json::from_str::<Reply>(&line).unwrap(),
        Reply::Result { .. }
    ));
}

#[test]
fn restart_fails_inflight_call_and_preserves_initialized_client() {
    let dir = tempfile::tempdir().unwrap();
    let data = std::path::absolute(dir.path().join("data")).unwrap();
    let instance = Instance::start(&data, "unrestricted");
    let mut client = Client::connect(&data);
    let (error, created) = client.call("create_app", json!({"name":"Restart App"}));
    assert!(!error, "{created}");
    let app_id = created["app"]["id"].clone();
    let (error, updated) = client.call(
        "set_action",
        json!({"app_id":app_id,"action_id":"run","script":"Start-Sleep -Seconds 30"}),
    );
    assert!(!error, "{updated}");
    let (error, started) = client.call("run_action", json!({"app_id":app_id,"action_id":"run"}));
    assert!(!error, "{started}");
    let id = client.next_id;
    client.next_id += 1;
    client.send(json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"wait_run","arguments":{"run_id":started["run_id"]}}}));
    std::thread::sleep(Duration::from_millis(100));
    drop(instance);
    let _replacement = Instance::start(&data, "unrestricted");
    loop {
        let mut line = String::new();
        assert!(client.stdout.read_line(&mut line).unwrap() > 0);
        let message: Value = serde_json::from_str(&line).unwrap();
        if message["id"] == id {
            assert_eq!(message["error"]["code"], -32000);
            assert_eq!(
                message["error"]["message"],
                "RunBay restarted; retry the call"
            );
            break;
        }
        client.notifications.push(message);
    }
    let (error, apps) = client.call("list_apps", json!({}));
    assert!(!error, "{apps}");
    assert_eq!(apps["apps"][0]["id"], app_id);
    assert!(
        client
            .notifications
            .iter()
            .any(|n| n["method"] == "notifications/tools/list_changed")
    );
}

#[test]
fn bridge_reconnects_after_a_restart_for_the_rendering_mode() {
    // With the `initialize` handshake (Codex), then with inline metadata (Claude Code).
    for meta in [None, Some(modern_meta("Modern Agent"))] {
        check_renderer_restart(meta);
    }
}

fn check_renderer_restart(meta: Option<Value>) {
    let dir = tempfile::tempdir().unwrap();
    let data = std::path::absolute(dir.path().join("data")).unwrap();
    let mut instance = Instance::start(&data, "unrestricted");
    let mut client = match meta {
        None => Client::connect(&data),
        Some(_) => Client::start(&data),
    };
    let (error, settings) = client.call_with_meta("get_settings", json!({}), meta.clone());
    assert!(!error, "{settings}");
    assert_eq!(settings["renderer"], "hardware");
    let (error, message) = client.call_with_meta(
        "update_settings",
        json!({"renderer":"vulkan"}),
        meta.clone(),
    );
    assert!(error, "{message}");
    let (error, settings) = client.call_with_meta(
        "update_settings",
        json!({"renderer":"software"}),
        meta.clone(),
    );
    assert!(!error, "{settings}");
    assert_eq!(settings["renderer"], "software");
    assert_eq!(
        settings["theme"], "system",
        "other settings must not change"
    );
    assert!(
        instance.child.try_wait().unwrap().is_none(),
        "an agent's change must not restart RunBay"
    );

    // RunBay restarts itself with --updated while the previous process still exits.
    let mut replacement = Command::new(EXE)
        .args(["--updated", "--headless", "--data-dir"])
        .arg(&data)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    drop(instance);
    let mut params = json!({"name":"get_settings","arguments":{}});
    if let Some(meta) = meta {
        params["_meta"] = meta;
    }
    let mut response = client.request("tools/call", params.clone());
    if response["error"]["code"] == -32000 {
        // The call was in flight while the pipe closed; agents are told to retry.
        response = client.request("tools/call", params);
    }
    let settings = &response["result"]["structuredContent"];
    assert_eq!(settings["renderer"], "software");
    assert!(
        replacement.try_wait().unwrap().is_none(),
        "the bridge must reach the restarted instance"
    );
    let _ = replacement.kill();
    let _ = replacement.wait();
}

#[test]
fn stalled_reconnect_fails_held_requests_and_retries_on_next_call() {
    use runbay::ipc::pipe::{PipeServer, pipe_name};
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };

    let dir = tempfile::tempdir().unwrap();
    let data = std::path::absolute(dir.path().join("data")).unwrap();
    let instance = Instance::start(&data, "unrestricted");
    let mut client = Client::connect(&data);
    let (error, apps) = client.call("list_apps", json!({}));
    assert!(!error, "{apps}");

    drop(instance);
    let started = Instant::now();
    let listener = PipeServer::bind(&pipe_name(Some(&data)).unwrap()).unwrap();
    let (stall_seen, stalled) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let released = Mutex::new(released);
    let first = AtomicBool::new(true);
    std::thread::spawn(move || {
        listener.serve(move |pipe| {
            let mut reader = BufReader::new(pipe);
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                return;
            }
            assert_eq!(
                serde_json::from_str::<Value>(&line).unwrap()["resume"],
                true
            );
            line.clear();
            reader.read_line(&mut line).unwrap();
            let replay: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(replay["method"], "initialize");
            if first.swap(false, Ordering::SeqCst) {
                stall_seen.send(()).unwrap();
                let _ = released
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(15));
                return;
            }
            let response = json!({"jsonrpc":"2.0","id":replay["id"],"result":{
                "protocolVersion":"2025-06-18","serverInfo":{"name":"RunBay"}
            }});
            writeln!(reader.get_mut(), "{response}").unwrap();
            line.clear();
            reader.read_line(&mut line).unwrap();
            let notification: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(notification["method"], "notifications/initialized");
            line.clear();
            reader.read_line(&mut line).unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            let response = json!({"jsonrpc":"2.0","id":request["id"],"result":{"tools":[]}});
            writeln!(reader.get_mut(), "{response}").unwrap();
            line.clear();
            let _ = reader.read_line(&mut line);
        });
    });
    stalled.recv_timeout(Duration::from_secs(3)).unwrap();

    let result = client.request("tools/list", json!({}));
    assert_eq!(result["error"]["code"], -32000);
    assert!(started.elapsed() < Duration::from_secs(12));
    release.send(()).unwrap();

    // A new request starts a new attempt on the same MCP session.
    let result = client.request("tools/list", json!({}));
    assert_eq!(result["result"]["tools"], json!([]));
}

#[test]
fn startup_repairs_tied_app_order_with_corrupt_definitions_present() {
    use runbay::data::{AppDef, Settings, Store};
    let dir = tempfile::tempdir().unwrap();
    let data = std::path::absolute(dir.path().join("data")).unwrap();
    let store = Store::open(&data).unwrap();
    let settings = Settings::default();
    let mut z = AppDef::new("z", "Alpha", &settings);
    let mut a = AppDef::new("a", "Zulu", &settings);
    let mut end = AppDef::new("end", "Before by name", &settings);
    end.order = 1;
    let mut other = AppDef::new("other", "Other group", &settings);
    other.group = "independent".into();
    for app in [&z, &a, &end, &other] {
        store.save_app(app).unwrap();
    }
    for id in ["m", "b"] {
        std::fs::create_dir_all(store.app_dir(id)).unwrap();
        std::fs::write(store.app_dir(id).join("app.json"), "{broken").unwrap();
    }
    for expected in [["z", "a", "end", "b", "m"], ["a", "z", "end", "b", "m"]] {
        let instance = Instance::start(&data, "unrestricted");
        let mut client = Client::connect(&data);
        let (_, listed) = client.call("list_apps", json!({}));
        let apps = listed["apps"].as_array().unwrap();
        let order: Vec<_> = apps
            .iter()
            .filter_map(|a| a["id"].as_str())
            .filter(|id| *id != "other")
            .collect();
        assert_eq!(order, expected);
        let app_order = |id| match store.load_app(id) {
            runbay::data::LoadedApp::Ok(app) => app.order,
            _ => panic!("valid app missing"),
        };
        assert_eq!(app_order("other"), 0);
        assert!(app_order(expected[0]) < app_order(expected[1]));
        drop(client);
        drop(instance);
        if expected[0] == "z" {
            a.order = app_order("z");
            z.order = app_order("a");
            store.save_app(&a).unwrap();
            store.save_app(&z).unwrap();
        }
    }
}

#[test]
fn action_tree_tools_keep_hidden_actions_runnable() {
    let dir = tempfile::tempdir().unwrap();
    let data = std::path::absolute(dir.path().join("data")).unwrap();
    let _instance = Instance::start(&data, "unrestricted");
    let mut client = Client::connect(&data);
    assert!(!client.call("create_app", json!({"name":"Tree"})).0);
    assert!(
        !client
            .call(
                "set_action",
                json!({"app_id":"tree","type":"folder","path":"/Checks","index":40})
            )
            .0
    );
    assert!(
        !client
            .call(
                "set_action",
                json!({"app_id":"tree","type":"separator","path":"/Checks","index":10})
            )
            .0
    );
    assert!(!client.call("set_action", json!({"app_id":"tree","action_id":"check","path":"/Checks","index":20,"script":"Write-Output checking"})).0);
    let (err, clash) = client.call(
        "set_action",
        json!({"app_id":"tree","action_id":"clash","path":"/Checks","index":20}),
    );
    assert!(err && clash.as_str().unwrap().contains("check"));
    assert!(
        client
            .call(
                "set_action",
                json!({"app_id":"tree","type":"folder","path":"/bad//path"})
            )
            .0
    );
    assert!(!client.call("set_action", json!({"app_id":"tree","type":"folder","path":"/Checks","new_path":"/Tests","visible":false})).0);
    let (err, listed) = client.call("list_apps", json!({}));
    assert!(!err);
    let actions = listed["apps"][0]["actions"].as_array().unwrap();
    assert_eq!(actions.len(), 4);
    assert_eq!(actions[3]["path"], "/Tests");
    assert_eq!(actions[3]["visible"], false);
    let (_, app) = client.call("get_app", json!({"app_id":"tree"}));
    assert!(
        app["actions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["type"] == "separator" && a["path"] == "/Tests")
    );
    assert!(
        client
            .call("run_action", json!({"app_id":"tree","action_id":"/Tests"}))
            .0
    );
    let (err, run) = client.call(
        "run_action",
        json!({"app_id":"tree","action_id":"check","wait":true}),
    );
    assert!(!err, "{run}");
    assert_eq!(run["status"], "success");
    assert!(
        !client
            .call(
                "delete_action",
                json!({"app_id":"tree","folder_path":"/Tests"})
            )
            .0
    );
    let (_, app) = client.call("get_app", json!({"app_id":"tree"}));
    assert_eq!(app["actions"].as_array().unwrap().len(), 3);
    assert!(!client.call("help", json!({"topic":"groups"})).0);
}

#[test]
fn initialize_waits_for_a_busy_starting_host() {
    use runbay::ipc::{
        pipe::{PipeServer, connect, pipe_name},
        read_hello,
    };

    let dir = tempfile::tempdir().unwrap();
    let data = std::path::absolute(dir.path()).unwrap();
    let name = pipe_name(Some(&data)).unwrap();
    let listener = PipeServer::bind(&name).unwrap();
    // Occupy the first instance, as the headless readiness probe can do.
    let probe = connect(&name, 0).unwrap().unwrap();
    let mut client = Client::start(&data);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(800));
        listener.serve(|file| {
            let mut reader = BufReader::new(file);
            if read_hello(&mut reader).unwrap().is_none() {
                return;
            }
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let init: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(init["method"], "initialize");
            let response = json!({"jsonrpc":"2.0","id":init["id"],"result":{
                "protocolVersion":"2025-06-18","serverInfo":{"name":"RunBay"}
            }});
            writeln!(reader.get_mut(), "{response}").unwrap();
        });
    });
    client.initialize("Startup Agent");
    drop(probe);
}

#[test]
fn single_use_run_removes_definition_and_keeps_named_history() {
    let dir = tempfile::tempdir().unwrap();
    let data = std::path::absolute(dir.path().join("data")).unwrap();
    let instance = Instance::start(&data, "unrestricted");
    let mut client = Client::connect(&data);
    assert!(!client.call("create_app", json!({"name":"Once"})).0);
    let (error, result) = client.call("run_once", json!({
        "app_id":"once","name":"Temporary Check","script":"Write-Output 'one time'; exit 13","wait":true
    }));
    assert!(!error, "{result}");
    assert_eq!(result["status"], "failed");
    assert_eq!(result["exit_code"], 13);
    let id = result["run_id"].clone();
    let (_, app) = client.call("get_app", json!({"app_id":"once"}));
    assert_eq!(app["actions"].as_array().unwrap().len(), 3);
    assert!(!data.join("apps/once/actions/temporary-check.ps1").exists());
    assert!(!client.call("set_action", json!({"app_id":"once","action_id":"temporary-check","name":"Permanent Check","retention":{"mode":"off"},"script":"Write-Output permanent"})).0);
    assert!(
        client
            .call(
                "set_action",
                json!({"app_id":"once","action_id":"temporary-check","singleUse":true})
            )
            .0
    );
    assert!(!client.call("help", json!({"topic":"single-use"})).0);
    drop(client);
    drop(instance);
    let _instance = Instance::start(&data, "unrestricted");
    let mut client = Client::connect(&data);
    let (error, record) = client.call("get_run", json!({"run_id":id}));
    assert!(!error, "{record}");
    assert_eq!(record["singleUse"], true);
    assert_eq!(record["actionName"], "Temporary Check");
    let (_, output) = client.call("read_output", json!({"run_id":id}));
    assert!(
        output["lines"]
            .as_array()
            .unwrap()
            .contains(&json!("one time"))
    );
}

#[test]
fn rejected_single_use_start_cleans_up_and_active_action_rejects_images() {
    let dir = tempfile::tempdir().unwrap();
    let data = std::path::absolute(dir.path().join("data")).unwrap();
    let _instance = Instance::start(&data, "unrestricted");
    let mut client = Client::connect(&data);
    assert!(!client.call("create_app", json!({"name":"Once"})).0);
    let (error, started) = client.call(
        "run_once",
        json!({
            "app_id":"once","name":"Active","script":"Start-Sleep 30"
        }),
    );
    assert!(!error, "{started}");
    let (_, app) = client.call("get_app", json!({"app_id":"once"}));
    assert!(
        app["actions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["id"] == "active"
                && entry["singleUse"] == true
                && entry["visible"] == false)
    );
    let (error, response) = client.call(
        "set_action_icon",
        json!({"app_id":"once","action_id":"active"}),
    );
    assert!(error && response.as_str().unwrap().contains("single-use"));
    let (error, response) = client.call(
        "run_once",
        json!({"app_id":"once","name":"Rejected","script":"Write-Output rejected"}),
    );
    assert!(error && response.as_str().unwrap().contains("if_running"));
    assert!(!data.join("apps/once/actions/rejected.ps1").exists());
    let (_, app) = client.call("get_app", json!({"app_id":"once"}));
    assert!(
        app["actions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["id"] != "rejected")
    );
    assert!(
        !client
            .call("stop_run", json!({"run_id":started["run_id"]}))
            .0
    );
}

#[test]
fn single_use_confirmation_contains_the_script_and_denial_creates_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let data = std::path::absolute(dir.path().join("data")).unwrap();
    let _instance = Instance::start(&data, "askFirst");
    let mut client = Client::connect(&data);
    let script = "Write-Output 'confirm this script'";
    let (error, message) = client.call(
        "run_once",
        json!({"app_id":"missing","name":"Confirm","script":script}),
    );
    let message = message.as_str().unwrap();
    assert!(error && message.contains("denied") && message.contains(script));
    assert_eq!(std::fs::read_dir(data.join("apps")).unwrap().count(), 0);
}

#[test]
fn concurrent_single_use_starts_enforce_the_same_app_rule() {
    let dir = tempfile::tempdir().unwrap();
    let data = std::path::absolute(dir.path().join("data")).unwrap();
    let _instance = Instance::start(&data, "unrestricted");
    let mut client = Client::connect(&data);
    assert!(!client.call("create_app", json!({"name":"Concurrent"})).0);
    assert!(
        !client
            .call("update_settings", json!({"default_when_running":"reject"}))
            .0
    );
    let together = std::sync::Barrier::new(2);
    let mut second = Client::connect(&data);
    let start = |client: &mut Client| {
        together.wait();
        client.call(
            "run_once",
            json!({"app_id":"concurrent","name":"Same script","script":"Start-Sleep 30"}),
        )
    };
    let (first, other) = std::thread::scope(|scope| {
        let task = scope.spawn(|| start(&mut second));
        let first = start(&mut client);
        (first, task.join().unwrap())
    });
    assert_ne!(
        first.0, other.0,
        "exactly one start must be rejected: {first:?}, {other:?}"
    );
    let run = if first.0 { other.1 } else { first.1 };
    assert!(!client.call("stop_run", json!({"run_id":run["run_id"]})).0);
    let (_, app) = client.call("get_app", json!({"app_id":"concurrent"}));
    assert_eq!(app["actions"].as_array().unwrap().len(), 3);
}

#[test]
fn pipeline_mixes_saved_actions_and_scripts_on_both_lifecycles() {
    let dir = tempfile::tempdir().unwrap();
    let data = std::path::absolute(dir.path().join("data")).unwrap();
    let instance = Instance::start(&data, "unrestricted");
    let mut handshake = Client::connect(&data);
    let mut modern = Client::start(&data);
    let meta = modern_meta("Modern Agent");
    for (name, script) in [
        ("Owner", "Write-Output 'owner build'"),
        ("Other", "Write-Output \"other $env:LEVEL\""),
    ] {
        let id = name.to_lowercase();
        assert!(!handshake.call("create_app", json!({"name":name})).0);
        assert!(
            !handshake
                .call(
                    "set_action",
                    json!({"app_id":id,"action_id":"build","script":script})
                )
                .0
        );
    }
    let arguments = json!({
        "app_id":"owner","name":"Verify All","wait":true,"env":{"LEVEL":"pipeline"},
        "stages":[
            {"action_id":"build"},
            {"parallel":[
                {"app_id":"other","action_id":"build","name":"Other build"},
                {"name":"First Script","script":"Write-Output 'first'\nWrite-Output 'second'"}
            ],"fail_fast":true},
            {"name":"Fails","script":"exit 7"},
            {"action_id":"build","name":"Skipped"},
            {"id":"cleanup","name":"Clean up","script":"Write-Output $env:RUNBAY_PIPELINE_STATUS","always":true}
        ]
    });
    let mut runs = Vec::new();
    for lifecycle in ["initialize", "inline"] {
        let mut call = |tool: &str, args: Value| {
            if lifecycle == "initialize" {
                handshake.call(tool, args)
            } else {
                modern.call_with_meta(tool, args, Some(meta.clone()))
            }
        };
        let (error, result) = call("run_pipeline", arguments.clone());
        assert!(!error, "{lifecycle}: {result}");
        assert_eq!(result["pipeline"], true);
        assert_eq!(result["status"], "failed");
        assert_eq!(result["exit_code"], 7);
        assert_eq!(result["finished"], true);
        let steps: Vec<_> = result["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|step| {
                format!(
                    "{} {} {} {}",
                    step["id"].as_str().unwrap(),
                    step["app_id"].as_str().unwrap(),
                    step["group"],
                    step["status"].as_str().unwrap()
                )
            })
            .collect();
        assert_eq!(
            steps,
            [
                "build owner null success",
                "other-build other 1 success",
                "first-script owner 1 success",
                "fails owner null failed",
                "skipped owner null skipped",
                "cleanup owner null success"
            ]
        );
        let tail = result["tail"].as_array().unwrap();
        for line in ["owner build", "[Other build] other pipeline", "failed"] {
            assert!(tail.contains(&json!(line)), "{line}: {tail:?}");
        }

        let run_id = result["run_id"].clone();
        let (error, output) = call(
            "read_output",
            json!({"run_id":run_id,"step":"first-script"}),
        );
        assert!(!error, "{output}");
        assert_eq!(
            output["lines"],
            json!(["[First Script] first", "[First Script] second"])
        );
        assert_eq!(output["total"], 2);
        assert_eq!(output["step_status"], "success");
        let (error, message) = call("read_output", json!({"run_id":run_id,"step":"missing"}));
        assert!(error && message.as_str().unwrap().contains("first-script"));

        // The temporary action and its scripts are gone; the record stays with the owner.
        let (_, app) = call("get_app", json!({"app_id":"owner"}));
        assert_eq!(app["actions"].as_array().unwrap().len(), 3);
        assert!(!data.join("apps/owner/actions/verify-all.steps").exists());
        assert!(!data.join("apps/owner/pipeline-runs").exists());
        let (_, other) = call("list_runs", json!({"app_id":"other"}));
        assert_eq!(other["runs"], json!([]));
        runs.push(run_id);
    }

    // After a restart the steps and their output come from the files next to the log.
    drop(instance);
    let _instance = Instance::start(&data, "unrestricted");
    for run_id in runs {
        let (error, record) =
            modern.call_with_meta("get_run", json!({"run_id":run_id}), Some(meta.clone()));
        assert!(!error, "{record}");
        assert_eq!(record["pipeline"], true);
        assert_eq!(record["singleUse"], true);
        assert_eq!(record["steps"][3]["exit_code"], 7);
        assert_eq!(record["steps"][4]["status"], "skipped");
        let (error, output) = modern.call_with_meta(
            "read_output",
            json!({"run_id":run_id,"step":"first-script","offset":1}),
            Some(meta.clone()),
        );
        assert!(!error, "{output}");
        assert_eq!(output["lines"], json!(["[First Script] second"]));
        assert_eq!(output["offset"], 1);
        assert_eq!(output["total"], 2);
    }
}

#[test]
fn running_pipeline_reports_steps_and_stops() {
    let dir = tempfile::tempdir().unwrap();
    let data = std::path::absolute(dir.path().join("data")).unwrap();
    let _instance = Instance::start(&data, "unrestricted");
    let mut client = Client::connect(&data);
    for name in ["Owner", "Other"] {
        assert!(!client.call("create_app", json!({"name":name})).0);
    }
    let script = "Write-Output 'other'";
    assert!(
        !client
            .call(
                "set_action",
                json!({"app_id":"other","action_id":"build","script":script})
            )
            .0
    );
    let pipeline = json!({"app_id":"owner","name":"Long","stages":[
        {"name":"Wait","script":"Write-Output 'waiting'; Start-Sleep 60"},
        {"app_id":"other","action_id":"build"}
    ]});
    let (error, started) = client.call("run_pipeline", pipeline.clone());
    assert!(!error, "{started}");
    let run_id = started["run_id"].clone();
    let (error, waited) = client.call("wait_run", json!({"run_id":run_id,"timeout_seconds":1}));
    assert!(!error, "{waited}");
    assert_eq!(waited["finished"], false);
    assert_eq!(waited["steps"][0]["status"], "running");
    assert_eq!(waited["steps"][1]["status"], "pending");

    // The other app is busy too, and a refused start leaves nothing behind.
    let (error, message) = client.call("run_action", json!({"app_id":"other","action_id":"build"}));
    let message = message.as_str().unwrap();
    assert!(error && message.contains("app is running") && message.contains("Owner › Long"));
    let (error, message) = client.call("run_pipeline", pipeline);
    assert!(error && message.as_str().unwrap().contains("if_running"));
    let (error, message) = client.call(
        "delete_action",
        json!({"app_id":"other","action_id":"build"}),
    );
    assert!(error && message.as_str().unwrap().contains("stop"));
    assert!(!data.join("apps/owner/actions/long-2.steps").exists());

    let (error, stopped) = client.call("stop_run", json!({"run_id":run_id}));
    assert!(!error, "{stopped}");
    assert_eq!(stopped["status"], "stopped");
    assert_eq!(stopped["steps"][0]["status"], "stopped");
    assert_eq!(stopped["steps"][1]["status"], "skipped");
}

#[test]
fn invalid_pipelines_are_refused_and_leave_nothing_behind() {
    let dir = tempfile::tempdir().unwrap();
    let data = std::path::absolute(dir.path().join("data")).unwrap();
    let _instance = Instance::start(&data, "unrestricted");
    let mut client = Client::connect(&data);
    assert!(!client.call("create_app", json!({"name":"Owner"})).0);
    let script = json!({"name":"Ok","script":"exit 0"});
    for (stages, expected) in [
        (json!([]), "nonempty array"),
        (
            json!([{"name":"Nothing"}]),
            "needs an action_id or a script",
        ),
        (
            json!([script, {"action_id":"build","script":"exit"}]),
            "step 2",
        ),
        (json!([{"script":"exit"}]), "needs a name"),
        (
            json!([{"name":"A","script":"exit","wait":true}]),
            "\"wait\"",
        ),
        (json!([{"parallel":[]}]), "nonempty array"),
        (
            json!([{"parallel":[{"parallel":[script]}]}]),
            "\"parallel\"",
        ),
        (
            json!([{"id":"a","name":"A","script":"exit"},{"id":"a","name":"B","script":"exit"}]),
            "id of another step",
        ),
        (
            json!([{"name":"A","script":"exit","timeout_seconds":0}]),
            "at least 1 second",
        ),
        (json!([script, {"action_id":"build"}]), "has no script"),
        (
            json!([script, {"app_id":"gone","action_id":"build"}]),
            "gone",
        ),
    ] {
        let (error, message) = client.call(
            "run_pipeline",
            json!({"app_id":"owner","name":"Bad","stages":stages}),
        );
        let message = message.as_str().unwrap_or_default().to_string();
        assert!(error && message.contains(expected), "{stages}: {message}");
        assert!(!data.join("apps/owner/actions/bad.steps").exists());
    }
    let (_, app) = client.call("get_app", json!({"app_id":"owner"}));
    assert_eq!(app["actions"].as_array().unwrap().len(), 3);
    let (_, runs) = client.call("list_runs", json!({}));
    assert_eq!(runs["runs"], json!([]));
}

#[test]
fn pipeline_confirmation_lists_every_stage_and_script() {
    let dir = tempfile::tempdir().unwrap();
    let data = std::path::absolute(dir.path().join("data")).unwrap();
    let instance = Instance::start(&data, "unrestricted");
    let mut client = Client::connect(&data);
    assert!(!client.call("create_app", json!({"name":"Owner"})).0);
    drop(client);
    drop(instance);
    let _instance = Instance::start(&data, "askFirst");
    let mut client = Client::start(&data);
    let (error, message) = client.call_with_meta(
        "run_pipeline",
        json!({"app_id":"owner","name":"Release","stages":[
            {"action_id":"build","timeout_seconds":60},
            {"parallel":[
                {"name":"Script A","script":"Write-Output 'a'"},
                {"app_id":"service","action_id":"deploy","always":true}
            ],"fail_fast":true}
        ]}),
        Some(modern_meta("Modern Agent")),
    );
    let message = message.as_str().unwrap();
    assert!(error && message.contains("denied"), "{message}");
    for part in [
        "Run the pipeline \"Release\" in Owner",
        "1. Build (Owner › Build; timeout 60 s)",
        "2. In parallel, fail fast:",
        "Script A (inline script)",
        "Write-Output 'a'",
        "(service › deploy; always run)",
    ] {
        assert!(message.contains(part), "{part}\n{message}");
    }
}

#[test]
fn saved_pipelines_are_created_changed_run_and_removed_on_both_lifecycles() {
    let dir = tempfile::tempdir().unwrap();
    let data = std::path::absolute(dir.path().join("data")).unwrap();
    let _instance = Instance::start(&data, "unrestricted");
    let mut handshake = Client::connect(&data);
    let mut modern = Client::start(&data);
    let meta = modern_meta("Modern Agent");
    for lifecycle in ["initialize", "inline"] {
        let mut call = |tool: &str, args: Value| {
            if lifecycle == "initialize" {
                handshake.call(tool, args)
            } else {
                modern.call_with_meta(tool, args, Some(meta.clone()))
            }
        };
        let app = lifecycle;
        let steps = data.join(format!("apps/{app}/actions/release.steps"));
        assert!(!call("create_app", json!({"name":app})).0);
        assert!(
            !call(
                "set_action",
                json!({"app_id":app,"action_id":"build","script":"Write-Output 'built'"})
            )
            .0
        );
        let stages = json!([
            {"id":"build","action_id":"build"},
            {"parallel":[
                {"id":"lint","name":"Lint","script":"Write-Output 'lint'"},
                {"id":"count","name":"Count","script":"Write-Output 'count'","always":true}
            ],"fail_fast":true},
            {"id":"report","name":"Report","script":"Write-Output $env:LEVEL","timeout_seconds":60}
        ]);
        let (error, created) = call(
            "set_action",
            json!({"app_id":app,"kind":"pipeline","name":"Release","env":{"LEVEL":"saved"},"stages":stages}),
        );
        assert!(!error, "{lifecycle}: {created}");
        assert_eq!(created["action"]["id"], "release");
        assert_eq!(created["action"]["stages"], stages);
        assert_eq!(std::fs::read_dir(&steps).unwrap().count(), 3);

        // The definition that is read back can be sent again.
        let find = |value: &Value| {
            let actions = value.as_array().unwrap();
            actions.iter().find(|a| a["id"] == "release").unwrap()["stages"].clone()
        };
        let (_, read) = call("get_app", json!({"app_id":app}));
        assert_eq!(find(&read["actions"]), stages);
        let (_, listed) = call("list_apps", json!({}));
        let listed = listed["apps"].as_array().unwrap();
        let listed = listed.iter().find(|a| a["id"] == app).unwrap();
        assert_eq!(
            find(&listed["actions"])[2],
            json!({"id":"report","name":"Report","timeout_seconds":60})
        );

        let (error, run) = call(
            "run_action",
            json!({"app_id":app,"action_id":"release","wait":true}),
        );
        assert!(!error && run["status"] == "success", "{run}");
        assert_eq!(run["steps"].as_array().unwrap().len(), 4);
        assert!(run["tail"].as_array().unwrap().contains(&json!("saved")));

        // New stages replace the old ones and their scripts.
        let (error, message) = call(
            "set_action",
            json!({"app_id":app,"action_id":"release","stages":[{"action_id":"release"}]}),
        );
        assert!(error && message.as_str().unwrap().contains("do not nest"));
        for invalid in [
            json!({"app_id":app,"action_id":"release","script":"exit"}),
            json!({"app_id":app,"action_id":"build","stages":stages}),
            json!({"app_id":app,"kind":"pipeline","name":"Empty"}),
        ] {
            assert!(call("set_action", invalid.clone()).0, "{invalid}");
        }
        assert_eq!(std::fs::read_dir(&steps).unwrap().count(), 3);
        let shorter = json!([stages[0], stages[2]]);
        let (error, changed) = call(
            "set_action",
            json!({"app_id":app,"action_id":"release","stages":shorter}),
        );
        assert!(!error, "{changed}");
        assert_eq!(std::fs::read_dir(&steps).unwrap().count(), 1);
        assert!(steps.join("report.ps1").exists());

        // Removing a referenced action is allowed; the pipeline then names what is missing.
        assert!(!call("delete_action", json!({"app_id":app,"action_id":"build"})).0);
        let (error, message) = call("run_action", json!({"app_id":app,"action_id":"release"}));
        assert!(error && message.as_str().unwrap().contains("no action \"build\""));
        assert!(!call("delete_action", json!({"app_id":app,"action_id":"release"})).0);
        assert!(!steps.exists());
    }
}

#[test]
fn saved_pipeline_confirmations_show_stages_and_dependents() {
    let dir = tempfile::tempdir().unwrap();
    let data = std::path::absolute(dir.path().join("data")).unwrap();
    let instance = Instance::start(&data, "unrestricted");
    let mut client = Client::connect(&data);
    assert!(!client.call("create_app", json!({"name":"Owner"})).0);
    let stages = json!([{"action_id":"build-run"},{"name":"Pack","script":"Write-Output 'pack'"}]);
    let release =
        json!({"app_id":"owner","kind":"pipeline","name":"Release","stages":stages.clone()});
    assert!(!client.call("set_action", release).0);
    drop(client);
    drop(instance);
    let _instance = Instance::start(&data, "askFirst");
    let mut client = Client::connect(&data);
    for (tool, arguments, expected) in [
        (
            "set_action",
            json!({"app_id":"owner","action_id":"release","stages":stages}),
            [
                "Change the pipeline Owner › Release (stages)",
                "Write-Output 'pack'",
            ],
        ),
        (
            "delete_action",
            json!({"app_id":"owner","action_id":"build"}),
            [
                "Remove Owner › Build",
                "These pipelines use it and stop working: Release",
            ],
        ),
    ] {
        let (error, message) = client.call(tool, arguments);
        let message = message.as_str().unwrap();
        assert!(error, "{message}");
        for part in expected {
            assert!(message.contains(part), "{part}\n{message}");
        }
    }
}
