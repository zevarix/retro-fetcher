//! Unified batch Activity presentation over the frozen run projection.
//!
//! Search, selection and the table entity survive progress ticks. Recovery and
//! Handoff actions still go through their existing exact-run coordinators.

use std::time::Instant;

use gpui_base::{ElementExt as _, InteractiveElementExt as _, Scrollbar, ScrollbarMode, StyledExt};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::table::DataTable;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::{
    CatalogId, RecoveryFailure, TorrentFailureDiagnostics, TorrentShareState,
};

use crate::activity::queue::QueueCounts;
use crate::activity::{DownloadPhase, QueueFilter, QueuePhase, QueueRowView};
use crate::activity_table::{ACTIVITY_PAGE_SIZE, phase_badge};
use crate::review::display_text;
use crate::table_controls::{AccessibleMenu, TableSort};

use super::batch::count_label;
use super::batch_recovery::{BatchRecoveryKind, BatchRecoveryReview};
use super::download_activity::{self, clock, format_bytes};
use super::plan_overview::{plan_action, plan_background, plan_card};
use super::sharing::{SharingPayload, SharingState, SharingTorrent};
use super::{FetcherWindow, Section, has_more_below, sharing, sharing_payload, torrent_activity};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum InspectorTab {
    #[default]
    Component,
    Diagnostics,
    Sharing,
}

impl FetcherWindow {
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
            self.activity_inspector = InspectorTab::Component;
            self.activity_details_scroll.set_offset(Point::default());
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
        self.activity_table.update(cx, |table, cx| {
            if changed_run {
                table.delegate_mut().invalidate();
            }
            let changed = if let Some(review) = self.batch_flow.recovery.as_ref() {
                table.delegate_mut().update_scope(
                    &self.batch_flow.queue,
                    &review.runnable,
                    self.activity_page,
                    match review.kind {
                        BatchRecoveryKind::Failed => QueueFilter::Failed,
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
        });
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
        self.activity_page = self.activity_page.saturating_add_signed(direction);
        self.refresh_activity_page(cx);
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

    pub(super) fn render_unified_activity(&self, cx: &mut Context<Self>) -> AnyElement {
        let queue = &self.batch_flow.queue;
        let counts = queue.counts();
        let running = self.batch_flow.is_downloading();
        let status = run_label(
            counts,
            self.batch_flow.activity.as_ref().map(|run| run.phase),
            running,
        );
        let table = self.activity_table.clone();
        let displayed = table.read(cx).delegate().len();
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
                    .child(
                        Button::new("activity-catalog-scope")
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
            .child(self.render_activity_filters(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .items_stretch()
                    .gap_3()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .border_1()
                            .border_color(cx.theme().border)
                            .rounded(cx.theme().radius)
                            .bg(plan_card(cx))
                            .overflow_hidden()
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
                                    .when_else(
                                        displayed > 0,
                                        |area| {
                                            area.child(
                                                DataTable::new(&self.activity_table)
                                                    .accessibility_label(
                                                        "Approved batch component activity",
                                                    )
                                                    .stripe(true)
                                                    .header_row_height(px(30.))
                                                    .with_size(px(46.))
                                                    .scrollbar_mode(ScrollbarMode::Always),
                                            )
                                        },
                                        |area| area.child(self.render_activity_empty(cx)),
                                    ),
                            )
                            .child(self.render_activity_pagination(cx)),
                    )
                    .child(self.render_activity_inspector(cx)),
            )
            .when_some(self.render_continuation_conflict(cx), |view, notice| {
                view.child(notice)
            })
            .child(self.render_activity_actions(counts, running, cx))
            .into_any_element()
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
        let status = storage_progress.map_or(status, |progress| progress.phase.label());
        let remaining = counts.queued + counts.active + counts.verifying + counts.not_attempted;
        let error = self
            .batch_flow
            .recovery_error
            .as_deref()
            .map(str::to_owned)
            .or_else(|| {
                self.batch_flow
                    .last_run
                    .as_ref()
                    .and_then(|run| run.status.as_ref().err().map(ToString::to_string))
            });
        v_flex()
            .flex_shrink_0()
            .min_w_0()
            .gap_2()
            .px_3()
            .py_2()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius)
            .bg(plan_card(cx))
            .child(
                h_flex()
                    .min_w_0()
                    .gap_2()
                    .when(self.batch_flow.is_downloading(), |view| view.child(
                        Spinner::new().small().color(cx.theme().primary)))
                    .child(
                        div()
                            .font_semibold()
                            .child(Text::new("activity-run-state".into(), status.into())),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!(
                                "{transfer_finished} / {transfer_count} selected files finished · {} verified",
                                counts.verified
                            )),
                    ),
            )
            .child(
                Progress::new("activity-run-progress")
                    .with_size(px(5.))
                    .accessibility_label("Selected files with a recorded transfer outcome")
                    .value(percent(transfer_finished as u64, transfer_count as u64)),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .text_xs()
                    .child(total("Verified", counts.verified, cx.theme().success))
                    .child(total("Failed", counts.failed, cx.theme().danger))
                    .child(total(
                        "Unresolved",
                        counts.unresolved,
                        cx.theme().muted_foreground,
                    ))
                    .child(total(
                        "Needs review",
                        counts.needs_review,
                        cx.theme().muted_foreground,
                    ))
                    .child(total(
                        "Skipped",
                        counts.skipped,
                        cx.theme().muted_foreground,
                    ))
                    .child(total("Pending", remaining, cx.theme().foreground))
                    .child(total(
                        "Stopped",
                        counts.stopped,
                        cx.theme().muted_foreground,
                    )),
            )
            .when(counts.unresolved + counts.needs_review + counts.skipped > 0, |view| {
                view.child(div().text_xs().text_color(cx.theme().muted_foreground)
                    .child("Unresolved, review-needed and skipped components are outside transfer progress."))
            })
            .when_some(handoff_progress.as_ref(), |view, progress| {
                view.child(super::handoff_view::render_handoff_progress(progress, cx))
            })
            .when_some(storage_progress, |view, progress| {
                view.child(super::storage::render_storage_progress(progress, cx))
            })
            .when_some(self.batch_flow.activity.as_ref(), |view, activity| {
                view.when_some(
                    activity
                        .current
                        .as_ref()
                        .filter(|row| {
                            handoff_progress.is_none() && storage_progress.is_none()
                                && (!self.batch_flow.is_downloading() || row.outcome.is_none())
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
                                                DownloadPhase::Verifying => "Verifying",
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
                                        "Shared transfers · {} · {} verifying",
                                        count_label(counts.active, "active component", "active components"), counts.verifying
                                    )
                                } else {
                                    "Preparing approved transfers".to_owned()
                                }),
                        )
                    },
                )
                .when(self.batch_flow.is_downloading() && handoff_progress.is_none() && storage_progress.is_none(), |view| {
                    view.child(download_activity::render_batch_progress(activity, cx))
                })
                .child(download_activity::render_compact(activity, cx))
            })
            .when(
                self.batch_flow.activity.is_none() && counts.total > 0,
                |view| {
                    view.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(
                            "Recorded outcomes. Handoff checks current files automatically after this run.",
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
            })
    }

    fn render_activity_filters(&self, cx: &mut Context<Self>) -> Div {
        if let Some(review) = self.batch_flow.recovery.as_ref() {
            return h_flex()
                .flex_shrink_0()
                .min_w_0()
                .gap_2()
                .py_1()
                .child(div().font_semibold().text_sm().child("Retry scope"))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!(
                            "Retry includes {}. Original filters are held for this review.",
                            count_label(
                                review.runnable.len(),
                                "eligible component",
                                "eligible components"
                            )
                        )),
                );
        }
        let queue = &self.batch_flow.queue;
        let selected_catalog = queue.catalog_filter();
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
            .map(|catalog| (catalog.id, display_text(&catalog.name)))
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
                        .small()
                        .aria_label("Search activity components, catalogs and sources"),
                ),
            )
            .child(AccessibleMenu::new(
                "activity-catalog-menu",
                Button::new("activity-catalog-filter")
                    .small()
                    .max_w(px(208.))
                    .tooltip(catalog_label.clone())
                    .label(catalog_label.clone())
                    .accessibility_label(format!("Filter Activity by catalog: {catalog_label}")),
                move |menu, _, _| {
                    let all_owner = owner.clone();
                    let menu = menu.item(PopupMenuItem::new("All catalogs").on_click(
                        move |_, _, cx| {
                            let _ = all_owner
                                .update(cx, |this, cx| this.select_activity_catalog(None, cx));
                        },
                    ));
                    catalogs.iter().fold(menu, |menu, (id, name)| {
                        let owner = owner.clone();
                        let id = *id;
                        menu.item(PopupMenuItem::new(name.clone()).on_click(move |_, _, cx| {
                            let _ = owner
                                .update(cx, |this, cx| this.select_activity_catalog(Some(id), cx));
                        }))
                    })
                },
            ))
            .child(AccessibleMenu::new(
                "activity-state-menu",
                Button::new("activity-outcome-filter")
                    .small()
                    .label(format!("State: {}", queue.filter().label()))
                    .accessibility_label(format!(
                        "Filter Activity by state: {}",
                        queue.filter().label()
                    )),
                move |menu, _, _| {
                    QueueFilter::ALL.iter().copied().fold(menu, |menu, filter| {
                        let owner = outcome_owner.clone();
                        menu.item(
                            PopupMenuItem::new(filter.label()).on_click(move |_, _, cx| {
                                let _ = owner.update(cx, |this, cx| {
                                    this.set_activity_queue_filter(filter, cx)
                                });
                            }),
                        )
                    })
                },
            ))
            .when(filtered, |bar| {
                bar.child(
                    Button::new("activity-clear-filters")
                        .small()
                        .label("Clear")
                        .accessibility_label("Clear all Activity filters")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.clear_activity_filters(window, cx)
                        })),
                )
            })
    }

    fn render_activity_empty(&self, cx: &mut Context<Self>) -> Div {
        if self.batch_flow.recovery.is_some() {
            return v_flex().size_full().items_center().justify_center().gap_2().p_3()
                .child(div().font_semibold().text_sm().child("No eligible components in this retry"))
                .child(div().text_xs().text_color(cx.theme().muted_foreground)
                    .child("Read the excluded counts in the review, then cancel to return to all results."));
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

    fn render_activity_pagination(&self, cx: &mut Context<Self>) -> Div {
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
                    "{}–{end} of {visible}{}",
                    start + 1,
                    if self.batch_flow.recovery.is_some() {
                        " to retry"
                    } else {
                        ""
                    }
                )
            }))
            .child(
                Button::new("activity-page-previous")
                    .small()
                    .label("Previous")
                    .disabled(self.activity_page == 0)
                    .on_click(cx.listener(|this, _, _, cx| this.page_activity(-1, cx))),
            )
            .child(
                Button::new("activity-page-next")
                    .small()
                    .label("Next")
                    .disabled(end >= visible)
                    .on_click(cx.listener(|this, _, _, cx| this.page_activity(1, cx))),
            )
    }

    fn render_activity_inspector(&self, cx: &mut Context<Self>) -> Div {
        let tab = self.activity_inspector;
        let recovery = self.batch_flow.recovery.as_ref();
        let content = if let Some(review) = recovery {
            self.render_activity_recovery(review, cx).into_any_element()
        } else {
            match tab {
                InspectorTab::Component => self.render_activity_component(cx).into_any_element(),
                InspectorTab::Diagnostics => {
                    self.render_activity_diagnostics(cx).into_any_element()
                }
                InspectorTab::Sharing => self.render_activity_sharing(cx).into_any_element(),
            }
        };
        v_flex()
            .w(px(280.))
            .flex_shrink_0()
            .min_w_0()
            .min_h_0()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius)
            .bg(plan_card(cx))
            .overflow_hidden()
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap_1()
                    .p_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .when_else(
                        recovery.is_some(),
                        |bar| bar.child(div().font_semibold().child("Retry review")),
                        |bar| {
                            bar.children(
                                [
                                    (InspectorTab::Component, "Component"),
                                    (InspectorTab::Diagnostics, "Diagnostics"),
                                    (InspectorTab::Sharing, "Sharing"),
                                ]
                                .into_iter()
                                .map(|(target, label)| {
                                    Button::new(label)
                                        .small()
                                        .label(label)
                                        .selected(tab == target)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this.activity_inspector != target {
                                                this.activity_inspector = target;
                                                this.activity_details_scroll
                                                    .set_offset(Point::default());
                                            }
                                            cx.notify();
                                        }))
                                }),
                            )
                        },
                    ),
            )
            .child(inspector_scroll(&self.activity_details_scroll, content, cx))
    }

    fn render_activity_component(&self, cx: &mut Context<Self>) -> Div {
        let row = self
            .activity_selected_row
            .and_then(|row| self.batch_flow.queue.row(row));
        let Some(row) = row else {
            return v_flex()
                .p_3()
                .gap_2()
                .text_sm()
                .child(div().font_semibold().child("Component details"))
                .child(div().text_color(cx.theme().muted_foreground).child(
                    "Select a component to inspect its source, progress and verification evidence.",
                ));
        };
        let verified = matches!(
            row.phase,
            QueuePhase::Verified | QueuePhase::AlreadyVerified
        );
        v_flex().min_w_0().p_3().gap_3().text_sm()
            .child(div().font_semibold().whitespace_normal().child(display_text(row.name)))
            .child(phase_badge(row.phase, cx))
            .child(v_flex().gap_1().text_xs()
                .child(div().text_color(cx.theme().muted_foreground).child(display_text(row.catalog)))
                .when_some(row.catalog_version, |view, version| view.child(div().child(display_text(version))))
                .child(div().child(format!("Catalog row {} · Run component {}", row.origin.row + 1, row.row))))
            .child(detail("Set", display_text(row.set), cx))
            .when_some(row.bytes, |view, (received, total)| view
                .when(total > 0, |view| view.child(
                    Progress::new("activity-component-progress").with_size(px(5.))
                        .accessibility_label("Selected component file progress").value(percent(received, total))))
                .child(div().text_xs().child(if total > 0 {
                    format!("{} / {}", format_bytes(received), format_bytes(total))
                } else { format!("{} received · total unknown", format_bytes(received)) })))
            .when_some(current_eta(row), |view, eta| view.child(
                div().text_xs().child(format!("File ETA {}", clock(eta)))))
            .when_some(row.provider, |view, provider| view.child(
                detail("Provider", display_text(provider), cx)))
            .when_some(row.source, |view, source| view.child(
                detail("Approved source", display_text(source), cx)))
            .when_some(row.expected_digest, |view, (algorithm, digest)| view.child(
                v_flex().gap_1().text_xs()
                    .child(div().font_semibold().child(if verified {
                        format!("Matched expected {algorithm}")
                    } else { format!("Expected {algorithm}") }))
                    .child(div().font_family(cx.theme().mono_font_family.clone())
                        .whitespace_normal().child(wrapped_digest(digest)))))
            .when_some(row.detail, |view, message| view.child(
                detail(if row.phase == QueuePhase::Failed { "Failure" } else { "Result" },
                    display_text(message), cx)))
            .when_some(row.torrent_diagnostics, |view, diagnostic| view.child(
                torrent_failure_details(diagnostic, cx)))
            .when_some(row.failure_kind.filter(|_| matches!(row.phase,
                QueuePhase::Failed | QueuePhase::Stopped | QueuePhase::NotAttempted)), |view, failure|
                    view.child(detail("Recovery", recovery_reason(failure).into(), cx)))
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
                        format!("Shared torrent · {}", count_label(group.count, "failed component", "failed components"))
                    } else {
                        format!("{} reported this failure", count_label(group.count, "component", "components"))
                    }))
                    .child(div().whitespace_normal().child(display_text(&group.detail)))
                    .when_else(group.diagnostics.is_some(), |view| {
                        view.when_some(group.diagnostics.as_deref(), |view, diagnostic| {
                            view.child(torrent_failure_details(diagnostic, cx))
                        })
                    }, |view| view.child(div().text_color(cx.theme().muted_foreground)
                        .child("This receipt has no shared-transfer snapshot. Select a component for its recorded source and result; peer and traffic history cannot be reconstructed.")))
            }))
            .when(failure_groups > 12, |view| view.child(div()
                .child(format!("{} more distinct failures. Filter State to Failed and select a component for details.", failure_groups - 12))))
            .when_some(self.batch_flow.activity_folder.as_ref(), |view, folder| {
                view.child(detail(
                    "Download folder",
                    display_text(&folder.to_string_lossy()),
                    cx,
                ))
            })
            .when_some(self.batch_flow.recovery_error.as_ref(), |view, error| {
                view.child(detail("Recovery needs attention", display_text(error), cx))
            })
            .when_some(
                self.batch_flow
                    .last_run
                    .as_ref()
                    .and_then(|run| run.status.as_ref().err()),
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
                        .child("No diagnostic messages for this session."),
                )
            })
            .when(!self.batch_flow.activity_lines.is_empty(), |view| view.child(
                div().font_semibold().child("Recent session messages")))
            .children(
                self.batch_flow
                    .activity_lines
                    .iter()
                    .skip(self.batch_flow.activity_lines.len().saturating_sub(8))
                    .map(|line| div().whitespace_normal().child(line.clone())),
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
                cx,
            ))
    }

    fn render_activity_recovery(
        &self,
        review: &BatchRecoveryReview,
        cx: &mut Context<Self>,
    ) -> Div {
        v_flex().min_w_0().p_3().gap_3().text_sm()
            .child(div().font_semibold().child(review.kind.label()))
            .child(div().child(format!("{} will run in the same approved download folder.", count_label(review.runnable.len(), "component", "components"))))
            .child(detail("Recorded verified results preserved", count_label(review.verified, "component", "components").into(), cx))
            .child(detail("Excluded from this retry", count_label(review.blocked, "blocked or unresolved component", "blocked or unresolved components").into(), cx))
            .when(review.no_source > 0, |view| view.child(div().text_xs().child(
                format!("No selected source for {}.", count_label(review.no_source, "component", "components")))))
            .when(review.restart_partial > 0, |view| view.child(div().text_xs().child(
                format!("{} must start again.", count_label(review.restart_partial, "partial transfer", "partial transfers")))))
            .when_some(self.batch_flow.last_run.as_ref(), |view, run| view.child(
                detail("Download folder", display_text(&run.folder.to_string_lossy()), cx)))
            .child(div().text_xs().text_color(cx.theme().muted_foreground)
                .child("The table lists every component in this retry. Select a row to inspect it, then apply."))
            .when_some(self.activity_selected_row.and_then(|ordinal| self.batch_flow.queue.row(ordinal)), |view, row| view
                .child(v_flex().pt_3().gap_2().border_t_1().border_color(cx.theme().border)
                    .child(div().font_semibold().text_xs().child(format!("Catalog row {} · Run component {}", row.origin.row + 1, row.row)))
                    .child(div().whitespace_normal().text_sm().child(display_text(row.name)))
                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child(display_text(row.catalog)))
                    .child(detail("Set", display_text(row.set), cx))
                    .child(phase_badge(row.phase, cx))
                    .when_some(row.source, |view, source| view.child(detail("Approved source", display_text(source), cx)))
                    .when_some(row.detail, |view, message| view.child(detail("Previous result", display_text(message), cx)))
                    .when_some(row.failure_kind, |view, failure| view.child(detail("Recovery", recovery_reason(failure).into(), cx)))))
    }

    fn render_activity_actions(
        &self,
        counts: QueueCounts,
        running: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let review = self.batch_flow.recovery.as_ref();
        let remaining = counts.queued
            + counts.active
            + counts.verifying
            + counts.not_attempted
            + counts.stopped
            + counts.failed;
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
                    bar.child(div().flex_1().min_w_0().text_xs().child(format!(
                        "{} eligible · {} recorded verified",
                        review.runnable.len(),
                        review.verified
                    )))
                    .child(
                        Button::new("activity-cancel-recovery")
                            .small()
                            .label("Cancel")
                            .disabled(self.busy())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.batch_flow.recovery = None;
                                this.batch_flow.recovery_error = None;
                                this.activity_page = 0;
                                this.refresh_activity_page(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("activity-apply-recovery")
                            .label(review.kind.label())
                            .custom(plan_action(cx))
                            .disabled(self.busy() || review.runnable.is_empty())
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
                            } else if counts.unresolved + counts.needs_review > 0 {
                                "Finished work may still need source or verification review."
                            } else {
                                "This run retains its recorded component outcomes."
                            }),
                    )
                    .when(
                        !running && counts.stopped + counts.not_attempted > 0,
                        |bar| {
                            bar.child(
                                Button::new("activity-resume-run")
                                    .small()
                                    .label("Resume")
                                    .disabled(self.busy())
                                    .on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.resume_batch_download(cx)
                                        }),
                                    ),
                            )
                        },
                    )
                    .when(!running && counts.failed > 0, |bar| {
                        bar.child(
                            Button::new("activity-retry-failed")
                                .small()
                                .label("Retry failed…")
                                .disabled(self.busy())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.begin_batch_recovery(BatchRecoveryKind::Failed, cx)
                                })),
                        )
                    })
                    .when(!running && remaining > 0, |bar| {
                        bar.child(
                            Button::new("activity-retry-remaining")
                                .small()
                                .label("Retry remaining…")
                                .disabled(self.busy())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.begin_batch_recovery(BatchRecoveryKind::Remaining, cx)
                                })),
                        )
                    })
                    .when(!running && self.can_prepare_remaining_sources(), |bar| {
                        bar.child(
                            Button::new("activity-prepare-remaining-sources")
                                .small()
                                .label("Prepare remaining sources…")
                                .disabled(self.busy())
                                .on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.prepare_remaining_sources(cx)
                                    }),
                                ),
                        )
                    })
                    .when(!running, |bar| {
                        bar.child(
                            Button::new("activity-view-handoff")
                                .small()
                                .label("View Handoff")
                                .disabled(self.batch_flow.last_run.is_none())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_current_batch_handoff(cx)
                                })),
                        )
                    })
                },
            )
    }
}

fn run_label(counts: QueueCounts, phase: Option<DownloadPhase>, running: bool) -> &'static str {
    if running {
        return match phase {
            Some(DownloadPhase::Verifying) => "Verifying components",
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

fn total(label: &'static str, count: usize, color: Hsla) -> Div {
    h_flex()
        .gap_1()
        .text_color(color)
        .child(div().font_semibold().child(count.to_string()))
        .child(label)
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
        .child(detail("Shared transfer at failure", format!("{} · {} elapsed",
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
        .child(detail("Torrent identity", wrapped_digest(&diagnostic.info_hash).into(), cx))
        .child(div().text_color(cx.theme().muted_foreground).whitespace_normal()
            .child("Verified files are kept. Retry failed reviews only eligible failed components; source changes require a new Plan review."))
}

fn recovery_reason(failure: RecoveryFailure) -> &'static str {
    match failure {
        RecoveryFailure::RestartPartial => {
            "The saved partial transfer cannot resume. Review the fresh attempt before applying it."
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

fn wrapped_digest(digest: &str) -> String {
    let mut text = String::with_capacity(digest.len() + digest.len() / 32);
    for (index, character) in digest.chars().enumerate() {
        if index != 0 && index % 32 == 0 {
            text.push('\n');
        }
        text.push(character);
    }
    text
}

fn percent(value: u64, total: u64) -> f32 {
    if total == 0 {
        0.
    } else {
        (value.min(total) as f64 / total as f64 * 100.) as f32
    }
}

fn inspector_scroll(scroll: &ScrollHandle, content: AnyElement, cx: &App) -> Div {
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
                .id("activity-inspector-scroll")
                .role(Role::Group)
                .aria_label("Activity component and run details")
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
