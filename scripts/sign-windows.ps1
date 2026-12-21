#Requires -Version 5.1
<#
.SYNOPSIS
    Authenticode-sign KHEMNORA Windows artifacts with the development or
    production code-signing certificate already installed in the user store.

.DESCRIPTION
    The private key never appears in this repository or on the command line:
    SignTool selects it from the certificate store by thumbprint.

    A self-signed development certificate produces a valid signature whose
    chain is not publicly trusted. Windows will display the KHEMNORA publisher
    name but still warn about an unknown/untrusted publisher until a publicly
    trusted code-signing certificate is used.

.PARAMETER Path
    One or more files to sign (EXE, MSI, DLL).

.PARAMETER Thumbprint
    SHA-1 thumbprint of the code-signing certificate. Defaults to
    $env:KHEMNORA_SIGNING_THUMBPRINT.

.PARAMETER TimestampUrl
    RFC 3161 timestamp server. Defaults to $env:KHEMNORA_TIMESTAMP_URL or the
    DigiCert timestamp service.

.EXAMPLE
    ./scripts/sign-windows.ps1 -Path dist/release/KHEMNORA_0.2.1_x64-setup.exe
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory, ValueFromPipeline)][string[]]$Path,
    [string]$Thumbprint = $env:KHEMNORA_SIGNING_THUMBPRINT,
    [string]$TimestampUrl = $(if ($env:KHEMNORA_TIMESTAMP_URL) { $env:KHEMNORA_TIMESTAMP_URL } else { 'http://timestamp.digicert.com' }),
    [switch]$NoTimestamp
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

if ([string]::IsNullOrWhiteSpace($Thumbprint)) {
    throw "No code-signing certificate thumbprint. Set KHEMNORA_SIGNING_THUMBPRINT."
}
$certificate = Get-ChildItem Cert:\CurrentUser\My | Where-Object Thumbprint -eq $Thumbprint
if (-not $certificate -or -not $certificate.HasPrivateKey) {
    throw "The code-signing certificate $Thumbprint with a private key is not in Cert:\CurrentUser\My."
}

function Find-SignTool {
    $command = Get-Command signtool.exe -ErrorAction SilentlyContinue
    if ($command) { return $command.Source }
    $kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
    if (Test-Path -LiteralPath $kits) {
        return Get-ChildItem -LiteralPath $kits -Directory |
            Sort-Object Name -Descending |
            ForEach-Object { Join-Path $_.FullName 'x64\signtool.exe' } |
            Where-Object { Test-Path -LiteralPath $_ } |
            Select-Object -First 1
    }
    return $null
}

$signTool = Find-SignTool
if (-not $signTool) {
    throw "signtool.exe was not found. Install the Windows SDK signing tools."
}

foreach ($file in $Path) {
    $resolved = (Resolve-Path -LiteralPath $file).Path
    Write-Host "==> Signing $resolved"
    if ($NoTimestamp) {
        & $signTool sign /sha1 $Thumbprint /fd SHA256 /v $resolved
    }
    else {
        & $signTool sign /sha1 $Thumbprint /fd SHA256 /td SHA256 /tr $TimestampUrl /v $resolved
    }
    if ($LASTEXITCODE -ne 0) {
        throw "signtool failed for $resolved (exit $LASTEXITCODE)."
    }

    $signature = Get-AuthenticodeSignature -LiteralPath $resolved
    if ($signature.Status -eq 'NotSigned') {
        throw "$resolved is still unsigned."
    }
    if (-not $signature.SignerCertificate -or $signature.SignerCertificate.Thumbprint -ne $Thumbprint) {
        throw "$resolved was signed by an unexpected certificate."
    }
    if (-not $NoTimestamp -and -not $signature.TimeStamperCertificate) {
        throw "$resolved has no timestamp; the signature would expire with the certificate."
    }
    Write-Host ("    Publisher: {0}" -f $signature.SignerCertificate.Subject)
    Write-Host ("    Status:    {0} (a self-signed chain is expected to be untrusted)" -f $signature.Status)
    if ($signature.TimeStamperCertificate) {
        Write-Host ("    Timestamp: {0}" -f $signature.TimeStamperCertificate.Subject)
    }
    else {
        Write-Warning "No timestamp: this signature is only valid while the certificate is valid."
    }
}
