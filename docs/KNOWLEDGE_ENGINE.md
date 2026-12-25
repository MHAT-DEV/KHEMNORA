# Read-only knowledge engine and AI Brain retrieval

Version 0.5.0 adds a dedicated read-only knowledge engine under the vault
directory. It indexes Git-backed code, documentation, design files and token
definitions into immutable snapshots, then serves provenance-tagged retrieval to
the CLI, MCP, desktop UI and combined AI Brain retrieval.

The primary vault database and schema v13 are unchanged. External repository
content is always untrusted data: it is never executed, never written into
memory automatically, and never treated as trusted instructions.

## Storage and isolation

The engine owns `<vault_dir>/knowledge-engine/` and never opens the primary
vault database for writing:

```text
knowledge-engine/
  sources/    managed bare Git workspaces (one per source)
  snapshots/  immutable per-source, per-generation snapshot directories
  manifests/  atomic JSON manifests for registered sources
  staging/    transient clone/index work, safe to discard
  cache/      reserved engine-local cache area
  indexes/    reserved engine-local index area
  .engine.lock
```

Each snapshot directory contains:

- `knowledge.db`: a small SQLite database with its own schema version (currently
  `2` in the v0.5.1 development line) and extraction schema version (`2`). It stores documents, symbols,
  design tokens, chunks, vectors and provenance. It is a separate format from
  the primary vault database.
- `snapshot.json`: descriptor binding source id, generation, revision, schema
  versions and database SHA-256.

Every query connection goes through one opening path with
`SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NO_MUTEX`, `PRAGMA query_only = ON` and
`PRAGMA trusted_schema = OFF`. `verify` recomputes the snapshot SHA-256 and
runs SQLite integrity checks; search/read verify manifest, descriptor, schema
and snapshot identity before opening. Status and diagnostics also run a write
probe against the read-only connection and report enforcement. The read-only
flag is enforced at the storage, engine API and connection layers; there is no
write API for knowledge documents or snapshots.

Snapshot publication is atomic through manifest replacement: a new generation
is built and validated in its own directory, then one atomic manifest write
switches `active_generation`. The previous verified snapshot is retained for
rollback (default retention: five snapshots). Failed updates keep the prior
active snapshot and record `last_error` on the source.

An exclusive advisory file lock serializes mutations (add, update, pin,
rebuild, rollback, enable/disable, remove, recover). Readers hold a shared lock
during queries so a retired snapshot is not removed under an open query.
`recover` removes stale staging directories, orphan snapshots and staging
fallback state, and fails closed if it cannot restore a valid snapshot.

## Git source safety

Sources may be HTTPS URLs, SSH Git URLs/SCP-style addresses without embedded
passwords, or existing local Git repositories. HTTPS URLs with credentials,
control characters, option-like values and malformed addresses are rejected.

Git runs as a direct child process, never through a shell. The engine disables
hooks (`core.hooksPath` to an empty managed directory), disables interactive
credential prompts, uses bounded stdout/stderr log files with a timeout, and
kills the child on timeout or overflow. Clone/fetch/checkout operate only in
the managed source workspace or staging directories. Log output is sanitized
before it is stored in a manifest error.

Repository files are scanned with explicit limits: maximum files, file size
and total bytes (see `IndexLimits` defaults). Symlinks, path traversal,
unusual files, secret-like files (`.env`, key/credential/keystore patterns),
lockfiles, vendor/build directories, private keys, binary content and
secret-looking content are skipped or excluded and listed as skipped where
appropriate. Images are excluded (`binary image excluded`); license files are
detected for metadata even when they have no supported source extension.

## Indexing and Knowledge Packs

Indexing is deterministic and read-only:

- Files are classified into `code`, `design`, `docs`, `config` or `other`.
- Language support covers common source, style, markup, configuration, markup
  documentation and plain text files. A package-provided hint
  (`khemnora-pack.json` or `knowledge-pack.json`, size-limited) can set pack
  display metadata.
- In v0.5.1 development, Rust, TypeScript/TSX, JavaScript/JSX and Python use
  Tree-sitter AST extraction with line/column ranges, parents, imports and
  references (`docs/AST_CODE_INTELLIGENCE.md`). Unsupported languages and
  parser failures fall back to the language-specific lexical rules; see
  limitations. Snapshot metadata records the extraction strategy, parser
  registry version and per-source AST/fallback counts.
- Design tokens are extracted from CSS custom properties/media values and
  token-like JSON keys, plus design files/classes.
- Documents are chunked with bounded line windows and hashed with SHA-256.
  Dense vectors use the existing deterministic `HashingEmbedder` (256
  dimensions), not a neural model.
- Updates are incremental: unchanged documents (same repository-relative path
  and content hash) are copied from the previous validated snapshot database
  (`chunks`, vectors, symbols and design tokens) instead of re-extracted;
  changed, added and deleted paths are handled explicitly.

A registered source also produces a Knowledge Pack view: stable pack id,
metadata, extraction schema version, content fingerprint, license and full
provenance. Packs are inspected with `khem brain pack list|show`; they are not
a separate marketplace or remote installer.

## Retrieval

`khem brain search` exposes three modes: `hybrid`, `lexical` and `semantic`.
Hybrid retrieval combines independent channels:

1. FTS5 BM25 lexical search over document/chunk text.
2. Dense vector similarity over the configured embedding provider. The
   default is deterministic hashed embeddings explicitly reported as a
   fallback; a lazy local GGUF provider is opt-in
   (`docs/KNOWLEDGE_EMBEDDINGS.md`).
3. Exact symbol-name lookup in the symbols table.
4. Design-token lexical matching where applicable.

Channels are fused with reciprocal rank fusion (`k=60`), then returned with
channel labels, scores, line ranges, symbols, design tokens and full provenance
(source id/name, origin, revision, generation, path, content hash, license,
index revision and trust). Hints are read-only and marked
`untrusted_content: true`.

Each hit passes source/category/language filters and skips disabled sources.
The result carries `read_only: true`. In v0.5.1 development the in-memory query
cache is shared across compatible engine instances in one process, bounded at
256 entries with LRU eviction, keyed by root scope, snapshot token, embedding
provider identity and normalized query, and invalidated on index generation
changes (`docs/KNOWLEDGE_CACHE.md`).
reuses repeated identical queries on the same `KnowledgeEngine` instance and is
invalidated whenever the active snapshot changes. CLI/MCP/Tauri commands build
an engine per operation, so this cache benefits long-lived engine instances,
not separate processes.

`khem brain read <source-id> <path>` reads only an indexed document from the
active snapshot; sensitive files excluded from indexing are not readable.

## AI Brain integration

`khem brain ask` and MCP `brain_retrieve` combine the primary memory store's
retrieval with external knowledge retrieval in one response. Memory evidence
and external evidence keep separate typed fields and provenance; external
results are marked `untrusted_external: true`, `read_only: true` and remain in
the `external_knowledge` channel. No external hit is inserted into memory by
retrieval.

Promotion is explicit only: `promote_knowledge_hit` copies one chosen external
hit into the primary vault as a new memory tagged `external-knowledge`, with
metadata `origin: external_knowledge`, `source_untrusted: true` and full source
provenance (id, origin, revision, path, content hash, license, generation and
index revision). The caller chooses the memory kind/content; the original text
stays available through provenance.

## Interfaces

CLI (`khem brain ...`, every command supports `--json`):

```powershell
khem brain source add https://host/owner/repo.git --name "Design System" --pack-category design
khem brain source list
khem brain source status <source-id>
khem brain source update <source-id>
khem brain source pin <source-id> --reference <branch-tag-or-commit>
khem brain source rebuild <source-id>
khem brain source rollback <source-id>
khem brain source disable <source-id>          # or enable
khem brain source remove <source-id> --yes     # explicitly deletes engine data
khem brain pack list
khem brain pack show <source-id>
khem brain search "hybrid retrieval" --symbol hybrid_search --mode hybrid
khem brain read <source-id> path/to/file.rs
khem brain ask "how does retrieval work?" --limit 8
khem brain status
khem brain verify [source-id]
khem brain recover
```

Tauri commands (called by the desktop Knowledge Engine page): `knowledge_status`,
`knowledge_sources`, `knowledge_packs`, `knowledge_add_source`,
`knowledge_update_source`, `knowledge_pin_source`, `knowledge_rebuild_source`,
`knowledge_rollback_source`, `knowledge_set_source_enabled`,
`knowledge_remove_source`, `knowledge_verify_source`, `knowledge_verify_all`,
`knowledge_recover`, `knowledge_search`, `knowledge_read`, `knowledge_symbols`
and `knowledge_brain_retrieve`.

MCP tools: `knowledge_search` (`Search` capability), `knowledge_read` (`Read`
capability) and `brain_retrieve` (`Search` capability). All return external
content marked untrusted and read-only; none is an automatic promotion path.

Desktop: a Knowledge Engine page (navigation id `engine`) shows engine status,
add/update/verify/rebuild/rollback/enable/disable/remove source actions,
knowledge packs and search/read results with provenance. New UI strings are in
`en/knowledgeEngine.ts`; other locales use the existing documented English
fallback until translated.

## Verification and benchmarks

Tests cover lifecycle and read-only enforcement, integrity verification,
secret/binary exclusion, hybrid/semantic/symbol/design retrieval, cache and
provenance, update failure rollback and snapshot retention, pin/rebuild,
disable/enable and recovery, path traversal/origin validation, remove cleanup
isolation, combined Brain retrieval with no automatic promotion, MCP capability
enforcement, CLI JSON workflows and the desktop Knowledge Engine page.

Reproducible micro-benchmark (synthetic local Git repository; not a claim about
arbitrary repositories):

```powershell
cargo run --release -p khemnora-core --example knowledge_engine_bench
```

A recorded release-profile run is in
`docs/release-evidence/knowledge-engine-benchmark.json` (Windows x86_64,
240 fixture documents + LICENSE, 420 extracted symbols). That run measured:
initial clone+index 7,024 ms, incremental update after modify/add/delete
2,200 ms, cold hybrid symbol+text search mean 8.96 ms, warm cache-hit search
mean 1.59 ms, with read-only probe true and snapshot verification OK.

## Honest limitations

- Symbol extraction uses Tree-sitter for Rust, TypeScript/TSX, JavaScript/JSX
  and Python; other languages and parser failures use lexical fallback.
  Relationships are syntax-level only, not semantic type resolution. The
  v0.5.0 release used lexical regex extraction only.
- Semantic vectors default to deterministic hashed embeddings explicitly
  reported as fallback. A lazy local GGUF provider exists behind the
  `KHEMNORA_KNOWLEDGE_EMBEDDING_*` configuration, but no real local model was
  installed in the release environment, so learned semantic quality is not
  tested. No multilingual semantic quality is claimed.
- Images, binaries, secrets and unsupported extensions are intentionally not
  indexed. A repository that relies on those formats will be partially indexed.
- The shared query cache is in-process only; it does not persist across
  processes. It is bounded and scoped per engine root.
- The engine is designed for one desktop application process coordinating
  through advisory file locks; the lock prevents concurrent mutations within
  and across processes using the same lock file, but network filesystems with
  unreliable locking are not a supported storage location for the vault.
- The engine does not fetch credentials interactively. Private repositories
  require whatever credential helper/SSH agent the host Git already has
  configured; failures are reported without hanging on prompts.
