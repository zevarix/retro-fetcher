use std::collections::{BTreeMap, HashSet};
use std::io;
use std::path::Path;

use tokio_util::bytes::Bytes;

use super::Session;
use crate::download;
use crate::plan::ProviderLocator;
use crate::torrent::seed::{self, ApprovedSeedMember, DesktopSeedOptions, SeedOptions, SeedStart};
use crate::torrent::seed_jobs::SavedSeedJob;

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

impl Session {
    /// List the raw torrent payloads that the current saved plan approves.
    pub fn torrent_sharing_review(&self, only_row: Option<usize>) -> Vec<TorrentShareReview> {
        if self.plan_fingerprint().is_none() {
            return Vec::new();
        }
        let mut groups = BTreeMap::<&str, Vec<_>>::new();
        for (index, rom) in self
            .plan
            .sets()
            .iter()
            .flat_map(|set| &set.roms)
            .enumerate()
        {
            let row = index + 1;
            if only_row.is_some_and(|selected| selected != row)
                || rom.skipped
                || self.plan.kind().review_reason(rom).is_some()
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

    pub(crate) fn saved_seed_review(&self, job: &SavedSeedJob) -> io::Result<TorrentShareReview> {
        if self.reviewed_fingerprint()? != job.plan_fingerprint {
            return Err(io::Error::other(
                "The saved plan changed since sharing was approved",
            ));
        }
        let wanted: HashSet<_> = job.rows.iter().copied().collect();
        let mut review = self
            .torrent_sharing_review(None)
            .into_iter()
            .find(|review| review.info_hash == job.info_hash)
            .ok_or_else(|| io::Error::other("The saved plan has no matching torrent approval"))?;
        review.members.retain(|member| wanted.contains(&member.row));
        if review.members.len() != wanted.len() || wanted.len() != job.rows.len() {
            return Err(io::Error::other(
                "The saved plan differs from the approved sharing rows",
            ));
        }
        Ok(review)
    }

    pub(crate) fn sharing_group_ready(
        &self,
        job: &SavedSeedJob,
        recent_row: usize,
    ) -> io::Result<bool> {
        self.saved_seed_review(job)?;
        let receipts = download::workspace_torrent_receipts(
            &self.plan,
            self.reviewed_fingerprint()?,
            &job.workspace,
            &job.rows,
        )?;
        Ok(receipts.len() == job.rows.len()
            && receipts
                .get(&recent_row)
                .is_some_and(|receipt| receipt.fresh))
    }

    pub(crate) async fn seed_reviewed_rows(
        &self,
        workspace: &Path,
        metainfo: Bytes,
        rows: &[usize],
        settings: SeedOptions,
        desktop: Option<DesktopSeedOptions>,
    ) -> io::Result<SeedStart> {
        let receipts = download::workspace_torrent_receipts(
            &self.plan,
            self.reviewed_fingerprint()?,
            workspace,
            rows,
        )?;
        let mut selected = HashSet::new();
        let mut approved = Vec::with_capacity(rows.len());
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
                approved.push(ApprovedSeedMember {
                    source,
                    receipt,
                    rom,
                });
            }
        }
        seed::start_with_options(workspace, metainfo, &approved, settings, desktop).await
    }
}
