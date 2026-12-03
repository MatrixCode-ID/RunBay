# Runs kept active by lingering background processes

- **Date:** 2026-10-24
- **Status:** planned

## Context

A run ends when every process in its job object has exited (specification §5,
"run lasts while started process lives"). This is what makes Run actions that start
a GUI app or a server stay active.

During a Rust release build, the MSVC linker started `VCTIP.EXE` (Visual C++
telemetry). The build script printed its result and exited with code 0, but
`VCTIP.EXE` stayed alive inside the job for more than ten minutes, so RunBay kept
showing the build as running. Stopping `VCTIP.EXE` let the run finish as success.

The RunBay app's own actions now stop `VCTIP.EXE` instances they started, but any
user's build action that links with MSVC can hit the same problem.

### Second case: .NET compiler server (2026-10-26)

A Custom test action ran `dotnet test` on a solution. The build failed and the
script printed `Build failed with exit code: 1.`, but the run stayed `running` for
about 14 minutes. The build had started the Roslyn compiler server
(`VBCSCompiler.exe`, with its `conhost.exe`) as a new process, which stays alive
for reuse after the build. Later runs of the same action finished normally because
they reused the already running server instead of starting it inside their job.
Stopping the run ended the whole tree, including the compiler server.

A script can avoid this with `-p:UseSharedCompilation=false` or by running
`dotnet build-server shutdown` before it exits, but users will not expect a test
or build action to hang on a helper the SDK starts on its own. This supports a
built-in rule for compiler servers (`VBCSCompiler.exe`, MSBuild node reuse) in
Build and Custom runs.

## Possible directions

- For Build and Custom actions, end the run when the script process exits and
  leave (or terminate) remaining job processes; keep the current rule for Run
  actions, whose purpose is to keep processes alive.
- A per-action option: "Finish when the script exits" versus "Finish when all
  started processes exit".
- A built-in ignore list of known background helpers (`VCTIP.EXE`,
  `mspdbsrv.exe`, `vctip`, compiler servers) that do not keep a run active.
- Show which processes are still alive after the script exited (tooltip or output
  line), so users understand why a run has not finished.

## Decisions so far

- 2026-12-03: The user decided that run completion behavior is configurable per
  action. Offer three policies: wait for all children, finish when the script
  exits and terminate the remaining children, or finish when the script exits
  and let the remaining children keep running. Waiting for all children stays
  the default for actions without a saved policy.

2026-12-03 verification: RunBay `20261203-090804-check-1bc0` verified all
three policies with a real PowerShell helper, including exit status, Stop,
retained child ownership, and a separately launched helper.

## Reusable emulators and Stop (2026-10-26)

A mobile client action started an Android emulator with Start-Process. Because
the emulator inherited the action's job, stopping the client action also closed
the emulator. This matches the current ownership contract rather than a failure
of Stop. The user requested that the reusable emulator survive stopping the
client action.

The integration will launch that auxiliary emulator through the interactive
desktop shell and reuse it over the device bridge. The emulator is then owned
outside the client action's job. Build and client process trees remain managed;
no change to the runner's job limits or default Stop behavior is required.
Integration validation must stop the client action and check that the same
emulator process remains alive. This validation preceded the general per-action
policy decision recorded above.

Validation of the app-side integration confirmed that a plain Shell.Application
ShellExecute call can still launch inside the action's job. Calling ShellExecute
on the application obtained from the desktop folder's automation object launches
outside it. The same emulator and guest process IDs survived Stop. The device
bridge may take a moment to reconnect after its server restarts; the integration
must wait for an existing emulator instead of trying to boot a second instance.

## Plan

2026-12-03: The user added this issue to the
[focus plan](../../plan/executed/action-groups-single-use-and-agent-connection.md#8-reported-issues-in-scope).
