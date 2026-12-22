# Real-Time Agentic Memory Engine (0.3.1)

> 0.3.2 extends this engine with bounded self-learning retrieval and memory
> evolution. See [`SELF_LEARNING.md`](SELF_LEARNING.md) for the schema v11
> additions, learning contexts, utility model and evaluation.

0.3.1 turns the cognitive layer into an operational memory engine. It keeps the
existing store, graph, retrieval, revision, audit, CLI, desktop and MCP
subsystems. Schema v10 is additive.

## Decision engine

`cognitive::decision` evaluates one candidate and produces a persisted,
explainable decision:

| Decision | Meaning |
| --- | --- |
| `remember` | Create a new memory. |
| `associate` | Create a new memory and link related ones. |
| `enrich` | Add detail to an existing memory through a revision. |
| `conflict` | Record a contradiction candidate; never overwrite either side. |
| `ignore` | Nothing worth storing, or an equivalent already exists. |

Each plan contains the chosen layer, duplicate and conflict ids, association
ids, importance delta, lifecycle recommendation (`retain`, `elevate`,
`consolidate`, `archive`, `propose_deletion`), the full score breakdown and
plain-language reasons. `memory_decisions` stores the same evidence for the
activity feed, including ignored observations.

Conflict detection is a heuristic candidate signal: shared vocabulary plus a
negation mismatch or different numeric values. A conflict may create a
`contradicts` link or a reviewed proposal. It never rewrites the earlier
memory.

## Scoring model

`cognitive::score` normalizes eleven signals and combines them with persisted
weights (`cognitive_settings.score_weights`):

novelty, goal relevance, long-term usefulness, recurrence, user importance,
source reliability, confidence, temporal freshness, retrieval frequency,
relationship density and contradiction risk (subtracted).

Every result includes all signal values, each weight and contribution, and the
strongest reasons. Retrieval frequency has a small weight and cannot make a
memory important by itself. Weights are editable through the CLI, MCP and
desktop and are audited.

## Protection limits

`memory_limits` is scoped `global`, `agent` or `project`; the most specific
scope wins. Limits cover creations per hour, proposals per hour, open working
sessions, reflection proposals per run, events per maintenance run, an optional
autonomous importance cap and protected memory layers.

The engine checks limits before writing. A blocked operation records a
`blocked` decision and creates no memory or proposal. Protected, sensitive,
destructive and non-reversible operations still escalate through autonomy
policy even when a limit allows work.

## Adaptive context package

`cognitive::context_package` combines:

- budgeted working memory (goals, decisions, questions and active notes);
- cognitive retrieval over semantic, episodic and procedural memories;
- entity/project context already expressed through retrieval filters;
- temporal validity, source confidence, graph proximity and usage signals;
- a token budget and item cap.

Each item keeps its memory id, layer, score, per-signal details and provenance
(document, locator, claim and memory references) even when the content is
compressed. Omitted items carry a reason, and the package returns an explicit
expansion request with remaining budget and suggested queries. A semantic
query that finds nothing retries lexically.

## Feedback

`cognitive::feedback` stores task-level feedback (useful, irrelevant, missing,
outdated, procedure success/failure, new knowledge, self-evaluation) in
`task_feedback`. Applied utility changes are recorded one by one in
`feedback_adjustments` with before/after values.

Utility uses a neutral 0.5 prior. Agent self-evaluation is stored as opinion
and never changes verification. Reverting restores a value only when it is
still the value the feedback produced; a newer change is left untouched.

## Maintenance tasks

`memory_maintenance` rows are durable and cancellable. A run claims the task,
processes at most `max_batches` batches, commits the cursor after each batch and
checks cancellation between batches. Kinds:

- `embedding` - incremental FTS/vector index pass;
- `graph_associations` - bounded lexical relation candidates;
- `duplicate_scan` - exact normalized duplicate relations;
- `episode_consolidation` - reviewed episodic synthesis proposals;
- `stale_knowledge` - expired/outdated inventory;
- `contradiction_scan` - contradiction relation candidates;
- `importance_recalculation` - score-based update proposals;
- `archive_recommendations` - reviewed archive proposals for unused,
  low-importance, unprotected memories.

Handlers are idempotent. Re-running a batch repeats unique relations and
idempotent proposals instead of duplicating them. A batch budget that runs out
returns the task to `pending` with its cursor preserved; a handler error marks
it `failed` with `last_error`; cancellation is durable.

## Observe integration

`observe()` now:

1. persists an optional source document first;
2. extracts and classifies candidates;
3. detects exact duplicates across the whole active vault;
4. finds related and conflicting memories;
5. scores the candidate with the configurable model;
6. produces a decision plan;
7. applies policy and limits;
8. executes, proposes, enriches, records conflict, or ignores;
9. persists a decision row;
10. enqueues durable events for asynchronous indexing/cache work.

An observation that creates a memory still commits the memory before its
events. A failure after that point is reported in the candidate explanation,
never hidden.

## Interfaces

- CLI: `khem cognitive` includes score, limits, decisions, context packages,
  feedback, maintenance and the existing working/proposal/policy/event tools.
- MCP: `memory_context_package`, `memory_decision`, `memory_feedback`,
  `memory_maintenance`, plus score and limit actions on `memory_policy`.
  0.3.2 adds `memory_learning`, `memory_utility`, `memory_evolution` and
  `memory_insights` ([`SELF_LEARNING.md`](SELF_LEARNING.md)).
- Desktop: the Cognitive hub adds Memory Activity, Maintenance, Context
  Package, Feedback and Protection sections.

## Migration and rollback

Schema v10 is one additive migration (`0010_realtime_memory.sql`). It creates
new tables and seeds the global limits and default score weights. Existing
rows are untouched. A v9 binary refuses a v10 vault. Rollback is restoring the
pre-migration backup; there is no destructive down migration.

## Limits

- Language-model refinement is optional and outside the deterministic path.
- Maintenance runs in-process through a CLI, MCP or desktop worker.
- Feedback is an opinion with a neutral prior; it never promotes a memory to
  verified.
- Thai and English are the prioritized languages.
