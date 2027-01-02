#Requires -Version 7
<#
.SYNOPSIS
Builds Feresa and stages it for the running app to swap in.

.DESCRIPTION
Builds the release app into target\next, so a build in target\release is never
touched, then copies feresa.exe, feresa-core.exe, feresa-helper.exe and manifest.json into
<data dir>\update, and the window that feresa.exe starts into a folder of its own in
<data dir>\window. The running app sees the staged build within a minute and offers "Update".
Nothing is stopped here. Runs take turns: one started while another is on waits for it.

.PARAMETER DataDir
The app's data folder; %LOCALAPPDATA%\Feresa by default, %LOCALAPPDATA%\Feresa Dev with -Dev.

.PARAMETER Dev
Builds and stages the debug app, Feresa Dev, instead.

.PARAMETER AfterCI
Builds while CI runs on the commit checked out here, and stages only once it has passed. Does
nothing when nothing the app is built from changed since the commit staged last.
#>
param([string]$DataDir, [switch]$Dev, [switch]$AfterCI)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$target = Join-Path $repo 'target\next'
$profileName = if ($Dev) { 'debug' } else { 'release' }
$built = Join-Path $target $profileName
if (-not $DataDir) { $DataDir = Join-Path $env:LOCALAPPDATA ($Dev ? 'Feresa Dev' : 'Feresa') }

# What no program is built from. The guides in crates are Markdown too, and are in the core.
$notBuilt = ':!docs', ':!.claude', ':!.github', ':!ios', ':(exclude,glob)*.md'

# Released at the end of this script, and by Windows when it is stopped.
function Get-Turn {
    New-Item -ItemType Directory -Force $target | Out-Null
    $waits = $false
    while ($true) {
        try { return [IO.File]::Open((Join-Path $target 'turn.lock'), 'OpenOrCreate', 'ReadWrite', 'None') }
        # A sharing violation; anything else would never end.
        catch [IO.IOException] { if (($_.Exception.InnerException ?? $_.Exception).HResult -ne 0x80070020) { throw } }
        if (-not $waits) { Write-Host 'Another build is being staged from here, waiting for it.' }
        $waits = $true
        Start-Sleep -Seconds 1
    }
}

function Stop-Moved {
    $next = $AfterCI ? 'The newer change stages itself.' : 'Run this again.'
    Show-InBar 'A newer change takes over' -Failed
    throw "Nothing was staged: the code here changed since $($commit.Substring(0, 7)), which this build began with. $next"
}

# A line that Feresa's bar shows instead of printing it (crates/core/src/landing/after.rs).
function Show-InBar([string]$Title, [switch]$Failed) {
    if ($AfterCI) { Write-Host "::feresa $(@{ title = $Title; failed = [bool]$Failed } | ConvertTo-Json -Compress)" }
}

# A change that comes in during the build leaves it with files of both, and any step can fail on that.
function Stop-Build([string]$Why) {
    if ((git -C $repo rev-parse HEAD) -ne $commit) { Stop-Moved }
    Show-InBar 'The build failed' -Failed
    throw $Why
}

# Nor is one right that did not fail.
function Assert-OneBuild {
    if ($AfterCI) {
        git -C $repo diff --quiet $commit -- . @notBuilt
        if ($LASTEXITCODE -ne 0) { Stop-Moved }
    } elseif ((git -C $repo rev-parse HEAD) -ne $commit) { Stop-Moved }
}

# Feresa runs the staged core to back up its data before an update. The build staged before stays on
# offer until all of its programs can be replaced, and its folder goes once it is in.
function Open-Staged([string[]]$Names) {
    $deadline = (Get-Date).AddMinutes(5)
    while ($true) {
        $files = @()
        try {
            New-Item -ItemType Directory -Force $update | Out-Null
            foreach ($name in $Names) { $files += [IO.File]::Open((Join-Path $update $name), 'OpenOrCreate', 'ReadWrite', 'None') }
            return $files
        } catch {
            $files | ForEach-Object Dispose
            if ((Get-Date) -gt $deadline) { throw "Nothing was staged: $name in $update cannot be replaced. $($_.Exception.Message)" }
        }
        Start-Sleep -Seconds 1
    }
}

# The app checks the staged programs against these, so it never swaps in one still being copied.
function Get-Stamp([string]$Path) {
    [ordered]@{
        size   = (Get-Item $Path).Length
        sha256 = (Get-FileHash -Algorithm SHA256 $Path).Hash.ToLowerInvariant()
    }
}

$turn = Get-Turn
try {
    $commit = git -C $repo rev-parse HEAD

    # The commit staged last; a build of anything else leaves none.
    $stagedFile = Join-Path $target "staged-$(Split-Path -Leaf $DataDir).txt"
    if ($AfterCI) {
        if (git -C $repo status --porcelain) { throw 'The checkout has changes CI has not seen, so nothing was built.' }
        $staged = Get-Content $stagedFile -ErrorAction Ignore
        if ($staged) {
            git -C $repo diff --quiet $staged $commit -- . @notBuilt
            if ($LASTEXITCODE -eq 0) {
                Write-Host "Nothing to stage: the app is the same as at $staged, which was staged last."
                Show-InBar 'Nothing new to build'
                exit 0
            }
        }
    }

    $cargoArgs = @('--target-dir', $target, '--manifest-path', (Join-Path $repo 'Cargo.toml'))
    if (-not $Dev) { $cargoArgs += '--release' }
    cargo build -p feresa-core -p feresa-helper -p feresa-shell-node @cargoArgs
    if ($LASTEXITCODE -ne 0) { Stop-Build 'Building the programs failed.' }

    $window = Join-Path $target 'window'
    $packArgs = @((Join-Path $built 'feresa_shell_node.dll'), $window)
    if ($Dev) { $packArgs += '--dev' }
    $name = node (Join-Path $PSScriptRoot 'electron\pack.mjs') @packArgs
    if ($LASTEXITCODE -ne 0) { Stop-Build 'Putting the window together failed.' }

    $before = $env:FERESA_WINDOW
    $env:FERESA_WINDOW = $name
    try {
        cargo build -p feresa-launcher @cargoArgs
        if ($LASTEXITCODE -ne 0) { Stop-Build 'Building feresa.exe failed.' }
    } finally {
        $env:FERESA_WINDOW = $before
    }
    Copy-Item (Join-Path $built 'feresa-launcher.exe') (Join-Path $built 'feresa.exe')

    $core = Join-Path $built 'feresa-core.exe'
    $desktop = Join-Path $built 'feresa.exe'
    $helper = Join-Path $built 'feresa-helper.exe'
    # "feresa-core 0.1.0 (protocol 5, schema 8, helper-protocol 1-2)"; older cores leave out the helper range.
    $version = & $core --version
    if ($version -notmatch '^feresa-core (\S+) \(protocol (\d+), schema (\d+)(?:, helper-protocol (\d+)-(\d+))?\)') { throw "Unexpected version line from feresa-core: $version" }
    $line = $Matches.Clone()
    $manifest = [ordered]@{
        app_version      = $line[1]
        protocol_version = [int]$line[2]
        schema_version   = [int]$line[3]
        built_ms         = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
        desktop          = Get-Stamp $desktop
        core             = Get-Stamp $core
        helper           = Get-Stamp $helper
        window           = $name
    }
    if ($line[4]) { $manifest.helper_protocol = @([int]$line[4], [int]$line[5]) }

    Assert-OneBuild
    if ($AfterCI) {
        pwsh -NoProfile -File (Join-Path $PSScriptRoot 'ci\wait.ps1') -Commit $commit
        if ($LASTEXITCODE -ne 0) { throw 'Nothing was staged: CI has not passed.' }
        Assert-OneBuild
        Show-InBar 'Gets the new version ready'
    }

    $placed = node (Join-Path $PSScriptRoot 'electron\place.mjs') $window $name $DataDir
    if ($LASTEXITCODE -ne 0) { throw 'Nothing was staged: the window could not be copied.' }
    # A paired laptop puts the window together itself, and learns this from the manifest.
    $manifest.window_program = "$(Get-Content -Raw (Join-Path $placed 'whole'))".Trim()
    $takeover = Get-Content -Raw (Join-Path $repo 'crates\shell\src\takeover.rs')
    if ($takeover -notmatch 'LEAVES_PAGES: &str = "([^"]+)"') { throw 'Nothing was staged: takeover.rs does not say how the web pages stay.' }
    $manifest.leaves_pages = $Matches[1]
    $update = Join-Path $DataDir 'update'
    # The core first, as it is the one that can be in use: a look that fails then holds no other.
    $programs = $core, $helper, $desktop
    $files = Open-Staged ($programs | Split-Path -Leaf)
    # The manifest goes last, so the app never sees one whose programs are still being copied.
    $manifestPath = Join-Path $update 'manifest.json'
    try {
        if (Test-Path $manifestPath) { Remove-Item $manifestPath }
        if (Test-Path $stagedFile) { Remove-Item $stagedFile }
        foreach ($i in 0..2) {
            $files[$i].SetLength(0)
            $from = [IO.File]::OpenRead($programs[$i])
            try { $from.CopyTo($files[$i]) } finally { $from.Dispose() }
        }
    } finally {
        $files | ForEach-Object Dispose
    }
    $manifest | ConvertTo-Json -Depth 4 | Set-Content -Encoding utf8NoBOM $manifestPath
    if ($AfterCI) { Set-Content $stagedFile $commit }

    Show-InBar 'New version is ready'
    Write-Host "Staged Feresa $($manifest.app_version) (protocol $($manifest.protocol_version)) in $update"
    Get-ChildItem $update | ForEach-Object { Write-Host ("  {0,-22} {1,12:N0} bytes" -f $_.Name, $_.Length) }
    Write-Host 'The running app offers "Update" within a minute.'
} finally {
    $turn.Dispose()
}
