use std::collections::VecDeque;
use std::io::{self, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui_kit::SharedString;
use retro_fetcher::application::{
    DiscoveryProgress, DownloadProgress, HandoffProgress, RowOutcome, Session, SourcePreferences,
    StorageProgress, TorrentBatchProgress, TorrentDownloadStatus, TransferRate, WorkspaceStatus,
};

use crate::review::{CoverageFilter, display_text};

const MAX_LINES: usize = 120;
const MAX_LINE_BYTES: usize = 1200;
pub(crate) mod queue;
pub(crate) use queue::{ActivityQueue, QueueFilter, QueuePhase, QueueRowView};
use queue::{QueueReporter, QueueSeed, QueueUpdate};
mod torrents;
mod transfer_history;
pub(crate) use torrents::{TorrentActivity, TorrentGroup};
use transfer_history::TransferHistory;
const ENTRIES_PER_OUTCOME: usize = 24;

#[derive(Clone, Default)]
pub(crate) struct ActivityWriter(Arc<Mutex<ActivityBuffer>>);

#[derive(Default)]
struct ActivityBuffer {
    completed: VecDeque<String>,
    pending: Vec<u8>,
    revision: u64,
    download: Option<DownloadActivity>,
    queue: Option<QueueReporter>,
    discovery: Option<DiscoveryProgress>,
    discovery_catalog: Option<Arc<str>>,
}

pub(crate) struct ActivitySnapshot {
    pub(crate) revision: u64,
    pub(crate) lines: Vec<String>,
    pub(crate) download: Option<DownloadActivity>,
    pub(crate) queue: Option<QueueUpdate>,
    pub(crate) discovery: Option<DiscoveryProgress>,
    pub(crate) discovery_catalog: Option<Arc<str>>,
}

#[derive(Clone)]
pub(crate) struct RunLog {
    pub(crate) title: &'static str,
    pub(crate) outcomes: Vec<LoggedOutcome>,
    pub(crate) total: usize,
}

#[derive(Clone)]
pub(crate) struct LoggedOutcome {
    pub(crate) label: &'static str,
    pub(crate) count: usize,
    pub(crate) entries: VecDeque<RunEntry>,
}

#[derive(Clone)]
pub(crate) struct RunEntry {
    pub(crate) elapsed: Duration,
    pub(crate) row: usize,
    pub(crate) name: Arc<str>,
    pub(crate) source: Option<Arc<str>>,
    pub(crate) detail: Option<SharedString>,
}

impl RunLog {
    pub(crate) fn discovery(
        session: &Session,
        preferences: &SourcePreferences,
        elapsed: Duration,
    ) -> Self {
        let mut log = Self::new("Discovery results");
        for row in session.review_rows_with_preferences(Some(preferences)) {
            if let Some((index, outcome)) = row.index.zip(CoverageFilter::from_row(&row)) {
                log.record(outcome.label(), || RunEntry {
                    elapsed,
                    row: index + 1,
                    name: row.rom.into(),
                    source: row.provider.map(Arc::from),
                    detail: row
                        .source_review
                        .map(|review| review.reason())
                        .or(row.review_reason)
                        .map(display_text),
                });
            }
        }
        log
    }

    fn new(title: &'static str) -> Self {
        Self {
            title,
            outcomes: Vec::new(),
            total: 0,
        }
    }

    fn record(&mut self, label: &'static str, entry: impl FnOnce() -> RunEntry) {
        self.total += 1;
        let position = self.outcomes.iter().position(|group| group.label == label);
        let group = match position {
            Some(position) => &mut self.outcomes[position],
            None => {
                self.outcomes.push(LoggedOutcome {
                    label,
                    count: 0,
                    entries: VecDeque::new(),
                });
                self.outcomes
                    .last_mut()
                    .expect("outcome group just inserted")
            }
        };
        group.count += 1;
        if group.entries.len() < ENTRIES_PER_OUTCOME {
            group.entries.push_back(entry());
        }
    }
}

impl ActivityWriter {
    /// Identify the actual producer, including snapshots with no queue deltas.
    pub(crate) fn same_stream(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub(crate) fn seed_queue(&self, seed: QueueSeed) {
        if let Ok(mut buffer) = self.0.lock() {
            buffer.queue = Some(QueueReporter::new(seed));
            buffer.revision = buffer.revision.saturating_add(1);
        }
    }

    pub(crate) fn reconcile_queue(
        &self,
        status: &WorkspaceStatus,
        phase: DownloadPhase,
    ) -> io::Result<()> {
        let mut buffer = self
            .0
            .lock()
            .map_err(|_| io::Error::other("Could not update download activity"))?;
        if let Some(queue) = &mut buffer.queue {
            queue.reconcile(status, phase)?;
            buffer.revision = buffer.revision.saturating_add(1);
        }
        Ok(())
    }

    pub(crate) fn finish_queue(&self, phase: DownloadPhase) {
        if let Ok(mut buffer) = self.0.lock()
            && let Some(queue) = &mut buffer.queue
        {
            queue.finish(phase);
            buffer.revision = buffer.revision.saturating_add(1);
        }
    }

    pub(crate) fn download_started(&self) -> bool {
        self.0.lock().is_ok_and(|buffer| buffer.download.is_some())
    }

    pub(crate) fn report_download(&self, progress: DownloadProgress<'_>) {
        let observed_at = Instant::now();
        if let Ok(mut buffer) = self.0.lock() {
            let download = buffer.download.get_or_insert_default();
            download.report(progress, observed_at);
            // The group can reject late observations. Its rows must use the same sample.
            let mut progress = progress;
            if let DownloadProgress::TorrentBatch(TorrentBatchProgress::Transfer { group, stats }) =
                &mut progress
                && let Some(latest) = download.torrents.groups.get(*group).and_then(|g| g.stats)
            {
                *stats = latest;
            }
            if let Some(queue) = &mut buffer.queue {
                queue.report(progress);
            }
            buffer.revision = buffer.revision.saturating_add(1);
        }
    }

    pub(crate) fn report_discovery(&self, progress: DiscoveryProgress) {
        if let Ok(mut buffer) = self.0.lock()
            && buffer.discovery != Some(progress)
        {
            buffer.discovery = Some(progress);
            buffer.revision = buffer.revision.saturating_add(1);
        }
    }

    pub(crate) fn report_discovery_catalog(&self, label: String) {
        if let Ok(mut buffer) = self.0.lock() {
            buffer.discovery_catalog = Some(label.into());
            buffer.discovery = Some(DiscoveryProgress::LoadingSources);
            buffer.revision = buffer.revision.saturating_add(1);
        }
    }

    pub(crate) fn snapshot(&self, last_revision: u64) -> Option<ActivitySnapshot> {
        let mut buffer = self.0.try_lock().ok()?;
        if buffer.revision == last_revision {
            return None;
        }
        let mut lines: Vec<String> = buffer.completed.iter().cloned().collect();
        if !buffer.pending.is_empty() {
            lines.push(String::from_utf8_lossy(&buffer.pending).into_owned());
        }
        Some(ActivitySnapshot {
            revision: buffer.revision,
            lines,
            download: buffer.download.clone(),
            queue: buffer.queue.as_mut().and_then(QueueReporter::take_update),
            discovery: buffer.discovery,
            discovery_catalog: buffer.discovery_catalog.clone(),
        })
    }
}

impl Write for ActivityWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut buffer = self
            .0
            .lock()
            .map_err(|_| io::Error::other("Could not update download activity"))?;
        for segment in bytes.split_inclusive(|&byte| byte == b'\n') {
            let line = segment.strip_suffix(b"\n");
            let portion = line.unwrap_or(segment);
            let available = MAX_LINE_BYTES - buffer.pending.len();
            buffer
                .pending
                .extend_from_slice(&portion[..available.min(portion.len())]);
            if line.is_some() {
                let line = String::from_utf8_lossy(&buffer.pending).into_owned();
                buffer.pending.clear();
                buffer.completed.push_back(line);
                if buffer.completed.len() > MAX_LINES {
                    buffer.completed.pop_front();
                }
            }
        }
        buffer.revision = buffer.revision.saturating_add(1);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum DownloadPhase {
    #[default]
    Preparing,
    Transferring,
    Verifying,
    Finalizing,
    Finished,
    Stopped,
    Failed,
}

#[derive(Clone, Default)]
pub(crate) struct DownloadActivity {
    pub(crate) phase: DownloadPhase,
    pub(crate) rows: usize,
    pub(crate) verified: usize,
    pub(crate) skipped: usize,
    pub(crate) review: usize,
    pub(crate) failed: usize,
    pub(crate) current: Option<DownloadRow>,
    pub(crate) last_transfer: Option<usize>,
    pub(crate) history: TransferHistory,
    pub(crate) torrents: TorrentActivity,
    pub(crate) log: Option<Arc<RunLog>>,
    pub(crate) handoff_progress: Option<HandoffProgress>,
    pub(crate) storage_progress: Option<StorageProgress>,
    started: Option<Instant>,
}

#[derive(Clone)]
pub(crate) struct DownloadRow {
    pub(crate) index: usize,
    pub(crate) name: Arc<str>,
    pub(crate) source: Option<Arc<str>>,
    pub(crate) expected_digest: Option<(&'static str, String)>,
    pub(crate) outcome: Option<RowOutcome>,
    pub(crate) bytes: Option<(u64, u64)>,
    pub(crate) rate: Option<TransferRate>,
    pub(crate) torrent_status: Option<TorrentDownloadStatus>,
    torrent_payload: Option<u64>,
}

impl DownloadActivity {
    pub(crate) fn processed(&self) -> usize {
        self.verified + self.skipped + self.review + self.failed
    }

    /// The last row can be visible before the worker emits Finalizing.
    /// Count outcomes for this attempt only. The queue may include earlier runs.
    pub(crate) fn batch_phase(&self) -> DownloadPhase {
        if matches!(
            self.phase,
            DownloadPhase::Preparing | DownloadPhase::Transferring | DownloadPhase::Verifying
        ) && self.storage_progress.is_none()
            && self.rows > 0
            && self.processed() == self.rows
        {
            DownloadPhase::Finalizing
        } else {
            self.phase
        }
    }

    fn report(&mut self, progress: DownloadProgress<'_>, observed_at: Instant) {
        if !matches!(progress, DownloadProgress::Storage(_)) {
            self.storage_progress = None;
        }
        match progress {
            DownloadProgress::Started { rows } => {
                self.rows = rows;
                self.handoff_progress = None;
                self.started = Some(observed_at);
                self.history.start(observed_at);
            }
            DownloadProgress::RowStarted {
                row,
                name,
                source,
                expected_digest,
                ..
            } => {
                self.phase = DownloadPhase::Preparing;
                self.handoff_progress = None;
                self.current = Some(DownloadRow {
                    index: row,
                    name: name.into(),
                    source: source.map(Arc::from),
                    expected_digest: expected_digest
                        .map(|(algorithm, digest)| (algorithm, digest.to_owned())),
                    outcome: None,
                    bytes: None,
                    rate: None,
                    torrent_status: None,
                    torrent_payload: None,
                });
            }
            DownloadProgress::Transferring {
                received,
                total,
                rate,
            } => {
                self.phase = DownloadPhase::Transferring;
                if let Some(row) = &mut self.current {
                    // Torrent member progress includes checked cache bytes
                    // and excludes boundary bytes. Its traffic arrives separately.
                    if row.torrent_payload.is_none() {
                        let previous = row.bytes.map(|(bytes, _)| bytes);
                        self.history.observe(previous, received, observed_at);
                        if previous.is_some_and(|bytes| received > bytes) {
                            self.last_transfer = Some(row.index);
                        }
                    }
                    row.bytes = Some((received, total));
                    row.rate = rate;
                }
            }
            DownloadProgress::TorrentPayload { received } => {
                if let Some(row) = &mut self.current {
                    let previous = row.torrent_payload.replace(received);
                    self.history.observe(previous, received, observed_at);
                    if received > 0 {
                        self.last_transfer = Some(row.index);
                    }
                }
            }
            DownloadProgress::TorrentRowQueued { .. } => {}
            DownloadProgress::Torrent(status) => {
                if let Some(row) = &mut self.current {
                    row.torrent_status = Some(status);
                }
            }
            DownloadProgress::TorrentBatch(event) => {
                self.torrents.report(event, &mut self.history);
                if let TorrentBatchProgress::Transfer { stats, .. } = event
                    && matches!(
                        stats.state,
                        retro_fetcher::application::TorrentBatchState::Downloading
                            | retro_fetcher::application::TorrentBatchState::WaitingForPieces
                    )
                    && stats.observed_at.is_some_and(|at| {
                        observed_at
                            .checked_duration_since(at)
                            .is_some_and(|age| age < transfer_history::FRESH_FOR)
                    })
                {
                    self.phase = DownloadPhase::Transferring;
                }
            }
            DownloadProgress::Verifying => self.phase = DownloadPhase::Verifying,
            DownloadProgress::RowFinished { outcome, detail } => {
                self.history.finish_direct();
                if let Some(row) = &mut self.current {
                    row.outcome = Some(outcome);
                    let log = self
                        .log
                        .get_or_insert_with(|| Arc::new(RunLog::new("Download results")));
                    Arc::make_mut(log).record(outcome.label(), || RunEntry {
                        elapsed: self.started.map_or(Duration::ZERO, |start| start.elapsed()),
                        row: row.index,
                        name: row.name.clone(),
                        source: row.source.clone(),
                        detail: detail.map(display_text),
                    });
                }
                match outcome {
                    RowOutcome::Verified | RowOutcome::AlreadyVerified => self.verified += 1,
                    RowOutcome::Failed => self.failed += 1,
                    RowOutcome::Skipped => self.skipped += 1,
                    RowOutcome::NeedsReview | RowOutcome::Unresolved => self.review += 1,
                    RowOutcome::Pending | RowOutcome::Stopped => {}
                }
            }
            DownloadProgress::Finalizing => {
                self.phase = DownloadPhase::Finalizing;
                self.handoff_progress = None;
            }
            DownloadProgress::Storage(progress) => {
                self.phase = if progress.phase == retro_fetcher::application::StoragePhase::Reusing
                {
                    DownloadPhase::Verifying
                } else {
                    DownloadPhase::Finalizing
                };
                self.handoff_progress = None;
                self.storage_progress = Some(progress);
            }
            DownloadProgress::Handoff(progress) => {
                self.phase = DownloadPhase::Finalizing;
                self.handoff_progress = Some(progress.clone());
            }
            // The worker retains this result separately and checks the saved
            // run again before the GUI may install it. Progress is not readiness.
            DownloadProgress::HandoffQualified(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use retro_fetcher::application::{BatchVerifiedHandoff, HandoffPhase};

    #[test]
    fn batch_shows_finalization_between_last_outcome_and_handoff() {
        // Counts on either side of the final verified row in the #319 live run.
        let mut run = DownloadActivity::default();
        assert!(run.batch_phase() == DownloadPhase::Preparing);
        run.rows = 4_050;
        run.review = 2_105;
        run.verified = 1_944;
        run.phase = DownloadPhase::Verifying;
        assert!(run.batch_phase() == DownloadPhase::Verifying);
        run.report(
            DownloadProgress::RowFinished {
                outcome: RowOutcome::Verified,
                detail: None,
            },
            Instant::now(),
        );
        assert!(run.batch_phase() == DownloadPhase::Finalizing);
        assert!(run.phase == DownloadPhase::Verifying);
        for phase in [
            DownloadPhase::Stopped,
            DownloadPhase::Failed,
            DownloadPhase::Finished,
        ] {
            run.phase = phase;
            assert!(run.batch_phase() == phase);
        }
    }

    #[test]
    fn catalog_progress_changes_are_observable_without_transfer_events() {
        let writer = ActivityWriter::default();
        writer.report_discovery_catalog("Catalog 1 of 2 · Owned A".into());
        let first = writer.snapshot(0).unwrap();
        assert_eq!(
            first.discovery_catalog.as_deref(),
            Some("Catalog 1 of 2 · Owned A")
        );
        writer.report_discovery_catalog("Catalog 2 of 2 · Owned B".into());
        let next = writer.snapshot(first.revision).unwrap();
        assert_eq!(
            next.discovery_catalog.as_deref(),
            Some("Catalog 2 of 2 · Owned B")
        );
        assert!(matches!(
            next.discovery,
            Some(DiscoveryProgress::LoadingSources)
        ));
        assert!(next.download.is_none());
        assert!(next.queue.is_none());
        assert!(writer.snapshot(next.revision).is_none());
    }

    #[test]
    fn torrent_payload_is_separate_from_file_progress_and_later_skips() {
        let mut activity = DownloadActivity::default();
        let now = Instant::now();
        let start = |row| DownloadProgress::RowStarted {
            row,
            origin: None,
            name: "member",
            source: None,
            expected_digest: None,
        };
        let file = |received| DownloadProgress::Transferring {
            received,
            total: 2_922,
            rate: None,
        };
        let payload = |received| DownloadProgress::TorrentPayload { received };
        activity.report(DownloadProgress::Started { rows: 3 }, now);
        activity.report(start(1), now);
        activity.report(payload(0), now);
        activity.report(file(0), now);
        activity.report(payload(33_642), now);
        activity.report(file(2_922), now);
        activity.report(payload(33_642), now);
        assert_eq!(
            activity.current.as_ref().unwrap().bytes,
            Some((2_922, 2_922))
        );
        assert_eq!(activity.history.bytes_received, 33_642);
        activity.report(
            DownloadProgress::RowFinished {
                outcome: RowOutcome::Verified,
                detail: None,
            },
            now,
        );

        activity.report(start(2), now);
        activity.report(payload(0), now);
        activity.report(file(2_922), now);
        activity.report(
            DownloadProgress::RowFinished {
                outcome: RowOutcome::AlreadyVerified,
                detail: None,
            },
            now,
        );
        activity.report(start(3), now);
        activity.report(
            DownloadProgress::RowFinished {
                outcome: RowOutcome::Skipped,
                detail: None,
            },
            now,
        );
        assert_eq!(activity.history.bytes_received, 33_642);
        assert_eq!(activity.last_transfer, Some(1));
        assert_eq!(activity.skipped, 1);
    }

    #[test]
    fn cached_original_checks_do_not_mask_the_next_transfer_or_verification() {
        let now = Instant::now();
        let mut activity = DownloadActivity::default();
        activity.report(DownloadProgress::Started { rows: 1 }, now);
        activity.report(
            DownloadProgress::RowStarted {
                row: 1,
                origin: None,
                name: "owned.bin",
                source: None,
                expected_digest: None,
            },
            now,
        );
        let reuse = StorageProgress {
            phase: retro_fetcher::application::StoragePhase::Reusing,
            completed_files: 0,
            total_files: Some(1),
            bytes_read: 1024,
            total_bytes: Some(4096),
        };
        activity.report(DownloadProgress::Storage(reuse), now);
        assert!(activity.phase == DownloadPhase::Verifying);
        assert_eq!(activity.storage_progress, Some(reuse));
        assert_eq!(activity.history.bytes_received, 0);
        activity.report(
            DownloadProgress::Transferring {
                received: 512,
                total: 4096,
                rate: None,
            },
            now,
        );
        assert!(activity.phase == DownloadPhase::Transferring);
        assert_eq!(activity.storage_progress, None);
        activity.report(DownloadProgress::Storage(reuse), now);
        activity.report(DownloadProgress::Verifying, now);
        assert_eq!(activity.storage_progress, None);
        assert_eq!(activity.verified, 0);
    }

    #[test]
    fn local_finalization_reads_do_not_change_transfer_bytes_or_recorded_outcomes() {
        let now = Instant::now();
        let mut activity = DownloadActivity::default();
        activity.report(DownloadProgress::Started { rows: 4 }, now);
        activity.report(
            DownloadProgress::RowStarted {
                row: 1,
                origin: None,
                name: "owned.bin",
                source: None,
                expected_digest: None,
            },
            now,
        );
        activity.report(
            DownloadProgress::Transferring {
                received: 64,
                total: 64,
                rate: None,
            },
            now,
        );
        activity.report(
            DownloadProgress::RowFinished {
                outcome: RowOutcome::Verified,
                detail: None,
            },
            now,
        );
        let received = activity.history.bytes_received;
        let progress = HandoffProgress {
            phase: HandoffPhase::Finalizing,
            completed_files: 1,
            total_files: Some(1),
            bytes_read: 1024 * 1024,
            total_bytes: Some(1024 * 1024),
            current_path: Some("owned.bin".into()),
        };
        activity.report(DownloadProgress::Handoff(&progress), now);
        let qualified = BatchVerifiedHandoff {
            folder: "owned/verified".into(),
            plan_sha256: "owned-fingerprint".into(),
            catalogs: Vec::new(),
            verified_rows: 1,
            remaining_rows: 3,
            verified_origins: Vec::new(),
        };
        activity.report(DownloadProgress::HandoffQualified(&qualified), now);
        assert_eq!(activity.history.bytes_received, received);
        assert_eq!(
            (
                activity.rows,
                activity.verified,
                activity.failed,
                activity.review
            ),
            (4, 1, 0, 0)
        );
        assert_eq!(activity.handoff_progress, Some(progress.clone()));
        let storage = StorageProgress {
            phase: retro_fetcher::application::StoragePhase::Removing,
            completed_files: 1,
            total_files: Some(2),
            bytes_read: 4 * 1024 * 1024,
            total_bytes: None,
        };
        activity.report(DownloadProgress::Storage(storage), now);
        assert_eq!(activity.storage_progress, Some(storage));
        assert_eq!(activity.handoff_progress, None);
        assert_eq!(activity.history.bytes_received, received);
        assert_eq!(activity.verified, 1);
        assert_eq!(activity.failed, 0);
        activity.report(DownloadProgress::Handoff(&progress), now);
        assert_eq!(activity.storage_progress, None);
        assert_eq!(activity.handoff_progress, Some(progress));
        assert!(
            activity.phase == DownloadPhase::Finalizing,
            "Only the worker completion ends this phase"
        );
        assert_eq!(
            activity.current.unwrap().outcome,
            Some(RowOutcome::Verified)
        );
    }
}
