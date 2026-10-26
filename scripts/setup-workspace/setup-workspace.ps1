<#
.SYNOPSIS
Configures an existing RunBay checkout for private development.
.DESCRIPTION
Requires Git and read access to both repositories. Preserves files and commits;
never pushes, merges, resets, deletes branches, or creates a GitHub repository.
PublicUrl and PrivateUrl may be overridden for forks or isolated local tests.
#>
[CmdletBinding()]
param(
    [string] $RepositoryPath = (Join-Path $PSScriptRoot '..\..'),
    [string] $PublicUrl = 'https://github.com/MatrixCode-ID/RunBay.git',
    [string] $PrivateUrl = 'https://github.com/MatrixCode-ID/RunBay-Private.git'
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

function Invoke-WorkspaceGit([string[]] $Arguments) {
    $output = & git -C $RepositoryPath @Arguments
    if ($LASTEXITCODE -ne 0) { throw "git $($Arguments[0]) failed (exit $LASTEXITCODE)." }
    return $output
}

function Normalize-Remote([string] $Url) {
    return (($Url.Trim().TrimEnd('/') -replace '^git@github\.com:', 'https://github.com/') `
        -replace '^ssh://git@github\.com/', 'https://github.com/' -replace '\.git$', '').ToLowerInvariant()
}

function Read-Remote([string] $Name) {
    if ($Name -notin $script:remoteNames) { return $null }
    $urls = @(Invoke-WorkspaceGit @('remote', 'get-url', '--all', $Name))
    $pushUrls = @(Invoke-WorkspaceGit @('remote', 'get-url', '--push', '--all', $Name))
    if ($urls.Count -ne 1 -or $pushUrls.Count -ne 1 -or
        (Normalize-Remote $urls[0]) -ne (Normalize-Remote $pushUrls[0])) {
        throw "Remote '$Name' has multiple or different push URLs; review it manually before setup."
    }
    return $urls[0]
}

function Ensure-Branch([string] $Name, [string] $Upstream) {
    & git -C $RepositoryPath show-ref --verify --quiet "refs/heads/$Name"
    if ($LASTEXITCODE -eq 1) {
        Invoke-WorkspaceGit @('branch', $Name, $Upstream) | Out-Host
    }
    elseif ($LASTEXITCODE -ne 0) { throw "Cannot inspect branch '$Name'." }
    Invoke-WorkspaceGit @('branch', "--set-upstream-to=$Upstream", $Name) | Out-Host
}

try {
    $RepositoryPath = (Resolve-Path -LiteralPath $RepositoryPath).Path
    $root = (Invoke-WorkspaceGit @('rev-parse', '--show-toplevel')).Trim()
    if ([IO.Path]::GetFullPath($root).TrimEnd('\', '/') -ne $RepositoryPath.TrimEnd('\', '/')) {
        throw 'RepositoryPath must name the checkout root.'
    }
    $manifest = Join-Path $RepositoryPath 'Cargo.toml'
    if (-not (Test-Path -LiteralPath $manifest) -or
        [IO.File]::ReadAllText($manifest) -notmatch '(?m)^name\s*=\s*"runbay"\s*$') {
        throw 'The checkout must contain the RunBay Cargo.toml.'
    }
    $public = Normalize-Remote $PublicUrl
    $private = Normalize-Remote $PrivateUrl
    if (-not $public -or -not $private -or $public -eq $private) {
        throw 'Public and private repositories must be distinct.'
    }
    $script:remoteNames = @(Invoke-WorkspaceGit @('remote'))
    $originUrl = Read-Remote 'origin'
    $existingPrivateUrl = Read-Remote 'private'
    if ($originUrl -and (Normalize-Remote $originUrl) -notin @($public, $private)) {
        throw "Remote 'origin' belongs to another repository; no configuration was changed."
    }
    if ($existingPrivateUrl -and (Normalize-Remote $existingPrivateUrl) -ne $private) {
        throw "Remote 'private' belongs to another repository; no configuration was changed."
    }

    $hookPath = (Invoke-WorkspaceGit @('rev-parse', '--git-path', 'hooks/pre-push')).Trim()
    if (-not [IO.Path]::IsPathRooted($hookPath)) { $hookPath = Join-Path $RepositoryPath $hookPath }
    $hookSource = Join-Path $PSScriptRoot 'pre-push'
    if (-not (Test-Path -LiteralPath $hookSource)) { throw 'The bundled pre-push hook is missing.' }
    if ((Test-Path -LiteralPath $hookPath) -and
        [IO.File]::ReadAllText($hookPath) -notmatch '# RunBay workspace guard:') {
        throw 'An existing pre-push hook was found. Integrate the RunBay guard manually before setup.'
    }

    # Check access before changing local configuration. Existing commits are never replaced.
    $null = Invoke-WorkspaceGit @('ls-remote', '--exit-code', $PublicUrl, 'refs/heads/main')
    $null = Invoke-WorkspaceGit @('ls-remote', '--exit-code', $PrivateUrl, 'refs/heads/work-bench')
    if ($originUrl -and (Normalize-Remote $originUrl) -eq $private -and -not $existingPrivateUrl) {
        Invoke-WorkspaceGit @('remote', 'rename', 'origin', 'private') | Out-Host
        $existingPrivateUrl = $originUrl
        $originUrl = $null
    }
    if (-not $existingPrivateUrl) {
        Invoke-WorkspaceGit @('remote', 'add', 'private', $PrivateUrl) | Out-Host
    }
    if (-not $originUrl) {
        Invoke-WorkspaceGit @('remote', 'add', 'origin', $PublicUrl) | Out-Host
    }
    elseif ((Normalize-Remote $originUrl) -eq $private) {
        Invoke-WorkspaceGit @('remote', 'set-url', 'origin', $PublicUrl) | Out-Host
    }
    Invoke-WorkspaceGit @('fetch', '--no-tags', 'origin', '+refs/heads/main:refs/remotes/origin/main') | Out-Host
    Invoke-WorkspaceGit @('fetch', '--no-tags', 'private', '+refs/heads/work-bench:refs/remotes/private/work-bench') | Out-Host
    Ensure-Branch 'main' 'origin/main'
    Ensure-Branch 'work-bench' 'private/work-bench'
    Invoke-WorkspaceGit @('config', '--local', 'remote.pushDefault', 'private')
    Invoke-WorkspaceGit @('config', '--local', 'push.default', 'simple')
    Invoke-WorkspaceGit @('config', '--local', 'branch.work-bench.pushRemote', 'private')
    Invoke-WorkspaceGit @('config', '--local', 'branch.main.pushRemote', 'origin')
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $hookPath) | Out-Null
    $hook = [IO.File]::ReadAllText($hookSource).Replace("`r`n", "`n")
    [IO.File]::WriteAllText($hookPath, $hook, [Text.UTF8Encoding]::new($false))
    Invoke-WorkspaceGit @('switch', 'work-bench') | Out-Host

    $counts = (Invoke-WorkspaceGit @('rev-list', '--left-right', '--count', 'work-bench...private/work-bench')).Trim() -split '\s+'
    if ([int]$counts[1] -gt 0) {
        Write-Warning "The private branch has $($counts[1]) commits not present locally. Review and integrate them before pushing; setup did not merge or reset anything."
    }
    Write-Host 'Workspace ready: work-bench -> private/work-bench; main -> origin/main.'
    Write-Host 'Default development pushes use private. The public origin hook accepts only main.'
    Write-Host 'No commit, push, merge, reset, or remote branch deletion was performed.'
}
catch {
    Write-Error -Message $_.Exception.Message -ErrorAction Continue
    exit 1
}
