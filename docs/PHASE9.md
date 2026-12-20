# Phase 9 - Security, Encryption & Million-Memory Readiness

Status: **COMPLETE WITH LIMITATIONS**. All four workstreams are integrated and
verified; the residual limits are listed at the end and in
`KNOWN_LIMITATIONS.md`.

Baseline: commit `2f3c8db` on `main`, Phase 8 verified. This report includes only
results produced in this repository. A target is never reported as a result.

## Scope

Four integrated workstreams:

1. Encrypted vault and key lifecycle.
2. MCP authentication, agent identity and authorization.
3. Million-memory scalability, retrieval quality and optimization.
4. Tamper-evident audit and recovery integrity.

Plus integration, documentation, and the full quality gates.

## Architecture changes

| Area | Module | Nature |
| --- | --- | --- |
| Encrypted SQLite | `crates/khemnora-sqlite` | New native crate compiling SQLite3 Multiple Ciphers as the workspace `sqlite3` |
| Vault and keys | `crates/khemnora-core/src/vault.rs` | New: envelope, wrapping, OS credential store, migration, recovery, decrypt |
| Encryption plumbing | `crates/khemnora-core/src/db.rs`, `backup.rs` | Keyed open, rekey, encrypted backup and keyed restore |
| MCP identity | `crates/khemnora-core/src/auth.rs` | New: clients, tokens, capabilities, revalidation |
| MCP enforcement | `crates/khemnora-core/src/mcp.rs` | Principal-bound sessions, attributed audit, deny-by-default |
| Audit integrity | `crates/khemnora-core/src/audit.rs` | New: canonical hash chain, checkpoints, verification, export |
| Scalability | `crates/khemnora-core/src/indexing.rs`, `retrieval.rs` | Dirty-set incremental indexing; full-scope lexical/cue candidates |
| Schema | `migrations/0005_phase9_security_audit.sql` | Additive migration v5 |

No existing storage format, identity model or migration framework was
duplicated. There is one `Store`, one `VaultKeyEnvelope`, one capability model
and one audit chain.

## Agent A - Encrypted vault and key management

Implemented:

- **Storage:** SQLCipher-compatible encrypted SQLite through SQLite3 Multiple
  Ciphers, compiled by `khemnora-sqlite` and linked as the workspace `sqlite3`.
  SQLCipher 4 settings: AES-256-CBC + HMAC-SHA512, raw 32-byte key.
- **Coverage:** all database pages including FTS5, embeddings, revisions,
  graph, audit and metadata; encrypted WAL; memory-only temporary storage.
- **Key hierarchy:** random root secret; database key and audit key derived
  with HMAC-SHA256 domain separation; root wrapped with AES-256-GCM under a
  master key and a recovery key.
- **Master key storage:** Windows Credential Manager on Windows; 0600 key
  file fallback elsewhere. `KHEMNORA_MASTER_KEY` and `KHEMNORA_RECOVERY_KEY`
  for headless use.
- **Lifecycle:** create, unlock, process-exit lock, master rotation, recovery
  key replacement, encrypted backup, keyed restore, full `Store::rekey`.
- **Migration:** verified plaintext backup, pending envelope, in-place rekey of
  a disposable copy, integrity and foreign-key checks, per-table row-count
  comparison, preservation of the original, rollback, and an interrupted
  migration recovery command.
- **Secret hygiene:** redacting `Debug` (including migration outcomes),
  zeroizing key types, owner-only file creation on Unix, no keys in
  configuration, SQLite, logs or argv.
- **Restore safety:** any failure after the current vault is preserved rolls it
  back; the previous vault is never left behind a partially published restore.

Not implemented / limits:

- Linux Secret Service and macOS Keychain integration: the file fallback is
  used instead.
- No online rate limiter for vault unlock: keys are 256-bit and unlock is
  offline; throttling does not change the guessing bound.
- Secure deletion of plaintext remnants is not claimed.
- The SQLite3 Multiple Ciphers C cryptography was not independently audited by
  KHEMNORA.

## Agent B - MCP authentication and agent identity

Implemented:

- **Identity:** each MCP client is a principal with a UUID, unique name,
  capabilities, optional expiry, optional task scope, and creation/rotation/
  revocation timestamps. Each session gets a session id; each operation can
  carry a task id. The actor recorded in the audit chain is
  `mcp:<client-name>`.
- **Credentials:** 256-bit random bearer tokens in the form
  `khem_<client-id>_<secret>`; only SHA-256 hashes are stored; constant-time
  comparison; token from `KHEMNORA_MCP_TOKEN` or a protected
  `KHEMNORA_MCP_TOKEN_FILE`, never argv.
- **Lifecycle:** create, rotate (old token invalid immediately), revoke, grant
  and revoke capabilities; every change is audited.
- **Authorization:** per-tool capability mapping (`read`, `search`, `create`,
  `update`, `delete`, `admin`), client grants bounded by a server policy
  ceiling, deny-by-default for authenticated sessions, explicit legacy
  opt-in for the old allow-all behavior.
- **Propagation:** the client record is re-read on every operation, so
  revocation, expiry, token rotation and capability changes apply to open
  sessions. A rotated token ends the previous session generation.
- **Trust claims:** an authenticated agent needs `admin` to set `verified` or
  `user_provided` verification; it cannot promote its own output.
- **Defaults:** `PermissionPolicy::default()` is deny-all. The unauthenticated
  constructors are explicit legacy/embedded APIs.
- **Attribution:** `last_used_at` is recorded at authentication; the task id is
  re-derived from the client record on revalidation. `KHEMNORA_MCP_TASK` is
  self-asserted by the launching process and is documented as such.
- **Attribution:** every tool call and every denial is appended to the audit
  chain with client, session and task fields.

Not implemented / limits:

- No remote MCP transport exists; stdio is the only transport. A future
  remote transport must enforce transport security and the same token
  boundary.
- Bearer tokens are replayable if stolen until expiry or revocation (K-16).
- Task scope is recorded identity, not a data partition.
- Rate limiting is not meaningful for one-shot local stdio auth; the
  `AuthLimiter` is available for transports with repeated attempts.

## Agent C - Million-memory benchmark and retrieval

Implemented:

- Reproducible ignored harness `scale_stress_harness` in
  `crates/khemnora-core/tests/scalability.rs`, parameterized by
  `KHEMNORA_BENCH_MEMORIES`, `KHEMNORA_BENCH_REPEATS`,
  `KHEMNORA_BENCH_ENCRYPTED` and `KHEMNORA_BENCH_MODEL_SWITCH`.
- Clearly synthetic multilingual dataset: English, Thai, Chinese and mixed
  content, short and long memories, repeated terms, ambiguous shared phrases,
  temporal bounds, tags, memory kinds, entities, relationships and memory links.
- Measurements: insert throughput, graph seed, first/no-op/incremental reindex,
  cold and warm hybrid search percentiles, rerank, graph expansion, isolated
  FTS5-only and dense-scan latency, Recall@5/10, MRR, NDCG@10, integrity check,
  backup duration and size, database/WAL size, index sizes, process CPU and
  memory.
- Optimization: SQLite triggers maintain `index_dirty`, so no-op reindex is
  O(1) and incremental indexing touches only changed memories. Embedding-model
  and index-format changes invalidate through `index_meta`.
- Correctness fix found by the harness: the recency-bounded base candidate set
  excluded exact lexical matches in large vaults. FTS and cue matches are now
  searched across the whole filtered scope and unioned before fusion.

The 1M target completed: 1,000,000 memories in 3,078.6 s wall time. At that
size the isolated dense scan took 2,145 ms while FTS5 took 117 ms, and hybrid
search p50 was 3,913 ms with 438 MiB peak working set. The dense scan is now
measured as the dominant cost, which is the evidence ANN needed.

Not implemented / limits:

- No ANN index was added in this phase. The 1M measurement justifies one as
  follow-up work, but it requires an offline-verifiable dependency and
  index-consistency tests that are not in this change.
- No neural embedding adapter; the hashing embedder remains the only built-in
  model.
- The benchmark is synthetic and single-machine; it is not a public benchmark.

## Agent D - Tamper-evident audit and recovery integrity

Implemented:

- **Record format (schema v1):** event id, timestamp, actor, action, entity
  type/id, canonical JSON detail, client/session/task attribution, previous
  hash and entry hash, with a fixed field order and sorted JSON keys.
- **Chain:** SHA-256 over a domain separator plus the canonical record. The
  singleton chain head advances in the same `BEGIN IMMEDIATE` transaction with
  a compare-and-set, so writers cannot fork the chain.
- **Checkpoints:** HMAC-SHA256 over `{version, seq, head_hash, created_at}`
  stored in the database and in the external `audit.checkpoint` file.
- **Verification:** strictly increasing ids, previous-hash linkage, recomputed
  hashes, chain-head match, `sqlite_sequence` truncation heuristic, checkpoint
  MAC, and the signed prefix checked at its recorded length even after later
  rows are appended. Truncation, rewrite and "behind" states are distinct.
- **Checkpoint discipline:** checkpoints are written only by an explicit,
  pre-verified `khem audit --checkpoint`. No ordinary command re-signs a chain,
  so a rewrite cannot be laundered into a new checkpoint by normal use.
- **Operations:** `khem audit --verify`, `--checkpoint`, `--export`;
  `khem vault verify`.
- **Recovery integration:** restore appends `vault.restored` to the restored
  chain; encryption migration, key rotation, MCP client changes and denials are
  audited. A checkpoint is advanced only when an existing valid checkpoint is
  behind the head; it is never created from nothing or overwritten when ahead
  or invalid.

Threat model:

- Detects modification, middle deletion/reordering, chain-head replacement,
  and tail truncation up to the last checkpoint.
- Does not detect an attacker who holds the vault key and rewrites the chain
  and re-signs the checkpoint, nor truncation after the last checkpoint if the
  attacker also deletes the external checkpoint. The external checkpoint must
  be copied elsewhere for protection against local tampering of both files.

## Integration

The main agent implemented and integrated the four workstreams. Independent
read-only reviews of the encryption, MCP authorization and audit code were
delegated to separate subagents, and a separate agent performed the
repository-wide documentation comparison audit; their findings were applied
before the final gates.

Shared contracts owned by the main agent:

- One migration sequence (v5) containing audit, MCP identity and index
  synchronization.
- One `Vault`/`VaultKeyEnvelope` used by CLI, desktop and recovery.
- One `Capability`/`PermissionPolicy` used by MCP and client records.
- One audit append path used by all store mutations and MCP decisions.

Cross-workstream scenarios verified end to end through the real `khem`
executable (`crates/khemnora-cli/tests/security.rs`):

1. Create an encrypted vault.
2. Unlock it, store memories.
3. Build indexes.
4. Search and read them back.
5. Register an MCP client.
6. Authenticate and call permitted tools.
7. Deny unauthorized tools.
8. Verify audit attribution and checkpoint integrity.
9. Create an encrypted backup.
10. Restore it and keep the replaced vault.
11. Verify restored data.
12. Decrypt and re-encrypt the vault.
13. Revoke a client and observe immediate denial.

Remaining scenario gaps: concurrent authenticated agents through one MCP
process, interrupted migration through the CLI (covered by core tests), and an
encrypted 1M benchmark (encrypted 10K and 100K were measured).

## Benchmarks and methodology

Hardware: Intel Xeon E5-2690 v4, Windows x64, 56 logical processors, 63 GiB
usable RAM as reported by the harness. Release build unless stated.

Dataset: synthetic, seeded through the public API; lengths, languages, tags,
temporals and graph links as described above. Percentiles use repeated queries
(`KHEMNORA_BENCH_REPEATS=5`, 10 query texts = 50 warm samples) and the nearest
rank method.

The 1M row completed. It was measured before two later changes: the early-return
optimization for a no-op reindex and a duplicate-FTS-row dedupe. The 1K/10K/100K
rows use the final code. No number is extrapolated.

| Metric | 1K | 10K | 100K | 1M |
| --- | ---: | ---: | ---: | ---: |
| Insert | 933 ms (1,072/s) | 14.9 s (672/s) | 185.7 s (538/s) | 2,135.4 s (468/s) |
| First reindex | 125 ms | 1.79 s | 20.3 s | 231.6 s |
| No-op reindex | 0.1 ms | 0.1 ms | 0.3 ms | 998 ms* |
| Incremental (100 changed) | 15 ms | 33 ms | 174 ms | 1,161 ms |
| Search cold p50 | 4.4 ms | 40.0 ms | 404.6 ms | 3,932.7 ms |
| Search p50 (50 warm) | 4.4 ms | 38.8 ms | 400.2 ms | 3,912.5 ms |
| Search p95 | 6.1 ms | 60.4 ms | 743.0 ms | 7,712.3 ms |
| Search p99 | 6.1 ms | 63.2 ms | 766.4 ms | 7,806.7 ms |
| Rerank p50 | 11.9 ms | 52.9 ms | 408.9 ms | 4,014.6 ms |
| Graph expand p50 | 3.2 ms | 40.9 ms | 418.2 ms | 3,996.0 ms |
| FTS-only p50 (15) | 0.3 ms | 1.0 ms | 8.7 ms | 116.6 ms |
| Dense-only p50 (3) | 0.6 ms | 20.2 ms | 220.8 ms | 2,145.3 ms |
| Recall@5 / Recall@10 | 0.90 / 0.90 | 0.95 / 0.95 | 0.95 / 0.95 | 0.95 / 0.95 |
| MRR / NDCG@10 | 0.90 / 0.90 | 0.95 / 0.95 | 0.95 / 0.95 | 0.95 / 0.95 |
| Integrity check | 17.6 ms | 170.8 ms | 1.76 s | 17.93 s |
| Backup | 66 ms | 568 ms | 11.1 s | 161.6 s |
| Backup size | 4.60 MB | 40.8 MB | 406.0 MB | 4,064.6 MB |
| Database / WAL | 4.7 / 4.3 MB | 42.7 / 23.7 MB | 426.3 / 211.7 MB | 4,266.8 / 2,073.5 MB |
| FTS index | 0.44 MB | 3.92 MB | 39.0 MB | 390.9 MB |
| Embedding index | 1.37 MB | 13.7 MB | 136.9 MB | 1,368.8 MB |
| Search ledger | 0.14 MB | 1.37 MB | 13.7 MB | 136.9 MB |
| Audit index | 0.78 MB | 6.46 MB | 63.8 MB | 638.2 MB |
| Process CPU | 1.5 s | 17.9 s | 225.2 s | 2,515.6 s |
| Process memory | 12.0 MiB | 16.1 MiB | 54.8 MiB | 438.4 MiB |

\* Measured before the early-return no-op optimization. After it, the 100K
no-op dropped from 96 ms to 0.3 ms; the 1M figure is not re-measured.

Encrypted vault (same dataset and final code, compared with plaintext):

| Metric | Enc 10K | Plain 10K | Enc 100K | Plain 100K |
| --- | ---: | ---: | ---: | ---: |
| Insert | 31.2 s (320/s) | 14.9 s (672/s) | 393.3 s (254/s) | 185.7 s (538/s) |
| First reindex | 2.32 s | 1.79 s | 30.2 s | 20.3 s |
| Incremental (100) | 137.6 ms | 32.7 ms | 478.1 ms | 173.8 ms |
| Search p50 | 143.3 ms | 38.8 ms | 1,464.0 ms | 400.2 ms |
| Search p95 / p99 | 195.2 / 196.2 ms | 60.4 / 63.2 ms | 2,406.6 / 2,415.2 ms | 743.0 / 766.4 ms |
| Recall@10 / MRR | 0.95 / 0.95 | 0.95 / 0.95 | 0.95 / 0.95 | 0.95 / 0.95 |
| Backup | 9.96 s | 0.57 s | 122.0 s | 11.1 s |
| Database size | 43.6 MB | 42.7 MB | 434.4 MB | 426.3 MB |
| Process memory | 16.6 MiB | 16.1 MiB | 56.4 MiB | 54.8 MiB |

Encrypted 1M was not run: it would take roughly an hour of inserts alone, and
no number is extrapolated for it.

Interpretation:

- Dense vector scanning dominates retrieval: at 1M it is 2.15 s of the 3.91 s
  hybrid p50, while FTS5 is 117 ms. This is the measured case for ANN.
- Search latency grows roughly with vault size (100K to 1M: 400 ms to
  3.91 s), consistent with the unbounded-in-N dense scan and the bounded
  candidate pool.
- Memory stays modest (438 MiB at 1M), so memory is not the constraint.
- Encryption costs are real: insert is about 2.1x slower at both 10K and
  100K, search is 3.7x slower, and backup is 11x to 17x slower than plaintext,
  with identical quality. The encrypted vault is the default; the cost is
  documented rather than hidden.
- Phase 8 performance figures were debug builds; these are release builds, so
  the two are not compared directly. Retrieval quality is compared on the same
  evaluation dataset and configuration, where the suite is unchanged.

Raw runs are reproducible with:

```powershell
$env:KHEMNORA_BENCH_MEMORIES = "100000"
$env:KHEMNORA_BENCH_REPEATS = "5"
cargo test --release -p khemnora-core --test scalability -- --ignored --nocapture
```

## Retrieval quality

- Phase 8 baseline (internal): mean recall 1.0 over four hand-built cases
  (English, Thai, Chinese, mixed) at k=5. The same evaluation suite still
  passes unchanged in Phase 9, so there is no silent regression on that set.
- The scale harness measures a different, larger synthetic set against known
  needle ids, with English, Thai, Chinese and mixed content. Recall@10 and
  MRR are 0.95 at 10K, 100K and 1M, and 0.90 at 1K. The misses are exactly the
  memories whose content was deliberately rewritten by the incremental-index
  step (the first 100 ids) while their ids were still used as ground truth:
  two of twenty samples at 1K, one of twenty at larger sizes. They are
  reported, not hidden.
- Ranking determinism is covered by the evaluation suite's repeatability test;
  graph-assisted retrieval and temporal filtering have their own tests.
  Precision is not reported separately by the scale harness.
- No public benchmark comparison is made and none is implied.

## Security findings

New findings are recorded in `SECURITY.md` (K-16 to K-22). The most important
residual risks:

- Bearer-token replay if a token is stolen.
- An attacker with the vault key can forge audit checkpoints.
- Unlocked memory, pagefile and crash dumps are outside the app's control.
- The third-party C cryptography is not independently audited by KHEMNORA.

No critical unresolved data-integrity or security defect is known in the
implemented paths.

## Documentation

Reviewed and updated: `README.md`, `SECURITY.md`, `docs/ENCRYPTION.md`,
`docs/KNOWN_LIMITATIONS.md`, `docs/RECOVERY.md`, `docs/DESKTOP.md`,
`skills/khemnora/SKILL.md`, `design.md`, `planned.md`,
`KHEMNORA_planned_command.txt`, `CHANGELOG.md`,
`crates/khemnora-sqlite/README.md`, and this report.

Non-comparison audit: an independent repository-wide Markdown scan found
prohibited product-comparison references in a visual-reference table in
`design.md` and brand names in `README.md` and `planned.md`. A repeat scan over
Markdown, text, Rust, TypeScript, JSON, TOML, SQL and workflow files found the
same wording in `KHEMNORA_planned_command.txt`. All were removed and replaced
with KHEMNORA-native descriptions; the final scan found none. Technical
dependency names (Rust, SQLite, SQLCipher format, Tauri, React, GitHub Releases,
Windows Credential Manager) remain only as factual attribution.

## Verification

Final gates on this tree:

| Command | Result |
| --- | --- |
| `cargo test --workspace` | 306 passed, 1 ignored (the scale harness), 0 failed (307 listed) |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `cargo fmt --all -- --check` | clean |
| `npm test` (desktop) | 30 passed in 11 files |
| `npm run build` (desktop) | TypeScript check and Vite production build succeeded |
| Local Markdown link check | every relative link resolves |

Focused security suites inside that run: `khemnora-sqlite` encryption (2),
`khemnora-core` encryption (5), auth (9), audit (8), plus the CLI security tests
(3) covering encrypted vault creation, migration, rotation, MCP token
authentication, revocation, audit attribution and checkpoint verification.

## Remaining limitations and next steps

1. Add a neural embedding adapter and evaluate it against the hashing
   baseline before considering ANN.
2. Add ANN indexing next: the 1M dense-scan measurement justifies it. Choose
   an offline-verifiable dependency and add index-consistency tests first.
3. Add an in-app recovery-key prompt for the desktop application.
4. Add OS keyring support for Linux and macOS.
5. Copy audit checkpoints to separately protected storage for stronger
   anti-tampering.
