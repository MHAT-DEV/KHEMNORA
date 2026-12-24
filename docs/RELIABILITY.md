# Reliability, Concurrency and First Run (0.4.0)

0.4.0 is a reliability release. It keeps the 0.3.2 learning architecture and
schema v11, and hardens the paths that matter for daily use: concurrent agents,
interrupted work, migration, Thai retrieval, learning safety and startup.

No new database or service was introduced. KHEMNORA remains one local SQLite
vault per installation (SQLCipher-compatible when encrypted).

## Concurrency model

| Property | Behaviour |
| --- | --- |
| Journal | WAL on every connection |
| Readers | Many concurrent readers, including while a writer is active |
| Writers | One SQLite writer at a time; `Store` write transactions use `BEGIN IMMEDIATE` |
| Busy handling | `busy_timeout` defaults to 15 s, tunable with `KHEMNORA_BUSY_TIMEOUT_MS` (1-120 s) |
| Durability | `synchronous=NORMAL`: a power loss can lose the last transaction, not corrupt the database |
| Process model | One `Store` (one SQLite connection) per CLI, MCP or desktop process |
| MCP transport | stdio, one request at a time per server process; concurrency is across processes |
| Stale writes | `update_memory_checked` compares the revision and writes in one immediate transaction |

Supported patterns:

- several agents or CLI processes writing different memories;
- many searches while another process writes;
- desktop and MCP clients on the same vault;
- maintenance in one process while another process reads.

Deliberate limits:

- long maintenance batches can hold the write lock for a batch; other writers
  wait up to the busy timeout and then get a clear "database is locked" error;
- the stdio MCP server is not a multi-threaded request server;
- WAL grows until checkpointing; `Store::checkpoint_wal` folds and truncates it;
- there is no distributed lock or external database server.

Measured concurrency tests:

- 3 CLI writer processes x 4 memories plus one reader process x 6 searches all
  succeeded; 12 memories were present and `vault verify` passed.
- 3 CLI processes updated the same memory from revision 1: exactly one won, two
  were rejected, the memory ended at revision 2 with two revisions.
- 4 in-process connections raced the same checked update: one winner, three
  conflicts, audit head advanced once.
- two MCP servers shared one vault: an update through one was visible to the
  other, and the stale connection's update was rejected.

## Stability fixes

- MCP write failures caused by a client closing the pipe now end the session
  cleanly instead of reporting a server error.
- The optional embedding model is loaded only after MCP authorization.
- Migrations acquire an immediate transaction per migration and re-check the
  recorded version, so two processes cannot apply the same migration twice.
- A pre-migration snapshot is written and verified before an existing vault is
  upgraded.
- `Store` now records its on-disk path for operational commands.
- `checkpoint_wal` gives operators a bounded way to truncate the WAL.
- Working-memory expiry and item pruning are available as a maintenance kind.
- Checked memory updates close the read-check-write race in desktop, CLI and MCP.

Bounded stress tests (not an hours-long soak):

- 300 memories, 60 updates and 300 searches in one vault;
- 25 open/write/checkpoint/close cycles;
- an uncommitted WAL transaction abandoned by a "crashed" writer: reopening
  rolled it back, `quick_check` returned `ok`, and committed data survived.

## Migration reliability

`Store::migration_status` is exposed through `khem components status` and the
runtime component report. `khem init` on an existing vault shows the migration
phase and applies pending migrations.

Properties:

- explicit `schema_migrations` records and a read-only status view;
- newer-vault and history-gap detection before writing;
- `quick_check` preflight before a pending migration of an existing vault;
- each migration runs in its own immediate transaction and is committed only
  after `quick_check` and `foreign_key_check`;
- a failing migration rolls back entirely (tested with an injected failure);
- a verified `<database>.pre-migrate-v<from>.bak` snapshot is written before
  the first pending migration and reused on retry;
- an existing v0.3.2 vault (schema v11) reopens without migration and keeps
  learning history and settings.

Compatibility tested: fresh initialization, v9 -> v11 reapplication,
v10 -> v11 with snapshot, reopened v11 vault, backup/restore, rejected
newer/gapped history.

## First run and components

`khem init` now prints real sequential phases (vault/key, database, migrations,
components) and never a fabricated percentage. JSON output includes the same
component report.

`khem components status [--refresh]` reports:

- core runtime;
- vault database and migration state;
- embedding runtime and model;
- MCP client configuration;
- search indexes;
- knowledge graph/ANN;
- optional AI provider;
- desktop integration (installer-owned).

Each component has `ready`, `fallback`, `missing`, `not_configured` or
`error`, whether it is required, and an actionable next step.

Caching:

- results live in the existing `cognitive_settings` table;
- the fingerprint covers app version, database size/mtime, schema, MCP client
  count, embedding provider/model/path and model file stamp, AI configuration
  and whether `KHEMNORA_API_KEY` is set;
- changing configuration or files invalidates the cache;
- `--refresh` bypasses it;
- transient `error` results are never cached;
- a model file must at least be a readable GGUF header.

The desktop splash shows the actual boot steps (open vault, check runtime
components) and Settings has a Runtime health card with re-check, index repair,
component details and migration state. The MCP server exposes `runtime_status`
as an explicit read tool; ordinary tool calls never install or download
anything.

## Self-learning protection

- Learned multipliers are gated until both positive and negative minimums are
  met.
- Multipliers are clamped and decay toward neutral.
- Pairwise evidence is required; repeated retrieval alone never moves a
  multiplier.
- Contexts are isolated per project/task.
- Every change has a before/after snapshot and can be reverted or reset.
- `memory_learning health` detects ranking collapse (many multipliers at one
  clamp) and one-sided negative evidence.
- A collapsing context is automatically disabled and the fallback is recorded
  in history.
- `memory_learning guard` (also the default in the `retrieval_learning`
  maintenance kind) re-runs the representative evaluation. If Recall@10 or MRR
  falls below the configured thresholds, learned contexts are reset and
  adaptive ranking is disabled.

Measured on the development machine: the built-in adaptive evaluation reports
Recall@10 0.929 -> 0.929 and MRR 0.929 -> 1.000, so the default guard passes.
An impossible threshold in a test forced the documented reset-and-disable path.
This is a small corpus, not statistical proof of general quality.

## Thai retrieval

The 0.3.2 FTS query turned a whole unsegmented run into one phrase, so an
unspaced Thai query that crossed a word or compound boundary matched nothing.
0.4.0 emits overlapping phrase windows and requires a match in both halves of a
long run. The index still stores every bigram; query windows never change the
authoritative text.

Measured with `khem benchmark` (15 queries: 6 Thai, 5 English, 4 mixed) using
the hashing embedder. The v0.3.2 column was measured from a detached worktree at
tag `v0.3.2` with the same corpus.

| Mode / group | Metric | v0.3.2 | 0.4.0 |
| --- | --- | --- | --- |
| Lexical, all | Recall@5 / @10 | 0.867 / 0.867 | 0.933 / 0.933 |
| Lexical, all | MRR | 0.833 | 0.900 |
| Lexical, all | Context relevance | 0.733 | 0.767 |
| Lexical, all | Duplicate rate | 0.000 | 0.033 |
| Hybrid, all | Recall@5 / @10 | 0.933 / 0.933 | 0.933 / 0.933 |
| Hybrid, all | MRR | 0.900 | 0.900 |
| Hybrid, all | Context relevance | 0.272 | 0.272 |
| Thai, lexical | Recall@10 | 0.833 | 1.000 |
| Thai, lexical | MRR | 0.833 | 1.000 |
| Thai, lexical | Context relevance | 0.750 | 0.833 |
| Thai, hybrid | Recall@10 / MRR | 1.000 / 1.000 | 1.000 / 1.000 |
| English, lexical | Recall@10 / MRR | 0.800 / 0.700 | 0.800 / 0.700 |
| English, hybrid | Recall@10 / MRR | 0.800 / 0.800 | 0.800 / 0.800 |

Latency is under 2 ms per query in both versions and is machine-dependent; the
measured change was within noise. The duplicate rate rises only where the
intentional exact duplicate document is now retrieved. Hybrid retrieval and
English cases were unchanged. No improvement is claimed for the one remaining
cross-lingual miss ("Thai language spaces" in English): the hashing embedder
cannot translate, and a multilingual model is optional.

## 0.4.1 performance and lifecycle

Measured on the same Windows machine (x86_64, 56 logical CPUs, 63 GiB RAM) with
the hashing embedder. The 1K numbers come from the Phase 7 performance harness
with `KHEMNORA_RETRIEVAL_PROFILE=1`; the 10K numbers come from the Phase 9 scale
harness with its default parameters. Both versions ran on the same machine and
the same synthetic data shape.

| Measurement | 0.4.0 | 0.4.1 |
| --- | --- | --- |
| Dense scoring, 350 candidates (1K) | 1.46 ms | 1.31 ms |
| Dense scoring, 318 candidates (1K) | 1.58 ms | 1.28 ms |
| Dense scoring, 250 candidates (1K) | 1.17 ms | 1.01 ms |
| Materialize, rerank query (1K) | 11.5-13.7 ms | 2.1-2.8 ms |
| Cognitive retrieve, 10 hits (1K) | 15.3-15.9 ms | 8.6 ms |
| Usage and learning writes (1K) | 8.6 ms | 2.4 ms |
| Per-hit signal reads (1K) | 2.9 ms | 1.9 ms |
| Search p50, 10K | 14.9 ms | 15.8 ms |
| Search p95, 10K | 25.0 ms | 26.8 ms |
| Rerank p50, 10K | 31.4 ms | 20.2 ms |
| Quality Recall@10 / MRR, 10K | 0.95 / 0.95 | 0.95 / 0.95 |
| Insert throughput, 10K | 546/s | 528/s |

What changed:

- cosine scoring computes the query norm once and scores the stored blob
  directly, without copying or decoding it into a temporary vector;
- retrieval materialization loads memories, tags and sources in batches instead
  of two or three queries per fused candidate;
- usage and learning writes run in one immediate transaction with cached
  statements, and utility scoring reuses the already-loaded hit.

What did not improve: plain 10K search is dominated by FTS5 ranking and SQLite
page reads. The p50/p95 differences between runs are within noise, and no
improvement is claimed there. Insert throughput and the isolated dense scan also
vary between runs on this machine. Quality is unchanged.

Lifecycle: the desktop now stops its supervised MCP server child process on a
clean exit. A crash or forced kill of the desktop can still orphan the child.

## 0.4.15 knowledge and evidence validation

- Related knowledge stays bounded: 1,000 memories measured 84 ms over 1,000
  scanned records; 10,000 memories measured 80 ms with 1,000 scanned,
  `bounded = true` and 9,000 omitted. A relation outside the scanned window is
  not proof that none exists, and the report now says so with counts.
- Pages use a total ranking order plus a ranked-list snapshot. A changed
  snapshot is reported so a client restarts instead of appending a page that
  might duplicate or skip rows.
- Packaged desktop UI Automation drove the 0.4.15 release executable through 33
  checks: Explorer paging, connection evidence, entity-relationship traversal,
  disconnected and empty results, memory navigation, theme brightness, narrow
  layout and supersession undo with cancel/confirm and post-undo vault checks.
- Real local embedding inference with the installed nomic model verified 768
  dimensions in 272 ms. Real local generation with SmolLM2 passed 0/5 JSON
  probes, so it is not treated as a structured-output model.
- Multilingual E5 retrieval is **BLOCKED**: no multilingual E5 GGUF is installed.
  The prefixes, capability diagnostic and benchmark fixture are ready, but no
  E5 quality number is claimed.

## 0.4.16 entity retrieval, claim lifecycle and portability

- Entity/alias retrieval is model-free and bounded: at most 10,000 live
  entities, 20,000 alias rows and 32 matched entities per search. It applies
  the same metadata filters as every other channel and fuses at weight 0.8, so
  an entity match does not by itself outrank a direct lexical or dense hit.
- A corpus-level test links 20 memories to entities whose abbreviations appear
  in no memory text: alias recall@5 improves after linking, no memory is
  returned twice, and a repeated run returns identical Recall and MRR.
- Hit explanations now include shared entity names, temporal validity,
  verification status and attached evidence. `khem search --explain` and the
  Desktop Search page expose them; unavailable signals are omitted, not
  estimated.
- Claim corrections are reversible and inspectable: history follows the chain
  from any version (including after an undo), undo restores the earlier claim,
  marks the reviewed relation rejected and writes an audit entry, and it
  refuses while the replacement is no longer current.
- Two claims can be explained as duplicate, supersession, contradiction,
  temporal difference or uncertainty with the same classifier as the bounded
  integrity scan.
- Fixed: two fully unknown validity intervals were classified as `equal`, so
  missing dates could be reported as a contradiction. They are now
  `uncertain`; the quality review still labels a differing assertion as a
  *possible* contradiction for review.
- Memory synthesis classifies stored support per claim (direct,
  multiple-sources, inferred, conflicting, insufficient, unsupported) with
  bounded excerpts. It is a provenance label, not fact verification.
- Export/import is additive and validated before writing: memories, tags,
  sources and documents, revision snapshots, entity links and memory links.
  A dry run writes nothing, a conflicting id is refused (or reported in the
  explicit partial mode), and a document id collision creates a new document
  instead of overwriting the user's.
- Real vault upgrade: a copy of the machine's 0.4.15 vault (schema v13) opened
  with the 0.4.16 CLI. It reported 7 memories, 7 revisions and 110 audit
  entries; `vault verify` returned database ok and checkpoint
  `Verified { seq: 110 }`, and search worked with the lexical fallback.
- Real backup/restore on that vault copy: the 1,019,904-byte encrypted backup
  verified, restore kept 7 memories and 7 revisions, and the audit chain
  verified with one new restore entry (the signed checkpoint is then one entry
  behind, as the restore note says). A truncated backup was rejected and the
  vault stayed usable.
- Real local embedding with the installed nomic model: 768 dimensions,
  English/Thai/empty encoded in 294 ms, `multilingual: false`.
- Real local generation with SmolLM2-135M: 16 tokens in a 4096-token context
  in 403 ms. Capability probes: structured output 0/5, instruction following
  1/2, summarization 1/2, text generation/memory enrichment/structured
  extraction/knowledge comparison 0 of their probes. It is not presented as a
  structured-output model.
- Multilingual E5 retrieval is **BLOCKED**: no multilingual E5 GGUF is
  installed on this machine. Prefixes, capability diagnostics and the benchmark
  fixture are ready; no E5 quality number is claimed.
- Retrieval benchmarks with the hashing embedder are unchanged from 0.4.15:
  v1 Recall@10 0.857 / MRR 0.679 / NDCG@10 0.720, v2 0.826 / 0.788 / 0.791,
  v3 0.889 / 0.778 / 0.800. The entity channel adds no signal to these corpora
  (they contain no entities), so no ranking regression and no improvement.
- Scale harness: 1K search p50 2.1 ms, p95 4.2 ms, Recall@10 0.90, 13.8 MiB
  process memory; 10K search p50 14.6 ms, p95 24.1 ms, Recall@10 0.95,
  17.6 MiB. The 10K p50 is within noise of the 0.4.1 baseline (15.8 ms); no
  improvement is claimed. 100K/1M were not run in this milestone.
- Packaged desktop UI Automation against the 0.4.16 release executable: 33
  checks passed, 0 failed. Explorer paging, connection evidence,
  entity-relationship traversal, disconnected and empty results, memory
  navigation, light/dark brightness, narrow layout and supersession undo with
  post-undo database and audit verification were driven.
- Local packaging produced the desktop executable and CLI without updater
  artifacts: no signing key is present in this environment. Nothing was
  published.

## 0.4.17 release-readiness closure

- Dependency audit: `rusqlite` was upgraded from 0.32 to 0.44 and
  `libsqlite3-sys` from 0.30 to 0.41, clearing RUSTSEC-2026-0459. The runtime C
  library remains the SQLite3 Multiple Ciphers amalgamation (SQLite 3.54.1);
  a test in `khemnora-sqlite` asserts the linked runtime is at least 3.54.0.
  The `chrono` unmaintained warning (RUSTSEC-2026-0543) was resolved in 0.4.19
  by migrating to `jiff`; `cargo audit` is clean.
- Entity-channel fusion was measured, not guessed: at weight 0.8 an entity-only
  hit ranked above an exact lexical hit. Weight 0.5 makes the lexical hit win;
  the retrieval-quality corpus stayed at Recall@10 0.819 / MRR 0.944.
- Desktop claim history and entity review are implemented through the existing
  core APIs. Undo, alias removal, merge apply and merge revert each require a
  confirmation flag enforced in the desktop backend.
- Scale harness, same corpus and hashing embedder: 1K p50 2.0 ms / p95 4.4 ms /
  Recall@10 0.90 / 14.4 MiB; 10K p50 13.7 ms / p95 23.4 ms / Recall@10 0.95 /
  17.2 MiB; 100K p50 99.0 ms / p95 205.8 ms / Recall@10 0.95 / 459 MB database.
  An earlier 100K run was p50 93.6 ms / p95 190.2 ms; the spread is reported,
  not hidden. 1M was not run.
- Packaged restart persistence: 29 checks passed over two close/relaunch cycles.
- Installer artifacts exist, but fresh-install/uninstall/upgrade runtime checks
  are blocked by the shared profile's existing installation. A fresh desktop
  launch was observed to create a plaintext vault; this is an open security gap.
- Multilingual E5 validation remains **BLOCKED** without a multilingual E5 GGUF.

## 0.5.0 migration-safe rollback and restore hardening

- `Store::open` and `Store::open_with_key` check schema version before writing
  pragmas and refuse a vault newer than the build. A rolled-back older build
  fails closed without mutating the file.
- Pre-migration snapshots are re-verified before migration; a corrupt snapshot
  or one whose schema is not exactly the previous version refuses migration
  and is preserved unchanged.
- Restore writes `<database>.restore-journal.json` before moving the old vault
  aside and clears it after the verified copy is published. A missing database
  with a journal or preserved copy refuses creation of an empty vault instead
  of looking like data loss.
- `khem recovery status` reports app/schema compatibility, the manual verified
  restore rollback policy, interrupted restore state, preserved vaults and
  pre-migration snapshots with verified/unverified status.
- Regression coverage: `crates/khemnora-core/tests/migration_backup.rs` (27
  tests), CLI recovery status paths and desktop release-trust URL/name/symlink
  checks. Interrupted restore states are simulated; no physical power cut was
  injected.

## Not qualified

- No multi-hour or multi-day soak test was run. The stress tests above are
  minutes, not hours.
- Power-loss durability is SQLite's guarantee under `synchronous=NORMAL`; no
  physical power cut was injected.
- Windows x64 remains the release-verified desktop platform.
- Thai segmentation is still dictionary-free bigram phrasing, not a full word
  segmenter.
