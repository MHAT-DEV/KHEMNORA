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
function Get-DatabaseHeader([string]$Path) {
    if (-not (Test-Path $Path)) { return '' }
    $stream = [IO.File]::Open($Path, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite)
    try {
        $buffer = New-Object byte[] 16
        $read = $stream.Read($buffer, 0, 16)
        return [Text.Encoding]::ASCII.GetString($buffer, 0, $read)
    } finally {
        $stream.Dispose()
    }
}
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
function RegistrySnapshot([string]$Path) {
    if (-not (Test-Path $Path)) { return $null }
    $item = Get-ItemProperty $Path
    return (($item.PSObject.Properties |
        Where-Object { $_.Name -notlike 'PS*' } |
        Sort-Object Name |
        ForEach-Object { "$($_.Name)=$($_.Value)" }) -join "`n")
}
$registryBefore = RegistrySnapshot $uninstallKey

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
    $msiSignature = Get-AuthenticodeSignature $msi
    $nsisSignature = Get-AuthenticodeSignature $nsis
    if ($msiSignature.Status -eq 'Valid' -and $nsisSignature.Status -eq 'Valid') {
        Check 'Installers are Authenticode-signed' $true 'trusted chain'
    } elseif ($msiSignature.SignerCertificate -and $nsisSignature.SignerCertificate) {
        Check 'Installers carry an Authenticode signature' $true `
            "untrusted chain: $($msiSignature.Status)/$($nsisSignature.Status)" 'PARTIAL'
    } else {
        Check 'Installers are Authenticode-signed' $false 'unsigned local build' 'PARTIAL'
    }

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

    # First launch against an empty vault directory, from the installer
    # payload. A random master key stands in for the OS credential store so
    # this shared-profile run never touches the user's Credential Manager.
    $rng = [Security.Cryptography.RandomNumberGenerator]::Create()
    $masterBytes = New-Object byte[] 32
    $rng.GetBytes($masterBytes)
    $rng.Dispose()
    $masterKey = -join ($masterBytes | ForEach-Object { $_.ToString('x2') })
    $previousMaster = $env:KHEMNORA_MASTER_KEY
    $env:KHEMNORA_MASTER_KEY = $masterKey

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
    $database = Join-Path $freshVault 'khemnora.db'
    Check 'First launch shows a desktop window without an existing vault' ($window.Current.Name -eq 'KHEMNORA')
    Check 'First launch shows vault setup, not an empty workspace' (Wait-TextLike -Root $window -Pattern 'Set up your vault' -TimeoutSeconds 20)
    Check 'First launch offers encrypted creation as the primary path' (Wait-TextLike -Root $window -Pattern 'Create an encrypted vault')
    Check 'First launch did not create a vault database' (-not (Test-Path $database)) $database

    Click-Button -Root $window -Name 'Create encrypted vault' -Mouse
    $keyShown = Wait-TextLike -Root $window -Pattern '^[0-9A-F]{8}(-[0-9A-F]{8}){7}$' -TimeoutSeconds 30
    if (-not $keyShown) {
        # A click can land before the setup panel is interactive; retry once
        # rather than reporting a false product failure.
        Write-Host 'RETRY Encrypted creation click did not show the recovery key; retrying once.'
        Click-Button -Root $window -Name 'Create encrypted vault' -Mouse
        $keyShown = Wait-TextLike -Root $window -Pattern '^[0-9A-F]{8}(-[0-9A-F]{8}){7}$' -TimeoutSeconds 30
    }
    Check 'Encrypted creation shows the one-time recovery key' $keyShown
    if (-not $keyShown) { throw 'encrypted vault creation did not show a recovery key' }
    Check 'Encrypted creation wrote a vault database' (Test-Path $database) $database
    $header = Get-DatabaseHeader $database
    Check 'First-launch vault is encrypted at rest' ((Test-Path $database) -and $header -ne "SQLite format 3`0") "header=$($header.TrimEnd([char]0))"
    Check 'Key envelope is written beside the database' (Test-Path (Join-Path $freshVault 'khemnora.key'))

    Toggle-CheckBox -Root $window -Name 'I stored the recovery key in a safe place.'
    Click-Button -Root $window -Name 'Continue' -Mouse
    Check 'Workspace opens after vault setup' (Wait-TextLike -Root $window -Pattern 'Home' -TimeoutSeconds 30)

    # Store and retrieve through the installed payload's CLI against the vault
    # the desktop just created. PowerShell 5.1 turns native stderr into an error
    # under ErrorActionPreference Stop, so relax it around the CLI calls.
    $savedPreference = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        & $extractedCli --vault $freshVault mem add semantic 'Installed first-launch persistence check' 2>&1 | Out-Null
        $addExit = $LASTEXITCODE
        $searchText = (& $extractedCli --vault $freshVault --json search 'Installed first-launch persistence check' 2>&1 | Out-String)
        $searchExit = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $savedPreference
    }
    Check 'Installed app can store a memory' ($addExit -eq 0)
    Check 'Installed app can search the memory it stored' ($searchExit -eq 0 -and $searchText -match 'Installed first-launch persistence check')

    $closed = Close-TestApp -App $app -TimeoutSeconds 30
    Check 'First launch exits after a normal close' $closed
    if (-not $closed) { throw 'fresh-launch desktop did not exit' }
    $app = $null
    Start-Sleep -Seconds 1

    # Restart: the installed app must reopen the same encrypted vault.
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
    Check 'Restart reopens the workspace without setup' (Wait-TextLike -Root $window -Pattern 'Home' -TimeoutSeconds 30)
    Check 'Restart does not show vault setup again' (-not (Test-TextLike -Root $window -Pattern 'Set up your vault'))
    $savedPreference = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        $verify = (& $extractedCli --vault $freshVault --json vault verify 2>&1 | Out-String)
        $verifyExit = $LASTEXITCODE
        $searchAgain = (& $extractedCli --vault $freshVault --json search 'Installed first-launch persistence check' 2>&1 | Out-String)
        $searchAgainExit = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $savedPreference
    }
    Check 'Restarted vault verifies database and audit chain' ($verifyExit -eq 0 -and $verify -match '"database_ok":\s*true' -and $verify -match '"audit_ok":\s*true')
    Check 'Restarted vault still returns the stored memory' ($searchAgainExit -eq 0 -and $searchAgain -match 'Installed first-launch persistence check')

    $closed = Close-TestApp -App $app -TimeoutSeconds 30
    Check 'Restarted app exits after a normal close' $closed
    if (-not $closed) { throw 'restarted desktop did not exit' }
    $app = $null

    if ($null -eq $previousMaster) {
        Remove-Item Env:KHEMNORA_MASTER_KEY -ErrorAction SilentlyContinue
    } else {
        $env:KHEMNORA_MASTER_KEY = $previousMaster
    }

    Check 'Fresh installation runtime (registry, shortcuts, uninstall)' $false 'a disposable Windows user or machine is required; the shared profile already has a KHEMNORA installation' 'BLOCKED'
    Check 'Uninstall preserves user data' $false 'not run: it would uninstall the only shared-profile installation' 'BLOCKED'
    Check 'Upgrade from the previous supported version' $false 'not run: it would overwrite the only shared-profile installation' 'BLOCKED'
    Check 'NSIS installer runtime' $false 'not run: silent install would rewrite the shared HKCU uninstall record and shortcuts' 'BLOCKED'
    $updaterSigned = (Test-Path "$nsis.sig") -and (Test-Path "$msi.sig")
    $updaterStatus = if ($updaterSigned) { '' } else { 'BLOCKED' }
    Check 'Signed updater artifact and signature' $updaterSigned `
        $(if ($updaterSigned) { 'both installer signatures are present' } else { 'updater artifacts were not produced for this build' }) $updaterStatus
} catch {
    $fatal = $_.Exception.Message
    Check 'Installer harness completed without a fatal error' $false $fatal
} finally {
    if ($app -and $app.Process -and -not $app.Process.HasExited) {
        Stop-TestApp -App $app
    }

    $userExeAfter = if (Test-Path $userExe) { (Get-FileHash $userExe -Algorithm SHA256).Hash } else { $null }
    $registryAfter = RegistrySnapshot $uninstallKey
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
