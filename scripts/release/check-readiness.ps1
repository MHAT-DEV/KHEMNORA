#Requires -Version 5.1
<#
.SYNOPSIS
    Reproducible v0.5.0 release-readiness gate for KHEMNORA.

.DESCRIPTION
    Collects repository, build, release-trust, installer, signing, updater and
    multilingual evidence into one machine-readable report plus a human
    summary. Every gate records PASS, FAIL, BLOCKED, NOT TESTED, PARTIAL or
    NOT APPLICABLE.

    Production mode fails closed: any mandatory gate that is not PASS keeps the
    verdict at NOT READY and exits 1. Development mode runs without production
    certificates and labels blocked external prerequisites clearly; it exits 1
    only for an actual FAIL.

    No release, tag or asset is created by this script.

.PARAMETER Mode
    Production or Development. Defaults to Development.

.PARAMETER SkipTests
    Skips cargo/npm test and lint commands; they are reported NOT TESTED.

.PARAMETER SkipBuild
    Skips the production frontend and Rust builds; they are reported NOT TESTED.

.PARAMETER OutputPath
    Writes the JSON report here. Defaults to target/readiness/readiness.json.

.PARAMETER InstallerReport
    isolated-lifecycle-report.json from a disposable-environment run.

.PARAMETER UpdaterReport
    updater-lifecycle-report.json from a disposable-environment run.

.PARAMETER EvidenceDir
    Directory searched for both reports. Defaults to docs/release-evidence.

.EXAMPLE
    ./scripts/release/check-readiness.ps1 -Mode Development -SkipTests
#>
[CmdletBinding()]
param(
    [ValidateSet('Production', 'Development')]
    [string]$Mode = 'Development',
    [switch]$SkipTests,
    [switch]$SkipBuild,
    [switch]$FetchAudit,
    [string]$OutputPath = '',
    [switch]$Json,
    [string]$InstallerReport = '',
    [string]$UpdaterReport = '',
    [string]$EvidenceDir = ''
)
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
Set-Location $repo
. (Join-Path $PSScriptRoot 'readiness-lib.ps1')
if (-not $EvidenceDir) { $EvidenceDir = Join-Path $repo 'docs\release-evidence' }
if (-not $OutputPath) { $OutputPath = Join-Path $repo 'target\readiness\readiness.json' }

$gates = [System.Collections.Generic.List[object]]::new()
$counts = @{
    'PASS' = 0; 'FAIL' = 0; 'BLOCKED' = 0; 'NOT TESTED' = 0; 'PARTIAL' = 0; 'NOT APPLICABLE' = 0
}
$testCounts = @{}
$evidenceRecords = [System.Collections.Generic.List[object]]::new()
$validStatuses = @('PASS', 'FAIL', 'BLOCKED', 'NOT TESTED', 'PARTIAL', 'NOT APPLICABLE')

function Add-Gate {
    param(
        [string]$Id,
        [string]$Area,
        [string]$Name,
        [string]$Status,
        [string]$Evidence = '',
        [string]$Limitation = '',
        [string]$Prerequisite = '',
        [bool]$Mandatory = $true
    )
    if ($validStatuses -notcontains $Status) { throw "invalid gate status $Status" }
    if ($gates | Where-Object { $_.id -eq $Id }) {
        throw "duplicate gate id $Id; a later result must never overwrite an earlier one"
    }
    $counts[$Status]++
    $gate = [pscustomobject]@{
        id           = $Id
        area         = $Area
        name         = $Name
        status       = $Status
        evidence     = $Evidence
        limitation   = $Limitation
        prerequisite = $Prerequisite
        mandatory    = $Mandatory
    }
    $gates.Add($gate)
    Write-Host ("{0,-12} {1,-22} {2}{3}" -f $Status, $Id, $Name,
        $(if ($Evidence) { " :: $Evidence" } else { '' }))
}

function Invoke-GateCommand {
    param(
        [string]$Id,
        [string]$Area,
        [string]$Name,
        [string]$Executable,
        [string[]]$Arguments = @(),
        [string]$WorkingDirectory = $repo,
        [bool]$Mandatory = $true,
        [int]$MinimumTests = 0,
        [string]$RequiredPattern = ''
    )
    if (-not (Get-Command $Executable -ErrorAction SilentlyContinue)) {
        Add-Gate $Id $Area $Name 'BLOCKED' "$Executable is not installed" `
            'the command could not run' "install $Executable" $Mandatory
        return $null
    }
    $previousLocation = Get-Location
    try {
        Set-Location -LiteralPath $WorkingDirectory
        $output = Remove-AnsiEscape (& $Executable @Arguments 2>&1 | Out-String)
        $code = $LASTEXITCODE
    } finally {
        Set-Location -LiteralPath $previousLocation
    }
    $tail = (($output -split "`r?`n") | Where-Object { $_.Trim() } | Select-Object -Last 3) -join ' | '
    $measured = Measure-TestResult -Output $output
    if ($code -eq 0 -and $RequiredPattern -and $output -notmatch $RequiredPattern) {
        Add-Gate $Id $Area $Name 'FAIL' "exit 0 but output did not match '$RequiredPattern' :: $tail" `
            'a command that exits 0 without the expected evidence is not a pass' '' $Mandatory
    } elseif ($code -eq 0 -and $MinimumTests -gt 0 -and $measured.passed -lt $MinimumTests) {
        Add-Gate $Id $Area $Name 'FAIL' "exit 0 but only $($measured.passed) test(s) passed (minimum $MinimumTests) :: $tail" `
            'a filter that matches nothing must not count as evidence' '' $Mandatory
    } elseif ($code -eq 0) {
        Add-Gate $Id $Area $Name 'PASS' $(if ($tail) { $tail } else { 'exit 0' }) '' '' $Mandatory
    } else {
        Add-Gate $Id $Area $Name 'FAIL' "exit $code :: $tail" '' '' $Mandatory
    }
    return $output
}

# ------------------------------------------------------------- versions/schema
$version = (Get-Content (Join-Path $repo 'apps\desktop\src-tauri\tauri.conf.json') -Raw |
    ConvertFrom-Json).version
$workspaceVersion = ((Get-Content (Join-Path $repo 'Cargo.toml') -Raw) -split "`r?`n" |
    Where-Object { $_ -match '^version\s*=\s*"' } | Select-Object -First 1) -replace '^version\s*=\s*"|"$', ''
$desktopCargoVersion = ((Get-Content (Join-Path $repo 'apps\desktop\src-tauri\Cargo.toml') -Raw) -split "`r?`n" |
    Where-Object { $_ -match '^version\s*=\s*"' } | Select-Object -First 1) -replace '^version\s*=\s*"|"$', ''
$packageVersion = (Get-Content (Join-Path $repo 'apps\desktop\package.json') -Raw | ConvertFrom-Json).version
$changelog = Get-Content (Join-Path $repo 'CHANGELOG.md') -Raw
$schemaVersion = (([regex]::Matches(
            (Get-Content (Join-Path $repo 'crates\khemnora-core\src\migrations.rs') -Raw),
            'version:\s*(\d+)') | ForEach-Object { [int]$_.Groups[1].Value }) | Measure-Object -Maximum).Maximum

# ------------------------------------------------------------ repository gates
$branch = (& git rev-parse --abbrev-ref HEAD 2>&1 | Out-String).Trim()
$commit = (& git rev-parse HEAD 2>&1 | Out-String).Trim()
if ($Mode -eq 'Production') {
    Add-Gate 'repo.branch' 'Repository' 'Expected branch is main' `
        $(if ($branch -eq 'main') { 'PASS' } else { 'FAIL' }) "branch=$branch" '' 'check out main'
} else {
    Add-Gate 'repo.branch' 'Repository' 'Expected branch is main' `
        $(if ($branch -eq 'main') { 'PASS' } else { 'PARTIAL' }) "branch=$branch" 'development mode allows another branch'
}
$versionOk = ($workspaceVersion -eq $version) -and ($desktopCargoVersion -eq $version) -and
    ($packageVersion -eq $version) -and $changelog.Contains("## [$version]")
Add-Gate 'repo.version' 'Repository' 'Version consistency across manifests and changelog' `
    $(if ($versionOk) { 'PASS' } else { 'FAIL' }) `
    "tauri=$version workspace=$workspaceVersion desktop-cargo=$desktopCargoVersion package=$packageVersion changelog=$($changelog.Contains("## [$version]"))"
$dirty = @(& git status --porcelain --untracked-files=no 2>&1)
Add-Gate 'repo.clean' 'Repository' 'Clean tracked working tree' `
    $(if ($dirty.Count -eq 0) { 'PASS' } else { 'FAIL' }) `
    $(if ($dirty.Count -eq 0) { 'no tracked modifications' } else { "$($dirty.Count) tracked entries" })
$trackedSensitive = @(& git ls-files 2>&1 | Where-Object { $_ -match '\.(pfx|p12|key|pem|jks)$' })
$privateKeyHits = @(& git grep -n -I -E 'BEGIN (RSA |EC |OPENSSH |PGP )?PRIVATE KEY' -- . 2>&1)
Add-Gate 'repo.secrets' 'Repository' 'No committed signing keys or secrets' `
    $(if ($trackedSensitive.Count -eq 0 -and $privateKeyHits.Count -eq 0) { 'PASS' } else { 'FAIL' }) `
    "key-files=$($trackedSensitive.Count) private-key-blocks=$($privateKeyHits.Count)"
Add-Gate 'repo.schema' 'Repository' 'Schema is v13 (no unexpected migration)' `
    $(if ($schemaVersion -eq 13) { 'PASS' } else { 'FAIL' }) "latest migration=$schemaVersion"
$requiredDocs = @(
    'CHANGELOG.md', 'SECURITY.md', 'INSTALLATION_AND_UPGRADE.md',
    'docs\V050_READINESS.md', 'docs\SIGNING.md', 'docs\UPDATES.md',
    'docs\MULTILINGUAL.md', 'docs\RELEASE.md', 'docs\READINESS_GATE.md',
    'docs\LINUX_TESTING.md'
)
$missingDocs = @($requiredDocs | Where-Object { -not (Test-Path (Join-Path $repo $_)) })
Add-Gate 'repo.docs' 'Repository' 'Required release documentation is present' `
    $(if ($missingDocs.Count -eq 0) { 'PASS' } else { 'FAIL' }) `
    $(if ($missingDocs.Count -eq 0) { "$($requiredDocs.Count) documents" } else { "missing: $($missingDocs -join ', ')" })

# --------------------------------------------------------------- build and test
if ($SkipTests) {
    foreach ($pair in @(
            @('build.fmt', 'Rust formatting'), @('build.clippy', 'Clippy with warnings denied'),
            @('build.rust-tests', 'Rust workspace tests'), @('build.frontend-tests', 'Frontend tests'),
            @('build.typescript', 'TypeScript checks'), @('build.doc', 'Documentation build'),
            @('build.audit', 'Dependency audit'), @('gate.self-tests', 'Readiness evidence validation self-tests'))) {
        Add-Gate $pair[0] 'Build' $pair[1] 'NOT TESTED' 'skipped by -SkipTests' 'no evidence in this run'
    }
} else {
    $testHost = if (Get-Command pwsh -ErrorAction SilentlyContinue) { 'pwsh' } else { 'powershell' }
    Invoke-GateCommand 'gate.self-tests' 'Build' 'Readiness evidence validation self-tests' $testHost `
        @('-NoProfile', '-File', (Join-Path $repo 'scripts\release\readiness-gate.tests.ps1')) `
        -RequiredPattern 'all readiness helper assertions passed' | Out-Null
    Invoke-GateCommand 'build.fmt' 'Build' 'Rust formatting' 'cargo' @('fmt', '--all', '--', '--check') | Out-Null
    Invoke-GateCommand 'build.clippy' 'Build' 'Clippy with warnings denied' 'cargo' @('clippy', '--workspace', '--all-targets', '--', '-D', 'warnings') | Out-Null
    $rustTests = Invoke-GateCommand 'build.rust-tests' 'Build' 'Rust workspace tests' 'cargo' @('test', '--workspace') -MinimumTests 1
    if ($rustTests) {
        $measured = Measure-TestResult -Output $rustTests
        $testCounts['rust'] = @{ passed = $measured.passed; failed = $measured.failed; ignored = $measured.ignored; suites = $measured.suites }
    }
    $frontendTests = Invoke-GateCommand 'build.frontend-tests' 'Build' 'Frontend tests' 'npm' @('test') (Join-Path $repo 'apps\desktop') `
        -RequiredPattern 'Tests\s+[1-9]\d* passed'
    if ($frontendTests) {
        $match = [regex]::Match($frontendTests, 'Tests\s+(\d+) passed')
        if ($match.Success) { $testCounts['frontend'] = @{ passed = [int]$match.Groups[1].Value } }
    }
    Invoke-GateCommand 'build.typescript' 'Build' 'TypeScript checks' 'npx' @('tsc', '--noEmit') (Join-Path $repo 'apps\desktop') | Out-Null
    Invoke-GateCommand 'build.doc' 'Build' 'Documentation build' 'cargo' @('doc', '--workspace', '--no-deps') | Out-Null
    if (Get-Command cargo-audit -ErrorAction SilentlyContinue) {
        # --no-fetch is reproducible offline; CI has network but no advisory
        # database yet, so it asks for the database to be fetched there.
        $auditArguments = if ($FetchAudit) { @('audit') } else { @('audit', '--no-fetch') }
        Invoke-GateCommand 'build.audit' 'Build' 'Dependency audit' 'cargo' $auditArguments | Out-Null
    } else {
        Add-Gate 'build.audit' 'Build' 'Dependency audit' 'BLOCKED' 'cargo-audit is not installed' `
            'the audit could not run' 'install cargo-audit'
    }
}
if ($SkipBuild) {
    Add-Gate 'build.frontend-production' 'Build' 'Production frontend build' 'NOT TESTED' 'skipped by -SkipBuild' 'no evidence in this run'
    Add-Gate 'build.release' 'Build' 'Rust release build' 'NOT TESTED' 'skipped by -SkipBuild' 'no evidence in this run'
} else {
    Invoke-GateCommand 'build.frontend-production' 'Build' 'Production frontend build' 'npm' @('run', 'build') (Join-Path $repo 'apps\desktop') | Out-Null
    Invoke-GateCommand 'build.release' 'Build' 'Rust release build' 'cargo' @('build', '--release', '--workspace') | Out-Null
}

# ---------------------------------------------------------------- release trust
$rustTestGate = $gates | Where-Object { $_.id -eq 'build.rust-tests' } | Select-Object -First 1
$trustStatus = if ($SkipTests) { 'NOT TESTED' } elseif ($rustTestGate -and $rustTestGate.status -eq 'PASS') { 'PASS' } else { 'FAIL' }
$trustTests = if ($SkipTests) { 'NOT TESTED' } else { 'included in build.rust-tests' }
Add-Gate 'trust.updater-tests' 'Release trust' 'Updater signature, checksum, metadata and tamper tests' `
    $trustStatus $trustTests `
    $(if ($SkipTests) { 'no targeted run in this invocation' } else { 'release_trust, updater_signature and updater_download suites run with cargo test --workspace' })
$verifier = Join-Path $repo 'target\release\khem-release-trust.exe'
$manifest = Join-Path $repo 'dist\release\latest.json'
$checksums = Join-Path $repo 'dist\release\SHA256SUMS.txt'
if ((Test-Path $verifier) -and (Test-Path $manifest) -and (Test-Path $checksums)) {
    $manifestRead = Read-EvidenceReport -Path $manifest
    if ($manifestRead.status -ne 'PASS') {
        Add-Gate 'trust.real-artifact' 'Release trust' 'Real signed artifact is accepted' 'FAIL' `
            "latest.json is unreadable: $($manifestRead.detail)"
    } else {
        $manifestVersion = $manifestRead.data.version
        $manifestPublished = [datetimeoffset]::MinValue
        $publishedKnown = [datetimeoffset]::TryParse([string]$manifestRead.data.pub_date, [ref]$manifestPublished)
        $commitTime = [datetimeoffset]::FromUnixTimeSeconds(
            [int64]((& git show -s --format=%ct HEAD) | Out-String).Trim())
        if ($manifestVersion -ne $version) {
            Add-Gate 'trust.real-artifact' 'Release trust' 'Real signed artifact is accepted' 'BLOCKED' `
                "dist/release/latest.json is $manifestVersion, candidate is $version" `
                'stale release artifacts from another version are not evidence' `
                "produce signed $version artifacts and a matching latest.json/SHA256SUMS.txt"
        } elseif ($publishedKnown -and $manifestPublished -lt $commitTime) {
            Add-Gate 'trust.real-artifact' 'Release trust' 'Real signed artifact is accepted' 'BLOCKED' `
                "latest.json was published $($manifestPublished.ToString('o')), before candidate commit $commit" `
                'a manifest older than the candidate source may describe a different build' `
                "re-sign the $version artifacts from commit $commit"
        } else {
            $trustOutput = & $verifier --manifest $manifest --version $manifestVersion `
                --artifacts (Join-Path $repo 'dist\release') --checksums $checksums `
                --config (Join-Path $repo 'apps\desktop\src-tauri\tauri.conf.json') 2>&1 | Out-String
            Add-Gate 'trust.real-artifact' 'Release trust' 'Real signed artifact is accepted' `
                $(if ($LASTEXITCODE -eq 0) { 'PASS' } else { 'FAIL' }) "manifest=$manifestVersion :: $($trustOutput.Trim())"
            $evidenceRecords.Add([pscustomobject]@{
                    label     = 'trust.real-artifact manifest'
                    path      = $manifestRead.identity.path
                    sha256    = $manifestRead.identity.sha256
                    bytes     = $manifestRead.identity.bytes
                    modified  = $manifestRead.identity.modified_at
                    version   = $manifestVersion
                    commit    = ''
                    result    = if ($LASTEXITCODE -eq 0) { 'PASS' } else { 'FAIL' }
                    binding   = 'manifest has no commit field; bound by version and publication time'
                })
        }
    }
} else {
    Add-Gate 'trust.real-artifact' 'Release trust' 'Real signed artifact is accepted' 'BLOCKED' `
        'verifier or release artifacts are missing' 'no real artifact evidence' `
        'build khem-release-trust and provide dist/release/latest.json with SHA256SUMS.txt'
}
$trustMatrix = Join-Path $repo 'scripts\installer\updater-lifecycle.ps1'
$trustManifestVersion = $null
if (Test-Path $manifest) {
    try { $trustManifestVersion = (Get-Content $manifest -Raw | ConvertFrom-Json).version } catch { $trustManifestVersion = $null }
}
if ($SkipTests) {
    Add-Gate 'trust.tamper-matrix' 'Release trust' 'Tamper, wrong-key, wrong-version and HTTP rejection' 'NOT TESTED' `
        'skipped by -SkipTests' 'no evidence in this run'
} elseif ($trustManifestVersion -ne $version) {
    Add-Gate 'trust.tamper-matrix' 'Release trust' 'Tamper, wrong-key, wrong-version and HTTP rejection' 'BLOCKED' `
        "dist/release/latest.json is $(if ($trustManifestVersion) { $trustManifestVersion } else { 'missing or unreadable' }), candidate is $version" `
        'the tamper matrix must run against artifacts for this candidate' `
        "produce signed $version artifacts and a matching latest.json"
} else {
    $trustReport = Join-Path $repo 'target\readiness\updater-trust.json'
    Remove-Item -LiteralPath $trustReport -Force -ErrorAction SilentlyContinue
    try {
        & $trustMatrix -TrustOnly -ReportPath $trustReport 2>&1 | Out-Null
    } catch {
        Write-Verbose $_.Exception.Message
    }
    $trustRead = Read-EvidenceReport -Path $trustReport
    if ($trustRead.status -eq 'PASS') {
        $trust = $trustRead.data
        $requiredTrustChecks = @(
            'Valid manifest, artifact, checksum and signature are accepted',
            'Modified update artifact is rejected',
            'Modified manifest signature is rejected',
            'Mismatched version is rejected',
            'HTTP artifact URL is rejected',
            'Mismatched checksum is rejected',
            'Missing signature is rejected',
            'Wrong trusted key is rejected'
        )
        $missingTrust = @($requiredTrustChecks | Where-Object {
                $name = $_
                -not ($trust.checks | Where-Object { $_.name -eq $name -and $_.status -eq 'PASS' })
            })
        $trustShape = Test-EvidenceShape -Evidence $trust
        $trustProvenance = Get-EvidenceProvenance -Evidence $trust -ExpectedVersion $version `
            -ExpectedCommit $commit -Label 'updater trust matrix'
        $trustStatus = if ($trustShape.status -ne 'PASS') { 'FAIL' }
            else {
                Resolve-EvidenceStatus -ProvenanceStatus $trustProvenance.status -Failed ([int]$trust.failed) `
                    -Complete ($missingTrust.Count -eq 0) -IncompleteStatus 'FAIL'
            }
        Add-Gate 'trust.tamper-matrix' 'Release trust' 'Tamper, wrong-key, wrong-version and HTTP rejection' `
            $trustStatus "trust matrix passed=$($trust.passed) failed=$($trust.failed) blocked=$($trust.blocked)" `
            $(if ($trustShape.status -ne 'PASS') { "malformed report: $($trustShape.problems -join '; ')" }
                elseif ($trustProvenance.status -ne 'PASS') { $trustProvenance.detail }
                elseif ($missingTrust.Count -gt 0) { "missing: $($missingTrust -join ', ')" } else { '' })
        $evidenceRecords.Add([pscustomobject]@{
                label    = 'trust.tamper-matrix'
                path     = $trustRead.identity.path
                sha256   = $trustRead.identity.sha256
                bytes    = $trustRead.identity.bytes
                modified = $trustRead.identity.modified_at
                version  = $trust.version
                commit   = $trust.commit
                result   = $trustStatus
                binding  = 'report version and commit must match the candidate'
            })
    } else {
        Add-Gate 'trust.tamper-matrix' 'Release trust' 'Tamper, wrong-key, wrong-version and HTTP rejection' 'BLOCKED' `
            "the trust matrix produced no readable report ($($trustRead.detail))" `
            'artifacts or verifier are missing' `
            'build khem-release-trust and provide signed artifacts with latest.json'
    }
}

# -------------------------------------------------------------------- installer
# The file name is not package identity. Read the MSI's own ProductVersion and
# refuse to treat a package older than the candidate commit as current.
$msiCandidates = @(
    (Join-Path $repo "target\release\bundle\msi\KHEMNORA_${version}_x64_en-US.msi"),
    (Join-Path $repo "dist\release\KHEMNORA_${version}_x64_en-US.msi")
)
$msi = $msiCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1
$msiValid = $false
$msiStatus = 'NOT TESTED'
$msiEvidence = "no $version MSI built"
$msiLimitation = 'no MSI was produced for this build'
$msiPrerequisite = "build v$version MSI with the Tauri bundler"
if ($msi) {
    $msiStatus = 'FAIL'
    try {
        . (Join-Path $repo 'scripts\installer\lifecycle-lib.ps1')
        $msiProperties = Get-MsiProperties -Path $msi
        $msiProductVersion = $msiProperties['ProductVersion']
        $msiTime = (Get-Item -LiteralPath $msi).LastWriteTimeUtc
        $commitTime = [datetimeoffset]::FromUnixTimeSeconds(
            [int64]((& git show -s --format=%ct HEAD) | Out-String).Trim()).UtcDateTime
        # A docs or CI commit does not invalidate a package. Compare with the
        # last commit that changed a build input instead of every commit.
        $sourceRaw = ((& git log -1 --format=%ct HEAD -- crates apps Cargo.toml Cargo.lock) | Out-String).Trim()
        $sourceTime = if ($sourceRaw) {
            [datetimeoffset]::FromUnixTimeSeconds([int64]$sourceRaw).UtcDateTime
        } else { $commitTime }
        $msiEvidence = "$msi :: ProductVersion=$msiProductVersion :: " +
            "sha256=$((Get-FileHash -LiteralPath $msi -Algorithm SHA256).Hash) :: " +
            "built=$($msiTime.ToString('o')) :: commit-time=$($commitTime.ToString('o')) :: " +
            "last-source-change=$($sourceTime.ToString('o'))"
        if (-not $msiProductVersion) {
            $msiStatus = 'FAIL'
            $msiEvidence += ' :: MSI has no ProductVersion'
        } elseif ($msiProductVersion -ne $version) {
            $msiStatus = 'FAIL'
            $msiEvidence += " :: package version does not match candidate $version"
            $msiPrerequisite = "rebuild the MSI at version $version"
        } elseif ($msiTime -lt $sourceTime) {
            $msiStatus = 'PARTIAL'
            $msiLimitation = 'the package predates the last source change, so it may not represent this source'
            $msiEvidence += ' :: package predates the last build-input commit'
            $msiPrerequisite = "rebuild the MSI from commit $commit"
        } else {
            $msiStatus = 'PASS'
            $msiLimitation = ''
            $msiPrerequisite = ''
            $msiValid = $true
        }
    } catch {
        $msiStatus = 'FAIL'
        $msiEvidence = "$msi :: MSI metadata unreadable: $($_.Exception.Message)"
    }
}
Add-Gate 'installer.msi' 'Installer' 'MSI artifact for this version' $msiStatus `
    $msiEvidence $msiLimitation $msiPrerequisite
$harnessFiles = @('scripts\installer\isolated-lifecycle.ps1', 'scripts\installer\updater-lifecycle.ps1',
    'scripts\installer\lifecycle-lib.ps1', 'scripts\installer\preflight.ps1')
$harnessErrors = @()
foreach ($file in $harnessFiles) {
    $parseErrors = $null
    [void][System.Management.Automation.Language.Parser]::ParseFile(
        (Join-Path $repo $file), [ref]$null, [ref]$parseErrors)
    $harnessErrors += @($parseErrors | ForEach-Object { "${file}:$($_.Extent.StartLineNumber): $($_.Message)" })
}
Add-Gate 'installer.harness' 'Installer' 'Installer and updater harness is valid' `
    $(if ($harnessErrors.Count -eq 0) { 'PASS' } else { 'FAIL' }) `
    $(if ($harnessErrors.Count -eq 0) { "$($harnessFiles.Count) scripts parse" } else { $harnessErrors -join ' | ' })
$preflightRaw = & (Join-Path $repo 'scripts\installer\preflight.ps1') 6>$null 2>&1 | Out-String
$preflightExit = $LASTEXITCODE
$preflightJson = $null
$jsonStart = $preflightRaw.IndexOf('{')
if ($jsonStart -ge 0) {
    try { $preflightJson = $preflightRaw.Substring($jsonStart) | ConvertFrom-Json } catch { $preflightJson = $null }
}
if ($preflightExit -eq 0) {
    Add-Gate 'installer.disposable' 'Installer' 'Disposable Windows environment is available' 'PASS' 'preflight exit 0'
} elseif ($preflightExit -eq 2) {
    $reason = if ($preflightJson) { ($preflightJson.reasons | Select-Object -First 2) -join '; ' } else { 'preflight reported blocked' }
    Add-Gate 'installer.disposable' 'Installer' 'Disposable Windows environment is available' 'BLOCKED' `
        "preflight exit 2 :: $reason" 'this session is a shared production profile' `
        'a disposable Windows VM/Sandbox with administrator rights'
} else {
    Add-Gate 'installer.disposable' 'Installer' 'Disposable Windows environment is available' 'FAIL' `
        "preflight exit $preflightExit"
}
if (-not $InstallerReport) {
    $candidate = Join-Path $EvidenceDir 'isolated-lifecycle-report.json'
    if (Test-Path $candidate) { $InstallerReport = $candidate }
}
if ($InstallerReport) {
    $installerRead = Read-EvidenceReport -Path $InstallerReport
    if ($installerRead.status -ne 'PASS') {
        Add-Gate 'installer.lifecycle' 'Installer' 'Full lifecycle E2E evidence' $installerRead.status `
            "$InstallerReport :: $($installerRead.detail)" 'no usable lifecycle report' `
            'rerun scripts/installer/isolated-lifecycle.ps1 in a disposable Windows environment'
        Add-Gate 'installer.data-preservation' 'Installer' 'Uninstall and upgrade preserve user data' $installerRead.status `
            'depends on the lifecycle report'
        if ($installerRead.identity) {
            $evidenceRecords.Add([pscustomobject]@{
                    label = 'installer lifecycle'; path = $installerRead.identity.path
                    sha256 = $installerRead.identity.sha256; bytes = $installerRead.identity.bytes
                    modified = $installerRead.identity.modified_at; version = ''; commit = ''
                    result = $installerRead.status; binding = 'unreadable report'
                })
        }
    } else {
        $installer = $installerRead.data
        $installerShape = Test-EvidenceShape -Evidence $installer
        $installerChecks = @($installer.checks)
        $requiredInstallerChecks = @(
            'Fresh MSI install succeeds',
            'First-launch database is encrypted at rest',
            'after uninstall vault database is byte-identical',
            'Upgrade preserves the vault and its data',
            'App starts after interrupted install recovery'
        )
        $missingEvidence = @($requiredInstallerChecks | Where-Object {
                $name = $_
                -not ($installerChecks | Where-Object { $_.name -eq $name -and $_.status -eq 'PASS' })
            })
        $requiredDataChecks = @(
            'after uninstall vault database is byte-identical',
            'Upgrade preserves the vault and its data',
            'App starts after interrupted install recovery'
        )
        $missingData = @($requiredDataChecks | Where-Object {
                $name = $_
                -not ($installerChecks | Where-Object { $_.name -eq $name -and $_.status -eq 'PASS' })
            })
        $installerProvenance = Get-EvidenceProvenance -Evidence $installer -ExpectedVersion $version `
            -ExpectedCommit $commit -Label 'installer lifecycle evidence'
        $installerComplete = $installerShape.status -eq 'PASS' -and $missingEvidence.Count -eq 0 -and
            -not $installer.fatal_error
        $installerStatus = if ($installerShape.status -ne 'PASS') { 'FAIL' }
            else {
                Resolve-EvidenceStatus -ProvenanceStatus $installerProvenance.status `
                    -Failed ([int]$installer.failed) -Blocked ([int]$installer.blocked) `
                    -Complete $installerComplete -IncompleteStatus 'FAIL'
            }
        Add-Gate 'installer.lifecycle' 'Installer' 'Full lifecycle E2E evidence' $installerStatus `
            "$InstallerReport :: version=$($installer.version) commit=$($installer.commit) passed=$($installer.passed) failed=$($installer.failed) blocked=$($installer.blocked)" `
            $(if ($installerShape.status -ne 'PASS') { "malformed report: $($installerShape.problems -join '; ')" }
                elseif ($installerProvenance.status -ne 'PASS') { $installerProvenance.detail }
                elseif ($missingEvidence.Count -gt 0) { "missing passing checks: $($missingEvidence -join ', ')" } else { '' })
        $dataStatus = if ($installerShape.status -ne 'PASS') { 'FAIL' }
            elseif ($installerProvenance.status -ne 'PASS') { $installerProvenance.status }
            elseif ([int]$installer.failed -gt 0) { 'FAIL' }
            elseif ([int]$installer.blocked -gt 0 -or $missingData.Count -gt 0) { 'BLOCKED' }
            else { 'PASS' }
        Add-Gate 'installer.data-preservation' 'Installer' 'Uninstall and upgrade preserve user data' $dataStatus `
            'vault byte-identity, upgrade preservation and interrupted-install recovery checks' `
            $(if ($missingData.Count -gt 0) { "missing passing checks: $($missingData -join ', ')" } else { '' })
        $evidenceRecords.Add([pscustomobject]@{
                label = 'installer lifecycle'; path = $installerRead.identity.path
                sha256 = $installerRead.identity.sha256; bytes = $installerRead.identity.bytes
                modified = $installerRead.identity.modified_at; version = $installer.version
                commit = $installer.commit; result = $installerStatus
                binding = 'report version and commit must match the candidate'
            })
    }
} else {
    Add-Gate 'installer.lifecycle' 'Installer' 'Full lifecycle E2E evidence' 'BLOCKED' `
        'no isolated-lifecycle-report.json' 'the MSI lifecycle has not run in a disposable environment' `
        'run scripts/installer/isolated-lifecycle.ps1 in a disposable Windows VM/Sandbox'
    Add-Gate 'installer.data-preservation' 'Installer' 'Uninstall and upgrade preserve user data' 'BLOCKED' `
        'no isolated-lifecycle-report.json' 'depends on the lifecycle run' `
        'run scripts/installer/isolated-lifecycle.ps1 in a disposable Windows VM/Sandbox'
}

# ---------------------------------------------------------------------- signing
if (-not $msiValid) {
    Add-Gate 'signing.artifact' 'Windows signing' 'Authenticode signature on a release artifact' 'NOT TESTED' `
        "no current-candidate artifact (MSI status: $msiStatus)" 'nothing current was signed in this run' `
        'build the MSI/NSIS artifact from the candidate commit'
} else {
    $signatureOutput = ''
    $signatureExit = 1
    try {
        $signatureOutput = & (Join-Path $repo 'scripts\verify-windows-signature.ps1') -Path $msi `
            -RequireTimestamp -RequireTrusted 2>&1 | Out-String
        $signatureExit = $LASTEXITCODE
    } catch {
        $signatureOutput = $_.Exception.Message
    }
    if ($signatureExit -eq 0) {
        Add-Gate 'signing.artifact' 'Windows signing' 'Authenticode signature is trusted and timestamped' 'PASS' $msi
    } elseif ($signatureOutput -match 'timestamp|Timestamp') {
        Add-Gate 'signing.artifact' 'Windows signing' 'Authenticode signature is trusted and timestamped' 'BLOCKED' `
            "no timestamp evidence :: $($signatureOutput.Trim())" 'the timestamp authority was unreachable' `
            'a reachable RFC 3161 timestamp authority'
    } elseif ($signatureOutput -match 'UntrustedRoot|NotTrusted|UnknownError|self-signed|NotSigned|not signed|no signature') {
        Add-Gate 'signing.artifact' 'Windows signing' 'Authenticode signature is trusted and timestamped' 'BLOCKED' `
            "untrusted signer :: $($signatureOutput.Trim())" 'only a self-signed development certificate exists' `
            'a publicly trusted OV/EV code-signing certificate'
    } else {
        Add-Gate 'signing.artifact' 'Windows signing' 'Authenticode signature is trusted and timestamped' 'FAIL' `
            $signatureOutput.Trim()
    }
}
$thumbprint = $env:KHEMNORA_SIGNING_THUMBPRINT
Add-Gate 'signing.certificate' 'Windows signing' 'Production signing certificate is configured' `
    $(if ($thumbprint) { 'PARTIAL' } else { 'BLOCKED' }) `
    $(if ($thumbprint) { 'a thumbprint is set; trust and timestamp are not proven here' } else { 'KHEMNORA_SIGNING_THUMBPRINT is not set' }) `
    $(if ($thumbprint) { 'certificate suitability is not validated by this gate' } else { 'no production certificate is available' }) `
    'a publicly trusted certificate with private-key access'
$dummy = Join-Path ([IO.Path]::GetTempPath()) ('khem-unsigned-' + [guid]::NewGuid().ToString('N') + '.exe')
[IO.File]::WriteAllBytes($dummy, [byte[]](1..16))
try {
    try {
        $signOutput = & (Join-Path $repo 'scripts\sign-windows.ps1') -Path $dummy `
            -Thumbprint '' 2>&1 | Out-String
    } catch {
        $signOutput = $_.Exception.Message
    }
    Add-Gate 'signing.unsigned-rejection' 'Windows signing' 'Signing refuses an unsigned release without a certificate' `
        $(if ($signOutput -match 'No code-signing certificate') { 'PASS' } else { 'FAIL' }) $signOutput.Trim()
} finally {
    Remove-Item -LiteralPath $dummy -Force -ErrorAction SilentlyContinue
}

# ---------------------------------------------------------------------- updater
if (-not $UpdaterReport) {
    $candidate = Join-Path $EvidenceDir 'updater-lifecycle-report.json'
    if (Test-Path $candidate) { $UpdaterReport = $candidate }
}
if ($UpdaterReport) {
    $updaterRead = Read-EvidenceReport -Path $UpdaterReport
    if ($updaterRead.status -ne 'PASS') {
        Add-Gate 'updater.runtime' 'Updater runtime' 'Actual in-app update, restart and vault persistence' $updaterRead.status `
            "$UpdaterReport :: $($updaterRead.detail)" 'no usable updater report' `
            'rerun scripts/installer/updater-lifecycle.ps1 in a disposable environment'
        Add-Gate 'updater.rollback' 'Updater runtime' 'Update failure rollback evidence' $updaterRead.status `
            'depends on the updater report'
    } else {
        $updater = $updaterRead.data
        $updaterShape = Test-EvidenceShape -Evidence $updater
        $updaterChecks = @($updater.checks)
        $installEvidence = $updaterChecks | Where-Object { $_.name -eq 'In-app update reports success' -and $_.status -eq 'PASS' }
        $restartEvidence = $updaterChecks | Where-Object { $_.name -eq 'Restarted application reports the new version' -and $_.status -eq 'PASS' }
        $vaultEvidence = $updaterChecks | Where-Object { $_.name -eq 'Updated app opens the existing vault' -and $_.status -eq 'PASS' }
        $rollbackEvidence = $updaterChecks | Where-Object { $_.name -eq 'Supervisor restored the previous version' -and $_.status -eq 'PASS' }
        $updaterProvenance = Get-EvidenceProvenance -Evidence $updater -ExpectedVersion $version `
            -ExpectedCommit $commit -Label 'updater lifecycle evidence'
        $runtimeComplete = $updater.mode -eq 'runtime' -and $installEvidence -and $restartEvidence -and $vaultEvidence
        $updaterStatus = if ($updaterShape.status -ne 'PASS') { 'FAIL' }
            else {
                Resolve-EvidenceStatus -ProvenanceStatus $updaterProvenance.status `
                    -Failed ([int]$updater.failed) -Complete ([bool]$runtimeComplete) -IncompleteStatus 'PARTIAL'
            }
        Add-Gate 'updater.runtime' 'Updater runtime' 'Actual in-app update, restart and vault persistence' $updaterStatus `
            "$UpdaterReport :: mode=$($updater.mode) version=$($updater.version) commit=$($updater.commit) passed=$($updater.passed) failed=$($updater.failed) blocked=$($updater.blocked)" `
            $(if ($updaterShape.status -ne 'PASS') { "malformed report: $($updaterShape.problems -join '; ')" }
                elseif ($updaterProvenance.status -ne 'PASS') { $updaterProvenance.detail }
                elseif (-not $runtimeComplete) { 'runtime checks are missing or incomplete' } else { '' })
        $rollbackStatus = if (-not $rollbackEvidence) { 'BLOCKED' }
            elseif ($updaterShape.status -ne 'PASS') { 'FAIL' }
            elseif ($updaterProvenance.status -ne 'PASS') { $updaterProvenance.status }
            elseif ([int]$updater.failed -gt 0 -or $updater.mode -ne 'runtime') { 'FAIL' }
            else { 'PASS' }
        Add-Gate 'updater.rollback' 'Updater runtime' 'Update failure rollback evidence' $rollbackStatus `
            $(if ($rollbackEvidence) { 'supervisor restored the previous version' } else { 'failure injection has not run' }) `
            $(if (-not $rollbackEvidence) { 'rollback is only covered by supervisor tests, not a real installer' } else { '' }) `
            $(if (-not $rollbackEvidence) { 'run updater-lifecycle.ps1 -InjectFailure in a disposable environment' } else { '' })
        $evidenceRecords.Add([pscustomobject]@{
                label = 'updater lifecycle'; path = $updaterRead.identity.path
                sha256 = $updaterRead.identity.sha256; bytes = $updaterRead.identity.bytes
                modified = $updaterRead.identity.modified_at; version = $updater.version
                commit = $updater.commit; result = $updaterStatus
                binding = 'report version and commit must match the candidate'
            })
    }
} else {
    Add-Gate 'updater.runtime' 'Updater runtime' 'Actual in-app update, restart and vault persistence' 'BLOCKED' `
        'no updater-lifecycle-report.json' 'the real updater install has not run' `
        'a disposable environment plus a published signed update manifest'
    Add-Gate 'updater.rollback' 'Updater runtime' 'Update failure rollback evidence' 'BLOCKED' `
        'no updater-lifecycle-report.json' 'the real updater rollback has not run' `
        'a disposable environment plus a published signed update manifest'
}

# ------------------------------------------------------------------ multilingual
if ($SkipTests) {
    Add-Gate 'lang.lexical' 'Multilingual' 'Lexical normalization and eight-language retrieval tests' 'NOT TESTED' `
        'skipped by -SkipTests' 'no evidence in this run'
} else {
    $lexical = Invoke-GateCommand 'lang.lexical' 'Multilingual' `
        'Lexical normalization and eight-language retrieval tests' 'cargo' @('test', '-p', 'khemnora-core', 'multilingual') `
        $repo -MinimumTests 1
}
$modelCandidates = @(
    (Join-Path $repo 'models\multilingual-e5-small.gguf'),
    $env:KHEM_E5_MODEL
) | Where-Object { $_ -and (Test-Path $_) }
Add-Gate 'lang.neural-model' 'Multilingual' 'Multilingual neural model is available' `
    $(if ($modelCandidates) { 'PASS' } else { 'BLOCKED' }) `
    $(if ($modelCandidates) { $modelCandidates -join '; ' } else { 'no multilingual E5 GGUF is installed' }) `
    'cross-language semantic retrieval is unmeasured without the model' `
    'a validated multilingual E5 GGUF plus a measured benchmark' $false
Add-Gate 'lang.semantic-evidence' 'Multilingual' 'Real multilingual semantic retrieval evidence' `
    'BLOCKED' 'no multilingual model, so no Recall@10/MRR/NDCG@10 run exists' `
    'must never be inferred from lexical tests or UI translation' `
    'run scripts/validate-multilingual.ps1 with a licensed model' $false
Add-Gate 'lang.scope-decision' 'Multilingual' 'v0.5.0 retrieval scope is explicitly decided' `
    $(if ((Get-Content (Join-Path $repo 'docs\MULTILINGUAL.md') -Raw) -match 'v0\.5\.0 scope decision') { 'PASS' } else { 'FAIL' }) `
    'docs/MULTILINGUAL.md' '' '' $false

# ------------------------------------------------------------------- verdict
$mandatoryUnresolved = @($gates | Where-Object { $_.mandatory -and $_.status -ne 'PASS' })
$mandatoryFailed = @($gates | Where-Object { $_.mandatory -and $_.status -eq 'FAIL' })
$verdict = if ($mandatoryUnresolved.Count -eq 0) {
    if ($Mode -eq 'Production') { 'READY' } else { 'DEVELOPMENT PASS - NOT A PRODUCTION DECISION' }
} else { 'NOT READY' }
$exitCode = if ($mandatoryFailed.Count -gt 0) { 1 }
elseif ($Mode -eq 'Production' -and $mandatoryUnresolved.Count -gt 0) { 1 }
else { 0 }
$gateIdentity = [pscustomobject]@{
    script_sha256 = (Get-FileHash -LiteralPath $PSCommandPath -Algorithm SHA256).Hash.ToLowerInvariant()
    lib_sha256    = (Get-FileHash -LiteralPath (Join-Path $PSScriptRoot 'readiness-lib.ps1') -Algorithm SHA256).Hash.ToLowerInvariant()
}
$commandLine = (@($MyInvocation.MyCommand.Path) + @(
        $MyInvocation.BoundParameters.GetEnumerator() | Sort-Object Key |
            ForEach-Object { "-$($_.Key) $($_.Value)" })) -join ' '
$environment = [pscustomobject]@{
    os           = [Environment]::OSVersion.VersionString
    architecture = [Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
    machine      = $env:COMPUTERNAME
    user         = $env:USERNAME
    powershell   = $PSVersionTable.PSVersion.ToString()
    command      = $commandLine
}

$report = [pscustomobject]@{
    product        = 'KHEMNORA'
    version        = $version
    schema         = $schemaVersion
    mode           = $Mode
    generated_at   = (Get-Date).ToUniversalTime().ToString('o')
    branch         = $branch
    commit         = $commit
    verdict        = $verdict
    exit_code      = $exitCode
    environment    = $environment
    gate           = $gateIdentity
    counts         = $counts
    test_counts    = $testCounts
    evidence       = @($evidenceRecords)
    mandatory_unresolved = @($mandatoryUnresolved | ForEach-Object { "$($_.id): $($_.status)" })
    gates          = $gates
}
$directory = Split-Path -Parent $OutputPath
if ($directory) { New-Item -ItemType Directory -Force -Path $directory | Out-Null }
$report | ConvertTo-Json -Depth 8 | Set-Content -Encoding utf8 $OutputPath
if ($Json) { $report | ConvertTo-Json -Depth 8 }
Write-Host ''
Write-Host ("MODE {0}  VERSION {1}  SCHEMA v{2}" -f $Mode, $version, $schemaVersion)
Write-Host ("VERDICT {0}  PASS={1} FAIL={2} BLOCKED={3} NOT TESTED={4} PARTIAL={5} N/A={6}" -f `
        $verdict, $counts['PASS'], $counts['FAIL'], $counts['BLOCKED'],
        $counts['NOT TESTED'], $counts['PARTIAL'], $counts['NOT APPLICABLE'])
if ($Mode -eq 'Development') {
    Write-Host 'DEVELOPMENT MODE: external blockers are labelled but this is not a production release decision.'
}
Write-Host "report: $OutputPath"
exit $exitCode
