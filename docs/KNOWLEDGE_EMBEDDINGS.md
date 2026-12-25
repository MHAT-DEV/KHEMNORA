# Knowledge Engine embedding providers (v0.5.1 development)

The Knowledge Engine now resolves embeddings through a pluggable local
provider boundary (`knowledge_engine::embedding_provider`) instead of
hard-coding the hashed embedder in indexing and retrieval.

## Providers

| Provider | Learned | Default dimensions | Purpose |
| --- | --- | --- | --- |
| `hashed` | No | 256 | Deterministic `khemnora-hash-v1` fallback. Explicitly labelled as a fallback; never presented as a learned semantic model. |
| `local_model` | Yes (when loaded) | Model-reported | Lazy local GGUF embedding model through the existing `neural` feature. Opt-in; never downloaded automatically. |
| `mock_learned` | Test-only | 64 (configurable) | Deterministic mock provider with a distinct model identity and dimensions. Used only for tests and offline evaluation of provider switching. |

Each provider reports a serializable `EmbeddingProviderInfo`:
`provider`, `configured_provider`, `model_id`, `model_version`, `dimensions`,
`tokenizer`, `learned`, `status`, `fallback_reason`, `configured_model_path`,
input/batch/concurrency limits and optional query/document prefixes.

## Configuration

Environment variables (used by `KnowledgeEngine::for_config`, `for_vault` and
`EmbeddingProviderConfig::from_env`):

| Variable | Default | Notes |
| --- | --- | --- |
| `KHEMNORA_KNOWLEDGE_EMBEDDING_PROVIDER` | `hashed` | `hashed`, `local_model` or `mock_learned` |
| `KHEMNORA_KNOWLEDGE_EMBEDDING_MODEL` | none | Path to a local GGUF embedding model for `local_model` |
| `KHEMNORA_KNOWLEDGE_EMBEDDING_DIMENSIONS` | `256` for hashed | Expected model dimensions for `local_model` |
| `KHEMNORA_KNOWLEDGE_EMBEDDING_MAX_INPUT_CHARS` | `8000` | Per-text character limit |
| `KHEMNORA_KNOWLEDGE_EMBEDDING_MAX_BATCH` | `64` | Batch size limit |
| `KHEMNORA_KNOWLEDGE_EMBEDDING_MAX_CONCURRENT` | `4` | Concurrent embedding call gate |
| `KHEMNORA_KNOWLEDGE_EMBEDDING_QUERY_PREFIX` | empty | Optional query prefix for model recipes |
| `KHEMNORA_KNOWLEDGE_EMBEDDING_DOCUMENT_PREFIX` | empty | Optional document prefix for model recipes |
| `KHEMNORA_KNOWLEDGE_EMBEDDING_MAX_TOKENS` | `512` | Local model token limit (clamped 16-8192) |

Programmatic configuration:

```rust
let engine = KnowledgeEngine::new(root).with_embedding_config(
    EmbeddingProviderConfig {
        provider: "local_model".into(),
        model_path: Some(path),
        dimensions: Some(768),
        ..Default::default()
    },
);
```

## Loading, fallback and limits

- Model loading is optional and lazy: constructing a `local_model` provider
  does not load weights. `ensure_ready()` triggers loading before indexing or
  semantic retrieval, and `status()` reports `lazy_unloaded` without forcing a
  load.
- A missing path/file, a build without the `neural` feature, or a model load
  failure resolves to the explicitly labelled hashed fallback with a
  `fallback_reason` and a `fallback_*` status. Nothing is downloaded.
- Input text is truncated to `max_input_chars`; batches are chunked by
  `max_batch`; a condition-variable gate bounds simultaneous embedding calls by
  `max_concurrent_requests`.
- Once a snapshot starts indexing it uses one resolved provider identity for
  all chunks. If the model fails to load, the whole snapshot uses the hashed
  fallback and records that identity.

## Vector compatibility and reindexing

Every snapshot records `embedding_provider`, `embedding_model`,
`embedding_dimensions`, `embedding_learned`, `embedding_tokenizer`,
`embedding_fallback_reason` and an `embedding_compatibility` key
(`provider|model_id|dimensions|learned`).

- Incremental indexing only copies unchanged chunk vectors when the previous
  snapshot's compatibility key matches the current provider. Otherwise the
  source is fully rebuilt.
- Semantic/hybrid search checks each active snapshot's compatibility key
  against the active provider and fails with a clear "rebuild the source"
  error on mismatch instead of comparing vectors from different models.
- Lexical-only search remains available without vector comparison.
- Changing the provider or model requires rebuilding each source
  (`rebuild_source` / CLI `khem brain source rebuild`).

## Current limitations

- No learned local embedding model is installed in the release environment;
  the `local_model` path is covered by configuration/fallback tests and
  compiles under the `neural` feature, but real-model semantic quality is
  **NOT TESTED**.
- `mock_learned` is a deterministic test provider, not a quality claim.
- No cloud API or paid service is required or supported by this provider
  layer.
- Hashed vectors remain the default and are explicitly reported as fallback.
