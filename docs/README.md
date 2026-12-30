# Retro Fetcher documentation

Retro Fetcher finds, downloads, and verifies files described by a DAT or FixDAT.
You review the sources and selected files before a run starts. The desktop app
and command line share the same Rust core, and verified files can be reviewed
for import into Retro Distro.

## Start with a small verified download

[Follow the first-download walkthrough](getting-started.md) using a small,
open-source Game Boy test program. It covers source configuration, review,
approval, verification, and the resulting folder without requiring a personal
collection.

## Choose a guide

| What you want to do | Guide |
| --- | --- |
| Install an archived build and understand where it keeps files | [Install Retro Fetcher](install.md) |
| Understand what a catalog or FixDAT describes | [Understanding DATs](understanding-dats.md) |
| Find and pick catalog metadata from the mirror | [Browse catalogs](browsing-catalogs.md) |
| Complete a first desktop or CLI download | [First verified download](getting-started.md) |
| Enable providers, choose search order, or configure a local manifest | [Configure sources](sources.md) |
| Review and download several catalogs or continue missing-source work | [Catalog batches](catalog-batches.md) |
| Understand progress, waiting and recorded outcomes | [Activity](activity.md) |
| Review torrent membership, peers, and sharing limits | [Torrents and sharing](torrent-sharing.md) |
| Understand the difference between downloaded and verified | [Verification](verification.md) |
| Look up settings, defaults, and storage | [Settings reference](settings.md) |
| Import the currently verified subset into Retro Distro | [Retro Distro Handoff](retro-distro-handoff.md) |
| Diagnose blocked review, failed transfers, recovery, or storage problems | [Troubleshooting](troubleshooting.md) |
| Look up command-line workflows and provider-specific commands | [Command-line guide](cli.md) |
| Understand the architecture and find the code to change | [Contributor workflow](contributor-workflow.md) |
| Build, package, and qualify a candidate | [Candidate build guide](candidate-build.md) |
| Check contribution and documentation requirements | [Contributing](../CONTRIBUTING.md) |
| Understand data and network boundaries | [Privacy and responsible use](responsible-use.md) |
| Find answers to common questions | [FAQ](faq.md) |

## Terms you will see

| Term | Meaning |
| --- | --- |
| **DAT** | Metadata describing expected sets and components, including file names, sizes, and hashes. It contains no game payloads. |
| **FixDAT** | A DAT describing collection gaps at the time it was created. |
| **Candidate** | A possible source found from metadata; its actual bytes still require verification. |
| **Plan** | Expected components, exact selected sources, skips, and review evidence that can be saved as portable JSON. |
| **Workspace** | The local approval, transfer state, results, and output associated with a particular run. |
| **Handoff** | A check of the current DAT-verified files for a separate Retro Distro import review. |

The [contributor workflow](contributor-workflow.md) explains how these concepts
fit together and links them to their implementation.

## Native interface and screenshot coverage

The [approved desktop layout redesign](design/2026-12-08-layout-alternatives/DESIGN.md)
is integrated. [Scoped native acceptance #204](https://github.com/zevarix/retro-fetcher/issues/204)
passed on Windows and Intel macOS. Plan has **ROM review** and **Torrent files**
tabs. Activity has **Components**, **Diagnostics** and **Torrent sharing**. Settings
has **Sources**, **Storage** and **Torrent Sharing**; Browse retains its
picked catalogs in a collapsible tray.

[Documentation and screenshot audit #211](https://github.com/zevarix/retro-fetcher/issues/211)
records the guide walkthroughs and native capture checks. Screenshot captions
identify their platform, build and relevant fixture limits; the
[capture record](screenshots/README.md) retains their exact provenance.
The redesign and documentation qualification do not establish a public release
or completion of the broader collection/provider acceptance.

The [first-candidate notes](first-release-notes.md) identify their source scope.
The [source research and qualification record](source-catalog.md) contains dated
evidence, and the design and QA directories retain implementation history. Those
records do not establish current provider availability or replace the task
guides above.

To edit or preview this documentation site, see the
[site maintenance instructions](../website/README.md). Markdown and D2 remain the
authored sources; the site renders them with Astro and Starlight.

For help, use [Discussions](https://github.com/zevarix/retro-fetcher/discussions).
For a reproducible defect, follow the [reporting checklist](troubleshooting.md#report-a-problem)
and [open an issue](https://github.com/zevarix/retro-fetcher/issues/new/choose).
