//! Choose a saved run without replacing the current plan or Storage review.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use gpui_base::StyledExt;
use gpui_kit::component::button::Button;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::*;
use retro_fetcher::application::{DownloadRun, list_download_runs_with_stop};

use crate::review::display_text;

use super::batch::count_label;
use super::presentation::Tone;
use super::{FetcherWindow, Section, Work};

const RUNS_PER_PAGE: usize = 8;

#[derive(Clone, Copy)]
pub(super) enum RunPurpose {
    Open,
    Storage,
}

pub(super) struct RunPicker {
    section: Section,
    folder: PathBuf,
    runs: Vec<DownloadRun>,
    purpose: RunPurpose,
    page: usize,
    scroll: ScrollHandle,
    cancel_focus: FocusHandle,
    focus_pending: bool,
}

pub(super) fn run_title(run: &DownloadRun) -> String {
    if run.catalog_names.is_empty() {
        "Saved download".into()
    } else {
        run.catalog_names.join(" · ")
    }
}

pub(super) fn run_detail(run: &DownloadRun) -> String {
    // This suffix distinguishes otherwise similar reviews. Selection always
    // carries the full opaque run key, never the shortened display value.
    let short_hash: String = run.plan_sha256.chars().take(12).collect();
    format!(
        "{} · Review {short_hash}",
        count_label(run.components, "component", "components")
    )
}

impl FetcherWindow {
    pub(super) fn request_download_runs(
        &mut self,
        folder: PathBuf,
        purpose: RunPurpose,
        cx: &mut Context<Self>,
    ) {
        if self.busy() {
            return;
        }
        let section = self.section;
        let stop = Arc::new(AtomicBool::new(false));
        let output = self.begin(Work::ReadSavedRuns(Arc::clone(&stop)), cx);
        let job = cx.background_spawn(async move {
            let result = list_download_runs_with_stop(&folder, &stop);
            (folder, result)
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let (folder, result) = job.await;
            let _ = this.update(cx, |this, cx| {
                let Some(work) = this.finish(&output) else {
                    return;
                };
                match work.read_result(result) {
                    Ok(mut runs) if runs.len() == 1 => {
                        let run = runs.remove(0);
                        this.use_download_run(folder, run, purpose, cx);
                    }
                    Ok(runs) if !runs.is_empty() => {
                        this.run_picker = Some(RunPicker {
                            section,
                            folder,
                            runs,
                            purpose,
                            page: 0,
                            scroll: ScrollHandle::new(),
                            cancel_focus: cx.focus_handle(),
                            focus_pending: true,
                        });
                    }
                    Ok(_) => this.show_section_notice(
                        section,
                        Tone::Error,
                        "This folder has no saved download runs.",
                    ),
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {
                        this.show_section_notice(
                            section,
                            Tone::Stopped,
                            "Saved run selection stopped",
                        );
                    }
                    Err(error) => this.show_section_notice(section, Tone::Error, error.to_string()),
                }
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
    }

    fn use_download_run(
        &mut self,
        folder: PathBuf,
        run: DownloadRun,
        purpose: RunPurpose,
        cx: &mut Context<Self>,
    ) {
        match purpose {
            RunPurpose::Open => self.open_download_workspace_run(folder, run.run_id, cx),
            RunPurpose::Storage => self.inspect_storage_run(folder, run, cx),
        }
    }

    fn choose_download_run(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(picker) = &self.run_picker else {
            return;
        };
        let Some(run) = picker.runs.get(index).cloned() else {
            return;
        };
        let folder = picker.folder.clone();
        let purpose = picker.purpose;
        self.run_picker = None;
        self.use_download_run(folder, run, purpose, cx);
        self.sync_catalog_browser(cx);
        cx.notify();
    }

    pub(super) fn cancel_run_picker(&mut self, cx: &mut Context<Self>) {
        let Some(picker) = self.run_picker.take() else {
            return;
        };
        self.show_section_notice(
            picker.section,
            Tone::Stopped,
            "Saved run selection cancelled",
        );
        self.sync_catalog_browser(cx);
        cx.notify();
    }

    pub(super) fn focus_run_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(picker) = &mut self.run_picker
            && picker.focus_pending
        {
            picker.cancel_focus.focus(window, cx);
            picker.focus_pending = false;
        }
    }

    pub(super) fn render_run_picker(&self, cx: &Context<Self>) -> Div {
        let Some(picker) = &self.run_picker else {
            return div();
        };
        let first = picker.page * RUNS_PER_PAGE;
        let end = (first + RUNS_PER_PAGE).min(picker.runs.len());
        let action = match picker.purpose {
            RunPurpose::Open => "Open run",
            RunPurpose::Storage => "Inspect run",
        };
        v_flex()
            .size_full()
            .min_h_0()
            .p_4()
            .gap_3()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.cancel_run_picker(cx);
                    cx.stop_propagation();
                    window.prevent_default();
                }
            }))
            .child(
                h_flex()
                    .justify_between()
                    .gap_3()
                    .child(div().text_xl().font_semibold().child("Choose a saved run"))
                    .child(
                        Button::new("saved-run-cancel")
                            .debug_selector(|| "saved-run-cancel".into())
                            .track_focus(&picker.cancel_focus)
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_run_picker(cx))),
                    ),
            )
            .child(
                div().text_sm().child(
                    "Several reviewed runs share this download folder. Choose which run to open or inspect.",
                ),
            )
            .child(
                div()
                    .min_w_0()
                    .text_sm()
                    .whitespace_normal()
                    .child(display_text(&picker.folder.to_string_lossy())),
            )
            .child(
                v_flex()
                    .id("saved-run-list")
                    .flex_1()
                    .min_h_0()
                    .gap_2()
                    .track_scroll(&picker.scroll)
                    .overflow_y_scrollbar()
                    .children(picker.runs[first..end].iter().enumerate().map(|(offset, run)| {
                        let index = first + offset;
                        let title = run_title(run);
                        let detail = run_detail(run);
                        h_flex()
                            .min_w_0()
                            .gap_3()
                            .p_3()
                            .border_1()
                            .border_color(cx.theme().border)
                            .rounded(cx.theme().radius)
                            .bg(cx.theme().popover)
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_1()
                                    .child(div().whitespace_normal().font_semibold().child(display_text(&title)))
                                    .child(div().text_xs().child(detail.clone())),
                            )
                            .child(
                                Button::new(("saved-run-select", index))
                                    .debug_selector(move || format!("saved-run-select-{index}"))
                                    .label(action)
                                    .accessibility_label(format!("{action}: {title}, {detail}"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.choose_download_run(index, cx);
                                    })),
                            )
                    })),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().text_sm().child(format!(
                        "Runs {}–{end} of {}",
                        first + 1,
                        picker.runs.len()
                    )))
                    .child(
                        Button::new("saved-run-previous")
                            .label("Previous")
                            .disabled(picker.page == 0)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(picker) = &mut this.run_picker {
                                    picker.page = picker.page.saturating_sub(1);
                                    picker.scroll.set_offset(Point::default());
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("saved-run-next")
                            .label("Next")
                            .disabled(end == picker.runs.len())
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(picker) = &mut this.run_picker {
                                    picker.page = (picker.page + 1)
                                        .min(picker.runs.len().saturating_sub(1) / RUNS_PER_PAGE);
                                    picker.scroll.set_offset(Point::default());
                                }
                                cx.notify();
                            })),
                    ),
            )
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::RunPurpose;
    use crate::batch_workflow::BatchApproval;
    use crate::window::batch_recovery::open_activity_run;
    use crate::window::sources::preference_tests::{
        click_settings, close_settings_window, offline_settings_window, settings_frame,
    };
    use crate::window::{FetcherWindow, Section};
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use retro_fetcher::application::{
        BatchSession, DownloadRun, Session, SourcePreferences, list_download_runs,
    };
    use retro_fetcher::sources::SourceId;
    use std::fs;
    use std::path::{Path, PathBuf};

    pub(in crate::window) fn shared_runs_fixture(root: &Path) -> (PathBuf, Vec<DownloadRun>) {
        let destination = root.join("shared destination");
        fs::create_dir(&destination).unwrap();
        fs::write(destination.join("unrelated.txt"), b"keep this file").unwrap();
        let mut preferences = SourcePreferences::default();
        preferences.set_enabled(SourceId::BitTorrentMagnet, false);
        preferences.set_enabled(SourceId::InternetArchiveItems, true);
        preferences
            .save(&root.join("preferences.json"), None)
            .unwrap();
        for (name, digest) in [("First", 'a'), ("Second", 'b')] {
            let input = root.join(format!("{name}.json"));
            fs::write(&input, format!(
                r#"{{"schema_version":2,"catalog":{{"sha256":"{}","header":{{"name":"{name}"}}}},"sets":[{{"name":"Fixture","roms":[{{"name":"{name}.bin","size":3,"hashes":{{"md5":"900150983cd24fb0d6963f7d28e17f72"}},"source":{{"internet_archive":{{"item_id":"owned-fixture","file_path":"{name}.bin","file_size":3,"file_md5":"900150983cd24fb0d6963f7d28e17f72"}}}}}}]}}]}}"#,
                digest.to_string().repeat(64)
            )).unwrap();
            let mut draft = BatchSession::new();
            draft
                .add_session(Session::open_plan(&input).unwrap())
                .unwrap();
            let mut approval = BatchApproval::prepare(&draft, &preferences).unwrap();
            approval
                .run_mut()
                .approve_download_destination(&destination, &preferences)
                .unwrap();
        }
        let runs = list_download_runs(&destination).unwrap();
        assert_eq!(runs.len(), 2);
        (destination, runs)
    }

    fn show_picker(view: &Entity<FetcherWindow>, folder: PathBuf, cx: &mut VisualTestContext) {
        view.update(cx, |view, cx| {
            view.request_download_runs(folder, RunPurpose::Open, cx);
        });
        cx.run_until_parked();
        settings_frame(cx);
    }

    #[gpui::test]
    fn cancelling_saved_run_selection_preserves_the_current_draft(cx: &mut TestAppContext) {
        let owned = tempfile::tempdir().unwrap();
        let (destination, _) = shared_runs_fixture(owned.path());
        let (view, ref mut cx) =
            offline_settings_window(&owned.path().join("preferences.json"), cx);
        let draft = owned.path().join("First.json");
        view.update(cx, |view, cx| view.open_saved_plan(draft.clone(), cx));
        cx.run_until_parked();
        let original = view.read_with(cx, |view, _| {
            (
                view.document_path.clone(),
                view.session
                    .as_ref()
                    .unwrap()
                    .saved_plan_sha256()
                    .map(str::to_owned),
            )
        });
        view.update(cx, |view, _| {
            view.workspace_error = Some((None, "Retain the current folder review".into()));
        });
        show_picker(&view, owned.path().to_owned(), cx);
        view.read_with(cx, |view, _| {
            assert!(matches!(
                view.idle_footer(),
                (
                    super::Tone::Error,
                    "This folder has no saved download runs."
                )
            ));
        });
        show_picker(&view, destination.clone(), cx);
        view.read_with(cx, |view, _| {
            assert!(matches!(
                view.idle_footer(),
                (super::Tone::Info, "Choose the saved run to continue")
            ));
            assert_eq!(view.run_picker.as_ref().unwrap().runs.len(), 2);
            assert_eq!(view.document_path, original.0);
        });
        click_settings("saved-run-cancel", cx);
        view.read_with(cx, |view, _| {
            assert!(view.run_picker.is_none());
            assert!(matches!(
                view.idle_footer(),
                (super::Tone::Stopped, "Saved run selection cancelled")
            ));
            assert_eq!(view.document_path, original.0);
            assert_eq!(
                view.session.as_ref().unwrap().saved_plan_sha256(),
                original.1.as_deref()
            );
            assert!(view.batch_flow.last_run.is_none());
            assert_eq!(
                view.workspace_error.as_ref().unwrap().1,
                "Retain the current folder review"
            );
        });
        assert_eq!(
            fs::read(destination.join("unrelated.txt")).unwrap(),
            b"keep this file"
        );
        close_settings_window(&view, cx);
    }

    #[gpui::test]
    fn choosing_a_run_opens_its_identity_and_keeps_the_visible_destination(
        cx: &mut TestAppContext,
    ) {
        let owned = tempfile::tempdir().unwrap();
        let (destination, _) = shared_runs_fixture(owned.path());
        let (view, ref mut cx) =
            offline_settings_window(&owned.path().join("preferences.json"), cx);
        show_picker(&view, owned.path().join("preferences.json"), cx);
        view.read_with(cx, |view, _| {
            assert!(matches!(view.idle_footer().0, super::Tone::Error))
        });
        view.update(cx, |view, cx| {
            view.open_typed_document(crate::window::InputKind::Plan, cx);
            assert!(matches!(
                view.idle_footer(),
                (super::Tone::Error, "Enter a file path or choose Browse.")
            ));
        });
        show_picker(&view, destination.clone(), cx);
        let chosen = view.read_with(cx, |view, _| {
            assert!(matches!(view.idle_footer().0, super::Tone::Info));
            view.run_picker.as_ref().unwrap().runs[1].clone()
        });
        click_settings("saved-run-select-1", cx);
        cx.run_until_parked();
        view.read_with(cx, |view, cx| {
            assert!(view.run_picker.is_none());
            assert_eq!(
                view.batch_flow.last_run.as_ref().unwrap().fingerprint,
                chosen.plan_sha256
            );
            assert_eq!(
                view.batch_flow.last_run.as_ref().unwrap().folder,
                destination
            );
            assert_eq!(
                view.batch_destination.read(cx).value().as_ref(),
                destination.to_str().unwrap()
            );
            assert_eq!(view.document_path.as_ref(), Some(&chosen.plan_path));
            assert!(view.section == Section::Activity);
        });
        close_settings_window(&view, cx);
    }

    #[gpui::test]
    fn opening_saved_runs_does_not_inherit_sharing_from_preferences_or_another_run(
        cx: &mut TestAppContext,
    ) {
        let owned = tempfile::tempdir().unwrap();
        use retro_fetcher::application::{BatchSharingChoice, DownloadReporter};
        use std::sync::atomic::{AtomicBool, Ordering};
        let (destination, runs) = shared_runs_fixture(owned.path());
        let path = owned.path().join("preferences.json");
        let previous = SourcePreferences::open(&path).unwrap();
        let mut preferences = previous.clone();
        preferences.set_enabled(SourceId::BitTorrentMagnet, true);
        preferences.save(&path, Some(&previous)).unwrap();
        let run = open_activity_run(&destination, &runs[1].plan_sha256).unwrap();
        let mut review = run
            .review_desktop_retry(&destination, &preferences, vec![1])
            .unwrap();
        review.set_sharing_choice(BatchSharingChoice::ShareVerified);
        let stopped = AtomicBool::new(false);
        let result = run.retry_desktop_observed(
            &destination,
            &preferences,
            review,
            &stopped,
            DownloadReporter {
                output: &mut std::io::sink(),
                on_torrent_completed: Some(&mut |_| panic!("Stopped before transfer")),
                on_progress: Some(&mut |_| stopped.store(true, Ordering::Relaxed)),
                storage_readers: None,
            },
        );
        assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::Interrupted);
        let (view, ref mut cx) = offline_settings_window(&path, cx);
        view.read_with(cx, |view, _| {
            assert!(view.preferences.is_enabled(SourceId::BitTorrentMagnet));
        });

        show_picker(&view, destination.clone(), cx);
        click_settings("saved-run-select-0", cx);
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert!(view.batch_flow.last_run.is_some());
            assert!(view.batch_flow.download_only);
        });

        view.update(cx, |view, cx| view.set_batch_download_only(false, cx));
        show_picker(&view, destination.clone(), cx);
        click_settings("saved-run-select-1", cx);
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert!(!view.batch_flow.download_only);
        });
        show_picker(&view, destination, cx);
        click_settings("saved-run-select-0", cx);
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert!(view.batch_flow.download_only);
        });
        close_settings_window(&view, cx);
    }

    #[gpui::test]
    #[ignore = "requires FETCHER_INSPECTION_FOLDER with one saved run that has sources left to find"]
    fn returning_to_a_prepared_plan_keeps_the_matching_draft(cx: &mut TestAppContext) {
        use crate::window::continuation::SourcePlanAction;

        let owned = tempfile::tempdir().unwrap();
        let destination = PathBuf::from(
            std::env::var_os("FETCHER_INSPECTION_FOLDER").expect("Missing saved run"),
        );
        let (view, ref mut cx) =
            offline_settings_window(&owned.path().join("preferences.json"), cx);
        show_picker(&view, destination, cx);
        view.update(cx, |view, cx| {
            assert_eq!(view.source_plan_action(), Some(SourcePlanAction::Prepare));
            view.prepare_remaining_sources(cx);
        });
        cx.run_until_parked();
        view.update(cx, |view, cx| {
            assert!(matches!(view.section, Section::Plan));
            assert!(view.batch_flow.continuation_conflict.is_none());
            assert_eq!(view.source_plan_action(), Some(SourcePlanAction::Return));
            let saved = view.batch_flow.last_run.as_mut().unwrap();
            let fingerprint = std::mem::take(&mut saved.fingerprint);
            assert_eq!(view.source_plan_action(), Some(SourcePlanAction::Prepare));
            view.batch_flow.last_run.as_mut().unwrap().fingerprint = fingerprint;
            let folder = std::mem::take(&mut view.batch_flow.last_run.as_mut().unwrap().folder);
            assert_eq!(view.source_plan_action(), Some(SourcePlanAction::Prepare));
            view.batch_flow.last_run.as_mut().unwrap().folder = folder;

            let selection = view.catalog_document.selection();
            let before = view.catalog_document.batch().snapshot().unwrap();
            let remaining = view.catalog_context.remaining_search_count();
            assert!(remaining > 0);
            for section in [Section::Activity, Section::Handoff] {
                view.section = section;
                assert_eq!(view.source_plan_action().unwrap().label(), "Return to Plan");
                view.prepare_remaining_sources(cx);
                assert!(matches!(view.section, Section::Plan));
                assert!(view.work.is_none());
                assert_eq!(view.catalog_document.selection(), selection);
                assert_eq!(view.catalog_context.remaining_search_count(), remaining);
                let after = view.catalog_document.batch().snapshot().unwrap();
                assert_eq!(after.fingerprint(), before.fingerprint());
            }
        });
        close_settings_window(&view, cx);
    }

    #[gpui::test]
    #[ignore = "requires FETCHER_INSPECTION_FOLDER with one partially verified saved run"]
    fn automatic_handoff_matches_the_explicit_check(cx: &mut TestAppContext) {
        let owned = tempfile::tempdir().unwrap();
        let destination = PathBuf::from(
            std::env::var_os("FETCHER_INSPECTION_FOLDER").expect("Missing saved run"),
        );
        let (view, ref mut cx) =
            offline_settings_window(&owned.path().join("preferences.json"), cx);
        show_picker(&view, destination, cx);
        view.read_with(cx, |view, _| assert!(view.batch_flow.last_run.is_some()));
        view.update(cx, |view, cx| view.show_current_batch_handoff(cx));
        cx.run_until_parked();

        // Both automatic paths must agree with the explicit check for the same run.
        let stopped = std::sync::atomic::AtomicBool::new(false);
        let expected = view.update(cx, |view, cx| {
            let (tone, message) = view.idle_footer();
            assert!(matches!(tone, super::Tone::Warning), "{message}");
            let message = message.to_owned();
            view.show_section_notice(Section::Sources, super::Tone::Success, "Preferences saved");
            let completed = view.batch_handoff.take().unwrap();
            view.complete_batch_handoff(Some(completed), &stopped, cx);
            assert!(view.work.is_none());
            assert!(
                matches!(view.idle_footer(), (super::Tone::Warning, current) if current == message)
            );
            view.complete_batch_handoff(None, &stopped, cx);
            message
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert!(
                matches!(view.idle_footer(), (super::Tone::Warning, current) if current == expected)
            );
        });

        close_settings_window(&view, cx);
    }

    #[gpui::test]
    fn restored_activity_does_not_claim_a_full_folder_or_handoff_check(cx: &mut TestAppContext) {
        let owned = tempfile::tempdir().unwrap();
        let (destination, _) = shared_runs_fixture(owned.path());
        // Conflicting bytes at an approved output are retained, not read as
        // verified content or silently replaced just to open recorded history.
        for name in ["First.bin", "Second.bin"] {
            fs::write(destination.join(name), b"bad").unwrap();
        }
        let (view, ref mut cx) =
            offline_settings_window(&owned.path().join("preferences.json"), cx);
        show_picker(&view, destination.clone(), cx);
        click_settings("saved-run-select-0", cx);
        cx.run_until_parked();
        view.read_with(cx, |view, cx| {
            assert!(view.section == Section::Activity);
            assert!(view.work.is_none());
            assert!(view.batch_flow.last_run.as_ref().unwrap().status.is_ok());
            assert!(view.batch_flow.review_error.is_none());
            assert!(view.batch_flow.destination_check.is_none());
            assert!(view.current_batch_handoff().is_none());
            assert!(view.batch_start_reason(cx).is_none());
        });

        // The explicit full folder check still detects the bad content.
        view.update(cx, |view, cx| view.check_batch_destination(cx));
        cx.run_until_parked();
        view.read_with(cx, |view, cx| {
            assert!(
                view.batch_flow
                    .destination_check
                    .as_ref()
                    .unwrap()
                    .error
                    .is_some()
            );
            assert!(view.batch_start_reason(cx).is_some());
            assert!(view.current_batch_handoff().is_none());
        });
        // An unavailable workspace must not be reported as ordinary context.
        let unavailable = owned.path().join("temporarily-unavailable");
        fs::rename(&destination, &unavailable).unwrap();
        view.update(cx, |view, cx| view.show_current_batch_handoff(cx));
        cx.run_until_parked();
        fs::rename(&unavailable, &destination).unwrap();
        view.read_with(cx, |view, _| {
            assert!(matches!(view.idle_footer(), (super::Tone::Error, message)
                if message.contains("Handoff") && message.contains("recheck")));
            assert!(
                view.current_batch_handoff()
                    .unwrap()
                    .ready_folder()
                    .is_none()
            );
            assert!(view.batch_flow.last_run.as_ref().unwrap().status.is_ok());
        });

        // Handoff remains a separate, user-requested current-byte check.
        view.update(cx, |view, cx| view.check_batch_handoff(cx));
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert!(view.current_batch_handoff().is_some());
            assert!(view.work.is_none());
        });

        // A Sources error belongs to that section. Keep the automatic check for Handoff.
        let error = fs::metadata(unavailable).unwrap_err().to_string();
        view.update(cx, |view, cx| {
            view.section = Section::Sources;
            view.preference_io_error = Some(error.clone());
            view.complete_batch_handoff(None, &std::sync::atomic::AtomicBool::new(false), cx);
        });
        cx.run_until_parked();
        view.update(cx, |view, _| {
            assert!(
                matches!(view.idle_footer(), (super::Tone::Error, message) if message == error)
            );
            view.section = Section::Handoff;
            assert!(matches!(view.idle_footer(), (super::Tone::Error, message)
                if message.contains("Handoff") && message.contains("recheck")));
            view.preference_io_error = None;
        });

        // A later error supersedes the check result and survives automatic qualification.
        view.update(cx, |view, cx| {
            view.set_workflow_error(error.clone());
            assert!(
                matches!(view.idle_footer(), (super::Tone::Error, message) if message == error)
            );
            view.complete_batch_handoff(None, &std::sync::atomic::AtomicBool::new(false), cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert!(view.work.is_none());
            assert!(
                matches!(view.idle_footer(), (super::Tone::Error, message) if message == error)
            );
        });
        for name in ["First.bin", "Second.bin"] {
            assert_eq!(fs::read(destination.join(name)).unwrap(), b"bad");
        }
        close_settings_window(&view, cx);
    }

    #[test]
    fn activity_reopens_the_exact_run_in_a_shared_destination() {
        let owned = tempfile::tempdir().unwrap();
        let (destination, runs) = shared_runs_fixture(owned.path());
        for saved in &runs {
            let run = open_activity_run(&destination, &saved.plan_sha256).unwrap();
            assert_eq!(run.saved_plan_sha256(), Some(saved.plan_sha256.as_str()));
        }
        let error = open_activity_run(&destination, &"f".repeat(64))
            .err()
            .unwrap();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        assert_eq!(list_download_runs(&destination).unwrap(), runs);
    }

    #[gpui::test]
    fn stopping_a_folder_check_preserves_the_selected_run_and_blocks_start(
        cx: &mut TestAppContext,
    ) {
        let owned = tempfile::tempdir().unwrap();
        let (destination, _) = shared_runs_fixture(owned.path());
        let (view, ref mut cx) =
            offline_settings_window(&owned.path().join("preferences.json"), cx);
        show_picker(&view, destination.clone(), cx);
        click_settings("saved-run-select-0", cx);
        cx.run_until_parked();
        let original = view.read_with(cx, |view, _| {
            (
                view.document_path.clone(),
                view.batch_flow
                    .last_run
                    .as_ref()
                    .unwrap()
                    .fingerprint
                    .clone(),
            )
        });
        view.update(cx, |view, cx| {
            view.check_batch_destination(cx);
            assert!(
                view.work
                    .as_ref()
                    .and_then(super::super::Work::stop_flag)
                    .is_some()
            );
            view.section = Section::Sources;
            view.request_stop(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, cx| {
            assert!(view.work.is_none());
            assert_eq!(view.document_path, original.0);
            assert_eq!(
                view.batch_flow.last_run.as_ref().unwrap().fingerprint,
                original.1
            );
            assert!(view.batch_flow.approval.is_some());
            assert!(
                view.batch_flow
                    .destination_check
                    .as_ref()
                    .unwrap()
                    .error
                    .is_some()
            );
            assert!(view.batch_start_reason(cx).is_some());
        });
        assert_eq!(
            fs::read(destination.join("unrelated.txt")).unwrap(),
            b"keep this file"
        );
        close_settings_window(&view, cx);
    }

    #[test]
    fn activity_does_not_guess_between_duplicate_saved_reviews() {
        let owned = tempfile::tempdir().unwrap();
        let (destination, runs) = shared_runs_fixture(owned.path());
        // A retained legacy run can have the same definition as a namespaced
        // run. Their results still belong to different recovery workspaces.
        fs::copy(
            &runs[0].plan_path,
            destination.join(".retro-fetcher/reviewed-plan.json"),
        )
        .unwrap();
        let error = open_activity_run(&destination, &runs[0].plan_sha256)
            .err()
            .unwrap();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        assert!(error.to_string().contains("duplicate recovery histories"));
    }

    #[test]
    fn stop_after_worker_success_discards_every_new_read_only_completion() {
        use crate::window::Work;
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        for kind in [
            Work::ReadSavedRuns,
            Work::OpenWorkspace,
            Work::PrepareBatch,
            Work::CheckBatchDestination,
        ] {
            let stopped = Arc::new(AtomicBool::new(false));
            let work = kind(Arc::clone(&stopped));
            let completed_before_stop = Ok("successfully read candidate");
            // The worker has already returned success, but the UI has not
            // accepted it. Stop must win at that last delivery boundary.
            stopped.store(true, Ordering::Relaxed);
            let result = work.read_result(completed_before_stop);
            assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::Interrupted);
        }
        let work = Work::OpenWorkspace(Arc::new(AtomicBool::new(false)));
        assert_eq!(
            work.read_result(Ok("selected run")).unwrap(),
            "selected run"
        );
    }
}
