# Packaged desktop UI Automation

Drives the real Tauri desktop executable through Windows UI Automation
(WebView2 exposes the React interface as an accessibility tree). It is not a
browser test: the app under test is the packaged release binary.

## Prerequisites

- Windows with WebView2 (installed with KHEMNORA).
- A release desktop build: `scripts/package-windows.ps1 -SkipTests -NoBundle`.
- A debug CLI for seeding and vault checks: `cargo build -p khemnora-cli`.

A plain `cargo build --release` is not a packaged desktop build: the resulting
`target\release\khemnora-desktop.exe` can point at the Tauri dev URL and show no
workspace. Use the output of `scripts/package-windows.ps1`, or pass `-Exe` with
the MSI payload executable that `installer-validation.ps1` extracts.

## Run

```powershell
# Seed a temporary vault and record the ids in seed.json.
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/ui-automation/seed.ps1

# Drive the packaged app and write packaged-report.txt plus screenshots.
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/ui-automation/packaged-tests.ps1

# Packaged first launch from the MSI payload (safe administrative extraction).
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/ui-automation/installer-validation.ps1

# Entity review: aliases, merge preview/proposal/apply, restart, revert.
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/ui-automation/entity-review.ps1

# Restart persistence (uses RandomNumberGenerator.Fill, so run with pwsh).
pwsh -NoProfile -ExecutionPolicy Bypass -File scripts/ui-automation/restart-persistence.ps1
```

Both scripts default to `%TEMP%\khem-uia-v0415` and the repository's
`target\...` binaries. Pass `-Vault`/`-OutputDir`, `-Exe` or `-Khem` to change
that. The report lists every check with PASS or FAIL; the script exits non-zero
on any failure.

## What is covered

- First launch: setup instead of an empty workspace, encrypted creation,
  one-time recovery key, restart, store/search and vault verification.
- Entity review: alias add/remove, candidate discovery, preview, proposal,
  approval, confirmed merge, restart history and confirmed revert, with database
  and audit verification after each direction.
- Knowledge Explorer: entity clusters, entity-memory paging, related-knowledge
  paging, connection paths with stored-edge evidence, entity-to-entity
  traversal, disconnected search, empty related state, opening the memory.
- Theme: light and dark screenshots are compared by measured brightness.
- Layout: the window is resized narrow and the explorer must stay usable.
- Supersession undo: confirmation text, cancel keeps the link, confirm removes
  only the link and decision, and the memories, revisions, sources, database and
  audit chain are verified afterwards through the CLI.

Native OS dialogs (file pickers, credential prompts) are outside the WebView2
accessibility tree and are not covered.
