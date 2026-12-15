# Source research and qualification

This page preserves provider assessments and qualification evidence collected
for the first public release. Dates, tested versions, fixtures, and access limits
belong to the checks that recorded them. Availability observations are not live
service monitoring, and an evaluated catalog is not necessarily a supported
adapter.

For current setup, defaults, and supported routes, use [Configure sources](sources.md).
The implementation's adapter statuses live in
[sources/catalog.rs](../src/sources/catalog.rs). Read the evidence below when
evaluating a provider or extending an adapter; retain its original scope and
dates when citing it.

Reviewed on 2026-12-03 UTC for [issue #9](https://github.com/zevarix/retro-fetcher/issues/9). An HTTP response establishes whether a catalog page or API was reachable from the test environment. Transfer availability, content authorization, and Retro Fetcher support each require separate evidence. Where a transfer has not been qualified, formats and delivery details describe published documentation or the comparison tools' expectations.

Each supported route uses a built-in adapter. Catalog adapters provide candidate metadata and stable file identities, and transfer adapters retrieve the approved files. The same desktop and CLI workflow applies source order, reviews the plan, manages the transfer, and verifies the result before handoff.

## Release eligibility

| Built-in route | Verified workflow | Rejection evidence or remaining scope |
| --- | --- | --- |
| Public Internet Archive items | Reviewed item/file locators through DAT discovery and direct URLs. Raw files and supported ZIP and 7z members. | A mismatched DAT digest blocked handoff. [7z evidence][verified-7z] |
| Public GitHub Releases | An exact repository, tag, release ID, and standalone asset ID. | Missing tag, changed asset identity, and wrong DAT digests were rejected. [App evidence][qualified-github] |
| Public EdgeEmu ZIPs | Reviewed system, exact ZIP name, length, and strong ETag. The shared verifier handed off the selected DAT member. | A changed validator and a disabled source were rejected. [App evidence][qualified-edgeemu] |
| Custom HTTPS manifests | Local stable asset ID, size, SHA-256, and exact host approvals. Standalone files and members of ZIP and 7z packages. The public 1fichier share passed through this adapter. | Missing URL, unapproved redirect, and wrong DAT digest each blocked handoff. [Live ZIP and recovery][verified-https] · [7z evidence][verified-7z] · [Public 1fichier evidence][qualified-fichier] |
| File-scoped BitTorrent | Approved v1 members verified through the built-in queue. Separate processes stopped and resumed both an authorized loopback fixture and the official Debian installer ISO from public peers. [Packaged optical evidence][verified-optical] | Unreachable peers remained retryable. A wrong DAT digest failed verification. Tracker-only and v2-only torrents are outside this scope. [Transport evidence][qualified-torrent] |
| MiNERVA | Live No-Intro and TOSEC/custom-directory member handoff. Redump handoff verified SBI metadata on Windows and a full BIN/CUE disc on Linux. | An unavailable index and a disabled peer transfer were rejected. Redump rejected a changed locator and a wrong DAT digest for the SBI fixture. A standard TOSEC search resolved the same member as the custom-directory download. [Scope evidence](#minerva-myrient-and-hosted-transfer-gateways) |

The release checklist tracks the candidate and clean-machine evidence in [#18](https://github.com/zevarix/retro-fetcher/issues/18) alongside the provider qualifications in [#29](https://github.com/zevarix/retro-fetcher/issues/29). The hosted qualification section describes deferred catalog and account-backed routes. Reviewed plans carry stable file locators and verification evidence. Credentials, temporary access links, and download state stay local.

See [the original workflow design](superpowers/specs/2026-12-02-retro-fetcher-design.md) and [the getting-started workflow](getting-started.md). The comparison baseline is [ROM Downloader's source registry][registry] at `28ad44a59f16c6d3295c31f43e3c0c9d810183cb`, including its [legacy gateway][legacy], [system groups and mappings][groups], [custom-source parser][custom], [provider scrapers][scrapers], and [RomGoGetter's source documentation][romgogetter].

## Internet Archive

Internet Archive [item search][ia-search] finds item-level metadata. Its [metadata API][ia-metadata] supplies exact file listings, and the [download interface][ia-download] fetches listed paths. On the review date, the search API returned the exact item ID `240p_Test_Suite_v1.07_by_Artemio_Ua_PD` and [its file listing][ia-sample] contained the raw `240p_Test_Suite_v1.07_by_Artemio_Urbina_PD.bin` entry with 262,144 bytes and MD5 `46e3997a8fb86634a2091df467295e79`. This was a listing check. Public items vary by uploader, system, license, package format, and file restrictions.

| Source | Availability and coverage | Discovery, transfer, access, and formats | Sources screen |
| --- | --- | --- | --- |
| [Internet Archive general search][ia-search] | Public search responded. Coverage spans Archive software across systems and depends on item metadata. | Search for candidate items, then choose an item, read its JSON listing, and download the exact file over HTTPS. Public files require no login. File formats depend on the item. The transfer path supports raw files and supported ZIP and 7z packages. | **Item suggestions** — Use Suggest items in Plan to review a public listing before searching its files. |
| [Internet Archive targeted system catalogs][groups] | The [system collection checks](#internet-archive-system-collections) confirmed searchable Genesis and Atari collections. Representative PlayStation, PlayStation 2, and PlayStation 3 comparator items exposed metadata with restricted access. | Use system-scoped item suggestions or explicit item IDs, then the same Archive listing and HTTPS file transfer. Use authorized public files with listed sizes and MD5. Raw files and supported ZIP and 7z packages use the same transfer path. | **Item suggestions** — Review collection membership and listing coverage before selecting an item. |
| [Internet Archive user-supplied items][ia-metadata] | Built-in and available for reachable public items. Coverage is the files in each item the user chooses. | Enter exact item IDs in source settings. Review the chosen file before HTTPS transfer. Public files need no login. At the reviewed baseline a listed size and MD5 are required for transfer, and a strong ETag is required to resume a partial. Raw files and requested ZIP or 7z members must independently satisfy the DAT. | **Supported** — Search and download authorized files from public items you specify. |

### Internet Archive system collections

The catalog search combines up to three results from a mapped system collection with results from the usual DAT header search. Retro Fetcher checks up to six distinct item listings. It reports system collection membership when the current item listing confirms it.

| DAT system | Collection | Software items reported on 2026-12-03 UTC |
| --- | --- | ---: |
| Sega Mega Drive / Genesis | [sega_genesis_library](https://archive.org/details/sega_genesis_library) | 12,386 |
| Atari 2600 | [atari_2600_library](https://archive.org/details/atari_2600_library) | 3,011 |
| Atari 5200 | [atari_5200_library](https://archive.org/details/atari_5200_library) | 213 |
| Atari 7800 | [atari_7800_library](https://archive.org/details/atari_7800_library) | 715 |

The [240p Test Suite v1.07 listing][ia-sample] belongs to `sega_genesis_library`. Its item title and subject omit the system name. The exact file listing returned a public 262,144-byte `.bin` with MD5 `46e3997a8fb86634a2091df467295e79`.

The [comparator's PlayStation groups][groups] include `sony_playstation_part1`, `sony_playstation2_a`, and `sony_playstation3_numberssymbols`. Their metadata is visible and reports `access-restricted-item=true`. They are outside the mapped public scopes.

## Console package assessment

[#33](https://github.com/zevarix/retro-fetcher/issues/33) assessed public documentation and DAT metadata on December 3, 2026.

- **NoPayStation PKG.** Its TSV catalogs describe PlayStation-hosted packages. The PSP, Vita, and PS3 package headers expose the format revision, content ID, declared size, and data extent. Packaged filenames and data can be encrypted. The provider documents platform-specific unpacking and license handling. Sony documents an account requirement for Store downloads and device activation for some content. Keep account and license material outside plans and results. [Provider FAQ][nopaystation] · [PKG header notes][pkg-header] · [Sony Store manual][sony-store]
- **hShop CIA.** Its catalog exposes direct CIA downloads, QR codes, and the 3hs installation client. The CIA header describes section sizes and content indices. The title metadata supplies the title ID, version, and per-content records. The provider lists custom firmware as an installation prerequisite and documents console-side ticket and title metadata handling. [Download methods][hshop] · [3hs documentation][hshop-client] · [CIA reader format][cia-reader] · [Title metadata][cia-tmd]

The existing raw file verifier can check the byte identity of a whole package from an authorized supported source when an independent DAT row gives the exact package size and MD5, SHA-1, or SHA-256. A content or title ID is a catalog lead. The complete package hash includes its container metadata, so a CIA with a different ticket or layout can differ even if it contains the same title. A DAT targeting disc images, installed files, or extracted members needs those exact representations. Retro Fetcher currently reads members of ZIP and 7z packages. [Verifier](../src/verification.rs) · [Supported archive formats](../src/package.rs)

In the [pinned Libretro No-Intro metadata][tobu-dats], every package row counted below carried a byte size, CRC32, MD5, and SHA-1. The comparison DATs use ClrMamePro text. Retro Fetcher consumes equivalent rows in Logiqx XML.

| Comparison DAT | Package rows | Other representations observed |
| --- | ---: | --- |
| Sony PlayStation 3 PSN | 5,540 PKG | BIN, EDAT, ISO |
| Sony PlayStation Vita | 17,085 PKG | BIN, VPK |
| Sony PlayStation Portable PSN | 0 PKG | ISO, PBP, and component files |
| Nintendo 3DS Digital | 57 CIA | 890 3DS rows |

Both adapters remain disabled. The assessment found no authorized provider fixture verified end to end against independent metadata for the exact package. hShop publishes its own 3hs CIA and the sampled 3DS Digital DAT has no matching 3hs row. Qualification used documentation and DAT metadata only. [3hs release page][hshop-client]

## Comparison catalogs

The names and candidate methods below follow the [registry][registry] and [scrapers][scrapers]. Each listed disposition applies to Retro Fetcher. A provider that lists a system may offer only part of its catalog for public transfer. The checks queried public catalogs or documentation without requesting any commercial collection payloads.

| Source | Availability and coverage | Discovery, transfer, access, and formats | Sources screen |
| --- | --- | --- | --- |
| [PlanetEmu][planetemu] | Home and FAQ returned 200. Lists console, handheld, arcade, and home computer systems. | The [provider FAQ][planetemu-faq] supports downloads through a regular browser. It documents temporary personalized links, IP-based request limits, browser resume, and verification challenges. | **Deferred** — The provider currently supports browser downloads only. |
| [RomHustler][romhustler] | Public index returned 200. Search returned no results for Tobu Tobu Girl. | System and title pages. The [provider][romhustler-access] documents one connection and limits on downloads and speed for normal members. Premium offers direct downloading. | **Deferred** — An authorized sample and supported transfer path still need qualification. |
| [CoolROM][coolrom] | The ROM index returned 200. Search returned no results for 240p Test Suite or Tobu Tobu Girl. | The [provider][coolrom-access] describes one simultaneous guest transfer at up to 1 MB/s and direct premium downloads. Exact packaging and transfer identity remain unverified. | **Deferred** — An authorized sample and supported transfer path still need qualification. |
| [RomsXISOs][romsxisos] | Lists platform catalogs with files served by linked hosts. The public VMU listing points to Google Drive. | The tested VMS Tetris file matched the author's release and the MAME DAT via the built-in Custom HTTPS adapter. [Catalog and transfer evidence][qualified-romsxisos] | Use **Custom HTTPS manifests** for a reviewed public file. Direct catalog search remains deferred. |
| [NoPayStation][nopaystation] | Provider FAQ returned 200. It documents Vita, PlayStation Mobile, PSP, PSX, and PS3. The site also advertises PS2 package links. | Public TSV indexes point to PlayStation-hosted PKG packages. The [assessment](#console-package-assessment) records package identity and platform access requirements. | **Unsupported** — An authorized PKG transfer with exact DAT verification has yet to qualify. |
| [hShop][hshop] | Provider documentation returned 200. Covers 3DS-family software, including games, updates, DLC, and other categories. | Catalog pages offer direct CIA links, QR codes, and a 3hs installation route. The [assessment](#console-package-assessment) records whole-package and content verification boundaries. | **Unsupported** — An authorized CIA transfer with exact DAT verification has yet to qualify. |
| [Vimm's Lair][vimm] | The Vault returned 200. The tested Genesis and Game Boy family searches found neither 240p Test Suite nor Tobu Tobu Girl in their respective systems. | System and title search with media selection. Exact packaging and transfer requirements vary with the media offered. | **Deferred** — Selectable media and an authorized transfer still need qualification. |
| [LoLROMs][lolroms] | The home page and public Dreamcast Aftermarket catalog both returned 403 from the test host. The indexed catalog shows computers, arcade, consoles and handhelds. | The comparator reports directory listings and HTTPS delivery. Package format and transfer access remain unverified. | **Unavailable in our check** — Access to the catalog was blocked. |
| [RetroGameSets][retrogamesets] | The Vircon32 catalog links to a public Internet Archive item. Other catalog packs use 1fichier or other hosts. | The app verified a member from the linked Vircon32 item through the built-in Archive adapter. Exact ZIP identity came from the Archive listing. [Catalog and transfer evidence][qualified-rgs] | Open the linked Archive item with **Review URL** or add it in Sources. Direct RetroGameSets catalog search remains deferred. |
| [StartGame][startgame] | An earlier request returned HTTP 503. The latest Windows lookup failed to resolve the catalog hostname. The indexed catalog describes No-Intro and Redump sets. | The comparator follows system pages to 1fichier. Exact package and transfer identity still need qualification. | **Unavailable in our check** — The live catalog could not be reached. |
| [EdgeEmu][edgeemu] | The site and system lists returned 200. Public search returned distinct Game Boy and Game Boy Color ZIPs for the two Tobu Tobu Girl variants. | Ranked discovery bounds each request and caches up to 32 recent title responses. It continues with additional titles as the cache fills. A result needs a separate ZIP metadata check to bind its exact size and ETag. Transfers require the reviewed validator and exact HTTPS file. Other systems and provider-wide limits still need qualification. | **Available** — Enable EdgeEmu in Sources. Review its candidates in the desktop or use `plan-edgeemu` in the CLI. |

### EdgeEmu transfer evidence

On Windows, the public EdgeEmu search for Tobu Tobu Girl returned ZIPs for the [original][tobu-original] and [Deluxe][tobu-deluxe] publisher-provided releases. Both HTTPS transfers returned HTTP 200 without an account, redirects, or cookies. Each archive contained one 262,144-byte member. Its MD5 and SHA-1 matched the separate Game Boy and Game Boy Color rows in the [pinned Libretro No-Intro DATs][tobu-dats].

| Release | ZIP bytes | DAT member MD5 | DAT member SHA-1 |
| --- | ---: | --- | --- |
| Tobu Tobu Girl | 59,038 | `48ea776eace6f2582b70dc965cf2df1f` | `8a8f3c1f21f903ea5a7df8fc8b0a6aa5a602e150` |
| Tobu Tobu Girl Deluxe | 94,387 | `c48f26f5079ad1b411c78fbcb2738d67` | `fe6eef70d48dda741f7ad3b6cc5e753e8cd13239` |

Each response had a strong ETag. Using its own validator on a 256-byte range returned 206 and the exact prefix of the corresponding ZIP. Sending the Deluxe validator to the original ZIP returned 412 with `If-Match` and a full 200 response with `If-Range`. The adapter must distinguish that full response from a resumable partial. These standalone checks qualify the two assets for adapter development in [#34](https://github.com/zevarix/retro-fetcher/issues/34).

The Windows app workflow separately searched, reviewed, downloaded, and handed off both variants using the pinned DAT's original filenames and digests. The ZIP used the provider's **Homebrew** suffix and the output kept the DAT's **Unl** suffix. With EdgeEmu disabled, the CLI blocked transfer before creating a workspace. Repeating the approved plan reused both verified outputs.

## MiNERVA, Myrient, and hosted transfer gateways

[MiNERVA's FAQ][minerva-faq] documents public browsing, search, and torrent delivery. Retro Fetcher searches individual rows and indexes applicable directory pages for batch discovery. A detail magnet can supply a selected index through `so`. When a catalog entry supplies only a collection magnet, the metadata check resolves one member by its exact path. Before saving a MiNERVA selection, Retro Fetcher checks the complete group-prefixed relative member path against the catalog path after stripping its leading `./`. The reviewed locator records the info hash, index, path, and length. The transfer requires peer opt-in and reachable peers, and the requested member must pass DAT verification before handoff. [Exact-path review](https://github.com/zevarix/retro-fetcher/pull/57)

Repeated matching search results with the same catalog ID must agree on one exact file selection. A conflicting `so_id` and magnet `so` makes that catalog ID ineligible for review. [Duplicate-result validation](https://github.com/zevarix/retro-fetcher/pull/65)

An HTTPS metainfo check sampled the catalog's No-Intro, Redump, and TOSEC routes. Each `.torrent` had a v1 piece list and a SHA-1 info hash matching its official detail and directory magnets. Detail magnets selected an exact archive index. Directory magnets for the same collections omitted the selection. All three manifests advertised trackers, set private to 0, and contained no v2 metadata.

| Catalog sample | Collection files | Selected index | Selected archive bytes |
| --- | ---: | ---: | ---: |
| No-Intro 240p Test Suite | 4,233 | 11 | 80,208 |
| Redump Yellow Dog Linux Source DVD | 309 | 58 | 2,798,244,241 |
| TOSEC 240p Test Suite | 10,818 | 3,239 | 80,204 |

The Windows CLI at `1345d52` resolved live No-Intro and TOSEC directory magnets using indices 11 and 3239. Both plans were byte-identical to the earlier file-scoped plans. The No-Intro check rejected a missing or unavailable index and a transfer with peer access disabled. A separate local handoff reverified the earlier fixture and rejected a one-byte mutation. This run resolved metadata and rechecked existing bytes. [Directory metadata and verification evidence](https://github.com/zevarix/retro-fetcher/issues/30#issuecomment-7393990544)

The embedded librqbit 9.1.0 engine uses v1 DHT. CLI transfers run with upload disabled. The desktop can seed approved pieces after verification. A small authorized multifile torrent on a loopback seeder proved Stop and Resume across separate app processes on native Linux and Windows. The selected member passed DAT verification and handoff. A job with no reachable peers remained retryable. A wrong DAT digest failed verification without publishing a file. A separate 792,723,456-byte Debian installer ISO transferred from public peers using the packaged CLI, resumed across processes, and matched Debian's signed SHA-256. [Desktop sharing evidence][qualified-seeding] · [Packaged optical evidence][verified-optical] · [Release checklist][release-checklist]

Tracker-only and v2-only torrents remain outside the qualified route. [Transport qualification](https://github.com/zevarix/retro-fetcher/issues/35#issuecomment-7393457528)

| Source | Availability and coverage | Discovery, transfer, access, and formats | Sources screen |
| --- | --- | --- | --- |
| [BitTorrent magnet links](cli.md#review-a-bittorrent-file) | Manual v1 magnet for an individual DAT row. | Resolve the selected file before approval. Pass `--file-index` for a collection magnet without a selection. The embedded engine downloads the approved member and verifies it against the DAT. | Enable **BitTorrent magnet links** in Settings to allow the desktop to contact peers. For CLI downloads, pass `--allow-peers`. |
| [MiNERVA No-Intro][minerva-nointro] | System folders include cartridge and other media such as tape and flux captures. | On Windows, Retro Fetcher retrieved the reviewed 80,208-byte 240p Test Suite v1.23 Genesis ZIP at torrent index 11. The single 262,144-byte ROM matched independent SHA-1 and MD5 values. Handoff and verified reuse passed. [Live transfer evidence](https://github.com/zevarix/retro-fetcher/issues/30#issuecomment-7391863242) | Enable **MiNERVA No-Intro**. |
| [MiNERVA Redump][minerva-redump] | Optical media and related subchannel data across console and computer systems. | The packaged Linux CLI downloaded a 282,687,222-byte disc ZIP from live v1 DHT peers and verified the BIN and CUE against Redump. The single-member torrent required no neighboring file bytes. Windows separately verified an Apple Macintosh SBI download and rejected a conflicting archive size and DAT digest. [Live disc transfer][redump-live-optical] · [Verified SBI transfer](https://github.com/zevarix/retro-fetcher/issues/30#issuecomment-7394602029) · [Live rejections](https://github.com/zevarix/retro-fetcher/issues/30#issuecomment-7395562123) | Enable **MiNERVA Redump**. |
| [MiNERVA TOSEC][minerva-tosec] | Vendor and platform groups including historical computer formats. | A standard TOSEC query and peer metadata review resolved the same torrent member verified through a custom TOSEC directory. [Standard scope evidence][standard-tosec] · [Live custom scope evidence](https://github.com/zevarix/retro-fetcher/pull/39#issuecomment-7390432454) | Enable **MiNERVA TOSEC**. |
| [MiNERVA custom catalog scopes][minerva] | One chosen directory within No-Intro, Redump, or TOSEC. | Catalog search limits results to the selected directory and its descendants. Transfer still requires a specific approved torrent file. The live TOSEC test used a custom directory. | Set a directory and enable **MiNERVA custom directory**. |
| [Myrient HTTP][myrient] | Provider reports shutdown on 2026-03-31. The remaining status page returned 200. The former site covered No-Intro, Redump, TOSEC, and other organized collections. | Formerly HTTP(S) directory listing and direct file transfer, typically archive or disc packages by collection. The retired route has no current download access. | **Retired** — Myrient ended its HTTP download service on 2026-03-31. |
| [1fichier][fichier] | Hosts files linked from other catalogs. A publisher's public file share passed through Custom HTTPS in the Windows and Linux packages. | Configure the exact share and redirect hosts in the local manifest. A browser challenge and account-token access need separate qualification. [Verified public transfer][qualified-fichier] | **Transfer only** — Use **Custom HTTPS manifests** for a qualifying direct public share. |
| [AllDebrid][alldebrid] and [Real-Debrid][realdebrid] | Official API documentation was reachable. These are optional hosted-link intermediaries, with no independent system catalog. | The comparator accepts a local token and uses the service's link API to obtain a temporary transfer URL where supported. Account access and host coverage vary. Payload format comes from the original host. | **Deferred** — Optional account-backed transfer services are outside the supported public routes. |

The earlier No-Intro and TOSEC transfers established DAT verification for their selected ROMs. Later inspection found that the torrents’ boundary pieces overlap other games. Fresh tests for the remaining MiNERVA payload cases require independently authorized bytes spanning every piece needed by the approved member. [Remaining payload qualification](https://github.com/zevarix/retro-fetcher/issues/30#issuecomment-7393990544)

A passive optical-disc audit checked 12 Redump candidates across five official v1 torrents. Each candidate needed bytes from both adjacent archives to verify its boundary pieces. The nearest source-disc candidate still needed neighboring data and independently authorized disc bytes matching Redump. The audit used public catalog and torrent metadata. [Optical-disc audit](https://github.com/zevarix/retro-fetcher/issues/30#issuecomment-7395630488)

The Windows release of Warzone 2100, Japan Disc 1, provided an optical candidate
whose adjacent pieces use other original discs covered by the same publisher
permission. The packaged CLI matched the exact MiNERVA locator and resolved
peer metadata. The transfer and retry received zero pieces. An owned nested
optical fixture separately passed CUE and multi-track verification.
[Optical transfer and fixture evidence][redump-optical-review]

Both original European Warzone 2100 PC discs were independently matched to
Redump and rebuilt as byte-identical MiNERVA ZIPs. Disc 2 matched 35 of its 36
official torrent pieces. The final piece includes bytes from a German reissue
whose permission still needs to be established.
[Independent archive and piece evidence][redump-europe-pieces]

The packaged Linux CLI downloaded the byte-identical Disc 2 archive through an
isolated, single-member torrent and verified its four Redump files.
[Exact optical replay][redump-optical-control]

A live Panasonic M2 optical test used the official single-member torrent. The
packaged Linux CLI reviewed the catalog match, received all 1,079 pieces over
v1 DHT, and verified both files against Redump's published digests. Handoff
reported two verified files and zero remaining.
[Live optical evidence][redump-live-optical]

A supported gateway would still need a qualified upstream locator and package, a documented provider access path, expiring URLs kept outside the plan, and byte verification. An optional debrid account adds provider credentials and an external service dependency even if the app owns the transfer. The initial HTTPS routes have no gateway or debrid dependency.

## Hosted download qualification

The [December 3 Windows recheck][hosted-recheck] separated catalog reachability, documented transfer access, and verified payloads. Custom HTTPS manifests are available for exact files whose approved hosts, transfer identity, and independent DAT evidence are known.

| Route | Evidence | Qualification |
| --- | --- | --- |
| [RomsXISOs][romsxisos] | A VMU listing linked to a public Google Drive file. The packaged Windows CLI verified the exact file and rejected an unapproved redirect and a missing share. [Catalog and transfer evidence][qualified-romsxisos] | Verified through Custom HTTPS. Other linked hosts and direct catalog search need separate qualification. |
| [RetroGameSets][retrogamesets] | A Vircon32 pack link led to an Internet Archive item. The packaged CLI verified the licensed Bricks demo and rejected a changed DAT hash. [Catalog and transfer evidence][qualified-rgs] | Verified through the public Archive adapter. Other linked hosts and direct RetroGameSets search remain deferred. |
| [StartGame][startgame] | The prior check returned HTTP 503. The latest Windows check failed DNS resolution. | Unavailable in our checks. |
| [1fichier][fichier-api] | The public RPI2DMD guide share resolved from `1fichier.com` to `o-1.1fichier.com`. The packaged app verified the file, reused it, and rejected an unapproved redirect host. [Packaged proof][qualified-fichier] | Direct public share via Custom HTTPS, with both exact hosts approved. Browser-gated shares and the account download-token API still need qualification. |
| [AllDebrid][alldebrid] | The public docs describe account-scoped link resolution and limits of 12 requests per second and 600 per minute. | Deferred. Transfer access and package verification depend on an authorized fixture and an optional account. |
| [Real-Debrid][realdebrid] | The public time endpoint returned HTTP 200. The API docs describe authenticated link resolution and a limit of 250 requests per minute, including refused requests. | Deferred. The public time response establishes reachability. Account access and payload verification need separate qualification. |

### Public 1fichier share

The Windows and Linux packages replayed one reviewed manifest plan for the
publisher-authorized standalone RPI2DMD guide. Both handed off exactly
608,531 verified bytes. The app resumed a partial when it reached the same
resolved resource and strong ETag. When the share resolved to a new resource,
the app restarted from byte zero and checked the same manifest and DAT digest.
The portable plan kept the stable manifest asset identity. The share and
temporary URLs stayed local. [Transfer and recovery evidence][qualified-fichier]

### RomsXISOs catalog link

The tested VMU entry points to a public Drive file. The packaged Windows CLI
verified Marcus Comstedt's VMS Tetris 1.3 against the publisher's release and
the MAME DAT. The local manifest approved the exact share and redirect hosts.
The portable plan retained the reviewed asset identity. The tested range
response had no strong ETag, so this route requires a fresh transfer after an
interruption. [Catalog and transfer evidence][qualified-romsxisos]

### RetroGameSets catalog link

The [Vircon32 catalog][rgs-vircon32] provides an item link. Open the link in
Retro Fetcher's **Review URL** or use it as an Internet Archive source for DAT
discovery. The Archive listing supplies the exact ZIP path and digest. The
packaged Linux CLI confirmed the ZIP directory, verified its sole Bricks demo
member against the publisher's original and the Libretro DAT, and rejected a
wrong DAT hash. The sampled 1fichier packs lacked exact member evidence.
[Catalog and transfer evidence][qualified-rgs]

### Public cross-host reference

The existing GitHub Releases adapter provides a reference for [#32](https://github.com/zevarix/retro-fetcher/issues/32). A Windows HTTPS recheck used the MIT-licensed [dmg-acid2 v1.0][acid2-release] fixture and the [documented release asset API][github-assets].

| Check | Observation |
| --- | --- |
| Stable catalog identity | The public by-tag listing returned HTTP 200 with release `25637964` and asset `19942984` for `dmg-acid2.gb`. |
| Cross-host verification | The exact asset endpoint returned HTTP 302 to the approved CDN origin. The complete CDN response returned HTTP 200 and 32,768 bytes matching the independent SHA-256 recorded below. |
| Range and link reuse | The same CDN link and strong ETag returned HTTP 206 for bytes 16384 through 32767. The suffix matched the complete asset byte for byte. A second lookup by asset ID resolved to the same CDN link during this check. |
| Missing catalog entry | A request for an unlisted tag in the same repository returned HTTP 404 without a CDN redirect. |

The recheck covered a complete public transfer and a range request. App Stop/Resume across a changed CDN link requires separate evidence. The existing GitHub adapter scopes a checkpoint to the exact transfer resource and starts from byte zero if the signed location changes.

### Reviewed HTTPS manifests

The [local manifest route](sources.md#configure-a-local-https-manifest) takes up to 16 local JSON manifests with up to 1,000 files each. It resolves approved asset IDs from local settings at transfer time and checks the exact HTTPS hostname of the initial URL and each redirect. Plans carry the asset's ID, basename, expected bytes, and SHA-256. URLs and local paths stay on the installation that uses them. The transfer verifies the package digest, and the shared verifier checks each published DAT file independently. A strong ETag and the same resolved resource are required to resume a partial download. A rotated URL can restart from byte zero.

On Windows, two isolated profiles replayed the same approved plan for the public [dmg-acid2 fixture][acid2-release]. Each followed the approved GitHub CDN redirect and handed off the verified 32,768-byte file. The app rejected an unapproved redirect, a changed asset entry, a missing local manifest, a disabled source, and an incorrect plan approval. [Manifest replay evidence](https://github.com/zevarix/retro-fetcher/issues/32#issuecomment-7394122281)

A second Windows app run checked the publisher's 240p Test Suite v1.07 ZIP from SourceForge. The 56,960-byte package matched the publisher's SHA-256. Retro Fetcher followed the approved redirect from `downloads.sourceforge.net` to `master.dl.sourceforge.net`, then verified `240p-Genesis.bin` against the independent TOSEC size and hashes. Handoff contained the 262,144-byte ROM. The ZIP's README stayed in the package. Repeating the plan reused the verified ROM. A missing URL returned HTTP 404, and removing the mirror from the approved hosts blocked the transfer. Neither failure published a file. A separate range probe returned the exact remaining bytes with the same strong ETag. [Publisher ZIP][240p-sourceforge] · [Independent TOSEC metadata][240p-tosec]

In separate Windows processes, a live Tobu Tobu Girl Deluxe ZIP transfer stopped at 32,397 of 94,387 bytes and resumed from that offset using the same URL and validator. An HTTP 429 response from a status test endpoint kept the checkpoint available. A different approved URL for the same package restarted at byte zero and produced the same verified ROM. When a renewed response sends no bytes or fails the final digest, the earlier prefix remains available. Account-backed hosted transfers remain a separate qualification case. [Windows transfer evidence](https://github.com/zevarix/retro-fetcher/issues/32#issuecomment-7394527642) · [Checkpoint fix](https://github.com/zevarix/retro-fetcher/pull/60)

The native Windows CLI at `32c645e` downloaded the same public RetroDream v1.1.2 7z using the Internet Archive and Custom HTTPS manifest adapters. The 2,416,877-byte non-solid LZMA package matched the catalog MD5 and the manifest SHA-256. Both built-in adapters used the shared verifier to hand off the 8,342,547-byte CDI, which matched the independent TOSEC digests. Replaying the Internet Archive plan reused the verified file. An incorrect DAT SHA-1 and, separately, an unapproved HTTPS redirect each prevented handoff. [Publisher and license][retrodream-source] · [TOSEC record][retrodream-tosec] · [Live qualification evidence](https://github.com/zevarix/retro-fetcher/issues/32#issuecomment-7394989827)

## User-configured sources and local workflows

| Source | Availability and coverage | Discovery, transfer, access, and formats | Sources screen |
| --- | --- | --- | --- |
| [Public GitHub Releases][github-releases] | Candidate coverage follows the user-selected public repository and tag. | Query the exact public release and download the reviewed asset ID through GitHub over HTTPS. No local credentials. Supports standalone DAT-verified assets. | **Available** — Add an explicit public release and enable the provider. |
| [Custom HTTPS manifests](sources.md#configure-a-local-https-manifest) | Coverage follows locally configured manifests. | Uses explicitly approved HTTPS hosts and a required SHA-256 for standalone files and supported ZIP and 7z packages. | **Available with local configuration** — Add a manifest to `sources.json` and enable the provider. |
| [ROM Downloader local checksum lookup][checksum-db] | Available in the comparator's local SQLite catalog. Coverage follows its indexed DATs and stored provider records, including No-Intro and Redump. | The database combines DAT checksums, provider candidates, and local download history. Its [success records][checksum-success-records] can carry the DAT's expected game digest, and provider candidate rows can hold expiring URLs. | **Reference only** — A portable lead would need a stable locator for an enabled provider, fresh listing evidence, and separate DAT verification. |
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

### In-app behavior

- Scope discovery to a public repository and release the user explicitly chooses. Portable plans record the exact repository, tag, release and asset IDs, filename, size, and optional SHA-256. Changes to the asset or listing digest require another review.
- Use the [release and asset APIs][github-assets] with bounded requests and [GitHub's public rate limits][github-rate]. Recognize transient API limits and unavailable assets. Keep signed CDN redirect targets out of plans and limit redirects to expected HTTPS GitHub release hosts. Check resource identity and the complete range before appending to a partial. A renewed redirect may require a safe restart.
- Check GitHub's asset SHA-256 when the API supplies one. Require an independent DAT size and match each supported DAT digest, including at least one MD5, SHA-1, or SHA-256. CRC-only records, hashless records, and ZIP or 7z assets require review. The sample uses SHA-256.
- The checks above used standalone HTTPS and hash tools. The in-app route uses the same shared plan review and verified-output workflow as Internet Archive.

[registry]: https://github.com/Balrog57/rom_downloader/blob/28ad44a59f16c6d3295c31f43e3c0c9d810183cb/src/core/sources.py#L715-L886
[legacy]: https://github.com/Balrog57/rom_downloader/blob/28ad44a59f16c6d3295c31f43e3c0c9d810183cb/src/core/sources.py#L23-L61
[groups]: https://github.com/Balrog57/rom_downloader/blob/28ad44a59f16c6d3295c31f43e3c0c9d810183cb/src/core/sources.py#L107-L310
[custom]: https://github.com/Balrog57/rom_downloader/blob/28ad44a59f16c6d3295c31f43e3c0c9d810183cb/src/core/sources.py#L2266-L2340
[scrapers]: https://github.com/Balrog57/rom_downloader/blob/28ad44a59f16c6d3295c31f43e3c0c9d810183cb/src/core/scrapers.py
[premium]: https://github.com/Balrog57/rom_downloader/blob/28ad44a59f16c6d3295c31f43e3c0c9d810183cb/src/core/premium_downloads.py
[checksum-db]: https://github.com/Balrog57/rom_downloader/blob/28ad44a59f16c6d3295c31f43e3c0c9d810183cb/src/core/local_database.py
[checksum-success-records]: https://github.com/Balrog57/rom_downloader/blob/28ad44a59f16c6d3295c31f43e3c0c9d810183cb/src/core/local_database.py#L1366-L1423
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
[qualified-romsxisos]: https://github.com/zevarix/retro-fetcher/issues/32#issuecomment-7405243026
[nopaystation]: https://nopaystation.com/faq
[pkg-header]: https://github.com/hrydgard/ppsspp/blob/44ba2a1c939da566894f8b80a09a425e58280720/docs/pkg_notes.md#header
[sony-store]: https://manuals.playstation.net/document/en/ps3/current/store/store.html
[hshop]: https://hshop.erista.me/wiki/using-hshop
[hshop-client]: https://hshop.erista.me/3hs
[cia-reader]: https://pyctr.readthedocs.io/en/stable/pyctr.type.cia.html
[cia-tmd]: https://pyctr.readthedocs.io/en/stable/pyctr.type.tmd.html
[vimm]: https://vimm.net/vault
[lolroms]: https://lolroms.com/
[retrogamesets]: https://retrogamesets.fr/
[rgs-vircon32]: https://retrogamesets.fr/?constructeur=56&console=220
[qualified-rgs]: https://github.com/zevarix/retro-fetcher/issues/32#issuecomment-7404765758
[startgame]: https://startgame.world/
[edgeemu]: https://edgeemu.net/
[romhustler-access]: https://romhustler.org/buy/premium
[coolrom-access]: https://coolrom.com/premium
[tobu-original]: https://tangramgames.dk/tobutobugirl/
[tobu-deluxe]: https://tangramgames.dk/tobutobugirldx/
[tobu-dats]: https://github.com/libretro/libretro-database/tree/ede7f0e392cc58af98e9755363bafa3e0bc6bc01/metadat/no-intro
[minerva]: https://minerva-archive.org/browse/
[minerva-faq]: https://minerva-archive.org/faq/
[minerva-nointro]: https://minerva-archive.org/browse/No-Intro/
[minerva-redump]: https://minerva-archive.org/browse/Redump/
[minerva-tosec]: https://minerva-archive.org/browse/TOSEC/
[myrient]: https://myrient.erista.me/
[fichier]: https://1fichier.com/
[fichier-api]: https://1fichier.com/api.html
[qualified-fichier]: https://github.com/zevarix/retro-fetcher/issues/32#issuecomment-7404604751
[qualified-seeding]: https://github.com/zevarix/retro-fetcher/issues/38#issuecomment-7404186944
[redump-optical-review]: https://github.com/zevarix/retro-fetcher/issues/30#issuecomment-7404757856
[redump-europe-pieces]: https://github.com/zevarix/retro-fetcher/issues/30#issuecomment-7404850065
[redump-optical-control]: https://github.com/zevarix/retro-fetcher/issues/30#issuecomment-7405308776
[redump-live-optical]: https://github.com/zevarix/retro-fetcher/issues/30#issuecomment-7416034951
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
[240p-sourceforge]: https://sourceforge.net/projects/testsuite240p/files/OldFiles/Sega_Genesis-MegaDrive-SegaCD_MegaCD/240p-Genesis-1.07.zip/download
[240p-tosec]: https://data.spludlow.co.uk/tosec/tosec/Sega%20Mega%20Drive%20%26%20Genesis%20-%20Applications%20-%20%5BBIN%5D/240p%20Test%20Suite%20v1.07%20%282011%29%28Urbina%2C%20Artemio%29%28PD%29
[retrodream-source]: https://github.com/Cpasjuste/retrodream
[retrodream-tosec]: https://data.spludlow.co.uk/tosec/tosec-iso/Sega%20Dreamcast%20-%20Homebrew%20-%20Applications%20-%20%5BCDI%5D/RetroDream%20v1.1.2%20%282020-12-30%29%28cpasjuste%29%28FR%29%28en%29
[verified-7z]: https://github.com/zevarix/retro-fetcher/issues/32#issuecomment-7394989827
[qualified-github]: https://github.com/zevarix/retro-fetcher/pull/25
[qualified-edgeemu]: https://github.com/zevarix/retro-fetcher/issues/34#issuecomment-7393183099
[verified-https]: https://github.com/zevarix/retro-fetcher/issues/32#issuecomment-7394587383
[qualified-torrent]: https://github.com/zevarix/retro-fetcher/issues/35#issuecomment-7393457528
[verified-optical]: https://github.com/zevarix/retro-fetcher/issues/18#issuecomment-7400056868
[release-checklist]: https://github.com/zevarix/retro-fetcher/issues/18
[standard-tosec]: https://github.com/zevarix/retro-fetcher/issues/30#issuecomment-7399059934
[hosted-recheck]: https://github.com/zevarix/retro-fetcher/issues/32#issuecomment-7399676707
