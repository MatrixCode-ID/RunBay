# Action input

- Date: 2026-10-27
- Status: discussion
- Resulting plan: none

## Context and verified behavior

A user asked whether an action can accept answers to prompts in a publish
script, including build confirmation, a version tag, release notes, and push
confirmation. A batch wrapper also pauses at the end.

The current runner launches processes with `stdin(Stdio::null())` in
`src/runner/manager.rs`. Interactive process input is explicitly outside the
current scope in `doc/specification.md`. Existing console output therefore
does not provide a way to answer `Read-Host` or batch pause prompts.

## Options under discussion

- Collect values in a separate script-owned dialog before publishing; this
  can be integrated into an action without changing the output console.
- Add action parameters collected by RunBay before execution, then pass them
  to a noninteractive script.
- Add live process input in RunBay for interactive scripts. This needs runner,
  UI, process-lifecycle, and specification changes.

## Decisions and open questions

- 2026-10-27: Investigation only; no publishing action or product behavior
  change has been requested or implemented.
- Decide whether values should be entered before the action starts or through
  live prompts while it runs.
- Decide whether a script-owned dialog is sufficient or RunBay should provide
  a reusable input feature.

## Script-owned dialog proposal (2026-10-27)

The user asked how the dialog option would work. Proposed interaction:

1. Clicking a publish action opens a small Windows dialog owned by its
   PowerShell script.
2. Show the latest registry tag as read-only information when available.
3. Collect a required version tag and required multiline release notes.
4. Offer a build-image checkbox, enabled by default, and a push-to-registry
   checkbox, disabled by default. Reject a push selection without building
   unless a separate existing-image workflow is explicitly agreed.
5. Start validates the fields and runs the selected steps, with output and
   status continuing in RunBay. Cancel or closing the dialog ends the action
   before build or push begins.

The script would collect values before the build, replacing console prompts
and the final batch pause. This is a proposed action integration, not a native
RunBay parameter dialog. Implementation has not started.

## Integration outcome (2026-10-27)

The user subsequently requested the script-owned dialog integration. A private
app configuration now contains a Publish action with a Windows Forms dialog
hosted by PowerShell STA. It collects the tag and multiline notes, defaults
build on and push off, and uses the existing publish profile, module list, and
Dockerfile. Cancelling occurs before build/push. Native exit codes are checked,
and success is logged after both pushes succeed. No RunBay product code or
native parameter/input capability changed. A console regression suite passed
40 checks with fake publishing commands; no image was uploaded by the tests.
The actual action also opened its dialog and completed cancellation with exit
code zero before running any build or push.

The reusable RunBay input feature remains under discussion. The concrete
script-owned integration was implemented directly at the user's request; no
RunBay feature plan was needed.
