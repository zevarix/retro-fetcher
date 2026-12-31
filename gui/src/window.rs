use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui_base::StyledExt;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::table::{TableEvent, TableSelection, TableState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::{
    BatchEstimate, BatchRun, BatchSession, BatchSharingChoice, DesktopSharing,
    DesktopSharingSettings, DesktopSharingView, DiscoveryControl, DiscoveryProgress, Region,
    Session, SourcePreferences, TorrentShareAction, TorrentShareReview, TorrentShareState,
    WorkspaceStatus,
};
use retro_fetcher::sources::SourceId;

mod sources;

use crate::activity::queue::QueueSeed;
use crate::activity::{ActivityWriter, DownloadActivity, DownloadPhase, RunLog};
use crate::activity_table::ActivityTable;
use crate::batch_workflow::BatchApproval;
use crate::catalog_browser::CatalogBrowser;
use crate::catalog_document::CatalogDocument;
use crate::picker::{self, OpenKind};
use crate::review::{
    CoverageFilter, PAGE_SIZE, ReviewEntry, ReviewTable, display_text, ordered_review_rows,
};
use crate::table_controls::TableSort;
use crate::theme;

mod activity_log;
mod activity_view;
mod archive_inspection;
mod batch;
mod batch_flow;
mod batch_recovery;
mod catalog;
mod catalog_picker;
mod continuation;
mod document;
mod download_activity;
mod handoff;
mod handoff_state;
mod handoff_view;
mod incoming;
mod plan_flow;
mod plan_overview;
mod presentation;
mod recovery;
mod sharing;
mod storage;
mod torrent_activity;
mod torrent_review;
mod workspace_runs;

use batch::{ReviewExport, count_label};
use document::{full_text_tooltip, remember_recent_dat};
use handoff::HandoffReview;
use handoff_state::{BatchHandoffReview, HandoffCheck};
use plan_overview::{PlanOverview, plan_background};
pub(crate) use presentation::compact_technical;
use recovery::{DownloadAction, WorkspaceReview};
use sharing::{SharingControl, SharingMember, SharingPayload, SharingState, SharingTorrent};
use torrent_review::TorrentReviewPage;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    BrowseCatalogs,
    Plan,
    Catalog,
    Sources,
    Handoff,
    Activity,
}

// A folder check can finish without replacing the plan or its validation.
// Keep its text and severity together, local to the section that owns it.
struct SectionNotice {
    section: Section,
    // Stop is available outside the owning section. Show the outcome where
    // work finished too, until the user navigates away.
    also_visible_in: Option<Section>,
    tone: presentation::Tone,
    message: String,
}

#[derive(Clone, Copy)]
enum InputKind {
    Dat,
    Plan,
}

#[derive(Clone)]
enum DiscoveryScope {
    ConfiguredSources,
    InternetArchiveItems(Vec<String>),
}

enum Work {
    Open,
    OpenDistro,
    AddCatalog,
    ReadSavedRuns(Arc<AtomicBool>),
    OpenWorkspace(Arc<AtomicBool>),
    OpenArchiveUrl,
    Suggest,
    Search(Arc<AtomicBool>),
    SearchAndCheckTorrents(Arc<AtomicBool>),
    FindRemainingSources(Arc<AtomicBool>),
    Compare,
    FindMinerva,
    Choose,
    CheckTorrent(Arc<AtomicBool>),
    Skip(bool),
    SetRegion,
    UpdateCatalogContext(catalog_picker::ContextChange),
    CheckSources,
    ExportPlan,
    ExportCsv,
    PrepareBatch(Arc<AtomicBool>),
    PrepareRemainingSources,
    CheckBatchDestination(Arc<AtomicBool>),
    CheckWorkspace(PathBuf),
    VerifyHandoff,
    VerifyBatchHandoff(Arc<HandoffCheck>),
    InspectArchives(Arc<AtomicBool>),
    ArchiveCopies(&'static str, Arc<AtomicBool>),
    Storage(storage::StorageAction, Arc<storage::StorageCheck>),
    Download {
        folder: PathBuf,
        stop: Arc<AtomicBool>,
        action: DownloadAction,
    },
}

#[derive(Default)]
struct ActivityUpdate {
    changed: bool,
    queue_changed: bool,
}

impl Work {
    fn label(&self, archive_review: bool) -> &'static str {
        match self {
            Self::Open => "Opening file",
            Self::OpenDistro => "Opening Retro Distro",
            Self::AddCatalog => "Adding catalog",
            Self::OpenArchiveUrl => "Reading Internet Archive listing",
            Self::Suggest => "Checking Internet Archive items",
            Self::Search(stop) if stop.load(Ordering::Relaxed) => "Stopping",
            Self::Search(_) => "Finding candidates",
            Self::Compare => "Comparing candidates",
            Self::FindMinerva => "Searching MiNERVA catalogs",
            Self::Choose => "Selecting candidate",
            Self::Download { stop, .. }
            | Self::InspectArchives(stop)
            | Self::ArchiveCopies(_, stop)
            | Self::CheckTorrent(stop)
            | Self::SearchAndCheckTorrents(stop)
            | Self::FindRemainingSources(stop)
            | Self::ReadSavedRuns(stop)
            | Self::OpenWorkspace(stop)
            | Self::PrepareBatch(stop)
            | Self::CheckBatchDestination(stop)
                if stop.load(Ordering::Relaxed) =>
            {
                "Stopping"
            }
            Self::CheckTorrent(_) => "Checking torrent metadata",
            Self::ReadSavedRuns(_) => "Reading saved runs",
            Self::OpenWorkspace(_) => "Opening approved workspace",
            Self::SearchAndCheckTorrents(_) => "Finding and checking torrents",
            Self::FindRemainingSources(_) => "Finding remaining sources",
            Self::Skip(true) if archive_review => "Excluding file",
            Self::Skip(false) if archive_review => "Including file",
            Self::Skip(true) => "Skipping row",
            Self::Skip(false) => "Restoring row",
            Self::SetRegion => "Updating plan region",
            Self::UpdateCatalogContext(catalog_picker::ContextChange::Selection) => {
                "Selecting catalog"
            }
            Self::UpdateCatalogContext(catalog_picker::ContextChange::Readiness) => {
                "Refreshing source readiness"
            }
            Self::CheckSources => "Checking saved sources",
            Self::ExportPlan => "Exporting plan",
            Self::ExportCsv => "Exporting review CSV",
            Self::PrepareBatch(_) => "Reviewing download batch",
            Self::PrepareRemainingSources => "Preparing plan for remaining files",
            Self::CheckBatchDestination(_) => "Checking download folder",
            Self::CheckWorkspace(_) => "Reading workspace outcomes",
            Self::InspectArchives(_) => "Inspecting retained ZIPs",
            Self::ArchiveCopies(label, _) => label,
            Self::VerifyHandoff => "Rechecking verified files",
            Self::VerifyBatchHandoff(check) if check.stopped.load(Ordering::Relaxed) => {
                "Stopping Handoff check"
            }
            Self::VerifyBatchHandoff(_) => "Checking verified files",
            Self::Storage(_, check) if check.stopped.load(Ordering::Relaxed) => {
                "Stopping storage operation"
            }
            Self::Storage(action, _) => action.label(),
            Self::Download { action, .. } => action.running_label(),
        }
    }

    fn stop_flag(&self) -> Option<&AtomicBool> {
        match self {
            Self::Download { stop, .. }
            | Self::CheckTorrent(stop)
            | Self::InspectArchives(stop)
            | Self::ArchiveCopies(_, stop)
            | Self::Search(stop)
            | Self::SearchAndCheckTorrents(stop)
            | Self::FindRemainingSources(stop)
            | Self::ReadSavedRuns(stop)
            | Self::OpenWorkspace(stop)
            | Self::PrepareBatch(stop)
            | Self::CheckBatchDestination(stop) => Some(stop),
            Self::VerifyBatchHandoff(check) => Some(&check.stopped),
            Self::Storage(_, check) => Some(&check.stopped),
            _ => None,
        }
    }

    /// Apply a read-only result only after observing the latest Stop request
    /// on the UI thread. Worker completion alone cannot close this boundary.
    fn read_result<T>(self, result: io::Result<T>) -> io::Result<T> {
        if self
            .stop_flag()
            .is_some_and(|stop| stop.load(Ordering::Relaxed))
        {
            Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Operation stopped",
            ))
        } else {
            result
        }
    }

    fn reports_activity(&self) -> bool {
        matches!(
            self,
            Self::OpenArchiveUrl
                | Self::Suggest
                | Self::Search(_)
                | Self::SearchAndCheckTorrents(_)
                | Self::FindRemainingSources(_)
                | Self::Compare
                | Self::FindMinerva
                | Self::CheckSources
                | Self::Download { .. }
        )
    }
}

struct OpenedBatch {
    approval: BatchApproval,
    fingerprint: String,
    sharing_choice: Option<BatchSharingChoice>,
    check: io::Result<()>,
    queue: QueueSeed,
}

struct OpenedDownload {
    document: CatalogDocument,
    context: catalog_picker::CatalogContext,
    session: Option<Session>,
    saved_path: PathBuf,
    batch: Option<OpenedBatch>,
    status: io::Result<WorkspaceStatus>,
}

pub(crate) struct FetcherWindow {
    section: Section,
    incoming: incoming::CollectionRequests,
    appearance: theme::Preference,
    window: AnyWindowHandle,
    document: Entity<InputState>,
    recent_dats: VecDeque<PathBuf>,
    // The original native path and the editable field's representation of it.
    recent_dat_choice: Option<(PathBuf, SharedString)>,
    archive_url: Entity<InputState>,
    workspace: Entity<InputState>,
    batch_destination: Entity<InputState>,
    batch_flow: batch_flow::BatchFlowState,
    activity_table: Entity<TableState<ActivityTable>>,
    activity_search: Entity<InputState>,
    activity_page: usize,
    activity_selected_row: Option<usize>,
    activity_details_scroll: ScrollHandle,
    activity_tab: activity_view::ActivityTab,
    activity_details_open: bool,
    activity_diagnostics_scroll: ScrollHandle,
    activity_sharing_scroll: ScrollHandle,
    activity_focus: activity_view::ActivityFocus,
    activity_run_key: Option<(PathBuf, String)>,
    new_source: Entity<InputState>,
    github_release: Entity<InputState>,
    minerva_scope: Entity<InputState>,
    catalog_item: Entity<InputState>,
    catalog_selection: Vec<String>,
    dismissed_catalog_items: std::collections::HashSet<String>,
    last_discovery_scope: Option<DiscoveryScope>,
    session: Option<Session>,
    // An explicitly reopened Single workspace keeps its original contract.
    // Adding catalogs returns the document to the shared batch flow.
    legacy_workspace: bool,
    catalog_document: CatalogDocument,
    catalog_context: catalog_picker::CatalogContext,
    catalog_browser: Entity<CatalogBrowser>,
    catalog_importing: bool,
    catalog_import_started_empty: bool,
    catalog_views: std::collections::HashMap<
        retro_fetcher::application::CatalogId,
        catalog_picker::CatalogReviewState,
    >,
    document_path: Option<PathBuf>,
    document_title: Option<SharedString>,
    saved_plan_path: Option<PathBuf>,
    table: Entity<TableState<ReviewTable>>,
    selected_row: Option<usize>,
    comparison_open: bool,
    estimate: Option<BatchEstimate>,
    plan_overview: Option<PlanOverview>,
    plan_filter: Option<CoverageFilter>,
    plan_sort: Option<TableSort>,
    show_size_distribution: bool,
    show_dat_hashes: bool,
    show_rom_details: bool,
    plan_review_tab: plan_flow::PlanReviewTab,
    plan_focus: plan_flow::PlanPanelFocus,
    plan_stage: plan_flow::PlanStage,
    batch_sharing_page: Option<plan_flow::BatchSharingPage>,
    plan_scroll: ScrollHandle,
    download_setup_scroll: ScrollHandle,
    settings_tab: sources::SettingsTab,
    settings_focus: sources::SettingsFocus,
    settings_scroll: ScrollHandle,
    storage_scroll: ScrollHandle,
    sharing_settings_scroll: ScrollHandle,
    row_details_scroll: ScrollHandle,
    torrent_review_page: Option<TorrentReviewPage>,
    torrent_files_scroll: ScrollHandle,
    page: usize,
    row_count: usize,
    preferences: SourcePreferences,
    saved_preferences: Option<SourcePreferences>,
    preferences_path: Option<PathBuf>,
    preferences_dirty: bool,
    loading_preferences: bool,
    preferences_read_failed: bool,
    saving_preferences: bool,
    preference_validation_error: Option<String>,
    preference_validation_field: Option<sources::PreferenceField>,
    preference_io_error: Option<String>,
    sharing: sources::SharingInputs,
    storage: storage::StorageState,
    sharing_runtime: Option<DesktopSharing>,
    sharing_view: DesktopSharingView,
    reviewed_sharing: Vec<SharingPayload>,
    download_only: bool,
    give_back_dismissed: bool,
    closing_sharing: bool,
    _sharing_task: Option<Task<()>>,
    work: Option<Work>,
    started: Option<Instant>,
    elapsed: u64,
    resume_workspace: Option<PathBuf>,
    last_download_workspace: Option<PathBuf>,
    workspace_review: Option<WorkspaceReview>,
    restart_review: Option<retro_fetcher::application::PartialRestartReview>,
    handoff: Option<HandoffReview>,
    batch_handoff: Option<BatchHandoffReview>,
    saved_collection_return: Option<handoff::SavedCollectionReturn>,
    show_batch_handoff: bool,
    activity: Vec<String>,
    activity_revision: u64,
    active_activity_writer: Option<ActivityWriter>,
    discovery_progress: DiscoveryProgress,
    discovery_catalog: Option<Arc<str>>,
    download_activity: Option<DownloadActivity>,
    torrent_activity_selection: torrent_activity::Selection,
    show_activity_log: bool,
    show_download_results: bool,
    show_batch_activity: bool,
    discovery_log: Option<RunLog>,
    activity_filter: Option<&'static str>,
    build_label: SharedString,
    status: String,
    error: Option<String>,
    workspace_error: Option<(Option<PathBuf>, String)>,
    picker_open: bool,
    run_picker: Option<workspace_runs::RunPicker>,
    section_notice: Option<SectionNotice>,
    _table_subscription: Subscription,
    _table_sort_subscription: Subscription,
    _activity_sort_subscription: Subscription,
    _catalog_browser_subscription: Subscription,
    _catalog_readiness_subscription: Option<Subscription>,
    _catalog_admission_task: Option<Task<()>>,
    _document_subscription: Subscription,
    _workspace_subscription: Subscription,
    _batch_destination_subscription: Subscription,
    _activity_table_subscription: Subscription,
    _activity_search_subscription: Subscription,
    _task: Option<Task<()>>,
    _picker_task: Option<Task<()>>,
    _activity_task: Option<Task<()>>,
    _preferences_task: Option<Task<()>>,
}

impl FetcherWindow {
    pub(crate) fn new(
        appearance: theme::Preference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::with_preferences_path(appearance, SourcePreferences::local_path(), window, cx)
    }

    fn with_preferences_path(
        appearance: theme::Preference,
        preferences_path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::with_catalog_browser_factory(
            appearance,
            preferences_path,
            CatalogBrowser::new,
            window,
            cx,
        )
    }

    fn with_catalog_browser_factory(
        appearance: theme::Preference,
        preferences_path: Option<PathBuf>,
        browser_factory: fn(&mut Window, &mut Context<CatalogBrowser>) -> CatalogBrowser,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let revision = env!("RETRO_FETCHER_BUILD_REVISION");
        let revision = revision.get(..7).unwrap_or(revision);
        let suffix = if env!("RETRO_FETCHER_BUILD_DIRTY") == "true" {
            " · local edits"
        } else {
            ""
        };
        let build_label = format!("{} · {revision}{suffix}", env!("CARGO_PKG_VERSION"));
        window.set_window_title(&format!("Retro Fetcher {build_label}"));
        let document = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Catalog, collection request, or saved plan")
        });
        let document_subscription = cx.subscribe(&document, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.recent_dat_choice = None;
                cx.notify();
            }
        });
        let catalog_browser = cx.new(|cx| browser_factory(window, cx));
        let catalog_browser_subscription = cx.subscribe(&catalog_browser, |this, _, event, cx| {
            this.handle_catalog_browser_event(event, cx);
        });
        let archive_url = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Paste an Internet Archive item or file URL")
        });
        let workspace = cx.new(|cx| InputState::new(window, cx).placeholder("Download folder"));
        let batch_destination =
            cx.new(|cx| InputState::new(window, cx).placeholder("Choose a download folder"));
        let activity_search = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search files, catalogs, or sources")
        });
        let activity_search_subscription = cx.subscribe(&activity_search, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                let query = this.activity_search.read(cx).value();
                this.batch_flow.queue.set_query(query.as_ref());
                this.activity_page = 0;
                this.refresh_activity_page(cx);
                this.activity_table
                    .update(cx, |table, cx| table.scroll_to_row(0, cx));
                cx.notify();
            }
        });
        let activity_table = cx.new(|cx| TableState::new(ActivityTable::default(), window, cx));
        let activity_table_subscription =
            cx.subscribe(&activity_table, |this, table, event, cx| {
                if !matches!(
                    event,
                    TableEvent::SelectRow(_)
                        | TableEvent::SelectColumn(_)
                        | TableEvent::SelectCell(_, _)
                        | TableEvent::ClearSelection
                ) {
                    return;
                }
                // A page refresh can emit multiple events. Project the current
                // selection into the visual markers and accessible name together.
                let displayed = table.read(cx).selection();
                table.update(cx, |table, _| {
                    table.delegate_mut().displayed_selection = displayed
                });
                // Clearing a filtered page must preserve the global run ordinal.
                if let TableSelection::Row(row) = displayed {
                    this.select_activity_row(table.read(cx).delegate().global_row(row));
                }
                cx.notify();
            });
        let activity_sort_subscription = cx.observe(&activity_table, |this, table, cx| {
            let sort = table.read(cx).delegate().sort;
            if this.batch_flow.queue.sort() != sort {
                this.sort_activity(sort, cx);
            }
        });
        let batch_destination_subscription =
            cx.subscribe(&batch_destination, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    if this
                        .batch_flow
                        .destination_check
                        .as_ref()
                        .is_some_and(|checked| {
                            Some(&checked.folder)
                                != input_path(&this.batch_destination, cx).as_ref()
                        })
                    {
                        this.invalidate_batch_destination();
                    }
                    cx.notify();
                }
            });
        let new_source = cx
            .new(|cx| InputState::new(window, cx).placeholder("Internet Archive item ID or link"));
        let github_release = cx.new(|cx| InputState::new(window, cx).placeholder("owner/repo@tag"));
        let minerva_scope =
            cx.new(|cx| InputState::new(window, cx).placeholder("path:TOSEC/Directory"));
        let catalog_item = cx
            .new(|cx| InputState::new(window, cx).placeholder("Internet Archive item ID or link"));
        let table = cx.new(|cx| TableState::new(ReviewTable::default(), window, cx));
        let table_subscription = cx.subscribe(&table, |this, _, event, cx| {
            let selected = match event {
                TableEvent::SelectRow(row) => Some(*row),
                TableEvent::ClearSelection => None,
                _ => return,
            };
            if this.selected_row != selected {
                this.selected_row = selected;
                this.row_details_scroll.set_offset(Point::default());
                this.comparison_open = false;
                this.restart_review = None;
            }
            cx.notify();
        });
        let table_sort_subscription = cx.observe(&table, |this, table, cx| {
            if this.plan_sort != table.read(cx).delegate().sort {
                this.project_review_rows(true, cx);
            }
        });
        let workspace_subscription = cx.observe(&workspace, |this, _, cx| {
            if let Some((path, _)) = &this.workspace_error
                && *path != input_path(&this.workspace, cx)
            {
                this.workspace_error = None;
            }
            if this.workspace_review.is_some() && this.current_workspace_review(cx).is_none() {
                this.clear_workspace_review();
                this.update_review_rows(cx);
            }
            if this.handoff.is_some() && this.current_handoff(cx).is_none() {
                this.handoff = None;
                this.status = "Workspace changed".into();
            }
            cx.notify();
        });

        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            weak.update(cx, |this, cx| {
                if cfg!(target_os = "macos") && this.picker_open {
                    this.cancel_picker(cx);
                }
                if this.work.as_ref().and_then(Work::stop_flag).is_some() {
                    this.request_stop(cx);
                    false
                } else if this.catalog_importing {
                    this.catalog_browser
                        .update(cx, |browser, cx| browser.cancel_import(cx));
                    false
                } else {
                    this.finish_sharing_before_close(cx)
                }
            })
            .unwrap_or(true)
        });

        let plan_scroll = ScrollHandle::new();
        let mut view = Self {
            section: Section::Plan,
            incoming: incoming::CollectionRequests::default(),
            appearance,
            window: window.window_handle(),
            document,
            recent_dats: VecDeque::new(),
            recent_dat_choice: None,
            archive_url,
            workspace,
            batch_destination,
            batch_flow: batch_flow::BatchFlowState::default(),
            activity_table,
            activity_search,
            activity_page: 0,
            activity_selected_row: None,
            activity_details_scroll: ScrollHandle::new(),
            activity_tab: activity_view::ActivityTab::default(),
            activity_details_open: false,
            activity_diagnostics_scroll: ScrollHandle::new(),
            activity_sharing_scroll: ScrollHandle::new(),
            activity_focus: activity_view::ActivityFocus::new(window, cx),
            activity_run_key: None,
            new_source,
            github_release,
            minerva_scope,
            catalog_item,
            catalog_selection: Vec::new(),
            dismissed_catalog_items: std::collections::HashSet::new(),
            last_discovery_scope: None,
            session: None,
            legacy_workspace: false,
            catalog_document: CatalogDocument::new(),
            catalog_context: catalog_picker::CatalogContext::default(),
            catalog_browser,
            catalog_importing: false,
            catalog_import_started_empty: false,
            catalog_views: std::collections::HashMap::new(),
            document_path: None,
            document_title: None,
            saved_plan_path: None,
            table,
            selected_row: None,
            comparison_open: false,
            estimate: None,
            plan_overview: None,
            plan_filter: None,
            plan_sort: None,
            show_size_distribution: false,
            show_dat_hashes: false,
            show_rom_details: false,
            plan_review_tab: Default::default(),
            plan_focus: plan_flow::PlanPanelFocus::new(window, cx),
            plan_stage: plan_flow::PlanStage::default(),
            batch_sharing_page: None,
            plan_scroll,
            download_setup_scroll: ScrollHandle::new(),
            settings_tab: sources::SettingsTab::default(),
            settings_focus: sources::SettingsFocus::new(window, cx),
            settings_scroll: ScrollHandle::new(),
            storage_scroll: ScrollHandle::new(),
            sharing_settings_scroll: ScrollHandle::new(),
            row_details_scroll: ScrollHandle::new(),
            torrent_review_page: None,
            torrent_files_scroll: ScrollHandle::new(),
            page: 0,
            row_count: 0,
            preferences: SourcePreferences::default(),
            saved_preferences: None,
            preferences_path,
            preferences_dirty: false,
            loading_preferences: false,
            preferences_read_failed: false,
            saving_preferences: false,
            preference_validation_error: None,
            preference_validation_field: None,
            preference_io_error: None,
            sharing: sources::SharingInputs::new(window, cx),
            storage: storage::StorageState::default(),
            sharing_runtime: None,
            sharing_view: DesktopSharingView::default(),
            reviewed_sharing: Vec::new(),
            download_only: false,
            give_back_dismissed: false,
            closing_sharing: false,
            _sharing_task: None,
            work: None,
            started: None,
            elapsed: 0,
            resume_workspace: None,
            last_download_workspace: None,
            workspace_review: None,
            restart_review: None,
            handoff: None,
            batch_handoff: None,
            saved_collection_return: None,
            show_batch_handoff: false,
            activity: Vec::new(),
            activity_revision: 0,
            active_activity_writer: None,
            discovery_progress: DiscoveryProgress::LoadingSources,
            discovery_catalog: None,
            download_activity: None,
            torrent_activity_selection: torrent_activity::Selection::default(),
            show_activity_log: false,
            show_download_results: false,
            show_batch_activity: true,
            discovery_log: None,
            activity_filter: None,
            build_label: build_label.into(),
            status: "Ready".into(),
            error: None,
            workspace_error: None,
            picker_open: false,
            run_picker: None,
            section_notice: None,
            _table_subscription: table_subscription,
            _table_sort_subscription: table_sort_subscription,
            _activity_sort_subscription: activity_sort_subscription,
            _catalog_browser_subscription: catalog_browser_subscription,
            _catalog_readiness_subscription: None,
            _catalog_admission_task: None,
            _document_subscription: document_subscription,
            _workspace_subscription: workspace_subscription,
            _batch_destination_subscription: batch_destination_subscription,
            _activity_table_subscription: activity_table_subscription,
            _activity_search_subscription: activity_search_subscription,
            _task: None,
            _picker_task: None,
            _activity_task: None,
            _preferences_task: None,
        };
        view.load_preferences(cx);
        view
    }

    fn busy(&self) -> bool {
        self.work.is_some()
            || self.picker_open
            || self.run_picker.is_some()
            || self.catalog_importing
    }

    fn is_archive_review(&self, cx: &App) -> bool {
        self.table.read(cx).delegate().archive_download
    }

    fn uses_single_download(&self, cx: &App) -> bool {
        self.legacy_workspace || self.is_archive_review(cx)
    }

    fn archive_selection_empty(&self, cx: &App) -> bool {
        self.is_archive_review(cx)
            && self
                .estimate
                .as_ref()
                .is_some_and(|estimate| estimate.selected == 0)
    }

    fn cancel_picker(&mut self, cx: &mut Context<Self>) {
        drop(self._picker_task.take());
        self.picker_open = false;
        self.show_section_notice(
            self.section,
            presentation::Tone::Stopped,
            "Selection cancelled.",
        );
        self.sync_catalog_browser(cx);
        cx.notify();
    }

    fn open_typed_document(&mut self, kind: InputKind, cx: &mut Context<Self>) {
        if let Some(path) = self.document_input_path(cx) {
            self.open_file(path, kind, cx);
        } else {
            self.set_workflow_error("Enter a file path or choose Browse.".into());
            cx.notify();
        }
    }

    fn open_file(&mut self, path: PathBuf, kind: InputKind, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        match kind {
            InputKind::Dat => self.add_local_dat(path, cx),
            InputKind::Plan => self.open_saved_plan(path, cx),
        }
    }

    fn browse_add_dat(&mut self, cx: &mut Context<Self>) {
        self.browse_plan_input(InputKind::Dat, cx);
    }

    fn browse_saved_plan(&mut self, cx: &mut Context<Self>) {
        self.browse_plan_input(InputKind::Plan, cx);
    }

    fn browse_download_workspace(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.picker_open = true;
        let receiver = picker::open(cx, OpenKind::Workspace, None);
        self._picker_task = Some(cx.spawn(async move |this, cx| {
            let selected = receiver.await;
            let _ = this.update(cx, |this, cx| {
                this.picker_open = false;
                match selected {
                    Ok(Some(folder)) => this.open_download_workspace_path(folder, cx),
                    Ok(None) => {}
                    Err(error) => this.set_workflow_error(error.to_string()),
                }
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
        self.sync_catalog_browser(cx);
        cx.notify();
    }

    fn open_download_workspace(&mut self, cx: &mut Context<Self>) {
        if let Some(folder) = input_path(&self.batch_destination, cx) {
            self.open_download_workspace_path(folder, cx);
        }
    }

    fn open_download_workspace_path(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        self.request_download_runs(folder, workspace_runs::RunPurpose::Open, cx);
    }

    fn open_download_workspace_run(
        &mut self,
        folder: PathBuf,
        run_id: String,
        cx: &mut Context<Self>,
    ) {
        if self.busy() {
            return;
        }
        let Some(display_path) = folder.to_str().map(str::to_owned) else {
            self.set_workflow_error("Choose a location with a path the app can display.".into());
            cx.notify();
            return;
        };
        let stop = Arc::new(AtomicBool::new(false));
        let output = self.begin(Work::OpenWorkspace(Arc::clone(&stop)), cx);
        let preferences = self.preferences.clone();
        let job = cx.background_spawn(async move {
            let result = read_download_workspace(&folder, &run_id, &preferences, &stop);
            (folder, preferences, result)
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let (folder, preferences, result) = job.await;
            let _ = this.update(cx, |this, cx| {
                let Some(work) = this.finish(&output) else {
                    return;
                };
                match work.read_result(result) {
                    Ok(opened) => {
                        let opened_batch = opened.batch.is_some();
                        this.catalog_document = opened.document;
                        this.catalog_context = opened.context;
                        this.session = opened.session;
                        this.catalog_views.clear();
                        this.batch_flow.continuation = None;
                        this.batch_flow.continuation_conflict = None;
                        this.clear_catalog_view(cx);
                        this.document_path = Some(opened.saved_path.clone());
                        this.set_catalog_document_input(
                            opened.saved_path.to_string_lossy().into_owned(),
                            cx,
                        );
                        this.legacy_workspace = opened.batch.is_none()
                            && !this
                                .session
                                .as_ref()
                                .is_some_and(Session::is_archive_download);
                        this.batch_sharing_page = None;
                        if let Some(batch) = opened.batch {
                            let last_run = batch_flow::BatchRunResult::opened(
                                folder.clone(),
                                batch.fingerprint,
                                batch.approval.review(),
                                opened.status,
                            );
                            this.restore_batch_approval(Some(batch.approval), batch.check);
                            this.restore_saved_batch_preferences(preferences, batch.sharing_choice);
                            this.batch_flow.last_run = Some(last_run);
                            // A recovery preview belongs to the previous workspace
                            // snapshot, even when its ordinals also exist in this run.
                            this.batch_flow.recovery = None;
                            this.batch_flow.recovery_error = None;
                            this.batch_flow.queue.replace(batch.queue);
                            this.batch_handoff = None;
                            this.show_batch_handoff = true;
                            this.refresh_activity_page(cx);
                            this.batch_flow.activity = None;
                            this.batch_flow.activity_lines.clear();
                            this.batch_flow.activity_folder = Some(folder.clone());
                            let window = this.window;
                            let _ = window.update(cx, |_, window, cx| {
                                this.batch_destination.update(cx, |input, cx| {
                                    input.set_value(display_path, window, cx);
                                });
                            });
                            // Restoring recorded outcomes is not a full content check.
                            this.batch_flow.destination_check = None;
                        } else {
                            this.invalidate_batch_review(
                                "A saved single-catalog workspace is open.".into(),
                            );
                            this.saved_plan_path = Some(opened.saved_path);
                            this.resume_workspace = Some(folder.clone());
                            this.set_catalog_workspace(display_path, cx);
                            this.set_workspace_review(
                                opened
                                    .status
                                    .map(|status| WorkspaceReview { folder, status }),
                                cx,
                            );
                        }
                        this.update_sharing_review();
                        this.refresh_page(cx);
                        // An approved batch already has recorded outcomes. Open
                        // those outcomes and recovery actions instead of implying
                        // that the frozen selection is a new download to start.
                        this.section = if opened_batch {
                            Section::Activity
                        } else {
                            Section::Plan
                        };
                        this.plan_stage = plan_flow::PlanStage::Download;
                        this.show_batch_activity = opened_batch;
                        this.show_batch_handoff = opened_batch;
                        this.status = "Approved download folder opened".into();
                        // Handoff checks current file bytes when requested; opening
                        // Activity must not make that separate operation compulsory.
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                        this.status = "Opening saved run stopped".into();
                    }
                    Err(error) => this.error = Some(error.to_string()),
                }
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
    }

    fn browse_plan_input(&mut self, kind: InputKind, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.picker_open = true;
        let path = self.document_input_path(cx);
        let receiver = picker::open(
            cx,
            OpenKind::Document,
            path.as_deref().and_then(Path::parent),
        );
        self._picker_task = Some(cx.spawn(async move |this, cx| {
            let selection = receiver.await;
            let _ = this.update(cx, |this, cx| {
                this.picker_open = false;
                match selection {
                    Ok(Some(path)) => this.open_file(path, kind, cx),
                    Ok(None) => {}
                    Err(error) => this.set_workflow_error(error.to_string()),
                }
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
        self.sync_catalog_browser(cx);
        cx.notify();
    }

    fn add_local_dat(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.add_catalog_file(path, None, cx);
    }

    fn add_catalog_file(
        &mut self,
        path: PathBuf,
        incoming: Option<retro_fetcher::application::desktop_handoff::Incoming>,
        cx: &mut Context<Self>,
    ) {
        if self.busy() {
            return;
        }
        let replacing_archive = self
            .session
            .as_ref()
            .is_some_and(Session::is_archive_download);
        let mut document = if replacing_archive {
            CatalogDocument::new()
        } else {
            std::mem::take(&mut self.catalog_document)
        };
        let mut session = if replacing_archive {
            None
        } else {
            self.session.take()
        };
        let first = session.is_none();
        let output = self.begin(Work::AddCatalog, cx);
        let preferences = self.preferences.clone();
        let portable_only = incoming.is_some();
        let job = cx.background_spawn(async move {
            let result = if portable_only {
                Session::open_collection_request(&path)
            } else {
                Session::open_dat(&path)
            }
            .and_then(|added| {
                if portable_only && document.batch().catalog(added.catalog_id()?).is_some() {
                    return Ok(false);
                }
                document.admit_session(added, &mut session).map(|_| true)
            });
            let context = catalog_picker::CatalogContext::from_document(&document, &preferences);
            (document, context, session, path, result)
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let (document, context, session, path, result) = job.await;
            let _ = this.update(cx, |this, cx| {
                let _ = this.finish(&output);
                if !replacing_archive || result.is_ok() {
                    this.catalog_document = document;
                    this.catalog_context = context;
                    this.session = session;
                }
                let completed = result.is_ok();
                match result {
                    Ok(true) => {
                        this.legacy_workspace = false;
                        this.invalidate_batch_review(
                            "The catalogs changed. Review the updated download batch.".into(),
                        );
                        this.plan_stage = plan_flow::PlanStage::Review;
                        this.batch_sharing_page = None;
                        remember_recent_dat(&mut this.recent_dats, &path);
                        if first {
                            this.catalog_views.clear();
                            this.clear_catalog_view(cx);
                            this.document_path = Some(path.clone());
                            this.set_catalog_document_input(
                                path.to_string_lossy().into_owned(),
                                cx,
                            );
                            this.refresh_page(cx);
                        }
                        this.section = Section::Plan;
                        this.status = format!(
                            "{} in plan",
                            count_label(this.catalog_context.catalogs.len(), "catalog", "catalogs")
                        );
                    }
                    Ok(false) => {
                        this.section = Section::Plan;
                        this.status = "This collection request is already in the plan.".into();
                    }
                    Err(error) => this.error = Some(error.to_string()),
                }
                if let Some(request) = incoming {
                    this.finish_incoming(request, completed);
                }
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
    }

    fn open_saved_plan(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let output = self.begin(Work::Open, cx);
        let preferences = self.preferences.clone();
        let job = cx.background_spawn(async move {
            let result = match BatchSession::open_plan(&path) {
                Ok(batch) => CatalogDocument::from_batch(batch),
                Err(batch_error) => {
                    // Saved direct Internet Archive reviews use the existing Single
                    // contract. Both readers validate bounded metadata before use.
                    match Session::open_plan(&path) {
                        Ok(session) if session.is_archive_download() => {
                            Ok((CatalogDocument::new(), Some(session)))
                        }
                        _ => Err(batch_error),
                    }
                }
            };
            let result = result.map(|(document, session)| {
                let context =
                    catalog_picker::CatalogContext::from_document(&document, &preferences);
                (document, context, session)
            });
            (path, result)
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let (path, result) = job.await;
            let _ = this.update(cx, |this, cx| {
                let _ = this.finish(&output);
                match result {
                    Ok((document, context, session)) => {
                        this.legacy_workspace = false;
                        this.catalog_document = document;
                        this.catalog_context = context;
                        this.session = session;
                        this.catalog_views.clear();
                        this.batch_flow.continuation = None;
                        this.batch_flow.continuation_conflict = None;
                        this.clear_catalog_view(cx);
                        this.invalidate_batch_review(
                            "Review the opened plan before downloading.".into(),
                        );
                        this.plan_stage = plan_flow::PlanStage::Review;
                        this.batch_sharing_page = None;
                        this.document_path = Some(path.clone());
                        this.saved_plan_path = this
                            .session
                            .as_ref()
                            .and_then(Session::saved_plan_sha256)
                            .map(|_| path.clone());
                        this.set_catalog_document_input(path.to_string_lossy().into_owned(), cx);
                        this.update_sharing_review();
                        this.section = Section::Plan;
                        this.refresh_page(cx);
                        this.status = "Saved plan opened".into();
                    }
                    Err(error) => this.error = Some(error.to_string()),
                }
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
    }

    fn export_batch_plan(&mut self, cx: &mut Context<Self>) {
        if self.busy() || self.session.is_none() {
            return;
        }
        if self.uses_single_download(cx) {
            self.save_review(ReviewExport::Plan, cx);
            return;
        }
        let directory = self
            .document_path
            .as_deref()
            .and_then(Path::parent)
            .unwrap_or_else(|| Path::new("."));
        let receiver = picker::save(cx, directory, "retro-fetcher-batch.json");
        self.picker_open = true;
        self._picker_task = Some(cx.spawn(async move |this, cx| {
            let selection = receiver.await;
            let _ = this.update(cx, |this, cx| {
                this.picker_open = false;
                match selection {
                    Ok(Some(path)) => this.export_batch_to(path, cx),
                    Ok(None) => {}
                    Err(error) => this.set_workflow_error(error.to_string()),
                }
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
        self.sync_catalog_browser(cx);
        cx.notify();
    }

    fn export_batch_to(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let mut document = std::mem::take(&mut self.catalog_document);
        let mut session = self.session.take();
        let output = self.begin(Work::ExportPlan, cx);
        let preferences = self.preferences.clone();
        let job = cx.background_spawn(async move {
            let result = document
                .sync_active(&mut session)
                .and_then(|()| document.batch().export_plan(&path));
            let context = catalog_picker::CatalogContext::from_document(&document, &preferences);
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
                    Ok(()) => this.status = "Complete plan exported".into(),
                    Err(error) => this.error = Some(error.to_string()),
                }
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
    }

    fn open_typed_archive_url(&mut self, cx: &mut Context<Self>) {
        let value = self.archive_url.read(cx).value();
        self.review_archive_download(value.trim(), cx);
    }

    fn review_archive_download(&mut self, url: &str, cx: &mut Context<Self>) {
        if self.busy() || !self.preferences_ready() {
            return;
        }
        if url.is_empty() {
            self.set_workflow_error("Paste an Internet Archive item or file URL.".into());
            cx.notify();
            return;
        }
        if !self.preferences.internet_archive_enabled() {
            self.set_workflow_error("Enable Internet Archive in Sources to open a URL.".into());
            self.open_source_settings(cx);
            return;
        }
        self.open_archive_url(url.to_owned(), cx);
    }

    fn open_archive_url(&mut self, url: String, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let preferences = self.preferences.clone();
        let activity = self.begin(Work::OpenArchiveUrl, cx);
        let mut writer = activity.clone();
        let job = cx.background_spawn(async move {
            Session::open_archive_url(&url, &preferences, &mut writer).map(|session| {
                let estimate = session.estimate();
                let row_count = session.review_rows().count();
                (session, estimate, row_count)
            })
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let _ = this.finish(&activity);
                match result {
                    Ok((session, estimate, row_count)) => {
                        this.legacy_workspace = false;
                        this.status = "Internet Archive file review ready".into();
                        this.document_title = session
                            .catalog_header()
                            .0
                            .filter(|name| !name.trim().is_empty())
                            .map(display_text)
                            .or(Some("Internet Archive".into()));
                        this.saved_plan_path = None;
                        this.download_only = false;
                        this.session = Some(session);
                        this.catalog_document = CatalogDocument::new();
                        this.catalog_context = catalog_picker::CatalogContext::default();
                        this.catalog_views.clear();
                        this.invalidate_batch_review(
                            "The opened document changed. Review the new download batch.".into(),
                        );
                        this.plan_stage = plan_flow::PlanStage::Review;
                        this.batch_sharing_page = None;
                        this.update_sharing_review();
                        this.estimate = Some(estimate);
                        this.catalog_selection.clear();
                        this.dismissed_catalog_items.clear();
                        this.last_discovery_scope = None;
                        this.document_path = None;
                        this.resume_workspace = None;
                        this.clear_workspace_review();
                        this.section = Section::Plan;
                        this.plan_scroll.set_offset(Point::default());
                        this.page = 0;
                        this.plan_filter = None;
                        this.reset_plan_panels();
                        this.torrent_review_page = None;
                        this.row_count = row_count;
                        this.update_plan_overview();
                        this.refresh_page(cx);
                        if this.is_archive_review(cx) && row_count == 1 {
                            this.table
                                .update(cx, |table, cx| table.set_selected_row(0, cx));
                        }
                    }
                    Err(error) => this.error = Some(error.to_string()),
                }
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        if self.busy()
            || self.session.is_none()
            || self.is_archive_review(cx)
            || !self.preferences_ready()
        {
            return;
        }
        if !self.preferences.has_configured_discovery() {
            self.set_workflow_error("Enable a source and choose where to search.".into());
            self.open_source_settings(cx);
            return;
        }
        self.run_discovery(DiscoveryScope::ConfiguredSources, cx);
    }

    fn run_discovery(&mut self, scope: DiscoveryScope, cx: &mut Context<Self>) {
        if !self.require_selected_catalog(cx) {
            return;
        }
        let preferences = self.preferences.clone();
        self.last_discovery_scope = Some(scope.clone());
        self.section = Section::Plan;
        let stop = Arc::new(AtomicBool::new(false));
        let check_torrents =
            matches!(scope, DiscoveryScope::ConfiguredSources) && self.find_checks_torrents();
        let work = if check_torrents {
            Work::SearchAndCheckTorrents(Arc::clone(&stop))
        } else {
            Work::Search(Arc::clone(&stop))
        };
        self.run_session(work, cx, move |session, output| {
            let progress = output.clone();
            let control = DiscoveryControl {
                stopped: &stop,
                on_progress: &mut |event| progress.report_discovery(event),
            };
            match scope {
                DiscoveryScope::ConfiguredSources if check_torrents => {
                    session.find_and_check_minerva(&preferences, output, control)
                }
                DiscoveryScope::ConfiguredSources => {
                    session.search_observed(&preferences, output, control)
                }
                DiscoveryScope::InternetArchiveItems(items) => {
                    session.search_internet_archive_observed(&preferences, &items, output, control)
                }
            }
        });
    }

    fn find_checks_torrents(&self) -> bool {
        self.preferences.is_enabled(SourceId::BitTorrentMagnet)
            && self.preferences.minerva_scopes().next().is_some()
    }

    fn retry_discovery(&mut self, cx: &mut Context<Self>) {
        if self
            .plan_overview
            .as_ref()
            .is_some_and(|overview| overview.has_remaining_discovery())
        {
            self.find_remaining_sources(self.catalog_document.active_id(), cx);
            return;
        }
        match self.last_discovery_scope.clone() {
            Some(DiscoveryScope::ConfiguredSources) => self.search(cx),
            Some(DiscoveryScope::InternetArchiveItems(items)) => {
                self.search_archive_items(items, cx)
            }
            None => self.search(cx),
        }
    }

    fn saved_sources_check_label(&self, default: &'static str) -> &'static str {
        if self
            .session
            .as_ref()
            .is_some_and(Session::has_more_saved_sources_to_check)
        {
            "Check next saved sources"
        } else {
            default
        }
    }

    fn check_saved_sources(&mut self, cx: &mut Context<Self>) {
        if !self.preferences_ready()
            || !self
                .session
                .as_ref()
                .is_some_and(Session::has_saved_sources)
        {
            return;
        }
        let preferences = self.preferences.clone();
        self.run_session(Work::CheckSources, cx, move |session, output| {
            session.check_saved_sources(&preferences, output)
        });
    }

    fn open_source_settings(&mut self, cx: &mut Context<Self>) {
        self.section_notice = None;
        self.section = Section::Sources;
        self.settings_tab = sources::SettingsTab::Sources;
        cx.notify();
    }

    fn apply_sharing_settings(&mut self, cx: &mut Context<Self>) {
        let settings = self.saved_sharing_settings();
        let settings = DesktopSharingSettings {
            enabled: self.preferences.is_enabled(SourceId::BitTorrentMagnet),
            bytes_per_second: settings.bytes_per_second,
            ratio_limit: settings.ratio_limit,
        };
        if let Some(runtime) = &self.sharing_runtime {
            if let Err(error) = runtime.configure(settings) {
                self.sharing_view.error = Some(error.to_string());
                cx.notify();
            }
            return;
        }
        let Some(root) = self
            .preferences_path
            .as_deref()
            .and_then(Path::parent)
            .map(|parent| parent.join("torrent-sharing"))
        else {
            return;
        };
        let runtime = match DesktopSharing::open(root, settings) {
            Ok(runtime) => runtime,
            Err(error) => {
                self.sharing_view.error = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        self.sharing_runtime = Some(runtime.clone());
        let executor = cx.background_executor().clone();
        let window = self.window;
        self._sharing_task = Some(cx.spawn(async move |this, cx| {
            loop {
                executor.timer(Duration::from_millis(400)).await;
                let is_closed = runtime.is_closed();
                let view = runtime.view();
                let close_window = this.update(cx, |this, cx| {
                    if this.sharing_view != view {
                        let visible = this.section == Section::Activity
                            || this.sharing_view.torrents.is_empty() != view.torrents.is_empty();
                        this.sharing_view = view;
                        if visible {
                            cx.notify();
                        }
                    }
                    this.closing_sharing && is_closed
                });
                match close_window {
                    Ok(true) => {
                        let _ = window.update(cx, |_, window, _| window.remove_window());
                        break;
                    }
                    Ok(false) if !is_closed => {}
                    _ => break,
                }
            }
        }));
    }

    fn finish_sharing_before_close(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(runtime) = &self.sharing_runtime else {
            return true;
        };
        if runtime.is_closed() {
            return true;
        }
        if !self.closing_sharing {
            match runtime.shutdown() {
                Ok(()) => {
                    self.closing_sharing = true;
                    self.status = "Finishing torrent sharing…".into();
                }
                Err(error) => self.error = Some(error.to_string()),
            }
            cx.notify();
        }
        false
    }

    fn set_download_only(&mut self, download_only: bool, cx: &mut Context<Self>) {
        if !self.busy() {
            self.download_only = download_only;
            cx.notify();
        }
    }

    fn set_give_back_dismissed(&mut self, dismissed: bool, cx: &mut Context<Self>) {
        self.give_back_dismissed = dismissed;
        cx.notify();
    }

    fn control_sharing(&mut self, hash: &str, control: SharingControl, cx: &mut Context<Self>) {
        let Some(runtime) = &self.sharing_runtime else {
            return;
        };
        let action = match control {
            SharingControl::Pause => TorrentShareAction::Pause,
            SharingControl::Resume => TorrentShareAction::Resume,
            SharingControl::Stop => TorrentShareAction::Stop,
        };
        if let Err(error) = runtime.control(hash, action) {
            self.sharing_view.error = Some(error.to_string());
            cx.notify();
        }
    }

    fn update_sharing_review(&mut self) {
        self.reviewed_sharing = self
            .session
            .as_ref()
            .map(|session| {
                session
                    .proposed_torrent_sharing(None)
                    .iter()
                    .map(sharing_payload)
                    .collect()
            })
            .unwrap_or_default();
    }

    fn sharing_enabled(&self) -> bool {
        !self.download_only
            && self.preferences.is_enabled(SourceId::BitTorrentMagnet)
            && self
                .sharing_runtime
                .as_ref()
                .is_some_and(|runtime| !runtime.is_closed())
    }

    fn start_download(&mut self, cx: &mut Context<Self>) {
        if self.busy()
            || !self.preferences_ready()
            || !self
                .session
                .as_ref()
                .is_some_and(Session::can_start_download)
        {
            return;
        }
        if let Some(review) = self
            .session
            .as_ref()
            .and_then(|session| session.saved_source_review(&self.preferences))
        {
            self.error = Some(review.reason().into());
            self.open_source_settings(cx);
            return;
        }
        let Some(folder) = input_path(&self.workspace, cx) else {
            self.set_workspace_error("Enter a download folder or use Browse.".into(), cx);
            cx.notify();
            return;
        };
        self.start_transfer(folder, DownloadAction::Batch, cx);
    }

    fn copy_exact_source_path(&mut self, cx: &mut Context<Self>) {
        let selected = self
            .selected_row
            .and_then(|row| self.table.read(cx).delegate().rows.get(row))
            .and_then(|row| row.index);
        let Some((session, selected)) = self.session.as_ref().zip(selected) else {
            return;
        };
        let Some(path) = session
            .review_rows()
            .find(|row| row.index == Some(selected))
            .and_then(|row| row.file_path)
        else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(path.to_owned()));
        self.error = None;
        self.status = "Source path copied".into();
        cx.notify();
    }

    fn request_stop(&mut self, cx: &mut Context<Self>) {
        if let Some(stop) = self.work.as_ref().and_then(Work::stop_flag) {
            stop.store(true, Ordering::Relaxed);
            cx.notify();
        }
    }

    fn choose_region(&mut self, region: Option<Region>, cx: &mut Context<Self>) {
        if self
            .session
            .as_ref()
            .is_some_and(|session| session.region() != region)
        {
            self.run_session(Work::SetRegion, cx, move |session, _| {
                session.set_region(region)
            });
        }
    }

    fn begin(&mut self, work: Work, cx: &mut Context<Self>) -> ActivityWriter {
        if matches!(
            work,
            Work::Open
                | Work::OpenArchiveUrl
                | Work::Search(_)
                | Work::SearchAndCheckTorrents(_)
                | Work::Choose
                | Work::Skip(_)
                | Work::SetRegion
                | Work::ExportCsv
                | Work::OpenWorkspace(_)
                | Work::VerifyHandoff
        ) {
            self.handoff = None;
        }
        if !matches!(work, Work::InspectArchives(_) | Work::ArchiveCopies(..)) {
            self.batch_flow.inspection = None;
        }
        let reports_activity = work.reports_activity();
        if reports_activity && !self.batch_flow.is_downloading() {
            self.show_batch_activity = false;
        }
        let output = ActivityWriter::default();
        self.active_activity_writer = Some(output.clone());
        if reports_activity {
            self.activity.clear();
            self.discovery_catalog = None;
            self.activity_revision = 0;
            self.show_activity_log = false;
        }
        if matches!(
            work,
            Work::Search(_) | Work::SearchAndCheckTorrents(_) | Work::FindRemainingSources(_)
        ) {
            self.discovery_progress = DiscoveryProgress::LoadingSources;
            self.show_download_results = false;
            self.discovery_log = None;
            self.activity_filter = None;
        }
        if matches!(work, Work::Download { .. }) && !self.batch_flow.is_downloading() {
            self.download_activity = None;
            self.torrent_activity_selection = torrent_activity::Selection::default();
        }
        if !matches!(
            work,
            Work::UpdateCatalogContext(_)
                | Work::ReadSavedRuns(_)
                | Work::VerifyBatchHandoff(_)
                | Work::Storage(..)
        ) {
            self.error = None;
            self.workspace_error = None;
            self.restart_review = None;
        }
        // Background readiness follows a preferences save and must keep its result.
        if !matches!(
            work,
            Work::UpdateCatalogContext(catalog_picker::ContextChange::Readiness)
        ) {
            self.section_notice = None;
        }
        self.work = Some(work);
        self.started = Some(Instant::now());
        self.elapsed = 0;
        self.observe_activity(reports_activity.then(|| output.clone()), cx);
        cx.notify();
        output
    }

    fn finish(&mut self, output: &ActivityWriter) -> Option<Work> {
        if !self
            .active_activity_writer
            .as_ref()
            .is_some_and(|current| current.same_stream(output))
        {
            return None;
        }
        self.started = None;
        if self.work.as_ref().is_some_and(Work::reports_activity) {
            self.update_activity(output);
        }
        self.active_activity_writer = None;
        self.work.take()
    }

    fn run_session(
        &mut self,
        work: Work,
        cx: &mut Context<Self>,
        run: impl FnOnce(&mut Session, &mut ActivityWriter) -> io::Result<()> + Send + 'static,
    ) {
        if self.busy() {
            return;
        }
        if !self.require_selected_catalog(cx) {
            return;
        }
        let Some(mut session) = self.session.take() else {
            return;
        };
        let changes_selection = matches!(
            work,
            Work::Search(_)
                | Work::SearchAndCheckTorrents(_)
                | Work::Choose
                | Work::Skip(_)
                | Work::SetRegion
        );
        let checks_torrent = matches!(work, Work::CheckTorrent(_));
        let discovery_preferences =
            matches!(work, Work::Search(_) | Work::SearchAndCheckTorrents(_))
                .then(|| self.preferences.clone());
        let (workspace_to_check, downloading) = match &work {
            Work::CheckWorkspace(folder) => (Some(folder.clone()), false),
            Work::Download { folder, .. } => (Some(folder.clone()), true),
            _ => (None, false),
        };
        let output = self.begin(work, cx);
        let started = Instant::now();
        let mut writer = output.clone();
        let mut catalog_document = self
            .catalog_document
            .active_id()
            .is_some()
            .then(|| std::mem::take(&mut self.catalog_document));
        let approval = self.batch_flow.approval.take();
        let approval_preferences = self.preferences.clone();
        let task = cx.background_spawn(async move {
            let result = run(&mut session, &mut writer);
            let mut session = Some(session);
            let sync = catalog_document
                .as_mut()
                .map_or(Ok(()), |document| document.sync_active(&mut session));
            let result = sync.and(result);
            let log = discovery_preferences.as_ref().zip(session.as_ref()).map(
                |(preferences, session)| RunLog::discovery(session, preferences, started.elapsed()),
            );
            let estimate = if changes_selection || (checks_torrent && result.is_ok()) {
                session.as_ref().map(Session::estimate)
            } else {
                None
            };
            let review = workspace_to_check
                .filter(|_| !downloading || writer.download_started())
                .map(|folder| {
                    let status = session
                        .as_ref()
                        .ok_or_else(|| {
                            io::Error::other(
                                "The catalog is no longer available for workspace review",
                            )
                        })
                        .and_then(|session| session.workspace_status(&folder));
                    status.map(|status| WorkspaceReview { folder, status })
                });
            let context = catalog_document.as_ref().map(|document| {
                catalog_picker::CatalogContext::from_document(document, &approval_preferences)
            });
            let approval = approval.map(|approval| {
                let check = catalog_document
                    .as_ref()
                    .ok_or_else(|| {
                        io::Error::other(
                            "The catalog document changed. Review the download batch again.",
                        )
                    })
                    .and_then(|document| {
                        approval
                            .run()
                            .check_draft(document.batch(), &approval_preferences)
                    });
                (approval, check)
            });
            (
                session,
                catalog_document,
                context,
                result,
                estimate,
                review,
                log,
                approval,
            )
        });
        self._task =
            Some(
                cx.spawn(async move |this, cx| {
                    let (
                        session,
                        document,
                        context,
                        result,
                        estimate,
                        workspace_review,
                        log,
                        approval,
                    ) = task.await;
                    let _ = this.update(cx, |this, cx| {
                        let archive_download =
                            session.as_ref().is_some_and(Session::is_archive_download);
                        if let Some(estimate) = estimate {
                            this.estimate = Some(estimate);
                            this.clear_workspace_review();
                            if !session.as_ref().is_some_and(Session::can_download) {
                                this.resume_workspace = None;
                            }
                        }
                        this.session = session;
                        if let Some(document) = document {
                            this.catalog_document = document;
                        }
                        if let Some(context) = context {
                            this.catalog_context = context;
                        }
                        if let Some((approval, check)) = approval {
                            this.restore_batch_approval(Some(approval), check);
                        }
                        if let Some(log) = log {
                            this.discovery_log = Some(log);
                        }
                        this.update_sharing_review();
                        let work = this.finish(&output);
                        if matches!(work, Some(Work::Download { .. }))
                            && let Some(activity) = &mut this.download_activity
                        {
                            activity.phase = match &result {
                                Ok(()) => DownloadPhase::Finished,
                                Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                                    DownloadPhase::Stopped
                                }
                                Err(_) => DownloadPhase::Failed,
                            };
                            if activity.failed > 0 && this.activity_filter.is_none() {
                                this.activity_filter =
                                    Some(retro_fetcher::application::RowOutcome::Failed.label());
                            }
                        }
                        let resets_review = matches!(
                            work,
                            Some(
                                Work::Search(_) | Work::SearchAndCheckTorrents(_) | Work::SetRegion
                            )
                        );
                        let checking_workspace = matches!(work, Some(Work::CheckWorkspace(_)));
                        match (work, result) {
                            (Some(Work::Suggest), Ok(())) => {
                                this.status = "Item review ready".into()
                            }
                            (Some(Work::Search(_)), Ok(())) => {
                                this.status = this
                                    .catalog_context
                                    .discovery_status(this.catalog_document.active_id());
                            }
                            (Some(Work::Search(_)), Err(error))
                                if error.kind() == io::ErrorKind::Interrupted =>
                            {
                                this.status = "Discovery stopped".into()
                            }
                            (Some(Work::SearchAndCheckTorrents(_)), Ok(())) => {
                                this.status = this
                                    .catalog_context
                                    .discovery_status(this.catalog_document.active_id());
                            }
                            (Some(Work::SearchAndCheckTorrents(_)), Err(error))
                                if error.kind() == io::ErrorKind::Interrupted =>
                            {
                                this.status = if this.discovery_progress
                            == DiscoveryProgress::CheckingTorrentMetadata
                        {
                            "Batch metadata check stopped. Already checked rows are available."
                        } else {
                            "Discovery stopped. Already checked rows are available."
                        }
                        .into();
                            }
                            (Some(Work::Compare), Ok(())) => {
                                this.comparison_open = true;
                                this.status = "Candidate comparison ready".into();
                            }
                            (Some(Work::FindMinerva), Ok(())) => {
                                this.comparison_open = true;
                                this.status = "MiNERVA search complete".into();
                            }
                            (Some(Work::Choose), Ok(())) => {
                                this.comparison_open = false;
                                this.status = "Candidate selected".into();
                            }
                            (Some(Work::CheckTorrent(_)), Ok(())) => {
                                this.comparison_open = false;
                                this.handoff = None;
                                this.status = "Torrent file selected".into();
                            }
                            (Some(Work::CheckTorrent(_)), Err(error))
                                if error.kind() == io::ErrorKind::Interrupted =>
                            {
                                this.status = "Torrent check stopped".into();
                            }
                            (Some(Work::Skip(skipped)), Ok(())) => {
                                this.comparison_open = false;
                                this.status = match (archive_download, skipped) {
                            (true, true) => "File excluded",
                            (true, false) => "File included",
                            (false, true) => "Row skipped",
                            (false, false) => {
                                "Row restored to review. Compare candidates to select a source."
                            }
                        }
                        .into();
                            }
                            (Some(Work::SetRegion), Ok(())) => {
                                this.plan_filter = None;
                                this.status = "Plan region updated".into();
                            }
                            (Some(Work::CheckSources), Ok(())) => {
                                this.status = "Saved source check finished".into()
                            }
                            (Some(Work::ExportPlan), Ok(())) => {
                                this.status = "Plan exported".into();
                            }
                            (Some(Work::ExportCsv), Ok(())) => {
                                this.status = "Review CSV exported".into()
                            }
                            (Some(Work::Download { action, .. }), Ok(())) => {
                                this.resume_workspace = None;
                                this.status = action.finished_label().into();
                            }
                            (Some(Work::Download { folder, .. }), Err(error))
                                if error.kind() == io::ErrorKind::Interrupted =>
                            {
                                this.resume_workspace = Some(folder);
                                this.status = "Stopped. Resume uses the same workspace.".into();
                            }
                            (Some(Work::Download { .. }), Err(error)) => {
                                if this.download_activity.is_none() {
                                    this.set_workspace_error(error.to_string(), cx);
                                } else {
                                    this.resume_workspace = None;
                                    this.error = Some(error.to_string());
                                }
                            }
                            (_, Err(error)) => this.error = Some(error.to_string()),
                            _ => {}
                        }
                        if let Some(review) = workspace_review {
                            this.set_workspace_review(review, cx);
                            if checking_workspace && this.workspace_review.is_some() {
                                this.status = "Workspace outcomes loaded".into();
                            }
                        }
                        if resets_review {
                            this.reset_review(cx);
                        } else {
                            this.update_review_rows(cx);
                        }
                        this.sync_catalog_browser(cx);
                        cx.notify();
                    });
                }),
            );
    }

    fn observe_activity(&mut self, output: Option<ActivityWriter>, cx: &mut Context<Self>) {
        let executor = cx.background_executor().clone();
        self._activity_task = Some(cx.spawn(async move |this, cx| {
            loop {
                executor.timer(Duration::from_millis(120)).await;
                if !matches!(
                    this.update(cx, |this, cx| {
                        let Some(started) = this.started else {
                            return false;
                        };
                        let elapsed = started.elapsed().as_secs();
                        let update = output
                            .as_ref()
                            .map(|output| this.update_activity(output))
                            .unwrap_or_default();
                        let handoff_changed = match this.work.as_ref() {
                            Some(Work::VerifyBatchHandoff(check)) => check.take_changed(),
                            Some(Work::Storage(_, check)) => check.take_changed(),
                            _ => false,
                        };
                        let elapsed_changed = this.elapsed != elapsed;
                        this.elapsed = elapsed;
                        if update.changed || handoff_changed || elapsed_changed {
                            // Local hash counters do not change table rows. Keep
                            // the existing timer, but avoid re-projecting the page
                            // on every Handoff chunk or elapsed-second update.
                            if update.queue_changed
                                || (this.active_handoff_progress().is_none()
                                    && !matches!(
                                        this.work,
                                        Some(Work::Storage(..) | Work::ArchiveCopies(..))
                                    ))
                            {
                                this.refresh_activity_page(cx);
                            }
                            cx.notify();
                        }
                        true
                    }),
                    Ok(true)
                ) {
                    break;
                }
            }
        }));
    }

    fn update_activity(&mut self, output: &ActivityWriter) -> ActivityUpdate {
        if !self
            .active_activity_writer
            .as_ref()
            .is_some_and(|current| current.same_stream(output))
        {
            return ActivityUpdate::default();
        }
        if self.batch_flow.is_downloading() {
            let Some(snapshot) = output.snapshot(self.batch_flow.activity_revision) else {
                return ActivityUpdate::default();
            };
            self.batch_flow.activity_revision = snapshot.revision;
            self.batch_flow.activity_lines = snapshot.lines;
            let queue_changed = snapshot
                .queue
                .is_some_and(|update| self.batch_flow.queue.apply(update));
            if let Some(mut download) = snapshot.download {
                download.phase = download.batch_phase();
                if self.batch_flow.activity.is_none() {
                    self.section = Section::Activity;
                }
                self.batch_flow.activity = Some(download);
                self.show_batch_activity = true;
            }
            return ActivityUpdate {
                changed: true,
                queue_changed,
            };
        }
        let Some(snapshot) = output.snapshot(self.activity_revision) else {
            return ActivityUpdate::default();
        };
        self.activity_revision = snapshot.revision;
        self.activity = snapshot.lines;
        if let Some(download) = snapshot.download {
            if self.download_activity.is_none()
                && let Some(Work::Download { folder, .. }) = &self.work
            {
                self.last_download_workspace = Some(folder.clone());
                self.handoff = None;
                self.show_download_results = true;
                self.activity_filter = None;
                self.section = Section::Activity;
            }
            self.download_activity = Some(download);
        }
        if let Some(discovery) = snapshot.discovery {
            self.discovery_progress = discovery;
        }
        if let Some(catalog) = snapshot.discovery_catalog {
            self.discovery_catalog = Some(catalog);
        }
        ActivityUpdate {
            changed: true,
            queue_changed: false,
        }
    }

    fn batch_activity_visible(&self) -> bool {
        self.batch_flow.is_downloading() || self.show_batch_activity
    }

    fn set_activity_filter(&mut self, filter: Option<&'static str>) {
        if self.batch_activity_visible() {
            self.batch_flow.activity_filter = filter;
        } else {
            self.activity_filter = filter;
        }
    }

    fn activity_torrent_selection_mut(&mut self) -> &mut torrent_activity::Selection {
        if self.batch_activity_visible() {
            &mut self.batch_flow.torrent_selection
        } else {
            &mut self.torrent_activity_selection
        }
    }

    fn reset_review(&mut self, cx: &mut Context<Self>) {
        self.page = 0;
        self.row_count = self
            .session
            .as_ref()
            .map_or(0, |session| session.review_rows().count());
        self.update_plan_overview();
        self.revalidate_torrent_page();
        self.refresh_page(cx);
    }

    fn refresh_page(&mut self, cx: &mut Context<Self>) {
        self.update_visible_review_rows(cx);
        self.selected_row = None;
        self.row_details_scroll.set_offset(Point::default());
        self.comparison_open = false;
        self.restart_review = None;
        self.table.update(cx, |table, cx| {
            table.clear_selection(cx);
            if !table.delegate().rows.is_empty() {
                table.scroll_to_row(0, cx);
            }
            cx.notify();
        });
        cx.notify();
    }

    fn update_review_rows(&mut self, cx: &mut Context<Self>) {
        self.update_plan_overview();
        self.revalidate_torrent_page();
        self.project_review_rows(true, cx);
    }

    fn update_plan_overview(&mut self) {
        if let Some(session) = &self.session {
            self.plan_overview = (!session.is_archive_download())
                .then(|| PlanOverview::from_session(session, &self.preferences));
        }
    }

    fn displayed_row_count(&self) -> usize {
        self.plan_filter
            .zip(self.plan_overview.as_ref())
            .map_or(self.row_count, |(filter, overview)| overview.count(filter))
    }

    fn update_visible_review_rows(&mut self, cx: &mut Context<Self>) {
        self.project_review_rows(false, cx);
    }

    fn set_plan_filter(&mut self, filter: Option<CoverageFilter>, cx: &mut Context<Self>) {
        self.plan_filter = filter;
        self.page = 0;
        self.project_review_rows(true, cx);
    }

    fn project_review_rows(&mut self, reveal_selection: bool, cx: &mut Context<Self>) {
        // Background work temporarily owns the session. Keep its displayed rows
        // until the session returns and can be rendered from current preferences.
        let Some(session) = &self.session else {
            return;
        };
        let archive_download = session.is_archive_download();
        let review = self.current_workspace_review(cx);
        let selected = self
            .selected_row
            .and_then(|index| self.table.read(cx).delegate().rows.get(index))
            .and_then(|row| row.index);
        let sort = self
            .table
            .read(cx)
            .delegate()
            .sort
            .filter(|sort| sort.column < 3 || review.is_some());
        let ordered = ordered_review_rows(
            session.review_rows_with_preferences(Some(&self.preferences)),
            self.plan_filter,
            sort,
            archive_download,
            |index| {
                review
                    .and_then(|review| review.row(index))
                    .map(|row| row.outcome)
            },
        );
        let last_page = ordered.len().saturating_sub(1) / PAGE_SIZE;
        let mut page = self.page.min(last_page);
        if reveal_selection
            && let Some(selected) = selected
            && let Some(position) = ordered
                .iter()
                .position(|(row, _)| row.index == Some(selected))
        {
            page = position / PAGE_SIZE;
        }
        let rows: Vec<_> = ordered
            .into_iter()
            .skip(page * PAGE_SIZE)
            .take(PAGE_SIZE)
            .map(|(row, outcome)| {
                let mut entry = ReviewEntry::from(row);
                entry.last_outcome = outcome;
                entry
            })
            .collect();
        let has_review = review.is_some();
        let retained = selected
            .and_then(|selected| rows.iter().position(|entry| entry.index == Some(selected)));
        self.page = page;
        self.plan_sort = sort;
        let selection_changed = retained != self.selected_row;
        self.selected_row = retained;
        if selection_changed && retained.is_none() {
            self.row_details_scroll.set_offset(Point::default());
            self.comparison_open = false;
            self.restart_review = None;
        }
        self.table.update(cx, |table, cx| {
            let columns_changed = table.delegate().archive_download != archive_download
                || table.delegate().workspace_checked != has_review;
            table.delegate_mut().archive_download = archive_download;
            table.delegate_mut().workspace_checked = has_review;
            table.delegate_mut().sort = sort;
            table.delegate_mut().rows = rows;
            if columns_changed {
                table.refresh(cx);
                table.scroll_to_col(0, cx);
            }
            if selection_changed {
                if let Some(index) = retained {
                    table.set_selected_row(index, cx);
                } else {
                    table.clear_selection(cx);
                }
            }
            cx.notify();
        });
        cx.notify();
    }

    fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        self.appearance.toggle();
        theme::apply(self.appearance.mode(), cx);
        cx.notify();
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active_plan_ready = self.plan_overview.as_ref().map_or_else(
            || {
                self.estimate
                    .as_ref()
                    .map_or(0, |estimate| estimate.selected)
            },
            |overview| overview.count(CoverageFilter::Selected),
        );
        let (plan_ready, document_title) = self
            .catalog_context
            .sidebar_plan_context(active_plan_ready, self.document_title.clone());
        let charcoal = cx.theme().sidebar;
        let selected_surface = cx.theme().sidebar_accent;
        let secondary_text = cx.theme().sidebar_foreground;
        let light_text = cx.theme().sidebar_accent_foreground;
        v_flex()
            .w(px(212.))
            .flex_shrink_0()
            .gap_2()
            .p_3()
            .bg(charcoal)
            .text_color(light_text)
            .child(
                v_flex()
                    .gap_1()
                    .px_2()
                    .py_2()
                    .child(
                        h_flex()
                            .gap_1()
                            .text_lg()
                            .font_bold()
                            .italic()
                            .child("Retro")
                            .child(
                                div()
                                    .text_color(cx.theme().sidebar_primary)
                                    .child("Fetcher"),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(secondary_text)
                            .child("Find · verify · hand off"),
                    ),
            )
            .child(
                v_flex().gap_1().children(
                    [
                        (
                            Section::BrowseCatalogs,
                            "nav-catalog-browser",
                            "Browse catalogs",
                            IconName::Search,
                        ),
                        (Section::Plan, "nav-plan", "Plan", IconName::FileText),
                        (
                            Section::Catalog,
                            "nav-archive",
                            "Internet Archive",
                            IconName::Globe,
                        ),
                        (
                            Section::Sources,
                            "nav-settings",
                            "Settings",
                            IconName::Settings,
                        ),
                        (
                            Section::Handoff,
                            "nav-handoff",
                            "Retro Distro handoff",
                            IconName::FolderOpen,
                        ),
                        (
                            Section::Activity,
                            "nav-activity",
                            "Activity",
                            IconName::ChartPie,
                        ),
                    ]
                    .into_iter()
                    .map(|(section, id, label, icon)| {
                        let badge = match section {
                            Section::Plan if plan_ready > 0 => Some((
                                presentation::grouped(plan_ready),
                                format!(
                                    "Plan, {} with selected sources",
                                    count_label(plan_ready, "row", "rows")
                                ),
                            )),
                            Section::Activity => self.activity_badge(),
                            _ => None,
                        };
                        let active = self.section == section;
                        let style = ButtonCustomVariant::new(cx)
                            .foreground(if active { light_text } else { secondary_text })
                            .hover(selected_surface)
                            .active(cx.theme().sidebar_border);
                        let accessible_name = badge
                            .as_ref()
                            .map_or_else(|| label.to_owned(), |(_, name)| name.clone());
                        Button::new(id)
                            .when(section == Section::Sources, |button| {
                                button.debug_selector(|| "nav-settings".into())
                            })
                            .when(section == Section::Activity, |button| {
                                button.debug_selector(|| "nav-activity".into())
                            })
                            .w_full()
                            .h(px(40.))
                            .text_sm()
                            .font_semibold()
                            .custom(style)
                            .when(active, |button| button.bg(selected_surface))
                            .toggled(active)
                            .accessibility_label(accessible_name)
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap_1()
                                    .justify_between()
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .child(if active {
                                                Icon::new(IconName::Check)
                                                    .with_size(px(14.))
                                                    .text_color(cx.theme().sidebar_primary)
                                            } else {
                                                Icon::new(icon).with_size(px(14.))
                                            })
                                            .child(label),
                                    )
                                    .when_some(badge, |row, (count, _)| {
                                        row.child(
                                            div()
                                                .px_1()
                                                .rounded(cx.theme().radius)
                                                .bg(cx.theme().sidebar_border)
                                                .text_color(light_text)
                                                .text_xs()
                                                .child(count),
                                        )
                                    }),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if this.run_picker.is_some() {
                                    this.cancel_run_picker(cx);
                                }
                                if this.section != section
                                    && let Some(notice) = &mut this.section_notice
                                {
                                    notice.also_visible_in = None;
                                }
                                if section == Section::BrowseCatalogs {
                                    this.open_catalog_browser(cx);
                                } else {
                                    if section == Section::Sources && this.section != section {
                                        this.request_settings_panel_focus(window, cx);
                                    }
                                    this.section = section;
                                    this.restart_review = None;
                                    if section == Section::Plan {
                                        this.refresh_catalog_readiness(cx);
                                    }
                                    cx.notify();
                                }
                            }))
                    }),
                ),
            )
            .child(
                v_flex()
                    .mt_auto()
                    .flex_shrink_0()
                    .min_w_0()
                    .gap_2()
                    .pt_3()
                    .border_t_1()
                    .border_color(cx.theme().sidebar_border)
                    .text_xs()
                    .text_color(secondary_text)
                    .child(
                        div()
                            .px_2()
                            .font_family(cx.theme().mono_font_family.clone())
                            .child(self.build_label.clone()),
                    )
                    .when_some(document_title.as_ref(), |footer, title| {
                        footer.child(
                            div()
                                .id("sidebar-document-title")
                                .px_2()
                                .truncate()
                                .font_semibold()
                                .tooltip(full_text_tooltip(title.clone()))
                                .child(Text::new("active-document-title".into(), title.clone())),
                        )
                    })
                    .child(self.render_theme_control(cx)),
            )
    }

    fn render_theme_control(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = self.appearance.mode().is_dark();
        let current = if dark { "Dark" } else { "Light" };
        let target = if dark {
            "Use light theme"
        } else {
            "Use dark theme"
        };
        let style = ButtonCustomVariant::new(cx)
            .foreground(cx.theme().sidebar_accent_foreground)
            .hover(cx.theme().sidebar_accent)
            .active(cx.theme().sidebar_border);
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .px_2()
                    .justify_between()
                    .child("Appearance")
                    .child(current),
            )
            .child(
                Button::new("sidebar-theme-toggle")
                    .w_full()
                    .h(px(36.))
                    .custom(style)
                    .icon(if dark { IconName::Sun } else { IconName::Moon })
                    .label(target)
                    .toggled(dark)
                    .accessibility_label(format!("{current} theme is on. {target}."))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_theme(cx))),
            )
            .when_some(self.appearance.notice(), |control, notice| {
                control.child(
                    div()
                        .id("theme-preference-notice")
                        .truncate()
                        .tooltip(full_text_tooltip(notice.to_owned().into()))
                        .px_2()
                        .text_xs()
                        .text_color(cx.theme().sidebar_accent_foreground)
                        .child(notice.to_owned()),
                )
            })
    }

    fn render_archive_url_input(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.busy();
        h_flex()
            .gap_2()
            .child(
                div().min_w_0().flex_1().child(
                    Input::new(&self.archive_url)
                        .font_family(cx.theme().mono_font_family.clone())
                        .aria_label("Internet Archive item or file URL")
                        .disabled(busy),
                ),
            )
            .child(
                Button::new("open-archive-url")
                    .label("Review URL")
                    .disabled(busy || !self.preferences_ready())
                    .on_click(cx.listener(|this, _, _, cx| this.open_typed_archive_url(cx))),
            )
    }

    fn render_activity(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.batch_activity_visible() {
            return self.render_unified_activity(cx).into_any_element();
        }
        let batch_active = self.batch_activity_visible();
        // All keeps the last catalog editor attached. Its results and workspace
        // belong to that catalog alone, even when the editor is still populated.
        let all_catalogs = self.catalogs_overview_visible();
        let download = if batch_active {
            self.batch_flow.activity.as_ref()
        } else {
            self.download_activity.as_ref().filter(|_| !all_catalogs)
        };
        let folder = if batch_active {
            self.batch_flow.activity_folder.as_deref()
        } else {
            self.last_download_workspace.as_deref()
        };
        let activity_lines: &[String] = if batch_active {
            &self.batch_flow.activity_lines
        } else if all_catalogs && self.discovery_catalog.is_none() {
            // Continuation searches identify each catalog in the same stream.
            &[]
        } else {
            &self.activity
        };
        let activity_filter = if batch_active {
            self.batch_flow.activity_filter
        } else {
            self.activity_filter
        };
        let show_activity_log = if batch_active {
            self.batch_flow.show_activity_log
        } else {
            self.show_activity_log
        };
        let torrent_selection = if batch_active {
            self.batch_flow.torrent_selection
        } else {
            self.torrent_activity_selection
        };
        let log = if all_catalogs {
            None
        } else if batch_active || self.show_download_results {
            download.and_then(|download| download.log.as_deref())
        } else {
            self.discovery_log.as_ref()
        };
        let torrents = self
            .sharing_view
            .torrents
            .iter()
            .map(|status| SharingTorrent {
                key: status.info_hash.clone(),
                payload: status
                    .review
                    .as_ref()
                    .map(sharing_payload)
                    .unwrap_or_else(|| SharingPayload {
                        info_hash: status.info_hash.clone(),
                        members: Vec::new(),
                    }),
                stopped_label: status.stopped_label.clone(),
                snapshot: status.snapshot,
                state: match status.state {
                    TorrentShareState::Checking => SharingState::Checking,
                    TorrentShareState::Sharing => SharingState::Sharing,
                    TorrentShareState::Paused => SharingState::Paused,
                    TorrentShareState::Stopped => SharingState::Stopped,
                    TorrentShareState::RatioStopped => SharingState::RatioStopped,
                    TorrentShareState::NeedsReview => SharingState::NeedsReview,
                    TorrentShareState::Unavailable => SharingState::Unavailable,
                },
                pending: status.pending,
                error: status.error.clone(),
                resume_available: status.resume_available,
            })
            .collect::<Vec<_>>();
        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .child(div().text_xl().font_bold().child("Activity"))
            .when(
                self.batch_flow.activity.is_some()
                    || self.batch_flow.last_run.is_some()
                    || !self.show_batch_activity,
                |body| {
                    body.child(
                        h_flex()
                            .gap_2()
                            .child(
                                presentation::selected_filter("activity-batch-scope", batch_active)
                                    .small()
                                    .label("Batch activity")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_batch_activity = true;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                presentation::selected_filter("activity-catalog-scope", !batch_active)
                                    .small()
                                    .label("Catalog activity")
                                    .disabled(self.batch_flow.is_downloading())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_batch_activity = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                },
            )
            .when(batch_active, |body| {
                let review = if self.batch_flow.is_downloading() {
                    self.batch_flow.review.as_deref()
                } else {
                    self.batch_flow
                        .last_run
                        .as_ref()
                        .map(|run| run.review.as_ref())
                };
                body.when_some(review, |body, review| {
                    body.child(div().text_sm().child(format!(
                        "Reviewed batch · {} · {}",
                        count_label(review.summary.catalogs, "catalog", "catalogs"),
                        count_label(review.summary.components, "component", "components")
                    )))
                })
            })
            .when_some(self.sharing_view.error.as_ref(), |body, error| {
                body.child(div().text_sm().child(error.clone()))
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .gap_3()
                    .text_sm()
                    .when(all_catalogs, |body| {
                        let guidance = if self.batch_flow.last_run.is_some() || self.batch_flow.activity.is_some() {
                            "Choose a catalog above for its results, or open Batch activity for the full run."
                        } else {
                            "Choose a catalog above to see its source searches and downloads."
                        };
                        body.child(div().text_color(cx.theme().muted_foreground).child(guidance))
                    })
                    .when_some(download, |body, download| {
                        body.child(download_activity::render(download, folder, cx))
                            .when(!download.torrents.groups.is_empty(), |body| {
                                body.child(torrent_activity::render(
                                    &download.torrents,
                                    torrent_selection,
                                    download.phase,
                                    cx,
                                ))
                            })
                    })
                    .when(
                        !batch_active
                            && !all_catalogs
                            && !self.busy()
                            && self.show_download_results
                            && self.last_download_workspace.as_ref()
                                == input_path(&self.workspace, cx).as_ref()
                            && self.last_download_workspace.is_some(),
                        |body| {
                            body.child(
                                Button::new("review-download-workspace")
                                    .small()
                                    .label("Review workspace")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_approved_workspace(cx)
                                    })),
                            )
                        },
                    )
                    .when_some(log.filter(|log| log.total != 0), |body, log| {
                        body.child(activity_log::render(log, activity_filter, cx))
                    })
                    .child(sharing::render_give_back(
                        &torrents,
                        self.give_back_dismissed,
                        Some(px(224.)),
                        cx,
                    ))
                    .when(!activity_lines.is_empty(), |body| {
                        body.child(
                            Button::new("toggle-activity-log")
                                .label(if show_activity_log {
                                    "Hide diagnostics"
                                } else {
                                    "Show diagnostics"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if this.batch_activity_visible() {
                                        this.batch_flow.show_activity_log =
                                            !this.batch_flow.show_activity_log;
                                    } else {
                                        this.show_activity_log = !this.show_activity_log;
                                    }
                                    cx.notify();
                                })),
                        )
                    })
                    .when(
                        !all_catalogs
                            && log.is_none_or(|log| log.total == 0)
                            && activity_lines.is_empty()
                            && download.is_none()
                            && torrents.is_empty()
                            && self
                                .work
                                .as_ref()
                                .is_none_or(|work| !work.reports_activity()),
                        |body| {
                            body.child(
                                v_flex()
                                    .gap_2()
                                    .items_start()
                                    .child(
                                        div().text_color(cx.theme().muted_foreground).child(
                                            if self.session.is_some() {
                                                "No activity for this catalog yet. Open Plan to review its sources."
                                            } else {
                                                "Open a catalog in Plan to see its source searches and downloads."
                                            },
                                        ),
                                    )
                                    .when(self.batch_flow.last_run.is_some() || self.batch_flow.activity.is_some(), |empty| {
                                        empty.child(div().child("Open Batch activity above for the full run and file results."))
                                    })
                                    .child(
                                        Button::new("activity-go-to-plan")
                                            .label("Go to Plan")
                                            .primary()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.section = Section::Plan;
                                                this.restart_review = None;
                                                cx.notify();
                                            })),
                                    ),
                            )
                        },
                    )
                    .when(show_activity_log, |body| {
                        body.children(activity_lines.iter().cloned().map(|line| div().child(line)))
                    })
                    .overflow_y_scrollbar()
                    .id("activity-lines"),
            )
            .into_any_element()
    }

    // Picker and input validation can fail before a new worker starts.
    fn set_workflow_error(&mut self, message: String) {
        self.section_notice = None;
        self.error = Some(message);
    }

    fn show_section_notice(
        &mut self,
        section: Section,
        tone: presentation::Tone,
        message: impl Into<String>,
    ) {
        self.section_notice = Some(SectionNotice {
            section,
            also_visible_in: (self.section != section).then_some(self.section),
            tone,
            message: message.into(),
        });
    }

    fn idle_footer(&self) -> (presentation::Tone, &str) {
        use presentation::Tone;

        if cfg!(target_os = "macos") && self.picker_open {
            return (Tone::Info, "Waiting for macOS file picker…");
        }
        if self.run_picker.is_some() {
            return (Tone::Info, "Choose the saved run to continue");
        }
        if let Some(notice) = &self.section_notice
            && (notice.section == self.section || notice.also_visible_in == Some(self.section))
        {
            return (notice.tone, &notice.message);
        }
        if self.section == Section::Sources
            && let Some(error) = self
                .preference_validation_error
                .as_deref()
                .or(self.preference_io_error.as_deref())
        {
            return (Tone::Error, error);
        }
        if let Some(error) = &self.error {
            return (Tone::Error, error);
        }
        let tone = self
            .batch_flow
            .inspection
            .as_ref()
            .map_or(Tone::Info, archive_inspection::Inspection::tone);
        (tone, &self.status)
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.work.as_ref();
        let handoff_progress = self.active_handoff_progress();
        // Catalog scopes, the run picker and partial restart review replace the batch card.
        let has_progress_card = self.run_picker.is_none()
            && match self.section {
                Section::Activity => {
                    self.batch_activity_visible()
                        && self
                            .batch_flow
                            .recovery
                            .as_ref()
                            .and_then(|review| review.restart.as_ref())
                            .is_none()
                }
                Section::Handoff => self.batch_handoff_visible(),
                _ => false,
            };
        let storage_progress = self.active_storage_progress();
        let storage_action = match active {
            Some(Work::Storage(action, _)) => Some(*action),
            _ => None,
        };
        let (tone, status) = active.map_or_else(
            || {
                let (tone, message) = self.idle_footer();
                (tone, message.to_owned())
            },
            |work| {
                let elapsed = download_activity::clock(self.elapsed);
                let stopping = work
                    .stop_flag()
                    .is_some_and(|stop| stop.load(Ordering::Relaxed));
                let work_label = work.label(self.is_archive_review(cx));
                let message = if let Some(progress) = &handoff_progress {
                    let phase = if stopping {
                        work_label
                    } else {
                        handoff_view::progress_title(progress)
                    };
                    match handoff_view::progress_files(progress) {
                        Some(files) if !has_progress_card => format!(
                            "{phase} · {files} · {elapsed} · {} read",
                            handoff_view::progress_bytes(progress)
                        ),
                        Some(files) => format!("{phase} · {files} · {elapsed}"),
                        None => format!("{phase} · {elapsed}"),
                    }
                } else if let Some(progress) = &storage_progress {
                    let phase = if stopping {
                        work_label
                    } else {
                        progress.phase.label()
                    };
                    format!(
                        "{phase} · {} · {elapsed}",
                        storage::progress_detail(progress)
                    )
                } else if !stopping
                    && self.batch_flow.is_downloading()
                    && self
                        .batch_flow
                        .activity
                        .as_ref()
                        .is_some_and(|run| run.phase == DownloadPhase::Finalizing)
                {
                    format!("Checking run outcomes · {elapsed}")
                } else {
                    format!("{work_label} · {elapsed}")
                };
                (presentation::Tone::Info, message)
            },
        );
        v_flex()
            .px_5()
            .py_3()
            .gap_1()
            .border_t_1()
            .border_color(cx.theme().status_bar_border)
            .bg(cx.theme().status_bar)
            .when_some(
                handoff_progress
                    .as_ref()
                    .filter(|_| !has_progress_card)
                    .and_then(|progress| progress.current_path.as_deref()),
                |footer, path| footer.child(presentation::current_file(path, cx)),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(tone.footer(status, cx))
                    .when(cfg!(target_os = "macos") && self.picker_open, |row| {
                        row.child(
                            Button::new("cancel-file-picker")
                                .small()
                                .label("Cancel picker")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cancel_picker(cx);
                                })),
                        )
                    })
                    .when(
                        self.section == Section::Plan
                            && self.plan_stage == plan_flow::PlanStage::Review
                            && self.plan_review_tab != plan_flow::PlanReviewTab::TorrentFiles
                            && !self.catalogs_overview_visible()
                            && active.is_none()
                            && self
                                .session
                                .as_ref()
                                .and_then(Session::torrent_batch_review)
                                .is_some(),
                        |row| {
                            row.child(
                                Button::new("show-torrent-review-from-status")
                                    .debug_selector(|| "plan-footer-torrent-files".into())
                                    .small()
                                    .label("Review torrent files")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        torrent_review::reveal_files(this, window, cx);
                                    })),
                            )
                        },
                    )
                    .when_some(
                        active
                            .and_then(Work::stop_flag)
                            .map(|stop| stop.load(Ordering::Relaxed)),
                        |row, stopping| {
                            row.child(
                                Button::new("stop-current-work")
                                    .debug_selector(|| "stop-current-work".into())
                                    .label(if stopping { "Stopping" } else { "Stop" })
                                    .disabled(stopping)
                                    .on_click(cx.listener(|this, _, _, cx| this.request_stop(cx))),
                            )
                        },
                    ),
            )
            .when_some(storage_action, |footer, action| {
                footer.child(
                    div()
                        .debug_selector(|| "storage-stop-guidance".into())
                        .min_w_0()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .whitespace_normal()
                        .child(action.stop_guidance()),
                )
            })
            .when(
                active.is_some_and(|work| {
                    work.reports_activity() && !matches!(work, Work::Download { .. })
                }),
                |footer| {
                    footer.when_some(self.activity.last().cloned(), |footer, line| {
                        footer.child(
                            div()
                                .text_sm()
                                .truncate()
                                .text_color(cx.theme().muted_foreground)
                                .child(line),
                        )
                    })
                },
            )
    }
}

fn sharing_payload(review: &TorrentShareReview) -> SharingPayload {
    let mut shown = std::collections::HashSet::new();
    SharingPayload {
        info_hash: review.info_hash.clone(),
        members: review
            .members
            .iter()
            .filter(|member| shown.insert(member.index))
            .map(|member| SharingMember {
                path: member.path.clone(),
                bytes: member.bytes,
            })
            .collect(),
    }
}

fn has_more_below(scroll: &ScrollHandle) -> bool {
    scroll.max_offset().y + scroll.offset().y > px(1.)
}

impl Render for FetcherWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.run_picker.is_some() {
            self.focus_run_picker(window, cx);
        } else {
            self.restore_requested_plan_focus(window, cx);
            self.restore_requested_activity_focus(window, cx);
            self.restore_requested_settings_focus(window, cx);
        }
        let content = if self.run_picker.is_some() {
            self.render_run_picker(cx).into_any_element()
        } else {
            match self.section {
                Section::BrowseCatalogs => self.catalog_browser.clone().into_any_element(),
                Section::Plan => self.render_plan(cx).into_any_element(),
                Section::Catalog => self.render_catalog(cx).into_any_element(),
                Section::Sources => self.render_sources(cx).into_any_element(),
                Section::Handoff => self.render_handoff(cx).into_any_element(),
                Section::Activity => self.render_activity(cx).into_any_element(),
            }
        };
        h_flex()
            .size_full()
            .items_stretch()
            .bg(plan_background(cx))
            .text_color(cx.theme().foreground)
            .child(self.render_sidebar(cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .when(self.run_picker.is_none(), |view| {
                        view.children(self.incoming_request_view(cx))
                    })
                    .when(
                        self.run_picker.is_none()
                            && (self.section == Section::Catalog
                                || (self.section == Section::Handoff
                                    && !self.batch_handoff_visible())
                                || (self.section == Section::Activity
                                    && !self.batch_activity_visible())),
                        |view| view.child(self.render_catalog_context(cx)),
                    )
                    .child(div().flex_1().min_h_0().child(content))
                    .child(self.render_footer(cx)),
            )
    }
}

fn input_path(input: &Entity<InputState>, cx: &App) -> Option<PathBuf> {
    let value = input.read(cx).value();
    let value = value.trim();
    (!value.is_empty()).then(|| PathBuf::from(value))
}

fn read_download_workspace(
    folder: &Path,
    run_id: &str,
    preferences: &SourcePreferences,
    stopped: &AtomicBool,
) -> io::Result<OpenedDownload> {
    batch_flow::check_stopped(stopped)?;
    match BatchRun::open_workspace_run(folder, run_id) {
        Ok((run, saved_path)) => {
            let fingerprint = run
                .saved_plan_sha256()
                .ok_or_else(|| io::Error::other("The approved batch has no saved identity"))?
                .to_owned();
            let (sharing_choice, sharing_error) = match run.saved_sharing_choice(folder) {
                Ok(choice) => (choice, None),
                Err(error) => (None, Some(error)),
            };
            let draft = BatchSession::open_plan(&saved_path)?;
            let approval = BatchApproval::restore(run, &draft, preferences)?;
            // The exact saved identity is already resolved above. Full output
            // preflight is required for a new Start or explicit folder check,
            // not for reading historical outcomes.
            let check = approval
                .run()
                .check_draft(&draft, preferences)
                .and_then(|()| sharing_error.map_or(Ok(()), Err));
            batch_flow::check_stopped(stopped)?;
            let status = approval.run().workspace_status(folder);
            let queue = QueueSeed::from_run(
                approval.run(),
                folder,
                0,
                status.as_ref().ok(),
                DownloadPhase::Finished,
            )?;
            let (document, session) = CatalogDocument::from_batch(draft)?;
            let context = catalog_picker::CatalogContext::from_document(&document, preferences);
            Ok(OpenedDownload {
                document,
                context,
                session,
                saved_path,
                status,
                batch: Some(OpenedBatch {
                    approval,
                    fingerprint,
                    sharing_choice,
                    check,
                    queue,
                }),
            })
        }
        Err(batch_error) => match Session::open_workspace_run(folder, run_id) {
            Ok((session, saved_path)) => {
                batch_flow::check_stopped(stopped)?;
                let status = session.workspace_status(folder);
                Ok(OpenedDownload {
                    document: CatalogDocument::new(),
                    context: catalog_picker::CatalogContext::default(),
                    session: Some(session),
                    saved_path,
                    batch: None,
                    status,
                })
            }
            Err(_) => Err(batch_error),
        },
    }
}
