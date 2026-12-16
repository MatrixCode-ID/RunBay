# Claude Code smoke check and folder trust

Date: 2026-12-16
Status: discussion

## Finding

`scripts/mcp-smoke.cmd` registers an isolated RunBay server and asks Claude Code for
its health. Claude Code 2.1.345 registers the server but does not check it, because the
disposable project folder was never trusted: "Not checked (folder not trusted; run
`claude` here)". The script then reports that no connected server was found. Claude Code
2.1.312 still checked the server.

The script creates a new folder for every run, so trusting it by hand does not carry
over to the next run. The script must not accept the trust question on behalf of the
user.

## Open questions

- Should the fixture use one fixed project folder that the user trusts once?
- Should the script report this case as *not checked* instead of *not connected*?
- Is there a documented way to check a server without a project folder?
