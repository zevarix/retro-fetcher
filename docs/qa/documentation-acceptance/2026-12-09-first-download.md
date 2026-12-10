# First-download documentation walkthrough — December 9, 2026

Owner: [#211](https://github.com/zevarix/retro-fetcher/issues/211).
Capture briefs: S01–S03 in the [acceptance inventory](README.md).

## Candidate and scope

The guide baseline is `455e1c1b574212e0b8e4acf9436b209a4c71ade6`.
The native and CLI candidates use source
`2b44a78efb5e1cb15e4b6493d2c3ec4abad2d6fc`, tree
`bc14b6adeb80c9cc307124e45df2999a989f35a8`, qualified under
[#222](https://github.com/zevarix/retro-fetcher/pull/222).
Their application inputs match the guide baseline: the `src`, `gui`,
`tests` and `third_party` trees and the root `Cargo.toml` and `Cargo.lock` were
compared by Git object identity. The retained build labels are unchanged.
No application source or transport fixture was changed for this walkthrough.

| Platform | OS / architecture | Desktop executable SHA-256 | CLI executable SHA-256 |
| --- | --- | --- | --- |
| Windows | Windows 11 Pro, 10.0.26300, x64 | `a29dcebfb2856c2a7e85be242a486348a2083dd71435f93cd55c8b8e270a9a97` | `4adb332b083cf9944035832cc134a82c07fb598d2834cd0e6e5bb0d9cd952995` |
| Intel Mac | macOS 15.8.3, 24H241, x86_64 | `b5fd525beb894771817c8f879437866f4d894c00dc2cfb40b8f85a14b99c79ca` | `83771588c1ffb6a2b91969a97517c9d8c192074e009de1678ede981f4dbbf126` |

The Mac desktop candidate is a separately bundled, locally ad-hoc-signed QA
application; strict code-signature verification passed before launch.
This is a walkthrough of identified retained candidates, not a new package
installation, notarization, release or Apple Silicon qualification.

## Public sample and isolation

The input uses the DAT metadata and source configuration in
[Your first verified download](../../getting-started.md) at the guide baseline
above. A [later continuation](2026-12-09-final-walkthroughs.md) adds a header
version to the authored sample for Retro Distro import; this report and its
images retain the original input and approval identities below.
The [upstream v1.0 release](https://github.com/mattcurrie/dmg-acid2/releases/tag/v1.0)
contains `dmg-acid2.gb`, 32,768 bytes, under the upstream
[MIT license](https://github.com/mattcurrie/dmg-acid2/blob/v1.0/LICENSE).

| Identity | SHA-256 |
| --- | --- |
| Mac desktop and both CLI DATs, 288 bytes with final LF | `8a8c6e985fe924edd2c5d791e106bf113686e5968f96500a9d513d66ec094345` |
| Windows desktop DAT, 287 bytes without final LF | `0884ec1d434a0582fe7bea729801dfcdeb0f12ab8db694813f0798f6c812ad9a` |
| CLI source settings, 276 bytes | `78385a36ce20021e49b09dd07e04cb3f8c0173d9d9a40569facf496d8c021cb0` |
| Expected and observed sample, 32,768 bytes | `464e14b7d42e7feea0b7ede42be7071dc88913f75b9ffa444299424b63d1dff1` |

The Windows desktop DAT differs only by its absent terminal newline. Appending
one LF reproduces the other DAT's exact digest. Its XML metadata, selected
release and expected payload are identical; its catalog and desktop batch
fingerprints correctly remain distinct. The original input was preserved.

Each desktop and CLI run starts with its own empty output destination. Desktop
preferences, theme and sharing state use a new task-owned directory. All visible
capture paths identify neutral sample locations. No personal collection, account
credential, torrent peer, local transport override or preseeded download was used.

## Native walkthrough

**Passed for this bounded sample on Windows and Intel macOS.** Each run started
the real candidate with isolated preferences, configured the public source
through Settings, discovered the DAT through ordinary Plan navigation, reviewed
the exact candidate, approved a checked destination and downloaded the sample.
Neither desktop used a prepared CLI plan or copied payload bytes.

| Check | Windows | Intel macOS |
| --- | --- | --- |
| Source setup | GitHub enabled, other discovery routes and BitTorrent disabled; Add release and Save preferences used. | Same ordinary setup from fresh preferences. |
| Saved state | A later owned QA launch reloaded the saved GitHub scope. | QA closed and reopened; saved scope visually confirmed and preference hash unchanged. |
| DAT entry | Typed the documented DAT path and used Open DAT. | Native DAT chooser Cancel, then selection with exact child/path readback. |
| Candidate review | Selected the row with a guarded native pointer click, then opened ROM details. | Selected the row and opened ROM details through native actions. |
| Approval | Typed the neutral destination and used Check folder before the fresh transfer. A later review separately exercised folder chooser Cancel and successful selection without another download. | Native folder chooser Cancel preserved the empty draft; selection and Check folder then made Start download ready. |
| Fresh transfer | 32,768 bytes downloaded, one verified component and all other outcome counts zero. | Same observed outcome, confirmed in the result ledger. |
| Current Handoff | View Handoff and a separate Recheck returned 1 verified / 0 remaining. | Same current-file result, independently checked against both output copies. |
| Normal layout | 1280 × 800 logical client, light theme; review, approval, Activity and Handoff inspected. | Same client size and four states, light theme. |
| Compact layout | 1000 × 680 logical client; dark ROM details and approval inspected, including scrolling to the exact source. | 1000 × 680 point client; light ROM details and approval inspected, including scrolling. |

The visible output and namespaced Handoff copy matched the expected payload
SHA-256 on each platform. The owned QA processes were closed after the checks,
with ordinary Fetcher process identities preserved; the Mac's running Retro
Distro process was also preserved. This is process-identity preservation, not a
comprehensive inspection of unrelated collections or in-memory drafts.

Windows used exact-process UI Automation, guarded native input where required,
and original window-only PrintWindow captures. Accessibility navigation itself
activated the test window, so the executor did not claim background-only
operation. Mac used the existing exact-process native accessibility/picker
helpers and OS captures bound to the owned window. Foreground and input guards
were retained, and uncertain tool/close results were reconciled before retry.

The sample finished before a transient transfer screenshot could be observed.
The result ledger, displayed received-byte count and independent file hashes
establish the fresh download; there is no measured throughput claim. Compact
Activity/Handoff, dark Mac views, Windows DAT-chooser navigation, and Handoff's
clipboard/open-folder actions were not exercised in this bounded walkthrough.
Their additional guide scenarios remain outside this completed sample flow.

## CLI walkthrough

The documented PowerShell flow ran on Windows. The POSIX shell flow ran on Intel
macOS. On each platform, the identified CLI executed `discover`, `preview`,
`download`, `workspace-status` and `handoff`; every command exited zero.
The plan was inspected before its exact digest was approved.

Both discovery results selected GitHub release ID `25637964`, asset ID
`19942984`, from `mattcurrie/dmg-acid2@v1.0`. Each review contained one selected
component, no skipped or unresolved components, a 32,768-byte transfer estimate
and a separate 32,768-byte output estimate. Listing evidence remained a filename
and size match until the bytes were checked.

Both new workspaces received 32,768 bytes through an actual network transfer.
Workspace status recorded one verified file; the separate current-file Handoff
check returned **1 verified, 0 remaining**. Independent filesystem hashing
matched the expected sample SHA-256. The generated plans and result contents
were byte-identical between Windows and macOS, despite different generated
result filenames and native path separators.

| Retained content | Bytes | SHA-256, same on both platforms |
| --- | --- | --- |
| Reviewed plan | 1,116 | `1ed430c778733170cb1abafadc8b379542f9488dc7b93dadbd2f62167e525cd0` |
| Result JSONL | 412 | `00346f604acf3a5e82b9e94b47c5f5ebb6e372e4cae2cedbd7d2bfed1e6a4918` |
| Result CSV | 403 | `58a482b3c31f791c0df057f3c6cd1137faf577d3bd739faf115433e3b2694ba8` |

The Windows CLI result completed at `2026-12-09T16:34:35.8851082Z`; the Mac result
completed at `2026-12-09T16:40:04.226122Z`. The private execution receipts retain
commands, output, file inventory and artifact identities. The CLI workspace
retains its original reviewed-plan digest and verified folder; its portable
plan remains outside the workspace as the guide instructs.

## Documentation corrections

The walkthrough source audit identified three steps to make explicit:

- Open **Settings → Sources**, enter the GitHub scope and choose **Add release**
  before saving.
- Select the sample row and open **ROM details** to inspect its exact repository
  and release; the review table itself has no source column.
- Choose **Check folder**, then **Start download** once validation succeeds.

The native runs confirmed these labels and operations. The guide now includes
four original Intel Mac images, with descriptive alt text and full-size links,
covering ROM details, approval, verified Activity and current Handoff. Original
and published hashes match; [capture provenance](../../screenshots/README.md)
records their source, timestamps, scale and visible state.

## Website checks and limits

The existing homepage, Sources, Torrent Sharing and Troubleshooting pages were
inspected at **390 × 844**, 1×, in light and dark site themes using an isolated
Playwright 1.63.0 / Chromium 153.0.8010.12 mobile/touch context. All eight
page/theme states had a 390-pixel document width, no horizontal overflow and
correctly loaded images. Thirteen actual frames, including the homepage top,
mobile menu and search, were visually inspected.

The four full-size image links were actually opened and matched their published
PNG hashes. Mobile navigation to Torrent Sharing worked. Searching for
`reopened` returned 11 results, and selecting **Continue a selected transfer**
opened the corresponding Troubleshooting section. Dense native screenshot text
is small at phone width; explanatory captions and full-size links stay readable.
This is Chromium viewport emulation, not physical-phone or Safari acceptance.

The retained phone report SHA-256 is
`80f093296ecbfdde1d39f8940191af63b008f98484c8cbfcea0d5048bd7b39bf`.
The publishing PR records the exact new site build and deployment, together with
the new Getting Started page's desktop/phone and both-theme checks. The headless
browser uses its own context and was closed after the checks.

This bounded sample does not qualify other providers, torrents, large
collections, failure/recovery, Storage removal, another catalog's completeness
or an import into Retro Distro. Those scenarios remain in the acceptance
inventory and [#167](https://github.com/zevarix/retro-fetcher/issues/167).
Public packages and release website work remain under
[#216](https://github.com/zevarix/retro-fetcher/issues/216).
