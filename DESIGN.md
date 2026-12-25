# KHEMNORA Design Rules

**Read this before creating or changing any desktop UI.**

This file is the concise, authoritative design contract for `apps/desktop`.
The full token tables and legacy product specification live in
`docs/DESIGN_SYSTEM.md` and `docs/PRODUCT_DESIGN_SPEC.md`.

## Rule status

The Learn Taste workflow was installed at `skills/learn-taste/SKILL.md`.
User-expressed corrections from the v0.5.1 brief were collected and proposed
in `docs/UX_UI_TASTE_PROPOSALS.md`. Permanent approval was not obtainable in
the autonomous session, so **all Learn Taste candidate rules remain pending
user approval**. They are not marked approved.

The rules below are either the established project design system or
v0.5.1 task requirements the user explicitly requested. Future agents must
apply them and still obtain approval before promoting pending candidates to
permanent taste rules.

## Information architecture

- Settings use the grouped vertical navigation defined by
  `SETTINGS_TAB_GROUPS` in `apps/desktop/src/pages/Settings.tsx`.
- Each Settings category owns one task area. Do not mix vault storage, index
  rebuilds, embedding setup and generation in one tab.
- A Settings tab renders at most four `<Card>` sections. Prefer moving a new
  concern into its own category over appending another card.
- Manual path or expert entry is allowed only as a secondary fallback inside
  an advanced disclosure (`<details className="advanced-disclosure">`).

## Model management

- Local model discovery is the default workflow through `LocalModelBrowser`.
- The workflow is: browse file or folder, scan, select, validate, review,
  add to the managed library, then offer **Use for embeddings** or
  **Use for generation**.
- Use the backend commands `model_browser_scan`, `model_browser_pick` and
  `model_browser_import`. Never fake discovery or validation in the frontend.
- Validate the GGUF header before import. Block duplicate registration and
  explain unsupported formats next to the selected file.
- Show import progress with a `role="progressbar"` and status text while the
  copy runs. Never block the UI without visible progress.

## Feedback and notifications

- Item-level operations show success, validation and error feedback inline,
  inside the current workflow and next to the affected item or action
  (use `Notice` or `ErrorBanner`).
- Do not use a global toast or top-of-page banner for model-level operations
  while the item and its result are in a local panel.
- Global toasts and the Notifications inbox remain for genuinely global or
  background events.
- Success (`good`), information (`info`) and failure (`bad`) states are
  visually and semantically distinct. Errors explain the recovery action.
- Critical feedback stays until the user acts or the context changes; use
  live regions (`role="status"` / `role="alert"` through `Notice`) for
  assistive technology.

## Forms and save behavior

- Use `Field` for labels and helper text. Placeholder text is never the only
  label.
- Validate near the affected control. Show server/backend errors in the same
  panel as the action that produced them.
- Settings in this app apply immediately. Tell the user with
  `settings.autoSave` instead of adding redundant Save buttons.
- Draft dialogs own their actions; long draft forms use a sticky action area.
- Button hierarchy stays consistent: one primary action per group, secondary
  actions as `ghost`, destructive actions as `danger`.

## Visual system and accessibility

- Use design tokens only (`--bg-*`, `--text-*`, `--accent*`, `--space-*`,
  `--radius-*`, `--font-*`). Do not add raw hex colors to UI TypeScript/CSS.
- Support light, dark and system themes through the existing providers.
- Use `:focus-visible` outlines on custom controls. Settings navigation is a
  keyboard-operable vertical tablist with arrow, Home and End keys.
- Respect reduced motion via the existing motion provider and CSS rules.
- Keep pages usable at narrow desktop widths; settings navigation collapses
  to a wrapped group layout at 900px.
- Do not hide essential instructions in tooltips or rely on color alone.

## Copy and terminology

- Labels name what the user gets: "Use for embeddings", "Add to model
  library", "Scan again".
- Errors state what failed and the next step. Do not blame the user.
- Keep new user-visible strings in English source messages
  (`apps/desktop/src/i18n/messages/en/`) so other locales fall back cleanly.

## Enforcement

`apps/desktop/src/ux-quality.test.ts` enforces the structural parts of these
rules. Details and limits are documented in `docs/UX_UI_QUALITY_GATE.md`.
