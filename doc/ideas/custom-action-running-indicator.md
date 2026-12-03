# Running indicators for persistent custom actions

- Date: 2026-11-04.
- Status: planned.

## Observed behavior

A standard Run action shows a steady application-running indicator while a
custom action shows a working spinner for the whole lifetime of its process.
Users can interpret that spinner as waiting for startup to finish even when
the application is already ready.

Source inspection confirms that `RunInfo::is_busy()` returns true for every
active phase except `ActionKind::Run`. The status badge uses this flag to
choose between the running lamp and rotating working icon.

## Decisions and open questions

The current indicator comes from the action role. On 2026-12-03, the user
approved a per-action option for persistent Custom actions to show the same
steady running indicator as the standard Run action. Regular Custom actions
keep the busy spinner.

2026-12-03 verification: the runner regression in RunBay
`20261203-090804-check-1bc0` checks both Custom indicator choices while the
run is active and after it stops.

## Plan

2026-12-03: The user added this issue to the
[focus plan](../../plan/executed/action-groups-single-use-and-agent-connection.md#8-reported-issues-in-scope).
