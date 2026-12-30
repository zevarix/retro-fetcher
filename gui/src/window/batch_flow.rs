//! Run one frozen batch independently of the currently inspected catalog.

use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::*;
use retro_fetcher::application::{
    BatchRun, BatchSession, BatchSharingChoice, BatchVerifiedHandoff, CompletedTorrent,
    DesktopSharing, DesktopSharingSettings, DownloadProgress, DownloadReporter, SourcePreferences,
    TorrentCacheLease, WorkspaceStatus,
};
use retro_fetcher::sources::SourceId;

use crate::activity::queue::QueueSeed;
use crate::activity::{ActivityQueue, ActivityWriter, DownloadActivity, DownloadPhase};
use crate::batch_workflow::{BatchApproval, BatchReview};
use crate::picker::{self, OpenKind};

use super::batch_recovery::BatchRecoveryReview;
use super::catalog_picker::CatalogContext;
use super::handoff_state::{BatchHandoffReview, HandoffKey};
use super::plan_flow::PlanStage;
use super::recovery::DownloadAction;
use super::torrent_activity;
use super::{FetcherWindow, Section, Work, input_path};

#[derive(Default)]
pub(super) struct BatchFlowState {
    pub(super) approval: Option<BatchApproval>,
    pub(super) review: Option<Arc<BatchReview>>,
    pub(super) review_error: Option<String>,
    pub(super) destination_check: Option<BatchDestinationCheck>,
    pub(super) download_only: bool,
    pub(super) last_run: Option<BatchRunResult>,
    pub(super) activity: Option<DownloadActivity>,
    pub(super) queue: ActivityQueue,
    pub(super) recovery: Option<BatchRecoveryReview>,
    pub(super) inspection: Option<super::archive_inspection::Inspection>,
    pub(super) recovery_error: Option<String>,
    pub(super) continuation: Option<super::continuation::SourceContinuation>,
    pub(super) continuation_conflict: Option<super::continuation::ContinuationConflict>,
    pub(super) activity_lines: Vec<String>,
    pub(super) activity_revision: u64,
    pub(super) activity_folder: Option<PathBuf>,
    pub(super) activity_filter: Option<&'static str>,
    pub(super) torrent_selection: torrent_activity::Selection,
    pub(super) show_activity_log: bool,
    reviewed_preferences: Option<SourcePreferences>,
    sharing_choice_set: bool,
    next_operation: u64,
    operation: Option<(u64, BatchOperation)>,
}

pub(super) struct BatchDestinationCheck {
    pub(super) folder: PathBuf,
    pub(super) error: Option<String>,
}

/// Durable run identity and outcomes stay separate from draft detail selection.
/// A future recheck must reopen this destination and require this fingerprint.
pub(super) struct BatchRunResult {
    pub(super) folder: PathBuf,
    pub(super) fingerprint: String,
    pub(super) review: Arc<BatchReview>,
    pub(super) status: io::Result<WorkspaceStatus>,
    pub(super) stopped: bool,
    pub(super) restored: bool,
}

impl BatchRunResult {
    /// The finalizer's result is reusable only after the saved workspace has
    /// passed its status/identity read and queue reconciliation. A row failure
    /// can still leave an authoritative partial result.
    pub(super) fn completed_handoff(
        &self,
        qualified: Option<BatchVerifiedHandoff>,
        reconciled: bool,
        stopped: &AtomicBool,
    ) -> Option<BatchHandoffReview> {
        if self.restored
            || self.stopped
            || stopped.load(Ordering::Relaxed)
            || !reconciled
            || self.status.is_err()
        {
            return None;
        }
        BatchHandoffReview::completed(
            HandoffKey {
                workspace: self.folder.clone(),
                fingerprint: self.fingerprint.clone(),
            },
            qualified?,
        )
    }

    pub(super) fn opened(
        folder: PathBuf,
        fingerprint: String,
        review: Arc<BatchReview>,
        status: io::Result<WorkspaceStatus>,
    ) -> Self {
        Self {
            folder,
            fingerprint,
            review,
            status,
            stopped: false,
            restored: true,
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum BatchOperation {
    Prepare,
    ReviewRecovery,
    CheckDestination,
    PrepareRemainingSources,
    Download,
}

impl BatchFlowState {
    pub(super) fn clear_prepared_download(&mut self) {
        self.approval = None;
        self.review = None;
        self.review_error = None;
        self.destination_check = None;
        self.reviewed_preferences = None;
        self.recovery = None;
        self.recovery_error = None;
        self.continuation_conflict = None;
    }

    pub(super) fn is_downloading(&self) -> bool {
        matches!(self.operation, Some((_, BatchOperation::Download)))
    }

    pub(super) fn begin_operation(&mut self, kind: BatchOperation) -> io::Result<u64> {
        let operation = self.next_operation.checked_add(1).ok_or_else(|| {
            io::Error::other("Reopen the window before starting another operation")
        })?;
        self.next_operation = operation;
        self.operation = Some((operation, kind));
        Ok(operation)
    }

    pub(super) fn is_current(&self, operation: u64) -> bool {
        self.operation
            .is_some_and(|(current, _)| current == operation)
    }

    pub(super) fn finish_operation(&mut self, operation: u64) {
        if self.is_current(operation) {
            self.operation = None;
        }
    }
}

impl FetcherWindow {
    pub(super) fn set_reviewed_batch_preferences(&mut self, preferences: SourcePreferences) {
        if !self.batch_flow.sharing_choice_set {
            self.batch_flow.download_only = !preferences.is_enabled(SourceId::BitTorrentMagnet);
            self.batch_flow.sharing_choice_set = true;
        }
        self.batch_flow.reviewed_preferences = Some(preferences);
    }

    pub(super) fn restore_saved_batch_preferences(
        &mut self,
        preferences: SourcePreferences,
        choice: Option<BatchSharingChoice>,
    ) {
        // Unknown legacy history cannot inherit approval from global settings
        // or another run.
        self.batch_flow.download_only = choice != Some(BatchSharingChoice::ShareVerified);
        self.batch_flow.sharing_choice_set = true;
        self.batch_flow.reviewed_preferences = Some(preferences);
    }

    pub(super) fn invalidate_batch_destination(&mut self) {
        self.batch_flow.destination_check = None;
    }

    pub(super) fn invalidate_batch_review(&mut self, reason: String) {
        self.batch_flow.review_error = Some(reason);
        self.invalidate_batch_destination();
    }

    /// The caller performs this comparison on its metadata worker. Repainting
    /// and changing catalog views never rescan the batch or clone its Plans.
    pub(super) fn restore_batch_approval(
        &mut self,
        approval: Option<BatchApproval>,
        check: io::Result<()>,
    ) {
        self.batch_flow.review = approval.as_ref().map(BatchApproval::review);
        self.batch_flow.approval = approval;
        match check {
            Ok(()) => self.batch_flow.review_error = None,
            Err(error) => self.invalidate_batch_review(error.to_string()),
        }
        // Keep the preferences actually reviewed by preparation. A settings
        // change during an unrelated worker must not become an implicit review.
    }

    pub(super) fn prepare_batch_download(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        if !self.catalog_context.can_start_download {
            self.review_batch_sources(cx);
            return;
        }
        if !self.preferences_ready() {
            return;
        }
        self.section = Section::Plan;
        self.plan_stage = PlanStage::Download;
        if !self.batch_flow.sharing_choice_set {
            self.batch_flow.download_only =
                !self.preferences.is_enabled(SourceId::BitTorrentMagnet);
            self.batch_flow.sharing_choice_set = true;
        }
        let operation = match self.batch_flow.begin_operation(BatchOperation::Prepare) {
            Ok(operation) => operation,
            Err(error) => {
                self.invalidate_batch_review(error.to_string());
                cx.notify();
                return;
            }
        };
        let stop = Arc::new(AtomicBool::new(false));
        let output = self.begin(Work::PrepareBatch(Arc::clone(&stop)), cx);
        let mut document = std::mem::take(&mut self.catalog_document);
        let mut active = self.session.take();
        let previous = self.batch_flow.approval.take();
        let preferences = self.preferences.clone();
        let folder = input_path(&self.batch_destination, cx);
        let job = cx.background_spawn(async move {
            let (approval, mut check) = match document.sync_active(&mut active) {
                Ok(()) => prepare_review(previous, document.batch(), &preferences),
                Err(error) => (previous, Err(error)),
            };
            let destination = approval.as_ref().filter(|_| check.is_ok()).zip(folder).map(
                |(approval, folder)| {
                    let error = approval
                        .run()
                        .check_download_destination_with_stop(&folder, &preferences, &stop)
                        .err()
                        .map(|error| error.to_string());
                    BatchDestinationCheck { folder, error }
                },
            );
            if let Err(error) = check_stopped(&stop) {
                check = Err(error);
            }
            let context = CatalogContext::from_document(&document, &preferences);
            (
                document,
                active,
                context,
                approval,
                check,
                destination,
                preferences,
            )
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let (document, active, context, approval, check, destination, preferences) = job.await;
            let _ = this.update(cx, |this, cx| {
                if !this.batch_flow.is_current(operation) {
                    return;
                }
                let Some(work) = this.finish(&output) else {
                    return;
                };
                let check = work.read_result(check);
                this.catalog_document = document;
                this.session = active;
                this.catalog_context = context;
                this.batch_flow.finish_operation(operation);
                let ready = check.is_ok();
                this.restore_batch_approval(approval, check);
                if ready {
                    this.set_reviewed_batch_preferences(preferences);
                    this.batch_flow.destination_check = destination;
                    this.status = "Download batch reviewed".into();
                } else {
                    this.status = "Review the batch before downloading".into();
                }
                this.update_review_rows(cx);
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
    }

    pub(super) fn check_batch_destination(&mut self, cx: &mut Context<Self>) {
        if self.busy() || !self.preferences_ready() {
            return;
        }
        let Some(folder) = input_path(&self.batch_destination, cx) else {
            self.invalidate_batch_destination();
            cx.notify();
            return;
        };
        let Some(approval) = self.batch_flow.approval.take() else {
            self.invalidate_batch_review(
                "Review the batch before choosing its download folder".into(),
            );
            cx.notify();
            return;
        };
        let operation = match self
            .batch_flow
            .begin_operation(BatchOperation::CheckDestination)
        {
            Ok(operation) => operation,
            Err(error) => {
                self.batch_flow.approval = Some(approval);
                self.set_workflow_error(error.to_string());
                cx.notify();
                return;
            }
        };
        let stop = Arc::new(AtomicBool::new(false));
        let output = self.begin(Work::CheckBatchDestination(Arc::clone(&stop)), cx);
        let preferences = self.preferences.clone();
        let job = cx.background_spawn(async move {
            let result =
                approval
                    .run()
                    .check_download_destination_with_stop(&folder, &preferences, &stop);
            (approval, folder, result)
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let (approval, folder, result) = job.await;
            let _ = this.update(cx, |this, cx| {
                if !this.batch_flow.is_current(operation) {
                    return;
                }
                let Some(work) = this.finish(&output) else {
                    return;
                };
                let checked = BatchDestinationCheck {
                    folder,
                    error: work
                        .read_result(result)
                        .err()
                        .map(|error| error.to_string()),
                };
                this.batch_flow.approval = Some(approval);
                this.batch_flow.finish_operation(operation);
                this.status = if checked.error.is_none() {
                    "Download folder checked"
                } else {
                    "Choose a suitable download folder"
                }
                .into();
                this.batch_flow.destination_check = Some(checked);
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
    }

    pub(super) fn browse_batch_destination(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.picker_open = true;
        let folder = input_path(&self.batch_destination, cx);
        let receiver = picker::open(cx, OpenKind::Workspace, folder.as_deref());
        let window = self.window;
        self._picker_task = Some(cx.spawn(async move |this, cx| {
            let selection = receiver.await;
            let _ = this.update(cx, |this, cx| {
                this.picker_open = false;
                match selection {
                    Ok(Some(folder)) => {
                        if let Some(path) = folder.to_str() {
                            let changed = window.update(cx, |_, window, cx| {
                                this.batch_destination.update(cx, |input, cx| {
                                    input.set_value(path.to_owned(), window, cx);
                                });
                            });
                            if changed.is_ok() {
                                this.check_batch_destination(cx);
                            }
                        } else {
                            this.set_workflow_error(
                                "Choose a location with a path the app can display.".into(),
                            );
                        }
                    }
                    Err(error) => this.set_workflow_error(error.to_string()),
                    Ok(None) => {}
                }
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
        self.sync_catalog_browser(cx);
        cx.notify();
    }

    pub(super) fn set_batch_download_only(&mut self, value: bool, cx: &mut Context<Self>) {
        if !self.busy() {
            self.batch_flow.download_only = value;
            self.batch_flow.sharing_choice_set = true;
            cx.notify();
        }
    }

    pub(super) fn batch_sharing_enabled(&self, _cx: &App) -> bool {
        !self.batch_flow.download_only
            && self
                .batch_flow
                .review
                .as_ref()
                .is_some_and(|review| !review.sharing.is_empty())
            && self.torrent_sharing_available()
    }

    pub(super) fn torrent_sharing_available(&self) -> bool {
        self.preferences.is_enabled(SourceId::BitTorrentMagnet)
            && self
                .sharing_runtime
                .as_ref()
                .is_some_and(|runtime| !runtime.is_closed())
    }

    pub(super) fn batch_start_reason(&self, cx: &App) -> Option<String> {
        if self.busy() {
            return Some("Wait for the current operation to finish.".into());
        }
        if !self.preferences_ready() {
            return Some("Load the source settings before starting.".into());
        }
        if let Some(error) = &self.batch_flow.review_error {
            return Some(error.clone());
        }
        if self.batch_flow.approval.is_none() {
            return Some("Review the batch before starting.".into());
        }
        if self.batch_flow.reviewed_preferences.as_ref() != Some(&self.preferences) {
            return Some("Source settings changed. Review the batch again before starting.".into());
        }
        let Some(folder) = input_path(&self.batch_destination, cx) else {
            return Some("Choose a download folder or use Browse.".into());
        };
        let checked = self
            .batch_flow
            .destination_check
            .as_ref()
            .filter(|checked| checked.folder == folder);
        if let Some(error) = checked.and_then(|checked| checked.error.as_ref()) {
            return Some(error.clone());
        }
        if self.batch_resume_available(cx) {
            return self
                .batch_flow
                .last_run
                .as_ref()
                .and_then(|last| last.status.as_ref().err().map(ToString::to_string));
        }
        if checked.is_none() {
            return Some("Check the selected download folder before starting.".into());
        }
        if !self.batch_flow.download_only
            && self
                .batch_flow
                .review
                .as_ref()
                .is_some_and(|review| !review.sharing.is_empty())
            && !self.batch_sharing_enabled(cx)
        {
            return Some("Torrent sharing is unavailable. Choose Download only or restore sharing before starting.".into());
        }
        None
    }

    pub(super) fn sync_saved_batch_choice(
        &mut self,
        saved: &BatchRunResult,
        choice: BatchSharingChoice,
        cx: &App,
    ) {
        // Activity may belong to another saved run than the visible draft.
        if input_path(&self.batch_destination, cx).as_ref() == Some(&saved.folder)
            && self.batch_flow.approval.as_ref().is_some_and(|approval| {
                approval.run().saved_plan_sha256() == Some(saved.fingerprint.as_str())
            })
        {
            self.batch_flow.download_only = choice == BatchSharingChoice::DownloadOnly;
            self.batch_flow.sharing_choice_set = true;
        }
    }

    pub(super) fn batch_resume_available(&self, cx: &App) -> bool {
        self.batch_flow.last_run.as_ref().is_some_and(|last| {
            input_path(&self.batch_destination, cx).as_ref() == Some(&last.folder)
                && self.batch_flow.approval.as_ref().is_some_and(|approval| {
                    approval.run().saved_plan_sha256() == Some(last.fingerprint.as_str())
                })
        })
    }

    pub(super) fn batch_start_guidance(&self, cx: &App) -> &'static str {
        if self.batch_resume_available(cx) {
            "Review recorded outcomes and selected files that still need downloading."
        } else {
            "Ready to start the reviewed download."
        }
    }

    pub(super) fn batch_start_label(&self, cx: &App) -> &'static str {
        if self.batch_resume_available(cx) {
            "Review remaining files"
        } else if self.batch_sharing_enabled(cx) {
            "Download and share"
        } else {
            "Start download"
        }
    }

    pub(super) fn start_batch_download(&mut self, cx: &mut Context<Self>) {
        if self.batch_resume_available(cx) {
            self.resume_batch_download(cx);
            return;
        }
        if let Some(reason) = self.batch_start_reason(cx) {
            self.set_workflow_error(reason);
            cx.notify();
            return;
        }
        let Some(folder) = input_path(&self.batch_destination, cx) else {
            return;
        };
        let sharing = if self.batch_sharing_enabled(cx) {
            let Some(runtime) = self.sharing_runtime.clone() else {
                return;
            };
            let settings = self.saved_sharing_settings();
            if let Err(error) = runtime.configure(DesktopSharingSettings {
                enabled: true,
                bytes_per_second: settings.bytes_per_second,
                ratio_limit: settings.ratio_limit,
            }) {
                self.set_workflow_error(format!("Torrent sharing could not start. {error}"));
                cx.notify();
                return;
            }
            // Configure while accepting Start. A later settings save must not
            // be overwritten by an older request delayed on the worker.
            Some(runtime)
        } else {
            None
        };
        let Some(approval) = self.batch_flow.approval.take() else {
            return;
        };
        let operation = match self.batch_flow.begin_operation(BatchOperation::Download) {
            Ok(operation) => operation,
            Err(error) => {
                self.batch_flow.approval = Some(approval);
                self.set_workflow_error(error.to_string());
                cx.notify();
                return;
            }
        };
        self.batch_flow.queue.begin_attempt(operation);
        self.batch_flow.recovery = None;
        self.batch_flow.recovery_error = None;
        self.batch_handoff = None;
        self.show_batch_handoff = true;
        self.batch_flow.activity = None;
        self.batch_flow.activity_lines.clear();
        self.batch_flow.activity_revision = 0;
        self.batch_flow.activity_folder = Some(folder.clone());
        self.batch_flow.activity_filter = None;
        self.batch_flow.torrent_selection = torrent_activity::Selection::default();
        self.batch_flow.show_activity_log = false;
        self.show_batch_activity = true;
        let stop = Arc::new(AtomicBool::new(false));
        let output = self.begin(
            Work::Download {
                folder: folder.clone(),
                stop: Arc::clone(&stop),
                action: DownloadAction::Batch,
            },
            cx,
        );
        let storage_readers = self
            .sharing_runtime
            .as_ref()
            .and_then(|runtime| runtime.cache_reader_lease());
        let mut document = std::mem::take(&mut self.catalog_document);
        let mut active = self.session.take();
        let preferences = self.preferences.clone();
        let mut writer = output.clone();
        let progress = writer.clone();
        let job = cx.background_spawn(async move {
            let check = document
                .sync_active(&mut active)
                .and_then(|()| approval.run().check_draft(document.batch(), &preferences));
            let execution = match check {
                Ok(()) => execute_batch(
                    approval,
                    folder,
                    &preferences,
                    &stop,
                    &mut writer,
                    BatchAttempt {
                        operation,
                        sharing,
                        storage_readers,
                    },
                    |event| progress.report_download(event),
                ),
                Err(error) => BatchExecution {
                    approval,
                    review_error: Some(error.to_string()),
                    result: Err(error),
                    saved: None,
                    handoff: None,
                },
            };
            let context = CatalogContext::from_document(&document, &preferences);
            (document, active, context, execution)
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let (document, active, context, execution) = job.await;
            let _ = this.update(cx, |this, cx| {
                if !this.batch_flow.is_current(operation) {
                    return;
                }
                // Keep the batch scope active while the final reporter snapshot
                // is collected, so it cannot be stored on the inspected catalog.
                let Some(Work::Download { stop, .. }) = this.finish(&output) else {
                    return;
                };
                this.catalog_document = document;
                this.session = active;
                this.catalog_context = context;
                this.batch_flow.approval = Some(execution.approval);
                this.batch_flow.finish_operation(operation);
                if let Some(error) = execution.review_error {
                    this.invalidate_batch_review(error);
                }
                let phase = match &execution.result {
                    Ok(()) => DownloadPhase::Finished,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                        DownloadPhase::Stopped
                    }
                    Err(_) => DownloadPhase::Failed,
                };
                let refresh_handoff = execution.saved.is_some();
                if let Some(saved) = execution.saved {
                    if this.batch_flow.activity.is_none() {
                        let mut activity = DownloadActivity::default();
                        activity.rows = saved.status.as_ref().map_or(0, |status| status.rows.len());
                        this.batch_flow.activity = Some(activity);
                    }
                    if let Err(error) = &saved.status {
                        this.error = Some(format!("Could not read batch outcomes. {error}"));
                    }
                    this.batch_flow.last_run = Some(saved);
                }
                if let Some(activity) = &mut this.batch_flow.activity {
                    activity.phase = phase;
                }
                match execution.result {
                    Ok(()) => this.status = "Batch download finished".into(),
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                        this.status =
                            "Stopped. Resume keeps this reviewed batch and download folder.".into();
                    }
                    Err(error) => {
                        this.status = "Batch download needs attention".into();
                        this.error = Some(error.to_string());
                    }
                }
                this.update_review_rows(cx);
                this.sync_catalog_browser(cx);
                this.refresh_activity_page(cx);
                if refresh_handoff {
                    this.complete_batch_handoff(execution.handoff, &stop, cx);
                }
                cx.notify();
            });
        }));
    }
}

pub(super) struct BatchAttempt {
    pub(super) operation: u64,
    pub(super) sharing: Option<DesktopSharing>,
    pub(super) storage_readers: Option<TorrentCacheLease>,
}

struct BatchExecution {
    approval: BatchApproval,
    result: io::Result<()>,
    saved: Option<BatchRunResult>,
    handoff: Option<BatchHandoffReview>,
    review_error: Option<String>,
}

fn prepare_review(
    mut approval: Option<BatchApproval>,
    draft: &BatchSession,
    preferences: &SourcePreferences,
) -> (Option<BatchApproval>, io::Result<()>) {
    let check = match approval.as_ref() {
        Some(reviewed) if reviewed.run().matches_draft(draft) => {
            reviewed.run().check_draft(draft, preferences)
        }
        _ => match BatchApproval::prepare(draft, preferences) {
            Ok(prepared) => {
                approval = Some(prepared);
                Ok(())
            }
            Err(error) => Err(error),
        },
    };
    (approval, check)
}

/// The native Start path and owned fixtures use this same execution boundary.
/// A stop request does not discard receipts or manufacture a successful result.
fn execute_batch(
    mut approval: BatchApproval,
    folder: PathBuf,
    preferences: &SourcePreferences,
    stopped: &AtomicBool,
    output: &mut ActivityWriter,
    attempt: BatchAttempt,
    mut on_progress: impl FnMut(DownloadProgress<'_>),
) -> BatchExecution {
    let review = approval.review();
    let mut bound = None;
    let mut seeded = false;
    let mut qualified_handoff = None;
    let mut result =
        (|| {
            check_stopped(stopped)?;
            let (workspace, plan_path) = approval
                .run_mut()
                .approve_download_destination_with_stop(&folder, preferences, stopped)?;
            let fingerprint = approval
                .run()
                .saved_plan_sha256()
                .ok_or_else(|| io::Error::other("The approved batch has no saved identity"))?
                .to_owned();
            bound = Some(fingerprint.clone());
            seed_bound_batch_activity(
                approval.run(),
                &folder,
                attempt.operation,
                stopped,
                output,
                &mut seeded,
            )?;
            let sharing = &attempt.sharing;
            let sharing_reviews: HashMap<_, _> = review
                .sharing
                .iter()
                .map(|review| (review.info_hash.as_str(), review))
                .collect();
            let mut diagnostics = output.clone();
            let mut completed = |completion: CompletedTorrent| {
                if let Some(sharing) = sharing
                    && let Some(review) = sharing_reviews.get(completion.info_hash.as_str())
                    && let Err(error) = sharing.register_verified(
                        &plan_path,
                        &fingerprint,
                        &workspace,
                        review,
                        completion,
                    )
                {
                    let _ = writeln!(&mut diagnostics, "Torrent sharing could not start. {error}");
                }
            };
            let mut report = |event: DownloadProgress<'_>| {
                if let DownloadProgress::HandoffQualified(result) = event {
                    qualified_handoff = Some(result.clone());
                }
                on_progress(event);
            };
            approval.run().start_desktop_observed(
                &folder,
                preferences,
                stopped,
                DownloadReporter {
                    output,
                    on_torrent_completed: sharing
                        .as_ref()
                        .map(|_| &mut completed as &mut dyn FnMut(CompletedTorrent)),
                    on_progress: Some(&mut report),
                    storage_readers: attempt.storage_readers.clone(),
                },
            )
        })();
    let was_stopped = result
        .as_ref()
        .is_err_and(|error| error.kind() == io::ErrorKind::Interrupted)
        || stopped.load(Ordering::Relaxed);
    let mut reconciled = false;
    let saved = bound.map(|fingerprint| {
        let status = approval.run().workspace_status(&folder);
        match &status {
            Ok(status) => {
                if let Err(error) = reconcile_batch_activity(
                    approval.run(),
                    &folder,
                    attempt.operation,
                    status,
                    phase_for_result(&result),
                    output,
                    seeded,
                ) {
                    result = Err(error);
                    output.finish_queue(DownloadPhase::Failed);
                } else {
                    reconciled = true;
                }
            }
            Err(error) => {
                if result.is_ok() {
                    result = Err(io::Error::other(format!(
                        "Could not read batch outcomes. {error}"
                    )));
                }
                if !seeded {
                    match QueueSeed::from_run(
                        approval.run(),
                        &folder,
                        attempt.operation,
                        None,
                        phase_for_result(&result),
                    ) {
                        Ok(seed) => output.seed_queue(seed),
                        Err(error) => result = Err(error),
                    }
                }
                output.finish_queue(phase_for_result(&result));
            }
        }
        BatchRunResult {
            status,
            folder,
            fingerprint,
            review,
            stopped: was_stopped,
            restored: false,
        }
    });
    let handoff = saved
        .as_ref()
        .and_then(|saved| saved.completed_handoff(qualified_handoff, reconciled, stopped));
    BatchExecution {
        approval,
        result,
        saved,
        handoff,
        review_error: None,
    }
}

/// Seed the newly bound identity even when outcomes cannot be read. A Stop
/// after binding must not leave the previous run's queue on screen.
fn seed_bound_batch_activity(
    run: &BatchRun,
    folder: &Path,
    operation: u64,
    stopped: &AtomicBool,
    output: &mut ActivityWriter,
    seeded: &mut bool,
) -> io::Result<()> {
    let status = run.workspace_status(folder);
    output.seed_queue(QueueSeed::from_run(
        run,
        folder,
        operation,
        status.as_ref().ok(),
        DownloadPhase::Preparing,
    )?);
    *seeded = true;
    check_stopped(stopped)?;
    status.map(|_| ())
}

/// The first usable outcomes can arrive during finalization, before any row
/// event. Seed that exact run instead of reconciling an absent reporter.
pub(super) fn reconcile_batch_activity(
    run: &BatchRun,
    folder: &Path,
    operation: u64,
    status: &WorkspaceStatus,
    phase: DownloadPhase,
    output: &mut ActivityWriter,
    seeded: bool,
) -> io::Result<()> {
    if seeded {
        output.reconcile_queue(status, phase)
    } else {
        output.seed_queue(QueueSeed::from_run(
            run,
            folder,
            operation,
            Some(status),
            phase,
        )?);
        Ok(())
    }
}

pub(super) fn check_stopped(stopped: &AtomicBool) -> io::Result<()> {
    if stopped.load(Ordering::Relaxed) {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Download stopped",
        ))
    } else {
        Ok(())
    }
}

pub(super) fn phase_for_result(result: &io::Result<()>) -> DownloadPhase {
    match result {
        Ok(()) => DownloadPhase::Finished,
        Err(error) if error.kind() == io::ErrorKind::Interrupted => DownloadPhase::Stopped,
        Err(_) => DownloadPhase::Failed,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BatchAttempt, BatchFlowState, BatchOperation, execute_batch, prepare_review,
        reconcile_batch_activity, seed_bound_batch_activity,
    };
    use crate::activity::{ActivityQueue, ActivityWriter, DownloadPhase};
    use crate::batch_workflow::BatchApproval;
    use retro_fetcher::application::{
        BatchRowId, BatchRun, BatchSession, CatalogId, DownloadProgress, DownloadReporter,
        DownloadSelection, RowOutcome, Session, SourcePreferences,
    };
    use retro_fetcher::sources::SourceId;
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::{fs, io};

    fn reviewed_fixture(
        folder: &Path,
    ) -> io::Result<(BatchSession, SourcePreferences, Vec<CatalogId>)> {
        let mut draft = BatchSession::new();
        let mut ids = Vec::new();
        for (identity, name) in [('1', "first"), ('2', "second")] {
            let digest = identity.to_string().repeat(64);
            let path = folder.join(format!("{name}.json"));
            fs::write(
                &path,
                format!(
                    r#"{{
                "schema_version": 2,
                "catalog": {{"sha256":"{digest}","header":{{"name":"Owned {name}"}}}},
                "sets": [{{"name":"Owned set","roms":[
                    {{"name":"{name}.bin","size":3,
                        "hashes":{{"md5":"900150983cd24fb0d6963f7d28e17f72"}},
                        "source":{{"internet_archive":{{"item_id":"owned-fixture",
                            "file_path":"shared.bin","file_size":3,
                            "file_md5":"900150983cd24fb0d6963f7d28e17f72"}}}}}},
                    {{"name":"{name}-unresolved.bin","size":3,
                        "hashes":{{"md5":"900150983cd24fb0d6963f7d28e17f72"}}}}
                ]}}]
            }}"#
                ),
            )?;
            ids.push(draft.add_session(Session::open_plan(&path)?)?);
        }
        let mut preferences = SourcePreferences::default();
        preferences.set_enabled(SourceId::InternetArchiveItems, true);
        Ok((draft, preferences, ids))
    }

    #[test]
    fn rejected_old_operation_cannot_end_the_current_download() -> io::Result<()> {
        let mut state = BatchFlowState::default();
        let old = state.begin_operation(BatchOperation::Prepare)?;
        let current = state.begin_operation(BatchOperation::Download)?;
        assert!(!state.is_current(old));
        state.finish_operation(old);
        assert!(state.is_current(current));
        assert!(state.is_downloading());
        state.finish_operation(current);
        assert!(!state.is_downloading());
        Ok(())
    }

    #[test]
    fn temporarily_blocked_review_keeps_its_frozen_identity_and_view() -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let (draft, mut preferences, _) = reviewed_fixture(owned.path())?;
        let mut approval = BatchApproval::prepare(&draft, &preferences)?;
        let displayed = approval.review();
        let destination = owned.path().join("download");
        let (_, snapshot) = approval
            .run_mut()
            .approve_download_destination(&destination, &preferences)?;
        let original = fs::read(&snapshot)?;
        let fingerprint = approval.run().saved_plan_sha256().unwrap().to_owned();
        preferences.set_enabled(SourceId::InternetArchiveItems, false);
        let (approval, blocked) = prepare_review(Some(approval), &draft, &preferences);
        assert!(blocked.is_err());
        let approval = approval.expect("blocked current sources retain the reviewed run");
        assert!(Arc::ptr_eq(&displayed, &approval.review()));
        assert_eq!(
            approval.run().saved_plan_sha256(),
            Some(fingerprint.as_str())
        );
        preferences.set_enabled(SourceId::InternetArchiveItems, true);
        let (approval, checked) = prepare_review(Some(approval), &draft, &preferences);
        checked?;
        let approval = approval.unwrap();
        assert!(Arc::ptr_eq(&displayed, &approval.review()));
        assert_eq!(
            approval.run().saved_plan_sha256(),
            Some(fingerprint.as_str())
        );
        assert_eq!(fs::read(snapshot)?, original);
        Ok(())
    }

    #[test]
    fn new_plan_clears_download_approval_but_keeps_the_opened_run_and_activity() -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let (draft, preferences, _) = reviewed_fixture(owned.path())?;
        let mut approval = BatchApproval::prepare(&draft, &preferences)?;
        let folder = owned.path().join("original-download");
        let (_, snapshot) = approval
            .run_mut()
            .approve_download_destination(&folder, &preferences)?;
        let original = fs::read(&snapshot)?;
        let fingerprint = approval.run().saved_plan_sha256().unwrap().to_owned();
        let review = approval.review();
        let status = approval.run().workspace_status(&folder);
        let mut writer = ActivityWriter::default();
        let mut seeded = false;
        seed_bound_batch_activity(
            approval.run(),
            &folder,
            1,
            &AtomicBool::new(false),
            &mut writer,
            &mut seeded,
        )?;
        assert!(seeded);
        let mut queue = ActivityQueue::default();
        queue.begin_attempt(1);
        assert!(queue.apply(writer.snapshot(0).unwrap().queue.unwrap()));
        let remaining = approval.run().remaining_sources_draft_from(&draft)?;
        assert_eq!(remaining.summary().skipped, 2);
        assert_eq!(remaining.summary().with_sources, 0);
        assert_eq!(remaining.summary().without_sources, 2);
        let mut state = BatchFlowState {
            approval: Some(approval),
            review: Some(Arc::clone(&review)),
            destination_check: Some(super::BatchDestinationCheck {
                folder: folder.clone(),
                error: None,
            }),
            reviewed_preferences: Some(preferences),
            last_run: Some(super::BatchRunResult::opened(
                folder.clone(),
                fingerprint.clone(),
                Arc::clone(&review),
                status,
            )),
            queue,
            activity_lines: vec!["Original run retained".into()],
            activity_folder: Some(folder.clone()),
            ..Default::default()
        };
        state.clear_prepared_download();
        assert!(state.approval.is_none());
        assert!(state.review.is_none());
        assert!(state.destination_check.is_none());
        assert!(state.reviewed_preferences.is_none());
        let retained = state.last_run.unwrap();
        assert_eq!(retained.folder, folder);
        assert_eq!(retained.fingerprint, fingerprint);
        assert!(Arc::ptr_eq(&retained.review, &review));
        assert!(retained.status.is_ok());
        assert_eq!(
            state.queue.identity(),
            Some((folder.as_path(), fingerprint.as_str()))
        );
        assert_eq!(state.activity_lines, ["Original run retained"]);
        assert_eq!(state.activity_folder.as_ref(), Some(&folder));
        assert_eq!(fs::read(snapshot)?, original);
        Ok(())
    }

    #[test]
    fn stop_before_start_leaves_the_destination_uncreated() -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let (draft, preferences, _) = reviewed_fixture(owned.path())?;
        let approval = BatchApproval::prepare(&draft, &preferences)?;
        let destination = owned.path().join("download");
        let execution = execute_batch(
            approval,
            destination.clone(),
            &preferences,
            &AtomicBool::new(true),
            &mut ActivityWriter::default(),
            BatchAttempt {
                operation: 1,
                sharing: None,
                storage_readers: None,
            },
            |_| panic!("no transfer should start"),
        );
        assert_eq!(
            execution.result.unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert!(execution.saved.is_none());
        assert!(execution.approval.run().saved_plan_sha256().is_none());
        assert!(!destination.exists());
        Ok(())
    }

    #[test]
    fn start_binds_the_whole_review_without_export_and_stop_preserves_its_origins() -> io::Result<()>
    {
        let owned = tempfile::tempdir()?;
        let (draft, preferences, ids) = reviewed_fixture(owned.path())?;
        let approval = BatchApproval::prepare(&draft, &preferences)?;
        let displayed = approval.review();
        let destination = owned.path().join("download");
        approval
            .run()
            .check_download_destination(&destination, &preferences)?;
        assert!(!destination.exists());
        let stopped = AtomicBool::new(false);
        let mut started = None;
        let execution = execute_batch(
            approval,
            destination.clone(),
            &preferences,
            &stopped,
            &mut ActivityWriter::default(),
            BatchAttempt {
                operation: 1,
                sharing: None,
                storage_readers: None,
            },
            |progress| {
                if let DownloadProgress::Started { rows } = progress {
                    started = Some(rows);
                    // The real queue checks this before visiting any source;
                    // this proves binding/recovery without network or payloads.
                    stopped.store(true, Ordering::Relaxed);
                }
            },
        );
        assert_eq!(started, Some(4));
        assert_eq!(
            execution.result.unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        let saved = execution
            .saved
            .expect("Start retained its exact reviewed run");
        assert!(saved.stopped);
        assert!(Arc::ptr_eq(&displayed, &saved.review));
        assert_eq!(saved.folder, destination);
        let status = saved.status?;
        let expected = [
            BatchRowId {
                catalog: ids[0],
                row: 0,
            },
            BatchRowId {
                catalog: ids[0],
                row: 1,
            },
            BatchRowId {
                catalog: ids[1],
                row: 0,
            },
            BatchRowId {
                catalog: ids[1],
                row: 1,
            },
        ];
        assert_eq!(status.rows.len(), expected.len());
        for (index, (row, origin)) in status.rows.iter().zip(expected).enumerate() {
            assert_eq!(row.row, index + 1);
            assert_eq!(row.origin, Some(origin));
            assert_eq!(
                row.outcome,
                if index % 2 == 0 {
                    RowOutcome::Pending
                } else {
                    RowOutcome::Unresolved
                }
            );
        }
        let (reopened, snapshot) = BatchRun::open_workspace(&destination)?;
        assert_eq!(reopened.catalog_count(), 2);
        assert_eq!(
            reopened.saved_plan_sha256(),
            Some(saved.fingerprint.as_str())
        );
        assert_eq!(reopened.workspace_status(&destination)?, status);
        assert!(snapshot.is_file());
        assert_eq!(
            reopened.saved_sharing_choice(&destination)?,
            Some(retro_fetcher::application::BatchSharingChoice::DownloadOnly)
        );
        assert_eq!(
            fs::read_dir(destination)?.count(),
            1,
            "only private app state, no visible payload"
        );
        Ok(())
    }
    #[test]
    fn stop_after_binding_seeds_terminal_rows_before_any_transfer_event() -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let (draft, preferences, _) = reviewed_fixture(owned.path())?;
        let mut approval = BatchApproval::prepare(&draft, &preferences)?;
        let folder = owned.path().join("download");
        let (workspace, _) = approval
            .run_mut()
            .approve_download_destination(&folder, &preferences)?;
        let before = fs::read_dir(&workspace)?.count();
        let mut writer = ActivityWriter::default();
        let mut seeded = false;
        let error = seed_bound_batch_activity(
            approval.run(),
            &folder,
            7,
            &AtomicBool::new(true),
            &mut writer,
            &mut seeded,
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert!(seeded);
        assert!(!writer.download_started());
        let status = approval.run().workspace_status(&folder)?;
        reconcile_batch_activity(
            approval.run(),
            &folder,
            7,
            &status,
            DownloadPhase::Stopped,
            &mut writer,
            seeded,
        )?;
        let update = writer.snapshot(0).unwrap().queue.unwrap();
        let mut queue = ActivityQueue::default();
        queue.begin_attempt(7);
        assert!(queue.apply(update));
        assert_eq!(
            queue.identity(),
            Some((
                folder.as_path(),
                approval.run().saved_plan_sha256().unwrap()
            ))
        );
        assert_eq!(
            (queue.counts().not_attempted, queue.counts().unresolved),
            (2, 2)
        );
        assert_eq!(
            fs::read_dir(workspace)?.count(),
            before,
            "Stop did not create an attempt"
        );
        Ok(())
    }

    #[test]
    fn unreadable_outcomes_still_display_the_bound_run_without_starting() -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let (draft, preferences, _) = reviewed_fixture(owned.path())?;
        let mut approval = BatchApproval::prepare(&draft, &preferences)?;
        let folder = owned.path().join("download");
        let (workspace, _) = approval
            .run_mut()
            .approve_download_destination(&folder, &preferences)?;
        // Create the executor's ownership marker and empty stopped attempt before
        // corrupting its history; approval correctly rejects foreign files in an
        // otherwise unstarted snapshot-only destination.
        let stopped = approval
            .run()
            .download_observed(
                &folder,
                &preferences,
                DownloadSelection::All,
                &AtomicBool::new(true),
                DownloadReporter {
                    output: &mut io::sink(),
                    on_torrent_completed: None,
                    on_progress: None,
                    storage_readers: None,
                },
            )
            .unwrap_err();
        assert_eq!(stopped.kind(), io::ErrorKind::Interrupted);
        fs::write(
            workspace.join("results-00000000000000000001-owned.jsonl"),
            b"not a valid receipt\n",
        )?;
        let mut writer = ActivityWriter::default();
        let execution = execute_batch(
            approval,
            folder.clone(),
            &preferences,
            &AtomicBool::new(false),
            &mut writer,
            BatchAttempt {
                operation: 8,
                sharing: None,
                storage_readers: None,
            },
            |_| panic!("Unreadable outcomes must not start a transfer"),
        );
        let failure = execution.result.expect_err("Invalid receipts must fail");
        let saved = execution.saved.unwrap_or_else(|| {
            panic!("The exact bound batch must be retained after a read failure: {failure}")
        });
        assert!(saved.status.is_err());
        let mut queue = ActivityQueue::default();
        queue.begin_attempt(8);
        assert!(queue.apply(writer.snapshot(0).unwrap().queue.unwrap()));
        assert_eq!(
            queue.identity(),
            Some((folder.as_path(), saved.fingerprint.as_str()))
        );
        assert_eq!(
            (queue.counts().not_attempted, queue.counts().unresolved),
            (2, 2)
        );
        assert!(!writer.download_started());
        Ok(())
    }

    #[test]
    fn final_handoff_reuse_requires_unchanged_post_status_and_no_late_stop() -> io::Result<()> {
        #[derive(Clone, Copy, Debug)]
        enum AfterQualification {
            Keep,
            Stop,
            ChangeSavedPlan,
        }
        for after in [
            AfterQualification::Keep,
            AfterQualification::Stop,
            AfterQualification::ChangeSavedPlan,
        ] {
            let owned = tempfile::tempdir()?;
            let (draft, preferences, _) = reviewed_fixture(owned.path())?;
            let mut approval = BatchApproval::prepare(&draft, &preferences)?;
            let folder = owned.path().join("download");
            let (workspace, saved_plan) = approval
                .run_mut()
                .approve_download_destination(&folder, &preferences)?;
            // Model a started owned workspace before seeding current outputs.
            fs::write(
                workspace.join("reviewed-plan.sha256"),
                approval
                    .run()
                    .saved_plan_sha256()
                    .expect("Approved fixture identity"),
            )?;
            // These exact owned outputs satisfy the DAT, so the real executor
            // takes AlreadyVerified without consulting a remote source.
            for (set, name) in [
                ("000001-Owned set", "first.bin"),
                ("000002-Owned set", "second.bin"),
            ] {
                let directory = workspace.join("verified").join(set);
                fs::create_dir_all(&directory)?;
                fs::write(directory.join(name), b"abc")?;
            }
            let stopped = AtomicBool::new(false);
            let mut qualified_events = 0;
            let execution = execute_batch(
                approval,
                folder,
                &preferences,
                &stopped,
                &mut ActivityWriter::default(),
                BatchAttempt {
                    operation: 31,
                    sharing: None,
                    storage_readers: None,
                },
                |event| {
                    if let DownloadProgress::HandoffQualified(result) = event {
                        qualified_events += 1;
                        assert_eq!((result.verified_rows, result.remaining_rows), (2, 2));
                        match after {
                            AfterQualification::Keep => {}
                            AfterQualification::Stop => stopped.store(true, Ordering::Relaxed),
                            AfterQualification::ChangeSavedPlan => {
                                let mut bytes = fs::read(&saved_plan).unwrap();
                                bytes.push(b'\n');
                                fs::write(&saved_plan, bytes).unwrap();
                            }
                        }
                    }
                },
            );
            assert_eq!(
                qualified_events, 1,
                "case {after:?}: {:?}",
                execution.result
            );
            match after {
                AfterQualification::Keep => {
                    execution.result?;
                    let checked = execution.handoff.expect("The real final check is reused");
                    assert_eq!(
                        checked.ready_folder(),
                        Some(workspace.join("verified").as_path())
                    );
                    // A subsequent user action uses the fresh API, even though
                    // this display snapshot still describes the earlier bytes.
                    fs::write(
                        workspace.join("verified/000001-Owned set/first.bin"),
                        b"abd",
                    )?;
                    let error = execution
                        .approval
                        .run()
                        .verified_handoff_with_progress(
                            &execution.saved.as_ref().unwrap().folder,
                            &AtomicBool::new(false),
                            |_| Ok(()),
                        )
                        .unwrap_err();
                    assert!(error.to_string().contains("qualification"));
                }
                AfterQualification::Stop => {
                    assert!(
                        execution.handoff.is_none(),
                        "A late Stop cannot install the earlier result"
                    );
                }
                AfterQualification::ChangeSavedPlan => {
                    assert!(execution.result.is_err());
                    assert!(execution.saved.unwrap().status.is_err());
                    assert!(
                        execution.handoff.is_none(),
                        "Post-status identity failure prevents reuse"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn failed_rows_keep_a_qualified_partial_handoff_without_another_scan() -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let (_, preferences, _) = reviewed_fixture(owned.path())?;
        let mut draft = BatchSession::new();
        for name in ["first", "second"] {
            let path = owned.path().join(format!("{name}.json"));
            if name == "second" {
                let text = fs::read_to_string(&path)?;
                assert_eq!(text.matches("\"file_size\":3").count(), 1);
                fs::write(
                    &path,
                    text.replace("\"file_size\":3", "\"file_size\":8589934593"),
                )?;
            }
            draft.add_session(Session::open_plan(&path)?)?;
        }
        let mut approval = BatchApproval::prepare(&draft, &preferences)?;
        let folder = owned.path().join("download");
        let (workspace, _) = approval
            .run_mut()
            .approve_download_destination(&folder, &preferences)?;
        // Model a started owned workspace before seeding current outputs.
        fs::write(
            workspace.join("reviewed-plan.sha256"),
            approval
                .run()
                .saved_plan_sha256()
                .expect("Approved fixture identity"),
        )?;
        let verified = workspace.join("verified/000001-Owned set");
        fs::create_dir_all(&verified)?;
        fs::write(verified.join("first.bin"), b"abc")?;
        let mut qualified_events = 0;
        let execution = execute_batch(
            approval,
            folder,
            &preferences,
            &AtomicBool::new(false),
            &mut ActivityWriter::default(),
            BatchAttempt {
                operation: 32,
                sharing: None,
                storage_readers: None,
            },
            |event| {
                if let DownloadProgress::HandoffQualified(result) = event {
                    qualified_events += 1;
                    assert_eq!((result.verified_rows, result.remaining_rows), (1, 3));
                }
            },
        );
        // The oversized locator is rejected before any remote request. Its
        // failed row does not invalidate the other file's final qualification.
        assert!(execution.result.is_err());
        assert_eq!(
            qualified_events, 1,
            "Execution result: {:?}",
            execution.result
        );
        let status = execution.saved.as_ref().unwrap().status.as_ref().unwrap();
        assert_eq!(
            status
                .rows
                .iter()
                .filter(|row| row.outcome == RowOutcome::Failed)
                .count(),
            1
        );
        let checked = execution
            .handoff
            .expect("Successful partial qualification must be reused");
        assert!(checked.ready_folder().is_some());
        assert!(matches!(checked.state,
            super::super::handoff_state::BatchHandoffStatus::Checked(ref value)
            if value.verified_rows == 1 && value.remaining_rows == 3));
        Ok(())
    }
}
