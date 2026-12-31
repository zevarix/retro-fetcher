//! Unified batch Activity presentation over the frozen run projection.
//!
//! Search, selection and the table entity survive progress ticks. Recovery and
//! Handoff actions still go through their existing exact-run coordinators.

use std::time::Instant;

use gpui_base::{ElementExt as _, InteractiveElementExt as _, Scrollbar, ScrollbarMode, StyledExt};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::table::DataTable;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::{
    BatchSharingChoice, CatalogId, RecoveryFailure, StoragePhase, TorrentFailureDiagnostics,
    TorrentShareState,
};

use crate::activity::queue::QueueCounts;
use crate::activity::{DownloadPhase, QueueFilter, QueuePhase, QueueRowView};
use crate::activity_table::{ACTIVITY_PAGE_SIZE, phase_badge};
use crate::review::display_text;
use crate::table_controls::{AccessibleMenu, TableSort};

use super::batch::count_label;
use super::batch_recovery::{BatchRecoveryKind, BatchRecoveryReview, PartialRestart};
use super::document::full_text_tooltip;
use super::download_activity::{self, clock, format_bytes};
use super::plan_overview::{plan_background, plan_card};
use super::presentation::{compact_technical, grouped, selected_filter, technical};
use super::sharing::{SharingPayload, SharingState, SharingTorrent};
use super::{
    FetcherWindow, Section, Work, has_more_below, sharing, sharing_payload, torrent_activity,
};

::gpui::actions!(activity, [EnterActivityPanel]);

const TAB_STRIP_CONTEXT: &str = "ActivityTabStrip";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ActivityTab {
    #[default]
    Components,
    Diagnostics,
    Sharing,
}

impl ActivityTab {
    const ALL: [Self; 3] = [Self::Components, Self::Diagnostics, Self::Sharing];

    fn index(self) -> usize {
        match self {
            Self::Components => 0,
            Self::Diagnostics => 1,
            Self::Sharing => 2,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Components => "Components",
            Self::Diagnostics => "Diagnostics",
            Self::Sharing => "Torrent sharing",
        }
    }

    fn selector(self) -> &'static str {
        match self {
            Self::Components => "activity-components-tab",
            Self::Diagnostics => "activity-diagnostics-tab",
            Self::Sharing => "activity-sharing-tab",
        }
    }
}

#[derive(Clone, Copy)]
enum DetailFocus {
    Opened,
    Closed,
    Removed,
}

pub(super) struct ActivityFocus {
    roots: [FocusHandle; 3],
    anchors: [Option<WeakFocusHandle>; 3],
    empty_table: FocusHandle,
    details: FocusHandle,
    close: FocusHandle,
    pending: Option<DetailFocus>,
    _subscriptions: [Subscription; 3],
}

impl ActivityFocus {
    pub(super) fn new(window: &mut Window, cx: &mut Context<FetcherWindow>) -> Self {
        let roots =
            ActivityTab::ALL.map(|tab| cx.focus_handle().tab_stop(tab != ActivityTab::Components));
        let subscriptions = [0, 1, 2].map(|index| {
            cx.on_focus_out(&roots[index], window, move |view, event, _, _| {
                view.activity_focus.anchors[index] = Some(event.blurred);
            })
        });
        Self {
            roots,
            anchors: Default::default(),
            empty_table: cx.focus_handle().tab_stop(false),
            details: cx.focus_handle(),
            close: cx.focus_handle(),
            pending: None,
            _subscriptions: subscriptions,
        }
    }
}

impl FetcherWindow {
    pub(crate) fn bind_activity_keys(cx: &mut App) {
        cx.bind_keys([KeyBinding::new(
            "tab",
            EnterActivityPanel,
            Some(TAB_STRIP_CONTEXT),
        )]);
    }

    pub(super) fn select_activity_tab(
        &mut self,
        tab: ActivityTab,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activity_tab = tab;
        self.activity_focus.pending = None;
        cx.notify();
    }

    pub(super) fn set_activity_details_open(
        &mut self,
        open: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.activity_details_open == open || (open && self.activity_component(cx).is_none()) {
            return;
        }
        self.activity_details_open = open;
        self.activity_focus.pending = Some(if open {
            DetailFocus::Opened
        } else {
            DetailFocus::Closed
        });
        cx.notify();
    }

    pub(super) fn select_activity_row(&mut self, selected: Option<usize>) {
        if self.activity_selected_row != selected {
            self.activity_selected_row = selected;
            self.dismiss_activity_details();
            self.activity_details_scroll.set_offset(Point::default());
        }
    }

    fn dismiss_activity_details(&mut self) {
        if self.activity_details_open {
            self.activity_details_open = false;
            self.activity_focus.pending = Some(DetailFocus::Removed);
        }
    }

    pub(super) fn show_activity_retry_review(&mut self) {
        self.activity_tab = ActivityTab::Components;
        self.dismiss_activity_details();
    }

    fn activity_details_in_scope(&self) -> bool {
        self.activity_details_open
            && self.activity_selected_row.is_some_and(|ordinal| {
                self.batch_flow.recovery.as_ref().map_or_else(
                    || self.batch_flow.queue.contains_visible(ordinal),
                    |review| review.runnable.contains(&ordinal),
                )
            })
    }

    fn activity_component(&self, cx: &App) -> Option<QueueRowView<'_>> {
        let ordinal = self.activity_selected_row?;
        let on_page = self
            .activity_table
            .read(cx)
            .delegate()
            .displayed_row(ordinal)
            .is_some();
        if on_page || self.activity_details_in_scope() {
            self.batch_flow.queue.row(ordinal)
        } else {
            None
        }
    }

    fn activity_table_focus(&self, window: &Window, cx: &App) -> FocusHandle {
        let table = self.activity_table.focus_handle(cx);
        if table.is_rendered(window) {
            table
        } else {
            self.activity_focus.empty_table.clone()
        }
    }

    fn focus_activity_panel(&self, window: &mut Window, cx: &mut App) {
        let index = self.activity_tab.index();
        let root = &self.activity_focus.roots[index];
        let remembered = self.activity_focus.anchors[index]
            .as_ref()
            .and_then(WeakFocusHandle::upgrade)
            .filter(|handle| root.contains(handle, window));
        let fallback = match self.activity_tab {
            ActivityTab::Components if self.batch_flow.recovery.is_none() => {
                self.activity_search.read(cx).focus_handle(cx)
            }
            ActivityTab::Components => self.activity_table_focus(window, cx),
            ActivityTab::Diagnostics | ActivityTab::Sharing => root.clone(),
        };
        remembered.unwrap_or(fallback).focus(window, cx);
    }

    pub(super) fn restore_requested_activity_focus(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        // A filter can disable Details after Close returned focus to it.
        let Some(request) = self.activity_focus.pending.take().or_else(|| {
            (self.activity_focus.details.is_focused(window)
                && self.activity_component(cx).is_none())
            .then_some(DetailFocus::Removed)
        }) else {
            return;
        };
        let Some(origin) = window.focused(cx) else {
            return;
        };
        if self.section != Section::Activity
            || self.activity_tab != ActivityTab::Components
            || !self.batch_activity_visible()
        {
            return;
        }
        let details = &self.activity_focus.details;
        let close = &self.activity_focus.close;
        let was_in_disclosure = match request {
            DetailFocus::Opened => &origin == details,
            DetailFocus::Closed | DetailFocus::Removed => &origin == details || &origin == close,
        };
        if !was_in_disclosure {
            return;
        }

        let owner = cx.weak_entity();
        let run = self.activity_run_key.clone();
        let open = self.activity_details_open;
        // The inline card or fallback is in the destination tree once this frame mounts.
        window.defer(cx, move |window, cx| {
            let _ = owner.update(cx, |view, cx| {
                if view.section != Section::Activity
                    || view.activity_tab != ActivityTab::Components
                    || !view.batch_activity_visible()
                    || view.activity_run_key != run
                    || view.activity_details_open != open
                {
                    return;
                }
                let focused = window.focused(cx);
                if focused.as_ref() != Some(&origin)
                    && (focused.is_some() || origin.is_rendered(window))
                {
                    return;
                }
                let target = match request {
                    DetailFocus::Opened => view.activity_focus.close.clone(),
                    DetailFocus::Closed if view.activity_component(cx).is_some() => {
                        view.activity_focus.details.clone()
                    }
                    DetailFocus::Closed | DetailFocus::Removed => {
                        view.activity_table_focus(window, cx)
                    }
                };
                if target.is_rendered(window) {
                    target.focus(window, cx);
                }
            });
        });
    }

    pub(super) fn refresh_activity_page(&mut self, cx: &mut Context<Self>) {
        let identity = self
            .batch_flow
            .queue
            .identity()
            .map(|(folder, fingerprint)| (folder.to_path_buf(), fingerprint.to_owned()));
        let changed_run = self.activity_run_key != identity;
        if changed_run {
            self.activity_run_key = identity;
            self.activity_page = 0;
            self.activity_selected_row = None;
            self.dismiss_activity_details();
            self.activity_focus.anchors[..ActivityTab::Sharing.index()].fill(None);
            self.activity_details_scroll.set_offset(Point::default());
            self.activity_diagnostics_scroll
                .set_offset(Point::default());
            let query = self.batch_flow.queue.query().to_owned();
            let window = self.window;
            let _ = window.update(cx, |_, window, cx| {
                self.activity_search
                    .update(cx, |input, cx| input.set_value(query, window, cx));
            });
        }
        let visible = self.activity_visible_count();
        self.activity_page = self
            .activity_page
            .min(visible.saturating_sub(1) / ACTIVITY_PAGE_SIZE);
        if self.activity_selected_row.is_none() && !self.batch_flow.queue.is_empty() {
            self.activity_selected_row = if let Some(review) = self.batch_flow.recovery.as_ref() {
                review.runnable.first().copied()
            } else {
                self.batch_flow
                    .queue
                    .visible_rows(self.activity_page * ACTIVITY_PAGE_SIZE, 1)
                    .first()
                    .map(|row| row.row)
            };
        }
        let selected = self.activity_selected_row;
        let selection_visible = self.activity_table.update(cx, |table, cx| {
            if changed_run {
                table.delegate_mut().invalidate();
            }
            let changed = if let Some(review) = self.batch_flow.recovery.as_ref() {
                table.delegate_mut().update_scope(
                    &self.batch_flow.queue,
                    &review.runnable,
                    self.activity_page,
                    match review.kind {
                        BatchRecoveryKind::Failed | BatchRecoveryKind::Restart(_) => {
                            QueueFilter::Failed
                        }
                        BatchRecoveryKind::Remaining => QueueFilter::Remaining,
                    },
                )
            } else {
                table
                    .delegate_mut()
                    .update_page(&self.batch_flow.queue, self.activity_page)
            };
            let current = selected.and_then(|row| table.delegate().displayed_row(row));
            if table.selected_row() != current {
                if let Some(row) = current {
                    table.set_selected_row(row, cx);
                } else {
                    table.clear_selection(cx);
                }
            }
            if changed_run {
                table.scroll_to_row(0, cx);
            }
            if changed {
                cx.notify();
            }
            current.is_some()
        });
        // Progress can reorder the current page without removing the inspected row
        // from the filtered run. Keep the open card tied to its run-wide ordinal.
        if !selection_visible && !self.activity_details_in_scope() {
            self.dismiss_activity_details();
            self.activity_details_scroll.set_offset(Point::default());
        }
    }

    fn activity_visible_count(&self) -> usize {
        self.batch_flow.recovery.as_ref().map_or_else(
            || self.batch_flow.queue.visible_len(),
            |review| review.runnable.len(),
        )
    }

    pub(super) fn sort_activity(&mut self, sort: Option<TableSort>, cx: &mut Context<Self>) {
        self.batch_flow.queue.set_sort(sort);
        let position = self.activity_selected_row.and_then(|row| {
            self.batch_flow.recovery.as_ref().map_or_else(
                || self.batch_flow.queue.visible_position(row),
                |review| self.batch_flow.queue.scope_position(&review.runnable, row),
            )
        });
        self.activity_page = position.unwrap_or(0) / ACTIVITY_PAGE_SIZE;
        self.refresh_activity_page(cx);
        self.activity_table.update(cx, |table, cx| {
            table.scroll_to_row(position.unwrap_or(0) % ACTIVITY_PAGE_SIZE, cx);
        });
        cx.notify();
    }

    pub(super) fn set_activity_queue_filter(
        &mut self,
        filter: QueueFilter,
        cx: &mut Context<Self>,
    ) {
        self.batch_flow.queue.set_filter(filter);
        self.activity_page = 0;
        self.refresh_activity_page(cx);
        self.activity_table
            .update(cx, |table, cx| table.scroll_to_row(0, cx));
        cx.notify();
    }

    pub(super) fn select_activity_catalog(
        &mut self,
        catalog: Option<CatalogId>,
        cx: &mut Context<Self>,
    ) {
        self.batch_flow.queue.set_catalog(catalog);
        self.activity_page = 0;
        self.refresh_activity_page(cx);
        self.activity_table
            .update(cx, |table, cx| table.scroll_to_row(0, cx));
        cx.notify();
    }

    pub(super) fn page_activity(&mut self, direction: isize, cx: &mut Context<Self>) {
        let previous_page = self.activity_page;
        self.activity_page = self.activity_page.saturating_add_signed(direction);
        self.refresh_activity_page(cx);
        if self.activity_page != previous_page
            && self.activity_details_open
            && self.activity_table.read(cx).selected_row().is_none()
        {
            self.dismiss_activity_details();
            self.activity_details_scroll.set_offset(Point::default());
        }
        self.activity_table
            .update(cx, |table, cx| table.scroll_to_row(0, cx));
        cx.notify();
    }

    pub(super) fn clear_activity_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.batch_flow.queue.set_query("");
        self.batch_flow.queue.set_filter(QueueFilter::All);
        self.batch_flow.queue.set_catalog(None);
        self.activity_search
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.activity_page = 0;
        self.refresh_activity_page(cx);
        self.activity_table
            .update(cx, |table, cx| table.scroll_to_row(0, cx));
        cx.notify();
    }

    pub(super) fn activity_badge(&self) -> Option<(String, String)> {
        let (processed, total) = match self.work.as_ref()? {
            Work::Download { .. } if self.batch_flow.is_downloading() => {
                let queue = &self.batch_flow.queue;
                if queue.awaiting_seed() {
                    return Some(("Preparing".into(), "Activity, preparing download".into()));
                }
                if let Some(activity) = &self.batch_flow.activity
                    && activity.phase == DownloadPhase::Finalizing
                {
                    let phase = match activity.storage_progress {
                        Some(progress) if progress.phase == StoragePhase::Removing => "Cleaning up",
                        Some(_) => "Checking cache",
                        None if activity.handoff_progress.is_some() => "Checking files",
                        None => "Finalizing",
                    };
                    return Some((phase.into(), format!("Activity, {phase}")));
                }
                let (finished, selected) = queue.counts().transfer_progress();
                return (selected > 0).then(|| {
                    let (finished, selected) = (grouped(finished), grouped(selected));
                    (
                        format!("{finished}/{selected}"),
                        format!("Activity, {finished} of {selected} selected files finished"),
                    )
                });
            }
            Work::VerifyBatchHandoff(_) => {
                return Some((
                    "Checking files".into(),
                    "Activity, checking files for Handoff".into(),
                ));
            }
            Work::Download { .. } => {
                let download = self.download_activity.as_ref()?;
                (download.processed(), download.rows)
            }
            Work::Search(_) | Work::SearchAndCheckTorrents(_) | Work::FindRemainingSources(_) => {
                let rows = self.discovery_progress.rows()?;
                (rows.completed, rows.total)
            }
            _ => return None,
        };
        (total > 0).then(|| {
            let (processed, total) = (grouped(processed), grouped(total));
            (
                format!("{processed}/{total}"),
                format!("Activity, {processed} of {total} rows processed"),
            )
        })
    }

    pub(super) fn render_unified_activity(&self, cx: &mut Context<Self>) -> AnyElement {
        let queue = &self.batch_flow.queue;
        let counts = queue.counts();
        let running = self.batch_flow.is_downloading();
        if running && queue.awaiting_seed() {
            return v_flex()
                .size_full()
                .p_4()
                .gap_2()
                .bg(plan_background(cx))
                .child(div().text_xl().font_bold().child("Activity"))
                .child(
                    h_flex()
                        .gap_2()
                        .child(crate::busy::spinner(
                            "activity-preparing",
                            Some(cx.theme().primary),
                        ))
                        .child("Preparing selected files"),
                )
                .into_any_element();
        }
        if let Some(review) = &self.batch_flow.inspection {
            return self.render_archive_inspection(review, cx);
        }
        if let Some(review) = &self.batch_flow.recovery
            && let Some(restart) = &review.restart
        {
            return self
                .render_partial_restart(review, restart, cx)
                .into_any_element();
        }
        let status = run_label(
            counts,
            self.batch_flow.activity.as_ref().map(|run| run.phase),
            running,
        );
        v_flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .p_4()
            .gap_2()
            .bg(plan_background(cx))
            .child(
                h_flex()
                    .flex_shrink_0()
                    .min_w_0()
                    .gap_2()
                    .child(div().text_xl().font_bold().child("Activity"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!(
                                "{} · {}",
                                count_label(queue.catalogs().len(), "catalog", "catalogs"),
                                count_label(queue.len(), "component", "components")
                            )),
                    )
                    .when(
                        counts.failed > 0
                            && self.batch_flow.recovery.is_none()
                            && self.activity_saved_run().is_some(),
                        |bar| {
                            bar.child(
                                Button::new("activity-review-archives")
                                    .small()
                                    .label("Inspect retained ZIPs…")
                                    .disabled(self.busy())
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_archive_inspection(window, cx)
                                    })),
                            )
                        },
                    )
                    .child(
                        selected_filter("activity-batch-scope", true)
                            .small()
                            .label("Batch activity")
                            .accessibility_label("Batch activity selected"),
                    )
                    .child(
                        Button::new("activity-catalog-scope")
                            .debug_selector(|| "activity-catalog-scope".into())
                            .small()
                            .label("Catalog activity")
                            .disabled(running)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_batch_activity = false;
                                cx.notify();
                            })),
                    ),
            )
            .child(self.render_activity_summary(counts, status, cx))
            .child(
                div()
                    .flex_shrink_0()
                    .key_context(TAB_STRIP_CONTEXT)
                    .on_action(cx.listener(|this, _: &EnterActivityPanel, window, cx| {
                        this.focus_activity_panel(window, cx);
                    }))
                    .child(
                        TabBar::new("activity-tabs")
                            .small()
                            .underline()
                            .selected_index(self.activity_tab.index())
                            .children(ActivityTab::ALL.map(|tab| {
                                Tab::new()
                                    .label(tab.label())
                                    .debug_selector(move || tab.selector().into())
                            }))
                            .on_click(cx.listener(|this, index: &usize, window, cx| {
                                this.select_activity_tab(ActivityTab::ALL[*index], window, cx);
                            })),
                    ),
            )
            .child(self.render_activity_panel(cx))
            .when_some(self.render_continuation_conflict(cx), |view, notice| {
                view.child(notice)
            })
            .child(self.render_activity_actions(counts, running, cx))
            .into_any_element()
    }

    fn render_partial_restart(
        &self,
        review: &BatchRecoveryReview,
        restart: &PartialRestart,
        cx: &mut Context<Self>,
    ) -> Div {
        let number = restart.approval.row();
        let row = self.batch_flow.queue.row(number);
        let bytes = restart.approval.bytes();
        let unit = if bytes == 1 { "byte" } else { "bytes" };
        let content = v_flex().min_w_0().gap_3().p_3()
            .child(div().font_semibold().text_lg().child("Review partial restart"))
            .child(div().text_sm().whitespace_normal().child(format!(
                "Discard {} saved {unit} and the resume record, then retry component {number}. Verified files will be kept.", grouped(bytes)
            )))
            .child(div().text_sm().child("Sharing Off (HTTP partial restart)"))
            .when_some(row, |view, row| {
                view.child(detail("Component", format!("#{number} · {} · {}", row.catalog, row.name).into(), cx))
                    .when_some(row.provider.zip(row.source), |view, (provider, source)| {
                        view.child(detail("Approved source", format!("{provider} · {source}").into(), cx))
                    })
            })
            .when(!restart.other_rows.is_empty(), |view| {
                view.child(detail("Other components sharing this transfer", format!(
                    "{}. These components use the same saved bytes. Only component {number} will restart.",
                    restart.other_rows
                ).into(), cx))
            })
            .child(match review.folder.to_str() {
                Some(path) => technical("activity-folder", "Download folder", path, cx),
                None => detail("Download folder", "Native path cannot be copied as text".into(), cx),
            })
            .child(technical("review-digest","Saved plan SHA-256", &review.fingerprint,cx))
            .when_some(self.batch_flow.recovery_error.as_ref(), |view, message| {
                view.child(div().text_sm().whitespace_normal().child(display_text(message)))
            });
        v_flex()
            .size_full()
            .min_h_0()
            .min_w_0()
            .p_4()
            .gap_2()
            .bg(plan_background(cx))
            .child(activity_scroll(
                "activity-partial-review",
                "Partial restart review",
                &self.activity_details_scroll,
                content,
                cx,
            ))
            .child(self.render_activity_actions(self.batch_flow.queue.counts(), false, cx))
    }

    fn activity_saved_run(&self) -> Option<&super::batch_flow::BatchRunResult> {
        // A failed attempt can leave a previous run open while another
        // workspace is in flight. Its status belongs only to its own queue.
        if self.batch_flow.is_downloading() {
            return None;
        }
        let (folder, fingerprint) = self.batch_flow.queue.identity()?;
        let run = self.batch_flow.last_run.as_ref()?;
        (run.folder == folder && run.fingerprint == fingerprint).then_some(run)
    }

    fn current_workspace_error(&self) -> Option<&std::io::Error> {
        self.activity_saved_run()?.status.as_ref().err()
    }

    fn render_activity_summary(
        &self,
        counts: QueueCounts,
        status: &'static str,
        cx: &mut Context<Self>,
    ) -> Div {
        let (transfer_finished, transfer_count) = counts.transfer_progress();
        let handoff_progress = self.active_handoff_progress();
        let storage_progress = self
            .batch_flow
            .activity
            .as_ref()
            .filter(|_| self.batch_flow.is_downloading())
            .and_then(|activity| activity.storage_progress.as_ref());
        let local_progress = handoff_progress.is_some() || storage_progress.is_some();
        let error = self
            .batch_flow
            .recovery_error
            .as_deref()
            .map(str::to_owned)
            .or_else(|| self.current_workspace_error().map(ToString::to_string));
        let summary = v_flex()
            .flex_shrink_0()
            .min_w_0()
            .gap_1()
            .px_3()
            .py_2()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius)
            .bg(plan_card(cx))
            .child(
                h_flex()
                    .flex_shrink_0()
                    .min_w_0()
                    .gap_2()
                    .when(
                        self.batch_flow.is_downloading() && !local_progress,
                        |view| {
                            view.child(crate::busy::spinner(
                                "activity-run-spinner",
                                Some(cx.theme().primary),
                            ))
                        },
                    )
                    .child(
                        div()
                            .font_semibold()
                            .child(Text::new("activity-run-state".into(), status.into())),
                    )
                    .child(div().flex_1())
                    .when(transfer_count > 0, |line| {
                        line.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(format!(
                                    "{} / {} selected files finished · {} verified",
                                    grouped(transfer_finished),
                                    grouped(transfer_count),
                                    grouped(counts.verified)
                                )),
                        )
                    }),
            )
            .when(transfer_count > 0, |view| {
                view.child(
                    Progress::new("activity-run-progress")
                        .with_size(px(5.))
                        .accessibility_label("Selected files with a recorded transfer outcome")
                        .value(percent(transfer_finished as u64, transfer_count as u64)),
                )
            })
            .when_some(self.batch_flow.activity.as_ref(), |view, activity| {
                view.child(
                    download_activity::render_compact(activity, local_progress, cx).flex_shrink_0(),
                )
            });
        let details = v_flex()
            .min_w_0()
            .gap_1()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x_2()
                    .gap_y_1()
                    .text_xs()
                    .child(total("Verified", counts.verified, cx.theme().success, None, cx))
                    .child(total("Failed", counts.failed, cx.theme().danger, Some(IconName::CircleX), cx))
                    .child(total("Unresolved", counts.unresolved, cx.theme().warning, Some(IconName::TriangleAlert), cx))
                    .child(total("Needs review", counts.needs_review, cx.theme().warning, Some(IconName::TriangleAlert), cx))
                    .child(total("Skipped", counts.skipped, cx.theme().muted_foreground, None, cx))
                    .child(total("Queued", counts.queued, cx.theme().foreground, None, cx))
                    .child(total("Active", counts.active + counts.verifying, cx.theme().foreground, None, cx))
                    .child(total("Not attempted", counts.not_attempted, cx.theme().foreground, None, cx))
                    .child(total("Stopped", counts.stopped, cx.theme().muted_foreground, None, cx)),
            )
            .when(counts.unresolved + counts.needs_review + counts.skipped > 0, |view| {
                view.child(div().text_xs().text_color(cx.theme().muted_foreground)
                    .whitespace_normal()
                    .child("Active includes waits and verification. Unresolved, review-needed and skipped files are outside transfer progress."))
            })
            .when_some(handoff_progress.as_ref(), |view, progress| {
                view.child(super::handoff_view::render_handoff_progress(progress, cx))
            })
            .when_some(storage_progress, |view, progress| {
                view.child(super::storage::render_storage_progress(progress, cx))
            })
            .when_some(self.batch_flow.activity.as_ref(), |view, activity| {
                let running = self.batch_flow.is_downloading();
                let show_transfer = handoff_progress.is_none() && storage_progress.is_none();
                view.when_some(
                    activity.last_transfer
                        .filter(|_| show_transfer && !running && activity.torrents.groups.is_empty())
                        .and_then(|index| self.batch_flow.queue.row(index)),
                    |view, row| {
                        view.child(div().text_xs().truncate().child(format!(
                            "Last transfer · {} · {}",
                            row.provider.map_or("Source unknown", |provider| provider.as_ref()),
                            display_text(row.name),
                        )))
                    },
                )
                .when_some(
                    activity.current.as_ref().filter(|row| {
                        show_transfer && if running {
                            row.outcome.is_none()
                        } else {
                            !activity.torrents.groups.is_empty() && row.source.is_some()
                        }
                    }),
                    |view, row| {
                        view.child(
                            h_flex()
                                .min_w_0()
                                .gap_2()
                                .text_xs()
                                .child(div().flex_1().min_w_0().truncate().child(format!(
                                        "{} · {} · {}",
                                        if self.batch_flow.is_downloading() {
                                            "Current"
                                        } else {
                                            "Last component"
                                        },
                                        self.batch_flow
                                            .queue
                                            .row(row.index)
                                            .and_then(|entry| entry.provider)
                                            .map_or("Source unknown", |provider| provider.as_ref()),
                                        display_text(&row.name)
                                    )))
                                .when(self.batch_flow.is_downloading(), |line| {
                                    line.child(
                                        div()
                                            .flex_shrink_0()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(match activity.phase {
                                                DownloadPhase::Verifying => "Verifying locally",
                                                DownloadPhase::Finalizing => "Finalizing",
                                                _ => download_activity::transfer_status(
                                                    row,
                                                    activity.phase,
                                                ),
                                            }),
                                    )
                                }),
                        )
                    },
                )
                .when(
                    self.batch_flow.is_downloading()
                        && handoff_progress.is_none() && storage_progress.is_none()
                        && matches!(activity.phase, DownloadPhase::Preparing | DownloadPhase::Transferring | DownloadPhase::Verifying)
                        && activity
                            .current
                            .as_ref()
                            .is_none_or(|row| row.outcome.is_some()),
                    |view| {
                        view.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(if counts.active + counts.verifying > 0 {
                                    format!(
                                        "Grouped downloads · {} · {} verifying",
                                        count_label(counts.active, "active component", "active components"), grouped(counts.verifying)
                                    )
                                } else {
                                    "Preparing approved transfers".to_owned()
                                }),
                        )
                    },
                )
                .when(running && show_transfer && activity.phase != DownloadPhase::Finalizing, |view| {
                    view.child(download_activity::render_batch_progress(activity, cx))
                })
            })
            .when(
                self.activity_saved_run().is_some() && self.batch_flow.activity.is_none() && counts.total > 0,
                |view| {
                    view.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(
                            "Saved outcomes · Speed, peak rate and network totals are session-only. View Handoff to check current files.",
                        ),
                )
                },
            )
            .when_some(error, |view, error| {
                view.child(
                    div()
                        .text_xs()
                        .truncate()
                        .text_color(cx.theme().danger)
                        .child(display_text(&error)),
                )
            });

        // Keep the headline and plot together when counters wrap or groups expand.
        // Saved outcomes have no live graph and can use their natural height.
        if !self.batch_flow.is_downloading()
            && self.batch_flow.activity.is_none()
            && self.work.is_none()
        {
            summary.child(details)
        } else {
            summary.max_h(px(256.)).child(
                div()
                    .min_h_0()
                    .min_w_0()
                    .overflow_y_scrollbar()
                    .id("activity-summary-scroll")
                    .child(details),
            )
        }
    }

    fn render_activity_filters(&self, cx: &mut Context<Self>) -> Div {
        if let Some(review) = self.batch_flow.recovery.as_ref() {
            return self.render_activity_recovery(review, cx);
        }
        let queue = &self.batch_flow.queue;
        let selected_catalog = queue.catalog_filter();
        let selected_state = queue.filter();
        let shown = grouped(queue.visible_len());
        let counts = queue.counts();
        let catalog_label = queue
            .catalogs()
            .iter()
            .find(|catalog| Some(catalog.id) == selected_catalog)
            .map_or_else(
                || "All catalogs".into(),
                |catalog| display_text(&catalog.name),
            );
        let catalogs: Vec<_> = queue
            .catalogs()
            .iter()
            .map(|catalog| {
                (
                    catalog.id,
                    format!(
                        "{} · {} in run",
                        display_text(&catalog.name),
                        grouped(catalog.components)
                    ),
                )
            })
            .collect();
        let owner = cx.weak_entity();
        let outcome_owner = owner.clone();
        let filtered = !queue.query().is_empty()
            || selected_catalog.is_some()
            || queue.filter() != QueueFilter::All;
        h_flex()
            .flex_shrink_0()
            .min_w_0()
            .gap_2()
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.activity_search)
                        .aria_label("Search activity components, catalogs and sources"),
                ),
            )
            .child(AccessibleMenu::new(
                "activity-catalog-menu",
                Button::new("activity-catalog-filter")
                    .max_w(px(208.))
                    .when(selected_catalog.is_some(), |button| button.primary())
                    .label(catalog_label.clone())
                    .accessibility_label(format!("Filter Activity by catalog: {catalog_label}")),
                move |menu, _, _| {
                    let all_owner = owner.clone();
                    let menu = menu.scrollable(true).item(
                        PopupMenuItem::new("All catalogs")
                            .checked(selected_catalog.is_none())
                            .on_click(move |_, _, cx| {
                                let _ = all_owner
                                    .update(cx, |this, cx| this.select_activity_catalog(None, cx));
                            }),
                    );
                    catalogs.iter().fold(menu, |menu, (id, name)| {
                        let owner = owner.clone();
                        let id = *id;
                        menu.item(
                            PopupMenuItem::new(name.clone())
                                .checked(selected_catalog == Some(id))
                                .on_click(move |_, _, cx| {
                                    let _ = owner.update(cx, |this, cx| {
                                        this.select_activity_catalog(Some(id), cx)
                                    });
                                }),
                        )
                    })
                },
            ))
            .child(AccessibleMenu::new(
                "activity-state-menu",
                Button::new("activity-outcome-filter")
                    .when(selected_state != QueueFilter::All, |button| {
                        button.primary()
                    })
                    .label(format!("{} · {shown} shown", selected_state.label()))
                    .accessibility_label(format!(
                        "Filter Activity by state, {} selected, {shown} shown",
                        selected_state.label()
                    )),
                move |menu, _, _| {
                    QueueFilter::ALL
                        .iter()
                        .copied()
                        .fold(menu.scrollable(true), |menu, filter| {
                            let owner = outcome_owner.clone();
                            let label = match filter {
                                QueueFilter::Active => "Active (including waits and verification)",
                                QueueFilter::Remaining => {
                                    "Remaining (unverified, excluding skipped)"
                                }
                                _ => filter.label(),
                            };
                            let count = grouped(run_state_count(counts, filter));
                            menu.item(
                                PopupMenuItem::new(format!("{label} · {count} in run"))
                                    .checked(filter == selected_state)
                                    .on_click(move |_, _, cx| {
                                        let _ = owner.update(cx, |this, cx| {
                                            this.set_activity_queue_filter(filter, cx)
                                        });
                                    }),
                            )
                        })
                },
            ))
            // A filtered run with no matches has its own keyboard-reachable reset.
            .when(
                filtered && (queue.is_empty() || queue.visible_len() > 0),
                |bar| {
                    bar.child(
                        Button::new("activity-clear-filters")
                            .debug_selector(|| "activity-clear-filters".into())
                            .label("Clear")
                            .accessibility_label("Clear all Activity filters")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.clear_activity_filters(window, cx)
                            })),
                    )
                },
            )
    }

    fn render_activity_empty(&self, cx: &mut Context<Self>) -> Div {
        if let Some(review) = &self.batch_flow.recovery {
            return v_flex().size_full().items_center().justify_center().gap_2().p_3()
                .child(div().font_semibold().text_sm().child("No eligible components in this retry"))
                .child(div().text_xs().text_color(cx.theme().muted_foreground)
                    .child(if review.first_restart.is_some() {
                        "Review the partial restart above, or cancel to select another component."
                    } else {
                        "Read the excluded counts in the review, then cancel to return to all results."
                    }));
        }
        let has_run = !self.batch_flow.queue.is_empty();
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_2()
            .p_3()
            .child(div().font_semibold().text_sm().child(if has_run {
                "No components match these filters"
            } else {
                "No approved run to show"
            }))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(if has_run {
                        "Search another filename or clear the catalog and outcome filters."
                    } else {
                        "Review a download in Plan to start tracking its components."
                    }),
            )
            .when(has_run, |view| {
                view.child(
                    Button::new("activity-empty-clear")
                        .debug_selector(|| "activity-empty-clear".into())
                        .small()
                        .label("Clear filters")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.clear_activity_filters(window, cx)
                        })),
                )
            })
            .when(!has_run, |view| {
                view.child(
                    Button::new("activity-empty-plan")
                        .small()
                        .label("Go to Plan")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.section = Section::Plan;
                            cx.notify();
                        })),
                )
            })
    }

    fn render_activity_pagination(&self, has_component: bool, cx: &mut Context<Self>) -> Div {
        let visible = self.activity_visible_count();
        let start = self.activity_page * ACTIVITY_PAGE_SIZE;
        let end = (start + ACTIVITY_PAGE_SIZE).min(visible);
        h_flex()
            .flex_shrink_0()
            .min_w_0()
            .px_2()
            .py_1()
            .gap_1()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(div().flex_1().min_w_0().text_xs().child(if visible == 0 {
                "No matching components".to_owned()
            } else {
                format!(
                    "{}–{} of {}{}",
                    grouped(start + 1),
                    grouped(end),
                    grouped(visible),
                    if self.batch_flow.recovery.is_some() {
                        " to retry"
                    } else {
                        ""
                    }
                )
            }))
            .when(visible > ACTIVITY_PAGE_SIZE, |bar| {
                bar.child(
                    Button::new("activity-page-previous")
                        .debug_selector(|| "activity-page-previous".into())
                        .small()
                        .label("Previous")
                        .disabled(self.activity_page == 0)
                        .on_click(cx.listener(|this, _, _, cx| this.page_activity(-1, cx))),
                )
                .child(
                    Button::new("activity-page-next")
                        .debug_selector(|| "activity-page-next".into())
                        .small()
                        .label("Next")
                        .disabled(end >= visible)
                        .on_click(cx.listener(|this, _, _, cx| this.page_activity(1, cx))),
                )
            })
            .when_some(
                self.activity_component(cx).filter(|row| {
                    self.batch_flow.recovery.is_none()
                        && self.activity_saved_run().is_some()
                        && row.phase == QueuePhase::Failed
                        && row.failure_kind == Some(RecoveryFailure::RestartPartial)
                }),
                |bar, row| {
                    bar.child(self.partial_restart_button(
                        row.row,
                        "Review partial restart…".into(),
                        cx,
                    ))
                },
            )
            .child(
                Button::new("activity-details")
                    .ml_2()
                    .icon(if self.activity_details_open {
                        IconName::PanelRightClose
                    } else {
                        IconName::PanelRightOpen
                    })
                    .debug_selector(|| "activity-details".into())
                    .small()
                    .label("Details")
                    .accessibility_label(if self.activity_details_open {
                        "Hide details for the selected component"
                    } else {
                        "Show details for the selected component"
                    })
                    .aria_expanded(self.activity_details_open)
                    .track_focus(&self.activity_focus.details)
                    .disabled(!has_component)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.set_activity_details_open(!this.activity_details_open, window, cx);
                    })),
            )
    }

    fn render_activity_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = self.activity_tab;
        let root = &self.activity_focus.roots[tab.index()];
        v_flex()
            .id("active-activity-panel")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .role(Role::TabPanel)
            .aria_label(tab.label())
            .track_focus(root)
            .when(tab != ActivityTab::Components, |panel| {
                panel
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(cx.theme().radius)
                    .bg(plan_card(cx))
                    .focus(|panel| panel.border_color(cx.theme().ring))
                    .overflow_hidden()
            })
            .child(match tab {
                ActivityTab::Components => self.render_activity_components(cx),
                ActivityTab::Diagnostics => activity_scroll(
                    "activity-diagnostics-scroll",
                    "Run diagnostics",
                    &self.activity_diagnostics_scroll,
                    self.render_activity_diagnostics(cx),
                    cx,
                ),
                ActivityTab::Sharing => activity_scroll(
                    "activity-sharing-scroll",
                    "Session torrent sharing",
                    &self.activity_sharing_scroll,
                    self.render_activity_sharing(cx),
                    cx,
                ),
            })
    }

    fn render_activity_components(&self, cx: &mut Context<Self>) -> Div {
        let table = self.activity_table.clone();
        let displayed = table.read(cx).delegate().len();
        let component = self.activity_component(cx);
        // Keep the full list height while inspecting a file. At the 1000px
        // minimum window width the inspector leaves room for all three columns.
        let panes = h_flex()
            .items_stretch()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .gap_2()
            .child(
                v_flex()
                    .id("activity-component-table")
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(cx.theme().radius)
                    .bg(plan_card(cx))
                    .overflow_hidden()
                    .when(displayed == 0, |table| {
                        table
                            .track_focus(&self.activity_focus.empty_table)
                            .role(Role::Group)
                            .aria_label("Component results")
                            .focus(|table| table.border_color(cx.theme().ring))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .on_prepaint(move |bounds, _, cx| {
                                let width = bounds.size.width;
                                let table = table.clone();
                                // Header layout is already built for this frame.
                                // Refresh after prepaint so the next frame uses
                                // the same column widths for headers and rows.
                                cx.defer(move |cx| {
                                    table.update(cx, |table, cx| {
                                        if table.delegate_mut().set_viewport_width(width) {
                                            table.refresh(cx);
                                            cx.notify();
                                        }
                                    });
                                });
                            })
                            .child(if displayed == 0 {
                                self.render_activity_empty(cx).into_any_element()
                            } else {
                                DataTable::new(&self.activity_table)
                                    .accessibility_label("Approved batch component activity")
                                    .stripe(true)
                                    .header_row_height(px(30.))
                                    .with_size(px(42.))
                                    .scrollbar_mode(ScrollbarMode::Always)
                                    .into_any_element()
                            }),
                    )
                    .child(self.render_activity_pagination(component.is_some(), cx)),
            )
            .when_some(
                component.filter(|_| self.activity_details_open),
                |panel, row| {
                    panel.child(
                        v_flex()
                            .w(relative(0.35))
                            .min_w(px(264.))
                            .max_w(px(416.))
                            .flex_shrink_0()
                            .min_h_0()
                            .bg(plan_card(cx))
                            .border_1()
                            .border_color(cx.theme().border)
                            .rounded(cx.theme().radius)
                            .child(
                                h_flex()
                                    .flex_shrink_0()
                                    .justify_between()
                                    .px_3()
                                    .py_1()
                                    .border_b_1()
                                    .border_color(cx.theme().border)
                                    .child(
                                        div().font_semibold().text_sm().child("Component details"),
                                    )
                                    .child(
                                        Button::new("activity-details-close")
                                            .debug_selector(|| "activity-details-close".into())
                                            .track_focus(&self.activity_focus.close)
                                            .small()
                                            .label("Close")
                                            .accessibility_label("Close component details")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.set_activity_details_open(false, window, cx);
                                            })),
                                    ),
                            )
                            .child(activity_scroll(
                                "activity-details-scroll",
                                "Selected component evidence",
                                &self.activity_details_scroll,
                                self.render_activity_component(row, cx),
                                cx,
                            )),
                    )
                },
            );
        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .gap_2()
            .child(self.render_activity_filters(cx))
            .child(panes)
    }

    fn render_activity_component(&self, row: QueueRowView<'_>, cx: &mut Context<Self>) -> Div {
        let verified = row.phase.shows_output();
        // A direct download can use the filename as its entire source path.
        // Give identical values one copy button and one keyboard stop.
        let same_source =
            row.source == Some(row.name) && !crate::activity::queue::possibly_clipped(row.name);
        let filename_label = if same_source {
            "Filename and approved source"
        } else {
            "Filename"
        };
        v_flex().min_w_0().flex_shrink_0().p_2().gap_2().text_sm()
            .child(h_flex().min_w_0().gap_2().flex_wrap()
                .child(phase_badge(row.phase, cx))
                .when_some(row.provider, |view, provider| view.child(
                    div().text_xs().child(display_text(provider)))))
            .child(component_text("activity-file",filename_label,row.name,cx))
            .when_some(row.bytes, |view, (received, total)| view
                .when(!verified && total > 0, |view| view.child(
                    Progress::new("activity-component-progress").with_size(px(5.))
                        .accessibility_label("Source file progress").value(percent(received, total))))
                .child(div().text_xs().whitespace_normal().child(if verified {
                    format!("Verified output · {}", component_size(received))
                } else if total > 0 {
                    format!("{} · {} / {}", row.size_label(), component_size(received), component_size(total))
                } else { format!("{} · {} · total unknown", row.size_label(), component_size(received)) })))
            .when(row.has_zip_source(), |view| {
                view.when_some(row.transfer_size.filter(|_| verified), |view, size| {
                    view.child(div().text_xs().whitespace_normal().child(format!("ZIP source · {}", component_size(size))))
                })
                .child(div().text_xs().whitespace_normal().text_color(cx.theme().muted_foreground)
                    .child("ZIP size covers the whole archive. Compressed files can change size after extraction."))
            })
            .when_some(current_eta(row), |view, eta| view.child(
                div().text_xs().child(format!("File ETA {}", clock(eta)))))
            .child(v_flex().gap_1().text_xs()
                .child(div().text_color(cx.theme().muted_foreground).child(display_text(row.catalog)))
                .when_some(row.catalog_version, |view, version| view.child(div().font_family(cx.theme().mono_font_family.clone()).child(display_text(version))))
                .child(div().child(format!("Catalog row {} · Run component {}", row.origin.row + 1, row.row))))
            .child(detail("Set", display_text(row.set), cx))
            .when_some(row.expected_digest, |view, (algorithm, digest)| view.child(
                compact_technical("activity-digest",if verified {
                        format!("Matched expected {algorithm}")
                    } else { format!("Expected {algorithm}") },digest,cx)))
            .when_some(row.source.filter(|_| !same_source), |view, source| view.child(
                component_text("activity-source", "Approved source", source, cx)))
            .when_some(row.detail, |view, message| view.child(
                detail(if row.phase == QueuePhase::Failed { "Failure" } else { "Result" },
                    display_text(message), cx)))
            .when_some(row.torrent_diagnostics, |view, diagnostic| view.child(
                torrent_failure_details(diagnostic, cx)))
            .when_some(row.failure_kind.filter(|_| matches!(row.phase,
                QueuePhase::Failed | QueuePhase::Stopped | QueuePhase::NotAttempted)), |view, failure|
                    view.child(detail("Recovery", recovery_reason(failure).into(), cx)))
            .when(row.phase == QueuePhase::NeedsReview, |view| view.child(
                div().text_xs().whitespace_normal().text_color(cx.theme().muted_foreground)
                    .child("Review this component in Plan. It stays out of transfers until its issue is resolved.")))
            .when(row.phase == QueuePhase::Unresolved, |view| view.child(
                div().text_xs().text_color(cx.theme().muted_foreground)
                    .child("No approved source is selected for this component. Failed-only retry excludes it.")))
            .when_some(self.batch_flow.activity.as_ref().zip(row.transfer), |view, (activity, transfer)| {
                view.when_some(torrent_activity::render_component_transfer(
                    &activity.torrents, transfer, activity.phase, cx), |view, transfer| view.child(transfer))
            })
    }

    fn render_activity_diagnostics(&self, cx: &mut Context<Self>) -> Div {
        let failure_groups = self.batch_flow.queue.failure_groups().len();
        // The attempted destination can change before a run binds. Only offer
        // the folder belonging to the queue whose results are displayed.
        let queue = &self.batch_flow.queue;
        let folder = if self.batch_flow.is_downloading() {
            queue
                .identity()
                .filter(|_| !queue.awaiting_seed())
                .map(|(folder, _)| folder)
        } else {
            self.activity_saved_run().map(|run| run.folder.as_path())
        };
        v_flex()
            .min_w_0()
            .p_3()
            .gap_2()
            .text_xs()
            .child(div().font_semibold().child("Run diagnostics"))
            .children(self.batch_flow.queue.failure_groups().take(12).map(|group| {
                v_flex().min_w_0().gap_2().p_2().border_1()
                    .border_color(cx.theme().border).rounded(cx.theme().radius)
                    .child(div().font_semibold().child(if group.diagnostics.is_some() {
                        format!("Torrent group · {}", count_label(group.count, "failed component", "failed components"))
                    } else {
                        format!("{} reported this failure", count_label(group.count, "component", "components"))
                    }))
                    .child(div().whitespace_normal().child(display_text(&group.detail)))
                    .when_else(group.diagnostics.is_some(), |view| {
                        view.when_some(group.diagnostics.as_deref(), |view, diagnostic| {
                            view.child(torrent_failure_details(diagnostic, cx))
                        })
                    }, |view| view.child(div().text_color(cx.theme().muted_foreground)
                        .child("This receipt has no torrent snapshot. Select a component for its recorded source and result. Peer and traffic history is unavailable.")))
            }))
            .when(failure_groups > 12, |view| view.child(div()
                .child(format!("{} more distinct failures. Filter State to Failed and select a component for details.", grouped(failure_groups - 12)))))
            .when_some(folder, |view, folder| {
                view.child(match folder.to_str() {
                    Some(path) => technical("diagnostics-folder", "Download folder", path, cx),
                    None => detail("Download folder", "The native path cannot be copied as text.".into(), cx),
                })
            })
            .when_some(self.batch_flow.recovery_error.as_ref(), |view, error| {
                view.child(detail("Recovery needs attention", display_text(error), cx))
            })
            .when_some(
                self.current_workspace_error(),
                |view, error| {
                    view.child(detail(
                        "Workspace check",
                        display_text(&error.to_string()),
                        cx,
                    ))
                },
            )
            .when(self.batch_flow.activity_lines.is_empty() && failure_groups == 0, |view| {
                view.child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child("No current component failures or recent run messages to show."),
                )
            })
            .when(!self.batch_flow.activity_lines.is_empty(), |view| view.child(
                div().font_semibold().child("Recent messages · This session · Up to 8 lines, no event timestamps")))
            .children(
                self.batch_flow
                    .activity_lines
                    .iter()
                    .skip(self.batch_flow.activity_lines.len().saturating_sub(8))
                    .map(|line| div()
                        .min_w_0()
                        .whitespace_normal()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .pt_1()
                        .font_family(cx.theme().mono_font_family.clone())
                        .child(super::presentation::wrapped(line))),
            )
    }

    fn render_activity_sharing(&self, cx: &mut Context<Self>) -> Div {
        let torrents: Vec<_> = self
            .sharing_view
            .torrents
            .iter()
            .map(|status| SharingTorrent {
                key: status.info_hash.clone(),
                payload: status
                    .review
                    .as_ref()
                    .map(sharing_payload)
                    .unwrap_or_else(|| SharingPayload {
                        info_hash: status.info_hash.clone(),
                        members: Vec::new(),
                    }),
                stopped_label: status.stopped_label.clone(),
                snapshot: status.snapshot,
                state: match status.state {
                    TorrentShareState::Checking => SharingState::Checking,
                    TorrentShareState::Sharing => SharingState::Sharing,
                    TorrentShareState::Paused => SharingState::Paused,
                    TorrentShareState::Stopped => SharingState::Stopped,
                    TorrentShareState::RatioStopped => SharingState::RatioStopped,
                    TorrentShareState::NeedsReview => SharingState::NeedsReview,
                    TorrentShareState::Unavailable => SharingState::Unavailable,
                },
                pending: status.pending,
                error: status.error.clone(),
                resume_available: status.resume_available,
            })
            .collect();
        v_flex()
            .min_w_0()
            .p_3()
            .gap_2()
            .text_xs()
            .child(div().whitespace_normal()
                .child("Manage continued uploads for this session. Grouped downloads in Components describe files using the same torrent."))
            .when_some(self.sharing_view.error.as_ref(), |view, error| {
                view.child(display_text(error))
            })
            .when(torrents.is_empty(), |view| {
                view.child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child("No approved torrent sharing is active for this session."),
                )
            })
            .child(sharing::render_give_back(
                &torrents,
                self.give_back_dismissed,
                None,
                cx,
            ))
    }

    fn partial_restart_button(
        &self,
        number: usize,
        label: SharedString,
        cx: &mut Context<Self>,
    ) -> Button {
        Button::new("activity-review-partial")
            .debug_selector(|| "activity-review-partial".into())
            .small()
            .label(label)
            .disabled(self.busy() || !self.preferences_ready())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.begin_batch_recovery(BatchRecoveryKind::Restart(number), cx);
            }))
    }

    fn render_activity_recovery(
        &self,
        review: &BatchRecoveryReview,
        cx: &mut Context<Self>,
    ) -> Div {
        v_flex()
            .flex_shrink_0()
            .min_w_0()
            .px_3()
            .py_2()
            .gap_1()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius)
            .bg(plan_card(cx))
            .text_xs()
            .child(
                div()
                    .font_semibold()
                    .text_sm()
                    .child(format!("{} review", review.kind.label())),
            )
            .child(div().child(format!(
                "{} eligible · {} recorded verified",
                grouped(review.runnable.len()),
                grouped(review.verified),
            )))
            .when_some(review.sharing_choice(), |view, choice| {
                let download_only = choice == BatchSharingChoice::DownloadOnly;
                let available = self.retry_sharing_available();
                view.child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(
                            div()
                                .debug_selector(|| "activity-retry-sharing-choice".into())
                                .font_semibold()
                                .child(review.sharing_label()),
                        )
                        .child(
                            Checkbox::new("activity-retry-download-only")
                                .label("Download only")
                                .checked(download_only)
                                .disabled(self.busy() || (download_only && !available))
                                .on_click(cx.listener(|this, value, _, cx| {
                                    this.set_retry_download_only(*value, cx)
                                })),
                        )
                        .when(!download_only && !available, |line| {
                            line.child(div().child("Sharing unavailable; choose Download only."))
                        }),
                )
            })
            .when_some(self.batch_flow.last_run.as_ref(), |view, run| {
                let folder = display_text(&run.folder.to_string_lossy());
                view.child(
                    div()
                        .id("activity-retry-folder")
                        .truncate()
                        .tooltip(full_text_tooltip(folder.clone()))
                        .child(format!("Download folder: {folder}")),
                )
            })
            .when(review.blocked > 0, |view| {
                view.child(div().child(format!(
                    "{} excluded.",
                    count_label(
                        review.blocked,
                        "blocked or unresolved component",
                        "blocked or unresolved components"
                    ),
                )))
            })
            .when(review.no_source > 0 || review.restart_partial > 0, |view| {
                view.child(
                    h_flex()
                        .gap_3()
                        .flex_wrap()
                        .when(review.no_source > 0, |line| {
                            line.child(div().child(format!(
                                "No selected source for {}.",
                                count_label(review.no_source, "component", "components")
                            )))
                        })
                        .when(review.restart_partial > 0, |line| {
                            line.child(div().child(format!(
                                "{} must start again.",
                                count_label(review.restart_partial, "component", "components")
                            )))
                        })
                        .when_some(review.first_restart, |line, number| {
                            line.child(self.partial_restart_button(
                                number,
                                format!("Review restart for component {number}…").into(),
                                cx,
                            ))
                        }),
                )
            })
    }

    fn render_activity_actions(
        &self,
        counts: QueueCounts,
        running: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let review = self.batch_flow.recovery.as_ref();
        let saved = self.activity_saved_run().is_some();
        // Use the whole selection, independent of the table filters. When only
        // failures remain, both reviews would offer the same transfers.
        let (finished, selected) = counts.transfer_progress();
        let unfinished = saved && finished < selected;
        let failed = saved && counts.failed > 0;
        let source_plan = self.source_plan_action().filter(|_| saved);
        h_flex()
            .flex_shrink_0()
            .min_w_0()
            .gap_2()
            .pt_2()
            .flex_wrap()
            .border_t_1()
            .border_color(cx.theme().border)
            .when_else(
                review.is_some(),
                |bar| {
                    let review = review.expect("recovery review checked");
                    bar.child(div().flex_1().min_w_0().text_xs().when(
                        self.activity_tab != ActivityTab::Components,
                        |summary| {
                            summary.child(format!(
                                "{} eligible · {} recorded verified · {}",
                                grouped(review.runnable.len()),
                                grouped(review.verified),
                                review.sharing_label(),
                            ))
                        },
                    ))
                    .child(
                        Button::new("activity-cancel-recovery")
                            .debug_selector(|| "activity-cancel-recovery".into())
                            .label("Cancel")
                            .disabled(self.busy())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.batch_flow.recovery = None;
                                this.batch_flow.recovery_error = None;
                                this.status = "Recovery canceled. Saved progress kept.".into();
                                this.activity_page = 0;
                                this.refresh_activity_page(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("activity-apply-recovery")
                            .debug_selector(|| "activity-apply-recovery".into())
                            .label(review.kind.label())
                            .primary()
                            .disabled(
                                self.busy()
                                    || review.runnable.is_empty()
                                    || (review.sharing_choice()
                                        == Some(BatchSharingChoice::ShareVerified)
                                        && !self.retry_sharing_available()),
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.accept_batch_recovery(cx))),
                    )
                },
                |bar| {
                    bar.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(if counts.total == 0 {
                                "Review a download in Plan to start a run."
                            } else if running {
                                "Stop keeps this approved run and its verified output."
                            } else if !saved {
                                "Reopen the download folder in Plan to review this run."
                            } else if (unfinished || failed) && !self.preferences_ready() {
                                if self.loading_preferences {
                                    "Loading source settings before retry."
                                } else {
                                    "Choose Retry in Settings to reload preferences."
                                }
                            } else if unfinished && failed {
                                "Review all unfinished transfers or just the failures."
                            } else if unfinished {
                                "Review unfinished transfers before continuing."
                            } else if failed {
                                "Review failed transfers before retrying."
                            } else if let Some(action) = source_plan {
                                action.guidance()
                            } else {
                                "Check the current files in Handoff."
                            }),
                    )
                    .when(unfinished, |bar| {
                        let (id, label) = if counts.stopped > 0 || counts.not_attempted > 0 {
                            ("activity-resume-run", "Resume")
                        } else {
                            ("activity-retry-remaining", "Retry remaining…")
                        };
                        bar.child(
                            Button::new(id)
                                .debug_selector(move || id.into())
                                .label(label)
                                .primary()
                                .disabled(self.busy() || !self.preferences_ready())
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.resume_batch_download(cx)),
                                ),
                        )
                    })
                    .when(failed, |bar| {
                        bar.child(
                            Button::new("activity-retry-failed")
                                .debug_selector(|| "activity-retry-failed".into())
                                .label("Retry failed…")
                                .when(!unfinished, |button| button.primary())
                                .disabled(self.busy() || !self.preferences_ready())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.begin_batch_recovery(BatchRecoveryKind::Failed, cx)
                                })),
                        )
                    })
                    .when_some(source_plan, |bar, action| {
                        bar.child(
                            Button::new("activity-prepare-remaining-sources")
                                .debug_selector(|| "activity-prepare-remaining-sources".into())
                                .label(action.label())
                                .when(!unfinished && !failed, |button| button.primary())
                                .disabled(self.busy())
                                .on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.prepare_remaining_sources(cx)
                                    }),
                                ),
                        )
                    })
                    .when(saved, |bar| {
                        bar.child(
                            Button::new("activity-view-handoff")
                                .debug_selector(|| "activity-view-handoff".into())
                                .label("View Handoff")
                                .when(!unfinished && !failed && source_plan.is_none(), |button| {
                                    button.primary()
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_current_batch_handoff(cx)
                                })),
                        )
                    })
                },
            )
    }
}

/// Details keep the exact byte count available without covering adjacent rows.
fn component_size(bytes: u64) -> String {
    let compact = format_bytes(bytes);
    if bytes < 1024 {
        return compact;
    }
    format!("{compact} ({} bytes)", grouped(bytes))
}

/// Match QueueFilter against the existing run counters, independently of
/// the catalog and search filters that determine the visible row count.
fn run_state_count(counts: QueueCounts, filter: QueueFilter) -> usize {
    match filter {
        QueueFilter::All => counts.total,
        QueueFilter::Queued => counts.queued,
        QueueFilter::Active => counts.active + counts.verifying,
        QueueFilter::Verified => counts.verified,
        QueueFilter::Failed => counts.failed,
        QueueFilter::Unresolved => counts.unresolved,
        QueueFilter::NeedsReview => counts.needs_review,
        QueueFilter::Skipped => counts.skipped,
        QueueFilter::NotAttempted => counts.not_attempted,
        QueueFilter::Stopped => counts.stopped,
        QueueFilter::Remaining => counts
            .total
            .saturating_sub(counts.verified + counts.skipped),
    }
}

fn run_label(counts: QueueCounts, phase: Option<DownloadPhase>, running: bool) -> &'static str {
    if running {
        return match phase {
            // The last row can finish before another torrent reports a new phase.
            Some(DownloadPhase::Verifying) if counts.verifying > 0 => "Verifying components",
            Some(DownloadPhase::Finalizing) => "Checking run outcomes",
            _ => "Download in progress",
        };
    }
    if counts.total == 0 {
        "No approved run"
    } else if phase == Some(DownloadPhase::Stopped) {
        "Run stopped"
    } else if phase == Some(DownloadPhase::Failed) && counts.failed == 0 {
        "Run ended on error"
    } else if counts.stopped + counts.not_attempted + counts.queued > 0 {
        "Run stopped"
    } else if counts.failed > 0 {
        "Finished with failures"
    } else if counts.verified == counts.total {
        "All components recorded as verified"
    } else if counts.unresolved + counts.needs_review > 0 {
        "Finished · needs attention"
    } else {
        "Run finished"
    }
}

fn total(label: &'static str, count: usize, color: Hsla, icon: Option<IconName>, cx: &App) -> Div {
    h_flex()
        .gap_1()
        .text_color(if count == 0 {
            cx.theme().muted_foreground
        } else {
            color
        })
        .when_some(icon.filter(|_| count > 0), |line, icon| {
            line.child(Icon::new(icon).with_size(px(12.)))
        })
        .child(
            div()
                .when(count > 0, |number| number.font_semibold())
                .child(grouped(count)),
        )
        .child(label)
}

fn component_text(id: &'static str, label: &'static str, text: &str, cx: &App) -> Div {
    if crate::activity::queue::possibly_clipped(text) {
        return detail(
            label,
            format!(
                "{}\nFull value unavailable for copying.",
                super::presentation::wrapped(text)
            )
            .into(),
            cx,
        );
    }
    compact_technical(id, label, text, cx)
}

fn detail(label: &'static str, text: SharedString, cx: &App) -> Div {
    v_flex()
        .min_w_0()
        .gap_1()
        .text_xs()
        .child(div().font_semibold().child(label))
        .child(
            div()
                .whitespace_normal()
                .text_color(cx.theme().muted_foreground)
                .child(text),
        )
}

fn torrent_failure_details(diagnostic: &TorrentFailureDiagnostics, cx: &App) -> Div {
    v_flex().min_w_0().gap_2().text_xs()
        .child(detail("Torrent group at failure", format!("{} · {} elapsed",
            diagnostic.phase.label(), clock(diagnostic.elapsed_ms / 1000)).into(), cx))
        .when_some(diagnostic.no_progress_ms, |view, idle| view.child(detail(
            "Time without new verified file progress", clock(idle / 1000).into(), cx)))
        .child(detail("Peers / seeders", format!("{} / {}",
            diagnostic.connected_peers.map_or_else(|| "unknown".to_owned(), |value| value.to_string()),
            diagnostic.seeders.map_or_else(|| "unknown".to_owned(), |value| value.to_string())).into(), cx))
        .child(detail("Network payload received", diagnostic.received_bytes
            .map_or_else(|| "Not recorded".to_owned(), format_bytes).into(), cx))
        .child(detail("Verified selected-file coverage", format!("{} / {} · {} of {} files unfinished",
            format_bytes(diagnostic.verified_member_bytes), format_bytes(diagnostic.selected_member_bytes),
            diagnostic.unfinished_members, diagnostic.selected_members).into(), cx))
        .child(technical("torrent-identity","Torrent identity", &diagnostic.info_hash,cx))
        .child(div().text_color(cx.theme().muted_foreground).whitespace_normal()
            .child("Verified files are kept. Retry failed reviews only eligible failed components; source changes require a new Plan review."))
}

fn recovery_reason(failure: RecoveryFailure) -> &'static str {
    match failure {
        RecoveryFailure::RestartPartial => {
            "Select this component and choose Review partial restart… beside Details."
        }
        _ => failure.label(),
    }
}

fn current_eta(row: QueueRowView<'_>) -> Option<u64> {
    if !matches!(row.phase, QueuePhase::Active) {
        return None;
    }
    let (received, total) = row.bytes?;
    row.rate
        .filter(|rate| rate.is_current(Instant::now()))?
        .eta(received, (total > 0).then_some(total))
        .map(|eta| eta.as_secs())
}

fn percent(value: u64, total: u64) -> f32 {
    if total == 0 {
        0.
    } else {
        (value.min(total) as f64 / total as f64 * 100.) as f32
    }
}

pub(super) fn activity_scroll(
    id: &'static str,
    label: &'static str,
    scroll: &ScrollHandle,
    content: impl IntoElement,
    cx: &App,
) -> Div {
    let observed = scroll.clone();
    let more = has_more_below(scroll);
    v_flex()
        .relative()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .on_children_prepainted(move |_, window, _| {
            if has_more_below(&observed) != more {
                window.request_animation_frame();
            }
        })
        .child(
            v_flex()
                .id(id)
                .role(Role::Group)
                .aria_label(label)
                .w_full()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .lock_scroll_axis()
                .pr_3()
                .child(content),
        )
        .child(Scrollbar::vertical(scroll).mode(ScrollbarMode::Always))
        .child(
            div()
                .h(px(18.))
                .flex_shrink_0()
                .text_center()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .when(more, |hint| hint.child("↓ More below")),
        )
}

#[cfg(test)]
mod tests {
    use super::{ACTIVITY_PAGE_SIZE, ActivityTab, BatchRecoveryKind, FetcherWindow, Section};
    use crate::activity::queue::QueueSeed;
    use crate::activity::{ActivityWriter, DownloadPhase, QueueFilter};
    use crate::batch_workflow::BatchApproval;
    use crate::catalog_browser::CatalogBrowser;
    use crate::table_controls::TableSort;
    use crate::theme;
    use crate::window::batch_flow::{BatchOperation, BatchRunResult};
    use crate::window::{Work, recovery::DownloadAction};
    use gpui::{
        AppContext, Context, Entity, Focusable as _, KeyUpEvent, Keystroke, TestAppContext,
        VisualTestContext, point, px, size,
    };
    use retro_fetcher::application::{
        BatchSession, BatchSharingChoice, DownloadProgress, RowOutcome, Session, SourcePreferences,
        TorrentShareState, TorrentShareStatus,
    };
    use retro_fetcher::sources::SourceId;
    use std::fs;
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    #[test]
    fn component_sizes_preserve_exact_counts_without_repeating_byte_units() {
        assert_eq!(super::component_size(256), "256 B");
        assert_eq!(super::component_size(131_072), "128.0 KiB (131,072 bytes)");
        assert_eq!(
            super::component_size(456_729_600),
            "435.6 MiB (456,729,600 bytes)"
        );
    }

    #[test]
    fn batch_heading_tracks_current_verification_after_a_row_finishes() {
        let mut counts = super::QueueCounts {
            total: 2,
            active: 1,
            verifying: 1,
            ..Default::default()
        };
        let phase = Some(DownloadPhase::Verifying);
        assert_eq!(super::run_state_count(counts, QueueFilter::Active), 2);
        assert_eq!(super::run_state_count(counts, QueueFilter::Remaining), 2);
        assert_eq!(
            super::run_label(counts, phase, true),
            "Verifying components"
        );

        // The other torrent can still be finding metadata without a fresh rate sample.
        counts.verifying = 0;
        counts.verified = 1;
        assert_eq!(
            super::run_label(counts, phase, true),
            "Download in progress"
        );

        counts.active = 0;
        counts.verified = 2;
        assert_eq!(super::run_state_count(counts, QueueFilter::Active), 0);
        assert_eq!(super::run_state_count(counts, QueueFilter::Remaining), 0);
        assert_eq!(
            super::run_label(counts, Some(DownloadPhase::Finalizing), true),
            "Checking run outcomes"
        );
        assert_eq!(
            super::run_label(counts, phase, false),
            "All components recorded as verified"
        );
    }

    fn offline_window(
        folder: &Path,
        cx: &mut TestAppContext,
    ) -> (Entity<FetcherWindow>, VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            FetcherWindow::bind_activity_keys(cx);
        });
        let path = folder.join("preferences.json");
        let window = cx.open_window(size(px(1000.), px(680.)), move |window, cx| {
            let view = cx.new(|cx| {
                FetcherWindow::with_catalog_browser_factory(
                    theme::Preference::for_test(),
                    Some(path),
                    CatalogBrowser::initialize,
                    window,
                    cx,
                )
            });
            gpui_base::Root::new(view, window, cx)
        });
        window
            .update(cx, |_, window, _| window.activate_window())
            .unwrap();
        cx.run_until_parked();
        let view = window.root(cx).unwrap().read_with(cx, |root, _| {
            root.view()
                .clone()
                .downcast::<FetcherWindow>()
                .ok()
                .unwrap()
        });
        (view, VisualTestContext::from_window(*window, cx))
    }

    fn approved_run(folder: &Path, label: &str, rows: usize) -> (BatchApproval, PathBuf) {
        let path = folder.join(format!("{label}.json"));
        let roms = (1..=rows)
            .map(|row| {
                format!(
                    r#"{{"name":"{label}-{row:04}.bin","size":3,
                    "hashes":{{"md5":"900150983cd24fb0d6963f7d28e17f72"}},
                    "source":{{"internet_archive":{{"item_id":"owned-fixture",
                    "file_path":"{label}-{row:04}.bin","file_size":3,
                    "file_md5":"900150983cd24fb0d6963f7d28e17f72"}}}}}}"#
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let digest = "a".repeat(64);
        fs::write(
            &path,
            format!(r#"{{"schema_version":2,"catalog":{{"sha256":"{digest}","header":{{"name":"{label}"}}}},
                "sets":[{{"name":"Owned set","roms":[{roms}]}}]}}"#),
        )
        .unwrap();
        let mut draft = BatchSession::new();
        draft
            .add_session(Session::open_plan(&path).unwrap())
            .unwrap();
        let mut preferences = SourcePreferences::default();
        preferences.set_enabled(SourceId::InternetArchiveItems, true);
        let mut approval = BatchApproval::prepare(&draft, &preferences).unwrap();
        let destination = folder.join(label);
        approval
            .run_mut()
            .approve_download_destination(&destination, &preferences)
            .unwrap();
        (approval, destination)
    }

    fn frame(cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
    }

    fn click(selector: &'static str, cx: &mut VisualTestContext) {
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("Expected a visible {selector} control"));
        cx.simulate_click(bounds.center(), Default::default());
        frame(cx);
    }

    fn activate(key: &'static str, cx: &mut VisualTestContext) {
        cx.simulate_keystrokes(key);
        cx.simulate_event(KeyUpEvent {
            keystroke: Keystroke::parse(key).unwrap(),
        });
        frame(cx);
    }

    fn deliver_progress(
        view: &Entity<FetcherWindow>,
        writer: &ActivityWriter,
        cx: &mut VisualTestContext,
    ) {
        view.update(cx, |view, cx| {
            assert!(view.update_activity(writer).queue_changed);
            view.refresh_activity_page(cx);
            cx.notify();
        });
        frame(cx);
    }

    fn start_activity_run(
        view: &Entity<FetcherWindow>,
        approval: &BatchApproval,
        folder: &Path,
        stop: Arc<AtomicBool>,
        cx: &mut VisualTestContext,
    ) -> ActivityWriter {
        view.update(cx, |view, cx| {
            view.section = Section::Activity;
            view.show_batch_activity = true;
            let attempt = view
                .batch_flow
                .begin_operation(BatchOperation::Download)
                .unwrap();
            view.batch_flow.queue.begin_attempt(attempt);
            let writer = view.begin(
                Work::Download {
                    folder: folder.to_path_buf(),
                    stop,
                    action: DownloadAction::Batch,
                },
                cx,
            );
            writer.seed_queue(
                QueueSeed::from_run(
                    approval.run(),
                    folder,
                    attempt,
                    None,
                    DownloadPhase::Transferring,
                )
                .unwrap(),
            );
            writer
        })
    }

    #[gpui::test]
    fn activity_filters_can_be_cleared_before_opening_a_run(cx: &mut TestAppContext) {
        let owned = tempfile::tempdir().unwrap();
        let (view, ref mut cx) = offline_window(owned.path(), cx);
        view.update(cx, |view, cx| {
            view.section = Section::Activity;
            view.set_activity_queue_filter(QueueFilter::Failed, cx);
        });
        frame(cx);
        assert!(cx.debug_bounds("activity-empty-clear").is_none());
        assert!(cx.debug_bounds("activity-clear-filters").is_some());
        click("activity-clear-filters", cx);
        assert!(cx.debug_bounds("activity-clear-filters").is_none());
        view.read_with(cx, |view, _| {
            assert_eq!(view.batch_flow.queue.filter(), QueueFilter::All);
        });
    }

    #[gpui::test]
    fn activity_tabs_retain_component_identity_and_detail_focus(cx: &mut TestAppContext) {
        let owned = tempfile::tempdir().unwrap();
        let (approval, folder) = approved_run(owned.path(), "component", 235);
        let (view, ref mut cx) = offline_window(owned.path(), cx);
        let stop = Arc::new(AtomicBool::new(false));
        let writer = start_activity_run(&view, &approval, &folder, stop.clone(), cx);
        deliver_progress(&view, &writer, cx);

        click("activity-components-tab", cx);
        cx.simulate_keystrokes("tab");
        frame(cx);
        cx.update(|window, cx| {
            assert!(
                view.read(cx)
                    .activity_search
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
            );
        });
        cx.simulate_input("COMPONENT");

        let sort = TableSort {
            column: 0,
            descending: true,
        };
        let catalog = view.update(cx, |view, cx| {
            let catalog = view.batch_flow.queue.catalogs()[0].id;
            view.select_activity_catalog(Some(catalog), cx);
            view.set_activity_queue_filter(QueueFilter::Remaining, cx);
            view.activity_table.update(cx, |table, cx| {
                table.delegate_mut().sort = Some(sort);
                cx.notify();
            });
            catalog
        });
        cx.run_until_parked();
        view.update(cx, |view, cx| {
            assert_eq!(view.batch_flow.queue.visible_len(), 235);
            view.page_activity(1, cx);
            view.activity_table
                .update(cx, |table, cx| table.set_selected_row(14, cx));
        });
        frame(cx);
        assert!(cx.debug_bounds("activity-clear-filters").is_some());
        assert!(cx.debug_bounds("activity-empty-clear").is_none());
        let (ordinal, origin) = view.read_with(cx, |view, _| {
            let ordinal = view.activity_selected_row.unwrap();
            assert_eq!(ordinal, 21);
            (ordinal, view.batch_flow.queue.row(ordinal).unwrap().origin)
        });
        assert!(
            cx.debug_bounds("activity-details-close").is_none(),
            "selection alone discloses no details"
        );
        let (details, close) = view.read_with(cx, |view, _| {
            (
                view.activity_focus.details.clone(),
                view.activity_focus.close.clone(),
            )
        });
        cx.update(|window, cx| details.focus(window, cx));
        activate("enter", cx);
        cx.update(|window, _| assert!(close.is_focused(window)));
        let close_button = cx.debug_bounds("activity-details-close").unwrap();
        let details_button = cx.debug_bounds("activity-details").unwrap();
        let previous = cx.debug_bounds("activity-page-previous").unwrap();
        let next = cx.debug_bounds("activity-page-next").unwrap();
        assert!(
            details_button.left() - next.right() > next.left() - previous.right(),
            "Details must be visually separate from the page controls"
        );
        assert!(
            close_button.origin.x > details_button.origin.x
                && close_button.origin.y < details_button.origin.y,
            "the inspector stays beside the list at minimum window size"
        );
        let table_offset = view.update(cx, |view, cx| {
            let table = view.activity_table.read(cx);
            let scroll = table.vertical_scroll_handle.0.borrow();
            scroll.base_handle.set_offset(point(px(0.), px(-320.)));
            scroll.base_handle.offset().y
        });
        assert!(table_offset < px(-200.));
        frame(cx);

        click("activity-catalog-scope", cx);
        view.read_with(cx, |view, _| assert!(view.show_batch_activity));
        click("activity-components-tab", cx);
        for (movement, key, tab) in [
            ("right", "enter", ActivityTab::Diagnostics),
            ("end", "space", ActivityTab::Sharing),
        ] {
            cx.simulate_keystrokes(movement);
            frame(cx);
            view.read_with(cx, |view, _| assert_ne!(view.activity_tab, tab));
            let focus = cx.update(|window, cx| window.focused(cx).unwrap());
            activate(key, cx);
            cx.update(|window, _| assert!(focus.is_focused(window)));
            view.read_with(cx, |view, _| assert_eq!(view.activity_tab, tab));
        }

        for row in [235, ordinal] {
            let row_origin =
                view.read_with(cx, |view, _| view.batch_flow.queue.row(row).unwrap().origin);
            writer.report_download(DownloadProgress::RowStarted {
                row,
                origin: Some(row_origin),
                name: "Synthetic transfer",
                source: None,
                expected_digest: None,
            });
            writer.report_download(DownloadProgress::Transferring {
                received: 2,
                total: 3,
                rate: None,
            });
        }
        deliver_progress(&view, &writer, cx);
        cx.simulate_keystrokes("home");
        activate("enter", cx);
        view.read_with(cx, |view, _| {
            assert_eq!(view.activity_tab, ActivityTab::Components);
            assert!(view.activity_details_open);
        });
        cx.simulate_keystrokes("tab");
        frame(cx);
        cx.update(|window, _| {
            assert!(
                close.is_focused(window),
                "returning to Components should restore the focused Close button"
            );
        });
        let copy_values = view.read_with(cx, |view, cx| {
            assert_eq!(view.activity_selected_row, Some(ordinal));
            assert_eq!(view.activity_page, 1);
            let table = view.activity_table.read(cx);
            assert_eq!(table.selected_row(), Some(14));
            assert_eq!(
                table
                    .vertical_scroll_handle
                    .0
                    .borrow()
                    .base_handle
                    .offset()
                    .y,
                table_offset
            );
            assert_eq!(view.batch_flow.queue.query(), "component");
            assert_eq!(view.activity_search.read(cx).value().as_ref(), "COMPONENT");
            assert_eq!(view.batch_flow.queue.catalog_filter(), Some(catalog));
            assert_eq!(view.batch_flow.queue.filter(), QueueFilter::Remaining);
            assert_eq!(view.batch_flow.queue.sort(), Some(sort));
            assert!(view.activity_details_open);
            let component = view.activity_component(cx).unwrap();
            assert_eq!(component.origin, origin);
            assert_eq!(component.name.as_ref(), "component-0021.bin");
            assert_eq!(component.bytes, Some((2, 3)));
            let (_, digest) = component.expected_digest.unwrap();
            [component.name.to_string(), digest.to_owned()]
        });

        assert!(cx.debug_bounds("stop-current-work").is_some());
        // Tab from Close visits the filename and digest before Stop.
        for expected in copy_values {
            cx.simulate_keystrokes("tab");
            activate("enter", cx);
            let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
            assert_eq!(copied, Some(expected));
            assert!(!stop.load(Ordering::Relaxed));
        }
        cx.simulate_keystrokes("tab");
        activate("enter", cx);
        assert!(stop.load(Ordering::Relaxed));
        cx.update(|window, cx| close.focus(window, cx));
        activate("space", cx);
        assert!(cx.debug_bounds("activity-details-close").is_none());
        cx.update(|window, _| assert!(details.is_focused(window)));
        writer.report_download(DownloadProgress::Verifying);
        deliver_progress(&view, &writer, cx);
        assert!(cx.debug_bounds("activity-details-close").is_none());

        activate("enter", cx);
        cx.update(|window, _| assert!(close.is_focused(window)));
        view.update(cx, |view, cx| {
            view.set_activity_queue_filter(QueueFilter::Failed, cx)
        });
        frame(cx);
        assert!(cx.debug_bounds("activity-details-close").is_none());
        cx.update(|window, cx| {
            assert!(view.read(cx).activity_focus.empty_table.is_focused(window));
        });

        assert!(cx.debug_bounds("activity-empty-clear").is_some());
        assert!(cx.debug_bounds("activity-clear-filters").is_none());

        // Filtering after closing the panel can disable the focused Details button.
        view.update(cx, |view, cx| {
            view.set_activity_queue_filter(QueueFilter::Remaining, cx);
            view.activity_table
                .update(cx, |table, cx| table.set_selected_row(0, cx));
        });
        frame(cx);
        cx.update(|window, cx| {
            assert!(view.read(cx).activity_component(cx).is_some());
            details.focus(window, cx);
        });
        view.update(cx, |view, cx| {
            view.set_activity_queue_filter(QueueFilter::Failed, cx)
        });
        frame(cx);
        cx.update(|window, cx| {
            assert!(
                view.read(cx).activity_focus.empty_table.is_focused(window),
                "focus must leave Details when the selected component disappears"
            );
        });
    }

    #[gpui::test]
    fn activity_tabs_live_sort_keeps_open_details_across_pages(cx: &mut TestAppContext) {
        let owned = tempfile::tempdir().unwrap();
        let (approval, folder) = approved_run(owned.path(), "component", 235);
        let (view, ref mut cx) = offline_window(owned.path(), cx);
        let writer = start_activity_run(
            &view,
            &approval,
            &folder,
            Arc::new(AtomicBool::new(false)),
            cx,
        );
        deliver_progress(&view, &writer, cx);
        view.update(cx, |view, cx| {
            view.set_activity_queue_filter(QueueFilter::Remaining, cx);
            view.activity_table.update(cx, |table, cx| {
                table.delegate_mut().sort = Some(TableSort {
                    column: 2,
                    descending: true,
                });
                cx.notify();
            });
        });
        cx.run_until_parked();
        view.update(cx, |view, cx| {
            view.page_activity(1, cx);
            view.activity_table
                .update(cx, |table, cx| table.set_selected_row(0, cx));
        });
        frame(cx);
        let (ordinal, origin) = view.read_with(cx, |view, _| {
            let ordinal = view.activity_selected_row.unwrap();
            assert_eq!(
                view.batch_flow.queue.visible_position(ordinal),
                Some(ACTIVITY_PAGE_SIZE)
            );
            (ordinal, view.batch_flow.queue.row(ordinal).unwrap().origin)
        });
        let (details, close) = view.read_with(cx, |view, _| {
            (
                view.activity_focus.details.clone(),
                view.activity_focus.close.clone(),
            )
        });
        cx.update(|window, cx| details.focus(window, cx));
        activate("enter", cx);
        cx.update(|window, _| assert!(close.is_focused(window)));
        view.update(cx, |view, cx| {
            view.activity_table
                .read(cx)
                .vertical_scroll_handle
                .0
                .borrow()
                .base_handle
                .set_offset(point(px(0.), px(-320.)));
            assert!(view.activity_details_scroll.max_offset().y >= px(20.));
            view.activity_details_scroll
                .set_offset(point(px(0.), px(-20.)));
            cx.notify();
        });
        frame(cx);

        writer.report_download(DownloadProgress::RowStarted {
            row: ordinal,
            origin: Some(origin),
            name: "Synthetic transfer",
            source: None,
            expected_digest: None,
        });
        writer.report_download(DownloadProgress::Transferring {
            received: 2,
            total: 3,
            rate: None,
        });
        deliver_progress(&view, &writer, cx);

        view.read_with(cx, |view, cx| {
            assert_eq!(view.batch_flow.queue.visible_position(ordinal), Some(0));
            assert_eq!(view.activity_selected_row, Some(ordinal));
            assert_eq!(view.activity_page, 1);
            let table = view.activity_table.read(cx);
            assert!(table.delegate().displayed_row(ordinal).is_none());
            assert!(
                view.activity_details_open,
                "live sort moved the component, which still matches the filter"
            );
            assert_eq!(
                table
                    .vertical_scroll_handle
                    .0
                    .borrow()
                    .base_handle
                    .offset()
                    .y,
                px(-320.)
            );
            assert_eq!(view.activity_details_scroll.offset().y, px(-20.));
            let component = view.activity_component(cx).unwrap();
            assert_eq!(component.origin, origin);
            assert_eq!(component.bytes, Some((2, 3)));
        });
        assert!(cx.debug_bounds("activity-details-close").is_some());
        cx.update(|window, _| assert!(close.is_focused(window)));

        activate("space", cx);
        assert!(cx.debug_bounds("activity-details-close").is_none());
        cx.update(|window, cx| {
            assert!(
                view.read(cx)
                    .activity_table
                    .focus_handle(cx)
                    .is_focused(window)
            )
        });

        view.update(cx, |view, cx| view.page_activity(-1, cx));
        frame(cx);
        cx.update(|window, cx| details.focus(window, cx));
        activate("enter", cx);
        assert!(cx.debug_bounds("activity-details-close").is_some());
        view.update(cx, |view, cx| view.page_activity(1, cx));
        frame(cx);
        assert!(cx.debug_bounds("activity-details-close").is_none());
    }

    #[gpui::test]
    fn activity_run_change_invalidates_detail_and_keeps_session_sharing(cx: &mut TestAppContext) {
        let owned = tempfile::tempdir().unwrap();
        let (first, first_folder) = approved_run(owned.path(), "first", 1);
        let (second, second_folder) = approved_run(owned.path(), "second", 3);
        let (view, ref mut cx) = offline_window(owned.path(), cx);
        let install = |view: &mut FetcherWindow,
                       approval: &BatchApproval,
                       folder: &Path,
                       failure: &str,
                       cx: &mut Context<FetcherWindow>| {
            let mut status = approval.run().workspace_status(folder).unwrap();
            status.rows[0].outcome = RowOutcome::Failed;
            status.rows[0].detail = Some(failure.into());
            let queue = QueueSeed::from_run(
                approval.run(),
                folder,
                0,
                Some(&status),
                DownloadPhase::Finished,
            )
            .unwrap();
            view.batch_flow.queue.replace(queue);
            view.batch_flow.last_run = Some(BatchRunResult::opened(
                folder.to_path_buf(),
                approval.run().saved_plan_sha256().unwrap().to_owned(),
                approval.review(),
                Ok(status),
            ));
            view.batch_flow.activity_folder = Some(folder.to_path_buf());
            view.refresh_activity_page(cx);
            cx.notify();
        };
        let shared_hash = "d".repeat(40);
        view.update(cx, |view, cx| {
            view.section = Section::Activity;
            view.show_batch_activity = true;
            view.sharing_view.torrents.push(TorrentShareStatus {
                info_hash: shared_hash.clone(),
                review: None,
                stopped_label: None,
                snapshot: None,
                state: TorrentShareState::Sharing,
                pending: false,
                resume_available: false,
                error: None,
            });
            install(view, &first, &first_folder, "First run evidence", cx);
        });
        frame(cx);
        // The only selected transfer failed. A broader retry would duplicate it.
        assert!(cx.debug_bounds("activity-retry-failed").is_some());
        assert!(cx.debug_bounds("activity-retry-remaining").is_none());
        assert!(cx.debug_bounds("activity-resume-run").is_none());
        assert!(cx.debug_bounds("activity-view-handoff").is_some());
        let first_identity = view.read_with(cx, |view, _| {
            assert_eq!(view.activity_selected_row, Some(1));
            view.activity_run_key.clone().unwrap()
        });
        click("activity-details", cx);
        assert!(cx.debug_bounds("activity-details-close").is_some());
        click("activity-sharing-tab", cx);
        assert!(cx.debug_bounds("activity-pause-sharing").is_some());
        assert!(cx.debug_bounds("activity-resume-sharing").is_none());
        assert!(cx.debug_bounds("activity-stop-sharing").is_some());
        click("dismiss-give-back", cx);
        view.update(cx, |view, cx| {
            install(view, &second, &second_folder, "Second run evidence", cx)
        });
        frame(cx);
        assert!(
            cx.debug_bounds("activity-stop-sharing").is_some(),
            "the current session controls survive a run change"
        );
        assert!(cx.debug_bounds("show-give-back").is_some());
        click("show-give-back", cx);

        click("activity-diagnostics-tab", cx);
        view.read_with(cx, |view, _| {
            assert_ne!(view.activity_run_key.as_ref().unwrap().0, first_identity.0);
            assert_ne!(view.activity_run_key.as_ref().unwrap().1, first_identity.1);
            assert_eq!(view.sharing_view.torrents[0].info_hash, shared_hash);
            let mut failures = view.batch_flow.queue.failure_groups();
            assert_eq!(failures.len(), 1);
            assert_eq!(&*failures.next().unwrap().detail, "Second run evidence");
        });
        click("activity-components-tab", cx);
        assert!(cx.debug_bounds("activity-details-close").is_none());
        view.read_with(cx, |view, _| {
            assert_eq!(view.activity_selected_row, Some(1));
            let row = view.batch_flow.queue.row(1).unwrap();
            assert_eq!(row.name.as_ref(), "second-0001.bin");
            assert_eq!(row.detail.map(AsRef::as_ref), Some("Second run evidence"));
        });

        // A previous saved run cannot supply actions for this queue.
        view.update(cx, |view, cx| {
            view.batch_flow.last_run.as_mut().unwrap().folder = first_folder;
            cx.notify();
        });
        frame(cx);
        for action in [
            "activity-resume-run",
            "activity-retry-remaining",
            "activity-retry-failed",
            "activity-prepare-remaining-sources",
            "activity-view-handoff",
        ] {
            assert!(cx.debug_bounds(action).is_none(), "{action}");
        }
    }

    #[gpui::test]
    fn activity_recovery_shows_exact_retry_scope_from_failed_and_resume(cx: &mut TestAppContext) {
        let owned = tempfile::tempdir().unwrap();
        let (approval, folder) = approved_run(owned.path(), "retry", 5);
        let run = approval.run();
        let fingerprint = run.saved_plan_sha256().unwrap();
        let plan = run.approved_workspace_plan_path(&folder).unwrap();
        let marker = plan.with_file_name("reviewed-plan.sha256");
        fs::write(&marker, fingerprint).unwrap();
        let receipt = plan.with_file_name("results-owned-test.jsonl");
        let rows = run.reviewed_rows().unwrap();
        let mut file = fs::File::create(&receipt).unwrap();
        // Seed the normal result reader with receipts for this exact approved workspace.
        // Only metadata is needed to review the retry, and no transfer is started.
        for (index, outcome, failure) in [
            (2, "failed", r#""restart_partial""#),
            (0, "verified", "null"),
            (3, "stopped", "null"),
            (1, "failed", "null"),
        ] {
            let row = &rows[index];
            writeln!(
                file,
                concat!(
                    r#"{{"plan_sha256":"{0}","row_index":{1},"origin":{{"catalog":"{2}","row":{3}}},"#,
                    r#""set_index":1,"rom":"{4}","source":{{"internet_archive":{{"item_id":"owned-fixture","#,
                    r#""file_path":"{4}","file_size":3,"file_md5":"900150983cd24fb0d6963f7d28e17f72"}}}},"#,
                    r#""outcome":"{5}","failure_kind":{6}}}"#,
                ),
                fingerprint,
                row.row,
                row.origin.catalog,
                row.origin.row,
                row.name,
                outcome,
                failure,
            )
            .unwrap();
        }
        drop(file);
        let original_receipt = fs::read(receipt).unwrap();
        let status = run.workspace_status(&folder).unwrap();
        assert_eq!(
            status
                .rows
                .iter()
                .map(|row| row.outcome)
                .collect::<Vec<_>>(),
            [
                RowOutcome::Verified,
                RowOutcome::Failed,
                RowOutcome::Failed,
                RowOutcome::Stopped,
                RowOutcome::Pending
            ]
        );
        let seed =
            QueueSeed::from_run(run, &folder, 0, Some(&status), DownloadPhase::Stopped).unwrap();
        let (view, ref mut cx) = offline_window(owned.path(), cx);
        view.update(cx, |view, cx| {
            view.section = Section::Activity;
            view.show_batch_activity = true;
            view.preferences
                .set_enabled(SourceId::InternetArchiveItems, true);
            view.batch_flow.queue.replace(seed);
            let mut last = BatchRunResult::opened(
                folder.clone(),
                fingerprint.to_owned(),
                approval.review(),
                Ok(status.clone()),
            );
            last.stopped = true;
            view.batch_flow.last_run = Some(last);
            // A draft choice must not be used to authorize this saved retry.
            view.batch_flow.download_only = false;
            view.refresh_activity_page(cx);
            cx.notify();
        });
        frame(cx);
        click("activity-components-tab", cx);
        cx.simulate_keystrokes("tab");
        frame(cx);
        cx.simulate_input("0001.bin");
        view.update(cx, |view, cx| {
            assert_eq!(view.batch_flow.queue.query(), "0001.bin");
            view.set_activity_queue_filter(QueueFilter::Verified, cx);
        });
        frame(cx);

        for (tab, entry, kind, expected) in [
            (
                "activity-sharing-tab",
                "activity-retry-failed",
                BatchRecoveryKind::Failed,
                &[2][..],
            ),
            (
                "activity-diagnostics-tab",
                "activity-resume-run",
                BatchRecoveryKind::Remaining,
                &[2, 4, 5][..],
            ),
        ] {
            click(tab, cx);
            assert!(cx.debug_bounds("activity-resume-run").is_some());
            assert!(cx.debug_bounds("activity-retry-failed").is_some());
            assert!(cx.debug_bounds("activity-retry-remaining").is_none());
            assert!(cx.debug_bounds("activity-view-handoff").is_some());
            click(entry, cx);
            cx.run_until_parked();
            frame(cx);
            assert!(cx.debug_bounds("activity-apply-recovery").is_some());
            assert!(cx.debug_bounds("activity-retry-sharing-choice").is_some());
            view.read_with(cx, |view, cx| {
                assert_eq!(view.activity_tab, ActivityTab::Components);
                assert!(!view.activity_details_open);
                let review = view.batch_flow.recovery.as_ref().unwrap();
                assert!(review.kind == kind);
                assert_eq!(review.runnable, expected);
                assert_eq!(
                    review.sharing_choice(),
                    Some(BatchSharingChoice::DownloadOnly)
                );
                assert_eq!(
                    (review.verified, review.blocked, review.restart_partial),
                    (1, 1, 1)
                );
                let table = view.activity_table.read(cx).delegate();
                let displayed: Vec<_> = (0..table.len())
                    .map(|index| table.global_row(index).unwrap())
                    .collect();
                assert_eq!(displayed, expected);
            });
            click("activity-cancel-recovery", cx);
            view.read_with(cx, |view, cx| {
                assert!(view.batch_flow.recovery.is_none());
                assert!(view.work.is_none());
                assert_eq!(
                    &status,
                    view.batch_flow
                        .last_run
                        .as_ref()
                        .unwrap()
                        .status
                        .as_ref()
                        .unwrap()
                );
                assert_eq!(view.batch_flow.queue.query(), "0001.bin");
                assert_eq!(view.batch_flow.queue.filter(), QueueFilter::Verified);
                let table = view.activity_table.read(cx).delegate();
                assert_eq!(table.len(), 1);
                assert_eq!(table.global_row(0), Some(1));
            });
        }
        // The saved third component is still row 3 after search and filtering.
        // Build a malformed but correctly owned HTTP resume record for its locator.
        const KEY: &str = "02c79bce13ae57191bbd1318f6c6dbc2f52b948e8c43e15ecbf3ca4e513016de";
        let cache = plan.with_file_name("downloads");
        fs::create_dir_all(&cache).unwrap();
        let part = cache.join(format!("{KEY}.part"));
        let resume = cache.join(format!("{KEY}.resume.json"));
        let owner = format!(r#"{{"key":"{KEY}"}}"#);
        fs::write(&part, b"ab").unwrap();
        fs::write(&resume, &owner).unwrap();
        assert!(cx.debug_bounds("activity-review-partial").is_none());
        click("activity-retry-failed", cx);
        cx.run_until_parked();
        frame(cx);
        click("activity-review-partial", cx);
        cx.run_until_parked();
        frame(cx);
        assert!(cx.debug_bounds("activity-retry-sharing-choice").is_none());
        view.read_with(cx, |view, _| {
            let review = view.batch_flow.recovery.as_ref().unwrap();
            assert_eq!(review.kind, BatchRecoveryKind::Restart(3));
            assert!(review.sharing_choice().is_none());
            assert_eq!(review.runnable, [3]);
            let restart = review.restart.as_ref().unwrap();
            assert_eq!(restart.approval.bytes(), 2);
            assert!(restart.other_rows.is_empty());
        });
        click("activity-cancel-recovery", cx);
        assert_eq!(fs::read(&part).unwrap(), b"ab");
        assert_eq!(fs::read_to_string(&resume).unwrap(), owner);
        assert_eq!(run.workspace_status(&folder).unwrap(), status);
        view.update(cx, |view, cx| {
            view.batch_flow.queue.set_query("0003.bin");
            view.set_activity_queue_filter(QueueFilter::Failed, cx);
            view.select_activity_row(Some(3));
            view.refresh_activity_page(cx);
            cx.notify();
        });
        frame(cx);
        assert!(cx.debug_bounds("activity-review-partial").is_some());
        // The folder alone cannot identify which saved run owns the partial.
        let saved_fingerprint = view.update(cx, |view, cx| {
            cx.notify();
            std::mem::take(&mut view.batch_flow.last_run.as_mut().unwrap().fingerprint)
        });
        frame(cx);
        assert!(cx.debug_bounds("activity-review-partial").is_none());
        assert!(cx.debug_bounds("activity-retry-failed").is_none());
        view.update(cx, |view, cx| {
            view.batch_flow.last_run.as_mut().unwrap().fingerprint = saved_fingerprint;
            cx.notify();
        });
        frame(cx);
        click("activity-review-partial", cx);
        cx.run_until_parked();
        frame(cx);
        // Replacing the marker after review must not authorize a fresh checkpoint.
        let changed = format!(r#"{{"key":"{KEY}", "changed":true}}"#);
        fs::write(&resume, &changed).unwrap();
        click("activity-apply-recovery", cx);
        cx.run_until_parked();
        frame(cx);
        assert_eq!(fs::read(&part).unwrap(), b"ab");
        assert_eq!(fs::read_to_string(&resume).unwrap(), changed);
        view.read_with(cx, |view, _| {
            assert!(view.batch_flow.recovery.is_none());
            assert!(view.work.is_none());
        });
        let latest = run.workspace_status(&folder).unwrap();
        assert_eq!(latest.rows[0].outcome, RowOutcome::Verified);
        assert_eq!(latest.rows[2].outcome, RowOutcome::Failed);
        assert!(
            latest.rows[2]
                .detail
                .as_deref()
                .unwrap_or_default()
                .contains("changed")
        );
        assert_eq!(
            fs::read(plan.with_file_name("results-owned-test.jsonl")).unwrap(),
            original_receipt
        );
        assert_eq!(fs::read_to_string(marker).unwrap(), fingerprint);
    }
}
