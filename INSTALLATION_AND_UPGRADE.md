# Installation and Upgrade

**Product:** KHEMNORA
**Documented version:** 0.4.20 (internal milestone)
**Platforms:** Windows x64 (desktop + CLI), Linux x64 (CLI only)
**Vault schema:** 13

This document describes the installation identities, upgrade paths, data
preservation and recovery procedures. The 0.2.1 packages described in later
sections are historical. **No 0.4.20 installer or release is published**; the
0.4.20 build exists only as local artifacts. The current readiness gaps are in
[`docs/V050_READINESS.md`](docs/V050_READINESS.md). Local installers are not
signed with a publicly trusted certificate, so SmartScreen warnings remain
expected.

On first launch the desktop app shows vault setup instead of creating a
database. The primary path creates an encrypted vault and shows a recovery key
once; an existing plaintext vault is opened only explicitly and can be
converted with a verified backup. See [`docs/FIRST_LAUNCH.md`](docs/FIRST_LAUNCH.md).

## 1. Supported packages

| Platform | Package | Scope | Status |
| --- | --- | --- | --- |
| Windows x64 | `KHEMNORA_<version>_x64-setup.exe` (NSIS) | Per-user | **Supported for end users** |
| Windows x64 | `KHEMNORA_<version>_x64_en-US.msi` | Per-machine | Supported for managed deployment only, and only when NSIS is absent |
| Windows x64 | `khem.exe`, `khemnora-desktop.exe` | Portable | Supported, with the caveats in section 7 |
| Linux x64 | `khem_<version>_amd64.deb`, `khem-<version>-linux-x86_64.tar.gz` | CLI only | Supported when published |
| Other platforms | - | - | Not validated |

Windows 10 or 11 x64 is required for the desktop app. The CLI has no runtime
dependency beyond the operating system. The desktop app needs the WebView2
Runtime; the installers use Tauri's bootstrapper, which may need network access
when WebView2 is missing.

## 2. Windows: per-user NSIS installation (recommended)

1. Download the NSIS installer from the release page.
2. Run it. The installer is configured for the current user and does not
   require elevation. Default directory: `%LOCALAPPDATA%\KHEMNORA`.
3. Windows SmartScreen may warn because the installer is signed with a
   self-signed development certificate, not a publicly trusted identity.
   Choose **More info**, then **Run anyway** only if the
   package hash matches the published checksum.
4. Launch KHEMNORA from the Start Menu.

The NSIS installer registers under
`HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\KHEMNORA`.

## 3. Windows: per-machine MSI (managed environments)

The MSI installs for all users (`ALLUSERS=1`) into `%ProgramFiles%\KHEMNORA`.
It requires elevation and is intended for managed deployment.

Preflight before installing the MSI:

1. Confirm that no KHEMNORA NSIS installation exists for **any** user of the
   machine, not only the administrator running the MSI. The compiled MSI guard
   can see only the installing user's `HKCU`.
2. Confirm that no MSI installation of KHEMNORA already exists.
3. Back up the vault.

The MSI refuses to install when both the NSIS uninstall key and
`%LOCALAPPDATA%\KHEMNORA\khemnora-desktop.exe` exist for the installing user.
Do not delete registry keys or files to bypass the guard: uninstall the other
variant first, with the vault backed up.

MSI and NSIS must not be installed side by side. They share the application
identifier `dev.khemnora.desktop` and the default vault.

## 4. Vault location and backup

The default vault is `%APPDATA%\KHEMNORA` on Windows. Override it with
`--vault <dir>` or `KHEMNORA_VAULT`.

The vault is independent of the installation directory. Uninstalling either
installer variant does not remove it.

Before any installer or scope change:

```powershell
khem backup --to D:\backups\khemnora-before-upgrade.db
```

Backups of an encrypted vault are encrypted and verified. Keep the recovery key
separately: losing both the master credential and the recovery key loses the
vault.

## 5. Upgrade paths

| From | To | Method |
| --- | --- | --- |
| 0.1.0 | 0.2.x | Manual install. 0.1.0 has no updater. The vault is preserved and migrated on first open. |
| 0.2.0-1 Beta | 0.2.0 | Signed updater path when `latest.json` is published. |
| 0.2.0 | 0.2.1 | Pending. The 0.2.1 release and its signed manifest are not published. |
| NSIS | MSI (or reverse) | Explicit user-guided migration in section 8. Not an automatic upgrade. |
| Any | Older | Not supported after a vault migration. Restore a backup instead. |

Migrations are forward-only and transactional. An older binary refuses a vault
migrated by a newer one with a "vault schema is newer" error; it never opens a
newer vault partially or resets it.

## 6. Downgrade policy

- Installer downgrades are disabled (`allowDowngrades: false` for both MSI and
  NSIS).
- Application-level downgrades are refused when the vault schema is newer.
- A downgrade never deletes the vault. To recover, reinstall the newer version,
  or restore a pre-upgrade backup into a separate path:

```powershell
khem restore --from D:\backups\khemnora-before-upgrade.db --yes --vault D:\vaults\restored
```

- Take a verified backup before any manual downgrade.

## 7. Portable use

`khem.exe` and `khemnora-desktop.exe` can run from any directory. The portable
desktop app and an installed app share the same default vault unless a vault
path is supplied. Two running instances against one vault are not a supported
multi-user mode; the vault lock protects against concurrent writers but is not
a substitute for one owner.

## 8. Migrating between NSIS and MSI

No automatic scope or vault migration exists. The supported workflow:

### Preflight

1. Close KHEMNORA and every CLI/MCP process.
2. Back up the vault.
3. Record the vault path and the current installation scope.
4. Note the CLI PATH state in Settings and any MCP client configuration.

### Migration

1. Confirm that the vault path will not change.
2. Confirm that settings in `%APPDATA%\dev.khemnora.desktop` and MCP settings in
   the vault are preserved.
3. Explicitly confirm the uninstall/install step with the user.
4. Uninstall the current variant. Verify that the vault directory still exists.
5. Install the target variant.
6. Launch it and verify that the vault opens.
7. Run `khem stats` and `khem audit --verify`.
8. Verify Settings, MCP status and CLI discovery.
9. Remove obsolete installer registry entries or shortcuts only after
   verification.

Cancellation is safe before step 4. After uninstalling, the vault is intact but
the application is absent; reinstall either variant to recover.

## 9. CLI PATH lifecycle

PATH integration is a Settings action, not an installer action.

- The managed directory is `<active vault>\bin`, normally
  `%APPDATA%\KHEMNORA\bin`.
- Only that exact directory is added or removed. Matching ignores case,
  surrounding quotes and trailing separators.
- Only the current user's `HKCU\Environment\Path` changes; the machine PATH is
  never written.
- `cli-path-backup.json` in the vault directory records the previous PATH, the
  applied PATH, the managed directory and a timestamp.
- Uninstalling does not remove the PATH entry, because the managed CLI lives in
  the preserved vault. Remove it in Settings before deleting the vault.
- Never remove a PATH entry based on name resemblance alone.

## 10. Uninstall and data preservation

| Data | Uninstall effect |
| --- | --- |
| Vault (`%APPDATA%\KHEMNORA`) | Preserved |
| Master key (Credential Manager) | Preserved |
| Recovery key and backups | Preserved (user-managed) |
| Window state and desktop app data (`%APPDATA%\dev.khemnora.desktop`) | Removed only by the NSIS optional "Delete app data" checkbox (off by default) |
| CLI PATH entry | Preserved by design; remove it in Settings first |

Uninstalling is **not** deleting the vault. Delete a vault only after a verified
backup, and remove the PATH entry first.

## 11. Recovery

- Application recovery: `khem recovery app status` (see `docs/RECOVERY.md`).
- Vault restore: `khem restore --from <backup> --yes` keeps the replaced vault as
  `khemnora.db.pre-restore-<timestamp>`.
- Interrupted migration: the migration is transactional and recovers on the
  next open.
- Interrupted update: the Windows supervisor restores the previous binaries when
  the new version fails its startup health check. Inspect it with
  `khem recovery app status`; use `khem recovery app rollback --yes` to restore
  the previous version manually, or `khem recovery app clear` to forget a
  blocked target after a rollback.
- Interrupted MSI install or upgrade: the vault is outside the installation
  directory and is never modified by the installer. Re-run the same MSI to
  retry; if the registration is inconsistent, run `msiexec /famus <ProductCode>`
  to repair, or uninstall and reinstall. Do not delete the vault directory. The
  automated proof of this path is in `scripts/installer/isolated-lifecycle.ps1`,
  which deliberately terminates msiexec; it has not been executed on a
  disposable machine yet.

## 12. Verification and current limitations

Verified in this repository:

- NSIS and MSI configuration compile (static inspection and disposable builds).
- The compiled 0.4.20 MSI contains the coexistence guard, the downgrade launch
  condition and the pinned UpgradeCode
  (`{A16574CE-C0A8-55B3-896E-B264A29BAA82}`); its `ProductVersion` is 0.4.20.
  The 0.4.20 MSI and NSIS installers were built locally without Authenticode
  signatures and without updater `.sig` artifacts.
- The generated NSIS script uses `INSTALLMODE "currentUser"` and
  `ALLOWDOWNGRADES "false"`.
- PATH ownership logic is unit-tested.
- Vault backup/restore and audit verification pass in the automated suites.
- The isolation preflight refuses this shared profile: an existing KHEMNORA
  0.4.0 installation and vault are present, and no disposable Sandbox/VM
  session exists. It changes nothing.
- The 0.4.20 MSI-payload first-launch run (administrative extraction, not a
  fresh install) passed 33 checks with 0 failed and 5 blocked: encrypted
  creation, one-time recovery key, store/search, restart, vault and audit
  verification. Existing user installation files and the uninstall registry
  entry were unchanged afterwards.
- The 0.4.20 updater trust matrix passed 14 checks with 0 failed and 2 runtime
  checks blocked: valid manifest/artifact accepted; flipped artifact, modified
  signature, wrong version, HTTP URL, bad checksum, missing signature and wrong
  key rejected.
- The readiness gate (`scripts/release/check-readiness.ps1`) reports the
  remaining external blockers instead of passing them.

Not verified:

- Actual install, upgrade, downgrade rejection, uninstall, cross-user
  coexistence and PATH behavior on Windows. No disposable Windows VM/Sandbox
  is available, and installing on the primary machine is not authorized. The
  harness in `scripts/installer/` is ready for a disposable machine; this
  machine reports those runtime paths as **BLOCKED**.
- Deliberate MSI termination, MSI rollback, retry/repair and rollback to the
  previous MSI. The scenarios are implemented in
  `scripts/installer/isolated-lifecycle.ps1` but have not run.
- Signed updater *installation* and rollback end to end. The artifact signing
  and pre-publication verification path is tested; running the update inside an
  installed app is not.
- Production Authenticode: there is no publicly trusted certificate and no
  reachable timestamp authority here.
- Interactive Snap, DPI, multi-monitor and screen-reader behavior.

See [`docs/V050_READINESS.md`](docs/V050_READINESS.md) for the gate status and
[`scripts/installer/README.md`](scripts/installer/README.md) for the isolated
lifecycle procedure.
