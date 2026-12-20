# Changelog

All notable changes to KHEMNORA are recorded here. The version heading must
match `apps/desktop/src-tauri/tauri.conf.json`; the release workflow refuses a
tag that does not.

## [Unreleased]

### Added

- Memory intelligence (`intelligence` module): temporal state (future, active,
  expired, archived), evidence-calibrated confidence, explainable utility and
  freshness scoring, advisory non-destructive decay with explicit archival,
  near-duplicate detection, provenance-complete synthesis and audited
  supersession that preserves the superseded record.
- Ranked retrieval evaluation: Recall@k, Precision@k, MRR and NDCG@k, plus
  `Store::evaluate_retrieval` over reproducible ground-truth cases.
- MCP capability permissions (`read`, `search`, `create`, `update`, `delete`,
  `admin`) enforced per tool, with denied calls recorded in the audit log.
  `KHEMNORA_MCP_CAPABILITIES` configures the policy; the default stays allow-all.
- Vault-relative path validation and containment helpers for imports.
- Schema migration v4: index-only performance indexes for active listing,
  filters, temporal lookups, tag joins, link-type scans and relationship
  provenance. Rollback is a plain `DROP INDEX`.
- Encrypted vaults: SQLCipher-compatible storage through SQLite3 Multiple
  Ciphers, a root secret wrapped by an OS-credential master key and a recovery
  key, domain-separated database/audit keys, encrypted WAL and backups,
  memory-only temporary storage, key rotation, recovery-key replacement and
  explicit plaintext migration/decryption with preserved originals.
- `khem vault status|encrypt|decrypt|recover|rotate|verify`.
- MCP client identities: per-client random tokens stored as SHA-256 hashes,
  capability grants, expiry, revocation, rotation, task attribution and
  immediate revalidation for open sessions. `khem auth client
  create|list|rotate|revoke|grant`.
- Tamper-evident audit chain: canonical versioned records, SHA-256 chaining,
  chain-head compare-and-set, HMAC-SHA256 checkpoints stored in the database and
  in an external file, verification and JSON Lines export.
- Schema migration v5: audit chain columns and tables, MCP clients, index dirty
  set triggers, index metadata.

### Changed

- `khem mcp` now requires a client token; authenticated capability checks are
  deny-by-default. `KHEMNORA_MCP_LEGACY_ALLOW_ALL=1` is an explicit legacy
  opt-in.
- Incremental indexing is dirty-set driven: a no-op reindex is O(1) instead of
  scanning the vault, and embedding-model changes invalidate the index through
  stored metadata.
- Hybrid retrieval searches FTS and cue matches across the whole filtered
  scope, so exact matches are not lost when the vault exceeds the candidate
  pool.

- Chinese, Japanese and Korean text is bigram-indexed for FTS like Thai, so
  unsegmented scripts match substrings without a dictionary.
- Reindexing batches FTS row replacement instead of deleting one memory at a
  time from the unindexed FTS column: a 20,000-memory first reindex dropped from
  98.2 s to 7.2 s.
- Tag orphan cleanup is local to the written memory instead of scanning all tag
  rows on every write.

## [0.2.0-1] - 2026-12-20

First Beta of the 0.2 desktop release. It includes the signed GitHub update
channel and supervised Windows update rollback. Stable users stay on 0.1.0.

### Added

- Supervised Windows updates: a hashed pre-update snapshot, an independent
  supervisor process, startup health and stabilization checks, automatic
  binary rollback, `RunOnce` resume after a reboot, transaction locking and
  retry-loop prevention.
- `khem recovery app status|history|resume|rollback|clear` for inspecting and
  recovering application binaries without touching the vault.

### Changed

- The updater downloads and verifies the signed package first, prepares the
  rollback transaction, and only then starts the installer. If rollback cannot
  be prepared, the update is refused instead of installed unprotected.

## [0.1.0] - 2026-12-19

- Initial Windows release: local-first memory and knowledge vault (SQLite,
  FTS5, graph, hybrid retrieval, context assembly, handoff), `khem` CLI, MCP
  server, Agent API, and the Tauri 2 + React desktop Knowledge OS.
- Verified backups with a preserving restore workflow, forward-only migrations
  with integrity checks, Thai bigram FTS matching, and merge provenance
  preservation.
