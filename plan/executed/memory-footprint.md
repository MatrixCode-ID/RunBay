# Plan: Memory footprint, rendering mode, and exact output copy

- **Date:** 2026-10-24; rewritten with final decisions on 2026-12-16
- **Status:** executed (2026-12-16)
- **Ideas:** [memory-footprint.md](../../doc/ideas/memory-footprint.md),
  [output-text-selection.md](../../doc/ideas/output-text-selection.md) (copy defect)
- **Specification:** §5.3, §6, §8, §9, §10, §11, §12, §15.3

## 1. Goal

1. Copied output is exactly the highlighted text.
2. Users choose **Hardware** (GPU) or **Software** (CPU) rendering, and can reach that
   choice even when the GPU leaves the windows unreadable.
3. Idle memory meets the targets in §2.

The work has two stages. Stage 1 delivers complete, correct behavior and a measured
baseline. Stage 2 optimizes memory in separate steps. Every step ends buildable, so
the work can stop after any of them.

## 2. Decisions (final, user, 2026-12-16)

| Topic | Decision |
| --- | --- |
| Rendering modes | Hardware (femtovg, OpenGL) is the default. Software is the alternative for GPU problems. |
| Where to choose | Settings → Appearance, a **Software rendering** check item in the tray menu, and `--renderer hardware\|software`. |
| Failed hardware start | The next start uses Software for that session and says so. The saved preference does not change. |
| Applying a change | Needs a restart. Ask **Restart now / Later**, naming active actions (they will be stopped) and connected agents. Agents must reconnect after the restart. |
| Busy indicator in Software | The icon pulses, because Slint's software renderer does not rotate. Hardware keeps the spinner. |
| Memory targets | Software: < 30 MB in Icon and Compact, < 60 MB in Full with 10,000 lines. Hardware: the final measured values plus 10%, recorded in the specification. |
| Metric | Working set after 10 s idle. Private bytes are recorded beside it. |
| Finished runs | Keep the output of 5 runs per app, with colors, in compact storage. No visible change. |
| Windows not on screen | Create them on first use and release their native and GPU resources when hidden. |
| Copy defect | Fixed in this plan. |
| Measuring | Only during execution. Test windows may appear, using an isolated data folder and without taking focus. |
| Commits | One commit per step on `work-bench` after its checks pass. No push. |

Defaults chosen by the plan author, consistent with existing behavior:

- `--renderer` applies to one session, is not saved, and wins over the saved
  preference and the failed-start fallback.
- The preference is machine-local (`GlobalSettings`), not part of a profile.
- MCP `get_settings` returns `renderer` and `update_settings` accepts it. An agent's
  change is only saved. It never restarts RunBay.
- Trimming the working set (`EmptyWorkingSet`, `SetProcessWorkingSetSize`) is not
  allowed: it improves the number without reducing memory use.

## 3. Findings to build on

Source references are from 2026-12-16, Slint 1.18.1.

**Copy defect.** `OutputView` (`ui/components.slint`) takes `char-width` from the
`preferred-width` of one `M`. Slint rounds preferred text widths up to a whole pixel
(`text_layout_info`), but draws glyphs at their real advance. At 13 px and 100%
scaling a character is about 7.62 px wide and is counted as 8 px. Hit testing and the
highlight share the wrong width, so the copied columns match the highlight rectangle
but not the text drawn on it. The error grows to the right: about two characters at
column 41 and ten at column 200. In the reported case (path replaced by a placeholder) the highlight covered
`` `C:\src\my-app\toolchai`` and the copy began one space earlier and lost `ai`. The
same width makes the horizontal scroll range too long. Each span is also laid out at a
rounded-up width, which adds up to 1 px per color change in the other direction.

**Renderer selection.** `select_backend` (`src/ui/mod.rs`) always requests femtovg.
Slint itself falls back to software when OpenGL 2 is missing, but not when a driver
exists and misbehaves. The renderer is fixed for the process.

**Software renderer limits.** No rotation, no drop shadows, no rounded clipping. Users
of rotation: the busy icon and the dropdown arrow. Users of shadows: menus, dialogs,
the action filter menu, and the Compact/Icon output card. The Icon window and popup
are frameless and transparent, which the software surface may not support on Windows.

**Memory.**
- All four windows are created at startup. `hide()` keeps the native window and its
  OpenGL context.
- Slint releases both on hide when the environment variable
  `SLINT_DESTROY_WINDOW_ON_HIDE` is set. It is read in the winit backend but is not a
  documented API. The component and its state stay alive, and the native window is
  created again by the event loop after `show()`, so `convert::hwnd` returns `None`
  right after `show()`.
- `native::on_created` already repeats its setup for a recreated window.
- A displayed line is stored three times: in the run's `OutputBuffer`, as an
  `OutputRow` with its own span model, and as a `String` in `Selection.lines`.
- `RECENT_PER_APP` keeps five finished runs per app, each up to the line limit.

## 4. Stage 1 — baseline

### Step 0: Commit pending documentation

If the documentation changes that close the v1 plan and prepare this plan are still
uncommitted, commit them alone. Any unrelated change in the working tree is left
alone and reported.

### Step 1: Exact output selection and copy

1. Measure `char-width` from a long run of characters: the `preferred-width` of 1,000
   `M` characters divided by 1,000. The rounding error is then at most 0.001 px per
   character.
2. Add the start column to `Span` (filled in `convert::output_row`) and place each
   span at `side-padding + column * char-width` instead of in a `HorizontalLayout`, so
   color changes do not accumulate rounding.
3. Keep using the single `char-width` for hit testing, highlight, and content width.
4. Wide characters (CJK, emoji) stay a known limitation as in §5.3, but a span after
   them now starts at its own column.
5. Tests, offscreen, for the Full view and the popup view:
   - 200 drawn characters and `200 * char-width` differ by less than 1 px, for regular
     and bold text and at scale factors 1.0, 1.25, and 1.5;
   - on a line with a bold colored span followed by plain text, dragging over the
     drawn bounds of a known substring copies exactly that substring, both near the
     start and beyond column 150;
   - the highlight bounds match the drawn bounds within 1 px.
   The tests must fail against the old measurement.

Commit: `Fix output selection drifting from the drawn text`

### Step 2: Rendering mode

1. **Model:** `Renderer { Hardware, Software }` in `Settings` and `GlobalSettings`,
   default Hardware, JSON field `renderer`. Older settings load unchanged.
2. **Choice at startup**, as a pure function with unit tests, in this order:
   `--renderer`, failed-start marker, saved preference. An invalid value is logged and
   ignored.
3. **Failed-start marker:** before showing the first window with Hardware, write a
   marker in the runtime `meta` folder. Remove it after the first rendered frame
   (`set_rendering_notifier`, `AfterRendering`) and on a normal exit. A marker found at
   startup selects Software for that session, is removed, and a message explains it
   and points to the setting. Isolated and standard instances use their own marker.
   An error creating the window must end the process with the marker in place. Do not
   ignore the result of the first `show()`.
4. **Settings → Appearance → Interface:** *Rendering* with Hardware / Software and a
   hint: "Use Software when windows look wrong or stay blank. Takes effect after a
   restart." When the session uses another mode than the saved one, the hint says so.
5. **Tray:** the *Software rendering* check item shows the saved preference.
6. **Restart:** extract the restart part of `install_update` (save window state, stop
   runs, start with `--updated`, release the tray and the pipe) and use it for both
   cases. Replace the `exit_for_update` flag with the reason for the dialog. A change
   from Settings uses the existing dialog. A change from the tray uses a native
   Windows message box outside the UI thread, because Slint windows may be unreadable.
   *Later* keeps the saved choice. If the new process cannot start, RunBay stays open
   and reports it.
   `--renderer` is dropped when restarting for a changed preference and kept when
   restarting for an update. It never appears in the copied MCP setup or in client
   registrations, which also use `restart_args`.
7. **MCP:** add `renderer` to `get_settings`, `update_settings`, the catalog, and the
   help text. Say that a change applies after a restart. Follow the MCP compatibility
   guards in `CLAUDE.md`.

Commit: `Add hardware and software rendering modes`

### Step 3: Software mode appearance

1. Expose the active mode to the UI as one theme property, set on every window.
2. In Software, the busy icon changes opacity between 0.35 and 1 over about 1.2 s,
   updated at most 10 times per second and only while it is visible and busy.
3. In Software, the open dropdown arrow uses an `expand_less` Material Symbol, and
   surfaces that rely on a shadow get a 1 px `outline-variant` border.
4. Check the transparent Icon window and popup in Software. If their corners are drawn
   opaque, shape them with a rounded window region (`SetWindowRgn`) and update it on
   size and DPI changes. Square corners on the clipped console surface are accepted.
5. Hardware looks and behaves as before.
6. Offscreen tests cover the pulse, the arrow, and that neither animates while idle.

Commit: `Adapt busy icons and surfaces to software rendering`

### Step 4: Measurement tool and baseline

1. Add `scripts/measure-memory.cmd` and `scripts/measure-memory/measure-memory.ps1`.
   Parameters: executable, output folder (default
   `../.artefacts/RunBay/memory`), repetitions (default 3).
2. Use a release build and a disposable `--data-dir` with placeholder apps only. Never
   touch the installed instance. Stop only processes the script started.
3. Add a development option `--no-activate`: windows open without activation
   (`with_winit_window_attributes_hook`, and no `bring_to_front`).
4. Scenarios, each with both renderers:
   Full without output; Full with 10,000 mixed-color lines displayed; Compact; Icon;
   hidden to the tray from Full; Full after switching through every mode; and 10 apps
   with 5 finished runs of 10,000 lines.
5. Record the median working set, private bytes, CPU time over 10 s idle, time until
   the window exists, and the loaded graphics driver modules. Print progress and write
   a JSON and a Markdown report.
6. Add the baseline table to §7 of this plan.

Commit: `Add a memory measurement script and baseline`

## 5. Stage 2 — memory optimization

After each step, run the checks in §6, measure again, add a row to §7, and commit. If a
step makes memory use worse or does not help, revert it and record the result.

### Step 5: Release windows that are not on screen

1. Set `SLINT_DESTROY_WINDOW_ON_HIDE` at the start of `main`, before any thread
   starts. Remove it from the environment of every process RunBay starts (runs, shell
   helpers, agent CLIs, the external editor), so Slint applications launched from
   RunBay are not affected.
2. Every path to the tray or another mode must end in Slint's `hide()`.
3. Move work that needs the window handle after `show()` (always on top, tool window,
   taskbar button, custom caption, maximized state, bring to front) to
   `native::on_created`, or repeat it there. A pending "bring to front" must survive
   until the window exists.
4. Remove the closed window's entry from the `chrome` state map.
5. Position, size, maximized state, an unsaved editor draft, scroll position, output
   selection, theme, and profile state must survive hide and show. Restore what Slint
   does not keep.
6. Native regression test: after `hide()` no native window exists; after `show()` a new
   one exists with its setup applied. This also detects a Slint update that drops the
   variable.

Commit: `Release native windows while they are hidden`

### Step 6: Create Compact and Icon windows on first use

1. `ModeWindows` creates Compact, Icon, and the Icon popup on first use. Full is still
   created at startup, because it owns the editor, Settings, and dialogs.
2. Creation binds callbacks and then pushes the complete current state (apps, output,
   agents, badges, theme, profiles, settings, clock). Use one function per window for
   this, so later changes have a single place.
3. Updates to a window that does not exist are skipped. They must not create it.
4. Tests: start in each mode, switch in every order, and compare the state of a window
   created late with one created early.

Commit: `Create Compact and Icon windows on first use`

### Step 7: Compact output storage

1. Replace the `VecDeque<OutputLine>` in `OutputBuffer` with blocks of up to 256 lines:
   one text buffer, line ends, and the stderr flags. Drop whole blocks from the front
   and skip the remaining lines by offset, so the line limit stays exact. Release
   spare capacity when a run finishes.
2. Keep the public `Run` methods and their results: absolute indices, `lines_from`,
   `tail`, `range`, and the original ANSI text.
3. Tests compare old and new behavior for trimming across blocks, offsets beyond both
   ends, empty and very long lines, Unicode, and a changed line limit.

Commit: `Store run output in compact blocks`

### Step 8: Build output rows only when displayed

1. Replace the `VecModel<OutputRow>` of the Full view and the popup with a `Model` that
   stores the compact text plus the ANSI state at the start of each line, and creates
   spans when a row is requested.
2. Remove `Selection.lines`. The selection reads plain text through the model.
3. Appending, trimming, and selecting notify only the affected rows. The widest line is
   tracked while appending instead of by scanning all rows.
4. Console theme switching, auto-scroll, selection while lines are trimmed, Copy all,
   and opening logs from disk behave as before. The tests of step 1 still pass.

Commit: `Build output rows on demand`

### Step 9: Result and targets

1. Measure all scenarios again. Compare them with the targets in §2.
2. If Software misses a target, use the measurements to find the largest remaining
   cause and fix it when the change stays within this plan (for example the image
   cache or icon sizes). Otherwise record the value, the cause, and the options, add an
   idea note, and continue. Do not change the Software targets.
3. Set the Hardware targets to the final values plus 10%, rounded up to a whole MB.
4. Reopening a hidden window should take less than 300 ms. Record the measured value.

Commit: `Record memory results and targets`

## 6. Checks and documentation for every step

- Run builds and checks through the RunBay actions: *Check (fmt, clippy, test)*,
  *Offscreen GUI checks*, *Offscreen navigation regression*, and *Build Windows x64 for
  verification*. Add a *Measure memory* action for step 4. Fix actions that hide their
  output before using them.
- Step 2 changes MCP schemas: run the complete `tests/mcp.rs` and *Check Claude Code
  MCP*, and report the results for both lifecycles. Test that a bridge reconnects after
  the renderer restart.
- GUI checks stay offscreen, except the measurement windows and the native window tests.
- Update the specification in the same commit as the behavior: §5.3 (measurement and
  span placement), §6 (window creation and release), §8 and the settings table, §9
  (tray item), §10 (`--renderer`, `--no-activate`), §11 (targets per renderer), §12
  (software appearance), §15.3 (`renderer`). Update the README for the new setting and
  `--renderer software` as the way out of a blank window.
- Update the release note candidate in the same commit: the copy fix under `## Fixes`,
  rendering mode and lower memory use under `## New features`, and `## Summary`.
- Repository content is in English and has no machine paths or private data.

## 7. Measurements

Filled in during execution. One table per renderer, in MB, working set / private bytes.

### Hardware

| Scenario | Baseline | Step 5 | Step 6 | Step 7 | Step 8 | Target |
| --- | --- | --- | --- | --- | --- | --- |
| Full without output | 172.9 / 371.3 | 170.9 / 358.3 | 114.2 / 227 | 114.3 / 227.3 | 114.1 / 227 | 126 |
| Full with 10,000 lines | 167.1 / 342.5 | 164.9 / 342.4 | 111.8 / 213.4 | 111.9 / 213.5 | 105.9 / 207.5 | 117 |
| Compact | 167.3 / 361.5 | 167.4 / 355 | 136.6 / 276.8 | 136.3 / 276.4 | 136.4 / 276.3 | 151 |
| Icon | 164.1 / 360.1 | 164.3 / 349.6 | 132.5 / 270.8 | 132.5 / 270.8 | 132.5 / 270.7 | 146 |
| Hidden to the tray | 172.8 / 371.3 | 152.6 / 315.2 | 68 / 159.4 | 67.8 / 159.2 | 67.7 / 158.1 | 75 |
| Full after all modes | 143.8 / 336.8 | 131.7 / 247.2 | 119.5 / 231.9 | 117.7 / 229.8 | 117.9 / 230.9 | 130 |
| 10 apps x 5 finished runs | 225.5 / 387.3 | 226 / 387.5 | 180.8 / 268.3 | 163.2 / 242.4 | 156.5 / 234.9 | 173 |

### Software

| Scenario | Baseline | Step 5 | Step 6 | Step 7 | Step 8 | Target |
| --- | --- | --- | --- | --- | --- | --- |
| Full without output | 30 / 8.7 | 29.8 / 8.6 | 28.9 / 8.3 | 28.9 / 8.3 | 28.9 / 8.3 | - |
| Full with 10,000 lines | 46.9 / 21.6 | 46.3 / 21 | 45.7 / 21.1 | 45.2 / 20.4 | 38.9 / 13.7 | < 60 |
| Compact | 27.2 / 5.9 | 27.1 / 5.8 | 26.8 / 5.8 | 26.8 / 5.9 | 26.9 / 5.8 | < 30 |
| Icon | 26 / 5.2 | 26 / 5.2 | 25.1 / 5 | 25.1 / 4.9 | 25.2 / 5 | < 30 |
| Hidden to the tray | 30.1 / 8.8 | 26.8 / 5.4 | 25.9 / 5.3 | 25.9 / 5.2 | 25.9 / 5.3 | - |
| Full after all modes | 31.5 / 10 | 31.3 / 9.1 | 31.1 / 8.9 | 31.2 / 9 | 31.3 / 9 | - |
| 10 apps x 5 finished runs | 114.4 / 97.7 | 114.3 / 97.3 | 116.6 / 101.1 | 95.2 / 70.1 | 88.6 / 63.5 | - |

## 8. Risks and fallbacks

| Problem | Fallback |
| --- | --- |
| Releasing windows on hide flickers, loses state, or breaks window snapping | Use it only for Compact, Icon, and the popup; keep the Full window and record the cost |
| A popup that opens often becomes slow | Release the Icon popup only when leaving Icon mode |
| `AfterRendering` is not reported reliably | Remove the marker 5 s after the first window exists |
| A failed-start marker is left by a power loss or a killed process | Accepted: one session in Software, then Hardware again |
| The measured text width differs between renderers | Measure per window at run time, as in step 1; never hard-code a width |
| A custom output model breaks `ListView` behavior | Keep `VecModel`, but store rows without spans and without the second text copy |
| A step cannot be completed | Leave the last green commit, finish independent steps, and report the blocker |

## 9. Done when

- The copied text equals the highlighted text in Full, Compact, and Icon output.
- Both rendering modes work in every display mode, can be changed from Settings, the
  tray, and the command line, and a failed hardware start recovers by itself.
- §7 is complete, Software meets its targets or the deviation is documented, and the
  Hardware targets are recorded.
- All checks pass, the specification, README, and release note candidate are current,
  and every step is committed on `work-bench`.
- An execution report is added to this file: commits, check results, measurements,
  choices made where the plan was silent, and a short visual checklist for the user.
  The file is then moved to `plan/executed/` and its links are updated.

## 10. Execution report (2026-12-16)

All steps are done and committed on `work-bench`; nothing was pushed. Step 0 needed no
commit.

| Step | Commit |
| --- | --- |
| 1 | `Fix output selection drifting from the drawn text` |
| 2 | `Add hardware and software rendering modes` |
| 3 | `Adapt busy icons and surfaces to software rendering` |
| 4 | `Add a memory measurement script and baseline` |
| 5 | `Release native windows while they are hidden` |
| 6 | `Create Compact and Icon windows on first use` |
| 7 | `Store run output in compact blocks` |
| 8 | `Build output rows on demand` |
| 9 | `Record memory results and targets` |

### Result

- Software meets its targets: 25.2 MB in Icon, 26.9 MB in Compact, and 38.9 MB in Full
  with 10,000 lines. It also met them at the baseline, so the choice of renderer is
  what brings RunBay below 30 MB; the later steps lower the output, finished runs, and
  tray values.
- Hardware uses 132.5 MB in Icon, 136.4 MB in Compact, and 105.9 MB in Full with 10,000
  lines. Most of it belongs to the OpenGL driver. The tray value fell from 172.8 to
  67.7 MB. The Hardware targets in §7 are the final values plus 10%, for the measured
  GPU and driver; other drivers can differ.
- The largest remaining part that grows with use is the text of finished runs: 50 runs
  with 10,000 lines each take 88.6 MB with Software, down from 114.4 MB.
- A hidden window opens again after 127 ms with Hardware and 34 ms with Software,
  including the start of the second process that asks for it. The goal was 300 ms.
- Idle CPU time is 0 ms in every scenario.
- The values are medians of three repetitions. Tests ran at the same time as parts of
  the measurements of steps 5 to 7, so their startup times are less exact. No tests
  ran during the measured part of step 8.

### Checks

- `20261216-110502-full-check-for-step-8-b40f`: formatting, Clippy, and all tests pass on
  the final code, including the complete `tests/mcp.rs`.
- `20261216-111632-gui-check-9477` and `20261216-112050-navigation-check-814e`: the
  offscreen GUI and navigation checks pass. `20261216-113924-verify-build-0e09` passes.
- MCP, clients with the `initialize` handshake (as Codex): the tests pass. Codex itself
  was not run, because its command was not available.
- MCP, clients without `initialize` (as Claude Code): the tests pass. The live Claude
  Code smoke check is **not verified**. Claude Code registered the server but did not
  check it, because the disposable project folder is not trusted; see the
  [idea note](../../doc/ideas/mcp-smoke-folder-trust.md).

### Choices where the plan was silent, and deviations

- Step 1 found a second cause: the list and the pointer area had different origins, so
  text was drawn 4 px further left than it was hit-tested. The Icon popup is covered
  through the output card that it shares with Compact.
- `--no-activate` was committed with step 3 instead of step 4. `--visit-modes` is an
  additional development option for the scenario *Full after all modes*.
- Slint's variable that destroys hidden windows is set only while a window is being
  hidden, not for the whole process. Started programs also have it removed.
- RunBay removes its title bar hook before a native window is destroyed, because the
  accessibility adapter otherwise keeps the hook from noticing it.
- The commit of step 5 first contained only the measurements. It was rebuilt with its
  code, passed all checks on its own (`20261216-103659-check-the-step-5-commit-db6c`),
  and replaced the incomplete local commit before anything was pushed.
- An escape sequence that is cut off by the end of a line is now dropped. Before, it
  could swallow the start of the next line on screen. Logs and copied text already
  worked per line.
- The popup's horizontal scroll range now follows the longest line since the run was
  opened, as in Full, instead of the longest line still in memory.
- A test of step 8 compares the drawn list with one of prepared rows. It found that the
  scroll position differed when all lines were replaced while scrolled up; rows are now
  added before old ones are removed, which keeps the earlier behavior.

### Visual checklist for the user

- Full, Compact, and Icon look right with Hardware and with Software, in Light and Dark.
- Settings > Appearance > Rendering and the tray item offer the restart, name running
  actions and connected agents, and *Later* keeps the session as it is.
- With Software, the busy icon fades, and menus and dialogs have an outline.
- Close Full and Compact to the tray and open them again, also maximized, on a second
  monitor, and with unsaved editor input.
- Switch between Full, Compact, and Icon several times; open and close the Icon popup.
- Drag over colored and long output lines and paste: the text equals the highlight.
- Scroll up in a running action with more than 10,000 lines of output.
