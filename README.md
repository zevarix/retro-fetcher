# Retro Fetcher

Retro Fetcher is a free, open-source Rust app for finding, downloading, and
verifying missing files in retro game collections. Its native desktop app and
CLI share a core that takes DAT or FixDAT metadata through source review,
approved downloads, recovery, and byte verification.

Built-in adapters handle provider-specific catalogs, identifiers, and transfer
rules. Retro Fetcher opens Retro Distro FixDAT exports and prepares verified
files for a separate, reviewed import into Retro Distro.

[Website](https://retrofetcher.com/) ·
[Documentation](https://retrofetcher.com/docs/) ·
[First verified download](docs/getting-started.md) ·
[Install](docs/install.md) ·
[Discussions](https://github.com/zevarix/retro-fetcher/discussions) ·
[Report an issue](https://github.com/zevarix/retro-fetcher/issues/new/choose)

## Start here

| Goal | Guide |
| --- | --- |
| Try a small complete desktop or CLI run | [First verified download](docs/getting-started.md) |
| Understand DATs, FixDATs and regions | [Understanding DATs](docs/understanding-dats.md) |
| Find and pick catalogs | [Browse catalogs](docs/browsing-catalogs.md) |
| Enable sources and set search order | [Configure sources](docs/sources.md) |
| Download several catalogs or continue missing-source work | [Catalog batches](docs/catalog-batches.md) |
| Use the verified results in Retro Distro | [Handoff](docs/retro-distro-handoff.md) |
| Understand progress and sharing | [Activity](docs/activity.md) · [Torrents and sharing](docs/torrent-sharing.md) |
| Diagnose a blocked or incomplete run | [Troubleshooting](docs/troubleshooting.md) |
| Use command-line provider and recovery operations | [CLI workflows](docs/cli.md) |
| Understand the code before contributing | [Contributor workflow](docs/contributor-workflow.md) |

The approved desktop redesign is integrated and has passed scoped Windows and
Intel Mac native acceptance. The [documentation audit](https://github.com/zevarix/retro-fetcher/issues/211)
tracks the remaining walkthrough checks and native screenshots. Broader
collection and provider acceptance remains separate; see the
[development-candidate notes](docs/first-release-notes.md).

## Try a verified download

The [dmg-acid2 walkthrough](docs/getting-started.md) uses an open-source test
program to demonstrate one reviewed download and a **1 verified, 0 remaining**
Handoff result. It includes the sample DAT, desktop steps, and CLI commands.
Desktop plan export is optional.

## Development

Use stable Rust that satisfies the manifests; the desktop currently requires
Rust 1.100 or later. To inspect a DAT and save a new plan from the repository root:

```sh
cargo run --locked -- preview-dat collection.dat
cargo run --locked -- plan collection.dat plan.json
cargo run --locked -- preview plan.json
```

See [Contributing](CONTRIBUTING.md) for core and explicit desktop checks, and
[Build and check a candidate](docs/candidate-build.md) for packaging and native
qualification. Root Cargo defaults do not include the desktop crate.

## Desktop

Build from source with the native prerequisites for your platform:

- **Windows:** the MSVC Rust toolchain and Visual Studio desktop C++ workload.
- **macOS:** the macOS SDK from Xcode or the Xcode Command Line Tools.
- **Linux:** a C toolchain, Fontconfig, XCB, Wayland, and XKB development libraries,
  plus a Vulkan driver. On Ubuntu 26.04, the development packages are
  `build-essential`, `pkg-config`, `libfontconfig-dev`, `libwayland-dev`,
  `libxcb1-dev`, `libxcb-shape0-dev`, `libxcb-xfixes0-dev`, `libxcb-xinput-dev`,
  `libxcb-xkb-dev`, `libxkbcommon-dev`, and `libxkbcommon-x11-dev`.

Run from a graphical session:

```sh
cargo run --locked -p retro-fetcher-desktop
```

Linux native file dialogs use the XDG Desktop Portal with a file-chooser backend,
for example `xdg-desktop-portal` and `xdg-desktop-portal-gtk` on a minimal Ubuntu
session. An existing desktop environment may supply its own backend.

## Documentation development

The canonical [documentation overview source](docs/README.md) remains in this repository.

The [Astro/Starlight site](website/README.md) renders maintained Markdown from
`docs/` and `CONTRIBUTING.md`. Edit those sources rather than generated site
pages. The [workflow diagram](docs/diagrams/contributor-workflow.svg) is generated
from its checked-in [D2 source](docs/diagrams/contributor-workflow.d2).

Historical [source qualification](docs/source-catalog.md), design studies, and
native QA receipts remain in the repository with their evidence boundaries.
They do not establish live provider availability.

## Sponsorship

You can support ongoing development, maintenance, testing, and documentation
through [GitHub Sponsors](https://github.com/sponsors/zevarix).

## Project references

- [First candidate notes](docs/first-release-notes.md)
- [Workflow design](docs/superpowers/specs/2026-12-02-retro-fetcher-design.md)
- [Contributor guidance](CONTRIBUTING.md)
- [Security policy](SECURITY.md)
- [License](LICENSE)
