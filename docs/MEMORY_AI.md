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

Each task gets one level: `unsupported`, `unknown`, `runtime_compatible`,
`task_compatible` (real non-placeholder output), `inference_verified` (at least
one probe passed), or `quality_evaluated` (every probe for that task passed).
Placeholder-only, empty and echoed output never earns a quality level.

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
reported instead of being smoothed over.

## Memory quality review

The quality view aggregates the deterministic detectors that already exist:

- exact duplicates (byte-identical),
- normalized duplicates (Unicode/punctuation only),
- near-duplicate similarity candidates,
- claim contradictions,
- superseded or temporally distinct claims,
- uncertain claim relations,
- model-derived memories with no attached source.

Every issue reports its certainty (`definite` or `candidate`), confidence,
affected memory and claim ids, and the evidence that produced it. Dismiss and
resolve decisions are stored in the additive v13 table
`memory_quality_decisions` and audited. A decision never merges, rewrites or
deletes a memory; editing and merging stay in the ordinary memory views, which
preserve revisions and provenance.

```powershell
khem knowledge quality scan
khem knowledge quality scan --include-decided
khem knowledge quality dismiss <issue-id> --note "intentional repetition"
khem knowledge quality resolve <issue-id>
khem knowledge quality reopen <issue-id>
khem knowledge quality decisions
```

The Knowledge area has a Quality tab with the same review actions and an
"open memory" handoff to the memory explorer.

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
```

It measures Recall@5, Recall@10, Precision@5, MRR, NDCG@10, top-5 context
relevance, duplicate retrieval rate, mean query latency, indexing latency and
vector storage size. The report records the embedder id and dimensions and
whether it is semantic. The built-in corpus has 18 documents and 21 queries:
unspaced Thai, mixed scripts, an exact duplicate pair, and six cross-language
cases labelled `th->en` or `en->th`. A `language` label groups cases; it does
not constrain which documents count as relevant.

Measured on the primary Windows machine with the hashing embedder (no
multilingual embedding model installed), hybrid mode:

| Mode | Recall@10 | P@5 | MRR | NDCG@10 | Context@5 | Duplicate rate | Latency |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Lexical | 0.667 | 0.171 | 0.643 | 0.649 | 0.540 | 0.048 | 0.86 ms |
| Hybrid | 0.857 | 0.190 | 0.679 | 0.720 | 0.206 | 0.028 | 1.41 ms |
| Hybrid + nomic-embed-text-v1.5 (768d) | 0.762 | 0.171 | 0.629 | 0.659 | 0.171 | 0.052 | 13.56 ms |

Cross-language groups, hybrid mode:

| Group | Queries | Recall@10 | MRR | NDCG@10 |
| --- | --- | --- | --- | --- |
| Thai query, English doc (`th->en`) | 3 | 1.000 | 0.208 | 0.392 |
| English query, Thai doc (`en->th`) | 3 | 0.333 | 0.042 | 0.105 |

With the real nomic-embed-text-v1.5 model (English-first, 768 dimensions), the
cross-language groups were `th->en` Recall@10 0.333, MRR 0.033, NDCG@10 0.096
and `en->th` Recall@10 0.333, MRR 0.033, NDCG@10 0.096. Indexing took 166 ms and
the vectors occupied 55,296 bytes. This is a real semantic embedder, but it is
not multilingual: it did not improve Thai/English cross-language retrieval and
slightly lowered overall hybrid recall on this corpus.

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
  duplicates with little shared vocabulary are missed; the labelled evaluation
  reports those false negatives instead of hiding them. No model-assisted
  quality detection is claimed.
- Quality decisions are advisory records. Nothing is merged or deleted
  automatically, and a "resolved" decision does not itself modify a memory.
- Bounded soak tests exist; multi-hour stability is not claimed.
