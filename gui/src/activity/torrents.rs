use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use retro_fetcher::application::{
    RowOutcome, TorrentBatchProgress, TorrentBatchState, TorrentBatchStats,
};

use super::TransferHistory;
use super::transfer_history::FRESH_FOR;

#[derive(Clone, Default)]
pub(crate) struct TorrentActivity {
    pub(crate) groups: Arc<Vec<TorrentGroup>>,
    pub(crate) active_groups: Vec<usize>,
}

#[derive(Clone, Default)]
pub(crate) struct TorrentGroup {
    pub(crate) name: Option<Arc<str>>,
    pub(crate) total: u64,
    pub(crate) stats: Option<TorrentBatchStats>,
    // Only a measured increase in selected file bytes can end a recorded wait.
    pub(crate) resumed_at: Option<Instant>,
    pub(crate) files: Arc<BTreeMap<usize, TorrentMember>>,
    pub(crate) failed: usize,
}

#[derive(Clone)]
pub(crate) struct TorrentMember {
    pub(crate) name: Arc<str>,
    pub(crate) size: u64,
    pub(crate) received: u64,
    pub(crate) outcome: Option<RowOutcome>,
}

impl TorrentGroup {
    pub(crate) fn observation_age(&self, now: Instant) -> Option<Duration> {
        now.checked_duration_since(self.stats?.observed_at?)
    }

    pub(crate) fn has_current_stats(&self, now: Instant) -> bool {
        self.observation_age(now).is_some_and(|age| age < FRESH_FOR)
    }

    pub(crate) fn recently_resumed(&self, now: Instant) -> bool {
        self.resumed_at
            .and_then(|at| now.checked_duration_since(at))
            .is_some_and(|age| age < FRESH_FOR)
    }
}

impl TorrentActivity {
    pub(super) fn report(
        &mut self,
        event: TorrentBatchProgress<'_>,
        history: &mut TransferHistory,
    ) {
        let id = match event {
            TorrentBatchProgress::Queued { group, .. }
            | TorrentBatchProgress::Parent { group, .. }
            | TorrentBatchProgress::Transfer { group, .. }
            | TorrentBatchProgress::Member { group, .. }
            | TorrentBatchProgress::Outcome { group, .. } => group,
        };
        let groups = Arc::make_mut(&mut self.groups);
        if id == groups.len() {
            groups.push(TorrentGroup::default());
        }
        let Some(group) = groups.get_mut(id) else {
            return;
        };
        match event {
            TorrentBatchProgress::Queued {
                index, name, size, ..
            } => {
                group.total = group.total.saturating_add(size);
                Arc::make_mut(&mut group.files).insert(
                    index,
                    TorrentMember {
                        name: Arc::from(name),
                        size,
                        received: 0,
                        outcome: None,
                    },
                );
            }
            TorrentBatchProgress::Parent { name, .. } => group.name = Some(Arc::from(name)),
            TorrentBatchProgress::Transfer { mut stats, .. } => {
                let terminal = matches!(
                    stats.state,
                    TorrentBatchState::Finished
                        | TorrentBatchState::Retry
                        | TorrentBatchState::Stopped
                );
                if let Some(previous) = group.stats
                    && stats.downloaded_this_run < previous.downloaded_this_run
                {
                    if !terminal {
                        return;
                    }
                    stats.downloaded_this_run = previous.downloaded_this_run;
                }
                if let (Some(previous), Some(current)) = (
                    group.stats.and_then(|previous| previous.observed_at),
                    stats.observed_at,
                ) && current < previous
                    && !terminal
                {
                    return;
                }
                if matches!(
                    stats.state,
                    TorrentBatchState::Finished
                        | TorrentBatchState::Retry
                        | TorrentBatchState::Stopped
                ) {
                    self.active_groups.retain(|active| *active != id);
                } else if !self.active_groups.contains(&id) {
                    self.active_groups.push(id);
                }
                if stats.state != TorrentBatchState::Downloading {
                    group.resumed_at = None;
                } else if let Some(previous) = group.stats
                    && previous.state == TorrentBatchState::WaitingForPieces
                    && previous.observed_at.is_some()
                    && stats.received > previous.received
                {
                    group.resumed_at = stats.observed_at;
                }
                history.observe_torrent(id, group.stats, stats);
                group.stats = Some(stats);
            }
            TorrentBatchProgress::Member {
                index, received, ..
            } => {
                if let Some(file) = Arc::make_mut(&mut group.files).get_mut(&index) {
                    file.received = received;
                }
            }
            TorrentBatchProgress::Outcome { index, outcome, .. } => {
                if let Some(file) = Arc::make_mut(&mut group.files).get_mut(&index) {
                    if file.outcome != Some(RowOutcome::Failed) && outcome == RowOutcome::Failed {
                        group.failed += 1;
                    }
                    // One torrent member can supply multiple DAT rows. Keep a
                    // verification failure visible if any of those rows fails.
                    if file.outcome != Some(RowOutcome::Failed) {
                        file.outcome = Some(outcome);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_and_late_observations_do_not_duplicate_physical_traffic() {
        let start = Instant::now();
        let mut history = TransferHistory::default();
        history.start(start);
        let mut activity = TorrentActivity::default();
        activity.report(
            TorrentBatchProgress::Queued {
                group: 0,
                index: 0,
                name: "owned.bin",
                size: 2_000,
            },
            &mut history,
        );
        let initial = TorrentBatchStats {
            state: TorrentBatchState::Downloading,
            observed_at: Some(start),
            received: 0,
            total: 2_000,
            downloaded_this_run: 0,
            down_bytes_per_second: 0,
            up_bytes_per_second: 0,
            connected: 2,
            seeders: 1,
        };
        let fresh = TorrentBatchStats {
            observed_at: Some(start + Duration::from_secs(1)),
            received: 1_000,
            downloaded_this_run: 1_000,
            down_bytes_per_second: 1_000,
            ..initial
        };
        for stats in [initial, fresh, fresh, initial] {
            activity.report(
                TorrentBatchProgress::Transfer { group: 0, stats },
                &mut history,
            );
        }
        activity.report(
            TorrentBatchProgress::Member {
                group: 0,
                index: 0,
                received: 1_000,
            },
            &mut history,
        );
        for _ in 0..3 {
            activity.report(
                TorrentBatchProgress::Outcome {
                    group: 0,
                    index: 0,
                    outcome: RowOutcome::Verified,
                },
                &mut history,
            );
        }
        assert_eq!(history.bytes_received, 1_000);
        assert_eq!(history.peak_bytes_per_second, Some(1_000));
        assert!(activity.groups[0].has_current_stats(start + Duration::from_secs(2)));
        assert!(!activity.groups[0].has_current_stats(start + Duration::from_secs(4)));
        assert_eq!(history.current_rate(start + Duration::from_secs(4)), None);
        assert_eq!(activity.groups[0].stats, Some(fresh));
    }
}
