# Startup panic when an app definition fails to load

- Date: 2026-12-02.
- Status: planned.

## Observed behavior

RunBay 1.0.0-alpha.8 exited immediately on start with exit code 101. Stderr
showed a panic in the standard library sort:

```
panicked at library\core\src\slice\sort\shared\smallsort.rs:854:5:
user-provided comparison function does not correctly implement a total order
```

The trigger was one `apps/<id>/app.json` in a data folder kept under Git that
had become invalid JSON after a bad merge in that repository (not written by
RunBay; `write_json` always writes atomically from serde output).

Source inspection: `Store::load_apps` (`src/data/store.rs`) sorts with a
comparator that orders two loaded apps by `order` then lowercase name, but
falls back to comparing ids whenever either side is `LoadedApp::Errored`. Mixing
the two rules is not transitive (e.g. A(order 1, id `z`) < B(order 2, id `a`)
by order, B < E(id `m`) by id, E < A by id), and Rust 1.81+ sort detects the
cycle and panics. A single errored app among several valid ones is enough to
crash the whole UI instead of showing an errored card as intended.

## Decisions and open questions

- 2026-12-03: The user decided that valid apps sharing an `order` are sorted
  by name and RunBay persists distinct `order` values in that sequence.
  Apply the repair within the affected group, where users can later change the
  saved sequence using the existing manual reorder controls.

- 2026-12-03: The user approved putting errored cards below valid cards. Use a
  total key with valid apps first by `(order, lowercase name, id)` and errored
  apps after them by ID. Cover invalid and valid definitions in the same store
  in the regression test.

- 2026-12-03: Log other recoverable startup errors and continue when the
  affected operation can safely be skipped.

2026-12-03 verification: RunBay `20261203-090804-check-1bc0` started with
two corrupt definitions, repaired and saved a tied group in name order,
and loaded the later saved order on restart.

## Plan

2026-12-03: The user added this issue to the
[focus plan](../../plan/executed/action-groups-single-use-and-agent-connection.md#8-reported-issues-in-scope).
