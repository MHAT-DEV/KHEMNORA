# Windows UI Automation helpers for driving the packaged KHEMNORA desktop app.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes

$script:Log = New-Object System.Collections.Generic.List[string]
$script:Failures = New-Object System.Collections.Generic.List[string]

function Write-Check {
    param([string]$Name, [bool]$Ok, [string]$Detail = '')
    $line = "{0} {1}{2}" -f ($(if ($Ok) { 'PASS' } else { 'FAIL' })), $Name, ($(if ($Detail) { ": $Detail" } else { '' }))
    $script:Log.Add($line)
    Write-Host $line
    if (-not $Ok) { $script:Failures.Add($Name) }
}

function Get-AppWindow {
    param([int]$ProcessId, [int]$TimeoutSeconds = 40)
    $root = [System.Windows.Automation.AutomationElement]::RootElement
    $cond = New-Object System.Windows.Automation.PropertyCondition(
        [System.Windows.Automation.AutomationElement]::ProcessIdProperty, $ProcessId)
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    do {
        # A Tauri process owns more than one top-level window (a hidden event
        # target among them), so pick the real application window by name.
        $windows = $root.FindAll([System.Windows.Automation.TreeScope]::Children, $cond)
        foreach ($candidate in $windows) {
            if ($candidate.Current.Name -eq 'KHEMNORA' -or
                $candidate.Current.ClassName -eq 'Tauri Window') {
                return $candidate
            }
        }
        Start-Sleep -Milliseconds 500
    } while ((Get-Date) -lt $deadline)
    throw "KHEMNORA window not found for process $ProcessId"
}

function Find-ByName {
    param($Root, [string]$Name, [string]$ControlType = '')
    $conditions = New-Object System.Collections.ArrayList
    [void]$conditions.Add((New-Object System.Windows.Automation.PropertyCondition(
        [System.Windows.Automation.AutomationElement]::NameProperty, $Name)))
    if ($ControlType) {
        $type = [System.Windows.Automation.ControlType]::$ControlType
        [void]$conditions.Add((New-Object System.Windows.Automation.PropertyCondition(
            [System.Windows.Automation.AutomationElement]::ControlTypeProperty, $type)))
    }
    $cond = if ($conditions.Count -eq 1) { $conditions[0] } else {
        New-Object System.Windows.Automation.AndCondition(($conditions.ToArray()))
    }
    return $Root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $cond)
}

function Wait-ByName {
    param($Root, [string]$Name, [string]$ControlType = '', [int]$TimeoutSeconds = 25)
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    do {
        $found = Find-ByName -Root $Root -Name $Name -ControlType $ControlType
        if ($found) { return $found }
        Start-Sleep -Milliseconds 300
    } while ((Get-Date) -lt $deadline)
    throw "element not found: $Name ($ControlType)"
}

function Find-ButtonPrefix {
    param($Root, [string]$Prefix)
    $cond = New-Object System.Windows.Automation.PropertyCondition(
        [System.Windows.Automation.AutomationElement]::ControlTypeProperty,
        [System.Windows.Automation.ControlType]::Button)
    $buttons = $Root.FindAll([System.Windows.Automation.TreeScope]::Descendants, $cond)
    foreach ($button in $buttons) {
        if ($button.Current.Name.StartsWith($Prefix)) { return $button }
    }
    return $null
}

function Wait-ButtonPrefix {
    param($Root, [string]$Prefix, [int]$TimeoutSeconds = 25)
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    do {
        $found = Find-ButtonPrefix -Root $Root -Prefix $Prefix
        if ($found) { return $found }
        Start-Sleep -Milliseconds 300
    } while ((Get-Date) -lt $deadline)
    throw "button with prefix not found: $Prefix"
}

function Invoke-Element {
    param($Element)
    $name = $Element.Current.Name
    try {
        $pattern = $Element.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern)
        $pattern.Invoke()
        Start-Sleep -Milliseconds 700
        return
    } catch { }
    try {
        $pattern = $Element.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern)
        $pattern.Select()
        Start-Sleep -Milliseconds 700
        return
    } catch { }
    try {
        $pattern = $Element.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern)
        $pattern.Toggle()
        Start-Sleep -Milliseconds 700
        return
    } catch { }
    try {
        $pattern = $Element.GetCurrentPattern([System.Windows.Automation.LegacyIAccessiblePattern]::Pattern)
        $pattern.DoDefaultAction()
        Start-Sleep -Milliseconds 700
        return
    } catch { }
    throw "element '$name' supports no invokable pattern"
}

function Select-TabItem {
    param($Root, [string]$Name, [int]$TimeoutSeconds = 25)
    $tab = Wait-ByName -Root $Root -Name $Name -ControlType TabItem -TimeoutSeconds $TimeoutSeconds
    try {
        $pattern = $tab.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern)
        $pattern.Select()
    } catch {
        Invoke-Element $tab
    }
    Start-Sleep -Milliseconds 700
}

function Click-Button {
    param($Root, [string]$Name, [int]$TimeoutSeconds = 25)
    $button = Wait-ByName -Root $Root -Name $Name -ControlType Button -TimeoutSeconds $TimeoutSeconds
    Invoke-Element $button
}

function Click-ButtonPrefix {
    param($Root, [string]$Prefix, [int]$TimeoutSeconds = 25)
    $button = Wait-ButtonPrefix -Root $Root -Prefix $Prefix -TimeoutSeconds $TimeoutSeconds
    Invoke-Element $button
}

function Set-TextValue {
    param($Root, [string]$Name, [string]$Value)
    $edit = Wait-ByName -Root $Root -Name $Name -ControlType Edit
    $pattern = $edit.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern)
    $pattern.SetValue($Value)
    Start-Sleep -Milliseconds 300
}

function Measure-ByPrefix {
    param($Root, [string]$ControlType, [string]$Prefix)
    $type = [System.Windows.Automation.ControlType]::$ControlType
    $cond = New-Object System.Windows.Automation.PropertyCondition(
        [System.Windows.Automation.AutomationElement]::ControlTypeProperty, $type)
    $items = $Root.FindAll([System.Windows.Automation.TreeScope]::Descendants, $cond)
    $count = 0
    foreach ($item in $items) {
        if ($item.Current.Name.StartsWith($Prefix)) { $count++ }
    }
    return $count
}

function Measure-ByContains {
    param($Root, [string]$ControlType, [string]$Text)
    $type = [System.Windows.Automation.ControlType]::$ControlType
    $cond = New-Object System.Windows.Automation.PropertyCondition(
        [System.Windows.Automation.AutomationElement]::ControlTypeProperty, $type)
    $items = $Root.FindAll([System.Windows.Automation.TreeScope]::Descendants, $cond)
    $count = 0
    foreach ($item in $items) {
        if ($item.Current.Name.Contains($Text)) { $count++ }
    }
    return $count
}

function Find-ListItemContaining {
    param($Root, [string]$Text, [int]$TimeoutSeconds = 25)
    $cond = New-Object System.Windows.Automation.PropertyCondition(
        [System.Windows.Automation.AutomationElement]::ControlTypeProperty,
        [System.Windows.Automation.ControlType]::ListItem)
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    do {
        $items = $Root.FindAll([System.Windows.Automation.TreeScope]::Descendants, $cond)
        foreach ($item in $items) {
            if ($item.Current.Name.Contains($Text)) { return $item }
        }
        Start-Sleep -Milliseconds 300
    } while ((Get-Date) -lt $deadline)
    return $null
}

function Toggle-CheckBox {
    param($Root, [string]$Name, [int]$TimeoutSeconds = 25)
    $box = Wait-ByName -Root $Root -Name $Name -ControlType CheckBox -TimeoutSeconds $TimeoutSeconds
    $pattern = $box.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern)
    $pattern.Toggle()
    Start-Sleep -Milliseconds 500
}

function Wait-NameAbsent {
    param($Root, [string]$Name, [string]$ControlType = '', [int]$TimeoutSeconds = 25)
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    do {
        if (-not (Find-ByName -Root $Root -Name $Name -ControlType $ControlType)) { return $true }
        Start-Sleep -Milliseconds 300
    } while ((Get-Date) -lt $deadline)
    return $false
}

function Set-WindowSize {
    param($Window, [int]$Width, [int]$Height)
    if (-not ('NativeWindowSize' -as [type])) {
        Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class NativeWindowSize {
    [DllImport("user32.dll", SetLastError = true)]
    public static extern bool SetWindowPos(IntPtr hWnd, IntPtr hWndInsertAfter, int x, int y, int cx, int cy, uint flags);
}
"@
    }
    $handle = [IntPtr]$Window.Current.NativeWindowHandle
    [void][NativeWindowSize]::SetWindowPos($handle, [IntPtr]::Zero, 0, 0, $Width, $Height, 0x0002 -bor 0x0004)
    Start-Sleep -Milliseconds 800
}

function Get-WindowBrightness {
    param($Window, [string]$ScreenshotPath = '')
    Add-Type -AssemblyName System.Drawing
    $rect = $Window.Current.BoundingRectangle
    $width = [int]$rect.Width
    $height = [int]$rect.Height
    if ($width -le 0 -or $height -le 0) { throw 'window has no visible rectangle' }
    $bitmap = New-Object System.Drawing.Bitmap($width, $height)
    try {
        $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
        try {
            $graphics.CopyFromScreen([int]$rect.X, [int]$rect.Y, 0, 0, $bitmap.Size)
        } finally {
            $graphics.Dispose()
        }
        if ($ScreenshotPath) { $bitmap.Save($ScreenshotPath, [System.Drawing.Imaging.ImageFormat]::Png) }
        $sum = 0.0
        $count = 0
        for ($y = 0; $y -lt $height; $y += 8) {
            for ($x = 0; $x -lt $width; $x += 8) {
                $pixel = $bitmap.GetPixel($x, $y)
                $sum += (0.2126 * $pixel.R + 0.7152 * $pixel.G + 0.0722 * $pixel.B)
                $count++
            }
        }
        if ($count -eq 0) { return 0.0 }
        return $sum / $count
    } finally {
        $bitmap.Dispose()
    }
}

function Get-AllElements {
    param($Root)
    return $Root.FindAll([System.Windows.Automation.TreeScope]::Descendants,
        [System.Windows.Automation.Condition]::TrueCondition)
}

function Test-TextLike {
    param($Root, [string]$Pattern)
    foreach ($element in Get-AllElements $Root) {
        if ($element.Current.Name -match $Pattern) { return $true }
    }
    return $false
}

function Wait-TextLike {
    param($Root, [string]$Pattern, [int]$TimeoutSeconds = 25)
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    do {
        if (Test-TextLike -Root $Root -Pattern $Pattern) { return $true }
        Start-Sleep -Milliseconds 400
    } while ((Get-Date) -lt $deadline)
    return $false
}

function Assert-TextLike {
    param($Root, [string]$Pattern, [string]$Name = '', [int]$TimeoutSeconds = 25)
    $ok = Wait-TextLike -Root $Root -Pattern $Pattern -TimeoutSeconds $TimeoutSeconds
    Write-Check -Name ($(if ($Name) { $Name } else { "text matches /$Pattern/" })) -Ok $ok
    return $ok
}

function Assert-TextAbsent {
    param($Root, [string]$Pattern, [string]$Name)
    $present = Test-TextLike -Root $Root -Pattern $Pattern
    Write-Check -Name $Name -Ok (-not $present) -Detail $(if ($present) { "unexpected /$Pattern/" } else { '' })
}

function Dump-Tree {
    param($Root, [string]$Path)
    Get-AllElements $Root |
        ForEach-Object { "{0} | {1}" -f $_.Current.ControlType.ProgrammaticName, $_.Current.Name } |
        Set-Content -Encoding utf8 $Path
}

function Start-TestApp {
    param([string]$Executable, [string]$Vault)
    $env:KHEMNORA_VAULT = $Vault
    try {
        $process = Start-Process -FilePath $Executable -PassThru
    } finally {
        Remove-Item Env:KHEMNORA_VAULT -ErrorAction SilentlyContinue
    }
    $window = Get-AppWindow -ProcessId $process.Id
    return @{ Process = $process; Window = $window }
}

function Stop-TestApp {
    param($App)
    if ($App.Process -and -not $App.Process.HasExited) {
        Stop-Process -Id $App.Process.Id -Force -ErrorAction SilentlyContinue
        [void]$App.Process.WaitForExit(5000)
    }
    Start-Sleep -Seconds 1
}

# Ask the real window to close and wait for the process to exit. Returns $true
# only when shutdown completed inside the timeout; a hung app stays inspectable
# and the caller decides whether to force-kill it during cleanup.
function Close-TestApp {
    param($App, [int]$TimeoutSeconds = 30)
    if (-not $App.Process) { return $true }
    if ($App.Process.HasExited) { return $true }
    $requested = $false
    try {
        $pattern = $App.Window.GetCurrentPattern(
            [System.Windows.Automation.WindowPattern]::Pattern)
        $pattern.Close()
        $requested = $true
    } catch { }
    if (-not $requested) {
        $requested = $App.Process.CloseMainWindow()
    }
    if (-not $requested) { return $false }
    return $App.Process.WaitForExit($TimeoutSeconds * 1000)
}

function Test-ProcessRunning {
    param([int]$ProcessId)
    try {
        $process = Get-Process -Id $ProcessId -ErrorAction Stop
        return -not $process.HasExited
    } catch {
        return $false
    }
}

function Write-Report {
    param([string]$Path)
    $summary = if ($script:Failures.Count -eq 0) { 'ALL CHECKS PASSED' } else { "FAILURES: $($script:Failures -join ', ')" }
    @($script:Log) + @('', $summary) | Set-Content -Encoding utf8 $Path
    Write-Host $summary
    if ($script:Failures.Count -gt 0) { exit 1 }
}
