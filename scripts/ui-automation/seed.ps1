param(
    [string]$Khem = '',
    [string]$Vault = (Join-Path $env:TEMP 'khem-uia-v0415'),
    [string]$OutputDir = ''
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
if (-not $Khem) { $Khem = Join-Path $repo 'target\debug\khem.exe' }
if (-not $OutputDir) { $OutputDir = $Vault }
New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$khem = $Khem
$vault = $Vault
if (Test-Path $vault) { Remove-Item -Recurse -Force $vault }

function Khem {
    param([string[]]$KhemArgs)
    $out = & $khem --vault $vault --json @KhemArgs 2>&1
    if ($LASTEXITCODE -ne 0) { throw "khem $($KhemArgs -join ' ') failed: $($out -join "`n")" }
    $text = ($out -join "`n").Trim()
    if ($text.StartsWith('{') -or $text.StartsWith('[')) { return $text | ConvertFrom-Json }
    return $text
}

& $khem --vault $vault init | Out-Null

$m1 = (Khem @('mem','add','semantic','The release train departs Friday at noon from platform four.','--tag','release','--tag','travel')).id
$m2 = (Khem @('mem','add','semantic','The release train uses platform four for Friday departures.','--tag','release')).id
$m3 = (Khem @('mem','add','semantic','The backup window starts at 02:00 and finishes at 03:00.','--tag','ops')).id
$m4 = (Khem @('mem','add','semantic','The backup window starts at 02:00 and finishes at 04:00.','--tag','ops')).id
$m5 = (Khem @('mem','add','semantic','Espresso needs a fine grind and a short extraction.','--tag','coffee')).id
$m6 = (Khem @('mem','add','semantic','The northern line connects to the central station.','--tag','travel')).id

$eRelease = (Khem @('entity','add','Release train','--type','concept')).id
$ePlatform = (Khem @('entity','add','Platform four','--type','place')).id
$eBackup = (Khem @('entity','add','Backup window','--type','concept')).id
$eNorth = (Khem @('entity','add','Northern line','--type','place')).id
$eCentral = (Khem @('entity','add','Central station','--type','place')).id
$m7 = (Khem @('mem','add','semantic','Station transfer plan for the northern line.','--tag','travel')).id
$m8 = (Khem @('mem','add','semantic','Station transfer plan for the central station.','--tag','travel')).id
Khem @('entity','link', $m7, $eNorth) | Out-Null
Khem @('entity','link', $m8, $eCentral) | Out-Null

# Disconnected entities with text-related memories: a related row exists but
# the graph search must honestly find no path.
$eAlpha = (Khem @('entity','add','Alpha topic','--type','concept')).id
$eBeta = (Khem @('entity','add','Beta topic','--type','concept')).id
$m9 = (Khem @('mem','add','semantic','Quarterly ledger reconciliation procedure.','--tag','finance')).id
$m10 = (Khem @('mem','add','semantic','Quarterly ledger reconciliation checklist.','--tag','finance')).id
Khem @('entity','link', $m9, $eAlpha) | Out-Null
Khem @('entity','link', $m10, $eBeta) | Out-Null

# A memory with nothing to relate to: the related panel must show its empty state.
$eSolo = (Khem @('entity','add','Solo topic','--type','concept')).id
$m11 = (Khem @('mem','add','semantic','A completely unique sentence about nothing else.','--tag','solo')).id
Khem @('entity','link', $m11, $eSolo) | Out-Null

# Enough rows to exercise entity-memory paging (page size 50) and
# related-knowledge paging (page size 10).
$bulk = @()
for ($i = 0; $i -lt 55; $i++) {
    $id = (Khem @('mem','add','semantic',("Release train platform note {0}: the Friday departure uses platform four." -f $i),'--tag','release')).id
    Khem @('entity','link', $id, $eRelease) | Out-Null
    $bulk += $id
}
for ($i = 0; $i -lt 12; $i++) {
    Khem @('mem','add','semantic',("The release train departs Friday at noon from platform four, revision {0}." -f $i),'--tag','release') | Out-Null
}

foreach ($pair in @(
    @($m1, $eRelease), @($m1, $ePlatform),
    @($m2, $eRelease), @($m2, $ePlatform),
    @($m3, $eBackup), @($m4, $eBackup),
    @($m6, $eNorth), @($m6, $eCentral)
)) {
    Khem @('entity','link', $pair[0], $pair[1]) | Out-Null
}

Khem @('rel','add', $eRelease, 'uses', $ePlatform, '--confidence','0.8','--source-memory', $m1) | Out-Null
Khem @('rel','add', $eNorth, 'connects_to', $eCentral, '--confidence','0.7','--source-memory', $m6) | Out-Null
Khem @('rel','add', $eBackup, 'scheduled_with', $eRelease, '--confidence','0.5','--source-memory', $m3) | Out-Null

$scan = Khem @('knowledge','quality','scan','--near-threshold','0.4')
$issue = $scan.issues | Where-Object {
    $ids = @($_.memoryIds)
    ($ids -contains $m3) -and ($ids -contains $m4)
} | Select-Object -First 1
if (-not $issue) { throw 'no quality issue for the backup window pair' }

Khem @('knowledge','quality','supersede', $issue.id, '--by', $m4, '--superseded', $m3, '--note','backup window corrected') | Out-Null

[pscustomobject]@{
    vault = $vault
    m1 = $m1; m2 = $m2; m3 = $m3; m4 = $m4; m5 = $m5; m6 = $m6; m7 = $m7; m8 = $m8
    m9 = $m9; m10 = $m10; m11 = $m11
    alpha = $eAlpha; beta = $eBeta; solo = $eSolo
    release = $eRelease; platform = $ePlatform; backup = $eBackup
    north = $eNorth; central = $eCentral
    issue = $issue.id
} | ConvertTo-Json | Set-Content -Encoding utf8 (Join-Path $OutputDir 'seed.json')
Get-Content (Join-Path $OutputDir 'seed.json')
