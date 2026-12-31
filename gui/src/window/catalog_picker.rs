//! Native mirror admission and catalog-qualified review context.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use super::DiscoveryScope;
use gpui_base::StyledExt;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::DiscoveryProgress;
use retro_fetcher::application::{
    BatchEstimate, BatchSelection, BatchSummary, CatalogId, PartialRestartReview, Session,
    SourcePreferences, SourceReadiness,
};

use super::batch::count_label;
use super::handoff::HandoffReview;
use super::plan_flow::{PlanReviewTab, PlanStage};
use super::plan_overview::{PlanOverview, plan_card, readiness_summary};
use super::presentation::grouped;
use super::recovery::WorkspaceReview;
use super::sharing::SharingPayload;
use super::torrent_activity;
use super::torrent_review::TorrentReviewPage;
use super::{FetcherWindow, Section, Work};
use crate::activity::{DownloadActivity, RunLog};
use crate::catalog_browser::BrowserEvent;
use crate::catalog_document::CatalogDocument;
use crate::review::{CoverageFilter, display_text};
use crate::table_controls::AccessibleMenu;

/// A cheap presentation snapshot. The authoritative draft may be on a worker;
/// repainting never scans its potentially 500,000 metadata records.
#[derive(Default)]
pub(super) struct CatalogContext {
    pub(super) catalogs: Vec<CatalogContextRow>,
    pub(super) can_start_download: bool,
    selection: BatchSelection,
    summary: BatchSummary,
    preferences: Option<SourcePreferences>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum ContextChange {
    Selection,
    Readiness,
}

pub(super) struct CatalogContextRow {
    id: CatalogId,
    title: String,
    origin: String,
    readiness: SourceReadiness,
    remaining_discovery: bool,
    region: &'static str,
}

impl CatalogContext {
    pub(super) fn from_document(
        document: &CatalogDocument,
        preferences: &SourcePreferences,
    ) -> Self {
        let catalogs: Vec<_> = document
            .batch()
            .catalogs()
            .iter()
            .map(|catalog| {
                let session = catalog.session();
                let (name, version) = session.catalog_header();
                let origin = catalog
                    .mirror_offer()
                    .map(|offer| {
                        format!(
                            "{} · {} · mirror version {}",
                            offer.identity().provider(),
                            offer.identity().system(),
                            offer.version()
                        )
                    })
                    .unwrap_or_else(|| {
                        format!(
                            "Local or saved catalog · {}",
                            version.unwrap_or("No version")
                        )
                    });
                CatalogContextRow {
                    id: catalog.id(),
                    title: name.unwrap_or("Untitled catalog").to_owned(),
                    origin,
                    readiness: session.source_readiness(preferences),
                    remaining_discovery: session.has_remaining_discovery(),
                    region: session
                        .region()
                        .map_or("All regions", |region| region.label()),
                }
            })
            .collect();
        // Readiness includes current source preferences and pending checks;
        // a saved proposal alone cannot advertise an eligible download.
        let can_start_download = catalogs.iter().any(|catalog| catalog.readiness.ready > 0);
        Self {
            catalogs,
            can_start_download,
            selection: document.selection(),
            summary: document.summary(),
            preferences: Some(preferences.clone()),
        }
    }

    pub(super) fn remaining_catalogs(&self) -> usize {
        self.catalogs
            .iter()
            .filter(|catalog| catalog.remaining_discovery)
            .count()
    }

    pub(super) fn remaining_search_count(&self) -> usize {
        self.catalogs
            .iter()
            .map(|catalog| catalog.readiness.remaining_discovery())
            .sum()
    }

    pub(super) fn sidebar_plan_context(
        &self,
        active_ready: usize,
        active_title: Option<SharedString>,
    ) -> (usize, Option<SharedString>) {
        // All keeps a single editor attached for later catalog navigation.
        // Present its combined snapshot and explicit scope in the sidebar.
        if !self.catalogs.is_empty() && self.selection == BatchSelection::All {
            (
                self.ready_sources(),
                Some(format!("All catalogs · {}", grouped(self.catalogs.len())).into()),
            )
        } else {
            (active_ready, active_title)
        }
    }

    pub(super) fn ready_sources(&self) -> usize {
        self.catalogs
            .iter()
            .map(|catalog| catalog.readiness.ready)
            .sum()
    }

    pub(super) fn review_download_guidance(&self) -> String {
        let ready_catalogs = self
            .catalogs
            .iter()
            .filter(|catalog| catalog.readiness.ready > 0)
            .count();
        format!(
            "Review {} from {}. Components without reviewed sources stay outside this download.",
            count_label(self.ready_sources(), "ready file", "ready files"),
            count_label(ready_catalogs, "catalog", "catalogs"),
        )
    }

    pub(super) fn remaining_catalogs_status(&self) -> String {
        match self.remaining_catalogs() {
            0 => "No catalogs have rows left to search".into(),
            1 => "1 catalog still has rows to search".into(),
            count => format!("{} catalogs still have rows to search", grouped(count)),
        }
    }

    pub(super) fn discovery_status(&self, id: Option<CatalogId>) -> String {
        self.catalogs
            .iter()
            .find(|catalog| Some(catalog.id) == id)
            .map_or_else(
                || "Search finished. Review the source results.".into(),
                |catalog| {
                    let next = if catalog.readiness.remaining_discovery() > 0 {
                        "Continue discovery for unchecked or deferred rows."
                    } else if catalog.readiness.source_review + catalog.readiness.needs_review > 0 {
                        "Review the remaining source issues."
                    } else if catalog.readiness.no_match > 0 {
                        "Rows without a match remain outside the download."
                    } else if catalog.readiness.ready > 0 {
                        "Review the selected download."
                    } else {
                        "No files are selected for download."
                    };
                    format!(
                        "{} · Search finished · {}. {next}",
                        display_text(&catalog.title),
                        readiness_summary(catalog.readiness)
                    )
                },
            )
    }

    fn source_review_target(&self, active: Option<CatalogId>) -> Option<CatalogId> {
        match self.selection {
            BatchSelection::Catalog(id) => Some(id),
            BatchSelection::All => {
                active.or_else(|| self.catalogs.first().map(|catalog| catalog.id))
            }
        }
    }
}

/// Session review controls and workspace evidence belong to their catalog.
/// Parking them never touches the workspace or any verified output file.
pub(super) struct CatalogReviewState {
    document_path: Option<PathBuf>,
    document_title: Option<SharedString>,
    saved_plan_path: Option<PathBuf>,
    document_input: String,
    workspace: String,
    resume_workspace: Option<PathBuf>,
    last_download_workspace: Option<PathBuf>,
    workspace_review: Option<WorkspaceReview>,
    restart_review: Option<PartialRestartReview>,
    handoff: Option<HandoffReview>,
    workspace_error: Option<(Option<PathBuf>, String)>,
    catalog_selection: Vec<String>,
    dismissed_catalog_items: HashSet<String>,
    last_discovery_scope: Option<DiscoveryScope>,
    selected_component: Option<usize>,
    comparison_open: bool,
    estimate: Option<BatchEstimate>,
    plan_overview: Option<PlanOverview>,
    plan_filter: Option<CoverageFilter>,
    plan_sort: Option<crate::table_controls::TableSort>,
    show_size_distribution: bool,
    show_rom_details: bool,
    show_dat_hashes: bool,
    plan_review_tab: PlanReviewTab,
    panel_focus: [Option<WeakFocusHandle>; 2],
    table_offset: Point<Pixels>,
    plan_offset: Point<Pixels>,
    detail_offset: Point<Pixels>,
    torrent_offset: Point<Pixels>,
    torrent_review_page: Option<TorrentReviewPage>,
    page: usize,
    row_count: usize,
    reviewed_sharing: Vec<SharingPayload>,
    download_only: bool,
    give_back_dismissed: bool,
    activity: Vec<String>,
    activity_revision: u64,
    discovery_progress: DiscoveryProgress,
    discovery_catalog: Option<Arc<str>>,
    download_activity: Option<DownloadActivity>,
    torrent_activity_selection: torrent_activity::Selection,
    show_activity_log: bool,
    show_download_results: bool,
    discovery_log: Option<RunLog>,
    activity_filter: Option<&'static str>,
    error: Option<String>,
}

impl FetcherWindow {
    pub(super) fn refresh_catalog_readiness(&mut self, cx: &mut Context<Self>) {
        // A worker can still return an older snapshot even when the displayed
        // preferences currently match. Recheck only after it returns the draft.
        if self.busy() {
            if self._catalog_readiness_subscription.is_none() {
                self._catalog_readiness_subscription = Some(cx.observe_self(|this, cx| {
                    if !this.busy() {
                        this.refresh_catalog_readiness(cx);
                    }
                }));
            }
            return;
        }
        self._catalog_readiness_subscription = None;
        if !self.catalog_context.catalogs.is_empty()
            && self.catalog_context.preferences.as_ref() != Some(&self.preferences)
        {
            self.update_catalog_context(
                self.catalog_document.selection(),
                ContextChange::Readiness,
                cx,
            );
        }
    }

    /// Return to source review without changing the batch or an approved run.
    pub(super) fn review_batch_sources(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.section = Section::Plan;
        self.plan_stage = PlanStage::Review;
        self.error = None;
        if self.catalogs_overview_visible()
            && let Some(id) = self
                .catalog_context
                .source_review_target(self.catalog_document.active_id())
        {
            self.select_review_catalog(id, cx);
            return;
        }
        self.status = "Find or review sources for this catalog before downloading.".into();
        cx.notify();
    }

    pub(super) fn require_selected_catalog(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.catalogs_overview_visible() {
            return true;
        }
        self.set_workflow_error("Select a catalog in Plan before running this action.".into());
        self.section = Section::Plan;
        cx.notify();
        false
    }

    pub(super) fn open_catalog_browser(&mut self, cx: &mut Context<Self>) {
        self.sync_catalog_browser(cx);
        self.section = Section::BrowseCatalogs;
        cx.notify();
    }

    pub(super) fn sync_catalog_browser(&mut self, cx: &mut Context<Self>) {
        let blocker = if self.work.is_some() || self.picker_open {
            Some("Finish the current plan operation before adding catalogs.".to_owned())
        } else if self
            .session
            .as_ref()
            .is_some_and(Session::is_archive_download)
        {
            Some("Open a DAT or saved DAT plan before adding mirror catalogs.".to_owned())
        } else {
            None
        };
        let loaded = self
            .catalog_context
            .catalogs
            .iter()
            .map(|catalog| catalog.id.to_string())
            .collect();
        self.catalog_browser.update(cx, |browser, cx| {
            browser.set_admission_blocker(blocker, cx);
            browser.set_loaded_catalogs(loaded, cx);
        });
    }

    pub(super) fn handle_catalog_browser_event(
        &mut self,
        event: &BrowserEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            BrowserEvent::AddRequested => {
                if self.busy()
                    || self
                        .session
                        .as_ref()
                        .is_some_and(Session::is_archive_download)
                {
                    self.sync_catalog_browser(cx);
                    return;
                }
                self.catalog_import_started_empty =
                    self.session.is_none() && self.catalog_document.batch().catalogs().is_empty();
                self.catalog_importing = true;
                self.catalog_browser
                    .update(cx, |browser, cx| browser.start_import(cx));
            }
            BrowserEvent::VerifiedReady => self.admit_next_catalog(cx),
            BrowserEvent::ImportFinished => {
                self.catalog_importing = false;
                let show_all =
                    self.catalog_import_started_empty && self.catalog_context.catalogs.len() > 1;
                self.catalog_import_started_empty = false;
                self.sync_catalog_browser(cx);
                if show_all {
                    self.select_all_catalogs(cx);
                }
            }
            BrowserEvent::OpenPlan => {
                self.section = Section::Plan;
            }
        }
        cx.notify();
    }

    fn admit_next_catalog(&mut self, cx: &mut Context<Self>) {
        let Some((token, verified)) = self
            .catalog_browser
            .update(cx, |browser, _| browser.take_verified())
        else {
            return;
        };
        if !self.catalog_importing || self.work.is_some() || self.picker_open {
            self.catalog_browser.update(cx, |browser, cx| {
                browser.finish_admission(
                    token,
                    Err("The plan changed before admission. Retry this pick.".into()),
                    cx,
                );
            });
            return;
        }
        // Parsing, aggregate validation and metadata copying stay off the UI thread.
        // The import flag prevents replacement or catalog edits until this returns.
        let mut document = std::mem::take(&mut self.catalog_document);
        let mut session = self.session.take();
        let first = session.is_none();
        let preferences = self.preferences.clone();
        let job = cx.background_spawn(async move {
            let result = document
                .admit_verified(verified, &mut session)
                .map(|_| ())
                .map_err(|error| error.to_string());
            let presentation = if first {
                session.as_ref().map(|session| {
                    (
                        session.estimate(),
                        session.review_rows().count(),
                        session.catalog_header().0.map(str::to_owned),
                    )
                })
            } else {
                None
            };
            let context = CatalogContext::from_document(&document, &preferences);
            (document, context, session, result, presentation)
        });
        self._catalog_admission_task = Some(cx.spawn(async move |this, cx| {
            let (document, context, session, result, presentation) = job.await;
            let _ = this.update(cx, |this, cx| {
                this.catalog_document = document;
                this.catalog_context = context;
                this.session = session;
                if let Some((estimate, count, title)) = presentation {
                    this.estimate = Some(estimate);
                    this.row_count = count;
                    this.document_title = title.as_deref().map(display_text);
                    this.update_plan_overview();
                    this.refresh_page(cx);
                }
                if result.is_ok() {
                    this.legacy_workspace = false;
                    this.invalidate_batch_review(
                        "The catalogs changed. Review the updated download batch.".into(),
                    );
                    this.plan_stage = super::plan_flow::PlanStage::Review;
                    this.batch_sharing_page = None;
                    this.status = format!(
                        "{} in plan",
                        count_label(this.catalog_context.catalogs.len(), "catalog", "catalogs")
                    );
                }
                this.sync_catalog_browser(cx);
                this.catalog_browser.update(cx, |browser, cx| {
                    browser.finish_admission(token, result, cx)
                });
                cx.notify();
            });
        }));
    }

    pub(super) fn catalogs_overview_visible(&self) -> bool {
        !self.catalog_context.catalogs.is_empty()
            && self.catalog_context.selection == BatchSelection::All
    }

    pub(super) fn select_review_catalog(&mut self, id: CatalogId, cx: &mut Context<Self>) {
        self.select_catalog_context(BatchSelection::Catalog(id), cx);
    }

    fn select_all_catalogs(&mut self, cx: &mut Context<Self>) {
        self.select_catalog_context(BatchSelection::All, cx);
    }

    fn select_catalog_context(&mut self, selection: BatchSelection, cx: &mut Context<Self>) {
        self.update_catalog_context(selection, ContextChange::Selection, cx);
    }

    fn update_catalog_context(
        &mut self,
        selection: BatchSelection,
        change: ContextChange,
        cx: &mut Context<Self>,
    ) {
        if self.busy() {
            return;
        }
        let destination = if self.section == Section::BrowseCatalogs {
            Section::Plan
        } else {
            self.section
        };
        let previous = self.catalog_document.active_id();
        let mut document = std::mem::take(&mut self.catalog_document);
        let mut session = self.session.take();
        let output = self.begin(Work::UpdateCatalogContext(change), cx);
        let preferences = self.preferences.clone();
        let job = cx.background_spawn(async move {
            let result = match selection {
                BatchSelection::All => document.select_all(&mut session),
                BatchSelection::Catalog(id) => document.select_catalog(id, &mut session),
            };
            let context = CatalogContext::from_document(&document, &preferences);
            (document, context, session, result)
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let (document, context, session, result) = job.await;
            let _ = this.update(cx, |this, cx| {
                this.catalog_document = document;
                this.catalog_context = context;
                this.session = session;
                let _ = this.finish(&output);
                match result {
                    Ok(()) => {
                        let next = this.catalog_document.active_id();
                        let mut restored_component = None;
                        if previous != next {
                            if let Some(previous) = previous {
                                let view = this.take_catalog_view(cx);
                                this.catalog_views.insert(previous, view);
                            }
                            if let Some(view) = next.and_then(|id| this.catalog_views.remove(&id)) {
                                restored_component = view.selected_component;
                                this.restore_catalog_view(view, cx);
                            } else {
                                this.clear_catalog_view(cx);
                            }
                        }
                        if change == ContextChange::Selection {
                            this.section = destination;
                        }
                        this.update_sharing_review();
                        this.update_review_rows(cx);
                        if previous != next {
                            let selected = restored_component.and_then(|component| {
                                this.table.read(cx).delegate().rows.iter().position(|row| row.index == Some(component))
                            });
                            this.selected_row = selected;
                            this.table.update(cx, |table, cx| {
                                if let Some(row) = selected { table.set_selected_row(row, cx); }
                                else { table.clear_selection(cx); }
                            });
                        }
                        // Metadata refreshes retain the user's navigation and current status.
                        if change == ContextChange::Selection {
                            this.status = match selection {
                                BatchSelection::All => "All catalogs. Select a catalog to review its sources.",
                                BatchSelection::Catalog(_) => "Catalog selected. Discovery applies here; download reviews the complete plan.",
                            }.into();
                        }
                    }
                    Err(error) => {
                        this.set_workflow_error(error.to_string());
                        this.estimate = this.session.as_ref().map(Session::estimate);
                        this.update_review_rows(cx);
                    }
                }
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
    }

    pub(super) fn render_catalog_context(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let catalogs = &self.catalog_context.catalogs;
        let count = catalogs.len();
        let all = self.catalogs_overview_visible();
        let selection = self.catalog_context.selection;
        let label = if all {
            format!("Choose catalog · All ({count})")
        } else {
            "Change catalog".to_owned()
        };
        let selected = catalogs
            .iter()
            .find(|catalog| selection == BatchSelection::Catalog(catalog.id))
            .map(|catalog| display_text(&catalog.title));
        let owner = cx.weak_entity();
        v_flex()
            .flex_shrink_0()
            .when(count > 0, |area| {
                area.px_4()
                    .py_2()
                    .gap_1()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        h_flex()
                            .gap_2()
                            .justify_between()
                            .child(AccessibleMenu::new(
                                "catalog-review-menu",
                                Button::new("catalog-review-choice")
                                    .label(label)
                                    .small()
                                    .disabled(self.busy())
                                    .accessibility_label(format!(
                                        "Choose catalog. Current scope is {}",
                                        selected.as_deref().unwrap_or("all catalogs"),
                                    )),
                                move |menu, _, cx| {
                                    let Some(view) = owner.upgrade() else { return menu; };
                                    let catalogs = &view.read(cx).catalog_context.catalogs;
                                    let all_owner = owner.clone();
                                    let menu = menu.scrollable(true).item(
                                        PopupMenuItem::new("All catalogs")
                                            .checked(all)
                                            .on_click(move |_, _, cx| {
                                                let _ = all_owner.update(cx, |view, cx| {
                                                    view.select_all_catalogs(cx)
                                                });
                                            }),
                                    );
                                    catalogs.iter().fold(menu, |menu, catalog| {
                                        let owner = owner.clone();
                                        let id = catalog.id;
                                        let label = format!("{} · {}", display_text(&catalog.title), display_text(&catalog.origin));
                                        menu.item(PopupMenuItem::new(label)
                                            .checked(selection == BatchSelection::Catalog(id))
                                            .on_click(move |_, _, cx| {
                                                let _ = owner.update(cx, |view, cx| {
                                                    view.select_review_catalog(id, cx)
                                                });
                                            }))
                                    })
                                },
                            ))
                            .when_some(selected, |row, title| {
                                row.child(div().id("catalog-scope-title").min_w_0().flex_1()
                                    .text_sm().truncate().text_ellipsis_middle()
                                    .tooltip(super::document::full_text_tooltip(title.clone()))
                                    .child(title))
                            })
                            .child(
                                Button::new("plan-add-mirror-catalogs")
                                    .label("Browse catalogs")
                                    .small()
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.open_catalog_browser(cx)),
                                    ),
                            ),
                    )
                    .when(count > 1 && !all, |area| {
                        area.child(div().text_xs().text_color(cx.theme().muted_foreground)
                .child("Discovery applies to the selected catalog. Download reviews every catalog in the plan."))
                    })
            })
            .when(count > 0 && all && !matches!(self.section, Section::Activity | Section::Catalog), |area| {
                area.child(
                    div()
                        .px_4()
                        .pb_2()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(
                            "Select a catalog to review its sources, transfers and verified files.",
                        ),
                )
            })
    }

    pub(super) fn render_catalog_overview(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let summary = self.catalog_context.summary;
        v_flex()
            .p_4()
            .pr_6()
            .gap_3()
            .min_w_0()
            .when_some(self.render_continuation_notice(cx), |view, notice| view.child(notice))
            .child(
                div()
                    .text_size(px(28.))
                    .font_bold()
                    .child("Catalogs in your plan"),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!(
                            "{} · {} of {} included files ready with sources · {} skipped",
                            count_label(summary.catalogs, "catalog", "catalogs"), grouped(self.catalog_context.ready_sources()), grouped(summary.components.saturating_sub(summary.skipped)), grouped(summary.skipped),
                    )),
            )
            .child(
                div()
                    .text_sm()
                    .child("Source selections belong to the plan. Verification applies to a specific download folder."),
            )
            .when(self.catalog_context.remaining_catalogs() > 0, |view| {
                view.child(h_flex().gap_2().flex_wrap()
                    .child(div().text_sm().flex_1().min_w_0().child(format!(
                        "{}.", self.catalog_context.remaining_catalogs_status(),
                    )))
                    // Without a ready selection the sticky action offers this search.
                    .when(self.catalog_context.can_start_download || !self.preferences.has_configured_discovery(), |row| {
                        row.child(Button::new("find-remaining-catalog-sources")
                            .label("Find remaining sources")
                            .disabled(self.busy() || !self.preferences_ready())
                            .on_click(cx.listener(|this, _, _, cx| this.find_remaining_sources(None, cx))))
                    }))
            })
            .children(self.catalog_context.catalogs.iter().map(|catalog| {
                let id = catalog.id;
                let title = display_text(&catalog.title);
                let origin = display_text(&catalog.origin);
                h_flex()
                    .gap_3()
                    .p_3()
                    .min_w_0()
                    .bg(plan_card(cx))
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().font_semibold().truncate().child(title.clone()))
                            .child(
                                div()
                                    .text_xs()
                                    .truncate()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(origin),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .child(format!("{} · {}", catalog.region, count_label(catalog.readiness.components, "component", "components"))),
                            )
                            .child(div().text_xs().child(readiness_summary(catalog.readiness))),
                    )
                    .when(catalog.remaining_discovery, |view| view.child(
                        Button::new(SharedString::from(format!("find-catalog-{id}")))
                            .label(if catalog.readiness.deferred > 0 { "Continue search" } else { "Find sources" })
                            .small()
                            .accessibility_label(format!("Find remaining sources for {title}"))
                            .disabled(self.busy() || !self.preferences_ready())
                            .on_click(cx.listener(move |this, _, _, cx| this.find_remaining_sources(Some(id), cx)))
                    ))
                    .child(
                        Button::new(SharedString::from(format!("review-catalog-{id}")))
                            .label("Review")
                            .accessibility_label(format!("Review {title}"))
                            .disabled(self.busy())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_review_catalog(id, cx)
                            })),
                    )
            }))
    }

    pub(super) fn set_catalog_workspace(&mut self, value: String, cx: &mut Context<Self>) {
        let window = self.window;
        let _ = window.update(cx, |_, window, cx| {
            self.workspace
                .update(cx, |input, cx| input.set_value(value, window, cx));
        });
    }

    pub(super) fn set_catalog_document_input(&mut self, value: String, cx: &mut Context<Self>) {
        let window = self.window;
        let _ = window.update(cx, |_, window, cx| {
            self.document
                .update(cx, |input, cx| input.set_value(value, window, cx));
        });
        self.recent_dat_choice = None;
    }

    fn take_catalog_view(&mut self, cx: &App) -> CatalogReviewState {
        CatalogReviewState {
            document_path: self.document_path.take(),
            document_title: self.document_title.take(),
            saved_plan_path: self.saved_plan_path.take(),
            workspace: self.workspace.read(cx).value().to_string(),
            document_input: self.document.read(cx).value().to_string(),
            resume_workspace: self.resume_workspace.take(),
            last_download_workspace: self.last_download_workspace.take(),
            workspace_review: self.workspace_review.take(),
            restart_review: self.restart_review.take(),
            handoff: self.handoff.take(),
            workspace_error: self.workspace_error.take(),
            catalog_selection: std::mem::take(&mut self.catalog_selection),
            dismissed_catalog_items: std::mem::take(&mut self.dismissed_catalog_items),
            last_discovery_scope: self.last_discovery_scope.take(),
            selected_component: self
                .selected_row
                .and_then(|row| self.table.read(cx).delegate().rows.get(row))
                .and_then(|row| row.index),
            comparison_open: self.comparison_open,
            estimate: self.estimate.take(),
            plan_overview: self.plan_overview.take(),
            plan_filter: self.plan_filter.take(),
            plan_sort: self.plan_sort,
            show_size_distribution: self.show_size_distribution,
            show_rom_details: self.show_rom_details,
            show_dat_hashes: self.show_dat_hashes,
            plan_review_tab: self.plan_review_tab,
            panel_focus: std::mem::take(&mut self.plan_focus.anchors),
            table_offset: self
                .table
                .read(cx)
                .vertical_scroll_handle
                .0
                .borrow()
                .base_handle
                .offset(),
            plan_offset: self.plan_scroll.offset(),
            detail_offset: self.row_details_scroll.offset(),
            torrent_offset: self.torrent_files_scroll.offset(),
            torrent_review_page: self.torrent_review_page.take(),
            page: self.page,
            row_count: self.row_count,
            reviewed_sharing: std::mem::take(&mut self.reviewed_sharing),
            download_only: self.download_only,
            give_back_dismissed: self.give_back_dismissed,
            activity: std::mem::take(&mut self.activity),
            activity_revision: self.activity_revision,
            discovery_progress: self.discovery_progress,
            discovery_catalog: self.discovery_catalog.take(),
            download_activity: self.download_activity.take(),
            torrent_activity_selection: std::mem::take(&mut self.torrent_activity_selection),
            show_activity_log: self.show_activity_log,
            show_download_results: self.show_download_results,
            discovery_log: self.discovery_log.take(),
            activity_filter: self.activity_filter.take(),
            error: self.error.take(),
        }
    }

    fn restore_catalog_view(&mut self, view: CatalogReviewState, cx: &mut Context<Self>) {
        self.set_catalog_workspace(view.workspace, cx);
        self.set_catalog_document_input(view.document_input, cx);
        self.document_path = view.document_path;
        self.document_title = view.document_title;
        self.saved_plan_path = view.saved_plan_path;
        self.resume_workspace = view.resume_workspace;
        self.last_download_workspace = view.last_download_workspace;
        self.workspace_review = view.workspace_review;
        self.restart_review = view.restart_review;
        self.handoff = view.handoff;
        self.workspace_error = view.workspace_error;
        self.catalog_selection = view.catalog_selection;
        self.dismissed_catalog_items = view.dismissed_catalog_items;
        self.last_discovery_scope = view.last_discovery_scope;
        self.selected_row = None;
        self.comparison_open = view.comparison_open;
        self.estimate = view.estimate;
        self.plan_overview = view.plan_overview;
        self.plan_filter = view.plan_filter;
        self.plan_sort = view.plan_sort;
        self.table.update(cx, |table, cx| {
            table
                .vertical_scroll_handle
                .0
                .borrow()
                .base_handle
                .set_offset(view.table_offset);
            table.delegate_mut().sort = view.plan_sort;
            cx.notify();
        });
        self.show_size_distribution = view.show_size_distribution;
        self.show_rom_details = view.show_rom_details;
        self.show_dat_hashes = view.show_dat_hashes;
        self.plan_review_tab = view.plan_review_tab;
        self.plan_focus.anchors = view.panel_focus;
        self.plan_scroll.set_offset(view.plan_offset);
        self.row_details_scroll.set_offset(view.detail_offset);
        self.torrent_files_scroll.set_offset(view.torrent_offset);
        self.torrent_review_page = view.torrent_review_page;
        self.page = view.page;
        self.row_count = view.row_count;
        self.reviewed_sharing = view.reviewed_sharing;
        self.download_only = view.download_only;
        self.give_back_dismissed = view.give_back_dismissed;
        self.activity = view.activity;
        self.activity_revision = view.activity_revision;
        self.discovery_progress = view.discovery_progress;
        self.discovery_catalog = view.discovery_catalog;
        self.download_activity = view.download_activity;
        self.torrent_activity_selection = view.torrent_activity_selection;
        self.show_activity_log = view.show_activity_log;
        self.show_download_results = view.show_download_results;
        self.discovery_log = view.discovery_log;
        self.activity_filter = view.activity_filter;
        self.error = view.error;
    }

    pub(super) fn clear_catalog_view(&mut self, cx: &mut Context<Self>) {
        self.set_catalog_workspace(String::new(), cx);
        self.set_catalog_document_input(String::new(), cx);
        self.document_path = None;
        self.saved_plan_path = None;
        self.document_title = self
            .session
            .as_ref()
            .and_then(|session| session.catalog_header().0)
            .map(display_text);
        self.resume_workspace = None;
        self.last_download_workspace = None;
        self.clear_workspace_review();
        self.handoff = None;
        self.workspace_error = None;
        self.catalog_selection.clear();
        self.dismissed_catalog_items.clear();
        self.last_discovery_scope = None;
        self.selected_row = None;
        self.comparison_open = false;
        self.plan_filter = None;
        self.plan_sort = None;
        self.table.update(cx, |table, cx| {
            table
                .vertical_scroll_handle
                .0
                .borrow()
                .base_handle
                .set_offset(Point::default());
            table.delegate_mut().sort = None;
            cx.notify();
        });
        self.reset_plan_panels();
        self.plan_scroll.set_offset(Point::default());
        self.row_details_scroll.set_offset(Point::default());
        self.torrent_files_scroll.set_offset(Point::default());
        self.torrent_review_page = None;
        self.page = 0;
        self.row_count = self
            .session
            .as_ref()
            .map_or(0, |session| session.review_rows().count());
        self.estimate = self.session.as_ref().map(Session::estimate);
        self.update_plan_overview();
        self.download_only = false;
        self.give_back_dismissed = false;
        self.activity.clear();
        self.activity_revision = 0;
        self.discovery_progress = DiscoveryProgress::LoadingSources;
        self.discovery_catalog = None;
        self.download_activity = None;
        self.torrent_activity_selection = torrent_activity::Selection::default();
        self.show_activity_log = false;
        self.show_download_results = false;
        self.discovery_log = None;
        self.activity_filter = None;
        self.error = None;
    }
}

#[cfg(test)]
mod tests {
    use super::super::plan_overview::PlanOverview;
    use super::CatalogContext;
    use crate::batch_workflow::BatchApproval;
    use crate::catalog_document::CatalogDocument;
    use crate::review::CoverageFilter;
    use gpui::SharedString;
    use retro_fetcher::application::{BatchSelection, Session, SourcePreferences};
    use retro_fetcher::sources::SourceId;
    use std::path::Path;
    use std::{fs, io};

    fn catalog(
        folder: &Path,
        identity: char,
        with_source: bool,
        with_hash: bool,
    ) -> io::Result<Session> {
        let digest = identity.to_string().repeat(64);
        let path = folder.join(format!("{identity}.json"));
        let hashes = if with_hash {
            r#"{"md5":"900150983cd24fb0d6963f7d28e17f72"}"#
        } else {
            "{}"
        };
        let source = if with_source {
            r#","source":{"internet_archive":{"item_id":"owned-fixture",
                "file_path":"shared.bin","file_size":3,
                "file_md5":"900150983cd24fb0d6963f7d28e17f72"}}"#
        } else {
            ""
        };
        fs::write(
            &path,
            format!(
                r#"{{
                    "schema_version":2,
                    "catalog":{{"sha256":"{digest}","header":{{"name":"Owned {identity}"}}}},
                    "sets":[{{"name":"Owned set (USA)","roms":[{{
                        "name":"{identity}.bin","size":3,"hashes":{hashes}{source}
                    }}]}}]
                }}"#
            ),
        )?;
        Session::open_plan(&path)
    }

    fn ready_catalog(
        folder: &Path,
        identity: char,
        title: &str,
        rows: usize,
    ) -> io::Result<Session> {
        let path = folder.join(format!("ready-{identity}.json"));
        let digest = identity.to_string().repeat(64);
        let roms = (0..rows)
            .map(|row| {
                format!(
                    r#"{{"name":"{identity}-{row}.bin","size":3,
                        "hashes":{{"md5":"900150983cd24fb0d6963f7d28e17f72"}},
                        "source":{{"internet_archive":{{"item_id":"owned-fixture",
                            "file_path":"shared.bin","file_size":3,
                            "file_md5":"900150983cd24fb0d6963f7d28e17f72"}}}}}}"#
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        fs::write(
            &path,
            format!(
                r#"{{"schema_version":2,
                    "catalog":{{"sha256":"{digest}","header":{{"name":"{title}"}}}},
                    "sets":[{{"name":"Owned fixture","roms":[{roms}]}}]}}"#
            ),
        )?;
        Session::open_plan(&path)
    }

    fn sidebar_context(
        document: &CatalogDocument,
        active: &Session,
        preferences: &SourcePreferences,
    ) -> (usize, Option<SharedString>) {
        let overview = PlanOverview::from_session(active, preferences);
        let title = active.catalog_header().0.map(str::to_owned).map(Into::into);
        CatalogContext::from_document(document, preferences)
            .sidebar_plan_context(overview.count(CoverageFilter::Selected), title)
    }

    #[test]
    fn sidebar_all_catalog_scope_tracks_selection_without_changing_approval() -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let mut document = CatalogDocument::new();
        let mut active = None;
        let alpha =
            document.admit_session(ready_catalog(owned.path(), 'a', "Alpha", 102)?, &mut active)?;
        let beta =
            document.admit_session(ready_catalog(owned.path(), 'b', "Beta", 101)?, &mut active)?;
        let mut preferences = SourcePreferences::default();
        preferences.set_enabled(SourceId::InternetArchiveItems, true);
        document.select_all(&mut active)?;
        assert_eq!(document.active_id(), Some(alpha));

        let mut approval = BatchApproval::prepare(document.batch(), &preferences)?;
        let (_, snapshot) = approval
            .run_mut()
            .approve_download_destination(&owned.path().join("approved"), &preferences)?;
        let approved_bytes = fs::read(&snapshot)?;
        let fingerprint = approval.run().saved_plan_sha256().unwrap().to_owned();

        for (selection, ready, title, retained_editor) in [
            (BatchSelection::All, 203, "All catalogs · 2", alpha),
            (BatchSelection::Catalog(beta), 101, "Beta", beta),
            (BatchSelection::All, 203, "All catalogs · 2", beta),
        ] {
            match selection {
                BatchSelection::All => document.select_all(&mut active)?,
                BatchSelection::Catalog(id) => document.select_catalog(id, &mut active)?,
            }
            let (actual_ready, actual_title) =
                sidebar_context(&document, active.as_ref().unwrap(), &preferences);
            assert_eq!(actual_ready, ready);
            assert_eq!(actual_title.as_deref(), Some(title));
            assert_eq!(document.selection(), selection);
            assert_eq!(document.active_id(), Some(retained_editor));
            assert!(approval.run().matches_draft(document.batch()));
            assert_eq!(
                approval.run().saved_plan_sha256(),
                Some(fingerprint.as_str())
            );
            assert_eq!(fs::read(&snapshot)?, approved_bytes);
        }
        Ok(())
    }

    #[test]
    fn sidebar_all_catalog_scope_uses_current_readiness_and_retains_legacy_context()
    -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let mut document = CatalogDocument::new();
        let mut active = None;
        document.admit_session(ready_catalog(owned.path(), 'a', "Alpha", 102)?, &mut active)?;
        document.admit_session(ready_catalog(owned.path(), 'b', "Beta", 101)?, &mut active)?;
        document.select_all(&mut active)?;
        let mut preferences = SourcePreferences::default();
        preferences.set_enabled(SourceId::InternetArchiveItems, false);
        let (ready, title) = sidebar_context(&document, active.as_ref().unwrap(), &preferences);
        assert_eq!(ready, 0);
        assert_eq!(title.as_deref(), Some("All catalogs · 2"));

        let legacy = CatalogContext::default();
        let (ready, title) = legacy.sidebar_plan_context(7, Some("Internet Archive".into()));
        assert_eq!(ready, 7);
        assert_eq!(title.as_deref(), Some("Internet Archive"));
        assert_eq!(legacy.sidebar_plan_context(0, None), (0, None));
        Ok(())
    }

    #[test]
    fn sidebar_new_draft_scope_does_not_replace_the_frozen_run() -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let mut document = CatalogDocument::new();
        let mut active = None;
        document.admit_session(ready_catalog(owned.path(), 'a', "Alpha", 102)?, &mut active)?;
        document.admit_session(ready_catalog(owned.path(), 'b', "Beta", 101)?, &mut active)?;
        let mut preferences = SourcePreferences::default();
        preferences.set_enabled(SourceId::InternetArchiveItems, true);
        document.select_all(&mut active)?;
        let mut approval = BatchApproval::prepare(document.batch(), &preferences)?;
        let (_, snapshot) = approval
            .run_mut()
            .approve_download_destination(&owned.path().join("approved"), &preferences)?;
        let approved_bytes = fs::read(&snapshot)?;
        let fingerprint = approval.run().saved_plan_sha256().unwrap().to_owned();

        document.admit_session(ready_catalog(owned.path(), 'c', "Gamma", 1)?, &mut active)?;
        document.select_all(&mut active)?;
        let (ready, title) = sidebar_context(&document, active.as_ref().unwrap(), &preferences);
        assert_eq!(ready, 204);
        assert_eq!(title.as_deref(), Some("All catalogs · 3"));
        assert_eq!(approval.review().estimate.selected, 203);
        assert_eq!(approval.review().summary.catalogs, 2);
        assert!(!approval.run().matches_draft(document.batch()));
        assert_eq!(
            approval.run().saved_plan_sha256(),
            Some(fingerprint.as_str())
        );
        assert_eq!(fs::read(&snapshot)?, approved_bytes);
        Ok(())
    }

    #[test]
    fn zero_source_review_returns_to_the_retained_catalog_without_dropping_the_batch()
    -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let mut document = CatalogDocument::new();
        let mut active = None;
        let first =
            document.admit_session(catalog(owned.path(), '1', false, true)?, &mut active)?;
        let second =
            document.admit_session(catalog(owned.path(), '2', false, true)?, &mut active)?;
        document.select_catalog(second, &mut active)?;
        document.select_all(&mut active)?;

        let preferences = SourcePreferences::default();
        let context = CatalogContext::from_document(&document, &preferences);
        assert!(!context.can_start_download);
        assert_eq!(context.ready_sources(), 0);
        assert_eq!(context.remaining_catalogs(), 2);
        assert_eq!(
            context.remaining_catalogs_status(),
            "2 catalogs still have rows to search"
        );
        let completion = context.discovery_status(Some(first));
        assert!(completion.starts_with("Owned 1 · Search finished"));
        assert!(completion.contains("0 ready"));
        assert!(completion.contains("1 unchecked"));
        assert!(completion.contains("Continue discovery"));
        assert!(!completion.contains("review ready"));
        assert_eq!(context.selection, BatchSelection::All);
        let target = context.source_review_target(document.active_id()).unwrap();
        assert_eq!(target, second);
        document.select_catalog(target, &mut active)?;

        assert_eq!(document.selection(), BatchSelection::Catalog(second));
        assert_eq!(document.active_id(), Some(second));
        assert_eq!(document.summary().catalogs, 2);
        assert_eq!(document.summary().components, 2);
        assert!(document.batch().catalog(first).is_some());
        assert_eq!(active.as_ref().unwrap().catalog_header().0, Some("Owned 2"));
        Ok(())
    }

    #[test]
    fn batch_readiness_tracks_eligible_sources_across_catalog_edits() -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let mut document = CatalogDocument::new();
        let mut active = None;
        let first =
            document.admit_session(catalog(owned.path(), '1', false, true)?, &mut active)?;
        let ready = document.admit_session(catalog(owned.path(), '2', true, true)?, &mut active)?;
        document.admit_session(catalog(owned.path(), '3', true, false)?, &mut active)?;
        let mut preferences = SourcePreferences::default();
        preferences.set_enabled(SourceId::InternetArchiveItems, true);

        let context = CatalogContext::from_document(&document, &preferences);
        assert_eq!(context.selection, BatchSelection::Catalog(first));
        assert!(
            context.can_start_download,
            "an offscreen eligible catalog is sufficient"
        );
        assert!(BatchApproval::prepare(document.batch(), &preferences).is_ok());
        assert_eq!(
            context.review_download_guidance(),
            "Review 1 ready file from 1 catalog. Components without reviewed sources stay outside this download."
        );
        assert_eq!(
            context.remaining_catalogs_status(),
            "1 catalog still has rows to search"
        );

        let mut disabled = preferences.clone();
        disabled.set_enabled(SourceId::InternetArchiveItems, false);
        let disabled_context = CatalogContext::from_document(&document, &disabled);
        assert!(!disabled_context.can_start_download);
        assert_eq!(disabled_context.ready_sources(), 0);
        assert_eq!(disabled_context.catalogs[1].readiness.source_review, 1);
        assert_eq!(context.catalogs[0].readiness.unchecked, 1);
        assert_eq!(context.catalogs[2].readiness.needs_review, 1);

        document.select_catalog(ready, &mut active)?;
        active.as_mut().unwrap().set_skipped(0, true)?;
        document.sync_active(&mut active)?;
        let context = CatalogContext::from_document(&document, &preferences);
        assert_eq!(
            context.summary.with_sources, 1,
            "the hashless source is still selected"
        );
        assert!(
            !context.can_start_download,
            "a selected but unusable source is insufficient"
        );
        assert!(BatchApproval::prepare(document.batch(), &preferences).is_err());

        active.as_mut().unwrap().set_skipped(0, false)?;
        document.sync_active(&mut active)?;
        assert!(
            !CatalogContext::from_document(&document, &preferences).can_start_download,
            "including a skipped DAT row does not restore its cleared source"
        );

        document.admit_session(catalog(owned.path(), '4', true, true)?, &mut active)?;
        document.select_all(&mut active)?;
        assert!(CatalogContext::from_document(&document, &preferences).can_start_download);
        assert!(BatchApproval::prepare(document.batch(), &preferences).is_ok());
        assert_eq!(document.summary().catalogs, 4);
        let continued = CatalogContext::from_document(&document, &preferences);
        assert_eq!(
            continued.review_download_guidance(),
            "Review 1 ready file from 1 catalog. Components without reviewed sources stay outside this download."
        );
        Ok(())
    }

    #[test]
    fn large_unchecked_catalog_cannot_inherit_another_catalogs_readiness() -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let mut document = CatalogDocument::new();
        let mut active = None;
        let ready = document.admit_session(catalog(owned.path(), '1', true, true)?, &mut active)?;
        let unchecked =
            document.admit_session(catalog(owned.path(), '2', false, true)?, &mut active)?;
        let mut preferences = SourcePreferences::default();
        preferences.set_enabled(SourceId::InternetArchiveItems, true);
        let mut context = CatalogContext::from_document(&document, &preferences);
        let row = context
            .catalogs
            .iter_mut()
            .find(|row| row.id == unchecked)
            .unwrap();
        // The presentation regression depends on coverage, not catalog payloads.
        row.readiness = retro_fetcher::application::SourceReadiness {
            components: 4572,
            unchecked: 4544,
            needs_review: 28,
            ..Default::default()
        };
        let completed = context.discovery_status(Some(ready));
        assert!(completed.starts_with("Owned 1 · Search finished"));
        assert!(completed.contains("1 ready"));
        let inspected = context.discovery_status(Some(unchecked));
        assert!(inspected.starts_with("Owned 2 · Search finished"));
        assert!(inspected.contains("0 ready"));
        assert!(inspected.contains("4,544 unchecked"));
        assert!(inspected.contains("28 need review"));
        assert!(inspected.contains("Continue discovery"));
        assert!(!inspected.contains("review ready"));
        Ok(())
    }
}
