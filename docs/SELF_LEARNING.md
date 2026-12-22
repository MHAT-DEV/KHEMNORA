# Self-Learning Retrieval and Memory Evolution (0.3.2)

0.3.2 makes the cognitive memory layer improve from use without giving up
explainability, reversibility, local-first operation or user control. It builds
on the 0.3.1 decision engine, hybrid retrieval, feedback, lifecycle events and
maintenance framework; it does not add a second memory store or a training
service.

Schema v11 is one additive migration (`0011_self_learning.sql`). Existing
memories, documents, graph rows, claims, proposals, audit history and cognitive
state are unchanged. A v10 binary refuses a v11 vault; rollback is a restore of
the pre-migration backup.

## Three separate quantities

| Quantity | Question | Changed by |
| --- | --- | --- |
| Knowledge confidence | How sure is the system of the content? | Encoding, verification, explicit review |
| Verification | Was this user-provided, verified, inferred or outdated? | Source and review workflows |
| Retrieval utility | How useful was this memory in practice? | Labels, task outcomes, time decay |

A frequently useful memory is not thereby a verified fact. Utility updates never
write `verification`, never promote a claim to verified and never rewrite memory
content.

## Adaptive retrieval learning

`crates/khemnora-core/src/cognitive/learning.rs`

- Retrieval records one bounded aggregate per `(context, memory)`: retrieval
  count, positive/negative/caution labels, summed normalized features and last
  timestamps. There is no unbounded per-query log.
- Contexts are `global`, `project:<id>` or `task:<sorted terms>`. A project
  context reads and writes only its own row.
- Multipliers are learned from **pairwise evidence**: average features of
  positively labeled memories versus negatively labeled memories in the same
  context. A one-sided history cannot move a multiplier, and retrieval
  frequency is not a label.
- Multipliers stay in `1.0 +/- max_multiplier_delta` (default 0.35), are gated
  until both `min_positive` and `min_negative` labels exist, and decay toward
  1.0 when idle.
- Every accepted change stores the complete before/after weight snapshot in
  `retrieval_learning_history`. Revert refuses when a newer change exists;
  reset stores the before snapshot before returning to neutral.
- Only explicit labels and task outcomes update weights. Agent self-evaluation
  is stored as opinion and is never used as ground truth.

## Memory utility evolution

`crates/khemnora-core/src/cognitive/utility.rs`

One estimate per memory combines:

- long-term utility from positive, negative and caution labels;
- context-specific usefulness for each learning context;
- confidence-aware shrinkage toward neutral when evidence is thin;
- temporal decay with a 180-day half-life and a floor, so new evidence can
  recover utility;
- a redundancy penalty from recorded duplicate/near-duplicate relations;
- recorded source reliability.

Utility history stores the estimate **and the context label counts** behind it.
Revert restores both when nothing newer changed them; otherwise it refuses
instead of overwriting newer evidence.

## Task-outcome learning

Task feedback can carry a working session, a task outcome (success, partial or
failure), corrected memories and expanded memories, in addition to the 0.3.1
lists. The workflow is:

1. Assemble context for the task.
2. Execute with an agent.
3. Report what was used, what was wrong and what was missing.
4. Credit at most 16 memories per feedback row.
5. Update context statistics, bounded multipliers and utility.
6. Keep missing knowledge as a reported gap, not as a guessed memory.

A failed outcome with missing information produces a weak caution signal, not a
strong negative one, because the failure cannot be attributed to a memory.
Partial outcomes are supported. Users do not have to rate every task.

## Bounded online learning

- Incremental aggregates and per-context weights; no index rebuild and no GPU.
- At most 500 contexts by default, least-used contexts pruned first.
- At most 2,000 co-retrieval pairs per context.
- At most 16 learned memory updates per feedback row; 64 memory targets per row.
- At most 120 feedback rows per agent per hour.
- Deterministic fallback: with no evidence, every multiplier is exactly 1.0.
- Malicious or noisy feedback is bounded by clamps, pairwise evidence
  requirements, per-row and hourly caps, and full history.
- `adaptive_retrieval` settings are user-controlled: enable/disable, rates,
  minimum samples, decay and context cap.

## Learning guard (0.4.0)

`memory_learning guard` and the `retrieval_learning` maintenance kind re-run the
representative evaluation. If Recall@10 or MRR falls below the configured
thresholds (`guard_min_recall_delta` default 0.0, `guard_min_mrr_delta` default
-0.02), learned contexts are reset and adaptive ranking is disabled. Local
health also detects ranking collapse (many multipliers at one clamp) and
one-sided negative evidence; a collapsing context is disabled automatically and
the fallback is written to history.

## Memory evolution

`crates/khemnora-core/src/cognitive/evolution.rs`

A bounded run (at most 500 memories, 20 proposals, 200 findings) records:

- outdated or conflicting knowledge;
- recurring facts (through the existing episodic consolidation proposals);
- generalization candidates;
- fragmented knowledge without links;
- redundant procedures;
- ambiguous entity aliases;
- better categorization suggestions;
- useful knowledge that is hard to retrieve;
- co-retrieved memories that should be associated;
- knowledge gaps reported by task feedback.

Findings are stored in `memory_evolution_runs`. Every proposed change is an
ordinary `memory_proposals` row of kind `update`, `link`, `archive` or
`consolidate`; nothing is applied by the run. Apply and revert keep using the
existing snapshots, so originals and evidence remain.

## Evaluation

`crates/khemnora-core/src/cognitive/evaluation.rs`

The built-in corpus has English, Thai, project-scoped, stale and distractor
documents. It measures Recall@5, Recall@10, MRR, context relevance (precision in
the top five), duplicate retrieval rate, stale retrieval rate, mean latency and
rank-one overfitting violations. Baseline runs with adaptive ranking disabled.
Training uses explicit useful/irrelevant labels. Adaptive runs on the same
queries with usage recording off.

Measured on the development machine with the hashing embedder (7 queries; the
numbers are printed by the test and are not a claim of statistical
significance):

| Metric | Baseline | Adaptive |
| --- | --- | --- |
| Recall@5 | 0.929 | 0.929 |
| Recall@10 | 0.929 | 0.929 |
| MRR | 0.929 | 1.000 |
| Context relevance | 0.207 | 0.207 |
| Duplicate rate | 0.000 | 0.000 |
| Stale rate | 0.081 | 0.081 |
| Rank-one overfit violations | 1 | 0 |

The only measured gain is MRR: the project-context query moved its relevant
memory from rank 2 to rank 1. Recall, context relevance and stale rate did not
improve in this run. `khem cognitive learning evaluate` reports the current
numbers; no improvement is hard-coded or asserted beyond "not worse".

## CLI

```
khem cognitive learning status|weights|history|label|decay|enable|disable|reset|revert|evaluate
khem cognitive utility show|list|history|revert|refresh
khem cognitive evolution run|list|show|findings
khem cognitive insights
khem cognitive maintenance create --kind retrieval_learning|utility_recalculation|memory_evolution
```

## MCP

Authorized agents get `memory_learning` (Update), `memory_utility` (Read),
`memory_evolution` (Update) and `memory_insights` (Read). Every call goes through
the same capability policy, revocation and tool audit as 0.3.1.

## Desktop

The Cognitive Memory page adds a Memory Intelligence card: most useful
memories, underused valuable knowledge, co-retrieval pairs, knowledge gaps,
stale or conflicting candidates, learning progress, evolution proposals and
recent improvements. The user can disable learned ranking, reset it, revert the
latest learning change and run a bounded evolution pass.

## Known limitations

- Learning adjusts ranking multipliers and utility; it does not train the
  embedding model.
- Evidence is aggregate, so a context with very few retrievals learns slowly.
- Warm-starting a new project from another project's weights is deliberately
  not done: contexts stay separated.
- Decay is time-based and applied when maintenance or a command runs; there is
  no background daemon.
- Evolution findings are suggestions. Entity alias findings are reported but
  have no proposal kind of their own.
- The evaluation corpus is small and uses the local embedder; it demonstrates
  behavior, not statistical significance.
- Context labels are only as good as the feedback given. Self-evaluation is
  ignored for learning.
