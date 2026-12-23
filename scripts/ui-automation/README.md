# Packaged desktop UI Automation

Drives the real Tauri desktop executable through Windows UI Automation
(WebView2 exposes the React interface as an accessibility tree). It is not a
browser test: the app under test is the packaged release binary.

## Prerequisites

- Windows with WebView2 (installed with KHEMNORA).
- A release desktop build: `scripts/package-windows.ps1 -SkipTests -NoBundle`.
- A debug CLI for seeding and vault checks: `cargo build -p khemnora-cli`.

## Run

```powershell
# Seed a temporary vault and record the ids in seed.json.
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/ui-automation/seed.ps1

# Drive the packaged app and write packaged-report.txt plus screenshots.
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/ui-automation/packaged-tests.ps1
```

Both scripts default to `%TEMP%\khem-uia-v0415` and the repository's
`target\...` binaries. Pass `-Vault`/`-OutputDir`, `-Exe` or `-Khem` to change
that. The report lists every check with PASS or FAIL; the script exits non-zero
on any failure.

## What is covered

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
