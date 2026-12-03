# Sources for the first public release

Reviewed on 2026-12-03 UTC for [issue #9](https://github.com/zevarix/retro-fetcher/issues/9). An HTTP response establishes whether a catalog page or API was reachable from the test environment. Transfer availability, content authorization, and Retro Fetcher support each require separate evidence. Where a transfer has not been qualified, formats and delivery details describe published documentation or the comparison tools' expectations.

## Release eligibility

- **Supported today** — Public, user-selected Internet Archive items. Discovery uses exact item listings and verification supports raw files and requested members in supported ZIP and 7z packages. General and system-targeted item suggestions use the same file listings after the user chooses an item. Direct item and file URLs are tracked in [#13](https://github.com/zevarix/retro-fetcher/issues/13).
- **Eligible for implementation** — Public GitHub release assets from an explicitly enabled upstream repository. Listing, transfer, and independent byte verification passed for one authorized raw Game Boy ROM. Keep the source disabled until [#10](https://github.com/zevarix/retro-fetcher/issues/10) and [#15](https://github.com/zevarix/retro-fetcher/issues/15) deliver and test this route in the shared app. The sample qualifies the transport and matching evidence. It grants eligibility only to scopes and assets the user is authorized to retrieve.
- The first-release routes described above use HTTPS from one installed application and need no account, token, external downloader, debrid subscription, or torrent client. Restricted items and private repositories require separate qualification with credentials kept local. Reviewed plans carry stable file locators and verification evidence. Credentials, temporary access links, and download state stay local.

See [the approved design](superpowers/specs/2026-12-02-retro-fetcher-design.md) and [the current CLI and desktop workflow](../README.md). The comparison baseline is [ROM Downloader's source registry][registry] at `28ad44a59f16c6d3295c31f43e3c0c9d810183cb`, including its [legacy gateway][legacy], [system groups and mappings][groups], [custom-source parser][custom], [provider scrapers][scrapers], and [RomGoGetter's source documentation][romgogetter].

## Internet Archive

Internet Archive [item search][ia-search] finds item-level metadata. Its [metadata API][ia-metadata] supplies exact file listings, and the [download interface][ia-download] fetches listed paths. On the review date, the search API returned the exact item ID `240p_Test_Suite_v1.07_by_Artemio_Ua_PD` and [its file listing][ia-sample] contained the raw `240p_Test_Suite_v1.07_by_Artemio_Urbina_PD.bin` entry with 262,144 bytes and MD5 `46e3997a8fb86634a2091df467295e79`. This was a listing check. Public items vary by uploader, system, license, package format, and file restrictions.

| Source | Availability and coverage | Discovery, transfer, access, and formats | Sources screen |
| --- | --- | --- | --- |
| [Internet Archive general search][ia-search] | Public search responded. Coverage spans Archive software across systems and depends on item metadata. | Search for candidate items, then choose an item, read its JSON listing, and download the exact file over HTTPS. Public files require no login. File formats depend on the item. The transfer path supports raw files and supported ZIP and 7z packages. | **Item suggestions** — Use Suggest items in Plan to review a public listing before searching its files. |
| [Internet Archive targeted system catalogs][groups] | Comparator scope includes named PlayStation, PlayStation 2 and 3, No-Intro and Redump items, among others. Availability and coverage are per item. The comparison mapping has not been qualified as a default catalog. | Use system-scoped item suggestions or explicit item IDs, then the same Archive listing and HTTPS file transfer. Use authorized public files with listed sizes and MD5. Raw files and supported ZIP and 7z packages use the same transfer path. | **Item suggestions** — Suggest items in Plan uses the DAT catalog and system terms. Review the selected public item before searching. |
| [Internet Archive user-supplied items][ia-metadata] | Built-in and available for reachable public items. Coverage is the files in each item the user chooses. | Enter exact item IDs in source settings. Review the chosen file before HTTPS transfer. Public files need no login. At the reviewed baseline a listed size and MD5 are required for transfer, and a strong ETag is required to resume a partial. Raw files and requested ZIP or 7z members must independently satisfy the DAT. | **Supported** — Search and download authorized files from public items you specify. |

## Comparison catalogs

The names and candidate methods below follow the [registry][registry] and [scrapers][scrapers]. Each listed disposition applies to Retro Fetcher. A provider that lists a system may offer only part of its catalog for public transfer. The checks queried public catalogs or documentation without requesting any commercial collection payloads.

| Source | Availability and coverage | Discovery, transfer, access, and formats | Sources screen |
| --- | --- | --- | --- |
| [PlanetEmu][planetemu] | Home and FAQ returned 200. The comparator's bare `/roms/` path returned 404. Lists console, handheld, arcade, and home computer systems, including NES, MAME, and Amiga. | System/category pages. Comparator reports a browser-style form POST for transfers. The provider [FAQ][planetemu-faq] describes download restrictions and challenges. ZIP is the comparator's expected package, with no authorized transfer sample. | **Deferred** — Provider download controls and an authorized package still need qualification. |
| [RomHustler][romhustler] | Public index returned 200. Covers consoles and handhelds across Nintendo, Sega, Sony and others, plus MAME, Neo Geo and TeknoParrot. | Paginated system lists and title pages, then a site download link. The comparator reports limited guest access. The provider exposes account options. ZIP is the comparator's expected package, with guest limits and actual packaging unverified. | **Deferred** — Guest transfer and an authorized ZIP still need qualification. |
| [CoolROM][coolrom] | The registry's Australian domain redirected to `coolrom.com`. Its ROM index returned 200 and listed Atari, arcade, Sega, Sony and Xbox systems. | System and game pages, then comparator-reported tokenized HTTPS downloads. The site also offers account options. ZIP is the comparator's expected package. Token and other access requirements need verification with an authorized file. | **Deferred** — Provider tokens and an authorized download still need qualification. |
| [RomsXISOs][romsxisos] | GitHub Pages index returned 200. Covers Atari, arcade, Nintendo, Sega, and other cartridge, disc and computer systems. Availability depends on the linked host. | Comparator parses per-system JavaScript listings and follows third-party or direct HTTPS links. File sharing permissions and quotas can vary by host, including Google Drive. Listed items are ROMs or disc images. ZIP is a comparator fallback name and the actual wrapper depends on the link. | **Deferred** — Linked hosts, packaging, and an authorized download still need qualification. |
| [NoPayStation][nopaystation] | Provider FAQ returned 200. It documents Vita, PlayStation Mobile, PSP, PSX, and PS3. The site also advertises PS2 package links. | Public TSV indexes point to PlayStation-hosted PKG packages. The provider documents system-specific licensing and unpacking requirements, including zRIF and RAP. A listing or title download URL does not establish the user's entitlement. | **Unsupported** — The catalog requires a PlayStation package and entitlement workflow outside the supported DAT path. |
| [hShop][hshop] | Provider documentation returned 200. Covers 3DS-family software, including games, updates, DLC, and other categories. | Browse or search the catalog. Provider documents direct CIA links, QR codes, and its 3hs installation client. Direct links may expire and on-device installation has separate requirements. CIA packages require a distinct format and an authorized sample. | **Unsupported** — 3DS CIA packages and the provider's installation workflow fall outside the supported DAT path. |
| [Vimm's Lair][vimm] | The Vault returned 200 and listed Atari, Nintendo, Sega, Sony and Xbox systems among others. Availability is title-specific. | System/title search and a media selection form. Comparator submits the form and honors the returned filename. Access and package format depend on the title and media variant, and neither was verified for an authorized sample. | **Deferred** — Selectable media and an authorized transfer still need qualification. |
| [LoLROMs][lolroms] | Direct catalog request returned 403. The indexed upstream catalog shows computers, arcade, consoles and handhelds. | Directory search/listing and HTTPS transfer are reported by the comparator. The direct check was blocked. The comparator documents GBA deliveries in 7z. Retro Fetcher can verify members using the supported 7z codecs, while this provider's packages and transfer route still need qualification. Other formats vary by system. | **Unavailable in our check** — Access to the catalog was blocked. |
| [RetroGameSets][retrogamesets] | Catalog returned 200 and listed many arcade, computer and console collections, including Nintendo, Sega and Sony. | Search packs or use the comparator's parsed JSON metadata. The provider advertises 1fichier and other hosts. Pack formats vary and actual packaging is unverified. HTTPS transfer access follows the selected host's policy. | **Deferred** — This catalog needs a qualified file host route and an authorized pack. |
| [StartGame][startgame] | Direct request returned 503. The indexed upstream catalog describes No-Intro and Redump sets for multiple systems. | Comparator follows system pages to 1fichier and skips listings that redirect to sign-in. ZIP is an inferred comparator package name. Current catalog access, hosted transfer, and actual packaging are unverified. | **Unavailable in our check** — The catalog returned a service error. Hosted transfer also needs qualification. |
| [EdgeEmu][edgeemu] | Site returned 200. Provider describes cartridge sets and one-game-one-ROM subsets for disc systems. | System browse and site search, then comparator-reported direct HTTPS. The provider describes download limits. ZIP or other system-dependent archives/images are candidate formats. Guest access and exact packaging of an authorized sample are unverified. | **Deferred** — Provider limits and an authorized file transfer still need qualification. |

## MiNERVA, Myrient, and hosted transfer gateways

[MiNERVA's FAQ][minerva-faq] documents public browse and search followed by torrents. The web listing is metadata. File transfer needs BitTorrent, selected torrent members, and reachable peers. The comparator can use `aria2c` or `libtorrent`. A one-installation Retro Fetcher route would require a bundled or native transport, approved peer networking and upload behavior, and verification against the DAT after transfer.

| Source | Availability and coverage | Discovery, transfer, access, and formats | Sources screen |
| --- | --- | --- | --- |
| [MiNERVA No-Intro][minerva-nointro] | Public directory returned 200. System folders include cartridge and other No-Intro media such as tape and flux captures. | System directory or site search, with system torrents for payload transfer. Public listing needs no account. The Game Boy listing showed ZIPs. Payload formats vary by system and require independent DAT verification. | **Deferred** — This catalog uses BitTorrent and needs a qualified built-in transfer. |
| [MiNERVA Redump][minerva-redump] | Public directory returned 200. Covers optical media and related subchannel data across console and computer systems. | System folders or search and a system torrent. Public listing needs no account. The Sony PlayStation listing showed ZIPs. Disc images, associated files, and compressed packages depend on the torrent. | **Deferred** — Disc set torrents need a qualified built-in transfer. |
| [MiNERVA TOSEC][minerva-tosec] | Public directory returned 200. Covers vendor and platform groups including historical computer formats. | Browse vendor and nested system directories or search. Comparator expects vendor torrents and nested member paths. Public listing needs no account. Formats follow the platform and can include archived disk, tape, or cartridge images. | **Deferred** — Vendor torrents and nested files need a qualified built-in transfer. |
| [MiNERVA custom catalog scopes][minerva] | Public root and documented browse/search are available. Coverage depends on the supplied directory or collection. | Comparator accepts custom browse paths, including narrower No-Intro, Redump and TOSEC paths. Transfer inherits the torrent and peer requirements. The file and package formats depend on the selected torrent member. | **Deferred** — Custom MiNERVA scopes use the same pending BitTorrent transport. |
| [Myrient HTTP][myrient] | Provider reports shutdown on 2026-03-31. The remaining status page returned 200. The former site covered No-Intro, Redump, TOSEC, and other organized collections. | Formerly HTTP(S) directory listing and direct file transfer, typically archive or disc packages by collection. The retired route has no current download access. | **Retired** — Myrient ended its HTTP download service on 2026-03-31. |
| [1fichier legacy gateway][fichier] | Host homepage and public API documentation were blocked in the direct check. Catalogs can link to it. It hosts files and has no system catalog of its own. | The exact hosted file link comes from another source. The [comparator][premium] supports a browser-style free path with wait limits or a local account API key. [Rclone's integration docs][fichier-access] describe premium access for the API. Payload format is set by the uploader. | **Transfer only** — 1fichier handles links from other catalogs. No hosted transfer is qualified. |
| [AllDebrid][alldebrid] and [Real-Debrid][realdebrid] | Official API documentation was reachable. These are optional hosted-link intermediaries, with no independent system catalog. | The comparator accepts a local token and uses the service's link API to obtain a temporary transfer URL where supported. Account access and host coverage vary. Payload format comes from the original host. | **Deferred** — Optional account-backed transfer services are outside the supported public routes. |

A supported gateway would still need a qualified upstream locator and package, a documented provider access path, expiring URLs kept outside the plan, and byte verification. An optional debrid account adds provider credentials and an external service dependency even if the app owns the transfer. The initial HTTPS routes have no gateway or debrid dependency.

## User-configured sources and local workflows

| Source | Availability and coverage | Discovery, transfer, access, and formats | Sources screen |
| --- | --- | --- | --- |
| [Public GitHub Releases][github-releases] | Exact listing and transfer passed for the author's MIT-licensed Game Boy test ROM. Candidate coverage is per user-enabled repository and release. | Query the public release by tag or list assets. Transfer the chosen asset through GitHub over HTTPS. No local credentials. Raw Game Boy ROM proved below. Any ZIP route needs its own authorized sample and separate package/member checks. | **Eligible, pending adapter** — Download verified assets from a public release you select. |
| [Other user-configured HTTP(S) sources][custom] | No generic Retro Fetcher route. Availability, system coverage, and entitlement depend on the configured endpoint. | A future route needs a bounded listing or manifest, a durable exact file identity, and documented access, which may require local credentials. The existing verifier handles raw files and supported ZIP and 7z packages. Other formats and hosts need separate qualification. | **Deferred** — Add public Internet Archive items today. Other hosts need a supported listing and transfer adapter. |
| [ROM Downloader local checksum lookup][checksum-db] | Available in the comparator's local SQLite catalog. Coverage follows its indexed DATs and stored provider records, including No-Intro and Redump. | A checksum query returns known candidates or cached locator metadata. Lookup needs local database access. Any later transfer follows the referenced provider's access and format rules. | **Reference only** — A local checksum lookup supplies candidate metadata. Any referenced file still needs a supported provider. |
| [RomGoGetter local directories][romgogetter-local] | Available in RomGoGetter for systems and files in the directory the user selects. | Scan local directories and copy selected local files to a destination. Local read/write access applies, and formats follow the existing files. For the companion workflow, use Retro Distro's source scan and reviewed import directly with files already on disk. | **Local workflow** — Scan existing folders in Retro Distro. Use Retro Fetcher to retrieve and verify missing files. |

## GitHub Releases qualification

The source is [Matt Currie's dmg-acid2 release v1.0][acid2-release], an original Game Boy PPU test program. The [MIT license][acid2-license] is pinned to the commit referenced by the v1.0 tag, `dc2295408f881637ff69f784d8d93f3d2db30181`. The upstream README directs users to download the ROM or build it from source.

| Check | Observation on 2026-12-03 UTC |
| --- | --- |
| Exact listing | Unauthenticated HTTPS GET to [the release-by-tag API][acid2-listing] returned 200. Public release `25637964` has tag `v1.0`. Asset ID `19942984` lists name `dmg-acid2.gb`, size `32768`, content type `application/octet-stream` and an exact download URL. The asset's API digest is null and the release is mutable. |
| Exact transfer | HTTPS GET to [the asset URL][acid2-asset] redirected once to `release-assets.githubusercontent.com`. The response was 200 with 32,768 bytes, strong ETag `"0x8D9B97F035C094A"` and `Accept-Ranges: bytes`. |
| Independent byte verification | Before fetching, used the SHA-256 [reported by a third party][acid2-checksum] as the expected value. The computed SHA-256 was `464e14b7d42e7feea0b7ede42be7071dc88913f75b9ffa444299424b63d1dff1` and the actual size matched the listing. The computed Git blob ID `a25ef9485e1ab176c80415548f053ca950b3e4f5` matched the [independently vendored asset][acid2-vendored] at its pinned revision, corroborating the result. |
| Partial transfer | A second request with `Range: bytes=16384-` and `If-Range` set to the observed ETag returned 206 with `Content-Range: bytes 16384-32767/32768`. Its 16,384 bytes matched the suffix of the complete file. |
| Mismatch | Flipping one bit locally preserved the size and failed the fixed SHA-256 check. No payload bytes were added to the repository. |

Reproduce the listing, full transfer, and digest check with `curl`, `jq`, and `sha256sum` in a disposable directory.

```sh
set -eu
sample_dir=$(mktemp -d)
endpoint=https://api.github.com/repos/mattcurrie/dmg-acid2/releases/tags/v1.0
expected_size=32768
expected_sha256=464e14b7d42e7feea0b7ede42be7071dc88913f75b9ffa444299424b63d1dff1

curl --fail --silent --show-error --max-time 60 \
  --header 'Accept: application/vnd.github+json' "$endpoint" -o "$sample_dir/release.json"
asset=$(jq -er '
  select(.id == 25637964 and .tag_name == "v1.0" and (.draft | not))
  | .assets[]
  | select(.id == 19942984 and .name == "dmg-acid2.gb" and .size == 32768)
  | .browser_download_url
' "$sample_dir/release.json")
test "$asset" = 'https://github.com/mattcurrie/dmg-acid2/releases/download/v1.0/dmg-acid2.gb'
curl --fail --silent --show-error --location --max-redirs 2 --max-time 60 \
  --proto '=https' --proto-redir '=https' "$asset" -o "$sample_dir/dmg-acid2.gb"
test "$(wc -c < "$sample_dir/dmg-acid2.gb")" -eq "$expected_size"
printf '%s  %s\n' "$expected_sha256" "$sample_dir/dmg-acid2.gb" | sha256sum --check
```

### Before enabling the adapter

- Scope discovery to a public repository and release the user explicitly chooses. Bind portable plans to the exact repository, tag, release and asset IDs, filename, and size. Compare current listing evidence to the reviewed plan and surface changed or missing assets for review.
- Use the [release and asset APIs][github-assets] with bounded requests and [GitHub's public rate limits][github-rate]. Recognize transient API limits and unavailable assets. Keep signed CDN redirect targets out of plans and limit redirects to expected HTTPS GitHub release hosts. Check resource identity and the complete range before appending to a partial. A renewed redirect may require a safe restart.
- Use GitHub's SHA-256 for package transfer identity when the API provides one. For raw assets without a provider digest, require an independently supplied DAT size and match all supported digests in the DAT, including at least one MD5, SHA-1, or SHA-256. Send CRC-only or hashless records for review. This sample uses SHA-256. Retain package transfer evidence and component checks separately for containers. Handle unsupported formats and missing verification evidence explicitly.
- Exercise the shared discovery, reviewed-plan, transfer, and verified-output path with this authorized file under [#15](https://github.com/zevarix/retro-fetcher/issues/15). Include an unavailable or mismatch case and report the evidence in Sources. The checks above used standalone HTTPS and hash tools.

[registry]: https://github.com/Balrog57/rom_downloader/blob/28ad44a59f16c6d3295c31f43e3c0c9d810183cb/src/core/sources.py#L715-L886
[legacy]: https://github.com/Balrog57/rom_downloader/blob/28ad44a59f16c6d3295c31f43e3c0c9d810183cb/src/core/sources.py#L23-L61
[groups]: https://github.com/Balrog57/rom_downloader/blob/28ad44a59f16c6d3295c31f43e3c0c9d810183cb/src/core/sources.py#L107-L310
[custom]: https://github.com/Balrog57/rom_downloader/blob/28ad44a59f16c6d3295c31f43e3c0c9d810183cb/src/core/sources.py#L2266-L2340
[scrapers]: https://github.com/Balrog57/rom_downloader/blob/28ad44a59f16c6d3295c31f43e3c0c9d810183cb/src/core/scrapers.py
[premium]: https://github.com/Balrog57/rom_downloader/blob/28ad44a59f16c6d3295c31f43e3c0c9d810183cb/src/core/premium_downloads.py
[checksum-db]: https://github.com/Balrog57/rom_downloader/blob/28ad44a59f16c6d3295c31f43e3c0c9d810183cb/src/core/local_database.py
[romgogetter]: https://github.com/shokoe/RomGoGetter#sources
[romgogetter-local]: https://github.com/shokoe/RomGoGetter#smart-copy-from-local-collection
[ia-search]: https://archive.org/advancedsearch.php
[ia-metadata]: https://archive.org/developers/md-read.html
[ia-download]: https://archive.org/developers/items.html
[ia-sample]: https://archive.org/metadata/240p_Test_Suite_v1.07_by_Artemio_Ua_PD
[planetemu]: https://www.planetemu.net/
[planetemu-faq]: https://www.planetemu.net/faq/les-telechargements-sur-le-site
[romhustler]: https://romhustler.org/
[coolrom]: https://coolrom.com/roms/
[romsxisos]: https://romsxisos.github.io/
[nopaystation]: https://nopaystation.com/faq
[hshop]: https://hshop.erista.me/wiki/using-hshop
[vimm]: https://vimm.net/vault
[lolroms]: https://lolroms.com/
[retrogamesets]: https://retrogamesets.fr/
[startgame]: https://startgame.world/
[edgeemu]: https://edgeemu.net/
[minerva]: https://minerva-archive.org/browse/
[minerva-faq]: https://minerva-archive.org/faq/
[minerva-nointro]: https://minerva-archive.org/browse/No-Intro/
[minerva-redump]: https://minerva-archive.org/browse/Redump/
[minerva-tosec]: https://minerva-archive.org/browse/TOSEC/
[myrient]: https://myrient.erista.me/
[fichier]: https://1fichier.com/
[fichier-access]: https://rclone.org/fichier/
[alldebrid]: https://docs.alldebrid.com/
[realdebrid]: https://api.real-debrid.com/
[github-releases]: https://docs.github.com/en/rest/releases/releases#get-a-release-by-tag-name
[github-assets]: https://docs.github.com/en/rest/releases/assets#get-a-release-asset
[github-rate]: https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api
[acid2-release]: https://github.com/mattcurrie/dmg-acid2/releases/tag/v1.0
[acid2-license]: https://github.com/mattcurrie/dmg-acid2/blob/dc2295408f881637ff69f784d8d93f3d2db30181/LICENSE
[acid2-listing]: https://api.github.com/repos/mattcurrie/dmg-acid2/releases/tags/v1.0
[acid2-asset]: https://github.com/mattcurrie/dmg-acid2/releases/download/v1.0/dmg-acid2.gb
[acid2-checksum]: https://reverseengineering.wiki/index.php/Code%3AGame_Boy_ROM_image/Game_Boy_ROM_header_parser_%28Python%29
[acid2-vendored]: https://github.com/yusenthebot/gameboy-emu/blob/6e35438edcbb741e1194e34cdff2a28247c5c159/roms/acid2/dmg-acid2.gb
