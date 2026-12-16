# Memory footprint

- **Date:** 2026-10-24
- **Status:** planned — [plan/executed/memory-footprint.md](../../plan/executed/memory-footprint.md)

## Context

The specification (§11) targets < 30 MB working set idle in Icon/Compact mode and
< 60 MB in Full mode with 10,000 output lines. A first measurement of the v1 release
build (2026-10-24, femtovg renderer, Full mode, one app, idle) gave a working set of
**171.6 MB**. Startup (process start until the window exists) was 383 ms cold and
about 30 ms warm; idle CPU was 0 ms over 10 s, so the CPU target is met.

## Decisions so far

- 2026-10-24 (user): no memory optimization during the v1 plan execution; it is
  handled by its own plan.
- 2026-12-16 (user): Hardware (femtovg) stays the default and Software is an option
  users can choose when the GPU causes problems, from Settings, the tray menu, or
  `--renderer`. A failed Hardware start uses Software for the next session.
- 2026-12-16 (user): the 30/60 MB targets count the working set and apply to
  Software. Hardware gets its own targets: the final measured values plus 10%.
- 2026-12-16 (user): windows are created on first use and their resources are
  released while hidden. Five finished runs per app stay in memory, stored compactly.
- 2026-12-16 (user): measurements are taken only while the plan is executed.

## Suspected causes (not verified)

- The OpenGL driver loaded for femtovg (GPU drivers map large DLLs and buffers).
- Four Slint windows created at startup (Full, Compact, Icon, Icon popup).
- The tokio runtime and rustls are linked in but only used by `--mcp` and update
  checks; they should not cost memory in the GUI unless initialized.

## Open questions

None. The plan holds the final decisions.

## Execution

- 2026-12-16: The plan was executed. Software meets its targets, and the Hardware
  targets are recorded in the specification (§11). The plan holds the measurements.
