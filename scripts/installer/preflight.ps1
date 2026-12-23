#Requires -Version 5.1
<#
.SYNOPSIS
    Read-only report of whether this machine can run destructive installer tests.

.DESCRIPTION
    Never installs, uninstalls, edits the registry or touches a vault. It only
    answers: is this session disposable, and is a KHEMNORA installation or vault
    already present here?

    Exit code 0 means a disposable environment was detected and no existing
    installation was found in this profile. Exit code 2 means BLOCKED; the
    reasons are printed and written to the JSON report.

.PARAMETER Json
    Optional path for the machine-readable report.
#>
[CmdletBinding()]
param(
    [string]$Json = ''
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object Security.Principal.WindowsPrincipal($identity)
$isAdmin = $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)

function Get-KhemnoraInstall {
    $keys = @(
        'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*',
        'HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*',
        'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*'
    )
    foreach ($key in $keys) {
        Get-ItemProperty $key -ErrorAction SilentlyContinue |
            Where-Object { $_.DisplayName -like 'KHEMNORA*' } |
            Select-Object DisplayName, DisplayVersion, InstallLocation, WindowsInstaller
    }
}

$installs = @(Get-KhemnoraInstall)
$sandbox = Join-Path $env:SystemRoot 'System32\WindowsSandbox.exe'
$hasSandbox = Test-Path -LiteralPath $sandbox
$disposableMarker = $env:KHEMNORA_DISPOSABLE -eq '1'
$sandboxUser = $env:USERNAME -eq 'WDAGUtilityAccount'
$vmServices = @(Get-Service vmcompute, HvHost -ErrorAction SilentlyContinue | Where-Object Status -eq 'Running')
$computer = Get-CimInstance Win32_ComputerSystem
$vmModel = "$($computer.Manufacturer) $($computer.Model)".Trim()
$looksLikeVm = $vmModel -match 'VirtualBox|VMware|Virtual Machine|Hyper-V|QEMU|Xen|KVM'

$vaultPaths = @(
    (Join-Path $env:APPDATA 'KHEMNORA'),
    (Join-Path $env:APPDATA 'dev.khemnora.desktop'),
    (Join-Path $env:LOCALAPPDATA 'KHEMNORA'),
    (Join-Path $env:USERPROFILE '.khemnora-updater')
) | ForEach-Object { [pscustomobject]@{ path = $_; exists = Test-Path -LiteralPath $_ } }

$installerDir = Join-Path $repo 'dist\release'
$installers = @(Get-ChildItem -LiteralPath $installerDir -File -ErrorAction SilentlyContinue |
    Where-Object { $_.Extension -in @('.msi', '.exe') -and $_.Name -like 'KHEMNORA_*' } |
    Select-Object Name, Length)

$reasons = [System.Collections.Generic.List[string]]::new()
if (-not ($sandboxUser -or $disposableMarker)) {
    $reasons.Add('this session is not marked disposable (no Windows Sandbox user, KHEMNORA_DISPOSABLE is not 1)')
}
if ($installs.Count -gt 0) {
    $reasons.Add("an existing KHEMNORA installation is registered in this profile: " +
        (($installs | ForEach-Object { "$($_.DisplayName) $($_.DisplayVersion)" }) -join ', '))
}
if (-not ($sandboxUser -or $disposableMarker -or $looksLikeVm)) {
    $reasons.Add('this session is not a Windows Sandbox, marked disposable VM session or detected virtual machine')
}

$report = [pscustomobject]@{
    user = $identity.Name
    administrator = $isAdmin
    disposable_marker = $disposableMarker
    sandbox_user = $sandboxUser
    windows_sandbox_available = $hasSandbox
    vm_services_running = @($vmServices | ForEach-Object Name)
    computer_model = $vmModel
    looks_like_vm = $looksLikeVm
    existing_installations = $installs
    vault_paths = $vaultPaths
    local_installers = $installers
    blocked = $reasons.Count -gt 0
    reasons = @($reasons)
    checked_at = (Get-Date).ToUniversalTime().ToString('o')
}

$report | ConvertTo-Json -Depth 6
if ($Json) {
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $Json) | Out-Null
    $report | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $Json -Encoding utf8
    Write-Host "preflight report: $Json"
}
if ($report.blocked) {
    Write-Host ''
    Write-Host 'BLOCKED: installer lifecycle tests must not run in this session.' -ForegroundColor Yellow
    $report.reasons | ForEach-Object { Write-Host " - $_" }
    exit 2
}
Write-Host 'Isolation preflight passed: disposable session and no existing installation.' -ForegroundColor Green
