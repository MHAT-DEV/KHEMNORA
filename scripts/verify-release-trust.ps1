#Requires -Version 5.1
<#
.SYNOPSIS
    Fail-closed preflight and artifact verification for a KHEMNORA release.

.DESCRIPTION
    Two modes, usable together:

    -RequireSigningKey
        Refuses to continue when TAURI_SIGNING_PRIVATE_KEY is absent or does
        not decode to a minisign secret key. The key is never printed.

    -Manifest <latest.json> -Artifacts <dir> -Version <version>
        Builds SHA256SUMS.txt from the downloaded release assets and verifies
        every Windows updater entry (signature from the configured public key,
        artifact presence, checksum). Nothing is published by this script.

.PARAMETER Verifier
    Path to the khem-release-trust executable
    (cargo build --release -p khemnora-desktop --bin khem-release-trust).
#>
[CmdletBinding()]
param(
    [string]$Config = 'apps/desktop/src-tauri/tauri.conf.json',
    [string]$Manifest = '',
    [string]$Artifacts = '',
    [string]$Version = '',
    [string]$Verifier = 'target/release/khem-release-trust.exe',
    [switch]$RequireSigningKey
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

function Fail([string]$Message) { throw "release trust: $Message" }

if (-not (Test-Path -LiteralPath $Config)) { Fail "configuration not found: $Config" }
$configJson = Get-Content -LiteralPath $Config -Raw | ConvertFrom-Json
$pubkey = $configJson.plugins.updater.pubkey
if ([string]::IsNullOrWhiteSpace($pubkey)) {
    Fail "tauri.conf.json has no updater public key; updater artifacts cannot be trusted"
}
$endpoints = @($configJson.plugins.updater.endpoints)
if ($endpoints.Count -eq 0 -or ($endpoints | Where-Object { $_ -notmatch '^https://' })) {
    Fail "every updater endpoint must be https"
}

if ($RequireSigningKey) {
    $key = $env:TAURI_SIGNING_PRIVATE_KEY
    if ([string]::IsNullOrWhiteSpace($key)) {
        Fail "TAURI_SIGNING_PRIVATE_KEY is not configured; refusing to build updater artifacts"
    }
    $material = $key.Trim()
    if ($material -notmatch 'untrusted comment:') {
        try {
            $material = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($material))
        }
        catch {
            Fail "TAURI_SIGNING_PRIVATE_KEY is neither minisign key material nor its base64 encoding"
        }
    }
    if ($material -notmatch 'untrusted comment:' -or $material -notmatch 'secret key') {
        Fail "TAURI_SIGNING_PRIVATE_KEY does not contain a minisign secret key"
    }
    if ([string]::IsNullOrWhiteSpace($env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD)) {
        Write-Warning 'TAURI_SIGNING_PRIVATE_KEY_PASSWORD is empty; only unencrypted keys can be used.'
    }
    Write-Host 'updater signing key: present and well-formed (contents not shown)'
}

if ($Manifest -or $Artifacts -or $Version) {
    if (-not $Manifest -or -not $Artifacts -or -not $Version) {
        Fail 'artifact verification needs -Manifest, -Artifacts and -Version together'
    }
    if (-not (Test-Path -LiteralPath $Manifest)) { Fail "manifest not found: $Manifest" }
    if (-not (Test-Path -LiteralPath $Artifacts)) { Fail "artifact directory not found: $Artifacts" }
    if (-not (Test-Path -LiteralPath $Verifier)) {
        Fail "verifier not found at $Verifier; build it with: cargo build --release -p khemnora-desktop --bin khem-release-trust"
    }

    $checksumPath = Join-Path $Artifacts 'SHA256SUMS.txt'
    Get-ChildItem -LiteralPath $Artifacts -File |
        Where-Object { $_.Name -notin @('SHA256SUMS.txt', 'latest.json') -and $_.Extension -ne '.sig' } |
        Sort-Object Name |
        ForEach-Object {
            $hash = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLower()
            "$hash  $($_.Name)"
        } | Set-Content -LiteralPath $checksumPath -Encoding ascii

    & $Verifier --manifest $Manifest --version $Version --artifacts $Artifacts --checksums $checksumPath --config $Config
    if ($LASTEXITCODE -ne 0) { Fail "updater artifact verification failed (exit $LASTEXITCODE)" }
    Write-Host "updater artifacts verified; checksums written to $checksumPath"
}
