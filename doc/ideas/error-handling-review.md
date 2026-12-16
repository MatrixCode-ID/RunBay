# Error handling review

- **Date:** 2026-12-16
- **Status:** discussion

## Context

Milestone M6 of the [v1 plan](../../plan/executed/runbay-v1.md) included a review
of error handling: corrupted data, missing working directory, missing PowerShell,
pipe failures, and update failures should give clear messages and never crash. No
full review was recorded before the plan was closed. One case was found in use and
fixed separately: [a startup panic with an invalid app definition](errored-app-startup-panic.md).

The real update from one published release to the next was also never recorded as
tested; only an update from a local server was.

## Decisions so far

- 2026-12-16 (user): close the v1 plan; this review continues here.

## Open questions

- Should the review cover only the cases listed in the v1 plan, or also later
  features such as profiles and MCP reconnection?
- Which cases should get automated tests, and which are checked once by hand?
- Should a real update between two published releases be part of this review?
