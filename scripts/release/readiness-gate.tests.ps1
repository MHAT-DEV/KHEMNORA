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

if ($script:failures -gt 0) {
    Write-Host ("{0} assertion(s) failed" -f $script:failures)
    exit 1
}
Write-Host 'all readiness helper assertions passed'
exit 0
