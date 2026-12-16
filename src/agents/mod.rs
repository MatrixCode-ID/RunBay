//! Detection and explicit, one-click registration with supported local MCP clients.

use crate::data::atomic::{read_json, write_atomic};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::fs;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Supported MCP client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Client {
    /// Claude Code user-scope registration.
    ClaudeCode,
    /// Claude Desktop local server registration.
    ClaudeDesktop,
    /// Codex host registration.
    Codex,
}

impl Client {
    /// Clients in Settings display order.
    pub const ALL: [Self; 3] = [Self::ClaudeCode, Self::ClaudeDesktop, Self::Codex];
    /// User-facing client name.
    pub fn name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::ClaudeDesktop => "Claude Desktop",
            Self::Codex => "Codex",
        }
    }
    fn cli_name(self) -> Option<&'static str> {
        match self {
            Self::ClaudeCode => Some("claude"),
            Self::Codex => Some("codex"),
            _ => None,
        }
    }
}

/// Injectable platform folders and search path; tests never touch real client configs.
#[derive(Debug, Clone)]
pub struct Roots {
    /// User profile directory.
    pub profile: PathBuf,
    /// Roaming application-data directory.
    pub roaming: PathBuf,
    /// Local application-data directory.
    pub local: PathBuf,
    /// Ordered directories from PATH.
    pub path: Vec<PathBuf>,
}

impl Roots {
    /// Current user's standard Windows folders.
    pub fn current() -> Self {
        let profile = PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default());
        Self {
            roaming: std::env::var_os("APPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|| profile.join("AppData/Roaming")),
            local: std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|| profile.join("AppData/Local")),
            path: std::env::var_os("PATH")
                .map(|p| std::env::split_paths(&p).collect())
                .unwrap_or_default(),
            profile,
        }
    }

    fn desktop_folder(&self) -> PathBuf {
        let standard = self.roaming.join("Claude");
        if standard.exists() {
            return standard;
        }
        if let Ok(entries) = fs::read_dir(self.local.join("Packages")) {
            let mut folders: Vec<_> = entries
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("Claude_"))
                .map(|e| e.path().join("LocalCache/Roaming/Claude"))
                .filter(|p| p.is_dir())
                .collect();
            folders.sort();
            if let Some(folder) = folders.into_iter().next() {
                return folder;
            }
        }
        standard
    }

    fn config(&self, client: Client) -> PathBuf {
        match client {
            Client::ClaudeCode => self.profile.join(".claude.json"),
            Client::ClaudeDesktop => self.desktop_folder().join("claude_desktop_config.json"),
            Client::Codex => self.profile.join(".codex/config.toml"),
        }
    }

    fn cli(&self, client: Client) -> Option<PathBuf> {
        let name = client.cli_name()?;
        self.path
            .iter()
            .cloned()
            .chain([self.profile.join(".local/bin"), self.roaming.join("npm")])
            .flat_map(|p| ["exe", "cmd", "bat"].map(|ext| p.join(format!("{name}.{ext}"))))
            .find(|p| p.is_file())
    }
}

/// Configured executable and exact launch arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registration {
    /// Configured command.
    pub command: String,
    /// Arguments, including --mcp and an optional --data-dir.
    pub args: Vec<String>,
}

impl Registration {
    /// Registration for this executable and its explicit launch arguments.
    pub fn current(extra_args: &[String]) -> Result<Self> {
        Ok(Self {
            command: std::env::current_exe()?.to_string_lossy().into_owned(),
            args: std::iter::once("--mcp".to_string())
                .chain(extra_args.iter().cloned())
                .collect(),
        })
    }
    /// Human-readable command, preserving argument boundaries.
    pub fn display(&self) -> String {
        std::iter::once(&self.command)
            .chain(self.args.iter())
            .map(|s| format!("\"{s}\""))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Detection result for one row in Settings > Agents.
#[derive(Debug, Clone)]
pub struct Status {
    /// Client type.
    pub client: Client,
    /// Client or its configuration was found.
    pub detected: bool,
    /// Registration currently on disk.
    pub registration: Option<Registration>,
    /// Parsing/detection problem shown without overwriting the file.
    pub error: Option<String>,
    /// Available CLI, when supported.
    pub cli: Option<PathBuf>,
}

fn registration(path: &Path, client: Client) -> Result<Option<Registration>> {
    if !path.exists() {
        return Ok(None);
    }
    let entry = if client == Client::Codex {
        let text = fs::read_to_string(path)?;
        let doc: toml_edit::DocumentMut = text.parse().context("invalid Codex TOML")?;
        let Some(table) = doc.get("mcp_servers").and_then(|s| s.get("runbay")) else {
            return Ok(None);
        };
        json!({"command":table.get("command").and_then(|v|v.as_str()),
            "args":table.get("args").and_then(|v|v.as_array()).map(|a|a.iter().filter_map(|v|v.as_str()).collect::<Vec<_>>()).unwrap_or_default()})
    } else {
        let doc: Value = read_json(path)?;
        let Some(entry) = doc.get("mcpServers").and_then(|s| s.get("runbay")) else {
            return Ok(None);
        };
        entry.clone()
    };
    Ok(Some(Registration {
        command: entry["command"]
            .as_str()
            .unwrap_or("<non-stdio registration>")
            .to_string(),
        args: entry["args"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
    }))
}

/// Detects supported clients and parses only their RunBay registration.
pub fn detect(roots: &Roots) -> Vec<Status> {
    Client::ALL
        .into_iter()
        .map(|client| {
            let cli = roots.cli(client);
            let config = roots.config(client);
            let detected = cli.is_some()
                || config.exists()
                || match client {
                    Client::Codex => roots.profile.join(".codex").exists(),
                    Client::ClaudeDesktop => roots.desktop_folder().exists(),
                    _ => false,
                };
            let result = registration(&config, client);
            Status {
                client,
                detected,
                cli,
                registration: result.as_ref().ok().cloned().flatten(),
                error: result.err().map(|e| format!("{e:#}")),
            }
        })
        .collect()
}

/// Changes only the RunBay entry, preserving other content; backs up before atomic write.
pub fn write_config(roots: &Roots, client: Client, setup: &Registration) -> Result<()> {
    let path = roots.config(client);
    let bytes = if client == Client::Codex {
        let text = if path.exists() {
            fs::read_to_string(&path)?
        } else {
            String::new()
        };
        let mut doc: toml_edit::DocumentMut = text
            .parse()
            .context("invalid Codex TOML; file left unchanged")?;
        if let Some(servers) = doc.get("mcp_servers")
            && !servers.is_table_like()
        {
            bail!("mcp_servers must be a TOML table; file left unchanged");
        }
        let mut table = toml_edit::Table::new();
        table["command"] = toml_edit::value(&setup.command);
        let mut args = toml_edit::Array::new();
        for arg in &setup.args {
            args.push(arg.as_str());
        }
        table["args"] = toml_edit::value(args);
        doc["mcp_servers"]["runbay"] = toml_edit::Item::Table(table);
        doc.to_string().into_bytes()
    } else {
        let mut doc: Value = if path.exists() {
            read_json(&path)?
        } else {
            json!({})
        };
        let object = doc
            .as_object_mut()
            .context("client JSON must be an object; file left unchanged")?;
        let servers = object
            .entry("mcpServers")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .context("mcpServers must be an object; file left unchanged")?;
        servers.insert(
            "runbay".into(),
            json!({"command":setup.command,"args":setup.args}),
        );
        let mut bytes = serde_json::to_vec_pretty(&doc)?;
        bytes.push(b'\n');
        bytes
    };
    if path.exists() {
        let mut backup = path.as_os_str().to_owned();
        backup.push(".bak");
        fs::copy(&path, PathBuf::from(backup)).context("cannot back up client configuration")?;
    }
    write_atomic(&path, &bytes)
}

fn cli_run(path: &Path, args: &[String], deadline: Instant) -> Result<String> {
    let shim = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
    let mut command = if shim {
        // Values are passed through environment variables to avoid cmd metacharacter expansion.
        let mut cmd = Command::new("cmd.exe");
        cmd.args(["/d", "/v:off", "/s", "/c"]);
        let mut parts = vec!["\"%RUNBAY_CONNECT_COMMAND%\"".to_string()];
        cmd.env("RUNBAY_CONNECT_COMMAND", path);
        for (i, arg) in args.iter().enumerate() {
            if arg.contains(['\r', '\n', '"']) {
                bail!("unsupported character in client launch arguments");
            }
            let key = format!("RUNBAY_CONNECT_ARG_{i}");
            cmd.env(&key, arg);
            parts.push(format!("\"%{key}%\""));
        }
        cmd.raw_arg(format!("\"{}\"", parts.join(" ")));
        cmd
    } else {
        let mut cmd = Command::new(path);
        cmd.args(args);
        cmd
    };
    command.env_remove(crate::platform::RELEASE_ON_HIDE);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(0x08000000)
        .spawn()
        .context("cannot start client CLI")?;
    let job = crate::runner::Job::new()?;
    if let Err(error) = job.assign(&child) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let read = |mut stream: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = stream.read_to_string(&mut text);
            text
        })
    };
    let out = read(Box::new(stdout));
    let err = read(Box::new(stderr));
    loop {
        if let Some(status) = child.try_wait()? {
            // CLI descendants must not hold the output pipes open after it exits.
            job.terminate();
            let output = format!(
                "{}{}\nExit code: {}",
                out.join().unwrap_or_default(),
                err.join().unwrap_or_default(),
                status.code().unwrap_or(-1)
            );
            if !status.success() {
                bail!("{output}");
            }
            return Ok(output);
        }
        if Instant::now() >= deadline {
            job.terminate();
            let _ = child.kill();
            let _ = child.wait();
            bail!("Client registration timed out after 30 seconds");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Registers after an explicit Connect click; never runs as part of detection.
pub fn connect(roots: &Roots, client: Client, setup: &Registration) -> Result<String> {
    let current = detect(roots)
        .into_iter()
        .find(|s| s.client == client)
        .unwrap();
    if let Some(error) = current.error {
        bail!("{error}\nConfiguration left unchanged. Use Copy MCP setup for manual setup.");
    }
    if let Some(cli) = current.cli {
        let deadline = Instant::now() + Duration::from_secs(30);
        let scope: Vec<String> = if client == Client::ClaudeCode {
            vec!["--scope".into(), "user".into()]
        } else {
            vec![]
        };
        let mut output = String::new();
        if current.registration.is_some() {
            let mut args = vec!["mcp".into(), "remove".into()];
            args.extend(scope.clone());
            args.push("runbay".into());
            output.push_str(&cli_run(&cli, &args, deadline)?);
            output.push('\n');
        }
        let mut args = vec!["mcp".into(), "add".into()];
        args.extend(scope);
        args.extend(["runbay".into(), "--".into(), setup.command.clone()]);
        args.extend(setup.args.clone());
        output.push_str(&cli_run(&cli, &args, deadline)?);
        Ok(output)
    } else {
        write_config(roots, client, setup)?;
        Ok(format!(
            "Registered RunBay in {}. A .bak copy was made if the file existed. Restart {} to load the server.",
            roots.config(client).display(),
            client.name()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn roots(path: &Path) -> Roots {
        Roots {
            profile: path.join("user"),
            roaming: path.join("roaming"),
            local: path.join("local"),
            path: vec![path.join("bin")],
        }
    }
    fn setup() -> Registration {
        Registration {
            command: "C:\\Tools\\RunBay.exe".into(),
            args: vec![
                "--mcp".into(),
                "--data-dir".into(),
                "C:\\RunBay data".into(),
            ],
        }
    }
    #[test]
    fn edits_preserve_other_entries_and_make_exact_backup() {
        let dir = tempfile::tempdir().unwrap();
        let roots = roots(dir.path());
        for client in Client::ALL {
            let path = roots.config(client);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let original = if client == Client::Codex {
                "# Keep this comment\nmodel = 'example'\n[mcp_servers.other]\ncommand = 'other'\n"
            } else {
                "{\"theme\":\"dark\",\"mcpServers\":{\"other\":{\"command\":\"other\"}}}"
            };
            fs::write(&path, original).unwrap();
            write_config(&roots, client, &setup()).unwrap();
            assert_eq!(registration(&path, client).unwrap(), Some(setup()));
            assert_eq!(
                fs::read_to_string(format!("{}.bak", path.display())).unwrap(),
                original
            );
            let edited = fs::read_to_string(&path).unwrap();
            assert!(edited.contains("other"));
            if client == Client::Codex {
                assert!(edited.starts_with("# Keep this comment\nmodel = 'example'"));
            }
            fs::write(&path, "invalid config").unwrap();
            assert!(write_config(&roots, client, &setup()).is_err());
            assert_eq!(fs::read_to_string(path).unwrap(), "invalid config");
        }
    }
    #[test]
    fn fresh_files_detection_and_cli_search_order() {
        let dir = tempfile::tempdir().unwrap();
        let roots = roots(dir.path());
        assert!(detect(&roots).iter().all(|s| !s.detected));
        for client in Client::ALL {
            write_config(&roots, client, &setup()).unwrap();
        }
        assert!(
            detect(&roots)
                .iter()
                .all(|s| s.detected && s.registration == Some(setup()))
        );
        fs::create_dir_all(roots.profile.join(".local/bin")).unwrap();
        fs::write(roots.profile.join(".local/bin/claude.exe"), "").unwrap();
        assert_eq!(
            roots.cli(Client::ClaudeCode),
            Some(roots.profile.join(".local/bin/claude.exe"))
        );
        fs::create_dir_all(&roots.path[0]).unwrap();
        fs::write(roots.path[0].join("claude.cmd"), "").unwrap();
        assert_eq!(
            roots.cli(Client::ClaudeCode),
            Some(roots.path[0].join("claude.cmd"))
        );
    }
    #[test]
    fn store_desktop_package_is_detected() {
        let dir = tempfile::tempdir().unwrap();
        let roots = roots(dir.path());
        let folder = roots
            .local
            .join("Packages/Claude_example/LocalCache/Roaming/Claude");
        fs::create_dir_all(&folder).unwrap();
        assert!(detect(&roots)[1].detected);
        assert_eq!(
            roots.config(Client::ClaudeDesktop),
            folder.join("claude_desktop_config.json")
        );
    }

    #[test]
    fn cli_shims_support_spaces_and_enforce_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let shim = dir.path().join("test client.cmd");
        fs::write(&shim, "@echo off\r\necho %*\r\nexit /b 0\r\n").unwrap();
        let args = vec![
            "mcp".into(),
            "add".into(),
            "runbay".into(),
            "--".into(),
            "C:\\Tools with spaces\\RunBay.exe".into(),
            "--mcp".into(),
        ];
        let output = cli_run(&shim, &args, Instant::now() + Duration::from_secs(5)).unwrap();
        assert!(
            output.contains("Tools with spaces") && output.contains("Exit code: 0"),
            "{output}"
        );
        fs::write(&shim, "@echo off\r\nping -n 30 127.0.0.1 >nul\r\n").unwrap();
        let start = Instant::now();
        assert!(
            cli_run(&shim, &[], start + Duration::from_millis(150))
                .unwrap_err()
                .to_string()
                .contains("timed out")
        );
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
