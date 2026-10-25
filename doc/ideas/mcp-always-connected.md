# Keep agents connected to RunBay

- **Date:** 2026-10-24
- **Status:** planned
- **Plan:** [action-groups-single-use-and-agent-connection](../../plan/unexecuted/action-groups-single-use-and-agent-connection.md)

## Context

The `--mcp` bridge is already lazy (specification §15.1): `tools/list` is answered
by the bridge itself, every tool call opens its own pipe connection, the GUI is
started when it is not running, and the session reconnects after the GUI goes
away. So once an agent has started the bridge, RunBay is reachable whenever a
tool is called, even if the GUI was closed in between.

The remaining failures happen outside that loop:

1. **Wrong executable path in the client configuration.** The MCP client starts
   the command it was given; if the file does not exist (moved install, old path,
   typo) the server fails for the whole agent session. This happened on a
   developer machine where the configuration pointed to a folder RunBay was never
   installed in.
2. **Bridge and GUI from different versions.** After an auto update the agent's
   bridge process still runs the old executable for the rest of its session; if
   the internal protocol version changed, every call is refused until the agent
   restarts its MCP servers.
3. **Access set to Off**, or *Ask first* while nobody is at the desk to confirm.

## Possible directions

- **Register with agents** in Settings > Agents: write or update the user-scope
  MCP entry for detected clients (Claude Code, Codex, Claude Desktop) with this
  executable's path, instead of only copying instructions. On start, RunBay could
  check those entries and offer to fix a path that no longer exists.
- A stable launcher path that survives reinstalls and updates (for example the
  installer's fixed folder), so client configurations never need to change.
- On a protocol mismatch the bridge could start the current `RunBay.exe --mcp`
  from the install folder and proxy to it, instead of failing until restart.
- A clearer error text in the bridge for each failure (missing GUI after the
  timeout, version mismatch, access Off), so agents can tell the user what to do.

## Report from the user (2026-10-25)

Claude Code and Codex often lose their RunBay connection after RunBay installs an
update, and the user has to restart or reconnect the agent's MCP server by hand.
This matches failure 2 above: an update (§14.4) renames the running executable to
`RunBay.exe.old` and starts the new version, but each agent's bridge keeps running
the old code for the rest of its session and is refused by the new GUI when the
pipe protocol version differs. A bridge still running from `RunBay.exe.old` also
keeps that file locked, so its deletion on the next startup can fail.

## Decisions so far

- 2026-10-25: RunBay gets a feature to connect Codex and Claude to RunBay itself,
  instead of only copying setup instructions (§15.1). It is tracked in this note,
  not in [action-groups](action-groups.md), because it is a separate topic.
- 2026-10-25: staying connected across a RunBay update is a goal of this topic:
  after Restart to update, agents that were connected must keep working without
  the user restarting or reconfiguring them.
- 2026-10-25: Connect covers three clients: Claude Code, Claude Desktop, and
  Codex. What each needs (to be verified against the clients' current docs when
  the plan is written):
  - **Claude Code** (CLI, IDE extensions, and the Code tab of the Claude desktop
    app share one user configuration): `claude mcp add --scope user runbay --
    <exe> --mcp`, or the `mcpServers` entry in the user configuration file
    (`%USERPROFILE%\.claude.json`).
  - **Claude Desktop** (chat): no CLI; the `mcpServers` entry in
    `claude_desktop_config.json` (under `%APPDATA%\Claude\`, or the package's
    `LocalCache\Roaming\Claude\` folder for a Microsoft Store install), and the
    app must be restarted to load it.
  - **Codex**: `codex mcp add runbay -- <exe> --mcp`, or the `[mcp_servers.runbay]`
    table in `%USERPROFILE%\.codex\config.toml`.
- 2026-10-25: clicking Connect runs the client's own CLI directly
  (`claude mcp add --scope user ...`, `codex mcp add ...`) without a further
  confirmation; the click is the consent. Output and errors are shown to the user.
  Claude Desktop has no CLI, so for it Connect writes the `mcpServers` entry in its
  configuration file, keeping the rest of the file unchanged, and tells the user to
  restart Claude Desktop.
- 2026-10-25: Connect is offered only in Settings > Agents (Compact and the Icon
  menu keep only Copy MCP setup).
- 2026-10-25: RunBay detects Codex and Claude (Claude Code and Claude Desktop)
  automatically and shows, per client, whether it is installed and whether RunBay
  is registered.
- 2026-10-25: staying connected across updates (proposed by the agent, accepted by
  the user):
  1. **Pass-through bridge**: the bridge stops interpreting MCP and only forwards
     raw MCP JSON-RPC messages between stdio and the pipe; the GUI answers every
     MCP request, including `initialize` and `tools/list`. The bridge-to-GUI
     framing becomes a minimal protocol that is frozen and kept compatible
     across versions, so an old bridge keeps working with a new GUI after an
     update. Tool changes take effect immediately; the GUI sends
     `notifications/tools/list_changed` after an update so agents refresh the
     tool list.
  2. **Reconnect after restart**: while the GUI restarts for an update, the
     bridge holds incoming calls and retries the pipe (up to the existing 10
     second limit) instead of failing them.
  3. **Path check**: the install path stays fixed across updates (§14.4 replaces
     the executable in place), so registrations stay valid. Settings > Agents
     shows a warning and a Connect button when a client's registered path no
     longer matches this executable.
  4. **No proxy**: with 1–3, a bridge that relaunches or proxies to the new
     executable is not needed.
  Also: `RunBay.exe.old` may stay locked by old bridges; its deletion is retried on
  later startups instead of reporting an error.
  Reason: the bridge is the part that outlives an update, so it must not depend
  on the GUI's version; keeping it a dumb pipe makes that cheap.
- 2026-10-25: missing CLI (proposed by the agent, accepted by the user): Connect looks for the CLI
  in this order and uses the first one found: PATH, then known install locations
  (e.g. the standalone installer's `%USERPROFILE%\.local\bin\`, the npm global
  folder `%APPDATA%\npm\`), to be confirmed against the clients' docs. When no CLI
  is found, Connect writes the client's configuration file itself, as it already
  does for Claude Desktop: it changes only the `runbay` entry, keeps everything
  else, saves a `.bak` copy first, writes atomically, and asks the user to restart
  the client. If the file cannot be parsed, nothing is written and the error is
  shown with the Copy MCP setup instructions. Reason: users of the Claude desktop
  app's Code tab or the Codex desktop app often have no CLI on PATH, and one click
  should still work.
- 2026-10-25: with the pass-through bridge, the GUI writes its tool list to a
  cache file in `data/meta/`; the bridge answers `initialize` and `tools/list` from
  that cache, so RunBay still starts only when the first tool is called (no cache
  on a fresh install → RunBay starts right away). Bridges of protocol 1 stay
  supported by the GUI, so this update itself does not disconnect agents.
- 2026-10-25: promoted to a plan together with the other two ideas, at the
  user's request (one plan for all three).

## Open questions

- None at the moment; the idea is ready for a plan once the user asks for one.
