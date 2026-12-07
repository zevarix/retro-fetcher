# Retro Fetcher

Retro Fetcher is a free, open-source Rust app for finding, downloading, and verifying missing files in retro game collections. The native desktop app and CLI share a Rust core. Both take a DAT or FixDAT through the same reviewable download queue and can save that queue as a portable plan.

Built-in adapters handle each source's catalog, file identifiers, and transfer rules. They use the app's shared plan review, Stop and Resume, DAT verification, and handoff. This lets new sources and transfer methods extend the same workflow. Retro Fetcher opens Retro Distro FixDAT exports and prepares verified files for reviewed import back into Retro Distro. [Source catalog](docs/source-catalog.md)

[Getting started and troubleshooting](https://github.com/zevarix/retro-fetcher/wiki) · [Discussions](https://github.com/zevarix/retro-fetcher/discussions) · [Report a bug or request a feature](https://github.com/zevarix/retro-fetcher/issues/new/choose)

## Development

See [Install Retro Fetcher](docs/install.md) for archived builds, [Build and check a candidate](docs/candidate-build.md) to produce one from a reviewed commit, and the [first release candidate notes](docs/first-release-notes.md) for the included features.

Install stable Rust. To preview a UTF-8 Logiqx DAT or Retro Distro FixDAT, save it as a portable plan, and reopen that plan, run these commands from the repository root.

```sh
cargo run --locked -- preview-dat collection.dat
cargo run --locked -- plan collection.dat plan.json
cargo run --locked -- preview plan.json
```

A plan records the input catalog fingerprint, expected files, and their metadata. Preview shows unresolved sources and entries that need review. Save each plan to a new filename. DAT and plan files can be up to 64 MiB and contain up to 500,000 set and component records in total.

## Try a verified download

Use a fresh workspace for this walkthrough. The [MIT-licensed dmg-acid2 release](https://github.com/mattcurrie/dmg-acid2/releases/tag/v1.0) provides the 32 KiB Game Boy test program. Save this metadata as `dmg-acid2.dat`.

```xml
<?xml version="1.0" encoding="UTF-8"?>
<datafile>
  <header><name>dmg-acid2 test fixture</name></header>
  <game name="DMG Acid2 (World)">
    <rom name="dmg-acid2.gb" size="32768"
         sha256="464e14b7d42e7feea0b7ede42be7071dc88913f75b9ffa444299424b63d1dff1"/>
  </game>
</datafile>
```

In the desktop app, enable **GitHub Releases** in **Sources**, add `mattcurrie/dmg-acid2@v1.0`, and save preferences. In **Plan**, open the DAT and choose **Find candidates**. Review that the candidate is `dmg-acid2.gb` from that release. Choose an empty folder or enter a new folder path, then select **Start download**. Retro Fetcher creates the folder if needed and puts completed files directly inside it. It keeps the approved plan, reports, and partial downloads in a hidden workspace. Select that folder and choose **Open workspace** to review or resume the run later. Use **Export plan…** to save a portable copy.

To run the same walkthrough from an extracted CLI, save these preferences as `sources.json` next to the DAT.

```json
{
  "schema_version": 1,
  "sources": [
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

Use `export RETRO_FETCHER_SOURCE_PREFERENCES="$PWD/sources.json"` in a POSIX shell or `$env:RETRO_FETCHER_SOURCE_PREFERENCES = Join-Path $PWD "sources.json"` in PowerShell. Use the path to the extracted executable in place of `retro-fetcher` when running it directly from the extracted folder. Substitute the plan SHA-256 printed by `preview` for `PLAN_SHA256`.

```text
retro-fetcher discover --dat dmg-acid2.dat --sources sources.json --save dmg-acid2-plan.json
retro-fetcher preview dmg-acid2-plan.json
retro-fetcher download dmg-acid2-plan.json --workspace dmg-acid2-workspace --approve PLAN_SHA256
retro-fetcher handoff dmg-acid2-plan.json --workspace dmg-acid2-workspace
```

An accepted download reports one verified file and the handoff reports **1 verified, 0 remaining**. The workspace's `verified/` folder is ready for [reviewed import into Retro Distro](docs/retro-distro-handoff.md) when it corresponds to the collection that produced your FixDAT.

## Find candidates

Fresh installs enable BitTorrent magnet links and the MiNERVA No-Intro, Redump, and TOSEC catalogs. Settings shows sources in search order from top to bottom.

For the Internet Archive examples below, enable **Internet Archive user-supplied items** in Settings and save preferences, or point `RETRO_FETCHER_SOURCE_PREFERENCES` at an enabled source settings file as shown below. Start with a full DAT or FixDAT and review the item listings before selecting a match.

```sh
cargo run --locked -- suggest --dat collection.dat
cargo run --locked -- discover --dat collection.dat --item ITEM_ID --save candidates.json
cargo run --locked -- preview candidates.json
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
cargo run --locked -- discover --dat collection.dat --sources sources.json
cargo run --locked -- discover --plan plan.json --sources sources.json --save candidates.json
cargo run --locked -- preview candidates.json
```

The CLI also reads the earlier Internet Archive settings format. Discovery checks source scopes in priority order and stops at the first listing with a match or a tie that needs review. Saved plans retain the exact source and filename for each selection. Changing search scopes affects new candidates. Existing selections stay in place and can be reviewed for disabled sources or listing changes. The files still need byte verification.

Set `RETRO_FETCHER_SOURCE_PREFERENCES` to the path of this file to also use it for local source enablement in `compare`, `select`, `preview-zip`, and `download`.

Discovery supports up to 16 Archive items, 16 GitHub releases, and 100,000 listed files in one search. GitHub Releases is disabled by default and uses explicitly selected public repository and tag pairs. It matches standalone files with a DAT size and independent digest, and honors GitHub's public API rate limits. [Source coverage](docs/source-catalog.md)

## Choose and share a batch

Preview a plan to find its ROM row numbers. Compare the strongest matches from the selected items, then choose an exact file, skip a row, or keep a list of row numbers. Replace `ITEM_ID` and the file path with a result from `compare`.

```sh
cargo run --locked -- compare candidates.json 1 --item ITEM_ID
cargo run --locked -- select candidates.json reviewed.json --choose 1 ITEM_ID 'folder/file.7z' --skip 2
cargo run --locked -- export-csv reviewed.json review.csv
```

Use `--keep 1,3,8` to skip all other ROM rows in the new plan. `--restore 2` returns a skipped row to the unresolved queue for a new search or selection. Candidate evidence comes from listings. File contents are verified during the download.

For a GitHub release, enable GitHub Releases in local preferences, then use `compare … --release owner/repo@tag` and `select … --choose-release 1 owner/repo@tag exact-file.gb`.

### Configure a local HTTPS manifest

Add this entry to the `sources` array of a local `sources.json` with `schema_version` 1. Use an absolute manifest path and list the exact HTTPS hosts that may serve or redirect the download.

```json
{
  "id": "custom_https",
  "enabled": true,
  "scope": {
    "https_manifests": [
      {
        "id": "public-homebrew",
        "path": "/absolute/path/homebrew.json",
        "hosts": ["github.com", "release-assets.githubusercontent.com"]
      }
    ]
  }
}
```

The manifest lists stable asset IDs, filenames, transfer sizes, SHA-256 digests, and local download URLs. This example uses the MIT-licensed dmg-acid2 test program.

```json
{
  "schema_version": 1,
  "id": "public-homebrew",
  "files": [
    {
      "id": "dmg-acid2",
      "name": "dmg-acid2.gb",
      "size": 32768,
      "sha256": "464e14b7d42e7feea0b7ede42be7071dc88913f75b9ffa444299424b63d1dff1",
      "url": "https://github.com/mattcurrie/dmg-acid2/releases/download/v1.0/dmg-acid2.gb"
    }
  ]
}
```

Use **Find candidates** in the desktop app or `discover --sources` in the CLI. Set `RETRO_FETCHER_SOURCE_PREFERENCES` to use those same settings when approving and running the plan. A saved plan shares the manifest ID and exact file identity. Each recipient supplies their own local manifest and host approvals. Update a temporary URL locally while keeping the file identity unchanged.

A public file share that redirects directly to a download can use the same
manifest workflow. Approve the share host and each redirect host by its exact
name. Resume rechecks the resource and starts again at byte zero if the host
supplies a different download resource. See the
[tested 1fichier route](docs/source-catalog.md#public-1fichier-share).

If candidates tie, use `compare candidates.json 1` to review the manifest and asset IDs for row 1. Save the exact choice with `select candidates.json reviewed.json --choose-manifest 1 MANIFEST_ID ASSET_ID`. The CLI compares the selected manifest again before saving. In the desktop app, **Check saved sources** shows the current approved initial host for exact manifest matches in Activity.

The review shows known transfer and verified-output bytes for a new workspace. It counts shared transfers with the same item, file, size, and digest once and reports unknown sizes separately. Share the reviewed JSON to carry exact selections, skipped rows, and unresolved rows to another installation. Version 1 plans remain readable. Version 2 can save explicit skips and matching evidence. Download approval uses the fingerprint of the exact file being run. A replacement or skip changes that fingerprint when saved. Recipients choose their own workspace.

### Inspect a ZIP candidate

Use a row with an Internet Archive ZIP candidate to check the directory before approving a download. The preview covers every active DAT member row using the same saved ZIP.

```sh
cargo run --locked -- preview-zip reviewed.json 1
```

Retro Fetcher reads up to 1 MiB in HTTPS ranges over 30 seconds. It checks the listed file size and requires one file resource with a strong ETag and an explicit length on each range response. The preview reports listed, missing, and ambiguous names and flags size differences. Run `preview` for the regular download review when a server ignores ranges or the ZIP directory cannot be read within the preview limits. DAT digests are checked during the approved transfer before any verified files are handed off.

## Run multiple catalogs together

Combine separately reviewed DAT or FixDAT plans with `plan-batch`, then preview and approve one recoverable run. The batch preserves each catalog's identity, verification evidence, and outcomes while sharing identical physical transfers. [Catalog batch guide](docs/catalog-batches.md)

```sh
retro-fetcher plan-batch collection-batch.json first-reviewed.json middle-reviewed.json last-reviewed.json
retro-fetcher preview collection-batch.json
retro-fetcher download collection-batch.json --workspace collection-workspace --approve PLAN_SHA256
```

In the desktop, **Catalogs in plan** shows source readiness for each catalog. Use **Find remaining sources** to search unchecked and deferred entries across the batch while retaining earlier choices. **Review selected download** remains available for an explicitly partial download. After a run, **Prepare remaining sources…** starts a separate reviewed plan for files that had no source; keep the original folder for its completed files and Retry actions. See the [catalog batch guide](docs/catalog-batches.md) for the full flow.

## Download a reviewed plan

Run `preview` on the saved candidate plan and review the item and file shown for each ROM. Copy the plan SHA-256 printed at the end into the download command.

```sh
cargo run --locked -- preview candidates.json
cargo run --locked -- download candidates.json --workspace collection-download --approve <plan-sha256>
```

Choose a new workspace folder. The CLI reads the same local source settings as the desktop app. It asks you to review a saved plan's disabled sources before starting a transfer. Press Ctrl+C to stop and rerun the same command to resume. The workspace keeps partial transfers in `downloads` and publishes files to `verified` after their DAT size and digests match. When Retro Fetcher reports the verified folder, add it as a directory source in Retro Distro. The JSON Lines results record each reviewed row's one-based set index, source, and outcome. The results CSV includes the catalog hash, expected ROM, source evidence, and outcome for spreadsheet review. Keep files from other jobs outside the verified folder.

Internet Archive supports standalone files and ZIP or 7z members up to 8 GiB. Its transfers need a listed size and MD5. GitHub Releases supports standalone files and uses the listing size and any published SHA-256. Custom HTTPS manifests support standalone files and ZIP or 7z members, with size and SHA-256 checked on the transfer before DAT verification. A partial transfer needs a strong server ETag and the same transfer resource to resume. A renewed HTTPS link can restart the transfer. Keep the reviewed plan and workspace together between runs.

7z verification supports stored, LZMA, and LZMA2 members. It reports encrypted packages or members, unsupported codecs, and packages that exceed processing limits. Solid packages may require decoding earlier members to reach the requested one. This work is limited to 8 GiB per run. A DAT can also request an archive itself. When the listed file uses a different archive format, Retro Fetcher checks its requested member.

## Review an EdgeEmu ZIP

Enable **EdgeEmu** in Sources, or set `edge_emu` to enabled in your local source preferences. **Find candidates** searches enabled providers in your source order. For a row with an EdgeEmu result, select **Review EdgeEmu candidates** and **Check ZIP metadata** on the exact ZIP. You can also select **Find in EdgeEmu** to search a row on its own.

The CLI can search the whole DAT with `discover --sources` or review an individual row with `plan-edgeemu`. Batch search displays EdgeEmu ZIP candidates and their system identifiers, leaving each row unresolved until you choose a file.

```sh
cargo run --locked -- plan-edgeemu --dat collection.dat 1
cargo run --locked -- plan-edgeemu --dat collection.dat 1 --choose SYSTEM 'EXACT ARCHIVE.zip' edge-emu-plan.json
cargo run --locked -- preview edge-emu-plan.json
```

Give `--plan edge-emu-plan.json` in place of `--dat collection.dat` when adding another row. Choosing a ZIP checks its exact size and strong ETag without downloading the archive. A plan with an EdgeEmu selection uses version 5. Open the saved plan in the CLI or desktop and use the normal download approval and handoff workflow. A changed file or redirected download needs a fresh source review.

EdgeEmu labels some No-Intro aftermarket entries as **Homebrew** where the DAT uses **Unl**. Retro Fetcher recognizes that suffix for ZIP member lookup, keeps the original DAT output name, and verifies every supplied digest before handoff.

## Review a BitTorrent file

Use a BitTorrent v1 magnet for a DAT row. A file-scoped magnet such as a MiNERVA detail link can carry one file index. For a collection link, pass a zero-based `--file-index` explicitly. Planning contacts peers to resolve metadata and records the selected index, path, and size in a version 4 DAT plan. You can use `--plan existing.json` in place of `--dat` to add a selection to an existing review.

```sh
cargo run --locked -- plan-torrent --dat collection.dat 1 "$MAGNET" torrent-plan.json
cargo run --locked -- preview torrent-plan.json
cargo run --locked -- download torrent-plan.json --workspace collection-download --approve <plan-sha256> --allow-peers
```

Use `--allow-peers` for the CLI run or enable **BitTorrent magnet links** in Sources before running the saved plan from the desktop. Downloads recheck the selected file in torrent metadata and verify it against the DAT before handoff. Use the same workspace to resume after Stop. The embedded engine uses DHT to find peers. CLI transfers run with payload upload disabled. Tracker-only and v2-only torrents require a different transport.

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
**Settings → Torrent sharing**, set a **Maximum upload rate (KiB/s)** or
**Automatically stop at ratio**. Leave either field blank to disable that
limit. A ratio of `1.000` caps uploads at the size of the verified files.
Sharing state and confirmed upload totals carry over when the app reopens.

### Search MiNERVA

MiNERVA Redump has passed live transfers for a subchannel descriptor and a full optical disc with BIN and CUE files. Transfers require reachable BitTorrent v1 DHT peers. See the [evidence by scope](docs/source-catalog.md#minerva-myrient-and-hosted-transfer-gateways).

On the desktop, enable the MiNERVA catalogs you want in **Sources** and arrange them relative to your other providers. With BitTorrent magnet links enabled, **Find and check torrents** searches the catalog and checks metadata for unique matches in one pass. Plan shows the ready DAT files, the companion files that supply shared pieces, and the estimated transfer and verified output sizes. Candidates needing a choice, reachable peers, or unavailable boundary bytes stay in review. You can inspect those candidates or use **Find in MiNERVA** on an unresolved row. With BitTorrent magnet links off, **Find candidates** uses catalog listings only.

Choose a workspace and use **Start downloads** to approve the displayed batch. Deselecting a DAT file also puts any target that needs its boundary bytes back in review. The downloader checks the reviewed file identities against current torrent metadata before requesting the pieces. Companion bytes remain in transfer staging. Completed torrent files keep their original names, containers, and directory structure in the chosen download folder. The Retro Distro handoff uses the separately verified DAT files. **Export plan** is optional.

Batch discovery reads and indexes one page per applicable MiNERVA directory. It tries the system named in a No-Intro DAT or a directory chosen in Sources. Other scopes and incomplete directory misses use targeted catalog searches. MiNERVA limits each pass to 32 new requests within 30 seconds and 500,000 catalog row comparisons. When a lookup reaches a limit, that row can still use a lower-priority provider or be searched individually. In the CLI, `discover --sources` prints the candidate keys beside their rows. Its saved plan carries approved selections and HTTP candidate locators. MiNERVA listings stay in the active review or CLI output until you choose a file and resolve its torrent metadata by exact member path or a published file index.

For an individual candidate, enable **BitTorrent magnet links** and use **Check torrent** to resolve the file. Review the exact file and choose a workspace before starting its download.

Run a metadata-only search in `no-intro`, `redump`, `tosec`, or a directory such as `path:No-Intro/Nintendo - Game Boy`. The search sends the selected row's filename stem and, if different, the set name to MiNERVA. Review any matching paths before copying a candidate key.

```sh
cargo run --locked -- plan-minerva --dat collection.dat 1 no-intro
cargo run --locked -- plan-minerva --dat collection.dat 1 no-intro --choose "$CANDIDATE_KEY" minerva-plan.json
cargo run --locked -- preview minerva-plan.json
```

Use `--plan existing.json` to add a selection to an existing DAT plan. The search is bounded and flags when more provider results exist. Choosing a result checks its torrent hash and file index against the current search, then contacts peers for file metadata. The saved plan follows the same approval and DAT verification steps as a pasted magnet.

## Recover a batch

Enter the workspace path and use **Open workspace** to load its approved plan and outcomes. For a workspace created from a separate plan file, open that plan and use **Check workspace**. A resume checks existing bytes again before reusing output. Select a row to retry it or to review a partial restart when the checkpoint can no longer resume.

```sh
cargo run --locked -- workspace-status reviewed.json --workspace collection-download
cargo run --locked -- download reviewed.json --workspace collection-download --approve <plan-sha256> --retry-row 4
```

Use `--restart-row 4` after a row reports that its partial needs a restart. A package checkpoint can be shared by multiple members. Completed transfers and verified outputs stay in the workspace. For an unavailable source or a checksum mismatch, compare alternatives and approve a replacement. Keep just that row in a new plan with `select … --keep 4` or skip the other rows in the desktop. Download it in a new workspace and keep the original workspace for the verified files you already have.

To export the latest recorded outcome for every row after retries, add `--export-csv workspace-results.csv` to `workspace-status`. Open the CSV in a spreadsheet or try the [offline results viewer](tools/results-viewer/README.md) to group rows by provider and outcome.

## Desktop

Build from source with stable Rust and the native dependencies for your platform.

- **Windows** uses the MSVC Rust toolchain and the Visual Studio desktop C++ workload.
- **macOS** uses the macOS SDK from Xcode or the Xcode Command Line Tools.
- **Linux** needs a C toolchain, Fontconfig, XCB, Wayland, and XKB development
  libraries, plus a Vulkan driver. On Ubuntu 26.04, the development packages
  are `build-essential`, `pkg-config`, `libfontconfig-dev`, `libwayland-dev`,
  `libxcb1-dev`, `libxcb-shape0-dev`, `libxcb-xfixes0-dev`, `libxcb-xinput-dev`,
  `libxcb-xkb-dev`, `libxkbcommon-dev`, and `libxkbcommon-x11-dev`.

Run from a graphical session.

```sh
cargo run --locked -p retro-fetcher-desktop
```

On Linux, **Browse…**, **Export plan…**, and **Export review CSV…**
use the XDG Desktop Portal file chooser. On a minimal Ubuntu desktop, use
`xdg-desktop-portal` with a file chooser backend such as
`xdg-desktop-portal-gtk`. An existing desktop environment may supply its own
backend.

Open a DAT or saved plan in **Plan**. In **Sources**, browse coverage and availability, enable supported sources, and set search priority. Drag rows or use their Move up and Move down buttons. Add public Internet Archive item IDs or links, or add public GitHub releases as `owner/repo@tag`. Save preferences to keep them between sessions. Find candidates, review the selection, and choose a workspace for the download. Use **Check saved sources** to review current public listings for a saved plan's exact selections. **Activity** shows download progress and verification outcomes. Keep the workspace when you stop a transfer so you can resume it.

Choose **Suggest items** in **Plan** to review Internet Archive items based on the DAT header. The **Internet Archive** screen also accepts an item ID or link for **Review item**. Check the item evidence, select the items you want, and choose **Search selected items** to review their ROM candidates in **Plan**.

Select a ROM row to compare candidates, choose a replacement, or skip or restore the row. Review the transfer and output estimates before starting a download. Use **Export plan…** to share the selection or **Export review CSV…** to open it in a spreadsheet.

## Download from an Internet Archive URL

Paste a public item or exact file link into **Review URL** in the desktop, or open it from the CLI. Item links show the public listing with files excluded until you include them. Exact file links begin with that file included. Review the path, size, and listed MD5 before starting a download.

```sh
cargo run --locked -- plan-url https://archive.org/details/ITEM_ID listing.json
cargo run --locked -- preview listing.json
cargo run --locked -- select listing.json reviewed.json --keep 2,4
cargo run --locked -- preview reviewed.json
cargo run --locked -- download reviewed.json --workspace archive-workspace --approve <plan-sha256>
```

Use a public `https://archive.org/download/ITEM_ID/folder/file.ext` link for an exact file. Supported files have a listed size, an MD5, and a portable relative path. Links preserve nested directories. The same workspace and Stop or Resume workflow apply, and successful downloads go to `files/` with their listing evidence in the results. DAT-verified files use the separate `verified/` folder for Retro Distro import.

See the [Retro Distro handoff guide](docs/retro-distro-handoff.md) to recheck the verified folder and import it into the collection that produced a FixDAT.

See the [design](docs/superpowers/specs/2026-12-02-retro-fetcher-design.md) for the download workflow and [Contributing](CONTRIBUTING.md) for the development checks.
