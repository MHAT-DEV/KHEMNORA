# Contextual model discovery and downloads (0.4.5)

KHEMNORA can use a local GGUF model for embeddings and text generation.
Finding one should not require knowing Hugging Face conventions, and nothing
should ever be downloaded behind the user's back.

## When recommendations appear

Only when a feature that needs a model is entered and no suitable local model
is available:

- **Search** shows a notice while only the built-in lexical fallback is active,
  with a **Find models** action.
- **Settings → Knowledge storage** has the same action next to the embedding
  provider.

There is no global model store, no recommendation at startup, during vault
creation, or during background maintenance. If a model is already installed the
notice is not shown, and installed files are listed in the dialog instead.

## No automatic downloads

The strict rules implemented in `model_hub`:

- A recommendation never downloads anything. The user picks one file and
  confirms a dialog that shows the model, file, size and the identity used.
- The download runs only on that confirmation, shows progress, can be
  cancelled, and reports failure with a retry.
- A downloaded file is written to a `.part` file and renamed only after its
  size and (when published) SHA-256 are verified.
- An existing model file is never overwritten or silently replaced.
- Progress is coalesced into one notification per file (at most every 5% or
  4 MiB), and the terminal state replaces the progress entry.

Models are stored in the existing application-managed model directory
(`<vault>/models`), not in the knowledge tables.

## Compatibility

Hugging Face metadata is untrusted input. KHEMNORA parses it defensively and
classifies every model:

| Class | Meaning |
| --- | --- |
| Verified | A GGUF file with a known size and a task that matches the feature. |
| Likely compatible | Right shape but incomplete metadata (for example an unknown size). |
| Unknown | Not enough published metadata to judge. |
| Unsupported | No GGUF file, a different task, or a feature the runtime does not implement. |

Supported runtime: **GGUF through llama.cpp** for embedding and text
generation, on the platform KHEMNORA runs on (Windows x64 is the verified
desktop). Reranking is reported as unsupported because KHEMNORA has no local
cross-encoder runtime; its reranking is provenance-based and does not use a
model. Safetensors, PyTorch checkpoints and ONNX files are not loaded.

Hardware awareness uses the OS, architecture, logical CPU count and total
memory (`GlobalMemoryStatusEx` on Windows). GPU and VRAM are **not detected**,
so no GPU compatibility is claimed. Memory estimates are file size times a
per-feature factor and are labelled as estimates.

## Identity and privacy

Discovery and public downloads work **anonymously**. For gated or private
repositories the user connects **their own** Hugging Face account:

- There is no application-owned Hugging Face account, agent identity or shared
  service token.
- The token is stored in the OS credential store (Windows Credential Manager;
  a 0600 file fallback elsewhere) via the same secret-storage layer as vault
  keys. It is never written to SQLite, settings JSON, the vault, logs,
  notifications or model metadata.
- The token is attached only to requests whose URL is on
  `https://huggingface.co`. Overridden endpoints and other hosts never receive
  it.
- `HF_TOKEN`/`HF_TOKEN`-style environment variables are deliberately **not**
  read: an agent or MCP server that inherits the environment must not inherit
  the user's identity.
- The frontend receives only `{ connected, source }`. Connect accepts the token
  once; it is not echoed back. Disconnect deletes it.
- Search terms go to Hugging Face; vault contents, memories and notification
  data never do.

## CLI

```powershell
khem embeddings recommend --feature embedding
khem embeddings search "embedding gguf"
khem embeddings show owner/model
khem embeddings download owner/model --file model.gguf --yes
khem embeddings auth status
khem embeddings auth connect --token-file C:\path\to\token.txt
khem embeddings auth disconnect
```

`recommend`, `search` and `show` never download. `download` prints the file,
size and identity first and refuses without `--yes`. `auth connect` reads the
token from a file (or a hidden prompt when run interactively) and never takes
it on the command line.

## Agent and MCP boundaries

- Agents may explain compatibility or suggest a repository, but cannot acquire
  credentials, read the token, or start a download without the user's explicit
  confirmation in the desktop dialog or `--yes` on the CLI.
- No MCP tool exposes the Hugging Face token or connects an identity.
- The token is not part of agent context, tool results or notifications.
- Model downloads do not bypass capability checks, revision checks or the
  notification policy.

## Runtime verification (0.4.6)

Metadata compatibility is not runtime compatibility. `khem embeddings verify`
loads a GGUF through the real llama.cpp runtime and runs structural smoke
checks: the vector has the model's declared width, every value is finite, the
vector is not all zeros, Thai and empty input are handled, and different texts
produce different vectors.

The evidence is stored beside the model (`<file>.runtime.json`) with the file
size, content fingerprint, backend version, dimensions, elapsed time and
status. It is ignored when the model file changes or a different backend
version runs. Statuses: `runtime_unknown`, `load_verified`,
`inference_verified`, `load_failed`, `unsupported` (plus metadata-only
compatibility in the recommendation layer).

Text generation (0.4.7) is verified the same way with real inference:
`khem generation verify` loads the model, evaluates a prompt and generates
tokens. Its evidence is stored separately in
`<file>.generation.runtime.json` (task, generated tokens, context length), so
verifying one task never erases the other. Encoder-only architectures are
reported as `unsupported` instead of being called generation models. See
[`GENERATION.md`](GENERATION.md).

## Hardware awareness

`khem embeddings hardware` reports the platform, CPU identifier, logical
cores, total and available RAM, display adapters with VRAM (Windows display
class registry), the compiled backend and whether that backend can use the
detected GPU. On this machine, for example, an RTX 3080 Ti is detected while
`acceleration` is `cpu`: the build is CPU-only, and the app says so instead of
implying GPU speed. When a CUDA toolkit is installed, a readiness note says so
and states that a rebuild with the `cuda` feature is required; it never claims
acceleration. In 0.4.7 a CUDA build attempt on this machine failed at CMake
compiler detection (`cudafe++` crashed with the installed Visual Studio 2026
toolchain), so no GPU inference is claimed.

GPU/VRAM detection is hardware information only. Memory figures are estimates
from file size, and no model is promised to fit.

## Download resume, pause and integrity (0.4.6)

- A transfer writes `<file>.part` plus `<file>.part.json` (URL, ETag, total).
- A resume sends `Range`/`If-Range`; a `206` response is validated against the
  expected offset. A server that answers `200` restarts the file from zero.
- Pause keeps the partial file; cancel deletes it; an interrupted connection
  keeps it so the next attempt resumes.
- Disk space is checked before writing when the size is known.
- Integrity levels are explicit: `verified_sha256`, `size_only`, `unavailable`.
  The GGUF signature is always checked, and a checksum mismatch deletes the
  partial file.

## Limits

- Recommendations depend on what Hugging Face publishes at request time; the
  network may be unreachable, and the dialog then shows the error instead of a
  fake list.
- Compatibility is metadata-based. A model can still fail to load (for example
  an unsupported architecture), and KHEMNORA reports that honestly.
- Only the smallest GGUF file of a repository is offered as the default.
- Gated repositories need the user's own accepted access on Hugging Face.
- There is no pause, only cancel; a cancelled transfer deletes its partial file.
- GPU acceleration is not detected or recommended.
