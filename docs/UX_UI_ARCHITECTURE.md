# KHEMNORA v0.5.1 UX/UI Architecture

## Existing architecture preserved

- React 18 + TypeScript + Vite frontend in `apps/desktop/src`.
- Tauri 2 Rust commands in `apps/desktop/src-tauri/src`.
- Shared design tokens from `apps/desktop/src/styles.css`; page styles in
  `pages/workspace.css`.
- Existing reusable primitives: `PageHeader`, `Card`, `Field`, `Button`,
  `Badge`, `Notice`, `ErrorBanner`, `Loading`, `EmptyState`, `Dialog`,
  `ConfirmDialog`.
- Existing global infrastructure: `ThemeProvider`, `LanguageProvider`,
  `MotionProvider`, `ToastProvider`, `NotificationsProvider`,
  `UpdateProvider`.

No frontend framework or state library was replaced.

## Navigation

Top-level pages remain registered in `apps/desktop/src/App.tsx`; changing
them would break stored page IDs and existing tests, so this pass focuses on
the Settings workflow where the reported usability defects live.

Settings now uses grouped vertical navigation:

```
Application      General · Language & appearance · Notifications
AI and knowledge AI models · Retrieval & index
Vault            Knowledge storage · Security & encryption · Backup & recovery
System           Updates · External AI connections · Advanced & diagnostics
```

- `role="tablist"` with vertical orientation, `role="tab"` buttons and one
  `role="tabpanel"` linked by `aria-labelledby`.
- Roving `tabIndex` plus ArrowUp/Down/Left/Right, Home and End.
- Collapses to wrapped groups below 900px.
- `SETTINGS_TAB_GROUPS` is the single source of truth for categories.

## Settings page structure

| Category | Owns | Does not own |
| --- | --- | --- |
| General | About, AI status, capability panel, API key status | Notifications, vault storage, model paths |
| Language & appearance | Theme, motion, language | Notifications |
| Notifications | Toast switch and category preferences | Other general settings |
| AI models | Embedding model status, online model finder trigger, manual path fallback, Local Model Library, generation panel | Vault storage, index rebuild, benchmark |
| Retrieval & index | Reindex controls, retrieval benchmark | Vault info, model setup |
| Knowledge storage | Vault metadata, runtime component health, migration status | Index actions, embedding setup |
| Security / Backup / Updates / Connections / Advanced | Existing focused cards, unchanged | Unrelated settings |

A top-level note states "Changes on this page apply immediately." Short
forms do not add redundant Save buttons.

## Reusable interaction patterns

### Contextual feedback

| Trigger | Pattern | Placement |
| --- | --- | --- |
| Item-level action (select/import/apply model) | `Notice` (`status`/`alert`) | Inside the selected item detail panel, after the action buttons |
| Scan / picker failure | `Notice tone="bad"` | Directly under scan controls, above the model list |
| Picker cancelled | `Notice tone="info"` | Near scan controls |
| Long import | status text + `role="progressbar"` | Between actions and result in detail panel |
| Global/background events | Toast + Notifications inbox | Global chrome (unchanged) |

`Notice` sets `role="alert"` for `bad` and `role="status"` otherwise.

### Forms

- Every control has a `Field` label and optional hint. Placeholder text is
  never the only label.
- Advanced/expert input sits inside `<details class="advanced-disclosure">`.
- Errors render in the same panel as the action that produced them.
- Immediate-save settings state their behavior once at the category level.
- One primary action per action group; secondary actions use `ghost`.

### Model management workflow

```
Browse files… / Choose folder… / folder path fallback
        ↓ backend: model_browser_pick (native Windows dialog) or scan
Scan folder (model_browser_scan)
        ↓ lists .gguf + known unsupported model formats
Select model row
        ↓ detail panel shows format, size, location, status
Validate (GGUF magic header, duplicate fingerprint, managed-dir check)
        ↓
Add to model library (model_browser_import; copy + progress event)
        ↓ managed models directory
Use for embeddings (embedding_configure) or Use for generation (generation_select_model)
        ↓ inline result near the same detail panel
Current model status refreshed
```

Backend guarantees:

- Only `.gguf` files with a valid `GGUF` header are imported.
- Unsupported formats are listed with a reason and cannot be imported.
- Duplicate content is detected with a bounded SHA-256 fingerprint of size
  plus first/last 64 KiB, compared against the managed model folder and
  other scanned files.
- Import copies to a temporary file and renames atomically; it never
  overwrites an existing managed model.
- Scanning is bounded (depth 3, 200 model files, 400 folders, no symlink
  traversal) and reports `truncated`.
- Scanning and copying run on `spawn_blocking`; progress is emitted on
  `model-import://progress`.

## Accessibility

- Settings tablist keyboard navigation and focus-visible outline.
- Model rows are buttons with `aria-pressed`; lists have labels.
- Progress has accessible min/max/now and name.
- Detail panel is a labelled `<section>`.
- Existing Dialog focus trap/restore is unchanged.
- Colors and spacing use theme tokens; raw hex is prohibited in UI TSX.

## Motion and resizing

No new decorative motion was added. Progress bar updates only on real
progress; reduced-motion rules from `ui-system.css` still govern global
animations. Settings sidebar becomes a wrapped flow below 900px.
