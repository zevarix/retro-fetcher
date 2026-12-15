//! Recovery follows the frozen workspace identity, independently of the draft.
use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::*;
use retro_fetcher::application::{
    BatchRetryReview, BatchRun, BatchSharingChoice, CompletedTorrent, DesktopSharing,
    DesktopSharingSettings, DownloadProgress, DownloadReporter, DownloadSelection,
    PartialRestartReview, RecoveryFailure, RowOutcome, SourcePreferences, WorkspaceStatus,
    list_download_runs,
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
    Restart(usize),
}

impl BatchRecoveryKind {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Failed => "Retry failed",
            Self::Remaining => "Retry remaining",
            Self::Restart(_) => "Discard partial & restart",
        }
    }

    fn includes(self, outcome: RowOutcome) -> bool {
        match self {
            Self::Failed | Self::Restart(_) => outcome == RowOutcome::Failed,
            Self::Remaining => !matches!(
                outcome,
                RowOutcome::Verified | RowOutcome::AlreadyVerified | RowOutcome::Skipped
            ),
        }
    }
}

/// Describe the exact frozen ordinals, compacting contiguous runs in large archives.
fn component_numbers(rows: impl Iterator<Item = usize>) -> String {
    let mut groups = Vec::new();
    let mut rows = rows.peekable();
    while let Some(start) = rows.next() {
        let mut end = start;
        while rows
            .next_if(|next| end.checked_add(1) == Some(*next))
            .is_some()
        {
            end += 1;
        }
        groups.push(if end == start {
            start.to_string()
        } else {
            format!("{start}–{end}")
        });
    }
    groups.join(", ")
}

pub(super) struct PartialRestart {
    pub(super) approval: Box<PartialRestartReview>,
    pub(super) other_rows: String,
}

pub(super) struct BatchRecoveryReview {
    pub(super) restart: Option<PartialRestart>,
    pub(super) first_restart: Option<usize>,
    pub(super) kind: BatchRecoveryKind,
    pub(super) runnable: Vec<usize>,
    pub(super) blocked: usize,
    pub(super) restart_partial: usize,
    pub(super) verified: usize,
    pub(super) no_source: usize,
    pub(super) folder: PathBuf,
    pub(super) fingerprint: String,
    preferences: SourcePreferences,
    retry: Option<BatchRetryReview>,
}

impl BatchRecoveryReview {
    fn prepare_retry(&mut self, run: &BatchRun) -> io::Result<()> {
        if self.restart.is_none() && !self.runnable.is_empty() {
            self.retry = Some(run.review_desktop_retry(
                &self.folder,
                &self.preferences,
                self.runnable.clone(),
            )?);
        }
        Ok(())
    }

    pub(super) fn sharing_choice(&self) -> Option<BatchSharingChoice> {
        self.retry.as_ref().map(BatchRetryReview::choice)
    }

    pub(super) fn sharing_label(&self) -> &'static str {
        match self.sharing_choice() {
            Some(BatchSharingChoice::ShareVerified) => "Sharing On",
            None if self.restart.is_some() => "Sharing Off (HTTP partial restart)",
            Some(BatchSharingChoice::DownloadOnly) => "Sharing Off · Download only",
            None => "No retry available",
        }
    }

    fn matches(&self, run: &BatchRunResult) -> bool {
        self.folder == run.folder && self.fingerprint == run.fingerprint
    }
}

pub(super) fn open_activity_run(folder: &Path, expected_fingerprint: &str) -> io::Result<BatchRun> {
    let mut matching = list_download_runs(folder)?
        .into_iter()
        .filter(|run| run.plan_sha256 == expected_fingerprint);
    let saved = matching.next()
        .ok_or_else(|| io::Error::new(
            io::ErrorKind::InvalidInput,
            "This folder no longer contains the batch shown in Activity. Reopen its saved workspace.",
        ))?;
    if matching.next().is_some() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "This folder contains duplicate recovery histories for the same review. Restore one unambiguous saved history before resuming.",
        ));
    }
    let (run, _) = BatchRun::open_workspace_run(folder, &saved.run_id)?;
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
        restart: None,
        first_restart: None,
        verified: 0,
        no_source: 0,
        folder: folder.to_owned(),
        fingerprint: run
            .saved_plan_sha256()
            .ok_or_else(|| io::Error::other("The batch has no saved identity"))?
            .to_owned(),
        preferences: preferences.clone(),
        retry: None,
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
        if let BatchRecoveryKind::Restart(selected) = kind {
            if selected != row.row {
                continue;
            }
            if current.outcome != RowOutcome::Failed
                || current.failure_kind != Some(RecoveryFailure::RestartPartial)
                || row.outcome != RowOutcome::Pending
            {
                return Err(io::Error::other(
                    "This component no longer needs a partial restart. Reopen the saved run.",
                ));
            }
            if let Some(reason) = row.source_review(preferences) {
                return Err(io::Error::other(reason.reason()));
            }
            let approval = run.review_partial_restart(folder, selected)?;
            let other_rows = component_numbers(
                rows.iter()
                    .filter(|other| other.row != selected && row.shares_transfer_with(other))
                    .map(|other| other.row),
            );
            review.restart = Some(PartialRestart {
                approval: Box::new(approval),
                other_rows,
            });
            review.runnable.push(selected);
            continue;
        }
        if !kind.includes(current.outcome) {
            continue;
        }
        let no_source = row.provider.is_none();
        let restart = current.failure_kind == Some(RecoveryFailure::RestartPartial);
        if restart && current.outcome == RowOutcome::Failed && row.outcome == RowOutcome::Pending {
            review.first_restart.get_or_insert(row.row);
        }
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
    if matches!(kind, BatchRecoveryKind::Restart(_)) && review.restart.is_none() {
        return Err(io::Error::other(
            "This component is missing from the saved run.",
        ));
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
        if let BatchRecoveryKind::Restart(number) = kind
            && (self.batch_flow.queue.identity()
                != Some((last.folder.as_path(), last.fingerprint.as_str()))
                || !self
                    .batch_flow
                    .queue
                    .row(number)
                    .is_some_and(|row| row.failure_kind == Some(RecoveryFailure::RestartPartial)))
        {
            return;
        }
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
        self.show_activity_retry_review();
        let output = self.begin(Work::CheckWorkspace(folder.clone()), cx);
        self.refresh_activity_page(cx);
        let preferences = self.preferences.clone();
        let worker_folder = folder.clone();
        let worker_fingerprint = fingerprint.clone();
        let job = cx.background_spawn(async move {
            let run = open_activity_run(&worker_folder, &worker_fingerprint)?;
            let status = run.workspace_status(&worker_folder)?;
            let mut review = review_recovery(&run, &worker_folder, &status, &preferences, kind)?;
            review.prepare_retry(&run)?;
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
                            this.status = if let BatchRecoveryKind::Restart(row) = kind {
                                this.activity_details_scroll.set_offset(Point::default());
                                format!("Review partial restart for component {row}")
                            } else {
                                format!(
                                    "{}: {} ready, {} blocked",
                                    kind.label(),
                                    review.runnable.len(),
                                    review.blocked
                                )
                            };
                            this.show_activity_retry_review();
                            this.activity_page = 0;
                            this.select_activity_row(review.runnable.first().copied());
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
        // Partial restart applies only to one HTTP transfer. Other components'
        // torrent sessions are outside this approval.
        let sharing = match if review.restart.is_some() {
            Ok(None)
        } else {
            self.recovery_sharing(&batch_review, &review)
        } {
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
        let storage_readers = self
            .sharing_runtime
            .as_ref()
            .and_then(|runtime| runtime.cache_reader_lease());
        let preferences = self.preferences.clone();
        let mut writer = output.clone();
        let progress = writer.clone();
        let job = cx.background_spawn(async move {
            execute_recovery(
                review,
                batch_review,
                &preferences,
                &stopped,
                &mut writer,
                BatchAttempt {
                    operation,
                    sharing,
                    storage_readers,
                },
                |event| progress.report_download(event),
            )
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let execution = job.await;
            let _ = this.update(cx, |this, cx| {
                if !this.batch_flow.is_current(operation) {
                    return;
                }
                let Some(Work::Download { stop, .. }) = this.finish(&output) else {
                    return;
                };
                this.batch_flow.finish_operation(operation);
                let phase = phase_for_result(&execution.result);
                let refresh_handoff = execution.saved.is_some();
                if let Some(saved) = execution.saved {
                    if let Some(choice) = execution.saved_choice {
                        this.sync_saved_batch_choice(&saved, choice, cx);
                    }
                    this.batch_flow.last_run = Some(saved);
                }
                if let Some(activity) = &mut this.batch_flow.activity {
                    activity.phase = phase;
                }
                if let Some(review) = &execution.changed_review {
                    this.show_activity_retry_review();
                    this.activity_page = 0;
                    this.select_activity_row(review.runnable.first().copied());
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
                cx.notify();
            });
        }));
    }

    pub(super) fn retry_sharing_available(&self) -> bool {
        self.batch_flow
            .last_run
            .as_ref()
            .is_some_and(|run| !run.review.sharing.is_empty())
            && self.preferences.is_enabled(SourceId::BitTorrentMagnet)
            && self
                .sharing_runtime
                .as_ref()
                .is_some_and(|runtime| !runtime.is_closed())
    }

    pub(super) fn set_retry_download_only(&mut self, download_only: bool, cx: &mut Context<Self>) {
        if self.busy() || (!download_only && !self.retry_sharing_available()) {
            return;
        }
        if let Some(retry) = self
            .batch_flow
            .recovery
            .as_mut()
            .and_then(|review| review.retry.as_mut())
        {
            retry.set_sharing_choice(if download_only {
                BatchSharingChoice::DownloadOnly
            } else {
                BatchSharingChoice::ShareVerified
            });
            self.batch_flow.recovery_error = None;
            cx.notify();
        }
    }

    fn recovery_sharing(
        &self,
        batch: &BatchReview,
        review: &BatchRecoveryReview,
    ) -> io::Result<Option<DesktopSharing>> {
        match review.sharing_choice() {
            Some(BatchSharingChoice::DownloadOnly) => return Ok(None),
            Some(BatchSharingChoice::ShareVerified) if !batch.sharing.is_empty() => {}
            _ => {
                return Err(io::Error::other(
                    "Review the retry and its sharing choice again.",
                ));
            }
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
    saved_choice: Option<BatchSharingChoice>,
}

fn execute_recovery(
    mut review: BatchRecoveryReview,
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
                saved_choice: None,
            };
        }
    };
    let mut changed_review = None;
    let mut seeded = false;
    let mut qualified_handoff = None;
    let mut result = (|| {
        check_stopped(stopped)?;
        let status = run.workspace_status(&review.folder)?;
        // Never refresh a destructive approval on the user's behalf. The core
        // checks the captured file handles and marker under the run lock.
        let partial = if let BatchRecoveryKind::Restart(row) = review.kind {
            let restart = review
                .restart
                .take()
                .ok_or_else(|| io::Error::other("Review the partial transfer again."))?;
            if restart.approval.row() != row
                || review.runnable != [row]
                || review.preferences != *preferences
                || review.retry.is_some()
                || attempt.sharing.is_some()
                || !status.rows.iter().any(|r| {
                    r.row == row
                        && r.outcome == RowOutcome::Failed
                        && r.failure_kind == Some(RecoveryFailure::RestartPartial)
                })
            {
                return Err(io::Error::other(
                    "The selected transfer changed. Review the partial restart again.",
                ));
            }
            Some(restart.approval)
        } else {
            let mut current =
                review_recovery(&run, &review.folder, &status, preferences, review.kind)?;
            if current.runnable != review.runnable || current.preferences != review.preferences {
                current.prepare_retry(&run)?;
                changed_review = Some(current);
            }
            None
        };
        let scope_changed = changed_review.is_some();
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
            seed.with_selection(&review.runnable)?
        });
        seeded = true;
        // Do not expand or silently change the accepted scope after its review.
        if scope_changed {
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
        let reporter = DownloadReporter {
            output,
            on_torrent_completed: attempt
                .sharing
                .as_ref()
                .map(|_| &mut completed as &mut dyn FnMut(CompletedTorrent)),
            on_progress: Some(&mut report),
            storage_readers: attempt.storage_readers.clone(),
        };
        if let Some(partial) = partial {
            return run.download_observed(
                &review.folder,
                preferences,
                DownloadSelection::RestartPartial(partial),
                stopped,
                reporter,
            );
        }
        let retry = review
            .retry
            .take()
            .ok_or_else(|| io::Error::other("Review the retry again."))?;
        if retry.rows() != review.runnable.as_slice() {
            return Err(io::Error::other("The reviewed retry rows changed."));
        }
        run.retry_desktop_observed(&review.folder, preferences, retry, stopped, reporter)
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
    let saved_choice = run.saved_sharing_choice(&review.folder).ok().flatten();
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
        saved_choice,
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
    fn partial_restart_reviews_one_row_and_identifies_its_shared_transfer() -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let (approval, preferences, destination) = fixture(owned.path())?;
        let run = approval.run();
        let mut status = run.workspace_status(&destination)?;
        let target = BatchRecoveryKind::Restart(5);
        let check =
            |status: &_, prefs: &_| review_recovery(run, &destination, status, prefs, target);
        assert!(check(&status, &preferences).is_err());
        status.rows[4].outcome = RowOutcome::Failed;
        status.rows[4].failure_kind = Some(RecoveryFailure::RestartPartial);
        let folder = run
            .approved_workspace_plan_path(&destination)?
            .with_file_name("downloads");
        fs::create_dir_all(&folder)?;
        fs::write(
            folder.with_file_name("reviewed-plan.sha256"),
            run.saved_plan_sha256().unwrap(),
        )?;
        // The approved Internet Archive locator for shared.bin in fixture().
        const KEY: &str = "cbde515db7b7882c242a89066ca90589942bfb06f9c2e58ab03fe561c1a37550";
        fs::write(folder.join(format!("{KEY}.part")), b"a")?;
        let marker = folder.join(format!("{KEY}.resume.json"));
        fs::write(&marker, b"{}")?;
        assert!(check(&status, &preferences).is_err());
        fs::write(&marker, format!(r#"{{"key":"{KEY}"}}"#))?;
        let mut review = check(&status, &preferences)?;
        assert_eq!(review.runnable, [5]);
        review.prepare_retry(run)?;
        assert!(review.sharing_choice().is_none());
        assert_eq!(review.sharing_label(), "Sharing Off (HTTP partial restart)");
        let restart = review.restart.unwrap();
        assert_eq!(restart.approval.row(), 5);
        assert_eq!(restart.approval.bytes(), 1);
        assert_eq!(restart.other_rows, "1–3, 6–7");
        let mut disabled = preferences.clone();
        disabled.set_enabled(SourceId::InternetArchiveItems, false);
        assert!(check(&status, &disabled).is_err());
        status.rows[4].outcome = RowOutcome::Verified;
        assert!(check(&status, &preferences).is_err());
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
    fn accepted_recovery_uses_the_reviewed_download_only_choice() -> io::Result<()> {
        use retro_fetcher::application::BatchSharingChoice;

        let owned = tempfile::tempdir()?;
        let (approval, preferences, destination) = fixture(owned.path())?;
        let run = approval.run();
        let snapshot = run.approved_workspace_plan_path(&destination)?;
        let workspace = snapshot.parent().unwrap();
        let original_plan = fs::read(&snapshot)?;
        fs::write(
            workspace.join("reviewed-plan.sha256"),
            run.saved_plan_sha256().unwrap(),
        )?;
        // Existing files are verified by the production worker; no source is contacted.
        for (set, rows) in [(1, [1, 2, 3]), (2, [5, 6, 7])] {
            let directory = workspace
                .join("verified")
                .join(format!("{set:06}-Owned set"));
            fs::create_dir_all(&directory)?;
            for row in rows {
                fs::write(directory.join(format!("row-{row}.bin")), b"abc")?;
            }
        }
        let status = run.workspace_status(&destination)?;
        let mut review = review_recovery(
            run,
            &destination,
            &status,
            &preferences,
            BatchRecoveryKind::Remaining,
        )?;
        review.prepare_retry(run)?;
        assert_eq!(
            review.sharing_choice(),
            Some(BatchSharingChoice::DownloadOnly)
        );
        assert_eq!(run.saved_sharing_choice(&destination)?, None);
        let execution = execute_recovery(
            review,
            approval.review(),
            &preferences,
            &AtomicBool::new(false),
            &mut ActivityWriter::default(),
            BatchAttempt {
                operation: 1,
                sharing: None,
                storage_readers: None,
            },
            |_| {},
        );
        execution.result?;
        assert_eq!(
            execution.saved_choice,
            Some(BatchSharingChoice::DownloadOnly)
        );
        let saved = execution.saved.unwrap();
        assert_eq!(
            saved
                .status?
                .rows
                .iter()
                .filter(|row| matches!(
                    row.outcome,
                    RowOutcome::Verified | RowOutcome::AlreadyVerified
                ))
                .count(),
            6
        );
        assert_eq!(
            run.saved_sharing_choice(&destination)?,
            Some(BatchSharingChoice::DownloadOnly)
        );
        assert_eq!(fs::read(&snapshot)?, original_plan);
        for row in [1, 2, 3, 5, 6, 7] {
            assert_eq!(
                fs::read(destination.join(format!("row-{row}.bin")))?,
                b"abc"
            );
        }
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
                storage_readers: None,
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
