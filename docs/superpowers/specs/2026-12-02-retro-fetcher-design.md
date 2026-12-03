# Retro Fetcher design

Approved starting design.

## Purpose

Retro Fetcher is a standalone, free, open-source Rust app that finds, downloads, and verifies missing files in retro game collections. A collector can start with a full DAT, a FixDAT, or a plan someone shared. The public repository will be `zevarix/retro-fetcher`, the command will be `retro-fetcher`, and the project domain is `retrofetcher.com`.

Retro Distro users can open its metadata-only Logiqx FixDAT export in Retro Fetcher. After Retro Fetcher finishes, they can review the verified files through Retro Distro’s existing import workflow.

## Built-in discovery and downloads

One Retro Fetcher installation handles source discovery, plan review, transfers, and verification. Its Rust core owns the queue, progress reporting, Stop and Resume, and the outcome for each file.

The first provider is Retro Fetcher’s built-in Internet Archive adapter. It reads item listings and performs approved downloads inside the app. IA-Get is a reference for Internet Archive behavior such as resumable transfers and transfer checksum checks. Shareable plans use Retro Fetcher’s own format.

## User workflow

1. Open a full Logiqx DAT, a FixDAT, or a saved plan. For a DAT, choose source scopes and resolve candidates. Begin with user-selected Internet Archive items.
2. Review the candidate files, destination estimate, and remaining gaps. Show the provider and evidence for each match. A name-only match is a candidate until its bytes pass the DAT checks.
3. Export a versioned JSON plan or run the approved entries. Another person can import the plan, choose their own destination and access, review the queue, and start it.
4. Download to a staging folder with progress, Stop, and Resume. Verify the contents against the expected DAT records, including individual ROMs inside ZIPs. Retain a per-component result with the provider, source file, and verification outcome.
5. Offer a folder of verified files and a result summary. Use Retro Distro’s existing source scan and import review for the first handoff. Retro Distro owns catalog and archive changes, including import approval and refreshed completeness results.

A direct Internet Archive item or file URL will also be able to enter the same review and transfer queue for ordinary downloads. The DAT-to-plan-to-verification workflow is the first proof.

## Portable plan and source preferences

- The plan identifies its schema version and input catalog. It carries the expected component names, sizes, available DAT hashes and set relationships, plus each approved provider and exact file locator. An Internet Archive locator contains the item ID and relative file path. A container’s transfer checksum and the expected ROM hashes are distinct fields.
- A portable plan carries enough metadata to verify its approved files on another machine. Credentials, output folders, and partial-download state stay local. Opening an imported plan reads its metadata and shows the queue for approval. Validate provider locators and destination paths, preserve existing files, and show unresolved or unsupported entries with reasons.
- Source preferences use a saved order and an enable switch per source. New searches prioritize enabled, compatible sources in that order. A saved plan uses its approved locators. Disabled or unavailable sources are shown for review. The user can enable a source or approve a replacement and save the revised selection.
- Start with one working Internet Archive adapter. The provider model supports additional sources and targeted catalogs. The provider inventory reviewed in `rom_downloader` informs later adapter priorities. Each source can be enabled when its adapter is usable and verified.

## App and repository structure

Use a Rust core with a CLI and a native GPUI Kit desktop interface over the same plan, queue, and progress model. Prove the first workflow in the CLI. Carry over the familiar appearance, sidebar, tables, and operation controls from Retro Distro using public dependencies and reusable design patterns. Build source toggles and drag-to-reorder settings in the desktop slice.

Start the public repository with a minimal Rust scaffold, a README that describes the current project stage, this design, and the first GitHub issues. The repository uses **Apache-2.0** to match Retro Distro. Maintainers use Tailor for the license, security policy, and repository settings. They set the intended values in `.tailor.yml` and review `tailor baste` before applying changes. Contributors use Cargo and the standard Rust toolchain. Use Rust Coding Standards for new and changed Rust. Keep code direct and readable. Authors review their diff and describe how they tested it. Maintainers record the exact review and RCS revision before a merge.

The public repository contains original project files, metadata-only examples, and references to upstream tools. Collection contents, credentials, and machine-specific data stay local. Domain hosting and release packaging are separate work.

## Choices for the first working milestone

These are proposed defaults for the initial proof.

- Verify the ROM rows explicitly listed in the DAT. Preserve parent and clone relationships as context and show components that depend on resolving inherited or merged sets as needing review.
- Resolve from user-selected Internet Archive item file listings. Show ZIPs with suitable listing evidence as candidates and inspect their members after the approved transfer. Searching inside remote ZIPs during discovery can be evaluated separately.
- Stage only the requested members that pass verification. Keep transfer containers and partial files outside the folder offered for import. Pass that folder to Retro Distro’s existing source scan. An automated handoff and provenance import can follow after the file-based workflow works.
- Use public, authorized source files for the cross-machine proof. Keep provider authentication local when restricted-source support is added.
- Match the expected size and the supported digests supplied by the DAT. Require an MD5, SHA-1, or SHA-256 match for verified handoff in the first milestone. Surface CRC-only and hashless rows for review.

## First working milestone

- Open an actual Retro Distro FixDAT and a full DAT for a small authorized test collection. Check that the requested components, sizes, and digests are preserved.
- Resolve a batch from Internet Archive, preview the exact source files, and export it. On a clean second machine, install Retro Fetcher and complete the same plan using its built-in download and verification workflow.
- Stop and resume a transfer. Check the final results for a verified file, a verified ZIP member, and an unresolved or mismatched component. Confirm that extra ZIP members stay out of the folder offered for import.
- Review the staged files in Retro Distro and check which catalog gaps closed after import. Exercise the workflow without publishing collection files.

After the design is approved, the first delivery is the public repository and its verified scaffold. The follow-on issues cover the portable plan, first transfer and verification workflow, and desktop experience.

## References

- [IA-Get as an Internet Archive download reference](https://github.com/wimpysworld/ia-get)
- [Tailor quick start and preview](https://github.com/wimpysworld/tailor#quick-start)
