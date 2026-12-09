# Frequently asked questions

## Do I need Retro Distro?

No. Retro Fetcher is a standalone desktop and command-line app. It can open
a DAT or FixDAT, review candidate files and verify an approved download.
Retro Distro is the separate collection organization, archive and import tool.
See [Handoff](retro-distro-handoff.md) when you use both.

## Does a DAT include game files?

No. It describes expected components and may include their names, sizes and
hashes. Browse imports metadata, not game payloads.
[Understand DATs and FixDATs](understanding-dats.md) before choosing a catalog.

## Do I need to export a plan before downloading?

No for the desktop. A portable JSON export is optional; the actual approved
run retains its definition in the workspace. A CLI run reviews and approves a
saved plan by the exact file's digest. See [Catalog batches](catalog-batches.md).

## Do I have to resolve the whole catalog first?

No. You can review and approve a useful subset. Unresolved and skipped
components remain distinct from completed transfers. Review and import the
qualified subset if you want to continue collecting later.

## Why did discovery find a candidate but downloading fail?

Discovery describes available listing evidence. The source may have changed,
required peer data may be unavailable, or acquired bytes may not match the DAT.
Inspect the exact failure in [Activity](activity.md) and follow the appropriate
[recovery guide](troubleshooting.md).

## Can I use a region filter to get only USA entries?

Yes, when the catalog contains recognized USA set-name tags. Check the
effective region scope and the reviewed selected and skipped counts. World and
untagged sets do not automatically belong to a USA selection. See
[region semantics](understanding-dats.md#regions-narrow-the-plan).

## Can I stop and continue later?

Keep the saved approved definition and complete workspace. Reopen the
original destination, choose the intended saved run if several share it, and
review eligible resume or retry actions. Creating a changed source selection
is separate work. See
[Stop, inspect and retry](catalog-batches.md#stop-inspect-and-retry).

## Does the app upload torrent data?

The desktop can share approved verified torrent data after download, with
Download only available during review. Existing sharing jobs have separate
controls. The CLI disables payload upload for downloads.
[Torrent sharing](torrent-sharing.md) explains limits and network participation.

## Can I delete the transfer cache?

Use the Storage inspection and removal review. Some cache is needed for resume
or sharing. Incomplete discard can lose progress. Do not remove an entire
workspace to clean up transfer-cache files. See
[Inspect storage](troubleshooting.md#inspect-storage-before-removing-cache).

## Are all providers and formats supported?

No. The supported source routes and local configuration are listed in
[Configure sources](sources.md). Unsupported or deferred catalog entries do
not imply current discovery or download support. The
[CLI guide](cli.md) describes supported formats and constraints.

## Where can I get a build?

Retro Fetcher is still in development. Candidate packages and tested platforms
are recorded with their qualification evidence, rather than promised for
every platform. Check [GitHub Releases](https://github.com/zevarix/retro-fetcher/releases)
for published artifacts and read the [installation guide](install.md).
If no appropriate published package exists, follow the source-build
instructions in [Contributing](../CONTRIBUTING.md).

## Where can I ask for help?

Use [GitHub Discussions](https://github.com/zevarix/retro-fetcher/discussions)
for questions and the [bug-report checklist](troubleshooting.md#report-a-problem)
for reproducible defects. See [Privacy and responsible use](responsible-use.md)
before sharing logs or collection metadata.
