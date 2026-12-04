use std::collections::VecDeque;
use std::io::{self, Write};
use std::sync::{Arc, Mutex};

use retro_fetcher::application::{DiscoveryProgress, DownloadProgress, RowOutcome, TransferRate};

const MAX_LINES: usize = 120;
const MAX_LINE_BYTES: usize = 1200;
const RATE_HISTORY_SAMPLES: usize = 20;

#[derive(Clone, Default)]
pub(crate) struct ActivityWriter(Arc<Mutex<ActivityBuffer>>);

#[derive(Default)]
struct ActivityBuffer {
    completed: VecDeque<String>,
    pending: Vec<u8>,
    revision: u64,
    download: Option<DownloadActivity>,
    discovery: Option<DiscoveryProgress>,
}

pub(crate) struct ActivitySnapshot {
    pub(crate) revision: u64,
    pub(crate) lines: Vec<String>,
    pub(crate) download: Option<DownloadActivity>,
    pub(crate) discovery: Option<DiscoveryProgress>,
}

impl ActivityWriter {
    pub(crate) fn report_download(&self, progress: DownloadProgress<'_>) {
        if let Ok(mut buffer) = self.0.lock() {
            buffer.download.get_or_insert_default().report(progress);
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

    pub(crate) fn snapshot(&self, last_revision: u64) -> Option<ActivitySnapshot> {
        let buffer = self.0.try_lock().ok()?;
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
            discovery: buffer.discovery,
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
}

#[derive(Clone)]
pub(crate) struct DownloadRow {
    pub(crate) index: usize,
    pub(crate) name: String,
    pub(crate) source: Option<String>,
    pub(crate) expected_digest: Option<(&'static str, String)>,
    pub(crate) outcome: Option<RowOutcome>,
    pub(crate) bytes: Option<(u64, u64)>,
    pub(crate) rate: Option<TransferRate>,
    pub(crate) recent_rates: VecDeque<TransferRate>,
}

impl DownloadActivity {
    pub(crate) fn processed(&self) -> usize {
        self.verified + self.skipped + self.review + self.failed
    }

    fn report(&mut self, progress: DownloadProgress<'_>) {
        match progress {
            DownloadProgress::Started { rows } => self.rows = rows,
            DownloadProgress::RowStarted {
                row,
                name,
                source,
                expected_digest,
            } => {
                self.phase = DownloadPhase::Preparing;
                self.current = Some(DownloadRow {
                    index: row,
                    name: name.to_owned(),
                    source: source.map(str::to_owned),
                    expected_digest: expected_digest
                        .map(|(algorithm, digest)| (algorithm, digest.to_owned())),
                    outcome: None,
                    bytes: None,
                    rate: None,
                    recent_rates: VecDeque::new(),
                });
            }
            DownloadProgress::Transferring {
                received,
                total,
                rate,
            } => {
                self.phase = DownloadPhase::Transferring;
                if let Some(row) = &mut self.current {
                    if row.bytes.is_some_and(|(previous, _)| received < previous) {
                        row.recent_rates.clear();
                    }
                    if let Some(rate) = rate
                        && row.recent_rates.back() != Some(&rate)
                    {
                        if row.recent_rates.len() == RATE_HISTORY_SAMPLES {
                            row.recent_rates.pop_front();
                        }
                        row.recent_rates.push_back(rate);
                    }
                    row.bytes = Some((received, total));
                    row.rate = rate;
                }
            }
            DownloadProgress::Verifying => self.phase = DownloadPhase::Verifying,
            DownloadProgress::RowFinished(outcome) => {
                if let Some(row) = &mut self.current {
                    row.outcome = Some(outcome);
                }
                match outcome {
                    RowOutcome::Verified | RowOutcome::AlreadyVerified => self.verified += 1,
                    RowOutcome::Failed => self.failed += 1,
                    RowOutcome::Skipped => self.skipped += 1,
                    RowOutcome::NeedsReview | RowOutcome::Unresolved => self.review += 1,
                    RowOutcome::Pending | RowOutcome::Stopped => {}
                }
            }
            DownloadProgress::Finalizing => self.phase = DownloadPhase::Finalizing,
        }
    }
}
