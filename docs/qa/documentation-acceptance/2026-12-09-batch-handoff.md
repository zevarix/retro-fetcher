# Catalog batch and partial Handoff walkthrough — December 9, 2026

Owner: [#211](https://github.com/zevarix/retro-fetcher/issues/211).
Capture briefs: S05 and S06 in the [acceptance inventory](README.md).

## Scope and disposition

This record covers the bounded Fetcher-side paths in
[Catalog batches](../../catalog-batches.md) and
[Handoff](../../retro-distro-handoff.md): multi-catalog review, explicit skip,
compatible shared destination, saved-run choice, partial current-file Handoff,
Copy/Open, an empty-current-output check and a remaining-source draft.

The Windows and Intel Mac native walkthroughs passed their bounded checks,
along with the separate Windows CLI supplement. Native Windows execution used
another workstation at the owner's direction. Publication qualification is
recorded against the final guide/image commit in
[PR #239](https://github.com/zevarix/retro-fetcher/pull/239); no native result
below is inferred from source review alone.

The guide dispositions retain their limits:

- Catalog batches: bounded review/skip/shared-run/continuation paths passed;
  S07 recovery remains pending.
- Handoff: exercised Fetcher-side paths passed on both platforms; the
  stopped-check and receiving Retro Distro scan/import remain unperformed.

The three images complete S05/S06 capture coverage. They do not increase the
count of fully completed guide dispositions.

## Source and common inputs

Guide/source baseline:
`bae0d5ecb10724d3a1d3397e3de64df5f29b6f8b`.

Qualified application candidate:
`2b44a78efb5e1cb15e4b6493d2c3ec4abad2d6fc`, tree
`bc14b6adeb80c9cc307124e45df2999a989f35a8`.

Fresh Git-object comparison found identical `src`, `gui`, `tests`,
`third_party`, `tools`, root `Cargo.toml` and `Cargo.lock` entries.
The Intel Mac uses macOS 15.8.3, build 24H241, x86_64. Its retained signed
desktop executable has SHA-256
`b5fd525beb894771817c8f879437866f4d894c00dc2cfb40b8f85a14b99c79ca`;
the CLI has
`83771588c1ffb6a2b91969a97517c9d8c192074e009de1678ede981f4dbbf126`.
Normal and compact client sizes were 1280 × 800 and 1000 × 680 logical points,
each with a 28-point titlebar. Original Retina captures are 2560 × 1656 and
2000 × 1416 pixels respectively.

Native Windows uses Windows 11 Pro, version 10.0.26300, build 26300, 64-bit,
at 96 DPI. Its unchanged desktop executable has 50,563,584 bytes and SHA-256
`a29dcebfb2856c2a7e85be242a486348a2083dd71435f93cd55c8b8e270a9a97`.
Normal and compact clients were 1280 × 800 and 1000 × 680; original captures
include the native frame at 1296 × 839 and 1016 × 719 pixels. Normal Light and
compact Dark review/Handoff states were inspected.

Initial guide Git blobs are
`14ad86cef3774fd994f36a44d5b951b2374b50f1` (Catalog batches) and
`965e59643b5102b524723bba33f1aa70c03b7f86` (Handoff). The publishing PR identifies
the final guide/image commit and its exact site checks.

The common public asset is `mattcurrie/dmg-acid2@v1.0` / `dmg-acid2.gb`,
32,768 bytes, SHA-256
`464e14b7d42e7feea0b7ede42be7071dc88913f75b9ffa444299424b63d1dff1`.

| Input | Bytes | SHA-256 |
| --- | ---: | --- |
| Catalog A DAT | 288 | `2b622ac8601a15caea434c9547714c735f87321dbf620ab573a72765ac416fed` |
| Catalog B DAT | 407 | `be89aa3920d5084ab7b8cea863f182c6898d2e8fe21133aa15f72cf570c13343` |
| Neighbor DAT | 306 | `2586262baf1e45e2e291ea0c6d2ebbebbf0c17fad6bd833e52a4438a749a7e24` |
| Unrelated sentinel | 49 | `e5888d20fc8c8ee8e69bad1ec7ceff8b8c7678e7d611cc7816d92d9c7aab9ccf` |
| Source preferences | 1,904 | `9f8a82a009f1e7168cd91c0323d3103042ab96b2f93503e68e8ba89ed1594379` |

These five files were independently read and matched to the expected-outcome
manifest, SHA-256
`54373e5a1b54e6ea66efdad8eaa2379dc6d254c43336b694135def0616089fc0`.
Ordinary discovery and composition produced these portable definitions:

| Reviewed definition | Bytes | SHA-256 |
| --- | ---: | --- |
| Main partial batch | 2,576 | `54abea36357c8fc7067b695bc9aa64652557cb5828223fa1b6e9bff591ea49a2` |
| Neighbor run | 1,211 | `eb85b28117b7dec512012ad757aefb4ff7abf941f8678c1c4c9a63090dd391cb` |
| Explicit-skip draft | 2,603 | `33cdaed5fcc145f4ddc1dcf79adb80251dd1e73637c3ea3a3d3ee530ef6b4cc4` |

The saved approvals use the actual canonical run identities; the main and
neighbor identities matched their portable inputs in the exercised native run.

## Fixture boundary and expected results

Ordinary `discover --dat ... --sources ... --save ...` supplies real release
identities; `plan-batch` and `preview` compose and inspect the batch.
The skip reference uses ordinary `select --skip 2` on Catalog B.
Native approval and execution create every saved approval and result journal.

Two synthetic catalogs reference the public sample; Catalog B also contains
one source-less synthetic component. The neighbor catalog uses
`neighbor/dmg-acid2.gb`, which ordinary basename discovery can match to the
same release asset.

The visible destination begins with exact sample bytes at `dmg-acid2.gb` and
`neighbor/dmg-acid2.gb` plus the sentinel. Neighbor approval runs first, main
approval second. Native success reports verified reuse and **zero
received bytes**. It is not fresh network-transfer evidence.

Expected main review: **2 catalogs / 3 components / 2 selected / 1 unresolved /
0 skipped**. The two selected components share one complete source locator:
32,768-byte transfer estimate, 65,536-byte component output estimate.
Expected main Handoff: **2 verified / 1 remaining**, with Catalog A 1/0 and
Catalog B 1/1. Neighbor Handoff is separately 1/0. The unexecuted skip draft
has **2 selected / 0 unresolved / 1 skipped**.

Both native runs use ordinary binaries and namespaced run state. No proxy,
changed catalog-feed origin, fixture build, edited approval marker or
manufactured success journal is needed. The earlier
[#204 evidence](https://github.com/zevarix/retro-fetcher/issues/204#issuecomment-7539948303)
used a separately identified catalog-transport fixture binary; the retained
[#222 evidence](https://github.com/zevarix/retro-fetcher/pull/222#issuecomment-7545113125)
used generated existing bytes and synthetic Archive locators. Those boundaries
do not describe this new public-source recipe.

## Actual observation matrix

| Check | Windows | Intel macOS |
| --- | --- | --- |
| Executable identity, isolation and preservation baseline | Passed; retained candidate, isolated preferences and data | Passed; retained signed candidate, isolated preferences and data |
| Ordinary discovery, plan-batch and preview | Passed in CLI supplement | Passed; ten commands exited zero |
| Main review and explicit skip/restore distinction | Passed; 2/1/0 → 2/0/1 → original included scope | Passed; 2/1/0 → 2/0/1 → original included scope |
| Neighbor then main approval in the compatible destination | Passed; native Check folder and Start download | Passed; native Check folder and Start download |
| Actual verified reuse and zero received bytes | Passed; main two already_verified and one unresolved | Passed; main two already_verified and one unresolved |
| Saved-run choice and Cancel preservation | Passed; prior review retained, then explicit neighbor/main choices | Passed; prior review/destination retained, then explicit neighbor/main choices |
| Main Handoff 2/1, per-catalog identities and qualified folder | Passed; A 1/0, B 1/1 | Passed; A 1/0, B 1/1 |
| Recheck, Copy folder path and Open folder | Passed; exact qualified path; prior clipboard was not restored | Passed; exact current qualified path, with Finder observation limits below |
| Neighbor Handoff remains separate at 1/0 | Passed | Passed |
| Controlled no-folder result 0/3 with Copy/Open absent | Passed | Passed |
| Exact-byte restoration and fresh main qualification at 2/1 | Passed | Passed |
| Prepare remaining sources preserves the original run | Passed; separate draft, 0 of 1 included ready and 2 skipped | Passed; separate draft, 0 of 1 included ready and 2 skipped |
| Normal/compact native themes and publication pixels | Passed; inspection evidence, no Windows publication image | Passed; three normal Light originals selected for publication |
| Final preservation and owned-process cleanup | Passed; approved-run files retained; owned apps/tasks closed or removed | Passed; baseline signatures retained and owned QA app closed |
| Separate direct CLI batch download/status/Handoff | Passed; supplement below | Unperformed |

The no-folder step temporarily moves only the main run's two generated
internal verified files outside all verified trees. Visible outputs, the
neighbor, approvals and journals remain intact. Exact restoration and Recheck
distinguish current-file qualification from Activity's recorded outcomes.

The 32,768-byte files do not provide a reliable Stop timing window. A stopped
check remains **unperformed**; no raced click counts as acceptance.

## Intel Mac native execution

The ordinary retained CLI discovered the actual public release and asset,
composed the main, neighbor and explicit-skip plans, and previewed their counts.
Native approval then created the neighbor run first and the main run second.
The approved definitions matched their portable inputs byte for byte. The main
results contain two `already_verified` outcomes and one `unresolved`; the
neighbor contains one `already_verified`. Both received zero payload bytes.

The main Handoff check showed **2 verified / 1 remaining**, preserving the
original catalog identities and A 1/0, B 1/1 counts. Explicitly choosing the
neighbor showed **1 / 0**. Cancelling the saved-run chooser retained the prior
Download review and destination; choosing the main run again restored its
own result.

Copy produced the exact main run's internal `verified/` path. The original
empty clipboard was restored and checked. Temporarily withholding only the
two main internal copies produced **0 verified / 3 remaining** with no Copy or
Open control. Exact restoration and another check returned **2 / 1**. Preparing
remaining sources created a separate two-catalog draft with **0 of 1 included
component ready and 2 skipped**, preserving the original approval, results and
files.

Native Open created one Finder window whose main accessibility title was the
exact qualified path. Only that owned window was closed; the previous Finder
window count changed from seven to eight and back to seven. Finder's
document-path attribute was unavailable, so this observation does not claim a
comparison of all preexisting Finder targets.

| Actual result record | Bytes | SHA-256 |
| --- | ---: | --- |
| Main JSONL | 1,397 | `53ac66cc763d2f2915f8620f997f2f09fa16b2079d8f9981e40026e56e5666d8` |
| Main CSV | 800 | `76213eb8a067f59cd08940927f2697a663fd6d01a5200e0c514d6e601ffa792f` |
| Neighbor JSONL | 521 | `9755ba12e1274aa6e1acf90aa21383a6e64741dfb3afa1a307e885b93449cdbc` |
| Neighbor CSV | 418 | `f44960e99268148de321b25a9c61f0b44e4cedb2b68324a85564fac749ea030d` |

All sixteen baseline destination files retained their hashes, sizes, inodes,
modes and modification times. Finder added one recorded `.DS_Store` at the
main run root, outside `verified/`; it was retained. The maintainer separately
rehashed the remote executable and all seventeen final destination files and
found them identical to the final evidence receipt. The owned QA app was
closed; ordinary Fetcher and Retro Distro process identities remained intact.
Finder was foreground after cleanup; restoration of the original foreground
application is not claimed.

A read-only direct Finder Automation query timed out before Open and triggered
a delayed permission prompt. The executor's guarded decline did not click
because its foreground precondition failed. The prompt was subsequently absent;
no permission button was pressed by the executor, and its resolution and
resulting permission state are unknown. No further direct Finder Automation or
security-settings action followed. The existing accessibility route supplied
the bounded Open observation above.

Both compact Dark originals show the complete native title when independently
inspected. This pass does not add a reproduction claim to
[#231](https://github.com/zevarix/retro-fetcher/issues/231). A final post-Open
capture with an unrelated notification edge was rejected for publication.

The corrected retained receipt archive contains 156 inventoried files. The
maintainer matched every retained file to its manifest and confirmed the remote
corrected report and verification receipt. Interpretation-only title notes were
corrected without changing any original capture or behavioral record.

| Retained evidence | SHA-256 |
| --- | --- |
| Corrected native acceptance report | `d68d741950937e3b2405d213cfa04f6bb9b554cff84ea16ae6cfed820fab357a` |
| Corrected verification receipt | `0cad66b784a8b21151b0c95016ceb1583976601f9875d145027770c5c35b4c97` |
| Original-image manifest | `8bd2639fab036cf63d8dad83030b517379ec8bba783968bd172dc60fbe9a4f7d` |
| Corrected receipt archive | `da54c0720166ed3860da5bc9cb1698adaf844c974b8662e93fc98f611542db25` |

## Windows native execution

The ordinary portable plans from the separately recorded Windows CLI discovery
were transferred and matched byte for byte before native use. The unchanged
desktop reviewed the main batch and the explicit Skip/Restore distinction, then
approved the neighbor and main runs through native Check folder and Start.
An owned QA app instance was closed normally and relaunched between those two
setup stages; this is not stopped-transfer recovery or S07 acceptance.

Main Activity recorded two `already_verified` components, one `unresolved`
component and **0 B received**. Current Handoff returned **2 verified / 1
remaining**, with A 1/0 and B 1/1. The neighbor remained separately qualified
at **1 / 0**. The actual main/neighbor JSONL and CSV bytes match the four native
result identities in the Intel Mac table above.

The saved-run chooser displayed both named definitions and their distinct
Review identifiers. Cancel preserved the current review. Explicit neighbor and
main selections returned their own Handoff results. A fresh Recheck remained
2/1. Copy rechecked and placed the exact main run's qualified path on the
clipboard. **The prior clipboard contents were not retained or restored; the
copied neutral test path remains.** No clipboard-preservation claim is made.

Open created one new Explorer window at that same exact qualified path. The
executor checked its window and process identities and closed only the new
window; the existing Explorer process was retained. There were no preexisting
Explorer windows, and the window list returned to empty. Input and foreground
guards remained stable through this operation.

Withholding only the two owned internal verified copies produced **0 verified
/ 3 remaining**, with Copy/Open absent. Exact restoration and Recheck returned
2/1. Prepare remaining sources created the expected separate two-catalog draft:
**0 of 1 included component ready and 2 skipped**. Approvals, journals, CSVs,
neighbor output, visible sample files and the unrelated sentinel remained
intact.

The original task-owned theme seed contained `light` without a terminal newline.
Native Light/Dark switching saved final Light as `light` plus a newline; this
authorized preference change is recorded rather than hidden by rewriting the
seed. Source preferences and ordinary preference absence matched their
baselines. All thirteen approved-run files retained their hashes and sizes.
The maintainer independently rehashed all 31 fixture/binary/output and
approved-run entries against the final receipt, with no mismatch.

The QA app closed normally, the prior foreground application returned, and all
36 remaining owned scheduled tasks were removed. The final receipt checked 102
tracked process identities absent. Separate readback confirmed the final
cleanup helper exited. The maintainer independently found both QA process IDs,
that helper and the owned task set absent. The reversible holding area was
empty; workstation admission policy and probe files were unchanged.

| Retained evidence | Bytes | SHA-256 |
| --- | ---: | --- |
| Final native verification | 76,928 | `d7634d5a0a158349fc5287eac4082cd79d40148dbaf6305cc271ab4e85b66186` |
| Native receipt archive; 60 inventoried originals | 79,924 | `8f89f7afb73a4cbe54dedf540e1e1f610bf85dc2ba6dbe545abf4b7b395ee055` |

The maintainer matched every original archive member against its manifest and
personally inspected review, skip, compact, chooser, partial, no-folder,
restored and remaining-source frames. Windows originals are inspection evidence;
the publication uses the three Intel Mac images identified below.

Harness corrections remain separate from application outcomes. A helper console
briefly displaced file-picker focus, so the launcher was changed to a windowless
owned wrapper. The picker confirmation lacked an Invoke pattern; a guarded real
click used freshly inspected pixels and the exact dialog identity. One SetValue
call activated the owned app and changed the input tick; readback found the
exact requested value, unchanged owned foreground and a stable subsequent tick.
Execution continued from that verified state without replaying the action.
These observations do not establish a product defect or a human takeover.

## Windows direct CLI supplement

The separate CLI workflow ran on the main Windows PC before native work moved
to another Windows workstation at the owner's direction. It did not launch a GUI application or
take over the main desktop. The unchanged CLI executable has 17,955,328 bytes
and SHA-256
`4adb332b083cf9944035832cc134a82c07fb598d2834cd0e6e5bb0d9cd952995`.

Three ordinary discovery commands, two initial batch compositions, their
previews, explicit skip selection and its composed preview all exited zero.
The main preview reported **2 selected / 1 unresolved / 0 skipped**, a single
32,768-byte source estimate and 65,536 bytes of component output. The skip
draft reported **2 selected / 0 unresolved / 1 skipped**. The skip draft was
not approved for execution.

The main batch then ran through the documented `download --workspace --approve`
path into a new, unseeded direct CLI workspace. `download`, `workspace-status`
and `handoff` each exited zero. The saved definition matched the reviewed main
hash above. The result journal contains two `verified` outcomes and one
`unresolved` outcome; both actual verified output files match the public
sample's size and SHA-256. Current Handoff reports Catalog A 1/0, Catalog B 1/1
and **2 verified / 1 remaining** under the direct `<workspace>/verified`
layout.

| Evidence | Bytes | SHA-256 |
| --- | ---: | --- |
| Result JSONL | 1,389 | `16d0dbadd737fc2f156830a348696ec3506596723decd9cd4e2199f5019d4279` |
| Result CSV | 784 | `65b46914f531760d0b85150ea6ac4bc28ae810946ae3cfebe856b24848f3885b` |
| CLI verification receipt | 12,827 | `393eb2aac2197155551fd6b0592c6f002fd5ae465858950b72659cda25f45f6e` |
| Exact retained-file manifest | — | `5debb24517d673e43c7f31b5b05374619ee91eb408d307ed058477527d909028` |

The maintainer read the original command receipts and JSONL, matched all 50
files listed by the retained manifest, and independently rehashed the remote
CLI executable, reviewed plan, result journal and both verified files.
All thirteen CLI children and their thirteen wrappers were checked absent.
The temporary read-only desktop-inspection helper also exited and its task
was removed. The ordinary Fetcher remained intact, and no native hidden
workspace was created by this direct CLI run.

### Summary wording and byte-count limits

The final CLI line reported **2 verified, 1 skipped, 0 failed**. In this build,
that summary groups unresolved and needs-review outcomes under “skipped.”
The journal and workspace status correctly identify the third component as
unresolved; no explicit skip was approved. This presentation discrepancy is
tracked in [#238](https://github.com/zevarix/retro-fetcher/issues/238) and is
explained beside the guide's CLI example.

Stdout recorded one application-level Downloading sequence from 0 to 32,768
for the shared source, followed by verification of the second component
without another Downloading sequence. Both component receipts contain
`bytes_downloaded: 32768`: the reused-source row receives its known source
size from the executor's explicit fallback. These fields must not be summed
as unique network traffic. No separate physical network-byte measurement is
claimed. The source-reuse branch and fallback were inspected in
[`src/download.rs`](../../../src/download.rs).

## Documentation corrections and source basis

The drafts name local-open/add actions, **Check folder**, its completion
message, and **Start download** / **Download and share**. They explain the
saved-run chooser's catalog names, component count and Review identifier.

Both guides distinguish component counts from unique transfers. Skipping does
not verify a component; Handoff still counts unverified skipped entries as
remaining. Batch Copy/Open recheck current files before their effects; an
empty, failed or stopped check provides no qualified folder.

The current source basis is
[Plan/Download presentation](../../../gui/src/window/plan_flow.rs),
[saved-run selection](../../../gui/src/window/workspace_runs.rs),
[output admission/reuse](../../../src/download/publication.rs),
[download execution](../../../src/download.rs),
[Handoff actions](../../../gui/src/window/handoff.rs),
[Handoff presentation](../../../gui/src/window/handoff_view.rs),
[current-file inspection](../../../src/download/handoff.rs), and
[remaining-source drafts](../../../gui/src/window/continuation.rs).

## Limits and remaining guide coverage

The Windows direct CLI supplement is a separate approval/download run with its
own commands, plan/workspace identities, actual outcomes and byte-count limits
above. It does not qualify an unperformed Mac CLI batch download. Native
discovery/composition/preview and native reused output likewise do not prove
fresh native payload transfer.

S07 still owns stopped/failed transfer recovery and explicit restart. S08 owns
Storage review/removal; S09/S10 own torrent review/sharing. Deferred searches,
exhaustive path conflicts, region edge cases and collection limits remain
source/retained-evidence checks or their separate campaign. No new
Browse-mirror admission is claimed.

Receiving Retro Distro FixDAT generation, source scan, matching, reviewed
archive import and completeness refresh are **unperformed**. No ordinary
Retro Distro session belongs to this pass. Cross-machine transfer,
legacy/single-plan Handoff and a stopped or failed current-file check are not
newly exercised here. Broader provider/collection acceptance remains #167;
public release/download qualification remains #216.

## Images and website

The three original Intel Mac Light PNGs illustrate distinct states: the named
catalogs and their readiness, the frozen selected-download review, and the
current partial Handoff. Each is 2560 × 1656 pixels and retains its actual
`2b44a78` native title. Neutral owned paths and synthetic/public names were
inspected before publication. No crop, edit, redaction or resampling was used.

| Published image | Bytes | Original and published SHA-256 |
| --- | ---: | --- |
| `batch-catalogs.png` | 392,365 | `35160024f8f4f8c768adeaea180d96514b27298ff106bcc5d574e1c8a7e4b276` |
| `batch-download-review.png` | 419,181 | `8063343e3f4eba45b0307e11f8a2203949369349d6fabab33b930832d01a0fa9` |
| `handoff-partial.png` | 445,599 | `83b776913b634f86f6097d08929e7e42ce6f4701ed1110a2a9abc5cefea82c4e` |

The [provenance record](../../screenshots/README.md#batch-review) retains the
original filenames, exact executable, fixture and capture boundaries. No
Windows image is substituted for a native Windows walkthrough.

Retain the exact site build, deployment and actual desktop/phone checks in both
themes in [PR #239](https://github.com/zevarix/retro-fetcher/pull/239) and #211.
That qualification includes full-size links, current-query search, navigation
and owned-browser/helper cleanup. Native capture acceptance alone does not
establish a website pass.
