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

- None yet.

## Open questions

- Should leftover processes be terminated or detached when a build run ends?
- Is a per-action option needed, or is a kind-based default enough?
