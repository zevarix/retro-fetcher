//! Portable metadata for reviewing the same set of ROMs on another installation.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::fs::File;
use std::io::{self, BufWriter, Cursor, Read, Write};
use std::ops::Range;
use std::path::Path;

use serde::de::{Error as _, IgnoredAny, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use zip::read::{Config, ZipReadOptions};
use zip::result::ZipError;
use zip::unstable::read::ZipIterable;

use crate::collection_request::CollectionOrigin;
use crate::dat;
use crate::discovery::Evidence;
use crate::edgeemu::{EdgeEmuAsset, EdgeEmuCandidate};
use crate::github_releases::GithubReleaseAsset;
use crate::https_manifest::HttpsManifestAsset;
use crate::internet_archive::ItemListing;
use crate::package::ArchiveFormat;
use crate::run_plan::CatalogId;
use crate::sources::SourceId;
use crate::torrent::TorrentFile;

pub(crate) const PLAN_VERSION: u32 = 2;
const ARCHIVE_PLAN_VERSION: u32 = 3;
const TORRENT_PLAN_VERSION: u32 = 4;
const EDGE_EMU_PLAN_VERSION: u32 = 5;
const HTTPS_MANIFEST_PLAN_VERSION: u32 = 6;
const TORRENT_PIECE_PLAN_VERSION: u32 = 7;
const REGION_EXCLUSION_PLAN_VERSION: u32 = 8;
const TORRENT_WINDOW_PLAN_VERSION: u32 = 9;
pub(crate) const MAX_PLAN_RECORDS: usize = 500_000;
pub(crate) const MAX_METADATA_BYTES: usize = 64 * 1024 * 1024;
const MAX_DAT_ZIP_ENTRIES: usize = 256;
// Reviewed members are serialized plan records, not a single metadata work
// batch. Bound both arrays together before decoding them. File indices and
// the physical union per torrent are checked against its metainfo capacity.
pub(crate) const MAX_TORRENT_REVIEW_MEMBERS: usize = MAX_PLAN_RECORDS;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Plan {
    schema_version: u32,
    #[serde(default, skip_serializing_if = "PlanKind::is_dat")]
    kind: PlanKind,
    catalog: Catalog,
    sets: Vec<GameSet>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    torrent_piece_review: Option<Box<TorrentPieceReview>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TorrentPieceReview {
    /// Active DAT member identities subject to strict piece coverage.
    targets: Vec<TorrentFile>,
    /// Additional reviewed members that can supply boundary bytes only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    companions: Vec<TorrentFile>,
    /// Estimated piece ranges in target order. Never used to authorize downloads.
    /// A missing entry means this target still needs a metadata check.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    windows: Vec<Option<Range<u64>>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PlanKind {
    #[default]
    Dat,
    ArchiveFiles,
}

impl PlanKind {
    fn is_dat(&self) -> bool {
        *self == Self::Dat
    }

    pub(crate) fn review_reason(self, rom: &Rom) -> Option<&'static str> {
        if self == Self::Dat {
            return rom.review_reason();
        }
        if crate::download::portable_relative_path(&rom.name).is_none() {
            return Some("This file name cannot be used as a portable output path");
        }
        match &rom.source {
            Some(ProviderLocator::InternetArchive {
                file_size: Some(size),
                file_md5: Some(_),
                ..
            }) => (*size > crate::download::MAX_FILE_BYTES)
                .then_some("An ordinary download may be up to 8 GiB"),
            _ => Some("The source listing needs a file size and MD5"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Catalog {
    pub sha256: String,
    pub header: CatalogHeader,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection_origin: Option<Box<CollectionOrigin>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CatalogHeader {
    pub name: Option<String>,
    pub description: Option<String>,
    pub version: Option<String>,
    pub author: Option<String>,
}

impl CatalogHeader {
    /// Retro Distro adds a display suffix to the FixDAT title. Its description
    /// carries the original dataset system after the provider and version.
    pub(crate) fn retro_distro_system(&self) -> Option<&str> {
        if self.author.as_deref() != Some("Retro Distro")
            || !self.name.as_deref()?.ends_with(" FixDAT")
        {
            return None;
        }
        let (_, system) = self.description.as_deref()?.rsplit_once(" · ")?;
        (!system.is_empty()).then_some(system)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GameSet {
    pub name: String,
    pub description: Option<String>,
    pub clone_of: Option<String>,
    pub rom_of: Option<String>,
    pub sample_of: Option<String>,
    pub roms: Vec<Rom>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unsupported: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Rom {
    pub name: String,
    pub size: Option<u64>,
    pub hashes: Hashes,
    pub merge: Option<String>,
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<ProviderLocator>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skipped: bool,
    /// Excluded by region projection, not by a deliberate manual exclusion.
    /// Still skipped as output; only reviewed transport companions may use its bytes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub region_excluded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<Evidence>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Hashes {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crc32: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub md5: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha1: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum ProviderLocator {
    InternetArchive {
        item_id: String,
        /// The remote file name from the item listing, with slash-separated components.
        file_path: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        file_size: Option<u64>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "read_file_md5"
        )]
        file_md5: Option<String>,
    },
    GithubRelease(GithubReleaseAsset),
    BitTorrent(TorrentFile),
    EdgeEmu(EdgeEmuAsset),
    HttpsManifest(HttpsManifestAsset),
}

fn read_file_md5<'de, D: Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    let mut digest = Option::<String>::deserialize(input)?;
    if let Some(digest) = &mut digest {
        digest.make_ascii_lowercase();
    }
    Ok(digest)
}

impl Plan {
    pub(crate) fn open_catalog(path: &Path) -> io::Result<Self> {
        if path
            .extension()
            .is_some_and(|value| value.eq_ignore_ascii_case("json"))
        {
            return crate::collection_request::open(path);
        }
        Self::open_dat(path)
    }

    pub(crate) fn open_dat(path: &Path) -> io::Result<Self> {
        let bytes = read_metadata(path)?;
        let zip_named = path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"));
        if zip_named || matches!(bytes.get(..4), Some(b"PK\x03\x04" | b"PK\x05\x06")) {
            return Self::from_dat(&read_dat_zip(&bytes)?);
        }
        Self::from_dat(&bytes)
    }

    pub(crate) fn from_dat(bytes: &[u8]) -> io::Result<Self> {
        if bytes.len() > MAX_METADATA_BYTES {
            return Err(metadata_too_large());
        }
        let xml = std::str::from_utf8(bytes)
            .map_err(|error| invalid_data(format!("DAT must be UTF-8 XML. {error}")))?;
        let parsed = dat::parse(xml)?;
        let plan = Self {
            schema_version: PLAN_VERSION,
            kind: PlanKind::Dat,
            catalog: Catalog {
                sha256: hex::encode(Sha256::digest(bytes)),
                header: parsed.header,
                collection_origin: None,
            },
            sets: parsed.sets,
            torrent_piece_review: None,
        };
        plan.validate()?;
        Ok(plan)
    }

    pub(crate) fn from_archive_listing(
        listing: ItemListing,
        exact: Option<&str>,
    ) -> io::Result<Self> {
        let item = listing.item_id;
        let roms: Vec<_> = listing
            .files
            .into_iter()
            .filter(|file| exact.is_none_or(|name| file.path == name))
            .map(|file| Rom {
                name: file.path.clone(),
                size: file.size,
                hashes: Hashes::default(),
                merge: None,
                status: None,
                source: Some(ProviderLocator::InternetArchive {
                    item_id: item.clone(),
                    file_path: file.path,
                    file_size: file.size,
                    file_md5: file.md5,
                }),
                skipped: exact.is_none(),
                region_excluded: false,
                evidence: None,
            })
            .collect();
        if roms.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                if exact.is_some() {
                    "The requested file is missing or restricted in the public item listing"
                } else {
                    "The item has no files in its public listing"
                },
            ));
        }
        let set = GameSet {
            name: item,
            description: None,
            clone_of: None,
            rom_of: None,
            sample_of: None,
            roms,
            unsupported: Vec::new(),
        };
        let listing_metadata = serde_json::to_vec(&set).map_err(io::Error::other)?;
        let plan = Self {
            schema_version: ARCHIVE_PLAN_VERSION,
            kind: PlanKind::ArchiveFiles,
            catalog: Catalog {
                sha256: hex::encode(Sha256::digest(&listing_metadata)),
                header: CatalogHeader {
                    name: Some(set.name.clone()),
                    ..CatalogHeader::default()
                },
                collection_origin: None,
            },
            sets: vec![set],
            torrent_piece_review: None,
        };
        plan.validate()?;
        Ok(plan)
    }

    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        Self::from_json(&read_metadata(path)?)
    }

    pub(crate) fn open_with_fingerprint(path: &Path) -> io::Result<(Self, String)> {
        let bytes = read_metadata(path)?;
        let plan = Self::from_json(&bytes)?;
        Ok((plan, hex::encode(Sha256::digest(bytes))))
    }

    #[cfg(test)]
    pub(crate) fn read_with_fingerprint(input: impl Read) -> io::Result<(Self, String)> {
        let bytes = read_metadata_bytes(input)?;
        let plan = Self::from_json(&bytes)?;
        Ok((plan, hex::encode(Sha256::digest(bytes))))
    }

    pub(crate) fn read_fingerprint(input: impl Read) -> io::Result<String> {
        let mut digest = Sha256::new();
        let mut input = input.take(MAX_METADATA_BYTES as u64 + 1);
        let mut buffer = [0; 16 * 1024];
        loop {
            match input.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => digest.update(&buffer[..count]),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        if input.limit() == 0 {
            return Err(metadata_too_large());
        }
        Ok(hex::encode(digest.finalize()))
    }

    pub(crate) fn from_json(input: &[u8]) -> io::Result<Self> {
        // Check the cumulative record budget before allocating sets and ROMs.
        let plan: Self = serde_json::from_slice::<PlanRecordCheck>(input)
            .and_then(|_| serde_json::from_slice(input))
            .map_err(|error| invalid_data(format!("Invalid plan JSON. {error}")))?;
        plan.validate()?;
        Ok(plan)
    }

    pub(crate) fn save(&self, path: &Path) -> io::Result<()> {
        let directory = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
        self.write_json(temporary.as_file_mut())?;
        temporary.as_file().sync_all()?;
        temporary
            .persist_noclobber(path)
            .map_err(|failure| failure.error)?;
        Ok(())
    }

    pub(crate) fn write_json(&self, output: impl Write) -> io::Result<()> {
        self.validate()?;
        let mut writer = MetadataWriter::new(BufWriter::new(output));
        serde_json::to_writer_pretty(&mut writer, self).map_err(io::Error::other)?;
        writer.write_all(b"\n")?;
        writer.flush()
    }

    pub(crate) fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    pub(crate) fn catalog_id(&self) -> io::Result<CatalogId> {
        if let Some(origin) = &self.catalog.collection_origin {
            return Ok(origin.catalog_id());
        }
        self.catalog.sha256.parse()
    }

    pub(crate) fn set_collection_origin(&mut self, origin: CollectionOrigin) {
        self.catalog.collection_origin = Some(Box::new(origin));
    }

    pub(crate) fn sets(&self) -> &[GameSet] {
        &self.sets
    }

    pub(crate) fn sets_mut(&mut self) -> &mut [GameSet] {
        &mut self.sets
    }

    pub(crate) fn version(&self) -> u32 {
        self.schema_version
    }

    pub(crate) fn kind(&self) -> PlanKind {
        self.kind
    }

    pub(crate) fn upgrade(&mut self) {
        if self.kind == PlanKind::Dat {
            if self
                .torrent_piece_review
                .as_ref()
                .is_some_and(|review| !review.windows.is_empty())
            {
                self.schema_version = TORRENT_WINDOW_PLAN_VERSION;
                return;
            }
            if self
                .sets
                .iter()
                .flat_map(|set| &set.roms)
                .any(|rom| rom.region_excluded)
            {
                self.schema_version = REGION_EXCLUSION_PLAN_VERSION;
                return;
            }
            if self.torrent_piece_review.is_some() {
                self.schema_version = TORRENT_PIECE_PLAN_VERSION;
                return;
            }
            self.schema_version = self
                .sets
                .iter()
                .flat_map(|set| &set.roms)
                .filter_map(|rom| match rom.source {
                    Some(ProviderLocator::HttpsManifest(_)) => Some(HTTPS_MANIFEST_PLAN_VERSION),
                    Some(ProviderLocator::EdgeEmu(_)) => Some(EDGE_EMU_PLAN_VERSION),
                    Some(ProviderLocator::BitTorrent(_)) => Some(TORRENT_PLAN_VERSION),
                    _ => None,
                })
                .max()
                .unwrap_or(PLAN_VERSION);
        }
    }

    pub(crate) fn torrent_piece_targets(&self) -> &[TorrentFile] {
        self.torrent_piece_review
            .as_ref()
            .map_or(&[], |review| &review.targets)
    }

    pub(crate) fn torrent_piece_companions(&self) -> &[TorrentFile] {
        self.torrent_piece_review
            .as_ref()
            .map_or(&[], |review| &review.companions)
    }

    pub(crate) fn torrent_windows(&self) -> impl Iterator<Item = (&TorrentFile, &Range<u64>)> {
        self.torrent_piece_review.iter().flat_map(|review| {
            review
                .targets
                .iter()
                .zip(&review.windows)
                .filter_map(|(file, range)| Some((file, range.as_ref()?)))
        })
    }

    pub(crate) fn record_torrent_window(
        &mut self,
        file: &TorrentFile,
        window: Range<u64>,
    ) -> io::Result<()> {
        let Some(review) = &mut self.torrent_piece_review else {
            return Err(invalid_data("Missing torrent piece review"));
        };
        let index = review
            .targets
            .iter()
            .position(|target| target == file)
            .ok_or_else(|| {
                invalid_data("The selected file is outside the reviewed torrent targets")
            })?;
        review.windows.resize(review.targets.len(), None);
        review.windows[index] = Some(window);
        self.upgrade();
        self.validate_torrent_piece_review()
    }

    pub(crate) fn set_torrent_piece_review(
        &mut self,
        mut targets: Vec<TorrentFile>,
        mut companions: Vec<TorrentFile>,
    ) -> io::Result<()> {
        if targets.is_empty() && companions.is_empty() && self.torrent_piece_review.is_none() {
            return Ok(());
        }
        // Stable ordering keeps the same selection bound to the same workspace.
        let order = |left: &TorrentFile, right: &TorrentFile| {
            (&left.info_hash, left.index).cmp(&(&right.info_hash, right.index))
        };
        targets.sort_unstable_by(order);
        companions.sort_unstable_by(order);
        // Carry estimates only for exact identities that survived the edit.
        let old: HashMap<_, _> = self.torrent_windows().collect();
        let mut windows = Vec::new();
        if !old.is_empty() {
            windows = targets
                .iter()
                .map(|file| old.get(file).map(|window| (*window).clone()))
                .collect();
            if windows.iter().all(Option::is_none) {
                windows.clear();
            }
        }
        let review = (!targets.is_empty() || !companions.is_empty()).then(|| {
            Box::new(TorrentPieceReview {
                targets,
                companions,
                windows,
            })
        });
        let previous = std::mem::replace(&mut self.torrent_piece_review, review);
        let version = self.schema_version;
        self.upgrade();
        if let Err(error) = self.validate_torrent_piece_review() {
            self.torrent_piece_review = previous;
            self.schema_version = version;
            return Err(error);
        }
        Ok(())
    }

    pub(crate) fn clear_torrent_piece_review(&mut self) {
        self.torrent_piece_review = None;
        self.upgrade();
    }

    pub(crate) fn validate(&self) -> io::Result<()> {
        if !matches!(
            (self.kind, self.schema_version),
            (
                PlanKind::Dat,
                1 | PLAN_VERSION
                    | TORRENT_PLAN_VERSION
                    | EDGE_EMU_PLAN_VERSION
                    | HTTPS_MANIFEST_PLAN_VERSION
                    | TORRENT_PIECE_PLAN_VERSION
                    | REGION_EXCLUSION_PLAN_VERSION
                    | TORRENT_WINDOW_PLAN_VERSION
            ) | (PlanKind::ArchiveFiles, ARCHIVE_PLAN_VERSION)
        ) {
            return Err(invalid_data(format!(
                "Unsupported plan version {} for {:?}.",
                self.schema_version, self.kind,
            )));
        }
        validate_hex("catalog SHA-256", &self.catalog.sha256, 64)?;
        if let Some(origin) = &self.catalog.collection_origin
            && (self.kind != PlanKind::Dat || origin.fixdat_sha256() != self.catalog.sha256)
        {
            return Err(invalid_data(
                "The saved collection request does not match this FixDAT",
            ));
        }

        if self.kind == PlanKind::ArchiveFiles
            && (self.sets.len() != 1 || self.sets[0].roms.is_empty())
        {
            return Err(invalid_data(
                "An Archive file plan must contain one public item and its files",
            ));
        }
        for set in &self.sets {
            require_name("set", &set.name)?;
            for rom in &set.roms {
                if rom.region_excluded
                    && (self.kind != PlanKind::Dat
                        || self.schema_version < REGION_EXCLUSION_PLAN_VERSION
                        || !rom.skipped
                        || rom.source.is_some()
                        || rom.evidence.is_some())
                {
                    return Err(invalid_data(
                        "A region-excluded row must be skipped without a selected source or evidence in a version 8 or newer DAT plan",
                    ));
                }
                if self.schema_version == 1 && (rom.skipped || rom.evidence.is_some()) {
                    return Err(invalid_data(
                        "Version 1 plans cannot contain batch selection fields",
                    ));
                }
                if self.schema_version == 1
                    && matches!(rom.source, Some(ProviderLocator::GithubRelease(_)))
                {
                    return Err(invalid_data(
                        "Version 1 plans cannot contain GitHub releases",
                    ));
                }
                if self.schema_version < TORRENT_PLAN_VERSION
                    && matches!(rom.source, Some(ProviderLocator::BitTorrent(_)))
                {
                    return Err(invalid_data(
                        "BitTorrent locators require a version 4 DAT plan",
                    ));
                }
                if self.schema_version < EDGE_EMU_PLAN_VERSION
                    && matches!(rom.source, Some(ProviderLocator::EdgeEmu(_)))
                {
                    return Err(invalid_data(
                        "EdgeEmu locators require a version 5 DAT plan",
                    ));
                }
                if self.schema_version < HTTPS_MANIFEST_PLAN_VERSION
                    && matches!(rom.source, Some(ProviderLocator::HttpsManifest(_)))
                {
                    return Err(invalid_data(
                        "HTTPS manifest locators require a version 6 DAT plan",
                    ));
                }
                if let Some(ProviderLocator::EdgeEmu(asset)) = &rom.source
                    && !asset.candidate.matches_component(&set.name, &rom.name)
                {
                    return Err(invalid_data(
                        "The EdgeEmu ZIP must match the set name or DAT filename",
                    ));
                }
                rom.validate().map_err(|error| {
                    invalid_data(format!("Set {:?}, ROM {:?}. {error}", set.name, rom.name))
                })?;
                match self.kind {
                    PlanKind::Dat if rom.skipped && rom.source.is_some() => {
                        return Err(invalid_data(
                            "A skipped DAT row cannot include a selected source",
                        ));
                    }
                    PlanKind::ArchiveFiles => {
                        rom.validate_archive_file(&set.name)?;
                        if !rom.skipped
                            && let Some(reason) = self.kind.review_reason(rom)
                        {
                            return Err(invalid_data(reason));
                        }
                    }
                    PlanKind::Dat => {}
                }
            }
        }
        if self.kind == PlanKind::ArchiveFiles {
            validate_selected_paths(&self.sets[0].roms)?;
        }
        self.validate_torrent_piece_review()
    }

    fn validate_torrent_piece_review(&self) -> io::Result<()> {
        let Some(review) = &self.torrent_piece_review else {
            return if matches!(
                self.schema_version,
                TORRENT_PIECE_PLAN_VERSION | TORRENT_WINDOW_PLAN_VERSION
            ) {
                Err(invalid_data(
                    "A version 7 or 9 plan needs an explicit torrent piece review",
                ))
            } else {
                Ok(())
            };
        };
        if self.kind != PlanKind::Dat
            || !matches!(
                self.schema_version,
                TORRENT_PIECE_PLAN_VERSION
                    | REGION_EXCLUSION_PLAN_VERSION
                    | TORRENT_WINDOW_PLAN_VERSION
            )
        {
            return Err(invalid_data(
                "Torrent piece review requires a version 7 or newer DAT plan",
            ));
        }
        if review.targets.is_empty() {
            return Err(invalid_data("Torrent piece review needs a selected target"));
        }
        if review.targets.len().saturating_add(review.companions.len()) > MAX_TORRENT_REVIEW_MEMBERS
        {
            return Err(invalid_data(format!(
                "A plan may review up to {MAX_TORRENT_REVIEW_MEMBERS} torrent members"
            )));
        }
        if self.schema_version == TORRENT_WINDOW_PLAN_VERSION {
            if review.windows.len() != review.targets.len()
                || review.windows.iter().all(Option::is_none)
            {
                return Err(invalid_data(
                    "Expected one transfer window slot per reviewed torrent target",
                ));
            }
            if !review.targets.is_sorted_by(|left, right| {
                (&left.info_hash, left.index) <= (&right.info_hash, right.index)
            }) {
                return Err(invalid_data(
                    "Torrent transfer windows require ordered targets",
                ));
            }
            let mut previous = None;
            let mut earliest_end = 0;
            for (file, window) in self.torrent_windows() {
                // Files in metadata order must fit inside their windows without
                // overlapping, even when neighboring targets share a piece.
                if previous != Some(&file.info_hash) {
                    previous = Some(&file.info_hash);
                    earliest_end = 0;
                }
                earliest_end = window
                    .start
                    .max(earliest_end)
                    .checked_add(file.size)
                    .filter(|end| *end <= window.end)
                    .ok_or_else(|| {
                        invalid_data("Selected files do not fit the reviewed transfer windows")
                    })?;
                // At most two partial pieces flank the target. Check all
                // imported ranges before subtracting or summing them.
                let max_extra = 2 * (u64::from(crate::torrent::MAX_PIECE_BYTES) - 1);
                if window
                    .end
                    .checked_sub(window.start)
                    .and_then(|len| len.checked_sub(file.size))
                    .is_none_or(|extra| extra > max_extra)
                {
                    return Err(invalid_data("Invalid reviewed torrent transfer window"));
                }
            }
        } else if !review.windows.is_empty() {
            return Err(invalid_data(
                "Transfer windows require a version 9 DAT plan",
            ));
        }
        let hashes: HashSet<_> = review
            .targets
            .iter()
            .map(|file| file.info_hash.as_str())
            .collect();
        let mut indices = HashMap::new();
        let mut paths = HashMap::new();
        for (file, role) in review
            .targets
            .iter()
            .map(|file| (file, ReviewRole::Target))
            .chain(
                review
                    .companions
                    .iter()
                    .map(|file| (file, ReviewRole::Companion)),
            )
        {
            file.validate()?;
            let hash = file.info_hash.as_str();
            if !hashes.contains(hash) {
                return Err(invalid_data(
                    "Each torrent companion must belong to a torrent with a reviewed target",
                ));
            }
            if indices.insert((hash, file.index), role).is_some()
                || paths.insert((hash, file.path.as_str()), role).is_some()
            {
                return Err(invalid_data(
                    "Reviewed torrent member indices and paths must be unique within the torrent",
                ));
            }
        }
        let mut missing: HashSet<_> = review.targets.iter().collect();
        for rom in self.sets.iter().flat_map(|set| &set.roms) {
            let Some(ProviderLocator::BitTorrent(file)) = &rom.source else {
                continue;
            };
            let hash = file.info_hash.as_str();
            if matches!(
                indices.get(&(hash, file.index)),
                Some(ReviewRole::Companion)
            ) || matches!(
                paths.get(&(hash, file.path.as_str())),
                Some(ReviewRole::Companion)
            ) {
                return Err(invalid_data(
                    "A torrent companion overlaps an independently selected DAT member",
                ));
            }
            if rom.review_reason().is_none()
                && crate::download::portable_relative_path(&rom.name).is_some()
            {
                missing.remove(file);
            }
        }
        if !missing.is_empty() {
            return Err(invalid_data(
                "A reviewed torrent target is no longer an exact selected DAT member",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum ReviewRole {
    Target,
    Companion,
}

fn validate_selected_paths(files: &[Rom]) -> io::Result<()> {
    let mut outputs = BTreeMap::new();
    for file in files.iter().filter(|file| !file.skipped) {
        let name = file.name.as_str();
        if let Some(previous) = outputs.insert(name.to_lowercase(), name) {
            return Err(output_conflict(previous, name));
        }
    }
    // Compare on a case-insensitive basis so a saved selection remains portable.
    // Every included path already satisfies the workspace path and depth limits.
    for (path, name) in &outputs {
        for (separator, _) in path.match_indices('/') {
            if let Some(parent) = outputs.get(&path[..separator]) {
                return Err(output_conflict(parent, name));
            }
        }
    }
    Ok(())
}

fn output_conflict(first: &str, second: &str) -> io::Error {
    invalid_data(format!(
        "Selected output paths conflict: {first:?} and {second:?}. Exclude one file and review the plan again."
    ))
}

pub(crate) struct MetadataWriter<W> {
    output: W,
    remaining: usize,
}

impl<W: Write> MetadataWriter<W> {
    pub(crate) fn new(output: W) -> Self {
        Self {
            output,
            remaining: MAX_METADATA_BYTES,
        }
    }
}

impl<W: Write> Write for MetadataWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.remaining {
            return Err(metadata_too_large());
        }
        let written = self.output.write(bytes)?;
        self.remaining -= written;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

#[derive(Deserialize)]
pub(crate) struct PlanRecordCheck {
    #[serde(rename = "sets", deserialize_with = "count_sets")]
    _records: usize,
    #[serde(
        default,
        rename = "torrent_piece_review",
        deserialize_with = "count_piece_review"
    )]
    _reviewed_members: usize,
}

impl PlanRecordCheck {
    pub(crate) fn records(&self) -> usize {
        self._records
    }

    pub(crate) fn reviewed_members(&self) -> usize {
        self._reviewed_members
    }
}

#[derive(Deserialize)]
struct PieceReviewRecordCount {
    #[serde(deserialize_with = "count_torrent_members")]
    targets: usize,
    #[serde(default, deserialize_with = "count_torrent_members")]
    companions: usize,
    #[serde(
        default,
        rename = "windows",
        deserialize_with = "count_torrent_members"
    )]
    windows: usize,
}

#[derive(Deserialize)]
struct SetRecordCount {
    #[serde(deserialize_with = "count_rows")]
    roms: usize,
    #[serde(default, deserialize_with = "count_rows")]
    unsupported: usize,
}

fn count_sets<'de, D: Deserializer<'de>>(input: D) -> Result<usize, D::Error> {
    input.deserialize_seq(RecordCounter {
        limit: MAX_PLAN_RECORDS,
        count: count_set_records,
    })
}

fn count_rows<'de, D: Deserializer<'de>>(input: D) -> Result<usize, D::Error> {
    input.deserialize_seq(RecordCounter {
        limit: MAX_PLAN_RECORDS,
        count: |_: IgnoredAny| 1,
    })
}

fn count_piece_review<'de, D: Deserializer<'de>>(input: D) -> Result<usize, D::Error> {
    let counts = PieceReviewRecordCount::deserialize(input)?;
    if counts.windows != 0 && counts.windows != counts.targets {
        return Err(D::Error::custom(
            "Torrent window count differs from target count",
        ));
    }
    let total = counts.targets + counts.companions;
    if total > MAX_TORRENT_REVIEW_MEMBERS {
        return Err(D::Error::custom(format!(
            "Plan record limit of {MAX_TORRENT_REVIEW_MEMBERS} exceeded"
        )));
    }
    Ok(total)
}

fn count_torrent_members<'de, D: Deserializer<'de>>(input: D) -> Result<usize, D::Error> {
    input.deserialize_seq(RecordCounter {
        limit: MAX_TORRENT_REVIEW_MEMBERS,
        count: |_: IgnoredAny| 1,
    })
}

fn count_set_records(set: SetRecordCount) -> usize {
    // A set uses one record plus its ROM and unsupported component records.
    1 + set.roms + set.unsupported
}

struct RecordCounter<T> {
    limit: usize,
    count: fn(T) -> usize,
}

impl<'de, T: Deserialize<'de>> Visitor<'de> for RecordCounter<T> {
    type Value = usize;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("an array of plan records")
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut sequence: S) -> Result<Self::Value, S::Error> {
        let mut remaining = self.limit;
        while let Some(record) = sequence.next_element()? {
            remaining = remaining.checked_sub((self.count)(record)).ok_or_else(|| {
                S::Error::custom(format!("Plan record limit of {} exceeded", self.limit))
            })?;
        }
        Ok(self.limit - remaining)
    }
}

impl Rom {
    fn validate(&self) -> io::Result<()> {
        require_name("ROM", &self.name)?;
        if self.evidence.is_some() && self.source.is_none() {
            return Err(invalid_data(
                "Conflicting row selection and source evidence",
            ));
        }
        for (label, digest, width) in self.hashes.digests() {
            validate_hex(label, digest, width)?;
        }
        if let Some(source) = &self.source {
            source.validate()?;
        }
        if let Some(ProviderLocator::GithubRelease(asset)) = &self.source
            && let Some(reason) = self.github_release_review_reason(asset)
        {
            return Err(invalid_data(reason));
        }
        if let Some(ProviderLocator::BitTorrent(file)) = &self.source
            && let Some(reason) = self.torrent_review_reason(file)
        {
            return Err(invalid_data(reason));
        }
        if let Some(ProviderLocator::EdgeEmu(asset)) = &self.source
            && let Some(reason) = self.edge_emu_review_reason(&asset.candidate)
        {
            return Err(invalid_data(reason));
        }
        if let Some(ProviderLocator::HttpsManifest(asset)) = &self.source
            && let Some(reason) = self.https_manifest_review_reason(asset)
        {
            return Err(invalid_data(reason));
        }
        Ok(())
    }

    fn validate_archive_file(&self, item: &str) -> io::Result<()> {
        if let Some(ProviderLocator::InternetArchive {
            item_id,
            file_path,
            file_size,
            ..
        }) = &self.source
            && item == item_id
            && self.name == *file_path
            && self.size == *file_size
            && self.hashes == Hashes::default()
            && self.merge.is_none()
            && self.status.is_none()
            && self.evidence.is_none()
        {
            return Ok(());
        }
        Err(invalid_data(
            "An Archive file row must use its exact listing locator and transport evidence",
        ))
    }

    pub(crate) fn review_reason(&self) -> Option<&'static str> {
        if self.skipped {
            return Some("Skipped by review");
        }
        if self.merge.is_some() {
            return Some("This ROM uses a merged set relationship");
        }
        match self.status.as_deref() {
            Some("nodump") => return Some("The DAT records an undumped ROM"),
            Some("baddump") => return Some("The DAT marks this ROM as a bad dump"),
            Some("good" | "verified") | None => {}
            Some(_) => return Some("The DAT uses an unrecognized ROM status"),
        }
        if self.size.is_none() {
            return Some("The DAT omits the expected file size");
        }
        if !self.hashes.has_verification_digest() {
            return Some("Verification needs an MD5, SHA-1, or SHA-256 digest");
        }
        None
    }

    pub(crate) fn github_release_review_reason(
        &self,
        asset: &GithubReleaseAsset,
    ) -> Option<&'static str> {
        if ArchiveFormat::from_name(&asset.name).is_some() {
            return Some("GitHub Releases supports standalone files");
        }
        if Some(asset.size) != self.size || asset.size > crate::download::MAX_FILE_BYTES {
            return Some("The GitHub asset needs a matching DAT size within the download limit");
        }
        if !self.hashes.has_verification_digest() {
            return Some("GitHub assets require a DAT MD5, SHA-1, or SHA-256 digest");
        }
        if let (Some(expected), Some(listed)) = (&self.hashes.sha256, &asset.sha256)
            && !expected.eq_ignore_ascii_case(listed)
        {
            return Some("The GitHub listing SHA-256 disagrees with the DAT");
        }
        None
    }

    pub(crate) fn torrent_review_reason(&self, file: &TorrentFile) -> Option<&'static str> {
        if let Some(reason) = self.review_reason() {
            return Some(reason);
        }
        if file.size > crate::download::MAX_FILE_BYTES
            || self
                .size
                .is_some_and(|size| size > crate::download::MAX_FILE_BYTES)
        {
            return Some("A download or verified member may be up to 8 GiB");
        }
        if ArchiveFormat::for_member(&file.path, &self.name).is_none() {
            let listed_name = file.path.rsplit('/').next().unwrap_or_default();
            let expected_name = self.name.rsplit('/').next().unwrap_or_default();
            if !listed_name.eq_ignore_ascii_case(expected_name) || Some(file.size) != self.size {
                return Some("The torrent file needs the DAT filename and exact size");
            }
        }
        None
    }

    pub(crate) fn https_manifest_review_reason(
        &self,
        asset: &HttpsManifestAsset,
    ) -> Option<&'static str> {
        if let Some(reason) = self.review_reason() {
            return Some(reason);
        }
        if self
            .size
            .is_some_and(|size| size > crate::download::MAX_FILE_BYTES)
        {
            return Some("A verified member may be up to 8 GiB");
        }
        if ArchiveFormat::for_member(&asset.name, &self.name).is_some() {
            return None;
        }
        if Some(asset.size) != self.size {
            return Some("The HTTPS manifest file needs the exact DAT size");
        }
        if let Some(digest) = &self.hashes.sha256 {
            return (!digest.eq_ignore_ascii_case(&asset.sha256))
                .then_some("The HTTPS manifest SHA-256 disagrees with the DAT");
        }
        let basename = self.name.rsplit('/').next().unwrap_or_default();
        (!basename.eq_ignore_ascii_case(&asset.name))
            .then_some("The HTTPS manifest file needs the DAT filename or matching SHA-256")
    }

    pub(crate) fn edge_emu_review_reason(
        &self,
        candidate: &EdgeEmuCandidate,
    ) -> Option<&'static str> {
        self.review_reason().or_else(|| {
            if self
                .size
                .is_some_and(|size| size > crate::download::MAX_FILE_BYTES)
            {
                Some("A verified member may be up to 8 GiB")
            } else if ArchiveFormat::for_member(&candidate.name, &self.name)
                != Some(ArchiveFormat::Zip)
            {
                Some("EdgeEmu supports DAT members inside ZIP packages")
            } else {
                None
            }
        })
    }
}

impl Hashes {
    pub(crate) fn digests(&self) -> impl Iterator<Item = (&'static str, &str, usize)> {
        [
            ("CRC32", self.crc32.as_deref(), 8),
            ("MD5", self.md5.as_deref(), 32),
            ("SHA-1", self.sha1.as_deref(), 40),
            ("SHA-256", self.sha256.as_deref(), 64),
        ]
        .into_iter()
        .filter_map(|(label, value, width)| value.map(|digest| (label, digest, width)))
    }

    fn has_verification_digest(&self) -> bool {
        self.md5.is_some() || self.sha1.is_some() || self.sha256.is_some()
    }
}

impl ProviderLocator {
    /// V1 Internet Archive locators already identify the exact item and file.
    /// Assign their source ID during review without changing the portable bytes.
    pub(crate) fn source_id(&self) -> SourceId {
        match self {
            Self::InternetArchive { .. } => SourceId::InternetArchiveItems,
            Self::GithubRelease(_) => SourceId::GithubReleases,
            Self::BitTorrent(_) => SourceId::BitTorrentMagnet,
            Self::EdgeEmu(_) => SourceId::EdgeEmu,
            Self::HttpsManifest(_) => SourceId::CustomHttps,
        }
    }

    pub(crate) fn provider_name(&self) -> &'static str {
        match self {
            Self::InternetArchive { .. } => "Internet Archive",
            Self::GithubRelease(_) => "GitHub Releases",
            Self::BitTorrent(_) => "BitTorrent",
            Self::EdgeEmu(_) => "EdgeEmu",
            Self::HttpsManifest(_) => "Custom HTTPS",
        }
    }

    pub(crate) fn scope_label(&self) -> Cow<'_, str> {
        match self {
            Self::InternetArchive { item_id, .. } => Cow::Borrowed(item_id),
            Self::GithubRelease(asset) => Cow::Owned(asset.scope.to_string()),
            Self::BitTorrent(file) => Cow::Borrowed(&file.info_hash),
            Self::EdgeEmu(asset) => Cow::Borrowed(&asset.candidate.system),
            Self::HttpsManifest(asset) => Cow::Borrowed(&asset.manifest_id),
        }
    }

    pub(crate) fn file_path(&self) -> &str {
        match self {
            Self::InternetArchive { file_path, .. } => file_path,
            Self::GithubRelease(asset) => &asset.name,
            Self::BitTorrent(file) => &file.path,
            Self::EdgeEmu(asset) => &asset.candidate.name,
            Self::HttpsManifest(asset) => &asset.name,
        }
    }

    pub(crate) fn file_size(&self) -> Option<u64> {
        match self {
            Self::InternetArchive { file_size, .. } => *file_size,
            Self::GithubRelease(asset) => Some(asset.size),
            Self::BitTorrent(file) => Some(file.size),
            Self::EdgeEmu(asset) => Some(asset.size),
            Self::HttpsManifest(asset) => Some(asset.size),
        }
    }

    pub(crate) fn listing_md5(&self) -> Option<&str> {
        match self {
            Self::InternetArchive { file_md5, .. } => file_md5.as_deref(),
            Self::GithubRelease(_)
            | Self::BitTorrent(_)
            | Self::EdgeEmu(_)
            | Self::HttpsManifest(_) => None,
        }
    }

    pub(crate) fn listing_sha256(&self) -> Option<&str> {
        match self {
            Self::InternetArchive { .. } | Self::BitTorrent(_) | Self::EdgeEmu(_) => None,
            Self::GithubRelease(asset) => asset.sha256.as_deref(),
            Self::HttpsManifest(asset) => Some(&asset.sha256),
        }
    }

    pub(crate) fn matches_listing(&self, size: Option<u64>, md5: Option<&str>) -> bool {
        match self {
            Self::InternetArchive {
                file_size,
                file_md5,
                ..
            } => {
                file_size.is_none_or(|expected| size == Some(expected))
                    && file_md5.as_ref().is_none_or(|expected| {
                        md5.is_some_and(|actual| actual.eq_ignore_ascii_case(expected))
                    })
            }
            Self::GithubRelease(_)
            | Self::BitTorrent(_)
            | Self::EdgeEmu(_)
            | Self::HttpsManifest(_) => false,
        }
    }

    fn validate(&self) -> io::Result<()> {
        if let Self::InternetArchive {
            item_id,
            file_path,
            file_md5,
            ..
        } = self
        {
            validate_internet_archive_item_id(item_id)?;
            validate_internet_archive_file_path(file_path)?;
            if let Some(digest) = file_md5 {
                validate_hex("Internet Archive file MD5", digest, 32)?;
            }
        } else if let Self::GithubRelease(asset) = self {
            asset.validate()?;
        } else if let Self::BitTorrent(file) = self {
            file.validate()?;
        } else if let Self::EdgeEmu(asset) = self {
            asset.validate()?;
        } else if let Self::HttpsManifest(asset) = self {
            asset.validate()?;
        }
        Ok(())
    }
}

pub(crate) fn validate_internet_archive_item_id(item_id: &str) -> io::Result<()> {
    if item_id.is_empty()
        || matches!(item_id, "." | "..")
        || !item_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".-_".contains(&byte))
    {
        return Err(invalid_data("Invalid Internet Archive item ID"));
    }
    Ok(())
}

pub(crate) fn validate_internet_archive_file_path(file_path: &str) -> io::Result<()> {
    let has_drive_prefix = matches!(
        file_path.as_bytes(),
        [letter, b':', ..] if letter.is_ascii_alphabetic()
    );
    if has_drive_prefix
        || file_path
            .chars()
            .any(|character| character == '\\' || character.is_control())
        || file_path
            .split('/')
            .any(|part| part.is_empty() || matches!(part, "." | ".."))
    {
        return Err(invalid_data(
            "Internet Archive file names must be relative and use slash-separated components",
        ));
    }
    Ok(())
}

fn read_metadata(path: &Path) -> io::Result<Vec<u8>> {
    if !path.metadata()?.is_file() {
        return Err(invalid_data("Choose a regular DAT or plan file"));
    }
    read_metadata_bytes(File::open(path)?)
}

pub(crate) fn read_metadata_bytes(input: impl Read) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    input
        .take(MAX_METADATA_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_METADATA_BYTES {
        return Err(metadata_too_large());
    }
    Ok(bytes)
}

fn read_dat_zip(bytes: &[u8]) -> io::Result<Vec<u8>> {
    let mut archive =
        ZipIterable::try_new(Cursor::new(bytes), Config::default()).map_err(dat_zip_error)?;
    if archive.len() > MAX_DAT_ZIP_ENTRIES {
        return Err(invalid_data(format!(
            "A DAT ZIP may contain up to {MAX_DAT_ZIP_ENTRIES} entries"
        )));
    }

    let records = archive.files().map_err(dat_zip_error)?;
    let mut catalog = None;
    for record in &mut *records {
        let entry = record.map_err(dat_zip_error)?;
        let name = entry.name().map_err(dat_zip_error)?;
        let catalog_extension = Path::new(name.as_ref())
            .extension()
            .is_some_and(|extension| {
                extension.eq_ignore_ascii_case("dat") || extension.eq_ignore_ascii_case("xml")
            });
        if !catalog_extension || entry.is_dir() {
            continue;
        }
        if catalog.is_some() {
            return Err(invalid_data(
                "This ZIP contains more than one DAT or XML catalog. Open the catalog you want individually.",
            ));
        }
        catalog = Some(entry);
    }

    let entry = catalog.ok_or_else(|| invalid_data("This ZIP contains no DAT or XML catalog"))?;
    if !entry.is_file() || entry.encrypted() {
        return Err(invalid_data(
            "The DAT in the ZIP must be a regular, unencrypted file",
        ));
    }
    let expected_size = entry.size();
    if expected_size > MAX_METADATA_BYTES as u64 {
        return Err(metadata_too_large());
    }
    let options = ZipReadOptions::new().enforce_header_consistency(true);
    let member = entry
        .with_reader(records.reader_mut(), options)
        .map_err(dat_zip_error)?;
    let data = read_metadata_bytes(member)?;
    if data.len() as u64 != expected_size {
        return Err(invalid_data(
            "The DAT ZIP member size does not match its contents",
        ));
    }
    Ok(data)
}

fn dat_zip_error(error: ZipError) -> io::Error {
    invalid_data(format!("Could not read DAT ZIP. {error}"))
}

fn require_name(field: &str, value: &str) -> io::Result<()> {
    if value.trim().is_empty() {
        return Err(invalid_data(format!("Expected a {field} name")));
    }
    Ok(())
}

fn validate_hex(field: &str, value: &str, width: usize) -> io::Result<()> {
    if value.len() != width || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(invalid_data(format!(
            "Expected {width} hexadecimal digits for {field}"
        )));
    }
    Ok(())
}

fn metadata_too_large() -> io::Error {
    invalid_data(format!(
        "DAT and plan files may be up to {} MiB",
        MAX_METADATA_BYTES / (1024 * 1024)
    ))
}

fn invalid_data(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

    const DAT: &[u8] = br#"
<datafile>
  <header><name>Example FixDAT</name><version>2026.1</version></header>
  <game name="Two Parts" romof="Parent">
    <rom name="part2.bin" size="23" sha1="0123456789abcdef0123456789abcdef01234567"/>
  </game>
</datafile>"#;

    fn write_catalog_zip(path: &Path, entries: &[(&str, &[u8])]) -> io::Result<()> {
        let mut archive = ZipWriter::new(File::create(path)?);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, contents) in entries {
            archive
                .start_file(*name, options)
                .map_err(io::Error::other)?;
            archive.write_all(contents)?;
        }
        archive.finish().map_err(io::Error::other)?;
        Ok(())
    }

    #[test]
    fn zipped_dat_has_the_same_catalog_and_fingerprint_as_the_plain_dat() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let plain = directory.path().join("catalog.dat");
        std::fs::write(&plain, DAT)?;
        let archive = directory.path().join("Catalog.ZIP");
        write_catalog_zip(
            &archive,
            &[("README.txt", b"catalog metadata"), ("Catalog.DAT", DAT)],
        )?;
        assert_eq!(Plan::open_dat(&archive)?, Plan::open_dat(&plain)?);
        Ok(())
    }

    #[test]
    fn zipped_dat_reports_missing_ambiguous_and_corrupt_catalogs() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let archive = directory.path().join("catalog.zip");
        for (name, entries, expected) in [
            ("missing", &[("notes.txt", DAT)][..], "no DAT or XML"),
            (
                "ambiguous",
                &[("one.dat", DAT), ("two.xml", DAT)][..],
                "more than one",
            ),
        ] {
            write_catalog_zip(&archive, entries)?;
            let error = Plan::open_dat(&archive).expect_err(name);
            assert!(error.to_string().contains(expected), "{name}: {error}");
        }
        std::fs::write(&archive, b"PK\x03\x04truncated")?;
        let error = Plan::open_dat(&archive).expect_err("truncated ZIP");
        assert!(
            error.to_string().contains("Could not read DAT ZIP"),
            "{error}"
        );
        Ok(())
    }

    #[test]
    fn edge_emu_plan_keeps_dat_names_and_pins_exact_zip() -> io::Result<()> {
        let mut plan = Plan::from_dat(
            br#"
<datafile>
  <game name="Tobu Tobu Girl (World)">
    <rom name="Tobu Tobu Girl (World) (Aftermarket) (Unl).gb" size="262144"
         sha1="8a8f3c1f21f903ea5a7df8fc8b0a6aa5a602e150"/>
  </game>
</datafile>"#,
        )?;
        let asset = EdgeEmuAsset {
            candidate: EdgeEmuCandidate {
                system: "nintendo-gameboy".into(),
                name: "Tobu Tobu Girl (World) (Aftermarket) (Homebrew).zip".into(),
            },
            size: 59_038,
            etag: "\"68cf12b1-e69e\"".into(),
        };
        plan.sets[0].roms[0].source = Some(ProviderLocator::EdgeEmu(asset));
        assert!(plan.validate().is_err());
        plan.upgrade();
        assert_eq!(plan.version(), EDGE_EMU_PLAN_VERSION);

        let directory = tempfile::tempdir()?;
        let path = directory.path().join("edge-emu.json");
        plan.save(&path)?;
        assert_eq!(Plan::open(&path)?, plan);

        let Some(ProviderLocator::EdgeEmu(asset)) = &mut plan.sets[0].roms[0].source else {
            panic!("Expected the saved EdgeEmu candidate");
        };
        asset.candidate.name =
            "Tobu Tobu Girl Deluxe (World) (GB Compatible) (Aftermarket) (Homebrew).zip".into();
        assert!(plan.validate().is_err());
        Ok(())
    }

    #[test]
    fn torrent_plan_preserves_the_approved_index_and_rejects_a_mismatched_file() -> io::Result<()> {
        let mut plan = Plan::from_dat(DAT)?;
        let mut file = TorrentFile {
            info_hash: "a".repeat(40),
            index: 7,
            path: "collection/part2.bin".into(),
            size: 23,
        };
        plan.sets[0].roms[0].source = Some(ProviderLocator::BitTorrent(file.clone()));
        assert!(plan.validate().is_err());
        plan.upgrade();
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("torrent.json");
        plan.save(&path)?;
        assert_eq!(Plan::open(&path)?, plan);
        assert_eq!(plan.schema_version, TORRENT_PLAN_VERSION);

        let workspace = directory.path().join("workspace");
        let session = crate::application::Session::open_plan(&path)?;
        let error = session
            .download(
                &workspace,
                &crate::sources::SourcePreferences::with_enabled_sources(&[]),
                &std::sync::atomic::AtomicBool::new(false),
                &mut io::sink(),
            )
            .expect_err("BitTorrent sources require an opt-in before opening the workspace");
        assert_eq!(
            error.to_string(),
            crate::sources::SourceReview::Disabled.reason()
        );
        assert!(!workspace.exists());

        file.path = "collection/other.bin".into();
        plan.sets[0].roms[0].source = Some(ProviderLocator::BitTorrent(file));
        assert!(plan.validate().is_err());
        Ok(())
    }

    const LEGACY_TORRENT_PLAN: &[u8] = br#"{
  "schema_version": 4,
  "catalog": {
    "sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    "header": {
      "name": null,
      "description": null,
      "version": null,
      "author": null
    }
  },
  "sets": [
    {
      "name": "Fixture",
      "description": null,
      "clone_of": null,
      "rom_of": null,
      "sample_of": null,
      "roms": [
        {
          "name": "target.bin",
          "size": 23,
          "hashes": {
            "sha1": "0123456789abcdef0123456789abcdef01234567"
          },
          "merge": null,
          "status": null,
          "source": {
            "bit_torrent": {
              "info_hash": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
              "index": 7,
              "path": "collection/target.bin",
              "size": 23
            }
          }
        }
      ]
    }
  ]
}
"#;

    fn companion_plan() -> io::Result<Plan> {
        let mut plan = Plan::from_json(LEGACY_TORRENT_PLAN)?;
        let Some(ProviderLocator::BitTorrent(target)) = &plan.sets[0].roms[0].source else {
            panic!("expected the legacy fixture's exact torrent locator");
        };
        plan.torrent_piece_review = Some(Box::new(TorrentPieceReview {
            targets: vec![target.clone()],
            windows: Vec::new(),
            companions: vec![TorrentFile {
                info_hash: "a".repeat(40),
                index: 8,
                path: "collection/neighbor.bin".into(),
                size: 12,
            }],
        }));
        plan.upgrade();
        Ok(plan)
    }

    #[test]
    fn missing_piece_review_preserves_existing_torrent_plan_bytes() -> io::Result<()> {
        let (mut plan, fingerprint) = Plan::read_with_fingerprint(LEGACY_TORRENT_PLAN)?;
        plan.upgrade();
        let mut saved = Vec::new();
        plan.write_json(&mut saved)?;
        assert_eq!(saved, LEGACY_TORRENT_PLAN);
        let estimate = crate::batch::estimate(&plan);
        assert_eq!(
            (estimate.transfer_bytes, estimate.unknown_transfers),
            (0, 1)
        );
        assert_eq!(estimate.output_bytes, 23);
        assert_eq!(Plan::read_fingerprint(saved.as_slice())?, fingerprint);
        Ok(())
    }

    #[test]
    fn saved_windows_are_bounded_versioned_and_bound_to_the_review() -> io::Result<()> {
        let mut plan = companion_plan()?;
        let target = plan.torrent_piece_targets()[0].clone();
        plan.record_torrent_window(&target, 32..64)?;
        let mut bytes = Vec::new();
        plan.write_json(&mut bytes)?;
        let reopened = Plan::from_json(&bytes)?;
        assert_eq!(reopened.version(), 9);
        assert_eq!(crate::batch::estimate(&reopened).transfer_bytes, 32);
        for bad in [
            serde_json::json!([]),
            serde_json::json!([null]),
            serde_json::json!([{"start": 32, "end": 64}, null]),
            serde_json::json!([{"start": 32, "end": 31}]),
            serde_json::json!([{"start": 0, "end": 22}]),
            serde_json::json!([{"start": 0, "end": u64::MAX}]),
        ] {
            let mut json = serde_json::to_value(&plan)?;
            json["torrent_piece_review"]["windows"] = bad;
            assert!(Plan::from_json(&serde_json::to_vec(&json)?).is_err());
        }
        let mut older = serde_json::to_value(&plan)?;
        older["schema_version"] = 7.into();
        assert!(Plan::from_json(&serde_json::to_vec(&older)?).is_err());
        Ok(())
    }

    #[test]
    fn companion_approval_round_trips_and_changes_the_workspace_fingerprint() -> io::Result<()> {
        let mut plan = companion_plan()?;
        assert_eq!(plan.schema_version, TORRENT_PIECE_PLAN_VERSION);
        let directory = tempfile::tempdir()?;
        let original_path = directory.path().join("companion-plan.json");
        plan.save(&original_path)?;
        let (original, fingerprint) = Plan::open_with_fingerprint(&original_path)?;
        assert_eq!(original, plan);
        assert_eq!(original.sets[0].roms.len(), 1);
        assert_eq!(original.torrent_piece_companions()[0].index, 8);

        let mut changed = plan.torrent_piece_companions().to_vec();
        changed[0].size += 1;
        plan.set_torrent_piece_review(plan.torrent_piece_targets().to_vec(), changed)?;
        let updated_path = directory.path().join("companion-plan-updated.json");
        plan.save(&updated_path)?;
        let (updated, updated_fingerprint) = Plan::open_with_fingerprint(&updated_path)?;
        assert_eq!(updated, plan);
        assert_ne!(updated_fingerprint, fingerprint);

        plan.set_torrent_piece_review(Vec::new(), Vec::new())?;
        assert_eq!(plan.schema_version, TORRENT_PLAN_VERSION);
        let mut saved = Vec::new();
        plan.write_json(&mut saved)?;
        assert_eq!(saved, LEGACY_TORRENT_PLAN);
        Ok(())
    }

    #[test]
    fn companion_approval_requires_distinct_exact_members_of_a_selected_torrent() -> io::Result<()>
    {
        let invalid_cases = [
            (7, "collection/other.bin", "a".repeat(40), "unique"),
            (8, "collection/target.bin", "a".repeat(40), "unique"),
            (8, "../neighbor.bin", "a".repeat(40), "path or index"),
            (
                8,
                "collection/neighbor.bin",
                "b".repeat(40),
                "reviewed target",
            ),
            (
                100_000,
                "collection/neighbor.bin",
                "a".repeat(40),
                "path or index",
            ),
        ];
        for (index, path, info_hash, reason) in invalid_cases {
            let mut plan = companion_plan()?;
            let member = &mut plan.torrent_piece_review.as_mut().unwrap().companions[0];
            member.index = index;
            member.path = path.into();
            member.info_hash = info_hash;
            let error = plan.validate().unwrap_err();
            assert!(error.to_string().contains(reason), "{error}");
        }

        let mut plan = companion_plan()?;
        let companions = &mut plan.torrent_piece_review.as_mut().unwrap().companions;
        let mut second = companions[0].clone();
        second.index += 1;
        companions.push(second);
        assert!(plan.validate().unwrap_err().to_string().contains("unique"));

        plan.torrent_piece_review.as_mut().unwrap().companions.pop();
        plan.schema_version = TORRENT_PLAN_VERSION;
        assert!(
            plan.validate()
                .unwrap_err()
                .to_string()
                .contains("version 7")
        );
        plan.upgrade();
        plan.sets[0].roms[0].source = None;
        assert!(
            plan.validate()
                .unwrap_err()
                .to_string()
                .contains("selected DAT member")
        );
        Ok(())
    }

    #[test]
    fn strict_selection_without_companions_rejects_a_skipped_reviewed_neighbor() -> io::Result<()> {
        let mut plan = companion_plan()?;
        let neighbor = plan.torrent_piece_review.as_ref().unwrap().companions[0].clone();
        let mut row = plan.sets[0].roms[0].clone();
        row.name = "neighbor.bin".into();
        row.size = Some(neighbor.size);
        row.source = Some(ProviderLocator::BitTorrent(neighbor));
        plan.sets[0].roms.push(row);
        assert!(
            plan.validate()
                .unwrap_err()
                .to_string()
                .contains("overlaps an independently selected DAT member")
        );
        let review = plan.torrent_piece_review.as_mut().unwrap();
        review.targets.push(review.companions.pop().unwrap());

        plan.validate()?;
        let json = serde_json::to_value(&plan).map_err(io::Error::other)?;
        assert_eq!(json["schema_version"], TORRENT_PIECE_PLAN_VERSION);
        assert_eq!(
            json["torrent_piece_review"]["targets"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert!(json["torrent_piece_review"].get("companions").is_none());
        let bytes = serde_json::to_vec(&json).map_err(io::Error::other)?;
        assert_eq!(Plan::from_json(&bytes)?, plan);

        let skipped = &mut plan.sets[0].roms[1];
        skipped.source = None;
        skipped.skipped = true;
        assert!(
            plan.validate()
                .unwrap_err()
                .to_string()
                .contains("no longer an exact selected DAT member")
        );
        Ok(())
    }

    #[test]
    fn torrent_piece_review_can_coexist_with_https_manifest_rows() -> io::Result<()> {
        let mut plan = companion_plan()?;
        let mut row = plan.sets[0].roms[0].clone();
        row.name = "manifest-file.bin".into();
        row.source = Some(ProviderLocator::HttpsManifest(HttpsManifestAsset {
            manifest_id: "fixture".into(),
            asset_id: "file".into(),
            name: row.name.clone(),
            size: row.size.unwrap(),
            sha256: "d".repeat(64),
        }));
        plan.sets[0].roms.push(row);
        plan.upgrade();
        assert_eq!(plan.schema_version, TORRENT_PIECE_PLAN_VERSION);
        plan.validate()?;
        Ok(())
    }

    #[test]
    fn torrent_review_count_is_bounded_before_decoding_the_members() -> io::Result<()> {
        let mut document: serde_json::Value =
            serde_json::from_slice(LEGACY_TORRENT_PLAN).map_err(io::Error::other)?;
        document["schema_version"] = TORRENT_PIECE_PLAN_VERSION.into();
        // The count prepass reports the limit before the typed reader reaches
        // these intentionally invalid member records.
        document["torrent_piece_review"] = serde_json::json!({
            "targets": vec![serde_json::Value::Null; MAX_TORRENT_REVIEW_MEMBERS],
            "companions": [null],
        });
        let bytes = serde_json::to_vec(&document).map_err(io::Error::other)?;
        let error = Plan::from_json(&bytes).unwrap_err();
        assert!(error.to_string().contains(&format!(
            "Plan record limit of {MAX_TORRENT_REVIEW_MEMBERS} exceeded"
        )));
        Ok(())
    }

    #[test]
    fn plan_round_trip_preserves_catalog_identity_and_exact_source() -> io::Result<()> {
        let mut plan = Plan::from_dat(DAT)?;
        plan.sets[0].roms[0].source = Some(ProviderLocator::InternetArchive {
            item_id: "example.item-1".to_owned(),
            file_path: "folder name/package.zip".to_owned(),
            file_size: Some(128),
            file_md5: Some("0123456789abcdef0123456789abcdef".to_owned()),
        });

        let directory = tempfile::tempdir()?;
        let path = directory.path().join("plan.json");
        plan.save(&path)?;
        let json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path)?).map_err(io::Error::other)?;
        assert_eq!(
            json["sets"][0]["roms"][0]["source"]["internet_archive"]["file_path"],
            "folder name/package.zip"
        );
        let restored = Plan::open(&path)?;

        assert_eq!(restored, plan);
        let mut uppercase = json;
        uppercase["sets"][0]["roms"][0]["source"]["internet_archive"]["file_md5"] =
            "0123456789ABCDEF0123456789ABCDEF".into();
        std::fs::write(
            &path,
            serde_json::to_vec(&uppercase).map_err(io::Error::other)?,
        )?;
        assert_eq!(Plan::open(&path)?, plan);
        assert_eq!(
            restored.catalog.sha256,
            "e341d8b6121999623860d81566404aacdf1c3ed063249eb4a190c79092f903bb"
        );
        assert_eq!(restored.sets[0].rom_of.as_deref(), Some("Parent"));
        assert_eq!(restored.sets[0].roms[0].size, Some(23));
        Ok(())
    }

    #[test]
    fn existing_plan_is_preserved() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("plan.json");
        std::fs::write(&path, b"preserve this")?;

        let error = Plan::from_dat(DAT)?.save(&path).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&path)?, b"preserve this");
        assert_eq!(directory.path().read_dir()?.count(), 1);
        Ok(())
    }

    #[test]
    fn import_rejects_unknown_version_and_non_relative_source() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("plan.json");
        let mut plan = Plan::from_dat(DAT)?;
        plan.schema_version = PLAN_VERSION + 1;
        std::fs::write(&path, serde_json::to_vec(&plan).map_err(io::Error::other)?)?;
        assert!(
            Plan::open(&path)
                .unwrap_err()
                .to_string()
                .contains(&format!("Unsupported plan version {}", PLAN_VERSION + 1))
        );

        plan.schema_version = PLAN_VERSION;
        plan.sets[0].roms[0].source = Some(ProviderLocator::InternetArchive {
            item_id: "example".to_owned(),
            file_path: "../another-item/file.zip".to_owned(),
            file_size: None,
            file_md5: None,
        });
        std::fs::write(&path, serde_json::to_vec(&plan).map_err(io::Error::other)?)?;
        let error = Plan::open(&path).unwrap_err();
        assert!(error.to_string().contains("relative"));
        assert!(error.to_string().contains("part2.bin"));
        Ok(())
    }

    #[test]
    fn malformed_digest_names_the_rom() {
        let dat = br#"<datafile><game name="Example"><rom name="bad.bin" size="1" md5="0"/></game></datafile>"#;
        let error = Plan::from_dat(dat).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("bad.bin"));
        assert!(error.to_string().contains("32 hexadecimal digits"));
    }

    #[test]
    fn sample_parent_survives_plan_round_trip_and_needs_review() -> io::Result<()> {
        let dat = br#"<datafile><game name="Example" sampleof="Shared"><rom name="example.bin"/></game></datafile>"#;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("plan.json");
        Plan::from_dat(dat)?.save(&path)?;
        let restored = Plan::open(&path)?;
        assert_eq!(restored.sets[0].sample_of.as_deref(), Some("Shared"));

        let mut output = Vec::new();
        crate::preview(&restored, &mut output)?;
        let output = String::from_utf8_lossy(&output);
        assert!(output.contains("Needs review — inherits samples from \"Shared\""));
        assert!(output.contains("Source unresolved"));
        Ok(())
    }

    #[test]
    fn json_set_budget_counts_sets_roms_and_unsupported_rows() -> io::Result<()> {
        let dat = br#"<datafile><game name="Example"><rom name="example.bin"/><sample name="example.wav"/></game></datafile>"#;
        let plan = Plan::from_dat(dat)?;
        let json = serde_json::to_vec(&plan.sets).map_err(io::Error::other)?;
        let read_sets = |limit| {
            serde_json::Deserializer::from_slice(&json).deserialize_seq(RecordCounter {
                limit,
                count: count_set_records,
            })
        };

        let error = read_sets(2).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Plan record limit of 2 exceeded")
        );
        assert_eq!(read_sets(3).map_err(io::Error::other)?, 3);
        Ok(())
    }

    #[test]
    fn export_writer_stops_at_the_byte_limit() -> io::Result<()> {
        let mut writer = MetadataWriter {
            output: Vec::new(),
            remaining: 2,
        };
        writer.write_all(b"ab")?;
        assert_eq!(
            writer.write_all(b"c").unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(writer.output, b"ab");
        Ok(())
    }
}
