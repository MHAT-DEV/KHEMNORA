# Isolated Windows installer lifecycle tests

Runtime install, uninstall and upgrade tests must never touch the shared
developer profile. The repository already has a KHEMNORA installation, an
encrypted vault and Windows Credential Manager entries there.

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

## Running

In a disposable environment with the release bundles built:

```powershell
# Inside Windows Sandbox (requires the feature):
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/installer/run-isolated.ps1

# Inside a disposable VM:
$env:KHEMNORA_DISPOSABLE = '1'
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/installer/isolated-lifecycle.ps1 `
    -ConfirmDisposable -InstallerDir <dir with KHEMNORA_<version>_x64_en-US.msi> `
    -OutputDir <writable report directory>
```

`isolated-lifecycle.ps1` refuses to run without `-ConfirmDisposable` and
refuses to start when an existing KHEMNORA installation is detected.

## Coverage

- Fresh MSI install, registration and shortcut handling.
- First launch creates an encrypted vault through the real UI (the sandbox
  Credential Manager is disposable, so the production key path is exercised).
- Memory creation, search and restart persistence.
- Uninstall removes binaries and registration while preserving the vault.
- Reinstall discovers the preserved vault.
- Upgrade from a previous MSI when `-PreviousMsi` is supplied.
- Report written as `isolated-lifecycle-report.json`.

Runtime results from this machine are reported as **BLOCKED**, never as PASS.
