# KHEMNORA UX/UI Quality Gate

The gate is part of the normal desktop Vitest suite:

```powershell
cd apps/desktop
npm test
```

Primary file: `apps/desktop/src/ux-quality.test.ts`.

## Checks

| Check | Rule enforced | Why | Failure means |
| --- | --- | --- | --- |
| Settings categories | Every expected category (`general`, `appearance`, `notifications`, `models`, `retrieval`, `storage`, `security`, `backup`, `updates`, `connections`, `advanced`) renders a tab block and has a `settings.tab.<id>` English message. | Categories must stay discoverable and labelled. | Renamed/removed category or missing translation key. |
| Settings card budget | A Settings tab block contains at most four `<Card>` elements. | Guards against appending unrelated sections into one giant page; scoped to Settings where the architecture has been reviewed, not a universal limit. | Move the new concern into its own category or justify and update the gate. |
| Settings separation | `models` owns `LocalModelBrowser` + `GenerationPanel`; `retrieval` owns index + benchmark; `storage` owns vault + runtime; `notifications` owns notification preferences only; `general` does not own notifications. | Prevents the original long/mixed-tab regression. | Restore the ownership in `Settings.tsx` or the quality gate. |
| Model fallback placement | `Settings.tsx` renders `LocalModelBrowser`; `settings.embedding.pathLabel` appears inside an advanced `<details>`; primary controls are not the manual path field. | Manual path must never become the default model workflow again. | Put manual entry back in the disclosure and use the browser as primary. |
| Local browser backend use | `LocalModelBrowser.tsx` calls scan, native pick, import, offers file/folder pick, progress event and `role="progressbar"`. | Prevent fake discovery, missing native picker or missing progress feedback. | Wire the real backend command or restore progress UI. |
| Contextual feedback | `LocalModelBrowser` must not import/call toast APIs (`useToast`, `.notify(`), must render `Notice` and a labelled details panel with feedback; `GenerationPanel` success/error feedback appears before the prompt. | Model-level item feedback must stay near the affected model. | Move feedback into the detail panel instead of a global toast. |
| Immediate-save messaging | `Settings.tsx` renders `t("settings.autoSave")` and the message states changes apply immediately. | Users must know whether a Save button is needed. | Restore the note or update the save model consistently. |
| Design tokens | UI TypeScript/TSX in `pages/` and `components/` (non-test) contains no raw hex colors; new Settings/model CSS section contains no raw hex, has `:focus-visible` and a narrow-width media query. | Matches existing Light/Dark token system and keyboard/narrow-window usability. Use tokens such as `--accent`, `--bg-panel`, `--text-muted`. | Replace raw values with existing tokens. |

Component regression tests complement the static gate:

- `src/components/LocalModelBrowser.test.tsx`: validation/duplicate/
  unsupported states, inline feedback, native picker browse flow, import,
  progress/cancel/error recovery.
- `src/pages/Settings.test.tsx`: split categories, notifications tab,
  immediate-save note, keyboard tab navigation, existing theme/update flows.
- `src/components/GenerationPanel.test.tsx`: generation model selection and
  error/success surface.
- `src-tauri/src/model_browser.rs`: GGUF validation, unsupported format
  rejection, duplicate detection, atomic import, progress callback, missing
  folder errors.

## Limitations

- Static checks do not prove visual quality, contrast ratios, or every
  responsive breakpoint. Manual visual review in Tauri is still required.
- Contrast was not measured with an automated tool; existing theme tokens
  and unchanged contrast rules are relied upon.
- The gate intentionally covers `Settings.tsx` card budgets only. Other
  pages may legitimately have more cards.
- No GUI-driven end-to-end test harness is configured; native dialogs are
  verified through Rust tests and mocked JS interactions, not automated
  desktop click-through.
- `GenerationPanel` placement check is static (source order), complemented by
  behavior tests.
