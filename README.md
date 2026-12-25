# KHEMNORA

**Local-first AI memory and knowledge OS, written in Rust.**

KHEMNORA is a standalone memory and knowledge system shared by humans and AI
agents. It owns the whole knowledge lifecycle - storage, memory, retrieval,
relationships, knowledge graphs, consolidation, context assembly and agent
integration - and runs entirely on your machine against one SQLite vault. The
CLI, MCP server, Agent API and desktop application share the same Rust core and
the same database.

There is no mandatory external service, no telemetry and no listening socket.
Optional AI providers are exactly that: optional.

## Design principles

- **Local-first.** Knowledge lives in one vault you own and can copy. The
  product works offline; network AI is opt-in.
- **One authority, rebuildable derivatives.** `documents` and `memories` are
  authoritative. FTS rows, embeddings and the content-hash ledger can always be
  rebuilt with `khem index --rebuild`.
- **Provenance before deletion.** Corrections create revisions, merges archive
  the source, supersession keeps the old fact as history, and permanent deletes
  require explicit confirmation and are audited.
- **Explicit boundaries.** Storage access, MCP capabilities, vault keys and
  audit records each have their own enforced boundary, not just a UI rule.
- **Evidence over claims.** Performance, encryption and security statements are
  backed by tests and reproducible harnesses, including the ones that did not
  reach their target.

## Capabilities

### Memory architecture and lifecycle

Memories carry stable UUIDs, kind, tags, cue anchors, confidence, verification
status, importance, temporal validity, metadata and full revision history.
Capture, extraction, validation, linking, consolidation, update, archive and
explicit deletion are separate operations. Original evidence is preserved.

### Cognitive and agentic memory

Working, episodic, semantic and procedural memory share the existing store.
Agents observe input, classify it, score attention, deduplicate, associate
entities and memories, and then either recommend, prepare a reviewable
proposal, or apply a permitted reversible change according to a scoped
autonomy policy. Working memory is session-scoped and expiring; consolidation
synthesizes episodes only as reviewable inferences and keeps the originals;
reflection produces traceable findings instead of self-modification. A durable
event outbox drives indexing and cache invalidation with idempotent retries.
See [`docs/COGNITIVE_MEMORY.md`](docs/COGNITIVE_MEMORY.md).

0.3.1 adds the real-time engine: persisted remember/enrich/associate/conflict/
ignore decisions, an eleven-signal configurable score model, per-agent and
per-project protection limits, adaptive context packages with provenance and
expansion requests, reversible task feedback and durable maintenance tasks.
See [`docs/REALTIME_MEMORY_ENGINE.md`](docs/REALTIME_MEMORY_ENGINE.md).

0.3.2 adds bounded self-learning retrieval and memory evolution: pairwise
retrieval multipliers per project/task context, reversible memory utility
estimates with temporal decay and recovery, context-aware personalization,
reviewable evolution findings, and a local Thai/English evaluation harness.
See [`docs/SELF_LEARNING.md`](docs/SELF_LEARNING.md).

### Knowledge graph

Entities with aliases and typed relationships, memory-entity links,
breadth-first traversal, duplicate detection, contradiction candidates and
consistency validation. Phase 11 adds explained entity resolution, multilingual
alias metadata, merge proposals with previews, and reversible merges that keep
the source entity as a redirect. The Knowledge Quality view groups duplicate,
conflict, outdated and weak-provenance candidates with their evidence; dismiss
and resolve decisions are stored separately and never modify a memory.

### Hybrid retrieval

SQLite FTS5/BM25, dense vector similarity, cue anchors, metadata and temporal
filters, and graph expansion are fused with reciprocal rank fusion. Thai,
Chinese, Japanese and Korean unsegmented runs are bigram-indexed for
dictionary-free substring matching. Lexical and cue matches are searched across
the whole filtered scope, so an exact match is never lost just because the vault
grew past the recency-bounded candidate pool. A persistent IVF-Flat ANN index
proposes dense candidates inside the same filtered scope; the final dense score
is exact, and a missing, stale, incompatible or corrupt index falls back to the
exact scan.

### Local neural embeddings and text generation

Dense vectors can come from a real transformer running fully offline: any GGUF
embedding model is loaded through llama.cpp on the CPU (optional GPU features),
with no cloud API and no telemetry. Model identity, dimensions and a content
fingerprint are stored beside every vector, so switching models never mixes
incompatible vectors and never deletes the previous set. Search modes select
`hybrid`, `lexical` or `semantic` channels. The same runtime also generates text
from GGUF instruct models with streaming, cancellation and context limits; the
CLI (`khem generation`) and Settings expose it, and encoder-only models are
refused. See [`docs/EMBEDDINGS.md`](docs/EMBEDDINGS.md) for model choices,
licenses, installation and measured retrieval quality,
[`docs/GENERATION.md`](docs/GENERATION.md) for generation, and
[`docs/MEMORY_AI.md`](docs/MEMORY_AI.md) for AI-assisted memory enrichment,
knowledge extraction, bounded summarization and explicit model capability
evaluation. The Thai/English benchmark reports cross-language groups and the
embedder identity, so a lexical hashing run is never presented as semantic
multilingual evidence.

### Context and handoff

Task-aware, budgeted context assembly with progressive retrieval,
deduplication, sentence-aware compression and source traceability. Handoff
packages carry goal, constraints, decisions, open questions, next steps and
evidence.

### Memory intelligence

Temporal validity, evidence-calibrated confidence, explainable utility and
freshness scoring, advisory decay that never deletes, near-duplicate and
contradiction detection, and provenance-complete synthesis.

### Knowledge intelligence and temporal reasoning

Typed subject-predicate-object claims with separate valid time and transaction
time, evidence-aware confidence, duplicate and contradiction candidate
generation, and explicit supersession. Entity merges and memory consolidation
are proposal-first: preview, review, apply, and a guarded reversal that refuses
to overwrite later changes. Nothing is deleted by deduplication or
consolidation. See [`docs/PHASE11.md`](docs/PHASE11.md).

### Read-only knowledge engine

Git-backed code, documentation, design files and design tokens can be indexed
into immutable, read-only snapshots stored separately under
`<vault>/knowledge-engine/`. Hybrid search fuses FTS5/BM25, hashed-vector
similarity, exact symbols and design tokens with reciprocal rank fusion. Every
hit carries full source provenance and stays untrusted external data. AI Brain
retrieval (`khem brain ask`, MCP `brain_retrieve`) combines memories and
external knowledge without automatic promotion; promotion is an explicit
caller action. The primary vault schema is unchanged. See
[`docs/KNOWLEDGE_ENGINE.md`](docs/KNOWLEDGE_ENGINE.md) for storage isolation,
Git safety, packs, interfaces, verified limits and the reproducible benchmark.

### Agent integration

An MCP server over stdio (JSON-RPC 2.0) with 25 tools, per-client identities,
per-tool capabilities (`read`, `search`, `create`, `update`, `delete`, `admin`),
audited denials, and a reusable Agent Skill. The `AgentApi` enforces
deduplication, provenance and verified writes. Read-only external knowledge
tools are `knowledge_search`, `knowledge_read` and `brain_retrieve`.

### Security

- **Encrypted vault.** SQLCipher-compatible encrypted SQLite through SQLite3
  Multiple Ciphers: AES-256-CBC with HMAC-SHA512 authentication under SQLCipher 4
  settings. Pages, indexes, FTS content, revisions and metadata are encrypted.
  WAL pages are encrypted; temporary storage is memory-only.
- **Key lifecycle.** A random root secret is wrapped by a master key held in the
  OS credential store and by a user-held recovery key. Database and audit keys
  are derived with domain separation. Rotation, recovery-key replacement and
  encrypted backup/restore are built in.
- **MCP identity and authorization.** Each client has its own high-entropy
  bearer token, stored only as a SHA-256 hash. Capabilities are checked at the
  service boundary, revocation and permission changes apply to open sessions,
  and denied operations are audited.
- **Tamper-evident audit.** A SHA-256 hash chain over canonical records plus an
  HMAC-protected checkpoint kept outside the database, so modification,
  reordering and covered truncation are detectable.
- **Rebuildable ANN index.** IVF-Flat metadata and assignments live in the
  encrypted vault, update transactionally with embeddings, and never bypass
  metadata filters or MCP authorization.

The threat model and its limits are documented in [`SECURITY.md`](SECURITY.md).

### Desktop application

Tauri 2 + React + TypeScript with ten views - Dashboard, Memory Explorer,
Knowledge Browser, Search, Graph, Timeline, Context Builder, Projects, Agent
Activity and Settings - plus Light/Dark/System themes and eight languages
(English, Thai, Japanese, Korean, Simplified Chinese, Spanish, German, French)
or System language.

### Updates and recovery

GitHub Releases-backed Stable and Beta channels with signed updater artifacts,
explicit install consent, supervised Windows updates with rollback, and
independent `khem recovery` tooling for the vault and the application.

## Architecture

```
┌────────────────────── interfaces ──────────────────────┐
│  CLI (`khem`)   MCP server   Agent API   Desktop UI     │
└───────────────────────────┬────────────────────────────┘
                            │ one Rust core
                  ┌─────────▼──────────┐
                  │   khemnora-core   │
                  │  store, memory,   │
                  │  graph, retrieval,│
                  │  context, vault,  │
                  │  auth, audit      │
                  └─────────┬──────────┘
                            │
              ┌─────────────▼─────────────┐
              │  encrypted SQLite vault   │
              │  authoritative knowledge  │
              │  + rebuildable indexes    │
              └───────────────────────────┘
```

### Repository layout

```
crates/
  khemnora-core/     Memory model, storage, retrieval, graph, context, MCP,
                     vault encryption, MCP auth and audit chain
    migrations/      Versioned SQL schema (v1..v10)
  khemnora-cli/      `khem` command line interface
  khemnora-sqlite/   SQLCipher-compatible encrypted SQLite native library
  khemnora-supervisor/  Windows update supervisor and rollback
apps/
  desktop/           Tauri 2 + React + TypeScript desktop application
skills/
  khemnora/          Reusable Agent Skill
docs/                Phase reports, encryption, recovery, updates, limitations
scripts/             Windows release packaging
```

## Technology stack

| Layer | Technology |
| --- | --- |
| Core engine | Rust (stable, edition 2021) |
| Storage | SQLite via `rusqlite`, encrypted by SQLite3 Multiple Ciphers, FTS5, WAL |
| Vectors | Local deterministic feature-hashing embeddings stored as f32 BLOBs |
| ANN | SQLite-backed IVF-Flat, a rebuildable derived index with exact rescoring |
| Desktop shell | Tauri 2 |
| Desktop UI | React 18, TypeScript, Vite |
| Agent integration | MCP over stdio (JSON-RPC 2.0), CLI, Agent Skill |
| AI providers | Optional OpenAI-compatible HTTP APIs |
| Platform | Windows 10/11 x64 (desktop + CLI); Linux x64 (CLI). Other platforms are not release-verified |

## Supported platforms and prerequisites

- **Windows 10/11 x64** is the supported release platform for the desktop app
  and CLI. WebView2 is required for the desktop app (present on current
  Windows).
- **Linux x64** ships the CLI (static musl build, `.deb` and `.tar.gz`). The
  Linux desktop bundle is not part of the 0.2.x release; Linux key storage uses
  a 0600 key file because Secret Service integration is not implemented.
- **Rust** stable with the MSVC toolchain, **Node.js 20+** and npm to build from
  source.
- No network connection is required at runtime. AI features need a reachable
  OpenAI-compatible endpoint.

## Installation

### Prebuilt Windows release

Download the latest artifacts from GitHub Releases, or build them locally into
`dist/release/`:

- `KHEMNORA_<version>_x64_en-US.msi` - Windows installer
- `KHEMNORA_<version>_x64-setup.exe` - NSIS installer
- `khem.exe` - portable CLI
- `khemnora-desktop.exe` - portable desktop app

Installers are not code-signed, so Windows SmartScreen may warn. The supported
installation scope, upgrade paths, coexistence rules and recovery steps are in
[`INSTALLATION_AND_UPGRADE.md`](INSTALLATION_AND_UPGRADE.md). No 0.2.1 GitHub
Release has been published yet.

### Prebuilt Linux release (CLI)

Download `khem_<version>_amd64.deb` or `khem-<version>-linux-x86_64.tar.gz`
from GitHub Releases:

```bash
sudo dpkg -i khem_<version>_amd64.deb
# or
tar -xzf khem-<version>-linux-x86_64.tar.gz
./khem-<version>-linux-x86_64/khem --version
```

The binary is statically linked (musl), so it does not need a Rust toolchain or
a system SQLite. Vault keys fall back to protected key files on Linux; see
[`docs/KNOWN_LIMITATIONS.md`](docs/KNOWN_LIMITATIONS.md).

### Build from source

Neural embeddings compile llama.cpp, so the build needs a C++ toolchain with
CMake and libclang (set `LIBCLANG_PATH` if clang is not on the default search
path). `cargo build --no-default-features` builds without neural support.

```powershell
cargo build --workspace

cd apps/desktop
npm install
npm run tauri dev

# Package a Windows release
cd ../..
pwsh -File scripts/package-windows.ps1
```

## Quick start

The vault defaults to `%APPDATA%\KHEMNORA`; override it with `--vault <dir>` or
`KHEMNORA_VAULT`.

```powershell
# Create an encrypted vault. The recovery key is printed once.
khem init

# Store and retrieve memories
khem mem add semantic "SQLite WAL lets readers run during a write" --tag sqlite --verification user_provided
khem mem list --kind semantic
khem search "how does WAL work" --tag sqlite --limit 5
khem search "WAL concurrency" --explain   # why each hit was returned

# Context and handoff for an LLM task
khem context "explain WAL concurrency" --profile balanced --budget 1200
khem handoff "continue the storage work" --budget 800

# Knowledge graph
khem entity add SQLite --type database
khem rel add <from-entity-id> used_by <to-entity-id> --confidence 0.9
khem graph show <entity-id> --depth 2

# Knowledge intelligence: claims, integrity, reversible consolidation
khem knowledge claim add Acme employees 120 --number 120 --unit people --valid-from 2024-01-01T00:00:00Z --valid-to 2025-01-01T00:00:00Z
khem knowledge claim list --subject Acme
khem knowledge claim history <claim-id>        # every superseded version, oldest first
khem knowledge claim explain <claim-a> <claim-b>  # contradiction, temporal, duplicate
khem knowledge claim undo-supersede <claim-id> --note "wrong correction"
khem knowledge entity alias-list <entity-id>
khem knowledge entity alias-remove <entity-id> "ACME"
khem knowledge scan --near-threshold 0.5
khem knowledge consolidate preview <target-memory-id> <member-memory-id>
khem knowledge proposal review <proposal-id> --approve
khem knowledge proposal apply <proposal-id>
khem knowledge proposal revert <proposal-id>
khem knowledge job create --kind integrity_scan --batch-size 50

# Operations
khem stats
khem ann status
khem ann rebuild
khem ann verify
khem audit --verify
khem backup --to D:\backups\khemnora.db
khem recovery status

# Portable user-owned knowledge (memories, sources, revisions, links)
khem export --to D:\exports\khemnora-memories.json
khem import --from D:\exports\khemnora-memories.json --dry-run
khem import --from D:\exports\khemnora-memories.json

# Read-only external knowledge and combined Brain retrieval
khem brain source add D:\repos\design-system --name "Design System"
khem brain source list
khem brain search "button tokens" --symbol Button --mode hybrid
khem brain read <source-id> src/Button.tsx
khem brain ask "How is the button styled?" --limit 8
khem brain verify
khem brain recover
```

Every command accepts `--json` for machine-readable output.

**Keep the recovery key.** The master key lives in Windows Credential Manager
(on Linux, a 0600 key file; or `KHEMNORA_MASTER_KEY` for headless use). If the
credential entry is lost, the recovery key is the only way back into the vault.

## Vault encryption and key lifecycle

New vaults are encrypted by default: `khem init` and the desktop first-launch setup both create encrypted storage and show a recovery key once. Older plaintext vaults keep working until migrated explicitly. The desktop never creates a vault silently, never converts one without consent, and offers recovery for interrupted operations. See [`docs/FIRST_LAUNCH.md`](docs/FIRST_LAUNCH.md).

```powershell
khem vault status
khem vault encrypt --yes          # preserves original + verified backup
khem vault recover               # after an interrupted migration
khem vault rotate                # new master key in the OS credential store
khem vault rotate --new-recovery # also prints a new recovery key once
khem vault verify                # database + audit chain
khem vault decrypt --yes         # remove encryption at rest (dangerous)
```

Key sources, in order: `KHEMNORA_RECOVERY_KEY` (hex or grouped hex),
`KHEMNORA_MASTER_KEY` (hex), then the OS credential store. Keys are never
written to `config.toml`, SQLite, logs or command arguments.

Backups of an encrypted vault are encrypted with the same key. Restore verifies
the key before replacing anything and preserves the replaced vault.

## MCP authentication and authorization

```powershell
# Register a client. The token is printed once and stored only as a hash.
khem auth client create --name assistant --capabilities read,search

$env:KHEMNORA_MCP_TOKEN = "<token>"
khem mcp
```

- `khem mcp` **requires** a valid token. Without one it refuses to start.
- `KHEMNORA_MCP_TOKEN_FILE` reads the token from a protected file instead of
  the environment.
- `KHEMNORA_MCP_CAPABILITIES` is an additional server-side ceiling.
- `KHEMNORA_MCP_TASK` records a task identity with every operation.
- `KHEMNORA_MCP_LEGACY_ALLOW_ALL=1` is a deliberate, unaudited legacy opt-in for
  unauthenticated local sessions.

Manage clients with `khem auth client list`, `rotate`, `revoke --yes` and
`grant --capabilities ...`. Revocation and capability changes are re-read on
every operation, so they apply to already open sessions.

Knowledge tools added in Phase 11: `knowledge_query` (read), `knowledge_claim`
(create), `knowledge_integrity` (read-only bounded scan) and
`knowledge_consolidate` (update; preview, propose, review, apply, revert and
bounded jobs).

## Audit integrity

```powershell
khem audit                      # recent entries
khem audit --verify             # hash chain + signed checkpoint
khem audit --checkpoint         # sign the current head
khem audit --export audit.jsonl # full chain as JSON Lines
```

Each record chains the previous record's SHA-256 hash over a canonical,
versioned encoding. The checkpoint is HMAC-protected with a key derived from
the vault root secret and stored both in the database and in
`audit.checkpoint` next to it. Checkpoints are written only by an explicit
`khem audit --checkpoint`, which first verifies the chain and refuses to
overwrite a checkpoint that disagrees with it. Automatic startup refresh was
deliberately removed: re-signing a rewritten chain would erase the evidence.

## Backup, restore and recovery

```powershell
khem backup --to D:\backups\khemnora.db
khem recovery verify D:\backups\khemnora.db
khem restore --from D:\backups\khemnora.db --yes   # keeps the replaced vault
khem recovery status
khem recovery diagnose --to diagnostics.json
```

Backups are consistent snapshots, verified with integrity and foreign-key
checks, and never overwrite an existing file. Restore refuses while another
connection holds the vault, preserves the replaced database, and rolls back if
the restored copy cannot be migrated. See
[`docs/RECOVERY.md`](docs/RECOVERY.md).

## Configuration

`config.toml` in the vault directory holds only non-secret settings:

```toml
vault_dir = "C:\\Users\\you\\AppData\\Roaming\\KHEMNORA"
default_actor = "cli"

[ai]
provider = "openai-compatible"
base_url = "http://localhost:11434/v1"
model = "llama3.2"
```

The AI API key comes from `KHEMNORA_API_KEY` at runtime, never from this file.
Vault keys come from the OS credential store, `KHEMNORA_MASTER_KEY` or
`KHEMNORA_RECOVERY_KEY`.

## Desktop application

The desktop app uses the same core and vault. Run `npm run tauri dev` in
`apps/desktop`, or install a packaged build. On first launch it shows vault
setup instead of creating a database: create an encrypted vault (primary),
open an existing one, unlock one, convert a legacy plaintext vault or run
recovery. It needs an unlocked vault afterwards: the OS credential store is
used automatically, otherwise set `KHEMNORA_MASTER_KEY` or
`KHEMNORA_RECOVERY_KEY` before launching, or enter the recovery key in the UI.

The **Integrations** area manages MCP clients and one-time credentials, installs
and verifies the CLI, and reports system health. See
[`docs/DESKTOP.md`](docs/DESKTOP.md) for the workflows and the safety rules.

## Updates and releases

The update channel is documented in [`docs/UPDATES.md`](docs/UPDATES.md) and the
release process in [`docs/RELEASE.md`](docs/RELEASE.md). Stable and Beta
channels are backed by GitHub Releases. Windows updates are supervised: the
application snapshots its installation, verifies startup health, and restores
the previous binaries on failure or reboot. Linux CLI packages are updated
manually (no Linux AppImage is shipped in 0.2.x). No Stable release is published
automatically.

## Development

```powershell
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check

cd apps/desktop
npm install
npm test
npm run build
```

Architecture rules: interfaces share `khemnora-core`; derived data stays
rebuildable; migrations are forward-only and versioned; never weaken
confirmation, validation or audit requirements.

## Testing and benchmark methodology

The Phase 9 benchmark harness is ignored by default and parameterized:

```powershell
# 100K memories, 5 repeats per query, plaintext vault
pwsh -File scripts/benchmark.ps1 -Memories 100000 -Repeats 5

# Encrypted vault at 10K
pwsh -File scripts/benchmark.ps1 -Memories 10000 -Encrypted

# Build and measure the ANN index against the exact baseline
pwsh -File scripts/benchmark.ps1 -Memories 100000 -Ann

# The explicit 1M attempt
pwsh -File scripts/benchmark.ps1 -Memories 1000000 -TempRoot G:\tmp\khem-bench
```

The script sets `KHEMNORA_BENCH_MEMORIES`, `KHEMNORA_BENCH_REPEATS`,
`KHEMNORA_BENCH_ENCRYPTED` and `KHEMNORA_BENCH_MODEL_SWITCH`, then runs the
ignored `scale_stress_harness` test in release mode.

It generates clearly synthetic multilingual data (English, Thai, Chinese,
mixed), short and long memories, repeated and ambiguous terms, temporal fields,
tags and graph links. It reports insert throughput, first/no-op/incremental
reindex, hybrid search p50/p95/p99 over repeated queries, rerank and graph
latency, Recall@5/10, MRR, NDCG@10 against known needles, integrity-check and
backup duration, database size and process memory.

Measured results, hardware and every failed or incomplete target are recorded
in [`docs/RELIABILITY.md`](docs/RELIABILITY.md). Numbers are never extrapolated:
a size that did not run is reported as not run.

## Known limitations

See [`docs/KNOWN_LIMITATIONS.md`](docs/KNOWN_LIMITATIONS.md). Highlights:

- ANN is an IVF-Flat candidate generator and is **off by default** (`khem
  search --ann` opts in): at 10K, 100K and 1M it did not beat the bounded exact
  path. Dense rescoring still scales with the candidate set.
- Hashing embeddings are the dependency-free fallback; neural embeddings need
  an installed compatible GGUF model. Multilingual E5 quality is not validated.
- Heuristic token counting (no bundled exact model tokenizer).
- Interactive desktop behavior is verified by builds and tests, not by hand in
  every environment.
- Local installers are unsigned by default (a self-signed development
  certificate may be used when explicitly requested); translations are
  AI-generated first passes.
- Audit protection cannot stop an attacker who controls every key, checkpoint
  and backup; see the documented threat model.

## Roadmap

The seven-phase plan in [`planned.md`](planned.md) is complete: core storage,
memory lifecycle and graph, hybrid retrieval, context assembly, agent
integration, desktop Knowledge OS, and evaluation/hardening/release. Phase 8
added memory intelligence, ranked retrieval evaluation, MCP capability
permissions and query-index scalability ([`docs/PHASE8.md`](docs/PHASE8.md)).
Phase 9 adds encrypted vaults and key lifecycle, MCP client identity and
authorization, tamper-evident audit, and the million-memory benchmark harness
([`docs/PHASE9.md`](docs/PHASE9.md)). Phase 10 adds a persistent IVF-Flat ANN
index, bounded candidate scoring and retrieval diagnostics
([`docs/PHASE10.md`](docs/PHASE10.md)). Phase 11 adds the knowledge intelligence
and temporal reasoning layer: bitemporal claims, entity resolution, integrity
candidates, provenance and reversible consolidation
([`docs/PHASE11.md`](docs/PHASE11.md)). 0.3.0 adds the cognitive and agentic
memory layer: layered working memory, autonomy policy, reviewable agent
proposals, consolidation and reflection, explainable contextual retrieval and a
durable event outbox ([`docs/COGNITIVE_MEMORY.md`](docs/COGNITIVE_MEMORY.md)).
0.3.1 adds the real-time decision engine, configurable scoring, protection
limits, adaptive context packages, task feedback and durable maintenance
([`docs/REALTIME_MEMORY_ENGINE.md`](docs/REALTIME_MEMORY_ENGINE.md)).
0.3.2 adds self-learning retrieval and memory evolution with reversible
per-context multipliers, utility estimates and a Thai/English evaluation
harness ([`docs/SELF_LEARNING.md`](docs/SELF_LEARNING.md)).
0.4.0 hardens concurrency, migration, startup diagnostics, learning guards and
Thai retrieval ([`docs/RELIABILITY.md`](docs/RELIABILITY.md)).
0.4.1 is a maintenance release: measured retrieval and cognitive-retrieval
speedups, a desktop vault-recovery view, first-run guidance, discard protection
and MCP child-process cleanup on exit ([`CHANGELOG.md`](CHANGELOG.md)).
0.4.2 makes update checks resilient: bounded retries, classified network
diagnostics, a validated metadata cache and a stable-channel manifest fallback
([`docs/UPDATES.md`](docs/UPDATES.md)).
0.4.3 adds the durable Notifications Hub: an inbox, unread badge and toasts for
real system events, with grouped deduplication and a policy that never hides
critical entries ([`docs/NOTIFICATIONS.md`](docs/NOTIFICATIONS.md)).
0.4.4 completes it with model-download, backup and restore notifications,
cross-process and multi-vault verification, inbox pagination and runtime GUI
checks.
0.4.5 adds contextual Hugging Face model discovery: feature-specific
recommendations, compatibility assessment, user-owned identity and explicitly
confirmed downloads ([`docs/MODEL_HUB.md`](docs/MODEL_HUB.md)).
0.4.6 adds real runtime verification of GGUF models, hardware awareness and
resumable downloads with explicit integrity levels.
0.4.9 adds explicit model capability evaluation, cross-language retrieval
benchmark reporting, reviewable memory-quality issues with persisted decisions,
and desktop review surfaces. It is an internal milestone: no tag, installer or
public release is produced ([`CHANGELOG.md`](CHANGELOG.md)).
0.4.10 improves the quality review: optional one-pair-at-a-time local-model
comparison, explicit versus possible contradiction and supersession labels,
per-group retrieval regression comparison, and a filterable Quality tab with
side-by-side source records. It is also an internal milestone with no public
release ([`CHANGELOG.md`](CHANGELOG.md)).
0.4.11 makes that workflow practical: task-specific model suitability guidance,
structured-output evidence for the knowledge-comparison task, actionable AI
error hints, attributed evidence quotes, decision notes, and repeated retrieval
runs that report variance instead of a single favorable number. Internal
milestone, no public release ([`CHANGELOG.md`](CHANGELOG.md)).
0.4.12 hardens the local-AI path: a separate system chat message, bounded JSON
repair and one corrective retry (never on cancellation), a bounded comparison
prompt with tolerant field parsing, safe request-slot ownership, a paraphrase
retrieval corpus with miss inspection, and retry/copy controls in the Quality
tab. Internal milestone, no public release ([`CHANGELOG.md`](CHANGELOG.md)).
0.4.13 adds knowledge-intelligence and maintenance workflows: related-memory
classification with evidence, an explicit supersession link that keeps both
records, AI comparison diagnostics, context-aware pair prompts, and a third
retrieval corpus whose misses are classified instead of only listed. Internal
milestone, no public release ([`CHANGELOG.md`](CHANGELOG.md)).
0.4.14 connects that knowledge into an explorer: entity clusters, explained
memory-to-memory connection paths, isolated-memory discovery, undoable
supersession links, deterministic cited topic digests, attributed AI summaries
and memory-scoped claim analysis. Internal milestone, no public release
([`CHANGELOG.md`](CHANGELOG.md)).
0.4.15 validates that explorer against cyclic, disconnected and malformed
graphs: connection steps now name the stored relationship, entity relationships
and memory links are traversable, related-knowledge pages report their bounded
coverage and detect a changed vault, summary attribution works per claim with
Thai-aware matching and conflict/outdated flags, and a GGUF capability check
refuses generation models before they are loaded as embedders. Internal
milestone, no public release ([`CHANGELOG.md`](CHANGELOG.md)).
0.4.16 makes retrieval entity-aware without a model: a query that names an
entity or alias also finds its linked memories, and every hit can explain its
lexical, semantic, entity, graph, temporal and evidence signals in the CLI and
Desktop. Claim corrections become reversible and inspectable as a history, and
two claims can be explained as duplicate, supersession, contradiction,
temporal difference or uncertainty. It also fixes unknown validity dates being
treated as equal and therefore as a possible contradiction. Internal milestone,
no public release ([`CHANGELOG.md`](CHANGELOG.md)).
0.4.17 closes release-readiness gaps: the SQLite dependency advisory is cleared
by upgrading `rusqlite`/`libsqlite3-sys` while the runtime stays on SQLite3
Multiple Ciphers 3.54.1, Desktop gains claim-history and entity-review
workflows with confirmed and audited undo/merge/revert actions, the entity
retrieval weight is pinned by a controlled ordering test, and the 100K scale
harness has measured evidence. Multilingual E5 model validation remains
blocked because no such GGUF is installed. Internal milestone, no public
release ([`CHANGELOG.md`](CHANGELOG.md)).
0.4.18 makes first launch secure-by-default: the desktop no longer creates a
plaintext vault, new vaults are encrypted with a one-time recovery key, legacy
plaintext vaults are opened only explicitly and can be converted with a verified
backup and the original preserved, and interrupted operations are recoverable.
It also hardens the release trust chain (fail-closed updater artifact
verification before publication) and adds isolated installer lifecycle
infrastructure. Internal milestone, no public release
([`CHANGELOG.md`](CHANGELOG.md)).
0.4.19 tightens that trust chain: the updater gate now requires checksums,
pins artifact URLs to the KHEMNORA release channel and checks the version bound
into each signature; the release workflow Authenticode-signs installers during
bundling and fails closed without production signing. It also migrates from
unmaintained `chrono` to `jiff`, normalizes multilingual text with NFKC, and
adds a read-only installer isolation preflight. Internal milestone, no public
release ([`CHANGELOG.md`](CHANGELOG.md)).
0.4.20 closes release-gate gaps: a reproducible readiness gate with explicit
PASS/FAIL/BLOCKED/NOT TESTED states, hardened installer and updater lifecycle
harnesses (production-profile rejection, MSI validation, vault integrity,
deliberate interruption, retry/repair and rollback), an updater origin and
downgrade guard, and an explicit lexical/English-first v0.5.0 retrieval scope.
Installer lifecycle and in-app updater runtime evidence remain blocked without
a disposable Windows machine. Internal milestone, no public release
([`CHANGELOG.md`](CHANGELOG.md)).
0.5.0 Pre-release delivers the read-only Git Knowledge Engine, Knowledge Packs,
Brain retrieval and capability-gated CLI/MCP access, with pinned sources,
secret/binary exclusion, isolated storage and snapshot recovery. The Windows
installers are unsigned pre-release artifacts; Windows lifecycle and Linux
runtime checks remain unqualified where documented. See
[`docs/releases/KHEMNORA_v0.5.0_PRERELEASE_REPORT.md`](docs/releases/KHEMNORA_v0.5.0_PRERELEASE_REPORT.md)
and [`CHANGELOG.md`](CHANGELOG.md).

0.5.1 development on `main` adds Tree-sitter AST code intelligence, pluggable
local embedding providers with explicit hashed fallback, a bounded shared query
cache and a reproducible retrieval-quality evaluation framework; no v0.5.1 tag
or release has been created. See `docs/AST_CODE_INTELLIGENCE.md`,
`docs/KNOWLEDGE_EMBEDDINGS.md`, `docs/KNOWLEDGE_CACHE.md` and
`docs/RETRIEVAL_EVALUATION.md`.

0.4.1 keeps the 0.4.0 reliability work: optimistic concurrent updates, migration
snapshots and preflight checks, runtime component diagnostics, learning
regression guards, Thai query-window retrieval and bounded concurrency/stress
tests ([`docs/RELIABILITY.md`](docs/RELIABILITY.md)).
Next work is driven by the measured
limitations: neural embeddings, ANN tuning or a graph index if the 1M evidence
supports it, an in-app recovery-key prompt, and OS keyring support outside
Windows.

0.2.1 adds the desktop Integrations area (MCP, CLI, health), the redesigned
knowledge workflow, organization spaces, window-state persistence, Snap Layout
support and shared interaction components. Release notes and upgrade guidance
are in [`RELEASE_NOTES.md`](RELEASE_NOTES.md) and
[`INSTALLATION_AND_UPGRADE.md`](INSTALLATION_AND_UPGRADE.md). The Windows
packages use a self-signed development certificate, and some
installer/updater/accessibility paths remain unqualified; see
[`docs/KNOWN_LIMITATIONS.md`](docs/KNOWN_LIMITATIONS.md).

## Contributing

Issues and pull requests are welcome. Before submitting:

1. Run the full verification set above.
2. Keep the architecture rule: interfaces share `khemnora-core`; derived data
   stays rebuildable.
3. Preserve provenance and never weaken confirmation, validation or audit
   requirements.
4. Include tests for behavior changes and keep documentation in sync.

## License

MIT - see [`LICENSE`](LICENSE). Copyright (c) 2026 KHEMNORA contributors.
