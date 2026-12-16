@echo off
rem Measure the memory use of a release build in disposable data folders.
set "RUNBAY_PS=powershell"
where pwsh >nul 2>nul && set "RUNBAY_PS=pwsh"
%RUNBAY_PS% -NoProfile -ExecutionPolicy Bypass -File "%~dp0measure-memory\measure-memory.ps1" %*
exit /b %ERRORLEVEL%
