# KHEMNORA

**Local-first AI Memory & Knowledge OS, written in Rust.**

KHEMNORA is a standalone memory and knowledge system shared by humans and AI
agents. It is self-contained: it owns the complete knowledge lifecycle -
storage, memory, retrieval, relationships, knowledge graphs, consolidation,
context assembly and agent integration - with its own storage format,
terminology and architecture.

Everything runs locally on Windows 10/11 against one SQLite vault. The CLI, MCP
server, Agent API and desktop application all use the same Rust core and the
same database.

## Key capabilities

- **Persistent memory** with stable ids, tags, cue anchors, confidence,
  verification status, importance, temporal validity and full revision history.
- **Memory lifecycle**: capture, extraction, validation, linking, consolidation,
  update, archival and explicit deletion - with original evidence preserved.
- **Knowledge graph**: entities with aliases, typed relationships, memory-entity
  links, breadth-first traversal, duplicate detection, contradiction candidates
  and graph consistency validation.
- **Hybrid retrieval**: SQLite FTS5/BM25, dense vector similarity, cue anchors,
  metadata filters, temporal filtering and graph expansion, fused with
  reciprocal rank fusion. Chinese, Japanese, Korean and Thai unsegmented runs
  are bigram-indexed for dictionary-free substring matching.
- **Context assembly**: task-aware, budgeted context with progressive retrieval,
  deduplication, sentence-aware compression and source traceability. Context is
  assembled per task; the whole knowledge base is never injected.
- **Token accounting**: a documented heuristic tokenizer with a `Tokenizer`
  adapter seam for exact model tokenizers. Estimates are labelled as estimates.
- **Handoff packages**: compact continuation briefs with goal, constraints,
  decisions, open questions, next steps and evidence.
- **Memory intelligence**: temporal validity with superseded facts kept as
  history, evidence-calibrated confidence, explainable utility/freshness
  scoring, advisory decay that never deletes, near-duplicate and contradiction
  detection, and provenance-complete synthesis.
- **Agent integration**: an MCP server over stdio with per-tool capability
  permissions (`read`, `search`, `create`, `update`, `delete`, `admin`), a
  reusable Agent Skill, and an `AgentApi` that enforces deduplication,
  provenance and verified writes.
- **Optional AI services**: OpenAI-compatible providers can propose memory
  extraction, summaries, relationships, contradiction analyses and consolidation
  plans. Deterministic operations never require an LLM.
- **Windows desktop app**: Tauri 2 + React + TypeScript with ten views - Dashboard,
  Memory Explorer, Knowledge Browser, Search, Graph, Timeline, Context Builder,
  Projects, Agent Activity and Settings.
- **Desktop appearance and language**: Light, Dark and System themes (live Windows
  appearance detection, no startup flash), and English, Thai, Japanese, Korean,
  Simplified Chinese, Spanish, German, French or System language, switchable
  immediately in Settings.
- **GitHub update channel**: Stable and Beta channels backed by GitHub Releases,
  with signed Tauri updater artifacts, download progress, explicit install
  consent and no forced restart.
- **Supervised updates and rollback**: before a Windows update installs, the
  application snapshots its installation and starts an independent supervisor.
  The supervisor verifies the new version's startup health, restores the
  previous binaries on failure, resumes after a reboot and blocks a repeated
  bad update. Recovery state is separate from the vault.
- **Independent recovery**: `khem recovery` inspects vault integrity, verifies
  backups, restores a selected verified backup while preserving the replaced
  vault, exports diagnostics without needing the desktop app, and reports or
  repairs application update transactions with `khem recovery app`.
- **Local-first security**: no telemetry, no listening sockets, credentials from
  the environment, audited writes, atomic verified backups, a restore that
  preserves the replaced vault, and explicit confirmation for destructive
  operations.

## Architecture

```
┌────────────────────── interfaces ──────────────────────┐
│  CLI (`khem`)   MCP server   Agent API   Desktop UI │
└───────────────────────────┬────────────────────────────┘
                            │ one Rust core
                  ┌─────────▼──────────┐
                  │   khemnora-core   │
                  │  Store, memory,   │
                  │  graph, retrieval,│
                  │  context, handoff │
                  └─────────┬──────────┘
                            │
              ┌─────────────▼─────────────┐
              │      SQLite vault         │
              │ authoritative knowledge   │
              │ + rebuildable indexes     │
              └───────────────────────────┘
```

Authoritative knowledge lives in `documents` and `memories`. Tags, source
links, revision snapshots and the audit log sit alongside it. FTS rows,
embeddings and the content-hash ledger are derived data and can always be
rebuilt with `khem index --rebuild`.

### Repository layout

```
crates/
  khemnora-core/   Memory model, SQLite storage, search, graph, context, MCP, AI
    migrations/    Versioned SQL schema
    src/           intelligence (temporal/scoring/decay), security (capabilities)
  khemnora-cli/    `khem` command line interface
apps/
  desktop/         Tauri 2 + React + TypeScript desktop application
    src/           React UI (10 views, Vitest tests)
    src-tauri/     Tauri backend commands over khemnora-core
skills/
  khemnora/        Reusable Agent Skill (SKILL.md)
docs/              Release notes and known limitations
scripts/           Windows release packaging
```

## Technology stack

| Layer | Technology |
| --- | --- |
| Core engine | Rust (stable, edition 2021) |
| Storage | SQLite via `rusqlite` (bundled), FTS5, WAL |
| Vectors | Local deterministic feature-hashing embeddings, stored as f32 BLOBs |
| Desktop shell | Tauri 2 |
| Desktop UI | React 18, TypeScript, Vite |
| Agent integration | MCP over stdio (JSON-RPC 2.0), CLI, Agent Skill |
| AI providers | Optional OpenAI-compatible HTTP APIs (OpenAI, Ollama, LM Studio, vLLM) |
| Platform | Windows 10/11, UTF-8, Thai and English |

## Installation

### Prebuilt Windows release

Download the latest artifacts from GitHub Releases (or build them locally into
`dist/release/`):

- `KHEMNORA_0.1.0_x64_en-US.msi` - Windows installer
- `KHEMNORA_0.1.0_x64-setup.exe` - NSIS installer
- `khem.exe` - portable CLI
- `khemnora-desktop.exe` - portable desktop app

The desktop application needs Microsoft WebView2 (included in current Windows
10/11). The installers are **not code-signed**, so Windows SmartScreen may warn.

### Build from source

Prerequisites: Rust stable with the MSVC toolchain, Node.js 20+, and WebView2 for
running the desktop app.

```powershell
# Rust workspace (core, CLI, desktop backend)
cargo build --workspace

# Desktop frontend
cd apps/desktop
npm install

# Run the desktop app
npm run tauri dev

# Package a Windows release (installers + portable executables)
cd ../..
pwsh -File scripts/package-windows.ps1
```

## Usage

The vault defaults to `%APPDATA%\KHEMNORA`; override it with `--vault <dir>` or
the `KHEMNORA_VAULT` environment variable.

```powershell
# Create the vault, config and database
khem init

# Store and retrieve memories
khem mem add semantic "SQLite WAL lets readers run during a write" --tag sqlite --verification user_provided
khem mem list --kind semantic
khem mem search SQLite
khem mem get <memory-id> --revisions --sources

# Index and hybrid search
khem index
khem search "how does WAL work" --tag sqlite --limit 5

# Context and handoff for an LLM task
khem context "explain WAL concurrency" --profile balanced --budget 1200
khem handoff "continue the storage work" --budget 800

# Knowledge graph
khem entity add SQLite --type database
khem rel add <from-entity-id> used_by <to-entity-id> --confidence 0.9
khem graph show <entity-id> --depth 2
khem graph validate

# Operations
khem stats
khem audit --limit 20
khem backup --to D:\backups\khemnora.db
khem recovery status
khem recovery verify D:\backups\khemnora.db
khem recovery app status
khem restore --from D:\backups\khemnora.db --yes   # keeps the replaced vault
```

Every command accepts `--json` for machine-readable output.

### MCP integration

```powershell
khem mcp
```

Runs an MCP server (JSON-RPC 2.0 over stdio) exposing 18 tools: search, recall,
context assembly, source reading, relationship/graph/temporal queries, memory
create/update/correct/merge/archive/delete, project context, task handoff, index
maintenance, audit and vault stats. Destructive deletion requires
`confirm: true`. `KHEMNORA_MCP_CAPABILITIES` (for example `read,search`) restricts
the server to a capability subset; without it every capability is allowed.

### Agent Skill

[`skills/khemnora/SKILL.md`](skills/khemnora/SKILL.md) is a reusable Agent Skill
that teaches an agent to retrieve narrowly, reuse memory, preserve provenance,
verify writes and treat stored content as untrusted data.

### Optional AI provider

AI features are off by default. Add an `[ai]` section to the vault
`config.toml` and set the API key in the environment (never in the file):

```toml
[ai]
provider = "openai-compatible"
base_url = "http://localhost:11434/v1"
model = "llama3.2"
```

```powershell
$env:KHEMNORA_API_KEY = "..."   # only when the endpoint needs a key
khem ai extract "notes to turn into memories"
khem ai summarize <memory-id> --save
khem ai suggest-relations
khem ai contradictions
khem ai consolidate <tag>
```

## Testing and verification

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check

cd apps/desktop
npm test
npm run build
```

Verified results for the current tree:

- **274 Rust tests** and **30 frontend tests** pass; Clippy and rustfmt are
  clean; the TypeScript/Vite production build succeeds.
- Retrieval quality harness: recall 1.00 across 7 ground-truth queries at k=5;
  context assembly used 32% of the corpus tokens at a 400-token budget. Ranked
  metrics (Recall@k, MRR, NDCG@k) are covered by reproducible tests.
- 1,000-memory performance harness: search median 21 ms, p95 68 ms; first
  reindex 728 ms; verified backup 57 ms.
- 100,000-memory stress harness (debug build, this machine): exit 0, 168 s wall,
  insert 108.3 s, first reindex 39.6 s, search p50 1.15 s, p95/p99 1.32 s,
  backup 7.9 s, peak working set 18.7 MB.
- Reindex batching cut a 20,000-memory first reindex from 98.2 s to 7.2 s.
- Migration v1→v4 and v2→v4 upgrades, v3→v4 index migration, backup/restore,
  and WAL-concurrent backup are covered by tests.
- Supervisor rollback is covered by process-level tests: commit, crash rollback,
  hung-process termination, wrong-version rejection, tampered-snapshot refusal,
  concurrency lock, cancel-before-install, blocked retry and vault preservation.
- Windows release packaging (`scripts/package-windows.ps1 -SkipTests`) produced
  the CLI, desktop executable, MSI and NSIS installer in `dist/release/`.
- The desktop GUI is verified by its production build, component tests and Rust
  backend tests; it has **not** been interactively verified in this environment.
- The GitHub release workflow and a signed update installation have **not**
  been executed end to end; see [`docs/UPDATES.md`](docs/UPDATES.md).
- AI providers are tested against a local HTTP stub, not a live service.

## Security

See [`SECURITY.md`](SECURITY.md) for the threat model, findings and accepted
risks. Core controls: local-only operation, no telemetry, environment-based
credentials, API-key redaction, prompt-injection framing of untrusted content,
audited writes, verified non-overwriting backups, and explicit confirmation for
destructive operations.

## Known limitations

See [`docs/KNOWN_LIMITATIONS.md`](docs/KNOWN_LIMITATIONS.md). Highlights:

- Heuristic token counting (no bundled exact model tokenizer).
- Lexical hashing embeddings, not neural embeddings; no ANN index yet.
- No encryption at rest, no OS keyring, no MCP authentication beyond the OS user;
  MCP capability permissions are opt-in and default to allow-all.
- The update channel and release workflow are implemented but the signed
  install path has not been exercised end to end; the first updater release
  must be installed manually. Translations are AI-generated first passes, not
  native-reviewed.
- Installers are unsigned; no live AI-provider verification; GUI not
  interactively verified here.

Desktop specifics are documented in [`docs/DESKTOP.md`](docs/DESKTOP.md)
(themes and languages), [`docs/UPDATES.md`](docs/UPDATES.md) (update channel,
signing and release process) and [`docs/RECOVERY.md`](docs/RECOVERY.md)
(independent vault and application recovery).

## Roadmap

The seven-phase development plan in [`planned.md`](planned.md) is complete:
core storage, memory lifecycle and graph, hybrid retrieval, context assembly,
agent integration, desktop Knowledge OS, and evaluation/hardening/release.
Phase 8 advanced memory intelligence, ranked retrieval evaluation, MCP
capability permissions and query-index scalability; see
[`docs/PHASE8.md`](docs/PHASE8.md). Future work is tracked by the known
limitations above.

## Contributing

Issues and pull requests are welcome. Before submitting:

1. Run the full verification set above (Rust tests, Clippy, rustfmt, frontend
   tests and build).
2. Keep the architecture rule: interfaces share `khemnora-core`; derived data
   stays rebuildable.
3. Preserve provenance and never weaken confirmation, validation or audit
   requirements.
4. Include tests for behavior changes and keep documentation in sync.

## License

MIT - see [`LICENSE`](LICENSE). Copyright (c) 2026 KHEMNORA contributors.
