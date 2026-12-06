use gpui_base::{InteractiveElementExt as _, Scrollbar, ScrollbarMode, StyledExt};
use gpui_kit::component::button::Button;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::TorrentBatchReview;

use super::FetcherWindow;
use super::batch::estimated_bytes;
use super::document::full_text_tooltip;
use super::plan_flow::PlanStage;
use crate::review::display_text;

const FILES_PER_PAGE: usize = 12;

#[derive(Clone, Copy, PartialEq, Eq)]
enum FileGroup {
    Targets,
    Companions,
}

impl FileGroup {
    fn label(self) -> &'static str {
        match self {
            Self::Targets => "DAT targets",
            Self::Companions => "Companion-only files",
        }
    }

    fn member_label(self) -> &'static str {
        match self {
            Self::Targets => "DAT target",
            Self::Companions => "Companion only",
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct TorrentReviewPage {
    group: FileGroup,
    index: usize,
}

impl TorrentReviewPage {
    fn first() -> Self {
        Self {
            group: FileGroup::Targets,
            index: 0,
        }
    }
}

pub(super) fn reveal_files(
    view: &mut FetcherWindow,
    _window: &mut Window,
    cx: &mut Context<FetcherWindow>,
) {
    view.plan_stage = PlanStage::Review;
    view.show_size_distribution = false;
    if view.torrent_review_page.is_none() {
        set_page(view, TorrentReviewPage::first(), cx);
    } else {
        cx.notify();
    }
}

pub(super) fn render_summary(review: &TorrentBatchReview<'_>, cx: &App) -> impl IntoElement {
    v_flex()
        .flex_shrink_0()
        .min_w_0()
        .gap_1()
        .p_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .text_xs()
        .child(div().font_semibold().child(format!(
            "{} DAT targets · {} companions",
            review.targets.len(),
            review.companions.len()
        )))
        .child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child(estimate_label("Transfer estimate", review.transfer_bytes)),
        )
        .child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child(estimate_label("Verified output", review.output_bytes)),
        )
}

fn estimate_label(label: &str, bytes: Option<u128>) -> String {
    match bytes {
        Some(bytes) => format!("{label} · {}", estimated_bytes(bytes, 0)),
        None => format!("{label} unavailable"),
    }
}

pub(super) fn render_files(
    review: &TorrentBatchReview<'_>,
    page: TorrentReviewPage,
    scroll: &ScrollHandle,
    cx: &mut Context<FetcherWindow>,
) -> impl IntoElement {
    let group = if review.companions.is_empty() {
        FileGroup::Targets
    } else {
        page.group
    };
    let files = match group {
        FileGroup::Targets => review.targets,
        FileGroup::Companions => review.companions,
    };
    let last = files.len().saturating_sub(1) / FILES_PER_PAGE;
    let index = page.index.min(last);
    let start = index * FILES_PER_PAGE;
    let end = (start + FILES_PER_PAGE).min(files.len());
    let range = if files.is_empty() {
        format!("No {}", group.label().to_lowercase())
    } else {
        format!("Files {}–{end} of {}", start + 1, files.len())
    };
    v_flex().flex_1().min_h_0().min_w_0()
        .child(h_flex().flex_shrink_0().gap_1().p_2().flex_wrap()
            .children([FileGroup::Targets, FileGroup::Companions].into_iter().map(|kind| {
                Button::new(kind.label()).small()
                    .label(match kind { FileGroup::Targets => "DAT targets", FileGroup::Companions => "Companions" })
                    .accessibility_label(kind.label())
                    .selected(group == kind).toggled(group == kind)
                    .disabled(kind == FileGroup::Companions && review.companions.is_empty())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        set_page(this, TorrentReviewPage { group: kind, index: 0 }, cx);
                    }))
            })))
        .child(v_flex().relative().flex_1().min_h_0().min_w_0()
            .child(v_flex().id((group.label(), index)).role(Role::Group)
                .aria_label(group.label()).w_full().flex_1().min_h_0()
                .overflow_y_scroll().track_scroll(scroll).lock_scroll_axis().pr_3().text_sm()
                .children(files[start..end].iter().enumerate().map(|(row, file)| {
                    let hash = file.info_hash.clone();
                    let path = file.path.clone();
                    let short_hash = hash.chars().take(12).collect::<String>();
                    v_flex().flex_shrink_0().min_w_0().gap_2().p_2()
                        .border_b_1().border_color(cx.theme().border)
                        .child(div().id(("torrent-review-path", row)).line_clamp(3)
                            .font_family(cx.theme().mono_font_family.clone()).text_xs()
                            .tooltip(full_text_tooltip(display_text(&file.path)))
                            .child(display_text(&file.path)))
                        .child(div().text_xs().text_color(cx.theme().muted_foreground)
                            .child(format!("{} · {} · index {}", group.member_label(),
                                estimated_bytes(u128::from(file.size), 0), file.index)))
                        .child(h_flex().gap_1().flex_wrap()
                            .child(div().text_xs().child(format!("{short_hash}…")))
                            .child(Button::new(("copy-torrent-hash", row)).small().label("Copy hash")
                                .accessibility_label(format!("Copy full torrent hash for {}", display_text(&file.path)))
                                .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(hash.clone()))))
                            .child(Button::new(("copy-torrent-path", row)).small().label("Copy path")
                                .accessibility_label(format!("Copy full torrent path {}", display_text(&file.path)))
                                .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(path.clone())))))
                })))
            .child(Scrollbar::vertical(scroll).mode(ScrollbarMode::Always)))
        .child(v_flex().flex_shrink_0().gap_1().p_2().border_t_1().border_color(cx.theme().border)
            .child(div().text_xs().child(range))
            .when(last > 0, |bar| bar.child(h_flex().gap_2()
                .child(Button::new("previous-torrent-files").small().label("Previous")
                    .accessibility_label("Previous torrent files").disabled(index == 0)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        set_page(this, TorrentReviewPage { group, index: index.saturating_sub(1) }, cx);
                    })))
                .child(Button::new("next-torrent-files").small().label("Next")
                    .accessibility_label("Next torrent files").disabled(index == last)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        set_page(this, TorrentReviewPage { group, index: index + 1 }, cx);
                    })))))
            .when(group == FileGroup::Companions, |bar| bar.child(
                div().text_xs().text_color(cx.theme().muted_foreground)
                    .child("Companions supply boundary bytes. Only verified DAT targets are published."))))
}

fn set_page(window: &mut FetcherWindow, page: TorrentReviewPage, cx: &mut Context<FetcherWindow>) {
    window.torrent_review_page = Some(page);
    window.show_size_distribution = false;
    window.torrent_files_scroll.set_offset(Point::default());
    cx.notify();
}
