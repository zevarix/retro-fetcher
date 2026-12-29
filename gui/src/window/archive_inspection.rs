//! Read-only inspection in a frozen Activity run. Copy review is a separate decision.

mod copies;
mod tables;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use gpui_base::StyledExt;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::table::{TableDelegate, TableEvent, TableState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::{ArchiveInspection, RecoveryFailure, RowOutcome};

use super::activity_view::activity_scroll;
use super::batch_recovery::open_activity_run;
use super::download_activity::format_bytes;
use super::plan_overview::{plan_background, plan_card};
use super::presentation::{Tone, technical};
use super::{FetcherWindow, Work};
use crate::activity::QueuePhase;
use crate::review::display_text;
use tables::{Choices, Results, viewport};

pub(super) struct Inspection {
    choices: Entity<TableState<Choices>>,
    results: Entity<TableState<Results>>,
    search: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
    scroll: ScrollHandle,
    completed: Arc<AtomicUsize>,
    showing_results: bool,
    back: FocusHandle,
    copies: copies::Copies,
    message: Option<(Tone, String)>,
}

impl Inspection {
    pub(super) fn tone(&self) -> Tone {
        if let Some((tone, _)) = &self.message {
            return *tone;
        }
        if self.showing_results {
            Tone::Success
        } else {
            Tone::Info
        }
    }

    fn edit_choices(&self, cx: &mut App, change: impl FnOnce(&mut Choices)) {
        self.choices.update(cx, |state, cx| {
            change(state.delegate_mut());
            cx.notify();
        });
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
        let data = Choices::new((1..=queue.len()).filter_map(|i| {
            let row = queue.row(i)?;
            (row.phase == QueuePhase::Failed
                && row.failure_kind == Some(RecoveryFailure::Verification))
            .then_some((i, row.name.as_ref()))
        }));
        let choices = cx.new(|cx| TableState::new(data, window, cx));
        let results = cx.new(|cx| TableState::new(Results::default(), window, cx));
        let checked = cx.observe(&choices, |_, _, cx| cx.notify());
        let active = cx.subscribe(&results, |this, _, event, cx| {
            if matches!(event, TableEvent::SelectRow(_) | TableEvent::ClearSelection) {
                if let Some(r) = &this.batch_flow.inspection {
                    r.scroll.set_offset(Point::default());
                }
                cx.notify();
            }
        });
        let search = cx
            .new(|cx| InputState::new(window, cx).placeholder("Filter by filename or row number"));
        let subscription = cx.subscribe(&search, |this, _, event, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(review) = &mut this.batch_flow.inspection
            {
                let query = review.search.read(cx).value();
                review.choices.update(cx, |state, cx| {
                    state.delegate_mut().filter(&query);
                    state.clear_selection(cx);
                    state.scroll_to_row(0, cx);
                    cx.notify();
                });
            }
        });
        self.batch_flow.inspection = Some(Inspection {
            choices,
            results,
            search,
            _subscriptions: vec![subscription, checked, active],
            showing_results: false,
            back: cx.focus_handle(),
            copies: copies::Copies::default(),
            scroll: ScrollHandle::default(),
            completed: Arc::default(),
            message: None,
        });
        self.focus_inspection_header(window, cx);
        cx.notify();
    }

    // The search and table handles outlive their panels. Move focus to a
    // mounted control before hiding a panel so Tab still reaches the next one.
    fn focus_inspection_header(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(review) = &self.batch_flow.inspection {
            review.back.focus(window, cx);
        }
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
        let rows: Vec<_> = review
            .choices
            .read(cx)
            .delegate()
            .checked
            .iter()
            .copied()
            .collect();
        if rows.is_empty() {
            return;
        }
        review.edit_choices(cx, |data| data.busy = true);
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
                review.edit_choices(cx,|data|data.busy=false);
                match work.read_result(result) {
                    Ok(rows) => {
                        let blocked = rows.iter().filter(|r| r.result.is_err()).count();
                        review.results.update(cx, |state, cx| {
                            state.delegate_mut().replace(rows);
                            state.set_selected_row(0, cx);
                            state.scroll_to_row(0, cx);
                            cx.notify();
                        });
                        review.showing_results = true;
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
        let title = match &self.work {
            Some(Work::ArchiveCopies(label, _)) => *label,
            _ => review.copies.title(),
        };
        let header = h_flex()
            .flex_shrink_0()
            .gap_2()
            .child(div().flex_1().text_xl().font_bold().child(
                region.map_or_else(|| title.to_owned(), |label| format!("{title} · {label}")),
            ))
            .child(
                Button::new("close-inspection")
                    .track_focus(&review.back)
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
        if let Some(view) = self.render_archive_copies(review, cx) {
            return panel.child(view).into_any_element();
        }
        if review.showing_results {
            return self
                .inspection_results(panel, review, cx)
                .into_any_element();
        }
        let data = review.choices.read(cx).delegate();
        let selected = data.checked.len();
        let matches = data.rows_count(cx);
        let total = data.total();
        let hidden = data.hidden;
        let checked = selected - hidden;
        if matches!(self.work, Some(Work::InspectArchives(_))) {
            // Keep the table out of the tab order while the worker can
            // replace it with results. Stop remains available in the footer.
            let count = review.completed.load(Ordering::Relaxed);
            let progress = if count == selected {
                format!("Inspected {count} of {selected} · Rechecking archives and saved run…")
            } else {
                format!("Inspected {count} of {selected} archives · Stop discards partial results.")
            };
            return panel
                .child(Tone::Info.notice(cx, "inspection-progress", progress))
                .child("Inspection leaves files and Activity results unchanged.")
                .into_any_element();
        }
        let info = "Read-only inspection checks for matching content. Files and Activity results stay unchanged.";
        let tools = h_flex().gap_2().flex_shrink_0().child(
            div().flex_1().min_w_0().child(
                Input::new(&review.search)
                    .aria_label("Filter verification failures by filename or row number")
                    .disabled(busy)
                    .cleanable(true),
            ),
        );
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
                            r.edit_choices(cx, |data| data.check_matching(true));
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
                            r.edit_choices(cx, |data| data.check_matching(false));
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
                            r.edit_choices(cx, |data| {
                                data.checked.clear();
                                data.hidden = 0;
                            });
                            cx.notify();
                        }
                    })),
            )
            .child(div().flex_1())
            .child(
                Button::new("recheck-archive-copies")
                    .small()
                    .label("Recheck copies…")
                    .tooltip("Choose the parent folder used to create separate copies")
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.focus_inspection_header(window, cx);
                        this.pick_copy_parent(true, cx);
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
            .child(if matches == 0 {
                div().flex_1().p_3().text_sm().child(if total == 0 {
                    "No verification failures to inspect."
                } else {
                    "No matching rows. Clear the filter to see all failures."
                })
            } else {
                viewport(
                    &review.choices,
                    "Verification failures",
                    |data| &mut data.width,
                    32.,
                )
                .on_key_down(cx.listener(Self::inspection_key))
            })
            .child(
                h_flex()
                    .flex_shrink_0()
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("Use ↑ and ↓ to move between rows. Space toggles the highlighted checkbox."),
                    )
                    .child(
                        Button::new("inspect-archives")
                        .primary()
                        .label(format!("Inspect selected ({selected})"))
                        .disabled(busy || selected == 0)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.focus_inspection_header(window, cx);
                            this.inspect_selected(cx);
                        })),
                ),
            )
            .into_any_element()
    }

    fn inspection_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key != "space"
            || event.keystroke.modifiers != Modifiers::default()
            || self.busy()
        {
            return;
        }
        let Some(review) = &self.batch_flow.inspection else {
            return;
        };
        // A focused checkbox or header button handles Space on its own.
        if review.choices.focus_handle(cx).is_focused(window)
            && let Some(pos) = review.choices.read(cx).selected_row()
        {
            review.edit_choices(cx, |data| data.toggle(pos));
            cx.stop_propagation();
            window.prevent_default();
        }
    }

    fn inspection_results(&self, panel: Div, review: &Inspection, cx: &mut Context<Self>) -> Div {
        let table = review.results.read(cx);
        let data = table.delegate();
        let total = data.rows.len();
        let matches = data.original + data.alternatives;
        let unavailable = total - matches;
        let summary = format!(
            "Showing {} of {total}   ·   Overall — {} original requests · {} different revisions · {unavailable} unavailable",
            data.rows_count(cx),
            data.original,
            data.alternatives
        );
        let complete = format!(
            "{matches} candidates · {} matching content. Inspection leaves verification failures and assignments unchanged.",
            format_bytes(data.bytes)
        );
        let mut filters = h_flex().flex_shrink_0().gap_2();
        for (different, label) in [
            (false, format!("All results ({total})")),
            (true, format!("Different revisions ({})", data.alternatives)),
        ] {
            filters = filters.child(
                Button::new(("result-filter", usize::from(different)))
                    .small()
                    .label(label)
                    .selected(data.different == different)
                    .toggled(data.different == different)
                    .disabled(different && data.alternatives == 0)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let Some(review) = &this.batch_flow.inspection else {
                            return;
                        };
                        review.results.update(cx, |state, cx| {
                            let current = state
                                .selected_row()
                                .and_then(|pos| state.delegate().item(pos))
                                .map(|row| row.row);
                            if let Some(pos) = state.delegate_mut().filter(different, current) {
                                state.set_selected_row(pos, cx);
                                state.scroll_to_row(pos, cx);
                            } else {
                                state.clear_selection(cx);
                            }
                            cx.notify();
                        });
                        window.focus(&review.results.focus_handle(cx), cx);
                        cx.notify();
                    })),
            );
        }
        let change = Button::new("choose-archives")
            .small()
            .label("Change selection")
            .on_click(cx.listener(|this, _, window, cx| {
                this.focus_inspection_header(window, cx);
                if let Some(r) = &mut this.batch_flow.inspection {
                    r.showing_results = false;
                    r.results.update(cx, |state, cx| {
                        state.delegate_mut().replace(Vec::new());
                        state.clear_selection(cx);
                    });
                    r.message = None;
                    r.scroll.set_offset(Point::default());
                }
                cx.notify();
            }));
        let active = table.selected_row().and_then(|index| data.item(index));
        panel
            .child(review.tone().notice(cx, "inspection-complete", complete))
            .child(
                filters.child(div().flex_1()).child(change).child(
                    Button::new("review-archive-copies")
                        .small()
                        .primary()
                        .label("Review copies")
                        .disabled(self.busy() || matches == 0)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.focus_inspection_header(window, cx);
                            this.choose_archive_copies(cx);
                        })),
                ),
            )
            .child(div().font_semibold().text_sm().child(summary))
            .child(viewport(
                &review.results,
                "Inspection results",
                |data| &mut data.width,
                26.,
            ))
            .when_some(active, |p, row| {
                p.child(result_card(row, &review.scroll, cx))
            })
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

fn result_card(row: &ArchiveInspection, scroll: &ScrollHandle, cx: &App) -> Div {
    let i = row.row;
    let mut identity = v_flex().gap_1().flex_shrink_0().child(technical(
        ("requested", i),
        format!("Requested · #{i}"),
        &row.requested,
        cx,
    ));
    let mut card = v_flex().min_w_0().flex_shrink_0().gap_1().text_sm();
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
                identity = identity.child(technical(
                    ("found", i),
                    format!("Found · #{}", found.target_row),
                    &found.target_name,
                    cx,
                ));
                card = card.child(Tone::Warning.notice(cx, ("revision", i), reason));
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
    v_flex()
        .h(relative(0.35))
        .min_h(px(244.))
        .flex_shrink_0()
        .min_w_0()
        .p_2()
        .gap_1()
        .rounded(cx.theme().radius)
        .bg(plan_card(cx))
        // Keep unusually long names from pushing the evidence offscreen.
        .child(
            div()
                .id(("inspection-identity", i))
                .flex_shrink_0()
                .max_h(px(100.))
                .overflow_y_scroll()
                .child(identity),
        )
        .child(activity_scroll(
            "inspection-details",
            "Selected archive evidence",
            scroll,
            card,
            cx,
        ))
}
