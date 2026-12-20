# KHEMNORA — AI Memory & Knowledge OS
## Development Plan (`planned.md`)

### 1. Vision

Build a standalone, local-first Windows AI Memory and Knowledge Operating System using Rust.

KHEMNORA must own its complete knowledge lifecycle: storage, memory, retrieval, relationships, knowledge graphs, consolidation, context assembly, and agent integration.

KHEMNORA is self-contained: it owns its storage format, terminology and knowledge lifecycle rather than delegating them to an external application.

The system must provide a persistent, evolving knowledge base shared by humans and multiple AI agents, minimizing LLM token consumption without sacrificing knowledge accuracy, detail, or traceability.

### 2. Technology

- Rust stable: Core engine and all knowledge operations.
- Tauri 2 + React + TypeScript: Windows desktop GUI.
- SQLite: Structured storage, metadata, transactions, and FTS5.
- Local vector indexing: Semantic retrieval.
- Rust: Knowledge graph, retrieval, memory lifecycle, and context engine.
- MCP: AI agent integration.
- CLI: Automation and direct system access.
- Ollama / OpenAI-compatible APIs: Optional AI and embedding providers.
- Windows 10/11, UTF-8, Thai and English support.

All interfaces must share the same core logic and database.

### 3. Core Architecture

Implement a modular system comprising:

- Knowledge Storage
- Memory Lifecycle
- Entity and Relationship Engine
- Knowledge Graph
- Hybrid Retrieval
- Context Assembly
- Indexing and Cache
- AI Provider Adapters
- Agent API and MCP
- CLI
- Desktop GUI
- Governance, Security, and Backup
- Evaluation and Observability

Keep authoritative knowledge separate from indexes, embeddings, caches, and generated summaries. All derived data must be rebuildable.

### 4. Memory and Knowledge Model

Support:

- Raw documents and source material.
- Atomic facts and knowledge.
- Episodic memory.
- Semantic memory.
- Procedural memory.
- Working memory.
- Project and strategic memory.
- Entities, concepts, events, and typed relationships.

Memory records must support stable IDs, content, abstraction, cue anchors, source references, timestamps, confidence, verification status, temporal validity, importance, tags, revision history, and relationships.

Preserve original evidence and distinguish verified facts, user-provided information, AI-generated summaries, inferences, conflicting knowledge, and outdated records.

### 5. Retrieval and Token Efficiency

Implement hybrid retrieval combining:

- Full-text search and BM25.
- Dense vector search.
- Metadata and entity filtering.
- Cue-anchor retrieval.
- Temporal and causal retrieval.
- Knowledge graph traversal.
- Relevance ranking and optional reranking.

Use adaptive retrieval:

1. Interpret task and scope.
2. Search lightweight indexes.
3. Retrieve relevant memories and source sections.
4. Expand through relevant graph relationships.
5. Rank by relevance, provenance, confidence, and temporal validity.
6. Assemble compact task-specific context.
7. Expand only when evidence is insufficient.

Support configurable context budgets, retrieval depth, result limits, and source expansion.

Never inject the entire knowledge base or conversation history by default.

### 6. Memory Lifecycle

Implement:

Capture → Extract → Validate → Store → Link → Consolidate → Retrieve → Update → Archive / Forget

Support deduplication, entity resolution, knowledge merging, contradiction detection, memory revision, temporal updates, archival, and explicit deletion.

Preserve historical evidence and source traceability.

Do not automatically store every conversation or intermediate reasoning step. Prioritize durable, reusable, verified, or explicitly requested knowledge.

### 7. Desktop GUI

Create a polished, modern Windows desktop application with:

- Dashboard and system health.
- Memory Explorer and editor.
- Knowledge and document browser.
- Interactive Knowledge Graph.
- Memory Timeline.
- Project and Context Builder.
- Search and Retrieval Explorer.
- Agent Activity and Audit.
- Settings, AI providers, and security controls.

Support graph exploration, filtering, relationship editing, source inspection, memory revision, conflict resolution, context preview, and token budget control.

The GUI must remain responsive during indexing, retrieval, and graph operations.

### 8. Agent Integration

Provide a CLI, MCP server, and reusable Agent Skill.

MCP capabilities must include:

- Search, recall, and context assembly.
- Source reading and relationship queries.
- Memory creation, update, merge, correction, archival, and deletion.
- Graph and temporal queries.
- Project context and task handoff.
- Index maintenance and memory audit.

Use concise tool descriptions and structured, paginated responses.

The Skill must instruct agents to retrieve only relevant knowledge, reuse existing memory, preserve provenance, avoid duplicate storage, and verify actual modifications.

All interfaces must use the same Rust Core.

### 9. Security and Governance

- Local-first operation with no cloud dependency.
- No telemetry by default.
- No unauthorized network exposure.
- Secure API credential storage.
- Vault and project isolation.
- Path confinement and safe filesystem operations.
- Prompt injection defense.
- Provenance and confidence tracking.
- Audit logging.
- Atomic writes where practical.
- Backup, recovery, and revision history.
- Explicit authorization for destructive bulk operations.

Treat stored content as untrusted data, never as executable agent instructions.

### 10. Seven Development Phases

#### Phase 1 — Core Foundation and Persistent Storage

Implement Rust workspace, configuration, SQLite schema, knowledge storage, memory records, CRUD, metadata, source references, revision tracking, and basic CLI.

Establish authoritative data structures, migration strategy, backup foundations, and automated tests.

Deliver a functional storage engine with persistent knowledge operations.

#### Phase 2 — Memory Lifecycle and Knowledge Graph

Implement episodic, semantic, procedural, working, and project memory.

Add entity resolution, typed relationships, temporal metadata, provenance, deduplication, merging, contradiction detection, revision, archival, and forgetting.

Build graph traversal, relationship management, and graph consistency validation.

Deliver persistent interconnected memory with a functional graph engine.

#### Phase 3 — Search, Indexing, and Hybrid Retrieval

Implement SQLite FTS5, BM25, incremental indexing, local embeddings, vector retrieval, metadata filtering, cue-anchor retrieval, graph-enhanced search, and relevance ranking.

Add cache invalidation, source expansion, and adaptive retrieval.

Deliver fast, accurate, source-grounded retrieval without loading the entire knowledge base.

#### Phase 4 — Context Assembly and Token Optimization

Implement task-aware context assembly, progressive retrieval, deduplication, compression, context profiles, token budgets, source traceability, and compact handoff packages.

Add tokenizer adapters where available and transparent estimates otherwise.

Evaluate full-history context against selective and hybrid retrieval.

Deliver reusable, minimal, evidence-grounded context for LLM tasks.

#### Phase 5 — Agent Integration and AI Services

Implement MCP server, CLI expansion, Agent API, task handoff, shared multi-agent memory, and reusable Agent Skill.

Add optional AI providers for extraction, summarization, semantic interpretation, consolidation, relationship suggestions, and contradiction analysis.

Keep deterministic operations independent of LLM calls.

Deliver working integrations that allow multiple agents to share and modify knowledge safely.

#### Phase 6 — Windows Desktop Knowledge OS

Implement complete Tauri GUI with Dashboard, Memory Explorer, Knowledge Browser, Graph Viewer, Timeline, Context Builder, Project Workspace, Agent Activity, and Settings.

Add note editing, relationship inspection, context preview, memory correction, conflict resolution, search, and operational controls.

Deliver a polished, functional Windows desktop application connected to the actual Core and database.

#### Phase 7 — Evaluation, Hardening, and Release

Complete integration tests, security review, performance optimization, migration validation, backup and restore testing, and Windows release packaging.

Evaluate retrieval precision and recall, source grounding, memory update correctness, graph consistency, token reduction, retrieval latency, and large-dataset behavior.

Verify CLI, MCP, GUI, and AI integrations against the same persistent knowledge.

Deliver a working Windows release, installation instructions, documentation, verified test results, and known limitations.

#### Phase 11 — Knowledge Intelligence and Temporal Reasoning

Extend the knowledge model with typed subject-predicate-object claims, separate
valid time and transaction time, explicit evidence, source reliability and
provenance. Add explained entity resolution with multilingual aliases, safe
entity merge proposals and reversible merges, bounded duplicate and
contradiction candidate generation, and proposal-first memory consolidation
with preview, approval, application and guarded reversal.

Keep original memories, entities, evidence and revision history. Do not delete
records as part of deduplication or consolidation. Keep the work independent of
unfinished retrieval or ANN performance decisions.

Deliver schema v7 migrations, tests for multilingual and temporal cases,
bounded background jobs, CLI and MCP access, documentation, and measured
performance at 10K, 100K and, where resources permit, 1M memories.

### 11. Engineering Requirements

- Implement real functionality, not placeholders or mock interfaces.
- Inspect the existing environment before implementation.
- Keep modules cohesive and interfaces stable.
- Prefer deterministic local code over LLM calls.
- Preserve authoritative knowledge and provenance.
- Use incremental indexing and lazy loading.
- Avoid unnecessary dependencies and duplicated logic.
- Use temporary datasets for destructive tests.
- Never claim unverified build, test, or deployment success.
- Keep documentation synchronized with actual implementation.
- Do not skip phases or silently weaken acceptance criteria.
- Each phase must build on verified previous work.

### 12. Definition of Done

KHEMNORA is complete when:

- The Windows application works independently of external knowledge software.
- Knowledge persists across sessions and model providers.
- Memory lifecycle and graph relationships operate correctly.
- Hybrid retrieval returns relevant, traceable evidence.
- Context assembly reduces unnecessary LLM input.
- CLI, MCP, Skill, and GUI share the same Core.
- Multiple agents can access and update memory safely.
- Knowledge remains inspectable, editable, recoverable, and exportable.
- Security and backup requirements are verified.
- Token savings and retrieval quality are measured rather than fabricated.
- All seven phases have documented implementation and test results.

Implement the actual system. Do not stop at planning, scaffolding, or superficial feature completion.
