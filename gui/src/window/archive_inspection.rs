//! A transient, read-only view of retained failures in the frozen Activity run.
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use gpui_base::StyledExt;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::{
    ArchiveInspection, MAX_INSPECTION_ROWS, RecoveryFailure, RowOutcome,
};

use super::activity_view::activity_scroll;
use super::batch_recovery::open_activity_run;
use super::download_activity::format_bytes;
use super::plan_overview::{plan_background, plan_card};
use super::{FetcherWindow, Work};
use crate::activity::QueuePhase;
use crate::review::display_text;

pub(super) struct Inspection {
    failures: Vec<usize>,
    selected: BTreeSet<usize>,
    page: usize,
    scroll: ScrollHandle,
    completed: Arc<AtomicUsize>,
    results: Option<Vec<ArchiveInspection>>,
    message: Option<String>,
}

impl FetcherWindow {
    fn inspection_run(&self) -> Option<&super::batch_flow::BatchRunResult> {
        let last = self.batch_flow.last_run.as_ref()?;
        (self.batch_flow.queue.identity() == Some((&last.folder, &last.fingerprint)))
            .then_some(last)
    }

    pub(super) fn open_archive_inspection(&mut self, cx: &mut Context<Self>) {
        if self.busy() || self.inspection_run().is_none() {
            return;
        }
        let queue = &self.batch_flow.queue;
        let failures: Vec<_> = (1..=queue.len())
            .filter(|&i| {
                queue.row(i).is_some_and(|row| {
                    row.phase == QueuePhase::Failed
                        && row.failure_kind == Some(RecoveryFailure::Verification)
                })
            })
            .collect();
        let selected = if failures.len() <= MAX_INSPECTION_ROWS {
            failures.iter().copied().collect()
        } else {
            BTreeSet::new()
        };
        self.batch_flow.inspection = Some(Inspection {
            failures,
            selected,
            page: 0,
            scroll: ScrollHandle::new(),
            completed: Arc::default(),
            results: None,
            message: None,
        });
        cx.notify();
    }

    fn inspect_selected(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let Some(last) = self.inspection_run() else {
            return;
        };
        let folder = last.folder.clone();
        let fingerprint = last.fingerprint.clone();
        let Some(review) = self.batch_flow.inspection.as_mut() else {
            return;
        };
        let rows: Vec<_> = review.selected.iter().copied().collect();
        if rows.is_empty() || rows.len() > MAX_INSPECTION_ROWS {
            return;
        }
        review.results = None;
        review.message = None;
        review.completed.store(0, Ordering::Relaxed);
        let completed = Arc::clone(&review.completed);
        let stop = Arc::new(AtomicBool::new(false));
        let output = self.begin(Work::InspectArchives(Arc::clone(&stop)), cx);
        let job = cx.background_spawn(async move {
            let run = open_activity_run(&folder, &fingerprint)?;
            run.inspect_archives(&folder, &rows, &stop, |count| {
                completed.store(count, Ordering::Relaxed)
            })
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let Some(work @ Work::InspectArchives(_)) = this.finish(&output) else {
                    return;
                };
                if this.inspection_run().is_none() {
                    this.batch_flow.inspection = None;
                    return;
                }
                let Some(review) = this.batch_flow.inspection.as_mut() else {
                    return;
                };
                review.scroll.set_offset(Point::default());
                match work.read_result(result) {
                    Ok(rows) => {
                        review.results = Some(rows);
                        this.status =
                            "Inspection finished. Files and verification results are unchanged."
                                .into();
                    }
                    Err(error) => {
                        let message = if error.kind() == std::io::ErrorKind::Interrupted {
                            "Inspection stopped. No partial results kept.".to_owned()
                        } else {
                            display_text(&error.to_string()).to_string()
                        };
                        this.status = message.clone();
                        review.message = Some(message);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn render_archive_inspection(
        &self,
        review: &Inspection,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let busy = self.busy();
        let region = self
            .inspection_run()
            .and_then(|run| match run.review.catalogs.as_slice() {
                [catalog] => catalog.region.map(|region| region.label()),
                _ => None,
            });
        let header = h_flex()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .text_xl()
                    .font_bold()
                    .child(region.map_or_else(
                        || "Review recoverable files".to_owned(),
                        |label| format!("Review recoverable files · {label}"),
                    )),
            )
            .child(
                Button::new("close-inspection")
                    .label("Back to Activity")
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.batch_flow.inspection = None;
                        cx.notify();
                    })),
            );
        let panel = v_flex().size_full().min_h_0().p_4().gap_3().bg(plan_background(cx))
            .child(header)
            .child(div().text_sm().child("Inspect retained ZIPs offline. Original files and Activity results stay unchanged."));
        if let Some(results) = &review.results {
            let matches = results.iter().filter(|r| r.result.is_ok()).count();
            let same = results
                .iter()
                .filter(|r| r.result.as_ref().is_ok_and(|m| m.target == r.origin))
                .count();
            let unresolved = results
                .iter()
                .filter(|r| {
                    r.result
                        .as_ref()
                        .is_ok_and(|m| m.target_outcome == RowOutcome::Unresolved)
                })
                .count();
            let bytes = results
                .iter()
                .filter_map(|row| row.result.as_ref().ok())
                .map(|item| item.length)
                .sum();
            let list = v_flex()
                .gap_2()
                .children(results.iter().map(|row| result_card(row, cx)));
            return panel.child(div().font_semibold().child(format!(
                "{} matched · {} · {same} original · {} other failed · {unresolved} previously unresolved · {} unavailable",
                matches, format_bytes(bytes), matches - same - unresolved, results.len() - matches)))
                .child(activity_scroll("archive-results", "Inspection results", &review.scroll, list, cx))
                .child(div().child(Button::new("choose-archives").label("Change selection").on_click(cx.listener(|this, _, _, cx| {
                    if let Some(review) = &mut this.batch_flow.inspection {
                        review.results = None;
                        review.scroll.set_offset(Point::default());
                    }
                    cx.notify();
                })))).into_any_element();
        }

        let selected = review.selected.len();
        let start = review.page * MAX_INSPECTION_ROWS;
        let end = (start + MAX_INSPECTION_ROWS).min(review.failures.len());
        let list = v_flex()
            .gap_2()
            .children(review.failures[start..end].iter().filter_map(|&i| {
                let row = self.batch_flow.queue.row(i)?;
                let checked = review.selected.contains(&i);
                Some(
                    Checkbox::new(("archive-row", i))
                        .checked(checked)
                        .label(format!("#{i}  {}", display_text(row.name)))
                        .disabled(busy || (!checked && selected >= MAX_INSPECTION_ROWS))
                        .on_click(cx.listener(move |this, value, _, cx| {
                            if let Some(review) = &mut this.batch_flow.inspection {
                                if *value {
                                    review.selected.insert(i);
                                } else {
                                    review.selected.remove(&i);
                                }
                            }
                            cx.notify();
                        })),
                )
            }));
        let summary = if busy {
            format!(
                "Inspected {} of {selected} archives",
                review.completed.load(Ordering::Relaxed)
            )
        } else if review.failures.is_empty() {
            "No recorded verification failures to inspect.".into()
        } else {
            format!(
                "{selected} selected · {} verification failures · Up to {MAX_INSPECTION_ROWS} at once",
                review.failures.len()
            )
        };
        panel
            .child(div().font_semibold().child(summary))
            .when_some(review.message.as_ref(), |panel, msg| {
                panel.child(div().child(msg.clone()))
            })
            .child(activity_scroll(
                "archive-selection",
                "Verification failures",
                &review.scroll,
                list,
                cx,
            ))
            .child(
                h_flex()
                    .gap_2()
                    .when(review.failures.len() > MAX_INSPECTION_ROWS, |mut bar| {
                        for (id, label, page, disabled) in [
                            (
                                "archives-prev",
                                "Previous",
                                review.page.saturating_sub(1),
                                start == 0,
                            ),
                            (
                                "archives-next",
                                "Next",
                                review.page + 1,
                                end == review.failures.len(),
                            ),
                        ] {
                            bar = bar.child(
                                Button::new(id)
                                    .label(label)
                                    .disabled(busy || disabled)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(review) = &mut this.batch_flow.inspection {
                                            review.page = page;
                                            review.scroll.set_offset(Point::default());
                                        }
                                        cx.notify();
                                    })),
                            );
                        }
                        bar
                    })
                    .child(div().flex_1())
                    .child(
                        Button::new("inspect-archives")
                            .primary()
                            .label("Inspect selected")
                            .disabled(busy || selected == 0)
                            .on_click(cx.listener(|this, _, _, cx| this.inspect_selected(cx))),
                    ),
            )
            .into_any_element()
    }
}

fn size_label(bytes: u64) -> String {
    const MIB: u64 = 1 << 20;
    if bytes.is_multiple_of(MIB) {
        format!("{} MiB", bytes / MIB)
    } else {
        format!("{bytes} B")
    }
}

fn result_card(row: &ArchiveInspection, cx: &App) -> Div {
    let card = v_flex()
        .flex_shrink_0()
        .gap_1()
        .p_3()
        .rounded(cx.theme().radius)
        .bg(plan_card(cx))
        .text_sm()
        .child(div().font_semibold().child(format!(
            "#{}  {}",
            row.row,
            display_text(&row.requested)
        )));
    let found = match &row.result {
        Err(reason) => {
            return card.child(div().child(format!("Unavailable · {}", display_text(reason))));
        }
        Ok(found) => found,
    };
    let identity = if found.target == row.origin {
        div()
            .text_color(cx.theme().muted_foreground)
            .child("Matches the original request")
    } else {
        let reason = if found.target_outcome == RowOutcome::Unresolved {
            "Previously unresolved · never selected"
        } else {
            "Other failed request"
        };
        div()
            .font_semibold()
            .text_color(cx.theme().warning)
            .child(format!(
                "{reason} · #{}  {}",
                found.target_row,
                display_text(&found.target_name)
            ))
    };
    card.child(identity)
        .child(div().text_xs().child(format!(
            "Oversized member · {} expected · {} expanded · {} match · {} trailing",
            size_label(row.expected.unwrap_or_default()),
            size_label(found.expanded),
            size_label(found.length),
            size_label(found.expanded - found.length)
        )))
        .child(div().text_xs().child(format!(
            "Matched all declared digests · SHA-256 {}",
            found.sha256
        )))
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(format!("Archive SHA-256 {}", found.archive_sha256)),
        )
}
