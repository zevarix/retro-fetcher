# Native sidebar catalog scope

Issue #194 records an All-catalog overview with 203 ready components while the
sidebar showed the retained Alpha editor's 102 and its title. The editor remains
attached behind the overview by design. Sidebar presentation must use the selected
draft scope without changing that editor or the approved run.

## Exact fixture and source regression

Use the owned 209-row mixed fixture from #168. Alpha has 102 selected components
and Beta has 101; the complete plan has 203 ready components, two skipped rows,
two unresolved rows and two rows needing review. Open its portable plan with the
fixture's isolated source preferences. No transfer is needed for this check.

The focused source regression loads real synthetic portable catalogs with those
102/101 counts, approves their combined snapshot in a fresh temporary folder,
and checks All → Beta → All. It also checks disabled-source readiness, the legacy
standalone context, and a new three-catalog draft while retaining an earlier
two-catalog approved run.

## Native Windows and macOS checks

1. Open All catalogs. Inspect the main overview, Plan badge and sidebar caption:
   203 ready components, badge 203, and "All catalogs · 2".
2. Select Beta. Inspect its catalog review, badge 101 and Beta caption. The global
   download action must continue to describe the complete 203-component scope.
3. Return to All. The badge returns to 203 and the caption to "All catalogs · 2".
   Repeating this after visiting Alpha must produce the same complete context.
4. In an independent disposable preference state, stay on Settings while disabling
   the selected source and saving. After the background readiness refresh, the
   positive-count Plan badge must disappear without navigating away; the caption
   still identifies both catalogs and the status retains "Preferences saved".
   Restore the source and save again while staying on Settings: the badge returns
   to 203. Then enter Plan and confirm the same current readiness. Restore the
   fixture preference through the normal UI before any other acceptance action.
5. Retain an existing approved two-catalog run, then inspect a separately changed
   draft. The sidebar follows the draft selection, while Activity/Handoff keep
   the original approved run's explicit identity and current verified results.
   Compare the original approval, result records and output against their baseline.
6. Check a standalone direct-download review: its own title and selected count
   remain available without a catalog overview.
7. Inspect normal and compact supported window sizes and both theme states.
   Reach Plan and the catalog selector with the keyboard; the accessible Plan
   count and readable caption must agree with the visible context.

Capture and personally inspect each distinct scope state. Source tests and
successful build commands do not establish native layout or interaction quality.
Record the exact candidate revision and platform, retain the source fixture and
approved work, and distinguish draft readiness from completed downloads.

## Saved-preference regression

The real window regression uses its ordinary load, source toggle and Save callback,
with an explicitly temporary preference path and an in-memory test theme. It saves
the source disabled and enabled, waits for the foreground and background work, and
checks combined readiness, unchanged Settings navigation and save confirmation.
The original two-catalog approval fingerprint and saved bytes remain identical.
The owned idle sharing service is closed before the temporary files are reclaimed.

A second real-window case saves while an earlier readiness projection owns the
draft. Across ten deterministic scheduler seeds, the final snapshot must follow
the latest saved preferences and release its temporary notification subscription.
The test does not pause a worker with sleeps or manufacture result records.
