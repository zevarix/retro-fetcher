# Privacy and responsible use

Retro Fetcher is a tool for discovering, reviewing and verifying files.
A catalog describes expected content; it does not grant a license to obtain,
copy or distribute that content. Use the app with your own authorized dumps,
open-source software, homebrew, public-domain material, or other content you
have permission to obtain. Check the applicable rights and source terms
before downloading or sharing.

## What stays local and what travels

| Surface | Information to consider |
| --- | --- |
| Portable plan | Catalog identities and names, expected files and digests, approved source locators, skips and review evidence. Inspect before sharing. |
| Local preferences | Provider enablement and order, scopes, manifest configuration and sharing settings. These are not transferred by importing a plan. |
| Run workspace | Local approval, partial transfers, results, verified output and recovery state. Keep the complete workspace to resume. |
| Catalog mirror | Receives requests for catalog metadata. |
| File providers | Receive the requests required for listing, candidate discovery and approved transfers. |
| BitTorrent | Peers and DHT participate in metadata and piece transfers; they can observe network participation. |

The local path to an HTTPS manifest, the approved hosts and the asset's actual
URL belong to local configuration. A portable manifest-based source identity
does not give another installation that configuration. Other source locators
can include public item identifiers, asset names, and torrent identity. Plan
metadata can reveal what a collection contains or lacks.

This describes the application's documented data and network boundaries, not
a formal privacy audit or a promise about every external service's logging.
External providers have their own policies and availability constraints.

## Review before uploading

The desktop offers reviewed torrent sharing after verification, with a
Download only choice for a new run. Use the independent Sharing controls for
existing jobs. Disable peer-transfer sources when you do not want the app to
contact peers. Download only disables that run's sharing; it does not prevent
the peer communication needed to obtain a selected torrent.

Only share files you have permission to distribute. Configured upload rate or
ratio limits regulate sharing behavior; they do not establish permission or
anonymity. See [Torrents and sharing](torrent-sharing.md).

## Share only the evidence needed for support

Before posting a plan, result CSV, screenshot or error report, check the
catalog names, filenames, local paths, provider URLs and any other private
information. Prefer a small redistributable or synthetic input that reproduces
the problem. Do not post credentials or private access material.

Follow the [reporting checklist](troubleshooting.md#report-a-problem) for a
reproducible defect. Report security vulnerabilities privately using the
[security policy](../SECURITY.md), not a public issue.

For a low-risk first trial, follow the
[small authorized download walkthrough](getting-started.md).
