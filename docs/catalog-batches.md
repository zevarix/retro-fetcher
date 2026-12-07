# Run several catalogs together

The desktop and CLI share a Rust core that retains several DAT or FixDAT catalogs in one reviewed run. Each catalog keeps its original content identity, version, set names, component hashes, selected sources, and region scope. A batch uses one workspace and transfer cache, with separate verification and outcomes for every catalog component.

## Discover sources in the desktop

Adding a catalog supplies the expected files and their verification metadata. Source discovery then finds files that can enter Download review. Open **Catalogs in plan** to compare readiness across every catalog, including catalogs that have no selected sources.

| State | Meaning and next action |
| --- | --- |
| Selected sources | Files with an eligible source for Download review. The actual bytes still need verification. |
| Unchecked | Search has not established a result in the current review. Check sources again. An imported plan may have no saved discovery history. |
| Search deferred | A bounded provider search reached its limit. Use **Continue search** to check more entries while retaining earlier choices. |
| No match | The checked source listings had no compatible match. Review another source or scope. |
| Needs review | A candidate needs a choice or another check, or the DAT itself requires review. Open the file details for the reason. |
| Source review | A selected source needs attention under the current source settings. Resolve that source issue before starting its transfer. |
| Skipped | The file is outside the selected download. |

Use **Find remaining sources** to check unfinished catalogs in one operation. The progress identifies the catalog being checked. Stop retains completed search work; start the remaining search again to continue. Individual catalog cards also offer **Find sources** or **Continue search**. Source failures remain visible, with **Retry remaining checks** for a recoverable check.

Each search keeps the existing provider request, time and candidate limits. A completed search pass can leave deferred entries or source problems. Its completion message reports the catalog's actual readiness. It does not mean every file is ready to download.

**Review selected download** supports a partial batch. The review shows which catalogs and files are selected and which entries still need discovery or review. Selected transfer progress covers that approved subset; the full catalog coverage can remain incomplete.

Portable plans retain selected sources, skips, catalog identity and region scope. They do not retain all transient provider-search notes. After reopening, a source-less row with no retained search evidence is **Unchecked**; search it again to establish current availability.

## Prepare files that still need sources

After a partial run, open **Activity** or **Retro Distro handoff** and choose **Prepare remaining sources…**. This also works after reopening the original approved download folder.

The app creates a new plan for entries that had no selected source in the original approval. Previously selected entries are skipped in this plan, preserving the original catalog order, row identities and regions. Failed or stopped transfers that already had sources remain available through the original run's **Retry** flow. This source-selection step makes no claim about whether an earlier file is still present; Handoff and Retry retain their current-file checks.

Use **Find remaining sources**, inspect the resulting choices, then choose **Review selected download**. Choose a new download folder for the new approval. The original folder, approved plan, results and completed output stay intact. A changed source set cannot replace the original workspace's frozen approval.

Preparing again from the same run keeps a continuation plan already in progress. If the current draft has unrelated scope changes, the app offers a choice to keep it or start a new plan. Export an edited draft when you want to retain a portable copy before replacing it.

This flow does not combine old and new output folders or copy previous completed files into the new destination. Review each verified folder through the ordinary Handoff workflow.

## Compose and approve a batch

Discover and review sources in each catalog's ordinary plan first. Combine the reviewed plans into a new file:

```sh
retro-fetcher plan-batch collection-batch.json first-reviewed.json middle-reviewed.json last-reviewed.json
retro-fetcher preview collection-batch.json
retro-fetcher download collection-batch.json --workspace collection-workspace --approve PLAN_SHA256
```

Replace `PLAN_SHA256` with the exact hash printed by `preview`. Source settings remain local to the installation. BitTorrent still requires local enablement or `--allow-peers` for the CLI run.

The output must be a new file. An exact duplicate DAT is rejected explicitly; identical display names are permitted when the original DAT content identities differ. Catalog order fixes the run's row numbers. Existing single-catalog plan, FixDAT, ZIP, and Archive-files commands retain their existing behavior. `plan-batch` accepts DAT/FixDAT plans; it does not turn Archive-files reviews into DAT catalogs.

The batch is bounded as a whole: at most 256 catalogs, 64 MiB of portable metadata, 500,000 set/component records, and the existing shared torrent-review member limit. A large incoming catalog cannot bypass these limits by being individually valid.

## Identity and counting

The portable format remains `retro-fetcher-batch`, schema version 1. Its catalog entries contain the original effective Plan and optional region label. A synthetic combined DAT identity is never substituted for the originals.

| Value | Meaning |
| --- | --- |
| Catalog SHA-256 | Identity of the exact original DAT bytes |
| Catalog row | Zero-based component index within that catalog |
| Run row | One-based ordinal in the frozen ordered batch; used by retry commands |
| Run SHA-256 | Identity of the exact reviewed definition retained by the workspace |

Selected, skipped, unresolved, verified, and remaining counts refer to catalog components. Transfer estimates count identical complete source locators once across the batch. Output-byte estimates count each requested component, even when catalogs share content. Unknown transfer sizes and torrent boundary overhead remain explicit.

Every component is checked against its own DAT evidence. Sharing a physical transfer does not make another catalog's component verified. Conflicting output paths, file/directory prefix collisions, contradictory expected digests, and inconsistent torrent file identities fail before approval creates a destination. Compatible shared outputs still pass the existing current-file and no-clobber checks during execution.

## Saved approval and reopening

Portable metadata and a prepared `BatchRun` do not authorize transfer effects. Approval saves a complete reviewed batch definition in the workspace. Every Batch start requires that saved definition, its exact fingerprint, and the same ordered Plans and region labels. A legacy hash marker alone cannot approve a Batch.

The CLI checks `--approve` against the exact input file bytes before it creates anything. It then reports the actual saved run hash. The workspace's canonical formatting can make that hash differ from a compact input file's hash. Read-only reopening accepts formatting differences only when the complete parsed definition is equal; source, membership, order, or scope changes are rejected. The saved bytes are not rewritten to make an input fit.

Region-bearing definitions must already contain their effective scope. Import checks that excluded components and torrent piece companions agree with that scope. It rejects an inconsistent definition instead of silently projecting a different selection under its old fingerprint.

## Stop, inspect, and retry

Use the same portable plan and workspace to resume the entire run. A row not visited before Stop remains Pending. To inspect or retry a particular frozen run row:

```sh
retro-fetcher workspace-status collection-batch.json --workspace collection-workspace
retro-fetcher workspace-status collection-batch.json --workspace collection-workspace --export-csv results.csv
retro-fetcher download collection-batch.json --workspace collection-workspace --approve PLAN_SHA256 --retry-row 4
```

Retry and partial restart require the existing approved workspace; they do not create a new one. `--restart-row 4` applies the existing inspected partial-restart workflow. The exact source and recovery record must still match the run fingerprint, global ordinal, catalog identity, and catalog-local row. A retry checks the selected row's source settings without requiring unrelated providers to be enabled.

Batch result CSV prefixes the existing catalog/component columns with `run_row` and zero-based `catalog_row`. It verifies their alignment with the frozen definition before export. Keep the original plan and workspace when creating a replacement-source plan for a separate run.

## Verified Handoff and sharing

```sh
retro-fetcher handoff collection-batch.json --workspace collection-workspace
```

Handoff inspects the current verified tree against all catalogs, rechecks the actual files, and reports each catalog separately, including catalogs with no completed output. It returns the qualified internal verified root and explicit remaining components. Inspect that folder through Retro Distro's existing reviewed import workflow.

The clean desktop download destination remains separate from this internal DAT-qualified Handoff root. Torrent downloads retain their actual raw file or archive paths in the visible destination. Only separately verified DAT components contribute to Handoff.

Persisted torrent-sharing jobs can reopen either Single or Batch definitions. Batch completion and receipt checks require the full approved snapshot and matching catalog-local origins as well as frozen global rows. Sharing deduplicates an identical physical torrent member after each selected catalog component's receipt has been checked.

## Application integration

`BatchSession` is the editable catalog tray. Selecting a catalog changes inspection only. `prepare_run` freezes a separate `BatchRun`, so subsequent membership, region, source, or view changes cannot redirect approved work.

For background catalog discovery, call `begin_catalog_work` to receive an isolated Session and its token. Return it through `complete_catalog_work`. The token binds the originating draft, exact catalog, and revision. Newer work, successful edits, removal/re-addition, and an accepted result retire old tokens. Selection changes and work on another catalog do not. Stale results return `false`; invalid current results return an error without replacing the draft.

The shared borrowed run view supplies original catalog/component references and fixed ordinals to estimates, transfers, recovery, sharing, and Handoff. Presentation consumers should retain those identities rather than deriving ownership from whichever catalog is currently visible.
