# KHEMNORA Update Channel

The desktop app checks the public GitHub repository
[`MHAT-DEV/KHEMNORA`](https://github.com/MHAT-DEV/KHEMNORA) for releases and
installs only signed updater packages. The repository and its release assets
must be publicly readable; the updater carries no GitHub token.

## Channels

| Channel | Source | Default |
| --- | --- | --- |
| `stable` | Newest non-prerelease GitHub release | Yes |
| `beta` | Newest release, including prereleases | No |

The channel is stored locally in the desktop app (`khemnora.update.channel`)
and can be changed in **Settings → Updates**. The check uses the public GitHub
Releases API and compares semantic versions against the running app. Release
notes and the release name are shown before installation.

A release is a prerelease when its tag contains a hyphen. Windows Installer
(MSI) accepts only numeric prerelease identifiers, so the Beta tags are
`v0.2.0-1`, `v0.2.0-2`, and so on; the workflow sets the GitHub prerelease flag
accordingly and `stable` ignores those releases. The release title can still
say "Beta 1".

## Update check resilience (0.4.2)

Discovery no longer fails on the first connection error.

1. The GitHub Releases API is requested with a 10 s connect timeout, a 30 s
   request timeout and up to three attempts. Only transient failures are
   retried (DNS, connect/read timeouts, unreachable network, GitHub 5xx), with
   exponential backoff and jitter capped at 4 s. HTTP 4xx, TLS, proxy and
   malformed-response errors are reported immediately.
2. On the stable channel, if the API is unreachable, the updater manifest at
   `https://github.com/MHAT-DEV/KHEMNORA/releases/latest/download/latest.json`
   is used as a fallback. It yields the same release shape (version, notes,
   date, signed installer reference), and installation still verifies the
   Tauri signature.
3. Every successful result is cached in `update-cache.json` next to the window
   state (`%APPDATA%\dev.khemnora.desktop`). The cache records the retrieval
   time and source. It is shown when GitHub is unreachable, marked as cached
   when older than 24 hours, and ignored entirely after 30 days or when
   malformed. Writes go through a temporary file, so a failed check can never
   truncate a valid cache.

The HTTP client honors `HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY` (and lowercase
forms) with `NO_PROXY`. TLS certificate verification stays enabled.

Failures are classified and explained: DNS resolution, connection timeout,
refused connection, TLS handshake, proxy configuration, request timeout,
GitHub rate limiting (with `Retry-After` when provided), GitHub server errors
and invalid responses. Settings → Updates shows the current version, latest
discovered version, last successful check, the cached-status notice, technical
details and actions to retry or open the release page. A failed check is never
displayed as "up to date", and no intrusive dialog is raised.

A network that cannot reach GitHub at all still fails the check after the
bounded retries; cached information is shown when available. That is the
honest limit of an application-side fix.

## Installation security

- The app embeds only the **public** minisign key in
  `apps/desktop/src-tauri/tauri.conf.json` (`plugins.updater.pubkey`).
- The matching **private** key is outside this repository. On the machine that
  generated it: `%USERPROFILE%\.khemnora-updater\khemnora.key` (empty password).
  It is not committed, copied into artifacts, or printed by the app.
- Installation goes through Tauri's updater. It downloads the `latest.json`
  manifest, validates the URL against
  `https://github.com/MHAT-DEV/KHEMNORA/releases/download/`, downloads the
  package over HTTPS, verifies the signature and signed version, and only then
  runs the installer. A bad or missing signature is never bypassed.
- The install command refuses manifests outside the KHEMNORA GitHub release
  path, refuses a package whose download URL is outside the same HTTPS release
  channel, refuses a target that is not newer than the running version, and
  refuses a second concurrent installation. These checks were added in 0.4.20.
- The release trust gate rejects artifact URLs and names with path traversal,
  backslashes, drive prefixes, query/fragment suffixes, control characters or
  encoded separators/nulls. A local updater artifact must resolve inside the
  artifact directory; symlinks are refused. These checks were added in 0.5.0.
- The user must consent: the app never installs or restarts on its own.

If the private key or its password is lost, no further updates can be signed
for existing installations. Keep a protected copy.

## One-time GitHub setup

1. The repository secret `TAURI_SIGNING_PRIVATE_KEY` must hold the updater
   private key. **Status 2026-12-23:** the key exists outside the repository at
   `%USERPROFILE%\.khemnora-updater\khemnora.key`, and its public key matches
   `plugins.updater.pubkey`. The GitHub repository secret itself cannot be
   checked from this machine. A 0.4.18 NSIS installer was signed locally and
   verified with `khem-release-trust`; an installed in-app update was not run.
   Never print or commit the value. Configure it with:

   ```powershell
   gh secret set TAURI_SIGNING_PRIVATE_KEY --repo MHAT-DEV/KHEMNORA < "$env:USERPROFILE\.khemnora-updater\khemnora.key"
   ```

   If the key has a password, also set
   `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`. Do not regenerate a production key
   just to make a local build produce signatures.

2. Confirm the public key in `tauri.conf.json` matches the private key:

   ```powershell
   Get-Content "$env:USERPROFILE\.khemnora-updater\khemnora.key.pub"
   ```

3. Repository Actions must be allowed to create releases (`contents: write` is
   declared in the workflow).

## Signing readiness checklist

- Expected secrets: `TAURI_SIGNING_PRIVATE_KEY`, and
  `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` only when the key is password-protected.
- Workflow references: `.github/workflows/release.yml` runs
  `scripts/verify-release-trust.ps1 -RequireSigningKey` before building and
  passes both secrets to `tauri-action`; `scripts/package-windows.ps1`
  disables updater artifacts when the key is absent.
- Public key: `plugins.updater.pubkey` in `tauri.conf.json`; the private key
  must correspond to it.
- Manual signing must pass `--app-version <version>` to
  `tauri signer sign`. The release gate rejects a signature with no signed
  version or one that differs from `latest.json`.
- Endpoint: `plugins.updater.endpoints` points at the GitHub `latest.json`
  release asset.
- Verification: `apps/desktop/src-tauri/tests/updater_signature.rs`,
  `updater_download.rs`, `release_trust.rs` and `release_trust_cli.rs` prove
  valid, tampered, truncated, missing, unsigned, wrong-key, wrong-version,
  out-of-channel and checksum-mismatched payloads are rejected.
  `khem-release-trust` verifies a downloaded `latest.json` and its artifacts
  against the embedded public key and the version bound into each signature
  before the draft release is published.
- External configuration still required: repository secret, a publicly trusted
  code-signing certificate if SmartScreen trust is required, and a reachable
  RFC 3161 timestamp authority.
- Secret handling: keys are read from the environment, never printed, logged,
  committed or embedded in the application; only the public key ships.

## Release process

1. Bump the version in all of:
   - `Cargo.toml` (`[workspace.package] version`)
   - `apps/desktop/src-tauri/Cargo.toml`
   - `apps/desktop/src-tauri/tauri.conf.json`
   - `apps/desktop/package.json` and its `package-lock.json`
   - `CHANGELOG.md` (new `## [x.y.z]` section; the workflow fails without it)
   A test fails if these drift, and the release workflow now checks
   `tauri.conf.json`, `package.json` and the workspace `Cargo.toml` against the
   tag before building.
2. Run the local verification:
   `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`,
   `cargo fmt --all -- --check`, `npm test`, `npm run build`.
3. Commit, then tag and push:

   ```powershell
   git tag vX.Y.Z
   git push origin vX.Y.Z
   ```

4. `.github/workflows/release.yml` rejects a tag that does not match
   `tauri.conf.json`, `package.json` or the workspace `Cargo.toml`, runs
   formatting, Clippy, frontend tests and Rust tests, builds NSIS and MSI
   bundles with updater artifacts, creates a **draft** GitHub Release, verifies
   every updater artifact and checksum against the embedded public key, and
   only then publishes the release with `latest.json` and the `.sig` files. A
   missing or invalid signing key stops the workflow before the build.
5. Verify the release page: correct prerelease flag, notes, installers, updater
   manifest and signatures.

## Artifacts

- `KHEMNORA_<version>_x64-setup.exe` (NSIS)
- `KHEMNORA_<version>_x64_en-US.msi` (WiX)
- Portable `khem.exe` and `khemnora-desktop.exe`
- Linux: `khem_<version>_amd64.deb` and `khem-<version>-linux-x86_64.tar.gz`
  (CLI only)
- Updater packages and signatures generated by Tauri
- `latest.json` manifest generated by `tauri-action`
- `SHA256SUMS.txt` generated from the published assets by the workflow

The Tauri updater is wired for Windows. Linux `.deb` and `.tar.gz` installs are
updated manually by installing the newer package; no Linux AppImage is shipped
in 0.2.0, so the Tauri Linux updater has no artifact to update.

`scripts/package-windows.ps1` keeps working without signing credentials: when
`TAURI_SIGNING_PRIVATE_KEY` is absent it builds with updater artifacts disabled
and prints a warning. This was verified under Windows PowerShell 5.1 and
PowerShell 7. With the key present it collects the updater archives and `.sig`
files as well; the generated NSIS and MSI signatures verify against the embedded
public key.

## Data preservation and recovery

The updater replaces application binaries; it never writes to the vault in
`%APPDATA%\KHEMNORA`. The vault is separate from the installation directory.
Before a major upgrade, take a backup:

```powershell
khem backup --to D:\backups\khemnora-before-update.db
khem restore --from D:\backups\khemnora-before-update.db --yes
```

Restore keeps the replaced vault as `khemnora.db.pre-restore-<timestamp>`.
Binary updates are supervised: the previous installation is snapshotted before
the installer runs and restored automatically when the new version fails its
startup health check. Application recovery state is separate from the vault and
is inspected with `khem recovery app status`. See [`RECOVERY.md`](RECOVERY.md).

## Key rotation

The updater trusts one public key per build. To rotate safely:

1. Keep the old private key available.
2. Generate a new keypair and embed the new public key in a **transitional**
   release that is still signed with the old key.
3. After users install that release, sign later releases with the new key.
4. Keep the old key until the transition window closes.

Never delete the only copy of a signing key. Rotation is an explicit,
authorized operation; this repository has not rotated anything.

## What is verified, and what is not

Verified locally:

- Release selection, channel isolation, draft/old/invalid tag filtering and
  manifest URL validation (`cargo test -p khemnora-desktop`).
- Update-check resilience over mocked HTTP: JSON parsing, 403 rate limit with
  `Retry-After`, 404, 5xx retry and exhaustion, DNS failure, refused connection,
  request timeout, proxy environment parsing with `NO_PROXY`, credential
  redaction, cache roundtrip/expiry/malformed rejection, cached fallback and
  `latest.json` conversion.
- A live GitHub API check from the development machine succeeded after an
  earlier timeout: it listed 6 releases and selected `v0.4.1` for a 0.4.0
  install. Connectivity on that machine is intermittent.
- The updater download path against a local HTTP release stub: manifest fetch,
  download progress, signature verification, tampered payload rejection, wrong
  key rejection, HTTP failure and missing manifest
  (`updater_download.rs`).
- The embedded `tauri.conf.json` public key verifies a fixture signed by the
  private key, and rejects tampered payloads or another key
  (`updater_signature.rs`).
- The signed NSIS installer produced locally verifies against the same public
  key (minisign verification performed manually during this audit).
- The desktop app and workspace build; the frontend type check, tests and
  production build.
- Windows packaging (`scripts/package-windows.ps1 -SkipTests`) produced the
  CLI, desktop executable, MSI and NSIS installer.
- Backup and restore of the vault.
- Supervisor rollback at process level: commit, crash rollback, hung-process
  termination, wrong-version rejection, tampered-snapshot refusal, concurrency
  lock, cancel-before-install, blocked retry and vault preservation
  (`crates/khemnora-supervisor/tests/rollback.rs`).
- 0.4.20 updater trust matrix (`scripts/installer/updater-lifecycle.ps1
  -TrustOnly`): the valid signed manifest/artifact/checksum pair was accepted;
  a flipped artifact byte, a modified manifest signature, a wrong version, an
  HTTP URL, a modified checksum, a missing signature and a wrong trusted key
  were rejected. 14 passed, 0 failed, 2 runtime checks blocked.
- 0.4.20 MSI-payload first launch (administrative extraction, not a fresh
  install): 33 checks, 0 failed, 5 blocked. Encrypted creation, recovery key,
  store/search, restart, vault and audit verification passed; the existing
  user installation and uninstall registration were byte-identical afterwards.
  One earlier run hit a UI click race; the harness now retries that click once
  instead of reporting a false product failure.

Not verified here:

- An in-app update from an installed build is still not executed. The 0.4.20
  updater harness (`scripts/installer/updater-lifecycle.ps1`) covers the trust
  matrix locally and the install/restart/rollback phase only in a disposable
  environment; this machine has an existing installation and vault and is not
  disposable. That remains **BLOCKED**, not passed.

- **Update from 0.1.0 is manual.** The 0.1.0 release predates the updater, so
  it cannot discover or install 0.2.0. Install the 0.2.0 Windows installer over
  it (or replace the portable binaries). The vault is preserved.
- **Windows 0.2.0-1 Beta to 0.2.0** uses the normal signed updater path: the
  stable manifest is `releases/latest/download/latest.json`, and the beta
  channel also sees it. A real installed end-to-end update was not performed in
  the release environment; the manifest, signatures and supervisor rollback
  tests were verified separately.
- The GitHub Actions release workflow has been executed for `v0.2.0-1`; the
  `v0.2.0` run is recorded in [`RELEASE.md`](RELEASE.md).
- Linux updates are manual package installs. There is no Linux desktop package
  and no Linux updater artifact in 0.2.0.
- Rollback has not been exercised against a real NSIS/MSI installation, a
  published package, or a reboot. Its process-level behavior is tested, but
  that is not the same as a real update E2E.

Do not describe signing as production-ready until a real tagged release is
published and an installed build updates successfully.
