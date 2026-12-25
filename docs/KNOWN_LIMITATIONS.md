# KHEMNORA 0.5.0 Pre-release - Known Limitations

Honest limits of the 0.5.0 pre-release milestone (schema version 13, unchanged
from 0.4.18), observed or documented in this repository as of 2026-12-23.
Sections below keep their original version headings as a record. The desktop
application is release-verified on Windows x64 only; Linux x64 ships the CLI.

## Encryption and keys

- New vaults are encrypted by default in both the CLI (`khem init`) and the
  desktop first-launch setup. **Existing plaintext vaults stay plaintext** until
  the user converts them (`khem vault encrypt --yes` or the desktop conversion
  action). Migration is explicit, not automatic.
- The desktop no longer creates a vault silently. A first launch shows setup;
  plaintext creation is an advanced, explicitly confirmed compatibility path.
  The v0.4.17 plaintext-first-launch defect is fixed and covered by tests.
- Conversion requires write access and roughly twice the database size in free
  space. It keeps a verified plaintext backup and the original vault; deleting
  those plaintext copies remains a separate user action.
- Encryption is SQLCipher-compatible SQLite through SQLite3 Multiple Ciphers.
  The C cryptography is upstream code that KHEMNORA has **not independently
  audited**.
- On Windows the master key lives in Credential Manager. On other platforms the
  fallback is a 0600 key file; Linux Secret Service integration is not
  implemented.
- **Losing both the master credential and the recovery key loses the vault.**
  There is no backdoor. The recovery key is shown once and never stored.
- The pre-encryption plaintext backup and any preserved copies remain until the
  user deletes them. **Secure deletion is not claimed**: filesystem journals,
  WAL remnants and SSD wear leveling may keep old plaintext.
- While a vault is unlocked, keys and decrypted pages are in process memory.
  Pagefile, hibernation, crash dumps and a compromised OS session are outside
  the application's protection.
- Key rotation rewraps the root secret. A full data rekey (`Store::rekey`) is
  implemented and tested, but the CLI rotates wrapping keys only.
- Audit checkpoints protect against truncation only up to the last checkpoint.
  An attacker with the vault key can rewrite the chain and re-sign the
  checkpoint. Copy the checkpoint to separate storage for stronger protection.
- A checkpoint can only be created for an encrypted vault: the checkpoint MAC
  needs the vault key. A plaintext vault has no checkpoint and therefore no
  truncation witness until it is encrypted.

## Retrieval and embeddings

- Neural embeddings are now available (`NeuralEmbedder`, local GGUF inference
  through llama.cpp), but **no model weights are bundled**. Without an
  installed model, `auto` keeps the lexical feature-hashing provider, so an
  upgraded vault behaves exactly as in 0.2.1 until a model is added.
- The curated `nomic-embed-text-v1.5` model is **English-first**. Measured Thai
  semantic ranking was weaker than Thai lexical ranking; Thai meaning-based
  search needs a multilingual GGUF model (for example multilingual-e5-small).
  Mixed Thai/English retrieval stays usable because the hybrid mode keeps the
  FTS bigram channel.
- Model download from Hugging Face was **not executed** in the release
  environment: the host blocks huggingface.co. Manual installation from a local
  GGUF file, the offline fallback and the indexing lifecycle were tested.
- GPU offload is a compile-time feature (`cuda`, `vulkan`, `metal`) plus
  `gpu_layers`. It was **not built or measured** for this release; the CPU path
  is what the measurements cover.
- One llama.cpp context is shared per process, so embedding calls are
  serialized. The first operation in a process pays the model load cost.
- Input longer than the token window (512 by default) is truncated at the head.
- Dense exact search still scans the bounded candidate set; the ANN index
  remains opt-in and off by default (see below). The Phase 9/10 harness measures
  the actual cost rather than extrapolating.
- FTS5 uses the `unicode61` tokenizer. Thai, Chinese, Japanese and Korean runs
  are bigram-expanded in the index and in queries, so substrings can match
  without a dictionary; this is not linguistic segmentation and can produce
  false positives. English function words are dropped from the MATCH
  expression unless the whole query is stopwords.
- Graph-enhanced search expands through entities of top hits. Entity
  resolution is exact/alias based: ambiguous matches are an error, not a guess.
- Contradiction detection is advisory and heuristic; candidates require human
  review.
- The base candidate pool is bounded for cost, but exact lexical and cue
  matches are searched across the whole filtered scope before fusion. Graph
  expansion is still bounded by that pool.

## ANN retrieval

- The ANN index is **IVF-Flat**: k-means lists plus exact rescoring of the
  candidate union. There is no graph index (HNSW) and no product quantization.
- At 10K, 100K and 1M, ANN candidate generation added latency (9 ms, 123 ms,
  1,197 ms) instead of removing it, because the exact dense channel is now
  bounded by the candidate set. Needle Recall@10 stayed at 0.95 in both modes.
  ANN is therefore **off by default**; `khem search --ann` opts in. Results are
  in `PHASE10.md`.
- `nprobe` is a global setting (`khem ann configure --nprobe`), not per query.
  Adaptive mode retries with double `nprobe` only when the first pass is short.
- Building the index costs O(N x nlist x dimension) and holds one immediate
  write transaction; it is explicit, not automatic.
- Training uses a bounded sample (4,096 vectors) and at most 256 lists.
- Changing the embedding model makes the index unavailable until rebuilt; old
  model assignments remain attached to their own embedding rows.
- ANN tables are derived but are stored in the vault, so they are included in
  backups and restores and cost encrypted-vault space and time.
- The ANN index inherits SQLCipher's encryption cost; encrypted 1M ANN was not
  run.
- Agreement between ANN-ranked and exact-ranked top lists is noisy and is not
  used as the quality metric; known-needle recall is.

## Memory intelligence

- Decay is advisory and threshold-based, not learned.
- Near-duplicate detection compares bounded feature sets over at most 500
  active memories; it is O(n²) within that bound and never merges records.
- Synthesis is a structured verbatim digest with provenance, not generated
  prose.
- Supersession keeps the old record as history; nothing is rewritten.

## Knowledge intelligence and temporal reasoning

- Claims are recorded explicitly or proposed by optional AI services. There is
  no automatic open-domain claim extraction, because guessed structure would
  fabricate facts.
- Matching uses a documented subset of Unicode compatibility folding, not a
  full normalization database. It never transliterates or translates.
- Duplicate, near-duplicate and contradiction scans are bounded. Large vaults
  are expected to use resumable background jobs.
- Valid time and transaction time are both optional at the boundaries. An
  unknown boundary produces an `uncertain` classification, never a guessed
  overlap.
- Source reliability is supplied by a user or agent with a stated basis.
  Unrecorded sources are reported as unknown rather than assigned a truth
  value.
- Entity merges preserve the source id as a redirect. Reversal is refused when
  new references were added after the merge.
- Consolidation reversal depends on the stored before/after snapshot. It is
  exact only while the target has not changed since application.
- Background jobs run in bounded batches inside the calling process; Phase 11
  does not install a background service.

## Tokens and context

- Token counts come from a **heuristic tokenizer**, not an exact model
  tokenizer. Estimates are labelled `exact_tokens = false`.
- Context compression is sentence-aware truncation, not model summarization
  (unless the optional AI provider is configured).

## AI provider

- AI features are **optional** and need an OpenAI-compatible endpoint plus
  `KHEMNORA_API_KEY`.
- The provider has **not been tested against a live commercial service**;
  tests use local fakes.
- Without a provider, every deterministic command still works.

## Desktop GUI

- **Translations are AI-generated first passes**, complete for all eight
  languages but not reviewed by native speakers.
- CJK and Thai rendering depends on installed fonts; missing glyphs are
  possible on minimal systems.
- A Windows display-language change may require a restart; theme changes are
  detected live.
- The GUI is verified by the production build and **142 component tests**.
  Create, edit, live CLI updates and the Settings sections were also driven in
  the packaged Windows application. Screen-reader behavior has not been
  audited with NVDA or Narrator.
- English and Thai are complete. Japanese, Korean, Simplified Chinese, Spanish,
  German and French fall back to English for untranslated strings until they
  are reviewed.
- Live synchronization is bounded: changes from the CLI, MCP servers, indexing
  or maintenance appear within one watcher interval (up to 5 seconds), not
  instantly. There is no push channel between those processes and the desktop.
- Indexing shows an indeterminate progress state with elapsed time; the core
  reindex call does not stream per-memory progress.
- Project workspace, context builder, graph canvas and document detail keep
  their previous layouts; the redesign focused on navigation, the knowledge
  workflow, settings and the interaction system.
- There is **no multi-vault switching in the UI**.
- Settings cannot edit configuration; vault path and AI provider are configured
  outside the UI.
- The desktop reconciles external changes through a bounded revision check
  rather than a live event stream from other processes.
- The desktop app needs an unlocked vault. It uses the OS credential store
  automatically; otherwise `KHEMNORA_MASTER_KEY` or `KHEMNORA_RECOVERY_KEY`
  must be set before launch. There is no in-app recovery-key prompt yet.
- Encrypting, decrypting and rotating vault keys remain CLI-only; the Desktop
  shows vault state but cannot change it.
- CLI PATH integration writes the current user's `HKCU\Environment` value. It
  is unit-tested for preservation, de-duplication and rollback, but the real
  user PATH was not modified during automated testing.
- The desktop webview uses a restrictive Content-Security-Policy: scripts are
  limited to the application, connections to Tauri IPC, and objects and frames
  are refused. Inline styles remain allowed because the interface sets style
  attributes; no remote content is loaded.
- Window geometry persistence was validated natively on one 100% display.
  Multi-monitor and 125/150/175/200% scaling are covered by unit tests only.
  Monitor work area is not known, so a restored window can overlap the taskbar.
- The Windows 11 Snap Layout flyout was validated by its native hit-test
  contract, not by an interactive hover; the maximize button loses webview
  hover feedback while the Snap zone is active.
- 0.2.1 packages were built and installed on the QA machine. The installers
  are Authenticode-signed with a self-signed development certificate
  (`CN=KHEMNORA`); the chain is untrusted and the signatures are
  untimestamped. Updater `.sig` files and `latest.json` were generated, but
  the in-app updater flow was not exercised end to end.

## Cognitive and agentic memory

- Autonomy policy governs the cognitive engine only. Existing explicit
  CLI/MCP/desktop commands keep their own capability checks and can still
  perform an operation the policy would escalate.
- The default global policy is Assisted, so an agent observation creates a
  proposal until the user configures a broader scope.
- Association scoring in one observation examines a bounded recent window of
  active memories. Exact duplicate detection streams the whole active vault.
- The event outbox is processed in-process by a CLI, MCP or desktop worker.
  There is no distributed queue and no background daemon.
- Consolidation and reflection are deterministic extractive summaries. Their
  output is a proposal, not established truth; synthesized memories are
  always `inference`.
- Reflection does not modify executable code, policies, tools or other agents.
- Working memory is scratch state: expired items can be pruned and are not
  evidence for a durable claim.
- Optional language-provider refinement is not part of the deterministic core;
  model failures cannot corrupt a stored memory because proposals are separate
  rows.
- Protection limits are counted from recorded memory decisions and proposals.
  Direct writes made outside the cognitive engine are not retroactively counted.
- Maintenance tasks run when a CLI, MCP or desktop worker executes them. A task
  left pending has no daemon to pick it up.
- Importance recalculation and archive recommendations create reviewed
  proposals; they do not silently rewrite memories.
- Feedback adjusts relevance utility only. Agent self-evaluation never changes
  verification or claims knowledge as verified.
- Score weights are global cognitive settings, not per-agent weights; autonomy
  policy and protection limits remain the per-agent controls.

## Self-learning retrieval and memory evolution (0.3.2)

- Learned multipliers adapt ranking over fixed signals. They do not train or
  change the embedding model, and they cannot make a memory verified.
- Evidence is aggregated per context. A context with few retrievals learns
  slowly, and a brand-new project starts neutral rather than borrowing another
  project's weights.
- Utility history revert is exact only while no newer labels changed the same
  estimate; otherwise it refuses.
- Decay is applied by an explicit command or maintenance task. There is no
  background daemon, so weights do not decay while nothing runs.
- Evolution runs are bounded and produce reviewable proposals. Entity alias
  findings are informational because there is no entity proposal kind.
- The Thai/English evaluation corpus is small and runs with the local embedder.
  Its measured deltas demonstrate behavior, not statistical significance.
- Feedback is capped at 64 memory targets per row, 16 learned updates per row
  and 120 rows per agent per hour. These caps are deliberate protection, not
  full Byzantine-feedback resistance.

## Reliability and concurrency (0.4.0)

- SQLite allows one writer at a time. Writers queue up to the busy timeout
  (15 s by default) and then fail clearly; long maintenance batches can make
  other writers wait.
- The stdio MCP server handles one request at a time per process. Concurrent
  agents are supported across processes, not inside one stdio session.
- WAL can grow until a checkpoint; `Store::checkpoint_wal` truncates it.
  `synchronous=NORMAL` may lose the latest transaction on power loss, though
  the database stays consistent.
- No multi-hour or multi-day soak test was run. Bounded stress tests cover
  sustained local work, connection cycling and interrupted transactions only.
- No physical power cut or kernel crash was injected.
- Migration snapshots are written next to the vault as
  `<database>.pre-migrate-v<from>.bak` and are not deleted automatically.
  Migration re-verifies the snapshot and checks its schema is exactly
  `v<from>`; a corrupt or mismatched snapshot blocks migration without
  overwriting or deleting it. Older builds refuse a newer-schema vault at open
  before writing to it.
- Component checks are cached in `cognitive_settings`; a stale result can
  survive until configuration, file stamps or versions change, or until
  `--refresh` is used.
- The desktop Runtime health card can re-check and repair the search index. It
  cannot install embedding models or change provider configuration.
- Thai retrieval still uses dictionary-free bigram phrasing, not full Thai word
  segmentation. The remaining cross-lingual miss needs a multilingual model.
- The Thai/English benchmark is small and runs with the hashing embedder;
  latency is machine-dependent.

## Organization (KHEMNORA Evolution)

- Spaces and collections are organizational labels, **not access control**.
  Every unlocked vault user can read every item; MCP capabilities remain the
  only per-client restriction.
- Spaces, collections, memberships, tag maintenance and saved views are
  exposed in the Desktop UI. The CLI and MCP tools do not expose them yet.
- Saved views are stored for the knowledge list scope; graph and activity
  scopes exist in the backend but have no UI yet.
- The graph does not yet offer space/collection scopes, grouped clusters,
  saved graph views or the spatial visual workspace. Relationship provenance
  and relationship removal are available.
- Organization queries were measured at 10K memberships (page 14 ms, tree
  3 ms, memberships 0.2 ms). 100K and 1M were not run.
- Collection membership is cleaned when a memory is deleted through the Core
  API; a document delete path must remove its memberships too when document
  deletion is exposed.

## MCP and integrations

- The MCP server implements protocol revision **2024-11-05** over stdio.
- MCP is **stdio only**; there is no HTTP/SSE or other remote transport. If one
  is added it must enforce authentication and transport security.
- `khem mcp` requires a client token. Capabilities are deny-by-default per
  client. `KHEMNORA_MCP_LEGACY_ALLOW_ALL=1` deliberately restores the old
  unauthenticated behavior and should be used only for controlled local work.
- Tokens are bearer credentials: a stolen token can be replayed until it is
  revoked or expires (K-16).
- The bundled Agent Skill is documentation, not runtime enforcement.
- The Desktop "local server session" is a supervised diagnostic process over
  stdio, not a long-running service external clients connect to. Each MCP
  client starts its own server process.
- Generated client configuration contains a bearer token in plain text. It
  must be stored where only the user can read it and regenerated after token
  rotation.
- The installed KHEMNORA on the QA machine is a per-user NSIS 0.2.1 in
  `%LOCALAPPDATA%\KHEMNORA`. The 0.2.1 MSI is built and smoke-tested but was not
  installed because replacing the installed application requires explicit
  authorization.

## Packaging and platform

- **Self-signed code signing.** Windows SmartScreen may warn on first run: the
  packages are signed by a development certificate whose chain is not publicly
  trusted, and the signatures are untimestamped.
- **Update channel is new.** The previously released 0.1.0 has no updater, so
  moving to 0.2.0 is a manual install. Windows 0.2.0-1 Beta to 0.2.0 can update
  in place when the signed manifest is available. For 0.2.1, use the in-app
  updater if it is offered; otherwise install the NSIS package manually. Linux
  packages (`.deb`, `.tar.gz`) have no Tauri updater and are updated manually.
  See `UPDATES.md` and `RECOVERY.md`.
- Application recovery is CLI-first; there is no separate recovery window.
- **Windows x64** desktop and CLI are built and release-verified. **Linux x64**
  CLI is built and runtime-verified; the Linux desktop bundle is not built in
  this release because the Linux WebKitGTK/GTK build dependencies were not
  available in the release environment. ARM64 Windows, ARM64 Linux and macOS
  are not validated.
- Installers use the default WebView2 bootstrapper, which may need network
  access on a machine without WebView2.

## Storage and backup

- Backups are **manual** (`khem backup --to ...`): no scheduling, rotation or
  retention policy. KHEMNORA never deletes a backup.
- `khem restore --from <backup> --yes` validates the snapshot, keeps the
  replaced vault as `khemnora.db.pre-restore-<timestamp>`, and rolls back on
  migration failure. Close every KHEMNORA process first. A restore journal
  (`khemnora.db.restore-journal.json`) is written before the old vault is
  moved aside. If a restore is interrupted without a database, opening the
  vault refuses to create an empty one and `khem recovery status` reports the
  journal and preserved copy for explicit recovery. A crash can also leave
  dot-prefixed `.khemnora.db.restore-tmp-*` WAL/SHM sidecars beside the vault;
  they are not read by the vault and can be deleted.
- Backup publication is atomic and verified; no OS-level crash or power-loss
  injection has been performed.
- Prompt-injection defenses are design-level, not a sandbox. Running an agent
  with write access is a trust decision.

## Data model

- Documents are text-centric: no OCR, audio or image ingestion.
- Entity/relationship metadata is flexible JSON with limited schema validation.
- Deletion is permanent once confirmed; only archival is reversible.
- Large-vault behavior is measured by the scale harness at 1K/10K/100K/1M.
  Actual outcomes are recorded in `PHASE9.md` and `PHASE10.md`; no number is
  extrapolated to a size that did not run.

## Maintenance release (0.4.1)

- Retrieval speedups were measured on this repository's Windows machine with
  the hashing embedder. At 10K the dense channel is dominated by SQLite page
  reads, so the plain-search gain is smaller than the rerank and cognitive
  retrieval gains.
- The desktop stops its supervised MCP server on a clean exit. A crash or a
  forced kill of the desktop can still leave the child process running until
  it exits on its own.
- The vault recovery view can retry but cannot repair a corrupt vault, unlock
  with a recovery key or change configuration; those remain CLI-first.
- First-run guidance is a card on the Home page, not a multi-step wizard.
- Discard protection covers the memory add and edit dialogs; other forms keep
  their existing confirmation behavior.
- Contrast was checked by computing WCAG ratios from the theme tokens, not by
  an automated accessibility audit; screen-reader behavior is still unaudited
  with NVDA or Narrator.

## Update checking (0.4.2)

- Retries and the cache make a flaky connection less painful; they cannot make
  an unreachable network work. On the development machine both api.github.com
  and github.com timed out during this release, so no live success is claimed.
- Cached release metadata can be up to 30 days old; anything older than 24
  hours is labelled stale.
- The stable channel's latest.json fallback only knows the newest stable
  release and cannot serve beta releases.
- Proxy support reads environment variables; Windows system (WinINET) proxy
  settings are not read.
- The update cache is per-user application data (`update-cache.json`), not part
  of the vault, and is not backed up with it.

## Notifications Hub (0.4.3-0.4.4)

- Notifications need an open, writable vault. A vault that fails to open is
  reported by the recovery screen, not by a notification.
- Toast preferences live in desktop `localStorage`, not in the vault; they do
  not follow the user to another machine. This is intentional (they are UI
  interruption settings, not vault content).
- The desktop refreshes the inbox from the vault revision watcher (up to one
  interval) or the in-process event. Other processes' new notifications appear
  within that interval, not instantly.
- Grouping is per deduplication key. A grouped entry keeps the latest message
  and the strongest severity; it does not keep every historical message.
- Retention deletes only dismissed or resolved entries after the window. An
  unresolved critical entry stays until a person acts on it.
- Model download, backup and restore are CLI operations; the desktop displays
  their notifications but has no buttons to start them.
- Critical carry across a restore only applies to `khem restore`, not to a
  manual replacement of the database file.
- The inbox is paged with "Load more" (50 per request) rather than virtualized;
  scroll performance on very long histories relies on that paging.
- Toasts are one-shot UI: a toast closed by the user is not shown again for the
  same notification version, but the entry stays in the inbox.

## Model discovery and downloads (0.4.5)

- Recommendations need network access to Hugging Face; when it is unreachable
  the dialog shows the error instead of a list.
- Compatibility is metadata-based. A model can still fail to load (for example
  an unsupported architecture), and that is reported at load time.
- Only the smallest GGUF file of a repository is offered by default.
- Gated repositories require the user's own accepted access on Hugging Face.
- Downloads can be paused (the partial file is kept and resumed) or cancelled
  (the partial file is removed). A resume is only possible while the server
  supports range requests; otherwise the file restarts from zero.
- Display adapters and VRAM are detected on Windows, but this build is CPU-only
  (no CUDA/Vulkan/Metal), so no GPU acceleration is claimed or recommended.
- The Hugging Face identity is per installation in the OS credential store, not
  part of the vault, and does not follow a backup.
- The user-owned token flow is covered by automated tests and token-isolation
  checks, not by a real Hugging Face account: this repository's tests never use
  private credentials.

## Model runtime, generation and hardware (0.4.6-0.4.7)

- GPU acceleration is not available in the shipped build: llama.cpp is compiled
  CPU-only. A detected NVIDIA/AMD/Intel adapter is hardware information, not a
  promise that inference uses it. A CUDA toolkit was present on the primary
  machine, but a CUDA build failed during CMake compiler detection
  (`cudafe++` crashed with the Visual Studio 2026 host toolchain). No GPU
  inference has been verified.
- Models stay memory-mapped for the process lifetime. A four-entry shared cache
  avoids reloading when alternating between embedding and generation models,
  but further distinct models accumulate mappings until exit. A loaded model
  file cannot be replaced or deleted on Windows until the process exits.
- There is no explicit unload command: runtime state is per process. Stopping
  the process (or the desktop app) releases it.
- Runtime verification is structural (dimensions and finite values for
  embeddings; tokens actually produced for generation), not a quality
  benchmark.
- Generation compatibility is runtime-proven per file, but output quality is
  not judged automatically, and encoder-only detection relies on llama.cpp's
  architecture names for the BERT family.
- Generation cancellation is cooperative: it stops between tokens, not inside
  one llama.cpp decode call.
- KV-cache reuse across generation requests is not implemented; each request
  creates a fresh context (safe isolation, slightly higher per-request cost).
- Concurrent generation requests are possible in the library, but the desktop
  allows one at a time and each request allocates its own KV cache.
- Stability evidence is bounded, not a multi-hour soak: the mixed
  embedding/generation soak ran 20 rounds (about 3 seconds) with memory growth
  of a few MiB, and the embedding soak ran 60 load/embed/drop cycles with
  0.4 MiB growth. Long-running sessions were not exercised for hours.
- Context-window memory overhead is not precisely estimated: the memory figure
  is file size times a labelled factor.
- Download pause/resume was verified against a local range-capable HTTP stub,
  not against Hugging Face itself (its network is intermittent here).
- Physical power-loss and kernel-crash tests were not performed.
- The desktop generation panel is covered by component tests, not by a
  screenshot-based manual click-through of a packaged installer.
- MCP exposes no model or generation tools; agents cannot generate text or
  download models through MCP.

## Local AI memory workflows (0.4.8)

- Output quality depends on the installed model. Small instruct models can
  return invalid JSON or repeat their input. The summary echo guard rejects a
  repeated prompt, and enrichment/extraction report a parse error instead of
  inventing a result.
- Only the local GGUF runtime is supported for local workflows. There is no
  local reranking model, so no reranker is offered or simulated.
- Each model call is independent: there is no conversational memory across
  batches or actions.
- Cancellation is cooperative between tokens and batches; one llama.cpp decode
  call cannot be interrupted.
- Retrieval diversification is a tradeoff, not a guaranteed gain: on the
  built-in corpus it removes duplicates but slightly lowers recall because the
  duplicate documents are labelled relevant. Hybrid context relevance with the
  hashing embedder is not representative of a real semantic model.
- The cross-language benchmark case still misses without a multilingual
  embedding model.
- Desktop AI commands are covered by core tests and frontend component tests;
  no manual packaged-GUI click-through was recorded for 0.4.8.

## Knowledge quality and capability evaluation (0.4.9)

- Capability levels come from eight fixed probes. `quality_evaluated` means
  every probe for that task passed; it is not a general model benchmark.
- Only the 135M SmolLM2 instruct model and nomic-embed-text were available
  locally. Larger instruct models were not tested.
- The built-in retrieval corpus labels cases, not documents, by language.
  Cross-language groups have three queries each and binary relevance, so the
  numbers are indicative, not a full multilingual benchmark.
- No multilingual GGUF embedding model is installed. The
  `multilingual-e5-small` registry entry has no download source. Cross-language
  numbers with the hashing embedder are lexical artifacts and are not semantic
  evidence. The available real embedder (nomic-embed-text-v1.5) is
  English-first and measured no cross-language gain.
- Embedding identity now includes pooling, prefixes and the token limit.
  Existing vectors from the previous identity are kept beside the new model but
  must be re-embedded; a one-time reindex is expected after upgrading.
- Quality detection is deterministic and lexical/claim-based. Paraphrased
  duplicates can be missed; the labelled synthetic evaluation reports the false
  negatives. No model-assisted quality detection is claimed.
- Quality scans are bounded (5000 memories, 200 pairs, 500 issues by default
  caps in the core detectors). Results can differ at page boundaries because
  near-duplicate pairs are computed over the full vault and then filtered.
- Dismiss/resolve decisions are stored in the additive v13 table; they never
  merge, rewrite or delete a memory. A v12 binary refuses a v13 vault, so
  rollback requires the pre-migration backup.
- Packaged desktop verification covered launch, existing-vault open, memory
  search without AI, the Knowledge Quality scan, the capability panel surface,
  and clean close/reopen through UI Automation. Theme/language switching, AI
  accept/reject, Stop, live network capture, installer/upgrade isolation,
  multi-DPI and screen-reader behavior remain unverified. The machine has no
  admin session, one monitor and no disposable Windows VM.

## Memory intelligence and quality review (0.4.10)

- AI pair comparison is optional and explicit: one issue at a time, never an
  automatic whole-vault pass. It depends on the installed model. With the 135M
  SmolLM2 instruct model the verdict can be wrong, generic or unparseable; a
  reply without evidence is capped at 0.5 confidence and the UI labels every
  result as an AI-assisted suggestion.
- `explicit_contradiction` means the deterministic evidence is strong (known
  overlapping time plus unit or scope evidence). It is not proof that both
  memories are accurate; a human still decides.
- A newer memory is never treated as correct. Disjoint-time differing claims
  are only `possible_supersession`.
- Paraphrase detection without AI is still lexical. Low-overlap paraphrases
  are missed unless the user runs the AI comparison on that pair.
- Retrieval regression floors are pinned per language group for the built-in
  corpus and the hashing embedder. Floors are corpus-specific: they detect a
  regression in this benchmark, not general retrieval quality.
- Nomic still underperforms the hashing hybrid on this small corpus (overall
  Recall@10 0.667-0.762 vs 0.857 over three runs). The corpus queries share
  exact vocabulary with the documents, which favours lexical matching; Nomic is
  English-first and did not help Thai cross-language cases. Neural scores
  varied between identical runs, so they are noisy evidence, not a regression
  signal. Ranking logic was not changed because no reproducible gain was
  measured.
- No schema change in 0.4.10; the vault stays at v13.
- Packaged 0.4.10 verification (UI Automation against the release
  `khemnora-desktop.exe`): launch, existing-vault open, memory search and
  browse without AI, Quality scan, source-record comparison, issue-type filter,
  confidence sort, related-issue filter, resolve and dismiss with in-session
  reopen, theme switch (measured mean brightness 29 dark vs 248 light),
  Thai/English switch and clean exit passed. After a restart, a dismissed
  decision was still listed and was reopened from the UI; the vault listed its
  memories again. Working set was 32-35 MB.
- AI comparison in the packaged app ran with the 135M SmolLM2 model but returned
  no JSON object, which was shown as a provider error. There was no AI proposal
  to accept or reject, and the Stop button could not be observed before that
  fast failure. Stop/cancel behavior is covered by frontend and core tests, not
  by a packaged cancellation with a real model. A larger instruction-tuned
  model is required.
- NOT TESTED in the packaged app: installer/upgrade isolation, multi-DPI,
  screen reader, live network capture and physical power loss. The machine has
  a non-admin session, one monitor and no disposable Windows VM.

## Practical knowledge workflow and AI usability (0.4.11)

- Capability levels are evidence from a small fixed probe set. A
  `quality_evaluated` task means those probes passed, not that the model is
  suitable for every prompt. The structured-output count is not a benchmark.
- The available 135M SmolLM2 instruct model still fails the knowledge-comparison
  JSON probe. Real-model verification of a successful pair comparison and of
  packaged Stop/cancel remains blocked until a larger instruction-tuned model is
  installed. Mocked/scripted provider tests are not real-model evidence.
- AI comparison stays advisory. "Use as note" only fills a decision note; it
  does not accept, merge or edit anything. No memory is written by a comparison,
  a failure or a cancellation.
- Verified quotes are attributed only when the text occurs verbatim in a
  memory. Paraphrased model evidence stays unattributed text and can be wrong.
- `--repeat` reports run-to-run spread, but it does not make neural scores
  reproducible. The corpus has 21 queries, so small differences can be
  sampling noise even when the spread looks stable.
- No schema change in 0.4.11; the vault stays at v13 and existing decisions are
  unchanged.
- Packaged 0.4.11 verification (UI Automation against the release
  `khemnora-desktop.exe`): launch, existing-vault open, search without AI,
  quality scan, issue-type filter, filter state kept across the memory handoff,
  confidence sort, related issues, decision note, resolve/reopen/dismiss,
  decision and note persistence after restart, Connections page, capability
  evaluation (structured output 0/5 JSON probes, knowledge comparison
  `task_compatible` 0/1) with task guidance, theme switch and Thai/English
  switch, clean exit. Working set was 32-37 MB.
- Real-model Stop/cancel was still not observed in the packaged app: the 135M
  SmolLM2 finished or failed before a Stop button could be invoked. Cancellation
  is covered by core and frontend tests, not by packaged real-model cancellation.
- NOT TESTED in the packaged app: installer/upgrade isolation, multi-DPI,
  screen reader, live network capture and physical power loss. The machine has
  a non-admin session, one monitor and no disposable Windows VM.

## Local AI and retrieval evaluation (0.4.12)

- Grammar-constrained JSON decoding was investigated and is **not shipped**.
  The available llama.cpp build aborts the process when a grammar sampler sees
  a token outside its grammar (including the chat template's end-of-turn token
  in the prompt). The safe path is strict validation, structural repair with an
  explicit weak marker, one corrective retry, and an honest capability report.
  Do not claim that JSON output is guaranteed.
- Structural repair only closes what the model left open and drops a trailing
  comma. It cannot recover a missing relation, fact or key, and a repaired reply
  is capped at confidence 0.5.
- The corrective retry costs a second full prompt. On a small context window
  the retry itself can exceed the context, in which case the combined error is
  reported and the hint still points at the model.
- The paraphrase corpus is hand-labelled and small (23 documents, 23 queries).
  It adds paraphrase, ambiguity and more cross-language cases, but it is not a
  large multilingual benchmark and its absolute numbers are indicative.
- The 135M SmolLM2 instruct model still returns no JSON object for pair
  comparison. A larger instruction-tuned model remains required for a useful
  real-model verdict; the retry and repair path is verified with scripted
  providers.
- The benchmark's `--show-misses` output reports ranks, not relevance grades.
  Binary relevance stays a simplification.
- No schema change in 0.4.12; the vault stays at v13.

## Knowledge intelligence and maintenance (0.4.13)

- Related-knowledge analysis is deterministic and lexical/claim-based. A
  paraphrase with no shared vocabulary, entity, tag or claim relation is still
  missed; only the explicit AI pair comparison can suggest it. Claim relations
  come from a bounded pass, so a very large vault may not expose every pair.
- A recorded supersession is a `supersedes` link plus a resolved decision. It
  does not archive, rewrite or delete either memory. There is no unlink command
  yet: reopening the issue removes the decision but not the stored link.
- The pair prompt is only sized from the context window when `context_length`
  is explicitly configured. With automatic context the provider reports no
  window and the fixed defaults apply.
- A confidence of 2-100 is read as a percentage and converted with an explicit
  evidence line. That is a heuristic for a common model habit; a model that
  really meant an out-of-range score is still shown as weak rather than trusted.
- The maintenance corpus is hand-labelled and small (29 documents, 27 queries).
  Miss reasons are computed from ranks, scripts and labels: they point at a
  likely class, not a proven root cause.
- Cross-language retrieval still needs a multilingual embedding model. Only the
  English-first nomic model is installed, so Thai/English misses are reported
  and not claimed fixed.
- No schema change in 0.4.13; the vault stays at v13.

## Knowledge graph and evidence (0.4.14)

- Multilingual retrieval is still **BLOCKED** on the environment, not on the
  code: no multilingual GGUF embedding model is installed. The existing E5
  query/passage prefixes and the benchmark already support one; install a
  multilingual E5 GGUF and point `KHEMNORA_EMBED_MODEL` at it to measure. The
  installed nomic model is English-first, so Thai/English misses are reported,
  not claimed fixed.
- Related knowledge is bounded to 1,000 active memories and a bounded claim
  pass. The report now says `bounded`, but a missing relation is not proof that
  none exists in a larger vault.
- The deterministic topic digest is a vocabulary/extract summary, not a
  fact-check. "Inferred" means terms are shared, not that the inference is true.
- Summary attribution is a vocabulary coverage check. It can mark a true
  statement unsupported when the model paraphrases heavily, and it cannot prove
  a sourced sentence true. It is a warning label, not verification.
- Memory connection paths use memory/entity links only; entity-to-entity
  relationships are not part of the path yet.
- Supersession undo is the only unlink action in the desktop UI. Other memory
  link types can only be inspected with `khem mem links`.
- The Knowledge Explorer is list-based. It is intentional for large graphs, but
  it is not the canvas view; the existing Graph page keeps the canvas.
- No graph-assisted retrieval benchmark was added in 0.4.14. The core
  graph-expansion test measures one hit without expansion versus two with it;
  that is a unit-level measurement, not a corpus-level claim.

## Knowledge validation and reliability (0.4.15)

- Multilingual E5 real-model validation remains **BLOCKED** on this machine:
  no multilingual E5 GGUF is installed. `khem embeddings capability` now reads
  the GGUF header, reports architecture/prefixes/dimensions and refuses a
  generation model before llama.cpp loads it. The Thai/English benchmark and an
  ignored real-inference test are ready; neither is claimed as an E5 result.
- Summary attribution is still a lexical coverage check. It now works per
  claim, down-weights generic vocabulary, flags combined, conflicting and
  outdated sources, and keeps excerpts, but it cannot verify truth and cannot
  match a Thai/English paraphrase that shares no vocabulary.
- Related knowledge keeps the 1,000-memory scan bound. Reports now include
  `available`, `omitted`, `scanLimit`, `nextOffset` and a `snapshot`; a changed
  snapshot restarts paging instead of appending a shifted page. Results beyond
  the bound are still not searched.
- Memory connection paths now traverse memory-entity links, entity
  relationships and memory links. Only the deterministic shortest path is
  returned; there is no k-shortest-path list.
- The packaged desktop checks driven by Windows UI Automation cover the
  scenarios listed in the 0.4.15 changelog. Native file dialogs and OS-level
  prompts are outside what the automation can address.
- `SmolLM2-135M-Instruct-Q4_K_M` is not suitable for structured output. Its
  measured capability results are reported as evidence, never as a pass.

## Entity-aware retrieval and claim lifecycle (0.4.16)

- The entity/alias retrieval channel scans at most 10,000 live entities and
  20,000 alias rows per search, then at most 32 matched entities. A match beyond
  those bounds is not used; this is a bounded guarantee, not a claim that every
  alias in an arbitrarily large vault participates.
- Entity matching is string containment: ASCII terms respect word boundaries,
  while Thai/CJK terms match as substrings because those scripts have no
  spaces. It does not transliterate, stem or translate, so a Thai alias and an
  English name only connect when both are recorded on the entity.
- The entity channel is fused with a lower weight than a direct lexical or
  dense match. It can still promote a weakly related memory when many query
  terms name entities; the hit explanation shows exactly which entities
  matched.
- `claim undo-supersede` restores the earlier claim row and marks the recorded
  relation rejected. The closed interval that was undone remains in the audit
  log, not in the claim row; this is a reversible review action, not a
  bitemporal rewind that recreates the old transaction interval.
- Undo is refused while the replacement claim is no longer current. Undo the
  later correction first. After undoing several corrections more than one claim
  can be asserted, which is intentional: the user still believes each of them
  until they retract one.
- `claim explain` classifies one pair with stored validity, units, scope and
  polarity. It explains why the pair looks contradictory or temporally
  distinct; it does not verify which claim is true.
- The portable export/import format covers memories, tags, sources and their
  documents, revision snapshots, entity links and memory links. It does not
  carry claims, consolidation history, cognitive/working state or the audit
  chain; use a vault backup for a complete copy. Import is additive and bounded
  to 100,000 memories and 64 MB, and it re-embeds/reindexes the imported rows.
- The `chrono` unmaintained-crate warning (RUSTSEC-2026-0543) was resolved in
  0.4.19 by migrating RFC 3339 parsing/formatting and timestamps to `jiff`.
  `cargo audit` now reports no warning. RUSTSEC-2026-0459 was resolved by upgrading to `rusqlite 0.44` /
  `libsqlite3-sys 0.41`; KHEMNORA's runtime SQLite remains the
  `sqlite3mc-src 2.8.0` amalgamation (SQLite 3.54.1) compiled by
  `khemnora-sqlite`, and a runtime test pins the linked version above the
  3.54.0 CVE fix.
- Multilingual E5 model validation is **BLOCKED** on this machine: no
  multilingual E5 GGUF is installed. Capability detection, prefixes and the
  Thai/English benchmark fixture exist, but no cross-language E5 quality number
  is claimed. Hashing and nomic embeddings are not substitutes for that test.
  `scripts/validate-multilingual.ps1` reports the block and runs the real test
  only when a model is provided. See [`MULTILINGUAL.md`](MULTILINGUAL.md).
- The derived FTS index and queries are NFKC-normalized. Existing vaults
  indexed before 0.4.19 should run `khem index --rebuild` once; authoritative
  memories are unaffected.

## Read-only knowledge engine and external sources (0.5.0)

- The engine is intentionally read-only: it cannot edit indexed source files,
  promote hits automatically, or act as a second writable memory vault.
  Promotion into primary memory is an explicit caller action and copies source
  provenance into metadata.
- Symbol and design-token extraction is lexical/regular-expression based, not
  AST or tree-sitter based. It does not evaluate repository code, parsers or
  build scripts, and it will miss dynamically generated or unusually formatted
  definitions.
- Semantic ranking uses the deterministic 256-dimension hashed embedder, not a
  trained multilingual model. No cross-language semantic quality is claimed
  for external knowledge; lexical, vector and exact-symbol channels are fused
  with RRF and always label their channels.
- Images, binaries, unsupported file types and secret-like files are excluded
  from snapshots (`binary image excluded` and related skip reasons). A source
  containing those formats is only partially indexed.
- Git operations run non-interactively with bounded logs and timeouts and never
  prompt. Private repositories succeed only when the host Git configuration or
  SSH agent already provides access.
- Mutation commands use an advisory lock file under
  `<vault>/knowledge-engine/.engine.lock`; vault storage on filesystems with
  unreliable advisory locking (some network shares) is unsupported.
- The generation-bound query cache is in-memory per engine instance. CLI, MCP
  and Tauri commands construct an engine per operation, so repeated-query cache
  hits apply to a long-lived engine instance, not across separate processes.
- Benchmark numbers in
  `docs/release-evidence/knowledge-engine-benchmark.json` are a synthetic
  local Windows x86_64 release-profile fixture (240 files), not a guarantee
  for arbitrary repositories or machines.

## v0.5.1 development limitations

- AST extraction is syntax-level only (no semantic type resolution or
  cross-file symbol binding); parser registry coverage is Rust,
  TypeScript/TSX, JavaScript/JSX and Python. Other languages and parser
  failures use lexical fallback.
- No local GGUF embedding model is installed in the test environment; the
  local_model provider path is verified for configuration, missing-model
  fallback and compile-time support, while real-model semantic quality is NOT
  TESTED. Hashed vectors remain the explicit default fallback.
- Retrieval evaluation uses one small synthetic curated dataset; metrics are
  not a claim about arbitrary real repositories. The negative nonsense query
  currently returns results (negative_accuracy = 0.0), recorded honestly.
- The shared query cache is in-process only and bounded at 256 entries.
- v0.5.0 snapshots (schema/extraction version 1) require a source rebuild for
  the version 2 extraction schema; the primary vault schema remains v13.
- Windows MSI/Authenticode/updater lifecycle and Linux VM tests remain blocked
  or environment-dependent as recorded in the v0.5.0 pre-release report.
