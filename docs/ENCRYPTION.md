# Vault encryption and key lifecycle

Status: **implemented and tested** (Phase 9, extended in 0.4.18 with secure
first launch). This document describes what the code actually does, what was
verified, and what it does not protect against. First-launch behavior is in
[FIRST_LAUNCH.md](FIRST_LAUNCH.md).

## Storage architecture

KHEMNORA links an encrypted SQLite build supplied by `khemnora-sqlite`: the
SQLite3 Multiple Ciphers amalgamation compiled with the same SQLite features the
rest of the workspace expects (FTS5, JSON, RTREE, column metadata, foreign
keys). Connections are configured for SQLCipher compatibility:

```sql
PRAGMA cipher = 'sqlcipher';
PRAGMA legacy = 4;          -- SQLCipher 4 defaults
PRAGMA key = "x'<64 hex>'"; -- 32-byte raw key, no passphrase KDF
```

This is AES-256-CBC with HMAC-SHA512 authentication (encrypt-then-MAC), the
SQLCipher 4 format. KHEMNORA uses the raw-key form, so key derivation is
KHEMNORA's own audited path rather than SQLCipher's passphrase KDF.

Encrypted: every database page, including memories, documents, entities,
relationships, revisions, tags, embeddings, FTS5 content and shadow tables,
ANN centroids and assignments, audit rows, and the schema. WAL pages are
encrypted before they are written.

Temporary storage is forced to memory (`PRAGMA temp_store = MEMORY`) so
decrypted pages are not spilled into a temporary file. `cipher_memory_security`
is requested so SQLCipher clears freed pages where the build supports it.

Not encrypted: the key envelope (it contains only wrapped secrets), the audit
checkpoint (sequence number, hash and MAC), and any plaintext copy the user
explicitly created. A pre-encryption backup made by `khem vault encrypt` is
plaintext by design; it is kept for rollback and must be removed after
verification.

## Key hierarchy

```
root secret (32 random bytes, never stored in the clear)
├── database key   = HMAC-SHA256(root, "KHEMNORA/db-key/v1")
└── audit key      = HMAC-SHA256(root, "KHEMNORA/audit-key/v1")

root is wrapped twice with AES-256-GCM:
├── master wrap    key = HMAC-SHA256(master key, "KHEMNORA key wrap v1|<vault id>|master")
│                  master key lives in the OS credential store
└── recovery wrap  key = HMAC-SHA256(recovery key, "...|recovery")
                   recovery key is shown once and held by the user
```

Domain separation means the database key cannot verify audit checkpoints and
the audit key cannot open the database. Rotating the master or recovery key
rewraps the same root secret, so existing data and audit checkpoints stay
valid. A future full rekey can rotate the root and call SQLCipher `rekey`; the
low-level `Store::rekey` path is implemented and tested.

The envelope (`khemnora.key`) is JSON with a format version, vault id, master
credential generation id, timestamps and the wrapped copies. It contains no
plaintext key material.

## Where keys live

| Platform | Master key storage |
| --- | --- |
| Windows | Windows Credential Manager, generic credential `KHEMNORA/vault/<generation>` |
| Other platforms | `$LOCALAPPDATA/KHEMNORA/keys` or `$XDG_DATA_HOME/KHEMNORA/keys`, file mode 0600 |

Environment overrides for headless use and tests:

- `KHEMNORA_RECOVERY_KEY` - recovery key, hex or grouped hex.
- `KHEMNORA_MASTER_KEY` - master key, hex.

Keys are never written to `config.toml`, SQLite, logs, audit records or command
arguments. `VaultSecret` implements a redacting `Debug` and zeroizes on drop.

## Lifecycle

| Operation | Command | Behavior |
| --- | --- | --- |
| Create | `khem init` | New vault is encrypted; recovery key printed once |
| Create (desktop) | First-launch setup | Encrypted by default; plaintext only with explicit confirmation |
| Unlock | automatic | Recovery env, master env, then OS credential store |
| Lock | process exit | The key is dropped and zeroized; SQLCipher closes |
| Rotate master | `khem vault rotate` | New credential generation saved first, envelope replaced, old credential deleted |
| New recovery key | `khem vault rotate --new-recovery` | Previous recovery key stops working; new one printed once |
| Verify | `khem vault verify` | Database quick check plus audit chain/checkpoint |
| Migrate | `khem vault encrypt --yes` | Plaintext vault to encrypted, keeping original and backup |
| Recover | `khem vault recover` | Repairs an interrupted migration |
| Decrypt | `khem vault decrypt --yes` | Encrypted to plaintext, keeping the encrypted copy |

There is no long-running "locked" state inside one process: a `Store` either
opened with a key or it did not. A locked vault cannot be read through the
normal storage API; calling `Store::open` on an encrypted file is refused, and
opening a plaintext file with a key is refused too.

### Key loss

- Lost master credential but recovery key available: set
  `KHEMNORA_RECOVERY_KEY` and run the command; then `khem vault rotate` to put a
  new master key in the credential store.
- Lost recovery key but master credential available: run
  `khem vault rotate --new-recovery` and store the new key.
- Lost both: the vault cannot be decrypted. No backdoor exists.
- A preserved encrypted copy keeps needing the key that protected it. Deleting
  a key can deliberately make a preserved copy unrecoverable.

## Migrating an existing plaintext vault

`khem vault encrypt --yes` performs:

1. Refuse if another connection holds the vault, if a key envelope already
   exists, or if an earlier migration left a pending envelope.
2. Check that the vault directory is writable and that the filesystem has room
   for a backup plus an encrypted copy (roughly twice the database size). The
   check runs before any file is written; a failed conversion leaves the
   original untouched.
3. `PRAGMA wal_checkpoint(TRUNCATE)`, `integrity_check` and
   `foreign_key_check` on the source.
4. Write a verified plaintext snapshot
   `khemnora.db.pre-encryption-<timestamp>.backup`.
5. Build a fresh root secret and envelope; save it as `khemnora.key.pending`
   (the master key is already in the credential store or supplied by the
   caller).
6. Copy the checkpointed database to `khemnora.db.encrypted-tmp` and rekey the
   copy in place with the derived database key.
7. Reopen the copy with the key, run integrity and foreign-key checks, apply
   migrations, and compare every table's row count with the source.
8. Rename the original to `khemnora.db.pre-encryption-<timestamp>` (plus
   sidecars), rename the encrypted copy into place, and promote the pending
   envelope.
9. Open the result with the key, migrate and verify. On failure, put the
   original back.

The original is never deleted. If the process crashes, `khem vault recover`
handles the observed states: it restores the preserved original when the
database is missing, promotes the pending envelope when the encrypted database
was already published, or retires a pending envelope when the vault is still
plaintext. Anything it cannot decide is reported for manual action rather than
deleted.

`khem vault decrypt --yes` is the reverse: it decrypts a disposable copy,
verifies it, preserves the encrypted database, swaps in the plaintext copy and
retires the envelope. It intentionally leaves the encrypted copy and the old
credential in place so the decision is reversible.

## Backups and restore

- Backing up an encrypted vault writes an encrypted backup with the same key.
- `khem recovery verify` (and restore) unlock the vault and verify the backup
  with its key before touching anything.
- Audit checkpoints are written only by an explicit, pre-verified
  `khem audit --checkpoint`; no command refreshes them automatically, so a
  rewritten chain cannot be re-signed by ordinary use.
- Restore preserves the replaced vault, refuses while another connection holds
  it, and rolls back if the restored copy cannot be migrated.
- Encrypted backups verified without a key fail; a wrong key fails.
- Backup rotation is manual: KHEMNORA never deletes a backup.

## Threat model and limits

Protected against:

- Offline theft of the database, WAL, backups or a preserved encrypted copy
  without the key material.
- Accidental plaintext leakage through temporary files (memory-only temp
  storage).
- Wrong-key opens: they fail before any write.
- Silent key loss during rotation: the new credential is written before the
  envelope changes.

Not protected against:

- An attacker who controls the OS user session, the credential store and the
  process while the vault is unlocked.
- Memory inspection of an unlocked process, pagefile or hibernation files,
  crash dumps or a debugger.
- Malware, keyloggers or a compromised build.
- Loss of both the master credential and recovery key.
- Plaintext copies the user created (pre-encryption backups, exports,
  `vault decrypt`).
- Traffic analysis of file sizes and access times.

Secure deletion of plaintext remnants is **not claimed**. When a vault is
migrated or decrypted, old files may remain recoverable on the filesystem,
including through WAL sidecars, filesystem journals and SSD wear leveling. The
migration keeps originals on purpose; deleting them is a separate user action.

## Verification

Automated tests cover:

- encrypted store round-trip; wrong key and keyless opens fail;
- a key cannot be silently ignored for a plaintext vault;
- encrypted backup verification with the right key only, and encrypted
  restore;
- rekey preserves data and retires the old key;
- vault create/unlock with master and recovery keys, redacted `Debug`, key
  separation;
- plaintext migration preserves every table and decrypts back;
- interrupted migration recovery;
- desktop first launch creates no vault, encrypted creation is ciphertext from
  the first byte, wrong keys fail, legacy plaintext is identified, conversion
  keeps the backup and original, and interrupted conversion keeps the original
  usable;
- CLI end-to-end vault encrypt/decrypt through the real executable.

The SQLite3 Multiple Ciphers C implementation is third-party code with its own
upstream test suite; KHEMNORA has not independently audited its cryptography.

The ANN index is derived data stored in the same encrypted database. Its
centroids are summaries of embeddings, so it inherits both the vault's
encryption and its exposure model; see `PHASE10.md` for the measured cost of
encrypted ANN retrieval.
