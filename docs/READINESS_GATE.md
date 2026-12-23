# Release readiness gate

`scripts/release/check-readiness.ps1` collects the evidence needed for a
v0.5.0 release decision. It never creates a release, tag or asset.

```powershell
# Development: no production certificate required, blockers labelled.
./scripts/release/check-readiness.ps1 -Mode Development

# Fast structural pass without tests or production builds.
./scripts/release/check-readiness.ps1 -Mode Development -SkipTests -SkipBuild

# Production: fails closed unless every mandatory gate is PASS.
./scripts/release/check-readiness.ps1 -Mode Production
```

The JSON report defaults to `target/readiness/readiness.json`. Exit codes:

- `0`: Development mode with no mandatory FAIL (blocked items are allowed but
  still printed), or Production mode with every mandatory gate PASS.
- `1`: a mandatory FAIL, or Production mode with any mandatory gate that is
  not PASS.

## Statuses

| Status | Meaning |
| --- | --- |
| PASS | Verified by evidence produced in this tree. |
| FAIL | Executed and failed, or internally inconsistent. |
| BLOCKED | Cannot run here: missing external machine, certificate, model or secret. Never counted as PASS. |
| NOT TESTED | Possible in principle, but skipped or unexecuted in this run. |
| PARTIAL | Some real evidence, but a material part is missing. |
| NOT APPLICABLE | The requirement does not apply to this product or package. |

Production mode treats every non-PASS mandatory status as unresolved. That is
the fail-closed rule: a blocked certificate or VM does not become a code
failure, but it also does not become a release-ready pass.

## Gates

### Repository

| ID | PASS means |
| --- | --- |
| `repo.branch` | HEAD is `main` (Development mode marks another branch PARTIAL). |
| `repo.version` | Workspace Cargo, desktop Cargo, Tauri, package.json and CHANGELOG agree. |
| `repo.clean` | No tracked modification or staged change. Untracked user artifacts are ignored. |
| `repo.secrets` | No tracked `.pfx/.p12/.key/.pem/.jks` and no private-key block. |
| `repo.schema` | The latest migration is v13, so no unexpected schema change shipped. |
| `repo.docs` | The required release documents exist. |

### Build and test

| ID | PASS means |
| --- | --- |
| `build.fmt` | `cargo fmt --all -- --check`. |
| `build.clippy` | `cargo clippy --workspace --all-targets -- -D warnings`. |
| `build.rust-tests` | `cargo test --workspace`; counts are recorded in the report. |
| `build.frontend-tests` | `npm test` in `apps/desktop`; a run that reports zero passing tests is FAIL. |
| `build.typescript` | `npx tsc --noEmit`. |
| `build.doc` | `cargo doc --workspace --no-deps`. |
| `build.audit` | `cargo audit --no-fetch` (BLOCKED if cargo-audit is absent; `-FetchAudit` fetches the advisory database in CI). |
| `build.frontend-production` | `npm run build` (TypeScript plus Vite production bundle). |
| `build.release` | `cargo build --release --workspace`. |
| `gate.self-tests` | `scripts/release/readiness-gate.tests.ps1` passes; it covers evidence provenance, test-count parsing, malformed reports, directory paths, evidence hashing, report shape and status resolution. |

`-SkipTests` and `-SkipBuild` turn these into NOT TESTED instead of silently
omitting them.

### Release trust

| ID | PASS means |
| --- | --- |
| `trust.updater-tests` | The workspace Rust tests passed, which include the updater signature, download and release-trust suites. |
| `trust.real-artifact` | `khem-release-trust` accepts an existing signed manifest/artifact/checksum/config set. |
| `trust.tamper-matrix` | `updater-lifecycle.ps1 -TrustOnly` reports every required tamper case PASS: valid accepted; modified artifact, modified signature, wrong version, HTTP URL, bad checksum, missing signature and wrong key rejected. |

### Installer

| ID | PASS means |
| --- | --- |
| `installer.msi` | An MSI for the current version exists, its own `ProductVersion` matches the candidate, and it is not older than the last commit that changed a build input (`crates`, `apps`, `Cargo.toml`, `Cargo.lock`). |
| `installer.harness` | Installer, updater, shared library and preflight scripts parse. |
| `installer.disposable` | `preflight.ps1` exits 0; a shared profile is BLOCKED with its reasons. |
| `installer.lifecycle` | A committed `isolated-lifecycle-report.json` matches the current version with 0 failed, 0 blocked and the required scenarios PASS. |
| `installer.data-preservation` | That report proves uninstall byte-identity, upgrade preservation and interrupted-install recovery. |

### Windows signing

| ID | PASS means |
| --- | --- |
| `signing.artifact` | Strict Authenticode verification of a current artifact (`-RequireTimestamp -RequireTrusted`). A self-signed or timestamp-less result is BLOCKED. |
| `signing.certificate` | `KHEMNORA_SIGNING_THUMBPRINT` is set; PARTIAL because suitability is not proven here. |
| `signing.unsigned-rejection` | The signing helper refuses to sign without a certificate. |

### Updater runtime

| ID | PASS means |
| --- | --- |
| `updater.runtime` | A committed runtime report shows a real in-app install, restart to the new version and the existing vault reopening. A trust-only report is PARTIAL. |
| `updater.rollback` | The same report proves the supervisor restored the previous version after an injected failure. |

### Multilingual

| ID | PASS means |
| --- | --- |
| `lang.lexical` | Multilingual lexical/normalization tests pass. |
| `lang.neural-model` | A multilingual E5 GGUF is installed (non-mandatory P1). |
| `lang.semantic-evidence` | A measured multilingual semantic benchmark exists (non-mandatory P1; currently BLOCKED). |
| `lang.scope-decision` | `docs/MULTILINGUAL.md` records the v0.5.0 retrieval scope decision. |

## Evidence inputs

The installer and updater gates read optional reports from
`docs/release-evidence/` or from `-InstallerReport` / `-UpdaterReport`. Missing
reports are BLOCKED. Never edit a report to change a status; rerun the harness.

Every evidence report is bound to the candidate identity recorded in the JSON
report (`version` and `commit`):

- a report for another version or commit is **FAIL**: it is stale evidence,
  even if every check inside it passed;
- a report without a recorded commit is **BLOCKED**: rerun the harness so the
  provenance is written;
- a missing report is **BLOCKED**.

The installer and updater harnesses write `version` and `commit` into their
reports. `trust.real-artifact` follows the same rule: signed artifacts for a
different version are BLOCKED, never accepted as current evidence.

A filtered test command is only PASS when at least one test actually passed.
`cargo test <filter>` exits 0 when the filter matches nothing, so the gate
parses the `test result:` lines and fails a zero-test run.

Reports are read without throwing: a directory, unreadable file or malformed
JSON is FAIL, a missing file is BLOCKED. `Test-EvidenceShape` rejects missing
fields, unparseable or reversed timestamps, a scenario count that disagrees
with `checks`, inflated pass counts, an exit code inconsistent with the
counters, and duplicate check names. Every assessed report's SHA-256, size and
modification time are recorded in the readiness JSON, together with the hashes
of the gate scripts and the host environment. A hash recorded beside the
evidence is provenance, not a signature: it shows which bytes were assessed,
not who produced them.

The status resolver only returns PASS when provenance matches and there are no
failures. A candidate-matched report that records failures is FAIL, never
PASS. In Development mode a fully passing run is labelled
`DEVELOPMENT PASS - NOT A PRODUCTION DECISION`; only Production mode can
return `READY`.

## CI

`.github/workflows/readiness.yml` runs the gate on Windows for pull requests,
pushes to `main` and manual dispatch. The dispatch form chooses Development or
Production and can skip tests or builds. Development mode is the default so a
PR does not require production signing material. The Windows job builds the CLI
sidecar (`apps/desktop/src-tauri/binaries/khem.exe`) before the gate because the
desktop crate embeds it, and passes `-FetchAudit` so `cargo audit` has an
advisory database on a fresh runner. A second `linux-core` job runs
`cargo test -p khemnora-core -p khemnora-sqlite -p khemnora-supervisor
--no-default-features` on `ubuntu-latest`; it does not build the Linux desktop
bundle.

## Limits

- The gate is a release decision aid, not a substitute for the full lifecycle
  runs in a disposable VM.
- It does not validate certificate suitability, private-key access or the
  trusted publisher chain when no production certificate exists; those gates
  stay BLOCKED.
- It does not prove multilingual semantic quality, and it never treats UI
  translation as such proof.
