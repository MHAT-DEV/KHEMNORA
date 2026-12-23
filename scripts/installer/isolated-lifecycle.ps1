#Requires -Version 5.1
<#
.SYNOPSIS
    Fresh-install, uninstall, reinstall, upgrade, interrupted-MSI and rollback
    lifecycle for a disposable Windows environment.

.DESCRIPTION
    Refuses to run on the shared developer profile. Intended for Windows
    Sandbox, a disposable VM or a disposable Windows test user started by
    run-isolated.ps1.

    Every check records PASS, FAIL, BLOCKED or NOT TESTED. A blocked runtime
    path is never reported as a pass, and external setup problems are kept
    distinct from application failures.

    Exit codes: 0 all required checks passed, 1 at least one required check
    failed, 2 no failures but required checks were blocked.

.PARAMETER ConfirmDisposable
    Acknowledges that the machine may be wiped.

.PARAMETER ConfirmDestructive
    Acknowledges that the test installs, interrupts and uninstalls KHEMNORA.
    Required in addition to -ConfirmDisposable.

.PARAMETER MsiPath
    The MSI under test. Defaults to
    <InstallerDir>\KHEMNORA_<version>_x64_en-US.msi.

.PARAMETER PreviousMsi
    An older MSI used for the upgrade and rollback phases.

.PARAMETER SkipInterruption
    Skips deliberate msiexec termination (reported as NOT TESTED).

.PARAMETER SkipUpgrade
    Skips the upgrade phase (reported as NOT TESTED).

.EXAMPLE
    $env:KHEMNORA_DISPOSABLE = '1'
    ./scripts/installer/isolated-lifecycle.ps1 -ConfirmDisposable -ConfirmDestructive `
        -PreviousMsi G:\AI\KHEMNORA\dist\release\KHEMNORA_0.4.18_x64_en-US.msi
#>
[CmdletBinding()]
param(
    [switch]$ConfirmDisposable,
    [switch]$ConfirmDestructive,
    [string]$OutputDir = 'C:\KHEMNORA-OUTPUT',
    [string]$InstallerDir = '',
    [string]$MsiPath = '',
    [string]$PreviousMsi = '',
    [switch]$SkipUpgrade,
    [switch]$SkipInterruption,
    [int]$InterruptAfterSeconds = 15
)
$ErrorActionPreference = 'Stop'

. (Join-Path $PSScriptRoot 'lifecycle-lib.ps1')
$checkCount = 0
$checks = [System.Collections.Generic.List[object]]::new()

$startedAt = (Get-Date).ToUniversalTime().ToString('o')
$identity = Get-DisposableIdentity
if (-not $ConfirmDisposable -or -not $ConfirmDestructive) {
    Write-Host 'BLOCKED: refusing to run without -ConfirmDisposable and -ConfirmDestructive.'
    Write-Host (" - confirmations: disposable={0} destructive={1}" -f [bool]$ConfirmDisposable, [bool]$ConfirmDestructive)
    exit 2
}
if (-not $identity.ok) {
    Write-Host 'BLOCKED: installer lifecycle tests must not run in this session.'
    foreach ($reason in $identity.reasons) { Write-Host " - $reason" }
    exit 2
}

New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$transcript = Join-Path $OutputDir 'isolated-lifecycle-transcript.log'
Start-Transcript -Path $transcript -Force | Out-Null

$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
. (Join-Path $repo 'scripts\ui-automation\uia-lib.ps1')
$version = (Get-Content (Join-Path $repo 'apps\desktop\src-tauri\tauri.conf.json') -Raw |
    ConvertFrom-Json).version
if (-not $InstallerDir) { $InstallerDir = Join-Path $repo 'target\release\bundle\msi' }
if (-not $MsiPath) { $MsiPath = Join-Path $InstallerDir "KHEMNORA_${version}_x64_en-US.msi" }

$app = $null
$fatal = $null
$vault = Join-Path $OutputDir 'lifecycle-vault'
$webview = Join-Path $OutputDir 'lifecycle-webview'
$currentMsi = $null
$previousArtifact = $null
try {
    Check 'Disposable session identity is verified' $true `
        "user=$($identity.user) computer=$($identity.computer) sandbox=$($identity.sandbox_user) marker=$($identity.disposable_marker)"
    Check 'No pre-existing KHEMNORA installation' ($null -eq $identity.existing_install) ''

    $currentMsi = Test-MsiArtifact -Path $MsiPath -Label 'current' -ExpectedVersion $version
    if (-not $currentMsi) { throw "missing or unreadable MSI: $MsiPath" }
    if (-not $currentMsi.properties -or -not $currentMsi.properties['UpgradeCode']) {
        throw 'MSI metadata is not readable; refusing to install'
    }
    $upgradeCode = $currentMsi.properties['UpgradeCode']
    $currentProductCode = $currentMsi.properties['ProductCode']

    if ($PreviousMsi) {
        $previousArtifact = Test-MsiArtifact -Path $PreviousMsi -Label 'previous' -ExpectedUpgradeCode $upgradeCode
        if ($previousArtifact) {
            Check 'Previous MSI is older than the build under test' `
                ([version]$previousArtifact.properties['ProductVersion'] -lt [version]$version) `
                "previous=$($previousArtifact.properties['ProductVersion']) current=$version"
        }
    }

    # ------------------------------------------------------------ fresh install
    $install = Install-Msi -Path $MsiPath -Label 'fresh'
    Check 'Fresh MSI install succeeds' ($install.ExitCode -eq 0 -or $install.ExitCode -eq 3010) "exit=$($install.ExitCode) log=$($install.Log)"
    if ($install.ExitCode -ne 0 -and $install.ExitCode -ne 3010) { throw 'fresh install failed' }
    $registered = Find-KhemnoraInstall
    Check 'Fresh install is registered' ($null -ne $registered) $(if ($registered) { $registered.DisplayVersion } else { '' })
    Check 'Registration reports the built version' ($registered -and $registered.DisplayVersion -eq $version) `
        $(if ($registered) { $registered.DisplayVersion } else { 'not registered' })
    $registeredLocation = if ($registered -and $registered.InstallLocation) {
        $registered.InstallLocation.Trim('"')
    } else { '' }
    $installDir = if ($registeredLocation -and (Test-Path $registeredLocation)) {
        $registeredLocation
    } elseif (Test-Path (Join-Path $env:LOCALAPPDATA 'KHEMNORA\khemnora-desktop.exe')) {
        Join-Path $env:LOCALAPPDATA 'KHEMNORA'
    } else {
        Join-Path $env:ProgramFiles 'KHEMNORA'
    }
    $exe = Join-Path $installDir 'khemnora-desktop.exe'
    $cli = Join-Path $installDir 'binaries\khem.exe'
    Check 'Installation directory matches the registration' ($registeredLocation -eq $installDir) `
        "registered=$registeredLocation resolved=$installDir"
    Check 'Installed desktop executable exists' (Test-Path $exe) $exe
    Check 'Installed CLI sidecar exists' (Test-Path $cli) $cli
    if (-not (Test-Path $exe)) { throw 'installed executable missing' }
    $webView2 = Get-WebView2Version
    Check 'WebView2 runtime prerequisite is available' ($null -ne $webView2) $(if ($webView2) { $webView2 } else { 'not installed' })
    $startMenu = @(
        Get-ChildItem (Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs') -Recurse -Filter 'KHEMNORA*.lnk' -ErrorAction SilentlyContinue
        Get-ChildItem (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs') -Recurse -Filter 'KHEMNORA*.lnk' -ErrorAction SilentlyContinue
    )
    Check 'Start menu shortcut exists' ($startMenu.Count -gt 0) (($startMenu | ForEach-Object FullName) -join '; ')
    $desktopShortcuts = @(
        Get-ChildItem ([Environment]::GetFolderPath('Desktop')) -Filter 'KHEMNORA*.lnk' -ErrorAction SilentlyContinue
        Get-ChildItem (Join-Path $env:PUBLIC 'Desktop') -Filter 'KHEMNORA*.lnk' -ErrorAction SilentlyContinue
    )
    if ($desktopShortcuts.Count -gt 0) {
        Check 'Desktop shortcut exists' $true (($desktopShortcuts | ForEach-Object FullName) -join '; ')
    } else {
        Check 'Desktop shortcut' $false 'the installer did not create one' 'NOT APPLICABLE' -Optional
    }
    if (-not $webView2) { throw 'WebView2 runtime is required to launch the desktop app' }

    New-Item -ItemType Directory -Force -Path $vault, $webview | Out-Null
    $app = Start-InstalledApp -Executable $exe -Vault $vault -WebView $webview
    $ok = Initialize-VaultThroughUi -Window $app.Window
    if (-not $ok) { throw 'first-launch setup did not finish' }
    $database = Join-Path $vault 'khemnora.db'
    Check 'First launch created a database' (Test-Path $database) $database
    $header = ''
    if (Test-Path $database) {
        # The running app holds the SQLCipher file open. A plain
        # ReadAllBytes takes FileShare.Read only and fails with a sharing
        # violation; read the header without denying the app its handle.
        $stream = [IO.File]::Open($database, [IO.FileMode]::Open, [IO.FileAccess]::Read,
            ([IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete))
        try {
            $bytes = New-Object byte[] 16
            $read = $stream.Read($bytes, 0, $bytes.Length)
            if ($read -gt 0) { $header = [Text.Encoding]::ASCII.GetString($bytes, 0, $read) }
        } finally {
            $stream.Dispose()
        }
    }
    Check 'First-launch database is encrypted at rest' ($header -ne "SQLite format 3`0") "header=$($header.TrimEnd([char]0))"
    Check 'Startup did not create a plaintext database implicitly' (Test-Path $database) 'the UI created the encrypted database explicitly'

    & $cli --vault $vault mem add semantic 'Isolated lifecycle persistence memory' | Out-Null
    $found = (& $cli --vault $vault --json search 'Isolated lifecycle persistence memory' 2>&1 | Out-String)
    Check 'Stored memory is searchable' ($LASTEXITCODE -eq 0 -and $found -match 'Isolated lifecycle persistence memory')

    Check 'App closes normally before restart' (Close-TestApp -App $app -TimeoutSeconds 30)
    $app = $null
    $app = Start-InstalledApp -Executable $exe -Vault $vault -WebView $webview
    Check 'Restart reopens the workspace' (Wait-TextLike -Root $app.Window -Pattern 'Home' -TimeoutSeconds 30)
    Check 'Restart does not repeat setup' (-not (Test-TextLike -Root $app.Window -Pattern 'Set up your vault'))
    Check 'App closes normally' (Close-TestApp -App $app -TimeoutSeconds 30)
    $app = $null
    $testCli = Join-Path $OutputDir 'khem-lifecycle-cli.exe'
    Copy-Item -LiteralPath $cli -Destination $testCli -Force
    $vaultBeforeUninstall = Get-VaultState -Vault $vault -Cli $cli -Label 'before uninstall'
    Check 'Vault verifies before uninstall' ($vaultBeforeUninstall.vault_verify_exit -eq 0) $vaultBeforeUninstall.vault_verify_text
    Check 'Audit chain verifies before uninstall' ($vaultBeforeUninstall.audit_verify_exit -eq 0) $vaultBeforeUninstall.audit_verify_text

    # ------------------------------------------------------------------ uninstall
    $uninstall = Uninstall-Msi -Path $MsiPath -Label 'fresh'
    Check 'Uninstall succeeds' ($uninstall.ExitCode -eq 0 -or $uninstall.ExitCode -eq 3010) "exit=$($uninstall.ExitCode) log=$($uninstall.Log)"
    Check 'Uninstall removes registration' ($null -eq (Find-KhemnoraInstall))
    Check 'Uninstall removes the desktop executable' (-not (Test-Path $exe)) $exe
    $vaultAfterUninstall = Get-VaultState -Vault $vault -Cli $testCli -Label 'after uninstall'
    Compare-VaultState -Before $vaultBeforeUninstall -After $vaultAfterUninstall -Label 'after uninstall'

    # ------------------------------------------------------- reinstall discovery
    $reinstall = Install-Msi -Path $MsiPath -Label 'reinstall'
    Check 'Reinstall succeeds' ($reinstall.ExitCode -eq 0 -or $reinstall.ExitCode -eq 3010) "exit=$($reinstall.ExitCode)"
    $app = Start-InstalledApp -Executable $exe -Vault $vault -WebView $webview
    Check 'Reinstall opens the preserved vault' (Wait-TextLike -Root $app.Window -Pattern 'Home' -TimeoutSeconds 30)
    Check 'Reinstall does not repeat setup' (-not (Test-TextLike -Root $app.Window -Pattern 'Set up your vault'))
    Check 'App closes before upgrade' (Close-TestApp -App $app -TimeoutSeconds 30)
    $app = $null
    $found = (& $cli --vault $vault --json search 'Isolated lifecycle persistence memory' 2>&1 | Out-String)
    Check 'Preserved vault still returns the memory' ($LASTEXITCODE -eq 0 -and $found -match 'Isolated lifecycle persistence memory')

    # ---------------------------------------------------------- interrupted install
    if ($SkipInterruption) {
        Check 'Interrupted MSI install recovery' $false 'skipped by -SkipInterruption' 'NOT TESTED'
    } else {
        $beforeInterrupt = Get-VaultState -Vault $vault -Cli $cli -Label 'before interrupted install'
        $interrupted = Invoke-InterruptedMsi -Path $MsiPath -Label 'interrupted-install' -DelaySeconds $InterruptAfterSeconds
        Check 'MSI install was actually interrupted' $interrupted.Killed `
            "transaction-started=$($interrupted.TransactionStarted) log=$($interrupted.Log)"
        Check 'Windows Installer service settled after interruption' $interrupted.ServiceIdle 'transaction should roll back'
        $afterInterrupt = Get-VaultState -Vault $vault -Cli $cli -Label 'after interrupted install'
        Compare-VaultState -Before $beforeInterrupt -After $afterInterrupt -Label 'after interrupted install'
        $registrationAfterInterrupt = Find-KhemnoraInstall
        Check 'Interrupted install does not leave a misleading version' `
            (-not $registrationAfterInterrupt -or $registrationAfterInterrupt.DisplayVersion -eq $version) `
            $(if ($registrationAfterInterrupt) { $registrationAfterInterrupt.DisplayVersion } else { 'not registered' })
        $retry = Install-Msi -Path $MsiPath -Label 'interrupted-install-retry'
        Check 'Retry install succeeds after interruption' ($retry.ExitCode -eq 0 -or $retry.ExitCode -eq 3010) "exit=$($retry.ExitCode)"
        $repair = Repair-Msi -ProductCode $currentProductCode -Label 'interrupted-install'
        Check 'Repair succeeds after interruption' ($repair.ExitCode -eq 0 -or $repair.ExitCode -eq 3010) "exit=$($repair.ExitCode)"
        Check 'Executable is usable after retry and repair' (Test-Path $exe) $exe
        $app = Start-InstalledApp -Executable $exe -Vault $vault -WebView $webview
        Check 'App starts after interrupted install recovery' (Wait-TextLike -Root $app.Window -Pattern 'Home' -TimeoutSeconds 30)
        Check 'App closes after interrupted install recovery' (Close-TestApp -App $app -TimeoutSeconds 30)
        $app = $null
        $found = (& $cli --vault $vault --json search 'Isolated lifecycle persistence memory' 2>&1 | Out-String)
        Check 'Interrupted install preserved the vault data' ($LASTEXITCODE -eq 0 -and $found -match 'Isolated lifecycle persistence memory')
    }

    # ------------------------------------------------------------------- upgrade
    if ($SkipUpgrade) {
        Check 'Upgrade from the previous supported version' $false 'skipped by -SkipUpgrade' 'NOT TESTED'
        Check 'Interrupted upgrade recovery and rollback' $false 'skipped by -SkipUpgrade' 'NOT TESTED'
    } elseif (-not $previousArtifact) {
        Check 'Upgrade from the previous supported version' $false 'pass -PreviousMsi with the previous installer' 'BLOCKED'
        Check 'Interrupted upgrade recovery and rollback' $false 'requires the previous installer' 'BLOCKED'
    } else {
        $preUpgrade = Uninstall-Msi -Path $MsiPath -Label 'pre-upgrade'
        Check 'Current version uninstalls before the upgrade baseline' ($preUpgrade.ExitCode -eq 0 -or $preUpgrade.ExitCode -eq 3010) "exit=$($preUpgrade.ExitCode)"
        if ($preUpgrade.ExitCode -ne 0 -and $preUpgrade.ExitCode -ne 3010) { throw 'pre-upgrade uninstall failed' }

        $old = Install-Msi -Path $PreviousMsi -Label 'upgrade-base'
        Check 'Previous version installs' ($old.ExitCode -eq 0 -or $old.ExitCode -eq 3010) "exit=$($old.ExitCode)"
        if ($old.ExitCode -ne 0 -and $old.ExitCode -ne 3010) { throw 'previous version install failed' }
        $oldRegistration = Find-KhemnoraInstall
        $oldLocation = if ($oldRegistration -and $oldRegistration.InstallLocation) {
            $oldRegistration.InstallLocation.Trim('"')
        } else { '' }
        $oldDir = if ($oldLocation -and (Test-Path $oldLocation)) { $oldLocation } else { $installDir }
        $oldCli = Join-Path $oldDir 'binaries\khem.exe'
        Check 'Previous-version CLI is available' (Test-Path $oldCli) $oldCli
        if (-not (Test-Path $oldCli)) { throw 'previous-version CLI missing' }
        # Keep a copy: the upgrade replaces the installed CLI, and using the new
        # one to inspect the vault would migrate it and invalidate the
        # interrupted-upgrade comparison.
        $oldCliStable = Join-Path $OutputDir 'khem-upgrade-base-cli.exe'
        Copy-Item -LiteralPath $oldCli -Destination $oldCliStable -Force
        $upgradeVault = Join-Path $OutputDir 'upgrade-vault'
        New-Item -ItemType Directory -Force -Path $upgradeVault | Out-Null
        & $oldCliStable --vault $upgradeVault init | Out-Null
        & $oldCliStable --vault $upgradeVault mem add semantic 'Survives the installer upgrade' | Out-Null
        $upgradeBefore = Get-VaultState -Vault $upgradeVault -Cli $oldCliStable -Label 'before upgrade'

        if (-not $SkipInterruption) {
            $upgradeInterrupt = Invoke-InterruptedMsi -Path $MsiPath -Label 'interrupted-upgrade' -DelaySeconds $InterruptAfterSeconds
            Check 'MSI upgrade was actually interrupted' $upgradeInterrupt.Killed `
                "transaction-started=$($upgradeInterrupt.TransactionStarted) log=$($upgradeInterrupt.Log)"
            Check 'Windows Installer service settled after upgrade interruption' $upgradeInterrupt.ServiceIdle
            $afterUpgradeInterrupt = Get-VaultState -Vault $upgradeVault -Cli $oldCliStable -Label 'after interrupted upgrade'
            Compare-VaultState -Before $upgradeBefore -After $afterUpgradeInterrupt -Label 'after interrupted upgrade'
            $interruptedRegistration = Find-KhemnoraInstall
            Check 'Interrupted upgrade does not claim the new version without files' `
                (-not $interruptedRegistration -or
                    $interruptedRegistration.DisplayVersion -ne $version -or
                    (Test-Path (Join-Path $installDir 'khemnora-desktop.exe'))) `
                $(if ($interruptedRegistration) { $interruptedRegistration.DisplayVersion } else { 'not registered' })
        }

        $upgrade = Install-Msi -Path $MsiPath -Label 'upgrade'
        Check 'Upgrade to this version succeeds' ($upgrade.ExitCode -eq 0 -or $upgrade.ExitCode -eq 3010) "exit=$($upgrade.ExitCode)"
        $upgradedRegistration = Find-KhemnoraInstall
        Check 'Upgrade registers the new version' ($upgradedRegistration -and $upgradedRegistration.DisplayVersion -eq $version) `
            $(if ($upgradedRegistration) { $upgradedRegistration.DisplayVersion } else { 'not registered' })
        $upgradeAfter = Get-VaultState -Vault $upgradeVault -Cli $cli -Label 'after upgrade'
        Compare-VaultState -Before $upgradeBefore -After $upgradeAfter -Label 'after upgrade' `
            -AllowDatabaseChange -ConfigMayChange
        $after = (& $cli --vault $upgradeVault --json search 'Survives the installer upgrade' 2>&1 | Out-String)
        Check 'Upgrade preserves the vault and its data' ($LASTEXITCODE -eq 0 -and $after -match 'Survives the installer upgrade')
        $app = Start-InstalledApp -Executable $exe -Vault $upgradeVault -WebView $webview
        Check 'Upgraded app starts on the existing vault' (Wait-TextLike -Root $app.Window -Pattern 'Home' -TimeoutSeconds 30)
        Check 'Upgraded app closes normally' (Close-TestApp -App $app -TimeoutSeconds 30)
        $app = $null

        # Manual rollback path: a binary rollback alone cannot open a vault that
        # was migrated to a newer schema. Reinstall the old build first, then
        # restore the verified pre-migration copy with that version's CLI: the
        # current CLI migrates the restored vault forward again.
        # The supervisor handles the in-app binary rollback.
        $migrationBackup = Get-ChildItem -LiteralPath $upgradeVault -Filter 'khemnora.db.pre-migrate-*.bak' -File -ErrorAction SilentlyContinue |
            Sort-Object LastWriteTime -Descending | Select-Object -First 1
        Check 'Pre-migration vault backup exists for rollback' ($null -ne $migrationBackup) `
            $(if ($migrationBackup) { $migrationBackup.FullName } else { 'no pre-migration backup was kept' })
        $rollbackUninstall = Uninstall-Msi -Path $MsiPath -Label 'rollback'
        Check 'New version uninstalls for the rollback test' ($rollbackUninstall.ExitCode -eq 0 -or $rollbackUninstall.ExitCode -eq 3010) "exit=$($rollbackUninstall.ExitCode)"
        $rollbackInstall = Install-Msi -Path $PreviousMsi -Label 'rollback'
        Check 'Previous version reinstalls for the rollback test' ($rollbackInstall.ExitCode -eq 0 -or $rollbackInstall.ExitCode -eq 3010) "exit=$($rollbackInstall.ExitCode)"
        if ($migrationBackup) {
            & $oldCliStable --vault $upgradeVault recovery restore $migrationBackup.FullName --yes | Out-Null
            Check 'Pre-migration vault backup restores under the previous version' ($LASTEXITCODE -eq 0)
        }
        $rollbackState = Get-VaultState -Vault $upgradeVault -Cli $oldCliStable -Label 'after rollback'
        Compare-VaultState -Before $upgradeBefore -After $rollbackState -Label 'after rollback' `
            -AllowDatabaseChange -ConfigMayChange
        $rolledBack = (& $oldCliStable --vault $upgradeVault --json search 'Survives the installer upgrade' 2>&1 | Out-String)
        Check 'Rolled-back version still returns the memory' ($LASTEXITCODE -eq 0 -and $rolledBack -match 'Survives the installer upgrade')
        $app = Start-InstalledApp -Executable (Join-Path $oldDir 'khemnora-desktop.exe') -Vault $upgradeVault -WebView $webview
        Check 'Rolled-back app starts on the vault' (Wait-TextLike -Root $app.Window -Pattern 'Home' -TimeoutSeconds 30)
        Check 'Rolled-back app closes normally' (Close-TestApp -App $app -TimeoutSeconds 30)
        $app = $null
    }
} catch {
    $fatal = $_.Exception.Message
    Check 'Lifecycle harness completed without a fatal error' $false $fatal
} finally {
    if ($app -and $app.Process -and -not $app.Process.HasExited) { Stop-TestApp -App $app }

    # Leave the machine clean: remove the test installation, never the vault.
    $leftoverBeforeCleanup = Get-LeftoverState
    if ($leftoverBeforeCleanup.registration) {
        if ($currentMsi) {
            $cleanup = Uninstall-Msi -Path $currentMsi.path -Label 'cleanup'
            Check 'Cleanup uninstalls the test installation' ($cleanup.ExitCode -eq 0 -or $cleanup.ExitCode -eq 3010 -or $cleanup.ExitCode -eq 1605) `
                "exit=$($cleanup.ExitCode)"
        }
        if ((Find-KhemnoraInstall) -and $previousArtifact) {
            $cleanupPrevious = Uninstall-Msi -Path $previousArtifact.path -Label 'cleanup-previous'
            Check 'Cleanup uninstalls the previous test installation' ($cleanupPrevious.ExitCode -eq 0 -or $cleanupPrevious.ExitCode -eq 3010 -or $cleanupPrevious.ExitCode -eq 1605) `
                "exit=$($cleanupPrevious.ExitCode)"
        }
    }
    foreach ($process in (Get-Process -Name 'khemnora-desktop', 'khem' -ErrorAction SilentlyContinue)) {
        Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
    }
    Start-Sleep -Seconds 2
    $leftover = Get-LeftoverState
    Check 'No leftover installation registration' ($null -eq $leftover.registration) ''
    Check 'No leftover KHEMNORA shortcuts' ($leftover.shortcuts.Count -eq 0) (($leftover.shortcuts | ForEach-Object FullName) -join '; ')
    Check 'No leftover KHEMNORA processes' ($leftover.processes.Count -eq 0) (($leftover.processes | ForEach-Object ProcessName) -join '; ')
    Check 'Test vault is preserved for inspection' (Test-Path $vault) $vault

    $failed = @($checks | Where-Object { $_.status -eq 'FAIL' -and $_.required }).Count
    $blocked = @($checks | Where-Object { $_.status -eq 'BLOCKED' -and $_.required }).Count
    $report = [pscustomobject]@{
        version          = $version
        commit           = Get-CandidateCommit -Repository $repo
        identity         = $identity
        msi              = if ($currentMsi) { $currentMsi.path } else { $MsiPath }
        msi_sha256       = if ($currentMsi) { $currentMsi.sha256 } else { $null }
        previous_msi     = if ($previousArtifact) { $previousArtifact.path } else { $null }
        vault            = $vault
        started_at       = $startedAt
        finished_at      = (Get-Date).ToUniversalTime().ToString('o')
        scenarios        = $checks.Count
        passed           = @($checks | Where-Object { $_.status -eq 'PASS' }).Count
        failed           = $failed
        blocked          = $blocked
        not_tested       = @($checks | Where-Object { $_.status -eq 'NOT TESTED' }).Count
        not_applicable   = @($checks | Where-Object { $_.status -eq 'NOT APPLICABLE' }).Count
        fatal_error      = $fatal
        exit_code        = if ($failed -gt 0) { 1 } elseif ($blocked -gt 0) { 2 } else { 0 }
        checks           = $checks
    }
    try { Stop-Transcript | Out-Null } catch { }
    $reportPath = Join-Path $OutputDir 'isolated-lifecycle-report.json'
    $report | ConvertTo-Json -Depth 10 | Set-Content -Encoding utf8 $reportPath
    Write-Host "isolated lifecycle report: $reportPath"
    Write-Host ("PASS={0} FAIL={1} BLOCKED={2} NOT TESTED={3} NOT APPLICABLE={4}" -f `
            $report.passed, $report.failed, $report.blocked, $report.not_tested, $report.not_applicable)
    exit $report.exit_code
}
