# Desktop performance measurement harness.
#
# Measures what can be measured reproducibly from outside the app:
#   - frontend bundle sizes after a production build;
#   - process start to the first main window handle;
#   - working set / private memory / CPU of the app and its WebView2 children;
#   - idle cost after a settle period.
#
# It never touches the real vault: each run gets a throwaway KHEMNORA_VAULT.
# GPU frame time is measured separately with `window.__khemnoraPerf` in the
# webview console (see DESKTOP_PERFORMANCE_REPORT.md); this script does not
# pretend process timings are frame timings.

[CmdletBinding()]
param(
  [int]$Iterations = 3,
  [string]$Executable = "",
  [switch]$SkipFrontendBuild,
  [string]$OutFile = ""
)

$ErrorActionPreference = "Stop"
$repo = Split-Path $PSScriptRoot -Parent
$desktop = Join-Path $repo "apps\desktop"

function Resolve-Executable {
  param([string]$Requested)
  if ($Requested) {
    if (-not (Test-Path $Requested)) { throw "Executable not found: $Requested" }
    return (Resolve-Path $Requested).Path
  }
  foreach ($candidate in @(
      (Join-Path $repo "target\release\khemnora-desktop.exe"),
      (Join-Path $repo "target\debug\khemnora-desktop.exe")
    )) {
    if (Test-Path $candidate) { return $candidate }
  }
  throw "No khemnora-desktop.exe found. Build it first or pass -Executable."
}

function Get-ChildProcessIds {
  param([int]$ParentId)
  $children = @(Get-CimInstance Win32_Process -Filter "ParentProcessId = $ParentId" |
      Select-Object -ExpandProperty ProcessId)
  $all = @()
  foreach ($child in $children) {
    $all += $child
    $all += Get-ChildProcessIds -ParentId $child
  }
  return $all
}

function Measure-OneRun {
  param([string]$Exe, [int]$Index)

  $vault = Join-Path $env:TEMP ("khemnora-perf-vault-" + [guid]::NewGuid().ToString("N"))
  New-Item -ItemType Directory -Path $vault | Out-Null
  $previousVault = $env:KHEMNORA_VAULT
  $env:KHEMNORA_VAULT = $vault
  $timer = [System.Diagnostics.Stopwatch]::StartNew()
  $process = $null
  try {
    $process = Start-Process -FilePath $Exe -PassThru
    $deadline = (Get-Date).AddSeconds(30)
    while ((Get-Date) -lt $deadline) {
      $process.Refresh()
      if ($process.MainWindowHandle -ne [IntPtr]::Zero) { break }
      Start-Sleep -Milliseconds 10
    }
    $startupMs = $timer.Elapsed.TotalMilliseconds
    $hasWindow = $process.MainWindowHandle -ne [IntPtr]::Zero

    Start-Sleep -Milliseconds 1200
    $process.Refresh()
    $childIds = @(Get-ChildProcessIds -ParentId $process.Id)
    $childrenMemory = 0
    foreach ($id in $childIds) {
      $child = Get-Process -Id $id -ErrorAction SilentlyContinue
      if ($child) { $childrenMemory += $child.WorkingSet64 }
    }

    $result = [pscustomobject]@{
      Run              = $Index
      StartupMs        = [math]::Round($startupMs, 1)
      WindowFound      = $hasWindow
      WorkingSetMB     = [math]::Round($process.WorkingSet64 / 1MB, 1)
      PrivateMB        = [math]::Round($process.PrivateMemorySize64 / 1MB, 1)
      CpuSeconds       = [math]::Round($process.TotalProcessorTime.TotalSeconds, 2)
      WebViewProcesses = $childIds.Count
      WebViewMB        = [math]::Round($childrenMemory / 1MB, 1)
    }
    return $result
  } finally {
    $timer.Stop()
    if ($process -and -not $process.HasExited) {
      [void]$process.CloseMainWindow()
      if (-not $process.WaitForExit(5000)) { Stop-Process -Id $process.Id -Force }
    }
    $env:KHEMNORA_VAULT = $previousVault
    Remove-Item -Recurse -Force $vault -ErrorAction SilentlyContinue
  }
}

$exe = Resolve-Executable -Requested $Executable
Write-Host "Executable: $exe"

if (-not $SkipFrontendBuild) {
  Push-Location $desktop
  try { npm run build } finally { Pop-Location }
}

$dist = Join-Path $desktop "dist"
$assets = @(Get-ChildItem $dist -Recurse -File -ErrorAction SilentlyContinue)
$jsBytes = ($assets | Where-Object { $_.Extension -eq ".js" } | Measure-Object Length -Sum).Sum
$cssBytes = ($assets | Where-Object { $_.Extension -eq ".css" } | Measure-Object Length -Sum).Sum
$bundle = [pscustomobject]@{
  Files   = $assets.Count
  JsBytes = [int]$jsBytes
  CssBytes = [int]$cssBytes
}
Write-Host ("Bundle: {0:N1} KB JS, {1:N1} KB CSS in {2} files" -f ($jsBytes / 1KB), ($cssBytes / 1KB), $assets.Count)

$runs = @()
for ($i = 1; $i -le $Iterations; $i++) {
  Write-Host "Run $i/$Iterations..."
  $runs += Measure-OneRun -Exe $exe -Index $i
}

$summary = [pscustomobject]@{
  Executable = $exe
  Bundle = $bundle
  Runs = $runs
  StartupMsMedian = [math]::Round((($runs | Sort-Object StartupMs).StartupMs[[math]::Floor(($runs.Count - 1) / 2)]), 1)
  WorkingSetMBMedian = [math]::Round((($runs | Sort-Object WorkingSetMB).WorkingSetMB[[math]::Floor(($runs.Count - 1) / 2)]), 1)
}
$runs | Format-Table -AutoSize
if ($OutFile) {
  $summary | ConvertTo-Json -Depth 6 | Set-Content -Encoding UTF8 $OutFile
  Write-Host "Wrote $OutFile"
}
