# Build and check a candidate

This guide produces a local archive from an exact reviewed commit. Candidate
packaging, native qualification, and release publication are separate steps.
Use [Install Retro Fetcher](install.md) to check and run an archive you already
have.

## Prerequisites

Build from a clean checkout at the exact commit under review. The packager uses
Git, Python 3.12 or newer, and an installed, versioned Rust toolchain selected
through `rustup`. The desktop crate's minimum is Rust **1.100**, declared in
[gui/Cargo.toml](../gui/Cargo.toml). The examples below use `1.100.1`; replace it
with the exact installed version used to check your candidate. The target is
native to the build host. Windows requires the
MSVC Rust target, the Visual Studio Desktop development with C++ workload, and
a Windows SDK. Linux uses the GNU Rust target, a C compiler/linker, and GNU
`readelf` from binutils. The Linux packager reads the built executable's
glibc symbol requirements for `VERSION.json`. Install the
[Linux desktop development dependencies](../README.md#desktop) before building.
macOS uses the macOS SDK supplied by Xcode or the Xcode Command Line Tools.
The desktop binary uses the approved artwork in the Dock, including when run
directly with Cargo. For private previews and distribution, use the packaged
`Retro Fetcher.app` so Finder can read its icon from the bundle. The packager
generates `Contents/Resources/RetroFetcher.icns` with macOS's `sips` and
`iconutil` and references it in `Contents/Info.plist`. Verify both before
signing and launching the preview. Use the same builder OS, native tools,
Rust, and Python when checking reproducibility.

## Package the reviewed revision

The script requires the requested commit to equal `HEAD` and rejects staged,
unstaged, or untracked changes. Use a separate clean checkout when other work is
in progress. The output directory must be new, outside the checkout, and under
an existing parent directory.

On x64 Windows, with the reviewed commit checked out, run this in the repository
root. Use the exact Rust toolchain used in the candidate review.

```powershell
$revision = git rev-parse HEAD
py -3.12 tools/package-candidate.py --revision $revision --toolchain 1.100.1 --output ../retro-fetcher-windows-candidate
```

On x86-64 Linux, with the same reviewed commit checked out, run this in the
repository root.

```sh
revision=$(git rev-parse HEAD)
python3 tools/package-candidate.py --revision "$revision" --toolchain 1.100.1 --output ../retro-fetcher-linux-candidate
```

On macOS, run the packager on the target architecture with the installed
versioned Rust toolchain you reviewed. The script builds local candidates.
Signing and notarization are separate release steps. For example, with Rust
1.100.1 installed:

```sh
revision=$(git rev-parse HEAD)
python3.12 tools/package-candidate.py --revision "$revision" --toolchain 1.100.1 --output ../retro-fetcher-macos-candidate
```

Use a new output directory outside the checkout for each run. The script builds
with `Cargo.lock` from a fresh Git archive and a fresh Cargo target directory.
It remaps source and Cargo paths, strips symbols, and writes ordered archives
with fixed timestamps. Each archive contains the desktop app and CLI.
Unix archives preserve executable
permissions for the packaged binaries. All archives include
`INSTALL.md`, `LICENSE`, `VERSION.json`, and a dependency license inventory with
the notices available in the locked Cargo sources. The archive's `.sha256` file
uses the archive filename. Keep it alongside the archive.

The implementation and supported native target names are in
[tools/package-candidate.py](../tools/package-candidate.py). Use its `--help`
output to inspect the arguments without building a package.

## Qualification evidence

1. Run the [repository checks](../CONTRIBUTING.md), including the explicit desktop
   package checks. The default test command at the workspace root covers only the
   core/CLI package. Record the reviewed Git commit, Rust Coding Standards revision, native
   target, toolchain, and commands run.
2. Package the same commit a second time with the same tools. Compare the
   archive SHA-256 and `VERSION.json` entries. Record the actual builder OS,
   native tool versions, and hashes. For Linux, record the glibc requirements
   for both executables and the builder's zlib version from `VERSION.json`.
   For macOS, record the native architecture, builder OS, SDK, and zlib version.
   Run the extracted CLI and launch the desktop from the extracted archive.
3. Follow [the install instructions](install.md) on each platform being qualified,
   using its documented runtime and graphical session. Open the extracted
   desktop application, record the default source state, save updated preferences,
   then exit and reopen to confirm they persist. Record the OS version,
   architecture, package checksum, and any platform-specific runtime dependencies.
   Use a new profile or a fresh `RETRO_FETCHER_SOURCE_PREFERENCES` filename to
   isolate an existing system. A build for one architecture does not qualify
   another architecture.
4. On an independent CLI installation, verify and extract its archive, then
   run `retro-fetcher --version` from the extracted folder. Reopen the exact
   same reviewed plan and use its SHA-256 to run it in a new workspace. Compare
   file paths, SHA-256 values, and verification outcomes with the desktop run.

Use controlled content you are authorized to download, such as the
[verified sample](getting-started.md). Record the actual outcomes
and remaining failures. For desktop changes, follow the affected issue's native
acceptance scope, including recovery and keyboard interactions where relevant.
The [approved layout design](design/2026-12-08-layout-alternatives/DESIGN.md) is a
design reference; screenshots and observations in a qualification record must
identify the actual executable and platform checked.
