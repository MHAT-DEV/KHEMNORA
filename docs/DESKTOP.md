# Desktop appearance, language and updates

The desktop app is Tauri 2 + React + TypeScript. Preferences live in the webview
`localStorage` (not the vault), so they survive restarts and never modify
authoritative knowledge.

## Vault access

The desktop backend opens the same vault as the CLI, including encrypted vaults.
It unlocks through the OS credential store automatically; when that entry is
unavailable, set `KHEMNORA_MASTER_KEY` or `KHEMNORA_RECOVERY_KEY` before
launching, or enter the recovery key in the first-launch/unlock screen. The
webview receives a recovery key only from the one-time creation result; it never
reads the master key.

First launch shows a setup screen instead of creating a vault: create an
encrypted vault (primary), open an existing one, unlock a locked one, convert a
legacy plaintext vault or run recovery. Plaintext creation is an advanced path
with explicit confirmation. See [`FIRST_LAUNCH.md`](FIRST_LAUNCH.md).

If the vault cannot be inspected or opened, the shell shows a dedicated recovery
view instead of an empty workspace: it states that the data was not changed,
suggests closing other KHEMNORA processes, offers a retry and keeps the raw
error behind a technical-details disclosure. It never attempts a repair or an
unlock without the user's action.

## Window behavior

The desktop uses one frameless native window with a custom titlebar.

- **Geometry persists** across launches in
  `%APPDATA%\dev.khemnora.desktop\window-state.json` (normal bounds, maximized
  state, last monitor name). A saved position on a disconnected or resized
  display is clamped back on-screen; invalid coordinates are recentered on the
  primary monitor. See
  [`../WINDOW_STATE_AND_DISPLAY_ARCHITECTURE.md`](../WINDOW_STATE_AND_DISPLAY_ARCHITECTURE.md).
- **Windows 11 Snap Layouts** work from the maximize button through a native
  `HTMAXBUTTON` hit test. The flyout itself needs one manual visual check; the
  hit test and maximize/restore handling are validated natively.
- **DPI and monitors**: layout is CSS pixels, resize handles are native, and
  only the Snap rectangle is converted to physical pixels. 100% scaling was
  tested on hardware; other scales and multi-monitor setups are covered by
  unit tests only.
- **Shared interaction surfaces** (menu, context menu, tooltip, popover,
  dropdown) are keyboard accessible, restore focus, dismiss on Escape, and
  respect reduced motion. See
  [`../SHARED_INTERACTION_COMPONENTS.md`](../SHARED_INTERACTION_COMPONENTS.md).

## Information architecture

Navigation follows user goals, not internal modules:

- **Home** - overview, search readiness, quick actions, recent activity.
- **Knowledge** - memories, spaces (spaces, collections, memberships, tags,
  saved views), documents and projects.
- **Search** - knowledge discovery with hybrid, keyword-only or meaning-only
  modes, and the context builder.
- **Connections** - entities and their relationships.
- **Activity** - recent changes and the audit log.
- **Settings** - General, Language & appearance, Knowledge storage (including
  the local embedding provider, model status and vector rebuild), Security &
  encryption, Backup & recovery, Updates, External AI connections, Advanced &
  diagnostics.

Integrations (MCP, CLI, system health) live under Settings → External AI
connections. Technical detail is folded into disclosures or Advanced settings;
no capability was removed.

Home shows a first-run card while the vault is empty, leading to Knowledge or
Search. The last visited page is stored in `localStorage` and restored on the
next launch; a page that no longer exists falls back to Home.

The titlebar bell opens the Notifications inbox with an unread badge; important
entries also appear as non-blocking toasts. See
[`NOTIFICATIONS.md`](NOTIFICATIONS.md) for the lifecycle, policy and settings.

## Live synchronization

The desktop stays current without navigation or a refresh button:

- Writes from the desktop publish typed events only after the backend command
  succeeds. Events carry a resource, an id, the entity revision when known and
  the active vault.
- An event bus (`src/events.ts`) de-duplicates by event id and drops stale
  revisions per resource. Views subscribe with `useEventVersion` and reload
  from the backend, the authoritative state.
- The CLI, MCP servers, indexers and maintenance tasks are separate processes.
  A bounded watcher (`components/VaultSync.tsx`) compares an opaque vault
  revision (`vault_revision` command: audit head, row counts and SQLite
  `data_version`) every 5 seconds, pauses while the window is hidden, and
  checks immediately on focus. A changed digest publishes one
  `vault.changed` event and all subscribed views reload.
- Edits carry the revision they started from. If another process saved a newer
  revision, the backend rejects the write with a conflict instead of
  overwriting it; the dialog keeps the draft and offers an explicit reload.

See [`../REALTIME_ARCHITECTURE_REPORT.md`](../REALTIME_ARCHITECTURE_REPORT.md)
for guarantees, acceptance results and limits (external changes appear within
one interval, not instantly).

## Interaction patterns

- **Dialogs** keep a workflow and its result together (capture, edit,
  connection credentials). Validation failures keep the dialog and all values.
- **Toasts** (bottom-right) report success, information, warnings and errors,
  auto-dismiss, can be dismissed manually, and support actions. Security
  warnings can stay until dismissed.
- **Confirmations** are required for archive, permanent delete, credential
  rotation and revocation; Cancel is focused first.
- **Discard protection**: closing an add/edit dialog with typed changes asks
  first; a clean dialog closes silently.
- **Loading states** carry `role="status"` and polite live announcements, so a
  slow vault or model load is reported rather than looking frozen.
- **Side panels** show knowledge details without losing the list position.
- One-time credentials are shown inside the creating dialog, can be copied,
  and are never stored.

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
  is one file (`th.ts`, `ja.ts`, ...). Missing keys fall back to English;
  `messages/fallbacks.ts` fills them at build time so every locale stays
  complete without duplicating English text. Thai is translated for every key.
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

## Integrations

Integrations is reached from **Settings → External AI connections** and has
three tabs: MCP, CLI and System health.

![MCP tab](screenshots/integrations-mcp-th.png)
![CLI tab](screenshots/integrations-cli-th.png)
![System health](screenshots/system-health-th.png)

Redesigned workflows: ![Knowledge](screenshots/redesign-knowledge.png)
![Capture dialog](screenshots/redesign-capture-dialog.png)
![Created memory and side panel](screenshots/redesign-memory-created.png)
![CLI change reflected live](screenshots/redesign-cli-live-update.png)
![Settings](screenshots/redesign-settings.png)

### MCP management

The MCP tab shows the real server facts: `stdio` transport, the endpoint
(`<khem executable> mcp`), the protocol revision, the CLI version, the tool
catalogue and the client summary. The supervised session runs
`<khem executable> --vault <open vault> mcp` so it always serves the vault shown
in the desktop.

- **Client identities** are created with a name, a capability set and an
  optional expiry and task scope. Capabilities are `read`, `search`, `create`,
  `update`, `delete` and `admin`; the presets are least-privilege starting
  points, not hidden grants.
- **Credentials are shown once.** Creation and rotation return the token to the
  webview for display. The backend never stores it, the frontend keeps it only
  in component memory, and it is gone when the panel is dismissed or the page
  is left. After that, rotate the token to get a new one.
- **Rotation** invalidates the previous token immediately, including open
  sessions. **Revocation** is permanent and requires an explicit confirmation.
  **Capability changes** apply on the next operation.
- **Configuration generator** builds `mcpServers` (Claude Desktop/Cursor) or
  `servers` with an explicit `stdio` type (VS Code) from the actual CLI path,
  `args: ["mcp"]` and the token in `KHEMNORA_MCP_TOKEN`. It never invents a URL
  or a network transport. The generated text contains a secret and is labelled
  as such; regenerate it after rotation.
- **Local server session** starts one supervised `khem mcp` process with a
  pasted client token, completes `initialize` and `tools/list`, keeps bounded
  redacted logs, and stops the process on request or app exit. This is a
  diagnostic session: normal MCP clients start their own stdio server.
- MCP settings store only non-secret defaults (capability preset and expiry) in
  `mcp-settings.json` next to the vault.

To connect a client, create a client with the smallest capability set, copy the
generated configuration into the client's MCP configuration, and restart that
client. To disconnect, revoke the client in the MCP tab; deleting the client's
configuration alone does not invalidate a copied token.

### CLI integration

The CLI tab never assumes the CLI is installed because a portable binary exists
in the repository. Discovery checks, in order: `KHEMNORA_CLI_PATH`, the managed
directory (`%APPDATA%\KHEMNORA\bin`), the CLI bundled with the MSI
(`<install>\binaries\khem.exe`), every PATH directory, then development output
directories.

- The executable path, reported version, source, managed install, user PATH
  state, resolved PATH entry and duplicate PATH entries are shown.
- **Install CLI** copies a discovered `khem` into the managed directory after
  running `--version` on both the source and the copy.
- **Add to PATH** appends only the managed directory to the current user's PATH
  (`HKCU\Environment`). Existing entries are preserved exactly and an equivalent
  entry is never added twice. The previous value is saved to
  `cli-path-backup.json` before the first change.
- **Remove from PATH** removes only entries equivalent to the managed
  directory. Later unrelated entries are untouched. This is the rollback path.
- **Verify in PowerShell** spawns a new `powershell.exe` with the PATH a new
  session would get from the registry, resolves `khem` and runs `--version`.
  Existing terminals keep their old environment until reopened.

### System health

The health tab is composed from live results, not configuration guesses:

| Area | Source |
| --- | --- |
| Application version, executable, install directory | Desktop process |
| Installation in a temporary directory | Executable path |
| Vault location, schema version | Open vault |
| Encryption and unlock state | Vault store/envelope |
| Database integrity | SQLite quick check |
| FTS and vector coverage | Live index counts vs memories |
| Retrieval | Bounded hybrid-search smoke query |
| ANN status and fallback | ANN metadata and consistency |
| Backup status | Backup/preserved files next to the vault |
| Audit chain | Chain verification with the in-process audit key |
| MCP service, clients, executable | MCP module |
| CLI availability, PATH, duplicates, fresh-session verification | CLI module |

Every check is `healthy`, `warning`, `failed` or `unavailable`, with a
short explanation and an actionable next step where one exists.

## Knowledge Explorer and supersession undo

The Knowledge area's **Explore** tab is read-only. Entity clusters list how
many active memories each entity connects. Selecting one shows its memories and
related entities, with paging for the memory list. Inspecting a memory loads
related knowledge with the same bounded scan shown in the Quality tab: the
report states how many memories were scanned, how many the vault holds and how
many were omitted. **Why connected** runs a bounded memory-to-memory search and
prints every step with the stored edge that reached it (memory-entity link,
entity relationship with direction and confidence, or memory link). **Open**
navigates back to the original memory record.

The **Claims** tab browses stored assertions with a status filter. Selecting a
claim shows its supersession chain, the previous and current versions, pair
classification (relation, temporal relation, scope/unit/polarity/object
compatibility and reasons), attached evidence and confidence. **Undo
supersession** is available only for a superseded claim with a recorded
replacement; it asks for confirmation and an optional reason. The backend
refuses an invalid or already-reversed undo, and the old claim is never
deleted.

The **Entity review** tab lists entities and their aliases. It can add an alias,
remove one after confirmation, and show alias-aware identity candidates with
their match kind and reasons. **Preview merge** shows the exact effects,
preserved state and conflicts before any proposal exists. A merge follows
propose → approve → apply; apply and revert both require a second confirmation.
Different entity types are refused, and revert restores the recorded snapshot
only when the target has not changed.

The Quality tab keeps a supersession decision after **Mark superseded**. The
**Undo supersession** action opens a confirmation dialog; only after confirming
does it remove the `supersedes` link and the review decision. Both memories,
their revisions, sources and the audit history stay. Cancelling changes
nothing.

## Packaging and installed application

The Windows package (`scripts/package-windows.ps1`) builds the CLI and copies
it into `apps/desktop/src-tauri/binaries/khem.exe` before the Tauri build.
`tauri.conf.json` ships it as a resource, so the MSI installs both
`khemnora-desktop.exe` and `binaries/khem.exe`. The desktop resolves the
resource at runtime and can install it into the managed directory.

Version 0.2.1 is a patch release; the v0.2.0 tag and its published artifacts are
not modified.

The desktop data directory is `%APPDATA%\KHEMNORA`, outside the install
directory. MSI upgrades replace binaries only; the vault, client records,
settings and backups stay in place. Uninstalling does not delete the vault.
