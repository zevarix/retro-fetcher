# Catalog and multi-DAT desktop redesign reference

This directory preserves the user-supplied **Retro Fetcher Redesign Mockups LightDark.html** as [original.html](original.html). It is a partially interactive HTML design reference for the native Rust / GPUI Kit app.

## Required placement correction

**The light/dark control belongs at the bottom left of the sidebar, matching Retro Distro.** This is the user's explicit correction to the reference. Do not reproduce the original HTML's top-left title-bar toggle. Keep the control reachable when the main content scrolls and at compact supported window sizes.

## Open the reference

Download `original.html` with GitHub's **Download raw file** action, or open it from a repository checkout in a browser. The numbered screen switcher is a prototype inspection aid. Use its theme toggle to inspect both palettes. Implementation agents must inspect the rendered reference as well as read their owning issue.

The original is preserved byte-for-byte:

- SHA-256: `e6235a32c6a3a3813129d8a2a0dffe273a68970b9cf9743e3d2f15bd4e4c8a17`
- Size: 104,586 bytes
- Reference received/reviewed: December 5, 2026, America/Phoenix
- Application baseline inspected for ticket planning: `e5bbc6840e44d34caf39b8dba686b1b354b194c9`

It loads Archivo and IBM Plex Mono through Google Fonts. It has no catalog or download network implementation; offline fonts can fall back. Its local storage preference is `rf-theme`. No game payloads or artwork are included.

## Screen map

| Screen | Reference state | Implementation focus |
| --- | --- | --- |
| 1 | Picker / multi-DAT tray | Search and provider filter, selected catalog inspector, retained picks, Add to plan |
| 2 | Plan loaded / multi-DAT | Batch overview, selectable per-catalog details, coverage and ROM rows |
| 3 | Plan empty | Clear entry paths for mirror, local DAT/FixDAT/ZIP, or saved plan |
| 4 | Discover / review | Source/evidence review, targets and companion files, discovery progress and gaps |
| 5 | Download setup | Destination, size and sharing review, explicit Start |
| 6 | Activity live | Unified file list, real progress and measured transfer history |
| 7 | Activity failed | Reasons, correctly scoped filters, retry and recovery |
| 8 | Activity done | Accurate terminal summary, history, useful next action |
| 9 | Handoff | Partial, complete and empty variants; automatic current-run readiness |

This is a **new** nine-screen set. Issue #109 also retains the earlier native redesign's Internet Archive and Settings acceptance. Those regressions are not replaced by this reference.

## Implementation requirements that override prototype shortcuts

### A coherent multi-DAT workflow

Each selected catalog must retain a stable identity, version and digest through plan review, discovery, approved transfers, recovery and handoff. Selecting a catalog changes its details without removing it, changing batch membership or silently clearing unrelated results. Provide both per-catalog and combined views.

The prototype's first-catalog-only details, fixed Game Boy/32X downstream examples, fixed totals and mixed handoff fixtures are illustrative. Do not implement them as product behavior. Batch changes after approval must have explicit review/invalidation rules; active and recovered runs retain their own immutable approved context.

### Catalog mirror access

Use the current public catalog contract and metadata, not the embedded sixteen-row array or a hard-coded 1,202-catalog count. Keep catalog publisher/provider distinct from download-source adapters. The inspector must always clearly correspond to the selected visible catalog or explain a retained selection.

The mirror contains formats and sizes beyond the current Fetcher DAT parser. Determine compatibility from actual format and supported limits. Unsupported or oversized offers need an explicit reason and cannot be admitted as successful imports. Any format extension must deliberately preserve expected component identity and verification semantics.

Downloaded DAT metadata must pass the advertised byte-length/digest checks before parsing and entering the reviewed plan. Refresh, cache age, empty, offline, failed download, cancelled download and integrity failure need real states. Local DAT/FixDAT/ZIP and portable-plan entry paths remain available.

### Bounded native layout

Keep sidebar navigation, active context and primary actions reachable at supported desktop sizes while the working list scrolls. Prefer a bounded list/detail layout with optional expanded technical detail over stacking every section into a long page. Preserve useful native scrollbars and overflow cues.

Current baseline sizes are 1280 x 800 initially and 1000 x 680 minimum. Verify the implemented native app at both, with long names and realistic large lists. The HTML grows vertically and is not evidence that native overflow works.

### Activity and Handoff

Use one row identity from queued through downloading, verifying and terminal outcomes. Search, filters, Stop/Resume and retry must operate on real run state. Preserve working measured speed history, peer/seeder counts, waiting phases and safe recovery. Do not infer successful verification from completed byte transfer or conflate unresolved entries with failed downloads.

Populate Handoff from authoritative verified results for the correct run, including partial output. Distinguish finished transfers from full catalog completeness. Explicit recheck remains useful for reopened or externally changed output; ordinary completion should not require the user to discover a manual Recheck step.

### Current destination behavior

Preserve #142 / #143: completed downloads appear directly in the chosen destination with original names, hierarchy and container bytes. Application-managed cache, plans, reports and recovery state remain private implementation details.

The core intentionally retains separately qualified verified material for Retro Distro's existing import workflow. Use the authoritative `VerifiedHandoff` root and evidence; do not assume the visible destination is the verified handoff folder. Do not reinstate the prototype's user-managed numbered workspace layout or discard internal verification/recovery structures.

### Product language and themes

Keep the warm light palette, charcoal sidebar, clear statuses and corresponding dark palette. The [December 6 acceptance decision in #166](https://github.com/zevarix/retro-fetcher/issues/166) supersedes the preserved mockup's red accent: ordinary actions, links, focus, selection and active progress use blue. Reserve red for failures and destructive actions, green for verified results, and amber for review or waiting states. Keep explicit labels so color is never the only indication of state.

Use the native app's shared styling rather than a second HTML implementation. Action text, filled controls and selected rows need readable contrast in both themes, including hover and focus states. Theme changes preserve plan/run state, selection, focus and scroll position; both themes must remain readable across all screens.

Labels such as F-01, historical commit/version labels, component-kit names and fixture test narratives are design annotations. They are not product-facing copy or evidence of current functionality. Keep relevant source, integrity and failure explanations available where users can act on them.

## Known illustrative interactions

The HTML supports catalog search/filter/picking, tray removal, adding/removing selected plan DATs, theme switching, and some local filters/state selectors. Many other buttons are illustrative. Mirror Refresh shows a toast, Activity search is decorative, Plan detail uses only the first catalog, and later screens do not derive from arbitrary selected DATs. Sharing labels and some terminal/filter examples are inconsistent.

Use the owning GitHub issues as the acceptance contract. Preserve this original reference and describe intentional deviations in the implementation PR with native screenshots for the affected screens and both themes.

## Final cross-screen qualification

[The #109 qualification report](native-final-qualification/README.md) records the
combined native workflow at application revision `5a78b439`, the picker/recovery
admission corrections, 67 source-bound captures, exact Windows gates, real HTTP
Stop/reopen/resume/retry, current-byte Handoff and remaining platform limits.
[PR #162](https://github.com/zevarix/retro-fetcher/pull/162) binds the final review
and integration to the tested application inputs.
