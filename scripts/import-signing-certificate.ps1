#Requires -Version 5.1
<#
.SYNOPSIS
    Import a base64 PFX code-signing certificate into the current user store.

.DESCRIPTION
    Used by CI to make the Authenticode certificate available to signtool
    without ever writing the PFX or its password to disk permanently or to a
    log. The decoded PFX exists briefly in the process temp directory and is
    deleted in a finally block.

    Secret inputs come from the environment:
      WINDOWS_SIGNING_PFX_BASE64
      WINDOWS_SIGNING_PFX_PASSWORD

    The thumbprint is written to GITHUB_OUTPUT when that variable is set.

.PARAMETER PfxBase64
    Base64-encoded PFX. Defaults to $env:WINDOWS_SIGNING_PFX_BASE64.

.PARAMETER Password
    PFX password. Defaults to $env:WINDOWS_SIGNING_PFX_PASSWORD.

.PARAMETER Remove
    Remove the imported certificate instead of importing it. Requires
    -Thumbprint (or KHEMNORA_SIGNING_THUMBPRINT).

.PARAMETER Thumbprint
    Thumbprint for -Remove.
#>
[CmdletBinding(DefaultParameterSetName = 'Import')]
param(
    [Parameter(ParameterSetName = 'Import')][string]$PfxBase64 = $env:WINDOWS_SIGNING_PFX_BASE64,
    [Parameter(ParameterSetName = 'Import')][string]$Password = $env:WINDOWS_SIGNING_PFX_PASSWORD,
    [Parameter(ParameterSetName = 'Remove', Mandatory)][switch]$Remove,
    [Parameter(ParameterSetName = 'Remove')][string]$Thumbprint = $env:KHEMNORA_SIGNING_THUMBPRINT
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

if ($Remove) {
    if ([string]::IsNullOrWhiteSpace($Thumbprint)) { throw 'Thumbprint is required with -Remove.' }
    $path = "Cert:\CurrentUser\My\$Thumbprint"
    if (Test-Path -LiteralPath $path) {
        Remove-Item -LiteralPath $path
        Write-Host "Removed certificate $Thumbprint from Cert:\CurrentUser\My."
    }
    else {
        Write-Host "Certificate $Thumbprint is not present."
    }
    return
}

if ([string]::IsNullOrWhiteSpace($PfxBase64)) {
    throw 'WINDOWS_SIGNING_PFX_BASE64 (or -PfxBase64) is required.'
}
if ([string]::IsNullOrWhiteSpace($Password)) {
    throw 'WINDOWS_SIGNING_PFX_PASSWORD (or -Password) is required.'
}

$temp = Join-Path $env:TEMP ("khemnora-signing-{0}.pfx" -f [guid]::NewGuid().ToString('N'))
try {
    [IO.File]::WriteAllBytes($temp, [Convert]::FromBase64String($PfxBase64.Trim()))
    $secure = ConvertTo-SecureString -String $Password -AsPlainText -Force
    $certificate = Import-PfxCertificate -FilePath $temp -CertStoreLocation Cert:\CurrentUser\My -Password $secure
    if (-not $certificate -or -not $certificate.HasPrivateKey) {
        throw 'The imported certificate has no private key.'
    }
    $codesigning = $certificate.Extensions | Where-Object { $_.Oid.Value -eq '1.3.6.1.5.5.7.3.3' }
    if (-not $codesigning) {
        throw 'The imported certificate has no Code Signing EKU.'
    }
    Write-Host "Imported code-signing certificate $($certificate.Thumbprint) ($($certificate.Subject)), expires $($certificate.NotAfter)."
    if ($env:GITHUB_OUTPUT) {
        "thumbprint=$($certificate.Thumbprint)" | Add-Content -LiteralPath $env:GITHUB_OUTPUT
    }
}
finally {
    if (Test-Path -LiteralPath $temp) { Remove-Item -LiteralPath $temp -Force }
}
