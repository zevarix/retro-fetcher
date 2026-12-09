# Install Retro Fetcher

Use these instructions for a packaged candidate. Check that candidate's
qualification record for available downloads and tested platforms. To make a
package from source, follow
[Build and check a candidate](https://github.com/zevarix/retro-fetcher/blob/main/docs/candidate-build.md).

Receive the archive and its `.sha256` file together, and keep them in the same
directory. Verify the archive before extracting it. `VERSION.json` inside the
versioned package folder records the app version, exact Git revision, target
architecture, and executable checksums. Keep that identity when reporting a
problem or comparing builds.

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

Open the versioned package folder inside `retro-fetcher-install` and double-click
`retro-fetcher-desktop.exe`. For the CLI, open PowerShell in that same folder and
run `./retro-fetcher.exe --help`.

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

Open the versioned package folder inside `retro-fetcher-install` in a terminal.
Run `./retro-fetcher --help` for the CLI or `./retro-fetcher-desktop` for the
graphical app. The desktop uses an X11 or Wayland session, a working Vulkan
driver, and the system Fontconfig, XCB, Wayland, and XKB libraries. Its open and save dialogs also
need XDG Desktop Portal with an active file chooser backend. An existing
desktop environment may provide it. On minimal Ubuntu sessions, use
`xdg-desktop-portal` with `xdg-desktop-portal-gtk`.

To create or replace a per-user application-menu installation, run these commands
from the extracted package folder. Keep the original extracted folder if you need
to return to that build. The desktop session needs `~/.local/bin` on its `PATH`.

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

Open the versioned package folder inside `retro-fetcher-install`, then open
`Retro Fetcher.app` in Finder. From Terminal in that package folder, use
`./retro-fetcher --help` for the CLI. Both `open "Retro Fetcher.app"`
and `./retro-fetcher-desktop` launch the graphical app. Desktop use requires a
logged-in macOS desktop session with Metal support.

## Local files

Keep the installed program separate from its download destinations and settings:

| Files | Purpose |
| --- | --- |
| Extracted package folder | One particular build, its executables, and `VERSION.json`. Extract each build into its own folder. |
| Desktop download folder | Choose a writable folder, including a populated folder or one used by earlier runs. Fetcher checks the proposed output paths and preserves unrelated files. Each run keeps its recovery state under hidden `.retro-fetcher/` storage. |
| CLI workspace | The explicit `--workspace` directory retains the run's cache, results, and output. Keep the original reviewed plan for CLI single-plan runs. |
| Source preferences | Installation-local source enablement, priority, scopes, and sharing settings. Plans do not carry these settings. |

To resume an existing desktop run, reopen its download folder and choose the
intended saved run if several share the folder. Keep its private state and
completed files together. A different reviewed run can use the same destination
when its proposed output paths are compatible; its approval and recovery state
remain separate. Use the folder returned by Handoff as the source for a reviewed
Retro Distro import.

Source preferences are stored in `%LOCALAPPDATA%\Retro Fetcher\sources.json` on
Windows. On Linux and macOS they use
`$XDG_CONFIG_HOME/retro-fetcher/sources.json`, or
`~/.config/retro-fetcher/sources.json` when `XDG_CONFIG_HOME` is unset.
`RETRO_FETCHER_SOURCE_PREFERENCES` selects a separate settings file, which is
useful for an isolated trial. Set it in the environment of the process you launch;
a different launch environment may resolve a different preferences file.

See the [Retro Fetcher project guide](https://github.com/zevarix/retro-fetcher#readme)
for source selection, plan review and sharing, and the Retro Distro handoff.

## Update or remove a candidate

The installation described here uses a versioned extracted package, not a
collection migration. Before updating, finish or stop active work and inspect
any separate sharing jobs. Preserve your saved plans, source preferences,
download folders and complete workspaces.

Verify the new package and extract it into a different folder. Check its
VERSION.json and qualification record. Launch the new executable or app
bundle and check the expected settings and saved work before using it for a
new approved run. Keep the previous package available if you need to return
to that build. Do not assume every saved-state format can be opened by an
older version; consult the candidate notes before a downgrade.

If you used the Linux application-menu commands above, update the per-user
launcher, executable and icon from the intended extracted package. To remove
that menu installation, remove only the installed launcher, icon and
executable you installed for Retro Fetcher. Leave unrelated application
files intact.

To remove an extracted candidate, close its app and any active work first,
then remove only the known package folder. Remove a shortcut you created
for that build if it is no longer needed. Do not remove the download
destination, hidden .retro-fetcher workspace or source preferences as an
unintended part of uninstalling the app. If you want to reclaim transfer-cache
space, use the [reviewed Storage workflow](troubleshooting.md#inspect-storage-before-removing-cache).
