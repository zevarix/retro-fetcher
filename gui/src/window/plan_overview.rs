use gpui_base::StyledExt;
use gpui_kit::component::button::{Button, ButtonCustomVariant};
use gpui_kit::component::chart::BarChart;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::{
    DiscoveryDiagnostic, DiscoveryProgress, Region, Session, SourcePreferences, SourceReadiness,
};

use super::FetcherWindow;
use super::batch::{count_label, estimated_bytes};
use crate::review::{CoverageFilter, ReviewCoverage, display_text};

pub(super) struct PlanOverview {
    name: Option<SharedString>,
    version: Option<SharedString>,
    regions: Vec<Region>,
    region: Option<Region>,
    coverage: ReviewCoverage,
    readiness: SourceReadiness,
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
            crate::busy::progress(
                "discovery-progress",
                "Discovery progress",
                value,
                px(8.),
                None,
                cx,
            ),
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
            readiness: session.source_readiness(preferences),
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

    pub(super) fn has_remaining_discovery(&self) -> bool {
        self.readiness.remaining_discovery() > 0
    }

    pub(super) fn has_deferred_search(&self) -> bool {
        self.readiness.deferred > 0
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
        info_focus: &FocusHandle,
        retry_disabled: bool,
        cx: &mut Context<FetcherWindow>,
    ) -> impl IntoElement {
        let count = self.coverage.total();
        let dark = cx.theme().is_dark();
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
                CoverageFilter::Deferred,
                self.coverage.deferred,
                rgb(if dark { 0xc4ac74 } else { 0x92732e }).into(),
            ),
            (
                CoverageFilter::Skipped,
                self.coverage.skipped,
                rgb(if dark { 0x777169 } else { 0xbdb4a9 }).into(),
            ),
        ];
        let announcement = format!(
            "{}. {}. Selected sources {}. Needs review {}. No match {}. Unchecked {}. Search deferred {}. Skipped {}.",
            self.name.as_deref().unwrap_or("Plan coverage"),
            count_label(count, "ROM", "ROMs"),
            self.coverage.selected,
            self.coverage.needs_review,
            self.coverage.no_match,
            self.coverage.unchecked,
            self.coverage.deferred,
            self.coverage.skipped,
        );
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
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .font_semibold()
                            .child(self.name.clone().unwrap_or_else(|| "Row coverage".into())),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(count_label(count, "ROM", "ROMs")),
                    )
                    .child(
                        Button::new("plan-size-distribution")
                            .small()
                            .label("Catalog info")
                            .selected(show_size_distribution)
                            .aria_expanded(show_size_distribution)
                            .track_focus(info_focus)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.show_size_distribution = !show_size_distribution;
                                this.show_rom_details = false;
                                this.select_plan_review_tab(super::plan_flow::PlanReviewTab::RomReview, window, cx);
                            })),
                    ),
            )
            .child(
                h_flex()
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
                    )),
            )
            .child(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .child(div().text_xs().font_semibold().child("State:"))
                    .child(
                        Button::new("clear-plan-filter")
                            .small()
                            .label("All states")
                            .accessibility_label("Show all plan states")
                            .selected(filter.is_none())
                            .toggled(filter.is_none())
                            .disabled(retry_disabled)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_plan_filter(None, cx);
                            })),
                    )
                    .children(segments.into_iter().map(|(status, count, _)| {
                        Button::new(status.label())
                            .small()
                            .label(format!("{} {count}", status.label()))
                            .selected(filter == Some(status))
                            .toggled(filter == Some(status))
                            .disabled(count == 0 || retry_disabled)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let filter = (this.plan_filter != Some(status)).then_some(status);
                                this.set_plan_filter(filter, cx);
                            }))
                    })),
            )
            .when(self.coverage.unchecked > 0 || self.coverage.deferred > 0, |view| {
                view.child(div().text_xs().text_color(cx.theme().muted_foreground).child(
                    if self.coverage.deferred > 0 {
                        "Search deferred rows still need a completed check. Continue search keeps current selections and checks the remaining rows."
                    } else {
                        "Unchecked rows have no recorded search result. They may still have available sources."
                    },
                ))
            })
            .when_some(self.diagnostics.first(), |view, diagnostic| {
                view.child(h_flex().gap_2().flex_wrap()
                    .child(div().flex_1().min_w_0().text_xs().child(format!(
                        "{}: {}. See Catalog info for source details.",
                        diagnostic.source.definition().name, diagnostic.problem.label(),
                    )))
                    .child(Button::new("continue-source-checks").small()
                        .label("Retry remaining checks").disabled(retry_disabled || !self.has_remaining_discovery())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.find_remaining_sources(this.catalog_document.active_id(), cx);
                        }))))
            })
    }

    /// Optional catalog evidence shares the inspector's bounded scroll area.
    pub(super) fn render_metadata(
        &self,
        retry_disabled: bool,
        cx: &mut Context<FetcherWindow>,
    ) -> impl IntoElement {
        let count = self.coverage.total();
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
        v_flex()
            .gap_3()
            .p_3()
            .text_sm()
            .child(div().font_semibold().child("Catalog information"))
            .child(
                div().child(
                    self.name
                        .clone()
                        .unwrap_or_else(|| "Unnamed catalog".into()),
                ),
            )
            .when_some(self.version.clone(), |view, version| {
                view.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("Version {version}")),
                )
            })
            .child(div().child(format!(
                "{} · {}",
                count_label(count, "ROM", "ROMs"),
                region_label(self.region)
            )))
            .child(div().child(format!(
                "Catalog ROM sizes · {}",
                estimated_bytes(self.size, self.unknown_sizes)
            )))
            .child(div().child(format!(
                "SHA-256 expectations: {}/{}",
                self.sha256_count,
                count_label(count, "ROM", "ROMs"),
            )))
            .when(self.coverage.warnings > 0, |view| {
                view.child(div().child(format!(
                    "{} set notes appear alongside the ROM rows.",
                    self.coverage.warnings
                )))
            })
            .when(count > self.unknown_sizes, |view| {
                view.child(div().font_semibold().child("Expected ROM sizes"))
                    .child(
                        div()
                            .id("rom-size-histogram")
                            .role(Role::Group)
                            .aria_label(format!("ROM counts by expected size. {labels}"))
                            .h(px(130.))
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
            .when(self.unknown_sizes > 0, |view| {
                view.child(div().child(format!("{} ROM sizes unavailable", self.unknown_sizes)))
            })
            .when(!self.diagnostics.is_empty(), |view| {
                view.child(div().font_semibold().child("Discovery source issues"))
                    .child(div().child("Unchecked rows still need source checks."))
                    .children(self.diagnostics.iter().map(|diagnostic| {
                        div().text_xs().child(format!(
                            "{} · {}",
                            diagnostic.source.definition().name,
                            diagnostic.problem.label()
                        ))
                    }))
                    .child(
                        Button::new("retry-plan-discovery")
                            .label(if self.has_remaining_discovery() {
                                "Retry remaining checks"
                            } else {
                                "Retry discovery"
                            })
                            .small()
                            .disabled(retry_disabled)
                            .on_click(cx.listener(|this, _, _, cx| this.retry_discovery(cx))),
                    )
            })
    }
}

pub(super) fn readiness_summary(readiness: SourceReadiness) -> String {
    format!(
        "{} ready · {} source checks · {} unchecked · {} deferred · {} no match · {} need review · {} skipped",
        readiness.ready,
        readiness.source_review,
        readiness.unchecked,
        readiness.deferred,
        readiness.no_match,
        readiness.needs_review,
        readiness.skipped,
    )
}

pub(super) fn plan_background(cx: &App) -> Hsla {
    cx.theme().background
}

pub(super) fn plan_card(cx: &App) -> Hsla {
    cx.theme().popover
}

pub(super) fn plan_accent(cx: &App) -> Hsla {
    cx.theme().primary
}

pub(super) fn plan_action(cx: &App) -> ButtonCustomVariant {
    let accent = plan_accent(cx);
    ButtonCustomVariant::new(cx)
        .color(accent)
        .foreground(cx.theme().link)
        .hover(accent.opacity(0.26))
        .active(accent.opacity(0.32))
}
