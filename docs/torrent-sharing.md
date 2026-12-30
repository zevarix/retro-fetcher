# Torrents, peers, and sharing

Retro Fetcher includes a BitTorrent v1 transfer engine. A catalog listing can
identify a candidate without proving that peers have its bytes. The app
reviews exact torrent members, obtains the selected data, and independently
checks the expected DAT components.

## Discovery, metadata, and transfer

A magnet identifies a torrent. The engine uses the distributed hash table
(DHT) to find peers and obtain torrent metadata. Metadata identifies the
torrent's files, paths, and sizes. A peer is another participating client;
a seeder is a peer with the complete torrent.

The supported route is BitTorrent v1 with DHT. Tracker-only and v2-only
torrents are outside the current route. See
[Configure sources](sources.md#choose-a-supported-route) for local enablement
and the [CLI torrent workflow](cli.md#review-a-bittorrent-file) for command-line
usage.

BitTorrent verifies pieces of a torrent. A piece can span the end of one file
and the start of another. When approved targets require neighboring bytes,
Retro Fetcher reviews companion membership separately. Companion fragments
can remain in the transfer cache; they do not become verified DAT output
merely because they supplied bytes needed by a selected file.

In Plan, choose **Torrent files** to inspect this review independently of
**ROM review**. Use **DAT targets** and **Companions** to inspect the two member
groups. Compare **Transfer estimate** and **Expected output after verification** before
approval. Both values are estimates at this stage.
Companions supply boundary bytes; only verified DAT targets are published as
qualified components.

When you use `plan-torrent`, Retro Fetcher checks the selected member and
the files that supply neighboring bytes in the same metadata lookup. A new
version 9 plan saves these identities and the byte range of the pieces needed
for each checked target. Reopening the plan restores the estimate. Targets
that share a piece in one torrent count that piece once. A short final piece
counts only its actual length. Peer retries and existing cached pieces can
change the number of bytes received.

In **Download**, **Before extraction** counts each distinct torrent member
once. For a compressed source this is the archive size. **Expected output after
verification** estimates the size after extraction. **Extra piece bytes** counts the
additional bytes needed to complete the selected pieces. A complete transfer
estimate already includes these bytes.

Automatic selections and older plans can have known member sizes without
the piece ranges needed to calculate overhead. In that case **Total unknown**
keeps the member subtotal visible. **Known staging** covers only transfers
with an estimate. It can overlap the member subtotal, so do not add the two.
An unknown source file size is reported separately from missing piece ranges.

Older plans remain readable. To check a
manual selection again, use `plan-torrent --plan` with its original row,
magnet and file index, and save to a new path. Review the new plan before
starting. **Expected output after verification** gives the requested DAT size before transfer.
The engine checks current metadata against the reviewed members before
downloading. Estimates grant no permission to publish or share files.

![Windows Plan Torrent files view showing one selected DAT target of 24 KiB, one companion, an unavailable transfer estimate and expected verified output of 24 KiB.](screenshots/torrent-targets.png)

Windows, light theme, development build `2b44a78`: **DAT targets** shows the
selected file from a controlled two-file torrent. This reopened plan retains
its reviewed members and expected output size; its transfer estimate is
unavailable. No download or verification is implied by this review.
[View full-size screenshot](screenshots/torrent-targets.png) ·
[Capture provenance](screenshots/README.md#windows-torrent-review-and-sharing-choice)

![Compact Windows Torrent files view with Companions selected, showing one 8 KiB companion and the explanation that only verified DAT targets are published.](screenshots/torrent-companions.png)

Windows, dark theme, development build `2b44a78`: **Companions** shows the
8 KiB file needed for the target's boundary piece. It supplies transfer bytes
without becoming another DAT-qualified output file. The expected output
therefore remains **24.0 KiB**.
[View full-size screenshot](screenshots/torrent-companions.png) ·
[Capture provenance](screenshots/README.md#windows-torrent-review-and-sharing-choice)

## Why a torrent can wait

| Observed state | What it can mean |
| --- | --- |
| Finding metadata | The engine has not yet resolved the complete file metadata. |
| Checking | Existing data is being inspected before it can be used. |
| Waiting for peers or pieces | Required data is not currently available from the observed peers. |
| Receiving payload | Network bytes are arriving; the expected DAT components are not necessarily verified yet. |
| Verifying | Local bytes are being checked against expected file metadata. |

The absence of a recent rate or a known ETA is not proof that a transfer
failed. Look at Activity's current phase, available peer observations and
reported reason. If a check or transfer fails, use the
[recovery guide](troubleshooting.md#continue-the-correct-work). Do not rewrite
an approved run's member selection to get around a missing piece.

## Understand desktop sharing before approving

Before starting a torrent download, review the exact files and decide whether
to share their verified data. Sharing is the desktop's default reviewed option.

1. In the download review, find **BitTorrent sharing** and inspect the eligible
   file paths and sizes. Choose **Review approved files** to expand a collapsed
   list.
2. Beside the start button, choose **Download only** to grant no new sharing
   approval for this run, or **Download and share** to approve the reviewed
   files. The choice stays visible as you scroll through the list.
3. Start the reviewed download. Peers can receive only whole pieces covered
   by approved, verified files.

Sharing consumes upload bandwidth and can continue after the download finishes.
The choice for a new run does not stop previously established sharing jobs.
Persisted session state and confirmed upload totals can be retained when the
app reopens.

The CLI downloads with payload upload disabled. BitTorrent still uses DHT
to find peers in **Download only** mode. Peers can see your network address.

![Compact Windows download review with Download only checked, Sharing Off, one reviewed target in the expanded file list, and Start download available.](screenshots/sharing-choice.png)

This earlier Windows build (`2b44a78`, dark theme) used a checkbox for
**Download only**. The expanded list shows the reviewed target before the
transfer starts. The companion is outside the sharing scope.
[View full-size screenshot](screenshots/sharing-choice.png) ·
[Capture provenance](screenshots/README.md#windows-torrent-review-and-sharing-choice)

## Control an existing sharing session

Open **Activity → Torrent sharing** and identify the job by its displayed files or
torrent identifier. After reopening, a **Stopped** job shows the first
file and the torrent ID when the saved torrent metadata matches the files
recorded at Stop. Use **Copy** beside either value to copy it in full.
If the name cannot be confirmed, use the torrent ID. Looking up a saved name
does not restart sharing or require you to reopen the download folder.
This tab covers the session's approved sharing jobs, independently of the
selected catalog or most recent download. Read its current state and confirmed
upload total before choosing an action.

| Control | Use it for | Expected result |
| --- | --- | --- |
| **Pause** | Temporarily suspend an actively sharing torrent. | The job reports **Paused** after the change is applied. |
| **Resume** | Continue a job when that action is available. | The service rechecks eligibility; inspect the resulting state or review reason. |
| **Stop sharing** | Stop that torrent's sharing job. | The job reports **Stopped** after the change is applied; this does not remove its downloaded files. |

Wait for **Applying sharing change…** to clear before judging the result.
**Sharing needs review**, **Sharing unavailable**, or **Stopped at ratio limit**
requires reading the reported reason or configured limit; a visible job is not
proof that bytes are currently being uploaded. Stopping the download uses a
different control and does not stop every sharing job.

![Compact Windows Activity Sharing tab after one verified target, showing an active sharing job with Pause and Stop sharing, zero confirmed bytes shared, and Handoff at one verified and zero remaining.](screenshots/sharing-session.png)

Windows, dark theme, **QA loopback** build `7200ef1`: a controlled local
transfer has verified the selected target and created its approved sharing
job. **Pause** and **Stop sharing** are available. The displayed total is
**0 bytes shared**; an active job does not mean another peer has requested
its eligible data. This capture uses an isolated transport fixture, identified
in the window title.
[View full-size screenshot](screenshots/sharing-session.png) ·
[Capture provenance](screenshots/README.md#windows-active-sharing-session)

## Choose sharing limits

Open **Settings → Torrent Sharing** to set limits. To pause or stop an
existing job, use **Activity → Torrent sharing**.

| Setting | Default | Meaning |
| --- | --- | --- |
| Maximum upload rate (KiB/s) | No rate limit | A positive whole number caps the configured upload rate. |
| Stop sharing at upload ratio | No ratio limit | A positive ratio with up to three decimal places stops sharing at the configured upload-to-verified-size target. |

A blank field leaves that limit uncapped. Choose **Save preferences** to apply changes.
Wait for **Preferences saved**. If saving fails, correct the reported problem
and choose **Save preferences** again. Use **Retry** if the app could not
load preferences. A saved ratio is displayed with three decimal places.
A ratio of 1.000 sets an upload target equal to the verified download size.
A ratio of 0.500 sets the target to half that size.

Check Activity for confirmed upload totals and status. Rate and ratio limits
do not guarantee an exact number of bytes sent over the network.

![Windows Torrent Sharing settings with unlimited upload rate, stop ratio 1.200, and a Preferences saved confirmation.](screenshots/settings-sharing-limits.png)

Windows, dark theme, development build `424c287`: the example has an unlimited
upload rate and a saved stop ratio of 1.200. This screen confirms the preference
values. Check **Activity → Torrent sharing** for the current session and upload totals.
[View full-size screenshot](screenshots/settings-sharing-limits.png) ·
[Capture provenance](screenshots/README.md#windows-settings)

Only share content you have permission to distribute. Peer-to-peer transfers
expose network participation to other peers; see
[Privacy and responsible use](responsible-use.md).

Implementation references: [sharing service](../src/torrent/sharing_service.rs),
[sharing settings](../gui/src/window/sources/sharing.rs), and
[torrent review](../gui/src/window/torrent_review.rs).

