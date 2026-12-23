#Requires -Version 5.1
<#
.SYNOPSIS
    Start the isolated installer lifecycle run inside Windows Sandbox.

.DESCRIPTION
    Generates a temporary .wsb that maps the repository read-only and a
    writable report directory, then starts WindowsSandbox.exe. Refuses to run
    when the Sandbox feature is not available.

    Installer and previous-MSI directories outside the repository are mapped
    read-only as well, so upgrade runs do not need the artifacts copied into
    the repository.

    This is infrastructure for a disposable machine. It is not executed on the
    shared developer profile.
#>
[CmdletBinding()]
param(
    [string]$OutputDir = (Join-Path $env:TEMP ('khem-installer-isolated-' + (Get-Date -Format 'yyyyMMdd-HHmmss'))),
    [string]$InstallerDir = '',
    [string]$PreviousMsi = '',
    [switch]$ConfirmDestructive
)
$ErrorActionPreference = 'Stop'
if (-not $ConfirmDestructive) {
    throw 'Refusing to start a lifecycle run that installs, interrupts and uninstalls KHEMNORA without -ConfirmDestructive.'
}
$repo = (Resolve-Path -LiteralPath (Split-Path -Parent (Split-Path -Parent $PSScriptRoot))).Path
$sandbox = Join-Path $env:SystemRoot 'System32\WindowsSandbox.exe'
if (-not (Test-Path -LiteralPath $sandbox)) {
    throw @'
Windows Sandbox is not available. Enable the Containers-DisposableClientVM
feature as an administrator, or use a disposable VM. Runtime installer tests
are BLOCKED on this machine.
'@
}
New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$OutputDir = (Resolve-Path -LiteralPath $OutputDir).Path

# Host directory -> sandbox directory. The repository is always first.
$mappings = [ordered]@{ $repo = 'C:\KHEMNORA' }
$installerSandbox = 'C:\KHEMNORA\dist\release'
$previousArgument = ''

function Get-SandboxDirectory {
    param([string]$HostDirectory, [string]$Fallback)
    $full = (Resolve-Path -LiteralPath $HostDirectory).Path
    if ($full.StartsWith($repo, [StringComparison]::OrdinalIgnoreCase)) {
        return 'C:\KHEMNORA' + $full.Substring($repo.Length)
    }
    if (-not $mappings.Contains($full)) { $mappings[$full] = $Fallback }
    return $mappings[$full]
}

if ($InstallerDir) {
    $installerSandbox = Get-SandboxDirectory -HostDirectory $InstallerDir -Fallback 'C:\KHEMNORA-INSTALLERS'
}
if ($PreviousMsi) {
    $previousFull = (Resolve-Path -LiteralPath $PreviousMsi).Path
    $previousDir = Get-SandboxDirectory -HostDirectory (Split-Path -Parent $previousFull) -Fallback 'C:\KHEMNORA-PREVIOUS'
    $previousArgument = " -PreviousMsi '{0}'" -f (Join-Path $previousDir (Split-Path -Leaf $previousFull))
}

$installerArgument = " -InstallerDir '$installerSandbox'"
$wsb = Join-Path $env:TEMP ('khemnora-lifecycle-' + [guid]::NewGuid().ToString('N') + '.wsb')
$mappedFolders = ($mappings.GetEnumerator() | ForEach-Object {
    $hostFolder = [Security.SecurityElement]::Escape($_.Key)
    $sandboxFolder = [Security.SecurityElement]::Escape($_.Value)
    @"
    <MappedFolder>
      <HostFolder>$hostFolder</HostFolder>
      <SandboxFolder>$sandboxFolder</SandboxFolder>
      <ReadOnly>true</ReadOnly>
    </MappedFolder>
"@
}) -join ''
$outputEscaped = [Security.SecurityElement]::Escape($OutputDir)
$config = @"
<Configuration>
  <Networking>Enable</Networking>
  <MappedFolders>
$mappedFolders
    <MappedFolder>
      <HostFolder>$outputEscaped</HostFolder>
      <SandboxFolder>C:\KHEMNORA-OUTPUT</SandboxFolder>
      <ReadOnly>false</ReadOnly>
    </MappedFolder>
  </MappedFolders>
  <LogonCommand>
    <Command>powershell.exe -NoProfile -ExecutionPolicy Bypass -File C:\KHEMNORA\scripts\installer\isolated-lifecycle.ps1 -ConfirmDisposable -ConfirmDestructive -OutputDir C:\KHEMNORA-OUTPUT$installerArgument$previousArgument</Command>
  </LogonCommand>
</Configuration>
"@
$config | Set-Content -LiteralPath $wsb -Encoding utf8
Write-Host "Starting Windows Sandbox with $wsb"
Write-Host "Reports will appear in $OutputDir"
Start-Process -FilePath $sandbox -ArgumentList "`"$wsb`""
