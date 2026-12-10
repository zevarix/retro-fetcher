# Recovery, Storage, torrent and Handoff documentation qualification

Owner: [#211](https://github.com/zevarix/retro-fetcher/issues/211). This is the
December 9, 2026 continuation from guide/source base
`7200ef19cbd87b5a31e9fe7bd3e53da3e379a23b`. The accompanying
[20-guide source audit](2026-12-09-guide-audit.md) records instruction/source
checks separately from the observations below. Final exact-head and website
publication checks belong to the integration PR.

This report retains the state observed before the final Mac continuation. The
user subsequently released the input hold. The
[final walkthrough record](2026-12-09-final-walkthroughs.md) records the new
choice check, completed sharing runtime, ordinary Retro Distro receiver and
subsequent preservation/cleanup. Pending statements below describe their
historical boundary, not a continuing request for permission.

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

The Intel Mac is macOS 15.8.3, build 24H241, x86_64. The initial phase
requalified retained #222 evidence while a Retro Distro workstream owned its
desktop, without launching, focusing, closing or sending input there. Its
original 2560 × 1656 Dark captures contain a 1280 × 800 point client and native
titlebar at 2×. Their original bytes, source compatibility and current retained
executable hash were checked. They expose a private home path and remain
private evidence; no edited derivative is published. The later
[Mac slot reconciliation](https://github.com/zevarix/retro-fetcher/issues/211#issuecomment-7567513867)
and [coordination with the new request-admission work](https://github.com/zevarix/retro-fetcher/issues/233#issuecomment-7567722178)
record the boundary for fresh isolated native checks after the earlier owner
completed and cleaned up. Those results remain distinct from retained proof.

All ordinary approvals and result journals are created by the real application.
The synthetic reused `abc` files are three bytes, SHA-256
`ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad`.
Reusing those bytes proves verification/recovery behavior, not fresh network
transfer. Deliberately supplied cache fixtures are identified separately from
actual interrupted transfers. No approval, result or sharing ledger is edited
to manufacture an outcome.

## S06 supplement — Stopped Handoff on Windows

After the explicit-restart walkthrough below, the unchanged app reopened the
201-row approved run with saved fingerprint
`431e0b1fdb5f378d5003242d09c6a53ab1787b6d81b4a994459c966b7d7a2020`.
One bounded native **Recheck verified folder → Stop** attempt was performed.
The helper submitted Recheck at `2026-12-09T22:20:15.1880772Z`, observed an
enabled Stop after 54 ms, and submitted Stop at `22:20:15.2577823Z`.

The actual resulting view said **Verified-folder check stopped** and instructed
the user to recheck current files. It offered neither Copy/Open folder actions
nor a qualified output path. The executor and maintainer personally inspected
the original `job04-after-bounded-stop-attempt.png`: 48,850 bytes, SHA-256
`da674055694d1068ea2c0c8cb71aa875defb405f782f1184f0e6f39c4e350010`,
captured at `2026-12-09T22:20:15.8562051Z`, normal Light, 1296 × 839 framed
pixels at 96 DPI. It remains evidence-only; the existing partial-Handoff image
continues to illustrate the guide.

A subsequent successful Recheck reported **201 verified / 0 remaining** and
restored **Copy folder path** and **Open folder**. Its original frame is
69,024 bytes, SHA-256
`07f28cbc4ce6a2c5f49bf6f9a825e66b93ca1e19be4c44f2a11cf4a1f586b47b`.
Both post-Stop and post-Recheck comparisons preserved all **641 baseline files**
in paths, bytes, SHA-256 and modification times. Their manifest hashes are
`7f95f622bc5f75e13533fe7c006a17599d8d9d119c0afa3e3b1eae88174a3def`
and `77b17b57474282582144d79988df786304106a121032d0ee55d5234f1c9906f6`.
All eight owned process identities exited and all seven temporary tasks were
removed. The normal foreground was restored. The summary receipt SHA-256 is
`9d41cc92ecf270678cbeb45aab02e6b727bae26d1574b17af1d0cbae8778ec8c`.
This closes the Windows stopped check observation. The separate Mac result
follows; it uses its own approved fixture and receipts.

### Fresh Intel Mac stopped Handoff

The first 400-row, three-byte reuse check completed before Stop became
actionable. No Stop was submitted, and all 810 files remained exact. That
timing-limited attempt is not counted as stopped-check evidence.

A separate generated **64 MiB** file, repeating bytes 0 through 255, provided
one bounded actionable check. Its SHA-256 is
`281e519df3077b557c6b03f5da83c4e8d397219259615dd7c3308f89cae8f2a6`;
the input also supplies MD5, SHA-1 and CRC32. Ordinary native approval reused
the existing output with zero network payload. Its saved run fingerprint is
`50d2d614bf509ed3323933b61d0a052a810234da9e78974aa178978e64db5621`.

At `2026-12-09T22:51:15Z`, actual **Recheck verified folder → Stop** actions
both returned zero. The resulting native view said **Verified-folder check
stopped**, with no qualified-folder Copy/Open controls. The executor and
maintainer personally inspected the original normal Light frame,
`large-stopped-handoff.png`: 2560 × 1658 pixels, 239,172 bytes, SHA-256
`fc0dde719579e0ea08b96c4da0b64baba78995950dc408766653859ca16bc79e`.
It remains evidence-only. A subsequent successful Recheck reported
**1 verified / 0 remaining**. Both comparisons preserved all **seven files**
in bytes, SHA-256, modification times and inode identity, including the visible
64 MiB file, its private verified copy and the five actual run-state files.

The stopped-check receipt SHA-256 is
`235d0d0178dc966677b2ea952b0128843baf92307658e9c974b1416cbd7c9f12`;
the successful Recheck preservation receipt is
`7977da5150e6eff3e2843616771a83073fd41d9bcb5997b1377d33b05283aa92`.
The prepared-input receipt is
`e924fee62215d0947ceb2bbac316d0f925639178e5a2f12b3f387c5b5207f683`.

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

### Fresh Intel Mac recovery and Cancel

The new isolated **Meadow recovery sample** uses 400 owned three-byte rows.
Its real Start and Stop produced **48 verified / 351 pending / 1 stopped**;
the native review showed **352 eligible / 48 recorded verified**. The saved
run fingerprint is
`3258a586a66bc7ef3075547fae39b597615c845a76b322a7193b00c1aeede44b`.
**Cancel** preserved all **456 baseline files**, including bytes and metadata.
**Resume** reopened the same review; confirmed Retry remaining completed all
400 rows, adding 354 expected files while preserving the earlier 456. Current
Handoff reported **400 verified / 0 remaining**, with no new payload received.

The executor inspected the normal Light and compact Dark native states. The
maintainer personally inspected the compact Dark retry-review original,
365,050 bytes, SHA-256
`5233c4c0f519de2029917af4b2cd4a761b39d287d052ed33138378755da2a1c8`.
Its 1000 × 680 point client is captured in a 2000 × 1418 native frame at 2×;
the fresh normal frames are 2560 × 1658 for a 1280 × 800 point client.
Cancel, Retry remaining, pagination, the exact selected destination and the
352-row eligible count are visible. These originals remain private evidence;
the guide reuses the already qualified Windows illustration.

One initial Handoff Recheck completed before Stop became available. No Stop
was submitted, and all 810 files remained exact. That timing-limited attempt
does not establish a stopped-check result. The separate bounded Stop case and
cleanup are recorded independently.

### Windows explicit restart and desktop refresh

The current desktop batch path lacks a per-row partial-restart action; the
independently source-confirmed finding is
[#240](https://github.com/zevarix/retro-fetcher/issues/240). Ordinary bulk retry
excludes those rows. The corrected guide identifies the existing CLI fallback
and separate single-plan controls without claiming a batch desktop action.

The separate invalid-resume fixture was exercised under the
[bounded fixture extension](https://github.com/zevarix/retro-fetcher/issues/211#issuecomment-7566432376).
A new, genuinely approved **Copper explicit restart sample** retained the
200 owned rows and added the public 32 KiB sample as run row 201. Actual Stop
left that final row pending. Only its owned transfer cache was then given a
two-byte partial and an 80-byte resume marker lacking the required validators.
No approval or result journal was edited. This is an injected cache fault,
not evidence of a dropped network connection.

Actual native Retry remaining completed the other rows and wrote **Partial
needs restart** for row 201 while retaining both supplied fault files. The
next review showed **0 eligible / 200 recorded verified / 1 blocked / 1 partial
must start again**. Activity and Details offered no batch restart action,
corroborating [#240's source finding](https://github.com/zevarix/retro-fetcher/issues/240#issuecomment-7567310657).
The original evidence frame, `job44-restart-excluded-review.png`, is 63,900
bytes, SHA-256
`1bd55510a46874f807b94a88148812fc305c36c7e689d57a5764e74c9f6ad1c7`,
captured at `2026-12-09T21:48:10.6924684Z`. It is evidence of the missing
action, not a fabricated desktop restart review.

The documented CLI sequence then passed against the exact retained snapshot.
Preview and workspace-status exited zero before confirmation. The printed
input Plan SHA-256 was
`431e0b1fdb5f378d5003242d09c6a53ab1787b6d81b4a994459c966b7d7a2020`;
the download command used that full approval digest, the **visible destination**
as `--workspace`, the same isolated preferences and `--restart-row 201`.
Between `2026-12-09T21:50:30.4606676Z` and `21:50:31.7039987Z`, it downloaded
and verified 32,768 bytes, SHA-256
`464e14b7d42e7feea0b7ede42be7071dc88913f75b9ffa444299424b63d1dff1`.
The command and final workspace-status exited zero; row 201 was **Verified**.

Only the two reviewed fault files were removed. Four expected files were
added: the new result journal, CSV, private verified copy and visible output.
All **637 other files** retained their bytes and modification times, including
405 earlier private verified copies, sibling-run cache and output, and
unrelated sentinels. The total inventory changed from 639 to 641 files.

The desktop needed to reopen the selected saved run to reflect the external
CLI update. **Plan → Download review → Open download folder**, followed by
**Copper explicit restart sample**, 201 components and Review prefix
**431e0b1fdb5f**, refreshed Activity to **201 verified / 0 failed**. Current
Handoff reported **201 verified / 0 remaining** at
`2026-12-09T21:55:01.1051532Z`. The executor personally inspected both frames;
the maintainer independently inspected the Activity frame, including its
current-Handoff footer. The guide now includes this refresh step.

The private before/after inventory SHA-256 values are
`8e3be1563b68892dfe3842a83ba9cb8b28cc6d2a0b5eb85a600b638317364024`
and `06a928fb06384ddaac22f935c3eaf7afd9d2474ae89e730bb22f8d950356ded7`.
The independent comparison receipt is
`81cd272b38613929bae26a16accab861dedba2c99a2233abf2aa99ba034c204e`.
The CLI review/result receipts are
`adcd046b4bcd97a49127445fa360a170fa326901bf04215920da2b27826a3619`
and `a99b29f77c607698b7f7953ecff164ce809bdaf1172d7fdc8eeec1f8fe7d31c6`.

### Fresh Intel Mac explicit restart and desktop refresh

A new genuinely approved 401-row run has saved fingerprint
`ec755ba4cb4c1be24cb5c4df60acf405229812c1f5b8b6f7af8a90d0b377f268`.
After actual Stop, the final public-sample row received a deliberately invalid
two-byte owned partial and resume marker. Actual native retry classified row
401 as **Partial needs restart**; the next review showed **0 eligible /
400 recorded verified / 1 blocked** and no per-row batch restart action.
This independently reproduces #240 on Intel macOS. As on Windows, the supplied
cache fault is not evidence of an interrupted network connection.

The documented CLI fallback used the exact saved `reviewed-plan.json`, the
full printed approval digest above, the visible destination as `--workspace`,
the isolated source preferences and **`--restart-row 401`**. Between
`2026-12-09T22:48:12.001936Z` and `22:48:13.186844Z`, the unchanged CLI
downloaded and verified **32,768 bytes** from the public sample source and
exited zero. The target SHA-256 is
`464e14b7d42e7feea0b7ede42be7071dc88913f75b9ffa444299424b63d1dff1`.

Only the two deliberately supplied fault files were removed. Four expected
files were added: actual JSONL/CSV results and the private/visible verified
copies. All **1,225 other files** retained their paths, bytes, hashes,
modification times and inode identities; the inventory changed from 1,227 to
1,229 files. Reopening the selected saved run through Download's existing-folder
chooser refreshed the native current Handoff to **401 verified / 0 remaining**,
personally inspected by the executor.

The exact apply-plan, command-result and preservation receipt SHA-256 values
are, respectively:

- `856395a51ed5f01c1a8d217dcd59c9c446e9c1f6a6de646d192c4c506607846c`
- `2552efaef5419851a84d2c0fce173ee5fb42cf27a84c394ceaf6ca6dbd3d963d`
- `6b40854f9f5b10da8f1cca906ed04ba56a2be3dbc5f6bd1d5e2a8b922292abff`

The small `fresh-completed-slice-02.json` retains these exact receipt contents,
the stopped-Handoff evidence and the native torrent observations below. Its
SHA-256 is
`e4da247288a8423bad5cdca606b0d201ce3cb684429d82ffce017e31ed7488d7`.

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

### Fresh Intel Mac completed and incomplete removal

Two real approved runs shared the new isolated destination: the 400-row Meadow
run `3258a586a66bc7ef3075547fae39b597615c845a76b322a7193b00c1aeede44b`
and the one-row Lantern Alpha run
`0ca92067e1c08de6f87453d9d6b83073bb217a9d4ad5bc8f72eea6058fb37847`.
Five explicitly synthetic cache inputs were added after genuine completion:
Meadow's completed 3-byte cache, 1-byte partial and 194-byte matching resume
marker, one 41-byte unknown retained file, and Alpha's sibling 3-byte cache.
Neither approval nor any result journal was edited.

The selected-run chooser's **Cancel** preserved all **821 files** and the
existing Meadow review. Reviewed completed-cache removal deleted exactly one
3-byte candidate; all other 820 files stayed exact. The separate incomplete
review displayed both paths and the progress-loss warning. **Remove reviewed
files** deleted exactly those two files / 195 bytes, preserving all **818 other
files** by path, bytes, SHA-256, modification time and inode. The sibling cache,
unknown file, visible output, private verified files and journals remained.

The executor personally inspected normal and compact native review/results.
The maintainer also viewed the compact Light exact-path review and completed
removal originals. Their SHA-256 values are
`005ed21633692fb048518c053edb78c90a92e23e71b57165ee78887978de6fd0`
and `30b2c5056b568adb858a822749e4fd92fe3da2ba8d0ed2fd39eba341b5ef4f9c`.
The compact originals partially frame the native titlebar; they remain
evidence-only and do not establish the cause of #231. The controls, both
candidate paths and warning are legible. Normal captures have complete frames.
The fresh recovery/Storage summary SHA-256 is
`d8f6382a41ab7aa1e37ba0c945d81243f2202812fc698d9cd0e26a0c045d3474`.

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
qualify fresh metadata discovery or a live sharing session. The Intel Mac
observations are recorded separately next. The disposable loopback variant
has its own source, artifact and runtime boundary.

### Unchanged Intel Mac review walkthrough

The unchanged native application opened the same genuine-fixture portable
plan. **Plan → Torrent files** showed the **24 KiB DAT target** in normal
Light and the **8 KiB companion** in compact Dark, with **Transfer estimate
unavailable / Verified output · 24.0 KiB**. The expanded Download sharing
review showed only the raw target, the full expected torrent hash and the
whole-piece limitation. **Download only** was checked, **Sharing Off** was
visible and the primary action was **Start download**. No torrent approval or
transfer occurred. The later proposed off/on toggle was interrupted and is
not counted as a completed choice-persistence check.

The executor and maintainer personally inspected the following unmodified
evidence-only originals:

| Original | Pixels | Bytes | SHA-256 |
| --- | --- | ---: | --- |
| `torrent-files-normal-light.png` | 2560 × 1658 | 363,777 | `6321f78c42a4371ae2176a81e5ff87b44d18353a3135ecf4ceecf71049c027db` |
| `torrent-companion-min-dark.png` | 2000 × 1416 | 346,718 | `482cdcad7a8dcd697d74c6f1666d2c00362f8b492b2885c3b2d83614c2fa1d6a` |
| `torrent-sharing-scope-scroll.png` | 2560 × 1600 | 418,408 | `90c5ccd8a6d1aa3ae3ee994c0ecc48fdf841d180eaa387c49bda4b11f3540aba` |

The final image captures the scrolled application client. Wheel input over the
nested Reviewed batch card did not scroll the outer Download view; moving
over the Sharing card did. An offscreen accessibility press did not expand the
review, while native focus followed by Space did. These are recorded interaction
limits, not an established product defect. The completed-slice receipt above
binds the observations. Metadata review does not establish peer discovery,
successful transfer, sharing controls or a native current-main run.

### Initial disposable fixture and corrected transport

The labelled **QA loopback** variant is a separate build at source base
`7200ef19cbd87b5a31e9fe7bd3e53da3e379a23b` with reviewed patch SHA-256
`bc8b0de3aa7df246b3237f1ad904a34f84c3cc41dd56c1dcb149f83c0a0b415d`.
It is excluded from the shipping documentation PR and is not a production
candidate. Independent review found no blocker in the original patch; the
final review rebound that result after four formatting-only helper changes.

Its only application changes provide an initial loopback peer for the exact
owned torrent, disable public discovery, bind sharing to loopback and require
the explicit isolated sharing root. The title retains the fixture label.
Approval, member/piece checks, DAT verification, publication, completion
registration, persistence, limits and sharing controls use the ordinary code.
The bounded seeder checks the exact metadata and payload bytes, creates a new
private payload copy, uses no public discovery and has an explicit stop file
and 1,200-second lifetime limit. A seeder upload count is not an application
sharing-upload count. Session stop must also be checked at the OS level.

The Windows build ran in a new worktree/target with Rust 1.100.1:

```sh
cargo +1.100.1 build --release --locked --offline --workspace --bins --example doc211_loopback_seed -j 2
```

It exited zero at `2026-12-09T21:59:37.7761324Z`; formatting passed and all
232 compiled source files matched the manifest afterward. The pre/post
readbacks preserved the earlier accepted checkout, its executable hashes and
the ordinary preview process identity. This fixture compile does not add a
production-code change or claim a new production test suite.

| Fixture artifact | Bytes | SHA-256 |
| --- | ---: | --- |
| Desktop | 50,716,672 | `d4c03aaa8e00291aa83ce32338c8347310def61ab86fcfc296a670d6580507a1` |
| CLI | 17,965,568 | `15b3af9fb124001ae0eda40c9dd791c2ef47fe49ee8043eb8dc1b7a06283ab47` |
| Bounded seeder | 11,605,504 | `80ff9139994367e15cd9ce932376604aba76a164e5c938a8fa8073e42350c090` |

The 30,428,966-byte transport bundle has SHA-256
`7f8c70f5814b1fa464df38303e5640efd829fd47a003cd85a4ed07e2fe6abf45`.
Private relay and target readbacks matched that bundle and all three executable
hashes. The eight genuine fixture input files were checked again before
handoff. No credentials, trust configuration or public binary publication was
needed.

The first peer process ended with its remote command session; its listener was
gone and the GUI launcher correctly refused to start against that missing
peer. A new bounded helper kept the second peer alive. Before any application
approval, the independent OS check then found an unplanned wildcard UDP socket
owned by the seeder, alongside its intended loopback TCP listener. The app had
no observed socket and the proposed destination did not exist. The peer's
normal stop-file shutdown reported zero upload bytes and unchanged copied
payload; both TCP and UDP endpoints disappeared. The fixture GUI closed, all
14 recorded process identities exited, and all 11 owned temporary tasks were
removed. This attempt did **not** qualify an eligible sharing session.

Source tracing identified the vendored constructor's unconditional UDP tracker
client, separate from the correctly configured TCP-only peer listener. The
[scope correction](https://github.com/zevarix/retro-fetcher/issues/211#issuecomment-7567621739)
adds one transport-only fixture change in `third_party/librqbit/src/session.rs`:
do not construct or start the tracker client when trackers are disabled. The
complete corrected patch SHA-256 is
`95208617feef57d309eb43b2a7295b629d1ef69e867c8d9ae7da76cb634746f7`.
All four earlier fixture files remain byte-identical. Independent source review
found no blocker; the actual replacement binary and socket checks remain
separate gates.

The corresponding production resource/lifecycle finding is tracked in
[#243](https://github.com/zevarix/retro-fetcher/issues/243). The production
implication is source-confirmed; the observed socket came from the helper using
that shared constructor. No public packet, peer contact or payload exposure is
inferred. The disposable correction is excluded from the documentation PR and
does not resolve that production issue.

The corrected Windows bundle is 30,440,263 bytes, SHA-256
`94ec82231cfa0ef448ab3bb84a5737b1736938c6ab165fcc7c8837571091078d`.
The locked/offline optimized build ran from `2026-12-09T22:22:02.4367038Z`
to `22:23:23.1564589Z` and exited zero; its formatting check also exited zero.
All 232 compiled source files matched the updated manifest, and accepted
ordinary artifacts, checkout and preview process identity remained unchanged.

| Corrected fixture artifact | Bytes | SHA-256 |
| --- | ---: | --- |
| Desktop | 50,731,008 | `c59361218c8fc5a74a3a47c0e88a906e9012fd1a3e209f9d7fb3e5917989d88c` |
| CLI | 17,976,832 | `e6c5e8fe661b1d85ce50e9e98008890faa911b554b95c66c0fc451db1c7abf1e` |
| Bounded seeder | 11,620,352 | `bc2d61407a9171a2f57e8891da452b009c5b8c38a37561ffd7260876549dc1c9` |

### Corrected Windows eligible session and persistence

The target workstation checked the replacement bundle and all three artifact
hashes. Before approval, the new helper had only its expected loopback TCP
listener and **no UDP endpoint**. The input admission receipt is
`a48105a91f6559b3efce9b27fd63ef528bc272e955daba4747e35fdb4f49c2b8`;
the independent peer network-admission receipt is
`67a7f4737af6f8e2e344d4ca2e909ec1c17f76861bc69e0be5f685385428838d`.

The executor reviewed the target-only approval in the actual native app and
selected **Download and share**. The newly approved run is
`eb2cf559045d9795a8d071b01c9fdc16c22e2e9a345dd3b0d4b9a6a93a49b2d1`.
It genuinely obtained and verified the 24,576-byte target, SHA-256
`335d76093d507a393b223546a57b19bdff804e3dab816bba215fe77624bb4ecd`,
then reported **1 verified / 0 remaining** in current Handoff. The result
records one complete eligible 16,384-byte piece. The sharing ledger approves
only member index 0, with 24,576 verified payload bytes. The companion is not
an approved sharing member or published DAT output.

The native **Sharing** state exposed **Pause** and **Stop sharing**. Pause
settled to **Paused**, and that intent survived normal close/relaunch.
**Resume** returned to Sharing. **Stop sharing** settled to **Stopped** and
survived a second relaunch, with the stop marker retained, no sharing action
buttons and no app TCP/UDP endpoint. The reopened stopped card displays the
torrent identifier rather than the earlier target filename; the guide states
this observed presentation. Sharing state persisted independently of the
Activity run, which was not automatically reopened.

The maintainer and executor personally inspected the published compact Dark
active-session original and the normal Light stopped-after-relaunch original.
The additional paused/resumed originals could not be retrieved for personal
viewing. Those intermediate states are supported by the real native actions,
enabled controls, persisted ledgers and OS observations; accessibility output
is not represented as a visual inspection.
The latter is 51,788 bytes, SHA-256
`5224ade9039eb7c281862894d1f3175f1e4fa5ea1064ec11f4e277a68458172a`,
captured at `2026-12-09T22:46:44.2433091Z`. The active frame's exact
[provenance](../../screenshots/README.md#windows-active-sharing-session)
retains the visible **QA loopback** label. No edited ledger or synthetic status
was used to create either state.

All **10 new-run files** and all **641 earlier fixture files** retained their
paths, sizes, SHA-256 and modification times through controls, relaunch and
cleanup. All eight fixture inputs and both peer payloads remained exact.
The before/after control-inventory hashes are
`9e4ab62ae3b464ff25bfbeffb14550765d3109ac22fb1cf85897942303b4cf47`
and `0dc11292b4e4fbd18c64bbd156194cdc87a770bc895b913b4712648b31a6451f`.
The stopped-intent and reopened-state receipts are
`9b6c201c6edd372b1b8f373fb9fcfc834044a0123cf99a72c572ad0095954c28`
and `0853459836fb68ab8109096088be0d6cb86758e8e0fc8c9acf1187f5636afdd0`.
One intermediate inventory encountered the legitimately locked sharing lock
file; it was not treated as a hash result. Final inventories were taken after
the owned processes exited.

The helper shut down normally through its stop file. It reported **32,768
seeder upload bytes** and unchanged copied payload. Application sharing
confirmed bytes remained **zero** throughout; these are different counters.
No application upload throughput, rate-limit enforcement, ratio-stop behavior
or public-swarm availability is claimed.

The final `2026-12-09T22:49:20.9788148Z` cleanup verified all **23 owned process
identities exited**, all **19 temporary tasks removed**, no wrappers and no
owned TCP/UDP endpoints. The ordinary foreground was restored. This completes
the bounded Windows S10 session-control walkthrough; Intel Mac retains its
separate build, runtime and preservation requirements.
The raw remote summary is 14,331 bytes, SHA-256
`4114c0aa1de0103bca11ae462e2b8341640343fefa6b17ba6dac21a435db6f2b`.
Its explicitly formatted local projection has SHA-256
`b201f16cc98ba6ed6fd8d69ba14b51acf12e4c3c61cd667d8e7fa5437a09c539`;
that projection is not assigned the raw receipt's hash.

### Intel Mac corrected-fixture build admission

The same base and complete v2 patch were built on Intel macOS with Rust
1.100.1 and SDK 15.5 in a new owned target. Available disk space made a second
full cache copy unsuitable. The preparation used successful APFS `clonefile`
calls for 112,509 files / 55,234,839,839 logical bytes, with distinct inodes and
one link per cloned regular file. There was no full-copy fallback or shared
hardlink write. The accepted original cache metadata stayed exact.

Formatting passed. The locked/offline, two-job optimized workspace/binary/seeder
build exited zero after 504.513 seconds, finishing at
`2026-12-09T22:54:32.282416Z`. All 232 prepared source files matched the exact
manifest before and after compilation. The accepted source's 231 original
files, five protected executables and the two ordinary app process identities
remained unchanged. No GUI or seeder ran during the build. Independent cleanup
at `22:56:07.832100Z` found no owned build process, compiler or open handle on
the new artifacts.

| Corrected Intel Mac artifact | Bytes | SHA-256 |
| --- | ---: | --- |
| Desktop | 57,247,416 | `a0ecc83273aa370fc6d4e9ef0e272c30d5b9ecf4eb3a13ec527511586796f7ea` |
| CLI | 22,419,224 | `18d0a404c484e95af0611c522a4cbea359e0d42590c59a77c033645aab19485c` |
| Bounded seeder | 15,137,176 | `c7905cd981fdebae91f77cfda49443e2b783c67de279b008e5c53001151c5d01` |

All three are Mach-O x86_64 executables; the GUI retains the QA loopback marker.
The build receipt SHA-256 is
`8b659160523f04104c1addd33a7539f06c41a5bca91ea97174419d079c5da695`.
Artifact admission is separate from the native runtime and endpoint checks.

### Intel Mac runtime hold

After the completed unchanged-build observations, a native test action was
explicitly canceled before returning a result. Its exclusive action log and
no-apply receipt were absent. Readback found the same expanded Download-only
review and an empty proposed torrent destination. No canceled action was
silently replayed. Further Mac input, app close/launch, v2 sharing runtime and
receiver initialization were held pending the user's reply, as recorded in the
[owning issue](https://github.com/zevarix/retro-fetcher/issues/211#issuecomment-7569003722).

The `2026-12-09T23:14:09.293707Z` read-only preservation check found the ordinary
Fetcher and Retro Distro processes and the idle QA process with unchanged start
identities and executable paths. All **3,839 ordinary config files** remained
present; **3,838 hashes** were unchanged. One existing active sharing ledger
advanced only its contribution counters, including **524,288 additional
confirmed payload bytes**; approved scope, member indices, limits and active
intent remained unchanged. This is ongoing ordinary-session activity, not QA
upload or a claim that every ordinary ledger byte stayed frozen. The corrected
v2 GUI/seeder had not launched, and the intended receiver root did not exist.
The hold receipt SHA-256 is
`afcdce9c3cae0dfe474ba2ada559ca367843ed8f3e503af00525ff2fa31a5811`.
The idle QA app's normal close and final preservation check remain pending.

## Preservation, cleanup and limits

The unchanged Windows QA app closed at `2026-12-09T21:57:38.5165506Z` and
foreground returned to the original ChatGPT window. The close helper's later
receipt-writing step encountered a null window because the app had exited;
the accepted close/action record and independent process readback establish
the outcome, and the close was not repeated. At `22:02:01.7284861Z`, all
53 recorded process identities were exited, no matching wrappers remained,
and all 51 owned temporary tasks had been removed. Reopening, Handoff and
closing left the resulting **641-file inventory unchanged** in paths, bytes,
hashes and modification times. Both unchanged executable hashes still matched.
The separate labelled torrent fixture has its own runtime and cleanup record.
The private cleanup receipt SHA-256 is
`43b73e600396bd383ab6133a3123126e59dc2aac1469249eb08ef0dcd6f28a6c`;
the completed restart summary is
`3281279b876f7137335f8fb24ef1ce33a22f0bce618e73b0238b986323fa878d`.

The initial Mac retained-evidence phase was read-only. Its historical #222 ordinary-preview exit
remains an unattributed process-continuity **FAIL**; the old QA close operation's
nonzero return was reconciled with normal OS termination/process absence rather
than retried. Those historical limits are not erased by reusing the bounded
recovery and Storage proof and did not recur during this read-only review.

No public package, public-peer torrent availability, whole collection success,
receiving Retro Distro import, or unmeasured upload is established by this work.
The inventory and final PR must keep the remaining platform/fixture observations
explicit. #211 stays open until its complete acceptance is satisfied.

## Website qualification before integration

The six new original images and eight revised maintained guides were built at
PR head `e91c61504c457d3ffcfb07b9b34c25bb0b57be8e`, tree
`73c157573e14db7fec93f20812a61ebbd19c86ad`, using Node 24.22.3 and the locked
dependencies. The build passed with **22 pages**, Pagefind search and
**1,332 local link/asset/HTML-anchor checks**, including color-scheme declarations.

Headless Chrome 153.0.8010.36 exercised all eight changed routes at
**1363 × 936 desktop** and **390 × 844 mobile/touch emulation**, in both site
themes: 32 route checks and 48 retained viewport captures. All six new assets
loaded with matching original byte hashes and working full-size links.
Actual sidebar/mobile navigation and current-query searches for **Review
incomplete discard** and **Stop sharing** reached the intended guide sections
in each width/theme combination. No document overflow or runtime JavaScript
error was observed, and the owned browser closed. These are emulated phone
checks, not physical-phone or mobile Safari observations.

The maintainer personally inspected the desktop Light partial-restart text,
Storage images and companion review, and phone Dark partial-restart text,
Storage review, sharing choice and current-query search originals. Full-size
access remains available for dense native details; the captions and procedures
remain readable at phone width. Final exact-head review, any later asset
supplement, deployment and live publication checks are recorded on
[PR #241](https://github.com/zevarix/retro-fetcher/pull/241).
