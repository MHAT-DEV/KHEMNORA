# KHEMNORA 0.2.1 Release Notes

**Release date:** 2026-12-21
**Platforms:** Windows x64 (desktop + CLI)
**Vault schema:** 8 (additive migration from schema 7)

0.2.1 is a desktop and knowledge-workflow release. Existing 0.2.0 tags and
release artifacts are unchanged.

## Highlights

### Desktop Integrations

A new Integrations area brings three coherent tabs into the desktop app:

- **MCP** - server status and tool catalogue, a supervised local stdio session
  with bounded redacted logs, named clients with least-privilege presets,
  one-time credential display, capability editing, rotation and revocation.
- **CLI** - discovery across override, managed, bundled, PATH and development
  locations, version probing, managed install, reversible user PATH
  integration, duplicate detection and verification from a fresh shell.
- **System health** - live vault, encryption, integrity, FTS/vector coverage,
  retrieval smoke test, ANN state and fallback, backups, audit verification,
  MCP checks and CLI/PATH state.

Generated MCP client configuration is built from the real CLI path and the
stdio transport. Tokens are shown once and are never persisted by the backend
or the frontend.

### Knowledge workflow and organization

- Goal-based navigation: Home, Knowledge, Search, Connections, Activity and
  Settings.
- Organization domain with schema v8: hierarchical spaces and collections,
  many-to-many memberships with one primary location, archive/delete/move
  semantics, tag maintenance and saved views.
- Memory detail shows memberships and supports collection changes.
- Project context uses the same tag or entity scope as the project memory
  list.
- Connections shows relationship provenance and supports confirmed removal.
- Optional `expectedRevision` on memory updates rejects stale edits instead of
  overwriting a newer revision.
- A cross-process revision token lets open views reconcile changes made by the
  CLI, MCP clients, indexing or maintenance without manual refresh.

### Desktop reliability and accessibility

- Window geometry persistence with monitor-intersection validation.
- Windows 11 Snap Layout hit testing (`HTMAXBUTTON`) and native window
  controls.
- Shared Menu, ContextMenu, Tooltip, Popover, Dialog, Toast and SidePanel
  components with focus management, keyboard navigation, reduced motion and
  forced-colors support.
- Restart safety: unsaved editors and pending vault writes block a restart
  unless the user explicitly chooses otherwise; the native restart path holds
  the vault lock and accepts a single restart claim.

### Security and data safety

- The desktop webview runs under a restrictive Content-Security-Policy:
  application scripts only, IPC-only connections, and no objects or frames.
- The desktop keeps an unlocked vault handle so encrypted audit chains can be
  verified without exposing key material to the webview.
- MCP authorization stays deny-by-default per client with a server-side
  ceiling; revocation and rotation apply immediately.
- Vault migration remains transactional and refuses newer schemas.
- Audit verification, backup/restore preservation and recovery are unchanged
  in their guarantees.

### Windows installation

- Per-user NSIS is the supported end-user installation
  (`installMode: currentUser`).
- The MSI is for managed per-machine deployment and refuses to install while
  an NSIS installation exists for the installing user.
- The MSI UpgradeCode is pinned. Installer downgrades are disabled in both MSI
  and NSIS.
- CLI PATH integration is exact-path based, reversible and preserves unrelated
  entries. It is a Settings action, not an installer action.
- Uninstalling does not remove the vault. Scope changes are an explicit,
  user-guided migration.

See `INSTALLATION_AND_UPGRADE.md` for the full procedure.

## Installation

### Windows installer (recommended)

1. Download `KHEMNORA_0.2.1_x64-setup.exe` and verify it against
   `SHA256SUMS.txt`.
2. Run it. It installs for the current user and does not require elevation.
3. Windows SmartScreen may warn: the installer is signed with a
   **self-signed development certificate**, not a publicly trusted identity.
   Choose **More info** then **Run anyway** only after the hash matches.
4. Launch KHEMNORA from the Start Menu.

### Windows MSI (managed deployment)

Use `KHEMNORA_0.2.1_x64_en-US.msi` only on a machine with no KHEMNORA NSIS
installation, and only with administrator rights. The MSI installs per machine
into `%ProgramFiles%\KHEMNORA`.

### Portable CLI

`khem.exe` is a standalone CLI. Put it on `PATH` or call it directly:
`khem --help`.

### Manual update

The signed updater manifest (`latest.json`) is included, but the app-level
updater flow has not been exercised end to end. If the in-app update is not
offered or fails, install the new NSIS package over the existing installation.
The vault is preserved. Uninstalling the application never deletes the vault.

## Compatibility and upgrade

- Upgrading from 0.2.0 migrates the vault from schema 7 to 8 on first open. The
  migration is additive and transactional.
- Older binaries refuse a newer vault instead of opening it partially.
- Back up the vault before upgrading: `khem backup --to <path>`.
- Downgrades after migration are not supported. Restore a pre-upgrade backup if
  necessary.
- Installer scope does not change automatically. Do not install MSI and NSIS
  side by side.

## Verification summary

| Gate | Result |
| --- | --- |
| Rust workspace (`cargo test --workspace`) | PASS |
| Frontend | PASS - 131 tests in 30 files |
| TypeScript | PASS |
| Production frontend build | PASS |
| Desktop release build | PASS |
| Installer install / launch / reinstall | PASS on the primary machine |
| Vault survives uninstall | PASS - 7 memories, 12 tags, 7 revisions, 110 audit entries unchanged |
| CLI vault open, search, create, update, delete | PASS |
| MCP initialize, tool catalogue (22 tools), authorized call, capability denial, revocation | PASS |
| Backup and in-place restore with preserved previous vault | PASS |
| MSI/NSIS coexistence guards | PASS in an earlier qualification run; code unchanged |
| Rollback rehearsal | PASS in an earlier qualification run |
| Authenticode | Signed by `CN=KHEMNORA`; chain untrusted; no timestamp |
| Linux CLI build | NOT RUN in this release |

## Known limitations

- **Windows trust:** the installers and executables are signed with a
  self-signed development certificate (`CN=KHEMNORA`). The chain is not
  publicly trusted and SmartScreen may still warn. This is not a public
  code-signing identity.
- **No timestamp:** the signatures are untimestamped because no timestamp
  authority was reachable. They remain valid only while the certificate is
  valid (until 2029-12-21).
- **Updater:** `latest.json` and updater `.sig` files were generated from the
  published key, but the signed in-app update flow was not exercised end to
  end. Use the manual NSIS update path if necessary.
- **Installer matrix:** MSI/NSIS runtime upgrade, downgrade, cross-user and
  reboot-recovery paths are not fully qualified. Coexistence refusal in both
  directions was tested.
- **Accessibility:** screen-reader, high-contrast run, 200% text, touch and
  non-100% DPI / multi-monitor variants were not tested by hand.
- **Linux desktop** is not shipped. Linux CLI artifacts are not part of this
  release.
- ANN remains opt-in and off by default. Embeddings are lexical feature
  hashing, not neural embeddings.
- Translations are AI-generated first passes.
- MCP is stdio only and tokens are bearer credentials.

## Artifacts

| Artifact | Purpose |
| --- | --- |
| `KHEMNORA_0.2.1_x64-setup.exe` | NSIS installer, per-user (recommended) |
| `KHEMNORA_0.2.1_x64_en-US.msi` | MSI installer, per-machine |
| `khem.exe` | Portable CLI |
| `khemnora-desktop.exe` | Portable desktop application |
| `*.sig` | Updater signatures |
| `latest.json` | Signed updater manifest |
| `SHA256SUMS.txt` | SHA-256 of every published asset |
