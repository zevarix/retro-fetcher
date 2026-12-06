//! A qualification result belongs to one saved run and one inspection attempt.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use retro_fetcher::application::BatchVerifiedHandoff;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct HandoffKey {
    pub(super) workspace: PathBuf,
    pub(super) fingerprint: String,
}

#[derive(Default)]
pub(super) struct HandoffCheck {
    pub(super) stopped: AtomicBool,
    current_path: Mutex<Option<PathBuf>>,
}

impl HandoffCheck {
    pub(super) fn inspecting(&self, path: &Path) -> io::Result<()> {
        if self.stopped.load(Ordering::Relaxed) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Handoff check stopped",
            ));
        }
        *self
            .current_path
            .lock()
            .map_err(|_| io::Error::other("Could not update the current Handoff check"))? =
            Some(path.to_owned());
        Ok(())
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

    pub(super) fn current_path(&self) -> Option<PathBuf> {
        if !matches!(self.state, BatchHandoffStatus::Checking) {
            return None;
        }
        self.check.current_path.lock().ok()?.clone()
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
        request
            .inspecting(Path::new("catalog-a/first.bin"))
            .unwrap();
        request
            .inspecting(Path::new("catalog-b/second.bin"))
            .unwrap();
        assert_eq!(
            review.current_path(),
            Some(PathBuf::from("catalog-b/second.bin"))
        );
        assert!(review.ready_folder().is_none());
        request.stopped.store(true, Ordering::Relaxed);
        assert_eq!(
            request
                .inspecting(Path::new("third.bin"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::Interrupted
        );
        assert!(review.finish(&request, Err(io::ErrorKind::Interrupted.into())));
        assert!(review.current_path().is_none());
    }
}
