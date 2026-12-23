# Release evidence

`scripts/release/check-readiness.ps1` reads these optional reports from this
directory:

- `isolated-lifecycle-report.json` - produced by
  `scripts/installer/isolated-lifecycle.ps1` in a disposable Windows
  environment.
- `updater-lifecycle-report.json` - produced by
  `scripts/installer/updater-lifecycle.ps1` in a disposable Windows
  environment with a published signed update manifest.

Reports are not committed by default: they contain machine paths and session
details. Copy a report here only when it is intended as committed evidence for
a specific readiness decision, and never edit a report to change a status.
Missing reports are reported as **BLOCKED**, never as PASS.
