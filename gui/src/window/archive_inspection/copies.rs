//! An inspection is never an approval. Only the separate, immutable preview
//! can start publication. Reopening a parent verifies the files afresh.
mod view;

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use gpui_kit::{AppContext, Context, Point};
use retro_fetcher::application::{
    ArchiveCopyChoice, ArchiveCopyReport, ArchiveCopyReview, ArchiveInspection, HandoffProgress,
    RowOutcome,
};

use super::{FetcherWindow, Tone, Work, open_activity_run};
use crate::picker::{self, OpenKind};

#[derive(Default)]
pub(super) struct Copies {
    stage: Stage,
    selected: BTreeSet<usize>,
    acknowledged: BTreeSet<usize>,
    different: bool,
    page: usize,
    parent: Option<PathBuf>,
    handoff: Arc<Mutex<Option<HandoffProgress>>>,
}

#[derive(Default)]
enum Stage {
    #[default]
    Inspection,
    Choose,
    Finished(Outcome),
    Failed,
}

struct Coverage {
    original: usize,
    combined: usize,
}

enum Outcome {
    Preview(Arc<ArchiveCopyReview>),
    Checked {
        report: ArchiveCopyReport,
        original: io::Result<Coverage>,
    },
}

impl Copies {
    pub(super) fn title(&self) -> &'static str {
        match self.stage {
            Stage::Inspection => "Inspect retained ZIPs",
            Stage::Choose => "Choose separate copies",
            Stage::Finished(Outcome::Preview(_)) => "Review proposed copies",
            Stage::Finished(Outcome::Checked { .. }) => "Copy verification",
            Stage::Failed => "Check recovery folder",
        }
    }

    fn choices(&self, rows: &[ArchiveInspection]) -> io::Result<Vec<ArchiveCopyChoice>> {
        let mut choices = Vec::with_capacity(self.selected.len());
        for row in rows.iter().filter(|row| self.selected.contains(&row.row)) {
            let alternate = row.result.as_ref().is_ok_and(|m| m.target != row.origin);
            // Alternate rows enter the set only through their individual
            // confirmation. An unresolved target needs a second decision.
            choices.push(ArchiveCopyChoice::new(
                row,
                alternate,
                self.acknowledged.contains(&row.row),
            )?);
        }
        if choices.is_empty() || choices.len() != self.selected.len() {
            return Err(io::Error::other("Inspect the selected archives again."));
        }
        Ok(choices)
    }

    fn select_originals(&mut self, rows: &[ArchiveInspection]) {
        for row in rows {
            if row.result.as_ref().is_ok_and(|m| m.target == row.origin) {
                self.confirm(row, true);
            }
        }
    }

    fn acknowledge(&mut self, row: usize, checked: bool) {
        if checked {
            self.acknowledged.insert(row);
        } else {
            self.acknowledged.remove(&row);
            self.selected.remove(&row);
        }
    }

    fn confirm(&mut self, row: &ArchiveInspection, checked: bool) {
        if !checked {
            self.selected.remove(&row.row);
        } else if let Ok(found) = &row.result
            && (found.target_outcome != RowOutcome::Unresolved
                || self.acknowledged.contains(&row.row))
        {
            self.selected.insert(row.row);
        }
    }
}

enum Action {
    Preview(Vec<ArchiveCopyChoice>),
    Create(Arc<ArchiveCopyReview>),
    Recheck,
}

impl Action {
    fn label(&self) -> &'static str {
        match self {
            Self::Preview(_) => "Checking proposed copies",
            Self::Create(_) => "Creating and checking separate copies",
            Self::Recheck => "Rechecking separate copies",
        }
    }

    fn execute(
        self,
        folder: &Path,
        fingerprint: &str,
        parent: &Path,
        stop: &AtomicBool,
        mut progress: impl FnMut(usize),
        mut handoff: impl FnMut(Option<&HandoffProgress>) -> io::Result<()>,
    ) -> io::Result<Outcome> {
        let run = open_activity_run(folder, fingerprint)?;
        let mut processed = 0;
        let created = match self {
            Self::Preview(choices) => {
                let frozen = run.review_archive_copies(folder, parent, &choices, stop, progress)?;
                if frozen.payload().to_str().is_none() {
                    return Err(io::Error::other(
                        "Choose a destination the app can display exactly.",
                    ));
                }
                return Ok(Outcome::Preview(Arc::new(frozen)));
            }
            Self::Create(frozen) => {
                run.create_archive_copies(folder, &frozen, stop, |n| {
                    processed = n;
                    progress(n);
                })?;
                Some(frozen)
            }
            Self::Recheck => None,
        };

        // Handoff may scan a large collection. Do not carry a publication
        // report across that scan. Manual rechecks read the copies only once.
        let mut verify = || {
            let checked = run.verified_handoff_with_progress(folder, stop, |p| handoff(Some(p)));
            handoff(None)?;
            if stop.load(Ordering::Relaxed) {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "Check stopped."));
            }
            let report = run.recheck_archive_copies(folder, parent, stop, |n| {
                progress(processed + n);
            })?;
            if let Some(review) = &created
                && !report.payloads.iter().any(|path| path == review.payload())
            {
                // Only complete sets supply payload paths. Older sets can
                // still cover the same targets if this new set disappeared.
                return Err(io::Error::other(
                    "The new copy folder could not be verified after checking Handoff.",
                ));
            }
            let original = checked.and_then(|checked| {
                if checked.plan_sha256 != fingerprint {
                    return Err(io::Error::other("Saved run changed. Reopen its folder."));
                }
                Ok(Coverage {
                    original: checked.verified_rows,
                    combined: report.combined_count(&checked),
                })
            });
            Ok(Outcome::Checked { report, original })
        };
        verify().map_err(|error| {
            if created.is_some() {
                io::Error::new(error.kind(), format!("Copies were published. {error}"))
            } else {
                error
            }
        })
    }
}

impl FetcherWindow {
    pub(super) fn choose_archive_copies(&mut self, cx: &mut Context<Self>) {
        if !self.busy()
            && let Some(inspection) = &mut self.batch_flow.inspection
            && inspection.showing_results
        {
            inspection.copies = Copies {
                stage: Stage::Choose,
                ..Default::default()
            };
            inspection.scroll.set_offset(Point::default());
            inspection.message = None;
            self.status = "Only reviewed copies will be created. Originals stay unchanged.".into();
            cx.notify();
        }
    }

    pub(super) fn pick_copy_parent(&mut self, recheck: bool, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let Some(inspection) = &mut self.batch_flow.inspection else {
            return;
        };
        let action = if recheck {
            Action::Recheck
        } else {
            if !matches!(inspection.copies.stage, Stage::Choose) {
                return;
            }
            match inspection
                .copies
                .choices(&inspection.results.read(cx).delegate().rows)
            {
                Ok(choices) => Action::Preview(choices),
                Err(e) => {
                    inspection.message = Some((Tone::Error, e.to_string()));
                    cx.notify();
                    return;
                }
            }
        };

        self.picker_open = true;
        let receiver = picker::open(cx, OpenKind::Workspace, inspection.copies.parent.as_deref());
        self._picker_task = Some(cx.spawn(async move |this, cx| {
            let selected = receiver.await;
            let _ = this.update(cx, |this, cx| {
                this.picker_open = false;
                match selected {
                    Ok(Some(parent)) if parent.to_str().is_some() => {
                        this.run_archive_copies(action, parent, cx)
                    }
                    Ok(None) => {}
                    error => {
                        this.error = Some(match error {
                            Err(error) => format!("Could not choose the parent folder. {error}"),
                            _ => "Choose a folder whose exact path the app can display.".into(),
                        });
                    }
                }
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
        self.sync_catalog_browser(cx);
        cx.notify();
    }

    fn run_archive_copies(&mut self, action: Action, parent: PathBuf, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let Some(last) = self.inspection_run() else {
            return;
        };
        let folder = last.folder.clone();
        let fingerprint = last.fingerprint.clone();
        let Some(inspection) = &mut self.batch_flow.inspection else {
            return;
        };
        if let Action::Create(frozen) = &action
            && !matches!(&inspection.copies.stage, Stage::Finished(Outcome::Preview(current)) if Arc::ptr_eq(current, frozen))
        {
            return;
        }
        let creating = matches!(action, Action::Create(_));
        let preview = matches!(action, Action::Preview(_));
        inspection.message = None;
        inspection.copies.parent = Some(parent.clone());
        // Consume any preview now, even if a worker subsequently fails.
        inspection.copies.stage = Stage::Inspection;
        inspection.copies.handoff = Arc::default();
        let handoff = Arc::clone(&inspection.copies.handoff);
        inspection.completed.store(0, Ordering::Relaxed);
        let completed = Arc::clone(&inspection.completed);
        let stop = Arc::new(AtomicBool::new(false));
        let output = self.begin(Work::ArchiveCopies(action.label(), Arc::clone(&stop)), cx);
        let folder_id = (folder.clone(), fingerprint.clone());
        let job = cx.background_spawn(async move {
            action.execute(
                &folder,
                &fingerprint,
                &parent,
                &stop,
                |n| completed.store(n, Ordering::Relaxed),
                |p| {
                    *handoff
                        .lock()
                        .map_err(|_| io::Error::other("Could not update check progress"))? =
                        p.cloned();
                    Ok(())
                },
            )
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let Some(work @ Work::ArchiveCopies(..)) = this.finish(&output) else {
                    return;
                };
                if !this
                    .inspection_run()
                    .is_some_and(|now| now.folder == folder_id.0 && now.fingerprint == folder_id.1)
                {
                    this.batch_flow.inspection = None;
                    cx.notify();
                    return;
                }
                let Some(inspection) = &mut this.batch_flow.inspection else {
                    return;
                };
                // Stop can suppress a late report, but never undo publication
                // or replace the worker's account of what reached disk.
                let result = match result {
                    Err(error) if creating => Err(error),
                    Ok(outcome) if creating => work.read_result(Ok(outcome)).map_err(|error| {
                        io::Error::new(error.kind(), "Copies were published. Check stopped.")
                    }),
                    result => work.read_result(result),
                };
                inspection.copies.page = 0;
                inspection.scroll.set_offset(Point::default());
                let (tone, message) = match result {
                    Ok(outcome) => {
                        let summary = outcome.summary();
                        inspection.copies.stage = Stage::Finished(outcome);
                        summary
                    }
                    Err(error) => {
                        let next = if preview {
                            inspection.copies.stage = Stage::Choose;
                            "No copies created. Review your choices and folder."
                        } else {
                            inspection.copies.stage = Stage::Failed;
                            "Files kept. Recheck the parent folder before trying again."
                        };
                        (failure_tone(&error), format!("{error} · {next}"))
                    }
                };
                inspection.message = Some((tone, message.clone()));
                this.status = message;
                cx.notify();
            });
        }));
    }
}

fn failure_tone(error: &io::Error) -> Tone {
    if error.kind() == io::ErrorKind::Interrupted {
        Tone::Stopped
    } else {
        Tone::Error
    }
}

impl Outcome {
    fn summary(&self) -> (Tone, String) {
        let Self::Checked { report, original } = self else {
            return (
                Tone::Info,
                "Review paths and revisions. No files created yet.".into(),
            );
        };
        if let Err(error) = original {
            (
                failure_tone(error),
                format!(
                    "{} separate targets verified. Original check incomplete. Recheck this folder.",
                    report.verified
                ),
            )
        } else if !report.issues.is_empty() {
            (
                Tone::Warning,
                "Copy check finished with exceptions. Review the details below.".into(),
            )
        } else if report.verified == 0 {
            (
                Tone::Info,
                "No verified copies found for this run. Check the parent folder.".into(),
            )
        } else {
            (
                Tone::Success,
                format!(
                    "{} distinct targets verified separately. Original results unchanged.",
                    report.verified
                ),
            )
        }
    }
}

/// Exercise the same choice handlers as the desktop against real inspector
/// output. This reads the saved run only and never requests publication.
#[cfg(test)]
#[test]
#[ignore = "requires FETCHER_INSPECTION_FOLDER with original, alternate and unresolved matches"]
fn real_copy_consent() -> Result<(), Box<dyn std::error::Error>> {
    use retro_fetcher::application::{BatchRun, RecoveryFailure};

    let folder = PathBuf::from(std::env::var_os("FETCHER_INSPECTION_FOLDER").ok_or("Missing run")?);
    let (run, _) = BatchRun::open_workspace(&folder)?;
    let status = run.workspace_status(&folder)?;
    let failures: Vec<_> = status
        .rows
        .iter()
        .filter(|r| {
            r.outcome == RowOutcome::Failed && r.failure_kind == Some(RecoveryFailure::Verification)
        })
        .map(|r| r.row)
        .collect();
    let rows = run.inspect_archives(&folder, &failures, &AtomicBool::default(), |_| {})?;
    let mut choices = Copies::default();
    assert!(choices.choices(&rows).is_err());
    choices.select_originals(&rows);
    for row in &rows {
        let original = row.result.as_ref().is_ok_and(|m| m.target == row.origin);
        assert_eq!(choices.selected.contains(&row.row), original);
    }
    let originals = choices.choices(&rows)?.len();
    assert!(originals > 0);
    let find_other = |outcome| {
        rows.iter().find(|row| {
            row.result
                .as_ref()
                .is_ok_and(|m| m.target != row.origin && m.target_outcome == outcome)
        })
    };
    let alternate = find_other(RowOutcome::Failed).ok_or("No alternate revision")?;
    let unresolved = find_other(RowOutcome::Unresolved).ok_or("No unresolved revision")?;
    choices.confirm(alternate, true);
    choices.confirm(unresolved, true);
    assert_eq!(choices.choices(&rows)?.len(), originals + 1);
    assert!(!choices.selected.contains(&unresolved.row));
    choices.acknowledge(unresolved.row, true);
    assert!(!choices.selected.contains(&unresolved.row));
    choices.confirm(unresolved, true);
    assert_eq!(choices.choices(&rows)?.len(), originals + 2);
    choices.acknowledge(unresolved.row, false);
    choices.confirm(alternate, false);
    assert_eq!(choices.choices(&rows)?.len(), originals);
    assert_eq!(status, run.workspace_status(&folder)?);
    Ok(())
}

/// Recheck after Handoff using only new, test-owned copies of real originals.
/// Keep both sets for inspection. Never link an input.
#[cfg(test)]
#[test]
#[ignore = "requires FETCHER_INSPECTION_FOLDER, FETCHER_RECOVERY_PARENT and FETCHER_RECOVERY_COPY_TEST=yes"]
fn real_copy_coverage() -> Result<(), Box<dyn std::error::Error>> {
    use retro_fetcher::application::{BatchRun, RecoveryFailure};

    assert_eq!(std::env::var("FETCHER_RECOVERY_COPY_TEST")?, "yes");
    let folder = PathBuf::from(std::env::var_os("FETCHER_INSPECTION_FOLDER").ok_or("Missing run")?);
    let base = PathBuf::from(
        std::env::var_os("FETCHER_RECOVERY_PARENT").ok_or("Missing private test folder")?,
    );
    let (run, _) = BatchRun::open_workspace(&folder)?;
    let fingerprint = run.saved_plan_sha256().ok_or("Missing fingerprint")?;
    let status = run.workspace_status(&folder)?;
    let failures: Vec<_> = status
        .rows
        .iter()
        .filter(|r| {
            r.outcome == RowOutcome::Failed && r.failure_kind == Some(RecoveryFailure::Verification)
        })
        .map(|r| r.row)
        .collect();
    let stop = AtomicBool::default();
    let rows = run.inspect_archives(&folder, &failures, &stop, |_| {})?;
    let mut selected = Copies::default();
    selected.select_originals(&rows);
    let choices = selected.choices(&rows)?;
    let [first, second, ..] = choices.as_slice() else {
        return Err("Choose a run with two original matches".into());
    };
    // Require a separate parent before creating a private test subfolder.
    run.review_archive_copies(&folder, &base, std::slice::from_ref(first), &stop, |_| {})?;
    let parent = tempfile::Builder::new()
        .prefix("gui-copy-test-")
        .tempdir_in(&base)?
        .keep();
    let review = |choice| {
        run.review_archive_copies(
            &folder,
            &parent,
            std::slice::from_ref(choice),
            &stop,
            |_| {},
        )
    };
    let older = Arc::new(review(first)?);
    let result = Action::Create(Arc::clone(&older)).execute(
        &folder,
        fingerprint,
        &parent,
        &stop,
        |_| {},
        |p| {
            if p.is_some() {
                stop.store(true, Ordering::Relaxed);
            }
            Ok(())
        },
    );
    let error = result.err().ok_or("Stop returned stale coverage")?;
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    assert!(error.to_string().contains("published"));
    assert!(older.payload().is_dir());
    stop.store(false, Ordering::Relaxed);

    let newer = Arc::new(review(second)?);
    let file = newer.payload().join(&newer.entries()[0].name);
    let mut linked = false;
    let result = Action::Create(newer).execute(
        &folder,
        fingerprint,
        &parent,
        &stop,
        |_| {},
        |p| {
            if p.is_some() && !linked {
                std::fs::hard_link(&file, parent.join("duplicate-copy"))?;
                linked = true;
            }
            Ok(())
        },
    );
    assert!(linked);
    let error = result
        .err()
        .ok_or("A previous set certified a changed publication")?;
    assert!(error.to_string().contains("new copy folder"));

    let mut processed = 0;
    let Outcome::Checked { report, original } = Action::Recheck.execute(
        &folder,
        fingerprint,
        &parent,
        &stop,
        |_| processed += 1,
        |_| Ok(()),
    )?
    else {
        return Err("Recheck returned a preview".into());
    };
    assert_eq!(processed, 2);
    assert_eq!(report.verified, 1);
    assert_eq!(report.payloads, [older.payload()]);
    assert!(!report.issues.is_empty());
    let coverage = original?;
    assert_eq!(coverage.combined, coverage.original + 1);
    assert_eq!(status, run.workspace_status(&folder)?);
    Ok(())
}
