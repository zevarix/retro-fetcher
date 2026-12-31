//! Bounded native Plan review and download setup.
//!
//! This module owns presentation only. CatalogDocument and BatchApproval remain
//! the authorities for editable and frozen scope respectively.

use std::sync::atomic::Ordering;

use gpui_base::{ElementExt as _, InteractiveElementExt as _, Scrollbar, ScrollbarMode, StyledExt};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::table::DataTable;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::{CatalogId, Session, SourceReview};
use retro_fetcher::sources::SourceId;

use super::batch::{
    ReviewExport, count_label, estimated_bytes, transfer_estimate, workspace_breakdown,
};
use super::document::full_text_tooltip;
use super::plan_overview::{self, plan_background, plan_card};
use super::presentation::grouped;
use super::{
    FetcherWindow, InputKind, Section, Work, has_more_below, input_path, sharing, torrent_review,
};
use crate::batch_workflow::BatchReview;
use crate::review::{PAGE_SIZE, ReviewEntry, display_text};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum PlanStage {
    #[default]
    Review,
    Download,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum PlanReviewTab {
    #[default]
    RomReview,
    TorrentFiles,
}

impl PlanReviewTab {
    fn index(self) -> usize {
        match self {
            Self::RomReview => 0,
            Self::TorrentFiles => 1,
        }
    }
}

/// Each panel remembers its last control. Remounts and changed evidence can
/// invalidate a control, so restoration checks its current panel ancestry.
pub(super) struct PlanPanelFocus {
    roots: [FocusHandle; 2],
    pub(super) anchors: [Option<WeakFocusHandle>; 2],
    rom_action: FocusHandle,
    pub(super) file_groups: torrent_review::FileGroupFocus,
    pending: Option<PanelFocusRequest>,
    pub(super) catalog_info: FocusHandle,
    _subscriptions: [Subscription; 2],
}

struct PanelFocusRequest {
    catalog: Option<CatalogId>,
    tab: PlanReviewTab,
    origin: Option<FocusHandle>,
}

impl PlanPanelFocus {
    pub(super) fn new(window: &mut Window, cx: &mut Context<FetcherWindow>) -> Self {
        let roots = [cx.focus_handle(), cx.focus_handle()];
        let subscriptions = [0, 1].map(|index| {
            cx.on_focus_out(&roots[index], window, move |this, event, _, _| {
                this.plan_focus.anchors[index] = Some(event.blurred);
            })
        });
        Self {
            roots,
            anchors: Default::default(),
            rom_action: cx.focus_handle(),
            file_groups: torrent_review::FileGroupFocus::new(cx),
            pending: None,
            catalog_info: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct BatchSharingPage {
    torrent: usize,
    page: usize,
}

const SHARING_PAGE_SIZE: usize = 12;

impl FetcherWindow {
    pub(super) fn reset_plan_panels(&mut self) {
        self.plan_review_tab = PlanReviewTab::RomReview;
        self.show_rom_details = false;
        self.show_size_distribution = false;
        self.show_dat_hashes = false;
        self.plan_focus.anchors = Default::default();
        self.plan_focus.pending = None;
    }

    pub(super) fn select_plan_review_tab(
        &mut self,
        tab: PlanReviewTab,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.plan_stage = PlanStage::Review;
        self.plan_review_tab = tab;
        self.plan_focus.pending = None;
        self.revalidate_torrent_page();
        cx.notify();
    }

    fn focus_plan_panel(&self, window: &mut Window, cx: &mut App) {
        let index = self.plan_review_tab.index();
        let root = &self.plan_focus.roots[index];
        if !root.is_rendered(window) {
            return;
        }
        let fallback = match self.plan_review_tab {
            PlanReviewTab::TorrentFiles => self
                .plan_focus
                .file_groups
                .for_page(self.torrent_review_page.unwrap_or_default())
                .clone(),
            PlanReviewTab::RomReview if self.show_rom_details || self.show_size_distribution => {
                self.plan_focus.rom_action.clone()
            }
            PlanReviewTab::RomReview => self.table.focus_handle(cx),
        };
        let remembered = self.plan_focus.anchors[index]
            .as_ref()
            .and_then(WeakFocusHandle::upgrade)
            .filter(|handle| root.contains(handle, window));
        let target = remembered.as_ref().unwrap_or_else(|| {
            if root.contains(&fallback, window) {
                &fallback
            } else {
                root
            }
        });
        target.focus(window, cx);
    }

    pub(super) fn request_plan_panel_focus(&mut self, window: &Window, cx: &Context<Self>) {
        self.plan_focus.pending = Some(PanelFocusRequest {
            catalog: self.catalog_document.active_id(),
            tab: self.plan_review_tab,
            origin: window.focused(cx),
        });
    }

    pub(super) fn restore_requested_plan_focus(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(request) = self.plan_focus.pending.take() else {
            return;
        };
        let owner = cx.weak_entity();
        // This runs during Render. Deferring from here lets this draw commit
        // the destination tree before checking focus ancestry.
        window.defer(cx, move |window, cx| {
            let _ = owner.update(cx, |view, cx| {
                if view.section != Section::Plan
                    || view.plan_stage != PlanStage::Review
                    || view.plan_review_tab != request.tab
                    || view.catalogs_overview_visible()
                    || view.catalog_document.active_id() != request.catalog
                {
                    return;
                }
                let focused = window.focused(cx);
                let origin_unmounted = focused.is_none()
                    && request
                        .origin
                        .as_ref()
                        .is_some_and(|origin| !origin.is_rendered(window));
                if focused == request.origin || origin_unmounted {
                    view.focus_plan_panel(window, cx);
                }
            });
        });
    }

    pub(super) fn render_plan(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let download = self.plan_stage == PlanStage::Download;
        let loaded = !self.catalog_context.catalogs.is_empty()
            || self.session.is_some()
            || self.plan_overview.is_some();
        v_flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(plan_background(cx))
            .when(!download, |view| {
                view.child(self.render_catalog_context(cx))
            })
            .child(self.render_plan_heading(download, loaded, cx))
            .when_some(self.remaining_search_progress(cx), |view, progress| {
                view.child(progress)
            })
            .child(if download {
                scroll_area(
                    "download-setup-scroll",
                    "Download review",
                    &self.download_setup_scroll,
                    self.render_download_setup(cx).into_any_element(),
                    cx,
                )
                .into_any_element()
            } else if !loaded {
                scroll_area(
                    "plan-empty-scroll",
                    "Plan input choices",
                    &self.plan_scroll,
                    self.render_empty_plan(cx).into_any_element(),
                    cx,
                )
                .into_any_element()
            } else if self.catalogs_overview_visible() {
                scroll_area(
                    "catalog-overview-scroll",
                    "Catalogs in the plan",
                    &self.plan_scroll,
                    self.render_catalog_overview(cx).into_any_element(),
                    cx,
                )
                .into_any_element()
            } else {
                self.render_plan_content(cx).into_any_element()
            })
            .child(if download {
                self.render_download_action(cx).into_any_element()
            } else {
                self.render_review_action(loaded, cx).into_any_element()
            })
    }

    fn render_plan_heading(
        &self,
        download: bool,
        loaded: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let archive = self.is_archive_review(cx);
        h_flex()
            .flex_shrink_0()
            .min_w_0()
            .gap_2()
            .px_4()
            .py_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_bold()
                    .text_size(px(22.))
                    .child(if download {
                        "Download"
                    } else if archive {
                        "Internet Archive review"
                    } else {
                        "Plan & review"
                    }),
            )
            .when(download, |bar| {
                bar.child(
                    Button::new("back-to-plan")
                        .debug_selector(|| "plan-back-from-download".into())
                        .small()
                        .label("Back to plan")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.section_notice = None;
                            this.plan_stage = PlanStage::Review;
                            this.request_plan_panel_focus(window, cx);
                            this.refresh_catalog_readiness(cx);
                            cx.notify();
                        })),
                )
            })
            .when(!download && loaded, |bar| {
                bar.child(
                    Button::new("plan-add-dat")
                        .small()
                        .label("Add catalog or request…")
                        .disabled(self.busy())
                        .on_click(cx.listener(|this, _, _, cx| this.browse_add_dat(cx))),
                )
                .child(
                    Button::new("plan-open-saved")
                        .small()
                        .label("Open plan…")
                        .disabled(self.busy())
                        .on_click(cx.listener(|this, _, _, cx| this.browse_saved_plan(cx))),
                )
                .child(
                    Button::new("plan-export")
                        .small()
                        .label("Export plan…")
                        .disabled(self.busy())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if archive {
                                this.save_review(ReviewExport::Plan, cx);
                            } else {
                                this.export_batch_plan(cx);
                            }
                        })),
                )
            })
    }

    fn render_empty_plan(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().p_4().gap_4().min_w_0()
            .child(div().text_lg().font_semibold().child("Start a plan or reopen a run"))
            .child(div().text_sm().text_color(cx.theme().muted_foreground)
                .child("Browse catalogs, add a local catalog or request, or open a saved plan. To review or resume a run, open its download folder."))
            .child(h_flex().flex_wrap().gap_2()
                .child(Button::new("empty-browse-catalogs").label("Browse catalogs")
                    .primary()
                    .on_click(cx.listener(|this, _, _, cx| this.open_catalog_browser(cx))))
                .child(Button::new("empty-local-dat").label("Open catalog or request…")
                    .disabled(self.busy())
                    .on_click(cx.listener(|this, _, _, cx| this.browse_add_dat(cx))))
                .child(Button::new("empty-open-plan").label("Open saved plan…")
                    .disabled(self.busy())
                    .on_click(cx.listener(|this, _, _, cx| this.browse_saved_plan(cx))))
                .child(Button::new("empty-open-download").label("Open download folder…")
                    .accessibility_label("Open an existing approved download folder")
                    .disabled(self.busy())
                    .on_click(cx.listener(|this, _, _, cx| this.browse_download_workspace(cx)))))
            .child(v_flex().gap_2().pt_3()
                .child(div().text_sm().font_semibold().child("Or enter a local path"))
                .child(h_flex().gap_2()
                    .child(self.render_document_input(cx))
                    .child(Button::new("open-dat").label("Open catalog or request")
                        .disabled(self.busy())
                        .on_click(cx.listener(|this, _, _, cx| this.open_typed_document(InputKind::Dat, cx))))
                    .child(Button::new("open-plan").label("Open plan")
                        .disabled(self.busy())
                        .on_click(cx.listener(|this, _, _, cx| this.open_typed_document(InputKind::Plan, cx))))))
            .child(v_flex().gap_2().pt_3()
                .child(div().text_sm().font_semibold().child("Internet Archive item or file"))
                .child(self.render_archive_url_input(cx)))
    }

    fn render_plan_content(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.busy();
        let archive = self.is_archive_review(cx);
        let has_saved_sources = self
            .session
            .as_ref()
            .is_some_and(Session::has_saved_sources);
        let source_review = self
            .session
            .as_ref()
            .and_then(|session| session.saved_source_review(&self.preferences));
        let discovery_stopping = match &self.work {
            Some(Work::Search(stop) | Work::SearchAndCheckTorrents(stop)) => {
                Some(stop.load(Ordering::Relaxed))
            }
            _ => None,
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .gap_2()
            .px_4()
            .pb_3()
            .when_some(
                self.batch_flow.continuation.as_ref(),
                |view, continuation| {
                    view.child(div().flex_shrink_0().text_xs().child(format!(
                        "{}. Earlier selections stay in the original run.",
                        continuation.origin_summary(),
                    )))
                },
            )
            .when(archive, |view| {
                view.child(self.render_archive_url_input(cx))
            })
            .when_some(self.plan_overview.as_ref(), |view, overview| {
                view.child(overview.render(
                    self.plan_filter,
                    self.show_size_distribution && self.plan_review_tab == PlanReviewTab::RomReview,
                    &self.plan_focus.catalog_info,
                    busy || !self.preferences_ready(),
                    cx,
                ))
            })
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap_2()
                    .flex_wrap()
                    .when(!archive, |bar| {
                        bar.child(
                            Button::new("suggest-catalog-items")
                                .small()
                                .label("Suggest items")
                                .disabled(busy || !self.preferences_ready())
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.suggest_items(None, cx)),
                                ),
                        )
                        .child(
                            Button::new("find-candidates")
                                .small()
                                .label(
                                    if self
                                        .plan_overview
                                        .as_ref()
                                        .is_some_and(|overview| overview.has_deferred_search())
                                    {
                                        "Continue search"
                                    } else if self.find_checks_torrents() {
                                        "Find and check torrents"
                                    } else {
                                        "Find candidates"
                                    },
                                )
                                .primary()
                                .disabled(busy || !self.preferences_ready())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if this
                                        .plan_overview
                                        .as_ref()
                                        .is_some_and(|overview| overview.has_remaining_discovery())
                                    {
                                        this.find_remaining_sources(
                                            this.catalog_document.active_id(),
                                            cx,
                                        );
                                    } else {
                                        this.search(cx);
                                    }
                                })),
                        )
                    })
                    .when(has_saved_sources, |bar| {
                        bar.child(
                            Button::new("check-saved-sources")
                                .small()
                                .label(self.saved_sources_check_label(if archive {
                                    "Recheck listing"
                                } else {
                                    "Check saved sources"
                                }))
                                .disabled(
                                    busy || !self.preferences_ready() || source_review.is_some(),
                                )
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.check_saved_sources(cx)),
                                ),
                        )
                    })
                    .child(
                        Button::new("plan-source-settings")
                            .small()
                            .label("Sources")
                            .on_click(cx.listener(|this, _, _, cx| this.open_source_settings(cx))),
                    )
                    .child(div().flex_1())
                    .when_some(self.plan_overview.as_ref(), |bar, overview| {
                        bar.children(overview.render_region(busy, cx))
                    }),
            )
            .when_some(discovery_stopping, |view, stopping| {
                view.child(plan_overview::render_discovery(
                    self.discovery_progress,
                    stopping,
                    cx,
                ))
            })
            .when(!archive, |view| {
                view.child(
                    div()
                        .flex_shrink_0()
                        .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                            if event.keystroke.key == "tab"
                                && event.keystroke.modifiers == Modifiers::default()
                            {
                                this.focus_plan_panel(window, cx);
                                cx.stop_propagation();
                                window.prevent_default();
                            }
                        }))
                        .child(
                            TabBar::new("plan-review-tabs")
                                .small()
                                .underline()
                                .selected_index(self.plan_review_tab.index())
                                .child(
                                    Tab::new()
                                        .label("ROM review")
                                        .debug_selector(|| "plan-rom-tab".into()),
                                )
                                .child(
                                    Tab::new()
                                        .label("Torrent files")
                                        .debug_selector(|| "plan-files-tab".into()),
                                )
                                .on_click(cx.listener(|this, index: &usize, window, cx| {
                                    let tab = if *index == 1 {
                                        PlanReviewTab::TorrentFiles
                                    } else {
                                        PlanReviewTab::RomReview
                                    };
                                    this.select_plan_review_tab(tab, window, cx);
                                })),
                        ),
                )
            })
            .child(
                v_flex()
                    .id("active-plan-review-panel")
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .role(if archive { Role::Group } else { Role::TabPanel })
                    .aria_label(if archive {
                        "Internet Archive file review"
                    } else if self.plan_review_tab == PlanReviewTab::TorrentFiles {
                        "Torrent files"
                    } else {
                        "ROM review"
                    })
                    .track_focus(&self.plan_focus.roots[self.plan_review_tab.index()])
                    .child(
                        if !archive && self.plan_review_tab == PlanReviewTab::TorrentFiles {
                            self.render_torrent_panel(cx).into_any_element()
                        } else if self.show_rom_details || self.show_size_distribution {
                            self.render_rom_inspection(archive, cx).into_any_element()
                        } else {
                            self.render_rom_table(archive, cx).into_any_element()
                        },
                    ),
            )
    }

    fn render_rom_table(&self, archive: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let table = self.table.clone();
        let displayed = self.displayed_row_count();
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
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .on_prepaint(move |bounds, _, cx| {
                        // Headers are laid out before the virtual rows. Apply the
                        // measured width after this draw so both update together.
                        let width = bounds.size.width;
                        cx.defer(move |cx| {
                            table.update(cx, |table, cx| {
                                if table.delegate_mut().set_viewport_width(width) {
                                    table.refresh(cx);
                                    cx.notify();
                                }
                            });
                        });
                    })
                    .when(displayed > 0, |area| {
                        area.child(
                            DataTable::new(&self.table)
                                .accessibility_label(if archive {
                                    "Internet Archive file review"
                                } else {
                                    "Plan ROM candidates"
                                })
                                .stripe(true)
                                .header_row_height(px(30.))
                                .with_size(px(if archive { 34. } else { 46. }))
                                .scrollbar_mode(ScrollbarMode::Always),
                        )
                    })
                    .when(displayed == 0, |area| {
                        area.child(
                            v_flex()
                                .size_full()
                                .items_center()
                                .justify_center()
                                .gap_2()
                                .p_3()
                                .child(div().text_sm().font_semibold().child(
                                    if self.plan_filter.is_some() {
                                        "No rows in this category"
                                    } else {
                                        "No review rows"
                                    },
                                ))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child("Choose another coverage filter or catalog."),
                                ),
                        )
                    }),
            )
            .child(self.render_plan_pagination(displayed, archive, cx))
    }

    fn render_plan_pagination(
        &self,
        displayed: usize,
        archive: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let start = self.page * PAGE_SIZE;
        let end = (start + PAGE_SIZE).min(displayed);
        h_flex()
            .flex_shrink_0()
            .min_w_0()
            .gap_1()
            .px_2()
            .py_1()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(div().flex_1().min_w_0().text_xs().child(if displayed == 0 {
                "No rows".to_owned()
            } else {
                format!(
                    "{} {}–{} of {}",
                    if archive { "Files" } else { "Rows" },
                    grouped(start + 1),
                    grouped(end),
                    grouped(displayed)
                )
            }))
            .child(
                Button::new("inspect-rom")
                    .small()
                    .track_focus(&self.plan_focus.rom_action)
                    .label(if archive {
                        "File details"
                    } else {
                        "ROM details"
                    })
                    .disabled(self.selected_row.is_none())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_rom_details = true;
                        this.show_size_distribution = false;
                        cx.notify();
                    })),
            )
            .when(displayed > PAGE_SIZE, |bar| {
                bar.child(div().mx_1().w(px(1.)).h(px(20.)).bg(cx.theme().border))
                    .child(
                        Button::new("previous-rows")
                            .small()
                            .label("Previous")
                            .accessibility_label("Previous plan rows")
                            .disabled(self.busy() || self.page == 0)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.page = this.page.saturating_sub(1);
                                this.refresh_page(cx);
                            })),
                    )
                    .child(
                        Button::new("next-rows")
                            .small()
                            .label("Next")
                            .accessibility_label("Next plan rows")
                            .disabled(self.busy() || end == displayed)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.page += 1;
                                this.refresh_page(cx);
                            })),
                    )
            })
            .child(
                Button::new("export-review-csv")
                    .small()
                    .label("CSV…")
                    .accessibility_label("Export selected catalog review as CSV")
                    .disabled(self.busy() || self.session.is_none())
                    .on_click(
                        cx.listener(|this, _, _, cx| this.save_review(ReviewExport::Csv, cx)),
                    ),
            )
    }

    fn render_rom_inspection(&self, archive: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let info = self.show_size_distribution;
        v_flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius)
            .bg(plan_card(cx))
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .child(div().flex_1().text_sm().font_semibold().child(if info {
                        "Catalog information"
                    } else if archive {
                        "File details"
                    } else {
                        "ROM details"
                    }))
                    .child(
                        Button::new("close-rom-inspection")
                            .small()
                            .track_focus(&self.plan_focus.rom_action)
                            .label(if archive {
                                "Back to files"
                            } else {
                                "Back to ROM review"
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.show_size_distribution = false;
                                this.show_rom_details = false;
                                if info {
                                    this.plan_focus.catalog_info.focus(window, cx);
                                } else if this.selected_row.is_none() {
                                    this.request_plan_panel_focus(window, cx);
                                }
                                cx.notify();
                            })),
                    ),
            )
            .child(
                if let Some(overview) = self.plan_overview.as_ref().filter(|_| info) {
                    scroll_area(
                        "catalog-info-scroll",
                        "Catalog information",
                        &self.row_details_scroll,
                        overview
                            .render_metadata(self.busy() || !self.preferences_ready(), cx)
                            .into_any_element(),
                        cx,
                    )
                    .into_any_element()
                } else {
                    self.render_details(cx).into_any_element()
                },
            )
    }

    fn render_torrent_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let review = self
            .session
            .as_ref()
            .and_then(Session::torrent_batch_review);
        v_flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius)
            .bg(plan_card(cx))
            .child(if let Some(review) = review {
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .child(torrent_review::render_summary(&review, cx))
                    .child(torrent_review::render_files(
                        &review,
                        self.torrent_review_page.unwrap_or_default(),
                        &self.torrent_files_scroll,
                        &self.plan_focus.file_groups,
                        cx,
                    ))
                    .into_any_element()
            } else {
                div()
                    .flex_1()
                    .min_w_0()
                    .p_3()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(if self.busy() {
                        "Updating this catalog. Torrent files will return when its review is ready."
                    } else if self.session.as_ref().is_some_and(Session::has_saved_torrent_sources) {
                        "Companions and transfer estimate unavailable. Recheck the magnet with plan-torrent to review its pieces."
                    } else {
                        "No torrent files are available in this catalog review."
                    })
                    .into_any_element()
            })
    }

    fn render_review_action(&self, loaded: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let needs_sources =
            !self.uses_single_download(cx) && !self.catalog_context.can_start_download;
        let remaining_search = if self.catalogs_overview_visible() {
            self.catalog_context.remaining_catalogs() > 0
        } else {
            self.plan_overview
                .as_ref()
                .is_some_and(|overview| overview.has_remaining_discovery())
        };
        let label = if !loaded || !needs_sources {
            "Review selected download"
        } else if remaining_search && self.preferences.has_configured_discovery() {
            "Find remaining sources"
        } else if self.catalogs_overview_visible() {
            "Review catalog sources"
        } else if !self.preferences.has_configured_discovery() {
            "Set up sources"
        } else if self.find_checks_torrents() {
            "Find and check torrents"
        } else {
            "Find candidates"
        };
        let reason = if self.busy() {
            "Finish or stop the current operation before reviewing the download.".to_owned()
        } else if !loaded {
            "Add a catalog, open a saved plan or reopen a download folder.".to_owned()
        } else if !self.preferences_ready() {
            "Review and save Source settings before continuing.".to_owned()
        } else if self.is_archive_review(cx) {
            "Review the included files and choose a download folder.".to_owned()
        } else if self.uses_single_download(cx) {
            "Review the saved catalog and its download folder.".to_owned()
        } else if needs_sources {
            "Find or review catalog sources before reviewing the download.".to_owned()
        } else {
            self.checked_batch_summary(cx)
                .unwrap_or_else(|| self.catalog_context.review_download_guidance())
        };
        action_bar(cx)
            .child(div().flex_1().min_w_0().text_sm().child(reason))
            .child(
                Button::new("review-download")
                    .debug_selector(|| "plan-review-download".into())
                    .label(label)
                    .primary()
                    .disabled(self.busy() || !loaded || !self.preferences_ready())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.uses_single_download(cx) {
                            this.section_notice = None;
                            this.plan_stage = PlanStage::Download;
                            cx.notify();
                        } else if !this.catalog_context.can_start_download {
                            if remaining_search {
                                let catalog = if this.catalogs_overview_visible() {
                                    None
                                } else {
                                    this.catalog_document.active_id()
                                };
                                this.find_remaining_sources(catalog, cx);
                            } else if this.catalogs_overview_visible() {
                                this.review_batch_sources(cx);
                            } else {
                                this.search(cx);
                            }
                        } else {
                            this.prepare_batch_download(cx);
                        }
                    })),
            )
    }

    fn render_download_setup(&self, cx: &mut Context<Self>) -> impl IntoElement {
        if self.uses_single_download(cx) {
            return self.render_single_setup(cx).into_any_element();
        }
        let check = self.batch_flow.destination_check.as_ref().filter(|check| {
            Some(&check.folder) == input_path(&self.batch_destination, cx).as_ref()
        });
        let needs_sources = !self.catalog_context.can_start_download;
        v_flex().p_4().pr_6().gap_3().min_w_0()
            .when_some(self.render_continuation_notice(cx), |view, notice| view.child(notice))
            .child(div().text_sm().text_color(cx.theme().muted_foreground)
                .child("This download uses the reviewed catalog regions and source choices below."))
            .when_some(self.batch_flow.review_error.as_ref(), |view, error| view.child(
                setup_card(cx).child(div().font_semibold().child("Download review needs attention"))
                    .child(div().text_sm().child(display_text(error)))
                    .child(Button::new("retry-download-review").small()
                        .label(if needs_sources { "Review sources" } else { "Review again" })
                        .disabled(self.busy() || (!needs_sources && !self.preferences_ready()))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.catalog_context.can_start_download {
                                this.prepare_batch_download(cx);
                            } else {
                                this.review_batch_sources(cx);
                            }
                        })))))
            .when(self.batch_flow.review.is_none() && self.batch_flow.review_error.is_none(), |view|
                view.child(div().text_sm().child(if self.busy() {
                    "Preparing the complete batch review…"
                } else { "Return to Plan to review the current batch." })))
            .child(setup_card(cx)
                .child(div().font_semibold().child("Download folder"))
                .child(h_flex().gap_2()
                    .child(div().flex_1().min_w_0().child(
                        Input::new(&self.batch_destination).font_family(cx.theme().mono_font_family.clone()).aria_label("Batch download folder")
                            .disabled(self.busy())))
                    .child(Button::new("browse-batch-destination").label("Browse…")
                        .accessibility_label("Browse for a batch download folder")
                        .disabled(self.busy())
                        .on_click(cx.listener(|this, _, _, cx| this.browse_batch_destination(cx))))
                    .child(Button::new("open-download-workspace").label("Open download folder")
                        .accessibility_label("Open the existing approved download folder")
                        .disabled(self.busy() || input_path(&self.batch_destination, cx).is_none())
                        .on_click(cx.listener(|this, _, _, cx| this.open_download_workspace(cx))))
                    .child(Button::new("check-batch-destination").label("Check folder")
                        .disabled(self.busy() || self.batch_flow.review.is_none()
                            || input_path(&self.batch_destination, cx).is_none())
                        .on_click(cx.listener(|this, _, _, cx| this.check_batch_destination(cx)))))
                .child(div().text_sm().text_color(cx.theme().muted_foreground)
                    .child("Choose a download folder or type a new path. Existing unrelated files are kept; conflicting output paths must be resolved before starting."))
                .when_some(check, |view, check| view.child(div().text_sm()
                    .child(check.error.as_deref().map_or_else(
                        || "Folder checked for this reviewed batch.".into(), display_text))))
                .when(check.is_none() && self.batch_resume_available(cx), |view| view.child(
                    div().text_sm().child("Saved run opened. Use Check folder to recheck existing output bytes.")))
            )
            .when_some(self.batch_flow.review.as_deref(), |view, review|
                view.child(self.render_frozen_batch(review, cx)))
            .when_some(self.batch_flow.review.as_deref().filter(|review| !review.sharing.is_empty()), |view, review|
                view.child(self.render_batch_sharing(review, cx)))
            .child(div().text_sm().text_color(cx.theme().muted_foreground)
                .child("Only files that pass their catalog checks go into the verified folder. Unmatched and skipped rows remain visible in the plan. Exporting a plan is optional."))
            .into_any_element()
    }

    fn render_frozen_batch(&self, review: &BatchReview, cx: &App) -> impl IntoElement {
        let estimate = &review.estimate;
        setup_card(cx)
            .child(div().font_semibold().child(format!(
                "Reviewed batch · {}",
                count_label(review.summary.catalogs, "catalog", "catalogs")
            )))
            .when_some(self.checked_batch_summary(cx), |card, summary| {
                card.child(div().text_sm().font_semibold().child(summary))
            })
            .child(div().text_sm().child(format!(
                "{} in the plan · {} outside transfer scope",
                count_label(estimate.selected, "selected file", "selected files"),
                count_label(estimate.unresolved.saturating_add(estimate.skipped), "component", "components")
            )))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!(
                        "{} without a selected usable source · {} skipped or outside selected regions",
                        grouped(estimate.unresolved), grouped(estimate.skipped)
                    )),
            )
            .child(div().text_sm().child(format!(
                "Selected regions · {}",
                plan_overview::readiness_summary(review.readiness)
            )))
            .when(review.summary.warnings > 0, |view| {
                view.child(div().text_sm().child(count_label(
                    review.summary.warnings,
                    "catalog note",
                    "catalog notes",
                )))
            })
            .child(div().text_sm().child(transfer_estimate(estimate)))
            .child(workspace_breakdown(estimate, cx))
            .child(
                v_flex()
                    .gap_2()
                    .pr_3()
                    .h(px(if review.catalogs.len() == 1 {
                        108.
                    } else {
                        180.
                    }))
                    .children(review.catalogs.iter().map(|catalog| {
                        v_flex()
                            .id(SharedString::from(format!(
                                "reviewed-catalog-{}",
                                catalog.id
                            )))
                            .min_w_0()
                            .gap_1()
                            .py_2()
                            .border_t_1()
                            .border_color(cx.theme().border)
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "reviewed-catalog-name-{}",
                                        catalog.id
                                    )))
                                    .font_semibold()
                                    .text_sm()
                                    .line_clamp(2)
                                    .tooltip(full_text_tooltip(
                                        format!(
                                            "{}\nDAT SHA-256: {}",
                                            display_text(&catalog.name),
                                            catalog.id
                                        )
                                        .into(),
                                    ))
                                    .child(display_text(&catalog.name)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!(
                                        "{} · {}",
                                        catalog
                                            .region
                                            .map_or("All regions", |region| region.label()),
                                        count_label(catalog.readiness.components, "component", "components"),
                                    )),
                            )
                            .child(div().text_xs().child(plan_overview::readiness_summary(catalog.readiness)))
                            .when_some(catalog.version.as_deref(), |view, version| {
                                view.child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(format!("Version {}", display_text(version))),
                                )
                            })
                    }))
                    .overflow_y_scrollbar()
                    .id("reviewed-catalog-scope"),
            )
    }

    fn render_batch_sharing(
        &self,
        review: &BatchReview,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        setup_card(cx)
            .child(div().font_semibold().child(format!(
                "BitTorrent sharing · {}",
                count_label(review.sharing.len(), "reviewed torrent", "reviewed torrents")
            )))
            .child(div().text_sm().child(
                "Only whole pieces covered by approved, verified files can be shared. Download only leaves existing sharing jobs unchanged.",
            ))
            .child(
                h_flex().gap_2()
                    .child(Button::new("batch-sharing-details").small()
                        .label(if self.batch_sharing_page.is_some() { "Hide approved files" } else { "Review approved files" })
                        .aria_expanded(self.batch_sharing_page.is_some())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.batch_sharing_page = this.batch_sharing_page.is_none().then(BatchSharingPage::default);
                            cx.notify();
                        })))
                    .child(Button::new("batch-sharing-settings").small().label("Sources")
                        .on_click(cx.listener(|this, _, _, cx| this.open_source_settings(cx)))))
            .when_some(self.batch_sharing_page, |view, page|
                view.child(self.render_batch_sharing_files(review, page, cx)))
    }

    fn render_batch_sharing_files(
        &self,
        review: &BatchReview,
        selection: BatchSharingPage,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let torrent_index = selection.torrent.min(review.sharing.len() - 1);
        let torrent = &review.sharing[torrent_index];
        let last_page = torrent.members.len().saturating_sub(1) / SHARING_PAGE_SIZE;
        let page = selection.page.min(last_page);
        let start = page * SHARING_PAGE_SIZE;
        let end = (start + SHARING_PAGE_SIZE).min(torrent.members.len());
        let hash = torrent.info_hash.clone();
        v_flex()
            .gap_2()
            .text_sm()
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(div().flex_1().child(format!(
                        "Torrent {} of {}",
                        torrent_index + 1,
                        review.sharing.len()
                    )))
                    .child(
                        Button::new("previous-shared-torrent")
                            .small()
                            .label("Previous torrent")
                            .disabled(torrent_index == 0)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.batch_sharing_page = Some(BatchSharingPage {
                                    torrent: torrent_index.saturating_sub(1),
                                    page: 0,
                                });
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("next-shared-torrent")
                            .small()
                            .label("Next torrent")
                            .disabled(torrent_index + 1 == review.sharing.len())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.batch_sharing_page = Some(BatchSharingPage {
                                    torrent: torrent_index + 1,
                                    page: 0,
                                });
                                cx.notify();
                            })),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(cx.theme().mono_font_family.clone())
                            .child(display_text(&torrent.info_hash)),
                    )
                    .child(
                        Button::new("copy-shared-torrent-hash")
                            .small()
                            .label("Copy hash")
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(hash.clone()))
                            }),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("Only whole pieces covered by these approved raw files may be shared."),
            )
            .children(torrent.members[start..end].iter().map(|member| {
                h_flex()
                    .items_start()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(display_text(&member.path)))
                    .child(
                        div()
                            .text_xs()
                            .child(estimated_bytes(u128::from(member.bytes), 0)),
                    )
            }))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().text_xs().child(format!(
                        "Files {}–{end} of {}",
                        if torrent.members.is_empty() {
                            0
                        } else {
                            start + 1
                        },
                        torrent.members.len()
                    )))
                    .child(
                        Button::new("previous-shared-files")
                            .small()
                            .label("Previous files")
                            .disabled(page == 0)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.batch_sharing_page = Some(BatchSharingPage {
                                    torrent: torrent_index,
                                    page: page.saturating_sub(1),
                                });
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("next-shared-files")
                            .small()
                            .label("Next files")
                            .disabled(page == last_page)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.batch_sharing_page = Some(BatchSharingPage {
                                    torrent: torrent_index,
                                    page: page + 1,
                                });
                                cx.notify();
                            })),
                    ),
            )
    }

    fn render_single_setup(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let folder = input_path(&self.workspace, cx);
        let checked = self.current_workspace_review(cx).is_some();
        v_flex().p_4().pr_6().gap_3()
            .child(setup_card(cx).child(div().font_semibold().child(if self.is_archive_review(cx) {
                "Internet Archive selection"
            } else {
                "Saved catalog selection"
            }))
                .child(self.render_estimate(cx)))
            .child(setup_card(cx)
                .child(div().font_semibold().child("Download folder"))
                .child(h_flex().gap_2()
                    .child(div().flex_1().min_w_0().child(
                        Input::new(&self.workspace).font_family(cx.theme().mono_font_family.clone()).aria_label("Download folder").disabled(self.busy())))
                    .child(Button::new("browse-workspace").label("Browse…").disabled(self.busy())
                        .on_click(cx.listener(|this, _, _, cx| this.browse_workspace(cx)))))
                .child(div().text_sm().text_color(cx.theme().muted_foreground)
                    .child("Choose a download folder or type a new path. To resume, open the previous folder and choose its saved run."))
                .when_some(self.workspace_error.as_ref(), |view, (_, error)| view.child(
                    div().text_sm().child(display_text(error))))
                .child(h_flex().gap_2()
                    .child(Button::new("open-approved-workspace").label("Open workspace")
                        .disabled(self.busy() || folder.is_none())
                        .on_click(cx.listener(|this, _, _, cx| this.open_approved_workspace(cx))))
                    .child(Button::new("check-workspace").label("Check workspace")
                        .disabled(self.busy() || folder.is_none()
                            || self.session.as_ref().is_none_or(|session| !session.can_download()))
                        .on_click(cx.listener(|this, _, _, cx| this.check_workspace(cx)))))
                .when(checked, |view| view.child(div().text_sm()
                    .child("Last recorded outcomes are available. Existing files are rechecked before reuse."))))
            .when(self.preferences.is_enabled(SourceId::BitTorrentMagnet), |view| view.child(
                sharing::render_sharing_review(&self.reviewed_sharing, cx)))
    }

    fn single_start_reason(&self, cx: &App) -> Option<String> {
        if self.busy() {
            return Some("Finish or stop the current operation before starting.".into());
        }
        if self.catalogs_overview_visible() {
            return Some("Select the saved catalog in Plan before resuming its download.".into());
        }
        if !self.preferences_ready() {
            return Some("Review and save Source settings before starting.".into());
        }
        let Some(session) = self.session.as_ref() else {
            return Some("Open the saved workspace or source listing before starting.".into());
        };
        if let Some(review) = session.saved_source_review(&self.preferences) {
            return Some(review.reason().into());
        }
        if !session.can_start_download() {
            return Some("Include at least one file with an available source.".into());
        }
        input_path(&self.workspace, cx)
            .is_none()
            .then(|| "Choose a download folder to continue.".into())
    }

    /// Keep consent beside Start even when the list of eligible files scrolls out of view.
    fn render_download_sharing(&self, single: bool, cx: &mut Context<Self>) -> Option<Div> {
        let download_only = if single {
            if self.reviewed_sharing.is_empty()
                || !self.preferences.is_enabled(SourceId::BitTorrentMagnet)
            {
                return None;
            }
            !self.sharing_enabled()
        } else {
            if self.batch_flow.review.as_ref()?.sharing.is_empty()
                || self.batch_flow.review_error.is_some()
            {
                return None;
            }
            self.batch_flow.download_only
        };
        let recovery = !single && self.batch_resume_available(cx);
        let available = self.torrent_sharing_available();
        let consequence = if recovery {
            "Saved choice. Review sharing before confirming a retry."
        } else if !available {
            "Sharing unavailable. Choose Download only or review your sources."
        } else if download_only {
            "No new sharing for this run. Existing sharing jobs are unchanged."
        } else {
            "Peers can receive verified pieces, even after the download finishes."
        };
        Some(
            v_flex()
                .gap_1()
                .child(
                    h_flex()
                        .gap_3()
                        .child(div().font_semibold().child("BitTorrent"))
                        .child(
                            RadioGroup::horizontal("download-sharing-choice")
                                .child("Download only")
                                .child(
                                    Radio::new("share-verified")
                                        .label("Download and share")
                                        .disabled(!available),
                                )
                                .selected_index(Some(usize::from(!download_only)))
                                .disabled(self.busy() || recovery)
                                .on_change(cx.listener(move |this, selected, _, cx| {
                                    let download_only = *selected != 1;
                                    if single {
                                        this.set_download_only(download_only, cx);
                                    } else {
                                        this.set_batch_download_only(download_only, cx);
                                    }
                                })),
                        ),
                )
                .child(div().child(consequence)),
        )
    }

    fn render_download_action(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let single = self.uses_single_download(cx);
        let reason = if single {
            self.single_start_reason(cx)
        } else {
            self.batch_start_reason(cx)
        };
        let resume = self
            .resume_workspace
            .as_ref()
            .is_some_and(|folder| Some(folder) == input_path(&self.workspace, cx).as_ref());
        let label = if !single {
            self.batch_start_label(cx)
        } else if self.sharing_enabled() && !self.reviewed_sharing.is_empty() {
            "Download and share"
        } else if resume || self.current_workspace_review(cx).is_some() {
            "Resume download"
        } else {
            "Start download"
        };
        let guidance = if single {
            "Ready to start the reviewed download."
        } else {
            self.batch_start_guidance(cx)
        };
        let sharing = self.render_download_sharing(single, cx);
        let show_guidance = sharing.is_none() || (!single && self.batch_resume_available(cx));
        action_bar(cx)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .text_sm()
                    .children(sharing)
                    .when(reason.is_some() || show_guidance, |view| {
                        view.child(div().child(reason.clone().unwrap_or_else(|| guidance.into())))
                    }),
            )
            .child(
                Button::new("start-download")
                    .label(label)
                    .primary()
                    .disabled(reason.is_some())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if single {
                            this.start_download(cx);
                        } else {
                            this.start_batch_download(cx);
                        }
                    })),
            )
    }

    fn render_details(&self, cx: &mut Context<Self>) -> impl IntoElement {
        scroll_area(
            "plan-row-details-scroll",
            "Selected row details",
            &self.row_details_scroll,
            self.render_details_content(cx).into_any_element(),
            cx,
        )
    }

    fn render_dat_expectations(
        &self,
        row: &ReviewEntry,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hashes = [
            ("expected-sha256", "SHA-256", row.sha256.as_ref()),
            ("expected-sha1", "SHA-1", row.sha1.as_ref()),
            ("expected-md5", "MD5", row.md5.as_ref()),
            ("expected-crc32", "CRC32", row.crc32.as_ref()),
        ];
        v_flex()
            .gap_2()
            .p_2()
            .rounded(cx.theme().radius)
            .bg(cx.theme().muted)
            .child(div().font_semibold().child(row.index.map_or_else(
                || "Expected from DAT".to_owned(),
                |index| format!("Expected from DAT · row {}", index + 1),
            )))
            .child(div().text_xs().child(row.size.map_or_else(
                || "Size unavailable".to_owned(),
                |bytes| format!("Size {bytes} bytes"),
            )))
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .when_some(row.index, |bar, index| {
                        bar.child(
                            Button::new("copy-dat-names")
                                .small()
                                .label("Copy names")
                                .accessibility_label("Copy full set and ROM names")
                                .disabled(self.session.is_none())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let Some(row) = this.session.as_ref().and_then(|session| {
                                        session.review_rows().find(|row| row.index == Some(index))
                                    }) else {
                                        return;
                                    };
                                    cx.write_to_clipboard(ClipboardItem::new_string(format!(
                                        "{}\n{}",
                                        row.set, row.rom
                                    )));
                                    this.status = "Set and ROM names copied".into();
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        Button::new("show-dat-hashes")
                            .small()
                            .label(if self.show_dat_hashes {
                                "Hide hashes"
                            } else {
                                "Show hashes"
                            })
                            .aria_expanded(self.show_dat_hashes)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_dat_hashes = !this.show_dat_hashes;
                                cx.notify();
                            })),
                    ),
            )
            .when(self.show_dat_hashes, |view| {
                view.children(hashes.into_iter().filter_map(|(id, label, hash)| {
                    hash.map(|hash| {
                        let value = hash.to_string();
                        v_flex()
                            .gap_1()
                            .text_xs()
                            .child(
                                h_flex().gap_2().child(div().flex_1().child(label)).child(
                                    Button::new(id)
                                        .small()
                                        .label("Copy")
                                        .accessibility_label(format!("Copy expected {label}"))
                                        .on_click(move |_, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                value.clone(),
                                            ))
                                        }),
                                ),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("{id}-value")))
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .truncate()
                                    .tooltip(full_text_tooltip(hash.clone()))
                                    .child(hash.clone()),
                            )
                    })
                }))
            })
    }

    fn render_details_content(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let archive = self.is_archive_review(cx);
        let selected = self
            .selected_row
            .and_then(|index| self.table.read(cx).delegate().rows.get(index).cloned());
        let panel = v_flex().flex_shrink_0().min_w_0().gap_3().p_3().text_sm();
        let Some(row) = selected else {
            return panel
                .text_color(cx.theme().muted_foreground)
                .child(if archive {
                    "Select a file to review its listing and choose whether to include it."
                } else {
                    "Select a ROM to review its source, expected size and hashes."
                });
        };
        let comparison = self
            .session
            .as_ref()
            .and_then(Session::comparison)
            .filter(|comparison| {
                !archive && self.comparison_open && Some(comparison.row) == row.index
            });
        if let Some(comparison) = comparison {
            return panel
                .child(self.render_dat_expectations(&row, cx))
                .child(self.render_comparison(&row, comparison, cx));
        }
        let workspace_row = self
            .current_workspace_review(cx)
            .zip(row.index)
            .and_then(|(review, index)| review.row(index));
        panel
            .child(
                div()
                    .id("selected-rom-name")
                    .font_semibold()
                    .line_clamp(3)
                    .tooltip(full_text_tooltip(row.rom.clone()))
                    .child(row.rom.clone()),
            )
            .when(!archive && row.set != row.rom, |view| {
                view.child(
                    div()
                        .id("selected-set-name")
                        .text_xs()
                        .line_clamp(2)
                        .text_color(cx.theme().muted_foreground)
                        .tooltip(full_text_tooltip(row.set.clone()))
                        .child(row.set.clone()),
                )
            })
            .when_some(
                row.index
                    .filter(|_| !archive || (row.file_path.is_some() && row.reason.is_none())),
                |view, index| view.child(self.render_row_actions(index, row.skipped, cx)),
            )
            .when(!archive && row.index.is_some(), |view| {
                view.child(self.render_dat_expectations(&row, cx))
            })
            .when_some(workspace_row, |view, row| {
                view.child(self.render_workspace_row(row, cx))
            })
            .when(row.skipped && !archive, |view| {
                view.child("Skipped in this plan. Restore the row to select a source.")
            })
            .when_some(row.evidence.clone(), |view, evidence| {
                view.child(div().child(if archive {
                    evidence
                } else {
                    format!("{evidence} · Tentative until byte verification").into()
                }))
            })
            .when_some(row.reason.clone(), |view, reason| {
                view.child(div().child(reason))
            })
            .when_some(row.ambiguity, |view, ambiguity| {
                let files = ambiguity.examples.clone();
                view.child(div().child(format!(
                    "{} equally ranked files · {} · {}",
                    ambiguity.total, ambiguity.provider, ambiguity.item_id
                )))
                .child(
                    Button::new("copy-ambiguous-examples")
                        .label("Copy example paths")
                        .small()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let paths = files
                                .iter()
                                .map(|path| path.as_ref())
                                .collect::<Vec<&str>>()
                                .join("\n");
                            cx.write_to_clipboard(ClipboardItem::new_string(paths));
                            this.status = "Example paths copied".into();
                            cx.notify();
                        })),
                )
                .children(
                    ambiguity
                        .examples
                        .into_iter()
                        .map(|path| div().truncate().child(path)),
                )
            })
            .when_some(row.source_review, |view, review| {
                view.child(div().child(review.reason())).when(
                    review != SourceReview::Disabled,
                    |view| {
                        view.child(
                            Button::new("recheck-saved-source")
                                .small()
                                .label(self.saved_sources_check_label("Check again"))
                                .disabled(self.busy() || !self.preferences_ready())
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.check_saved_sources(cx)),
                                ),
                        )
                    },
                )
            })
            .when_some(row.item_id.clone(), |view, scope| {
                view.child(div().text_xs().child(format!(
                    "{} · {scope}",
                    row.provider.as_deref().unwrap_or("Source")
                )))
            })
            .when_some(row.file_path.clone(), |view, file| {
                view.child(
                    div()
                        .id("selected-source-path")
                        .line_clamp(3)
                        .tooltip(full_text_tooltip(file.clone()))
                        .child(file),
                )
                .child(
                    Button::new("copy-exact-source-path")
                        .label("Copy exact source path")
                        .small()
                        .disabled(self.session.is_none())
                        .on_click(cx.listener(|this, _, _, cx| this.copy_exact_source_path(cx))),
                )
            })
            .when_some(row.transfer_size, |view, bytes| {
                view.child(
                    div()
                        .text_xs()
                        .child(format!("Listed transfer size {bytes} bytes")),
                )
            })
            .when(archive || self.show_dat_hashes, |view| {
                view.when_some(row.transfer_md5.as_ref(), |view, hash| {
                    view.child(
                        div()
                            .id("selected-transfer-md5")
                            .text_xs()
                            .truncate()
                            .tooltip(full_text_tooltip(hash.clone()))
                            .child(format!("Listing MD5 {hash}")),
                    )
                })
                .when_some(row.source_listing_sha256.as_ref(), |view, hash| {
                    view.child(
                        div()
                            .id("selected-listing-sha256")
                            .text_xs()
                            .truncate()
                            .tooltip(full_text_tooltip(hash.clone()))
                            .child(format!("Listing SHA-256 {hash}")),
                    )
                })
            })
    }
}

fn action_bar(cx: &App) -> Div {
    h_flex()
        .flex_shrink_0()
        .min_w_0()
        .items_center()
        .gap_3()
        .px_4()
        .py_3()
        .border_t_1()
        .border_color(cx.theme().border)
        .bg(plan_card(cx))
}

fn setup_card(cx: &App) -> Div {
    v_flex()
        .flex_shrink_0()
        .min_w_0()
        .gap_2()
        .p_3()
        .border_1()
        .border_color(cx.theme().border)
        .rounded(cx.theme().radius)
        .bg(plan_card(cx))
}

fn scroll_area(
    id: &'static str,
    label: &'static str,
    scroll: &ScrollHandle,
    content: impl IntoElement,
    cx: &App,
) -> Div {
    let observed = scroll.clone();
    let more = has_more_below(scroll);
    v_flex()
        .relative()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .on_children_prepainted(move |_, window, _| {
            if has_more_below(&observed) != more {
                window.request_animation_frame();
            }
        })
        .child(
            v_flex()
                .id(id)
                .role(Role::Group)
                .aria_label(label)
                .w_full()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .lock_scroll_axis()
                .pr_3()
                .child(content),
        )
        .child(Scrollbar::vertical(scroll).mode(ScrollbarMode::Always))
        .child(
            div()
                .h(px(18.))
                .flex_shrink_0()
                .text_center()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .when(more, |hint| hint.child("↓ More below")),
        )
}

#[cfg(test)]
mod plan_tab_tests {
    use super::{FetcherWindow, PlanReviewTab, PlanStage};
    use crate::catalog_browser::CatalogBrowser;
    use crate::review::CoverageFilter;
    use crate::review::PAGE_SIZE;
    use crate::table_controls::TableSort;
    use crate::theme;
    use crate::window::{Section, catalog_picker::CatalogContext};
    use gpui::{Entity, point, px, size};
    use gpui::{TestAppContext, VisualTestContext};
    use retro_fetcher::application::Session;
    use retro_fetcher::application::TorrentFile;
    use std::{fs, path::Path};

    fn offline_window(
        folder: &Path,
        cx: &mut TestAppContext,
    ) -> (Entity<FetcherWindow>, VisualTestContext) {
        cx.update(gpui_kit::init);
        let path = folder.join("preferences.json");
        let window = cx.open_window(size(px(1000.), px(680.)), move |window, cx| {
            FetcherWindow::with_catalog_browser_factory(
                theme::Preference::for_test(),
                Some(path),
                CatalogBrowser::initialize,
                window,
                cx,
            )
        });
        cx.run_until_parked();
        let view = window.root(cx).unwrap();
        (view, VisualTestContext::from_window(*window, cx))
    }

    #[gpui::test]
    fn offline_window_construction_does_not_refresh_catalog(cx: &mut TestAppContext) {
        let owned = tempfile::tempdir().unwrap();
        let (view, ref mut cx) = offline_window(owned.path(), cx);
        view.read_with(cx, |view, cx| {
            assert_eq!(view.status, "Ready");
            assert!(view.preferences_ready());
            assert!(!view.catalog_browser.read(cx).has_initial_tasks());
        });
    }

    // Open the same portable version-7 review the desktop accepts from disk.
    // Saved approvals retain the expected output size, but not piece estimates.
    fn saved_torrents(folder: &Path, targets: usize, companions: usize) -> Session {
        let hash = "a".repeat(40);
        let member = |index, name: &str| {
            format!(r#"{{"info_hash":"{hash}","index":{index},"path":"group/{name}","size":3}}"#)
        };
        let mut roms = Vec::new();
        let mut reviewed = Vec::new();
        for index in 0..targets {
            let name = format!("target-{index:04}.bin");
            let file = member(index, &name);
            roms.push(format!(
                r#"{{"name":"{name}","size":3,"hashes":{{"md5":"900150983cd24fb0d6963f7d28e17f72"}},"source":{{"bit_torrent":{file}}}}}"#
            ));
            reviewed.push(file);
        }
        let neighbors = (targets..targets + companions)
            .map(|index| member(index, &format!("neighbor-{index:04}.bin")))
            .collect::<Vec<_>>()
            .join(",");
        let path = folder.join("review.json");
        fs::write(&path, format!(
            r#"{{"schema_version":7,"catalog":{{"sha256":"{}","header":{{"name":"Synthetic catalog"}}}},
                "sets":[{{"name":"Synthetic set","roms":[{}]}}],
                "torrent_piece_review":{{"targets":[{}],"companions":[{}]}}}}"#,
            "b".repeat(64), roms.join(","), reviewed.join(","), neighbors,
        )).unwrap();
        Session::open_plan(&path).unwrap()
    }

    fn draw(cx: &mut VisualTestContext) {
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    fn click(selector: &'static str, cx: &mut VisualTestContext) {
        draw(cx);
        let bounds = cx.debug_bounds(selector).expect("control must be visible");
        cx.simulate_click(bounds.center(), Default::default());
        draw(cx);
    }

    #[gpui::test]
    fn plan_tabs_restore_catalog_row_and_file_page(cx: &mut TestAppContext) {
        let owned = tempfile::tempdir().unwrap();
        let (view, ref mut cx) = offline_window(owned.path(), cx);
        let first_session = saved_torrents(owned.path(), PAGE_SIZE + 60, 30);
        let dat = owned.path().join("other.dat");
        fs::write(&dat, r#"<datafile><game name="Other"><rom name="other.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/></game></datafile>"#).unwrap();
        let (first, second, table_id) = view.update(cx, |view, cx| {
            let first = view
                .catalog_document
                .admit_session(first_session, &mut view.session)
                .unwrap();
            let second = view
                .catalog_document
                .admit_session(Session::open_dat(&dat).unwrap(), &mut view.session)
                .unwrap();
            view.catalog_context =
                CatalogContext::from_document(&view.catalog_document, &view.preferences);
            view.section = Section::Plan;
            view.reset_review(cx);
            view.set_plan_filter(Some(CoverageFilter::Selected), cx);
            view.table.update(cx, |table, cx| {
                table.delegate_mut().sort = Some(TableSort {
                    column: 0,
                    descending: true,
                });
                cx.notify();
            });
            (first, second, view.table.entity_id())
        });
        cx.run_until_parked();
        view.update(cx, |view, cx| {
            view.page = 1;
            view.refresh_page(cx);
            view.table
                .update(cx, |table, cx| table.set_selected_row(25, cx));
        });
        draw(cx);
        view.update(cx, |view, cx| {
            view.table
                .read(cx)
                .vertical_scroll_handle
                .0
                .borrow()
                .base_handle
                .set_offset(point(px(0.), px(-620.)));
            cx.notify();
        });
        draw(cx);
        let row_offset = view.read_with(cx, |view, cx| {
            let table = view.table.read(cx);
            assert_eq!(
                table.delegate().rows[view.selected_row.unwrap()].index,
                Some(34)
            );
            table
                .vertical_scroll_handle
                .0
                .borrow()
                .base_handle
                .offset()
                .y
        });
        assert!(row_offset < px(-200.));
        click("plan-footer-torrent-files", cx);
        click("plan-companion-files", cx);
        click("plan-next-torrent-files", cx);
        click("plan-copy-first-path", cx);
        let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
        assert_eq!(copied.as_deref(), Some("group/neighbor-0272.bin"));
        click("plan-copy-first-hash", cx);
        let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
        assert_eq!(copied, Some("a".repeat(40)));
        view.update(cx, |view, cx| {
            view.torrent_files_scroll
                .set_offset(point(px(0.), px(-90.)));
            cx.notify();
        });
        draw(cx);
        let (files_page, files_offset) = view.read_with(cx, |view, _| {
            (
                view.torrent_review_page.unwrap(),
                view.torrent_files_scroll.offset().y,
            )
        });
        assert!(files_offset < px(-20.));
        for visit in 0..2 {
            if visit == 1 {
                view.update(cx, |view, cx| view.select_review_catalog(second, cx));
                cx.run_until_parked();
                view.read_with(cx, |view, _| {
                    assert_eq!(view.catalog_document.active_id(), Some(second));
                    assert!(view.plan_review_tab == PlanReviewTab::RomReview);
                    assert!(view.torrent_review_page.is_none());
                    assert!(
                        view.session
                            .as_ref()
                            .unwrap()
                            .torrent_batch_review()
                            .is_none()
                    );
                });
                view.update(cx, |view, cx| view.select_review_catalog(first, cx));
                cx.run_until_parked();
                draw(cx);
            }
            cx.update(|window, cx| {
                view.update(cx, |view, cx| {
                    assert!(view.plan_review_tab == PlanReviewTab::TorrentFiles);
                    view.select_plan_review_tab(PlanReviewTab::RomReview, window, cx);
                })
            });
            draw(cx);
            view.read_with(cx, |view, cx| {
                let table = view.table.read(cx);
                assert_eq!(view.table.entity_id(), table_id);
                assert_eq!(view.catalog_document.active_id(), Some(first));
                assert_eq!(
                    table.delegate().rows[view.selected_row.unwrap()].index,
                    Some(34)
                );
                assert!(view.plan_filter == Some(CoverageFilter::Selected));
                assert_eq!(
                    view.plan_sort,
                    Some(TableSort {
                        column: 0,
                        descending: true
                    })
                );
                assert_eq!(view.page, 1);
                let actual = table
                    .vertical_scroll_handle
                    .0
                    .borrow()
                    .base_handle
                    .offset()
                    .y;
                assert!((actual - row_offset).abs() <= px(1.));
            });
            click("plan-footer-torrent-files", cx);
            view.read_with(cx, |view, _| {
                assert_eq!(view.torrent_review_page, Some(files_page));
                assert!((view.torrent_files_scroll.offset().y - files_offset).abs() <= px(1.));
            });
        }
    }

    #[gpui::test]
    fn plan_tab_navigation_keeps_approved_torrent_scope(cx: &mut TestAppContext) {
        let owned = tempfile::tempdir().unwrap();
        let (view, ref mut cx) = offline_window(owned.path(), cx);
        let session = saved_torrents(owned.path(), 3, 2);
        let identities = |members: &[TorrentFile]| {
            members
                .iter()
                .map(|file| (file.info_hash.clone(), file.index, file.path.clone()))
                .collect::<Vec<_>>()
        };
        let before = session.torrent_batch_review().unwrap();
        let targets = identities(before.targets);
        let companions = identities(before.companions);
        let transfer = before.transfer_bytes;
        let output = before.output_bytes;
        assert_eq!((targets.len(), companions.len()), (3, 2));
        assert_eq!(transfer, None);
        assert_eq!(output, Some(9));
        view.update(cx, |view, cx| {
            view.section = Section::Plan;
            view.session = Some(session);
            view.reset_review(cx);
        });
        click("plan-rom-tab", cx);
        for (navigation, activate, tab) in [
            ("end", "space", PlanReviewTab::TorrentFiles),
            ("home", "enter", PlanReviewTab::RomReview),
            ("right", "enter", PlanReviewTab::TorrentFiles),
        ] {
            cx.simulate_keystrokes(navigation);
            draw(cx);
            view.read_with(cx, |view, _| assert_ne!(view.plan_review_tab, tab));
            let focused_tab = cx.update(|window, cx| window.focused(cx).unwrap());
            cx.simulate_keystrokes(activate);
            // GPUI generates the tab's activation click on key release.
            cx.simulate_event(gpui::KeyUpEvent {
                keystroke: gpui::Keystroke::parse(activate).unwrap(),
            });
            draw(cx);
            cx.update(|window, _| assert!(focused_tab.is_focused(window)));
            view.read_with(cx, |view, _| {
                assert_eq!(view.plan_review_tab, tab);
                let after = view
                    .session
                    .as_ref()
                    .unwrap()
                    .torrent_batch_review()
                    .unwrap();
                assert_eq!(identities(after.targets), targets);
                assert_eq!(identities(after.companions), companions);
                assert_eq!(after.transfer_bytes, transfer);
                assert_eq!(after.output_bytes, output);
                assert!(
                    after
                        .companions
                        .iter()
                        .all(|file| !after.targets.contains(file))
                );
            });
        }
        cx.simulate_keystrokes("tab");
        draw(cx);
        cx.update(|window, cx| {
            assert!(
                view.read(cx)
                    .plan_focus
                    .file_groups
                    .for_page(view.read(cx).torrent_review_page.unwrap())
                    .is_focused(window)
            )
        });
    }
    // The platform runs next-frame callbacks before drawing. Deferred effects
    // from the render are flushed after the window update returns.
    fn frame(cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
    }

    fn activate_control(selector: &'static str, cx: &mut VisualTestContext) {
        let bounds = cx.debug_bounds(selector).expect("control must be visible");
        cx.simulate_click(bounds.center(), Default::default());
        frame(cx);
    }

    fn plan_with_torrents(
        folder: &Path,
        cx: &mut TestAppContext,
    ) -> (Entity<FetcherWindow>, VisualTestContext) {
        let (view, mut visual) = offline_window(folder, cx);
        view.update(&mut visual, |view, cx| {
            view.session = Some(saved_torrents(folder, 3, 2));
            view.section = Section::Plan;
            view.legacy_workspace = true;
            view.reset_review(cx);
        });
        frame(&mut visual);
        (view, visual)
    }

    #[gpui::test]
    fn plan_tab_rom_header_tracks_rendered_cells_on_resize(cx: &mut TestAppContext) {
        let owned = tempfile::tempdir().unwrap();
        let (_view, ref mut cx) = plan_with_torrents(owned.path(), cx);
        let mut previous = None;
        for width in [1000., 1280., 1000., 1280.] {
            cx.simulate_resize(size(px(width), px(680.)));
            // Read the last frame requested by the application. An extra forced
            // draw would let a stale header catch up to the virtualized rows.
            cx.run_until_parked();
            let header = cx
                .debug_bounds("plan-size-header")
                .expect("visible Size heading");
            let cell = cx
                .debug_bounds("plan-size-first-cell")
                .expect("visible Size cell");
            assert!(
                (header.origin.x - cell.origin.x).abs() <= px(1.),
                "at width {width}, Size heading {header:?} must start above its cell {cell:?}"
            );
            if let Some((previous_width, previous_x)) = previous {
                assert_eq!(
                    cell.origin.x - previous_x,
                    px(width - previous_width),
                    "the flexible Set / ROM column must absorb the viewport width change"
                );
            }
            previous = Some((width, cell.origin.x));
        }
    }

    #[gpui::test]
    fn plan_tab_footer_enters_newly_mounted_files(cx: &mut TestAppContext) {
        let owned = tempfile::tempdir().unwrap();
        let (view, ref mut cx) = plan_with_torrents(owned.path(), cx);
        activate_control("plan-footer-torrent-files", cx);
        cx.update(|window, cx| {
            let view = view.read(cx);
            assert_eq!(view.plan_review_tab, PlanReviewTab::TorrentFiles);
            assert!(
                view.plan_focus.roots[1].contains_focused(window, cx),
                "the first footer jump must put focus inside the newly mounted file panel"
            );
        });
    }

    #[gpui::test]
    fn plan_tab_download_back_restores_the_review_panel(cx: &mut TestAppContext) {
        let owned = tempfile::tempdir().unwrap();
        let (view, ref mut cx) = plan_with_torrents(owned.path(), cx);
        activate_control("plan-review-download", cx);
        assert!(view.read_with(cx, |view, _| view.plan_stage == PlanStage::Download));
        activate_control("plan-back-from-download", cx);
        cx.update(|window, cx| {
            let view = view.read(cx);
            assert!(view.plan_stage == PlanStage::Review);
            assert!(
                view.plan_focus.roots[0].contains_focused(window, cx),
                "returning from Download must put focus in the mounted ROM panel"
            );
        });
    }

    #[gpui::test]
    fn plan_tab_file_group_activation_keeps_the_keyboard_target(cx: &mut TestAppContext) {
        let owned = tempfile::tempdir().unwrap();
        let (view, ref mut cx) = plan_with_torrents(owned.path(), cx);
        click("plan-files-tab", cx);
        cx.simulate_keystrokes("tab");
        frame(cx);
        let targets = view.read_with(cx, |view, _| view.torrent_review_page.unwrap());
        for (forward, key) in [(true, "enter"), (false, "space")] {
            let focused = cx.update(|window, cx| {
                if forward {
                    window.focus_next(cx);
                } else {
                    window.focus_prev(cx);
                }
                window.focused(cx).unwrap()
            });
            frame(cx);
            cx.simulate_keystrokes(key);
            cx.simulate_event(gpui::KeyUpEvent {
                keystroke: gpui::Keystroke::parse(key).unwrap(),
            });
            frame(cx);
            cx.update(|window, cx| {
                assert_eq!(view.read(cx).torrent_review_page == Some(targets), !forward);
                assert!(
                    focused.is_focused(window) && focused.is_rendered(window),
                    "activating a file group must retain its own mounted focus handle"
                );
            });
        }
    }

    #[gpui::test]
    fn plan_tab_jump_yields_to_changed_focus_or_catalog(cx: &mut TestAppContext) {
        let owned = tempfile::tempdir().unwrap();
        let (view, ref mut cx) = plan_with_torrents(owned.path(), cx);
        let dat = owned.path().join("second.dat");
        fs::write(&dat, r#"<datafile><game name="Other"><rom name="other.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/></game></datafile>"#).unwrap();
        let other = view.update(cx, |view, cx| {
            let id = view
                .catalog_document
                .admit_session(Session::open_dat(&dat).unwrap(), &mut view.session)
                .unwrap();
            view.catalog_context =
                CatalogContext::from_document(&view.catalog_document, &view.preferences);
            cx.notify();
            id
        });
        frame(cx);
        click("plan-files-tab", cx);
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                super::torrent_review::reveal_files(view, window, cx);
                view.plan_focus.catalog_info.focus(window, cx);
            })
        });
        frame(cx);
        cx.update(|window, cx| assert!(view.read(cx).plan_focus.catalog_info.is_focused(window)));

        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                super::torrent_review::reveal_files(view, window, cx);
                view.catalog_document
                    .select_catalog(other, &mut view.session)
                    .unwrap();
                view.catalog_context =
                    CatalogContext::from_document(&view.catalog_document, &view.preferences);
                view.update_review_rows(cx);
            })
        });
        frame(cx);
        cx.update(|window, cx| {
            assert_eq!(view.read(cx).catalog_document.active_id(), Some(other));
            assert!(
                view.read(cx).plan_focus.catalog_info.is_focused(window),
                "a queued jump must not move focus into a different catalog"
            );
        });
    }
}
