# KHEMNORA

**Local-first AI Memory & Knowledge OS, written in Rust.**

KHEMNORA is a standalone memory and knowledge system shared by humans and AI
agents. It owns the complete knowledge lifecycle - storage, memory, retrieval,
relationships, knowledge graphs, consolidation, context assembly and agent
integration - without depending on Obsidian, Notion or any external knowledge
application.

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
  reciprocal rank fusion.
- **Context assembly**: task-aware, budgeted context with progressive retrieval,
  deduplication, sentence-aware compression and source traceability. Context is
  assembled per task; the whole knowledge base is never injected.
- **Token accounting**: a documented heuristic tokenizer with a `Tokenizer`
  adapter seam for exact model tokenizers. Estimates are labelled as estimates.
- **Handoff packages**: compact continuation briefs with goal, constraints,
  decisions, open questions, next steps and evidence.
- **Agent integration**: an MCP server over stdio, a reusable Agent Skill, and an
  `AgentApi` that enforces deduplication, provenance and verified writes.
- **Optional AI services**: OpenAI-compatible providers can propose memory
  extraction, summaries, relationships, contradiction analyses and consolidation
  plans. Deterministic operations never require an LLM.
- **Windows desktop app**: Tauri 2 + React + TypeScript with ten views - Dashboard,
  Memory Explorer, Knowledge Browser, Search, Graph, Timeline, Context Builder,
  Projects, Agent Activity and Settings.
- **Local-first security**: no telemetry, no listening sockets, credentials from
  the environment, audited writes, verified backups and explicit confirmation for
  destructive operations.

## Architecture

```
┌────────────────────── interfaces ──────────────────────┐
│  CLI (`khemnora`)   MCP server   Agent API   Desktop UI │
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
rebuilt with `khemnora index --rebuild`.

### Repository layout

```
crates/
  khemnora-core/   Memory model, SQLite storage, search, graph, context, MCP, AI
    migrations/    Versioned SQL schema
  khemnora-cli/    `khemnora` command line interface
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
- `khemnora.exe` - portable CLI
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
khemnora init

# Store and retrieve memories
khemnora mem add semantic "SQLite WAL lets readers run during a write" --tag sqlite --verification user_provided
khemnora mem list --kind semantic
khemnora mem search SQLite
khemnora mem get <memory-id> --revisions --sources

# Index and hybrid search
khemnora index
khemnora search "how does WAL work" --tag sqlite --limit 5

# Context and handoff for an LLM task
khemnora context "explain WAL concurrency" --profile balanced --budget 1200
khemnora handoff "continue the storage work" --budget 800

# Knowledge graph
khemnora entity add SQLite --type database
khemnora rel add <from-entity-id> used_by <to-entity-id> --confidence 0.9
khemnora graph show <entity-id> --depth 2
khemnora graph validate

# Operations
khemnora stats
khemnora audit --limit 20
khemnora backup --to D:\backups\khemnora.db
```

Every command accepts `--json` for machine-readable output.

### MCP integration

```powershell
khemnora mcp
```

Runs an MCP server (JSON-RPC 2.0 over stdio) exposing 18 tools: search, recall,
context assembly, source reading, relationship/graph/temporal queries, memory
create/update/correct/merge/archive/delete, project context, task handoff, index
maintenance, audit and vault stats. Destructive deletion requires
`confirm: true`.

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
khemnora ai extract "notes to turn into memories"
khemnora ai summarize <memory-id> --save
khemnora ai suggest-relations
khemnora ai contradictions
khemnora ai consolidate <tag>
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

Verified results for v0.1.0:

- **175 Rust tests** and **16 frontend component tests** pass; Clippy and rustfmt
  are clean; the TypeScript/Vite production build succeeds.
- Retrieval quality harness: recall 1.00 across 7 ground-truth queries at k=5;
  context assembly used 32% of the corpus tokens at a 400-token budget.
- 1,000-memory performance harness: search median 21 ms, p95 68 ms; first
  reindex 728 ms; verified backup 57 ms.
- Migration v1→v3 and v2→v3 upgrades, backup/restore, and WAL-concurrent backup
  are covered by tests.
- The desktop GUI is verified by its production build, component tests and Rust
  backend tests; it has **not** been interactively verified in this environment.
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
- No encryption at rest, no OS keyring, no MCP authentication beyond the OS user.
- Installers are unsigned; no live AI-provider verification; GUI not
  interactively verified here.

## Roadmap

The seven-phase development plan in [`planned.md`](planned.md) is complete:
core storage, memory lifecycle and graph, hybrid retrieval, context assembly,
agent integration, desktop Knowledge OS, and evaluation/hardening/release.
Future work is tracked by the known limitations above.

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
