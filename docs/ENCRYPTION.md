# Vault encryption - design and migration plan

**Status: not implemented.** The vault is still a plain SQLite database. This
document records the evaluated options and the exact plan so the change can be
made without breaking existing installations. It does not claim any encryption
today.

## Current state

- One authoritative SQLite file (`khemnora.db`) in WAL mode, opened by
  `rusqlite` with the bundled SQLite.
- No key material exists anywhere in the product. The optional AI API key is
  read from `KHEMNORA_API_KEY` and is unrelated to storage encryption.
- Backups are plain SQLite snapshots. File permissions and OS disk encryption
  (BitLocker, FileVault, LUKS) are the only protection at rest.

## Options evaluated

| Option | Protection | Cost and risk | Verdict |
| --- | --- | --- | --- |
| OS disk encryption only | Whole disk, transparent | Already available; no app change | Keep as the baseline, not sufficient alone |
| SQLCipher through `rusqlite` (`bundled-sqlcipher`) | Full page-level encryption, FTS5 and indexes included | Builds OpenSSL/SQLCipher; needs a new dependency feature and a key source | **Recommended** |
| Application-level field encryption | Only selected columns | FTS, ranking, graph and JSON queries break or leak metadata; every read path must decrypt | Rejected as the primary design |
| Encrypt the file with a separate tool before/after use | At rest only | The app must decrypt to a temporary plaintext file, which defeats the purpose | Rejected |

## Recommended architecture

1. **Cipher:** SQLCipher via `rusqlite`'s `bundled-sqlcipher` feature. The
   `Store` API stays unchanged; only connection opening and the migration
   tooling know about keys.
2. **Key storage:** a random 32-byte key (hex or base64) in the OS key store,
   using the `keyring` crate:
   - Windows Credential Manager
   - macOS Keychain
   - Linux Secret Service (with a clear error when no session bus exists)
   For headless or CI use, `KHEMNORA_VAULT_KEY` may supply the key; it is never
   written to `config.toml` and is redacted from errors.
3. **Config:** only a mode flag, for example `[security] encryption =
   "sqlcipher"`. No key, no password, no recovery secret in the vault
   directory.
4. **Open path:** `Store::open_with_key(path, key)`; `Store::open` keeps working
   for unencrypted vaults. A keyed open of an unencrypted file fails cleanly
   with a "not an encrypted vault" error instead of corrupting it.
5. **Backups:** a backup of an encrypted vault is encrypted with the same key.
   `verify_backup` must accept an optional key. The restore path must verify the
   key before moving the current vault aside.

## Migration from an unencrypted vault

The migration is explicit, reversible until the final swap, and never
overwrites the original:

1. Open the current vault read-write and run `PRAGMA wal_checkpoint(TRUNCATE)`.
2. Refuse if another connection is open (same rule as restore).
3. Create `khemnora.db.encrypted-tmp` with SQLCipher and copy the schema and
   data (`ATTACH ... KEY ...; SELECT sqlcipher_export('encrypted');`).
4. Run `PRAGMA integrity_check` and `PRAGMA foreign_key_check` on the encrypted
   copy, and compare row counts per table with the original.
5. Store the key in the OS key store first. If that fails, delete the temporary
   file and abort.
6. Move the original to `khemnora.db.pre-encryption-<timestamp>` (plus WAL
   sidecars), rename the encrypted copy into place, and open it once with the
   key to verify.
7. On any failure, put the original back and delete the temporary copy.
8. Print the preserved path and require the user to confirm before the original
   is ever removed. Deletion is a separate, explicit action.

Reverse migration (encrypted to plaintext) follows the same steps with a
separate confirmation and a warning that plaintext copies are unprotected.

## Key lifecycle and recovery

- Generate keys with the OS random source; never derive them from a password
  silently.
- The key is shown once for the user to store in a password manager, or a
  user-supplied passphrase can wrap it. Losing the key means losing the vault;
  the UI and CLI must say this before migration.
- Rotate by re-encrypting a verified copy and preserving the previous vault.
- Never log the key, include it in `Debug`, or put it in command history. The
  CLI accepts it from the environment or an interactive prompt, not an
  argument.

## Test plan

- Wrong key fails to open and leaves the file unchanged.
- Correct key round-trips memories, revisions, FTS, embeddings and graph.
- Migration preserves every row count and passes integrity and foreign-key
  checks.
- A failed migration leaves the original vault usable.
- Backup and restore of an encrypted vault; a corrupted encrypted backup is
  rejected.
- Keyring unavailable returns a documented error; the environment-variable
  path still works.
- An unencrypted vault still opens with the current code path (backward
  compatibility).

## Why it is not in this remediation cycle

The build environment has no SQLCipher-enabled SQLite build, no OS keyring
access for automated tests, and no network access to fetch the required crates.
Shipping an unverified encryption path would be worse than shipping none. The
safe portion implemented now is the backup/restore and migration safety that an
encryption migration will depend on.
