# Phase 10 - High-Performance ANN & Hybrid Retrieval

Status: **COMPLETE WITH LIMITATIONS**. ANN is implemented, integrated and
measured. The 1M latency targets were missed; the recall and no-op targets were
met. Final gates and commit are pending because a concurrent Phase 11
workstream is uncommitted in the same working tree.

Baseline: Phase 9 at commit `7ca5e95`, accepted as COMPLETE WITH LIMITATIONS.
1M plaintext Phase 9 baseline: hybrid search p50 3,912.5 ms, p95 7,712.3 ms,
Recall@10 0.95.

This report contains only results produced in this repository. Targets are not
reported as results.

## 1. Architecture decision record

### Problem

At 1M memories the Phase 9 hybrid p50 was 3.9 s. The isolated dense scan was
2.1 s, FTS5 117 ms, and process memory 438 MiB. The dense channel read and scored
every stored vector before discarding non-candidates.

### Options evaluated

| Option | Rust integration | Persistence in the encrypted vault | Incremental insert/update/delete | Assessment |
| --- | --- | --- | --- | --- |
| `hnsw_rs` (HNSW graph) | Pure Rust, MIT/Apache-2.0 | File dump/load (`HnswIo`); not a SQLite-native index | Insert yes; no delete API, rebuild needed | Strong graph search, but file-based persistence does not inherit vault encryption/backup/transactionality without a second encrypted container |
| `instant-distance` (HNSW) | Pure Rust, MIT/Apache-2.0 | In-memory build/serialize only | Immutable builder; rebuild for every change | Rejected: no incremental lifecycle |
| `usearch` (C++ HNSW) | C++ build surface | Own file format | Yes | Rejected for this phase: a second storage engine and C++ build/deployment surface for a vault that already owns transactional storage |
| SQLite-native IVF-Flat | Existing `rusqlite`, no new engine | Same encrypted database, transactional | Assignment upsert, FK cascade on delete | **Selected** |

SQLite-native IVF-Flat was selected because persistence, encryption, backup,
restore, atomic publication, corruption containment and deletion all inherit
from the vault's existing storage contract. The measured evidence for the
IVF layer is in the performance section; it is kept even where it did not beat
the bounded exact path.

### Structure

- `ann_meta`: singleton metadata (format, model, dimension, metric,
  normalization, embedding revision, `nlist`, `nprobe`, generation, count).
- `ann_centroids`: one L2-normalized centroid per list.
- `ann_assignments`: `(memory_id, model) -> list_id`, with a composite foreign
  key to `memory_embeddings` (`ON DELETE CASCADE`).
- `nlist = clamp(sqrt(vectors), 16, 256)`, `nprobe = clamp(nlist/32, 4, nlist)`.

Training is deterministic k-means++ seeding from a fixed-seed generator,
followed by Lloyd iterations on a bounded sample. Ties go to the lower list id.

## 2. Implementation

### Index lifecycle

- **Build/rebuild:** `Store::rebuild_ann` runs in one immediate transaction.
  Readers keep the previous index until commit; failure rolls back.
- **Incremental:** the existing dirty-set triggers mark changed memories; when
  an embedding is rewritten, `AssignmentContext` assigns it to its nearest list
  in the same transaction.
- **Update/delete:** an embedding update rewrites the assignment; a memory
  delete cascades the assignment. `ann_meta.vector_count` is synchronized after
  each indexing pass.
- **Model change:** metadata mismatch makes the index unavailable; the next
  rebuild retrains for the active model. Old model assignments remain tied to
  their own embedding rows.
- **Full rebuild:** `khem ann rebuild`.
- **Drop:** `khem ann drop --yes`; memories are untouched.
- **Interrupted rebuild:** transaction rollback leaves the previous index
  intact. The test suite verifies a rejected rebuild preserves the generation.

### Consistency and fallback

`khem ann verify` checks metadata, centroid shape, assignment completeness and
a sample of 100 assignments against their nearest centroid.
`khem ann status` reports presence, consistency, staleness, model mismatch and
counts.

A query uses ANN only when the index is present, model/dimension compatible,
metadata consistent and the dirty set is empty. Every other case returns
`Unavailable(reason)` and retrieval continues with the exact path. A corrupt
centroid is a verification failure and a search fallback, never a panic or a
failed search.

### Hybrid integration

ANN is a **candidate generator**, not the final scorer:

1. ANN probes `nprobe` lists within the same metadata-filtered scope as the
   other channels and contributes memory ids.
2. FTS5, cue anchors, the recency base and ANN ids are unioned.
3. The dense channel scores that bounded union exactly with cosine similarity.
4. RRF, reranking, graph expansion and source attachment are unchanged.

This cannot bypass authorization or visibility: the ANN SQL applies the same
filter predicate (kind, verification, tag, entity, temporal window, archived),
and MCP capability checks run before any tool executes.

Adaptive mode retries with twice the `nprobe` when the first ANN pass returns
fewer ids than the requested limit. `nprobe` is configurable with
`khem ann configure --nprobe N` and bounded by `nlist`.

### Retrieval cost bounding

Profiling at 10K/100K found four independent costs that grew with the vault,
each fixed and re-measured:

- **Base candidates:** the planner preferred `idx_memories_archived` and then
  sorted the vault. A partial index on
  `(importance DESC, updated_at DESC, id) WHERE archived_at IS NULL`, named
  explicitly for the unfiltered active case, changed 6.9 ms to 0.24 ms at 10K.
- **FTS filtering:** filters were applied to every FTS match before `LIMIT`.
  The channel now ranks matches first and filters the bounded set, falling back
  to the full join only when the result is short.
- **Optional filters:** `? IS NULL OR EXISTS(...)` made SQLite evaluate
  correlated subqueries even when a filter was unset. Filters are now emitted
  as dynamic SQL containing only the requested predicates.
- **Dense scan join order:** SQLite read every embedding blob before checking
  the candidate set. A `CROSS JOIN` from the candidate temp table to
  `memory_embeddings` reduced the score loop from 18 ms to 3-5 ms at 10K.

The dense channel now reads only the bounded candidate set. The ANN path adds
the probed vectors on top; its measured cost is reported below.

### Diagnostics

`RetrievalResult` now reports `ann_used`, `ann_fallback`, `ann_scanned`,
`ann_nprobe`, `ann_added` and `ann_ms`. These expose counts and timing only,
never memory content or embedding values.

## 3. Schema migration v6

Additive only:

- ANN metadata, centroids and assignments;
- `idx_ann_assignments_list`;
- `idx_memories_importance_updated` and the partial
  `idx_memories_active_importance` used by base candidate selection.

Rollback is `DROP TABLE`/`DROP INDEX`; the vault remains usable and exact
search continues. An older binary refuses a v6 vault rather than opening it
partially.

## 4. Performance

Hardware and build: Intel Xeon E5-2690 v4, Windows x64, 56 logical processors,
63 GiB RAM, release build. Synthetic multilingual dataset from the Phase 9
harness (English, Thai, Chinese, mixed; short/long; repeated and ambiguous terms;
temporals; tags; graph links). Query set and methodology are identical to
Phase 9; ANN is the only added variable.

Measured in release builds on the same harness. ANN is built after the exact
measurements, so both paths share one dataset and query set.

| Metric | 10K | 100K | 1M |
| --- | ---: | ---: | ---: |
| Exact hybrid p50 | 34.2 ms | 85.6 ms | 786.3 ms |
| Exact hybrid p95 | 41.5 ms | 167.8 ms | 1,603.5 ms |
| Exact hybrid p99 | - | 168.2 ms | 1,610.8 ms |
| ANN hybrid p50 | 48.2 ms | 217.1 ms | 2,267.0 ms |
| ANN hybrid p95 | 51.9 ms | 347.8 ms | 3,661.2 ms |
| ANN hybrid p99 | - | 348.6 ms | 3,672.3 ms |
| Recall@10 exact | 0.95 | 0.95 | 0.95 |
| Recall@10 ANN | 0.95 | 0.95 | 0.95 |
| MRR exact / ANN | 0.95 / 0.95 | 0.95 / 0.95 | 0.95 / 0.95 |
| No-op reindex | - | 0.2 ms | 0.2 ms |
| Incremental (100) | - | 132.2 ms | 1,112.9 ms |
| ANN build | 1.0 s | 9.0 s | 81.9 s |
| ANN index size | 1.36 MB | 12.6 MB | 122.2 MB |
| Process memory | 16.5 MiB | 54.2 MiB | 434.1 MiB |

Phase 9 baseline (internal, same harness family):

| Metric | Phase 9 | Phase 10 exact | Change |
| --- | ---: | ---: | ---: |
| 100K hybrid p50 | 400.2 ms | 85.6 ms | 4.7x faster |
| 100K hybrid p95 | 743.0 ms | 167.8 ms | 4.4x faster |
| 1M hybrid p50 | 3,912.5 ms | 786.3 ms | 5.0x faster |
| 1M hybrid p95 | 7,712.3 ms | 1,603.5 ms | 4.8x faster |
| 1M Recall@10 | 0.95 | 0.95 | unchanged |

Target assessment at 1M:

| Target | Actual | Status |
| --- | ---: | --- |
| Hybrid p50 <= 500 ms | 786.3 ms (exact), 2,267.0 ms (ANN) | **MISSED** |
| Hybrid p95 <= 1 s | 1,603.5 ms (exact), 3,661.2 ms (ANN) | **MISSED** |
| Recall@10 >= 0.95 | 0.95 exact and ANN | **MET** |
| No-op indexing <= 100 ms | 0.2 ms | **MET** |
| Incremental materially faster | 1,112.9 ms vs 1,161.3 ms (4%) | **NOT MATERIAL** |

The latency gains come from bounding the exact retrieval cost, not from the IVF
index. ANN candidate generation cost 9 ms at 10K, 123 ms at 100K and 1,197 ms at
1M, and it did not raise needle recall at any measured size. ANN therefore
stays opt-in (`use_ann`, `khem search --ann`) until a future index earns a
default.

Encrypted-vault measurements, final code, reported separately and never
inferred from plaintext:

| Metric | Enc 10K | Plain 10K | Enc 100K | Plain 100K |
| --- | ---: | ---: | ---: | ---: |
| Insert | 35.4 s (283/s) | 14.7 s (679/s) | 452.6 s (221/s) | 199.4 s (501/s) |
| Exact hybrid p50 | 52.6 ms | 34.2 ms | 351.6 ms | 85.6 ms |
| Exact hybrid p95 | 67.4 ms | 41.5 ms | 483.4 ms | 167.8 ms |
| ANN hybrid p50 | 102.4 ms | 48.2 ms | 789.0 ms | 217.1 ms |
| ANN hybrid p95 | 114.4 ms | 51.9 ms | 972.0 ms | 347.8 ms |
| Recall@10 (exact/ANN) | 0.95 / 0.95 | 0.95 / 0.95 | 0.95 / 0.95 | 0.95 / 0.95 |
| ANN build | 1.36 s | 1.0 s | 11.9 s | 9.0 s |
| Backup | 11.2 s | 0.57 s | 135.2 s | 11.7 s |
| Process memory | 17.0 MiB | 16.5 MiB | 55.8 MiB | 54.2 MiB |

Encrypted 1M was not run. The 1M row above is plaintext only; no encrypted 1M
number is inferred.

## 5. Retrieval quality

Recall@5/10, MRR and NDCG@10 are measured against known needle ids, exactly as
in the Phase 9 harness, for both the exact path and the ANN-enabled path.

- At 10K, 100K and 1M every reported metric was 0.95 in both modes (one of the
  twenty sampled needles had been deliberately rewritten by the incremental
  index step, so 0.95 is the ceiling of this sampling method).
- ANN did not improve recall over exact search at any measured size.
- Against the internal Phase 8 evaluation suite (four multilingual cases,
  k=5), the suite still passes unchanged: no silent regression on that set.
- No public benchmark comparison is made or implied.

## 6. Security and concurrency

- ANN tables live in the same encrypted database and inherit vault locking.
- Queries apply the same visibility filters and MCP capability checks.
- Search falls back to exact on corruption, staleness, model mismatch or error.
- Rebuild uses an immediate transaction; concurrent readers see a consistent
  snapshot.
- Tests cover missing, stale, corrupt and model-mismatched indexes, filter
  safety, encrypted-vault use, update/delete consistency and failed rebuilds.
- A rebuild is an explicit local operation and can hold the write lock; it is
  admin-gated through MCP (`index_maintain`).
- No decrypted content or embedding data is written to diagnostic logs.

## 7. Known limitations

- IVF-Flat gives approximate candidate generation; the exact rescoring step
  remains O(candidates).
- ANN generation cost 9 ms at 10K, 123 ms at 100K and 1,197 ms at 1M, and did
  not improve known-needle recall over the bounded exact path (both 0.95). It is
  integrated but **off by default**; `khem search --ann` opts in. The name ANN
  did not earn a default by itself.
- ANN build cost is O(N x nlist x dimension) and holds a write transaction.
- `nprobe` is a global setting, not per query.
- No product quantization or graph index.
- Encrypted-vault ANN inherits SQLCipher overhead.
- The cue-anchor channel still scans memories when a cue query is used.

## 8. Verification and Git

Final gates on the committed tree:

| Command | Result |
| --- | --- |
| `cargo test --workspace` | exit 0: 371 passed, 2 ignored, 0 failed |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `cargo fmt --all -- --check` | clean |
| `npm test` (desktop) | 30 passed in 11 files |
| `npm run build` (desktop) | TypeScript check and Vite build succeeded |

Focused ANN suites inside that run: build/search/verify, metadata filter
safety, missing/stale/corrupt fallback, model mismatch, failed and mid-rebuild
rollback, update/delete consistency, encrypted vault, backup/restore, recall
against known needles and `nprobe` tuning.

Git:

- The concurrent Phase 11 workstream committed the shared working tree,
  including all Phase 10 files, as **`a636aae`**
  (`feat(knowledge): phase 11 knowledge intelligence and temporal reasoning`).
  Its message states that the uncommitted Phase 10 ANN work was included
  because the phases share `migrations.rs`, `lib.rs`, `mcp.rs` and the CLI.
  History was not rewritten.
- This report and the default-off documentation were finalized in a follow-up
  documentation commit on `main` and pushed to `origin`.
- No tags or releases were created or modified.
