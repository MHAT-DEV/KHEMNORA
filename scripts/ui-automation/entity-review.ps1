param(
    [string]$Exe = '',
    [string]$Khem = '',
    [string]$OutputDir = '',
    [switch]$Diagnostic
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
if (-not $Exe) { $Exe = Join-Path $repo 'target\release\khemnora-desktop.exe' }
if (-not $Khem) { $Khem = Join-Path $repo 'target\debug\khem.exe' }
if (-not $OutputDir) { $OutputDir = Join-Path $env:TEMP 'khem-entity-review' }
New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
. (Join-Path $PSScriptRoot 'uia-lib.ps1')

$seedPath = Join-Path $OutputDir 'entity-review-seed.json'
$rng = [Security.Cryptography.RandomNumberGenerator]::Create()
$masterBytes = New-Object byte[] 32
$rng.GetBytes($masterBytes)
$rng.Dispose()
$previousMaster = $env:KHEMNORA_MASTER_KEY
$env:KHEMNORA_MASTER_KEY = -join ($masterBytes | ForEach-Object { $_.ToString('x2') })

& (Join-Path $PSScriptRoot 'seed-entity-review.ps1') -Khem $Khem -Vault (Join-Path $OutputDir 'vault') -OutputDir $OutputDir | Out-Null
$seed = Get-Content $seedPath -Raw | ConvertFrom-Json
$webview = Join-Path $OutputDir 'webview'
New-Item -ItemType Directory -Force -Path $webview | Out-Null
$reportPath = Join-Path $OutputDir 'entity-review-report.txt'

function KhemJson {
    param([string[]]$Arguments)
    $output = & $Khem --vault $seed.vault --json @Arguments 2>&1
    if ($LASTEXITCODE -ne 0) { throw "khem $($Arguments -join ' ') failed: $($output -join "`n")" }
    $text = ($output -join "`n").Trim()
    if (-not $text) { return $null }
    return $text | ConvertFrom-Json
}

function JsonCompressed {
    param($Value)
    return ($Value | ConvertTo-Json -Depth 40 -Compress)
}

function Start-App {
    $env:WEBVIEW2_USER_DATA_FOLDER = $webview
    try { return Start-TestApp -Executable $Exe -Vault $seed.vault }
    finally { Remove-Item Env:WEBVIEW2_USER_DATA_FOLDER -ErrorAction SilentlyContinue }
}

function Open-EntityReview {
    param($Window)
    Click-Button -Root $Window -Name 'Knowledge'
    Select-TabItem -Root $Window -Name 'Explore'
    $tab = Find-ByName -Root $Window -Name 'Entity review' -ControlType TabItem
    if ($tab) {
        Select-TabItem -Root $Window -Name 'Entity review'
    } else {
        Click-Button -Root $Window -Name 'Entity review'
    }
    return (Wait-TextLike -Root $Window -Pattern 'Identity candidates' -TimeoutSeconds 30)
}

$app = $null
try {
    # ------------------------------------------------- baseline state
    $baselineStats = KhemJson @('stats')
    $baselineM1 = KhemJson @('mem', 'get', $seed.m1, '--revisions', '--sources')
    $baselineM2 = KhemJson @('mem', 'get', $seed.m2, '--revisions', '--sources')
    $baselineAliases = @(KhemJson @('knowledge', 'entity', 'alias-list', $seed.target))

    $app = Start-App
    $window = $app.Window
    Write-Check 'Entity review view opens' (Open-EntityReview -Window $window)

    # ------------------------------------------------- entity browsing and aliases
    Click-Button -Root $window -Name 'Zephyr Holdings Incorporated'
    Write-Check 'Selected entity shows its aliases editor' ($null -ne (Wait-ByName -Root $window -Name 'New alias' -ControlType Edit -TimeoutSeconds 25))

    Set-TextValue -Root $window -Name 'New alias' -Value 'Zephyr Group'
    Click-Button -Root $window -Name 'Add alias'
    Write-Check 'Alias is recorded' (Wait-TextLike -Root $window -Pattern 'Alias recorded\.')
    $aliasesAfterAdd = @(KhemJson @('knowledge', 'entity', 'alias-list', $seed.target))
    Write-Check 'Alias exists in the database' ($aliasesAfterAdd.alias -contains 'Zephyr Group')
    if ($Diagnostic) { Dump-Tree -Root $window -Path (Join-Path $OutputDir 'entity-review-after-alias.txt') }

    $remove = Wait-ListItemWithButton -Root $window -Text 'Zephyr Group' -ButtonName 'Remove'
    Write-Check 'Alias remove action is scoped to the alias' ($null -ne $remove)
    if ($remove) {
        Invoke-Element $remove
        Click-Button -Root $window -Name 'Confirm'
        Write-Check 'Alias removal is confirmed and audited' (Wait-TextLike -Root $window -Pattern 'Alias removed and audited\.')
        $aliasesAfterRemove = @(KhemJson @('knowledge', 'entity', 'alias-list', $seed.target))
        Write-Check 'Alias is gone from the database' (-not ($aliasesAfterRemove.alias -contains 'Zephyr Group'))
    }

    # ------------------------------------------------- candidates and preview
    Set-TextValue -Root $window -Name 'Search by name or alias' -Value 'Zephyr Holdings'
    if ($Diagnostic) {
        Start-Sleep -Seconds 2
        Dump-Tree -Root $window -Path (Join-Path $OutputDir 'entity-review-candidates.txt')
    }
    $preview = Wait-ListItemWithButton -Root $window -Text 'Zephyr Holdings' -ButtonName 'Preview merge'
    Write-Check 'Alias-aware candidate discovery offers the source entity' ($null -ne $preview)
    if (-not $preview) { throw 'no merge candidate' }
    Invoke-Element $preview
    Write-Check 'Merge preview names source and target' (Wait-TextLike -Root $window -Pattern 'Merge Zephyr Holdings into Zephyr Holdings Incorporated')
    Write-Check 'Merge preview is reversible' (Wait-TextLike -Root $window -Pattern 'Reversible')

    Set-TextValue -Root $window -Name 'Review rationale' -Value 'Same organization, verified in packaged E2E'
    Click-Button -Root $window -Name 'Create proposal'
    Write-Check 'Proposal is created' (Wait-TextLike -Root $window -Pattern 'Merge proposal recorded\.')
    Click-Button -Root $window -Name 'Approve'
    Write-Check 'Proposal is approved' (Wait-TextLike -Root $window -Pattern 'Proposal reviewed\.')

    # ------------------------------------------------- explicit apply
    Click-Button -Root $window -Name 'Apply merge'
    Write-Check 'Apply asks for confirmation' (Wait-TextLike -Root $window -Pattern 'Apply this entity merge\?')
    Click-Button -Root $window -Name 'Confirm'
    Write-Check 'Merge is applied' (Wait-TextLike -Root $window -Pattern 'Entity merge applied from the recorded proposal\.' -TimeoutSeconds 30)

    $afterStats = KhemJson @('stats')
    $afterM1 = KhemJson @('mem', 'get', $seed.m1, '--revisions', '--sources')
    $afterM2 = KhemJson @('mem', 'get', $seed.m2, '--revisions', '--sources')
    Write-Check 'Memory count is unchanged after merge' ($afterStats.memories_total -eq $baselineStats.memories_total) "before=$($baselineStats.memories_total) after=$($afterStats.memories_total)"
    Write-Check 'Merged-source memory keeps content, revisions and sources' ((JsonCompressed $afterM1) -eq (JsonCompressed $baselineM1))
    Write-Check 'Target memory keeps content, revisions and sources' ((JsonCompressed $afterM2) -eq (JsonCompressed $baselineM2))
    $applied = @(KhemJson @('knowledge', 'proposal', 'list', '--status', 'applied')) |
        Where-Object { $_.target_id -eq $seed.target -and (@($_.member_ids) -contains $seed.source) } |
        Select-Object -First 1
    Write-Check 'Applied proposal is recorded for the pair' ($null -ne $applied)
    $verify = KhemJson @('vault', 'verify')
    Write-Check 'Database and audit chain verify after merge' ($verify.database_ok -and $verify.audit_ok)

    # ------------------------------------------------- restart persistence
    Write-Check 'App closes after merge' (Close-TestApp -App $app -TimeoutSeconds 30)
    $app = $null
    $app = Start-App
    $window = $app.Window
    Write-Check 'Entity review reopens after restart' (Open-EntityReview -Window $window)
    Click-Button -Root $window -Name 'Zephyr Holdings Incorporated'
    Write-Check 'Merge history survives restart' (Wait-TextLike -Root $window -Pattern 'Merged' -TimeoutSeconds 20)

    # ------------------------------------------------- revert
    Click-Button -Root $window -Name 'Revert merge'
    Write-Check 'Revert asks for confirmation' (Wait-TextLike -Root $window -Pattern 'Revert this entity merge\?')
    Click-Button -Root $window -Name 'Confirm'
    Write-Check 'Merge is reverted' (Wait-TextLike -Root $window -Pattern 'Entity merge reverted from its snapshot\.' -TimeoutSeconds 30)
    $reverted = @(KhemJson @('knowledge', 'proposal', 'list', '--status', 'reverted')) |
        Where-Object { $_.target_id -eq $seed.target } | Select-Object -First 1
    Write-Check 'Reverted proposal is recorded' ($null -ne $reverted)
    $aliasesAfterRevert = @(KhemJson @('knowledge', 'entity', 'alias-list', $seed.target))
    Write-Check 'Aliases are restored after revert' ((JsonCompressed $aliasesAfterRevert) -eq (JsonCompressed $baselineAliases))
    $finalVerify = KhemJson @('vault', 'verify')
    Write-Check 'Database and audit chain verify after revert' ($finalVerify.database_ok -and $finalVerify.audit_ok)
    $finalStats = KhemJson @('stats')
    Write-Check 'Memory count is unchanged after revert' ($finalStats.memories_total -eq $baselineStats.memories_total)

    Write-Check 'App closes after revert' (Close-TestApp -App $app -TimeoutSeconds 30)
    $app = $null
} catch {
    Write-Check 'Entity review harness completed without a fatal error' $false $_.Exception.Message
} finally {
    if ($app -and $app.Process -and -not $app.Process.HasExited) { Stop-TestApp -App $app }
    if ($null -eq $previousMaster) {
        Remove-Item Env:KHEMNORA_MASTER_KEY -ErrorAction SilentlyContinue
    } else {
        $env:KHEMNORA_MASTER_KEY = $previousMaster
    }
    $summary = if ($script:Failures.Count -eq 0) { 'ALL CHECKS PASSED' } else { "FAILURES: $($script:Failures -join ', ')" }
    @($script:Log) + @('', $summary) | Set-Content -Encoding utf8 $reportPath
    Write-Host $summary
    if ($script:Failures.Count -gt 0) { exit 1 }
}
