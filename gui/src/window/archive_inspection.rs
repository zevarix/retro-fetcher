//! A transient, read-only view of retained failures in the frozen Activity run.
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::presentation::{Tone, technical};
use gpui_base::StyledExt;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::{ArchiveInspection, RecoveryFailure, RowOutcome};

use super::activity_view::activity_scroll;
use super::batch_recovery::open_activity_run;
use super::download_activity::format_bytes;
use super::plan_overview::{plan_background, plan_card};
use super::{FetcherWindow, Work};
use crate::activity::QueuePhase;
use crate::review::display_text;

// Neither page size controls the amount of work submitted to the core.
const CHOICES_PER_PAGE: usize = 8;
const RESULTS_PER_PAGE: usize = 3;

struct Entry {
    row: usize,
    name: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Order {
    Row,
    Name,
}

pub(super) struct Inspection {
    failures: Vec<Entry>,
    matching: Vec<usize>,
    // Visible selection edits cannot change this count. Recompute on
    // filter changes and reset when clearing the entire selection.
    hidden_selected: usize,
    selected: BTreeSet<usize>,
    search: Entity<InputState>,
    _subscription: Subscription,
    order: Order,
    descending: bool,
    page: usize,
    result_page: usize,
    scroll: ScrollHandle,
    completed: Arc<AtomicUsize>,
    results: Option<Vec<ArchiveInspection>>,
    message: Option<(Tone, String)>,
}

impl Inspection {
    pub(super) fn tone(&self) -> Tone {
        if let Some((tone, _)) = &self.message {
            return *tone;
        }
        if self.results.is_some() {
            Tone::Success
        } else {
            Tone::Info
        }
    }

    fn filter(&mut self, cx: &App) {
        let query = self.search.read(cx).value().trim().to_lowercase();
        self.matching = self
            .failures
            .iter()
            .filter(|entry| {
                query.is_empty()
                    || entry.name.contains(&query)
                    || entry.row.to_string() == query.trim_start_matches('#')
            })
            .map(|entry| entry.row)
            .collect();
        self.hidden_selected = self.selected.len()
            - self
                .matching
                .iter()
                .filter(|i| self.selected.contains(i))
                .count();
        self.page = 0;
        self.scroll.set_offset(Point::default());
    }

    fn sort(&mut self, order: Order, cx: &App) {
        self.descending = self.order == order && !self.descending;
        self.order = order;
        self.failures.sort_unstable_by(|a, b| match order {
            Order::Name => a.name.cmp(&b.name).then(a.row.cmp(&b.row)),
            Order::Row => a.row.cmp(&b.row),
        });
        if self.descending {
            self.failures.reverse();
        }
        self.filter(cx);
    }
}

impl FetcherWindow {
    fn inspection_run(&self) -> Option<&super::batch_flow::BatchRunResult> {
        let last = self.batch_flow.last_run.as_ref()?;
        (self.batch_flow.queue.identity() == Some((&last.folder, &last.fingerprint)))
            .then_some(last)
    }

    pub(super) fn open_archive_inspection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || self.inspection_run().is_none() {
            return;
        }
        let queue = &self.batch_flow.queue;
        let failures: Vec<_> = (1..=queue.len())
            .filter_map(|i| {
                let row = queue.row(i)?;
                (row.phase == QueuePhase::Failed
                    && row.failure_kind == Some(RecoveryFailure::Verification))
                .then(|| Entry {
                    row: i,
                    name: row.name.to_lowercase(),
                })
            })
            .collect();
        let matching: Vec<_> = failures.iter().map(|e| e.row).collect();
        let selected = matching.iter().copied().collect();
        let search = cx
            .new(|cx| InputState::new(window, cx).placeholder("Filter by filename or row number"));
        let subscription = cx.subscribe(&search, |this, _, event, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(review) = &mut this.batch_flow.inspection
            {
                review.filter(cx);
                cx.notify();
            }
        });
        self.batch_flow.inspection = Some(Inspection {
            failures,
            matching,
            hidden_selected: 0,
            selected,
            search,
            _subscription: subscription,
            order: Order::Row,
            descending: false,
            result_page: 0,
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
        if rows.is_empty() {
            return;
        }
        review.results = None;
        review.result_page = 0;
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
                        let blocked = rows.iter().filter(|r| r.result.is_err()).count();
                        review.results = Some(rows);
                        this.status = if blocked == 0 {
                            "Inspection complete. No recovery performed.".into()
                        } else {
                            let message = format!("Inspection complete. {blocked} unavailable. Review the affected rows.");
                            review.message = Some((Tone::Warning, message.clone()));
                            message
                        };
                    }
                    Err(error) => {
                        let (tone, message) = if error.kind() == std::io::ErrorKind::Interrupted {
                            (Tone::Stopped, "Inspection stopped. Partial results discarded.".to_owned())
                        } else {
                            let reason = display_text(&error.to_string());
                            (Tone::Error, format!("{reason} · Results discarded. Check the saved folder."))
                        };
                        this.status = message.clone();
                        review.message = Some((tone, message));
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
                        || "Inspect retained ZIPs".to_owned(),
                        |label| format!("Inspect retained ZIPs · {label}"),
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
        let panel = v_flex()
            .size_full()
            .min_h_0()
            .min_w_0()
            .p_4()
            .gap_2()
            .bg(plan_background(cx))
            .child(header);
        if let Some(results) = &review.results {
            return self
                .inspection_results(panel, review, results, cx)
                .into_any_element();
        }
        let selected = review.selected.len();
        let matches = review.matching.len();
        let total = review.failures.len();
        let hidden = review.hidden_selected;
        let checked = selected - hidden;
        let start = review.page * CHOICES_PER_PAGE;
        let end = (start + CHOICES_PER_PAGE).min(matches);
        let mut list = v_flex().gap_2();
        if matches == 0 {
            list = list.child(div().text_sm().child(if total == 0 {
                "No verification failures to inspect."
            } else {
                "No matching rows. Clear the filter to see all failures."
            }));
        }
        for &i in &review.matching[start..end] {
            let Some(row) = self.batch_flow.queue.row(i) else {
                continue;
            };
            list = list.child(
                div()
                    .font_family(cx.theme().mono_font_family.clone())
                    .child(
                        Checkbox::new(("archive-row", i))
                            .checked(review.selected.contains(&i))
                            .label(format!("#{i}  {}", display_text(row.name)))
                            .disabled(busy)
                            .on_click(cx.listener(move |this, value, _, cx| {
                                if !this.busy()
                                    && let Some(r) = &mut this.batch_flow.inspection
                                {
                                    if *value {
                                        r.selected.insert(i);
                                    } else {
                                        r.selected.remove(&i);
                                    }
                                    cx.notify();
                                }
                            })),
                    ),
            );
        }
        let info = if busy {
            let count = review.completed.load(Ordering::Relaxed);
            if count == selected {
                format!("Inspected {count} of {selected} · Rechecking archives and saved run…")
            } else {
                format!("Inspected {count} of {selected} archives · Stop discards partial results.")
            }
        } else {
            "Read-only inspection checks for matching content. Files and Activity results stay unchanged.".into()
        };
        let mut tools = h_flex().gap_2().flex_shrink_0().child(
            div().flex_1().min_w_0().child(
                Input::new(&review.search)
                    .aria_label("Filter verification failures by filename or row number")
                    .disabled(busy)
                    .cleanable(true),
            ),
        );
        for (id, label, order) in [
            ("by-row", "Row", Order::Row),
            ("by-name", "Filename", Order::Name),
        ] {
            let suffix = if order != review.order {
                ""
            } else if review.descending {
                " ↓"
            } else {
                " ↑"
            };
            tools = tools.child(
                Button::new(id)
                    .label(format!("{label}{suffix}"))
                    .disabled(busy)
                    .accessibility_label(format!(
                        "Sort by {label} {}",
                        if order == review.order && !review.descending {
                            "descending"
                        } else {
                            "ascending"
                        }
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.busy()
                            && let Some(r) = &mut this.batch_flow.inspection
                        {
                            r.sort(order, cx);
                            cx.notify();
                        }
                    })),
            );
        }
        let actions = h_flex()
            .gap_2()
            .flex_shrink_0()
            .child(
                Button::new("select-matching")
                    .small()
                    .label("Select all matching")
                    .disabled(busy || matches == checked)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if !this.busy()
                            && let Some(r) = &mut this.batch_flow.inspection
                        {
                            r.selected.extend(r.matching.iter().copied());
                            cx.notify();
                        }
                    })),
            )
            .child(
                Button::new("deselect-matching")
                    .small()
                    .label("Deselect matching")
                    .disabled(busy || checked == 0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if !this.busy()
                            && let Some(r) = &mut this.batch_flow.inspection
                        {
                            for i in &r.matching {
                                r.selected.remove(i);
                            }
                            cx.notify();
                        }
                    })),
            )
            .child(
                Button::new("clear-selection")
                    .small()
                    .label("Clear selection")
                    .disabled(busy || selected == 0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if !this.busy()
                            && let Some(r) = &mut this.batch_flow.inspection
                        {
                            r.selected.clear();
                            r.hidden_selected = 0;
                            cx.notify();
                        }
                    })),
            );
        let count = format!(
            "{selected} selected · {hidden} hidden by filter · {matches} matching · {total} failures"
        );
        panel
            .child(Tone::Info.notice(cx, "inspection-info", info))
            .child(tools)
            .child(actions)
            .child(div().text_sm().font_semibold().child(count))
            .when_some(review.message.as_ref(), |panel, (tone, msg)| {
                panel.child(tone.notice(cx, "inspection-state", msg.clone()))
            })
            .child(activity_scroll(
                "archive-selection",
                "Verification failures",
                &review.scroll,
                list,
                cx,
            ))
            .child(
                self.inspection_pages(review.page, CHOICES_PER_PAGE, matches, cx)
                    .child(div().flex_1())
                    .child(
                        Button::new("inspect-archives")
                            .primary()
                            .label(format!("Inspect selected ({selected})"))
                            .disabled(busy || selected == 0)
                            .on_click(cx.listener(|this, _, _, cx| this.inspect_selected(cx))),
                    ),
            )
            .into_any_element()
    }

    fn inspection_pages(
        &self,
        page: usize,
        per_page: usize,
        total: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let pages = total.div_ceil(per_page);
        let mut bar = h_flex().gap_2().flex_shrink_0();
        if pages <= 1 {
            return bar;
        }
        bar = bar.child(
            div()
                .text_sm()
                .child(format!("Page {} of {pages}", page + 1)),
        );
        for (id, label, next, disabled) in [
            (
                "inspection-prev",
                "Previous",
                page.saturating_sub(1),
                page == 0,
            ),
            ("inspection-next", "Next", page + 1, page + 1 >= pages),
        ] {
            bar = bar.child(
                Button::new(id)
                    .label(label)
                    .disabled(self.busy() || disabled)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.busy()
                            && let Some(r) = &mut this.batch_flow.inspection
                        {
                            if r.results.is_some() {
                                r.result_page = next;
                            } else {
                                r.page = next;
                            }
                            r.scroll.set_offset(Point::default());
                            cx.notify();
                        }
                    })),
            );
        }
        bar
    }

    fn inspection_results(
        &self,
        panel: Div,
        review: &Inspection,
        results: &[ArchiveInspection],
        cx: &mut Context<Self>,
    ) -> Div {
        let mut original = 0;
        let mut other = 0;
        let mut bytes = 0;
        for row in results {
            if let Ok(found) = &row.result {
                if found.target == row.origin {
                    original += 1;
                } else {
                    other += 1;
                }
                bytes += found.length;
            }
        }
        let matches = original + other;
        let unavailable = results.len() - matches;
        let summary = format!(
            "{} inspected · {matches} candidates · {original} original requests · {other} different revisions · {unavailable} unavailable",
            results.len()
        );
        let list = v_flex().gap_3().children(
            results
                .iter()
                .skip(review.result_page * RESULTS_PER_PAGE)
                .take(RESULTS_PER_PAGE)
                .map(|row| result_card(row, cx)),
        );
        let complete = format!(
            "Inspection complete · {} of matching content. No recovery performed. Verification failures and assignments are unchanged.",
            format_bytes(bytes)
        );
        let change = Button::new("choose-archives")
            .label("Change selection")
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(r) = &mut this.batch_flow.inspection {
                    r.results = None;
                    r.message = None;
                    r.scroll.set_offset(Point::default());
                }
                cx.notify();
            }));
        panel
            .child(review.tone().notice(cx, "inspection-complete", complete))
            .child(div().font_semibold().text_sm().child(summary))
            .child(activity_scroll(
                "archive-results",
                "Inspection results",
                &review.scroll,
                list,
                cx,
            ))
            .child(
                self.inspection_pages(review.result_page, RESULTS_PER_PAGE, results.len(), cx)
                    .child(div().flex_1())
                    .child(change),
            )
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
    let i = row.row;
    let mut card = v_flex()
        .min_w_0()
        .flex_shrink_0()
        .gap_1()
        .p_3()
        .rounded(cx.theme().radius)
        .bg(plan_card(cx))
        .text_sm()
        .child(technical(
            ("requested", i),
            format!("Requested · #{i}"),
            &row.requested,
            cx,
        ));
    match &row.result {
        Ok(found) => {
            if row.origin == found.target {
                card = card.child(
                    div()
                        .font_semibold()
                        .child("Candidate matches the requested file"),
                );
            } else {
                let reason = if found.target_outcome == RowOutcome::Unresolved {
                    "Different revision · Previously unresolved and never selected."
                } else {
                    "Different revision · Belongs to another failed request."
                };
                card = card
                    .child(technical(
                        ("found", i),
                        format!("Found · #{}", found.target_row),
                        &found.target_name,
                        cx,
                    ))
                    .child(Tone::Warning.notice(cx, ("revision", i), reason));
            }
            let sizes = format!(
                "Extra bytes · {} expected · {} expanded · {} match all declared digests · {} trailing",
                size_label(row.expected.unwrap_or_default()),
                size_label(found.expanded),
                size_label(found.length),
                size_label(found.expanded - found.length)
            );
            card = card.child(div().text_xs().child(sizes)).child(technical(
                ("matched-hash", i),
                "Matching content SHA-256",
                &found.sha256,
                cx,
            ));
        }
        Err(reason) => {
            card = card.child(Tone::Error.notice(
                cx,
                ("unavailable", i),
                format!(
                    "Unavailable · {}. Review the source in Activity.",
                    display_text(reason)
                ),
            ))
        }
    }
    if let Some(path) = &row.retained_path {
        card = if let Some(value) = path.to_str() {
            card.child(technical(("retained-path", i), "Retained ZIP", value, cx))
        } else {
            card.child(Tone::Warning.notice(
                cx,
                ("nonunicode", i),
                "The native archive path cannot be copied as text.",
            ))
        };
    }
    if let Ok(found) = &row.result {
        card = card.child(technical(
            ("retained-hash", i),
            "Retained ZIP SHA-256",
            &found.archive_sha256,
            cx,
        ));
    }
    card
}
