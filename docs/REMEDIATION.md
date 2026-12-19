# Engineering remediation - 2026-12-19

Scope: reliability, data integrity, backup/restore, migration safety, Thai
search, provenance preservation. This is a record of what was actually changed
and verified, not a plan.

## Executive summary

The repository was already healthy: the baseline `cargo test --workspace` was
green (179 Rust tests), Clippy and rustfmt were clean, and the frontend tests and
production build passed. The audit therefore focused on invariants that tests
did not yet cover, not on rewriting working code.

Seven confirmed weaknesses were fixed:

1. Backup publication was not atomic and an interrupted backup could leave a
   partial destination that blocked every later attempt.
2. There was no vault restore workflow; restore meant copying files by hand,
   with WAL/sidecar risk.
3. Schema state was unchecked: a vault from a newer build or with a
   migration gap could be opened silently, and migrations were not
   integrity-checked before commit.
4. Deleting a memory left its FTS row behind until the next reindex.
5. Thai text without spaces could not match through FTS5.
6. `link_memories` wrote the link and the audit entry without one transaction,
   and audited duplicate links as if they were new.
7. Merging memories did not carry the source's evidence or entity links to the
   surviving memory.

Two documented findings (K-06, K-09 in `SECURITY.md`) were already fixed in the
code; the documentation was corrected rather than the code.

No schema migration was needed: the database stays at schema version 3. The
backup/restore work is an operational migration (preserve, verify, swap,
rollback), not a destructive schema change.

## Baseline

- Git working tree already contained the application icon set from the previous
  task. Those changes were left intact.
- `cargo test --workspace`: 179 passed, 0 failed.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo fmt --all -- --check`: clean.
- `npm test` (desktop): 16 passed.
- `npm run build` (desktop): TypeScript check and Vite build succeeded.

## Confirmed issues and fixes

### 1. Non-atomic, unverified backup publication

- **Problem:** `backup_database` ran `VACUUM INTO <destination>` directly. A
  crash or disk error left a partial file at the final path. Because the
  function refuses to overwrite, every later backup to that path failed. The
  core did not verify what it wrote; only the CLI did.
- **Root cause:** no temporary file, no publish step, no integrity check in the
  owning layer.
- **Solution:** write to a unique hidden temporary file next to the
  destination, verify it read-only (`integrity_check` + `foreign_key_check`),
  fsync it, then publish with a hard link (or a checked rename on filesystems
  without links) so an existing destination is never replaced. A stale
  temporary file from an interrupted run does not block the next one.
- **Files:** `crates/khemnora-core/src/backup.rs`.
- **Tests:** `backup_publishes_atomically_and_leaves_no_temporary_file`,
  `incomplete_or_corrupt_backup_is_rejected`, plus the existing overwrite and
  WAL-concurrency tests.
- **Verification:** passed.

### 2. No safe vault restore

- **Problem:** the only documented restore was copying a backup over
  `khemnora.db` while the app was closed. WAL and `-shm` sidecars could be left
  behind, and the previous vault was not preserved.
- **Root cause:** backup existed, restore was never implemented.
- **Solution:** `backup::restore_database` and `khem restore --from <file>
  --yes`:
  - verifies the source and refuses a schema newer than the build;
  - refuses while another connection holds the vault;
  - moves the current database and its WAL sidecars intact to
    `khemnora.db.pre-restore-<timestamp>`;
  - copies, re-verifies and fsyncs the backup before the swap;
  - migrates the restored vault and rolls the previous vault back on failure.
- **Files:** `crates/khemnora-core/src/backup.rs`,
  `crates/khemnora-cli/src/main.rs`.
- **Tests:** `restore_replaces_vault_and_preserves_previous_one`,
  `restore_rejects_bad_backup_without_touching_vault`,
  `restore_rejects_backup_from_a_newer_schema`,
  `restore_migrates_an_older_backup`,
  `restore_refuses_while_another_connection_holds_the_vault`,
  `failed_restore_puts_the_previous_vault_back`,
  `backup_and_restore_round_trip_requires_confirmation` (CLI).
- **Verification:** passed. Confirmation is required; the previous vault is
  never silently overwritten.

### 3. Migration state and integrity checks

- **Problem:** a vault written by a newer build was accepted (the migration
  loop simply found nothing to do). A migration history with a gap was also
  accepted until a later SQL statement happened to fail. A migration could
  commit a database with broken foreign keys.
- **Root cause:** `migrations::apply` trusted the recorded versions and ran no
  structural checks.
- **Solution:** refuse `current_version > latest_version`, refuse gaps in the
  recorded sequence, force `foreign_keys = ON`, and run `PRAGMA quick_check`
  plus `PRAGMA foreign_key_check` inside each migration transaction before it
  commits. A failure rolls the migration back.
- **Files:** `crates/khemnora-core/src/migrations.rs`.
- **Tests:** `migration_refuses_a_vault_from_a_newer_build`,
  `migration_rejects_a_gap_in_history`,
  `migration_rolls_back_when_foreign_keys_are_broken`, plus all existing
  v1→v3/v2→v3 upgrade tests.
- **Verification:** passed; the broken-FK vault stays at v2 and has no v3
  tables.

### 4. Stale FTS rows after memory deletion

- **Problem:** `memory_fts` has no foreign keys, so deleting a memory left its
  row. Searches filtered it out through the candidate set, but it consumed FTS
  candidate slots until the next reindex.
- **Root cause:** derived FTS cleanup was left entirely to reindexing.
- **Solution:** delete the FTS row in the same transaction as the memory when
  the FTS table exists.
- **Files:** `crates/khemnora-core/src/db.rs`,
  `crates/khemnora-core/src/indexing.rs` (updated test).
- **Tests:** `deleting_a_memory_drops_its_fts_row`.
- **Verification:** passed.

### 5. Thai FTS matching without spaces

- **Problem:** `unicode61` treats a whole Thai run as one token, so a substring
  query could only match through the trigram vector channel.
- **Root cause:** no language-aware preparation for the FTS index or query.
- **Solution:** a small `text` module expands Thai runs into overlapping
  character bigrams on both the index and query sides. Queries use FTS5 phrases
  for multi-character runs and a prefix for a single character. English tokens
  are unchanged. The authoritative memory text is never modified; only derived
  FTS data is. `INDEX_FORMAT_VERSION` was bumped so old FTS rows reindex.
- **Files:** `crates/khemnora-core/src/text.rs` (new),
  `crates/khemnora-core/src/indexing.rs`,
  `crates/khemnora-core/src/retrieval.rs`,
  `crates/khemnora-core/src/lib.rs`.
- **Tests:** `thai_content_is_preserved_and_bigram_indexed`,
  `thai_substring_query_matches_fts_after_reindex`,
  `mixed_thai_english_query_matches`,
  `single_thai_character_query_is_safe`, plus the text-module unit tests.
- **Verification:** passed. This is bigram matching, not linguistic word
  segmentation; false positives remain possible and are documented.

### 6. Non-transactional, over-reported memory links

- **Problem:** `link_memories` inserted the link and then the audit entry on the
  same connection without a transaction; a crash could lose the audit entry. A
  repeated link was audited again as if it had been created.
- **Root cause:** no transaction and no check of the insert result.
- **Solution:** one transaction, check `INSERT OR IGNORE` row count, return the
  stored link and skip the duplicate audit entry when it already existed.
- **Files:** `crates/khemnora-core/src/lifecycle.rs`.
- **Tests:** `repeated_memory_link_is_idempotent_and_audited_once`.
- **Verification:** passed.

### 7. Merge dropped the source's provenance from the survivor

- **Problem:** merging only unioned tags and archived the source. Evidence and
  entity links stayed on the archived memory, so the surviving memory had no
  provenance for the merged knowledge.
- **Root cause:** merge was tag-level only.
- **Solution:** inside the existing merge transaction, copy the source's
  `memory_sources` and `memory_entities` rows to the target. Rows are copied,
  not moved, so the archived source keeps its own trail.
- **Files:** `crates/khemnora-core/src/lifecycle.rs`.
- **Tests:** `merge_memories_preserves_evidence` (extended to attach a document
  source and an entity link).
- **Verification:** passed.

## Already fixed; documentation corrected

- **K-06:** the desktop `delete_memory` command already requires
  `confirm: true`; `SECURITY.md` said it did not.
- **K-09:** `add_document` and `create_relationship` already run the row and the
  audit entry in one transaction; `SECURITY.md` said they did not.

## Deferred with reasons

- **Vault encryption (SQLCipher + OS keyring):** no SQLCipher-enabled SQLite
  build or keyring access in this environment, and no network for the crates.
  The evaluated options, recommended architecture, key lifecycle and exact
  migration/rollback steps are in [`ENCRYPTION.md`](ENCRYPTION.md). No
  unverified encryption code was shipped.
- **Pluggable neural embedding providers (Ollama/OpenAI-compatible):** the
  `Embedder` trait is the seam, but the current provider config is
  chat-completion shaped, and dimensions/model metadata must be validated
  before the index can accept a second provider. This is a feature-sized change,
  not a bug fix. Lexical retrieval continues to work offline.
- **ANN index:** the existing brute-force vector scan is documented and
  benchmarked only up to 1,000 memories. No ANN complexity was added without
  evidence at 10k/100k.
- **Backup rotation, retention and scheduling:** these delete old backups, so
  they need an explicit naming/policy decision. The atomic backup and verified
  restore are the safe foundation.
- **Interactive desktop E2E:** the GUI is verified by the production build and
  component tests, not by interactive use in this environment. The Tauri
  command layer has Rust tests.
- **MCP authentication and input size caps:** MCP is stdio and inherits the OS
  user; K-08 remains accepted.

## Verification after the changes

| Check | Result |
| --- | --- |
| `cargo test --workspace` | 199 passed, 0 failed |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `cargo fmt --all -- --check` | clean |
| `npm test` (desktop) | 16 passed, 9 files |
| `npm run build` (desktop) | TypeScript check + Vite build succeeded |

The previous test count was 179; the new tests cover atomic backup, corrupted and
incomplete backups, restore success and failure, restore under an open
connection, newer/gapped schemas, broken foreign keys during migration, FTS
cleanup, Thai/mixed queries and link/merge provenance.

## Remaining limitations

- No encryption at rest and no OS keyring.
- Lexical hashing embeddings only; no neural provider is wired in.
- No ANN index; exact vector scan grows with the vault.
- Thai FTS uses bigrams, not a dictionary tokenizer.
- No backup scheduling or rotation.
- MCP has no authentication beyond the OS user and no line-size cap.
- The GUI has not been interactively verified here.
- Installers remain unsigned.

## Recommended next priorities

1. Implement encryption using `ENCRYPTION.md`, with a keyring and a verified
   migration that preserves the plaintext vault.
2. Add an embedding-provider configuration with dimension validation and
   re-index-on-model-change, tested against a local stub.
3. Benchmark 10k/100k vector search before considering ANN.
4. Add backup rotation with an explicit, non-destructive retention policy.
5. Add interactive desktop smoke tests if a WebView2-capable CI runner exists.
