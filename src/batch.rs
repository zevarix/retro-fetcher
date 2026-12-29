//! Batch estimates, candidate comparisons, and spreadsheet exports.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::ops::Range;
use std::path::Path;

use crate::application::ReviewRow;
use crate::discover_command::{
    DiscoveryProviders, MAX_CANDIDATE_BYTES, charge_candidate_bytes, load_listings,
};
use crate::discovery::{CatalogMatches, Evidence, ListedCandidate, Match};
use crate::download::WorkspaceStatus;
use crate::edgeemu::EdgeEmuCandidate;
use crate::github_releases::{GithubReleaseListing, GithubReleaseScope};
use crate::internet_archive::ItemListing;
use crate::minerva;
use crate::plan::{Catalog, Plan, PlanKind, ProviderLocator, Rom};
use crate::run_plan::RunView;
use crate::sources::{SourceDefinition, SourceId, SourcePreferences};
use crate::torrent::TorrentFile;

/// New workspace payload estimates, before reuse of existing files.
#[derive(Default)]
pub struct BatchEstimate {
    pub selected: usize,
    pub skipped: usize,
    /// All unskipped components without a usable source.
    pub unresolved: usize,
    /// Subset of `unresolved` that needs catalog review before source selection.
    pub unresolved_needing_review: usize,
    pub transfer_files: usize,
    pub transfer_bytes: u128,
    pub unknown_transfers: usize,
    /// Known file lengths count distinct selected torrent members, not companions.
    pub torrent_members: usize,
    pub torrent_member_bytes: u128,
    /// Missing piece ranges are different from unknown source file lengths.
    pub missing_piece_windows: usize,
    pub unknown_file_sizes: usize,
    /// Extra bytes in the union of complete pieces, when every range is known.
    pub torrent_boundary_bytes: Option<u128>,
    pub output_bytes: u128,
    pub unknown_outputs: usize,
}

pub(crate) fn estimate(plan: &Plan) -> BatchEstimate {
    estimate_with(plan, |_| true, |_, _| None)
}

pub(crate) fn estimate_with(
    plan: &Plan,
    included_set: impl Fn(usize) -> bool,
    checked_piece_bytes: impl Fn(usize, &TorrentFile) -> Option<u64>,
) -> BatchEstimate {
    let windows = plan.torrent_windows().collect();
    let rows = plan
        .sets()
        .iter()
        .enumerate()
        .flat_map(|(set_index, set)| set.roms.iter().map(move |rom| (set_index, rom)))
        .enumerate()
        .filter(|(_, (set_index, _))| included_set(*set_index))
        .map(|(row, (_, rom))| (row, rom));
    estimate_rows(plan.kind(), rows, &windows, checked_piece_bytes)
}

/// Aggregate original components while counting complete source locators once.
/// Torrent boundary overhead stays unknown until actual piece coverage is checked.
pub(crate) fn estimate_run(run: &RunView<'_>) -> BatchEstimate {
    let windows = run
        .catalogs()
        .iter()
        .flat_map(|catalog| catalog.plan.torrent_windows())
        .collect();
    estimate_rows(
        run.kind(),
        run.rows().map(|row| (row.ordinal - 1, row.rom)),
        &windows,
        |_, _| None,
    )
}

fn estimate_rows<'a>(
    kind: PlanKind,
    rows: impl Iterator<Item = (usize, &'a Rom)>,
    windows: &HashMap<&TorrentFile, &Range<u64>>,
    checked_piece_bytes: impl Fn(usize, &TorrentFile) -> Option<u64>,
) -> BatchEstimate {
    let mut result = BatchEstimate::default();
    let mut transfers = HashSet::new();
    let mut ranges = Vec::new();
    for (row, rom) in rows {
        if rom.skipped {
            result.skipped += 1;
        } else if kind.review_reason(rom).is_some() {
            // A locator on an imported row cannot make a missing DAT digest usable.
            result.unresolved += 1;
            result.unresolved_needing_review += 1;
        } else if let Some(source) = &rom.source {
            result.selected += 1;
            match rom.size {
                Some(bytes) => result.output_bytes += u128::from(bytes),
                None => result.unknown_outputs += 1,
            }
            if transfers.insert(source) {
                let bytes = match source {
                    ProviderLocator::BitTorrent(file) => {
                        result.torrent_members += 1;
                        result.torrent_member_bytes += u128::from(file.size);
                        if let Some(window) = windows.get(file) {
                            ranges.push((file.info_hash.as_str(), *window));
                            continue;
                        }
                        // A transient length cannot identify overlap with another target.
                        result.missing_piece_windows += 1;
                        checked_piece_bytes(row, file)
                    }
                    _ => {
                        let size = source.file_size();
                        if size.is_none() {
                            result.unknown_file_sizes += 1;
                        }
                        size
                    }
                };
                match bytes {
                    Some(bytes) => result.transfer_bytes += u128::from(bytes),
                    None => result.unknown_transfers += 1,
                }
            }
        } else {
            result.unresolved += 1;
        }
    }
    let piece_bytes = covered_bytes(ranges);
    if result.torrent_members > 0 && result.missing_piece_windows == 0 {
        result.torrent_boundary_bytes = piece_bytes.checked_sub(result.torrent_member_bytes);
    }
    result.transfer_bytes += piece_bytes;
    result.transfer_files = transfers.len();
    result
}

pub(crate) fn saved_torrent_bytes(plan: &Plan) -> Option<u128> {
    let windows: Vec<_> = plan
        .torrent_windows()
        .map(|(file, range)| (file.info_hash.as_str(), range))
        .collect();
    (!windows.is_empty() && windows.len() == plan.torrent_piece_targets().len())
        .then(|| covered_bytes(windows))
}

/// Adjacent targets of one torrent can use the same piece. Count it once.
fn covered_bytes(mut windows: Vec<(&str, &Range<u64>)>) -> u128 {
    windows.sort_unstable_by_key(|(hash, range)| (*hash, range.start));
    let mut total = 0;
    let mut previous = None;
    let mut end = 0;
    for (hash, range) in windows {
        if previous != Some(hash) {
            previous = Some(hash);
            end = 0;
        }
        if range.end > end {
            total += u128::from(range.end - range.start.max(end));
            end = range.end;
        }
    }
    total
}

#[derive(Clone)]
pub struct RowComparison {
    pub row: usize,
    pub candidates: Vec<CandidateChoice>,
}

#[derive(Clone)]
pub struct CandidateChoice {
    pub provider: &'static str,
    pub item_id: String,
    pub file_path: String,
    pub size: Option<u64>,
    pub evidence: &'static str,
    pub(crate) source: CandidateSource,
    local_transfer_host: Option<String>,
}

#[derive(Clone)]
pub(crate) enum CandidateSource {
    Listed(ProviderLocator, Evidence),
    Minerva(SourceId, minerva::Candidate),
    EdgeEmu(EdgeEmuCandidate),
}

impl CandidateChoice {
    fn new(file: ListedCandidate<'_>, method: Evidence) -> Self {
        let source = file.locator();
        Self {
            provider: source.provider_name(),
            item_id: source.scope_label().into_owned(),
            file_path: source.file_path().to_owned(),
            size: source.file_size(),
            evidence: method.label(),
            source: CandidateSource::Listed(source, method),
            local_transfer_host: file.manifest_origin().map(|(_, host)| host.to_owned()),
        }
    }

    pub(crate) fn minerva(
        source: &'static SourceDefinition,
        scope: &str,
        candidate: minerva::Candidate,
    ) -> Self {
        Self {
            provider: source.name,
            item_id: scope.to_owned(),
            file_path: candidate.path.clone(),
            size: None,
            evidence: "Catalog filename match",
            source: CandidateSource::Minerva(source.id, candidate),
            local_transfer_host: None,
        }
    }

    /// This catalog candidate needs user approval to contact BitTorrent peers.
    pub fn requires_peers(&self) -> bool {
        matches!(self.source, CandidateSource::Minerva(..))
    }

    pub(crate) fn edge_emu(candidate: EdgeEmuCandidate) -> Self {
        Self {
            provider: SourceId::EdgeEmu.definition().name,
            item_id: candidate.system.clone(),
            file_path: candidate.name.clone(),
            size: None,
            evidence: "Catalog filename match",
            source: CandidateSource::EdgeEmu(candidate),
            local_transfer_host: None,
        }
    }

    pub fn requires_zip_metadata(&self) -> bool {
        matches!(self.source, CandidateSource::EdgeEmu(_))
    }

    pub fn listing_sha256(&self) -> Option<&str> {
        match &self.source {
            CandidateSource::Listed(source, _) => source.listing_sha256(),
            CandidateSource::Minerva(..) | CandidateSource::EdgeEmu(_) => None,
        }
    }

    pub fn manifest_asset_id(&self) -> Option<&str> {
        match &self.source {
            CandidateSource::Listed(ProviderLocator::HttpsManifest(asset), _) => {
                Some(&asset.asset_id)
            }
            _ => None,
        }
    }

    /// The approved host at discovery time. The current link is resolved again for transfer.
    pub fn local_transfer_host(&self) -> Option<&str> {
        self.local_transfer_host.as_deref()
    }
}

pub(crate) fn compare(
    row: usize,
    set: &str,
    rom: &Rom,
    preferences: &SourcePreferences,
    output: &mut impl Write,
    providers: DiscoveryProviders<
        impl FnMut(&str) -> io::Result<ItemListing>,
        impl FnMut(&GithubReleaseScope) -> io::Result<GithubReleaseListing>,
    >,
) -> io::Result<RowComparison> {
    let loaded = load_listings(preferences, providers, output)?;
    loaded.write_unavailable(output)?;
    if loaded.listings.is_empty() {
        return Err(io::Error::other(
            "Choose a source scope that can be read to compare candidates",
        ));
    }

    let mut candidates = Vec::new();
    let mut bytes_left = MAX_CANDIDATE_BYTES;
    let mut matches = CatalogMatches::new(&loaded.listings);
    // Compare each scope separately so priority does not hide other candidates.
    for found in matches.find_each(set, rom) {
        match found? {
            Match::Candidate { file, evidence } => {
                charge_candidate_bytes(&mut bytes_left, &file.scope_label(), file)?;
                candidates.push(CandidateChoice::new(file, evidence));
            }
            Match::Ambiguous {
                first,
                evidence,
                examples,
                total,
            } => {
                let scope = first.scope_label();
                if total > examples.len() {
                    writeln!(
                        output,
                        "Showing {} of {total} equally ranked files in {} scope {scope:?}",
                        examples.len(),
                        first.provider_name(),
                    )?;
                }
                for file in examples {
                    charge_candidate_bytes(&mut bytes_left, &scope, file)?;
                    candidates.push(CandidateChoice::new(file, evidence));
                }
            }
            Match::Review(reason) => writeln!(output, "Needs review — {reason}")?,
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
    publish_csv(path, |writer| {
        for row in rows {
            csv_review_row(writer, catalog, &row)?;
        }
        Ok(())
    })
}

pub(crate) fn export_workspace_csv(
    plan: &Plan,
    status: WorkspaceStatus,
    path: &Path,
) -> io::Result<()> {
    let components = plan
        .sets()
        .iter()
        .flat_map(|set| set.roms.iter().map(|rom| (set.name.as_str(), rom)));

    publish_csv(path, |writer| {
        for ((set, rom), row) in components.zip(status.rows) {
            csv_rom(
                writer,
                plan.catalog(),
                set,
                rom,
                row.outcome.label(),
                row.detail.as_deref(),
                plan.kind(),
            )?;
        }
        Ok(())
    })
}

/// Export the frozen global row alongside the original catalog-local identity.
pub(crate) fn export_run_workspace_csv(
    run: &RunView<'_>,
    status: WorkspaceStatus,
    path: &Path,
) -> io::Result<()> {
    if status.rows.len() != run.len()
        || run.rows().zip(&status.rows).any(|(row, status)| {
            status.row != row.ordinal || status.origin != run.is_batch().then_some(row.origin)
        })
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Workspace outcomes do not match the reviewed run origins",
        ));
    }
    publish_csv_document(path, |writer| {
        writer.write_all(b"\"run_row\",\"catalog_row\",")?;
        csv_header(writer)?;
        for (row, status) in run.rows().zip(status.rows) {
            write!(writer, "\"{}\",\"{}\",", row.ordinal, row.origin.row)?;
            csv_rom(
                writer,
                row.plan.catalog(),
                &row.set.name,
                row.rom,
                status.outcome.label(),
                status.detail.as_deref(),
                row.plan.kind(),
            )?;
        }
        Ok(())
    })
}

fn publish_csv(
    path: &Path,
    write_rows: impl FnOnce(&mut CsvWriter<BufWriter<&mut File>>) -> io::Result<()>,
) -> io::Result<()> {
    publish_csv_document(path, |writer| {
        csv_header(writer)?;
        write_rows(writer)
    })
}

fn publish_csv_document(
    path: &Path,
    write_document: impl FnOnce(&mut CsvWriter<BufWriter<&mut File>>) -> io::Result<()>,
) -> io::Result<()> {
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    {
        let mut writer = csv_writer(BufWriter::new(temporary.as_file_mut()));
        write_document(&mut writer)?;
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
    let provider = row
        .provider
        .or_else(|| row.ambiguity.map(|details| details.provider));
    let scope = row
        .item_id
        .as_deref()
        .or_else(|| row.ambiguity.map(|details| details.item_id.as_str()));
    csv_fields(
        output,
        &[
            &catalog.sha256,
            row.set,
            row.rom,
            &expected,
            status,
            provider.unwrap_or_default(),
            scope.unwrap_or_default(),
            row.file_path.unwrap_or_default(),
            &transfer,
            row.evidence.unwrap_or_default(),
            detail,
            row.transfer_md5.unwrap_or_default(),
            row.source_listing_sha256.unwrap_or_default(),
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
            "evidence",
            "detail",
            "listing_md5",
            "listing_sha256",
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
    let source = rom.source.as_ref();
    let scope = source.map(ProviderLocator::scope_label).unwrap_or_default();
    let transfer = source
        .and_then(ProviderLocator::file_size)
        .map(|bytes| bytes.to_string())
        .unwrap_or_default();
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
            source
                .map(ProviderLocator::provider_name)
                .unwrap_or_default(),
            &scope,
            source.map(ProviderLocator::file_path).unwrap_or_default(),
            &transfer,
            evidence,
            detail.unwrap_or_default(),
            source
                .and_then(ProviderLocator::listing_md5)
                .unwrap_or_default(),
            source
                .and_then(ProviderLocator::listing_sha256)
                .unwrap_or_default(),
        ],
    )
}

/// A saved plan is bounded to 64 MiB. Allow room for CSV escaping, a repeated
/// catalog hash per row, and diagnostics from completed downloads.
pub(crate) fn csv_writer<W: Write>(output: W) -> CsvWriter<W> {
    CsvWriter {
        output,
        remaining: 256 * 1024 * 1024,
    }
}

pub(crate) struct CsvWriter<W> {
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
