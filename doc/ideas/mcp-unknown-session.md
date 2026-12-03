# MCP calls fail with "unknown session" while the bridge looks connected

- **Date:** 2026-12-03
- **Status:** discussion
- **Related:** [mcp-always-connected](mcp-always-connected.md)

## Observation (2026-12-03)

An agent's `RunBay.exe --mcp` bridge was started after the GUI was already
running, and the MCP client kept reporting the server as connected. Every tool
call, including read-only ones such as `list_apps`, returned
`unknown session; reconnect the MCP server` (raised in `Host::call` when the
session id is not in `Host::sessions`). Asking the client to reconnect did not
start a new bridge process, so the error persisted for the rest of the agent
session.

Follow-up the same day: after the agent's MCP server was reconnected twice, each
time a fresh bridge process started and connected to a freshly started GUI
(1.0.0-alpha.9, started by the previous bridge with `--autostart`). The first
tool call through each fresh bridge still failed with the same error, so the
problem is not limited to resumed streams.

## Possible cause (not verified)

The session is registered only in `ServerHandler::initialize` and removed when
the stream ends (`mcp::server::serve` calls `unregister_session`). If the stream
connection closes while the bridge keeps forwarding calls under the same session
id, or a resumed stream's replayed initialization does not reach
`register_session`, the GUI no longer knows the session but the bridge does not
notice.

## Possible directions

- Let the bridge treat this error like a closed stream: reopen the stream with
  `resume: true` (which replays initialization) and retry the call once.
- Or have the GUI register a session lazily on the first call that carries a
  known agent name, instead of refusing it.
- Log stream open/close and register/unregister events so the sequence can be
  reproduced.

## Open questions

- Which event closed the stream in the observed case (GUI busy, pipe error,
  bridge timeout)?
- Should the fix live in the bridge (retry) or in the host (lazy registration)?
