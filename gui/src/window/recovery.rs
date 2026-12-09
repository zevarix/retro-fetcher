use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use gpui_base::StyledExt;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::{
    CompletedTorrent, DownloadReporter, DownloadSelection, RecoveryFailure, RowOutcome, Session,
    SourceReview, WorkspaceRow, WorkspaceStatus,
};

use crate::review::display_text;

use super::{FetcherWindow, Work, input_path};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum DownloadAction {
    Batch,
    RetryRow(usize),
    RestartPartial(usize),
}

impl DownloadAction {
    pub(super) fn running_label(self) -> &'static str {
        match self {
            Self::Batch => "Downloading and verifying",
            Self::RetryRow(_) => "Retrying selected row",
            Self::RestartPartial(_) => "Restarting selected partial transfer",
        }
    }

    pub(super) fn finished_label(self) -> &'static str {
        match self {
            Self::Batch => "Download finished",
            Self::RetryRow(_) => "Row retry finished",
            Self::RestartPartial(_) => "Partial transfer restart finished",
        }
    }
}

pub(super) struct WorkspaceReview {
    pub(super) folder: PathBuf,
    pub(super) status: WorkspaceStatus,
}

impl WorkspaceReview {
    pub(super) fn row(&self, plan_index: usize) -> Option<&WorkspaceRow> {
        // Use the plan index. The display page can also contain non-ROM warnings.
        self.status
            .rows
            .get(plan_index)
            .filter(|row| row.row.checked_sub(1) == Some(plan_index))
    }
}

impl FetcherWindow {
    pub(super) fn set_workspace_error(&mut self, error: String, cx: &App) {
        self.workspace_error = Some((input_path(&self.workspace, cx), error));
    }

    pub(super) fn browse_workspace(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.picker_open = true;
        let folder = input_path(&self.workspace, cx);
        let receiver =
            crate::picker::open(cx, crate::picker::OpenKind::Workspace, folder.as_deref());
        let window = self.window;
        self._picker_task = Some(cx.spawn(async move |this, cx| {
            let selection = receiver.await;
            let _ = this.update(cx, |this, cx| {
                this.picker_open = false;
                match selection {
                    Ok(Some(folder)) => {
                        if let Some(path) = folder.to_str() {
                            let _ = window.update(cx, |_, window, cx| {
                                this.workspace.update(cx, |input, cx| {
                                    input.set_value(path.to_owned(), window, cx);
                                });
                            });
                        } else {
                            this.set_workspace_error(
                                "Choose a location with a path the app can display.".into(),
                                cx,
                            );
                        }
                    }
                    Err(error) => this.set_workspace_error(error.to_string(), cx),
                    Ok(None) => {}
                }
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
        self.sync_catalog_browser(cx);
        cx.notify();
    }

    pub(super) fn open_approved_workspace(&mut self, cx: &mut Context<Self>) {
        if let Some(folder) = input_path(&self.workspace, cx) {
            self.open_download_workspace_path(folder, cx);
        }
    }

    pub(super) fn check_workspace(&mut self, cx: &mut Context<Self>) {
        if !self.session.as_ref().is_some_and(Session::can_download) {
            return;
        }
        let Some(folder) = input_path(&self.workspace, cx) else {
            return;
        };
        // The session worker reads the workspace after explicit checks and transfers.
        self.run_session(Work::CheckWorkspace(folder), cx, |_, _| Ok(()));
    }

    pub(super) fn current_workspace_review(&self, cx: &App) -> Option<&WorkspaceReview> {
        let folder = input_path(&self.workspace, cx)?;
        self.workspace_review
            .as_ref()
            .filter(|review| review.folder == folder)
    }

    pub(super) fn clear_workspace_review(&mut self) {
        self.workspace_review = None;
        self.restart_review = None;
    }

    pub(super) fn set_workspace_review(&mut self, review: io::Result<WorkspaceReview>, cx: &App) {
        self.clear_workspace_review();
        match review {
            Ok(review) if input_path(&self.workspace, cx).as_ref() == Some(&review.folder) => {
                self.workspace_review = Some(review);
            }
            Err(error) if self.error.is_none() => {
                self.error = Some(format!("Could not read workspace outcomes. {error}"));
            }
            _ => {}
        }
    }

    pub(super) fn start_transfer(
        &mut self,
        folder: PathBuf,
        action: DownloadAction,
        cx: &mut Context<Self>,
    ) {
        if !self.require_selected_catalog(cx) {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let download_folder = folder.clone();
        let download_stop = Arc::clone(&stop);
        let preferences = self.preferences.clone();
        let restart = self.restart_review.take();
        let row = match action {
            DownloadAction::Batch => None,
            DownloadAction::RetryRow(row) | DownloadAction::RestartPartial(row) => Some(row),
        };
        let review = self
            .session
            .as_ref()
            .map(|session| {
                session
                    .proposed_torrent_sharing(row)
                    .into_iter()
                    .map(|payload| (payload.info_hash.clone(), payload))
                    .collect::<std::collections::HashMap<_, _>>()
            })
            .unwrap_or_default();
        let share = if self.sharing_enabled() && !review.is_empty() {
            self.apply_sharing_settings(cx);
            self.sharing_runtime.clone()
        } else {
            None
        };
        let storage_readers = self
            .sharing_runtime
            .as_ref()
            .and_then(|runtime| runtime.cache_reader_lease());
        let legacy_plan_path = self.saved_plan_path.clone();
        self.run_session(
            Work::Download {
                folder,
                stop,
                action,
            },
            cx,
            move |session, output| {
                let (sharing_workspace, workspace_plan_path) = match action {
                    DownloadAction::Batch => session.approve_download_destination_with_stop(
                        &download_folder,
                        &preferences,
                        &download_stop,
                    )?,
                    _ => (
                        session.download_workspace_path_for_run(&download_folder)?,
                        session.approved_workspace_plan_path(&download_folder)?,
                    ),
                };
                let share = share.zip(workspace_plan_path.or(legacy_plan_path));
                let fingerprint = session.saved_plan_sha256();
                let selection = match action {
                    DownloadAction::Batch => DownloadSelection::All,
                    DownloadAction::RetryRow(row) => DownloadSelection::RetryRow(row),
                    DownloadAction::RestartPartial(_) => {
                        DownloadSelection::RestartPartial(Box::new(restart.ok_or_else(|| {
                            io::Error::other("Review the partial transfer before restarting")
                        })?))
                    }
                };
                let progress = output.clone();
                let mut diagnostics = output.clone();
                let mut on_torrent_completed = |completed: CompletedTorrent| {
                    if let Some(((sharing, plan), fingerprint)) = share.as_ref().zip(fingerprint)
                        && let Some(review) = review.get(&completed.info_hash)
                        && let Err(error) = sharing.register_verified(
                            plan,
                            fingerprint,
                            &sharing_workspace,
                            review,
                            completed,
                        )
                    {
                        use std::io::Write;
                        let _ =
                            writeln!(&mut diagnostics, "Torrent sharing could not start. {error}");
                    }
                };
                session.download_observed(
                    &download_folder,
                    &preferences,
                    selection,
                    &download_stop,
                    DownloadReporter {
                        output,
                        on_torrent_completed: share.is_some().then_some(&mut on_torrent_completed),
                        on_progress: Some(&mut |event| progress.report_download(event)),
                        storage_readers,
                    },
                )
            },
        );
    }

    fn selected_recovery_action(&self, cx: &App) -> Option<(&WorkspaceReview, DownloadAction)> {
        if self.busy()
            || !self.preferences_ready()
            || !self.session.as_ref().is_some_and(Session::can_download)
        {
            return None;
        }
        let entry = self
            .table
            .read(cx)
            .delegate()
            .rows
            .get(self.selected_row?)?;
        if entry.skipped || entry.source_review == Some(SourceReview::Disabled) {
            return None;
        }
        let review = self.current_workspace_review(cx)?;
        Some((review, recovery_action(review.row(entry.index?)?)?))
    }

    fn review_partial_restart(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some((review, DownloadAction::RestartPartial(selected))) =
            self.selected_recovery_action(cx)
        else {
            return;
        };
        if selected != row {
            return;
        }
        let Some(session) = &self.session else { return };
        match session.review_partial_restart(&review.folder, row) {
            Ok(approval) => self.restart_review = Some(approval),
            Err(error) => self.error = Some(error.to_string()),
        }
        cx.notify();
    }

    fn run_row_recovery(&mut self, requested: DownloadAction, cx: &mut Context<Self>) {
        let Some((review, current_action)) = self.selected_recovery_action(cx) else {
            return;
        };
        if current_action != requested
            || matches!(requested, DownloadAction::RestartPartial(row) if self.restart_review.as_ref().is_none_or(|review| review.row() != row))
        {
            return;
        }
        self.start_transfer(review.folder.clone(), requested, cx);
    }

    pub(super) fn render_workspace_row(
        &self,
        row: &WorkspaceRow,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let number = row.row;
        let action = self.selected_recovery_action(cx).map(|(_, action)| action);
        let reviewed_bytes = self
            .restart_review
            .as_ref()
            .filter(|review| review.row() == number)
            .map(|review| review.bytes());
        let reviewing_restart =
            action == Some(DownloadAction::RestartPartial(number)) && reviewed_bytes.is_some();
        let recovery_button = match action {
            Some(DownloadAction::RetryRow(number)) => Some(
                Button::new("retry-selected-row")
                    .small()
                    .label("Retry row")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.run_row_recovery(DownloadAction::RetryRow(number), cx);
                    })),
            ),
            Some(DownloadAction::RestartPartial(number)) if !reviewing_restart => Some(
                Button::new("review-partial-restart")
                    .small()
                    .label("Review partial restart…")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.review_partial_restart(number, cx);
                    })),
            ),
            _ => None,
        };
        let replacement_hint = if self.is_archive_review(cx) {
            "Review a replacement URL, then approve and save the new plan."
        } else {
            "Use Compare candidates to review a replacement, then approve and save the new plan."
        };
        v_flex()
            .gap_1()
            .pt_1()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().min_w_0().font_bold().child(format!(
                        "Row {number} · Last outcome · {}",
                        row.outcome.label(),
                    )))
                    .when_some(recovery_button, |line, button| line.child(button)),
            )
            .when_some(transfer_bytes(row), |view, bytes| {
                view.child(div().child(bytes))
            })
            .when_some(row.failure_kind, |view, failure| {
                view.child(div().font_bold().child(failure.label()))
            })
            .when_some(row.detail.as_deref(), |view, detail| {
                view.child(div().line_clamp(3).child(display_text(detail)))
            })
            .when(
                row.failure_kind == Some(RecoveryFailure::RateLimited),
                |view| {
                    view.child(
                        div().child("Wait for the server’s suggested retry time before retrying."),
                    )
                },
            )
            .when(
                matches!(
                    row.failure_kind,
                    Some(RecoveryFailure::Unavailable | RecoveryFailure::Verification)
                ),
                |view| view.child(div().child(replacement_hint)),
            )
            .when(reviewing_restart, |view| {
                let notice = format!(
                    "Discard the {}-byte partial and download from the approved source. \
                    Other rows may share the staged transfer. Verified output is preserved.",
                    reviewed_bytes.unwrap_or_default()
                );
                view.child(div().child(notice)).child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("cancel-partial-restart")
                                .small()
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.restart_review = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("confirm-partial-restart")
                                .small()
                                .danger()
                                .label("Discard partial & restart")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.run_row_recovery(
                                        DownloadAction::RestartPartial(number),
                                        cx,
                                    );
                                })),
                        ),
                )
            })
    }
}

fn transfer_bytes(row: &WorkspaceRow) -> Option<String> {
    match (row.bytes_downloaded, row.total_bytes) {
        (Some(bytes), Some(total)) => Some(format!("{bytes} of {total} transfer bytes recorded")),
        (Some(bytes), None) => Some(format!("{bytes} transfer bytes recorded")),
        (None, Some(total)) => Some(format!("{total} expected transfer bytes")),
        (None, None) => None,
    }
}

fn recovery_action(row: &WorkspaceRow) -> Option<DownloadAction> {
    match (row.outcome, row.failure_kind) {
        (RowOutcome::Failed, Some(RecoveryFailure::RestartPartial)) => {
            Some(DownloadAction::RestartPartial(row.row))
        }
        (RowOutcome::Stopped, _)
        | (RowOutcome::Failed, Some(RecoveryFailure::Retryable | RecoveryFailure::RateLimited)) => {
            Some(DownloadAction::RetryRow(row.row))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DownloadAction, PathBuf, RecoveryFailure, RowOutcome, WorkspaceReview, WorkspaceRow,
        WorkspaceStatus, recovery_action,
    };

    fn row(row: usize, outcome: RowOutcome, failure_kind: Option<RecoveryFailure>) -> WorkspaceRow {
        WorkspaceRow {
            row,
            origin: None,
            outcome,
            bytes_downloaded: None,
            total_bytes: None,
            failure_kind,
            torrent_diagnostics: None,
            detail: None,
        }
    }

    #[test]
    fn selected_row_uses_plan_index_and_matching_history_number() {
        let review = WorkspaceReview {
            folder: PathBuf::from("workspace"),
            status: WorkspaceStatus {
                rows: vec![
                    row(1, RowOutcome::AlreadyVerified, None),
                    row(2, RowOutcome::Stopped, None),
                    row(4, RowOutcome::Failed, Some(RecoveryFailure::RestartPartial)),
                ],
            },
        };
        assert_eq!(
            review.row(0).map(|row| row.outcome),
            Some(RowOutcome::AlreadyVerified)
        );
        assert_eq!(
            review.row(1).and_then(recovery_action),
            Some(DownloadAction::RetryRow(2))
        );
        assert!(review.row(2).is_none());
    }

    #[test]
    fn only_recoverable_rows_offer_transfer_actions() {
        let cases = [
            (
                row(1, RowOutcome::Failed, Some(RecoveryFailure::Retryable)),
                Some(DownloadAction::RetryRow(1)),
            ),
            (
                row(2, RowOutcome::Failed, Some(RecoveryFailure::RateLimited)),
                Some(DownloadAction::RetryRow(2)),
            ),
            (
                row(3, RowOutcome::Failed, Some(RecoveryFailure::RestartPartial)),
                Some(DownloadAction::RestartPartial(3)),
            ),
            (
                row(4, RowOutcome::Failed, Some(RecoveryFailure::Unavailable)),
                None,
            ),
            (
                row(
                    5,
                    RowOutcome::NeedsReview,
                    Some(RecoveryFailure::Verification),
                ),
                None,
            ),
            (row(6, RowOutcome::Verified, None), None),
            (row(7, RowOutcome::Pending, None), None),
        ];
        for (row, expected) in cases {
            assert_eq!(recovery_action(&row), expected, "row {}", row.row);
        }
    }
}
