#Requires -Version 5.1
<#
.SYNOPSIS
    Reproducible multilingual embedding validation.

.DESCRIPTION
    Runs the existing opt-in multilingual E5 test only when a compatible GGUF
    embedding model is actually present. Without a model it prints BLOCKED and
    exits 2: translation strings alone are not evidence of multilingual
    semantic retrieval.

    The model is never downloaded or bundled by this script.

.PARAMETER Model
    Path to a GGUF embedding model. Defaults to KHEM_E5_MODEL, then to the
    first multilingual model under KHEMNORA_MODEL_DIR.

.EXAMPLE
    ./scripts/validate-multilingual.ps1 -Model D:\models\multilingual-e5-small.gguf
#>
[CmdletBinding()]
param(
    [string]$Model = $env:KHEM_E5_MODEL
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot

if ([string]::IsNullOrWhiteSpace($Model) -and -not [string]::IsNullOrWhiteSpace($env:KHEMNORA_MODEL_DIR)) {
    $candidate = Get-ChildItem -LiteralPath $env:KHEMNORA_MODEL_DIR -Filter '*.gguf' -File -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -match 'multilingual|e5' } |
        Sort-Object Name |
        Select-Object -First 1
    if ($candidate) { $Model = $candidate.FullName }
}

if ([string]::IsNullOrWhiteSpace($Model) -or -not (Test-Path -LiteralPath $Model)) {
    Write-Host 'BLOCKED: no multilingual E5 GGUF embedding model is available.' -ForegroundColor Yellow
    Write-Host 'Install one explicitly and pass -Model, or set KHEM_E5_MODEL / KHEMNORA_MODEL_DIR.'
    Write-Host 'Nothing was downloaded. Lexical Thai/CJK retrieval tests still run separately.'
    exit 2
}

$model = (Resolve-Path -LiteralPath $Model).Path
$file = Get-Item -LiteralPath $model
Write-Host ("Model: {0} ({1:N0} bytes)" -f $file.Name, $file.Length)
Write-Host 'This runs the real llama.cpp embedding path; output is model-dependent.'

$env:KHEM_E5_MODEL = $model
Push-Location $repo
try {
    cargo test -p khemnora-core --test thai_retrieval multilingual_e5_cross_language_retrieval -- --ignored --nocapture
    $exit = $LASTEXITCODE
}
finally {
    Pop-Location
}
if ($exit -ne 0) {
    Write-Host "Multilingual model validation failed (exit $exit)." -ForegroundColor Red
    exit $exit
}
Write-Host 'Multilingual model validation passed: real E5 benchmark completed.' -ForegroundColor Green
