# Changelog

All notable changes to KHEMNORA are recorded here. The version heading must
match `apps/desktop/src-tauri/tauri.conf.json`; the release workflow refuses a
tag that does not.

## [Unreleased]

### Added (v0.5.1 development)

- Tree-sitter AST code intelligence for Rust, TypeScript/TSX, JavaScript/JSX
  and Python with symbols, line/column ranges, syntax-level parents, imports,
  references, per-file parser provenance and bounded extraction. Lexical
  extraction remains the explicit fallback for unsupported languages and
  parser failures. Extraction/snapshot schema bumped to version 2; rebuild
  existing sources after upgrading.
- Pluggable local embedding provider architecture: explicit hashed fallback,
  opt-in lazy local GGUF provider behind the existing `neural` feature, and a
  deterministic `mock_learned` test provider. Provider identity, dimensions,
  tokenizer, limits and fallback reason are stored in snapshot metadata and
  exposed in engine status; incompatible vectors are rejected until rebuild.
- Process-wide bounded shared query cache with root scope, snapshot generation,
  provider identity and normalized query in the key, LRU eviction, invalidation
  and hit/miss/eviction/scope diagnostics.
- Retrieval-quality evaluation framework with curated dataset, Precision@k,
  Recall@k, MRR, NDCG@k, exact-symbol accuracy, provenance accuracy, duplicate
  rate, source coverage, negative accuracy and latency reporting.
- Scale and resilience tests covering 240+ file synthetic repositories,
  incremental updates, concurrent queries, corrupted snapshot recovery,
  interrupted staging cleanup and missing Git sources.
- Desktop Knowledge Engine status surfaces for extraction strategy/parsers,
  embedding provider/fallback/limits, shared cache metrics, source parser
  coverage and symbol/reference/import provenance, with English and Thai
  strings. Documentation for AST, embeddings, cache and retrieval evaluation.

## [0.5.0] - 2026-12-25

KHEMNORA v0.5.0 Pre-release: read-only Git Knowledge Engine, Knowledge Packs
and AI Brain retrieval milestone, plus release-evidence hardening and Linux
compatibility fixes. No primary vault schema change (stays v13).

### Security

- Vault-relative import paths reject backslash separators on Unix. Without
  this, `..\..\secret.txt` passed as one normal component and could escape when
  the imported path was later read on Windows.

### Fixed

- A model path stored with Windows separators (`models\model.gguf`) now
  resolves on Linux, so a vault moved between platforms keeps working.
- The `rollback_rehearsal` example compiles on non-Windows targets (it is a
  Windows-only rehearsal and now says so instead of failing to build).
- The multilingual E5 test compiles without the `neural` feature.
- The readiness gate binds installer and updater evidence to the candidate
  version and commit, rejects signed artifacts from another version, and fails
  a filtered test command that executed zero tests.
- `Get-MsiProperties` leaked the COM `Execute` result into the pipeline, so
  callers received an array and every MSI metadata check silently read empty
  values. The MSI version, upgrade code and product code now read correctly.
- The readiness gate now rejects a malformed evidence report instead of
  aborting, validates report shape (timestamps, counts, exit code, duplicate
  check names), and can no longer turn a candidate-matched report with
  failures into PASS.
- MSI package evidence must report the candidate `ProductVersion` and must not
  predate the last commit that changed a build input; an older package is
  PARTIAL, never PASS.
- A frontend test run that executes zero tests is no longer a PASS, and ANSI
  colour codes are stripped before matching or counting test output.
- Duplicate gate ids are rejected so a later result cannot overwrite an
  earlier failure.
- Development mode now labels a fully passing run as a development pass rather
  than `READY`, so it cannot be mistaken for a production decision.
- The readiness workflow builds the CLI sidecar before the gate (the desktop
  crate embeds it) and fetches the advisory database for `cargo audit`.

### Added

- Read-only Knowledge Engine under `<vault>/knowledge-engine/` indexing
  Git-backed source, documentation, design and token files into an isolated
  SQLite index. Source repositories stay read-only; no scripts, hooks or
  prompts are executed. Indexes record provenance, generation and integrity
  metadata, and never open the primary vault database.
- Knowledge Packs with categories, local and HTTPS Git sources, source
  validation, secret/binary/image exclusion and explicit refresh.
- Brain retrieval linking code symbols, documentation and design references
  to memory with provenance and hybrid lexical/semantic/symbol search.
- `khem brain` CLI commands and MCP tools with capability-gated, read-only
  access to knowledge search, source inspection and Brain retrieval.
- Desktop Knowledge Engine status, search and source management surfaces,
  with English and Thai strings plus existing locale fallback.
- `scripts/release/readiness-lib.ps1` and dependency-free tests for evidence
  provenance and test-count parsing.
- Adversarial self-tests for malformed reports, directory paths, evidence
  hashes, report shape and status resolution.
- The readiness JSON records the environment, the gate script hashes and the
  SHA-256 identity of every evidence file it assessed.
- A Linux core/SQLite/supervisor job in `.github/workflows/readiness.yml`.
- Installer and updater lifecycle reports now record the candidate commit.
- A shared loopback stub helper waits for a local listener before the request;
  the precise WSL2 thread-level cause is documented in `docs/LINUX_TESTING.md`.
- `.github/workflows/signed-evidence.yml` builds updater-signed artifacts from
  the repository secrets on a disposable runner and runs the read-only trust
  matrix against them without creating a release.
- `.github/workflows/installer-lifecycle.yml` runs the real MSI lifecycle
  (fresh install, interruption, repair, upgrade from v0.4.2, uninstall) on a
  disposable GitHub-hosted Windows runner.

## [0.4.20] - 2026-12-23

Release-gate closure and installer/updater recovery milestone. No schema
change (stays v13). Not a public release.

### Security

- The updater refuses to install a package whose download URL is not the
  HTTPS KHEMNORA GitHub release channel, even when the artifact signature is
  valid. It also refuses a manifest built for another running version and a
  target that is not newer than the current version.
- The installer and updater harnesses reject the known production profile and
  any profile with an existing KHEMNORA installation or vault, and require
  both `-ConfirmDisposable` and `-ConfirmDestructive` before any install,
  interruption or uninstall.

### Added

- `scripts/release/check-readiness.ps1`: reproducible release readiness gate
  with PASS, FAIL, BLOCKED, NOT TESTED, PARTIAL and NOT APPLICABLE states,
  Production and Development modes, a JSON report and fail-closed Production
  verdicts.
- `.github/workflows/readiness.yml`: CI entry point for the readiness gate.
- `scripts/installer/updater-lifecycle.ps1`: read-only updater trust/tamper
  matrix plus a disposable-environment runtime phase for in-app update,
  restart, vault continuity, failure injection and rollback evidence.
- `scripts/installer/lifecycle-lib.ps1`: shared guards and verification helpers
  for the installer and updater harnesses.

### Changed

- `scripts/installer/isolated-lifecycle.ps1` now validates MSI metadata and
  hashes, verifies vault and audit state before and after each destructive
  phase, deliberately terminates an MSI install and upgrade, retries and
  repairs, tests rollback to the previous MSI, detects leftover registration,
  shortcuts and processes, and exits 0 (pass), 1 (fail) or 2 (blocked).
- v0.5.0 retrieval scope is explicitly lexical multilingual plus English-first
  neural embeddings. Multilingual neural E5 remains blocked without a
  validated model; no semantic quality is claimed.

### Evidence

- Updater trust matrix: 14 passed, 0 failed, 2 blocked (runtime phases).
- Installer lifecycle, in-app update and production signing remain blocked on
  this shared machine; see `docs/V050_READINESS.md`.

## [0.4.19] - 2026-12-23

Internal release-readiness and reliability milestone. No schema change (stays
v13). Not a public release.

### Security

- The updater release gate now requires `SHA256SUMS.txt`, restricts artifact
  URLs to the KHEMNORA GitHub release channel, and rejects a signature whose
  trusted-comment version differs from `latest.json` (or has no signed
  version). A manifest can no longer pair a new version with an older signed
  artifact.
- The release workflow performs Authenticode signing during bundling, verifies
  the signature, timestamp and trusted chain on the drafted installers, and
  fails closed when production signing is not configured.
  `KHEMNORA_ALLOW_UNSIGNED_RELEASE=true` is the explicit non-production
  opt-out.
- Migrated timestamp handling from unmaintained `chrono`
  (RUSTSEC-2026-0543) to `jiff`. `cargo audit` now reports no warning.
- The derived FTS index and queries apply NFKC, so compatibility and
  decomposed Unicode forms match their canonical form. Authoritative memories
  are unchanged.

### Added

- `scripts/installer/preflight.ps1`: read-only isolation report that refuses a
  shared profile or an existing installation.
- `scripts/verify-windows-signature.ps1`,
  `scripts/import-signing-certificate.ps1`,
  `scripts/sign-tauri-bundle.ps1`, `scripts/signing-lib.ps1` and
  `scripts/build-updater-manifest.ps1`.
- `scripts/validate-multilingual.ps1` and `docs/MULTILINGUAL.md`, which report
  the missing multilingual model as BLOCKED instead of substituting one.
- `khem-release-trust` CLI integration tests and version-binding rejection
  tests for the updater manifest.

### Changed

- The isolated lifecycle harness now checks WebView2, shortcuts, the audit
  chain and vault integrity, and uninstalls the current build before the
  previous-version upgrade baseline. `run-isolated.ps1` maps external installer
  and previous-MSI directories read-only into Windows Sandbox.
- `signtool.exe` discovery now covers the Windows SDK and the App
  Certification Kit in one shared helper.
- Version bumped to 0.4.19 in the workspace, Tauri, frontend manifests and
  documentation.

### Verified

- Rust workspace: 866 passed, 0 failed, 28 ignored across 67 suites;
  `cargo fmt --check`, Clippy with `-D warnings` and `cargo doc` pass.
- Frontend: 208 passed in 43 files; TypeScript and the production build pass.
- `cargo audit --no-fetch`: no warnings after the `jiff` migration.
- Packaged MSI-payload first-launch E2E on 0.4.19: 33 checks, 0 failed,
  4 blocked (fresh install, uninstall, upgrade and NSIS runtime).
- Packaged Desktop UI Automation on 0.4.19: 33 checks, 0 failed.
- Packaged restart persistence: 29 checks, 0 failed. Packaged entity
  merge/revert: 29 checks, 0 failed, with database and audit verification
  after both directions.
- A Windows installer signed with the real updater key verifies through
  `khem-release-trust`; a flipped byte, wrong version, wrong host and missing
  signature are rejected.
- A self-signed development certificate produced a verifiable Authenticode
  signature on a copy of the MSI. Strict trust and timestamp verification
  failed closed; no timestamp authority was reachable.
- Fresh-install, uninstall and upgrade runtime testing remains **BLOCKED**:
  this shared profile has an existing 0.4.0 installation and vault, and no
  disposable Windows Sandbox/VM is available.

## [0.4.18] - 2026-12-23

Internal security and release-readiness milestone. No schema change (stays
v13). Not a public release.

### Security

- Desktop first launch no longer creates a plaintext vault. It inspects the
  vault directory and shows setup: encrypted creation is primary, existing
  vaults can be opened or unlocked, legacy plaintext is labelled and opened
  only explicitly, and interrupted states offer recovery.
- `khemnora_core::vault::open_session` refuses to create a database. The CLI and
  MCP paths already required an initialized vault; the library no longer
  silently creates plaintext storage as a side effect.
- Encrypted creation writes the key envelope before the database, so no
  knowledge can be stored before encryption is configured. The recovery key is
  shown once and must be acknowledged.
- Plaintext creation is an advanced compatibility path that requires explicit
  confirmation in both the UI and the backend.
- Existing plaintext vaults are never converted implicitly. Conversion keeps a
  verified plaintext backup and the original vault, and checks write access and
  free space before starting.
- Interrupted conversion leaves the original usable and is handled by
  recovery; no database is deleted.
- The desktop now distinguishes uninitialized, encrypted, legacy plaintext,
  interrupted and needs-recovery states from files on disk, not from UI flags.

### Added

- `khem-release-trust`, a fail-closed updater artifact verifier, with a
  rejection matrix for missing/empty/invalid signatures, wrong public key,
  tampered artifacts, version mismatch, non-HTTPS URLs, missing artifacts,
  missing checksums and checksum mismatches.
- `scripts/verify-release-trust.ps1` preflights signing material and verifies a
  downloaded draft release before publication.
- The release workflow now creates a draft release, verifies every updater
  artifact and checksum against the embedded public key, and publishes only
  after verification succeeds.
- Isolated installer lifecycle infrastructure for Windows Sandbox or a
  disposable VM (`scripts/installer/`), with fresh install, first launch,
  restart, uninstall/reinstall and upgrade phases.
- Packaged entity-review E2E script covering aliases, candidate discovery,
  preview, proposal, approval, confirmed merge, restart persistence and
  confirmed snapshot revert with CLI state verification.

### Verified

- Rust workspace: 851 passed, 0 failed, 28 ignored across 66 suites;
  `cargo fmt --check`, Clippy with `-D warnings` and `cargo doc` pass.
- Frontend: 208 passed in 43 files; TypeScript and the production build pass.
- Packaged first-launch E2E from the MSI payload
  (`installer-validation.ps1`): 33 checks, 0 failed, 5 blocked. A fresh launch
  creates no database, encrypted setup succeeds, the recovery key is shown,
  the workspace opens, a memory is stored and searched, a restart reopens the
  encrypted vault, and the database/audit chain verifies.
- Packaged entity-review E2E (`entity-review.ps1`): 29 checks, 0 failed,
  including alias add/remove, candidate discovery, merge preview, proposal,
  approval, confirmed apply, restart persistence and confirmed snapshot revert,
  with database and audit verification after both directions.
- Packaged restart-persistence E2E: 29 checks, 0 failed.
- Packaged Desktop UI Automation: 33 checks, 0 failed.
- Release trust: 16 automated manifest/signature tests plus a local verifier
  run that accepted the signed fixture and rejected a tampered artifact and a
  missing signing key.
- Installer fresh-install/uninstall/upgrade runtime, Authenticode signing and
  signed updater artifacts remain **BLOCKED** on this shared machine; no
  runtime pass is claimed. The isolated lifecycle harness is in
  `scripts/installer/`.

## [0.4.17] - 2026-12-23

Internal release-readiness milestone. No schema change (stays v13). Not a public
release.

### Fixed

- Upgraded `rusqlite` 0.32 → 0.44 and its transitive `libsqlite3-sys`
  0.30 → 0.41, clearing RUSTSEC-2026-0459 / CVE-2026-119375. The workspace links
  the SQLite3 Multiple Ciphers amalgamation (SQLite 3.54.1), not the vulnerable
  bundled copy; a runtime test now pins the linked version above the 3.54.0 fix.
- The entity/alias retrieval channel used a fusion weight (0.8) above the
  lexical channel (0.6), so an entity-only hit outranked an exact lexical hit.
  A controlled test showed entity rank 0 versus lexical rank 1. The weight is
  now 0.5; the same case ranks lexical first and the hashing retrieval benchmark
  is unchanged (Recall@10 0.819, MRR 0.944).

### Added

- Desktop claim-history workflow: claim browsing and status filter,
  supersession chain, previous/current assertions, pair explanation with
  temporal and compatibility facts, evidence, confidence, and a confirmed undo
  that is audited and never deletes a claim.
- Desktop entity-review workflow: aliases, explained identity candidates,
  merge preview with effects/preserved state/conflicts, propose → approve →
  apply with confirmation, and snapshot-based revert. Incompatible entity
  types are refused before a proposal can be applied.
- Desktop backend commands and integration tests for claim history, confirmed
  supersession undo, alias review, merge review, apply and revert.
- Vault hardening tests for fresh-vault restore with audit verification,
  corrupted encrypted backups, malformed import references and revisions,
  missing link endpoints, path-like opaque ids, and repeated
  export/import determinism.
- Bounded import-size and record-count validation is factored into functions
  and tested without allocating an oversized document.

### Verified

- Rust workspace: 822 passed, 0 failed, 28 ignored across 64 suites;
  `cargo fmt --check` and Clippy with `-D warnings` pass.
- Frontend: 202 passed in 42 files; TypeScript and the production build pass.
- Packaged Desktop UI Automation against the 0.4.17 release executable: 33
  checks passed, 0 failed.
- Packaged restart-persistence E2E: 29 checks passed, 0 failed, with two normal
  window closes and relaunches of the same executable and vault. Claim undo,
  alias creation, continued editing, memory/revision counts and the audit chain
  were verified between runs.
- Scale harness on Windows x86_64 (56 logical CPUs, 63 GiB RAM): 1K search
  p50 2.0 ms / p95 4.4 ms / Recall@10 0.90 / 14.4 MiB; 10K p50 13.7 ms /
  p95 23.4 ms / Recall@10 0.95 / 17.2 MiB; 100K p50 99.0 ms / p95 205.8 ms /
  Recall@10 0.95 / 459 MB database. No 1M run was requested. An earlier 100K
  run measured p50 93.6 ms / p95 190.2 ms, so run-to-run variance is material
  and no single-run improvement is claimed.
- Multilingual E5 real-model validation: **BLOCKED**, no multilingual E5 GGUF is
  installed. No fake multilingual result is reported.
- `chrono` remains unmaintained per RUSTSEC-2026-0543; it has no patched
  release. Its limited date parsing/formatting use and migration options are
  documented in KNOWN_LIMITATIONS.
- Installer validation (21 checks): the MSI and NSIS artifacts built locally,
  Windows Installer extracted the MSI payload into a path with spaces, and the
  extracted desktop launched and closed normally. Full fresh-install,
  uninstall and upgrade E2E are **BLOCKED** on the shared profile (3 blocked,
  2 not tested); see docs/V050_READINESS.md. A fresh desktop launch created a
  plaintext vault (1 failed security check), recorded as an open gap.

## [0.4.16] - 2026-12-23

Internal development milestone: entity-aware retrieval, explainable hit
signals, reversible claim corrections and temporal pair explanations. No schema
change (stays v13). Not a public release.

### Added

- Entity/alias retrieval channel: a query that names an entity, or one of its
  aliases, retrieves the memories linked to it even when no memory text
  contains the name. It needs no embedding model, skips merged entities, applies
  the same metadata filters as every other channel and fuses with a lower
  weight than a direct lexical or dense match.
- Retrieval hits report the matched entity names, and their explanation adds
  shared entities, temporal validity, verification status and attached evidence
  beside the existing lexical, semantic, graph, cue and filter reasons.
- `khem search --explain` prints those reasons, and the Desktop Search page
  shows a "Why this result" list per hit.
- Claim supersession history (`Store::claim_history`,
  `khem knowledge claim history`) follows the recorded chain from any version,
  including corrections that were later undone.
- Reversible claim corrections: `Store::undo_claim_supersession` and
  `khem knowledge claim undo-supersede` restore the earlier claim, mark the
  reviewed relation rejected and keep the action in the audit log. A later
  correction must be undone first.
- `Store::explain_claim_pair` and `khem knowledge claim explain` classify one
  explicit claim pair with the same classifier as the bounded integrity scan:
  duplicate, supersession, contradiction, temporal difference or uncertainty,
  with its reasons and validity relation.
- MCP `knowledge_query` with `claim_id` returns the supersession history, and
  an optional `compare_claim_id` adds the pair explanation. Read-only.
- Memory synthesis classifies each claim's stored support as direct,
  multiple-sources, inferred, conflicting, insufficient or unsupported. It keeps
  verbatim content, source counts and bounded excerpts, and reports counts per
  class. This is a provenance label, not fact verification.
- `khem knowledge entity alias-list` and `alias-remove` expose alias review and
  removal; both operations are audited.
- Portable memory export/import (`khem export`, `khem import`): a versioned JSON
  document with memories, tags, source links and their documents, revision
  snapshots, entity links and memory links. Import is additive, never
  overwrites a memory or document, validates every record first, resolves entity
  identity by name and type, and offers an explicit dry run and partial-recovery
  mode with a per-record skip report. A full vault backup remains the complete
  copy: claims, audit chain and cognitive state are not part of this format.

### Fixed

- Two claims with fully unknown validity were classified as having an `equal`
  interval, so missing dates could be reported as a contradiction. Unknown
  intervals now stay `uncertain`, as the module already documented.

### Verified

- Rust workspace: 807 passed, 0 failed, 28 ignored across 64 suites;
  `cargo fmt --check` and Clippy with `-D warnings` pass.
- Frontend: 195 passed in 40 files; TypeScript and the production build pass.
- Packaged desktop UI Automation against the 0.4.16 release executable: 33
  checks passed, 0 failed (Explorer paging, connection evidence,
  entity-relationship traversal, disconnected/empty states, memory navigation,
  light/dark brightness, narrow layout and supersession undo with post-undo
  database and audit verification). The Windows release desktop and CLI were
  built locally; no updater artifact was produced because no signing key is
  present.
- Retrieval benchmarks with the hashing embedder are unchanged from 0.4.15:
  v1 Recall@10 / MRR / NDCG@10 0.857 / 0.679 / 0.720, v2 0.826 / 0.788 / 0.791,
  v3 0.889 / 0.778 / 0.800. No ranking regression.
- Scale harness: 1K search p50 2.1 ms / p95 4.2 ms / Recall@10 0.90 / 13.8 MiB;
  10K p50 14.6 ms / p95 24.1 ms / Recall@10 0.95 / 17.6 MiB. The 10K p50 is
  within noise of the 0.4.1 baseline (15.8 ms). 100K/1M were not run.
- Existing-vault upgrade: a copy of the machine's 0.4.15 vault (schema v13)
  opened with the 0.4.16 CLI; 7 memories, 7 revisions and 110 audit entries
  were reported, the checkpoint verified, and search worked.
- Backup/restore on that copy: the encrypted 1,019,904-byte backup verified,
  restore kept 7 memories and 7 revisions, the audit chain verified, and a
  truncated backup was rejected while the vault stayed usable.
- Portable export/import of the same vault: 7 memories, 7 revisions and 12
  entity links were exported and re-imported into a fresh vault with no loss
  of the supported records.
- Real local embedding with the installed nomic model: 768 dimensions,
  English/Thai/empty encoded in 294 ms, `multilingual: false`.
- Real local generation with SmolLM2-135M: 16 tokens in a 4096-token context in
  403 ms. Capability probes: structured output 0/5, instruction following 1/2,
  summarization 1/2, and 0 for text generation, memory enrichment, structured
  extraction and knowledge comparison.
- Multilingual E5 real-model validation: **BLOCKED**, no multilingual E5 GGUF is
  installed on this machine.
- `cargo audit`: RUSTSEC-2026-0459 on transitive `libsqlite3-sys 0.30.1` and an
  unmaintained `chrono` warning are recorded in KNOWN_LIMITATIONS; not resolved.
- No schema change: the vault stays at v13.

## [0.4.15] - 2026-12-23

Internal development milestone: knowledge-explorer validation, bounded-scan
transparency, claim-level evidence attribution and local-model capability
diagnostics. No schema change (stays v13). Not a public release.

### Added

- Memory connection paths now traverse entity-to-entity relationships and
  memory links in addition to shared entities. Every step names the stored edge
  (`memory_entity`, `entity_relationship` or `memory_link`) with relationship
  id, type, direction, confidence, source memory and validity. Malformed rows
  are skipped and counted in `notes`; depth and node limits are echoed.
- Entity-memory and isolated-memory lists have deterministic offset paging.
- Related-knowledge pages report scan limit, available and omitted memories,
  next offset and a ranked-list snapshot. A changed snapshot is flagged so the
  UI restarts paging instead of appending a shifted page.
- Claim-level summary attribution: Thai-aware tokenization that keeps combining
  marks, light English folding, IDF-like term weights, per-claim source
  coverage, combined-source detection, conflict and outdated-source flags,
  source excerpts, unmatched terms and a readable explanation.
- GGUF metadata inspection without loading weights, `khem embeddings capability`,
  and a Desktop embedding capability panel: architecture,
  prefixes, dimensions, context and multilingual suitability. The embedding
  runtime refuses a recognized generation architecture before llama.cpp loads
  it and falls back to lexical hashing.
- `graph_query` in MCP accepts `from_memory_id`/`to_memory_id` for a read-only
  connection search; `khem knowledge connection` exposes the same search.
- Structured-output failure classification (empty, malformed, truncated,
  unsupported, timeout, runtime, cancelled) and a real-model E5 evaluation
  fixture that reports BLOCKED when no model is installed.

### Changed

- Related-knowledge paging uses a total ranking order and a snapshot; the
  Explorer and memory detail show coverage and reload on a changed vault.
- The Knowledge Explorer shows the evidence line for every connection step and
  pages entity memories, isolated memories and related knowledge.

### Verified

- Rust workspace: 788 passed, 0 failed, 28 ignored across 61 suites;
  `cargo fmt --check` and Clippy with `-D warnings` pass.
- Frontend: 195 passed in 40 files; TypeScript and the production build pass.
- Related knowledge at 1,000 memories: 84 ms over 1,000 scanned records
  (baseline 85 ms). At 10,000 memories: 80 ms with 1,000 scanned records,
  `bounded = true` and 9,000 omitted (baseline 84 ms). Cost does not grow with
  the whole vault.
- Packaged desktop UI Automation against the 0.4.15 release executable: 33
  checks passed. Explorer entity/related paging, connection evidence, forward
  entity-relationship traversal with its source memory, disconnected search,
  empty related state, memory navigation, light/dark brightness change and a
  narrow layout were driven. Supersession undo was driven through the
  confirmation dialog: cancel kept it, confirm removed the link and decision,
  and the memories, revisions, sources, database and audit chain verified
  unchanged afterwards.
- Multilingual E5 real-model validation: **BLOCKED**, no multilingual E5 GGUF is
  installed on this machine. Capability detection and the evaluation fixture are
  in place; no E5 result is claimed.
- Existing-vault compatibility: a copy of the real 0.4.14 vault (schema v13)
  opened with the 0.4.15 CLI. It reported 7 memories, 7 revisions and 110 audit
  entries; `vault verify` returned `database_ok = true` and `audit_ok = true`.
- No schema change: the vault stays at v13 and no memory, revision, source,
  link or audit row was migrated or rewritten.
- Real local embedding check with the installed English-first nomic model:
  metadata reported `nomic-bert`, 768 dimensions, context 2048, E5/Nomic
  prefixes resolved correctly and `multilingual = false`; inference verification
  encoded English, Thai and empty input at 768 dimensions in 272 ms.
- Real local generation check with `SmolLM2-135M-Instruct-Q4_K_M`: structured
  output was 0/5 JSON probes. Instruction following and summarization were 1/2,
  and text generation, memory enrichment, structured extraction and knowledge
  comparison were 0 probes passed. The model is not described as suitable for
  structured output.

## [0.4.14] - 2026-12-23

Internal development milestone: knowledge-graph intelligence, relationship
lifecycle and evidence attribution. No schema change (stays v13). Not a public
release.

### Added

- Knowledge Explorer in the Knowledge area: entity clusters with memory counts,
  per-entity memories and related entities, bounded memory-to-memory connection
  paths, related knowledge and isolated memories. It reuses the graph, entity
  and quality APIs and is read-only.
- `memory_connection` finds the shortest path between two memories through
  shared entities (bounded depth and node count, cycle-free) and returns every
  step with its label plus the directly shared entities.
- `isolated_memories` lists active records with no entity or memory link, and
  `entity_clusters` orders entities by how many memories they connect.
- Related-knowledge pages report how many memories were scanned, whether the
  scan was bounded, how many candidates were classified, and the requested
  offset.
- A deterministic topic digest accompanies related knowledge: direct excerpts
  are cited by memory id, shared vocabulary is marked inferred, possible
  conflicts are marked uncertain with both sides listed, and missing content is
  marked missing. No model is involved.
- AI collection summaries are attributed sentence by sentence: each sentence is
  matched against the covered memories and shown as sourced, partly sourced or
  unsupported, with the matched source ids.

### Changed

- Claim-relation analysis for related knowledge is scoped to the inspected
  memory instead of evaluating every claim pair in the vault.
- A recorded supersession can be undone: the link and the decision are removed
  after confirmation, both memories and their revisions stay. The CLI exposes
  `khem knowledge quality unsupersede <issue>`.
- The related-knowledge panel in the memory detail offers paging and states when
  the bounded scan could not cover the whole vault.

### Verified

- Rust workspace: 758 passed, 0 failed, 27 ignored across 60 suites;
  `cargo fmt --check` and Clippy with `-D warnings` pass.
- Frontend: 194 passed in 40 files; TypeScript and the production build pass.
- Large-vault related knowledge: 1,000 memories measured 85 ms over 1,000
  scanned records; 10,000 memories measured 84 ms with 1,000 scanned records and
  `bounded = true`. The scan bound and pagination hold, so cost does not grow
  with the whole vault. The 10,000 case is an ignored test run explicitly
  (`KHEM_PERF_MEMORIES`).
- Graph expansion: the existing core test measures one hit with plain search and
  two hits with `graph_expand`, including the neighbour reached through the
  entity relationship. Memory connection tests cover an explained path, cycle
  freedom, caps and missing records.
- Packaged desktop UI Automation against the 0.4.14 release executable: the
  full 0.4.13 drive (launch, search without AI, quality scan, filters, handoff,
  sort, related filter, note, resolve/reopen/dismiss, connections, capability
  guidance, themes, Thai/English, clean exit) passed, and the new Explore tab
  opened, listed entities and isolated memories, opened an entity with its
  memories, and showed related knowledge after Inspect. The Why-connected
  action was not shown for that memory (no related rows), so the packaged
  connection-path view is NOT TESTED; the core path search is covered by tests.
- Real local model (`SmolLM2-135M-Instruct-Q4_K_M`): capability again measured
  `structured output: 0/5`, `knowledge_comparison` 0/1 `task_compatible`,
  `structured_extraction` 0/2, `instruction_following` 1/2 and `summarization`
  1/2. Pair comparison returned no JSON object after one corrective retry and
  showed the next-step hint instead of a fabricated assessment.
- Supersession undo is covered by core and frontend tests, including the
  confirmation step; it was not driven in the packaged app this run.
- No schema change: the vault stays at v13; existing memories, revisions,
  source evidence, links and decisions are unchanged.

## [0.4.13] - 2026-12-23

Internal development milestone: knowledge intelligence, maintenance workflows,
AI diagnostics and retrieval miss analysis. No schema change (stays v13). Not a
public release.

### Added

- Related-knowledge analysis for one memory: stored text, shared entities, tags
  and classified claim pairs are combined into one bounded, read-only list with
  a relation (`same_fact`, `overlapping`, `complementary`, `possible_conflict`,
  `possible_supersession`, `shared_topic`, `uncertain`), confidence, evidence and
  claim ids. Exposed as `khem knowledge related <id>`, in the Quality tab and in
  the memory detail page.
- Explicit supersession: `khem knowledge quality supersede <issue> --by <id>`
  (and the Quality tab) stores a `supersedes` link from the newer memory to the
  older one and resolves the issue with a note. Neither memory is edited,
  archived or deleted.
- `khem benchmark --corpus maintenance` runs a third hand-labelled corpus with
  entity, time, unit, scope, incomplete, ambiguous, Thai and cross-language
  cases. Each miss now carries a computed reason (`ranked_below_cutoff`,
  `cross_language`, `partial_ambiguity`, `lexical_gap`) and the hand-written
  category, printed by `--show-misses` with a reason summary.
- The collection summary dialog lists the ids of the source memories it covered.

### Changed

- Pair comparison reports `attempts` and `repaired` so a retried or structurally
  repaired assessment is visibly weaker evidence in the CLI, the report and the
  Quality tab.
- Pair parsing reads a relation nested in an object (`{"relation":{"type":…}}`)
  and evidence objects with a text/quote field, and converts a percentage
  confidence (for example `82`) to `0.82` with an explicit evidence line.
- The pair prompt is sized from the provider's context window when it is known:
  a small configured context shortens the memory excerpts and output cap instead
  of overflowing it. Automatic context keeps the previous defaults.
- The miss classification separates cross-language misses from same-language
  lexical gaps. On the maintenance corpus the hashing embedder's only lexical
  gap ("stop a running request") disappears with the semantic Nomic embedder,
  while the Thai cross-language misses remain: they need a multilingual model,
  not a ranking tweak. No default ranking was changed.

### Verified

- Rust workspace: 751 passed, 0 failed, 26 ignored across 60 suites;
  `cargo fmt --check` and Clippy with `-D warnings` pass.
- Frontend: 191 passed in 39 files; TypeScript and the production build pass.
- Packaged desktop UI Automation against the 0.4.13 release executable:
  launch and vault open, search without AI, quality scan, issue-type filter,
  filter state across the memory handoff, confidence sort, related-issue filter,
  decision note, resolve/reopen/dismiss, reviewed-issue listing, Connections,
  capability guidance, theme switch, Thai/English switch and clean exit
  (working set 33-37 MB).
- Packaged related-knowledge and supersession flow: selecting "Related
  issues" classified the neighbouring memories and rendered the related list,
  and recording a supersession resolved the issue with the note
  `Superseded by <id>` while both memories stayed unchanged and listable.
- Packaged AI comparison with a scripted OpenAI-compatible provider: the first
  reply was unusable prose, the corrective retry produced an assessment, and
  the advisory badge, model, evidence, copy report, use as note, discard and
  resolve were driven through the UI. The stored decision kept the note
  `AI-assisted suggestion: Same fact (0.82, scripted-pair)`.
- Real local model (`SmolLM2-135M-Instruct-Q4_K_M`): capability measured
  `structured output: 0/5` JSON probes, `knowledge_comparison`
  `task_compatible` 0/1, `structured_extraction` 0/2, `instruction_following`
  1/2 and `summarization` 1/2. Pair comparison returned no JSON object after the
  corrective retry and reported the next-step hint instead of a fabricated
  assessment. The packaged capability page showed the same 0/5 structured
  output.
- Retrieval: v1 and v2 unchanged (v1 hashing hybrid Recall@10 0.857, MRR 0.679,
  NDCG@10 0.720; v2 hybrid 0.826 / 0.788 / 0.791). New maintenance corpus,
  hashing hybrid: Recall@10 0.889, MRR 0.778, NDCG@10 0.800 with three misses
  (two cross-language, one lexical gap). Nomic on the same corpus: 0.889 /
  0.833 / 0.842; the lexical-gap miss disappeared and the remaining misses were
  cross-language. No default ranking was changed.
- No schema change: the vault stays at v13; existing memories, revisions,
  source evidence and decisions are unchanged.

## [0.4.12] - 2026-12-23

Internal development milestone: local-AI integration, knowledge workflow and
problem resolution. No schema change (stays v13). Not a public release.

### Added

- JSON replies are repaired structurally when possible: Markdown fences and
  prose are skipped, a trailing comma is dropped, and a truncated object is
  closed. A repair is reported to the caller and caps confidence at weak; no
  semantic value is ever filled in.
- JSON tasks retry once with a corrective instruction when the reply has no
  usable object. Cancellation, timeout and transport errors are never retried.
- Pair comparison sends a bounded prompt (1500 characters per memory), accepts
  common relation spellings, numeric-string confidence and string evidence, and
  falls back to a `reason`/`explanation` field.
- The Quality tab offers a retry after a failed comparison and can copy the
  advisory report (relation, confidence, model, evidence, verified quotes).
- Settings > Generation exposes the context length (0 = automatic) next to the
  token limit and temperature.
- `khem benchmark --corpus paraphrase` runs a second deterministic corpus with
  paraphrased, ambiguous and cross-language queries. `--show-misses` lists each
  query that missed a relevant memory with its ranks, and the metric output now
  reports the query count.

### Changed

- A system message is sent as its own chat role when the model template
  supports one, with the previous merged prompt as fallback. This is used by
  local inference; remote providers keep their existing request shape.
- The generation loop no longer accepts a sampled token a second time:
  `llama_sampler_sample` already advances every sampler in the chain, so the
  extra accept advanced stateful samplers (repeat penalty, grammar) twice.
- Model capability probes read JSON strictly. A reply that needs repair does
  not count as a passed structured-output probe.
- The desktop AI slot tracks the active request with an epoch under one lock, so
  a late-finishing request cannot clear the next request's cancellation token.

### Verified

- Rust workspace: 741 passed, 0 failed, 26 ignored across 60 suites;
  `cargo fmt --check` and Clippy with `-D warnings` pass.
- Frontend: 187 passed in 38 files; TypeScript and the production build pass.
- Packaged desktop UI Automation against the 0.4.12 release executable:
  launch and vault open, search without AI, quality scan, issue-type filter,
  filter state across the memory handoff, confidence sort, related issues,
  decision note, resolve/reopen/dismiss, decision persistence after restart,
  Connections page, capability evaluation with task guidance, theme switch,
  Thai/English switch, clean exit. Working set 32-35 MB.
- Packaged AI comparison with a scripted OpenAI-compatible provider: the first
  reply was unusable prose, the corrective retry produced an assessment, and
  the advisory badge, model, confidence, evidence, verified quote, copy report,
  use as note, discard and resolve were all driven through the UI. The stored
  decision kept the note `AI-assisted suggestion: Same fact (0.82,
  scripted-pair)`.
- Real local model (`SmolLM2-135M-Instruct-Q4_K_M`): capability evaluation
  reported `structured output: 0/5` JSON probes and `knowledge_comparison` at
  `task_compatible` (0/1). Pair comparison returned no JSON object after the
  corrective retry and showed the next-step hint instead of a fabricated
  assessment. The system-message chat path completed through the real provider.
- Real cancellation: a generation cancelled from another thread stopped after
  10 tokens in 152 ms with `finish = Cancelled` and partial text, so the request
  ends and resources are released.
- Retrieval: v1 hashing hybrid unchanged (Recall@10 0.857, MRR 0.679,
  NDCG@10 0.720). New paraphrase corpus, hashing embedder: hybrid Recall@10
  0.826 / MRR 0.788 / NDCG@10 0.791 versus lexical 0.739 / 0.601 / 0.639.
  Nomic over three repeats: Recall@10 0.826-0.870 (mean 0.855, spread 0.043).
  No default ranking was changed.
- No schema change: the vault stays at v13 and existing decisions are
  unchanged.

## [0.4.11] - 2026-12-23

Internal development milestone: practical knowledge workflow and AI usability.
No schema change (stays v13). Not a public release.

### Added

- Task-specific model suitability guidance in Settings > Model capability,
  including a knowledge-comparison probe that checks pair-assessment JSON
  (known relation, numeric confidence, evidence) and a structured-output
  summary reported separately from the per-task evidence levels.
- `khem benchmark --repeat <n>` reports min/mean/max spread for Recall@10, MRR,
  NDCG@10 and duplicate rate, including each language group, so one favorable
  run cannot promote an embedder. With `--json` and several runs the output is
  `{runs, variance}`.
- Optional decision notes in the Quality tab, stored with the decision and never
  written into a memory.
- AI comparison results include verified quotes attributed to the memory they
  occur in. The Quality tab can use an assessment as a decision note or discard
  it.

### Changed

- AI failures now carry one practical next step (model selection, context
  limit, timeout, invalid JSON) in the CLI and desktop instead of a bare
  provider error.
- Quality AI comparison is disabled with an explanation when no local model is
  available, and a stopped comparison is shown as a notice instead of an error.
- A pair-assessment confidence that is missing or not a number is downgraded to
  weak with an explicit evidence line instead of being silently trusted.
- Provider errors in capability reports are categorized (context limit,
  timeout, invalid JSON, no model) without including prompt or vault text.
- The Quality tab keeps its filters and AI comparison when you open a memory
  and come back.

### Verified

- Rust workspace: 724 passed, 0 failed, 25 ignored across 60 suites;
  `cargo fmt --check` and Clippy with `-D warnings` pass.
- Frontend: 184 passed in 38 files; TypeScript and the production build pass.
- Real local model (`SmolLM2-135M-Instruct-Q4_K_M`): capability evaluation
  reported 0/5 structured JSON probes passed and
  `knowledge_comparison` at `task_compatible` (0/1). Pair comparison returned
  no JSON object and showed the next-step hint; the packaged app stayed
  responsive.
- Packaged desktop UI Automation against the release executable: search
  without AI, quality scan, issue-type filter, filter state kept across the
  memory handoff, confidence sort, related issues, decision note,
  resolve/reopen/dismiss, the note still present after a restart, Connections
  page, capability evaluation with task guidance, theme switch and
  Thai/English switch, clean exit.
- Retrieval: the hashing hybrid is unchanged (Recall@10 0.857, MRR 0.679,
  NDCG@10 0.720; zero spread over repeats). Nomic over three repeats:
  Recall@10 0.667-0.762 (mean 0.714, spread 0.095), MRR 0.667-0.679, NDCG@10
  0.667-0.697, `en->th` Recall@10 0.000-0.333. No ranking change was made.

## [0.4.10] - 2026-12-22

Internal development milestone: memory intelligence and knowledge-quality
improvements. No schema change (stays v13). Not a public release.

### Added

- Optional model-assisted pair comparison for quality issues. It runs on one
  explicit pair at a time, never automatically over the vault, is cancellable
  through the shared AI job control, and returns an advisory assessment
  (`same_fact`, `additional_information`, `complementary`, `conflict` or
  `uncertain`) with evidence, confidence and model name.
- `khem knowledge quality compare <issue-id>` and the desktop
  `quality_ai_compare` command. The desktop Quality tab has a "Compare with AI"
  action, a Stop button while it runs, and labels the result as an AI-assisted
  suggestion.
- `khem benchmark --baseline <report.json>` compares per group and exits
  non-zero on any regression, missing group or incomparable embedder.
- Quality issues now carry an assessment separate from their kind:
  `exact_duplicate`, `near_duplicate`, `explicit_contradiction`,
  `possible_contradiction`, `possible_supersession`, `uncertain` or
  `weak_provenance`. Complementary claim pairs are not raised as issues, but
  the AI pair comparison can report `complementary`. A newer claim is never
  assumed correct.
- Quality scan reports `open_total`, the number of open issues even when the
  returned page is bounded.
- Retrieval regression comparison (`compare_benchmark_reports`): per-group
  regressions are listed separately, missing groups count as regressions, and
  runs with a different mode, search option or embedder are marked
  incomparable instead of being compared silently.
- Pinned v0.4.9 per-group retrieval floors for the built-in corpus with the
  hashing hybrid pipeline.

### Changed

- Claim review distinguishes explicit contradictions from possible ones by
  evidence strength, reports disjoint-time differing claims as possible
  supersession, and no longer calls identical assertions at different times
  "outdated".
- Contradiction issues include both claim statements with their valid-time
  ranges and an explicit reminder that a newer record is not automatically
  correct.
- The Knowledge Quality tab shows the unresolved total, filters by issue type
  and status, sorts by confidence or type, opens both source records side by
  side, filters related issues for one memory, and marks deterministic versus
  AI-assisted results.
- CLI quality decisions and comparisons now take the near-duplicate threshold
  used by the scan (`--near-threshold`), so an issue found at 0.3 can be
  reviewed instead of failing with "rescan". The scan default is now 0.6, the
  same as the desktop and the core.

### Verified

- Rust workspace: 717 passed, 0 failed, 25 ignored across 60 suites.
- Real local-model suites: 11 generation, 3 embedding and 1 CLI inference test.
- Frontend: 178 passed in 37 files; TypeScript, the production build,
  `cargo fmt --check` and Clippy with `-D warnings` pass.
- Packaged desktop UI Automation: search without AI, quality scan, source
  comparison, filters, sort, related issues, resolve/dismiss/reopen, theme and
  language switch, clean exit, and decision persistence across a restart.
- Retrieval benchmark: the hashing hybrid is unchanged from 0.4.9
  (Recall@10 0.857, MRR 0.679, NDCG@10 0.720). Nomic runs stayed below it and
  varied between repeats (Recall@10 0.667-0.762), so no ranking change was made.

## [0.4.9] - 2026-12-22

Internal development milestone: knowledge quality, multilingual retrieval
evidence and AI workflow reliability. Schema v13 (additive). Not a public
release.

### Added

- Model capability evaluation with a fixed, reproducible probe set covering
  English and Thai instructions, summarization, JSON extraction, mixed-language
  extraction, source-grounded quoting and memory enrichment. Each task reports
  one evidence level: `unsupported`, `unknown`, `runtime_compatible`,
  `task_compatible`, `inference_verified` or `quality_evaluated`, plus per-probe
  failures. Loading a model is never treated as task quality.
- `khem ai capability [--task]` and a Settings panel that run the evaluation
  explicitly, with cancellation.
- Cross-language retrieval cases (`th->en`, `en->th`) in the built-in
  benchmark, grouped metrics, embedder identity/dimensions, a semantic-evidence
  flag, indexing latency and vector storage size. Hashing embeddings are marked
  as lexical evidence, never multilingual semantic evidence.
- `EmbeddingPlan` identity now includes pooling, query/document prefixes and the
  token limit, so changing the embedding recipe re-embeds instead of silently
  reusing incompatible vectors.
- Memory quality review over the existing deterministic detectors: exact and
  normalized duplicates, near duplicates, claim contradictions, superseded or
  temporally distinct claims, uncertain relations and model-derived memories
  without a source. Each issue carries certainty, confidence, affected ids and
  evidence.
- Additive schema v13 `memory_quality_decisions`: dismiss, resolve and reopen
  decisions are persisted and audited while memories are never merged,
  rewritten or deleted by a decision.
- `khem knowledge quality scan|decisions|dismiss|resolve|reopen` and a Quality
  tab in the Knowledge area with an "open memory" handoff.
- Detection metrics (precision, recall, F1, false positives and negatives) over
  a labelled synthetic vault for duplicate and contradiction detection.

### Changed

- The retrieval benchmark report records which embedder produced it; the CLI
  prints a caveat when that embedder is lexical-only.
- The ANN embedding revision now references the shared index format constant
  instead of a duplicated literal.

### Fixed

- A late AI reply can no longer overwrite a newer request or a different
  selected memory: each run has an id, and switching memory invalidates the
  previous run.
- `khem ai summarize-collection` reports an explicit error when every selected
  memory is empty instead of returning an empty summary.

### Verified

- Rust workspace: 704 passed, 0 failed, 25 ignored across 60 suites.
- Real local-model suites: 11 generation, 3 embedding and 1 CLI inference test.
- Frontend: 174 passed in 37 files; TypeScript, the production build,
  `cargo fmt --check` and Clippy with `-D warnings` pass.
- Packaged `khemnora-desktop.exe` launched, opened the vault, searched a memory
  without AI, ran the Knowledge Quality scan, showed the capability panel and
  closed cleanly through UI Automation.

## [0.4.8] - 2026-12-22

Internal development milestone: local AI workflows for memory and knowledge.
Schema stays v12. Not a public release.

### Added

- Local language provider: the existing GGUF generation runtime now backs the
  same `LanguageProvider` interface as remote OpenAI-compatible servers, with
  shared cancellation and no cloud fallback. `provider_for_vault` selects it
  explicitly or when a generation model is configured.
- AI-assisted memory enrichment: improved content, summary, suggested kind,
  tags, entities, key facts with source quotes, missing-context questions and
  possible overlaps. Results are reviewable proposals; applying them creates a
  normal memory revision.
- Structured knowledge extraction with separate summary, source-derived facts,
  model interpretations, entities, concepts, relationships, tags and suggested
  memories. Suggested memories are persisted only on explicit request.
- Bounded collection summarization: deterministic batching, per-batch context
  budget, middle truncation reporting, aggregation, cancellation checks and an
  explicit coverage report (`included`, `omitted`, `truncated` ids).
- `khem ai enrich`, `khem ai extract-knowledge`, `khem ai summarize-collection`
  and `khem ai provider`.
- Desktop AI assist in the memory detail panel: improve, summarize and extract
  knowledge, with review, manual editing, accept/reject, selected-memory
  creation and cancellation.
- Retrieval benchmark metrics for precision@5 and NDCG@10, optional
  near-duplicate removal and maximal-marginal-relevance diversification, and
  per-hit ranking explanations.
- Desktop AI bridge commands that run inference outside the vault lock, so
  browsing and editing stay responsive, with one cancellable request at a time.

### Changed

- `khem ai` no longer requires an `[ai]` section when a local generation model
  is selected; an explicit remote provider is still honored.
- `khem init` and `khem vault encrypt` use `KHEMNORA_MASTER_KEY` when it is set,
  matching unlock behavior for headless use. `khem vault rotate` refuses to
  replace an externally managed key instead of making the vault unopenable.
- The retrieval benchmark CLI accepts `--deduplicate` and `--diversify` and
  prints precision@5 and NDCG@10.

### Verified

- Real local inference for enrichment prompts, structured extraction parsing,
  multi-memory summarization, cancellation between batches, and the existing
  Thai/English retrieval benchmark.

## [0.4.7] - 2026-12-22

Internal development milestone: local GGUF text generation on the existing
llama.cpp runtime. Schema stays v12. Not a public release.

### Added

- Local text generation through the shared llama.cpp backend: model loading,
  prompt tokenization, context evaluation, sampling, incremental UTF-8 text
  decoding, end-of-generation handling and bounded output.
- Streaming generation with a per-token callback, cooperative cancellation
  (before start, during prompt processing and during inference), context
  limits, middle-out prompt truncation with a reported dropped-token count and
  per-request contexts with no KV leakage between requests.
- Validated generation configuration: maximum tokens, context length,
  temperature, top-k, top-p, repeat penalty and history, seed, stop sequences,
  threads, GPU layers and chat-template use, with explicit ranges.
- `khem generation status`, `khem generation run` and `khem generation verify`.
- Separate text-generation runtime evidence
  (`<file>.generation.runtime.json`) with task, generated tokens and context,
  so embedding and generation verification never overwrite each other.
- Desktop Settings panel for local generation: model selection over installed
  GGUF files, prompt, token and temperature controls, streamed output, Stop and
  Verify inference.
- Shared model cache retains up to four model identities (least recently used
  forgotten), so alternating embedding and generation models does not reload.

### Changed

- Encoder-only BERT-family architectures are refused for generation with an
  `unsupported` status instead of being reported as generation-capable.
- llama.cpp context creation is serialized process-wide because the library
  mutates model state while creating a context.
- Hardware output adds an acceleration readiness note when a GPU or CUDA
  toolkit is present but the build is CPU-only.

### Notes

- GPU acceleration is still not claimed. A CUDA build attempt on the primary
  machine (RTX 3080 Ti, CUDA 13.3) failed during CMake compiler detection with
  the installed Visual Studio 2026 toolchain; the shipped build remains
  CPU-only.
- Internal milestone: no tag, GitHub Release, installer, signature or updater
  manifest is published.

## [0.4.6] - 2026-12-22

Internal development milestone: real model-runtime verification, hardware
awareness and resumable downloads. Schema stays v12. Not a public release.

### Added

- Runtime verification of GGUF models: a real load plus embedding smoke checks
  (dimensions, finite values, non-zero vector, Thai and empty input, distinct
  vectors), persisted beside the model with the backend version and file
  identity. Verification is invalidated when the file or backend changes.
- `khem embeddings verify` and `khem embeddings hardware`.
- Hardware profile: CPU identifier, logical cores, total and available RAM,
  display adapters with VRAM (Windows display-class registry), compiled backend
  acceleration and whether that backend can use the detected GPU.
- Resumable model downloads with a partial file and metadata sidecar, HTTP
  Range/If-Range, 206 validation, safe restart when a server ignores ranges,
  pause, cancel, disk-space preflight and explicit integrity levels (SHA-256
  verified, size only, unavailable).
- One retained llama.cpp model per process identity: repeated loads no longer
  leak another copy of the weights.

### Changed

- Model downloads integrate pause, cancel and terminal states with the
  Notifications Hub.
- The recommendation dialog shows the detected hardware and states that
  metadata compatibility is not runtime verification.

### Notes

- Text generation is not implemented: the llama.cpp integration in this
  repository exposes embeddings only. It is not claimed as supported.
- GPU acceleration is not claimed: the release build is CPU-only even when a
  GPU is detected.
- Internal milestone: no tag, GitHub Release, installer, signature or updater
  manifest is published.

## [0.4.5] - 2026-12-22

Internal development milestone: contextual Hugging Face model discovery,
user-owned identity, explicit downloads and further runtime verification.
Schema stays v12. Not a public release.

### Added

- Contextual model discovery: recommendations appear only inside a feature
  that needs a model (Search while the lexical fallback is active, Settings →
  Knowledge storage), never at startup or during maintenance.
- Hugging Face metadata client: defensive parsing of model id, author, task,
  tags, downloads, likes, license, gated state and files with sizes and
  SHA-256.
- Compatibility assessment (verified, likely compatible, unknown,
  unsupported) based on the actual local GGUF runtime and the requested
  feature; reranking is reported unsupported because no cross-encoder runtime
  exists.
- Hardware profile (OS, architecture, CPUs, total memory on Windows) with
  explicit estimates and no GPU claims.
- User-owned Hugging Face identity: optional token in the OS credential store,
  sent only to huggingface.co, never to the frontend, agents, MCP, notifications
  or logs. Anonymous discovery and downloads work without it.
- Explicit model downloads with confirmation, size, progress, cancellation,
  SHA-256 verification, atomic rename and Notifications Hub integration.
- Desktop model dialog with identity connect/disconnect, recommendations,
  trade-offs and confirmed downloads; CLI commands `embeddings recommend`,
  `search`, `show`, `auth` and `download`.
- Real desktop runtime evidence for toast display and suppression, Thai
  language switching without restart, and anonymous live model discovery.

### Changed

- The model download notice moved into `khemnora-core` so the CLI and desktop
  share one coalescing implementation.

### Notes

- Internal milestone: no tag, GitHub Release, installer, signature or updater
  manifest is published.
- Hugging Face metadata is untrusted; no repository code is executed.
- Interactive verification of every theme and dialog control remains limited to
  what UI Automation can reach.

## [0.4.4] - 2026-12-22

Internal development milestone: completed notification integrations,
cross-process and multi-vault verification, inbox pagination and localization.
Schema stays v12. Not a public release.

### Added

- Model download notifications: start, coalesced progress (one update per 5%
  or 4 MiB), completion and failure, with a safe link to model settings.
- Backup notifications for completed, verified backups and for failures.
- Restore notifications: completion and failure are recorded in the vault that
  survives, and unresolved critical entries are carried into the restored
  vault.
- Inbox "Load more" pagination that merges grouped entries by id.
- Core helpers `Store::dismiss_notifications_by_dedup` and
  `carried_notifications`.
- A notification scale harness and cross-process, multi-vault, retention and
  dedup regression tests.

### Changed

- Maintenance notifications use user-facing operation names instead of
  internal kind identifiers.
- Notification preferences stay desktop-local (`localStorage`); this is
  documented as the intended scope because they describe UI interruption, not
  vault content.

### Notes

- Internal milestone: no tag, GitHub Release, installer, signature or updater
  manifest is published.
- Model download, backup and restore are CLI operations in this version, so
  their notifications are written by the CLI into the shared vault.
- Interactive desktop verification and its evidence are recorded in the
  milestone report.

## [0.4.3] - 2026-12-22

Internal development milestone: durable Notifications Hub, system-event
integration and desktop polish. Additive schema v12. Not a public release.

### Added

- Durable notifications stored in the vault: typed categories and severities,
  validated navigation targets, declarative actions, bounded metadata,
  deduplication with occurrence counts, coalesced progress, expiry, read and
  unread state, dismissal/restoration and resolution.
- A central notification policy that groups low-severity repeats, keeps
  warnings and errors distinct and never hides critical entries through
  deduplication.
- Desktop Notifications Hub: a titlebar bell with an unread badge and a
  filterable inbox (all, unread, important, errors; per-category), with inline
  mark-read, resolve, dismiss/restore, mark-all-read and a confirmed retention
  cleanup, plus loading, empty and error states.
- Toast bridge over the same durable entries with per-category preferences,
  repeat cooldowns, duplicate suppression and always-visible critical events.
- Notification preferences persisted with the other desktop preferences.
- Real event integrations: update availability and install failure from the
  updater, terminal background-maintenance states and a grouped agent-proposal
  review entry.
- `khem notif` CLI: list, summary, read, read-all, dismiss, restore, resolve,
  clear and expire.
- Desktop notification commands and a `notifications:changed` event.

### Changed

- Migration 12 adds the `notifications` table with inbox, unread, severity,
  category and deduplication indexes.

### Notes

- Internal milestone: no tag, installer, signature or updater manifest is
  published for it.
- The Notifications Hub needs an open vault. A vault that cannot be opened is
  still reported by the recovery screen, not by a notification.
- Model downloads and backup/restore are CLI-only paths, so they do not produce
  desktop notifications.
- Notification toasts follow the user's preferences; critical, security and
  recovery entries stay visible.

## [0.4.2] - 2026-12-22

Resilient GitHub update checks: bounded retries, clearer diagnostics, a safe
metadata cache and a stable-channel fallback. No vault or schema change.

### Fixed

- An update check no longer fails on the first transient connection error. It
  retries up to three attempts with exponential backoff and jitter for
  transient network failures and GitHub 5xx responses.
- A failed check no longer looks like "up to date". The Settings card shows the
  cached last-known release information with its age and a Retry action, or a
  clear error with guidance when nothing is cached.
- Release metadata is cached atomically, and a failed or malformed response
  never overwrites a valid cache.
- The stable channel falls back to the updater manifest at
  `releases/latest/download/latest.json` when the GitHub API is unreachable.
- The update card shows the current version, latest discovered version, last
  successful check, cache status, technical diagnostics and a release-page
  action.

### Changed

- Update-check HTTP requests use a 10 s connect timeout and a 30 s request
  timeout, honor `HTTPS_PROXY`/`HTTP_PROXY`/`ALL_PROXY` with `NO_PROXY`, and keep
  TLS certificate verification enabled.
- Transport failures are classified (DNS, connect timeout, refused connection,
  TLS, proxy, request timeout, rate limit) with practical guidance instead of
  one generic message.
- Concurrent update checks in one process are refused instead of duplicating
  network work.

### Notes

- On a network that cannot reach GitHub at all, the check still fails after
  bounded retries and shows cached information when available. The application
  cannot repair an unreachable network.
- The live GitHub check could not be confirmed on the development machine
  because connections to both `api.github.com` and `github.com` timed out
  there; mocked HTTP tests cover the code paths.

## [0.4.1] - 2026-12-22

Maintenance release: faster retrieval, safer process lifecycle and a clearer
desktop. Schema stays v11; 0.4.0 vaults open unchanged.

### Performance

- Dense vector scoring decodes straight from SQLite's blob and computes the
  query norm once per search instead of once per candidate. At 1K memories the
  scoring stage fell from 0.6-1.6 ms to 0.5-1.2 ms per search.
- Hybrid materialization batches memories, tags and sources instead of running
  two or three queries per fused candidate. The rerank path fell from 11-13 ms
  to about 2.5 ms per search at 1K memories.
- Cognitive retrieval records usage and learning features in one immediate
  transaction with cached statements, and reuses the loaded hit for utility
  scoring. Usage recording fell from 8.6 ms to 2.4 ms and a 10-hit cognitive
  retrieve from 15.3 ms to 8.6 ms at 1K memories.

### Stability

- The desktop stops its supervised MCP server process on exit instead of
  leaving the child running.
- Cognitive usage writes are atomic: a failure no longer leaves a partially
  recorded retrieval.

### Desktop

- A vault that cannot be opened shows a dedicated recovery view with retry and
  technical details instead of an empty workspace.
- The start screen shows elapsed time on slow starts, and loading regions are
  announced to screen readers.
- An empty vault shows a first-run card that leads to Knowledge or Search.
- Add and edit dialogs ask before discarding typed changes.
- The application reopens on the last visited page.

### Notes

- No schema change and no new dependency.
- Measurements are from this repository's Windows machine with the hashing
  embedder; latency is machine-dependent and the Thai/English corpus remains
  small.

## [0.4.0] - 2026-12-22

Reliability release: concurrent access, runtime stability, Thai retrieval,
learning regression protection, migration safety and first-run diagnostics.
Schema stays v11.

### Added

- Optimistic memory updates with an expected revision, shared by desktop, CLI
  (`mem update --expected-revision`) and MCP (`memory_update`).
- Configurable SQLite busy timeout (`KHEMNORA_BUSY_TIMEOUT_MS`, default 15 s)
  and WAL checkpoint/truncate support.
- Read-only migration status, migration preflight checks, per-migration
  immediate transactions and verified pre-migration snapshots.
- Runtime component inventory with cached readiness checks (`khem components
  status`, `runtime_status` MCP tool, desktop Runtime health card).
- Sequential initialization phases in `khem init`, a desktop boot checklist
  and actionable component diagnostics.
- Learning health detection, automatic disable on ranking collapse and a
  representative-query learning guard with automatic reset/disable on
  regression.
- `working_memory_prune` maintenance kind.
- Overlapping Thai phrase windows for unspaced queries, with a two-half match
  requirement for long runs.
- `khem benchmark` and a core Thai/English retrieval benchmark.

### Changed

- MCP loads the optional embedding model only after authorization and treats a
  closed client pipe as a clean shutdown.
- Project-context retrieval remains part of adaptive ranking, so disabling
  learning restores neutral behaviour.

### Measured

- Thai lexical retrieval (15-query corpus): Recall@10 0.833 -> 1.000, MRR
  0.833 -> 1.000, context relevance 0.750 -> 0.833 for Thai cases; English and
  hybrid results unchanged.
- Workspace and desktop test suites pass; concurrency tests cover multi-process
  writers, stale updates and shared MCP vaults.

### Notes

- No multi-hour soak test was run; bounded stress tests are documented in
  `docs/RELIABILITY.md`.
- The Thai corpus is small and uses the hashing embedder; results demonstrate
  behaviour, not statistical significance.

## [0.3.2] - 2026-12-22

Self-learning retrieval and memory evolution. Additive schema v11 on top of the
0.3.1 real-time engine.

### Added

- Bounded adaptive retrieval: per-context multipliers over the retrieval
  signals, learned from pairwise positive/negative evidence in `global`,
  `project:<id>` and `task:<terms>` contexts. Repeated retrieval alone never
  moves a multiplier.
- Reversible learning history with before/after snapshots, revert, reset,
  enable/disable, decay and configurable thresholds.
- Memory utility evolution: long-term and context-specific utility,
  confidence-aware shrinkage, temporal decay with recovery, redundancy
  penalty, source reliability and separate knowledge confidence.
- Project-context personalization in cognitive retrieval, with strict
  per-context isolation.
- Task-outcome learning from feedback, corrections, expansions and working
  session outcomes. Agent self-evaluation is still an opinion, never ground
  truth.
- Memory evolution runs covering outdated knowledge, recurring facts,
  generalization candidates, fragmented associations, redundant procedures,
  entity alias issues, categorization, hard-to-retrieve knowledge, new links
  and knowledge gaps. Every change is an ordinary reviewable proposal.
- Local Thai/English evaluation harness with Recall@5, Recall@10, MRR, context
  relevance, duplicate and stale retrieval rates, latency and a
  baseline-versus-adaptive comparison with an overfitting guard.
- New maintenance kinds: `retrieval_learning`, `utility_recalculation` and
  `memory_evolution`.
- CLI and MCP surfaces for learned signals, utility history, evaluation,
  evolution findings, revert/reset and incremental maintenance.
- Desktop Memory Intelligence panel with inspect, revert, disable/reset and
  evolution controls.

### Changed

- Cognitive retrieval adds a project-context signal while adaptive ranking is
  enabled; disabling learning restores neutral project behavior.
- Task feedback accepts a working session, task outcome, corrected memories
  and expanded memories. One feedback row is bounded to 64 memory targets and
  at most 120 rows per agent per hour.

### Verified

- Workspace tests, desktop tests and the production desktop build pass.
- No fabricated benchmark gain: the built-in evaluation reports measured
  deltas, including zero deltas.

## [0.3.1] - 2026-12-22

Real-time agentic memory engine. Additive schema v10 on top of the 0.3.0
cognitive layer.

### Added

- Operational memory decision engine: remember, enrich, associate, conflict
  and ignore decisions with layer choice, duplicate/conflict evidence,
  importance delta, lifecycle recommendation, policy reasons and a persisted
  decision record.
- Configurable memory score model over novelty, goal relevance, long-term
  usefulness, recurrence, user importance, source reliability, confidence,
  temporal freshness, retrieval frequency, relationship density and
  contradiction risk. Every score returns per-signal values and reasons.
- Enrichment and supersession through reviewed proposals, preserving revision
  history and provenance instead of silently rewriting content.
- Per-agent and per-project protection limits for creation rate, proposals,
  open working sessions, reflection output and event batches, with protected
  and sensitive content escalation.
- Adaptive context package combining working memory, semantic/episodic/
  procedural retrieval, entity and project context, graph associations,
  temporal validity, source confidence and a token budget. Omissions and
  expansion options are reported; compression keeps memory ids.
- Task feedback capture for useful/irrelevant/outdated memories, missing
  information, successful/failed procedures and new knowledge, with
  inspectable and reversible utility adjustments. Agent self-evaluation is
  stored as opinion, never as verified truth.
- Durable maintenance tasks with kinds for embeddings, graph associations,
  duplicate scans, episodic consolidation, stale knowledge, contradictions,
  importance recalculation and archive recommendations. Tasks are incremental,
  idempotent, cancellable, retryable and bounded.
- CLI, MCP and desktop memory-activity surfaces for decisions, maintenance,
  feedback, protection policy and pending approvals.

### Changed

- Schema version 10. Migration is additive; v9 vaults migrate forward and a
  v9 binary refuses a v10 vault.

### Tests

- Core: 437 passed, 0 failed, 8 ignored across 34 targets, including 24
  cognitive integration tests and 20 real-time memory integration tests
  (migration v9 -> v10, decisions, scoring, limits, enrichment, conflicts,
  context packages, feedback, maintenance recovery, provenance, Thai/English,
  1500-memory performance smoke).
- Workspace Rust: 569 passed, 0 failed, 8 ignored across 51 targets.
- CLI: 20 passed (15 CLI integration, 2 MCP client, 3 security).
- Desktop frontend: 140 passed across 31 Vitest files; TypeScript and Vite
  production build pass.
- MCP: 32 integration tests and 4 unit tests, including cognitive tool
  capability and policy coverage.
- Verified with `cargo test --workspace`, `cargo check --workspace
  --all-targets`, `npm test`, `npm run build` and `cargo fmt --all`.

### Known limitations

- Language-model refinement is optional and outside the deterministic path.
- Maintenance runs in-process through a CLI, MCP or desktop worker.
- Feedback is an opinion with a neutral prior; it never promotes a memory to
  verified.
- Thai and English remain the prioritized languages.

## [0.3.0] - 2026-12-22

Multi-layered cognitive and agentic memory. Additive schema v9; v8 vaults
migrate forward and existing memories, documents, graph rows, claims,
proposals, organization data and audit history are preserved.

### Added

- Cognitive memory layers over the existing store: working, episodic,
  semantic and procedural. `MemoryKind` remains authoritative; the layer view
  is computed and project/strategic memories stay semantic.
- Working memory sessions and items with goals, tasks, observations,
  hypotheses, retrieved evidence, decisions and questions; per-item and
  per-session expiry, pinning, importance ranking and budgeted context
  assembly for agents.
- Deterministic candidate extraction, multilingual layer classification,
  explainable attention scoring, content normalization and encoding plans.
  Thai and English cues are covered; no model is required.
- Agentic observation pipeline: source persistence, classification, attention,
  full-vault exact duplicate detection, association, entity resolution,
  policy decision, encode or proposal, then durable events.
- Scoped autonomy policies (`global`, `agent`, `project`, `memory`) with
  Observe, Assisted, Autonomous and Restricted levels. Destructive,
  non-reversible, protected and sensitive operations escalate to review.
- Reviewable memory proposals for encode, update, archive, link,
  consolidation and supersession, with idempotency keys, before/after
  history, revision guards and reversible apply.
- Durable cognitive event outbox with unique event keys, compare-and-set
  claims, leases, bounded retries, dead-letter parking and idempotent handlers
  for indexing, usage initialization and association.
- Episodic consolidation: related-episode clustering, extractive synthesis,
  inference-only verification, `derived_from` links to every source episode
  and reversible apply that archives only the synthesized memory.
- Reflection engine: recurring patterns, unresolved questions, knowledge
  gaps, procedure reviews, duplicate concepts, contradictions, stale knowledge
  and organization suggestions, recorded as runs and optional proposals.
- Explainable cognitive retrieval on top of hybrid search with goal, working
  context, dense, temporal, graph, entity, source reliability, usage,
  contradiction and freshness signals; lexical fallback for empty semantic
  queries; explicit retrieval counters and feedback.
- CLI `khem cognitive` command group, MCP cognitive tools, and a desktop
  Cognitive hub for overview, working memory, proposals, autonomy, reflection,
  observation and inspection.
- Documentation: `docs/COGNITIVE_MEMORY.md`.

### Changed

- `update_memory` and `create_memory` now share transaction-aware write
  helpers (`insert_memory_row`, `update_memory_row`) with proposal execution,
  so reviewed changes keep the same validation, revisions and audit behavior.
- Attention and retrieval reasons are stored/returned with results instead of
  being recomputed by each interface.

### Tests

- Core: 390 passed, 0 failed, 8 ignored at the time of the cognitive-layer
  verification, including the 24-test cognitive suite.
- Desktop frontend: 135 passed across 31 Vitest files.
- CLI: 13 passed (10 CLI integration, 2 MCP client, 1 security) at the time of
  the cognitive-layer verification.

### Known limitations

- Association scoring in one observation examines a bounded recent window;
  exact duplicates are checked across the whole active vault.
- The event outbox is processed in-process; there is no distributed queue.
- Consolidation and reflection are deterministic extractive summaries and
  produce proposals, not autonomous truth.
- Thai and English are the prioritized languages.

## [0.2.2] - 2026-12-21

Neural embeddings and semantic retrieval. No database schema change; existing
vaults open unchanged.

### Added

- `NeuralEmbedder`: real transformer embeddings from a local GGUF model through
  llama.cpp. CPU inference with optional GPU backend features, batch inference,
  L2-normalized output, query/document instruction prefixes and a bounded token
  window. No cloud API and no telemetry.
- Model registry and provider selection in configuration (`auto`, `neural`,
  `hashing`), model identity (file name, width, content fingerprint) and a
  model directory under the vault.
- Embedding lifecycle: per-model vector rows, model-change detection,
  incremental re-embedding by content hash, batched indexing, embedding status
  (embedded, pending, dirty, stored models) and explicit pruning of inactive
  vectors.
- CLI: `khem embeddings status|models|init|pull|rebuild|prune`, plus
  `--mode hybrid|lexical|semantic` and `--min-similarity` on search.
- Desktop: embedding status card in Settings, local GGUF installation and a
  rebuild action; search mode selector on the Search page.
- MCP: the configured embedder is used by search and indexing tools; search
  results carry the embedding provider, model and dimensions, and per-hit
  vector/graph scores.

### Changed

- Reciprocal rank fusion down-weights the lexical channel (0.6) relative to
  dense, graph and cue channels, and English function words are dropped from
  FTS expressions unless the whole query is stopwords.
- Rebuilding the index now replaces only the active model's vectors; other
  models remain available as a rollback path.
- `RetrievalQuery` gained `mode` and `min_similarity`; `Embedder` gained
  default `embed_query`, `embed_batch` and `is_neural` methods.
- MCP `serve_stdio_*` entry points take the embedding provider explicitly.

### Tests

- Real-model harness (`KHEMNORA_TEST_MODEL`): determinism, unit norm, batch
  equivalence, semantic similarity and Thai/mixed-text safety.
- Index lifecycle: model switching preserves old vectors, rebuild is scoped,
  pruning is explicit, an interrupted embedding pass rolls back and resumes,
  and indexing uses the batch API.
- Retrieval: search-mode channel selection, similarity floor, query-side
  embedding and stopword handling.
- Retrieval-quality benchmark over 20 labelled memories and 12 English/Thai
  queries; results are recorded in `docs/EMBEDDINGS.md`.

### Known limitations

- No model weights are bundled. Nomic v1.5 is English-first; Thai semantic
  search needs a multilingual model.
- The Hugging Face download path was not exercised in the release environment;
  manual local installation was.
- GPU offload was not built or measured in this release.

## [0.2.1] - 2026-12-20

Desktop feature accessibility patch. Existing 0.2.0 tags and release artifacts
are unchanged.

**Release status:** 0.2.1 artifacts were built, signed and verified locally
from the `v0.2.1` tag. Windows packages are signed with a self-signed
development certificate: the chain is untrusted and the signatures are
untimestamped. See `RELEASE_NOTES.md`.

### Added

- Integrations screen in the desktop app with three coherent tabs: MCP, CLI
  and system health.
- MCP management: server status (stdio endpoint, protocol, tool catalogue),
  a supervised local server session with start/stop and bounded redacted logs,
  named client creation with least-privilege capability presets, one-time
  credential display, capability editing, token rotation and revocation.
- Generated MCP client configuration for Claude Desktop/Cursor (`mcpServers`)
  and VS Code (`servers`, explicit `stdio`), built from the real CLI path. The
  token is never persisted by the backend or the frontend.
- CLI integration: discovery across override, managed, bundled, PATH and
  development locations, version probing, managed install, additive and
  reversible user PATH integration, duplicate detection and verification from
  a newly spawned PowerShell session.
- System health screen driven by live backend data: application and
  installation path, vault location and schema, encryption, database
  integrity, FTS/vector coverage, retrieval smoke test, ANN state and
  fallback, backups, audit-chain verification, MCP checks and CLI/PATH state.
- Core diagnostics module shared by the desktop and future CLI reporting.
- Public MCP tool catalogue and stream transport seam in the core.

### Changed

- The desktop backend keeps the unlocked vault handle so encrypted audit
  chains can be verified without exposing key material to the webview.
- The Windows packaging script bundles the CLI with the desktop installer so a
  fresh MSI install can offer CLI installation without a separate download.

### Tests

- Rust backend integration tests for MCP client lifecycle, configuration
  generation, settings validation and live diagnostics.
- Real MCP client connection tests over stdio, including capability denial and
  revoked-token rejection without secret leakage.
- Frontend interaction tests for the Integrations screen, one-time secrets,
  destructive confirmations, CLI verification, health states and Thai
  rendering.

### Fixed

- The desktop webview now has a restrictive Content-Security-Policy instead of
  `null`: scripts load only from the application, connections are limited to
  Tauri IPC, and objects, frames and remote content are refused.
- The project workspace now applies its tag or entity scope to assembled
  context, so a project context no longer includes unrelated knowledge.

### Desktop redesign and live updates

- Goal-based navigation: Home, Knowledge (memories, documents, projects),
  Search (search, context builder), Connections, Activity (recent changes,
  audit) and Settings (eight purpose-based sections, including external AI
  connections).
- Central typed event bus with stable event ids, per-resource revision
  ordering, de-duplication, vault identity and subscriber filters.
- Cross-process reconciliation: a `vault_revision` command exposes an opaque
  change token (audit head, collection counts and SQLite `data_version`). A
  bounded watcher checks every 5 seconds, pauses while hidden and checks on
  focus, so CLI, MCP, indexing and maintenance changes reach open views
  without navigation or manual refresh.
- Reusable dialog, confirmation, toast and side-panel components; capture and
  edit workflows keep their form, validation and one-time results in context.
- Memory workflow redesign with contextual details, provenance, revision
  history, archive/delete confirmations and stale-edit conflict handling.
- Optional `expectedRevision` on memory updates: the backend rejects a write
  that would overwrite a newer revision.
- English and Thai strings for the new interface; other locales fall back to
  English through a shared build-time helper instead of duplicating it.
- Tests for event delivery, duplicate/stale suppression, vault reconciliation,
  dialog focus and cancellation, toast lifecycle, conflict recovery and the
  redesigned memory workflow; the packaged Windows app was also driven through
  create, edit and a live CLI update.

### KHEMNORA Evolution

- Organization domain with additive schema v8: spaces, hierarchical
  collections, many-to-many memberships with at most one primary location,
  safe archive/delete/move semantics, tag maintenance (rename, merge, delete,
  usage) and saved views.
- Desktop `Knowledge → Spaces`: hierarchical navigator, space/collection
  management, collection contents with bulk selection, add-to-collection and
  a tag manager.
- Memory detail shows its organization memberships and can add/remove
  collections or change the main location.
- Saved views store and reapply the knowledge-list filters.
- Connections shows relationship provenance (user, agent, system, suggested,
  evidence or not recorded) and can remove a relationship with confirmation.
- Optional `expectedRevision` on memory updates rejects stale edits instead of
  overwriting a newer revision.
- Organization, tag and saved-view writes publish typed events after commit and
  participate in cross-process reconciliation through the vault revision token.
- Tests: seven Core organization tests (including v7 → v8 migration), a
  desktop command round-trip, provenance unit tests and organization UI flows;
  74 frontend tests in total. Measured at 10K memberships: collection page
  14 ms, tree 3 ms, memberships 0.2 ms.

## [0.2.0] - 2026-12-20

First stable release of the 0.2 series. It includes everything from
[0.2.0-1] (signed update channel, supervised Windows updates with rollback,
`khem recovery app`) plus the Phase 9 security work, the Phase 10 retrieval
performance work and the Phase 11 knowledge intelligence layer described below.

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
- Persistent IVF-Flat ANN index stored in the vault database with model,
  dimension, metric and normalization metadata; incremental assignment,
  cascade deletion, atomic rebuild, verification, corruption fallback and exact
  rescoring.
- `khem ann status|build|rebuild|verify|configure|drop`.
- Retrieval diagnostics: `ann_used`, `ann_fallback`, `ann_scanned`,
  `ann_nprobe`, `ann_added` and `ann_ms`.
- Schema migration v6: ANN metadata, centroids and assignments plus
  importance-ordered memory indexes.
- Knowledge intelligence layer (Phase 11): bitemporal claims with separate
  valid and transaction time, subject-predicate-object structure, scope and
  units, explicit evidence and source reliability, duplicate/near-duplicate/
  contradiction/supersession/temporal-difference relation candidates, and
  explainable confidence that stays unknown without evidence.
- Entity intelligence: Unicode-aware name folding, alias kind/language/
  confidence/provenance, explained resolution with ambiguity reporting,
  memory-entity link provenance, relationship validation, and merge proposals
  with preview, approval, applied history and guarded reversal. Merged entities
  are kept as redirects.
- Reversible consolidation: preview/propose/review/apply/revert for memory
  consolidation, with complete before/after snapshots, preserved source
  memories, revision entries and audit integration.
- Bounded, resumable knowledge jobs with cursor, processed count, batch limits,
  error reporting and terminal status.
- Schema migration v7: claims, evidence, source reliability, knowledge
  relations, consolidation proposals and history, entity merge history,
  knowledge jobs, plus additive alias/entity/memory-entity columns.

### Changed

- Base candidate selection uses a partial importance/recency index instead of
  sorting the vault; FTS filtering is bounded before metadata joins; the dense
  channel reads only the bounded candidate set; optional filters are emitted
  as dynamic SQL instead of correlated `OR` predicates.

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
