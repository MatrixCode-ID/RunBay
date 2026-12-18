# Stop leaves a nested RunBay instance running

- **Date:** 2026-12-18
- **Status:** planned (fixed directly on user request, 2026-12-18)

## Context

A custom action started a debug build of RunBay with `--data-dir <folder>` through
`System.Diagnostics.Process.Start` (`UseShellExecute = false`) and then waited for it
with `WaitForExit`. Stopping that run (Stop in the UI and the MCP `stop_run` tool)
marked the run as stopped, but the nested `runbay.exe` stayed alive with its window
open. It was observed twice on 2026-12-18 and the process had to be ended by hand.

Findings on 2026-12-18:

- The nested `runbay.exe` was a direct child of the action's shell, and
  `IsProcessInJob` reported that it was in no job. The shell itself and the main
  RunBay process were in a job.
- The shell was the Microsoft Store (MSIX-packaged) PowerShell 7 from
  `C:\Program Files\WindowsApps\Microsoft.PowerShell_...`. A probe action started
  `ping.exe` from it with both `Process.Start` and `Start-Process`; both children
  were outside any job. So the cause is not specific to RunBay: every process
  started by the packaged PowerShell leaves the run's job, and neither Stop nor
  "run lasts while started process lives" sees it.
- Likely mechanism: Windows starts child processes of a packaged desktop app
  outside the job of the packaged process (desktop app breakaway), unless the
  shell is started with a desktop app policy that keeps its process tree
  (`PROC_THREAD_ATTRIBUTE_DESKTOP_APP_POLICY`).
- Verified on 2026-12-18 with a probe that created the shell itself (suspended,
  assigned to a fresh job, then resumed) and checked `IsProcessInJob` for `ping.exe`
  started through `Start-Process` and `Process.Start`:
  - Store PowerShell, no attribute: children outside the job.
  - Store PowerShell, policy `ENABLE_PROCESS_TREE` (1): children outside the job.
  - Store PowerShell, policy `DISABLE_PROCESS_TREE` (2): children in the job.
  - Windows PowerShell 5.1 (not packaged): children in the job with every setting.
- The same issue affected the `wait` policy: a run whose script only started a
  program through the Store PowerShell ended while that program still ran.

## Decisions

- 2026-12-18: The shell is started with `CreateProcessW` and a
  `STARTUPINFOEX` attribute list instead of `std::process::Command`, because
  `CommandExt::raw_attribute` is not stable in Rust. The list sets
  `PROC_THREAD_ATTRIBUTE_DESKTOP_APP_POLICY` to
  `PROCESS_CREATION_DESKTOP_APP_BREAKAWAY_DISABLE_PROCESS_TREE` and restricts
  inheritance to the three standard handles (`PROC_THREAD_ATTRIBUTE_HANDLE_LIST`).
  Reason: it is the only setting that kept children in the job, and it does not
  change behavior for non-packaged shells. When Windows rejects the policy
  attribute (older versions), the shell still starts without it.
- 2026-12-18: The shell is created suspended and assigned to the job before it
  resumes, which also closes the short window in which a fast script could start
  a process before the old post-spawn assignment.
- 2026-12-18: No Settings warning or preference for a non-packaged PowerShell is
  needed, since the Store PowerShell now behaves like the others.
- 2026-12-18: Regression tests in `tests/runner.rs` cover Windows PowerShell
  (always) and the Store PowerShell (skipped when `pwsh.exe` does not resolve to
  it).

## Open questions

None. A Store PowerShell started by the Store PowerShell stayed in the job even
before the fix (`child_process_policy_preserves_script_exit_and_active_stop`).
