# RunBay — Specification

Status: **draft specification**, updated 2026-12-03.

## 1. Background

Building and running applications for debugging is currently done through `.cmd`
shortcuts on the desktop. The problems:

- Process status and output are hard to follow: console windows pile up, get
  covered, or disappear once they finish.
- Every application needs several shortcuts, so the desktop fills up with icons.

RunBay is a single small application that registers those applications, runs
their actions (build, run, build+run, custom) as PowerShell scripts, and shows
and stores the output of every run.

## 2. Decisions

| Topic | Decision |
| --- | --- |
| Name | **RunBay** |
| Language / UI | **Rust + Slint**; design language **Material 3 Expressive** |
| Platform | Windows 10/11 x64 |
| License | MIT |
| Source and releases | Published on GitHub (`MatrixCode-ID/RunBay`); the executable is distributed through GitHub Releases |
| Versioning | SemVer, starting at **1.0.0-alpha.1**; stages **alpha → beta → release**, with **no update channels** |
| Auto update | Checks on startup and every 6 hours; downloads automatically, installs when the user agrees; can be turned off |
| Agent access | **MCP over stdio** (`RunBay.exe --mcp`, bridged to the GUI through a named pipe): run actions and read output, manage apps/actions, and change settings. Access setting Off / Ask first / Unrestricted. Agent activity is clearly marked in the GUI |
| PowerShell | `pwsh.exe` (7) by default; falls back to `powershell.exe` (5.1) when not found. Can be forced per app |
| Build+Run | Run is **cancelled** when the build ends with exit code ≠ 0 |
| Action while the app is still running | Set **per action** in the GUI: Ask / Reject / Stop and restart / Parallel. Default for a new action: **Ask** |
| History retention | Set **per action**: Off / Last N runs / Forever. Defaults: Build = 50, Build+Run = 50, Run = 5, Custom = 50, Pipeline = 50 |
| System tray | Yes |
| Exiting while actions are running | **Ask**: stop all and exit, or cancel |
| Theme | Follows Windows; can be forced to Light/Dark |
| Load with Windows | Optional; on startup returns to the **last mode and position**, or stays in the tray with **Start minimized** |
| App icon | Image file **png / ico / svg**, copied into the data folder |
| App/action configuration | Working directory (per app, overridable per action), environment variables (per app, overridable per action), app order and groups |
| Notifications | **Badges** only (success/failed/running), no Windows toasts |
| Message icon (compact/icon) | **Per app**: output of that app's last run, live while still running |

## 3. Terms

- **App** — an application registered in RunBay to be built/run.
- **Action** — a command belonging to an app, backed by a PowerShell script.
- **Run** — one execution of an action; has output, exit code, duration, and status.
- **Pipeline** — an action that runs other actions and inline scripts as one run. It
  belongs to one **owner app**, whose history keeps the run.
- **Stage** — an entry in the ordered list of a pipeline: one step, or a parallel
  group of steps.
- **Step** — a reference to an action (of any app in the profile) or an inline script.
- **Profile** — a Windows user’s local registration of one independent RunBay
  data folder. The registration has a stable ID, name, and optional description.
- **Data folder** — the portable apps, scripts, icons, groups, action defaults,
  and history belonging to one profile. A folder can be in its own Git checkout.
- **Runtime context** — the active profile’s data store, runner, and loaded view,
  identified by profile ID and generation.

## 4. Data folder layout

```text
<profile folder>/
  meta/
    settings.json       # action defaults and single-use history limit
    window-state.json   # Home group, collapsed groups, and action-folder expansion
    groups.json         # groups, parent IDs, and sibling order
  apps/
    <app-id>/
      app.json
      icon.<png|ico|svg>
      actions/
        <action-id>.ps1
        <action-id>.icon.<png|ico|svg>
        <pipeline-id>.steps/
          <step-id>.ps1       # inline scripts of a pipeline
      pipeline-runs/
        <run-id>/             # shared by the steps, only while the pipeline runs
      history/
        index.jsonl
        <yyyy-MM>/
          <run-id>.log
          <run-id>.steps.json # steps of a pipeline run
%LOCALAPPDATA%/RunBay/
  meta/
    runbay.log
    mcp-cache.json
    update.json
    update/
```

Local inventory and global preferences are in `HKCU\Software\RunBay`.
`Configuration` is a Registry string containing JSON with `schemaVersion`,
`revision`, `profiles` (ID, name, description, folder), `lastActiveProfileId`,
`startupMode` (`last` or `default`), `defaultProfileId`, `globalSettings`,
and `windowState`. Save the previous valid snapshot as `ConfigurationBackup`
before replacing the primary value. Invalid or unsupported configuration
requires recovery. A validated backup can be restored explicitly.

The first successful launch adopts the folder selected by the legacy location
pointer in `<RunBay folder>/data/meta/data-location.json`, or the existing
default `data/` folder. It registers that folder as **Default** in place and
imports its machine-wide preferences and window geometry once. A fresh setup
can initialize the default directory. An unavailable or invalid legacy
selection enters recovery. Legacy profile settings remain readable with extra
global fields ignored after import. Profile folders carry no portable identity
manifest.

Paths are absolute, normalized using Windows directory identity, and unique
and non-overlapping. App and action IDs are stable slugs scoped to their
profile. Run IDs sort by time and are looked up within a profile. Settings,
definitions, and the history index use atomic file replacement. Group entries
in `meta/groups.json` keep their stable ID, name, optional `parentId`, and
sibling order. Apps referencing an unlisted group keep their synthetic group.
Apps without a group appear under Ungrouped. New group writes reject invalid
parent links. Invalid app definitions appear as error cards.

### 4.1 `app.json`

```json
{
  "id": "my-app",
  "name": "My App",
  "description": "Tools for local development.\nRequires the development SDK.",
  "group": "work",
  "order": 10,
  "icon": "icon.png",
  "workingDirectory": "C:\\src\\my-app",
  "shell": "auto",
  "env": { "DOTNET_ENVIRONMENT": "Development" },
  "actions": [
    {
      "id": "build",
      "name": "Build",
      "description": "Compile the application with the development profile.",
      "kind": "build",
      "icon": "build",
      "script": "actions/build.ps1",
      "workingDirectory": null,
      "env": {},
      "whenRunning": "ask",
      "retention": { "mode": "last", "count": 50 }
    },
    {
      "id": "run",
      "name": "Run",
      "kind": "run",
      "path": "/Debug",
      "script": "actions/run.ps1",
      "whenRunning": "ask",
      "retention": { "mode": "last", "count": 5 }
    },
    { "type": "folder", "path": "/Debug", "index": 30, "visible": true },
    { "type": "separator", "path": "/", "index": 40 },
    {
      "id": "build-run",
      "name": "Build + Run",
      "kind": "buildRun",
      "whenRunning": "restart",
      "retention": { "mode": "last", "count": 50 }
    }
  ]
}
```

| Field | Values |
| --- | --- |
| `description` | Optional plain text on apps and executable actions. Blank text is unset and omitted from saved JSON. Line breaks are preserved. |
| `shell` | `auto` (pwsh → powershell), `pwsh`, `powershell` |
| `kind` | `build`, `run`, `buildRun`, `custom`, `pipeline` |
| `stages` | Ordered stages of a pipeline (below). Omitted for other kinds. |
| `type` | `action` (default), `folder`, or `separator`. Only actions have a `kind`. |
| `path` | Parent path for actions and separators, full path for folders. Defaults to `/`. |
| `index` | Sibling order. Missing values use the file position multiplied by 10. |
| `visible` | Show the action on the card. Defaults to true. Folders summarize descendant visibility and retain their own flag when empty. |
| `childProcesses` | `wait` (default), `terminate`, or `keep` (§5.1). |
| `persistent` | Custom action uses the steady Run indicator when true. Defaults to false. |
| `singleUse` | A hidden Custom or Pipeline action created by MCP `run_once` or `run_pipeline`. Defaults to false. |
| `icon` on an action | Optional Material Symbol: `build`, `play_arrow`, `rocket_launch`, `terminal`, `refresh`, `folder`, `folder_open`, `description`, `settings`, `desktop_windows`, `bubble_chart`, `code`, `integration_instructions`, `code_blocks`, `data_object`, `account_tree` (generic editor/IDE symbols for actions such as opening a project in an IDE; brand logos are not bundled). Missing/null uses the action kind's default. Independent of the app image. |
| `iconFile` on an action | Optional user-chosen image (png/ico/svg) stored as `actions/<action-id>.icon.<ext>` in the app folder. It replaces `icon` on every action button and menu, keeps its own colors, and is deleted with the action. Brand logos are never bundled; users pick their own (e.g. an editor logo). |
| `whenRunning` | `ask`, `reject`, `restart`, `parallel` |
| `retention.mode` | `off`, `last` (with `count`), `forever` |
| `workingDirectory` / `env` on an action | `null`/empty = inherit from the app; action env overrides app keys with the same name |

- New apps start with `build`, `run`, and `buildRun`. Each standard role is
  optional, with at most one of each plus any number of custom actions; an app
  may have no actions. Any action can be removed in the editor or through MCP.
  The editor's Add action menu offers missing standard roles plus Custom action and
  Pipeline;
  restored roles use their default names/icons and current default rules and
  retention, with no script. Existing standard roles are not offered again.
- The `buildRun` action has no script of its own: it runs `build`, then `run`
  if the build succeeded. It is disabled when either dependency or script is
  missing; an MCP attempt reports the missing dependency. Active actions and
  dependencies of an active Build + Run must be stopped before removal.
- `build`/`run` may be left without a script; their buttons are then disabled.
- Action paths start with `/` and are case-sensitive. Each segment has 1–64
  characters, with no slash, backslash, control character, leading or trailing
  space, or dot-only segment `.` or `..`. Folder paths imply any missing
  ancestors. A folder implied by an action takes its first descendant action's
  index. Explicit empty folders remain until removed. Invalid entry paths are
  repaired to the root where usable and shown with a warning.
- Sibling indices must be unique. Duplicate indices in a hand-edited definition
  use file order to break ties and are renumbered on save. Editor drag reordering
  assigns indices in increments of 10.
- At startup, valid apps sort by saved order, then by case-insensitive name and
  app ID. Invalid definitions appear after valid ones, sorted by ID. Tied order
  values are repaired within the affected group and saved. A later app reorder
  takes precedence. Recoverable startup errors are logged.
- A single-use action starts at the root and is hidden. It has no custom image.
  RunBay removes its definition and scripts after that run, and removes stale
  single-use actions during startup cleanup.

A pipeline has no script, working directory, `childProcesses`, or `persistent` of its
own. Its `env` applies to every step. A stage is a step, or a group with `parallel` and
an optional `failFast` (default false):

```json
{
  "id": "verify",
  "name": "Verify",
  "kind": "pipeline",
  "stages": [
    { "id": "build", "action": "build" },
    { "parallel": [
        { "id": "test", "action": "test", "timeoutSeconds": 600 },
        { "id": "lint", "name": "Lint", "script": "actions/verify.steps/lint.ps1" }
      ], "failFast": true },
    { "id": "restart", "app": "my-service", "action": "run", "continueOnError": true },
    { "id": "report", "name": "Report", "script": "actions/verify.steps/report.ps1", "always": true }
  ]
}
```

| Step field | Values |
| --- | --- |
| `id` | Slug, unique in the pipeline. |
| `name` | Display name. Defaults to the referenced action's name; required for an inline script. |
| `action` / `app` | Referenced Build, Run, Build + Run, or Custom action, and its app (the owner app when omitted). |
| `script` | Inline script, instead of `action`. It runs in the owner app. |
| `continueOnError` | A failure of the step does not fail the pipeline. |
| `always` | Run the step even after an earlier failure or timeout, but not after Stop. |
| `timeoutSeconds` | Terminates and fails the step after this time. |
| `workingDirectory` / `env` | Override the values of the step's target and, for `env`, of the pipeline. |

- A pipeline has at most 64 steps, and a group at most 16. Groups and pipelines do not
  nest, and a step cannot reference a single-use action.
- A reference may point to an app or action that no longer exists: the definition still
  loads, but the pipeline does not start. Removing an app or action is therefore never
  blocked by a pipeline that references it.

### 4.2 `history/index.jsonl`

One JSON line per run, appended to the end of the file:

```json
{"runId":"20261024-101530-build-a3f1","actionId":"build","start":"2026-10-24T10:15:30+07:00","end":"2026-10-24T10:16:02+07:00","exitCode":0,"status":"success","source":"mcp","agent":"Claude Code","log":"2026-10/20261024-101530-build-a3f1.log"}
```

`source`: `ui` or `mcp`; `agent` is the MCP client name and is omitted for `ui`.

Single-use records carry `singleUse: true` and the `actionName` at launch.
Action History labels and filters them by that name, even if a permanent
action later uses the same ID.

Pipeline records carry `pipeline: true`. The file `<run-id>.steps.json` next to the log
lists the steps with id, name, group number, app, action, target, status, exit code,
start, end, and the ranges of their lines in the log. It is written when the run ends
and deleted with the log. A run that RunBay could not finish has no such file.

A copied run whose ordinary action is absent from the destination carries
`archived: true` and its action name. Retention keeps that snapshot independently
of any action later added with the same ID.

`status`: `running`, `success`, `failed`, `stopped`, `skipped` (a pipeline step that did
not run; also reserved for the run part of a build+run whose build failed). On startup, `running` entries
without a live process are changed to `stopped`.

### 4.3 Retention

Retention is applied after each run finishes and on startup, per action:

- `off` — no log is written to disk. Output lives in memory only for the session
  and is still available as the "last run"; it does not appear in Action History
  after RunBay is closed.
- `last` + `count` — keep the last `count` runs of that action; older logs and
  index lines are deleted (the index is rewritten atomically).
- `forever` — no automatic cleanup.

Single-use runs always write logs. Keep the newest finished records in one
independent pool per app, even after deleting the action or reusing its ID.
The pool is applied after runs finish and on startup. It defaults to 50
and accepts 1–1000 in **Single-use runs kept per app**.

A build+run is recorded as one run of the `buildRun` action (its log holds the
build and run sections in order, with section markers). When the build fails, the
run part is skipped: the record gets status `failed` with the build's exit code,
and the log shows a "Run skipped" marker. The `skipped` status is reserved for a
future separate record of the skipped part.

A pipeline is recorded as one run of the pipeline action in the owner app. The history
and last-run status of the actions its steps reference do not change.

## 5. Running actions

### 5.1 Process

- Scripts run as
  `<shell> -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command <bootstrap>`.
  The bootstrap sets the output encoding to UTF-8 (and, in pwsh 7, ANSI output
  rendering), then invokes the script with `& '<script>'`. The exit code of the run
  is the script's `exit` value; otherwise the exit code of the last native command;
  otherwise 1 when the script ended with an error, else 0. (A `-Command` bootstrap
  is used instead of `-File` because the encoding must be set before the script
  starts.)
- The working directory and environment are merged from app + action. When neither
  the action nor the app sets a working directory, the app data folder
  (`data/apps/<app-id>`) is used.
- The environment variables `RUNBAY_APP_ID`, `RUNBAY_ACTION_ID`,
  `RUNBAY_RUN_ID`, and `RUNBAY_APP_DIR` (the `data/apps/<app-id>` folder) are added.
- stdout and stderr are read through pipes and merged in arrival order; stderr
  lines are flagged so they can be colored differently.
- Every run is placed in a **Windows Job Object**
  (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) so **Stop** ends the whole process tree
  (e.g. `dotnet build` with its children, or the application being run).
  The shell is created suspended, assigned to the job, and then resumed, so it
  cannot start a process before it belongs to the job. It inherits only its
  standard handles, and it is created with the desktop app policy
  `PROCESS_CREATION_DESKTOP_APP_BREAKAWAY_DISABLE_PROCESS_TREE`: without it, the
  Microsoft Store (MSIX-packaged) PowerShell 7 starts its children outside the
  job, where neither Stop nor **Wait for all processes** sees them.
- Each action chooses what happens when its PowerShell script exits. **Wait for
  all processes** keeps the run active while managed children live. **Terminate
  child processes** stops remaining managed children and ends the run. **Keep
  child processes running** ends the run and releases remaining managed children;
  output capture ends after the queued script output is read. Every policy
  reports the script's exit code. Build + Run applies its policy to each step.
- Stop terminates the current managed process tree. Processes started outside
  the job and children released by a completed run remain available for reuse.
- No console window is shown (`CREATE_NO_WINDOW`).
- Output is decoded as UTF-8; RunBay sets `[Console]::OutputEncoding` to UTF-8
  through a startup argument so pwsh and 5.1 output is consistent.
- Log files hold the plain text of every line (ANSI escape sequences removed), so
  they read well in any editor. Scripts written by RunBay are saved as UTF-8 with
  BOM so Windows PowerShell 5.1 reads non-ASCII text correctly.

### 5.2 Action while the app is still running (`whenRunning`)

Checked when an action is triggered while the same app still has an active run:

| Value | Behavior |
| --- | --- |
| `ask` | Dialog: *Stop and run*, *Run in parallel*, *Cancel* (in the Full window, shown for the dialog when another mode is active) |
| `reject` | Not started; a short message says the app is still running |
| `restart` | The app's active runs are stopped, then the new action starts |
| `parallel` | Starts immediately alongside the active runs |

Different apps may always run in parallel.

A pipeline (§5.5) applies its rule to all apps it involves: active runs of any of them count,
and nothing starts when one refuses. A referenced action whose own rule is `reject` still
rejects when its app is busy. `if_running` applies to every involved app.

If the user starts an action while an agent-started run is active in the same
app, RunBay shows a warning with **Stop and run**, **Run in parallel**, and
**Cancel**. That decision overrides the selected action's saved rule.

### 5.3 On-screen output

- ANSI colors (basic SGR 16/256 colors, bold) are rendered; other escapes are dropped.
- The display buffer is limited to **10,000 lines per run** (ring buffer); old
  lines leave the screen, but the log on disk stays complete. The limit can be
  changed in settings.
- Lines are kept as compact text. Styled spans are created only for the rows that
  are visible, and new, dropped, or newly selected lines update only their own rows.
  The horizontal scroll range follows the longest line since the view was opened or
  cleared.
- Auto-scroll follows the output; it pauses when the user scrolls up and resumes
  when scrolled back to the bottom with no selection. A selection pauses follow
  mode; clearing it resumes following only when the view is at the bottom.
- The Full output panel and Compact/Icon output popups share mouse and keyboard
  selection while preserving ANSI span colors. Drag selects across lines,
  Shift+click extends from the anchor, double-click selects a word (letters,
  digits, `_`, `-`, `.`, `/`, `\`, `:`), triple-click selects a line, and a plain
  click clears the selection. Dragging beyond the view auto-scrolls using a
  timer that runs only during the drag.
- With output focused, Ctrl+C / Ctrl+Insert copy, Ctrl+A selects all retained
  lines, Shift+arrows / Shift+Home / Shift+End extend the focus, and Escape clears
  the selection. Ctrl+C without a selection does nothing and never stops a run.
  Right-click offers Copy (enabled with a selection) and Select all.
- When output overflows horizontally, a dedicated 20 px scrollbar lane sits
  below the text viewport in Full and Compact/Icon output views. Its whole
  height accepts dragging, uses an arrow cursor, and never starts text selection.
- When output overflows vertically, a dedicated 20 px scrollbar lane sits to
  the right of the text viewport in Full and Compact/Icon output views. Its
  whole width accepts dragging, uses an arrow cursor, and never starts text
  selection. The visible thumb is at least 32 px tall; dragging continues even
  when the pointer leaves the lane.
- Copying a selection strips ANSI codes and joins lines with `\r\n`; an end
  position at column zero excludes that empty final line. Selection positions
  use stable run-line indices and character columns, clamped when the ring
  buffer discards lines. Switching runs or clearing the view clears selection.
- Selection uses a theme color behind the original spans and a measured
  monospace character width for hit testing, the highlight, and horizontal
  scrolling. The width is the measured width of 1,000 characters divided by
  1,000, because Slint rounds measured text up to a whole pixel but draws glyphs
  at their real advance. Every span is placed at its own start column, so the
  highlight always covers exactly the text that is copied. CJK and emoji are
  treated as one column; wide-character handling is a known limitation, but a
  span after such characters still starts at its own column.
- Output panel actions: Stop, Copy all, Open log file, Clear view.
- **Pipeline steps**: the output of a pipeline run (§5.5) shows its steps in a list to
  the left of the output, in Full and in the Compact/Icon output popups. The first row,
  *All steps*, shows the progress (`2/5: Test`) or the result (`5 steps · 1 failed`) and
  the output of the whole run. Each step shows its status, name, target, and duration;
  steps of a parallel group are indented below a header.
  - Selecting a step shows only its lines, also while they arrive. *Copy all* then copies
    only those lines; the log file always holds the whole run. Opening a run starts with
    *All steps*. The Full panel and the popup each keep their own selection.
  - Up, Down, Home, and End select a step while the list has the focus.
  - A splitter resizes the list between 180 px and what leaves 280 px for the output; it
    starts at 240 px and keeps its width while the window exists. When the output area is
    narrower than 560 px, a dropdown above the output replaces the list.
  - For finished runs the steps come from the file next to the log (§4.2). A run without
    that file shows the plain output.
  - Step changes update only the rows that differ, so nothing redraws while idle.
- A console theme icon button cycles **Follow UI → Light → Dark → Follow UI**
  independently of the application theme, with Auto, Sun, and Moon icons and a
  tooltip naming the current mode and next choice. The saved preference is
  shared by the Full panel and Compact/Icon output popups and is available even
  before a run is selected. Follow UI (the default) follows the theme selected
  for the application, including Windows changes when the UI uses System.
  Background, default text, stderr, selection, and basic ANSI colors update
  immediately for existing and new output, preserving selection and scrolling.
  Extended palette entries (16–255) and RGB colors retain their original values.

- **Elapsed time**: run rows below an app (Full), run tabs, the Output panel
  header, and the Compact/Icon output popup header show how long a run has taken.
  A running run counts up live (`12 s`, `4 min 05 s`, `1 h 02 min`); a finished
  run shows its final duration. The live value advances once a second only while
  at least one run is active, so an idle RunBay neither polls nor redraws.

### 5.4 Status badges

Each active Build or regular Custom action shows a spinner. The Run action
and persistent Custom actions show a steady green lamp while active.
Build + Run shows a spinner during its Build step and switches to the steady
lamp only after a successful build enters its Run step. A failed build never
lights the Run lamp.

The same distinction appears on action buttons, app cards, navigation run rows,
output tabs and headers, Action History, and Compact/Icon output popups. Agent
actions retain their tertiary accent and agent markers. When several runs are
active, each action keeps its own indicator; an app's overall badge shows the
spinner while any Build/Custom step is active, then the lamp while only Run steps
remain. Finished runs keep their success, failed, or stopped icons.

Badges have tooltips and accessible labels explaining the state: Succeeded,
Failed, Stopped, Working, or Application running. The app badge identifies the
action and time of its last result, or the representative active action and the
number of active runs. The gray X means Stopped; the green check means Succeeded.

The floating icon uses the same aggregate distinction (active > failed > success,
with busy work taking precedence over Run lamps). The tray uses static badges:
blue for busy Build/Custom work and green for active Run steps. Merely keeping an
application running does not schedule spinner redraws.

### 5.5 Pipelines

- Before anything starts, every step is resolved. A missing app, action, or script, a
  single-use action, or another pipeline fails the start with a message that names the
  step.
- Stages run in order; the steps of a parallel group run at the same time. Every step has
  its own Job Object.
- A step that references an action uses that app's shell, working directory, and
  environment, the action's own values, the pipeline's `env`, and then the step's
  overrides, later values winning. It also uses the action's child-process policy. A
  Build + Run step runs build and then run as one step. An inline script behaves like a
  new Custom action of the owner app.
- The first failing step without `continueOnError` fails the pipeline. The steps after it
  are skipped except those with `always`. In a group, the other steps finish unless
  `failFast` is set, which stops them (except `always` steps) with the status `stopped`.
- The run ends with `success` when no such step failed, else with `failed` and the exit
  code of the first one. A step that timed out has no exit code. **Stop** ends every
  running step, skips the rest including `always` steps, and gives `stopped`.
- Added environment variables: `RUNBAY_PIPELINE_DIR` (a folder shared by the steps and
  deleted when the run ends), `RUNBAY_STEP_ID`, `RUNBAY_STEP_INDEX` (from 1),
  `RUNBAY_STEP_COUNT`, `RUNBAY_PIPELINE_STATUS` (`success` or `failed` so far),
  `RUNBAY_PREVIOUS_STEP_STATUS`, and `RUNBAY_PREVIOUS_STEP_EXIT_CODE`. The last two
  describe the stage before: for a group, its first failure or `success` with 0. They are
  empty for the first stage. `RUNBAY_RUN_ID` is the pipeline run in every step; the app
  and action variables are those of the step's target.
- The output has the marker `── <name> ──` before a step and `── parallel: <names> ──`
  before a group. Lines of steps in a group arrive live with the prefix `[<name>] `.
  Skipped and timed-out steps write a marker line.
- A saved pipeline is disabled while it has no steps or a step cannot be resolved.
- Its definition may change while it runs, as for other actions: a step uses the script
  that is saved when the step starts. An inline script of a running pipeline cannot be
  removed.
- A running pipeline shows the spinner. It counts as an active run of the owner app and
  of every app its steps use, for its whole duration, so Stop on any of their cards stops
  it.

## 6. Display modes

Modes are switched with a button in every mode and from the tray menu. The mode,
and the position and size of each mode's window, are remembered in the Registry. A position outside the monitors available at startup is
moved to the nearest monitor.

Full places the Profiles selector below the RunBay header and above Action
History. Compact places it beneath the caption, preserving the 360 px minimum
width. Icon puts it at the top of the app popup and offers Profiles in its
right-click menu. All use a scrollable Expressive menu with keyboard focus,
the active check, and a startup-default marker when designated. Reload profile,
Manage profiles, and Add profile follow the profile choices. Selection and
reload preserve the display mode. Manage and Add open Settings > Profiles.

### 6.1 Full

A regular, resizable window with a 36 px Slint title bar above the three-panel
layout. The bar shows an 18 px logo and RunBay at the left, and Minimize,
Maximize/Restore, and Close at the right. Empty space, the logo, and the title
are native drag targets. Double-click toggles maximize; the maximize button
supports the Windows 11 Snap Layouts flyout. Native resize edges, shadow,
rounded corners, Aero Snap, and the system menu are retained.
Full and Compact install their custom caption and saved taskbar policy when the
native window becomes available, including the initial startup. No Settings
change is needed to remove the native caption. A saved maximized Full window is
restored only after its native frame has been initialized.

```
┌──────────────┬───────────────────────────────────┬─────────────┐
│ Navigation   │ Output                            │ Action      │
│ ‹ [group] ›  │ ▸ My App · Build    ● running     │ History     │
│ [Find]       │ ───────────────────────────────── │ (flyout,    │
│    Build Run │ 10:15:30 Restoring packages...    │  can be     │
│    B+R  ⋯    │ 10:15:41 Build succeeded.         │  hidden)    │
│  ▸ App B  ✓  │                                   │             │
│ + Add app    │ [Stop] [Copy] [Open log]          │             │
└──────────────┴───────────────────────────────────┴─────────────┘
```

- The **Group Navigator** uses a 32 px row above the app list, with fixed
  Previous and Next buttons around a stretching dropdown in a shared rounded frame
  with inset separators. The options start with
  **All applications**, list named groups in tree order with indentation,
  and end with **Ungrouped** when it has apps. Each option shows its app count.
  Previous and Next wrap. Over the closed navigator, scrolling up selects the
  previous group and scrolling down selects the next. With the dropdown open,
  the wheel scrolls its options.
  A selected group includes its own apps and its descendants. The selected
  group's header is omitted. All includes error cards for unloadable apps.
- Click a group header to expand or collapse its branch. The
  global control collapses the current branches when all are expanded and
  expands them otherwise. Selection and collapsed group IDs are saved in
  `homeGroup` and `collapsedGroups` in `window-state.json`. All and expanded
  groups are the defaults. A missing saved selection returns to All.
- **Ctrl+F** focuses **Search apps…** on Full Home. Find matches
  case-insensitive substrings in app names and descriptions within the selected
  group tree. An outlined expand/collapse button sits beside the search field.
  Changing groups keeps the query. Search temporarily reveals
  matching paths, and group controls operate on the filtered branches. Escape
  clears the focused search field and restores normal expansion. The query
  and search-time expansion are session state. Filtering and collapsing
  preserve active runs and the selected output. Compact and Icon keep the
  complete app list and overall run status.
- Dragging an app card starts only from its icon and reorders cards
  within the same group in Full, Compact, and the Icon app list. A line marks
  the insertion position, edge dragging scrolls the list, and dropping saves
  the order. A filtered drop preserves the relative order of hidden apps.
  A click or cancelled drop leaves the order unchanged. *Move up* and *Move down*
  remain in the Full app menu. Each app shows its icon, name, badge, and action
  bar. Selecting an active or last run beneath the card displays its output.
- Card header More buttons share a fixed trailing position; app names and agent
  chips elide to fit without shifting the status badge or More button.
  The app name shows its description on hover in Full, Compact, and Icon.
- **Output**: output of the selected run (live while running). Multiple active
  runs are shown as tabs.
- Action controls use consistently sized, centered icon-only buttons with action
  name tooltips (32 px square in Full, Compact, and Icon). Direct and overflow
  action controls include any description as wrapped plain text. More is a 32 px
  circular icon button; it never stretches to fill the card header.
- A pipeline button works like any other action button. Its tooltip adds the running steps
  (`2/5: Test`), or why the pipeline cannot run while the button is disabled. While a
  step runs, the button of the action it references shows the running state on its own
  card, also in another app, and its tooltip names the pipeline and its app. The last
  run and history of that action do not change. This applies in Full, Compact, and Icon.
- The action bar shows visible root actions in sibling order and root
  separators as 1 px vertical rules in 8 px slots. More opens the scrollable
  action tree with overflow root actions followed by folders. It is available
  whenever there is an overflow or a folder with a visible action. A name
  filter appears for more than 15 visible entries; matches retain their folders.
  Expansion is shared with the editor and saved in `expandedFolders` in
  `window-state.json`, keyed by app ID. This applies in Full, Compact, and Icon.
- The chip beside Stop counts active hidden or grouped actions. Its tooltip
  includes action and agent names. Clicking it opens the newest listed run's
  output. It uses the tertiary color when any listed run came from an agent.
- While an app has active actions, its card shows a Stop icon that stops all of
  that app's active process trees, including parallel actions.
- **Panel splitter**: an 8 px draggable divider between Navigation and Output
  resizes both panels horizontally, with a resize cursor and a visible grip that
  highlights on hover or drag. Navigation starts at 320 px; dragging keeps at
  least 280 px for each panel when space permits, accounting for the history
  flyout. The requested width remains for the current session, including mode
  switches; shrinking the window temporarily clamps it to the available space.
- **Action History** (right flyout, opened with the *Action History* button):
  runs from every app's `history/index.jsonl`, newest first, filterable by
  app/action/status/source. The panel reserves 400 px, including 12 px outer
  insets. App/action dropdowns share one row. Status chips (Running, Success,
  Failed, Stopped) and source chips (Clicks, Agents, Command line) use separate rows. Each row
  permits one selected chip; no selection means all, and clicking the selected
  chip clears it. Selected chips show an 18 px check. Internal indices retain
  0 = all and the existing status/source order. Selecting an entry opens its log
  in Output; Up/Down selects and focuses adjacent entries. Pipeline runs have the
  `account_tree` mark and a line with their step progress or result, and open with their
  step list (§5.3).
- App menu: Edit, Move up, Move down, Open working directory, Open app data
  folder, Remove. (*Duplicate* is not in v1.)
- **Version**: the RunBay version (e.g. `RunBay 1.0.0-alpha.1`) is always
  visible in the window, outside the About dialog — at the bottom of the
  Navigation panel. When an update is ready, the *Update ready* badge sits next
  to it; clicking the version opens About.

### 6.2 Compact

A small resizable window (default about 360×420, minimum width 360 px). Its existing header is the
custom title bar: logo, RunBay, connected-agent indicator, theme, pin, Icon mode,
Full mode, Minimize, and Close. The logo, title, and empty space allow native
dragging; the agent indicator and controls remain interactive. Compact cannot
maximize (including double-click and Win+Up), and has no Maximize button.
The native frame retains resize, shadow, rounded corners, Aero Snap, and the
system menu in both taskbar settings.
The theme button cycles System → Light → Dark → System, sharing the saved
application preference with Full. The minimum width accommodates all header
controls even with a connected-agent indicator.

- The app list uses the same icon bar, More tree, pipeline states, and hidden-run chip as
  Full.
- A Stop icon appears directly in each app row while it has active actions,
  stopping all active runs of that app without opening its output popup.
- Action and Stop targets are 32 px square, shared with the Icon popup.
- **Message icon per app**: opens a popup with the output of that app's last
  run, live while running, with Stop and Open in Full buttons. Its output uses
  the same selection, copying, and follow-mode controls as Full (§5.3), with the
  configured on-screen line limit. The steps of a pipeline run appear as a dropdown, or
  as the list when the popup is at least 560 px wide.
- Buttons: theme, always on top (pin), switch mode, Minimize, Close.
- **Copy MCP setup** copies the Claude Desktop/Codex setup instructions (§15.1)
  directly from the Compact window.
- **Version**: the RunBay version is shown in a small footer of the window,
  with the *Update ready* badge next to it when an update is ready; clicking it
  opens About.

### 6.3 Icon

- A frameless round floating icon that can be dragged; size **Small 40 px /
  Medium 56 px / Large 72 px** (setting).
- When released after dragging, the icon **snaps to the nearest screen edge**
  (like an Android chat bubble); its position is saved.
- Clicking opens a popup with app cards (icon, name, badge, action buttons,
  message icon) that behaves like Compact. The popup closes on an outside click
  or Esc. It opens on the side of the icon that faces the screen (left when the
  icon sits on the right edge). The popup, the right-click menu, and agent
  snackbars are a separate small frameless window next to the icon; the icon
  and that window do not appear in the taskbar.
- The aggregated badge is shown in a corner of the icon.
- Action and Stop targets in the popup are 32 px square, matching Compact. Pipeline
  buttons behave as in Full.
- The message icon opens the same selectable output popup as Compact (§5.3), with the
  step dropdown for pipeline runs.
- Right-click: switch mode, always on top, icon size, Copy MCP setup instructions
  (§15.1), exit.

### 6.4 Always on top

Available in Compact and Icon modes and stored per mode. Full mode does not use
always on top.

## 7. Managing apps and actions

App editor dialog (from Full; Compact/Icon open Full for this):

- Name, optional multiline description, group, icon (pick a png/ico/svg file → copied to
  `data/apps/<app-id>/icon.<ext>`, replacing the previous icon), working
  directory (folder picker), shell, environment variables (key/value table).
- Action list: name, optional multiline description for executable actions, action icon (Material Symbols picker with preview and a
  Default for action choice, plus **Image…** / **Remove image** for a custom
  png/ico/svg that replaces the symbol), script, working directory/env override, `whenRunning`,
  retention, child process policy, and the persistent indicator for Custom
  actions. Add action offers missing standard roles plus Custom action and Pipeline.
- A pipeline shows its **Steps** in place of the script, and has no working directory or
  child process policy. Its environment applies to every step.
  - *+ Action* adds a step for an action, *+ Script* one with an inline script, and
    *+ Parallel group* a group with one step. New entries follow the selected one, or join
    the selected group.
  - A row shows the step's name, target, and options. A step that cannot run has an error
    icon that explains why. Steps of a group are indented below its header.
  - Drag the icon of a row to reorder it. Dropping a step on a group header, or beside a
    step of a group, moves it into the group; dropping it elsewhere moves it out. A
    group moves with its steps and disappears with its last one. Up and Down select,
    Alt+Up and Alt+Down move the entry through and out of groups, and Delete removes it.
  - The selected step has a name, app and action dropdowns or a script field, *Continue
    when this step fails*, *Run even after an earlier failure*, a time limit, a working
    directory, and environment overrides. A selected group has *Stop the other steps when
    one fails*. A missing app or action stays selected as *(missing)* until it is changed.
  - New steps get their id from their name, or their action, when the app is saved.
- Deleting an action or folder that pipelines of the same app use asks for confirmation
  and names those pipelines.
- The action editor uses the same tree as More. Add group folder nests inside
  the selected folder; Add separator inserts after the selected entry. Use the
  folder's name field to rename it and its descendants. The field filters
  slashes and control characters, trims leading spaces before editing and
  trailing spaces on rename, and allows up to 64 characters.
- Each eye toggles visibility. A folder's eye shows whether all, some, or none
  of its descendant actions and empty folders are visible. Turning a folder
  off or on changes its descendants.
  Hidden actions remain runnable and appear in the editor. Deleting a nonempty
  folder confirms the count and requires its actions and any dependent active
  Build + Run to stop first.
- Drag a row icon or separator to insert between entries or into a folder.
  Escape cancels, and edge dragging scrolls the tree. Folders travel with their
  descendants and cannot move into themselves. A session splitter resizes the
  tree. Arrow keys navigate and expand/collapse; Enter runs an action or toggles
  a folder, and Space toggles visibility in the editor.
- The tree marks single-use actions with the `auto_delete` symbol. Turn off
  **Delete after its run** during the run to keep the action as a normal hidden
  Custom action or pipeline. The image picker is disabled for single-use actions.
- A simple script editor (monospace, no highlighting) with an **Open in external
  editor** button (Windows `.ps1` association). Scripts are saved to
  `actions/<action-id>.ps1`. *Open in external editor* writes the current script
  to its file right away (the app must have been saved once); *Reload* reads the
  file back after editing it outside.
- The App Editor's Group selector lists existing groups in tree order. Its
  closed value is blank when the app has no group. Choose **Ungrouped** to
  clear the assignment.
- **Manage groups** on Full Home creates, renames, reparents, and deletes
  saved app groups. Group names are unique ignoring case and surrounding
  spaces. Renaming or changing the parent keeps the group ID, including its
  app assignments and descendants. Choose an eligible parent or **Top level**.
- Deleting a group requires confirmation. Its direct apps and subgroups move
  to the group's parent. At the top level, its apps become ungrouped and its
  direct subgroups become top-level groups. RunBay appends moved apps after
  the destination's existing apps in their original relative order. App data,
  action definitions, run history, and active runs are preserved.
- Validation: app names are unique; the working directory must exist when an
  action runs (otherwise the run fails with a clear message).

## 8. Settings

Settings uses a neutral split layout with a persistent Back button and a
200–208 px sidebar. Appearance, Startup & data, Action defaults, Profiles,
Updates, and Agents use 36 px navigation rows with 18 px icons and a purple selected
indicator. About RunBay opens the existing About dialog. A persistent footer
explains automatic saving.

The active category has a 24 px semibold heading and a short description.
Content is left-aligned, uses 24 px padding, and is capped at 720 px. Flat
sections use 14 px headings, 1 px dividers, and rows with 44–52 px minimum
heights. Rows grow with wrapped hints or multiple controls. Below 400 px of
content width, controls move beneath their labels. Tab traverses the controls
and reveals the focused control when it falls outside the scroll area.
Up/Down selects adjacent categories from the sidebar. Categories select on the
first mouse click without acquiring keyboard focus. Returning to a category
starts at the top of its content.

Default when-running and per-action retention values apply to newly created
actions. Use the editor to change an existing action. The single-use history
limit applies to each app's history pool.

Groups by category:

- Appearance: Interface (application and console themes), Floating window (icon size and
  Compact/Icon always-on-top), Taskbar (Full/Compact), Output (line limit).
- Startup & data: Load with Windows and Start minimized are global. Load last
  profile is the initial startup mode. Set default profile designates a local registration by ID.
  The name Default is independent of startup designation. Data folders are
  managed in Profiles.
- Profiles: select a profile and explicitly Set as active, search names,
  descriptions, and folders, or use a row’s More menu. Rows show the active
  and startup-default roles, the data path, and any availability error.
- In **Action defaults**, a tonal terminal icon marks the heading. Three rounded,
  outlined panels hold Running, History retention, and Single-use runs kept
  per app. Running and single-use retention place their controls on the trailing
  side at regular widths. History retention lists Build, Run, Build + Run,
  Custom, and Pipeline beneath a tonal heading. The segmented controls align in one column
  and Last N reveals the count and its unit below its control. At narrow
  widths controls stack below their row labels. Existing settings JSON uses
  the same fields and values.
- Updates: Automatic updates (switch with status hint), Manual check (separate
  item with a tonal Check now button).
- Agents: Connect (Claude Code, Claude Desktop, Codex), MCP access (selector and
  the explanation in §15.2), Setup (copy setup). Detection runs on a worker when
  the Agents category opens and after registration. Rows show detection,
  registration, and configured command/arguments; a different executable or
  --data-dir displays a warning and Reconnect. The click authorizes registration.
  Claude Code/Codex prefer their CLI (PATH, ~/.local/bin, then roaming npm;
  .exe/.cmd/.bat), without a console window and with a 30-second timeout.
  Claude Code uses user scope. Claude Desktop always edits its JSON configuration;
  clients without a CLI use JSON/TOML edits. Only runbay changes, an existing file
  is backed up to .bak, and replacement is atomic. Unparsable files stay unchanged.
  A result dialog shows CLI output/exit code or the restart requirement and offers
  Copy MCP setup.

Retention in Settings and the editor uses a connected button group with
Off / Last N / Forever. Only Last N shows a count field followed by "runs";
there is no clear button. Stored values, parsing and retention semantics stay
unchanged. Text fields and selection dropdowns use 36 px outlined controls with
6 px corners and primary focus outlines. Dropdowns open the shared Expressive
vertical menu described in §12.
The wrapper supports editing, selection, clipboard shortcuts, horizontal
scrolling and an editing context menu.

The app editor uses three bordered panels for App, Actions, and the selected
entry. Below 900 px, App, Actions, and Details use a panel selector. The
desktop action panel remains resizable. The selected action shows its name and
icon above the Script, Environment, and Behavior sections; a pipeline shows Steps
instead of Script (§7). The script gutter
shows line numbers and follows vertical scrolling. The external editor and
reload controls use the existing script operations. Behavior groups working
directory, when-running, child processes, and retention. Save is filled and
Cancel is tonal. Remove and Add variable use text buttons.

The Full navigation header has a single theme button at the right of the RunBay
title. Clicking cycles **System → Light → Dark → System**, saves the choice, and
applies it across all windows. Its icon is Auto for System, Sun for Light, or
Moon for Dark; the tooltip identifies the current mode and the next choice.
System restores automatic Windows theme tracking, including after a manual
override; it does not need periodic polling. The Settings theme selector stays
in sync with this button.

| Setting | Default |
| --- | --- |
| Theme | Follow Windows (Light / Dark / Follow Windows) |
| Console theme | Follow UI (Light / Dark / Follow UI); saved globally as `consoleTheme` |
| Rendering | Hardware (Hardware / Software); saved globally as `renderer`, applies after a restart |
| Load with Windows | Off |
| Start minimized | Off; saved globally as `startMinimized` |
| Floating icon size | Medium |
| Always on top (Compact / Icon) | Off / On |
| Taskbar icon (Full / Compact) | On / On; saved as `taskbarFull` / `taskbarCompact` |
| On-screen output line limit | 10,000 |
| Default retention for new actions | as in §2 |
| Single-use runs kept per app | 50, adjustable from 1 to 1000 |
| Default `whenRunning` for new actions | Ask |
| Auto update | On |
| MCP access (Off / Ask first / Unrestricted) | Ask first |
| Profile at startup | Load last profile |

The taskbar icon switches in Appearance show or hide the taskbar button of the
Full and Compact windows (the Icon mode window never has one). Changes apply
immediately to a visible window without activating it. Both windows keep the
same custom caption and regular frame in either setting; neither uses the tool
window style. A shared, zero-size, never-shown top-level owner suppresses the
taskbar button, keeping the windows eligible for zone-based layout tools such
as Shift+drag snapping. Owned windows may also be omitted from Alt+Tab; the
tray icon opens RunBay. With the taskbar button shown, Minimize minimizes
normally; with it hidden, Minimize hides to the tray and saves window state,
just like Close. The policy also applies to system-menu Minimize and Win+Down.
The Icon window and popup keep their existing tool window behavior. MCP
`update_settings` accepts `taskbar_full` and `taskbar_compact`.

The Appearance category's Console theme selector stays in sync with the console
theme buttons. MCP `update_settings` accepts `console_theme` (`follow`, `light`,
or `dark`); `get_settings` returns the saved `consoleTheme` preference.

**Rendering** selects how windows are drawn: **Hardware** uses the GPU through
OpenGL, **Software** uses the CPU and is the way out when a GPU driver draws
wrong or blank windows. The preference is machine-local, not part of a profile,
and applies after a restart. Its hint names the mode of the session when that
differs from the saved one. The mode of a session is chosen in this order:

1. `--renderer hardware|software`, for that session only. An invalid value is
   logged and ignored.
2. A failed hardware start: RunBay writes a marker in the runtime `meta` folder
   before it shows the first window with Hardware, and removes it after the
   first rendered frame and on a normal exit. A marker found at startup selects
   Software for that session and is removed; a message explains it and names
   the setting. The saved preference does not change. Every isolated instance
   has its own marker. An error creating the first window ends the process with
   the marker in place.
3. The saved preference.

Without OpenGL 2, Slint uses its software renderer by itself and the session
counts as Software.

Changing the preference in Settings asks **Restart now / Later**, naming the
active actions, which will be stopped, and the connected agents, which must
reconnect. *Later* keeps the saved choice. Nothing is asked when the choice
equals the mode of the session. The restart works like the one of an update
(§14.4) without `--renderer`; when the new process cannot start, RunBay stays
open and reports it. An update restart keeps `--renderer`. The argument never
appears in a copied MCP setup or a client registration. MCP `update_settings`
accepts `renderer` (`hardware` or `software`). An agent's change is only saved
and never restarts RunBay.

**Add profile** offers New folder, Existing folder, and Copy from profile.
Give the profile a unique local name, an optional multiline description, and a folder.
New explicitly initializes empty RunBay data. Existing requires recognizable
RunBay data. Add and Copy register the destination without activating it.
Copy selects profile settings, apps, actions, scripts, groups, and icons by
default. History is optional. Actions require apps, scripts require actions,
and history requires apps. App icons require apps and action icons require
actions. Omitted groups clear copied group references. Omitted scripts or
icons clear their references. Copies preserve working-directory and
environment values and use only selected RunBay files. The source must have no
active runs. Use a destination without existing RunBay data. Publication
preserves unrelated contents and registers only after the files are ready.

**Edit profile** changes name, multiline description, or Data folder, with Choose folder
to locate an existing dataset. Repointing preserves the registration ID and
leaves the former folder in place. Editing the active folder uses the same
transition as switching. On startup or reload errors, recovery shows the
unavailable selection and registered alternatives, with Locate folder and Add
profile. RunBay does not silently recreate or activate another folder.

**Switch and reload** preflight the destination and resolve dirty app drafts
with Save, Discard, or Cancel. Save detects external changes to the edited app
and its files. If runs are active, Stop all and switch or Stop all and reload
waits for managed processes off the UI thread. Cancel and stop failure retain
the current context. Successful transitions reload definitions, groups, action
defaults, view state, scripts, icons, and history. Output, searches, pending
app confirmations, and Undo belong to the previous context and are cleared.
Use Reload profile after an external Git change. RunBay does not watch folders
or run Git commands.

**Remove profile** unregisters an inactive profile. At least one profile must
remain. Replace a designated startup default or select Load last before
removing it. The optional, initially off, Delete profile folder and all
contents permanently deletes the exact confirmed folder, including Git
metadata and other files, and preserves its parent. There is no Undo. A
failed or partial deletion retains an identifiable registration for recovery.
Unregister-only is available for a missing folder.

**Load with Windows** writes a `RunBay` value under
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run` holding the executable path
with the `--autostart` argument; turning it off removes the value. With
`--autostart`, RunBay opens the last mode and position.

**Start minimized** keeps every window closed when RunBay starts, whether Windows, the
MCP bridge (§15.1), or the user starts it (user decision 2026-12-23); only the tray icon
appears, and it opens the last mode and position. Starting RunBay again while it is
running also opens them (§10). The window still opens when RunBay restarts itself for an
update or another rendering mode, cannot open its profile, fell back to Software
rendering, or has no tray icon. MCP `update_settings` accepts `start_minimized`.

## 9. System tray

- Tray icon with the aggregated badge.
- Left click: show/focus the window of the active mode.
- Menu: Full / Compact / Icon, Always on top, Load with Windows, Software
  rendering, Check for updates (or *Restart to update* when an update is ready),
  Exit.
- *Software rendering* shows and toggles the saved Rendering preference (§8). Its
  restart question is a native Windows message box outside the UI thread, so it
  is usable while RunBay's own windows are unreadable.
- Closing the window (× button in the custom title bar) in Full/Compact **hides it to the tray** instead
  of exiting. Exiting is only through the Exit menu.
- A window that is hidden, in the tray or because another mode is active, releases its
  native window, graphics context, and drawing buffers. Showing it creates a new
  native window with the same position, size, maximized state, theme, always on top,
  and taskbar setting. Its content is kept: the page, unsaved editor input, scroll
  positions, and the output selection.
- The Compact window, the floating icon, and the icon popup are created when they are
  needed for the first time and then get the complete current state. A session that
  stays in Full never creates them.
- Exiting with active runs → dialog: *Stop all and exit* / *Cancel*.

## 10. Single instance

Only one instance per user. Starting RunBay again focuses the window of the
running instance and exits; a start with `--autostart` exits without showing it.
The instance is found through its named pipe, which also serves the MCP bridge
(§15.1). The pipe opens its next instance before it hands over an accepted
connection, so a running RunBay is always found.

Standard launches keep the normal per-user pipe across profile changes. The GUI
selects its startup profile from the Registry. The bridge uses its stable
discovery cache and the same pipe regardless of the selected folder.

`--data-dir <path>` creates an isolated instance with its own pipe, settings,
and runtime files. The selected folder is the single fixed profile. Inventory,
startup-profile selection, repointing, and removal are locked. Reload is
available. The override is preserved when RunBay restarts.

`--renderer hardware|software` sets the rendering mode of one session (§8).
`--no-activate` is a development option for measurements: windows open without
taking the focus, and the Icon popup stays open without it. `--visit-modes` is one
too: it shows Compact, Icon, and the Icon popup once after startup and returns to
the saved mode.

## 11. Non-functional targets

| Aspect | Target |
| --- | --- |
| Startup until the window is shown | < 300 ms (cold start, SSD) |
| Idle memory with Software rendering | < 30 MB in Icon and Compact, < 60 MB in Full with 10,000 output lines |
| Idle memory with Hardware rendering | < 146 MB in Icon, < 151 MB in Compact, < 117 MB in Full with 10,000 output lines, < 75 MB hidden to the tray |
| Showing a hidden window | < 300 ms |
| Idle CPU | ~0%: no redraw or polling while there is no output |
| Distribution | A single executable, no installer or extra runtime; a fresh installation initializes `data/` next to the executable |
| Data writes | Atomic; a corrupted data file does not stop the application (that app is marked as errored) |

Memory is the working set after 10 s without activity, measured with
`scripts/measure-memory.cmd`. The Hardware values are the measured results plus 10%;
most of that memory belongs to the graphics driver, so they depend on the GPU. The
working set is never trimmed artificially.

Process output is batched to the UI (e.g. every 50 ms) so heavy output does not
overload rendering.

## 12. Design language — Material 3 Expressive

- Windows are drawn with the GPU or the CPU (§8, Rendering). With Software the
  look adapts, because the CPU renderer draws no shadows: menus, dialogs, the
  action filter menu, and the output card get a 1 px `outline-variant` border. The
  busy icon fades between full and 35% opacity about every 1.2 s instead of
  rotating, in at most 10 steps a second and only while it is busy and its window
  is open. An open selector shows an up arrow instead of rotating its arrow.
  Content inside rounded surfaces is clipped to a rectangle.
- Based on Slint's built-in `material` style, extended with RunBay tokens: M3
  color roles (primary, secondary, tertiary, surface container, error) for
  Light/Dark, Segoe UI typography, neutral desktop surfaces, and a purple
  primary accent. App action icons retain their Expressive shape transitions.
- Shared switches use 36 × 20 px tracks. Selected tracks use primary and
  selected thumbs use on-primary for clear contrast in both Light and Dark.
  Unselected switches use surface-container-highest with outline borders/thumbs.
- Selection dropdowns in Settings, the app editor, and History filters, plus
  app action, Add action, overflow, and floating-icon menus share the standard
  vertical menu from [Material 3 Expressive menus](https://m3.material.io/components/menus/specs).
  The action tree uses 36 px rows with 20 px indentation and icon slots,
  case-sensitive folder paths, and 1 px separators in 9 px rows. Status icons
  sit on the row centerline with the label and leading icon. The editor keeps
  a fixed trailing eye column, revealing a visible eye on hover or focus.
  Surfaces use surface-container-low, 8 px outer corners and elevation. Menu
  entries use 36 px targets, 2 px gaps/insets, 12 px horizontal padding, 18 px
  icons, and 14 px medium text. Selected entries use tertiary-container /
  on-tertiary-container and a check, with 6 px corners. Hover, focus, press, and disabled states remain distinct.
  Dropdowns open below their field, constrain long lists to six visible rows
  with scrolling, and expose their current value and expanded state to
  accessibility. Up/Down and Home/End move the highlight; Enter/Space commits
  the choice and Escape or an outside click dismisses without changing it.
  Keyboard dismissal returns focus to the field. Existing stored indices and
  selection callbacks are preserved.
  The dropdown arrow points up only while its popup is open and returns down
  after selection, Escape, Tab, or an outside click, independently of focus.
- Expressive motion: short spring transitions for the Action History flyout, the
  icon popup, and badge changes; no animation while idle.
- Shared text buttons and outlined fields are 36 px high with 6 px corners.
  Settings rows and navigation follow the metrics in §8.
- Filter chips are 32 px high with 8 px corners, 1 px outline-variant borders
  and on-surface-variant labels. Selection uses secondary-container /
  on-secondary-container, no border, and an 18 px check.
- Small connected button groups are 36 px high with 2 px gaps, 6 px outer
  and selected corners, and 4 px inner corners.
- Keyboard focus uses a 3 px secondary ring at a 2 px outer offset, following
  the control shape; list rows use an inward -3 px offset. Shared buttons,
  switches, chips, connected segments, Settings navigation, editor action rows
  and History rows support Tab/Shift+Tab and Enter/Space. Mouse activation does
  not acquire focus on these controls. Secondary/on-secondary are
  #625b71/#ffffff in Light and #ccc2dc/#332d41 in Dark. The shape scale is
  4/8/12/16/20/28/32/48/full.
- Navigation position, chip/segment selection and focus opacity animate only
  on interaction with motion-fast (120 ms): ease-out for color/position/focus
  and ease-out-back for connected shapes. The Full console toolbar starts
  12 px below the 36 px caption, exceeding its 8 px minimum.
- Full caption buttons are 46×36 px with 16 px Material Symbols Rounded icons
  (Minimize, Maximize/Restore, Close). Compact caption controls use the existing
  32 px SymbolButton style. Icons use `on-surface-variant`; hover/press use the
  existing state layers, and Close hover uses `error` / `on-error`. Inactive
  caption titles and buttons are dimmed. Caption controls expose button roles
  and Minimize, Maximize/Restore, or Close accessibility labels. Windows 11
  rounded corners are requested explicitly. Caption metrics follow layout and
  per-monitor DPI changes without idle polling.
- Pipeline step lists use 44 px rows with 10 px corners, `secondary-container` for the
  selected step, and the `call_split` symbol for parallel groups. Steps that have not
  started show an empty circle, and skipped ones a circle with a bar.
- UI icons (buttons, toolbars, menus, badges): **Material Symbols Rounded**
  (Google, Apache-2.0). Only the icons in use are added to the repository as SVG
  files, embedded at build time with `@image-url`, and tinted with theme tokens
  through `colorize`; no icon font is bundled. Custom action images (§4.1) are
  the only exception and are drawn in their own colors. Filled variants mark active
  states where applicable; action buttons replace their selected idle symbol
  with the spinner or Run lamp defined in §5.4. The
  Apache-2.0 license text ships in `THIRD-PARTY-NOTICES.md` and is listed in the
  About dialog.
- Console output uses a monospace font (Cascadia Mono when available, falling
  back to Consolas).
- Button and connected-agent tooltips appear after a short hover delay in a
  popup above the surrounding content, so app cards and scroll views cannot
  cover or clip them. Each popup has one rounded surface in the inverse theme
  colors. Plain text tooltips size to their content up to 340 px and wrap at
  word boundaries. Tooltips disappear when the pointer leaves their target.
- The "Made with Slint" attribution is shown in the About dialog, as required by
  Slint's royalty-free license.

## 13. Architecture (outline)

One application crate (`runbay`) with these modules:

| Module | Responsibility |
| --- | --- |
| `data` | Profile inventory, migration, data transactions, app storage, history, and retention |
| `runner` | Spawn PowerShell, Job Object, pipe reading, run status, `whenRunning` rules |
| `ansi` | Parse SGR into colored segments |
| `ui` | Slint components (`.slint`) per mode, theme tokens, model bindings |
| `platform` | Profiles Registry adapter, tray, autostart, Windows theme detection, and monitor positions |
| `update` | Release lookup, download, checksum verification, executable swap |
| `ipc` | Named pipe server in the GUI instance and the versioned internal protocol |
| `cli` | Command-line interface: argument parsing, output, exit codes, and the `runbay` command file (§15.5) |
| `mcp` | `--mcp` bridge: MCP over stdio, tool schemas, mapping to `ipc`; confirmation, agent markers, and undo live in the GUI side |

The profile service coordinates the GUI and IPC host. The host keeps its
sessions and grants when the service replaces the active Store and RunManager.
Captured IDs and generations qualify pending requests and UI callbacks. The
runner works on its own threads and posts events through Slint’s event loop.
Process-owned logs, discovery, and updates use the global runtime location.

## 14. Versioning, releases, and auto update

### 14.1 Versioning

- SemVer 2.0. The first version is **`1.0.0-alpha.1`**.
- Stages run in order **alpha → beta → release**, e.g. `1.0.0-alpha.1`,
  `1.0.0-alpha.2`, `1.0.0-beta.1`, `1.0.0`. A later version starts again at alpha
  (`1.1.0-alpha.1`).
- The version lives in `Cargo.toml`, kept equal to the newest release note, and is
  embedded in the executable (shown in About and in the Windows file properties).
  The release build takes the version from the release note.
- **No channels**: there is a single update line. The updater offers the
  highest version published, whatever its stage. Users on a stable release will
  therefore also receive the next alpha/beta once it is published.

### 14.2 GitHub releases

- Maintainer checkout setup uses `scripts/setup-workspace.cmd`: `work-bench`
  tracks the private repository through `private`, while `main` tracks the
  public repository through `origin`. Default development pushes target
  `private`; a local pre-push hook refuses non-main updates on `origin`.
  Setup preserves files and commits, reports histories needing integration,
  and performs no push, merge, reset, repository creation, or branch deletion.

- Each version is a Git tag `v<version>` (e.g. `v1.0.0-alpha.1`) with a GitHub
  Release of the same name. Alpha and beta releases are marked as
  *pre-release* on GitHub; this marking is informational only and does not
  affect the updater.
- Release assets:
  - `RunBay.exe` — the portable executable (x64).
  - `SHA256SUMS` — SHA-256 checksums of the assets, in `sha256sum` format.
- Every version needs a release note `doc/ReleaseNote/<version>.md`; its file
  name is the source of the version and its content is the body of the GitHub
  Release. Format and rules: [doc/ReleaseNote/README.md](ReleaseNote/README.md).
  The note of the next version is prepared in `doc/ReleaseNote-Candidate/` and
  moved to `doc/ReleaseNote/` to release it; the candidate folder does not start
  the Release workflow. Immediately after moving it, create a fresh candidate
  with the same stage/channel number raised by one (or PATCH + 1 after a final
  release), with `Previous` pointing to that release. Released notes stay only
  in `doc/ReleaseNote/`. Every bug update, user-facing code fix, or new feature
  updates and tidies the candidate in the same change, including its summary
  and categories, so publication needs only a final consistency check.
- Publishing is automatic: the [Release workflow](../.github/workflows/release.yml)
  runs only on a push to `main` that changes `doc/ReleaseNote/**`; other pushes
  do not start it. It runs CI first, then releases the single release note that has no `v<version>` tag
  yet: builds `RunBay.exe` with that version, tags `v<version>`, and creates the
  release with its assets. Without an untagged release note nothing is published.
- Installing: `scripts/install/install.ps1` (run from the README with
  `irm … | iex`) picks the highest non-draft release like the update check
  (§14.3), verifies `RunBay.exe` against `SHA256SUMS`, installs it in
  `%LOCALAPPDATA%\Programs\RunBay\` (or `-InstallDir`), adds a Start menu
  shortcut, and starts RunBay. It refuses to replace a running RunBay.
- Auto update needs the repository and its releases to be **public**; the
  updater does not use GitHub credentials.

### 14.3 Update check

- With auto update on, RunBay checks **on startup** and **every 6 hours** while
  running. *Check for updates* (tray menu and About/settings) checks immediately,
  even when auto update is off.
- The check calls the GitHub REST API
  `GET /repos/MatrixCode-ID/RunBay/releases` (the `latest` endpoint skips
  pre-releases, so it is not used), ignores drafts, parses the tag versions, and
  picks the highest one by SemVer precedence. It sends `If-None-Match` with the
  last `ETag` (stored in `%LOCALAPPDATA%/RunBay/meta/update.json`) to stay well inside the
  unauthenticated rate limit.
- A failed check (offline, API error, rate limit) is silent apart from a log
  entry; a manual check shows the error.
- Development option: the environment variable `RUNBAY_UPDATE_API` replaces
  `https://api.github.com` (used by tests with a local server).

### 14.4 Download and install

1. When a newer version is found, `RunBay.exe` and `SHA256SUMS` are downloaded
   in the background to `%LOCALAPPDATA%/RunBay/meta/update/`.
2. The checksum of the downloaded executable must match `SHA256SUMS`; on a
   mismatch the download is discarded and reported.
3. RunBay shows an **Update ready** badge (next to the version in Full and
   Compact, tray icon, About) with the new version and a link to its release
   notes.
4. The update is installed only when the user chooses **Restart to update**.
   If actions are running, the user is asked first: *Stop all and update* /
   *Cancel*.
5. Install: the running `RunBay.exe` is renamed to `RunBay.exe.old`, the new
   executable is moved into place, and RunBay restarts in the same mode and
   position with `--updated`. The new process waits (up to 15 seconds) for the
   old one to release the pipe instead of activating it. On the next startup
   `RunBay.exe.old` deletion is best effort: if an older bridge still uses it,
   the failure is logged at debug level and retried on the next startup.
6. If the new executable cannot be moved into place (e.g. no write access to the
   folder), the old executable is restored and the error is shown with the
   download location for a manual update.

The `data/` folder is never touched by an update. Changes to the data format
must stay readable by the new version (migrations run on startup) and are
listed in the release notes.

### 14.5 Settings

- **Auto update** (default on): turning it off stops the periodic and startup
  checks; manual checks remain available.
- A version the user dismisses with **Skip this version** is not offered again
  until a newer one is published (older versions are not offered either). The
  About dialog shows *Restart to update*, *Skip this version*, and *Release
  notes* while an update is ready.

## 15. MCP server for agents

Coding agents (e.g. Claude Code, Codex) can use RunBay through the Model Context
Protocol to manage apps, actions, and settings, and to build and run apps.

### 15.1 Connection: stdio bridge

**Copy MCP setup instructions** is available in Full Settings > Agents, as a
button in Compact and the Icon app popup, and in the Icon/badge right-click menu.
It copies one English guide that can be pasted into Claude Desktop or Codex,
with the current
executable path, `--mcp`, and any explicit `--data-dir` launch arguments. The
guide includes Claude Desktop JSON, a PowerShell `codex mcp add` command, Codex
TOML configuration, reload steps, and a read-only `list_apps` connection check.
It explains how to preserve existing configuration and adapt paths on another
computer. Copying shows a confirmation snackbar or a clipboard error; it leaves
client configuration and RunBay access settings for the user to apply.

```
Agent (MCP client)
   │  stdio, JSON-RPC (MCP)
   ▼
RunBay.exe --mcp          ← bridge: no window, no business logic
   │  named pipe \\.\pipe\RunBay-<user SID>
   ▼
RunBay (GUI, single instance)  ← runs actions, stores data, updates the UI
```

- The agent starts `RunBay.exe --mcp` as a stdio MCP server, e.g.
  `{"command": "C:\\Tools\\RunBay\\RunBay.exe", "args": ["--mcp"]}`.
- The bridge passes opaque MCP JSON-RPC lines between stdio and the GUI. The GUI
  owns initialization, the catalog, tool execution, confirmations, and progress.
- Stream connections begin with `{"type":"stream","protocol":2,"session":"<id>","resume":false}`.
  Framing is frozen: one hello followed by MCP JSON lines in both directions.
  Stream versions >= 2 and unknown hello fields are accepted. Protocol 1 session/call
  connections remain supported for bridges running from older executables.
- The GUI atomically refreshes `%LOCALAPPDATA%/RunBay/meta/mcp-cache.json` on startup when discovery
  changes. It contains `serverInfo`, `instructions`, `capabilities`, and `tools`.
  The bridge answers supported initialization and tools/list from that cache
  without starting the GUI. The first other request connects, replays any cached
  initialization and initialized messages, and forwards the request. With no
  usable cache, initialization connects immediately. The bridge never builds its
  own tool catalog. Explicit-folder instances cache in their own folder. The
  bridge can read a legacy cache when the global cache is missing.
- If a bound pipe is busy during startup, the bridge waits for it within the
  same 10-second deadline used for launching the host and replaying initialization.
- The stream is the agent session. The GUI initializes a two-worker Tokio runtime
  lazily and runs blocking confirmations/execution away from its UI/runtime threads.
- A pipe closure fails in-flight requests with JSON-RPC error -32000,
  "RunBay restarted; retry the call". New requests are held during reconnect
  for up to 10 seconds, including GUI startup if needed and initialization replay.
  The bridge reconnects with resume=true and replays initialize and initialized
  when cached; a client without a handshake registers a new session on its first
  tool request. The GUI then announces tools/list_changed.
  If reconnect fails, held requests get the same error; later requests try again.
- The named pipe is shared with single-instance activation, permits only the
  current Windows user, and opens no network port.
- A GUI started by the bridge does not inherit the agent's stdio handles and
  leaves the agent's job object when allowed, so closing the agent does not close
  RunBay.
- Development option `--headless` (with `--data-dir`): serves the pipe without a
  window, for integration tests. Confirmations are denied in this mode.
- Several agents may be connected at the same time, each through its own bridge.
- The agent name shown in the GUI comes from `clientInfo.name` in the MCP
  `initialize` request. A blank name is shown as "Agent".
- Clients on MCP protocol 2026-07-28 or later can connect without `initialize`.
  Each request carries its protocol version, client capabilities, and client
  info in `_meta`.
  The stream registers its session on the first `tools/list` or `tools/call`
  using the name from `io.modelcontextprotocol/clientInfo`. A later
  `initialize` updates the name without clearing an existing **Allow all**
  grant. Once a tool request has selected the inline lifecycle, subsequent
  tool requests still require `_meta`. The session and its grants end when
  the stream closes.

### 15.2 Access setting

The global **MCP access** setting in the GUI decides what agents may do:

| Value | Behavior |
| --- | --- |
| **Off** | Every tool call fails with "MCP access is turned off in RunBay". |
| **Ask first** (default) | Read-only tools run directly. Every tool that runs, stops, or changes something shows a confirmation dialog in RunBay. |
| **Unrestricted** | Tools run without confirmation except app and profile removal. |

The Settings selector explains the selected access level:

- Off: "Every agent request is refused."
- Ask first: "Agents can read apps and runs. RunBay asks before an agent runs,
  stops, or changes anything."
- Unrestricted: "Agents can run, stop, and change apps and actions without asking."

Confirmation dialog (shown in the Full window, which is brought to the front
for the dialog also while Compact or Icon mode is active and hidden again after
the answer): agent name, the requested operation in plain words (e.g. *Run "Build"
of My App*, *Change the script of My App › Build*), and the buttons **Allow**,
**Allow all from this agent until it disconnects**, and **Deny**. Without an
answer within 2 minutes the call is denied. The tool result tells the agent when
a call was denied.

### 15.3 Tools

Profile-scoped app, action, icon, history, output, run, and settings tools accept
optional `profile_id`. Omission captures the active profile when the request is
accepted. Explicit IDs can read and edit inactive folders. `run_action`, `run_once`,
and `run_pipeline` require explicit activation before running in another profile.
Run lookup and waits retain the original profile context. `get_settings`
returns effective preferences with the profile ID. `update_settings` saves each
field to its global or profile owner. MCP access is editable only in the GUI.

| Profile tool | Purpose |
| --- | --- |
| `list_profiles` | List the local inventory, availability, active and startup-default roles. |
| `get_profile` | Read a registration, including its stable ID, name, description, path, and availability. |
| `add_profile` | Register a folder with `mode: new` or `existing`. |
| `copy_profile` | Select categories from `source_profile_id` and register a copy. |
| `update_profile` | Edit a name, description, or folder. Omitted fields keep their values. |
| `activate_profile` | Switch the GUI and runner to the specified profile. |
| `reload_profile` | Reread the chosen profile, without activating an inactive target. |
| `delete_profile` | Unregister an inactive profile. `delete_folder: true` requests whole-folder deletion. Always confirmed in the GUI. |
| `set_profile_startup` | Choose `mode: last` or `mode: default` with `profile_id`. |

Activation, reload, and active-folder repoint require `stop_running: true`
when runs must stop. The global confirmation policy still applies. Without
that argument, the request reports the active runs and leaves them running.
Switching preserves connected clients and their existing grants.

Read-only (never need confirmation):

| Tool | Purpose |
| --- | --- |
| `help` | Feature overview with no arguments; optional `topic` selects a feature guide or exact tool reference, with arguments/defaults, constraints, results, and JSON examples. Unknown topics list valid topics/tools. Server instructions advertise help; guides cover apps, actions, running, output, history, settings, and agents. Catalog-backed references stay current with tools. Help changes no user data and follows existing read access rules. |
| `list_apps` | Apps with id, name, description, group, order, last run status, and their actions with descriptions |
| `get_app` | One app with all settings, actions, and script contents |
| `list_runs` | Run history, filterable by app, action, status, and source; newest first, with `limit` |
| `get_run` | Status, exit code, start/end, source, and log path of one run; `steps` of a pipeline |
| `read_output` | Output of a run (live while running): `tail` lines, or `offset` + `limit` lines. `step` returns only the lines of one pipeline step, and offsets then count within it |
| `get_settings` | RunBay settings |

Run (confirmation in *Ask first*):

| Tool | Purpose |
| --- | --- |
| `run_action` | Start an action. `wait` (default `false`): `true` waits for the run to end, up to `timeout_seconds` (default 600), and returns status, exit code, duration, and the last `tail` lines (default 200); `false` returns the `run_id` at once. When the run outlives the timeout it keeps running and the result says so. |
| `run_pipeline` | Create and immediately run a hidden single-use pipeline from `app_id`, `name`, and `stages`, with an optional `env`. A step takes `action_id` (with `app_id` for another app) or `script` with `name`, plus `id`, `continue_on_error`, `always`, `timeout_seconds`, `working_directory`, and `env`. A group is `{parallel: [steps], fail_fast}`. Step ids are generated from the name when omitted. The conflict rule comes from Action defaults. `wait`, `timeout_seconds`, `tail`, and `if_running` work as in `run_action`. |
| `run_once` | Create and immediately run a hidden single-use action from `app_id`, `name`, and `script`. Optional `working_directory` and `env` are inherited when omitted. The conflict rule comes from Action defaults. `wait`, `timeout_seconds`, `tail`, and `if_running` work as in `run_action`. |
| `wait_run` | Wait for a started run, with the same result as `run_action` with `wait: true`. Waiting changes nothing, so it is never confirmed |
| `stop_run` | Stop a run (whole process tree) |

The `whenRunning` rule of the action applies. For `ask`, an agent cannot answer
the GUI dialog; `run_action` therefore takes `if_running` (`restart` or
`parallel`). Without it, the call fails with "app is running" and lists the
active runs. `reject` always rejects.

While a run is waited on, the bridge sends MCP progress notifications with new
output lines when the agent supplied a progress token.

Tool results are returned both as JSON text content and as `structuredContent`;
failures are tool results with `isError: true` and a message for the agent.

In *Ask first*, one confirmation shows the `run_once` script and covers launch.
A rejected start discards the temporary action and script. Finished runs retain
their history and output. `list_apps` and `get_app` expose `singleUse` on actions.
`get_run` and `list_runs` expose `singleUse`, `pipeline`, and `actionName`.

The confirmation of `run_pipeline` lists every stage with its target, options, and
inline scripts, and covers the whole call. The results of `run_pipeline`, `wait_run`,
`stop_run`, and `get_run` include `pipeline: true` and `steps`: id, name, group, app,
action, status (`pending`, `running`, `success`, `failed`, `stopped`, `skipped`), exit
code, start, and end.

Edit apps (confirmation in *Ask first*):

| Tool | Purpose |
| --- | --- |
| `create_app` | Add an app (name, description, group, working directory, shell, env) |
| `update_app` | Change app fields, order, or group |
| `delete_app` | Remove an app and its history; **always** confirmed in the GUI, even when *Unrestricted* |
| `set_app_icon` | Copy an image file (png/ico/svg) as the app icon |
| `set_action_icon` | Copy an image file (png/ico/svg) as an action's custom icon (`iconFile`); an empty or missing `path` removes it |
| `set_action` | Create or update an action, including its Material Symbol `icon` (null resets to default), script, working directory, env, `whenRunning`, and retention. `kind` can restore a missing `build`, `run`, or `buildRun` role; without `kind`, reserved new ids `build` / `run` / `build-run` restore that role, while other new ids create custom actions. `kind: "pipeline"` with `stages` (as in `run_pipeline`), a `name`, and an optional `env` creates a pipeline. Existing kinds cannot change, and duplicate standard roles are rejected. |
| `delete_action` | Remove an action by `action_id`, a folder and its contents by `folder_path`, or a separator by `separator_path` and `index`. Active actions and any dependent Build + Run must stop first. |

`list_apps` includes `path` and `visible` on runnable actions. `get_app`
returns all typed action entries. `set_action` accepts `type`, `path`,
`index`, and `visible`. Use `new_path` with a folder to rename or move it.
Sibling index collisions name the conflicting entry. Standard roles and hidden
actions remain runnable by ID; folders and separators cannot run.

`create_app`, `update_app`, and executable-action `set_action` accept a
multiline string or `null` for `description`. An omitted key preserves the
description on updates. Empty or whitespace-only text and `null` clear it.
`list_apps` and `get_app` return configured descriptions.

For a runnable action, `set_action` also accepts `child_processes` and, for
Custom actions, `persistent`. The MCP help topic `groups` shows examples.

For a pipeline, `stages` in `set_action` replaces the whole list, including the inline
scripts; without it the stages stay. `script`, `working_directory`, and
`child_processes` are refused. Its confirmation shows every stage and script. `get_app`
returns `stages` in the same form with the inline scripts, so they can be changed and sent
back; `list_apps` returns them without the scripts. The confirmation of `delete_action`
names the pipelines of the app that use the removed actions. `run_action` starts a saved
pipeline.

`set_action` rejects `singleUse`. Use the editor to keep a single-use action.
`set_action_icon` rejects image changes for single-use actions.
Use `stop_run` to end a single-use run and let RunBay remove the action.

Edit settings (confirmation in *Ask first*):

| Tool | Purpose |
| --- | --- |
| `update_settings` | Change settings, except **MCP access** itself, which only the GUI can change; `renderer` is saved and applies after the user restarts RunBay |

### 15.4 Agent activity in the GUI

- **Action buttons**: a run started by an agent shows its running state in the
  **tertiary** color (runs started by a click use primary), with a small agent
  icon (Material Symbols `smart_toy`) in the corner of the button, and the button plays its
  press animation as if pressed.
  A pipeline started by an agent also marks the button of the action its current step
  uses, on that action's card. Its running steps use the tertiary color in the step list.
- **Agent chip**: app cards, output tabs, and Action History entries of agent
  runs show a chip **"by <agent name>"**.
- **Action tree**: active action rows keep their running and agent markers, and
  folder rows reflect descendant runs. The hidden-run chip includes agents in
  its tooltip and opens the latest hidden or grouped run.
- **Single-use marker**: output tabs, the editor, hidden-run tooltip rows, and
  Action History mark single-use runs with `auto_delete`. The launch snackbar
  has no Undo, and automatic deletion is silent.
- **History**: every run records `source` (`ui`, `mcp`, or `cli`) and, for MCP, the
  agent name; Action History can filter by source.
- **Connection indicator**: while at least one agent is connected, the tray icon
  and the floating icon show a small dot; hovering lists the connected agents.
- **Changes**: when an agent changes an app, action, script, or setting, a
  snackbar shows what changed (e.g. *Claude Code updated My App › Build script*)
  with **Undo**, which restores the previous state of that change. An app
  removed by an agent is moved to `data/meta/trash/` so Undo can bring it back;
  the trash is emptied on the next start. The snackbar
  shows in Full and Compact mode, and next to the floating icon in Icon mode.

### 15.5 Command-line interface

`RunBay.exe <command>` runs, lists, and stops saved actions from a terminal or script
(user decision 2026-12-28). `RunBay.exe` without a command opens the window as before;
`--data-dir` goes before the command.

| Command | Purpose |
| --- | --- |
| `run <app> <action>` | Run an action, show its output from the first line, and exit with its result. `--if-running restart\|parallel` answers the `ask` rule, `--no-wait` prints the run id and returns at once. |
| `list [<app>]` | Apps with the ids and names of their actions; running actions are marked. |
| `stop <app> [<action>]` | Stop the active runs of an app or of one action, with their process trees. |
| `install-cli [<folder>]` | Create the terminal command `runbay` (below). |
| `--help`, `--version` | Usage and version. |

- The command connects to the running RunBay through the named pipe with the hello
  `{"type":"cli","protocol":1,"command":{…}}`, and starts RunBay first when none is
  running, as the bridge does (last mode and position, or the tray with *Start
  minimized*). RunBay executes the run, so the window shows it live like any other run:
  action button, output, and Action History, with source `cli`.
- Apps and actions are given by id or name, ignoring case. An ambiguous name is refused
  with the matching ids. The active profile is used.
- Command line requests are the user's own, like clicks. **MCP access** and its
  confirmations apply to agents only. The command line can use only saved actions; it
  cannot send scripts or change apps, actions, or settings.
- The `whenRunning` rule applies. `reject` always refuses. `ask`, and any rule while an
  agent's run is active, needs `--if-running`.
- Script stdout and stderr go to the same streams of the terminal; RunBay's own messages
  go to stderr. ANSI colors are kept in a terminal and removed from redirected output and
  with `NO_COLOR`. Lines that leave RunBay's memory before the terminal reads them are
  reported as skipped.
- Exit codes of `run`: 0 for success, the script's exit code when it fails, 1 for a
  stopped run or a failure without a code. For every command: 2 for a wrong command line,
  125 when RunBay refused or could not do it.
- Ctrl+C or closing the terminal ends only the command. The run continues in RunBay.
- `RunBay.exe` is a windowed program, so terminals do not wait for it. `install-cli`
  creates `runbay.cmd`, which waits and returns the exit code, by default in
  `%LOCALAPPDATA%\Microsoft\WindowsApps`, a folder that Windows has on the PATH. It never
  changes the PATH and never replaces a file of another program. Without it, a script can
  wait by piping the output, e.g. `& RunBay.exe run my-app build | Out-Host`.

## 16. Out of scope for the first version

- Windows toast notifications.
- Extracting icons from `.exe` files and built-in Material Symbols icons for apps.
- Syntax highlighting in the script editor.
- Interactive input to the stdin of a running process.
- Platforms other than Windows.
- Syncing or importing/exporting configuration between machines.
- MCP over HTTP; it could reuse the named pipe later.

## 17. Open questions

None blocking. Defaults not specified by the user (icon sizes in px, the
10,000-line limit, the Compact window size, memory targets) are proposals and can
be changed while reviewing this specification.
