# Retro Fetcher first release candidate

These development-candidate notes describe the workflow in source revision
[`aed227f`](https://github.com/zevarix/retro-fetcher/tree/aed227f47dc276f678b7b6252c632b7486dbdf82).
Use a candidate's `VERSION.json` and qualification record to identify its exact
build, available packages, and tested platforms.

Retro Fetcher is a desktop and command-line app for finding and verifying
missing files against a DAT or Retro Distro FixDAT. Open a catalog, review
candidate sources and exact file selections, then approve the download into a
new destination. **Export plan** is optional in the desktop. A saved portable
plan can be reviewed on another installation with its own source settings and
workspace; the CLI approves a saved plan by its SHA-256.

## Download and verification

- Search public Internet Archive items, selected GitHub releases, and supported
  EdgeEmu ZIP listings. Use local Custom HTTPS manifests to describe exact
  files and approve the hosts that can serve them.
- Review v1 BitTorrent file selections, including MiNERVA catalog candidates.
  Choose the exact file before transfer. An unreachable peer leaves the
  selection available to retry.
- Stop a running transfer and reopen the same plan and workspace to resume.
  Review affected rows when a source or checkpoint changes.
- Review several catalogs together while retaining each catalog's identity.
  Retry selected transfers within the saved run, or prepare a new draft for
  components that still need sources. See [catalog batches](catalog-batches.md).
- Verify standalone files and supported ZIP or 7z members against the DAT.
  Review failures separately from the files ready to import into Retro Distro.

## Desktop torrent sharing

The desktop shares approved pieces after downloads pass verification. Choose
**Download only** before starting a job to keep its files out of sharing.
**Activity** reports confirmed uploads and has Pause, Resume, and Stop sharing
controls. Optional upload rate and stop ratio limits are part of the local
torrent-sharing settings. Download Stop and sharing Stop have separate scopes.

## Desktop redesign

The [approved layout design](design/2026-12-08-layout-alternatives/DESIGN.md)
describes the planned organization of Plan, Activity, Settings, and Browse.
Use that document for design intent and the candidate's native qualification
record for implemented behavior. Updated screenshots will follow the completed
redesign and identify the build and platform shown.

## Install and try a sample

Verify the archive checksum and extract to a fresh folder. The included
`VERSION.json` records the exact build revision, binary checksums, and Linux
glibc requirements when applicable. Use the
[installation guide](install.md) for platform prerequisites and the
[verified download walkthrough](getting-started.md) for a
small authorized sample.

The [source settings guide](sources.md) explains supported adapters and local
configuration. The historical [source qualification record](source-catalog.md)
describes qualified routes and provider limits.
[Package and clean-machine results](https://github.com/zevarix/retro-fetcher/issues/18)
track candidate revisions, checksums, and the remaining release checks.
