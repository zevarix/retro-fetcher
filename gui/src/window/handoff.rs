use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use gpui_base::StyledExt;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::{HandoffProgress, ReviewRow, Session, VerifiedHandoff};

use crate::review::display_text;

use super::handoff_state::{BatchHandoffReview, BatchHandoffStatus, HandoffKey};
use super::handoff_view::checked_status;
use super::presentation::Tone;
use super::{FetcherWindow, Section, SectionNotice, Work, input_path};

const HANDOFF_PAGE_SIZE: usize = 40;
const RECEIVER_PREFERENCE: &str = "retro-distro-desktop-path";

#[derive(Clone)]
pub(super) struct SavedCollectionReturn {
    key: HandoffKey,
    manifest: PathBuf,
    verified: PathBuf,
}

pub(super) struct HandoffReview {
    workspace: PathBuf,
    result: VerifiedHandoff,
    page: usize,
}

#[derive(Clone, Copy)]
pub(super) enum HandoffAction {
    Copy,
    Open,
}

#[derive(Clone, Copy)]
enum HandoffPurpose {
    AfterTransfer,
    Recheck,
    Folder(HandoffAction),
}

impl FetcherWindow {
    pub(super) fn batch_handoff_visible(&self) -> bool {
        self.show_batch_handoff
            && (self.batch_flow.is_downloading() || self.batch_flow.last_run.is_some())
    }

    pub(super) fn active_handoff_progress(&self) -> Option<HandoffProgress> {
        match self.work.as_ref()? {
            Work::VerifyBatchHandoff(check) => {
                let review = self.current_batch_handoff()?;
                Arc::ptr_eq(check, &review.check)
                    .then(|| review.progress())
                    .flatten()
            }
            Work::Download { .. } => {
                let activity = if self.batch_flow.is_downloading() {
                    self.batch_flow.activity.as_ref()
                } else {
                    self.download_activity.as_ref()
                }?;
                activity.handoff_progress.clone()
            }
            _ => None,
        }
    }

    /// Only the current completed worker may supply this display snapshot.
    /// A failed status read, late Stop or mismatched run keeps the fresh check.
    pub(super) fn complete_batch_handoff(
        &mut self,
        completed: Option<BatchHandoffReview>,
        stopped: &AtomicBool,
        cx: &mut Context<Self>,
    ) {
        self.batch_handoff = self.batch_flow.last_run.as_ref().and_then(|run| {
            completed.and_then(|review| {
                review.completed_for_current(&run.folder, &run.fingerprint, stopped)
            })
        });
        self.show_batch_handoff = true;
        if let Some(review) = self.current_batch_handoff()
            && let BatchHandoffStatus::Checked(result) = &review.state
        {
            let (tone, message) = checked_status(self.batch_flow.last_run.as_ref(), result);
            self.automatic_handoff_notice(tone, message);
        } else {
            self.qualify_batch_handoff(HandoffPurpose::AfterTransfer, cx);
        }
    }

    fn automatic_handoff_notice(&mut self, tone: Tone, message: String) {
        // A successful preference save can finish during a download. It must not
        // suppress the later check, but transfer and recovery errors take priority.
        if self.error.is_some()
            || self
                .section_notice
                .as_ref()
                .is_some_and(|notice| !matches!(notice.tone, Tone::Success))
        {
            return;
        }
        // A local error (for example in Sources) can keep its footer while
        // the completed result remains available on return to Handoff.
        let also_visible_in = (self.section != Section::Handoff
            && !matches!(self.idle_footer().0, Tone::Error))
        .then_some(self.section);
        self.section_notice = Some(SectionNotice {
            section: Section::Handoff,
            also_visible_in,
            tone,
            message,
        });
    }

    pub(super) fn current_batch_handoff(&self) -> Option<&BatchHandoffReview> {
        let review = self.batch_handoff.as_ref()?;
        let current = self.batch_flow.last_run.as_ref()?;
        review
            .matches(&current.folder, &current.fingerprint)
            .then_some(review)
    }

    fn current_saved_return(&self) -> Option<&SavedCollectionReturn> {
        self.saved_collection_return.as_ref().filter(|saved| {
            self.current_batch_handoff().is_some_and(|review| {
                review.key == saved.key && review.ready_folder() == Some(saved.verified.as_path())
            })
        })
    }

    pub(super) fn saved_return_path(&self) -> Option<&Path> {
        self.current_saved_return()
            .map(|saved| saved.manifest.as_path())
    }

    pub(super) fn open_saved_return_in_distro(&mut self, choose: bool, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let Some(saved) = self.current_saved_return().cloned() else {
            return;
        };
        let preference = self
            .preferences_path
            .as_deref()
            .and_then(Path::parent)
            .map(|folder| folder.join(RECEIVER_PREFERENCE));
        if !choose
            && let Some(program) = preference
                .as_deref()
                .and_then(|file| std::fs::read_to_string(file).ok())
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        {
            self.launch_distro(program, saved, None, cx);
            return;
        }
        self.picker_open = true;
        let selection = crate::picker::open(cx, crate::picker::OpenKind::Document, None);
        self._picker_task = Some(cx.spawn(async move |this, cx| {
            let selected = selection.await;
            let _ = this.update(cx, |this, cx| {
                this.picker_open = false;
                match selected {
                    Ok(Some(program)) => this.launch_distro(program, saved, preference, cx),
                    Ok(None) => {}
                    Err(error) => this.set_workflow_error(error.to_string()),
                }
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn launch_distro(
        &mut self,
        program: PathBuf,
        saved: SavedCollectionReturn,
        preference: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let activity = self.begin(Work::OpenDistro, cx);
        let launch = cx.background_spawn(async move {
            retro_fetcher::application::desktop_handoff::open_distro(
                &program,
                &saved.manifest,
                &saved.verified,
            )?;
            let remembered =
                preference.is_none_or(|path| remember_receiver(&path, &program).is_ok());
            Ok::<_, std::io::Error>(remembered)
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = launch.await;
            let _ = this.update(cx, |this, cx| {
                let _ = this.finish(&activity);
                match result {
                    Ok(true) => {
                        this.status = "Sent the saved return to Retro Distro for review.".into();
                        this.error = None;
                    }
                    Ok(false) => {
                        this.status = "Sent the saved return to Retro Distro. Choose the app again next time.".into();
                        this.error = None;
                    }
                    Err(error) => {
                        this.error = Some(format!(
                            "{error} The saved return is available for manual review."
                        ));
                    }
                }
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
    }

    /// Navigation does not repeat a completed scan or replace Activity history.
    pub(super) fn show_current_batch_handoff(&mut self, cx: &mut Context<Self>) {
        if self.batch_flow.last_run.is_none() {
            return;
        }
        self.show_batch_handoff = true;
        self.section = Section::Handoff;
        if self.current_batch_handoff().is_none() && !self.busy() {
            self.qualify_batch_handoff(HandoffPurpose::Recheck, cx);
        }
        cx.notify();
    }

    pub(super) fn check_batch_handoff(&mut self, cx: &mut Context<Self>) {
        self.qualify_batch_handoff(HandoffPurpose::Recheck, cx);
    }

    pub(super) fn choose_collection_return(&mut self, cx: &mut Context<Self>) {
        if self.busy()
            || self
                .current_batch_handoff()
                .and_then(BatchHandoffReview::ready_folder)
                .is_none()
        {
            return;
        }
        self.picker_open = true;
        let choice = crate::picker::open(cx, crate::picker::OpenKind::Document, None);
        self._picker_task = Some(cx.spawn(async move |this, cx| {
            let request = choice.await;
            let _ = this.update(cx, |this, cx| {
                this.picker_open = false;
                match request {
                    Ok(Some(request)) => this.choose_return_destination(request, cx),
                    Ok(None) => {}
                    Err(error) => this.set_workflow_error(error.to_string()),
                }
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn choose_return_destination(&mut self, request: PathBuf, cx: &mut Context<Self>) {
        self.picker_open = true;
        let choice = crate::picker::open(cx, crate::picker::OpenKind::Workspace, request.parent());
        self._picker_task = Some(cx.spawn(async move |this, cx| {
            let destination = choice.await;
            let _ = this.update(cx, |this, cx| {
                this.picker_open = false;
                match destination {
                    Ok(Some(destination)) => this.save_collection_return(request, destination, cx),
                    Ok(None) => {}
                    Err(error) => this.set_workflow_error(error.to_string()),
                }
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
    }

    fn save_collection_return(
        &mut self,
        request: PathBuf,
        destination: PathBuf,
        cx: &mut Context<Self>,
    ) {
        if self.busy() {
            return;
        }
        let Some(current) = &self.batch_flow.last_run else {
            return;
        };
        let key = HandoffKey {
            workspace: current.folder.clone(),
            fingerprint: current.fingerprint.clone(),
        };
        let review = BatchHandoffReview::checking(key.clone());
        let check = Arc::clone(&review.check);
        self.batch_handoff = Some(review);
        let output = self.begin(Work::VerifyBatchHandoff(Arc::clone(&check)), cx);
        self.error = None;
        let worker_check = Arc::clone(&check);
        let job = cx.background_spawn(async move {
            let run = super::batch_recovery::open_activity_run(&key.workspace, &key.fingerprint)?;
            run.save_collection_return(
                &key.workspace,
                &request,
                &destination,
                &worker_check.stopped,
                |progress| worker_check.observe(progress),
            )
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if !matches!(this.finish(&output), Some(Work::VerifyBatchHandoff(_))) {
                    return;
                }
                let Some(review) = &mut this.batch_handoff else {
                    return;
                };
                match result {
                    Ok(saved) => {
                        this.saved_collection_return = Some(SavedCollectionReturn {
                            key: review.key.clone(),
                            manifest: saved.manifest.clone(),
                            verified: saved.qualification.folder.clone(),
                        });
                        review.state = BatchHandoffStatus::Checked(saved.qualification);
                        this.status = format!(
                            "Saved {} to {}",
                            super::batch::count_label(
                                saved.components,
                                "verified component",
                                "verified components",
                            ),
                            saved.manifest.display()
                        );
                    }
                    Err(error) => {
                        let stopped = error.kind() == std::io::ErrorKind::Interrupted;
                        review.finish(&check, Err(error));
                        this.status = if stopped {
                            "Collection return stopped. Save again to recheck the files."
                        } else {
                            "Could not save the collection return. View Handoff for details."
                        }
                        .into();
                    }
                }
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
    }

    pub(super) fn use_batch_handoff(&mut self, action: HandoffAction, cx: &mut Context<Self>) {
        if self
            .current_batch_handoff()
            .and_then(BatchHandoffReview::ready_folder)
            .is_none()
        {
            return;
        }
        // Files can change after the displayed check. Repeat current-file
        // qualification before supplying a folder to the clipboard or OS.
        self.qualify_batch_handoff(HandoffPurpose::Folder(action), cx);
    }

    fn qualify_batch_handoff(&mut self, purpose: HandoffPurpose, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let Some(current) = &self.batch_flow.last_run else {
            return;
        };
        let key = HandoffKey {
            workspace: current.folder.clone(),
            fingerprint: current.fingerprint.clone(),
        };
        let review = BatchHandoffReview::checking(key.clone());
        let check = Arc::clone(&review.check);
        self.batch_handoff = Some(review);
        self.show_batch_handoff = true;
        let output = self.begin(Work::VerifyBatchHandoff(Arc::clone(&check)), cx);
        self.sync_catalog_browser(cx);
        let worker_check = Arc::clone(&check);
        let job = cx.background_spawn(async move {
            super::batch_flow::check_stopped(&worker_check.stopped)?;
            let run = super::batch_recovery::open_activity_run(&key.workspace, &key.fingerprint)?;
            run.verified_handoff_with_progress(&key.workspace, &worker_check.stopped, |progress| {
                worker_check.observe(progress)
            })
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if !matches!(this.finish(&output), Some(Work::VerifyBatchHandoff(_))) {
                    return;
                }
                this.sync_catalog_browser(cx);
                let Some(current) = &this.batch_flow.last_run else {
                    return;
                };
                let Some(review) = &mut this.batch_handoff else {
                    return;
                };
                if !review.matches(&current.folder, &current.fingerprint)
                    || !review.finish(&check, result)
                {
                    return;
                }
                let action = match purpose {
                    HandoffPurpose::Folder(action) => {
                        review.ready_folder().map(|folder| (action, folder))
                    }
                    _ => None,
                };
                let (tone, message) = match (action, &review.state) {
                    (Some((HandoffAction::Copy, folder)), _) => match folder.to_str() {
                        Some(path) => {
                            cx.write_to_clipboard(ClipboardItem::new_string(path.to_owned()));
                            (Tone::Success, "Verified folder path copied".into())
                        }
                        None => (
                            Tone::Error,
                            "Cannot copy the exact path. Use Open folder instead.".into(),
                        ),
                    },
                    (Some((HandoffAction::Open, folder)), _) => {
                        cx.open_with_system(folder);
                        (
                            Tone::Success,
                            "Verified folder sent to the system file manager".into(),
                        )
                    }
                    (None, BatchHandoffStatus::Checked(result)) => {
                        checked_status(Some(current), result)
                    }
                    (None, BatchHandoffStatus::Failed(_)) => (
                        Tone::Error,
                        "Handoff check failed. Resolve the folder error and recheck.".into(),
                    ),
                    (None, BatchHandoffStatus::Stopped) => (
                        Tone::Stopped,
                        "Handoff check stopped. Saved outcomes are unchanged. Recheck to retry."
                            .into(),
                    ),
                    (None, BatchHandoffStatus::Checking) => return,
                };
                if matches!(purpose, HandoffPurpose::AfterTransfer) {
                    this.automatic_handoff_notice(tone, message);
                } else {
                    this.show_section_notice(Section::Handoff, tone, message);
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn current_handoff(&self, cx: &App) -> Option<&HandoffReview> {
        let review = self.handoff.as_ref()?;
        let workspace = input_path(&self.workspace, cx)?;
        (review.workspace == workspace).then_some(review)
    }

    fn check_handoff(&mut self, cx: &mut Context<Self>) {
        if self.busy()
            || self.catalogs_overview_visible()
            || !self.session.as_ref().is_some_and(supports_handoff)
        {
            return;
        }
        let Some(workspace) = input_path(&self.workspace, cx) else {
            return;
        };
        let Some(session) = self.session.take() else {
            return;
        };
        self.show_batch_handoff = false;
        let output = self.begin(Work::VerifyHandoff, cx);
        let job = cx.background_spawn(async move {
            let result = session
                .verified_handoff(&workspace)
                .map(|result| HandoffReview {
                    workspace,
                    result,
                    page: 0,
                });
            (session, result)
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let (session, result) = job.await;
            let _ = this.update(cx, |this, cx| {
                this.session = Some(session);
                let _ = this.finish(&output);
                match result {
                    Ok(review)
                        if input_path(&this.workspace, cx).as_ref() == Some(&review.workspace) =>
                    {
                        this.handoff = Some(review);
                        this.status = "Verified folder ready for Retro Distro review".into();
                    }
                    Ok(_) => {}
                    Err(error) => this.error = Some(error.to_string()),
                }
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
    }

    fn copy_handoff_folder(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self
            .current_handoff(cx)
            .and_then(|review| review.result.folder.to_str())
        else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(folder.to_owned()));
        self.error = None;
        self.status = "Verified folder path copied".into();
        cx.notify();
    }

    pub(super) fn render_handoff(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.batch_handoff_visible() {
            return self.render_batch_handoff(cx).into_any_element();
        }
        let has_workspace = input_path(&self.workspace, cx).is_some();
        let has_dat_plan = self.session.as_ref().is_some_and(supports_handoff);
        let recheck_hint = if self.busy() {
            Some("Wait for the current operation to finish.")
        } else if self.catalogs_overview_visible() {
            Some("Select a catalog in Plan to recheck its verified files.")
        } else if !has_workspace {
            Some("Enter a workspace folder to recheck it.")
        } else if !has_dat_plan {
            Some("Open the approved workspace or load its original DAT plan first.")
        } else {
            None
        };
        v_flex()
            .size_full()
            .min_h_0()
            .p_4()
            .gap_3()
            .child(div().text_xl().font_bold().child("Retro Distro handoff"))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().text_sm().child("Workspace"))
                    .child(
                        div().min_w_0().flex_1().child(
                            Input::new(&self.workspace).font_family(cx.theme().mono_font_family.clone())
                                .aria_label("Download workspace folder")
                                .disabled(self.busy() || self.catalogs_overview_visible()),
                        ),
                    )
                    .child(
                        Button::new("verify-handoff-folder")
                            .primary()
                            .label("Recheck verified folder")
                            .disabled(recheck_hint.is_some())
                            .on_click(cx.listener(|this, _, _, cx| this.check_handoff(cx))),
                    )
                    .child(
                        Button::new("open-handoff-workspace")
                            .label("Open workspace")
                            .disabled(self.busy() || self.catalogs_overview_visible() || input_path(&self.workspace, cx).is_none())
                            .on_click(cx.listener(|this, _, _, cx| this.open_approved_workspace(cx))),
                    ),
            )
            .when_some(recheck_hint, |view, hint| {
                view.child(div().text_sm().text_color(cx.theme().muted_foreground).child(hint))
            })
            .map(|view| {
                if let Some(review) = self.current_handoff(cx) {
                    view.child(self.render_handoff_report(review, cx))
                } else {
                    view.child(
                        v_flex().gap_2().p_4().rounded(cx.theme().radius).bg(cx.theme().muted)
                            .child(div().font_semibold().child("No verified folder to hand off yet"))
                            .child(div().text_sm().child("Start a reviewed download from Plan, or reopen a workspace to recheck its verified files."))
                            .child(h_flex().child(Button::new("handoff-go-to-plan")
                                .label("Go to Plan")
                                .primary()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.section = Section::Plan;
                                    cx.notify();
                                })))),
                    )
                }
            })
            .into_any_element()
    }

    fn render_handoff_report(
        &self,
        review: &HandoffReview,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let result = &review.result;
        let catalog = result.catalog_name.as_deref().unwrap_or("Originating DAT");
        let can_copy_folder = result.folder.to_str().is_some();
        let total = result.verified_rows + result.remaining_rows;
        let start = review.page * HANDOFF_PAGE_SIZE;
        let end = (start + HANDOFF_PAGE_SIZE).min(total);
        let rows = self
            .session
            .as_ref()
            .into_iter()
            .flat_map(Session::review_rows)
            .filter(|row| row.index.is_some())
            .skip(start)
            .take(HANDOFF_PAGE_SIZE);
        v_flex()
            .flex_1()
            .min_h_0()
            .gap_2()
            .text_sm()
            .child(
                h_flex()
                    .gap_2()
                    .p_3()
                    .rounded(cx.theme().radius)
                    .bg(cx.theme().muted)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_bold().child("Verified folder"))
                            .child(div().truncate().child(result.folder.display().to_string()))
                            .child(
                                div()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(Text::new(
                                        "handoff-verification-summary".into(),
                                        format!(
                                            "{} verified · {} remaining at last check",
                                            result.verified_rows, result.remaining_rows
                                        )
                                        .into(),
                                    )),
                            ),
                    )
                    .child(
                        Button::new("copy-verified-folder")
                            .label("Copy folder path")
                            .disabled(!can_copy_folder)
                            .on_click(cx.listener(|this, _, _, cx| this.copy_handoff_folder(cx))),
                    ),
            )
            .child(handoff_steps())
            .child(
                v_flex()
                    .gap_1()
                    .child(div().font_bold().child("Catalog and results"))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().min_w_0().truncate().child(display_text(catalog)))
                            .when_some(result.catalog_version.as_deref(), |line, version| {
                                line.child(div().min_w_0().truncate().child(display_text(version)))
                            }),
                    )
                    .child(
                        div()
                            .truncate()
                            .child(format!("DAT SHA-256 {}", result.catalog_sha256)),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .child(format!("Rows {}–{end} of {total}", start + 1)),
                    )
                    .child(
                        Button::new("handoff-plan-outcomes")
                            .small()
                            .label("View plan outcomes")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.section = Section::Plan;
                                cx.notify();
                            })),
                    )
                    .when(total > HANDOFF_PAGE_SIZE, |line| {
                        line.child(
                            Button::new("handoff-previous-rows")
                                .small()
                                .label("Previous")
                                .disabled(start == 0)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(review) = &mut this.handoff {
                                        review.page = review.page.saturating_sub(1);
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            Button::new("handoff-next-rows")
                                .small()
                                .label("Next")
                                .disabled(end == total)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(review) = &mut this.handoff {
                                        review.page += 1;
                                        cx.notify();
                                    }
                                })),
                        )
                    }),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .children(rows.filter_map(|row| {
                        let number = row.index?.checked_add(1)?;
                        let qualified = result.verified_row_indices.binary_search(&number).is_ok();
                        Some(render_handoff_row(row, number, qualified, cx))
                    }))
                    .overflow_y_scrollbar()
                    .id(("handoff-result-rows", review.page)),
            )
    }
}

fn remember_receiver(preference: &Path, program: &Path) -> std::io::Result<()> {
    use std::io::Write as _;

    let folder = preference
        .parent()
        .ok_or_else(|| std::io::Error::other("No local preferences folder"))?;
    let value = program
        .to_str()
        .ok_or_else(|| std::io::Error::other("The local app path is not readable text"))?;
    std::fs::create_dir_all(folder)?;
    let mut temporary = tempfile::NamedTempFile::new_in(folder)?;
    temporary.write_all(value.as_bytes())?;
    temporary.as_file().sync_all()?;
    temporary.persist(preference).map_err(|error| error.error)?;
    Ok(())
}

fn supports_handoff(session: &Session) -> bool {
    session.can_download() && !session.is_archive_download()
}

fn handoff_steps() -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(div().font_bold().child("In Retro Distro"))
        .child("1. Open the original archive. In Setup, add the verified folder as a source. In Library, choose Scan source, then Queue hashing.")
        .child("2. In Plans, create an Archive Draft using that source. Review the matches and run the reviewed copy. Keep the original source files.")
        .child("3. Refresh Catalogs → Completeness for the original catalog version and review the remaining gaps.")
}

fn render_handoff_row(
    row: ReviewRow<'_>,
    number: usize,
    qualified: bool,
    cx: &App,
) -> impl IntoElement {
    let status = if qualified {
        "Verified"
    } else if row.skipped {
        "Skipped"
    } else {
        "Remaining"
    };
    let set = display_text(row.set);
    let rom = display_text(row.rom);
    v_flex()
        .flex_shrink_0()
        .gap_1()
        .py_2()
        .border_t_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .font_bold()
                .truncate()
                .child(format!("Row {number} · {set} / {rom} · {status}")),
        )
        .when_some(row.size, |view, bytes| {
            view.child(format!("{bytes} expected bytes"))
        })
        .children(
            [
                ("MD5", row.md5),
                ("SHA-1", row.sha1),
                ("SHA-256", row.sha256),
            ]
            .into_iter()
            .filter_map(|(label, hash)| {
                hash.map(|hash| {
                    div()
                        .truncate()
                        .child(format!("{label} {}", display_text(hash)))
                })
            }),
        )
        .when_some(
            row.provider.zip(row.item_id.as_deref()),
            |view, (provider, scope)| {
                view.child(
                    div()
                        .truncate()
                        .child(format!("{provider} · {}", display_text(scope))),
                )
            },
        )
        .when_some(row.file_path, |view, path| {
            view.child(div().line_clamp(2).child(display_text(path)))
        })
        .when_some(row.evidence, |view, evidence| {
            view.child(div().truncate().child(display_text(evidence)))
        })
        .when_some(row.transfer_md5, |view, hash| {
            view.child(
                div()
                    .truncate()
                    .child(format!("Listing MD5 {}", display_text(hash))),
            )
        })
        .when_some(row.source_listing_sha256, |view, hash| {
            view.child(
                div()
                    .truncate()
                    .child(format!("Listing SHA-256 {}", display_text(hash))),
            )
        })
        .when_some(row.review_reason.filter(|_| !qualified), |view, reason| {
            view.child(div().line_clamp(2).child(display_text(reason)))
        })
}
