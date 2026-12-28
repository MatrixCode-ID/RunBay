//! Command-line interface tests: `runbay.exe run|list|stop` against a headless instance
//! with a temporary data folder and real PowerShell scripts.

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use runbay::data::{ActionDef, ActionKind, RunStatus, Settings, Source, Store, WhenRunning};

const EXE: &str = env!("CARGO_BIN_EXE_runbay");

/// A data folder whose instance is started by the first command, as for a user whose
/// RunBay is not running.
struct Fixture {
    dir: tempfile::TempDir,
    data: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let data = std::path::absolute(dir.path().join("data")).unwrap();
        let store = Store::open(data.clone()).unwrap();
        // The MCP access setting is for agents and must not affect the command line.
        std::fs::create_dir_all(data.join("meta")).unwrap();
        std::fs::write(
            data.join("meta").join("settings.json"),
            r#"{"mcpAccess":"off"}"#,
        )
        .unwrap();
        let settings = Settings::default();
        let mut app = store.create_app("Test App", &settings).unwrap();
        app.working_directory = dir.path().to_string_lossy().into_owned();
        for (id, name) in [("fail", "Fail"), ("long", "Long run"), ("strict", "Strict")] {
            let mut action = ActionDef {
                id: id.into(),
                name: name.into(),
                ..ActionDef::new(ActionKind::Custom, &settings)
            };
            action.position.index = Some(app.actions.next_index("/"));
            action.when_running = if id == "strict" {
                WhenRunning::Reject
            } else {
                WhenRunning::Ask
            };
            app.actions.items.push(action);
        }
        for (action, script) in [
            (
                "build",
                "1..3 | % { Write-Output \"line $_\" }\nWrite-Output \"$([char]27)[31mred$([char]27)[0m\"\n[Console]::Error.WriteLine('problem')",
            ),
            ("fail", "Write-Output 'before'\nexit 7"),
            ("long", "Write-Output 'waiting'\nStart-Sleep 120"),
            ("strict", "Write-Output 'strict'"),
        ] {
            store.write_script(&mut app, action, script).unwrap();
        }
        store.save_app(&app).unwrap();
        Self { dir, data }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(EXE);
        command
            .args(["--headless", "--data-dir"])
            .arg(&self.data)
            .args(args)
            .stdin(Stdio::null());
        command
    }

    fn call(&self, args: &[&str]) -> Reply {
        self.command(args).output().unwrap().into()
    }

    /// Waits until `list` shows an action as running, or not running.
    fn wait_running(&self, name: &str, running: bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let list = self.call(&["list", "test-app"]).stdout;
            let line = list.lines().find(|line| line.contains(name)).unwrap();
            if line.contains("[running]") == running {
                return;
            }
            assert!(Instant::now() < deadline, "{list}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // The instance was started detached by a command; find it by its data folder.
        let script = format!(
            "Get-CimInstance Win32_Process -Filter \"Name='runbay.exe'\" | \
             Where-Object {{ $_.CommandLine -like '*{}*' }} | \
             ForEach-Object {{ Stop-Process -Id $_.ProcessId -Force }}",
            self.dir.path().display()
        );
        let _ = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .output();
    }
}

#[derive(Debug)]
struct Reply {
    code: i32,
    stdout: String,
    stderr: String,
}

impl From<Output> for Reply {
    fn from(output: Output) -> Self {
        Self {
            code: output.status.code().unwrap(),
            stdout: String::from_utf8(output.stdout).unwrap(),
            stderr: String::from_utf8(output.stderr).unwrap(),
        }
    }
}

#[test]
fn run_starts_runbay_streams_output_and_returns_the_exit_code() {
    let f = Fixture::new();
    // Names and ids work and ignore case; the first command starts RunBay.
    let run = f.call(&["run", "test app", "Build"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert!(run.stderr.contains("Starting RunBay..."), "{run:?}");
    // Redirected output has every line from the first one, without color codes.
    assert_eq!(run.stdout, "line 1\nline 2\nline 3\nred\n");
    assert!(run.stderr.contains("problem"), "{run:?}");
    assert!(
        run.stderr.contains("Build of Test App succeeded"),
        "{run:?}"
    );

    let failed = f.call(&["run", "test-app", "fail"]);
    assert_eq!(failed.code, 7, "{failed:?}");
    assert_eq!(failed.stdout, "before\n");
    assert!(!failed.stderr.contains("Starting RunBay"), "{failed:?}");

    // Runs are in the history of the instance, marked as started from the command line.
    let records = Store::open(f.data.clone())
        .unwrap()
        .history("test-app")
        .read()
        .unwrap();
    let runs: Vec<_> = records
        .iter()
        .map(|r| (r.action_id.as_str(), r.source, r.status, r.agent.is_some()))
        .collect();
    assert_eq!(
        runs,
        [
            ("build", Source::Cli, RunStatus::Success, false),
            ("fail", Source::Cli, RunStatus::Failed, false),
        ]
    );
}

#[test]
fn active_runs_are_listed_respected_and_stopped() {
    let f = Fixture::new();
    let started = f.call(&["run", "test-app", "Long run", "--no-wait"]);
    assert_eq!(started.code, 0, "{started:?}");
    assert!(started.stdout.trim().contains("-long-"), "{started:?}");
    f.wait_running("Long run", true);

    // An action that asks needs an answer; one that rejects never starts.
    let ask = f.call(&["run", "test-app", "fail"]);
    assert_eq!(ask.code, 125, "{ask:?}");
    assert!(ask.stderr.contains("--if-running restart"), "{ask:?}");
    let strict = f.call(&["run", "test-app", "strict", "--if-running", "parallel"]);
    assert_eq!(strict.code, 125, "{strict:?}");
    assert!(strict.stderr.contains("does not start while"), "{strict:?}");
    let parallel = f.call(&["run", "test-app", "fail", "--if-running", "parallel"]);
    assert_eq!(parallel.code, 7, "{parallel:?}");
    f.wait_running("Long run", true);

    let stopped = f.call(&["stop", "test-app", "long"]);
    assert_eq!(stopped.code, 0, "{stopped:?}");
    assert!(stopped.stderr.contains("Stopped Long run of Test App"));
    f.wait_running("Long run", false);
    let nothing = f.call(&["stop", "test-app"]);
    assert_eq!(nothing.code, 0);
    assert!(nothing.stderr.contains("Nothing is running"), "{nothing:?}");
}

#[test]
fn a_run_outlives_its_terminal_and_reports_a_stop() {
    let f = Fixture::new();
    assert_eq!(f.call(&["list"]).code, 0);
    // Closing the terminal ends only the command.
    let mut closed = f
        .command(&["run", "test-app", "long"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    f.wait_running("Long run", true);
    closed.kill().unwrap();
    closed.wait().unwrap();
    std::thread::sleep(Duration::from_millis(500));
    f.wait_running("Long run", true);
    assert_eq!(f.call(&["stop", "test-app"]).code, 0);

    // A command that still watches ends when the run is stopped elsewhere.
    let watching = f
        .command(&["run", "test-app", "long"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    f.wait_running("Long run", true);
    assert_eq!(f.call(&["stop", "test-app"]).code, 0);
    let watched: Reply = watching.wait_with_output().unwrap().into();
    assert_eq!(watched.code, 1, "{watched:?}");
    assert!(watched.stderr.contains("stopped after"), "{watched:?}");
}

#[test]
fn mistakes_are_explained() {
    let f = Fixture::new();
    // A wrong command line does not start RunBay.
    let usage = f.call(&["run", "test-app"]);
    assert_eq!(usage.code, 2, "{usage:?}");
    assert!(usage.stderr.contains("run needs an action"), "{usage:?}");
    assert!(!usage.stderr.contains("Starting RunBay"), "{usage:?}");
    let help = f.call(&["--help"]);
    assert_eq!(help.code, 0);
    assert!(help.stdout.contains("runbay run <app> <action>"));

    let app = f.call(&["run", "missing", "build"]);
    assert_eq!(app.code, 125, "{app:?}");
    assert!(app.stderr.contains("there is no app \"missing\""));
    let action = f.call(&["run", "test-app", "missing"]);
    assert_eq!(action.code, 125, "{action:?}");
    assert!(action.stderr.contains("Test App has no action \"missing\""));
}

#[test]
fn installed_command_waits_and_returns_the_exit_code() {
    let f = Fixture::new();
    let folder = f.dir.path().join("bin dir");
    let installed = f.call(&["install-cli", folder.to_str().unwrap()]);
    assert_eq!(installed.code, 0, "{installed:?}");
    let file = folder.join("runbay.cmd");
    let through = |args: &[&str]| -> Reply {
        Command::new(&file)
            .args(["--headless", "--data-dir"])
            .arg(&f.data)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap()
            .into()
    };
    let run = through(&["run", "Test App", "fail"]);
    assert_eq!(run.code, 7, "{run:?}");
    assert_eq!(run.stdout, "before\n");

    // Installing again updates the file, but never replaces a file of another program.
    assert_eq!(f.call(&["install-cli", folder.to_str().unwrap()]).code, 0);
    std::fs::write(&file, "@echo other").unwrap();
    let refused = f.call(&["install-cli", folder.to_str().unwrap()]);
    assert_eq!(refused.code, 125, "{refused:?}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "@echo other");
}
