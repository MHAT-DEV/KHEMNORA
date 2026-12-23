#Requires -Version 5.1
<#
.SYNOPSIS
    Verify Authenticode signatures on KHEMNORA Windows artifacts.

.DESCRIPTION
    Checks that every file is signed, that the signer is the expected
    certificate (when a thumbprint is supplied), and optionally that the
    signature is timestamped and chains to a trusted root.

    A self-signed development certificate produces Status=UnknownError or
    UntrustedRoot. That is reported honestly: -RequireTrusted is what turns the
    chain result into a failure for a production release.

.PARAMETER Path
    One or more files to inspect.

.PARAMETER Thumbprint
    Expected SHA-1 signer thumbprint. Defaults to
    $env:KHEMNORA_SIGNING_THUMBPRINT when set.

.PARAMETER RequireTimestamp
    Fail when an RFC 3161 timestamp countersignature is absent.

.PARAMETER RequireTrusted
    Fail unless the signature status is Valid (trusted chain and unmodified
    file). Use this for production releases, never to describe a self-signed
    development build as trusted.

.EXAMPLE
    ./scripts/verify-windows-signature.ps1 -Path dist/release/KHEMNORA_0.4.20_x64-setup.exe -RequireTimestamp -RequireTrusted
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory, ValueFromPipeline)][string[]]$Path,
    [string]$Thumbprint = $env:KHEMNORA_SIGNING_THUMBPRINT,
    [switch]$RequireTimestamp,
    [switch]$RequireTrusted
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$failures = [System.Collections.Generic.List[string]]::new()
foreach ($file in $Path) {
    if (-not (Test-Path -LiteralPath $file)) {
        $failures.Add("missing file: $file")
        continue
    }
    $resolved = (Resolve-Path -LiteralPath $file).Path
    $signature = Get-AuthenticodeSignature -LiteralPath $resolved
    $signer = $signature.SignerCertificate

    "{0}" -f (Split-Path -Leaf $resolved) | Write-Host
    "    Status:    $($signature.Status)" | Write-Host
    if ($signer) {
        "    Signer:    $($signer.Subject)" | Write-Host
        "    Thumbprint:$($signer.Thumbprint)" | Write-Host
    }
    else {
        "    Signer:    (none)" | Write-Host
    }
    if ($signature.TimeStamperCertificate) {
        "    Timestamp: $($signature.TimeStamperCertificate.Subject)" | Write-Host
    }
    else {
        "    Timestamp: (none)" | Write-Host
    }

    if ($signature.Status -eq 'NotSigned' -or -not $signer) {
        $failures.Add("$resolved is not signed")
        continue
    }
    if ($Thumbprint -and $signer.Thumbprint -ne $Thumbprint) {
        $failures.Add("$resolved was signed by $($signer.Thumbprint), expected $Thumbprint")
    }
    if ($RequireTimestamp -and -not $signature.TimeStamperCertificate) {
        $failures.Add("$resolved has no timestamp")
    }
    if ($RequireTrusted -and $signature.Status -ne 'Valid') {
        $failures.Add("$resolved is not trusted: status $($signature.Status)")
    }
}

if ($failures.Count -gt 0) {
    throw ("signature verification failed:`n - " + ($failures -join "`n - "))
}
Write-Host 'All requested signature checks passed.' -ForegroundColor Green
