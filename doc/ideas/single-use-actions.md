# Single-use actions

- **Date:** 2026-10-25
- **Status:** planned
- **Plan:** [action-groups-single-use-and-agent-connection](../../plan/unexecuted/action-groups-single-use-and-agent-connection.md)

## Context

Every action is permanent until someone removes it (§4.1, §7). Some actions are
only needed once: a one-off command, a migration, or a check an agent wants to run
a single time. Today such an action has to be created, run, and then deleted by
hand (or with `delete_action`), and leftovers pile up in the card and editor,
which also feeds the "many actions" problem of [action-groups](action-groups.md).

## Proposal (from the user, 2026-10-25)

An action can be marked **single use**. It is deleted automatically after it has
run, but its run stays in Action History.

## Notes on the current behavior

- History lives per app in `history/index.jsonl` plus log files (§4.2), not per
  action, so deleting an action does not have to delete its runs. Today nothing
  defines what happens to the history of a deleted action.
- Retention is configured per action (§4.3) and applied after each run and on
  startup. Once the action is gone, its runs have no retention rule.
- History entries store only `actionId`; Action History shows the action's name
  from `app.json`. After deletion the name is no longer available.
- `run-id` contains the action id. If a new action later reuses the id, its runs
  would mix with the deleted action's runs in history filters.
- The script file `actions/<action-id>.ps1` is deleted with the action, so the
  history would no longer show what was run.
- `buildRun` depends on `build` and `run`; standard roles probably should not be
  single use.

## Decisions so far

- 2026-10-25: recorded as an idea from the user.
- 2026-10-25: only **custom actions created through MCP** can be single use. The
  flag is `"singleUse": true` on the action (default `false`). It is available in
  both places: MCP sets it when creating the action (through `run_once`), and the app editor shows it
  on such actions (and can turn it off to keep the action). The editor cannot make
  other actions single use.
- 2026-10-25: the action is deleted as soon as its run ends, whatever the status
  (success, failed, stopped). A failed run is investigated through its output in
  Action History, not by rerunning. If RunBay closes during the run, the startup
  cleanup that marks the run `stopped` (§4.2) also deletes the action.
- 2026-10-25: no copy of the script is kept; history keeps only the run's output
  (log) and its summary line. Single-use actions cannot have a custom image icon
  (`iconFile`): `set_action_icon` rejects them, matching that they come from MCP.
- 2026-10-25: single-use actions created by an agent are always hidden
  (`visible: false`, see [action-groups](action-groups.md)), so they never appear
  on the card.
- 2026-10-25: their running state is shown exactly like a hidden action's run
  (the hidden-run chip next to Stop), plus a new mark for single use (see the
  proposal below).
- 2026-10-25: a single-use action exists only for one immediate run: an agent uses
  it when it needs to run something once. It is created and started in the same
  MCP call and is never stored to be run later. `set_action` does not accept
  `singleUse`; the only way to create one is the `run_once` tool (proposal
  below). Because creation and run are one step, a never-run single-use action
  cannot exist, and no expiry is needed.
- 2026-10-25: retention (proposed by the agent, accepted by the user): when a single-use action is
  deleted, its history lines get `"singleUse": true` and the action's name
  (`"actionName"`), so Action History can still label them. Their logs are always
  written to disk, even if the action asked for retention `off`, because keeping
  the history is the point of the feature. Retention for these runs is one pool
  per app: keep the last 50 single-use runs of that app (a Settings value,
  default 50), applied after each run and on startup like §4.3.
- 2026-10-25: id reuse (proposed by the agent, accepted by the user): ids of deleted single-use actions may be reused.
  Because their history lines carry `singleUse` and `actionName`, Action History
  shows them under the stored name with the single-use mark, separate from a newer
  permanent action with the same id; the action filter lists them under that name.
- 2026-10-25: single-use mark (proposed by the agent, accepted by the user): the Material Symbol `auto_delete` marks
  single use: on the hidden-run chip's tooltip rows, the output tab, the editor
  tree row, and Action History entries. The chip counts single-use runs with the
  other hidden runs.
- 2026-10-25: agents (proposed by the agent, accepted by the user): a new MCP tool **`run_once`** creates a hidden
  single-use custom action from `name`, `script`, and optional working directory
  and env, runs it, and returns like `run_action` (`wait`, `timeout_seconds`,
  `tail`, `if_running`); the action is deleted when the run ends. In *Ask first*
  it needs one confirmation that shows the script.
- 2026-10-25: promoted to a plan together with the other two ideas, at the
  user's request (one plan for all three).

## Open questions

- None.
