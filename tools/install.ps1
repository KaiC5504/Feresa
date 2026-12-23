#Requires -Version 7
<#
.SYNOPSIS
Installs the release Feresa built by tools\update.ps1 into its own folder, with a Start menu entry.

.DESCRIPTION
Copies feresa.exe, feresa-core.exe and feresa-helper.exe from target\next\release into
-To and adds "Feresa" to the Start menu. Run tools\update.ps1 first, which also puts the window
that feresa.exe starts beside the data. Once Feresa runs from -To,
every build tools\update.ps1 stages is swapped in there by the running app itself, so this is
needed only once. It refuses while Feresa runs from -To.

.PARAMETER To
The install folder; D:\Apps\Dev\Feresa by default, where the owner keeps dev tools.
#>
param([string]$To = 'D:\Apps\Dev\Feresa')

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$built = Join-Path $repo 'target\next\release'
$names = @('feresa.exe', 'feresa-core.exe', 'feresa-helper.exe')
$programs = $names | ForEach-Object { Join-Path $built $_ }
$missing = $programs | Where-Object { -not (Test-Path $_) }
if ($missing) { throw "Not built yet: $($missing -join ', '). Run tools\update.ps1 first." }

$To = [IO.Path]::GetFullPath($To)
$running = Get-Process -Name feresa, feresa-core, feresa-helper -ErrorAction Ignore |
    Where-Object { $_.Path -and ([IO.Path]::GetDirectoryName($_.Path) -eq $To) }
if ($running) { throw "Feresa is running from $To; it takes new builds from tools\update.ps1 by itself." }

New-Item -ItemType Directory -Force $To | Out-Null
Copy-Item $programs -Destination $To

$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'Feresa.lnk'
$link = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut)
$link.TargetPath = Join-Path $To 'feresa.exe'
$link.WorkingDirectory = $To
$link.Description = 'Feresa'
$link.Save()

Write-Host "Installed Feresa in $To"
Get-ChildItem $To -Filter '*.exe' | ForEach-Object { Write-Host ("  {0,-22} {1,12:N0} bytes" -f $_.Name, $_.Length) }
Write-Host "Start menu: $shortcut"
Write-Host 'Quit any other Feresa from its tray icon, then open Feresa from Start.'
