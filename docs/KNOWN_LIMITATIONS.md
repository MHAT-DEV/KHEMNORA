# KHEMNORA 0.2.0 - Known Limitations

Honest limits of the 0.2.0 release (schema version 7), observed or
documented in this repository as of 2026-12-20. The desktop application is
release-verified on Windows x64 only; Linux x64 ships the CLI.

## Encryption and keys

- New vaults are encrypted, but **existing plaintext vaults stay plaintext**
  until `khem vault encrypt --yes` is run. Migration is explicit, not automatic.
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

## Retrieval and embeddings

- Embeddings are **lexical feature hashing** (`HashingEmbedder`: hashed words and
  character trigrams), not neural semantic embeddings. Paraphrases with no
  shared vocabulary may not be retrieved through the vector channel. The
  `Embedder` trait is the provider seam, but no neural embedding provider is
  wired in.
- There is **no neural embedding model**. Dense vector search uses lexical
  feature hashing; latency grows with vault size. The ANN index is opt-in and
  off by default (see below). The Phase 9/10 harness measures the actual cost
  rather than extrapolating.
- FTS5 uses the `unicode61` tokenizer. Thai, Chinese, Japanese and Korean runs
  are bigram-expanded in the index and in queries, so substrings can match
  without a dictionary; this is not linguistic segmentation and can produce
  false positives.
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
- The GUI is verified by the production build and **30 component tests**, not
  by interactive use in this environment. Visual polish, keyboard navigation
  and screen-reader behavior have not been manually audited.
- There is **no multi-vault switching in the UI**.
- Settings cannot edit configuration; vault path and AI provider are configured
  outside the UI.
- The desktop app is a thin layer over one vault connection; there is no live
  refresh between processes.
- The desktop app needs an unlocked vault. It uses the OS credential store
  automatically; otherwise `KHEMNORA_MASTER_KEY` or `KHEMNORA_RECOVERY_KEY`
  must be set before launch. There is no in-app recovery-key prompt yet.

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

## Packaging and platform

- **No code signing.** Windows SmartScreen may warn on first run.
- **Update channel is new.** The previously released 0.1.0 has no updater, so
  moving to 0.2.0 is a manual install. Windows 0.2.0-1 Beta to 0.2.0 can update
  in place when the signed manifest is available. Linux packages (`.deb`,
  `.tar.gz`) have no Tauri updater and are updated manually. See `UPDATES.md`
  and `RECOVERY.md`.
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
  migration failure. Close every KHEMNORA process first.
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
