# KHEMNORA - Product & UI/UX Design Specification

**Status:** design specification for the Windows desktop Knowledge OS
**Applies to:** `apps/desktop` (Tauri 2 + React + TypeScript), KHEMNORA v0.1.0 and later
**Audience:** implementing AI agents and human designers

This document defines the product identity, information architecture, screen
designs, interaction rules and design system for KHEMNORA's desktop interface.
It distinguishes what exists today from what is a design target. It does not
describe the Rust core, storage engine or CLI internals.

## Capability legend

| Marker | Meaning |
| --- | --- |
| **[S]** | Shipped in v0.1.0 and exercisable through the current UI or backend commands. |
| **[P]** | Partially shipped: the view exists, but the described depth or interaction is a target. |
| **[T]** | Design target: specified here, not implemented. Do not present it as existing. |

Current desktop surface: ten views (Dashboard, Memory Explorer, Knowledge
Browser, Search, Graph, Timeline, Context Builder, Projects, Agent Activity,
Settings), a dark theme only, an amber accent, and flat CSS in
`src/styles.css` + `src/pages/workspace.css`. The target direction below moves
to a cool-cyan accent, adds a light theme, and deepens the signature
experiences.

---

# 1. Product Identity

## 1.1 Philosophy

KHEMNORA is memory infrastructure, not a notes app. The interface should make
one thing feel inevitable: **every claim can be traced, weighed and revised.**

Three beliefs drive the design:

1. **Knowledge is evidence, not truth.** The UI shows where something came
   from, how confident it is and when it stops being valid - never a bare
   assertion.
2. **Density is respect.** Expert users work in this tool daily. Give them
   many facts per screen, ordered and quiet, rather than a sparse card
   dashboard.
3. **Local means calm.** No growth hacks, no engagement mechanics, no
   telemetry prompts. The vault is private; the interface should feel like a
   well-made instrument.

## 1.2 Visual identity

- **Mood:** archival precision meets modern instrument panel. Dark graphite
  surfaces, thin cool borders, one restrained electric-cyan accent, generous
  negative space inside dense structures.
- **Metaphor:** a lab notebook crossed with an oscilloscope. Data is precise;
  the chrome recedes.
- **Signature:** the *evidence rail* - a persistent right-hand inspector that
  shows provenance, confidence and revision state for whatever is selected.
- **Not:** a generic SaaS dashboard, a neon cyberpunk terminal, a glassmorphism
  demo, or a chat app.

## 1.3 Brand personality and design principles

| Principle | Consequence |
| --- | --- |
| Precise | Alignment on a 4 px grid; tabular numerals for ids, scores and dates. |
| Quiet | One accent color; color used for meaning, not decoration. |
| Traceable | Every memory shows provenance and trust state near its content. |
| Revisable | History and diffs are first-class, never buried. |
| Local | No network affordances except the explicit AI provider setting. |
| Bilingual | Thai and English are equal citizens: layouts must survive Thai line-breaking and 1.7 line-height. |
| Fast | Perceived latency under 100 ms for selection; skeletons only for real waits. |

## 1.4 Color palette and semantic tokens

Token names are semantic. Components must consume tokens, never raw hex.

### Dark theme (default)

| Token | Value | Use |
| --- | --- | --- |
| `--k-bg-canvas` | `#0A0D12` | App background |
| `--k-bg-surface-1` | `#10151D` | Panels, cards |
| `--k-bg-surface-2` | `#151C27` | Raised rows, inputs |
| `--k-bg-surface-3` | `#1B2431` | Hover, selected rows |
| `--k-bg-overlay` | `rgba(5,8,12,.72)` | Dialogs, command palette scrim |
| `--k-border-subtle` | `#222C3A` | Default 1 px borders |
| `--k-border-strong` | `#334155` | Focused inputs, active panes |
| `--k-text-primary` | `#E8EEF6` | Body, headings |
| `--k-text-secondary` | `#A7B4C6` | Labels, metadata |
| `--k-text-muted` | `#6F7F94` | Hints, disabled |
| `--k-accent` | `#5BD6E8` | Primary action, selection, focus ring |
| `--k-accent-strong` | `#8AE8F5` | Hover on accent |
| `--k-accent-soft` | `rgba(91,214,232,.12)` | Selected background, accent chips |
| `--k-info` | `#64B5FF` | Source-backed, informational |
| `--k-success` | `#46C89A` | Verified, user-confirmed |
| `--k-warning` | `#E6B95C` | Inferred, temporal warning |
| `--k-danger` | `#E46C78` | Conflicting, destructive |
| `--k-ai` | `#A78BFA` | AI-generated |
| `--k-neutral` | `#8A97A8` | Unverified, outdated |

### Light theme

| Token | Value |
| --- | --- |
| `--k-bg-canvas` | `#F6F8FB` |
| `--k-bg-surface-1` | `#FFFFFF` |
| `--k-bg-surface-2` | `#F0F4F9` |
| `--k-bg-surface-3` | `#E7EDF5` |
| `--k-bg-overlay` | `rgba(16,23,32,.32)` |
| `--k-border-subtle` | `#D6DFEA` |
| `--k-border-strong` | `#B8C4D4` |
| `--k-text-primary` | `#101720` |
| `--k-text-secondary` | `#47566B` |
| `--k-text-muted` | `#6B7B90` |
| `--k-accent` | `#067A8C` |
| `--k-accent-strong` | `#0A93A8` |
| `--k-accent-soft` | `rgba(6,122,140,.10)` |
| `--k-info` | `#1B5FA8` |
| `--k-success` | `#087A5B` |
| `--k-warning` | `#8A5B00` |
| `--k-danger` | `#B32634` |
| `--k-ai` | `#6D4AC7` |
| `--k-neutral` | `#5F6E82` |

Light-theme accents are darkened so text on light surfaces meets WCAG AA.
Accent is never used as small text on its own soft background without checking
contrast.

### Trust palette (theme-independent semantics)

| Meaning | Token | Shape marker |
| --- | --- | --- |
| Source-backed / verified | `--k-success` | filled dot + check |
| User-provided | `--k-info` | filled dot + person |
| AI-generated | `--k-ai` | hollow dot + spark |
| Inferred | `--k-warning` | half dot + arrow |
| Unverified | `--k-neutral` | hollow dot |
| Conflicting | `--k-danger` | triangle |
| Outdated | `--k-neutral` | struck dot |
| Superseded | `--k-text-muted` | chain |

Color is never the only signal: every state also has a label and an icon or
shape.

## 1.5 Typography

Font stacks (no downloaded fonts; Windows-native to keep the app offline):

```css
--k-font-ui: "Segoe UI Variable Text", "Segoe UI", "Leelawadee UI", system-ui, sans-serif;
--k-font-display: "Segoe UI Variable Display", "Segoe UI", "Leelawadee UI", system-ui, sans-serif;
--k-font-mono: "Cascadia Code", "Cascadia Mono", Consolas, "Leelawadee UI", monospace;
```

`Leelawadee UI` covers Thai; never let Thai fall back to a Latin-only stack.

| Role | Size / line | Weight | Use |
| --- | --- | --- | --- |
| Display | 28 / 34 | 600 | Empty-state titles, onboarding |
| H1 | 22 / 28 | 600 | Page title |
| H2 | 16 / 22 | 600 | Panel title |
| H3 | 14 / 20 | 600 | Card title |
| Body | 14 / 20 | 400 | Default text |
| Small | 12 / 16 | 400 | Metadata, captions |
| Micro | 11 / 14 | 600, tracking .06em, uppercase | Section labels, table headers |
| Mono | 13 / 20 | 400 | Ids, hashes, JSON, code, timestamps |

Numbers in tables use `font-variant-numeric: tabular-nums`.

## 1.6 Iconography

- 16 px and 20 px line icons, 1.5 px stroke, round caps, `currentColor`.
- One icon per concept; never use emoji as production iconography (the current
  shell uses unicode glyphs - replace them with an inline SVG set in the
  design-system pass).
- Trust states use shape + color, not color alone.
- Icons are decorative next to labels; standalone icon buttons require
  `aria-label` and a tooltip.

## 1.7 Spacing, surfaces, borders, motion

- **Spacing scale:** 2, 4, 6, 8, 12, 16, 20, 24, 32, 40, 48 px. Layout gaps use
  8/12/16; section padding 16/20/24.
- **Radii:** 4 (chips, inputs), 6 (buttons), 8 (cards), 12 (dialogs), 999 (pills).
- **Borders:** 1 px `--k-border-subtle`; active pane 1 px `--k-border-strong`.
- **Elevation:** no diffuse drop shadows on panels. Dialogs: `0 24px 64px rgba(0,0,0,.45)` plus overlay. Depth comes from surface steps and borders.
- **Motion:** 120 ms (hover/press), 180 ms (panel/drawer), 240 ms (page
  transitions). Easing `cubic-bezier(.2,0,0,1)`. Only opacity and transform are
  animated. Respect `prefers-reduced-motion: reduce` (duration 0).

## 1.8 Dark/light theme behavior

- Theme is a user setting: `system` (default), `dark`, `light`.
- Applied as `data-theme="dark|light"` on `<html>`; `system` resolves through
  `prefers-color-scheme` and updates live.
- Persisted in `localStorage` only (a UI preference, not vault data).
- Both themes use the same component structure; only tokens change.
- The desktop window title bar follows the theme via Tauri window theming
  (target; the current window uses the platform default).

---

# 2. Application Architecture & Navigation

## 2.1 Shell

Three-zone workspace:

```
+--------------------------------------------------------------------------------+
| topbar: [vault chip] [global search / command]        [index] [jobs] [theme] [me] |
+----------+-------------------------------------------+-------------------------+
| sidebar  |  main workspace                           |  inspector (evidence)   |
| 224 px   |  flexible, min 520 px                     |  320-380 px, collapsible |
|          |                                           |                         |
| Overview |  page header + toolbar                    |  selected memory /      |
| Memory   |  content (list, graph, editor, preview)    |  entity / source /      |
| Knowledge|                                           |  revision               |
| Search   |                                           |                         |
| Graph    |                                           |  provenance             |
| Timeline |                                           |  confidence             |
| Context  |                                           |  tags / validity        |
| Projects |                                           |  actions                |
| Agents   |                                           |                         |
| Settings |                                           |                         |
+----------+-------------------------------------------+-------------------------+
| status bar: vault path · schema · index state · background job progress       |
+--------------------------------------------------------------------------------+
```

- **Sidebar** 224 px, collapsible to a 64 px icon rail at < 1120 px.
- **Topbar** 52 px: vault switcher chip (current vault name + path tooltip),
  global search/command trigger, index freshness dot, job indicator, theme
  toggle, identity chip.
- **Inspector** 360 px default. It is the signature evidence rail. It can be
  pinned or collapsed; on narrow windows it becomes an overlay drawer.
- **Status bar** 28 px: vault path, schema version, index state, last job.

## 2.2 Navigation hierarchy

Primary (always visible): Overview, Memory, Knowledge, Search, Graph,
Timeline, Context, Projects, Agents, Settings.

Secondary: within a page, a segmented control or tabs (e.g. Memory: All /
Archived / Conflicts; Knowledge: Documents / Sources; Context: Builder /
Handoff / Budget).

Deep links: every workspace state is addressable in-app through a route model
`{view}/{objectId}?{filters}`. In the desktop app this is React state plus an
internal history stack (no URL bar required), so Back/Forward shortcuts work.

## 2.3 Workspace structure

- A workspace is a **master-detail** layout, not a page of cards.
- Lists are dense tables (32-36 px rows) with a sticky header.
- Selection opens the inspector; double-click (or Enter) opens the full editor.
- Panels are resizable by dragging splitters; sizes persist per view.
- Global state: active vault, theme, inspector pin, command palette, job queue.
- No modal dialogs for routine reading/editing; dialogs only for destructive
  confirmation and creation forms that need focus.

## 2.4 Global search and command access

`Ctrl+K` opens the command palette, combining:

1. Commands (Go to Memory, New Memory, Reindex, Toggle theme, Open Graph for
   selected...).
2. Object search (memory content, documents, entities) - debounced 200 ms,
   showing at most 5 per group.
3. Recent locations when the query is empty.

`Ctrl+Shift+F` focuses the Search workspace. `Esc` closes overlays and restores
focus to the invoking element.

## 2.5 Status indicators

| Indicator | Location | States |
| --- | --- | --- |
| Vault | topbar chip | open, unavailable (danger), switching |
| Index | topbar + status bar | fresh (neutral dot), stale (warning), rebuilding (spinner) |
| Background jobs | topbar + status bar | none, running (count), failed (danger) |
| AI provider | Settings + topbar tooltip | not configured, configured (`model`) |
| Schema | status bar | `v3` |

## 2.6 Responsive window behavior

Breakpoints (CSS, based on the app content width, not device):

| Width | Layout |
| --- | --- |
| >= 1280 | Three panes: nav + content + inspector |
| 1024-1279 | Nav + content; inspector overlay drawer |
| 768-1023 | Icon rail + content; inspector drawer; toolbar wraps |
| < 768 | Single column; nav as slide-over; tables become stacked key/value rows |

Minimum supported window: 900 x 600 (the Tauri config currently allows
960 x 640; lower it only when the layouts are verified). Respect Windows DPI
scaling at 125%, 150%, 175% and 200% - design in CSS pixels, never assume
physical pixels.

---

# 3. Core Screens

For each screen: status, purpose, layout, hierarchy, interactions, states and
the v0.1.0 data that can back it. Screens marked [T] need new backend commands
and must not be shown as available.

## 3.1 Overview / Dashboard [S]

**Purpose:** answer "what is in my vault and is it healthy?" in one glance.

```
+------------------------------------------------------------------+
| Overview                                    [Refresh index]     |
| vault: C:\Users\...\KHEMNORA   schema v3   index fresh            |
+------------------------------------------------------------------+
| [ Memories 128 ] [ Active 120 ] [ Archived 8 ] [ Documents 14 ]   |
| [ Tags 37 ] [ Revisions 402 ] [ Audit 980 ]                       |
+--------------------------------+---------------------------------+
| Recent activity (audit)        | Index health                    |
| 10:42 desktop memory.update    | model: khemnora-hash-v1-256     |
| 10:40 mcp memory.create        | fts: 128 rows · vectors: 128    |
| ...                            | [Reindex] [Rebuild]             |
+--------------------------------+---------------------------------+
| Quick actions: New memory · Add document · Assemble context      |
+------------------------------------------------------------------+
```

- Hierarchy: page title, vault summary, stat strip, two-column working area,
  quick actions.
- Interactions: stat cards filter-navigate into Memory/Search; reindex shows a
  progress state and reports updated counts; audit rows open the related
  memory.
- States: loading skeleton strip; error banner with retry; empty vault shows a
  first-run card (create memory / add document).
- Data [S]: `vaultInfo`, `stats`, `listAudit`, `reindex`.

## 3.2 Memory Explorer and Memory Editor [S]/[P]

**Purpose:** the primary daily workspace for browsing, inspecting and revising
memories.

```
+-------------------+------------------------------------+---------------------+
| Filters           | Memory list            [New]       | Inspector           |
| kind      [All v] | 14:42  semantic  r3  Rust owns...   | Rust ownership...   |
| trust     [All v] | 14:30  project   r1  Phase 6 UI...  | semantic · r3       |
| tag       [rust ] | 14:02  working   r1  Open: graph... | confidence ████░ .86|
| [ ] archived      | ...                                | user_provided  [i]  |
| [Search........]  |                                    | tags: rust, memory  |
|                   |                                    | valid: 2026-...     |
|                   |                                    | sources (2)         |
|                   |                                    | [Edit] [Archive]    |
+-------------------+------------------------------------+---------------------+
```

- **List columns:** updated time, kind, verification glyph, title/first line,
  tags, revision. Row 36 px, selected row `--k-accent-soft` with a 2 px left
  accent bar.
- **Filters:** kind, verification, tag, archived toggle, inline text filter.
  Filters are chips when active and removable; "Clear all" resets.
- **Detail:** full content, abstraction, cue anchors, confidence meter,
  verification badge, importance, temporal validity, tags, metadata JSON,
  sources and revision history.
- **Editor [P]:** inline form with content textarea (mono), kind select, tags
  editor, cue anchors, confidence slider (0-1, step .05), verification select,
  importance slider, validity dates. Save creates a revision with a required
  note; cancel restores. Current UI supports create/update/archive; merge and
  restore are backend-ready but not exposed.
- **Merge [T]:** "Merge into..." command in the inspector, showing a preview of
  the union of tags and the `merged_into` link, then a confirm dialog.
- **Restore [T]:** archived memories show a Restore action instead of Archive.
- **Conflict review [T]:** a dedicated filter `Conflicts` for memories whose
  verification is `conflicting` or that have `contradicts` links, with a
  side-by-side compare and resolve action (keep A, keep B, merge, mark both).
- **States:** loading rows, empty (no memories / no filter matches), error,
  archived banner, read-only while saving.
- **Data [S]:** `listMemories`, `getMemory`, `createMemory`, `updateMemory`,
  `archiveMemory`, `deleteMemory`.

## 3.3 Knowledge and Document Explorer [S]/[P]

**Purpose:** browse raw source material and see what memories depend on it.

```
+-----------------------------+------------------------------------------+
| Documents          [Add]    | deploy-notes.txt                        |
| deploy-notes.txt  sha a1b2.. | text/plain · origin notes.md · 12 KB      |
| rust-notes.txt    sha 9f0c.. | hash 9f0c...                              |
| ...                         | [Open source] [Copy id]                  |
|                             | ---------------------------------------- |
|                             | content viewer (mono, wrapped)            |
|                             | ---------------------------------------- |
|                             | Linked memories (target)                 |
+-----------------------------+------------------------------------------+
```

- **Shipped:** document list, add document form (title/content/origin), document
  detail with full content.
- **Target:** linked-memory reverse index [T], import [T], tags on documents
  [T], content search within a document [T].
- Keep source content visually distinct from memory content: mono font,
  `surface-2` background, a "SOURCE" micro-label.
- Data [S]: `listDocuments`, `addDocument`, `getDocument`.

## 3.4 Source Viewer and Provenance [P]

**Purpose:** follow a memory back to evidence and forward to everything derived
from a source. Signature experience.

```
+-----------------------------+------------------------------------------+
| SOURCE  deploy-notes.txt    | MEMORY  9f2c...                          |
| doc cf5b... · line 42       | "Deploys run from Quokkaline."            |
| > Deploys run from the      | semantic · confidence .82 · verified?    |
| > Quokkaline pipeline.      | derived from 1 source, 0 children        |
| (quoted excerpt highlighted)| [Open memory] [Find in document]         |
+-----------------------------+------------------------------------------+
```

- Inspector shows a provenance chain: source document -> locator/quote ->
  memory -> revisions.
- Clicking a quote scrolls/highlights the matching document text (target;
  requires character offsets or locator conventions).
- Visual model: solid line = explicit source link; dashed line = inferred
  association (never presented as evidence).
- States: source document deleted (show "document unavailable", keep quote),
  no sources ("No evidence attached" with a warning tone, not an error).
- Data [S]: `getMemory` returns `sources`; `getDocument`.

## 3.5 Interactive Knowledge Graph [S]/[P]

**Purpose:** explore entities and typed relationships spatially without losing
precision.

```
+----------------+---------------------------------------------+-------------+
| Entities       |  [ - ] [ reset ] [ depth 1|2|3 ]             | Inspector   |
| [Search......] |                                             | Bangkok     |
| ● Bangkok      |          (Thailand)                         | place       |
| ● Thailand     |             \  contains                   | aliases...  |
| ● KHEMNORA     |              (Bangkok)----part_of        | 6 relations |
| + Resolve      |             /                               | [Center]    |
|                |         (Phra Nakhon)                        |             |
+----------------+---------------------------------------------+-------------+
```

- **Shipped:** entity list, resolve form, SVG neighborhood with deterministic circular layout, relationship table.
- **Target:** zoom/pan, node drag with pinned positions, edge labels on hover,
  focus/center, depth control, filters by entity type/relation type, selection
  synced across graph/list/inspector, minimap for large graphs.
- Node: circle 14 px (root 20 px), label below. Edge: 1 px line, relation label
  at midpoint in 11 px micro type. Root uses accent stroke; selected uses
  accent fill at 20%.
- Performance: cap interactive graphs at 500 nodes / 1000 edges; above that,
  aggregate clusters and show a "showing N of M" banner.
- Cycle-safe layout (layout must not follow edges), missing endpoints skipped.
- Data [S]: `listEntities`, `resolveEntity`, `graph`, `relationships`.

## 3.6 Timeline and Revision History [S]/[P]

**Purpose:** see knowledge over time and compare how a memory changed.

```
+------------------------------------------------------------------+
| Timeline                       [archived]   [Kind v]   [Today v] |
+------------------------------------------------------------------+
| TODAY                                                            |
| 14:42  ● semantic  r3  Rust ownership...        +1 revision      |
| 14:30  ● project   r1  Phase 6 UI...                              |
| YESTERDAY                                                        |
| 09:12  ○ working   r1  Open: graph layout...                     |
+------------------------------------------------------------------+
```

- **Shipped:** chronological list grouped by UTC day, paging, archived toggle.
- **Target:** revision diff view (`r2 -> r3` side-by-side with added/removed
  highlighting), filter by kind/verification, jump to context.
- Diff rendering: word-level diff, `+` success tint, `-` danger tint, never
  color-only (prefix + gutter).
- Data [S]: `timeline`; revisions via `getMemory`.

## 3.7 Context Builder and Context Preview [S]/[P]

**Purpose:** produce the smallest context that still answers a task, and show
exactly what an LLM would receive.

```
+---------------------------+--------------------------------------------+
| Task                      | Preview                  budget 1200 tok |
| [Explain WAL concurrency] | # Context: Explain WAL concurrency          |
| Profile [balanced v]      | ## memory: 9f2c... (score .91)              |
| Budget [1200........]     | SQLite WAL lets readers run...              |
| Max memories [12....]     | ## memory: ...                             |
| [x] sources               | ...                                        |
| [Assemble context]        | ------------------------------------------ |
|                           | used 842 / 1200   (70%) [███████░░░]        |
| Tabs: Builder | Handoff   | memories 8 · sources 2 · dropped 4         |
+---------------------------+--------------------------------------------+
```

- **Shipped:** task input, profile, budget, max memories, sources toggle,
  assembled section preview with token counts, handoff tab.
- **Target:** section selection/removal with live budget recompute, per-section
  expand/collapse, copy context, export as Markdown/JSON, compare profiles,
  token inspector integration.
- Section header shows label, id, score, truncation marker. Truncated content
  ends with a `[truncated]` chip, not an ellipsis alone.
- Data [S]: `assembleContext`, `buildHandoff`.

## 3.8 Token Inspector [T]

**Purpose:** explain where every token of a context went.

```
+------------------------------------------------------------------+
| Token Inspector                        budget 1200   used 842     |
+------------------------------------------------------------------+
| [████████████████░░░░]  842 / 1200  (70%)   tokenizer heuristic   |
|                                                                   |
| Section               raw     kept    cut     cost               |
| task header           14      14       0      14                 |
| memory 9f2c...        210     180      30     180                 |
| source deploy-notes    96      96       0      96                 |
| ...                                                               |
|                                                                   |
| Legend: exact tokens? NO - heuristic estimate (heuristic-v1)      |
+------------------------------------------------------------------+
```

- Waterfall/stacked bar of section costs plus a sortable table.
- Clearly states `heuristic` vs `exact` tokenizer; never implies precision it
  does not have.
- Target backend: existing `AssembledContext.sections[].tokens` and
  `tokens_used` already support this; a dedicated API is not required.

## 3.9 Agent Management and Activity Monitor [P]/[T]

**Purpose:** see who (human or agent) changed the vault, and control what agents may do.

```
+------------------------------------------------------------------+
| Agents                                      [Invite agent]       |
+--------------------------------+---------------------------------+
| Agent sessions                 | Activity                        |
| desktop  · local · full        | 14:42 mcp    memory.create      |
| mcp      · local · tools       | 14:40 agent:reviewer memory.update|
| agent:reviewer · read/write    | ...                              |
|                                | filter [actor v] [action v]      |
+--------------------------------+---------------------------------+
```

- **Shipped:** Agent Activity audit table with actor/action filters and JSON
  detail; actor strings are `desktop`, `mcp`, `cli` or `agent:<name>`.
- **Target:** agent registry, permission scopes (read / propose / write /
  destructive), approval queue for destructive writes, session revocation.
  These need new backend concepts and are not v0.1.0.
- Data [S]: `listAudit`.

## 3.10 Audit Explorer [S]/[P]

**Purpose:** forensic access to every mutation.

- Table: timestamp (mono), actor, action, entity type, entity id, detail.
- Filters: actor, action prefix, entity type, date range, free text over detail
  JSON.
- Row expands into the detail JSON with copy.
- Export CSV/JSON [T].
- Immutable feel: no edit affordances, read-only styling.
- Data [S]: `listAudit`.

## 3.11 Import and Ingestion Center [T]

**Purpose:** bring outside knowledge in safely.

```
+------------------------------------------------------------------+
| Import                                        [Choose files]     |
+------------------------------------------------------------------+
| Drop files or folders here (md, txt, json, csv)                    |
| Queue: 12 files · 8 done · 3 running · 1 failed                    |
| [██████████░░░░] 66%   extracting memories...                      |
| file            status      memories   error                     |
| notes.md        done        14         -                          |
| dump.json       failed      0          invalid UTF-8 at byte ...  |
+------------------------------------------------------------------+
```

- Accepts UTF-8 text-like files first; documents are stored verbatim, memory
  extraction is deterministic or AI-assisted (explicit).
- Progress is per file with cancel; failures are inspectable and retryable.
- Privacy: imports stay local; no preview is uploaded anywhere.
- Backend: `addDocument` exists; a bulk import command does not.

## 3.12 Settings and Provider Configuration [P]/[T]

**Purpose:** configure vault, AI provider, appearance and behavior without
exposing secrets.

```
+------------------------------------------------------------------+
| Settings                                                         |
| Vault       C:\Users\...\KHEMNORA        [Open folder]            |
| Database    ...\khemnora.db      schema v3                        |
| AI provider openai-compatible · llama3.2 · http://localhost:11434 |
| API key     managed by environment (KHEMNORA_API_KEY) - hidden    |
| Appearance  ( ) System  (•) Dark  ( ) Light                        |
| Index       [Refresh] [Rebuild]  model khemnora-hash-v1-256        |
+------------------------------------------------------------------+
```

- **Shipped:** read-only vault info, AI model/configured flag, reindex/rebuild.
- **Target:** edit vault path, edit AI provider/base URL/model, theme selector,
  keyboard shortcut reference, density setting, data retention policy.
- API keys are never displayed or written to the vault config by the UI.
- Data [S]: `appConfig`, `vaultInfo`, `reindex`.

## 3.13 Backup, Recovery and Security [T]

**Purpose:** make the vault recoverable and observable.

- Backup now (destination picker), scheduled backups, last backup status.
- Restore wizard with explicit warning, integrity check and a pre-restore
  backup.
- Security summary: vault isolation, no telemetry, credential source
  (environment), audit retention.
- Backend today: CLI `khem backup --to <file>` and verified `VACUUM INTO`
  snapshots; there are no desktop commands for backup/restore yet.

---

# 4. Advanced Interaction Design

## 4.1 Search and filtering workflow

1. `Ctrl+K` or the topbar field starts in **command** mode.
2. Typing filters commands and objects; `>` prefix shows commands only,
   `#` tags, `@` entities.
3. `Enter` runs the top result; `Ctrl+Enter` opens it in the full view.
4. The Search workspace keeps the full filter set: text, kind, verification,
   tag, entity, cue, valid-at date, archived, graph expand, adaptive, rerank,
   sources.
5. Active filters render as removable chips; the result count updates live.
6. Results are ranked by fused score; each row shows channel chips (`fts`,
   `vector`, `graph`, `cue`) and a score bar.
7. Empty query with filters = browse mode.
8. All searches are cancellable and debounced 200 ms; stale responses are
   discarded by sequence number.

## 4.2 Memory inspection, editing, merging, archiving, restoration

- **Inspect:** single click selects and fills the inspector without losing list
  scroll position.
- **Edit:** `E` or the inspector Edit button; the editor replaces the inspector
  body (not a modal). Save is disabled while invalid; a note is required.
- **Merge:** inspector menu -> "Merge into..." -> search target -> preview tags
  and link -> destructive-style confirmation. Source becomes archived; it is
  never deleted.
- **Archive:** immediate after a confirm popover; reversible. Undo toast for 8 s [T].
- **Restore:** archived rows show Restore.
- **Delete:** danger confirm dialog repeating the memory id and "cannot be
  undone"; requires explicit checkbox or typing the last 6 characters of the id.
- After any mutation: refresh the affected rows, keep selection, announce via
  polite live region.

## 4.3 Graph exploration and relationship inspection

- Click node: select, center inspector, highlight incident edges.
- Hover node: tooltip name/type/aliases.
- Hover edge: relation type, confidence, validity.
- Double-click: expand one hop (depth+1) and center.
- Drag: pin node; "Reset layout" unpins.
- Breadcrumb of visited roots; `Backspace` returns.
- Edge click opens relationship detail (from/to names, confidence, temporal
  validity, source memory).
- Keyboard: `Tab` cycles nodes, arrows move spatial focus, `Enter` selects.

## 4.4 Source-to-memory navigation

- Every source chip opens the Source Viewer with the document and quote.
- In the document, a highlighted range shows the quote; `Alt+Left` returns to
  the memory.
- A "Linked memories" rail lists memories referencing the document, grouped by
  locator.
- Broken sources (deleted document) keep the quote and show a warning, never a
  dead link.

## 4.5 Revision comparison and conflict review

- Revision list in the inspector: `r3 (current)`, `r2`, `r1`, each with
  timestamp, change kind and note.
- Select two revisions -> Compare view: side-by-side content with word-level
  diff; metadata changes as a property table.
- Conflicts view: pair a memory with its `contradicts` links; actions: keep A,
  keep B, merge, mark both conflicting, dismiss. Every action writes a revision
  note and is audited.

## 4.6 Context selection and token-budget inspection

- Context sections are checkboxes; unchecking removes them and updates the
  budget bar immediately.
- Budget bar segments: task header, memories, sources, remaining.
- Over-budget sections are marked danger and cannot be added until something is
  removed.
- Token counts show a `~` prefix when heuristic.
- "Expand source" adds a source section if it fits; otherwise the action is
  disabled with a tooltip.

## 4.7 Agent permission and approval workflow [T]

- Agent sessions have scopes: `read`, `propose`, `write`, `destructive`.
- Writes from `propose` agents land in an approval queue (inspector-style
  cards) with diff and source.
- Destructive writes always require human approval, even for `destructive`
  scope, unless the vault owner explicitly grants auto-approval.
- Revoking a session invalidates its token; the activity log records it.

## 4.8 Import progress, background jobs and notifications

- Jobs live in a topbar indicator and a job drawer: name, progress, cancel,
  error.
- Nothing blocks navigation. Long jobs survive page changes.
- Toasts (bottom-right, max 3): success 4 s, error persists until dismissed,
  undo 8 s.
- Job failures link to a detail with the exact error and retry.

## 4.9 Keyboard shortcuts and command palette

| Shortcut | Action |
| --- | --- |
| `Ctrl+K` | Command palette |
| `Ctrl+Shift+F` | Search workspace |
| `Ctrl+N` | New memory |
| `Ctrl+Shift+N` | New document |
| `Ctrl+S` | Save editor |
| `Ctrl+Z` / `Ctrl+Shift+Z` | Undo/redo in editor (text only) |
| `Ctrl+B` | Toggle inspector |
| `Ctrl+Shift+D` | Toggle theme |
| `Alt+Left` / `Alt+Right` | Back/forward in workspace history |
| `E` | Edit selected memory (when list focused) |
| `A` | Archive selected memory |
| `Delete` | Delete selected (opens confirm) |
| `/` | Focus local filter |
| `F1` or `Ctrl+/` | Shortcut reference |
| `Esc` | Close overlay / clear filter |

Shortcuts are disabled inside inputs except the global ones (`Ctrl+K`,
`Ctrl+S`, `Esc` behavior depending on focus).

---

# 5. Trust & Knowledge Visualization

The Rust core defines the vocabulary; the UI must render it consistently.

## 5.1 Verification states

| State (`verification`) | Label | Visual | Tooltip |
| --- | --- | --- | --- |
| `verified` | Verified | success dot + check | "Checked against evidence" |
| `user_provided` | User-provided | info dot + person | "Stated by the user" |
| `ai_generated` | AI-generated | violet hollow dot + spark | "Produced by a model" |
| `inference` | Inferred | warning half dot + arrow | "Derived by reasoning" |
| `unverified` | Unverified | neutral hollow dot | "Not checked yet" |
| `conflicting` | Conflicting | danger triangle | "Contradicted by other knowledge" |
| `outdated` | Outdated | neutral struck dot | "Superseded or no longer valid" |

## 5.2 Confidence

- Render as a 5-segment meter or a thin bar with the numeric value
  (`0.86`), always labelled **Confidence**, never "truth" or "accuracy".
- Color of the meter is the trust state color, but the meter length encodes the
  value.
- A caption near any aggregated confidence: "Confidence reflects the record's
  stated certainty, not proof."
- Sorting by confidence is allowed but the label stays visible.

## 5.3 Provenance

- Source count chip: `2 sources` with a document icon; opens the source rail.
- Each source: document title, locator, quoted excerpt.
- Provenance chain: Source -> Quote/Locator -> Memory -> Revision.
- Absence is explicit: "No evidence attached" in neutral/warning style, not
  hidden.

## 5.4 Temporal validity and revision

- Validity chip: `valid 2025-01-01 → now` or `expired 2024-06-30`.
- Expired memories keep a muted style but remain readable; never auto-delete.
- Revision pill `r3` with a clock icon; hover shows last change note.
- Superseded chains (`supersedes` / `superseded by`) show a breadcrumb.

## 5.5 Relationships and retrieval relevance

- Relationship edge label: `relation_type`; tooltip adds confidence and
  validity.
- Retrieval relevance: normalized score bar 0-1 plus channel chips. Explain in
  a tooltip: "Fused rank from lexical, vector and graph signals."
- Never display a score without its scale or channel context.

## 5.6 Conflicts and outdated knowledge

- Conflicting: danger border on the left of the row, triangle badge, link to
  the opposing memory.
- Outdated: muted content with a strike-through only on the badge, not the
  text (readability).
- AI-generated content carries a persistent violet marker; in mixed contexts
  add a one-line banner: "Some sections were generated by a model."

---

# 6. Design System

## 6.1 Token architecture

```
--k-color-*      semantic colors (above)
--k-space-*      spacing scale
--k-radius-*     radii
--k-font-*       families, sizes, weights, line heights
--k-motion-*     durations and easing
--k-elevation-*  shadows
--k-z-*          layering (base 0, sticky 10, overlay 100, dialog 200, toast 300)
```

Rules:
- Components use tokens only. No raw hex or magic spacing outside the token
  file.
- Theme changes only swap token values.
- Trust colors are semantic tokens, not palette indices.

## 6.2 Component inventory

| Component | Variants / states | Notes |
| --- | --- | --- |
| Button | primary, ghost, danger; default, hover, active, focus, disabled, loading | Min height 28 px; icon+label; loading keeps width |
| IconButton | 24/28 px | Requires aria-label + tooltip |
| Input / Textarea | default, focus, invalid, disabled, readonly | Mono textarea for content/JSON |
| Select / Combobox | default, open, empty | Keyboard complete |
| TagInput | chips + input; removable | Comma/Enter adds, Backspace removes |
| Badge | neutral, info, success, warning, danger, ai | Optional leading glyph |
| StatusDot | 8 px | Shape + color + label |
| Card / Panel | flat, interactive | Border 1 px, radius 8, no heavy shadow |
| Toolbar | wrap, sticky | Groups separated by 1 px dividers |
| Table | sticky header, compact/comfortable, sortable | Row 32/36 px, zebra optional (off by default) |
| Pagination | prev/next, page size | Disabled states |
| Tabs / Segmented | underline or pill | Arrow-key navigation |
| Dialog | confirm, form, info | Focus trap, Esc closes |
| Drawer / Inspector | right, pinned/unpinned | Resizable |
| Toast | success, error, undo | Live region |
| Banner / Notice | info, warning, danger | Inline, dismissible |
| EmptyState | icon, title, description, action | Quiet, centered |
| Skeleton | line, block | Shimmer disabled with reduced motion |
| ScoreBar | 0-1 | Label + value |
| ConfidenceMeter | 5 segments | Never says "truth" |
| ProvenanceChip | count, document | Opens source rail |
| TrustBadge | verification enum | Shape + color + label |
| RevisionList | list + compare | Timeline dots |
| TokenMeter | segments | Budget breakdown |
| GraphCanvas | SVG | Nodes, edges, labels, selection |
| CommandPalette | grouped results | Keyboard driven |
| SplitPane | horizontal | Keyboard-resizable separator |

## 6.3 Component states

Every interactive component specifies: default, hover, focus-visible (2 px
accent ring, 2 px offset), active/pressed, disabled (muted, no pointer events),
loading (spinner, width preserved), error (danger border + message), and
selected where applicable.

## 6.4 Interaction rules

- Pointer targets >= 24 x 24 px; primary buttons >= 28 px tall.
- Hover is an enhancement, never the only way to reveal an action. Actions are
  reachable by keyboard and shown on focus.
- Destructive actions always name the object and require confirmation.
- Skeletons appear only after 150 ms of waiting; shorter waits show nothing.
- Optimistic updates are allowed only for reversible actions (archive, tag).
- Announce results with `aria-live="polite"`; errors with `role="alert"`.

## 6.5 Accessibility requirements per component

- Buttons and links: accessible name, keyboard activation (Space/Enter).
- Tables: `<th scope="col">`, caption or aria-label, row selection announced.
- Dialogs: `role="dialog"`, `aria-modal`, labelled by title, focus trap and
  restore.
- Tabs: `role="tablist"`, arrow keys, `aria-selected`.
- Graph: an accessible alternative list of nodes/edges is always available;
  the SVG is not the only path.
- Forms: label associated with input, error text tied with `aria-describedby`.
- Toasts: polite live region; errors assertive.

---

# 7. Responsive & Accessibility

## 7.1 Windows desktop scaling and resizing

- Support 100-200% display scaling; layout in CSS px, no fixed pixel heights
  for text containers.
- Window minimum 900 x 600; verify at 960 x 640 (current Tauri minimum), 1280 x
  800, 1920 x 1080 and a tall narrow 900 x 1200.
- Resizable panes with min/max widths: nav 64-280 px, inspector 280-480 px,
  content min 480 px.
- Long paths wrap with `overflow-wrap: anywhere` and a copy button; never
  truncate a vault path without a tooltip.

## 7.2 Keyboard navigation

- Full keyboard path for every workflow; no keyboard traps.
- Logical tab order follows visual order.
- Lists are composite widgets: arrow keys move, Enter opens, Space selects.
- Focus-visible ring always visible on dark and light themes (2 px accent,
  2 px offset; never `outline: none` without a replacement).
- Esc closes the topmost overlay only.

## 7.3 Contrast and text

- WCAG 2.2 AA: 4.5:1 body text, 3:1 large text and UI boundaries.
- Muted text is never used for essential information.
- Thai text: line-height at least 1.7, `word-break: normal` with
  `overflow-wrap: anywhere` only for long unbroken runs, and a Thai-capable
  font before Latin fallbacks.
- Support OS text scaling; no text in images; minimum 12 px for metadata,
  14 px body.
- Numeric tables use tabular figures.

## 7.4 Motion and sensory

- `prefers-reduced-motion: reduce` disables transitions, skeleton shimmer and
  graph animations.
- No flashing content; no auto-playing media.
- High-contrast mode: rely on system colors where possible; borders and focus
  rings remain visible.

## 7.5 Screen reader and semantics

- Landmarks: `header`, `nav`, `main`, `aside` (inspector), `footer`.
- Page changes update the document title and announce the view name.
- Trust states are text, not only glyphs.
- Graph edges are described as "Bangkok contains Thailand, confidence 0.9".

---

# 8. Visual Language & Design Direction

## 8.1 Design direction

KHEMNORA's own visual language, derived from what the product does:

| Quality | How it appears | What to avoid |
| --- | --- | --- |
| Dense but calm lists | Compact rows, clear hierarchy, restrained accent color | Decorative gradients, card-heavy layouts |
| Keyboard-first flow | Command palette with grouped actions, visible shortcuts | Mouse-only paths for frequent actions |
| Instrument-panel precision | Tabular numerals, meters, monospace data, exact counts | Skeuomorphic controls and ornamental gauges |
| Provenance forward | Sources, confidence, revisions and audit visible in the inspector | Hiding trust state behind a tooltip |
| Graph paired with a ledger | Spatial exploration beside an exact relationship table | Graph canvas without exact data |
| Evidence annotation | Quotes, locators, revision history inline | Bureaucratic forms |
| Multilingual typography | Thai, CJK and Latin line-height and font fallbacks tuned separately | One font stack forced on every script |

## 8.2 Concrete layout concepts

**A. Evidence-first memory workspace** - list left, content center, inspector
right; the inspector is the trust story (sources, confidence, revisions).

**B. Graph with a ledger** - graph canvas above, relationship table below, so
spatial exploration always pairs with exact data.

**C. Context as a receipt** - context preview looks like a printed receipt:
sections, token costs, budget total, truncation stamps.

**D. Timeline as a spine** - a single vertical line with revision dots; diffs
open inline.

## 8.3 ASCII concept: memory workspace

```
┌──────────────────────────────────────────────────────────────────────────┐
│ KHEMNORA   [vault ▾]          ⌘K Search or command        ◐  ⚙  MHAT    │
├──────────┬───────────────────────────────────────┬───────────────────────┤
│ ◈ Overv. │ Memory                     [ + New ] │ INSPECTOR             │
│ ◇ Memory │ ┌───────────────────────────────────┐ │ Rust ownership ...    │
│ ▤ Knowl. │ │ ● semantic  r3  Rust ownership... │ │ semantic · r3         │
│ ⌕ Search │ │ ○ working   r1  Open: graph...    │ │ Confidence ▓▓▓▓░ .86 │
│ ⬡ Graph  │ │ ● project   r1  Phase 6 UI...     │ │ user-provided ⓘ      │
│ ⏱ Time   │ └───────────────────────────────────┘ │ tags rust memory      │
│ ✧ Context│                                       │ valid 2026 → now      │
│ ▦ Projects│                                      │ sources 2  [open]     │
│ ◎ Agents │                                       │ [Edit] [Archive]      │
│ ⚙ Settings│                                      │                       │
├──────────┴───────────────────────────────────────┴───────────────────────┤
│ vault: KHEMNORA · schema v3 · index fresh · 0 jobs                        │
└──────────────────────────────────────────────────────────────────────────┘
```

## 8.4 What to avoid and why

- **Generic dashboard card grids:** they hide relationships and waste vertical
  space; KHEMNORA is a workspace, not a landing page.
- **Neon cyberpunk / glow:** undermines trust and readability; accent is for
  meaning only.
- **Glassmorphism and heavy gradients:** reduce contrast, add noise, date fast.
- **Full-round pills for everything:** reduces scanability and hierarchy.
- **Color-only trust states:** inaccessible and easy to misread.
- **Animated backgrounds or particles:** distract from dense data and cost
  frames on long sessions.
- **Fake charts or placeholder metrics:** never show invented data; empty
  states must be honest.
- **Chat-first UI:** KHEMNORA is a knowledge instrument; conversation is an
  integration, not the shell.

---

# 9. Implementation Guidance

## 9.1 Mapping to the existing architecture

The desktop app already follows the right shape; extend it, do not replace it.

| Existing | Role | Design work |
| --- | --- | --- |
| `src/App.tsx` | Shell + navigation | Keep 10-view navigation; add topbar, status bar, inspector mount, command palette host |
| `src/pages/*.tsx` | One workspace per view | Refine each per section 3; add missing states |
| `src/components/ui.tsx` | Primitives | Keep prop contracts; add new primitives in separate files |
| `src/components/*.tsx` | StatCard, TagInput, Pagination, ScoreBar, Notice, JsonBlock, DetailRow, ConfirmButton, format, tone, navigation | Reuse; standardize variants |
| `src/styles.css` | Tokens + base | Split into token/base/component layers (below) |
| `src/pages/workspace.css` | Page-specific styles | Keep per-page styles |
| `src/api.ts` / `src/types.ts` | Typed Tauri contracts | Extend types with new commands; never bypass |
| `src-tauri/src/vault.rs` | Command logic | Add backup/import/agent commands only when implemented, with tests |

## 9.2 Styling strategy

Keep plain CSS with custom properties. Recommended incremental split (no new
dependencies):

```
src/styles/
  tokens.css      --k-* variables for dark/light
  base.css        reset, typography, focus
  components.css  primitives
  layout.css      shell, panes, responsive
src/pages/workspace.css
```

Import order in `main.tsx`: tokens -> base -> layout -> components -> page CSS.
Migration is mechanical: move existing rules, delete duplicates, replace raw
values with tokens. Do not introduce Tailwind or CSS-in-JS; the current stack
is simple and sufficient.

## 9.3 State and data flow

- Keep React local state. Add one small shared hook
  `useAsync<T>(fn, deps)` with `{ data, error, loading, run }` to remove repeated
  boilerplate across pages.
- Selection lives in `App` (or a tiny context) so the inspector can show the
  active object from any workspace.
- After mutations, refresh the affected query and keep the selection.
- No global state library until a measured need exists.
- Keep all backend access in `api.ts`; components never import `invoke`.

## 9.4 Component roadmap

1. Tokens + theme switch + focus styles (foundation).
2. Primitives: Button, IconButton, Input, Select, Badge, StatusDot, TrustBadge,
   ConfidenceMeter, ProvenanceChip, TokenMeter, EmptyState, Skeleton, Toast.
3. Layout: AppShell, Sidebar, Topbar, StatusBar, Inspector, SplitPane,
   CommandPalette.
4. Workspaces: Memory (list/detail/editor), Knowledge, Source, Graph,
   Timeline, Context, Token Inspector, Agents, Audit, Import, Settings,
   Backup.
5. Signature experiences last-mile: graph filters and pinning, revision diff,
   provenance rail, context receipt.

## 9.5 Iconography and typography implementation

- Replace unicode glyphs with an inline SVG icon component set (one file per
  icon or a typed sprite map) to avoid a dependency.
- Load no web fonts; use the Windows-native stacks in section 1.5.
- Set `lang="th"` on Thai-only blocks when it helps screen readers and
  line-breaking; the document is `lang="en"` by default.

## 9.6 Testing the design system

- Vitest + Testing Library already run in `apps/desktop`.
- Add tests for: token/theme switch, TrustBadge labels for all 7 states,
  ConfidenceMeter never labels truth, keyboard navigation of tabs/palette,
  graph accessible list, budget meter segments, Thai text rendering in a
  memory row.
- Manual acceptance: keyboard-only pass, 200% zoom, light/dark, 960 px width.

## 9.7 Implementation order and non-goals

Order: foundation tokens/theme -> shell/inspector -> Memory workspace ->
Source/Provenance -> Graph -> Context/Token Inspector -> remaining views ->
polish/motion.

Non-goals for the design pass: new backend features for [T] screens, neural
embeddings, ANN indexes, cloud sync, plugin system, mobile layout.

---

# 10. Design Acceptance Criteria

A screen is accepted only when all apply.

## Visual consistency
- [ ] No raw hex colors or arbitrary spacing in components; all values come from `--k-*` tokens.
- [ ] One accent color per view; trust colors used only for trust meaning.
- [ ] 4 px grid alignment; consistent radii and 1 px borders.
- [ ] Dark and light themes both reviewed, every component.
- [ ] Typography uses the documented scale; no more than three type sizes in one panel.

## Usability
- [ ] Every primary task is reachable in three interactions or fewer from the nav.
- [ ] Destructive actions name the object and require confirmation.
- [ ] Reversible actions offer undo where practical.
- [ ] Loading, empty, error and partial states exist for every async region.
- [ ] No action depends on hover alone.

## Accessibility
- [ ] Keyboard-only completion of every workflow.
- [ ] Focus is always visible; no traps; Esc closes the top overlay.
- [ ] Text contrast >= 4.5:1; UI boundaries >= 3:1.
- [ ] Trust state conveyed by label + shape + color.
- [ ] `prefers-reduced-motion` respected.
- [ ] Thai and English render at 100-200% scaling without clipping.
- [ ] Graph has a keyboard and text alternative.

## Information clarity
- [ ] Any displayed memory shows its trust state within the same view.
- [ ] Confidence is labelled as confidence, never truth.
- [ ] Source-backed claims expose provenance on demand.
- [ ] Scores always have scale and channel context.
- [ ] Outdated/conflicting states are visually distinct but readable.

## Responsiveness
- [ ] Layouts verified at 960, 1280 and 1920 widths, and 200% scaling.
- [ ] No horizontal scroll at the minimum width.
- [ ] Inspector collapses to a drawer below 1280.
- [ ] Tables degrade to key/value rows below 768.

## Implementation feasibility
- [ ] Every [S] element maps to an existing command in `api.ts`.
- [ ] Every [T] element is explicitly labelled and has a proposed backend need.
- [ ] New components are dependency-free (React + CSS + SVG only).
- [ ] Component tests cover states and keyboard paths.
- [ ] `npm run build`, `npm test`, `cargo test --workspace`, Clippy and fmt stay green.

## Review checklist
- [ ] Screens reviewed against section 3.
- [ ] Tokens reviewed against section 1.4.
- [ ] Accessibility reviewed against section 7.
- [ ] Nothing in the UI claims a capability that is not implemented.
