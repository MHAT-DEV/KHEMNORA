# Phase 8 - Intelligence, Security & Scale

Status: **COMPLETE WITH LIMITATIONS**. Four workstreams were integrated into the
existing architecture and verified by tests. Vault encryption at rest (Agent C)
remains a documented design, not an implementation, and ANN indexing (Agent B)
was not added: 100K latency points at the dense scan, but no 1M measurement or
offline-verifiable ANN dependency exists yet.

This document reports only results that were actually produced in this
repository. Nothing here claims production readiness.

## Architecture changes

| Area | Module | Nature |
| --- | --- | --- |
| Memory intelligence | `crates/khemnora-core/src/intelligence.rs` | New: temporal state, calibrated confidence, scoring, decay advice, near duplicates, synthesis, supersession, explanation |
| Retrieval evaluation | `crates/khemnora-core/src/evaluation.rs` | Extended: Recall@k, Precision@k, MRR, NDCG@k and `Store::evaluate_retrieval` |
| Multilingual FTS | `crates/khemnora-core/src/text.rs` | Extended: CJK/Hangul runs bigram-indexed like Thai |
| Security | `crates/khemnora-core/src/security.rs` | New: `Capability`, `PermissionPolicy`, path validation and containment |
| MCP authorization | `crates/khemnora-core/src/mcp.rs` | Extended: per-tool capability enforcement, audited denials, configurable policy |
| Scalability | `crates/khemnora-core/migrations/0004_phase8_indexes.sql` | New: index-only migration v4 |

No existing system was duplicated or rewritten. Retrieval still uses the existing
hybrid channels, storage still uses SQLite, and the MCP tool catalogue is
unchanged apart from authorization around it.

## Agent A - Memory intelligence and temporal reasoning

Implemented in `intelligence.rs` and covered by `tests/intelligence.rs`:

- **Temporal validity**: `temporal_state` classifies a memory as `future`,
  `active`, `expired` or `archived` at an explicit RFC 3339 instant. Malformed
  bounds are ignored so legacy data stays visible.
- **Historical preservation**: supersession sets `valid_to`, marks the old
  record `outdated`, adds a `supersedes` link and snapshots a revision in one
  transaction. Content and evidence are never rewritten or deleted.
- **Confidence calibration**: `calibrate_confidence` blends the stored prior,
  source reliability, diminishing corroboration, contradiction penalties and
  independent verification. It caps at `0.98` and at `0.90` without corroboration,
  so certainty is never fabricated.
- **Utility, relevance, importance and freshness**: `score_memory` returns each
  component plus human-readable reasons. Freshness is exponential with a
  configurable half-life; relevance is feature overlap with an optional task
  reference.
- **Safe decay**: `Store::decay_recommendations` is read-only and classifies
  `keep`, `review` or `archive_candidate`. `Store::apply_decay` archives only
  explicitly supplied ids, refuses an empty list, and remains reversible through
  `restore_memory`.
- **Duplicates and contradictions**: exact normalized duplicates and
  contradiction candidates already existed; `find_near_duplicates` adds bounded
  partial-overlap detection and never merges.
- **Synthesis with provenance**: `synthesize_memories` returns verbatim claims
  with memory ids, collected document ids, conflicts from explicit
  `contradicts` links and a `missing_provenance` list. Each claim is classified
  by its stored support (`direct`, `multiple_sources`, `inferred`,
  `conflicting`, `insufficient`, `unsupported`) with bounded source excerpts;
  this is a provenance label, not fact verification. A missing id fails the
  request instead of being dropped.
- **Explainability**: `explain_memory` returns the memory, temporal state,
  score, revision summaries, sources, links and supersession direction.

## Agent B - Neural retrieval and evaluation

Implemented changes:

- **Pluggable embeddings**: the existing `Embedder` trait remains the adapter
  seam (`model_id`, `dimensions`, `embed`); model ids are stored with vectors, so
  changing models leaves old rows intact and reindexes the active model.
- **Multilingual retrieval**: Thai, Chinese, Japanese and Korean runs are now
  expanded into overlapping bigrams for FTS, matching the existing Thai
  behavior. English stays word-tokenized. A mixed-script test covers
  Thai/English and Chinese/English content.
- **Hybrid retrieval**: unchanged architecture (FTS/BM25, dense vectors, cue
  anchors, metadata and graph expansion fused by reciprocal rank fusion), with
  adaptive candidate generation and heuristic reranking already present.
- **Reproducible evaluation**: `ranking_metrics` computes Recall@k, Precision@k,
  MRR and NDCG@k; `Store::evaluate_retrieval` runs hybrid retrieval over a
  caller-supplied ground-truth set. The test suite includes hand-computed metric
  values and a multilingual dataset (English, Thai, Chinese, mixed) where every
  ground-truth memory is recovered at k=5.

Not added, deliberately:

- No ANN index. At 100K, search p95 is 1.32 s in a debug build: the dense
  channel scans stored vectors and the candidate pool is capped. ANN is
  deferred until a 1M measurement confirms the scan dominates and an ANN
  dependency can be verified offline; adding one now would add an
  index-consistency burden without a tested alternative.
- No neural embedding provider. The `Embedder` seam exists, but wiring an HTTP
  embedding model without a live model to verify would be unverifiable in this
  environment.

## Agent C - Security, vault protection and MCP permissions

Implemented:

- **Capability model**: `read`, `search`, `create`, `update`, `delete`, `admin`
  are independently grantable. `PermissionPolicy` supports allow-all,
  read-only, none, explicit sets and comma-separated configuration.
- **Enforcement**: every MCP tool maps to exactly one capability and is refused
  before execution when the capability is not granted. A refusal is written to
  the audit log as `security.permission_denied` with the tool and capability.
- **Configuration**: `khem mcp` reads `KHEMNORA_MCP_CAPABILITIES`. Without the
  variable the historical allow-all behavior is preserved; an empty value grants
  nothing; an unknown name fails at startup.
- **Path containment**: `validate_relative_path` rejects absolute paths,
  drive/UNC prefixes, parent traversal, NUL bytes and empty names.
  `resolve_within` joins to a canonical root and verifies the deepest existing
  ancestor so symlink escapes are refused.

Not implemented:

- **Vault encryption at rest** (K-15), OS keyring integration and MCP
  authentication. [`ENCRYPTION.md`](ENCRYPTION.md) records the evaluated design
  and migration plan; it explicitly states it is not implemented. Encrypting the
  vault in this cycle would have required SQLCipher and keyring verification
  that this environment cannot provide, and shipping an unverified encryption
  path would risk making existing vaults inaccessible.
- The default MCP policy is allow-all, so capability protection is opt-in
  (K-14).

## Agent D - Scalability, performance and concurrency

Implemented:

- **Migration v4** (`0004_phase8_indexes.sql`): composite indexes for active
  listing, kind/verification filters, temporal lookups, tag joins, link-type
  scans and relationship provenance. Index-only: no row is rewritten.
- **Query-plan evidence**: a scalability test asserts that the active-listing
  query uses `idx_memories_active_updated`.
- **Pagination**: 250 memories paged at 37 per page are complete, disjoint and
  stable.
- **Concurrency**: four processes/connections write concurrently in WAL mode;
  all 40 records survive and `PRAGMA integrity_check` plus
  `PRAGMA foreign_key_check` are clean afterwards.
- **Bounded resources**: retrieval still clamps the candidate pool to 5000 and
  returns at most `limit` hits; a test verifies both even when the caller passes
  `usize::MAX`.
- **Reindex batching**: FTS5's `memory_id` is unindexed, so deleting one memory at
  a time made a full reindex quadratic. Changed rows are now collected and
  replaced with one set-based delete and insert. A 20,000-memory first reindex
  fell from 98.2 s to 7.2 s (13.6x) while producing the same index.
- **Local tag cleanup**: orphan-tag cleanup no longer scans all tag rows on every
  write; it only deletes tags the current write could have orphaned. A test
  proves shared tags survive and orphaned tags are removed.
- **Backup consistency**: existing WAL-concurrent backup and verified restore
  tests continue to pass; the 100K stress run verifies its backup.

## Schema migration v4

| Property | Value |
| --- | --- |
| Direction | Forward-only, appended after v3 |
| Content | `CREATE INDEX IF NOT EXISTS` only |
| Data rewritten | None |
| Rollback | `DROP INDEX <name>` per index; the database remains usable |
| Mixed versions | An older binary refuses a v4 vault ("newer than this build"); v4 can open and upgrade v1-v3 |
| Interrupted migration | Runs in one transaction; no `schema_migrations` row is written unless the SQL, `quick_check` and `foreign_key_check` succeed |
| Proof | `migration_v3_to_v4_adds_indexes_without_touching_data`, plus v1→v4 and v2→v4 preservation tests |

## Performance

Hardware: Intel Xeon E5-2690 v4, 14 cores / 28 logical processors, 64 GB RAM,
Windows x64, **debug test build**. Numbers come from the repository harnesses.
The 100K run was repeated; the second run also captured exit code and peak
working set.

| Vault size | Status | Evidence |
| --- | --- | --- |
| 1,000 | Measured by `tests/performance.rs` | search median 21 ms, p95 68 ms; first reindex 728 ms; backup 57 ms |
| 10,000 | Measured (`--ignored` stress harness) | insert 8.4 s; search p50 105 ms, p95/p99 118 ms; backup 555 ms |
| 20,000 | Measured before/after reindex fix | first reindex 98.2 s → 7.2 s |
| 100,000 | Measured (`--ignored` stress harness) | exit 0; 168 s wall; insert 108.3 s; first reindex 39.6 s; search p50 1.15 s, p95/p99 1.32 s; backup 7.9 s; peak working set 18.7 MB |
| 1,000,000 | Not verified on this hardware | Stress-test target only |

Baseline comparison:

- The 1K figures are unchanged from the verified baseline.
- Insert, search and backup scale roughly linearly to 100K (search is dominated
  by the bounded dense-vector scan).
- Reindex was quadratic before the FTS batching fix: a first 100K attempt ran
  for over 20 minutes without completing and was aborted, while the fixed run
  finished the whole 100K harness in 168 s. The first attempt is not reported as
  a benchmark result.
- Peak workingset at 100K was 18.7 MB, so memory is not a scaling constraint at
  this size. ANN indexing is not justified by the measured data yet; search at
  100K is around 1.2 s, and a 1M measurement is still missing.

## Retrieval evaluation

- Metrics: Recall@k, Precision@k, MRR, NDCG@k with duplicate-id handling and
  zero-safe empty ground truth.
- Dataset: seeded memories with known ids, one case each for English, Thai,
  Chinese and mixed Thai/English, evaluated at k=5. All four ground-truth
  memories rank in the top five (mean recall 1.0).
- These are small, hand-built cases, not a large public benchmark. Results show
  the pipeline and metrics work reproducibly; they do not establish general
  retrieval quality.

## Security audit summary

| Item | Result |
| --- | --- |
| MCP per-tool authorization | Enforced when a policy is configured; denials audited |
| Default posture | Allow-all for compatibility (residual risk) |
| Path traversal | Validator and containment helper added and tested |
| Credential exposure | Existing redaction tests still pass |
| Prompt injection | Existing untrusted-data framing tests still pass |
| Hostile search input | Existing filter-bypass tests still pass |
| Encryption at rest | Not implemented (accepted limitation) |
| MCP authentication | Not implemented; OS user boundary remains |

Unresolved vulnerabilities are the accepted risks in `SECURITY.md` (K-10 to
K-15), chiefly plaintext-at-rest storage, no MCP authentication and a
non-tamper-evident audit log.

## Data integrity and recovery

All existing migration, backup, restore, WAL-concurrency and supervisor
rollback tests pass unchanged in behavior (schema expectations updated to v4).
New tests add v3→v4 preservation and a rollback-by-`DROP INDEX` proof. No test
in this phase deletes authoritative data.

## Verification

- `cargo test --workspace`: 274 passed, 1 ignored (the stress harness), 0 failed.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo fmt --all -- --check`: clean.
- Desktop frontend tests and build: not rerun, because no desktop file changed.

## Remaining limitations and next steps

1. Implement SQLCipher vault encryption with OS keyring and a tested migration
   and recovery path before claiming encrypted storage.
2. Add MCP authentication or per-client tokens; make a restrictive capability
   policy the recommended deployment.
3. Add a neural embedding adapter and evaluate it against the hashing baseline
   before considering ANN.
4. Run the 1M harness on a release build and record real numbers before any
   storage or ANN decision.
5. Add a tamper-evident audit chain if audit integrity becomes a requirement.
