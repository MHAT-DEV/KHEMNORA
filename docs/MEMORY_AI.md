# Local AI memory workflows

KHEMNORA uses the GGUF model already installed for text generation to improve,
extract and summarize memories. Everything runs in the KHEMNORA process through
the shared llama.cpp runtime. There is no cloud fallback, no automatic model
download and no background inference.

## Provider selection

`provider_for_vault` resolves the language provider in this order:

1. `[ai] provider = "local"` in the vault config: the local GGUF runtime. The
   generation model must be selected; a missing file is an error.
2. Any other `[ai]` provider: the existing OpenAI-compatible adapter (Ollama,
   LM Studio, vLLM, OpenAI). This is an explicit user configuration.
3. No `[ai]` section: the local runtime when a generation model is selected.
4. Otherwise a clear error explaining both options.

A local failure never falls back to a remote endpoint. `khem ai provider` shows
what resolves, including when nothing does.

## Review before persistence

Every workflow returns a proposal. Nothing is written until the user accepts:

- Enrichment applied from the desktop or `khem ai enrich --apply` calls the
  ordinary `update_memory` path, so the previous content is kept as a memory
  revision and the change is audited.
- Suggested memories are created only when selected in the desktop dialog or
  when `khem ai extract-knowledge --save` is passed.
- A collection summary is stored as a new memory only with `--save` (CLI) or
  the Save button (desktop).

AI-created records are marked `ai_generated`; extraction records also carry
`{"origin": "ai_extraction", "model": ...}` in metadata. The original memory is
never overwritten silently and nothing is merged automatically.

## Memory enrichment

`enrich_memory` asks the model for:

- clearer content (shown in an editable field),
- a one-sentence summary,
- a suggested memory kind (advisory: the edit form owns kind changes),
- suggested tags,
- entities,
- key facts, each with an origin,
- missing-context questions, never guessed facts,
- possible overlaps among deterministically retrieved neighbours.

Fact provenance is validated, not trusted. A fact is `source` only when its
quote really occurs in the memory after whitespace normalization. A claimed
quote that is absent is dropped and the fact is labelled `model`. Duplicate ids
are accepted only when they belong to the related-memory list; hallucinated ids
are ignored.

Related memories come from a lexical hybrid search with the in-process hashing
embedder, so no GGUF model is loaded just to find candidates.

## Structured knowledge extraction

`extract_structured_knowledge` turns user-selected text into separate fields:

| Field | Meaning |
| --- | --- |
| `summary` | Model-written overview |
| `key_facts` | Statements with `source` or `model` origin |
| `entities` | Named things with a type |
| `concepts` | Short topic labels |
| `relationships` | Edges between names the extraction itself produced |
| `suggested_tags` | Lowercase labels |
| `suggested_memories` | Candidate memories, never saved text |

Relationships whose endpoints are not among the extracted entities or concepts
are dropped. Suggested memories are model suggestions, not source facts.

## Summarization

`summarize_memories` is bounded:

- memories are deduplicated by id and processed in input order,
- each memory is truncated to fit one batch and reported in `truncated_ids`,
- batches are filled to an approximate character budget (`batch_chars`),
- at most `max_batches` model calls are made; the rest are reported in
  `omitted_ids`,
- empty memories are reported as omitted, not silently skipped,
- batch summaries are combined by a final bounded call,
- cancellation is checked before every call and between batches.

The result contains `included_ids`, `omitted_ids`, `truncated_ids`, `batches`
and the model name. A summary never claims to cover a record outside
`included_ids`. If a small model repeats its input instead of summarizing, the
echo is rejected with an explicit error rather than shown or stored as a
summary.

The desktop summary dialog also attributes each sentence of the summary against
the covered memories (`attribute_summary`). Attribution works per claim, not per
whole sentence:

- Terms are folded and weighted; a word that appears in most records carries
  little weight, and shared generic vocabulary alone never attributes a source.
- Long Thai runs are compared by character bigrams that keep combining marks,
  so punctuation and spacing differences do not break a match.
- A sentence whose claims are only covered by combining several records is
  reported as partly sourced with `combinedSources = true` and every source id.
- Opposite polarity or different numbers between cited records set
  `conflictingSources = true`; both sides stay cited and the sentence is not
  marked direct.
- A record outside its valid time sets `outdatedSource = true` and is described
  as historical.
- Every result keeps short `sourceExcerpts`, matched and unmatched terms, a
  coverage value and a one-line `explanation`.

This is a coverage check, not factual verification: it can flag an unsupported
sentence, but a sourced label does not prove the sentence true. Cross-language
paraphrases with no shared vocabulary are reported unsupported rather than
guessed. The deterministic topic digest in related knowledge stays available
when no model is configured.

## Desktop

The memory detail panel has an **AI assist** row with three actions: Improve,
Summarize and Extract knowledge.

- The dialog states which model runs and that nothing is saved before review.
- Enrichment content is editable before applying; tags are optional.
- Extraction suggestions have checkboxes; only checked ones are created.
- Stop asks the running request to cancel between tokens or batches.
- Inference runs outside the vault lock, so browsing, editing and search stay
  responsive. One AI request runs at a time.
- When no provider resolves, the dialog shows the reason and the rest of
  KHEMNORA keeps working.
- A late reply from an older request is discarded. Switching memory or starting
  another action invalidates the previous run, so stale output cannot overwrite
  newer work.

## Model capability evaluation

A model that loads is only runtime compatible. The capability evaluation runs a
fixed probe set through the configured provider and grades each reply
deterministically:

| Probe group | What is checked |
| --- | --- |
| English instruction | Exact short reply |
| Thai instruction | Reply contains the requested Thai word and keeps Thai script |
| English summary | Shorter than the source, not an echo |
| Thai summary | Same, and Thai script preserved |
| JSON extraction | One JSON object with the required keys |
| Mixed-language extraction | Person and city from mixed English/Thai input |
| Grounded fact | The `quote` value contains the requested source span |
| Memory enrichment | JSON with `improved` and `tags` |
| Knowledge comparison | Pair-assessment JSON: known relation, numeric confidence and evidence |

Each task gets one level: `unsupported`, `unknown`, `runtime_compatible`,
`task_compatible` (real non-placeholder output), `inference_verified` (at least
one probe passed), or `quality_evaluated` (every probe for that task passed).
Placeholder-only, empty and echoed output never earns a quality level.

The report also counts JSON-shaped probes separately (`structured_output`).
A model can load and answer free text while failing every JSON check, and the
Knowledge comparison, extraction and enrichment workflows need valid JSON.
Settings shows this count next to per-task guidance, and the CLI prints it
after the task table.

```powershell
khem ai capability
khem ai capability --task summarization
```

Evaluation is explicit, bounded and cancellable. It never downloads a model
and never selects a remote provider. Settings has the same run/stop control.
It is a small fixed check, not a general model benchmark.

Measured with the available `SmolLM2-135M-Instruct-Q4_K_M` model: the English
instruction passed, the Thai instruction failed (missing Thai script), JSON
extraction and grounded quoting returned invalid JSON, and summarization
produced placeholder or over-long output. `instruction_following` ended at
`inference_verified` (1 of 2 probes); the other probed tasks stayed at
`task_compatible`. That matches the known limit of a 135M instruct model and is
reported instead of being smoothed over. The 0.4.11 packaged run measured
`structured output: 0/5` JSON probes; the knowledge-comparison probe failed with
invalid JSON, so that task also stayed `task_compatible` (0/1). The 0.4.12
packaged run measured the same `0/5` and `task_compatible` (0/1). Probes read
JSON strictly, so a reply that only parses after repair is still a failure: the
capability number describes the model, not this program's repair code.

## Memory quality review

The quality view aggregates the deterministic detectors that already exist:

- exact duplicates (byte-identical),
- normalized duplicates (Unicode/punctuation only),
- near-duplicate similarity candidates,
- claim contradictions,
- superseded or temporally distinct claims,
- uncertain claim relations,
- model-derived memories with no attached source.

Every issue reports its certainty (`definite` or `candidate`), an assessment,
confidence, affected memory and claim ids, and the evidence that produced it.
The assessment is separate from the issue kind:

| Assessment | Meaning |
| --- | --- |
| `exact_duplicate` | Byte- or normalization-identical content |
| `near_duplicate` | Similar wording or claims; a human decides |
| `explicit_contradiction` | Incompatible assertions with overlapping time and compatible scope/unit evidence |
| `possible_contradiction` | Incompatible assertion, but time, scope or unit evidence is incomplete |
| `possible_supersession` | Older record may be replaced by a newer one; never assumed correct |
| `complementary` | Different aspects that can both be true |
| `uncertain` | Not enough context to decide |
| `weak_provenance` | Model-derived memory with no attached source |

Pairs that are merely complementary are not raised as issues. A newer claim is
never assumed correct: disjoint valid times only produce a possible-supersession
issue, and the explanation repeats that scope, time and context must be checked.

Dismiss and resolve decisions are stored in the additive v13 table
`memory_quality_decisions` and audited. A decision never merges, rewrites or
deletes a memory; editing and merging stay in the ordinary memory views, which
preserve revisions and provenance.

### Optional AI pair comparison

The deterministic scan comes first. A model comparison is only started by an
explicit user action on one issue, through `compare_memory_pair`. It asks the
model whether the two memories state the same fact, add information, complement
each other, conflict, or cannot be judged. It is bounded to that pair, runs
through the shared single-request AI control (cancellable between tokens), and
returns an advisory assessment. Placeholder relations are rejected, a reply
without evidence has its confidence capped at 0.5, and a missing or non-numeric
confidence is shown as weak with an explicit evidence line. A model reply that is
truncated is closed structurally when that yields valid JSON (a trailing comma
is also dropped), and the assessment is capped at weak with an evidence line
saying so; no missing value is invented. If the reply has no usable object, the
request is retried once with a corrective instruction, never after a
cancellation or a transport error. Common relation spellings, numeric-string
confidence and string evidence are accepted, and a `reason`/`explanation` field
can stand in for `evidence`. Evidence spans that occur verbatim in a memory are
returned as `quotes` with that memory id; they are attributed, not paraphrased.
The result is never written into either memory and never merges anything. The
Quality tab shows a Stop button while the comparison runs, can turn an
assessment into an optional decision note, copy it as a report, retry a failed
comparison and discard it. A stopped comparison is a notice, not a failure.
The assessment also reports how many provider calls it used and whether the
reply was repaired or retried, so a second-attempt answer is visibly weaker
evidence. When the provider knows its context window (the local runtime with an
explicit `context_length`), the memory excerpts and output cap are sized from
it instead of using the fixed defaults, so a small configured window is not
silently overflowed.

### Related knowledge and supersession

`related_knowledge(memory_id)` is a deterministic, read-only pass over stored
text, shared entities, tags and classified claim pairs. Each neighbour gets one
relation (`same_fact`, `overlapping`, `complementary`, `possible_conflict`,
`possible_supersession`, `shared_topic` or `uncertain`), a 0..1 confidence hint,
an excerpt and its evidence. A conflict or supersession here is a review hint,
not a verdict, and the list is bounded (`khem knowledge related <id> --limit`).

When a review issue names an older and a newer record, the user can record a
supersession explicitly: a `supersedes` link is stored from the newer memory to
the older one and the issue is resolved with a note. The older memory is not
edited, archived or deleted; it stays available for history and its revision
snapshot is untouched. Reopening the issue removes the decision, but the stored
link remains visible through `khem mem links <id>`; a supersession is a
deliberate, audited action, not a hidden merge. To remove the link itself, use
`khem knowledge quality unsupersede <issue>` or the confirmed "Undo
supersession" action in the Quality tab: only the link and decision are
deleted, with audit entries.

The related-knowledge report also states how many memories were scanned,
whether the bounded scan covered the whole vault, how many candidates were
classified and the requested offset. It includes a deterministic topic digest:
direct excerpts are cited by id, shared vocabulary is marked inferred, possible
conflicts are marked uncertain with both sides kept, and empty or bounded groups
report their gaps. No model is involved.

The Knowledge area's **Explore** tab is the list-based explorer over the same
data: entity clusters with memory counts, related entities, memories per entity,
isolated memories, and an explained connection path between two memories
(`memory_connection`, bounded and cycle-free). It is read-only and hands a
selected memory to the ordinary memory view.

If no model is configured, the deterministic scan and review still work; the AI
action is disabled in the Quality tab with the reason, and the CLI reports the
provider error plus one practical next step. The same hint covers invalid JSON,
context limits and timeouts. Measured with the available 135M SmolLM2 instruct
model, the pair comparison returned no JSON object and was reported as a
provider error rather than being guessed. A larger instruction-tuned model is
required for a useful verdict.

```powershell
khem knowledge quality scan
khem knowledge quality scan --include-decided
khem knowledge quality dismiss <issue-id> --note "intentional repetition"
khem knowledge quality resolve <issue-id>
khem knowledge quality reopen <issue-id>
khem knowledge quality compare <issue-id>
khem knowledge quality supersede <issue-id> --by <newer-memory-id> --note "moved to the new record"
khem knowledge quality decisions
khem knowledge related <memory-id> --limit 20
```

The Knowledge area has a Quality tab with the same review actions, an "open
memory" handoff, filters, confidence sorting, side-by-side source records and
the same optional AI comparison.

## CLI

```powershell
khem ai provider
khem ai enrich <memory-id>              # review only
khem ai enrich <memory-id> --apply      # creates a revision
khem ai extract-knowledge --content-file notes.txt
khem ai extract-knowledge --content-file notes.txt --save
khem ai summarize-text --content-file long-note.txt
khem ai summarize-collection --id <id> --id <id>
khem ai summarize-collection --tag project --limit 20 --batch-chars 6000 --save
khem ai capability
khem knowledge quality scan
```

## Retrieval benchmark

The benchmark is reproducible and uses a disposable in-memory vault:

```powershell
khem benchmark
khem benchmark --mode lexical
khem benchmark --deduplicate --diversify
# Repeat to see run-to-run variance instead of one number:
khem benchmark --repeat 3
# Harder corpus: paraphrases, ambiguous queries, more cross-language cases:
khem benchmark --corpus paraphrase --show-misses
# Maintenance corpus: entities, time, units, scope, Thai/English:
khem benchmark --corpus maintenance --show-misses
# Save a JSON report once, then fail on any per-group regression later:
khem --json benchmark > baseline.json
khem benchmark --baseline baseline.json
```

It measures Recall@5, Recall@10, Precision@5, MRR, NDCG@10, top-5 context
relevance, duplicate retrieval rate, mean query latency, indexing latency and
vector storage size. The report records the embedder id and dimensions and
whether it is semantic. The built-in corpus has 18 documents and 21 queries:
unspaced Thai, mixed scripts, an exact duplicate pair, and six cross-language
cases labelled `th->en` or `en->th`. A `language` label groups cases; it does
not constrain which documents count as relevant.

`--corpus paraphrase` selects a second, harder corpus
(`khemnora-thai-english-paraphrase-v2`): 23 documents and 23 queries with
paraphrased queries, ambiguous single-word queries that have several relevant
documents, near-duplicate documents and four cross-language cases. It is a
separate benchmark name, so a v1 baseline is never compared with v2 numbers.
`--show-misses` prints every query that did not retrieve all of its relevant
memories, with each relevant document's rank and the top result keys. The query
count is printed for every run, because a metric without its sample size is not
evidence.

Measured with the hashing embedder on the paraphrase corpus:

| Mode | Recall@10 | MRR | NDCG@10 |
| --- | --- | --- | --- |
| Lexical | 0.739 | 0.601 | 0.639 |
| Hybrid | 0.826 | 0.788 | 0.791 |

Hybrid helps on this corpus, but the corpus is small and hand-labelled, so the
numbers are indicative rather than a general retrieval-quality claim.

With the real nomic-embed-text-v1.5 embedder over three repeats on the same
corpus, Recall@10 was 0.826-0.870 (mean 0.855, spread 0.043), MRR 0.722-0.739 and
NDCG@10 0.757. `th->en` Recall@10 was 0.500 and `en->th` 0.000-0.500. That is
better than the hashing hybrid on this run, but the spread is larger than the
difference and the model is English-first, so no multilingual or ranking claim
follows. No default ranking was changed.

`--corpus maintenance` selects a third corpus
(`khemnora-knowledge-maintenance-v3`): 29 documents and 27 queries labelled
`paraphrase`, `ambiguous`, `entity`, `temporal`, `unit`, `scope`, `time`,
`incomplete`, `thai` or `cross_language`. Every miss now carries a computed
reason: `ranked_below_cutoff` (returned too late), `cross_language` (query and
relevant document use different scripts), `partial_ambiguity` (several documents
are relevant and only some were found) or `lexical_gap` (same script, no shared
term). The reason is derived from ranks, scripts and labels; it is a starting
point for inspection, not a root-cause proof.

On the maintenance corpus, hashing hybrid measured Recall@10 0.889, MRR 0.778,
NDCG@10 0.800; its three misses were two `cross_language` and one `lexical_gap`
("stop a running request" against a memory that says "cancel token stops
generation"). With nomic the same corpus measured Recall@10 0.889, MRR 0.833,
NDCG@10 0.842 and the lexical gap disappeared, while all remaining misses were
Thai/English cross-language. That matches the interpretation above: the
semantic model fixes same-language paraphrase, and the missing piece for
cross-language is a multilingual model. No ranking was changed on the strength
of these small corpora.

Measured on the primary Windows machine with the hashing embedder (no
multilingual embedding model installed), hybrid mode:

| Mode | Recall@10 | P@5 | MRR | NDCG@10 | Context@5 | Duplicate rate | Latency |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Lexical | 0.667 | 0.171 | 0.643 | 0.649 | 0.540 | 0.048 | 0.86 ms |
| Hybrid | 0.857 | 0.190 | 0.679 | 0.720 | 0.206 | 0.028 | 1.41 ms |
| Hybrid + nomic-embed-text-v1.5 (768d), 3 runs | 0.667–0.762 | 0.171 | 0.629–0.677 | 0.660–0.695 | 0.171 | 0.048–0.052 | 13.6–15.0 ms |

Cross-language groups, hybrid mode:

| Group | Queries | Recall@10 | MRR | NDCG@10 |
| --- | --- | --- | --- | --- |
| Thai query, English doc (`th->en`) | 3 | 1.000 | 0.208 | 0.392 |
| English query, Thai doc (`en->th`) | 3 | 0.333 | 0.042 | 0.105 |

With the real nomic-embed-text-v1.5 model (English-first, 768 dimensions), the
cross-language groups were `th->en` Recall@10 0.000, MRR 0.000, NDCG@10 0.000
and `en->th` Recall@10 0.333, MRR 0.033, NDCG@10 0.096. Indexing took 166-260 ms
and the vectors occupied 55,296 bytes. This is a real semantic embedder, but it
is not multilingual: it did not improve Thai/English cross-language retrieval
and its overall hybrid Recall@10 (0.667-0.762) stayed below the hashing hybrid
(0.857). Ranking logic was not changed because no reproducible gain was
measured.

The neural numbers are not bit-reproducible: three runs of the same corpus and
model gave different overall scores. The hashing embedder is deterministic and
is the one used for the pinned regression floors. Treat neural comparisons as
noisy evidence and repeat runs before claiming a change.

`--repeat <n>` (1-10) runs the same benchmark, mode, options and embedder again
and reports min/mean/max for Recall@10, MRR, NDCG@10 and duplicate rate, plus
Recall@10 per language group. It also warns when the spread is non-zero. With
`--json` the output is `{runs, variance}`. Mixing runs from different
configurations is rejected, because their spread would be configuration
difference rather than noise. A `--baseline` is still compared against the first
run, and the command says so when repeated runs are requested.

Interpretation: the hashing embedder is word/character-n-gram based. It cannot
translate, so these cross-language numbers are lexical artifacts, not semantic
evidence. `en->th` mostly fails because the Thai documents share no Latin
tokens with the query. A multilingual embedding model is required to improve
this; the `multilingual-e5-small` registry entry exists but no model is
installed, and the numbers are reported as measured rather than simulated. Diversification remains a browsing tradeoff: on this
corpus duplicate documents are labelled relevant, so recall can fall.

Ranking explanations come from `RetrievalHit::explanation()`: they list the
channels (BM25, cosine similarity, graph proximity, cue, filter) and the fused
score. No reranking model is claimed or simulated.

Regression protection: `compare_benchmark_reports` compares a run with a
recorded baseline per group and per metric. It reports each regression
separately instead of collapsing them into one average, counts a missing
language group as a regression, and marks runs with a different mode, search
options or embedder as incomparable. The core test suite pins the measured
v0.4.9 hashing-hybrid floors, including `th->en` and `en->th`.

## Privacy

- Prompts and source text are not logged, persisted or put in notifications.
- The model file is read locally; nothing is uploaded.
- Remote providers exist only through explicit `[ai]` configuration and are
  never selected as a fallback.
- Errors may contain model output snippets, but no credentials: the existing
  provider adapter redacts its API key.

## Known limits

- Output quality depends on the installed model. A 135M-parameter instruct
  model can fail to return the requested JSON, repeat its input, or copy the
  prompt schema. Schema echoes are filtered and an all-placeholder answer is an
  explicit error; the summary echo guard rejects a repeated prompt. A larger
  instruct model is the fix.
- Only the local GGUF runtime is supported for local AI. There is no local
  reranking model, so no reranker is offered.
- Context is managed by truncation and batching, not by a sliding conversation
  window: each call is independent.
- Cancellation is cooperative between tokens and batches. One llama.cpp decode
  call cannot be interrupted.
- Capability levels come from a small fixed probe set. `quality_evaluated`
  means those probes passed, not that the model is generally reliable.
- Cross-language retrieval with the hashing embedder is lexical only. The
  `multilingual-e5-small` registry entry exists, but no multilingual GGUF model
  is installed and that entry has no download source, so semantic cross-language
  quality is not measured.
- Quality detection is deterministic and lexical/claim-based. Paraphrased
  duplicates with little shared vocabulary are still missed unless the user
  explicitly runs the optional AI comparison on that pair; the labelled
  evaluation reports those false negatives instead of hiding them. The AI
  comparison is an advisory model suggestion, not verified fact, and it can be
  wrong in either direction.
- Quality decisions are advisory records. Nothing is merged or deleted
  automatically, and a "resolved" decision does not itself modify a memory.
- Bounded soak tests exist; multi-hour stability is not claimed.
