# MCP calls fail with "unknown session" (clients without `initialize`)

- **Date:** 2026-12-03
- **Status:** discussion
- **Plan:** none yet
- **Related:** [mcp-always-connected](mcp-always-connected.md)

## Observation

With RunBay 1.0.0-alpha.9, every tool call from a current Claude Code client,
including read-only `list_apps` and `help`, failed with
"unknown session; reconnect the MCP server", even right after a fresh bridge
started a fresh GUI. The client log showed `"protocolEra":"modern"` and
`"negotiatedProtocolVersion":"2026-07-28"`.

## Root cause (fixed 2026-12-03)

MCP 2026-07-28 drops the `initialize` handshake: the client sends
`server/discover`, then requests that carry the protocol version, client
capabilities, and client info in `_meta`. rmcp 3.7 accepts such a request
without calling `ServerHandler::initialize`, and RunBay only registered the
stream's session in that handler, so `Host::execute_call` found no session.

The fix (directly requested, so not planned through this note) registers the
session on the first `tools/list` or `tools/call` when no handshake happened,
naming the agent from the request metadata.

## Follow-ups to discuss

1. **`subscriptions/listen` fails.** The client tries to open a
   `subscriptions/listen` stream because RunBay advertises `tools.listChanged`;
   RunBay does not implement it, so modern clients never receive
   `tools/list_changed`, for example after a GUI restart or update. Options:
   implement `subscriptions/listen` for tool list changes, or stop advertising
   `listChanged` to modern clients.
2. **Bridge cache does not cover `server/discover`.** The bridge answers legacy
   `initialize` and `tools/list` from `meta/mcp-cache.json` without starting the
   GUI, but `server/discover` is forwarded, so a modern client starts the GUI as
   soon as it connects. Answering discover from the cache would restore the lazy
   start.
3. **Resume after a GUI restart.** The bridge replays a cached `initialize` on
   reconnect; modern clients have none, so the resumed stream relies on the
   registration on the first tool request. The `tools/list_changed` notification
   sent on resume is outside any `subscriptions/listen` stream for these clients.

## Open questions

- Which of the follow-ups are worth doing, and in which release?

## Analysis update (2026-12-03, later the same day)

Reproduced again with the installed 1.0.0-alpha.9: a fresh `--mcp` bridge,
started by the client after a reconnect, connected to an already running GUI,
and the very first `list_apps` failed with "unknown session". This matches the
root cause above and rules out the earlier hypotheses (stream closed while the
bridge kept forwarding, replayed initialization lost on resume): the session is
never registered at all, because a modern client never sends `initialize`.

## Decisions (2026-12-03)

1. Register in `tools/list` and `tools/call` after rmcp validates the request.
   These are the only handlers using lazy registration. `initialize` registers
   the handshake name. Discovery and notifications need no Host session.
   An rmcp service wrapper would run before metadata validation and cover
   requests that do not use sessions.
2. Use the first tool request's client name for a stream without a handshake.
   A later `initialize` updates the GUI label while preserving the stream's
   **Allow all** grant. Disconnect removes both. The
   `late_initialize_updates_agent_name_and_keeps_grants_until_disconnect` test
   observes the GUI callbacks and verifies confirmation behavior for both client
   styles.
3. Keep the current bridge reconnect behavior. The
   `client_without_initialize_can_call_tools` test keeps the same bridge across
   GUI replacement and verifies a tool call on the new stream without
   `initialize`.

The follow-ups above remain under discussion.

## Reconciliation (2026-12-03)

The first fix was written on a separate branch based on 1.0.0-alpha.9 and was
never merged, so `work-bench` kept failing with "unknown session" while the
earlier, unverified version of this note (`f35c70a`) described other causes.
The fix was moved onto `work-bench` unchanged, and this note replaces the
earlier version. The behavior is recorded in specification §15.1 and guarded
by the tests named above; the root `CLAUDE.md` asks agents not to drop it
during refactors.
