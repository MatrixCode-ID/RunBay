# Runs kept active by lingering background processes

- **Date:** 2026-10-24
- **Status:** discussion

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

- None yet.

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
emulator process remains alive. A general runner setting remains undecided.

Validation of the app-side integration confirmed that a plain Shell.Application
ShellExecute call can still launch inside the action's job. Calling ShellExecute
on the application obtained from the desktop folder's automation object launches
outside it. The same emulator and guest process IDs survived Stop. The device
bridge may take a moment to reconnect after its server restarts; the integration
must wait for an existing emulator instead of trying to boot a second instance.

## Open questions

- Should leftover processes be terminated or detached when a build run ends?
- Is a per-action option needed, or is a kind-based default enough?
