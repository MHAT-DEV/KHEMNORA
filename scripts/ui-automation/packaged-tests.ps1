param(
    [string]$Exe = '',
    [string]$Khem = '',
    [string]$SeedPath = '',
    [string]$OutputDir = ''
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
if (-not $Exe) { $Exe = Join-Path $repo 'target\release\khemnora-desktop.exe' }
if (-not $Khem) { $Khem = Join-Path $repo 'target\debug\khem.exe' }
if (-not $OutputDir) { $OutputDir = Join-Path $env:TEMP 'khem-uia-v0415' }
if (-not $SeedPath) { $SeedPath = Join-Path $OutputDir 'seed.json' }
. (Join-Path $PSScriptRoot 'uia-lib.ps1')
$seed = Get-Content $SeedPath -Raw | ConvertFrom-Json
$reportPath = Join-Path $OutputDir 'packaged-report.txt'
$shotDir = Join-Path $OutputDir 'screenshots'
New-Item -ItemType Directory -Force -Path $shotDir | Out-Null

function KhemJson {
    param([string[]]$Arguments)
    $output = & $Khem --vault $seed.vault --json @Arguments 2>&1
    if ($LASTEXITCODE -ne 0) { throw "khem $($Arguments -join ' ') failed: $($output -join "`n")" }
    $text = ($output -join "`n").Trim()
    if (-not $text) { return $null }
    return $text | ConvertFrom-Json
}

# ---- state before any UI action (the app holds the vault lock, so read now) ----
$beforeOld = KhemJson @('mem', 'get', $seed.m3, '--revisions', '--sources')
$beforeNew = KhemJson @('mem', 'get', $seed.m4, '--revisions', '--sources')
$beforeLinks = @(KhemJson @('mem', 'links', $seed.m3))
$beforeDecisions = @(KhemJson @('knowledge', 'quality', 'decisions'))
Write-Check 'Seed has a supersedes link before undo' ($beforeLinks.Count -eq 1 -and $beforeLinks[0].link_type -eq 'supersedes')
Write-Check 'Seed has a resolved decision before undo' ($beforeDecisions.Count -eq 1)

$app = Start-TestApp -Executable $Exe -Vault $seed.vault
try {
    $window = $app.Window

    # ================================================== Knowledge Explorer
    Click-Button -Root $window -Name 'Knowledge'
    Select-TabItem -Root $window -Name 'Explore'
    Write-Check 'Explore view opens' (Wait-TextLike -Root $window -Pattern 'Knowledge explorer')
    Write-Check 'Entity clusters load' (Wait-TextLike -Root $window -Pattern 'ENTITIES')

    Click-Button -Root $window -Name 'Release train'
    Write-Check 'Entity memories open' (Wait-TextLike -Root $window -Pattern 'MEMORIES FOR THIS ENTITY')
    $firstPage = Measure-ByPrefix -Root $window -ControlType Button -Prefix 'Inspect'
    Write-Check 'Entity memories first page is bounded to 50' ($firstPage -eq 50) "count=$firstPage"
    $moreMemories = Find-ByName -Root $window -Name 'Show more memories' -ControlType Button
    Write-Check 'Entity memory paging is offered' ($null -ne $moreMemories)
    if ($moreMemories) {
        Invoke-Element $moreMemories
        Start-Sleep -Seconds 1
        $secondPage = Measure-ByPrefix -Root $window -ControlType Button -Prefix 'Inspect'
        Write-Check 'Entity memory paging appends records' ($secondPage -gt 50) "count=$secondPage"
    }

    $inspect = Wait-ByName -Root $window -Name 'Inspect' -ControlType Button
    Invoke-Element $inspect
    Write-Check 'Related knowledge loads' (Wait-TextLike -Root $window -Pattern 'RELATED TO ')
    $relatedBefore = Measure-ByContains -Root $window -ControlType ListItem -Text 'Confidence'
    $moreRelated = Find-ByName -Root $window -Name 'Show more related memories' -ControlType Button
    Write-Check 'Related knowledge paging is offered' ($null -ne $moreRelated)
    if ($moreRelated) {
        Invoke-Element $moreRelated
        Start-Sleep -Seconds 1
        $relatedAfter = Measure-ByContains -Root $window -ControlType ListItem -Text 'Confidence'
        Write-Check 'Related knowledge paging appends rows' ($relatedAfter -gt $relatedBefore) "before=$relatedBefore after=$relatedAfter"
    }

    Click-ButtonPrefix -Root $window -Prefix 'Why connected'
    Write-Check 'Connection path renders' (Wait-TextLike -Root $window -Pattern 'Connection path to')
    Write-Check 'Connection step names the stored memory-entity edge' (Wait-TextLike -Root $window -Pattern 'memory mentions entity with role')

    # Entity-to-entity traversal in the packaged UI.
    Click-Button -Root $window -Name 'Northern line'
    Start-Sleep -Seconds 1
    $northRow = Find-ListItemContaining -Root $window -Text 'Station transfer plan for the northern line.'
    Write-Check 'Northern-line memory row found' ($null -ne $northRow)
    if ($northRow) {
        Invoke-Element (Find-ByName -Root $northRow -Name 'Inspect' -ControlType Button)
        Start-Sleep -Seconds 2
        Click-ButtonPrefix -Root $window -Prefix ('Why connected ' + $seed.m8.Substring(0, 8))
        Write-Check 'Entity relationship is traversed' (Wait-TextLike -Root $window -Pattern 'entity relationship `connects_to` \(forward\)')
        Write-Check 'Entity relationship names its source memory' (Test-TextLike -Root $window -Pattern 'recorded by memory')
    }

    # Disconnected entities: text-related memories but no graph path.
    Click-Button -Root $window -Name 'Alpha topic'
    Start-Sleep -Seconds 1
    $alphaRow = Find-ListItemContaining -Root $window -Text 'Quarterly ledger reconciliation procedure.'
    if ($alphaRow) {
        Invoke-Element (Find-ByName -Root $alphaRow -Name 'Inspect' -ControlType Button)
        Start-Sleep -Seconds 2
        Click-ButtonPrefix -Root $window -Prefix ('Why connected ' + $seed.m10.Substring(0, 8))
        Write-Check 'Disconnected search reports no path' (Wait-TextLike -Root $window -Pattern 'No path was found within the search limit')
    } else {
        Write-Check 'Alpha-topic memory row found' $false
    }

    # Empty related result.
    Click-Button -Root $window -Name 'Solo topic'
    Start-Sleep -Seconds 1
    $soloRow = Find-ListItemContaining -Root $window -Text 'A completely unique sentence about nothing else.'
    if ($soloRow) {
        Invoke-Element (Find-ByName -Root $soloRow -Name 'Inspect' -ControlType Button)
        Write-Check 'Empty related state is explicit' (Wait-TextLike -Root $window -Pattern 'No related memories were found')
    } else {
        Write-Check 'Solo-topic memory row found' $false
    }

    # Navigation from an Explorer result back to the memory record.
    Click-Button -Root $window -Name 'Solo topic'
    Start-Sleep -Seconds 1
    $soloRow = Find-ListItemContaining -Root $window -Text 'A completely unique sentence about nothing else.'
    Invoke-Element (Find-ByName -Root $soloRow -Name 'Open' -ControlType Button)
    Start-Sleep -Seconds 2
    Write-Check 'Opening a memory from Explorer reaches the record' (Wait-TextLike -Root $window -Pattern 'A completely unique sentence about nothing else')

    # ================================================== theme and layout
    Click-Button -Root $window -Name 'Settings'
    Select-TabItem -Root $window -Name 'Language & appearance'
    Start-Sleep -Seconds 1
    Click-Button -Root $window -Name 'Light'
    Start-Sleep -Seconds 1
    $light = Get-WindowBrightness -Window $window -ScreenshotPath (Join-Path $shotDir 'theme-light.png')
    Click-Button -Root $window -Name 'Dark'
    Start-Sleep -Seconds 1
    $dark = Get-WindowBrightness -Window $window -ScreenshotPath (Join-Path $shotDir 'theme-dark.png')
    Write-Check 'Light and dark themes change the rendered surface' ($light -gt $dark + 15) ("light={0:N1} dark={1:N1}" -f $light, $dark)
    Click-Button -Root $window -Name 'System'

    Click-Button -Root $window -Name 'Knowledge'
    Select-TabItem -Root $window -Name 'Explore'
    Start-Sleep -Seconds 1
    Set-WindowSize -Window $window -Width 900 -Height 700
    Start-Sleep -Seconds 1
    Write-Check 'Narrow layout keeps the explorer usable' (Test-TextLike -Root $window -Pattern 'Knowledge explorer')
    Set-WindowSize -Window $window -Width 1296 -Height 829

    # ================================================== supersession undo
    Select-TabItem -Root $window -Name 'Quality'
    Toggle-CheckBox -Root $window -Name 'Show reviewed issues'
    Click-Button -Root $window -Name 'Scan'
    $undo = Wait-ByName -Root $window -Name 'Undo supersession' -ControlType Button -TimeoutSeconds 25
    Write-Check 'Recorded supersession is listed with an undo action' ($null -ne $undo)

    Invoke-Element $undo
    $dialog = Wait-ByName -Root $window -Name 'Remove the supersession link?' -ControlType Window
    Write-Check 'Undo asks for confirmation' ($null -ne $dialog)
    Write-Check 'Confirmation explains what is kept' (Wait-TextLike -Root $dialog -Pattern 'Both memories, their revisions and their sources are kept')

    Click-Button -Root $dialog -Name 'Cancel'
    Start-Sleep -Seconds 1
    Write-Check 'Cancel closes the dialog' (Wait-NameAbsent -Root $window -Name 'Remove the supersession link?' -ControlType Window)
    Write-Check 'Cancel keeps the supersession' ($null -ne (Find-ByName -Root $window -Name 'Undo supersession' -ControlType Button))

    Click-Button -Root $window -Name 'Undo supersession'
    $dialog = Wait-ByName -Root $window -Name 'Remove the supersession link?' -ControlType Window
    Click-Button -Root $dialog -Name 'Undo supersession'
    Start-Sleep -Seconds 5
    Write-Check 'Confirm removes the undo action' (Wait-NameAbsent -Root $window -Name 'Undo supersession' -ControlType Button -TimeoutSeconds 30)
} finally {
    Stop-TestApp -App $app
}

# ---- verify the vault after the app released it ----
$afterLinks = @()
$afterDecisions = @()
$deadline = (Get-Date).AddSeconds(20)
do {
    $rawLinks = ((& $Khem --vault $seed.vault --json mem links $seed.m3 2>&1) -join ' ').Trim()
    $rawDecisions = ((& $Khem --vault $seed.vault --json knowledge quality decisions 2>&1) -join ' ').Trim()
    Write-Host ("poll {0:HH:mm:ss.fff} links={1} decisions={2}" -f (Get-Date), $rawLinks, $rawDecisions)
    if ($rawLinks -eq '[]' -and $rawDecisions -eq '[]') { break }
    Start-Sleep -Milliseconds 500
} while ((Get-Date) -lt $deadline)
$afterLinks = @()
$afterDecisions = @()
$afterOld = KhemJson @('mem', 'get', $seed.m3, '--revisions', '--sources')
$afterNew = KhemJson @('mem', 'get', $seed.m4, '--revisions', '--sources')
$verify = & $Khem --vault $seed.vault --json vault verify 2>&1 | ConvertFrom-Json

Write-Check 'Supersedes link is removed' ($rawLinks -eq '[]') "links=$rawLinks"
Write-Check 'Review decision is removed' ($rawDecisions -eq '[]') "decisions=$rawDecisions"
Write-Check 'Old memory content, revision and sources are unchanged' ((($beforeOld | ConvertTo-Json -Depth 30) -eq ($afterOld | ConvertTo-Json -Depth 30)))
Write-Check 'New memory content, revision and sources are unchanged' ((($beforeNew | ConvertTo-Json -Depth 30) -eq ($afterNew | ConvertTo-Json -Depth 30)))
Write-Check 'Database integrity verifies after undo' ($verify.database_ok -eq $true)
Write-Check 'Audit chain verifies after undo' ($verify.audit_ok -eq $true)

Write-Report -Path $reportPath
