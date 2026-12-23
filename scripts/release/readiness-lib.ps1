# Shared evidence validation for the KHEMNORA release readiness gate.
#
# Keep this file free of repository state and side effects: it is dot-sourced
# by check-readiness.ps1 and by readiness-gate.tests.ps1.

function Get-EvidenceProvenance {
    <#
    .SYNOPSIS
        Binds an evidence report to the candidate version and commit.
    .DESCRIPTION
        Returns a status of PASS, FAIL or BLOCKED plus a human-readable detail.
        Missing provenance is BLOCKED, never PASS. A report that explicitly
        names another version or commit is FAIL: it is stale evidence, not an
        environmental blocker.
    #>
    param(
        [object]$Evidence,
        [string]$ExpectedVersion,
        [string]$ExpectedCommit,
        [string]$Label = 'evidence'
    )
    if (-not $Evidence) {
        return [pscustomobject]@{ status = 'BLOCKED'; detail = "no $Label report" }
    }
    $properties = @($Evidence.PSObject.Properties.Name)
    if ($properties -notcontains 'version' -or -not $Evidence.version) {
        return [pscustomobject]@{ status = 'BLOCKED'; detail = "$Label has no recorded version; rerun the harness" }
    }
    if ($ExpectedVersion -and $Evidence.version -ne $ExpectedVersion) {
        return [pscustomobject]@{
            status = 'FAIL'
            detail = "$Label version $($Evidence.version) does not match candidate $ExpectedVersion"
        }
    }
    if ($properties -notcontains 'commit' -or -not $Evidence.commit) {
        return [pscustomobject]@{
            status = 'BLOCKED'
            detail = "$Label has no recorded commit; rerun the harness on the candidate commit"
        }
    }
    if ($ExpectedCommit -and $Evidence.commit -ne $ExpectedCommit) {
        return [pscustomobject]@{
            status = 'FAIL'
            detail = "$Label commit $($Evidence.commit) does not match candidate $ExpectedCommit"
        }
    }
    return [pscustomobject]@{ status = 'PASS'; detail = "$Label matches candidate version and commit" }
}

function Measure-TestResult {
    <#
    .SYNOPSIS
        Sums cargo test result lines.
    .DESCRIPTION
        A filter that matches no tests still exits 0, so callers must check
        passed > 0 instead of trusting the exit code alone.
    #>
    param([string]$Output)
    $passed = 0; $failed = 0; $ignored = 0; $suites = 0
    foreach ($match in [regex]::Matches(
            [string]$Output,
            'test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored')) {
        $suites++
        $passed += [int]$match.Groups[1].Value
        $failed += [int]$match.Groups[2].Value
        $ignored += [int]$match.Groups[3].Value
    }
    return [pscustomobject]@{ suites = $suites; passed = $passed; failed = $failed; ignored = $ignored }
}
