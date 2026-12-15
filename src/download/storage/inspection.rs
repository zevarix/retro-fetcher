//! Snapshot-only inspection. No retry, file publication or queue updates.
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use super::{FileVersion, Identity, identity, identity_for, lock_workspace};
use crate::directory::DirectoryAnchor;
use crate::download::{RecoveryFailure, RowOutcome, WorkspaceStatus, recovery, workspace_plan};
use crate::plan::ProviderLocator;
use crate::run_plan::{BatchRowId, RunRow, RunView};
use crate::torrent::{self, TorrentFile};
use crate::verification::{
    check_stopped,
    prefix::{self, Budget, Lengths},
};

pub const MAX_INSPECTION_ROWS: usize = 64;

pub struct ArchiveInspection {
    pub row: usize,
    pub origin: BatchRowId,
    pub requested: String,
    pub expected: Option<u64>,
    pub result: Result<ArchiveMatch, String>,
}

/// A digest observation, never permission to write or reassign a target.
pub struct ArchiveMatch {
    pub target: BatchRowId,
    pub target_row: usize,
    pub target_name: String,
    pub target_outcome: RowOutcome,
    pub expanded: u64,
    pub length: u64,
    pub sha256: String,
    pub archive_sha256: String,
}

struct Retained<'a> {
    source: &'a TorrentFile,
    file: File,
    identity: Identity,
    version: FileVersion,
}

impl<'a> Retained<'a> {
    fn open(cache: &DirectoryAnchor, source: &'a TorrentFile) -> io::Result<Self> {
        let file = torrent::reopen_cache_member(cache, source)?;
        let version = FileVersion::read(&file)?;
        if version.bytes != source.size {
            return Err(io::Error::other("Incomplete retained download"));
        }
        Ok(Self {
            source,
            identity: identity(&file)?,
            version,
            file,
        })
    }

    fn check(&self, cache: &DirectoryAnchor) -> io::Result<()> {
        let current = torrent::reopen_cache_member(cache, self.source)?;
        if identity(&current)? != self.identity
            || FileVersion::read(&current)? != self.version
            || FileVersion::read(&self.file)? != self.version
        {
            return Err(io::Error::other("A retained file changed. Inspect again."));
        }
        Ok(())
    }
}

fn verify_snapshot(root: &DirectoryAnchor, fingerprint: &str) -> io::Result<()> {
    let snapshot = workspace_plan::open_snapshot(root)?
        .ok_or_else(|| io::Error::other("No saved batch plan"))?;
    workspace_plan::verify_fingerprint(snapshot, fingerprint)
}

fn source_for<'a>(row: RunRow<'a>, status: &WorkspaceStatus) -> io::Result<&'a TorrentFile> {
    let record = &status.rows[row.ordinal - 1];
    if record.outcome != RowOutcome::Failed
        || record.origin != Some(row.origin)
        || record.failure_kind != Some(RecoveryFailure::Verification)
        || row.rom.region_excluded
        || row.rom.review_reason().is_some()
    {
        return Err(io::Error::other(
            "Needs a recorded in-scope verification failure",
        ));
    }
    let Some(ProviderLocator::BitTorrent(source)) = &row.rom.source else {
        return Err(io::Error::other(
            "Only retained torrent ZIPs can be inspected",
        ));
    };
    if !source.path.to_ascii_lowercase().ends_with(".zip")
        || record.bytes_downloaded != Some(source.size)
        || record.total_bytes != Some(source.size)
    {
        return Err(io::Error::other("Missing complete ZIP transfer evidence"));
    }
    Ok(source)
}

fn eligible_target(
    found: prefix::Prefix<'_>,
    status: &WorkspaceStatus,
) -> io::Result<ArchiveMatch> {
    let row = found.target;
    let record = &status.rows[row.ordinal - 1];
    if record.origin != Some(row.origin)
        || row.rom.region_excluded
        || row.rom.review_reason().is_some()
        || !matches!(record.outcome, RowOutcome::Failed | RowOutcome::Unresolved)
        || (record.outcome == RowOutcome::Unresolved) != row.rom.source.is_none()
    {
        return Err(io::Error::other(
            "Match is outside the eligible failed or unresolved rows",
        ));
    }
    Ok(ArchiveMatch {
        target: row.origin,
        target_row: row.ordinal,
        target_name: row.rom.name.clone(),
        target_outcome: record.outcome,
        expanded: found.expanded,
        length: found.length,
        sha256: found.sha256,
        archive_sha256: found.archive_sha256,
    })
}

pub(crate) fn inspect(
    run: &RunView<'_>,
    folder: &Path,
    fingerprint: &str,
    selected: &[usize],
    stopped: &AtomicBool,
    mut progress: impl FnMut(usize),
) -> io::Result<Vec<ArchiveInspection>> {
    check_stopped(stopped)?;
    if !run.is_batch()
        || run.len() > 100_000
        || selected.is_empty()
        || selected.len() > MAX_INSPECTION_ROWS
        || selected.iter().copied().collect::<HashSet<_>>().len() != selected.len()
    {
        return Err(io::Error::other(
            "Choose distinct failed rows in a supported saved batch",
        ));
    }
    let root = DirectoryAnchor::open(folder)?;
    let lock = lock_workspace(&root)?;
    verify_snapshot(&root, fingerprint)?;
    let attempts = recovery::reports(&root)?;
    let status = recovery::inspect_view(run, fingerprint, folder)?;
    let cache = DirectoryAnchor::open(&root.path().join("downloads"))?;
    let mut catalogs = HashMap::new();
    let mut rows = Vec::with_capacity(run.len());
    for row in run.rows() {
        check_stopped(stopped)?;
        rows.push(row);
        if let Some(size) = row.rom.size.filter(|size| *size > 0) {
            catalogs
                .entry(row.origin.catalog)
                .or_insert_with(Lengths::new)
                .entry(size)
                .or_default()
                .push(row);
        }
    }
    let mut retained = Vec::new();
    let mut budget = Budget::default();
    let mut results = Vec::new();
    let mut claims = HashMap::new();
    for &ordinal in selected {
        check_stopped(stopped)?;
        let row = ordinal
            .checked_sub(1)
            .and_then(|i| rows.get(i))
            .copied()
            .ok_or_else(|| io::Error::other("Unknown batch row"))?;
        let result = (|| {
            let source = source_for(row, &status)?;
            let archive = Retained::open(&cache, source)?;
            let lengths = catalogs
                .get(&row.origin.catalog)
                .ok_or_else(|| io::Error::other("No catalog lengths"))?;
            let found = prefix::inspect(
                archive.file.try_clone()?,
                row.rom,
                lengths,
                &mut budget,
                stopped,
            )?;
            archive.check(&cache)?;
            retained.push(archive);
            let matched = eligible_target(found, &status)?;
            *claims.entry(matched.target).or_insert(0usize) += 1;
            Ok::<_, io::Error>(matched)
        })();
        check_stopped(stopped)?;
        results.push(ArchiveInspection {
            row: ordinal,
            origin: row.origin,
            requested: row.rom.name.clone(),
            expected: row.rom.size,
            result: result.map_err(|error| error.to_string()),
        });
        progress(results.len());
    }
    for row in &mut results {
        if let Ok(found) = &row.result
            && claims[&found.target] > 1
        {
            row.result = Err("More than one inspected archive matches this target".into());
        }
    }
    for archive in retained {
        check_stopped(stopped)?;
        archive.check(&cache)?;
    }
    verify_snapshot(&root, fingerprint)?;
    if identity(&lock)? != identity_for(&root.path().join("run.lock"))?
        || attempts != recovery::reports(&root)?
        || status != recovery::inspect_view(run, fingerprint, folder)?
    {
        return Err(io::Error::other("The saved run changed. Reopen Activity."));
    }
    cache.verify_current()?;
    root.verify_current()?;
    check_stopped(stopped)?;
    Ok(results)
}

/// Compare a preserved real run with privately established counts. This test
/// never constructs catalog entries, archives or transfer history.
#[cfg(test)]
#[test]
#[ignore = "requires FETCHER_INSPECTION_FOLDER and FETCHER_INSPECTION_COUNTS from an independent review"]
fn replay_failed_archives() -> Result<(), Box<dyn std::error::Error>> {
    use crate::application::BatchRun;
    use std::sync::atomic::Ordering;

    let folder = std::path::PathBuf::from(std::env::var("FETCHER_INSPECTION_FOLDER")?);
    let expected = std::env::var("FETCHER_INSPECTION_COUNTS")?;
    let (run, _) = BatchRun::open_workspace(&folder)?;
    let view = run.view()?;
    let workspace = super::DesktopDestination::open(&folder)?;
    let before = recovery::inspect_view(&view, run.reviewed_fingerprint()?, &workspace.workspace)?;
    let rows: Vec<_> = before
        .rows
        .iter()
        .filter(|r| {
            r.outcome == RowOutcome::Failed && r.failure_kind == Some(RecoveryFailure::Verification)
        })
        .map(|r| r.row)
        .collect();
    let first = *rows.first().ok_or("No failed archives")?;
    let stop = AtomicBool::new(false);
    let duplicate = [first, first];
    assert!(
        run.inspect_archives(&folder, &duplicate, &stop, |_| {})
            .is_err()
    );
    let verified = before
        .rows
        .iter()
        .find(|r| r.outcome == RowOutcome::Verified)
        .ok_or("No verified row")?;
    assert!(
        run.inspect_archives(&folder, &[verified.row], &stop, |_| {})?[0]
            .result
            .is_err()
    );
    let interrupted = run.inspect_archives(&folder, &rows, &stop, |_| {
        stop.store(true, Ordering::Relaxed)
    });
    assert_eq!(
        interrupted.err().ok_or("Stop was ignored")?.kind(),
        io::ErrorKind::Interrupted
    );
    stop.store(false, Ordering::Relaxed);
    let mut completed = 0;
    let results = run.inspect_archives(&folder, &rows, &stop, |count| completed = count)?;
    assert_eq!(completed, rows.len());
    let mut targets = HashSet::new();
    let (mut same, mut other, mut unresolved, mut bytes) = (0, 0, 0, 0);
    for item in results {
        let found = item.result?;
        assert!(targets.insert(found.target));
        assert_eq!(item.origin.catalog, found.target.catalog);
        assert!(found.length < found.expanded);
        let target = view.row(found.target_row).ok_or("Missing target")?;
        assert_eq!(target.rom.size, Some(found.length));
        assert_eq!(target.rom.hashes.sha256.as_ref(), Some(&found.sha256));
        if found.target == item.origin {
            same += 1;
        } else if found.target_outcome == RowOutcome::Unresolved {
            unresolved += 1;
        } else {
            other += 1;
        }
        bytes += found.length;
    }
    assert_eq!(format!("{same},{other},{unresolved},{bytes}"), expected);
    assert_eq!(
        before,
        recovery::inspect_view(&view, run.reviewed_fingerprint()?, &workspace.workspace)?
    );
    Ok(())
}
