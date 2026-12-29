//! Separate choices from the immutable preview and the current-file report.
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use gpui_base::StyledExt;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::{
    ArchiveCopyEntry, ArchiveCopyReview, ArchiveInspection, CopyConsent, RowOutcome,
};

use super::super::{
    FetcherWindow, Inspection, Tone, Work, activity_scroll, plan_card, size_label, technical,
};
use super::{Action, Copies, Outcome, Stage};
use crate::window::handoff_view::progress_detail;

const PAGE_SIZE: usize = 16;

impl FetcherWindow {
    pub(in crate::window::archive_inspection) fn render_archive_copies(
        &self,
        inspection: &Inspection,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let copies = &inspection.copies;
        let panel = v_flex().min_h_0().flex_1().min_w_0().gap_2().text_sm();
        if let Some(Work::ArchiveCopies(operation, stop)) = &self.work {
            let stopping = stop.load(Ordering::Relaxed);
            let progress = copies.handoff.lock().ok().and_then(|p| p.clone());
            let count = inspection.completed.load(Ordering::Relaxed);
            let detail = if let Some(progress) = progress {
                format!("Checking original Handoff · {}", progress_detail(&progress))
            } else {
                format!("{operation} · {count} processed")
            };
            return Some(
                panel
                    .child(Tone::Info.notice(cx, "copy-progress", detail))
                    .child(if stopping {
                        "Stopping at a safe boundary. Existing files will be kept."
                    } else {
                        "Original files and outcomes stay unchanged. Stop keeps completed work."
                    })
                    .when_some(copies.parent.as_deref(), |p, path| {
                        p.child(technical_path("copy-parent", "Parent folder", path, cx))
                    }),
            );
        }
        match &copies.stage {
            Stage::Inspection => None,
            Stage::Choose => Some(self.render_choices(panel, inspection, cx)),
            Stage::Finished(Outcome::Preview(review)) => {
                Some(self.render_preview(panel, inspection, review, cx))
            }
            Stage::Finished(Outcome::Checked { .. }) | Stage::Failed => {
                Some(self.render_report(panel, inspection, cx))
            }
        }
    }

    fn edit_copy_choices(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Copies, &[ArchiveInspection]),
    ) {
        if !self.busy()
            && let Some(inspection) = &mut self.batch_flow.inspection
            && matches!(inspection.copies.stage, Stage::Choose)
        {
            edit(
                &mut inspection.copies,
                &inspection.results.read(cx).delegate().rows,
            );
            inspection.message = None;
            cx.notify();
        }
    }

    fn render_choices(&self, panel: Div, inspection: &Inspection, cx: &mut Context<Self>) -> Div {
        let copies = &inspection.copies;
        let data = inspection.results.read(cx).delegate();
        let different = copies.different;
        let total = if different {
            data.alternatives
        } else {
            data.rows.len()
        };
        let mut visible_selected = 0;
        let cards = data
            .rows
            .iter()
            .filter(|row| !different || row.result.as_ref().is_ok_and(|m| m.target != row.origin))
            .skip(copies.page * PAGE_SIZE)
            .take(PAGE_SIZE)
            .map(|row| {
                if copies.selected.contains(&row.row) {
                    visible_selected += 1;
                }
                self.choice_card(copies, row, cx)
            });
        let list = v_flex().gap_2().flex_shrink_0().children(cards);
        let selected = copies.selected.len();
        let hidden = selected - visible_selected;
        let filters = h_flex()
            .gap_2()
            .flex_shrink_0()
            .child(
                Button::new("copy-different")
                    .small()
                    .label(format!("Different revisions ({})", data.alternatives))
                    .disabled(self.busy() || data.alternatives == 0)
                    .selected(different)
                    .toggled(different)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.edit_copy_choices(cx, |copies, _| {
                            copies.different = !different;
                            copies.page = 0;
                        });
                        if let Some(inspection) = &this.batch_flow.inspection {
                            inspection.scroll.set_offset(Point::default());
                        }
                    })),
            )
            .child(div().flex_1())
            .child(
                Button::new("copy-originals")
                    .small()
                    .label(format!("Select original matches ({})", data.original))
                    .disabled(self.busy() || different || data.original == 0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.edit_copy_choices(cx, Copies::select_originals);
                    })),
            )
            .child(
                Button::new("clear-copies")
                    .small()
                    .label("Clear all")
                    .disabled(self.busy() || (selected == 0 && copies.acknowledged.is_empty()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.edit_copy_choices(cx, |copies, _| {
                            copies.selected.clear();
                            copies.acknowledged.clear();
                        });
                    })),
            );
        let summary =
            format!("{selected} selected · {hidden} hidden by filter or page · {total} results");
        let actions = h_flex()
            .gap_2()
            .flex_shrink_0()
            .child(back_button("Cancel", cx))
            .child(
                div()
                    .flex_1()
                    .text_xs()
                    .child("Choose a separate parent folder. Preview writes nothing."),
            )
            .child(
                Button::new("choose-copy-parent")
                    .primary()
                    .label("Choose destination…")
                    .disabled(self.busy() || selected == 0)
                    .on_click(cx.listener(|this, _, _, cx| this.pick_copy_parent(false, cx))),
            );
        panel
            .child(filters)
            .child(div().font_semibold().child(summary))
            .when_some(inspection.message.as_ref(), |p, (tone, message)| {
                p.child(tone.notice(cx, "copy-choice-status", message.clone()))
            })
            .when(total > PAGE_SIZE, |p| {
                p.child(pages(copies.page, total, cx))
            })
            .child(activity_scroll(
                "copy-choices",
                "Choose exact catalog entries",
                &inspection.scroll,
                list,
                cx,
            ))
            .child(actions)
    }

    fn choice_card(&self, copies: &Copies, row: &ArchiveInspection, cx: &Context<Self>) -> Div {
        let i = row.row;
        let mut card = card(cx).child(technical(
            ("copy-request", i),
            format!("Requested · #{i}"),
            &row.requested,
            cx,
        ));
        let found = match &row.result {
            Ok(found) => found,
            Err(reason) => {
                return card.child(Tone::Warning.notice(
                    cx,
                    ("copy-blocked", i),
                    format!("Unavailable · {reason}"),
                ));
            }
        };
        let different = row.origin != found.target;
        let unselected = found.target_outcome == RowOutcome::Unresolved;
        let target = found.target_row;
        if different {
            card = card
                .child(technical(
                    ("copy-target", i),
                    format!("Found · #{target}"),
                    &found.target_name,
                    cx,
                ))
                .child(
                    div()
                        .font_semibold()
                        .text_color(cx.theme().warning)
                        .child(format!(
                            "Different revision · {}. This copy will not satisfy request #{i}.",
                            if unselected {
                                "Unresolved"
                            } else {
                                "Another failed request"
                            }
                        )),
                );
        }
        let acknowledged = copies.acknowledged.contains(&i);
        if unselected {
            card = card.child(
                Checkbox::new(("ack-copy", i))
                    .label(format!(
                        "I understand that #{target} was never selected for download"
                    ))
                    .checked(acknowledged)
                    .disabled(self.busy())
                    .on_click(cx.listener(move |this, value, _, cx| {
                        this.edit_copy_choices(cx, |copies, _| {
                            copies.acknowledge(i, *value);
                        });
                    })),
            );
        }
        let label = if different {
            format!("Confirm a separate copy from #{i} for #{target}")
        } else {
            format!("Include original match #{i}")
        };
        card.child(
            h_flex()
                .gap_2()
                .child(
                    Checkbox::new(("choose-copy", i))
                        .label(label)
                        .checked(copies.selected.contains(&i))
                        .disabled(self.busy() || (unselected && !acknowledged))
                        .on_click(cx.listener(move |this, value, _, cx| {
                            this.edit_copy_choices(cx, |copies, rows| {
                                if let Some(row) = rows.iter().find(|row| row.row == i) {
                                    copies.confirm(row, *value);
                                }
                            });
                        })),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .child(size_label(found.length)),
                ),
        )
    }

    fn render_preview(
        &self,
        panel: Div,
        inspection: &Inspection,
        review: &Arc<ArchiveCopyReview>,
        cx: &mut Context<Self>,
    ) -> Div {
        let page = inspection.copies.page;
        let entries = review.entries();
        let list = v_flex()
            .gap_2()
            .flex_shrink_0()
            .child(technical_path(
                "copy-payload",
                "New output folder",
                review.payload(),
                cx,
            ))
            .children(
                entries
                    .iter()
                    .skip(page * PAGE_SIZE)
                    .take(PAGE_SIZE)
                    .map(|entry| mapping(review.payload(), entry, cx)),
            );
        let frozen = Arc::clone(review);
        panel
            .child(div().font_bold().child(format!(
                "{} selected · {} · New folder only · Existing files stay intact",
                entries.len(),
                size_label(review.bytes())
            )))
            .when(entries.len() > PAGE_SIZE, |p| {
                p.child(pages(page, entries.len(), cx))
            })
            .child(activity_scroll(
                "copy-review",
                "Proposed files and matching digests",
                &inspection.scroll,
                list,
                cx,
            ))
            .child(
                h_flex()
                    .gap_2()
                    .flex_shrink_0()
                    .child(back_button("Cancel", cx))
                    .child(
                        Button::new("change-copy-selection")
                            .label("Change choices")
                            .disabled(self.busy())
                            .on_click(cx.listener(|this, _, _, cx| {
                                if !this.busy()
                                    && let Some(inspection) = &mut this.batch_flow.inspection
                                {
                                    inspection.copies.stage = Stage::Choose;
                                    inspection.copies.page = 0;
                                    inspection.message = None;
                                    inspection.scroll.set_offset(Point::default());
                                    cx.notify();
                                }
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("create-archive-copies")
                            .primary()
                            .label("Create verified copies")
                            .disabled(self.busy())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(parent) = this
                                    .batch_flow
                                    .inspection
                                    .as_ref()
                                    .and_then(|r| r.copies.parent.clone())
                                {
                                    this.run_archive_copies(
                                        Action::Create(Arc::clone(&frozen)),
                                        parent,
                                        cx,
                                    );
                                }
                            })),
                    ),
            )
    }

    fn render_report(&self, panel: Div, inspection: &Inspection, cx: &mut Context<Self>) -> Div {
        let mut list = v_flex()
            .gap_3()
            .flex_shrink_0()
            .when_some(inspection.message.as_ref(), |p, (tone, message)| {
                p.child(tone.notice(cx, "copy-report-status", message.clone()))
            });
        if let Stage::Finished(Outcome::Checked { report, original }) = &inspection.copies.stage {
            list = list.child(technical_path(
                "checked-parent",
                "Parent folder",
                &report.parent,
                cx,
            ));
            match original {
                Ok(coverage) => {
                    let verified = coverage.combined;
                    let combined = self.inspection_run().and_then(|run| {
                        let scope = &run.review.summary;
                        let total = scope.components.checked_sub(scope.skipped)?;
                        let remaining = total.checked_sub(verified)?;
                        Some(format!(
                            "Combined coverage · {verified} of {total} in scope · {remaining} remaining"
                        ))
                    });
                    let headline = combined.unwrap_or_else(|| {
                        "Combined coverage unavailable. Reopen the saved run.".into()
                    });
                    let detail = format!(
                        "Original Handoff · {} verified   |   Separate copies · {} distinct targets in this parent",
                        coverage.original, report.verified
                    );
                    list = list.child(
                        card(cx)
                            .child(div().font_bold().child(headline))
                            .child(detail),
                    );
                }
                Err(error) => {
                    list =
                        list.child(div().child(format!("Combined coverage unavailable. {error}")));
                }
            }
            let page = inspection.copies.page;
            let total = report.payloads.len().max(report.issues.len());
            if total > PAGE_SIZE {
                list = list.child(pages(page, total, cx));
            }
            for (i, path) in report
                .payloads
                .iter()
                .enumerate()
                .skip(page * PAGE_SIZE)
                .take(PAGE_SIZE)
            {
                list = list.child(technical_path(
                    ("copy-verified", i),
                    format!("Copy folder {}", i + 1),
                    path,
                    cx,
                ));
            }
            for (i, issue) in report
                .issues
                .iter()
                .enumerate()
                .skip(page * PAGE_SIZE)
                .take(PAGE_SIZE)
            {
                list = list.child(
                    card(cx)
                        .child(Tone::Warning.notice(cx, ("copy-issue", i), issue.message.clone()))
                        .child(technical_path(
                            ("copy-issue-path", i),
                            "Affected folder",
                            &issue.folder,
                            cx,
                        )),
                );
            }
        } else if let Some(path) = &inspection.copies.parent {
            list = list.child(technical_path(
                "attempted-parent",
                "Parent folder",
                path,
                cx,
            ));
        }
        panel
            .child(activity_scroll(
                "copy-report",
                "Verified copies and exceptions",
                &inspection.scroll,
                list,
                cx,
            ))
            .child(
                h_flex()
                    .gap_2()
                    .flex_shrink_0()
                    .child(back_button("Back to inspection", cx))
                    .child(div().flex_1())
                    .child(
                        Button::new("choose-recheck-folder")
                            .label("Choose parent…")
                            .disabled(self.busy())
                            .on_click(
                                cx.listener(|this, _, _, cx| this.pick_copy_parent(true, cx)),
                            ),
                    )
                    .child(
                        Button::new("check-archive-copies")
                            .primary()
                            .label("Recheck copies")
                            .disabled(self.busy())
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(parent) = this
                                    .batch_flow
                                    .inspection
                                    .as_ref()
                                    .and_then(|r| r.copies.parent.clone())
                                {
                                    this.run_archive_copies(Action::Recheck, parent, cx);
                                }
                            })),
                    ),
            )
    }
}

fn back_button(label: &'static str, cx: &mut Context<FetcherWindow>) -> Button {
    Button::new("cancel-copy-review")
        .label(label)
        .on_click(cx.listener(|this, _, _, cx| {
            if !this.busy()
                && let Some(inspection) = &mut this.batch_flow.inspection
            {
                inspection.copies = Copies::default();
                inspection.message = None;
                inspection.scroll.set_offset(Point::default());
                this.status = "Returned to ZIP inspection. Original outcomes unchanged.".into();
                cx.notify();
            }
        }))
}

fn pages(page: usize, total: usize, cx: &mut Context<FetcherWindow>) -> Div {
    let count = total.div_ceil(PAGE_SIZE);
    let button = |label: &'static str, index: usize| {
        Button::new(label)
            .small()
            .label(label)
            .disabled(index == page || index >= count)
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.busy()
                    && index < count
                    && let Some(inspection) = &mut this.batch_flow.inspection
                {
                    inspection.copies.page = index;
                    inspection.scroll.set_offset(Point::default());
                    cx.notify();
                }
            }))
    };
    h_flex()
        .gap_2()
        .flex_shrink_0()
        .child(button("Previous", page.saturating_sub(1)))
        .child(format!("Page {} of {count}", page + 1))
        .child(button("Next", page + 1))
}

fn card(cx: &App) -> Div {
    v_flex()
        .min_w_0()
        .flex_shrink_0()
        .gap_2()
        .p_3()
        .bg(plan_card(cx))
        .border_1()
        .border_color(cx.theme().border)
        .rounded(cx.theme().radius)
}

fn mapping(payload: &Path, entry: &ArchiveCopyEntry, cx: &App) -> Div {
    let row = entry.row;
    let consent = match entry.consent {
        CopyConsent::Original => "Original match",
        CopyConsent::Alternate => "Different failed request",
        CopyConsent::PreviouslyUnselected => "Previously unselected revision",
    };
    card(cx)
        .child(div().font_semibold().child(format!(
            "{consent} · #{} → #{} · {} · {} trailing",
            row,
            entry.target_row,
            size_label(entry.length),
            size_label(entry.expanded - entry.length)
        )))
        .child(technical(
            ("preview-request", row),
            "Requested",
            &entry.requested,
            cx,
        ))
        .child(technical_path(
            ("preview-target", row),
            "Proposed path",
            &payload.join(&entry.name),
            cx,
        ))
        .child(technical(
            ("preview-hash", row),
            "Copy SHA-256",
            &entry.sha256,
            cx,
        ))
        .child(technical(
            ("preview-source", row),
            "ZIP SHA-256",
            &entry.archive_sha256,
            cx,
        ))
}

fn technical_path(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    path: &Path,
    cx: &App,
) -> Div {
    if let Some(value) = path.to_str() {
        technical(id, label, value, cx)
    } else {
        div().child("This native path cannot be displayed exactly.")
    }
}
