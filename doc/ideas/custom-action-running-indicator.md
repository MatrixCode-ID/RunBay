# Running indicators for persistent custom actions

- Date: 2026-11-04.
- Status: discussion.

## Observed behavior

A standard Run action shows a steady application-running indicator while a
custom action shows a working spinner for the whole lifetime of its process.
Users can interpret that spinner as waiting for startup to finish even when
the application is already ready.

Source inspection confirms that `RunInfo::is_busy()` returns true for every
active phase except `ActionKind::Run`. The status badge uses this flag to
choose between the running lamp and rotating working icon.

## Decisions and open questions

The distinction is in the action role, not a difference in how PowerShell
waits for the launched process. No runner or action behavior has been changed
for this finding. Whether persistent custom actions should have a configurable
running indicator remains undecided.

## Plan

None. This note records the finding only.
