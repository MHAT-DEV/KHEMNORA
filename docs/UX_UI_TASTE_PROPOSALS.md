# Learn Taste — v0.5.1 User Taste Proposals

**Status: PENDING USER APPROVAL.** No candidate in this file is approved as a
permanent taste rule. They were implemented where the user explicitly asked
for them in the v0.5.1 task brief, and are enforced for this refactor, but
the permanent wording and scope still need the user's confirmation.

## Skill installation

- Official skill source: <https://aiuxplayground.com/skills/learn-taste>
- Installed file: `skills/learn-taste/SKILL.md` (9,251 bytes, exact
  `SKILL.md` provided by the page).
- Verification: the file is present, readable, and begins with the official
  `name: learn-taste` frontmatter. Its workflow (read corrections, propose
  rules with why, mark inferred rationale, wait for approval, then write to
  `DESIGN.md` / lint checks) was followed.
- Session context available to this agent: the v0.5.1 task brief only.
  Earlier user sessions were not readable in this environment; the brief
  itself lists the user-expressed corrections quoted below.

## Candidate rules

| # | Source correction (verbatim from brief §4) | Current behavior that caused it | Proposed rule | Scope | Why (user / inferred) | Automatable | Destination | Status |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | "UI must not be a random arrangement of controls." | Settings tab a held vault info, runtime health, index actions, embedding setup, benchmark and generation together. | A settings category owns one task area; unrelated controls go in their own category or an advanced disclosure. | Project, Settings | *Inferred:* users cannot predict where a setting lives and must scan the whole page. | Yes — `ux-quality.test.ts` checks tab blocks and Card count. | `DESIGN.md` > Information architecture | **PENDING** |
| 2 | "Do not cram unrelated settings into one page." | `storage` tab was ~270 lines and mixed six tasks. | Split long settings pages into focused categories (tabs/sub-pages), keeping common settings visible. | Project, Settings | *Inferred:* long pages hide common actions and increase scroll. | Yes — tab/block structure check. | `DESIGN.md` > Information architecture | **PENDING** |
| 3 | "Excessively long pages are unacceptable when settings can be logically separated." | Same as #2; `storage` tab combined vault, index, embedding and generation. | Split a page when its sections serve different tasks; do not use one giant vertical form. | Project, Settings | *Inferred:* logical separation exists, so hiding it in one page is avoidable friction. | Partly — structure check plus review. | `DESIGN.md` > Information architecture | **PENDING** |
| 4 | "Adding an AI model should not require manual path typing as the default workflow." | Embedding setup required typing a GGUF path; only online download was offered beside it. | Default model workflow is browse/scan/select/validate/register through the Model Browser; manual path is an advanced fallback. | Project, model management | *Inferred:* typing file paths is error-prone and treats implementation detail as user input. | Yes — `ux-quality.test.ts` checks primary flow and fallback disclosure. | `DESIGN.md` > Model management | **PENDING** |
| 5 | "Notifications should appear near the operation and result they describe." | Generation errors appeared below output; operations relied on global toasts. | Item-level success, validation and error feedback render inline near the affected item/action; global toasts only for global events. | Project, interaction feedback | *Inferred:* users should not hunt elsewhere for the result of an action. | Partly — static check forbids toasts in `LocalModelBrowser` and checks GenerationPanel placement. | `DESIGN.md` > Feedback and notifications | **PENDING** |
| 6 | "Users must not have to scroll to the top of a page to discover an action's result." | Top-of-page banners and bottom error banners separated feedback from action. | Keep feedback in the same viewport region as the initiating control; scroll only when moving focus matters. | Project, interaction feedback | *Inferred:* scrolling away breaks task context and hides failures. | Partly — placement checks on changed screens. | `DESIGN.md` > Feedback and notifications | **PENDING** |
| 7 | "Save, apply, cancel, and feedback behavior must be consistent." | Settings apply immediately but never say so; model path button applies without stating behavior. | Immediate-save settings say changes apply immediately and omit Save buttons; draft forms own explicit apply/cancel actions. | Project, forms | *Inferred:* users cannot tell whether closing loses changes. | Partly — static check for `settings.autoSave`; component review for dialogs. | `DESIGN.md` > Forms and save behavior | **PENDING** |
| 8 | "Navigation and interaction patterns should be coherent across the application." | Settings used a horizontal tab strip that overflowed; other pages use sidebar navigation. | Settings uses grouped navigation with consistent active/focus/keyboard behavior; navigation patterns repeat across screens. | Project, navigation | *Inferred:* predictable navigation reduces relearning. | Partly — tablist/keyboard tests; broader app review needs manual review. | `DESIGN.md` > Information architecture, Accessibility | **PENDING** |

## Questions for approval

1. **Rule scope:** Should #1–#3 apply to every settings-like screen in the app
   (e.g. Integrations) or only `Settings.tsx`? Recommendation: every settings
   screen; gate currently enforces `Settings.tsx`.
2. **Card limit:** Is "at most four cards per settings tab" acceptable as the
   structural gate? Recommendation: keep it as a Settings heuristic; raise
   per tab only with a documented task reason.
3. **Global rule location:** Should approved rules later be copied into your
   global agent instructions, or stay project-scoped in `DESIGN.md`?
   Recommendation: project-scoped for KHEMNORA-specific layout rules.
4. **Inline feedback boundary:** Confirm that background/global events (vault
   integrity, updates, long downloads) may still use toasts and the inbox.
   Recommendation: yes; only item-level actions must be inline.
