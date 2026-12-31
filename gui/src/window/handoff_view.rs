//! Current-run Handoff presentation. Qualification and folder effects stay in
//! the Handoff coordinator; rendering never promotes recorded transfer counts.

use gpui_base::StyledExt;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::{BatchVerifiedHandoff, HandoffPhase, HandoffProgress};

use crate::review::display_text;

use super::batch::count_label;
use super::batch_flow::BatchRunResult;
use super::continuation::source_gap_summary;
use super::download_activity::format_bytes;
use super::handoff::HandoffAction;
use super::handoff_state::{BatchHandoffReview, BatchHandoffStatus};
use super::plan_overview::{plan_background, plan_card};
use super::presentation::{Tone, grouped};
use super::{FetcherWindow, Section};

const CATALOG_PAGE_SIZE: usize = 40;

/// Qualification covers the full DAT. Only the frozen run can distinguish
/// deliberate skips from rows excluded by the region filter.
struct HandoffScope {
    remaining: usize,
    skipped: usize,
    outside: usize,
}

impl HandoffScope {
    fn checked(
        verified: usize,
        full_remaining: usize,
        components: usize,
        skipped: usize,
    ) -> Option<Self> {
        let unverified = components.checked_sub(verified)?;
        Some(Self {
            remaining: unverified.checked_sub(skipped)?,
            skipped,
            outside: full_remaining.checked_sub(unverified)?,
        })
    }

    fn detail(&self, region: Option<&str>) -> String {
        let scope = region.unwrap_or("scope");
        let mut parts = vec![format!("{} remaining in {scope}", grouped(self.remaining))];
        if self.skipped > 0 {
            parts.push(format!("{} skipped by choice", grouped(self.skipped)));
        }
        if self.outside > 0 {
            parts.push(format!("{} outside {scope}", grouped(self.outside)));
        }
        parts.join(" · ")
    }
}

struct RunScope {
    complete: bool,
    without_source: usize,
    detail: String,
}

fn checked_run_scope(run: &BatchRunResult, result: &BatchVerifiedHandoff) -> Option<RunScope> {
    let summary = &run.review.summary;
    let scope = HandoffScope::checked(
        result.verified_rows,
        result.remaining_rows,
        summary.components,
        summary.skipped,
    )?;
    let selected = run.review.estimate.selected;
    if result.verified_rows > selected {
        return None;
    }
    let region = match run.review.catalogs.as_slice() {
        [catalog] => catalog.region.map(|region| region.label()),
        _ => None,
    };
    let without_source = summary
        .components
        .checked_sub(summary.skipped)?
        .checked_sub(selected)?;
    let mut detail = scope.detail(region);
    if result.verified_rows < selected {
        detail.push_str(&format!(
            " · {} selected but unverified",
            grouped(selected - result.verified_rows)
        ));
    }
    if without_source > 0 {
        detail.push_str(" · ");
        detail.push_str(&source_gap_summary(
            without_source,
            run.review.remaining_sources,
        ));
    }
    Some(RunScope {
        complete: scope.remaining == 0,
        without_source,
        detail,
    })
}

fn remaining_detail(scope: Option<RunScope>, full_remaining: usize) -> String {
    scope.map_or_else(
        || format!("{} remaining in the full catalog", grouped(full_remaining)),
        |scope| scope.detail,
    )
}

pub(super) fn checked_status(
    run: Option<&BatchRunResult>,
    result: &BatchVerifiedHandoff,
) -> (Tone, String) {
    let scope = run.and_then(|run| checked_run_scope(run, result));
    let tone = if result.verified_rows > 0 && scope.as_ref().is_some_and(|scope| scope.complete) {
        Tone::Success
    } else {
        Tone::Warning
    };
    let detail = remaining_detail(scope, result.remaining_rows);
    let message = format!(
        "Handoff checked: {} verified · {detail}",
        grouped(result.verified_rows)
    );
    (tone, message)
}

fn selected_detail(
    verified: usize,
    selected: usize,
    failed: Option<usize>,
    without_source: usize,
) -> String {
    let mut parts = vec![format!(
        "{} of {} selected verified",
        grouped(verified),
        grouped(selected)
    )];
    if let Some(count) = failed.filter(|count| *count > 0) {
        parts.push(format!("{} failed in Activity", grouped(count)));
    }
    if without_source > 0 {
        parts.push(format!(
            "{} without a selected source",
            grouped(without_source)
        ));
    }
    parts.join(" · ")
}

impl FetcherWindow {
    /// A historical check belongs only to this approved draft and destination.
    /// It never authorizes a new download, copy or folder open.
    pub(super) fn checked_batch_summary(&self, cx: &App) -> Option<String> {
        if self.busy() || self.batch_flow.review_error.is_some() || !self.batch_resume_available(cx)
        {
            return None;
        }
        let run = self.batch_flow.last_run.as_ref()?;
        if self
            .batch_flow
            .destination_check
            .as_ref()
            .is_some_and(|check| check.folder == run.folder && check.error.is_some())
        {
            return None;
        }
        let BatchHandoffStatus::Checked(result) = &self.current_batch_handoff()?.state else {
            return None;
        };
        let selected = run.review.estimate.selected;
        let unverified = selected.checked_sub(result.verified_rows)?;
        Some(format!(
            "Last folder check · {} selected · {} verified · {} still unverified",
            grouped(selected),
            grouped(result.verified_rows),
            grouped(unverified)
        ))
    }

    pub(super) fn render_batch_handoff(&self, cx: &mut Context<Self>) -> AnyElement {
        let review = self.current_batch_handoff();
        let saved_return = self.saved_return_path();
        let context = if self.batch_flow.is_downloading() {
            self.batch_flow
                .activity_folder
                .as_ref()
                .zip(self.batch_flow.review.as_deref())
        } else {
            self.batch_flow
                .last_run
                .as_ref()
                .map(|run| (&run.folder, run.review.as_ref()))
        };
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
                    .flex_wrap()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(170.))
                            .text_xl()
                            .font_bold()
                            .child("Retro Distro handoff"),
                    )
                    .child(
                        Button::new("batch-handoff-back-activity")
                            .label("Back to Activity")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_batch_activity = true;
                                this.section = Section::Activity;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("batch-handoff-recheck")
                            .label("Recheck verified folder")
                            .disabled(self.busy())
                            .on_click(cx.listener(|this, _, _, cx| this.check_batch_handoff(cx))),
                    )
                    .child(Button::new("batch-handoff-save-collection-return")
                        .label("Save collection return…")
                        .tooltip("Choose the original Retro Distro request and a folder for its verified file list.")
                        .disabled(self.busy() || review.and_then(BatchHandoffReview::ready_folder).is_none())
                        .on_click(cx.listener(|this, _, _, cx| this.choose_collection_return(cx)))),
            )
            .when_some(context, |view, (run_folder, run_review)| {
                let folder = display_text(&run_folder.display().to_string());
                view.child(
                    div()
                        .id("batch-handoff-run-context")
                        .flex_shrink_0()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .tooltip(move |window, cx| Tooltip::new(folder.clone()).build(window, cx))
                        .child(format!(
                            "Approved run · {} · {} in scope · {}",
                            count_label(run_review.summary.catalogs, "catalog", "catalogs"),
                            count_label(run_review.summary.components, "component", "components"),
                            display_text(&run_folder.display().to_string())
                        )),
                )
            })
            .child(self.render_batch_handoff_status(review, cx))
            .when_some(saved_return, |view, manifest| {
                let path = display_text(&manifest.display().to_string());
                view.child(
                    v_flex().gap_2().flex_shrink_0().min_w_0()
                        .child(h_flex().gap_2().flex_wrap()
                            .child(Button::new("open-saved-return-in-distro")
                                .label("Open in Retro Distro")
                                .primary()
                                .disabled(self.busy())
                                .on_click(cx.listener(|this, _, _, cx| this.open_saved_return_in_distro(false, cx))))
                            .child(Button::new("choose-distro-for-saved-return")
                                .label("Choose Retro Distro app…")
                                .disabled(self.busy())
                                .on_click(cx.listener(|this, _, _, cx| this.open_saved_return_in_distro(true, cx)))))
                        .child(div().text_xs().child("To open manually, use Catalogs → Open collection return in the original Archive. Select the saved manifest and the verified folder above."))
                        .child(div()
                            .id("saved-collection-return-manifest")
                            .min_w_0().truncate().text_xs()
                            .tooltip({
                                let path = path.clone();
                                move |window, cx| Tooltip::new(path.clone()).build(window, cx)
                            })
                            .child(path)),
                )
            })
            .when_some(self.source_plan_action(), |view, action| view.child(
                h_flex().flex_shrink_0().gap_2().flex_wrap()
                    .child(div().flex_1().min_w_0().text_xs().child(action.guidance()))
                    .child(Button::new("handoff-prepare-remaining-sources").small()
                        .label(action.label()).disabled(self.busy())
                        .on_click(cx.listener(|this, _, _, cx| this.prepare_remaining_sources(cx))))))
            .map(|view| {
                if let Some(review) = review
                    && let BatchHandoffStatus::Checked(result) = &review.state
                {
                    view.when(result.verified_rows > 0 && saved_return.is_none(), |view| {
                        view.child(handoff_import_guidance(cx))
                    })
                    .child(self.render_batch_handoff_catalogs(review, result, cx))
                } else {
                    view.child(div().flex_1().min_h_0())
                }
            })
            .into_any_element()
    }

    fn render_batch_handoff_status(
        &self,
        review: Option<&BatchHandoffReview>,
        cx: &mut Context<Self>,
    ) -> Div {
        let card = v_flex()
            .flex_shrink_0()
            .min_w_0()
            .gap_2()
            .p_3()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius)
            .bg(plan_card(cx));
        if let Some(progress) = self.active_handoff_progress() {
            return card
                .child(render_handoff_progress(&progress, cx))
                .child(div().text_sm().child(
                    "Checking current files against their original catalogs. Results appear when qualification finishes.",
                ));
        }
        match review.map(|review| &review.state) {
            Some(BatchHandoffStatus::Checking) => card
                .child(h_flex().gap_2().child(crate::busy::spinner("handoff-preparing-spinner", None))
                    .child("Checking this run’s current files"))
                .child(div().text_sm().child(
                    "Checking current files against their original catalogs. Results appear when qualification finishes.",
                )),
            Some(BatchHandoffStatus::Checked(result)) => {
                let run = self.batch_flow.last_run.as_ref();
                let scope = run.and_then(|run| checked_run_scope(run, result));
                let complete = scope.as_ref().is_some_and(|scope| scope.complete);
                let counts = match (&scope, run) {
                    (Some(scope), Some(run)) => {
                        let failed = run.status.is_ok().then(|| self.batch_flow.queue.counts().failed);
                        selected_detail(result.verified_rows, run.review.estimate.selected, failed, scope.without_source)
                    }
                    _ => format!("{} verified", grouped(result.verified_rows)),
                };
                let detail = remaining_detail(scope, result.remaining_rows);
                let (title, badge, color) = if result.verified_rows == 0 {
                    (
                        "No verified files to hand off",
                        "No qualified output",
                        cx.theme().muted_foreground,
                    )
                } else if complete {
                    (
                        "All requested components in scope are verified",
                        "Ready",
                        cx.theme().success,
                    )
                } else {
                    (
                        "Verified files are ready for review",
                        "Partial handoff",
                        cx.theme().warning,
                    )
                };
                card.child(
                    h_flex()
                        .min_w_0()
                        .gap_2()
                        .child(div().flex_1().min_w_0().font_semibold().child(title))
                        .child(handoff_badge(badge, color)),
                )
                .child(
                    div().text_sm().child(Text::new(
                        "batch-handoff-qualified-counts".into(),
                        counts.into(),
                    )),
                )
                .child(div().text_sm().child(detail))
                .map(|card| {
                    if let Some(folder) = review.and_then(BatchHandoffReview::ready_folder) {
                        let folder_label = display_text(&folder.display().to_string());
                        card.child(
                            div()
                                .id("batch-handoff-qualified-folder")
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .font_family(cx.theme().mono_font_family.clone())
                                .tooltip({
                                    let folder = folder_label.clone();
                                    move |window, cx| Tooltip::new(folder.clone()).build(window, cx)
                                })
                                .child(folder_label),
                        )
                        .child(
                            h_flex()
                                .min_w_0()
                                .gap_2()
                                .child(
                                    Button::new("copy-batch-verified-folder")
                                        .label("Copy folder path")
                                        .primary()
                                        .disabled(self.busy() || folder.to_str().is_none())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.use_batch_handoff(HandoffAction::Copy, cx)
                                        })),
                                )
                                .child(
                                    Button::new("open-batch-verified-folder")
                                        .label("Open folder")
                                        .disabled(self.busy())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.use_batch_handoff(HandoffAction::Open, cx)
                                        })),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child("Copy and Open recheck the current files."),
                                ),
                        )
                    } else {
                        card.child(div().text_sm().child(
                            "Review the remaining components in Activity and retry eligible downloads.",
                        ))
                    }
                })
            }
            Some(BatchHandoffStatus::Failed(error)) => {
                let message = display_text(error);
                card.child(
                    h_flex()
                        .gap_2()
                        .child(div().flex_1().font_semibold().child("Verified folder could not be checked"))
                        .child(handoff_badge("Check failed", cx.theme().danger)),
                )
                .child(
                    div()
                        .text_sm()
                        .max_h(px(96.))
                        .overflow_y_scrollbar()
                        .id("batch-handoff-error-detail")
                        .child(message),
                )
                .child(div().text_sm().child(
                    "Resolve the issue and recheck this run. Activity keeps its recorded outcomes.",
                ))
            }
            Some(BatchHandoffStatus::Stopped) => card
                .child(div().font_semibold().child("Verified-folder check stopped"))
                .child(div().text_sm().child(
                    "Recheck to qualify this run’s current files. Activity keeps its recorded outcomes.",
                )),
            None => card
                .child(div().font_semibold().child("No current Handoff check"))
                .child(div().text_sm().child(
                    "Recheck this run’s files before handing them to Retro Distro.",
                )),
        }
    }

    fn render_batch_handoff_catalogs(
        &self,
        review: &BatchHandoffReview,
        result: &BatchVerifiedHandoff,
        cx: &mut Context<Self>,
    ) -> Div {
        let last_page = result.catalogs.len().saturating_sub(1) / CATALOG_PAGE_SIZE;
        let page = review.page.min(last_page);
        let start = page * CATALOG_PAGE_SIZE;
        let end = start
            .saturating_add(CATALOG_PAGE_SIZE)
            .min(result.catalogs.len());
        // The exact run and page own the scroll position. Theme changes keep
        // that identity, while another run cannot inherit its scroll offset.
        let scroll_id = format!(
            "batch-handoff-catalogs-{:?}-{}-{page}",
            review.key.workspace, review.key.fingerprint
        );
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
                h_flex()
                    .flex_shrink_0()
                    .min_w_0()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(div().flex_1().font_semibold().child("Catalog results"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("Original catalog identities · current file check"),
                    ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .px_3()
                    .children(
                        result
                            .catalogs
                            .iter()
                            .skip(start)
                            .take(CATALOG_PAGE_SIZE)
                            .enumerate()
                            .map(|(offset, catalog)| {
                                let detail = self
                                    .batch_flow
                                    .last_run
                                    .as_ref()
                                    .and_then(|run| run.review.catalogs.get(start + offset))
                                    .filter(|entry| entry.id.to_string() == catalog.catalog_sha256)
                                    .and_then(|entry| {
                                        let scope = HandoffScope::checked(
                                            catalog.verified_rows,
                                            catalog.remaining_rows,
                                            entry.readiness.components,
                                            entry.readiness.skipped,
                                        )?;
                                        Some(
                                            scope.detail(entry.region.map(|region| region.label())),
                                        )
                                    })
                                    .unwrap_or_else(|| {
                                        format!(
                                            "{} remaining in the full catalog",
                                            grouped(catalog.remaining_rows)
                                        )
                                    });
                                let name = display_text(
                                    catalog
                                        .catalog_name
                                        .as_deref()
                                        .unwrap_or("Original catalog"),
                                );
                                let version = catalog.catalog_version.as_deref().map(display_text);
                                let identity: SharedString = format!(
                                    "{}{}\nDAT SHA-256 {}",
                                    name,
                                    version
                                        .as_ref()
                                        .map(|version| format!(" · {version}"))
                                        .unwrap_or_default(),
                                    catalog.catalog_sha256
                                )
                                .into();
                                v_flex()
                                    .flex_shrink_0()
                                    .min_w_0()
                                    .gap_1()
                                    .py_2()
                                    .when(offset > 0, |row| {
                                        row.border_t_1().border_color(cx.theme().border)
                                    })
                                    .child(
                                        h_flex()
                                            .min_w_0()
                                            .gap_3()
                                            .child(
                                                div()
                                                    .id((
                                                        "batch-handoff-catalog-name",
                                                        start + offset,
                                                    ))
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_sm()
                                                    .font_semibold()
                                                    .tooltip(move |window, cx| {
                                                        Tooltip::new(identity.clone())
                                                            .build(window, cx)
                                                    })
                                                    .child(name),
                                            )
                                            .child(div().flex_shrink_0().text_sm().child(format!(
                                                "{} verified · {detail}",
                                                grouped(catalog.verified_rows)
                                            ))),
                                    )
                                    .when_some(version, |row, version| {
                                        row.child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(version),
                                        )
                                    })
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_xs()
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .text_color(cx.theme().muted_foreground)
                                            .child(format!(
                                                "DAT SHA-256 {}",
                                                catalog.catalog_sha256
                                            )),
                                    )
                            }),
                    )
                    .overflow_y_scrollbar()
                    .id(scroll_id),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .min_w_0()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(div().flex_1().text_xs().child(format!(
                        "Catalogs {}–{} of {} · {CATALOG_PAGE_SIZE} per page",
                        grouped(start + usize::from(end > start)),
                        grouped(end),
                        grouped(result.catalogs.len())
                    )))
                    .child(
                        Button::new("batch-handoff-previous")
                            .small()
                            .label("Previous")
                            .disabled(page == 0)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.current_batch_handoff().is_none() {
                                    return;
                                }
                                if let Some(review) = &mut this.batch_handoff {
                                    review.page = review.page.saturating_sub(1);
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("batch-handoff-next")
                            .small()
                            .label("Next")
                            .disabled(page >= last_page)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.current_batch_handoff().is_none() {
                                    return;
                                }
                                if let Some(review) = &mut this.batch_handoff
                                    && let BatchHandoffStatus::Checked(result) = &review.state
                                {
                                    let last_page =
                                        result.catalogs.len().saturating_sub(1) / CATALOG_PAGE_SIZE;
                                    review.page = review.page.saturating_add(1).min(last_page);
                                }
                                cx.notify();
                            })),
                    ),
            )
    }
}

pub(super) fn progress_title(progress: &HandoffProgress) -> &'static str {
    match progress.phase {
        HandoffPhase::Preparing => "Preparing Handoff check",
        HandoffPhase::Checking => "Checking current files for Handoff",
        HandoffPhase::Finalizing => "Finalizing Handoff check",
    }
}

pub(super) fn progress_files(progress: &HandoffProgress) -> Option<String> {
    if progress.total_files.is_none() && progress.completed_files == 0 && progress.bytes_read == 0 {
        return None;
    }
    let completed = grouped(progress.completed_files);
    Some(progress.total_files.map_or_else(
        || format!("{completed} files checked"),
        |total| format!("{completed} / {} files checked", grouped(total)),
    ))
}

pub(super) fn progress_bytes(progress: &HandoffProgress) -> String {
    progress.total_bytes.map_or_else(
        || format_bytes(progress.bytes_read),
        |total| {
            format!(
                "{} / {}",
                format_bytes(progress.bytes_read),
                format_bytes(total)
            )
        },
    )
}

pub(super) fn progress_detail(progress: &HandoffProgress) -> String {
    let Some(files) = progress_files(progress) else {
        return "Reading the approved run and current file list".into();
    };
    let bytes = progress_bytes(progress);
    format!("{files} · {bytes} read for verification")
}

fn progress_percent(progress: &HandoffProgress) -> Option<f32> {
    if progress.phase != HandoffPhase::Checking {
        return None;
    }
    if let Some(total) = progress.total_bytes.filter(|total| *total > 0) {
        return Some((progress.bytes_read.min(total) as f64 / total as f64 * 100.) as f32);
    }
    progress
        .total_files
        .filter(|total| *total > 0)
        .map(|total| (progress.completed_files.min(total) as f64 / total as f64 * 100.) as f32)
}

/// Local hash-read progress remains separate from transfer traffic and from the
/// final result that qualifies a folder. Activity and Handoff share this view.
pub(super) fn render_handoff_progress(progress: &HandoffProgress, cx: &App) -> Div {
    v_flex()
        .min_w_0()
        .gap_1()
        .child(
            h_flex()
                .min_w_0()
                .gap_2()
                .child(crate::busy::spinner(
                    "handoff-check-spinner",
                    Some(cx.theme().primary),
                ))
                .child(div().font_semibold().child(Text::new(
                    "handoff-check-phase".into(),
                    progress_title(progress).into(),
                ))),
        )
        .child(div().text_xs().child(Text::new(
            "handoff-check-counts".into(),
            progress_detail(progress).into(),
        )))
        .when_some(progress_percent(progress), |view, percent| {
            view.child(
                Progress::new("handoff-check-progress")
                    .with_size(px(5.))
                    .accessibility_label("Current local file verification progress")
                    .value(percent),
            )
        })
        .when_some(progress.current_path.as_deref(), |view, path| {
            view.child(super::presentation::current_file(path, cx))
        })
}

fn handoff_badge(label: &'static str, color: Hsla) -> Div {
    div()
        .flex_shrink_0()
        .px_2()
        .py(px(2.))
        .rounded_full()
        .border_1()
        .border_color(color.opacity(0.4))
        .bg(color.opacity(0.08))
        .text_color(color)
        .text_xs()
        .font_semibold()
        .child(label)
}

fn handoff_import_guidance(cx: &App) -> Div {
    v_flex()
        .flex_shrink_0()
        .min_w_0()
        .gap_1()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child("A collection return lists verified files for the original Retro Distro request. Save it outside the verified folder.")
        .child("For manual import, open the original archive in Retro Distro. Add the folder in Setup, then use Library → Scan source → Queue hashing.")
        .child("In Plans, review an Archive Draft and copy. Refresh Completeness in Catalogs. Keep the source files.")
}

#[cfg(test)]
mod tests {
    use super::{HandoffScope, progress_detail, progress_percent, progress_title, selected_detail};
    use retro_fetcher::application::{HandoffPhase, HandoffProgress};

    #[test]
    fn regional_handoff_reconciles_the_approved_run_with_the_full_dat() {
        let scope = HandoffScope::checked(473, 685, 492, 0).unwrap();
        assert_eq!(
            scope.detail(Some("USA")),
            "19 remaining in USA · 666 outside USA"
        );
        assert_eq!(
            selected_detail(473, 483, Some(10), 9),
            "473 of 483 selected verified · 10 failed in Activity · 9 without a selected source"
        );
        assert_eq!(
            selected_detail(473, 483, Some(0), 9),
            "473 of 483 selected verified · 9 without a selected source"
        );
    }

    #[test]
    fn saved_batch_groups_counts_and_keeps_review_separate_from_search() {
        let scope = HandoffScope::checked(1_945, 2_105, 4_050, 0).unwrap();
        assert_eq!(
            selected_detail(1_945, 1_945, Some(0), scope.remaining),
            "1,945 of 1,945 selected verified · 2,105 without a selected source"
        );
        assert_eq!(scope.detail(None), "2,105 remaining in scope");
        assert_eq!(
            super::source_gap_summary(scope.remaining, 2_099),
            "2,099 to search · 6 need review"
        );
    }

    #[test]
    fn missing_run_scope_labels_the_full_catalog_total() {
        assert_eq!(
            super::remaining_detail(None, 685),
            "685 remaining in the full catalog"
        );
    }

    #[test]
    fn exclusions_and_deliberate_skips_do_not_prevent_completion() {
        let filtered = HandoffScope::checked(1, 1, 1, 0).unwrap();
        assert_eq!(
            filtered.detail(Some("World")),
            "0 remaining in World · 1 outside World"
        );
        let skipped = HandoffScope::checked(1, 1, 2, 1).unwrap();
        assert_eq!(
            skipped.detail(None),
            "0 remaining in scope · 1 skipped by choice"
        );
        let missing = HandoffScope::checked(1, 1, 2, 0).unwrap();
        assert_eq!(missing.detail(None), "1 remaining in scope");
        assert!(HandoffScope::checked(1, 0, 2, 0).is_none());
        assert!(HandoffScope::checked(1, 1, 1, 1).is_none());
    }

    fn progress() -> HandoffProgress {
        HandoffProgress {
            phase: HandoffPhase::Checking,
            completed_files: 1,
            total_files: Some(2),
            bytes_read: 3,
            total_bytes: Some(6),
            current_path: Some("owned/second.bin".into()),
        }
    }

    #[gpui::test]
    fn current_file_layout_wraps_without_moving_copy_or_changing_clipboard_text(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::*;
        use std::path::PathBuf;

        struct CurrentFile(PathBuf);
        impl Render for CurrentFile {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let mut check = progress();
                check.current_path = Some(self.0.clone());
                super::render_handoff_progress(&check, cx)
            }
        }

        cx.update(gpui_kit::init);
        let paths = [
            "Cargo.toml",
            "docs/superpowers/specs/2026-12-02-retro-fetcher-design.md",
        ]
        .map(PathBuf::from);
        let window = cx.open_window(size(px(360.), px(240.)), |window, cx| {
            let view = cx.new(|_| CurrentFile(paths[0].clone()));
            gpui_base::Root::new(view, window, cx)
        });
        let view = window.root(cx).unwrap().read_with(cx, |root, _| {
            root.view().clone().downcast::<CurrentFile>().ok().unwrap()
        });
        let mut cx = VisualTestContext::from_window(*window, cx);
        let mut first = None;
        for (index, path) in paths.into_iter().enumerate() {
            view.update(&mut cx, |view, cx| {
                view.0 = path.clone();
                cx.notify();
            });
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
            let copy = cx
                .debug_bounds("handoff-copy-current-file")
                .expect("current file copy");
            let area = cx
                .debug_bounds("handoff-current-file")
                .expect("current file area");
            let value = cx
                .debug_bounds("handoff-current-file-value")
                .expect("current file value");
            assert!(
                value.right() <= copy.left(),
                "the filename needs its own space"
            );
            if index == 1 {
                assert!(
                    value.size.height > area.size.height / 4.0,
                    "the longer path should use more than one line"
                );
            }
            let layout = (area, copy);
            assert_eq!(*first.get_or_insert(layout), layout);
            cx.simulate_click(copy.center(), Default::default());
            cx.run_until_parked();
            let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
            assert_eq!(copied.as_deref(), path.to_str());
        }
        cx.update(|window, _| window.remove_window());
    }

    #[test]
    fn checking_reports_local_units_and_finalization_never_claims_readiness() {
        let mut value = progress();
        assert_eq!(progress_percent(&value), Some(50.));
        assert_eq!(
            progress_detail(&value),
            "1 / 2 files checked · 3 B / 6 B read for verification"
        );
        value.bytes_read = 6;
        value.completed_files = 2;
        value.phase = HandoffPhase::Finalizing;
        assert_eq!(progress_title(&value), "Finalizing Handoff check");
        assert_eq!(progress_percent(&value), None);
        assert_eq!(
            progress_detail(&value),
            "2 / 2 files checked · 6 B / 6 B read for verification"
        );
    }

    #[test]
    fn unknown_and_empty_totals_remain_indeterminate() {
        let mut value = progress();
        value.total_files = None;
        value.total_bytes = None;
        assert_eq!(progress_percent(&value), None);
        assert_eq!(
            progress_detail(&value),
            "1 files checked · 3 B read for verification"
        );
        value.completed_files = 0;
        value.bytes_read = 0;
        value.phase = HandoffPhase::Preparing;
        assert_eq!(
            progress_detail(&value),
            "Reading the approved run and current file list"
        );
        value.phase = HandoffPhase::Checking;
        value.total_files = Some(0);
        value.total_bytes = Some(0);
        assert_eq!(progress_percent(&value), None);
        value.total_files = Some(2);
        value.completed_files = 1;
        assert_eq!(
            progress_percent(&value),
            Some(50.),
            "Zero-byte files still have a real file count"
        );
    }
}
