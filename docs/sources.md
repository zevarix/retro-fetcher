# Configure sources

Source settings control where Retro Fetcher looks for candidates and which
transfers this installation may use. A saved plan retains the reviewed file
identities. It does not enable a provider, install a local manifest, or carry
another installation's credentials and configuration.

Start with the [first verified download](getting-started.md) for a small complete
example. This page explains how to choose and configure sources for other runs.
The implemented catalog and settings rules live in
[sources/catalog.rs](../src/sources/catalog.rs) and
[sources/preferences.rs](../src/sources/preferences.rs).

## Choose a supported route

The defaults below apply when no source preferences file exists. Saved
preferences take precedence on an existing installation.

| Route | Default | What you configure or review |
| --- | --- | --- |
| MiNERVA No-Intro, Redump, and TOSEC | Enabled | Choose applicable catalog scopes. Search results supply torrent candidates; review their exact members before download. BitTorrent transfer must also be enabled. |
| MiNERVA custom directory | Disabled | Enable it and enter a directory scope such as `path:No-Intro/Nintendo - Game Boy`. |
| BitTorrent magnet links | Enabled | Review a v1 torrent and the selected file or files. This is the peer-transfer route for magnets and MiNERVA results; enabling it alone does not search a catalog. |
| Internet Archive user-supplied items | Disabled | Add public item IDs or item links. The item listing supplies exact paths and transfer evidence; DAT verification still checks acquired components. |
| GitHub Releases | Disabled | Add explicit public releases as `owner/repo@tag`. This adapter supports standalone assets with exact release and asset identities. |
| EdgeEmu | Disabled | Enable it, review a candidate ZIP, and complete its ZIP metadata check before approving transfer. |
| Custom HTTPS manifests | Disabled | Configure a local manifest path, stable asset identities, and exact approved HTTPS hosts as described below. |

MiNERVA discovery and BitTorrent transfer have separate responsibilities.
Finding a catalog match does not establish that peers can supply it or that its
bytes match the DAT. See [minerva.rs](../src/minerva.rs) and
[torrent.rs](../src/torrent.rs).

The app also lists evaluated sources with labels such as **Deferred**,
**Unsupported**, **Reference**, and **Transfer only**. Those entries do not imply
a working catalog adapter. For example, a qualified public file linked by
another catalog can use an existing Archive or Custom HTTPS route without that
catalog having built-in discovery. The [source research and qualification
record](source-catalog.md) preserves the evidence and its limits.

## Set up the desktop

1. Open **Settings**, then choose **Sources**.
2. Enable the supported routes you intend to use. Enter the required scopes
   using the actions below, and confirm that each entry appears in its list.
   Adding a scope and enabling its route are separate actions.
3. Put preferred providers earlier in the order by dragging their rows or
   using the move arrows. Use the **MiNERVA** group header to move its catalogs
   together. Use a catalog's own row or arrows to change its order within the
   group.
4. Choose **Save preferences** and wait for **Preferences saved** in the footer.
   The save strip then reads **No changes to save.**
5. Return to **Plan** and start a candidate search. For a new search, choose
   **Find and check torrents** when a MiNERVA scope and BitTorrent are enabled,
   or **Find candidates** otherwise. Review proposed files and any remaining
   checks before approving a download.

| Route | Enter | Apply the scope |
| --- | --- | --- |
| Internet Archive user-supplied items | An item ID or a link such as `https://archive.org/details/ITEM` | Choose **Add item**. |
| GitHub Releases | A public release in `owner/repo@tag` format | Choose **Add release**. |
| MiNERVA custom directory | A scope such as `path:No-Intro/Nintendo - Game Boy` | Choose **Set directory**. |
| Custom HTTPS manifests | The local manifest path, ID and approved hosts | Edit the local settings file using the example below, then reopen the app. |

Use a `path:<group>/<directory>` value for **Custom directory**. To search a
whole MiNERVA catalog, enable its built-in catalog row instead of entering a
bare catalog name in this field.

Typing into a scope field does not add it to the configuration. Invalid scopes
and duplicate Archive items or GitHub releases show an error and leave the
configured entries intact. Correct the field and use its add or set action
again.

Archive items and GitHub releases have their own move arrows and **Remove**
actions. Archive items can also be dragged within their list. For a configured
MiNERVA directory, **Edit** copies the scope into the field; choose **Set
directory** after changing it. **Clear directory** removes that scope without
turning off the route. Save your changes after adjusting scopes or their order.

![Intel Mac Sources settings with GitHub Releases enabled for mattcurrie/dmg-acid2 at v1.0 above the reordered MiNERVA group, and Preferences saved in the footer.](screenshots/settings-sources.png?v=0626ce50751e)

Intel macOS, light theme, development build `2b44a78`. This isolated example
enables the public sample's GitHub release and places it first. The MiNERVA
scopes are reordered but disabled. **Preferences saved** confirms the save.
[View full-size screenshot](screenshots/settings-sources.png?v=0626ce50751e) ·
[Capture provenance](screenshots/README.md#sources-and-saved-preferences)

Search order applies separately to each component, using provider order and
then the configured scope order within that provider. The first applicable
scope with a candidate or a tie determines that component's result for the
pass. A tie requires review; the app does not globally rank every provider
against every other provider. Existing exact selections stay in place during
a new search. Changing the source order affects discovery, not a frozen run's
selected files.

Ordering controls candidate choice. Discovery can load listings from other
enabled scopes before matching, so moving a provider earlier does not prevent
those lookups. Disable discovery routes you do not want queried. See
[discovery coordination](../src/discover_command.rs).

## Use the same settings in the CLI

The default preferences path is:

| Platform | Path |
| --- | --- |
| Windows | `%LOCALAPPDATA%\Retro Fetcher\sources.json` |
| macOS and Linux with `XDG_CONFIG_HOME` set | `$XDG_CONFIG_HOME/retro-fetcher/sources.json` |
| macOS and Linux otherwise | `$HOME/.config/retro-fetcher/sources.json` |

If you edit an existing settings file as JSON, keep a copy and close Retro
Fetcher first. Reopen the app afterward so it reads your changes.

Set `RETRO_FETCHER_SOURCE_PREFERENCES` to use a different file. Create that file
first. The override applies to processes launched with the variable; a desktop
app launched separately may read a different settings file.

In a POSIX shell, from the directory containing `sources.json`:

```sh
export RETRO_FETCHER_SOURCE_PREFERENCES="$PWD/sources.json"
```

In PowerShell:

```powershell
$env:RETRO_FETCHER_SOURCE_PREFERENCES = Join-Path $PWD "sources.json"
```

`discover --sources sources.json` reads that file for that discovery command.
Later commands such as `compare`, `select`, and `download` independently read the
local preferences path. The environment override keeps those operations on the
same configuration. Importing or previewing a plan does not configure its
sources. See [CLI dispatch](../src/cli.rs).

For example, these settings enable the public release used in the getting-started
walkthrough and explicitly disable the Archive route:

```json
{
  "schema_version": 1,
  "sources": [
    {
      "id": "github_releases",
      "enabled": true,
      "scope": {
        "github_releases": [
          {"repository": "mattcurrie/dmg-acid2", "tag": "v1.0"}
        ]
      }
    },
    {"id": "internet_archive_items", "enabled": false}
  ]
}
```

Use explicit entries for the routes you want to control. Existing settings files
have compatibility behavior: omitted entries use historical defaults, including
an enabled but empty Archive scope, rather than the clean-install defaults in
the table above. Saving from the desktop writes the complete source catalog and
its current toggles. A malformed existing file is reported as an error; the app
does not silently replace it with defaults.

The settings format supports up to 16 Archive items, 16 GitHub releases, and
16 local HTTPS manifests. Use unique entries with scopes matching their source
IDs. The [preferences implementation](../src/sources/preferences.rs) owns these
limits and migration rules.

## Configure a local HTTPS manifest

A manifest separates a portable file identity from the local URL used to fetch
it. Add this entry to the `sources` array in a schema-version-1 preferences file.
Replace `path` with an absolute path on your machine. Windows paths in JSON must
escape backslashes, for example `C:\\Fetcher\\homebrew.json`.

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

The corresponding `homebrew.json` contains stable asset IDs, exact filenames,
transfer sizes, SHA-256 digests, and local URLs. This example uses the same test
program as the [getting-started guide](getting-started.md):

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

Approve exact lowercase DNS hostnames for both the initial URL and any redirect.
Wildcards and credentials embedded in a URL are not accepted. Each manifest can
contain up to 1,000 files. For ZIP or 7z packages, the manifest digest identifies
the downloaded container; the DAT must independently identify the requested
member. See [https_manifest.rs](../src/https_manifest.rs) and
[verification.rs](../src/verification.rs).

A portable plan keeps the manifest ID and reviewed asset identity, while the
path, host approvals, and URL remain local. A recipient must configure the
matching local manifest before downloading. A temporary URL can be refreshed
locally while preserving the approved file identity. Changing the asset ID,
name, size, or digest requires a new review; it cannot silently change the
approved transfer.

### Check the manifest configuration

To try the manifest example, use `dmg-acid2.dat` from the
[first verified download](getting-started.md#1-create-the-sample-dat). Enable
Custom HTTPS and disable other discovery routes in the same `sources.json`
so the sample is found through this manifest. Set
`RETRO_FETCHER_SOURCE_PREFERENCES` as shown above, then run:

```sh
retro-fetcher discover --dat dmg-acid2.dat --sources sources.json --save manifest-review.json
retro-fetcher preview manifest-review.json
retro-fetcher compare manifest-review.json 1
```

Confirm that the reviewed source identifies manifest `public-homebrew`, asset
`dmg-acid2`, the 32,768-byte file and its expected SHA-256. These commands review
the candidate; downloading and DAT verification still follow the
[CLI approval workflow](cli.md).

Read any source diagnostics as well as the resulting candidate. A missing or
invalid manifest is reported as unavailable. If no selected scope can be read,
discovery fails without saving a new candidate plan. If another scope is
readable, discovery can save a plan with unresolved rows while retaining that
diagnostic. Correct the local configuration and review again before approving
a download.

## Diagnose source configuration problems

| Message or symptom | Check next |
| --- | --- |
| Discovery found a file, but download says the source is disabled | Confirm that discovery and download read the same preferences file and that the transfer route is enabled. For MiNERVA, also check BitTorrent. |
| No configured sources are available | Check both enablement and scope. An enabled Archive, GitHub, or Custom HTTPS route needs configured entries. |
| A saved source needs access or cannot be checked | Inspect the reported listing problem. The built-in public-file adapters do not supply browser sessions or account-backed access. A temporary check failure does not prove the saved file changed. |
| The current listing does not confirm the saved identity | Review the changed or missing file. Choose a replacement through a new reviewed plan instead of editing an approved workspace. |
| A local HTTPS manifest is missing or its asset changed | Restore the matching local configuration or review the new identity. Keep temporary URLs and any private access information out of shared plans and reports. |
| Preferences cannot be read or saved | Check the reported file and JSON error. Keep a copy before editing; another process changing the file can also prevent a stale save. |

These states come from [source review](../src/sources.rs),
[preferences](../src/sources/preferences.rs), and the provider adapters. See
[Troubleshooting](troubleshooting.md) for transfer recovery and verification
failures, and the [contributor workflow](contributor-workflow.md) for the code
responsible for each stage.

For a compact list of settings and defaults, see the [Settings reference](settings.md).
Review [Torrent sharing](torrent-sharing.md) before approving peer transfers.

