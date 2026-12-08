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
    CacheCleanupDisposition, CacheCleanupResult, CacheCleanupReview, StoragePhase, StorageProgress,
    WorkspaceStorage, apply_workspace_cache_cleanup, inspect_workspace_storage,
    review_workspace_cache_cleanup_with_readers,
};

use crate::picker::{self, OpenKind};
use crate::review::display_text;

use super::batch::count_label;
use super::download_activity::format_bytes;
use super::{FetcherWindow, Work, input_path};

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
    ) {
        self.page = 0;
        // A late Stop must not expose a new deletion review. An apply result is
        // different: it records effects that may already have happened.
        if action != StorageAction::Apply && stopped {
            self.message = "Storage check stopped. Inspect again when you are ready.".into();
            return;
        }
        match result {
            Ok(contents) => {
                self.message = match &contents {
                    StorageContents::Inventory(inventory) => {
                        self.folder = Some(inventory.folder.clone());
                        "Storage measured. Review cache cleanup to see exactly what can be removed."
                            .into()
                    }
                    StorageContents::Review(review) => {
                        self.folder = Some(review.folder().to_owned());
                        if review.entries().is_empty() {
                            "No cache files can be removed under this review. See retained reasons below."
                                .into()
                        } else {
                            format!(
                                "{} · {} selected for removal. Review the paths and consequences below.",
                                count_label(review.entries().len(), "file", "files"),
                                format_bytes(review.bytes())
                            )
                        }
                    }
                    StorageContents::Result(result) => cleanup_summary(result),
                    StorageContents::Empty => String::new(),
                };
                self.contents = contents;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                self.message = if action == StorageAction::Apply {
                    "Cleanup was interrupted. Inspect this folder again before another cleanup attempt."
                } else {
                    "Storage check stopped. Inspect again when you are ready."
                }
                .into();
            }
            Err(error) => {
                self.message = if action == StorageAction::Apply {
                    "Cleanup did not complete. Inspect the folder again before reviewing another removal."
                } else {
                    "Storage could not be checked. Confirm the download folder and try again."
                }
                .into();
                self.error = Some(error.to_string());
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

    fn current_storage_folder(&self, cx: &App) -> Option<PathBuf> {
        if self.uses_single_download(cx) {
            input_path(&self.workspace, cx).or_else(|| self.last_download_workspace.clone())
        } else {
            input_path(&self.batch_destination, cx).or_else(|| {
                self.batch_flow
                    .last_run
                    .as_ref()
                    .map(|run| run.folder.clone())
            })
        }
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
                    Ok(Some(folder)) => this.check_storage(folder, StorageAction::Inspect, cx),
                    Ok(None) => {}
                    Err(error) => {
                        this.storage.error = Some(format!("Could not choose a folder: {error}"));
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
        if let Some(folder) = self.current_storage_folder(cx) {
            self.check_storage(folder, StorageAction::Inspect, cx);
        }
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
        self.storage.start(folder.clone(), action);
        self.settings_scroll.set_offset(Point::default());
        let check = Arc::new(StorageCheck::default());
        let output = self.begin(Work::Storage(action, Arc::clone(&check)), cx);
        self.sync_catalog_browser(cx);
        let worker = Arc::clone(&check);
        let job = cx.background_spawn(async move {
            match action {
                StorageAction::Inspect => inspect_workspace_storage(
                    &folder,
                    sharing_root.as_deref(),
                    &worker.stopped,
                    |progress| worker.observe(progress),
                )
                .map(StorageContents::Inventory),
                StorageAction::ReviewCompleted | StorageAction::ReviewIncomplete => {
                    review_workspace_cache_cleanup_with_readers(
                        &folder,
                        sharing_root.as_deref(),
                        readers,
                        action == StorageAction::ReviewIncomplete,
                        &worker.stopped,
                        |progress| worker.observe(progress),
                    )
                    .map(StorageContents::Review)
                }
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
                this.storage
                    .settle(action, check.stopped.load(Ordering::Relaxed), result);
                this.status = this.storage.message.clone();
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
        self.settings_scroll.set_offset(Point::default());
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
                this.storage.settle(
                    StorageAction::Apply,
                    check.stopped.load(Ordering::Relaxed),
                    result,
                );
                // The review is consumed even after a partial or failed apply.
                // A new attempt always starts with a fresh core inspection.
                this.status = this.storage.message.clone();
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
        let current = self.current_storage_folder(cx);
        let card = v_flex()
            .min_w_0()
            .gap_3()
            .p_3()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius)
            .bg(cx.theme().popover)
            .child(div().text_lg().font_semibold().child("Storage"))
            .child(div().text_sm().text_color(cx.theme().muted_foreground).child(
                "Inspect a download folder, then review the exact cache files before removing them.",
            ))
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Button::new("storage-current")
                            .label("Inspect current download folder")
                            .disabled(busy || current.is_none())
                            .on_click(cx.listener(|this, _, _, cx| this.inspect_current_storage(cx))),
                    )
                    .child(
                        Button::new("storage-browse")
                            .label("Choose another folder…")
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
            .when_some(self.storage.folder.as_ref(), |card, folder| {
                card.child(v_flex().gap_1()
                    .child(div().text_xs().font_semibold().child("Selected download folder"))
                    .child(path_label(folder, cx)))
            })
            .when(!self.storage.message.is_empty(), |card| {
                card.child(div().text_sm().child(self.storage.message.clone()))
            })
            .when_some(self.storage.error.as_ref(), |card, error| {
                card.child(
                    div().text_sm().text_color(cx.theme().danger)
                        .whitespace_normal().child(display_text(error)),
                )
            });
        let card = if let Some((action, check)) = active {
            let stopping = check.stopped.load(Ordering::Relaxed);
            card.child(
                v_flex()
                    .gap_2()
                    .child(render_storage_status(action, check.snapshot().as_ref(), cx))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("storage-stop")
                                    .label(if stopping { "Stopping…" } else { "Stop" })
                                    .disabled(stopping)
                                    .on_click(cx.listener(|this, _, _, cx| this.request_stop(cx))),
                            )
                            .child(div().text_xs().text_color(cx.theme().muted_foreground).child(
                                if action == StorageAction::Apply {
                                    "Stop prevents further removals. The result lists any files already removed."
                                } else {
                                    "This check only reads files. Nothing is removed."
                                },
                            )),
                    ),
            )
        } else {
            card
        };
        let card = match &self.storage.contents {
            StorageContents::Inventory(inventory) => card
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(
                    "Logical file sizes at this check. Shared or compressed storage can use a different amount on disk.",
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
                            this.settings_scroll.set_offset(Point::default());
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("storage-details-next")
                        .label("Next")
                        .small()
                        .disabled(page + 1 >= pages)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.storage.page = (page + 1).min(pages.saturating_sub(1));
                            this.settings_scroll.set_offset(Point::default());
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

fn path_label(path: &Path, cx: &App) -> Div {
    div()
        .min_w_0()
        .text_xs()
        .whitespace_normal()
        .font_family(cx.theme().mono_font_family.clone())
        .child(storage_path(path))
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

fn cleanup_summary(result: &CacheCleanupResult) -> String {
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
    let outcome = if result.stopped {
        "Cleanup stopped"
    } else if failed > 0 {
        "Cleanup finished with errors"
    } else {
        "Cleanup finished"
    };
    format!(
        "{outcome}: {removed} removed ({}), {retained} retained, {failed} failed.",
        format_bytes(bytes)
    )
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
mod tests {
    use super::{StorageAction, StorageContents, StorageState, progress_detail, storage_path};
    use retro_fetcher::application::{
        CacheCleanupDisposition, CacheCleanupItemResult, CacheCleanupResult, StoragePhase,
        StorageProgress, WorkspaceStorage,
    };
    use std::io;
    use std::path::{Path, PathBuf};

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
        state.settle(
            StorageAction::Apply,
            true,
            Ok(StorageContents::Result(result)),
        );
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
        state.settle(
            StorageAction::Inspect,
            false,
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Cannot read selected workspace",
            )),
        );
        assert!(matches!(state.contents, StorageContents::Empty));
        assert_eq!(state.folder, Some(PathBuf::from("different-download")));
        assert!(
            state
                .error
                .as_deref()
                .is_some_and(|error| error.contains("Cannot read"))
        );
    }
}
