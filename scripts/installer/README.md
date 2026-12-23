# Isolated Windows installer and updater lifecycle tests

Runtime install, uninstall, upgrade, interruption and updater tests must never
touch the shared developer profile. The repository already has a KHEMNORA
installation, an encrypted vault and Windows Credential Manager entries there.

## Isolation options, strongest first

1. **Disposable VM** (Hyper-V/VMware/VirtualBox snapshot). Best evidence:
   a full Windows machine that is thrown away after the run.
2. **Windows Sandbox** (`Containers-DisposableClientVM`). Fast and
   disposable; requires Windows Pro/Enterprise and the feature enabled by an
   administrator. `run-isolated.ps1` uses it when available.
3. **Separate Windows test user.** Requires administrator rights to create
   the account and a console session. It isolates HKCU, the vault and the
   WebView profile, but not a per-machine MSI installation.
4. **Static validation only.** This is what the shared machine can do:
   administrative MSI extraction, packaged first-launch against an isolated
   vault and WebView profile, and installer policy inspection.

This machine reports option 4: the Windows Sandbox executable is absent, the
optional features cannot be queried without elevation and the current session
is not elevated. Do not run an installer here.

## Safety guards

Both lifecycle harnesses refuse to run unless:

- the session is Windows Sandbox (`WDAGUtilityAccount`) or explicitly marked
  with `KHEMNORA_DISPOSABLE=1`;
- the user is not the known production profile (`TheFactoORG`);
- no KHEMNORA installation is registered;
- no production vault/updater path exists in the profile;
- `-ConfirmDisposable` **and** `-ConfirmDestructive` are supplied.

They exit 2 with the reasons and change nothing when a guard fails. This is the
expected result on the shared developer machine.

## Running

First check the machine without changing anything:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/installer/preflight.ps1
```

It prints a JSON report and exits 2 when the session is not disposable or a
KHEMNORA installation/vault already exists in this profile.

In a disposable environment with the release bundles built:

```powershell
# Inside Windows Sandbox (requires the feature):
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/installer/run-isolated.ps1 `
    -ConfirmDestructive

# Include a previous MSI for upgrade, interrupted-upgrade and rollback:
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/installer/run-isolated.ps1 `
    -ConfirmDestructive `
    -InstallerDir G:\AI\KHEMNORA\target\release\bundle\msi `
    -PreviousMsi G:\AI\KHEMNORA\dist\release\KHEMNORA_0.4.19_x64_en-US.msi

# Inside a disposable VM:
$env:KHEMNORA_DISPOSABLE = '1'
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/installer/isolated-lifecycle.ps1 `
    -ConfirmDisposable -ConfirmDestructive `
    -MsiPath <KHEMNORA_<version>_x64_en-US.msi> `
    -PreviousMsi <previous KHEMNORA MSI> `
    -OutputDir <writable report directory>

# Updater runtime phase (needs a published signed manifest and a base MSI):
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/installer/updater-lifecycle.ps1 `
    -ConfirmDisposable -ConfirmDestructive -InjectFailure `
    -BaseMsi <older KHEMNORA MSI> `
    -ManifestUrl https://github.com/MHAT-DEV/KHEMNORA/releases/download/<tag>/latest.json
```

`run-isolated.ps1` maps the repository and any external installer directory
read-only into the sandbox; the report directory is the only writable mapping.

## Installer lifecycle coverage

`isolated-lifecycle.ps1` (`-ConfirmDisposable -ConfirmDestructive`):

- Disposable identity, production-profile rejection and MSI metadata/hash
  validation (version, UpgradeCode, ProductCode).
- Fresh MSI install, registration/version, install directory, WebView2,
  shortcuts and encrypted first-launch vault creation through the real UI.
- Memory creation, search, restart persistence, vault and audit verification.
- Uninstall preserving the vault byte-for-byte (verified with a copied CLI),
  plus configuration preservation.
- Reinstall discovering the preserved vault.
- Deliberate msiexec termination during install, Windows Installer settle,
  vault verification, retry, repair and app launch.
- Upgrade from a previous MSI, vault preservation, interrupted upgrade,
  retry, rollback to the previous MSI and vault reopening.
- Leftover registration/shortcut/process detection and a final cleanup that
  never deletes the test vault.

Report: `isolated-lifecycle-report.json` with per-check status and an overall
exit code.

## Updater lifecycle coverage

`updater-lifecycle.ps1`:

- **Trust-only mode** (`-TrustOnly`, read-only, runs anywhere): validates the
  signed `latest.json` against its artifact, `SHA256SUMS.txt` and embedded
  public key, then proves rejection of a flipped artifact byte, modified
  signature, wrong version, HTTP URL, bad checksum, missing signature and
  wrong trusted key.
- **Runtime mode** (disposable environment only): installs a base MSI, creates
  a vault, drives Settings → Updates → install, verifies the new version after
  restart, vault/data/audit continuity, then optionally kills the installer to
  prove the supervisor restores the previous version with the vault intact.
  A committed update has no user-initiated rollback; automatic rollback of a
  failed update is the supported path.

Report: `updater-lifecycle-report.json` (runtime) or a JSON report with
`-ReportPath` (trust-only).

## Exit codes and statuses

Both harnesses use `PASS`, `FAIL`, `BLOCKED`, `NOT TESTED`, `PARTIAL` and
`NOT APPLICABLE`.

- `0`: every required check passed.
- `1`: at least one required check failed (application/installer behavior).
- `2`: no failure, but a required check was blocked or not tested (external
  setup missing).

A blocked runtime path is never reported as a pass. Evidence from this machine
is **BLOCKED**, never PASS.
