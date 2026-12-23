# v0.5.0 readiness matrix

**Candidate:** KHEMNORA 0.4.19 (internal milestone, schema v13)
**Baseline:** 0.4.18 at `56e0d011716d007a915db534a3befe63c01da683`
**Decision:** **NOT a v0.5.0 release candidate.** No tag, GitHub Release,
installer publication or updater manifest was produced.

Status meanings (used exactly):

- **PASS**: implemented and verified by the evidence named in this tree.
- **PARTIAL**: some real evidence exists, but a material part is missing.
- **BLOCKED**: depends on external infrastructure, a disposable machine/user,
  a certificate, or a model that is not available here.
- **NOT TESTED**: possible in principle, but not executed.
- **NOT APPLICABLE**: the requirement does not apply to this product/package.

## P0 gates

| Gate | Status | Evidence | Remaining limitation / prerequisite | Blocks v0.5.0 |
| --- | --- | --- | --- | --- |
| Secure first launch; no implicit plaintext vault | **PASS** | Desktop startup inspects vault state; `open_session` refuses creation; unit and packaged first-launch tests | Plaintext creation remains an explicit advanced opt-in | No |
| Encrypted vault creation and recovery key | **PASS** | Envelope written before the database; one-time recovery key; wrong key rejected; recovery key unlocks (`vault.rs` tests) | None known | No |
| Legacy plaintext detection and conversion | **PASS** | Explicit warning/consent, verified backup, original preserved, interrupted conversion recoverable | Large-vault conversion time is not benchmarked | No |
| Schema version | **PASS** | v13 unchanged; no migration added in 0.4.19 | None | No |
| Installer isolation guard | **PASS** | `scripts/installer/preflight.ps1` exits 2 on this shared profile and changes nothing; `run-isolated.ps1` refuses without Windows Sandbox | None for the guard itself | No |
| Isolated Windows environment established | **BLOCKED** | No Windows Sandbox executable, no disposable VM, no administrator rights (`TheFactoORG`, Windows 11 Pro N for Workstations 10.0.26200) | A disposable Windows VM or Windows Sandbox with the installer artifacts | Yes |
| Fresh install, uninstall, reinstall runtime | **BLOCKED** | Harness implemented in `scripts/installer/isolated-lifecycle.ps1`; refuses this profile | Must run in the disposable environment above | Yes |
| Upgrade from previous supported MSI | **BLOCKED** | Harness now uninstalls the current build, installs 0.4.18, creates a vault, upgrades and rechecks data | Same disposable environment; previous MSI is present locally | Yes |
| Interrupted install / MSI rollback | **PARTIAL** | Supervisor rollback suite covers crash, hang, wrong version, tampered snapshot and interrupted rollback | Deliberate msiexec termination and MSI rollback inspection are **NOT TESTED** | Yes |
| MSI payload first-launch E2E | **PASS** | `installer-validation.ps1` on 0.4.19: 33 checks, 0 failed, 4 blocked, 0 not tested. Encrypted setup, recovery key, store/search, restart, vault/audit verify; existing user installation unchanged | Administrative extraction is not a fresh installation | No |
| MSI metadata and upgrade guards | **PASS** | Opened the built 0.4.19 MSI read-only: `ProductVersion=0.4.19`, pinned UpgradeCode, `WIX_UPGRADE_DETECTED`/`WIX_DOWNGRADE_DETECTED` rows and the NSIS coexistence launch condition | Static inspection only; upgrade runtime remains blocked | No |
| Packaged Desktop UI Automation | **PASS** | `packaged-tests.ps1` on 0.4.19: 33 checks, 0 failed, driving the real release binary (Explorer paging, connection paths, themes, narrow layout, supersession undo with database/audit verification) | Native OS dialogs are outside UI Automation | No |
| Packaged restart persistence | **PASS** | `restart-persistence.ps1` on 0.4.19: 29 checks, 0 failed; two normal closes/reopens, encrypted vault, audit chain, search and byte-equivalent memory record | Settings beyond the isolated vault/WebView path are not separately asserted | No |
| Entity merge and revert | **PASS** | `entity-review.ps1` on 0.4.19: 29 checks, 0 failed; alias add/remove, preview, proposal, approval, confirmed apply, restart history, confirmed revert, database/audit verification after both directions | Incompatible-type rejection is a backend test, not this UI path | No |
| Updater public key matches signing key | **PASS** | Decoded `tauri.conf.json` public key equals the local `.pub` key (boolean comparison only; no key contents printed) | Local key presence only; GitHub secret not inspectable | No |
| Genuine signed updater artifact | **PASS** | `KHEMNORA_0.4.19_x64-setup.exe` signed with the real key; `khem-release-trust` accepted it after the package was Authenticode-signed | An installed in-app update is still not run | No |
| Updater rejection matrix | **PASS** | `release_trust.rs` 18, `release_trust_cli.rs` 7, `updater_signature.rs` 3, `updater_download.rs` 10 tests; tamper, wrong key, wrong version, wrong host, missing signature, invalid metadata, checksum mismatch | The full GitHub Actions workflow has not run | No |
| In-app update install and rollback | **NOT TESTED** | Tauri download/verify path is tested against a local stub; supervisor rollback is tested | Needs an installed build in the disposable environment | Yes |
| Production Authenticode signing | **BLOCKED** | Only a self-signed `CN=KHEMNORA` development certificate exists; no timestamp authority is reachable | Publicly trusted OV/EV certificate with secure key access and a reachable RFC 3161 TSA | Yes |
| Authenticode development tooling | **PARTIAL** | 0.4.19 MSI and NSIS signed with the self-signed development certificate; `verify-windows-signature.ps1` confirmed both signers and the updater signature still verified afterwards; strict trust/timestamp verification failed closed | No timestamp (all tried TSAs unreachable) and no trusted chain; the GitHub Actions path is unexecuted | No |
| Release workflow fail-closed enforcement | **PARTIAL** | `release.yml` requires Authenticode unless explicitly opted out, signs during bundling, verifies the draft, then verifies updater trust; YAML parses | Not executed on GitHub Actions: no tag was created and secrets/variables cannot be verified here | Yes |

## P1 gates

| Gate | Status | Evidence | Remaining limitation / prerequisite | Blocks v0.5.0 |
| --- | --- | --- | --- | --- |
| Multilingual text preparation | **PASS** | NFKC applied to derived index and query; Thai/CJK bigram FTS; eight-language retrieval fixture; full-width/decomposed/Hangul tests | Existing vaults need one `khem index --rebuild` | No |
| Multilingual neural retrieval | **BLOCKED** | `multilingual-e5-small` is a curated target with prefixes and capability checks; `scripts/validate-multilingual.ps1` exits 2 without a model | A multilingual E5 GGUF and a measured benchmark run | Yes |
| Multilingual documentation | **PASS** | `docs/MULTILINGUAL.md` records the language matrix, model decision and reproducible procedure | UI translations remain AI first passes | No |
| `chrono` unmaintained dependency | **PASS** | Migrated to `jiff`; RFC 3339 compatibility tests; `cargo audit --no-fetch` reports no warning | None | No |
| Regression suite | **PASS** | Rust 866 passed / 0 failed / 28 ignored in 67 suites; frontend 208 passed in 43 files; Clippy, fmt, doc build and production frontend build pass | `--all-features` was not run: cuda/vulkan/metal need GPU toolchains. Packaged desktop runs are listed separately above | No |
| Security review | **PARTIAL** | Threat model and findings updated (K-26, K-27, K-28) | No independent penetration test or cryptographic audit |

## Isolation preflight evidence

`scripts/installer/preflight.ps1` was executed read-only on this machine and
exited 2:

- Session `TheFacto\TheFactoORG`, `administrator=false`, Windows 11 Pro N for
  Workstations 10.0.26200.
- The Windows Sandbox executable is absent. Hyper-V services are running but
  the session is not a detected VM (`looks_like_vm=false`).
- An existing KHEMNORA 0.4.0 installation is registered at
  `C:\Users\TheFactoORG\AppData\Local\KHEMNORA`; the vault, WebView and updater
  configuration paths exist.
- `run-isolated.ps1` also refuses: Windows Sandbox is not available.

Nothing was installed, uninstalled, migrated or written to the user's vault by
this preflight.

The packaged automation runs used a random in-process `KHEMNORA_MASTER_KEY`
because Windows Credential Manager returned OS error 8 in this automation
session. Production vaults use Credential Manager; that storage path is covered
by unit tests, but this particular packaged run did not exercise it.

## Release risk summary

The release trust chain is materially stronger: the updater gate now checks
checksums, artifact origin, and the version bound into each signature, and a
real signed installer passes it while tampered variants fail. Timestamp
handling no longer depends on an unmaintained crate. Multilingual *lexical*
handling is tested; multilingual *semantic* quality is still unmeasured.

The remaining P0 risks are environmental, not code-level: no disposable
Windows machine for install/uninstall/upgrade verification, and no publicly
trusted Authenticode certificate or timestamp authority. Neither can be
honestly claimed as passed from this machine.

## Remaining blockers for v0.5.0

1. Run `scripts/installer/isolated-lifecycle.ps1` in a disposable Windows
   VM/Sandbox, including fresh install, uninstall data preservation, reinstall,
   upgrade from 0.4.18, and interrupted-install recovery.
2. Configure a publicly trusted code-signing certificate, a secure key
   mechanism and a reachable RFC 3161 timestamp authority; then execute the
   release workflow once.
3. Install a multilingual E5 GGUF and run `scripts/validate-multilingual.ps1`
   (or explicitly scope v0.5.0 to lexical/English-first embeddings).
4. Run a real in-app update and rollback from an installed build.

## Not claimed

- No v0.5.0 tag, GitHub Release, installer publication or updater manifest.
- No production Authenticode signature or timestamp.
- No multilingual semantic retrieval result.
- No independent security certification or penetration test.
- No full installer lifecycle E2E. The MSI payload test is not a fresh install.
