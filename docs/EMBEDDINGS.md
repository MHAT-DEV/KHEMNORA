# Embeddings and semantic search

KHEMNORA embeds text locally. Two providers implement the same `Embedder`
trait, so indexing, the ANN index and hybrid retrieval do not change when the
provider changes.

| Provider | What it is | Dimensions | Needs a model |
| --- | --- | --- | --- |
| `hashing` | Deterministic feature hashing of words and character trigrams | 256 | No |
| `neural` | Transformer inference over a local GGUF file through llama.cpp | Model-defined | Yes |

`auto` (the default) uses an installed neural model when one is configured or
found in the vault, and otherwise keeps the lexical hashing provider. Existing
vaults therefore keep working after an upgrade without any download.

Nothing is sent anywhere: inference reads a local file. There is no cloud
embedding API, no telemetry and no implicit download.

## Choosing a model

Any GGUF embedding model that llama.cpp can load works. Two curated entries:

| Model | Dimensions | License | Languages | Notes |
| --- | --- | --- | --- | --- |
| `nomic-embed-text-v1.5` | 768 | Apache-2.0 | English (strong); other languages limited | ~80 MB Q4_K_M. The model used for the measurements below. |
| `multilingual-e5-small` | 384 | MIT | Multilingual, including Thai and English | Recommended for mixed Thai/English vaults. Obtain a GGUF build and add it with `--path`. |

The weights are **not** bundled with KHEMNORA. A model is a separate download of
roughly 80-500 MB depending on the quantization.

Nomic v1.5 is English-first. In the harness below, Thai semantic ranking is
poorer than Thai lexical ranking: for Thai, use a multilingual model or the
`lexical`/`hybrid` search mode.

## Installing and selecting a model

Model files live in `<vault>/models/` by default.

```powershell
# List curated models and what is installed
khem embeddings models

# Install a local GGUF and embed the vault with it
khem embeddings init --path C:\models\nomic-embed-text-v1.5.Q4_K_M.gguf

# Download a curated model first (network required), then embed
khem embeddings pull nomic-embed-text-v1.5
khem embeddings init --model nomic-embed-text-v1.5

# Configure only, or force a full re-embed
khem embeddings init --model nomic-embed-text-v1.5 --no-index
khem embeddings rebuild
```

`init` copies the file into the vault, validates that it loads, saves the
choice, and embeds pending memories in one pass. An invalid model is rejected
before the configuration is saved.

### Checking a model before using it

```powershell
khem embeddings capability
```

This reads only the GGUF metadata header: architecture, embedding width,
context length, pooling hint and the instruction prefixes (`query: ` /
`passage: ` for E5, `search_query: ` / `search_document: ` for Nomic). It
reports three states instead of guessing:

- `compatible = true`: a recognized encoder architecture such as `bert`,
  `nomic-bert` or `jina-bert-v2`.
- `compatible = false`: a recognized generation architecture. Loading a
  decoder-only chat model as an embedder can fail or crash inside llama.cpp,
  so the embedding runtime refuses it and falls back to lexical hashing.
- `compatible = null`: the file is absent or the architecture is not
  recognized. Nothing is claimed.

Your configured model is never replaced automatically. Installing or selecting
a model is always an explicit command, and no model file is downloaded
implicitly.

### Thai and English with multilingual E5

`multilingual-e5-small` is the curated cross-language option (384 dimensions,
`query: ` / `passage: ` prefixes). A Thai/English benchmark with real
embeddings needs the model file installed locally:

```powershell
khem embeddings models
khem embeddings init --path C:\models\multilingual-e5-small.gguf
khem embeddings capability
khem embeddings verify
khem benchmark --corpus v1
```

The benchmark reports Recall@k, MRR and NDCG and labels the embedding that
produced it. A run with the lexical hashing provider is a lexical baseline, not
evidence of multilingual semantic quality. The automated real-model check is
`cargo test -p khemnora-core --test thai_retrieval multilingual_e5_cross_language_retrieval -- --ignored --nocapture`
with `KHEM_E5_MODEL` pointing at the GGUF. Without the file it reports
`BLOCKED` instead of substituting another model. `scripts/validate-multilingual.ps1`
wraps that check and refuses to run without a model. See
[`MULTILINGUAL.md`](MULTILINGUAL.md) for the language matrix and decisions.

Environment overrides:

| Variable | Effect |
| --- | --- |
| `KHEMNORA_MODEL_DIR` | Model directory instead of `<vault>/models` |
| `KHEMNORA_EMBED_MODEL` | Model file for this process |
| `KHEM_E5_MODEL` | Multilingual E5 GGUF used by the opt-in cross-language test |
| `KHEMNORA_LLAMA_LOGS` | Keep llama.cpp loader output on stderr |

`config.toml` holds optional settings. Every field has a default, so the
section can stay absent:

```toml
[embedding]
provider = "neural"            # auto, neural or hashing
model = "nomic-embed-text-v1.5"
model_path = "models/nomic-embed-text-v1.5.Q4_K_M.gguf"
max_tokens = 512               # token window; longer text is truncated
threads = 8                   # 0 = automatic
gpu_layers = 0                # needs a GPU build of KHEMNORA
min_similarity = 0.0          # dense channel cosine floor
```

In the desktop app, **Settings -> Storage** shows the active provider, model,
dimensions and vector counts, accepts a local GGUF path, and rebuilds vectors.

## Lifecycle and data safety

- Every vector row stores its `model` identity and `dim`. A model identity is
  the file name, output width and a content fingerprint (size plus hashes of the
  first and last 64 KiB), so replacing a file is detected.
- Switching models never deletes the previous vectors. The old set remains the
  rollback path; `khem embeddings prune --yes` removes it explicitly.
- Model changes mark every memory dirty. `khem index` re-embeds incrementally,
  keyed by the content hash, so unchanged memories are never embedded twice.
- A pass runs in one SQLite transaction. An interrupted or failed pass rolls
  back completely and resumes from the same dirty set; there are no partial
  embedding rows.
- `khem embeddings status` reports embedded, pending and dirty counts per
  model. `model_changed` means a reindex is still due.

## Search modes

| Mode | Channels |
| --- | --- |
| `hybrid` (default) | FTS5/BM25, dense vectors, ANN (opt-in), cue anchors, graph expansion |
| `lexical` | FTS5/BM25, cue anchors, graph expansion |
| `semantic` | Dense vectors, ANN (opt-in), cue anchors, graph expansion |

Channels are fused with reciprocal rank fusion. The lexical channel is
weighted 0.6 against 1.0 for dense/graph/cue because an OR-joined FTS query
returns every memory sharing one token. English function words are dropped
from the FTS expression unless the whole query is stopwords. Thai runs are
still bigram-expanded. Index and query text both go through NFKC, so
full-width, half-width and decomposed forms match their canonical form; run
`khem index --rebuild` once after upgrading an existing vault.

Asymmetric models get their instruction prefixes: documents are embedded with
`search_document: ` and queries with `search_query: ` for Nomic; E5 uses
`passage: ` and `query: `. Prefixes come from the curated entry or from
`query_prefix`/`document_prefix` in configuration. Vectors are always
L2-normalized before storage.

ANN stays opt-in (`--ann`). It proposes candidates; the final dense score is
exact cosine. Without a consistent index, retrieval falls back to the exact
scan.

## Measured retrieval quality

Harness: `crates/khemnora-core/tests/retrieval_quality.rs`. Corpus: 20
KHEMNORA-style memories (English and Thai), 12 labelled queries. Metrics are
computed from the returned ranking; nothing is extrapolated from a larger
corpus.

Environment: Windows 11 x64, Intel Xeon E5-2690 v4 (14 cores), 64 GB RAM,
Rust 1.99.1, `nomic-embed-text-v1.5.Q4_K_M.gguf` on CPU, **debug test profile**.

| Strategy | Recall@5 | Recall@10 | MRR | Mean query ms |
| --- | --- | --- | --- | --- |
| Lexical only (FTS5) | 0.625 | 0.625 | 0.778 | 0.86 |
| Hashing semantic | 0.736 | 0.819 | 0.933 | 1.41 |
| Hashing hybrid (0.2.1 default) | 0.736 | 0.819 | 0.944 | 1.92 |
| Neural semantic | 0.778 | 0.931 | 0.933 | 16.29 |
| Neural hybrid | 0.778 | 0.931 | 0.958 | 16.59 |
| Neural hybrid, 0.4 similarity floor | 0.778 | 0.931 | 0.958 | 16.71 |

Indexing 20 documents with the neural model took 261 ms (13.0 ms per document)
in the same debug profile. The model file is 80 MiB. Numbers on this small
corpus are directional; a larger vault changes latency, not the ranking
strategy.

Reproduce:

```powershell
$env:KHEMNORA_TEST_MODEL = "C:\models\nomic-embed-text-v1.5.Q4_K_M.gguf"
cargo test -p khemnora-core --test retrieval_quality -- --ignored --nocapture --test-threads=1
```

## Resource requirements

- **Disk:** the model file (80 MiB for the Nomic Q4_K_M build) inside the vault,
  plus one vector per memory: `dimensions x 4` bytes (3 KiB at 768 dims).
- **RAM:** measured **138 MiB peak working set** for the release Windows x64
  build with the Nomic Q4_K_M model at the default 512-token window (sampled
  from a live MCP server process after one semantic search on the benchmark
  machine). Loaded weights plus llama.cpp buffers and the KV cache dominate;
  raising `max_tokens` raises memory.
- **Observed search latency (release build):** on a 4-memory smoke vault,
  five runs per mode including process start and model load averaged 48 ms
  (hybrid), 39 ms (semantic) and 40 ms (lexical). These are wall-clock smoke
  numbers, not a large-vault benchmark.
- **CPU:** inference is CPU-first and uses up to 8 threads by default. A batch
  of documents shares one graph evaluation.
- **GPU:** optional at build time through the `cuda`, `vulkan` or `metal`
  features of `khemnora-core`, then `gpu_layers` in configuration. The GPU path
  was not built or measured for this release: the 0.4.7 CUDA build attempt on
  the primary machine failed during CMake compiler detection with the installed
  Visual Studio 2026 toolchain, so every number here is CPU-only.

Text generation through the same runtime is documented in
[`GENERATION.md`](GENERATION.md).

## Building with neural support

`neural` is a default feature of `khemnora-core`. Building it needs a C++
toolchain with CMake and libclang for bindgen (set `LIBCLANG_PATH` when clang is
not on the default search path). `cargo build --no-default-features` produces a
hashing-only build for constrained platforms.

## Known limitations

- Nomic v1.5 is English-first; Thai semantic quality is limited. Use a
  multilingual GGUF model for Thai meaning-based search.
- Multilingual E5 real-model validation is **BLOCKED** on this machine: no
  multilingual E5 GGUF is installed. The capability panel reports architecture,
  dimensions, prefixes and a multilingual heuristic, but that is metadata, not
  measured cross-language quality. Do not treat a hashing or nomic run as an E5
  result.
- Embedding vectors are stored per model id. Switching models keeps the old
  rows and indexes the active model separately; prune is explicit. A model with
  different dimensions cannot reuse stored vectors, and a rebuild is required
  before relying on the new model.
- Quantized weights (Q4_K_M here) trade a little quality for size.
- One context per process; inference calls are serialized. Parallel searches
  queue behind one another.
- Loading the model costs time on the first operation of each process.
- Text longer than `max_tokens` is truncated at the head.
- There is no cross-encoder reranker; fusion and provenance reranking only.
- The Hugging Face download path could not be exercised in the release
  environment (the host blocks huggingface.co). Manual `--path` installation
  and the offline error path were tested.

## Licenses

- llama.cpp: MIT.
- nomic-embed-text-v1.5 weights: Apache-2.0.
- multilingual-e5-small weights: MIT.
- KHEMNORA: MIT.

## Knowledge Engine provider layer (v0.5.1 development)

The read-only Knowledge Engine has its own pluggable provider boundary and
compatibility metadata; see [`KNOWLEDGE_EMBEDDINGS.md`](KNOWLEDGE_EMBEDDINGS.md).
