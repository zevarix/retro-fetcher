use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;

use crate::package::ArchiveFormat;
use crate::plan::{MAX_TORRENT_REVIEW_MEMBERS, Plan, ProviderLocator, Rom};
use crate::torrent::catalog_batch::CheckedMember;

use super::{SearchNote, Session, TorrentFile};

const CHANGED_NEIGHBOR: &str = "A neighboring torrent file was deselected or changed. Restore it or find and check torrents again.";
const REVIEW_LIMIT: &str =
    "The torrent review reached its member limit. Deselect files to prepare a smaller batch.";
const MAX_RETAINED_METADATA_BYTES: usize = 48 * 1024 * 1024;

/// Exact DAT targets and other files that contribute only boundary bytes.
pub struct TorrentBatchReview<'a> {
    pub targets: &'a [TorrentFile],
    pub companions: &'a [TorrentFile],
    pub transfer_bytes: Option<u128>,
    pub output_bytes: Option<u128>,
}

#[derive(Clone, Default)]
pub(super) struct MinervaReview {
    pub(super) checked: BTreeMap<usize, CheckedMember>,
    frozen: BTreeMap<usize, TorrentFile>,
    excluded: BTreeMap<usize, TorrentFile>,
    transfer_bytes: Option<u128>,
    output_bytes: Option<u128>,
}

impl MinervaReview {
    pub(super) fn opened(plan: &Plan) -> Self {
        let targets: HashSet<_> = plan.torrent_piece_targets().iter().collect();
        let frozen = plan
            .sets()
            .iter()
            .flat_map(|set| &set.roms)
            .enumerate()
            .filter_map(|(row, rom)| {
                let file = torrent_source(rom)?;
                (!rom.skipped && targets.contains(file)).then(|| (row, file.clone()))
            })
            .collect();
        Self {
            frozen,
            transfer_bytes: crate::batch::saved_torrent_bytes(plan),
            output_bytes: output_bytes(plan),
            ..Self::default()
        }
    }

    pub(super) fn discard_unselected_checks(&mut self, plan: &Plan) {
        if self.checked.is_empty() {
            return;
        }
        let mut old = std::mem::take(&mut self.checked);
        let approved: HashSet<_> = plan.torrent_piece_targets().iter().collect();
        self.checked = plan
            .sets()
            .iter()
            .flat_map(|set| &set.roms)
            .enumerate()
            .filter_map(|(row, rom)| {
                let member = old.remove(&row)?;
                (!rom.skipped
                    && torrent_source(rom) == Some(&member.file)
                    && approved.contains(&member.file))
                .then_some((row, member))
            })
            .collect();
    }

    pub(super) fn retained_bytes(&self) -> usize {
        self.checked.values().map(checked_bytes).sum()
    }

    pub(super) fn record(&mut self, row: usize, member: CheckedMember, bytes: &mut usize) -> bool {
        let replaced = self.checked.get(&row);
        let next = *bytes - replaced.map_or(0, checked_bytes) + checked_bytes(&member);
        if next > MAX_RETAINED_METADATA_BYTES
            || (replaced.is_none() && self.checked.len() == MAX_TORRENT_REVIEW_MEMBERS)
        {
            return false;
        }
        self.checked.insert(row, member);
        *bytes = next;
        true
    }

    pub(super) fn set_excluded(&mut self, row: usize, rom: &Rom, skipped: bool) {
        if skipped {
            if self.excluded.len() < MAX_TORRENT_REVIEW_MEMBERS
                && let Some(file) = torrent_source(rom)
            {
                self.excluded.insert(row, file.clone());
            }
        } else {
            self.excluded.remove(&row);
        }
    }

    fn prepare(&self, plan: &Plan, reviewed_only: bool) -> PreparedReview {
        let selected: HashSet<_> = plan
            .sets()
            .iter()
            .flat_map(|set| &set.roms)
            .filter_map(torrent_source)
            .collect();
        let old_targets: HashSet<_> = plan.torrent_piece_targets().iter().collect();
        let frozen_hashes: HashSet<_> = self
            .frozen
            .values()
            .map(|file| file.info_hash.as_str())
            .collect();
        let manual: HashSet<_> = selected.difference(&old_targets).copied().collect();
        let manual_indices: HashSet<_> = manual.iter().map(|file| member_index(file)).collect();
        let manual_paths: HashSet<_> = manual.iter().map(|file| member_path(file)).collect();
        let mut blocked = HashSet::new();
        let mut skipped_names = SkippedNames::default();
        let mut region_only = HashSet::new();
        for (row, (set, rom)) in plan
            .sets()
            .iter()
            .flat_map(|set| set.roms.iter().map(|rom| (&set.name, rom)))
            .enumerate()
        {
            // Region-only skips are output restrictions, not transport vetoes.
            // Deliberate skips and conflicting source identities still block.
            if reviewed_only
                && rom.region_excluded
                && rom.skipped
                && rom.source.is_none()
                && let Some(file) = self.frozen.get(&row)
                && !selected.contains(file)
            {
                region_only.insert(file);
            }
            if rom.skipped && !rom.region_excluded {
                if let Some(file) = self.excluded.get(&row).or_else(|| torrent_source(rom)) {
                    blocked.insert(member_index(file));
                }
                skipped_names.insert(&rom.name, set);
            }
            if let Some(candidate) = self.checked.get(&row)
                && ((rom.skipped
                    && !rom.region_excluded
                    && !(old_targets.contains(&candidate.file)
                        && selected.contains(&candidate.file)))
                    || (rom.source.is_some()
                        && (torrent_source(rom) != Some(&candidate.file)
                            || !old_targets.contains(&candidate.file))))
            {
                blocked.insert(member_index(&candidate.file));
            }
        }
        let conflicts = |file: &TorrentFile| {
            manual_indices.contains(&member_index(file))
                || manual_paths.contains(&member_path(file))
                || blocked.contains(&member_index(file))
                || skipped_names.matches(&file.path)
        };

        // Only a region projection can narrow an intact saved review.
        // Missing metadata, deliberate skips and conflicting edits still
        // invalidate the affected torrent until its members are checked again.
        let companions = narrow_saved_targets(plan, &mut region_only);
        let mut retired: HashSet<_> =
            plan.torrent_piece_targets()
                .iter()
                .filter(|file| {
                    frozen_hashes.contains(file.info_hash.as_str())
                        && ((!selected.contains(file) && !region_only.contains(file))
                            || conflicts(file))
                })
                .chain(plan.torrent_piece_companions().iter().filter(|file| {
                    frozen_hashes.contains(file.info_hash.as_str()) && conflicts(file)
                }))
                .map(|file| file.info_hash.as_str())
                .collect();
        for (row, rom) in plan.sets().iter().flat_map(|set| &set.roms).enumerate() {
            if let Some(file) = self.frozen.get(&row)
                && (rom.skipped || torrent_source(rom) != Some(file))
                && !(rom.region_excluded && region_only.contains(file))
            {
                retired.insert(file.info_hash.as_str());
            }
        }
        let keep_frozen = |file: &&TorrentFile| !retired.contains(file.info_hash.as_str());
        let mut targets: HashSet<_> = self
            .frozen
            .values()
            .filter(keep_frozen)
            .filter(|file| !region_only.contains(file))
            .collect();
        let frozen_indices: HashSet<_> = targets.iter().map(|file| member_index(file)).collect();
        let has_frozen_targets = !targets.is_empty();
        let mut members = targets.clone();
        members.extend(companions.into_iter().filter(keep_frozen));
        members.extend(
            plan.torrent_piece_companions().iter().filter(|file| {
                frozen_hashes.contains(file.info_hash.as_str()) && keep_frozen(file)
            }),
        );

        let mut wanted = BTreeMap::new();
        let mut unique = HashSet::new();
        let mut duplicates = HashSet::new();
        let mut changes = Vec::new();
        for (row, rom) in plan.sets().iter().flat_map(|set| &set.roms).enumerate() {
            let batch_source = match &rom.source {
                Some(ProviderLocator::BitTorrent(file)) if old_targets.contains(file) => Some(file),
                _ => None,
            };
            if batch_source.is_some_and(|file| retired.contains(file.info_hash.as_str())) {
                changes.push((row, Err(CHANGED_NEIGHBOR)));
            }
            let Some(candidate) = self.checked.get(&row) else {
                continue;
            };
            if reviewed_only && !old_targets.contains(&candidate.file) {
                continue;
            }
            if rom.skipped || (rom.source.is_some() && batch_source != Some(&candidate.file)) {
                continue;
            }
            if retired.contains(candidate.file.info_hash.as_str()) {
                continue;
            }
            if !unique.insert(member_index(&candidate.file)) {
                duplicates.insert(member_index(&candidate.file));
            }
            wanted.insert(row, candidate);
        }

        let mut transfer_bytes = 0;
        for (row, candidate) in wanted {
            let needed = || std::iter::once(&candidate.file).chain(&candidate.companions);
            let outcome = if duplicates.contains(&member_index(&candidate.file))
                || frozen_indices.contains(&member_index(&candidate.file))
            {
                Err("Several DAT rows match this exact torrent file. Review the rows individually.")
            } else if needed().any(conflicts) {
                Err(CHANGED_NEIGHBOR)
            } else {
                let extra = needed().filter(|file| !members.contains(file)).count();
                if members.len() + extra > MAX_TORRENT_REVIEW_MEMBERS {
                    Err(REVIEW_LIMIT)
                } else {
                    members.extend(needed());
                    targets.insert(&candidate.file);
                    transfer_bytes += u128::from(candidate.transfer_bytes);
                    Ok(candidate.file.clone())
                }
            };
            changes.push((row, outcome));
        }

        PreparedReview {
            companions: members
                .difference(&targets)
                .map(|file| (*file).clone())
                .collect(),
            targets: targets.into_iter().cloned().collect(),
            retired: retired.into_iter().map(str::to_owned).collect(),
            changes,
            transfer_bytes: (!has_frozen_targets).then_some(transfer_bytes),
        }
    }

    /// Project existing torrent approvals onto a narrower DAT selection.
    pub(super) fn narrow_piece_review(&self, plan: &mut Plan) -> Option<u128> {
        if plan.torrent_piece_targets().is_empty() {
            return None;
        }
        let prepared = self.prepare(plan, true);
        let old_targets: HashSet<_> = plan.torrent_piece_targets().iter().cloned().collect();
        let targets: HashSet<_> = prepared.targets.iter().collect();
        let retain = |plan: &mut Plan, include: &dyn Fn(&TorrentFile) -> bool| {
            for rom in plan.sets_mut().iter_mut().flat_map(|set| &mut set.roms) {
                if torrent_source(rom)
                    .is_some_and(|file| old_targets.contains(file) && !include(file))
                {
                    rom.source = None;
                    rom.evidence = None;
                }
            }
        };
        retain(plan, &|file| targets.contains(file));
        if plan
            .set_torrent_piece_review(prepared.targets, prepared.companions)
            .is_err()
        {
            // A strict target whose coverage cannot be verified must never
            // fall back to a legacy single-file torrent approval.
            retain(plan, &|_| false);
            plan.clear_torrent_piece_review();
            return None;
        }
        crate::batch::saved_torrent_bytes(plan).or(prepared.transfer_bytes)
    }
}

/// Keep only region omissions that can be resolved from the existing review.
/// Targets share bytes of a piece exactly when their full piece windows overlap.
/// Windows can narrow the set of reviewed identities, never introduce new ones.
/// The transfer still checks actual metadata and piece coverage.
fn narrow_saved_targets<'a>(
    plan: &'a Plan,
    omitted: &mut HashSet<&'a TorrentFile>,
) -> Vec<&'a TorrentFile> {
    if omitted.is_empty() {
        return Vec::new();
    }
    let windows: HashMap<_, _> = plan.torrent_windows().collect();
    // A companion without its own window might belong only to a dropped
    // target. Do not guess or carry unused members into a new approval.
    let ambiguous: HashSet<_> = plan
        .torrent_piece_companions()
        .iter()
        .map(|file| &file.info_hash)
        .collect();
    let mut companions = Vec::new();
    for group in plan
        .torrent_piece_targets()
        .chunk_by(|a, b| a.info_hash == b.info_hash)
    {
        if !group.iter().any(|file| omitted.contains(file)) {
            continue;
        }
        let ranges: Vec<_> = group
            .iter()
            .filter_map(|file| windows.get(file).copied())
            .collect();
        if ambiguous.contains(&group[0].info_hash)
            || ranges.len() != group.len()
            || ranges.iter().any(|range| range.is_empty())
            || !ranges.is_sorted_by(|a, b| a.start <= b.start && a.end <= b.end)
        {
            for file in group {
                omitted.remove(file);
            }
            continue;
        }
        let selected: Vec<_> = group
            .iter()
            .zip(&ranges)
            .filter_map(|(file, range)| (!omitted.contains(file)).then_some(*range))
            .collect();
        for (file, range) in group.iter().zip(ranges) {
            if omitted.contains(file) {
                let next = selected.partition_point(|other| other.end <= range.start);
                if selected
                    .get(next)
                    .is_some_and(|other| other.start < range.end)
                {
                    companions.push(file);
                }
            }
        }
    }
    companions
}

fn checked_bytes(member: &CheckedMember) -> usize {
    let strings = |file: &TorrentFile| file.info_hash.capacity() + file.path.capacity();
    std::mem::size_of::<CheckedMember>()
        + strings(&member.file)
        + member.companions.capacity() * std::mem::size_of::<TorrentFile>()
        + member.companions.iter().map(strings).sum::<usize>()
}

fn torrent_source(rom: &Rom) -> Option<&TorrentFile> {
    match &rom.source {
        Some(ProviderLocator::BitTorrent(file)) => Some(file),
        _ => None,
    }
}

/// A saved DAT may contain an explicitly skipped row without a source
/// locator. Use its catalog names to keep it out of incidental piece approval.
#[derive(Default)]
struct SkippedNames {
    basenames: HashSet<String>,
    stems: HashSet<String>,
}

impl SkippedNames {
    fn insert(&mut self, rom: &str, set: &str) {
        if let Some((basename, stem)) = crate::minerva::rom_search_names(rom, set) {
            self.basenames.insert(basename.to_ascii_lowercase());
            self.stems.insert(stem.to_ascii_lowercase());
            self.stems.insert(set.to_ascii_lowercase());
        }
    }

    fn matches(&self, path: &str) -> bool {
        if self.basenames.is_empty() {
            return false;
        }
        let filename = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
        self.basenames.contains(&filename)
            || (ArchiveFormat::from_name(&filename).is_some()
                && filename
                    .rsplit_once('.')
                    .is_some_and(|(stem, _)| self.stems.contains(stem)))
    }
}

fn member_index(file: &TorrentFile) -> (&str, usize) {
    (&file.info_hash, file.index)
}

fn member_path(file: &TorrentFile) -> (&str, &str) {
    (&file.info_hash, &file.path)
}

pub(super) fn output_bytes(plan: &Plan) -> Option<u128> {
    let targets: HashSet<_> = plan.torrent_piece_targets().iter().collect();
    if targets.is_empty() {
        return None;
    }
    plan.sets()
        .iter()
        .flat_map(|set| &set.roms)
        .filter(|rom| {
            !rom.skipped && torrent_source(rom).is_some_and(|file| targets.contains(file))
        })
        .try_fold(0, |total, rom| Some(total + u128::from(rom.size?)))
}

struct PreparedReview {
    targets: Vec<TorrentFile>,
    companions: Vec<TorrentFile>,
    retired: HashSet<String>,
    changes: Vec<(usize, Result<TorrentFile, &'static str>)>,
    transfer_bytes: Option<u128>,
}

impl Session {
    /// The CLI edits a portable plan one selection at a time. Rebuild the
    /// review on a draft so conflicts cannot partially change a saved choice.
    pub(super) fn apply_magnet_review(
        &mut self,
        row: usize,
        member: CheckedMember,
        window: std::ops::Range<u64>,
    ) -> io::Result<()> {
        let mut draft = Self::new(self.plan.clone(), None);
        let file = member.file.clone();
        let rom = draft
            .plan
            .sets_mut()
            .iter_mut()
            .flat_map(|set| &mut set.roms)
            .nth(row)
            .ok_or_else(super::dat_row_required)?;
        if let Some(reason) = rom.torrent_review_reason(&file) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, reason));
        }
        // A rechecked target replaces its prior observation. An unreviewed
        // locator must first become an ordinary candidate, never a companion.
        if draft.minerva_review.frozen.remove(&row).as_ref() != Some(&file) {
            rom.source = None;
        }
        rom.evidence = None;
        let mut retained = draft.minerva_review.retained_bytes();
        if !draft.minerva_review.record(row, member, &mut retained) {
            return Err(io::Error::other(REVIEW_LIMIT));
        }
        draft.refresh_minerva_review()?;
        for (index, (prior, edited)) in self
            .plan
            .sets()
            .iter()
            .flat_map(|set| &set.roms)
            .zip(draft.plan.sets().iter().flat_map(|set| &set.roms))
            .enumerate()
        {
            if (index == row && torrent_source(edited) != Some(&file))
                || (index != row && prior.source != edited.source)
            {
                return Err(io::Error::other(CHANGED_NEIGHBOR));
            }
        }
        draft.plan.record_torrent_window(&file, window)?;
        *self = Self::new(draft.plan, None);
        Ok(())
    }

    pub fn torrent_batch_review(&self) -> Option<TorrentBatchReview<'_>> {
        let scoped = self.regional_plan();
        let plan = scoped.map_or(&self.plan, |scope| &scope.plan);
        let targets = plan.torrent_piece_targets();
        (!targets.is_empty()).then(|| TorrentBatchReview {
            targets,
            companions: plan.torrent_piece_companions(),
            transfer_bytes: scoped.map_or(self.minerva_review.transfer_bytes, |scope| {
                scope.torrent_bytes
            }),
            output_bytes: scoped.map_or(self.minerva_review.output_bytes, |scope| {
                scope.torrent_output_bytes
            }),
        })
    }

    pub(super) fn checked_piece_bytes(&self, row: usize, file: &TorrentFile) -> Option<u64> {
        self.minerva_review
            .checked
            .get(&row)
            .filter(|member| &member.file == file)
            .map(|member| member.transfer_bytes)
    }

    pub(super) fn refresh_minerva_review(&mut self) -> io::Result<()> {
        self.invalidate_regional_plan();
        if self.minerva_review.checked.is_empty() && self.plan.torrent_piece_targets().is_empty() {
            return Ok(());
        }
        let prepared = self.minerva_review.prepare(&self.plan, false);
        let mut changes: BTreeMap<_, _> = prepared.changes.into_iter().collect();
        let previous_targets: HashSet<_> =
            self.plan.torrent_piece_targets().iter().cloned().collect();
        let targets: HashSet<_> = prepared.targets.iter().collect();
        for (row, rom) in self
            .plan
            .sets_mut()
            .iter_mut()
            .flat_map(|set| &mut set.roms)
            .enumerate()
        {
            let choice = changes.remove(&row).or_else(|| {
                let file = torrent_source(rom)?;
                (previous_targets.contains(file) && !targets.contains(file))
                    .then_some(Err(CHANGED_NEIGHBOR))
            });
            let Some(choice) = choice else {
                continue;
            };
            let note = match choice {
                Ok(file) => {
                    rom.source = Some(ProviderLocator::BitTorrent(file));
                    self.saved_sources[row] = true;
                    self.checked_sources.record_search_check(row, Ok(()));
                    SearchNote::Candidate("Torrent file and boundary bytes checked")
                }
                Err(reason) => {
                    rom.source = None;
                    self.saved_sources[row] = false;
                    SearchNote::Review(reason)
                }
            };
            rom.evidence = None;
            if self.evidence.len() <= row {
                self.evidence
                    .resize_with(row + 1, || SearchNote::Unchecked("No source selected"));
            }
            if let (SearchNote::Minerva(listing), SearchNote::Review(reason)) =
                (&mut self.evidence[row], &note)
            {
                listing.review_reason = Some(reason);
            } else {
                self.evidence[row] = note;
            }
        }
        self.minerva_review
            .checked
            .retain(|_, member| !prepared.retired.contains(&member.file.info_hash));
        self.minerva_review
            .frozen
            .retain(|_, file| !prepared.retired.contains(&file.info_hash));
        let strict: HashSet<_> = previous_targets
            .into_iter()
            .chain(prepared.targets.iter().cloned())
            .collect();
        if let Err(error) = self
            .plan
            .set_torrent_piece_review(prepared.targets, prepared.companions)
        {
            // Never let a failed review rebuild turn its batch selections into
            // legacy single-file approvals.
            for (row, rom) in self
                .plan
                .sets_mut()
                .iter_mut()
                .flat_map(|set| &mut set.roms)
                .enumerate()
            {
                if matches!(&rom.source, Some(ProviderLocator::BitTorrent(file)) if strict.contains(file))
                {
                    rom.source = None;
                    self.saved_sources[row] = false;
                    if let Some(note) = self.evidence.get_mut(row) {
                        *note = SearchNote::Review(
                            "The torrent selection changed. Find and check torrents again.",
                        );
                    }
                }
            }
            self.plan.set_torrent_piece_review(Vec::new(), Vec::new())?;
            self.minerva_review.checked.clear();
            self.minerva_review.frozen.clear();
            self.minerva_review.transfer_bytes = None;
            self.minerva_review.output_bytes = None;
            return Err(error);
        }
        self.minerva_review.transfer_bytes =
            crate::batch::saved_torrent_bytes(&self.plan).or(prepared.transfer_bytes);
        self.minerva_review.output_bytes = output_bytes(&self.plan);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_session() -> io::Result<(tempfile::TempDir, Session)> {
        let root = tempfile::tempdir()?;
        let dat = root.path().join("batch.dat");
        std::fs::write(
            &dat,
            r#"<datafile>
                <game name="first"><rom name="first.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/></game>
                <game name="second"><rom name="second.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/></game>
            </datafile>"#,
        )?;
        Ok((root, Session::open_dat(&dat)?))
    }

    fn file(index: usize, path: &str) -> TorrentFile {
        TorrentFile {
            info_hash: "0".repeat(40),
            index,
            path: path.to_owned(),
            size: 3,
        }
    }

    #[test]
    fn deselection_recomputes_review_without_turning_a_skipped_target_into_a_companion()
    -> io::Result<()> {
        let (root, mut session) = test_session()?;
        let first = file(0, "first.bin");
        let second = file(1, "second.bin");
        let companion = file(2, "companion.bin");
        session.minerva_review.checked.extend([
            (
                0,
                CheckedMember {
                    file: first.clone(),
                    companions: vec![second.clone(), companion.clone()],
                    transfer_bytes: 8,
                },
            ),
            (
                1,
                CheckedMember {
                    file: second.clone(),
                    companions: vec![first.clone(), companion.clone()],
                    transfer_bytes: 8,
                },
            ),
        ]);
        session.mark_selection_changed()?;
        let review = session.torrent_batch_review().unwrap();
        assert_eq!(review.targets, [first.clone(), second.clone()]);
        assert_eq!(review.companions, std::slice::from_ref(&companion));
        assert_eq!(review.transfer_bytes, Some(16));
        assert_eq!(review.output_bytes, Some(6));
        assert_eq!(session.estimate().transfer_bytes, 16);

        session.set_skipped(1, true)?;
        assert!(session.torrent_batch_review().is_none());
        assert!(!session.can_start_download());
        assert!(session.review_rows().next().unwrap().discovery_needs_review);
        session.set_skipped(1, false)?;
        assert_eq!(session.torrent_batch_review().unwrap().targets.len(), 2);
        let workspace = root.path().join("workspace");
        let preferences = super::super::SourcePreferences::with_enabled_sources(&[
            super::super::SourceId::BitTorrentMagnet,
        ]);
        session.approve_workspace(&workspace, &preferences)?;
        let (mut reopened, _) = Session::open_workspace(&workspace)?;
        let review = reopened.torrent_batch_review().unwrap();
        assert_eq!(review.targets.len(), 2);
        assert_eq!(review.companions.len(), 1);
        assert_eq!(review.transfer_bytes, None);
        let estimate = reopened.estimate();
        assert_eq!(estimate.unknown_transfers, 2);
        assert_eq!(estimate.torrent_members, 2);
        assert_eq!(estimate.torrent_member_bytes, 6);
        assert_eq!(estimate.missing_piece_windows, 2);
        assert_eq!(estimate.unknown_file_sizes, 0);
        assert_eq!(estimate.torrent_boundary_bytes, None);
        reopened.set_skipped(1, true)?;
        assert!(reopened.torrent_batch_review().is_none());
        assert!(!reopened.can_start_download());
        reopened.minerva_review.checked.insert(
            0,
            CheckedMember {
                file: first,
                companions: vec![second, companion],
                transfer_bytes: 8,
            },
        );
        reopened.mark_selection_changed()?;
        assert!(reopened.torrent_batch_review().is_none());
        assert!(!reopened.can_start_download());

        session.set_skipped(1, true)?;
        session
            .minerva_review
            .discard_unselected_checks(&session.plan);
        session.set_skipped(1, false)?;
        assert!(
            !session.can_start_download(),
            "a new search superseded the old unselected checks"
        );
        Ok(())
    }

    #[test]
    fn reopened_target_never_becomes_legacy_when_another_row_matches_it() -> io::Result<()> {
        let (root, mut session) = test_session()?;
        let target = file(0, "first.bin");
        let companion = file(2, "companion.bin");
        session.minerva_review.checked.insert(
            0,
            CheckedMember {
                file: target.clone(),
                companions: vec![companion.clone()],
                transfer_bytes: 6,
            },
        );
        session.mark_selection_changed()?;
        let plan = root.path().join("portable.json");
        session.export_plan(&plan)?;
        let mut reopened = Session::open_plan(&plan)?;
        reopened.minerva_review.checked.insert(
            1,
            CheckedMember {
                file: target.clone(),
                companions: vec![companion.clone()],
                transfer_bytes: 6,
            },
        );
        reopened.mark_selection_changed()?;
        assert_eq!(reopened.review_rows().nth(1).unwrap().file_path, None);
        reopened.set_skipped(1, true)?;
        let review = reopened.torrent_batch_review().unwrap();
        assert_eq!(review.targets, [target]);
        assert_eq!(review.companions, [companion]);
        Ok(())
    }

    #[test]
    fn a_skipped_dat_name_already_without_an_exact_source_cannot_be_a_companion() -> io::Result<()>
    {
        let (_root, mut session) = test_session()?;
        session.set_skipped(1, true)?;
        session.minerva_review.checked.insert(
            0,
            CheckedMember {
                file: file(0, "collection/first.bin"),
                companions: vec![file(1, "collection/SECOND.zip")],
                transfer_bytes: 6,
            },
        );
        session.mark_selection_changed()?;
        assert!(!session.can_start_download());
        assert!(session.review_rows().next().unwrap().discovery_needs_review);
        Ok(())
    }

    #[test]
    fn skipping_a_dat_name_retires_a_companion_in_a_reopened_plan() -> io::Result<()> {
        let (root, mut session) = test_session()?;
        session.minerva_review.checked.insert(
            0,
            CheckedMember {
                file: file(0, "collection/first.bin"),
                companions: vec![file(1, "collection/second.zip")],
                transfer_bytes: 6,
            },
        );
        session.mark_selection_changed()?;
        let plan = root.path().join("prepared.json");
        session.export_plan(&plan)?;
        let mut reopened = Session::open_plan(&plan)?;
        assert_eq!(reopened.torrent_batch_review().unwrap().companions.len(), 1);
        reopened.set_skipped(1, true)?;
        assert!(!reopened.can_start_download());
        assert!(reopened.torrent_batch_review().is_none());
        Ok(())
    }

    #[test]
    fn duplicate_review_candidates_stay_unselected() -> io::Result<()> {
        let (_root, mut session) = test_session()?;
        for row in 0..2 {
            session.minerva_review.checked.insert(
                row,
                CheckedMember {
                    file: file(0, "same.bin"),
                    companions: Vec::new(),
                    transfer_bytes: 3,
                },
            );
        }
        session.mark_selection_changed()?;
        assert!(session.torrent_batch_review().is_none());
        assert!(session.review_rows().all(|row| row.discovery_needs_review));
        Ok(())
    }

    #[test]
    fn manual_magnets_keep_companions_and_count_shared_pieces_once() -> io::Result<()> {
        let (root, mut session) = test_session()?;
        let first = file(0, "first.bin");
        let second = file(1, "second.bin");
        let other = file(2, "boundary.bin");
        let select_first = || CheckedMember {
            file: first.clone(),
            companions: vec![second.clone(), other.clone()],
            transfer_bytes: 8,
        };
        session.apply_magnet_review(0, select_first(), 0..8)?;
        let path = root.path().join("manual.json");
        session.save(&path)?;
        let mut saved = Session::open_plan(&path)?;
        let original = saved.saved_plan_sha256().unwrap().to_owned();
        let review = saved.torrent_batch_review().unwrap();
        assert_eq!(review.targets, std::slice::from_ref(&first));
        assert_eq!(review.companions, [second.clone(), other.clone()]);
        assert_eq!(
            (review.transfer_bytes, review.output_bytes),
            (Some(8), Some(3))
        );
        assert_eq!(saved.estimate().transfer_bytes, 8);
        assert_eq!(saved.estimate().torrent_member_bytes, 3);
        assert_eq!(saved.estimate().torrent_boundary_bytes, Some(5));
        let sharing = saved.torrent_sharing_review(None);
        assert_eq!(sharing[0].members.len(), 1);
        assert_eq!(sharing[0].members[0].index, 0);

        saved.apply_magnet_review(
            1,
            CheckedMember {
                file: second.clone(),
                companions: vec![first, other.clone()],
                transfer_bytes: 8,
            },
            0..8,
        )?;
        assert!(saved.saved_plan_sha256().is_none());
        let second_path = root.path().join("both.json");
        saved.save(&second_path)?;
        assert_ne!(saved.saved_plan_sha256(), Some(original.as_str()));
        let mut both = Session::open_plan(&second_path)?;
        let review = both.torrent_batch_review().unwrap();
        assert_eq!(review.targets.len(), 2);
        assert_eq!(review.companions, [other]);
        assert_eq!(
            (review.transfer_bytes, review.output_bytes),
            (Some(8), Some(6))
        );
        let view =
            crate::run_plan::RunView::new(crate::run_plan::BorrowedPlan::Single(&both.plan))?;
        let estimate = crate::batch::estimate_run(&view);
        assert_eq!(
            (estimate.transfer_bytes, estimate.unknown_transfers),
            (8, 0)
        );
        assert_eq!(estimate.torrent_member_bytes, 6);
        assert_eq!(estimate.torrent_boundary_bytes, Some(2));
        both.set_skipped(1, true)?;
        assert!(both.torrent_batch_review().is_none());
        assert!(!both.can_start_download());
        assert!(both.saved_plan_sha256().is_none());
        Ok(())
    }

    #[test]
    fn manual_magnet_conflict_leaves_the_saved_selection_unchanged() -> io::Result<()> {
        let (root, mut session) = test_session()?;
        session.set_skipped(1, true)?;
        session.save(&root.path().join("skipped.json"))?;
        let before = session.plan.clone();
        let fingerprint = session.saved_plan_sha256().map(str::to_owned);
        let result = session.apply_magnet_review(
            0,
            CheckedMember {
                file: file(0, "first.bin"),
                companions: vec![file(1, "second.bin")],
                transfer_bytes: 6,
            },
            0..6,
        );
        assert!(result.is_err());
        assert_eq!(session.plan, before);
        assert_eq!(session.saved_plan_sha256(), fingerprint.as_deref());
        Ok(())
    }
}
