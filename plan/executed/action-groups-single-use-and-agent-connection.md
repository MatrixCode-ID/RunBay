# Plan: Agent connection, action groups, and single-use actions

- **Date:** 2026-10-25
- **Updated:** 2026-12-03 — selected as the focus plan and expanded to include four reported issues (§8).
- **Status:** Executed and verified on 2026-12-03.
- **Ideas:** [mcp-always-connected](../../doc/ideas/mcp-always-connected.md),
  [action-groups](../../doc/ideas/action-groups.md),
  [single-use-actions](../../doc/ideas/single-use-actions.md)
- **Specification:** §4.1, §4.2, §4.3, §5.2, §6.1–6.3, §7, §8, §14.4, §15.1,
  §15.3, §15.4.

The user asked for one plan covering the three ideas. The decisions for Parts A–C
and the four reported issues in §8 are final. Resolve implementation details
consistently with the plan and record them in the execution report (§7).

## 1. Goals

- **A. Agent connection**: agents (Claude Code, Claude Desktop, Codex) stay connected
  across a RunBay update, and Settings > Agents can register RunBay with them in one
  click. Agents can use MCP help to learn RunBay's features and tool workflows.
- **B. Action groups**: apps with many actions stay manageable through group folders,
  separators, per-entry visibility, an Explorer-style tree, and drag reordering; the
  user is warned before starting an action while an agent run is active.
- **C. Single-use actions**: an agent can run a one-off script through MCP; the action
  disappears after its run while the run stays in Action History.

## 2. Execution rules (final)

| Topic | Decision |
| --- | --- |
| Order | Part A, then Part B, then Part C (C needs hidden actions from B). |
| Commits | One commit per part on `work-bench`, after that part's checks pass. Check the branch before each commit (CLAUDE.md). No push. |
| Checks | Through the RunBay MCP server (`runbay`): find the app whose working directory is this repository; reuse its existing Build/test/clippy actions, or add custom actions with `set_action` for `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test`. Report run ids. If `runbay` is unavailable, say so and fall back to the shell. |
| GUI checks | Offscreen only (existing offscreen tests in `tests/` use the software renderer); never take desktop focus. Visual validation of the new UI is left to the user with the checklist in §6. |
| Specification | Each part updates `doc/specification.md` in its own commit. |
| Release note | Each part adds its user-facing entries to `doc/ReleaseNote-Candidate/1.0.0-alpha.9.md` (`## New features`, `## Fixes`, `## Upgrade notes`, `## Summary`) in its own commit. |
| Idea notes | The ideas for Parts A–C and the four issues in §8 are `planned`. After execution, move this plan to `plan/executed/` and update its incoming links. |
| Dependencies | Allowed: `toml_edit` (MIT OR Apache-2.0); new features of existing crates: `serde_json/preserve_order`, `rmcp/transport-async-rw`, `tokio/{fs,io-util,time}`. Add `toml_edit` to `THIRD-PARTY-NOTICES.md` if that file lists Rust crates. No other new dependency. |
| Icons | New Material Symbols Rounded SVGs as needed (`chevron_right`, `expand_more`, `folder`, `folder_open`, `visibility`, `visibility_off`, `auto_delete`, `drag_indicator` if useful), same source and format as the existing ones. |

## 3. Part A — Agent connection

### A.1 Decisions (final)

| Topic | Decision |
| --- | --- |
| Bridge role | The `--mcp` bridge becomes a pass-through: it copies MCP JSON-RPC lines between stdio and the pipe. It no longer uses `rmcp` or the tool catalog. The GUI answers every MCP request. |
| Stream hello | New pipe hello `{"type":"stream","protocol":2,"session":"<id>","resume":false}`. Stream protocol 2 is **frozen**: its framing (one hello line, then MCP JSON lines both ways) never changes; new capabilities are negotiated inside MCP. The GUI accepts every stream hello with `protocol >= 2` and treats unknown fields as ignorable. |
| Legacy bridges | The GUI keeps serving protocol 1 `session`/`call` hellos exactly as today, so bridges started from older executables keep working after this update (no restart needed). |
| GUI MCP server | The `ServerHandler` moves from the bridge into the GUI (`src/mcp/server.rs`) and is served with `rmcp` over the pipe connection (`transport-async-rw`; the pipe `File` handles wrapped with `tokio::fs::File::from_std`). A tokio runtime with 2 worker threads is created lazily on the first stream connection. The agent name comes from `initialize`'s `clientInfo.name`; the stream connection is the session (agent chips, Allow all). Tool calls run the same confirmation and `tools::execute` path as protocol 1 (shared function), in `spawn_blocking`; progress goes through `peer.notify_progress`. |
| Tool cache | On start and whenever the catalog differs from the cache, the GUI writes `data/meta/mcp-cache.json` atomically: `{"serverInfo", "instructions", "capabilities", "tools"}`. The bridge resolves the data folder as today (location pointer, `--data-dir`). |
| Lazy start | Before the GUI is needed the bridge answers `initialize` (from the cache, echoing the client's protocol version when the cache supports it) and `tools/list` from the cache, and buffers `notifications/initialized`. On the first other request it connects (starting the GUI as today), sends the stream hello, replays the client's original `initialize` (with a bridge-owned id whose response it swallows) and `notifications/initialized`, then forwards. Without a cache file (fresh install) it connects immediately on `initialize`. |
| Reconnect | When the pipe closes, the bridge answers each in-flight request id with a JSON-RPC error `-32000` "RunBay restarted; retry the call", holds new lines, reconnects for up to 10 s (starting the GUI if needed), sends the hello with `resume: true`, replays `initialize` + `initialized`, then flushes held lines. After a resumed `initialized` the GUI sends `notifications/tools/list_changed`. If reconnecting fails, held requests get the same error and the next request tries again. |
| Request tracking | The bridge parses only the JSON-RPC envelope (`id`, `method`) of each line; payloads are opaque. |
| `.old` file | Deleting `RunBay.exe.old` on startup stays best effort: a failure because a bridge still uses it is logged at debug level and retried on the next start, never shown as an error. |
| Connect clients | Settings > Agents gets a **Connect** section with one row per client: Claude Code, Claude Desktop, Codex. Each row shows: detected or not, registered or not, the registered command path, a warning when that path differs from this executable (with its `--data-dir` arguments), and a **Connect** button (label **Reconnect** when registered with another path). Only in Settings > Agents. |
| Detection | Claude Code: CLI found (see below) or `%USERPROFILE%\.claude.json` exists. Claude Desktop: `%APPDATA%\Claude\` or `%LOCALAPPDATA%\Packages\Claude_*\LocalCache\Roaming\Claude\` exists. Codex: CLI found or `%USERPROFILE%\.codex\` exists. Registration is read from the config files: `mcpServers.runbay` in `.claude.json` (user scope) and `claude_desktop_config.json`, `[mcp_servers.runbay]` in `.codex\config.toml`. Detection runs when the Agents page opens and after Connect, on a worker thread. |
| CLI lookup | PATH (`claude`/`codex` with `.exe`, `.cmd`, `.bat`), then `%USERPROFILE%\.local\bin\`, then `%APPDATA%\npm\`. Before implementing, check the current Claude Code and Codex docs for these locations and commands and record the result in the report. |
| Connect with CLI | Runs without a further confirmation (the click is the consent), with no console window, 30 s timeout: if registered, `claude mcp remove --scope user runbay` then `claude mcp add --scope user runbay -- "<exe>" --mcp [--data-dir <dir>]`; Codex: `codex mcp remove runbay` then `codex mcp add runbay -- "<exe>" --mcp [...]`. `.cmd`/`.bat` shims run through `cmd /c`. The output and exit code are shown in a result dialog. |
| Connect without CLI | Claude Desktop always, Claude Code and Codex when no CLI is found: write the file directly. Only the `runbay` entry changes (JSON with `preserve_order`, TOML with `toml_edit`), a `<file>.bak` copy is written first, the write is atomic, and the dialog asks the user to restart the client. If the file cannot be parsed, nothing is written; the dialog shows the error and offers Copy MCP setup. |
| Copy MCP setup | Unchanged and still available in Compact, the Icon menus, and Settings. |
| MCP help | Add a read-only MCP tool named `help`, with optional `topic` (a feature topic or exact tool name). With no topic, return a concise feature overview, available topics, tool names, and suggested starting workflows. Topics cover apps, actions, running scripts, output, history, settings, agent access/connection, and, as Parts B/C land, action groups/visibility and single-use actions. A tool-name topic returns its purpose, arguments, defaults, constraints, result shape, and practical JSON call examples. Feature topics explain the relevant behavior and show which tools to use in order. Unknown topics return an explanatory error with valid topics and tool names. Help never changes data or runs scripts; it follows the existing read-only access rules and needs no mutation confirmation. |
| Help discovery and maintenance | MCP server `instructions` and the `help` tool description tell agents to call `help` to learn features before using unfamiliar tools. Keep help in the GUI server's tool path, using the catalog as the source of tool names, descriptions, and argument schemas; the bridge remains a pass-through and only its existing cached `initialize`/`tools/list` responses are local. Help examples and feature explanations are updated in the same part as the features they describe, including limitations, confirmation behavior, and error recovery. |

### A.2 Steps

1. **Pipe protocol** (`src/ipc/protocol.rs`, `src/ipc/mod.rs`): add `Hello::Stream { protocol, session, resume }`; keep `Session`/`Call`. Replace the single version check in `Host::serve` with: protocol 1 → legacy path; stream with protocol ≥ 2 → stream path; anything else → `Refused` with the existing mismatch text. Unit tests for round trips and acceptance rules.
2. **Shared call path** (`src/ipc/host.rs`): extract access check, confirmation, and `tools::execute` into one function used by legacy calls and the GUI MCP server; session state keyed by session id for both.
3. **GUI MCP server** (`src/mcp/server.rs`, `src/mcp/catalog.rs`): `ServerHandler` with `get_info`, `list_tools` (from the catalog), `call_tool`; serve it on stream connections; send `tools/list_changed` after a resumed `initialized`; register/unregister the session for agent chips and the connection indicator. Add `help` to the catalog and shared tool execution path (`src/ipc/tools.rs`), including feature topics, per-tool reference, examples, and discovery through server instructions. Cover all existing tools and Part A behavior; Parts B/C extend the same help.
4. **Tool cache** (`src/mcp/cache.rs`): build, compare, and write `mcp-cache.json` on GUI start; read it in the bridge. Unit test: cache round trip and that it contains every catalog tool.
5. **Bridge** (`src/mcp/mod.rs`): rewrite as the pass-through pump with lazy start, replay, in-flight errors, held lines, and reconnect; keep `start_gui`, handle inheritance, and job breakaway as they are. Remove `rmcp` server use from the bridge.
6. **`.old` cleanup** (`src/update/mod.rs`): make a failed delete quiet as decided.
7. **Connect** (`src/agents/` new module for detection, CLI lookup, CLI runs, and file edits; `src/ui/settings.rs`, `ui/pages.slint`): Connect section, result dialog, worker-thread execution. Detection and file edits take their root folders as parameters so tests use temp folders. Unit tests: detection, registered-path parsing for all three files, JSON/TOML edits that keep unrelated content and formatting, `.bak` creation, refusal on unparsable files.
8. **Integration tests** (`tests/mcp.rs`, `--headless`): a bridge talks to a headless GUI through stream protocol 2; `tools/list` from the cache without a GUI; a GUI restart in the middle of a session (in-flight error, then the next call succeeds without a new `initialize` from the client); a legacy protocol 1 bridge still works. Test `help` overview, feature topics, every catalog tool's reference, valid JSON examples against tool schemas, unknown-topic errors, read-only access/confirmation behavior, and discovery through both live and cached initialization/tool listings. Verify help calls leave app/settings/history data unchanged.
9. **Specification**: §15.1 (pass-through bridge, stream hello, cache, reconnect, legacy support, Connect, help discovery), §15.2/§8 (Settings > Agents Connect section), §15.3 (`help` arguments, topics, reference, and examples), §14.4 (`.old` cleanup), §4 layout (`meta/mcp-cache.json`).
10. **Release note**: New features: Connect for Claude Code, Claude Desktop, and Codex; MCP help for agents to learn features and tool usage. Fixes: agents no longer disconnect when RunBay updates. Upgrade notes: none needed (legacy bridges keep working).
11. **Checks and commit**: fmt, clippy, tests through RunBay; commit `Keep agents connected across updates and add Connect`.

## 4. Part B — Action groups

### B.1 Decisions (final)

| Topic | Decision |
| --- | --- |
| Entries | `app.json` `actions` holds every tree node. New fields: `type` (`"action"` default, `"folder"`, `"separator"`), `path` (default `"/"`), `index`, `visible` (default `true`). `kind` stays for actions only. Missing fields need no migration. |
| Folder entry | `{ "type": "folder", "path": "/Harness Test", "index": 20, "visible": true }`: `path` is the folder's own full path; its name is the last segment; `index` orders it in its parent. Folders that only appear in actions' paths are treated as visible folders with the index of their first action. Empty folders are allowed and stay until deleted. |
| Separator entry | `{ "type": "separator", "path": "/", "index": 30 }`. Identified by `path` + `index`. |
| Paths | Start with `/`; segments separated by one `/`; `"/"` is the top level; no trailing `/`, no empty segments; any depth. Segment: 1–64 characters, no `/`, `\`, or control characters (U+0000–U+001F, U+007F), no leading/trailing space, not `.` or `..`. Case-sensitive. |
| Input rules | The folder name field ignores typed `/`, `\`, control characters; strips them from paste; refuses leading spaces; trims trailing spaces on commit; stops at 64 characters. Nesting is done by creating a folder inside the selected folder or by drag, never by typing `/`. MCP rejects invalid paths with an error naming the rule. An invalid path in a hand-edited `app.json` loads as `"/"` with a warning in the app's error/warning display. |
| Index | Orders entries among siblings (same `path`; a folder among its parent's entries). Unique per folder. Editor and drag assign values in steps of 10 and renumber siblings on save. MCP `set_action` rejects an index already used in the target folder (error names the entry). Duplicates in a hand-edited file load with a warning, ties broken by file position, renumbered on next save. Missing index = file position × 10. |
| Visibility | Flag on actions and folders. A folder's eye shows a summary: all descendants visible → `visibility`; none → `visibility_off` (row dimmed); mixed → indeterminate (`visibility` dimmed with a small dot). Empty folders use their own flag. Clicking an all-visible folder eye hides every descendant; clicking an off or mixed one shows every descendant. Turning off an entry turns off the stored flag of its ancestor folders; turning on all of a folder's entries turns it on. Hidden actions and folders with no visible descendant are not shown anywhere on the card, including More. |
| Eye column | Fixed column at the right edge of each tree row. `visibility_off` and mixed always shown; `visibility` only on hover or keyboard focus. |
| Tree look | Explorer layout in M3 Expressive: 36 px rows, 20 px indent per level, 20 px chevron slot (`chevron_right` collapsed / `expand_more` expanded), 20 px icon (`folder`/`folder_open`, or the action's icon), 8 px gaps, name; M3 menu item shape, color roles, and state layers; no connector lines. Visible action rows always show their running/agent marker and a Run button. Folder rows show the number of visible actions inside and a running marker when any descendant runs. Separators are a 1 px horizontal line in a 9 px row. |
| Expanded state | Remembered per app in `window-state.json` (`expandedFolders: { "<app-id>": ["/a", "/a/b"] }`), shared by the editor tree and the More tree. Folders start collapsed. |
| Card | Top-level visible actions stay on the direct icon bar in index order; top-level separators show as a 1 px vertical line in an 8 px slot. When the app has any visible folder, the More button is always shown. More opens a popup with the same tree (actions that do not fit the icon bar at the top, then folders), max height = available window height with internal scrolling, the expanded folder scrolled into view, and a filter field at the top when the app has more than 15 visible entries (filters actions by name; matching actions keep their folders). Same in Full, Compact, and the Icon popup. |
| Hidden-run chip | While any hidden action, single-use action, or action inside a folder runs, the card shows a chip next to Stop: `visibility_off` + count, tertiary when any of them was started by an agent, primary otherwise. Tooltip lists the running actions (with agent names); clicking opens that run's output (Full: Output panel; Compact/Icon: the app's output popup; with several, the newest). |
| Agent warning | Whenever the user starts any action of an app while at least one agent-started run of that app is active, a dialog says that an agent is running a script in this app and offers *Stop and run* (stops every active run of the app, then starts), *Run in parallel*, and *Cancel*, regardless of the action's `whenRunning`. Without an active agent run, `whenRunning` applies as today. |
| Editor | The existing app editor's action panel becomes the tree: Add action, Add group folder (inside the selected folder, or top level), Add separator (after the selected entry), Rename folder, Delete; drag and drop; eye column. A vertical splitter between the tree and the selected entry's fields (same splitter component and behavior as the Full Navigation/Output splitter; session-only width) lets the user enlarge the tree. Folder fields: name only. Separator: no fields. |
| Drag | Drag starts from a drag handle or the row icon; drop between rows shows an insertion line (moves the entry and sets `path` + `index`); drop onto a folder row highlights it and moves the entry to the end of that folder. Edge drag auto-scrolls. A folder moves with its descendants (their paths are rewritten). A folder cannot be dropped into itself or its descendants. Escape cancels. |
| Rename / delete | Renaming a folder rewrites the `path` of the folder entry and every descendant. Deleting a non-empty folder deletes everything inside after a confirmation naming the number of actions; active actions and dependencies of an active Build + Run must be stopped first (existing rule). |
| Build + Run | Dependencies work regardless of folder or visibility. |
| MCP | `list_apps` returns only actions, each with `path` and `visible` (and `singleUse` from Part C). `get_app` returns the full typed list as stored. `set_action` accepts `type`, `path`, `index`, `visible`; folders are addressed by `path` (plus `new_path` to rename), separators by `path` + `index`; actions created through MCP have no special default (`visible` is whatever the agent sends, default `true`). `delete_action` takes `action_id`, or `folder_path`, or `separator_path` + `index`. `run_action` on a folder or separator id/path is rejected with a clear error. Undo snapshots cover the new fields. |

### B.2 Steps

1. **Model and validation** (`src/data/model.rs`, `src/data/store.rs`): entry type, path, index, visible; path validation and normalization; index normalization and duplicate detection; derived folder tree (`ActionTree`) with summary visibility; load warnings. Unit tests for every rule in B.1 (paths, case sensitivity, implicit folders, index ties, renumbering, visibility propagation, rename, delete, moving a folder into itself refused).
2. **Runner** (`src/runner/manager.rs`): reject running folders/separators; add a `RunRequest` override so the UI's warning choice wins over `whenRunning`; expose whether an app has active agent runs.
3. **MCP** (`src/ipc/tools.rs`, `src/mcp/catalog.rs`): `list_apps`, `get_app`, `set_action`, `delete_action`, `describe` texts, schemas, and undo per B.1. Extend `help` with action groups, folder paths, sibling indices, visibility, rename/delete rules, and examples for creating and organizing entries; explain that folders/separators cannot run and hidden actions remain runnable. Extend `tests/mcp.rs`, including help coverage and examples for these features.
4. **Tree component** (`ui/components.slint`, `ui/types.slint`, `src/ui/convert.rs`): `ActionTreeRow` model (depth, kind, expanded, visibility state, counts, running/agent, has-children) and one `ActionTree` component used by the editor and the More popup; keyboard navigation (Up/Down, Left/Right collapse/expand, Enter runs or toggles, Space toggles eye).
5. **Card** (`ui/components.slint` `ActionBar`, `ui/full.slint`, `ui/compact.slint`, `src/ui/mod.rs`, `src/ui/modes.rs`): visible top-level actions and vertical separators, More with tree popup, filter field, hidden-run chip, Stop unchanged.
6. **Editor** (`ui/pages.slint`, `src/ui/editor.rs`): tree, add folder/separator, rename, delete with confirmation, folder name input rules, drag and drop, eye column, splitter.
7. **Agent warning dialog** (`src/ui/mod.rs`, dialog UI next to the existing `whenRunning` ask dialog).
8. **Expanded state** (`src/data/model.rs` `WindowState`, `src/ui/lifecycle.rs`).
9. **Offscreen tests**: tree rows, eye states, More popup filter visibility threshold, separator rendering, hidden-run chip presence.
10. **Specification**: §4.1 (fields, rules, example), §5.2 (agent warning), §6.1–6.3 (icon bar, separators, More tree, hidden-run chip), §7 (editor tree, splitter, drag, folder rules), §12 (tree styling), §15.3 (tool changes), §15.4 (chip, markers on tree rows).
11. **Release note**: New features: group folders, separators, visibility, tree, drag between folders, agent run warning.
12. **Checks and commit**: `Add action folders, separators, and visibility`.

## 5. Part C — Single-use actions

### C.1 Decisions (final)

| Topic | Decision |
| --- | --- |
| Purpose | Only for an agent that needs to run something once, immediately. Never stored to run later. |
| Creation | Only through the new MCP tool `run_once`. `set_action` rejects `singleUse`. The editor cannot make an action single use. |
| `run_once` | Arguments: `app_id`, `name`, `script`, optional `working_directory`, `env`, `wait` (default `false`), `timeout_seconds`, `tail`, `if_running`. Creates a custom action (`singleUse: true`, `visible: false`, `path: "/"`, id slug from the name made unique among current actions, `whenRunning` = settings default, Material Symbol default icon), writes its script, and starts it with the same rules and results as `run_action`. If the start fails or is rejected, the action is deleted again and the error returned. In *Ask first* one confirmation covers the call and shows the script text. Undo is not offered for it (snackbar text: "<agent> ran a single-use action in <app>"). |
| Deletion | When the run ends with any status, the action and its script are deleted, unless the user turned the flag off meanwhile. If RunBay closed during the run, startup cleanup marks the run `stopped` (existing) and deletes every single-use action. No snackbar for the automatic deletion. |
| Editor | Shows single-use actions in the tree with `auto_delete`, and a switch "Delete after its run" (on); turning it off keeps the action as a normal hidden custom action. |
| Icons | No `iconFile`: `set_action_icon` and the editor's Image… reject/disable it for single-use actions. |
| History | Records of single-use runs get `"singleUse": true` and `"actionName"`. Logs are always written to disk, regardless of retention. These records are excluded from per-action retention and from the "action no longer exists" cleanup; they form one pool per app: keep the newest N (Settings > Action defaults, "Single-use runs kept per app", default 50, range 1–1000), applied after each run and on startup. |
| Id reuse | Allowed. Action History labels single-use records by `actionName` with `auto_delete`; the action filter lists them by that name, separate from a permanent action with the same id. |
| Mark | `auto_delete` on: hidden-run chip tooltip rows, output tabs, editor tree rows, Action History entries. The hidden-run chip counts single-use runs. |
| MCP results | `list_apps`/`get_app` include `singleUse` on actions; `list_runs`/`get_run` include `singleUse` and `actionName`. |

### C.2 Steps

1. **Model** (`src/data/model.rs`): `single_use` on actions; `single_use_history` setting (default 50). Tests for serde defaults.
2. **History** (`src/data/history.rs`): `single_use` and `action_name` on `RunRecord`; retention changes; tests (pool limit, exclusion from per-action retention and missing-action cleanup, id reuse).
3. **Runner** (`src/runner/manager.rs`): always write logs for single-use; delete the action after the run ends; startup deletion. Tests in `tests/runner.rs`.
4. **MCP** (`src/ipc/tools.rs`, `src/mcp/catalog.rs`): `run_once`, `set_action`/`set_action_icon` rejections, result fields, confirmation text. Extend `help` with when to use `run_once` versus a permanent action, arguments/defaults, immediate execution, confirmation, automatic deletion, history retention, keeping an action through the editor, and examples for starting a run and reading its output/history after deletion. Tests in `tests/mcp.rs` (run with wait, failed run still in history, action gone afterwards, rejected start cleans up, help coverage and valid examples).
5. **UI**: `auto_delete` mark in tree, output tabs, history entries, chip tooltip; editor switch; Settings field.
6. **Specification**: §4.1 (`singleUse`), §4.2 (`singleUse`, `actionName`), §4.3 (pool), §7 (editor), §8 (setting), §15.3 (`run_once`, rejections), §15.4 (mark).
7. **Release note**: New features: single-use actions for agents (`run_once`).
8. **Checks and commit**: `Add single-use actions for agents`.

## 6. User checklist (visual, after execution)

- Settings > Agents: Connect rows show detection and registration; Connect works for each installed client; Reconnect appears when the path differs.
- Update RunBay while Claude Code and Codex are connected: their next call works without restarting them.
- Editor tree: Explorer look, chevrons, indent, eye column (hover/always rules), mixed state, drag between and into folders, splitter, rename/delete folder.
- Card in Full, Compact, Icon: icon bar with vertical separators, More tree with filter (>15 entries), hidden-run chip and its tooltip/click.
- Agent warning dialog while an agent run is active.
- `run_once` from an agent: `auto_delete` marks, history entry kept after the action disappears.
- MCP help: an agent can discover `help`, read the overview, request a feature topic or tool reference, and follow examples for groups and single-use runs.

## 7. Execution report

### Part A — final review (2026-12-03)

- RunBay `check` run `20261203-083423-check-66df` passed formatting, verbose
  Clippy, and all 105 tests, including the offscreen suites. The stalled replay
  test verifies that a held request fails within the reconnect window and a
  subsequent call retries successfully on the same MCP session.
- The ten-second reconnect window covers pipe connection, GUI startup, and
  replay I/O. The bridge checks the replay response envelope before forwarding
  buffered requests. The overview's setup workflow now runs the configured
  action. Real client registration and visual update checks remain in §6.

### Part B — action groups and reported issues (2026-12-03)

- Implemented typed action entries, the shared editor and More trees, drag
  reordering, visibility, expansion, hidden-run output, MCP tree tools and
  help, and the active-agent warning.
- Offscreen snapshots from RunBay `20261203-090804-check-1bc0` show the
  grouped action spinner aligned with its label and leading icon in Full,
  Compact, and Icon. The suite also exercises root overflow and keyboard
  navigation. Earlier runs found editor focus loss and a clipped popup row.
- An integration run found that the stream server could dispatch a first tool
  call before the initialized notification registered its session. Registration
  now completes before the initialize response; resumed streams send the
  tool-list change notification once.
- Formatting, verbose Clippy, and 112 tests passed in
  `20261203-090804-check-1bc0`. The startup regression covers corrupt
  definitions, name-ordered ties, persisted repair, and later saved ordering.
  Runner tests cover the three child process policies, script exit codes,
  Stop and process ownership, and the persistent Custom lamp. Both regular
  Custom and persistent Custom status clear after the run stops.

### Part C — single-use actions and final verification (2026-12-03)

- Implemented `run_once`, launch confirmation with the script, automatic
  definition and script cleanup, and the independent named history pool.
  The editor saves **Delete after its run** immediately so an in-progress
  action can be kept. App mutations and same-app starts are serialized so a
  rejected concurrent start cleans up its own temporary action.
- Final format, verbose Clippy and test suite passed in
  `20261203-105717-check-1a71` with 122 tests. The suite includes concurrent
  starts, confirmation denial, action ID reuse, startup cleanup, retaining
  logs for a kept action, and visibility summaries for nested empty folders.
- Offscreen GUI run `20261203-105634-gui-check-0eab` passed five integration
  tests. The More spinner was inspected in Full, Compact, and Icon snapshots.
  Interaction checks cover the filter threshold and typing, editor eyes and
  keyboard navigation, root separators, and the hidden-run output shortcut.
- The local Windows x64 build passed in `20261203-105806-verify-build-4acd`.
  The Build Windows x64 for verification action uses the development build.
  All changes were committed locally on `work-bench`.
- Updated the specification, the release note candidate, and the shared
  `CLAUDE.md` action bar and More rules. The manual client checks are in §6.

### Part A — implementation snapshot committed, checks passed, final review pending (2026-10-27)

- Implemented GUI-owned MCP stream serving, the shared legacy/stream call path,
  cached discovery, reconnect handling, MCP help, quiet .old cleanup, and client
  detection/Connect with worker-thread Settings integration.
- Checks run through the registered RunBay app whose working directory matches
  this repository. Initial compilation: `20261027-055001-ui-compile-27df` (passed).
  Check attempts `20261027-055246-check-7ba3` and
  `20261027-055343-check-e0f0` found Settings lifetime and Clippy issues; fixed.
  `20261027-055439-check-e90d` passed Clippy and unit/offscreen tests but exposed
  a duplex pipe deadlock in MCP tests; stopped that run and fixed the I/O layer.
  Final check: `20261027-060130-check-2d4a` — **passed**, exit code 0,
  finished 2026-10-27 at 06:03:56 WIB. This existing `check` action ran
  `cargo fmt --check`, `cargo clippy --all-targets --target
  x86_64-pc-windows-msvc -- -D warnings`, and `cargo test --target
  x86_64-pc-windows-msvc`. All 104 tests passed: 74 library tests and 30
  integration tests (including all 8 MCP tests); no failures or ignored tests.
  `git diff --check` also passed.
- Documentation checked on 2026-10-27:
  [Claude Code MCP](https://code.claude.com/docs/en/mcp) confirms stdio add
  syntax, user scope, and ~/.claude.json;
  [Claude Code setup](https://code.claude.com/docs/en/setup) confirms the native
  Windows executable in ~/.local/bin.
  [Codex MCP](https://developers.openai.com/codex/mcp/) confirms `codex mcp add
  <name> -- <command>`, ~/.codex/config.toml, [mcp_servers.<name>], and server
  instructions. The current CLI reference was also inspected; the add/remove
  sequence follows the plan. PATH plus roaming npm are Windows lookup fallbacks;
  the Codex MCP page does not promise a fixed CLI installation folder.
- Resolved details: --headless is propagated when a test bridge starts a GUI;
  reconnect briefly allows the replacement instance to bind first. CLI processes
  use a Job Object so timeout or completion cannot leave output-holding children.
  Connect writes no real client configuration during tests: all config tests use
  temporary roots. No instruction files were changed.
- Part A implementation deviation: Windows synchronous pipe handles serialize a
  pending read with writes, so wrapping duplicated handles in tokio::fs::File
  deadlocked MCP responses. The pipe now uses independent native OVERLAPPED
  operations and bounded, wake-driven AsyncRead/AsyncWrite adapters for rmcp.
  This preserves frozen stream framing, legacy clients, lazy runtime creation,
  and idle behavior without adding dependencies. The change was driven by the
  integration test failure, rather than changing the planned product behavior.

### Evening handoff — 2026-10-27 (WIB)

The user requested this handoff so execution can continue tonight. Stop feature
work here. No automatic resumption or reminder has been scheduled.

#### Checkout and preservation

- Branch: `work-bench`. Last existing commit at handoff:
  `b28b518` (`Record verified migration to the private development branch`).
- At the user's subsequent explicit request, the Part A implementation snapshot
  and this handoff are committed together as `Keep agents connected across
  updates and add Connect`. Final review remains pending; this commit does not
  mark the full plan executed. No push, release, deployment, or installation
  was performed.
- Preserve the working tree. The initial working-tree change was the user's MCP
  help addition in this plan; the later changes belong to the requested plan.
- New sources included in the implementation snapshot:
  `src/agents/mod.rs`, `src/mcp/cache.rs`, `src/mcp/help.rs`,
  `src/mcp/server.rs`. Preserve them when continuing the work.
- Existing tracked changes cover Cargo.toml/Cargo.lock; IPC host, pipe and
  protocol; MCP catalog/bridge/tool dispatch; main/lib entry points; Settings
  Rust/Slint wiring; startup/cache and .old cleanup; tests/mcp.rs; specification;
  release note candidate; and this plan. No CLAUDE.md/AGENTS.md was changed.
- The last RunBay check has finished successfully; no check is intentionally
  left running. Build outputs and offscreen images belong under
  `../.artefacts/RunBay/`, outside the repository.

#### Part A implementation map

- `src/ipc/protocol.rs`: Stream hello and acceptance rules; protocol 1 retained.
- `src/ipc/host.rs`: lazy two-worker runtime, session registration, shared access,
  confirmation, and tool execution for legacy and stream connections.
- `src/ipc/pipe.rs`: native overlapped duplex I/O, including legacy compatibility.
  Do not revert to synchronous duplicated File handles: the earlier MCP suite
  deadlocked. The deviation and its reason are recorded above.
- `src/mcp/server.rs`: GUI-side rmcp handler, progress forwarding, agent identity,
  resumed tool-list notification, and async adapters for the native pipe.
- `src/mcp/mod.rs`: opaque stdio/pipe pump, cached initialize/tools-list,
  initialization replay, request tracking, restart errors and reconnect.
- `src/mcp/cache.rs`: atomic GUI-owned discovery cache and shared instructions.
- `src/mcp/help.rs`, `src/mcp/catalog.rs`, `src/ipc/tools.rs`: read-only help,
  feature topics, catalog-backed tool reference, examples, and discovery.
- `src/agents/mod.rs`: injectable detection roots, CLI lookup, config parsing,
  JSON/TOML edits, backups, CLI shims, process-tree cleanup and timeout.
- `src/ui/settings.rs`, `ui/pages.slint`, `ui/full.slint`, `ui/app.slint`:
  worker-thread detection/Connect and Settings result dialog.
- `src/main.rs`: test bridges propagate --headless when launching a server.
- `tests/mcp.rs`: cache without GUI, help/access behavior, legacy protocol calls,
  and restart with an in-flight error followed by a successful request without
  another client initialize. Config/CLI tests are in src/agents/mod.rs.
- `doc/specification.md` and
  `doc/ReleaseNote-Candidate/1.0.0-alpha.9.md` already describe Part A only.
  The installed RunBay instance has not been replaced; its advertised tools can
  still reflect the old executable until a later build is installed.

#### Resume in this order

1. Read the current root CLAUDE.md, this full plan, applicable scoped
   instructions, and the relevant specification sections. Inspect git status
   and diff; preserve all existing work. Do not recreate Part A from scratch.
2. Finish Part A review before declaring that part complete. In particular, audit the
   failed-reconnect path against the strict 10-second bound and held-request
   behavior: open_stream currently performs a blocking replay read without an
   explicit handshake deadline. The successful-restart test does not prove a
   stalled/malformed peer or failed reconnect is bounded. Add the missing
   targeted failure-path coverage and correct any mismatch.
3. Review help accuracy and examples. The current example test checks required
   fields, property names, and enumerated values, rather than every JSON Schema
   constraint; the overview's create/configure/run example sequence should
   target the action whose script was configured. Keep result descriptions and
   defaults aligned with actual tools. This is final review work, not proof
   that every Part A acceptance criterion has already been exhausted.
4. If code changes during review, format and run the required checks through
   RunBay again. Reuse the registered app whose working directory is this
   repository (app id `runbay`, action `check`); record new run ids here. Current
   passing evidence is `20261027-060130-check-2d4a`. Keep GUI tests offscreen;
   real Connect clicks and visible update checks remain on the user checklist.
5. The Part A snapshot commit `Keep agents connected across updates and add
   Connect` was requested after the handoff and is already recorded. Do not
   recreate it or treat it as proof that the pending review is finished.
   Follow existing Git rules for any further review fixes. No push.
6. Execute **all of Part B** (§4). No action-group model, tree, visibility,
   card/editor drag, hidden-run chip, expansion persistence, or agent warning
   implementation has been started. Update help, specification, release note,
   tests, and execution report in that part; commit only after checks pass.
7. Execute **all of Part C** (§5), after B. No run_once, single-use flags,
   cleanup/retention pool, history identity changes, or single-use UI has been
   started. Update help and docs with the implementation and test it, then
   commit as planned.
8. Before marking the plan executed, complete Parts A–C and resolve the four
   issues in §8. Move this file to `plan/executed/`, update its references, and
   retain the execution report, RunBay run IDs, and the visual checklist in §6.

## 8. Reported issues in scope

On 2026-12-03, the user selected this plan as the focus and added the following
four issues to its scope. The linked notes retain the reports and decisions.
Preserve the A → B → C dependency order and verify the More menu spinner in
the action tree delivered in Part B.

| Issue | Verification to capture |
| --- | --- |
| [Startup panic on an invalid app definition](../../doc/ideas/errored-app-startup-panic.md) | Start with invalid `app.json` files alongside valid apps that share an `order` in a group. Verify startup completes, errored cards appear after valid cards, and the tied valid apps appear in name order. Verify the repaired order survives a restart and a later manual reorder also survives a restart. |
| [Runs held open by lingering child processes](../../doc/ideas/lingering-child-processes.md) | Reproduce with a script that exits while a helper stays alive. Verify all three policies, exit status, and the default for existing actions. Check Stop and ownership for both managed processes and reusable auxiliaries. |
| [Spinner for persistent custom actions](../../doc/ideas/custom-action-running-indicator.md) | Verify a Custom action configured as persistent shows the same steady indicator as Run while active and clears it when the run ends. Verify a regular Custom action still shows the busy spinner while active. |
| [Misaligned spinner in the More menu](../../doc/ideas/more-menu-spinner-alignment.md) | Reproduce in the action overflow menu and check vertical alignment with the label and leading icon in Full, Compact, and Icon, including the More tree from Part B. |

Record the verification results and RunBay run IDs in §7.

### Startup app ordering

On 2026-12-03, the user decided that valid apps with the same `order` are
sorted by name and RunBay saves distinct `order` values that preserve that
sequence. Apply this within the affected group, matching the scope of existing
manual reordering. Keep the relative order of apps with different `order`
values. A subsequent manual reorder becomes the saved order.

The user also approved placing errored cards after valid cards. Use a total
ordering with case-insensitive name and app ID to break ties between valid
apps and app ID to order errored cards. Log other recoverable startup errors
and continue startup when the affected operation can be skipped safely.

### Run completion with child processes

On 2026-12-03, the user approved three per-action policies for child processes.

1. Wait for all child processes to exit. This preserves the existing behavior
   and is the default for configurations that omit the setting.
2. Finish when the script exits and terminate its remaining child processes.
3. Finish when the script exits and allow its remaining child processes to
   keep running.

### Persistent Custom action indicator

On 2026-12-03, the user approved a per-action option for persistent Custom
actions to show the same steady running indicator as the standard Run action.
