use std::collections::BTreeMap;
use std::sync::Arc;

use retro_fetcher::application::{
    RowOutcome, TorrentBatchProgress, TorrentBatchState, TorrentBatchStats,
};

use super::TransferHistory;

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
            TorrentBatchProgress::Transfer { stats, .. } => {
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
                history.observe(
                    Some(group.stats.map_or(0, |stats| stats.downloaded_this_run)),
                    stats.downloaded_this_run,
                );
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
