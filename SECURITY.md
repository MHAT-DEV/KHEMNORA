# KHEMNORA Security Review

Phase 9 security review of the Rust core, CLI, MCP server and desktop backend.
A control is listed only when the code enforces it. Residual risks are listed
with the same prominence as fixes.

## Threat model

### Assets

- **Vault knowledge** - memories, documents, entities, relationships,
  revisions, evidence, indexes and audit history.
- **Vault keys** - the root secret, its master and recovery wraps, and the
  derived database and audit keys.
- **MCP credentials** - per-client bearer tokens and their capability grants.
- **API credentials** - the optional AI provider key in `KHEMNORA_API_KEY`.
- **Agent instructions** - the MCP tool catalogue, the Agent Skill and any
  context or handoff package handed to another agent.

### Adversaries and failure sources

| Source | Capability |
| --- | --- |
| Malicious stored content | A memory, document, tag or note contains instructions aimed at an AI model (prompt injection). |
| Untrusted MCP client or CLI caller | Sends malformed JSON-RPC, hostile search strings, oversized or wrong-typed arguments, or attempts operations outside its grants. |
| Another local process | Reads vault files, environment or process memory when the OS user session is compromised. |
| Offline file thief | Copies the database, WAL or a backup without the key material. |
| Local user error | Accidental permanent delete, backup overwrite, vault path typo, lost recovery key. |
| Network AI provider | Returns malformed or hostile responses, or echoes the credential in an error body. |
| Supply chain | A dependency or native library is compromised or has an unpatched flaw. |

### Trust boundaries

- **MCP clients are untrusted even on the same machine.** Each client has an
  independent principal, token and capability set. Running as the same OS user
  is not authentication.
- **The local OS user is trusted for the CLI and desktop**, but not for bypassing
  explicit confirmation of destructive actions.
- **Stored content is untrusted data.** It is returned as data (JSON text,
  rendered Markdown) and never executed, evaluated or used as a path.
- **Provider output is untrusted.** It is parsed, validated and returned as a
  proposal that the caller must persist explicitly.
- **The vault directory is the storage boundary.** Paths are `vault_dir` plus a
  fixed file name; user-supplied paths are used only because the user asked for
  them, after validation.

## Findings

| ID | Severity | Status | Finding |
| --- | --- | --- | --- |
| K-01 | High | Fixed | Provider `Debug` printed the API key. It now prints `<redacted>` or `None`. |
| K-02 | Medium | Fixed | Provider error text could echo the key. It is now scrubbed in HTTP and transport errors. |
| K-03 | Medium | Fixed | AI prompts embedded stored text without data framing. Untrusted text is now delimited and escaped, with an explicit data-only system instruction. |
| K-04 | Low | Fixed | `verify_backup` opened read-write. It now opens read-only. |
| K-05 | Low | Fixed | `Config::save` could truncate on crash. It now writes a temp file and renames. |
| K-06 | Medium | Fixed | The desktop delete command lacked a backend confirmation flag. It now requires `confirm: true`. |
| K-07 | Low | Accepted | `CompletionRequest` `Debug` includes prompt text, which may contain vault content. No production code logs it. |
| K-08 | Low | Accepted | MCP input lines have no size cap: a local denial of service at most. |
| K-09 | Low | Fixed | Document/relationship writes and their audit entries were separate transactions. Both are transactional now. |
| K-10 | Info | Accepted | The AI API key is plaintext in the environment and process memory. It is never stored in the vault. |
| K-11 | Low | Reduced | Backups of an encrypted vault are encrypted; a plaintext pre-encryption backup is created only during explicit migration and is documented. |
| K-12 | Medium | Fixed | The MCP server had no authentication. `khem mcp` now requires a per-client token; `KHEMNORA_MCP_LEGACY_ALLOW_ALL=1` is an explicit legacy opt-in. |
| K-13 | Medium | Fixed | The audit log was append-only by convention only. It is now a SHA-256 hash chain with HMAC-protected checkpoints; detection limits are documented below. |
| K-14 | Medium | Fixed | MCP capabilities defaulted to allow-all. Authenticated sessions are deny-by-default per client, with a server-side ceiling. |
| K-15 | Medium | Fixed with limits | The vault was plaintext at rest. New vaults are SQLCipher-compatible encrypted; existing vaults migrate explicitly. |
| K-16 | Medium | Accepted | MCP tokens are bearer credentials: a stolen token can be replayed until expiry or revocation. Rotation and revocation are immediate for new operations. |
| K-17 | Low | Accepted | `KHEMNORA_MCP_TOKEN` is visible to same-user processes that can read the environment or process memory. A protected token file is supported. |
| K-18 | Low | Accepted | Audit checkpoint MACs derive from the vault root. An attacker who has the vault key can forge checkpoints as well as rewrite the chain. |
| K-19 | Info | Accepted | The SQLite3 Multiple Ciphers C implementation has not been independently audited by KHEMNORA. It is upstream-maintained third-party code. |
| K-20 | Low | Accepted | The pre-encryption plaintext backup and preserved plaintext vault remain until the user deletes them. |
| K-21 | Info | Accepted | Truncation of the audit tail is detectable only up to the last signed checkpoint; a privileged attacker who controls every checkpoint and backup can rewrite history. |
| K-22 | Low | Accepted | An unlocked process holds keys and decrypted pages in memory; pagefile, hibernation and crash dumps are outside the app's control. |
| K-23 | Low | Accepted | An ANN rebuild holds one immediate write transaction while training and assigning. It delays other writers but cannot corrupt data; it is an explicit local or admin-gated operation. |
| K-24 | Info | Accepted | ANN centroids and assignments are derived from embeddings and live in the same (encrypted) vault. On an unencrypted vault they add no plaintext class that embeddings did not already expose. |
| K-25 | Medium | Fixed | Desktop first launch silently created a plaintext vault. Startup now inspects the vault directory and shows setup instead: encrypted creation is primary, plaintext creation needs explicit confirmation, legacy plaintext is opened only explicitly, and conversion keeps a verified backup and the original. `open_session` refuses to create a database. |
| K-26 | Medium | Fixed | The pre-publication updater gate verified the artifact signature but not the application version bound into its trusted comment, so `latest.json` could announce a different version than the signed artifact. The gate now requires a matching `version:` and rejects signatures without one. |
| K-27 | Info | Fixed | `chrono` became unmaintained (RUSTSEC-2026-0543). RFC 3339 timestamp handling migrated to `jiff` with format-compatibility tests; `cargo audit` reports no remaining warning. |
| K-28 | Medium | Blocked | Windows installer and executable Authenticode is not production-signed: no publicly trusted certificate exists here and no timestamp authority is reachable. The release workflow now fails closed unless signing is configured, or an explicit unsigned non-production flag is set. |
| K-29 | Low | Fixed | The in-app updater validated the manifest origin but not the downloaded package origin, and did not explicitly reject a downgrade or a manifest built for another running version. It now requires the package URL to be HTTPS on the KHEMNORA GitHub release channel and requires the offered version to be newer than the running one (0.4.20). Signature verification was already enforced. |

## Controls implemented

### Encryption at rest

- SQLCipher-compatible encrypted SQLite (SQLite3 Multiple Ciphers), AES-256-CBC
  with HMAC-SHA512 under SQLCipher 4 settings, raw 32-byte keys.
- Database, WAL, FTS, indexes, revisions and audit rows are encrypted;
  temporary storage is memory-only.
- Root secret wrapped by a master key (Windows Credential Manager) and a
  user-held recovery key using AES-256-GCM with per-wrap nonces and AAD.
- Database and audit keys are domain-separated HMAC derivations.
- New vaults are encrypted by default. Plaintext vaults keep working until
  `khem vault encrypt` is run.
- First launch never creates a vault automatically. The desktop offers
  encrypted creation first, requires explicit confirmation for plaintext, and
  never converts or replaces an existing vault without consent.
- Vault state (encrypted, legacy plaintext, uninitialized, interrupted,
  needs recovery) is derived from files on disk, not from a UI flag.
- Keyed open of a plaintext file and keyless open of an encrypted file are both
  refused.
- Backups of encrypted vaults are encrypted and verified with the key.

### MCP identity and authorization

- Client tokens are 256-bit random secrets; only SHA-256 hashes are stored.
  Token comparison is constant-time.
- Token format carries the client id; the principal is always derived from the
  stored record, never from caller-supplied identity fields.
- Token entropy is 256 bits and comparison is constant-time. `AuthLimiter`
  provides in-process lockout for transports that allow repeated attempts;
  stdio authenticates once per process and exits on failure, so there is no
  retry loop to throttle there.
- Capabilities: `read`, `search`, `create`, `update`, `delete`, `admin`,
  enforced per tool before execution.
- Server policy is a ceiling over client grants.
- Revocation, expiry, token rotation and capability changes are re-read on
  every operation, so they apply to open sessions.
- Denials and every tool call are appended to the audit chain with client,
  session and task attribution.
- `khem mcp` refuses to start without a token unless the legacy opt-in is set.
- No remote transport exists; stdio is the only MCP transport. If a remote
  transport is added, it must enforce transport security and the same token
  boundary - an unauthenticated remote endpoint is not permitted.

### ANN retrieval

- The ANN index is derived data in the vault database, so it inherits vault
  encryption, locking, backup and restore.
- ANN candidate SQL applies the same metadata-filter predicate (archived, kind,
  verification, tag, entity, temporal window) as every other channel. It cannot
  widen visibility, and MCP capability checks still run before the tool.
- ANN only proposes candidates; the dense score is exact cosine over the union.
- Missing, stale, model-incompatible, corrupt or failing ANN falls back to the
  exact scan. No ANN error fails a search.
- `nlist` is capped at 256, `nprobe` by `nlist`, the candidate pool by 5000, and
  probe vectors are held in memory-only temporary tables.
- Diagnostics expose counts and timings, never memory content or vector values.
- Tests cover missing, stale, corrupt and model-mismatched indexes, filter
  safety, encrypted use, update/delete consistency and failed rebuilds.

### Audit integrity

- Every audit row carries a schema version, event id, previous hash and entry
  hash over a canonical JSON encoding (sorted object keys, fixed field order).
- The chain head is stored in a singleton table advanced in the same write
  transaction; an optimistic compare-and-set prevents forks.
- Verification checks sequence continuity, previous-hash linkage, recomputed
  hashes, the chain head, and `sqlite_sequence` truncation heuristics.
- HMAC-SHA256 checkpoints are stored in the database and in an external
  `audit.checkpoint` file. The external copy detects covered truncation and
  checkpoint forgery, and the signed prefix is enforced at its recorded length
  even when later rows exist.
- Checkpoints are written only by an explicit, pre-verified
  `khem audit --checkpoint`; ordinary commands never re-sign a chain.
- Export is canonical JSON Lines for independent archival.

### Credentials

- The AI key is read only from `KHEMNORA_API_KEY`; `AiConfig` has no key field.
- Provider `Debug` redacts it and error messages scrub it.
- Vault and MCP secrets never appear in `config.toml`, the database (except as
  hashes or wrapped ciphertext), logs or command arguments.
- Secrets zeroize on drop where the type supports it.

### Prompt injection and provenance

- Stored text is data, delimited in AI prompts and never interpreted by
  KHEMNORA itself.
- MCP results are JSON text content; errors are marked `isError`.
- AI-written memories are marked `ai_generated`, and AI output is persisted
  only on an explicit confirmed step.
- Model output is validated: known ids, clamped confidence, checked enums and
  JSON shape.

### Paths and filesystem

- Vault, database and config paths are `vault_dir` plus a fixed file name.
- Documents are read by id; `origin` is never opened.
- `validate_relative_path` and `resolve_within` reject absolute paths,
  drive/UNC prefixes, traversal, NUL bytes and symlink escapes.
- Config writes are atomic.
- Recovery metadata is separate from the vault; snapshot entries are relative,
  confined and hash-verified, and reparse points are refused.

### Destructive operations

- MCP `memory_delete` and desktop delete require `confirm: true`; CLI deletes
  require `--yes`.
- Merge archives instead of deleting; archive/restore keeps revisions.
- Permanent deletes are audited.
- Supersession keeps the old record as history.
- Decay never deletes; `apply_decay` archives only explicitly listed ids.
- Phase 11 consolidation is proposal-first: preview, approve, apply. Source
  memories are archived, never deleted, and a reversal refuses to overwrite
  later changes.
- Entity merges keep the source entity as a redirect; they never delete it.
- `vault decrypt` and `restore` require explicit `--yes` and preserve the
  replaced data.

### Data integrity

- SQLite foreign keys on, WAL, `synchronous=NORMAL`, 5 s busy timeout.
- Write transactions use `BEGIN IMMEDIATE`, so concurrent writers serialize
  instead of forking the audit chain.
- Migrations are forward-only, transactional and gated by `quick_check` and
  `foreign_key_check`; gaps and newer schemas are refused.
- Phase 11 claims are bitemporal and append-only in meaning: a correction
  closes transaction time and inserts a replacement; valid time is never
  rewritten.
- Knowledge jobs are bounded by batch size and maximum batches, and record a
  resumable cursor plus failure text.
- Backups are written to a hidden temp file, verified, fsynced and published
  without overwriting.
- Restore preserves the previous vault and rolls back on failure.
- All SQL uses bound parameters.

### Input validation

- JSON-RPC: `-32700` parse, `-32600` request, `-32602` params, `-32601` method.
- Page size clamped to `1..=100`, graph depth to 8, FTS input to 16 quoted
  alphanumeric tokens.
- Candidate pools and graph traversal are capped.

## Audit threat model

The chain plus checkpoint detects:

- modification of any audit row covered by the chain;
- deletion or reordering of rows in the middle of the chain;
- tail truncation up to the last checkpoint;
- replacement of the chain head;
- checkpoint modification (HMAC).

It does not detect:

- an attacker with the vault key who rewrites the whole chain and re-signs the
  checkpoint;
- truncation after the last checkpoint if the attacker also removes or edits
  the checkpoint and the external file has no protected copy;
- deletion of the entire vault.

The external checkpoint file is the independent witness; it should be copied
to a separately protected location if protection against local tampering of
both files is required.

## Network exposure

- No listening sockets and no telemetry in product code.
- The only outbound request is the opt-in AI provider call to the configured
  `base_url`, bounded by a 120 s timeout.

## Known limitations

- Encryption, MCP authentication and audit protection do not defend against a
  compromised OS session or malware running as the user.
- Neural embeddings are optional and require an installed compatible GGUF
  model; multilingual E5 quality is not validated here. v0.5.0 is explicitly
  scoped to lexical multilingual retrieval plus English-first neural
  embeddings (`docs/MULTILINGUAL.md`), so UI translation is not evidence of
  multilingual semantic capability. The ANN index is IVF-Flat and has not yet
  beaten the bounded exact path at the measured sizes; retrieval quality and
  latency limits are documented in `KNOWN_LIMITATIONS.md` and `PHASE10.md`.
- Windows installers and executables are not production-Authenticode-signed in
  this environment. Only a self-signed development certificate exists, and no
  timestamp authority was reachable. Fresh-install/uninstall/upgrade,
  interrupted-MSI and in-app updater runtime testing are also blocked without
  a disposable Windows environment. A self-signed development signature is
  never counted as production trust.
- Prompt-injection defense reduces risk; it cannot prove a model will never be
  swayed by hostile data.
- The heuristic tokenizer is an estimate.
- Update recovery metadata is hash-verified but not cryptographically
  authenticated against a same-user attacker.

## Verification

- `cargo test --workspace`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo fmt --all -- --check`
- `cargo test -p khemnora-sqlite`
- `cargo test -p khemnora-core --test encryption --test auth --test audit`
- `cargo test -p khemnora-cli --test security`
- `cd apps/desktop; npm test; npm run build`
- `./scripts/installer/updater-lifecycle.ps1 -TrustOnly`
- `./scripts/release/check-readiness.ps1 -Mode Development`

Results for this tree are recorded in `docs/PHASE9.md` and
`docs/V050_READINESS.md`.
