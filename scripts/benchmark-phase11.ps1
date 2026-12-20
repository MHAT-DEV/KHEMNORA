# Runs the Phase 11 knowledge-intelligence performance harness with explicit,
# reproducible parameters.
#
#   pwsh -File scripts/benchmark-phase11.ps1
#   pwsh -File scripts/benchmark-phase11.ps1 -Memories 100000 -Claims 1000
#   pwsh -File scripts/benchmark-phase11.ps1 -Memories 1000000
#
# Synthetic data only. The harness prints its own metrics; this script exists so
# the environment variables and build profile are never guessed.

param(
    [ValidateSet(10000, 100000, 1000000)]
    [int]$Memories = 10000,
    [int]$Claims = 1000
)

$ErrorActionPreference = "Stop"

$env:KHEMNORA_P11_MEMORIES = "$Memories"
$env:KHEMNORA_P11_CLAIMS = "$Claims"

Push-Location (Split-Path $PSScriptRoot -Parent)
try {
    cargo test --release -p khemnora-core --test phase11_performance -- --ignored --nocapture
    if ($LASTEXITCODE -ne 0) {
        throw "Phase 11 harness failed with exit code $LASTEXITCODE"
    }
}
finally {
    Pop-Location
}
