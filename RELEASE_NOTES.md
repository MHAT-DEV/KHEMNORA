# KHEMNORA 0.3.1 Release Notes

**Release date:** 2026-12-22
**Platforms:** Windows x64 (desktop + CLI), Linux CLI
**Vault schema:** 10 (additive migration from schema 9)

0.3.1 makes the cognitive memory layer operational: agents can decide what to
remember, enrich or associate, protect user knowledge, assemble adaptive
context, learn from task feedback and run bounded background maintenance.

## Highlights

### Real-time memory decisions

Every observation produces an explainable decision: remember, associate,
enrich, conflict or ignore. The plan carries the chosen layer, duplicate and
conflict evidence, association ids, importance delta, lifecycle recommendation,
score breakdown and policy reasons. Decisions are persisted, including ignored
ones, so the Memory Activity view can answer *why* an agent acted.

Conflicts are candidates, not verdicts. An observation that disagrees with an
existing memory records a contradiction link or a reviewed proposal; it never
silently overwrites the earlier content.

### Memory scoring

Eleven signals feed a configurable weighted score: novelty, goal relevance,
long-term usefulness, recurrence, user importance, source reliability,
confidence, temporal freshness, retrieval frequency, relationship density and
contradiction risk. Each result returns every signal, weight, contribution and
the strongest reasons.

Retrieval frequency has a small weight and cannot make a memory important on
its own. Weights are stored in the vault and editable from the CLI, MCP and
desktop.

### Protected autonomy

Autonomy policy already scopes autonomy by memory, project, agent or globally.
0.3.1 adds protection limits on top: memories created per hour, proposals per
hour, open working sessions, reflection proposals per run, events per
maintenance run, an autonomous importance cap and protected memory layers.

A blocked operation is recorded as blocked and writes nothing. Destructive,
non-reversible, user-protected and sensitive operations still require explicit
review, whatever the autonomy level or limit says.

### Adaptive context packages

One call now returns a budgeted package that combines working memory with
ranked semantic, episodic and procedural retrieval. Items keep their memory id,
layer, score, signals and provenance even when compressed. Omissions carry
reasons, and the package includes an expansion request with the remaining
budget and suggested follow-up queries.

### Feedback without self-verification

Task feedback records useful, irrelevant and outdated memories, missing
information, successful or failed procedures, new knowledge and the agent's own
assessment. Utility moves from a neutral prior and every adjustment is stored
with before/after values. Reverts refuse to overwrite a newer change.

Agent self-evaluation stays an opinion. It never changes a memory's
verification status.

### Durable maintenance

Background tasks are durable rows with a kind, cursor, counters, attempts,
error, cancellation and bounded batch budget. Supported kinds:

embedding, graph associations, duplicate scans, episodic consolidation, stale
knowledge, contradiction scans, importance recalculation and archive
recommendations.

Runs are incremental and idempotent. A cancelled task stops between batches. A
failed handler leaves an inspectable error. A task that reaches its batch budget
returns to pending with its cursor intact.

## Compatibility and migration

Schema v10 is one additive migration. It creates new tables and seeds global
limits and default score weights; no existing row is changed or deleted. A v9
binary refuses a v10 vault through the existing newer-schema guard. Rollback is
restoring the pre-migration backup; there is no destructive down migration.
Backups and encrypted vaults include the new tables automatically.

## Known limitations

- Optional language-model refinement is outside the deterministic path.
- Maintenance runs in-process through a CLI, MCP or desktop worker; there is no
  background daemon or distributed queue.
- Importance recalculation and archive recommendations prepare reviewed
  proposals rather than silently rewriting memories.
- Feedback is an opinion with a neutral prior; it never promotes knowledge to
  verified.
- Thai and English are the prioritized languages.
- Association scoring in one observation examines a bounded recent window;
  exact duplicate detection streams the whole active vault.

See `docs/REALTIME_MEMORY_ENGINE.md` and `docs/COGNITIVE_MEMORY.md` for the
architecture and policy details.
