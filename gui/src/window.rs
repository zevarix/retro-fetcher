use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui_base::{InteractiveElementExt as _, Scrollbar, ScrollbarMode, StyledExt};
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::table::{DataTable, TableEvent, TableState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::{
    BatchEstimate, DesktopSharing, DesktopSharingSettings, DesktopSharingView, DiscoveryControl,
    DiscoveryProgress, Region, Session, SourcePreferences, SourceReview, TorrentShareAction,
    TorrentShareReview, TorrentShareState,
};
use retro_fetcher::sources::SourceId;

mod sources;

use crate::activity::{ActivityWriter, DownloadActivity, DownloadPhase, RunLog};
use crate::catalog_browser::CatalogBrowser;
use crate::catalog_document::CatalogDocument;
use crate::picker::{self, OpenKind};
use crate::review::{CoverageFilter, PAGE_SIZE, ReviewEntry, ReviewTable, display_text};
use crate::theme;

mod activity_log;
mod batch;
mod catalog;
mod catalog_picker;
mod document;
mod download_activity;
mod handoff;
mod plan_overview;
mod recovery;
mod sharing;
mod torrent_activity;
mod torrent_review;

use batch::ReviewExport;
use document::{full_text_tooltip, middle_elide_path, path_text, remember_recent_dat};
use handoff::HandoffReview;
use plan_overview::{PlanOverview, plan_accent, plan_action, plan_background, plan_card};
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

#[derive(Clone, Copy)]
enum InputKind {
    Dat,
    Plan,
}

impl InputKind {
    fn from_path(path: &Path) -> Self {
        if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
        {
            Self::Plan
        } else {
            Self::Dat
        }
    }

    fn open(self, path: &Path) -> io::Result<Session> {
        match self {
            Self::Dat => Session::open_dat(path),
            Self::Plan => Session::open_plan(path),
        }
    }
}

enum OpenInput {
    File(PathBuf, InputKind),
    Workspace(PathBuf),
    ArchiveUrl {
        url: String,
        preferences: SourcePreferences,
    },
}

#[derive(Clone)]
enum DiscoveryScope {
    ConfiguredSources,
    InternetArchiveItems(Vec<String>),
}

enum Work {
    Open,
    OpenWorkspace,
    OpenArchiveUrl,
    Suggest,
    Search(Arc<AtomicBool>),
    SearchAndCheckTorrents(Arc<AtomicBool>),
    Compare,
    FindMinerva,
    Choose,
    CheckTorrent(Arc<AtomicBool>),
    Skip(bool),
    SetRegion,
    SelectCatalog,
    CheckSources,
    ExportPlan,
    ExportCsv,
    CheckWorkspace(PathBuf),
    VerifyHandoff,
    Download {
        folder: PathBuf,
        stop: Arc<AtomicBool>,
        action: DownloadAction,
    },
}

impl Work {
    fn label(&self, archive_review: bool) -> &'static str {
        match self {
            Self::Open => "Opening file",
            Self::OpenWorkspace => "Opening approved workspace",
            Self::OpenArchiveUrl => "Reading Internet Archive listing",
            Self::Suggest => "Checking Internet Archive items",
            Self::Search(stop) if stop.load(Ordering::Relaxed) => "Stopping",
            Self::Search(_) => "Finding candidates",
            Self::Compare => "Comparing candidates",
            Self::FindMinerva => "Searching MiNERVA catalogs",
            Self::Choose => "Selecting candidate",
            Self::Download { stop, .. }
            | Self::CheckTorrent(stop)
            | Self::SearchAndCheckTorrents(stop)
                if stop.load(Ordering::Relaxed) =>
            {
                "Stopping"
            }
            Self::CheckTorrent(_) => "Checking torrent metadata",
            Self::SearchAndCheckTorrents(_) => "Finding and checking torrents",
            Self::Skip(true) if archive_review => "Excluding file",
            Self::Skip(false) if archive_review => "Including file",
            Self::Skip(true) => "Skipping row",
            Self::Skip(false) => "Restoring row",
            Self::SetRegion => "Updating plan region",
            Self::SelectCatalog => "Selecting catalog",
            Self::CheckSources => "Checking saved sources",
            Self::ExportPlan => "Exporting plan",
            Self::ExportCsv => "Exporting review CSV",
            Self::CheckWorkspace(_) => "Reading workspace outcomes",
            Self::VerifyHandoff => "Rechecking verified files",
            Self::Download { action, .. } => action.running_label(),
        }
    }

    fn stop_flag(&self) -> Option<&AtomicBool> {
        match self {
            Self::Download { stop, .. }
            | Self::CheckTorrent(stop)
            | Self::Search(stop)
            | Self::SearchAndCheckTorrents(stop) => Some(stop),
            _ => None,
        }
    }

    fn reports_activity(&self) -> bool {
        matches!(
            self,
            Self::OpenArchiveUrl
                | Self::Suggest
                | Self::Search(_)
                | Self::SearchAndCheckTorrents(_)
                | Self::Compare
                | Self::FindMinerva
                | Self::CheckSources
                | Self::Download { .. }
        )
    }
}

pub(crate) struct FetcherWindow {
    section: Section,
    appearance: theme::Preference,
    window: AnyWindowHandle,
    document: Entity<InputState>,
    recent_dats: VecDeque<PathBuf>,
    // The original native path and the editable field's representation of it.
    recent_dat_choice: Option<(PathBuf, SharedString)>,
    archive_url: Entity<InputState>,
    workspace: Entity<InputState>,
    new_source: Entity<InputState>,
    github_release: Entity<InputState>,
    minerva_scope: Entity<InputState>,
    catalog_item: Entity<InputState>,
    catalog_selection: Vec<String>,
    dismissed_catalog_items: std::collections::HashSet<String>,
    last_discovery_scope: Option<DiscoveryScope>,
    session: Option<Session>,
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
    show_size_distribution: bool,
    plan_scroll: ScrollHandle,
    row_details_scroll: ScrollHandle,
    torrent_review_anchor: ScrollAnchor,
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
    sharing: sources::SharingInputs,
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
    activity: Vec<String>,
    activity_revision: u64,
    discovery_progress: DiscoveryProgress,
    download_activity: Option<DownloadActivity>,
    torrent_activity_selection: torrent_activity::Selection,
    show_activity_log: bool,
    show_download_results: bool,
    discovery_log: Option<RunLog>,
    activity_filter: Option<&'static str>,
    build_label: SharedString,
    status: String,
    error: Option<String>,
    workspace_error: Option<(Option<PathBuf>, String)>,
    picker_open: bool,
    _table_subscription: Subscription,
    _catalog_browser_subscription: Subscription,
    _catalog_admission_task: Option<Task<()>>,
    _document_subscription: Subscription,
    _workspace_subscription: Subscription,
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
        let revision = env!("RETRO_FETCHER_BUILD_REVISION");
        let revision = revision.get(..7).unwrap_or(revision);
        let suffix = if env!("RETRO_FETCHER_BUILD_DIRTY") == "true" {
            " · local edits"
        } else {
            ""
        };
        let build_label = format!("{} · {revision}{suffix}", env!("CARGO_PKG_VERSION"));
        window.set_window_title(&format!("Retro Fetcher {build_label}"));
        let document =
            cx.new(|cx| InputState::new(window, cx).placeholder("DAT, DAT ZIP, or plan path"));
        let document_subscription = cx.subscribe(&document, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.recent_dat_choice = None;
                cx.notify();
            }
        });
        let catalog_browser = cx.new(|cx| CatalogBrowser::new(window, cx));
        let catalog_browser_subscription = cx.subscribe(&catalog_browser, |this, _, event, cx| {
            this.handle_catalog_browser_event(event, cx);
        });
        let archive_url = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Paste an Internet Archive item or file URL")
        });
        let workspace = cx.new(|cx| InputState::new(window, cx).placeholder("Download folder"));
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
            appearance,
            window: window.window_handle(),
            document,
            recent_dats: VecDeque::new(),
            recent_dat_choice: None,
            archive_url,
            workspace,
            new_source,
            github_release,
            minerva_scope,
            catalog_item,
            catalog_selection: Vec::new(),
            dismissed_catalog_items: std::collections::HashSet::new(),
            last_discovery_scope: None,
            session: None,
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
            show_size_distribution: false,
            torrent_review_anchor: ScrollAnchor::for_handle(plan_scroll.clone()),
            plan_scroll,
            row_details_scroll: ScrollHandle::new(),
            torrent_review_page: None,
            torrent_files_scroll: ScrollHandle::new(),
            page: 0,
            row_count: 0,
            preferences: SourcePreferences::default(),
            saved_preferences: None,
            preferences_path: SourcePreferences::local_path(),
            preferences_dirty: false,
            loading_preferences: false,
            preferences_read_failed: false,
            saving_preferences: false,
            sharing: sources::SharingInputs::new(window, cx),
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
            activity: Vec::new(),
            activity_revision: 0,
            discovery_progress: DiscoveryProgress::LoadingSources,
            download_activity: None,
            torrent_activity_selection: torrent_activity::Selection::default(),
            show_activity_log: false,
            show_download_results: false,
            discovery_log: None,
            activity_filter: None,
            build_label: build_label.into(),
            status: "Ready".into(),
            error: None,
            workspace_error: None,
            picker_open: false,
            _table_subscription: table_subscription,
            _catalog_browser_subscription: catalog_browser_subscription,
            _catalog_admission_task: None,
            _document_subscription: document_subscription,
            _workspace_subscription: workspace_subscription,
            _task: None,
            _picker_task: None,
            _activity_task: None,
            _preferences_task: None,
        };
        view.load_preferences(cx);
        view
    }

    fn busy(&self) -> bool {
        self.work.is_some() || self.picker_open || self.catalog_importing
    }

    fn is_archive_review(&self, cx: &App) -> bool {
        self.table.read(cx).delegate().archive_download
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
        cx.notify();
    }

    fn browse_document(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.picker_open = true;
        let document = self.document_input_path(cx);
        let receiver = picker::open(
            cx,
            OpenKind::Document,
            document.as_deref().and_then(Path::parent),
        );
        let window = self.window;
        self._picker_task = Some(cx.spawn(async move |this, cx| {
            let selection = receiver.await;
            let _ = this.update(cx, |this, cx| {
                this.picker_open = false;
                match selection {
                    Ok(Some(path)) => {
                        this.recent_dat_choice = None;
                        let _ = window.update(cx, |_, window, cx| {
                            this.document.update(cx, |input, cx| {
                                input.set_value(path.to_string_lossy().into_owned(), window, cx);
                            });
                        });
                        let kind = InputKind::from_path(&path);
                        this.open_input(OpenInput::File(path, kind), cx);
                    }
                    Err(error) => this.error = Some(error.to_string()),
                    Ok(None) => {}
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn open_typed_document(&mut self, kind: InputKind, cx: &mut Context<Self>) {
        if let Some(path) = self.document_input_path(cx) {
            self.open_input(OpenInput::File(path, kind), cx);
        } else {
            self.error = Some("Enter a file path or choose Browse.".into());
            cx.notify();
        }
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
            self.error = Some("Paste an Internet Archive item or file URL.".into());
            cx.notify();
            return;
        }
        if !self.preferences.internet_archive_enabled() {
            self.error = Some("Enable Internet Archive in Sources to open a URL.".into());
            self.open_source_settings(cx);
            return;
        }
        self.open_input(
            OpenInput::ArchiveUrl {
                url: url.to_owned(),
                preferences: self.preferences.clone(),
            },
            cx,
        );
    }

    fn open_input(&mut self, input: OpenInput, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let opening_dat = matches!(&input, OpenInput::File(_, InputKind::Dat));
        let work = match input {
            OpenInput::File(..) => Work::Open,
            OpenInput::Workspace(..) => Work::OpenWorkspace,
            OpenInput::ArchiveUrl { .. } => Work::OpenArchiveUrl,
        };
        let activity = self.begin(work, cx);
        let mut writer = activity.clone();
        let job = cx.background_spawn(async move {
            let (path, workspace, result) = match input {
                OpenInput::File(path, kind) => {
                    let result = kind.open(&path);
                    (Some(path), None, result)
                }
                OpenInput::Workspace(folder) => match Session::open_workspace(&folder) {
                    Ok((session, path)) => (Some(path), Some(folder), Ok(session)),
                    Err(error) => (None, None, Err(error)),
                },
                OpenInput::ArchiveUrl { url, preferences } => (
                    None,
                    None,
                    Session::open_archive_url(&url, &preferences, &mut writer),
                ),
            };
            let result = result.map(|session| {
                let estimate = session.estimate();
                let row_count = session.review_rows().count();
                let review = workspace.as_ref().map(|folder| {
                    session
                        .workspace_status(folder)
                        .map(|status| WorkspaceReview {
                            folder: folder.clone(),
                            status,
                        })
                });
                (session, estimate, row_count, review)
            });
            (path, workspace, result)
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let (path, workspace, result) = job.await;
            let _ = this.update(cx, |this, cx| {
                let _ = this.finish(&activity);
                match result {
                    Ok((session, estimate, row_count, review)) => {
                        this.status = if workspace.is_some() {
                            "Approved workspace opened"
                        } else if session.is_archive_download() {
                            "Internet Archive file review ready"
                        } else {
                            "File opened"
                        }
                        .into();
                        if opening_dat && let Some(path) = path.as_deref() {
                            remember_recent_dat(&mut this.recent_dats, path);
                        }
                        this.document_title = session
                            .catalog_header()
                            .0
                            .filter(|name| !name.trim().is_empty())
                            .map(display_text)
                            .or_else(|| {
                                path.as_ref()
                                    .and_then(|path| path.file_name())
                                    .map(|name| display_text(&name.to_string_lossy()))
                            })
                            .or_else(|| {
                                session
                                    .is_archive_download()
                                    .then(|| "Internet Archive".into())
                            });
                        this.saved_plan_path = session.saved_plan_sha256().and(path.clone());
                        this.download_only = false;
                        this.session = Some(session);
                        this.catalog_document = CatalogDocument::new();
                        this.catalog_context = catalog_picker::CatalogContext::default();
                        this.catalog_views.clear();
                        this.sync_catalog_browser(cx);
                        this.update_sharing_review();
                        this.estimate = Some(estimate);
                        this.catalog_selection.clear();
                        this.dismissed_catalog_items.clear();
                        this.last_discovery_scope = None;
                        this.document_path = path;
                        this.resume_workspace = workspace;
                        this.clear_workspace_review();
                        if let Some(review) = review {
                            this.set_workspace_review(review, cx);
                        }
                        this.section = Section::Plan;
                        this.plan_scroll.set_offset(Point::default());
                        this.page = 0;
                        this.plan_filter = None;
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
            self.section = Section::Sources;
            self.error = Some("Enable a source and choose where to search.".into());
            cx.notify();
            return;
        }
        self.run_discovery(DiscoveryScope::ConfiguredSources, cx);
    }

    fn run_discovery(&mut self, scope: DiscoveryScope, cx: &mut Context<Self>) {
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
        match self.last_discovery_scope.clone() {
            Some(DiscoveryScope::ConfiguredSources) => self.search(cx),
            Some(DiscoveryScope::InternetArchiveItems(items)) => {
                self.search_archive_items(items, cx)
            }
            None => {}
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
        self.section = Section::Sources;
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
                | Work::OpenWorkspace
                | Work::VerifyHandoff
        ) {
            self.handoff = None;
        }
        let reports_activity = work.reports_activity();
        let output = ActivityWriter::default();
        if reports_activity {
            self.activity.clear();
            self.activity_revision = 0;
            self.show_activity_log = false;
        }
        if matches!(work, Work::Search(_) | Work::SearchAndCheckTorrents(_)) {
            self.discovery_progress = DiscoveryProgress::LoadingSources;
            self.show_download_results = false;
            self.discovery_log = None;
            self.activity_filter = None;
        }
        if matches!(work, Work::Download { .. }) {
            self.download_activity = None;
            self.torrent_activity_selection = torrent_activity::Selection::default();
        }
        self.error = None;
        self.workspace_error = None;
        self.restart_review = None;
        self.work = Some(work);
        self.started = Some(Instant::now());
        self.elapsed = 0;
        self.observe_activity(reports_activity.then(|| output.clone()), cx);
        cx.notify();
        output
    }

    fn finish(&mut self, output: &ActivityWriter) -> Option<Work> {
        self.started = None;
        if self.work.as_ref().is_some_and(Work::reports_activity) {
            self.update_activity(output);
        }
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
        if self.catalogs_overview_visible() {
            self.error = Some("Select a catalog in Plan before running this action.".into());
            self.section = Section::Plan;
            cx.notify();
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
            let context = catalog_document
                .as_ref()
                .map(catalog_picker::CatalogContext::from_document);
            (
                session,
                catalog_document,
                context,
                result,
                estimate,
                review,
                log,
            )
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let (session, document, context, result, estimate, workspace_review, log) = task.await;
            let _ = this.update(cx, |this, cx| {
                let archive_download = session.as_ref().is_some_and(Session::is_archive_download);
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
                    Some(Work::Search(_) | Work::SearchAndCheckTorrents(_) | Work::SetRegion)
                );
                let checking_workspace = matches!(work, Some(Work::CheckWorkspace(_)));
                match (work, result) {
                    (Some(Work::Suggest), Ok(())) => this.status = "Item review ready".into(),
                    (Some(Work::Search(_)), Ok(())) => {
                        this.status = "Candidate review ready".into()
                    }
                    (Some(Work::Search(_)), Err(error))
                        if error.kind() == io::ErrorKind::Interrupted =>
                    {
                        this.status = "Discovery stopped".into()
                    }
                    (Some(Work::SearchAndCheckTorrents(_)), Ok(())) => {
                        this.status = "Torrent batch review ready".into();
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
                        this.torrent_review_page = None;
                        this.status = "Plan region updated".into();
                    }
                    (Some(Work::CheckSources), Ok(())) => {
                        this.status = "Saved source check finished".into()
                    }
                    (Some(Work::ExportPlan), Ok(())) => {
                        this.status = "Plan exported".into();
                    }
                    (Some(Work::ExportCsv), Ok(())) => this.status = "Review CSV exported".into(),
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
        }));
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
                        let changed = output
                            .as_ref()
                            .is_some_and(|output| this.update_activity(output))
                            || this.elapsed != elapsed;
                        this.elapsed = elapsed;
                        if changed {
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

    fn update_activity(&mut self, output: &ActivityWriter) -> bool {
        let Some(snapshot) = output.snapshot(self.activity_revision) else {
            return false;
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
        true
    }

    fn reset_review(&mut self, cx: &mut Context<Self>) {
        self.page = 0;
        self.row_count = self
            .session
            .as_ref()
            .map_or(0, |session| session.review_rows().count());
        self.update_plan_overview();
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
        self.update_visible_review_rows(cx);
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
        let last_page = self.displayed_row_count().saturating_sub(1) / PAGE_SIZE;
        let page = self.page.min(last_page);
        let rows: Vec<_> = session
            .review_rows_with_preferences(Some(&self.preferences))
            .filter(|row| {
                self.plan_filter
                    .is_none_or(|filter| CoverageFilter::from_row(row) == Some(filter))
            })
            .skip(page * PAGE_SIZE)
            .take(PAGE_SIZE)
            .map(|row| {
                let outcome = review
                    .zip(row.index)
                    .and_then(|(review, index)| review.row(index))
                    .map(|row| row.outcome);
                let mut entry = ReviewEntry::from(row);
                entry.last_outcome = outcome;
                entry
            })
            .collect();
        let has_review = review.is_some();
        let retained = if self.plan_filter.is_some() && selected.is_some() {
            rows.iter().position(|entry| entry.index == selected)
        } else {
            self.selected_row
        };
        self.page = page;
        let selection_changed = retained != self.selected_row;
        if selection_changed {
            self.selected_row = retained;
            self.row_details_scroll.set_offset(Point::default());
            self.comparison_open = false;
            self.restart_review = None;
        }
        self.table.update(cx, |table, cx| {
            let columns_changed = table.delegate().archive_download != archive_download
                || table.delegate().workspace_checked != has_review;
            table.delegate_mut().archive_download = archive_download;
            table.delegate_mut().workspace_checked = has_review;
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
        let plan_ready = self.plan_overview.as_ref().map_or_else(
            || {
                self.estimate
                    .as_ref()
                    .map_or(0, |estimate| estimate.selected)
            },
            |overview| overview.count(CoverageFilter::Selected),
        );
        let activity_progress = match self.work.as_ref() {
            Some(Work::Download { .. }) => self
                .download_activity
                .as_ref()
                .filter(|download| download.rows > 0)
                .map(|download| (download.processed(), download.rows)),
            Some(Work::Search(_) | Work::SearchAndCheckTorrents(_)) => self
                .discovery_progress
                .rows()
                .filter(|rows| rows.total > 0)
                .map(|rows| (rows.completed, rows.total)),
            _ => None,
        };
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
                                plan_ready.to_string(),
                                format!("Plan, {plan_ready} rows with selected sources"),
                            )),
                            Section::Activity => activity_progress.map(|(processed, total)| {
                                (
                                    format!("{processed}/{total}"),
                                    format!("Activity, {processed} of {total} rows processed"),
                                )
                            }),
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
                                            .child(Icon::new(icon).with_size(px(14.)))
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
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if section == Section::BrowseCatalogs {
                                    this.open_catalog_browser(cx);
                                } else {
                                    this.section = section;
                                    this.restart_review = None;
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
                    .child(div().px_2().child(self.build_label.clone()))
                    .when_some(self.document_title.as_ref(), |footer, title| {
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

    fn render_plan(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let scroll = self.plan_scroll.clone();
        let more_below = has_more_below(&scroll);
        v_flex()
            .size_full()
            .min_h_0()
            .bg(plan_background(cx))
            .child(self.render_catalog_context(cx))
            .child(
                v_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .on_children_prepainted(move |_, window, _| {
                        if has_more_below(&scroll) != more_below {
                            window.request_animation_frame();
                        }
                    })
                    .child(
                        v_flex()
                            .id("plan-scroll")
                            .w_full()
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.plan_scroll)
                            .lock_scroll_axis()
                            .child(if self.catalogs_overview_visible() {
                                self.render_catalog_overview(cx).into_any_element()
                            } else {
                                self.render_plan_content(cx).into_any_element()
                            }),
                    )
                    .child(Scrollbar::vertical(&self.plan_scroll).mode(ScrollbarMode::Always)),
            )
            .child(
                div()
                    .h(px(22.))
                    .flex_shrink_0()
                    .text_center()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .when(more_below, |hint| {
                        hint.child(Text::new("plan-more-below".into(), "↓ More below".into()))
                    }),
            )
    }

    fn render_plan_content(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.busy();
        let discovery_stopping = match &self.work {
            Some(Work::Search(stop) | Work::SearchAndCheckTorrents(stop)) => {
                Some(stop.load(Ordering::Relaxed))
            }
            _ => None,
        };
        let has_plan = self.session.is_some();
        let archive_download = self.is_archive_review(cx);
        let selection_empty = self.archive_selection_empty(cx);
        let can_download = self.session.as_ref().is_some_and(Session::can_download);
        let can_start = self
            .session
            .as_ref()
            .is_some_and(Session::can_start_download);
        let has_saved_sources = self
            .session
            .as_ref()
            .is_some_and(Session::has_saved_sources);
        let source_review = self
            .session
            .as_ref()
            .and_then(|session| session.saved_source_review(&self.preferences));
        let ready_to_choose_workspace =
            !busy && can_start && self.preferences_ready() && source_review.is_none();
        let torrent_review = self
            .session
            .as_ref()
            .and_then(Session::torrent_batch_review);
        let torrent_files = torrent_review.as_ref().zip(self.torrent_review_page);
        let page_start = self.page * PAGE_SIZE;
        let displayed_rows = self.displayed_row_count();
        let page_end = (page_start + PAGE_SIZE).min(displayed_rows);
        let typed_document = self.document_input_path(cx);
        let loaded_path = self.document_path.as_ref().and_then(|path| {
            let text = path_text(path);
            let preview = middle_elide_path(&text);
            (Some(path) != typed_document.as_ref() || preview != text).then_some((text, preview))
        });
        let workspace = input_path(&self.workspace, cx);
        let workspace_checked = self.current_workspace_review(cx).is_some();
        let resume = self
            .resume_workspace
            .as_ref()
            .filter(|folder| Some(*folder) == workspace.as_ref());
        v_flex()
            .w_full()
            .flex_none()
            .gap_3()
            .p_4()
            .pr_6()
            .child(
                h_flex()
                    .gap_3()
                    .child(div().w(px(4.)).h(px(26.)).bg(plan_accent(cx)).rounded_full())
                    .child(div().text_size(px(28.)).font_bold().child(if archive_download {
                        "Internet Archive download"
                    } else {
                        "Plan"
                    })),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(self.render_document_input(cx))
                    .child(
                        Button::new("browse-document")
                            .label("Browse…")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| this.browse_document(cx))),
                    )
                    .child(
                        Button::new("open-dat")
                            .label("Open DAT")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_typed_document(InputKind::Dat, cx)
                            })),
                    )
                    .child(
                        Button::new("open-plan")
                            .label("Open plan")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_typed_document(InputKind::Plan, cx)
                            })),
                    ),
            )
            .child(self.render_archive_url_input(cx))
            .when_some(loaded_path, |view, (path, preview)| {
                view.child(
                    div()
                        .id("loaded-document-path")
                        .text_sm()
                        .truncate()
                        .text_color(cx.theme().muted_foreground)
                        .tooltip(full_text_tooltip(path.into()))
                        .child(Text::new(
                            "loaded-document".into(),
                            format!("Loaded · {preview}").into(),
                        )),
                )
            })
            .when_some(self.plan_overview.as_ref(), |view, overview| {
                view.when_some(overview.render_region(busy, cx), |view, region| view.child(region))
                    .child(overview.render(self.plan_filter, self.show_size_distribution, busy || !self.preferences_ready(), cx))
            })
            .when_some(discovery_stopping, |view, stopping| {
                view.child(plan_overview::render_discovery(
                    self.discovery_progress,
                    stopping,
                    cx,
                ))
            })
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .when(!archive_download, |view| {
                        view.child(
                            Button::new("suggest-catalog-items")
                                .label("Suggest items")
                                .disabled(busy || !has_plan || !self.preferences_ready())
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.suggest_items(None, cx)),
                                ),
                        )
                        .child(
                            Button::new("find-candidates")
                                .label(if self.find_checks_torrents() {
                                    "Find and check torrents"
                                } else {
                                    "Find candidates"
                                })
                                .custom(plan_action(cx))
                                .disabled(busy || !has_plan || !self.preferences_ready())
                                .on_click(cx.listener(|this, _, _, cx| this.search(cx))),
                        )
                    })
                    .when(has_saved_sources, |view| {
                        view.child(
                            Button::new("check-saved-sources")
                                .label(self.saved_sources_check_label(if archive_download {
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
                    .child(div().flex_1())
                    .when_some(self.plan_filter, |row, filter| {
                        row.child(
                            div()
                                .text_sm()
                                .font_semibold()
                                .child(format!("Filter · {}", filter.label())),
                        )
                    })
                    .when(displayed_rows > 0, |row| {
                        let records = if archive_download { "Files" } else { "Rows" };
                        row.child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(format!(
                                    "{records} {}–{} of {}",
                                    page_start + 1,
                                    page_end,
                                    displayed_rows
                                )),
                        )
                    })
                    .when(displayed_rows > PAGE_SIZE, |row| {
                        row.child(
                            Button::new("previous-rows")
                                .label("Previous rows")
                                .small()
                                .disabled(busy || self.page == 0)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.page = this.page.saturating_sub(1);
                                    this.refresh_page(cx);
                                })),
                        )
                        .child(
                            Button::new("next-rows")
                                .label("Next rows")
                                .small()
                                .disabled(busy || page_end == displayed_rows)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.page += 1;
                                    this.refresh_page(cx);
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .h(px(300.))
                    .flex_shrink_0()
                    .min_w_0()
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(plan_card(cx))
                    .overflow_hidden()
                    .when(displayed_rows > 0, |area| {
                        area.child(
                            DataTable::new(&self.table)
                                .accessibility_label(if archive_download {
                                    "Internet Archive file review"
                                } else {
                                    "Plan ROM candidates"
                                })
                                .stripe(true)
                                .when(!archive_download, |table| table.header_row_height(px(30.)))
                                .with_size(px(if archive_download { 32. } else { 46. }))
                                .scrollbar_mode(ScrollbarMode::Always),
                        )
                    })
                    .when(displayed_rows == 0, |area| {
                        area.child(
                            v_flex()
                                .size_full()
                                .items_center()
                                .justify_center()
                                .gap_2()
                                .px_4()
                                .child(div().text_lg().font_semibold().child(if self.plan_filter.is_some() {
                                    "No rows in this coverage category"
                                } else if has_plan {
                                    "No review rows in this file"
                                } else {
                                    "Open a catalog or plan"
                                }))
                                .when(!has_plan, |empty| {
                                    empty.child(
                                        div()
                                            .text_sm()
                                            .text_color(cx.theme().muted_foreground)
                                            .child("Choose catalogs from the mirror, or open a local DAT, FixDAT, ZIP or saved plan."),
                                    )
                                    .child(Button::new("empty-browse-catalogs")
                                        .label("Browse catalogs")
                                        .custom(plan_action(cx))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.open_catalog_browser(cx);
                                        })))
                                }),
                        )
                    }),
            )
            .when(displayed_rows > 0, |view| view.child(self.render_details(cx)))
            .when_some(torrent_review.as_ref(), |view, review| {
                view.child(
                    div()
                        .id("torrent-review-anchor")
                        .anchor_scroll(Some(self.torrent_review_anchor.clone()))
                        .child(torrent_review::render_summary(
                            review,
                            self.torrent_review_page,
                            cx,
                        )),
                )
            })
            .when_some(torrent_files, |view, (review, page)| {
                view.child(torrent_review::render_files(
                    review,
                    page,
                    &self.torrent_files_scroll,
                    cx,
                ))
            })
            .when(self.preferences.is_enabled(SourceId::BitTorrentMagnet), |view| {
                view.child(sharing::render_sharing_review(
                    &self.reviewed_sharing, !self.sharing_enabled(),
                    busy || self.sharing_runtime.as_ref().is_none_or(DesktopSharing::is_closed), cx,
                ))
            })
            .when(!self.sharing_view.torrents.is_empty(), |view| view.child(
                Button::new("show-sharing")
                    .label("Torrent sharing")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.section = Section::Activity;
                        cx.notify();
                    }))
            ))
            .when(self.document_path.is_some() || archive_download, |view| {
                view.child(
                    h_flex()
                        .gap_2()
                        .child(div().flex_1().min_w_0().child(self.render_estimate(cx)))
                        .child(
                            Button::new("export-review-csv")
                                .label("Export review CSV…")
                                .disabled(busy || !has_plan)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.save_review(ReviewExport::Csv, cx);
                                })),
                        )
                        .child(
                            Button::new("save-plan")
                                .label(if self.catalog_context.catalogs.len() > 1 {
                                    "Export catalog plan…"
                                } else {
                                    "Export plan…"
                                })
                                .disabled(busy || !has_plan || selection_empty)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.save_review(ReviewExport::Plan, cx);
                                })),
                        ),
                )
            })
            .child(
                h_flex()
                    .gap_2()
                    .child(div().text_sm().child("Download folder"))
                    .child(
                        div().min_w_0().flex_1().child(
                            Input::new(&self.workspace)
                                .aria_label("Download folder")
                                .disabled(busy),
                        ),
                    )
                    .child(
                        Button::new("browse-workspace")
                            .label("Browse…")
                            .accessibility_label("Browse for a download folder")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| this.browse_workspace(cx))),
                    ),
            )
            .child(
                div()
                    .min_h(px(44.))
                    .text_sm()
                    .map(|note| match &self.workspace_error {
                        Some((_, error)) => note.text_color(cx.theme().link).child(error.clone()),
                        None => note.text_color(cx.theme().muted_foreground).child(concat!(
                            "For a new run, choose an empty folder or type a new folder path. ",
                            "Retro Fetcher creates the new folder when you start. ",
                            "To resume, choose the previous folder and select Open workspace.",
                        )),
                    }),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("open-approved-workspace")
                            .label("Open workspace")
                            .disabled(busy || workspace.is_none())
                            .on_click(cx.listener(|this, _, _, cx| this.open_approved_workspace(cx))),
                    )
                    .child(
                        Button::new("check-workspace")
                            .label("Check workspace")
                            .disabled(busy || !can_download || workspace.is_none())
                            .on_click(cx.listener(|this, _, _, cx| this.check_workspace(cx))),
                    )
                    .child(
                        Button::new("start-download")
                            .label(if self.sharing_enabled() && !self.reviewed_sharing.is_empty() {
                                "Download and share"
                            } else if workspace_checked || resume.is_some() {
                                "Resume download"
                            } else {
                                "Start download"
                            })
                            .custom(plan_action(cx))
                            .disabled(!ready_to_choose_workspace || workspace.is_none())
                            .on_click(cx.listener(|this, _, _, cx| this.start_download(cx))),
                    ),
            )
            .when(ready_to_choose_workspace && workspace.is_none(), |view| {
                view.child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .child("Choose a download folder to continue"),
                )
            })
            .when(workspace_checked, |view| {
                view.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("Last recorded outcomes. Downloads recheck existing files before reuse."),
                )
            })
            .when_some(resume.filter(|_| !workspace_checked), |view, folder| {
                view.child(
                    div()
                        .text_sm()
                        .truncate()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("Resume in {}", folder.display())),
                )
            })
            .when_some(source_review, |view, review| {
                view.child(
                    h_flex()
                        .gap_2()
                        .text_sm()
                        .child(div().child(review.reason()))
                        .child(
                            Button::new("review-saved-source-settings")
                                .small()
                                .label("Review Sources")
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.open_source_settings(cx)),
                                ),
                        ),
                )
            })
            .when(has_plan && !can_start, |view| {
                view.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(if selection_empty {
                            "Include at least one file to download."
                        } else {
                            "Choose a source for at least one file to start downloads."
                        }),
                )
            })
    }

    fn render_dat_expectations(&self, row: &ReviewEntry, cx: &mut Context<Self>) -> Stateful<Div> {
        let hashes = [
            ("expected-sha256", "SHA-256", row.sha256.as_ref()),
            ("expected-sha1", "SHA-1", row.sha1.as_ref()),
            ("expected-md5", "MD5", row.md5.as_ref()),
            ("expected-crc32", "CRC32", row.crc32.as_ref()),
        ];
        v_flex()
            .id("dat-expectations")
            .role(Role::Group)
            .aria_label("Expected from DAT")
            .gap_1()
            .p_2()
            .rounded(cx.theme().radius)
            .bg(cx.theme().muted)
            .child(
                h_flex()
                    .gap_2()
                    .justify_between()
                    .child(div().font_semibold().child(Text::new(
                        "expected-dat-heading".into(),
                        "Expected from DAT".into(),
                    )))
                    .when_some(row.index, |header, index| {
                        header.child(
                            Button::new("copy-dat-names")
                                .small()
                                .label("Copy set / ROM names")
                                .tooltip("Copy the full set and ROM names")
                                .disabled(self.session.is_none())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let Some(row) = this.session.as_ref().and_then(|session| {
                                        session.review_rows().find(|row| row.index == Some(index))
                                    }) else {
                                        return;
                                    };
                                    let names = format!("{}\n{}", row.set, row.rom);
                                    cx.write_to_clipboard(ClipboardItem::new_string(names));
                                    this.status = "Set and ROM names copied".into();
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(Text::new(
                "expected-dat-size".into(),
                row.size.map_or_else(
                    || "Size unavailable".into(),
                    |bytes| format!("Size {bytes} bytes").into(),
                ),
            ))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .children(hashes.into_iter().filter_map(|(id, label, hash)| {
                        hash.map(|hash| Text::new(id.into(), format!("{label} {hash}").into()))
                    })),
            )
    }

    fn render_details(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("plan-row-details")
            .role(Role::Group)
            .aria_label("Selected row details")
            .relative()
            .flex_shrink_0()
            .max_h(px(264.))
            .border_1()
            .border_color(cx.theme().border)
            .bg(plan_card(cx))
            .rounded(cx.theme().radius)
            .child(
                v_flex()
                    .id("plan-row-details-scroll")
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.row_details_scroll)
                    .lock_scroll_axis()
                    .child(self.render_details_content(cx)),
            )
            .child(Scrollbar::vertical(&self.row_details_scroll).mode(ScrollbarMode::Always))
    }

    fn render_details_content(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let archive_download = self.is_archive_review(cx);
        let selected = self
            .selected_row
            .and_then(|index| self.table.read(cx).delegate().rows.get(index).cloned());
        let panel = v_flex().flex_shrink_0().gap_1().p_3().pr_5().text_sm();
        let Some(row) = selected else {
            return panel
                .text_color(cx.theme().muted_foreground)
                .child(if archive_download {
                    "Select a file to review its listing and choose whether to include it."
                } else {
                    "Select a ROM to review its source and expected hashes."
                });
        };
        let comparison = self
            .session
            .as_ref()
            .and_then(Session::comparison)
            .filter(|comparison| {
                !archive_download && self.comparison_open && Some(comparison.row) == row.index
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
                h_flex()
                    .gap_2()
                    .child(div().font_bold().flex_1().min_w_0().truncate().child(
                        if archive_download {
                            row.item_id.as_ref().map_or_else(
                                || row.rom.clone(),
                                |item| format!("Internet Archive item {item}").into(),
                            )
                        } else {
                            row.rom.clone()
                        },
                    ))
                    .when_some(
                        row.index.filter(|_| {
                            !archive_download || (row.file_path.is_some() && row.reason.is_none())
                        }),
                        |title, index| title.child(self.render_row_actions(index, row.skipped, cx)),
                    ),
            )
            .when(!archive_download && row.index.is_some(), |panel| {
                panel.child(self.render_dat_expectations(&row, cx))
            })
            .when_some(workspace_row, |panel, row| {
                panel.child(self.render_workspace_row(row, cx))
            })
            .when(row.skipped && !archive_download, |panel| {
                panel.child("Skipped in this plan. Restore the row to select a source.")
            })
            .when_some(row.evidence.clone(), |panel, evidence| {
                panel.child(div().child(if archive_download {
                    evidence
                } else {
                    format!("{evidence} · Tentative until byte verification").into()
                }))
            })
            .when_some(row.reason.clone(), |panel, reason| {
                panel.child(div().child(reason))
            })
            .when_some(row.ambiguity, |panel, ambiguity| {
                let item_id = ambiguity.item_id;
                let examples = ambiguity.examples;
                let files_to_copy = examples.clone();
                panel
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().min_w_0().truncate().child(format!(
                                "{} equally ranked files · {} · {item_id}",
                                ambiguity.total, ambiguity.provider,
                            )))
                            .child(
                                Button::new("copy-ambiguous-examples")
                                    .label("Copy example paths")
                                    .small()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let paths = files_to_copy
                                            .iter()
                                            .map(|path| path.as_ref())
                                            .collect::<Vec<&str>>()
                                            .join("\n");
                                        cx.write_to_clipboard(ClipboardItem::new_string(paths));
                                        this.status = "Example paths copied".into();
                                        cx.notify();
                                    })),
                            ),
                    )
                    .children(
                        examples
                            .into_iter()
                            .map(|path| div().truncate().child(path)),
                    )
            })
            .when_some(row.source_review, |panel, review| {
                panel.child(h_flex().gap_2().child(div().child(review.reason())).when(
                    review != SourceReview::Disabled,
                    |line| {
                        line.child(
                            Button::new("recheck-saved-source")
                                .small()
                                .label(self.saved_sources_check_label("Check again"))
                                .disabled(self.busy() || !self.preferences_ready())
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.check_saved_sources(cx)),
                                ),
                        )
                    },
                ))
            })
            .when_some(
                row.item_id.clone().filter(|_| !archive_download),
                |panel, scope| {
                    panel.child(div().truncate().child(format!(
                        "{} · {scope}",
                        row.provider.as_deref().unwrap_or("Source"),
                    )))
                },
            )
            .when_some(row.file_path.clone(), |panel, file| {
                panel.child(
                    h_flex()
                        .gap_2()
                        .child(div().flex_1().min_w_0().truncate().child(file))
                        .child(
                            Button::new("copy-exact-source-path")
                                .label("Copy exact source path")
                                .small()
                                .disabled(self.session.is_none())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.copy_exact_source_path(cx);
                                })),
                        ),
                )
            })
            .when(archive_download, |panel| {
                panel
                    .when_some(row.transfer_size, |panel, bytes| {
                        panel.child(div().child(format!("{bytes} listed transfer bytes")))
                    })
                    .when_some(row.transfer_md5.as_ref(), |panel, md5| {
                        panel.child(div().truncate().child(format!("Listing MD5 {md5}")))
                    })
            })
            .when(!archive_download, |panel| {
                panel
                    .when_some(row.transfer_size, |panel, bytes| {
                        panel.child(div().child(format!("Listed transfer size {bytes} bytes")))
                    })
                    .when_some(row.transfer_md5.as_ref(), |panel, hash| {
                        panel.child(div().child(format!("Listing MD5 {hash}")))
                    })
                    .when_some(row.source_listing_sha256.as_ref(), |panel, hash| {
                        panel.child(div().child(format!("Listing SHA-256 {hash}")))
                    })
            })
    }

    fn render_activity(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let log = if self.show_download_results {
            self.download_activity
                .as_ref()
                .and_then(|download| download.log.as_deref())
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
            .when_some(self.sharing_view.error.as_ref(), |body, error| {
                body.child(div().text_sm().child(error.clone()))
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .gap_3()
                    .text_sm()
                    .when_some(self.download_activity.as_ref(), |body, download| {
                        body.child(download_activity::render(
                            download,
                            self.last_download_workspace.as_deref(),
                            cx,
                        ))
                        .when(
                            !download.torrents.groups.is_empty(),
                            |body| {
                                body.child(torrent_activity::render(
                                    &download.torrents,
                                    self.torrent_activity_selection,
                                    download.phase,
                                    cx,
                                ))
                            },
                        )
                    })
                    .when(
                        !self.busy()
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
                        body.child(activity_log::render(log, self.activity_filter, cx))
                    })
                    .child(sharing::render_give_back(
                        &torrents,
                        self.give_back_dismissed,
                        cx,
                    ))
                    .when(!self.activity.is_empty(), |body| {
                        body.child(
                            Button::new("toggle-activity-log")
                                .label(if self.show_activity_log {
                                    "Hide diagnostics"
                                } else {
                                    "Show diagnostics"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_activity_log = !this.show_activity_log;
                                    cx.notify();
                                })),
                        )
                    })
                    .when(
                        log.is_none_or(|log| log.total == 0)
                            && self.activity.is_empty()
                            && self.download_activity.is_none()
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
                                            "Discovery and download progress will appear here.",
                                        ),
                                    )
                                    .child(
                                        Button::new("activity-go-to-plan")
                                            .label("Go to Plan")
                                            .custom(plan_action(cx))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.section = Section::Plan;
                                                this.restart_review = None;
                                                cx.notify();
                                            })),
                                    ),
                            )
                        },
                    )
                    .when(self.show_activity_log, |body| {
                        body.children(self.activity.iter().cloned().map(|line| div().child(line)))
                    })
                    .overflow_y_scrollbar()
                    .id("activity-lines"),
            )
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.work.as_ref();
        let status = active.map_or_else(
            || {
                if cfg!(target_os = "macos") && self.picker_open {
                    "Waiting for macOS file picker…".into()
                } else {
                    self.error.clone().unwrap_or_else(|| self.status.clone())
                }
            },
            |work| {
                format!(
                    "{} · {}s",
                    work.label(self.is_archive_review(cx)),
                    self.elapsed
                )
            },
        );
        v_flex()
            .px_5()
            .py_3()
            .gap_1()
            .border_t_1()
            .border_color(cx.theme().status_bar_border)
            .bg(cx.theme().status_bar)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_bold()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(Text::new("workflow-status".into(), status.into())),
                    )
                    .when(cfg!(target_os = "macos") && self.picker_open, |row| {
                        row.child(
                            Button::new("cancel-file-picker")
                                .small()
                                .label("Cancel picker")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    drop(this._picker_task.take());
                                    this.picker_open = false;
                                    cx.notify();
                                })),
                        )
                    })
                    .when(
                        self.section == Section::Plan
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
                                    .small()
                                    .label(if self.torrent_review_page.is_some() {
                                        "Go to torrent files"
                                    } else {
                                        "Review torrent files"
                                    })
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
                                    .label(if stopping { "Stopping" } else { "Stop" })
                                    .disabled(stopping)
                                    .on_click(cx.listener(|this, _, _, cx| this.request_stop(cx))),
                            )
                        },
                    ),
            )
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.section {
            Section::BrowseCatalogs => self.catalog_browser.clone().into_any_element(),
            Section::Plan => self.render_plan(cx).into_any_element(),
            Section::Catalog => self.render_catalog(cx).into_any_element(),
            Section::Sources => self.render_sources(cx).into_any_element(),
            Section::Handoff => self.render_handoff(cx).into_any_element(),
            Section::Activity => self.render_activity(cx).into_any_element(),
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
                    .when(
                        matches!(
                            self.section,
                            Section::Catalog | Section::Handoff | Section::Activity
                        ),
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
