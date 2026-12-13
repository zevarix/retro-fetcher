//! Original catalog plans and their stable projection into one reviewed run.
//!
//! The existing single-plan bytes remain a valid reviewed definition. A batch
//! keeps each effective Plan intact; its global ordinals never become DAT IDs.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::path::Path;
use std::str::FromStr;

use serde::de::{Error as _, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};

use crate::plan::{
    GameSet, MAX_PLAN_RECORDS, MetadataWriter, Plan, PlanKind, PlanRecordCheck, Rom,
    read_metadata_bytes,
};

const BATCH_FORMAT: &str = "retro-fetcher-batch";
const BATCH_VERSION: u32 = 1;
pub(crate) const MAX_CATALOGS: usize = 256;

/// Identity of the exact DAT bytes; display names and row positions are not IDs.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct CatalogId([u8; 32]);

impl CatalogId {
    pub(crate) fn from_digest(digest: [u8; 32]) -> Self {
        Self(digest)
    }
}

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

impl Serialize for CatalogId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for CatalogId {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct Identity;
        impl Visitor<'_> for Identity {
            type Value = CatalogId;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a complete SHA-256 catalog identity")
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                value.parse().map_err(E::custom)
            }
        }
        input.deserialize_str(Identity)
    }
}

/// A zero-based component index within one exact catalog, not a transfer ordinal.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BatchRowId {
    pub catalog: CatalogId,
    pub row: usize,
}

/// One effective catalog plan and the region label retained by portable review.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BatchPlan {
    pub(crate) plan: Plan,
    pub(crate) region: Option<String>,
}

/// Metadata describing a complete run. Possessing this value grants no approval;
/// a caller must separately bind its exact serialized bytes to a workspace.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ReviewedPlan {
    Single(Plan),
    Batch(Vec<BatchPlan>),
}

impl ReviewedPlan {
    pub(crate) fn read_with_fingerprint(input: impl Read) -> io::Result<(Self, String)> {
        #[cfg(test)]
        crate::test_work::record(|work| work.fingerprint_reads += 1);
        let bytes = read_metadata_bytes(input)?;
        #[derive(Deserialize)]
        struct Kind {
            #[serde(default)]
            format: Option<String>,
        }
        let kind: Kind = serde_json::from_slice(&bytes).map_err(json_error)?;
        let definition = match kind.format.as_deref() {
            None => Self::Single(Plan::from_json(&bytes)?),
            Some(BATCH_FORMAT) => {
                // Check nested counts before allocating the authoritative Plans.
                serde_json::from_slice::<BatchRecordCheck>(&bytes).map_err(json_error)?;
                let document: BatchDocument = serde_json::from_slice(&bytes).map_err(json_error)?;
                if document.format != BATCH_FORMAT || document.schema_version != BATCH_VERSION {
                    return Err(invalid("Unsupported portable batch version"));
                }
                let definition = Self::Batch(document.catalogs);
                definition.as_borrowed().validate()?;
                definition
            }
            Some(_) => return Err(invalid("Unsupported portable batch format")),
        };
        Ok((definition, hex::encode(Sha256::digest(bytes))))
    }

    pub(crate) fn open_with_fingerprint(path: &Path) -> io::Result<(Self, String)> {
        #[cfg(test)]
        crate::test_work::record(|work| work.plan_opens += 1);
        Self::read_with_fingerprint(File::open(path)?)
    }

    pub(crate) fn as_borrowed(&self) -> BorrowedPlan<'_> {
        match self {
            Self::Single(plan) => BorrowedPlan::Single(plan),
            Self::Batch(plans) => BorrowedPlan::Batch(plans),
        }
    }

    pub(crate) fn into_single(self) -> io::Result<Plan> {
        match self {
            Self::Single(plan) => Ok(plan),
            Self::Batch(_) => Err(invalid(
                "This reviewed run contains a catalog batch. Open it through the batch workflow.",
            )),
        }
    }
}

/// Borrowed definition used during review and atomic workspace admission.
#[derive(Clone, Copy)]
pub(crate) enum BorrowedPlan<'a> {
    Single(&'a Plan),
    Batch(&'a [BatchPlan]),
}

impl BorrowedPlan<'_> {
    pub(crate) fn validate(self) -> io::Result<()> {
        match self {
            Self::Single(plan) => plan.validate(),
            Self::Batch(plans) => {
                if plans.is_empty() {
                    return Err(invalid(
                        "A portable batch must contain at least one catalog",
                    ));
                }
                check_plans(plans.iter().map(|entry| &entry.plan))?;
                if plans.iter().any(|entry| entry.plan.kind() != PlanKind::Dat) {
                    return Err(invalid("A catalog batch requires DAT or FixDAT plans"));
                }
                Ok(())
            }
        }
    }

    pub(crate) fn write_json(self, output: impl Write) -> io::Result<()> {
        self.validate()?;
        match self {
            Self::Single(plan) => plan.write_json(output),
            Self::Batch(plans) => write_batch(
                plans
                    .iter()
                    .map(|entry| (&entry.plan, entry.region.as_deref())),
                output,
            ),
        }
    }

    pub(crate) fn matches(self, saved: &ReviewedPlan) -> bool {
        match (self, saved) {
            (Self::Single(current), ReviewedPlan::Single(saved)) => current == saved,
            (Self::Batch(current), ReviewedPlan::Batch(saved)) => current == saved,
            _ => false,
        }
    }
}

/// A catalog's borrowed source and fixed offsets within this exact run.
#[derive(Clone, Copy)]
pub(crate) struct RunCatalog<'a> {
    pub(crate) id: CatalogId,
    pub(crate) plan: &'a Plan,
    pub(crate) region: Option<&'a str>,
    row_offset: usize,
    set_offset: usize,
}

/// One original component plus its stable identity in the frozen queue.
#[derive(Clone, Copy)]
pub(crate) struct RunRow<'a> {
    /// One-based global ordinal used by existing transfer/recovery APIs.
    pub(crate) ordinal: usize,
    /// Original catalog identity and zero-based local component index.
    pub(crate) origin: BatchRowId,
    /// Zero-based set number used by the existing internal output layout.
    pub(crate) global_set_index: usize,
    pub(crate) plan: &'a Plan,
    pub(crate) set: &'a GameSet,
    pub(crate) rom: &'a Rom,
}

/// A bounded borrowed projection. No catalog metadata or component is cloned.
pub(crate) struct RunView<'a> {
    catalogs: Vec<RunCatalog<'a>>,
    rows: usize,
    kind: PlanKind,
    batch: bool,
}

impl<'a> RunView<'a> {
    pub(crate) fn new(definition: BorrowedPlan<'a>) -> io::Result<Self> {
        definition.validate()?;
        let (kind, batch, capacity) = match definition {
            BorrowedPlan::Single(plan) => (plan.kind(), false, 1),
            BorrowedPlan::Batch(plans) => (PlanKind::Dat, true, plans.len()),
        };
        let mut view = Self {
            catalogs: Vec::with_capacity(capacity),
            rows: 0,
            kind,
            batch,
        };
        let mut sets = 0_usize;
        let mut add = |plan: &'a Plan, region: Option<&'a str>| -> io::Result<()> {
            let row_offset = view.rows;
            let set_offset = sets;
            for set in plan.sets() {
                view.rows = view.rows.checked_add(set.roms.len()).ok_or_else(|| {
                    invalid("Combined batch component count cannot be represented")
                })?;
            }
            sets = sets
                .checked_add(plan.sets().len())
                .ok_or_else(|| invalid("Combined batch set count cannot be represented"))?;
            view.catalogs.push(RunCatalog {
                id: plan.catalog_id()?,
                plan,
                region,
                row_offset,
                set_offset,
            });
            Ok(())
        };
        match definition {
            BorrowedPlan::Single(plan) => add(plan, None)?,
            BorrowedPlan::Batch(plans) => {
                for entry in plans {
                    add(&entry.plan, entry.region.as_deref())?;
                }
            }
        }
        Ok(view)
    }

    pub(crate) fn catalogs(&self) -> &[RunCatalog<'a>] {
        &self.catalogs
    }

    pub(crate) fn kind(&self) -> PlanKind {
        self.kind
    }

    pub(crate) fn is_batch(&self) -> bool {
        self.batch
    }

    pub(crate) fn len(&self) -> usize {
        self.rows
    }

    pub(crate) fn rows(&self) -> impl Iterator<Item = RunRow<'a>> + '_ {
        self.catalogs.iter().flat_map(|catalog| {
            let RunCatalog {
                id,
                plan,
                row_offset,
                set_offset,
                ..
            } = *catalog;
            plan.sets()
                .iter()
                .enumerate()
                .scan(0, move |local_row, (local_set_index, set)| {
                    let start = *local_row;
                    // Construction validated the complete aggregate count.
                    *local_row += set.roms.len();
                    Some((local_set_index, start, set))
                })
                .flat_map(move |(local_set_index, start, set)| {
                    set.roms.iter().enumerate().map(move |(index, rom)| {
                        let local_row = start + index;
                        RunRow {
                            ordinal: row_offset + local_row + 1,
                            origin: BatchRowId {
                                catalog: id,
                                row: local_row,
                            },
                            global_set_index: set_offset + local_set_index,
                            plan,
                            set,
                            rom,
                        }
                    })
                })
        })
    }

    /// Resolve one existing transfer ordinal. Bulk consumers should stream rows.
    pub(crate) fn row(&self, ordinal: usize) -> Option<RunRow<'a>> {
        self.rows().nth(ordinal.checked_sub(1)?)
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
            // Each plan enforces its own piece review. Bound the aggregate by
            // the portable batch record and serialized metadata budgets.
            let mut members = MAX_PLAN_RECORDS;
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

/// Validate a draft's combined records without retaining incoming metadata.
pub(crate) fn check_plans<'a>(plans: impl Iterator<Item = &'a Plan>) -> io::Result<()> {
    let mut catalogs = MAX_CATALOGS;
    let mut records = MAX_PLAN_RECORDS;
    // Each plan enforces its own piece review. Bound the aggregate by
    // the portable batch record and serialized metadata budgets.
    let mut members = MAX_PLAN_RECORDS;
    let mut identities = HashSet::new();
    let mut request_ids = HashMap::new();
    for plan in plans {
        plan.validate()?;
        catalogs = catalogs
            .checked_sub(1)
            .ok_or_else(|| invalid("A batch supports at most 256 catalogs"))?;
        let id = plan.catalog_id()?;
        if let Some(origin) = &plan.catalog().collection_origin
            && request_ids
                .insert(origin.request_id(), id)
                .is_some_and(|prior| prior != id)
        {
            return Err(invalid(&format!(
                "Collection request {} has conflicting saved contents. Open the intended original.",
                origin.request_id()
            )));
        }
        if !identities.insert(id) {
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

/// Write the existing portable batch v1 bytes, enforcing the shared byte budget.
pub(crate) fn write_batch<'a>(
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

pub(crate) fn save_batch<'a>(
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

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn json_error(error: serde_json::Error) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("Invalid reviewed plan JSON. {error}"),
    )
}

#[cfg(test)]
mod tests;
