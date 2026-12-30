//! A presentation of the frozen core run, updated by identified/coalesced deltas.
//!
//! Immutable metadata is shared once. The worker and UI each own compact row
//! states; snapshots move only changed states, never clone the complete list.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use retro_fetcher::application::{
    BatchRowId, BatchRun, CatalogId, DownloadProgress, RecoveryFailure, RowOutcome,
    TorrentBatchProgress, TorrentBatchState, TorrentBatchStats, TorrentDownloadStatus,
    TorrentFailureDiagnostics, TransferRate, WorkspaceStatus,
};

use super::DownloadPhase;
use crate::table_controls::TableSort;

#[derive(Clone, Debug, Eq, PartialEq)]
struct RunIdentity {
    folder: PathBuf,
    fingerprint: Arc<str>,
}

#[derive(Clone)]
pub(crate) struct QueueCatalog {
    pub(crate) id: CatalogId,
    pub(crate) name: Arc<str>,
    pub(crate) version: Option<Arc<str>>,
    pub(crate) components: usize,
}

struct QueueDescriptor {
    origin: BatchRowId,
    catalog: usize,
    name: Arc<str>,
    set: Arc<str>,
    source: Option<Arc<str>>,
    provider: Option<Arc<str>>,
    expected_digest: Option<(&'static str, Arc<str>)>,
    expected_size: Option<u64>,
    transfer_size: Option<u64>,
    search: String,
}

struct QueueMetadata {
    rows: Vec<QueueDescriptor>,
    catalogs: Vec<QueueCatalog>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum QueuePhase {
    #[default]
    Queued,
    Preparing,
    FindingMetadata,
    CheckingFiles,
    WaitingForPeers,
    WaitingForPieces,
    Active,
    Verifying,
    Verified,
    AlreadyVerified,
    Failed,
    Unresolved,
    NeedsReview,
    Skipped,
    NotAttempted,
    Stopped,
}

impl QueuePhase {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Preparing => "Preparing",
            Self::FindingMetadata => "Finding metadata",
            Self::CheckingFiles => "Checking files",
            Self::WaitingForPeers => "Waiting for peers",
            Self::WaitingForPieces => "Waiting for pieces",
            Self::Active => "Downloading",
            Self::Verifying => "Verifying",
            Self::Verified => "Verified",
            Self::AlreadyVerified => "Already verified",
            Self::Failed => "Failed",
            Self::Unresolved => "Unresolved",
            Self::NeedsReview => "Needs review",
            Self::Skipped => "Skipped",
            Self::NotAttempted => "Not attempted",
            Self::Stopped => "Stopped",
        }
    }

    pub(crate) fn shows_output(self) -> bool {
        matches!(self, Self::Verified | Self::AlreadyVerified)
    }

    pub(crate) fn from_torrent(status: TorrentDownloadStatus) -> Self {
        match status {
            TorrentDownloadStatus::FindingMetadata => Self::FindingMetadata,
            TorrentDownloadStatus::CheckingFiles => Self::CheckingFiles,
            TorrentDownloadStatus::Receiving { connected: 0, .. } => Self::WaitingForPeers,
            TorrentDownloadStatus::Receiving {
                waiting_for_pieces: true,
                ..
            } => Self::WaitingForPieces,
            TorrentDownloadStatus::Receiving { .. } => Self::Active,
        }
    }

    pub(crate) fn batch_wait(connected: u32) -> Self {
        if connected == 0 {
            Self::WaitingForPeers
        } else {
            Self::WaitingForPieces
        }
    }

    fn from_outcome(outcome: RowOutcome, running: bool) -> Self {
        match outcome {
            RowOutcome::Pending if running => Self::Queued,
            RowOutcome::Pending => Self::NotAttempted,
            RowOutcome::Verified => Self::Verified,
            RowOutcome::AlreadyVerified => Self::AlreadyVerified,
            RowOutcome::Failed => Self::Failed,
            RowOutcome::Unresolved => Self::Unresolved,
            RowOutcome::NeedsReview => Self::NeedsReview,
            RowOutcome::Skipped => Self::Skipped,
            RowOutcome::Stopped => Self::Stopped,
        }
    }

    fn is_live(self) -> bool {
        matches!(
            self,
            Self::Queued
                | Self::Preparing
                | Self::FindingMetadata
                | Self::CheckingFiles
                | Self::WaitingForPeers
                | Self::WaitingForPieces
                | Self::Active
                | Self::Verifying
        )
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum QueueFilter {
    #[default]
    All,
    Queued,
    Active,
    Verified,
    Failed,
    Unresolved,
    NeedsReview,
    Skipped,
    NotAttempted,
    Stopped,
    Remaining,
}

impl QueueFilter {
    pub(crate) const ALL: [Self; 11] = [
        Self::All,
        Self::Queued,
        Self::Active,
        Self::Verified,
        Self::Failed,
        Self::Unresolved,
        Self::NeedsReview,
        Self::Skipped,
        Self::NotAttempted,
        Self::Stopped,
        Self::Remaining,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::All => "All states",
            Self::Queued => "Queued",
            Self::Active => "Active",
            Self::Verified => "Verified",
            Self::Failed => "Failed",
            Self::Unresolved => "Unresolved",
            Self::NeedsReview => "Needs review",
            Self::Skipped => "Skipped",
            Self::NotAttempted => "Not attempted",
            Self::Stopped => "Stopped",
            Self::Remaining => "Remaining",
        }
    }

    fn matches(self, phase: QueuePhase) -> bool {
        match self {
            Self::All => true,
            Self::Queued => phase == QueuePhase::Queued,
            Self::Active => matches!(
                phase,
                QueuePhase::Preparing
                    | QueuePhase::FindingMetadata
                    | QueuePhase::CheckingFiles
                    | QueuePhase::WaitingForPeers
                    | QueuePhase::WaitingForPieces
                    | QueuePhase::Active
                    | QueuePhase::Verifying
            ),
            Self::Verified => matches!(phase, QueuePhase::Verified | QueuePhase::AlreadyVerified),
            Self::Failed => phase == QueuePhase::Failed,
            Self::Unresolved => phase == QueuePhase::Unresolved,
            Self::NeedsReview => phase == QueuePhase::NeedsReview,
            Self::Skipped => phase == QueuePhase::Skipped,
            Self::NotAttempted => phase == QueuePhase::NotAttempted,
            Self::Stopped => phase == QueuePhase::Stopped,
            Self::Remaining => !matches!(
                phase,
                QueuePhase::Verified | QueuePhase::AlreadyVerified | QueuePhase::Skipped
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct QueueCounts {
    pub(crate) total: usize,
    pub(crate) queued: usize,
    pub(crate) active: usize,
    pub(crate) verifying: usize,
    pub(crate) verified: usize,
    pub(crate) failed: usize,
    pub(crate) unresolved: usize,
    pub(crate) needs_review: usize,
    pub(crate) skipped: usize,
    pub(crate) not_attempted: usize,
    pub(crate) stopped: usize,
}

impl QueueCounts {
    pub(crate) fn transfer_progress(self) -> (usize, usize) {
        (
            self.verified + self.failed,
            self.total
                .saturating_sub(self.unresolved + self.needs_review + self.skipped),
        )
    }

    fn bucket(&mut self, phase: QueuePhase) -> &mut usize {
        match phase {
            QueuePhase::Queued => &mut self.queued,
            QueuePhase::Preparing
            | QueuePhase::FindingMetadata
            | QueuePhase::CheckingFiles
            | QueuePhase::WaitingForPeers
            | QueuePhase::WaitingForPieces
            | QueuePhase::Active => &mut self.active,
            QueuePhase::Verifying => &mut self.verifying,
            QueuePhase::Verified | QueuePhase::AlreadyVerified => &mut self.verified,
            QueuePhase::Failed => &mut self.failed,
            QueuePhase::Unresolved => &mut self.unresolved,
            QueuePhase::NeedsReview => &mut self.needs_review,
            QueuePhase::Skipped => &mut self.skipped,
            QueuePhase::NotAttempted => &mut self.not_attempted,
            QueuePhase::Stopped => &mut self.stopped,
        }
    }

    fn replace(&mut self, before: QueuePhase, after: QueuePhase) {
        if before != after {
            *self.bucket(before) -= 1;
            *self.bucket(after) += 1;
        }
    }
}

#[derive(Clone, Default)]
struct QueueRowState {
    phase: QueuePhase,
    recorded: Option<RowOutcome>,
    bytes: Option<(u64, u64)>,
    rate: Option<TransferRate>,
    detail: Option<Arc<str>>,
    failure_kind: Option<RecoveryFailure>,
    torrent_diagnostics: Option<Arc<TorrentFailureDiagnostics>>,
    transfer: Option<TransferKey>,
}

type TransferKey = (usize, usize);

#[derive(Clone, Copy, Default)]
struct MemberProgress {
    received: u64,
    total: u64,
}

#[derive(Clone, Copy)]
pub(crate) struct QueueRowView<'a> {
    pub(crate) row: usize,
    pub(crate) origin: BatchRowId,
    pub(crate) name: &'a Arc<str>,
    pub(crate) set: &'a Arc<str>,
    pub(crate) catalog: &'a Arc<str>,
    pub(crate) catalog_version: Option<&'a Arc<str>>,
    pub(crate) source: Option<&'a Arc<str>>,
    pub(crate) transfer_size: Option<u64>,
    pub(crate) provider: Option<&'a Arc<str>>,
    pub(crate) expected_digest: Option<(&'static str, &'a str)>,
    pub(crate) phase: QueuePhase,
    pub(crate) bytes: Option<(u64, u64)>,
    pub(crate) rate: Option<TransferRate>,
    pub(crate) detail: Option<&'a Arc<str>>,
    pub(crate) failure_kind: Option<RecoveryFailure>,
    pub(crate) torrent_diagnostics: Option<&'a TorrentFailureDiagnostics>,
    pub(crate) transfer: Option<TransferKey>,
}

impl QueueRowView<'_> {
    pub(crate) fn has_zip_source(self) -> bool {
        self.source
            .and_then(|source| Path::new(source.as_ref()).extension())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"))
    }

    pub(crate) fn size_label(self) -> &'static str {
        if self.phase.shows_output() {
            "Verified output"
        } else if self.has_zip_source() {
            "ZIP source"
        } else {
            "Source file"
        }
    }
}

/// Constructed on the worker from the exact bound run, not the current editor.
#[derive(Clone)]
pub(crate) struct QueueSeed {
    identity: RunIdentity,
    attempt: u64,
    metadata: Arc<QueueMetadata>,
    states: Vec<QueueRowState>,
}

impl QueueSeed {
    pub(crate) fn from_run(
        run: &BatchRun,
        folder: &Path,
        attempt: u64,
        status: Option<&WorkspaceStatus>,
        phase: DownloadPhase,
    ) -> io::Result<Self> {
        let fingerprint = run
            .saved_plan_sha256()
            .ok_or_else(|| io::Error::other("Activity needs the exact saved run fingerprint"))?;
        let reviewed = run.reviewed_rows()?;
        let mut catalogs: Vec<QueueCatalog> = Vec::new();
        let mut catalog_indices = HashMap::new();
        let mut rows = Vec::with_capacity(reviewed.len());
        let mut states = Vec::with_capacity(reviewed.len());
        for row in reviewed {
            if row.row != rows.len() + 1 {
                return Err(io::Error::other("Reviewed component order is inconsistent"));
            }
            let catalog = *catalog_indices
                .entry(row.origin.catalog)
                .or_insert_with(|| {
                    let index = catalogs.len();
                    catalogs.push(QueueCatalog {
                        id: row.origin.catalog,
                        name: display(
                            row.catalog
                                .filter(|name| !name.trim().is_empty())
                                .unwrap_or("Untitled catalog"),
                        ),
                        version: row.catalog_version.map(display),
                        components: 0,
                    });
                    index
                });
            catalogs[catalog].components += 1;
            let expected_digest = row
                .expected_digest()
                .map(|(algorithm, value)| (algorithm, Arc::from(value)));
            let search = format!(
                "{} {} {} {} {} {}",
                row.name,
                row.set,
                catalogs[catalog].name,
                row.catalog_version.unwrap_or_default(),
                row.provider.unwrap_or_default(),
                row.file_path.unwrap_or_default(),
            )
            .to_lowercase();
            rows.push(QueueDescriptor {
                origin: row.origin,
                catalog,
                name: display(row.name),
                set: display(row.set),
                source: row.file_path.map(display),
                provider: row.provider.map(Arc::from),
                expected_digest,
                expected_size: row.size,
                transfer_size: row.transfer_size,
                search,
            });
            states.push(QueueRowState {
                phase: QueuePhase::from_outcome(row.outcome, is_running(phase)),
                recorded: Some(row.outcome),
                bytes: row.transfer_size.map(|total| (0, total)),
                detail: row.detail.map(display),
                ..QueueRowState::default()
            });
        }
        let metadata = Arc::new(QueueMetadata { rows, catalogs });
        if let Some(status) = status {
            apply_status(&metadata, &mut states, status, phase)?;
        }
        Ok(Self {
            identity: RunIdentity {
                folder: folder.to_owned(),
                fingerprint: fingerprint.into(),
            },
            attempt,
            metadata,
            states,
        })
    }
    /// Limit queued presentation to the actual retry selection while retaining
    /// every requested component and its last recorded outcome.
    pub(crate) fn with_selection(mut self, rows: &[usize]) -> io::Result<Self> {
        if rows.is_empty() || rows.iter().any(|&row| row == 0 || row > self.states.len()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Choose retry rows in the exact reviewed run",
            ));
        }
        let selected: std::collections::HashSet<_> = rows.iter().copied().collect();
        for (index, state) in self.states.iter_mut().enumerate() {
            match state.recorded {
                Some(RowOutcome::Pending | RowOutcome::Failed | RowOutcome::Stopped)
                    if selected.contains(&(index + 1)) =>
                {
                    state.phase = QueuePhase::Queued;
                    state.torrent_diagnostics = None;
                    state.detail = None;
                    state.failure_kind = None;
                }
                Some(RowOutcome::Pending) => state.phase = QueuePhase::NotAttempted,
                _ => {}
            }
        }
        Ok(self)
    }
}

const MAX_DISPLAY_BYTES: usize = 2048;

/// Rounding down to a UTF-8 boundary removes at most three bytes. An
/// ellipsis adds three, so a shortened value always reaches this limit.
/// A literal ellipsis at the boundary is ambiguous and gets the same guard.
pub(crate) fn possibly_clipped(text: &str) -> bool {
    text.len() >= MAX_DISPLAY_BYTES && text.ends_with('…')
}

fn display(text: &str) -> Arc<str> {
    if text.len() > MAX_DISPLAY_BYTES {
        format!("{}…", &text[..text.floor_char_boundary(MAX_DISPLAY_BYTES)]).into()
    } else {
        text.into()
    }
}

fn is_running(phase: DownloadPhase) -> bool {
    !matches!(
        phase,
        DownloadPhase::Finished | DownloadPhase::Stopped | DownloadPhase::Failed
    )
}

fn validate_status(metadata: &QueueMetadata, status: &WorkspaceStatus) -> io::Result<()> {
    if metadata.rows.len() != status.rows.len()
        || status.rows.iter().enumerate().any(|(index, row)| {
            row.row != index + 1 || row.origin != Some(metadata.rows[index].origin)
        })
    {
        return Err(io::Error::other(
            "Activity outcomes do not match the exact reviewed run",
        ));
    }
    Ok(())
}

fn apply_status(
    metadata: &QueueMetadata,
    states: &mut [QueueRowState],
    status: &WorkspaceStatus,
    phase: DownloadPhase,
) -> io::Result<()> {
    validate_status(metadata, status)?;
    for (state, row) in states.iter_mut().zip(&status.rows) {
        state.phase = QueuePhase::from_outcome(row.outcome, is_running(phase));
        state.recorded = Some(row.outcome);
        if let Some(total) = row.total_bytes {
            state.bytes = Some((row.bytes_downloaded.unwrap_or(0), total));
        }
        state.rate = None;
        state.failure_kind = row.failure_kind;
        state.torrent_diagnostics = row.torrent_diagnostics.clone().map(Arc::new);
        state.detail = row.detail.as_deref().map(display);
    }
    Ok(())
}

pub(crate) struct QueueUpdate {
    identity: RunIdentity,
    attempt: u64,
    sequence: u64,
    seed: Option<QueueSeed>,
    rows: Vec<(usize, QueueRowState)>,
    members: Vec<(TransferKey, MemberProgress)>,
}

#[derive(Clone, Eq, PartialEq, Ord, PartialOrd)]
struct FailureKey {
    diagnostics: Option<Arc<TorrentFailureDiagnostics>>,
    detail: Arc<str>,
}

impl FailureKey {
    fn from_state(state: &QueueRowState) -> Option<Self> {
        (state.phase == QueuePhase::Failed).then(|| Self {
            diagnostics: state.torrent_diagnostics.clone(),
            detail: state
                .detail
                .clone()
                .unwrap_or_else(|| Arc::from("No failure details were recorded.")),
        })
    }
}

pub(crate) struct QueueFailureGroup {
    pub(crate) count: usize,
    pub(crate) detail: Arc<str>,
    pub(crate) diagnostics: Option<Arc<TorrentFailureDiagnostics>>,
}

/// Updated only for changed outcomes, so opening Diagnostics never scans the run.
#[derive(Default)]
struct FailureGroups(BTreeMap<FailureKey, QueueFailureGroup>);

impl FailureGroups {
    fn add(&mut self, state: &QueueRowState) {
        if let Some(key) = FailureKey::from_state(state) {
            self.0
                .entry(key)
                .or_insert_with(|| QueueFailureGroup {
                    count: 0,
                    detail: state
                        .detail
                        .clone()
                        .unwrap_or_else(|| Arc::from("No failure details were recorded.")),
                    diagnostics: state.torrent_diagnostics.clone(),
                })
                .count += 1;
        }
    }

    fn remove(&mut self, state: &QueueRowState) {
        if let Some(key) = FailureKey::from_state(state)
            && let std::collections::btree_map::Entry::Occupied(mut entry) = self.0.entry(key)
        {
            if entry.get().count == 1 {
                entry.remove();
            } else {
                entry.get_mut().count -= 1;
            }
        }
    }
}

/// Mutable state lives on the UI thread. Filtering is independent of telemetry.
#[derive(Default)]
pub(crate) struct ActivityQueue {
    identity: Option<RunIdentity>,
    expected_attempt: Option<u64>,
    attempt: u64,
    sequence: u64,
    revision: u64,
    metadata: Option<Arc<QueueMetadata>>,
    states: Vec<QueueRowState>,
    members: HashMap<TransferKey, MemberProgress>,
    member_ordinals: HashMap<TransferKey, Vec<usize>>,
    counts: QueueCounts,
    failures: FailureGroups,
    query: String,
    catalog: Option<CatalogId>,
    filter: QueueFilter,
    base_matches: Vec<bool>,
    visible: Visibility,
    sort: Option<TableSort>,
    sorted: RefCell<SortedRows>,
}

/// Only row ordinals are cached. Metadata and operation identities stay owned
/// by the run. Byte ticks do not invalidate text/state ordering.
#[derive(Default)]
struct SortedRows {
    all: Option<Vec<usize>>,
    visible: Option<Vec<usize>>,
    scope: Option<(Vec<usize>, Vec<usize>)>,
}

impl ActivityQueue {
    /// The UI's accepted worker generation fences every subsequent update,
    /// including a delayed seed from another run or a workspace reopened later.
    pub(crate) fn begin_attempt(&mut self, attempt: u64) {
        self.expected_attempt = Some(attempt);
    }

    /// Until this worker's seed arrives, the rows can belong to an earlier run.
    pub(crate) fn awaiting_seed(&self) -> bool {
        self.expected_attempt.is_some_and(|id| id != self.attempt)
    }

    pub(crate) fn replace(&mut self, seed: QueueSeed) {
        self.install(seed);
        self.expected_attempt = None;
    }

    fn install(&mut self, seed: QueueSeed) {
        if self.identity.as_ref() != Some(&seed.identity) {
            self.query.clear();
            self.catalog = None;
            self.filter = QueueFilter::All;
        }
        self.identity = Some(seed.identity);
        self.attempt = seed.attempt;
        self.sequence = 0;
        self.metadata = Some(seed.metadata);
        self.states = seed.states;
        self.members.clear();
        self.member_ordinals.clear();
        *self.sorted.get_mut() = SortedRows::default();
        self.counts = QueueCounts {
            total: self.states.len(),
            ..QueueCounts::default()
        };
        self.failures = FailureGroups::default();
        for (index, state) in self.states.iter().enumerate() {
            *self.counts.bucket(state.phase) += 1;
            self.failures.add(state);
            if let Some(key) = state.transfer {
                self.member_ordinals.entry(key).or_default().push(index + 1);
            }
        }
        self.rebuild_filters();
    }

    pub(crate) fn apply(&mut self, update: QueueUpdate) -> bool {
        if self.expected_attempt != Some(update.attempt) {
            return false;
        }
        if update.attempt == self.attempt && update.sequence <= self.sequence {
            return false;
        }
        if let Some(seed) = update.seed {
            if seed.identity != update.identity || seed.attempt != update.attempt {
                return false;
            }
            self.install(seed);
        }
        if self.identity.as_ref() != Some(&update.identity) || self.attempt != update.attempt {
            return false;
        }
        self.sequence = update.sequence;
        let mut order_changed = HashSet::new();
        let mut visibility_changed = false;
        let changed_members: HashSet<_> = if self.sort.is_some_and(|sort| sort.column == 2) {
            update
                .members
                .iter()
                .filter(|(key, next)| {
                    self.members
                        .get(key)
                        .is_none_or(|old| (old.received, old.total) != (next.received, next.total))
                })
                .map(|(key, _)| *key)
                .collect()
        } else {
            HashSet::new()
        };
        for (index, state) in update.rows {
            let Some(previous) = self.states.get_mut(index) else {
                continue;
            };
            let previous_transfer = previous.transfer;
            let next_transfer = state.transfer;
            let changed_phase = previous.phase != state.phase;
            self.failures.remove(previous);
            self.failures.add(&state);
            if self.sort.is_some_and(|sort| match sort.column {
                1 => changed_phase,
                2 => {
                    changed_phase
                        || previous.bytes != state.bytes
                        || previous.transfer != state.transfer
                }
                _ => false,
            }) {
                order_changed.insert(index + 1);
            }
            visibility_changed |= changed_phase
                && self.base_matches[index]
                && self.filter.matches(previous.phase) != self.filter.matches(state.phase);
            self.counts.replace(previous.phase, state.phase);
            *previous = state;
            if changed_phase {
                self.visible.set(
                    index,
                    self.base_matches[index] && self.filter.matches(previous.phase),
                );
            }
            if previous_transfer != next_transfer {
                let ordinal = index + 1;
                if let Some(key) = previous_transfer
                    && let Some(rows) = self.member_ordinals.get_mut(&key)
                {
                    if let Some(position) = rows.iter().position(|row| *row == ordinal) {
                        rows.swap_remove(position);
                    }
                    if rows.is_empty() {
                        self.member_ordinals.remove(&key);
                    }
                }
                if let Some(key) = next_transfer {
                    self.member_ordinals.entry(key).or_default().push(ordinal);
                }
            }
        }
        self.members.extend(update.members);
        // Member byte deltas identify only their aliases; there is no reason to
        // scan unrelated component states on each progress tick.
        for key in changed_members {
            if let Some(rows) = self.member_ordinals.get(&key) {
                order_changed.extend(rows.iter().copied());
            }
        }
        self.refresh_sorted_changes(&order_changed, visibility_changed);
        self.revision = self.revision.saturating_add(1);
        true
    }

    pub(crate) fn identity(&self) -> Option<(&Path, &str)> {
        self.identity
            .as_ref()
            .map(|identity| (identity.folder.as_path(), identity.fingerprint.as_ref()))
    }

    pub(crate) fn len(&self) -> usize {
        self.states.len()
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.states.is_empty()
    }
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }
    pub(crate) fn counts(&self) -> QueueCounts {
        self.counts
    }
    pub(crate) fn failure_groups(&self) -> impl ExactSizeIterator<Item = &QueueFailureGroup> {
        self.failures.0.values()
    }
    pub(crate) fn visible_len(&self) -> usize {
        self.visible.total
    }
    /// Check filtered run membership independently of sort order and page.
    pub(crate) fn contains_visible(&self, ordinal: usize) -> bool {
        ordinal
            .checked_sub(1)
            .and_then(|index| self.visible.bits.get(index))
            .copied()
            .unwrap_or(false)
    }
    pub(crate) fn query(&self) -> &str {
        &self.query
    }
    pub(crate) fn catalog_filter(&self) -> Option<CatalogId> {
        self.catalog
    }
    pub(crate) fn filter(&self) -> QueueFilter {
        self.filter
    }

    pub(crate) fn sort(&self) -> Option<TableSort> {
        self.sort
    }

    pub(crate) fn set_sort(&mut self, sort: Option<TableSort>) {
        if self.sort != sort {
            self.sort = sort;
            *self.sorted.get_mut() = SortedRows::default();
            self.revision = self.revision.saturating_add(1);
        }
    }

    pub(crate) fn catalogs(&self) -> &[QueueCatalog] {
        self.metadata
            .as_ref()
            .map_or(&[], |metadata| metadata.catalogs.as_slice())
    }

    pub(crate) fn set_query(&mut self, query: &str) {
        let query = query.trim().to_lowercase();
        if self.query != query {
            self.query = query;
            self.rebuild_filters();
        }
    }

    pub(crate) fn set_catalog(&mut self, catalog: Option<CatalogId>) {
        if self.catalog != catalog {
            self.catalog = catalog;
            self.rebuild_filters();
        }
    }

    pub(crate) fn set_filter(&mut self, filter: QueueFilter) {
        if self.filter != filter {
            self.filter = filter;
            self.rebuild_visibility();
        }
    }

    fn rebuild_filters(&mut self) {
        self.base_matches = self.metadata.as_ref().map_or_else(Vec::new, |metadata| {
            metadata
                .rows
                .iter()
                .map(|row| {
                    self.catalog
                        .is_none_or(|catalog| catalog == row.origin.catalog)
                        && (self.query.is_empty() || row.search.contains(&self.query))
                })
                .collect()
        });
        self.rebuild_visibility();
    }

    fn rebuild_visibility(&mut self) {
        self.sorted.get_mut().visible = None;
        self.visible =
            Visibility::new(self.states.iter().enumerate().map(|(index, state)| {
                self.base_matches[index] && self.filter.matches(state.phase)
            }));
        self.revision = self.revision.saturating_add(1);
    }

    pub(crate) fn row(&self, ordinal: usize) -> Option<QueueRowView<'_>> {
        let index = ordinal.checked_sub(1)?;
        let metadata = self.metadata.as_ref()?;
        let descriptor = metadata.rows.get(index)?;
        let state = self.states.get(index)?;
        let catalog = &metadata.catalogs[descriptor.catalog];
        let bytes = if state.phase.shows_output() {
            // Reusing a cached container may emit no component byte events.
            // Completed component size is distinct from measured network bytes.
            descriptor.expected_size.map(|size| (size, size))
        } else {
            state
                .transfer
                .and_then(|key| self.members.get(&key))
                .map(|member| (member.received, member.total))
                .or(state.bytes)
        };
        Some(QueueRowView {
            row: ordinal,
            origin: descriptor.origin,
            name: &descriptor.name,
            set: &descriptor.set,
            catalog: &catalog.name,
            catalog_version: catalog.version.as_ref(),
            source: descriptor.source.as_ref(),
            transfer_size: descriptor.transfer_size,
            provider: descriptor.provider.as_ref(),
            expected_digest: descriptor
                .expected_digest
                .as_ref()
                .map(|(algorithm, value)| (*algorithm, value.as_ref())),
            phase: state.phase,
            bytes,
            rate: state.rate,
            detail: state.detail.as_ref(),
            failure_kind: state.failure_kind,
            torrent_diagnostics: state.torrent_diagnostics.as_deref(),
            transfer: state.transfer,
        })
    }

    pub(crate) fn visible_rows(&self, offset: usize, limit: usize) -> Vec<QueueRowView<'_>> {
        if self.sort.is_some() {
            self.prepare_sorted_visible();
            return self
                .sorted
                .borrow()
                .visible
                .as_ref()
                .into_iter()
                .flatten()
                .skip(offset)
                .take(limit)
                .filter_map(|ordinal| self.row(*ordinal))
                .collect();
        }
        (offset..offset.saturating_add(limit).min(self.visible_len()))
            .filter_map(|rank| {
                self.visible
                    .select(rank)
                    .and_then(|index| self.row(index + 1))
            })
            .collect()
    }

    pub(crate) fn visible_position(&self, ordinal: usize) -> Option<usize> {
        if self.sort.is_some() {
            self.prepare_sorted_visible();
            return self
                .sorted
                .borrow()
                .visible
                .as_ref()?
                .iter()
                .position(|row| *row == ordinal);
        }
        let index = ordinal.checked_sub(1)?;
        if !self.visible.bits.get(index).copied().unwrap_or(false) {
            return None;
        }
        Some(
            self.visible.bits[..index]
                .iter()
                .filter(|visible| **visible)
                .count(),
        )
    }

    /// Sorting only reorders this exact reviewed subset. Search and ordinary
    /// state/catalog filters cannot expand or remove recovery admissions.
    pub(crate) fn scope_rows(
        &self,
        scope: &[usize],
        offset: usize,
        limit: usize,
    ) -> Vec<QueueRowView<'_>> {
        if self.sort.is_none() {
            return scope
                .iter()
                .skip(offset)
                .take(limit)
                .filter_map(|ordinal| self.row(*ordinal))
                .collect();
        }
        self.prepare_sorted_scope(scope);
        self.sorted
            .borrow()
            .scope
            .as_ref()
            .into_iter()
            .flat_map(|(_, order)| order)
            .skip(offset)
            .take(limit)
            .filter_map(|ordinal| self.row(*ordinal))
            .collect()
    }

    pub(crate) fn scope_position(&self, scope: &[usize], ordinal: usize) -> Option<usize> {
        if self.sort.is_none() {
            return scope.iter().position(|row| *row == ordinal);
        }
        self.prepare_sorted_scope(scope);
        self.sorted
            .borrow()
            .scope
            .as_ref()?
            .1
            .iter()
            .position(|row| *row == ordinal)
    }

    fn prepare_sorted_visible(&self) {
        let mut sorted = self.sorted.borrow_mut();
        if sorted.visible.is_some() {
            return;
        }
        if sorted.all.is_none() {
            let mut order: Vec<_> = (1..=self.len()).collect();
            order.sort_unstable_by(|left, right| self.compare_rows(*left, *right));
            sorted.all = Some(order);
        }
        sorted.visible = Some(
            sorted
                .all
                .as_ref()
                .into_iter()
                .flatten()
                .filter(|ordinal| self.visible.bits[**ordinal - 1])
                .copied()
                .collect(),
        );
    }

    fn prepare_sorted_scope(&self, scope: &[usize]) {
        let mut sorted = self.sorted.borrow_mut();
        if sorted
            .scope
            .as_ref()
            .is_some_and(|(previous, _)| previous == scope)
        {
            return;
        }
        let mut order = scope.to_vec();
        order.sort_unstable_by(|left, right| self.compare_rows(*left, *right));
        sorted.scope = Some((scope.to_vec(), order));
    }

    /// Reposition changed ordinals inside existing indexes. A normal byte tick
    /// does one linear compaction/insertion and logarithmic comparisons, rather
    /// than sorting every component again. Bulk phase changes may rebuild order.
    fn refresh_sorted_changes(&mut self, changed: &HashSet<usize>, visibility_changed: bool) {
        if changed.is_empty() && !visibility_changed {
            return;
        }
        let mut sorted = std::mem::take(self.sorted.get_mut());
        if !changed.is_empty() {
            if let Some(order) = sorted.all.as_mut() {
                self.reposition_sorted(order, changed);
            }
            if let Some((_, order)) = sorted.scope.as_mut() {
                self.reposition_sorted(order, changed);
            }
        }
        if sorted.visible.is_some() {
            sorted.visible = sorted.all.as_ref().map(|order| {
                order
                    .iter()
                    .filter(|ordinal| self.visible.bits[**ordinal - 1])
                    .copied()
                    .collect()
            });
        }
        *self.sorted.get_mut() = sorted;
    }

    fn reposition_sorted(&self, order: &mut Vec<usize>, changed: &HashSet<usize>) {
        let moved: Vec<_> = order
            .iter()
            .filter(|ordinal| changed.contains(ordinal))
            .copied()
            .collect();
        if moved.is_empty() {
            return;
        }
        // Avoid quadratic insertion work when a single coalesced update changes
        // a substantial part of the run (for example, a group finishes).
        if moved.len() > 64 || moved.len() > order.len() / 8 {
            order.sort_unstable_by(|a, b| self.compare_rows(*a, *b));
            return;
        }
        order.retain(|ordinal| !changed.contains(ordinal));
        for ordinal in moved {
            let position = order
                .binary_search_by(|other| self.compare_rows(*other, ordinal))
                .unwrap_or_else(|position| position);
            order.insert(position, ordinal);
        }
    }

    fn compare_rows(&self, left: usize, right: usize) -> Ordering {
        let Some(sort) = self.sort else {
            return left.cmp(&right);
        };
        let (Some(a), Some(b)) = (self.row(left), self.row(right)) else {
            return left.cmp(&right);
        };
        let order = match sort.column {
            0 => a.name.cmp(b.name).then_with(|| a.catalog.cmp(b.catalog)),
            1 => phase_order(a.phase).cmp(&phase_order(b.phase)),
            // Received bytes, then component total. Unknown values sort after
            // known numbers ascending; display abbreviations never affect order.
            _ => match (a.bytes, b.bytes) {
                (Some(a), Some(b)) => a.cmp(&b),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            },
        };
        sort.order(order).then_with(|| left.cmp(&right))
    }
}

/// Workflow order, independent of display labels and stable for equal states.
fn phase_order(phase: QueuePhase) -> u8 {
    match phase {
        QueuePhase::Queued => 0,
        QueuePhase::Preparing => 1,
        QueuePhase::FindingMetadata => 2,
        QueuePhase::CheckingFiles => 3,
        QueuePhase::WaitingForPeers | QueuePhase::WaitingForPieces => 4,
        QueuePhase::Active => 5,
        QueuePhase::Verifying => 6,
        QueuePhase::Verified => 7,
        QueuePhase::AlreadyVerified => 8,
        QueuePhase::Failed => 9,
        QueuePhase::Unresolved => 10,
        QueuePhase::NeedsReview => 11,
        QueuePhase::Skipped => 12,
        QueuePhase::NotAttempted => 13,
        QueuePhase::Stopped => 14,
    }
}

/// A rankable visibility index. Status changes touch log(N) counters; obtaining
/// the last page has the same bounded cost as the first page. Rebuilds occur only
/// for explicit search/catalog/filter edits or a newly seeded run.
#[derive(Default)]
struct Visibility {
    bits: Vec<bool>,
    tree: Vec<usize>,
    total: usize,
}

impl Visibility {
    fn new(bits: impl Iterator<Item = bool>) -> Self {
        let bits: Vec<_> = bits.collect();
        let mut tree = vec![0; bits.len() + 1];
        let mut total = 0;
        for (index, &visible) in bits.iter().enumerate() {
            let position = index + 1;
            tree[position] += usize::from(visible);
            total += usize::from(visible);
            let parent = position + position.isolate_lowest_one();
            if parent < tree.len() {
                tree[parent] += tree[position];
            }
        }
        Self { bits, tree, total }
    }

    fn set(&mut self, index: usize, visible: bool) {
        if self.bits[index] == visible {
            return;
        }
        self.bits[index] = visible;
        if visible {
            self.total += 1;
        } else {
            self.total -= 1;
        }
        let mut position = index + 1;
        while position < self.tree.len() {
            if visible {
                self.tree[position] += 1;
            } else {
                self.tree[position] -= 1;
            }
            position += position.isolate_lowest_one();
        }
    }

    fn select(&self, rank: usize) -> Option<usize> {
        if rank >= self.total {
            return None;
        }
        let mut remaining = rank + 1;
        let mut position = 0;
        let mut step = 1usize << self.bits.len().ilog2();
        while step != 0 {
            let next = position + step;
            if next < self.tree.len() && self.tree[next] < remaining {
                position = next;
                remaining -= self.tree[next];
            }
            step >>= 1;
        }
        Some(position)
    }
}

/// Worker-only progress adapter. Core callbacks are serialized; contextual
/// row events become identified deltas before crossing the UI boundary.
pub(super) struct QueueReporter {
    identity: RunIdentity,
    attempt: u64,
    metadata: Arc<QueueMetadata>,
    states: Vec<QueueRowState>,
    seed: Option<QueueSeed>,
    sequence: u64,
    current: Option<usize>,
    dirty: HashMap<usize, QueueRowState>,
    members: HashMap<TransferKey, MemberProgress>,
    dirty_members: HashMap<TransferKey, MemberProgress>,
    groups: HashMap<usize, Vec<usize>>,
    group_phases: HashMap<usize, QueuePhase>,
    member_rows: HashMap<TransferKey, Vec<usize>>,
    finished: std::collections::HashSet<usize>,
}

impl QueueReporter {
    pub(super) fn new(seed: QueueSeed) -> Self {
        Self {
            identity: seed.identity.clone(),
            attempt: seed.attempt,
            metadata: Arc::clone(&seed.metadata),
            states: seed.states.clone(),
            seed: Some(seed),
            sequence: 1,
            current: None,
            dirty: HashMap::new(),
            members: HashMap::new(),
            dirty_members: HashMap::new(),
            groups: HashMap::new(),
            group_phases: HashMap::new(),
            member_rows: HashMap::new(),
            finished: std::collections::HashSet::new(),
        }
    }

    fn row_index(&self, ordinal: usize, origin: Option<BatchRowId>) -> Option<usize> {
        let index = ordinal.checked_sub(1)?;
        self.metadata
            .rows
            .get(index)
            .filter(|row| Some(row.origin) == origin)
            .map(|_| index)
    }

    fn change(&mut self, index: usize, update: impl FnOnce(&mut QueueRowState)) {
        let state = &mut self.states[index];
        update(state);
        self.dirty.insert(index, state.clone());
    }

    fn member(&mut self, key: TransferKey, update: impl FnOnce(&mut MemberProgress)) {
        let member = self.members.entry(key).or_default();
        update(member);
        self.dirty_members.insert(key, *member);
    }

    fn group_phase(&mut self, group: usize, stats: TorrentBatchStats) {
        let phase = match stats.state {
            TorrentBatchState::FindingMetadata => QueuePhase::FindingMetadata,
            TorrentBatchState::CheckingFiles => QueuePhase::CheckingFiles,
            TorrentBatchState::WaitingForPieces => QueuePhase::batch_wait(stats.connected),
            TorrentBatchState::Downloading => QueuePhase::Active,
            // The ordered per-row outcome events decide these states.
            TorrentBatchState::Finished | TorrentBatchState::Retry | TorrentBatchState::Stopped => {
                self.group_phases.remove(&group);
                return;
            }
        };
        // A change in wait reason affects every alias. Other peer and byte ticks do not.
        if self.group_phases.insert(group, phase) == Some(phase) {
            return;
        }
        let Some(rows) = self.groups.get(&group) else {
            return;
        };
        for &row in rows {
            let state = &mut self.states[row];
            if !state.phase.is_live() || state.phase == QueuePhase::Verifying {
                continue;
            }
            let next = if phase == QueuePhase::Active
                && state
                    .transfer
                    .and_then(|key| self.members.get(&key))
                    .is_none_or(|member| member.received == 0)
            {
                QueuePhase::Queued
            } else {
                phase
            };
            if state.phase != next {
                state.phase = next;
                self.dirty.insert(row, state.clone());
            }
        }
    }

    pub(super) fn report(&mut self, event: DownloadProgress<'_>) {
        self.sequence = self.sequence.saturating_add(1);
        match event {
            DownloadProgress::Started { .. } => {}
            DownloadProgress::RowStarted { row, origin, .. } => {
                self.current = self
                    .row_index(row, origin)
                    .filter(|index| !self.finished.contains(index));
                // The core also visits exclusions. Keep their original reason and
                // leave them outside the transfer total until RowFinished arrives.
                if let Some(index) = self.current
                    && !matches!(
                        self.states[index].phase,
                        QueuePhase::Unresolved | QueuePhase::NeedsReview | QueuePhase::Skipped
                    )
                {
                    self.change(index, |state| {
                        state.phase = QueuePhase::Preparing;
                        state.rate = None;
                        state.detail = None;
                        state.failure_kind = None;
                        state.torrent_diagnostics = None;
                    });
                }
            }
            DownloadProgress::Torrent(status) => {
                if let Some(index) = self.current {
                    self.change(index, |state| {
                        if state.transfer.is_none()
                            && state.phase.is_live()
                            && state.phase != QueuePhase::Verifying
                        {
                            state.phase = QueuePhase::from_torrent(status);
                        }
                    });
                }
            }
            DownloadProgress::Transferring {
                received,
                total,
                rate,
            } => {
                if let Some(index) = self.current {
                    self.change(index, |state| {
                        if state.phase.is_live() && state.phase != QueuePhase::Verifying {
                            // A saved offset or delayed byte sample is not a torrent phase change.
                            if matches!(state.phase, QueuePhase::Preparing | QueuePhase::Queued) {
                                state.phase = QueuePhase::Active;
                            }
                            state.bytes = Some((received, total));
                            state.rate = rate;
                        }
                    });
                }
            }
            DownloadProgress::Verifying => {
                if let Some(index) = self.current {
                    self.change(index, |state| {
                        if state.phase.is_live() {
                            state.phase = QueuePhase::Verifying;
                        }
                    });
                }
            }
            DownloadProgress::RowFinished { outcome, detail } => {
                if let Some(index) = self.current.take() {
                    self.finished.insert(index);
                    self.change(index, |state| {
                        state.phase = QueuePhase::from_outcome(outcome, true);
                        state.recorded = Some(outcome);
                        state.rate = None;
                        state.detail = detail.map(display);
                    });
                }
            }
            DownloadProgress::TorrentRowQueued {
                row,
                origin,
                group,
                index,
            } => {
                if let Some(row) = self
                    .row_index(row, origin)
                    .filter(|index| !self.finished.contains(index))
                {
                    let key = (group, index);
                    if self.states[row].transfer != Some(key) {
                        self.groups.entry(group).or_default().push(row);
                        self.member_rows.entry(key).or_default().push(row);
                        self.change(row, |state| {
                            state.transfer = Some(key);
                            state.phase = QueuePhase::Queued;
                            state.torrent_diagnostics = None;
                            state.detail = None;
                            state.failure_kind = None;
                        });
                    }
                }
            }
            DownloadProgress::TorrentBatch(event) => match event {
                TorrentBatchProgress::Queued {
                    group, index, size, ..
                } => {
                    self.member((group, index), |member| member.total = size);
                }
                TorrentBatchProgress::Member {
                    group,
                    index,
                    received,
                } => {
                    let key = (group, index);
                    let first_progress = received > 0
                        && self
                            .members
                            .get(&key)
                            .is_none_or(|member| member.received == 0);
                    self.member(key, |member| member.received = received);
                    if first_progress
                        && self.group_phases.get(&group) == Some(&QueuePhase::Active)
                        && let Some(rows) = self.member_rows.get(&key)
                    {
                        for &row in rows {
                            if self.states[row].phase == QueuePhase::Queued {
                                self.states[row].phase = QueuePhase::Active;
                                self.dirty.insert(row, self.states[row].clone());
                            }
                        }
                    }
                }
                TorrentBatchProgress::Transfer { group, stats } => self.group_phase(group, stats),
                TorrentBatchProgress::Parent { .. } | TorrentBatchProgress::Outcome { .. } => {}
            },
            DownloadProgress::TorrentPayload { .. }
            | DownloadProgress::Finalizing
            | DownloadProgress::Storage(_)
            | DownloadProgress::Handoff(_)
            | DownloadProgress::HandoffQualified(_) => {}
        }
    }

    pub(super) fn reconcile(
        &mut self,
        status: &WorkspaceStatus,
        phase: DownloadPhase,
    ) -> io::Result<()> {
        apply_status(&self.metadata, &mut self.states, status, phase)?;
        self.current = None;
        self.sequence = self.sequence.saturating_add(1);
        for (index, state) in self.states.iter().enumerate() {
            self.dirty.insert(index, state.clone());
        }
        Ok(())
    }

    /// End presentation when receipts could not be read. Preserve recorded
    /// outcomes; an interrupted live row is never promoted to Verified or Failed.
    pub(super) fn finish(&mut self, phase: DownloadPhase) {
        if is_running(phase) {
            return;
        }
        self.current = None;
        self.sequence = self.sequence.saturating_add(1);
        for (index, state) in self.states.iter_mut().enumerate() {
            if !state.phase.is_live() {
                continue;
            }
            state.phase = match state.recorded {
                Some(outcome) if outcome != RowOutcome::Pending => {
                    QueuePhase::from_outcome(outcome, false)
                }
                _ if state.phase == QueuePhase::Queued => QueuePhase::NotAttempted,
                _ => QueuePhase::Stopped,
            };
            state.rate = None;
            state.detail = Some(display(
                "The run ended before a new recorded outcome could be read. Review the run error before retrying.",
            ));
            self.dirty.insert(index, state.clone());
        }
    }

    pub(super) fn take_update(&mut self) -> Option<QueueUpdate> {
        if self.seed.is_none() && self.dirty.is_empty() && self.dirty_members.is_empty() {
            return None;
        }
        Some(QueueUpdate {
            identity: self.identity.clone(),
            attempt: self.attempt,
            sequence: self.sequence,
            seed: self.seed.take(),
            rows: self.dirty.drain().collect(),
            members: self.dirty_members.drain().collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use retro_fetcher::application::WorkspaceRow;

    fn seed(count: usize, attempt: u64) -> QueueSeed {
        let catalogs = vec![
            QueueCatalog {
                id: "11".repeat(32).parse().unwrap(),
                name: "Same catalog".into(),
                version: Some("one".into()),
                components: count.div_ceil(2),
            },
            QueueCatalog {
                id: "22".repeat(32).parse().unwrap(),
                name: "Same catalog".into(),
                version: Some("two".into()),
                components: count / 2,
            },
        ];
        let rows = (0..count)
            .map(|index| {
                let catalog = index % 2;
                QueueDescriptor {
                    origin: BatchRowId {
                        catalog: catalogs[catalog].id,
                        row: index / 2,
                    },
                    catalog,
                    name: format!("component-{index:06}.bin").into(),
                    set: "Owned set".into(),
                    source: Some("shared.zip".into()),
                    provider: Some("BitTorrent".into()),
                    expected_digest: Some(("MD5", "900150983cd24fb0d6963f7d28e17f72".into())),
                    expected_size: Some(3),
                    transfer_size: None,
                    search: format!("component-{index:06}.bin owned set same catalog shared.zip"),
                }
            })
            .collect();
        QueueSeed {
            identity: RunIdentity {
                folder: PathBuf::from("owned-workspace"),
                fingerprint: "33".repeat(32).into(),
            },
            attempt,
            metadata: Arc::new(QueueMetadata { rows, catalogs }),
            states: vec![
                QueueRowState {
                    recorded: Some(RowOutcome::Pending),
                    ..QueueRowState::default()
                };
                count
            ],
        }
    }

    fn start(reporter: &mut QueueReporter, ordinal: usize) {
        let origin = reporter.metadata.rows[ordinal - 1].origin;
        reporter.report(DownloadProgress::RowStarted {
            row: ordinal,
            origin: Some(origin),
            name: "component.bin",
            source: Some("shared.zip"),
            expected_digest: None,
        });
    }

    fn deliver(reporter: &mut QueueReporter, queue: &mut ActivityQueue) {
        if let Some(update) = reporter.take_update() {
            assert!(queue.apply(update));
        }
    }

    fn stats(received: u64) -> TorrentBatchStats {
        TorrentBatchStats {
            state: TorrentBatchState::Downloading,
            observed_at: Some(std::time::Instant::now()),
            received,
            total: 100,
            downloaded_this_run: received,
            down_bytes_per_second: 10,
            up_bytes_per_second: 0,
            connected: 3,
            seeders: 1,
        }
    }

    #[test]
    fn single_torrent_phases_survive_byte_updates_and_end_at_verification() {
        let mut reporter = QueueReporter::new(seed(2, 1));
        let mut queue = ActivityQueue::default();
        queue.begin_attempt(1);
        deliver(&mut reporter, &mut queue);
        queue.set_filter(QueueFilter::Active);
        start(&mut reporter, 1);
        let receiving = |connected, waiting_for_pieces| TorrentDownloadStatus::Receiving {
            connected,
            waiting_for_pieces,
            seeders: 0,
            connecting: 0,
        };
        for (status, label) in [
            (TorrentDownloadStatus::FindingMetadata, "Finding metadata"),
            (TorrentDownloadStatus::CheckingFiles, "Checking files"),
            (receiving(0, true), "Waiting for peers"),
            (receiving(1, false), "Downloading"),
            (receiving(1, true), "Waiting for pieces"),
            (receiving(1, false), "Downloading"),
        ] {
            reporter.report(DownloadProgress::Torrent(status));
            if status != TorrentDownloadStatus::FindingMetadata {
                reporter.report(DownloadProgress::Transferring {
                    received: 1,
                    total: 3,
                    rate: None,
                });
            }
            deliver(&mut reporter, &mut queue);
            assert_eq!(queue.row(1).unwrap().phase.label(), label);
            assert_eq!(queue.row(2).unwrap().phase, QueuePhase::Queued);
            assert_eq!(queue.counts().active, 1);
            assert_eq!(queue.visible_len(), 1);
        }
        assert_eq!(queue.row(1).unwrap().bytes, Some((1, 3)));
        reporter.report(DownloadProgress::Verifying);
        reporter.report(DownloadProgress::Torrent(receiving(0, true)));
        reporter.report(DownloadProgress::Transferring {
            received: 2,
            total: 3,
            rate: None,
        });
        deliver(&mut reporter, &mut queue);
        assert_eq!(queue.row(1).unwrap().phase, QueuePhase::Verifying);
        reporter.report(DownloadProgress::RowFinished {
            outcome: RowOutcome::Verified,
            detail: None,
        });
        reporter.report(DownloadProgress::Torrent(receiving(1, true)));
        deliver(&mut reporter, &mut queue);
        assert_eq!(queue.row(1).unwrap().phase, QueuePhase::Verified);
        assert_eq!(queue.visible_len(), 0);
    }

    #[test]
    fn batch_wait_changes_only_when_the_reason_changes() {
        let writer = super::super::ActivityWriter::default();
        let initial = seed(2, 1);
        let origins = initial
            .metadata
            .rows
            .iter()
            .map(|row| row.origin)
            .collect::<Vec<_>>();
        writer.seed_queue(initial);
        for (index, origin) in origins.into_iter().enumerate() {
            writer.report_download(DownloadProgress::TorrentRowQueued {
                row: index + 1,
                origin: Some(origin),
                group: 0,
                index: 7,
            });
        }
        let mut queue = ActivityQueue::default();
        queue.begin_attempt(1);
        let wait = |connected, observed_at| {
            writer.report_download(DownloadProgress::TorrentBatch(
                TorrentBatchProgress::Transfer {
                    group: 0,
                    stats: TorrentBatchStats {
                        state: TorrentBatchState::WaitingForPieces,
                        observed_at: Some(observed_at),
                        connected,
                        seeders: 0,
                        ..stats(0)
                    },
                },
            ));
            writer.snapshot(0).unwrap().queue
        };
        let now = std::time::Instant::now();
        for (connected, label) in [
            (0, "Waiting for peers"),
            (2, "Waiting for pieces"),
            (0, "Waiting for peers"),
        ] {
            assert!(queue.apply(wait(connected, now).unwrap()));
            for row in 1..=2 {
                assert_eq!(queue.row(row).unwrap().phase.label(), label);
            }
            assert_eq!(queue.counts().active, 2);
            assert!(wait(connected * 2, now).is_none());
        }
        // A late sample rejected by the group must not change its rows.
        assert!(wait(1, now - std::time::Duration::from_millis(1)).is_none());
    }

    #[test]
    fn torrent_initialization_does_not_claim_component_downloads() {
        let mut reporter = QueueReporter::new(seed(2, 1));
        let mut queue = ActivityQueue::default();
        queue.begin_attempt(1);
        deliver(&mut reporter, &mut queue);
        for row in 1..=2 {
            let origin = reporter.metadata.rows[row - 1].origin;
            reporter.report(DownloadProgress::TorrentRowQueued {
                row,
                origin: Some(origin),
                group: 0,
                index: row,
            });
        }
        for (state, expected) in [
            (TorrentBatchState::FindingMetadata, "Finding metadata"),
            (TorrentBatchState::CheckingFiles, "Checking files"),
            (TorrentBatchState::WaitingForPieces, "Waiting for pieces"),
        ] {
            reporter.report(DownloadProgress::TorrentBatch(
                TorrentBatchProgress::Transfer {
                    group: 0,
                    stats: TorrentBatchStats { state, ..stats(0) },
                },
            ));
            deliver(&mut reporter, &mut queue);
            assert_eq!(queue.row(1).unwrap().phase.label(), expected);
            assert_eq!(queue.row(2).unwrap().phase.label(), expected);
        }
        reporter.report(DownloadProgress::TorrentBatch(
            TorrentBatchProgress::Transfer {
                group: 0,
                stats: stats(10),
            },
        ));
        reporter.report(DownloadProgress::TorrentBatch(
            TorrentBatchProgress::Member {
                group: 0,
                index: 1,
                received: 10,
            },
        ));
        deliver(&mut reporter, &mut queue);
        assert_eq!(queue.row(1).unwrap().phase.label(), "Downloading");
        assert_eq!(queue.row(2).unwrap().phase.label(), "Queued");
    }

    #[test]
    fn unresolved_catalog_rows_do_not_advance_transfer_progress() {
        let mut counts = QueueCounts {
            total: 4050,
            unresolved: 2099,
            needs_review: 6,
            queued: 1945,
            ..QueueCounts::default()
        };
        assert_eq!(counts.transfer_progress(), (0, 1945));
        counts.queued = 0;
        counts.verified = 239;
        counts.failed = 1706;
        assert_eq!(counts.transfer_progress(), (1945, 1945));
        assert_eq!(counts.verified, 239);
    }

    #[test]
    fn repeated_failures_are_grouped_without_inventing_legacy_torrent_identity() {
        let mut initial = seed(1_000, 1);
        for state in &mut initial.states {
            state.phase = QueuePhase::Failed;
            state.detail = Some(Arc::from("Transfer made no further progress"));
        }
        let mut queue = ActivityQueue::default();
        queue.replace(initial);
        let groups: Vec<_> = queue.failure_groups().collect();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].count, 1_000);
        assert!(groups[0].diagnostics.is_none());

        let mut reporter = QueueReporter::new(seed(1, 2));
        let mut state = queue.states[0].clone();
        state.torrent_diagnostics = Some(Arc::new(TorrentFailureDiagnostics {
            info_hash: "aa".repeat(20),
            phase: TorrentBatchState::WaitingForPieces,
            elapsed_ms: 130_000,
            no_progress_ms: Some(120_000),
            connected_peers: Some(3),
            seeders: Some(1),
            received_bytes: Some(42),
            verified_member_bytes: 20,
            selected_member_bytes: 100,
            selected_members: 2,
            unfinished_members: 1,
        }));
        reporter.states[0] = state;
        queue.begin_attempt(2);
        deliver(&mut reporter, &mut queue);
        // A delta replaces the seeded state, and repeating it never doubles the count.
        reporter.change(0, |_| {});
        reporter.sequence += 1;
        deliver(&mut reporter, &mut queue);
        assert_eq!(queue.failure_groups().next().unwrap().count, 1);
        assert_eq!(
            queue
                .row(1)
                .unwrap()
                .torrent_diagnostics
                .unwrap()
                .received_bytes,
            Some(42)
        );
        reporter.change(0, |state| state.phase = QueuePhase::Verified);
        reporter.sequence += 1;
        deliver(&mut reporter, &mut queue);
        assert_eq!(queue.failure_groups().len(), 0);
    }

    #[test]
    fn failure_groups_keep_retry_observations_and_their_representatives_separate() {
        let diagnostic = |received| {
            Arc::new(TorrentFailureDiagnostics {
                info_hash: "aa".repeat(20),
                phase: TorrentBatchState::WaitingForPieces,
                elapsed_ms: 130_000,
                no_progress_ms: Some(120_000),
                connected_peers: Some(3),
                seeders: Some(1),
                received_bytes: Some(received),
                verified_member_bytes: 20,
                selected_member_bytes: 100,
                selected_members: 2,
                unfinished_members: 1,
            })
        };
        let mut initial = seed(3, 1);
        for (index, state) in initial.states.iter_mut().enumerate() {
            state.phase = QueuePhase::Failed;
            state.recorded = Some(RowOutcome::Failed);
            state.detail = Some(Arc::from("No additional verified progress"));
            state.torrent_diagnostics = Some(diagnostic(if index < 2 { 42 } else { 99 }));
        }
        let retry = initial.clone().with_selection(&[1]).unwrap();
        assert_eq!(retry.states[0].phase, QueuePhase::Queued);
        assert!(retry.states[0].torrent_diagnostics.is_none());
        assert!(retry.states[0].detail.is_none());
        assert_eq!(
            retry.states[2]
                .torrent_diagnostics
                .as_ref()
                .unwrap()
                .received_bytes,
            Some(99)
        );

        let mut reporter = QueueReporter::new(initial);
        let mut queue = ActivityQueue::default();
        queue.begin_attempt(1);
        deliver(&mut reporter, &mut queue);
        assert_eq!(queue.failure_groups().len(), 2);
        reporter.change(0, |state| state.phase = QueuePhase::Verified);
        reporter.sequence += 1;
        deliver(&mut reporter, &mut queue);
        assert!(queue.failure_groups().all(|group| group.count == 1));
        reporter.change(1, |state| state.phase = QueuePhase::Verified);
        reporter.sequence += 1;
        deliver(&mut reporter, &mut queue);
        let remaining = queue.failure_groups().next().unwrap();
        assert_eq!(queue.failure_groups().len(), 1);
        assert_eq!(
            remaining.diagnostics.as_ref().unwrap().received_bytes,
            Some(99)
        );
    }

    #[test]
    fn row_identity_survives_progress_and_filters_with_out_of_order_delivery() {
        let seed = seed(4, 1);
        let catalog = seed.metadata.catalogs[0].id;
        let mut reporter = QueueReporter::new(seed);
        let mut queue = ActivityQueue::default();
        queue.begin_attempt(1);
        deliver(&mut reporter, &mut queue);
        queue.set_query("COMPONENT");
        queue.set_catalog(Some(catalog));
        queue.set_filter(QueueFilter::Active);
        start(&mut reporter, 1);
        reporter.report(DownloadProgress::Transferring {
            received: 10,
            total: 100,
            rate: None,
        });
        let old = reporter.take_update().unwrap();
        reporter.report(DownloadProgress::Verifying);
        deliver(&mut reporter, &mut queue);
        assert_eq!(queue.visible_rows(0, 200)[0].row, 1);
        assert!(queue.contains_visible(1));
        assert!(!queue.contains_visible(0));
        assert!(!queue.contains_visible(2));
        assert!(!queue.contains_visible(5));
        assert_eq!(queue.row(1).unwrap().phase, QueuePhase::Verifying);
        assert!(!queue.apply(old));
        reporter.report(DownloadProgress::RowFinished {
            outcome: RowOutcome::Failed,
            detail: Some("Mismatch"),
        });
        deliver(&mut reporter, &mut queue);
        assert_eq!(queue.visible_len(), 0);
        assert!(!queue.contains_visible(1));
        queue.set_filter(QueueFilter::Failed);
        assert!(queue.contains_visible(1));
        assert_eq!(queue.visible_rows(0, 200)[0].row, 1);
        assert_eq!(queue.counts().failed, 1);
        assert_eq!(queue.query(), "component");
        assert_eq!(queue.catalog_filter(), Some(catalog));
        let origin = queue.row(1).unwrap().origin;
        start(&mut reporter, 1); // A duplicate late contextual start cannot regress a terminal row.
        reporter.report(DownloadProgress::Transferring {
            received: 90,
            total: 100,
            rate: None,
        });
        deliver(&mut reporter, &mut queue);
        assert_eq!(queue.row(1).unwrap().origin, origin);
        assert_eq!(queue.row(1).unwrap().phase, QueuePhase::Failed);
    }

    #[test]
    fn reopening_or_new_attempt_rejects_old_writer_and_preserves_same_run_filters() {
        let first = seed(4, 5);
        let mut reporter = QueueReporter::new(first.clone());
        let mut queue = ActivityQueue::default();
        queue.begin_attempt(5);
        deliver(&mut reporter, &mut queue);
        queue.set_query("component-000002");
        queue.set_filter(QueueFilter::Remaining);
        start(&mut reporter, 1);
        let stale = reporter.take_update().unwrap();
        let mut reopened = first.clone();
        reopened.attempt = 0;
        queue.replace(reopened);
        assert!(!queue.apply(stale));
        assert_eq!(queue.query(), "component-000002");
        assert_eq!(queue.filter(), QueueFilter::Remaining);

        queue.begin_attempt(6);
        let mut next_seed = first;
        next_seed.attempt = 6;
        let mut next = QueueReporter::new(next_seed);
        deliver(&mut next, &mut queue);
        assert_eq!(queue.visible_rows(0, 200)[0].row, 3);
        assert_eq!(queue.query(), "component-000002");
        start(&mut reporter, 2);
        let old_seedless = reporter.take_update().unwrap();
        assert!(!queue.apply(old_seedless));

        let mut different = seed(4, 7);
        different.identity.folder = PathBuf::from("different-workspace");
        queue.begin_attempt(7);
        let mut other = QueueReporter::new(different);
        deliver(&mut other, &mut queue);
        assert_eq!(queue.query(), "");
        assert_eq!(queue.filter(), QueueFilter::All);
    }

    #[test]
    fn shared_member_progress_has_one_delta_and_independent_component_results() {
        let mut reporter = QueueReporter::new(seed(2, 1));
        let mut queue = ActivityQueue::default();
        queue.begin_attempt(1);
        deliver(&mut reporter, &mut queue);
        reporter.report(DownloadProgress::TorrentBatch(
            TorrentBatchProgress::Queued {
                group: 0,
                index: 7,
                name: "shared.zip",
                size: 100,
            },
        ));
        for row in 1..=2 {
            let origin = reporter.metadata.rows[row - 1].origin;
            reporter.report(DownloadProgress::TorrentRowQueued {
                row,
                origin: Some(origin),
                group: 0,
                index: 7,
            });
        }
        reporter.report(DownloadProgress::TorrentBatch(
            TorrentBatchProgress::Transfer {
                group: 0,
                stats: stats(10),
            },
        ));
        reporter.report(DownloadProgress::TorrentBatch(
            TorrentBatchProgress::Member {
                group: 0,
                index: 7,
                received: 10,
            },
        ));
        deliver(&mut reporter, &mut queue);
        assert_eq!(queue.counts().active, 2);
        for received in [20, 30, 40] {
            reporter.report(DownloadProgress::TorrentBatch(
                TorrentBatchProgress::Member {
                    group: 0,
                    index: 7,
                    received,
                },
            ));
        }
        let update = reporter.take_update().unwrap();
        assert!(
            update.rows.is_empty(),
            "byte ticks must not fan out over component aliases"
        );
        assert_eq!(update.members.len(), 1);
        assert!(queue.apply(update));
        assert_eq!(queue.row(1).unwrap().bytes, Some((40, 100)));
        assert_eq!(queue.row(2).unwrap().bytes, Some((40, 100)));
        start(&mut reporter, 1);
        reporter.report(DownloadProgress::Verifying);
        reporter.report(DownloadProgress::RowFinished {
            outcome: RowOutcome::Verified,
            detail: None,
        });
        start(&mut reporter, 2);
        reporter.report(DownloadProgress::Verifying);
        reporter.report(DownloadProgress::RowFinished {
            outcome: RowOutcome::Failed,
            detail: Some("Other DAT checksum"),
        });
        deliver(&mut reporter, &mut queue);
        assert_eq!(queue.row(1).unwrap().phase, QueuePhase::Verified);
        assert_eq!(queue.row(2).unwrap().phase, QueuePhase::Failed);
        assert_eq!(queue.row(1).unwrap().bytes, Some((3, 3)));
        assert_eq!(queue.row(1).unwrap().size_label(), "Verified output");
        assert_eq!(queue.row(2).unwrap().bytes, Some((40, 100)));
        assert_eq!(queue.row(2).unwrap().size_label(), "ZIP source");
        assert_eq!(queue.counts().verified, 1);
        assert_eq!(queue.counts().failed, 1);
    }

    #[test]
    fn final_status_keeps_unresolved_unattempted_and_stopped_distinct() {
        let seed = seed(5, 1);
        let status = WorkspaceStatus {
            rows: seed
                .metadata
                .rows
                .iter()
                .enumerate()
                .map(|(index, row)| WorkspaceRow {
                    row: index + 1,
                    origin: Some(row.origin),
                    outcome: [
                        RowOutcome::AlreadyVerified,
                        RowOutcome::Failed,
                        RowOutcome::Unresolved,
                        RowOutcome::Pending,
                        RowOutcome::Stopped,
                    ][index],
                    bytes_downloaded: None,
                    total_bytes: None,
                    failure_kind: None,
                    torrent_diagnostics: None,
                    detail: None,
                })
                .collect(),
        };
        let mut reporter = QueueReporter::new(seed);
        let mut queue = ActivityQueue::default();
        queue.begin_attempt(1);
        deliver(&mut reporter, &mut queue);
        reporter.reconcile(&status, DownloadPhase::Stopped).unwrap();
        deliver(&mut reporter, &mut queue);
        assert_eq!(queue.len(), 5);
        assert_eq!(queue.counts().verified, 1);
        assert_eq!(queue.counts().failed, 1);
        assert_eq!(queue.counts().unresolved, 1);
        assert_eq!(queue.counts().not_attempted, 1);
        assert_eq!(queue.counts().stopped, 1);
        queue.set_filter(QueueFilter::Failed);
        assert_eq!(
            queue
                .visible_rows(0, 200)
                .iter()
                .map(|row| row.row)
                .collect::<Vec<_>>(),
            [2]
        );
        let mut wrong = status;
        wrong.rows[2].origin = wrong.rows[1].origin;
        assert!(reporter.reconcile(&wrong, DownloadPhase::Finished).is_err());
        assert!(
            reporter.take_update().is_none(),
            "invalid identities must not partly update rows"
        );
    }

    #[test]
    fn unread_receipts_do_not_invent_failure_or_success_and_clear_live_phases() {
        let mut initial = seed(3, 1);
        initial.states[0].phase = QueuePhase::AlreadyVerified;
        initial.states[0].recorded = Some(RowOutcome::AlreadyVerified);
        let mut reporter = QueueReporter::new(initial);
        let mut queue = ActivityQueue::default();
        queue.begin_attempt(1);
        deliver(&mut reporter, &mut queue);
        start(&mut reporter, 1);
        start(&mut reporter, 2);
        reporter.finish(DownloadPhase::Failed);
        deliver(&mut reporter, &mut queue);
        assert_eq!(queue.row(1).unwrap().phase, QueuePhase::AlreadyVerified);
        assert_eq!(queue.row(2).unwrap().phase, QueuePhase::Stopped);
        assert_eq!(queue.row(3).unwrap().phase, QueuePhase::NotAttempted);
        assert_eq!(queue.counts().failed, 0);
        assert_eq!(
            queue.counts().queued + queue.counts().active + queue.counts().verifying,
            0
        );
    }

    #[test]
    fn sixty_thousand_rows_page_at_the_end_and_coalesce_a_single_dirty_row() {
        let mut reporter = QueueReporter::new(seed(60_000, 1));
        let mut queue = ActivityQueue::default();
        queue.begin_attempt(1);
        deliver(&mut reporter, &mut queue);
        assert_eq!(queue.visible_rows(59_800, 200).len(), 200);
        assert_eq!(queue.visible_rows(59_800, 200)[199].row, 60_000);
        let catalog = queue.catalogs()[1].id;
        queue.set_catalog(Some(catalog));
        assert_eq!(queue.visible_len(), 30_000);
        assert_eq!(queue.visible_rows(29_999, 1)[0].row, 60_000);
        start(&mut reporter, 60_000);
        for received in 0..100 {
            reporter.report(DownloadProgress::Transferring {
                received,
                total: 100,
                rate: None,
            });
        }
        let update = reporter.take_update().unwrap();
        assert!(update.seed.is_none());
        assert_eq!(update.rows.len(), 1);
        assert!(queue.apply(update));
        queue.set_filter(QueueFilter::Active);
        assert_eq!(queue.visible_len(), 1);
        assert_eq!(queue.visible_rows(0, 200)[0].row, 60_000);
        reporter.report(DownloadProgress::RowFinished {
            outcome: RowOutcome::Verified,
            detail: None,
        });
        deliver(&mut reporter, &mut queue);
        assert_eq!(queue.visible_len(), 0);
        queue.set_filter(QueueFilter::Verified);
        assert_eq!(queue.visible_rows(0, 200)[0].row, 60_000);
    }
    #[test]
    fn shared_component_aliases_do_not_multiply_measured_download_bytes() {
        let writer = super::super::ActivityWriter::default();
        writer.seed_queue(seed(2, 1));
        writer.report_download(DownloadProgress::Started { rows: 2 });
        writer.report_download(DownloadProgress::TorrentBatch(
            TorrentBatchProgress::Queued {
                group: 0,
                index: 7,
                name: "shared.zip",
                size: 100,
            },
        ));
        for received in [0, 10, 40] {
            writer.report_download(DownloadProgress::TorrentBatch(
                TorrentBatchProgress::Transfer {
                    group: 0,
                    stats: stats(received),
                },
            ));
            writer.report_download(DownloadProgress::TorrentBatch(
                TorrentBatchProgress::Member {
                    group: 0,
                    index: 7,
                    received,
                },
            ));
        }
        let snapshot = writer.snapshot(0).unwrap();
        assert_eq!(snapshot.download.unwrap().history.bytes_received, 40);
        assert_eq!(snapshot.queue.unwrap().members.len(), 1);
    }
    #[test]
    fn subset_retry_queues_only_selected_rows_and_keeps_other_pending_rows_unattempted() {
        let mut initial = seed(5, 2);
        initial.states[1].recorded = Some(RowOutcome::Failed);
        initial.states[1].phase = QueuePhase::Failed;
        initial.states[2].recorded = Some(RowOutcome::Unresolved);
        initial.states[2].phase = QueuePhase::Unresolved;
        initial.states[3].recorded = Some(RowOutcome::AlreadyVerified);
        initial.states[3].phase = QueuePhase::AlreadyVerified;
        assert!(initial.clone().with_selection(&[]).is_err());
        assert!(initial.clone().with_selection(&[0]).is_err());
        assert!(initial.clone().with_selection(&[6]).is_err());
        let selected = initial.with_selection(&[2, 5]).unwrap();
        let mut queue = ActivityQueue::default();
        queue.replace(selected);
        assert_eq!(queue.row(1).unwrap().phase, QueuePhase::NotAttempted);
        assert_eq!(queue.row(2).unwrap().phase, QueuePhase::Queued);
        assert_eq!(queue.row(3).unwrap().phase, QueuePhase::Unresolved);
        assert_eq!(queue.row(4).unwrap().phase, QueuePhase::AlreadyVerified);
        assert_eq!(queue.row(5).unwrap().phase, QueuePhase::Queued);
        assert_eq!(queue.counts().queued, 2);
        assert_eq!(queue.counts().not_attempted, 1);
    }
    #[test]
    fn cached_verified_aliases_display_complete_component_bytes_without_network_events() {
        let mut initial = seed(3, 1);
        for state in &mut initial.states {
            state.bytes = Some((0, 3));
        }
        let origins: Vec<_> = initial.metadata.rows.iter().map(|row| row.origin).collect();
        let writer = super::super::ActivityWriter::default();
        writer.seed_queue(initial);
        writer.report_download(DownloadProgress::Started { rows: 3 });
        let mut queue = ActivityQueue::default();
        queue.begin_attempt(1);
        let mut revision = 0;
        for (index, outcome) in [
            RowOutcome::Verified,
            RowOutcome::Verified,
            RowOutcome::AlreadyVerified,
        ]
        .into_iter()
        .enumerate()
        {
            writer.report_download(DownloadProgress::RowStarted {
                row: index + 1,
                origin: Some(origins[index]),
                name: "component.bin",
                source: Some("shared.bin"),
                expected_digest: None,
            });
            if index == 0 {
                // Only the first requested component transfers the shared file.
                for received in [0, 3] {
                    writer.report_download(DownloadProgress::Transferring {
                        received,
                        total: 3,
                        rate: None,
                    });
                }
            }
            writer.report_download(DownloadProgress::Verifying);
            writer.report_download(DownloadProgress::RowFinished {
                outcome,
                detail: None,
            });
            let snapshot = writer.snapshot(revision).unwrap();
            revision = snapshot.revision;
            assert_eq!(snapshot.download.unwrap().history.bytes_received, 3);
            assert!(queue.apply(snapshot.queue.unwrap()));
            assert_eq!(
                queue.row(index + 1).unwrap().bytes,
                Some((3, 3)),
                "Completion must be visible before terminal workspace reconciliation"
            );
        }
        assert_eq!(queue.counts().verified, 3);
    }
    #[test]
    fn sort_filters_the_whole_run_before_paging_and_keeps_exact_recovery_ids() {
        let mut initial = seed(620, 1);
        let catalog = initial.metadata.catalogs[0].id;
        for (index, state) in initial.states.iter_mut().enumerate() {
            state.phase = if index % 2 == 0 {
                QueuePhase::Failed
            } else {
                QueuePhase::Verified
            };
        }
        let mut queue = ActivityQueue::default();
        queue.replace(initial);
        queue.set_query("component");
        queue.set_catalog(Some(catalog));
        queue.set_filter(QueueFilter::Failed);
        queue.set_sort(Some(TableSort {
            column: 0,
            descending: true,
        }));
        assert_eq!(queue.visible_len(), 310);
        assert_eq!(queue.visible_rows(0, 200)[0].row, 619);
        let last_page = queue.visible_rows(200, 200);
        assert_eq!(last_page.len(), 110);
        assert_eq!(last_page[0].row, 219);
        assert_eq!(last_page.last().unwrap().row, 1);
        let selected = queue.row(3).unwrap().origin;
        assert_eq!(queue.visible_position(3), Some(308));
        assert_eq!(queue.visible_rows(300, 10)[8].origin, selected);
        // Catalog and Failed filters exclude 600/302. Recovery must still show
        // precisely its reviewed IDs, independent of those ordinary filters.
        let scope = [1, 600, 302];
        assert_eq!(
            queue
                .scope_rows(&scope, 0, 200)
                .iter()
                .map(|row| row.row)
                .collect::<Vec<_>>(),
            vec![600, 302, 1]
        );
        assert_eq!(queue.scope_position(&scope, 302), Some(1));
        let mut table = crate::activity_table::ActivityTable::default();
        assert!(table.update_scope(&queue, &scope, 0, QueueFilter::Failed));
        assert_eq!(table.global_row(1), Some(302));
        assert!(table.update_scope(&queue, &[1, 600, 304], 0, QueueFilter::Failed));
        assert_eq!(table.global_row(1), Some(304));
        assert_eq!(queue.scope_rows(&[1, 600, 304], 0, 200)[1].row, 304);
        queue.set_sort(None);
        assert_eq!(queue.visible_rows(0, 200)[0].row, 1);
        assert_eq!(queue.row(3).unwrap().origin, selected);
    }

    #[test]
    fn numeric_and_state_sort_follow_progress_without_rebuilding_text_order() {
        let mut reporter = QueueReporter::new(seed(4, 1));
        let mut queue = ActivityQueue::default();
        queue.begin_attempt(1);
        deliver(&mut reporter, &mut queue);
        queue.set_sort(Some(TableSort {
            column: 0,
            descending: true,
        }));
        queue.visible_rows(0, 200);
        for (ordinal, received) in [(1, 100), (2, 2), (3, 10)] {
            start(&mut reporter, ordinal);
            reporter.report(DownloadProgress::Transferring {
                received,
                total: 100,
                rate: None,
            });
        }
        deliver(&mut reporter, &mut queue);
        assert!(
            queue.sorted.borrow().all.is_some(),
            "byte ticks retain the cached text order"
        );
        queue.set_sort(Some(TableSort {
            column: 2,
            descending: false,
        }));
        assert_eq!(
            queue
                .visible_rows(0, 200)
                .iter()
                .map(|row| row.row)
                .collect::<Vec<_>>(),
            vec![2, 3, 1, 4]
        );
        start(&mut reporter, 2);
        reporter.report(DownloadProgress::Transferring {
            received: 20,
            total: 100,
            rate: None,
        });
        deliver(&mut reporter, &mut queue);
        assert_eq!(
            queue
                .visible_rows(0, 200)
                .iter()
                .map(|row| row.row)
                .collect::<Vec<_>>(),
            vec![3, 2, 1, 4]
        );
        queue.set_sort(Some(TableSort {
            column: 1,
            descending: false,
        }));
        assert_eq!(
            queue.visible_rows(0, 200)[0].row,
            4,
            "queued precedes active"
        );
        reporter.report(DownloadProgress::RowFinished {
            outcome: RowOutcome::Failed,
            detail: None,
        });
        deliver(&mut reporter, &mut queue);
        assert_eq!(
            queue
                .visible_rows(0, 200)
                .iter()
                .map(|row| row.row)
                .collect::<Vec<_>>(),
            vec![4, 1, 3, 2]
        );
    }

    #[test]
    fn large_numeric_sort_reuses_its_index_and_keeps_last_page_identity_after_a_byte_delta() {
        let mut initial = seed(60_000, 1);
        for (index, state) in initial.states.iter_mut().enumerate() {
            state.phase = QueuePhase::Active;
            state.bytes = Some((index as u64, 80_000));
        }
        let mut reporter = QueueReporter::new(initial);
        let mut queue = ActivityQueue::default();
        queue.begin_attempt(1);
        deliver(&mut reporter, &mut queue);
        queue.set_sort(Some(TableSort {
            column: 2,
            descending: false,
        }));
        let selected = queue.row(1).unwrap().origin;
        assert_eq!(queue.visible_rows(59_800, 200).last().unwrap().row, 60_000);
        let order_buffer = queue.sorted.borrow().all.as_ref().unwrap().as_ptr();
        start(&mut reporter, 1);
        reporter.report(DownloadProgress::Transferring {
            received: 70_000,
            total: 80_000,
            rate: None,
        });
        deliver(&mut reporter, &mut queue);
        assert_eq!(
            queue.sorted.borrow().all.as_ref().unwrap().as_ptr(),
            order_buffer
        );
        let last = queue.visible_rows(59_800, 200);
        assert_eq!(last.len(), 200);
        assert_eq!(last.last().unwrap().row, 1);
        assert_eq!(last.last().unwrap().origin, selected);
    }
    #[test]
    fn numeric_member_sort_tracks_alias_rebinding_and_discards_old_run_indexes() {
        let mut initial = seed(1_000, 1);
        for state in &mut initial.states {
            state.phase = QueuePhase::Active;
            state.bytes = Some((5, 100));
        }
        let shared = (7, 11);
        let rebound = (7, 12);
        for ordinal in [1, 501, 1_000] {
            initial.states[ordinal - 1].transfer = Some(shared);
        }
        let identity = initial.identity.clone();
        let mut queue = ActivityQueue::default();
        queue.replace(initial);
        queue.begin_attempt(1);
        queue.set_sort(Some(TableSort {
            column: 2,
            descending: false,
        }));
        queue.visible_rows(0, 200);
        let update = |sequence, rows, members| QueueUpdate {
            identity: identity.clone(),
            attempt: 1,
            sequence,
            seed: None,
            rows,
            members,
        };
        assert!(queue.apply(update(
            1,
            Vec::new(),
            vec![(
                shared,
                MemberProgress {
                    received: 10,
                    total: 100
                }
            )]
        )));
        assert_eq!(
            queue
                .visible_rows(997, 3)
                .iter()
                .map(|row| row.row)
                .collect::<Vec<_>>(),
            vec![1, 501, 1_000]
        );

        let mut changed = queue.states[500].clone();
        changed.transfer = Some(rebound);
        assert!(queue.apply(update(
            2,
            vec![(500, changed)],
            vec![
                (
                    shared,
                    MemberProgress {
                        received: 20,
                        total: 100
                    }
                ),
                (
                    rebound,
                    MemberProgress {
                        received: 1,
                        total: 100
                    }
                ),
            ]
        )));
        assert_eq!(queue.visible_rows(0, 1)[0].row, 501);
        assert_eq!(
            queue
                .visible_rows(998, 2)
                .iter()
                .map(|row| row.row)
                .collect::<Vec<_>>(),
            vec![1, 1_000]
        );
        assert_eq!(queue.row(501).unwrap().bytes, Some((1, 100)));
        assert_eq!(queue.member_ordinals[&shared], vec![1, 1_000]);

        let mut detached = queue.states[999].clone();
        detached.transfer = None;
        detached.bytes = Some((2, 100));
        assert!(queue.apply(update(
            3,
            vec![(999, detached)],
            vec![(
                shared,
                MemberProgress {
                    received: 30,
                    total: 100
                }
            )]
        )));
        assert_eq!(
            queue
                .visible_rows(0, 2)
                .iter()
                .map(|row| row.row)
                .collect::<Vec<_>>(),
            vec![501, 1_000]
        );
        assert_eq!(queue.member_ordinals[&shared], vec![1]);
        queue.replace(seed(2, 2));
        assert!(queue.member_ordinals.is_empty());
        assert!(queue.members.is_empty());
        assert_eq!(queue.visible_rows(0, 10).len(), 2);
    }
}
