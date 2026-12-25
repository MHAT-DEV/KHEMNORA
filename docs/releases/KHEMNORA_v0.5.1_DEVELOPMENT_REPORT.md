# KHEMNORA v0.5.1 Development Report

Date: 2026-12-25
Repository: `MHAT-DEV/KHEMNORA` (`G:\AI\KHEMNORA`, branch `main`)
Scope: Phase A (v0.5.0 Pre-release publication) followed by Phase B (v0.5.1
development on `main`). No v0.5.1 tag or release was created.

---

# Phase A — v0.5.0 Pre-release

## Identity and publication

- **Release candidate commit:** `45377dfbfdc4db2c119f246ad423fcb908044a49`
- **Tag:** `v0.5.0` (annotated tag `99a61f25d3799a8c53f47d308ccd6454af646708`)
- **GitHub Release URL:** https://github.com/MHAT-DEV/KHEMNORA/releases/tag/v0.5.0
- **Release name:** `KHEMNORA v0.5.0 Pre-release`
- **Prerelease flag:** `true` (verified via GitHub API; draft `false`)
- **Release workflow run:** `51788542479` — completed, success
- **Publication status:** **PUBLISHED** (verified after publication: release
  metadata, prerelease flag, remote tag peeled to the release commit, remote
  `main`, 7 assets, downloaded asset checksums and updater signatures).

Version preparation commit: `d2a29b3` bumped workspace/desktop/Tauri/package
metadata to `0.5.0`, added the v0.5.0 changelog and release workflow explicit
prerelease support. The first tag run failed Clippy because the CLI sidecar was
built after Clippy; fix `45377df` built the sidecar first and the tag was
recreated before any release existed. Release evidence was recorded in
`docs/releases/KHEMNORA_v0.5.0_PRERELEASE_REPORT.md` (commit `c842c83`).

## Artifacts and checksums

| Artifact | Platform | Build | SHA-256 | Signing | Status |
| --- | --- | --- | --- | --- | --- |
| `KHEMNORA_0.5.0_x64_en-US.msi` | Windows x64 | Release workflow (Tauri bundle) | `cfc3e96c25468ddf3c21292ad12f17ca7db46d9907c4b7a0c351c76be94391ec` | Authenticode NOT SIGNED; updater `.sig` verified | PASS build/checksum |
| `KHEMNORA_0.5.0_x64-setup.exe` | Windows x64 | Release workflow (NSIS) | `3bfd871ede86ad2558811d0920ea3744fb46bbcb8d81f127bf54ed8c91355355` | Authenticode NOT SIGNED; updater `.sig` verified | PASS build/checksum |
| `KHEMNORA_0.5.0_x64_en-US.msi.sig` | Updater signature | Release workflow | `3a3baaab9afcca066db44f7cd35ed64b2c4090c66d51cf7aba1bd30009c8e5bb` | minisign verified | PASS |
| `KHEMNORA_0.5.0_x64-setup.exe.sig` | Updater signature | Release workflow | `f3859a6fe055661f5549e5262ec7a3ece04d22c72e39cbeafc9b2e296eefc286` | minisign verified | PASS |
| `latest.json` | Updater manifest | Release workflow | `fcbc5bb1e5764abfb5ceeb2aafc0a6c9b168353f6adbd44297470bd3e6c2dc8b` | signature verified | PASS |
| `khem-v0.5.0-x86_64-pc-windows-msvc.exe` | Windows x64 CLI | `cargo build --release -p khemnora-cli` | `28d18259ed7766d472354f9ae2de7d86b95b039f840b4387e4d01a5144e6e10b` | NOT SIGNED | PASS; `khem --version` = `khem 0.5.0` |
| `SHA256SUMS.txt` | Checksums | Workflow + CLI update | `e224e8db892e15c75f7c100ed832919bdaed8e3bc35596e7e29296ae323ca0a8` | n/a | Matches downloaded assets |

`scripts/verify-release-trust.ps1 -Version 0.5.0` verified the updater manifest,
minisign signatures and checksums on the downloaded assets. Authenticode
reported `NotSigned` for MSI and NSIS. Publication used the workflow's
documented `KHEMNORA_ALLOW_UNSIGNED_RELEASE=true` path; the temporary
repository variables were removed after publication.

## Phase A verification summary

- Rust formatting, workspace Clippy, workspace tests (887 passed, 0 failed, 28
  ignored, 70 suites), frontend tests (212 passed, 44 files), TypeScript,
  frontend production build, documentation build and release build: PASS.
- Development readiness gate on `45377df`: exit 0, 21 PASS / 0 FAIL / 10
  BLOCKED / 2 NOT TESTED.
- Windows installer lifecycle, Authenticode signing/timestamp, updater
  runtime/rollback: BLOCKED (no disposable Windows environment or production
  certificate). Linux release build: NOT TESTED (workflow is Windows-only).

**Phase A classification:** PASS for publication and integrity verification;
signing and Windows lifecycle BLOCKED and disclosed. Release is a deliberate
unsigned pre-release.

---

# Phase B — v0.5.1 Development

## Git state

- **Starting commit (after Phase A report):** `c842c83a282025c5c2479a5f914927928f8aaf8a`
- **Implementation commit:** `01a0f3d225417bba4dd2a824f91d1a8110c4d016`
  (`feat(knowledge): add AST intelligence, embedding providers and shared cache`)
- **Final development commit:** `01a0f3d` plus the report commit containing
  this file (no v0.5.1 tag or release created).
- **Push status:** committed on `main`; push verified separately after commit
  (see final response / remote `main`). No pre-existing untracked reports or
  user data were staged or modified.

## Implemented features

### AST / Tree-sitter code intelligence (B2)

- New `knowledge_engine::ast` parser registry (`tree-sitter-registry-v1`) with
  Tree-sitter grammars for Rust, TypeScript, TSX, JavaScript, JSX and Python
  (`tree-sitter-rust`, `tree-sitter-typescript`, `tree-sitter-javascript`,
  `tree-sitter-python`).
- Extracts symbols (functions, methods, classes, structs, enums, traits,
  interfaces, type aliases, modules, constants, statics, macros, variables,
  exported declarations), one-based line ranges, zero-based UTF-8 byte column
  ranges, syntax-level parents, imports/exports and call/macro/constructor
  references.
- Per-symbol `parser` and `extraction` provenance; per-document extraction
  method/parser/parser-failure/syntax-error metadata; snapshot meta records
  `extraction_strategy`, `parser_registry_version` and embedding identity.
- Bounded extraction: file/total limits from `IndexLimits` plus 2,000
  symbols/file, 500 references, 200 imports, 200,000 visited nodes and depth
  128; truncated flag in extraction output.
- Graceful handling: syntax errors keep valid partial symbols; parser panics
  are contained with `catch_unwind` and fall back to lexical extraction;
  unsupported languages (tested with Go) use explicit `lexical_fallback`;
  documentation/design files keep intentional lexical extraction.
- Incremental update copies unchanged documents/symbols/references/imports/
  chunks/vectors; modified/added/renamed/deleted files are re-extracted.
- Extraction/snapshot schema bumped to version 2 (`KNOWLEDGE_SCHEMA_VERSION =
  2`, `EXTRACTION_SCHEMA_VERSION = 2`); primary vault schema remains v13.
  v0.5.0 snapshots require source rebuild.
- Tests: `ast.rs` unit tests (parser correctness, ranges, columns, imports,
  references, syntax errors, panic containment, large-file truncation) and
  `knowledge_engine_v051.rs` integration tests (multi-language extraction,
  incremental update/rename/delete, unsupported fallback, provenance).

### Embedding provider architecture (B3)

- New `knowledge_engine::embedding_provider` with a pluggable
  `KnowledgeEmbeddingBackend` trait and `KnowledgeEmbeddingProvider` boundary.
- Providers: `hashed` (explicit deterministic `khemnora-hash-v1` fallback,
  not presented as learned), `mock_learned` (deterministic test provider with
  distinct identity/dimensions), and lazy `local_model` GGUF provider behind
  the existing `neural` feature (uses `NeuralEmbedder`, no automatic download).
- Metadata: provider/model/version/dimensions/tokenizer/learned/status/
  fallback reason/model path/limits/prefixes exposed in `EngineStatus` and
  stored in snapshot metadata (`embedding_compatibility` key).
- Vector safety: incremental copy only when compatibility matches; semantic
  search rejects mismatched snapshot/provider identity with an explicit rebuild
  error; lexical search remains available.
- Limits: max input chars, batch size, concurrency gate, token limit, lazy
  loading, missing/incompatible model fallback with reason.
- Configuration: `KHEMNORA_KNOWLEDGE_EMBEDDING_*` environment variables plus
  `with_embedding_config`; wired into `for_config`/`for_vault`.
- Tests: provider unit tests and integration tests for mock learned identity,
  hashed fallback labelling, mismatch/rebuild flow, missing model fallback and
  deterministic behavior.

### Retrieval-quality evaluation (B4)

- New `knowledge_engine::evaluation` framework with
  `KnowledgeEvaluationDataset`/`KnowledgeEvaluationCase`,
  `evaluate_dataset`, `compare_engines`, and metrics: Precision@k, Recall@k,
  MRR, NDCG@k, exact-symbol accuracy, provenance accuracy, duplicate rate,
  source coverage, negative accuracy, latency and per-case top hits.
- Curated 11-case dataset over a 7-file synthetic repository covering exact
  symbols, code structure, documentation, design patterns/tokens, cross-file
  relationships, conceptual semantic search, TypeScript/Python retrieval and a
  negative query. Brain retrieval is covered by a separate curated 3-memory
  dataset test plus the existing combined Brain retrieval test.

Actual local results (`k=5`, Windows x86_64 debug test build):

| Configuration | Precision@5 | Recall@5 | MRR | NDCG@5 | Exact symbol | Provenance | Duplicate | Negative |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Lexical baseline (AST off, hashed) | 0.220 | 1.000 | 0.850 | 0.889 | 1.000 | 1.000 | 0.000 | 0.000 |
| AST-enhanced + hashed fallback | 0.220 | 1.000 | 0.850 | 0.889 | 1.000 | 1.000 | 0.000 | 0.000 |
| AST-enhanced + mock learned | 0.220 | 1.000 | 0.900 | 0.926 | 1.000 | 1.000 | 0.000 | 0.000 |

- Mean query latency: 5.6-5.8 ms.
- Brain curated metrics: recall@3 = 1.000, MRR = 1.000, provenance accuracy =
  1.000, automatic promotion = false.
- Failed query example: `negative-nonsense` returned `web/ui.ts` (and
  `tools/eval.py` for mock) in all configurations because there is no
  relevance threshold; `negative_accuracy = 0.0` is reported honestly.
- AST showed no retrieval-quality delta on this dataset; its measured gains are
  structural metadata (ranges, parents, imports, references, provenance). The
  mock provider improved MRR/NDCG on semantic cases but is not a learned-model
  quality claim. Real local learned-model quality is NOT TESTED (no model
  installed).

### Shared cache (B5)

- Replaced per-engine-instance cache with process-wide bounded shared
  `QueryCache` (256 entries, LRU eviction), keyed by root scope hash, active
  snapshot token, embedding compatibility key and normalized query JSON.
- Generation/update/rebuild/rollback/recovery invalidation; scope-isolated
  clearing; stale-generation removal only within the affected root scope;
  concurrency-safe mutex with poison degradation; hit/miss/eviction/scope
  metrics exposed in `EngineStatus.cache`.
- Benchmark (actual local run, multi-language fixture, debug test binary):
  cold 13.56 ms; warm same instance mean 2.34 ms; warm second instance on same
  root mean 2.31 ms (10/10 cache hits). The cross-instance hit is the
  measurable benefit over the old per-instance cache.
- Unit tests for bounded LRU eviction, scope isolation, stale invalidation and
  metrics; integration tests for cross-instance sharing, update invalidation
  and recovery.

### Scale, resilience and performance (B6)

`knowledge_engine_scale` test on a synthetic 242-document repository (240
generated files across six directory depths, a deep leaf, a 1,200-symbol large
Rust file, mixed Rust/TS/Python/docs/JSON), Windows x86_64 debug test build:

- Initial index: 12,645.6 ms
- Incremental update (1 modified, 0 deleted, 200+ unchanged): 3,045.9 ms
- Index size: 1,413,120 bytes (documents 242, symbols 1,729, chunks 267)
- 32 concurrent queries (4 threads): mean 14.72 ms, max 20.12 ms
- Corrupted active snapshot recovery: 337.9 ms; recovered and searchable
- Interrupted staging/orphan snapshot cleanup: verified
- Missing Git source refresh fails closed; active snapshot remains verifiable
  and searchable
- Read-only probe: passed; `read_only_enforced` remained true
- Peak memory: **NOT TESTED** (not instrumented in the test); bounded input
  limits and AST caps are enforced.

### Production readiness closure (B7)

- Updater trust matrix (`scripts/installer/updater-lifecycle.ps1 -TrustOnly`
  on the v0.5.0 signed artifacts): 14 passed, 0 failed, 2 blocked (runtime
  phases need disposable Windows); tamper rejection cases all passed.
- `cargo audit`: advisory database loaded, 537 dependencies, 0 vulnerabilities
  found.
- WSL2 Ubuntu tests (`cargo test -p khemnora-core --no-default-features` for
  knowledge_engine, knowledge_engine_mcp, knowledge_engine_v051 and
  knowledge_engine_scale): 17 passed, 0 failed.
- Existing VMware Ubuntu VM `192.168.187.131`: SSH connection timed out;
  VM tests BLOCKED.
- Windows installer lifecycle, Authenticode signing/timestamp, updater runtime
  install/restart/rollback: BLOCKED (no disposable Windows environment or
  production signing certificate). Windows MSI/NSIS artifacts from Phase A
  were integrity/updater-signature verified but remain unsigned.
- Linux release packaging/desktop build: NOT TESTED (release workflow remains
  Windows-only; WSL core tests passed).

### Security and architecture review (B8)

Reviewed path handling, source exclusion, parser bounds, cache key/invalidation,
embedding compatibility, provenance, read-only enforcement and MCP boundaries:

- AST parser never executes source; bounded by file limits and node/symbol/
  reference/import/depth caps; parser panics contained and fall back.
- Embedding model loading is opt-in/lazy, missing/failed models fall back
  explicitly, and incompatible vectors are rejected before comparison.
- Cache key includes root scope, snapshot token, provider identity and query;
  cross-root entries cannot collide; stale generations are removed; failed
  indexing never publishes a token.
- Existing read-only SQLite enforcement, snapshot verification, symlink/source
  exclusion, secret exclusion and MCP capability tests all pass in the
  workspace suite.
- No committed secrets; pre-existing untracked user reports preserved.
- Residual risks disclosed: negative-query relevance threshold absent; real
  local GGUF model loading not exercised; Windows/Linux production lifecycle
  evidence remains blocked as above.

### Documentation and UI (B9)

- Added `docs/AST_CODE_INTELLIGENCE.md`, `docs/KNOWLEDGE_EMBEDDINGS.md`,
  `docs/KNOWLEDGE_CACHE.md`, `docs/RETRIEVAL_EVALUATION.md`; updated
  `docs/KNOWLEDGE_ENGINE.md`, `docs/KNOWN_LIMITATIONS.md`,
  `docs/EMBEDDINGS.md`, `CHANGELOG.md` (Unreleased v0.5.1 development) and
  README.
- Desktop Knowledge Engine UI shows extraction strategy/parser registry/
  supported parsers, embedding provider/model/dimensions/status/fallback/
  limits/config hint, shared cache metrics, source AST/fallback/parser-error/
  reference/import coverage, symbol ranges/parent/parser provenance, document
  references/imports, retrieval provenance/cache/channels and limitations.
- Added English and Thai strings; other locales continue existing fallback.
- Frontend tests updated and passing (212 passed, 44 files).

## Final testing (B10)

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy --workspace --all-targets -- -D warnings` | PASS |
| `cargo clippy --workspace --all-targets --no-default-features -- -D warnings` | PASS |
| `cargo test --workspace` | PASS: 910 passed, 0 failed, 28 ignored, 72 suites |
| Frontend tests (`npm test` in `apps/desktop`) | PASS: 212 passed, 44 files |
| TypeScript validation + production frontend build | PASS |
| Knowledge Engine / AST / embedding / cache / evaluation / scale / read-only / MCP / CLI / desktop tests | PASS (included above) |
| Development readiness gate (`-Mode Development`, commit `01a0f3d`) | exit 0, verdict `NOT READY`: 21 PASS, 0 FAIL, 10 BLOCKED, 2 NOT TESTED |
| Updater trust matrix | 14 PASS, 0 FAIL, 2 BLOCKED |
| `cargo audit` | 0 vulnerabilities (537 deps) |
| WSL2 Linux core tests | 17 PASS, 0 FAIL |
| VMware Ubuntu VM tests | BLOCKED (SSH timeout) |
| Windows installer lifecycle / Authenticode / updater runtime | BLOCKED |
| Real local GGUF embedding model quality | NOT TESTED (no model installed) |
| Peak memory measurement | NOT TESTED (not instrumented) |

## Remaining blockers

- Disposable Windows environment and production Authenticode certificate are
  still required for Windows installer lifecycle, Authenticode, updater runtime
  and rollback qualification.
- VMware Ubuntu VM unreachable (SSH timeout); Linux desktop release build not
  exercised (WSL2 core tests passed).
- No real local GGUF embedding model installed; learned semantic quality and
  real-model load performance are not tested.
- Negative-query retrieval lacks a relevance/empty-result threshold.
- Peak process memory was not instrumented.

## Final verdicts

1. **v0.5.0 PRE-RELEASE: PUBLISHED** — verified GitHub Pre-release
   (`v0.5.0`, prerelease=true) with verified artifacts/checksums/updater
   signatures; unsigned and with disclosed blocked Windows lifecycle/signing
   qualification.
2. **v0.5.1 DEVELOPMENT: PARTIAL** — AST, embedding providers, shared cache,
   retrieval evaluation, scale/resilience tests, docs and UI are implemented
   and verified locally (910 Rust tests, 212 frontend tests, WSL tests,
   readiness gate 0 FAIL); production readiness is not claimed because
   mandatory Windows signing/lifecycle and real learned-model checks remain
   blocked/not tested.
