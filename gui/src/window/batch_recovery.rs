//! Recovery follows the frozen workspace identity, independently of the draft.
use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::*;
use retro_fetcher::application::{
    BatchRun, CompletedTorrent, DesktopSharing, DesktopSharingSettings, DownloadProgress,
    DownloadReporter, DownloadSelection, RecoveryFailure, RowOutcome, SourcePreferences,
    WorkspaceStatus,
};
use retro_fetcher::sources::SourceId;

use crate::activity::queue::QueueSeed;
use crate::activity::{ActivityWriter, DownloadPhase};
use crate::batch_workflow::BatchReview;

use super::batch_flow::{
    BatchAttempt, BatchOperation, BatchRunResult, check_stopped, phase_for_result,
    reconcile_batch_activity,
};
use super::handoff_state::BatchHandoffReview;
use super::recovery::DownloadAction;
use super::{FetcherWindow, Section, Work};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum BatchRecoveryKind {
    Failed,
    Remaining,
}

impl BatchRecoveryKind {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Failed => "Retry failed",
            Self::Remaining => "Retry remaining",
        }
    }

    fn includes(self, outcome: RowOutcome) -> bool {
        match self {
            Self::Failed => outcome == RowOutcome::Failed,
            Self::Remaining => !matches!(
                outcome,
                RowOutcome::Verified | RowOutcome::AlreadyVerified | RowOutcome::Skipped
            ),
        }
    }
}

pub(super) struct BatchRecoveryReview {
    pub(super) kind: BatchRecoveryKind,
    pub(super) runnable: Vec<usize>,
    pub(super) blocked: usize,
    pub(super) restart_partial: usize,
    pub(super) verified: usize,
    pub(super) no_source: usize,
    folder: PathBuf,
    fingerprint: String,
    preferences: SourcePreferences,
}

impl BatchRecoveryReview {
    fn matches(&self, run: &BatchRunResult) -> bool {
        self.folder == run.folder && self.fingerprint == run.fingerprint
    }
}

pub(super) fn open_activity_run(folder: &Path, expected_fingerprint: &str) -> io::Result<BatchRun> {
    let (run, _) = BatchRun::open_workspace(folder)?;
    if run.saved_plan_sha256() != Some(expected_fingerprint) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "This folder no longer contains the batch shown in Activity. Reopen its saved workspace.",
        ));
    }
    Ok(run)
}

fn review_recovery(
    run: &BatchRun,
    folder: &Path,
    status: &WorkspaceStatus,
    preferences: &SourcePreferences,
    kind: BatchRecoveryKind,
) -> io::Result<BatchRecoveryReview> {
    let rows = run.reviewed_rows()?;
    if rows.len() != status.rows.len() {
        return Err(io::Error::other(
            "Workspace outcomes do not match the saved batch",
        ));
    }
    let mut review = BatchRecoveryReview {
        kind,
        runnable: Vec::new(),
        blocked: 0,
        restart_partial: 0,
        verified: 0,
        no_source: 0,
        folder: folder.to_owned(),
        fingerprint: run
            .saved_plan_sha256()
            .ok_or_else(|| io::Error::other("The batch has no saved identity"))?
            .to_owned(),
        preferences: preferences.clone(),
    };
    for (row, current) in rows.iter().zip(&status.rows) {
        if row.row != current.row || Some(row.origin) != current.origin {
            return Err(io::Error::other(
                "Workspace row identity changed. Reopen the saved batch.",
            ));
        }
        if matches!(
            current.outcome,
            RowOutcome::Verified | RowOutcome::AlreadyVerified
        ) {
            review.verified += 1;
        }
        if !kind.includes(current.outcome) {
            continue;
        }
        let no_source = row.provider.is_none();
        let restart = current.failure_kind == Some(RecoveryFailure::RestartPartial);
        let runnable = matches!(
            current.outcome,
            RowOutcome::Pending | RowOutcome::Failed | RowOutcome::Stopped
        ) && row.outcome == RowOutcome::Pending
            && row.source_review(preferences).is_none()
            && !no_source
            && !restart;
        if runnable {
            review.runnable.push(current.row);
        } else {
            review.blocked += 1;
            review.restart_partial += usize::from(restart);
            review.no_source += usize::from(no_source);
        }
    }
    Ok(review)
}

impl FetcherWindow {
    pub(super) fn resume_batch_download(&mut self, cx: &mut Context<Self>) {
        self.begin_batch_recovery(BatchRecoveryKind::Remaining, cx);
    }

    pub(super) fn begin_batch_recovery(&mut self, kind: BatchRecoveryKind, cx: &mut Context<Self>) {
        if self.busy() || !self.preferences_ready() {
            return;
        }
        let Some(last) = &self.batch_flow.last_run else {
            return;
        };
        let folder = last.folder.clone();
        let fingerprint = last.fingerprint.clone();
        let phase = if last.stopped {
            DownloadPhase::Stopped
        } else {
            DownloadPhase::Finished
        };
        let operation = match self
            .batch_flow
            .begin_operation(BatchOperation::ReviewRecovery)
        {
            Ok(operation) => operation,
            Err(error) => {
                self.batch_flow.recovery_error = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        self.batch_flow.recovery = None;
        self.batch_flow.recovery_error = None;
        self.section = Section::Activity;
        self.show_batch_activity = true;
        let output = self.begin(Work::CheckWorkspace(folder.clone()), cx);
        self.refresh_activity_page(cx);
        let preferences = self.preferences.clone();
        let worker_folder = folder.clone();
        let worker_fingerprint = fingerprint.clone();
        let job = cx.background_spawn(async move {
            let run = open_activity_run(&worker_folder, &worker_fingerprint)?;
            let status = run.workspace_status(&worker_folder)?;
            let review = review_recovery(&run, &worker_folder, &status, &preferences, kind)?;
            let queue = QueueSeed::from_run(&run, &worker_folder, 0, Some(&status), phase)?;
            Ok::<_, io::Error>((review, status, queue))
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ =
                this.update(cx, |this, cx| {
                    if !this.batch_flow.is_current(operation) {
                        return;
                    }
                    let _ = this.finish(&output);
                    this.batch_flow.finish_operation(operation);
                    this.sync_catalog_browser(cx);
                    if !this.batch_flow.last_run.as_ref().is_some_and(|last| {
                        last.folder == folder && last.fingerprint == fingerprint
                    }) {
                        return;
                    }
                    match result {
                        Ok((review, status, queue)) => {
                            this.batch_flow.queue.replace(queue);
                            if let Some(last) = &mut this.batch_flow.last_run {
                                last.status = Ok(status);
                            }
                            this.status = format!(
                                "{}: {} ready, {} blocked",
                                kind.label(),
                                review.runnable.len(),
                                review.blocked
                            );
                            this.activity_page = 0;
                            this.activity_selected_row = review.runnable.first().copied();
                            this.batch_flow.recovery = Some(review);
                        }
                        Err(error) => {
                            this.batch_flow.recovery_error = Some(error.to_string());
                            this.status = "Could not review this saved batch".into();
                        }
                    }
                    this.refresh_activity_page(cx);
                    cx.notify();
                });
        }));
    }

    pub(super) fn accept_batch_recovery(&mut self, cx: &mut Context<Self>) {
        if self.busy() || !self.preferences_ready() {
            return;
        }
        let Some(review) = self.batch_flow.recovery.take() else {
            return;
        };
        let Some(last) = self
            .batch_flow
            .last_run
            .as_ref()
            .filter(|last| review.matches(last))
        else {
            self.batch_flow.recovery_error =
                Some("The batch shown in Activity changed. Review recovery again.".into());
            self.refresh_activity_page(cx);
            cx.notify();
            return;
        };
        if review.preferences != self.preferences || review.runnable.is_empty() {
            self.batch_flow.recovery_error = Some(
                if review.runnable.is_empty() {
                    "No rows can run yet. Resolve the blocked rows before retrying."
                } else {
                    "Source settings changed. Review recovery again."
                }
                .into(),
            );
            self.batch_flow.recovery = Some(review);
            cx.notify();
            return;
        }
        let batch_review = Arc::clone(&last.review);
        let sharing = match self.recovery_sharing(&batch_review) {
            Ok(sharing) => sharing,
            Err(error) => {
                self.batch_flow.recovery_error = Some(error.to_string());
                self.batch_flow.recovery = Some(review);
                cx.notify();
                return;
            }
        };
        let operation = match self.batch_flow.begin_operation(BatchOperation::Download) {
            Ok(operation) => operation,
            Err(error) => {
                self.batch_flow.recovery_error = Some(error.to_string());
                self.batch_flow.recovery = Some(review);
                cx.notify();
                return;
            }
        };
        self.batch_flow.queue.begin_attempt(operation);
        self.batch_flow.recovery_error = None;
        self.batch_flow.activity = None;
        self.batch_flow.activity_lines.clear();
        self.batch_flow.activity_revision = 0;
        self.batch_flow.activity_folder = Some(review.folder.clone());
        self.batch_handoff = None;
        self.show_batch_handoff = true;
        self.show_batch_activity = true;
        self.section = Section::Activity;
        let stopped = Arc::new(AtomicBool::new(false));
        let output = self.begin(
            Work::Download {
                folder: review.folder.clone(),
                stop: Arc::clone(&stopped),
                action: DownloadAction::Batch,
            },
            cx,
        );
        self.refresh_activity_page(cx);
        let preferences = self.preferences.clone();
        let mut writer = output.clone();
        let progress = writer.clone();
        let trace_task = super::lifecycle_trace::next_task();
        super::lifecycle_trace::record(
            "retry-scheduled",
            format_args!("task={trace_task} op={operation}"),
        );
        let job = cx.background_spawn(async move {
            let _trace_lifetime =
                super::lifecycle_trace::TaskLifetime::new(trace_task, "retry-worker");
            let execution = execute_recovery(
                review,
                batch_review,
                &preferences,
                &stopped,
                &mut writer,
                BatchAttempt { operation, sharing },
                |event| progress.report_download(event),
            );
            super::lifecycle_trace::record(
                "retry-worker-return",
                format_args!(
                    "task={trace_task} op={operation} ok={} saved={} handoff={}",
                    execution.result.is_ok(),
                    execution.saved.is_some(),
                    execution.handoff.is_some(),
                ),
            );
            execution
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let _trace_lifetime = super::lifecycle_trace::TaskLifetime::new(trace_task, "retry-ui");
            let execution = job.await;
            super::lifecycle_trace::record(
                "retry-ui-awake",
                format_args!("task={trace_task} op={operation}"),
            );
            let applied = this.update(cx, |this, cx| {
                this.trace_lifecycle("retry-ui-enter");
                if !this.batch_flow.is_current(operation) {
                    this.trace_lifecycle("retry-rejected-operation");
                    return;
                }
                let Some(Work::Download { stop, .. }) = this.finish(&output) else {
                    this.trace_lifecycle("retry-rejected-work");
                    return;
                };
                this.batch_flow.finish_operation(operation);
                let phase = phase_for_result(&execution.result);
                let refresh_handoff = execution.saved.is_some();
                if let Some(saved) = execution.saved {
                    this.batch_flow.last_run = Some(saved);
                }
                if let Some(activity) = &mut this.batch_flow.activity {
                    activity.phase = phase;
                }
                if let Some(review) = &execution.changed_review {
                    this.activity_page = 0;
                    this.activity_selected_row = review.runnable.first().copied();
                }
                this.batch_flow.recovery = execution.changed_review;
                match execution.result {
                    Ok(()) => this.status = "Batch recovery finished".into(),
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                        this.status =
                            "Stopped. Resume keeps this saved batch and verified files.".into();
                    }
                    Err(error) => {
                        this.status = "Batch recovery needs attention".into();
                        this.error = Some(error.to_string());
                    }
                }
                this.refresh_activity_page(cx);
                this.sync_catalog_browser(cx);
                if refresh_handoff {
                    this.complete_batch_handoff(execution.handoff, &stop, cx);
                }
                this.trace_lifecycle("retry-ui-finished");
                cx.notify();
            });
            super::lifecycle_trace::record(
                "retry-ui-update-return",
                format_args!(
                    "task={trace_task} op={operation} entity_ok={}",
                    applied.is_ok()
                ),
            );
        }));
    }

    fn recovery_sharing(&self, review: &BatchReview) -> io::Result<Option<DesktopSharing>> {
        if self.batch_flow.download_only || review.sharing.is_empty() {
            return Ok(None);
        }
        let runtime = self.sharing_runtime.as_ref()
            .filter(|runtime| !runtime.is_closed())
            .filter(|_| self.preferences.is_enabled(SourceId::BitTorrentMagnet))
            .ok_or_else(|| io::Error::other(
                "Torrent sharing is unavailable. Choose Download only or restore sharing before retrying."
            ))?;
        let settings = self.saved_sharing_settings();
        runtime.configure(DesktopSharingSettings {
            enabled: true,
            bytes_per_second: settings.bytes_per_second,
            ratio_limit: settings.ratio_limit,
        })?;
        Ok(Some(runtime.clone()))
    }
}

struct RecoveryExecution {
    result: io::Result<()>,
    saved: Option<BatchRunResult>,
    handoff: Option<BatchHandoffReview>,
    changed_review: Option<BatchRecoveryReview>,
}

fn execute_recovery(
    review: BatchRecoveryReview,
    batch_review: Arc<BatchReview>,
    preferences: &SourcePreferences,
    stopped: &AtomicBool,
    output: &mut ActivityWriter,
    attempt: BatchAttempt,
    mut on_progress: impl FnMut(DownloadProgress<'_>),
) -> RecoveryExecution {
    let run = match open_activity_run(&review.folder, &review.fingerprint) {
        Ok(run) => run,
        Err(error) => {
            return RecoveryExecution {
                result: Err(error),
                saved: None,
                handoff: None,
                changed_review: None,
            };
        }
    };
    let mut changed_review = None;
    let mut seeded = false;
    let mut qualified_handoff = None;
    let mut result = (|| {
        check_stopped(stopped)?;
        let status = run.workspace_status(&review.folder)?;
        let current = review_recovery(&run, &review.folder, &status, preferences, review.kind)?;
        let scope_changed =
            current.runnable != review.runnable || current.preferences != review.preferences;
        let seed = QueueSeed::from_run(
            &run,
            &review.folder,
            attempt.operation,
            Some(&status),
            if scope_changed {
                DownloadPhase::Finished
            } else {
                DownloadPhase::Preparing
            },
        )?;
        output.seed_queue(if scope_changed {
            seed
        } else {
            seed.with_selection(&current.runnable)?
        });
        seeded = true;
        // Do not expand or silently change the accepted scope after its review.
        if scope_changed {
            changed_review = Some(current);
            return Err(io::Error::other(
                "The runnable rows changed after review. Check the updated counts before retrying.",
            ));
        }
        let plan_path = run.approved_workspace_plan_path(&review.folder)?;
        let workspace = plan_path
            .parent()
            .ok_or_else(|| io::Error::other("The saved batch has no workspace folder"))?;
        let sharing_reviews: HashMap<_, _> = batch_review
            .sharing
            .iter()
            .map(|review| (review.info_hash.as_str(), review))
            .collect();
        let mut diagnostics = output.clone();
        let mut completed = |completion: CompletedTorrent| {
            if let Some(sharing) = &attempt.sharing
                && let Some(share_review) = sharing_reviews.get(completion.info_hash.as_str())
                && let Err(error) = sharing.register_verified(
                    &plan_path,
                    &review.fingerprint,
                    workspace,
                    share_review,
                    completion,
                )
            {
                let _ = writeln!(&mut diagnostics, "Torrent sharing could not start. {error}");
            }
        };
        check_stopped(stopped)?;
        let mut report = |event: DownloadProgress<'_>| {
            if let DownloadProgress::HandoffQualified(result) = event {
                qualified_handoff = Some(result.clone());
            }
            on_progress(event);
        };
        run.download_observed(
            &review.folder,
            preferences,
            DownloadSelection::RetryRows(review.runnable.clone()),
            stopped,
            DownloadReporter {
                output,
                on_torrent_completed: attempt
                    .sharing
                    .as_ref()
                    .map(|_| &mut completed as &mut dyn FnMut(CompletedTorrent)),
                on_progress: Some(&mut report),
            },
        )
    })();
    let was_stopped = result
        .as_ref()
        .is_err_and(|error| error.kind() == io::ErrorKind::Interrupted)
        || stopped.load(Ordering::Relaxed);
    let mut reconciled = false;
    let status = run.workspace_status(&review.folder);
    match &status {
        Ok(status) => {
            if let Err(error) = reconcile_batch_activity(
                &run,
                &review.folder,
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
            output.finish_queue(phase_for_result(&result));
        }
    }
    let saved = BatchRunResult {
        folder: review.folder,
        fingerprint: review.fingerprint,
        review: batch_review,
        status,
        stopped: was_stopped,
        restored: false,
    };
    let handoff = saved.completed_handoff(qualified_handoff, reconciled, stopped);
    RecoveryExecution {
        result,
        saved: Some(saved),
        handoff,
        changed_review,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BatchAttempt, BatchRecoveryKind, execute_recovery, open_activity_run, review_recovery,
    };
    use crate::activity::ActivityWriter;
    use crate::batch_workflow::BatchApproval;
    use retro_fetcher::application::{
        BatchSession, RecoveryFailure, RowOutcome, Session, SourcePreferences,
    };
    use retro_fetcher::sources::SourceId;
    use std::fs;
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;

    fn fixture(folder: &Path) -> io::Result<(BatchApproval, SourcePreferences, PathBuf)> {
        let mut draft = BatchSession::new();
        for catalog in 1..=2 {
            let rows = (1..=4).map(|local| {
                let ordinal = (catalog - 1) * 4 + local;
                let source = if ordinal == 4 || ordinal == 8 {
                    String::new()
                } else {
                    r#","source":{"internet_archive":{"item_id":"owned-fixture","file_path":"shared.bin","file_size":3,"file_md5":"900150983cd24fb0d6963f7d28e17f72"}}"#.to_owned()
                };
                let skipped = if ordinal == 8 { r#","skipped":true"# } else { "" };
                format!(r#"{{"name":"row-{ordinal}.bin","size":3,"hashes":{{"md5":"900150983cd24fb0d6963f7d28e17f72"}}{source}{skipped}}}"#)
            }).collect::<Vec<_>>().join(",");
            let digest = catalog.to_string().repeat(64);
            let plan = folder.join(format!("catalog-{catalog}.json"));
            fs::write(
                &plan,
                format!(
                    r#"{{"schema_version":2,"catalog":{{"sha256":"{digest}","header":{{"name":"Owned {catalog}"}}}},"sets":[{{"name":"Owned set","roms":[{rows}]}}]}}"#
                ),
            )?;
            draft.add_session(Session::open_plan(&plan)?)?;
        }
        let mut preferences = SourcePreferences::default();
        preferences.set_enabled(SourceId::InternetArchiveItems, true);
        let mut approval = BatchApproval::prepare(&draft, &preferences)?;
        let destination = folder.join("download");
        approval
            .run_mut()
            .approve_download_destination(&destination, &preferences)?;
        Ok((approval, preferences, destination))
    }

    #[test]
    fn recovery_rejects_a_different_saved_identity_before_effects() -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let (approval, _, destination) = fixture(owned.path())?;
        let snapshot = approval.run().approved_workspace_plan_path(&destination)?;
        let before = fs::read(&snapshot)?;
        let error = open_activity_run(&destination, &"f".repeat(64))
            .err()
            .expect("A different batch identity must be rejected");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        let run = open_activity_run(&destination, approval.run().saved_plan_sha256().unwrap())?;
        assert_eq!(run.catalog_count(), 2);
        assert_eq!(fs::read(snapshot)?, before);
        Ok(())
    }

    #[test]
    fn recovery_review_counts_failed_remaining_and_blocked_rows_separately() -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let (approval, preferences, destination) = fixture(owned.path())?;
        let run = approval.run();
        let mut status = run.workspace_status(&destination)?;
        let outcomes = [
            RowOutcome::Verified,
            RowOutcome::Failed,
            RowOutcome::Failed,
            RowOutcome::Unresolved,
            RowOutcome::Pending,
            RowOutcome::Stopped,
            RowOutcome::NeedsReview,
            RowOutcome::Skipped,
        ];
        for (row, outcome) in status.rows.iter_mut().zip(outcomes) {
            row.outcome = outcome;
        }
        status.rows[2].failure_kind = Some(RecoveryFailure::RestartPartial);
        let failed = review_recovery(
            run,
            &destination,
            &status,
            &preferences,
            BatchRecoveryKind::Failed,
        )?;
        assert_eq!(failed.runnable, [2]);
        assert_eq!(
            (failed.blocked, failed.restart_partial, failed.no_source),
            (1, 1, 0)
        );
        let remaining = review_recovery(
            run,
            &destination,
            &status,
            &preferences,
            BatchRecoveryKind::Remaining,
        )?;
        assert_eq!(remaining.runnable, [2, 5, 6]);
        assert_eq!(
            (
                remaining.blocked,
                remaining.restart_partial,
                remaining.no_source,
                remaining.verified
            ),
            (3, 1, 1, 1)
        );
        let mut disabled = preferences;
        disabled.set_enabled(SourceId::InternetArchiveItems, false);
        let review = review_recovery(
            run,
            &destination,
            &status,
            &disabled,
            BatchRecoveryKind::Remaining,
        )?;
        assert!(review.runnable.is_empty());
        assert_eq!(review.blocked, 6);
        Ok(())
    }

    #[test]
    fn accepted_recovery_rechecks_the_reviewed_scope_without_starting_a_transfer() -> io::Result<()>
    {
        let owned = tempfile::tempdir()?;
        let (approval, preferences, destination) = fixture(owned.path())?;
        let status = approval.run().workspace_status(&destination)?;
        let mut review = review_recovery(
            approval.run(),
            &destination,
            &status,
            &preferences,
            BatchRecoveryKind::Remaining,
        )?;
        review.runnable.remove(0);
        let plan_path = approval.run().approved_workspace_plan_path(&destination)?;
        let workspace = plan_path.parent().unwrap();
        let before = fs::read_dir(workspace)?.count();
        let execution = execute_recovery(
            review,
            approval.review(),
            &preferences,
            &AtomicBool::new(false),
            &mut ActivityWriter::default(),
            BatchAttempt {
                operation: 1,
                sharing: None,
            },
            |_| panic!("A changed retry scope must not execute"),
        );
        assert!(
            execution
                .result
                .unwrap_err()
                .to_string()
                .contains("changed after review")
        );
        assert_eq!(
            execution.changed_review.unwrap().runnable,
            [1, 2, 3, 5, 6, 7]
        );
        assert_eq!(fs::read_dir(workspace)?.count(), before);
        Ok(())
    }
}
