# Settings reference

Settings control the current installation. They are not part of a portable
plan's approved source identities. Open **Settings** and choose **Sources**,
**Storage**, or **Torrent Sharing**. The tabs retain preference drafts when you
switch between them. **Save preferences** saves the shared Sources and Torrent
Sharing draft; it does not apply a pending Storage removal review. Storage has
its own inspection and explicit removal actions.

## Sources

| Setting | Clean-install default | Purpose |
| --- | --- | --- |
| BitTorrent magnet links | Enabled | Permit the peer transfer route used for reviewed magnets and MiNERVA candidates. |
| MiNERVA No-Intro, Redump and TOSEC | Enabled | Discover candidates from their applicable catalog scopes. |
| MiNERVA custom directory | Disabled | Search a specific configured directory scope. |
| Internet Archive user-supplied items | Disabled | Review files from configured public items. |
| GitHub Releases | Disabled | Review standalone assets from explicitly configured public releases. |
| EdgeEmu | Disabled | Review supported ZIP candidates. |
| Custom HTTPS manifests | Disabled | Use locally configured manifest identities and approved hosts. |
| Source priority | Built-in catalog order | For each component, use the first applicable route with a match or a tie that requires review. |

Enable only the routes you intend to use. Source priority and scopes affect
new discovery; they do not replace the reviewed source in a saved approval.
Unsupported, deferred and reference entries do not become working adapters
merely because they appear in the list.

Use **Up** and **Down** to change search priority. Moving the MiNERVA group
moves all its catalogs together. Its individual rows reorder within the group.
You can configure a disabled source while leaving its switch off. **Custom
HTTPS manifests** shows the local preferences file to edit after quitting the
app. Reopen Retro Fetcher to load the file.

Use **Save preferences** after changes. Existing saved settings, including
legacy compatibility behavior, take precedence over clean-install defaults.
The [source configuration guide](sources.md) describes scope fields,
local JSON and CLI configuration.

## Torrent Sharing

**Maximum upload rate (KiB/s)** accepts a positive whole number. **Stop
sharing at upload ratio** accepts a positive ratio with up to three decimal
places. Both limits are uncapped by default. A blank field leaves that limit
uncapped. Choose **Save preferences** to apply the limits. Select **Download
only** during review to grant no new sharing approval for that run.

See [Torrent sharing](torrent-sharing.md#choose-sharing-limits) for how
the settings relate to upload behavior and the separate sharing controls.

## Storage

Storage inspects one saved run and lets you review its eligible cache before
removal. Use **Inspect this folder** for the current or last download folder,
or **Choose folder to inspect…** for another folder. Inspection leaves your
download destination unchanged. Select the intended saved run if several
share a folder. Check the selected folder, workspace path and run summary.
Inspection and removal review apply to that run's workspace, preserving
neighboring runs and unrelated files. Canceling the run chooser retains the
previous review. Storage distinguishes completed-cache candidates, incomplete
discard candidates and protected or retained files.

- Choose **Review completed cache…** to inspect eligible completed
  transfer-cache files.
- Choose **Review incomplete discard…** only if you accept losing eligible
  partial transfer progress. It also includes completed-cache candidates.
- Choose **Remove reviewed files** only after the current candidates and
  consequences match your intent.
- Use **Back to inspection** to leave a removal review without removing files,
  or **Inspect again** after an operation to see the current inventory.

Storage has its own review and apply actions, independent of saving source
preferences. Do not manually remove the hidden workspace just to reclaim
space. Follow [the Storage recovery guide](troubleshooting.md#inspect-storage-before-removing-cache)
for active-work and current-file safety checks.

## Location and persistence

| Platform | Source preferences |
| --- | --- |
| Windows | %LOCALAPPDATA%/Retro Fetcher/sources.json |
| macOS and Linux | $XDG_CONFIG_HOME/retro-fetcher/sources.json, or ~/.config/retro-fetcher/sources.json when XDG_CONFIG_HOME is unset |

An explicit RETRO_FETCHER_SOURCE_PREFERENCES environment variable selects a
different settings file for the process launched with it. A terminal and a
separately launched desktop app can therefore use different settings. Make
a copy before editing JSON; malformed settings are reported rather than
silently replaced with defaults.

Separate your installed program, local preferences, saved plans, and run
workspaces. See [Local files](install.md#local-files) and
[updating or removing a candidate](install.md#update-or-remove-a-candidate).

Source reference: [preferences](../src/sources/preferences.rs),
[Settings presentation](../gui/src/window/sources.rs),
[sharing fields](../gui/src/window/sources/sharing.rs), and
[Storage controls](../gui/src/window/storage.rs).
