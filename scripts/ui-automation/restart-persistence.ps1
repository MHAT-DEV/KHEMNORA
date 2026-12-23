param(
    [string]$Exe = '',
    [string]$Khem = '',
    [string]$OutputDir = ''
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
if (-not $Exe) { $Exe = Join-Path $repo 'target\release\khemnora-desktop.exe' }
if (-not $Khem) { $Khem = Join-Path $repo 'target\debug\khem.exe' }
if (-not (Test-Path $Exe)) { throw "desktop executable not found: $Exe" }
if (-not (Test-Path $Khem)) { throw "CLI not found: $Khem" }
if (-not $OutputDir) {
    $OutputDir = Join-Path $env:TEMP ('khem-restart-e2e-' + (Get-Date -Format 'yyyyMMdd-HHmmss'))
}
New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$vault = Join-Path $OutputDir 'vault'
$webview = Join-Path $OutputDir 'webview'
New-Item -ItemType Directory -Force -Path $webview | Out-Null
. (Join-Path $PSScriptRoot 'uia-lib.ps1')

$checks = [System.Collections.Generic.List[object]]::new()
function Check {
    param([string]$Name, [bool]$Ok, [string]$Detail = '')
    Write-Check -Name $Name -Ok $Ok -Detail $Detail
    $checks.Add([pscustomobject]@{ name = $Name; ok = $Ok; detail = $Detail })
}

function KhemText {
    param([string[]]$Arguments)
    $output = & $Khem --vault $vault --json @Arguments 2>&1
    if ($LASTEXITCODE -ne 0) {
        throw "khem $($Arguments -join ' ') failed: $($output -join "`n")"
    }
    return (($output | ForEach-Object { "$_" }) -join "`n").Trim()
}

function KhemJson {
    param([string[]]$Arguments)
    $text = KhemText -Arguments $Arguments
    if (-not $text) { return $null }
    return $text | ConvertFrom-Json
}

function JsonCompressed {
    param($Value)
    return ($Value | ConvertTo-Json -Depth 40 -Compress)
}

function Start-IsolatedApp {
    $previous = $env:WEBVIEW2_USER_DATA_FOLDER
    $env:WEBVIEW2_USER_DATA_FOLDER = $webview
    try {
        return Start-TestApp -Executable $Exe -Vault $vault
    } finally {
        if ($null -eq $previous) {
            Remove-Item Env:WEBVIEW2_USER_DATA_FOLDER -ErrorAction SilentlyContinue
        } else {
            $env:WEBVIEW2_USER_DATA_FOLDER = $previous
        }
    }
}

function Open-KnowledgeTab {
    param($Window, [string]$Name)
    try {
        Select-TabItem -Root $Window -Name $Name -TimeoutSeconds 30
        return
    } catch {
        # The explorer's Claims / Entity review controls use role="tab" on a
        # plain button; some WebView2 builds expose them as buttons instead.
        Write-Host "tab '$Name' was not selectable as a TabItem: $($_.Exception.Message)"
    }
    Click-Button -Root $Window -Name $Name
    Start-Sleep -Milliseconds 700
}

$startedAt = (Get-Date).ToUniversalTime().ToString('o')
$fatal = $null
$restartCount = 0
$app = $null
# The isolated vault uses an explicit test master key instead of the machine's
# Credential Manager. This keeps the E2E independent of the user's credentials
# and avoids writing anything to their OS key store. The key is never printed.
$previousMasterKey = $env:KHEMNORA_MASTER_KEY
$keyBytes = New-Object byte[] 32
[Security.Cryptography.RandomNumberGenerator]::Fill($keyBytes)
$env:KHEMNORA_MASTER_KEY = ($keyBytes | ForEach-Object { $_.ToString('x2') }) -join ''

try {
    & $Khem --vault $vault init | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'vault init failed' }

    # A small but representative vault: memories with revisions and sources,
    # tags, entities, aliases, relationships and a superseded claim.
    $m1 = (KhemJson @('mem', 'add', 'semantic',
        'Acme headquarters was recorded in Bangkok before the review.',
        '--tag', 'restart', '--tag', 'acme')).id
    $m2 = (KhemJson @('mem', 'add', 'semantic',
        'Acme headquarters moved to Chiang Mai after the review.',
        '--tag', 'restart', '--tag', 'acme')).id
    $doc = KhemJson @('doc', 'add', '--title', 'Restart review source',
        '--content', 'The headquarters review source text.', '--origin', 'restart-e2e')
    $m3 = (KhemJson @('mem', 'add', 'semantic',
        'Source-backed note for the headquarters review.',
        '--source-doc', $doc.id, '--locator', 'line 1',
        '--quote', 'The headquarters review source text.',
        '--tag', 'restart')).id
    $eAcme = (KhemJson @('entity', 'add', 'Acme', '--type', 'organization')).id
    $eCorp = (KhemJson @('entity', 'add', 'Acme Corporation', '--type', 'organization')).id
    KhemText @('entity', 'link', $m1, $eAcme, '--role', 'subject') | Out-Null
    KhemText @('entity', 'link', $m2, $eCorp, '--role', 'subject') | Out-Null
    KhemText @('entity', 'link', $m3, $eAcme, '--role', 'mentioned') | Out-Null
    KhemText @('knowledge', 'entity', 'alias-add', $eAcme, 'ACME Legacy',
        '--kind', 'alias', '--language', 'en', '--confidence', '0.8') | Out-Null
    KhemText @('rel', 'add', $eAcme, 'related_to', $eCorp,
        '--confidence', '0.9', '--source-memory', $m1) | Out-Null

    $c1 = (KhemJson @('knowledge', 'claim', 'add', 'Acme', 'headquarters', 'Bangkok',
        '--memory', $m1, '--valid-from', '2020-01-01T00:00:00Z',
        '--confidence', '0.6')).id
    $c2 = (KhemJson @('knowledge', 'claim', 'add', 'Acme', 'headquarters', 'Chiang Mai',
        '--memory', $m2, '--valid-from', '2026-01-01T00:00:00Z',
        '--confidence', '0.9')).id
    KhemText @('knowledge', 'claim', 'supersede', $c1, $c2,
        '--note', 'restart review correction') | Out-Null

    $baselineStats = KhemJson @('stats')
    $baselineMemory = KhemJson @('mem', 'get', $m1, '--revisions', '--sources')
    $baselineHistory = @(KhemJson @('knowledge', 'claim', 'history', $c1))
    $baselineAliases = @(KhemJson @('knowledge', 'entity', 'alias-list', $eAcme))
    $baselineVerify = KhemJson @('vault', 'verify')
    Check 'Seeded vault verifies before launch' ($baselineVerify.database_ok -eq $true -and $baselineVerify.audit_ok -eq $true)
    Check 'Seeded claim history has two versions' ($baselineHistory.Count -eq 2)

    # ================================================== first desktop run
    $app = Start-IsolatedApp
    $window = $app.Window
    Click-ButtonPrefix -Root $window -Prefix 'Knowledge'
    Open-KnowledgeTab -Window $window -Name 'Explore'
    Open-KnowledgeTab -Window $window -Name 'Claims'
    Check 'Claim history tab opens' (Wait-TextLike -Root $window -Pattern 'Claim history')

    Click-ButtonPrefix -Root $window -Prefix 'Acme · headquarters · Bangkok'
    Check 'Supersession history renders' (Wait-TextLike -Root $window -Pattern 'Supersession history')
    Click-Button -Root $window -Name 'Undo supersession'
    $dialog = Wait-ByName -Root $window -Name 'Undo this supersession?' -ControlType Window
    Check 'Undo asks for explicit confirmation' ($null -ne $dialog)
    Click-Button -Root $dialog -Name 'Undo supersession'
    Check 'Undo completes in the desktop app' (Wait-TextLike -Root $window -Pattern 'Supersession undone' -TimeoutSeconds 30)

    Open-KnowledgeTab -Window $window -Name 'Entity review'
    Click-Button -Root $window -Name 'Acme'
    Check 'Entity aliases load' (Wait-TextLike -Root $window -Pattern 'ACME Legacy')
    Set-TextValue -Root $window -Name 'New alias' -Value 'Acme Restart Alias'
    Click-Button -Root $window -Name 'Add alias'
    Check 'Alias mutation completes in the desktop app' (Wait-TextLike -Root $window -Pattern 'Alias recorded' -TimeoutSeconds 30)

    $closed = Close-TestApp -App $app -TimeoutSeconds 30
    Check 'First desktop run exits after a normal window close' $closed
    if (-not $closed) { throw 'desktop did not exit within 30 seconds of a normal close' }
    Check 'No desktop process remains after the first close' (-not (Test-ProcessRunning -ProcessId $app.Process.Id))
    $app = $null
    Start-Sleep -Seconds 1

    # Vault must be immediately re-openable: no stale lock.
    $afterFirstStats = KhemJson @('stats')
    Check 'Vault is re-openable immediately after the first close' ($null -ne $afterFirstStats)

    $afterFirstHistory = @(KhemJson @('knowledge', 'claim', 'history', $c1))
    $undone = @($afterFirstHistory | Where-Object { $_.id -eq $c1 })[0]
    Check 'Claim undo persisted to the vault' ($undone.status -eq 'asserted' -and $null -eq $undone.superseded_by)
    $afterFirstAliases = @(KhemJson @('knowledge', 'entity', 'alias-list', $eAcme))
    Check 'Alias persisted to the vault' (@($afterFirstAliases | Where-Object { $_.alias -eq 'Acme Restart Alias' }).Count -eq 1)
    $afterFirstVerify = KhemJson @('vault', 'verify')
    Check 'Database and audit chain verify after the first close' ($afterFirstVerify.database_ok -eq $true -and $afterFirstVerify.audit_ok -eq $true)
    $afterFirstMemory = KhemJson @('mem', 'get', $m1, '--revisions', '--sources')
    Check 'Memory content, revisions and sources are unchanged' ((JsonCompressed $baselineMemory) -eq (JsonCompressed $afterFirstMemory))

    # ================================================== second desktop run
    $restartCount++
    $app = Start-IsolatedApp
    $window = $app.Window
    Click-ButtonPrefix -Root $window -Prefix 'Knowledge'
    Open-KnowledgeTab -Window $window -Name 'Explore'
    Open-KnowledgeTab -Window $window -Name 'Claims'
    Click-ButtonPrefix -Root $window -Prefix 'Acme · headquarters · Bangkok'
    Check 'Claim history is present after restart' (Wait-TextLike -Root $window -Pattern 'Supersession history')
    Check 'Undone claim is current after restart' (Wait-TextLike -Root $window -Pattern 'Current')

    Open-KnowledgeTab -Window $window -Name 'Entity review'
    Click-Button -Root $window -Name 'Acme'
    Check 'Alias is present after restart' (Wait-TextLike -Root $window -Pattern 'Acme Restart Alias')
    Set-TextValue -Root $window -Name 'New alias' -Value 'Second Restart Alias'
    Click-Button -Root $window -Name 'Add alias'
    Check 'Editing continues after restart' (Wait-TextLike -Root $window -Pattern 'Alias recorded' -TimeoutSeconds 30)

    $closed = Close-TestApp -App $app -TimeoutSeconds 30
    Check 'Second desktop run exits after a normal window close' $closed
    if (-not $closed) { throw 'desktop did not exit within 30 seconds on the second close' }
    Check 'No desktop process remains after the second close' (-not (Test-ProcessRunning -ProcessId $app.Process.Id))
    $app = $null
    Start-Sleep -Seconds 1

    # ================================================== final vault checks
    $finalStats = KhemJson @('stats')
    Check 'Memory count is unchanged (no duplicates)' ($finalStats.memories_total -eq $baselineStats.memories_total) "before=$($baselineStats.memories_total) after=$($finalStats.memories_total)"
    Check 'Revision count is unchanged' ($finalStats.revisions -eq $baselineStats.revisions) "before=$($baselineStats.revisions) after=$($finalStats.revisions)"
    $finalAliases = @(KhemJson @('knowledge', 'entity', 'alias-list', $eAcme))
    Check 'Both restored aliases exist' (@($finalAliases | Where-Object { $_.alias -in @('Acme Restart Alias', 'Second Restart Alias') }).Count -eq 2)
    $finalHistory = @(KhemJson @('knowledge', 'claim', 'history', $c1))
    Check 'Claim history still has every version' ($finalHistory.Count -eq 2)
    $finalVerify = KhemJson @('vault', 'verify')
    Check 'Database and audit chain verify at the end' ($finalVerify.database_ok -eq $true -and $finalVerify.audit_ok -eq $true)
    $finalStatus = KhemJson @('vault', 'status')
    Check 'Vault is still encrypted' ($finalStatus.database_encrypted -eq $true)
    $search = KhemText @('search', 'Acme headquarters', '--limit', '10')
    Check 'Search still retrieves the seeded memories' ($search.Contains($m1) -or $search.Contains($m2))
    $finalMemory = KhemJson @('mem', 'get', $m1, '--revisions', '--sources')
    Check 'Memory record is byte-equivalent after both restarts' ((JsonCompressed $baselineMemory) -eq (JsonCompressed $finalMemory))
} catch {
    $fatal = $_.Exception.Message
    Check 'Harness completed without a fatal error' $false $fatal
} finally {
    if ($app -and $app.Process -and -not $app.Process.HasExited) {
        Stop-TestApp -App $app
    }
    if ($null -eq $previousMasterKey) {
        Remove-Item Env:KHEMNORA_MASTER_KEY -ErrorAction SilentlyContinue
    } else {
        $env:KHEMNORA_MASTER_KEY = $previousMasterKey
    }
    $failed = @($checks | Where-Object { -not $_.ok }).Count
    $report = [pscustomobject]@{
        executable = $Exe
        executable_version = (Get-Item $Exe).VersionInfo.FileVersion
        build_configuration = 'release Tauri desktop executable; WebView2 UI Automation; isolated vault and WebView profile'
        vault = $vault
        started_at = $startedAt
        finished_at = (Get-Date).ToUniversalTime().ToString('o')
        desktop_restarts = $restartCount
        scenarios = $checks.Count
        passed = $checks.Count - $failed
        failed = $failed
        all_passed = ($failed -eq 0)
        fatal_error = $fatal
        checks = $checks
    }
    $reportPath = Join-Path $OutputDir 'restart-report.json'
    $report | ConvertTo-Json -Depth 8 | Set-Content -Encoding utf8 $reportPath
    Write-Host ''
    Write-Host ("restart report: {0} ({1} checks, {2} failed)" -f $reportPath, $report.scenarios, $failed)
    if ($failed -gt 0) { exit 1 }
}
