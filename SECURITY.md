# KHEMNORA Security Review

Phase 8 security review of the Rust core, CLI and desktop backend at the
current baseline. Findings are honest: a control is listed only when the code
actually implements it.

## Threat model

### Assets

- **Vault knowledge** - memories, documents, entities, relationships,
  revisions and evidence in the SQLite database.
- **API credentials** - the `KHEMNORA_API_KEY` environment variable used by
  the optional AI provider. It is never part of the vault or its config file.
- **Agent instructions** - the MCP tool catalogue, the agent skill and any
  context or handoff package handed to another agent.
- **Audit trail and database integrity** - the record of who changed what.

### Adversaries and failure sources

| Source | Capability |
| --- | --- |
| Malicious stored content | A memory, document, tag or note contains instructions aimed at an AI model (prompt injection). |
| Untrusted agent or client input | An MCP client or CLI caller sends malformed JSON-RPC, hostile search strings, oversized or wrong-typed arguments. |
| Local user error | Accidental permanent delete, backup overwritten, vault path typo. |
| Network AI provider | Returns malformed or hostile responses, or echoes the credential in an error body. |
| Other local processes | Read the vault files, environment or process memory if the OS user is compromised. |

### Trust boundaries

- The **local OS user** is trusted. KHEMNORA is a local-first application with
  no multi-user authorization model.
- The **vault directory** is the isolation boundary. One `Store` owns one
  database; paths are always derived as `vault_dir / fixed file name`.
- **Stored content is untrusted data.** It is returned as data (text in JSON
  fields, rendered Markdown) and never executed, evaluated or used as a path.
- **Provider output is untrusted.** It is parsed as JSON and validated
  (known ids, clamped confidence, allowed enums) before use, and every AI
  result is a proposal the caller must persist explicitly.

## Findings

| ID | Severity | Status | Finding |
| --- | --- | --- | --- |
| K-01 | High | Fixed | `OpenAICompatibleProvider` derived `Debug` and held `api_key`, so `{:?}` printed the credential. A manual `Debug` now prints `api_key: Some("<redacted>")` or `None`. |
| K-02 | Medium | Fixed | Provider HTTP error messages included a body excerpt; a provider that echoes the key (`invalid key: sk-...`) would leak it into terminals and logs. The configured key is now replaced with `<redacted>` in HTTP and transport error text. |
| K-03 | Medium | Fixed | AI prompts embedded memories and documents with no data framing, so injected text could read as instructions. Untrusted text is now wrapped in `<untrusted-data>` delimiters, delimiter text inside the content is escaped, and every system prompt states that the block is data, never instructions. |
| K-04 | Low | Fixed | `verify_backup` opened the database read-write, which could create or modify a file at a wrong path. It now opens read-only. |
| K-05 | Low | Fixed | `Config::save` wrote `config.toml` in place; a crash could truncate it. It now writes a sibling temp file and renames it into place. |
| K-06 | Medium | Fixed | The desktop `delete_memory` Tauri command permanently deletes without a backend confirmation flag, unlike MCP and CLI. The command now requires `confirm: true` (the `api.ts` wrapper defaults to `false`), and the reversible archive path stays confirmed in the UI. |
| K-07 | Low | Accepted | `CompletionRequest` derives `Debug` and contains prompt text, which may include vault content. No production code logs requests; it is a developer/test convenience. |
| K-08 | Low | Accepted | MCP string arguments and input lines have no size cap. The stdio client is a local process running as the same user, so this is a local denial-of-service at most, not a privilege boundary. |
| K-09 | Low | Fixed | `add_document` and `create_relationship` used to insert the row and the audit entry without one shared transaction. Both now run inside a transaction, so a crash cannot separate the data from its audit entry. |
| K-10 | Info | Accepted | The API key lives in an environment variable and process memory in plaintext; there is no OS keyring integration. This is the documented storage policy: environment only, never the vault. |
| K-11 | Low | Accepted | Backups are plain SQLite files and vault file permissions are OS defaults. Backups protect against loss and corruption, not against an attacker with local file access. Encryption at rest is not implemented. |
| K-12 | Low | Accepted | The MCP server has no authentication; stdio transport inherits the launching user's privileges. Authorization is the OS user boundary, now narrowed by an optional capability policy. |
| K-13 | Info | Accepted | The audit log is append-only by convention, not tamper-evident (no hash chain). A local user with database access can edit it. |
| K-14 | Medium | Mitigated | MCP tools had no per-capability authorization beyond the OS user: any client could create, update or delete. `PermissionPolicy` now gates each tool by `read`, `search`, `create`, `update`, `delete` or `admin`, and denials are audited. The default remains allow-all for compatibility, so protection requires configuring `KHEMNORA_MCP_CAPABILITIES`. |
| K-15 | Medium | Accepted | The vault is plaintext SQLite at rest. Backups share that exposure. OS disk encryption is the only mitigation; SQLCipher remains a design, not an implementation. |

## Controls implemented

**Credentials**
- The API key is read only from `KHEMNORA_API_KEY` (`provider::API_KEY_ENV`).
- `AiConfig` has no key field, so `config.toml` cannot store it.
- Provider `Debug` redacts the key; error messages scrub it.
- The desktop `AppConfig` exposes only `ai_configured` and `ai_model`.

**Prompt injection and provenance**
- Stored text is always passed as data, delimited in AI prompts, and never
  interpreted by KHEMNORA itself.
- MCP tool results are JSON text content; error text is marked `isError`.
- Memories carry `verification`, `confidence` and `importance`; AI-written
  memories are marked `ai_generated`, and AI output is only persisted on an
  explicit `--apply` / confirmed step.
- Model output is validated: ids must reference provided memories, confidence
  is clamped to `0..=1`, enums and JSON shape are checked.

**Paths and filesystem**
- Vault, database and config paths are `vault_dir` plus a fixed file name; a
  loaded `config.toml` cannot redirect the vault (the directory containing it
  is authoritative).
- Documents are read from the database by id only; `origin` is stored as text
  and never opened.
- User-supplied paths (vault, `--content-file`, backup destination) are used
  only because the local user explicitly asked for them.
- Backups refuse to overwrite an existing file and are verified with
  `PRAGMA integrity_check` plus a schema check, read-only.
- Config writes are atomic (temp file + rename).
- Update recovery state lives in `%LOCALAPPDATA%\KHEMNORA-Recovery`, separate
  from the installation and the vault. Snapshot entries are relative, confined
  to the transaction directory, rejected on traversal, and hash-verified before
  any restore. Reparse points in recovery paths are refused.
- The update supervisor never downloads or runs installers. It only observes
  the application started by the signed Tauri updater and restores the
  pre-update snapshot if startup health fails. The updater's minisign
  verification is unchanged.

**Destructive operations**
- MCP `memory_delete` and the desktop `delete_memory` command require
  `confirm: true`; CLI deletes (`doc`, `mem`, `entity`, `rel`) require `--yes`.
- Merge archives the source instead of deleting it; archive/restore keep
  revision history.
- Permanent deletes write an audit entry.
- Supersession marks the old memory `outdated`, sets `valid_to`, links
  `supersedes` and snapshots a revision; it never deletes or rewrites evidence.
- Decay is advisory. `apply_decay` archives only explicitly listed ids and
  refuses an empty list.

**MCP authorization**
- Every tool maps to one capability: retrieval to `search`; reads, context,
  graph, temporal and stats to `read`; memory creation to `create`; update,
  correct, merge and archive to `update`; permanent deletion to `delete`; index
  maintenance and audit access to `admin`.
- `PermissionPolicy` denies an ungranted capability before the tool runs, and
  the denial is written to the audit log as `security.permission_denied`.
- `KHEMNORA_MCP_CAPABILITIES` configures the policy. An empty value grants
  nothing; an unknown name is a startup error. The default without the variable
  is allow-all, preserving previous behavior.
- Vault-relative imports can use `validate_relative_path` and `resolve_within`,
  which reject absolute paths, drive/UNC prefixes, parent traversal and symlink
  escapes.

**Data integrity**
- SQLite with foreign keys `ON`, WAL journal, `synchronous=NORMAL`, 5 s busy
  timeout.
- Mutating memory operations run in transactions that also write revisions and
  audit entries; revisions snapshot every change.
- Migrations are forward-only, each applied in its own transaction and
  recorded in `schema_migrations`. A migration commits only after
  `PRAGMA quick_check` and `PRAGMA foreign_key_check` pass. A vault from a newer
  build, or one with a gap in its migration history, is refused rather than
  opened.
  Migration v4 is index-only: it adds query indexes, rewrites no row, and can
  be rolled back with `DROP INDEX` without touching authoritative data.
- Backups are written to a hidden temporary file, integrity-checked (including
  foreign keys), fsynced, then published atomically without overwriting an
  existing file. An interrupted backup leaves no partial destination.
- `khem restore` verifies the source, refuses while another connection holds
  the vault, moves the current vault intact to
  `khemnora.db.pre-restore-<timestamp>`, and rolls back to it if the restored
  database cannot be migrated.
- All SQL uses bound parameters.

**Network exposure**
- No listening sockets and no telemetry in the product code.
- The only outbound request is the opt-in AI provider call (`ureq`) to the
  configured `base_url`, made only by AI commands.
- A 120 s request timeout bounds the call.

**Input validation**
- MCP JSON-RPC: malformed JSON returns `-32700`, non-object/missing-method
  messages return `-32600`, bad params return `-32602`, unknown methods
  `-32601`; tools are looked up by exact name.
- Arguments are type-checked; page size is clamped to `1..=100`, graph depth to
  `8`, and FTS input is reduced to at most 16 quoted alphanumeric tokens.
- Candidate pools and graph traversal are capped.

## Known limitations

- No encryption at rest and no keyring (K-15). MCP has no authentication and
  its capability policy is opt-in (K-12, K-14).
- Prompt-injection defense reduces risk; it cannot prove a model will never be
  swayed by hostile data.
- The heuristic tokenizer is an estimate, not an exact token count.
- Audit entries are not tamper-evident.
- Update recovery metadata is not cryptographically authenticated. The local
  OS user is trusted; hash verification and path confinement protect against
  corruption and redirection, not against a same-user attacker.

## Verification

- `cargo test -p khemnora-core --test security`
- `cargo test -p khemnora-core --test intelligence`
- `cargo test -p khemnora-core --test scalability`
- `cargo test -p khemnora-core`
- `cargo clippy --workspace --all-targets -- -D warnings`
