//! A qualification result belongs to one saved run and one inspection attempt.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use retro_fetcher::application::{BatchVerifiedHandoff, HandoffPhase, HandoffProgress};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct HandoffKey {
    pub(super) workspace: PathBuf,
    pub(super) fingerprint: String,
}

pub(super) struct HandoffCheck {
    pub(super) stopped: AtomicBool,
    progress: Mutex<HandoffProgress>,
    changed: AtomicBool,
}

impl Default for HandoffCheck {
    fn default() -> Self {
        Self {
            stopped: AtomicBool::new(false),
            changed: AtomicBool::new(false),
            progress: Mutex::new(HandoffProgress {
                phase: HandoffPhase::Preparing,
                completed_files: 0,
                total_files: None,
                bytes_read: 0,
                total_bytes: None,
                current_path: None,
            }),
        }
    }
}

impl HandoffCheck {
    pub(super) fn observe(&self, progress: &HandoffProgress) -> io::Result<()> {
        if self.stopped.load(Ordering::Relaxed) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Handoff check stopped",
            ));
        }
        let mut current = self
            .progress
            .lock()
            .map_err(|_| io::Error::other("Could not update the current Handoff check"))?;
        if *current != *progress {
            *current = progress.clone();
            self.changed.store(true, Ordering::Release);
        }
        Ok(())
    }

    pub(super) fn take_changed(&self) -> bool {
        self.changed.swap(false, Ordering::AcqRel)
    }
}

pub(super) enum BatchHandoffStatus {
    Checking,
    Checked(BatchVerifiedHandoff),
    Failed(String),
    Stopped,
}

pub(super) struct BatchHandoffReview {
    pub(super) key: HandoffKey,
    pub(super) state: BatchHandoffStatus,
    pub(super) page: usize,
    pub(super) check: Arc<HandoffCheck>,
}

impl BatchHandoffReview {
    pub(super) fn matches(&self, workspace: &Path, fingerprint: &str) -> bool {
        self.key.workspace == workspace && self.key.fingerprint == fingerprint
    }

    pub(super) fn checking(key: HandoffKey) -> Self {
        Self {
            key,
            state: BatchHandoffStatus::Checking,
            page: 0,
            check: Arc::new(HandoffCheck::default()),
        }
    }

    /// A carried final check is a display snapshot for this exact run. Copy,
    /// Open and explicit Recheck still start a fresh current-file inspection.
    pub(super) fn completed(key: HandoffKey, result: BatchVerifiedHandoff) -> Option<Self> {
        if result.plan_sha256 != key.fingerprint {
            return None;
        }
        Some(Self {
            key,
            state: BatchHandoffStatus::Checked(result),
            page: 0,
            check: Arc::new(HandoffCheck::default()),
        })
    }

    /// Delivery may follow a Stop click or another run selection. Recheck that
    /// boundary on the GUI thread; this snapshot never authorizes Copy or Open.
    pub(super) fn completed_for_current(
        self,
        workspace: &Path,
        fingerprint: &str,
        stopped: &AtomicBool,
    ) -> Option<Self> {
        (!stopped.load(Ordering::Relaxed)
            && self.matches(workspace, fingerprint)
            && matches!(self.state, BatchHandoffStatus::Checked(_)))
        .then_some(self)
    }

    /// A retry can reuse the same folder and fingerprint. The unique request
    /// token also rejects an earlier inspection of that otherwise identical run.
    pub(super) fn finish(
        &mut self,
        check: &Arc<HandoffCheck>,
        result: io::Result<BatchVerifiedHandoff>,
    ) -> bool {
        if !Arc::ptr_eq(&self.check, check) || !matches!(self.state, BatchHandoffStatus::Checking) {
            return false;
        }
        self.state = if check.stopped.load(Ordering::Relaxed) {
            BatchHandoffStatus::Stopped
        } else {
            match result {
                Ok(result) if result.plan_sha256 == self.key.fingerprint => {
                    BatchHandoffStatus::Checked(result)
                }
                Ok(_) => BatchHandoffStatus::Failed(
                    "The checked files belong to a different saved batch. Reopen its download folder."
                        .into(),
                ),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                    BatchHandoffStatus::Stopped
                }
                Err(error) => BatchHandoffStatus::Failed(error.to_string()),
            }
        };
        true
    }

    /// An inspected but empty folder is not an actionable Handoff target.
    pub(super) fn ready_folder(&self) -> Option<&Path> {
        match &self.state {
            BatchHandoffStatus::Checked(result) if result.verified_rows > 0 => Some(&result.folder),
            _ => None,
        }
    }

    pub(super) fn progress(&self) -> Option<HandoffProgress> {
        if !matches!(self.state, BatchHandoffStatus::Checking) {
            return None;
        }
        Some(self.check.progress.lock().ok()?.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> HandoffKey {
        HandoffKey {
            workspace: PathBuf::from("owned-visible-download"),
            fingerprint: "reviewed-fingerprint".into(),
        }
    }

    fn result(verified: usize, remaining: usize) -> BatchVerifiedHandoff {
        BatchVerifiedHandoff {
            folder: PathBuf::from("owned-visible-download/.retro-fetcher/verified"),
            plan_sha256: key().fingerprint,
            catalogs: Vec::new(),
            verified_rows: verified,
            remaining_rows: remaining,
            verified_origins: Vec::new(),
        }
    }

    #[test]
    fn only_a_current_nonempty_check_exposes_the_qualified_root() {
        for (verified, remaining) in [(0, 3), (1, 2), (3, 0)] {
            let mut review = BatchHandoffReview::checking(key());
            let request = Arc::clone(&review.check);
            assert!(review.ready_folder().is_none());
            assert!(review.finish(&request, Ok(result(verified, remaining))));
            assert_eq!(review.ready_folder().is_some(), verified > 0);
            if verified > 0 {
                assert_eq!(
                    review.ready_folder(),
                    Some(result(verified, remaining).folder.as_path())
                );
                assert_ne!(review.ready_folder(), Some(review.key.workspace.as_path()));
            }
        }
    }

    #[test]
    fn recheck_rejects_an_old_request_even_for_the_same_saved_run() {
        let old = BatchHandoffReview::checking(key());
        let old_request = Arc::clone(&old.check);
        let mut current = BatchHandoffReview::checking(key());
        assert!(!current.finish(&old_request, Ok(result(3, 0))));
        assert!(matches!(current.state, BatchHandoffStatus::Checking));
        assert!(current.ready_folder().is_none());
        let request = Arc::clone(&current.check);
        assert!(current.finish(&request, Ok(result(1, 2))));
        assert!(!current.finish(&request, Ok(result(3, 0))));
        assert!(
            matches!(current.state, BatchHandoffStatus::Checked(ref value) if value.verified_rows == 1)
        );
    }

    #[test]
    fn another_folder_or_saved_plan_cannot_use_the_previous_result() {
        let mut review = BatchHandoffReview::checking(key());
        let request = Arc::clone(&review.check);
        assert!(review.finish(&request, Ok(result(3, 0))));
        assert!(review.matches(&key().workspace, &key().fingerprint));
        assert!(!review.matches(Path::new("another-download"), &key().fingerprint));
        assert!(!review.matches(&key().workspace, "another-fingerprint"));
    }

    #[test]
    fn wrong_fingerprint_and_failed_checks_never_restore_a_ready_target() {
        let mut wrong = result(3, 0);
        wrong.plan_sha256 = "another-fingerprint".into();
        for result in [Ok(wrong), Err(io::Error::other("Owned file changed"))] {
            let mut review = BatchHandoffReview::checking(key());
            let request = Arc::clone(&review.check);
            assert!(review.finish(&request, result));
            assert!(matches!(review.state, BatchHandoffStatus::Failed(_)));
            assert!(review.ready_folder().is_none());
        }
    }

    #[test]
    fn stop_before_delivery_and_interrupted_results_are_non_ready() {
        let mut review = BatchHandoffReview::checking(key());
        let request = Arc::clone(&review.check);
        request.stopped.store(true, Ordering::Relaxed);
        assert!(review.finish(&request, Ok(result(3, 0))));
        assert!(matches!(review.state, BatchHandoffStatus::Stopped));
        assert!(review.ready_folder().is_none());
        let mut review = BatchHandoffReview::checking(key());
        let request = Arc::clone(&review.check);
        assert!(review.finish(&request, Err(io::ErrorKind::Interrupted.into())));
        assert!(matches!(review.state, BatchHandoffStatus::Stopped));
        assert!(review.ready_folder().is_none());
    }

    #[test]
    fn file_progress_does_not_qualify_output_and_is_bounded_to_the_current_path() {
        let mut review = BatchHandoffReview::checking(key());
        let request = Arc::clone(&review.check);
        let mut progress = HandoffProgress {
            phase: HandoffPhase::Checking,
            completed_files: 0,
            total_files: Some(2),
            bytes_read: 3,
            total_bytes: Some(6),
            current_path: Some(PathBuf::from("catalog-a/first.bin")),
        };
        request.observe(&progress).unwrap();
        assert!(
            request.take_changed(),
            "File progress can repaint without waiting for elapsed seconds"
        );
        assert!(!request.take_changed());
        request.observe(&progress).unwrap();
        assert!(
            !request.take_changed(),
            "Identical reports do not trigger another repaint"
        );
        progress.current_path = Some(PathBuf::from("catalog-b/second.bin"));
        progress.completed_files = 1;
        progress.bytes_read = 6;
        request.observe(&progress).unwrap();
        assert_eq!(review.progress().unwrap(), progress,);
        assert!(review.ready_folder().is_none());
        progress.phase = HandoffPhase::Finalizing;
        progress.completed_files = 2;
        request.observe(&progress).unwrap();
        assert!(
            review.ready_folder().is_none(),
            "Hash-read completion is not a qualified result"
        );
        request.stopped.store(true, Ordering::Relaxed);
        assert_eq!(
            request.observe(&progress).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert!(review.finish(&request, Err(io::ErrorKind::Interrupted.into())));
        assert!(review.progress().is_none());
    }

    #[test]
    fn fresh_checks_do_not_reuse_a_carried_result_or_an_older_progress_request() {
        let carried = BatchHandoffReview::completed(key(), result(3, 0)).unwrap();
        assert!(carried.ready_folder().is_some());
        let old = BatchHandoffReview::checking(carried.key.clone());
        let old_request = Arc::clone(&old.check);
        let mut fresh = BatchHandoffReview::checking(carried.key);
        let before = fresh.progress().unwrap();
        old_request
            .observe(&HandoffProgress {
                phase: HandoffPhase::Finalizing,
                completed_files: 3,
                total_files: Some(3),
                bytes_read: 9,
                total_bytes: Some(9),
                current_path: Some(PathBuf::from("late.bin")),
            })
            .unwrap();
        assert_eq!(fresh.progress(), Some(before));
        assert!(!fresh.finish(&old_request, Ok(result(3, 0))));
        assert!(fresh.ready_folder().is_none());
        let current = Arc::clone(&fresh.check);
        assert!(fresh.finish(&current, Err(io::Error::other("Current file changed"))));
        assert!(fresh.ready_folder().is_none());
    }

    #[test]
    fn carried_results_require_the_same_fingerprint_and_nonempty_readiness() {
        for verified in [0, 1, 3] {
            let review =
                BatchHandoffReview::completed(key(), result(verified, 3 - verified)).unwrap();
            assert_eq!(review.ready_folder().is_some(), verified > 0);
            assert!(review.progress().is_none());
        }
        let mut changed = result(3, 0);
        changed.plan_sha256 = "another-fingerprint".into();
        assert!(BatchHandoffReview::completed(key(), changed).is_none());
    }

    #[test]
    fn completion_delivery_rechecks_the_current_run_and_late_stop_flag() {
        let review = || BatchHandoffReview::completed(key(), result(1, 2)).unwrap();
        let stopped = AtomicBool::new(false);
        assert!(
            review()
                .completed_for_current(&key().workspace, &key().fingerprint, &stopped)
                .is_some()
        );
        assert!(
            review()
                .completed_for_current(Path::new("another-download"), &key().fingerprint, &stopped)
                .is_none()
        );
        assert!(
            review()
                .completed_for_current(&key().workspace, "another-fingerprint", &stopped)
                .is_none()
        );
        let completed_before_stop = review();
        stopped.store(true, Ordering::Relaxed);
        assert!(
            completed_before_stop
                .completed_for_current(&key().workspace, &key().fingerprint, &stopped)
                .is_none()
        );
    }
}
