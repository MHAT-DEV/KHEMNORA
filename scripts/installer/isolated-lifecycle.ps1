#Requires -Version 5.1
<#
.SYNOPSIS
    Fresh-install, uninstall and upgrade lifecycle for a disposable Windows
    environment.

.DESCRIPTION
    Refuses to run on a shared profile. Intended for Windows Sandbox or a
    disposable VM started by run-isolated.ps1.

    Report statuses are PASS, FAIL, BLOCKED and NOT TESTED. A blocked runtime
    path is never reported as a pass.
#>
[CmdletBinding()]
param(
    [switch]$ConfirmDisposable,
    [string]$OutputDir = 'C:\KHEMNORA-OUTPUT',
    [string]$InstallerDir = '',
    [string]$PreviousMsi = ''
)
$ErrorActionPreference = 'Stop'
if (-not $ConfirmDisposable) {
    throw 'Refusing to run installer lifecycle tests without -ConfirmDisposable in a disposable VM/Sandbox.'
}
$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
. (Join-Path $repo 'scripts\ui-automation\uia-lib.ps1')
New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$version = (Get-Content (Join-Path $repo 'apps\desktop\src-tauri\tauri.conf.json') -Raw |
    ConvertFrom-Json).version
if (-not $InstallerDir) { $InstallerDir = Join-Path $repo 'target\release\bundle\msi' }
$msi = Join-Path $InstallerDir "KHEMNORA_${version}_x64_en-US.msi"

$checks = [System.Collections.Generic.List[object]]::new()
$startedAt = (Get-Date).ToUniversalTime().ToString('o')
function Check {
    param([string]$Name, [bool]$Ok, [string]$Detail = '', [string]$Status = '')
    $state = if ($Status) { $Status } elseif ($Ok) { 'PASS' } else { 'FAIL' }
    Write-Host ("{0} {1}{2}" -f $state, $Name, $(if ($Detail) { ": $Detail" } else { '' }))
    $checks.Add([pscustomobject]@{ name = $Name; status = $state; detail = $Detail })
}

function Find-KhemnoraInstall {
    $keys = @(
        'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*',
        'HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*',
        'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*'
    )
    foreach ($key in $keys) {
        $entry = Get-ItemProperty $key -ErrorAction SilentlyContinue |
            Where-Object { $_.DisplayName -like 'KHEMNORA*' } | Select-Object -First 1
        if ($entry) { return $entry }
    }
    return $null
}

function Get-WebView2Version {
    $keys = @(
        'HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}',
        'HKLM:\SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}',
        'HKCU:\SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
    )
    foreach ($key in $keys) {
        $version = (Get-ItemProperty $key -ErrorAction SilentlyContinue).pv
        if ($version) { return $version }
    }
    $application = Join-Path ${env:ProgramFiles(x86)} 'Microsoft\EdgeWebView\Application'
    if (Test-Path $application) { return 'application directory present' }
    return $null
}

function Install-Msi {
    param([string]$Path, [string]$Label)
    $log = Join-Path $OutputDir "$Label-msi.log"
    $process = Start-Process msiexec.exe -Wait -PassThru -ArgumentList @(
        '/i', "`"$Path`"", '/qn', '/norestart', '/l*v', "`"$log`""
    )
    return @{ ExitCode = $process.ExitCode; Log = $log }
}

function Uninstall-Msi {
    param([string]$Path, [string]$Label)
    $log = Join-Path $OutputDir "$Label-uninstall.log"
    $process = Start-Process msiexec.exe -Wait -PassThru -ArgumentList @(
        '/x', "`"$Path`"", '/qn', '/norestart', '/l*v', "`"$log`""
    )
    return @{ ExitCode = $process.ExitCode; Log = $log }
}

function Start-InstalledApp {
    param([string]$Executable, [string]$Vault, [string]$WebView)
    $env:WEBVIEW2_USER_DATA_FOLDER = $WebView
    try { return Start-TestApp -Executable $Executable -Vault $Vault }
    finally { Remove-Item Env:WEBVIEW2_USER_DATA_FOLDER -ErrorAction SilentlyContinue }
}

function Initialize-VaultThroughUi {
    param($Window)
    $ready = Wait-TextLike -Root $Window -Pattern 'Set up your vault' -TimeoutSeconds 30
    Check 'First launch shows vault setup' $ready
    if (-not $ready) { return $false }
    Click-Button -Root $Window -Name 'Create encrypted vault'
    $keyShown = Wait-TextLike -Root $Window -Pattern '^[0-9A-F]{8}(-[0-9A-F]{8}){7}$' -TimeoutSeconds 30
    Check 'Recovery key is shown once' $keyShown
    if (-not $keyShown) { return $false }
    Toggle-CheckBox -Root $Window -Name 'I stored the recovery key in a safe place.'
    Click-Button -Root $Window -Name 'Continue'
    $workspace = Wait-TextLike -Root $Window -Pattern 'Home' -TimeoutSeconds 30
    Check 'Workspace opens after setup' $workspace
    return $workspace
}

$app = $null
$vault = Join-Path $OutputDir 'lifecycle-vault'
$webview = Join-Path $OutputDir 'lifecycle-webview'
$fatal = $null
try {
    Check 'A disposable session is in use' ($env:USERNAME -eq 'WDAGUtilityAccount' -or $env:KHEMNORA_DISPOSABLE -eq '1') "user=$env:USERNAME"
    if ($env:USERNAME -ne 'WDAGUtilityAccount' -and $env:KHEMNORA_DISPOSABLE -ne '1') {
        throw 'refusing to run outside a marked disposable session; set KHEMNORA_DISPOSABLE=1 in a VM'
    }
    $existing = Find-KhemnoraInstall
    Check 'No pre-existing KHEMNORA installation' ($null -eq $existing) $(if ($existing) { $existing.DisplayName } else { '' })
    if ($existing) { throw 'refusing to replace an existing installation' }
    Check 'MSI artifact exists' (Test-Path $msi) $msi
    if (-not (Test-Path $msi)) { throw "missing $msi" }

    # ---------------------------------------------------------- fresh install
    $install = Install-Msi -Path $msi -Label 'fresh'
    Check 'Fresh MSI install succeeds' ($install.ExitCode -eq 0 -or $install.ExitCode -eq 3010) "exit=$($install.ExitCode)"
    if ($install.ExitCode -ne 0 -and $install.ExitCode -ne 3010) { throw 'fresh install failed' }
    $registered = Find-KhemnoraInstall
    Check 'Fresh install is registered' ($null -ne $registered) $(if ($registered) { $registered.DisplayVersion } else { '' })
    $registeredLocation = if ($registered -and $registered.InstallLocation) {
        $registered.InstallLocation.Trim('"')
    } else {
        ''
    }
    $installDir = if ($registeredLocation -and (Test-Path $registeredLocation)) {
        $registeredLocation
    } elseif (Test-Path (Join-Path $env:LOCALAPPDATA 'KHEMNORA\khemnora-desktop.exe')) {
        Join-Path $env:LOCALAPPDATA 'KHEMNORA'
    } else {
        Join-Path $env:ProgramFiles 'KHEMNORA'
    }
    $exe = Join-Path $installDir 'khemnora-desktop.exe'
    $cli = Join-Path $installDir 'binaries\khem.exe'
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
        Check 'Desktop shortcut' $false 'the installer did not create one' 'NOT APPLICABLE'
    }
    if (-not $webView2) { throw 'WebView2 runtime is required to launch the desktop app' }

    New-Item -ItemType Directory -Force -Path $vault, $webview | Out-Null
    $app = Start-InstalledApp -Executable $exe -Vault $vault -WebView $webview
    $ok = Initialize-VaultThroughUi -Window $app.Window
    if (-not $ok) { throw 'first-launch setup did not finish' }
    $database = Join-Path $vault 'khemnora.db'
    Check 'First launch created a database' (Test-Path $database) $database
    $header = if (Test-Path $database) {
        $bytes = [IO.File]::ReadAllBytes($database)
        if ($bytes.Length -ge 16) { [Text.Encoding]::ASCII.GetString($bytes, 0, 16) } else { '' }
    } else { '' }
    Check 'First-launch database is encrypted at rest' ($header -ne "SQLite format 3`0") "header=$($header.TrimEnd([char]0))"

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
    $audit = (& $cli --vault $vault audit --verify 2>&1 | Out-String)
    Check 'Audit chain verifies after restart' ($LASTEXITCODE -eq 0) $audit.Trim()
    $vaultCheck = (& $cli --vault $vault vault verify 2>&1 | Out-String)
    Check 'Vault database verifies after restart' ($LASTEXITCODE -eq 0) $vaultCheck.Trim()

    # -------------------------------------------------------------- uninstall
    $uninstall = Uninstall-Msi -Path $msi -Label 'fresh'
    Check 'Uninstall succeeds' ($uninstall.ExitCode -eq 0 -or $uninstall.ExitCode -eq 3010) "exit=$($uninstall.ExitCode)"
    Check 'Uninstall removes registration' ($null -eq (Find-KhemnoraInstall))
    Check 'Uninstall removes the desktop executable' (-not (Test-Path $exe)) $exe
    Check 'Uninstall preserves the vault database' (Test-Path $database) $database
    Check 'Uninstall preserves the vault configuration' (Test-Path (Join-Path $vault 'config.toml'))

    # ------------------------------------------------------ reinstall discovers
    $reinstall = Install-Msi -Path $msi -Label 'reinstall'
    Check 'Reinstall succeeds' ($reinstall.ExitCode -eq 0 -or $reinstall.ExitCode -eq 3010) "exit=$($reinstall.ExitCode)"
    $app = Start-InstalledApp -Executable $exe -Vault $vault -WebView $webview
    Check 'Reinstall opens the preserved vault' (Wait-TextLike -Root $app.Window -Pattern 'Home' -TimeoutSeconds 30)
    Check 'Reinstall does not repeat setup' (-not (Test-TextLike -Root $app.Window -Pattern 'Set up your vault'))
    $found = (& $cli --vault $vault --json search 'Isolated lifecycle persistence memory' 2>&1 | Out-String)
    Check 'Preserved vault still returns the memory' ($LASTEXITCODE -eq 0 -and $found -match 'Isolated lifecycle persistence memory')
    Check 'App closes before uninstall' (Close-TestApp -App $app -TimeoutSeconds 30)
    $app = $null

    # ----------------------------------------------------------------- upgrade
    if ($PreviousMsi -and (Test-Path $PreviousMsi)) {
        $preUpgrade = Uninstall-Msi -Path $msi -Label 'pre-upgrade'
        Check 'Current version uninstalls before the upgrade baseline' ($preUpgrade.ExitCode -eq 0 -or $preUpgrade.ExitCode -eq 3010) "exit=$($preUpgrade.ExitCode)"
        if ($preUpgrade.ExitCode -ne 0 -and $preUpgrade.ExitCode -ne 3010) { throw 'pre-upgrade uninstall failed' }

        $old = Install-Msi -Path $PreviousMsi -Label 'upgrade-base'
        Check 'Previous version installs' ($old.ExitCode -eq 0 -or $old.ExitCode -eq 3010) "exit=$($old.ExitCode)"
        if ($old.ExitCode -ne 0 -and $old.ExitCode -ne 3010) { throw 'previous version install failed' }
        $oldRegistration = Find-KhemnoraInstall
        $oldLocation = if ($oldRegistration -and $oldRegistration.InstallLocation) {
            $oldRegistration.InstallLocation.Trim('"')
        } else {
            ''
        }
        $oldDir = if ($oldLocation -and (Test-Path $oldLocation)) { $oldLocation } else { $installDir }
        $oldCli = Join-Path $oldDir 'binaries\khem.exe'
        Check 'Previous-version CLI is available' (Test-Path $oldCli) $oldCli
        if (-not (Test-Path $oldCli)) { throw 'previous-version CLI missing' }
        $upgradeVault = Join-Path $OutputDir 'upgrade-vault'
        New-Item -ItemType Directory -Force -Path $upgradeVault | Out-Null
        & $oldCli --vault $upgradeVault init | Out-Null
        & $oldCli --vault $upgradeVault mem add semantic 'Survives the installer upgrade' | Out-Null
        $upgrade = Install-Msi -Path $msi -Label 'upgrade'
        Check 'Upgrade to this version succeeds' ($upgrade.ExitCode -eq 0 -or $upgrade.ExitCode -eq 3010) "exit=$($upgrade.ExitCode)"
        $upgradedRegistration = Find-KhemnoraInstall
        Check 'Upgrade registers the new version' ($upgradedRegistration -and $upgradedRegistration.DisplayVersion -eq $version) $(if ($upgradedRegistration) { $upgradedRegistration.DisplayVersion } else { 'not registered' })
        $after = (& $cli --vault $upgradeVault --json search 'Survives the installer upgrade' 2>&1 | Out-String)
        Check 'Upgrade preserves the vault and its data' ($LASTEXITCODE -eq 0 -and $after -match 'Survives the installer upgrade')
        $app = Start-InstalledApp -Executable $exe -Vault $upgradeVault -WebView $webview
        Check 'Upgraded app starts on the existing vault' (Wait-TextLike -Root $app.Window -Pattern 'Home' -TimeoutSeconds 30)
        Check 'Upgraded app closes normally' (Close-TestApp -App $app -TimeoutSeconds 30)
        $app = $null
    } else {
        Check 'Upgrade from the previous supported version' $false 'pass -PreviousMsi with the previous installer' 'BLOCKED'
    }

    Check 'Interrupted install/uninstall failure injection' $false 'requires the disposable-machine run with deliberate msiexec termination' 'NOT TESTED'
} catch {
    $fatal = $_.Exception.Message
    Check 'Lifecycle harness completed without a fatal error' $false $fatal
} finally {
    if ($app -and $app.Process -and -not $app.Process.HasExited) { Stop-TestApp -App $app }
    $failed = @($checks | Where-Object { $_.status -eq 'FAIL' }).Count
    $report = [pscustomobject]@{
        version = $version
        isolated_session = $env:USERNAME
        vault = $vault
        msi = $msi
        started_at = $startedAt
        finished_at = (Get-Date).ToUniversalTime().ToString('o')
        scenarios = $checks.Count
        passed = @($checks | Where-Object { $_.status -eq 'PASS' }).Count
        failed = $failed
        blocked = @($checks | Where-Object { $_.status -eq 'BLOCKED' }).Count
        not_tested = @($checks | Where-Object { $_.status -eq 'NOT TESTED' }).Count
        fatal_error = $fatal
        checks = $checks
    }
    $reportPath = Join-Path $OutputDir 'isolated-lifecycle-report.json'
    $report | ConvertTo-Json -Depth 8 | Set-Content -Encoding utf8 $reportPath
    Write-Host "isolated lifecycle report: $reportPath"
    if ($failed -gt 0) { exit 1 }
}
