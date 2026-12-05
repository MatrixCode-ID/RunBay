# Add profiles with independent data folders and local registration

- **Date:** 2026-12-04
- **Status:** Executed and verified on `work-bench` on 2026-12-04.
- **Idea and interview:** [Profiles](../../doc/ideas/profiles.md)

## Outcome

Let users keep different entities' RunBay data in independent folders, including
folders in different Git repositories. Register the profiles used on this PC in
the current user's Windows Registry. Provide direct profile selection in Full,
Compact, and Icon modes, management in Settings, and equivalent MCP operations.
Reload a profile explicitly after external changes such as `git pull`.

## Approved decisions

The user resolved the interview on 2026-12-04. Later answers supersede earlier
startup proposals. The implementation details below make these decisions concrete.

| Area | Approved behavior |
| --- | --- |
| Locations | Each profile has its own data folder. Paths may be unrelated and belong to different repositories; a common parent is not required. |
| Initial profile | Register the current configuration as **Default**, preserving its folder and contents. Its name can be edited. |
| Add | Add a new folder, register an existing folder, or copy from another profile. When copying, the user chooses which parts to include, including optional history. |
| Profile data | Apps, actions, scripts, icons, groups, history, and action defaults belong to the profile. |
| Global settings | Application/console themes, window behavior and geometry, output line limit, Windows startup, updates, and MCP access are global. |
| Switch | Switch without restarting. With active actions, offer **Stop all and switch** or Cancel; switch after stopping succeeds. |
| Reload | Provide **Reload profile** for external/Git updates. With active actions, offer **Stop all and reload** or Cancel. |
| MCP | Global access policy. Read and manage profiles. Profile-scoped calls accept optional `profile_id`, defaulting to the active profile. Read/edit inactive profiles; run actions only on the active profile. Activation is explicit. |
| Startup | Offer **Load last profile** and **Set default profile**, with a profile selector for the latter. Initially use Load last. The name Default and the designated startup default are separate concepts. |
| Remove | Offer unregister-only or optional deletion of the entire profile folder, including `.git` and every other file. Leave the parent intact. Switch away before removal of the active profile; keep at least one profile. Replace a designated startup default or choose Load last before removing it. |
| Edit | Edit name, description, and associated folder. Repointing uses destination contents and leaves former data in place. |
| Recovery | For missing/inaccessible folders, show an error and let the user locate the folder or choose another profile. Retain the registration; do not silently switch or recreate missing data. |
| Data UI | Show **Data folder**, path, and **Choose folder** in profile management. Replace the old global Use another data folder checkbox. |
| Metadata | Local Registry holds profile IDs, names, descriptions, paths, last-active selection, and startup configuration. Do not add a portable identity manifest to profile folders. |
| Mode access | Full dropdown sits below the RunBay logo/header. Compact and Icon also have direct profile selection. |

## Persistence and migration

### Local configuration

1. Add a platform Registry adapter, using the existing `windows` dependency and
   `Win32_System_Registry` support. Use `HKCU\Software\RunBay`; no elevation is
   required. Keep the OS access behind an injectable persistence interface for
   tests. Profile registration IDs are stable machine-local slugs, independent
   of display names, paths, and app IDs.
2. Store a versioned JSON configuration in a Registry string value named
   `Configuration`. Include `schemaVersion`, `revision`, `profiles` (ID, name,
   optional description, absolute data-folder path), `lastActiveProfileId`,
   `startupMode` (`last` or `default`), `defaultProfileId`, global settings, and
   global window state. Validate the entire snapshot before publishing it.
   Serialize mutations centrally; preserve a previous valid snapshot before
   replacement and surface write errors. Do not report a successful edit or
   activation until the necessary persistence succeeds.
3. Use `%LOCALAPPDATA%\RunBay\` for process-owned diagnostic logs, discovery
   cache, update metadata/downloads, and other runtime files. These files must
   remain stable when profiles switch and must not depend on a removable profile
   folder. Keep application update state out of profile copies.
4. Corrupt/unsupported Registry configuration is a recoverable configuration
   error, not permission to replace the inventory with an empty/default one.
   Validate a backup before offering recovery. Distinguish first-run absence
   from a damaged or inaccessible existing configuration.

### Profile contents and effective settings

1. Keep the existing `apps/`, scripts/icons/history, `meta/groups.json`, and app
   definition layouts. Do not relocate source repositories or rewrite saved
   app/action working directories or environment variables.
2. Split persisted settings into `GlobalSettings` and `ProfileSettings`, while
   retaining an effective-settings facade where existing UI/runner/tool code
   needs one combined view. Profile settings comprise default when-running,
   per-kind retention, and the single-use history limit. Global settings include
   the approved appearance/window/output/startup/update fields and MCP access.
3. Keep profile settings in the profile's `meta/settings.json`. Read old combined
   settings without requiring a destructive rewrite. After the one-time import
   of global settings, obsolete global fields in other profile folders do not
   override this PC's global settings. Profile writes persist the profile fields.
4. Split global window mode/rectangles/maximized state from profile view state.
   Home group selection, collapsed groups, and action-folder expansion remain
   profile-specific in `meta/window-state.json`; preserve the visible window's
   position, size, and mode on switch. Search text, selected output, and editor
   drafts are session state and must not leak between profiles.

### First launch after upgrade

1. When no normal configuration exists, resolve the legacy saved data location
   with the existing default/custom precedence. Register that actual folder as
   the initial Default profile without moving or copying data. Import its global
   settings and window geometry once. Set last-active to its ID and startup mode
   to last. Use a versioned/idempotent migration so restarting cannot duplicate it.
2. Validate that the existing folder can be opened before completing migration.
   An unavailable legacy custom folder enters recovery rather than silently
   creating a replacement. A genuinely fresh installation may initialize the
   existing default `data/` location as before.
3. The new Registry configuration becomes authoritative after successful import.
   Retain the old data-location pointer as legacy input; do not use it to select
   profiles after migration. Update all new GUI/bridge startup resolution paths
   together. A failed import leaves the old files usable for retry.
4. Preserve `--data-dir` isolation. It continues to select its separate pipe and
   explicitly selected folder, bypasses normal Registry migration/writes, and
   has a single fixed profile with inventory/startup/repoint/remove controls
   locked. Store its settings/runtime state within the isolated test context.
   Reload remains available. Tests must never touch the production profile key.

## Profile operations

### Add, register, and copy

1. Use one Add profile form with **New folder**, **Existing folder**, and
   **Copy from profile** flows. Collect a nonblank name, optional description,
   and explicit folder. Adding does not activate the profile implicitly; provide
   an explicit Set as active action using the shared transition flow.
2. New initializes an empty data structure with default profile settings. Allow
   creation of a missing selected directory explicitly through this flow.
   Existing validates and uses its RunBay contents without merging/copying data.
   A nonempty unrelated folder with no recognizable RunBay data must use the
   explicit New flow to initialize; do not silently interpret it as an existing
   profile. Keep invalid individual app definitions visible as existing error
   cards instead of discarding the entire usable profile.
3. Normalize and validate absolute paths using Windows identity rules, including
   case-insensitive aliases and junction/symlink resolution where possible.
   Reject duplicate registrations of the same directory and overlapping profile
   roots. Recheck after directory creation. Reject drive/share roots and paths
   containing the executable or process-owned runtime directory as destructive
   operation targets. Profile names are unique case-insensitively on this PC.
4. Copy offers category checkboxes for profile settings, app definitions, action
   definitions, scripts, groups, icons, and history. Explain and enforce required
   dependencies: actions require apps; scripts require their action definitions;
   action icons require the corresponding definitions; history requires apps.
   App definitions without selected actions are valid apps with no actions.
   Omitted groups clear copied group references. An unselected icon/script
   removes the corresponding copied file reference. History preserves snapshots
   for deleted/single-use actions using the existing history semantics.
5. Start the copy with settings/apps/actions/scripts/groups/icons selected and
   history unselected; the user can change these choices before confirming.
   Copy only RunBay-owned selected data, never `.git`, source repositories,
   diagnostic logs, trash, update files, caches, Registry metadata, global
   settings, live handles, or session grants. Preserve literal working-directory
   and environment values, and show the source/destination in the form.
6. Copy into a destination with no existing RunBay data; preserve unrelated
   contents such as a freshly initialized Git checkout. Do not merge or overwrite
   an existing profile. Require the source to have no active runs during the
   snapshot, and serialize source mutations. Snapshot selected files, validate
   the result, stage destination writes, then register only after publication
   succeeds. On failure, remove only files created by this attempt; leave source,
   unrelated destination files, and previous Registry configuration intact.

### Edit and remove

1. Name/description updates keep the registration ID and app IDs stable. Repointing
   validates an existing destination and follows the same transition as switch
   when the edited profile is active. Commit path and runtime together; do not
   save the new path first and leave the runtime on the old folder after failure.
2. Unregister-only leaves the whole folder untouched. The optional **Delete
   profile folder and all contents** choice is off initially. Confirmation shows
   the exact absolute folder and explicitly states that Git metadata and every
   other file inside it are included. Deletion is permanent and has no Undo.
3. Enforce inactive-only removal, at least one remaining registration, and the
   startup-default replacement rule in the shared service, not only the UI.
   Cancel or reject pending operations targeting the registration before removal;
   serialize against reads/writes/copy/repoint and revalidate the canonical path
   immediately before deletion. Never follow a substituted junction into another
   target or delete a parent directory. Reject protected/overlapping targets.
4. Handle partial filesystem deletion or Registry-write failures explicitly.
   Retain an identifiable registration/error state when a step fails so users
   can recover; do not claim rollback can restore deleted files. Retry must use
   the same validated target. Missing-folder unregister-only still works.

## Runtime context, switch, and reload

1. Introduce one profile service shared by UI and IPC. Keep the host/session
   registry and global services stable; put the active profile's Store,
   RunManager, profile settings, and UI data behind a replaceable context with
   `(profile_id, generation)` identity. Use a central per-root Store/mutation
   gate so inactive-profile MCP edits and active-profile operations cannot bypass
   one another's locks. All operation entry points use this service.
2. Serialize switch, reload, active-folder repoint, and affected mutations. Resolve
   an omitted MCP target once when accepting the request. Capture its ID and
   generation; after confirmation, revalidate before executing. Never retarget
   a queued edit/run to whichever profile happens to be active later.
3. Before changing context, resolve dirty drafts through Save / Discard / Cancel.
   For reload after external changes, detect changes since a draft was opened;
   do not silently save a stale draft over a newer Git version. Preserve the
   draft and report the conflict for user resolution. Pending confirmations and
   Undo entries carry profile identity; cancel or invalidate stale ones.
4. Preflight the destination before stopping any action. If active runs remain,
   show Stop all and switch/reload with the affected profile and run count.
   Block new starts while the transition is pending. Stop managed process trees
   and wait off the UI thread; verify `active()` is empty after `stop_all`, since
   the current method returns no success flag. Cancellation or a stop timeout
   keeps the current profile and reports the result. Already stopped processes
   are not restarted automatically after a later failure.
5. After stopping, load/validate the target, its profile settings, groups, apps,
   histories, and profile view state into a candidate context. Run existing
   startup repair/retention/single-use cleanup once under the appropriate gate.
   Reload uses the same folder and fresh reads, including externally changed
   scripts and icons; invalidate image and data caches even if paths are equal.
6. Publish the candidate and necessary Registry changes as one coordinated
   transition. On failure retain the old context and registration selection,
   show a useful error, and allow retry. Keep process-global settings, theme,
   window geometry/mode, agent sessions, updates, and diagnostics intact.
7. Clear or replace app models, histories, output buffers/selection, popups,
   searches, filters, aggregate badges, draft bindings, and Undo references.
   Restore only the destination's profile view state. Tag delayed runner events
   and asynchronous UI callbacks with context generation and ignore stale events.
   Only the active context can start runs; release retired managers/subscriptions.
8. Manual Reload profile is in scope; automatic watching and running Git commands
   are not requested. A pull performed outside RunBay is reflected after reload.
   Reloading an inactive profile through MCP validates/rereads that folder and
   invalidates any profile-specific caches without activating it.

## UI

1. Add one shared profile model/bridge and menu component in the existing Slint
   component system. List local profile names, check the active profile, and show
   a startup-default marker only when Set default profile designates that entry.
   Use the approved Material 3 Expressive menu, keyboard navigation, focus
   styling, elision, and scrolling. Use a generic Material Symbols Rounded layers
   icon if an additional icon is needed, retaining its existing license notice.
2. **Full:** put the stretching rounded dropdown immediately below the RunBay
   logo/header and above Action History. Separate profile choices from Reload
   profile, Manage profiles, and Add profile entries. Selecting a profile uses
   the shared transition and updates every visible mode only after success.
3. **Compact:** place a compact profile dropdown row beneath the existing caption
   and above the app list. Preserve the 360 px minimum width, native caption
   hit-testing, and action controls. Provide direct profile choices and the same
   reload/manage/add operations without requiring Full for selection.
4. **Icon:** place the profile dropdown at the top of the existing app popup.
   Profile selection opens directly in Icon mode, preserving floating-icon drag
   behavior and small icon dimensions. Add Profiles access to the right-click
   menu, opening the same choices. Manage/Add can open the Full Settings page;
   selecting/reloading alone does not require entering Full mode.
5. **Settings > Profiles:** add the category after Action defaults and before
   Updates. Follow the references' active-profile selector with Set as active,
   searchable profile list, Add profile, names/descriptions, active and startup
   default indicators, and row More menus. Include Edit, Reload, Set as active,
   Copy from this profile, and Remove where applicable. Show data path and
   Choose folder in the profile editor; make target profile identity explicit.
6. Place Load last profile / Set default profile and its conditional selector in
   Startup & data. Remove the old global custom-folder controls and point users
   to Profiles for data locations. Keep Windows startup global. Keep global
   appearance/update/agent controls clearly distinct from the selected profile's
   action defaults. Explicit Add/Copy/Delete forms use confirmation buttons;
   existing settings retain automatic-save behavior and failure feedback.
7. On unavailable startup data, open a recovery state with the saved profile list,
   Locate folder, and Add profile. Do not show an empty app list as though the
   failed profile loaded successfully. Disable data operations against a missing
   target while retaining access to profile recovery and global settings.
8. Use generic English names/paths in repository examples and UI placeholders.
   Reference images determine hierarchy and placement; do not reproduce their
   private entity names, paths, sample apps, or unrelated console content.

## MCP and compatibility

1. Add catalog/help-backed `list_profiles`, `get_profile`, `add_profile`,
   `copy_profile`, `update_profile`, `activate_profile`, `reload_profile`,
   `delete_profile`, and `set_profile_startup` tools. Copy takes the selected
   categories; add distinguishes new/existing. Responses include stable local
   ID, name/description, folder, availability, active status, and startup role.
2. Add optional `profile_id` to existing profile-scoped app/action/script/icon,
   history/output/run, and settings tools. Preserve all existing required fields
   and omitted-target behavior. Global settings remain global even when a
   profile is supplied; get_settings returns the merged effective view and its
   profile identity, while update_settings routes fields to the correct store.
   MCP access itself remains GUI-only to change, as currently specified.
3. Read/edit tools may target inactive profiles. Reject run_action/run_once on an
   inactive target with its ID and an instruction to activate it explicitly.
   Qualify app/action/run lookup, output, snapshots, notifications, and Undo by
   profile ID; equal IDs in different profiles must never select another profile's
   files or processes. Capture wait targets so stopping/switching returns the
   original run's result, not a replacement run with a colliding ID.
4. Off rejects all tools under the existing global policy. Ask first confirms
   mutations unless the session has its existing Allow all grant. Profile
   removal/folder deletion always requires GUI confirmation, including under
   Unrestricted or Allow all, analogous to delete_app. Show profile identity and
   exact deletion path/scope. Headless denies required confirmations as before.
5. Activation/reload with active runs requires an explicit stop choice. A tool
   argument such as `stop_running: true` expresses the caller's request; the
   normal global access/confirmation policy still applies. Missing/false returns
   the active runs and leaves them running. Route transitions to the GUI service
   without holding locks while waiting on UI, runners, or confirmation dialogs.
6. Keep sessions and existing grants alive through switch/reload because access
   is global. Preserve lazy registration, both initialize and inline-metadata
   lifecycles, late initialize semantics, frozen stream hello, legacy calls,
   opaque pass-through bridge, and cached discovery. Do not add profile IDs to
   the frozen hello or require reconnecting agents to switch profiles.
7. Update new bridge cache-location resolution together with global runtime paths.
   Preserve old bridge connections and legacy discovery compatibility while
   those locations exist; a missing old cache must not prevent live connection.
   Refresh catalog discovery when tools/schemas change, and document omitted
   target behavior and explicit profile targeting in MCP help/setup instructions.

## Implementation sequence and files

1. Add the Registry persistence and profile-domain service, settings separation,
   canonical-path validation, migration, and injectable isolated test backend.
   Primary files: `src/data/model.rs`, `src/data/store.rs`, `src/data/mod.rs`, a
   new `src/data/profiles.rs`, a new `src/platform/profile_registry.rs`, and
   `src/platform/mod.rs`. Reuse the existing Win32 dependency.
2. Introduce replaceable runtime contexts and transition coordination in
   `src/main.rs`, `src/ui/mod.rs`, a new `src/ui/profiles.rs`,
   `src/runner/manager.rs`, `src/ui/lifecycle.rs`, `src/ui/settings.rs`,
   `src/ui/history.rs`, `src/ui/editor.rs`, `src/logging.rs`, and update/cache
   integration. Adapt existing consumers instead of leaving parallel old paths.
3. Add profile model/menu, all display-mode selectors, Settings forms and startup
   controls in `ui/types.slint`, `ui/components.slint`, `ui/full.slint`,
   `ui/compact.slint`, `ui/pages.slint`, `ui/app.slint`, and `src/ui/modes.rs`.
4. Add MCP routing/tools and profile-aware notifications/Undo in
   `src/ipc/host.rs`, `src/ipc/tools.rs`, `src/mcp/catalog.rs`,
   `src/mcp/help.rs`, `src/mcp/server.rs`, `src/mcp/cache.rs`, and only the
   necessary startup cache resolver in `src/mcp/mod.rs`. Preserve pipe framing.
5. During implementation, update specification sections 3/4, 6, 8, 10, 13,
   14 runtime paths, and 15; update README configuration/MCP guidance and the
   current release-note candidate with feature and upgrade notes. Keep this
   plan and idea linked, then move this single plan to `plan/executed/` only
   when execution is requested and completed. Do not change release versions.

## Validation and acceptance

Add meaningful domain/integration tests using temporary folders, isolated
Registry keys or a fake backend, and the existing isolated headless server.
No test may modify the user's real profile list or delete a real repository.

- Migration is idempotent for default/custom legacy data and combined settings;
  failures/corruption preserve recoverable data. Global settings do not change
  when another profile's old combined settings are loaded. Normal and explicit
  --data-dir launches stay isolated, including update restart arguments.
- Two folders with equal app/action/run IDs remain independent. Register,
  selective copy/dependencies/history, edit/repoint, startup modes, and recovery
  follow the approved behavior. Registry failures and interrupted copy do not
  leave successful-looking half-registrations or overwrite existing data.
- Switch/reload with active managed processes shows the approved stop choice;
  cancellation, stop timeout, dirty drafts, external edits, and late runner/MCP
  callbacks cannot cross contexts. Reload picks up changed apps, groups, scripts,
  icons, settings, and history after a simulated external/Git update.
- Unregister preserves all files. Explicit whole-folder deletion removes a test
  folder including its `.git` and unrelated sentinel, preserves its parent and
  sibling sentinel, and enforces active/last/startup-default guards. Test
  aliases, nested roots, junction changes, concurrent requests, and partial
  deletion/persistence errors against disposable fixtures.
- MCP lists/manages profiles, reads/edits an inactive profile without activation,
  routes omitted targets correctly, rejects inactive execution, and preserves
  global access settings and per-session grants. Pending confirmations do not
  retarget after switching; destructive profile removal remains confirmed.
- Keep these existing tests intact and passing: `client_without_initialize_can_call_tools`,
  `late_initialize_updates_agent_name_and_keeps_grants_until_disconnect`,
  `legacy_bridge_can_still_call_tools`, and
  `restart_fails_inflight_call_and_preserves_initialized_client` in `tests/mcp.rs`.
- Check Full, Compact at 360 px, and Icon app/context popups with offscreen
  rendering, light/dark themes, long names, scrollable menus, keyboard navigation,
  active/default markers, and recovery/confirmation states. Store renders outside
  the repository in `../.artefacts/RunBay/`. Do not take desktop focus.
- Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and
  `cargo test` after implementation. Run `git diff --check` for documentation.
  Record actual results and remaining limitations when executing this plan.

## Execution record

- RunBay's Release Win64 action `20261204-155800-build-a0dd` passed
  `cargo fmt --check`, Clippy with all targets and warnings denied, and all
  144 tests. The 11 profile tests used temporary folders and a fake or isolated
  Registry backend. The 19 MCP tests included all four compatibility guards
  and validated the complete catalog and profile tools without `initialize`.
- Offscreen GUI action `20261204-155722-gui-check-2666` passed all eight
  checks. Renders under `../.artefacts/RunBay/gui/` covered light and dark
  Full, 360 px Compact, Icon app and context menus, recovery, and removal.
- Claude Code 2.1.312 connected to an isolated headless instance in smoke run
  `20261204-122847-claude-mcp-check-ed9f`. Claude Desktop and Codex handshake
  behavior were exercised by the protocol fixtures. The GUI validation
  used offscreen windows.
- The Release Win64 run published the Windows x64 candidate
  `1.0.0-alpha.11` to the local `dist` directory. Its SHA-256 matched
  `SHA256SUMS`. Claude Code also connected to the published executable in
  isolated smoke run `20261204-160728-check-claude-mcp-on-published-runbay-b466`.

## Scope boundary

This plan does not perform Git pull/clone/push, automatically watch folders,
provide cross-machine synchronization, copy source repositories, run inactive
profiles' actions, or move files when a profile path is edited. Whole-folder
deletion is the explicit removal option approved above. Planning itself does
not modify the live Registry, existing data folders, executable, or release.
No product decision remains open; resolve routine implementation details within
these approved outcomes and report any unforeseen blocker as required by CLAUDE.md.
