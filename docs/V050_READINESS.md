# v0.5.0 readiness matrix

**Candidate:** KHEMNORA 0.4.17 (internal milestone, schema v13)
**Baseline:** 0.4.16 at `34fcb15c877867bd84205af2de9b55ded7d74410`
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
| SQLite advisory RUSTSEC-2026-0459 | **PASS** | `rusqlite 0.44` / `libsqlite3-sys 0.41`; `cargo audit --no-fetch` no longer reports it; runtime SQLite 3.54.1 test in `crates/khemnora-sqlite/tests/encryption.rs` | None for this advisory. |
| `chrono` unmaintained warning | **PARTIAL** | `RUSTSEC-2026-0543` documented; no patched release exists | Migration to `jiff`/`time`, or a written long-term acceptance, is still open. Not a 0.4.17 blocker. |
| Desktop claim-history workflow | **PASS** | `ClaimHistoryPanel.tsx`, component tests, Tauri commands, `integrations.rs`, packaged restart E2E undo | None known. |
| Desktop entity-review workflow | **PARTIAL** | `EntityReviewPanel.tsx`, component tests, Tauri commands, `integrations.rs` apply/revert | The merge apply/revert path has automated backend tests, but was not driven through the packaged UI. |
| Packaged restart persistence | **PASS** | `scripts/ui-automation/restart-persistence.ps1`: 29 checks, 0 failed, two normal closes/relaunches of the packaged 0.4.17 executable | Settings persistence beyond the isolated vault path/WebView profile is not separately asserted. |
| Packaged Desktop UI Automation | **PASS** | `scripts/ui-automation/packaged-tests.ps1`: 33 checks, 0 failed against 0.4.17 | Native file dialogs and OS prompts remain outside UI Automation. |
| Installer artifact creation | **PASS** | 0.4.17 MSI (20,930,560 B) and NSIS setup (13,385,369 B) built locally | Unsigned. |
| Fresh-install runtime E2E | **BLOCKED** | `installer-validation.ps1` extracts the MSI payload through Windows Installer into a path with spaces and launches it | A disposable Windows user or machine is required; the shared profile has an existing KHEMNORA install. |
| First-launch vault encryption | **FAIL** | Fresh launch from the installer payload creates `khemnora.db` with a plaintext SQLite header | Desktop auto-creates a plaintext vault when none exists. Fix needs a first-run encrypted-vault/recovery-key UX. |
| Uninstall preserves data | **NOT TESTED** | - | Would uninstall the only shared-profile installation. |
| Upgrade from previous version | **NOT TESTED** | Core migration/backup tests pass | Installer-level upgrade would overwrite the only shared-profile installation. |
| Signed updater artifact | **BLOCKED** | Public updater key is configured; `TAURI_SIGNING_PRIVATE_KEY` is absent and the workflow refuses without it | External signing secret/signing infrastructure. |
| Authenticode/code signing | **BLOCKED** | Local installers are unsigned | Publicly trusted certificate and timestamp authority. |
| 1K performance | **PASS** | p50 2.0 ms, p95 4.4 ms, Recall@10 0.90, 14.4 MiB | - |
| 10K performance | **PASS** | p50 13.7 ms, p95 23.4 ms, Recall@10 0.95, 17.2 MiB | - |
| 100K performance | **PASS** | Search p50 99.0 ms / p95 205.8 ms, Recall@10 0.95, 459 MB database (earlier run: 93.6 / 190.2 ms) | 1M is **NOT TESTED**: estimated tens of minutes and multiple GB, beyond one bounded run here. |
| Multilingual E5 model validation | **BLOCKED** | Capability detection, prefixes and Thai/English benchmark fixture exist; `thai_retrieval.rs` is ignored without `KHEM_E5_MODEL` | No multilingual E5 GGUF is installed. No substitute model result is claimed. |
| Vault backup/restore and portability hardening | **PASS** | New tests for corrupted encrypted backup, fresh restore plus audit verification, malformed import references/revisions, missing link endpoints, path-like ids, export/import determinism | Physical power-loss and multi-hour soak remain untested. |
| Release workflow preflight | **PARTIAL** | Workflow validates tag/tauri/package/workspace versions, changelog section, formatting and Clippy; checksums are published | It has not been executed on GitHub Actions because no tag was created. |
| Security review | **PARTIAL** | Threat-model summary and focused dependency/IPC/path/confirmation review | No formal penetration test or certification; the plaintext-first-launch gap is open. |

## Release blockers for v0.5.0

1. Fix the desktop first-launch plaintext vault creation, with a recovery-key
   flow that does not silently discard the only recovery material.
2. Run installer fresh-install, uninstall, and upgrade E2E on a disposable
   Windows user or machine.
3. Configure updater signing and a publicly trusted code-signing certificate
   with a reachable timestamp authority.
4. Validate a real multilingual embedding model, or explicitly scope v0.5.0 to
   English-first embeddings.
5. Run the packaged entity merge/revert workflow and a full-vault-copy upgrade
   test.
6. Decide whether to migrate `chrono` or accept its unmaintained status in
   writing.

## Not claimed

- No v0.5.0 tag, GitHub Release, installer publication or updater manifest.
- No claim that every listed blocker is resolved.
- No claim of security certification or complete multilingual support.
