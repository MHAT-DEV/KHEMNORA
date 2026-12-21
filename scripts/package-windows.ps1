#Requires -Version 5.1
<#
.SYNOPSIS
    Build the KHEMNORA Windows release and collect its artifacts.

.DESCRIPTION
    Runs the workspace tests (unless -SkipTests), builds the release CLI, builds
    the desktop frontend and the Tauri release executable (and installers unless
    -NoBundle), then copies every produced artifact into dist/release/ and prints
    a summary with sizes.

    Any failing step aborts the script with a non-zero exit code.

.PARAMETER SkipTests
    Skip `cargo test --workspace`.

.PARAMETER NoBundle
    Pass `--no-bundle` to the Tauri build: produce only the desktop executable,
    no MSI/NSIS installer.

.EXAMPLE
    ./scripts/package-windows.ps1

.EXAMPLE
    ./scripts/package-windows.ps1 -SkipTests -NoBundle
#>
[CmdletBinding()]
param(
    [switch]$SkipTests,
    [switch]$NoBundle,
    [switch]$Sign,
    [string]$SigningThumbprint = $env:KHEMNORA_SIGNING_THUMBPRINT,
    [string]$TimestampUrl = $(if ($env:KHEMNORA_TIMESTAMP_URL) { $env:KHEMNORA_TIMESTAMP_URL } else { 'http://timestamp.digicert.com' }),
    [switch]$NoTimestamp
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$repoRoot = Split-Path -Parent $PSScriptRoot
$desktopDir = Join-Path $repoRoot "apps\desktop"
$distDir = Join-Path $repoRoot "dist\release"
$releaseDir = Join-Path $repoRoot "target\release"
$bundleDir = Join-Path $releaseDir "bundle"
$appVersion = (Get-Content -LiteralPath (Join-Path $desktopDir "src-tauri\tauri.conf.json") -Raw |
    ConvertFrom-Json).version

function Invoke-NativeStep {
    param(
        [Parameter(Mandatory)][string]$Name,
        [Parameter(Mandatory)][string]$WorkingDirectory,
        [Parameter(Mandatory)][string]$FilePath,
        [string[]]$Arguments = @()
    )

    Write-Host ""
    Write-Host "==> $Name" -ForegroundColor Cyan
    Write-Host "    $FilePath $($Arguments -join ' ')"

    Push-Location -LiteralPath $WorkingDirectory
    try {
        & $FilePath @Arguments
        $exitCode = $LASTEXITCODE
    }
    finally {
        Pop-Location
    }

    if ($exitCode -ne 0) {
        throw "$Name failed (exit code $exitCode)."
    }
}

Write-Host "KHEMNORA Windows release packaging" -ForegroundColor Green
Write-Host "Repository: $repoRoot"

if (-not $SkipTests) {
    Invoke-NativeStep -Name "Rust workspace tests" -WorkingDirectory $repoRoot `
        -FilePath "cargo" -Arguments @("test", "--workspace")
}
else {
    Write-Host ""
    Write-Host "==> Rust workspace tests skipped (-SkipTests)" -ForegroundColor Yellow
}

if ($Sign -and [string]::IsNullOrWhiteSpace($SigningThumbprint)) {
    throw "Signing was requested but KHEMNORA_SIGNING_THUMBPRINT is not set."
}

Invoke-NativeStep -Name "Release build: khem CLI" -WorkingDirectory $repoRoot `
    -FilePath "cargo" -Arguments @("build", "--release", "-p", "khemnora-cli")

if ($Sign) {
    $signArgs = @{
        Path         = (Join-Path $releaseDir "khem.exe")
        Thumbprint   = $SigningThumbprint
        TimestampUrl = $TimestampUrl
    }
    if ($NoTimestamp) { $signArgs.NoTimestamp = $true }
    & (Join-Path $PSScriptRoot "sign-windows.ps1") @signArgs
    if ($LASTEXITCODE -ne 0) { throw "Signing the CLI failed." }
}

# Bundle the CLI with the desktop installer. The resource path is resolved by
# the desktop backend at runtime (resource_dir/binaries/khem.exe).
$cliBundleDir = Join-Path $desktopDir "src-tauri\binaries"
New-Item -ItemType Directory -Force -Path $cliBundleDir | Out-Null
Copy-Item -LiteralPath (Join-Path $releaseDir "khem.exe") `
    -Destination (Join-Path $cliBundleDir "khem.exe") -Force

Invoke-NativeStep -Name "Desktop frontend production build" -WorkingDirectory $desktopDir `
    -FilePath "npm" -Arguments @("run", "build")

$tauriArguments = @("run", "tauri", "build")
$tauriBuildArguments = @()
if ($NoBundle) {
    $tauriBuildArguments += "--no-bundle"
}
$updaterArtifacts = -not [string]::IsNullOrWhiteSpace($env:TAURI_SIGNING_PRIVATE_KEY)
$configOverride = @{ bundle = @{} }
if (-not $updaterArtifacts) {
    Write-Host ""
    Write-Host "TAURI_SIGNING_PRIVATE_KEY is not set: skipping updater artifacts for this local build." -ForegroundColor Yellow
    $configOverride.bundle.createUpdaterArtifacts = $false
}
if ($Sign) {
    $signTool = Get-ChildItem (Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin') -Recurse -Filter signtool.exe -ErrorAction SilentlyContinue |
        Where-Object FullName -like '*\x64\signtool.exe' |
        Sort-Object FullName -Descending |
        Select-Object -First 1
    if (-not $signTool) {
        throw "Signing was requested but signtool.exe was not found in the Windows SDK."
    }
    # Tauri invokes signtool during bundling, before it creates the updater
    # signature. The updater signature therefore covers the signed installer.
    $env:PATH = "$($signTool.DirectoryName);$env:PATH"
    $windowsSigning = @{
        certificateThumbprint = $SigningThumbprint
        digestAlgorithm       = 'sha256'
    }
    if (-not $NoTimestamp) {
        $windowsSigning.timestampUrl = $TimestampUrl
        $windowsSigning.tsp = $true
    }
    $configOverride.bundle.windows = $windowsSigning
}
$configOverridePath = $null
if ($configOverride.bundle.Count -gt 0) {
    # Pass a file path instead of inline JSON: Windows PowerShell 5.1 strips the
    # quotes from a JSON argument when handing it to npm.
    $configOverridePath = Join-Path $env:TEMP "khemnora-package-$PID.json"
    ($configOverride | ConvertTo-Json -Depth 6) |
        Set-Content -LiteralPath $configOverridePath -Encoding Ascii
    $tauriBuildArguments += @("--config", $configOverridePath)
}
if ($tauriBuildArguments.Count -gt 0) {
    $tauriArguments += "--"
    $tauriArguments += $tauriBuildArguments
}
try {
    Invoke-NativeStep -Name "Tauri desktop release build" -WorkingDirectory $desktopDir `
        -FilePath "npm" -Arguments $tauriArguments
}
finally {
    if ($configOverridePath -and (Test-Path -LiteralPath $configOverridePath)) {
        Remove-Item -LiteralPath $configOverridePath -Force
    }
}

# ---------------------------------------------------------------- artifacts

$cliExe = Join-Path $releaseDir "khem.exe"
if (-not (Test-Path -LiteralPath $cliExe)) {
    throw "CLI executable was not produced: $cliExe"
}

$desktopExe = Join-Path $releaseDir "khemnora-desktop.exe"
if (-not (Test-Path -LiteralPath $desktopExe)) {
    throw "Desktop executable was not produced: $desktopExe"
}

$artifacts = @($cliExe, $desktopExe)
if ($NoBundle) {
    Write-Host ""
    Write-Host "Installer bundling skipped (-NoBundle)." -ForegroundColor Yellow
}
else {
    if (-not (Test-Path -LiteralPath $bundleDir)) {
        throw "Tauri build finished but produced no bundle directory: $bundleDir"
    }
    $extensions = @(".msi", ".exe")
    if ($updaterArtifacts) {
        $extensions += @(".zip", ".sig")
    }
    $installers = @(Get-ChildItem -LiteralPath $bundleDir -Recurse -File |
        Where-Object {
            $_.Extension -in $extensions -and $_.Name -like "KHEMNORA_$appVersion*"
        } |
        Sort-Object FullName)
    if ($installers.Count -eq 0) {
        throw "Tauri build finished but produced no MSI/NSIS installer in $bundleDir"
    }
    $artifacts += $installers.FullName
}

New-Item -ItemType Directory -Force -Path $distDir | Out-Null

if ($Sign) {
    # Tauri signs the binaries it embeds while bundling, but the loose desktop
    # executable in target/release can be left unsigned after the last patch.
    # Sign the loose executables before verifying every artifact.
    foreach ($exe in @($cliExe, $desktopExe)) {
        $current = Get-AuthenticodeSignature -LiteralPath $exe
        if (-not $current.SignerCertificate -or $current.SignerCertificate.Thumbprint -ne $SigningThumbprint) {
            $signArgs = @{
                Path         = $exe
                Thumbprint   = $SigningThumbprint
                TimestampUrl = $TimestampUrl
            }
            if ($NoTimestamp) { $signArgs.NoTimestamp = $true }
            & (Join-Path $PSScriptRoot "sign-windows.ps1") @signArgs
            if ($LASTEXITCODE -ne 0) { throw "Signing failed: $exe" }
        }
    }

    $signed = @($artifacts | Where-Object { [System.IO.Path]::GetExtension($_) -in @('.exe', '.msi') })
    if ($signed.Count -eq 0) { throw "Signing was requested but no executable artifacts were produced." }
    foreach ($artifact in $signed) {
        $signature = Get-AuthenticodeSignature -LiteralPath $artifact
        if (-not $signature.SignerCertificate -or $signature.SignerCertificate.Thumbprint -ne $SigningThumbprint) {
            throw "Artifact is not signed by the KHEMNORA certificate: $artifact"
        }
        if (-not $NoTimestamp -and -not $signature.TimeStamperCertificate) {
            throw "Artifact signature has no timestamp: $artifact"
        }
        Write-Host ("Signed: {0}  {1}" -f (Split-Path -Leaf $artifact), $signature.SignerCertificate.Subject)
    }
}

foreach ($artifact in $artifacts) {
    Copy-Item -LiteralPath $artifact -Destination $distDir -Force
}

Write-Host ""
Write-Host "Release artifacts in $distDir" -ForegroundColor Green
foreach ($artifact in $artifacts) {
    $file = Get-Item -LiteralPath $artifact
    "{0,-40} {1,12:N0} bytes" -f $file.Name, $file.Length | Write-Host
}
Write-Host ""
Write-Host "Packaging finished." -ForegroundColor Green
