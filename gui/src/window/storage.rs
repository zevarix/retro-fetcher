//! Workspace storage is inspected and reviewed before any cache removal.
//! The shared application API owns path identity, sharing and live-run guards.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use gpui_base::StyledExt;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::{
    CacheCleanupDisposition, CacheCleanupResult, CacheCleanupReview, DownloadRun, StoragePhase,
    StorageProgress, WorkspaceStorage, apply_workspace_cache_cleanup, inspect_download_run_storage,
    inspect_workspace_storage, review_download_run_cache_cleanup_with_readers,
    review_workspace_cache_cleanup_with_readers,
};

use crate::picker::{self, OpenKind};
use crate::review::display_text;

use super::batch::{count_label, estimated_bytes};
use super::download_activity::format_bytes;
use super::presentation::{Tone, technical_path};
use super::workspace_runs::{RunPurpose, run_detail, run_title};
use super::{FetcherWindow, Section, Work, input_path};

const DETAIL_PAGE_SIZE: usize = 20;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum StorageAction {
    Inspect,
    ReviewCompleted,
    ReviewIncomplete,
    Apply,
}

impl StorageAction {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Inspect => "Inspecting workspace storage",
            Self::ReviewCompleted => "Reviewing completed transfer cache",
            Self::ReviewIncomplete => "Reviewing incomplete transfer discard",
            Self::Apply => "Removing reviewed cache files",
        }
    }

    pub(super) fn stop_guidance(self) -> &'static str {
        match self {
            Self::Inspect | Self::ReviewCompleted | Self::ReviewIncomplete => {
                "This check only reads files. Nothing is removed."
            }
            Self::Apply => {
                "Stop prevents further removals. The result lists any files already removed."
            }
        }
    }
}

pub(super) struct StorageCheck {
    pub(super) stopped: AtomicBool,
    progress: Mutex<Option<StorageProgress>>,
    changed: AtomicBool,
}

impl Default for StorageCheck {
    fn default() -> Self {
        Self {
            stopped: AtomicBool::new(false),
            progress: Mutex::new(None),
            changed: AtomicBool::new(false),
        }
    }
}

impl StorageCheck {
    fn observe(&self, progress: StorageProgress) {
        if let Ok(mut current) = self.progress.lock() {
            *current = Some(progress);
            self.changed.store(true, Ordering::Release);
        }
    }

    pub(super) fn take_changed(&self) -> bool {
        self.changed.swap(false, Ordering::AcqRel)
    }

    fn snapshot(&self) -> Option<StorageProgress> {
        *self.progress.lock().ok()?
    }
}

#[derive(Default)]
enum StorageContents {
    #[default]
    Empty,
    Inventory(WorkspaceStorage),
    Review(CacheCleanupReview),
    Result(CacheCleanupResult),
}

#[derive(Default)]
pub(super) struct StorageState {
    folder: Option<PathBuf>,
    selection: Option<(PathBuf, DownloadRun)>,
    contents: StorageContents,
    page: usize,
    message: String,
    error: Option<String>,
}

impl StorageState {
    fn start(&mut self, folder: PathBuf, action: StorageAction) {
        self.folder = Some(folder);
        self.contents = StorageContents::Empty;
        self.page = 0;
        self.message = action.label().into();
        self.error = None;
    }

    fn settle(
        &mut self,
        action: StorageAction,
        stopped: bool,
        result: io::Result<StorageContents>,
    ) -> Tone {
        self.page = 0;
        // A late Stop must not expose a new deletion review. An apply result is
        // different: it records effects that may already have happened.
        if action != StorageAction::Apply && stopped {
            self.message =
                "Storage check stopped. No files were removed. Inspect again to retry.".into();
            return Tone::Stopped;
        }
        match result {
            Ok(contents) => {
                let (tone, message) = match &contents {
                    StorageContents::Inventory(inventory) => {
                        self.folder = Some(inventory.folder.clone());
                        (Tone::Success, "Storage measured. Review cache cleanup to see exactly what can be removed.".into())
                    }
                    StorageContents::Review(review) => {
                        self.folder = Some(review.folder().to_owned());
                        if review.entries().is_empty() {
                            (Tone::Info, "No cache files can be removed under this review. See retained reasons below.".into())
                        } else {
                            (
                                Tone::Warning,
                                format!(
                                    "{} · {} selected for removal. Review the paths and consequences below.",
                                    count_label(review.entries().len(), "file", "files"),
                                    format_bytes(review.bytes())
                                ),
                            )
                        }
                    }
                    StorageContents::Result(result) => cleanup_summary(result),
                    StorageContents::Empty => (Tone::Info, String::new()),
                };
                self.message = message;
                self.contents = contents;
                tone
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                self.message = if action == StorageAction::Apply {
                    "Cleanup was interrupted. Inspect this folder again before another cleanup attempt."
                } else {
                    "Storage check stopped. No files were removed. Inspect again to retry."
                }
                .into();
                Tone::Stopped
            }
            Err(error) => {
                self.message = if action == StorageAction::Apply {
                    "Cleanup did not complete. Inspect the folder again before reviewing another removal."
                } else {
                    "Storage could not be checked. Confirm the download folder and try again."
                }
                .into();
                self.error = Some(error.to_string());
                Tone::Error
            }
        }
    }

    fn details(&self) -> usize {
        match &self.contents {
            StorageContents::Inventory(inventory) => {
                inventory.repair_required.len() + inventory.retained.len()
            }
            StorageContents::Review(review) => review.entries().len() + review.retained().len(),
            StorageContents::Result(result) => result.items.len(),
            StorageContents::Empty => 0,
        }
    }
}

impl FetcherWindow {
    pub(super) fn active_storage_progress(&self) -> Option<StorageProgress> {
        match self.work.as_ref()? {
            Work::Storage(_, check) => check.snapshot(),
            Work::Download { .. } => {
                let activity = if self.batch_flow.is_downloading() {
                    self.batch_flow.activity.as_ref()
                } else {
                    self.download_activity.as_ref()
                }?;
                activity.storage_progress
            }
            _ => None,
        }
    }

    fn current_storage_folder(&self, cx: &App) -> Option<(&'static str, PathBuf)> {
        let (input, last) = if self.uses_single_download(cx) {
            (&self.workspace, self.last_download_workspace.as_ref())
        } else {
            (
                &self.batch_destination,
                self.batch_flow.last_run.as_ref().map(|run| &run.folder),
            )
        };
        input_path(input, cx)
            .map(|path| ("Current download folder", path))
            .or_else(|| last.map(|path| ("Last download folder", path.clone())))
    }

    fn browse_storage_folder(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.picker_open = true;
        let receiver = picker::open(cx, OpenKind::Workspace, self.storage.folder.as_deref());
        self._picker_task = Some(cx.spawn(async move |this, cx| {
            let selection = receiver.await;
            let _ = this.update(cx, |this, cx| {
                this.picker_open = false;
                match selection {
                    Ok(Some(folder)) => this.request_download_runs(folder, RunPurpose::Storage, cx),
                    Ok(None) => this.show_section_notice(
                        Section::Sources,
                        Tone::Stopped,
                        "Folder selection cancelled. Storage is unchanged.",
                    ),
                    Err(error) => {
                        let message = format!("Could not choose a folder: {error}");
                        this.storage.error = Some(message.clone());
                        this.show_section_notice(Section::Sources, Tone::Error, message);
                    }
                }
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
        self.sync_catalog_browser(cx);
        cx.notify();
    }

    fn inspect_current_storage(&mut self, cx: &mut Context<Self>) {
        if let Some((_, folder)) = self.current_storage_folder(cx) {
            self.request_download_runs(folder, RunPurpose::Storage, cx);
        }
    }

    pub(super) fn inspect_storage_run(
        &mut self,
        destination: PathBuf,
        run: DownloadRun,
        cx: &mut Context<Self>,
    ) {
        self.storage.selection = Some((destination.clone(), run));
        self.check_storage(destination, StorageAction::Inspect, cx);
    }

    fn inspect_selected_storage(&mut self, cx: &mut Context<Self>) {
        if let Some(folder) = self.storage.folder.clone() {
            self.check_storage(folder, StorageAction::Inspect, cx);
        }
    }

    fn review_storage(&mut self, action: StorageAction, cx: &mut Context<Self>) {
        if let Some(folder) = self.storage.folder.clone() {
            self.check_storage(folder, action, cx);
        }
    }

    fn check_storage(&mut self, folder: PathBuf, action: StorageAction, cx: &mut Context<Self>) {
        if self.busy() || action == StorageAction::Apply {
            return;
        }
        let sharing_root = self
            .preferences_path
            .as_deref()
            .and_then(Path::parent)
            .map(|parent| parent.join("torrent-sharing"));
        let readers = self
            .sharing_runtime
            .as_ref()
            .and_then(|runtime| runtime.cache_reader_lease());
        let selected = self
            .storage
            .selection
            .as_ref()
            .filter(|(destination, _)| destination == &folder)
            .cloned();
        if selected.is_none() {
            self.storage.selection = None;
        }
        self.storage.start(folder.clone(), action);
        self.storage_scroll.set_offset(Point::default());
        let check = Arc::new(StorageCheck::default());
        let output = self.begin(Work::Storage(action, Arc::clone(&check)), cx);
        self.sync_catalog_browser(cx);
        let worker = Arc::clone(&check);
        let job = cx.background_spawn(async move {
            match action {
                StorageAction::Inspect => match &selected {
                    Some((destination, run)) => inspect_download_run_storage(
                        destination,
                        run,
                        sharing_root.as_deref(),
                        &worker.stopped,
                        |progress| worker.observe(progress),
                    ),
                    None => inspect_workspace_storage(
                        &folder,
                        sharing_root.as_deref(),
                        &worker.stopped,
                        |progress| worker.observe(progress),
                    ),
                }
                .map(StorageContents::Inventory),
                StorageAction::ReviewCompleted | StorageAction::ReviewIncomplete => match &selected
                {
                    Some((destination, run)) => review_download_run_cache_cleanup_with_readers(
                        destination,
                        run,
                        sharing_root.as_deref(),
                        readers,
                        action == StorageAction::ReviewIncomplete,
                        &worker.stopped,
                        |progress| worker.observe(progress),
                    ),
                    None => review_workspace_cache_cleanup_with_readers(
                        &folder,
                        sharing_root.as_deref(),
                        readers,
                        action == StorageAction::ReviewIncomplete,
                        &worker.stopped,
                        |progress| worker.observe(progress),
                    ),
                }
                .map(StorageContents::Review),
                StorageAction::Apply => unreachable!("apply consumes its exact review"),
            }
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if !matches!(
                    this.finish(&output),
                    Some(Work::Storage(_, current)) if Arc::ptr_eq(&current, &check)
                ) {
                    return;
                }
                let tone =
                    this.storage
                        .settle(action, check.stopped.load(Ordering::Relaxed), result);
                this.show_section_notice(Section::Sources, tone, this.storage.message.clone());
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
    }

    fn apply_storage_cleanup(&mut self, cx: &mut Context<Self>) {
        if self.busy()
            || !matches!(&self.storage.contents, StorageContents::Review(review) if !review.entries().is_empty())
        {
            return;
        }
        let StorageContents::Review(review) = std::mem::take(&mut self.storage.contents) else {
            return;
        };
        let folder = review.folder().to_owned();
        self.storage.start(folder, StorageAction::Apply);
        self.storage_scroll.set_offset(Point::default());
        let check = Arc::new(StorageCheck::default());
        let output = self.begin(Work::Storage(StorageAction::Apply, Arc::clone(&check)), cx);
        self.sync_catalog_browser(cx);
        let worker = Arc::clone(&check);
        let job = cx.background_spawn(async move {
            apply_workspace_cache_cleanup(review, &worker.stopped, |progress| {
                worker.observe(progress)
            })
            .map(StorageContents::Result)
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if !matches!(
                    this.finish(&output),
                    Some(Work::Storage(StorageAction::Apply, current))
                        if Arc::ptr_eq(&current, &check)
                ) {
                    return;
                }
                let tone = this.storage.settle(
                    StorageAction::Apply,
                    check.stopped.load(Ordering::Relaxed),
                    result,
                );
                // The review is consumed even after a partial or failed apply.
                // A new attempt always starts with a fresh core inspection.
                this.show_section_notice(Section::Sources, tone, this.storage.message.clone());
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
    }

    pub(super) fn render_storage(&self, cx: &Context<Self>) -> Div {
        let busy = self.busy();
        let active = match &self.work {
            Some(Work::Storage(action, check)) => Some((*action, check)),
            _ => None,
        };
        // A review or active check belongs to the selected folder below.
        // Keep its consequences and controls together in the compact viewport.
        let choosing =
            active.is_none() && !matches!(&self.storage.contents, StorageContents::Review(_));
        let card = v_flex()
            .min_w_0()
            .gap_3()
            .p_3()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius)
            .bg(cx.theme().popover)
            .child(div().text_lg().font_semibold().child("Workspace storage"))
            .when(choosing, |card| {
                let current = self.current_storage_folder(cx);
                card.child(div().text_sm().child(
                    "Inspect one saved run without changing your download destination or removing files. Choose a destination in Download.",
                ))
                .child(match &current {
                    Some((label, path)) => technical_path("storage-current-path", *label, path, cx),
                    None => div().text_sm().text_color(cx.theme().muted_foreground)
                        .child("No download destination is set. You can still inspect a folder with a saved run."),
                })
                .child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(
                            Button::new("storage-current")
                                .label("Inspect this folder")
                                .disabled(busy || current.is_none())
                                .on_click(cx.listener(|this, _, _, cx| this.inspect_current_storage(cx))),
                        )
                        .child(
                            Button::new("storage-browse")
                                .label("Choose folder to inspect…")
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| this.browse_storage_folder(cx))),
                        )
                        .when(self.storage.folder.is_some(), |row| {
                            row.child(
                                Button::new("storage-reinspect")
                                    .label("Inspect again")
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, _, cx| this.inspect_selected_storage(cx))),
                            )
                        }),
                )
            })
            .when_some(self.storage.folder.as_ref(), |card, folder| {
                let display_folder = self.storage.selection.as_ref()
                    .map_or(folder, |(destination, _)| destination);
                card.child(technical_path("storage-selected-path", "Selected download folder", display_folder, cx))
            })
            .when_some(self.storage.selection.as_ref(), |card, (_, run)| {
                card.child(v_flex().gap_1()
                    .child(div().text_sm().font_semibold().child(display_text(&run_title(run))))
                    .child(div().text_xs().child(run_detail(run))))
            })
            .when(!self.storage.message.is_empty(), |card| {
                card.child(div().text_sm().child(self.storage.message.clone()))
            })
            .when_some(self.storage.error.as_ref(), |card, error| {
                card.child(
                    div().text_sm().text_color(cx.theme().danger)
                        .whitespace_normal().child(display_text(error)),
                )
            })
            .when_some(active, |card, (action, check)| {
                card.child(render_storage_status(action, check.snapshot().as_ref(), cx))
            });
        let card = match &self.storage.contents {
            StorageContents::Inventory(inventory) => card
                .child(technical_path("storage-workspace-path", "Inspected workspace", &inventory.workspace, cx))
                .child(div().text_sm().font_semibold().child(inventory_summary(inventory)))
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(
                    "Logical file sizes at inspection. Shared or compressed files can occupy a different amount on disk.",
                ))
                .child(v_flex().gap_1().children(inventory.usage.iter().map(|usage| {
                    h_flex().gap_2()
                        .child(div().flex_1().text_sm().child(usage.category.label()))
                        .child(div().text_sm().child(format!(
                            "{} · {}",
                            count_label(usage.files, "file", "files"),
                            format_bytes(usage.bytes)
                        )))
                })))
                .child(div().border_t_1().border_color(cx.theme().border).pt_2().text_sm().font_semibold()
                    .child("Review cache removal"))
                .when(inventory.active, |card| {
                    card.child(div().text_sm().text_color(cx.theme().warning)
                        .child("This workspace is active. Finish or stop its work before reviewing cleanup."))
                })
                .child(
                    h_flex().gap_2().flex_wrap()
                        .child(Button::new("storage-review-completed")
                            .label("Review completed cache…")
                            .disabled(busy || inventory.active)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.review_storage(StorageAction::ReviewCompleted, cx)
                            })))
                        .child(Button::new("storage-review-incomplete")
                            .label("Review incomplete discard…")
                            .disabled(busy || inventory.active)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.review_storage(StorageAction::ReviewIncomplete, cx)
                            }))),
                )
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(
                    "Incomplete discard also selects eligible partial transfers and resume data. Those files will need to download again.",
                )),
            StorageContents::Review(review) => {
                let incomplete = review.entries().iter().filter(|entry| entry.incomplete).count();
                card.child(div().text_sm().font_semibold().child("Review removal"))
                    .child(div().text_sm().child(
                        "Only the listed removal candidates are selected. Final output, verified Handoff files, plans, results and sharing records are retained.",
                    ))
                    .when(incomplete > 0, |card| {
                        card.child(div().text_sm().text_color(cx.theme().warning).child(format!(
                            "{} selected for removal. This discards saved download progress; continuing requires downloading the data again.",
                            count_label(incomplete, "incomplete file", "incomplete files")
                        )))
                    })
                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child(
                        "Removal rechecks ownership, file identity and sharing requirements. Changed or protected files are retained.",
                    ))
                    .child(
                        h_flex().gap_2()
                            .child(Button::new("storage-apply")
                                .debug_selector(|| "storage-apply".into())
                                .label("Remove reviewed files")
                                .danger()
                                .disabled(busy || review.entries().is_empty())
                                .on_click(cx.listener(|this, _, _, cx| this.apply_storage_cleanup(cx))))
                            .child(Button::new("storage-cancel-review")
                                .label("Back to inspection")
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| this.inspect_selected_storage(cx)))),
                    )
            }
            StorageContents::Result(_) => card.child(
                div().text_xs().text_color(cx.theme().muted_foreground).child(
                    "Inspect again to measure current storage or review another cleanup.",
                ),
            ),
            StorageContents::Empty => card,
        };
        card.child(self.render_storage_details(cx))
    }

    fn render_storage_details(&self, cx: &Context<Self>) -> Div {
        let count = self.storage.details();
        if count == 0 {
            return div();
        }
        let pages = count.div_ceil(DETAIL_PAGE_SIZE);
        let page = self.storage.page.min(pages.saturating_sub(1));
        let first = page * DETAIL_PAGE_SIZE;
        let end = (first + DETAIL_PAGE_SIZE).min(count);
        let mut details = v_flex().min_w_0().gap_2();
        for index in first..end {
            let row = match &self.storage.contents {
                StorageContents::Inventory(inventory) => {
                    if let Some(reason) = inventory.repair_required.get(index) {
                        detail_row("Repair needed", reason, None, cx.theme().warning, cx)
                    } else if let Some(reason) = inventory
                        .retained
                        .get(index - inventory.repair_required.len())
                    {
                        detail_row("Retained", reason, None, cx.theme().muted_foreground, cx)
                    } else {
                        continue;
                    }
                }
                StorageContents::Review(review) => {
                    if let Some(entry) = review.entries().get(index) {
                        detail_row(
                            if entry.incomplete {
                                "Remove · incomplete"
                            } else {
                                "Remove · completed cache"
                            },
                            &storage_path(&entry.relative_path),
                            Some(entry.bytes),
                            if entry.incomplete {
                                cx.theme().warning
                            } else {
                                cx.theme().foreground
                            },
                            cx,
                        )
                    } else if let Some(reason) =
                        review.retained().get(index - review.entries().len())
                    {
                        detail_row("Retained", reason, None, cx.theme().muted_foreground, cx)
                    } else {
                        continue;
                    }
                }
                StorageContents::Result(result) => {
                    let Some(item) = result.items.get(index) else {
                        continue;
                    };
                    let (label, color) = match item.disposition {
                        CacheCleanupDisposition::Removed => ("Removed", cx.theme().success),
                        CacheCleanupDisposition::Retained => {
                            ("Retained", cx.theme().muted_foreground)
                        }
                        CacheCleanupDisposition::Failed => ("Could not remove", cx.theme().danger),
                    };
                    detail_row(
                        label,
                        &storage_path(&item.relative_path),
                        Some(item.bytes),
                        color,
                        cx,
                    )
                    .when_some(item.detail.as_ref(), |row, reason| {
                        row.child(
                            div()
                                .text_xs()
                                .whitespace_normal()
                                .child(display_text(reason)),
                        )
                    })
                }
                StorageContents::Empty => continue,
            };
            details = details.child(row);
        }
        details.child(
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .text_xs()
                        .child(format!("Details {}–{end} of {count}", first + 1)),
                )
                .child(
                    Button::new("storage-details-prev")
                        .label("Previous")
                        .small()
                        .disabled(page == 0)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.storage.page = this.storage.page.saturating_sub(1);
                            this.storage_scroll.set_offset(Point::default());
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("storage-details-next")
                        .debug_selector(|| "storage-details-next".into())
                        .label("Next")
                        .small()
                        .disabled(page + 1 >= pages)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.storage.page = (page + 1).min(pages.saturating_sub(1));
                            this.storage_scroll.set_offset(Point::default());
                            cx.notify();
                        })),
                ),
        )
    }
}

// Deletion reviews must not silently truncate distinct long paths. Preserve
// readable native spelling; use Rust's escaped native representation for
// control characters or paths that cannot be represented as UTF-8.
fn storage_path(path: &Path) -> String {
    match path.to_str() {
        Some(value) if !value.chars().any(char::is_control) => value.to_owned(),
        _ => format!("{path:?}"),
    }
}

fn inventory_summary(inventory: &WorkspaceStorage) -> String {
    let files = inventory.usage.iter().map(|usage| usage.files).sum();
    let bytes = inventory
        .usage
        .iter()
        .map(|usage| u128::from(usage.bytes))
        .sum();
    format!(
        "{} in this run · {} total",
        count_label(files, "file", "files"),
        estimated_bytes(bytes, 0)
    )
}

fn detail_row(label: &'static str, detail: &str, bytes: Option<u64>, color: Hsla, cx: &App) -> Div {
    v_flex()
        .min_w_0()
        .gap_1()
        .border_t_1()
        .border_color(cx.theme().border)
        .pt_2()
        .child(
            h_flex()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .text_xs()
                        .font_semibold()
                        .text_color(color)
                        .child(label),
                )
                .when_some(bytes, |row, bytes| {
                    row.child(div().text_xs().child(format_bytes(bytes)))
                }),
        )
        .child(div().text_xs().whitespace_normal().child(detail.to_owned()))
}

fn cleanup_summary(result: &CacheCleanupResult) -> (Tone, String) {
    let mut removed = 0usize;
    let mut retained = 0usize;
    let mut failed = 0usize;
    let mut bytes = 0u64;
    for item in &result.items {
        match item.disposition {
            CacheCleanupDisposition::Removed => {
                removed += 1;
                bytes = bytes.saturating_add(item.bytes);
            }
            CacheCleanupDisposition::Retained => retained += 1,
            CacheCleanupDisposition::Failed => failed += 1,
        }
    }
    let (tone, outcome) = if result.stopped {
        (Tone::Stopped, "Cleanup stopped")
    } else if failed > 0 {
        (Tone::Error, "Cleanup finished with errors")
    } else {
        (Tone::Success, "Cleanup finished")
    };
    let message = format!(
        "{outcome}: {removed} removed ({}), {retained} retained, {failed} failed.",
        format_bytes(bytes)
    );
    (tone, message)
}

pub(super) fn progress_detail(progress: &StorageProgress) -> String {
    let counts = match progress.total_files {
        Some(total) => format!(
            "{} of {}",
            progress.completed_files,
            count_label(total, "file", "files")
        ),
        None => format!(
            "{} inspected",
            count_label(progress.completed_files, "file", "files")
        ),
    };
    let bytes = format!(
        " · {} {}",
        format_bytes(progress.bytes_read),
        if progress.phase == StoragePhase::Inspecting {
            "measured"
        } else {
            "read locally"
        },
    );
    format!("{counts}{bytes}")
}

fn render_storage_status(
    action: StorageAction,
    progress: Option<&StorageProgress>,
    cx: &App,
) -> Div {
    if let Some(progress) = progress {
        render_storage_progress(progress, cx)
    } else {
        h_flex()
            .gap_2()
            .child(crate::busy::spinner("storage-pending", None))
            .child(action.label())
    }
}

pub(super) fn render_storage_progress(progress: &StorageProgress, cx: &App) -> Div {
    v_flex()
        .min_w_0()
        .gap_1()
        .child(
            h_flex()
                .gap_2()
                .child(crate::busy::spinner(
                    "storage-progress-spinner",
                    Some(cx.theme().primary),
                ))
                .child(div().font_semibold().child(Text::new(
                    "storage-progress-phase".into(),
                    progress.phase.label().into(),
                ))),
        )
        .child(div().text_xs().child(Text::new(
            "storage-progress-counts".into(),
            progress_detail(progress).into(),
        )))
        .when_some(
            progress.total_files.filter(|total| *total > 0),
            |view, total| {
                view.child(
                    Progress::new("storage-file-progress")
                        .with_size(px(5.))
                        .accessibility_label("Workspace storage operation progress")
                        .value(
                            ((progress.completed_files as f64 / total as f64) * 100.0)
                                .clamp(0.0, 100.0) as f32,
                        ),
                )
            },
        )
}

#[cfg(test)]
pub(super) mod tests {
    use super::{
        FetcherWindow, StorageAction, StorageContents, StorageState, Tone, Work, progress_detail,
        storage_path,
    };
    use crate::window::sources::SettingsTab;
    use crate::window::sources::preference_tests::{
        click_settings, close_settings_window, offline_settings_window, save_settings,
        settings_frame,
    };
    use gpui::{
        Entity, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput, Point,
        TestAppContext, VisualTestContext, point, px,
    };
    use retro_fetcher::application::{
        CacheCleanupDisposition, CacheCleanupItemResult, CacheCleanupResult, Session,
        SourcePreferences, StoragePhase, StorageProgress, WorkspaceStorage,
    };
    use retro_fetcher::sources::SourceId;
    use std::path::{Component, Path, PathBuf};
    use std::sync::{Arc, atomic::Ordering};
    use std::{fs, io};

    pub(in crate::window) fn inspect_owned_storage(
        view: &Entity<FetcherWindow>,
        folder: PathBuf,
        cx: &mut VisualTestContext,
    ) {
        view.update(cx, |view, cx| {
            view.check_storage(folder, StorageAction::Inspect, cx)
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn shared_destination_storage_selects_one_run_and_cancel_retains_the_review(
        cx: &mut TestAppContext,
    ) {
        use crate::window::Section;
        use crate::window::workspace_runs::{RunPurpose, tests::shared_runs_fixture};

        let owned = tempfile::tempdir().unwrap();
        let (destination, runs) = shared_runs_fixture(owned.path());
        let (view, ref mut cx) =
            offline_settings_window(&owned.path().join("preferences.json"), cx);
        let draft = owned.path().join("First.json");
        view.update(cx, |view, cx| view.open_saved_plan(draft.clone(), cx));
        cx.run_until_parked();
        view.update(cx, |view, cx| {
            view.section = Section::Sources;
            view.settings_tab = SettingsTab::Storage;
            view.inspect_storage_run(destination.clone(), runs[0].clone(), cx);
        });
        cx.run_until_parked();
        settings_frame(cx);
        view.read_with(cx, |view, _| {
            let StorageContents::Inventory(inventory) = &view.storage.contents else {
                panic!(
                    "the selected run should be inspected: {:?}",
                    view.storage.error
                );
            };
            assert_eq!(inventory.workspace, runs[0].workspace);
        });
        view.update(cx, |view, cx| {
            view.request_download_runs(owned.path().to_owned(), RunPurpose::Storage, cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert!(matches!(view.idle_footer().0, Tone::Error))
        });
        view.update(cx, |view, cx| {
            view.request_download_runs(destination.clone(), RunPurpose::Storage, cx);
        });
        cx.run_until_parked();
        settings_frame(cx);
        click_settings("saved-run-cancel", cx);
        view.read_with(cx, |view, _| {
            assert!(matches!(
                view.idle_footer(),
                (Tone::Stopped, "Saved run selection cancelled")
            ));
            assert_eq!(view.storage.folder.as_ref(), Some(&destination));
            assert!(matches!(
                view.storage.contents,
                StorageContents::Inventory(_)
            ));
            assert_eq!(view.document_path.as_ref(), Some(&draft));
        });
        view.update(cx, |view, cx| {
            view.request_download_runs(destination.clone(), RunPurpose::Storage, cx);
        });
        cx.run_until_parked();
        settings_frame(cx);
        click_settings("saved-run-select-1", cx);
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            let StorageContents::Inventory(inventory) = &view.storage.contents else {
                panic!(
                    "the second run should be inspected: {:?}",
                    view.storage.error
                );
            };
            assert_eq!(inventory.workspace, runs[1].workspace);
            assert!(matches!(view.idle_footer().0, Tone::Success));
            assert_eq!(view.storage.selection.as_ref().unwrap().0, destination);
            assert_eq!(view.document_path.as_ref(), Some(&draft));
        });
        assert_eq!(
            fs::read(destination.join("unrelated.txt")).unwrap(),
            b"keep this file"
        );
        close_settings_window(&view, cx);
    }

    #[gpui::test]
    fn storage_keeps_the_explicit_legacy_run_when_new_runs_share_its_folder(
        cx: &mut TestAppContext,
    ) {
        use crate::window::{
            Section,
            workspace_runs::{RunPurpose, tests::shared_runs_fixture},
        };
        use retro_fetcher::application::list_download_runs;

        for direct_cli in [false, true] {
            let owned = tempfile::tempdir().unwrap();
            let (destination, runs) = shared_runs_fixture(owned.path());
            let legacy = if direct_cli {
                destination.clone()
            } else {
                destination.join(".retro-fetcher")
            };
            // Recreate the two retained pre-namespace layouts without changing
            // their saved review bytes. The neighboring namespaced run stays.
            for entry in fs::read_dir(&runs[0].workspace).unwrap() {
                let entry = entry.unwrap();
                fs::rename(entry.path(), legacy.join(entry.file_name())).unwrap();
            }
            fs::remove_dir(&runs[0].workspace).unwrap();
            // A started legacy workspace binds its retained snapshot with this
            // marker. It can then coexist with unrelated visible output files.
            fs::write(legacy.join("reviewed-plan.sha256"), &runs[0].plan_sha256).unwrap();
            let neighboring_review = fs::read(&runs[1].plan_path).unwrap();
            let listed = list_download_runs(&destination).unwrap();
            assert_eq!(listed.len(), 2);
            let index = listed
                .iter()
                .position(|run| run.workspace == legacy)
                .unwrap();
            let (view, ref mut cx) =
                offline_settings_window(&owned.path().join("preferences.json"), cx);
            let draft = owned.path().join("First.json");
            view.update(cx, |view, cx| view.open_saved_plan(draft.clone(), cx));
            cx.run_until_parked();
            view.update(cx, |view, cx| {
                view.section = Section::Sources;
                view.settings_tab = SettingsTab::Storage;
                view.request_download_runs(destination.clone(), RunPurpose::Storage, cx);
            });
            cx.run_until_parked();
            settings_frame(cx);
            click_settings(
                if index == 0 {
                    "saved-run-select-0"
                } else {
                    "saved-run-select-1"
                },
                cx,
            );
            cx.run_until_parked();
            view.read_with(cx, |view, _| {
                let StorageContents::Inventory(inventory) = &view.storage.contents else {
                    panic!(
                        "explicit legacy selection must remain inspectable: {:?}",
                        view.storage.error
                    );
                };
                assert_eq!(inventory.workspace, legacy);
                assert_eq!(inventory.folder, destination);
                assert_eq!(view.document_path.as_ref(), Some(&draft));
            });
            view.update(cx, |view, cx| {
                view.review_storage(StorageAction::ReviewIncomplete, cx)
            });
            cx.run_until_parked();
            view.read_with(cx, |view, _| {
                let StorageContents::Review(review) = &view.storage.contents else {
                    panic!(
                        "cleanup review must keep the explicitly selected legacy run: {:?}",
                        view.storage.error
                    );
                };
                assert_eq!(review.folder(), destination);
                assert!(review.entries().is_empty());
                assert_eq!(
                    view.storage.selection.as_ref().unwrap().1.run_id,
                    listed[index].run_id
                );
                assert_eq!(view.document_path.as_ref(), Some(&draft));
            });
            assert_eq!(fs::read(&runs[1].plan_path).unwrap(), neighboring_review);
            assert_eq!(
                fs::read(destination.join("unrelated.txt")).unwrap(),
                b"keep this file"
            );
            close_settings_window(&view, cx);
        }
    }

    fn click_before_worker_settles(selector: &'static str, cx: &mut VisualTestContext) {
        let position = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("Expected a rendered {selector} control"))
            .center();
        let modifiers = Modifiers::default();
        cx.update(|window, cx| {
            window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position,
                    modifiers,
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            window.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position,
                    modifiers,
                    click_count: 1,
                }),
                cx,
            );
        });
        settings_frame(cx);
    }

    fn partial_archive_workspace(
        root: &Path,
        preferences: &SourcePreferences,
    ) -> (PathBuf, PathBuf, PathBuf) {
        // Each key is SHA-256 of the transfer locator for the matching synthetic
        // Internet Archive file. The last partial lacks a valid ownership marker.
        const LOCATOR_KEYS: [&str; 12] = [
            "22b12f92e3e9534a7d0b75c38d6a98afbfb9ec1b4289e254f51cc02b1f795a09",
            "d1716efcc787aefd19c1c9837d8bd685808effa32f2e7a042632df5f586ec830",
            "bf20b21becc718caf430032e7c190c45971fc9e2daa5b9197d0f2169b9d1f745",
            "5d79be117af03110e9d2206b26af004f4369c69336f52b222e5902267f125982",
            "a7096ae71769f9a88550bc264c05f060ed868e3c3842b1d6f1e74c39664824e1",
            "e2556bbf31c98dcbac9e0c71014ca1ec51c98fb5a16bf3c4f600f66b75d1207a",
            "5ec6786e02e3cf525a275d97f10c0b16ea1c63d5bd735a301e94028ac609deeb",
            "414e9b71fdbe068d8459249fca680e9625c32f5b1ffc448d25db6acd95f5494b",
            "d4fb6a50cfb886cdf5e3f129a9d2979418bc363dcac4b292fcaacbee06d1bca3",
            "36cc2a2fb04b99539dd410f7119d463b9a5a005ffe6721844e029857603a7dbd",
            "489ab80ca76cdc8448711c8bb404eace10cbee4534ec679a80c508d6d068ddff",
            "4da462b9bb0fb63495b02c971b1de0a67ad4feb4914f11f4269af1c5e7484367",
        ];
        let roms = (0..LOCATOR_KEYS.len())
            .map(|index| {
                format!(
                    r#"{{"name":"transfer-{index}.bin","size":3,
                        "hashes":{{"md5":"900150983cd24fb0d6963f7d28e17f72"}},
                        "source":{{"internet_archive":{{"item_id":"owned-fixture",
                            "file_path":"transfer-{index}.bin","file_size":3,
                            "file_md5":"900150983cd24fb0d6963f7d28e17f72"}}}}}}"#
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let plan = root.join("storage-plan.json");
        fs::write(
            &plan,
            format!(
                r#"{{"schema_version":2,"catalog":{{"sha256":"{}","header":{{"name":"Owned"}}}},
                    "sets":[{{"name":"Owned set","roms":[{roms}]}}]}}"#,
                "a".repeat(64)
            ),
        )
        .unwrap();
        let folder = root.join("download");
        let mut session = Session::open_plan(&plan).unwrap();
        let (workspace, _) = session
            .approve_download_destination(&folder, preferences)
            .unwrap();
        // Simulate a started workspace with the exact identity bound by approval.
        fs::write(
            workspace.join("reviewed-plan.sha256"),
            session.saved_plan_sha256().unwrap(),
        )
        .unwrap();
        fs::File::create(workspace.join("run.lock")).unwrap();
        fs::create_dir(workspace.join("verified")).unwrap();
        let cache = workspace.join("downloads");
        fs::create_dir(&cache).unwrap();
        let (unowned, owned) = LOCATOR_KEYS.split_last().unwrap();
        for key in owned {
            fs::write(cache.join(format!("{key}.part")), b"a").unwrap();
            fs::write(
                cache.join(format!("{key}.resume.json")),
                format!(
                    r#"{{"key":"{key}","etag":"\"owned\"","resource_sha256":"{}"}}"#,
                    "b".repeat(64)
                ),
            )
            .unwrap();
        }
        let retained = cache.join(format!("{unowned}.part"));
        fs::write(&retained, b"unowned").unwrap();
        let sentinel = folder.join("retain.txt");
        fs::write(&sentinel, b"separate user file").unwrap();
        (folder, retained, sentinel)
    }

    #[gpui::test]
    fn settings_tabs_keep_reviewed_storage_candidates(cx: &mut TestAppContext) {
        let owned = tempfile::tempdir().unwrap();
        let path = owned.path().join("preferences.json");
        let mut preferences = SourcePreferences::default();
        preferences.set_enabled(SourceId::BitTorrentMagnet, false);
        preferences.set_enabled(SourceId::InternetArchiveItems, true);
        preferences.save(&path, None).unwrap();
        let (folder, retained, sentinel) = partial_archive_workspace(owned.path(), &preferences);
        assert!(folder.starts_with(owned.path()));
        let (view, ref mut cx) = offline_settings_window(&path, cx);
        let source_offset = view.read_with(cx, |view, _| {
            assert!(view.settings_scroll.max_offset().y > px(80.));
            view.settings_scroll.set_offset(point(px(0.), px(-80.)));
            view.settings_scroll.offset()
        });
        settings_frame(cx);
        click_settings("settings-storage-tab", cx);
        view.update(cx, |view, cx| {
            view.check_storage(folder.clone(), StorageAction::ReviewIncomplete, cx);
        });
        cx.run_until_parked();
        settings_frame(cx);
        let (entries, retained_entries) = view.read_with(cx, |view, _| {
            let StorageContents::Review(review) = &view.storage.contents else {
                panic!("expected a real cleanup review: {:?}", view.storage.error);
            };
            assert_eq!(view.settings_scroll.offset(), source_offset);
            assert_eq!(view.storage_scroll.offset(), Point::default());
            assert_eq!(review.folder(), folder);
            assert!(matches!(view.idle_footer().0, Tone::Warning));
            assert_eq!(review.entries().len(), 22);
            assert!(!review.retained().is_empty());
            (review.entries().to_vec(), review.retained().to_vec())
        });
        let reviewed_files = entries
            .iter()
            .map(|entry| {
                assert!(
                    entry
                        .relative_path
                        .components()
                        .all(|part| matches!(part, Component::Normal(_)))
                );
                let file = folder.join(&entry.relative_path);
                let bytes = fs::read(&file).unwrap();
                (file, bytes)
            })
            .collect::<Vec<_>>();
        let storage_offset = view.read_with(cx, |view, _| {
            let max = view.storage_scroll.max_offset().y;
            assert!(max > px(80.));
            view.storage_scroll.set_offset(point(px(0.), -max));
            view.storage_scroll.offset()
        });
        settings_frame(cx);
        click_settings("settings-sharing-tab", cx);
        click_settings("settings-storage-tab", cx);
        view.read_with(cx, |view, _| {
            assert_eq!(view.storage_scroll.offset(), storage_offset);
        });
        click_settings("storage-details-next", cx);
        let page = view.read_with(cx, |view, _| {
            assert_eq!(view.storage.page, 1);
            assert_eq!(view.storage_scroll.offset(), Point::default());
            assert_eq!(view.settings_scroll.offset(), source_offset);
            view.storage.page
        });

        click_settings("settings-sources-tab", cx);
        view.update(cx, |view, cx| {
            assert_eq!(view.settings_scroll.offset(), source_offset);
            assert!(
                view.preferences
                    .set_enabled(SourceId::InternetArchiveItems, false)
            );
            view.preferences_dirty = true;
            cx.notify();
        });
        settings_frame(cx);
        save_settings(cx);
        assert!(
            !SourcePreferences::open(&path)
                .unwrap()
                .is_enabled(SourceId::InternetArchiveItems)
        );
        click_settings("settings-sharing-tab", cx);
        click_settings("settings-storage-tab", cx);
        view.read_with(cx, |view, _| {
            let StorageContents::Review(review) = &view.storage.contents else {
                panic!("tab navigation and Save must preserve the reviewed candidates");
            };
            assert_eq!(view.storage.folder.as_deref(), Some(folder.as_path()));
            assert_eq!(review.folder(), folder);
            assert_eq!(review.entries(), entries.as_slice());
            assert_eq!(review.retained(), retained_entries.as_slice());
            assert!(matches!(
                view.idle_footer(),
                (Tone::Success, "Preferences saved")
            ));
            assert_eq!(view.storage.page, page);
        });
        for (file, bytes) in &reviewed_files {
            assert_eq!(&fs::read(file).unwrap(), bytes);
        }
        assert_eq!(fs::read(&sentinel).unwrap(), b"separate user file");
        assert_eq!(fs::read(&retained).unwrap(), b"unowned");

        click_settings("storage-apply", cx);
        cx.run_until_parked();
        settings_frame(cx);
        view.read_with(cx, |view, _| {
            let StorageContents::Result(result) = &view.storage.contents else {
                panic!("expected a recorded Apply result: {:?}", view.storage.error);
            };
            assert!(matches!(view.idle_footer().0, Tone::Success));
            assert_eq!(result.items.len(), entries.len());
            assert!(
                result
                    .items
                    .iter()
                    .all(|item| item.disposition == CacheCleanupDisposition::Removed)
            );
            assert_eq!(view.settings_scroll.offset(), source_offset);
        });
        for (file, _) in &reviewed_files {
            assert!(!file.try_exists().unwrap());
        }

        // VisualTestContext::simulate_click drains the test executor. Dispatch
        // both clicks without draining it so Stop reaches this live inspection.
        let check = view.update(cx, |view, cx| {
            view.check_storage(folder.clone(), StorageAction::Inspect, cx);
            match &view.work {
                Some(Work::Storage(StorageAction::Inspect, check)) => Arc::clone(check),
                _ => panic!("inspection did not begin"),
            }
        });
        settings_frame(cx);
        assert!(cx.debug_bounds("storage-stop").is_none());
        let stop = cx.debug_bounds("stop-current-work").unwrap();
        let guidance = cx.debug_bounds("storage-stop-guidance").unwrap();
        click_before_worker_settles("settings-sharing-tab", cx);
        view.read_with(cx, |view, _| {
            assert_eq!(view.settings_tab, SettingsTab::TorrentSharing);
            assert!(matches!(
                &view.work,
                Some(Work::Storage(StorageAction::Inspect, active)) if Arc::ptr_eq(active, &check)
            ));
        });
        assert!(cx.debug_bounds("storage-stop").is_none());
        assert_eq!(cx.debug_bounds("stop-current-work"), Some(stop));
        assert_eq!(cx.debug_bounds("storage-stop-guidance"), Some(guidance));
        click_before_worker_settles("nav-activity", cx);
        assert!(view.read_with(cx, |view, _| view.section == super::Section::Activity));
        click_before_worker_settles("stop-current-work", cx);
        assert!(check.stopped.load(Ordering::Relaxed));
        cx.run_until_parked();
        settings_frame(cx);
        assert!(cx.debug_bounds("stop-current-work").is_none());
        assert!(cx.debug_bounds("storage-stop-guidance").is_none());
        view.read_with(cx, |view, _| {
            assert!(!view.busy());
            assert!(matches!(view.storage.contents, StorageContents::Empty));
            assert!(view.storage.message.contains("Storage check stopped"));
            assert!(
                matches!(view.idle_footer(), (Tone::Stopped, text) if text == view.storage.message)
            );
            assert_eq!(view.settings_scroll.offset(), source_offset);
        });
        click_settings("nav-settings", cx);
        assert!(view.read_with(cx, |view, _| matches!(view.idle_footer().0, Tone::Stopped)));
        click_settings("nav-activity", cx);
        assert!(view.read_with(cx, |view, _| !matches!(view.idle_footer().0, Tone::Stopped)));
        assert_eq!(fs::read(&sentinel).unwrap(), b"separate user file");
        assert_eq!(fs::read(&retained).unwrap(), b"unowned");
        close_settings_window(&view, cx);
    }

    struct StorageBusyHost {
        progress: Option<StorageProgress>,
        renders: std::rc::Rc<std::cell::Cell<usize>>,
    }

    impl gpui_kit::Render for StorageBusyHost {
        fn render(
            &mut self,
            _: &mut gpui_kit::Window,
            cx: &mut gpui_kit::Context<Self>,
        ) -> impl gpui_kit::IntoElement {
            self.renders.set(self.renders.get() + 1);
            super::render_storage_status(StorageAction::Inspect, self.progress.as_ref(), cx)
        }
    }

    #[gpui::test]
    fn storage_busy_states_leave_display_frame_loop_idle(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{px, size};
        use std::{cell::Cell, rc::Rc, time::Duration};

        cx.update(gpui_kit::init);
        let renders = Rc::new(Cell::new(0));
        let window = cx.open_window(size(px(500.), px(200.)), {
            let renders = Rc::clone(&renders);
            move |_, _| StorageBusyHost {
                progress: None,
                renders,
            }
        });
        let progress = StorageProgress {
            phase: StoragePhase::Inspecting,
            completed_files: 1,
            total_files: None,
            bytes_read: 1024,
            total_bytes: None,
        };
        for next in [
            None,
            Some(progress),
            Some(StorageProgress {
                phase: StoragePhase::Revalidating,
                total_files: Some(4),
                ..progress
            }),
        ] {
            window
                .update(cx, |host, _, cx| {
                    host.progress = next;
                    cx.notify();
                })
                .unwrap();
            cx.run_until_parked();
            assert_eq!(
                window
                    .update(cx, |_, window, cx| window.simulate_next_frame(cx))
                    .unwrap(),
                0,
                "Storage busy states must leave display frames idle between timer ticks",
            );
            let before = renders.get();
            cx.executor().advance_clock(Duration::from_millis(50));
            cx.run_until_parked();
            assert!(
                renders.get() > before,
                "the Storage indicator must keep animating"
            );
        }
    }

    fn inventory() -> WorkspaceStorage {
        WorkspaceStorage {
            folder: PathBuf::from("owned-download"),
            workspace: PathBuf::from("owned-download/.retro-fetcher"),
            usage: Vec::new(),
            retained: Vec::new(),
            repair_required: Vec::new(),
            active: false,
        }
    }

    #[test]
    fn storage_progress_uses_the_counted_file_and_preserves_byte_meaning() {
        for (phase, completed_files, total_files, bytes_read, expected) in [
            (
                StoragePhase::Inspecting,
                0,
                None,
                0,
                "0 files inspected · 0 B measured",
            ),
            (
                StoragePhase::Inspecting,
                1,
                None,
                1024,
                "1 file inspected · 1.0 KiB measured",
            ),
            (
                StoragePhase::Inspecting,
                2,
                None,
                2048,
                "2 files inspected · 2.0 KiB measured",
            ),
            (
                StoragePhase::Reviewing,
                0,
                Some(1),
                0,
                "0 of 1 file · 0 B read locally",
            ),
            (
                StoragePhase::Removing,
                1,
                Some(1),
                3072,
                "1 of 1 file · 3.0 KiB read locally",
            ),
            (
                StoragePhase::Revalidating,
                1,
                Some(2),
                4096,
                "1 of 2 files · 4.0 KiB read locally",
            ),
        ] {
            let progress = StorageProgress {
                phase,
                completed_files,
                total_files,
                bytes_read,
                total_bytes: None,
            };
            assert_eq!(progress_detail(&progress), expected);
        }
    }

    #[test]
    fn cleanup_path_display_keeps_long_names_distinguishable() {
        let prefix = "owned/".to_owned() + &"a".repeat(2100);
        let first = PathBuf::from(format!("{prefix}-first.bin"));
        let second = PathBuf::from(format!("{prefix}-second.bin"));
        assert_ne!(storage_path(&first), storage_path(&second));
        assert!(storage_path(&first).ends_with("-first.bin"));
        assert!(!storage_path(Path::new("owned/line\nname.bin")).contains('\n'));
    }

    #[test]
    fn storage_stop_explains_what_happens_to_files() {
        for action in [
            StorageAction::Inspect,
            StorageAction::ReviewCompleted,
            StorageAction::ReviewIncomplete,
        ] {
            assert!(action.stop_guidance().contains("Nothing is removed"));
        }
        let apply = StorageAction::Apply.stop_guidance();
        assert!(apply.contains("prevents further removals"));
        assert!(apply.contains("already removed"));
    }

    #[test]
    fn late_stop_discards_read_only_results_but_preserves_applied_effects() {
        let mut state = StorageState::default();
        state.start(PathBuf::from("owned-download"), StorageAction::Inspect);
        state.settle(
            StorageAction::Inspect,
            true,
            Ok(StorageContents::Inventory(inventory())),
        );
        assert!(matches!(state.contents, StorageContents::Empty));
        assert!(state.message.contains("stopped"));

        let result = CacheCleanupResult {
            items: vec![
                CacheCleanupItemResult {
                    relative_path: PathBuf::from("cache/completed.bin"),
                    bytes: 1024,
                    disposition: CacheCleanupDisposition::Removed,
                    detail: None,
                },
                CacheCleanupItemResult {
                    relative_path: PathBuf::from("cache/partial.bin"),
                    bytes: 2048,
                    disposition: CacheCleanupDisposition::Retained,
                    detail: Some("Stopped before removal".into()),
                },
            ],
            stopped: true,
        };
        state.start(PathBuf::from("owned-download"), StorageAction::Apply);
        let tone = state.settle(
            StorageAction::Apply,
            true,
            Ok(StorageContents::Result(result)),
        );
        assert!(matches!(tone, Tone::Stopped));
        assert!(matches!(state.contents, StorageContents::Result(_)));
        assert_eq!(
            state.message,
            "Cleanup stopped: 1 removed (1.0 KiB), 1 retained, 0 failed."
        );
    }

    #[test]
    fn failed_reinspection_cannot_leave_prior_inventory_actionable() {
        let mut state = StorageState::default();
        state.start(PathBuf::from("owned-download"), StorageAction::Inspect);
        state.settle(
            StorageAction::Inspect,
            false,
            Ok(StorageContents::Inventory(inventory())),
        );
        assert!(matches!(state.contents, StorageContents::Inventory(_)));
        state.start(PathBuf::from("different-download"), StorageAction::Inspect);
        let tone = state.settle(
            StorageAction::Inspect,
            false,
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Cannot read selected workspace",
            )),
        );
        assert!(matches!(state.contents, StorageContents::Empty));
        assert!(matches!(tone, Tone::Error));
        assert_eq!(state.folder, Some(PathBuf::from("different-download")));
        assert!(
            state
                .error
                .as_deref()
                .is_some_and(|error| error.contains("Cannot read"))
        );
    }
}
