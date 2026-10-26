@echo off
rem Configure an existing RunBay checkout for private development.
set "RUNBAY_PS=powershell"
where pwsh >nul 2>nul && set "RUNBAY_PS=pwsh"
%RUNBAY_PS% -NoProfile -File "%~dp0setup-workspace\setup-workspace.ps1" %*
set "RUNBAY_EXIT=%ERRORLEVEL%"
if not "%RUNBAY_EXIT%"=="0" (
    echo.
    echo Workspace setup failed with exit code %RUNBAY_EXIT%.
    pause
)
exit /b %RUNBAY_EXIT%
