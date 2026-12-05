use std::collections::{BTreeMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

use tokio_util::bytes::Bytes;

use super::Session;
use crate::download::{self, TorrentReceipt, portable_relative_path};
use crate::plan::{ProviderLocator, Rom};
use crate::torrent::TorrentFile;
use crate::torrent::seed::{self, ApprovedSeedMember, DesktopSeedOptions, SeedOptions, SeedStart};
use crate::torrent::seed_jobs::SavedSeedApproval;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TorrentShareMember {
    pub row: usize,
    pub index: usize,
    pub path: String,
    pub bytes: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TorrentShareReview {
    pub info_hash: String,
    pub members: Vec<TorrentShareMember>,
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
        let mut groups = BTreeMap::<&str, Vec<_>>::new();
        let plan = self.effective_plan();
        let kind = plan.kind();
        let mut row = 0;
        for set in plan.sets() {
            let mut filenames = HashSet::new();
            for rom in &set.roms {
                row += 1;
                // Apply the queue's output-name check even for a one-row retry.
                if kind.review_reason(rom).is_some()
                    || portable_relative_path(&rom.name).is_none()
                    || rom.source.is_none()
                    || !filenames.insert(rom.name.to_lowercase())
                    || rom.skipped
                    || only_row.is_some_and(|selected| selected != row)
                {
                    continue;
                }
                if let Some(ProviderLocator::BitTorrent(source)) = &rom.source {
                    groups
                        .entry(source.info_hash.as_str())
                        .or_default()
                        .push(TorrentShareMember {
                            row,
                            index: source.index,
                            path: source.path.clone(),
                            bytes: source.size,
                        });
                }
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

    pub fn saved_plan_sha256(&self) -> Option<&str> {
        self.plan_fingerprint()
    }

    fn check_saved_torrent_rows(
        &self,
        fingerprint: &str,
        info_hash: &str,
        rows: &[usize],
    ) -> io::Result<TorrentShareReview> {
        if self.reviewed_fingerprint()? != fingerprint {
            return Err(io::Error::other(
                "The saved plan changed since sharing was approved",
            ));
        }
        let wanted: HashSet<_> = rows.iter().copied().collect();
        let mut review = self
            .torrent_sharing_review(None)
            .into_iter()
            .find(|review| review.info_hash == info_hash)
            .ok_or_else(|| io::Error::other("The saved plan has no matching torrent approval"))?;
        review.members.retain(|member| wanted.contains(&member.row));
        if review.members.len() != wanted.len() || wanted.len() != rows.len() {
            return Err(io::Error::other(
                "The saved plan differs from the approved sharing rows",
            ));
        }
        Ok(review)
    }

    pub(crate) fn saved_seed_addition(
        &self,
        approval: &SavedSeedApproval,
    ) -> io::Result<TorrentShareReview> {
        self.check_saved_torrent_rows(
            &approval.plan_fingerprint,
            &approval.info_hash,
            &approval.rows,
        )
    }

    pub(crate) fn verified_sharing_completion(
        &self,
        approval: &SavedSeedApproval,
        recent_row: usize,
    ) -> io::Result<Option<TorrentShareReview>> {
        let mut review = self.saved_seed_addition(approval)?;
        let receipts = download::workspace_torrent_receipts(
            self.effective_plan(),
            self.reviewed_fingerprint()?,
            &approval.workspace,
            &approval.rows,
        )?;
        if !receipts
            .get(&recent_row)
            .is_some_and(|receipt| receipt.fresh)
        {
            return Ok(None);
        }
        review
            .members
            .retain(|member| receipts.contains_key(&member.row));
        Ok(Some(review))
    }

    pub(crate) fn prepare_verified_seed_rows(
        &self,
        workspace: &Path,
        rows: &[usize],
    ) -> io::Result<VerifiedSeedRows> {
        let receipts = download::workspace_torrent_receipts(
            self.effective_plan(),
            self.reviewed_fingerprint()?,
            workspace,
            rows,
        )?;
        let mut members = Vec::with_capacity(rows.len());
        let mut selected = HashSet::new();
        for &row in rows {
            let rom = self.reviewed_rom(row)?;
            let Some(ProviderLocator::BitTorrent(source)) = &rom.source else {
                return Err(io::Error::other(
                    "A selected sharing row has no approved torrent source",
                ));
            };
            let receipt = receipts.get(&row).ok_or_else(|| {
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
