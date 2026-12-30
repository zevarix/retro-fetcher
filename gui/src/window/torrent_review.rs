use gpui_base::{InteractiveElementExt as _, Scrollbar, ScrollbarMode, StyledExt};
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::TorrentBatchReview;

use super::FetcherWindow;
use super::batch::estimated_bytes;
use super::document::full_text_tooltip;
use super::plan_flow::PlanReviewTab;
use super::presentation::selected_filter;
use crate::review::display_text;

const FILES_PER_PAGE: usize = 12;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum FileGroup {
    #[default]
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

pub(super) struct FileGroupFocus {
    targets: FocusHandle,
    companions: FocusHandle,
}

impl FileGroupFocus {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            targets: cx.focus_handle(),
            companions: cx.focus_handle(),
        }
    }

    pub(super) fn for_page(&self, page: TorrentReviewPage) -> &FocusHandle {
        self.for_group(page.group)
    }

    fn for_group(&self, group: FileGroup) -> &FocusHandle {
        match group {
            FileGroup::Targets => &self.targets,
            FileGroup::Companions => &self.companions,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct TorrentReviewPage {
    group: FileGroup,
    index: usize,
}

impl TorrentReviewPage {
    fn validated(self, review: &TorrentBatchReview<'_>) -> Self {
        if self.group == FileGroup::Companions && review.companions.is_empty() {
            return Self::default();
        }
        let count = match self.group {
            FileGroup::Targets => review.targets.len(),
            FileGroup::Companions => review.companions.len(),
        };
        Self {
            index: self.index.min(count.saturating_sub(1) / FILES_PER_PAGE),
            ..self
        }
    }
}

impl FetcherWindow {
    pub(super) fn revalidate_torrent_page(&mut self) {
        // The worker owning this session also owns its current file evidence.
        // Revalidate once the worker returns it.
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let page = session.torrent_batch_review().and_then(|review| {
            self.torrent_review_page
                .or_else(|| {
                    (self.plan_review_tab == PlanReviewTab::TorrentFiles)
                        .then(TorrentReviewPage::default)
                })
                .map(|page| page.validated(&review))
        });
        if self.torrent_review_page != page {
            self.torrent_review_page = page;
            self.torrent_files_scroll.set_offset(Point::default());
            self.plan_focus.anchors[1] = None;
        }
    }
}

pub(super) fn reveal_files(
    view: &mut FetcherWindow,
    window: &mut Window,
    cx: &mut Context<FetcherWindow>,
) {
    view.select_plan_review_tab(PlanReviewTab::TorrentFiles, window, cx);
    view.request_plan_panel_focus(window, cx);
}

pub(super) fn render_summary(review: &TorrentBatchReview<'_>, cx: &App) -> impl IntoElement {
    h_flex()
        .flex_wrap()
        .flex_shrink_0()
        .min_w_0()
        .gap_3()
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
                .child(estimate_label(
                    "Expected output after verification",
                    review.output_bytes,
                )),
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
    group_focus: &FileGroupFocus,
    cx: &mut Context<FetcherWindow>,
) -> impl IntoElement {
    let TorrentReviewPage { group, index } = page.validated(review);
    let files = match group {
        FileGroup::Targets => review.targets,
        FileGroup::Companions => review.companions,
    };
    let last = files.len().saturating_sub(1) / FILES_PER_PAGE;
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
                selected_filter(kind.label(), group == kind).small()
                    .track_focus(group_focus.for_group(kind))
                    .debug_selector(move || match kind { FileGroup::Targets => "plan-target-files".into(), FileGroup::Companions => "plan-companion-files".into() })
                    .label(match kind { FileGroup::Targets => "DAT targets", FileGroup::Companions => "Companions" })
                    .accessibility_label(kind.label())
                    .disabled(kind == FileGroup::Companions && review.companions.is_empty())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        set_page(this, TorrentReviewPage { group: kind, index: 0 }, cx);
                    }))
            })))
        .when(group == FileGroup::Companions, |panel| panel.child(
            div().px_2().pb_1().text_xs().text_color(cx.theme().muted_foreground)
                .child("These files supply extra bytes for shared pieces. Only verified DAT targets go to the output folder.")))
        .child(v_flex().relative().flex_1().min_h_0().min_w_0()
            .child(v_flex().id((group.label(), index)).role(Role::Group)
                .aria_label(group.label()).w_full().flex_1().min_h_0()
                .overflow_y_scroll().track_scroll(scroll).lock_scroll_axis().pr_3().text_sm()
                .children(files[start..end].iter().enumerate().map(|(row, file)| {
                    let hash = file.info_hash.clone();
                    let path = file.path.clone();
                    let short_hash = hash.chars().take(12).collect::<String>();
                    h_flex().id(SharedString::from(format!("{}-{}", file.info_hash, file.index)))
                        .flex_shrink_0().min_w_0().gap_2().px_2().py_1()
                        .border_b_1().border_color(cx.theme().border)
                        .child(v_flex().flex_1().min_w_0()
                            .child(div().id(("torrent-review-path", row)).line_clamp(3)
                                .font_family(cx.theme().mono_font_family.clone()).text_xs()
                                .tooltip(full_text_tooltip(display_text(&file.path)))
                                .child(display_text(&file.path)))
                            .child(div().text_xs().text_color(cx.theme().muted_foreground)
                                .child(format!("{} · {} · torrent index {} · {short_hash}…", group.member_label(),
                                    estimated_bytes(u128::from(file.size), 0), file.index))))
                        .child(Button::new(("copy-torrent-hash", row)).small().label("Copy info hash")
                            .when(row == 0, |button| button.debug_selector(|| "plan-copy-first-hash".into()))
                            .accessibility_label(format!("Copy full torrent hash for {}", display_text(&file.path)))
                            .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(hash.clone()))))
                        .child(Button::new(("copy-torrent-path", row)).small().label("Copy path")
                            .when(row == 0, |button| button.debug_selector(|| "plan-copy-first-path".into()))
                            .accessibility_label(format!("Copy full torrent path {}", display_text(&file.path)))
                            .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(path.clone()))))
                })))
            .child(Scrollbar::vertical(scroll).mode(ScrollbarMode::Always)))
        .child(v_flex().flex_shrink_0().gap_1().p_2().border_t_1().border_color(cx.theme().border)
            .child(h_flex().gap_2()
                .child(div().text_xs().flex_1().child(range))
                .when(last > 0, |bar| bar
                .child(Button::new("previous-torrent-files").small().label("Previous")
                    .accessibility_label("Previous torrent files").disabled(index == 0)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        set_page(this, TorrentReviewPage { group, index: index.saturating_sub(1) }, cx);
                    })))
                .child(Button::new("next-torrent-files").small().debug_selector(|| "plan-next-torrent-files".into()).label("Next")
                    .accessibility_label("Next torrent files").disabled(index == last)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        set_page(this, TorrentReviewPage { group, index: index + 1 }, cx);
                    })))))
        )
}

fn set_page(window: &mut FetcherWindow, page: TorrentReviewPage, cx: &mut Context<FetcherWindow>) {
    if window.torrent_review_page == Some(page) {
        return;
    }
    window.torrent_review_page = Some(page);
    window.plan_focus.anchors[1] = None;
    window.torrent_files_scroll.set_offset(Point::default());
    cx.notify();
}
