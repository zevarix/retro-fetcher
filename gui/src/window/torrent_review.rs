use gpui_base::StyledExt;
use gpui_kit::component::button::Button;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::TorrentBatchReview;

use super::FetcherWindow;
use super::batch::estimated_bytes;
use super::plan_overview::plan_card;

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
    let transfer = estimate_label("Transfer estimate", review.transfer_bytes);
    let output = estimate_label("Verified output estimate", review.output_bytes);
    let initial_group = if review.companions.is_empty() {
        FileGroup::Targets
    } else {
        FileGroup::Companions
    };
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
                            this.torrent_review_page = this.torrent_review_page.is_none().then_some(
                                TorrentReviewPage {
                                    group: initial_group,
                                    index: 0,
                                },
                            );
                            cx.notify();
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
        .when(!review.companions.is_empty(), |card| {
            card.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(Text::new(
                        "minerva-companion-use".into(),
                        "Companion bytes stay in transfer staging. Handoff includes only verified DAT files."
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
    let range = format!("Files {}–{end} of {}", start + 1, files.len());
    v_flex()
        .size_full()
        .min_h_0()
        .min_w_0()
        .px_3()
        .py_2()
        .gap_2()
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
                                    this.torrent_review_page = Some(TorrentReviewPage {
                                        group: kind,
                                        index: 0,
                                    });
                                    cx.notify();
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
                                this.torrent_review_page = Some(TorrentReviewPage {
                                    group,
                                    index: index.saturating_sub(1),
                                });
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("next-torrent-files")
                            .small()
                            .label("Next files")
                            .disabled(index == last)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.torrent_review_page = Some(TorrentReviewPage {
                                    group,
                                    index: index + 1,
                                });
                                cx.notify();
                            })),
                    )
                }),
        )
        .child(
            v_flex()
                .id((group.label(), index))
                .role(Role::Group)
                .aria_label(group.label())
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .min_w_0()
                .text_sm()
                .children(files[start..end].iter().enumerate().map(|(row, file)| {
                    v_flex()
                        .min_w_0()
                        .px_1()
                        .py_1()
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .whitespace_normal()
                        .child(Text::new(
                            ("torrent-review-path", row).into(),
                            file.path.clone().into(),
                        ))
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(Text::new(
                                    ("torrent-review-identity", row).into(),
                                    format!(
                                        "{} · Torrent {} · Index {}",
                                        group.member_label(),
                                        file.info_hash,
                                        file.index
                                    )
                                    .into(),
                                )),
                        )
                })),
        )
}
