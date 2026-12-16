# Measure memory, idle CPU time, and startup time of a RunBay release build in every
# display mode and with both rendering modes.
#
# Every measurement starts its own RunBay with a disposable data folder and placeholder
# apps. The installed RunBay and its data are never touched, and only processes started
# here are stopped. Windows open without taking the focus.
[CmdletBinding()]
param(
    [string] $Executable,
    [string] $OutputFolder,
    [ValidateRange(1, 20)] [int] $Repetitions = 3,
    [ValidateSet('hardware', 'software')] [string[]] $Renderers = @('hardware', 'software'),
    [ValidateSet('full', 'full-output', 'compact', 'icon', 'tray', 'all-modes', 'many-runs')]
    [string[]] $Scenarios = @('full', 'full-output', 'compact', 'icon', 'tray', 'all-modes', 'many-runs'),
    [int] $SettleSeconds = 5,
    [int] $IdleSeconds = 10
)

$ErrorActionPreference = 'Stop'
$repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
$artifacts = [IO.Path]::GetFullPath((Join-Path $repo '..\.artefacts\RunBay'))
if (-not $Executable) {
    $Executable = Join-Path $artifacts 'target\x86_64-pc-windows-msvc\release\runbay.exe'
}
$Executable = (Resolve-Path -LiteralPath $Executable).Path
if (-not $OutputFolder) { $OutputFolder = Join-Path $artifacts 'memory' }
$OutputFolder = [IO.Path]::GetFullPath($OutputFolder)
[void] [IO.Directory]::CreateDirectory($OutputFolder)

$titles = [ordered] @{
    'full'        = 'Full without output'
    'full-output' = 'Full with 10,000 lines'
    'compact'     = 'Compact'
    'icon'        = 'Icon'
    'tray'        = 'Hidden to the tray'
    'all-modes'   = 'Full after all modes'
    'many-runs'   = '10 apps x 5 finished runs'
}
$utf8 = New-Object Text.UTF8Encoding $false

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;

public static class NativeWindows {
    private delegate bool Callback(IntPtr window, IntPtr parameter);
    [StructLayout(LayoutKind.Sequential)]
    private struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] private static extern bool EnumWindows(Callback callback, IntPtr parameter);
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
    [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] private static extern bool GetWindowRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] private static extern bool PostMessage(IntPtr window, uint message, IntPtr w, IntPtr l);

    /// The visible windows of a process; helper windows are smaller than the Icon window.
    public static IntPtr[] Visible(int process) {
        var found = new IntPtr[0];
        EnumWindows((window, parameter) => {
            uint owner;
            Rect r;
            GetWindowThreadProcessId(window, out owner);
            if (owner == (uint)process && IsWindowVisible(window) && GetWindowRect(window, out r)
                && r.Right - r.Left >= 32 && r.Bottom - r.Top >= 32) {
                Array.Resize(ref found, found.Length + 1);
                found[found.Length - 1] = window;
            }
            return true;
        }, IntPtr.Zero);
        return found;
    }

    /// Asks a window to close, like its Close button.
    public static void Close(IntPtr window) { PostMessage(window, 0x0010, IntPtr.Zero, IntPtr.Zero); }
}
'@

function New-DataFolder([string] $Mode) {
    $data = Join-Path ([IO.Path]::GetTempPath()) ('runbay-memory-' + [Guid]::NewGuid().ToString('N'))
    [void] [IO.Directory]::CreateDirectory((Join-Path $data 'meta'))
    $settings = @{ autoUpdate = $false; mcpAccess = 'unrestricted'; theme = 'light' } | ConvertTo-Json
    [IO.File]::WriteAllText((Join-Path $data 'meta\settings.json'), $settings, $utf8)
    $state = @{
        mode    = $Mode
        full    = @{ x = 80; y = 80; width = 1100; height = 740 }
        compact = @{ x = 80; y = 80; width = 360; height = 480 }
        icon    = @{ x = 8; y = 300; width = 56; height = 56 }
    } | ConvertTo-Json
    [IO.File]::WriteAllText((Join-Path $data 'meta\window-state.json'), $state, $utf8)
    return $data
}

function Wait-Until([scriptblock] $Condition, [string] $What, [int] $Seconds = 30) {
    $deadline = [DateTime]::UtcNow.AddSeconds($Seconds)
    while (-not (& $Condition)) {
        if ([DateTime]::UtcNow -ge $deadline) { throw "Timed out waiting for $What." }
        Start-Sleep -Milliseconds 50
    }
}

# A minimal MCP client over the stdio bridge, used to create placeholder apps and runs.
function Open-Client([string] $Data) {
    $start = New-Object Diagnostics.ProcessStartInfo
    $start.FileName = $Executable
    $start.Arguments = '--mcp --data-dir "{0}"' -f $Data
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $client = @{ Process = [Diagnostics.Process]::Start($start); Next = 1 }
    [void] (Send-Request $client 'initialize' @{
            protocolVersion = '2025-06-18'
            capabilities    = @{}
            clientInfo      = @{ name = 'Memory measurement'; version = '1.0' }
        })
    $client.Process.StandardInput.WriteLine('{"jsonrpc":"2.0","method":"notifications/initialized"}')
    return $client
}

function Send-Request($Client, [string] $Method, $Parameters) {
    $id = $Client.Next
    $Client.Next++
    $message = @{ jsonrpc = '2.0'; id = $id; method = $Method; params = $Parameters }
    $Client.Process.StandardInput.WriteLine((ConvertTo-Json $message -Depth 10 -Compress))
    $Client.Process.StandardInput.Flush()
    while ($true) {
        $line = $Client.Process.StandardOutput.ReadLine()
        if ($null -eq $line) { throw "The MCP bridge closed during $Method." }
        $answer = $line | ConvertFrom-Json
        if ($answer.PSObject.Properties['id'] -and $answer.id -eq $id) { break }
    }
    if ($answer.PSObject.Properties['error']) { throw "$Method failed: $($answer.error.message)" }
    return $answer.result
}

function Invoke-Tool($Client, [string] $Name, $Arguments) {
    $result = Send-Request $Client 'tools/call' @{ name = $Name; arguments = $Arguments }
    if ($result.PSObject.Properties['isError'] -and $result.isError) {
        throw "$Name failed: $($result.content[0].text)"
    }
    return $result.structuredContent
}

function Close-Client($Client) {
    $Client.Process.StandardInput.Close()
    if (-not $Client.Process.WaitForExit(5000)) { $Client.Process.Kill(); $Client.Process.WaitForExit() }
    $Client.Process.Dispose()
}

# 10,000 lines of about 90 characters; most have one or two colored parts.
$outputScript = @'
$esc = [char]27
$text = New-Object Text.StringBuilder
for ($i = 1; $i -le 10000; $i++) {
    $line = switch ($i % 4) {
        0 { "$esc[32mINFO$esc[0m  request {0:D5} finished with status $esc[36m200$esc[0m after {1} ms in worker {2}" -f $i, ($i % 97), ($i % 8) }
        1 { "$esc[33mWARN$esc[0m  request {0:D5} was retried because the placeholder service was busy" -f $i }
        2 { "      plain progress line {0:D5} of 10000 without any color in the middle of the output" -f $i }
        3 { "$esc[1;31mERROR$esc[0m request {0:D5} failed: $esc[90mC:\src\my-app\module{1}.rs$esc[0m" -f $i, ($i % 50) }
    }
    [void]$text.Append($line).Append("`n")
    if ($i % 500 -eq 0) { [Console]::Out.Write($text.ToString()); [void]$text.Clear() }
}
'@

function Add-Output([string] $Data, [int] $Apps, [int] $Runs) {
    $client = Open-Client $Data
    try {
        $ids = @()
        for ($app = 1; $app -le $Apps; $app++) {
            $created = Invoke-Tool $client 'create_app' @{ name = "Example app $app" }
            $ids += $created.app.id
            [void] (Invoke-Tool $client 'set_action' @{ app_id = $created.app.id; action_id = 'run'; script = $outputScript })
        }
        for ($run = 1; $run -le $Runs; $run++) {
            foreach ($id in $ids) {
                $result = Invoke-Tool $client 'run_action' @{ app_id = $id; action_id = 'run'; wait = $true; tail = 1; if_running = 'parallel' }
                if ($result.status -ne 'success') { throw "A placeholder run ended with $($result.status)." }
            }
            if ($Apps -gt 1) { Write-Host "    round $run of $Runs finished" }
        }
    }
    finally { Close-Client $client }
}

function Measure-Once([string] $Renderer, [string] $Scenario) {
    $mode = switch ($Scenario) { 'compact' { 'compact' } 'icon' { 'icon' } default { 'full' } }
    $data = New-DataFolder $mode
    $log = Join-Path $data 'meta\runbay.log'
    $process = $null
    try {
        $start = New-Object Diagnostics.ProcessStartInfo
        $start.FileName = $Executable
        $start.Arguments = '--no-activate --renderer {0} --data-dir "{1}"' -f $Renderer, $data
        if ($Scenario -eq 'all-modes') { $start.Arguments += ' --visit-modes' }
        $start.UseShellExecute = $false
        $watch = [Diagnostics.Stopwatch]::StartNew()
        $process = [Diagnostics.Process]::Start($start)
        while ([NativeWindows]::Visible($process.Id).Length -eq 0) {
            if ($process.HasExited -or $watch.Elapsed.TotalSeconds -gt 30) { throw 'RunBay did not show a window.' }
            Start-Sleep -Milliseconds 2
        }
        $window = $watch.ElapsedMilliseconds
        switch ($Scenario) {
            'full-output' { Add-Output $data 1 1 }
            'many-runs' { Add-Output $data 10 5 }
            'tray' {
                Start-Sleep -Seconds 1
                foreach ($handle in [NativeWindows]::Visible($process.Id)) { [NativeWindows]::Close($handle) }
                Wait-Until { [NativeWindows]::Visible($process.Id).Length -eq 0 } 'the window to close'
            }
            'all-modes' {
                Wait-Until { (Test-Path -LiteralPath $log) -and (Select-String -LiteralPath $log -SimpleMatch 'visited every mode' -Quiet) } 'every mode to be shown'
            }
        }
        # Agent messages disappear, and allocations settle.
        $settle = $SettleSeconds
        if ($Scenario -in 'full-output', 'many-runs') { $settle += 10 }
        Start-Sleep -Seconds $settle
        $process.Refresh()
        if ($process.HasExited) { throw 'RunBay exited during the measurement.' }
        $cpu = $process.TotalProcessorTime
        Start-Sleep -Seconds $IdleSeconds
        $process.Refresh()
        $idle = $process.TotalProcessorTime - $cpu
        $workingSet = $process.WorkingSet64
        $private = $process.PrivateMemorySize64
        $session = Select-String -LiteralPath $log -Pattern '(Hardware|Software) rendering' | Select-Object -First 1
        $drivers = @($process.Modules | Where-Object {
                $_.FileName -match '\\DriverStore\\' -or $_.ModuleName -match '^(opengl32|d3d\w*|dxgi|dxcore|libEGL|libGLESv2)\.dll$'
            } | ForEach-Object { $_.ModuleName.ToLowerInvariant() } | Sort-Object -Unique)
        $visible = [NativeWindows]::Visible($process.Id).Length
        $reopen = $null
        if ($Scenario -eq 'tray') {
            # A second start asks the first one to show its window. The value includes the
            # start of that second process.
            $start.Arguments = '--no-activate --data-dir "{0}"' -f $data
            $watch.Restart()
            $second = [Diagnostics.Process]::Start($start)
            while ([NativeWindows]::Visible($process.Id).Length -eq 0) {
                if ($watch.Elapsed.TotalSeconds -gt 30) { throw 'The hidden window did not open again.' }
                Start-Sleep -Milliseconds 2
            }
            $reopen = $watch.ElapsedMilliseconds
            if (-not $second.WaitForExit(5000)) { $second.Kill(); $second.WaitForExit() }
            $second.Dispose()
        }
        return [pscustomobject] @{
            renderer       = $Renderer
            scenario       = $Scenario
            rendering      = $session.Matches[0].Groups[1].Value.ToLowerInvariant()
            workingSetMB   = [Math]::Round($workingSet / 1MB, 1)
            privateMB      = [Math]::Round($private / 1MB, 1)
            idleCpuMs      = [Math]::Round($idle.TotalMilliseconds)
            windowMs       = $window
            reopenMs       = $reopen
            visibleWindows = $visible
            graphics       = $drivers
        }
    }
    finally {
        if ($null -ne $process) {
            if (-not $process.HasExited) { $process.Kill(); $process.WaitForExit() }
            $process.Dispose()
        }
        for ($try = 0; $try -lt 20 -and (Test-Path -LiteralPath $data); $try++) {
            try { Remove-Item -LiteralPath $data -Recurse -Force } catch { Start-Sleep -Milliseconds 250 }
        }
    }
}

function Get-Median([double[]] $Values) {
    $sorted = @($Values | Sort-Object)
    $middle = [int] [Math]::Floor($sorted.Count / 2)
    if ($sorted.Count % 2) { return $sorted[$middle] }
    return [Math]::Round(($sorted[$middle - 1] + $sorted[$middle]) / 2, 1)
}

$version = (Get-Item -LiteralPath $Executable).VersionInfo.ProductVersion
Write-Host "Measuring RunBay ${version}: $Executable"
$samples = @()
$total = $Renderers.Count * $Scenarios.Count * $Repetitions
foreach ($renderer in $Renderers) {
    foreach ($scenario in $Scenarios) {
        for ($repetition = 1; $repetition -le $Repetitions; $repetition++) {
            Write-Host ("[{0}/{1}] {2}, {3}, repetition {4}" -f ($samples.Count + 1), $total, $renderer, $titles[$scenario], $repetition)
            $sample = Measure-Once $renderer $scenario
            $samples += $sample
            Write-Host ("    {0} MB working set, {1} MB private, {2} ms CPU while idle, window after {3} ms" -f $sample.workingSetMB, $sample.privateMB, $sample.idleCpuMs, $sample.windowMs)
            if ($null -ne $sample.reopenMs) { Write-Host "    hidden window open again after $($sample.reopenMs) ms" }
        }
    }
}

$keys = foreach ($renderer in $Renderers) { foreach ($scenario in $Scenarios) { "$renderer, $scenario" } }
$medians = foreach ($key in $keys) {
    $group = $samples | Group-Object renderer, scenario | Where-Object Name -eq $key
    $first = $group.Group[0]
    [pscustomobject] @{
        renderer       = $first.renderer
        scenario       = $first.scenario
        rendering      = $first.rendering
        workingSetMB   = Get-Median $group.Group.workingSetMB
        privateMB      = Get-Median $group.Group.privateMB
        idleCpuMs      = Get-Median $group.Group.idleCpuMs
        windowMs       = Get-Median $group.Group.windowMs
        reopenMs       = if ($null -ne $first.reopenMs) { Get-Median $group.Group.reopenMs } else { $null }
        visibleWindows = $first.visibleWindows
        graphics       = $first.graphics
    }
}
$report = [ordered] @{
    version       = $version
    measured      = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ')
    repetitions   = $Repetitions
    settleSeconds = $SettleSeconds
    idleSeconds   = $IdleSeconds
    medians       = @($medians)
    samples       = $samples
}
[IO.File]::WriteAllText((Join-Path $OutputFolder 'memory.json'), (ConvertTo-Json $report -Depth 6), $utf8)

$lines = @("# RunBay $version memory", '', "Median of $Repetitions repetitions; idle CPU time over $IdleSeconds s.", '')
foreach ($renderer in $Renderers) {
    $lines += "## $($renderer.Substring(0, 1).ToUpper() + $renderer.Substring(1))", ''
    $lines += '| Scenario | Working set (MB) | Private (MB) | Idle CPU (ms) | Window after (ms) |'
    $lines += '| --- | --- | --- | --- | --- |'
    foreach ($row in $medians | Where-Object renderer -eq $renderer) {
        $lines += "| $($titles[$row.scenario]) | $($row.workingSetMB) | $($row.privateMB) | $($row.idleCpuMs) | $($row.windowMs) |"
    }
    $graphics = @($medians | Where-Object renderer -eq $renderer | ForEach-Object { $_.graphics } | Sort-Object -Unique)
    $names = if ($graphics.Count) { $graphics -join ', ' } else { 'none' }
    $lines += '', "Loaded graphics modules: $names", ''
    $reopened = $medians | Where-Object { $_.renderer -eq $renderer -and $null -ne $_.reopenMs }
    if ($reopened) { $lines += "A hidden window opens again after $($reopened.reopenMs) ms.", '' }
}
[IO.File]::WriteAllText((Join-Path $OutputFolder 'memory.md'), ($lines -join "`n"), $utf8)
$lines | ForEach-Object { Write-Host $_ }
Write-Host "Reports: $OutputFolder"
exit 0
