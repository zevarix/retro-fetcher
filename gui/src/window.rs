use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui_base::StyledExt;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::sidebar::{Sidebar, SidebarCollapsible, SidebarMenu, SidebarMenuItem};
use gpui_kit::component::table::{DataTable, TableEvent, TableState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::{Session, SourcePreferences};

use crate::activity::ActivityWriter;
use crate::review::{PAGE_SIZE, ReviewTable};

mod catalog;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Plan,
    Catalog,
    Sources,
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

enum Work {
    Open,
    Suggest,
    Search,
    Save,
    Download {
        folder: PathBuf,
        stop: Arc<AtomicBool>,
    },
}

impl Work {
    fn label(&self) -> &'static str {
        match self {
            Self::Open => "Opening file",
            Self::Suggest => "Checking Internet Archive items",
            Self::Search => "Finding candidates",
            Self::Save => "Saving plan",
            Self::Download { stop, .. } if stop.load(Ordering::Relaxed) => "Stopping",
            Self::Download { .. } => "Downloading and verifying",
        }
    }
}

#[derive(Clone)]
struct SourceDrag(String);

impl Render for SourceDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_2()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .child(self.0.clone())
    }
}

pub(crate) struct FetcherWindow {
    section: Section,
    window: AnyWindowHandle,
    document: Entity<InputState>,
    workspace: Entity<InputState>,
    new_source: Entity<InputState>,
    catalog_item: Entity<InputState>,
    catalog_selection: Vec<String>,
    session: Option<Session>,
    document_path: Option<PathBuf>,
    table: Entity<TableState<ReviewTable>>,
    selected_row: Option<usize>,
    page: usize,
    row_count: usize,
    preferences: SourcePreferences,
    saved_preferences: Option<SourcePreferences>,
    preferences_path: Option<PathBuf>,
    preferences_dirty: bool,
    loading_preferences: bool,
    saving_preferences: bool,
    work: Option<Work>,
    started: Option<Instant>,
    elapsed: u64,
    resume_workspace: Option<PathBuf>,
    last_download_workspace: Option<PathBuf>,
    activity: Vec<String>,
    activity_revision: u64,
    status: String,
    error: Option<String>,
    picker_open: bool,
    _table_subscription: Subscription,
    _workspace_subscription: Subscription,
    _task: Option<Task<()>>,
    _picker_task: Option<Task<()>>,
    _activity_task: Option<Task<()>>,
    _preferences_task: Option<Task<()>>,
}

impl FetcherWindow {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        window.set_window_title("Retro Fetcher");
        let document =
            cx.new(|cx| InputState::new(window, cx).placeholder("DAT, FixDAT, or plan path"));
        let workspace =
            cx.new(|cx| InputState::new(window, cx).placeholder("Download workspace folder"));
        let new_source =
            cx.new(|cx| InputState::new(window, cx).placeholder("Internet Archive item ID"));
        let catalog_item = cx
            .new(|cx| InputState::new(window, cx).placeholder("Internet Archive item ID or link"));
        let table = cx.new(|cx| TableState::new(ReviewTable::default(), window, cx));
        let table_subscription = cx.subscribe(&table, |this, _, event, cx| {
            match event {
                TableEvent::SelectRow(row) => this.selected_row = Some(*row),
                TableEvent::ClearSelection => this.selected_row = None,
                _ => return,
            }
            cx.notify();
        });
        let workspace_subscription = cx.observe(&workspace, |_, _, cx| cx.notify());

        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            weak.update(cx, |this, cx| {
                if matches!(this.work, Some(Work::Download { .. })) {
                    this.request_stop(cx);
                    false
                } else {
                    true
                }
            })
            .unwrap_or(true)
        });

        let mut view = Self {
            section: Section::Plan,
            window: window.window_handle(),
            document,
            workspace,
            new_source,
            catalog_item,
            catalog_selection: Vec::new(),
            session: None,
            document_path: None,
            table,
            selected_row: None,
            page: 0,
            row_count: 0,
            preferences: SourcePreferences::default(),
            saved_preferences: None,
            preferences_path: source_preferences_path(),
            preferences_dirty: false,
            loading_preferences: false,
            saving_preferences: false,
            work: None,
            started: None,
            elapsed: 0,
            resume_workspace: None,
            last_download_workspace: None,
            activity: Vec::new(),
            activity_revision: 0,
            status: "Ready".into(),
            error: None,
            picker_open: false,
            _table_subscription: table_subscription,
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
        self.work.is_some() || self.picker_open
    }

    fn preferences_busy(&self) -> bool {
        self.loading_preferences || self.saving_preferences
    }

    fn browse_document(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.picker_open = true;
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open DAT, FixDAT, or plan".into()),
        });
        let window = self.window;
        self._picker_task = Some(cx.spawn(async move |this, cx| {
            let selection = receiver.await;
            let _ = this.update(cx, |this, cx| {
                this.picker_open = false;
                match selection {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.into_iter().next() {
                            let _ = window.update(cx, |_, window, cx| {
                                this.document.update(cx, |input, cx| {
                                    input.set_value(
                                        path.to_string_lossy().into_owned(),
                                        window,
                                        cx,
                                    );
                                });
                            });
                            let kind = InputKind::from_path(&path);
                            this.open_document(path, kind, cx);
                        }
                    }
                    Ok(Err(error)) => this.error = Some(error.to_string()),
                    _ => {}
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn open_typed_document(&mut self, kind: InputKind, cx: &mut Context<Self>) {
        if let Some(path) = input_path(&self.document, cx) {
            self.open_document(path, kind, cx);
        } else {
            self.error = Some("Enter a file path or choose Browse.".into());
            cx.notify();
        }
    }

    fn open_document(&mut self, path: PathBuf, kind: InputKind, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.begin(Work::Open, cx);
        self.observe_activity(None, cx);
        let job = cx.background_spawn(async move {
            let result = kind.open(&path);
            (path, result)
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let (path, result) = job.await;
            let _ = this.update(cx, |this, cx| {
                let _ = this.finish();
                match result {
                    Ok(session) => {
                        this.session = Some(session);
                        this.catalog_selection.clear();
                        this.document_path = Some(path);
                        this.resume_workspace = None;
                        this.section = Section::Plan;
                        this.reset_review(cx);
                        this.status = "File opened".into();
                    }
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn save_plan(&mut self, cx: &mut Context<Self>) {
        if self.busy() || self.session.is_none() {
            return;
        }
        let directory = self
            .document_path
            .as_deref()
            .and_then(Path::parent)
            .unwrap_or_else(|| Path::new("."));
        self.picker_open = true;
        let receiver = cx.prompt_for_new_path(directory, Some("retro-fetcher-plan.json"));
        self._picker_task = Some(cx.spawn(async move |this, cx| {
            let selection = receiver.await;
            let _ = this.update(cx, |this, cx| {
                this.picker_open = false;
                match selection {
                    Ok(Ok(Some(path))) => {
                        this.run_session(Work::Save, cx, move |session, _| session.save(&path));
                    }
                    Ok(Err(error)) => this.error = Some(error.to_string()),
                    _ => {}
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        if self.loading_preferences {
            return;
        }
        if !self.preferences.enabled || self.preferences.items.is_empty() {
            self.section = Section::Sources;
            self.error = Some("Enable Internet Archive and add a source item.".into());
            cx.notify();
            return;
        }
        let preferences = self.preferences.clone();
        self.run_session(Work::Search, cx, move |session, output| {
            session.search(&preferences, output)
        });
    }

    fn start_download(&mut self, cx: &mut Context<Self>) {
        if !self.session.as_ref().is_some_and(Session::can_download) {
            return;
        }
        let Some(folder) = input_path(&self.workspace, cx) else {
            self.error = Some("Enter the path of a new or previously reviewed workspace.".into());
            cx.notify();
            return;
        };
        let stop = Arc::new(AtomicBool::new(false));
        let download_folder = folder.clone();
        let download_stop = Arc::clone(&stop);
        self.run_session(
            Work::Download { folder, stop },
            cx,
            move |session, output| session.download(&download_folder, &download_stop, output),
        );
    }

    fn copy_exact_source_path(&mut self, cx: &mut Context<Self>) {
        let Some((session, row)) = self.session.as_ref().zip(self.selected_row) else {
            return;
        };
        let Some(path) = session
            .review_rows()
            .nth(self.page * PAGE_SIZE + row)
            .and_then(|row| row.file_path)
        else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(path.to_owned()));
        self.status = "Source path copied".into();
        cx.notify();
    }

    fn request_stop(&mut self, cx: &mut Context<Self>) {
        if let Some(Work::Download { stop, .. }) = &self.work {
            stop.store(true, Ordering::Relaxed);
            cx.notify();
        }
    }

    fn begin(&mut self, work: Work, cx: &mut Context<Self>) {
        self.error = None;
        self.work = Some(work);
        self.started = Some(Instant::now());
        self.elapsed = 0;
        cx.notify();
    }

    fn finish(&mut self) -> Option<Work> {
        self.started = None;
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
        let Some(mut session) = self.session.take() else {
            return;
        };
        if let Work::Download { folder, .. } = &work {
            self.last_download_workspace = Some(folder.clone());
        }
        self.begin(work, cx);
        let output = ActivityWriter::default();
        self.activity.clear();
        self.activity_revision = 0;
        self.observe_activity(Some(output.clone()), cx);
        let mut writer = output.clone();
        let task = cx.background_spawn(async move {
            let result = run(&mut session, &mut writer);
            (session, result)
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let (session, result) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.update_activity(&output);
                this.session = Some(session);
                let work = this.finish();
                if matches!(work, Some(Work::Search)) {
                    this.resume_workspace = None;
                    this.reset_review(cx);
                }
                match (work, result) {
                    (Some(Work::Suggest), Ok(())) => this.status = "Item review ready".into(),
                    (Some(Work::Search), Ok(())) => this.status = "Candidate review ready".into(),
                    (Some(Work::Save), Ok(())) => this.status = "Plan saved".into(),
                    (Some(Work::Download { .. }), Ok(())) => {
                        this.resume_workspace = None;
                        this.status = "Download finished".into();
                    }
                    (Some(Work::Download { folder, .. }), Err(error))
                        if error.kind() == io::ErrorKind::Interrupted =>
                    {
                        this.resume_workspace = Some(folder);
                        this.status = "Stopped. Resume uses the same workspace.".into();
                    }
                    (Some(Work::Download { .. }), Err(error)) => {
                        this.resume_workspace = None;
                        this.error = Some(error.to_string());
                    }
                    (_, Err(error)) => this.error = Some(error.to_string()),
                    _ => {}
                }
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
        let Some((revision, lines)) = output.snapshot(self.activity_revision) else {
            return false;
        };
        self.activity_revision = revision;
        self.activity = lines;
        true
    }

    fn reset_review(&mut self, cx: &mut Context<Self>) {
        self.page = 0;
        self.row_count = self
            .session
            .as_ref()
            .map_or(0, |session| session.review_rows().count());
        self.refresh_page(cx);
    }

    fn refresh_page(&mut self, cx: &mut Context<Self>) {
        let rows = self.session.as_ref().map_or_else(Vec::new, |session| {
            session
                .review_rows()
                .skip(self.page * PAGE_SIZE)
                .take(PAGE_SIZE)
                .map(Into::into)
                .collect()
        });
        self.selected_row = None;
        self.table.update(cx, |table, cx| {
            table.delegate_mut().rows = rows;
            table.clear_selection(cx);
            if !table.delegate().rows.is_empty() {
                table.scroll_to_row(0, cx);
            }
            cx.notify();
        });
        cx.notify();
    }

    fn load_preferences(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.preferences_path.clone() else {
            return;
        };
        self.loading_preferences = true;
        let task = cx.background_spawn(async move { SourcePreferences::open(&path) });
        self._preferences_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.loading_preferences = false;
                match result {
                    Ok(preferences) => {
                        this.saved_preferences = Some(preferences.clone());
                        this.preferences = preferences;
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn save_preferences(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.preferences_path.clone() else {
            self.error = Some("A local application data folder is unavailable.".into());
            cx.notify();
            return;
        };
        if self.preferences_busy() {
            return;
        }
        self.saving_preferences = true;
        self.error = None;
        let preferences = self.preferences.clone();
        let expected = self.saved_preferences.clone();
        let task = cx.background_spawn(async move {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            preferences.save(&path, expected.as_ref())?;
            Ok::<_, io::Error>(preferences)
        });
        self._preferences_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.saving_preferences = false;
                match result {
                    Ok(saved) => {
                        this.saved_preferences = Some(saved);
                        this.preferences_dirty = false;
                        this.status = "Source preferences saved".into();
                    }
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn add_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.preferences_busy() {
            return;
        }
        let value = self.new_source.read(cx).value();
        let item = value.trim();
        if item.is_empty() {
            return;
        }
        if self
            .preferences
            .items
            .iter()
            .any(|existing| existing == item)
        {
            self.error = Some("That source item is already listed.".into());
        } else {
            self.preferences.items.push(item.to_owned());
            self.preferences_dirty = true;
            self.error = None;
            self.new_source
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        cx.notify();
    }

    fn move_source(&mut self, item: &str, target: usize, cx: &mut Context<Self>) {
        if self.preferences_busy() || target >= self.preferences.items.len() {
            return;
        }
        let Some(old) = self
            .preferences
            .items
            .iter()
            .position(|value| value == item)
        else {
            return;
        };
        if old != target {
            let item = self.preferences.items.remove(old);
            self.preferences.items.insert(target, item);
            self.preferences_dirty = true;
            cx.notify();
        }
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        Sidebar::new("navigation")
            .collapsible(SidebarCollapsible::None)
            .w_48()
            .header(
                div()
                    .px_2()
                    .py_3()
                    .text_lg()
                    .font_bold()
                    .child("Retro Fetcher"),
            )
            .child(
                SidebarMenu::new().children(
                    [
                        (Section::Plan, "Plan"),
                        (Section::Catalog, "Internet Archive"),
                        (Section::Sources, "Sources"),
                        (Section::Activity, "Activity"),
                    ]
                    .into_iter()
                    .map(|(section, label)| {
                        SidebarMenuItem::new(label)
                            .active(self.section == section)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.section = section;
                                cx.notify();
                            }))
                    }),
                ),
            )
    }

    fn render_plan(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.busy();
        let has_plan = self.session.is_some();
        let can_download = self.session.as_ref().is_some_and(Session::can_download);
        let page_start = self.page * PAGE_SIZE;
        let page_end = (page_start + PAGE_SIZE).min(self.row_count);
        let row_summary = if self.row_count == 0 {
            if has_plan {
                "No review rows in this file".into()
            } else {
                "Open a DAT, FixDAT, or saved plan to begin.".into()
            }
        } else {
            format!("{}–{} of {} rows", page_start + 1, page_end, self.row_count)
        };
        let resume = self.resume_workspace.as_ref().filter(|folder| {
            let value = self.workspace.read(cx).value();
            folder.as_path() == Path::new(value.trim())
        });
        v_flex()
            .size_full()
            .min_h_0()
            .gap_3()
            .p_4()
            .child(div().text_xl().font_bold().child("Plan"))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div().min_w_0().flex_1().child(
                            Input::new(&self.document).aria_label("DAT, FixDAT, or plan path"),
                        ),
                    )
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
            .when_some(self.document_path.as_ref(), |view, path| {
                view.child(
                    div()
                        .text_sm()
                        .truncate()
                        .text_color(cx.theme().muted_foreground)
                        .child(path.display().to_string()),
                )
            })
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("suggest-catalog-items")
                            .label("Suggest items")
                            .disabled(busy || !has_plan || self.loading_preferences)
                            .on_click(cx.listener(|this, _, _, cx| this.suggest_items(None, cx))),
                    )
                    .child(
                        Button::new("find-candidates")
                            .label("Find candidates")
                            .disabled(busy || !has_plan || self.loading_preferences)
                            .on_click(cx.listener(|this, _, _, cx| this.search(cx))),
                    )
                    .child(
                        Button::new("save-plan")
                            .label("Save plan…")
                            .disabled(busy || !has_plan)
                            .on_click(cx.listener(|this, _, _, cx| this.save_plan(cx))),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(row_summary),
                    )
                    .when(self.row_count > PAGE_SIZE, |row| {
                        row.child(
                            Button::new("previous-rows")
                                .label("Previous")
                                .small()
                                .disabled(busy || self.page == 0)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.page = this.page.saturating_sub(1);
                                    this.refresh_page(cx);
                                })),
                        )
                        .child(
                            Button::new("next-rows")
                                .label("Next")
                                .small()
                                .disabled(busy || page_end == self.row_count)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.page += 1;
                                    this.refresh_page(cx);
                                })),
                        )
                    }),
            )
            .child(
                div().flex_1().min_h_0().min_w_0().child(
                    DataTable::new(&self.table)
                        .accessibility_label("Plan ROM candidates")
                        .stripe(true),
                ),
            )
            .child(self.render_details(cx))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().text_sm().child("Workspace"))
                    .child(
                        div().min_w_0().flex_1().child(
                            Input::new(&self.workspace).aria_label("Download workspace folder"),
                        ),
                    )
                    .child(
                        Button::new("start-download")
                            .label(if resume.is_some() {
                                "Resume download"
                            } else {
                                "Start download"
                            })
                            .primary()
                            .disabled(busy || !can_download)
                            .on_click(cx.listener(|this, _, _, cx| this.start_download(cx))),
                    ),
            )
            .when_some(resume, |view, folder| {
                view.child(
                    div()
                        .text_sm()
                        .truncate()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("Resume in {}", folder.display())),
                )
            })
            .when(has_plan && !can_download, |view| {
                view.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("Save the current plan before downloading."),
                )
            })
    }

    fn render_details(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self
            .selected_row
            .and_then(|index| self.table.read(cx).delegate().rows.get(index).cloned());
        let panel = v_flex()
            .gap_1()
            .p_3()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius)
            .text_sm();
        let Some(row) = selected else {
            return panel
                .text_color(cx.theme().muted_foreground)
                .child("Select a ROM to review its source and expected hashes.");
        };
        panel
            .child(div().font_bold().truncate().child(row.rom.clone()))
            .when_some(row.evidence.clone(), |panel, evidence| {
                panel.child(div().child(evidence))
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
                                "{} equally ranked files in Internet Archive item {}",
                                ambiguity.total,
                                item_id.as_ref(),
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
            .when_some(row.item_id.clone(), |panel, item| {
                panel.child(
                    div()
                        .truncate()
                        .child(format!("Internet Archive item {}", item.as_ref())),
                )
            })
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
            .when_some(row.size, |panel, bytes| {
                panel.child(div().child(format!("{bytes} expected bytes")))
            })
            .children(
                [
                    ("MD5", row.md5.as_ref()),
                    ("SHA-1", row.sha1.as_ref()),
                    ("SHA-256", row.sha256.as_ref()),
                ]
                .into_iter()
                .filter_map(|(label, hash)| {
                    hash.map(|hash| div().truncate().child(format!("{label} {}", hash.as_ref())))
                }),
            )
    }

    fn render_sources(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let preferences_busy = self.preferences_busy();
        let items = self
            .preferences
            .items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let drag_item = item.clone();
                let target_item = item.clone();
                let up_item = item.clone();
                let down_item = item.clone();
                let remove_item = item.clone();
                h_flex()
                    .id(SharedString::from(format!("source-{item}")))
                    .px_3()
                    .py_2()
                    .gap_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .when(!preferences_busy, |row| {
                        row.on_drag(SourceDrag(drag_item), |drag, _, _, cx| {
                            cx.new(|_| drag.clone())
                        })
                        .on_drop(cx.listener(
                            move |this, drag: &SourceDrag, _, cx| {
                                if let Some(target) = this
                                    .preferences
                                    .items
                                    .iter()
                                    .position(|item| item == &target_item)
                                {
                                    this.move_source(&drag.0, target, cx);
                                }
                            },
                        ))
                    })
                    .child(div().flex_1().min_w_0().truncate().child(item.clone()))
                    .child(
                        Button::new(SharedString::from(format!("move-up-{item}")))
                            .label("Move up")
                            .small()
                            .disabled(index == 0 || preferences_busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.move_source(&up_item, index.saturating_sub(1), cx)
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("move-down-{item}")))
                            .label("Move down")
                            .small()
                            .disabled(index + 1 == self.preferences.items.len() || preferences_busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.move_source(&down_item, index + 1, cx)
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("remove-{item}")))
                            .label("Remove")
                            .small()
                            .disabled(preferences_busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.preferences_busy() {
                                    this.preferences.items.retain(|item| item != &remove_item);
                                    this.preferences_dirty = true;
                                    cx.notify();
                                }
                            })),
                    )
            });
        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .child(div().text_xl().font_bold().child("Sources"))
            .when(self.loading_preferences, |view| {
                view.child(div().text_sm().child("Loading source preferences"))
            })
            .child(
                Checkbox::new("enable-internet-archive")
                    .label("Enable Internet Archive")
                    .checked(self.preferences.enabled)
                    .disabled(preferences_busy)
                    .on_click(cx.listener(|this, enabled, _, cx| {
                        if !this.preferences_busy() {
                            this.preferences.enabled = *enabled;
                            this.preferences_dirty = true;
                            cx.notify();
                        }
                    })),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div().min_w_0().flex_1().child(
                            Input::new(&self.new_source)
                                .aria_label("Internet Archive item ID")
                                .disabled(preferences_busy),
                        ),
                    )
                    .child(
                        Button::new("add-source")
                            .label("Add item")
                            .disabled(preferences_busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.add_source(window, cx)),
                            ),
                    ),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("Drag items or use the move buttons to set search priority."),
            )
            .child(
                v_flex()
                    .id("source-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(items),
            )
            .child(
                h_flex().gap_2().child(
                    Button::new("save-sources")
                        .label(if self.saving_preferences {
                            "Saving preferences"
                        } else {
                            "Save preferences"
                        })
                        .disabled(!self.preferences_dirty || preferences_busy)
                        .on_click(cx.listener(|this, _, _, cx| this.save_preferences(cx))),
                ),
            )
    }

    fn render_activity(&self, cx: &App) -> impl IntoElement {
        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .child(div().text_xl().font_bold().child("Activity"))
            .when_some(self.last_download_workspace.as_ref(), |view, folder| {
                view.child(
                    v_flex()
                        .gap_1()
                        .text_sm()
                        .child(div().font_bold().child("Last download workspace"))
                        .child(div().child(folder.display().to_string()))
                        .child(div().text_color(cx.theme().muted_foreground).child(
                            "Open the results-*.jsonl files in this folder for full row outcomes.",
                        )),
                )
            })
            .child(
                v_flex()
                    .id("activity-lines")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap_1()
                    .text_sm()
                    .when(self.activity.is_empty(), |body| {
                        body.text_color(cx.theme().muted_foreground)
                            .child("Search progress and download outcomes appear here.")
                    })
                    .children(self.activity.iter().cloned().map(|line| div().child(line))),
            )
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.work.as_ref();
        let status = active.map_or_else(
            || self.error.clone().unwrap_or_else(|| self.status.clone()),
            |work| format!("{} · {}s", work.label(), self.elapsed),
        );
        v_flex()
            .px_4()
            .py_2()
            .gap_1()
            .border_t_1()
            .border_color(cx.theme().border)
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
                            .child(status),
                    )
                    .when_some(
                        active.and_then(|work| match work {
                            Work::Download { stop, .. } => Some(stop.load(Ordering::Relaxed)),
                            _ => None,
                        }),
                        |row, stopping| {
                            row.child(
                                Button::new("stop-download")
                                    .label(if stopping { "Stopping" } else { "Stop" })
                                    .disabled(stopping)
                                    .on_click(cx.listener(|this, _, _, cx| this.request_stop(cx))),
                            )
                        },
                    ),
            )
            .when(active.is_some(), |footer| {
                footer.when_some(self.activity.last().cloned(), |footer, line| {
                    footer.child(
                        div()
                            .text_sm()
                            .truncate()
                            .text_color(cx.theme().muted_foreground)
                            .child(line),
                    )
                })
            })
    }
}

impl Render for FetcherWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.section {
            Section::Plan => self.render_plan(cx).into_any_element(),
            Section::Catalog => self.render_catalog(cx).into_any_element(),
            Section::Sources => self.render_sources(cx).into_any_element(),
            Section::Activity => self.render_activity(cx).into_any_element(),
        };
        h_flex()
            .size_full()
            .items_stretch()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.render_sidebar(cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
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

fn source_preferences_path() -> Option<PathBuf> {
    if let Some(path) =
        std::env::var_os("RETRO_FETCHER_SOURCE_PREFERENCES").filter(|path| !path.is_empty())
    {
        return Some(PathBuf::from(path));
    }
    if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(|folder| {
            PathBuf::from(folder)
                .join("Retro Fetcher")
                .join("sources.json")
        })
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
            .map(|folder| folder.join("retro-fetcher").join("sources.json"))
    }
}
