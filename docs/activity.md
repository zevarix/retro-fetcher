# Understand download activity

Activity explains what an approved run is doing and what happened to each
catalog component. A completed transfer, a recorded outcome, and a currently
verified Handoff are related but different results.

Batch activity has **Components**, **Diagnostics**, and **Torrent sharing** tabs.
These responsibilities are independent of the exact size and arrangement of
the native window.

## Read progress in the right units

| Measure | Meaning |
| --- | --- |
| Catalog outcomes | All components in the reviewed definition, including those unresolved, skipped, or needing review. |
| Transfer progress | Progress of the selected eligible work, not the full catalog. |
| Network payload received | Actual observed received bytes; identical shared transfers are not separate network downloads for every component. |
| Verification | The app checks acquired bytes against the expected component metadata. |
| Handoff | Rechecks currently present DAT-qualified files and reports the remaining components. |

Imagine an approved catalog contains ten components: six with selected
sources, three unresolved and one skipped. When all six selected components
verify, the selected transfer work can be finished while four catalog
components remain outside its verified result. Do not interpret the unresolved
or skipped entries as successfully downloaded files.

## Components

Use the component table to find the catalog and file you want to inspect.
Open Details for its source, result, and recovery information. A physical
transfer can supply more than one component; each component still needs its
own verification.

Reopening a saved batch displays recorded transfer outcomes rather than
automatically rehashing all existing files. Choose **View Handoff** to
check the current files against the catalogs. **Check folder** in Plan
checks the existing destination content independently.

Read the current phase before deciding that a job has stalled. Torrent
metadata lookup, checking, waiting for peers, receiving bytes, and verifying
components are distinct. A rate can be unknown or stale rather than a measured
zero. A byte total cannot establish a successful verification by itself.

[![Native Activity Components view of a stopped two-catalog run with two selected files finished, one verified, one failed, one unresolved, the selected failed component's Details panel and retry controls.](screenshots/activity-components.png)](screenshots/activity-components.png)

*Intel macOS, dark theme. In this controlled example both selected transfers
have reached a recorded outcome, but only one component is verified. The
unresolved component was outside transfer scope. Select a row and open
**Details**; scroll the table or details panel for more information.*

## Diagnostics

Inspect the recorded failure and available transfer evidence. Diagnostics can
group failures from the same shared torrent; when available, the details
include phase, elapsed or idle time, peers/seeders, network bytes and selected
member evidence. A stored result without a transfer snapshot cannot reconstruct
its old peer or traffic history.

[![Native Activity Diagnostics tab showing a stopped run and one Custom HTTPS transfer timeout, with a notice that the receipt contains no shared-transfer snapshot.](screenshots/activity-diagnostics.png)](screenshots/activity-diagnostics.png)

*The same controlled run, cropped to its diagnostics and outcome summary so
local paths are not shown. The receipt records a timeout, not a peer-history
measurement. Return to **Components** for the recorded source and result,
then review an eligible retry if appropriate.*

Use [torrent waits](torrent-sharing.md#why-a-torrent-can-wait) to distinguish
metadata and peer problems from verification failures.

## Stop, retry, or prepare new work

- Stop interrupts the active operation. Keep the existing destination and
  hidden workspace so eligible transfers can be resumed or retried.
- Check which components the retry includes. If a partial download must start
  again, select its row in **Components** and choose **Review partial restart…**
  beside **Details**. [Check what will be discarded](troubleshooting.md#when-a-partial-transfer-must-start-again)
  before confirming. A bulk retry skips these rows.
- Components that never had a selected source need a new draft through
  Prepare remaining sources, not a retry of a nonexistent transfer.
- Changing a selected source requires a new review. The new run can use the
  same destination when its output paths are compatible; its approval and
  recovery state remain separate.
- Keep already verified files and use Handoff to qualify the current subset.

Follow [Troubleshooting and recovery](troubleshooting.md) for the exact saved-run
workflow and [Catalog batches](catalog-batches.md#stop-inspect-and-retry)
for multi-catalog identity and row numbering.

## Sharing is a separate operation

Sharing reports the session's approved torrent uploads, not just the selected
catalog or most recent download. Download Stop does not stop existing sharing
jobs. Open **Torrent sharing** to check each job and use its own controls.
See [Torrent sharing](torrent-sharing.md).

Implementation references: [Activity view](../gui/src/window/activity_view.rs),
[transfer observation](../gui/src/window/torrent_activity.rs), and
[recovery](../src/download/recovery.rs). Integrated native documentation
acceptance remains part of
[#211](https://github.com/zevarix/retro-fetcher/issues/211).
