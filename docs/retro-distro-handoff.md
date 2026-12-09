# Bring verified files into Retro Distro

Use Handoff to identify files that currently match the approved DAT or FixDAT,
then review their import in Retro Distro. A partial download can provide useful
verified files. Fetcher does not import them into a Retro Distro collection
automatically.

## Before you start

You need a DAT/FixDAT-based run, its approved workspace, and at least one
currently verified component before Handoff can offer a folder. Direct Internet
Archive URL downloads use listing verification and do not provide DAT Handoff.

Keep the original full DAT and the catalog scope that produced a FixDAT. The
FixDAT describes the gaps you selected at that time; completing it does not prove
that the larger collection is complete. Keep the original saved plan too when
using a CLI single-plan workspace, which does not automatically retain a JSON
plan snapshot.

## Start with your collection gaps

If Retro Distro saved a collection request, keep its JSON beside the companion
FixDAT. In Plan, choose **Open catalog or request…** to open the JSON. The CLI
accepts the same file with `preview-dat` and `plan`. Fetcher checks the companion
before showing the plan and retains the exact request with that catalog.
You can add collection requests and ordinary DATs to the same batch.

1. In Retro Distro, review completeness for the catalog and scope you want to
   complete, then preview and save its FixDAT. Keep the original full DAT.
2. In Fetcher, open that FixDAT or its saved plan, find and review exact sources,
   and choose **Review selected download**. Check the selected files and remaining
   gaps, choose a download folder, and select **Check folder**. Resolve any
   output conflicts, then start the reviewed download. **Export plan** is
   optional in the desktop.
3. Keep the complete download folder. The desktop saves the approved batch when
   you start and checks the current output for Handoff after the run. If the run
   or its final check stops, reopen the folder and recheck what is available.

For a batch of several catalogs, follow [Run several catalogs together](catalog-batches.md).

You can also prepare a single plan from a terminal. Replace `ITEM_ID` with an
Internet Archive item you intend to use and `PLAN_SHA256` with the digest printed
by `preview`. Configure that source in the local preferences used by `download`;
selecting an item during discovery does not enable it for later transfers.

```sh
retro-fetcher discover --dat "missing.dat" --item ITEM_ID --save "reviewed.json"
retro-fetcher preview "reviewed.json"
retro-fetcher download "reviewed.json" --workspace "fetch-workspace" --approve PLAN_SHA256
```

## Check the current files

In the desktop, choose **View Handoff** in Activity or open **Retro Distro
handoff**. Reopen an approved desktop run with **Open download folder** when
needed. If **Choose a saved run** appears, match the catalog names, component
count and **Review** identifier, then choose **Open run**. **Cancel** or Escape
keeps the previous draft or run.

Activity keeps that run's recorded results; Handoff checks the files currently
present for that run. Selecting another catalog or editing a draft does not
change the saved batch being checked.

During a batch check, progress identifies preparation, file checking, and
finalization. File and byte totals appear when known. The byte count measures
verification reads, including work within a large file; it is not additional
network traffic. A file counts as checked only after its expected size and
hashes match. Wait for the final result before using a folder.

| Result | Meaning and next action |
| --- | --- |
| Verified files with remaining components | A partial result. You can import the qualified subset and continue the remaining acquisition separately. |
| Verified files with no remaining components | The reviewed DAT/batch is complete at this check. For a FixDAT, refresh completeness in Retro Distro against the original full catalog afterward. |
| No verified files | No qualified folder is available. Inspect the run's results and obtain at least one eligible component. |
| Failed check | Read the reported path or reason. Resolve the mismatch or workspace problem, then recheck. Earlier Activity success does not override this result. |
| Stopped check | The check did not finish qualifying a folder. Recheck when ready; stopping the check does not remove verified output. |

The combined and per-catalog counts describe catalog components in the reviewed
definition. The same downloaded file can satisfy components in more than one
catalog. Unverified entries, including skipped entries, remain in the remaining
count. Finishing the selected transfers does not establish that every catalog
entry is present.

![The selected two-catalog run has two currently verified components and one remaining component, with its qualified folder and Recheck action.](screenshots/handoff-partial.png)

Intel macOS, light theme, development build `2b44a78`. The current-file check
qualifies two catalog components while one remains unresolved. Catalog A is
complete for this review; Catalog B still has one remaining component. Use
**Copy folder path** or **Open folder** to work with this run's qualified folder.
[View full-size screenshot](screenshots/handoff-partial.png)
· [Capture provenance](screenshots/README.md#partial-handoff)

### Batch and single-plan actions

**Batch Handoff:** **Copy folder path** and **Open folder** check the current
files again before using the qualified path. Wait for that check to finish.
If it finds no verified files, fails or stops, the action does not copy or open
a folder. The displayed result is the latest completed check; simply navigating
away and back does not repeat it. Use **Recheck verified folder** after external
changes or a stopped check.

**Legacy or single-plan Handoff:** enter the workspace path, use **Open
workspace** if a saved plan is available, or open the original saved plan, then
choose **Recheck verified folder**. Its **Copy folder path** action uses the last
checked result, so recheck before copying if files may have changed.

The terminal check is explicit for both single and batch plans:

```sh
retro-fetcher handoff "reviewed.json" --workspace "fetch-workspace"
retro-fetcher workspace-status "reviewed.json" --workspace "fetch-workspace"
```

`handoff` rechecks current files and reports the qualified folder, DAT identities,
and verified/remaining rows. It requires at least one DAT-verified file. In
contrast, `workspace-status` and the result files describe previous attempts,
including failures, skips, and unresolved rows. The desktop can display a valid
empty Handoff result without offering a folder to copy or open.

## Use the qualified folder

Always use the folder returned by Handoff as Retro Distro's source. It can differ
from the visible download destination, which may contain files from several
runs or unrelated content.

| Folder | Purpose |
| --- | --- |
| Desktop download destination | Visible completed downloads from one or more runs, which may include the original torrent member or archive, alongside preserved unrelated files. |
| `<destination>/.retro-fetcher/runs/<canonical-plan-sha256>/verified/` | Internal DAT-qualified output for one new desktop run. |
| `<destination>/.retro-fetcher/verified/` | DAT-qualified output for a legacy desktop run, retained in place. |
| `<workspace>/verified/` | DAT-qualified output in a direct CLI or older unpacked workspace. |
| Workspace `downloads/` | Transfer cache and partial data; not a qualified import source. |

Keep the Fetcher workspace and its output separate from the Retro Distro archive
target. Preserve the hidden `.retro-fetcher/` state with the complete desktop
run. Do not place plans, FixDATs, logs, or unrelated files inside
the qualified `verified/` tree; Handoff checks that tree against the saved plan.

For import on a different machine, copy the qualified folder with its contents
and relative paths intact, then use the copied folder's local path in Retro
Distro. Copying only that tree does not copy Fetcher's approved workspace or make
it reopenable as a Fetcher run. Keep the plan, FixDAT, and result files separately
for reference, and complete Retro Distro's current-file review before applying
its import.

## Continue in Retro Distro

1. Add and bind the qualified folder as a directory source, then scan it.
2. Match the source against the original full DAT, using the same system, catalog
   provider, and content convention as the collection that produced the FixDAT.
3. Create the collection import plan for that source and the intended archive
   target. Review the exact files, target paths, and any required directory
   creation, then apply the exact reviewed plan when satisfied.
4. Refresh completeness for the original catalog and scope to see which gaps
   closed. Retro Distro preserves the source files during ordinary collection
   import.

Follow Retro Distro's public guides to [add and scan a source](https://retrodistro.com/docs/sources/),
[identify its content](https://retrodistro.com/docs/identify/), and
[review an archive import](https://retrodistro.com/docs/archive/).
For terminal use, consult its [CLI walkthrough](https://retrodistro.com/docs/cli/)
and [command reference](https://retrodistro.com/docs/cli-reference/).
Those pages own the receiving application's setup and approval details.

For files still missing in Fetcher, use the saved run's Retry flow for selected
transfers, or **Prepare remaining sources…** for components that had no selected
source. The latter creates a new review that may use the same destination when
its output paths are compatible. Each run retains its own approval, recovery
history and Handoff result. See [batch recovery](catalog-batches.md#stop-inspect-and-retry).

Implementation references: [Handoff inspection](../src/download/handoff.rs),
[desktop Handoff actions](../gui/src/window/handoff.rs), and
[workspace layout](../src/download/desktop_destination.rs).
