# First launch and vault setup

KHEMNORA is secure by default. A new installation does **not** create a vault
until the user chooses one, and the primary choice is an encrypted vault.

## What the desktop does at startup

The desktop inspects the vault directory before opening anything:

| Files found | State | What the UI offers |
| --- | --- | --- |
| No database, no key envelope | `uninitialized` | Create encrypted vault (primary), open existing, advanced plaintext creation |
| Encrypted database + `khemnora.key` | `encrypted` | Unlock with recovery key or the Windows credential |
| Plaintext database, no envelope | `plaintextLegacy` | Open as-is, or convert to encrypted storage |
| Pending envelope or migration temp file | `interrupted` | Run recovery; the database is never deleted |
| Files disagree (key without database, database without key, key with plaintext) | `needsRecovery` | Explained state and recovery |

The state is derived from the files on disk, not from a UI flag. A missing
vault returns a `not found` error; the shell never falls through to an empty
plaintext database.

## Creating an encrypted vault

1. The key envelope is created first (`khemnora.key`), with the master key in
   the Windows Credential Manager and a recovery wrap held only by the user.
2. Only then is the encrypted database created and migrated.
3. The recovery key is shown exactly once. The UI requires an explicit "I
   stored the recovery key" confirmation before continuing.
4. The vault is opened and normal work can start.

If the database cannot be opened after the envelope was written, the UI still
shows the recovery key and a warning instead of discarding it. If the app is
closed mid-setup, the next launch reports the leftover files and offers
recovery; nothing is overwritten.

The recovery key is the only way back in if the Windows credential is lost. It
is never written to configuration, logs, the database or disk by KHEMNORA.

## Opening an existing vault

"Open vault" points at any existing vault directory. Encrypted vaults still
need their key; plaintext vaults open only after the legacy warning is shown.
Opening never creates a database.

## Legacy plaintext vaults

An existing plaintext vault is preserved and can still be opened. The UI labels
it as unencrypted and offers conversion:

- conversion is explicit; it is never automatic;
- a verified plaintext backup and the original vault are kept;
- the encrypted copy is verified (integrity, foreign keys, table counts)
  before it replaces the original;
- the recovery key is shown once;
- an interruption leaves the original usable and is handled by recovery.

The original and the backup are never deleted by the conversion. Removing
plaintext copies is a separate user action.

## Plaintext creation (compatibility only)

Plaintext creation is hidden under "Advanced" and requires a checkbox
acknowledging that the vault will not be encrypted at rest. The backend also
rejects an unconfirmed request. This path exists for compatibility, not as a
default.

## Other entry points

- `khem init` creates an encrypted vault by default and prints the recovery
  key once.
- The CLI refuses to open a vault that does not exist; it never creates a
  plaintext database as a side effect.
- The MCP server runs through the CLI and inherits the same rule.
- `khemnora_core::vault::open_session` refuses to create a database. Library
  callers that want a new vault must call `Vault::create` or
  `encrypt_existing_vault` explicitly.

## Verification

- `apps/desktop/src-tauri/src/vault.rs` unit tests: first launch creates
  nothing, encrypted creation writes ciphertext before knowledge, wrong key
  fails, recovery key opens, legacy plaintext is identified and cannot be
  opened with a key, plaintext creation needs confirmation, conversion
  preserves data and keeps both safety copies, interrupted conversion keeps the
  original usable, and an encrypted database without its envelope is flagged.
- `crates/khemnora-core/src/vault.rs`: `open_session` never creates a vault;
  plaintext migration and interrupted-migration recovery.
- Packaged desktop first-launch E2E: `scripts/ui-automation/installer-validation.ps1`
  drives the real executable from the installer payload.
