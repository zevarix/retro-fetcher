//! Ranks the evidence in ordered provider listings without reading file contents.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::io;

use serde::{Deserialize, Serialize};

use crate::github_releases::{GithubReleaseAsset, GithubReleaseListing};
use crate::https_manifest::HttpsManifestAsset;
use crate::internet_archive::{ItemListing, ListedFile};
use crate::package::ArchiveFormat;
use crate::plan::{ProviderLocator, Rom};
use crate::sources::SourceReview;

const MAX_AMBIGUITY_EXAMPLES: usize = 5;
const MAX_RAW_COMPARISONS: usize = 5_000_000;

pub(crate) struct CatalogMatches<'a> {
    scopes: Vec<ScopeIndex<'a>>,
    remaining_raw_comparisons: usize,
}

pub(crate) enum ListedScope {
    InternetArchive(ItemListing),
    GithubRelease(GithubReleaseListing),
    HttpsManifest {
        id: String,
        files: Vec<ListedManifestAsset>,
    },
}

pub(crate) struct ListedManifestAsset {
    pub(crate) asset: HttpsManifestAsset,
    pub(crate) host: String,
}

enum ScopeIndex<'a> {
    InternetArchive(ItemIndex<'a>),
    GithubRelease(ReleaseIndex<'a>),
    HttpsManifest(ManifestIndex<'a>),
}

#[derive(Clone, Copy)]
pub(crate) enum ListedCandidate<'a> {
    InternetArchive {
        item_id: &'a str,
        file: &'a ListedFile,
    },
    GithubRelease(&'a GithubReleaseAsset),
    HttpsManifest(&'a ListedManifestAsset),
}

impl<'a> ListedCandidate<'a> {
    pub(crate) fn provider_name(self) -> &'static str {
        match self {
            Self::InternetArchive { .. } => "Internet Archive",
            Self::GithubRelease(_) => "GitHub Releases",
            Self::HttpsManifest(_) => "Custom HTTPS",
        }
    }

    pub(crate) fn scope_label(self) -> Cow<'a, str> {
        match self {
            Self::InternetArchive { item_id, .. } => Cow::Borrowed(item_id),
            Self::GithubRelease(asset) => Cow::Owned(asset.scope.to_string()),
            Self::HttpsManifest(file) => Cow::Borrowed(&file.asset.manifest_id),
        }
    }

    pub(crate) fn file_path(self) -> &'a str {
        match self {
            Self::InternetArchive { file, .. } => &file.path,
            Self::GithubRelease(asset) => &asset.name,
            Self::HttpsManifest(file) => &file.asset.name,
        }
    }

    pub(crate) fn extra_review_bytes(self) -> usize {
        match self {
            Self::InternetArchive { file, .. } => file.md5.as_ref().map_or(0, String::len),
            Self::GithubRelease(asset) => asset.sha256.as_ref().map_or(0, String::len),
            Self::HttpsManifest(file) => {
                file.asset.asset_id.len() + file.asset.sha256.len() + file.host.len()
            }
        }
    }

    pub(crate) fn locator(self) -> ProviderLocator {
        match self {
            Self::InternetArchive { item_id, file } => ProviderLocator::InternetArchive {
                item_id: item_id.to_owned(),
                file_path: file.path.clone(),
                file_size: file.size,
                file_md5: file.md5.clone(),
            },
            Self::GithubRelease(asset) => ProviderLocator::GithubRelease(asset.clone()),
            Self::HttpsManifest(file) => ProviderLocator::HttpsManifest(file.asset.clone()),
        }
    }

    pub(crate) fn manifest_origin(self) -> Option<(&'a str, &'a str)> {
        match self {
            Self::HttpsManifest(file) => Some((&file.asset.asset_id, &file.host)),
            _ => None,
        }
    }
}

pub(crate) enum Match<'a> {
    Candidate {
        file: ListedCandidate<'a>,
        evidence: Evidence,
    },
    Ambiguous {
        first: ListedCandidate<'a>,
        evidence: Evidence,
        total: usize,
        examples: Vec<ListedCandidate<'a>>,
    },
    Review(&'static str),
    Unresolved,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Evidence {
    RomPackage,
    SetPackage,
    Name,
    NameAndSize,
    Md5,
    Sha1,
    Sha256,
}

impl Evidence {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::RomPackage => "package name matches ROM stem",
            Self::SetPackage => "package name matches set",
            Self::Name => "filename match",
            Self::NameAndSize => "filename and listing size match",
            Self::Md5 => "listing MD5 matches",
            Self::Sha1 => "listing SHA-1 matches",
            Self::Sha256 => "listing SHA-256 matches",
        }
    }
}

impl<'a> CatalogMatches<'a> {
    pub(crate) fn archive(listing: &'a ItemListing) -> Self {
        Self {
            scopes: vec![ScopeIndex::InternetArchive(ItemIndex::new(listing))],
            remaining_raw_comparisons: MAX_RAW_COMPARISONS,
        }
    }

    pub(crate) fn new(listings: &'a [ListedScope]) -> Self {
        Self {
            scopes: listings
                .iter()
                .map(|listing| match listing {
                    ListedScope::InternetArchive(item) => {
                        ScopeIndex::InternetArchive(ItemIndex::new(item))
                    }
                    ListedScope::GithubRelease(release) => {
                        ScopeIndex::GithubRelease(ReleaseIndex::new(release))
                    }
                    ListedScope::HttpsManifest { id, files } => {
                        ScopeIndex::HttpsManifest(ManifestIndex::new(id, files))
                    }
                })
                .collect(),
            remaining_raw_comparisons: MAX_RAW_COMPARISONS,
        }
    }

    /// A cancellable catalog pass starts a new comparison budget per row.
    /// Bounded suggestion probes retain their existing cumulative budget.
    pub(crate) fn begin_row(&mut self) {
        self.remaining_raw_comparisons = MAX_RAW_COMPARISONS;
    }

    pub(crate) fn find(&mut self, set_name: &str, rom: &Rom) -> io::Result<Match<'a>> {
        let mut review = None;
        for found in self.find_each(set_name, rom) {
            match found? {
                Match::Unresolved => {}
                Match::Review(reason) => {
                    review.get_or_insert(reason);
                }
                matched => return Ok(matched),
            }
        }
        Ok(review.map_or(Match::Unresolved, Match::Review))
    }

    pub(crate) fn find_each<'query>(
        &'query mut self,
        set_name: &str,
        rom: &'query Rom,
    ) -> impl Iterator<Item = io::Result<Match<'a>>> + 'query {
        let name = basename(&rom.name).to_ascii_lowercase();
        let sha1 = rom.hashes.sha1.as_deref().map(str::to_ascii_lowercase);
        let md5 = rom.hashes.md5.as_deref().map(str::to_ascii_lowercase);
        let sha256 = rom.hashes.sha256.as_deref().map(str::to_ascii_lowercase);
        let stem = name
            .rsplit_once('.')
            .filter(|(stem, _)| !stem.is_empty())
            .map_or(name.as_str(), |(stem, _)| stem);
        let standalone_format = ArchiveFormat::from_name(&name);
        let set_packages = package_names(&set_name.to_ascii_lowercase(), standalone_format);
        let rom_packages = package_names(stem, standalone_format);

        let remaining = &mut self.remaining_raw_comparisons;
        self.scopes.iter().map(move |scope| match scope {
            ScopeIndex::InternetArchive(item) => {
                let raw = item.find_raw(rom, &name, sha1.as_deref(), md5.as_deref(), remaining)?;
                Ok(raw
                    .or_else(|| {
                        find_package(&item.names, &set_packages, &rom_packages, |file| {
                            item.candidate(file)
                        })
                    })
                    .unwrap_or(Match::Unresolved))
            }
            ScopeIndex::GithubRelease(release) => {
                release.find_raw(rom, &name, sha256.as_deref(), remaining)
            }
            ScopeIndex::HttpsManifest(manifest) => {
                let raw = manifest.find_raw(rom, &name, sha256.as_deref(), remaining)?;
                if matches!(raw, Match::Review(_) | Match::Unresolved)
                    && let Some(package) = manifest.find_package(rom, &set_packages, &rom_packages)
                {
                    return Ok(package);
                }
                Ok(raw)
            }
        })
    }

    pub(crate) fn check_selection(
        &self,
        source: &ProviderLocator,
        rom: &Rom,
    ) -> Option<Result<(), SourceReview>> {
        self.scopes.iter().find_map(|scope| match (scope, source) {
            (
                ScopeIndex::InternetArchive(item),
                ProviderLocator::InternetArchive {
                    item_id, file_path, ..
                },
            ) if item.item_id == item_id => Some(match item.paths.get(file_path.as_str()) {
                Some(file) if source.matches_listing(file.size, file.md5.as_deref()) => Ok(()),
                Some(_) => Err(SourceReview::Changed),
                None => Err(SourceReview::Unavailable),
            }),
            (ScopeIndex::GithubRelease(release), ProviderLocator::GithubRelease(asset))
                if release.listing.scope == asset.scope =>
            {
                Some(release.check_selection(asset, rom))
            }
            (ScopeIndex::HttpsManifest(manifest), ProviderLocator::HttpsManifest(asset))
                if manifest.id == asset.manifest_id =>
            {
                Some(manifest.check_selection(asset, rom))
            }
            _ => None,
        })
    }

    pub(crate) fn manifest_origin(&self, saved: &HttpsManifestAsset) -> Option<(&str, &str)> {
        self.scopes.iter().find_map(|scope| match scope {
            ScopeIndex::HttpsManifest(manifest) if manifest.id == saved.manifest_id => manifest
                .ids
                .get(saved.asset_id.as_str())
                .filter(|file| file.asset == *saved)
                .and_then(|file| ListedCandidate::HttpsManifest(file).manifest_origin()),
            _ => None,
        })
    }
}

struct ItemIndex<'a> {
    item_id: &'a str,
    paths: HashMap<&'a str, &'a ListedFile>,
    names: HashMap<String, Vec<&'a ListedFile>>,
    sha1: HashMap<&'a str, Vec<&'a ListedFile>>,
    md5: HashMap<&'a str, Vec<&'a ListedFile>>,
}

impl<'a> ItemIndex<'a> {
    fn new(listing: &'a ItemListing) -> Self {
        let mut index = Self {
            item_id: &listing.item_id,
            paths: HashMap::new(),
            names: HashMap::new(),
            sha1: HashMap::new(),
            md5: HashMap::new(),
        };
        for file in &listing.files {
            index.paths.insert(file.path.as_str(), file);
            let name = basename(&file.path).to_ascii_lowercase();
            index.names.entry(name).or_default().push(file);
            if let Some(digest) = &file.sha1 {
                index.sha1.entry(digest).or_default().push(file);
            }
            if let Some(digest) = &file.md5 {
                index.md5.entry(digest).or_default().push(file);
            }
        }
        index
    }

    fn candidate(&self, file: &'a ListedFile) -> ListedCandidate<'a> {
        ListedCandidate::InternetArchive {
            item_id: self.item_id,
            file,
        }
    }

    fn find_raw(
        &self,
        rom: &Rom,
        name: &str,
        sha1: Option<&str>,
        md5: Option<&str>,
        remaining_raw_comparisons: &mut usize,
    ) -> io::Result<Option<Match<'a>>> {
        for (digest, index, evidence) in [
            (sha1, &self.sha1, Evidence::Sha1),
            (md5, &self.md5, Evidence::Md5),
        ] {
            let Some(files) = digest.and_then(|digest| index.get(digest)) else {
                continue;
            };
            charge_raw_comparisons(remaining_raw_comparisons, files.len())?;
            let candidates = files
                .iter()
                .copied()
                .filter(|file| ArchiveFormat::for_member(&file.path, name).is_none())
                .filter(|file| compatible_raw_file(rom, file))
                .map(|file| (self.candidate(file), evidence));
            if let Some(found) = best_match(candidates) {
                return Ok(Some(found));
            }
        }

        let Some(files) = self.names.get(name) else {
            return Ok(None);
        };
        charge_raw_comparisons(remaining_raw_comparisons, files.len())?;
        let candidates = files
            .iter()
            .copied()
            .filter(|file| compatible_raw_file(rom, file))
            .map(|file| {
                let evidence = if rom.size.is_some() && rom.size == file.size {
                    Evidence::NameAndSize
                } else {
                    Evidence::Name
                };
                (self.candidate(file), evidence)
            });
        Ok(best_match(candidates))
    }
}

fn find_package<'a, File>(
    files_by_name: &HashMap<String, Vec<&'a File>>,
    set_packages: &[Option<String>; ArchiveFormat::ALL.len()],
    rom_packages: &[Option<String>; ArchiveFormat::ALL.len()],
    candidate: impl Fn(&'a File) -> ListedCandidate<'a>,
) -> Option<Match<'a>> {
    // Package metadata describes the container. The DAT describes the member.
    for (names, evidence) in [
        (set_packages, Evidence::SetPackage),
        (rom_packages, Evidence::RomPackage),
    ] {
        let files = names.each_ref().map(|name| {
            name.as_ref()
                .and_then(|name| files_by_name.get(name))
                .map_or(&[][..], Vec::as_slice)
        });
        let total = files.iter().map(|files| files.len()).sum::<usize>();
        let mut candidates = files.into_iter().flatten().copied().map(&candidate);
        if let Some(file) = candidates.next() {
            return if total == 1 {
                Some(Match::Candidate { file, evidence })
            } else {
                let examples = std::iter::once(file)
                    .chain(candidates)
                    .take(MAX_AMBIGUITY_EXAMPLES)
                    .collect();
                Some(Match::Ambiguous {
                    first: file,
                    evidence,
                    total,
                    examples,
                })
            };
        }
    }
    None
}

struct ReleaseIndex<'a> {
    listing: &'a GithubReleaseListing,
    ids: HashMap<u64, &'a GithubReleaseAsset>,
    exact_names: HashSet<&'a str>,
    names: HashMap<String, Vec<&'a GithubReleaseAsset>>,
    sha256: HashMap<&'a str, Vec<&'a GithubReleaseAsset>>,
}

impl<'a> ReleaseIndex<'a> {
    fn new(listing: &'a GithubReleaseListing) -> Self {
        let mut index = Self {
            listing,
            ids: HashMap::new(),
            exact_names: HashSet::new(),
            names: HashMap::new(),
            sha256: HashMap::new(),
        };
        for asset in &listing.assets {
            index.ids.insert(asset.asset_id, asset);
            index.exact_names.insert(asset.name.as_str());
            index
                .names
                .entry(asset.name.to_ascii_lowercase())
                .or_default()
                .push(asset);
            if let Some(digest) = &asset.sha256 {
                index.sha256.entry(digest).or_default().push(asset);
            }
        }
        index
    }

    fn find_raw(
        &self,
        rom: &Rom,
        name: &str,
        sha256: Option<&str>,
        remaining: &mut usize,
    ) -> io::Result<Match<'a>> {
        let mut review = None;
        for (files, evidence) in [
            (
                sha256.and_then(|digest| self.sha256.get(digest)),
                Evidence::Sha256,
            ),
            (self.names.get(name), Evidence::NameAndSize),
        ] {
            let Some(files) = files else { continue };
            charge_raw_comparisons(remaining, files.len())?;
            let candidates = files.iter().copied().filter_map(|asset| {
                if let Some(reason) = rom.github_release_review_reason(asset) {
                    review.get_or_insert(reason);
                    None
                } else {
                    Some((ListedCandidate::GithubRelease(asset), evidence))
                }
            });
            if let Some(found) = best_match(candidates) {
                return Ok(found);
            }
        }
        Ok(review.map_or(Match::Unresolved, Match::Review))
    }

    fn check_selection(&self, saved: &GithubReleaseAsset, rom: &Rom) -> Result<(), SourceReview> {
        if self.listing.release_id != saved.release_id {
            return Err(SourceReview::Changed);
        }
        match self.ids.get(&saved.asset_id) {
            Some(current)
                if saved == *current && rom.github_release_review_reason(current).is_none() =>
            {
                Ok(())
            }
            Some(_) => Err(SourceReview::Changed),
            None if self.exact_names.contains(saved.name.as_str()) => Err(SourceReview::Changed),
            None => Err(SourceReview::Unavailable),
        }
    }
}

struct ManifestIndex<'a> {
    id: &'a str,
    ids: HashMap<&'a str, &'a ListedManifestAsset>,
    names: HashMap<String, Vec<&'a ListedManifestAsset>>,
    sha256: HashMap<&'a str, Vec<&'a ListedManifestAsset>>,
}

impl<'a> ManifestIndex<'a> {
    fn new(id: &'a str, files: &'a [ListedManifestAsset]) -> Self {
        let mut index = Self {
            id,
            ids: HashMap::with_capacity(files.len()),
            names: HashMap::new(),
            sha256: HashMap::new(),
        };
        for file in files {
            index.ids.insert(&file.asset.asset_id, file);
            index
                .names
                .entry(file.asset.name.to_ascii_lowercase())
                .or_default()
                .push(file);
            index
                .sha256
                .entry(&file.asset.sha256)
                .or_default()
                .push(file);
        }
        index
    }

    fn find_raw(
        &self,
        rom: &Rom,
        name: &str,
        sha256: Option<&str>,
        remaining: &mut usize,
    ) -> io::Result<Match<'a>> {
        let mut review = None;
        for (files, evidence) in [
            (
                sha256.and_then(|digest| self.sha256.get(digest)),
                Evidence::Sha256,
            ),
            (self.names.get(name), Evidence::NameAndSize),
        ] {
            let Some(files) = files else { continue };
            charge_raw_comparisons(remaining, files.len())?;
            let candidates = files
                .iter()
                .copied()
                .filter(|file| ArchiveFormat::for_member(&file.asset.name, name).is_none())
                .filter_map(|file| {
                    if let Some(reason) = rom.https_manifest_review_reason(&file.asset) {
                        review.get_or_insert(reason);
                        None
                    } else {
                        Some((ListedCandidate::HttpsManifest(file), evidence))
                    }
                });
            if let Some(found) = best_match(candidates) {
                return Ok(found);
            }
        }
        Ok(review.map_or(Match::Unresolved, Match::Review))
    }

    fn find_package(
        &self,
        rom: &Rom,
        set_packages: &[Option<String>; ArchiveFormat::ALL.len()],
        rom_packages: &[Option<String>; ArchiveFormat::ALL.len()],
    ) -> Option<Match<'a>> {
        if rom.review_reason().is_some()
            || rom
                .size
                .is_some_and(|size| size > crate::download::MAX_FILE_BYTES)
        {
            return None;
        }
        find_package(
            &self.names,
            set_packages,
            rom_packages,
            ListedCandidate::HttpsManifest,
        )
    }

    fn check_selection(&self, saved: &HttpsManifestAsset, rom: &Rom) -> Result<(), SourceReview> {
        match self.ids.get(saved.asset_id.as_str()) {
            Some(current)
                if *saved == current.asset
                    && rom.https_manifest_review_reason(&current.asset).is_none() =>
            {
                Ok(())
            }
            Some(_) => Err(SourceReview::Changed),
            None => Err(SourceReview::Unavailable),
        }
    }
}

fn charge_raw_comparisons(remaining: &mut usize, count: usize) -> io::Result<()> {
    *remaining = remaining.checked_sub(count).ok_or_else(|| {
        io::Error::other(
            "This search exceeds the raw candidate comparison limit. Choose fewer sources or split the DAT.",
        )
    })?;
    Ok(())
}

fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn package_names(
    stem: &str,
    standalone_format: Option<ArchiveFormat>,
) -> [Option<String>; ArchiveFormat::ALL.len()] {
    ArchiveFormat::ALL.map(|format| {
        (Some(format) != standalone_format).then(|| format!("{stem}.{}", format.extension()))
    })
}

fn compatible_raw_file(rom: &Rom, file: &ListedFile) -> bool {
    let size_conflicts =
        matches!((rom.size, file.size), (Some(expected), Some(listed)) if expected != listed);
    !size_conflicts
        && [
            (rom.hashes.sha1.as_deref(), file.sha1.as_deref()),
            (rom.hashes.md5.as_deref(), file.md5.as_deref()),
            (rom.hashes.crc32.as_deref(), file.crc32.as_deref()),
        ]
        .into_iter()
        .all(|(expected, listed)| match (expected, listed) {
            (Some(expected), Some(listed)) => expected.eq_ignore_ascii_case(listed),
            _ => true,
        })
}

fn best_match<'a>(
    mut candidates: impl Iterator<Item = (ListedCandidate<'a>, Evidence)>,
) -> Option<Match<'a>> {
    let (mut best_file, mut best_evidence) = candidates.next()?;
    let mut total = 1;
    let mut examples = Vec::new();
    for (file, evidence) in candidates {
        match evidence.cmp(&best_evidence) {
            Ordering::Greater => {
                best_file = file;
                best_evidence = evidence;
                total = 1;
                examples.clear();
            }
            Ordering::Equal => {
                total += 1;
                if examples.is_empty() {
                    examples.push(best_file);
                }
                if examples.len() < MAX_AMBIGUITY_EXAMPLES {
                    examples.push(file);
                }
            }
            Ordering::Less => {}
        }
    }
    if total == 1 {
        Some(Match::Candidate {
            file: best_file,
            evidence: best_evidence,
        })
    } else {
        Some(Match::Ambiguous {
            first: best_file,
            evidence: best_evidence,
            total,
            examples,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github_releases::GithubReleaseScope;
    use crate::plan::Hashes;

    const SHA1: &str = "0123456789abcdef0123456789abcdef01234567";
    const MD5: &str = "0123456789abcdef0123456789abcdef";

    fn rom() -> Rom {
        Rom {
            name: "game.rom".into(),
            size: Some(8),
            hashes: Hashes {
                sha1: Some(SHA1.to_ascii_uppercase()),
                md5: Some(MD5.into()),
                crc32: Some("12345678".into()),
                sha256: None,
            },
            merge: None,
            status: None,
            source: None,
            skipped: false,
            region_excluded: false,
            evidence: None,
        }
    }

    fn file(path: &str, size: Option<u64>) -> ListedFile {
        ListedFile {
            path: path.into(),
            size,
            md5: None,
            sha1: None,
            crc32: None,
        }
    }

    fn manifest_file(id: &str, name: &str, size: u64, digest: &str) -> ListedManifestAsset {
        ListedManifestAsset {
            asset: HttpsManifestAsset {
                manifest_id: "example".into(),
                asset_id: id.into(),
                name: name.into(),
                size,
                sha256: digest.to_owned(),
            },
            host: "files.example.test".into(),
        }
    }

    #[test]
    fn manifest_matches_keep_package_evidence_separate_from_raw_sha256() -> io::Result<()> {
        let digest = "a".repeat(64);
        let mut rom = rom();
        rom.hashes.sha256 = Some(digest.to_ascii_uppercase());
        let listings = [ListedScope::HttpsManifest {
            id: "example".into(),
            files: vec![
                manifest_file("wrong-digest", "game.rom", 8, &"b".repeat(64)),
                manifest_file("wrong-size", "renamed.rom", 9, &digest),
                manifest_file("zip", "Collection.zip", 72, &digest),
                manifest_file("sevenzip", "game.7z", 128, &digest),
            ],
        }];
        let mut matches = CatalogMatches::new(&listings);
        assert!(matches!(
            matches.find("Collection", &rom)?,
            Match::Candidate { file, evidence: Evidence::SetPackage } if file.file_path() == "Collection.zip"
        ));
        assert!(matches!(
            matches.find("Other", &rom)?,
            Match::Candidate { file, evidence: Evidence::RomPackage } if file.file_path() == "game.7z"
        ));
        matches.remaining_raw_comparisons = 0;
        assert!(matches.find("Collection", &rom).is_err());
        Ok(())
    }

    #[test]
    fn manifest_saved_selection_requires_the_same_asset_identity() {
        let mut rom = rom();
        let digest = "a".repeat(64);
        rom.hashes.sha256 = Some(digest.clone());
        let file = manifest_file("raw", "game.rom", 8, &digest);
        let saved = ProviderLocator::HttpsManifest(file.asset.clone());
        let changed = manifest_file("raw", "game.rom", 9, &digest);
        for (files, expected) in [
            (vec![file], Ok(())),
            (vec![changed], Err(SourceReview::Changed)),
            (vec![], Err(SourceReview::Unavailable)),
        ] {
            let listings = [ListedScope::HttpsManifest {
                id: "example".into(),
                files,
            }];
            let matches = CatalogMatches::new(&listings);
            assert_eq!(matches.check_selection(&saved, &rom), Some(expected));
        }
    }

    #[test]
    fn indexed_release_check_distinguishes_changed_and_missing_saved_assets() -> io::Result<()> {
        let scope = GithubReleaseScope::parse("owner/game@v1")?;
        let saved = GithubReleaseAsset {
            scope: scope.clone(),
            release_id: 10,
            asset_id: 20,
            name: "game.rom".into(),
            size: 8,
            sha256: None,
        };
        let source = ProviderLocator::GithubRelease(saved.clone());
        let mut rom = rom();
        rom.hashes.sha256 = Some("a".repeat(64));
        let matching = GithubReleaseAsset {
            sha256: rom.hashes.sha256.clone(),
            ..saved.clone()
        };
        let conflicting = GithubReleaseAsset {
            sha256: Some("b".repeat(64)),
            ..saved.clone()
        };
        let replacement = GithubReleaseAsset {
            asset_id: 21,
            ..saved.clone()
        };
        for (name, asset, expected) in [
            ("saved listing", Some(saved), Ok(())),
            (
                "matching new digest",
                Some(matching),
                Err(SourceReview::Changed),
            ),
            (
                "conflicting new digest",
                Some(conflicting),
                Err(SourceReview::Changed),
            ),
            (
                "replacement with same name",
                Some(replacement),
                Err(SourceReview::Changed),
            ),
            ("removed asset", None, Err(SourceReview::Unavailable)),
        ] {
            let listings = [ListedScope::GithubRelease(GithubReleaseListing {
                scope: scope.clone(),
                release_id: 10,
                assets: asset.into_iter().collect(),
            })];
            assert_eq!(
                CatalogMatches::new(&listings).check_selection(&source, &rom),
                Some(expected),
                "{name}"
            );
        }
        Ok(())
    }

    #[test]
    fn listing_sha1_can_resolve_a_renamed_file_before_a_name_match() -> io::Result<()> {
        let mut renamed = file("folder/New name.rom", Some(8));
        renamed.sha1 = Some(SHA1.into());
        let listings = [ItemListing {
            item_id: "one".into(),
            files: vec![file("game.rom", Some(8)), renamed],
        }];
        let listings = listings.map(ListedScope::InternetArchive);
        let mut matches = CatalogMatches::new(&listings);

        assert!(matches!(
            matches.find("Set", &rom())?,
            Match::Candidate { file, evidence: Evidence::Sha1 }
                if file.scope_label() == "one" && file.file_path() == "folder/New name.rom"
        ));
        Ok(())
    }

    #[test]
    fn first_compatible_item_has_priority_over_later_evidence() -> io::Result<()> {
        let mut later = file("other.rom", Some(8));
        later.md5 = Some(MD5.into());
        let listings = [
            ItemListing {
                item_id: "first".into(),
                files: vec![file("nested/Game.ROM", None)],
            },
            ItemListing {
                item_id: "second".into(),
                files: vec![later],
            },
        ];
        let listings = listings.map(ListedScope::InternetArchive);
        let mut matches = CatalogMatches::new(&listings);

        assert!(matches!(
            matches.find("Set", &rom())?,
            Match::Candidate {
                file,
                evidence: Evidence::Name,
            } if file.scope_label() == "first"
        ));
        Ok(())
    }

    #[test]
    fn skips_conflicting_raw_files_and_uses_zip_listing_evidence() -> io::Result<()> {
        let mut conflicting = file("game.rom", Some(8));
        conflicting.sha1 = Some(SHA1.into());
        conflicting.crc32 = Some("00000000".into());
        let listings = [ItemListing {
            item_id: "one".into(),
            files: vec![
                conflicting,
                file("other/game.rom", Some(9)),
                file("Set.zip", Some(1000)),
            ],
        }];
        let listings = listings.map(ListedScope::InternetArchive);
        let mut matches = CatalogMatches::new(&listings);

        assert!(matches!(
            matches.find("Set", &rom())?,
            Match::Candidate { file, evidence: Evidence::SetPackage, .. }
                if file.file_path() == "Set.zip"
        ));
        assert!(matches!(
            matches.find("Other Set", &rom())?,
            Match::Unresolved
        ));
        Ok(())
    }

    #[test]
    fn finds_seven_zip_candidates_by_name_despite_different_transfer_identity() -> io::Result<()> {
        let mut package = file("nested/GAME.7Z", Some(1000));
        package.md5 = Some("0".repeat(32));
        package.sha1 = Some("0".repeat(40));
        let mut wrong_name = file("unrelated.7z", Some(8));
        wrong_name.sha1 = Some(SHA1.into());
        let listings = [ItemListing {
            item_id: "one".into(),
            files: vec![package, wrong_name],
        }];
        let listings = listings.map(ListedScope::InternetArchive);
        let mut matches = CatalogMatches::new(&listings);

        for (set, expected) in [
            ("Game", Evidence::SetPackage),
            ("Other", Evidence::RomPackage),
        ] {
            assert!(matches!(
                matches.find(set, &rom())?,
                Match::Candidate { file, evidence, .. }
                    if file.file_path() == "nested/GAME.7Z" && evidence == expected
            ));
        }
        Ok(())
    }

    #[test]
    fn leaves_equally_ranked_zip_and_seven_zip_candidates_for_review() -> io::Result<()> {
        let listings = [ItemListing {
            item_id: "one".into(),
            files: vec![file("Set.zip", Some(1000)), file("Set.7z", Some(900))],
        }];
        let listings = listings.map(ListedScope::InternetArchive);
        let mut matches = CatalogMatches::new(&listings);

        assert!(matches!(
            matches.find("Set", &rom())?,
            Match::Ambiguous { evidence: Evidence::SetPackage, total: 2, examples, .. }
                if examples.iter().copied().map(ListedCandidate::file_path).eq(["Set.zip", "Set.7z"])
        ));
        Ok(())
    }

    #[test]
    fn reports_ties_and_limits_cumulative_candidate_comparisons() -> io::Result<()> {
        let listings = [ItemListing {
            item_id: "one".into(),
            files: (0..7)
                .map(|folder| file(&format!("folder{folder}/game.rom"), Some(8)))
                .collect(),
        }];
        let listings = listings.map(ListedScope::InternetArchive);
        let mut matches = CatalogMatches::new(&listings);
        matches.remaining_raw_comparisons = 7;

        match matches.find("Set", &rom())? {
            Match::Ambiguous {
                first,
                evidence,
                total,
                examples,
            } => {
                assert_eq!(first.scope_label(), "one");
                assert_eq!(evidence, Evidence::NameAndSize);
                assert_eq!(total, 7);
                assert_eq!(examples.len(), MAX_AMBIGUITY_EXAMPLES);
                assert_eq!(examples[0].file_path(), "folder0/game.rom");
            }
            _ => panic!("expected ambiguous listing"),
        }
        let Err(error) = matches.find("Set", &rom()) else {
            panic!("expected candidate comparison limit");
        };
        assert!(
            error
                .to_string()
                .contains("Choose fewer sources or split the DAT")
        );
        Ok(())
    }

    #[test]
    fn discovers_cross_format_archive_members_by_set_or_stem() -> io::Result<()> {
        for (member_ext, package_ext) in [("7z", "zip"), ("zip", "7z")] {
            let mut member = rom();
            member.name = format!("game.{member_ext}");
            let set_package = format!("Set.{package_ext}");
            let rom_package = format!("Game.{package_ext}");
            let mut unrelated = file(&format!("other.{package_ext}"), member.size);
            unrelated.sha1 = Some(SHA1.into());
            let listings = [ItemListing {
                item_id: "one".into(),
                files: vec![
                    unrelated,
                    file(&set_package, Some(1000)),
                    file(&rom_package, Some(1000)),
                    file(&format!("Set.{member_ext}"), Some(1000)),
                ],
            }];
            let listings = listings.map(ListedScope::InternetArchive);
            let mut matches = CatalogMatches::new(&listings);

            assert!(matches!(
                matches.find("Set", &member)?,
                Match::Candidate { file, evidence: Evidence::SetPackage, .. }
                    if file.file_path() == set_package
            ));
            assert!(matches!(
                matches.find("Unlisted set", &member)?,
                Match::Candidate { file, evidence: Evidence::RomPackage, .. }
                    if file.file_path() == rom_package
            ));
        }
        Ok(())
    }

    #[test]
    fn dat_can_request_the_archive_itself() -> io::Result<()> {
        for (suffix, uppercase) in [("zip", "ZIP"), ("7z", "7Z")] {
            let renamed_path = format!("folder/renamed.{uppercase}");
            let expected_path = format!("expected.{suffix}");
            let mut renamed = file(&renamed_path, Some(8));
            renamed.sha1 = Some(SHA1.into());
            let listings = [ItemListing {
                item_id: "one".into(),
                files: vec![renamed, file(&expected_path, Some(8))],
            }];
            let listings = listings.map(ListedScope::InternetArchive);
            let mut matches = CatalogMatches::new(&listings);
            let mut expected = rom();
            expected.name = expected_path.clone();

            assert!(matches!(
                matches.find("Set", &expected)?,
                Match::Candidate { file, evidence: Evidence::Sha1, .. }
                    if file.file_path() == renamed_path
            ));
            expected.hashes = Hashes::default();
            assert!(matches!(
                matches.find("Set", &expected)?,
                Match::Candidate { file, evidence: Evidence::NameAndSize, .. }
                    if file.file_path() == expected_path
            ));
            assert!(matches!(matches.find("Set", &rom())?, Match::Unresolved));
        }
        Ok(())
    }
}
