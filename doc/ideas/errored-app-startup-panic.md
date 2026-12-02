# Startup panic when an app definition fails to load

- Date: 2026-12-02.
- Status: discussion.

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

No code has been changed for this finding.

Suggested fix: sort by a total key, for example valid apps first by
`(order, lowercase name, id)` and errored apps after them by id, and add a test
that loads a store containing an invalid `app.json` among valid apps.

Open question: whether other startup paths should also degrade (log and skip)
rather than panic on unexpected data.

## Plan

None yet.
