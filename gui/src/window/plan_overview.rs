use gpui_base::StyledExt;
use gpui_kit::component::button::{Button, ButtonCustomVariant};
use gpui_kit::component::chart::BarChart;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::{
    DiscoveryDiagnostic, DiscoveryProgress, Region, Session, SourcePreferences,
};

use super::FetcherWindow;
use super::batch::estimated_bytes;
use crate::review::{CoverageFilter, ReviewCoverage, display_text};

pub(super) struct PlanOverview {
    name: Option<SharedString>,
    version: Option<SharedString>,
    regions: Vec<Region>,
    region: Option<Region>,
    coverage: ReviewCoverage,
    diagnostics: Vec<DiscoveryDiagnostic>,
    size: u128,
    unknown_sizes: usize,
    sha256_count: usize,
    size_counts: [usize; 6],
}

const SIZE_RANGES: [(&str, u64); 6] = [
    ("≤32 KiB", 32 << 10),
    (">32–128 KiB", 128 << 10),
    (">128–512 KiB", 512 << 10),
    (">512 KiB–1 MiB", 1 << 20),
    (">1–4 MiB", 4 << 20),
    (">4 MiB", u64::MAX),
];

fn region_label(region: Option<Region>) -> &'static str {
    region.map_or("All regions", Region::label)
}

pub(super) fn render_discovery(
    progress: DiscoveryProgress,
    stopping: bool,
    cx: &App,
) -> impl IntoElement {
    let rows = progress.rows();
    let label = match progress {
        DiscoveryProgress::LoadingSources => {
            if stopping {
                "Stopping after the current source check…".to_owned()
            } else {
                "Loading discovery sources…".to_owned()
            }
        }
        DiscoveryProgress::CheckingTorrentMetadata => {
            if stopping {
                "Stopping the torrent metadata check…".to_owned()
            } else {
                "Checking torrent metadata…".to_owned()
            }
        }
        DiscoveryProgress::MatchingRows { rows } => {
            if stopping {
                "Stopping discovery…".to_owned()
            } else if rows.completed == rows.total {
                "Row pass finished".to_owned()
            } else {
                "Matching catalog rows".to_owned()
            }
        }
        DiscoveryProgress::WaitingForSource { source, phase, .. } => {
            let waiting = format!("{} · {}", source.definition().name, phase.label());
            if stopping {
                format!("{waiting} · Stopping after this request…")
            } else {
                waiting
            }
        }
    };
    let value = rows.map(|rows| {
        if rows.total == 0 {
            0.
        } else {
            (rows.completed as f64 / rows.total as f64 * 100.) as f32
        }
    });
    v_flex()
        .p_2()
        .gap_2()
        .border_1()
        .border_color(cx.theme().border)
        .rounded(cx.theme().radius)
        .bg(plan_card(cx))
        .child(
            div()
                .text_sm()
                .child(Text::new("discovery-progress-label".into(), label.into())),
        )
        .when_some(rows, |view, rows| {
            view.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(Text::new(
                        "discovery-row-counts".into(),
                        format!(
                            "{} of {} rows processed · {} with candidates or retained selections · {} unchecked",
                            rows.completed, rows.total, rows.candidates, rows.unchecked,
                        ).into(),
                    )),
            )
        })
        .child(
            Progress::new("discovery-progress")
                .with_size(px(8.))
                .accessibility_label("Discovery progress")
                .loading(value.is_none())
                .value(value.unwrap_or(0.)),
        )
}

impl PlanOverview {
    pub(super) fn from_session(session: &Session, preferences: &SourcePreferences) -> Self {
        let (name, version) = session.catalog_header();
        let mut overview = Self {
            name: name.map(display_text),
            version: version.map(display_text),
            regions: session.regions().to_vec(),
            region: session.region(),
            coverage: ReviewCoverage::default(),
            diagnostics: session.discovery_diagnostics().to_vec(),
            size: 0,
            unknown_sizes: 0,
            sha256_count: 0,
            size_counts: [0; 6],
        };
        for row in session.review_rows_with_preferences(Some(preferences)) {
            overview.coverage.record(&row);
            if row.index.is_some() {
                overview.sha256_count += usize::from(row.sha256.is_some());
                if let Some(size) = row.size {
                    overview.size += u128::from(size);
                    if let Some(bucket) = SIZE_RANGES.iter().position(|(_, limit)| size <= *limit) {
                        overview.size_counts[bucket] += 1;
                    }
                } else {
                    overview.unknown_sizes += 1;
                }
            }
        }
        overview
    }

    pub(super) fn count(&self, filter: CoverageFilter) -> usize {
        self.coverage.count(filter)
    }

    pub(super) fn render_region(
        &self,
        busy: bool,
        cx: &mut Context<FetcherWindow>,
    ) -> Option<impl IntoElement> {
        if self.regions.is_empty() {
            return None;
        }
        let owner = cx.weak_entity();
        let regions = self.regions.clone();
        Some(
            h_flex()
                .gap_2()
                .child(div().text_sm().child("Region"))
                .child(
                    Button::new("plan-region")
                        .label(region_label(self.region))
                        .accessibility_label(format!("Region: {}", region_label(self.region)))
                        .small()
                        .disabled(busy)
                        .dropdown_menu(move |menu, _, _| {
                            std::iter::once(None)
                                .chain(regions.iter().copied().map(Some))
                                .fold(menu, |menu, region| {
                                    let owner = owner.clone();
                                    menu.item(PopupMenuItem::new(region_label(region)).on_click(
                                        move |_, _, cx| {
                                            let _ = owner.update(cx, |view, cx| {
                                                view.choose_region(region, cx);
                                            });
                                        },
                                    ))
                                })
                        }),
                ),
        )
    }

    pub(super) fn render(
        &self,
        filter: Option<CoverageFilter>,
        show_size_distribution: bool,
        retry_disabled: bool,
        cx: &mut Context<FetcherWindow>,
    ) -> impl IntoElement {
        let count = self.coverage.total();
        let rom_count = format!("{count} {}", if count == 1 { "ROM" } else { "ROMs" });
        let dark = cx.theme().is_dark();
        let announcement = format!(
            "{}. {rom_count}. Selected sources {}. Needs review {}. No match {}. Unchecked {}. Skipped {}. Set notes {}.",
            self.name.as_deref().unwrap_or("Plan coverage"),
            self.coverage.selected,
            self.coverage.needs_review,
            self.coverage.no_match,
            self.coverage.unchecked,
            self.coverage.skipped,
            self.coverage.warnings
        );
        let segments = [
            (
                CoverageFilter::Selected,
                self.coverage.selected,
                plan_accent(cx),
            ),
            (
                CoverageFilter::NeedsReview,
                self.coverage.needs_review,
                rgb(if dark { 0xe3ac55 } else { 0x9d6608 }).into(),
            ),
            (
                CoverageFilter::NoMatch,
                self.coverage.no_match,
                rgb(if dark { 0xd5cfc5 } else { 0x45403b }).into(),
            ),
            (
                CoverageFilter::Unchecked,
                self.coverage.unchecked,
                rgb(if dark { 0x9d9992 } else { 0x827d73 }).into(),
            ),
            (
                CoverageFilter::Skipped,
                self.coverage.skipped,
                rgb(if dark { 0x777169 } else { 0xbdb4a9 }).into(),
            ),
        ];
        let track = h_flex()
            .w_full()
            .h(px(6.))
            .rounded_full()
            .overflow_hidden()
            .bg(cx.theme().muted)
            .children(segments.iter().filter(|(_, count, _)| *count != 0).map(
                |(_, segment_count, color)| {
                    div()
                        .h_full()
                        .flex_shrink_0()
                        .w(relative(*segment_count as f32 / count as f32))
                        .bg(*color)
                },
            ));
        v_flex()
            .id("plan-coverage")
            .role(Role::Group)
            .aria_label(announcement)
            .min_w_0()
            .flex_shrink_0()
            .gap_2()
            .px_3()
            .py_2()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius)
            .bg(plan_card(cx))
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .font_semibold()
                            .child(self.name.clone().unwrap_or_else(|| "Row coverage".into())),
                    )
                    .children(self.version.iter().map(|version| {
                        div()
                            .min_w_0()
                            .max_w(px(220.))
                            .truncate()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(version.clone())
                    }))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!(
                                "{rom_count} · {} · {}/{count} with SHA-256",
                                estimated_bytes(self.size, self.unknown_sizes),
                                self.sha256_count
                            )),
                    ),
            )
            .child(track)
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .children(segments.into_iter().map(|(status, count, _)| {
                        Button::new(status.label())
                            .small()
                            .label(format!("{} {count}", status.label()))
                            .selected(filter == Some(status))
                            .toggled(filter == Some(status))
                            .disabled(count == 0 || retry_disabled)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.plan_filter =
                                    (this.plan_filter != Some(status)).then_some(status);
                                this.page = 0;
                                this.refresh_page(cx);
                            }))
                    }))
                    .children(filter.map(|_| {
                        Button::new("clear-plan-filter")
                            .small()
                            .label("Show all rows")
                            .disabled(retry_disabled)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.plan_filter = None;
                                this.page = 0;
                                this.refresh_page(cx);
                            }))
                    }))
                    .children((self.coverage.warnings > 0).then(|| {
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("Set notes {}", self.coverage.warnings))
                    })),
            )
            .child(
                h_flex().child(
                    Button::new("plan-size-distribution")
                        .small()
                        .label(if show_size_distribution {
                            "Hide ROM sizes"
                        } else {
                            "Show ROM sizes"
                        })
                        .aria_expanded(show_size_distribution)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_size_distribution = !this.show_size_distribution;
                            cx.notify();
                        })),
                ),
            )
            .when(show_size_distribution, |overview| {
                let data = SIZE_RANGES
                    .into_iter()
                    .zip(self.size_counts)
                    .map(|((label, _), count)| (label, count));
                let labels = data
                    .clone()
                    .map(|(range, count)| format!("{range}, {count}"))
                    .collect::<Vec<_>>()
                    .join(". ");
                let accent = plan_accent(cx);
                overview.child(
                    v_flex()
                        .gap_1()
                        .when(count > self.unknown_sizes, |chart| {
                            chart
                                .child(div().text_sm().child("Expected ROM sizes"))
                                .child(
                                    div()
                                        .id("rom-size-histogram")
                                        .role(Role::Group)
                                        .aria_label(format!(
                                            "ROM counts by expected size. {labels}"
                                        ))
                                        .h(px(110.))
                                        .child(
                                            BarChart::new(data)
                                                .band(|(range, _)| *range)
                                                .value(|(_, count)| *count as f64)
                                                .name("ROM count")
                                                .label(|(_, count)| count.to_string())
                                                .fill(move |_, _, _, _| accent)
                                                .appear(false),
                                        ),
                                )
                        })
                        .when(self.unknown_sizes > 0, |chart| {
                            let message = if self.unknown_sizes == 1 {
                                "1 ROM size unavailable".to_owned()
                            } else {
                                format!("{} ROM sizes unavailable", self.unknown_sizes)
                            };
                            chart.child(Text::new("rom-size-unavailable".into(), message.into()))
                        })
                        .when(count == 0, |chart| chart.child("No ROM sizes to show")),
                )
            })
            .when(!self.diagnostics.is_empty(), |overview| {
                overview.child(
                    h_flex()
                        .gap_2()
                        .child(
                            v_flex()
                                .id("plan-discovery-diagnostics")
                                .role(Role::Group)
                                .aria_label("Last discovery source issues")
                                .flex_1()
                                .min_w_0()
                                .max_h(px(64.))
                                .overflow_y_scroll()
                                .text_xs()
                                .child("Unchecked rows still need source checks.")
                                .children(self.diagnostics.iter().map(|diagnostic| {
                                    let message = format!(
                                        "{} · {}",
                                        diagnostic.source.definition().name,
                                        diagnostic.problem.label(),
                                    );
                                    Text::new(message.clone().into(), message.into())
                                })),
                        )
                        .child(
                            Button::new("retry-plan-discovery")
                                .label("Retry discovery")
                                .small()
                                .disabled(retry_disabled)
                                .on_click(cx.listener(|this, _, _, cx| this.retry_discovery(cx))),
                        ),
                )
            })
    }
}

pub(super) fn plan_background(cx: &App) -> Hsla {
    if cx.theme().is_dark() {
        cx.theme().background
    } else {
        rgb(0xf4f3ef).into()
    }
}

pub(super) fn plan_card(cx: &App) -> Hsla {
    if cx.theme().is_dark() {
        cx.theme().secondary
    } else {
        rgb(0xfdfdfb).into()
    }
}

pub(super) fn plan_accent(cx: &App) -> Hsla {
    rgb(if cx.theme().is_dark() {
        0xff9185
    } else {
        0xb92422
    })
    .into()
}

pub(super) fn plan_action(cx: &App) -> ButtonCustomVariant {
    let accent = plan_accent(cx);
    ButtonCustomVariant::new(cx)
        .color(accent)
        .foreground(if cx.theme().is_dark() {
            cx.theme().foreground
        } else {
            rgb(0x861614).into()
        })
        .hover(accent.opacity(0.26))
        .active(accent.opacity(0.32))
}
