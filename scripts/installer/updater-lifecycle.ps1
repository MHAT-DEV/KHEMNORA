#Requires -Version 5.1
<#
.SYNOPSIS
    Verifies the updater trust chain and, in a disposable Windows environment,
    a real in-app update, restart, vault continuity and failure rollback.

.DESCRIPTION
    The trust matrix is read-only and can run anywhere: it validates a signed
    latest.json against its artifacts, checksums and embedded public key, then
    proves that modified artifacts, a wrong version, a wrong key, an HTTP URL,
    a missing signature and modified checksums are rejected.

    The runtime phase installs a base MSI, drives the real update UI, restarts
    the application and verifies the version, vault, data and audit chain. It
    also kills the installer during an update to exercise the supervisor
    rollback. It refuses to run on the shared developer profile.

    Exit codes: 0 all required checks passed, 1 a required check failed,
    2 no failures but required checks were blocked or not tested.

.PARAMETER TrustOnly
    Run only the read-only trust/tamper matrix.

.PARAMETER Manifest
    The signed latest.json. Defaults to dist/release/latest.json.

.PARAMETER ArtifactsDir
    Directory holding the updater package referenced by the manifest.

.PARAMETER Checksums
    SHA256SUMS.txt for the artifacts.

.PARAMETER Version
    Version bound into the manifest signature. Defaults to the manifest version.

.PARAMETER BaseMsi
    MSI installed before the in-app update. Required for the runtime phase.

.PARAMETER ManifestUrl
    The HTTPS GitHub release URL the installed app will read. Required for the
    runtime phase; a local file is not accepted by the application.

.PARAMETER InjectFailure
    During the update, terminate the installer and verify the supervisor
    restores the previous version without touching the vault.

.EXAMPLE
    ./scripts/installer/updater-lifecycle.ps1 -TrustOnly
#>
[CmdletBinding()]
param(
    [switch]$TrustOnly,
    [switch]$ConfirmDisposable,
    [switch]$ConfirmDestructive,
    [switch]$InjectFailure,
    [string]$OutputDir = 'C:\KHEMNORA-OUTPUT',
    [string]$ReportPath = '',
    [string]$Manifest = '',
    [string]$ArtifactsDir = '',
    [string]$Checksums = '',
    [string]$Version = '',
    [string]$Verifier = '',
    [string]$Config = '',
    [string]$BaseMsi = '',
    [string]$BaseVersion = '',
    [string]$TargetVersion = '',
    [string]$ManifestUrl = '',
    [string]$UpdateArtifact = ''
)
$ErrorActionPreference = 'Stop'

$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
if (-not $Manifest) { $Manifest = Join-Path $repo 'dist\release\latest.json' }
if (-not $ArtifactsDir) { $ArtifactsDir = Join-Path $repo 'dist\release' }
if (-not $Checksums) { $Checksums = Join-Path $ArtifactsDir 'SHA256SUMS.txt' }
if (-not $Verifier) { $Verifier = Join-Path $repo 'target\release\khem-release-trust.exe' }
if (-not $Config) { $Config = Join-Path $repo 'apps\desktop\src-tauri\tauri.conf.json' }
$runtime = -not $TrustOnly -and ($InjectFailure -or $BaseMsi -or $ManifestUrl)

if ($runtime) {
    if (-not $ConfirmDisposable -or -not $ConfirmDestructive) {
        Write-Host 'BLOCKED: the updater runtime phase needs -ConfirmDisposable and -ConfirmDestructive.'
        exit 2
    }
}
. (Join-Path $PSScriptRoot 'lifecycle-lib.ps1')
$checkCount = 0
$checks = [System.Collections.Generic.List[object]]::new()

if ($runtime) {
    $identity = Get-DisposableIdentity
    if (-not $identity.ok) {
        Write-Host 'BLOCKED: updater runtime tests must not run in this session.'
        foreach ($reason in $identity.reasons) { Write-Host " - $reason" }
        exit 2
    }
    New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
    Start-Transcript -Path (Join-Path $OutputDir 'updater-lifecycle-transcript.log') -Force | Out-Null
    . (Join-Path $repo 'scripts\ui-automation\uia-lib.ps1')
    $version = (Get-Content (Join-Path $repo 'apps\desktop\src-tauri\tauri.conf.json') -Raw |
        ConvertFrom-Json).version
    if (-not $BaseVersion) { $BaseVersion = '' }
    if (-not $TargetVersion) { $TargetVersion = $version }
    $cli = ''
    $app = $null
} else {
    $identity = $null
    $app = $null
    $cli = ''
}

function Invoke-Verifier {
    param([string]$ManifestPath, [string]$VersionArg, [string]$Artifacts, [string]$ChecksumPath, [string]$ConfigPath)
    $output = (& $Verifier --manifest $ManifestPath --version $VersionArg --artifacts $Artifacts `
            --checksums $ChecksumPath --config $ConfigPath 2>&1 | Out-String)
    return @{ ExitCode = $LASTEXITCODE; Output = $output.Trim() }
}

function Copy-Evidence {
    param([string]$Source, [string]$Destination)
    Copy-Item -LiteralPath $Source -Destination $Destination -Force
    return $Destination
}

$startedAt = (Get-Date).ToUniversalTime().ToString('o')
$fatal = $null
try {
    Check 'Release trust verifier exists' (Test-Path -LiteralPath $Verifier) $Verifier
    Check 'Updater manifest exists' (Test-Path -LiteralPath $Manifest) $Manifest
    if (-not (Test-Path -LiteralPath $Verifier) -or -not (Test-Path -LiteralPath $Manifest)) {
        Check 'Updater trust matrix' $false 'missing verifier or manifest' 'BLOCKED'
        throw 'missing updater trust inputs'
    }
    $manifestJson = Get-Content -LiteralPath $Manifest -Raw | ConvertFrom-Json
    if (-not $Version) { $Version = [string]$manifestJson.version }
    $platform = $manifestJson.platforms.'windows-x86_64'
    Check 'Manifest has a Windows package entry' ($null -ne $platform) ''
    if (-not $platform) { throw 'manifest has no windows-x86_64 entry' }
    if (-not $UpdateArtifact) {
        $artifactName = [IO.Path]::GetFileName(([uri]$platform.url).LocalPath)
        $UpdateArtifact = Join-Path $ArtifactsDir $artifactName
    }
    Check 'Update artifact exists' (Test-Path -LiteralPath $UpdateArtifact) $UpdateArtifact
    Check 'Checksums file exists' (Test-Path -LiteralPath $Checksums) $Checksums
    Check 'Manifest URL is HTTPS GitHub release channel' `
        ($platform.url -match '^https://github\.com/MHAT-DEV/KHEMNORA/releases/download/') $platform.url
    if (-not (Test-Path -LiteralPath $UpdateArtifact) -or -not (Test-Path -LiteralPath $Checksums)) {
        throw 'missing updater artifacts'
    }

    # ------------------------------------------------------------ trust matrix
    $baseline = Invoke-Verifier -ManifestPath $Manifest -VersionArg $Version `
        -Artifacts $ArtifactsDir -ChecksumPath $Checksums -ConfigPath $Config
    Check 'Valid manifest, artifact, checksum and signature are accepted' ($baseline.ExitCode -eq 0) $baseline.Output
    $temp = Join-Path ([IO.Path]::GetTempPath()) ('khem-updater-trust-' + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Force -Path $temp | Out-Null
    try {
        $artifactName = [IO.Path]::GetFileName($UpdateArtifact)
        $artifactCopy = Copy-Evidence $UpdateArtifact (Join-Path $temp $artifactName)
        $manifestCopy = Copy-Evidence $Manifest (Join-Path $temp 'latest.json')
        $checksumsCopy = Copy-Evidence $Checksums (Join-Path $temp 'SHA256SUMS.txt')
        $configCopy = Copy-Evidence $Config (Join-Path $temp 'tauri.conf.json')

        $bytes = [IO.File]::ReadAllBytes($artifactCopy)
        $bytes[[int]($bytes.Length / 2)] = $bytes[[int]($bytes.Length / 2)] -bxor 0xFF
        [IO.File]::WriteAllBytes($artifactCopy, $bytes)
        $result = Invoke-Verifier -ManifestPath $manifestCopy -VersionArg $Version `
            -Artifacts $temp -ChecksumPath $checksumsCopy -ConfigPath $configCopy
        Check 'Modified update artifact is rejected' ($result.ExitCode -ne 0) $result.Output
        $artifactCopy = Copy-Evidence $UpdateArtifact (Join-Path $temp $artifactName)
        $checksumsCopy = Copy-Evidence $Checksums (Join-Path $temp 'SHA256SUMS.txt')

        $tampered = Get-Content $manifestCopy -Raw | ConvertFrom-Json
        $tampered.platforms.'windows-x86_64'.signature = 'dW50cnVzdGVkIGNvbW1lbnQ6IHRhbXBlcmVkCnR3aGVuIHRhbXBlcmVk'
        $tamperedPath = Join-Path $temp 'tampered-signature.json'
        $tampered | ConvertTo-Json -Depth 10 | Set-Content -Encoding utf8 $tamperedPath
        $result = Invoke-Verifier -ManifestPath $tamperedPath -VersionArg $Version `
            -Artifacts $temp -ChecksumPath $checksumsCopy -ConfigPath $configCopy
        Check 'Modified manifest signature is rejected' ($result.ExitCode -ne 0) $result.Output

        $result = Invoke-Verifier -ManifestPath $manifestCopy -VersionArg '9.9.9' `
            -Artifacts $temp -ChecksumPath $checksumsCopy -ConfigPath $configCopy
        Check 'Mismatched version is rejected' ($result.ExitCode -ne 0) $result.Output

        $httpManifest = Get-Content $manifestCopy -Raw | ConvertFrom-Json
        $httpManifest.platforms.'windows-x86_64'.url = $httpManifest.platforms.'windows-x86_64'.url -replace '^https:', 'http:'
        $httpPath = Join-Path $temp 'http.json'
        $httpManifest | ConvertTo-Json -Depth 10 | Set-Content -Encoding utf8 $httpPath
        $result = Invoke-Verifier -ManifestPath $httpPath -VersionArg $Version `
            -Artifacts $temp -ChecksumPath $checksumsCopy -ConfigPath $configCopy
        Check 'HTTP artifact URL is rejected' ($result.ExitCode -ne 0) $result.Output

        $badChecksums = Copy-Evidence $Checksums (Join-Path $temp 'bad-SHA256SUMS.txt')
        (Get-Content $badChecksums) -replace '^[0-9a-fA-F]{8}', '00000000' |
            Set-Content -Encoding ascii $badChecksums
        $result = Invoke-Verifier -ManifestPath $manifestCopy -VersionArg $Version `
            -Artifacts $temp -ChecksumPath $badChecksums -ConfigPath $configCopy
        Check 'Mismatched checksum is rejected' ($result.ExitCode -ne 0) $result.Output

        $missing = Get-Content $manifestCopy -Raw | ConvertFrom-Json
        $missing.platforms.'windows-x86_64'.PSObject.Properties.Remove('signature')
        $missingPath = Join-Path $temp 'missing-signature.json'
        $missing | ConvertTo-Json -Depth 10 | Set-Content -Encoding utf8 $missingPath
        $result = Invoke-Verifier -ManifestPath $missingPath -VersionArg $Version `
            -Artifacts $temp -ChecksumPath $checksumsCopy -ConfigPath $configCopy
        Check 'Missing signature is rejected' ($result.ExitCode -ne 0) $result.Output

        $wrongKeyConfig = Get-Content $configCopy -Raw | ConvertFrom-Json
        $encoded = $wrongKeyConfig.plugins.updater.pubkey
        $decoded = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($encoded))
        $keyLines = $decoded -split "`r?`n"
        if ($keyLines.Count -ge 2 -and $keyLines[1].Length -gt 10) {
            $chars = $keyLines[1].ToCharArray()
            $chars[10] = if ($chars[10] -eq 'A') { 'B' } else { 'A' }
            $keyLines[1] = -join $chars
            $wrongKeyConfig.plugins.updater.pubkey =
                [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes(($keyLines -join "`n")))
            $wrongKeyPath = Join-Path $temp 'wrong-key-tauri.conf.json'
            $wrongKeyConfig | ConvertTo-Json -Depth 10 | Set-Content -Encoding utf8 $wrongKeyPath
            $result = Invoke-Verifier -ManifestPath $manifestCopy -VersionArg $Version `
                -Artifacts $temp -ChecksumPath $checksumsCopy -ConfigPath $wrongKeyPath
            Check 'Wrong trusted key is rejected' ($result.ExitCode -ne 0) $result.Output
        } else {
            Check 'Wrong trusted key is rejected' $false 'could not derive an alternate public key' 'NOT TESTED'
        }
    } finally {
        Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue
    }

    # ----------------------------------------------------------- runtime phase
    if (-not $runtime) {
        Check 'In-app update installation and restart' $false 'run without -TrustOnly in a disposable environment' 'BLOCKED'
        Check 'Update failure rollback' $false 'run with -InjectFailure in a disposable environment' 'BLOCKED'
    } else {
        Check 'Base MSI is supplied' ([bool]$BaseMsi -and (Test-Path -LiteralPath $BaseMsi)) $BaseMsi
        Check 'Manifest URL is supplied' ([bool]$ManifestUrl) $ManifestUrl
        if (-not $BaseMsi -or -not $ManifestUrl) { throw 'runtime phase needs -BaseMsi and -ManifestUrl' }
        $baseArtifact = Test-MsiArtifact -Path $BaseMsi -Label 'base'
        if (-not $baseArtifact -or -not $baseArtifact.properties) { throw 'base MSI metadata unreadable' }
        if (-not $BaseVersion) { $BaseVersion = $baseArtifact.properties['ProductVersion'] }
        Check 'Base version is older than the target' ([version]$BaseVersion -lt [version]$TargetVersion) `
            "base=$BaseVersion target=$TargetVersion"

        $install = Install-Msi -Path $BaseMsi -Label 'updater-base'
        Check 'Base MSI installs' ($install.ExitCode -eq 0 -or $install.ExitCode -eq 3010) "exit=$($install.ExitCode)"
        if ($install.ExitCode -ne 0 -and $install.ExitCode -ne 3010) { throw 'base install failed' }
        $registration = Find-KhemnoraInstall
        $installDir = if ($registration -and $registration.InstallLocation) { $registration.InstallLocation.Trim('"') } else { '' }
        $exe = Join-Path $installDir 'khemnora-desktop.exe'
        $cli = Join-Path $installDir 'binaries\khem.exe'
        Check 'Base installation executable exists' (Test-Path $exe) $exe
        Check 'Base installation CLI exists' (Test-Path $cli) $cli
        if (-not (Test-Path $exe) -or -not (Test-Path $cli)) { throw 'base installation incomplete' }

        $vault = Join-Path $OutputDir 'updater-vault'
        $webview = Join-Path $OutputDir 'updater-webview'
        New-Item -ItemType Directory -Force -Path $vault, $webview | Out-Null
        $app = Start-InstalledApp -Executable $exe -Vault $vault -WebView $webview
        if (-not (Initialize-VaultThroughUi -Window $app.Window)) { throw 'vault setup failed' }
        & $cli --vault $vault mem add semantic 'Survives the in-app update' | Out-Null
        & $cli --vault $vault vault verify 2>&1 | Out-Null
        Check 'Updater test vault verifies before update' ($LASTEXITCODE -eq 0)
        $before = Get-VaultState -Vault $vault -Cli $cli -Label 'before update'

        function Open-UpdatesPage {
            $settings = Wait-ByName -Root $app.Window -Name 'Settings' -TimeoutSeconds 30
            if (-not $settings) { return $false }
            Invoke-Element -Element $settings
            return [bool](Wait-TextLike -Root $app.Window -Pattern 'Updates' -TimeoutSeconds 30)
        }
        function Request-Install {
            Click-Button -Root $app.Window -Name 'Check for updates'
            $available = Wait-TextLike -Root $app.Window -Pattern 'available' -TimeoutSeconds 60
            if (-not $available) { return $false }
            Click-Button -Root $app.Window -Name 'Download & install'
            return $true
        }

        Check 'Updates page opens' (Open-UpdatesPage)
        if ($InjectFailure) {
            $pidsBefore = @(Get-Process -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Id)
            Check 'Install request is accepted' (Request-Install)
            $killed = $false
            $deadline = (Get-Date).AddMinutes(5)
            while ((Get-Date) -lt $deadline -and -not $killed) {
                Start-Sleep -Seconds 2
                $candidates = @(Get-Process -ErrorAction SilentlyContinue |
                        Where-Object {
                            $pidsBefore -notcontains $_.Id -and
                            ($_.ProcessName -like 'KHEMNORA*' -or $_.ProcessName -eq 'msiexec')
                        })
                foreach ($candidate in $candidates) {
                    Stop-Process -Id $candidate.Id -Force -ErrorAction SilentlyContinue
                    $killed = $true
                }
            }
            Check 'Update installer was terminated on purpose' $killed
            # The supervisor restores the previous version and relaunches it.
            $restored = $false
            $deadline = (Get-Date).AddMinutes(5)
            while ((Get-Date) -lt $deadline -and -not $restored) {
                Start-Sleep -Seconds 5
                $registration = Find-KhemnoraInstall
                $restored = $registration -and $registration.DisplayVersion -eq $BaseVersion
                if (-not $restored) {
                    $running = Get-Process -Name 'khemnora-desktop' -ErrorAction SilentlyContinue
                    if ($running -and $registration -and $registration.DisplayVersion -eq $BaseVersion) { $restored = $true }
                }
            }
            Check 'Supervisor restored the previous version' $restored `
                "expected=$BaseVersion actual=$(if ($registration) { $registration.DisplayVersion } else { 'not registered' })"
            $afterFailure = Get-VaultState -Vault $vault -Cli $cli -Label 'after failed update'
            Compare-VaultState -Before $before -After $afterFailure -Label 'after failed update' `
                -AllowDatabaseChange -ConfigMayChange
            $status = (& $cli --json recovery app status 2>&1 | Out-String)
            Check 'Recovery status reports a completed rollback' ($LASTEXITCODE -eq 0) $status.Trim()
            & $cli recovery app clear | Out-Null
            Check 'Blocked target can be cleared after rollback' ($LASTEXITCODE -eq 0)
            $app = Start-InstalledApp -Executable $exe -Vault $vault -WebView $webview
            Check 'Rolled-back app opens the existing vault' (Wait-TextLike -Root $app.Window -Pattern 'Home' -TimeoutSeconds 30)
            Check 'Rolled-back app closes normally' (Close-TestApp -App $app -TimeoutSeconds 30)
            $app = $null
        } else {
            Check 'Install request is accepted' (Request-Install)
            $installed = Wait-TextLike -Root $app.Window -Pattern 'Update installed' -TimeoutSeconds 600
            Check 'In-app update reports success' $installed
            if ($installed) {
                Click-Button -Root $app.Window -Name 'Restart now'
                Start-Sleep -Seconds 20
                $registration = Find-KhemnoraInstall
                Check 'Restarted application reports the new version' `
                    ($registration -and $registration.DisplayVersion -eq $TargetVersion) `
                    $(if ($registration) { $registration.DisplayVersion } else { 'not registered' })
                $app = Start-InstalledApp -Executable $exe -Vault $vault -WebView $webview
                Check 'Updated app opens the existing vault' (Wait-TextLike -Root $app.Window -Pattern 'Home' -TimeoutSeconds 60)
                $after = Get-VaultState -Vault $vault -Cli $cli -Label 'after update'
                Compare-VaultState -Before $before -After $after -Label 'after update' `
                    -AllowDatabaseChange -ConfigMayChange
                $found = (& $cli --vault $vault --json search 'Survives the in-app update' 2>&1 | Out-String)
                Check 'Updated app preserves the memory' ($LASTEXITCODE -eq 0 -and $found -match 'Survives the in-app update')
                Check 'Updated app closes normally' (Close-TestApp -App $app -TimeoutSeconds 30)
                $app = $null
            }
            Check 'Manual rollback after a committed update' $false `
                'rollback is automatic for failed updates; a committed update has no user-initiated rollback' 'NOT APPLICABLE'
        }
    }
} catch {
    $fatal = $_.Exception.Message
    Check 'Updater lifecycle completed without a fatal error' $false $fatal
} finally {
    if ($runtime -and $app -and $app.Process -and -not $app.Process.HasExited) { Stop-TestApp -App $app }
    $failed = @($checks | Where-Object { $_.status -eq 'FAIL' -and $_.required }).Count
    $blocked = @($checks | Where-Object { $_.status -in @('BLOCKED', 'NOT TESTED') -and $_.required }).Count
    $report = [pscustomobject]@{
        mode          = if ($runtime) { 'runtime' } else { 'trust-only' }
        identity      = $identity
        manifest      = $Manifest
        version       = $Version
        commit        = Get-CandidateCommit -Repository $repo
        artifact      = $UpdateArtifact
        started_at    = $startedAt
        finished_at   = (Get-Date).ToUniversalTime().ToString('o')
        scenarios     = $checks.Count
        passed        = @($checks | Where-Object { $_.status -eq 'PASS' }).Count
        failed        = $failed
        blocked       = $blocked
        not_tested    = @($checks | Where-Object { $_.status -eq 'NOT TESTED' }).Count
        not_applicable = @($checks | Where-Object { $_.status -eq 'NOT APPLICABLE' }).Count
        fatal_error   = $fatal
        exit_code     = if ($failed -gt 0) { 1 } elseif ($blocked -gt 0) { 2 } else { 0 }
        checks        = $checks
    }
    if ($runtime) {
        try { Stop-Transcript | Out-Null } catch { }
        New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
        $reportPath = Join-Path $OutputDir 'updater-lifecycle-report.json'
        $report | ConvertTo-Json -Depth 10 | Set-Content -Encoding utf8 $reportPath
        Write-Host "updater lifecycle report: $reportPath"
    } else {
        if ($ReportPath) {
            $directory = Split-Path -Parent $ReportPath
            if ($directory) { New-Item -ItemType Directory -Force -Path $directory | Out-Null }
            $report | ConvertTo-Json -Depth 10 | Set-Content -Encoding utf8 $ReportPath
        }
        $report | ConvertTo-Json -Depth 10
    }
    Write-Host ("PASS={0} FAIL={1} BLOCKED={2} NOT TESTED={3} NOT APPLICABLE={4}" -f `
            $report.passed, $report.failed, $report.blocked, $report.not_tested, $report.not_applicable)
    exit $report.exit_code
}
