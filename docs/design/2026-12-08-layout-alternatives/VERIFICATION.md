# Layout study verification — #169

## Owner approval

On December 8, 2026, Peder approved the refined candidate below: “approved, i like it”. The selected direction is recorded in DESIGN.md. Approval does not change the reviewed HTML or turn browser evidence into native platform acceptance.

## Latest revision — initial feedback applied

The refined HTML is at [`8d31f991a57dacf682606c2fe07476b0fff70d04`](https://github.com/zevarix/retro-fetcher/commit/8d31f991a57dacf682606c2fe07476b0fff70d04), SHA-256 `35b79050f19f064b28c47a5b6762d1829690f6ab5aa9716ac08d8e71eb1c894a`, 102,292 bytes. [Open this revision](https://raw.githack.com/zevarix/retro-fetcher/8d31f991a57dacf682606c2fe07476b0fff70d04/docs/design/2026-12-08-layout-alternatives/retro-fetcher-layout-study.html). Documentation-only commits retain this HTML identity.

This bounded revision applied the owner's initial A / on-demand / expanded preferences, matched adjacent control heights, and restored recorded layouts after Reset. The owner subsequently approved that combination as recorded above. All alternatives remain available for reference. The supplied wording is retained in [initial-feedback.json](initial-feedback.json).

The primary reviewer opened the exact preview and personally inspected compact Plan A in light mode, compact Plan B in dark mode, on-demand Activity details in dark mode, the expanded Browse tray in light mode, and desktop Plan A. DOM measurements confirmed:

| Row or control | Observed result |
| --- | --- |
| Plan source select and Find sources | Both 34 px, identical top position |
| Catalog select and metadata action | Both 34 px, identical top position |
| ROM search, Region and Coverage | All 34 px, identical top position |
| File-filter outer group and path search | Both 34 px, identical top position |
| Study select, choice button and segmented group | All 32 px |
| Browse fields and chip remove buttons | Fields 34 px; remove buttons 22 × 22 px |
| App viewport | Exactly 1000 × 680 and 1280 × 800 |
| Horizontal overflow | None observed in the checked document layouts or compact Plan B toolbars |

In the browser, a recorded Plan B choice survived exploring A and pressing Reset. The owner’s initial A preference was restored afterward. Activity opened with on-demand details; Escape closed them and returned focus to the initiating component-detail button. Browse opened expanded and showed two selected catalogs correctly. The preview was left at compact, light Plan A with the owner's three initial layout preferences.

An independent read-only source review and focused Node VM checks passed at the exact SHA-256 above. Checks covered fresh and empty preferences, valid alternative choices and a newer note, invalid choices, malformed or blocked storage, and reset after changing recorded choices. The updated JavaScript also passed its syntax check. No concrete regression was found. These checks concern the portable prototype; the original broader verification and native limits are retained below.

## Original comparison artifact — historical evidence

At the original comparison handoff, the portable prototype was ready for owner review and no production layout had yet been selected. The observations below preserve that pre-approval record; the approved direction is recorded above and in DESIGN.md.

- Product baseline: `zevarix/retro-fetcher@7a6136909cf9a2fe1f7306b09724eb45626b9879`.
- HTML source commit: [`412f57d343ddd18cd5470f323ead79bb912bc8b2`](https://github.com/zevarix/retro-fetcher/commit/412f57d343ddd18cd5470f323ead79bb912bc8b2).
- File: `retro-fetcher-layout-study.html`, 101,432 bytes.
- SHA-256: `39252c2ddbf783dc9021f436cd400a9e0b68e8f5b2efa7fdbaf3c392705dab86`.
- Git blob: `7f0f14af26460bffa1d709133c74d245f1c3ea1c`.
- [Browser-verified live preview](https://raw.githack.com/zevarix/retro-fetcher/412f57d343ddd18cd5470f323ead79bb912bc8b2/docs/design/2026-12-08-layout-alternatives/retro-fetcher-layout-study.html).

The final HTML was read back from GitHub and compared with the local deliverable. The contents match. Later documentation-only commits retain this HTML identity. Review date: December 8, 2026.

## Alternatives and structure

Plan A provides full-width ROM review and Torrent files tabs. Plan B keeps the ROM list beside an expandable file inspector. Both use the same fixture and state. The width buttons are implemented; pointer dragging belongs to the proposed native work.

Activity compares persistent and on-demand component details, alongside full-width Components, Diagnostics and Sharing tabs. Settings separates Sources, Storage and Torrent Sharing. Browse compares compact and expanded picks. Catalog, download approval and Handoff connect these views. The choices drawer records preferences without treating merely viewing an option as approval; it can export the selections and a note as JSON.

The single HTML file includes its CSS, JavaScript, icons and synthetic fixtures. It has no external asset dependency and can be opened offline. Provider operations, transfers, folder actions and cleanup are simulations. Browser storage holds the review choices and appearance preference when available.

## Data and recovery evidence

Independent source and Node VM reviews exercised the fixture counts: Running has 16 verified, 2 transferring and 6 queued out of 24; Stopped retains 16 verified and 8 remaining; Partial has 20 verified and 4 failed; Complete has 24 verified. The final targeted reviews passed against the SHA-256 above.

The primary reviewer repeated Stopped → Review resume → Internet Archive in the live browser on the final HTML. The review admitted 7 of the 8 remaining components and explicitly excluded one unresolved item. The running progress reported 16 verified, 2 transferring, 5 queued and 1 unresolved. Advancing ended at 23 verified, zero failed and 1 unresolved. Diagnostics showed no invented verification failure; Handoff retained 23 verified and one remaining.

The independent final review also confirmed that Complete → Waiting and a fresh Start retain a stopped torrent's session receipt of 160 MiB received and 32 MiB uploaded while the new attempt begins at zero. Same-source resume retains its own 96 MiB of attempt progress. An Archive attempt begins at zero and leaves the prior torrent session receipt intact. The labels distinguish `This attempt` from `received this session`.

The preceding focused review exercised the shared-operation guards: an active download prevents cleanup apply while retaining the pending review; applying cleanup prevents another download from starting. Stop releases the applicable operation. See the [contract review](contract-review.md) for findings, repairs and exact source evidence.

## Rendered inspection

The primary reviewer personally inspected browser screenshots of Plan A and B, populated and empty Activity, Sharing, grouped Diagnostics, Settings, Browse, the choices drawer and partial Handoff. The app viewport was measured at exactly 1000 × 680 and 1280 × 800 logical pixels, with no document horizontal overflow in those observations. Light and dark appearances were inspected across the principal layouts. The surrounding study toolbar is outside that app measurement.

Most layout and input checks were performed at repaired candidate `a1288d40915a936bf3ca303b00af0e718a7b58b6`. Subsequent changes addressed recovery labels, operation guards and attempt/session accounting. The final HTML received another rendered check of compact Plan A and both empty and populated Diagnostics, plus the browser recovery and export checks recorded here. This is not a claim that every screen/theme/size combination received a separate final screenshot.

Observed layout repairs included shortened disposition labels in compact Plan B, readable Sharing names, and globally reachable operation/Stop controls. The final preview was left on compact, light Plan A, with no recorded owner choices.

## Interaction evidence

- Plan path search survived A/B switching; Expand/Narrow changed inspector width. A query for Signal retained its two target paths and one companion path.
- Tab-strip Home moved focus without activating a different panel; Enter activated the focused tab. Download only toggled with Space and retained its focus target.
- An active run remained stoppable after navigating to Settings. Stopping retained verified output.
- Invalid upload-rate input was rejected. Correcting it back to the saved value cleared the validation error. An unsaved valid value survived a Settings tab round trip and saved successfully.
- Storage selection survived a tab round trip. Checkbox keyboard focus remained stable. Cleanup could be stopped from another Settings tab and retained its review.
- Browse selections, expanded tray and partial Handoff were exercised in the browser. Independent reviews checked additional fixture transitions and state preservation.
- On the final HTML, Export choices JSON produced a browser download. No reviewer preference or note was left selected as an owner decision.
- On the final HTML, Find sources opened the separate catalog-search Activity context in its Searching state; Finish source discovery reached Results ready and retained the return path to Plan.

The last bounded console sample contained 200 browser-extension metadata errors and no entries attributed to the preview source. This sample is not a clean-log assertion for the entire browser session.

## Feasibility and Taste

The [native contract review](contract-review.md) maps the proposal to Existing, Composition, Extension and Unverified GPUI Kit capabilities. Tabs, split panels and current workflow data are supported building blocks. Native state restoration, keyboard resize commands, focus behavior and platform rendering still require implementation and acceptance.

The [design brief](DESIGN.md) records the exact App Design Workflow and Taste revisions and their application to this native productivity interface. Observable choices include consistent typography and spacing, aligned tables, semantic status text and color, visible focus, deliberate scroll regions, concise actions, and restrained motion. Marketing-page conventions were outside this task's scope.

## Remaining native work

The design choices are approved. [Native implementation and scoped Windows/macOS acceptance](https://github.com/zevarix/retro-fetcher/issues/204) remain to be completed in the built product; broader real-provider/collection acceptance remains under #167. This verification covers the portable proposal and its tested simulated behavior. The retained alternatives are reference material, not pending owner decisions.
