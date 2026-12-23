# Release signing and trust chain

Status in this environment (2026-12-23): updater signing credentials are
**absent**, Authenticode is **not configured**, and no release is authorized.
The verification code and fail-closed workflow are implemented and tested; no
signed artifact is claimed.

## Updater signing (Tauri / minisign)

- Tool: Tauri CLI v2 (`npm run tauri -- signer ...`) with the updater plugin.
- Private key: minisign secret key held outside the repository. The public key
  is `plugins.updater.pubkey` in `apps/desktop/src-tauri/tauri.conf.json`.
- CI secrets: `TAURI_SIGNING_PRIVATE_KEY` (key material or its base64
  encoding) and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` when the key is encrypted.
- Artifacts: the NSIS/MSI updater packages plus their `.sig` files and
  `latest.json`.
- Verification: `khem-release-trust` checks each Windows platform entry in
  `latest.json` against the embedded public key and a generated
  `SHA256SUMS.txt` before the draft release is published.
- Rejection matrix: missing key, malformed key, wrong public key, tampered
  artifact, invalid signature, unsigned payload, version mismatch, missing
  artifact, non-HTTPS URL, missing checksum and checksum mismatch
  (`apps/desktop/src-tauri/tests/release_trust.rs`,
  `tests/updater_signature.rs`, `tests/updater_download.rs`).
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
- Local support: `scripts/sign-windows.ps1` signs files from the current user's
  certificate store by thumbprint (`KHEMNORA_SIGNING_THUMBPRINT`,
  `KHEMNORA_TIMESTAMP_URL`) and verifies signer and timestamp afterwards.
- CI secret names (when a certificate is available): a base64 PFX in
  `KHEMNORA_SIGNING_PFX`, its password in `KHEMNORA_SIGNING_PFX_PASSWORD`, and
  the timestamp URL as a repository variable.
- Ordering: Authenticode must be applied **before** the updater signature is
  generated. Signing the installer afterwards would invalidate the updater
  `.sig`, so the release pipeline must build bundles, sign them, then generate
  updater artifacts.
- Expiry and renewal: record the certificate expiry in the release checklist;
  renew before it lapses and re-sign the final artifacts. A timestamp keeps old
  releases verifiable after expiry.
- Current status: **BLOCKED** - no certificate, no timestamp authority
  confirmation. Local installers are unsigned.

## Fail-closed release flow

1. `.github/workflows/release.yml` validates the tag, version files and
   CHANGELOG section.
2. `scripts/verify-release-trust.ps1 -RequireSigningKey` refuses to build when
   the updater secret is missing or malformed.
3. `tauri-action` builds and uploads a **draft** release.
4. The workflow downloads the draft assets, builds `khem-release-trust`,
   verifies every updater signature and checksum, uploads `SHA256SUMS.txt` and
   only then publishes the draft.
5. Any failure leaves the release as a draft; nothing becomes public.

The workflow has not been executed on GitHub Actions in this environment
because no tag or signing secret exists. The verifier and the rejection matrix
were executed locally.
