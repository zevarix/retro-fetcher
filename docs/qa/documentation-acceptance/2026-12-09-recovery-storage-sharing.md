# Recovery, Storage and torrent documentation qualification

Owner: [#211](https://github.com/zevarix/retro-fetcher/issues/211). This is the
December 9, 2026 continuation from guide/source base
`7200ef19cbd87b5a31e9fe7bd3e53da3e379a23b`. The accompanying
[20-guide source audit](2026-12-09-guide-audit.md) records instruction/source
checks separately from the observations below. Final exact-head and website
publication checks belong to the integration PR.

## Application and fixture identities

The unchanged Windows candidate is
`2b44a78efb5e1cb15e4b6493d2c3ec4abad2d6fc`, tree
`bc14b6adeb80c9cc307124e45df2999a989f35a8`. Its application and dependency/build
inputs match the guide base. The fresh executable readback is:

| Artifact | SHA-256 |
| --- | --- |
| Windows GUI | `a29dcebfb2856c2a7e85be242a486348a2083dd71435f93cd55c8b8e270a9a97` |
| Windows CLI | `4adb332b083cf9944035832cc134a82c07fb598d2834cd0e6e5bb0d9cd952995` |
| Retained Intel Mac GUI | `b5fd525beb894771817c8f879437866f4d894c00dc2cfb40b8f85a14b99c79ca` |

Windows checks use Windows 11 Pro build 26300, x86_64, 96 DPI, in an isolated
native application with owned preferences, destination and fixtures. The user
confirmed that workstation was available; an initial read-only probe showed
an idle desktop. The normal client is 1280 × 800 and the compact client
1000 × 680; original framed PNGs are 1296 × 839 and 1016 × 719 respectively.
The regular preview on the other Windows workstation was not used.

The Intel Mac is macOS 15.8.3, build 24H241, x86_64. Another active Retro Distro
workstream owns its desktop, so this slice requalifies retained #222 evidence
without launching, focusing, closing or sending input to an app there. Its
original 2560 × 1656 Dark captures contain a 1280 × 800 point client and native
titlebar at 2×. Their original bytes, source compatibility and current retained
executable hash were checked. They expose a private home path and remain
private evidence; no edited derivative is published.

All ordinary approvals and result journals are created by the real application.
The synthetic reused `abc` files are three bytes, SHA-256
`ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad`.
Reusing those bytes proves verification/recovery behavior, not fresh network
transfer. Deliberately supplied cache fixtures are identified separately from
actual interrupted transfers. No approval, result or sharing ledger is edited
to manufacture an outcome.

## S07 — Eligible recovery

### Fresh Windows walkthrough

The **Copper recovery sample** has 200 selected components with owned existing
output. A real Start and Stop produced **80 AlreadyVerified / 119 Pending /
1 Stopped**, with the stopped component at frozen run row 81. The exact saved
snapshot fingerprint is
`5797366242de471a105f9e960e672648f1753df890758de81a73be3dd2d1a4eb`.

The native **Retry remaining…** review showed **120 eligible / 80 recorded
verified**, with the intended visible destination. **Cancel** returned to
Activity; all **291 files** retained their relative paths, sizes, SHA-256 hashes
and modification times. **Resume** reopened the same review. Confirming
**Retry remaining** completed all 200 components. Independent comparison found
all 80 earlier private verified copies and all 206 visible outputs/sentinels
unchanged: **286 protected files**, plus 120 newly verified copies. The final
inventory contained 413 files.

Both the normal Light and compact Dark native reviews were personally inspected;
Cancel and Retry remaining remain visible and reachable. The maintainer also
viewed the two originals. The clean Light image is published as
`recovery-review.png`; [image provenance](../../screenshots/README.md#windows-recovery-review)
records its exact bytes and capture geometry.

The unchanged CLI's `preview` and `workspace-status` both exited zero using
the selected desktop snapshot and visible destination as `--workspace`, with
the isolated source preferences. Status matched the native stopped run. The
normalized snapshot's raw SHA happens to equal its canonical directory key in
this fixture; the guide correctly requires the digest printed for the input
file. These read-only commands do not by themselves prove explicit restart.

Private receipts include `before-retry-cancel.json`, `after-retry-cancel.json`,
`after-retry-complete.json`, `retry-preservation.json`, the CLI preview/status
output and `recovery-cli-identity.json`. They retain exact file comparisons and
are not published with machine-local paths.

### Retained Intel Mac walkthrough

The accepted #222 native report records actual Stop, close/relaunch, explicit
saved-run choice, Resume and confirmed Retry remaining. The original review
shows **49 verified / 950 pending / 1 stopped** and **951 eligible / 49 recorded
verified**. The post-retry inventory, SHA-256
`1fc86879cc024856c35fae9280ff0dee8a7d1aecc9ffb51b154cfbd3005942da`, retains
the initial 49 already-verified rows and stopped row, followed by a separate
journal with 951 already-verified rows. It records 1,000 verified files and
zero received payload bytes.

The original recovery PNG is 465,185 bytes, SHA-256
`20b40dc8f1957e1baac8c12b19b3614748d99250b6265241fff06efeaa4b0165`.
Its visible Cancel control was not exercised in that retained recovery run.
No new compact/Light recovery observation or explicit restart is inferred.

### Explicit restart boundary

The current desktop batch path lacks a per-row partial-restart action; the
independently source-confirmed finding is
[#240](https://github.com/zevarix/retro-fetcher/issues/240). Ordinary bulk retry
excludes those rows. The corrected guide identifies the existing CLI fallback
and separate single-plan controls without claiming a batch desktop action.

A separate owned invalid-resume cache fixture has been authorized under the
[bounded fixture extension](https://github.com/zevarix/retro-fetcher/issues/211#issuecomment-7566432376).
Its actual classification/restart result remains pending until recorded here.
The genuine approval and failure receipt must come from the app; the cache
fault is not evidence of a dropped network connection.

## S08 — Selected-run Storage

### Fresh Windows fixture and completed-cache result

Three genuinely approved runs share one visible destination: Copper (200 rows),
Maple (3) and Willow (2). After their actual completion, five clearly identified
synthetic cache entries were added: Maple has one 3-byte completed cache, a
1-byte partial plus 194-byte matching-source resume marker, and a 38-byte
unknown retained file; Willow has one 3-byte sibling completed cache. These
inputs test Storage classification/removal. They do not establish an
interrupted transfer or a partial-restart result.

**Inspect current download folder** opened the three-run chooser. Selecting
**Maple storage sample**, Review prefix **988f19ac133a**, produced this native
inventory:

| Category | Observed scope |
| --- | --- |
| Download output | 3 files / 9 B |
| Handoff working files | 3 files / 9 B |
| Completed transfer cache | 1 file / 3 B |
| Incomplete transfers | 2 files / 195 B |
| Other retained files | 1 file / 38 B |
| Plans and recovery records | 5 files / approximately 4.8 KiB |

**Review completed cache…** selected exactly one file / 3 B. Reopening the
saved-run chooser and choosing **Cancel** restored the same Maple removal
review. All **433 baseline files** were unchanged across inspection, review and
Cancel. After the exact displayed path was personally inspected, **Remove
reviewed files** removed only that completed cache. All other **432 files**,
including the incomplete pair, sibling cache and verified outputs, retained
identical bytes and modification times.

The separate **Review incomplete discard…** then selected exactly the partial
and resume marker: **2 files / 195 B**, with the saved-progress warning. The
normal Light and scrolled compact Dark reviews were personally inspected;
the latter exposes both exact paths and the warning. **Remove reviewed files**
removed those two candidates, leaving all other **430 files** unchanged in bytes
and modification times. The sibling cache, 205 private verified copies, visible
outputs and unknown/sentinel files survived both cleanups. **Inspect again**
completed afterward.

The publication images are `storage-inspection.png` (normal Light) and
`storage-removal-review.png` (scrolled compact Dark). The maintainer personally
viewed both originals and the normal Light removal-review evidence frame.
The private `storage-summary.json` records the independently compared
433 → 432 → 430 file inventories. This bounded Windows walkthrough passed;
its deliberately supplied cache inputs remain distinct from an interrupted
network transfer.

### Retained Intel Mac completed-cache result

The #222 review identifies **Lantern sample Alpha**, Review prefix
**0ca92067e1c0**, and one 3-byte completed-cache candidate. The actual result is
**1 removed (3 B), 0 retained, 0 failed**. Both original images were retrieved,
hash-checked and personally inspected by the executor and maintainer:

| Original evidence | Bytes | SHA-256 |
| --- | ---: | --- |
| `storage-alpha-reviewed.png` | 420,050 | `85e447b837cddc6a8526a6f80e164b2e8255ae256c792ddcf3be6c1419e97782` |
| `storage-alpha-removed-clean.png` | 368,605 | `91abe69ae40e09e4955ab3a687183faf2ed23fc8df465fef4a85b3d3edeea53e` |

The original inventories were independently read and compared again. Exactly
the reviewed Alpha cache was removed; there were no added files or changed
non-directory records, and **2,032 other non-directory entries** remained
exact, including Beta's cache. Before/after inventory SHA-256 values are
`61ba30cf9c161c21aee7350ca099c8b48e1e528bcbf1887f1629e992fc311b45` and
`b5eb262f1b38955e34ca6e4aa851de21dde7691d1b0402a86f8c7fbc98df80b4`.
The retained comparison receipt is
`7c47473ec020855944e09e662abc0651a33e238592596f1ef12b15bd07398839`.

The original accepted report records saved-run chooser Cancel and OS-picker
Cancel preserving Alpha's review while the separate Meadow Plan was selected.
Separate incomplete discard is not covered. Mixed legacy layouts were inspected
but not cleaned; no legacy-removal pass is claimed.

## S09/S10 — Torrent review and sharing

The new owned v1 fixture has real infohash
`f5428521147b6523349196778d18093cc1831a4c`. Its 408-byte `.torrent` has SHA-256
`b44441368f5aa25e5295ae7ec2cfa1fd3531e4bc0b0b753b53e150e1d4ed490f`.
The portable unapproved review plan has SHA-256
`edc7c8d9805766a2494c51e340dcc61651dec48f80d3fa18f3f5fc5346d0162d`.
Independent bencode parsing checks the actual info dictionary and piece hashes.
Input validation is not a native or transport pass.

| Geometry | Bytes and role |
| --- | --- |
| DAT target | `Selected/Boundary target.bin`, 24,576 bytes |
| Companion | `Companion/Boundary support.bin`, 8,192 bytes |
| Piece 0 | The first 16,384 target bytes |
| Piece 1 | The remaining 8,192 target bytes plus all companion bytes |
| Required piece window | 32,768 bytes |
| Expected DAT output | 24,576 bytes; companion is not DAT output |

Reopening its portable plan preserves reviewed members but does not restore
the transient transfer estimate. The expected native value is **Transfer
estimate unavailable**, with **Verified output · 24.0 KiB**. The fixture's known
32 KiB piece window must not be attributed to that unavailable UI estimate.
Open plan reads derived portable locators, not the `.torrent` file itself.

The sharing review approves the DAT target only. Companion transfer membership
does not approve companion bytes for sharing: only piece 0 is wholly covered
by that target. A positive session requires actual fresh verification,
captured metainfo and completion admission; output reuse cannot manufacture it.
The old #205 dummy-infohash rendering fixture and #204's empty Sharing tab are
excluded as positive S09/S10 evidence.

### Unchanged Windows review walkthrough

The unchanged CLI accepted the genuine schema-7 input. Native **Open plan…**
followed by **Plan → Torrent files** displayed one **DAT target · 24.0 KiB**
and one **Companion only · 8.0 KiB**. Both group controls and the distinct output
size were personally inspected at normal Light and compact Dark sizes. The
reopened transfer estimate was correctly unavailable.

In Download review, **Review approved files** expanded the target-only sharing
scope. **Download only** switched the displayed choice to **Sharing Off** and
the primary action to **Start download**; turning it off restored the sharing
choice and **Download and share**. No transfer was started, and the proposed
torrent destination remained absent. Original target, companion and
download-only review frames were personally inspected by both executor and
maintainer and are published with their unchanged build labels.

This passes the bounded Windows S09 review and S10 choice checks. It does not
qualify fresh metadata discovery, a live sharing session, or the equivalent
Intel Mac walkthrough. The separate disposable loopback variant is being built
after source review; its actual transfer/session result and exact modified-build
identity remain pending here.

## Preservation, cleanup and limits

The Windows fixture session is still active during record preparation; final
owned-process/helper teardown and preservation readback are pending. The Mac
work in this slice is read-only. Its historical #222 ordinary-preview exit
remains an unattributed process-continuity **FAIL**; the old QA close operation's
nonzero return was reconciled with normal OS termination/process absence rather
than retried. Those historical limits are not erased by reusing the bounded
recovery and Storage proof and did not recur during this read-only review.

No public package, public-peer torrent availability, whole collection success,
receiving Retro Distro import, or unmeasured upload is established by this work.
The inventory and final PR must keep the remaining platform/fixture observations
explicit. #211 stays open until its complete acceptance is satisfied.
