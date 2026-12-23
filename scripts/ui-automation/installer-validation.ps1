param(
    [string]$OutputDir = ''
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
if (-not $OutputDir) {
    $OutputDir = Join-Path $env:TEMP ('khem-installer-e2e-' + (Get-Date -Format 'yyyyMMdd-HHmmss'))
}
New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
. (Join-Path $PSScriptRoot 'uia-lib.ps1')

$version = (Get-Content (Join-Path $repo 'apps\desktop\src-tauri\tauri.conf.json') -Raw |
    ConvertFrom-Json).version
$msi = Join-Path $repo "target\release\bundle\msi\KHEMNORA_${version}_x64_en-US.msi"
$nsis = Join-Path $repo "target\release\bundle\nsis\KHEMNORA_${version}_x64-setup.exe"
$checks = [System.Collections.Generic.List[object]]::new()
function Check {
    param([string]$Name, [bool]$Ok, [string]$Detail = '', [string]$Status = '')
    $state = if ($Status) { $Status } elseif ($Ok) { 'PASS' } else { 'FAIL' }
    Write-Host ("{0} {1}{2}" -f $state, $Name, $(if ($Detail) { ": $Detail" } else { '' }))
    $checks.Add([pscustomobject]@{ name = $Name; status = $state; detail = $Detail })
}

$startedAt = (Get-Date).ToUniversalTime().ToString('o')
$installRoot = Join-Path $OutputDir 'administrative install with spaces'
$freshVault = Join-Path $OutputDir 'fresh launch vault'
$webview = Join-Path $OutputDir 'webview'
New-Item -ItemType Directory -Force -Path $installRoot, $freshVault, $webview | Out-Null

# Existing user installation, if any, must be byte-identical afterwards.
$userInstall = Join-Path $env:LOCALAPPDATA 'KHEMNORA'
$userExe = Join-Path $userInstall 'khemnora-desktop.exe'
$userExeBefore = if (Test-Path $userExe) { (Get-FileHash $userExe -Algorithm SHA256).Hash } else { $null }
$uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\KHEMNORA'
$registryBefore = if (Test-Path $uninstallKey) {
    (Get-ItemProperty $uninstallKey | ConvertTo-Json -Depth 4 -Compress)
} else { $null }

$app = $null
$fatal = $null
try {
    Check 'MSI installer artifact exists' (Test-Path $msi) $msi
    Check 'NSIS installer artifact exists' (Test-Path $nsis) $nsis
    if (-not (Test-Path $msi) -or -not (Test-Path $nsis)) { throw 'installer artifacts are missing' }

    $msiInfo = Get-Item $msi
    $nsisInfo = Get-Item $nsis
    Check 'Installer names carry the release version' ($msiInfo.Name.Contains($version) -and $nsisInfo.Name.Contains($version))
    Check 'Installer artifacts are non-empty' ($msiInfo.Length -gt 1MB -and $nsisInfo.Length -gt 1MB) "msi=$($msiInfo.Length) nsis=$($nsisInfo.Length)"
    Check 'Installers are not Authenticode-signed' (
        (Get-AuthenticodeSignature $msi).Status -ne 'Valid' -and
        (Get-AuthenticodeSignature $nsis).Status -ne 'Valid'
    ) 'expected in this unsigned local build' 'PARTIAL'

    # Administrative install extracts the MSI payload without registering a
    # product or modifying the user's installation. It is not a fresh install.
    $log = Join-Path $OutputDir 'administrative-install.log'
    $process = Start-Process msiexec.exe -Wait -PassThru -ArgumentList @(
        '/a', "`"$msi`"", '/qn', "TARGETDIR=`"$installRoot`"", '/l*v', "`"$log`""
    )
    Check 'MSI payload extracts through Windows Installer' ($process.ExitCode -eq 0) "exit=$($process.ExitCode) log=$log"
    if ($process.ExitCode -ne 0) { throw "administrative install failed: $($process.ExitCode)" }

    $extractedExe = Join-Path $installRoot 'PFiles\KHEMNORA\khemnora-desktop.exe'
    $extractedCli = Join-Path $installRoot 'PFiles\KHEMNORA\binaries\khem.exe'
    Check 'Extracted payload has the desktop executable' (Test-Path $extractedExe) $extractedExe
    Check 'Extracted payload has the CLI sidecar' (Test-Path $extractedCli) $extractedCli
    $fileVersion = (Get-Item $extractedExe).VersionInfo.FileVersion
    Check 'Extracted desktop reports the release version' ($fileVersion -like "*$version*") "fileVersion=$fileVersion"

    # First launch against an empty vault directory, from the installer payload.
    $previousWebView = $env:WEBVIEW2_USER_DATA_FOLDER
    $env:WEBVIEW2_USER_DATA_FOLDER = $webview
    try {
        $app = Start-TestApp -Executable $extractedExe -Vault $freshVault
    } finally {
        if ($null -eq $previousWebView) {
            Remove-Item Env:WEBVIEW2_USER_DATA_FOLDER -ErrorAction SilentlyContinue
        } else {
            $env:WEBVIEW2_USER_DATA_FOLDER = $previousWebView
        }
    }
    $window = $app.Window
    Check 'First launch shows a desktop window without an existing vault' ($window.Current.Name -eq 'KHEMNORA')
    Check 'First launch renders the empty workspace' (Wait-TextLike -Root $window -Pattern 'KHEMNORA' -TimeoutSeconds 20)
    $closed = Close-TestApp -App $app -TimeoutSeconds 30
    Check 'First launch exits after a normal close' $closed
    if (-not $closed) { throw 'fresh-launch desktop did not exit' }
    $app = $null
    Start-Sleep -Seconds 1

    $database = Join-Path $freshVault 'khemnora.db'
    Check 'First launch created a vault database' (Test-Path $database) $database
    $header = if (Test-Path $database) {
        $bytes = [IO.File]::ReadAllBytes($database)
        if ($bytes.Length -ge 16) { [Text.Encoding]::ASCII.GetString($bytes, 0, 16) } else { '' }
    } else { '' }
    # This is a real security finding, not a harness error: the desktop
    # auto-creates a plaintext database on first launch.
    Check 'First-launch vault is encrypted at rest' ($header -ne "SQLite format 3`0") "header=$($header.TrimEnd([char]0))"

    Check 'Fresh installation runtime (registry, shortcuts, uninstall)' $false 'a disposable Windows user or machine is required; the shared profile already has a KHEMNORA installation' 'BLOCKED'
    Check 'Uninstall preserves user data' $false 'not run: it would uninstall the only shared-profile installation' 'NOT TESTED'
    Check 'Upgrade from the previous supported version' $false 'not run: it would overwrite the only shared-profile installation' 'NOT TESTED'
    Check 'NSIS installer runtime' $false 'not run: silent install would rewrite the shared HKCU uninstall record and shortcuts' 'BLOCKED'
    Check 'Signed updater artifact and signature' $false 'TAURI_SIGNING_PRIVATE_KEY is absent; updater artifacts were intentionally not produced' 'BLOCKED'
} catch {
    $fatal = $_.Exception.Message
    Check 'Installer harness completed without a fatal error' $false $fatal
} finally {
    if ($app -and $app.Process -and -not $app.Process.HasExited) {
        Stop-TestApp -App $app
    }

    $userExeAfter = if (Test-Path $userExe) { (Get-FileHash $userExe -Algorithm SHA256).Hash } else { $null }
    $registryAfter = if (Test-Path $uninstallKey) {
        (Get-ItemProperty $uninstallKey | ConvertTo-Json -Depth 4 -Compress)
    } else { $null }
    Check 'Existing user installation executable is unchanged' ($userExeBefore -eq $userExeAfter)
    Check 'Existing user uninstall registration is unchanged' ($registryBefore -eq $registryAfter)

    $failed = @($checks | Where-Object { $_.status -eq 'FAIL' }).Count
    $report = [pscustomobject]@{
        installer_version = $version
        msi = $msi
        nsis = $nsis
        administrative_install = $installRoot
        fresh_launch_vault = $freshVault
        started_at = $startedAt
        finished_at = (Get-Date).ToUniversalTime().ToString('o')
        scenarios = $checks.Count
        passed = @($checks | Where-Object { $_.status -eq 'PASS' }).Count
        failed = $failed
        partial = @($checks | Where-Object { $_.status -eq 'PARTIAL' }).Count
        blocked = @($checks | Where-Object { $_.status -eq 'BLOCKED' }).Count
        not_tested = @($checks | Where-Object { $_.status -eq 'NOT TESTED' }).Count
        all_passed = ($failed -eq 0)
        fatal_error = $fatal
        checks = $checks
    }
    $reportPath = Join-Path $OutputDir 'installer-report.json'
    $report | ConvertTo-Json -Depth 8 | Set-Content -Encoding utf8 $reportPath
    Write-Host ''
    Write-Host ("installer report: {0} ({1} checks, {2} failed, {3} blocked, {4} not tested)" -f $reportPath, $report.scenarios, $report.failed, $report.blocked, $report.not_tested)
    if ($failed -gt 0) { exit 1 }
}
