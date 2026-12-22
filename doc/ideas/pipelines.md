# Pipelines (chained runs)

- **Date:** 2026-12-22
- **Status:** planned — implemented 2026-12-22
- **Plan:** [pipelines](../../plan/executed/pipelines.md)

## Context

An agent that needs several things done in order (build, then test, then a
one-off check) has to call `run_action` / `run_once` once per step, wait, inspect
the result, and call again. Each step is a separate run and a separate
confirmation in *Ask first*. The only built-in chain is Build + Run (§4.1), whose
two steps are fixed.

## Proposal (from the user, 2026-12-22)

An agent can decide to run a chain of steps as one pipeline, and the chain can mix
saved actions with temporary (single-use) scripts.

## Decisions so far

All decisions below were made by the user on 2026-12-22 unless marked otherwise.

- **Naming:** the feature is called **Pipeline**: action kind `pipeline`, MCP tool
  `run_pipeline`, UI label "Pipeline".
- **Record:** a pipeline run is **one combined run** with one log, like Build + Run
  today, not one run per step.
- **Apps:** steps may target **other apps**. The pipeline names an owner app; the
  combined run and its log are stored in the owner app's history.
- **Failure:** by default the pipeline stops at the first failing step and skips
  the rest. A step can be marked `continue_on_error` (the pipeline goes on) or
  `always` (runs even after an earlier failure, for cleanup).
- **Shape:** sequential stages plus **parallel groups**. Background steps (start a
  server, do not wait) were considered and are not part of the first version.
- **Parallel output:** written live in arrival order; each line carries its step
  label.
- **Parallel failure:** configurable per group with `fail_fast`; by default the
  other steps of the group finish.
- **Saved pipelines:** besides the ad-hoc MCP call, a pipeline can be **saved as an
  action** with a card button, runnable by the user and by agents.
- **Editor:** the GUI editor can fully edit a saved pipeline (add, remove, reorder,
  group, choose app/action or write an inline script, per-step options).
- **Step kinds:** a reference to an action (including Build + Run) or an inline
  script stored with the pipeline. A pipeline cannot call another pipeline.
- **`whenRunning`:** checked for every involved app before the first step starts;
  the agent's `if_running` answer applies to all of them. Nothing starts when one
  app refuses.
- **GUI:** a dedicated pipeline panel (step list with status and parallel groups)
  next to the output of the pipeline run, also when opened from Action History.
- **Per-step options in the first version:** `continue_on_error`, `always`,
  timeout, env / working directory override, a shared pipeline folder, and
  pipeline information variables.
- **Derived by the agent (2026-12-22), consistent with the answers above:** the
  ad-hoc pipeline reuses the single-use mechanism (hidden, removed after the run,
  kept in the single-use history pool); one confirmation covers a whole pipeline
  in *Ask first*; a pipeline run counts as an active run of every app it
  involves. The full list is in the plan (§3.2).

## Open questions

- None blocking. Background steps and nested pipelines can be raised again as
  follow-up ideas.
