//! Read-only summaries of the attempts recorded for one reviewed plan.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use super::require_regular;
use crate::directory::DirectoryAnchor;
use crate::plan::{MAX_PLAN_RECORDS, PlanKind, ProviderLocator, Rom};
use crate::run_plan::{BatchRowId, RunRow, RunView};
use crate::torrent::TorrentMemberVerification;
use crate::torrent::diagnostics::TorrentFailureDiagnostics;
#[cfg(test)]
use crate::{plan::Plan, run_plan::BorrowedPlan};

// A line can contain the plan's full 64 MiB of metadata plus result fields.
const MAX_REPORT_LINE_BYTES: u64 = 64 * 1024 * 1024 + 4096;
const MAX_REPORT_HISTORY_BYTES: u64 = 512 * 1024 * 1024;
const MAX_REPORTS: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryFailure {
    Retryable,
    RestartPartial,
    Unavailable,
    RateLimited,
    Verification,
    Other,
}

impl RecoveryFailure {
    pub fn label(self) -> &'static str {
        match self {
            Self::Retryable => "Retryable",
            Self::RestartPartial => "Partial needs restart",
            Self::Unavailable => "Source unavailable",
            Self::RateLimited => "Source rate limited",
            Self::Verification => "Verification failed",
            Self::Other => "Other failure",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RowOutcome {
    Pending,
    Verified,
    AlreadyVerified,
    NeedsReview,
    Skipped,
    Unresolved,
    Failed,
    Stopped,
}

impl RowOutcome {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "Pending",
            Self::Verified => "Verified",
            Self::AlreadyVerified => "Already verified",
            Self::NeedsReview => "Needs review",
            Self::Skipped => "Skipped",
            Self::Unresolved => "Unresolved",
            Self::Failed => "Failed",
            Self::Stopped => "Stopped",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct WorkspaceRow {
    pub row: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<BatchRowId>,
    pub outcome: RowOutcome,
    pub bytes_downloaded: Option<u64>,
    pub total_bytes: Option<u64>,
    pub failure_kind: Option<RecoveryFailure>,
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub torrent_diagnostics: Option<TorrentFailureDiagnostics>,
}

/// Most recent recorded outcome per plan row, in plan order. Before any reuse,
/// the download runner verifies the files that are present in the workspace.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct WorkspaceStatus {
    pub rows: Vec<WorkspaceRow>,
}

#[derive(Deserialize)]
struct RecordedRow {
    row_index: Option<usize>,
    origin: Option<BatchRowId>,
    plan_sha256: Option<String>,
    set_index: usize,
    rom: String,
    source: Option<ProviderLocator>,
    outcome: RowOutcome,
    bytes_downloaded: Option<u64>,
    total_bytes: Option<u64>,
    failure_kind: Option<RecoveryFailure>,
    detail: Option<String>,
    torrent_member: Option<TorrentMemberVerification>,
    #[serde(default)]
    torrent_diagnostics: Option<TorrentFailureDiagnostics>,
}

#[derive(Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct ReportFile {
    attempt: Option<u64>,
    modified: SystemTime,
    created: Option<SystemTime>,
    path: PathBuf,
}

#[cfg(test)]
pub(super) fn inspect(
    plan: &Plan,
    fingerprint: &str,
    folder: &Path,
) -> io::Result<WorkspaceStatus> {
    let run = RunView::new(BorrowedPlan::Single(plan))?;
    inspect_view(&run, fingerprint, folder)
}

pub(super) fn inspect_view(
    run: &RunView<'_>,
    fingerprint: &str,
    folder: &Path,
) -> io::Result<WorkspaceStatus> {
    inspect_view_with_receipts(run, fingerprint, folder, &[], |_, _, _| {})
}

pub(super) fn inspect_view_with_receipts(
    run: &RunView<'_>,
    fingerprint: &str,
    folder: &Path,
    receipt_rows: &[usize],
    mut record_receipt: impl FnMut(usize, TorrentMemberVerification, bool),
) -> io::Result<WorkspaceStatus> {
    // A trailing slash or `/.` can cause a directory symlink leaf to be followed.
    let folder: PathBuf = folder.components().collect();
    let root = DirectoryAnchor::open(&folder)?;
    verify_plan(&root, fingerprint)?;
    let targets: Vec<_> = run.rows().collect();
    let mut rows: Vec<_> = targets
        .iter()
        .map(|row| {
            initial_row(
                row.ordinal,
                run.is_batch().then_some(row.origin),
                run.kind(),
                row.rom,
            )
        })
        .collect();
    let mut pending = rows
        .iter()
        .filter(|row| row.outcome == RowOutcome::Pending)
        .count();
    let mut pending_receipts: HashSet<_> = receipt_rows
        .iter()
        .copied()
        .filter(|row| {
            row.checked_sub(1)
                .and_then(|index| rows.get(index))
                .is_some_and(|row| row.outcome == RowOutcome::Pending)
        })
        .collect();
    let mut newest_report = vec![None; rows.len()];
    let mut awaiting_bytes = 0;
    let mut legacy_rows = None;
    let mut bytes_left = MAX_REPORT_HISTORY_BYTES;
    for (report_index, ReportFile { path, .. }) in reports(&root)?.into_iter().rev().enumerate() {
        root.verify_current()?;
        let file = match open_regular(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let length = file.metadata()?.len();
        let Some(remaining) = bytes_left.checked_sub(length) else {
            if pending == 0 {
                break;
            }
            return Err(invalid_data(
                "The workspace has too much result history to inspect",
            ));
        };
        bytes_left = remaining;
        read_report(&path, file, length, |record| {
            match record.plan_sha256.as_deref() {
                Some(digest) if digest != fingerprint => {
                    return Err(invalid_data("Result belongs to a different reviewed plan"));
                }
                None if run.is_batch() || record.row_index.is_some() => {
                    return Err(invalid_data("Result is missing its reviewed plan identity"));
                }
                _ => {}
            }
            let row = match record.row_index {
                Some(row) => row,
                None if run.is_batch() => {
                    return Err(invalid_data(
                        "Batch result is missing its global row identity",
                    ));
                }
                None => {
                    let legacy = legacy_rows.get_or_insert_with(|| legacy_index(&targets));
                    match legacy.get(&(record.set_index, record.rom.as_str())) {
                        Some(Some(row)) => *row,
                        Some(None) => return Ok(()),
                        None => {
                            return Err(invalid_data(
                                "Result row does not exist in the reviewed plan",
                            ));
                        }
                    }
                }
            };
            let Some(index) = row.checked_sub(1).filter(|index| *index < targets.len()) else {
                return Err(invalid_data(
                    "Result row does not exist in the reviewed plan",
                ));
            };
            let target = targets[index];
            let rom = target.rom;
            if (run.is_batch() && record.origin.is_none())
                || record.origin.is_some_and(|origin| origin != target.origin)
            {
                return Err(invalid_data(
                    "Result origin does not match the reviewed catalog row",
                ));
            }
            if record.set_index != target.global_set_index + 1
                || record.rom != rom.name
                || record.source != rom.source
            {
                return Err(invalid_data("Result row does not match the reviewed plan"));
            }
            if let Some(diagnostic) = &record.torrent_diagnostics
                && !matches!(&rom.source, Some(ProviderLocator::BitTorrent(source))
                    if diagnostic.info_hash == source.info_hash)
            {
                return Err(invalid_data(
                    "Torrent diagnostics do not match the reviewed source",
                ));
            }
            match newest_report[index] {
                Some(newer) if newer != report_index => {
                    if rows[index].outcome == RowOutcome::AlreadyVerified
                        && record.outcome != RowOutcome::AlreadyVerified
                        && pending_receipts.remove(&row)
                        && record.outcome == RowOutcome::Verified
                        && let Some(receipt) = record.torrent_member
                    {
                        record_receipt(row, receipt, false);
                    }
                    let newest = &mut rows[index];
                    if newest.outcome == RowOutcome::AlreadyVerified
                        && newest.bytes_downloaded.is_none()
                        && let Some(bytes) = record.bytes_downloaded
                    {
                        newest.bytes_downloaded = Some(bytes);
                        newest.total_bytes = record.total_bytes.or(newest.total_bytes);
                        awaiting_bytes -= 1;
                    }
                    return Ok(());
                }
                Some(_) => {}
                None => {
                    newest_report[index] = Some(report_index);
                    if rows[index].outcome == RowOutcome::Pending {
                        pending -= 1;
                    }
                }
            }
            if record.outcome == RowOutcome::AlreadyVerified && record.bytes_downloaded.is_none() {
                awaiting_bytes += 1;
            }
            if record.outcome != RowOutcome::AlreadyVerified
                && pending_receipts.remove(&row)
                && record.outcome == RowOutcome::Verified
                && let Some(receipt) = record.torrent_member
            {
                record_receipt(row, receipt, true);
            }
            rows[index] = WorkspaceRow {
                row,
                origin: run.is_batch().then_some(target.origin),
                outcome: record.outcome,
                bytes_downloaded: record.bytes_downloaded,
                total_bytes: record.total_bytes.or_else(|| source_size(rom)),
                failure_kind: record.failure_kind,
                detail: record.detail,
                torrent_diagnostics: record.torrent_diagnostics,
            };
            Ok(())
        })?;
        // The plan already supplies the status of ineligible rows. After the
        // newest attempts cover all downloadable rows, older reports add no work.
        if pending == 0 && awaiting_bytes == 0 && pending_receipts.is_empty() {
            break;
        }
    }
    // The folder must still have the same reviewed identity after the scan.
    verify_plan(&root, fingerprint)?;
    Ok(WorkspaceStatus { rows })
}

fn read_report(
    path: &Path,
    file: File,
    length: u64,
    mut apply: impl FnMut(RecordedRow) -> io::Result<()>,
) -> io::Result<()> {
    let mut reader = BufReader::new(file.take(length));
    let mut line = Vec::new();
    let mut line_number = 0;
    loop {
        line.clear();
        (&mut reader)
            .take(MAX_REPORT_LINE_BYTES + 1)
            .read_until(b'\n', &mut line)?;
        if line.is_empty() {
            break;
        }
        line_number += 1;
        if line.len() as u64 > MAX_REPORT_LINE_BYTES {
            return Err(invalid_data(format!(
                "Result record exceeds the size limit in workspace result {path:?}, line {line_number}"
            )));
        }
        // A process interruption can leave an incomplete frame at EOF.
        if line.last() != Some(&b'\n') {
            break;
        }
        serde_json::from_slice(&line)
            .map_err(|_| invalid_data("Malformed result record"))
            .and_then(&mut apply)
            .map_err(|error| {
                invalid_data(format!(
                    "{error} in workspace result {path:?}, line {line_number}"
                ))
            })?;
    }
    if reader.into_inner().limit() != 0 {
        return Err(invalid_data(format!(
            "Workspace result {path:?} changed while reading it"
        )));
    }
    Ok(())
}

pub(super) fn verify_plan(root: &DirectoryAnchor, fingerprint: &str) -> io::Result<()> {
    root.verify_current()?;
    if !verify_legacy_plan(root, fingerprint)? {
        let file = super::workspace_plan::open_snapshot(root)?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "Choose a Retro Fetcher workspace")
        })?;
        super::workspace_plan::verify_fingerprint(file, fingerprint)?;
        super::workspace_plan::require_unstarted_workspace(root)?;
    }
    root.verify_current()
}

pub(super) fn verify_legacy_plan(root: &DirectoryAnchor, fingerprint: &str) -> io::Result<bool> {
    let marker = root.path().join("reviewed-plan.sha256");
    let file = match open_regular(&marker) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let mut identity = Vec::new();
    file.take(65).read_to_end(&mut identity)?;
    if identity.len() != 64
        || !identity.iter().all(u8::is_ascii_hexdigit)
        || identity != fingerprint.as_bytes()
    {
        return Err(invalid_data(
            "This workspace belongs to a different reviewed plan",
        ));
    }
    Ok(true)
}

pub(super) fn reports(root: &DirectoryAnchor) -> io::Result<Vec<ReportFile>> {
    let mut reports = Vec::new();
    for (index, entry) in fs::read_dir(root.path())?.enumerate() {
        if index == MAX_PLAN_RECORDS {
            return Err(invalid_data(
                "The workspace has too many entries to inspect",
            ));
        }
        let entry = entry?;
        if !entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with("results-") && name.ends_with(".jsonl"))
        {
            continue;
        }
        if reports.len() == MAX_REPORTS {
            return Err(invalid_data(
                "The workspace has too many result files to inspect",
            ));
        }
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let path = entry.path();
        require_regular(&metadata, &path)?;
        reports.push(ReportFile {
            attempt: report_attempt(&path),
            modified: metadata.modified()?,
            created: metadata.created().ok(),
            path,
        });
    }
    // New reports have a workspace-local sequence. Use timestamps for legacy names.
    reports.sort_unstable();
    Ok(reports)
}

fn report_attempt(path: &Path) -> Option<u64> {
    let name = path
        .file_name()?
        .to_str()?
        .strip_prefix("results-")?
        .strip_suffix(".jsonl")?;
    let (sequence, _) = name.split_once('-')?;
    if sequence.len() != 20 || !sequence.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    sequence.parse().ok()
}

pub(super) fn next_report_prefix(root: &DirectoryAnchor) -> io::Result<String> {
    let mut largest = 0;
    for (index, entry) in fs::read_dir(root.path())?.enumerate() {
        if index == MAX_PLAN_RECORDS {
            return Err(invalid_data(
                "The workspace has too many entries to record another attempt",
            ));
        }
        if let Some(attempt) = report_attempt(&entry?.path()) {
            largest = largest.max(attempt);
        }
    }
    let next = largest
        .checked_add(1)
        .ok_or_else(|| invalid_data("The workspace attempt limit was reached"))?;
    Ok(format!("results-{next:020}-"))
}

pub(super) fn open_regular(path: &Path) -> io::Result<File> {
    let before = fs::symlink_metadata(path)?;
    require_regular(&before, path)?;
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let opened = file.metadata()?;
    require_regular(&opened, path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        let current = fs::symlink_metadata(path)?;
        require_regular(&current, path)?;
        let identity = |metadata: &fs::Metadata| (metadata.dev(), metadata.ino());
        if identity(&before) != identity(&opened) || identity(&current) != identity(&opened) {
            return Err(invalid_data(format!(
                "Workspace file {path:?} changed before it could be read"
            )));
        }
    }
    Ok(file)
}

fn legacy_index<'a>(targets: &[RunRow<'a>]) -> HashMap<(usize, &'a str), Option<usize>> {
    let mut legacy = HashMap::with_capacity(targets.len());
    for row in targets {
        legacy
            .entry((row.global_set_index + 1, row.rom.name.as_str()))
            .and_modify(|row| *row = None)
            .or_insert(Some(row.ordinal));
    }
    legacy
}

fn source_size(rom: &Rom) -> Option<u64> {
    rom.source.as_ref().and_then(ProviderLocator::file_size)
}

fn initial_row(row: usize, origin: Option<BatchRowId>, kind: PlanKind, rom: &Rom) -> WorkspaceRow {
    let (outcome, detail) = match kind.review_reason(rom) {
        _ if rom.skipped => (RowOutcome::Skipped, Some("Skipped by review")),
        Some(reason) => (RowOutcome::NeedsReview, Some(reason)),
        None if rom.source.is_none() => {
            (RowOutcome::Unresolved, Some("Choose a source for this ROM"))
        }
        None => (RowOutcome::Pending, None),
    };
    WorkspaceRow {
        row,
        origin,
        outcome,
        bytes_downloaded: None,
        total_bytes: source_size(rom),
        failure_kind: None,
        detail: detail.map(str::to_owned),
        torrent_diagnostics: None,
    }
}

fn invalid_data(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::{Duration, UNIX_EPOCH};

    const FINGERPRINT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const OTHER_PLAN: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    #[test]
    fn newest_complete_records_restore_the_reviewed_queue() -> io::Result<()> {
        let (workspace, plan) = fixture()?;
        let old = report(
            workspace.path(),
            "z-old",
            &[
                result(None, "first.gb", "verified"),
                result(None, "second.gb", "already_verified"),
            ],
            10,
        )?;
        let mut newer_result = result(Some(1), "first.gb", "failed");
        newer_result["bytes_downloaded"] = serde_json::json!(7);
        newer_result["total_bytes"] = serde_json::json!(10);
        newer_result["failure_kind"] = serde_json::json!("retryable");
        newer_result["detail"] = serde_json::json!("Network connection dropped");
        let new = report(workspace.path(), "a-new", &[newer_result], 20)?;
        let incomplete = result(Some(1), "first.gb", "verified");
        serde_json::to_writer(
            &mut fs::OpenOptions::new().append(true).open(&new)?,
            &incomplete,
        )?;

        let statuses = inspect(&plan, FINGERPRINT, workspace.path())?.rows;
        assert_eq!(statuses.len(), 6);
        assert_eq!(statuses[0].row, 1);
        assert_eq!(statuses[0].outcome, RowOutcome::Failed);
        assert_eq!(statuses[0].bytes_downloaded, Some(7));
        assert_eq!(statuses[0].total_bytes, Some(10));
        assert_eq!(statuses[0].failure_kind, Some(RecoveryFailure::Retryable));
        assert!(
            statuses.iter().all(|row| row.torrent_diagnostics.is_none()),
            "Older receipts must not invent unavailable diagnostic observations"
        );
        assert_eq!(
            statuses[0].detail.as_deref(),
            Some("Network connection dropped")
        );
        assert_eq!(statuses[1].outcome, RowOutcome::AlreadyVerified);
        assert_eq!(statuses[2].outcome, RowOutcome::Pending);
        assert_eq!(statuses[4].outcome, RowOutcome::Skipped);
        assert_eq!(statuses[5].outcome, RowOutcome::Unresolved);
        assert!(old.is_file() && new.is_file());
        assert!(!workspace.path().join("run.lock").exists());
        assert!(!workspace.path().join("downloads").exists());
        Ok(())
    }

    #[test]
    fn legacy_names_require_one_unique_row_in_the_set() -> io::Result<()> {
        let (workspace, plan) = fixture()?;
        report(
            workspace.path(),
            "legacy",
            &[
                result(None, "first.gb", "verified"),
                result(None, "duplicate.gb", "verified"),
            ],
            10,
        )?;
        let statuses = inspect(&plan, FINGERPRINT, workspace.path())?.rows;
        assert_eq!(statuses[0].outcome, RowOutcome::Verified);
        assert_eq!(statuses[2].outcome, RowOutcome::Pending);
        assert_eq!(statuses[3].outcome, RowOutcome::Pending);
        report(
            workspace.path(),
            "indexed",
            &[result(Some(4), "duplicate.gb", "verified")],
            20,
        )?;
        let statuses = inspect(&plan, FINGERPRINT, workspace.path())?.rows;
        assert_eq!(statuses[2].outcome, RowOutcome::Pending);
        assert_eq!(statuses[3].outcome, RowOutcome::Verified);
        Ok(())
    }

    #[test]
    fn rejects_cross_plan_or_wrong_row_evidence() -> io::Result<()> {
        let (workspace, plan) = fixture()?;
        let folder = workspace.path();
        for (field, value, expected) in [
            (
                "plan_sha256",
                serde_json::json!(OTHER_PLAN),
                "different reviewed plan",
            ),
            ("row_index", serde_json::json!(0), "does not exist"),
            ("set_index", serde_json::json!(2), "does not match"),
            ("rom", serde_json::json!("second.gb"), "does not match"),
            ("source", serde_json::Value::Null, "does not match"),
            (
                "plan_sha256",
                serde_json::Value::Null,
                "missing its reviewed plan identity",
            ),
        ] {
            let mut wrong = result(Some(1), "first.gb", "verified");
            wrong[field] = value;
            report(folder, "invalid", &[wrong], 10)?;
            let error = inspect(&plan, FINGERPRINT, folder).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert!(error.to_string().contains(expected), "{field}: {error}");
        }
        let error = inspect(&plan, OTHER_PLAN, folder).unwrap_err();
        assert!(error.to_string().contains("different reviewed plan"));
        fs::write(
            folder.join("reviewed-plan.sha256"),
            format!("{FINGERPRINT}\n"),
        )?;
        let error = inspect(&plan, FINGERPRINT, folder).unwrap_err();
        assert!(error.to_string().contains("different reviewed plan"));
        Ok(())
    }

    #[test]
    fn rejects_corrupt_complete_lines_and_excessive_history() -> io::Result<()> {
        let (workspace, plan) = fixture()?;
        let folder = workspace.path();
        let path = folder.join("results-invalid.jsonl");
        fs::write(&path, b"{\n")?;
        let error = inspect(&plan, FINGERPRINT, folder).unwrap_err();
        assert!(error.to_string().contains("Malformed result record"));
        File::create(path)?.set_len(MAX_REPORT_HISTORY_BYTES + 1)?;
        let error = inspect(&plan, FINGERPRINT, folder).unwrap_err();
        assert!(error.to_string().contains("too much result history"));
        Ok(())
    }

    #[test]
    fn full_recent_set_of_outcomes_avoids_reading_large_older_reports() -> io::Result<()> {
        let (workspace, plan) = fixture()?;
        let folder = workspace.path();
        let old = File::create(folder.join("results-older.jsonl"))?;
        old.set_len(MAX_REPORT_HISTORY_BYTES + 1)?;
        old.set_modified(UNIX_EPOCH + Duration::from_secs(10))?;
        report(
            folder,
            "recent",
            &[
                result(Some(1), "first.gb", "verified"),
                result(Some(2), "second.gb", "verified"),
                result(Some(3), "duplicate.gb", "verified"),
                result(Some(4), "duplicate.gb", "needs_review"),
            ],
            20,
        )?;
        let statuses = inspect(&plan, FINGERPRINT, folder)?.rows;
        assert_eq!(statuses[0].outcome, RowOutcome::Verified);
        assert_eq!(statuses[3].outcome, RowOutcome::NeedsReview);
        assert_eq!(statuses[4].outcome, RowOutcome::Skipped);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn refuses_links_to_workspace_reports_markers_and_roots() -> io::Result<()> {
        use std::os::unix::fs::symlink;

        let (workspace, plan) = fixture()?;
        let outside = tempfile::tempdir()?;
        let folder = workspace.path();
        let raw = outside.path().join("external");
        fs::write(&raw, FINGERPRINT)?;
        let linked = outside.path().join("linked");
        symlink(folder, &linked)?;
        for path in [&linked, &linked.join(".")] {
            assert!(inspect(&plan, FINGERPRINT, path).is_err());
        }
        let marker = folder.join("reviewed-plan.sha256");
        fs::remove_file(&marker)?;
        symlink(&raw, &marker)?;
        assert!(inspect(&plan, FINGERPRINT, folder).is_err());
        fs::remove_file(&marker)?;
        fs::write(&marker, FINGERPRINT)?;
        symlink(&raw, folder.join("results-linked.jsonl"))?;
        assert!(inspect(&plan, FINGERPRINT, folder).is_err());
        assert_eq!(fs::read_to_string(raw)?, FINGERPRINT);
        Ok(())
    }

    #[test]
    fn batch_receipts_bind_global_and_catalog_local_rows() -> io::Result<()> {
        use crate::run_plan::BatchPlan;

        let (workspace, first) = fixture()?;
        let path = workspace.path().join("queue.dat");
        fs::write(
            &path,
            fs::read_to_string(&path)?.replace("Fixture", "Second"),
        )?;
        let mut second = Plan::open_dat(&path)?;
        for (row, original) in second.sets_mut()[0]
            .roms
            .iter_mut()
            .zip(&first.sets()[0].roms)
        {
            row.source = original.source.clone();
            row.skipped = original.skipped;
        }
        let plans = [
            BatchPlan {
                plan: first,
                region: None,
            },
            BatchPlan {
                plan: second,
                region: None,
            },
        ];
        let run = RunView::new(BorrowedPlan::Batch(&plans))?;
        let first = run.row(1).unwrap();
        let second = run.row(7).unwrap();
        let mut record = result(Some(7), "first.gb", "verified");
        record["set_index"] = serde_json::json!(2);
        record["origin"] = serde_json::to_value(second.origin)?;
        report(workspace.path(), "batch", &[record.clone()], 10)?;
        let rows = inspect_view(&run, FINGERPRINT, workspace.path())?.rows;
        assert_eq!(rows[0].outcome, RowOutcome::Pending);
        assert_eq!(rows[0].origin, Some(first.origin));
        assert_eq!(rows[6].outcome, RowOutcome::Verified);
        assert_eq!(rows[6].origin, Some(second.origin));
        assert_eq!(rows[6].origin.unwrap().row, 0);
        let original = fs::read(workspace.path().join("reviewed-plan.sha256"))?;
        for (field, value) in [
            ("origin", serde_json::Value::Null),
            ("origin", serde_json::to_value(first.origin)?),
            (
                "origin",
                serde_json::json!({ "catalog": second.origin.catalog, "row": 1 }),
            ),
            ("row_index", serde_json::Value::Null),
            ("row_index", serde_json::json!(1)),
            ("set_index", serde_json::json!(1)),
            ("plan_sha256", serde_json::Value::Null),
            ("plan_sha256", serde_json::json!(OTHER_PLAN)),
            ("source", serde_json::Value::Null),
            ("rom", serde_json::json!("second.gb")),
        ] {
            let mut wrong = record.clone();
            wrong[field] = value;
            let path = report(workspace.path(), "batch", &[wrong], 10)?;
            let before = fs::read(&path)?;
            assert_eq!(
                inspect_view(&run, FINGERPRINT, workspace.path())
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidData,
                "{field}"
            );
            assert_eq!(fs::read(&path)?, before, "recovery is read-only");
            assert_eq!(
                fs::read(workspace.path().join("reviewed-plan.sha256"))?,
                original
            );
        }
        Ok(())
    }

    #[test]
    fn torrent_diagnostics_remain_bound_to_the_reviewed_source() -> io::Result<()> {
        let (workspace, mut plan) = fixture()?;
        let source = ProviderLocator::BitTorrent(crate::torrent::TorrentFile {
            info_hash: "a".repeat(40),
            index: 0,
            path: "first.gb".into(),
            size: 10,
        });
        plan.sets_mut()[0].roms[0].source = Some(source.clone());
        plan.upgrade();
        let mut record = result(Some(1), "first.gb", "failed");
        record["source"] = serde_json::to_value(source)?;
        record["torrent_diagnostics"] = serde_json::json!({
            "info_hash": "b".repeat(40),
            "phase": "waiting_for_pieces",
            "elapsed_ms": 123000,
            "no_progress_ms": 120000,
            "connected_peers": null,
            "seeders": null,
            "received_bytes": null,
            "verified_member_bytes": 4,
            "selected_member_bytes": 10,
            "selected_members": 1,
            "unfinished_members": 1
        });
        let path = report(workspace.path(), "bound", &[record.clone()], 1)?;
        assert!(
            inspect(&plan, FINGERPRINT, workspace.path()).is_err(),
            "Wrong diagnostic group must not be attributed to the reviewed source"
        );
        record["torrent_diagnostics"]["info_hash"] = serde_json::json!("a".repeat(40));
        fs::write(&path, format!("{}\n", serde_json::to_string(&record)?))?;
        let status = inspect(&plan, FINGERPRINT, workspace.path())?;
        let diagnostic = status.rows[0]
            .torrent_diagnostics
            .as_ref()
            .expect("matching observation");
        assert_eq!(diagnostic.verified_member_bytes, 4);
        assert_eq!(diagnostic.connected_peers, None);
        Ok(())
    }

    fn fixture() -> io::Result<(tempfile::TempDir, Plan)> {
        let directory = tempfile::tempdir()?;
        let dat = directory.path().join("queue.dat");
        let names = [
            "first.gb",
            "second.gb",
            "duplicate.gb",
            "duplicate.gb",
            "skip.gb",
            "unresolved.gb",
        ];
        let mut xml = String::from("<datafile><game name='Fixture'>");
        for name in names {
            xml +=
                &format!("<rom name='{name}' size='10' md5='00000000000000000000000000000000'/>");
        }
        xml += "</game></datafile>";
        fs::write(&dat, xml)?;
        let mut plan = Plan::open_dat(&dat)?;
        let roms = &mut plan.sets_mut()[0].roms;
        for rom in &mut roms[..4] {
            rom.source = Some(ProviderLocator::InternetArchive {
                item_id: "fixture".into(),
                file_path: "fixture.zip".into(),
                file_size: Some(10),
                file_md5: None,
            });
        }
        roms[4].skipped = true;
        fs::write(directory.path().join("reviewed-plan.sha256"), FINGERPRINT)?;
        Ok((directory, plan))
    }

    fn result(row: Option<usize>, rom: &str, outcome: &str) -> serde_json::Value {
        let mut record = serde_json::json!({
            "set_index": 1,
            "rom": rom,
            "source": {"internet_archive": {"item_id": "fixture", "file_path": "fixture.zip", "file_size": 10}},
            "outcome": outcome,
            "detail": null,
        });
        if let Some(row) = row {
            record["row_index"] = serde_json::json!(row);
            record["plan_sha256"] = serde_json::json!(FINGERPRINT);
        }
        record
    }

    fn report(
        folder: &Path,
        name: &str,
        records: &[serde_json::Value],
        seconds: u64,
    ) -> io::Result<PathBuf> {
        let path = folder.join(format!("results-{name}.jsonl"));
        let mut file = File::create(&path)?;
        for record in records {
            serde_json::to_writer(&mut file, record)?;
            writeln!(file)?;
        }
        file.set_modified(UNIX_EPOCH + Duration::from_secs(seconds))?;
        Ok(path)
    }
}
