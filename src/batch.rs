//! Batch estimates, candidate comparisons, and spreadsheet exports.

use std::collections::HashSet;
use std::io::{self, BufWriter, Write};
use std::path::Path;

use crate::application::ReviewRow;
use crate::discover_command::{MAX_CANDIDATE_BYTES, charge_candidate_bytes};
use crate::discovery::{CatalogMatches, Evidence, Match};
use crate::internet_archive::ListedFile;
use crate::plan::{Catalog, Plan, PlanKind, ProviderLocator, Rom};
use crate::sources::SourcePreferences;

/// New workspace payload estimates, before reuse of existing files.
#[derive(Default)]
pub struct BatchEstimate {
    pub selected: usize,
    pub skipped: usize,
    pub unresolved: usize,
    pub transfer_files: usize,
    pub transfer_bytes: u128,
    pub unknown_transfers: usize,
    pub output_bytes: u128,
    pub unknown_outputs: usize,
}

pub(crate) fn estimate(plan: &Plan) -> BatchEstimate {
    let mut result = BatchEstimate::default();
    let mut transfers = HashSet::new();
    for rom in plan.sets().iter().flat_map(|set| &set.roms) {
        if rom.skipped {
            result.skipped += 1;
        } else if let Some(source) = &rom.source {
            result.selected += 1;
            match rom.size {
                Some(bytes) => result.output_bytes += u128::from(bytes),
                None => result.unknown_outputs += 1,
            }
            if transfers.insert(source) {
                let ProviderLocator::InternetArchive { file_size, .. } = source;
                match file_size {
                    Some(bytes) => result.transfer_bytes += u128::from(*bytes),
                    None => result.unknown_transfers += 1,
                }
            }
        } else {
            result.unresolved += 1;
        }
    }
    result.transfer_files = transfers.len();
    result
}

pub struct RowComparison {
    pub row: usize,
    pub candidates: Vec<CandidateChoice>,
}

pub struct CandidateChoice {
    pub item_id: String,
    pub file_path: String,
    pub size: Option<u64>,
    pub evidence: &'static str,
    pub(crate) file_md5: Option<String>,
    pub(crate) method: Evidence,
}

impl CandidateChoice {
    fn new(item_id: &str, file: &ListedFile, method: Evidence) -> Self {
        Self {
            item_id: item_id.into(),
            file_path: file.path.clone(),
            size: file.size,
            evidence: method.label(),
            file_md5: file.md5.clone(),
            method,
        }
    }

    pub(crate) fn locator(&self) -> ProviderLocator {
        ProviderLocator::InternetArchive {
            item_id: self.item_id.clone(),
            file_path: self.file_path.clone(),
            file_size: self.size,
            file_md5: self.file_md5.clone(),
        }
    }
}

pub(crate) fn compare(
    row: usize,
    set: &str,
    rom: &Rom,
    preferences: &SourcePreferences,
    output: &mut impl Write,
    list_item: impl FnMut(&str) -> io::Result<crate::internet_archive::ItemListing>,
) -> io::Result<RowComparison> {
    let loaded = crate::discover_command::load_listings(preferences, list_item, output)?;
    for (id, error) in &loaded.unavailable {
        writeln!(
            output,
            "Item {id:?} unavailable. {}",
            crate::safe_diagnostic(&error.to_string())
        )?;
    }
    if loaded.listings.is_empty() {
        return Err(io::Error::other(
            "Choose a reachable public item to compare candidates",
        ));
    }

    let mut candidates = Vec::new();
    let mut bytes_left = MAX_CANDIDATE_BYTES;
    for listing in &loaded.listings {
        // Compare the best evidence separately in each item so an earlier scope
        // cannot hide another scope's candidates.
        let mut matches = CatalogMatches::new(std::slice::from_ref(listing));
        match matches.find(set, rom)? {
            Match::Candidate {
                item_id,
                file,
                evidence,
            } => {
                charge_candidate_bytes(&mut bytes_left, item_id, file)?;
                candidates.push(CandidateChoice::new(item_id, file, evidence));
            }
            Match::Ambiguous {
                item_id,
                evidence,
                examples,
                total,
            } => {
                if total > examples.len() {
                    writeln!(
                        output,
                        "Showing {} of {total} equally ranked files in item {item_id:?}",
                        examples.len()
                    )?;
                }
                for file in examples {
                    charge_candidate_bytes(&mut bytes_left, item_id, file)?;
                    candidates.push(CandidateChoice::new(item_id, file, evidence));
                }
            }
            Match::Unresolved => {}
        }
    }
    Ok(RowComparison { row, candidates })
}

pub(crate) fn export_csv<'a>(
    catalog: &Catalog,
    rows: impl Iterator<Item = ReviewRow<'a>>,
    path: &Path,
) -> io::Result<()> {
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    {
        let mut writer = csv_writer(BufWriter::new(temporary.as_file_mut()));
        csv_header(&mut writer)?;
        for row in rows {
            csv_review_row(&mut writer, catalog, &row)?;
        }
        writer.flush()?;
    }
    temporary.as_file().sync_all()?;
    temporary
        .persist_noclobber(path)
        .map_err(|failure| failure.error)?;
    Ok(())
}

fn csv_review_row(
    output: &mut impl Write,
    catalog: &Catalog,
    row: &ReviewRow<'_>,
) -> io::Result<()> {
    let status = if row.skipped {
        "skipped"
    } else if row.ambiguity.is_some() {
        "ambiguous"
    } else if row.warning
        || row.source_review.is_some()
        || (row.provider.is_some() && row.review_reason.is_some())
    {
        "needs_review"
    } else if row.provider.is_some() {
        "selected"
    } else {
        "unresolved"
    };
    let ambiguity = row.ambiguity.map(|details| {
        format!(
            "{} equally ranked candidates in {:?}",
            details.total, details.item_id
        )
    });
    let detail = ambiguity
        .as_deref()
        .or_else(|| row.source_review.map(|status| status.reason()))
        .or(row.review_reason)
        .unwrap_or_default();
    let expected = row.size.map(|bytes| bytes.to_string()).unwrap_or_default();
    let transfer = row
        .transfer_size
        .map(|bytes| bytes.to_string())
        .unwrap_or_default();
    csv_fields(
        output,
        &[
            &catalog.sha256,
            row.set,
            row.rom,
            &expected,
            status,
            row.provider.unwrap_or_default(),
            row.item_id.unwrap_or_default(),
            row.file_path.unwrap_or_default(),
            &transfer,
            row.transfer_md5.unwrap_or_default(),
            row.evidence.unwrap_or_default(),
            detail,
        ],
    )
}

pub(crate) fn csv_header(output: &mut impl Write) -> io::Result<()> {
    csv_fields(
        output,
        &[
            "catalog_sha256",
            "set",
            "component",
            "expected_bytes",
            "status",
            "provider",
            "source_item",
            "source_file",
            "transfer_bytes",
            "listing_md5",
            "evidence",
            "detail",
        ],
    )
}

pub(crate) fn csv_rom(
    output: &mut impl Write,
    catalog: &Catalog,
    set: &str,
    rom: &Rom,
    status: &str,
    detail: Option<&str>,
    kind: PlanKind,
) -> io::Result<()> {
    let (provider, item, file, transfer, md5) = match &rom.source {
        Some(ProviderLocator::InternetArchive {
            item_id,
            file_path,
            file_size,
            file_md5,
        }) => (
            "Internet Archive",
            item_id.as_str(),
            file_path.as_str(),
            file_size.map(|bytes| bytes.to_string()).unwrap_or_default(),
            file_md5.as_deref().unwrap_or_default(),
        ),
        None => ("", "", "", String::new(), ""),
    };
    let expected = rom.size.map(|bytes| bytes.to_string()).unwrap_or_default();
    let evidence = if kind == PlanKind::ArchiveFiles && kind.review_reason(rom).is_none() {
        "Internet Archive listing size and MD5"
    } else {
        rom.evidence.map(Evidence::label).unwrap_or_default()
    };
    csv_fields(
        output,
        &[
            &catalog.sha256,
            set,
            &rom.name,
            &expected,
            status,
            provider,
            item,
            file,
            &transfer,
            md5,
            evidence,
            detail.unwrap_or_default(),
        ],
    )
}

/// A saved plan is bounded to 64 MiB. Allow room for CSV escaping, a repeated
/// catalog hash per row, and diagnostics from completed downloads.
pub(crate) fn csv_writer<W: Write>(output: W) -> impl Write {
    CsvWriter {
        output,
        remaining: 256 * 1024 * 1024,
    }
}

struct CsvWriter<W> {
    output: W,
    remaining: usize,
}

impl<W: Write> Write for CsvWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.remaining {
            return Err(io::Error::other(
                "CSV exceeds 256 MiB. Export a smaller batch.",
            ));
        }
        let written = self.output.write(bytes)?;
        self.remaining -= written;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

fn csv_fields(output: &mut impl Write, fields: &[&str]) -> io::Result<()> {
    for (index, field) in fields.iter().enumerate() {
        if index != 0 {
            output.write_all(b",")?;
        }
        output.write_all(b"\"")?;
        // Quoting alone does not prevent spreadsheet formula interpretation.
        if field.starts_with(['\t', '\r', '\n'])
            || field
                .trim_start()
                .starts_with(['=', '+', '-', '@', '＝', '＋', '－', '＠'])
        {
            output.write_all(b"'")?;
        }
        for (part_index, part) in field.split('"').enumerate() {
            if part_index != 0 {
                output.write_all(b"\"\"")?;
            }
            output.write_all(part.as_bytes())?;
        }
        output.write_all(b"\"")?;
    }
    output.write_all(b"\r\n")
}
