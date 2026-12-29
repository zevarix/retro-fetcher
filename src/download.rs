//! Runs a reviewed plan in a dedicated workspace and publishes verified files.

mod collection_return;
mod desktop_destination;
mod handoff;
mod publication;
mod rate;
mod recovery;
mod sharing_choice;
mod storage;
mod workspace_plan;

#[cfg(test)]
mod acceptance_fixture;

#[cfg(test)]
mod run_tests;

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio_util::bytes::Bytes;

pub use collection_return::CollectionReturnOutput;
pub(crate) use collection_return::save as save_collection_return;
pub(crate) use desktop_destination::{DesktopDestination, check_download_destination_with_stop};
pub use desktop_destination::{DownloadRun, list_download_runs, list_download_runs_with_stop};
pub use handoff::{BatchVerifiedHandoff, HandoffPhase, HandoffProgress, VerifiedHandoff};
pub(crate) use handoff::{
    inspect as verified_handoff, inspect_run as verified_batch_handoff,
    inspect_run_observed as verified_batch_handoff_observed,
    inspect_run_with_progress as verified_batch_handoff_with_progress,
};
use publication::Publication;
pub(crate) use publication::open_published_torrent;
use rate::RateMeter;
pub use rate::TransferRate;
pub use sharing_choice::{BatchRetryReview, BatchSharingChoice};
pub(crate) use sharing_choice::{
    read as read_batch_sharing_choice, review_retry as review_batch_retry,
};
pub use storage::{
    ArchiveCopyChoice, ArchiveCopyEntry, ArchiveCopyIssue, ArchiveCopyReport, ArchiveCopyReview,
    ArchiveInspection, ArchiveMatch, CacheCleanupDisposition, CacheCleanupEntry,
    CacheCleanupItemResult, CacheCleanupResult, CacheCleanupReview, CopyConsent, StorageCategory,
    StoragePhase, StorageProgress, StorageUsage, WorkspaceStorage, apply_workspace_cache_cleanup,
    inspect_download_run_storage, inspect_workspace_storage,
    review_download_run_cache_cleanup_with_readers, review_workspace_cache_cleanup,
    review_workspace_cache_cleanup_with_readers,
};
pub(crate) use storage::{copies, inspect_archives};
pub(crate) use workspace_plan::{
    approve_workspace_plan, approve_workspace_run, open_workspace_plan, open_workspace_run,
    workspace_plan_path,
};

use crate::batch;
use crate::directory::{DirectoryAnchor, is_link};
use crate::github_releases::{GithubReleaseListing, GithubReleaseScope, GithubReleases};
use crate::https_manifest::HttpsManifestScope;
use crate::package::ArchiveFormat;
use crate::plan::{Hashes, Plan, PlanKind, ProviderLocator, Rom};
use crate::run_plan::{BatchRowId, BorrowedPlan, ReviewedPlan, RunRow, RunView};
use crate::sources::SourceReview;
use crate::torrent::batch_download::{self, TorrentBatchProgress};
use crate::torrent::{TorrentFile, TorrentMemberVerification, VerifiedTorrentMember};
use crate::verification::{self, PreparedDownload, SevenZipBudget};
use crate::{safe_diagnostic, torrent, transfer};

use recovery::RowOutcome as Outcome;
pub use recovery::{RecoveryFailure, RowOutcome, WorkspaceRow, WorkspaceStatus};

pub(crate) const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const MAX_CACHED_GITHUB_RELEASES: usize = 16;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(120);

pub(crate) fn run(
    plan: &Plan,
    fingerprint: &str,
    folder: &Path,
    manifest_scopes: &[HttpsManifestScope],
    stopped: &AtomicBool,
    output: &mut impl Write,
) -> io::Result<()> {
    run_selection(
        plan,
        fingerprint,
        folder,
        RunSelection::All,
        manifest_scopes,
        stopped,
        DownloadReporter {
            storage_readers: None,
            output,
            on_torrent_completed: None,
            on_progress: None,
        },
    )
}

#[cfg(test)]
pub(crate) fn workspace_status(
    plan: &Plan,
    fingerprint: &str,
    folder: &Path,
) -> io::Result<WorkspaceStatus> {
    let run = RunView::new(BorrowedPlan::Single(plan))?;
    workspace_status_view(&run, fingerprint, folder)
}

#[cfg(test)]
pub(crate) fn workspace_status_view(
    run: &RunView<'_>,
    fingerprint: &str,
    folder: &Path,
) -> io::Result<WorkspaceStatus> {
    let output = desktop_destination::output_for_workspace(folder)?;
    workspace_status_view_at(
        run,
        fingerprint,
        DownloadPaths {
            workspace: folder,
            output: output.as_deref(),
        },
    )
}

pub(crate) fn workspace_status_view_at(
    run: &RunView<'_>,
    fingerprint: &str,
    paths: DownloadPaths<'_>,
) -> io::Result<WorkspaceStatus> {
    inspect_status(run, fingerprint, paths, |_| true)
}

// Always read the current receipts and reconcile shared checkpoints across
// catalogs. Only the publication check below affects a single row in isolation.
fn inspect_status(
    run: &RunView<'_>,
    fingerprint: &str,
    paths: DownloadPaths<'_>,
    check_publication: impl Fn(usize) -> bool,
) -> io::Result<WorkspaceStatus> {
    let folder = paths.workspace;
    let mut status = recovery::inspect_view(run, fingerprint, folder)?;
    if run.is_batch() {
        reconcile_shared_restarts(run, folder, &mut status);
    }
    if paths.output.is_none() {
        return Ok(status);
    }
    let stopped = AtomicBool::new(false);
    for row in run.rows() {
        let current = &mut status.rows[row.ordinal - 1];
        if !matches!(
            current.outcome,
            Outcome::Verified | Outcome::AlreadyVerified
        ) {
            continue;
        }
        let Some(ProviderLocator::BitTorrent(source)) = &row.rom.source else {
            continue;
        };
        if !check_publication(row.ordinal) {
            continue;
        }
        let original = open_published_torrent(folder, source, false, &stopped);
        let internal = run_relative(&row).and_then(|path| {
            metadata_if_present(&folder.join("verified").join(path))
                .ok()
                .flatten()
        });
        let detail = match original {
            Err(error) => Some((RecoveryFailure::Verification, format!("The original download needs review: {error}"))),
            Ok(None) => Some((RecoveryFailure::Retryable, "The original download is missing. Retry this row to restore it from the retained cache or download it again. Existing Handoff files are preserved.".into())),
            Ok(Some(_)) if internal.is_none_or(|metadata| !metadata.is_file() || is_link(&metadata)) =>
                Some((RecoveryFailure::Retryable, "The Handoff working file is missing. Retry this row to rebuild it from the completed original download.".into())),
            Ok(Some(_)) => None,
        };
        if let Some((failure, detail)) = detail {
            current.outcome = Outcome::Failed;
            current.failure_kind = Some(failure);
            current.detail = Some(detail);
        }
    }
    Ok(status)
}

// A single-component restart consumes a shared checkpoint but writes a
// result only for that component. Keep the other failures until retried.
// A verified peer and the absence of any checkpoint allow ordinary retry.
fn reconcile_shared_restarts(run: &RunView<'_>, folder: &Path, status: &mut WorkspaceStatus) {
    let mut blocked: HashMap<&ProviderLocator, Vec<usize>> = HashMap::new();
    for row in run.rows() {
        let current = &status.rows[row.ordinal - 1];
        if current.outcome == Outcome::Failed
            && current.failure_kind == Some(RecoveryFailure::RestartPartial)
            && let Some(source) = row.rom.source.as_ref()
        {
            blocked.entry(source).or_default().push(row.ordinal);
        }
    }
    if blocked.is_empty() {
        return;
    }
    let Ok(cache) = DirectoryAnchor::open(&folder.join("downloads")) else {
        return;
    };
    for row in run.rows() {
        if !matches!(
            status.rows[row.ordinal - 1].outcome,
            Outcome::Verified | Outcome::AlreadyVerified
        ) {
            continue;
        }
        let Some(source) = row.rom.source.as_ref() else {
            continue;
        };
        let Some(peers) = blocked.remove(source) else {
            continue;
        };
        // Missing ownership, a marker alone, or an unreadable cache must
        // never turn a partial restart into a bulk retry.
        if transfer::owned_cache_entries(source, cache.path())
            .is_ok_and(|entries| entries.iter().all(|(_, partial)| !partial))
            && cache.verify_current().is_ok()
        {
            for number in peers {
                let peer = &mut status.rows[number - 1];
                peer.failure_kind = Some(RecoveryFailure::Retryable);
                peer.detail = Some(
                    "Another component using this source is verified. No shared partial remains. Retry this component.".into(),
                );
            }
        }
    }
}

pub(crate) struct TorrentReceipt {
    pub(crate) member: TorrentMemberVerification,
    pub(crate) fresh: bool,
}

#[cfg(test)]
pub(crate) fn workspace_torrent_receipts(
    plan: &Plan,
    fingerprint: &str,
    folder: &Path,
    rows: &[usize],
) -> io::Result<HashMap<usize, TorrentReceipt>> {
    let run = RunView::new(BorrowedPlan::Single(plan))?;
    workspace_torrent_receipts_view(&run, fingerprint, folder, rows)
}

pub(crate) fn workspace_torrent_receipts_view(
    run: &RunView<'_>,
    fingerprint: &str,
    folder: &Path,
    rows: &[usize],
) -> io::Result<HashMap<usize, TorrentReceipt>> {
    #[cfg(test)]
    crate::test_work::record(|work| work.receipt_scans += 1);
    let mut receipts = HashMap::new();
    recovery::inspect_view_with_receipts(run, fingerprint, folder, rows, |row, member, fresh| {
        receipts.insert(row, TorrentReceipt { member, fresh });
    })?;
    Ok(receipts)
}

/// Select approved rows or apply an explicitly inspected partial restart.
pub enum DownloadSelection {
    All,
    RetryRow(usize),
    /// Retry unfinished global row ordinals in one execution. Verified rows are
    /// retained, and partial checkpoints requiring a restart remain blocked.
    RetryRows(Vec<usize>),
    RestartPartial(Box<PartialRestartReview>),
}

/// Fresh verification of a reviewed BitTorrent payload in the download workspace.
pub struct CompletedTorrent {
    /// One-based row in the exact saved plan.
    pub row: usize,
    /// Catalog-local identity for a batch; legacy single-plan events omit it.
    pub origin: Option<BatchRowId>,
    pub info_hash: String,
    /// The resolved metainfo used for this transfer.
    pub metainfo: Bytes,
}

/// Queue progress for display. Workspace receipts and handoff remain authoritative.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DownloadProgress<'a> {
    Started {
        rows: usize,
    },
    RowStarted {
        row: usize,
        origin: Option<BatchRowId>,
        name: &'a str,
        source: Option<&'a str>,
        expected_digest: Option<(&'static str, &'a str)>,
    },
    Transferring {
        received: u64,
        total: u64,
        rate: Option<TransferRate>,
    },
    /// Cumulative network payload for this single-member torrent attempt.
    /// Starts at zero before file progress, which may include cached bytes.
    TorrentPayload {
        received: u64,
    },
    /// Associate each requested component with one shared physical transfer.
    TorrentRowQueued {
        row: usize,
        origin: Option<BatchRowId>,
        group: usize,
        index: usize,
    },
    Torrent(torrent::TorrentDownloadStatus),
    TorrentBatch(TorrentBatchProgress<'a>),
    Verifying,
    RowFinished {
        outcome: RowOutcome,
        detail: Option<&'a str>,
    },
    Finalizing,
    Storage(StorageProgress),
    /// Current local qualification work, separate from transfer telemetry.
    Handoff(&'a HandoffProgress),
    /// A successful final current-file observation for display. A later import
    /// action still needs fresh qualification; row receipts alone cannot emit it.
    HandoffQualified(&'a BatchVerifiedHandoff),
}

/// Output and optional synchronous observers for one reviewed download run.
pub struct DownloadReporter<'a, W> {
    /// A held current-version sharing manager, or None to retain torrent cache.
    pub storage_readers: Option<torrent::TorrentCacheLease>,
    pub output: &'a mut W,
    pub on_torrent_completed: Option<&'a mut dyn FnMut(CompletedTorrent)>,
    pub on_progress: Option<&'a mut dyn FnMut(DownloadProgress<'_>)>,
}

impl<W> DownloadReporter<'_, W> {
    fn progress(&mut self, progress: DownloadProgress<'_>) {
        if let Some(report) = self.on_progress.as_deref_mut() {
            report(progress);
        }
    }
}

pub(crate) enum RunSelection {
    All,
    /// Initial desktop Start, including the effective sharing choice.
    DesktopBatchStart,
    DesktopBatchRetry(Box<BatchRetryReview>),
    Rows(Vec<usize>),
    Row {
        number: usize,
        restart: Option<Box<PartialRestartReview>>,
    },
}

pub struct PartialRestartReview {
    workspace: DirectoryAnchor,
    fingerprint: String,
    pub(crate) row: usize,
    checkpoint: transfer::CheckpointReview,
}

impl PartialRestartReview {
    pub fn row(&self) -> usize {
        self.row
    }

    pub fn bytes(&self) -> u64 {
        self.checkpoint.bytes()
    }
}

pub(crate) fn review_partial_restart(
    folder: &Path,
    fingerprint: &str,
    row: usize,
    source: &ProviderLocator,
) -> io::Result<PartialRestartReview> {
    let folder: PathBuf = folder.components().collect();
    let workspace = DirectoryAnchor::open(&folder)?;
    recovery::verify_plan(&workspace, fingerprint)?;
    let cache = DirectoryAnchor::open(&folder.join("downloads"))?;
    let checkpoint = transfer::review_checkpoint(source, &cache)?;
    Ok(PartialRestartReview {
        workspace,
        fingerprint: fingerprint.into(),
        row,
        checkpoint,
    })
}

#[derive(Clone, Copy)]
pub(crate) struct DownloadPaths<'a> {
    pub(crate) workspace: &'a Path,
    pub(crate) output: Option<&'a Path>,
}

pub(crate) fn run_selection<W: Write>(
    plan: &Plan,
    fingerprint: &str,
    folder: &Path,
    selection: RunSelection,
    manifest_scopes: &[HttpsManifestScope],
    stopped: &AtomicBool,
    reporter: DownloadReporter<'_, W>,
) -> io::Result<()> {
    run_selection_at(
        plan,
        fingerprint,
        DownloadPaths {
            workspace: folder,
            output: None,
        },
        selection,
        manifest_scopes,
        stopped,
        reporter,
    )
}

pub(crate) fn run_selection_at<W: Write>(
    plan: &Plan,
    fingerprint: &str,
    paths: DownloadPaths<'_>,
    selection: RunSelection,
    manifest_scopes: &[HttpsManifestScope],
    stopped: &AtomicBool,
    reporter: DownloadReporter<'_, W>,
) -> io::Result<()> {
    let run = RunView::new(BorrowedPlan::Single(plan))?;
    run_selection_view_at(
        &run,
        fingerprint,
        paths,
        selection,
        manifest_scopes,
        stopped,
        reporter,
    )
}

/// Execute the frozen original catalogs in one workspace and transfer cache.
pub(crate) fn run_selection_view_at<'plan, W: Write>(
    run: &RunView<'plan>,
    fingerprint: &str,
    paths: DownloadPaths<'_>,
    selection: RunSelection,
    manifest_scopes: &[HttpsManifestScope],
    stopped: &AtomicBool,
    mut reporter: DownloadReporter<'_, W>,
) -> io::Result<()> {
    // A trailing slash or dot can hide a directory link from symlink_metadata.
    let workspace_path: PathBuf = paths.workspace.components().collect();
    let folder = workspace_path.as_path();
    let desktop_start = matches!(selection, RunSelection::DesktopBatchStart);
    let (mut selected_rows, restart, bulk_retry, retry_review) = match selection {
        RunSelection::All | RunSelection::DesktopBatchStart => (None, None, false, None),
        RunSelection::DesktopBatchRetry(review) => {
            (Some(review.rows().to_vec()), None, false, Some(review))
        }
        RunSelection::Rows(mut rows) => {
            rows.sort_unstable();
            rows.dedup();
            (Some(rows), None, true, None)
        }
        RunSelection::Row { number, restart } => (Some(vec![number]), restart, false, None),
    };
    if run.is_batch()
        && reporter.on_torrent_completed.is_some()
        && !desktop_start
        && retry_review.is_none()
    {
        return Err(io::Error::other(
            "Review the saved batch sharing choice before enabling sharing on recovery.",
        ));
    }
    if selected_rows.as_ref().is_some_and(|rows| {
        rows.is_empty() || rows.iter().any(|&number| number == 0 || number > run.len())
    }) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose at least one row in the reviewed run",
        ));
    }
    let kind = run.kind();
    let ordinary = kind == PlanKind::ArchiveFiles;
    if ordinary
        && !run
            .rows()
            .any(|row| !row.rom.skipped && kind.review_reason(row.rom).is_none())
    {
        return Err(io::Error::other(
            "Include at least one listed file with transport evidence before starting the download",
        ));
    }
    if selected_rows.is_some() && !folder.try_exists()? {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Choose an existing workspace to retry a row",
        ));
    }
    if bulk_retry {
        selected_rows = Some(unfinished_retry_rows(
            run,
            fingerprint,
            DownloadPaths {
                workspace: folder,
                output: paths.output,
            },
            selected_rows.as_deref().unwrap_or_default(),
        )?);
    }
    let selected = |number| {
        selected_rows
            .as_ref()
            .is_none_or(|rows| rows.binary_search(&number).is_ok())
    };
    for row in run.rows() {
        if selected(row.ordinal)
            && !row.rom.skipped
            && kind.review_reason(row.rom).is_none()
            && let Some(ProviderLocator::HttpsManifest(asset)) = &row.rom.source
        {
            manifest_scope(manifest_scopes, &asset.manifest_id)?;
        }
    }
    if run.is_batch() {
        publication::preflight(run)?;
    }
    let torrent_piece_reviews = TorrentPieceReviews::from_view(run)?;
    require_approved_batch(run, fingerprint, folder)?;
    if let Some(review) = &retry_review {
        verification::check_stopped(stopped)?;
        if !run.is_batch()
            || (review.choice() == BatchSharingChoice::ShareVerified)
                != reporter.on_torrent_completed.is_some()
        {
            return Err(io::Error::other(
                "Sharing does not match the reviewed retry.",
            ));
        }
        review.verify_identity(folder, fingerprint)?;
    }
    let mut workspace = Workspace::open_for(folder, fingerprint, kind)?;
    if desktop_start {
        verification::check_stopped(stopped)?;
        if !run.is_batch() {
            return Err(io::Error::other(
                "Desktop batch Start requires a catalog batch",
            ));
        }
        let choice = if reporter.on_torrent_completed.is_some() {
            BatchSharingChoice::ShareVerified
        } else {
            BatchSharingChoice::DownloadOnly
        };
        sharing_choice::record_start(&workspace, fingerprint, choice)?;
    }
    if let Some(review) = retry_review {
        verification::check_stopped(stopped)?;
        sharing_choice::admit_retry(&workspace, run, fingerprint, paths.output, &review)?;
    }
    if let Some(output) = paths.output {
        workspace.verify_root()?;
        workspace.publication = Some(Publication::open(output, &workspace.filesystem_root)?);
    }
    let restart = if let Some(review) = restart {
        if review.workspace.path() != folder
            || review.fingerprint != fingerprint
            || selected_rows.as_deref() != Some(&[review.row])
        {
            return Err(io::Error::other(
                "The reviewed workspace or row changed. Review the partial transfer again.",
            ));
        }
        review.workspace.verify_current()?;
        let status = recovery::inspect_view(run, fingerprint, folder)?;
        if !status
            .rows
            .get(review.row - 1)
            .is_some_and(|row| row.failure_kind == Some(RecoveryFailure::RestartPartial))
        {
            return Err(io::Error::other(
                "The latest outcome does not require a partial restart",
            ));
        }
        Some(review.checkpoint)
    } else {
        None
    };
    workspace.verify_root()?;
    let report_prefix = recovery::next_report_prefix(&workspace.root)?;
    let report_directory = if folder.is_absolute() {
        folder.to_owned()
    } else {
        std::env::current_dir()?.join(folder)
    };
    let (mut report, report_path) = tempfile::Builder::new()
        .prefix(&report_prefix)
        .suffix(".jsonl")
        .tempfile_in(&workspace.filesystem_root)?
        .keep()
        .map_err(|error| error.error)?;
    let mut outcomes = BufWriter::new(&mut report);
    let mut csv_report = open_results_csv(&workspace.filesystem_root);
    let mut counts = RunCounts::default();
    let mut qualified_paths = HashMap::new();
    let capture_torrent_metainfo = reporter.on_torrent_completed.is_some();
    let torrent_rows: Vec<_> = run
        .rows()
        .filter(|row| matches!(row.rom.source, Some(ProviderLocator::BitTorrent(_))))
        .map(|row| row.ordinal)
        .collect();
    let prior_receipts = if torrent_rows.is_empty() {
        HashMap::new()
    } else {
        workspace_torrent_receipts_view(run, fingerprint, folder, &torrent_rows)?
    };
    let prior_torrent_members = run
        .rows()
        .filter_map(|row| {
            let Some(ProviderLocator::BitTorrent(source)) = &row.rom.source else {
                return None;
            };
            prior_receipts
                .get(&row.ordinal)
                .map(|receipt| (source, receipt.member))
        })
        .collect();
    let mut active = ActiveTransfers {
        current: [None, None],
        prepared_archives: HashSet::new(),
        repeat_bytes_left: MAX_FILE_BYTES,
        seven_zip_budget: SevenZipBudget::default(),
        github: GithubTransfers::default(),
        archive_rate_limit: None,
        edge_emu_rate_limit: None,
        manifest_scopes,
        manifest_rate_limits: HashMap::new(),
        progress: TransferProgress::default(),
        restart,
        torrent_session: torrent::DownloadSession::default(),
        torrent_piece_reviews: &torrent_piece_reviews,
        capture_torrent_metainfo,
        queued_torrent: None,
        prior_torrent_members,
    };
    if reporter.on_progress.is_some() {
        let rows = selected_rows.as_ref().map_or_else(|| run.len(), Vec::len);
        reporter.progress(DownloadProgress::Started { rows });
    }

    let mut process_row = |planned: PlannedRow<'plan>,
                           staged: Option<(u64, io::Result<VerifiedTorrentMember>)>,
                           reporter: &mut DownloadReporter<'_, W>,
                           qualified_paths: &mut HashMap<PathBuf, RunRow<'plan>>|
     -> io::Result<Outcome> {
        let PlannedRow {
            row,
            relative,
            reason,
            duplicate,
        } = planned;
        let row_index = row.ordinal;
        let index = row.global_set_index;
        let rom = row.rom;
        let set = row.set;
        let origin = run.is_batch().then_some(row.origin);
        reporter.progress(DownloadProgress::RowStarted {
            row: row_index,
            origin,
            name: &rom.name,
            source: rom.source.as_ref().map(ProviderLocator::file_path),
            expected_digest: [
                ("SHA-256", rom.hashes.sha256.as_deref()),
                ("SHA-1", rom.hashes.sha1.as_deref()),
                ("MD5", rom.hashes.md5.as_deref()),
            ]
            .into_iter()
            .find_map(|(algorithm, digest)| digest.map(|digest| (algorithm, digest))),
        });
        let row_label = if ordinary { "File" } else { "ROM" };
        writeln!(reporter.output, "  {row_label} {:?}", rom.name)?;
        let mut failure = None;
        let mut torrent_diagnostics = None;
        let received = staged.as_ref().map(|(received, _)| *received);
        active.queued_torrent = staged.map(|(_, result)| result);
        active.progress = TransferProgress {
            total: rom.source.as_ref().and_then(ProviderLocator::file_size),
            downloaded: received,
            ..TransferProgress::default()
        };
        let (outcome, detail) = match reason {
            _ if rom.skipped => (Outcome::Skipped, Some("Skipped by review".into())),
            Some(reason) => (Outcome::NeedsReview, Some(reason.into())),
            None => match &rom.source {
                Some(_) if relative.is_none() => (
                    Outcome::NeedsReview,
                    Some("The ROM name cannot be used as a portable output path".into()),
                ),
                Some(_) if duplicate => (
                    Outcome::NeedsReview,
                    Some("Another row uses this output filename in the same set".into()),
                ),
                Some(source) => {
                    let path = relative
                        .as_deref()
                        .ok_or_else(|| io::Error::other("The ROM has no portable output path"))?;
                    // An ordinary file is checked against its transport evidence
                    // without borrowing any DAT expectations.
                    let listing_expectation = ordinary
                        .then(|| transport_expectation(rom, source))
                        .transpose()?;
                    let expectation = listing_expectation.as_ref().unwrap_or(rom);
                    match stage_rom(
                        expectation,
                        source,
                        path,
                        &workspace,
                        &mut active,
                        stopped,
                        reporter,
                    ) {
                        Ok(outcome) => {
                            if !ordinary {
                                let published =
                                    workspace.verified.path().join(path).canonicalize()?;
                                qualified_paths.insert(published, row);
                            }
                            (outcome, None)
                        }
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                            (Outcome::Stopped, Some(error.to_string()))
                        }
                        Err(error) => {
                            torrent_diagnostics =
                                torrent::diagnostics::failure_diagnostics(&error).cloned();
                            failure = Some(
                                active
                                    .progress
                                    .failure
                                    .unwrap_or_else(|| recovery_failure(&error)),
                            );
                            (Outcome::Failed, Some(error.to_string()))
                        }
                    }
                }
                None => (
                    Outcome::Unresolved,
                    Some("Choose a source for this ROM".into()),
                ),
            },
        };
        counts.record(outcome);
        serde_json::to_writer(
            &mut outcomes,
            &RowResult {
                plan_sha256: fingerprint,
                origin,
                row_index,
                set_index: index + 1,
                rom: &rom.name,
                source: rom.source.as_ref(),
                verification: ordinary.then_some("archive_listing"),
                outcome: &outcome,
                detail: detail.as_deref(),
                bytes_downloaded: active.progress.downloaded,
                total_bytes: active.progress.total,
                torrent_member: active.progress.torrent_member,
                failure_kind: failure,
                torrent_diagnostics: torrent_diagnostics.as_ref(),
            },
        )
        .map_err(io::Error::other)?;
        writeln!(outcomes)?;
        if matches!(
            outcome,
            Outcome::Verified | Outcome::Failed | Outcome::Stopped
        ) {
            outcomes.flush()?;
        }
        if outcome == Outcome::Verified
            && let Some(on_completed) = reporter.on_torrent_completed.as_deref_mut()
            && let Some(metainfo) = active.progress.metainfo.take()
            && let Some(ProviderLocator::BitTorrent(source)) = &rom.source
        {
            // The desktop can now open the receipt and recheck the held payload.
            outcomes.get_ref().sync_all()?;
            workspace.verify_root()?;
            on_completed(CompletedTorrent {
                row: row_index,
                origin,
                info_hash: source.info_hash.clone(),
                metainfo,
            });
        }
        // A spreadsheet export failure must not interrupt the queue or
        // discard the authoritative JSON Lines result.
        if let Ok((csv, _)) = &mut csv_report
            && let Err(error) = batch::csv_rom(
                csv,
                row.plan.catalog(),
                &set.name,
                rom,
                outcome.label(),
                detail.as_deref(),
                kind,
            )
        {
            csv_report = Err(error);
        }
        let diagnostic = detail.as_deref().map(safe_diagnostic);
        if let Some(detail) = &diagnostic {
            writeln!(reporter.output, "  {} — {detail}", outcome.label())?;
        } else {
            writeln!(reporter.output, "  {}", outcome.label())?;
        }
        reporter.progress(DownloadProgress::RowFinished {
            outcome,
            detail: diagnostic.as_deref(),
        });
        Ok(outcome)
    };
    let batch_enabled =
        selected_rows.as_ref().is_none_or(|rows| rows.len() > 1) && has_torrent_batch(run);
    let mut queued = QueuedTorrents::default();
    let mut displayed_set = None;
    for row in planned_rows(run) {
        if stopped.load(Ordering::Relaxed) {
            break;
        }
        let rom = row.row.rom;
        let row_index = row.row.ordinal;
        if !selected(row_index) {
            if !ordinary
                && !rom.skipped
                && !row.duplicate
                && row.reason.is_none()
                && rom.source.is_some()
                && let Some(relative) = &row.relative
                && let Some(present) =
                    metadata_if_present(&workspace.verified.path().join(relative))?
                && present.is_file()
                && !is_link(&present)
            {
                // The final handoff rechecks these bytes and rejects unexpected entries.
                let published = workspace.verified.path().join(relative).canonicalize()?;
                qualified_paths.insert(published, row.row);
            }
            continue;
        }
        if displayed_set.replace(row.row.global_set_index) != Some(row.row.global_set_index) {
            let group_label = if ordinary {
                "Internet Archive item"
            } else {
                "Set"
            };
            writeln!(reporter.output, "{group_label} {:?}", row.row.set.name)?;
        }
        if batch_enabled
            && !rom.skipped
            && row.reason.is_none()
            && !row.duplicate
            && let Some(ProviderLocator::BitTorrent(file)) = &rom.source
            && queued.accepts(file)
            && let Some(path) = &row.relative
            && rom.size.is_none_or(|size| size <= MAX_FILE_BYTES)
            && workspace
                .prepare_parent(path)
                .and_then(|_| metadata_if_present(&workspace.verified.path().join(path)))
                .is_ok_and(|existing| existing.is_none())
            && matches!(
                open_published_torrent(folder, file, false, stopped),
                Ok(None)
            )
        {
            queued.add(row, file, torrent_piece_reviews.members_for(file));
            continue;
        }
        if process_row(row, None, &mut reporter, &mut qualified_paths)? == Outcome::Stopped {
            break;
        }
    }

    if !queued.groups.is_empty() && !stopped.load(Ordering::Relaxed) {
        queued.report_waiting(&mut reporter, run.is_batch());
        let mut last_state = vec![None; queued.groups.len()];
        batch_download::run(
            &queued.groups,
            &workspace.cache,
            stopped,
            capture_torrent_metainfo,
            |event| {
                match event {
                    batch_download::Event::Parent(group, name) => {
                        reporter.progress(DownloadProgress::TorrentBatch(
                            TorrentBatchProgress::Parent { group, name: &name },
                        ));
                    }
                    batch_download::Event::Transfer(group, stats) => {
                        if last_state[group].replace(stats.state) != Some(stats.state) {
                            writeln!(
                                reporter.output,
                                "  Torrent {}: {} · {}/{} bytes",
                                group + 1,
                                stats.state.label(),
                                stats.received,
                                stats.total,
                            )?;
                        }
                        reporter.progress(DownloadProgress::TorrentBatch(
                            TorrentBatchProgress::Transfer { group, stats },
                        ));
                    }
                    batch_download::Event::Member(group, index, received) => {
                        reporter.progress(DownloadProgress::TorrentBatch(
                            TorrentBatchProgress::Member {
                                group,
                                index,
                                received,
                            },
                        ));
                    }
                    batch_download::Event::Completed(group, index, received, payload) => {
                        if stopped.load(Ordering::Relaxed) {
                            return Ok(());
                        }
                        if let Some(rows) = queued.rows.remove(&(group, index)) {
                            for row in rows {
                                let result = match &payload {
                                    Ok(member) => {
                                        member.file.try_clone().map(|file| VerifiedTorrentMember {
                                            file,
                                            verification: member.verification,
                                            metainfo: member.metainfo.clone(),
                                        })
                                    }
                                    Err(error) => Err(torrent::diagnostics::copy_error(error)),
                                };
                                let outcome = process_row(
                                    row,
                                    Some((received, result)),
                                    &mut reporter,
                                    &mut qualified_paths,
                                )?;
                                reporter.progress(DownloadProgress::TorrentBatch(
                                    TorrentBatchProgress::Outcome {
                                        group,
                                        index,
                                        outcome,
                                    },
                                ));
                                if outcome == Outcome::Stopped {
                                    break;
                                }
                            }
                        }
                    }
                }
                Ok(())
            },
        )?;
    }
    reporter.progress(DownloadProgress::Finalizing);
    outcomes.flush()?;
    drop(outcomes);
    report.sync_all()?;
    workspace.verify_root()?;
    let csv_path = csv_report.and_then(|(mut writer, file)| {
        writer.flush()?;
        drop(writer);
        file.as_file().sync_all()?;
        workspace.verify_root()?;
        file.keep()
            .map(|(_, path)| path)
            .map_err(|error| error.error)
    });
    if let Some(output) = paths.output
        && counts.verified > 0
    {
        writeln!(reporter.output, "Completed downloads in {output:?}")?;
    }
    let handoff = if ordinary {
        let result = workspace.verified.verify_current();
        if result.is_ok() && counts.verified > 0 {
            writeln!(
                reporter.output,
                "Listing-verified downloads in {:?}",
                workspace.display_path(workspace.verified.path(), folder)
            )?;
        }
        result
    } else {
        let result = handoff::inspect_download(
            run,
            fingerprint,
            &workspace,
            &qualified_paths,
            stopped,
            |progress| {
                reporter.progress(DownloadProgress::Handoff(progress));
                Ok(())
            },
        );
        if result.is_ok() && !qualified_paths.is_empty() {
            writeln!(
                reporter.output,
                "Verified files in {:?}",
                workspace.display_path(workspace.verified.path(), folder)
            )?;
        }
        if let Ok(handoff) = &result {
            verification::check_stopped(stopped)?;
            reporter.progress(DownloadProgress::HandoffQualified(handoff));
        }
        result.map(|_| ())
    };
    writeln!(
        reporter.output,
        "Results in {:?}",
        workspace.display_path(&report_path, &report_directory)
    )?;
    match csv_path {
        Ok(path) => writeln!(
            reporter.output,
            "Results CSV in {:?}",
            workspace.display_path(&path, &report_directory)
        )?,
        Err(error) => writeln!(
            reporter.output,
            "Results CSV could not be saved. {}",
            safe_diagnostic(&error.to_string())
        )?,
    }
    writeln!(reporter.output, "{counts}")?;
    if counts.stopped || stopped.load(Ordering::Relaxed) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Stopped. Run the same command to resume the reviewed plan.",
        ));
    }
    handoff?;
    if counts.failed != 0 {
        return Err(io::Error::other(
            "Some files could not be verified. Check the results before retrying.",
        ));
    }
    // All batch workers have joined and detached their storage. Release the
    // sequential engine and prepared-package handles before retiring cache.
    drop(active);
    if workspace.publication.is_some() {
        let storage_readers = reporter.storage_readers.clone();
        match storage::retire_completed_cache(
            run,
            fingerprint,
            &workspace,
            storage_readers.as_ref(),
            stopped,
            |progress| {
                reporter.progress(DownloadProgress::Storage(progress));
            },
        ) {
            Ok(result) => {
                let retained = result
                    .items
                    .iter()
                    .filter(|item| item.disposition != CacheCleanupDisposition::Removed)
                    .count();
                if retained > 0 {
                    writeln!(
                        reporter.output,
                        "{retained} cache file(s) retained. Settings can inspect their storage and recovery requirements."
                    )?;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => return Err(error),
            Err(error) => writeln!(
                reporter.output,
                "Transfer cache retained: {}",
                safe_diagnostic(&error.to_string())
            )?,
        }
        verification::check_stopped(stopped)?;
    }
    Ok(())
}

fn require_approved_batch(run: &RunView<'_>, fingerprint: &str, folder: &Path) -> io::Result<()> {
    if !run.is_batch() {
        return Ok(());
    }
    let saved = open_workspace_run(folder)?;
    if saved.fingerprint == fingerprint
        && let ReviewedPlan::Batch(plans) = saved.plan
        && plans.len() == run.catalogs().len()
        && plans.iter().zip(run.catalogs()).all(|(saved, current)| {
            &saved.plan == current.plan && saved.region.as_deref() == current.region
        })
    {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "The workspace does not contain this exact approved catalog batch",
    ))
}

/// Read the newest receipts before opening an attempt report. Bulk recovery may
/// never turn a newly verified row or a restart-only checkpoint into ordinary work.
fn unfinished_retry_rows(
    run: &RunView<'_>,
    fingerprint: &str,
    paths: DownloadPaths<'_>,
    selected: &[usize],
) -> io::Result<Vec<usize>> {
    let status = workspace_status_view_at(run, fingerprint, paths)?;
    unfinished_rows(&status, selected)
}

fn unfinished_rows(status: &WorkspaceStatus, selected: &[usize]) -> io::Result<Vec<usize>> {
    let mut rows = Vec::with_capacity(selected.len());
    for &number in selected {
        let current = &status.rows[number - 1];
        if matches!(
            current.outcome,
            Outcome::Verified | Outcome::AlreadyVerified
        ) {
            continue;
        }
        if current.failure_kind == Some(RecoveryFailure::RestartPartial) {
            return Err(io::Error::other(format!(
                "Row {number} requires an explicit partial restart review"
            )));
        }
        if !matches!(
            current.outcome,
            Outcome::Pending | Outcome::Failed | Outcome::Stopped
        ) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Row {number} is not runnable in the saved batch"),
            ));
        }
        rows.push(number);
    }
    if rows.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "The selected rows are already verified",
        ));
    }
    Ok(rows)
}

fn recovery_failure(error: &io::Error) -> RecoveryFailure {
    if transfer::needs_restart(error) {
        return RecoveryFailure::RestartPartial;
    }
    match error.kind() {
        io::ErrorKind::ConnectionAborted
        | io::ErrorKind::ConnectionRefused
        | io::ErrorKind::ConnectionReset
        | io::ErrorKind::HostUnreachable
        | io::ErrorKind::NetworkDown
        | io::ErrorKind::NetworkUnreachable
        | io::ErrorKind::NotConnected
        | io::ErrorKind::BrokenPipe
        | io::ErrorKind::TimedOut
        | io::ErrorKind::UnexpectedEof => RecoveryFailure::Retryable,
        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied => RecoveryFailure::Unavailable,
        io::ErrorKind::WouldBlock => RecoveryFailure::RateLimited,
        io::ErrorKind::InvalidData => RecoveryFailure::Verification,
        _ => RecoveryFailure::Other,
    }
}

fn transport_expectation(row: &Rom, source: &ProviderLocator) -> io::Result<Rom> {
    let ProviderLocator::InternetArchive {
        file_size,
        file_md5,
        ..
    } = source
    else {
        return Err(io::Error::other(
            "Ordinary downloads require an Internet Archive file",
        ));
    };
    Ok(Rom {
        name: row.name.clone(),
        size: *file_size,
        hashes: Hashes {
            md5: file_md5.clone(),
            ..Hashes::default()
        },
        merge: None,
        status: None,
        source: None,
        skipped: false,
        region_excluded: false,
        evidence: None,
    })
}

fn open_results_csv(folder: &Path) -> io::Result<(impl Write, tempfile::NamedTempFile)> {
    let file = tempfile::Builder::new()
        .prefix("results-")
        .suffix(".csv")
        .tempfile_in(folder)?;
    let mut writer = batch::csv_writer(BufWriter::new(file.reopen()?));
    batch::csv_header(&mut writer)?;
    Ok((writer, file))
}

fn manifest_scope<'a>(
    scopes: &'a [HttpsManifestScope],
    id: &str,
) -> io::Result<&'a HttpsManifestScope> {
    scopes
        .iter()
        .find(|scope| scope.id == id)
        .ok_or_else(transfer::missing_manifest)
}

fn has_torrent_batch(run: &RunView<'_>) -> bool {
    let kind = run.kind();
    let mut files = run
        .rows()
        .map(|row| row.rom)
        .filter_map(|rom| match &rom.source {
            Some(ProviderLocator::BitTorrent(file))
                if !rom.skipped && kind.review_reason(rom).is_none() =>
            {
                Some(file)
            }
            _ => None,
        });
    files
        .next()
        .is_some_and(|first| files.any(|file| file != first))
}

struct PlannedRow<'a> {
    row: RunRow<'a>,
    relative: Option<PathBuf>,
    reason: Option<&'static str>,
    duplicate: bool,
}

/// Internal paths are bound to the frozen run ordering. The visible publication
/// uses the original component or torrent path separately.
pub(crate) fn run_relative(row: &RunRow<'_>) -> Option<PathBuf> {
    let file = portable_relative_path(&row.rom.name)?;
    Some(if row.plan.kind() == PlanKind::ArchiveFiles {
        file
    } else {
        PathBuf::from(set_directory(row.global_set_index, &row.set.name)).join(file)
    })
}

/// Check portable publication conflicts before approving a batch destination.
/// Native object checks and no-clobber publication remain required at execution.
pub(crate) fn validate_publication(run: &RunView<'_>) -> io::Result<()> {
    publication::preflight(run)?;
    TorrentPieceReviews::from_view(run).map(|_| ())
}

fn planned_rows<'a>(run: &RunView<'a>) -> impl Iterator<Item = PlannedRow<'a>> {
    let mut set_index = None;
    let mut filenames = HashSet::new();
    let mut transfer_order = HashMap::new();
    let mut rows = Vec::with_capacity(run.len());
    for row in run.rows() {
        if set_index.replace(row.global_set_index) != Some(row.global_set_index) {
            filenames.clear();
        }
        let relative = run_relative(&row);
        let reason = row.plan.kind().review_reason(row.rom);
        let duplicate = relative.is_some()
            && reason.is_none()
            && row.rom.source.is_some()
            && !filenames.insert(row.rom.name.to_lowercase());
        let order = if run.is_batch() && !row.rom.skipped && reason.is_none() && !duplicate {
            row.rom.source.as_ref().map_or(row.ordinal, |source| {
                *transfer_order.entry(source).or_insert(row.ordinal)
            })
        } else {
            row.ordinal
        };
        rows.push((
            order,
            PlannedRow {
                row,
                relative,
                reason,
                duplicate,
            },
        ));
    }
    if run.is_batch() {
        // Keep equal complete locators adjacent, including sources without a
        // reusable transport digest. Each original component is still verified.
        // Frozen ordinals do not change when physical transfers are grouped.
        rows.sort_unstable_by_key(|(order, row)| (*order, row.row.ordinal));
    }
    rows.into_iter().map(|(_, row)| row)
}

#[derive(Default)]
struct QueuedTorrents<'a, 'review> {
    by_hash: HashMap<&'a str, usize>,
    groups: Vec<batch_download::Group<'review>>,
    rows: HashMap<(usize, usize), Vec<PlannedRow<'a>>>,
}

impl<'a: 'review, 'review> QueuedTorrents<'a, 'review> {
    fn accepts(&self, file: &TorrentFile) -> bool {
        self.by_hash
            .get(file.info_hash.as_str())
            .and_then(|&group| self.rows.get(&(group, file.index)))
            .and_then(|rows| rows.first())
            .is_none_or(|row| {
                matches!(&row.row.rom.source,
                Some(ProviderLocator::BitTorrent(reviewed)) if reviewed == file)
            })
    }

    fn add(
        &mut self,
        row: PlannedRow<'a>,
        file: &'a TorrentFile,
        reviewed_members: Option<&'review [&'review TorrentFile]>,
    ) {
        let group = *self.by_hash.entry(&file.info_hash).or_insert_with(|| {
            let group = self.groups.len();
            self.groups.push(batch_download::Group {
                members: Vec::new(),
            });
            group
        });
        let rows = self.rows.entry((group, file.index)).or_default();
        if rows.is_empty() {
            self.groups[group].members.push(torrent::DownloadMember {
                file,
                reviewed_members,
            });
        }
        rows.push(row);
    }

    fn report_waiting(&self, reporter: &mut DownloadReporter<'_, impl Write>, batch: bool) {
        for (group, torrent) in self.groups.iter().enumerate() {
            for member in &torrent.members {
                if let Some(rows) = self.rows.get(&(group, member.file.index)) {
                    for row in rows {
                        reporter.progress(DownloadProgress::TorrentRowQueued {
                            row: row.row.ordinal,
                            origin: batch.then_some(row.row.origin),
                            group,
                            index: member.file.index,
                        });
                    }
                }
                reporter.progress(DownloadProgress::TorrentBatch(
                    TorrentBatchProgress::Queued {
                        group,
                        index: member.file.index,
                        name: &member.file.path,
                        size: member.file.size,
                    },
                ));
            }
        }
    }
}

fn stage_rom<'a>(
    rom: &Rom,
    source: &'a ProviderLocator,
    relative: &Path,
    workspace: &Workspace,
    active: &mut ActiveTransfers<'a>,
    stopped: &AtomicBool,
    reporter: &mut DownloadReporter<'_, impl Write>,
) -> io::Result<Outcome> {
    let file_path = source.file_path();
    let file_size = source.file_size();
    let format = match source {
        ProviderLocator::GithubRelease(_) => None,
        _ => ArchiveFormat::for_member(file_path, &rom.name),
    };
    if rom.size.is_some_and(|size| size > MAX_FILE_BYTES)
        || file_size.is_some_and(|size| size > MAX_FILE_BYTES)
    {
        return Err(io::Error::other(
            "A download or verified member may be up to 8 GiB",
        ));
    }
    let slot = &mut active.current[usize::from(format.is_some())];
    let needs_transfer = slot.as_ref().is_none_or(|active| active.source != source);
    let manifest = match source {
        ProviderLocator::HttpsManifest(asset) if needs_transfer => {
            Some(transfer::ManifestTarget::resolve(
                manifest_scope(active.manifest_scopes, &asset.manifest_id)?,
                asset,
            )?)
        }
        _ => None,
    };
    let destination = workspace.verified.path().join(relative);
    let parents = workspace.prepare_parent(relative)?;
    let existing_verified = if let Some(existing) = metadata_if_present(&destination)? {
        require_regular(&existing, &destination)?;
        reporter.progress(DownloadProgress::Verifying);
        verification::write_verified(&destination, rom, &mut io::sink(), stopped).map_err(
            |error| {
                io::Error::new(
                    error.kind(),
                    format!("Could not verify existing output {destination:?}. {error}"),
                )
            },
        )?;
        let original_ready = if let Some(output) = &workspace.publication {
            match source {
                ProviderLocator::BitTorrent(source) => {
                    output.recover_torrent(source, &workspace.cache, stopped)?
                }
                _ => {
                    output.publish_file(
                        &rom.name,
                        &mut recovery::open_regular(&destination)?,
                        stopped,
                    )?;
                    true
                }
            }
        } else {
            true
        };
        if original_ready {
            return Ok(Outcome::AlreadyVerified);
        }
        true
    } else {
        false
    };
    if !existing_verified
        && !matches!(source, ProviderLocator::BitTorrent(_))
        && let Some(output) = &workspace.publication
    {
        reporter.progress(DownloadProgress::Verifying);
        workspace.cache.verify_current()?;
        let mut temporary = tempfile::NamedTempFile::new_in(workspace.cache.path())?;
        if output.reuse_file(rom, temporary.as_file_mut(), stopped)? {
            temporary.as_file().sync_all()?;
            verification::check_stopped(stopped)?;
            workspace.verify_root()?;
            workspace.cache.verify_current()?;
            workspace.verified.verify_current()?;
            for parent in &parents {
                parent.verify_current()?;
            }
            temporary
                .persist_noclobber(&destination)
                .map_err(|error| error.error)?;
            active.progress.downloaded = Some(0);
            return Ok(Outcome::AlreadyVerified);
        }
    }
    if let Some(reviewed) = active.restart.take() {
        transfer::restart_partial(source, &workspace.cache, reviewed)?;
    }

    // A standalone file between two package members does not evict the archive.
    if needs_transfer {
        if format.is_some() && !active.prepared_archives.insert(source) {
            active.repeat_bytes_left = active.repeat_bytes_left
                .checked_sub(file_size.unwrap_or(0))
                .ok_or_else(|| io::Error::other("Repeated archive preparation exceeds 8 GiB. Group rows by package or split the plan."))?;
        }
        let published = if let ProviderLocator::BitTorrent(source) = source {
            let mut bytes = 0;
            publication::open_published_torrent_observed(
                workspace.root.path(),
                source,
                true,
                stopped,
                |count| {
                    bytes += count as u64;
                    reporter.progress(DownloadProgress::Storage(StorageProgress {
                        phase: StoragePhase::Reusing,
                        completed_files: 0,
                        total_files: Some(1),
                        bytes_read: bytes,
                        total_bytes: Some(source.size),
                    }));
                    Ok(())
                },
            )?
            .map(|(file, _)| file)
        } else {
            None
        };
        let file = report_transfer(
            file_path,
            &mut active.progress,
            reporter,
            Instant::now,
            |mut progress| match (source, published) {
                (ProviderLocator::BitTorrent(source), Some(published)) => Ok((
                    published,
                    active.prior_torrent_members.get(source).copied(),
                    None,
                )),
                (ProviderLocator::BitTorrent(file), None) => match active.queued_torrent.take() {
                    Some(result) => result,
                    None => active.torrent_session.fetch(
                        torrent::DownloadMember {
                            file,
                            reviewed_members: active.torrent_piece_reviews.members_for(file),
                        },
                        &workspace.cache,
                        stopped,
                        &mut progress,
                        active.capture_torrent_metainfo,
                    ),
                }
                .map(|member| (member.file, Some(member.verification), member.metainfo)),
                _ => transfer::fetch(
                    source,
                    &workspace.cache,
                    stopped,
                    manifest,
                    || {
                        let rate_limit = match source {
                            ProviderLocator::GithubRelease(_) => {
                                return active.github.check_listing(source);
                            }
                            ProviderLocator::EdgeEmu(_) => active.edge_emu_rate_limit.as_ref(),
                            ProviderLocator::HttpsManifest(asset) => {
                                active.manifest_rate_limits.get(asset.manifest_id.as_str())
                            }
                            _ => active.archive_rate_limit.as_ref(),
                        };
                        rate_limit.map_or(Ok(()), |message| {
                            Err(io::Error::new(io::ErrorKind::WouldBlock, message.clone()))
                        })
                    },
                    &mut |written, total| progress(torrent::TransferUpdate::Bytes(written, total)),
                )
                .map(|file| (file, None, None)),
            },
        );
        if let Err(error) = &file
            && error.kind() == io::ErrorKind::WouldBlock
        {
            match source {
                ProviderLocator::GithubRelease(_) => {
                    active.github.rate_limit = Some(error.to_string());
                }
                ProviderLocator::InternetArchive { .. } => {
                    active.archive_rate_limit = Some(error.to_string());
                }
                ProviderLocator::EdgeEmu(_) => {
                    active.edge_emu_rate_limit = Some(error.to_string());
                }
                ProviderLocator::HttpsManifest(asset) => {
                    active
                        .manifest_rate_limits
                        .insert(asset.manifest_id.as_str(), error.to_string());
                }
                ProviderLocator::BitTorrent(_) => {}
            }
        }
        let mut torrent_member = None;
        let mut metainfo = None;
        let package = file.and_then(|(file, verification, resolved_metainfo)| {
            torrent_member = verification;
            metainfo = resolved_metainfo;
            reporter.progress(DownloadProgress::Verifying);
            PreparedDownload::from_file(file, format, stopped)
        });
        *slot = Some(ActiveTransfer {
            source,
            package,
            torrent_member,
            metainfo,
        });
    } else {
        reporter.progress(DownloadProgress::Verifying);
    }
    let transfer = slot
        .as_mut()
        .ok_or_else(|| io::Error::other("No prepared download"))?;
    let package = transfer.package.as_mut().map_err(|error| {
        active.progress.failure = Some(recovery_failure(error));
        torrent::diagnostics::copy_error(error)
    })?;
    if active.progress.downloaded.is_none() {
        active.progress.downloaded = active.progress.total;
    }
    if format == Some(ArchiveFormat::SevenZip) {
        writeln!(reporter.output, "    Verifying 7z member {:?}", rom.name)?;
        reporter.output.flush()?;
    }
    workspace.cache.verify_current()?;
    let mut temporary = tempfile::NamedTempFile::new_in(workspace.cache.path())?;
    package.write_verified(
        rom,
        temporary.as_file_mut(),
        stopped,
        &mut active.seven_zip_budget,
    )?;
    temporary.as_file().sync_all()?;
    if stopped.load(Ordering::Relaxed) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Stopped before publishing",
        ));
    }
    workspace.verify_root()?;
    workspace.cache.verify_current()?;
    workspace.verified.verify_current()?;
    for parent in &parents {
        parent.verify_current()?;
    }
    if let Some(output) = &workspace.publication {
        match source {
            ProviderLocator::BitTorrent(source) => {
                output.publish_torrent(source, package.original(), stopped)?
            }
            _ => output.publish_file(&rom.name, temporary.as_file_mut(), stopped)?,
        }
        workspace.verify_root()?;
        workspace.verified.verify_current()?;
        for parent in parents {
            parent.verify_current()?;
        }
    }
    if existing_verified {
        verification::write_verified(&destination, rom, &mut io::sink(), stopped)?;
    } else {
        temporary
            .persist_noclobber(&destination)
            .map_err(|error| error.error)?;
    }
    // An existing verified ROM alone cannot attest to fetching the raw member.
    active.progress.torrent_member = transfer.torrent_member;
    active.progress.metainfo.clone_from(&transfer.metainfo);
    Ok(Outcome::Verified)
}

fn report_transfer<T>(
    file_path: &str,
    transfer_progress: &mut TransferProgress,
    reporter: &mut DownloadReporter<'_, impl Write>,
    mut clock: impl FnMut() -> Instant,
    fetch: impl FnOnce(&mut dyn FnMut(torrent::TransferUpdate) -> io::Result<()>) -> io::Result<T>,
) -> io::Result<T> {
    let mut last_report = None;
    let mut last_update: Option<Instant> = None;
    let mut rate_meter = RateMeter::default();
    let mut last_rate = None;
    let mut pending = None;
    let mut progress = |update| {
        let (written, total) = match update {
            torrent::TransferUpdate::Bytes(written, total) => (written, total),
            torrent::TransferUpdate::TorrentPayload(received) => {
                reporter.progress(DownloadProgress::TorrentPayload { received });
                return Ok(());
            }
            torrent::TransferUpdate::Torrent(status) => {
                reporter.progress(DownloadProgress::Torrent(status));
                return Ok(());
            }
        };
        let now = clock();
        let restarted = transfer_progress
            .downloaded
            .is_some_and(|last| written < last);
        let rate = rate_meter.observe(written, now);
        let rate_changed = rate != last_rate;
        last_rate = rate;
        transfer_progress.downloaded = Some(written);
        transfer_progress.total = Some(total);
        let observation = DownloadProgress::Transferring {
            received: written,
            total,
            rate,
        };
        pending = Some(observation);
        if reporter.on_progress.is_some()
            && (written == total
                || restarted
                || rate_changed
                || last_update
                    .is_none_or(|last| now.saturating_duration_since(last) >= PROGRESS_INTERVAL))
        {
            reporter.progress(observation);
            pending = None;
            last_update = Some(now);
        }
        if written == total
            || written == 0
            || (last_report == Some(0) && written > 0)
            || last_report.is_none_or(|last| written.saturating_sub(last) >= 1024 * 1024)
            || (rate_changed && rate.is_some())
        {
            write!(
                reporter.output,
                "    Downloading {file_path:?} — {written}/{total} bytes"
            )?;
            if let Some(rate) = rate {
                write!(reporter.output, " · {} B/s", rate.bytes_per_second())?;
                if let Some(eta) = rate.eta(written, (total > 0).then_some(total)) {
                    write!(reporter.output, " · ETA {} s", eta.as_secs())?;
                }
            }
            writeln!(reporter.output)?;
            reporter.output.flush()?;
            last_report = Some(written);
        }
        Ok(())
    };
    let result = fetch(&mut progress);
    // Stop and transfer errors can leave bytes below the reporting interval.
    // Flush that observation before the row finishes; never invent an initial
    // zero, which would count a saved offset or complete cache hit as traffic.
    if let Some(observation) = pending {
        reporter.progress(observation);
    }
    result
}

struct ActiveTransfers<'a> {
    current: [Option<ActiveTransfer<'a>>; 2],
    prepared_archives: HashSet<&'a ProviderLocator>,
    repeat_bytes_left: u64,
    seven_zip_budget: SevenZipBudget,
    github: GithubTransfers<'a>,
    archive_rate_limit: Option<String>,
    edge_emu_rate_limit: Option<String>,
    manifest_scopes: &'a [HttpsManifestScope],
    manifest_rate_limits: HashMap<&'a str, String>,
    progress: TransferProgress,
    restart: Option<transfer::CheckpointReview>,
    torrent_session: torrent::DownloadSession,
    torrent_piece_reviews: &'a TorrentPieceReviews<'a>,
    queued_torrent: Option<io::Result<VerifiedTorrentMember>>,
    capture_torrent_metainfo: bool,
    prior_torrent_members: HashMap<&'a TorrentFile, TorrentMemberVerification>,
}

struct TorrentPieceReviews<'a> {
    targets: HashSet<&'a TorrentFile>,
    groups: HashMap<&'a str, Vec<&'a TorrentFile>>,
}

impl<'a> TorrentPieceReviews<'a> {
    fn from_view(run: &RunView<'a>) -> io::Result<Self> {
        let mut targets = HashSet::new();
        let mut groups: HashMap<&str, Vec<&TorrentFile>> = HashMap::new();
        let mut identities = HashMap::new();
        let mut reviewed = HashSet::new();
        for row in run.rows() {
            if let Some(ProviderLocator::BitTorrent(file)) = &row.rom.source {
                check_torrent_identity(&mut identities, file)?;
            }
        }
        for catalog in run.catalogs() {
            for file in catalog.plan.torrent_piece_targets() {
                targets.insert(file);
            }
            for file in catalog
                .plan
                .torrent_piece_targets()
                .iter()
                .chain(catalog.plan.torrent_piece_companions())
            {
                check_torrent_identity(&mut identities, file)?;
                if reviewed.insert((file.info_hash.as_str(), file.index)) {
                    groups.entry(&file.info_hash).or_default().push(file);
                }
            }
        }
        for members in groups.values_mut() {
            members.sort_unstable_by_key(|file| file.index);
        }
        Ok(Self { targets, groups })
    }

    fn members_for(&self, file: &TorrentFile) -> Option<&[&'a TorrentFile]> {
        self.targets.contains(file).then(|| {
            self.groups
                .get(file.info_hash.as_str())
                .map_or(&[][..], Vec::as_slice)
        })
    }
}

fn check_torrent_identity<'a>(
    identities: &mut HashMap<(&'a str, usize), &'a TorrentFile>,
    file: &'a TorrentFile,
) -> io::Result<()> {
    if let Some(previous) = identities.insert((file.info_hash.as_str(), file.index), file)
        && previous != file
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Catalogs contain conflicting reviewed torrent member identities",
        ));
    }
    Ok(())
}

#[derive(Default)]
struct TransferProgress {
    downloaded: Option<u64>,
    total: Option<u64>,
    torrent_member: Option<TorrentMemberVerification>,
    metainfo: Option<Bytes>,
    failure: Option<RecoveryFailure>,
}
#[derive(Default)]
struct GithubTransfers<'a> {
    client: Option<GithubReleases>,
    listings: HashMap<&'a GithubReleaseScope, io::Result<GithubReleaseListing>>,
    rate_limit: Option<String>,
}

impl<'a> GithubTransfers<'a> {
    fn check_listing(&mut self, source: &'a ProviderLocator) -> io::Result<()> {
        let ProviderLocator::GithubRelease(asset) = source else {
            return Ok(());
        };
        if let Some(error) = &self.rate_limit {
            return Err(io::Error::new(io::ErrorKind::WouldBlock, error.clone()));
        }
        if self.listings.len() >= MAX_CACHED_GITHUB_RELEASES
            && !self.listings.contains_key(&asset.scope)
        {
            self.listings.clear();
        }
        let listing = self
            .listings
            .entry(&asset.scope)
            .or_insert_with(|| {
                self.client
                    .get_or_insert_with(GithubReleases::new)
                    .list_release(&asset.scope)
            })
            .as_ref()
            .map_err(|error| io::Error::new(error.kind(), error.to_string()))?;
        asset.matches_listing(listing).map_err(|reason| {
            let (kind, message) = match reason {
                SourceReview::Unavailable => (
                    io::ErrorKind::NotFound,
                    "The saved GitHub asset is missing from the current public release. Review the source.",
                ),
                _ => (
                    io::ErrorKind::InvalidData,
                    "The current GitHub release does not confirm the saved asset identity. Review the source.",
                ),
            };
            io::Error::new(kind, message)
        })
    }
}

struct ActiveTransfer<'a> {
    source: &'a ProviderLocator,
    package: io::Result<PreparedDownload>,
    torrent_member: Option<TorrentMemberVerification>,
    metainfo: Option<Bytes>,
}

#[derive(Default)]
struct RunCounts {
    verified: usize,
    skipped: usize,
    unresolved: usize,
    needs_review: usize,
    failed: usize,
    stopped: bool,
}

impl RunCounts {
    fn record(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Verified | Outcome::AlreadyVerified => self.verified += 1,
            Outcome::Skipped => self.skipped += 1,
            Outcome::Unresolved => self.unresolved += 1,
            Outcome::NeedsReview => self.needs_review += 1,
            Outcome::Failed => self.failed += 1,
            Outcome::Stopped => self.stopped = true,
            // Pending rows have no result in this attempt.
            Outcome::Pending => {}
        }
    }
}

impl std::fmt::Display for RunCounts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} verified, {} skipped, {} unresolved, {} needing review, {} failed",
            self.verified, self.skipped, self.unresolved, self.needs_review, self.failed
        )
    }
}

#[derive(Serialize)]
struct RowResult<'a> {
    plan_sha256: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    origin: Option<BatchRowId>,
    row_index: usize,
    set_index: usize,
    rom: &'a str,
    source: Option<&'a ProviderLocator>,
    #[serde(skip_serializing_if = "Option::is_none")]
    verification: Option<&'static str>,
    outcome: &'a Outcome,
    detail: Option<&'a str>,
    bytes_downloaded: Option<u64>,
    total_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    torrent_member: Option<TorrentMemberVerification>,
    failure_kind: Option<RecoveryFailure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    torrent_diagnostics: Option<&'a torrent::diagnostics::TorrentFailureDiagnostics>,
}

struct Workspace {
    root: DirectoryAnchor,
    filesystem_root: PathBuf,
    started_before: bool,
    cache: DirectoryAnchor,
    verified: DirectoryAnchor,
    _lock: File,
    publication: Option<Publication>,
}

impl Workspace {
    #[cfg(test)]
    fn open(folder: &Path, fingerprint: &str) -> io::Result<Self> {
        Self::open_for(folder, fingerprint, PlanKind::Dat)
    }

    fn open_for(folder: &Path, fingerprint: &str, kind: PlanKind) -> io::Result<Self> {
        let new = match fs::create_dir(folder) {
            Ok(()) => true,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => false,
            Err(error) => return Err(error),
        };
        let root = DirectoryAnchor::open(folder)?;
        #[cfg(windows)]
        let filesystem_root = root.extended_path()?;
        #[cfg(not(windows))]
        let filesystem_root = folder.to_owned();
        let marker = filesystem_root.join("reviewed-plan.sha256");
        if !new {
            recovery::verify_plan(&root, fingerprint)?;
        }

        let lock_path = filesystem_root.join("run.lock");
        root.verify_current()?;
        if let Some(existing) = metadata_if_present(&lock_path)? {
            require_regular(&existing, &lock_path)?;
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)?;
        lock.try_lock().map_err(|error| {
            io::Error::other(format!(
                "Could not lock the Retro Fetcher workspace. {error}"
            ))
        })?;
        if !new {
            recovery::verify_plan(&root, fingerprint)?;
        }
        let started_before = recovery::verify_legacy_plan(&root, fingerprint)?;
        if !started_before {
            root.verify_current()?;
            let mut temporary = tempfile::NamedTempFile::new_in(&filesystem_root)?;
            temporary.write_all(fingerprint.as_bytes())?;
            temporary.as_file().sync_all()?;
            root.verify_current()?;
            temporary
                .persist_noclobber(&marker)
                .map_err(|error| error.error)?;
        }
        let cache = filesystem_root.join("downloads");
        let verified = filesystem_root.join(match kind {
            PlanKind::Dat => "verified",
            PlanKind::ArchiveFiles => "files",
        });
        root.verify_current()?;
        let cache = ensure_directory(&cache)?;
        root.verify_current()?;
        let verified = ensure_directory(&verified)?;
        Ok(Self {
            root,
            filesystem_root,
            started_before,
            cache,
            verified,
            _lock: lock,
            publication: None,
        })
    }

    fn verify_root(&self) -> io::Result<()> {
        self.root.verify_current()?;
        #[cfg(windows)]
        self.root.verify_path(&self.filesystem_root)?;
        Ok(())
    }

    fn display_path(&self, path: &Path, directory: &Path) -> PathBuf {
        path.strip_prefix(&self.filesystem_root)
            .map_or_else(|_| path.to_owned(), |relative| directory.join(relative))
    }

    fn prepare_parent(&self, relative: &Path) -> io::Result<Vec<DirectoryAnchor>> {
        self.verify_root()?;
        anchored_parents(&self.verified, relative)
    }
}

fn anchored_parents(root: &DirectoryAnchor, relative: &Path) -> io::Result<Vec<DirectoryAnchor>> {
    root.verify_current()?;
    let mut path = root.path().to_owned();
    let mut parents = Vec::<DirectoryAnchor>::new();
    if let Some(parent) = relative.parent() {
        for component in parent {
            if let Some(previous) = parents.last() {
                previous.verify_current()?;
            }
            path.push(component);
            parents.push(ensure_directory(&path)?);
        }
    }
    Ok(parents)
}

fn ensure_directory(path: &Path) -> io::Result<DirectoryAnchor> {
    match fs::create_dir(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    DirectoryAnchor::open(path)
}

fn metadata_if_present(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn require_regular(metadata: &fs::Metadata, path: &Path) -> io::Result<()> {
    if !metadata.is_file() || is_link(metadata) {
        return Err(io::Error::other(format!(
            "Expected a regular file at {path:?}"
        )));
    }
    Ok(())
}

fn set_directory(index: usize, set_name: &str) -> String {
    let label: String = set_name
        .chars()
        .take(48)
        .map(|character| {
            if character.is_alphanumeric() || matches!(character, ' ' | '-' | '_' | '(' | ')') {
                character
            } else {
                '_'
            }
        })
        .collect();
    format!("{:06}-{}", index + 1, label.trim_end())
}

pub(crate) fn portable_relative_path(name: &str) -> Option<PathBuf> {
    let parts = name.split('/');
    if name.len() > 1024
        || parts.clone().count() > 16
        || !parts.clone().all(|part| portable_component(part, 240))
    {
        return None;
    }
    Some(parts.collect())
}

pub(crate) fn portable_component(name: &str, max_bytes: usize) -> bool {
    if name.is_empty()
        || name.len() > max_bytes
        || name.ends_with([' ', '.'])
        || name
            .chars()
            .any(|character| character.is_control() || "<>:\"/\\|?*".contains(character))
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return false;
    }
    !(stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|suffix| {
            matches!(
                suffix,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_batch_summary_does_not_count_an_unresolved_row_as_skipped() {
        let mut counts = RunCounts::default();
        for outcome in [Outcome::Verified, Outcome::Verified, Outcome::Unresolved] {
            counts.record(outcome);
        }
        assert_eq!(
            counts.to_string(),
            "2 verified, 0 skipped, 1 unresolved, 0 needing review, 0 failed"
        );
    }

    #[test]
    fn regional_download_summary_keeps_each_recorded_outcome_distinct() {
        let mut counts = RunCounts::default();
        for (outcome, rows) in [
            (Outcome::Verified, 473),
            (Outcome::Skipped, 666),
            (Outcome::Unresolved, 7),
            (Outcome::NeedsReview, 2),
            (Outcome::Failed, 10),
        ] {
            for _ in 0..rows {
                counts.record(outcome);
            }
        }
        assert_eq!(
            counts.to_string(),
            "473 verified, 666 skipped, 7 unresolved, 2 needing review, 10 failed"
        );
    }

    #[test]
    fn interrupted_direct_transfers_report_the_final_subinterval_bytes() {
        struct Case {
            name: &'static str,
            offset: u64,
            failure: io::ErrorKind,
            expected: [u64; 3],
        }
        for case in [
            Case {
                name: "fresh stopped transfer",
                offset: 0,
                failure: io::ErrorKind::Interrupted,
                expected: [0, 64, 96],
            },
            Case {
                name: "resumed stopped transfer",
                offset: 4096,
                failure: io::ErrorKind::Interrupted,
                expected: [4096, 4160, 4192],
            },
            Case {
                name: "provider ends early",
                offset: 0,
                failure: io::ErrorKind::UnexpectedEof,
                expected: [0, 64, 96],
            },
        ] {
            let start = Instant::now();
            let mut times = [0, 200, 201]
                .map(|ms| start + Duration::from_millis(ms))
                .into_iter();
            let mut transferred = TransferProgress::default();
            let mut received = Vec::new();
            let reports = std::cell::Cell::new(0);
            let mut output = Vec::new();
            let mut observer = |event: DownloadProgress<'_>| {
                if let DownloadProgress::Transferring {
                    received: bytes,
                    total,
                    rate,
                } = event
                {
                    assert_eq!(total, 8192);
                    assert!(
                        rate.is_none(),
                        "A subsecond observation is not a measured rate"
                    );
                    received.push(bytes);
                    reports.set(reports.get() + 1);
                }
            };
            let mut reporter = DownloadReporter {
                storage_readers: None,
                output: &mut output,
                on_torrent_completed: None,
                on_progress: Some(&mut observer),
            };
            let result: io::Result<()> = report_transfer(
                "owned.bin",
                &mut transferred,
                &mut reporter,
                || {
                    times
                        .next()
                        .expect("one timestamp per producer observation")
                },
                |progress| {
                    progress(torrent::TransferUpdate::Bytes(case.offset, 8192))?;
                    progress(torrent::TransferUpdate::Bytes(case.offset + 64, 8192))?;
                    progress(torrent::TransferUpdate::Bytes(case.offset + 96, 8192))?;
                    assert_eq!(
                        reports.get(),
                        2,
                        "The tail stays throttled until the producer exits"
                    );
                    Err(io::Error::new(case.failure, "owned interrupted fixture"))
                },
            );
            assert_eq!(result.unwrap_err().kind(), case.failure, "{}", case.name);
            assert_eq!(received, case.expected, "{}", case.name);
            assert_eq!(
                transferred.downloaded,
                received.last().copied(),
                "{}",
                case.name
            );
            assert_eq!(transferred.total, Some(8192));
            assert_eq!(
                received.last().unwrap() - received[0],
                96,
                "Only new bytes count: {}",
                case.name
            );
        }
    }

    #[test]
    fn completed_cache_progress_preserves_its_offset_without_new_traffic() -> io::Result<()> {
        let mut transferred = TransferProgress::default();
        let mut observations = Vec::new();
        let mut output = Vec::new();
        let mut observer = |event: DownloadProgress<'_>| {
            if let DownloadProgress::Transferring {
                received,
                total,
                rate,
            } = event
            {
                observations.push((received, total, rate));
            }
        };
        report_transfer(
            "owned.bin",
            &mut transferred,
            &mut DownloadReporter {
                storage_readers: None,
                output: &mut output,
                on_torrent_completed: None,
                on_progress: Some(&mut observer),
            },
            Instant::now,
            |progress| progress(torrent::TransferUpdate::Bytes(8192, 8192)),
        )?;
        assert_eq!(observations, [(8192, 8192, None)]);
        assert_eq!(transferred.downloaded, Some(8192));
        Ok(())
    }

    #[test]
    fn ordinary_archives_are_downloaded_whole_and_kept_out_of_the_dat_handoff() -> io::Result<()> {
        use crate::internet_archive::{ItemListing, ListedFile};
        let name = "nested/Whole File.zip";
        let plan = Plan::from_archive_listing(
            ItemListing {
                item_id: "example".into(),
                files: vec![ListedFile {
                    path: name.into(),
                    size: Some(3),
                    md5: Some("900150983cd24fb0d6963f7d28e17f72".into()),
                    sha1: None,
                    crc32: None,
                }],
            },
            Some(name),
        )?;
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("workspace");
        let fingerprint = "f".repeat(64);
        let workspace = Workspace::open_for(&folder, &fingerprint, PlanKind::ArchiveFiles)?;
        let source = plan.sets()[0].roms[0].source.as_ref().unwrap();
        transfer::cache_fixture(source, &workspace.cache, b"abc")?;
        drop(workspace);

        let stopped = AtomicBool::new(false);
        let mut report = Vec::new();
        let mut phases = Vec::new();
        run_selection(
            &plan,
            &fingerprint,
            &folder,
            RunSelection::All,
            &[],
            &stopped,
            DownloadReporter {
                storage_readers: None,
                output: &mut report,
                on_torrent_completed: None,
                on_progress: Some(&mut |event| match event {
                    DownloadProgress::Started { rows: 1 } => phases.push("started"),
                    DownloadProgress::RowStarted { row: 1, .. } => phases.push("row"),
                    DownloadProgress::Transferring {
                        received: 3,
                        total: 3,
                        rate: None,
                    } => phases.push("bytes"),
                    DownloadProgress::Verifying => phases.push("verifying"),
                    DownloadProgress::RowFinished {
                        outcome: RowOutcome::Verified,
                        detail: None,
                    } => phases.push("verified"),
                    DownloadProgress::Finalizing => phases.push("finalizing"),
                    _ => {}
                }),
            },
        )?;
        assert_eq!(phases.first(), Some(&"started"));
        assert_eq!(phases.get(1), Some(&"row"));
        assert!(phases.ends_with(&["verifying", "verified", "finalizing"]));
        let report = String::from_utf8_lossy(&report);
        assert!(!report.contains(" B/s"));
        assert!(!report.contains("ETA "));
        assert!(report.contains("Listing-verified downloads in"));
        assert!(!report.contains("Verified files in"));
        assert!(!folder.join("verified").exists());
        let output = folder.join("files").join(name);
        assert_eq!(fs::read(&output)?, b"abc");

        let mut resume = Vec::new();
        run(&plan, &fingerprint, &folder, &[], &stopped, &mut resume)?;
        assert!(String::from_utf8_lossy(&resume).contains("Already verified"));
        fs::write(&output, b"old")?;
        assert!(run(&plan, &fingerprint, &folder, &[], &stopped, &mut io::sink()).is_err());
        assert_eq!(fs::read(output)?, b"old");
        Ok(())
    }

    #[test]
    fn a_github_asset_without_a_provider_digest_can_retry_after_dat_mismatch() -> io::Result<()> {
        use sha2::{Digest, Sha256};

        use crate::github_releases::GithubReleaseAsset;

        let directory = tempfile::tempdir()?;
        let dat = directory.path().join("catalog.dat");
        let expected_bytes = b"good";
        let sha256 = hex::encode(Sha256::digest(expected_bytes));
        fs::write(
            &dat,
            format!(
                r#"<datafile><game name="Fixture"><rom name="game.gb" size="4" sha256="{sha256}"/></game></datafile>"#,
            ),
        )?;
        let mut plan = Plan::open_dat(&dat)?;
        let source = ProviderLocator::GithubRelease(GithubReleaseAsset {
            scope: GithubReleaseScope::parse("example/repository@v1")?,
            release_id: 1,
            asset_id: 2,
            name: "game.gb".to_owned(),
            size: 4,
            sha256: None,
        });
        plan.sets_mut()[0].roms[0].source = Some(source.clone());
        let fingerprint = "f".repeat(64);
        let folder = directory.path().join("workspace");
        let stopped = AtomicBool::new(false);

        let workspace = Workspace::open(&folder, &fingerprint)?;
        transfer::checkpoint_fixture(&source, &workspace.cache, b"fail")?;
        drop(workspace);

        let mut report = Vec::new();
        let mut completion = None;
        run_selection(
            &plan,
            &fingerprint,
            &folder,
            RunSelection::All,
            &[],
            &stopped,
            DownloadReporter {
                storage_readers: None,
                output: &mut report,
                on_torrent_completed: None,
                on_progress: Some(&mut |event| {
                    if let DownloadProgress::RowFinished {
                        outcome: RowOutcome::Failed,
                        detail,
                    } = event
                    {
                        completion = detail.map(str::to_owned);
                    }
                }),
            },
        )
        .expect_err("same-size mismatched bytes must fail DAT verification");
        assert!(
            completion
                .expect("the failed row reports a completion diagnostic")
                .contains("SHA-256 mismatch")
        );
        assert!(String::from_utf8_lossy(&report).contains("SHA-256 mismatch"));
        let output = folder.join("verified/000001-Fixture/game.gb");
        assert!(!output.exists());
        assert_eq!(fs::read_dir(folder.join("downloads"))?.count(), 0);

        let workspace = Workspace::open(&folder, &fingerprint)?;
        transfer::checkpoint_fixture(&source, &workspace.cache, expected_bytes)?;
        drop(workspace);

        run(&plan, &fingerprint, &folder, &[], &stopped, &mut io::sink())?;
        assert_eq!(fs::read(&output)?, expected_bytes);
        assert_eq!(fs::read_dir(folder.join("downloads"))?.count(), 0);
        run(&plan, &fingerprint, &folder, &[], &stopped, &mut io::sink())?;
        assert_eq!(fs::read(&output)?, expected_bytes);
        Ok(())
    }

    #[test]
    fn github_resume_checks_the_listing_digest_on_existing_outputs() -> io::Result<()> {
        use md5::Md5;
        use sha2::{Digest, Sha256};

        use crate::github_releases::GithubReleaseAsset;

        let directory = tempfile::tempdir()?;
        let dat = directory.path().join("catalog.dat");
        let existing_bytes = b"fail";
        let md5 = hex::encode(Md5::digest(existing_bytes));
        fs::write(
            &dat,
            format!(
                r#"<datafile><game name="Fixture"><rom name="game.gb" size="4" md5="{md5}"/></game></datafile>"#
            ),
        )?;
        let mut plan = Plan::open_dat(&dat)?;
        plan.sets_mut()[0].roms[0].source =
            Some(ProviderLocator::GithubRelease(GithubReleaseAsset {
                scope: GithubReleaseScope::parse("example/repository@v1")?,
                release_id: 1,
                asset_id: 2,
                name: "game.gb".into(),
                size: 4,
                sha256: Some(hex::encode(Sha256::digest(b"good"))),
            }));
        let fingerprint = "f".repeat(64);
        let folder = directory.path().join("workspace");
        let workspace = Workspace::open(&folder, &fingerprint)?;
        let relative = Path::new("000001-Fixture/game.gb");
        let parents = workspace.prepare_parent(relative)?;
        let existing = workspace.verified.path().join(relative);
        fs::write(&existing, existing_bytes)?;
        drop((parents, workspace));

        let mut report = Vec::new();
        let stopped = AtomicBool::new(false);
        assert!(run(&plan, &fingerprint, &folder, &[], &stopped, &mut report).is_err());
        let report = String::from_utf8_lossy(&report);
        assert!(report.contains("SHA-256 mismatch"));
        assert!(!report.contains("Already verified"));
        assert!(!report.contains("Verified files in"));
        assert_eq!(fs::read(existing)?, existing_bytes);
        Ok(())
    }

    #[test]
    fn a_single_row_retry_keeps_verified_work_and_recovers_previous_outcomes() -> io::Result<()> {
        use md5::{Digest, Md5};

        let directory = tempfile::tempdir()?;
        let dat = directory.path().join("catalog.dat");
        let files = [
            ("first.gb", b"first"),
            ("second.gb", b"later"),
            ("pending.gb", b"third"),
        ];
        let rows = files
            .iter()
            .map(|(name, bytes)| {
                let md5 = hex::encode(Md5::digest(bytes));
                format!(r#"<rom name="{name}" size="5" md5="{md5}"/>"#)
            })
            .collect::<String>();
        fs::write(
            &dat,
            format!(r#"<datafile><game name="Fixture">{rows}</game></datafile>"#),
        )?;
        let mut plan = Plan::open_dat(&dat)?;
        let fingerprint = "f".repeat(64);
        let folder = directory.path().join("workspace");
        let workspace = Workspace::open(&folder, &fingerprint)?;
        for (rom, (name, bytes)) in plan.sets_mut()[0].roms.iter_mut().zip(files) {
            let source = ProviderLocator::InternetArchive {
                item_id: "fixture".into(),
                file_path: name.into(),
                file_size: Some(5),
                file_md5: Some(hex::encode(Md5::digest(bytes))),
            };
            transfer::cache_fixture(&source, &workspace.cache, bytes)?;
            rom.source = Some(source);
        }
        drop(workspace);
        let stopped = AtomicBool::new(false);
        for number in [1, 2] {
            run_selection(
                &plan,
                &fingerprint,
                &folder,
                RunSelection::Row {
                    number,
                    restart: None,
                },
                &[],
                &stopped,
                DownloadReporter {
                    storage_readers: None,
                    output: &mut io::sink(),
                    on_torrent_completed: None,
                    on_progress: None,
                },
            )?;
        }
        let status = workspace_status(&plan, &fingerprint, &folder)?;
        assert_eq!(
            status
                .rows
                .iter()
                .map(|row| row.outcome)
                .collect::<Vec<_>>(),
            [Outcome::Verified, Outcome::Verified, Outcome::Pending]
        );
        assert_eq!(status.rows[1].bytes_downloaded, Some(5));
        let output = folder.join("verified/000001-Fixture");
        assert_eq!(fs::read(output.join("first.gb"))?, b"first");
        assert_eq!(fs::read(output.join("second.gb"))?, b"later");
        assert!(!output.join("pending.gb").exists());
        Ok(())
    }

    #[test]
    fn resumes_staged_seven_zip_and_publishes_only_the_verified_member() -> io::Result<()> {
        use md5::Md5;
        use sha2::{Digest, Sha256};

        struct StopOnVerification<'a>(&'a AtomicBool);

        impl Write for StopOnVerification<'_> {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if bytes.starts_with(b"    Verifying 7z member ") {
                    self.0.store(true, Ordering::Relaxed);
                }
                Ok(bytes.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        const GOOD_SHA256: &str =
            "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9";
        let bytes = include_bytes!("../tests/fixtures/solid-members.7z");
        let transfer_md5 = hex::encode(Md5::digest(bytes));
        let source = || ProviderLocator::InternetArchive {
            item_id: "synthetic-fixture".into(),
            file_path: "fixture.7z".into(),
            file_size: Some(bytes.len() as u64),
            file_md5: Some(transfer_md5.clone()),
        };
        let directory = tempfile::tempdir()?;
        let dat = directory.path().join("catalog.dat");
        fs::write(
            &dat,
            format!(
                r#"<datafile><game name="Synthetic"><rom name="b-mismatch.rom" size="11" sha256="{GOOD_SHA256}"/><rom name="c-good.rom" size="11" sha256="{GOOD_SHA256}"/><rom name="extra.rom" size="11" sha256="{GOOD_SHA256}"/></game></datafile>"#,
            ),
        )?;
        let mut plan = Plan::open_dat(&dat)?;
        let roms = &mut plan.sets_mut()[0].roms;
        for rom in &mut roms[..2] {
            rom.source = Some(source());
        }
        roms[2].skipped = true;
        let estimate = batch::estimate(&plan);
        assert_eq!(estimate.selected, 2);
        assert_eq!(estimate.skipped, 1);
        assert_eq!(estimate.transfer_files, 1);
        assert_eq!(estimate.transfer_bytes, bytes.len() as u128);
        assert_eq!(estimate.output_bytes, 22);
        let fingerprint = "f".repeat(64);
        let folder = directory.path().join("workspace");
        let workspace = Workspace::open(&folder, &fingerprint)?;
        transfer::cache_fixture(&source(), &workspace.cache, bytes)?;
        drop(workspace);

        let stopped = AtomicBool::new(false);
        let interrupted = run(
            &plan,
            &fingerprint,
            &folder,
            &[],
            &stopped,
            &mut StopOnVerification(&stopped),
        )
        .expect_err("the first run was stopped before publishing");
        assert_eq!(interrupted.kind(), io::ErrorKind::Interrupted);
        let verified = folder.join("verified/000001-Synthetic");
        assert_eq!(fs::read_dir(&verified)?.count(), 0);

        stopped.store(false, Ordering::Relaxed);
        let mut report = Vec::new();
        run(&plan, &fingerprint, &folder, &[], &stopped, &mut report)
            .expect_err("the plan still contains a mismatched member");
        assert!(String::from_utf8_lossy(&report).contains("SHA-256 mismatch"));
        let good_path = verified.join("c-good.rom");
        assert_eq!(
            hex::encode(Sha256::digest(fs::read(&good_path)?)),
            GOOD_SHA256
        );
        assert_eq!(fs::read_dir(&verified)?.count(), 1);
        assert_eq!(fs::read_dir(folder.join("downloads"))?.count(), 1);
        let mut csv_reports = String::new();
        for report in fs::read_dir(&folder)? {
            let path = report?.path();
            if path.extension().is_some_and(|extension| extension == "csv") {
                csv_reports.push_str(&fs::read_to_string(path)?);
            }
        }
        assert!(csv_reports.contains("\"extra.rom\",\"11\",\"Skipped\""));
        assert!(csv_reports.contains("\"c-good.rom\",\"11\",\"Verified\""));

        fs::write(&good_path, b"existing")?;
        let mut report = Vec::new();
        run(&plan, &fingerprint, &folder, &[], &stopped, &mut report)
            .expect_err("a conflicting existing file must be preserved");
        assert!(String::from_utf8_lossy(&report).contains("Could not verify existing output"));
        assert_eq!(fs::read(good_path)?, b"existing");
        Ok(())
    }

    #[test]
    fn runs_saved_plans_for_cross_format_archive_members() -> io::Result<()> {
        use std::io::Cursor;

        use md5::Md5;
        use sha2::{Digest, Sha256};
        use zip::{ZipWriter, write::SimpleFileOptions};

        struct Case<'a> {
            source_path: &'a str,
            container: &'a [u8],
            member_name: &'a str,
            member_size: u64,
            member_sha256: String,
        }

        let inner_seven_zip = include_bytes!("../tests/fixtures/ppmd-member.7z");
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("game.7z", SimpleFileOptions::default())?;
        zip.write_all(inner_seven_zip)?;
        let zip = zip.finish()?.into_inner();

        for case in [
            Case {
                source_path: "set.zip",
                container: &zip,
                member_name: "game.7z",
                member_size: inner_seven_zip.len() as u64,
                member_sha256: hex::encode(Sha256::digest(inner_seven_zip)),
            },
            Case {
                source_path: "set.7z",
                container: include_bytes!("../tests/fixtures/zip-member.7z"),
                member_name: "game.zip",
                member_size: 129,
                member_sha256: "d80a7998717247f7aec8df37aa19f6b780ea92746dd7f24d353bdb0f65652de5"
                    .into(),
            },
        ] {
            let directory = tempfile::tempdir()?;
            let dat = directory.path().join("catalog.dat");
            fs::write(
                &dat,
                format!(
                    r#"<datafile><game name="Synthetic"><rom name="{}" size="{}" sha256="{}"/></game></datafile>"#,
                    case.member_name, case.member_size, case.member_sha256
                ),
            )?;
            let source = ProviderLocator::InternetArchive {
                item_id: "synthetic-fixture".into(),
                file_path: case.source_path.into(),
                file_size: Some(case.container.len() as u64),
                file_md5: Some(hex::encode(Md5::digest(case.container))),
            };
            let mut plan = Plan::open_dat(&dat)?;
            plan.sets_mut()[0].roms[0].source = Some(source);
            let plan_path = directory.path().join("reviewed.json");
            plan.save(&plan_path)?;
            let (plan, fingerprint) = Plan::open_with_fingerprint(&plan_path)?;
            let source = plan.sets()[0].roms[0]
                .source
                .as_ref()
                .expect("the reviewed plan retained the source");

            let folder = directory.path().join("workspace");
            let workspace = Workspace::open(&folder, &fingerprint)?;
            transfer::cache_fixture(source, &workspace.cache, case.container)?;
            drop(workspace);

            run(
                &plan,
                &fingerprint,
                &folder,
                &[],
                &AtomicBool::new(false),
                &mut io::sink(),
            )?;
            let output = folder
                .join("verified/000001-Synthetic")
                .join(case.member_name);
            assert_eq!(
                hex::encode(Sha256::digest(fs::read(output)?)),
                case.member_sha256
            );
        }
        Ok(())
    }

    #[test]
    fn manifest_queue_requires_local_scope_and_independent_dat_verification() -> io::Result<()> {
        use md5::Md5;
        use sha2::{Digest, Sha256};

        use crate::https_manifest::HttpsManifestAsset;

        let directory = tempfile::tempdir()?;
        let manifest_bytes = b"abc";
        let asset = HttpsManifestAsset {
            manifest_id: "fixtures".into(),
            asset_id: "sample".into(),
            name: "sample.gb".into(),
            size: 3,
            sha256: hex::encode(Sha256::digest(manifest_bytes)),
        };
        let scope = HttpsManifestScope {
            id: asset.manifest_id.clone(),
            path: directory.path().join("manifest.json"),
            hosts: vec!["assets.example".into()],
        };
        let manifest = serde_json::json!({
            "schema_version": 1,
            "id": scope.id,
            "files": [{
                "id": asset.asset_id,
                "name": asset.name,
                "size": asset.size,
                "sha256": asset.sha256,
                "url": "https://assets.example/sample.gb?sig=local-only",
            }],
        });
        fs::write(&scope.path, manifest.to_string())?;
        let source = ProviderLocator::HttpsManifest(asset);
        let stopped = AtomicBool::new(false);
        let dat = directory.path().join("catalog.dat");
        for (expected, should_verify) in [(b"bad", false), (manifest_bytes, true)] {
            let md5 = hex::encode(Md5::digest(expected));
            fs::write(
                &dat,
                format!(
                    r#"<datafile><game name="Fixture"><rom name="sample.gb" size="3" md5="{md5}"/></game></datafile>"#
                ),
            )?;
            let mut plan = Plan::open_dat(&dat)?;
            plan.sets_mut()[0].roms[0].source = Some(source.clone());
            plan.upgrade();
            let plan_path = directory.path().join(format!("plan-{should_verify}.json"));
            plan.save(&plan_path)?;
            let (plan, fingerprint) = Plan::open_with_fingerprint(&plan_path)?;
            let folder = directory.path().join(format!("workspace-{should_verify}"));

            let denied = run(&plan, &fingerprint, &folder, &[], &stopped, &mut io::sink())
                .expect_err("an imported plan must require a configured local scope");
            assert_eq!(denied.kind(), io::ErrorKind::PermissionDenied);
            assert!(!folder.exists());

            let workspace = Workspace::open(&folder, &fingerprint)?;
            transfer::cache_fixture(&source, &workspace.cache, manifest_bytes)?;
            drop(workspace);
            let mut output = Vec::new();
            let result = run(
                &plan,
                &fingerprint,
                &folder,
                std::slice::from_ref(&scope),
                &stopped,
                &mut output,
            );
            assert_eq!(result.is_ok(), should_verify);
            let verified = folder.join("verified/000001-Fixture/sample.gb");
            let status = workspace_status(&plan, &fingerprint, &folder)?;
            let row = &status.rows[0];
            if should_verify {
                assert_eq!(fs::read(verified)?, manifest_bytes);
                assert_eq!(row.outcome, Outcome::Verified);
            } else {
                assert!(!verified.exists());
                assert_eq!(row.outcome, Outcome::Failed);
                assert_eq!(row.failure_kind, Some(RecoveryFailure::Verification));
                assert!(String::from_utf8_lossy(&output).contains("MD5 mismatch"));
            }
            for path in fs::read_dir(folder)? {
                let path = path?.path();
                if path
                    .extension()
                    .is_some_and(|extension| matches!(extension.to_str(), Some("csv" | "jsonl")))
                {
                    let report = fs::read_to_string(path)?;
                    assert!(!report.contains("local-only"));
                    assert!(!report.contains("assets.example"));
                }
            }
        }
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn publishes_and_reuses_verified_file_beyond_the_windows_legacy_limit() -> io::Result<()> {
        use std::os::windows::ffi::OsStrExt;

        use md5::{Digest, Md5};

        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("workspace".repeat(11));
        let name = format!("{}.gb", "long-title".repeat(16));
        let destination = folder.join("verified/000001-Fixture").join(&name);
        assert!(destination.as_os_str().encode_wide().count() >= 260);

        let bytes = b"owned fixture";
        let md5 = hex::encode(Md5::digest(bytes));
        let dat = directory.path().join("catalog.dat");
        fs::write(
            &dat,
            format!(
                r#"<datafile><game name="Fixture"><rom name="{name}" size="{}" md5="{md5}"/></game></datafile>"#,
                bytes.len()
            ),
        )?;
        let source = ProviderLocator::InternetArchive {
            item_id: "fixture".into(),
            file_path: name,
            file_size: Some(bytes.len() as u64),
            file_md5: Some(md5),
        };
        let mut plan = Plan::open_dat(&dat)?;
        plan.sets_mut()[0].roms[0].source = Some(source.clone());
        let fingerprint = "f".repeat(64);
        let workspace = Workspace::open(&folder, &fingerprint)?;
        transfer::cache_fixture(&source, &workspace.cache, bytes)?;
        drop(workspace);

        let stopped = AtomicBool::new(false);
        run(&plan, &fingerprint, &folder, &[], &stopped, &mut io::sink())?;
        assert_eq!(fs::read(&destination)?, bytes);
        assert_eq!(
            workspace_status(&plan, &fingerprint, &folder)?.rows[0].outcome,
            Outcome::Verified
        );

        let written = fs::metadata(&destination)?.modified()?;
        run(&plan, &fingerprint, &folder, &[], &stopped, &mut io::sink())?;
        assert_eq!(fs::metadata(&destination)?.modified()?, written);
        assert_eq!(
            workspace_status(&plan, &fingerprint, &folder)?.rows[0].outcome,
            Outcome::AlreadyVerified
        );

        fs::write(&destination, b"existing conflicting bytes")?;
        assert!(run(&plan, &fingerprint, &folder, &[], &stopped, &mut io::sink()).is_err());
        assert_eq!(fs::read(&destination)?, b"existing conflicting bytes");
        Ok(())
    }

    #[test]
    fn handoff_checks_the_current_contents_of_a_qualified_path() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let plan = Plan::from_dat(
            br#"<datafile><game name="Fixture"><rom name="game.bin" size="3" sha1="a9993e364706816aba3e25717850c26c9cd0d89d"/></game></datafile>"#,
        )?;
        let run = RunView::new(BorrowedPlan::Single(&plan))?;
        let fingerprint = "f".repeat(64);
        let workspace = Workspace::open(&directory.path().join("workspace"), &fingerprint)?;
        let file = workspace.verified.path().join("game.bin");
        fs::write(&file, b"abc")?;
        let qualified = HashMap::from([(file.canonicalize()?, run.row(1).unwrap())]);
        let stopped = AtomicBool::new(false);
        let inspect = || {
            handoff::inspect_download(&run, &fingerprint, &workspace, &qualified, &stopped, |_| {
                Ok(())
            })
        };
        assert_eq!(inspect()?.verified_rows, 1);
        fs::write(&file, b"changed")?;
        let error = inspect().unwrap_err();
        assert!(error.to_string().contains("failed import qualification"));
        assert_eq!(fs::read(&file)?, b"changed");
        fs::remove_file(&file)?;
        assert!(
            inspect()
                .unwrap_err()
                .to_string()
                .contains("verified file is missing")
        );
        Ok(())
    }
}
