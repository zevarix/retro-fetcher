# Retro Fetcher layout study — #169

Status: initial owner preferences applied to the interactive study. Both Plan options remain reviewable; native implementation has not started under this design task.

## Outcome

Make crowded desktop views readable at 1000 × 680 and larger, while keeping the current task, approved scope, operation progress, Stop, and next action clear. The owner will choose by interacting with alternatives instead of answering further speculative layout questions.

## Initial feedback and refinement

Peder's [initial feedback](initial-feedback.json) selects full-width Plan tabs, on-demand Activity component details and an expanded Browse picks tray. These are the starting preferences for this revision and remain editable. A newer saved browser preference or note takes precedence, and resetting the simulation restores the recorded layouts.

The control-alignment feedback is addressed with shared outer heights: 34 logical pixels for regular app controls, 32 for the surrounding study controls, 28 for compact table actions and pagination, and 22 for removal buttons within pick chips. Adjacent selects, search fields, buttons and segmented-control containers align within their rows. Multiline notes retain their natural height. These values describe the HTML proposal; native sizing remains subject to the chosen component implementation.

## Approved exploration scope

- Plan A: full-width ROM review and Torrent files page tabs.
- Plan B: ROM table alongside a wider torrent-file inspector; explicit width controls compare the narrower and wider states. Native pointer resizing is feasible but is not implemented in the portable study.
- Activity: full-width Components, Diagnostics and Sharing; compare persistent component details with an inline panel opened on demand.
- Settings: Sources, Storage and Torrent Sharing tabs, shared preference-save state, independent Storage review flow.
- Browse: compact and expanded picks tray with search/results/actions together.
- Catalog, Download review and Handoff: preserve context and demonstrate connections to the redesigned views; these are not new product capabilities.

## Decisions preserved

Use the existing sidebar and native visual language, with the light/dark control at bottom left. Keep current source availability semantics, default approved sharing with Download only opt-out, and verified-only Handoff outcomes. Keep existing catalog/region/coverage selection and review data when changing layouts.

A full-width Torrent files tab prioritizes readable paths and more columns. A split inspector prioritizes comparison with ROM context; at compact size its ROM table should retain identity and status while secondary details become available on demand. The study compares these structures using the same data, not different visual themes.

## Prototype boundary

All collection names, paths, sizes, transfers and results are synthetic. Controls affect the prototype only. The artifact does not contact providers, start a torrent, write preferences to the application, inspect a user's folders, or delete files. Review choices and theme may be stored in the browser; saving unavailable falls back to session state.

The prototype is portable HTML with inline CSS, JavaScript and simple interface icons. It requires no install, account, server or network to use. Review controls sit outside the app viewport. The approved earlier design remains unchanged at the repository reference below.

## Data contract

Use 24 approved component fixtures. Running: 16 verified, 2 active and 6 queued; Stopped: 16 verified and 8 remaining; Partial: 20 verified and 4 failed; Complete: 24 verified and 0 remaining. Physical torrent bytes are a separate transfer measure and do not imply verification. Table totals and filters must derive from fixture data.

Session-wide sharing is independent of the selected catalog or approved run. Catalog search progress describes discovery, not download completion. Retry requires a review of the eligible subset and preserves verified components. Storage has its own inspection/review/apply state and does not share Save preferences.

## Feasibility approach

Tabs and split layouts compose existing GPUI Kit primitives. The application must add per-panel state restoration and wire the selected layout. Native pointer resizing exists; keyboard resize actions need explicit buttons or commands. Inline details can leave Stop reachable; a modal would require closing before reaching controls behind it. Disclosures must use focusable controls with expanded state.

Precise source mappings and remaining extension work are recorded in the contract review. Browser behavior establishes prototype evidence only; actual Windows/macOS GPUI qualification remains future implementation work.

## Guidance receipt

- Product: zevarix/retro-fetcher @ 7a6136909cf9a2fe1f7306b09724eb45626b9879.
- App Design Workflow: zevarix/skills @ 5eab8c15223cb9ff52e269ada5687f9e2f9a739f.
- Taste: Leonxlnx/taste-skill @ 952435f63acece7d2fcb4b4d3c1786c1c43603e0, declared v2.5.1.
- Superpowers brainstorming: user authorized both visual alternatives and delegated further design questions to visual choices.
- App-mockups: portable offline artifact, working primary flow, browser inspection and honest simulation boundaries.

Taste is adapted to a dense native productivity app: readable typography, consistent spacing and controls, aligned edges, explicit semantic status, keyboard/focus behavior and real rendered inspection apply. Marketing heroes, one website section per screen, page effects, photography, randomized palette dealers, and website-specific finish scripts do not apply to this native layout study. No upstream hooks or installers were run.

## References

- [Owning issue](https://github.com/zevarix/retro-fetcher/issues/169)
- [Previous approved concept](https://github.com/zevarix/retro-fetcher/blob/7a6136909cf9a2fe1f7306b09724eb45626b9879/docs/design/2026-12-05-catalog-desktop-redesign/original.html)
- [Current theme](https://github.com/zevarix/retro-fetcher/blob/7a6136909cf9a2fe1f7306b09724eb45626b9879/gui/src/theme.rs)
- [Settings](https://github.com/zevarix/retro-fetcher/blob/7a6136909cf9a2fe1f7306b09724eb45626b9879/gui/src/window/sources.rs)
- [Plan inspector](https://github.com/zevarix/retro-fetcher/blob/7a6136909cf9a2fe1f7306b09724eb45626b9879/gui/src/window/plan_flow.rs)
- [Activity](https://github.com/zevarix/retro-fetcher/blob/7a6136909cf9a2fe1f7306b09724eb45626b9879/gui/src/window/activity_view.rs)
- [Sharing](https://github.com/zevarix/retro-fetcher/blob/7a6136909cf9a2fe1f7306b09724eb45626b9879/gui/src/window/sharing.rs)

## Review

Inspect Plan A and B using the same selected catalog and file. Compare Activity detail choices and Browse tray sizes, then try Settings tabs with unsaved changes. Explore Running, Waiting, Stopped, Partial, Complete and Empty scenarios. Record preferences in Your choices and export them or describe them in chat.

The completed candidate's exact identity and observed checks are recorded in [VERIFICATION.md](VERIFICATION.md). Browser checks establish prototype behavior; native acceptance remains separate.

