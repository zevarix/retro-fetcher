//! Frozen multi-catalog runs, separate from the editable catalog tray.

use std::collections::HashSet;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use super::source_checks::local_locator_review;
use super::{
    BatchEstimate, BatchRowId, BatchSession, DownloadReporter, DownloadSelection,
    PartialRestartReview, RowOutcome, Session, SourcePreferences, SourceReview, WorkspaceStatus,
};
use crate::download::{self, BatchVerifiedHandoff, DesktopDestination, DownloadPaths};
use crate::plan::ProviderLocator;
use crate::run_plan::{ReviewedPlan, RunView, save_batch};

/// A frozen catalog selection. Preparing or importing metadata does not create
/// a workspace; approval binds the exact saved run before transfers begin.
pub struct BatchRun {
    definition: ReviewedPlan,
    fingerprint: Option<String>,
}

/// Borrowed component metadata from one immutable reviewed run. The ordinal is
/// one-based across all catalogs; origin retains the catalog-local identity.
/// This is a presentation view, never a replacement execution plan.
#[derive(Clone, Copy)]
pub struct ReviewedRunRow<'a> {
    pub row: usize,
    pub origin: BatchRowId,
    pub catalog: Option<&'a str>,
    pub catalog_version: Option<&'a str>,
    pub set: &'a str,
    pub name: &'a str,
    pub provider: Option<&'static str>,
    pub file_path: Option<&'a str>,
    pub size: Option<u64>,
    pub transfer_size: Option<u64>,
    pub crc32: Option<&'a str>,
    pub md5: Option<&'a str>,
    pub sha1: Option<&'a str>,
    pub sha256: Option<&'a str>,
    pub outcome: RowOutcome,
    pub detail: Option<&'static str>,
    source: Option<&'a ProviderLocator>,
}

impl ReviewedRunRow<'_> {
    /// Reuse the core's current local source policy without exposing locators or
    /// asking presentation code to reproduce manifest and preference checks.
    pub fn source_review(&self, preferences: &SourcePreferences) -> Option<SourceReview> {
        self.source
            .and_then(|source| local_locator_review(source, preferences))
    }

    /// Component names can differ when multiple members use one downloaded
    /// archive. Compare the full frozen locator, never just its display path.
    pub fn shares_transfer_with(&self, other: &Self) -> bool {
        self.source.is_some() && self.source == other.source
    }

    pub fn expected_digest(&self) -> Option<(&'static str, &str)> {
        self.sha256
            .map(|digest| ("SHA-256", digest))
            .or_else(|| self.sha1.map(|digest| ("SHA-1", digest)))
            .or_else(|| self.md5.map(|digest| ("MD5", digest)))
    }
}

impl BatchSession {
    pub fn prepare_run(&self, preferences: &SourcePreferences) -> io::Result<BatchRun> {
        for catalog in self.catalogs() {
            catalog.session().check_sources_for_approval(preferences)?;
        }
        let run =
            BatchRun::from_definition(ReviewedPlan::Batch(self.snapshot()?.into_catalogs()), None)?;
        run.check_start(preferences)?;
        Ok(run)
    }
}

impl BatchRun {
    fn from_definition(definition: ReviewedPlan, fingerprint: Option<String>) -> io::Result<Self> {
        let ReviewedPlan::Batch(catalogs) = &definition else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Open a single-catalog plan through its existing workflow",
            ));
        };
        definition.as_borrowed().validate()?;
        for catalog in catalogs {
            if let Some(region) = &catalog.region {
                super::regions::validate_frozen_region(&catalog.plan, region)?;
            }
        }
        Ok(Self {
            definition,
            fingerprint,
        })
    }

    /// Read exact portable bytes. A destination still needs explicit approval.
    pub fn open_plan(path: &Path) -> io::Result<Self> {
        let (definition, fingerprint) = ReviewedPlan::open_with_fingerprint(path)?;
        Self::from_definition(definition, Some(fingerprint))
    }

    pub fn open_workspace(destination: &Path) -> io::Result<(Self, PathBuf)> {
        let layout = DesktopDestination::open(destination)?;
        let saved = download::open_workspace_run(&layout.workspace)?;
        Ok((
            Self::from_definition(saved.plan, Some(saved.fingerprint))?,
            saved.path,
        ))
    }

    /// Open the exact run selected from the destination's saved-run summaries.
    pub fn open_workspace_run(destination: &Path, run_id: &str) -> io::Result<(Self, PathBuf)> {
        let layout = DesktopDestination::open_run(destination, run_id)?;
        let saved = download::open_workspace_run(&layout.workspace)?;
        Ok((
            Self::from_definition(saved.plan, Some(saved.fingerprint))?,
            saved.path,
        ))
    }

    /// Count eligible rows that this frozen approval never assigned a source.
    /// Failed or stopped selected transfers belong to this run's Retry flow.
    pub fn remaining_source_count(&self) -> io::Result<usize> {
        Ok(self
            .view()?
            .rows()
            .filter(|row| {
                !row.rom.skipped
                    && row.rom.source.is_none()
                    && row.plan.kind().review_reason(row.rom).is_none()
                    && download::portable_relative_path(&row.rom.name).is_some()
            })
            .count())
    }

    /// Prepare new source discovery without changing this run or its workspace.
    ///
    /// The full catalog order, row identities and region scope survive. Previously
    /// selected rows are excluded from the new draft regardless of their recorded
    /// outcome: this does not claim those files still exist. The new sources need
    /// a separate reviewed run; old transfer failures still use Retry. Disjoint
    /// new outputs may share the original destination.
    pub fn remaining_sources_draft(&self) -> io::Result<BatchSession> {
        if self.remaining_source_count()? == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "This run has no eligible rows waiting for a source. Retry its unfinished selected transfers instead.",
            ));
        }
        let ReviewedPlan::Batch(catalogs) = &self.definition else {
            return Err(io::Error::other(
                "A batch is required for source continuation",
            ));
        };
        let mut remaining = catalogs.clone();
        for catalog in &mut remaining {
            for rom in catalog
                .plan
                .sets_mut()
                .iter_mut()
                .flat_map(|set| &mut set.roms)
            {
                if rom.source.is_some() {
                    rom.skipped = true;
                    rom.source = None;
                    rom.evidence = None;
                }
            }
            // Every old selected target is now excluded. The new source-less rows
            // have no approved torrent identity or boundary coverage to inherit.
            catalog.plan.clear_torrent_piece_review();
            catalog.plan.upgrade();
        }
        BatchSession::from_definition(ReviewedPlan::Batch(remaining), None)
    }

    /// Retain new source choices made in the matching draft before continuing.
    /// Changes to the original reviewed scope must be handled separately.
    pub fn remaining_sources_draft_from(&self, draft: &BatchSession) -> io::Result<BatchSession> {
        if self.remaining_source_count()? == 0 {
            return self.remaining_sources_draft();
        }
        let ReviewedPlan::Batch(original) = &self.definition else {
            return Err(io::Error::other(
                "A batch is required for source continuation",
            ));
        };
        if original.len() != draft.catalogs().len() {
            return Err(continuation_changed());
        }
        let mut result = BatchSession::new();
        for (frozen, current) in original.iter().zip(draft.catalogs()) {
            let session = current.session();
            if frozen.region.as_deref() != session.region().map(super::Region::label) {
                return Err(continuation_changed());
            }
            let mut expected = frozen.plan.clone();
            let mut observed = session.effective_plan().clone();
            expected.clear_torrent_piece_review();
            observed.clear_torrent_piece_review();
            let mut excluded = HashSet::new();
            for (index, (prior, candidate)) in expected
                .sets_mut()
                .iter_mut()
                .flat_map(|set| &mut set.roms)
                .zip(observed.sets_mut().iter_mut().flat_map(|set| &mut set.roms))
                .enumerate()
            {
                if prior.source.is_some() {
                    excluded.insert(index);
                } else if !prior.skipped
                    && prior.review_reason().is_none()
                    && download::portable_relative_path(&prior.name).is_some()
                {
                    // Only the newly chosen locator/evidence and a narrower skip
                    // choice may differ; DAT identity, hashes and rows must match.
                    candidate.source = None;
                    candidate.evidence = prior.evidence;
                    candidate.skipped = prior.skipped;
                }
            }
            expected.upgrade();
            observed.upgrade();
            if expected != observed {
                return Err(continuation_changed());
            }
            let mut continued = session.worker_copy();
            continued.fingerprint = None;
            continued.exclude_rows(&excluded)?;
            result.add_session(continued)?;
        }
        result.snapshot()?;
        Ok(result)
    }

    pub fn catalog_count(&self) -> usize {
        match &self.definition {
            ReviewedPlan::Batch(catalogs) => catalogs.len(),
            ReviewedPlan::Single(_) => 0,
        }
    }

    pub fn saved_plan_sha256(&self) -> Option<&str> {
        self.fingerprint.as_deref()
    }

    /// Read the complete frozen run once, including skipped and unresolved
    /// components. No current editor selection or region filter is applied.
    pub fn reviewed_rows(&self) -> io::Result<Vec<ReviewedRunRow<'_>>> {
        let view = self.view()?;
        Ok(view
            .rows()
            .map(|row| {
                let rom = row.rom;
                let (outcome, detail) = match row.plan.kind().review_reason(rom) {
                    _ if rom.skipped => (RowOutcome::Skipped, Some("Skipped by review")),
                    Some(reason) => (RowOutcome::NeedsReview, Some(reason)),
                    None if rom.source.is_none() => {
                        (RowOutcome::Unresolved, Some("Choose a source for this ROM"))
                    }
                    None => (RowOutcome::Pending, None),
                };
                let source = rom.source.as_ref();
                let header = &row.plan.catalog().header;
                ReviewedRunRow {
                    row: row.ordinal,
                    origin: row.origin,
                    catalog: header.name.as_deref(),
                    catalog_version: header.version.as_deref(),
                    set: &row.set.name,
                    name: &rom.name,
                    provider: source.map(ProviderLocator::provider_name),
                    file_path: source.map(ProviderLocator::file_path),
                    size: rom.size,
                    transfer_size: source.and_then(ProviderLocator::file_size),
                    crc32: rom.hashes.crc32.as_deref(),
                    md5: rom.hashes.md5.as_deref(),
                    sha1: rom.hashes.sha1.as_deref(),
                    sha256: rom.hashes.sha256.as_deref(),
                    outcome,
                    detail,
                    source,
                }
            })
            .collect())
    }

    pub fn estimate(&self) -> io::Result<BatchEstimate> {
        Ok(crate::batch::estimate_run(&self.view()?))
    }

    /// Compare the complete ordered transfer definition with the current draft.
    /// Catalog selection and worker revisions are presentation/operation state;
    /// they do not change the approved catalog identities, rows, or sources.
    /// Call this on a worker after returning any checked-out catalog edits.
    pub fn matches_draft(&self, draft: &BatchSession) -> bool {
        let ReviewedPlan::Batch(reviewed) = &self.definition else {
            return false;
        };
        reviewed.len() == draft.catalogs().len()
            && reviewed
                .iter()
                .zip(draft.catalogs())
                .all(|(frozen, catalog)| {
                    let session = catalog.session();
                    // Plan equality includes the original catalog identity and all
                    // expected bytes, locators, skips, and torrent companions.
                    frozen.plan == *session.effective_plan()
                        && frozen.region.as_deref() == session.region().map(super::Region::label)
                })
    }

    /// Check that the displayed draft still represents this reviewed run and
    /// that its latest source checks and local preferences permit starting it.
    /// A failed source check can block an unchanged definition without erasing
    /// its review. Neither this check nor changing the visible catalog binds a
    /// workspace or creates files.
    pub fn check_draft(
        &self,
        draft: &BatchSession,
        preferences: &SourcePreferences,
    ) -> io::Result<()> {
        if !self.matches_draft(draft) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "The batch changed after review. Review the updated catalog selection before downloading.",
            ));
        }
        for catalog in draft.catalogs() {
            catalog.session().check_sources_for_approval(preferences)?;
        }
        self.check_start(preferences)
    }

    /// Inspect a proposed download folder without creating or approving it.
    /// The actual Start operation repeats these checks before binding the run;
    /// a successful preview does not reserve a mutable filesystem path.
    pub fn check_download_destination(
        &self,
        destination: &Path,
        preferences: &SourcePreferences,
    ) -> io::Result<()> {
        self.check_download_destination_with_stop(destination, preferences, &AtomicBool::new(false))
    }

    pub fn check_download_destination_with_stop(
        &self,
        destination: &Path,
        preferences: &SourcePreferences,
        stopped: &AtomicBool,
    ) -> io::Result<()> {
        self.check_start(preferences)?;
        download::check_download_destination_with_stop(
            destination,
            self.definition.as_borrowed(),
            self.fingerprint.as_deref(),
            stopped,
        )
    }

    pub fn export_plan(&self, path: &Path) -> io::Result<()> {
        let ReviewedPlan::Batch(catalogs) = &self.definition else {
            return Err(io::Error::other("The run is not a catalog batch"));
        };
        save_batch(
            catalogs
                .iter()
                .map(|catalog| (&catalog.plan, catalog.region.as_deref())),
            path,
        )
    }

    pub fn approve_workspace(
        &mut self,
        workspace: &Path,
        preferences: &SourcePreferences,
    ) -> io::Result<PathBuf> {
        self.check_start(preferences)?;
        self.bind_workspace(workspace)
    }

    pub fn approve_download_destination(
        &mut self,
        destination: &Path,
        preferences: &SourcePreferences,
    ) -> io::Result<(PathBuf, PathBuf)> {
        self.approve_download_destination_with_stop(
            destination,
            preferences,
            &AtomicBool::new(false),
        )
    }

    pub fn approve_download_destination_with_stop(
        &mut self,
        destination: &Path,
        preferences: &SourcePreferences,
        stopped: &AtomicBool,
    ) -> io::Result<(PathBuf, PathBuf)> {
        // Preflight publication before preparing any visible folder or workspace.
        self.check_start(preferences)?;
        let layout = DesktopDestination::prepare_for_plan_with_stop(
            destination,
            self.definition.as_borrowed(),
            self.fingerprint.as_deref(),
            stopped,
        )?;
        crate::verification::check_stopped(stopped)?;
        let saved = self.bind_workspace(&layout.workspace)?;
        Ok((layout.workspace, saved))
    }

    fn bind_workspace(&mut self, workspace: &Path) -> io::Result<PathBuf> {
        let saved = download::approve_workspace_run(
            workspace,
            self.definition.as_borrowed(),
            self.fingerprint.as_deref(),
        )?
        .ok_or_else(|| {
            io::Error::other("A batch workspace requires its reviewed run definition")
        })?;
        // Keep identity bound to the bytes actually retained by the workspace.
        let restored = Self::from_definition(saved.plan, Some(saved.fingerprint))?;
        *self = restored;
        Ok(saved.path)
    }

    pub fn approved_workspace_plan_path(&self, destination: &Path) -> io::Result<PathBuf> {
        let layout = self.bound_workspace(destination)?;
        download::workspace_plan_path(&layout.workspace, self.reviewed_fingerprint()?)?
            .ok_or_else(|| io::Error::other("The batch workspace has no reviewed run definition"))
    }

    pub(super) fn bound_workspace(&self, destination: &Path) -> io::Result<DesktopDestination> {
        let layout = DesktopDestination::open_for_plan(
            destination,
            self.definition.as_borrowed(),
            self.fingerprint.as_deref(),
        )
        .map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                io::Error::new(
                    error.kind(),
                    format!("This workspace is not approved for the exact reviewed batch. {error}"),
                )
            } else {
                error
            }
        })?;
        if layout.approved_fingerprint.as_deref() != Some(self.reviewed_fingerprint()?) {
            return Err(io::Error::other(
                "This workspace is not approved for the exact reviewed batch",
            ));
        }
        Ok(layout)
    }

    fn check_sources(&self, preferences: &SourcePreferences) -> io::Result<()> {
        for row in self.view()?.rows() {
            if let Some(source) = &row.rom.source
                && let Some(review) = local_locator_review(source, preferences)
            {
                return Err(io::Error::other(review.reason()));
            }
        }
        Ok(())
    }

    fn check_start(&self, preferences: &SourcePreferences) -> io::Result<()> {
        let view = self.view()?;
        if !view.rows().any(|row| {
            !row.rom.skipped
                && row.rom.source.is_some()
                && row.plan.kind().review_reason(row.rom).is_none()
                && download::portable_relative_path(&row.rom.name).is_some()
        }) {
            return Err(io::Error::other(
                "Choose at least one file with a reviewed source before downloading",
            ));
        }
        self.check_sources(preferences)?;
        download::validate_publication(&view)
    }

    pub fn download(
        &self,
        destination: &Path,
        preferences: &SourcePreferences,
        stopped: &AtomicBool,
        output: &mut impl Write,
    ) -> io::Result<()> {
        self.download_observed(
            destination,
            preferences,
            DownloadSelection::All,
            stopped,
            DownloadReporter {
                storage_readers: None,
                output,
                on_torrent_completed: None,
                on_progress: None,
            },
        )
    }

    pub fn download_observed(
        &self,
        destination: &Path,
        preferences: &SourcePreferences,
        selection: DownloadSelection,
        stopped: &AtomicBool,
        reporter: DownloadReporter<'_, impl Write>,
    ) -> io::Result<()> {
        let layout = self.bound_workspace(destination)?;
        self.run_observed(
            DownloadPaths {
                workspace: &layout.workspace,
                output: layout.output.as_deref(),
            },
            preferences,
            selection,
            stopped,
            reporter,
        )
    }

    /// Read the local choice for this exact saved batch. Absence is a legacy
    /// or unstarted workspace, not permission to share.
    pub fn saved_sharing_choice(
        &self,
        destination: &Path,
    ) -> io::Result<Option<download::BatchSharingChoice>> {
        let layout = self.bound_workspace(destination)?;
        download::read_batch_sharing_choice(&layout.workspace, self.reviewed_fingerprint()?)
    }

    /// Start a desktop batch with the effective choice represented by the
    /// completion observer. The executor records it before any transfer.
    pub fn start_desktop_observed(
        &self,
        destination: &Path,
        preferences: &SourcePreferences,
        stopped: &AtomicBool,
        reporter: DownloadReporter<'_, impl Write>,
    ) -> io::Result<()> {
        self.check_sources(preferences)?;
        let layout = self.bound_workspace(destination)?;
        download::run_selection_view_at(
            &self.view()?,
            self.reviewed_fingerprint()?,
            DownloadPaths {
                workspace: &layout.workspace,
                output: layout.output.as_deref(),
            },
            download::RunSelection::DesktopBatchStart,
            preferences.https_manifests(),
            stopped,
            reporter,
        )
    }

    /// Capture the current saved choice and exactly the unfinished rows to be
    /// shown in the desktop retry confirmation. This is read-only.
    pub fn review_desktop_retry(
        &self,
        destination: &Path,
        preferences: &SourcePreferences,
        rows: Vec<usize>,
    ) -> io::Result<download::BatchRetryReview> {
        let view = self.view()?;
        check_retry_rows(&view, &rows, preferences)?;
        let layout = self.bound_workspace(destination)?;
        download::review_batch_retry(
            &view,
            self.reviewed_fingerprint()?,
            DownloadPaths {
                workspace: &layout.workspace,
                output: layout.output.as_deref(),
            },
            rows,
            preferences,
        )
    }

    /// Execute only the captured review. The workspace lock protects the
    /// choice and row recheck through the actual transfer attempt.
    pub fn retry_desktop_observed(
        &self,
        destination: &Path,
        preferences: &SourcePreferences,
        review: download::BatchRetryReview,
        stopped: &AtomicBool,
        reporter: DownloadReporter<'_, impl Write>,
    ) -> io::Result<()> {
        if review.preferences() != preferences
            || (review.choice() == download::BatchSharingChoice::ShareVerified
                && !preferences.is_enabled(crate::sources::SourceId::BitTorrentMagnet))
        {
            return Err(io::Error::other(
                "Source settings or sharing availability changed. Review recovery again.",
            ));
        }
        let view = self.view()?;
        check_retry_rows(&view, review.rows(), preferences)?;
        let layout = self.bound_workspace(destination)?;
        download::run_selection_view_at(
            &view,
            self.reviewed_fingerprint()?,
            DownloadPaths {
                workspace: &layout.workspace,
                output: layout.output.as_deref(),
            },
            download::RunSelection::DesktopBatchRetry(Box::new(review)),
            preferences.https_manifests(),
            stopped,
            reporter,
        )
    }

    fn run_observed(
        &self,
        paths: DownloadPaths<'_>,
        preferences: &SourcePreferences,
        selection: DownloadSelection,
        stopped: &AtomicBool,
        reporter: DownloadReporter<'_, impl Write>,
    ) -> io::Result<()> {
        let fingerprint = self.reviewed_fingerprint()?;
        let view = self.view()?;
        let selection = match selection {
            DownloadSelection::All => {
                self.check_sources(preferences)?;
                download::RunSelection::All
            }
            DownloadSelection::RetryRow(number) => {
                self.check_retry_source(number, preferences)?;
                download::RunSelection::Row {
                    number,
                    restart: None,
                }
            }
            DownloadSelection::RetryRows(numbers) => {
                check_retry_rows(&view, &numbers, preferences)?;
                download::RunSelection::Rows(numbers)
            }
            DownloadSelection::RestartPartial(review) => {
                self.check_retry_source(review.row, preferences)?;
                download::RunSelection::Row {
                    number: review.row,
                    restart: Some(review),
                }
            }
        };
        download::run_selection_view_at(
            &view,
            fingerprint,
            paths,
            selection,
            preferences.https_manifests(),
            stopped,
            reporter,
        )
    }

    fn check_retry_source(&self, row: usize, preferences: &SourcePreferences) -> io::Result<()> {
        if let Some(review) = local_locator_review(self.reviewed_source(row)?, preferences) {
            return Err(io::Error::other(review.reason()));
        }
        Ok(())
    }

    fn reviewed_source(&self, ordinal: usize) -> io::Result<&ProviderLocator> {
        let row = self.view()?.row(ordinal).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Choose a row in the reviewed batch",
            )
        })?;
        if let Some(reason) = row.plan.kind().review_reason(row.rom) {
            return Err(io::Error::other(reason));
        }
        row.rom
            .source
            .as_ref()
            .ok_or_else(|| io::Error::other("Choose and approve a source for this row"))
    }

    pub fn review_partial_restart(
        &self,
        destination: &Path,
        row: usize,
    ) -> io::Result<PartialRestartReview> {
        download::review_partial_restart(
            &self.bound_workspace(destination)?.workspace,
            self.reviewed_fingerprint()?,
            row,
            self.reviewed_source(row)?,
        )
    }

    pub fn retry_row(
        &self,
        destination: &Path,
        preferences: &SourcePreferences,
        row: usize,
        restart_partial: bool,
        stopped: &AtomicBool,
        output: &mut impl Write,
    ) -> io::Result<()> {
        let selection = if restart_partial {
            DownloadSelection::RestartPartial(Box::new(
                self.review_partial_restart(destination, row)?,
            ))
        } else {
            DownloadSelection::RetryRow(row)
        };
        self.download_observed(
            destination,
            preferences,
            selection,
            stopped,
            DownloadReporter {
                storage_readers: None,
                output,
                on_torrent_completed: None,
                on_progress: None,
            },
        )
    }

    pub fn workspace_status(&self, destination: &Path) -> io::Result<WorkspaceStatus> {
        let layout = self.bound_workspace(destination)?;
        download::workspace_status_view_at(
            &self.view()?,
            self.reviewed_fingerprint()?,
            DownloadPaths {
                workspace: &layout.workspace,
                output: layout.output.as_deref(),
            },
        )
    }

    pub fn export_workspace_csv(&self, destination: &Path, path: &Path) -> io::Result<()> {
        crate::batch::export_run_workspace_csv(
            &self.view()?,
            self.workspace_status(destination)?,
            path,
        )
    }

    pub fn verified_handoff(&self, destination: &Path) -> io::Result<BatchVerifiedHandoff> {
        download::verified_batch_handoff(
            &self.view()?,
            self.reviewed_fingerprint()?,
            &self.bound_workspace(destination)?.workspace,
            |_| Ok(()),
        )
    }

    /// Check the current output against this exact reviewed batch. A successful
    /// empty result retains the catalog counts but is not ready for import.
    /// Progress names each file before verification; it is not completion proof.
    /// Stopping returns `Interrupted` without a partially qualified result.
    pub fn verified_handoff_observed(
        &self,
        destination: &Path,
        stopped: &AtomicBool,
        progress: impl FnMut(&Path) -> io::Result<()>,
    ) -> io::Result<BatchVerifiedHandoff> {
        crate::verification::check_stopped(stopped)?;
        download::verified_batch_handoff_observed(
            &self.view()?,
            self.reviewed_fingerprint()?,
            &self.bound_workspace(destination)?.workspace,
            stopped,
            progress,
        )
    }

    /// Inspect current output with measured local-byte and completed-file
    /// progress. Progress is not qualification; only a successful final result
    /// can supply a folder, and a later Copy/Open must inspect current files again.
    pub fn verified_handoff_with_progress(
        &self,
        destination: &Path,
        stopped: &AtomicBool,
        progress: impl FnMut(&download::HandoffProgress) -> io::Result<()>,
    ) -> io::Result<BatchVerifiedHandoff> {
        crate::verification::check_stopped(stopped)?;
        download::verified_batch_handoff_with_progress(
            &self.view()?,
            self.reviewed_fingerprint()?,
            &self.bound_workspace(destination)?.workspace,
            stopped,
            progress,
        )
    }

    /// Save a portable return for the exact original request and approved workspace.
    pub fn save_collection_return(
        &self,
        destination: &Path,
        original_request: &Path,
        output_parent: &Path,
        stopped: &AtomicBool,
        progress: impl FnMut(&download::HandoffProgress) -> io::Result<()>,
    ) -> io::Result<download::CollectionReturnOutput> {
        crate::verification::check_stopped(stopped)?;
        download::save_collection_return(
            &self.view()?,
            self.reviewed_fingerprint()?,
            &self.bound_workspace(destination)?.workspace,
            original_request,
            output_parent,
            stopped,
            progress,
        )
    }

    /// Inspect selected one-based failure rows without retrying or publishing.
    pub fn inspect_archives(
        &self,
        destination: &Path,
        rows: &[usize],
        stopped: &AtomicBool,
        progress: impl FnMut(usize),
    ) -> io::Result<Vec<super::ArchiveInspection>> {
        let layout = self.bound_workspace(destination)?;
        download::inspect_archives(
            &self.view()?,
            &layout.workspace,
            self.reviewed_fingerprint()?,
            rows,
            stopped,
            progress,
        )
    }

    /// Prepare exact source-to-catalog mappings and destination paths without
    /// creating anything. Approval applies only to the resulting frozen review.
    pub fn review_archive_copies(
        &self,
        destination: &Path,
        parent: &Path,
        choices: &[super::ArchiveCopyChoice],
        stopped: &AtomicBool,
        progress: impl FnMut(usize),
    ) -> io::Result<super::ArchiveCopyReview> {
        download::copies::review(
            &self.view()?,
            &self.bound_workspace(destination)?,
            self.reviewed_fingerprint()?,
            parent,
            choices,
            stopped,
            progress,
        )
    }

    /// Revalidate and create separate copies without modifying the saved run.
    /// The result rechecks all recovery sets for this run in the chosen parent.
    pub fn create_archive_copies(
        &self,
        destination: &Path,
        review: &super::ArchiveCopyReview,
        stopped: &AtomicBool,
        progress: impl FnMut(usize),
    ) -> io::Result<super::ArchiveCopyReport> {
        download::copies::create(
            &self.view()?,
            &self.bound_workspace(destination)?,
            self.reviewed_fingerprint()?,
            review,
            stopped,
            progress,
        )
    }

    /// Check recovered files against the saved batch, independent of Handoff.
    pub fn recheck_archive_copies(
        &self,
        destination: &Path,
        parent: &Path,
        stopped: &AtomicBool,
        progress: impl FnMut(usize),
    ) -> io::Result<super::ArchiveCopyReport> {
        download::copies::recheck(
            &self.view()?,
            &self.bound_workspace(destination)?,
            self.reviewed_fingerprint()?,
            parent,
            stopped,
            progress,
        )
    }

    pub(crate) fn view(&self) -> io::Result<RunView<'_>> {
        RunView::new(self.definition.as_borrowed())
    }

    pub(crate) fn reviewed_fingerprint(&self) -> io::Result<&str> {
        self.fingerprint.as_deref().ok_or_else(|| {
            io::Error::other("Approve the batch destination before using a download workspace")
        })
    }
}

/// Internal reader for callers that accept either saved representation.
pub(crate) enum SavedRun {
    Single(Box<Session>),
    Batch(Box<BatchRun>),
}

impl SavedRun {
    pub(crate) fn open_plan(path: &Path) -> io::Result<Self> {
        let (definition, fingerprint) = ReviewedPlan::open_with_fingerprint(path)?;
        match definition {
            ReviewedPlan::Single(plan) => Ok(Self::Single(Box::new(Session::new(
                plan,
                Some(fingerprint),
            )))),
            batch => Ok(Self::Batch(Box::new(BatchRun::from_definition(
                batch,
                Some(fingerprint),
            )?))),
        }
    }

    /// Read-only reconciliation of portable metadata with its frozen workspace.
    /// Equivalent formatting may differ; component/source/scope edits may not.
    pub(crate) fn open_for_workspace(path: &Path, workspace: &Path) -> io::Result<Self> {
        Self::open_plan(path)?.reconcile_workspace(workspace)
    }

    /// Reconcile the already-read, approved input without rereading its path.
    pub(crate) fn reconcile_workspace(self, workspace: &Path) -> io::Result<Self> {
        match self {
            Self::Single(session) => {
                let layout = direct_cli_layout(session.bound_destination(workspace)?, workspace);
                if layout.output.is_none() {
                    return Ok(Self::Single(session));
                }
                let saved = download::open_workspace_plan(&layout.workspace)?;
                if session.effective_plan() != &saved.plan {
                    return Err(io::Error::other(
                        "This workspace belongs to a different reviewed plan",
                    ));
                }
                Ok(Self::Single(Box::new(Session::new(
                    saved.plan,
                    Some(saved.fingerprint),
                ))))
            }
            Self::Batch(requested) => {
                let layout = DesktopDestination::open_for_plan(
                    workspace,
                    requested.definition.as_borrowed(),
                    requested.fingerprint.as_deref(),
                )?;
                let saved = download::open_workspace_run(&layout.workspace)?;
                let saved = BatchRun::from_definition(saved.plan, Some(saved.fingerprint))?;
                if requested.definition != saved.definition {
                    return Err(io::Error::other(
                        "This workspace belongs to a different reviewed batch",
                    ));
                }
                Ok(Self::Batch(Box::new(saved)))
            }
        }
    }

    pub(crate) fn plan_fingerprint(&self) -> Option<&str> {
        match self {
            Self::Single(session) => session.plan_fingerprint(),
            Self::Batch(run) => run.saved_plan_sha256(),
        }
    }

    pub(crate) fn reviewed_fingerprint(&self) -> io::Result<&str> {
        match self {
            Self::Single(session) => session.reviewed_fingerprint(),
            Self::Batch(run) => run.reviewed_fingerprint(),
        }
    }

    pub(crate) fn view(&self) -> io::Result<RunView<'_>> {
        match self {
            Self::Single(session) => RunView::new(crate::run_plan::BorrowedPlan::Single(
                session.effective_plan(),
            )),
            Self::Batch(run) => run.view(),
        }
    }

    #[cfg(test)]
    pub(crate) fn approve_batch_workspace(
        &mut self,
        workspace: &Path,
        preferences: &SourcePreferences,
    ) -> io::Result<Option<PathBuf>> {
        self.approve_batch_workspace_with_stop(workspace, preferences, &AtomicBool::new(false))
    }

    pub(crate) fn approve_batch_workspace_with_stop(
        &mut self,
        workspace: &Path,
        preferences: &SourcePreferences,
        stopped: &AtomicBool,
    ) -> io::Result<Option<PathBuf>> {
        crate::verification::check_stopped(stopped)?;
        let shared = if DesktopDestination::uses_shared_output(workspace)? {
            let definition = match &*self {
                Self::Single(session) => {
                    crate::run_plan::BorrowedPlan::Single(session.effective_plan())
                }
                Self::Batch(run) => run.definition.as_borrowed(),
            };
            match DesktopDestination::open_for_plan(workspace, definition, self.plan_fingerprint())
            {
                Ok(layout) => direct_cli_layout(layout, workspace).output.is_some(),
                Err(error) if error.kind() == io::ErrorKind::NotFound => true,
                Err(error) => return Err(error),
            }
        } else {
            false
        };
        match self {
            Self::Single(session) if shared => session
                .approve_download_destination_with_stop(workspace, preferences, stopped)
                .map(|(_, saved)| saved),
            Self::Single(_) => Ok(None),
            Self::Batch(run) if shared => run
                .approve_download_destination_with_stop(workspace, preferences, stopped)
                .map(|(_, saved)| Some(saved)),
            Self::Batch(run) => run.approve_workspace(workspace, preferences).map(Some),
        }
    }

    pub(crate) fn workspace(&self, destination: &Path) -> io::Result<DesktopDestination> {
        let layout = match self {
            Self::Single(session) => session.bound_destination(destination),
            Self::Batch(run) => run.bound_workspace(destination),
        }?;
        Ok(direct_cli_layout(layout, destination))
    }

    pub(crate) fn download(
        &self,
        workspace: &Path,
        preferences: &SourcePreferences,
        stopped: &AtomicBool,
        output: &mut impl Write,
    ) -> io::Result<()> {
        let layout = self.workspace(workspace)?;
        self.download_at(layout, preferences, DownloadSelection::All, stopped, output)
    }

    pub(crate) fn retry_row(
        &self,
        workspace: &Path,
        preferences: &SourcePreferences,
        row: usize,
        restart_partial: bool,
        stopped: &AtomicBool,
        output: &mut impl Write,
    ) -> io::Result<()> {
        let layout = self.workspace(workspace)?;
        let selection = if restart_partial {
            let source = match self {
                Self::Single(session) => session.reviewed_source(row)?,
                Self::Batch(run) => run.reviewed_source(row)?,
            };
            DownloadSelection::RestartPartial(Box::new(download::review_partial_restart(
                &layout.workspace,
                self.reviewed_fingerprint()?,
                row,
                source,
            )?))
        } else {
            DownloadSelection::RetryRow(row)
        };
        self.download_at(layout, preferences, selection, stopped, output)
    }

    fn download_at(
        &self,
        layout: DesktopDestination,
        preferences: &SourcePreferences,
        selection: DownloadSelection,
        stopped: &AtomicBool,
        output: &mut impl Write,
    ) -> io::Result<()> {
        let paths = DownloadPaths {
            workspace: &layout.workspace,
            output: layout.output.as_deref(),
        };
        let reporter = DownloadReporter {
            storage_readers: None,
            output,
            on_torrent_completed: None,
            on_progress: None,
        };
        match self {
            Self::Single(session) => {
                session.run_observed(paths, preferences, selection, stopped, reporter)
            }
            Self::Batch(run) => run.run_observed(paths, preferences, selection, stopped, reporter),
        }
    }

    pub(crate) fn workspace_status(&self, workspace: &Path) -> io::Result<WorkspaceStatus> {
        let layout = self.workspace(workspace)?;
        download::workspace_status_view_at(
            &self.view()?,
            self.reviewed_fingerprint()?,
            DownloadPaths {
                workspace: &layout.workspace,
                output: layout.output.as_deref(),
            },
        )
    }

    pub(crate) fn export_workspace_csv(&self, workspace: &Path, path: &Path) -> io::Result<()> {
        let status = self.workspace_status(workspace)?;
        match self {
            Self::Single(session) => {
                crate::batch::export_workspace_csv(session.effective_plan(), status, path)
            }
            Self::Batch(run) => crate::batch::export_run_workspace_csv(&run.view()?, status, path),
        }
    }
}

/// An explicitly supplied private CLI workspace does not grant publication
/// into its parent, even when its ordinary name is `.retro-fetcher`. A visible
/// shared destination is distinct from the nested workspace and keeps output.
fn direct_cli_layout(mut layout: DesktopDestination, destination: &Path) -> DesktopDestination {
    let requested: PathBuf = destination.components().collect();
    if layout.workspace == requested {
        layout.output = None;
    }
    layout
}

fn continuation_changed() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "The draft no longer matches the original catalog scope. Save it separately before preparing remaining sources.",
    )
}

pub(super) fn check_retry_rows(
    view: &RunView<'_>,
    numbers: &[usize],
    preferences: &SourcePreferences,
) -> io::Result<()> {
    if numbers.is_empty() || numbers.iter().any(|&row| row == 0 || row > view.len()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose rows in the reviewed run",
        ));
    }
    // One validated view and one pass, not a full plan validation/linear lookup
    // for every component in a large failed/remaining selection.
    let selected: HashSet<_> = numbers.iter().copied().collect();
    for row in view.rows().filter(|row| selected.contains(&row.ordinal)) {
        if let Some(reason) = row.plan.kind().review_reason(row.rom) {
            return Err(io::Error::other(reason));
        }
        let source = row
            .rom
            .source
            .as_ref()
            .ok_or_else(|| io::Error::other("Choose and approve a source for this row"))?;
        if let Some(review) = local_locator_review(source, preferences) {
            return Err(io::Error::other(review.reason()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod reviewed_row_tests {
    use super::*;
    use crate::plan::Plan;
    use crate::run_plan::BatchPlan;
    use crate::sources::SourceId;

    #[test]
    fn frozen_rows_keep_all_components_and_catalog_identity() -> io::Result<()> {
        let mut catalogs = Vec::new();
        for version in ["one", "two"] {
            let xml = format!(
                r#"<datafile><header><name>Same label</name><version>{version}</version></header>
                <game name="Title"><rom name="shared.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/>
                <rom name="excluded.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/>
                <rom name="missing.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/></game></datafile>"#
            );
            let mut plan = Plan::from_dat(xml.as_bytes())?;
            plan.sets_mut()[0].roms[0].source = Some(ProviderLocator::InternetArchive {
                item_id: "owned-fixture".into(),
                file_path: "shared.bin".into(),
                file_size: Some(3),
                file_md5: Some("900150983cd24fb0d6963f7d28e17f72".into()),
            });
            plan.sets_mut()[0].roms[1].skipped = true;
            plan.upgrade();
            catalogs.push(BatchPlan { plan, region: None });
        }
        let run = BatchRun::from_definition(ReviewedPlan::Batch(catalogs), None)?;
        let rows = run.reviewed_rows()?;
        assert_eq!(rows.len(), 6);
        assert_eq!(
            rows.iter().map(|row| row.row).collect::<Vec<_>>(),
            [1, 2, 3, 4, 5, 6]
        );
        assert_eq!(rows[0].name, rows[3].name);
        assert_ne!(rows[0].origin.catalog, rows[3].origin.catalog);
        assert_eq!(rows[0].origin.row, rows[3].origin.row);
        assert_eq!(rows[1].outcome, RowOutcome::Skipped);
        assert_eq!(rows[2].outcome, RowOutcome::Unresolved);
        assert_eq!(rows[5].outcome, RowOutcome::Unresolved);
        assert_eq!(
            rows[0].expected_digest(),
            Some(("MD5", "900150983cd24fb0d6963f7d28e17f72"))
        );
        let disabled = SourcePreferences::with_enabled_sources(&[]);
        assert!(rows[0].source_review(&disabled).is_some());
        let enabled = SourcePreferences::with_enabled_sources(&[SourceId::InternetArchiveItems]);
        assert!(rows[0].source_review(&enabled).is_none());
        let view = run.view()?;
        assert!(check_retry_rows(&view, &[], &enabled).is_err());
        assert!(check_retry_rows(&view, &[0], &enabled).is_err());
        assert!(check_retry_rows(&view, &[7], &enabled).is_err());
        assert!(check_retry_rows(&view, &[3], &enabled).is_err());
        check_retry_rows(&view, &[4, 1, 4], &enabled)?;
        Ok(())
    }
}
