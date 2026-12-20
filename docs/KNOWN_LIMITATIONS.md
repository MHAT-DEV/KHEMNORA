# KHEMNORA 0.2.0 - Known Limitations

Honest limits of the 0.2.0 Windows release (schema version 4), observed or
documented in this repository as of 2026-12-20.

## Retrieval and embeddings

- Embeddings are **lexical feature hashing** (`HashingEmbedder`: hashed words and
  character trigrams), not neural semantic embeddings. Paraphrases with no
  shared vocabulary may not be retrieved through the vector channel. The
  `Embedder` trait is the provider seam, but no Ollama or OpenAI-compatible
  embedding provider is wired into the CLI or desktop yet.
- There is **no ANN index**. Dense vector search scans the candidate embeddings
  in memory; latency grows with vault size.
- FTS5 uses the `unicode61` tokenizer, which is word-based. Thai runs are
  bigram-expanded in the derived FTS index and in queries, so unsegmented Thai
  substrings can match without a dictionary; this is not linguistic word
  segmentation and can produce false positives. The character-trigram vector
  channel remains the fallback for single characters and mixed scripts.
- Graph-enhanced search expands through entities of top hits. Entity
  resolution is exact/alias based: ambiguous matches are an error, not a guess,
  and there is no fuzzy or embedding-based name resolution.
- Contradiction detection is advisory and heuristic (explicit `contradicts`
  links plus negation/token overlap). Candidates require human review.

## Memory intelligence

- Decay is advisory and threshold-based, not learned. Scores depend on the
  explicit `now`, half-life and reference text supplied by the caller.
- Near-duplicate detection compares bounded feature sets over at most 500
  active memories; it is O(n²) within that bound and never merges records.
- Synthesis is a structured, verbatim digest with provenance, not generated
  prose. It reports conflicts but does not resolve them.
- Supersession sets `valid_to` to the transition instant and marks the old
  record `outdated`; the content, sources and revisions remain.

## Tokens and context

- Token counts come from a **heuristic tokenizer**, not an exact model
  tokenizer. Estimates are always labelled `exact_tokens = false`; budgets are
  approximate for a specific provider.
- Context compression is sentence-aware truncation, not model summarization
  (unless the optional AI provider is configured).

## AI provider

- AI features are **optional** and require an OpenAI-compatible endpoint
  configured in `config.toml` plus `KHEMNORA_API_KEY` in the environment.
- The provider integration has **not been tested against a live commercial
  service** in this environment. Tests cover the request/response contract with
  local fakes.
- Without a provider, every deterministic command still works; AI commands
  fail with a configuration error.

## Desktop GUI

- **Translations are AI-generated first passes**, complete for all eight
  languages but not reviewed by native speakers. Wording may be unnatural in
  specialized screens. Technical identifiers, paths and user content stay
  untranslated by design.
- CJK and Thai rendering depends on the fonts installed in Windows. The CSS
  lists common Windows and Noto fallbacks, but missing glyphs are possible on
  minimal systems.
- A Windows display-language change while the app is running may require a
  restart to be picked up; theme changes are detected live.
- Native OS dialogs (installers, file pickers) use the Windows language, not
  the in-app selector.

- The GUI was verified by the production build and 16 component tests, **not by
  interactive use** in this environment. Visual polish, keyboard navigation and
  screen-reader behavior have not been manually audited.
- **No multi-vault switching in the UI.** The backend has an `open_vault`
  command and the Settings view shows the active vault, but there is no vault
  picker.
- Settings cannot edit configuration: vault path and AI provider are configured
  outside the UI (`--vault`/`KHEMNORA_VAULT`, `config.toml`). The view shows the
  active vault, schema version, AI configuration state and index maintenance
  buttons only.
- The desktop app is a thin command layer over one vault connection. Concurrent
  CLI/MCP access to the same vault is safe through SQLite WAL, but there is no
  live refresh between processes: the GUI shows what it last queried.

## MCP and integrations

- The MCP server implements protocol revision **2024-11-05** over stdio. Newer
  client revisions may negotiate differently.
- MCP is stdio only; there is no HTTP/SSE transport.
- Capability permissions are enforced per tool, but the default is **allow-all**
  for backward compatibility and there is no authentication: stdio inherits the
  launching OS user. Set `KHEMNORA_MCP_CAPABILITIES` to restrict a server.
- The bundled Agent Skill is documentation for agents; it is not enforced by
  the runtime. Agent API checks (reuse, correction reasons, merge verification)
  apply to code paths that call `AgentApi`.

## Packaging and platform

- **No code signing.** Windows SmartScreen may warn on first run; choose
  "More info" then "Run anyway".
- **Update channel is new in this build.** The previously released 0.1.0 has no
  updater, so moving from it to a newer release is a manual install. Updates
  work from the first release that contains this updater onward.
- **No auto-update verification yet.** No GitHub Actions signing secret is
  configured, the release workflow has not run, and no newer release exists to
  update from. Updater download and signature checks are tested locally
  (`updater_download.rs`, `updater_signature.rs`). Supervisor rollback is
  implemented and tested at process level, but not against a published
  release. See [`UPDATES.md`](UPDATES.md) and [`RECOVERY.md`](RECOVERY.md).
- Application recovery is CLI-first (`khem recovery app ...`). The supervisor
  can restore binaries automatically after a failed startup, but there is no
  separate branded recovery window. Per-machine MSI installations may require
  installer privileges to replace files during rollback.
- Only **Windows x64** is built and verified. ARM64 Windows, Linux and macOS are
  not validated.
- Installers use the default WebView2 bootstrapper: installing on a machine
  without the WebView2 runtime needs network access. The portable executable
  requires WebView2 to be present.
- MSI/NSIS bundling requires network access the first time (WiX/NSIS download);
  `-NoBundle` avoids it.

## Storage, backup and security

- The vault is a plain SQLite database; it is **not encrypted at rest**. Protect
  it with OS file permissions, BitLocker or similar. Stored content should be
  treated as untrusted by agents. The SQLCipher design in
  [`ENCRYPTION.md`](ENCRYPTION.md) is **not implemented**.
- The API key is read from an environment variable; there is no Windows
  Credential Manager/keyring integration.
- Backups are **manual** (`khem backup --to ...`): no scheduling, rotation or
  retention policy yet. `khem restore --from <backup> --yes` validates the
  snapshot, keeps the replaced vault as `khemnora.db.pre-restore-<timestamp>`,
  and rolls back if the restored vault cannot be migrated. Close the desktop
  app and every CLI/MCP process before restoring; restore refuses while another
  connection holds the vault.
- Backup publication is atomic and verified, and a stale temporary file from an
  interrupted backup does not block the next one. No OS-level crash or
  power-loss injection has been performed.
- Prompt-injection defenses are design-level (tool output is data, destructive
  operations require confirmation), not a sandbox. Running an agent with write
  access to a vault is a trust decision.

## Data model

- Documents are text-centric: there is no OCR, audio or image ingestion.
- Entity/relationship metadata is flexible JSON, but there is no schema
  validation beyond the core fields.
- Deletion is permanent for memories and documents once confirmed; only
  archival is reversible.
- Large-vault behavior is covered by the repository's performance tests at
  1,000, 10,000 and 100,000 memories. 1,000,000 memories is a documented
  stress-test target, not a verified run on this hardware.
