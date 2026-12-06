//! Catalog-preserving review for a portable batch of DAT plans.
//!
//! Selection is presentation state. A snapshot freezes the exact reviewed
//! metadata, but does not approve a destination or authorize a transfer.

use std::collections::HashSet;
use std::fmt;
use std::fs::File;
use std::io::{self, BufWriter, Cursor, Read, Write};
use std::path::Path;
use std::str::FromStr;

use serde::de::{Error as _, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use sha2::{Digest, Sha256};

use super::{Region, ReviewRow, Session, SourcePreferences};
use crate::plan::{
    MAX_PLAN_RECORDS, MAX_TORRENT_REVIEW_MEMBERS, MetadataWriter, Plan, PlanRecordCheck,
    read_metadata_bytes,
};

const BATCH_FORMAT: &str = "retro-fetcher-batch";
const BATCH_VERSION: u32 = 1;
// Keep a desktop batch bounded independently of each catalog's record budget.
const MAX_CATALOGS: usize = 256;

/// Identity of the exact DAT bytes; display names and row positions are not IDs.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct CatalogId([u8; 32]);

impl fmt::Display for CatalogId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl FromStr for CatalogId {
    type Err = io::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let mut bytes = [0; 32];
        hex::decode_to_slice(value, &mut bytes)
            .map_err(|_| invalid("Catalog identity must be a complete SHA-256 digest"))?;
        Ok(Self(bytes))
    }
}

/// A requested component within one immutable catalog, not a physical transfer.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct BatchRowId {
    pub catalog: CatalogId,
    pub row: usize,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BatchSelection {
    #[default]
    All,
    Catalog(CatalogId),
}

/// Per-catalog state stays in the existing Session, including region and sources.
pub struct BatchCatalog {
    id: CatalogId,
    session: Session,
}

impl BatchCatalog {
    pub fn id(&self) -> CatalogId {
        self.id
    }

    pub fn session(&self) -> &Session {
        &self.session
    }
}

pub struct BatchReviewRow<'a> {
    pub catalog: CatalogId,
    pub row: ReviewRow<'a>,
}

impl BatchReviewRow<'_> {
    /// Warning-only rows do not identify a downloadable component.
    pub fn id(&self) -> Option<BatchRowId> {
        self.row.index.map(|row| BatchRowId {
            catalog: self.catalog,
            row,
        })
    }
}

/// Counts refer to requested catalog components, not unique transfer bytes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BatchSummary {
    pub catalogs: usize,
    pub components: usize,
    pub with_sources: usize,
    pub without_sources: usize,
    pub needs_review: usize,
    pub skipped: usize,
    pub warnings: usize,
}

#[derive(Default)]
pub struct BatchSession {
    catalogs: Vec<BatchCatalog>,
    selection: BatchSelection,
}

impl BatchSession {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn catalogs(&self) -> &[BatchCatalog] {
        &self.catalogs
    }

    pub fn catalog(&self, id: CatalogId) -> Option<&BatchCatalog> {
        self.catalogs.iter().find(|catalog| catalog.id == id)
    }

    pub fn selection(&self) -> BatchSelection {
        self.selection
    }

    /// Changes only the inspected catalog, without resetting any review state.
    pub fn select(&mut self, selection: BatchSelection) -> io::Result<()> {
        if let BatchSelection::Catalog(id) = selection
            && self.catalog(id).is_none()
        {
            return Err(missing_catalog());
        }
        self.selection = selection;
        Ok(())
    }

    pub fn add_dat(&mut self, path: &Path) -> io::Result<CatalogId> {
        self.add_session(Session::open_dat(path)?)
    }

    /// Admit an already parsed catalog without reparsing its DAT or losing review.
    pub fn add_session(&mut self, session: Session) -> io::Result<CatalogId> {
        let id = session.plan.catalog().sha256.parse()?;
        self.add_sessions(vec![session])?;
        Ok(id)
    }

    /// Admit a picker tray atomically, checking the combined budget once.
    pub fn add_sessions(&mut self, sessions: Vec<Session>) -> io::Result<Vec<CatalogId>> {
        if sessions.len() > MAX_CATALOGS.saturating_sub(self.catalogs.len()) {
            return Err(invalid("A batch supports at most 256 catalogs"));
        }
        let mut additions = Vec::with_capacity(sessions.len());
        for session in sessions {
            session.require_dat()?;
            let id = session.plan.catalog().sha256.parse()?;
            additions.push(BatchCatalog { id, session });
        }
        check_plans(
            self.catalogs
                .iter()
                .chain(&additions)
                .map(|catalog| &catalog.session.plan),
        )?;
        // Header/source text can be large even in a catalog with few records.
        // Enforce the shared byte budget before retaining any incoming sessions.
        write_batch(
            self.catalogs.iter().chain(&additions).map(|catalog| {
                (
                    &catalog.session.plan,
                    catalog.session.region().map(Region::label),
                )
            }),
            io::sink(),
        )?;
        let identities = additions.iter().map(|catalog| catalog.id).collect();
        self.catalogs.extend(additions);
        Ok(identities)
    }

    /// Removing the inspected catalog returns to All; other catalog state survives.
    pub fn remove(&mut self, id: CatalogId) -> io::Result<Session> {
        let index = self
            .catalogs
            .iter()
            .position(|catalog| catalog.id == id)
            .ok_or_else(missing_catalog)?;
        let removed = self.catalogs.remove(index);
        if self.selection == BatchSelection::Catalog(id) {
            self.selection = BatchSelection::All;
        }
        Ok(removed.session)
    }

    pub fn set_region(&mut self, id: CatalogId, region: Option<Region>) -> io::Result<()> {
        self.catalogs
            .iter_mut()
            .find(|catalog| catalog.id == id)
            .ok_or_else(missing_catalog)?
            .session
            .set_region(region)
    }

    /// Rows retain their catalog identity even when names and local indices match.
    pub fn review_rows<'a>(
        &'a self,
        preferences: Option<&'a SourcePreferences>,
    ) -> impl Iterator<Item = BatchReviewRow<'a>> {
        self.catalogs
            .iter()
            .filter(|catalog| {
                self.selection == BatchSelection::All
                    || self.selection == BatchSelection::Catalog(catalog.id)
            })
            .flat_map(move |catalog| {
                catalog
                    .session
                    .review_rows_with_preferences(preferences)
                    .map(move |row| BatchReviewRow {
                        catalog: catalog.id,
                        row,
                    })
            })
    }

    /// Aggregate over the whole batch, independently of the active detail view.
    pub fn summary(&self) -> BatchSummary {
        let mut summary = BatchSummary {
            catalogs: self.catalogs.len(),
            ..BatchSummary::default()
        };
        for row in self
            .catalogs
            .iter()
            .flat_map(|catalog| catalog.session.review_rows())
        {
            if row.index.is_none() {
                summary.warnings += 1;
                continue;
            }
            summary.components += 1;
            if row.skipped {
                summary.skipped += 1;
            } else if row.provider.is_some() {
                summary.with_sources += 1;
            } else {
                summary.without_sources += 1;
            }
            if !row.skipped
                && (row.review_reason.is_some()
                    || row.source_review.is_some()
                    || row.discovery_needs_review)
            {
                summary.needs_review += 1;
            }
        }
        summary
    }

    /// Freeze effective region/source choices. This is not a download approval.
    pub fn snapshot(&self) -> io::Result<BatchSnapshot> {
        if self.catalogs.is_empty() {
            return Err(invalid(
                "Add a catalog before exporting or reviewing a batch",
            ));
        }
        check_plans(
            self.catalogs
                .iter()
                .map(|catalog| catalog.session.effective_plan()),
        )?;
        // Hash and bound borrowed plans before allocating the frozen copy. A
        // future draft edit cannot force an unbounded clone before rejection.
        let mut digest = DigestWriter(Sha256::new());
        write_batch(
            self.catalogs.iter().map(|catalog| {
                (
                    catalog.session.effective_plan(),
                    catalog.session.region().map(Region::label),
                )
            }),
            &mut digest,
        )?;
        let plans: Vec<_> = self
            .catalogs
            .iter()
            .map(|catalog| BatchPlan {
                plan: catalog.session.effective_plan().clone(),
                region: catalog
                    .session
                    .region()
                    .map(|region| region.label().to_owned()),
            })
            .collect();
        Ok(BatchSnapshot {
            plans,
            fingerprint: BatchFingerprint(hex::encode(digest.0.finalize())),
        })
    }

    /// Export portable metadata without approving or changing a destination.
    pub fn export_plan(&self, path: &Path) -> io::Result<()> {
        if self.catalogs.is_empty() {
            return Err(invalid("Add a catalog before exporting a batch"));
        }
        check_plans(
            self.catalogs
                .iter()
                .map(|catalog| catalog.session.effective_plan()),
        )?;
        save_batch(
            self.catalogs.iter().map(|catalog| {
                (
                    catalog.session.effective_plan(),
                    catalog.session.region().map(Region::label),
                )
            }),
            path,
        )
    }

    /// Open a bounded batch or an existing single-catalog portable plan.
    pub fn open_plan(path: &Path) -> io::Result<Self> {
        Self::read_plan(File::open(path)?)
    }

    fn read_plan(input: impl Read) -> io::Result<Self> {
        let bytes = read_metadata_bytes(input)?;
        #[derive(Deserialize)]
        struct Kind {
            #[serde(default)]
            format: Option<String>,
        }
        let kind: Kind = serde_json::from_slice(&bytes).map_err(json_error)?;
        let mut batch = Self::new();
        if kind.format.is_none() {
            let (plan, fingerprint) = Plan::read_with_fingerprint(Cursor::new(bytes))?;
            batch.add_session(Session::new(plan, Some(fingerprint)))?;
            return Ok(batch);
        }
        if kind.format.as_deref() != Some(BATCH_FORMAT) {
            return Err(invalid("Unsupported portable batch format"));
        }
        // Count records before allocating the authoritative plans. Budgets apply
        // to the entire batch, not independently to every nested catalog.
        serde_json::from_slice::<BatchRecordCheck>(&bytes).map_err(json_error)?;
        let document: BatchDocument = serde_json::from_slice(&bytes).map_err(json_error)?;
        if document.format != BATCH_FORMAT || document.schema_version != BATCH_VERSION {
            return Err(invalid("Unsupported portable batch version"));
        }
        if document.catalogs.is_empty() {
            return Err(invalid(
                "A portable batch must contain at least one catalog",
            ));
        }
        // Importing metadata does not silently approve a machine-local run.
        // Validate the whole set once rather than rescanning an expanding batch.
        check_plans(document.catalogs.iter().map(|entry| &entry.plan))?;
        for entry in document.catalogs {
            let mut session = Session::new(entry.plan, None);
            session.require_dat()?;
            let id = session.plan.catalog().sha256.parse()?;
            if let Some(label) = entry.region {
                let region = session
                    .regions()
                    .iter()
                    .copied()
                    .find(|region| region.label() == label)
                    .ok_or_else(|| invalid("The saved region is not available in this catalog"))?;
                session.set_region(Some(region))?;
            }
            batch.catalogs.push(BatchCatalog { id, session });
        }
        Ok(batch)
    }
}

/// Identity of an exact frozen batch; distinct from a DAT content identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BatchFingerprint(String);

impl BatchFingerprint {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub struct BatchSnapshot {
    plans: Vec<BatchPlan>,
    fingerprint: BatchFingerprint,
}

impl BatchSnapshot {
    pub fn fingerprint(&self) -> &BatchFingerprint {
        &self.fingerprint
    }

    pub fn catalog_count(&self) -> usize {
        self.plans.len()
    }

    pub fn export_plan(&self, path: &Path) -> io::Result<()> {
        save_batch(
            self.plans
                .iter()
                .map(|entry| (&entry.plan, entry.region.as_deref())),
            path,
        )
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BatchDocument {
    format: String,
    schema_version: u32,
    catalogs: Vec<BatchPlan>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BatchPlan {
    plan: Plan,
    region: Option<String>,
}

#[derive(Deserialize)]
struct BatchRecordCheck {
    #[serde(rename = "catalogs", deserialize_with = "count_catalogs")]
    _catalogs: (),
}

fn count_catalogs<'de, D: Deserializer<'de>>(input: D) -> Result<(), D::Error> {
    struct CatalogCounter;
    impl<'de> Visitor<'de> for CatalogCounter {
        type Value = ();

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a bounded array of catalog plans")
        }

        fn visit_seq<S: SeqAccess<'de>>(self, mut sequence: S) -> Result<(), S::Error> {
            let mut catalogs = MAX_CATALOGS;
            let mut records = MAX_PLAN_RECORDS;
            let mut members = MAX_TORRENT_REVIEW_MEMBERS;
            #[derive(Deserialize)]
            struct CatalogRecords {
                plan: PlanRecordCheck,
            }
            while let Some(entry) = sequence.next_element::<CatalogRecords>()? {
                let plan = entry.plan;
                catalogs = catalogs
                    .checked_sub(1)
                    .ok_or_else(|| S::Error::custom("Too many catalogs in this batch"))?;
                records = records
                    .checked_sub(plan.records())
                    .ok_or_else(|| S::Error::custom("Combined batch record limit exceeded"))?;
                members = members
                    .checked_sub(plan.reviewed_members())
                    .ok_or_else(|| {
                        S::Error::custom("Combined torrent review member limit exceeded")
                    })?;
            }
            Ok(())
        }
    }
    input.deserialize_seq(CatalogCounter)
}

fn check_plans<'a>(plans: impl Iterator<Item = &'a Plan>) -> io::Result<()> {
    let mut catalogs = MAX_CATALOGS;
    let mut records = MAX_PLAN_RECORDS;
    let mut members = MAX_TORRENT_REVIEW_MEMBERS;
    let mut identities = HashSet::new();
    for plan in plans {
        plan.validate()?;
        catalogs = catalogs
            .checked_sub(1)
            .ok_or_else(|| invalid("A batch supports at most 256 catalogs"))?;
        if !identities.insert(plan.catalog().sha256.to_ascii_lowercase()) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "This exact catalog is already in the batch",
            ));
        }
        for set in plan.sets() {
            let count = 1_usize
                .checked_add(set.roms.len())
                .and_then(|count| count.checked_add(set.unsupported.len()))
                .ok_or_else(|| invalid("Combined batch record limit exceeded"))?;
            records = records
                .checked_sub(count)
                .ok_or_else(|| invalid("Combined batch record limit exceeded"))?;
        }
        let count = plan
            .torrent_piece_targets()
            .len()
            .checked_add(plan.torrent_piece_companions().len())
            .ok_or_else(|| invalid("Combined torrent review member limit exceeded"))?;
        members = members
            .checked_sub(count)
            .ok_or_else(|| invalid("Combined torrent review member limit exceeded"))?;
    }
    Ok(())
}

fn write_batch<'a>(
    plans: impl Iterator<Item = (&'a Plan, Option<&'a str>)>,
    output: impl Write,
) -> io::Result<()> {
    let mut output = MetadataWriter::new(output);
    write!(
        output,
        "{{\"format\":\"{BATCH_FORMAT}\",\"schema_version\":{BATCH_VERSION},\"catalogs\":["
    )?;
    for (index, (plan, region)) in plans.enumerate() {
        if index > 0 {
            output.write_all(b",")?;
        }
        output.write_all(b"{\"region\":")?;
        serde_json::to_writer(&mut output, &region).map_err(io::Error::other)?;
        output.write_all(b",\"plan\":")?;
        plan.write_json(&mut output)?;
        output.write_all(b"}")?;
    }
    output.write_all(b"]}\n")?;
    output.flush()
}

fn save_batch<'a>(
    plans: impl Iterator<Item = (&'a Plan, Option<&'a str>)>,
    path: &Path,
) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    write_batch(plans, BufWriter::new(temporary.as_file_mut()))?;
    temporary.as_file().sync_all()?;
    temporary
        .persist_noclobber(path)
        .map_err(|error| error.error)?;
    Ok(())
}

struct DigestWriter(Sha256);

impl Write for DigestWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn json_error(error: serde_json::Error) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("Invalid portable batch. {error}"),
    )
}

fn missing_catalog() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "This catalog is not in the batch")
}

#[cfg(test)]
mod tests;
