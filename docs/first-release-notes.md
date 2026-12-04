# Retro Fetcher first release candidate

Retro Fetcher is a desktop and command-line app for finding and verifying
missing files against a DAT or Retro Distro FixDAT. Open a catalog, review
candidate sources and exact file selections, and save the plan before running
it. The same plan can be reviewed on another installation with its own source
settings and workspace.

## Download and verification

- Search public Internet Archive items, selected GitHub releases, and supported
  EdgeEmu ZIP listings. Use local Custom HTTPS manifests to describe exact
  files and approve the hosts that can serve them.
- Review v1 BitTorrent file selections, including MiNERVA catalog candidates.
  Choose the exact file before transfer. An unreachable peer leaves the
  selection available to retry.
- Stop a running transfer and reopen the same plan and workspace to resume.
  Review affected rows when a source or checkpoint changes.
- Verify standalone files and supported ZIP or 7z members against the DAT.
  Review failures separately from the files ready to import into Retro Distro.

## Desktop torrent sharing

The desktop shares approved pieces after downloads pass verification. Choose
**Download only** before starting a job to keep its files out of sharing.
**Activity** reports confirmed uploads and has Pause, Resume, and Stop sharing
controls. Optional upload rate and stop ratio limits live in **Settings →
Torrent sharing**.

## Install and try a sample

Verify the archive checksum and extract to a fresh folder. The included
`VERSION.json` records the exact build revision, binary checksums, and Linux
glibc requirements when applicable. Use the
[installation guide](install.md) for platform prerequisites and the
[verified download walkthrough](../README.md#try-a-verified-download) for a
small authorized sample.

The [source catalog](source-catalog.md) describes qualified routes and provider
limits. [Package and clean-machine results](https://github.com/zevarix/retro-fetcher/issues/18)
track candidate revisions, checksums, and the remaining release checks.
