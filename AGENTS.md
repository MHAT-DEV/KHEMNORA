# Agent Instructions

Before building or changing any desktop UI, read `DESIGN.md`.

Project conventions:

- Frontend: `apps/desktop/src` (React + TypeScript + Vitest).
- Rust Tauri backend: `apps/desktop/src-tauri/src`; shared crates in `crates/`.
- UI quality gate: `apps/desktop/src/ux-quality.test.ts` runs with the
  desktop Vitest suite.
- Pending user-taste rules from Learn Taste are tracked in
  `docs/UX_UI_TASTE_PROPOSALS.md`. Do not mark them approved without the
  user's explicit confirmation.
- Official Learn Taste skill is installed at `skills/learn-taste/SKILL.md`.
