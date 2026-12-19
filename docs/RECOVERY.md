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

`recovery restore` refuses to run without `--yes`, refuses a backup from a newer
schema, refuses while another connection holds the vault, and rolls the previous
vault back if the restored database cannot be migrated. Adding `--json` gives
machine-readable output for every command.

## Data safety rules

- Restoring a backup is **explicit**, never automatic. KHEMNORA never silently
  replaces newer valid user data with an older snapshot.
- `recovery verify` opens the file read-only. An incomplete or corrupt backup is
  rejected, not treated as valid.
- Restore writes the new database to a temporary file, verifies it, then swaps.
  The previous vault (database plus WAL sidecars) is moved aside intact and
  restored on failure.
- Interrupted restores leave either the old vault or the preserved copy in
  place; they never leave the only valid copy half-overwritten.
- Application rollback must not be used as an excuse to restore stale vault
  data. Database restore is a separate, user-confirmed decision.

## Application update recovery

The Tauri updater installs a signed package and, on Windows, exits the
application before the installer runs. It has no post-install health-check hook.
This repository therefore does **not** claim automatic binary rollback. A
failed update is recovered by:

1. Re-running the last known-good installer (keep it).
2. Restoring the vault from a verified backup only if the vault itself is
   damaged.
3. Exporting diagnostics with `khem recovery diagnose` before changing files.

Automatic rollback would require an independent launcher that starts the app,
waits for a health signal, and reinstalls the previous version if the signal is
missing. That architecture is not implemented or verified here; claiming it
without a real Windows E2E test would be unsafe.

## Windows limitations

- The NSIS/MSI installers may request user or administrator consent.
- The updater cannot restart a process that has already exited; recovery is a
  manual relaunch or reinstall.
- There is no privileged recovery service, and none is needed: recovery runs
  with the same user privileges as the normal application.
