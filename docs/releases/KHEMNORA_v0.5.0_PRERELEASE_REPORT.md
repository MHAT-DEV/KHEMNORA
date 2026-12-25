# KHEMNORA v0.5.0 Pre-release Report

**Release:** KHEMNORA v0.5.0 Pre-release
**Release date:** 2026-12-25
**Release commit:** `45377dfbfdc4db2c119f246ad423fcb908044a49`
**Tag:** `v0.5.0` (annotated tag object `99a61f25d3799a8c53f47d308ccd6454af646708`, peeled commit `45377dfbfdc4db2c119f246ad423fcb908044a49`)
**GitHub Release:** https://github.com/MHAT-DEV/KHEMNORA/releases/tag/v0.5.0
**Release workflow run:** https://github.com/MHAT-DEV/KHEMNORA/actions/runs/51788542479 — completed, success
**Prerelease flag:** `true` (verified through GitHub API after publication)
**Draft:** `false`
**Remote `main` at publication:** `45377dfbfdc4db2c119f246ad423fcb908044a49`

## Version preparation

- Workspace version, desktop crate, Tauri configuration, package manifests and
  `Cargo.lock` all set to `0.5.0`.
- `CHANGELOG.md` has a `## [0.5.0] - 2026-12-25` section used by the release
  workflow for release notes.
- Documentation updated for the `0.5.0` pre-release identity.
- Release workflow gained an explicit `KHEMNORA_RELEASE_PRERELEASE` repository
  variable (used only during this publication and removed afterwards) so a
  non-hyphenated tag can be marked Pre-release with the release name
  `KHEMNORA v0.5.0 Pre-release`.
- Release workflow builds the CLI sidecar before workspace Clippy on a clean
  runner. An initial tag run on `d2a29b3` failed at Clippy because
  `apps/desktop/src-tauri/binaries/khem.exe` did not exist yet; no release had
  been created. The fix was committed as `45377df`, and the tag was recreated
  on that verified commit before publication.

## Artifacts

All assets were downloaded from the published GitHub Release and verified
locally. `scripts/verify-release-trust.ps1` verified the updater manifest,
minisign signatures and checksums for version `0.5.0`.

| Artifact | Platform | Build command | Status | SHA-256 | Signing status | Test status | Limitations |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `KHEMNORA_0.5.0_x64_en-US.msi` | Windows x64 | Tag workflow `Release` (Tauri bundle, NSIS/WiX) | PASS | `cfc3e96c25468ddf3c21292ad12f17ca7db46d9907c4b7a0c351c76be94391ec` | Authenticode: NOT SIGNED; updater `.sig`: verified | Workflow checks passed; installer lifecycle NOT TESTED | Unsigned pre-release; Windows install/uninstall/upgrade lifecycle blocked |
| `KHEMNORA_0.5.0_x64-setup.exe` | Windows x64 | Tag workflow `Release` (Tauri bundle, NSIS) | PASS | `3bfd871ede86ad2558811d0920ea3744fb46bbcb8d81f127bf54ed8c91355355` | Authenticode: NOT SIGNED; updater `.sig`: verified | Workflow checks passed; installer lifecycle NOT TESTED | Unsigned pre-release; Windows install/uninstall/upgrade lifecycle blocked |
| `KHEMNORA_0.5.0_x64_en-US.msi.sig` | Updater signature | Tag workflow `Release` | PASS | `3a3baaab9afcca066db44f7cd35ed64b2c4090c66d51cf7aba1bd30009c8e5bb` | minisign, verified | Verified against configured pubkey | None |
| `KHEMNORA_0.5.0_x64-setup.exe.sig` | Updater signature | Tag workflow `Release` | PASS | `f3859a6fe055661f5549e5262ec7a3ece04d22c72e39cbeafc9b2e296eefc286` | minisign, verified | Verified against configured pubkey | None |
| `latest.json` | Windows x64 updater manifest | Tag workflow `Release` | PASS | `fcbc5bb1e5764abfb5ceeb2aafc0a6c9b168353f6adbd44297470bd3e6c2dc8b` | manifest signature verified | Verified | Unsigned installer payload |
| `khem-v0.5.0-x86_64-pc-windows-msvc.exe` | Windows x64 CLI | `cargo build --release -p khemnora-cli` (readiness gate) | PASS | `28d18259ed7766d472354f9ae2de7d86b95b039f840b4387e4d01a5144e6e10b` | NOT SIGNED | `khem --version` reports `khem 0.5.0` | Unsigned standalone CLI; also bundled as installer sidecar |
| `SHA256SUMS.txt` | Checksums | Release workflow + updated after CLI upload | PASS | `e224e8db892e15c75f7c100ed832919bdaed8e3bc35596e7e29296ae323ca0a8` | n/a | Matches downloaded artifacts | n/a |

The GitHub Release asset list and SHA-256 digests were verified through the
GitHub API after upload, and the release page was re-read after editing the
release notes. The release notes include the same checksums.

## Verification executed on the release candidate

Local readiness gate: `artifacts/readiness-v050-45377df/readiness-development.json`
(commit `45377df`, mode `Development`, exit code 0, verdict `NOT READY` because
blocked production items remain; 21 PASS, 0 FAIL, 10 BLOCKED, 2 NOT TESTED).

| Check | Result | Evidence |
| --- | --- | --- |
| `cargo fmt --all -- --check` | PASS | local gate and release workflow |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | PASS | release workflow |
| `cargo test --workspace` | PASS: 887 passed, 0 failed, 28 ignored, 70 suites | local gate and release workflow |
| Frontend tests (`npm test -- --run`) | PASS: 212 passed, 44 files | local gate and release workflow |
| TypeScript validation | PASS | local gate |
| Frontend production build | PASS | local gate |
| Documentation build (`cargo doc`) | PASS | local gate |
| Rust release build | PASS | local gate and release workflow |
| Release workflow frontend tests and workspace tests | PASS | run `51788542479` |
| Updater trust verification | PASS | `verify-release-trust.ps1 -Version 0.5.0` on downloaded assets |
| Read-only guarantee tests | PASS | included in `cargo test --workspace` (Knowledge Engine suite) |
| Knowledge Engine integration tests | PASS | included in workspace suite |
| Git source validation and secret exclusion tests | PASS | included in workspace suite |
| Snapshot integrity and recovery tests | PASS | included in workspace suite |
| MCP capability enforcement tests | PASS | included in workspace suite |
| Brain Retrieval and provenance tests | PASS | included in workspace suite |
| CLI integration tests | PASS | included in workspace suite |
| Desktop integration tests | PASS | included in workspace suite / frontend suite |
| Windows installer lifecycle | BLOCKED | no disposable Windows environment |
| Windows MSI/NSIS Authenticode verification | NOT TESTED / NOT SIGNED | no production certificate configured |
| Updater runtime install/restart/rollback | BLOCKED | no updater-lifecycle report in this session |
| Linux build | NOT TESTED | release workflow only packages Windows |

### Benchmark summary

From `docs/release-evidence/knowledge-engine-benchmark.json` (synthetic
240-file fixture, 420 symbols, release profile, Windows x86_64):

- Initial index: 7,023.6 ms
- Incremental update (1 added, 1 modified, 1 deleted): 2,199.5 ms
- Cold search (30 queries): 8.96 ms mean
- Warm cache hit: verified
- Read-only probe: passed

Synthetic fixture only; not a claim about arbitrary real repositories.

## Signing status

- Authenticode: **NOT SIGNED** for MSI and NSIS setup
  (`Get-AuthenticodeSignature`: `NotSigned`). No production signing certificate
  was configured in the repository secrets.
- Updater signatures: **SIGNED and verified** (minisign) for MSI and NSIS
  setup; `verify-release-trust.ps1` passed for version `0.5.0`.
- Publication used the release workflow's documented
  `KHEMNORA_ALLOW_UNSIGNED_RELEASE=true` path for a deliberate unsigned
  pre-release. That variable and the temporary prerelease variable were removed
  from the repository after publication.

## Known limitations and platform gaps

- Windows installer/uninstaller lifecycle, upgrade, repair, rollback and
  in-app updater runtime evidence: **BLOCKED** — requires a disposable Windows
  environment and production signing certificate.
- Authenticode signing/timestamp: **BLOCKED**.
- Linux release artifacts: **NOT TESTED / not produced** by the existing
  workflow (Windows-only release job).
- Knowledge Engine uses lexical/regex extraction, hashed embeddings and
  per-instance query caching in this release; AST extraction, pluggable local
  embeddings, retrieval evaluation and shared caching are scheduled for v0.5.1
  development.
- Multilingual neural retrieval is outside the v0.5.0 scope; no model is
  installed and no semantic quality is claimed.
- No primary vault schema change; schema remains v13.

## Classification

| Area | Classification |
| --- | --- |
| Version metadata consistency | PASS |
| Formatting, Clippy, workspace tests, frontend tests/typecheck/build | PASS |
| Knowledge Engine / read-only / provenance / MCP / CLI test suites | PASS |
| Development readiness gate | PASS with BLOCKED production items (0 FAIL) |
| Windows MSI/NSIS artifacts built and integrity-checked | PASS |
| Updater minisign signatures verified | PASS |
| Authenticode signing | BLOCKED / NOT SIGNED |
| Windows installer lifecycle and updater runtime | BLOCKED |
| Linux release build | NOT TESTED |
| GitHub Pre-release publication and remote verification | PASS |

**Phase A verdict: PUBLISHED (unsigned pre-release, with blocked production
qualification items disclosed).**
