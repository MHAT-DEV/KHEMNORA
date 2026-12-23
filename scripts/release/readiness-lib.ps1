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

function Remove-AnsiEscape {
    <#
    .SYNOPSIS
        Strips ANSI colour sequences from captured command output.
    .DESCRIPTION
        Tools colour their output when a CI terminal sets FORCE_COLOR. A
        coloured summary line must still match the same patterns as plain text.
    #>
    param([string]$Text)
    if (-not $Text) { return '' }
    return [regex]::Replace($Text, '\x1b\[[0-9;?]*[ -/]*[@-~]', '')
}

function Get-ManifestPublishedTime {
    <#
    .SYNOPSIS
        Reads latest.json's pub_date as an exact instant.
    .DESCRIPTION
        ConvertFrom-Json turns an ISO timestamp into a DateTime whose kind is
        lost, and re-parsing its localized text shifts the instant. The raw
        JSON string is parsed with an explicit universal assumption instead.
    #>
    param([string]$ManifestText)
    $match = [regex]::Match([string]$ManifestText, '"pub_date"\s*:\s*"([^"]+)"')
    if (-not $match.Success) { return $null }
    $parsed = [datetimeoffset]::MinValue
    $styles = [System.Globalization.DateTimeStyles]::AssumeUniversal
    if ([datetimeoffset]::TryParse($match.Groups[1].Value,
            [System.Globalization.CultureInfo]::InvariantCulture, $styles, [ref]$parsed)) {
        return $parsed
    }
    return $null
}

function Get-EvidenceFileIdentity {
    <#
    .SYNOPSIS
        Records the on-disk identity of an evidence report.
    .DESCRIPTION
        The readiness report stores this beside the gate result so a later
        reader can tell which exact bytes were assessed. A hash in the same
        report is provenance, not a signature: it cannot prove the report was
        not edited before the gate read it.
    #>
    param([string]$Path)
    if (-not $Path -or -not (Test-Path -LiteralPath $Path -PathType Leaf)) { return $null }
    $item = Get-Item -LiteralPath $Path
    return [pscustomobject]@{
        path        = $item.FullName
        sha256      = (Get-FileHash -LiteralPath $item.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        bytes       = $item.Length
        modified_at = $item.LastWriteTimeUtc.ToString('o')
    }
}

function Read-EvidenceReport {
    <#
    .SYNOPSIS
        Reads an evidence report without throwing on bad input.
    .DESCRIPTION
        A missing file is BLOCKED (nothing to assess). A path that is not a
        regular file, unreadable content or malformed JSON is FAIL: it is
        evidence that exists but cannot be trusted, not an environmental
        blocker. The returned identity is the hash of the bytes that were read.
    #>
    param([string]$Path)
    if (-not $Path) {
        return [pscustomobject]@{ status = 'BLOCKED'; detail = 'no evidence path'; data = $null; identity = $null }
    }
    if (-not (Test-Path -LiteralPath $Path)) {
        return [pscustomobject]@{ status = 'BLOCKED'; detail = "evidence not found: $Path"; data = $null; identity = $null }
    }
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        return [pscustomobject]@{ status = 'FAIL'; detail = "evidence path is not a file: $Path"; data = $null; identity = $null }
    }
    $identity = Get-EvidenceFileIdentity -Path $Path
    try {
        $raw = Get-Content -LiteralPath $Path -Raw -ErrorAction Stop
        if (-not $raw -or -not $raw.Trim()) { throw 'report is empty' }
        $data = $raw | ConvertFrom-Json -ErrorAction Stop
    } catch {
        return [pscustomobject]@{
            status = 'FAIL'; detail = "evidence is not valid JSON: $($_.Exception.Message)"
            data = $null; identity = $identity
        }
    }
    if ($null -eq $data) {
        return [pscustomobject]@{ status = 'FAIL'; detail = 'evidence parsed to null'; data = $null; identity = $identity }
    }
    return [pscustomobject]@{ status = 'PASS'; detail = 'evidence read'; data = $data; identity = $identity }
}

function Test-EvidenceShape {
    <#
    .SYNOPSIS
        Checks the internal consistency of an installer or updater report.
    .DESCRIPTION
        Catches malformed or hand-edited reports without pretending to prove
        authenticity: required fields, ordered timestamps, per-status counts,
        the exit code derived from the counts, and duplicate check names.
    #>
    param([object]$Evidence)
    $problems = [System.Collections.Generic.List[string]]::new()
    if (-not $Evidence) {
        return [pscustomobject]@{ status = 'FAIL'; problems = @('no evidence report') }
    }
    $properties = @($Evidence.PSObject.Properties.Name)
    foreach ($required in @('version', 'commit', 'started_at', 'finished_at',
            'scenarios', 'passed', 'failed', 'blocked', 'exit_code', 'checks')) {
        if ($properties -notcontains $required) { $problems.Add("missing field: $required") }
    }
    if ($problems.Count -gt 0) {
        return [pscustomobject]@{ status = 'FAIL'; problems = @($problems) }
    }
    if (-not $Evidence.version) { $problems.Add('version is empty') }
    if (-not $Evidence.commit) { $problems.Add('commit is empty') }
    $started = [datetimeoffset]::MinValue
    $finished = [datetimeoffset]::MinValue
    if (-not [datetimeoffset]::TryParse([string]$Evidence.started_at, [ref]$started)) {
        $problems.Add('started_at is not a timestamp')
    }
    if (-not [datetimeoffset]::TryParse([string]$Evidence.finished_at, [ref]$finished)) {
        $problems.Add('finished_at is not a timestamp')
    }
    if ($started -ne [datetimeoffset]::MinValue -and $finished -ne [datetimeoffset]::MinValue -and $finished -lt $started) {
        $problems.Add('finished_at precedes started_at')
    }
    if ($properties -contains 'mode' -and $Evidence.mode -notin @('runtime', 'trust-only')) {
        $problems.Add("unknown mode: $($Evidence.mode)")
    }
    $checks = @($Evidence.checks)
    if ($checks.Count -eq 0) { $problems.Add('checks is empty') }
    if ([int]$Evidence.scenarios -ne $checks.Count) {
        $problems.Add("scenarios $($Evidence.scenarios) does not match $($checks.Count) checks")
    }
    foreach ($check in $checks) {
        $checkProperties = @($check.PSObject.Properties.Name)
        if ($checkProperties -notcontains 'name' -or -not $check.name) { $problems.Add('a check has no name') }
        if ($checkProperties -notcontains 'status' -or
            $check.status -notin @('PASS', 'FAIL', 'BLOCKED', 'NOT TESTED', 'NOT APPLICABLE', 'PARTIAL')) {
            $problems.Add("check '$($check.name)' has an invalid status '$($check.status)'")
        }
    }
    $duplicateNames = @($checks | Group-Object name | Where-Object { $_.Count -gt 1 } | ForEach-Object { $_.Name })
    foreach ($name in $duplicateNames) { $problems.Add("duplicate check name: $name") }
    $passedCount = @($checks | Where-Object { $_.status -eq 'PASS' }).Count
    if ([int]$Evidence.passed -ne $passedCount) {
        $problems.Add("passed $($Evidence.passed) does not match $passedCount PASS checks")
    }
    $requiredFailed = @($checks | Where-Object { $_.status -eq 'FAIL' -and $_.required }).Count
    if ([int]$Evidence.failed -ne $requiredFailed) {
        $problems.Add("failed $($Evidence.failed) does not match $requiredFailed required FAIL checks")
    }
    $expectedExit = if ([int]$Evidence.failed -gt 0) { 1 } elseif ([int]$Evidence.blocked -gt 0) { 2 } else { 0 }
    if ([int]$Evidence.exit_code -ne $expectedExit) {
        $problems.Add("exit_code $($Evidence.exit_code) is inconsistent with failed=$($Evidence.failed) blocked=$($Evidence.blocked)")
    }
    return [pscustomobject]@{
        status   = if ($problems.Count -eq 0) { 'PASS' } else { 'FAIL' }
        problems = @($problems)
    }
}

function Resolve-EvidenceStatus {
    <#
    .SYNOPSIS
        Chooses a gate status from provenance plus the evidence contents.
    .DESCRIPTION
        Provenance is only the first condition. A report that matches the
        candidate but records failures must be FAIL, never PASS; a report that
        is incomplete is BLOCKED or the caller's partial status.
    #>
    param(
        [string]$ProvenanceStatus,
        [int]$Failed = 0,
        [int]$Blocked = 0,
        [bool]$Complete = $true,
        [string]$IncompleteStatus = 'FAIL'
    )
    if ($ProvenanceStatus -ne 'PASS') { return $ProvenanceStatus }
    if ($Failed -gt 0) { return 'FAIL' }
    if ($Complete) { return 'PASS' }
    if ($Blocked -gt 0) { return 'BLOCKED' }
    return $IncompleteStatus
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
