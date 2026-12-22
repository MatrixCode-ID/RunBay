# Verify Claude Code without using the live RunBay instance or sending a model
# prompt. Keep client, project, and server data in a disposable fixture.
[CmdletBinding()]
param([string] $Executable)

$ErrorActionPreference = 'Stop'
$repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
$artifacts = [IO.Path]::GetFullPath((Join-Path $repo '..\.artefacts\RunBay'))
if (-not $Executable) {
    $Executable = Join-Path $artifacts 'target\x86_64-pc-windows-msvc\debug\runbay.exe'
}
$Executable = (Resolve-Path -LiteralPath $Executable).Path
$claude = (Get-Command claude -CommandType Application -ErrorAction Stop).Source

# Claude Code identifies a project by its real location, behind any junction.
function Get-RealPath([string] $Path) {
    $parent = Split-Path -Parent $Path
    if (-not $parent) { return $Path }
    $item = Get-Item -Force -LiteralPath $Path
    if ($item.LinkType -in 'Junction', 'SymbolicLink') {
        $target = @($item.Target)[0]
        if (-not [IO.Path]::IsPathRooted($target)) { $target = Join-Path $parent $target }
        return Get-RealPath ([IO.Path]::GetFullPath($target))
    }
    return Join-Path (Get-RealPath $parent) (Split-Path -Leaf $Path)
}

$fixture = Join-Path $artifacts ('claude-mcp-smoke\' + [Guid]::NewGuid().ToString('N'))
$data = Join-Path $fixture 'data'
$project = Join-Path $fixture 'project'
$clientSettings = Join-Path $fixture 'client'
foreach ($folder in @($data, $project, $clientSettings)) {
    [void] [IO.Directory]::CreateDirectory($folder)
}
$serverName = 'runbay-profile-smoke'

$clientEnvironment = @{
    CLAUDE_CONFIG_DIR = $clientSettings
    CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC = '1'
    DISABLE_AUTOUPDATER = '1'
    MCP_TIMEOUT = '15000'
}
$previous = @{}
foreach ($key in $clientEnvironment.Keys) {
    $previous[$key] = [Environment]::GetEnvironmentVariable($key, 'Process')
    [Environment]::SetEnvironmentVariable($key, $clientEnvironment[$key], 'Process')
}

$instance = $null
Push-Location -LiteralPath $project
try {
    Write-Host 'Checking installed Claude Code:'
    & $claude --version
    if ($LASTEXITCODE -ne 0) { throw 'Claude Code could not report its version.' }
    Write-Host 'Registering the test server in the isolated Claude configuration...'
    & $claude mcp add --scope user --transport stdio $serverName -- $Executable --mcp --headless --data-dir $data
    if ($LASTEXITCODE -ne 0) { throw 'Claude Code could not register the isolated server.' }
    $configuration = Join-Path $clientSettings '.claude.json'
    $registered = Get-Content -Raw -LiteralPath $configuration | ConvertFrom-Json
    if ($registered.mcpServers.$serverName.command -ne $Executable) {
        throw 'The server registration was not found in the isolated Claude configuration.'
    }
    # Claude Code checks servers only in trusted folders. Trust just the empty project of
    # this fixture, and only in its isolated configuration, never in the user's own.
    Write-Host "Trusting the test project in the isolated Claude configuration: $project"
    $trusted = [pscustomobject]@{ ((Get-RealPath $project) -replace '\\', '/') = @{ hasTrustDialogAccepted = $true } }
    $registered | Add-Member -NotePropertyName projects -NotePropertyValue $trusted -Force
    [IO.File]::WriteAllText($configuration, ($registered | ConvertTo-Json -Depth 32))
    Write-Host "Starting isolated RunBay: $Executable"
    Write-Host "Fixture: $fixture"
    $arguments = @('--headless', '--data-dir', ('"{0}"' -f $data))
    $instance = Start-Process -FilePath $Executable -WindowStyle Hidden -PassThru -ArgumentList $arguments
    $cache = Join-Path $data 'meta\mcp-cache.json'
    $ready = [DateTime]::UtcNow.AddSeconds(15)
    while (-not (Test-Path -LiteralPath $cache)) {
        if ($instance.HasExited -or [DateTime]::UtcNow -ge $ready) {
            throw 'The isolated RunBay instance did not publish its MCP catalog.'
        }
        Start-Sleep -Milliseconds 100
    }

    Write-Host 'Checking the configured server with Claude Code MCP health checks...'
    $report = $null
    & $claude mcp list 2>&1 | Tee-Object -Variable report | Out-Host
    if ($LASTEXITCODE -ne 0 -or -not ($report -match ('^' + $serverName + ':.*\bConnected\b'))) {
        throw 'Claude Code did not report a connected RunBay server.'
    }
    Write-Host 'Claude Code connected to the isolated RunBay server.'
}
finally {
    if ($null -ne $instance) {
        $instance.Refresh()
        if (-not $instance.HasExited) {
            Stop-Process -Id $instance.Id
            $instance.WaitForExit()
        }
        $instance.Dispose()
    }
    Pop-Location
    foreach ($key in $previous.Keys) {
        [Environment]::SetEnvironmentVariable($key, $previous[$key], 'Process')
    }
}
