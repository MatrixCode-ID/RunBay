# Plan: Pipelines (chained runs)

- **Date:** 2026-12-22
- **Status:** executed (2026-12-22)
- **Idea:** [pipelines](../../doc/ideas/pipelines.md)
- **Specification:** §3, §4, §4.1, §4.2, §4.3, §5.1, §5.2, §5.3, §6.1–6.3, §7,
  §8, §12, §15.3, §15.4, §16.

The decisions in §3 are final. Do not ask the user design or scope questions
during execution. Resolve implementation details consistently with this plan and
record them in the execution report (§8).

## 1. Goals

- An agent can run several steps as **one pipeline** in a single MCP call
  (`run_pipeline`), mixing saved actions with temporary inline scripts.
- A pipeline can also be **saved as an action** (kind `pipeline`) with a card
  button, edited in the GUI editor or through `set_action`, and run by the user
  or an agent.
- A pipeline has sequential stages and parallel groups, may target other apps,
  and is recorded as one combined run in its owner app.
- The output view of a pipeline run shows a **pipeline panel** with every step,
  its status, and the parallel groups.

Not in this plan: background steps (start and do not wait), nested pipelines,
and any change to Build + Run.

## 2. Execution rules (final)

| Topic | Decision |
| --- | --- |
| Order | Phase 1 (engine and ad-hoc MCP), then Phase 2 (saved pipeline action and editor), then Phase 3 (pipeline panel). Each phase leaves the application building and its tests passing. |
| Commits | One commit per phase on `work-bench`, after that phase's checks pass. Check the branch before each commit (CLAUDE.md). No push. |
| Stopping early | If execution stops inside a phase, leave the tree building, and report which steps are done and which are not. |
| Checks | Through the RunBay MCP server: find the app whose working directory is this repository; reuse its fmt, clippy, and test actions or add them with `set_action` (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`), with verbose output. Report run ids. If the server is unavailable, say so before falling back to the shell. |
| MCP validation | Every phase that touches MCP runs the complete `tests/mcp.rs` suite and, when Claude Code is installed, the isolated Claude MCP smoke from the README against the new executable. Report the results for Claude and Codex. The four guard tests named in CLAUDE.md stay untouched. |
| GUI checks | Offscreen only; never take desktop focus. Visual validation is left to the user with the checklist in §7. |
| Specification | Each phase updates `doc/specification.md` in its own commit. |
| Release note | Each phase adds its user-facing entries to `doc/ReleaseNote-Candidate/1.0.2.md` and keeps `## Summary` current. The candidate version is not changed by this plan. |
| Dependencies | No new dependency. |
| Icons | New Material Symbols Rounded SVGs: `account_tree` (pipeline) and `call_split` (parallel group), same source and format as the existing ones. |
| Artifacts | Build outputs, logs, and screenshots go to `../.artefacts/RunBay/`, never into the repository. |
| Idea note | Already `planned`. After execution, move this plan to `plan/executed/` and update the link in the idea note. |

## 3. Decisions (final)

### 3.1 Decided by the user (2026-12-22)

| Topic | Decision |
| --- | --- |
| Naming | **Pipeline**: action kind `pipeline`, MCP tool `run_pipeline`, UI label "Pipeline". |
| Record | One combined run with one log per pipeline run, not one run per step. |
| Apps | Steps may target other apps of the same profile. The pipeline has an owner app (`app_id`); the run and its log live in the owner's history. |
| Failure | The pipeline stops at the first failing step and skips the rest. Per step: `continue_on_error` (go on) and `always` (run even after an earlier failure). |
| Shape | Sequential stages plus parallel groups. |
| Parallel output | Live, in arrival order; every line carries its step label. |
| Parallel failure | Per group `fail_fast`, default `false` (the other steps of the group finish). |
| Saved pipelines | A pipeline can be saved as an action with a card button, run by users and agents. |
| Editor | Full editing in the GUI editor. |
| Step kinds | A reference to an action (Build, Run, Build + Run, Custom) or an inline script stored with the pipeline. No pipeline inside a pipeline. |
| `whenRunning` | Checked for all involved apps before the first step; `if_running` applies to all; nothing starts when one app refuses. |
| GUI | A pipeline panel next to the output of the pipeline run, also from Action History. |
| Step options | `continue_on_error`, `always`, `timeout_seconds`, `env` / `working_directory` override, shared pipeline folder, pipeline information variables. |
| Commits | One per phase on `work-bench`, no push. |

### 3.2 Derived by the agent, consistent with §3.1

| Topic | Decision |
| --- | --- |
| Structure | A pipeline is an ordered list of **stages**. A stage is one step or one parallel group of steps. Groups do not nest. Limits: 64 steps per pipeline, 16 steps per group; exceeding them is a validation error. |
| Step identity | Each step has an `id` unique in the pipeline (slug rules of action ids; generated from the name when omitted) and a `name` (defaults to the referenced action's name). |
| Ad-hoc pipeline | `run_pipeline` creates a hidden single-use action of kind `pipeline`, starts it, and removes it with its inline scripts when the run ends, exactly like `run_once`. Its run stays in the single-use history pool (§4.3) and its log is always written. |
| Saved pipeline | Uses its own `retention`; Action defaults gain a `pipeline` default retention with the Build + Run default value. It has name, description, icon (default `account_tree`), `whenRunning`, `visible`/`path`/`index`, and a pipeline-level `env` applied to every step. It has no script, working directory, `persistent`, or `childProcesses` of its own. |
| Inline scripts | Stored as `actions/<pipeline-id>.steps/<step-id>.ps1` in the owner app, written as UTF-8 with BOM. `app.json` holds the relative path. Removed with the step or the pipeline. |
| Step environment | A referenced step uses the target app's shell, working directory, and env merged with the target action's, then the pipeline `env`, then the step override. An inline step uses the owner app's values. Each step applies the child-process policy of its referenced action; inline steps use the policy of a new Custom action. |
| Variables | `RUNBAY_RUN_ID` is the pipeline run id in every step; `RUNBAY_APP_ID`, `RUNBAY_ACTION_ID`, and `RUNBAY_APP_DIR` are those of the step's target (owner app and pipeline action for inline steps). Added: `RUNBAY_PIPELINE_DIR`, `RUNBAY_STEP_ID`, `RUNBAY_STEP_INDEX` (1-based), `RUNBAY_STEP_COUNT`, `RUNBAY_PIPELINE_STATUS` (`success` or `failed` so far), `RUNBAY_PREVIOUS_STEP_STATUS`, and `RUNBAY_PREVIOUS_STEP_EXIT_CODE` (empty for the first step; for a step after a group, the group's result). |
| Pipeline folder | `data/apps/<owner>/pipeline-runs/<run-id>/`, created before the first step, deleted when the run ends and by startup cleanup. |
| Result | `success` when every step without `continue_on_error` succeeded; otherwise `failed` with the exit code of the first such failing step; `stopped` after Stop. Step statuses: `success`, `failed`, `stopped`, `skipped` (the reserved status of §4.3). |
| Timeout | A step past `timeout_seconds` has its process tree terminated, is marked `failed` without exit code, and writes a marker line. |
| Stop | Stop terminates every running step and skips the rest, including `always` steps. |
| `always` | Runs after an earlier failure or timeout, never after Stop. In a group, a failed pipeline runs only the group's `always` steps. |
| Step validation | Before start, every referenced app and action must exist, be runnable, not be single-use, not be a pipeline, and have its script. A violation fails the start and names the step. A saved pipeline with a broken reference stays in the editor with a warning and its button is disabled, like Build + Run with a missing dependency. |
| Removal | Deleting an action or app referenced by a saved pipeline is not blocked; the confirmation names the pipelines of the same app that use it. Actions used by an active pipeline must stop first (existing Build + Run rule). |
| `whenRunning` rule | The pipeline action's rule (Action default for ad-hoc) is applied to every involved app that has active runs; a referenced action whose own rule is `reject` still rejects. Start gates of the involved apps are taken in app-id order. |
| Active run scope | A pipeline run counts as an active run of the owner app and of every app it involves, for its whole duration. Stop on any of those cards stops the pipeline. |
| Other cards | While a step runs, the referenced action's button on its own card shows the running state (agent color when started by an agent) with a tooltip naming the pipeline and owner app. Last-run status and history of the referenced action do not change. |
| Log format | Sequential steps start with the existing section marker `── <name> ──`; a group starts with `── parallel: <names> ──`; lines of steps in a group are prefixed `[<name>] `. Skips and timeouts write a marker line. |
| Step index | Each output line records its step index in memory. A sidecar `<log base name>.steps.json` next to the log stores per step: id, name, group, target, status, exit code, start, end, and its line ranges. Retention deletes it with the log. The history line gains `"pipeline": true`. |
| Confirmation | In *Ask first*, one dialog covers a whole `run_pipeline` call and lists every stage with its target (`App › Action`) and every inline script. `set_action` on a pipeline is one confirmation showing the stages. |
| Build + Run | Unchanged. A step referencing it runs build then run as that step. |
| Narrow output | Below 560 px width the pipeline panel collapses into a step dropdown above the output. |

## 4. Phase 1 — Engine and ad-hoc MCP (baseline)

Result: `run_pipeline` works end to end; the GUI shows the run as a hidden
single-use run with merged output. No editor or panel yet.

1. **Model** (`src/data/model.rs`, `src/data/action_tree.rs`): `ActionKind::Pipeline`;
   `Stage` (step or parallel group with `fail_fast`), `Step` (id, name, action
   reference or script path, `continue_on_error`, `always`, `timeout_seconds`,
   `working_directory`, `env`); `stages` on `ActionDef`; `DefaultRetention.pipeline`.
   Validation: limits, unique ids, no nesting, no pipeline reference. Unit tests
   for serialization, defaults, and every validation rule.
2. **Store** (`src/data/store.rs`): read, write, and remove inline step scripts;
   `remove_single_use` also removes a pipeline's step folder; pipeline run folder
   creation and cleanup.
3. **History** (`src/data/history.rs`): `pipeline` flag on `RunRecord`; sidecar
   write, read, and deletion with retention. Unit tests.
4. **Runner** (`src/runner/manager.rs`, `src/runner/output.rs`): resolve stages
   into runnable steps across apps; start check and gates for all involved apps
   (§3.2); one job per running step with Stop terminating all; sequential and
   parallel execution with labeled lines; failure, `continue_on_error`, `always`,
   `fail_fast`, timeout, skip markers; step index on `OutputLine` without growing
   its size; step progress on `RunInfo` and a `StepChanged` event; pipeline
   variables and folder; `active_for_app` includes involved apps; startup cleanup
   of pipeline folders.
5. **Runner tests** (`tests/runner.rs`): sequence success; stop at failure with
   skipped steps; `continue_on_error`; `always`; parallel group with and without
   `fail_fast`; timeout; Stop; cross-app step with the target's working directory
   and env; step overrides; variables and shared folder; refused start when an
   involved app rejects; sidecar content.
6. **MCP** (`src/ipc/tools.rs`, `src/mcp/catalog.rs`, `src/mcp/help.rs`,
   `src/ipc/host.rs`): tool `run_pipeline` (`app_id`, `name`, `stages`, `env`,
   `wait`, `timeout_seconds`, `tail`, `if_running`); results of `run_pipeline`,
   `wait_run`, and `get_run` include `pipeline` and `steps`; `read_output`
   accepts `step`; confirmation text per §3.2; help topic `pipelines` with JSON
   examples; tool cache refreshed.
7. **MCP tests** (`tests/mcp.rs`): `run_pipeline` on both lifecycles, mixed saved
   and inline steps, a parallel group, a failing pipeline, `read_output` by step,
   and an inline-metadata regression case for the new tool; help coverage.
8. **GUI minimum** (`src/ui/convert.rs`, `src/ui/mod.rs`): the pipeline kind does
   not break cards, the hidden-run chip, the output tab, or history; a running
   pipeline shows the spinner.
9. **Specification**: §3, §4, §4.1 (model), §4.2, §4.3, §5.1, §5.2, §15.3.
10. **Release note**: New features: agents can run a pipeline of saved actions and
    temporary scripts in one call.
11. **Checks and commit**: `Add pipeline runs for agents`.

## 5. Phase 2 — Saved pipeline action and editor

Result: pipelines can be created, edited, and run from the GUI and through MCP.

1. **MCP** (`src/ipc/tools.rs`, `src/mcp/catalog.rs`, `src/mcp/help.rs`):
   `set_action` accepts `kind: "pipeline"` with `stages` and `env`, creating,
   replacing, and removing inline scripts; `get_app` and `list_apps` return
   stages (with inline script contents in `get_app`); `run_action` runs a saved
   pipeline; `delete_action` applies the removal rules; undo snapshots cover
   stages and step scripts. Tests on both lifecycles.
2. **Card** (`ui/components.slint`, `src/ui/convert.rs`, `src/ui/mod.rs`,
   `src/ui/modes.rs`): pipeline action button with its icon in Full, Compact, and
   Icon; disabled with a tooltip when a reference is broken; running tooltip
   shows the current step (`2/5: <name>`); running state on referenced actions of
   other cards.
3. **Editor** (`ui/pages.slint`, `src/ui/editor.rs`): Add action offers
   **Pipeline**; pipeline fields (name, description, icon, `whenRunning`,
   retention, env); stage list with add step (action reference with app and
   action dropdowns, or inline script with name and script field), add parallel
   group, drag reorder and move into or out of a group, delete, per-step options,
   group `fail_fast`, and broken-reference warnings. Removal confirmations name
   dependent pipelines.
4. **Settings** (`ui/pages.slint`, `src/ui/settings.rs`): default retention row
   for Pipeline.
5. **Tests**: model round trip of saved pipelines; offscreen tests for the card
   button, disabled state, and editor stage rows.
6. **Specification**: §4.1, §6.1–6.3, §7, §8, §12, §15.3, §15.4.
7. **Release note**: New features: pipelines can be saved as actions and edited
   in the app editor.
8. **Checks and commit**: `Add saved pipeline actions and editor`.

## 6. Phase 3 — Pipeline panel

Result: the output of a pipeline run shows its steps.

1. **Model for the panel** (`src/ui/output_model.rs`, `src/ui/convert.rs`,
   `ui/types.slint`): step rows (status, name, target, duration, group) from live
   `StepChanged` events or from the sidecar; output filtered by the selected step
   using the per-line step index, without extra redraws while idle.
2. **Panel** (`ui/components.slint`, `ui/full.slint`, `ui/compact.slint`): list
   left of the output with an **All steps** row, status icons, parallel groups
   under a `call_split` header, splitter shared with existing splitters, keyboard
   navigation; dropdown form below 560 px.
3. **History** (`src/ui/history.rs`): pipeline mark and step summary on entries;
   opening an entry shows the panel from the sidecar.
4. **Tests**: offscreen tests for rows, group rendering, step filter, narrow
   layout, and a finished run opened from history.
5. **Specification**: §5.3, §6.1–6.3, §12, §15.4; remove pipelines from §16 if
   listed.
6. **Release note**: New features: pipeline panel.
7. **Checks and commit**: `Add pipeline panel to the output view`.

## 7. Checklist for the user (visual validation)

- An agent's `run_pipeline` shows one confirmation with all stages and scripts.
- The pipeline button runs, shows the current step, and can be stopped.
- A step in another app marks that app's action as running.
- The panel shows statuses, groups, and filters output per step.
- A finished pipeline opened from Action History shows the same panel.
- The editor adds, reorders, groups, and removes steps.

## 8. Execution report

### Implementation decisions

Phase 1:

- The specification describes pipelines in a new §5.5, so §5.2 to §5.4 keep their
  numbers and the references to them stay valid.
- MCP stages use snake_case fields (`action_id`, `app_id`, `continue_on_error`, ...) as
  the other tools do; `app.json` uses camelCase. Unknown fields are refused, so a
  misspelled option never changes the behavior silently.
- `run_pipeline` refuses a `working_directory`; it belongs to a step.
- An empty pipeline is a valid definition, so the editor can save one, but it does not
  start. An empty parallel group is invalid.
- Every step has its own control and Job Object; `fail_fast` and Stop cancel through them.
  A stop that arrives after the last step ended does not change the result.
- `RUNBAY_PIPELINE_DIR` has no `\\?\` prefix, because PowerShell treats its `?` as a
  wildcard. `RUNBAY_APP_DIR` is unchanged.
- The result of a group for the next stage is its first failure without
  `continue_on_error`, or `success` with exit code 0.
- `RUNBAY_PREVIOUS_STEP_*` hold the real result of a tolerated failure, while
  `RUNBAY_PIPELINE_STATUS` stays `success`.
- `<run-id>.steps.json` is written when the run ends. After a crash the run is `stopped`
  without steps.
- `read_output` with `step` returns only lines still in memory while the run is active;
  after the run it reads older lines from the log.
- A pipeline of another app appears on an involved app's card as a hidden run named
  `<owner app> · <pipeline>`.
- Copying a profile without scripts drops inline steps, because they cannot run.
- The message about active runs names the app of each run.

Phase 1 also changed the runner so `last_for_app` returns only runs the app owns.

Phase 2:

- `stages` in `set_action` replaces the whole list, and every inline step carries its
  script. `get_app` returns the same form, so an agent can read, change, and send it back.
- A running pipeline can be changed, but its inline scripts cannot be removed, because a
  later step still reads them.
- Removal confirmations name a pipeline that uses the removed action, or a Build + Run
  that depends on it. Deleting an app names none: its own pipelines go with it, and
  pipelines of other apps are outside the rule of §3.2.
- The step kind (action or script) is chosen when the step is added. A new parallel group
  starts with one step, and a group without steps disappears.
- The editor gives new steps their id from the final name when the app is saved; ids of
  saved steps never change.
- Alt+Up and Alt+Down reorder with the keyboard, in addition to dragging.
- With several running steps the tooltip lists them all: `2/5: Lint, Test`.
- A step warning is shown as an icon with a tooltip, and as text for the selected step.

Phase 3:

- The output view keeps only the lines of the selected step and reads them again when the
  selection changes. Lines of a group keep their `[<name>] ` prefix, as in the log.
- *Copy all* copies the selected step; the log file always holds the whole run.
- Every opened run starts with *All steps*, also when Compact hands it to Full. The Full
  panel and the popup have separate selections.
- The list and dropdown are one component, so a wide Compact popup also shows the list.
  The dropdown marks the selected step with its status icon and lists no group headers.
- The width of the list belongs to the session, like the other splitters.
- Steps of finished runs are read once per run from the file next to the log.
- After a run ends, the early lines of a long step come from the log, without the stderr
  color, as for any run opened from history.
- *Not started* and *Skipped* are drawn as circles, so no icon was added.

### Checks

| Phase | Check | Run | Result |
| --- | --- | --- | --- |
| Baseline | fmt, clippy, all tests before any change | `20261222-081728-pipelines-baseline-check-e6b4` | Passed |
| 1 | fmt, clippy, all tests (24 in `tests/mcp.rs`, 33 in `tests/runner.rs`) | `20261222-085956-pipelines-phase-1-check-9a68` | Passed |
| 1 | Claude MCP smoke | `20261222-090508-claude-mcp-check-7c47` | Not verified, see below |
| 2 | fmt, clippy, all tests (107 unit, 26 in `tests/mcp.rs`) | `20261222-092709-pipelines-phase-2-check-a0db` | Passed |
| 2 | Claude MCP smoke | `20261222-093001-claude-mcp-check-phase-2-32b9` | Not verified, same reason |
| 3 | fmt, clippy, all tests (109 unit, 26 in `tests/mcp.rs`, 33 in `tests/runner.rs`) | `20261222-094332-pipelines-phase-3-check-938b` | Passed |
| 3 | Claude MCP smoke | `20261222-094920-claude-mcp-check-phase-3-8ffa` | Not verified, same reason |
| 3 | Claude MCP smoke after its fix, same executable | `20261222-100454-claude-mcp-check-2-466b` | Passed |

The first three smoke runs stopped before Claude Code contacted RunBay: Claude Code
2.1.353 reported `Not checked (folder not trusted; run claude here)` for the new project
folder the smoke creates. With the user's approval the smoke now trusts that empty folder,
only in its own isolated Claude configuration. Claude Code then connected to the Phase 3
executable. The lifecycles of Claude Code (no `initialize`) and Codex are also covered by
`tests/mcp.rs`, which passed; the Codex application itself was not started.

The GUI was checked offscreen only; the pictures are in
`../.artefacts/RunBay/gui/pipelines/`. The checklist in §7 is open for the user.
