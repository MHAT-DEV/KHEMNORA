# v0.5.0 readiness matrix

**Candidate:** KHEMNORA 0.4.18 (internal milestone, schema v13)
**Baseline:** 0.4.17 at `9d1dbb0b38e0f0cd3c589e7494b5e41fb85756cd`
**Decision:** **NOT a v0.5.0 release candidate yet.** No public release, tag or
installer publication was performed.

Status meanings:

- **PASS**: implemented and verified by the named evidence in this tree.
- **PARTIAL**: some real evidence exists, but a material part is missing.
- **BLOCKED**: depends on external infrastructure, a disposable machine/user,
  or a model that is not available here.
- **NOT TESTED**: locally possible in principle, but not executed.
- **FAIL**: a real defect or security gap was found.

| Area | Status | Evidence | Remaining gap |
| --- | --- | --- | --- |
| SQLite advisory RUSTSEC-2026-0459 | **PASS** | `rusqlite 0.44` / `libsqlite3-sys 0.41`; `cargo audit --no-fetch` reports no vulnerability; runtime version pin in `crates/khemnora-sqlite/tests/encryption.rs` | None for this advisory. |
| `chrono` unmaintained warning | **PARTIAL** | `RUSTSEC-2026-0543` documented; no patched release exists | Migrate to `jiff`/`time`, or record a written long-term acceptance. |
| Secure first launch / no plaintext auto-creation | **PASS** | Desktop startup inspects vault state and shows setup; `open_session` refuses to create; unit tests cover uninitialized, encrypted, legacy plaintext, interrupted and needs-recovery states | Plaintext compatibility remains an explicit advanced opt-in. |
| Encrypted vault creation and recovery key | **PASS** | Key envelope written before the database; recovery key shown once; wrong key rejected; recovery key unlocks (`vault.rs` tests); packaged first-launch E2E | None known. |
| Legacy plaintext detection and conversion | **PASS** | Explicit warning and consent; verified backup and original preserved; capacity/write preflight; interrupted conversion keeps the original usable | Real large-vault conversion time is not benchmarked. |
| Desktop claim-history workflow | **PASS** | `ClaimHistoryPanel.tsx`, Tauri commands, `integrations.rs`, packaged restart E2E undo | None known. |
| Desktop entity-review workflow | **PASS** | `entity-review.ps1`: 29 checks, 0 failed, driving aliases, candidate discovery, preview, proposal, approval, confirmed apply, restart history and confirmed snapshot revert in the packaged UI; DB and audit verified after both directions | Incompatible-type rejection is covered by backend tests, not the packaged UI. |
| Packaged restart persistence | **PASS** | `restart-persistence.ps1`: 29 checks, 0 failed, two normal closes/relaunches | Settings persistence beyond the isolated vault path/WebView profile is not separately asserted. |
| Packaged Desktop UI Automation | **PASS** | `packaged-tests.ps1`: 33 checks, 0 failed against 0.4.18 | Native file dialogs and OS prompts remain outside UI Automation. |
| Installer artifact creation | **PASS** | 0.4.18 MSI (23,465,984 B) and NSIS setup (15,057,687 B) built locally | Unsigned. |
| Packaged first launch from the MSI payload | **PASS** | `installer-validation.ps1`: 33 checks, 0 failed, 5 blocked; administrative extraction, isolated vault/WebView, encrypted setup, store/search, restart and vault verification | Administrative extraction is not a fresh installation. |
| Fresh-install runtime E2E (registry, shortcuts, uninstall registration) | **BLOCKED** | Isolated harness built in `scripts/installer/` | A disposable Windows VM/Sandbox or separate test user is required. |
| Uninstall preserves user data | **BLOCKED** | Documented policy: vault, master credential, recovery material and PATH entry are preserved | Runtime not executed: it would uninstall the only shared-profile installation. |
| Upgrade from the previous supported version | **BLOCKED** | Core migration/backup tests pass; previous MSI exists historically | Runtime not executed: it would overwrite the only shared-profile installation. |
| Installer rollback / interrupted transaction | **PARTIAL** | Supervisor rollback suite: crash, wrong version, hang, tampered snapshot, interrupted rollback idempotence, vault untouched | MSI/NSIS-level failure injection is **NOT TESTED**. |
| Signed updater artifact | **BLOCKED** | Public updater key configured; `TAURI_SIGNING_PRIVATE_KEY` absent; workflow refuses without it | External signing secret and a signed updater E2E. |
| Updater trust rejection matrix | **PASS** | `release_trust.rs` (16 tests), `updater_signature.rs`, `updater_download.rs`, local `khem-release-trust` run accepted the fixture and rejected tampering | The full workflow has not run on GitHub Actions. |
| Authenticode / code signing | **BLOCKED** | Local installers unsigned; `sign-windows.ps1` supports a store certificate | Publicly trusted certificate, timestamp authority and a signing order that precedes updater signing. |
| 1K/10K/100K performance | **PASS** | Measured in 0.4.17 (search p50 2.0/13.7/99.0 ms, Recall@10 0.90/0.95/0.95) | No retrieval change this round, so not rerun; 1M remains **NOT TESTED**. |
| Multilingual E5 model validation | **BLOCKED** | Capability detection, prefixes and Thai/English fixture exist | No multilingual E5 GGUF is installed, or explicitly scope v0.5.0 to English-first embeddings. |
| Vault backup/restore and portability hardening | **PASS** | Corrupted encrypted backup, fresh restore plus audit verification, malformed imports, missing link endpoints, export/import determinism | Physical power loss and multi-hour soak remain untested. |
| Release workflow preflight | **PARTIAL** | Validates tag/version/changelog, now verifies draft artifacts before publication | Not executed on GitHub Actions because no tag or signing secret exists. |
| Security review | **PARTIAL** | First-launch plaintext gap fixed; threat model and risk register updated in `SECURITY.md` | No formal penetration test or certification; installer privileges and Authenticode remain externally blocked. |

## Release blockers for v0.5.0

1. Run installer fresh-install, uninstall and upgrade E2E on a disposable
   Windows VM/Sandbox or separate user, including failure injection.
2. Configure updater signing and execute a signed updater E2E; publish only
   after the draft-verification gate.
3. Configure a publicly trusted code-signing certificate with a reachable
   timestamp authority, in the correct order relative to updater signing.
4. Validate a real multilingual embedding model, or explicitly scope v0.5.0 to
   English-first embeddings.
5. Decide whether to migrate `chrono` or accept its unmaintained status in
   writing.

Resolved since 0.4.17: the plaintext-first-launch gap and the packaged
entity-review merge/revert gap.

## Not claimed

- No v0.5.0 tag, GitHub Release, installer publication or updater manifest.
- No claim that every listed blocker is resolved.
- No signed installer or updater artifact.
- No security certification or penetration-test completion.
