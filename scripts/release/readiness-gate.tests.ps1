#Requires -Version 5.1
# Dependency-free tests for the readiness evidence validation helpers.
# Exits 0 when every assertion passes, 1 otherwise.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'readiness-lib.ps1')

$script:failures = 0
function Assert-Equal {
    param($Expected, $Actual, [string]$Name)
    if ($Expected -ne $Actual) {
        Write-Host ("FAIL {0}: expected={1} actual={2}" -f $Name, $Expected, $Actual)
        $script:failures++
    } else {
        Write-Host "PASS $Name"
    }
}

$version = '0.4.20'
$commit = 'dc01ef867301197b03eb6f37acc4a3e9bd8cea4e'

Assert-Equal 'BLOCKED' (Get-EvidenceProvenance -Evidence $null -ExpectedVersion $version -ExpectedCommit $commit).status `
    'a missing report is blocked, not passed'
Assert-Equal 'BLOCKED' (Get-EvidenceProvenance -Evidence ([pscustomobject]@{ commit = $commit }) `
        -ExpectedVersion $version -ExpectedCommit $commit).status 'a report without a version is blocked'
Assert-Equal 'FAIL' (Get-EvidenceProvenance -Evidence ([pscustomobject]@{ version = '0.4.19'; commit = $commit }) `
        -ExpectedVersion $version -ExpectedCommit $commit).status 'a report for another version fails'
Assert-Equal 'BLOCKED' (Get-EvidenceProvenance -Evidence ([pscustomobject]@{ version = $version }) `
        -ExpectedVersion $version -ExpectedCommit $commit).status 'a report without a commit is blocked'
Assert-Equal 'FAIL' (Get-EvidenceProvenance -Evidence ([pscustomobject]@{ version = $version; commit = ('b' * 40) }) `
        -ExpectedVersion $version -ExpectedCommit $commit).status 'a report for another commit fails'
Assert-Equal 'PASS' (Get-EvidenceProvenance -Evidence ([pscustomobject]@{ version = $version; commit = $commit }) `
        -ExpectedVersion $version -ExpectedCommit $commit).status 'matching evidence passes'
Assert-Equal 'PASS' (Get-EvidenceProvenance -Evidence ([pscustomobject]@{ version = $version; commit = $commit }) `
        -ExpectedCommit $commit).status 'version is optional when only the commit is bound'

$empty = Measure-TestResult -Output "running 0 tests`ntest result: ok. 0 passed; 0 failed; 0 ignored"
Assert-Equal 0 $empty.passed 'a zero-test run reports zero passed'
$one = Measure-TestResult -Output @"
test result: ok. 4 passed; 0 failed; 1 ignored
test result: FAILED. 2 passed; 3 failed; 0 ignored
"@
Assert-Equal 2 $one.suites 'both result lines are counted'
Assert-Equal 6 $one.passed 'passed counts are summed'
Assert-Equal 3 $one.failed 'failed counts are summed'
Assert-Equal 1 $one.ignored 'ignored counts are summed'
$coloured = Measure-TestResult -Output (Remove-AnsiEscape "test result: `e[32mok`e[0m. `e[1m12 passed`e[0m; 0 failed; 2 ignored")
Assert-Equal 12 $coloured.passed 'ANSI colour codes do not hide a test count'
Assert-Equal 1 ([regex]::Matches((Remove-AnsiEscape "Tests `e[22m `e[1m`e[32m208 passed"), 'Tests\s+[1-9]\d* passed').Count) `
    'ANSI codes between a label and its number are stripped before matching'

# ---------------------------------------------------- adversarial evidence files
$tempDir = Join-Path ([IO.Path]::GetTempPath()) ('khem-readiness-tests-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $tempDir | Out-Null
try {
    $malformed = Join-Path $tempDir 'malformed.json'
    Set-Content -LiteralPath $malformed -Value '{ "version": "0.4.20", ' -Encoding utf8
    Assert-Equal 'FAIL' (Read-EvidenceReport -Path $malformed).status `
        'malformed JSON is a failure, not an exception'
    Assert-Equal 'BLOCKED' (Read-EvidenceReport -Path (Join-Path $tempDir 'missing.json')).status `
        'a missing evidence file is blocked'
    Assert-Equal 'FAIL' (Read-EvidenceReport -Path $tempDir).status `
        'a directory is rejected as evidence'
    Assert-Equal 'BLOCKED' (Read-EvidenceReport -Path '').status 'an empty path is blocked'

    $valid = Join-Path $tempDir 'valid.json'
    Set-Content -LiteralPath $valid -Encoding utf8 -Value (
        [pscustomobject]@{ version = $version; commit = $commit } | ConvertTo-Json)
    $validRead = Read-EvidenceReport -Path $valid
    Assert-Equal 'PASS' $validRead.status 'a valid report is read'
    Assert-Equal $version $validRead.data.version 'the parsed report keeps its version'
    $firstHash = $validRead.identity.sha256
    Set-Content -LiteralPath $valid -Encoding utf8 -Value (
        [pscustomobject]@{ version = $version; commit = $commit; changed = $true } | ConvertTo-Json)
    Assert-Equal $false ((Get-EvidenceFileIdentity -Path $valid).sha256 -eq $firstHash) `
        'editing evidence changes its recorded hash'
} finally {
    Remove-Item -LiteralPath $tempDir -Recurse -Force -ErrorAction SilentlyContinue
}

# ------------------------------------------------------------- report shape
function New-ShapeFixture {
    return [pscustomobject]@{
        mode           = 'trust-only'
        version        = $version
        commit         = $commit
        started_at     = '2026-12-23T10:00:00Z'
        finished_at    = '2026-12-23T10:05:00Z'
        scenarios      = 2
        passed         = 1
        failed         = 0
        blocked        = 1
        not_tested     = 0
        not_applicable = 0
        exit_code      = 2
        checks         = @(
            [pscustomobject]@{ name = 'Valid package is accepted'; status = 'PASS'; required = $true }
            [pscustomobject]@{ name = 'Runtime install'; status = 'BLOCKED'; required = $true }
        )
    }
}
Assert-Equal 'PASS' (Test-EvidenceShape -Evidence (New-ShapeFixture)).status 'a consistent report passes shape validation'
$missing = New-ShapeFixture
$missing.PSObject.Properties.Remove('commit')
Assert-Equal 'FAIL' (Test-EvidenceShape -Evidence $missing).status 'a report without a commit fails shape validation'
$badTime = New-ShapeFixture
$badTime.started_at = 'yesterday'
Assert-Equal 'FAIL' (Test-EvidenceShape -Evidence $badTime).status 'an unparseable timestamp fails shape validation'
$reversed = New-ShapeFixture
$reversed.finished_at = '2026-12-23T09:00:00Z'
Assert-Equal 'FAIL' (Test-EvidenceShape -Evidence $reversed).status 'a report that finishes before it starts fails'
$badScenarios = New-ShapeFixture
$badScenarios.scenarios = 3
Assert-Equal 'FAIL' (Test-EvidenceShape -Evidence $badScenarios).status 'a scenario count that disagrees with checks fails'
$badPassed = New-ShapeFixture
$badPassed.passed = 2
Assert-Equal 'FAIL' (Test-EvidenceShape -Evidence $badPassed).status 'an inflated pass count fails'
$badExit = New-ShapeFixture
$badExit.exit_code = 0
Assert-Equal 'FAIL' (Test-EvidenceShape -Evidence $badExit).status 'an exit code inconsistent with the counts fails'
$duplicate = New-ShapeFixture
$duplicate.checks = @(
    [pscustomobject]@{ name = 'Same check'; status = 'PASS'; required = $true }
    [pscustomobject]@{ name = 'Same check'; status = 'PASS'; required = $true }
)
$duplicate.scenarios = 2
$duplicate.passed = 2
$duplicate.blocked = 0
$duplicate.exit_code = 0
Assert-Equal 'FAIL' (Test-EvidenceShape -Evidence $duplicate).status 'duplicate check names fail'
Assert-Equal 'FAIL' (Test-EvidenceShape -Evidence $null).status 'a null report fails shape validation'
$installerLike = New-ShapeFixture
$installerLike.PSObject.Properties.Remove('mode')
Assert-Equal 'PASS' (Test-EvidenceShape -Evidence $installerLike).status `
    'an installer report without a mode still passes shape validation'
$badMode = New-ShapeFixture
$badMode.mode = 'pretend-runtime'
Assert-Equal 'FAIL' (Test-EvidenceShape -Evidence $badMode).status 'an unknown mode fails shape validation'

# --------------------------------------------------------- status resolution
Assert-Equal 'PASS' (Resolve-EvidenceStatus -ProvenanceStatus 'PASS') 'matching complete evidence passes'
Assert-Equal 'FAIL' (Resolve-EvidenceStatus -ProvenanceStatus 'PASS' -Failed 1) `
    'a matched report with failures never becomes PASS'
Assert-Equal 'BLOCKED' (Resolve-EvidenceStatus -ProvenanceStatus 'PASS' -Blocked 2 -Complete $false) `
    'an incomplete report with blocked checks is blocked'
Assert-Equal 'FAIL' (Resolve-EvidenceStatus -ProvenanceStatus 'PASS' -Complete $false) `
    'an incomplete report without blocked checks fails by default'
Assert-Equal 'PARTIAL' (Resolve-EvidenceStatus -ProvenanceStatus 'PASS' -Complete $false -IncompleteStatus 'PARTIAL') `
    'the caller can request a partial status'
Assert-Equal 'FAIL' (Resolve-EvidenceStatus -ProvenanceStatus 'FAIL') 'stale provenance stays FAIL'
Assert-Equal 'BLOCKED' (Resolve-EvidenceStatus -ProvenanceStatus 'BLOCKED') 'blocked provenance stays BLOCKED'

# --------------------------------------------------- manifest publication time
$published = Get-ManifestPublishedTime -ManifestText '{"version":"0.4.20","pub_date":"2026-12-23T20:02:55Z"}'
Assert-Equal '2026-12-23T20:02:55.0000000+00:00' $published.ToString('o') `
    'an ISO pub_date keeps its exact UTC instant'
Assert-Equal $null (Get-ManifestPublishedTime -ManifestText '{"version":"0.4.20"}') `
    'a manifest without pub_date has no publication time'
Assert-Equal $null (Get-ManifestPublishedTime -ManifestText '{"pub_date":"not a time"}') `
    'an invalid pub_date is not a timestamp'

if ($script:failures -gt 0) {
    Write-Host ("{0} assertion(s) failed" -f $script:failures)
    exit 1
}
Write-Host 'all readiness helper assertions passed'
exit 0
