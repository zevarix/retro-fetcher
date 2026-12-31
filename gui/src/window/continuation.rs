//! Continue source discovery without changing an already approved download.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_base::StyledExt;
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use retro_fetcher::application::{
    BatchSelection, CatalogId, DiscoveryCache, DiscoveryControl, Session,
};

use crate::activity::ActivityWriter;
use crate::catalog_document::CatalogDocument;
use crate::review::display_text;

use super::batch::count_label;
use super::batch_flow::BatchOperation;
use super::batch_recovery::open_activity_run;
use super::catalog_picker::CatalogContext;
use super::plan_flow::PlanStage;
use super::plan_overview::{self, plan_card};
use super::presentation::grouped;
use super::{FetcherWindow, Section, Work};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SourcePlanAction {
    Prepare,
    Return,
}

impl SourcePlanAction {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Prepare => "Prepare remaining sources…",
            Self::Return => "Return to Plan",
        }
    }

    pub(super) fn guidance(self) -> &'static str {
        match self {
            Self::Prepare => {
                "Create a draft for components without a selected source. The saved run stays intact."
            }
            Self::Return => "Continue the draft for this run. Your source selections are kept.",
        }
    }
}

pub(super) struct SourceContinuation {
    origin: String,
    folder: PathBuf,
    fingerprint: String,
}

pub(super) struct ContinuationConflict {
    reason: String,
    folder: PathBuf,
    fingerprint: String,
}

/// Only source-less rows eligible for discovery count toward a new search.
/// Selected files that failed or stopped stay with the original run.
pub(super) fn source_gap_summary(without_source: usize, searchable: usize) -> String {
    match without_source.checked_sub(searchable) {
        Some(0) => format!("{} to search", grouped(searchable)),
        Some(review) => format!(
            "{} to search · {}",
            grouped(searchable),
            count_label(review, "needs review", "need review")
        ),
        None => format!("{} without a usable source", grouped(without_source)),
    }
}

impl SourceContinuation {
    pub(super) fn origin_summary(&self) -> &str {
        &self.origin
    }

    fn matches(&self, folder: &std::path::Path, fingerprint: &str) -> bool {
        self.folder == folder && self.fingerprint == fingerprint
    }
}

impl FetcherWindow {
    pub(super) fn find_remaining_sources(
        &mut self,
        catalog: Option<CatalogId>,
        cx: &mut Context<Self>,
    ) {
        if self.busy() || !self.preferences_ready() {
            return;
        }
        if !self.preferences.has_configured_discovery() {
            self.open_source_settings(cx);
            self.error = Some("Enable a source and choose where to search.".into());
            return;
        }
        if self.catalog_document.batch().catalogs().is_empty() {
            self.search(cx);
            return;
        }
        let show_previous_activity = self.show_batch_activity;
        self.section = Section::Plan;
        self.plan_stage = PlanStage::Review;
        let stop = Arc::new(AtomicBool::new(false));
        let output = self.begin(Work::FindRemainingSources(Arc::clone(&stop)), cx);
        let mut document = std::mem::take(&mut self.catalog_document);
        let mut active = self.session.take();
        let approval = self.batch_flow.approval.take();
        let preferences = self.preferences.clone();
        let check_torrents = self.find_checks_torrents();
        let mut writer = output.clone();
        let job = cx.background_spawn(async move {
            let start = std::time::Instant::now();
            let mut summary = Vec::new();
            let mut cache = DiscoveryCache::default();
            let result = discover_remaining(
                &mut document,
                &mut active,
                catalog,
                &stop,
                &mut writer,
                |session, writer| {
                    let progress = writer.clone();
                    let control = DiscoveryControl {
                        stopped: &stop,
                        on_progress: &mut |event| progress.report_discovery(event),
                    };
                    let result = if check_torrents {
                        session.find_remaining_with_cache(&preferences, writer, control, &mut cache)
                    } else {
                        session.search_remaining_with_cache(
                            &preferences,
                            writer,
                            control,
                            &mut cache,
                        )
                    };
                    let observations = cache.take_observations();
                    if !observations.is_empty() {
                        let name = session.catalog_header().0.unwrap_or("Untitled catalog");
                        summary.push(format!("Catalog: {}", display_text(name)));
                        summary.extend(observations);
                    }
                    result
                },
            );
            let context = CatalogContext::from_document(&document, &preferences);
            let approval = approval.map(|approval| {
                let check = approval.run().check_draft(document.batch(), &preferences);
                (approval, check)
            });
            if !summary.is_empty() {
                summary.insert(
                    0,
                    format!("Discovery elapsed: {} ms", start.elapsed().as_millis()),
                );
            }
            (document, active, context, approval, result, summary)
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let (document, active, context, approval, result, summary) = job.await;
            let _ = this.update(cx, |this, cx| {
                if this.finish(&output).is_none() {
                    return;
                }
                // Keep totals visible at the top of Catalog activity even for large DATs.
                this.activity.splice(0..0, summary);
                this.catalog_document = document;
                this.session = active;
                this.catalog_context = context;
                if let Some((approval, check)) = approval {
                    this.restore_batch_approval(Some(approval), check);
                }
                this.show_batch_activity = show_previous_activity;
                this.estimate = this.session.as_ref().map(Session::estimate);
                this.update_sharing_review();
                this.update_review_rows(cx);
                let coverage = format!(
                    "{} ready · {}",
                    this.catalog_context.ready_sources(),
                    this.catalog_context.remaining_catalogs_status(),
                );
                match result {
                    Ok(count) => {
                        this.status = format!(
                            "Searched {} · {coverage}",
                            count_label(count, "catalog", "catalogs")
                        )
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                        this.status = format!("Discovery stopped; checked work kept · {coverage}");
                    }
                    Err(error) => {
                        this.status = format!("Discovery needs attention · {coverage}");
                        this.error = Some(error.to_string());
                    }
                }
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
    }

    pub(super) fn remaining_search_progress(&self, cx: &App) -> Option<AnyElement> {
        let Some(Work::FindRemainingSources(stop)) = &self.work else {
            return None;
        };
        Some(
            v_flex()
                .px_4()
                .pb_2()
                .gap_1()
                .flex_shrink_0()
                .child(
                    div().text_sm().font_semibold().child(
                        self.discovery_catalog
                            .as_deref()
                            .map(display_text)
                            .unwrap_or_else(|| "Preparing remaining catalog searches".into()),
                    ),
                )
                .child(plan_overview::render_discovery(
                    self.discovery_progress,
                    stop.load(Ordering::Relaxed),
                    cx,
                ))
                .into_any_element(),
        )
    }

    pub(super) fn source_plan_action(&self) -> Option<SourcePlanAction> {
        let run = self.batch_flow.last_run.as_ref()?;
        if self.batch_flow.is_downloading() || run.review.remaining_sources == 0 {
            return None;
        }
        let current = self
            .batch_flow
            .continuation
            .as_ref()
            .is_some_and(|draft| draft.matches(&run.folder, &run.fingerprint));
        Some(if current {
            SourcePlanAction::Return
        } else {
            SourcePlanAction::Prepare
        })
    }

    pub(super) fn prepare_remaining_sources(&mut self, cx: &mut Context<Self>) {
        self.prepare_remaining_sources_with_replacement(false, cx);
    }

    fn prepare_remaining_sources_with_replacement(
        &mut self,
        replace_current: bool,
        cx: &mut Context<Self>,
    ) {
        if self.busy() {
            return;
        }
        let Some(action) = self.source_plan_action() else {
            return;
        };
        let Some(last) = &self.batch_flow.last_run else {
            return;
        };
        let folder = last.folder.clone();
        let fingerprint = last.fingerprint.clone();
        if replace_current
            && !self
                .batch_flow
                .continuation_conflict
                .as_ref()
                .is_some_and(|conflict| {
                    conflict.folder == folder && conflict.fingerprint == fingerprint
                })
        {
            self.batch_flow.continuation_conflict = None;
            self.error = Some("The earlier run changed. Prepare its remaining files again.".into());
            cx.notify();
            return;
        }
        if action == SourcePlanAction::Return {
            self.section = Section::Plan;
            self.plan_stage = PlanStage::Review;
            self.status =
                "Continue the plan for remaining files. Its current selections are kept.".into();
            cx.notify();
            return;
        }
        let without_source = last.review.estimate.unresolved;
        let origin = format!(
            "Earlier run · {} without a usable source · {}",
            grouped(without_source),
            source_gap_summary(without_source, last.review.remaining_sources)
        );
        let operation = match self
            .batch_flow
            .begin_operation(BatchOperation::PrepareRemainingSources)
        {
            Ok(operation) => operation,
            Err(error) => {
                self.error = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        self.batch_flow.continuation_conflict = None;
        let output = self.begin(Work::PrepareRemainingSources, cx);
        let mut document = std::mem::take(&mut self.catalog_document);
        let mut active = self.session.take();
        let preferences = self.preferences.clone();
        let origin_folder = folder.clone();
        let origin_fingerprint = fingerprint.clone();
        let job = cx.background_spawn(async move {
            let prepared = (|| {
                document.sync_active(&mut active)?;
                let run = open_activity_run(&origin_folder, &origin_fingerprint)?;
                let draft = if replace_current {
                    run.remaining_sources_draft()?
                } else {
                    match run.remaining_sources_draft_from(document.batch()) {
                        Ok(draft) => draft,
                        Err(error) => return Ok(Preparation::DifferentDraft(error.to_string())),
                    }
                };
                let (document, active) = CatalogDocument::from_batch(draft)?;
                let context = CatalogContext::from_document(&document, &preferences);
                Ok::<_, io::Error>(Preparation::Ready(Box::new(PreparedSources {
                    document,
                    active,
                    context,
                })))
            })();
            (document, active, prepared)
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let (document, active, prepared) = job.await;
            let _ = this.update(cx, |this, cx| {
                if !this.batch_flow.is_current(operation)
                    || !this.batch_flow.last_run.as_ref().is_some_and(|last| {
                        last.folder == folder && last.fingerprint == fingerprint
                    })
                    || this.finish(&output).is_none()
                {
                    return;
                }
                this.batch_flow.finish_operation(operation);
                this.catalog_document = document;
                this.session = active;
                match prepared {
                    Ok(Preparation::Ready(prepared)) => {
                        let PreparedSources { document, active, context } = *prepared;
                        let components = context.remaining_search_count();
                        this.catalog_document = document;
                        this.session = active;
                        this.catalog_context = context;
                        this.catalog_views.clear();
                        this.clear_catalog_view(cx);
                        this.legacy_workspace = false;
                        this.batch_flow.clear_prepared_download();
                        this.batch_flow.continuation = Some(SourceContinuation {
                            origin, folder, fingerprint,
                        });
                        this.batch_sharing_page = None;
                        let window = this.window;
                        let _ = window.update(cx, |_, window, cx| {
                            this.batch_destination.update(cx, |input, cx| input.set_value("", window, cx));
                        });
                        this.show_batch_activity = true;
                        this.show_batch_handoff = true;
                        this.section = Section::Plan;
                        this.plan_stage = PlanStage::Review;
                        this.refresh_page(cx);
                        this.status = format!("Plan prepared · {} to search. Review sources before choosing a download folder.", grouped(components));
                    }
                    Ok(Preparation::DifferentDraft(reason)) => {
                        this.batch_flow.continuation_conflict = Some(ContinuationConflict {
                            reason, folder, fingerprint,
                        });
                        this.show_batch_activity = true;
                        this.section = Section::Activity;
                        this.status = "The current Plan has other changes. Choose whether to keep it or start a new remaining-source plan.".into();
                    }
                    Err(error) => {
                        this.error = Some(error.to_string());
                        this.status = "Could not prepare the plan for remaining files".into();
                    }
                }
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
    }

    pub(super) fn render_continuation_notice(&self, cx: &App) -> Option<Div> {
        let continuation = self.batch_flow.continuation.as_ref()?;
        Some(v_flex().p_3().gap_1().border_1().border_color(cx.theme().border)
            .rounded(cx.theme().radius).bg(plan_card(cx))
            .child(div().text_sm().font_semibold().child(continuation.origin_summary().to_owned()))
            .child(div().text_xs().child("This plan skips earlier selections. In Activity, choose Resume for stopped transfers or Retry failed to review failures. Review flagged files separately."))
            .child(div().text_xs().child("Review the new source choices and choose a download folder. You can reuse the earlier folder when output paths do not conflict. The earlier approval, results and output are preserved.")))
    }

    pub(super) fn render_continuation_conflict(&self, cx: &mut Context<Self>) -> Option<Div> {
        let conflict = self.batch_flow.continuation_conflict.as_ref()?;
        Some(v_flex().p_3().gap_2().border_1().border_color(cx.theme().border)
            .rounded(cx.theme().radius).bg(plan_card(cx))
            .child(div().text_sm().font_semibold().child("Keep the current Plan?"))
            .child(div().text_xs().child("The current draft has changes that do not belong to this run. Starting a new remaining-source plan replaces that draft; the earlier download stays intact. Export the draft first if you want to keep it."))
            .child(div().text_xs().text_color(cx.theme().muted_foreground).child(display_text(&conflict.reason)))
            .child(h_flex().gap_2().flex_wrap()
                .child(Button::new("keep-current-source-plan").small().label("Keep current Plan")
                    .disabled(self.busy()).on_click(cx.listener(|this, _, _, cx| {
                        this.batch_flow.continuation_conflict = None;
                        this.section = Section::Plan;
                        this.plan_stage = PlanStage::Review;
                        cx.notify();
                    })))
                .child(Button::new("replace-with-remaining-source-plan").small().label("Start new remaining-source plan")
                    .disabled(self.busy()).on_click(cx.listener(|this, _, _, cx| {
                        this.prepare_remaining_sources_with_replacement(true, cx);
                    })))))
    }
}

enum Preparation {
    Ready(Box<PreparedSources>),
    DifferentDraft(String),
}

struct PreparedSources {
    document: CatalogDocument,
    active: Option<Session>,
    context: CatalogContext,
}

/// One ordinary worker walks the unfinished catalogs. Return every completed
/// edit through CatalogDocument and restore the inspected catalog even on Stop.
fn discover_remaining(
    document: &mut CatalogDocument,
    active: &mut Option<Session>,
    target: Option<CatalogId>,
    stop: &AtomicBool,
    writer: &mut ActivityWriter,
    mut search: impl FnMut(&mut Session, &mut ActivityWriter) -> io::Result<()>,
) -> io::Result<usize> {
    document.sync_active(active)?;
    let selection = document.selection();
    let inspected = document.active_id();
    let catalogs: Vec<_> = document
        .batch()
        .catalogs()
        .iter()
        .filter(|catalog| {
            target.is_none_or(|id| id == catalog.id())
                && catalog.session().has_remaining_discovery()
        })
        .map(|catalog| {
            (
                catalog.id(),
                catalog
                    .session()
                    .catalog_header()
                    .0
                    .unwrap_or("Untitled catalog")
                    .to_owned(),
            )
        })
        .collect();
    let mut checked = 0;
    let mut failure = None;
    for (position, (id, title)) in catalogs.iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            failure = Some(io::Error::new(
                io::ErrorKind::Interrupted,
                "Discovery stopped",
            ));
            break;
        }
        writer.report_discovery_catalog(format!(
            "Catalog {} of {} · {}",
            position + 1,
            catalogs.len(),
            title
        ));
        if let Err(error) = document.select_catalog(*id, active) {
            failure = Some(error);
            break;
        }
        let result = active
            .as_mut()
            .ok_or_else(|| io::Error::other("The selected catalog is unavailable"))
            .and_then(|session| search(session, writer));
        checked += 1;
        if let Err(error) = result {
            let stopped = error.kind() == io::ErrorKind::Interrupted;
            if stopped {
                failure = Some(error);
                break;
            }
            failure.get_or_insert(error);
        }
    }
    if let Some(id) = inspected {
        document.select_catalog(id, active)?;
    }
    if selection == BatchSelection::All {
        document.select_all(active)?;
    }
    if let Some(error) = failure {
        Err(error)
    } else {
        Ok(checked)
    }
}

#[cfg(test)]
mod tests {
    use super::{discover_remaining, source_gap_summary};
    use crate::activity::ActivityWriter;
    use crate::catalog_document::CatalogDocument;
    use retro_fetcher::application::{BatchSelection, Session};
    use std::fs;
    use std::io;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn source_gaps_distinguish_searchable_files_from_review_in_the_recorded_batch() {
        // #167's two catalogs left six rows outside the next discovery pass.
        assert_eq!(
            source_gap_summary(2_105, 2_099),
            "2,099 to search · 6 need review"
        );
    }

    fn catalog(folder: &Path, identity: char, selected: bool) -> io::Result<Session> {
        let path = folder.join(format!("{identity}.json"));
        let digest = identity.to_string().repeat(64);
        let source = if selected {
            r#", "source":{"internet_archive":{"item_id":"owned-fixture","file_path":"owned.bin","file_size":3,"file_md5":"900150983cd24fb0d6963f7d28e17f72"}}"#
        } else {
            ""
        };
        fs::write(
            &path,
            format!(
                r#"{{
            "schema_version":2,
            "catalog":{{"sha256":"{digest}","header":{{"name":"Owned {identity}"}}}},
            "sets":[{{"name":"Owned set","roms":[{{"name":"{identity}.bin","size":3,
                "hashes":{{"md5":"900150983cd24fb0d6963f7d28e17f72"}}{source}}}]}}]
        }}"#
            ),
        )?;
        Session::open_plan(&path)
    }

    #[test]
    fn stop_keeps_checked_work_and_all_catalog_selection_for_the_next_pass() -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let mut document = CatalogDocument::new();
        let mut active = None;
        let selected = document.admit_session(catalog(owned.path(), '1', true)?, &mut active)?;
        let checked = document.admit_session(catalog(owned.path(), '2', false)?, &mut active)?;
        let remaining = document.admit_session(catalog(owned.path(), '3', false)?, &mut active)?;
        document.select_all(&mut active)?;
        let original_source = document
            .batch()
            .catalog(selected)
            .unwrap()
            .session()
            .review_rows()
            .next()
            .unwrap()
            .file_path
            .unwrap()
            .to_owned();
        let original_file = fs::read(owned.path().join("1.json"))?;
        let stop = AtomicBool::new(false);
        let mut visited = Vec::new();
        let result = discover_remaining(
            &mut document,
            &mut active,
            None,
            &stop,
            &mut ActivityWriter::default(),
            |session, _| {
                visited.push(session.catalog_header().0.unwrap().to_owned());
                // This edit stands in for completed source work before Stop; the
                // core's own tests exercise actual provider results and limits.
                session.set_skipped(0, true)?;
                stop.store(true, Ordering::Relaxed);
                Err(io::Error::new(io::ErrorKind::Interrupted, "Owned stop"))
            },
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(visited, ["Owned 2"]);
        assert_eq!(document.selection(), BatchSelection::All);
        assert_eq!(document.active_id(), Some(selected));
        assert!(
            document
                .batch()
                .catalog(checked)
                .unwrap()
                .session()
                .review_rows()
                .next()
                .unwrap()
                .skipped
        );
        assert!(
            document
                .batch()
                .catalog(remaining)
                .unwrap()
                .session()
                .has_remaining_discovery()
        );
        assert_eq!(
            active
                .as_ref()
                .unwrap()
                .review_rows()
                .next()
                .unwrap()
                .file_path,
            Some(original_source.as_str())
        );

        stop.store(false, Ordering::Relaxed);
        visited.clear();
        let count = discover_remaining(
            &mut document,
            &mut active,
            None,
            &stop,
            &mut ActivityWriter::default(),
            |session, _| {
                visited.push(session.catalog_header().0.unwrap().to_owned());
                session.set_skipped(0, true)
            },
        )?;
        assert_eq!(count, 1);
        assert_eq!(visited, ["Owned 3"]);
        assert_eq!(document.selection(), BatchSelection::All);
        assert_eq!(document.active_id(), Some(selected));
        assert_eq!(fs::read(owned.path().join("1.json"))?, original_file);
        Ok(())
    }

    #[test]
    fn per_catalog_search_keeps_other_unchecked_catalogs_and_the_inspected_editor() -> io::Result<()>
    {
        let owned = tempfile::tempdir()?;
        let mut document = CatalogDocument::new();
        let mut active = None;
        let inspected = document.admit_session(catalog(owned.path(), '1', false)?, &mut active)?;
        let target = document.admit_session(catalog(owned.path(), '2', false)?, &mut active)?;
        let untouched = document.admit_session(catalog(owned.path(), '3', false)?, &mut active)?;
        let stop = AtomicBool::new(false);
        let count = discover_remaining(
            &mut document,
            &mut active,
            Some(target),
            &stop,
            &mut ActivityWriter::default(),
            |session, _| {
                assert_eq!(session.catalog_header().0, Some("Owned 2"));
                session.set_skipped(0, true)
            },
        )?;
        assert_eq!(count, 1);
        assert_eq!(document.selection(), BatchSelection::Catalog(inspected));
        assert_eq!(document.active_id(), Some(inspected));
        assert_eq!(active.as_ref().unwrap().catalog_header().0, Some("Owned 1"));
        for id in [inspected, untouched] {
            assert!(
                document
                    .batch()
                    .catalog(id)
                    .unwrap()
                    .session()
                    .has_remaining_discovery()
            );
        }
        stop.store(true, Ordering::Relaxed);
        let stopped = discover_remaining(
            &mut document,
            &mut active,
            None,
            &stop,
            &mut ActivityWriter::default(),
            |_, _| panic!("Stop before the pass must not start another source check"),
        );
        assert_eq!(stopped.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(document.active_id(), Some(inspected));
        Ok(())
    }

    #[test]
    fn cancellation_after_an_earlier_source_error_is_still_reported_as_stopped() -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let mut document = CatalogDocument::new();
        let mut active = None;
        document.admit_session(catalog(owned.path(), '1', false)?, &mut active)?;
        document.admit_session(catalog(owned.path(), '2', false)?, &mut active)?;
        let mut checked = 0;
        let result = discover_remaining(
            &mut document,
            &mut active,
            None,
            &AtomicBool::new(false),
            &mut ActivityWriter::default(),
            |_, _| {
                checked += 1;
                Err(if checked == 1 {
                    io::Error::other("Owned source unavailable")
                } else {
                    io::Error::new(io::ErrorKind::Interrupted, "Owned stop")
                })
            },
        );
        assert_eq!(checked, 2);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(active.as_ref().unwrap().catalog_header().0, Some("Owned 1"));
        Ok(())
    }
}
