# Recovery

KHEMNORA keeps authoritative knowledge in the SQLite vault, separate from the
replaceable application binaries. Recovery is therefore split into two
independent operations:

1. **Application recovery** - reinstall or repair the desktop/CLI binaries.
2. **Vault recovery** - inspect, verify and restore the database.

The `khem` CLI is the independent recovery utility: it does not need the
desktop webview or the Tauri runtime, and it can inspect a vault that the
normal application cannot open.

## Commands

```powershell
# Vault, integrity, schema version and preserved copies
khem recovery status

# Verify a backup without modifying it
khem recovery verify D:\backups\khemnora.db

# Restore a verified backup; the replaced vault is preserved
khem recovery restore D:\backups\khemnora.db --yes

# Export a diagnostic report (JSON)
khem recovery diagnose --to D:\diagnostics\khemnora.json
```

`recovery status` reports the build version, supported schema, whether the
vault is newer than the build, the explicit rollback policy, any interrupted
restore journal, preserved pre-restore vaults, and every pre-migration snapshot
with its verified/unverified state.

`recovery restore` refuses to run without `--yes`, refuses a backup from a newer
schema, refuses while another connection holds the vault, and rolls the previous
vault back if the restored database cannot be migrated. Adding `--json` gives
machine-readable output for every command.

Before an existing vault migrates, `<database>.pre-migrate-v<from>.bak` is
written and verified. Migration re-verifies that snapshot and rejects a corrupt
file or one whose schema is not exactly `v<from>`; it is never overwritten or
deleted. A vault whose schema is newer than the build is refused at open before
any pragma can write.

## Encrypted vaults

When the vault has a key envelope, recovery commands unlock it first (OS
credential store, `KHEMNORA_MASTER_KEY` or `KHEMNORA_RECOVERY_KEY`) and verify
backups with the vault key. `recovery status` reports encryption and envelope
state; if the vault cannot be unlocked it reports that instead of treating the
database as corrupt.

If an encryption migration was interrupted:

```powershell
khem vault status
khem vault recover
```

`vault recover` restores the preserved original when the database is missing,
promotes a pending envelope when the encrypted database was already published,
or retires a pending envelope when the vault is still plaintext. It never
deletes a database. If it reports that manual attention is needed, inspect the
listed files before changing anything.

The desktop shows the same states on first launch and offers the recovery action
in the UI. Closing the app during vault creation cannot produce a plaintext
vault: the key envelope is written before the database, and a leftover state is
reported as interrupted or needs-recovery instead of being overwritten. See
[FIRST_LAUNCH.md](FIRST_LAUNCH.md).

An encrypted backup restored into a vault must use that vault's key. A backup
from a different vault is rejected during verification, before anything is
replaced. The restored audit history may be older than the signed checkpoint;
`khem audit --verify` reports that as a truncation instead of silently
accepting it.

## Data safety rules

- Restoring a backup is **explicit**, never automatic. KHEMNORA never silently
  replaces newer valid user data with an older snapshot.
- `recovery verify` opens the file read-only. An incomplete or corrupt backup is
  rejected, not treated as valid.
- Restore writes a `khemnora.db.restore-journal.json` record before moving the
  old vault aside, writes the new database to a temporary file, verifies it
  (with the vault key when encrypted), then swaps and clears the journal. The
  previous vault (database plus WAL sidecars) is moved aside intact and
  restored on failure.
- Interrupted restores leave either the old vault or the preserved copy in
  place; they never leave the only valid copy half-overwritten. If the
  database is missing while the journal or preserved copy remains, opening the
  vault refuses to create an empty database and `recovery status` reports the
  interrupted restore.
- Application rollback must not be used as an excuse to restore stale vault
  data. Database restore is a separate, user-confirmed decision.
- An older build refuses a vault whose schema is newer before writing. Binary
  rollback never rolls back the database; restore a pre-migration snapshot
  explicitly with a matching build when required.
- Pre-encryption and pre-decryption copies are intentionally preserved and may
  be plaintext or encrypted respectively. Deleting them is a separate user
  action; secure deletion is not claimed.

## ANN index recovery

The ANN index is derived from `memory_embeddings`; it is never required to read
knowledge. Recovery rules:

- A missing, stale, corrupt or model-mismatched index automatically falls back
  to exact search.
- `khem ann status` reports the state; `khem ann verify` checks it.
- `khem ann rebuild` retrains and atomically replaces it; an interrupted
  rebuild rolls back to the previous index.
- `khem ann drop --yes` removes it; memories and embeddings stay.
- Backups contain the index as it was. After restoring an older backup, run
  `khem ann verify`; rebuild if the embedding model changed.

## Knowledge intelligence recovery (schema v7)

- Take a backup before upgrading: `khem backup --to <file>`.
- Migration v7 is additive and transactional. A failed migration rolls back
  and leaves the vault at its previous schema.
- Older builds refuse a vault whose schema is newer than they support.
  Application rollback therefore requires restoring the pre-upgrade backup, not
  an in-place schema downgrade.
- Consolidated memories are archived, not deleted. `knowledge consolidation
  revert <proposal>` restores the recorded before-state only when the target has
  not changed since the merge; otherwise it reports a conflict and changes
  nothing.
- Entity merge reversal is refused when new aliases, links, relationships or
  claims reference the target after the merge.
- A knowledge job records its cursor and processed count. Re-running it resumes
  from the cursor; `knowledge job cancel` stops it without touching completed
  batches.

## Application update recovery

KHEMNORA now implements a supervisor-based rollback for Windows updates. The
supervisor is the same executable, copied to
`%LOCALAPPDATA%\KHEMNORA-Recovery\supervisor\` before an update, so replacing the
installed binaries cannot replace the recovery process. Recovery metadata lives
outside both the installation and the vault.

Update transaction:

1. The updater downloads the signed package and Tauri verifies its minisign
   signature and signed version. Nothing is installed yet.
2. The application takes a hashed snapshot of its installation, records the
   previous and target versions, and starts the detached supervisor.
3. The supervisor waits for the application to exit, then waits for the new
   version to write a health report containing the transaction id, a random
   token, its version and process id.
4. The supervisor holds the healthy process for a stabilization window. A
   crash, wrong version, missing report or timeout triggers rollback.
5. Rollback kills only processes running from the supervised installation,
   verifies the snapshot hashes, stages a copy, swaps the installation directory,
   verifies the restored files, and restarts the previous version.
6. The target version is blocked after a rollback, so the same update cannot
   loop. `khem recovery app clear` removes the block after investigation.
7. A `RunOnce` entry resumes an interrupted transaction after a reboot. The
   transaction lock is a Windows file lock, released by the OS if a process dies.

The vault is not part of this path at all. A binary rollback never restores,
moves or deletes vault data. If the rolled-back build is older than the vault
schema, it refuses to open the vault and leaves it unchanged. Restore the
matching pre-migration snapshot explicitly with `khem recovery restore
<snapshot> --yes`; the binary rollback never chooses database state.

```powershell
# Application installation, transaction and last startup
khem recovery app status

# Finished update transactions
khem recovery app history

# Continue an interrupted recovery (close the desktop app first)
khem recovery app resume

# Restore the previous binaries now; the vault is untouched
khem recovery app rollback --yes

# Forget a blocked target after a rollback
khem recovery app clear
```

The update is refused if the supervisor transaction cannot be prepared. That is
deliberate: an update without a recovery path is not installed.

## What is verified, and what is not

Verified by automated, process-level tests (`crates/khemnora-supervisor/tests/rollback.rs`)
using a real long-running Windows process, real file locks and a real directory
swap:

- healthy version commits;
- a deliberate clean exit during stabilization commits instead of rolling back;
- crash during stabilization rolls back;
- wrong-version health report rolls back;
- hung version is terminated and rolled back;
- tampered snapshot fails rollback without touching the installation;
- concurrent supervisors are refused;
- cancel before installation;
- vault files are unchanged;
- a rolled-back target is blocked.

Not verified yet: a real update from a published GitHub Beta Release, a real
NSIS/MSI installation, restart through the installer, and reboot resume. No Beta
has been published because the GitHub signing secret is not configured.

## Windows limitations

- The NSIS/MSI installers may request user or administrator consent.
- Directory-swap rollback needs write access to the installation's parent
  directory. Per-user NSIS installations normally allow it; a per-machine MSI in
  `Program Files` may require the installer's elevation. In that case rollback
  reports the exact error and keeps the verified snapshot for manual recovery.
- The supervisor restarts the restored application and verifies its startup
  record, but it cannot prove a human sees a working window.
- There is no privileged recovery service, and none is needed: recovery runs
  with the same user privileges as the normal application.
