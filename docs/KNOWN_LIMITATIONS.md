# KHEMNORA 0.1.0 - Known Limitations

Honest limits of the 0.1.0 Windows release (schema version 3), observed or
documented in this repository as of 2026-12-19.

## Retrieval and embeddings

- Embeddings are **lexical feature hashing** (`HashingEmbedder`: hashed words and
  character trigrams), not neural semantic embeddings. Paraphrases with no
  shared vocabulary may not be retrieved through the vector channel.
- There is **no ANN index**. Dense vector search scans the candidate embeddings
  in memory; latency grows with vault size.
- FTS5 uses the `unicode61` tokenizer, which is word-based. Thai (and other
  unsegmented scripts) may not match substrings through the FTS channel; the
  character-trigram vector channel is the fallback.
- Graph-enhanced search expands through entities of top hits. Entity
  resolution is exact/alias based: ambiguous matches are an error, not a guess,
  and there is no fuzzy or embedding-based name resolution.
- Contradiction detection is advisory and heuristic (explicit `contradicts`
  links plus negation/token overlap). Candidates require human review.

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
- The bundled Agent Skill is documentation for agents; it is not enforced by
  the runtime. Agent API checks (reuse, correction reasons, merge verification)
  apply to code paths that call `AgentApi`.

## Packaging and platform

- **No code signing.** Windows SmartScreen may warn on first run; choose
  "More info" then "Run anyway".
- **No auto-update mechanism.** Upgrade by replacing the executable; migrations
  run on next open.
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
  treated as untrusted by agents.
- The API key is read from an environment variable; there is no Windows
  Credential Manager/keyring integration.
- Backups are **manual** (`khemnora backup --to ...`): no scheduling,
  retention policy or automatic verification job. There is no vault-restore
  command (`khemnora mem restore` only un-archives a memory); restore means
  copying the snapshot back as `khemnora.db` while the app is closed.
- Backups were verified while a second connection was open, but no crash/fail
  injection testing was performed during backup.
- Prompt-injection defenses are design-level (tool output is data, destructive
  operations require confirmation), not a sandbox. Running an agent with write
  access to a vault is a trust decision.

## Data model

- Documents are text-centric: there is no OCR, audio or image ingestion.
- Entity/relationship metadata is flexible JSON, but there is no schema
  validation beyond the core fields.
- Deletion is permanent for memories and documents once confirmed; only
  archival is reversible.
- Large-vault behavior is covered only by the repository's performance tests,
  not by a production-scale corpus.
