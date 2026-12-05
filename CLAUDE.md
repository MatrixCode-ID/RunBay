# CLAUDE.md

Instructions for Claude Code (and other coding agents) working in this repository.

## Shared instructions for Codex and Claude (user decision 2026-10-24)

- `CLAUDE.md` is the authoritative project instruction file for both Codex and
  Claude Code. `AGENTS.md` only directs Codex to this file.
- Before starting a task, read the current root `CLAUDE.md` from disk. Do not
  rely on a summary from an earlier session.
- Before working in a subdirectory, read every `CLAUDE.md` on the path from the
  repository root to that directory, and any required documents they reference.
  More specific instructions apply within their directory scope.
- When Codex adds, changes, or receives a project rule from the user, record it
  in the appropriate root or subdirectory `CLAUDE.md`. Do not duplicate project
  rules in `AGENTS.md` or maintain a separate Codex rule set.
- Preserve existing instructions unless the user explicitly asks to replace or
  remove them, and tell the user which instruction files were updated.
- If a required instruction file cannot be read, tell the user before continuing
  work that depends on it.

## Project

**RunBay** is a small Windows tool that registers applications and runs their
build/run/custom actions (PowerShell scripts), showing and storing the output of
every run. Stack: **Rust + Slint**, design language **Material 3 Expressive**.

The specification is [doc/specification.md](doc/specification.md). Read it before
implementing or changing behavior; when a decision changes, update the
specification in the same change.

## Ideas → plan → execution

- Ideas that are **still under discussion and not decided** are written in
  `doc/ideas/<topic>.md`, not in `plan/` or the specification. An idea note is
  not a work order: agents never implement it.
- **Every suggestion or idea from an agent** (improvements, refactors, features,
  findings nobody asked for, follow-up proposals at the end of a report) is also
  written to `doc/ideas/` instead of being implemented directly or written as a
  plan. Exception: when the user **directly asks for a code change**, do it
  without going through idea/plan; extra suggestions that come up during that
  work are still recorded in `doc/ideas/`.
- Each note contains: **date**, **status** (`discussion`, `considering`,
  `planned`, or `rejected`), the **decisions made so far** with their reasons and
  dates, the **open questions**, and a **link to the resulting plan** once
  promoted. When the discussion continues, update the same note (new decisions
  with their date); do not create a second note for the same topic. Old notes are
  never deleted, including `rejected` ones, so the reasons stay on record.
- Lifecycle:
  1. An **idea** in `doc/ideas/` is discussed until it is mature: decisions are
     clear and no open question blocks it.
  2. Only then is a **plan** written in `plan/unexecuted/<topic>.md`; the idea's
     status becomes `planned`, with a link to the plan. Before writing the plan,
     ask the user to resolve all unclear requirements and decisions that affect
     scope, behavior, or acceptance. Wait for their answers and record the final
     decisions in the plan before marking the idea as planned.
  3. A plan is executed only when the user asks for it, then moved to
     `plan/executed/`. Decisions that change product behavior are carried into
     [doc/specification.md](doc/specification.md) in the same change. Do not ask
     the user design or scope questions during execution. Resolve routine
     implementation details within the approved plan. If an unforeseen issue
     makes the approved outcome impossible, finish independent work and report
     the exact blocker. Resolve any necessary scope decisions in planning before
     resuming execution (user decision 2026-12-03).
- One topic uses one idea note and one plan file; do not split a topic into
  several files per phase or part.
- Idea notes and plans are written in **English** and follow the open-source rules
  below (no private data, product-neutral), because they are published with the
  repository.

## Open source — MIT license

RunBay will be published as open source under the **MIT license**.

- Everything that lands in the repository is written in **English**:
  - code identifiers, string literals, log and error messages, UI text;
  - code comments and doc comments (`///`, `//!`, and any XML/help text);
  - commit messages (title and body);
  - README, documentation, and other files meant for contributors.
- Communication with the user in chat stays in Bahasa Indonesia, as set by the
  user's global instructions; only the repository content is English.
- Keep the repository product-neutral and free of private data: no internal
  company or product names, server addresses, database names, credentials,
  tokens, or paths tied to a specific machine. Examples and sample `data/`
  content use placeholders (e.g. `C:\src\my-app`).
  UI placeholder examples use generic text independent of saved user data.
- New dependencies must have an MIT-compatible license (MIT, Apache-2.0, BSD,
  ISC, Zlib, and similar). Slint is used under its royalty-free license, which
  requires the "Made with Slint" attribution in the About dialog; do not remove it.
  UI icons use **Material Symbols Rounded** (Apache-2.0) as SVG files of only the
  icons in use; keep its license text in `THIRD-PARTY-NOTICES.md`. Do not add
  other icon sets.
  Ask the user before adding a dependency under any other license.
- New source files do not need per-file license headers; the root `LICENSE` file
  covers the repository.

## Git, branches, and remotes

- Daily work happens on branch `work-bench`, tracking `private/work-bench` on the
  private repository `MatrixCode-ID/RunBay-Private` (remote `private`).
- The public repository `MatrixCode-ID/RunBay` (remote `origin`) holds only `main`;
  `main` tracks `origin/main`. Never push `work-bench` to `origin`.
- Publishing: merge `work-bench` into `main`, then push `main` to `origin`.
- Workspace setup: run `scripts\setup-workspace.cmd` in an existing checkout.
  It configures the public/private remotes and branch tracking, selects
  `work-bench`, and installs a local pre-push guard allowing only `main` on
  `origin`. It never pushes, merges, resets, deletes branches, or creates
  repositories, and preserves unrelated hooks and unknown remotes by refusing
  conflicting configurations. See README Development (user request 2026-10-26).
- Commit or push only when the user asks.
- Before every commit, check the current branch. If it is `main`, switch to
  `work-bench` first (`git switch work-bench`, which carries uncommitted changes;
  stop and report if the switch fails or `work-bench` is behind `main`) and commit
  there. Commits never land on `main` directly; `main` only receives
  `work-bench` through the publishing merge (user decision 2026-10-24).
- Commit messages are in English, with a short imperative title (e.g.
  `Add Job Object based process runner`).

## Releases

- A push to `main` that changes `doc/ReleaseNote/**` runs
  `.github/workflows/release.yml`, which runs CI and publishes the version of the
  single untagged release note in `doc/ReleaseNote/<version>.md`. A push without
  a release note change does not start it (user decision 2026-10-24, as in
  em-system). CI on a push to `main` runs only when the build or tests change.
- Every release needs its release note; follow
  [doc/ReleaseNote/README.md](doc/ReleaseNote/README.md). The note of the next
  version is prepared in `doc/ReleaseNote-Candidate/<version>.md` and updated as
  features are added; that folder does not start the workflow (user decision
  2026-10-24). Move it to `doc/ReleaseNote/` and raise `version` in `Cargo.toml`
  in the same change, and only when the user asks for a release. One untagged
  release note per push to `main`. Immediately after moving the candidate,
  create a fresh candidate for the next version in the same stage/channel
  (user decision 2026-10-24); do not wait for tagging. Released notes stay in
  `doc/ReleaseNote/`, never as duplicates in `doc/ReleaseNote-Candidate/`.
- Every feature or code fix is recorded in the release note candidate in
  `doc/ReleaseNote-Candidate/<version>.md` in the same change (user decision
  2026-10-24): new behavior under `## New features`, fixes under `## Fixes`, and
  anything users must do under `## Upgrade notes`. Keep `## Summary` current.
  Maintain and tidy the candidate as part of every bug update, code fix, or new
  feature, rather than deferring release-note work until publishing (user
  decision 2026-10-24). Keep its version, summary, categories, and entries
  consistent with the changes as they happen; remove duplicates and already
  released entries immediately. Release preparation should need only a final
  consistency check, not a reconstruction of changes from history.
  The folder `doc/ReleaseNote-Candidate/` always exists (kept with a
  `.gitkeep`). When no candidate exists, create one automatically without asking
  (user decision 2026-10-24), including during release preparation. Its
  version is the latest released or prepared release version with the stage
  number raised by one in the same stage, e.g.
  `1.0.0-alpha.1` → `1.0.0-alpha.2`, `1.0.0-beta.3` → `1.0.0-beta.4`; after a
  final release (no stage), raise PATCH. Moving to another stage or raising
  MAJOR/MINOR is decided by the user. Use the format of
  [doc/ReleaseNote/README.md](doc/ReleaseNote/README.md). Changes that do not
  affect users (refactors, tests, docs, CI) are not listed. The candidate thus
  collects every user-facing change in the repository since the previous release
  (the latest release note moved to `doc/ReleaseNote/`; for the first release,
  everything so far). Check remote tags if local tags are missing; missing local
  tags must not reset the candidate to an already released version.
- When the user asks to "raise the release" (Indonesian: "naikkan release"),
  that means: move the candidate from `doc/ReleaseNote-Candidate/` to
  `doc/ReleaseNote/` (raising `version` in `Cargo.toml` to match), create a new
  empty candidate for the next version in `doc/ReleaseNote-Candidate/`, and
  commit the change on `work-bench` (user decision 2026-10-25). The request
  itself is the permission to commit; do not push unless asked.
- Never create or push `v*` tags by hand; the workflow does it.
- The RunBay `Publish GitHub release` action prepares the current candidate,
  creates the next empty candidate, commits on `work-bench`, merges into `main`,
  pushes `main` to `origin`, and follows the Release workflow (user decision
  2026-10-25). Invoking the action authorizes these release steps. It must fail
  before changing branches or release files when the repository has staged,
  unstaged, or untracked changes, and show which files must be committed. It
  never automatically commits unrelated working-tree changes.

## Local artifacts

- Local build outputs, measurements, screenshots, and other files that do not belong
  in the repository are stored in `../.artefacts/RunBay/` (relative to the repository
  root), never inside the repository.
- `scripts/publish-local.cmd` runs fmt, clippy, and tests, builds the release
  executable, and publishes `RunBay.exe` with `SHA256SUMS` to
  `../.artefacts/RunBay/dist/`. `-SkipTests` skips the checks.

## Scripts

- Entry points the user runs are `.cmd` files in `scripts/`; they only call their
  implementation.
- The `.ps1` files and anything else a script needs live in `scripts/<subject>/`,
  where `<subject>` is the name of the script (e.g. `scripts/publish-local.cmd` →
  `scripts/publish-local/publish-local.ps1`).
- Exception: `scripts/install/install.ps1` is the user-facing installer that the
  README runs with `irm … | iex` from `main`, so it has no `.cmd` wrapper. It
  must keep working in Windows PowerShell 5.1 and PowerShell 7, and its release
  selection must match the auto updater (§14 of the specification).

## UI controls (user decisions 2026-10-24)

- App action controls are centered, icon-only buttons with fixed square bounds;
  More uses a small circular target. Action icons are configurable per action,
  independently of the app avatar. See specification §§4.1, 6, and 7.
- Standard actions may be removed per app and restored from Add action, which
  offers missing standard roles plus Custom action. Full, Compact, and Icon
  share an icon bar for visible root actions and separators. More shows
  overflow root actions and visible action folders. The editor keeps hidden
  actions accessible and shares folder expansion with More (user decision
  2026-12-03). See specification §§4.1, 6, and 7.
- Never bundle brand logos (IDEs, editors, products) as action icons. Offer
  generic Material Symbols (`code`, `integration_instructions`, ...) and let
  users pick their own image per action (`iconFile`, specification §4.1) (user
  decision 2026-10-24).
- Full, Compact, and Icon app cards expose Stop directly while actions are active;
  status badges explain their meaning in tooltips.
- Settings uses a compact, divided sidebar, a clear Back control, flat sections,
  and an automatic-save footer. Shared controls use the desktop dimensions in
  specification §12. The Full navigation header has an icon button cycling System,
  Light, and Dark themes. See specification §8.
- Settings toggles use contrasting RunBay theme colors. Compact also offers the
  application theme button and has a 360 px minimum width to fit its header
  controls (user decision 2026-10-25). See specification §§6.2 and 12.
- Console output has its own theme button and saved Light / Dark / Follow UI
  preference, shared by Full and Compact/Icon output views. Follow uses the
  selected UI theme. See specification §§5.3 and 8.
- Selection dropdowns and app-owned action menus share the Material 3 Expressive
  vertical menu styling from https://m3.material.io/components/menus/specs:
  rounded surfaces, consistent item spacing, and explicit selected/interaction
  states (user decision 2026-10-25). See specification §12.

## MCP compatibility guards (user decision 2026-12-03)

RunBay's MCP server must keep working with both Codex and Claude (Claude Code,
Claude Desktop). These clients use different MCP lifecycles, and a refactor
that keeps only one of them working has already broken agents once. When
refactoring `src/mcp/`, `src/ipc/host.rs`, or the bridge, keep every behavior
below unless the user explicitly decides otherwise:

- **Both lifecycles stay supported.** Clients with the `initialize` handshake
  (protocol 2025-11-25 and earlier, e.g. Codex) and clients without it
  (protocol 2026-07-28 and later, e.g. current Claude Code, which send
  `server/discover` and carry protocol version, capabilities, and client info
  in each request's `_meta`).
- **Sessions are registered lazily.** `tools/list` and `tools/call` call
  `Host::ensure_session` before using the session; `initialize` calls
  `Host::initialize_session`, which updates the agent name without clearing an
  existing **Allow all** grant. Do not go back to registering only in
  `ServerHandler::initialize`: that makes every call from a client without a
  handshake fail with "unknown session; reconnect the MCP server".
- **The bridge stays a pass-through** with the frozen stream hello and the
  cached `initialize`/`tools/list` answers (specification §15.1).
- The tests `client_without_initialize_can_call_tools`,
  `late_initialize_updates_agent_name_and_keeps_grants_until_disconnect`,
  `legacy_bridge_can_still_call_tools`, and
  `restart_fails_inflight_call_and_preserves_initialized_client` in
  `tests/mcp.rs` guard these rules. Never delete, weaken, or `#[ignore]` them
  to make a refactor pass; fix the code instead. If a change truly requires
  different behavior, ask the user first and update this section, the
  specification, and the tests together.
- **Validate every MCP change on both lifecycles** (user decision 2026-12-04).
  This applies to new tools, schema changes, routing, discovery, and cached
  discovery as well as protocol changes. Run the complete `tests/mcp.rs` suite
  through RunBay. The no-`initialize` test compares the live catalog with the
  cache and calls profile discovery tools before and after reconnect. Add a
  useful inline-metadata regression case for new tool families. Existing
  argument requirements, session grants, and stream framing stay compatible.
  When Claude Code is installed, also run the isolated Claude MCP smoke
  described in the README against the new executable. Report the results for
  Claude and Codex before calling the MCP change verified.
- Finish fixes on the shared branch. A fix left only in an agent worktree or
  an unmerged branch is lost to the next agent; tell the user when work is not
  yet on `work-bench`.

## Code conventions

- Run GUI checks in the background with offscreen rendering; do not take desktop
  focus or drive the user's mouse/keyboard unless explicitly requested (user
  decision 2026-10-24).
- Follow `rustfmt` defaults and keep `cargo clippy` free of warnings.
- Public items get English doc comments that explain what they do and why.
- Respect the performance targets in the specification (fast startup, low
  memory, no redraw or polling while idle).
- App cards support drag reordering within their group. Dragging starts only
  from the app icon; other card content keeps its existing controls and text
  behavior (user decision 2026-10-25). See specification §6.1.
