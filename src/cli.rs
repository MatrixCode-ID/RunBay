//! The command-line interface: `RunBay.exe run <app> <action>` and related commands.
//!
//! Commands are sent to the running RunBay, which is started when needed, so runs show up
//! in the window and in Action History like any other run.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;

use crate::ansi;
use crate::ipc::protocol::{CliCommand, OutputText};
use crate::ipc::{Hello, PROTOCOL_VERSION, Reply, pipe};
use crate::mcp::{BridgeOptions, START_TIMEOUT};
use crate::platform::console;

/// Exit code for a command line that cannot be understood.
const EXIT_USAGE: i32 = 2;
/// Exit code when RunBay could not do what was asked; no script failed.
const EXIT_REFUSED: i32 = 125;

/// Marks the command file as RunBay's own, so another program's file is never replaced.
const SHIM_MARK: &str = "rem Created by RunBay install-cli";

const HELP: &str = "\
Runs the actions of your RunBay apps from a terminal.

Usage:
  runbay run <app> <action> [--if-running restart|parallel] [--no-wait]
  runbay list [<app>]
  runbay stop <app> [<action>]
  runbay install-cli [<folder>]
  runbay --help | --version

Commands:
  run          Run a saved action in RunBay and show its output until it ends.
               RunBay is started first when it is not running.
                 --if-running  What to do when the app is already running and the
                               action asks: restart or parallel.
                 --no-wait     Return at once and print the run id.
  list         Show the apps, or one app, with the ids and names of their actions.
  stop         Stop the active runs of an app, or of one of its actions.
  install-cli  Create the command 'runbay' for terminals. The default folder is
               %LOCALAPPDATA%\\Microsoft\\WindowsApps, which is on the PATH.

Give apps and actions by id or name. Put names with spaces in quotes.
Ctrl+C stops watching; the run continues in RunBay. Use stop to end it.

Exit codes of run: 0 success, the exit code of the script when it fails, 1 stopped,
2 wrong command line, 125 RunBay could not start the action.
";

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Help,
    Version,
    Install(Option<String>),
    Send(CliCommand),
}

/// Whether an argument of `RunBay.exe` starts a command instead of the window.
pub fn is_command(arg: &str) -> bool {
    !arg.starts_with('-') || matches!(arg, "--help" | "-h" | "--version" | "-V")
}

fn parse(args: &[String]) -> Result<Command> {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        return Ok(Command::Help);
    }
    let (name, rest) = args.split_first().context("a command is missing")?;
    let mut values = Vec::new();
    let mut wait = true;
    let mut if_running = None;
    let mut rest = rest.iter();
    while let Some(arg) = rest.next() {
        let (option, inline) = match arg.split_once('=') {
            Some((option, value)) if arg.starts_with("--") => (option, Some(value.to_owned())),
            _ => (arg.as_str(), None),
        };
        match option {
            "--no-wait" if name == "run" && inline.is_none() => wait = false,
            "--if-running" if name == "run" => {
                let value = inline.or_else(|| rest.next().cloned()).unwrap_or_default();
                ensure!(
                    matches!(value.as_str(), "restart" | "parallel"),
                    "--if-running needs restart or parallel"
                );
                if_running = Some(value);
            }
            _ if option.starts_with('-') => bail!("unknown option {arg}"),
            _ => values.push(arg.clone()),
        }
    }
    let mut values = values.into_iter();
    let command = match name.as_str() {
        "help" => Command::Help,
        "--version" | "-V" => Command::Version,
        "run" => Command::Send(CliCommand::Run {
            app: values.next().context("run needs an app and an action")?,
            action: values.next().context("run needs an action")?,
            if_running,
            wait,
        }),
        "list" => Command::Send(CliCommand::List { app: values.next() }),
        "stop" => Command::Send(CliCommand::Stop {
            app: values.next().context("stop needs an app")?,
            action: values.next(),
        }),
        "install-cli" => Command::Install(values.next()),
        other => bail!("unknown command {other}"),
    };
    if let Some(extra) = values.next() {
        bail!("unexpected \"{extra}\"; put names with spaces in quotes");
    }
    Ok(command)
}

/// Runs one command and returns the exit code of the process.
pub fn run(args: &[String], options: &BridgeOptions) -> i32 {
    console::attach_to_terminal();
    let command = match parse(args) {
        Ok(command) => command,
        Err(e) => {
            eprint(&format!(
                "RunBay: {e:#}\nUse 'runbay --help' to see the commands."
            ));
            return EXIT_USAGE;
        }
    };
    let result = match command {
        Command::Help => print(HELP.trim_end()).map(|()| 0),
        Command::Version => print(&format!("RunBay {}", crate::VERSION)).map(|()| 0),
        Command::Install(folder) => install(folder).map(|()| 0),
        Command::Send(command) => send(command, options),
    };
    result.unwrap_or_else(|e| {
        eprint(&format!("RunBay: {e:#}"));
        EXIT_REFUSED
    })
}

fn print(text: &str) -> Result<()> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{text}")?;
    out.flush()?;
    Ok(())
}

/// Messages of RunBay itself go to stderr, so stdout holds only output and results.
fn eprint(text: &str) {
    let _ = writeln!(std::io::stderr().lock(), "{text}");
}

fn send(command: CliCommand, options: &BridgeOptions) -> Result<i32> {
    let deadline = Instant::now() + START_TIMEOUT;
    let mut file = match pipe::connect(&options.pipe_name, pipe::remaining_ms(deadline))? {
        Some(file) => file,
        None => {
            eprint("Starting RunBay...");
            options.start_gui(deadline)?
        }
    };
    let mut hello = serde_json::to_string(&Hello::Cli {
        protocol: PROTOCOL_VERSION,
        command: command.clone(),
    })?;
    hello.push('\n');
    file.write_all(hello.as_bytes())?;

    let printer = Printer::new();
    let mut started = false;
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).unwrap_or_default() == 0 {
            printer.reset();
            if started {
                bail!("RunBay closed before the run ended");
            }
            bail!(
                "the running RunBay does not know this command; it may be an older version. Restart RunBay and try again"
            );
        }
        match serde_json::from_str(&line).context("cannot read the answer of RunBay")? {
            Reply::Started {
                run_id,
                app,
                action,
            } => {
                started = true;
                eprint(&format!("Running {action} of {app} ({run_id})"));
            }
            Reply::Output { skipped, lines } => {
                if skipped > 0 {
                    printer.reset();
                    eprint(&format!(
                        "[{skipped} lines skipped; the log in RunBay has all of them]"
                    ));
                }
                printer.print(&lines)?;
            }
            Reply::Result { value } => {
                printer.reset();
                return finish(&command, &value);
            }
            Reply::Error { message } | Reply::Refused { error: message } => {
                printer.reset();
                bail!(message);
            }
            Reply::Welcome { .. } | Reply::Progress { .. } => {}
        }
    }
}

/// Writes run output to the stream it came from, with colors only for a terminal.
struct Printer {
    colors: [bool; 2],
}

impl Printer {
    fn new() -> Self {
        let allowed = std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty());
        Self {
            colors: [false, true].map(|stderr| allowed && console::enable_colors(stderr)),
        }
    }

    fn print(&self, lines: &[OutputText]) -> Result<()> {
        // Lines of one stream are written together; the streams keep their order.
        for group in lines.chunk_by(|a, b| a.stderr == b.stderr) {
            let stderr = group[0].stderr;
            let mut text = String::new();
            for line in group {
                if self.colors[usize::from(stderr)] {
                    text.push_str(&line.text);
                } else {
                    text.push_str(&ansi::strip(&line.text));
                }
                text.push('\n');
            }
            if stderr {
                std::io::stderr().lock().write_all(text.as_bytes())?;
            } else {
                let mut out = std::io::stdout().lock();
                out.write_all(text.as_bytes())?;
                out.flush()?;
            }
        }
        Ok(())
    }

    /// Ends a color that the last line left on.
    fn reset(&self) {
        if self.colors[0] {
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(b"\x1b[0m").and_then(|()| out.flush());
        }
    }
}

fn finish(command: &CliCommand, value: &Value) -> Result<i32> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    match command {
        CliCommand::List { .. } => {
            for app in value["apps"].as_array().into_iter().flatten() {
                if let Some(error) = app["error"].as_str() {
                    print(&format!("{} (cannot be loaded: {error})", text(&app["id"])))?;
                    continue;
                }
                print(&format!("{} ({})", text(&app["name"]), text(&app["id"])))?;
                let actions = app["actions"].as_array().cloned().unwrap_or_default();
                let width = actions
                    .iter()
                    .map(|action| text(&action["id"]).chars().count())
                    .max()
                    .unwrap_or_default();
                for action in &actions {
                    let running = if action["running"] == true {
                        "  [running]"
                    } else {
                        ""
                    };
                    print(&format!(
                        "  {:width$}  {}{running}",
                        text(&action["id"]),
                        text(&action["name"])
                    ))?;
                }
            }
            Ok(0)
        }
        CliCommand::Run { wait: false, .. } => {
            print(&text(&value["run_id"]))?;
            Ok(0)
        }
        CliCommand::Run { .. } => {
            let code = exit_code(value);
            let detail = match text(&value["status"]).as_str() {
                "failed" => format!("failed with exit code {code}"),
                "success" => "succeeded".to_owned(),
                status => status.to_owned(),
            };
            eprint(&format!(
                "{} of {} {detail} after {:.1} s",
                text(&value["action"]),
                text(&value["app"]),
                value["duration_seconds"].as_f64().unwrap_or_default()
            ));
            Ok(code)
        }
        CliCommand::Stop { .. } => {
            let runs = value["runs"].as_array().cloned().unwrap_or_default();
            if runs.is_empty() {
                eprint(&format!("Nothing is running in {}", text(&value["app"])));
            }
            for run in &runs {
                eprint(&format!(
                    "Stopped {} of {}",
                    text(&run["action"]),
                    text(&run["app"])
                ));
            }
            Ok(0)
        }
    }
}

/// The exit code of a finished run: never 0 unless it succeeded.
fn exit_code(run: &Value) -> i32 {
    if run["status"] == "success" {
        return 0;
    }
    run["exit_code"]
        .as_i64()
        .map(|code| code as i32)
        .filter(|code| *code != 0 && run["status"] == "failed")
        .unwrap_or(1)
}

/// Creates `runbay.cmd`. A terminal does not wait for a windowed program, but it waits for
/// a command file, and a command file waits for every program it runs.
fn install(folder: Option<String>) -> Result<()> {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let folder = match folder {
        Some(folder) => std::path::absolute(folder)?,
        None => local
            .as_ref()
            .context("LOCALAPPDATA is not set; give a folder")?
            .join(r"Microsoft\WindowsApps"),
    };
    let path = folder.join("runbay.cmd");
    if path.exists() {
        let current = std::fs::read(&path)?;
        ensure!(
            String::from_utf8_lossy(&current).contains(SHIM_MARK),
            "{} belongs to another program; give another folder",
            path.display()
        );
    }
    std::fs::create_dir_all(&folder)?;
    std::fs::write(&path, shim(&std::env::current_exe()?, local.as_deref())?)
        .with_context(|| format!("cannot write {}", path.display()))?;
    print(&format!("Created {}", path.display()))?;
    let on_path = std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|entry| same_folder(&entry, &folder))
    });
    if on_path {
        print("Use it in any terminal, for example: runbay list")
    } else {
        print("This folder is not on the PATH. Add it, or start the file with its full path.")
    }
}

fn same_folder(a: &Path, b: &Path) -> bool {
    let text = |path: &Path| path.to_string_lossy().trim_end_matches('\\').to_lowercase();
    text(a) == text(b)
}

/// The contents of `runbay.cmd`. A path below the local application data folder is written
/// with its variable, so a user name in any script works in every console code page.
fn shim(exe: &Path, local: Option<&Path>) -> Result<String> {
    let escape = |path: &Path| path.to_string_lossy().replace('%', "%%");
    let target = match local.and_then(|local| exe.strip_prefix(local).ok()) {
        Some(relative) => format!(r"%LOCALAPPDATA%\{}", escape(relative)),
        None => escape(exe),
    };
    ensure!(
        target.is_ascii(),
        "the path of RunBay has characters that a command file cannot hold: {}",
        exe.display()
    );
    Ok(format!(
        "@echo off\r\n{SHIM_MARK}\r\n\"{target}\" %*\r\nexit /b %ERRORLEVEL%\r\n"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parsed(args: &[&str]) -> Result<Command> {
        parse(&args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>())
    }

    fn run_command(if_running: Option<&str>, wait: bool) -> Command {
        Command::Send(CliCommand::Run {
            app: "My App".into(),
            action: "build".into(),
            if_running: if_running.map(str::to_owned),
            wait,
        })
    }

    #[test]
    fn commands_and_options_are_parsed_in_any_order() {
        assert_eq!(
            parsed(&["run", "My App", "build"]).unwrap(),
            run_command(None, true)
        );
        for args in [
            [
                "run",
                "--no-wait",
                "My App",
                "--if-running=restart",
                "build",
            ]
            .as_slice(),
            &[
                "run",
                "My App",
                "build",
                "--if-running",
                "restart",
                "--no-wait",
            ],
        ] {
            assert_eq!(parsed(args).unwrap(), run_command(Some("restart"), false));
        }
        assert_eq!(
            parsed(&["list"]).unwrap(),
            Command::Send(CliCommand::List { app: None })
        );
        assert_eq!(
            parsed(&["stop", "my-app"]).unwrap(),
            Command::Send(CliCommand::Stop {
                app: "my-app".into(),
                action: None
            })
        );
        assert_eq!(parsed(&["run", "--help"]).unwrap(), Command::Help);
        assert_eq!(parsed(&["--version"]).unwrap(), Command::Version);
    }

    #[test]
    fn wrong_command_lines_are_refused() {
        for args in [
            ["start"].as_slice(),
            &["run"],
            &["run", "app"],
            &["run", "My", "App", "build"],
            &["run", "app", "build", "--if-running"],
            &["run", "app", "build", "--if-running", "ask"],
            &["run", "app", "build", "--wait"],
            &["stop"],
            &["stop", "app", "--no-wait"],
            &["list", "a", "b"],
        ] {
            assert!(parsed(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn window_options_are_not_commands() {
        for arg in ["--autostart", "--mcp", "--renderer", "-x"] {
            assert!(!is_command(arg), "{arg}");
        }
        for arg in ["run", "list", "help", "--help", "-V"] {
            assert!(is_command(arg), "{arg}");
        }
    }

    #[test]
    fn only_success_exits_with_zero() {
        for (run, expected) in [
            (json!({"status":"success","exit_code":0}), 0),
            (json!({"status":"failed","exit_code":7}), 7),
            (json!({"status":"failed","exit_code":null}), 1),
            (json!({"status":"failed","exit_code":0}), 1),
            (json!({"status":"stopped","exit_code":0}), 1),
        ] {
            assert_eq!(exit_code(&run), expected, "{run}");
        }
    }

    #[test]
    fn command_file_uses_the_local_application_data_variable() {
        let local = Path::new("C:\\Users\\Jos\u{e9}\\AppData\\Local");
        let text = shim(&local.join(r"Programs\RunBay\RunBay.exe"), Some(local)).unwrap();
        assert!(
            text.contains("\"%LOCALAPPDATA%\\Programs\\RunBay\\RunBay.exe\" %*\r\n"),
            "{text}"
        );
        let text = shim(Path::new(r"C:\100%\RunBay.exe"), Some(local)).unwrap();
        assert!(text.contains(r#""C:\100%%\RunBay.exe" %*"#), "{text}");
        assert!(shim(Path::new("C:\\J\u{e9}\\RunBay.exe"), Some(local)).is_err());
    }
}
