//! Batch estimates, candidate comparisons, and spreadsheet exports.

use std::collections::HashSet;
use std::io::{self, BufWriter, Write};
use std::path::Path;

use crate::discover_command::{MAX_CANDIDATE_BYTES, charge_candidate_bytes};
use crate::discovery::{CatalogMatches, Evidence, Match};
use crate::internet_archive::ListedFile;
use crate::plan::{Catalog, Plan, ProviderLocator, Rom};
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

pub(crate) fn export_csv(plan: &Plan, path: &Path) -> io::Result<()> {
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    {
        let mut writer = csv_writer(BufWriter::new(temporary.as_file_mut()));
        csv_header(&mut writer)?;
        for set in plan.sets() {
            for rom in &set.roms {
                let issue = rom.review_reason();
                let status = if rom.skipped {
                    "skipped"
                } else if issue.is_some() {
                    "needs_review"
                } else if rom.source.is_some() {
                    "selected"
                } else {
                    "unresolved"
                };
                csv_rom(&mut writer, plan.catalog(), &set.name, rom, status, issue)?;
            }
            for note in &set.unsupported {
                csv_fields(
                    &mut writer,
                    &[
                        &plan.catalog().sha256,
                        &set.name,
                        note,
                        "",
                        "needs_review",
                        "",
                        "",
                        "",
                        "",
                        "",
                        "Unsupported component",
                    ],
                )?;
            }
        }
        writer.flush()?;
    }
    temporary.as_file().sync_all()?;
    temporary
        .persist_noclobber(path)
        .map_err(|failure| failure.error)?;
    Ok(())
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
) -> io::Result<()> {
    let (provider, item, file, transfer) = match &rom.source {
        Some(ProviderLocator::InternetArchive {
            item_id,
            file_path,
            file_size,
            ..
        }) => (
            "Internet Archive",
            item_id.as_str(),
            file_path.as_str(),
            file_size.map(|bytes| bytes.to_string()).unwrap_or_default(),
        ),
        None => ("", "", "", String::new()),
    };
    let expected = rom.size.map(|bytes| bytes.to_string()).unwrap_or_default();
    let evidence = rom.evidence.map(Evidence::label).unwrap_or_default();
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
