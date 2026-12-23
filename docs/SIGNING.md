# Release signing and trust chain

Status in this environment (2026-12-23, 0.4.20): the updater public key
embedded in the app matches the local public key. The local 0.4.20 MSI and
NSIS installers were built **unsigned by Authenticode** and **without updater
`.sig` artifacts** because no signing key was provided to this session; they
are lifecycle-test artifacts only. The read-only updater trust matrix against
the existing signed 0.2.1 manifest passed 14 checks with 0 failures (2 runtime
checks blocked). An installed in-app update is still **NOT TESTED**.
Production Authenticode is **BLOCKED**: only a self-signed development
certificate exists and no RFC 3161 timestamp authority is reachable from this
network. No release, tag or public artifact was produced.

## Updater signing (Tauri / minisign)

- Tool: Tauri CLI v2 (`npm run tauri -- signer ...`) with the updater plugin.
- Private key: minisign secret key held outside the repository. The public key
  is `plugins.updater.pubkey` in `apps/desktop/src-tauri/tauri.conf.json`.
- CI secrets: `TAURI_SIGNING_PRIVATE_KEY` (key material or its base64
  encoding) and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` when the key is encrypted.
- Artifacts: the NSIS/MSI updater packages plus their `.sig` files and
  `latest.json`.
- Verification: `khem-release-trust` checks each Windows platform entry in
  `latest.json` against the embedded public key and a **required**
  `SHA256SUMS.txt` before the draft release is published. The artifact URL must
  stay inside the KHEMNORA GitHub release channel.
- Rejection matrix: missing key, malformed key, wrong public key, tampered
  artifact, invalid signature, unsigned payload, version mismatch, missing
  artifact, non-HTTPS URL, URL outside the release channel, missing checksum
  and checksum mismatch (`apps/desktop/src-tauri/tests/release_trust.rs`,
  `tests/release_trust_cli.rs`, `tests/updater_signature.rs`,
  `tests/updater_download.rs`).
- Local evidence: `KHEMNORA_0.4.19_x64-setup.exe` was signed with the real
  updater key. `khem-release-trust` accepted it and rejected a flipped byte, a
  wrong version, a non-channel URL and a missing signature. The private key was
  passed by path, never printed. The same package run Authenticode-signed the
  MSI and NSIS installer first, and the updater signature still verified, which
  confirms the required ordering.
- `scripts/build-updater-manifest.ps1` builds `latest.json` from an existing
  `.sig` for reproducible local verification. It never reads the private key.
- Never print, commit, upload or paste the private key. A temporary key used
  for local experiments must be labelled TEST ONLY and destroyed; it is never
  the production key.

## Authenticode (Windows executable/installer)

- Certificate: publicly trusted OV or EV code-signing certificate with the
  Code Signing EKU, an exportable-or-store-backed private key and a validity
  period that covers the release. An EV certificate may require a hardware
  token, which a CI runner cannot access without a signing service.
- Tool: `signtool.exe` from the Windows SDK.
- Timestamping: RFC 3161 (`/tr <url> /td SHA256`). Without a timestamp the
  signature expires with the certificate. A reachable timestamp authority is
  required.
- Local support: `scripts/sign-windows.ps1` signs files from the current
  user's certificate store by thumbprint (`KHEMNORA_SIGNING_THUMBPRINT`,
  `KHEMNORA_TIMESTAMP_URL`). `scripts/verify-windows-signature.ps1` checks the
  signer, optional timestamp and optional trusted chain.
  `scripts/sign-tauri-bundle.ps1` is the Tauri `signCommand` entry point.
  `scripts/signing-lib.ps1` finds `signtool.exe` in the Windows SDK or the App
  Certification Kit.
- CI secret names: a base64 PFX in `WINDOWS_SIGNING_PFX_BASE64`, its password in
  `WINDOWS_SIGNING_PFX_PASSWORD`, and `KHEMNORA_TIMESTAMP_URL` plus an optional
  expected `KHEMNORA_SIGNING_THUMBPRINT` as repository variables.
  `scripts/import-signing-certificate.ps1` imports the PFX into the ephemeral
  runner store and deletes the temporary file; the certificate is removed after
  the workflow.
- Workflow enforcement: a tagged release fails unless the PFX secrets and
  timestamp URL are configured. `KHEMNORA_ALLOW_UNSIGNED_RELEASE=true` is the
  explicit, documented opt-out for a deliberate non-production build; such a
  release is never described as production-trusted.
- Ordering: Authenticode must be applied **before** the updater signature is
  generated. Signing the installer afterwards would invalidate the updater
  `.sig`, so the release pipeline must build bundles, sign them, then generate
  updater artifacts.
- Expiry and renewal: record the certificate expiry in the release checklist;
  renew before it lapses and re-sign the final artifacts. A timestamp keeps old
  releases verifiable after expiry.
- Local evidence: a self-signed `CN=KHEMNORA` development certificate in
  `Cert:\CurrentUser\My` signed the 0.4.19 MSI and NSIS installer. Both
  signatures verified structurally against the expected thumbprint. Strict
  verification (`-RequireTimestamp -RequireTrusted`) failed closed, as it
  must: the chain is untrusted and no timestamp was obtained. On 2026-12-23 a
  probe showed `http://timestamp.digicert.com` reachable for a legacy
  Authenticode timestamp (`signtool /t` succeeded) but not for RFC 3161
  (`/tr` failed with "timestamp server could not be reached"; the HTTPS
  endpoint timed out, and Sectigo timed out on both schemes). A reachable
  RFC 3161 timestamp authority is still required.
- Current status: **BLOCKED** for production - no publicly trusted
  certificate and no reachable RFC 3161 timestamp authority. Local installers
  carry only a self-signed development signature; the updater packages are
  minisign-signed.

## Development signing vs production signing (0.4.20)

| Aspect | Development | Production |
| --- | --- | --- |
| Certificate | Self-signed `CN=KHEMNORA` in the user store | Publicly trusted OV/EV code-signing certificate |
| Timestamp | Usually absent (no reachable TSA) | Required RFC 3161 timestamp |
| Trust result | `UntrustedRoot`/`UnknownError` | `Valid` with a trusted chain |
| Updater signature | Real key when supplied locally | Required CI secret, never in Git |
| Readiness status | **PARTIAL** | **BLOCKED** until all prerequisites exist |

A self-signed development signature is never accepted as proof of production
trust. The readiness gate reports it as **BLOCKED**, not PASS, and Production
mode fails closed. The signing helper refuses to sign at all when no
certificate thumbprint is configured (`scripts/sign-windows.ps1`, verified by
the gate). PFX files, private keys and passwords must stay outside the
repository and must never be logged.

0.4.20 local evidence: `KHEMNORA_0.4.20_x64_en-US.msi` and
`KHEMNORA_0.4.20_x64-setup.exe` were produced without Authenticode signatures
and without updater `.sig` files (no signing key in this session). The
`khem-release-trust` matrix against the existing signed 0.2.1 manifest and
artifact accepted the valid pair and rejected a flipped artifact byte, a
modified manifest signature, a wrong version, an HTTP URL, a modified checksum,
a missing signature and a wrong trusted key: 14 passed, 0 failed, 2 runtime
checks blocked.

## Fail-closed release flow

1. `.github/workflows/release.yml` validates the tag, version files and
   CHANGELOG section.
2. `scripts/verify-release-trust.ps1 -RequireSigningKey` refuses to build when
   the updater secret is missing or malformed.
3. The Authenticode step imports the PFX, derives the signer thumbprint and
   passes a Tauri config override whose `signCommand` signs each installer
   during bundling. Unless `KHEMNORA_ALLOW_UNSIGNED_RELEASE=true` is set, a
   missing PFX, password or timestamp URL stops the workflow.
4. `tauri-action` builds and uploads a **draft** release. Tauri creates the
   updater `.sig` after `signCommand`, so the updater signature covers the
   Authenticode-signed installer.
5. The workflow downloads the draft assets and verifies Authenticode
   (signer, timestamp and trusted chain) with
   `scripts/verify-windows-signature.ps1`.
6. It then builds `khem-release-trust`, verifies every updater signature and
   checksum, uploads `SHA256SUMS.txt` and only then publishes the draft.
7. Any failure leaves the release as a draft; nothing becomes public. The
   imported certificate is removed in an `always()` step.

The workflow has not been executed on GitHub Actions in this environment:
no tag was created, and the GitHub repository secrets/variables cannot be
inspected from this machine. The verifier and the rejection matrix were
executed locally.
