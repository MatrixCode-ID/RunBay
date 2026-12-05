@echo off
rem Check Claude Code against an isolated RunBay MCP instance.
set "RUNBAY_PS=powershell"
where pwsh >nul 2>nul && set "RUNBAY_PS=pwsh"
%RUNBAY_PS% -NoProfile -File "%~dp0mcp-smoke\mcp-smoke.ps1" %*
exit /b %ERRORLEVEL%
