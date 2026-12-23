# KHEMNORA 0.4.18 - secure first launch and release trust

Internal milestone. No public release, tag or installer publication.

## A. Secure first launch

**Original defect.** A desktop launch with no existing vault created
`%APPDATA%\KHEMNORA\khemnora.db` as a plaintext SQLite database and opened it.
The frontend then wrote knowledge into it.

**Root cause.** `VaultState::open` called `khemnora_core::vault::open_session`,
whose plaintext branch called `Store::open`. `Store::open` creates the database
when it is missing. `AppState::from_default_vault` also opened the default vault
eagerly and `open_vault` doubled as "create". Encryption existed, but the
desktop never chose it.

**New behavior.**

- `open_session` refuses to create a database; it returns a not-found error.
- Startup inspects the vault directory and only auto-opens an existing
  *encrypted* vault. Uninitialized, legacy plaintext and inconsistent states are
  left closed for the setup screen.
- First-launch UI: create encrypted vault (primary), open existing, unlock with
  recovery key or Windows credential, legacy plaintext warning/open/convert,
  and recovery. Plaintext creation is under Advanced and requires an explicit
  acknowledgement in the UI and in the backend.
- Encrypted creation writes the key envelope first, then the encrypted
  database. The recovery key is shown once and must be acknowledged.
- Plaintext vaults are never converted automatically and never replaced.
  Conversion keeps a verified plaintext backup and the original vault, checks
  write access and free space first, and leaves the original usable on any
  failure.
- Interrupted migrations are reported as interrupted/needs-recovery and handled
  by `recover_interrupted`, which never deletes a database.
- The UI state comes from files on disk (`database_encrypted`, key envelope,
  pending envelope), not from a UI flag.

**Evidence.** 22 desktop vault unit tests (including first launch creates
nothing, ciphertext before knowledge, wrong-key rejection, recovery-key unlock,
legacy detection, plaintext confirmation, conversion preservation, interrupted
conversion recovery, missing-envelope detection, startup policy) plus core
vault tests and the packaged first-launch E2E.

## B. Installer lifecycle

**Isolation.** This machine has an existing KHEMNORA install, an encrypted vault
and a WebView profile in the shared user account. It is Windows 11 Pro N, not
elevated; Windows Sandbox and Hyper-V features are not available. No test user
was created. Runtime installer tests are therefore blocked.

**What was actually tested.**

- MSI administrative extraction through Windows Installer into a path with
  spaces, followed by launching the extracted payload with an isolated vault
  and WebView profile (33 checks, 0 failed, 5 blocked).
- Fresh launch: no database is created; encrypted setup succeeds; a memory is
  stored and searched; restart reopens the encrypted vault; database and audit
  chain verify.
- Existing installation executable and uninstall registration are unchanged.

**What is blocked.** Real MSI/NSIS fresh install, uninstall, upgrade, registry
and shortcut changes, uninstall data preservation and installer-level failure
injection. The harness for a disposable machine is in `scripts/installer/`
(`run-isolated.ps1`, `isolated-lifecycle.ps1`, README). Exact prerequisite: a
disposable Windows VM/Sandbox or separate test user with the release MSI (and a
previous MSI for upgrade).

**Rollback.** The updater supervisor is covered by deterministic tests (crash,
wrong version, hang, tampered snapshot, interrupted rollback, vault untouched).
MSI/NSIS-level rollback remains **NOT TESTED**.

## C. Release trust

- `khem-release-trust` verifies `latest.json` entries against the embedded
  minisign public key and a checksum file. 16 tests cover valid, version
  mismatch, missing/empty/invalid signature, wrong key, tampered artifact,
  missing artifact, non-HTTPS URL, missing checksum, checksum mismatch,
  missing checksum source and no Windows platform.
- `scripts/verify-release-trust.ps1` refuses a missing or malformed signing key
  without printing it, and verifies downloaded artifacts before publication.
- The release workflow now builds a **draft**, verifies it, uploads
  `SHA256SUMS.txt` and only then publishes.
- Local verifier run: signed fixture accepted; tampered artifact rejected;
  missing key rejected.
- Signed updater artifact: **BLOCKED** - `TAURI_SIGNING_PRIVATE_KEY` absent.
- Authenticode: **BLOCKED** - no certificate or timestamp authority. See
  `SIGNING.md` for the required order (Authenticode before updater signing).

## D. Packaged desktop E2E

| Workflow | Checks | Result |
| --- | --- | --- |
| First launch from MSI payload (`installer-validation.ps1`) | 33 | 0 failed, 5 blocked runtime paths |
| Entity review merge/revert (`entity-review.ps1`) | 29 | 0 failed |
| Restart persistence (`restart-persistence.ps1`) | 29 | 0 failed |
| General packaged UI Automation (`packaged-tests.ps1`) | 33 | 0 failed |

Entity review covered alias add/remove, candidate discovery, merge preview,
proposal, approval, confirmation, apply, memory/link preservation, restart
history and confirmation-guarded snapshot revert. Database and audit chain were
verified after both apply and revert.

## E. Security

**Threat model additions.** First launch and installer/updater state are now
part of the trust boundary: an empty or inconsistent directory must not be
opened as an empty database, and nothing may become public before updater
signatures and checksums verify.

**Fixes.** K-25 (plaintext first launch), non-creating `open_session`, explicit
plaintext consent, preflight capacity check, draft-before-verify release flow.

**Remaining risks.** Same-user attacker with an unlocked vault; Credential
Manager/PIN compromise; plaintext backups and preserved originals until the
user deletes them; unsigned local installers; no independent audit of SQLite3
Multiple Ciphers; installer runtime untested. No certification or penetration
test is claimed.

## F. Readiness

The full matrix is in `V050_READINESS.md`. Resolved this round: secure first
launch and packaged entity-review merge/revert. Still blocking v0.5.0:
disposable-machine installer E2E, updater signing and signed-updater E2E,
Authenticode plus timestamping, a multilingual model decision, and the
`chrono` decision.

## G. Git

Version 0.4.18. Branch `main`, committed and pushed to `origin/main` in this
round; the exact commit is reported in the session summary. No tag, GitHub
Release or public artifact was created.
