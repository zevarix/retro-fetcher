# Understand DATs and FixDATs

A DAT describes what belongs in a collection. It is not a collection of game
files, a download link, or permission to obtain the listed content. Retro
Fetcher uses the metadata to decide which candidate files need review and what
the acquired bytes must match.

## Catalog, set, and component

A catalog groups expected sets, usually for a system or collection. A set may
describe a single cartridge image or several related files, such as the tracks
and descriptors of a disc. A component is one expected file within a set.

Logiqx XML catalogs can supply a catalog name and version, set relationships,
component names, sizes, and hashes. Retro Fetcher retains the identity of the
original catalog bytes so two versions with the same display name do not become
the same catalog. It can check CRC32, MD5, SHA-1, and SHA-256 when supplied.

A filename alone is not evidence of identical bytes. Different revisions,
regions, translations, and dumps can have similar names. A digest comparison
helps identify the intended content; see [Verification explained](verification.md).

## Choose the catalog that matches your goal

| Catalog family | Typical scope |
| --- | --- |
| No-Intro | Cartridge and other non-optical media sets, including many handheld and console collections. |
| Redump | Optical-disc preservation metadata, including sets with several components. |
| TOSEC | Historical computer, console, and other software/media collections. |

These are catalog publishers, not necessarily file hosts. Browse can obtain
catalog metadata from a mirror, while the selected source adapters perform
candidate discovery and transfers. A matching publisher name does not establish
that a particular download is available or authorized.

Use a catalog revision appropriate to the files you intend to verify. Keep the
original metadata so a later catalog update does not silently change what a
saved run was meant to obtain.

## Full DAT or FixDAT?

| Input | What it describes |
| --- | --- |
| Full DAT | The expected contents of the selected catalog. |
| FixDAT | The gaps found when a collection was compared with a catalog, at the time of that comparison. |
| Portable plan | A reviewed or editable acquisition definition derived from the metadata; it can retain selected sources and skips. |

For example, imagine a catalog with three expected components named A, B, and C.
A collector has verified A and C in Retro Distro. A FixDAT may describe only B.
If Retro Fetcher obtains and verifies B, that completes the FixDAT, not a fresh
scan of the original collection. Import the verified file through Retro Distro's
reviewed import, then refresh completeness against the original catalog.

A FixDAT does not contain the original game files or the current state of the
collector's folders. If the collection changes after export, generate a new
FixDAT when you need a fresh description of its gaps.

## Regions narrow the plan

The app recognizes region tags in trailing parenthesized DAT set names.
For example, a set labeled "Example (USA, Europe)" can match either USA or Europe.
A USA selection does not automatically include World or untagged sets. Region
labels are inferred from supported naming tags, not from an independent test of
a game's language or contents.

Choose the intended region for each catalog before reviewing a download. Changing
the region narrows the effective plan without editing the underlying DAT.
The effective exported plan marks excluded rows skipped and removes their
selected sources. An approved run keeps its reviewed scope.

Check the actual sets and counts rather than assuming a region name describes
every variant you want. The [region implementation](../src/application/regions.rs)
defines recognized tags and projection behavior.

## Open metadata, then review files

Retro Fetcher accepts supported Logiqx DAT/XML metadata and ZIPs containing
exactly one regular unencrypted DAT/XML catalog. A folder of game files or a ZIP
of game payloads is not a DAT import. Some metadata records can require review
or be unsupported; the parser's result is the authority for that input.

Start with [the small verified sample](getting-started.md), choose metadata in
[Browse catalogs](browsing-catalogs.md), or use
[Retro Distro's FixDAT handoff](retro-distro-handoff.md). A catalog identifies the
expected files; only approved downloads and verification can establish the
acquired result.

Implementation references: [DAT parser](../src/dat.rs),
[portable plan](../src/plan.rs), and
[catalog batches and identity](catalog-batches.md#identity-and-counting).
