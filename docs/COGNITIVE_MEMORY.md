# Cognitive and Agentic Memory

KHEMNORA 0.3.0 adds a cognitive layer on top of the existing authoritative
store. It is not a second database and not a parallel graph.

> 0.3.1 extends this layer with the real-time decision engine, scoring,
> protection limits, context packages, feedback and maintenance tasks. See
> [`REALTIME_MEMORY_ENGINE.md`](REALTIME_MEMORY_ENGINE.md). Schema v10 is the
> current version; this document describes the v9 cognitive base.

- Memories stay in `memories`, with the existing `MemoryKind` taxonomy.
- Associations use `memory_links` and the existing entity graph.
- Knowledge review reuses the existing consolidation/proposal machinery where
  it fits; agent memory changes use `memory_proposals`.
- Working memory, autonomy policy, usage signals, the event outbox and
  reflection runs are the only new authoritative state (schema v9).

The deterministic algorithms are the product. Optional language providers may
refine a proposal later, but classification, attention, deduplication,
consolidation summaries and retrieval explanations work offline and without a
model.

## Layers

| Layer | Stored kind | Purpose |
| --- | --- | --- |
| Working | `working` plus `working_sessions` / `working_items` | Active goals, tasks, observations, hypotheses, retrieved evidence, decisions and questions with expiry. |
| Episodic | `episodic` | Events, conversations, task runs, decisions, outcomes and failures, linked to entities and projects. |
| Semantic | `semantic`, `project`, `strategic` | Facts, concepts, entities and generalized knowledge. Project and strategic memories remain semantic knowledge with context. |
| Procedural | `procedural` | Skills, workflows, preconditions, limitations and their evidence. |

`MemoryLayer::from_kind` is the only mapping. Existing vaults keep their
stored kinds; the cognitive view is computed, never rewritten.

Working memory is a session-scoped scratch space. Items expire, may reference a
memory, and are ranked by pinning, role priority, importance and recency when a
budgeted context is assembled. Closing or expiring a session stops new items
and removes its context from assembly; nothing durable is deleted.

## Autonomy

`autonomy_policies` is scoped `global`, `agent`, `project` or `memory`. The most
specific scope wins. The default is **assisted**.

| Level | Effect |
| --- | --- |
| Observe | Analyze and recommend. No memory or working item is written. |
| Assisted | Prepare a `memory_proposals` row for review. |
| Autonomous | Apply permitted reversible operations automatically. |
| Restricted | Apply only operations and layers in the allow lists, under the importance cap. |

Hard protections override every level: permanent deletion, non-reversible
operations, user-protected memories and sensitive content require explicit
review. Existing CLI/MCP/desktop commands keep their own capability checks;
autonomy policy only governs the cognitive engine.

## Observation pipeline

`observe()` runs:

1. Persist an optional source document (before derived work).
2. Extract bounded candidate segments.
3. Classify the layer with deterministic cues and an explicit hint.
4. Score attention from novelty, goal/context overlap, source trust,
   recurrence and salience.
5. Detect an equivalent active memory and related memories.
6. Resolve entities and record associations.
7. Apply the resolved autonomy policy: observe, propose or encode.
8. Enqueue durable events (`memory_encoded`, `index_requested`,
   `retrieval_cache_invalidated`, `association_suggested`).

The memory is committed before its events. If the process dies between the two,
the existing `index_dirty` triggers make the derived index catch up on the next
`reindex`; the event outbox is retried independently. Event keys are unique, so
replayed observations and retried workers do not duplicate work. A worker
claims an event with a compare-and-set and a lease; expired leases are
reclaimable and poisoned events stop at `dead` after bounded attempts.

## Consolidation

`find_episodic_candidates()` clusters active episodes by shared tags and
lexical overlap. `propose_episodic_synthesis()` prepares a `Consolidate`
proposal with:

- an extractive summary built from recurring terms and concrete sentences;
- verification always `Inference`, confidence capped below certainty;
- metadata recording the member ids and synthesis basis;
- an idempotency key derived from the sorted member ids.

Applying is atomic and creates the semantic memory plus `derived_from` links to
every episode. Originals stay active. Reverting archives only the synthesized
memory and refuses if it changed since the apply. Unsupported conclusions can
never become `Verified` through this path.

## Retrieval

`cognitive_retrieve()` wraps the existing hybrid search, so lexical, dense,
cue, graph and metadata filters are unchanged. It re-ranks each hit with
explainable signals:

relevance, current goal, active working context, dense similarity, temporal
validity, graph proximity, entity identity, recorded source reliability,
observed usage, contradiction penalty and freshness.

Every hit carries its signal values, weighted contributions and a short
explanation. A semantic-only query that returns nothing retries lexically.
Retrieval usage is recorded explicitly and can be disabled.

## Reflection

`reflect()` reads a bounded window and records one `reflection_runs` row. It
reports recurring patterns, unresolved questions, knowledge gaps, procedure
reviews, consolidation candidates, duplicate concepts, contradictions, stale
knowledge and organization suggestions.

When `propose` is set it only prepares reviewable proposals (cognitive or the
existing consolidation proposals). It never edits executable code, changes its
own policy, grants tool access or starts another agent loop.

## Interfaces

- CLI: `khem cognitive ...` for status, working memory, observe, contextual
  search, consolidation, reflection, proposals, policies, events, inspection
  and feedback.
- MCP: cognitive tools under the existing capability, token, revocation and
  authorization model.
- Desktop: Cognitive hub for layer overview, working memory, proposals,
  autonomy, reflection and inspection.
- Agent API: `Store` methods and the free functions in `khemnora_core`.

## Migration and rollback

Schema v9 is one additive migration (`0009_cognitive_memory.sql`). It creates
new tables and seeds one global assisted policy; it does not alter or delete
existing rows. Readers and writers:

- v8 binaries refuse a v9 vault (the existing newer-schema guard).
- v9 binaries migrate a v8 vault transactionally and keep all existing data.
- Rollback is restoring the pre-migration backup. There is no destructive down
  migration.

Backups and encrypted vaults include the new tables automatically because they
are part of the same SQLite database.

## Known limits

- Association scoring in one observation examines a bounded recent window of
  active memories. Exact duplicate detection streams the whole active vault.
  Full-vault retrieval remains available for semantic and graph matches.
- The event outbox is processed in-process by the CLI, MCP server or desktop
  worker. There is no distributed queue, by design.
- Reflection and consolidation are deterministic extractive summaries. They
  are intentionally proposals, not autonomous truth.
- Thai and English are prioritized; other languages work through script-neutral
  normalization and the existing FTS bigram handling.
