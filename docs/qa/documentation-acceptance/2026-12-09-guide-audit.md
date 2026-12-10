# Maintained-guide source audit

Owner: [#211](https://github.com/zevarix/retro-fetcher/issues/211). Audit date:
December 9, 2026. Guide and application base:
`7200ef19cbd87b5a31e9fe7bd3e53da3e379a23b`.

All **20 maintained guides** in the [page map](../../../website/scripts/pages.mjs)
were read against their relevant implementation. This record establishes source
and instruction consistency. Native walkthroughs, command execution, published
images and rendered-site checks retain their own evidence and limits; a source
read does not turn an unperformed action into a passed walkthrough.

The [final continuation](2026-12-09-final-walkthroughs.md) adds the released Mac
sharing runtime, ordinary receiving-app walkthrough and two guide corrections
against publication base `1275bc6`. The historical source and native identities
below retain their original meanings.

The qualified native candidate `2b44a78efb5e1cb15e4b6493d2c3ec4abad2d6fc`
has the same application source and dependency/build inputs as this audit base.
The comparison changes documentation, website, funding and ignore files only.
The `src` tree is `7c73c76785843c20b49a64afc672591f28a71553`, and the `gui`
tree is `816437d25e86696fb64e7c64bc0ab020327f1f65` at both revisions. Retained
screenshots keep their actual older build labels.

### Integration-base reconciliation

While this documentation slice was being qualified, [PR #242](https://github.com/zevarix/retro-fetcher/pull/242)
landed as `e52e8843a58ed8b2ef2e816649853d87c9a52619`, tree
`e5d6cd2f8b285e90889ea803fe7f2c94b9d9bade`. The maintainer read its complete
13-file application delta. Its new collection-request admission changes the
current Plan controls to **Open catalog or request…** and **Add catalog or
request…**; the batch guide now uses those labels. Historical walkthroughs and
image pixels retain the controls actually exercised on their identified build.

Ordinary DAT/ZIP inputs still use the existing parser. Plans without a
collection origin retain their DAT hash as catalog identity; the new optional
field is omitted when absent. The existing output-path validation still passes
the same 240-byte component limit. Recovery, Storage, Handoff, torrent and
sharing implementation files are unchanged. These source facts support reuse
of the identified ordinary-DAT observations; they do not reclassify the older
executables as the new build. The new portable request, packaged mixed-run
recovery and return workflow keep their separate acceptance under #233–#235.

Subsequently, [PR #246](https://github.com/zevarix/retro-fetcher/pull/246) landed
as `eec533ec46fbf967c4678bf23a75289d2ace3693`, tree
`57299a5c6ae476fb4cc48735d34339636cbac473`. The maintainer and independent
reviewer read its complete nine-file delta. Collection-return export adds a
desktop action and CLI options, and also refactors the shared Handoff checker:
it verifies a held file and checks that the path still identifies that file
afterward. Ordinary DAT Handoff therefore no longer has byte-identical code to
the native evidence build. Its documented current-file, count, Copy/Open,
Recheck and Stop contract remains consistent with the inspected source, but
the older native receipts establish only their identified build and fixture.
They are not native acceptance of `eec533e` or its new return workflow.

The new **Save collection return…** action is visible whenever a batch has a
qualified folder, even for ordinary DAT-only runs. It requires an exact
original request in that approved run. The Handoff guide distinguishes that
requirement from its ordinary DAT/FixDAT folder procedure. New packaged
collection-return qualification remains with #234/#235; source consistency
does not complete it.

During final integration, [PR #247](https://github.com/zevarix/retro-fetcher/pull/247)
landed as `750fb8dcdd2ef677f0b5d883124db400190ee0fd`. Its seven-file application
delta adds a per-profile incoming-request inbox and local desktop launch
delivery. A saved collection return can offer **Open in Retro Distro** and
**Choose Retro Distro app…**, with a manual return-review fallback. These actions
require the saved portable return; they do not replace the ordinary qualified
folder procedure described in this audit.

No maintained guide, screenshot or website implementation changed in #247.
The ordinary file-open path, source matching, Copy/Open-folder and review
instructions remain source-consistent. Its new launch/inbox behavior and
current-build native qualification belong to #235 and the paired Distro work;
this report's older runtime and preservation receipts retain their exact builds.

## Instruction and review method

The current **Technical Instructor** skill and its documentation reference were
applied, together with Engineering Discipline and Acceptance Testing. The skill
source was `zevarix/skills` at
`1b0414ccc09e1cd9db1dce6dd138877aac1e51aa`; the current Next workflow was read
from that revision rather than relying on the older installed copy.

The changes put prerequisites, actual controls, expected results and recovery
steps together. In particular:

- Recovery identifies the saved run, eligible subset, exclusions, Cancel and
  confirmation. An explicit restart explains the progress loss and the exact
  snapshot, approval digest, run row and destination required by the CLI.
- Storage follows inspection, selected-run review, cancellation or apply, and
  result inspection. Incomplete discard is separate from completed-cache
  cleanup and from saving preferences.
- Sharing distinguishes the new run's approval from existing sessions, gives
  the per-session controls and expected states, and requires saving limits.
- Verification states the admission requirement: expected size and at least
  one MD5, SHA-1 or SHA-256 digest. Eligible files are checked against every
  supplied digest, including CRC32.
- The contributor guide's stale claim to describe `aed227f` was removed. Its
  existing diagram and current responsibility map remain valid.

The author read the eight-file prose diff. A separate reviewer checked that
same diff, including the consequential source paths below, and found no blocking
prose errors. The initial reviewed diff SHA-256 was
`e2cccfa3eb548789cb129d1b3312c2a57cf0327dc2166e1fb4b672f003d2ffea`.
Later assets, captions, records and issue links require the final exact-head
review recorded on the integration PR. Both reviews use RCS at
`274a8e1b57dbc07afdf035bbd81cd22c4de7fb50`.

## Guide dispositions

Every row below passed its stated **source audit**. The last column records the
separate execution boundary; it is not a blanket native Passed status. Existing
reports remain authoritative for their exact fixtures, builds and platforms.

| Maintained guide | Source checks | Execution evidence and remaining limits |
| --- | --- | --- |
| [Overview](../../README.md) | Page map, task routes, terms and integrated-redesign boundaries. | Native not applicable to the index. Generated navigation and links are part of the site gate. |
| [Install](../../install.md) | Package identity, local state, path separation and shared destinations. | Retain identified Windows/Intel Mac launch evidence from the first-download report. Fresh extraction/update, Linux and Apple Silicon package exercises were not performed in this audit. |
| [Getting started](../../getting-started.md) | Exact public sample, source enablement, approval and output/Handoff route. The final synthetic DAT declares header version 1 for receiving-app admission. | Retain the bounded Windows/Intel Mac native and PowerShell/POSIX CLI passes in the [first-download report](2026-12-09-first-download.md). The revised DAT separately passed CLI admission, exact GitHub discovery and plan preview; it was not downloaded again or retroactively assigned to the older screenshots. |
| [Understanding DATs](../../understanding-dats.md) | Catalog bytes, sets/components, FixDAT scope, ZIP admission and region projection. | The controlled batch supports the documented counts. No new native World/untagged walkthrough was performed; region behavior is source-checked. |
| [Browse catalogs](../../browsing-catalogs.md) | Current labels, independent inspection/picks, identity retention, collapse and import. | Retain #204/#208's bounded qualification and the published image's recorded fixture boundary. No new catalog-mirror workflow was executed here. |
| [Sources](../../sources.md) | Defaults, save/order/scopes, discovery versus transfer, CLI preferences and sharing enablement. | Retain the bounded native passes and Intel Mac HTTPS supplement in the [Sources report](2026-12-09-sources.md). #230 and #231 remain open findings. |
| [Catalog batches](../../catalog-batches.md) | Editable versus frozen definitions, row identity, shared destination, approval/recovery and Handoff. | Retain the [batch report](2026-12-09-batch-handoff.md). New S07 observations must be read separately; the explicit desktop-restart gap is #240. |
| [Activity](../../activity.md) | Selected-transfer versus catalog counts, diagnostics, recovery and independent sharing ownership. | Retained Components/Diagnostics images keep their scope. The [recovery record](2026-12-09-recovery-storage-sharing.md) adds native retry, failed-partial classification and desktop refresh after successful CLI restart. Eligible sharing-session checks retain their own boundary. |
| [Torrent sharing](../../torrent-sharing.md) | Targets/companions, approved sharing scope, actual controls/states, limits and persistence. | The recovery and final records establish bounded Windows/Intel Mac target/companion review, choice, local transfer, Pause/Resume/Stop and relaunch persistence. Confirmed application upload stayed zero; public-peer availability and enforcement of an example limit were not established. |
| [Settings](../../settings.md) | Draft retention, shared preference Save versus Storage apply, selected-run scope and exact controls. | S04's saved-source walkthrough is retained. The separate [Storage record](2026-12-09-recovery-storage-sharing.md) records fresh Windows and Intel Mac completed/incomplete removal, selected-run chooser Cancel and exact preservation. Retained legacy observations keep their limits. |
| [Verification](../../verification.md) | Listing, resource, DAT and current-Handoff distinctions; digest eligibility and all supplied checks. | The first-download report proves sample success; the batch report records missing/restored current files. No new checksum-mismatch walkthrough was performed here. |
| [Handoff](../../retro-distro-handoff.md) | Current-file qualification and new, legacy and direct workspace layouts; ordinary receiving controls and separate scan, hash, matching and completeness/Archive evidence. | Retain the bounded Fetcher-side batch report and Windows/Intel Mac Stop/Recheck supplements, preserving 641 and seven files respectively. The final retained Mac receiver completed FixDAT generation, source scan/hash, explicit rematching, reviewed Archive copy/verification and completeness at 1 Verified / 0 Missing. No new legacy/single-plan, portable-return or native current-main result is inferred. |
| [Troubleshooting](../../troubleshooting.md) | Reopen, eligible retry, exact explicit-restart fallback, selected-run Storage and failure boundaries. | The separate [recovery/Storage record](2026-12-09-recovery-storage-sharing.md) records Windows and Intel Mac Cancel/retry, injected invalid-partial classification, successful CLI restart and desktop refresh, plus bounded removal/preservation. Both platforms reproduced the missing batch desktop action tracked in #240. |
| [CLI](../../cli.md) | Command names/flags, raw input approval digest, frozen row identities, source preferences and direct-workspace publication. | Retain first-download and batch command receipts. Windows and Intel Mac explicit restarts against their exact desktop snapshots each freshly verified the 32 KiB sample and preserved 637 and 1,225 other files respectively. Broader adapter or new collection-return command qualification is not inferred. |
| [Privacy and responsible use](../../responsible-use.md) | Local configuration/plan/workspace boundaries and peer/upload behavior, including disabled BitTorrent policy. | Native not applicable to the explanatory page. Every new asset still needs publication privacy review. This is not a formal privacy audit. |
| [FAQ](../../faq.md) | Answers checked against the current guides and source contracts. | Native not applicable to the FAQ itself. Generated onward links are part of the site gate. |
| [Contributor workflow](../../contributor-workflow.md) | Responsibility map, entry points, layout and existing D2 topology. | Native not applicable to the architecture map. No diagram regeneration was required. |
| [Contributing](../../../CONTRIBUTING.md) | Root default-members versus desktop checks, declared Rust version and documentation build. | Applicable site checks are recorded on the integration PR. A prose-only shipping diff does not require a new Rust test/build campaign. |
| [Candidate build](../../candidate-build.md) | Clean exact HEAD, new output outside checkout, toolchain/Python requirements and package fields. | `python3 tools/package-candidate.py --help` passed locally and matched the documented options. No new full package or reproducibility run was performed by this audit. |
| [First-candidate notes](../../first-release-notes.md) | Explicit historical `aed227f` scope and links to current guidance. | Native not applicable to an historical record. Its old destination/redesign wording remains identified history. |

## Consequential source trace

These links resolve to this report's source revision in Git history. The named
functions make the checks repeatable without treating a screenshot as proof of
an unshown behavior.

| Contract | Implementation inspected |
| --- | --- |
| DAT admission and verification | [plan.rs](../../../src/plan.rs): `Plan::open_dat`, `read_dat_zip`, `Rom::review_reason`, `Hashes::has_verification_digest`; [verification.rs](../../../src/verification.rs): supplied-hash verification. |
| Region projection and Browse | [regions.rs](../../../src/application/regions.rs): `regions_in_name`, `regional_plan`, `validate_frozen_region`; [Browse view](../../../gui/src/catalog_browser/view.rs) and [model](../../../gui/src/catalog_browser/model.rs). |
| Preferences and sharing limits | [preferences.rs](../../../src/sources/preferences.rs), [Sources UI](../../../gui/src/window/sources.rs), [sharing fields](../../../gui/src/window/sources/sharing.rs). |
| Frozen run, snapshot and publication | [batch_run.rs](../../../src/application/batch_run.rs): `SavedRun::reconcile_workspace`, `SavedRun::retry_row`, `direct_cli_layout`; [desktop_destination.rs](../../../src/download/desktop_destination.rs); [workspace_plan.rs](../../../src/download/workspace_plan.rs); [saved-run chooser](../../../gui/src/window/workspace_runs.rs). |
| Recovery and restart | [batch_recovery.rs](../../../gui/src/window/batch_recovery.rs): `review_recovery`, `open_activity_run`; [Activity view](../../../gui/src/window/activity_view.rs); [single-plan controls](../../../gui/src/window/recovery.rs) and their [Plan caller](../../../gui/src/window/plan_flow.rs); [CLI](../../../src/cli.rs). |
| Storage scope and removal | [Storage UI](../../../gui/src/window/storage.rs) and [core Storage](../../../src/download/storage.rs): inventory, selected-run review, candidate/ownership rechecks and retained-file reasons. |
| Torrent selection and sharing | [Torrent review](../../../gui/src/window/torrent_review.rs), [Sharing UI](../../../gui/src/window/sharing.rs), [sharing service](../../../src/torrent/sharing_service.rs), and [window coordinator](../../../gui/src/window.rs). |
| Current Handoff | [Core Handoff](../../../src/download/handoff.rs): `inspect_run_with_progress`, `inspect_current`, `check_files`; [desktop coordinator](../../../gui/src/window/handoff.rs). The integration-base reconciliation distinguishes the later held-file refactor from the older native receipts. |
| Packaging and contributor map | [Packaging script](../../../tools/package-candidate.py), [root manifest](../../../Cargo.toml), [desktop manifest](../../../gui/Cargo.toml), [diagram source](../../diagrams/contributor-workflow.d2). |

### Desktop batch restart finding

[Issue #240](https://github.com/zevarix/retro-fetcher/issues/240) records the
independently source-confirmed gap: batch Activity reports and excludes partials
that need a restart, but its path has no per-row restart review/action. The
existing **Review partial restart…** and **Discard partial & restart** controls
belong to the separate single-plan Plan Details path. Completed #16 and open
#167 were reviewed during deduplication; neither is an active implementation
owner for this bounded follow-up.

The corrected fallback uses the selected run's retained `reviewed-plan.json`,
the full Plan SHA-256 printed for that exact file, the one-based frozen run row,
the visible destination and the intended source preferences. The chooser's
12-character **Review** prefix is derived from that saved fingerprint. A
canonical run-directory key is a separate identity even if its value happens
to match. Passing the internal workspace explicitly selects direct-CLI
publication behavior, so it is not interchangeable with the visible folder.

`git diff --check` and the packaging help check passed during the author and
source-review stages. The final PR records the exact integration head, site
build/link results, native observations, image review and remaining gaps.

### Receiving-app correction and transport follow-up

The receiving portion of the Handoff guide was additionally checked against
Retro Distro main `598b01e40cf088e22145f8b590d9205a4e477e3b`. Its
[discovery service](https://github.com/zevarix/retro-distro/blob/598b01e40cf088e22145f8b590d9205a4e477e3b/gui/src/discovery.rs)
explicitly separates metadata discovery from hashing. The guide now includes
**Queue hashing** and the ordinary Archive Draft, current review, Run and
verification actions. Its original full DAT and region/release-type scope stay
explicit through FixDAT export and the final completeness report.

[Completeness matching](https://github.com/zevarix/retro-distro/blob/598b01e40cf088e22145f8b590d9205a4e477e3b/src/adapters/persistence/catalog/completeness.rs)
uses [available indexed occurrences](https://github.com/zevarix/retro-distro/blob/598b01e40cf088e22145f8b590d9205a4e477e3b/src/adapters/persistence/catalog/overview.rs),
including external directory sources. The guide now explains that matching
those sources may improve completeness before copying; **Verify completed
Archive** checks the managed output. These are corrected instructions within
#211, not separate product defects. The bounded receiving walkthrough retains
its own execution evidence and does not qualify the newer portable
collection-request/return work.

The same review corrected an overly broad folder-separation sentence. Distro's
[ordinary CLI quickstart](https://github.com/zevarix/retro-distro/blob/598b01e40cf088e22145f8b590d9205a4e477e3b/docs/cli-quickstart.md)
supports an intake source beneath its Archive root. The guide now refers to
the actual managed output paths in the reviewed plan and permits a shared
parent when input and output paths do not overlap. It does not restrict
destinations to particular application or system examples.

The sharing-fixture OS check also identified an unused tracker-client socket.
[Issue #243](https://github.com/zevarix/retro-fetcher/issues/243) owns the
production lifecycle follow-up. Its production path is source-confirmed,
while the actual socket was observed in the unshipped helper using the same
constructor. No public traffic or payload exposure is alleged. The fixture's
corrected transport does not ship with these documentation changes.

### Stale Download review finding

The fresh Mac walkthrough also found a misleading prior-run summary after
preparing a different draft failed because a source was disabled.
[#244](https://github.com/zevarix/retro-fetcher/issues/244) records the original
pixels, old/new identities and source trace. Start correctly remained blocked;
the finding concerns the prior **Reviewed batch** and folder-check presentation,
not an observed wrong-run transfer. Enabling the intended isolated source,
saving preferences and choosing **Review again** produced the correct new
review. A focused product correction must preserve valid same-run review
retention and the original saved run's recovery state.

### Restored sharing-label finding

The independently reviewed Windows sharing walkthrough also observed a
recognizable target filename becoming a bare torrent identifier after a
stopped job was restored. [#245](https://github.com/zevarix/retro-fetcher/issues/245)
records the original native frames and the source path: restored stopped jobs
return before the display review is loaded, so the card uses its identifier
fallback. The stopped intent, no-network state, accounting and approvals were
preserved. This is a bounded usability follow-up, and the guide now accurately
describes the identifier fallback. Any product correction must preserve those
stopped-state semantics and handle unavailable metadata honestly.

The final Mac sharing session reproduced the same identifier fallback and
correct Stop persistence. Its separate startup catalog HTTPS connections were
observed; absence of an active sharing listener is not a claim that the whole
application has no network connection.

### Receiver matching recovery finding

The final receiver walkthrough exposed a missing instruction: newly hashed
files still require catalog matching, including when the original catalog is
already active. The guide now explicitly rematches the original full DAT and,
for normalized conventions, selects the newly scanned source. Its actual raw
sample then completed reviewed Archive copying and verification.

The held Archive request's **Review catalog evidence** action opened an empty
Conflicts view without exposing the missing matching step.
[Retro Distro #1170](https://github.com/zevarix/retro-distro/issues/1170) owns that
bounded usability follow-up. The guide correction, exact retained native result,
current-source comparison and classification limits are recorded in the
[final continuation](2026-12-09-final-walkthroughs.md).
