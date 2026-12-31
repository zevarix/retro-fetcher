# Troubleshooting and recovery

Start with the operation and the exact reported reason. Discovery, download,
verification, and Handoff answer different questions; a successful earlier
stage does not establish that a later one completed.

Keep the original plan and complete workspace while investigating. New desktop
runs keep private state in `.retro-fetcher/` inside the visible destination.
That state is needed to identify the approved run and recover its work.

## Find the next check

| Symptom | Check and next action |
| --- | --- |
| A DAT will not open | Confirm it is supported DAT/XML metadata. A DAT ZIP must contain exactly one regular, unencrypted DAT/XML catalog. A directory of many DATs or a game archive is not that input. Check the parser's reported error. |
| A catalog has no selected sources | Check enabled providers and their scopes, then search. **Unchecked**, **Search deferred**, **No match**, and **Needs review** describe different results; see [catalog readiness](catalog-batches.md#discover-sources-in-the-desktop). |
| Discovery found a file but download says the source is disabled | Confirm download reads the intended local settings. `discover --sources` only supplies that search's settings. MiNERVA results also need the BitTorrent transfer route. See [source configuration](sources.md). |
| Start is unavailable | Read the download review and destination check. Resolve selected-source checks, choose an eligible selection, and resolve any reported output-path conflicts. A populated folder or one used by earlier runs is allowed when the proposed outputs are compatible. The desktop can approve a useful subset; it does not require every catalog component to be ready. |
| The approval digest does not match | Preview the exact saved file you will run, review it again, and use its printed SHA-256. Editing or replacing that file changes its identity. |
| The workspace belongs to another plan | Reopen the intended saved run to continue it. For a new desktop review, choose the visible download folder instead of another run's internal workspace. Direct CLI workspaces retain one approved definition; use a new direct workspace for a changed plan. Do not rewrite approval markers to reuse a run. |
| A transfer stopped or failed | Inspect Activity or `workspace-status`. Retry eligible selected transfers in the same saved run. Preserve completed files and partial state. |
| Bulk retry excludes a row | A partial may need an explicit per-row restart, or the row may require review rather than a retry. Read the row's failure classification. |
| A file fails size or digest verification | Inspect the exact source, member path, expected metadata, and reported mismatch. Review a replacement source if needed. Keep the expected DAT evidence intact. |
| Transfer bytes look complete but Handoff is partial | Transfer progress is not DAT coverage. Check verified, failed, skipped, unresolved, and remaining counts separately. |
| Handoff fails after earlier Activity success | Recheck the current files. Missing, changed, linked, or unrelated output can prevent qualification. Use the reported path/reason to investigate. |
| A copied output folder cannot reopen a run | A verified tree alone is not a workspace. Reopen the complete original download folder, including hidden state, and retain the original plan for CLI single-plan runs. |

These checks follow the [DAT parser](../src/plan.rs),
[download runner](../src/download.rs),
[recovery classifications](../src/download/recovery.rs), and
[Handoff inspector](../src/download/handoff.rs).

## Continue the correct work

### Continue a selected transfer

Keep the complete original download folder, including hidden state. Finish or
stop any active operation before reviewing another attempt.

1. Choose **Open download folder** in Plan and select the original destination.
   If **Choose a saved run** appears, select the intended run. **Cancel** leaves
   the current plan in place.
2. Open **Activity → Components**. Check the catalog, component, recorded outcome,
   and **Details** for the work you want to continue.
3. Choose **Resume** for stopped or pending transfers. For other unfinished
   transfers, choose **Retry remaining…**. Either review includes eligible
   failures. Choose **Retry failed…** to review just the failures. This is
   the only bulk retry shown when all unfinished selected transfers failed.
   Search and filters only change which rows you see. Each review covers
   the saved run. Transfers start after confirmation.
4. Confirm the download folder, eligible count, and recorded verified count.
   Read the exclusions: components without sources, blocked components, and
   partial transfers that require a restart do not enter this bulk retry.
5. Choose **Cancel** to return without starting work, or **Retry remaining** /
   **Retry failed** to apply the displayed review.

The retry keeps the same approved sources and saved run. Recorded verified rows
stay outside the bulk retry; existing output encountered by the runner is
checked before reuse. A successful retry can still leave unresolved catalog
components. Use Handoff to qualify the files currently available.

For CLI recovery, inspect and preview the exact saved plan before applying a row
retry:

```sh
retro-fetcher workspace-status reviewed.json --workspace collection-download
retro-fetcher preview reviewed.json
retro-fetcher download reviewed.json --workspace collection-download --approve PLAN_SHA256 --retry-row 4
```

Replace `PLAN_SHA256` with the exact input file's reviewed digest. Replace `4`
with the one-based run row from `workspace-status`; a filtered table position or
catalog-local index may refer to a different component in a batch.

![Reopened stopped run on Windows showing 72 verified, 927 pending and one stopped component, with Resume, Retry remaining and View Handoff controls.](screenshots/activity-reopened-run.png)

Windows, light theme, development build `2b44a78`: this reopened synthetic run
retains 72 verified components, with 927 pending and one stopped. This older
build shows two ways to open the same review. Current builds show **Resume**
for this run. The fixture reuses existing bytes.
[View full-size screenshot](screenshots/activity-reopened-run.png) ·
[Capture provenance](screenshots/README.md#windows-reopened-run)

![Windows retry review for a stopped 200-component synthetic run, with 120 eligible rows, 80 recorded verified rows, and Cancel and Retry remaining controls.](screenshots/recovery-review.png)

Windows, light theme, development build `2b44a78`: the retry review contains
only the 120 unfinished rows in this controlled run. **Cancel** returns without
starting work; **Retry remaining** applies the shown review. The 80 recorded
verified rows stay outside it. This fixture reuses existing synthetic bytes.
[View full-size screenshot](screenshots/recovery-review.png) ·
[Capture provenance](screenshots/README.md#windows-recovery-review)

#### When a partial transfer must start again

If a saved batch reports **Partial needs restart**, its saved progress cannot
be reused. A bulk retry skips that component. You can review it separately
without leaving the desktop.

1. Open the original download folder and select the intended saved run.
   In **Activity → Components**, select the failed file and choose
   **Review partial restart…** beside **Details**. If you are already in
   **Retry failed…** or **Retry remaining…**, the review offers a shortcut
   to the first component that needs a restart. Choose **Cancel** to return
   to the list and select a different one.
2. Check the component number, catalog, filename, approved source, download
   folder and **Plan SHA-256**. The number belongs to the saved run. Sorting
   or filtering the table does not renumber the components.
3. Read how many saved bytes will be discarded along with the resume record.
   Check the list of other components that share those bytes, if shown.
   **Cancel** keeps the partial and all recorded results.
4. Choose **Discard partial & restart** only if you accept that loss. Only
   the selected component starts again. Verified files stay in place.
   If the saved run or partial has changed, reopen the run and review it again.
5. Check the new result in **Activity** and the current files in **Handoff**.
   After a successful restart, use **Retry failed…** for other failed components
   that shared the transfer. They can retry normally once the shared partial
   is gone. Each still needs its own verification.

**CLI alternative for a saved batch**

Use `--restart-row` in place of `--retry-row` only after checking the same
component and accepting the loss of its shared progress.

1. Locate that run's retained snapshot at
   `<download-folder>/.retro-fetcher/runs/<run-key>/reviewed-plan.json`.
   Older desktop runs may instead keep it directly under `.retro-fetcher/`.
   Replace `SAVED_RUN_PLAN` below with the complete snapshot path and
   `DOWNLOAD_FOLDER` with the visible destination you opened in the desktop.
2. Preview the snapshot and inspect its current workspace status:

   ```sh
   retro-fetcher preview "SAVED_RUN_PLAN"
   retro-fetcher workspace-status "SAVED_RUN_PLAN" --workspace "DOWNLOAD_FOLDER"
   ```

   Check the catalog names, reviewed scope, and selected row. When the desktop
   shows **Review** followed by 12 characters in its saved-run chooser, those
   characters must match the start of the snapshot's printed **Plan SHA-256**.
   The run-directory key is a different identity and must not be substituted
   for the approval digest.
3. After reviewing the loss of the selected partial's progress, replace
   `PLAN_SHA256` with the full digest just printed and `RUN_ROW` with the
   one-based row whose status says **Partial needs restart**:

   ```sh
   retro-fetcher download "SAVED_RUN_PLAN" --workspace "DOWNLOAD_FOLDER" --approve PLAN_SHA256 --restart-row RUN_ROW
   ```

After the command finishes, run `workspace-status` again to read that row's new
outcome. Reopen the same download folder and select the same saved run in the
desktop to refresh Activity; use Handoff to check the files currently available.

Pass the visible download folder as `--workspace` to preserve publication into
that destination. Passing the internal run directory explicitly uses the CLI's
private-workspace behavior and does not publish into its parent. Use the same
[local source preferences](sources.md#use-the-same-settings-in-the-cli) as the
desktop. If reconciliation reports a different approval or duplicate recovery
histories, keep the files intact and investigate the selected snapshot and
destination before retrying.

Single-plan recovery has a separate
**Review partial restart…** control in Plan's component details when eligible;
its **Discard partial & restart** action confirms the displayed progress loss.
These controls are distinct from the batch retry review. See the
[batch recovery selection](../gui/src/window/batch_recovery.rs) and
[single-plan recovery controls](../gui/src/window/recovery.rs). The CLI checks the
[input approval](../src/cli.rs) before
[reconciling the saved workspace](../src/application/batch_run.rs).

### Find sources that were never selected

Use **Prepare remaining sources…** from the saved run. This creates a new draft
for components that had no selected source in the original approval. Search and
review that draft, then choose a download folder and resolve any output-path
conflicts. It may share the earlier destination while retaining its own approval
and recovery state. Failed transfers that already had sources belong to the
original run's retry flow.

### Replace an unavailable or incorrect selection

Review a replacement in a new plan. In the desktop, choose a download folder
and resolve any output-path conflicts; the new run may share the earlier
destination while keeping its own recovery state. For a direct CLI workspace,
use a new workspace for the changed plan. `select ... --keep ROW` can limit a
single-plan replacement to the intended component; check the resulting plan
before approval. Preserve the original run and qualify its verified output with
its own Handoff check. See [batch recovery](catalog-batches.md#stop-inspect-and-retry).

## Understand torrent waits and sharing

MiNERVA supplies discovery metadata; BitTorrent supplies the selected bytes.
Finding a listing does not prove reachable peers or available boundary pieces.
Inspect the torrent metadata and waiting/failure reason. The current transport
uses BitTorrent v1 DHT; tracker-only and v2-only torrents are outside that route.
See [source routes](sources.md#choose-a-supported-route) and the
[torrent CLI workflow](cli.md#review-a-bittorrent-file).

The desktop's reviewed sharing option starts eligible sharing after verification.
Choose **Download only** during download setup to opt that run out. Sharing has
its own Pause/Resume/Stop controls: stopping a download does not stop all
previously established sharing jobs. The [sharing service](../src/torrent/sharing_service.rs)
owns this separate lifecycle.

## Inspect storage before removing cache

Storage works on one saved run at a time. Have its complete download folder
available, then finish or stop active work and wait for it to settle. Inspection
reads current files; choosing an inspection or a removal review removes nothing.

1. Open **Settings → Storage**. Choose **Inspect this folder** for the current
   or last download folder, or **Choose folder to inspect…** for another folder.
   Inspection leaves your download destination unchanged.
2. If **Choose a saved run** appears, select the intended run. Check the
   **Selected download folder** and run summary before proceeding. **Cancel**
   retains the previous Storage review.
3. Read the inventory, including retained files and any repair reasons. Reported
   sizes are logical file sizes; shared or compressed storage can occupy a
   different amount on disk.
4. Choose **Review completed cache…** for completed
   cache candidates or **Review incomplete discard…** to also include eligible
   partial downloads and their resume data. The latter review includes completed
   cache candidates as well.
5. Read **Review removal**, its exact candidates, and the progress-loss warning
   if incomplete files are selected. Choose **Back to inspection** to leave this
   review without removing files.
6. Choose **Remove reviewed files** when that review matches your intent. Read
   the removal result, then choose **Inspect again** to measure the current state.

Incomplete discard loses saved download progress and may require downloading
that data again. The cleanup path retains final output, qualified Handoff files,
plans, results, and sharing records. Neighboring runs and unrelated files are
outside the selected run's cleanup scope. Removal rechecks ownership, file
identity, and sharing requirements; changed or protected files are retained.
If cleanup reports a changed candidate, inspect again before preparing another
review. **Stop** prevents further removals but does not restore files already
removed. See the
[Storage implementation](../src/download/storage.rs) and
[desktop controls](../gui/src/window/storage.rs).

![Windows Storage inspection for Maple storage sample, separating download output and Handoff files from one completed cache, two incomplete files and other retained files.](screenshots/storage-inspection.png)

Windows, light theme, development build `2b44a78`: **Maple storage sample** is
the selected saved run. Its output and Handoff files appear separately from the
cache categories. Inspection has removed nothing; choose the appropriate review
to inspect exact candidates.
[View full-size screenshot](screenshots/storage-inspection.png) ·
[Capture provenance](screenshots/README.md#windows-selected-run-storage)

![Compact Windows Storage removal review, scrolled to show two incomplete cache paths, the saved-progress warning, Remove reviewed files and Back to inspection.](screenshots/storage-removal-review.png)

Windows, dark theme, development build `2b44a78`: after the separate completed
cache cleanup, this review selects **two incomplete files / 195 B** from the
same Maple run. The compact view is scrolled to show both paths and the warning
that their saved progress will be discarded. **Back to inspection** leaves the
review without removing files; **Remove reviewed files** applies it.
[View full-size screenshot](screenshots/storage-removal-review.png) ·
[Capture provenance](screenshots/README.md#windows-selected-run-storage)

## Startup and file dialogs

Use the [platform installation notes](install.md) for executable permissions,
macOS candidate signing, and Linux runtime requirements. Linux desktop file
dialogs use the XDG Desktop Portal and need a compatible file-chooser backend.
Run the app in a graphical session. Source builds also need the native
[desktop prerequisites](../README.md#desktop).

If a problem depends on how the app was launched, record that detail. A terminal
process with `RETRO_FETCHER_SOURCE_PREFERENCES` set can read different settings
from a separately launched desktop app.

## Report a problem

Include enough evidence to reproduce the failure:

- The build revision or package manifest and the operating system/architecture.
- The operation, expected outcome, actual result, and exact error text.
- The provider and whether the problem occurs during discovery, transfer,
  verification, recovery, or Handoff.
- A small redistributable or synthetic input when possible, and whether the
  workspace was new or reopened.
- Relevant Activity details or a result CSV. In the CLI, export the latest
  recorded rows with `workspace-status reviewed.json --workspace collection-download --export-csv workspace-results.csv`.

Review reports before sharing them. File names, collection metadata, local paths,
and provider URLs can reveal personal information; credentials and private access
material should stay local. The [offline results viewer](../tools/results-viewer/README.md)
can help inspect a CSV before attaching a focused excerpt.

[Open a bug report](https://github.com/zevarix/retro-fetcher/issues/new/choose).
Use the [security policy](../SECURITY.md) for a vulnerability report.

See [Activity](activity.md) for progress and diagnostic interpretation,
[Verification explained](verification.md) for integrity failures, and the
[FAQ](faq.md) for common questions.

