# KHEMNORA 0.2.0 - Release

> Historical release record for 0.2.0. Current status is in
> [`V050_READINESS.md`](V050_READINESS.md) and
> [`INSTALLATION_AND_UPGRADE.md`](../INSTALLATION_AND_UPGRADE.md). No 0.4.18
> release has been published.

Release notes and verification record for KHEMNORA 0.2.0, the first stable
release of the 0.2 series. Database schema version: **7**.

Every result below was produced in this repository's release environment
(Windows x64, `x86_64-pc-windows-msvc`) or in the stated Linux environment.
Nothing is projected: an unexecuted check is reported as not executed.

## What ships

| Platform | Artifact | Purpose |
| --- | --- | --- |
| Windows x64 | `KHEMNORA_0.2.0_x64-setup.exe` | NSIS installer (updater package) |
| Windows x64 | `KHEMNORA_0.2.0_x64_en-US.msi` | MSI installer |
| Windows x64 | `KHEMNORA_0.2.0_x64-setup.exe.sig`, `KHEMNORA_0.2.0_x64_en-US.msi.sig` | Updater signatures |
| Windows x64 | `khem.exe` | Portable CLI |
| Windows x64 | `khemnora-desktop.exe` | Portable desktop app (Tauri) |
| Windows x64 | `latest.json` | Signed updater manifest for the Stable and Beta channels |
| Linux x64 | `khem_0.2.0_amd64.deb` | CLI package |
| Linux x64 | `khem-0.2.0-linux-x86_64.tar.gz` | CLI archive (static musl binary) |
| All | `SHA256SUMS.txt` | SHA-256 of every published asset |

The Windows desktop bundle and Linux CLI are produced from the same source.
No Linux desktop bundle is shipped in 0.2.0: the Linux WebKitGTK/GTK build
dependencies were not available in the release environment.

## Requirements

### Windows

- Windows 10 or Windows 11, 64-bit (x64).
- **WebView2 Runtime** for the desktop app. Windows 11 ships it; Windows 10
  usually has it via Edge. The installers use Tauri's default WebView2
  bootstrapper, so they may fetch it during installation when missing and
  network access is available. The portable desktop executable assumes it is
  present.
- The CLI has no runtime dependency beyond Windows itself.

### Linux

- Linux x64. The CLI binary is statically linked against musl, so it does not
  require glibc, a system SQLite, or a Rust toolchain.
- `dpkg` for the `.deb`; the `.tar.gz` needs only `tar`.
- Key storage falls back to 0600 key files because Linux Secret Service
  integration is not implemented. There is no Linux desktop package and no
  Linux updater artifact.

## Installation

### Windows installer

1. Run `KHEMNORA_0.2.0_x64-setup.exe` (NSIS) or
   `KHEMNORA_0.2.0_x64_en-US.msi` (MSI).
2. Windows may show a SmartScreen warning because the binaries are not
   code-signed: choose **More info** then **Run anyway**.
3. Launch KHEMNORA from the Start Menu.

### Windows portable

Copy `khem.exe` and/or `khemnora-desktop.exe` to any folder, optionally add it
to `PATH`, then run `khemnora-desktop.exe` for the GUI or `khem --help` for the
CLI.

### Linux CLI

```bash
sudo dpkg -i khem_0.2.0_amd64.deb
# or
tar -xzf khem-0.2.0-linux-x86_64.tar.gz
./khem-0.2.0-linux-x86_64/khem --version
```

### Uninstall

- Windows installer build: uninstall KHEMNORA from **Settings > Apps**.
- Portable builds: delete the executables.
- Linux: `sudo dpkg -r khem`.
- Vault data is never deleted by uninstalling. Remove the vault directory
  yourself only after backing it up.

## First run

### Desktop

Start `khemnora-desktop.exe`. On first launch the app shows vault setup at
`%APPDATA%\KHEMNORA` and creates nothing until you choose. The primary path
creates an encrypted vault and shows a recovery key once. See
[`FIRST_LAUNCH.md`](FIRST_LAUNCH.md).

### CLI

```powershell
khem init          # create an encrypted vault, config.toml and khemnora.db
khem stats         # confirm the vault is initialized
```

Every CLI command migrates an existing vault on open. Run `khem init` first on
a new machine. The CLI never creates a vault implicitly.

## Vault location

- Windows default: `%APPDATA%\KHEMNORA`.
- Linux: no XDG default is chosen; the fallback is `./.khemnora` in the current
  directory. Set `KHEMNORA_VAULT` or pass `--vault <path>`.
- Override on any platform with `--vault <path>` or `KHEMNORA_VAULT`.

```
<vault>\
  config.toml     vault settings (default actor, optional AI provider)
  khemnora.db     SQLite database (WAL mode, encrypted by default)
```

Back up and restore with:

```powershell
khem backup --to D:\backups\khemnora-2026-12-20.db
khem restore --from D:\backups\khemnora-2026-12-20.db --yes
```

The backup is a consistent, integrity-checked `VACUUM INTO` snapshot and never
overwrites an existing file. Restore verifies the backup first, keeps the
replaced vault as `khemnora.db.pre-restore-<timestamp>`, and rolls back if the
restored vault cannot be migrated.

## Upgrade paths

- **0.1.0 -> 0.2.0 (Windows): manual install.** The 0.1.0 release has no
  updater. Install the 0.2.0 installer over it or replace the portable
  binaries. The vault is preserved and migrated on first open.
- **0.2.0-1 Beta -> 0.2.0 (Windows): signed updater path.** `latest.json` for
  the stable release is served from
  `releases/latest/download/latest.json`; the Beta channel also sees it.
- **0.1.0/0.2.0-1 -> 0.2.0 (Linux): not applicable.** No Linux release existed
  before 0.2.0. Linux packages are updated manually.
- **CLI rename:** 0.1.0 shipped `khemnora.exe` (command `khemnora`); 0.2.0 ships
  `khem.exe` (command `khem`). Arguments, subcommands and vault data are
  unchanged.
- Back up the vault before upgrading. Downgrading after a migration is not
  supported; restore a backup instead.
- Migrations are forward-only and applied automatically. Migration 7 is
  additive and transactional; an older binary refuses a newer vault rather
  than opening it partially.

## Verification results

Environment: Windows 11 x64, Rust 1.99.1 (MSVC), Node 22, npm 12, PowerShell 7.
Linux checks ran in WSL2 Ubuntu on the same machine with a static musl build.

| Command | Result |
| --- | --- |
| `cargo test --workspace` | 371 passed, 2 ignored, 0 failed |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `cargo fmt --all -- --check` | clean |
| `npm test` (apps/desktop) | 30 passed in 11 files |
| `npm run build` (apps/desktop) | TypeScript check and Vite build succeeded (82 modules) |
| `scripts/package-windows.ps1 -SkipTests` (signed) | CLI, desktop, MSI, NSIS and both updater signatures produced |
| Embedded updater key verifies the MSI and NSIS signatures | verified |
| Windows CLI smoke test | encrypted vault, key in Credential Manager, write/index/search, claim, backup/verify/restore, audit verify/checkpoint, key rotation, recovery, ANN status |
| Linux CLI build (`x86_64-unknown-linux-musl`) | succeeded; static-pie ELF |
| Linux CLI smoke test | encrypted vault, 0600 key-file fallback, write/index/search, claim, backup/verify/restore, audit verify/checkpoint, key rotation, recovery, ANN status |
| Linux `.deb` packaging | `dpkg-deb` package built and its payload executed |

The 2 ignored tests are the opt-in scale/performance harnesses. The Phase 10
and Phase 11 numbers come from explicit harness runs recorded in
[`PHASE10.md`](PHASE10.md) and [`PHASE11.md`](PHASE11.md).

## Measured performance

Phase 10, 1M memories, plaintext vault, exact hybrid retrieval:

- p50: **786.3 ms**
- p95: **1,603.5 ms**
- Recall@10: **0.95**

ANN hybrid at 1M was p50 2,267.0 ms and p95 3,661.2 ms with the same recall.
ANN did not beat the bounded exact path at 10K, 100K or 1M, so it is **opt-in
and disabled by default** (`khem search --ann`).

Not executed: encrypted 1M benchmark, Phase 11 1M benchmark. Encrypted 10K and
100K results are in `PHASE10.md`; Phase 11 10K and 100K results are in
`PHASE11.md`. No number is extrapolated to a size that did not run.

## Update channel

Windows builds include the signed Tauri updater (Stable and Beta channels,
Settings -> Updates). The 0.1.0 release predates it and must be updated
manually. Linux packages have no updater artifact and are updated manually.

The updater replaces application binaries only; the vault is not modified.
Back it up before upgrading:

```powershell
khem backup --to D:\backups\khemnora-before-update.db
```

See [`UPDATES.md`](UPDATES.md) and [`RECOVERY.md`](RECOVERY.md).

## Build from source

Prerequisites: Rust stable with the MSVC toolchain (Visual Studio Build Tools
with the C++ workload), Node.js 20+ and npm; WebView2 to run the desktop app.

```powershell
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings

cd apps/desktop
npm install
npm test
npm run build
```

Package the Windows release:

```powershell
pwsh -File .\scripts\package-windows.ps1
pwsh -File .\scripts\package-windows.ps1 -SkipTests
pwsh -File .\scripts\package-windows.ps1 -NoBundle
```

The script aborts on any failing step and copies the artifacts to
`dist/release/`.

## Known limitations

See [`KNOWN_LIMITATIONS.md`](KNOWN_LIMITATIONS.md) and [`SECURITY.md`](../SECURITY.md).
Release-specific limits:

- No Linux desktop bundle, no Linux keyring integration, no Linux updater
  artifact.
- No code signing for the application binaries (the updater packages are
  minisign-signed).
- The GUI is verified by its production build and component tests, not by
  interactive use in the release environment.
- Translations are AI-generated first passes.
- Installers need network access when WebView2 is missing.
