# Profiles with separate repository base folders

- **Date:** 2026-12-04
- **Status:** planned

## Context

RunBay currently selects one active data folder, which can be stored inside a
Git repository. When projects belonging to different entities use the same
RunBay data location, their registrations and configuration become mixed.
The user wants profiles so each entity can use a different repository base
folder and keep its project context separate.

The current data-folder selection takes effect after a restart and does not
move or copy existing data. See the [current specification](../specification.md#4-data-folder-layout)
and the related [data-location idea](data-location.md).

## Decisions so far

- **2026-12-04** — Record a Profile system as an idea for RunBay. Each profile
  has its own repository base folder so projects from different entities do
  not become mixed in one shared context. This is the user's requested direction;
  storage details and switching behavior remain open.
- **2026-12-04** — Keep this as an idea note for discussion. No implementation
  or execution plan had been requested at the time of the initial note.
- **2026-12-04** — The user subsequently requested an implementation plan and
  supplied two UI references. Place the Profile dropdown directly below the
  RunBay logo/header in Full navigation, and manage profiles in a dedicated
  **Settings > Profiles** category. These surfaces make switching accessible
  from Home and keep profile management together in Settings. Resolve the
  remaining behavior decisions before promoting this note to a plan.
- **2026-12-04** — An earlier message about keeping profile folders in one place
  prompted a proposed shared-parent interpretation. The user's subsequent
  clarification below resolves this ambiguity; a common parent is not required.
- **2026-12-04** — The user explicitly confirmed that profile folder locations
  may be separate, following their respective repositories. The currently
  active configuration becomes **Default**. The user supplied the existing
  **Data / Use another data folder / In use** section as the reference for what
  a new profile carries. Treat profile data-location configuration as part of
  the requested design; clarify whether creating a profile also copies any
  existing contents before defining initialization behavior.
- **2026-12-04** — Keep local configuration in the Windows Registry identifying
  which profiles are used on this PC. Settings must provide **Add profile**
  from either an existing folder or a new folder. This establishes local
  registration and both folder-selection flows; it does not authorize changing
  the actual Registry during planning.
- **2026-12-04** — The user requested an interview covering all remaining open
  questions. Present the questions directly in chat and record answers here
  before preparing the execution plan. The user subsequently requested one
  question at a time; continue in that format, including necessary follow-ups.
- **2026-12-04 — Interview 1, option B:** Add profile must also offer copying
  data from another profile. This gives users an existing profile as a starting
  point.
- **2026-12-04 — Interview 1 follow-up, option C:** Let the user select which
  parts to copy from the source profile, covering profile settings, apps,
  actions, scripts, groups, icons, and history. History is a selectable part
  rather than always included or always excluded. This keeps the starting
  contents under the user's control; dependency-consistent selection and copy
  validation are implementation details for the eventual plan.
- **2026-12-04 — Interview 2, option A with a correction:** Profile-specific
  data comprises apps, actions, scripts, icons, groups, history, and action
  defaults. Appearance, console theme, window behavior, output line limit,
  Windows startup, and updates are global. **MCP access is also global**, as
  explicitly corrected by the user, rather than profile-specific. MCP must be
  able to read profiles. Clarify profile discovery/data-read scope and target
  selection in the MCP interview question; session ownership has not yet been
  decided.
- **2026-12-04 — MCP management requirement:** The user explicitly requested
  profile management through MCP, in addition to reading profiles. Expose the
  profile-management operations agreed during this interview through MCP and
  apply the global MCP access policy and applicable confirmation rules.
  Cross-profile targeting, inactive-profile operations, and activation effects
  remain for question 4. This requirement authorizes planning the capability,
  not changing live profile registrations during this interview.
- **2026-12-04 — Interview 3, option B:** Switch profiles without restarting
  RunBay, offering **Stop all and switch** when actions are active. Wait for
  the actions to stop successfully before activating the destination; cancelling
  leaves the current profile active. This gives users an explicit way to end
  current work before changing context.
- **2026-12-04 — Reload requirement:** Provide **Reload profile** to reread
  profile data from its folder after external updates, including `git pull`.
  This is part of profile management and must be available through the UI and
  MCP. The proposed initial scope is an explicit reload operation; automatic
  filesystem watching has not been requested. Follow up on reloading while
  actions are running before specifying its runtime transition.
- **2026-12-04 — Interview 3 reload follow-up, option A:** When actions are
  running, offer **Stop all and reload**. Reload only after all actions stop
  successfully; cancellation keeps the current runtime context. This matches
  the approved switching flow and prevents an active run from being rebound
  to definitions changed by an external update.
- **2026-12-04 — Interview 4, option A:** Profile-scoped MCP operations accept
  an optional `profile_id`; omitted targets use the active profile. MCP can
  read and edit inactive profiles, while actions may run only in the active
  profile. Activating a profile requires an explicit request and follows the
  approved Stop all and switch behavior. Keep the global access policy for
  these operations. This permits managing other profiles without implicitly
  changing the GUI context or running work in an inactive profile.
- **2026-12-04 — Interview 5, option A:** Reopen the last active profile when
  RunBay starts. **Default** is the initial profile's name and may be renamed;
  the initial answer did not include a separately configured startup profile.
  The subsequent revision below supersedes that startup-scope restriction.
  Register the current
  configuration in place, preserving its existing data folder and contents.
  This restores the user's latest working context at the next launch.
- **2026-12-04 — Interview 5 revised by the user:** Provide both startup modes:
  **Load last profile** restores the last active profile, and **Set default
  profile** lets the user choose a designated profile to open at startup. Keep
  the initial profile name **Default** distinct from the configurable startup
  default. The earlier Load last answer remains the initial mode; the new
  requirement adds the selectable alternative. Store the startup mode and
  selected default profile with the local profile configuration.
- **2026-12-04 — Interview 6, option B:** Support unregistering a profile and
  optionally deleting its folder and data. Apply the option A constraints:
  switch away before removing the active profile, keep at least one registered
  profile, and choose a replacement startup default or Load last before removing
  the designated startup profile. Data deletion is an explicit optional choice.
  Clarify deletion boundaries because profile data folders may themselves be
  Git repositories or contain unrelated files.
- **2026-12-04 — Interview 6 deletion follow-up, option B:** If the user selects
  data deletion, delete the entire selected profile folder, including `.git`
  and all other contents. Leave the parent folder intact. The confirmation must
  identify that exact folder and the complete deletion scope; unregister-only
  remains available. This resolves the user's intended deletion boundary.
- **2026-12-04 — Interview 7, option A:** Profile names, descriptions, and folder
  associations are editable. Changing the folder loads the destination's
  contents and leaves the former folder and its data in place; it does not
  migrate data. For an active profile, changing the folder follows the approved
  runtime-transition and active-run rules. This lets users reconnect a profile
  to a different checkout without moving existing files.
- **2026-12-04 — Interview 8, option A:** If a profile folder is missing or
  inaccessible, show an error and let the user locate its folder again or select
  another profile. Retain the registration; do not automatically switch profiles
  or recreate the missing existing data folder. Apply this recovery flow when
  startup cannot open the selected last-used or designated default profile.
  This keeps recovery and the entity being opened under the user's control.
- **2026-12-04 — Interview 9, option A:** In profile management, show **Data
  folder**, the selected folder path, and **Choose folder**. Replace the former
  global **Use another data folder** checkbox with this explicit per-profile
  folder association. This gives users one place to inspect and change each
  profile's location, with no separate custom-folder toggle or fallback folder.
- **2026-12-04 — Interview 10, first option (A):** Keep profile registration ID,
  name, description, local folder path, active/last-used selection, and startup
  choices in the local per-user Windows Registry. Profile folders contain
  RunBay data, without an additional portable profile-identity manifest. When
  registering the folder on another PC, enter the local name/description again.
  This keeps the profile inventory and machine-local paths on the PC.
- **2026-12-04 — Interview 11, option B:** Provide direct profile selectors in
  Compact and Icon as well as the Full dropdown. Users can select profiles
  without first opening Full Settings. All interview questions are resolved.
- **2026-12-04 — Plan promotion:** Prepare one implementation plan with all
  approved decisions and routine technical details. Planning does not authorize
  implementation; keep the plan unexecuted until the user requests execution.

## UI references and proposed interaction

The supplied images are visual references. Their sample entity names, local
paths, application names, and console output are not product requirements and
must not be copied into repository examples or UI placeholders.

- Full Home: a rounded dropdown below the RunBay logo/header and above Action
  History. Show the current profile name, a generic layers icon, and a trailing
  chevron. The open menu lists profiles, marks the selected profile, and has
  **Manage profiles...** and **Add profile...** entries after a divider.
  Selecting a profile requests activation; management entries open the Profiles
  Settings category, with Add opening its form.
- Settings: add **Profiles** after Action defaults and before Updates. Follow
  the reference's active-profile selector and **Set as active** button, then a
  searchable profile list and **Add profile** button. Rows show name,
  optional description, active/default indicators as applicable, and a More
  menu. Include the data-folder path in the management view or editor so the
  separation central to this feature is visible.
- Reuse existing Material 3 Expressive menus, theme colors, desktop control
  dimensions, keyboard interaction, and responsive Settings layout. The images
  guide the hierarchy and placement; they do not establish new pixel sizes or
  change unrelated app cards and output controls.

The dropdown placement, Settings management surface, independently located
profile folders, and current configuration becoming Default are confirmed.
Use the additional Data-section reference for a visible data-location control
and in-use path for each profile. The interview 9 decision refines this to an
explicit Data folder path and Choose folder, replacing the old global checkbox.
Other detailed interactions above follow the interview decisions below.

## Intended outcome

Users can maintain separate profiles for different entities and select the
appropriate context in RunBay. Each profile points to its own repository base
folder. For example, Profile A and Profile B can represent separate project
collections without combining them into the same active collection.

## Interview decisions

The interview was completed on 2026-12-04. The table records the final answers;
the linked plan makes them concrete for implementation.

| # | Decision | Final answer | Resolution |
| --- | --- | --- | --- |
| 1 | Initialization | **Answered: B, then C.** Offer copying from another profile alongside the new/existing-folder flows; users select which parts to copy, including optional history. | Resolved; define dependency-consistent selection and validation in the plan. |
| 2 | Settings ownership | **Answered: A with MCP global.** Apps/actions/scripts/icons/groups/history and action defaults belong to each profile. Appearance, console theme, window behavior, output line limit, Windows startup, updates, and MCP access are global. | Resolved; question 4 records MCP access and targeting. |
| 3 | Activation and reload | **Answered: B, then reload A.** Switch without restarting, offering Stop all and switch when actions are active. Provide Reload profile for external/Git changes, offering Stop all and reload when actions are active. | Resolved; cancellation or unsuccessful stopping keeps the current runtime context. |
| 4 | MCP profile access and ownership | **Answered: A.** Global MCP access policy; profile management plus optional per-call `profile_id`, defaulting to the active profile. Read/edit inactive profiles; run actions only in the active profile. Activation is explicit. | Resolved; preserve existing session/grant compatibility and enforce target-profile checks when executing requests. |
| 5 | Startup and Default | **Answered, then revised:** offer Load last profile and Set default profile with a profile selector. Initial mode remains Load last. Default is the initial profile's name and may be renamed; preserve its current folder and contents during registration. | Resolved; the initial name and designated startup default are separate concepts. |
| 6 | Removal | **Answered: B, then deletion B.** Unregister with optional deletion of the entire selected profile folder, including `.git` and all contents; leave the parent intact. Switch away before deleting the active profile, retain at least one registration, and replace a designated startup default or select Load last first. | Resolved; make whole-folder deletion explicit in confirmation and validate the exact target before deletion. |
| 7 | Editing | **Answered: A.** Edit name, description, and folder association. Load destination contents and leave old data in place; apply the approved transition/run restrictions to the active profile. | Resolved; no data migration when changing the folder association. |
| 8 | Unavailable folder | **Answered: A.** Show an error; offer locating the folder again or choosing another profile. Keep the registration and do not automatically switch profiles or recreate missing existing data. Apply this at startup too. | Resolved; recovery requires an explicit user choice. |
| 9 | Data control | **Answered: A.** Show Data folder, its path, and Choose folder in profile management. Replace the former global custom-folder checkbox with this explicit association. | Resolved; no per-profile custom-folder toggle or fallback-folder scheme. |
| 10 | Metadata ownership | **Answered: first option (A).** Store registration ID, name/description, local path, active/last-used selection, startup mode, and designated startup profile in the local per-user Registry. Profile contents remain in the folder, without a portable identity manifest. | Resolved; names/descriptions are registered locally again on another PC. |
| 11 | Access from display modes | **Answered: B.** Full, Compact, and Icon all have direct profile selection. Full follows the dropdown placement in the reference; Settings manages profiles. | Resolved; share the selection/transition model across all modes. |

For question 4, the user selected A. The alternatives that restrict all data
access to the active profile or allow running actions in inactive profiles
were not selected.

For question 6's deletion follow-up, the user selected whole-folder deletion
(B). The proposed alternative of retaining Git metadata and unrelated files
was not selected. Never extend deletion to the parent directory.

The plan should resolve technical details without a further interview: use
per-user Registry access without elevation, preserve existing isolated
`--data-dir` behavior without writing the normal profile registry, validate
duplicate folder registrations, preserve MCP compatibility guards, handle
dirty editor drafts and concurrent requests during transitions, and define
atomic writes and recovery consistently with the selected behavior.
For reload, read the profile's on-disk definitions and profile settings afresh,
refresh dependent UI models and caches, and validate changed files before
committing the new runtime context. Preserve errors visibly and prevent stale
editor drafts, undo records, or delayed events from overwriting Git updates.
Apply the approved Stop all and reload behavior when actions are active.

## Repository findings for planning

- `src/data/store.rs` resolves one saved data-location pointer before opening
  a `Store`. `src/data/model.rs` currently combines appearance, startup,
  updates, action defaults, and MCP access in one `Settings` structure.
- `src/ui/mod.rs` creates one `Store`, `RunManager`, and `Host`, and the
  controller retains them for the process lifetime. Immediate switching
  requires an explicit runtime-context transition, including event handling,
  selections, output, editor drafts, history caches, and undo ownership.
- `src/ipc/host.rs` owns agent sessions and grants. `src/ipc/pipe.rs` uses the
  normal per-user pipe unless `--data-dir` selects an isolated instance.
  Define profile/session ownership in the host while preserving both supported
  MCP lifecycles, lazy registration, legacy framing, and existing bridge
  compatibility guards in `CLAUDE.md`.
- `ui/full.slint` owns the Full navigation header. `ui/pages.slint` and
  `src/ui/settings.rs` own the Settings categories and data-location controls.
  These are the existing surfaces to extend, rather than adding a second
  Settings implementation.
- `src/logging.rs` binds diagnostic logging to one path at startup; update
  downloads and discovery caches also currently live under the active data
  folder. The plan must assign these process-level files deliberately so a
  profile switch does not leave unrelated global operations tied to an old
  profile folder.

## Resulting plan

[Add profiles with independent data folders and local registration](../../plan/executed/profiles.md).

## Open questions

None blocking. The completed interview and implementation plan resolve the
product decisions. The implementation and verification are recorded in the linked plan.
