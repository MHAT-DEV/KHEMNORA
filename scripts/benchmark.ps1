# Runs the Phase 9 scale harness with explicit, reproducible parameters.
#
#   pwsh -File scripts/benchmark.ps1 -Memories 100000 -Repeats 5
#   pwsh -File scripts/benchmark.ps1 -Memories 10000 -Encrypted
#   pwsh -File scripts/benchmark.ps1 -Memories 1000000 -TempRoot G:\tmp\khem-bench
#
# Synthetic data only. The harness prints its own metrics; this script exists
# so the environment variables and build profile are never guessed.

param(
    [ValidateSet(1000, 10000, 100000, 1000000)]
    [int]$Memories = 10000,
    [int]$Repeats = 5,
    [switch]$Encrypted,
    [switch]$ModelSwitch,
    [switch]$Ann,
    [string]$TempRoot
)

$ErrorActionPreference = "Stop"

$previousTemp = $env:TEMP
$previousTmp = $env:TMP
try {
    if ($TempRoot) {
        New-Item -ItemType Directory -Force $TempRoot | Out-Null
        $env:TEMP = $TempRoot
        $env:TMP = $TempRoot
    }
    $env:KHEMNORA_BENCH_MEMORIES = "$Memories"
    $env:KHEMNORA_BENCH_REPEATS = "$Repeats"
    $env:KHEMNORA_BENCH_ENCRYPTED = if ($Encrypted) { "1" } else { "0" }
    $env:KHEMNORA_BENCH_MODEL_SWITCH = if ($ModelSwitch) { "1" } else { "0" }
    $env:KHEMNORA_BENCH_ANN = if ($Ann) { "1" } else { "0" }

    Push-Location (Split-Path $PSScriptRoot -Parent)
    try {
        cargo test --release -p khemnora-core --test scalability scale_stress_harness -- --ignored --nocapture
        if ($LASTEXITCODE -ne 0) {
            throw "scale harness failed with exit code $LASTEXITCODE"
        }
    }
    finally {
        Pop-Location
    }
}
finally {
    $env:TEMP = $previousTemp
    $env:TMP = $previousTmp
}
