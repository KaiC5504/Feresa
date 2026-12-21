# Launch time and memory at rest of a built app, on a scratch data folder, without taking focus.
# With FERESA_NO_FOCUS the window is shown at creation, so the time is to the window, not to first paint.
param(
  [string]$Exe = (Join-Path $PSScriptRoot "..\target\release\feresa.exe"),
  [int]$Runs = 5
)
$ErrorActionPreference = "Stop"
$data = Join-Path ([System.IO.Path]::GetTempPath()) "feresa-measure"
$backups = Join-Path ([System.IO.Path]::GetTempPath()) "feresa-measure-backups"

Add-Type @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class Win {
  public delegate bool EnumProc(IntPtr hwnd, IntPtr lParam);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr lParam);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowText(IntPtr hwnd, StringBuilder text, int max);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassName(IntPtr hwnd, StringBuilder text, int max);
  public static string Shown(uint pid, string title) {
    string found = null;
    EnumWindows((hwnd, l) => {
      uint owner; GetWindowThreadProcessId(hwnd, out owner);
      if (owner != pid || !IsWindowVisible(hwnd)) return true;
      var text = new StringBuilder(256); GetWindowText(hwnd, text, 256);
      if (!text.ToString().StartsWith(title)) return true;
      var cls = new StringBuilder(256); GetClassName(hwnd, cls, 256);
      found = cls + " \"" + text + "\"";
      return false;
    }, IntPtr.Zero);
    return found;
  }
}
"@

function Tree([int]$root) {
  $all = Get-CimInstance Win32_Process
  $ids = [System.Collections.Generic.List[int]]::new(); $ids.Add($root)
  for ($i = 0; $i -lt $ids.Count; $i++) {
    $all | Where-Object { $_.ParentProcessId -eq $ids[$i] -and -not $ids.Contains([int]$_.ProcessId) } | ForEach-Object { $ids.Add([int]$_.ProcessId) }
  }
  $all | Where-Object { $ids.Contains([int]$_.ProcessId) }
}

function StopAll {
  Get-Process feresa -ErrorAction SilentlyContinue | Stop-Process -Force
  Start-Sleep -Milliseconds 300
  $core = Join-Path $data "core.json"
  if (Test-Path $core) {
    $corePid = (Get-Content $core -Raw | ConvertFrom-Json).pid
    $p = Get-Process -Id $corePid -ErrorAction SilentlyContinue
    if ($p -and $p.ProcessName -eq "feresa-core") { Stop-Process -Id $corePid -Force }
  }
  Start-Sleep -Milliseconds 700
}

if (Get-Process feresa -ErrorAction SilentlyContinue) { throw "an app is already running" }
$env:FERESA_DATA_DIR = $data
$env:FERESA_BACKUP_DIR = $backups
$env:FERESA_NO_FOCUS = "1"
$times = @()
for ($run = 1; $run -le $Runs; $run++) {
  $watch = [System.Diagnostics.Stopwatch]::StartNew()
  $app = Start-Process -FilePath $Exe -PassThru
  while ($true) {
    $app.Refresh()
    if ($app.HasExited) { throw "the app exited" }
    $what = [Win]::Shown([uint32]$app.Id, "Feresa")
    if ($what) { break }
    if ($watch.ElapsedMilliseconds -gt 20000) { throw "no window after 20 s" }
    Start-Sleep -Milliseconds 5
  }
  $shown = $watch.ElapsedMilliseconds
  $times += $shown
  "run ${run}: $what shown after $shown ms"
  if ($run -eq $Runs) {
    Start-Sleep -Seconds 10
    $rows = Tree $app.Id
    $corePid = (Get-Content (Join-Path $data "core.json") -Raw | ConvertFrom-Json).pid
    $rows = @($rows) + @(Get-CimInstance Win32_Process -Filter "ProcessId=$corePid")
    $rows | Sort-Object ProcessId -Unique | ForEach-Object {
      $p = Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue
      [pscustomobject]@{ Name = $_.Name; Pid = $_.ProcessId; WorkingSetMB = [math]::Round($p.WorkingSet64 / 1MB, 1); PrivateMB = [math]::Round($p.PrivateMemorySize64 / 1MB, 1) }
    } | Tee-Object -Variable mem | Format-Table -AutoSize
    "total working set MB: " + [math]::Round(($mem | Measure-Object WorkingSetMB -Sum).Sum, 1)
    "total private MB: " + [math]::Round(($mem | Measure-Object PrivateMB -Sum).Sum, 1)
  }
  StopAll
}
"window shown, ms: " + ($times -join ", ") + "  median " + ($times | Sort-Object)[[int][math]::Floor($times.Count / 2)]
Remove-Item $data, $backups -Recurse -Force -ErrorAction SilentlyContinue
