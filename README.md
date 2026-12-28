# RunBay

**RunBay is your AI agent’s best friend.**

A small, fast Windows tool to build and run your applications from one place.

Register your apps, give each one Build / Run / Build+Run and custom actions
backed by PowerShell scripts, and watch their output live — no more piles of
console windows and desktop shortcuts. RunBay works as a full window, a compact
list, or a floating icon that stays on top.

> **Status:** stable. See [doc/specification.md](doc/specification.md) for the full
> behavior and [Releases](https://github.com/MatrixCode-ID/RunBay/releases) for
> downloads.

## Features

- Apps with icons, groups, working directory, and environment variables.
- Build, Run, Build+Run, and custom actions as PowerShell scripts
  (`pwsh` 7, falling back to Windows PowerShell 5.1).
- Every run lives in a Windows Job Object: **Stop** ends the whole process tree.
- Live, colored output with tabs and a per-action run history with configurable
  retention (off / last N runs / forever).
- Three display modes: Full, Compact, and a draggable floating icon that snaps to
  the screen edge.
- Always on top, system tray, load with Windows, and remembered window positions.
- An MCP server for coding agents, with confirmation dialogs and Undo.
- Hardware (GPU) or Software (CPU) rendering.
- Automatic updates from GitHub Releases, verified with SHA-256.
- Material 3 Expressive design, built with Rust and [Slint](https://slint.dev).

## Install

Paste this into PowerShell (no admin rights needed):

```powershell
irm https://raw.githubusercontent.com/MatrixCode-ID/RunBay/main/scripts/install/install.ps1 | iex
```

The script downloads `RunBay.exe` of the newest release (pre-releases included),
verifies it against `SHA256SUMS`, installs it in
`%LOCALAPPDATA%\Programs\RunBay\`, adds a Start menu shortcut, and starts RunBay.
Run it again to upgrade (exit RunBay first). Options: `-InstallDir <folder>`,
`-Version <version>`, `-NoShortcut`, and `-NoStart`, passed like this:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/MatrixCode-ID/RunBay/main/scripts/install/install.ps1))) -InstallDir 'D:\Tools\RunBay'
```

To install by hand instead:

1. Download `RunBay.exe` from the latest
   [release](https://github.com/MatrixCode-ID/RunBay/releases).
2. Put it in a folder you can write to, e.g. `C:\Tools\RunBay\`. RunBay creates
   its `data\` folder next to the executable; there is no installer.
3. Start it. Use **Settings → Load with Windows** to start it at sign-in,
   and **Start minimized** to keep it in the system tray whenever it starts.

RunBay then updates itself: it checks GitHub Releases on startup and every 6
hours, downloads and verifies a new version in the background, and installs it
when you choose **Restart to update**. Your `data\` folder is never touched.

## Usage

1. **Add app**: give it a name and a working directory.
2. In the editor, write the **Build** and **Run** scripts, for example:

   ```powershell
   # Build
   dotnet build -c Debug
   ```

   ```powershell
   # Run
   dotnet run --no-build
   ```

3. Use **Build**, **Run**, or **Build + Run** (the run is skipped when the build
   fails). Custom actions sit in the terminal menu of each app.
4. Choose per action what happens when the app is still running: ask, reject,
   stop and restart, or run in parallel.

The environment of every script includes `RUNBAY_APP_ID`, `RUNBAY_ACTION_ID`,
`RUNBAY_RUN_ID`, and `RUNBAY_APP_DIR` (the app's data folder).

### Wrong or blank windows

RunBay draws with the GPU by default. When a graphics driver leaves the windows
blank or garbled, right-click the tray icon, choose **Software rendering**, and
restart when asked. The same choice is in **Settings > Appearance > Rendering**.
If RunBay does not get that far, exit it and start it once with:

```powershell
& "$env:LOCALAPPDATA\Programs\RunBay\RunBay.exe" --renderer software
```

`--renderer` applies to that start only, so save the choice in Settings. After a
start with the GPU that did not finish, RunBay uses Software by itself once.

## Profiles

The first launch with profiles registers your current data folder as **Default**
without moving it. Add a new or existing folder, or copy selected data from
another profile, in **Settings > Profiles**. Each folder holds its own apps,
groups, action defaults, assets, and history. The profile list and global
preferences are local to your Windows account.

Switch from the Profiles selector in Full, Compact, or the Icon popup. Choose
**Reload profile** after updating a folder outside RunBay. If actions are
running, RunBay offers to stop them before continuing. **Startup & data** lets
you restore the last profile or designate a startup default.

Switch away from a profile before unregistering it. Unregistering preserves
the folder. Optional whole-folder deletion permanently removes everything
inside, including Git metadata.

## Use from coding agents (MCP)

RunBay is an MCP server over stdio. Point your agent at the executable with the
`--mcp` argument.

For a ready-to-paste setup guide, use **Copy MCP setup instructions** in
**Settings → Agents**, **Copy MCP setup** in Compact, or the same entry in the
Icon app popup or right-click menu. Paste the copied text into Claude Desktop
or Codex; it includes this installation's executable path and any `--data-dir` arguments,
with JSON and TOML examples and a PowerShell command. On another computer,
adapt the paths to its RunBay installation. Follow the
[Claude Desktop setup guide](https://modelcontextprotocol.io/docs/develop/connect-local-servers)
or [Codex MCP documentation](https://developers.openai.com/codex/mcp) for client
configuration details.

For example, a Claude Desktop MCP configuration:

```json
{
  "mcpServers": {
    "runbay": {
      "command": "C:\\Tools\\RunBay\\RunBay.exe",
      "args": ["--mcp"]
    }
  }
}
```

The bridge starts RunBay when needed. Use `list_profiles` to discover local
IDs and `help` with `topic: profiles` for profile tools. Apps, actions, runs,
output, and settings use the active profile by default. Pass `profile_id` to
read or edit another folder. Activate that profile explicitly before starting
an action. **Settings > Agents > MCP access** applies globally. App and profile
removal always require GUI confirmation. Runs started by agents are marked in
the window, and supported changes offer Undo in the active profile.

## Use from a terminal

Run your saved actions from PowerShell, Command Prompt, or a script. Set up the
`runbay` command once:

```powershell
& "$env:LOCALAPPDATA\Programs\RunBay\RunBay.exe" install-cli
```

Then:

```powershell
runbay list                        # apps and their actions
runbay run "My App" Build          # run and show the output
runbay run my-app run --no-wait    # start and return at once
runbay stop my-app                 # stop what is running
```

RunBay does the work: the action shows as running in the window, with its output and an
Action History entry. If RunBay is not running, the command starts it first. `run` exits
with 0 on success and with the script's exit code when it fails, so it fits in scripts.
Ctrl+C only stops watching; use `runbay stop` to end the run.

When the app is already running and the action asks what to do, add
`--if-running restart` or `--if-running parallel`. See `runbay --help` for everything.
Run `install-cli` again after moving `RunBay.exe`; delete `runbay.cmd` from
`%LOCALAPPDATA%\Microsoft\WindowsApps` to remove the command.

## Development

Maintainers with access to the private repository run `scripts\setup-workspace.cmd`
after cloning either repository. It configures `origin` for the public repository,
`private` for the private repository, `main` tracking `origin/main`, and
`work-bench` tracking `private/work-bench`, then switches to `work-bench`.
Git credentials must already permit reading both repositories. Existing files and
commits are preserved; divergent histories are reported for manual integration.
The command never pushes, merges, resets, creates repositories, or deletes branches.
It installs a local pre-push guard that permits only `main` on `origin` and refuses
to overwrite an unrelated existing hook. Public and private URL overrides are
available in the PowerShell implementation for forks and local testing.

Use `git push` or `git push private work-bench` for development. Publish only
`main` to the public `origin` as part of the release workflow.

- Windows 10/11, Rust stable (edition 2024), and the MSVC build tools with the
  Windows SDK.
- `cargo test` runs unit tests and integration tests with real PowerShell
  scripts, the MCP bridge and the command line against headless instances, and the updater against a
  local HTTP server.
- For MCP changes, run the complete `tests/mcp.rs` suite through RunBay. It
  checks both legacy and inline-metadata clients, compares the live and cached
  catalogs, and exercises calls after a reconnect. With Claude Code installed,
  run `scripts\mcp-smoke.cmd <path-to-built-RunBay.exe>` through RunBay for a
  local Claude health check. The smoke check uses a private project, a separate
  Claude configuration directory, and an explicit `--data-dir` fixture. It trusts
  that project only in the separate configuration.
- Development options: `--data-dir <path>` uses another data folder (with its own
  pipe and fixed profile, bypassing the normal Registry configuration), `--headless` serves the pipe
  without a window (tests), `--no-activate` opens windows without taking the focus and
  `--visit-modes` shows every mode once after startup (measurements), and
  `RUNBAY_UPDATE_API` replaces the GitHub API URL.
- `scripts\measure-memory.cmd <path-to-a-release-RunBay.exe>` measures memory, idle CPU
  time, startup time, and the time to show a hidden window again, in every display mode
  and with both rendering modes. It uses a
  disposable data folder with placeholder apps, never the installed RunBay, and writes
  JSON and Markdown reports to `../.artefacts/RunBay/memory`. `-OutputFolder`,
  `-Repetitions`, `-Renderers`, and `-Scenarios` narrow it down.
- Releases are published by the workflow in `.github/workflows/release.yml`; see
  [doc/ReleaseNote/README.md](doc/ReleaseNote/README.md).

## License

[MIT](LICENSE). Third-party licenses: [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
