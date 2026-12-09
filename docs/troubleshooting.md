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

Reopen the approved download folder in the desktop. If several saved runs share
it, choose the intended run, then inspect Activity. Use the offered Resume/Retry
review for eligible selected components. In the CLI:

```sh
retro-fetcher workspace-status reviewed.json --workspace collection-download
retro-fetcher preview reviewed.json
retro-fetcher download reviewed.json --workspace collection-download --approve PLAN_SHA256 --retry-row 4
```

Replace `PLAN_SHA256` with the exact input file's reviewed digest. Replace `4`
with the one-based run row from `workspace-status`; a filtered table position or
catalog-local index may refer to a different component in a batch.

Use `--restart-row 4` only after that row reports a partial requiring restart and
you have reviewed the loss of its saved transfer progress. Multiple components
can share one physical transfer checkpoint. Ordinary retry does not silently
discard a checkpoint that requires an explicit restart.

![Reopened stopped run on Windows showing 72 verified, 927 pending and one stopped component, with Resume, Retry remaining and View Handoff controls.](screenshots/activity-reopened-run.png)

Windows, light theme, development build `2b44a78`: this reopened synthetic run
retains 72 verified components, with 927 pending and one stopped. Use the offered
Resume or Retry remaining review to inspect the work to continue. The fixture
reuses existing bytes; this image does not show a fresh network transfer.
[View full-size screenshot](screenshots/activity-reopened-run.png) ·
[Capture provenance](screenshots/README.md#windows-reopened-run)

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

Open **Settings → Storage** and choose a download folder. If several saved
runs share it, select the intended run. Inspection and removal review apply to
that run's workspace; neighboring runs and unrelated files are outside its
cleanup scope. Canceling the run chooser retains the previous Storage review.
Inspection reads the current files and reports logical sizes; compressed or
shared storage can occupy a different amount on disk.

1. Finish or stop active work and wait for it to settle.
2. Inspect the selected run, then choose **Review completed cache…** for completed
   cache candidates or **Review incomplete discard…** to also include eligible
   partial downloads and their resume data. The latter review includes completed
   cache candidates as well.
3. Read the exact candidates and any retained/protected-file reasons.
4. Choose **Remove reviewed files** only when that review matches your intent.
   Inspect again afterward to see the current result.

Incomplete discard loses saved download progress and may require downloading
that data again. The cleanup path retains final output, qualified Handoff files,
plans, results, and sharing records; it rechecks ownership, file identity, and
sharing requirements before removal. Stopping cleanup prevents further removals
but does not restore files already removed. See the
[Storage implementation](../src/download/storage.rs) and
[desktop controls](../gui/src/window/storage.rs).

> **Screenshot placeholder — storage review:** Show inspection followed by an
> explicit cache-removal review, with retained output and the incomplete-discard
> consequence visible. Include the selected saved-run identity and use an isolated
> sample workspace.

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

