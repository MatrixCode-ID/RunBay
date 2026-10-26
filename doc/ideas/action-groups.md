# Action groups, separators, and hidden actions for apps with many actions

- **Date:** 2026-10-25
- **Status:** planned
- **Plan:** [action-groups-single-use-and-agent-connection](../../plan/unexecuted/action-groups-single-use-and-agent-connection.md)

## Context

An app's actions are a flat list (§4.1). Every configured action is shown as an
icon button on the app card, with a three-dot More menu only for the actions that
do not fit the available width (§6.1). The editor lists all actions in one flat list
and only offers Add action (§7).

This works for a handful of actions but not for apps with dozens or even 100
actions. A typical case: an app has a test harness with many branches (one action
per test project, fixture, or filter), so most actions are variants of one task.
Many of these actions are created and run by AI agents through MCP (§15) rather
than clicked by the user, and they do not need a button on the card.

## Proposal (from the user, 2026-10-25)

1. **Hidden actions**: an action can be kept off the card's direct icon bar. It is
   still listed in the editor, in the action tree/menu, and through MCP, and an agent
   can still run it. Agent-created actions are a likely use (e.g. a test variant an
   agent made for itself).
2. **Group folders**: besides Add action, the editor offers **Add group folder**. A
   folder holds actions (and possibly other folders), e.g. a "Harness tests" folder
   with one action per test branch.
3. **Tree dropdown**: the app's actions are presented as a dropdown tree (expandable
   folders with their actions), so a large set stays navigable.
4. **Separators**: **Add separator** inserts a divider line between actions or
   folders, shown in the action tree/menu (and possibly on the card's icon bar).
5. **Visibility (eye) toggle**: an eye icon on a group folder (and possibly on an
   action). When off, the folder and its contents are hidden from the card UI.
6. **Drag to reorder and change level**: actions, folders, and separators can be
   dragged to change their order and to move into or out of a group folder.
7. **Agent run warning**: when an agent is running a script in the background (e.g.
   a test) and the user starts an action of the same app, the UI warns that an agent
   is currently running a script and offers to stop it ("An agent is running a
   script. Stop it?"). The card should also show that agent runs are active.

## Notes on the current behavior

- §15.4 already marks agent runs (tertiary color, `smart_toy` marker, "by <agent>"
  chip). A hidden action has no button to carry that marker, so the card needs
  another place to show it (e.g. on the folder's tree row, the More button, or the
  Stop control).
- §5.2 `whenRunning: ask` already shows *Stop and run* / *Run in parallel* /
  *Cancel* when the app has an active run. Item 7 could extend that dialog to say
  which active runs were started by an agent, instead of adding a second dialog.
  For `restart`, `parallel`, and `reject` the question is whether agent runs are
  treated differently.
- The drag implementation for app cards (see [drag-reorder](drag-reorder.md)) has an
  insertion marker and edge auto-scroll that could be reused; moving into a folder
  needs a "drop onto" target in addition to "drop between".
- The `buildRun` dependency on `build` and `run` (§4.1) must keep working when those
  actions are moved into folders or hidden.

## Decisions so far

- 2026-10-25: recorded as an idea from the user.
- 2026-10-25: the action tree follows the layout of the Windows 11 File Explorer
  navigation tree, rendered in the Material 3 Expressive design language (§12).
  Layout taken from Explorer: one row per node, a leading chevron that expands
  (pointing right) or collapses (pointing down) a folder, a fixed indent per level,
  a folder icon for group folders and the action's own icon for actions, and the
  name after the icon. Styling from M3: Material Symbols Rounded (`chevron_right`,
  `expand_more`, `folder`, `folder_open`), M3 typography and color roles, rounded
  row shapes with state layers for hover, pressed, and selected, and the same menu
  surface styling as the existing dropdowns. Reason: Explorer's tree is familiar to
  Windows users for deep hierarchies, while M3 keeps it consistent with the rest of
  RunBay.
- 2026-10-25: `app.json` keeps the flat `actions` list; each action only gets a
  `path` field naming its group folder, e.g. `"path": "/"` (top level) or
  `"path": "/Harness Test"`. There is no separate folder tree in `app.json`;
  folders are derived from the actions' paths. Reason: action ids, script files, and
  history paths stay unchanged, and moving an action between folders is a single
  field change. Missing `path` means `"/"`, so existing `app.json` files need no
  migration.
- 2026-10-25: paths may be nested (e.g. `"/Harness Test/Integration"`), with no
  fixed depth limit.
- 2026-10-25: folder name rules (proposed by the agent at the user's request; the
  user decided that invalid names must be impossible to enter):
  - A path starts with `/`; segments are separated by a single `/`; `"/"` alone is
    the top level. No trailing `/` and no empty segments.
  - A segment is 1–64 characters of any Unicode letters, digits, spaces, and
    punctuation, except `/`, `\`, and control characters (U+0000–U+001F, U+007F).
  - A segment cannot start or end with a space and cannot be `.` or `..`.
  - The editor's folder input never accepts these characters: typed `/`, `\`, and
    control characters are ignored, pasted text is stripped of them, leading spaces
    are not accepted, trailing spaces are trimmed on commit, and the length stops
    at 64. Nesting is built by picking or creating a folder inside another, not by
    typing `/`.
  - MCP `set_action` rejects an invalid `path` with an error that names the rule.
    A hand-edited invalid `path` in `app.json` is loaded as `"/"` and the app shows
    a warning, so the action stays usable.
  Reason: names stay readable and close to Explorer folder names, while `/` stays
  unambiguous as the only separator.
- 2026-10-25: folder matching is case-sensitive: `/Test` and `/test` are two
  different folders. Reason: RunBay's users are developers, for whom names that
  differ only in case are meaningful (as in code identifiers and most tooling).
- 2026-10-25: order follows the `actions` list. Within a folder, actions appear in
  list order. A folder appears among its sibling actions (and sibling folders) at
  the position of its first action in the list, including actions in its
  subfolders; folders are not sorted first as in Explorer. Dragging a folder moves
  all of its actions as one block to the new position in the list, so it can be
  placed freely between actions. Reason: the user keeps full control of the order,
  and it matches free drag reordering.
- 2026-10-25: empty folders are allowed. A folder created with Add group folder
  stays, even with no actions, until the user deletes it; moving or deleting the
  last action of a folder does not remove the folder.
- 2026-10-25: the eye toggle sits in a fixed column at the right edge of the tree
  row, so every eye lines up regardless of the folder's depth, and the left side
  keeps the Explorer layout (indent, chevron, icon, name). Hidden folders always
  show `visibility_off` and are drawn dimmed; visible folders show `visibility`
  only on hover or keyboard focus. Reason: a leading eye would move with the indent
  or push every row right; trailing toggles follow M3 lists; showing only the off
  state keeps the tree calm while hidden folders stay obvious.
- 2026-10-25: folders and separators are entries in the same `actions` list as
  actions, distinguished by a new `type` field: `"action"` (default when missing,
  so existing files need no migration), `"folder"`, or `"separator"`. The existing
  `kind` (`build`, `run`, `buildRun`, `custom`) stays for actions only.
  - A folder entry's `path` is the folder's own full path, and its name is the last
    segment, e.g. `{ "type": "folder", "path": "/Harness Test", "visible": false }`.
    `visible` defaults to `true`. An action belongs to a folder when its `path`
    equals the folder's path. Folders that only appear in actions' paths (e.g. a
    hand-edited file) are treated as visible folders placed at their first action.
  - A separator entry has only `type` and `path` (the folder it is drawn in).
  - This replaces the separate `folders` map that was considered. An empty folder
    is simply a folder entry with no actions.
  - It refines the order decision above: a folder appears at the position of its
    own entry in the list (not its first action's), which also places empty
    folders. Contents are still shown in list order, and dragging a folder still
    moves its entry together with all of its descendants as one block.
  Reason: one list holds every tree node and its order, with the same editing,
  reordering, and MCP handling, and no second structure to keep in sync.
- 2026-10-25: every entry (action, folder, separator) has an `order` field, which
  orders it among the entries with the same `path` (for a folder entry: among the
  entries of its parent folder). This replaces ordering by list position in the
  two decisions above; the position of an entry in the file no longer matters.
  - Folder contents follow their own `order` values, so dragging a folder only
    changes the folder entry's `order` (and `path` when it moves to another
    parent); its descendants follow through their paths.
  - RunBay checks that `order` values are unique within a folder. The editor and
    drag never create duplicates: they assign values themselves, in steps of 10.
    MCP `set_action` rejects an `order` that is already used in the target folder,
    with an error that names the conflicting entry. Duplicates in a hand-edited
    `app.json` are loaded with a warning, shown in file position for the tie, and
    renumbered on the next save.
  - Missing `order` (existing files) is treated as the file position, so no
    migration is needed.
  Reason: consistent with the app `order` field (§4.1); a move between folders is
  a change to two fields of one entry; MCP can reorder actions, which it cannot
  today; hand edits do not depend on entry positions.
- 2026-10-25: the field from the previous decision is named `index`, not `order`;
  all rules there apply to `index` unchanged (unique within a folder, steps of 10,
  missing = file position). Reason: avoids confusing the position of an entry
  inside its folder with the app-level `order` field (§4.1), which sorts apps
  within a group; the "consistent with the app `order` field" reason above no
  longer applies, the other reasons still do.
- 2026-10-25: deleting a folder that still contains entries deletes the folder
  and everything in it (actions, subfolders, separators) after a confirmation that
  names how many actions are affected. The existing rule still applies: active
  actions, and dependencies of an active Build + Run, must be stopped first.
- 2026-10-25: visibility (`visible`, the eye) is a flag on both actions and
  folders. Turning a folder's eye on turns on every entry inside it, recursively.
  Turning off any entry inside a folder turns the eye of that folder (and its
  ancestor folders) off. Hidden folders and hidden actions are not shown anywhere
  on the card, including the More menu; they stay in the editor and in MCP, and
  can still be run by agents. (See the open question on mixed folders below.)
- 2026-10-25: card presentation. Top-level visible actions keep the direct icon
  bar (§6.1). When an app has visible folders, they are always reached through the
  More button, nested by level, so deep hierarchies stay easy to browse; More is
  shown even when every top-level action fits.
- 2026-10-25: actions created through MCP get no special default. An agent sets
  `visible` (and `path`) as it chooses, normally following the user's instruction
  to that agent. Agents can create folders and separators and change visibility.
- 2026-10-25: a folder is only a grouping. It cannot be run as a whole and never
  starts its actions automatically.
- 2026-10-25: on tree rows of visible actions, the running/agent markers (§15.4)
  and a Run button are always shown, not only on hover. Hidden actions need
  another place for their running marker (see open questions).
- 2026-10-25: the tree is edited in the existing app editor, directly in its
  action panel (Explorer-style tree with drag, eye, Add action, Add group folder,
  Add separator). A splitter between the action tree and the selected entry's
  fields lets the user enlarge the tree.

- 2026-10-25: MCP shape, split by purpose (option 3 below, proposed by the agent
  and chosen by the user). `list_apps`, used to pick something to run, returns only
  actions, each with `path` and `visible`. `get_app`, used before editing, mirrors
  `app.json` with the full typed list (actions, folders, separators). `set_action`
  creates or updates all three types (`type` defaults to `action`); folders are
  addressed by `path`, separators by `path` + `index`. `delete_action` takes an
  action `id`, a folder `path`, or a separator `path` + `index`. `run_action` on a
  folder or separator is rejected with a clear error. Reason: run-oriented callers
  never see folders or separators, editing callers see exactly what is stored, and
  the tool count stays the same; agents read tool schemas fresh each session and
  RunBay is in alpha, so changing `get_app` is cheap now.

- 2026-10-25: agent run warning. Whenever the user starts any action of an app
  while at least one agent-started run of that app is active, RunBay first warns
  that an agent is running a script in that app. Its Stop choice stops every
  active run of that app (agent and user runs), then starts the user's action.
- 2026-10-25: the expanded/collapsed state of folders is remembered per app.
- 2026-10-25: the tree has no connector lines, like Explorer; depth is shown only
  by indentation. Reason: the user prefers the Explorer look, and Material 3
  (including M3 Expressive) defines no tree component or connector-line style;
  M3 lists express hierarchy through indentation, spacing, and state layers.

- 2026-10-25: mixed folders (proposed by the agent, accepted by the user):
  read literally, turning off one entry turns off its folder's eye, which would
  hide the folder on the card together with entries that are still on. Instead,
  the folder eye is a summary of its contents, like a tree checkbox. All on = `visibility`; all off =
  `visibility_off`; mixed = a third, indeterminate look (e.g. `visibility` drawn
  dimmed with a dot). The card shows a folder when at least one entry inside it is
  visible, and shows only its visible entries. Clicking a folder eye that is all on
  hides everything inside; clicking it when off or mixed shows everything. The
  folder's own `visible` field then only matters for an empty folder.
- 2026-10-25: tree row size (proposed by the agent, accepted by the user):
  36 px rows, so a 32 px Run button fits with the
  M3 state layer; 20 px indent per level; a 20 px chevron slot and a 20 px icon
  with 8 px gaps, so a child's chevron sits under its parent's icon as in
  Explorer. Rows use the M3 menu item shape and color roles (§12).
- 2026-10-25: running marker for hidden actions (proposed by the agent, accepted by the user):
  in Full, Compact, and Icon,
  the card shows a small chip next to its Stop icon while hidden actions run:
  `visibility_off` plus the count, in the tertiary color when any of them was
  started by an agent (primary otherwise). Its tooltip lists the running hidden
  actions with their agent names; clicking it opens that run's output (in
  Compact, the app's output popup). The same chip also covers visible actions
  inside folders, so a run inside a closed More menu is not missed.
- 2026-10-25: agent run warning choices (proposed by the agent, accepted by the user):
  *Stop and run* (stops all of the app's runs, then starts),
  *Run in parallel*, and *Cancel*, shown regardless of the action's `whenRunning`
  rule; when no agent run is active, `whenRunning` applies as today (§5.2).
- 2026-10-25: the More popup shows the Explorer-style tree (expand in place, the
  same rows as the editor tree), not cascading submenus. The user asked whether a
  tree gets crowded with many items; the agent compared it with cascading submenus
  and a drill-down menu (one level at a time with a Back row) and kept the tree,
  with these rules against crowding (accepted by the user's delegation):
  - Folders start collapsed, so a new popup only shows the top level, as compact
    as a drill-down menu; the remembered expanded state is the user's choice.
  - A folder row shows the number of visible actions inside it and the running
    marker when any action inside it runs, so collapsed folders still signal
    activity.
  - The popup has a maximum height (the window's available height) and scrolls
    inside; the expanded folder's rows are scrolled into view.
  - When the app has more than 15 visible entries, a filter field at the top
    narrows the tree to matching actions and their folders.
  Reason: cascading submenus need precise hovering through every level and run
  out of width in the 360 px Compact window; a drill-down menu hides activity in
  other folders and loses the overview. With collapsed folders, counts, and the
  filter, the tree is as calm as either while keeping one consistent model with
  the editor.
- 2026-10-25: top-level separators appear on the card's icon bar as a thin
  vertical line in an 8 px slot; in trees and More they are horizontal lines.
- 2026-10-25: promoted to a plan together with the other two ideas, at the
  user's request (one plan for all three).

## Open questions

- None at the moment; the idea is ready for a plan once the user asks for one.

## MCP options considered (decided 2026-10-25: option 3)

Every entry can already be identified: actions by `id`, folders by `path`, and
separators by `path` + `index` (indexes are unique within a folder).

1. **Mirror `app.json`**: `get_app` and `list_apps` return one `actions` list
   with `type`, exactly as stored. One shape for reading and writing; `set_action`
   gains `type`, `path`, `index`, and `visible`. Agents that only want something to
   run must skip non-action entries, and an agent may try `run_action` on a folder
   (rejected with a clear error).
2. **Separate fields**: `actions` keeps only actions (now with `path`, `index`,
   `visible`), plus `folders` and `separators` arrays. Existing agent prompts and
   scripts that read `actions` keep working; new tools `set_folder` /
   `delete_folder` and `set_separator` / `delete_separator`. More tools, and the
   result no longer looks like the file.
3. **Split by purpose** (chosen): `list_apps`, used to pick something to
   run, returns only actions with `path` and `visible`; `get_app`, used before
   editing, mirrors `app.json` with the full typed list. `set_action` handles all
   three types (`type` defaults to `action`), and `delete_action` takes an `id`
   or a folder `path` or a separator `path` + `index`. Reason: run-oriented callers
   see no folders or separators, editing callers see exactly what is stored, and
   the tool count stays the same. Tool schemas are read fresh by agents each
   session, and RunBay is still in alpha, so the change in `get_app` is cheap now.
