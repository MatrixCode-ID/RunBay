//! Runner integration tests with real PowerShell scripts.

use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use runbay::data::{
    ActionDef, ActionKind, AppDef, ChildProcesses, History, ParallelGroup, Retention, RunStatus,
    Settings, Shell, Stage, Step, Store, WhenRunning,
};
use runbay::runner::{Run, RunManager, RunRequest, StartOutcome};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

struct Fixture {
    _dir: tempfile::TempDir,
    work: std::path::PathBuf,
    manager: RunManager,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        let store = Store::open(dir.path().join("data")).unwrap();
        Self {
            manager: RunManager::new(store, 10_000),
            work,
            _dir: dir,
        }
    }

    fn store(&self) -> &Store {
        self.manager.store()
    }

    /// Creates an app with the given scripts (`(action id, script)`).
    fn app(&self, name: &str, scripts: &[(&str, &str)]) -> AppDef {
        let mut app = self.store().create_app(name, &Settings::default()).unwrap();
        app.working_directory = self.work.to_string_lossy().into_owned();
        for (action, script) in scripts {
            self.store().write_script(&mut app, action, script).unwrap();
        }
        self.store().save_app(&app).unwrap();
        app
    }

    fn start(&self, app: &AppDef, action: &str) -> Run {
        match self.manager.start(RunRequest::ui(&app.id, action)).unwrap() {
            StartOutcome::Started(run) => run,
            _ => panic!("the run did not start"),
        }
    }

    fn finish(&self, app: &AppDef, action: &str) -> Run {
        let run = self.start(app, action);
        assert!(run.wait(Duration::from_secs(60)), "the run did not finish");
        run
    }
}

fn texts(run: &Run) -> Vec<String> {
    run.lines().1.into_iter().map(|l| l.text).collect()
}

fn process_alive(pid: u32) -> bool {
    let out = std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\""))
}

fn wait_for_file(path: &Path) -> String {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if let Ok(text) = std::fs::read_to_string(path)
            && !text.trim().is_empty()
        {
            return text;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("{} was not written", path.display());
}

/// Script that starts `ping.exe` directly, plus a nested Windows PowerShell that starts
/// another `ping.exe`, writes `<direct> <nested>` to `child.pid` and the grandchild to
/// `grandchild.pid`, then exits so only the started processes keep the run active.
const STARTS_CHILDREN: &str = r#"$dir = (Get-Location).Path
$direct = Start-Process ping.exe -ArgumentList '-n','120','127.0.0.1' -PassThru -WindowStyle Hidden
$inner = "`$p = Start-Process ping.exe -ArgumentList '-n','120','127.0.0.1' -PassThru -WindowStyle Hidden; Set-Content -Path (Join-Path '$dir' 'grandchild.pid') -Value `$p.Id; Start-Sleep 120"
$encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($inner))
$info = New-Object System.Diagnostics.ProcessStartInfo
$info.FileName = "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe"
$info.Arguments = "-NoProfile -NonInteractive -EncodedCommand $encoded"
$info.UseShellExecute = $false
$info.CreateNoWindow = $true
$nested = [System.Diagnostics.Process]::Start($info)
Set-Content -Path child.pid -Value "$($direct.Id) $($nested.Id)"
Write-Output 'children started'"#;

/// Runs [`STARTS_CHILDREN`] with `shell` and the `wait` policy, then checks that the run
/// stays active for the started processes and that Stop ends all of them.
fn assert_stop_ends_started_processes(shell: Shell) {
    let f = Fixture::new();
    let mut app = f.app("Started processes", &[("build", STARTS_CHILDREN)]);
    app.shell = shell;
    app.action_mut("build").unwrap().child_processes = ChildProcesses::Wait;
    f.store().save_app(&app).unwrap();
    let run = f.start(&app, "build");
    let mut pids: Vec<u32> = wait_for_file(&f.work.join("child.pid"))
        .split_whitespace()
        .map(|pid| pid.parse().unwrap())
        .collect();
    pids.push(
        wait_for_file(&f.work.join("grandchild.pid"))
            .trim()
            .parse()
            .unwrap(),
    );
    let active = !run.wait(Duration::from_millis(1500));
    run.stop();
    let stopped = run.wait(Duration::from_secs(10));
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut survivors: Vec<u32> = pids.clone();
    while !survivors.is_empty() && Instant::now() < deadline {
        survivors.retain(|&pid| process_alive(pid));
        std::thread::sleep(Duration::from_millis(100));
    }
    for pid in &survivors {
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/F"])
            .output();
    }
    assert!(active, "the wait policy must wait for started processes");
    assert!(stopped, "the run did not stop");
    assert_eq!(run.info().status, RunStatus::Stopped);
    assert!(
        survivors.is_empty(),
        "processes {survivors:?} of {pids:?} survived Stop ({shell:?})"
    );
}

#[test]
fn stop_ends_processes_started_by_windows_powershell() {
    assert_stop_ends_started_processes(Shell::Powershell);
}

/// Regression: the Microsoft Store (MSIX-packaged) PowerShell started its children
/// outside the run's job, so Stop and the `wait` policy missed them.
#[test]
fn stop_ends_processes_started_by_store_powershell() {
    let store = runbay::runner::shell::resolve(Shell::Pwsh)
        .ok()
        .filter(|path| {
            path.to_string_lossy()
                .to_ascii_lowercase()
                .contains(r"\windowsapps\")
        });
    if store.is_none() {
        eprintln!("skipped: pwsh.exe does not resolve to the Microsoft Store PowerShell");
        return;
    }
    assert_stop_ends_started_processes(Shell::Pwsh);
}

#[test]
fn success_records_output_history_and_log() {
    let f = Fixture::new();
    let app = f.app(
        "Ok App",
        &[(
            "build",
            "Write-Output 'line one'\n[Console]::Error.WriteLine('warn line')\nWrite-Output 'line two'",
        )],
    );
    let run = f.finish(&app, "build");
    let info = run.info();
    assert_eq!(info.status, RunStatus::Success);
    assert_eq!(info.exit_code, Some(0));
    let lines = run.lines().1;
    assert!(lines.iter().any(|l| l.text == "line one" && !l.stderr));
    assert!(lines.iter().any(|l| l.text == "warn line" && l.stderr));
    let log = std::fs::read_to_string(info.log_path.as_ref().unwrap()).unwrap();
    assert!(log.contains("line two"));
    let records = f.store().history(&app.id).read().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].status, RunStatus::Success);
    assert_eq!(records[0].run_id, info.run_id);
}

#[test]
fn failure_keeps_exit_code() {
    let f = Fixture::new();
    let app = f.app("Fail App", &[("build", "Write-Output 'oops'\nexit 3")]);
    let run = f.finish(&app, "build");
    assert_eq!(run.info().status, RunStatus::Failed);
    assert_eq!(run.info().exit_code, Some(3));
}

#[test]
fn keeping_a_single_use_action_preserves_its_script_and_logs_the_run() {
    let f = Fixture::new();
    let mut app = f.app("Keep one-off", &[]);
    let mut action = ActionDef::new(ActionKind::Custom, &Settings::default());
    action.single_use = true;
    action.position.visible = false;
    action.retention = Retention::Off;
    app.actions.items.push(action);
    f.store().write_script(&mut app, "custom", "while (-not (Test-Path done.flag)) { Start-Sleep -Milliseconds 50 }; Write-Output 'kept'").unwrap();
    f.store().save_app(&app).unwrap();
    let mut request = RunRequest::ui(&app.id, "custom");
    request.single_use = true;
    let StartOutcome::Started(run) = f.manager.start(request).unwrap() else {
        panic!("one-off did not start");
    };
    app.action_mut("custom").unwrap().single_use = false;
    f.store().save_app(&app).unwrap();
    std::fs::write(f.work.join("done.flag"), "done").unwrap();
    assert!(run.wait(Duration::from_secs(12)));
    assert_eq!(run.info().status, RunStatus::Success);
    let run_record = f.store().history(&app.id).read().unwrap().pop().unwrap();
    assert!(run_record.single_use);
    assert!(f.store().history(&app.id).log_path(&run_record).exists());
    let runbay::data::LoadedApp::Ok(kept) = f.store().load_app(&app.id) else {
        panic!("app missing");
    };
    let kept_action = kept.action("custom").unwrap();
    assert!(!kept_action.single_use && !kept_action.position.visible);
    assert!(f.store().script_path(&kept, "custom").unwrap().exists());
}

#[test]
fn startup_removes_single_use_actions_and_retains_stopped_history() {
    let f = Fixture::new();
    let mut app = f.app("Interrupted one-off", &[]);
    let mut action = ActionDef::new(ActionKind::Custom, &Settings::default());
    action.single_use = true;
    action.position.visible = false;
    app.actions.items.push(action);
    f.store()
        .write_script(&mut app, "custom", "Write-Output once")
        .unwrap();
    f.store().save_app(&app).unwrap();
    let start = chrono::Local::now().fixed_offset();
    let history = f.store().history(&app.id);
    history
        .append(&runbay::data::RunRecord {
            archived: false,
            pipeline: false,
            run_id: "interrupted".into(),
            action_id: "custom".into(),
            start,
            end: None,
            exit_code: None,
            status: RunStatus::Running,
            source: runbay::data::Source::Mcp,
            agent: Some("Test agent".into()),
            log: "interrupted.log".into(),
            single_use: true,
            action_name: Some("New action".into()),
        })
        .unwrap();
    f.manager.startup_cleanup();
    let runbay::data::LoadedApp::Ok(app) = f.store().load_app(&app.id) else {
        panic!("app missing");
    };
    assert!(app.action("custom").is_none());
    assert!(
        !f.store()
            .app_dir(&app.id)
            .join("actions/custom.ps1")
            .exists()
    );
    let records = history.read().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].status, RunStatus::Stopped);
}

#[test]
fn child_process_policy_preserves_script_exit_and_active_stop() {
    let f = Fixture::new();
    let mut reusable = Command::new("ping.exe")
        .args(["-n", "30", "127.0.0.1"])
        .stdout(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .unwrap();
    let script = concat!(
        "$helper = Start-Process -FilePath (Get-Process -Id $PID).Path -ArgumentList '-NoProfile','-Command','Start-Sleep 30' -PassThru -WindowStyle Hidden\n",
        "Set-Content -Path helper.pid -Value $helper.Id\n",
        "Write-Output 'script complete'\nexit 7"
    );
    let mut app = f.app("Child policies", &[("build", script)]);
    let pid_path = f.work.join("helper.pid");
    for policy in [
        ChildProcesses::Wait,
        ChildProcesses::Terminate,
        ChildProcesses::Keep,
    ] {
        app.action_mut("build").unwrap().child_processes = policy;
        f.store().save_app(&app).unwrap();
        if pid_path.exists() {
            std::fs::remove_file(&pid_path).unwrap();
        }
        let run = f.start(&app, "build");
        let pid = wait_for_file(&pid_path).trim().parse().unwrap();
        if policy == ChildProcesses::Wait {
            assert!(!run.wait(Duration::from_millis(500)));
            assert!(process_alive(pid));
            run.stop();
            assert!(run.wait(Duration::from_secs(8)));
            assert_eq!(run.info().status, RunStatus::Stopped);
            assert!(
                reusable.try_wait().unwrap().is_none(),
                "Stop must leave an independently launched helper running"
            );
        } else {
            assert!(run.wait(Duration::from_secs(8)));
            assert_eq!(run.info().exit_code, Some(7));
            assert_eq!(run.info().status, RunStatus::Failed);
            assert!(texts(&run).iter().any(|line| line == "script complete"));
        }
        if policy == ChildProcesses::Keep {
            run.stop();
            let alive = process_alive(pid);
            let _ = std::process::Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/F"])
                .output();
            assert!(alive, "a completed run does not own a retained child");
        } else {
            assert!(!process_alive(pid));
        }
    }
    let _ = reusable.kill();
    let _ = reusable.wait();
}

#[test]
fn ui_agent_warning_overrides_reject_and_stops_the_active_runs() {
    use runbay::data::Source;
    let f = Fixture::new();
    let mut app = f.app(
        "Agent warning",
        &[("build", "Write-Output build"), ("run", "Start-Sleep 30")],
    );
    app.action_mut("build").unwrap().when_running = WhenRunning::Reject;
    f.store().save_app(&app).unwrap();
    let mut remote = RunRequest::ui(&app.id, "run");
    remote.source = Source::Mcp;
    remote.agent = Some("Test Agent".into());
    let StartOutcome::Started(active) = f.manager.start(remote).unwrap() else {
        panic!("agent run should start")
    };
    let mut click = RunRequest::ui(&app.id, "build");
    assert!(matches!(
        f.manager.start(click.clone()).unwrap(),
        StartOutcome::NeedsDecision { .. }
    ));
    click.override_rule = true;
    click.decision = Some(WhenRunning::Restart);
    let StartOutcome::Started(run) = f.manager.start(click).unwrap() else {
        panic!("GUI answer should override reject")
    };
    assert_eq!(active.info().status, RunStatus::Stopped);
    assert!(run.wait(Duration::from_secs(10)));
    assert_eq!(run.info().status, RunStatus::Success);
}

#[test]
fn persistent_custom_action_uses_steady_status_until_stopped() {
    let f = Fixture::new();
    let mut app = f.app("Custom indicators", &[("run", "Start-Sleep 30")]);
    for persistent in [false, true] {
        let mut action = ActionDef::new(ActionKind::Custom, &Settings::default());
        action.persistent = persistent;
        app.actions.items.push(action);
        f.store()
            .write_script(&mut app, "custom", "Start-Sleep 30")
            .unwrap();
        f.store().save_app(&app).unwrap();
        let run = f.start(&app, "custom");
        assert_eq!(run.info().is_busy(), !persistent);
        assert_eq!(run.info().status, RunStatus::Running);
        run.stop();
        assert!(run.wait(Duration::from_secs(8)));
        assert_eq!(run.info().status, RunStatus::Stopped);
        assert!(!run.info().is_busy());
        app.actions.items.pop();
    }
}

#[test]
fn script_error_fails() {
    let f = Fixture::new();
    let app = f.app("Throw App", &[("build", "throw 'broken'")]);
    let run = f.finish(&app, "build");
    assert_eq!(run.info().status, RunStatus::Failed);
    assert!(
        run.lines()
            .1
            .iter()
            .any(|l| l.stderr && l.text.contains("broken"))
    );
}

#[test]
fn environment_working_directory_and_utf8() {
    let f = Fixture::new();
    let mut app = f.app(
        "Env App",
        &[(
            "build",
            "Write-Output \"FOO=$env:FOO\"\nWrite-Output \"BAR=$env:BAR\"\n\
             Write-Output \"APP=$env:RUNBAY_APP_ID ACTION=$env:RUNBAY_ACTION_ID\"\n\
             Write-Output \"RUN=$env:RUNBAY_RUN_ID\"\nWrite-Output \"DIR=$((Get-Location).Path)\"\n\
             Write-Output 'héllo ✓ 日本'",
        )],
    );
    app.env.insert("FOO".into(), "app".into());
    app.env.insert("BAR".into(), "app".into());
    let sub = f.work.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let action = app.action_mut("build").unwrap();
    action.env.insert("BAR".into(), "action".into());
    action.working_directory = Some(sub.to_string_lossy().into_owned());
    f.store().save_app(&app).unwrap();

    let run = f.finish(&app, "build");
    let lines = texts(&run);
    assert!(lines.contains(&"FOO=app".to_string()), "{lines:?}");
    assert!(lines.contains(&"BAR=action".to_string()), "{lines:?}");
    assert!(
        lines.contains(&format!("APP={} ACTION=build", app.id)),
        "{lines:?}"
    );
    assert!(
        lines.contains(&format!("RUN={}", run.info().run_id)),
        "{lines:?}"
    );
    // Compare canonical paths: temp folders may be reported in their 8.3 short form.
    let dir = lines
        .iter()
        .find_map(|l| l.strip_prefix("DIR="))
        .expect("DIR line");
    assert_eq!(
        std::fs::canonicalize(dir).unwrap(),
        std::fs::canonicalize(&sub).unwrap(),
        "{lines:?}"
    );
    assert!(lines.contains(&"héllo ✓ 日本".to_string()), "{lines:?}");
}

#[test]
fn missing_working_directory_fails_clearly() {
    let f = Fixture::new();
    let mut app = f.app("Nowhere", &[("build", "Write-Output 'x'")]);
    app.working_directory = f.work.join("missing").to_string_lossy().into_owned();
    f.store().save_app(&app).unwrap();
    let run = f.finish(&app, "build");
    assert_eq!(run.info().status, RunStatus::Failed);
    assert!(
        texts(&run)
            .iter()
            .any(|l| l.contains("working directory") && l.contains("does not exist"))
    );
}

#[test]
fn action_without_script_does_not_start() {
    let f = Fixture::new();
    let app = f.app("Empty", &[]);
    assert!(f.manager.start(RunRequest::ui(&app.id, "build")).is_err());
    assert!(
        f.manager
            .start(RunRequest::ui(&app.id, "build-run"))
            .is_err()
    );
}

#[test]
fn stop_kills_the_whole_process_tree() {
    let f = Fixture::new();
    let pid_file = f.work.join("child.pid");
    let script = format!(
        "$p = Start-Process -FilePath (Get-Process -Id $PID).Path -ArgumentList '-NoProfile','-Command','Start-Sleep 120' -PassThru -WindowStyle Hidden\n\
         Set-Content -Path '{}' -Value $p.Id\nStart-Sleep 120",
        pid_file.display()
    );
    let app = f.app("Tree", &[("run", &script)]);
    let run = f.start(&app, "run");
    let pid: u32 = wait_for_file(&pid_file).trim().parse().unwrap();
    assert!(process_alive(pid));
    assert!(f.manager.stop(&run.info().run_id));
    assert!(run.wait(Duration::from_secs(20)));
    assert_eq!(run.info().status, RunStatus::Stopped);
    std::thread::sleep(Duration::from_millis(300));
    assert!(!process_alive(pid), "the child process survived Stop");
}

#[test]
fn run_lasts_while_started_process_lives() {
    let f = Fixture::new();
    let script = "Start-Process -FilePath (Get-Process -Id $PID).Path -ArgumentList '-NoProfile','-Command','Start-Sleep 3' -WindowStyle Hidden\nWrite-Output 'launched'";
    let app = f.app("Launcher", &[("run", script)]);
    let started = Instant::now();
    let run = f.finish(&app, "run");
    assert_eq!(run.info().status, RunStatus::Success);
    assert!(started.elapsed() >= Duration::from_secs(3));
}

#[test]
fn build_run_skips_run_when_build_fails() {
    let f = Fixture::new();
    let marker = f.work.join("ran.txt");
    let run_script = format!("Set-Content -Path '{}' -Value ran", marker.display());
    let app = f.app(
        "Skip",
        &[
            ("build", "Write-Output 'building'\nexit 2"),
            ("run", &run_script),
        ],
    );
    let run = f.finish(&app, "build-run");
    let info = run.info();
    assert_eq!(info.status, RunStatus::Failed);
    assert_eq!(info.exit_code, Some(2));
    assert_eq!(info.phase, runbay::data::ActionKind::Build);
    assert!(!info.is_busy());
    assert!(!marker.exists(), "the run script ran after a failed build");
    let lines = texts(&run);
    assert!(lines.iter().any(|l| l.contains("── Build ──")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("skipped")), "{lines:?}");
    let records = f.store().history(&app.id).read().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].action_id, "build-run");
}

#[test]
fn build_run_switches_from_busy_to_run_lamp() {
    use runbay::data::ActionKind;
    use runbay::runner::RunEvent;
    let f = Fixture::new();
    let (tx, rx) = std::sync::mpsc::channel();
    f.manager.subscribe(move |event| {
        if let RunEvent::Started(info) | RunEvent::PhaseChanged(info) = event {
            tx.send(info.clone()).unwrap();
        }
    });
    let app = f.app(
        "Phases",
        &[
            ("build", "Write-Output 'built'"),
            ("run", "Write-Output 'running'"),
        ],
    );
    let run = f.finish(&app, "build-run");
    let phases: Vec<_> = rx.try_iter().collect();
    assert_eq!(phases.len(), 2);
    assert!(phases.iter().all(|info| info.kind == ActionKind::BuildRun));
    assert_eq!(phases[0].phase, ActionKind::Build);
    assert!(phases[0].is_busy());
    assert_eq!(phases[1].phase, ActionKind::Run);
    assert!(!phases[1].is_busy());
    assert_eq!(run.info().status, RunStatus::Success);
    assert!(!run.info().is_busy());
}

#[test]
fn standalone_build_and_run_have_distinct_activity_indicators() {
    use runbay::data::ActionKind;
    use runbay::runner::RunEvent;
    let f = Fixture::new();
    let (tx, rx) = std::sync::mpsc::channel();
    f.manager.subscribe(move |event| {
        if let RunEvent::Started(info) = event {
            tx.send(info.clone()).unwrap();
        }
    });
    let app = f.app(
        "Indicators",
        &[
            ("build", "Write-Output 'built'"),
            ("run", "Write-Output 'running'"),
        ],
    );
    f.finish(&app, "build");
    f.finish(&app, "run");
    let build = rx.recv_timeout(Duration::from_secs(1)).unwrap();
    let run = rx.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!(build.phase, ActionKind::Build);
    assert!(build.is_busy());
    assert_eq!(run.phase, ActionKind::Run);
    assert!(!run.is_busy());
}

#[test]
fn build_run_runs_both_steps() {
    let f = Fixture::new();
    let app = f.app(
        "Both",
        &[("build", "Write-Output 'b'"), ("run", "Write-Output 'r'")],
    );
    let run = f.finish(&app, "build-run");
    assert_eq!(run.info().status, RunStatus::Success);
    let lines = texts(&run);
    let b = lines.iter().position(|l| l == "b").unwrap();
    let r = lines.iter().position(|l| l == "r").unwrap();
    assert!(b < r);
}

#[test]
fn when_running_rules() {
    let f = Fixture::new();
    let mut app = f.app(
        "Busy",
        &[("run", "Start-Sleep 30"), ("build", "Write-Output 'built'")],
    );
    let first = f.start(&app, "run");

    // ask (default): needs a decision.
    assert!(matches!(
        f.manager.start(RunRequest::ui(&app.id, "build")).unwrap(),
        StartOutcome::NeedsDecision { active } if active.len() == 1
    ));

    // reject.
    app.action_mut("build").unwrap().when_running = WhenRunning::Reject;
    f.store().save_app(&app).unwrap();
    let mut req = RunRequest::ui(&app.id, "build");
    req.decision = Some(WhenRunning::Parallel);
    assert!(matches!(
        f.manager.start(req.clone()).unwrap(),
        StartOutcome::Rejected { .. }
    ));

    // parallel.
    app.action_mut("build").unwrap().when_running = WhenRunning::Parallel;
    f.store().save_app(&app).unwrap();
    let StartOutcome::Started(parallel) =
        f.manager.start(RunRequest::ui(&app.id, "build")).unwrap()
    else {
        panic!("parallel run did not start")
    };
    assert!(parallel.wait(Duration::from_secs(30)));
    assert!(!first.is_done());

    // ask answered with restart.
    app.action_mut("build").unwrap().when_running = WhenRunning::Ask;
    f.store().save_app(&app).unwrap();
    req.decision = Some(WhenRunning::Restart);
    let StartOutcome::Started(restarted) = f.manager.start(req).unwrap() else {
        panic!("restart did not start")
    };
    assert!(first.is_done());
    assert_eq!(first.info().status, RunStatus::Stopped);
    assert!(restarted.wait(Duration::from_secs(30)));
    assert_eq!(restarted.info().status, RunStatus::Success);
}

#[test]
fn retention_off_writes_nothing_to_disk() {
    let f = Fixture::new();
    let mut app = f.app("Quiet", &[("build", "Write-Output 'mem only'")]);
    app.action_mut("build").unwrap().retention = Retention::Off;
    f.store().save_app(&app).unwrap();
    let run = f.finish(&app, "build");
    assert!(run.info().log_path.is_none());
    assert!(texts(&run).contains(&"mem only".to_string()));
    assert!(f.store().history(&app.id).read().unwrap().is_empty());
    assert!(f.manager.last_for_app(&app.id).is_some());
}

#[test]
fn retention_last_is_applied_after_runs() {
    let f = Fixture::new();
    let mut app = f.app("Keep", &[("build", "Write-Output 'x'")]);
    app.action_mut("build").unwrap().retention = Retention::Last { count: 2 };
    f.store().save_app(&app).unwrap();
    let mut logs = Vec::new();
    for _ in 0..3 {
        logs.push(f.finish(&app, "build").info().log_path.unwrap());
    }
    let records = f.store().history(&app.id).read().unwrap();
    assert_eq!(records.len(), 2);
    assert!(!logs[0].exists());
    assert!(logs[2].exists());
}

#[test]
fn events_are_delivered() {
    use std::sync::{Arc, Mutex};
    let f = Fixture::new();
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    f.manager.subscribe(move |e| {
        let name = match e {
            runbay::runner::RunEvent::Started(_) => "started",
            runbay::runner::RunEvent::PhaseChanged(_) => "phase-changed",
            runbay::runner::RunEvent::StepChanged(_) => "step-changed",
            runbay::runner::RunEvent::Output { .. } => "output",
            runbay::runner::RunEvent::Finished(_) => "finished",
        };
        sink.lock().unwrap().push(name);
    });
    let app = f.app(
        "Events",
        &[("build", "1..5 | ForEach-Object { Write-Output $_ }")],
    );
    f.finish(&app, "build");
    // Finished is emitted right after `done` is set; give it a moment.
    std::thread::sleep(Duration::from_millis(200));
    let events = events.lock().unwrap();
    assert_eq!(events.first(), Some(&"started"));
    assert!(events.contains(&"output"));
    assert_eq!(events.last(), Some(&"finished"));
}

/// A step that runs an action of the owner app, or of another app as `app/action`.
fn action_step(id: &str, target: &str) -> Step {
    let (app, action) = match target.split_once('/') {
        Some((app, action)) => (Some(app.to_string()), action),
        None => (None, target),
    };
    Step {
        id: id.into(),
        app,
        action: Some(action.into()),
        ..Step::default()
    }
}

/// An inline step; its script is written by [`Fixture::pipeline`].
fn inline(id: &str, script: &str) -> Step {
    Step {
        id: id.into(),
        name: Some(id.into()),
        script: Some(script.into()),
        ..Step::default()
    }
}

fn parallel(fail_fast: bool, steps: impl IntoIterator<Item = Step>) -> Stage {
    Stage::Parallel(ParallelGroup {
        parallel: steps.into_iter().collect(),
        fail_fast,
    })
}

impl Fixture {
    /// Saves a pipeline action; `script` of an inline step holds its text.
    fn pipeline(&self, app: &mut AppDef, id: &str, stages: Vec<Stage>) {
        let mut action = ActionDef {
            id: id.into(),
            name: id.into(),
            stages,
            ..ActionDef::new(ActionKind::Pipeline, &Settings::default())
        };
        action.position.index = Some(app.actions.next_index("/"));
        let mut scripts = Vec::new();
        for step in action.stages.iter_mut().flat_map(|s| s.steps_mut()) {
            scripts.extend(step.script.take().map(|text| (step.id.clone(), text)));
        }
        app.actions.items.push(action);
        for (step, text) in scripts {
            self.store()
                .write_step_script(app, id, &step, &text)
                .unwrap();
        }
        self.store().save_app(app).unwrap();
    }

    fn run_pipeline(&self, app: &mut AppDef, stages: Vec<Stage>) -> Run {
        self.pipeline(app, "chain", stages);
        self.finish(app, "chain")
    }
}

/// `id:status` of every step.
fn statuses(run: &Run) -> Vec<String> {
    run.info()
        .steps
        .iter()
        .map(|step| format!("{}:{}", step.id, step.status_name()))
        .collect()
}

#[test]
fn pipeline_runs_actions_and_inline_steps_in_order() {
    let f = Fixture::new();
    let mut app = f.app(
        "Order",
        &[
            ("build", "Write-Output 'building'"),
            ("run", "Write-Output 'running'"),
        ],
    );
    let run = f.run_pipeline(
        &mut app,
        vec![
            Stage::Step(action_step("both", "build-run")),
            Stage::Step(inline("check", "Write-Output 'checking'")),
        ],
    );
    let info = run.info();
    assert_eq!((info.status, info.exit_code), (RunStatus::Success, Some(0)));
    assert_eq!(statuses(&run), ["both:success", "check:success"]);
    assert_eq!(
        texts(&run),
        [
            "── Build + Run ──",
            "building",
            "running",
            "── check ──",
            "checking"
        ]
    );
    assert_eq!(info.steps[0].target, "Order › Build + Run");
    assert_eq!(info.steps[1].target, "Inline script");
    assert!(info.steps.iter().all(|step| step.group.is_none()));

    let log = info.log_path.unwrap();
    let steps = History::read_steps(&log);
    assert_eq!(steps[0].lines, [[0, 3]]);
    assert_eq!(steps[1].lines, [[3, 5]]);
    assert_eq!(steps[1].exit_code, Some(0));
    assert!(steps.iter().all(|s| s.start.is_some() && s.end.is_some()));
    assert_eq!(
        run.step_lines(2)
            .1
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>(),
        ["── check ──", "checking"]
    );
    let records = f.store().history(&app.id).read().unwrap();
    assert!(records[0].pipeline);
    assert!(!f.store().app_dir(&app.id).join("pipeline-runs").exists());
}

#[test]
fn pipeline_stops_at_the_first_failure_but_runs_always_steps() {
    let f = Fixture::new();
    let mut app = f.app("Failure", &[]);
    let run = f.run_pipeline(
        &mut app,
        vec![
            Stage::Step(Step {
                continue_on_error: true,
                ..inline("tolerated", "exit 9")
            }),
            Stage::Step(inline("fails", "exit 3")),
            Stage::Step(inline("skipped", "Write-Output 'never'")),
            parallel(
                false,
                [
                    inline("group-skipped", "Write-Output 'never'"),
                    Step {
                        always: true,
                        ..inline("group-always", "Write-Output 'cleaned'")
                    },
                ],
            ),
            Stage::Step(Step {
                always: true,
                ..inline(
                    "report",
                    "Write-Output \"$env:RUNBAY_PIPELINE_STATUS/$env:RUNBAY_PREVIOUS_STEP_STATUS/$env:RUNBAY_PREVIOUS_STEP_EXIT_CODE\"",
                )
            }),
        ],
    );
    let info = run.info();
    assert_eq!((info.status, info.exit_code), (RunStatus::Failed, Some(3)));
    assert_eq!(
        statuses(&run),
        [
            "tolerated:failed",
            "fails:failed",
            "skipped:skipped",
            "group-skipped:skipped",
            "group-always:success",
            "report:success"
        ]
    );
    let lines = texts(&run);
    assert!(!lines.iter().any(|line| line.contains("never")));
    for expected in [
        "── skipped skipped: fails failed with exit code 3 ──",
        "── parallel: group-always ──",
        "[group-always] cleaned",
        "failed/success/0",
    ] {
        assert!(lines.iter().any(|line| line == expected), "{lines:?}");
    }
    assert!(info.steps[2].start.is_none());
    assert_eq!(info.steps[3].group, Some(1));
}

#[test]
fn pipeline_groups_run_at_the_same_time() {
    let f = Fixture::new();
    let mut app = f.app("Parallel", &[]);
    // Each step waits for the file of the other one, so a sequential run would fail.
    let meet = |own: &str, other: &str| {
        format!(
            "New-Item \"$env:RUNBAY_PIPELINE_DIR\\{own}\" | Out-Null
$end = (Get-Date).AddSeconds(30)
while (-not (Test-Path \"$env:RUNBAY_PIPELINE_DIR\\{other}\")) {{
    if ((Get-Date) -gt $end) {{ exit 1 }}
    Start-Sleep -Milliseconds 50
}}
Write-Output 'met {other}'"
        )
    };
    let run = f.run_pipeline(
        &mut app,
        vec![parallel(
            false,
            [inline("a", &meet("a", "b")), inline("b", &meet("b", "a"))],
        )],
    );
    assert_eq!(run.info().status, RunStatus::Success, "{:?}", texts(&run));
    let lines = texts(&run);
    assert_eq!(lines[0], "── parallel: a, b ──");
    assert!(lines.contains(&"[a] met b".to_string()));
    assert!(lines.contains(&"[b] met a".to_string()));
    let of_a = run.step_lines(1).1;
    assert!(!of_a.is_empty() && of_a.iter().all(|line| line.text.starts_with("[a] ")));
}

#[test]
fn pipeline_group_failure_respects_fail_fast() {
    for fail_fast in [false, true] {
        let f = Fixture::new();
        let mut app = f.app("Group", &[]);
        // The failing step waits until the other one is running.
        let fails = "while (-not (Test-Path \"$env:RUNBAY_PIPELINE_DIR\\ready\")) { Start-Sleep -Milliseconds 50 }
exit 4";
        let slow = format!(
            "New-Item \"$env:RUNBAY_PIPELINE_DIR\\ready\" | Out-Null
Start-Sleep {}
Write-Output 'slow done'",
            if fail_fast { 60 } else { 2 }
        );
        let started = Instant::now();
        let run = f.run_pipeline(
            &mut app,
            vec![
                parallel(fail_fast, [inline("fails", fails), inline("slow", &slow)]),
                Stage::Step(Step {
                    always: true,
                    ..inline(
                        "after",
                        "Write-Output \"$env:RUNBAY_PREVIOUS_STEP_STATUS/$env:RUNBAY_PREVIOUS_STEP_EXIT_CODE\"",
                    )
                }),
            ],
        );
        let info = run.info();
        assert_eq!((info.status, info.exit_code), (RunStatus::Failed, Some(4)));
        let slow = if fail_fast {
            "slow:stopped"
        } else {
            "slow:success"
        };
        assert_eq!(statuses(&run), ["fails:failed", slow, "after:success"]);
        assert!(texts(&run).contains(&"failed/4".to_string()));
        assert!(!fail_fast || started.elapsed() < Duration::from_secs(45));
    }
}

#[test]
fn pipeline_step_timeout_fails_and_ends_its_processes() {
    let f = Fixture::new();
    let mut app = f.app("Timeout", &[]);
    let run = f.run_pipeline(
        &mut app,
        vec![
            Stage::Step(Step {
                timeout_seconds: Some(4),
                ..inline(
                    "slow",
                    "$PID | Set-Content slow.pid; Write-Output 'waiting'; Start-Sleep 120",
                )
            }),
            Stage::Step(inline("next", "Write-Output 'never'")),
        ],
    );
    let info = run.info();
    assert_eq!((info.status, info.exit_code), (RunStatus::Failed, None));
    assert_eq!(statuses(&run), ["slow:failed", "next:skipped"]);
    let lines = texts(&run);
    assert!(lines.contains(&"── slow timed out after 4 s ──".to_string()));
    assert!(lines.contains(&"── next skipped: slow failed ──".to_string()));
    let pid = std::fs::read_to_string(f.work.join("slow.pid")).unwrap();
    assert!(!process_alive(pid.trim().parse().unwrap()));
}

#[test]
fn stopping_a_pipeline_ends_every_step_and_skips_the_rest() {
    let f = Fixture::new();
    let mut app = f.app("Stop", &[]);
    let waits = |id: &str| inline(id, &format!("$PID | Set-Content {id}.pid; Start-Sleep 120"));
    f.pipeline(
        &mut app,
        "chain",
        vec![
            parallel(false, [waits("one"), waits("two")]),
            Stage::Step(Step {
                always: true,
                ..inline("always", "Write-Output 'never'")
            }),
        ],
    );
    let run = f.start(&app, "chain");
    let pids = ["one", "two"].map(|id| wait_for_file(&f.work.join(format!("{id}.pid"))));
    assert!(run.info().is_busy());
    assert!(f.store().app_dir(&app.id).join("pipeline-runs").exists());
    run.stop();
    assert!(run.wait(Duration::from_secs(15)));
    assert_eq!(run.info().status, RunStatus::Stopped);
    assert_eq!(
        statuses(&run),
        ["one:stopped", "two:stopped", "always:skipped"]
    );
    assert!(texts(&run).contains(&"── always skipped: the pipeline was stopped ──".to_string()));
    for pid in pids {
        assert!(!process_alive(pid.trim().parse().unwrap()));
    }
    assert!(!f.store().app_dir(&app.id).join("pipeline-runs").exists());
}

#[test]
fn pipeline_steps_combine_target_pipeline_and_step_settings() {
    let f = Fixture::new();
    let print = "Write-Output \"$((Get-Location).Path)|$env:FROM_APP|$env:FROM_ACTION|$env:SHARED|$env:RUNBAY_APP_ID/$env:RUNBAY_ACTION_ID|$env:RUNBAY_STEP_ID $env:RUNBAY_STEP_INDEX/$env:RUNBAY_STEP_COUNT|$env:RUNBAY_RUN_ID|$env:RUNBAY_PREVIOUS_STEP_STATUS\"";
    let mut other = f.app("Other", &[("build", print)]);
    let other_dir = f.work.join("other");
    let override_dir = f.work.join("override");
    for dir in [&other_dir, &override_dir] {
        std::fs::create_dir_all(dir).unwrap();
    }
    other.working_directory = other_dir.to_string_lossy().into_owned();
    other.env = [("FROM_APP", "app"), ("SHARED", "app")]
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .into();
    other.action_mut("build").unwrap().env = [("FROM_ACTION", "action"), ("SHARED", "action")]
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .into();
    f.store().save_app(&other).unwrap();
    let mut app = f.app("Owner", &[]);
    f.pipeline(
        &mut app,
        "chain",
        vec![
            Stage::Step(action_step("plain", "other/build")),
            Stage::Step(Step {
                working_directory: Some(override_dir.to_string_lossy().into_owned()),
                env: [("SHARED".to_string(), "step".to_string())].into(),
                ..action_step("changed", "other/build")
            }),
            Stage::Step(inline(
                "write",
                "Set-Content \"$env:RUNBAY_PIPELINE_DIR\\note\" 'from the first step'",
            )),
            Stage::Step(inline(
                "read",
                &format!("Get-Content \"$env:RUNBAY_PIPELINE_DIR\\note\"\n{print}"),
            )),
        ],
    );
    app.action_mut("chain").unwrap().env = [("SHARED".to_string(), "pipeline".to_string())].into();
    f.store().save_app(&app).unwrap();
    let run = f.finish(&app, "chain");
    let id = run.id();
    // Compare canonical paths: temp folders may be reported in their 8.3 short form.
    let canonical = |dir: &Path| std::fs::canonicalize(dir).unwrap().display().to_string();
    let lines: Vec<String> = texts(&run)
        .into_iter()
        .map(|text| match text.split_once('|') {
            Some((dir, rest)) if Path::new(dir).is_dir() => {
                format!("{}|{rest}", canonical(Path::new(dir)))
            }
            _ => text,
        })
        .collect();
    let line = |dir: &Path, rest: &str| format!("{}|{rest}", canonical(dir));
    for expected in [
        line(
            &other_dir,
            &format!("app|action|pipeline|other/build|plain 1/4|{id}|"),
        ),
        line(
            &override_dir,
            &format!("app|action|step|other/build|changed 2/4|{id}|success"),
        ),
        "from the first step".to_string(),
        line(
            &f.work,
            &format!("||pipeline|owner/chain|read 4/4|{id}|success"),
        ),
    ] {
        assert!(lines.contains(&expected), "{expected}\n{lines:#?}");
    }
    // The run belongs to the owner only.
    assert!(f.store().history("other").read().unwrap().is_empty());
    assert_eq!(f.store().history("owner").read().unwrap().len(), 1);
    assert!(f.manager.last_for_app("other").is_none());
}

#[test]
fn pipeline_start_checks_every_involved_app() {
    let f = Fixture::new();
    let mut other = f.app(
        "Other",
        &[("build", "Write-Output 'ok'"), ("run", "Start-Sleep 60")],
    );
    let mut app = f.app("Owner", &[]);
    f.pipeline(
        &mut app,
        "chain",
        vec![
            Stage::Step(inline("wait", "Start-Sleep 60")),
            Stage::Step(action_step("build", "other/build")),
        ],
    );
    let busy = f.start(&other, "run");
    let request = RunRequest::ui(&app.id, "chain");
    let StartOutcome::NeedsDecision { active } = f.manager.start(request.clone()).unwrap() else {
        panic!("the pipeline must ask for the busy app");
    };
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].app_id, "other");

    other.action_mut("build").unwrap().when_running = WhenRunning::Reject;
    f.store().save_app(&other).unwrap();
    for decision in [None, Some(WhenRunning::Parallel)] {
        let request = RunRequest {
            decision,
            ..request.clone()
        };
        assert!(matches!(
            f.manager.start(request).unwrap(),
            StartOutcome::Rejected { .. }
        ));
    }
    assert_eq!(f.manager.active().len(), 1, "nothing was started");
    busy.stop();
    assert!(busy.wait(Duration::from_secs(15)));

    // While it runs, the pipeline is an active run of both apps.
    let run = f.start(&app, "chain");
    for id in ["owner", "other"] {
        assert_eq!(f.manager.active_for_app(id).len(), 1);
    }
    assert!(run.info().uses(&other, other.action("build").unwrap()));
    assert!(!run.info().uses(&other, other.action("run").unwrap()));
    assert!(matches!(
        f.manager.start(RunRequest::ui("other", "run")).unwrap(),
        StartOutcome::NeedsDecision { .. }
    ));
    run.stop();
    assert!(run.wait(Duration::from_secs(15)));
}

#[test]
fn pipeline_with_a_broken_step_does_not_start() {
    let f = Fixture::new();
    let mut app = f.app("Broken", &[("build", "Write-Output 'never'")]);
    for (index, (target, message)) in [
        ("missing/build", "there is no app \"missing\""),
        ("gone", "has no action \"gone\""),
        ("run", "has no script"),
        ("build-run", "needs a Run script"),
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("chain-{index}");
        f.pipeline(
            &mut app,
            &id,
            vec![
                Stage::Step(action_step("first", "build")),
                Stage::Step(action_step("second", target)),
            ],
        );
        let error = match f.manager.start(RunRequest::ui(&app.id, &id)) {
            Err(error) => format!("{error:#}"),
            Ok(_) => panic!("{target} started"),
        };
        assert!(
            error.contains("step \"second\" cannot run") && error.contains(message),
            "{error}"
        );
    }
    f.pipeline(&mut app, "empty", Vec::new());
    assert!(f.manager.start(RunRequest::ui(&app.id, "empty")).is_err());
    assert!(f.manager.active().is_empty());
    assert!(f.store().history(&app.id).read().unwrap().is_empty());
}

#[test]
fn pipeline_step_changes_are_reported() {
    let f = Fixture::new();
    let mut app = f.app("Events", &[]);
    f.pipeline(
        &mut app,
        "chain",
        vec![
            Stage::Step(inline("fails", "exit 1")),
            Stage::Step(inline("rest", "exit 0")),
        ],
    );
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = seen.clone();
    f.manager.subscribe(move |event| {
        if let runbay::runner::RunEvent::StepChanged(info) = event {
            sink.lock().unwrap().push(
                info.steps
                    .iter()
                    .map(|step| step.status_name())
                    .collect::<Vec<_>>()
                    .join(","),
            );
        }
    });
    f.finish(&app, "chain");
    assert_eq!(
        *seen.lock().unwrap(),
        ["running,pending", "failed,pending", "failed,skipped"]
    );
}
