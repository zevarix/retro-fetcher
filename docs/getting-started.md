# Your first verified download

Use a small, open-source test program to learn the complete workflow before
trying a large catalog. This walkthrough uses
[dmg-acid2 v1.0](https://github.com/mattcurrie/dmg-acid2/releases/tag/v1.0), an
MIT-licensed Game Boy test program. The expected result is **one verified file**
and a Handoff check reporting **1 verified, 0 remaining** for this sample DAT.

## Before you start

- [Install Retro Fetcher](install.md), or [build a candidate](candidate-build.md).
- Choose a local folder for the sample DAT and settings.
- Choose a download folder for the sample. Internet access to GitHub and
  its release-asset host is required; this walkthrough does not use torrent peers.

The screenshots follow this public sample in the macOS app. File choosers and
paths follow your operating system. [Capture details](screenshots/README.md)
identify the native build and sample used.

## 1. Create the sample DAT

Save the following UTF-8 text as `dmg-acid2.dat`. If your editor adds a text-file
extension, make sure the final name is not `dmg-acid2.dat.txt`.

```xml
<?xml version="1.0" encoding="UTF-8"?>
<datafile>
  <header><name>dmg-acid2 test fixture</name><version>1</version></header>
  <game name="DMG Acid2 (World)">
    <rom name="dmg-acid2.gb" size="32768"
         sha256="464e14b7d42e7feea0b7ede42be7071dc88913f75b9ffa444299424b63d1dff1"/>
  </game>
</datafile>
```

The DAT supplies the expected name, size, and SHA-256. Its header version
identifies this sample catalog and also allows it to be imported into Retro
Distro. It does not contain the program or select a download source. For other
catalogs, use metadata from the catalog owner or a FixDAT from your collection
workflow; preserve its version and expected hashes.

## 2. Enable the sample source

For a predictable sample run, use only the GitHub route. If you already use
Fetcher, note your enabled sources so you can restore them after this exercise.

1. In **Settings → Sources**, enable **GitHub Releases**. Enter
   `mattcurrie/dmg-acid2@v1.0` in its release field, then choose **Add release**.
2. Temporarily disable the other discovery routes and **BitTorrent magnet
   links** for this sample. Fresh installs otherwise enable MiNERVA and BitTorrent.
3. Choose **Save preferences**.

This keeps the search focused on the intended release and makes the action
**Find candidates**. With MiNERVA and BitTorrent enabled, that action can instead
read **Find and check torrents**. See [Configure sources](sources.md) for the
complete settings and local-file behavior.

## 3. Open the DAT and review the candidate

Open `dmg-acid2.dat` in **Plan**, then choose **Find candidates**. Select the
`dmg-acid2.gb` row and choose **ROM details**. Confirm its source is
`mattcurrie/dmg-acid2` release `v1.0`. If a row requires a choice or another
check, inspect its explanation before continuing. A listed match is not yet a
verified download.

![ROM details for dmg-acid2.gb, showing the expected 32768-byte file and the selected mattcurrie/dmg-acid2 v1.0 GitHub release.](screenshots/sample-review.png)

Native macOS capture, light theme. The candidate matches the expected filename
and size; its contents still await verification.
[View full-size screenshot](screenshots/sample-review.png).

If the sample has no candidate, check the configured release, saved preferences,
and reported network or rate-limit error. Use the [source troubleshooting
table](sources.md#diagnose-source-configuration-problems) before changing the DAT.

## 4. Approve and download

Choose **Review selected download**. Check that the selected scope is the one
sample component. Choose a download folder, or enter a new folder under an
existing parent. Choose **Check folder**, then **Start download** when the
destination check succeeds. The folder may already contain unrelated files or
earlier runs. Fetcher checks the proposed output paths and keeps existing files
intact. Resolve any reported file conflict before starting.

**Export plan is optional.** Starting the desktop run retains its approved
definition in the local workspace. Export a portable copy if you want to share
or retain that review separately.

![Download review with one selected sample file, a checked example folder, separate transfer and output estimates, and Start download ready.](screenshots/sample-download-review.png)

Native macOS capture, light theme. One sample file is selected, the destination
has passed **Check folder**, and **Start download** is ready.
[View full-size screenshot](screenshots/sample-download-review.png).

In **Activity**, wait for verification to finish. Bytes received and transfer
completion are separate from a **Verified** outcome. If you stop the run, keep
the complete download folder and use its recovery actions to continue.

![Activity showing dmg-acid2.gb as Verified after receiving 32.0 KiB, with View Handoff available.](screenshots/sample-verified.png)

Native macOS capture, light theme. Activity records the completed sample as
**Verified** after a fresh download. **View Handoff** checks the files currently
present.
[View full-size screenshot](screenshots/sample-verified.png).

## 5. Check the result

The visible desktop destination contains the completed sample. It also contains
hidden `.retro-fetcher/` state that retains the approval, results, and recovery
data. Preserve that state if you want to reopen or resume the run.

Open **Retro Distro handoff** and wait for its current-file check. The expected
sample result is **1 verified, 0 remaining**. Follow the folder returned by
Handoff when preparing an import; that folder can differ from the visible
download destination.

![Retro Distro handoff showing the sample catalog with one verified component, zero remaining, and its qualified folder.](screenshots/sample-handoff.png)

Native macOS capture, light theme. The current-file check reports **1 verified,
0 remaining** for the sample. Use the qualified folder returned by this check.
[View full-size screenshot](screenshots/sample-handoff.png).

This completes the Fetcher walkthrough. You can inspect or use the test program
without importing it into Retro Distro. If you do import it, follow the separate
[Handoff guide](retro-distro-handoff.md) and match against the appropriate
catalog. The sample's result says nothing about the completeness of another
collection.

## Run the sample from the CLI

Use the same sample DAT. Save the following as `sources.json` beside it. This
example explicitly enables GitHub Releases and disables the Archive route.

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
    },
    {"id": "internet_archive_items", "enabled": false}
  ]
}
```

From that directory, point discovery and download at the same settings file.

POSIX shell:

```sh
export RETRO_FETCHER_SOURCE_PREFERENCES="$PWD/sources.json"
```

PowerShell:

```powershell
$env:RETRO_FETCHER_SOURCE_PREFERENCES = Join-Path $PWD "sources.json"
```

Use the path to the extracted CLI executable in place of `retro-fetcher` if it
is not on your `PATH`. For a source build, build the CLI in its checkout first
and invoke that executable by its absolute path from the sample directory.
In PowerShell, prefix a quoted executable path with `&`.

```sh
retro-fetcher discover --dat dmg-acid2.dat --sources sources.json --save dmg-acid2-plan.json
retro-fetcher preview dmg-acid2-plan.json
```

Read the review, then replace `PLAN_SHA256` below with the exact value printed
by `preview`. Choose a new workspace for this CLI run.

```sh
retro-fetcher download dmg-acid2-plan.json --workspace dmg-acid2-workspace --approve PLAN_SHA256
retro-fetcher workspace-status dmg-acid2-plan.json --workspace dmg-acid2-workspace
retro-fetcher handoff dmg-acid2-plan.json --workspace dmg-acid2-workspace
```

The CLI workspace's `verified/` folder holds the DAT-qualified sample. Keep the
original `dmg-acid2-plan.json`: a CLI single-plan run does not automatically save
a JSON plan snapshot in its workspace. Use the same input and approval to resume
after Ctrl+C. A mismatched approval is a reason to reread the plan, not to edit
the workspace marker.

## Continue with your own catalog

Use a full DAT for a complete expected catalog, or a FixDAT for the collection
gaps you intend to acquire. Restore any source settings you changed for the
sample, then configure applicable [sources](sources.md), review
the selected components, and start with a useful bounded subset. The
[batch guide](catalog-batches.md) covers several catalogs and later source
discovery; [Troubleshooting](troubleshooting.md) covers incomplete results.

Implementation references: [plan parsing](../src/plan.rs),
[GitHub release discovery](../src/github_releases.rs),
[CLI approval](../src/cli.rs), and
[desktop destination layout](../src/download/desktop_destination.rs).

If you are new to catalog metadata, read [Understanding DATs](understanding-dats.md).
For the next steps with several catalogs, see [Browse catalogs](browsing-catalogs.md)
and [Catalog batches](catalog-batches.md). The [verification explanation](verification.md)
describes what the successful result establishes.
