use gpui_base::{InteractiveElementExt as _, Scrollbar, ScrollbarMode, StyledExt};
use gpui_kit::component::button::Button;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::TorrentBatchReview;

use super::FetcherWindow;
use super::batch::{estimated_bytes, workspace_breakdown};
use super::plan_overview::plan_card;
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
    window: &mut Window,
    cx: &mut Context<FetcherWindow>,
) {
    if view.torrent_review_page.is_none() {
        set_page(view, Some(TorrentReviewPage::first()), cx);
    }
    view.torrent_review_anchor.scroll_to(window, cx);
    cx.on_next_frame(window, |_, _, cx| cx.notify());
}

pub(super) fn render_summary(
    review: &TorrentBatchReview<'_>,
    page: Option<TorrentReviewPage>,
    cx: &mut Context<FetcherWindow>,
) -> impl IntoElement {
    let targets = review.targets.len();
    let companions = review.companions.len();
    let target_label = if targets == 1 { "target" } else { "targets" };
    let companion_label = if companions == 1 { "file" } else { "files" };
    let counts = format!(
        "MiNERVA · {targets} DAT {target_label} ready · {companions} companion-only {companion_label}"
    );
    let transfer = estimate_label("Transfer staging estimate", review.transfer_bytes);
    let output = estimate_label("Verified output estimate", review.output_bytes);
    v_flex()
        .id("minerva-batch-review")
        .role(Role::Group)
        .aria_label("MiNERVA batch")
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
                .gap_2()
                .child(div().flex_1().min_w_0().font_semibold().child(Text::new(
                    "minerva-batch-counts".into(),
                    counts.into(),
                )))
                .child(
                    Button::new("toggle-torrent-review")
                        .small()
                        .label(if page.is_some() {
                            "Hide torrent files"
                        } else {
                            "Review torrent files"
                        })
                        .aria_expanded(page.is_some())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let page = this.torrent_review_page.is_none().then(TorrentReviewPage::first);
                            set_page(this, page, cx);
                        })),
                ),
        )
        .child(
            h_flex()
                .gap_3()
                .flex_wrap()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(Text::new("minerva-transfer-estimate".into(), transfer.into()))
                .child(Text::new("minerva-output-estimate".into(), output.into())),
        )
        .when_some(review.transfer_bytes.zip(review.output_bytes), |card, (transfer, output)| {
            card.child(workspace_breakdown((transfer, 0), (output, 0), cx))
        })
        .when(!review.companions.is_empty(), |card| {
            card.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(Text::new(
                        "minerva-companion-use".into(),
                        "Companion files contribute boundary bytes to transfer staging. Only verified DAT files enter the handoff."
                            .into(),
                    )),
            )
        })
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
        format!(
            "{} · Files {}–{end} of {}",
            group.label(),
            start + 1,
            files.len()
        )
    };
    v_flex()
        .h(px(310.))
        .flex_shrink_0()
        .min_w_0()
        .px_3()
        .py_2()
        .gap_2()
        .border_1()
        .border_color(cx.theme().border)
        .rounded(cx.theme().radius)
        .bg(plan_card(cx))
        .child(
            h_flex()
                .flex_shrink_0()
                .gap_2()
                .flex_wrap()
                .when(!review.companions.is_empty(), |bar| {
                    bar.children([FileGroup::Targets, FileGroup::Companions].into_iter().map(
                        |kind| {
                            Button::new(kind.label())
                                .small()
                                .label(kind.label())
                                .selected(group == kind)
                                .toggled(group == kind)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    set_page(
                                        this,
                                        Some(TorrentReviewPage {
                                            group: kind,
                                            index: 0,
                                        }),
                                        cx,
                                    );
                                }))
                        },
                    ))
                })
                .child(
                    div()
                        .flex_1()
                        .text_sm()
                        .child(Text::new("torrent-review-range".into(), range.into())),
                )
                .when(last > 0, |bar| {
                    bar.child(
                        Button::new("previous-torrent-files")
                            .small()
                            .label("Previous files")
                            .disabled(index == 0)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                set_page(
                                    this,
                                    Some(TorrentReviewPage {
                                        group,
                                        index: index.saturating_sub(1),
                                    }),
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new("next-torrent-files")
                            .small()
                            .label("Next files")
                            .disabled(index == last)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                set_page(
                                    this,
                                    Some(TorrentReviewPage {
                                        group,
                                        index: index + 1,
                                    }),
                                    cx,
                                );
                            })),
                    )
                }),
        )
        .child(
            v_flex()
                .relative()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .child(
                    v_flex()
                        .id((group.label(), index))
                        .role(Role::Group)
                        .aria_label(group.label())
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(scroll)
                        .lock_scroll_axis()
                        .pr_4()
                        .text_sm()
                        .child(
                            file_columns("File", "Kind", "File size", "Torrent", "Index")
                                .text_xs()
                                .font_semibold()
                                .bg(cx.theme().muted),
                        )
                        .children(files[start..end].iter().enumerate().map(|(row, file)| {
                            let hash = file.info_hash.clone();
                            let label = if hash.len() > 12 {
                                format!("{}…", hash.chars().take(12).collect::<String>())
                            } else {
                                hash.clone()
                            };
                            file_columns(
                                Text::new(
                                    ("torrent-review-path", row).into(),
                                    display_text(&file.path),
                                ),
                                group.member_label(),
                                estimated_bytes(file.size as u128, 0),
                                h_flex()
                                    .flex_wrap()
                                    .gap_1()
                                    .child(
                                        div()
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .child(label),
                                    )
                                    .child(
                                        Button::new(("copy-torrent-hash", row))
                                            .small()
                                            .label("Copy hash")
                                            .on_click(move |_, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    hash.clone(),
                                                ));
                                            }),
                                    ),
                                file.index.to_string(),
                            )
                            .border_b_1()
                            .border_color(cx.theme().border)
                        })),
                )
                .child(Scrollbar::vertical(scroll).mode(ScrollbarMode::Always)),
        )
}

fn set_page(
    window: &mut FetcherWindow,
    page: Option<TorrentReviewPage>,
    cx: &mut Context<FetcherWindow>,
) {
    window.torrent_review_page = page;
    window.torrent_files_scroll.set_offset(Point::default());
    cx.notify();
}

fn file_columns(
    file: impl IntoElement,
    kind: impl IntoElement,
    size: impl IntoElement,
    torrent: impl IntoElement,
    index: impl IntoElement,
) -> Div {
    h_flex()
        .items_start()
        .min_w_0()
        .gap_2()
        .px_2()
        .py_2()
        .child(div().min_w_0().flex_1().whitespace_normal().child(file))
        .child(div().w(px(92.)).flex_shrink_0().child(kind))
        .child(div().w(px(72.)).flex_shrink_0().child(size))
        .child(div().w(px(136.)).flex_shrink_0().child(torrent))
        .child(div().w(px(45.)).flex_shrink_0().child(index))
}
