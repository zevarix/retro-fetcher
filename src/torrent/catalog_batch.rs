//! Bound metadata-only checks for unique catalog members, grouped by torrent.

use std::collections::{BTreeMap, HashMap};
use std::io::{self, Write};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use librqbit::ListOnlyResponse;

use super::piece_review::{PieceReview, is_regular_member};
use super::{TorrentFile, check_stopped, resolve_with_timeout, runtime, start_session};

pub(crate) const MAX_BATCH_TORRENTS: usize = 16;
pub(crate) const MAX_BATCH_MEMBERS: usize = 8_192;
const BATCH_TIMEOUT: Duration = Duration::from_secs(90);
const GROUP_TIMEOUT: Duration = Duration::from_secs(30);
// Many tiny files can share a piece. Bound repeated neighbor lookups and copies
// across the batch in addition to the underlying metainfo and target limits.
const MAX_BATCH_COVERAGE_STEPS: usize = MAX_BATCH_MEMBERS * 32;
const MAX_BATCH_COVERAGE_PATH_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const BATCH_LIMIT: &str =
    "Torrent metadata check reached its batch limit. Retry the remaining candidates.";

pub(crate) struct CatalogMember {
    pub(crate) row: usize,
    pub(crate) path: String,
    pub(crate) expected_index: Option<usize>,
}

pub(crate) type CatalogGroups = BTreeMap<String, Vec<CatalogMember>>;
pub(crate) type MemberChecks = BTreeMap<usize, Result<CheckedMember, &'static str>>;

#[derive(Clone)]
pub(crate) struct CheckedMember {
    pub(crate) file: TorrentFile,
    pub(crate) companions: Vec<TorrentFile>,
    /// Full piece window for this target, including neighboring fragments.
    pub(crate) transfer_bytes: u64,
}

struct CoverageBudget {
    steps: usize,
    path_bytes: usize,
}

impl Default for CoverageBudget {
    fn default() -> Self {
        Self {
            steps: MAX_BATCH_COVERAGE_STEPS,
            path_bytes: MAX_BATCH_COVERAGE_PATH_BYTES,
        }
    }
}

// Keep validated, list-only responses through the subsequent piece checks.
// Evict older observations on capacity pressure, never pending catalog work.
#[derive(Default)]
pub(crate) struct MetadataCache {
    listings: BTreeMap<String, io::Result<ListOnlyResponse>>,
    bytes: usize,
    files: usize,
}

impl MetadataCache {
    pub(crate) fn resolve(
        &mut self,
        hash: &str,
        stopped: &AtomicBool,
        before: &mut dyn FnMut(
            crate::discovery_diagnostics::DiscoverySourcePhase,
        ) -> io::Result<()>,
    ) -> io::Result<(&ListOnlyResponse, bool)> {
        let fresh = !self.listings.contains_key(hash);
        if fresh {
            before(crate::discovery_diagnostics::DiscoverySourcePhase::TorrentMetadata)?;
            let result = super::inspect_listing(hash, stopped, Ok);
            if result
                .as_ref()
                .is_err_and(|error| error.kind() == io::ErrorKind::Interrupted)
            {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let (bytes, files) = result.as_ref().map_or((0, 0), |listing| {
                (
                    listing.torrent_bytes.len(),
                    listing.info.iter_file_details().count(),
                )
            });
            if self.bytes + bytes > super::MAX_METADATA_BYTES
                || self.files + files > super::MAX_TORRENT_FILES
                || self.listings.len() >= MAX_BATCH_TORRENTS
            {
                self.listings.clear();
                self.bytes = 0;
                self.files = 0;
            }
            self.bytes += bytes;
            self.files += files;
            self.listings.insert(hash.to_owned(), result);
        }
        self.listings[hash]
            .as_ref()
            .map(|listing| (listing, fresh))
            .map_err(|error| io::Error::new(error.kind(), "MiNERVA torrent metadata unavailable"))
    }
}

pub(crate) fn inspect(
    cache: &MetadataCache,
    groups: &CatalogGroups,
    stopped: &AtomicBool,
    output: &mut impl Write,
    completed: &mut MemberChecks,
) -> io::Result<()> {
    check_stopped(stopped)?;
    if groups.is_empty() {
        return Ok(());
    }
    let mut budget = CoverageBudget::default();
    let deadline = Instant::now() + BATCH_TIMEOUT;
    let mut missing = Vec::new();
    for (hash, members) in groups {
        check_stopped(stopped)?;
        if let Some(Ok(listing)) = cache.listings.get(hash) {
            writeln!(
                output,
                "Checking {} candidates against indexed torrent metadata.",
                members.len()
            )?;
            check_members(listing, members, &mut budget, stopped, deadline, completed)?;
        } else {
            missing.push((hash, members));
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    let directory = tempfile::tempdir()?;
    runtime()?.block_on(async {
        let session = start_session(directory.path(), Some(super::ephemeral_dht_config())).await?;
        let result = async {
            for (group, &(hash, members)) in missing.iter().enumerate() {
                check_stopped(stopped)?;
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    completed.extend(members.iter().map(|member| (member.row, Err(BATCH_LIMIT))));
                    continue;
                }
                writeln!(output, "Checking torrent {}/{} ({} file candidates)", group + 1, missing.len(), members.len())?;
                output.flush()?;
                match resolve_with_timeout(&session, hash, &[], stopped, remaining.min(GROUP_TIMEOUT)).await {
                    Ok(listing) => check_members(&listing, members, &mut budget, stopped, deadline, completed)?,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => return Err(error),
                    Err(_) => {
                        completed.extend(members.iter().map(|member| {
                            (member.row, Err("Torrent metadata is unavailable. Retry this candidate when peers are reachable."))
                        }));
                    }
                }
            }
            Ok(())
        }
        .await;
        session.stop().await;
        result
    })
}

fn check_members(
    listing: &ListOnlyResponse,
    members: &[CatalogMember],
    budget: &mut CoverageBudget,
    stopped: &AtomicBool,
    deadline: Instant,
    completed: &mut MemberChecks,
) -> io::Result<()> {
    let Ok(review) = PieceReview::new(listing) else {
        completed.extend(members.iter().map(|member| {
            (
                member.row,
                Err("Torrent metadata has an invalid file or piece layout."),
            )
        }));
        return Ok(());
    };
    with_catalog(review, listing.info_hash.as_string(), stopped, |catalog| {
        for member in members {
            check_stopped(stopped)?;
            let result = if Instant::now() >= deadline {
                Err(BATCH_LIMIT)
            } else {
                catalog.check(member, budget)
            };
            completed.insert(member.row, result);
        }
        Ok(())
    })
}

/// Resolve one explicit magnet index using the same bounded companion and
/// regular-file checks as catalog discovery, with no second peer lookup.
pub(crate) fn inspect_magnet(
    magnet: &str,
    index: Option<usize>,
    stopped: &AtomicBool,
) -> io::Result<(CheckedMember, std::ops::Range<u64>)> {
    let (hash, index) = super::reviewed_selection(magnet, index)?;
    super::inspect_listing(&hash, stopped, |listing| {
        let review = PieceReview::new(&listing)?;
        with_catalog(review, listing.info_hash.as_string(), stopped, |catalog| {
            catalog
                .check_index(index, &mut CoverageBudget::default())
                .map_err(super::invalid)
        })
    })
}

fn with_catalog<T>(
    review: PieceReview<'_>,
    hash: String,
    stopped: &AtomicBool,
    inspect: impl FnOnce(&MemberCatalog<'_, '_>) -> io::Result<T>,
) -> io::Result<T> {
    let mut paths = Vec::with_capacity(review.files().len());
    for file in review.files() {
        check_stopped(stopped)?;
        paths.push(raw_path(file.details.filename.iter_components_bytes()));
    }
    let mut by_path = HashMap::new();
    for (index, path) in paths.iter().enumerate() {
        if let Some(path) = path.as_deref() {
            by_path
                .entry(path)
                .and_modify(|index| *index = None)
                .or_insert(Some(index));
        }
    }
    let catalog = MemberCatalog {
        review,
        hash,
        paths: &paths,
        by_path,
    };
    inspect(&catalog)
}

struct MemberCatalog<'a, 'm> {
    review: PieceReview<'m>,
    hash: String,
    paths: &'a [Option<String>],
    by_path: HashMap<&'a str, Option<usize>>,
}

impl MemberCatalog<'_, '_> {
    fn check(
        &self,
        member: &CatalogMember,
        budget: &mut CoverageBudget,
    ) -> Result<CheckedMember, &'static str> {
        let index = self
            .by_path
            .get(member.path.as_str())
            .ok_or("Torrent metadata does not contain the exact MiNERVA catalog path.")?
            .ok_or("Torrent metadata contains multiple files at the MiNERVA catalog path.")?;
        if member
            .expected_index
            .is_some_and(|expected| expected != index)
        {
            return Err("Torrent metadata does not match the MiNERVA catalog index.");
        }
        self.check_index(index, budget).map(|(member, _)| member)
    }

    fn check_index(
        &self,
        index: usize,
        budget: &mut CoverageBudget,
    ) -> Result<(CheckedMember, std::ops::Range<u64>), &'static str> {
        if index >= self.review.files().len() {
            return Err("The magnet file index is missing from the torrent");
        }
        let file = self.locator(index, budget)?;
        let touched = self
            .review
            .touched_files(index)
            .ok_or("Torrent metadata has an invalid file or piece layout.")?;
        budget.steps = budget.steps.checked_sub(touched.len()).ok_or(BATCH_LIMIT)?;
        let companions = touched
            .filter(|&touched| touched != index && self.review.files()[touched].details.len != 0)
            .map(|index| self.locator(index, budget))
            .collect::<Result<Vec<_>, _>>()?;
        let reviewed = companions.iter().collect::<Vec<_>>();
        let window = self.review.verify(&file, &reviewed).map_err(
            |_| "Torrent boundary pieces could not be covered by the exact regular files.",
        )?;
        Ok((
            CheckedMember {
                file,
                companions,
                transfer_bytes: window.end - window.start,
            },
            window,
        ))
    }

    fn locator(
        &self,
        index: usize,
        budget: &mut CoverageBudget,
    ) -> Result<TorrentFile, &'static str> {
        let details = &self.review.files()[index].details;
        let path = self.paths[index]
            .as_deref()
            .ok_or("A torrent piece includes an unsupported member path.")?;
        if !is_regular_member(details) {
            return Err("A torrent piece includes a member that is not a supported regular file.");
        }
        if self.by_path.get(path) != Some(&Some(index)) {
            return Err("A torrent piece includes a path shared by multiple files.");
        }
        budget.path_bytes = budget
            .path_bytes
            .checked_sub(path.len())
            .ok_or(BATCH_LIMIT)?;
        let file = TorrentFile {
            info_hash: self.hash.clone(),
            index,
            path: path.to_owned(),
            size: details.len,
        };
        file.validate()
            .map_err(|_| "A torrent piece includes an unsupported member path or size.")?;
        Ok(file)
    }
}

pub(crate) fn raw_path<'a>(components: impl Iterator<Item = &'a [u8]>) -> Option<String> {
    let mut path = String::new();
    for component in components {
        let component = std::str::from_utf8(component).ok()?;
        if component.is_empty() || component.contains(['/', '\\']) {
            return None;
        }
        if !path.is_empty() {
            path.push('/');
        }
        path.push_str(component);
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::torrent::piece_review::tests::listing;

    fn member(row: usize, path: &str, expected_index: usize) -> CatalogMember {
        CatalogMember {
            row,
            path: path.into(),
            expected_index: Some(expected_index),
        }
    }

    fn check_fixture(
        listing: &ListOnlyResponse,
        members: &[CatalogMember],
        mut budget: CoverageBudget,
    ) -> MemberChecks {
        let mut completed = MemberChecks::new();
        check_members(
            listing,
            members,
            &mut budget,
            &AtomicBool::new(false),
            Instant::now() + BATCH_TIMEOUT,
            &mut completed,
        )
        .unwrap();
        completed
    }

    #[test]
    fn reports_only_exact_members_in_the_target_window_and_counts_boundary_bytes() {
        let listing = listing(&[
            ("earlier.bin", 8, ""),
            ("nested/Left.bin", 2, ""),
            ("empty.bin", 0, ""),
            ("target.bin", 3, ""),
            ("right.bin", 3, ""),
            ("final.bin", 2, ""),
        ]);
        let completed = check_fixture(
            &listing,
            &[
                member(0, "target.bin", 3),
                member(1, "target.bin", 4),
                member(2, "final.bin", 5),
            ],
            CoverageBudget::default(),
        );
        let target = completed[&0].as_ref().unwrap();
        assert_eq!(
            (target.file.index, target.file.size, target.transfer_bytes),
            (3, 3, 8)
        );
        assert_eq!(
            target
                .companions
                .iter()
                .map(|file| (file.index, file.path.as_str(), file.size))
                .collect::<Vec<_>>(),
            [(1, "nested/Left.bin", 2), (4, "right.bin", 3)]
        );
        assert!(
            target
                .companions
                .iter()
                .all(|file| file.info_hash == target.file.info_hash)
        );
        assert_eq!(
            completed[&1].as_ref().err(),
            Some(&"Torrent metadata does not match the MiNERVA catalog index.")
        );
        let final_member = completed[&2].as_ref().unwrap();
        assert_eq!(final_member.transfer_bytes, 2);
        assert!(final_member.companions.is_empty());
    }

    #[test]
    fn manual_index_checks_both_boundaries_and_rejects_an_absent_target() -> io::Result<()> {
        let listing = listing(&[("prefix", 6, ""), ("target", 3, ""), ("suffix", 1, "")]);
        with_catalog(
            PieceReview::new(&listing)?,
            listing.info_hash.as_string(),
            &AtomicBool::new(false),
            |catalog| {
                let (checked, window) = catalog
                    .check_index(1, &mut CoverageBudget::default())
                    .unwrap();
                assert_eq!(window, 0..10);
                assert_eq!(checked.transfer_bytes, 10);
                assert_eq!(checked.file.path, "target");
                assert_eq!(
                    checked
                        .companions
                        .iter()
                        .map(|file| file.index)
                        .collect::<Vec<_>>(),
                    [0, 2]
                );
                assert!(
                    catalog
                        .check_index(3, &mut CoverageBudget::default())
                        .is_err()
                );
                Ok(())
            },
        )
    }

    #[test]
    fn rejects_unsupported_or_ambiguous_neighbors() {
        for files in [
            [
                ("neighbor.bin", 4, "p"),
                ("target.bin", 4, ""),
                ("unrelated.bin", 8, ""),
            ],
            [
                ("neighbor.bin", 4, ""),
                ("target.bin", 4, ""),
                ("neighbor.bin", 8, "p"),
            ],
        ] {
            let listing = listing(&files);
            let completed = check_fixture(
                &listing,
                &[member(0, "target.bin", 1)],
                CoverageBudget::default(),
            );
            assert!(completed[&0].is_err());
        }
    }

    #[test]
    fn caps_repeated_neighbor_work_without_dropping_a_completed_check() {
        let listing = listing(&[("left.bin", 4, ""), ("right.bin", 4, "")]);
        let completed = check_fixture(
            &listing,
            &[member(0, "left.bin", 0), member(1, "right.bin", 1)],
            CoverageBudget {
                steps: 2,
                path_bytes: MAX_BATCH_COVERAGE_PATH_BYTES,
            },
        );
        assert!(completed[&0].is_ok());
        assert_eq!(completed[&1].as_ref().err(), Some(&BATCH_LIMIT));
    }
}
