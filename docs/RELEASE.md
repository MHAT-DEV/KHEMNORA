# KHEMNORA 0.1.0 - Windows Release

Release notes for the first Windows build of KHEMNORA, the local-first AI memory
and knowledge OS. Database schema version: **3**.

All artifacts and results below were produced on Windows x64
(`x86_64-pc-windows-msvc`) on 2026-12-19. Nothing in this document is projected:
each verification entry records the command that was run and what it printed.

## What ships

`dist/release/` after running `scripts/package-windows.ps1`:

| Artifact | Size | Purpose |
| --- | --- | --- |
| `khem.exe` | 6,773,760 bytes | Portable CLI |
| `khemnora-desktop.exe` | 11,897,856 bytes | Portable desktop app (Tauri) |
| `KHEMNORA_0.1.0_x64_en-US.msi` | 4,431,872 bytes | Optional MSI installer |
| `KHEMNORA_0.1.0_x64-setup.exe` | 3,177,006 bytes | Optional NSIS installer |

The CLI and desktop executable are standalone Windows binaries. The desktop
executable additionally uses the system WebView2 runtime (see requirements).

Sizes are from the recorded runs below; they vary slightly with source changes
and rebuilds.

## Requirements

- Windows 10 or Windows 11, 64-bit (x64).
- **WebView2 Runtime** for the desktop app. Windows 11 ships it. Windows 10
  usually has it via Edge; if not, install the Evergreen runtime from Microsoft.
  The installers use Tauri's default WebView2 install mode (download
  bootstrapper), so they may fetch it during installation when missing and
  network access is available. The portable executable assumes it is present.
- The CLI has no runtime dependency beyond Windows itself.

No Node.js or Rust toolchain is needed to run the release artifacts.

## Installation

### Installer (optional)

1. Run `KHEMNORA_0.1.0_x64-setup.exe` (NSIS) or
   `KHEMNORA_0.1.0_x64_en-US.msi` (MSI).
2. Follow the wizard. Windows may show a SmartScreen warning because the
   binaries are not code-signed: choose **More info** then **Run anyway**.
3. Launch KHEMNORA from the Start Menu.

### Portable

1. Copy `khem.exe` and/or `khemnora-desktop.exe` to any folder, for example
   `C:\Tools\KHEMNORA`.
2. Optionally add that folder to `PATH` so the `khem` command is available.
3. Run `khemnora-desktop.exe` for the GUI, or `khem --help` for the CLI.

### Uninstall

- Installer build: uninstall KHEMNORA from **Settings > Apps**.
- Portable build: delete the executables.
- Your vault data is never deleted by uninstalling. Remove
  `%APPDATA%\KHEMNORA` yourself if you want to delete it (back it up first).

## First run

### Desktop

Start `khemnora-desktop.exe`. On first launch the app opens the vault at
`%APPDATA%\KHEMNORA`, creates the directory, database and config file if needed,
and applies schema migrations automatically. The Dashboard shows the active
vault, schema version and statistics.

### CLI

```powershell
khem init          # create vault directory, config.toml and khemnora.db
khem stats         # confirm the vault is initialized
```

Every other CLI command also migrates an existing vault on open, but run
`khem init` first on a new machine.

## Vault location

Default: `%APPDATA%\KHEMNORA` (for example
`C:\Users\<you>\AppData\Roaming\KHEMNORA`).

```
%APPDATA%\KHEMNORA\
  config.toml     vault settings (default actor, optional AI provider)
  khemnora.db     SQLite database (WAL mode)
```

Override the location with `--vault <path>` on any CLI command, or set the
`KHEMNORA_VAULT` environment variable. The desktop app uses the same default
location; the backend exposes an `open_vault` command, but the current UI does
not switch vaults.

Back up the vault with:

```powershell
khem backup --to D:\backups\khemnora-2026-12-19.db
```

The backup is a consistent `VACUUM INTO` snapshot, is integrity-checked, is
published atomically, and never overwrites an existing file. Restore it with:

```powershell
khem restore --from D:\backups\khemnora-2026-12-19.db --yes
```

Restore verifies the backup before touching the vault, keeps the replaced vault
as `khemnora.db.pre-restore-<timestamp>`, and puts it back if the restored vault
cannot be migrated. Close the desktop app and all CLI/MCP processes first.

## CLI usage

```
khem init
khem doc add --title "notes" --content "..." --origin notes.md
khem mem add semantic "KHEMNORA stores knowledge in SQLite" --tag rust
khem mem search SQLite
khem index
khem search "Bangkok" --graph --adaptive
khem context "How does hybrid retrieval rank results?"
khem mcp                    # MCP server over stdio
khem stats
khem audit --limit 20
khem backup --to D:\backups\vault.db
khem recovery status
khem restore --from D:\backups\vault.db --yes
```

Every command accepts `--json`. See the README for the full command list.

## Desktop usage

Ten views share the same vault as the CLI and MCP server:

- Dashboard - vault status, schema version, statistics, index maintenance.
- Memory Explorer - browse, create, edit, archive and delete memories.
- Knowledge Browser - documents and their content.
- Search Explorer - hybrid retrieval with filters and evidence.
- Knowledge Graph - entities, relationships and neighborhood view.
- Timeline - memories ordered by time.
- Context Builder - budgeted context assembly.
- Project Workspace - project-scoped knowledge.
- Agent Activity - audit log of writes.
- Settings - vault paths, AI configuration state, schema version.

Writes from the desktop are attributed to the `desktop` actor and audited.

## Build from source

Prerequisites:

- Rust stable with the MSVC toolchain (Visual Studio Build Tools with the C++
  workload).
- Node.js 20+ and npm.
- WebView2 runtime for running the desktop app.

```powershell
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings

cd apps/desktop
npm install
npm test
npm run build
```

### Packaging script

`scripts/package-windows.ps1` performs the full release build:

```powershell
pwsh -File .\scripts\package-windows.ps1
pwsh -File .\scripts\package-windows.ps1 -SkipTests
pwsh -File .\scripts\package-windows.ps1 -NoBundle
```

Steps: `cargo test --workspace` (unless `-SkipTests`), release CLI build,
frontend production build, Tauri release build (with `--no-bundle` when
`-NoBundle` is set), then copies artifacts to `dist/release/` and prints their
names and sizes. Any failing step aborts with a non-zero exit code.

Bundling downloads WiX and NSIS on first use (network required); they were
available in this environment, so the MSI and NSIS installers were produced.

## Artifact layout

Generated locally by the packaging script:

```
dist/release/
  khem.exe
  khemnora-desktop.exe
  KHEMNORA_0.1.0_x64_en-US.msi      (unless -NoBundle)
  KHEMNORA_0.1.0_x64-setup.exe      (unless -NoBundle)

target/release/
  khem.exe
  khemnora-desktop.exe
  bundle/msi/KHEMNORA_0.1.0_x64_en-US.msi
  bundle/nsis/KHEMNORA_0.1.0_x64-setup.exe
```

## Verification results

Environment: Windows x64, PowerShell 7, Rust stable (MSVC), Node 22, npm 12,
WebView2 runtime 159.

| Command | Result |
| --- | --- |
| `cargo test --workspace` | 179 passed, 0 failed |
| `cargo test -p khemnora-core --test migration_backup` | 7 passed, 0 failed |
| `cargo test -p khemnora-core migration` | 5 passed (4 migration/backup-suite matches + 1 existing store test), 0 failed |
| `cargo clippy --workspace --all-targets -- -D warnings` | Finished with no warnings |
| `npm test` (apps/desktop) | 16 passed, 0 failed (9 files) |
| `npm run build` (apps/desktop) | TypeScript check and Vite build succeeded (57 modules) |
| `pwsh -File scripts/package-windows.ps1 -SkipTests -NoBundle` | Produced `khem.exe` and `khemnora-desktop.exe` |
| `pwsh -File scripts/package-windows.ps1 -SkipTests` | Produced both executables plus MSI and NSIS installers |
| `pwsh -File scripts/package-windows.ps1` | Full run (tests included): finished, same four artifacts in `dist/release/` |

The migration/backup suite covers: v1 database upgraded to v3 with memories,
tags and revisions intact; v2 database upgraded to v3 with entities,
relationships and memory links intact; idempotent migration; fresh database
migrated in one pass; backup/restore of a populated vault (memories, tags,
document source link, entity, relationship, revisions) verified directly and
after copying to a new vault path; refusal to overwrite an existing backup; and
a consistent, verifiable backup taken while a second WAL connection is open.

The GUI was verified by the production build and the component tests, not by
interactive use in this environment.

Current limitations are listed in [`KNOWN_LIMITATIONS.md`](KNOWN_LIMITATIONS.md).

## Update channel

Builds from this source include the signed Tauri updater (Stable and Beta
channels, Settings → Updates). The published `v0.1.0` release predates it, so
moving from that release is a **manual install** of the next installer. Later
releases can update in place.

The updater replaces application binaries only; the vault in
`%APPDATA%\KHEMNORA` is not modified. Back it up before upgrading:

```powershell
khem backup --to D:\backups\khemnora-before-update.db
```

See [`UPDATES.md`](UPDATES.md) for signing, release and recovery details.

## Upgrade notes

- **CLI command rename:** the v0.1.0 GitHub release shipped the CLI as
  `khemnora.exe` (command `khemnora`). Current builds ship `khem.exe`
  (command `khem`). Arguments, subcommands, configuration paths, exit codes and
  vault data are unchanged - replace the executable and update any PATH entry,
  shortcut or script that invokes the old name.
- Migrations are forward-only and applied automatically when a vault is opened
  (`khem init`, any CLI command, the desktop app, MCP server).
- Version 1 -> 3 and 2 -> 3 upgrade paths are covered by
  `crates/khemnora-core/tests/migration_backup.rs`.
- **Back up the vault before upgrading** a vault created by an older build.
- Downgrading to an older build after a migration is not supported; restore
  from a backup instead.
- Derived search data (FTS5 rows, the content-hash ledger, embeddings) is
  rebuildable from authoritative memories with `khem index --rebuild`.
- Migrating twice is a no-op: the second run reports no newly applied
  migrations.
