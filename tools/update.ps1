#Requires -Version 7
<#
.SYNOPSIS
Builds Feresa and stages it for the running app to swap in.

.DESCRIPTION
Builds the release app into target\next, so a build in target\release is never
touched, then copies feresa.exe, feresa-core.exe, feresa-helper.exe and manifest.json into
<data dir>\update, and the window that feresa.exe starts into a folder of its own in
<data dir>\window. The running app sees the staged build within a minute and offers "Update".
Nothing is stopped here.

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

# The commit staged last; a build of anything else leaves none.
$stagedFile = Join-Path $target "staged-$(Split-Path -Leaf $DataDir).txt"
if ($AfterCI) {
    $commit = git -C $repo rev-parse HEAD
    if (git -C $repo status --porcelain) { throw 'The checkout has changes CI has not seen, so nothing was built.' }
    # What no program is built from. The guides in crates are Markdown too, and are in the core.
    $notBuilt = ':!docs', ':!.claude', ':!.github', ':!ios', ':(exclude,glob)*.md'
    $staged = Get-Content $stagedFile -ErrorAction Ignore
    if ($staged) {
        git -C $repo diff --quiet $staged $commit -- . @notBuilt
        if ($LASTEXITCODE -eq 0) {
            Write-Host "Nothing to stage: the app is the same as at $staged, which was staged last."
            exit 0
        }
    }
}

$cargoArgs = @('--target-dir', $target, '--manifest-path', (Join-Path $repo 'Cargo.toml'))
if (-not $Dev) { $cargoArgs += '--release' }
cargo build -p feresa-core -p feresa-helper -p feresa-shell-node @cargoArgs
if ($LASTEXITCODE -ne 0) { throw 'Building the programs failed.' }

$window = Join-Path $target 'window'
$packArgs = @((Join-Path $built 'feresa_shell_node.dll'), $window)
if ($Dev) { $packArgs += '--dev' }
$name = node (Join-Path $PSScriptRoot 'electron\pack.mjs') @packArgs
if ($LASTEXITCODE -ne 0) { throw 'Putting the window together failed.' }

$before = $env:FERESA_WINDOW
$env:FERESA_WINDOW = $name
try {
    cargo build -p feresa-launcher @cargoArgs
    if ($LASTEXITCODE -ne 0) { throw 'Building feresa.exe failed.' }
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
# The app checks the staged programs against these, so it never swaps in one still being copied.
function Get-Stamp([string]$Path) {
    [ordered]@{
        size   = (Get-Item $Path).Length
        sha256 = (Get-FileHash -Algorithm SHA256 $Path).Hash.ToLowerInvariant()
    }
}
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

if ($AfterCI) {
    pwsh -NoProfile -File (Join-Path $PSScriptRoot 'ci\wait.ps1') -Commit $commit
    if ($LASTEXITCODE -ne 0) { throw 'Nothing was staged: CI has not passed.' }
    # Another change may have come in meanwhile, and into the build with it.
    git -C $repo diff --quiet $commit -- . @notBuilt
    if ($LASTEXITCODE -ne 0) { throw 'Nothing was staged: the code here changed while CI ran. The newer change stages itself.' }
}

$placed = node (Join-Path $PSScriptRoot 'electron\place.mjs') $window $name $DataDir
if ($LASTEXITCODE -ne 0) { throw 'Nothing was staged: the window could not be copied.' }
# A paired laptop puts the window together itself, and learns this from the manifest.
$manifest.window_program = "$(Get-Content -Raw (Join-Path $placed 'whole'))".Trim()
$takeover = Get-Content -Raw (Join-Path $repo 'crates\shell\src\takeover.rs')
if ($takeover -notmatch 'LEAVES_PAGES: &str = "([^"]+)"') { throw 'Nothing was staged: takeover.rs does not say how the web pages stay.' }
$manifest.leaves_pages = $Matches[1]
$update = Join-Path $DataDir 'update'
New-Item -ItemType Directory -Force $update | Out-Null
# The manifest goes last, so the app never sees one whose programs are still being copied.
$manifestPath = Join-Path $update 'manifest.json'
if (Test-Path $manifestPath) { Remove-Item $manifestPath }
Copy-Item $desktop, $core, $helper -Destination $update
$manifest | ConvertTo-Json -Depth 4 | Set-Content -Encoding utf8NoBOM $manifestPath
if ($AfterCI) { Set-Content $stagedFile $commit } else { Remove-Item $stagedFile -ErrorAction Ignore }

Write-Host "Staged Feresa $($manifest.app_version) (protocol $($manifest.protocol_version)) in $update"
Get-ChildItem $update | ForEach-Object { Write-Host ("  {0,-22} {1,12:N0} bytes" -f $_.Name, $_.Length) }
Write-Host 'The running app offers "Update" within a minute.'
