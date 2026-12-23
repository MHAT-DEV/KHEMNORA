#Requires -Version 5.1
<#
.SYNOPSIS
    Start the isolated installer lifecycle run inside Windows Sandbox.

.DESCRIPTION
    Generates a temporary .wsb that maps the repository read-only and a
    writable report directory, then starts WindowsSandbox.exe. Refuses to run
    when the Sandbox feature is not available.

    This is infrastructure for a disposable machine. It is not executed on the
    shared developer profile.
#>
[CmdletBinding()]
param(
    [string]$OutputDir = (Join-Path $env:TEMP ('khem-installer-isolated-' + (Get-Date -Format 'yyyyMMdd-HHmmss'))),
    [string]$InstallerDir = ''
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$sandbox = Join-Path $env:SystemRoot 'System32\WindowsSandbox.exe'
if (-not (Test-Path -LiteralPath $sandbox)) {
    throw @'
Windows Sandbox is not available. Enable the Containers-DisposableClientVM
feature as an administrator, or use a disposable VM. Runtime installer tests
are BLOCKED on this machine.
'@
}
New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$installerArgument = if ($InstallerDir) { " -InstallerDir '$InstallerDir'" } else { '' }
$wsb = Join-Path $env:TEMP ('khemnora-lifecycle-' + [guid]::NewGuid().ToString('N') + '.wsb')
$config = @"
<Configuration>
  <Networking>Enable</Networking>
  <MappedFolders>
    <MappedFolder>
      <HostFolder>$repo</HostFolder>
      <SandboxFolder>C:\KHEMNORA</SandboxFolder>
      <ReadOnly>true</ReadOnly>
    </MappedFolder>
    <MappedFolder>
      <HostFolder>$OutputDir</HostFolder>
      <SandboxFolder>C:\KHEMNORA-OUTPUT</SandboxFolder>
      <ReadOnly>false</ReadOnly>
    </MappedFolder>
  </MappedFolders>
  <LogonCommand>
    <Command>powershell.exe -NoProfile -ExecutionPolicy Bypass -File C:\KHEMNORA\scripts\installer\isolated-lifecycle.ps1 -ConfirmDisposable -OutputDir C:\KHEMNORA-OUTPUT$installerArgument</Command>
  </LogonCommand>
</Configuration>
"@
$config | Set-Content -LiteralPath $wsb -Encoding utf8
Write-Host "Starting Windows Sandbox with $wsb"
Write-Host "Reports will appear in $OutputDir"
Start-Process -FilePath $sandbox -ArgumentList "`"$wsb`""
