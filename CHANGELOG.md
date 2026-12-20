# Changelog

All notable changes to KHEMNORA are recorded here. The version heading must
match `apps/desktop/src-tauri/tauri.conf.json`; the release workflow refuses a
tag that does not.

## [Unreleased]

## [0.2.0-1] - 2026-12-20

First Beta of the 0.2 desktop release. It includes the signed GitHub update
channel and supervised Windows update rollback. Stable users stay on 0.1.0.

### Added

- Supervised Windows updates: a hashed pre-update snapshot, an independent
  supervisor process, startup health and stabilization checks, automatic
  binary rollback, `RunOnce` resume after a reboot, transaction locking and
  retry-loop prevention.
- `khem recovery app status|history|resume|rollback|clear` for inspecting and
  recovering application binaries without touching the vault.

### Changed

- The updater downloads and verifies the signed package first, prepares the
  rollback transaction, and only then starts the installer. If rollback cannot
  be prepared, the update is refused instead of installed unprotected.

## [0.1.0] - 2026-12-19

- Initial Windows release: local-first memory and knowledge vault (SQLite,
  FTS5, graph, hybrid retrieval, context assembly, handoff), `khem` CLI, MCP
  server, Agent API, and the Tauri 2 + React desktop Knowledge OS.
- Verified backups with a preserving restore workflow, forward-only migrations
  with integrity checks, Thai bigram FTS matching, and merge provenance
  preservation.
