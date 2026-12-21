# Native window-state validation for the frameless desktop window.
#
# Exercises the real executable, not the browser build:
#   1. normal bounds are captured after a programmatic move/resize;
#   2. the next launch restores them;
#   3. coordinates from a disconnected monitor are corrected on-screen;
#   4. maximized state round-trips without losing the normal bounds.
#
# The user's window-state.json is backed up and restored. The vault is a
# throwaway directory, so no knowledge data is touched.
#
# The Snap Layout checks need the webview to report the maximize button
# rectangle. With a debug executable that loads the Vite dev URL, start
# `npm run dev` first; a packaged build embeds the frontend and needs nothing.

[CmdletBinding()]
param(
  [string]$Executable = "G:\AI\KHEMNORA\target\debug\khemnora-desktop.exe"
)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Windows.Forms
Add-Type @"
using System;
using System.Runtime.InteropServices;
public struct KHEM_RECT { public int Left, Top, Right, Bottom; }
public static class KhemNative {
  public delegate bool EnumProc(IntPtr hWnd, IntPtr lParam);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc callback, IntPtr lParam);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
  [DllImport("user32.dll")] public static extern int GetClassName(IntPtr hWnd, System.Text.StringBuilder name, int max);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out KHEM_RECT rect);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr hWnd, out KHEM_RECT rect);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr hWnd, IntPtr after, int x, int y, int cx, int cy, uint flags);
  [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr hWnd);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hWnd, int command);
  [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr hWnd, uint msg, IntPtr wParam, IntPtr lParam);
  [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr hWnd);
}
"@

if (-not (Test-Path $Executable)) { throw "Executable not found: $Executable" }
$stateDir = Join-Path $env:APPDATA "dev.khemnora.desktop"
$statePath = Join-Path $stateDir "window-state.json"
$backup = $null
if (Test-Path $statePath) {
  $backup = Get-Content -Raw $statePath
}

$failures = @()
$results = @()
$script:windowScan = $null

# Process.MainWindowHandle is heuristic and can point at Tao's hidden message
# window. The real window is the visible top-level window of class
# "Tauri Window".
function Get-AppWindow {
  param([int]$ProcessId)
  $script:windowScan = New-Object System.Collections.Generic.List[object]
  $script:scanProcessId = $ProcessId
  $callback = [KhemNative+EnumProc] {
    param($handle, $param)
    $owner = [uint32]0
    [void][KhemNative]::GetWindowThreadProcessId($handle, [ref]$owner)
    if ($owner -eq $script:scanProcessId -and [KhemNative]::IsWindowVisible($handle)) {
      $name = New-Object System.Text.StringBuilder 256
      [void][KhemNative]::GetClassName($handle, $name, 256)
      $rect = New-Object KHEM_RECT
      [void][KhemNative]::GetWindowRect($handle, [ref]$rect)
      $script:windowScan.Add([pscustomobject]@{
        Handle = $handle
        Class = $name.ToString()
        Area = ($rect.Right - $rect.Left) * ($rect.Bottom - $rect.Top)
      })
    }
    return $true
  }
  [void][KhemNative]::EnumWindows($callback, [IntPtr]::Zero)
  $main = $script:windowScan | Where-Object Class -eq "Tauri Window" | Select-Object -First 1
  if (-not $main) { $main = $script:windowScan | Sort-Object Area -Descending | Select-Object -First 1 }
  if ($main) { return $main.Handle }
  return [IntPtr]::Zero
}

function Start-App {
  $vault = Join-Path $env:TEMP ("khemnora-window-vault-" + [guid]::NewGuid().ToString("N"))
  New-Item -ItemType Directory -Path $vault | Out-Null
  $previous = $env:KHEMNORA_VAULT
  $env:KHEMNORA_VAULT = $vault
  try {
    $process = Start-Process -FilePath $Executable -PassThru
  } finally {
    $env:KHEMNORA_VAULT = $previous
  }
  $deadline = (Get-Date).AddSeconds(30)
  do {
    Start-Sleep -Milliseconds 50
    $handle = Get-AppWindow -ProcessId $process.Id
    if (-not $process.HasExited) { $process.Refresh() }
  } while ($handle -eq [IntPtr]::Zero -and -not $process.HasExited -and (Get-Date) -lt $deadline)
  if ($handle -eq [IntPtr]::Zero) {
    if (-not $process.HasExited) { Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue }
    throw "The main window did not appear."
  }
  # The window is shown before the webview settles; geometry is already final.
  Start-Sleep -Milliseconds 1200
  Remove-Item -Recurse -Force $vault -ErrorAction SilentlyContinue
  return [pscustomobject]@{ Process = $process; Handle = (Get-AppWindow -ProcessId $process.Id) }
}

function Stop-App {
  param($App)
  if ($App -and $App.Process -and -not $App.Process.HasExited) {
    [void]$App.Process.CloseMainWindow()
    if (-not $App.Process.WaitForExit(8000)) { Stop-Process -Id $App.Process.Id -Force }
  }
}

function Get-Rect {
  param([IntPtr]$Handle)
  $rect = New-Object KHEM_RECT
  [void][KhemNative]::GetWindowRect($Handle, [ref]$rect)
  $client = New-Object KHEM_RECT
  [void][KhemNative]::GetClientRect($Handle, [ref]$client)
  return [pscustomobject]@{
    X = $rect.Left; Y = $rect.Top
    Width = $client.Right - $client.Left
    Height = $client.Bottom - $client.Top
    OuterWidth = $rect.Right - $rect.Left
    OuterHeight = $rect.Bottom - $rect.Top
  }
}

function Add-Result {
  param([string]$Name, [bool]$Pass, [string]$Detail)
  $script:results += [pscustomobject]@{ Test = $Name; Result = $(if ($Pass) { "PASS" } else { "FAIL" }); Detail = $Detail }
  if (-not $Pass) { $script:failures += $Name }
  Write-Host ("{0}: {1} - {2}" -f $(if ($Pass) { "PASS" } else { "FAIL" }), $Name, $Detail)
}

function Write-State {
  param([hashtable]$Normal, [bool]$Maximized)
  New-Item -ItemType Directory -Path $stateDir -Force | Out-Null
  $state = @{
    version = 1
    normal = @{
      x = $Normal.X; y = $Normal.Y
      width = $Normal.Width; height = $Normal.Height
    }
    maximized = $Maximized
    monitor = $null
  }
  $state | ConvertTo-Json -Depth 4 | Set-Content -Path $statePath -Encoding UTF8
}

try {
  # 1. Capture: start from a known normal state, move/resize, then close.
  Write-State @{ X = 100; Y = 100; Width = 1280; Height = 820 } $false
  $app = Start-App
  try {
    $movedOk = [KhemNative]::SetWindowPos($app.Handle, [IntPtr]::Zero, 180, 140, 1120, 720, 0x0004)
    Start-Sleep -Milliseconds 1500
    $moved = Get-Rect $app.Handle
  } finally { Stop-App $app }
  Start-Sleep -Milliseconds 300
  $saved = Get-Content -Raw $statePath | ConvertFrom-Json
  # SetWindowPos sizes the outer frame; the app persists the client area, so
  # compare against the measured client rectangle rather than the request.
  $passed = $saved.normal.x -eq $moved.X -and $saved.normal.y -eq $moved.Y -and
    $saved.normal.width -eq $moved.Width -and $saved.normal.height -eq $moved.Height -and
    -not $saved.maximized
  Add-Result "normal bounds saved" $passed ("saved {0},{1} {2}x{3} maximized={4} measured {5},{6} {7}x{8} setOk={9}" -f $saved.normal.x, $saved.normal.y, $saved.normal.width, $saved.normal.height, $saved.maximized, $moved.X, $moved.Y, $moved.Width, $moved.Height, $movedOk)

  # 2. Restore: the next launch starts at the saved rectangle.
  Write-State @{ X = 180; Y = 140; Width = 1120; Height = 720 } $false
  $app = Start-App
  try {
    $restored = Get-Rect $app.Handle
    $restoredZoomed = [KhemNative]::IsZoomed($app.Handle)
  } finally { Stop-App $app }
  $passed = [math]::Abs($restored.X - 180) -le 2 -and [math]::Abs($restored.Y - 140) -le 2 -and
    [math]::Abs($restored.Width - 1120) -le 2 -and [math]::Abs($restored.Height - 720) -le 2 -and
    -not $restoredZoomed
  Add-Result "normal bounds restored" $passed ("window {0},{1} {2}x{3} zoomed={4}" -f $restored.X, $restored.Y, $restored.Width, $restored.Height, $restoredZoomed)

  # 3. Disconnected monitor: bogus saved coordinates must be corrected.
  Write-State @{ X = 9000; Y = 9000; Width = 1280; Height = 820 } $false
  $app = Start-App
  try { $corrected = Get-Rect $app.Handle } finally { Stop-App $app }
  $screens = [System.Windows.Forms.Screen]::AllScreens
  $visible = $false
  foreach ($screen in $screens) {
    $bounds = $screen.WorkingArea
    $intersect = [math]::Max(0, [math]::Min($corrected.X + $corrected.Width, $bounds.Right) - [math]::Max($corrected.X, $bounds.Left)) *
      [math]::Max(0, [math]::Min($corrected.Y + $corrected.Height, $bounds.Bottom) - [math]::Max($corrected.Y, $bounds.Top))
    if ($intersect -gt 0) { $visible = $true }
  }
  Add-Result "off-screen coordinates corrected" $visible ("window {0},{1} {2}x{3}" -f $corrected.X, $corrected.Y, $corrected.Width, $corrected.Height)

  # 4. Maximized: state round-trips and the normal rectangle survives.
  Write-State @{ X = 180; Y = 140; Width = 1120; Height = 720 } $true
  $app = Start-App
  try {
    $deadline = (Get-Date).AddSeconds(5)
    do {
      $zoomed = [KhemNative]::IsZoomed($app.Handle)
      if ($zoomed) { break }
      Start-Sleep -Milliseconds 100
    } while ((Get-Date) -lt $deadline)
  } finally { Stop-App $app }
  Start-Sleep -Milliseconds 300
  $after = Get-Content -Raw $statePath | ConvertFrom-Json
  $passed = $zoomed -and $after.maximized -and $after.normal.width -eq 1120 -and $after.normal.height -eq 720
  Add-Result "maximized state round-trip" $passed ("zoomed={0} savedMaximized={1} normal={2}x{3}" -f $zoomed, $after.maximized, $after.normal.width, $after.normal.height)

  # 5. Snap Layouts hit test: the maximize button must answer HTMAXBUTTON,
  #    while the drag region stays a client area.
  Write-State @{ X = 180; Y = 140; Width = 1120; Height = 720 } $false
  $app = Start-App
  try {
    # The webview reports the button rectangle after its first layout; in a
    # debug build that can lag the native window by a couple of seconds.
    Start-Sleep -Milliseconds 2000
    $handle = $app.Handle
    $client = Get-Rect $handle
    $scale = [KhemNative]::GetDpiForWindow($handle) / 96.0
    $cssWidth = $client.Width / $scale

    # Center of the middle window button (three 46 px buttons at the right).
    $maxX = $client.X + [int](($cssWidth - 69) * $scale)
    $maxY = $client.Y + [int](20 * $scale)
    $packed = [int64](($maxX -band 0xFFFF) -bor (($maxY -band 0xFFFF) -shl 16))
    $hit = [KhemNative]::SendMessage($handle, 0x84, [IntPtr]::Zero, [IntPtr]$packed).ToInt64()

    $dragX = $client.X + [int](($cssWidth / 2) * $scale)
    $dragY = $client.Y + [int](20 * $scale)
    $dragPacked = [int64](($dragX -band 0xFFFF) -bor (($dragY -band 0xFFFF) -shl 16))
    $dragHit = [KhemNative]::SendMessage($handle, 0x84, [IntPtr]::Zero, [IntPtr]$dragPacked).ToInt64()

    $edgeX = $client.X + 100
    $edgeY = $client.Y + 1
    $edgePacked = [int64](($edgeX -band 0xFFFF) -bor (($edgeY -band 0xFFFF) -shl 16))
    $edgeHit = [KhemNative]::SendMessage($handle, 0x84, [IntPtr]::Zero, [IntPtr]$edgePacked).ToInt64()

    # HTMAXBUTTON = 9, HTCLIENT = 1, HTTOP = 12.
    Add-Result "Snap Layout hit test" ($hit -eq 9 -and $dragHit -eq 1 -and $edgeHit -eq 12) ("maximizeButton={0} dragRegion={1} topEdge={2} scale={3}" -f $hit, $dragHit, $edgeHit, $scale)

    # 6. The native maximize-button messages toggle the window.
    [void][KhemNative]::SendMessage($handle, 0xA2, [IntPtr]9, [IntPtr]::Zero) # WM_NCLBUTTONUP / HTMAXBUTTON
    Start-Sleep -Milliseconds 500
    $zoomIn = [KhemNative]::IsZoomed($handle)
    [void][KhemNative]::SendMessage($handle, 0xA2, [IntPtr]9, [IntPtr]::Zero)
    Start-Sleep -Milliseconds 500
    $zoomOut = [KhemNative]::IsZoomed($handle)
    Add-Result "Snap maximize toggle" ($zoomIn -and -not $zoomOut) ("after first={0} after second={1}" -f $zoomIn, $zoomOut)
  } finally { Stop-App $app }
} finally {
  if ($null -ne $backup) {
    Set-Content -Path $statePath -Value $backup -Encoding UTF8 -NoNewline
  } else {
    Remove-Item -Force $statePath -ErrorAction SilentlyContinue
  }
}

$results | Format-Table -AutoSize
if ($failures.Count -gt 0) { throw ("Window-state validation failed: " + ($failures -join ", ")) }
Write-Host "All native window-state checks passed."

