# Local text generation

KHEMNORA runs GGUF text models locally through llama.cpp. The same native
runtime and model cache serve embeddings and generation; no cloud provider is
involved and no prompt or output leaves the machine.

## What is supported

- GGUF decoder models that llama.cpp can load and evaluate.
- Prompt tokenization, context evaluation, token sampling, incremental text
  decoding, end-of-generation handling and bounded output.
- Streaming through a callback, cooperative cancellation, context limits and
  prompt truncation reporting.
- One or more sequential requests; each request gets a fresh llama.cpp context,
  so KV state never crosses requests.

Encoder-only architectures (`bert`, `nomic-bert`, `jina-bert-v2`) are refused
with `unsupported`: they produce pooled embeddings, not next-token text, even
though the runtime can return logits for them. Architecture metadata is only a
guard; actual generation capability is proven by loading the file and running
inference (`khem generation verify`), never by a Hugging Face `text-generation`
tag alone.

Verified during 0.4.7 on the primary Windows machine:

| Model | Purpose | License | Runtime result |
| --- | --- | --- | --- |
| `SmolLM2-135M-Instruct-Q4_K_M.gguf` (100.6 MiB) | text generation | Apache-2.0 | Loaded, generated text, streaming and cancellation verified on CPU |
| `nomic-embed-text-v1.5.Q4_K_M.gguf` (80.2 MiB) | embeddings | Apache-2.0 | Embedding regression preserved; generation correctly refused as encoder-only |

Model files are never bundled with KHEMNORA or committed to the repository.

## Configuration

Generation settings live in `<vault>/config.toml`:

```toml
[generation]
model_path = "models/SmolLM2-135M-Instruct-Q4_K_M.gguf"
max_tokens = 256
context_length = 4096
temperature = 0.8
top_k = 40
top_p = 0.95
repeat_penalty = 1.1
repeat_last_n = 64
seed = 1263010125
stop = []
threads = 0
gpu_layers = 0
chat_template = true
```

| Field | Default | Accepted range | Effect |
| --- | --- | --- | --- |
| `model_path` | none | vault-relative or absolute file | Explicit model file |
| `model` | none | name or file stem | Looks for `<vault>/models/<name>.gguf` |
| `max_tokens` | 256 | 1-8192 | Maximum generated tokens |
| `context_length` | 4096 | 0 (automatic) or 128-1048576 | Total context; clamped to the loaded model's training capacity |
| `temperature` | 0.8 | 0.0-4.0 | `0.0` selects greedy sampling |
| `top_k` | 40 | 0-1000000 | `0` disables top-k filtering |
| `top_p` | 0.95 | 0.0-1.0 | `1.0` disables nucleus filtering |
| `repeat_penalty` | 1.1 | > 0.0 and <= 4.0 | `1.0` disables the penalty |
| `repeat_last_n` | 64 | 0-1000000 | History the penalty looks at; `0` disables it |
| `seed` | fixed KHEM seed | any `u32` | Reproducible sampling |
| `stop` | empty | up to 16 strings, 256 bytes each | Ends generation; the stop text is not returned |
| `threads` | 0 | -1 or 0-1024 | `0` picks a default (at most 8) |
| `gpu_layers` | 0 | 0-1000 | Offloads layers only in a GPU build |
| `chat_template` | true | boolean | Wraps the prompt in the model's own template when it has one |

Every value is validated before a model is touched. Out-of-range values are
rejected with the field name and range; they are never silently clamped into
different behavior. `context_length` and `max_tokens` are the exception that is
reported: the effective context never exceeds the model's real capacity, and
the result records the context actually used.

`KHEMNORA_GEN_MODEL` overrides the model file for one process.

### Deliberately not exposed

Grammar/JSON constraints, logit bias, mirostat, beam search, per-request LoRA
adapters, speculative decoding and multi-sequence generation are not exposed.
They add surface without a product need. KV-cache reuse across requests is not
implemented either: a fresh context per request is the safe default.

## Context management

1. The requested context is clamped to the model's training context
   (`n_ctx_train`). A larger request is never claimed.
2. `max_tokens` is reserved for output (at most `context - 1`).
3. If the tokenized prompt does not fit the remainder, whole tokens are dropped
   from the middle: the beginning (instructions) and the end (the actual
   question) are kept. The number dropped is returned in
   `prompt_tokens_dropped` and shown by the CLI.
4. The prompt is evaluated in bounded batches; generation adds one token per
   step. Memory is bounded by the context window, not by output length.

A typical measured case: a 256-token context with a long prompt evaluated 224
prompt tokens, dropped 986, and generated 32 tokens.

Each request creates and drops its own context. Vault, user and request
boundaries are therefore preserved: no other request can observe the KV state
or the prompt.

## Streaming

`Generator::generate_streaming` calls the sink with each newly complete text
fragment. Token pieces are decoded through an incremental UTF-8 decoder, so a
multi-byte Thai character split across tokens is emitted exactly once and never
as broken bytes. The concatenation of all fragments equals the final text.

Streaming is real incremental inference, not a finished response split
afterwards. Tests assert that more than one fragment is emitted and that the
fragments join to the final text.

## Cancellation

`CancelToken` is a shared flag checked between prompt batches and between
generated tokens. Cancellation:

- before the request: returns `finish = cancelled` with zero tokens;
- during prompt processing: stops before the next batch;
- during inference or streaming: stops after the current token;
- leaves the model loaded and usable for the next request.

A single llama.cpp decode call cannot be interrupted from another thread; that
is the documented granularity. Cancellation is a returned state
(`GenerationFinish::Cancelled`) with the partial text, not a crash. The CLI also
accepts `--timeout-ms` for a cooperative time limit. Closing the process (Ctrl-C)
ends the context with it; the memory-mapped model file is not modified.

## Embedding and generation coexistence

Both tasks use the same process-wide llama.cpp backend and a small shared model
cache (up to four identities, least recently used forgotten). Loading the same
file for both tasks shares one copy of the weights. The embedding runtime keeps
its own pooled context; each generation creates a separate context. Context
creation is serialized because llama.cpp mutates model state while creating a
context.

Verified on the primary machine: embed -> generate -> embed returns identical
vectors, alternating model loads work repeatedly, a 20-round mixed soak grew
process memory from 253 MiB to 260 MiB, and generation after cancellation
succeeds.

Limits of the cache are documented in `KNOWN_LIMITATIONS.md`: models stay
memory-mapped for the process lifetime, so many distinct models accumulate
virtual mappings until exit.

## Backend and GPU

`khem embeddings hardware` reports the platform, CPU, RAM, display adapters,
the compiled backend and whether it can use a detected GPU. A detected adapter
is hardware information only.

The shipped build is CPU-only. During 0.4.7 the primary machine had an RTX 3080
Ti (12 GiB) and CUDA 13.3 installed, but a CUDA build failed during CMake
compiler detection: `cudafe++` crashed with the installed Visual Studio 2026
(MSVC 14.52) host toolchain. No GPU inference is claimed. `acceleration_note()`
states the readiness situation instead of implying acceleration.

A GPU backend remains optional (`cuda`, `vulkan`, `metal` features). If a GPU
build works on another toolchain, `gpu_layers` becomes effective; GPU memory
allocation errors surface as load or inference errors, and CPU fallback remains
the default.

## CLI

```text
khem generation status                 # backend, hardware, selected model, evidence
khem generation run --path model.gguf "Explain memory safety"
khem generation run --path model.gguf --max-tokens 64 --temperature 0 --json "Hello"
khem generation verify --path model.gguf # real inference, stores evidence
```

`status` never loads weights. `verify` writes `<file>.generation.runtime.json`
beside the model (separate from embedding evidence), including the file
fingerprint, backend version, generated token count and context. Evidence is
invalidated when the file or backend changes.

## Desktop

Settings -> Storage and models shows the selected generation model, backend,
runtime status, a model picker over installed GGUF files, prompt, maximum
tokens, temperature, Generate, Stop and Verify inference. Output streams into
the panel. Model selection only accepts a file name from the vault model
directory.

## Structured output

AI features ask for one JSON object. The reader accepts nested JSON, ignores
prose around the object (reported as `ignoredText`), removes a trailing comma and
closes a truncated object without inventing values. It retries once with a
corrective instruction only for shape problems; cancellation and transport
errors are not retried.

Failures are classified as `empty`, `malformed`, `truncated`, `unsupported`,
`timeout`, `runtime` or `cancelled`. A model that loads is only runtime
compatible: `khem ai capability` measures the actual probes and
`structured output: N/M JSON probes passed` is the evidence to trust.

`SmolLM2-135M-Instruct-Q4_K_M` measured 0/5 JSON probes, 0/1 text generation,
0/1 memory enrichment, 0/2 structured extraction and 0/1 knowledge comparison.
It is not suitable for structured output. Instruction following and
summarization passed 1/2 probes each.

## Privacy

- Inference is local; there is no remote fallback and no cloud dependency.
- Prompts and generated text are not written to logs, notifications or the
  vault. The CLI does not echo the prompt in its result.
- The output is returned to the caller and kept in memory; it is persisted only
  if a user explicitly saves it in an existing feature.
- Errors include the model path and technical detail, not prompt text.
- MCP exposes no generation tool. Agents cannot run generation, download models
  or reach Hugging Face credentials through this feature.

## Troubleshooting

| Symptom | Cause and fix |
| --- | --- |
| `no generation model selected` | Set `[generation] model_path` or pass `--path` |
| `unsupported: model architecture ... encoder-only` | Use a decoder/instruct GGUF; embedding models cannot generate text |
| `the context window leaves no room for the prompt` | Raise `context_length` or shorten the prompt |
| `the model chat template failed` | Retry with `--no-chat-template` (CLI) or `chat_template = false` |
| `cannot load GGUF model` | Wrong format, corrupt file, or insufficient RAM/VRAM |
| GPU is detected but not used | The build is CPU-only; see the backend note |
| Model file cannot be replaced on Windows | It is memory-mapped until the process exits |
