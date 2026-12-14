# Fresh environment for runs

- **Date:** 2026-12-14
- **Status:** discussion

## Context

A run inherits the environment block of the RunBay process (§5.1: "The working
directory and environment are merged from app + action"). That block is fixed
when the RunBay process starts. When a tool is installed afterwards and adds
itself to `PATH` (for example rustup adding `%USERPROFILE%\.cargo\bin`, or a new
.NET SDK), no run sees it until RunBay is started again from a process that
already has the new environment.

Observed on 2026-12-14 on a freshly installed machine:

1. rustup was installed while RunBay and an agent session were running. The
   installer updated the user `PATH` in the registry.
2. A run could not find `cargo`.
3. The user restarted the RunBay window. The new host process was started by
   the `RunBay.exe --mcp` bridge, which the agent client had launched before the
   install. The host inherited the bridge's old environment, so runs still could
   not find `cargo`.
4. Restarting RunBay is not enough in that case: the agent client also has to be
   restarted, or RunBay has to be started from a process with a current
   environment (for example the Start menu).

The cause is hard to see from the RunBay window, because the user restarted it
and expects a fresh environment.

## Proposal

Build each run's environment from the current system state instead of only from
the RunBay process:

- Read `PATH` from the registry when a run starts: the machine value
  (`HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment`) followed
  by the user value (`HKCU\Environment`), with `REG_EXPAND_SZ` entries expanded,
  which is the order Windows uses for a new logon.
- Possibly do the same for other machine and user variables, or use
  `CreateEnvironmentBlock` for the current user token to get the full fresh
  block that Explorer would give a new process.
- Then merge the app and action environment on top, as today, and add the
  `RUNBAY_*` variables.

## Open questions

- Only `PATH`, or the whole fresh block? A full block would also pick up new
  variables such as `CARGO_HOME` or `JAVA_HOME`, but it would drop variables
  that exist only in the RunBay process (for example set by the launcher or the
  agent client). Are any of those needed by runs?
- How to combine: replace the inherited `PATH`, or append registry entries that
  are missing from it (keeping any process-only entries)?
- Should this be the default, or a setting (global or per app)? Opt-out may be
  needed when a user deliberately starts RunBay with a custom environment.
- Should the host also be started with a fresh environment when the MCP bridge
  starts it, so the problem also disappears for anything else the host does?
- Alternatively, listen for `WM_SETTINGCHANGE` ("Environment") and refresh a
  cached block only when Windows reports a change, instead of reading the
  registry for every run.
- Should the Run details (or Settings) show which `PATH` a run used, so a stale
  environment is visible without opening a shell?
