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
```

## Retrieval benchmark

The benchmark is reproducible and uses a disposable in-memory vault:

```powershell
khem benchmark
khem benchmark --mode lexical
khem benchmark --deduplicate --diversify
```

It measures Recall@5, Recall@10, Precision@5, MRR, NDCG@10, top-5 context
relevance, duplicate retrieval rate and mean latency, overall and per labelled
language (Thai, English, mixed). The built-in corpus has 15 documents and 15
queries, including unspaced Thai, mixed scripts and an exact duplicate pair.

Measured on the primary Windows machine with the hashing embedder (no embedding
model installed), 15 queries:

| Mode | Recall@10 | P@5 | MRR | NDCG@10 | Context@5 | Duplicate rate | Latency |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Lexical | 0.933 | 0.240 | 0.900 | 0.909 | 0.767 | 0.033 | 0.94 ms |
| Hybrid (baseline) | 0.933 | 0.240 | 0.900 | 0.909 | 0.272 | 0.028 | 1.44 ms |
| Hybrid + deduplicate + diversify | 0.900 | 0.227 | 0.900 | 0.883 | 0.262 | 0.000 | 1.79 ms |

Interpretation: diversification removes duplicate results, but on this corpus
the duplicate documents are labelled relevant, so recall and NDCG fall slightly.
The option is a tradeoff for browsing, not a universal gain. The hybrid context
score is limited by the hashing embedder; it is not a measurement of a real
semantic model. The one cross-language miss ("Thai language spaces") needs a
multilingual embedding model and is not hidden.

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
- Bounded soak tests exist; multi-hour stability is not claimed.
