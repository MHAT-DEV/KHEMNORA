# v0.5.0 readiness matrix

**Candidate:** KHEMNORA 0.4.20 (internal milestone, schema v13)
**Baseline:** 0.4.19 at `bd7d3673a87a606230fefd68914c19d6f8f4aef9`
**Evidence date:** 2026-12-23
**Decision:** **NOT a v0.5.0 release candidate.** No tag, GitHub Release,
installer publication or updater manifest was produced.

Evidence rule: every result below was produced by a 0.4.20 run in this tree.
Older counts are context only and are labelled *historical*; they are not
reused as new evidence.

Status meanings (used exactly):

- **PASS**: implemented and verified by the evidence named in this tree.
- **PARTIAL**: some real evidence exists, but a material part is missing.
- **BLOCKED**: depends on external infrastructure, a disposable machine/user,
  a certificate, or a model that is not available here.
- **NOT TESTED**: possible in principle, but not executed.
- **NOT APPLICABLE**: the requirement does not apply to this product/package.

## P0 gates

| Gate | Status | Evidence (0.4.20) | Remaining limitation / prerequisite | Blocks v0.5.0 |
| --- | --- | --- | --- | --- |
| Secure first launch; no implicit plaintext vault | **PASS** | MSI-payload run: setup shown, no database before consent, encrypted creation is primary; workspace tests cover `open_session` refusing creation | Plaintext creation remains an explicit advanced opt-in | No |
| Encrypted vault creation and recovery key | **PASS** | MSI-payload run: one-time recovery key, encrypted header, key envelope, workspace opens; `vault.rs` tests | None known | No |
| Legacy plaintext detection and conversion | **PASS** | Workspace encryption/migration/backup tests; explicit warning, verified backup, original preserved, interrupted conversion recoverable | Large-vault conversion time is not benchmarked | No |
| Schema version | **PASS** | Latest migration is v13; no migration added in 0.4.20 | None | No |
| Installer isolation guard | **PASS** | `preflight.ps1` exits 2 on this profile and changes nothing; `isolated-lifecycle.ps1` rejects `TheFactoORG`, an existing install and existing vault paths before creating its output directory | None for the guard itself | No |
| Isolated Windows environment established | **BLOCKED** | No Windows Sandbox executable, no interactive disposable VM, no administrator rights (`TheFactoORG`, Windows 11 Pro N for Workstations 10.0.26200) | A disposable interactive Windows VM/Sandbox with administrator rights | Yes |
| Fresh install, uninstall, reinstall runtime | **BLOCKED** | Harness implemented and hardened in `scripts/installer/isolated-lifecycle.ps1`; refuses this profile | Must run in the disposable environment above | Yes |
| Upgrade from previous supported MSI | **BLOCKED** | Harness includes upgrade, interrupted upgrade, retry/repair and rollback to 0.4.19; 0.4.19 MSI is present locally | Same disposable environment | Yes |
| Interrupted install / MSI rollback | **BLOCKED** | Deliberate msiexec termination, vault hashes, retry, repair, rollback and leftover detection are implemented in the harness | **NOT TESTED at runtime**; supervisor process-level rollback is tested separately | Yes |
| MSI payload first-launch E2E | **PASS** | `installer-validation.ps1`: 33 checks, 0 failed, 5 blocked (fresh-install runtime, uninstall, upgrade, NSIS runtime, signed updater). Encrypted setup, recovery key, store/search, restart, vault/audit verify; existing user installation and registry unchanged | Administrative extraction is not a fresh installation | No |
| MSI metadata and upgrade guards | **PASS** | Built 0.4.20 MSI opened read-only: `ProductVersion=0.4.20`, pinned UpgradeCode `{A16574CE-C0A8-55B3-896E-B264A29BAA82}`, ProductCode present; NSIS coexistence guard and downgrade policy in the configured fragments | Static inspection only; upgrade runtime remains blocked | No |
| Packaged Desktop UI Automation | **PASS** | `packaged-tests.ps1` against the MSI payload executable: 33 passed, 0 failed (Explorer paging, connection paths, themes, narrow layout, supersession undo with database/audit verification) | Native OS dialogs are outside UI Automation | No |
| Packaged restart persistence | **PASS** | `restart-persistence.ps1` against the MSI payload executable: 29 checks, 0 failed; two normal closes/reopens, encrypted vault, audit chain, search and byte-equivalent memory record | Settings beyond the isolated vault/WebView path are not separately asserted | No |
| Entity merge and revert | **PASS** | `entity-review.ps1` against the MSI payload executable: 29 checks, 0 failed; alias add/remove, preview, proposal, approval, confirmed apply, restart history, confirmed revert, database/audit verification both directions | Incompatible-type rejection is a backend test, not this UI path | No |
| Updater public key matches signing key | **PASS** | Boolean comparison of the embedded key and the local `.pub` key (decoded): `True`; no key contents printed | Local key presence only; the GitHub secret is not inspectable | No |
| Genuine signed updater artifact | **PARTIAL** | Trust matrix accepted the existing signed 0.2.1 manifest/artifact pair | No new 0.4.20 updater artifact: this session had no signing key, so local bundles produced no `.sig`; in-app update not run | Yes |
| Updater rejection matrix | **PASS** | `updater-lifecycle.ps1 -TrustOnly`: 14 passed, 0 failed, 2 runtime checks blocked. Flipped artifact, modified signature, wrong version, HTTP URL, bad checksum, missing signature and wrong key were all rejected; `release_trust`, `updater_signature` and `updater_download` suites run in the workspace tests | The full GitHub Actions release workflow has not run | No |
| In-app update install and rollback | **BLOCKED** | `updater-lifecycle.ps1` runtime phase is implemented (install, restart, vault continuity, failure injection, supervisor rollback); supervisor rollback is covered by `crates/khemnora-supervisor/tests/rollback.rs` | Needs an installed build, a published signed manifest and a disposable environment | Yes |
| Production Authenticode signing | **BLOCKED** | 0.4.20 MSI/NSIS were built unsigned; only a self-signed development certificate exists; no timestamp authority is reachable. The readiness gate reports BLOCKED, never PASS | Publicly trusted OV/EV certificate with secure key access and a reachable RFC 3161 TSA | Yes |
| Authenticode development tooling | **PARTIAL** | Signing helper refuses to sign without a certificate (gate check passes); strict trust/timestamp verification fails closed | No timestamp and no trusted chain; the GitHub Actions signing path is unexecuted | No |
| Release workflow fail-closed enforcement | **PARTIAL** | `release.yml` still requires Authenticode unless explicitly opted out; new `.github/workflows/readiness.yml` runs the readiness gate | Neither workflow was executed on GitHub Actions in this environment | Yes |

## P1 gates

| Gate | Status | Evidence (0.4.20) | Remaining limitation / prerequisite | Blocks v0.5.0 |
| --- | --- | --- | --- | --- |
| Multilingual text preparation | **PASS** | NFKC applied to derived index and query; Thai/CJK bigram FTS; eight-language retrieval fixture; full-width/decomposed/Hangul tests; `cargo test -p khemnora-core multilingual` passed in the readiness run | Existing vaults need one `khem index --rebuild` | No |
| Multilingual neural retrieval | **BLOCKED** | No multilingual E5 GGUF is installed anywhere on this machine; `scripts/validate-multilingual.ps1` exits 2 without a model | Explicitly outside the v0.5.0 scope (Option B, `docs/MULTILINGUAL.md`); no semantic quality is claimed | No, by the documented scope decision |
| Multilingual documentation | **PASS** | `docs/MULTILINGUAL.md` records the language matrix, v0.5.0 scope decision, model decision and reproducible procedure | UI translations remain AI first passes | No |
| `chrono` unmaintained dependency | **PASS** | Migrated to `jiff`; RFC 3339 compatibility tests; `cargo audit --no-fetch` exits 0 with no warning | None | No |
| Regression suite | **PASS** | Rust 866 passed / 0 failed / 28 ignored in 67 suites; frontend 208 passed in 43 files; Clippy, fmt, doc build and production frontend build pass | `--all-features` was not run: cuda/vulkan/metal need GPU toolchains | No |
| Security review | **PARTIAL** | Threat model and findings updated (K-29); no new independent assessment | No independent penetration test or cryptographic audit | No |

## Executed evidence for 0.4.20

| Command / run | Result |
| --- | --- |
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy --workspace --all-targets -- -D warnings` | PASS |
| `cargo test --workspace` | 866 passed, 0 failed, 28 ignored, 67 suites |
| `cargo doc --workspace --no-deps` | PASS |
| `cargo audit --no-fetch` | PASS, no advisory reported |
| `cargo build --release --workspace` | PASS |
| `npm test` (apps/desktop) | 208 passed in 43 files |
| `npm run build` (apps/desktop) | PASS (tsc + Vite production build) |
| `npx tauri build --bundles msi` / `nsis` (local, unsigned, updater artifacts disabled) | PASS: `KHEMNORA_0.4.20_x64_en-US.msi` and `KHEMNORA_0.4.20_x64-setup.exe` |
| `installer-validation.ps1` | 33 checks, 0 failed, 5 blocked, 0 not tested |
| `packaged-tests.ps1` | 33 passed, 0 failed |
| `restart-persistence.ps1` | 29 checks, 0 failed |
| `entity-review.ps1` | 29 checks, 0 failed |
| `updater-lifecycle.ps1 -TrustOnly` | 14 passed, 0 failed, 2 blocked |
| `check-readiness.ps1 -Mode Development` (full run, before commit) | 22 PASS, 1 FAIL, 9 BLOCKED, 0 NOT TESTED. The single FAIL was `repo.clean` because the milestone changes were uncommitted; it is expected to be PASS after the commit. No mandatory gate was mislabelled. |

One earlier MSI-payload run failed at encrypted creation because the UI click
landed before the setup panel was interactive. The reruns passed, and the
harness now retries that click once instead of reporting a false product
failure.

The standalone `target/release/khemnora-desktop.exe` produced by this mixed
build sequence pointed at the dev URL, so desktop UI automation was run against
the MSI payload executable. That is the packaged binary a user receives, not a
dev build. This does not change the BLOCKED status of installation lifecycle
tests.

## Isolation preflight evidence

`scripts/installer/preflight.ps1` was executed read-only on this machine and
exited 2:

- Session `TheFacto\TheFactoORG`, `administrator=false`, Windows 11 Pro N for
  Workstations 10.0.26200, computer model HUANANZHI.
- The Windows Sandbox executable is absent. Hyper-V services (`HvHost`,
  `vmcompute`) are running but the session is not a detected VM
  (`looks_like_vm=false`).
- An existing KHEMNORA 0.4.0 installation is registered at
  `C:\Users\TheFactoORG\AppData\Local\KHEMNORA`; the vault, WebView and updater
  configuration paths exist.
- `run-isolated.ps1` also refuses: Windows Sandbox is not available.

Nothing was installed, uninstalled, migrated or written to the user's vault by
this preflight. The MSI-payload and UI automation runs used isolated vault
directories and a random in-process `KHEMNORA_MASTER_KEY`, because Windows
Credential Manager returned OS error 8 in this automation session. Production
vaults use Credential Manager; that storage path is covered by unit tests, but
these runs did not exercise it.

## Release risk summary

The application code is in good shape: all Rust and frontend suites pass, the
packaged UI tests pass, and the updater trust gate rejects every tampered
variant tested. The remaining P0 risks are environmental: no disposable
interactive Windows machine for install/uninstall/upgrade/interruption/update
runs, and no publicly trusted Authenticode certificate or timestamp authority.
Additionally, no signed 0.4.20 updater artifact exists yet because no signing
key was supplied to this session. None of these can be honestly claimed as
passed from this machine.

## Remaining blockers for v0.5.0

1. Provision a disposable interactive Windows VM/Sandbox with administrator
   rights, then run `scripts/installer/isolated-lifecycle.ps1
   -ConfirmDisposable -ConfirmDestructive -PreviousMsi <0.4.19 MSI>` and
   `scripts/installer/updater-lifecycle.ps1 -ConfirmDisposable
   -ConfirmDestructive -BaseMsi <old MSI> -ManifestUrl <published signed
   manifest>` (including `-InjectFailure`).
2. Configure a publicly trusted code-signing certificate, secure key access and
   a reachable RFC 3161 timestamp authority; execute the release workflow once.
3. Provide the updater signing key to the build environment and publish a
   signed 0.4.20 updater manifest, so the real in-app update can be tested.
4. Optional only if the multilingual scope changes: install a licensed
   multilingual E5 GGUF and run the measured Thai/English benchmark.

## Continuation run (2026-12-23, after `dc01ef8`)

The Windows host, WSL2 and the existing VMware Ubuntu VM were used in this
continuation. Every number below comes from a run in this tree; nothing is
inherited from the earlier matrix unless explicitly marked historical.

### Windows host

| Check | Result |
| --- | --- |
| `cargo test --workspace` | 866 passed, 0 failed, 28 ignored, 67 suites (affected packages re-run after the fixes) |
| `npm test` (apps/desktop) | 208 passed in 43 files |
| `npm run build` (apps/desktop) | PASS |
| `cargo fmt` / `clippy -D warnings` / `doc` / `audit --no-fetch` / release build | PASS |
| `installer-validation.ps1` on the 0.4.20 MSI payload | 33 checks, 0 failed, 5 blocked |
| `packaged-tests.ps1` against the MSI payload executable | 33 passed, 0 failed |
| `restart-persistence.ps1` | 29 checks, 0 failed |
| `entity-review.ps1` | 29 checks, 0 failed |
| `updater-lifecycle.ps1 -TrustOnly` | 14 passed, 0 failed, 2 blocked |
| Scale harness: 10,000 memories, encrypted, 3 repeats | insert 225/s; search p50 54.5 ms, p95/p99 70.6 ms; FTS p50 1.1 ms; Recall@5/10 0.95, MRR 0.95, NDCG@10 0.95; database 47.2 MB + 23.1 MB WAL; backup 38.1 s; integrity check ok; 22.7 MiB process memory |

The 0.4.20 MSI reports `ProductVersion=0.4.20`,
`UpgradeCode={A16574CE-C0A8-55B3-896E-B264A29BAA82}` and
`ProductCode={8F92F698-DE26-49F9-A08A-E84032094A49}`. SHA256:
MSI `0CFA2E732114817BB7B9D0D6F7F1706589870E5D6639E3A9FAED4CA4ADD1744A`,
NSIS `31C503EE0A68DCF089A678D8918930BAFD1D4CD5FF12C66DAD5B2EE6A4F10932`.
Both are unsigned; the Authenticode gate stays BLOCKED.

### WSL2 and VMware Ubuntu

| Environment | Suites | Passed | Failed | Ignored | Notes |
| --- | --- | --- | --- | --- | --- |
| WSL2 Ubuntu | 53 | 683 | 0 | 6 | no neural feature; 6 loopback tests skipped |
| VMware Ubuntu 26.04 | 57 | 725 | 0 | 27 | default features including llama.cpp |

Details and commands are in `docs/LINUX_TESTING.md`. The six WSL2 skips are
environment-only: an immediate TCP connect after `bind`/`listen` is refused in
this WSL instance, reproduced with a ten-line C program. The same tests pass on
Windows and in the VMware VM. The WSL2 neural build is blocked by missing
clang/cmake and no sudo; the VM received clang, libclang-dev, cmake and
pkg-config. The Linux desktop crate was built in neither environment
(WebKitGTK/GTK absent) and is not a shipped artifact.

### Defects fixed in this continuation

1. Vault-relative import paths accepted `..\..\secret.txt` on Unix; backslash
   separators are now rejected on non-Windows platforms.
2. Supervisor path checks (`app_exe`, snapshot manifest entries) accepted
   Windows-style hostile paths on Unix; they now reject separators and drive
   prefixes explicitly.
3. Model paths stored with Windows separators did not resolve on Linux.
4. The `rollback_rehearsal` example and the multilingual E5 test did not
   compile on non-Windows or without the `neural` feature.
5. The readiness gate could accept stale evidence: installer/updater reports
   were only version-checked, signed artifacts from another version were
   accepted, and a filtered test command that ran zero tests was a PASS. It now
   binds evidence to `version` + `commit`, rejects stale artifacts, requires a
   non-zero test count, and has dependency-free self-tests.

### Repository synchronization

`origin/main` was `bd7d367` (0.4.19) at the start. The local 0.4.20 commit is a
legitimate descendant and was pushed normally with HTTP/1.1 after the default
HTTP/2 transport repeatedly timed out on port 443. The live remote ref was
verified as `dc01ef8` after the push. No tag or GitHub Release exists for
0.4.20 or 0.5.0; the GitHub CLI token is invalid, so the Releases API could not
be queried.

### Remaining blockers (unchanged)

1. No disposable interactive Windows VM/Sandbox with administrator rights, so
   fresh install, uninstall, reinstall, upgrade, interruption, repair and
   rollback cannot be executed safely on the shared host.
2. No signed 0.4.20 updater manifest/artifact and no disposable environment, so
   the real in-app update, restart, vault continuity and injected-failure
   rollback remain BLOCKED. Supervisor rollback unit/integration tests pass.
3. No publicly trusted production Authenticode certificate or reachable RFC
   3161 timestamp authority. Only a self-signed development certificate
   (`CN=KHEMNORA`, thumbprint `56C60645FADB60EB82E984EBF7CB47F8DF656835`)
   exists; the timestamp endpoint was unreachable.

## v0.5.0 verdict

**NOT READY** for a production release decision. Engineering gates are largely
PASS, but mandatory P0 installer lifecycle, in-app updater installation and
production signing gates are BLOCKED. The readiness gate fails closed in
Production mode.

## Not claimed

- No v0.5.0 tag, GitHub Release, installer publication or updater manifest.
- No production Authenticode signature or timestamp.
- No multilingual semantic retrieval result.
- No independent security certification or penetration test.
- No full installer lifecycle E2E, interrupted-MSI recovery at runtime, or
  in-app update/rollback at runtime. The MSI payload test is not a fresh
  install.
