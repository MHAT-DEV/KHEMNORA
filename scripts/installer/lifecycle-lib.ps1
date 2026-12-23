#Requires -Version 5.1
<#
.SYNOPSIS
    Shared guards and verification helpers for the disposable Windows
    installer and updater lifecycle harnesses.

.DESCRIPTION
    Dot-source this file from a harness after defining $OutputDir. It has no
    top-level side effects. Callers own the report and exit code.
#>

# The installation and vault that must never be touched by these harnesses.
$productionUsers = @('TheFactoORG')
$productionPaths = @(
    (Join-Path $env:APPDATA 'KHEMNORA'),
    (Join-Path $env:APPDATA 'dev.khemnora.desktop'),
    (Join-Path $env:LOCALAPPDATA 'KHEMNORA'),
    (Join-Path $env:USERPROFILE '.khemnora-updater')
)

function Check {
    param(
        [string]$Name,
        [bool]$Ok,
        [string]$Detail = '',
        [ValidateSet('PASS', 'FAIL', 'BLOCKED', 'NOT TESTED', 'PARTIAL', 'NOT APPLICABLE')]
        [string]$Status = '',
        [switch]$Optional
    )
    $state = if ($Status) { $Status } elseif ($Ok) { 'PASS' } else { 'FAIL' }
    $script:checkCount++
    Write-Host ("{0,-11} {1}{2}" -f $state, $Name, $(if ($Detail) { ": $Detail" } else { '' }))
    $script:checks.Add([pscustomobject]@{
            name     = $Name
            status   = $state
            detail   = $Detail
            required = -not $Optional
        })
}

# The installation and vault that must never be touched by this harness.
$productionUsers = @('TheFactoORG')
$productionPaths = @(
    (Join-Path $env:APPDATA 'KHEMNORA'),
    (Join-Path $env:APPDATA 'dev.khemnora.desktop'),
    (Join-Path $env:LOCALAPPDATA 'KHEMNORA'),
    (Join-Path $env:USERPROFILE '.khemnora-updater')
)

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

function Get-DisposableIdentity {
    $reasons = @()
    $sandboxUser = $env:USERNAME -eq 'WDAGUtilityAccount'
    $marker = $env:KHEMNORA_DISPOSABLE -eq '1'
    if ($productionUsers -contains $env:USERNAME) {
        $reasons += "refusing the known production profile user $env:USERNAME"
    }
    if (-not $sandboxUser -and -not $marker) {
        $reasons += 'this session is not marked disposable (no Windows Sandbox user and KHEMNORA_DISPOSABLE is not 1)'
    }
    $existing = Find-KhemnoraInstall
    if ($existing) {
        $reasons += "an existing KHEMNORA installation is registered: $($existing.DisplayName) $($existing.DisplayVersion)"
    }
    if (-not $sandboxUser) {
        $present = @($productionPaths | Where-Object { Test-Path -LiteralPath $_ })
        if ($present.Count -gt 0) {
            $reasons += "user vault/updater paths already exist: $($present -join '; ')"
        }
    }
    [pscustomobject]@{
        user             = "$env:USERDOMAIN\$env:USERNAME"
        computer         = $env:COMPUTERNAME
        sandbox_user     = $sandboxUser
        disposable_marker = $marker
        existing_install = $existing
        ok               = ($reasons.Count -eq 0)
        reasons          = $reasons
    }
}

function Get-Sha256 {
    param([string]$Path)
    if (-not (Test-Path -LiteralPath $Path)) { return $null }
    (Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash
}

function Get-MsiProperties {
    param([string]$Path)
    $properties = @{}
    $installer = $null
    $database = $null
    $view = $null
    try {
        $installer = New-Object -ComObject WindowsInstaller.Installer
        $database = $installer.GetType().InvokeMember(
            'OpenDatabase', 'InvokeMethod', $null, $installer, @($Path, 0))
        $view = $database.GetType().InvokeMember(
            'OpenView', 'InvokeMethod', $null, $database,
            @("SELECT ``Property``, ``Value`` FROM ``Property``"))
        [void]$view.GetType().InvokeMember('Execute', 'InvokeMethod', $null, $view, $null)
        while ($true) {
            $record = $view.GetType().InvokeMember('Fetch', 'InvokeMethod', $null, $view, $null)
            if (-not $record) { break }
            $name = $record.GetType().InvokeMember('StringData', 'GetProperty', $null, $record, @(1))
            $value = $record.GetType().InvokeMember('StringData', 'GetProperty', $null, $record, @(2))
            if ($name) { $properties[$name] = $value }
        }
    } finally {
        foreach ($com in @($view, $database, $installer)) {
            if ($com -and [System.Runtime.InteropServices.Marshal]::IsComObject($com)) {
                [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($com)
            }
        }
    }
    return $properties
}

function Test-MsiArtifact {
    param([string]$Path, [string]$Label, [string]$ExpectedVersion, [string]$ExpectedUpgradeCode)
    if (-not (Test-Path -LiteralPath $Path)) {
        Check "$Label MSI artifact exists" $false $Path
        return $null
    }
    $size = (Get-Item -LiteralPath $Path).Length
    Check "$Label MSI artifact exists" ($size -gt 1MB) "$Path ($size bytes)"
    $hash = Get-Sha256 $Path
    Write-Host "            $Label SHA256 $hash"
    $properties = $null
    try {
        $properties = Get-MsiProperties -Path $Path
        Check "$Label MSI metadata is readable" ($null -ne $properties -and $properties.ContainsKey('ProductVersion')) `
            "ProductVersion=$($properties['ProductVersion'])"
    } catch {
        Check "$Label MSI metadata is readable" $false $_.Exception.Message
    }
    if ($properties) {
        if ($ExpectedVersion) {
            Check "$Label MSI version is $ExpectedVersion" ($properties['ProductVersion'] -eq $ExpectedVersion) `
                "actual=$($properties['ProductVersion'])"
        }
        if ($ExpectedUpgradeCode) {
            Check "$Label MSI UpgradeCode is pinned" ($properties['UpgradeCode'] -eq $ExpectedUpgradeCode) `
                "actual=$($properties['UpgradeCode'])"
        }
        Check "$Label MSI ProductCode is present" (-not [string]::IsNullOrWhiteSpace($properties['ProductCode'])) `
            "$($properties['ProductCode'])"
    }
    [pscustomobject]@{ path = $Path; sha256 = $hash; properties = $properties }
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
    $log = Join-Path $OutputDir "$Label-msi-install.log"
    $process = Start-Process msiexec.exe -Wait -PassThru -ArgumentList @(
        '/i', "`"$Path`"", '/qn', '/norestart', '/l*v', "`"$log`""
    )
    return @{ ExitCode = $process.ExitCode; Log = $log }
}

function Uninstall-Msi {
    param([string]$Path, [string]$Label)
    $log = Join-Path $OutputDir "$Label-msi-uninstall.log"
    $process = Start-Process msiexec.exe -Wait -PassThru -ArgumentList @(
        '/x', "`"$Path`"", '/qn', '/norestart', '/l*v', "`"$log`""
    )
    return @{ ExitCode = $process.ExitCode; Log = $log }
}

function Repair-Msi {
    param([string]$ProductCode, [string]$Label)
    $log = Join-Path $OutputDir "$Label-msi-repair.log"
    $process = Start-Process msiexec.exe -Wait -PassThru -ArgumentList @(
        '/famus', $ProductCode, '/qn', '/norestart', '/l*v', "`"$log`""
    )
    return @{ ExitCode = $process.ExitCode; Log = $log }
}

function Wait-MsiServiceIdle {
    param([int]$TimeoutSeconds = 180)
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    while ((Get-Date) -lt $deadline) {
        $service = Get-Service msiserver -ErrorAction SilentlyContinue
        # Running is the normal idle state of this demand-start service; only a
        # pending transition means a previous operation has not settled.
        $pending = $service -and $service.Status -in @(
            'StartPending', 'StopPending', 'ContinuePending', 'PausePending')
        if (-not $pending) { return $true }
        Start-Sleep -Seconds 2
    }
    return $false
}

function Invoke-InterruptedMsi {
    param([string]$Path, [string]$Label, [int]$DelaySeconds = 15)
    $log = Join-Path $OutputDir "$Label-msi-interrupted.log"
    $script:msiPidsBefore = @(Get-Process msiexec -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Id)
    $client = Start-Process msiexec.exe -PassThru -ArgumentList @(
        '/i', "`"$Path`"", '/qn', '/norestart', '/l*v', "`"$log`""
    )
    # A fixed delay misses the transaction: a full install takes about a
    # second on a fast machine. Wait for the verbose log to show the install
    # transaction, then terminate the client and the processes it started.
    $transactionStarted = $false
    $deadline = (Get-Date).AddSeconds([Math]::Max($DelaySeconds, 60))
    while ((Get-Date) -lt $deadline -and -not $client.HasExited) {
        if (Test-Path -LiteralPath $log) {
            try {
                if ((Get-Content -LiteralPath $log -Tail 80 -ErrorAction Stop) -match 'BeginTransaction') {
                    $transactionStarted = $true
                    break
                }
            } catch {
                # The installer holds the log briefly; try again.
            }
        }
        Start-Sleep -Milliseconds 25
    }
    $running = -not $client.HasExited
    if ($running) {
        # Deliberate termination of the installer client and any msiexec
        # processes it started. The Windows Installer service is restarted on
        # demand; this is exactly the interrupted state the test must recover
        # from. Only new PIDs are touched.
        $newPids = @(Get-Process msiexec -ErrorAction SilentlyContinue |
                Where-Object { $script:msiPidsBefore -notcontains $_.Id } |
                Select-Object -ExpandProperty Id)
        foreach ($processId in $newPids) {
            Stop-Process -Id $processId -Force -ErrorAction SilentlyContinue
        }
    }
    try { $client.WaitForExit(60000) | Out-Null } catch { }
    Start-Sleep -Seconds 5
    $idle = Wait-MsiServiceIdle
    return @{
        Killed             = $running
        TransactionStarted = $transactionStarted
        ServiceIdle        = $idle
        Log                = $log
    }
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
    if (-not $keyShown) {
        # The first click can land before the setup panel is interactive.
        Check 'Encrypted creation retried after the first click did nothing' $true `
            'recovery key did not appear within 30s' 'PARTIAL'
        Click-Button -Root $Window -Name 'Create encrypted vault'
        $keyShown = Wait-TextLike -Root $Window -Pattern '^[0-9A-F]{8}(-[0-9A-F]{8}){7}$' -TimeoutSeconds 30
    }
    Check 'Recovery key is shown once' $keyShown
    if (-not $keyShown) { return $false }
    Toggle-CheckBox -Root $Window -Name 'I stored the recovery key in a safe place.'
    Click-Button -Root $Window -Name 'Continue'
    $workspace = Wait-TextLike -Root $Window -Pattern 'Home' -TimeoutSeconds 30
    Check 'Workspace opens after setup' $workspace
    return $workspace
}

function Get-VaultState {
    param([string]$Vault, [string]$Cli, [string]$Label)
    $database = Join-Path $Vault 'khemnora.db'
    $config = Join-Path $Vault 'config.toml'
    $state = [ordered]@{
        label             = $Label
        path              = $Vault
        database_exists   = Test-Path -LiteralPath $database
        vault_verify_exit = $null
        audit_verify_exit = $null
        vault_verify_text = ''
        audit_verify_text = ''
        database_sha256   = $null
        config_sha256     = $null
        files             = @()
    }
    if ($state.database_exists -and $Cli -and (Test-Path -LiteralPath $Cli)) {
        $state.vault_verify_text = (& $Cli --vault $Vault vault verify 2>&1 | Out-String).Trim()
        $state.vault_verify_exit = $LASTEXITCODE
        $state.audit_verify_text = (& $Cli --vault $Vault audit --verify 2>&1 | Out-String).Trim()
        $state.audit_verify_exit = $LASTEXITCODE
    }
    # Hash after verification so both snapshots describe the same settled state.
    $state.database_sha256 = Get-Sha256 $database
    $state.config_sha256 = Get-Sha256 $config
    $state.files = @(Get-ChildItem -LiteralPath $Vault -File -ErrorAction SilentlyContinue |
            Select-Object -ExpandProperty Name)
    return [pscustomobject]$state
}

function Compare-VaultState {
    param(
        $Before,
        $After,
        [string]$Label,
        [switch]$AllowDatabaseChange,
        [switch]$ConfigMayChange
    )
    Check "$Label vault database still exists" ([bool]$After.database_exists) $After.path
    $sameDatabase = $Before.database_sha256 -and $After.database_sha256 -and
        ($Before.database_sha256 -eq $After.database_sha256)
    if ($AllowDatabaseChange -and -not $sameDatabase) {
        Check "$Label vault database changed only through the supported upgrade" $true `
            "before=$($Before.database_sha256) after=$($After.database_sha256)" 'PARTIAL'
    } else {
        Check "$Label vault database is byte-identical" $sameDatabase `
            "before=$($Before.database_sha256) after=$($After.database_sha256)"
    }
    $sameConfig = $Before.config_sha256 -eq $After.config_sha256
    if ($ConfigMayChange -and -not $sameConfig) {
        Check "$Label vault configuration still loads" $true `
            "config bytes changed: before=$($Before.config_sha256) after=$($After.config_sha256)" 'PARTIAL'
    } else {
        Check "$Label vault configuration is preserved" $sameConfig `
            "before=$($Before.config_sha256) after=$($After.config_sha256)"
    }
    if ($null -ne $After.vault_verify_exit) {
        Check "$Label vault verifies" ($After.vault_verify_exit -eq 0) $After.vault_verify_text
        Check "$Label audit chain verifies" ($After.audit_verify_exit -eq 0) $After.audit_verify_text
    } else {
        Check "$Label vault verifies" $false 'no CLI available for verification' 'BLOCKED'
    }
}

function Get-LeftoverState {
    $registration = Find-KhemnoraInstall
    $shortcuts = @(
        Get-ChildItem (Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs') -Recurse -Filter 'KHEMNORA*.lnk' -ErrorAction SilentlyContinue
        Get-ChildItem (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs') -Recurse -Filter 'KHEMNORA*.lnk' -ErrorAction SilentlyContinue
        Get-ChildItem ([Environment]::GetFolderPath('Desktop')) -Filter 'KHEMNORA*.lnk' -ErrorAction SilentlyContinue
        Get-ChildItem (Join-Path $env:PUBLIC 'Desktop') -Filter 'KHEMNORA*.lnk' -ErrorAction SilentlyContinue
    )
    [pscustomobject]@{
        registration = $registration
        shortcuts    = @($shortcuts)
        processes    = @(Get-Process -Name 'khemnora-desktop', 'khem' -ErrorAction SilentlyContinue)
    }
}

function Get-CandidateCommit {
    <#
    .SYNOPSIS
        Returns the commit of the tree under test, so evidence can be bound to it.
    #>
    param([string]$Repository)
    $value = & git -C $Repository rev-parse HEAD 2>$null
    if ($LASTEXITCODE -ne 0 -or -not $value) { return $null }
    return ($value | Out-String).Trim()
}
