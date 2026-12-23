#Requires -Version 5.1
<#
.SYNOPSIS
    Tauri `bundle.windows.signCommand` entry point for Authenticode.

.DESCRIPTION
    Tauri appends the installer path to the configured sign command. This
    script signs every supplied path with the certificate already imported in
    Cert:\CurrentUser\My and verifies the result before returning success.

    Authenticode must run here, during bundling: Tauri creates the updater
    `.sig` after this command, so the updater signature covers the signed
    installer. Signing an installer afterwards would invalidate its updater
    signature.

.PARAMETER Path
    Installer paths, supplied by Tauri.
#>
[CmdletBinding()]
param(
    [string]$Thumbprint = $env:KHEMNORA_SIGNING_THUMBPRINT,
    [string]$TimestampUrl = $(if ($env:KHEMNORA_TIMESTAMP_URL) { $env:KHEMNORA_TIMESTAMP_URL } else { 'http://timestamp.digicert.com' }),
    [switch]$NoTimestamp,
    [Parameter(ValueFromRemainingArguments)][string[]]$Path
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

if (-not $Path -or $Path.Count -eq 0) {
    throw 'No installer path was supplied by Tauri.'
}
if ([string]::IsNullOrWhiteSpace($Thumbprint)) {
    throw 'KHEMNORA_SIGNING_THUMBPRINT is required for Authenticode signing.'
}

$signArguments = @{
    Path         = $Path
    Thumbprint   = $Thumbprint
    TimestampUrl = $TimestampUrl
}
if ($NoTimestamp) { $signArguments.NoTimestamp = $true }
& (Join-Path $PSScriptRoot 'sign-windows.ps1') @signArguments

$verifyArguments = @{
    Path        = $Path
    Thumbprint  = $Thumbprint
}
if (-not $NoTimestamp) { $verifyArguments.RequireTimestamp = $true }
& (Join-Path $PSScriptRoot 'verify-windows-signature.ps1') @verifyArguments
