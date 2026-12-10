# Native documentation screenshots

These captures illustrate actual application states using controlled sample
data, including synthetic catalogs and generated or public sample files.
The source and capture records below identify what each image can demonstrate.
The Windows additions were inspected against guide/source base
`75587df50519e68bddb7221cb9752638b4f7c5dd`; this retained-image review did not
launch a new native session or complete the guide walkthroughs in
[#211](https://github.com/zevarix/retro-fetcher/issues/211).

The first-download section below records a later, fresh sample walkthrough on
Windows and Intel macOS against guide base
`455e1c1b574212e0b8e4acf9436b209a4c71ade6`.

The sample and partial-Handoff originals predate **Save collection return…**
and the shared file-checking refactor introduced by PR #246 at `eec533e`.
Their ordinary qualified-folder controls and counts remain relevant to the
guide, with their actual build labels preserved. The
[current-source reconciliation](../qa/documentation-acceptance/2026-12-09-guide-audit.md#integration-base-reconciliation)
distinguishes source consistency from native acceptance of the newer action
and implementation.

## Intel macOS Browse and Activity

The original integrated qualification is
[#204](https://github.com/zevarix/retro-fetcher/issues/204#issuecomment-7539948303).
The screenshots below are from Intel macOS, 1280 × 800 client points at 2×
scale, with the 29-point native title bar included in the original window
capture. The integrated source was
`3f9a1af2d6e74a9206580ad63dc89b7b0dc5bd8d` (tree
`9b5b852cde7ad9e9201cfbed32ab56b75500378d`). The signed qualification
fixture executable SHA-256 is
`ccde5d94fd5a981af6a0343524b81f8770811844bae37f40771df6677b0f4ead`.
Its only source delta was the local catalog transport fixture, as recorded
in the qualification report; the app's "local edits" label is retained.
These captures do not claim current provider availability or qualify a new
destination implementation or release.

| Published image | Theme | Pixels | Native capture label | Publication treatment |
| --- | --- | --- | --- | --- |
| [Browse picks](browse-picks.png) | Light | 2560 × 1560 | browse-two-picked-light-1280 | Crop to Browse controls; unrelated footer omitted. |
| [Activity Components](activity-components.png) | Dark | 2560 × 1658 | activity-details-dark-1280 | Original native window crop, unchanged. |
| [Activity Diagnostics](activity-diagnostics.png) | Dark | 2560 × 900 | diagnostics-current-run-dark-1280 | Crop to the run summary and diagnostic reason; local paths and messages excluded. |

Original window crops and published derivatives were inspected visually.
Only the published, privacy-checked PNGs are stored here.

| Published image | Original window SHA-256 | Published SHA-256 |
| --- | --- | --- |
| browse-picks.png | `0d60c4335d09d79d3b2815d39f519e6a0c9429ad022914fe3c0a00348c123344` | `f41784741e22eead88be0c0ce3ea0a96d77dca24c23b129ec81236659dd3477f` |
| activity-components.png | `7036d2117f336304a458abdeb973f48f5e51c10d0eebfaf06adfd4cf759cb5d0` | `7036d2117f336304a458abdeb973f48f5e51c10d0eebfaf06adfd4cf759cb5d0` |
| activity-diagnostics.png | `61e8ed3e2a9ae7002f1b338667dfd9146e67a3b5d5c14272a6c9f90e126e0b84` | `7d144f4f6f8b836afccd63725c9b2521d9c8d1394775816c97f469ced976ee5b` |

## Windows Settings

The saved-sharing example comes from the accepted
[#207 Settings candidate](https://github.com/zevarix/retro-fetcher/pull/217#issuecomment-7535402871),
source `424c287912034997a13078dda3cd4cc26e952ceb`, tree
`9444602639f92b28e26c1cf8de6e518037e81bcb`. The clean Windows x86_64
executable SHA-256 is
`c2f7289918d78b1d8ed48791c8127bf93afcc6d077dc67d86492251d6eeca3e0`.
The original `identity.json` receipt has SHA-256
`0209063e5a5de305fff721766ac4e84318b2343c4724cc6be427f94e1a45e5c9`.
The integrated #204 record carries this unchanged Settings qualification.

This is an original application-client capture, without a native title bar,
at 144 DPI (1.5× scale). No crop, redaction or image transformation was applied
for publication. The selected receipts identify Windows and the binary
architecture; they do not retain the exact Windows OS build.

| Published image | Theme | Logical size | Pixels | Original capture | Capture time (UTC) |
| --- | --- | --- | --- | --- | --- |
| [Saved sharing limits](settings-sharing-limits.png) | Dark | 1280 × 800 | 1920 × 1200 | sharing-1280-dark.png | 2026-12-08T23:37:26.4962256Z |

The original and published file has 76,188 bytes and SHA-256
`f02a63a9bbdd3ec1df78d003e674f5cda1aed03a030b48de811ba956f959df84`.
The sharing theme-matrix receipt is
`step-032-dark-layout-matrix-result.json.step-11.json`, SHA-256
`a1f9b21dfd09663e1d5103119b6d768426d38c987943f921fc9796fdc67086c2`.
The earlier combined-save exercise and canonical #217 acceptance record bind
the normalized ratio to the saved preferences.

The image shows **Unlimited**, ratio **1.200** and **Preferences saved**.
It demonstrates the saved example values, not an active sharing session or
limit enforcement. The visible build label is retained. Capture brief S10
remains partial in the
[documentation acceptance inventory](../qa/documentation-acceptance/README.md).

For source compatibility, `gui/src/window/sources.rs` remains blob
`b144a78102a9b681d96b7012a168d6c6a19cec81` across the captured Settings
candidate, the integrated redesign and the original retained-image audit base.
The sharing-fields implementation remains blob
`cbd73b7dff617c499d35600e5b893bae8b169b96`; the relevant preference and
sharing-service behavior was also compared. The newer Sources image below
replaces the former disabled-route illustration.

## Sources and saved preferences

[Sources settings](settings-sources.png) accompanies
[Configure sources](../sources.md#set-up-the-desktop). It is a fresh native
Intel Mac capture from the [Sources walkthrough](../qa/documentation-acceptance/2026-12-09-sources.md),
using isolated preferences with the public `mattcurrie/dmg-acid2@v1.0` scope.
GitHub Releases is enabled and first. The reordered MiNERVA group and its
configured custom-directory example are disabled. The footer reads
**Preferences saved** and the save strip reads **No changes to save.**

Application source is `2b44a78efb5e1cb15e4b6493d2c3ec4abad2d6fc`, tree
`bc14b6adeb80c9cc307124e45df2999a989f35a8`. Application and Cargo input objects
match guide base `4e8115fee09aca25c92c513103ebb684f9e0f4bb`.
The clean, separately bundled QA application's signed executable SHA-256 is
`b5fd525beb894771817c8f879437866f4d894c00dc2cfb40b8f85a14b99c79ca`.
Its local ad-hoc signature is not a public package or notarization claim.

| Property | Observed value |
| --- | --- |
| Platform | Intel x86_64 macOS 15.8.3, build 24H241 |
| Native theme | Light |
| Client / frame | 1280 × 800 points, plus a 28-point title bar, at 2× scale |
| Original pixels | 2560 × 1656 |
| Original capture | `mac211-s04-saved-normal-light-native.png` |
| Capture file timestamp (UTC) | 2026-12-09T18:11:30.454915Z |
| Original and published bytes | 391,148 |
| Original and published SHA-256 | `0626ce50751eef135e3f1e792f8571b0c1c32dc48c74e932001409a6f57f07bd` |

Publication changes only the filename. The original bytes were copied intact;
there is no crop, redaction, resampling or generated imagery. The maintainer
personally inspected the original native pixels, visible scope/order, saved
confirmation and publication privacy. This isolated configuration illustrates
saved controls; it does not establish availability or transfer acceptance for
the disabled providers. Platform walkthrough results and open presentation
findings are recorded separately in the acceptance report.

## Windows reopened run

[Reopened Activity](activity-reopened-run.png) comes from the
[Windows #222 qualification](https://github.com/zevarix/retro-fetcher/pull/222#issuecomment-7544614866),
source `2b44a78efb5e1cb15e4b6493d2c3ec4abad2d6fc`, tree
`bc14b6adeb80c9cc307124e45df2999a989f35a8`. The clean Windows x86_64
executable SHA-256 is
`a29dcebfb2856c2a7e85be242a486348a2083dd71435f93cd55c8b8e270a9a97`.
Its application source and build inputs match the audit base; intervening
changes concern documentation, images and website publication.

| Published image | Theme | Logical size | Pixels | Original capture | Capture finished (UTC) |
| --- | --- | --- | --- | --- | --- |
| activity-reopened-run.png | Light | 1280 × 800 | 1920 × 1200 | native27-reopened-stopped-run.png | 2026-12-09T07:42:57.6472800Z |

This is an original client capture at 144 DPI (1.5× scale), without the native
title bar. Its 175930 bytes are unchanged. Original and published SHA-256:
`67c47897c373b081670093e071b08ff50c9461bf6d4bf2830bddb11a7060459f`.
The selected receipt does not retain the exact Windows OS build.

The retained `capture-manifest.json` SHA-256 is
`bd204dcfeac2dea9b4da74867d2e16cc354cbc751b18b0939a640758fa05ea06`.
The `native27.result.json` SHA-256 is
`886f9814f7585bc99ebc40dcd81ca0eda5eff7f7f3346978781b74ce2b245d21`.
The image was captured successfully before a later harness wait for completion
timed out after opening the Resume review. The whole `native27` job is not
labelled passed. The canonical #222 record separately documents the inspected
recovery review and subsequent completed recovery.

The image shows the reopened **Copper recovery sample** with 72 verified,
927 pending and one stopped component, plus **Resume**, **Retry remaining** and
**View Handoff**. The fixture contains 1,000 owned synthetic rows and reuses
existing bytes; its accepted recovery reported zero received bytes. This is
not a fresh network-transfer or collection-coverage claim. The screenshot
does not display the eligible-retry or explicit-restart review. Those later
observations are recorded in the
[recovery continuation](../qa/documentation-acceptance/2026-12-09-recovery-storage-sharing.md).
The visible `2b44a78` label and recorded stopped state are preserved.

## Intel macOS first verified download

The four sample images accompany
[Your first verified download](../getting-started.md). They are fresh native
captures from the [December 9 walkthrough](../qa/documentation-acceptance/2026-12-09-first-download.md),
using the public `mattcurrie/dmg-acid2@v1.0` release. The same documented workflow
was exercised separately on Windows; these images identify only the Mac run.

These originals use the earlier sample DAT without a header version. The current
example adds `<version>1</version>` for Retro Distro's existing import contract;
the sample name, ROM name, size and expected payload hash are unchanged. The
original pixels, input identities and approvals are retained. The
[final walkthrough record](../qa/documentation-acceptance/2026-12-09-final-walkthroughs.md)
records the revised metadata's separate admission and receiving evidence.

Application source is `2b44a78efb5e1cb15e4b6493d2c3ec4abad2d6fc`, tree
`bc14b6adeb80c9cc307124e45df2999a989f35a8`. Its application source and Cargo inputs
match the guide base. The separately bundled QA app has unchanged clean source,
and its signed executable SHA-256 is
`b5fd525beb894771817c8f879437866f4d894c00dc2cfb40b8f85a14b99c79ca`.
Strict signature verification passed; this locally ad-hoc-signed candidate is
not a notarized or publicly released package.

All four images are from Intel x86_64 macOS 15.8.3, build 24H241, in the native
light theme. Each original PNG is **2560 × 1656 pixels**: a **1280 × 800 point
client plus a 28-point title bar at 2× scale**. The OS captured the exact owned
application window bounds. Publication changes only the filenames; there is no
crop, redaction, resampling or generated imagery. Both the original and copied
publication images were personally inspected.

| Published image | Original capture | Bytes | Capture file timestamp (UTC) |
| --- | --- | --- | --- |
| [Sample ROM details](sample-review.png) | mac211-sample-review.png | 417019 | 2026-12-09T16:39:46.860844Z |
| [Sample approval](sample-download-review.png) | mac211-sample-approval.png | 416123 | 2026-12-09T16:42:27.914762Z |
| [Verified sample](sample-verified.png) | mac211-sample-verified.png | 349573 | 2026-12-09T16:42:53.293466Z |
| [Current sample Handoff](sample-handoff.png) | mac211-sample-handoff.png | 388091 | 2026-12-09T16:43:11.841661Z |

| Published image | Original and published SHA-256 |
| --- | --- |
| sample-review.png | `1ba44bef911cfb081404d0280ac7cae3c7af97805aa05428bc99a02b8cfb49a2` |
| sample-download-review.png | `87c0cad5f30a7f3438232fda1a7afe08d24160a4525a27d0ae9b3fd657b9a2d6` |
| sample-verified.png | `01f16fcf12913d1ec7c8788093af86577910b6ce64dbdd0b4c6b122c44f717fe` |
| sample-handoff.png | `bb927e4c61876d8e186c26143da99d85b8dbe4222750c0cb4d69e54e32349629` |

The retained capture manifest SHA-256 is
`88149b9e46570362efd0153a7bb285074b3fd974ba475ecc462b902e37f325eb`;
the independent verification receipt SHA-256 is
`cdd52b4216bb5ae25480f6343e7189084bf3c3e3d79a772cf6530cd3df623ca3`.
Detailed receipts remain in the owned evidence workspace because they also
contain host-local process identities.

The review image shows the one-component catalog and exact GitHub candidate,
with listing evidence explicitly tentative until byte verification. The
approval image shows the checked neutral destination, exact selected scope and
ready **Start download**. The completed Activity image records one verified
component and 32.0 KiB received; the separate Handoff image shows its current-file
check at **1 verified, 0 remaining**. These are stages of the same native run,
batch fingerprint
`ae6e0be9893083ea26200db0437582bf765275fb03d82f0ba0bb30ca05b5389c`.
The result ledger independently records 32,768 downloaded bytes, and the visible
and Handoff output copies both match the documented sample SHA-256.

The original build labels, application scroll indicators and long-path ellipsis
are retained. The displayed paths are neutral owned sample locations, with no
personal collection or home-directory information. This successful one-file
Handoff does not satisfy S06's separate partial-result brief or qualify an import
into Retro Distro.

## Batch review

The two batch images accompany [Catalog batches](../catalog-batches.md). They
are fresh Intel Mac native captures from the
[batch and partial-Handoff walkthrough](../qa/documentation-acceptance/2026-12-09-batch-handoff.md).
Two synthetic catalogs retain distinct DAT identities and select the same
public `mattcurrie/dmg-acid2@v1.0` asset. Catalog B also contains one component
without a selected source. The separate skip observation is recorded in the
walkthrough; these publication images show zero explicitly skipped components.

The application source is `2b44a78efb5e1cb15e4b6493d2c3ec4abad2d6fc`, tree
`bc14b6adeb80c9cc307124e45df2999a989f35a8`. Its application, test, tool and Cargo
inputs match guide baseline `bae0d5ecb10724d3a1d3397e3de64df5f29b6f8b`.
The unchanged, separately bundled QA executable has SHA-256
`b5fd525beb894771817c8f879437866f4d894c00dc2cfb40b8f85a14b99c79ca`;
its local strict signature check passed. This is not a public package or
notarization qualification.

All three images in this section and Partial Handoff below were captured on
December 9, 2026, using Intel x86_64 macOS 15.8.3, build 24H241, in the native
Light theme. Each original PNG is **2560 × 1656 pixels**, containing a
**1280 × 800 point client plus a 28-point title bar at 2× scale**. Publication
changes only the filenames. The original bytes and full native frames are
preserved, without cropping, redaction, resampling or generated imagery.
The maintainer personally inspected all three original frames and checked
their copied publication hashes.

| Published image | Original native capture | Bytes | Original and published SHA-256 |
| --- | --- | ---: | --- |
| [Catalogs in plan](batch-catalogs.png) | `mac211-s05-catalogs-normal-light.png` | 392,365 | `35160024f8f4f8c768adeaea180d96514b27298ff106bcc5d574e1c8a7e4b276` |
| [Selected download review](batch-download-review.png) | `mac211-s05-review-normal-light.png` | 419,181 | `8063343e3f4eba45b0307e11f8a2203949369349d6fabab33b930832d01a0fa9` |

The Plan image shows both catalog identities and **2 of 3 included components
ready · 0 skipped**. The source-less row is **Unchecked** after reopening the
portable plan; its prior discovery notes are not part of that portable file.
The Download image shows the checked neutral destination, **2 selected files**,
**1 without a selected usable source**, **0 skipped or outside selected
regions**, and the enabled **Start download** action. One shared 32.0 KiB
source contributes to 64.0 KiB of catalog-component output estimates. These
estimates are not a claim of two distinct network transfers.

## Partial Handoff

[Partial Handoff](handoff-partial.png) accompanies
[Check the current files](../retro-distro-handoff.md#check-the-current-files).
Its platform, source, native theme and unchanged-pixel treatment are the same
as the batch images above.

| Published image | Original native capture | Bytes | Original and published SHA-256 |
| --- | --- | ---: | --- |
| [Partial Handoff](handoff-partial.png) | `mac211-s06-partial-normal-light.png` | 445,599 | `83b776913b634f86f6097d08929e7e42ce6f4701ed1110a2a9abc5cefea82c4e` |

The selected approved run is
`54abea36357c8fc7067b695bc9aa64652557cb5828223fa1b6e9bff591ea49a2`.
The actual native current-file check returned **2 verified / 1 remaining**:
Catalog A is 1/0 and Catalog B is 1/1. Both DAT identities, the run-specific
`.retro-fetcher/runs/` folder, **Recheck verified folder**, **Copy folder path**
and **Open folder** are visible. The app's long-path ellipsis is retained.

This run reused known public bytes already present in the owned visible
destination, verified both catalog-component copies and recorded zero received
bytes. It is not a fresh network-transfer example. Paths and catalog names are
neutral controlled fixtures. The receiving Retro Distro scan/import is
unperformed; this image demonstrates Fetcher's current-file qualification.
The acceptance report separately records run selection, external-file-change
checks, platform coverage, presentation findings and remaining observations.

## Windows recovery review

The new recovery image accompanies
[Continue a selected transfer](../troubleshooting.md#continue-a-selected-transfer).
It is a fresh Windows 11 Pro, build 26300, x86_64 native capture from December 9,
2026, at 96 DPI in the Light theme. The original **1296 × 839 pixel** frame
contains the **1280 × 800 pixel client** and native window border/title bar.
Only its filename changed for publication; no crop, redaction, resampling or
generated image was used. The maintainer personally inspected the original
and confirmed the publication copy is byte-identical.

The unchanged application source is
`2b44a78efb5e1cb15e4b6493d2c3ec4abad2d6fc`, with source compatibility through
guide base `7200ef19cbd87b5a31e9fe7bd3e53da3e379a23b` recorded in the
[guide audit](../qa/documentation-acceptance/2026-12-09-guide-audit.md).
Its freshly checked GUI executable SHA-256 is
`a29dcebfb2856c2a7e85be242a486348a2083dd71435f93cd55c8b8e270a9a97`.
The capture time is `2026-12-09T21:21:41.1869573Z`. This capture retains that
original title and build label.

| Published image | Original native capture | Bytes | Original and published SHA-256 |
| --- | --- | ---: | --- |
| [Eligible retry review](recovery-review.png) | `job10-retry-review-light.png` | 83,213 | `76e81865d9aec3c1b37e523bfca4dd79a34b870d4aec9f898e1d992880819e2c` |

The stopped synthetic run has **80 verified / 119 pending / 1 stopped**.
Its review contains **120 eligible / 80 recorded verified**, the selected
neutral destination, and **Cancel** / **Retry remaining**. The frame explains
the review boundary; the walkthrough separately records actual cancellation,
confirmation and preservation in the
[recovery record](../qa/documentation-acceptance/2026-12-09-recovery-storage-sharing.md).
The existing synthetic bytes were reused, with
no received-payload claim. This image does not illustrate explicit partial
restart or repair the missing batch restart action tracked in
[#240](https://github.com/zevarix/retro-fetcher/issues/240).

## Windows selected-run Storage

These fresh originals accompany
[Inspect storage before removing cache](../troubleshooting.md#inspect-storage-before-removing-cache).
They share the Windows platform and unchanged executable identity in
[Windows recovery review](#windows-recovery-review). Both were captured on
December 9, 2026, at 96 DPI. Publication changes only their filenames, and
the maintainer personally inspected their original pixels and copied hashes.

| Published image | Theme / client size | Original pixels | Bytes | Original and published SHA-256 |
| --- | --- | --- | ---: | --- |
| [Selected-run inspection](storage-inspection.png) | Light / 1280 × 800 | 1296 × 839, native frame included | 71,159 | `3605148df05e27c958a2c556827315fc918def6cddc97a7245367dd712787723` |
| [Incomplete removal review](storage-removal-review.png) | Dark / 1000 × 680 | 1016 × 719, native frame included | 66,048 | `4bf69bd141213fb2e0af34099b4a4f011b52d6c0587c052d32d5ee20c4003fc6` |

The original native captures are `job24-storage-inspection-light.png`, started
at `2026-12-09T21:31:05.2295209Z`, and
`job29-storage-incomplete-dark-compact-paths.png`, started at
`2026-12-09T21:35:37.1581055Z`. Their retained local aliases are
`storage-inspection-light.png` and `storage-incomplete-review-dark-compact.png`.
Both show the owned Maple run,
Review fingerprint
`988f19ac133a56212f3c1b9662434d84082993c767612e9ebeea01eca7618369`.
Inspection shows three output and three Handoff files, one completed cache,
two incomplete files and a retained unknown file. The second frame is the
same run's incomplete-discard review after the completed cache was removed.
It is naturally scrolled, without cropping, so both exact candidate paths,
the progress-loss warning and review actions are visible; the selected-folder
summary is above the viewport.

The [Storage walkthrough](../qa/documentation-acceptance/2026-12-09-recovery-storage-sharing.md#s08--selected-run-storage)
separately records chooser Cancel, actual completed-cache removal and actual
incomplete discard, with independently compared preservation of sibling-run
cache, verified output and unrelated files. These five synthetic cache inputs
were added to genuinely approved/completed owned runs. They are not evidence
of an interrupted network transfer. The visible paths are neutral test paths;
no private home directory, collection content or ordinary sharing job appears.

## Windows torrent review and sharing choice

These fresh originals accompany [Torrents, peers, and sharing](../torrent-sharing.md).
They use the unchanged Windows `2b44a78` application, OS, executable identity
and 96 DPI scale recorded in [Windows recovery review](#windows-recovery-review).
They were captured on December 9, 2026. Original native frames and build labels
are unchanged; publication changes only filenames. The executor and maintainer
personally inspected all three originals, and the copied hashes match.

| Published image | Original capture | Theme / client size | Pixels | Bytes | Original and published SHA-256 |
| --- | --- | --- | --- | ---: | --- |
| [DAT targets](torrent-targets.png) | `job35-torrent-targets-light.png` | Light / 1280 × 800 | 1296 × 839 | 66,550 | `16c9d8b285bb1a4745687b25efc71168eccceb7862c1440a9e12dece26c0578f` |
| [Companions](torrent-companions.png) | `job36-torrent-companions-dark-compact.png` | Dark / 1000 × 680 | 1016 × 719 | 64,641 | `b4cc0b563057084ce3ab2f04d912a03c0671711c2957c3559f2c48877263d09c` |
| [Download-only choice](sharing-choice.png) | `job40-torrent-approved-target-visible.png` | Dark / 1000 × 680 | 1016 × 719 | 60,469 | `4d90c7fcf568d425cb6d803098c953b30ff9342f86f5f50af432cd15d75b9044` |

Capture start times (UTC), in the same order, are
`2026-12-09T21:39:56.8854723Z`, `2026-12-09T21:40:43.3238299Z` and
`2026-12-09T21:43:34.0054924Z`. The private native provenance receipt also
retains capture completion times, exact bounds and DPI. Its SHA-256 is
`82befe9cae9111b43ca014335009b031a049d28f526263f57a100a06b8b677bb`.

The owned two-file v1 torrent has actual infohash
`f5428521147b6523349196778d18093cc1831a4c`. Its 24 KiB DAT target crosses a
16 KiB piece boundary and needs an 8 KiB companion. Metadata and payload hashes
were independently checked. The native app opened an unapproved portable plan
derived from that metadata; this operation does not parse the `.torrent` or
establish public-peer availability. The
[qualification record](../qa/documentation-acceptance/2026-12-09-recovery-storage-sharing.md)
preserves those input and transport boundaries.

The target and companion views retain separate roles and show **Transfer
estimate unavailable / Verified output · 24.0 KiB**. No 32 KiB estimate is
attributed to the UI. The sharing-choice image is naturally scrolled to the
expanded scope and controls. **Download only** is checked, **Sharing Off** is
visible, and **Start download** is offered. Only the target appears in the
reviewed sharing scope; companion transfer membership is not sharing approval.
No transfer was started in this review walkthrough, and its proposed destination
remained absent. All displayed names, metadata and paths belong to the synthetic
fixture; no personal collection or ordinary sharing session is shown.

## Windows active sharing session

`sharing-session.png` is the byte-exact original
`job05-sharing-active-dark-compact.png`, captured at
`2026-12-09T22:38:47.9577062Z` on Windows 11 Pro build 26300, x86_64, 96 DPI.
The Dark client is 1000 × 680 logical pixels; its original native frame is
1016 × 719 pixels. The 56,060-byte PNG has SHA-256
`1a4a32dd4e6919ccbd57d5d7b49513f795d46593da0151eba942ecdd7109aec1`.
The executor and maintainer personally inspected its original pixels; its
Gateway byte-exact read and local copy matched that length and hash. There is
no crop, redaction, resampling or generated content.

The visible **QA loopback · 7200ef1** label identifies a disposable transport
fixture based on `7200ef19cbd87b5a31e9fe7bd3e53da3e379a23b`, with patch SHA-256
`95208617feef57d309eb43b2a7295b629d1ef69e867c8d9ae7da76cb634746f7`.
The exact Windows GUI is 50,731,008 bytes, SHA-256
`c59361218c8fc5a74a3a47c0e88a906e9012fd1a3e209f9d7fb3e5917989d88c`.
The isolated peer, disabled discovery and tracker-client correction are
described in the [qualification record](../qa/documentation-acceptance/2026-12-09-recovery-storage-sharing.md).
Those source changes are not part of the shipping documentation PR.

The actual transfer obtained the controlled torrent's selected 24 KiB target,
recorded one verified component and returned current Handoff at **1 verified /
0 remaining**. The native Sharing tab shows the approved target's active job,
**Pause**, **Stop sharing**, and **0 bytes shared**. The image does not establish
an upload to another peer, a public-network route, or a sharing approval for
the 8 KiB companion. It contains only synthetic names, with no personal path
or ordinary sharing session. Pause/Resume/Stop, persistence, file effects and
runtime cleanup are separately recorded observations; pixels alone do not
prove them.

## Publication review and refresh

All three Windows originals were retrieved byte-exactly, checked against their
retained hashes and visually inspected at original resolution. The captions
match visible states and controls. The selected images contain synthetic
catalog names and no personal filesystem paths. Inspected Handoff and Storage
originals with personal paths were excluded and remain recapture work. The new
first-download images use neutral paths from the start; their successful sample
does not replace the partial Handoff or Storage scenarios.

Refresh these images when relevant behavior or layout changes. Keep original
qualification artifacts in their existing evidence workspace. Do not publish
private output paths, credentials, personal collection names, ordinary sharing
sessions, or captures that imply verification of an unqualified build. Retain
useful text instructions and alt text, and link to the full-size PNG. Register
each maintained image in the site's explicit
[asset list](../../website/scripts/pages.mjs).

When replacing an image at an existing filename, update a content version on
both the embedded image and its full-size link, for example
`settings-sources.png?v=0626ce50751e` for the saved Sources capture above. Use
the new SHA-256 prefix, and check a previously opened page as well as a fresh
browser session after publication. Otherwise a returning browser can retain
the old image underneath the new caption. The query changes the public cache
identity; it does not change the original PNG bytes or its repository path.
