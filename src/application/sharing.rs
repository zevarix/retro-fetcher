use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

use tokio_util::bytes::Bytes;

use super::Session;
use super::batch_run::{BatchRun, SavedRun};
use crate::download::{self, TorrentReceipt, portable_relative_path};
use crate::plan::{ProviderLocator, Rom};
use crate::run_plan::{BatchRowId, BorrowedPlan, RunView};
use crate::torrent::TorrentFile;
use crate::torrent::seed::{self, ApprovedSeedMember, DesktopSeedOptions, SeedOptions, SeedStart};
use crate::torrent::seed_jobs::SavedSeedApproval;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TorrentShareMember {
    /// One-based ordinal in this exact saved run.
    pub row: usize,
    /// Original catalog component for a batch; absent for a legacy single plan.
    pub origin: Option<BatchRowId>,
    pub index: usize,
    pub path: String,
    pub bytes: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TorrentShareReview {
    pub info_hash: String,
    pub members: Vec<TorrentShareMember>,
}

/// A completed row claimed by the bounded sharing-registration worker.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SharingCompletion {
    pub row: usize,
    pub origin: Option<BatchRowId>,
}

pub(crate) struct VerifiedSeedRows {
    workspace: PathBuf,
    members: Vec<(TorrentFile, Rom, TorrentReceipt)>,
}

impl VerifiedSeedRows {
    pub(crate) fn members(&self) -> impl Iterator<Item = ApprovedSeedMember<'_>> {
        self.members
            .iter()
            .map(|(source, rom, receipt)| ApprovedSeedMember {
                workspace: &self.workspace,
                source,
                rom,
                receipt,
            })
    }
}

impl Session {
    /// List the raw torrent payloads that the current saved plan approves.
    pub fn torrent_sharing_review(&self, only_row: Option<usize>) -> Vec<TorrentShareReview> {
        if self.plan_fingerprint().is_none() {
            return Vec::new();
        }
        self.proposed_torrent_sharing(only_row)
    }

    /// Preview the payloads that would be shared if the selection were approved.
    pub fn proposed_torrent_sharing(&self, only_row: Option<usize>) -> Vec<TorrentShareReview> {
        // Preserve the existing infallible preview API. Invalid metadata must
        // not expose any shareable rows through it.
        RunView::new(BorrowedPlan::Single(self.effective_plan()))
            .map(|view| proposed_torrent_sharing(&view, only_row))
            .unwrap_or_default()
    }

    pub fn saved_plan_sha256(&self) -> Option<&str> {
        self.plan_fingerprint()
    }

    pub(crate) fn saved_seed_addition(
        &self,
        approval: &SavedSeedApproval,
    ) -> io::Result<TorrentShareReview> {
        saved_seed_addition(
            &RunView::new(BorrowedPlan::Single(self.effective_plan()))?,
            self.reviewed_fingerprint()?,
            approval,
        )
    }

    pub(crate) fn prepare_verified_seed_rows(
        &self,
        workspace: &Path,
        rows: &[usize],
    ) -> io::Result<VerifiedSeedRows> {
        prepare_verified_seed_rows(
            &RunView::new(BorrowedPlan::Single(self.effective_plan()))?,
            self.reviewed_fingerprint()?,
            workspace,
            rows,
        )
    }

    pub(crate) async fn seed_reviewed_rows(
        &self,
        workspace: &Path,
        metainfo: Bytes,
        rows: &[usize],
        settings: SeedOptions,
        desktop: Option<DesktopSeedOptions>,
    ) -> io::Result<SeedStart> {
        let prepared = self.prepare_verified_seed_rows(workspace, rows)?;
        let approved = prepared.members().collect::<Vec<_>>();
        seed::start_with_options(metainfo, &approved, settings, desktop).await
    }
}

impl BatchRun {
    /// List approved raw payloads, preserving their catalog origins and run rows.
    pub fn torrent_sharing_review(
        &self,
        only_row: Option<usize>,
    ) -> io::Result<Vec<TorrentShareReview>> {
        if self.saved_plan_sha256().is_none() {
            return Ok(Vec::new());
        }
        self.proposed_torrent_sharing(only_row)
    }

    /// Preview sharing metadata without approving a workspace or starting upload.
    pub fn proposed_torrent_sharing(
        &self,
        only_row: Option<usize>,
    ) -> io::Result<Vec<TorrentShareReview>> {
        Ok(proposed_torrent_sharing(&self.view()?, only_row))
    }
}

impl SavedRun {
    pub(crate) fn saved_seed_addition(
        &self,
        approval: &SavedSeedApproval,
    ) -> io::Result<TorrentShareReview> {
        match self {
            Self::Single(session) => session.saved_seed_addition(approval),
            Self::Batch(run) => {
                saved_seed_addition(&run.view()?, run.reviewed_fingerprint()?, approval)
            }
        }
    }

    /// Qualify one bounded group against the current workspace and receipt view.
    ///
    /// The caller groups only identical approvals. Every claimed identity is
    /// checked before receipt filtering; a stale or missing receipt cannot hide
    /// a mismatched origin. No observation is retained for a later group.
    pub(crate) fn verified_sharing_completions(
        &self,
        approval: &SavedSeedApproval,
        completions: &[SharingCompletion],
    ) -> io::Result<Option<TorrentShareReview>> {
        if completions.is_empty() {
            return Ok(None);
        }
        let workspace = match self {
            Self::Single(_) => approval.workspace.clone(),
            Self::Batch(run) => run.bound_workspace(&approval.workspace)?.workspace,
        };
        verified_sharing_completions(
            &self.view()?,
            self.reviewed_fingerprint()?,
            &workspace,
            approval,
            completions,
        )
    }

    #[cfg(test)]
    pub(crate) fn verified_sharing_completion(
        &self,
        approval: &SavedSeedApproval,
        recent_row: usize,
    ) -> io::Result<Option<TorrentShareReview>> {
        let view = self.view()?;
        let origin = view
            .row(recent_row)
            .filter(|_| view.is_batch())
            .map(|row| row.origin);
        self.verified_sharing_completions(
            approval,
            &[SharingCompletion {
                row: recent_row,
                origin,
            }],
        )
    }

    pub(crate) fn prepare_verified_seed_rows(
        &self,
        workspace: &Path,
        rows: &[usize],
    ) -> io::Result<VerifiedSeedRows> {
        match self {
            Self::Single(session) => session.prepare_verified_seed_rows(workspace, rows),
            Self::Batch(run) => {
                let layout = run.bound_workspace(workspace)?;
                prepare_verified_seed_rows(
                    &run.view()?,
                    run.reviewed_fingerprint()?,
                    &layout.workspace,
                    rows,
                )
            }
        }
    }
}

fn proposed_torrent_sharing(
    view: &RunView<'_>,
    only_row: Option<usize>,
) -> Vec<TorrentShareReview> {
    let mut groups = BTreeMap::<&str, Vec<_>>::new();
    let mut current_set = None;
    let mut filenames = HashSet::new();
    for row in view.rows() {
        if current_set != Some(row.global_set_index) {
            current_set = Some(row.global_set_index);
            filenames.clear();
        }
        let rom = row.rom;
        // Apply the queue's output-name check even for a one-row retry. Set
        // identity includes the catalog offset, so identical set names stay apart.
        if row.plan.kind().review_reason(rom).is_some()
            || portable_relative_path(&rom.name).is_none()
            || rom.source.is_none()
            || !filenames.insert(rom.name.to_lowercase())
            || rom.skipped
            || only_row.is_some_and(|selected| selected != row.ordinal)
        {
            continue;
        }
        if let Some(ProviderLocator::BitTorrent(source)) = &rom.source {
            groups
                .entry(source.info_hash.as_str())
                .or_default()
                .push(TorrentShareMember {
                    row: row.ordinal,
                    origin: view.is_batch().then_some(row.origin),
                    index: source.index,
                    path: source.path.clone(),
                    bytes: source.size,
                });
        }
    }
    groups
        .into_iter()
        .map(|(hash, members)| TorrentShareReview {
            info_hash: hash.to_owned(),
            members,
        })
        .collect()
}

fn saved_seed_addition(
    view: &RunView<'_>,
    fingerprint: &str,
    approval: &SavedSeedApproval,
) -> io::Result<TorrentShareReview> {
    if fingerprint != approval.plan_fingerprint {
        return Err(io::Error::other(
            "The saved plan changed since sharing was approved",
        ));
    }
    let wanted: HashSet<_> = approval.rows.iter().copied().collect();
    let mut review = proposed_torrent_sharing(view, None)
        .into_iter()
        .find(|review| review.info_hash == approval.info_hash)
        .ok_or_else(|| io::Error::other("The saved plan has no matching torrent approval"))?;
    review.members.retain(|member| wanted.contains(&member.row));
    if review.members.len() != wanted.len() || wanted.len() != approval.rows.len() {
        return Err(io::Error::other(
            "The saved plan differs from the approved sharing rows",
        ));
    }
    Ok(review)
}

fn verified_sharing_completions(
    view: &RunView<'_>,
    fingerprint: &str,
    workspace: &Path,
    approval: &SavedSeedApproval,
    completions: &[SharingCompletion],
) -> io::Result<Option<TorrentShareReview>> {
    let mut review = saved_seed_addition(view, fingerprint, approval)?;
    let approved: HashMap<_, _> = review
        .members
        .iter()
        .map(|member| (member.row, member.origin))
        .collect();
    for completion in completions {
        if approved.get(&completion.row) != Some(&completion.origin) {
            return Err(io::Error::other(
                "Torrent completion differs from its saved catalog row",
            ));
        }
    }
    let receipts =
        download::workspace_torrent_receipts_view(view, fingerprint, workspace, &approval.rows)?;
    if !completions.iter().any(|completion| {
        receipts
            .get(&completion.row)
            .is_some_and(|receipt| receipt.fresh)
    }) {
        return Ok(None);
    }
    // Keep the existing cumulative approval: older verified receipts can join
    // the union, but only a freshly verified claimed row triggers an addition.
    review
        .members
        .retain(|member| receipts.contains_key(&member.row));
    Ok(Some(review))
}

fn prepare_verified_seed_rows(
    view: &RunView<'_>,
    fingerprint: &str,
    workspace: &Path,
    rows: &[usize],
) -> io::Result<VerifiedSeedRows> {
    let receipts = download::workspace_torrent_receipts_view(view, fingerprint, workspace, rows)?;
    // Scan the catalog projection once, then preserve the approved row order.
    // Repeated ordinal lookups would rescan a large batch for every member.
    let wanted: HashSet<_> = rows.iter().copied().collect();
    let targets: HashMap<_, _> = view
        .rows()
        .filter(|row| wanted.contains(&row.ordinal))
        .map(|row| (row.ordinal, row))
        .collect();
    let mut members = Vec::with_capacity(rows.len());
    let mut selected = HashSet::new();
    for row in rows {
        let target = targets.get(row).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Choose a row in the reviewed plan",
            )
        })?;
        let rom = target.rom;
        if let Some(reason) = target.plan.kind().review_reason(rom) {
            return Err(io::Error::other(reason));
        }
        let Some(ProviderLocator::BitTorrent(source)) = &rom.source else {
            return Err(io::Error::other(
                "A selected sharing row has no approved torrent source",
            ));
        };
        let receipt = receipts.get(row).ok_or_else(|| {
            io::Error::other("A selected sharing row has no verified torrent receipt")
        })?;
        if selected.insert((source.info_hash.as_str(), source.index)) {
            members.push((
                source.clone(),
                rom.clone(),
                TorrentReceipt {
                    member: receipt.member,
                    fresh: receipt.fresh,
                },
            ));
        }
    }
    Ok(VerifiedSeedRows {
        workspace: workspace.to_owned(),
        members,
    })
}

#[cfg(test)]
mod tests;
