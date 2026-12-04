# Install Retro Fetcher

Download or receive the archive and its `.sha256` file together. Keep them in
the same directory. Verify the archive before extracting it. `VERSION.json`
inside the archive records the app version, exact Git revision, and executable
checksums.

## Windows 11 on x64

Use the `x86_64-pc-windows-msvc` ZIP. Install or update the
[Microsoft Visual C++ v14 Redistributable for x64](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist/)
if your system needs that runtime. Desktop use requires an interactive Windows
session with working graphics drivers.

From PowerShell in the download folder, use the actual ZIP filename in place of
`retro-fetcher-candidate.zip`.

```powershell
$archive = 'retro-fetcher-candidate.zip'
$expected = (Get-Content -LiteralPath "$archive.sha256" -Raw).Split(' ')[0]
if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ne $expected) {
    throw 'Retro Fetcher archive checksum differs'
}
if (Test-Path -LiteralPath .\retro-fetcher-install) {
    throw 'Choose a new installation folder'
}
Expand-Archive -LiteralPath $archive -DestinationPath .\retro-fetcher-install
```

Open the extracted folder and double-click `retro-fetcher-desktop.exe`. For the
CLI, open PowerShell in the same folder and run `./retro-fetcher.exe --help`.

## Linux on x86-64

Use the `x86_64-unknown-linux-gnu` archive on a distribution with
`libgcc_s.so.1` and at least the glibc version recorded as `glibc_minimum` in
the archive's `VERSION.json`. The `glibc_minimum_by_binary` entry records each
executable's requirement for installations that only run one of them. These
requirements come from imported symbols and can vary with the builder.
Replace `retro-fetcher-candidate.tar.gz` with the actual filename.

```sh
archive=retro-fetcher-candidate.tar.gz
sha256sum --check "$archive.sha256" && mkdir retro-fetcher-install && \
  tar -xzf "$archive" -C retro-fetcher-install
```

Open the extracted package folder in a terminal. Run `./retro-fetcher --help`
for the CLI or `./retro-fetcher-desktop` for the graphical app. The desktop
uses an X11 or Wayland session, a working Vulkan driver, and the system
Fontconfig, XCB, Wayland, and XKB libraries. Its open and save dialogs also
need XDG Desktop Portal with an active file chooser backend. An existing
desktop environment may provide it. On minimal Ubuntu sessions, use
`xdg-desktop-portal` with `xdg-desktop-portal-gtk`.

To add Retro Fetcher to your application menu, run these commands from the
extracted package folder. The desktop session needs `~/.local/bin` on its
`PATH`.

```sh
retro_fetcher_data_dir=${XDG_DATA_HOME:-"$HOME/.local/share"}
install -Dm755 retro-fetcher-desktop "$HOME/.local/bin/retro-fetcher-desktop"
install -Dm644 com.retrodistro.retrofetcher.desktop \
  "$retro_fetcher_data_dir/applications/com.retrodistro.retrofetcher.desktop"
install -Dm644 com.retrodistro.retrofetcher.png \
  "$retro_fetcher_data_dir/icons/hicolor/256x256/apps/com.retrodistro.retrofetcher.png"
```

## macOS

Use the `x86_64-apple-darwin` tarball on an Intel Mac or the
`aarch64-apple-darwin` tarball on Apple Silicon. The archive contains the CLI and
`Retro Fetcher.app`. `VERSION.json` records the builder's macOS version and SDK.

From Terminal, set `archive` to the candidate filename and verify and extract it
into a new folder.

```sh
archive=retro-fetcher-candidate.tar.gz
shasum -a 256 -c "$archive.sha256" && mkdir retro-fetcher-install && \
  tar -xzf "$archive" -C retro-fetcher-install
```

Open the extracted `Retro Fetcher.app` in Finder. From Terminal in the package
folder, use `./retro-fetcher --help` for the CLI. Both `open "Retro Fetcher.app"`
and `./retro-fetcher-desktop` launch the graphical app. Desktop use requires a
logged-in macOS desktop session with Metal support.

## Local files

Extract each build into its own folder. Choose a separate, writable workspace
per download job. Keep the reviewed plan and workspace together for Resume.
Source preferences are stored separately in `%LOCALAPPDATA%\Retro Fetcher\sources.json`
on Windows or `$XDG_CONFIG_HOME/retro-fetcher/sources.json` on Linux and macOS.
On Linux and macOS it defaults to `~/.config/retro-fetcher/sources.json` when
`XDG_CONFIG_HOME` is unset. `RETRO_FETCHER_SOURCE_PREFERENCES` can select a
separate settings file.

See the [Retro Fetcher project guide](https://github.com/zevarix/retro-fetcher#readme)
for source selection, plan review and sharing, and the Retro Distro handoff.
