# Phase 11 - Knowledge Intelligence & Temporal Reasoning

Phase 11 adds a knowledge layer above KHEMNORA's existing memory storage. It
does not change the retrieval engine, the ANN index or query planning. It binds
to stable storage interfaces so it can run while Phase 10's large-corpus
benchmark is still in progress.

The layer is additive. Every pre-Phase-11 memory, entity, relationship, source,
revision and audit record keeps its id and content.

## 1. Knowledge model

The schema version 7 migration (`0007_phase11_knowledge.sql`) adds:

| Concern | Storage |
| --- | --- |
| Alias metadata | `entity_aliases` columns: kind, language, confidence, source memory, created time |
| Entity redirects | `entities.merged_into`, `entities.merged_at` |
| Memory-entity links | `memory_entities` columns: confidence, provenance |
| Claims | `claims` (subject, predicate, object, polarity, scope, unit, confidence, status) |
| Valid time | `claims.valid_from`, `claims.valid_to` |
| Transaction time | `claims.tx_from`, `claims.tx_to` |
| Evidence | `claim_evidence`, linked to `memory_sources` or documents |
| Source reliability | `source_reliability` (explicit only) |
| Knowledge relations | `knowledge_relations` (duplicate, near duplicate, contradiction, supersession, temporal difference, related, uncertain) |
| Consolidation | `consolidation_proposals`, `consolidation_history` |
| Entity merge lineage | `entity_merge_history` |
| Background work | `knowledge_jobs` |

Existing fields are reused rather than duplicated: memories already carry
content, confidence, validity and revisions; `memory_sources` already carries
document, locator and quote; `memory_links` already carries memory-to-memory
relation types; `entity_aliases`, `memory_entities` and `relationships` already
carry the graph.

## 2. Bitemporal semantics

KHEMNORA keeps two timelines for every claim:

- **Valid time** (`valid_from`, `valid_to`): when the fact was true in the
  world.
- **Transaction time** (`tx_from`, `tx_to`): when KHEMNORA held that belief.

Intervals are half-open, `[from, to)`. A missing boundary is open or unknown,
never a guessed timestamp. Reads report uncertainty explicitly instead of
inventing overlap.

A correction never rewrites valid time. It inserts a new claim and closes
`tx_to` on the old one, recording a `supersedes` relation. The old row, its
evidence and its validity stay queryable forever. A retraction closes
`tx_to` without a replacement.

## 3. Classification rules

The system keeps these categories separate:

| Category | Meaning |
| --- | --- |
| Duplicate | Same underlying information |
| Related | Connected but not equivalent |
| Contradictory | Mutually incompatible within the same scope and overlapping time |
| Superseded | A supported correction replaces an earlier claim |
| Temporally different | Facts valid at different times |
| Uncertain | Evidence cannot decide |

Numbers are compared only after checking unit, scope, subject and time. Two
employee counts of `120` and `150` are temporally different when their validity
windows do not overlap, contradictory when they do, and uncertain when either
window is unknown. Different units (`people` versus `percent`) are never called
contradictory; they are reported as incompatible context.

Similarity never becomes truth. Near-duplicate scores are advisory
candidates. The most recent memory is not assumed correct.

## 4. Entity intelligence

Names are folded for matching with Unicode-aware case conversion, compatibility
width mapping, whitespace collapse and preservation of combining marks.
Stored names are never rewritten. Aliases may carry a language label and are
never translated or transliterated automatically.

Resolution returns one of:

- **Unique**: exactly one exact name or alias match with no competing exact match.
- **Ambiguous**: several exact matches, or only similarity-based candidates.
- **None**: no candidate.

Every candidate carries reasons. Ambiguous results go to a human or authorized
agent; they are never merged automatically. Entity merges are proposals with a
preview, an explicit approval, an applied snapshot and a guarded reversal.
The source entity is kept as a redirect, never deleted.

## 5. Integrity analysis

Duplicate and contradiction scans are bounded and incremental:

- Exact and normalized duplicates group by a deterministic content key.
- Near-duplicate candidates come from an inverted term index, so each memory
  is compared only with memories sharing terms, not with the whole vault.
- Claim relations compare subject, predicate, polarity, unit, scope and valid
  time before calling anything contradictory.
- Candidates are persisted in `knowledge_relations` with a score and reasons.
  They start as `candidate`; confirmation or rejection is a separate audited
  act.

## 6. Provenance and consolidation

Source reliability is recorded explicitly with a basis and evidence count. An
unrecorded source stays unknown; the neutral `0.5` placeholder is always shown
with the basis `unknown`, never as evidence.

Consolidation is proposal-first:

1. **Preview** describes effects, preserved data, conflicts and reversibility.
2. **Propose** stores the preview and the requester. Nothing changes.
3. **Review** approves or rejects.
4. **Apply** performs one transactional, audited operation. Source memories are
   archived, never deleted; their evidence, revisions and links remain.
5. **Revert** restores the recorded snapshot only when later changes would not
   be overwritten. Otherwise it refuses and leaves everything intact.

Background jobs are bounded by batch size and maximum batches. They record a
cursor, processed count, error text and terminal status so they can be
interrupted, resumed and inspected.

## 7. Security and data integrity

All Phase 11 tables live in the vault database, so they inherit SQLite3
Multiple Ciphers encryption, WAL transactions, backup and restore, and access
controls. Every mutation runs in an immediate transaction and appends to the
hash-chained audit log. MCP tools declare a capability and are checked against
both the client grant and the vault policy. Original memories are never deleted
by deduplication or consolidation.

## 8. Interfaces

CLI groups:

```text
khem knowledge claim add|list|show|supersede|retract|evidence|reliability
khem knowledge entity resolve|alias-add|merge-preview|merge-propose
khem knowledge consolidate preview|propose
khem knowledge proposal review|apply|revert|history|list
khem knowledge job create|run|cancel|list
khem knowledge scan|relations|review
```

MCP tools: `knowledge_query` (read), `knowledge_claim` (create),
`knowledge_integrity` (read-only scan) and `knowledge_consolidate` (update:
preview, propose, review, apply, revert and bounded jobs). Each call is checked
against the client grant and the server capability policy, and denials are
audited.

## 9. Migration and rollback

Migration 7 is forward-only and additive. It runs inside one transaction and
is checked with `PRAGMA quick_check` and `PRAGMA foreign_key_check` before it
commits. Older builds reject a vault whose schema is newer than they support,
so rollback is a restore of the pre-migration backup, not an in-place downgrade.
`khem backup` before upgrading is the supported recovery path. Individual added
tables are safe to drop in a diagnostic copy; added columns are simply ignored
by Phase 11 code when absent in an older restored backup.

## 10. Measured performance

The harness is `crates/khemnora-core/tests/phase11_performance.rs`, ignored by
default. Run it with `pwsh -File scripts/benchmark-phase11.ps1 -Memories 100000`.
It seeds a file-backed WAL vault, records claims, and measures the Phase 11
operations. Numbers below are one release-mode run on the development Windows
machine with Rust 1.99.1, a plaintext vault and synthetic multilingual data.
They are measurements, not guarantees; encryption and slower disks add cost.

| Metric | 10K memories | 100K memories |
| --- | --- | --- |
| Seed memories | 18.2 s | 242.1 s |
| Insert 1,000 claims | 1.0 s | 1.5 s |
| Entity resolution (average, 500 calls) | 1.9 ms | 1.9 ms |
| Exact duplicate scan | 112 ms | 184 ms |
| Normalized duplicate scan | 139 ms | 219 ms |
| Near-duplicate scan (inverted index) | 202 ms | 279 ms |
| Claim relation analysis (4,500 pairs) | 35 ms | 34 ms |
| Temporal query (average, 100 calls) | 4.6 ms | 4.5 ms |
| Persist integrity candidates | 381 ms | 524 ms |
| Consolidation round trip (per merge) | 8.7 ms | 11.8 ms |
| Knowledge job, two batches | 515 ms | 652 ms |
| Database after seeding | 31.5 MB | 276.8 MB |
| Database after Phase 11 work | 33.6 MB | 278.9 MB |
| Process working set | 30.6 MB | 37.3 MB |

Near-duplicate generation uses an inverted term index, so scan time grows with
shared terms rather than with the square of the vault. Claim analysis groups by
subject and predicate and caps group members and total pairs. A 1M run was not
executed in this environment: seeding extrapolates to roughly 40 minutes and
2.8 GB, and that resource budget was not available. The harness accepts
`KHEMNORA_P11_MEMORIES=1000000` unchanged.

## 11. Limits

- Claims are recorded explicitly through the API, CLI or MCP, or proposed by the
  optional AI services. Phase 11 does not attempt open-domain automatic claim
  extraction, because that would fabricate structure.
- Matching uses a documented subset of Unicode compatibility folding, not a
  full normalization database.
- No translation: multilingual aliases are matched as written.
- Near-duplicate and contradiction scans are bounded; large vaults use
  background jobs rather than an unbounded request.
- Source reliability is user- or agent-supplied. Absence of a record is
  reported as unknown.
