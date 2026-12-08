# Remaining catalog workflow qualification

Issue: [#174](https://github.com/zevarix/retro-fetcher/issues/174). PR: [#179](https://github.com/zevarix/retro-fetcher/pull/179).

## Qualified implementation

- Native exercise: `19b7fa26ccd2b7cbed3f75c80d6a878258e789bd`, tree `ce009b3b5fbd503837dee618a4ae5342032dd924`.
- Final product candidate: `d673e522a43063c647c7e65ef43e80ce0c277efc`, tree `0a2d99ec10e22b08360b1b07d8d0c1d2855f5543`.
- The final delta only removes “to search” from two continuation banners. Their number is the prepared scope, not a live outstanding-search count. The screenshots predate that wording correction.
- Independent product review used RCS `ad3eac4002dc3d512518582f5dd82dfeeae40b25`; no remaining concrete blocker.

## Native exercise

A local manifest and five synthetic components exercised the ordinary Windows desktop workflow. The original approved run had one selected three-byte file and four components without selected sources. Its normal executor published the verified file and wrote real outcomes. No collection payloads or external provider downloads were used.

| Step | Observed result |
| --- | --- |
| Finish the original partial run | One verified file, three unresolved components, one intrinsic review blocker. |
| Prepare remaining sources | Both catalogs retained; the earlier selected file skipped in the new draft; three eligible components prepared for discovery. |
| Search the unfinished catalog | One new selected source, one ambiguous result, one known no-match result, and the intrinsic review blocker retained. No unchecked/deferred rows remained in this bounded fixture. |
| Filter Needs review | Exactly the ambiguous component and intrinsic review blocker appeared. |
| Filter No match | Exactly the no-match component appeared. |
| Review selected download | A fresh destination was required and Start was disabled. Checking the original approved folder was refused and Start remained disabled. No new transfer was started. |
| Prepare again from original Activity | The current continuation was reused. Its selected source, review evidence, and No match filter remained intact. |
| Compare original workspace | All seven original files retained their contents, byte counts, and modification times. No changed files. |

The root executor visually inspected the client-area screenshots below before adding them. They contain synthetic names only. Compact views were 1000 × 680 logical pixels at 144 DPI; the full overview used 1000 × 900. The native candidate was closed normally after qualification.

## Platform checks

All Cargo commands used Rust 1.100.1 and the locked dependency graph.

| Scope | Result |
| --- | --- |
| Windows `19b7fa2`, full workspace tests | 368 core + 6 integration + 90 GUI passed; 0 failed; 4 existing ignored. |
| Windows `19b7fa2` | Strict workspace/all-target Clippy, formatting, and release workspace build passed. |
| Mac `fce124f5`, full workspace tests | 373 core + 6 integration + 90 GUI passed; 0 failed; 4 existing ignored. |
| Mac `19b7fa2` final GUI delta | 91 GUI tests passed; strict workspace/all-target Clippy, formatting, and release workspace build passed. Core, integration, Cargo, and vendored dependency files were proven unchanged from the successful Mac baseline. |
| Windows `d673e52` copy-only delta | All 90 GUI tests and formatting passed. |

The first Windows validation wrapper failed after successful Cargo commands because it expected an obsolete lowercase CLI name. The actual source-defined output is `Retro Fetcher 0.1.0-dev`. The original failure record was preserved; a separate successful reconciliation rechecked log hashes, compiler provenance, and frozen artifact bytes. It did not change product behavior.

These checks qualify the implementation and local continuation behavior. They do not assert live provider availability, resolve absent catalog sources, or replace the user's acceptance run. Preview installation is recorded separately on the issue.

## Screenshots

### Original partial run

![Original partial run with one verified file and the continuation action](dark-partial-complete.png)

### Catalog readiness after remaining-source discovery

![Both catalogs and their distinct readiness counts](dark-discovery-complete.png)

### Compact light-theme catalog review

![Selected source, ambiguity, no-match and review states in the compact catalog table](light-catalog-results.png)

## Continuation origin after draft edits

Regression scenario for [#182](https://github.com/zevarix/retro-fetcher/issues/182):

1. Complete a partial approved run and prepare its remaining sources.
2. Confirm the notice labels the immutable count as **Earlier run · N components needed sources**. This is provenance from the earlier run, not the current plan total or remaining-search count.
3. Discover a source and add another catalog through Browse catalogs.
4. Inspect the full overview, selected-catalog review, and frozen download review. The origin notice retains its past-tense label and original number; current catalog, included-component, and selected-download counts describe the edited draft separately.
5. Repeat in a compact dark window. Confirm the notice wraps without hiding the table or primary action.
6. Compare the earlier approved workspace before and after the exercise; its approval, result records and payloads must remain unchanged.

The issue records exact candidate revisions and native evidence as qualification proceeds. This checklist does not itself claim a passing native run.

## Approved batch reopening

Regression scenario for [#184](https://github.com/zevarix/retro-fetcher/issues/184):

| Workspace state | Expected native reopening and next step |
| --- | --- |
| All selected files verified; other components lack sources | Open download folder lands on recorded Activity. Verified outcomes and partial Handoff remain visible; Prepare remaining sources creates or reuses the separate draft. |
| A selected file was stopped or failed | Recorded Activity exposes the recovery review. Review the actual remaining selected files before applying recovery; completed work is retained. |
| User opens Plan's frozen Download review for an existing run | The action says Review remaining files and explains that it reviews recorded outcomes and remaining selected downloads. It does not promise an immediate fresh transfer. |
| Fresh unapproved draft | Ordinary source review and Start download guidance remain available after the destination check. |

Inspect both platforms, including a compact window. Compare the original approved payloads and records before and after read-only reopening. Exact revisions and passing evidence belong in the issue/PR qualification record; this checklist is not a runtime pass claim.

## Singular and plural counts

Regression scenario for [#190](https://github.com/zevarix/retro-fetcher/issues/190):

Inspect one-catalog and multiple-catalog plans, Activity, Handoff and the existing-run summary. Exactly one uses **catalog** or **component**; zero and multiple values use the plural. In recovery review, check one eligible component, one preserved verified component, and zero/multiple excluded components. For a grouped failure, inspect the affected-component label too. Counts, row identity, recovery scope and file outcomes remain unchanged.

The retry-scope banner and shared-transfer active-component count must also use
singular for one. In a stopped run with one eligible retry and one preserved
verified component, inspect both the banner and the right-side recovery review.

Storage also needs zero, one and multiple-file observations: inventory category
cards, the exact removal review summary, the incomplete-data warning, and live
progress with both known and unknown totals. Expect **1 file**, **1 incomplete
file**, **1 file inspected**, and **0 of 1 file / 1 of 1 file**; zero and multiple
use **files**. The count preceding **of** remains completed work, while the noun
agrees with the total. Inventory bytes remain **measured** and later validation
bytes remain **read locally**; only the cleanup result reports removed bytes.
These wording checks do not change cleanup scope or establish the separate
busy-indicator responsiveness gate in #187.
