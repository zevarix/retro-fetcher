# Command-line workflows

Use the CLI to inspect metadata, create portable plans, review exact selections,
and run them in a local workspace. For a small complete example, start with
[Your first verified download](getting-started.md).

## Command conventions

Examples use `retro-fetcher` for the installed executable. Use its full path if
it is not on `PATH`; in PowerShell a program in the current directory is invoked
as `./retro-fetcher.exe`. From a source checkout, replace `retro-fetcher` with
`cargo run --locked --`, run from the repository root, and give input paths
relative to that directory. See [Install](install.md) and [candidate builds](candidate-build.md).

Replace uppercase values such as `ITEM_ID`, `PLAN_SHA256`, and `MAGNET_URI` with
the reviewed values for your run. Use a new output filename for saved plans and
exports. Quote paths that contain spaces. Run `retro-fetcher --help` to check the
syntax supplied by your exact build; [cli.rs](../src/cli.rs) owns the dispatch
and command help.

Configure [local source preferences](sources.md) before using provider commands.
`discover --sources sources.json` supplies that search's settings only. Set
`RETRO_FETCHER_SOURCE_PREFERENCES` as described in the source guide when subsequent
review and download commands should use the same file.

## Create and inspect a plan

To preview a UTF-8 Logiqx DAT or Retro Distro FixDAT, save it as a portable plan, and reopen that plan, run:

```sh
retro-fetcher preview-dat collection.dat
retro-fetcher plan collection.dat plan.json
retro-fetcher preview plan.json
```

A plan records the input catalog fingerprint, expected files, and their metadata. Preview shows unresolved sources and entries that need review. Save each plan to a new filename. DAT and plan files can be up to 64 MiB and contain up to 500,000 set and component records in total.

## Find candidates

Fresh installs enable BitTorrent magnet links and the MiNERVA No-Intro, Redump, and TOSEC catalogs. Settings shows sources in search order from top to bottom.

For the Internet Archive examples below, enable **Internet Archive user-supplied items** in Settings and save preferences, or point `RETRO_FETCHER_SOURCE_PREFERENCES` at an enabled source settings file as shown below. Start with a full DAT or FixDAT and review the item listings before selecting a match.

```sh
retro-fetcher suggest --dat collection.dat
retro-fetcher discover --dat collection.dat --item ITEM_ID --save candidates.json
retro-fetcher preview candidates.json
```

`suggest` checks listings for up to six Internet Archive software items and samples up to 128 searchable DAT rows for coverage. For Sega Mega Drive / Genesis and Atari 2600, 5200, and 7800 DATs, up to three suggestions can come from the mapped system collection. The listing shows when the item still belongs to that collection. Use `suggest --dat collection.dat --item ITEM_ID` to review a known item directly. `--item` also accepts an Internet Archive item link such as `https://archive.org/details/ITEM_ID`. Repeat `--item` with `discover` to set a search order. `discover` checks every ROM row in its input, including only the missing rows when the input is a FixDAT.

For a reusable list, create a `sources.json` file with the providers and their scopes in priority order.

```json
{
  "schema_version": 1,
  "sources": [
    {
      "id": "internet_archive_items",
      "enabled": true,
      "scope": {
        "internet_archive_items": ["240p_Test_Suite_v1.07_by_Artemio_Ua_PD"]
      }
    },
    {
      "id": "github_releases",
      "enabled": true,
      "scope": {
        "github_releases": [{"repository": "mattcurrie/dmg-acid2", "tag": "v1.0"}]
      }
    }
  ]
}
```

```sh
retro-fetcher discover --dat collection.dat --sources sources.json
retro-fetcher discover --plan plan.json --sources sources.json --save candidates.json
retro-fetcher preview candidates.json
```

The CLI also reads the earlier Internet Archive settings format. For each component, discovery checks source scopes in priority order and stops at the first listing with a match or a tie that needs review. Saved plans retain the exact source and filename for each selection. Changing search scopes affects new candidates. Existing selections stay in place and can be reviewed for disabled sources or listing changes. The files still need byte verification.

Set `RETRO_FETCHER_SOURCE_PREFERENCES` to the path of this file to also use it for local source enablement in `compare`, `select`, `preview-zip`, and `download`.

Discovery supports up to 16 Archive items, 16 GitHub releases, and 100,000 listed files in one search. GitHub Releases is disabled by default and uses explicitly selected public repository and tag pairs. It matches standalone files with a DAT size and independent digest, and honors GitHub's public API rate limits. [Current source configuration](sources.md)

## Select exact candidates

Preview a plan to find its ROM row numbers. Compare the strongest matches from the selected items, then choose an exact file, skip a row, or keep a list of row numbers. Replace `ITEM_ID` and the file path with a result from `compare`.

```sh
retro-fetcher compare candidates.json 1 --item ITEM_ID
retro-fetcher select candidates.json reviewed.json --choose 1 ITEM_ID 'folder/file.7z' --skip 2
retro-fetcher export-csv reviewed.json review.csv
```

Use `--keep 1,3,8` to skip all other ROM rows in the new plan. `--restore 2` returns a skipped row to the unresolved queue for a new search or selection. Candidate evidence comes from listings. File contents are verified during the download.

For a GitHub release, enable GitHub Releases in local preferences, then use `compare … --release owner/repo@tag` and `select … --choose-release 1 owner/repo@tag exact-file.gb`.

For local HTTPS assets, follow [Configure a local HTTPS manifest](sources.md#configure-a-local-https-manifest). Use `compare candidates.json 1` to inspect manifest and asset IDs, then save an exact choice with `select candidates.json reviewed.json --choose-manifest 1 MANIFEST_ID ASSET_ID`.

### Inspect a ZIP candidate

Use a row with an Internet Archive ZIP candidate to check the directory before approving a download. The preview covers every active DAT member row using the same saved ZIP.

```sh
retro-fetcher preview-zip reviewed.json 1
```

Retro Fetcher reads up to 1 MiB in HTTPS ranges over 30 seconds. It checks the listed file size and requires one file resource with a strong ETag and an explicit length on each range response. The preview reports listed, missing, and ambiguous names and flags size differences. Run `preview` for the regular download review when a server ignores ranges or the ZIP directory cannot be read within the preview limits. DAT digests are checked during the approved transfer before any verified files are handed off.

## Run multiple catalogs together

Combine separately reviewed DAT or FixDAT plans with `plan-batch`, then preview and approve one recoverable run. The batch preserves each catalog's identity, verification evidence, and outcomes while sharing identical physical transfers. [Catalog batch guide](catalog-batches.md)

```sh
retro-fetcher plan-batch collection-batch.json first-reviewed.json middle-reviewed.json last-reviewed.json
retro-fetcher preview collection-batch.json
retro-fetcher download collection-batch.json --workspace collection-workspace --approve PLAN_SHA256
```

On the desktop, choose **Change catalog → All catalogs** from a single catalog to compare source readiness across the batch. Use **Find remaining sources** to search unchecked and deferred entries across the batch while retaining earlier choices. **Review selected download** remains available for an explicitly partial download. After a run, **Prepare remaining sources…** starts a separate reviewed plan for files that had no source; keep the original folder for its completed files and Retry actions. See the [catalog batch guide](catalog-batches.md) for the full flow.

## Download a reviewed plan

Run `preview` on the saved candidate plan and review the item and file shown for each ROM. Copy the plan SHA-256 printed at the end into the download command.

```sh
retro-fetcher preview candidates.json
retro-fetcher download candidates.json --workspace collection-download --approve PLAN_SHA256
```

Choose a new workspace folder. The CLI reads the same local source settings as the desktop app. It asks you to review a saved plan's disabled sources before starting a transfer. Press Ctrl+C to stop and rerun the same command to resume. The workspace keeps partial transfers in `downloads` and publishes files to `verified` after their DAT size and digests match. When Retro Fetcher reports the verified folder, add it as a directory source in Retro Distro. The JSON Lines results retain the reviewed row identity, source, and outcome; batch results also carry the frozen run row and catalog-local origin. The results CSV includes the catalog hash, expected ROM, source evidence, and outcome for spreadsheet review. Keep files from other jobs outside the verified folder.

Internet Archive supports standalone files and ZIP or 7z members up to 8 GiB. Its transfers need a listed size and MD5. GitHub Releases supports standalone files and uses the listing size and any published SHA-256. Custom HTTPS manifests support standalone files and ZIP or 7z members, with size and SHA-256 checked on the transfer before DAT verification. A partial transfer needs a strong server ETag and the same transfer resource to resume. A renewed HTTPS link can restart the transfer. Keep the reviewed plan and workspace together between runs.

7z verification supports stored, LZMA, and LZMA2 members. It reports encrypted packages or members, unsupported codecs, and packages that exceed processing limits. Solid packages may require decoding earlier members to reach the requested one. This work is limited to 8 GiB per run. A DAT can also request an archive itself. When the listed file uses a different archive format, Retro Fetcher checks its requested member.

## Review an EdgeEmu ZIP

Enable **EdgeEmu** in the local source preferences before using this route.

The CLI can search the whole DAT with `discover --sources` or review an individual row with `plan-edgeemu`. Batch search displays EdgeEmu ZIP candidates and their system identifiers, leaving each row unresolved until you choose a file.

```sh
retro-fetcher plan-edgeemu --dat collection.dat 1
retro-fetcher plan-edgeemu --dat collection.dat 1 --choose SYSTEM 'EXACT ARCHIVE.zip' edge-emu-plan.json
retro-fetcher preview edge-emu-plan.json
```

Give `--plan edge-emu-plan.json` in place of `--dat collection.dat` when adding another row. Choosing a ZIP checks its exact size and strong ETag without downloading the archive. A plan with an EdgeEmu selection uses version 5. Open the saved plan in the CLI or desktop and use the normal download approval and handoff workflow. A changed file or redirected download needs a fresh source review.

EdgeEmu labels some No-Intro aftermarket entries as **Homebrew** where the DAT uses **Unl**. Retro Fetcher recognizes that suffix for ZIP member lookup, keeps the original DAT output name, and verifies every supplied digest before handoff.

## Review a BitTorrent file

For a torrent ZIP, Fetcher first looks for the requested DAT member. If the ZIP has just one safe, regular, unencrypted file, its extension can differ when the rest of its path matches exactly and the DAT supplies both size and SHA-256. Fetcher verifies the size and every supplied digest before publishing the unmodified bytes under the DAT name. A mismatch remains a verification failure.

Use a BitTorrent v1 magnet for a DAT row. A file-scoped magnet such as a MiNERVA detail link can carry one file index. For a collection link, pass a zero-based `--file-index` explicitly. Planning contacts peers to resolve metadata and records the selected index, path, and size in a version 4 DAT plan. You can use `--plan existing.json` in place of `--dat` to add a selection to an existing review.

```sh
retro-fetcher plan-torrent --dat collection.dat 1 "MAGNET_URI" torrent-plan.json
retro-fetcher preview torrent-plan.json
retro-fetcher download torrent-plan.json --workspace collection-download --approve PLAN_SHA256 --allow-peers
```

Use `--allow-peers` for the CLI run or enable **BitTorrent magnet links** in Settings before running the saved plan from the desktop. Downloads recheck the selected file in torrent metadata and verify it against the DAT before handoff. Use the same workspace to resume after Stop. The embedded engine uses DHT to find peers. CLI transfers run with payload upload disabled. Tracker-only and v2-only torrents require a different transport.

BitTorrent verifies whole pieces. A selected file can share its first or last
piece with a neighboring file. The app may retain those neighboring fragments
in the workspace transfer cache. Handoff includes only the approved files that
pass DAT verification.

### Share verified files from the desktop

The desktop starts sharing after the reviewed torrent files pass verification.
The **BitTorrent sharing review** lists eligible files before download. Choose
**Download only** to keep that run out of sharing. Peers can receive a piece
when every byte in it is covered by an approved, verified file. Later approvals
can add files to the same sharing job.

In **Activity**, use **Pause**, **Resume**, or **Stop sharing**. In
**Settings → Torrent Sharing**, set a **Maximum upload rate (KiB/s)** or
**Stop sharing at upload ratio**. A blank field leaves that limit uncapped.
A ratio of `1.000` sets an upload target equal to the verified file size.
Sharing state and confirmed upload totals carry over when the app reopens.

### Search MiNERVA

MiNERVA Redump has passed live transfers for a subchannel descriptor and a full optical disc with BIN and CUE files. Transfers require reachable BitTorrent v1 DHT peers. See the [evidence by scope](source-catalog.md#minerva-myrient-and-hosted-transfer-gateways).

On the desktop, enable the MiNERVA catalogs you want in **Settings** and arrange them relative to your other providers. With BitTorrent magnet links enabled, **Find and check torrents** searches the catalog and checks metadata for unique matches in one pass. Plan shows the ready DAT files, the companion files that supply shared pieces, and the estimated transfer and verified output sizes. Candidates needing a choice, reachable peers, or unavailable boundary bytes stay in review. You can inspect those candidates or use **Find in MiNERVA** on an unresolved row. With BitTorrent magnet links off, **Find candidates** uses catalog listings only.

Choose a workspace and use **Start downloads** to approve the displayed batch. Deselecting a DAT file also puts any target that needs its boundary bytes back in review. The downloader checks the reviewed file identities against current torrent metadata before requesting the pieces. Companion bytes remain in transfer staging. Completed torrent files keep their original names, containers, and directory structure in the chosen download folder. The Retro Distro handoff uses the separately verified DAT files. **Export plan** is optional.

For a recognized system, discovery reads the parent directory and checks its exact system link and magnet. With peer checks enabled, the app indexes the validated torrent metadata once and reuses it for file and boundary checks. Listing-only searches read the system page without contacting peers. The file name and detail links must agree. A directory row number never identifies a torrent member.

Unrecognized catalog layouts can still use targeted searches. The cache holds a bounded number of responses and evicts older pages as needed. Request timeouts, decoding limits, cancellation and provider rate limits still apply. Torrent metadata checks advance through internal batches automatically.

In the CLI, `discover --sources` prints the candidate keys beside their rows. Its saved plan carries approved selections and HTTP candidate locators. MiNERVA listings stay in the active review or CLI output until you choose a file and resolve its torrent metadata by exact member path or a published file index.

For an individual candidate, enable **BitTorrent magnet links** and use **Check torrent** to resolve the file. Review the exact file and choose a workspace before starting its download.

Run a metadata-only search in `no-intro`, `redump`, `tosec`, or a directory such as `path:No-Intro/Nintendo - Game Boy`. The search sends the selected row's filename stem and, if different, the set name to MiNERVA. Review any matching paths before copying a candidate key.

```sh
retro-fetcher plan-minerva --dat collection.dat 1 no-intro
retro-fetcher plan-minerva --dat collection.dat 1 no-intro --choose "CANDIDATE_KEY" minerva-plan.json
retro-fetcher preview minerva-plan.json
```

Use `--plan existing.json` to add a selection to an existing DAT plan. The search is bounded and flags when more provider results exist. Choosing a result checks its torrent hash and file index against the current search, then contacts peers for file metadata. The saved plan follows the same approval and DAT verification steps as a pasted magnet.

## Recover a batch

Inspect the saved run before retrying. Keep its original approved plan and workspace.

```sh
retro-fetcher workspace-status reviewed.json --workspace collection-download
retro-fetcher download reviewed.json --workspace collection-download --approve PLAN_SHA256 --retry-row 4
```

Use `--restart-row 4` after a row reports that its partial needs a restart. A
package checkpoint can be shared by multiple members. Completed transfers and
verified outputs stay in the workspace.

For an unavailable source or a checksum mismatch, inspect the exact failure and
review alternatives when needed. The `select` command edits a single-catalog
plan, not a combined batch. Reopen and preview the originating single-catalog
plan, then use that preview's one-based component row with `select ... --keep ROW`.
Do not substitute a batch run row or its zero-based catalog row. Alternatively,
review the replacement in the desktop. Compose a new batch if needed and use a
new workspace; keep the original run for its already verified files.

To export the latest recorded outcome for every row after retries, add `--export-csv workspace-results.csv` to `workspace-status`. Open the CSV in a spreadsheet or try the [offline results viewer](../tools/results-viewer/README.md) to group rows by provider and outcome.

Use the one-based run row from `workspace-status` for retry/restart. See [Troubleshooting](troubleshooting.md#continue-the-correct-work) for the distinction between selected-transfer recovery and a new review for previously source-less components.

To restart a desktop batch's partial transfer through the CLI, follow the
[saved-snapshot and destination steps](troubleshooting.md#when-a-partial-transfer-must-start-again).
They identify the exact input plan, approval digest, and visible download folder
needed to address that run while preserving publication into its destination.

## Download from an Internet Archive URL

Paste a public item or exact file link into **Review URL** in the desktop, or open it from the CLI. Item links show the public listing with files excluded until you include them. Exact file links begin with that file included. Review the path, size, and listed MD5 before starting a download.

```sh
retro-fetcher plan-url https://archive.org/details/ITEM_ID listing.json
retro-fetcher preview listing.json
retro-fetcher select listing.json reviewed.json --keep 2,4
retro-fetcher preview reviewed.json
retro-fetcher download reviewed.json --workspace archive-workspace --approve PLAN_SHA256
```

Use a public `https://archive.org/download/ITEM_ID/folder/file.ext` link for an exact file. Supported files have a listed size, an MD5, and a portable relative path. Links preserve nested directories. The same workspace and Stop or Resume workflow apply, and successful downloads go to `files/` with their listing evidence in the results. DAT-verified files use the separate `verified/` folder for Retro Distro import.

See the [Retro Distro handoff guide](retro-distro-handoff.md) to recheck the verified folder and import it into the collection that produced a FixDAT.

See the [design](superpowers/specs/2026-12-02-retro-fetcher-design.md) for the download workflow and [Contributing](../CONTRIBUTING.md) for the development checks.

## Exit status and recorded results

The current CLI returns `0` for a successful command, `130` for a reported
interruption, and `1` for other reported errors. Unconverted broken-pipe errors
from output are treated as success, but a pipe closing during download is
reported as an error and requires inspecting the workspace before continuing.
Discovery with `--save` also reports an output failure if it prevents saving the
candidate plan. Avoid truncating the output of work-producing commands.

A successful download command does not mean that every DAT component was
selected or acquired: inspect the row outcomes and current Handoff counts.
See [CLI exit handling](../src/cli.rs),
[discovery save handling](../src/discover_command.rs), and
[recorded outcomes](../src/download/recovery.rs).

The review CSV describes a plan. The workspace-results CSV describes the latest
recorded outcome after attempts and retries. Neither replaces a current-file
Handoff check. Keep existing output intact when handling a failed command; a
failure can coexist with successfully verified components from the same run.
