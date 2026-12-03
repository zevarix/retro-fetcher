# Retro Fetcher

Retro Fetcher is a free, open-source Rust app for finding, downloading, and verifying missing files in retro game collections. It will take a DAT or FixDAT through one reviewable download queue and can share that queue as a portable plan.

Retro Fetcher opens Retro Distro FixDAT exports, finds candidates in selected Internet Archive items, and prepares verified files for import back into Retro Distro.

## Development

Install stable Rust. To preview a UTF-8 Logiqx DAT or Retro Distro FixDAT, save it as a portable plan, and reopen that plan, run these commands from the repository root.

```sh
cargo run --locked -- preview-dat collection.dat
cargo run --locked -- plan collection.dat plan.json
cargo run --locked -- preview plan.json
```

A plan records the input catalog fingerprint, expected files, and their metadata. Preview shows unresolved sources and entries that need review. Save each plan to a new filename. DAT and plan files can be up to 64 MiB and contain up to 500,000 set and component records in total.

## Find candidates

Start with a full DAT or FixDAT. Preview Internet Archive item suggestions from the DAT's catalog and system terms, then choose the items whose identity and listing evidence you want to use.

```sh
cargo run --locked -- suggest --dat collection.dat
cargo run --locked -- discover --dat collection.dat --item ITEM_ID --save candidates.json
cargo run --locked -- preview candidates.json
```

`suggest` queries up to six public Internet Archive software items from the DAT header. It shows listing availability and checks up to 128 searchable rows for coverage. Use `suggest --dat collection.dat --item ITEM_ID` to review a known item. `--item` also accepts an Internet Archive item link such as `https://archive.org/details/ITEM_ID`. Repeat `--item` with `discover` to set a search order. `discover` checks every ROM row in its input, including only the missing rows when the input is a FixDAT.

For a reusable list, create a `sources.json` file with the items in priority order.

```json
{
  "internet_archive": {
    "enabled": true,
    "items": ["240p_Test_Suite_v1.07_by_Artemio_Ua_PD"]
  }
}
```

```sh
cargo run --locked -- discover --dat collection.dat --sources sources.json
cargo run --locked -- discover --plan plan.json --sources sources.json --save candidates.json
cargo run --locked -- preview candidates.json
```

Discovery reads file listings for standalone files and ZIP or 7z packages and reports the evidence for each candidate. It searches the first item with a usable match and leaves equally ranked matches unresolved. Saved plans retain the exact item and file for each selected candidate. Existing selections stay in place and are flagged for review if their source is disabled, outside the search scopes, or unavailable. The files still need byte verification.

Discovery supports up to 16 items and 100,000 listed files in one search. Split large catalogs or choose fewer items if candidate matching exceeds its working limits.

## Download a reviewed plan

Run `preview` on the saved candidate plan and review the item and file shown for each ROM. Copy the plan SHA-256 printed at the end into the download command.

```sh
cargo run --locked -- preview candidates.json
cargo run --locked -- download candidates.json --workspace collection-download --approve <plan-sha256>
```

Choose a new workspace folder. Press Ctrl+C to stop and rerun the same command to resume. The workspace keeps partial transfers in `downloads` and publishes files to `verified` after their DAT size and digests match. When Retro Fetcher reports the verified folder, add it as a directory source in Retro Distro. The results file records each reviewed row's one-based set index, source, and outcome. Keep files from other jobs outside the verified folder.

This version handles standalone files and ZIP or 7z members up to 8 GiB. Selected transfers need a listed size and MD5 for the file or package being downloaded. Resuming a partial transfer requires a strong server ETag. Keep the reviewed plan and workspace together between runs.

7z verification supports stored, LZMA, and LZMA2 members. It reports encrypted packages or members, unsupported codecs, and packages that exceed processing limits. Solid packages may require decoding earlier members to reach the requested one. This work is limited to 8 GiB per run. A DAT can also request an archive itself. When the listed file uses a different archive format, Retro Fetcher checks its requested member.

## Windows desktop

Build with stable Rust on the Windows MSVC toolchain and the Visual Studio desktop C++ workload.

```sh
cargo run --locked -p retro-fetcher-desktop
```

Open a DAT or saved plan in **Plan**. In **Sources**, enable Internet Archive and order the items you want to search. Save those preferences, find candidates, then save and review the plan before choosing a download workspace. **Activity** shows download progress and verification outcomes. Keep the workspace when you stop a transfer so you can resume it.

Choose **Suggest items** in **Plan** to review Internet Archive items based on the DAT header. The **Internet Archive** screen also accepts an item ID or link for **Review item**. Check the item evidence, select the items you want, and choose **Search selected items** to review their ROM candidates in **Plan**.

See the [design](docs/superpowers/specs/2026-12-02-retro-fetcher-design.md) for the download workflow and [Contributing](CONTRIBUTING.md) for the development checks.
