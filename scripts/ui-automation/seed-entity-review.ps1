param(
    [string]$Khem = '',
    [string]$Vault = (Join-Path $env:TEMP 'khem-entity-review'),
    [string]$OutputDir = ''
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
if (-not $Khem) { $Khem = Join-Path $repo 'target\debug\khem.exe' }
if (-not $OutputDir) { $OutputDir = $Vault }
New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
if (Test-Path $Vault) { Remove-Item -Recurse -Force $Vault }

function Khem {
    param([string[]]$KhemArgs)
    $out = & $Khem --vault $Vault --json @KhemArgs 2>&1
    if ($LASTEXITCODE -ne 0) { throw "khem $($KhemArgs -join ' ') failed: $($out -join "`n")" }
    $text = ($out -join "`n").Trim()
    if ($text.StartsWith('{') -or $text.StartsWith('[')) { return $text | ConvertFrom-Json }
    return $text
}

& $Khem --vault $Vault init | Out-Null

$source = (Khem @('entity', 'add', 'Zephyr Holdings', '--type', 'organization')).id
$target = (Khem @('entity', 'add', 'Zephyr Holdings Incorporated', '--type', 'organization', '--alias', 'Zephyr Holdings Inc')).id
$m1 = (Khem @('mem', 'add', 'semantic', 'Zephyr Holdings approved the quarterly plan.', '--tag', 'zephyr')).id
$m2 = (Khem @('mem', 'add', 'semantic', 'Zephyr Holdings Incorporated employs the review team.', '--tag', 'zephyr')).id
Khem @('entity', 'link', $m1, $source) | Out-Null
Khem @('entity', 'link', $m2, $target) | Out-Null
Khem @('rel', 'add', $source, 'related_to', $target, '--confidence', '0.9', '--source-memory', $m1) | Out-Null

[pscustomobject]@{
    vault = $Vault
    source = $source
    target = $target
    m1 = $m1
    m2 = $m2
} | ConvertTo-Json | Set-Content -Encoding utf8 (Join-Path $OutputDir 'entity-review-seed.json')
Get-Content (Join-Path $OutputDir 'entity-review-seed.json')
