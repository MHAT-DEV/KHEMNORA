# Desktop appearance, language and updates

The desktop app is Tauri 2 + React + TypeScript. Preferences live in the webview
`localStorage` (not the vault), so they survive restarts and never modify
authoritative knowledge.

## Vault access

The desktop backend opens the same vault as the CLI, including encrypted vaults.
It unlocks through the OS credential store automatically; when that entry is
unavailable, set `KHEMNORA_MASTER_KEY` or `KHEMNORA_RECOVERY_KEY` before
launching. The GUI has no recovery-key prompt yet, and it never receives a key
over the webview boundary.

## Brand assets

- Master emblem: `apps/desktop/src-tauri/icons/khemnora-icon.svg` (geometric
  scarab/tree/core, no typography).
- Windows executable and installers: `icons/icon.ico` (multi-size, 16-256) plus
  `icons/32x32.png`, `icons/128x128.png`, `icons/128x128@2x.png`; macOS:
  `icons/icon.icns`; Linux/desktop: `icons/icon.png`.
- UI copy: `src/assets/khemnora-icon.svg` (imported by the sidebar brand mark,
  splash and About card); `public/khemnora-icon.svg` is the HTML favicon.
- Tauri bundle metadata (publisher, copyright, category, descriptions) lives in
  `tauri.conf.json`. The executable, taskbar, installer and shortcuts all use the
  same ICO through the Tauri bundler.

## Theme

Modes: `light`, `dark`, `system` (default). Stored as `khemnora.theme`.

- `src/theme.tsx` owns the mode, resolves `system` through
  `prefers-color-scheme`, listens for live Windows appearance changes and
  applies `data-theme` plus `color-scheme` to `<html>`.
- `index.html` applies the stored theme before first paint, preventing a flash
  of the wrong theme.
- `src/styles.css` defines one token set for dark and one for light
  (`--bg`, `--text`, `--accent`, status colors, code surfaces, overlays). Page
  CSS uses those tokens; no page has its own theme switch.
- Graph nodes, code blocks, inputs, badges, notices, tooltips/overlays and the
  native window chrome follow the same resolved theme.
- Font stacks include Thai and CJK fallbacks (Leelawadee UI, Noto Sans Thai,
  Yu Gothic UI, Malgun Gothic, Microsoft YaHei UI, Noto Sans CJK).

Dark is graphite/charcoal with a restrained cyan accent; the brand mark keeps
the antique-gold heritage accent. Light is a neutral, higher-contrast surface
set with a darker cyan accent for readable interaction states.

## Language

Settings: `en`, `th`, `ja`, `ko`, `zh-CN`, `es`, `de`, `fr`, `system` (default).
Stored as `khemnora.language`.

- `src/i18n/index.tsx` resolves `system` from `navigator.languages` (the Windows
  display language in WebView2), matching `th`, `ja`, `ko`, `zh-CN`/`zh-Hans`,
  `es`, `de`, `fr` and `en`. Unsupported languages, including Traditional
  Chinese, fall back to English.
- English is the source language in `src/i18n/messages/en/`. Each other locale
  is one file (`th.ts`, `ja.ts`, ...). Missing keys fall back to English.
- Keys are semantic and stable (`settings.updates.check`, `common.cancel`), not
  source sentences.
- Interpolation uses `{name}`; numbers inside messages are formatted with the
  active locale. `tp()` selects `Intl.PluralRules` categories
  (`key.one`, `key.other`, ...) with an `.other` fallback.
- `date`, `dateTime`, `number` and `list` helpers wrap `Intl.DateTimeFormat`,
  `Intl.NumberFormat` and `Intl.ListFormat`.
- Technical identifiers, ids, paths, command names, enum values, backend error
  text and user-created knowledge content are never translated.

To add a language: add its code to `Language`, `LOCALES`, `LANGUAGES` in
Settings, create `messages/<code>.ts`, and add the option label key. Missing
keys are reported by `missingTranslations(language)`.

## Updates

See [`UPDATES.md`](UPDATES.md). Channel and automatic-check preferences are
stored as `khemnora.update.channel`, `khemnora.update.auto` and
`khemnora.update.lastCheck`. Installation requires explicit user action; the
signed updater is the only install path.
