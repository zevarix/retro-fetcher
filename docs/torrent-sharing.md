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
groups. Compare **Transfer estimate** and **Verified output** before approval.
Companions supply boundary bytes; only verified DAT targets are published as
qualified components.

> **Screenshot placeholder — torrent review:** Show a synthetic reviewed
> multi-file torrent with selected targets, companion requirements, and
> separate transfer/output estimates in the accepted native view.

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

The desktop's download review offers sharing of eligible verified torrent
files after verification. Sharing is the default reviewed option; choose
**Download only** to exclude the new run. Review the exact scope and make
that choice before starting. A piece can be shared when its required bytes
are covered by approved verified files.

Sharing consumes upload bandwidth and can continue after the selected
download finishes. Activity's Sharing tab has separate Pause, Resume, and
Stop sharing controls. Stopping a download does not stop every sharing job.
Persisted sharing state and confirmed upload totals can be retained when the
app reopens.

The CLI downloads with payload upload disabled. Peer communication is still
necessary for BitTorrent transfers; Download only is not an anonymity feature.

## Choose sharing limits

Open **Settings → Torrent Sharing** for the local sharing limits:

| Setting | Default | Meaning |
| --- | --- | --- |
| Maximum upload rate (KiB/s) | Off | A positive whole number caps the configured upload rate. |
| Automatically stop at ratio | Off | A positive ratio with up to three decimal places stops sharing at the configured upload-to-verified-size target. |

Leave either field blank to disable that limit. A ratio of 1.000 represents
an upload target equal to the verified download size; 0.500 represents half.
Treat ratios and rates as sharing controls, not a guarantee about every network
packet or the amount already uploaded. Inspect the reported confirmed upload
totals and status.

![Windows Torrent Sharing settings with unlimited upload rate, stop ratio 1.200, and a Preferences saved confirmation.](screenshots/settings-sharing-limits.png)

Windows, dark theme, development build `424c287`: the example has an unlimited
upload rate and a saved stop ratio of 1.200. This screen confirms the preference
values; inspect Activity's Sharing tab for the actual session and upload totals.
[View full-size screenshot](screenshots/settings-sharing-limits.png) ·
[Capture provenance](screenshots/README.md#windows-settings)

Only share content you have permission to distribute. Peer-to-peer transfers
expose network participation to other peers; see
[Privacy and responsible use](responsible-use.md).

Implementation references: [sharing service](../src/torrent/sharing_service.rs),
[sharing settings](../gui/src/window/sources/sharing.rs), and
[torrent review](../gui/src/window/torrent_review.rs).

