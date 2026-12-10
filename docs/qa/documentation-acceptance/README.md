# Documentation acceptance and native screenshot inventory

Owner: [#211](https://github.com/zevarix/retro-fetcher/issues/211).

This is the internal capture and walkthrough plan for the maintained guides and
their website presentation. It is not a native acceptance report. Unchecked
walkthroughs remain pending until an executor records the actual result and
evidence. S01–S03 are complete for the bounded first-download sample, and S04
is complete for the bounded Sources walkthrough. S05/S06 now have three
qualified Intel Mac originals, and their bounded Windows and Intel Mac native
walkthroughs passed. The [recovery, Storage and torrent continuation](2026-12-09-recovery-storage-sharing.md)
adds eligible retry, selected-run Storage, genuine torrent target/companion
review, the Download-only choice and an actual isolated sharing session.
All ten capture briefs now have qualified images; the 20-image inventory and
platform-specific walkthrough boundaries are recorded below. The
[20-guide source audit](2026-12-09-guide-audit.md) records all maintained guides.
The [final walkthrough record](2026-12-09-final-walkthroughs.md) completes the
bounded Intel Mac sharing and ordinary Retro Distro receiver observations and
records the sample-version and catalog-rematching guide corrections.
Image coverage and source review do not complete unperformed native scenarios.
Keep this file outside the published page map.

## Baseline and boundaries

The source audit for this plan used commit
`987d0625649a89fab21c5a2456ef4db612a9da39`, tree
`9933d913bc2ba11d39e3aefe967f8a863a7456e1`. The 20 maintained guide paths come
from [the website page map](../../../website/scripts/pages.mjs), not every
historical Markdown record in the repository.

The latest full source audit uses
`7200ef19cbd87b5a31e9fe7bd3e53da3e379a23b`. Its relevant application/build
inputs match the qualified `2b44a78` candidate. The source audit and bounded
new or retained native observations are recorded separately in the two reports
linked above. Its integration-base supplements inspect #242 and #246 through
`eec533e`. The later shared Handoff refactor and collection-return action keep
their own current-build native acceptance; older screenshots and receipts are
not relabelled as evidence of those changes.

- [Integrated redesign acceptance #204](https://github.com/zevarix/retro-fetcher/issues/204)
  supplies the redesigned Plan, Browse, Activity and Settings baseline.
- [Shared destinations #221](https://github.com/zevarix/retro-fetcher/issues/221)
  and [its integration #222](https://github.com/zevarix/retro-fetcher/pull/222#issuecomment-7545235750)
  supersede instructions requiring a new visible destination for every desktop
  review. Reopening, Handoff and Storage must follow the selected saved run.
- [The first image slice #224](https://github.com/zevarix/retro-fetcher/issues/211#issuecomment-7544257441)
  published Browse, Components and Diagnostics. The retained-image slice below
  adds Sources controls, saved sharing limits and reopened Activity. The later
  [first-download walkthrough](2026-12-09-first-download.md) completes S01–S03
  with four native sample images. The [Sources walkthrough](2026-12-09-sources.md)
  completes S04 and replaces its earlier controls-only image. The new
  [batch and partial-Handoff walkthrough](2026-12-09-batch-handoff.md) supplies
  three qualified Mac originals for S05/S06 and completed bounded native
  walkthroughs on Windows and Intel macOS. The recovery/Storage/torrent
  continuation adds seven qualified Windows originals for S07–S10. A brief can
  require several images. The actual labelled sharing-session fixture and its
  controls/persistence are separate from metadata-only review images. The
  invalid-partial and CLI-restart results are recorded explicitly.
- This work does not close the broader collection/provider campaign in
  [#167](https://github.com/zevarix/retro-fetcher/issues/167), qualify a public
  release, or complete the download/changelog work in
  [#216](https://github.com/zevarix/retro-fetcher/issues/216).
- Historical candidate notes and QA reports retain their identified revisions.
  In particular, [first-candidate notes](../../first-release-notes.md) describe
  `aed227f`; an older recorded new-destination restriction is not current
  desktop guidance. Direct CLI workspaces retain their own approval contract.

Before execution, reconcile current main, #211 comments, relevant open PRs and
active native-session ownership. Record any source changes since this baseline
and update only affected instructions, capture briefs and reuse decisions.
Acquire an isolated fixture session before changing preferences or launching
work. Do not reuse or close another person's or agent's active application.

## Evidence required for a result

Source review can establish that the documentation agrees with implementation.
A build can establish that site pages generate and local links resolve. Neither
establishes that a person can follow the native workflow. Record those checks
separately.

For each guide walkthrough, record the exact guide revision, application source
revision/tree, executable or package identity, platform, fixture, steps actually
performed, expected result, observed result and retained evidence. An accepted
older capture can be reused only after its original bytes, relevant source
compatibility, displayed state and publication privacy have been checked.

Use these dispositions consistently:

| Disposition | Meaning |
| --- | --- |
| Pending | The required observation or evidence has not been obtained. |
| Passed | The stated procedure was exercised on the identified build/platform and its result was personally inspected. |
| Failed | An observed result contradicts the documented behavior; link the owning defect and retain the evidence. |
| Blocked | A named prerequisite, fixture or session is unavailable; record what will unblock the check. |
| Not applicable | Give the concrete reason that the check does not apply to this guide or platform. |

A stopped, partial or failed run can be a successful documentation check when
that is the intended fixture outcome. It must remain labelled as that outcome.
A screenshot of a transfer counter does not prove DAT verification, and a
recorded Activity result does not prove a later current-file Handoff result.

## Controlled fixture set

Use synthetic or redistributable inputs and isolated local preferences,
workspaces and sharing state. Retain input hashes and a small expected-outcome
manifest. Use the ordinary public-source recipe in the
[batch and partial-Handoff record](2026-12-09-batch-handoff.md#fixture-boundary-and-expected-results)
for F-BATCH and the selected-run F-SHARED checks. Retained #204/#222 recipes
remain candidates for separately identified recovery, conflict or Storage
checks; their transport and generated-plan boundaries do not describe the new
recipe. Do not edit approval markers or result journals to manufacture success.

| Fixture | Seed and expected scope | Use and dependency |
| --- | --- | --- |
| F-SAMPLE | The exact `dmg-acid2.dat` and GitHub release from [Getting started](../../getting-started.md): `dmg-acid2.gb`, 32,768 bytes, SHA-256 `464e14b7d42e7feea0b7ede42be7071dc88913f75b9ffa444299424b63d1dff1`. Expected completed Handoff: 1 verified, 0 remaining. | S01–S03 and the first-download walkthrough. Confirm the public release asset and source configuration when executing. A preseeded-byte run does not establish fresh network transfer. |
| F-BATCH | Two synthetic catalog identities expect the same F-SAMPLE payload; Catalog B also contains one source-less synthetic component. Ordinary GitHub discovery and plan composition produce 2 selected / 1 unresolved / 0 skipped, with one deduplicated source locator. The separate unapproved skip draft has 2 selected / 0 unresolved / 1 skipped. | S05/S06 use the exact DAT, source, plan and expected-outcome hashes in the new batch record. Main Handoff is 2 verified / 1 remaining, with Catalog A 1/0 and Catalog B 1/1. The bounded native checks passed on Windows and Intel macOS. |
| F-SHARED | The new recipe approves the neighbor run first and the main batch second in one destination. Visible outputs are `neighbor/dmg-acid2.gb` and `dmg-acid2.gb`, plus an unrelated sentinel. Each approval creates its own namespaced run state. | Windows and Intel Mac readback covers saved-run choice, Cancel preservation, verified reuse with zero received bytes, main Handoff 2/1 and neighbor Handoff 1/0. Recovery, output conflicts and Storage remain separate checks; retained #222 evidence may apply only after its own qualification. |
| F-RECOVERY | A controlled interrupted/failed selected transfer with a preserved verified component and an exact eligible-retry subset. Use a separate controlled checkpoint requiring explicit restart if the ordinary stopped run does not exercise that state. | S07. Stop/reopen/retry evidence from #222 may cover ordinary recovery after qualification. Explicit restart needs its own matching observation; it is not implied by an eligible-retry screenshot. |
| F-STORAGE | A selected saved run with completed cache, a separately reviewed incomplete-discard case, protected output/verified files and a neighboring run's cache. Record every fixture file's relative path, size and hash before any removal. | S08. Reuse the accepted #222 named-run/legacy evidence where applicable. An actual removal must use an owned disposable fixture and retain its before/after comparison. |
| F-TORRENT | An owned or redistributable v1 multi-file torrent whose selected DAT target crosses a piece boundary, requiring an unselected companion. Record metadata identity, selected members, companion requirement and transfer/output estimates. | S09 and the reviewed-choice part of S10. Metadata-only review does not prove available peers or successful sharing. Use the qualified #205/PR #210 recipe if its exact evidence is recoverable and applicable. |
| F-SHARING | Eligible verified, authorized torrent files and an actual sharing session with independent Pause/Resume/Stop controls. Use isolated local sharing preferences and ledger. | S10. Requires a qualified sharing fixture/session. The #204 HTTPS fixture has no eligible torrent sharing members; its empty Sharing tab cannot satisfy this requirement. |

Keep generated payloads, private host paths, local transport settings and
machine-specific receipts out of this repository. Keep sufficient recipe and
hash evidence to reproduce the controlled state. If a fixture changes the
application binary or transport behavior, record that delta and retain its
visible build label; never describe it as an unchanged production run.

## Platform and capture coverage

Walk the affected first-download, source, batch, recovery, Storage and Handoff
instructions on Windows and Intel macOS, recording their actual OS and app
identities. Check platform-specific package launch, file dialog, path and
clipboard/open-folder instructions on the platform concerned. A macOS
screenshot does not qualify Windows behavior.

For each changed native surface, inspect the normal 1280 × 800 logical window
and the supported 1000 × 680 minimum where relevant. Record physical pixel size,
scale/DPI and whether the image includes the title bar. Inspect light and dark
native themes across the relevant layouts; retain only the images needed to
explain the guides. Publication does not require duplicate images of every
identical state on both platforms.

For a retained capture, compare the displayed labels/layout and the behavior
being claimed with current source. A source-compatible older image keeps its
original build caption. Do not relabel its pixels with a newer commit. Recheck
changed destination, saved-run chooser and Storage/Handoff behavior against the
#221 implementation.

## Ten guide capture briefs

S01–S03 have qualified images and a completed Windows/Intel Mac first-download
walkthrough. S04 has a saved-state image and a bounded Sources walkthrough on
both platforms. S05/S06 image coverage is complete with three qualified Mac
originals; bounded native checks passed on Windows and Intel macOS.
S07–S10 have qualified Windows images; platform-specific native results and
their limits are explicit below. The final receiver and Mac sharing results are
recorded separately from the older published images. Asset names are proposed
unless explicitly marked as qualified or published. Use
`docs/screenshots/` for approved images and register each actual file in
[the asset map](../../../website/scripts/pages.mjs). Preserve the textual steps.

| Brief | Image coverage | Observations and limits |
| --- | --- | --- |
| S01–S03 | Complete: four sample images | Native Windows/Intel Mac and both shell-specific CLI paths passed; see the first-download record. |
| S04 | Complete: saved Sources configuration | Windows/Intel Mac ordering, scopes, save/relaunch and sample discovery; known presentation findings remain explicit in the Sources record. |
| S05 | Complete: two qualified Mac originals for catalogs and download review | Bounded Windows/Intel Mac native and separate Windows CLI checks passed. See S07 for the distinct recovery observations. |
| S06 | Complete: one qualified Mac original for selected-run partial Handoff | Windows/Intel Mac current-file, Recheck, Copy/Open and no-folder checks passed. Actual Stop/Recheck supplements preserved 641 Windows files and seven Mac files. The retained Intel Mac receiver completed FixDAT generation, source scan/hash, catalog rematching, reviewed Archive copy/verification and completeness at 1 Verified / 0 Missing. This does not qualify the newer portable-return workflow. |
| S07 | Complete: stopped run and eligible-retry review | Fresh Windows and Intel Mac Cancel/retry, invalid-partial classification, CLI restart and desktop refresh passed. Each restart freshly verified 32 KiB and preserved all other files. #240 tracks the missing batch desktop action reproduced on both platforms. |
| S08 | Complete: selected-run inspection and incomplete-removal review | Fresh Windows and Intel Mac completed/incomplete cleanup and chooser Cancel passed, preserving sibling-run cache and every other file. Retained Mac legacy observations keep their stated limits. |
| S09 | Complete: genuine-fixture target and companion review | Windows and Intel Mac target/companion navigation passed, including normal Light and compact Dark. Both correctly displayed the unavailable transfer estimate and 24 KiB verified-output estimate. |
| S10 | Complete: saved limits, Download-only choice and an actual sharing session | Windows and Intel Mac choice, actual local transfer, Pause/Resume/Stop and relaunch persistence passed. The session fixtures retain their QA loopback identities. Confirmed application upload remained zero; no public-peer or limit-enforcement result is inferred. |

### S01 — Sample review

- Guide: [Getting started — review the candidate](../../getting-started.md#3-open-the-dat-and-review-the-candidate).
  Published asset: `sample-review.png`.
- Required state: Plan's ROM review shows the sample DAT, its one expected
  `dmg-acid2.gb` component and the exact
  `mattcurrie/dmg-acid2@v1.0` candidate before approval. Listing evidence must
  remain distinct from a verified result.
- Seed: F-SAMPLE with GitHub Releases enabled for the specified release. Record
  the saved settings and discovery result used for this capture.
- Provenance/privacy: standard capture record below; public sample names only,
  no personal repository scopes, home directory or unrelated status message.
- Platform/review: walk on both platforms; publish one clearly labelled native
  image. Check its exact candidate text and compact layout.
- Completed: both native platforms discovered the exact public release and
  opened ROM details through ordinary navigation. Normal and compact review
  layouts were inspected. The published Mac frame shows the catalog, expected
  component, release scope and tentative listing evidence. See the
  [first-download record](2026-12-09-first-download.md).

### S02 — Download approval

- Guide: [Getting started — approve and download](../../getting-started.md#4-approve-and-download).
  Published asset: `sample-download-review.png`.
- Required state: one selected sample, reviewed destination, successful output
  checks and a ready-to-start control. Keep selection and destination evidence
  visible together.
- Seed: the same F-SAMPLE review as S01; use an owned neutral destination.
  Shared-folder admission and conflict handling are separate walkthrough checks.
- Provenance/privacy: record the exact selected run/review and capture identity.
  Prefer neutral fixture paths; do not remove an error or build qualifier by
  cropping the image into an apparent success.
- Platform/review: verify folder selection and path behavior on Windows and
  macOS; inspect the approved native image at normal and compact layout.
- Completed: the post-#221 candidate passed typed-path entry on Windows and
  native folder selection on both platforms. Chooser Cancel preserved the prior
  review. Normal and compact review layouts were inspected; the published Mac
  image shows the checked destination and ready action for the fresh sample run.

### S03 — Completed verified sample

- Guide: [Getting started — completed sample](../../getting-started.md#4-approve-and-download).
  Published assets: `sample-verified.png` and `sample-handoff.png`.
- Required state: Activity identifies the one verified sample component and its
  next action. The walkthrough separately records Handoff at 1 verified,
  0 remaining; transferred bytes alone are insufficient.
- Seed: complete the same F-SAMPLE run through its actual executor. Preserve
  its approved definition, results and current verified bytes.
- Provenance/privacy: relate the image to S01/S02's run; record whether bytes
  were downloaded or reused. Do not label reused existing bytes a fresh transfer.
- Platform/review: verify completed result and Handoff on both platforms; a
  single representative Activity image can serve the guide.
- Completed: both native runs downloaded 32,768 bytes into initially empty
  destinations, recorded one verified component, and returned 1 verified / 0
  remaining from Handoff. Independent output hashing matched the sample DAT.
  The guide uses separate Mac Activity and current-Handoff images from that run.

### S04 — Sources and saved preferences

- Guide: [Configure sources — desktop setup](../../sources.md#set-up-the-desktop).
  Published image: `settings-sources.png`.
- Required state: Settings → Sources with enabled routes, source ordering,
  configured scopes and a saved-preferences confirmation.
- Seed: isolated preferences with public F-SAMPLE GitHub scope and disabled
  synthetic Archive/custom-directory examples. Save and close/relaunch retained
  exact preferences; a single post-relaunch discovery selected the intended
  public sample on both platforms.
- Completed: Windows and Intel macOS exercised provider/group and MiNERVA child
  moves, explicit scope actions, draft retention, save and persistence. Windows
  also exercised a group pointer drag; Mac ordering used arrows. The report
  distinguishes these observed paths from unperformed gestures and broader
  provider qualification.
- Published state: a fresh Intel Mac Light frame shows GitHub enabled and first,
  the public release, reordered disabled MiNERVA scopes and the configured
  custom-directory example, with **Preferences saved** in the footer. Its
  original 2560 × 1656 bytes replace the earlier disabled-route Windows frame.
- Platform/privacy: normal and compact native states were inspected on both
  platforms, with Light/Dark coverage and public/synthetic fields. The complete
  [Sources record](2026-12-09-sources.md) preserves the validation-message issue,
  transient Mac native-title observation, identities and capture limits.

### S05 — Batch review

- Guide: [Catalog batches — desktop run](../../catalog-batches.md#run-a-batch-in-the-desktop).
  Published assets: `batch-catalogs.png` and
  `batch-download-review.png`.
- Required state: several catalog identities, exact selected scope and distinct
  unresolved/skipped counts before approval. Do not present selected-transfer
  completion as complete catalog coverage.
- Seed: F-BATCH, retaining each catalog's identity and known outcome manifest.
  Confirm the explicit-skip variant during the walkthrough even if the main
  image uses zero skipped components.
- Provenance/privacy: record the frozen review identity and use synthetic
  catalog names only. Include labels needed to interpret the counts.
- Platform/review: walk review and subset approval on both platforms; inspect
  wrapping and reachable actions at the minimum size.
- Qualified state: two unmodified 2560 × 1656 Intel Mac Light originals from
  ordinary build `2b44a78` show the named catalogs and the frozen download review.
  The main review has 2 selected / 1 unresolved / 0 skipped, one 32,768-byte
  source estimate and a 65,536-byte component-output estimate. Mac native execution
  exercised explicit skip/restore, compatible shared-destination approval and
  a separate remaining-source draft; normal/compact Light/Dark states were
  inspected. These new images replace the former dependency on #204 captures.
- Completed Windows native coverage: the same bounded review, skip/restore,
  shared-destination and remaining-source checks passed, with normal Light and
  compact Dark states inspected. The separate Windows CLI supplement passed
  its actual composition, preview, approval, download/status and Handoff commands;
  it remains distinct from the native walkthrough.
- Remaining coverage: the [recovery continuation](2026-12-09-recovery-storage-sharing.md)
  adds fresh Windows/Intel Mac Cancel and eligible retry, plus actual CLI
  partial restarts and desktop refresh on both platforms. See the
  [batch record](2026-12-09-batch-handoff.md), including the CLI summary wording
  finding and the limits of per-component byte counters.

### S06 — Partial Handoff

- Guide: [Handoff — check current files](../../retro-distro-handoff.md#check-the-current-files).
  Published asset: `handoff-partial.png`.
- Required state: selected saved run and catalog identities, a completed useful
  partial check, verified/remaining counts, qualified folder and recheck action.
  The folder must belong to the shown run, including the new namespaced layout.
- Seed: F-BATCH's 2 verified / 1 remaining state, or a separately documented
  equivalent. F-SHARED establishes explicit run choice and prevents accidental
  attribution of another run's files.
- Provenance/privacy: keep the returned relative layout intelligible without
  exposing a private path. Retain the actual current-file check evidence and
  distinguish it from the run's historical Activity results.
- Platform/review: exercise run choice, Recheck, Copy and Open where documented
  on both platforms. Record a stopped check and a completed no-folder check as
  separate outcomes; neither implies the other.
- Qualified state: an unmodified 2560 × 1656 Intel Mac Light original from
  ordinary build `2b44a78` shows the selected main run at 2 verified / 1 remaining,
  its catalog identities, current qualified folder and Recheck. This new capture
  replaces the former #204/#222 image dependency. Both native walkthroughs
  exercised explicit neighbor/main choice, Cancel, Copy/Open and a controlled
  no-folder result at 0/3, followed by exact-byte restoration and Recheck at 2/1.
  The [batch record](2026-12-09-batch-handoff.md) retains the platform-specific
  clipboard, theme, Finder and cleanup limits.
- Stopped-check supplement: the unchanged Windows app completed one actual
  Recheck → Stop attempt on the 201-row recovery run. The stopped view offered
  no qualified-folder Copy/Open action. Recheck restored 201 verified /
  0 remaining, and all 641 files stayed unchanged. The original stopped frame
  remains evidence-only; see the
  [continuation record](2026-12-09-recovery-storage-sharing.md#s06-supplement--stopped-handoff-on-windows).
- Mac stopped-check supplement: an approved generated 64 MiB reuse fixture
  exposed an actionable Recheck → Stop, with no qualified-folder Copy/Open
  controls. A subsequent Recheck reported 1 verified / 0 remaining; all seven
  files retained their bytes and metadata at both stages. The earlier small
  fixture completed too quickly and is not counted as Stop evidence.
- Receiver supplement: the retained Intel Mac Retro Distro `88ebc6c` completed
  FixDAT generation, source scan/hash, explicit catalog rematching, reviewed
  Archive copy/verification and completeness at 1 Verified / 0 Missing. The
  [final record](2026-12-09-final-walkthroughs.md) retains the initial missing
  DAT-version failure and the correctly held pre-match Archive request. The
  guide now explains both prerequisites. The partial-Handoff image itself does
  not establish receiver execution or S07 recovery, and this older build does
  not establish native acceptance of the later collection-return workflow.

### S07 — Recovery and explicit restart

- Guide: [Troubleshooting — continue a selected transfer](../../troubleshooting.md#continue-a-selected-transfer).
  Published illustrations: `activity-reopened-run.png` and `recovery-review.png`.
  Separate Windows and Intel Mac explicit-restart observations are recorded
  below; the published image illustrates eligible retry, not explicit restart.
- Required state: the controlled stopped/failed run, preserved verified work,
  exact eligible retry subset and selected run identity. A checkpoint requiring
  restart must show the separate progress-loss explanation before restart.
- Seed: F-RECOVERY and F-SHARED. Use actual Stop and reopen behavior, or retained
  accepted evidence of that sequence; do not manufacture it by editing journals.
- Provenance/privacy: retain before/after identities and outcomes, including any
  intermediate failure. Caption the intended stopped/failed state accurately.
- Platform/review: walk open-folder/run choice, Cancel, eligible retry and any
  documented explicit restart on both platforms. Confirm original output is
  preserved and counts refer to run rows, not a filtered display position.
- Published state: Windows #222 `native27-reopened-stopped-run.png` shows
  72 verified, 927 pending and one stopped component after reopening, plus
  Resume, Retry remaining and View Handoff. It is an owned 1,000-row synthetic
  reuse fixture, with no fresh network-transfer claim.
- New qualified state: unchanged Windows `2b44a78` shows **120 eligible /
  80 recorded verified** in the owned 200-row run. Cancel preserved all 291
  files; applying the retry completed all 200 while preserving the earlier
  verified output. Normal Light and compact Dark frames were inspected; the
  original normal Light frame is published. Retained Mac proof shows 951
  eligible / 49 recorded verified and completed retry, but not recovery Cancel.
- Explicit restart: actual native retry classified a deliberately supplied
  invalid cache checkpoint as **Partial needs restart** in a new 201-row run.
  The documented CLI fallback used the exact saved snapshot, printed approval
  digest, visible destination and run row 201. It downloaded/verified the
  32 KiB public sample, removed only the two fault files and preserved 637 other
  files. Reopening that same saved run refreshed Activity and current Handoff
  to 201 verified / 0 remaining. This cache fault is not an interrupted-network
  claim. Exact identities and comparison receipts are in the recovery record.
- Fresh Mac supplement: Cancel preserved all 456 files in a 400-row stopped
  run; Resume reopened the 352-row eligible review, and Retry completed all
  400 while preserving earlier output. A separate 401-row run reproduced
  invalid-partial exclusion. The exact CLI restart freshly verified 32 KiB,
  removed only two fault files and preserved 1,225 other files; reopening
  refreshed current Handoff to 401 verified / 0 remaining. The audit found and
  natively reproduced the missing per-row
  batch restart action; [#240](https://github.com/zevarix/retro-fetcher/issues/240)
  owns it. The guide describes the verified CLI fallback and separate
  single-plan controls. No invented desktop restart review is documented.

### S08 — Storage inspection and removal review

- Guide: [Troubleshooting — inspect storage](../../troubleshooting.md#inspect-storage-before-removing-cache).
  Qualified assets: `storage-inspection.png` and `storage-removal-review.png`.
- Required state: selected saved-run identity, category counts, exact reviewed
  candidates, protected output and the incomplete-discard consequence. Include
  the chooser as a detail frame only if the procedure is otherwise unclear.
- Seed: F-STORAGE within F-SHARED. Before any removal, record file hashes for the
  selected run, sibling run, verified output and unrelated sentinel.
- Provenance/privacy: show relative synthetic paths and the actual review scope.
  Preserve the untouched original image and record any crop. Apply/removal
  evidence is separate from a review screenshot.
- Platform/review: on both platforms verify chooser Cancel retains the prior
  review, inspection remains on the selected run, and reviewed removal preserves
  the other run. Reuse accepted platform-specific evidence where applicable.
- New qualified state: normal Light inspection identifies the Maple saved run;
  the scrolled compact Dark removal review shows both incomplete paths and the
  progress-loss warning. The separate Windows removals deleted exactly one 3-byte
  completed cache and two incomplete files / 195 B, preserving the sibling run
  and every other file. Chooser Cancel preserved all 433 baseline files.
- Retained Mac proof independently requalifies one named-run 3-byte completed
  cleanup with 2,032 other entries unchanged and chooser/picker Cancel. Its
  private-path originals remain unpublished. The fresh Mac fixture also passed
  completed/incomplete removal: one 3-byte cache followed by two files / 195 B,
  with all 818 other files unchanged. Chooser Cancel preserved all 821 files.
  No new legacy-removal result is inferred. See the recovery/Storage report.

### S09 — Torrent targets and companions

- Guide: [Torrent sharing — metadata and transfer](../../torrent-sharing.md#discovery-metadata-and-transfer).
  Qualified assets: `torrent-targets.png` and `torrent-companions.png`.
- Required state: Plan → Torrent files, selected DAT targets, companion
  requirements and separate Transfer estimate / Verified output figures.
  Neighboring piece bytes must not appear to be additional DAT-qualified output.
- Seed: F-TORRENT with a documented piece boundary and exact member selection.
- Provenance/privacy: retain metadata and expected estimate calculations.
  Use owned names; inspect tracker/peer details and local paths before publication.
- Platform/review: inspect target/companion navigation and estimates on both
  platforms, including compact width. Publish enough frames to explain both
  groups without making the text illegible.
- New qualified state: the unchanged Windows app admits the genuine fixture's
  derived portable plan and shows one 24 KiB target and one 8 KiB companion in
  normal Light and compact Dark. Independent metadata checks establish the
  actual two-piece geometry. The reopened UI correctly reports **Transfer
  estimate unavailable / Verified output · 24.0 KiB**; its known 32 KiB piece
  window is not presented as an available UI estimate.
- Fresh Intel Mac supplement: the same genuine-fixture portable plan showed
  the 24 KiB target in normal Light and 8 KiB companion in compact Dark, with
  the same unavailable transfer estimate. The executor and maintainer inspected
  both original frames. Open plan did not parse the `.torrent` or demonstrate
  public-peer discovery. Those claims are outside these review images.

### S10 — Sharing choice, session controls and limits

- Guide: [Torrent sharing — sharing and limits](../../torrent-sharing.md#understand-desktop-sharing-before-approving).
  Qualified illustrations: `settings-sharing-limits.png`,
  `sharing-choice.png` and `sharing-session.png`.
- Required state: the reviewed sharing/Download only choice; an eligible session
  in Activity → Sharing with its independent Pause/Resume/Stop controls; saved
  upload-rate and ratio settings in Settings → Torrent Sharing.
- Seed: F-TORRENT for the review and F-SHARING for the session. Record the
  authorized content and expected session ownership. Test settings with isolated
  preferences and preserve the original values.
- Provenance/privacy: record actual session state and confirmed upload totals.
  Do not imply an upload occurred merely because controls are visible. Exclude
  peer addresses, private paths and unrelated sharing jobs from published images.
- Platform/review: check choice persistence, saved normalized fields and the
  separate download/sharing control scopes on both platforms. Label each image
  by its actual native theme and platform.
- Published state: unchanged Windows #207 `sharing-1280-dark.png` shows an
  unlimited upload rate, normalized ratio 1.200 and **Preferences saved**.
  It illustrates saved values, not active uploads or enforcement of the limits.
  The #204 normalized-settings candidate has an unrelated cleanup footer and
  was not published.
- New qualified choice: the unchanged Windows app expands the target-only
  review scope and toggles Sharing On/Off with **Download only**. Its primary
  action changes between **Download and share** and **Start download**. The
  published compact Dark frame shows Download only checked before any transfer.
- Actual Windows session: the labelled v2 loopback fixture genuinely verified
  the 24 KiB target and admitted target-only sharing. Pause survived relaunch,
  Resume restored Sharing, and Stop survived a second relaunch with no app
  endpoint. All 10 run files and 641 earlier files stayed unchanged. The seeder
  supplied 32 KiB; application confirmed shared bytes remained zero.
- Fresh Intel Mac choice and session: after the user released the input hold,
  a newly logged Sharing Off/On/Off check passed without starting that download.
  The separately approved labelled v2 fixture then verified the 24 KiB target,
  restored Paused after relaunch, resumed, and restored Stopped after a second
  relaunch without an active sharing listener. All ten run files retained their
  bytes and metadata. Confirmed application upload remained zero. The
  [final record](2026-12-09-final-walkthroughs.md) preserves the canceled action,
  actual runtime results, capture review and process cleanup separately.

## Qualified assets and retained evidence

[The screenshot provenance record](../../screenshots/README.md) owns the hashes,
crop details and qualification of the 20 maintained images, including seven
new Windows recovery/Storage/torrent originals. The exact build, deployment and
live website evidence for that publication is recorded in
[PR #241](https://github.com/zevarix/retro-fetcher/pull/241#issuecomment-7569740376)
and the [final record](2026-12-09-final-walkthroughs.md). The subsequent
two-guide correction retains its own candidate and publication checks; native
qualification alone does not establish website delivery or acceptance.

| Asset | Existing claim and reuse boundary |
| --- | --- |
| `browse-picks.png` | Intel macOS, light, 2560 × 1560 crop; retained catalog picks. It does not qualify the new saved-run chooser. |
| `activity-components.png` | Intel macOS, dark, 2560 × 1658 native window; recorded component outcomes. It does not establish current Handoff qualification. |
| `activity-diagnostics.png` | Intel macOS, dark, 2560 × 900 crop; diagnostic summary/reason. The crop excludes private paths and does not prove unshown details. |
| `settings-sources.png` | Intel macOS, light, 2560 × 1656 original window; GitHub enabled for the public sample, reordered MiNERVA scopes and **Preferences saved**. Disabled example scopes do not establish provider availability. |
| `settings-sharing-limits.png` | Windows, dark, 1920 × 1200 client capture; saved example limits and confirmation. It does not establish an active sharing session. |
| `activity-reopened-run.png` | Windows, light, 1920 × 1200 client capture; reopened stopped synthetic run and recovery actions. It does not display the retry or explicit-restart review. |
| `sample-review.png` | Intel macOS, light, 2560 × 1656 original window; the exact public sample's ROM details and tentative GitHub listing match. |
| `sample-download-review.png` | Intel macOS, light, 2560 × 1656 original window; one selected file, checked neutral destination and ready Start action. |
| `sample-verified.png` | Intel macOS, light, 2560 × 1656 original window; one verified sample after a fresh 32,768-byte download. |
| `sample-handoff.png` | Intel macOS, light, 2560 × 1656 original window; the same sample's current-file check at 1 verified / 0 remaining. This is not S06's partial result. |
| `batch-catalogs.png` | Intel macOS, light, 2560 × 1656 original window; two named synthetic catalogs retain their identities, with two ready components and one without a source. This is a controlled public-sample fixture. |
| `batch-download-review.png` | Intel macOS, light, 2560 × 1656 original window; checked destination and 2 selected / 1 unresolved / 0 skipped, with distinct unique-source and component-output estimates. Native success uses existing verified bytes. |
| `handoff-partial.png` | Intel macOS, light, 2560 × 1656 original window; selected main run's current-file check at 2 verified / 1 remaining, with its qualified folder and Recheck. It does not qualify a stopped check or receiving Retro Distro steps. |
| `recovery-review.png` | Windows, light, 1296 × 839 original frame; 120 eligible / 80 recorded verified with Cancel and Retry remaining. Actual preservation is recorded separately. |
| `storage-inspection.png` | Windows, light, 1296 × 839 original frame; Maple selected-run categories and separate review actions before removal. |
| `storage-removal-review.png` | Windows, dark, 1016 × 719 scrolled original frame; two incomplete candidates / 195 B, their exact paths and progress-loss warning. |
| `torrent-targets.png` | Windows, light, 1296 × 839 original frame; one 24 KiB DAT target in a genuine metadata-derived portable review. The reopened transfer estimate is unavailable. |
| `torrent-companions.png` | Windows, dark, 1016 × 719 original frame; one 8 KiB companion with output scope unchanged. This is not a peer/transfer result. |
| `sharing-choice.png` | Windows, dark, 1016 × 719 scrolled original frame; Download only checked, Sharing Off, target-only reviewed scope and Start download. No transfer was submitted. |
| `sharing-session.png` | Windows, dark, 1016 × 719 original frame; a real local transfer has verified the target and admitted Sharing, with Pause/Stop and zero confirmed shared bytes. The QA loopback title and caption identify the disposable transport fixture. |

The three original Mac Browse/Activity images retain their actual `3f9a1af`
qualification-fixture provenance.
The Windows sharing-limits image retains `424c287`; reopened Activity retains
`2b44a78`. Their original pixels and build labels are unchanged. The retained
image review used guide/source base `75587df50519e68bddb7221cb9752638b4f7c5dd`.
Source compatibility and publication inspection are recorded in the provenance
file; that retained-image publication did not launch a native session or perform
the 20-guide walkthrough. The later first-download images use the clean
`2b44a78` candidate against guide base `455e1c1`, with fresh native runs on both
platforms. The replacement Sources image uses the same clean candidate against
guide base `4e8115f`, with fresh ordering/scope/persistence checks on both
platforms. The three new batch/Handoff originals use the same ordinary
`2b44a78` candidate against guide/source base `bae0d5e`, with exact image and
executable hashes in the [batch record](2026-12-09-batch-handoff.md). Their
bounded native walkthroughs passed on Windows and Intel macOS. Refresh images
if relevant displayed behavior/layout changes or a
new caption would exceed their evidence.

The [#211 audit comment](https://github.com/zevarix/retro-fetcher/issues/211#issuecomment-7543722852)
contains the older candidate filename locators used above. The
[Windows #222 record](https://github.com/zevarix/retro-fetcher/pull/222#issuecomment-7544614866)
and [Intel Mac #222 record](https://github.com/zevarix/retro-fetcher/pull/222#issuecomment-7545113125)
identify retained evidence for separate recovery, conflict and Storage checks.
The new batch/Handoff recipe and readback now own S05/S06's image and selected-run
evidence; those briefs no longer depend on qualifying the older captures.
Read the original manifests and image bytes before accepting any retained
candidate for a remaining brief.

The #222 successful synthetic native runs reused existing bytes and recorded
zero received bytes. They do not establish fresh network transfer. Keep the
Mac ordinary-preview process-continuity limitation and its unperformed legacy
cleanup cases intact when summarizing that record.

## Complete guide acceptance checklist

Each row needs a recorded disposition and the relevant evidence before #211
closes. A source-only or historical guide can be accepted through its named
source/command checks; mark unperformed runtime checks explicitly. Do not expand
a documentation audit into an unrecorded broad provider campaign.

**Recorded dispositions:** [Getting started](2026-12-09-first-download.md) passed
the bounded sample workflow on Windows and Intel macOS, including the separate
PowerShell and POSIX CLI examples. [Configure sources](2026-12-09-sources.md)
passed its bounded native ordering/scope/save/relaunch/discovery walkthrough and
the Intel Mac Custom HTTPS CLI supplement, with the recorded application
presentation findings still open. These remain the two prior bounded passed
guide dispositions.

The [20-guide audit](2026-12-09-guide-audit.md) now records source checks and
execution dispositions for every maintained page, including the concrete
not-applicable reasons for indexes, explanatory pages and historical notes.
The [batch/Handoff record](2026-12-09-batch-handoff.md) retains bounded
Windows/Intel Mac review, skip, shared-run, continuation and Fetcher-side
Handoff checks plus the separate Windows CLI workflow. The
[recovery/Storage/torrent report](2026-12-09-recovery-storage-sharing.md)
adds fresh Windows and Intel Mac recovery, CLI partial restart, Storage,
stopped-Handoff/Recheck and torrent-review observations. It separately records
the actual Windows sharing session. The
[final record](2026-12-09-final-walkthroughs.md) completes the bounded Mac sharing
runtime and retained receiving-app workflow. Source comparisons with newer
implementations and unperformed broader scenarios retain explicit limits.

| Guide | Required check and expected interpretation | Evidence to retain |
| --- | --- | --- |
| [Overview](../../README.md) | All 20 maintained routes are reachable; task routing and current tab names agree with the app; release/acceptance limits remain explicit. | Source and generated navigation/link inspection. |
| [Install](../../install.md) | Follow the applicable Windows/macOS package launch and local-files instructions; distinguish package folder, visible destination, saved run and direct CLI workspace. Verify current package claims against the identified candidate. | Package/build identity and actual platform observations; no implied public release. |
| [Getting started](../../getting-started.md) | Complete F-SAMPLE from source configuration through review, approval, Activity and current Handoff. Follow the shell-specific CLI example separately. Restore isolated settings as appropriate. | S01–S03, exact sample/plan hashes, actual transfer result and 1/0 Handoff. |
| [Understanding DATs](../../understanding-dats.md) | Full DAT vs FixDAT, catalog identity, component counts and region semantics match the reviewed examples. Check World/untagged behavior against the guide's stated scope. | Source references and controlled plan/review observations; no whole-collection claim. |
| [Browsing catalogs](../../browsing-catalogs.md) | Browse metadata, inspect catalog details, retain picks across navigation, inspect effective region scope and add the chosen catalogs to Plan. | Existing Browse image compatibility check and actual workflow record. |
| [Configure sources](../../sources.md) | Save enabled providers, ordering and explicit scopes; reopen settings and discover the sample using the intended saved file. Distinguish discovery routes from transfer enablement and unsupported entries. | S04, preferences identity, controlled discovery observation. |
| [Catalog batches](../../catalog-batches.md) | Review multiple catalogs and useful subsets; preserve selected/unresolved/skipped distinctions; continue a selected run vs prepare a new source draft; admit compatible shared destinations and explain actual conflicts. | The batch record retains S05 and bounded native/CLI qualification. The recovery continuation adds eligible-retry evidence, with explicit-restart/platform limits separate. Preserve F-BATCH/F-SHARED identities and preservation limits. |
| [Activity](../../activity.md) | Navigate Components/Diagnostics/Sharing; compare selected-transfer progress with catalog outcome counts; inspect a stopped/failed result and its recovery action. | Existing image compatibility, native observations and S07 as applicable. |
| [Torrent sharing](../../torrent-sharing.md) | Review targets/companions and transfer/output estimates; distinguish metadata/peer wait/verification; verify reviewed sharing choice, separate controls and saved limits. | S09/S10 and exact authorized fixture/session evidence. |
| [Settings](../../settings.md) | Inspect Sources/Storage/Torrent Sharing navigation, saved preference behavior and selected-run Storage scope. Canceling the run picker retains the prior review. | S04/S08/S10 with platform-specific navigation and persistence results. |
| [Verification](../../verification.md) | Preserve listing vs transport vs DAT vs current-Handoff distinctions; verify the examples against source and controlled successful/mismatched/current-file cases. | Current expected hashes, source references and observed result classification. |
| [Handoff](../../retro-distro-handoff.md) | Open the intended saved run, qualify a useful partial subset, recheck current bytes and use its returned folder. Confirm new, legacy and direct CLI layout descriptions. Follow receiving-app instructions only on an authorized isolated Retro Distro fixture. | S06 image and bounded Windows/Intel Mac Fetcher-side checks qualified; actual Stop/Recheck preserved the recorded files on both platforms. The final Intel Mac receiver supplement passed ordinary FixDAT generation through reviewed copy/verification and refreshed completeness. New legacy/single-plan behavior, portable return or native acceptance of later source changes is not inferred. |
| [Troubleshooting](../../troubleshooting.md) | Exercise intended stopped/failed, eligible retry, explicit restart where applicable, source replacement and selected-run Storage review paths. Confirm only reviewed cache is removed. | S07/S08 and preservation comparison; distinguish instructions verified by source from actions actually performed. |
| [CLI](../../cli.md) | Check examples/flags against the identified CLI; run the bounded sample preview/approval/status/Handoff path and relevant recovery command. Preserve exact input digest and direct workspace semantics. | Command/version/output receipts; platform shell used; no broad adapter claim from the sample. |
| [Privacy and responsible use](../../responsible-use.md) | Check data/peer/upload boundaries against source and the capture redaction review. Download only must not imply anonymous peer communication. | Source mapping and publication privacy checklist. |
| [FAQ](../../faq.md) | Answers agree with task guides, current saved-run selection and release state. All onward links resolve. | Cross-guide/source comparison and generated links. |
| [Contributor workflow](../../contributor-workflow.md) | Code links, diagram and layout table match current ownership; new per-run, legacy and direct CLI distinctions remain coherent. | Source/diagram/link review; no unnecessary diagram regeneration. |
| [Contributing](../../../CONTRIBUTING.md) | Native/core check commands and documentation build instructions remain valid; native and automated acceptance are distinguished. | Manifest/script/source inspection and actual applicable documentation checks. |
| [Candidate build](../../candidate-build.md) | Packaging flags, toolchain/platform prerequisites and identity fields agree with scripts/manifests. Use an existing identified package receipt or a deliberately authorized package exercise. | Exact package recipe/manifest evidence; unexecuted platform packaging marked as such. |
| [First-candidate notes](../../first-release-notes.md) | Historical `aed227f` scope remains explicit and current guides are linked. Do not present its planned redesign or old destination rule as present-day behavior. | Pinned historical source and link review. |

### Cross-guide native checks

The checklists below are reusable criteria for subsequent guide/capture changes.
The linked reports above and the exact integration PR record this audit's
executed dispositions and limits; template checkboxes are not a separate result.

- [ ] Action names, tabs, dialogs and next steps match the identified build.
- [ ] Each guide is usable from its stated prerequisites without relying on an
  unexplained prior session, hidden fixture setting or private path.
- [ ] Shared destinations retain separate approvals/history; Open, Handoff and
  Storage use the intended saved run. Cancel/Escape preserve the previous state.
- [ ] Review distinguishes selected transfers, unresolved/skipped components,
  recorded outcomes and current verified output.
- [ ] Retry retains existing qualified work; explicit restart explains loss of
  the affected saved progress. Replacement sources create a new review.
- [ ] Storage review identifies its exact scope and consequence before Apply;
  the retained-file comparison supports any preservation claim.
- [ ] Windows/macOS differences are checked and accurately labelled.
- [ ] Every discrepancy has a corrected guide or a linked owning issue with an
  explicit remaining acceptance gap.

## Screenshot provenance and publication checklist

Maintain the public provenance in
[docs/screenshots/README.md](../../screenshots/README.md). Keep detailed local
receipts privately when they contain paths or host data. For each added image:

- [ ] Record screenshot ID, guide anchor, fixture ID and exact required state.
- [ ] Record application source commit/tree, executable/package hash, clean or
  modified build status and any fixture-only code/transport delta.
- [ ] Record actual OS/architecture, native theme, logical size, physical size,
  scale/DPI, frame inclusion and capture time.
- [ ] Hash and retain the original bytes. Record published-image hash and any
  crop rectangle or other transformation without changing application text.
- [ ] Personally inspect the original and final image at native size. Confirm
  the selected run, result state, counts and visible actions support the caption.
- [ ] Inspect catalog names, paths, source URLs, status/footer text, peer details,
  clipboard previews and unrelated windows for private material. Prefer a clean
  synthetic recapture when cropping would hide necessary scope or consequences.
- [ ] Write descriptive alt text and a short caption identifying platform/state
  and the next meaningful action. Keep existing textual steps usable without it.
- [ ] Link to the full-size published image when a guide-sized rendering cannot
  show details clearly. Do not shrink a dense whole window into unreadable text.
- [ ] Register the actual asset in the page map and confirm final bytes in the
  generated site match the approved publication bytes.

Record evidence with fields such as these; replace every pending value with an
actual observation or a named blocker before marking a check passed:

```text
Guide/check or screenshot ID:
Disposition: pending
Guide commit:
App commit / tree / executable identity:
OS / architecture / native theme:
Fixture and input hashes:
Expected state:
Actions actually performed:
Observed state and limitation:
Original capture hash / size / scale:
Published asset hash / crop:
Source-compatibility check for retained evidence:
Privacy and visual inspection:
Evidence location and inspecting person:
Remaining dependency or owning issue:
```

## Website and homepage acceptance

The published guide map remains 20 pages. This internal plan does not add a
sidebar route. Follow [website maintenance](../../../website/README.md).

The [first-download record](2026-12-09-first-download.md#website-checks-and-limits)
also records the completed 390 × 844, light/dark phone-width checks for the
homepage and the three guides published in #226. Their prior desktop checks
remain valid. The publishing PR records the new Getting Started page's exact
build, deployment and post-publication checks. The later Sources publishing PR
records the replacement image and revised guide's exact build, deployment and
desktop/phone checks in both site themes.

For the Catalog batches and Handoff publication, record the exact build and
successful deployment revision plus actual desktop/phone inspection in both
site themes in [PR #239](https://github.com/zevarix/retro-fetcher/pull/239) and
[#211](https://github.com/zevarix/retro-fetcher/issues/211). Include the three
images, their full-size links, current-query search and navigation. The native
capture qualification above does not mark those website checks passed; close
them only against that exact publication and live evidence.

- [ ] Run `npm run build` from `website/` on the exact proposed tree; retain
  the result for the generated pages, search index and local link/asset/anchor
  checks. Record any environment limitation instead of implying the build ran.
- [ ] Inspect every page receiving an image at a recorded desktop width and a
  recorded phone width in both light and dark site themes.
- [ ] Confirm images load without broken paths or distortion, captions/alt text
  are accurate, full-size links open the approved asset, and no essential detail
  is hidden by clipping or unreadable scaling.
- [ ] Check search for the changed task terms, sidebar/mobile navigation,
  heading anchors and next-step links. Static link checks do not exercise these.
- [ ] Keep native app theme separate from site theme in captions. A dark native
  screenshot can appear in either site theme if it remains clear and faithful.
- [ ] Reuse a qualified native image on the homepage when it explains the real
  application. Choose the existing Browse or Activity image, or an S01–S10 image,
  only after its caption and visible state fit that placement. Keep build/fixture
  provenance accessible; do not turn partial or synthetic outcomes into provider
  coverage, collection completeness or public-release claims.
- [ ] Inspect the homepage image at the same desktop/phone and site-theme
  combinations. Preserve readable text and an appropriate full-size route.
- [ ] Keep public package/download/changelog commitments under #216. A homepage
  image and documentation acceptance do not authorize release publication.

## Closing the documentation audit

- [ ] Reconcile the final exact diff and source revision; recheck only the
  affected guide/image evidence if main or the application changed.
- [ ] Complete the author self-review and the repository's required review
  record. Separate source review, command/build checks, actual native
  walkthroughs, website observations and reused evidence.
- [ ] Replace all ten in-scope capture briefs with qualified assets or leave
  the issue open with a specific remaining dependency. Retain no redundant image
  merely to increase screenshot count.
- [ ] Record the 20-guide disposition matrix, actual platform coverage, site
  checks, image provenance and remaining limitations in #211.
- [ ] Verify resulting integration/deployment state if publication is performed.
  Do not infer delivery from a local edit, successful build or submitted action.
