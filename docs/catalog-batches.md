# Run several catalogs together

The desktop and CLI share a Rust core that retains several DAT or FixDAT catalogs in one reviewed run. Each catalog keeps its original content identity, version, set names, component hashes, selected sources, and region scope. A batch uses one workspace and transfer cache, with separate verification and outcomes for every catalog component.

## Before you start

- [Install Retro Fetcher](install.md) and prepare the DATs, FixDATs, or saved DAT plans you want to use. A DAT describes expected files; it does not contain those files.
- Configure the sources you intend to use on this installation. A portable plan carries selected source locators, but does not enable providers or supply local credentials and settings.
- Choose a download folder, including a populated folder or one used by earlier runs. A new folder's parent must already exist. Fetcher checks the proposed output paths and preserves unrelated files. Use **Open download folder** to continue a saved run; choose the intended run if several share the folder.

This guide covers DAT/FixDAT batches. A direct Internet Archive URL review has a separate listing-verification workflow and cannot be added as a DAT catalog with `plan-batch`.

## Run a batch in the desktop

1. In **Plan**, choose **Open catalog or request…** for the first local DAT or
   FixDAT, then **Add catalog or request…** for another catalog. Use
   **Open saved plan…** to start
   from a saved review, or choose catalogs in **Browse catalogs** and add them
   to the plan. Confirm each catalog's identity and intended region scope.
2. If you are viewing one catalog, choose **Change catalog → All catalogs**
   to inspect the whole batch. Use **Find remaining sources**, or check an
   individual catalog, then review the resulting candidates and any required
   checks.
3. Choose **Review selected download**. Confirm the catalog identities, selected
   files, transfer and output estimates, and separate counts for components
   without a selected usable source and components skipped or outside the
   selected regions. You can approve a useful subset without completing every
   catalog.
   If **Download review needs attention** appears, correct the reported problem
   and use the offered **Review sources** or **Review again** action. Confirm
   that the resulting summary describes the catalogs you intend to download.
4. Choose the download folder, then **Check folder**. Resolve any reported
   output-path conflicts and wait for **Folder checked for this reviewed batch.**
   Review torrent sharing when it applies, or choose **Download only**. Start
   with **Start download**, or **Download and share** when the reviewed sharing
   choice is enabled.
5. Use **Activity** to inspect progress and outcomes. After the run, check
   **Retro Distro handoff** for the currently verified subset and use the
   recovery guidance below for remaining work.

**Export plan** is optional. Use it when you want a portable copy of the review; you can start a desktop download without exporting one first. Starting the run saves its approved definition in the workspace.

![Two controlled catalogs in Plan, with two ready components and one component still without a source.](screenshots/batch-catalogs.png)

Intel macOS, light theme, development build `2b44a78`. The two catalogs retain
their separate identities. Two components are ready; the third still needs a
source. [View full-size screenshot](screenshots/batch-catalogs.png)
· [Capture provenance](screenshots/README.md#batch-review)

![Download review for two catalogs: two selected components, one without a usable source, zero skipped, and one unique source transfer.](screenshots/batch-download-review.png)

Intel macOS, light theme, development build `2b44a78`. The destination has passed
**Check folder**. Review the two selected components and the one component still
without a usable source before **Start download**. Both selections use the same
source asset, so the transfer estimate is 32.0 KiB while component output totals
64.0 KiB. [View full-size screenshot](screenshots/batch-download-review.png)
· [Capture provenance](screenshots/README.md#batch-review)

## Discover sources in the desktop

Adding a catalog supplies the expected files and their verification metadata. Source discovery then finds files that can enter Download review. The **Catalogs in your plan** overview compares readiness across every catalog, including catalogs that have no selected sources.

| State | Meaning and next action |
| --- | --- |
| Selected sources | Files with an eligible source for Download review. The actual bytes still need verification. |
| Unchecked | Search has not established a result in the current review. Check sources again. An imported plan may have no saved discovery history. |
| Search deferred | A search or metadata check did not reach this entry. Internal work batches advance automatically; use **Continue search** after stopping or when work remains unfinished. |
| No match | The checked source listings had no compatible match. Review another source or scope. |
| Needs review | A candidate needs a choice or another check, or the DAT itself requires review. Open the file details for the reason. |
| Source review | A selected source needs attention under the current source settings. Resolve that source issue before starting its transfer. |
| Skipped | The file is outside the selected download. |

Use **Find remaining sources** to check unfinished catalogs in one operation. The progress identifies the catalog being checked. Stop retains completed search work; start the remaining search again to continue. Individual catalog cards also offer **Find sources** or **Continue search**. Source failures remain visible, with **Retry remaining checks** for a recoverable check.

Requests have individual timeouts and bounded response sizes. A full search can continue through multiple internal batches. During one search, the desktop reuses MiNERVA system metadata and configured Internet Archive, GitHub release and HTTPS manifest listings across catalogs. A rate limit pauses further requests to that provider for the rest of the search. Other enabled providers remain available in their configured order. Start a new search after the provider’s retry interval to refresh unavailable listings. With torrent checks enabled, it checks exact paths and boundary pieces against the system metadata. With checks disabled, it reads directory listings without contacting peers. Open **Activity → Catalog activity → Show diagnostics** after discovery to see request counts and timings. The Plan counts show which files are ready for review. Verification happens during download.

**Review selected download** supports a partial batch. The review shows which catalogs and files are selected and which entries still need discovery or review. Selected transfer progress covers that approved subset; the full catalog coverage can remain incomplete.

Portable plans retain selected sources, skips, catalog identity and region scope. They do not retain all transient provider-search notes. After reopening, a source-less row with no retained search evidence is **Unchecked**; search it again to establish current availability.

## Prepare files that still need sources

After a partial run, open **Activity** or **Retro Distro handoff** and choose **Prepare remaining sources…**. This also works after reopening the original approved download folder.

The app creates a new plan for entries that had no selected source in the original approval. Previously selected entries are skipped in this plan, preserving the original catalog order, row identities and regions. For a stopped transfer, choose **Resume** in Activity. To review only failures, choose **Retry failed…**. This source-selection step makes no claim about whether an earlier file is still present; Handoff and Retry retain their current-file checks.

Use **Find remaining sources**, inspect the resulting choices, then choose **Review selected download**. You can use the earlier download folder when the new output paths do not conflict. Each approval has separate recovery state, so the original plan, results and completed output stay intact. A changed source set cannot replace the original run's frozen approval.

If you already prepared a plan for this run, Activity and Handoff show **Return to Plan**. Your current source selections stay in place. If the current draft has unrelated scope changes, the app offers a choice to keep it or start a new plan. Export an edited draft when you want to retain a portable copy before replacing it.

Sharing a visible destination does not copy earlier completion claims into a new run. Review each run's verified subset through its ordinary Handoff workflow.

## Compose and approve a batch from the CLI

Discover and review sources in each catalog's ordinary plan first. Combine the reviewed plans into a new file:

```sh
retro-fetcher plan-batch collection-batch.json first-reviewed.json middle-reviewed.json last-reviewed.json
retro-fetcher preview collection-batch.json
retro-fetcher download collection-batch.json --workspace collection-workspace --approve PLAN_SHA256
```

Replace `PLAN_SHA256` with the exact hash printed by `preview`. Source settings remain local to the installation. BitTorrent still requires local enablement or `--allow-peers` for the CLI run.

If discovery used `--sources sources.json`, the later download does not inherit that option. It reads the installation's local source preferences. Use the same configured preferences for both operations; see the [contributor workflow's source-setting explanation](contributor-workflow.md#2-find-possible-sources).

The CLI reports **skipped**, **unresolved** and **needing review** separately.
Skipped rows were excluded by the selection or region filter. Unresolved
rows still need a source. For rows needing review, check the reason shown
in the plan or results. A retry reports only the rows it processes.
Use `workspace-status` for the whole run and `handoff` to recheck current files.

Per-component `bytes_downloaded` values can repeat the size of a shared prepared
source. Do not sum those fields to measure unique network traffic.

The output must be a new file. An exact duplicate DAT is rejected explicitly; identical display names are permitted when the original DAT content identities differ. Catalog order fixes the run's row numbers. Existing single-catalog plan, FixDAT, ZIP, and Archive-files commands retain their existing behavior. `plan-batch` accepts DAT/FixDAT plans; it does not turn Archive-files reviews into DAT catalogs.

A batch can contain up to 256 catalogs, 64 MiB of portable metadata, 500,000 set and component records and 500,000 reviewed member records. Reviewed member records include boundary companions. A single torrent can contain up to 100,000 files. The metadata worker continues automatically after each group of up to 8,192 candidates. The separate limit of 8,192 approved members for sharing still applies.

## Identity and counting

The portable format remains `retro-fetcher-batch`, schema version 1. Its catalog entries contain the original effective Plan and optional region label. A synthetic combined DAT identity is never substituted for the originals.

| Value | Meaning |
| --- | --- |
| Catalog SHA-256 | Identity of the exact original DAT bytes |
| Catalog row | Zero-based component index within that catalog |
| Run row | One-based ordinal in the frozen ordered batch; used by retry commands |
| Run SHA-256 | Identity of the exact reviewed definition retained by the workspace |

Selected, skipped, unresolved, verified, and remaining counts refer to catalog
components. Transfer estimates count identical complete source locators once
across the batch. Output-byte estimates count each requested component, even
when catalogs share content. The same downloaded file can therefore satisfy
components in more than one catalog. Unknown transfer sizes and torrent boundary
overhead remain explicit.

Skipping a component removes it from the selected download; it does not verify
that component. Handoff's remaining count still includes skipped components
that have not been verified.

Every component is checked against its own DAT evidence. Sharing a physical transfer does not make another catalog's component verified. Conflicting output paths, file/directory prefix collisions, contradictory expected digests, and inconsistent torrent file identities fail before approval creates a destination. Compatible shared outputs still pass the existing current-file and no-clobber checks during execution.

## Saved approval and reopening

Portable metadata and a prepared `BatchRun` do not authorize transfer effects. Approval saves a complete reviewed batch definition in the workspace. Every Batch start requires that saved definition, its exact fingerprint, and the same ordered Plans and region labels. A legacy hash marker alone cannot approve a Batch.

The CLI checks `--approve` against the exact input file bytes before it creates anything. It then reports the actual saved run hash. The workspace's canonical formatting can make that hash differ from a compact input file's hash. Read-only reopening accepts formatting differences only when the complete parsed definition is equal; source, membership, order, or scope changes are rejected. The saved bytes are not rewritten to make an input fit.

Region-bearing definitions must already contain their effective scope. The region filter selects verified output, not the physical BitTorrent piece window. A version 8 DAT plan distinguishes region-only skipped rows from deliberate exclusions: exact reviewed neighboring members can supply required boundary bytes without becoming selected outputs. The existing torrent companion review shows transport overhead separately; approval never adds these neighbors to Handoff or sharing. Older plans remain readable with their existing conservative skip semantics. Import rejects an inconsistent definition instead of silently projecting a different selection under its old fingerprint.

Keep the complete download folder when reopening a desktop run. Its hidden
`.retro-fetcher/` directory contains each run's reviewed plan, transfer cache,
and results; the visible completed files alone do not restore a run.
**Open download folder** offers **Choose a saved run** when several reviews
share the folder. Match the catalog names, component count and **Review**
identifier, then choose **Open run**. **Cancel** or Escape leaves the current
draft or run unchanged.

Opening a saved batch restores its recorded outcomes in Activity without a
full content scan. Use **Check folder** to recheck existing destination bytes,
or **View Handoff** to verify the current extracted files against the catalogs.
Retry verifies the selected work at execution; a new Start still performs the
full destination admission check. Previously recorded outcomes are not a fresh
qualification of the files on disk.

Existing single-run workspaces remain readable in place. Direct CLI workspaces
keep their original layout. A CLI single-plan download in a direct workspace
does not automatically save `reviewed-plan.json`, so retain its original plan
file as well. See the [workspace layout reference](contributor-workflow.md#know-which-files-belong-to-which-surface).

## Share a download folder

Folder names, catalog systems, providers, and downstream applications do not restrict destination choice. Different runs can use one visible folder when their actual outputs are compatible. Files with the same name in different subdirectories remain distinct. Fetcher checks file/directory conflicts, filesystem aliases, and redirected paths before admission, then checks again when publishing.

An existing file is reused only when its bytes can be verified for the current approved output. A different or unverifiable file produces a conflict identifying its path; it is never silently overwritten or renamed. Raw torrent containers require adequate current-run verification proof, so a matching filename or length alone is insufficient. An existing run can continue using its own verified publication records.

In **Settings → Storage**, choose the saved run whose cache you want to inspect. The selected run's review lists the exact removable files. Other runs and unrelated destination contents remain outside that cleanup. Cancelling the run selector preserves the prior inspection or review.

Folder review may read existing output files to verify their bytes. **Stop** cancels that check; checking a folder does not start a transfer or remove existing content.

## Stop, inspect, and retry

Choose recovery for the saved run whose transfers you want to continue. A new or changed review starts a separate run:

| What remains | Action |
| --- | --- |
| Selected transfers were stopped or have not run yet | Reopen the download folder, select the saved run if needed, and choose **Resume**. For other unfinished transfers, use **Retry remaining…**. Either review includes eligible failures. |
| A selected transfer failed | Inspect the component's details and resolve the source or local prerequisite. Choose **Retry failed…** to review failures alone. If only failed transfers remain, this is the only bulk retry. |
| A partial transfer requires a restart | Select the failed component in Activity and choose **Review partial restart…**. Check the saved bytes and any other components using them. Bulk retry skips this row. See the [desktop and CLI restart procedure](troubleshooting.md#when-a-partial-transfer-must-start-again). |
| A component never had a selected source | Use **Prepare remaining sources…** to make a new review. The same destination can be used when output paths do not conflict. |
| A selected file needs a different source | Create a replacement review. It gets separate recovery state and can share a compatible destination. Keep the original run intact. |
| Output may have changed outside Fetcher | Recheck Handoff against the actual files before using its folder. |

Retry preserves the saved catalog order, selections, and workspace. Already verified rows are excluded from bulk retry; any existing output encountered during execution is checked before reuse. A successful retry can still leave components with no selected source.

Use the same portable plan and workspace to resume the entire run. A row not visited before Stop remains Pending. To inspect or retry a particular frozen run row:

```sh
retro-fetcher workspace-status collection-batch.json --workspace collection-workspace
retro-fetcher workspace-status collection-batch.json --workspace collection-workspace --export-csv results.csv
retro-fetcher download collection-batch.json --workspace collection-workspace --approve PLAN_SHA256 --retry-row 4
```

Retry and partial restart require the existing approved workspace; they do not create a new one. `--restart-row 4` applies the existing inspected partial-restart workflow. The exact source and recovery record must still match the run fingerprint, global ordinal, catalog identity, and catalog-local row. A retry checks the selected row's source settings without requiring unrelated providers to be enabled.

Use the one-based **run row** reported by `workspace-status`, not a catalog-local index or the current position in a filtered desktop table. Keep `PLAN_SHA256` tied to the exact input file you pass to `download`; preview that file again if necessary. Do not substitute a different saved-run hash merely because the workspace reports it.

Batch result CSV prefixes the existing catalog/component columns with `run_row` and zero-based `catalog_row`. It verifies their alignment with the frozen definition before export. Keep the original plan and workspace when creating a replacement-source plan for a separate run.

## Recover a separate copy from a retained ZIP

A downloaded ZIP can fail verification because its only member contains extra
bytes at the end. The complete member still fails. In the desktop app you can
check whether the beginning of the member exactly matches an entry in the
saved catalog. Inspection works offline and leaves the original ZIP intact.

1. Open the saved download folder. In **Activity**, choose **Inspect retained
   ZIPs…**, select the verification failures to check and choose **Inspect
   selected**. Stop discards partial inspection results.
2. Compare the requested entry with the match. Fetcher checks the entire
   member, including its ZIP checksum. A proposed copy must match the exact
   catalog length, SHA-256 and every other declared digest. Missing evidence
   or more than one possible identity prevents a copy.
3. Choose **Review copies**. Start with **Select original matches** to include
   only files matching their own requests. A different revision needs its own
   confirmation. If the matching entry was never selected, acknowledge that
   separately. Copying a different revision leaves the requested one missing.
4. Click **Choose destination…** and select a parent folder outside the
   download folder. Check the proposed paths, byte counts and digests,
   including any choices hidden by a filter. Cancel to leave the folder
   unchanged, or choose **Create verified copies**.
5. Wait for the new files and the original Handoff to be checked. **Combined
   coverage** counts each catalog entry once. Original failures and Handoff
   results stay separate. No transfer, sharing or import starts.

Each reviewed set gets a new subfolder. Its `files` directory contains the
copies. Keep the adjacent `recovery.json` receipt with them. To verify the
copies after reopening the run, choose **Inspect retained ZIPs…** and then
**Recheck copies…**. Select the same parent folder you chose in step 4.

If you stop during creation, keep the reported folder. Incomplete work may
remain in `staging`. If the `files` directory was already published, recheck
it before trying again. Missing or changed files cannot count as verified.
Fetcher never overwrites an existing set. To make a fresh set, review a
different destination.

## Verified Handoff and sharing

```sh
retro-fetcher handoff collection-batch.json --workspace collection-workspace
```

Handoff inspects the current verified tree against all catalogs, rechecks the actual files, and reports each catalog separately, including catalogs with no completed output. It returns the qualified internal verified root and explicit remaining components. Inspect that folder through Retro Distro's existing reviewed import workflow.

Follow [Bring verified files into Retro Distro](retro-distro-handoff.md) for partial results, folder selection, and the separate Retro Distro import review. The CLI Handoff command requires at least one currently DAT-verified file; the desktop can also display an empty result without offering a folder to copy.

The clean desktop download destination remains separate from this internal DAT-qualified Handoff root. Torrent downloads retain their actual raw file or archive paths in the visible destination. Only separately verified DAT components contribute to Handoff.

Persisted torrent-sharing jobs can reopen either Single or Batch definitions. Batch completion and receipt checks require the full approved snapshot and matching catalog-local origins as well as frozen global rows. Sharing deduplicates an identical physical torrent member after each selected catalog component's receipt has been checked.

Sharing has its own Pause, Resume, and Stop controls. Stopping a download does not stop every sharing job from earlier runs. Selecting a different catalog also does not change the sharing session's ownership.

## Application integration

`BatchSession` is the editable catalog tray. Selecting a catalog changes inspection only. `prepare_run` freezes a separate `BatchRun`, so subsequent membership, region, source, or view changes cannot redirect approved work.

For background catalog discovery, call `begin_catalog_work` to receive an isolated Session and its token. Return it through `complete_catalog_work`. The token binds the originating draft, exact catalog, and revision. Newer work, successful edits, removal/re-addition, and an accepted result retire old tokens. Selection changes and work on another catalog do not. Stale results return `false`; invalid current results return an error without replacing the draft.

The shared borrowed run view supplies original catalog/component references and fixed ordinals to estimates, transfers, recovery, sharing, and Handoff. Presentation consumers should retain those identities rather than deriving ownership from whichever catalog is currently visible.

Implementation references: [catalog batch](../src/application/catalog_batch.rs),
[frozen run](../src/application/batch_run.rs),
[desktop recovery](../gui/src/window/batch_recovery.rs), and
[source continuation](../gui/src/window/continuation.rs).
