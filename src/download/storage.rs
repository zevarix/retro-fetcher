//! Measured workspace storage and an exact, reviewed cache cleanup.
//!
//! Inventory and review are read-only. Apply owns the existing run lock and
//! rechecks identities, ownership, retained outputs and sharing references.
//! Unknown files and all user-visible/Handoff/approval/history data are retained.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use sha2::{Digest, Sha256};

use super::{DesktopDestination, DownloadRun, Outcome, recovery, workspace_plan};
use crate::directory::{DirectoryAnchor, is_link};
use crate::plan::{PlanKind, ProviderLocator, Rom};
use crate::run_plan::RunView;
use crate::{torrent, transfer, verification};

const MAX_STORAGE_FILES: usize = 1_000_000;
const MAX_STORAGE_DEPTH: usize = 64;
// Keep a cleanup candidate's complete retained proof below desktop descriptor
// limits. Shared parent anchors count once, regardless of collection size.
const MAX_RETAINED_FILES: usize = 64;
const MAX_RETAINED_DIRECTORIES: usize = 32;

pub(crate) mod copies;
mod copy_receipt;
mod inspection;
pub use copies::{
    ArchiveCopyChoice, ArchiveCopyEntry, ArchiveCopyIssue, ArchiveCopyReport, ArchiveCopyReview,
    CopyConsent,
};
pub(crate) use inspection::inspect as inspect_archives;
pub use inspection::{ArchiveInspection, ArchiveMatch};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StorageCategory {
    FinalOutput,
    CompletedTransfers,
    IncompleteTransfers,
    VerifiedHandoff,
    SharingRequired,
    Metadata,
    Other,
}
impl StorageCategory {
    pub fn label(self) -> &'static str {
        match self {
            Self::FinalOutput => "Download output",
            Self::CompletedTransfers => "Completed transfer cache",
            Self::IncompleteTransfers => "Incomplete transfers",
            Self::VerifiedHandoff => "Handoff working files",
            Self::SharingRequired => "Required for sharing",
            Self::Metadata => "Plans and recovery records",
            Self::Other => "Other retained files",
        }
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StorageUsage {
    pub category: StorageCategory,
    pub files: usize,
    pub bytes: u64,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkspaceStorage {
    pub folder: PathBuf,
    pub workspace: PathBuf,
    pub usage: Vec<StorageUsage>,
    pub retained: Vec<String>,
    pub repair_required: Vec<String>,
    pub active: bool,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CacheCleanupEntry {
    /// Relative to the explicitly displayed download folder, never a remote locator.
    pub relative_path: PathBuf,
    pub bytes: u64,
    pub incomplete: bool,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StoragePhase {
    Reusing,
    Inspecting,
    Reviewing,
    Revalidating,
    Removing,
}
impl StoragePhase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Reusing => "Checking completed download",
            Self::Inspecting => "Measuring storage",
            Self::Reviewing => "Checking cleanup candidates",
            Self::Revalidating => "Rechecking cleanup review",
            Self::Removing => "Removing reviewed cache",
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StorageProgress {
    pub phase: StoragePhase,
    pub completed_files: usize,
    pub total_files: Option<usize>,
    pub bytes_read: u64,
    pub total_bytes: Option<u64>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CacheCleanupDisposition {
    Removed,
    Retained,
    Failed,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CacheCleanupItemResult {
    pub relative_path: PathBuf,
    pub bytes: u64,
    pub disposition: CacheCleanupDisposition,
    pub detail: Option<String>,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CacheCleanupResult {
    pub items: Vec<CacheCleanupItemResult>,
    pub stopped: bool,
}

/// Native facts, rather than held files for every row, keep a large review
/// within desktop file-descriptor limits. Apply opens one candidate at a time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Identity {
    volume: u64,
    file: u64,
    links: u64,
}

/// A directory's link count can change when its entries change (including
/// regular files on APFS). Only the native object identifies the parent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct DirectoryIdentity {
    volume: u64,
    file: u64,
}

#[derive(Clone)]
struct Candidate {
    path: PathBuf,
    incomplete: bool,
    source: ProviderLocator,
    verified: Vec<(PathBuf, Rom)>,
}
struct FileReview {
    candidate: Candidate,
    identity: Identity,
    version: FileVersion,
    digest: [u8; 32],
    parents: Vec<(PathBuf, DirectoryIdentity)>,
}

struct Qualification {
    digest: Option<[u8; 32]>,
    retained: Vec<RetainedFile>,
}

struct CandidateGuard {
    reader: Option<torrent::CacheReadGuard>,
    qualification: Qualification,
}

impl CandidateGuard {
    fn verify(&self) -> io::Result<()> {
        if let Some(reader) = &self.reader {
            reader.verify()?;
        }
        verify_retained(&self.qualification.retained)
    }
}

struct RetainedFile {
    path: PathBuf,
    file: File,
    identity: Identity,
    version: FileVersion,
    parents: Vec<Arc<DirectoryAnchor>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct FileVersion {
    bytes: u64,
    modified: std::time::SystemTime,
    // Birth time distinguishes inode reuse where supported. On Unix, ctime
    // provides an additional change signal even when birth time is absent.
    created: Option<std::time::SystemTime>,
    #[cfg(unix)]
    changed: (i64, i64),
}
pub struct CacheCleanupReview {
    folder: PathBuf,
    workspace: DirectoryAnchor,
    cache: Option<DirectoryAnchor>,
    fingerprint: String,
    sharing_root: Option<PathBuf>,
    sharing: Option<BTreeSet<String>>,
    entries: Vec<CacheCleanupEntry>,
    retained: Vec<String>,
    files: Vec<FileReview>,
    readers: Option<torrent::TorrentCacheLease>,
}
impl CacheCleanupReview {
    pub fn folder(&self) -> &Path {
        &self.folder
    }
    pub fn entries(&self) -> &[CacheCleanupEntry] {
        &self.entries
    }
    pub fn retained(&self) -> &[String] {
        &self.retained
    }
    pub fn bytes(&self) -> u64 {
        self.entries.iter().map(|entry| entry.bytes).sum()
    }
}
struct Inspection {
    storage: WorkspaceStorage,
    fingerprint: String,
    candidates: Vec<Candidate>,
    sharing: Option<BTreeSet<String>>,
}
#[derive(Clone, Copy)]
struct StorageTarget<'a> {
    folder: &'a Path,
    selected: Option<&'a DownloadRun>,
}
struct SourceState {
    source: ProviderLocator,
    complete: bool,
    verified: Vec<(PathBuf, Rom)>,
}
struct Progress<'a, F> {
    stopped: &'a AtomicBool,
    observe: F,
    value: StorageProgress,
}
impl<F: FnMut(StorageProgress)> Progress<'_, F> {
    fn check(&self) -> io::Result<()> {
        verification::check_stopped(self.stopped)
    }
    fn report(&mut self) {
        (self.observe)(self.value);
    }
    fn read(&mut self, count: usize) -> io::Result<()> {
        self.value.bytes_read = self
            .value
            .bytes_read
            .checked_add(count as u64)
            .ok_or_else(|| io::Error::other("Storage byte count exceeds its limit"))?;
        self.report();
        self.check()
    }

    fn verify_file(&mut self, path: &Path, rom: &Rom) -> io::Result<()> {
        let stopped = self.stopped;
        let mut sink = ProgressSink {
            progress: self,
            write_error: None,
        };
        let result = verification::write_verified(path, rom, &mut sink, stopped);
        sink.write_error.map_or(result, Err)
    }
}

pub fn inspect_workspace_storage(
    folder: &Path,
    sharing_root: Option<&Path>,
    stopped: &AtomicBool,
    progress: impl FnMut(StorageProgress),
) -> io::Result<WorkspaceStorage> {
    Ok(inspect(
        StorageTarget {
            folder,
            selected: None,
        },
        sharing_root,
        false,
        stopped,
        progress,
    )?
    .storage)
}

/// Inspect one explicitly selected run in a shared destination. Revalidate its
/// opaque selection key and exact snapshot hash before reading run state;
/// caller-supplied labels and workspace paths do not establish ownership.
pub fn inspect_download_run_storage(
    destination: &Path,
    selected: &DownloadRun,
    sharing_root: Option<&Path>,
    stopped: &AtomicBool,
    progress: impl FnMut(StorageProgress),
) -> io::Result<WorkspaceStorage> {
    Ok(inspect(
        StorageTarget {
            folder: destination,
            selected: Some(selected),
        },
        sharing_root,
        false,
        stopped,
        progress,
    )?
    .storage)
}

pub fn review_workspace_cache_cleanup(
    folder: &Path,
    sharing_root: Option<&Path>,
    discard_incomplete: bool,
    stopped: &AtomicBool,
    progress: impl FnMut(StorageProgress),
) -> io::Result<CacheCleanupReview> {
    review_workspace_cache_cleanup_with_readers(
        folder,
        sharing_root,
        None,
        discard_incomplete,
        stopped,
        progress,
    )
}

pub fn review_workspace_cache_cleanup_with_readers(
    folder: &Path,
    sharing_root: Option<&Path>,
    readers: Option<torrent::TorrentCacheLease>,
    discard_incomplete: bool,
    stopped: &AtomicBool,
    progress: impl FnMut(StorageProgress),
) -> io::Result<CacheCleanupReview> {
    review_target(
        StorageTarget {
            folder,
            selected: None,
        },
        sharing_root,
        readers,
        discard_incomplete,
        stopped,
        progress,
    )
}

/// Review cache belonging only to the selected run. The resulting review keeps
/// its exact native workspace and snapshot binding through Apply.
pub fn review_download_run_cache_cleanup_with_readers(
    destination: &Path,
    selected: &DownloadRun,
    sharing_root: Option<&Path>,
    readers: Option<torrent::TorrentCacheLease>,
    discard_incomplete: bool,
    stopped: &AtomicBool,
    progress: impl FnMut(StorageProgress),
) -> io::Result<CacheCleanupReview> {
    review_target(
        StorageTarget {
            folder: destination,
            selected: Some(selected),
        },
        sharing_root,
        readers,
        discard_incomplete,
        stopped,
        progress,
    )
}

fn review_target(
    target: StorageTarget<'_>,
    sharing_root: Option<&Path>,
    readers: Option<torrent::TorrentCacheLease>,
    discard_incomplete: bool,
    stopped: &AtomicBool,
    progress: impl FnMut(StorageProgress),
) -> io::Result<CacheCleanupReview> {
    let mut progress = Progress {
        stopped,
        observe: progress,
        value: StorageProgress {
            phase: StoragePhase::Reviewing,
            completed_files: 0,
            total_files: None,
            bytes_read: 0,
            total_bytes: None,
        },
    };
    let inspection = inspect(
        target,
        sharing_root,
        discard_incomplete,
        stopped,
        &mut progress.observe,
    )?;
    let folder = &inspection.storage.folder;
    if inspection.storage.active {
        return Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "This workspace is in use. Finish or stop its download before reviewing cleanup",
        ));
    }
    let workspace = DirectoryAnchor::open(&inspection.storage.workspace)?;
    let cache = match DirectoryAnchor::open(&workspace.path().join("downloads")) {
        Ok(cache) => Some(cache),
        Err(error)
            if error.kind() == io::ErrorKind::NotFound && inspection.candidates.is_empty() =>
        {
            None
        }
        Err(error) => return Err(error),
    };
    let mut entries = Vec::new();
    let mut files = Vec::new();
    let mut retained = inspection.storage.retained;
    let (readers, reader_error) = match (readers, sharing_root) {
        (Some(readers), Some(root)) => {
            readers.verify_root(root)?;
            (Some(readers), None)
        }
        (None, Some(root)) => match torrent::TorrentCacheLease::inspect_exclusive(root) {
            Ok(readers) => (readers, None),
            Err(error) => (None, Some(error.to_string())),
        },
        (_, None) => (
            None,
            Some("Sharing reader ownership was not supplied; torrent cache is retained".into()),
        ),
    };
    progress.value.total_files = Some(inspection.candidates.len());
    progress.report();
    for candidate in inspection.candidates {
        progress.check()?;
        let _reader_guard = if let ProviderLocator::BitTorrent(source) = &candidate.source {
            let guard = if let Some(error) = &reader_error {
                Err(io::Error::other(error.clone()))
            } else {
                readers
                    .as_ref()
                    .map(|readers| readers.guard(&source.info_hash))
                    .transpose()
            };
            match guard {
                Ok(guard) => guard,
                Err(error) => {
                    retained.push(format!(
                        "{}: {error}",
                        display_relative(folder, &candidate.path)
                    ));
                    progress.value.completed_files += 1;
                    progress.report();
                    continue;
                }
            }
        } else {
            None
        };
        let qualification = match qualify_candidate(&workspace, &candidate, true, &mut progress) {
            Ok(qualification) => qualification,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => return Err(error),
            Err(error) => {
                retained.push(format!(
                    "{}: {}",
                    display_relative(folder, &candidate.path),
                    error
                ));
                progress.value.completed_files += 1;
                progress.report();
                continue;
            }
        };
        let mut file = open_owned(&candidate.path)?;
        let identity = identity(&file)?;
        let version = FileVersion::read(&file)?;
        let bytes = version.bytes;
        let cache = cache
            .as_ref()
            .ok_or_else(|| io::Error::other("The transfer cache is missing"))?;
        let parents = parent_facts(cache.path(), &candidate.path)?;
        let digest = match qualification.digest {
            Some(digest) => digest,
            None => digest(&mut file, &mut progress)?,
        };
        verify_retained(&qualification.retained)?;
        workspace.verify_current()?;
        cache.verify_current()?;
        if identity != identity_for(&candidate.path)?
            || FileVersion::read(&open_owned(&candidate.path)?)? != version
        {
            return Err(io::Error::other(
                "A cleanup candidate changed during review",
            ));
        }
        entries.push(CacheCleanupEntry {
            relative_path: candidate
                .path
                .strip_prefix(folder)
                .map_err(|_| io::Error::other("Cleanup candidate is outside the selected folder"))?
                .to_owned(),
            bytes,
            incomplete: candidate.incomplete,
        });
        files.push(FileReview {
            candidate,
            identity,
            version,
            digest,
            parents,
        });
        progress.value.completed_files += 1;
        progress.report();
    }
    recovery::verify_plan(&workspace, &inspection.fingerprint)?;
    Ok(CacheCleanupReview {
        folder: folder.to_owned(),
        workspace,
        cache,
        fingerprint: inspection.fingerprint,
        sharing_root: sharing_root.map(Path::to_owned),
        sharing: inspection.sharing,
        entries,
        retained,
        files,
        readers,
    })
}

pub fn apply_workspace_cache_cleanup(
    mut review: CacheCleanupReview,
    stopped: &AtomicBool,
    progress: impl FnMut(StorageProgress),
) -> io::Result<CacheCleanupResult> {
    let mut progress = Progress {
        stopped,
        observe: progress,
        value: StorageProgress {
            phase: StoragePhase::Revalidating,
            completed_files: 0,
            total_files: Some(review.files.len()),
            bytes_read: 0,
            total_bytes: None,
        },
    };
    progress.check()?;
    review.workspace.verify_current()?;
    if let Some(cache) = &review.cache {
        cache.verify_current()?;
    }
    if review.files.is_empty() {
        recovery::verify_plan(&review.workspace, &review.fingerprint)?;
        return Ok(CacheCleanupResult {
            items: Vec::new(),
            stopped: false,
        });
    }
    let _lock = lock_workspace(&review.workspace)?;
    recovery::verify_plan(&review.workspace, &review.fingerprint)?;
    if sharing_references(review.sharing_root.as_deref())? != review.sharing {
        return Err(io::Error::other(
            "Sharing references changed. Review cache cleanup again",
        ));
    }
    if review.readers.is_none()
        && review
            .files
            .iter()
            .any(|file| matches!(file.candidate.source, ProviderLocator::BitTorrent(_)))
    {
        let root = review.sharing_root.as_deref().ok_or_else(|| {
            io::Error::other("Sharing reader ownership is unknown; cache retained")
        })?;
        review.readers = Some(torrent::TorrentCacheLease::exclusive(root)?);
    }
    // Reject a stale review before any removal. Recheck again at each effect.
    for file in &review.files {
        let _reader_guard = revalidate(&review, file, true, &mut progress)?;
        progress.value.completed_files += 1;
        progress.report();
    }
    progress.value.phase = StoragePhase::Removing;
    progress.value.completed_files = 0;
    progress.value.bytes_read = 0;
    let mut result = CacheCleanupResult {
        items: Vec::new(),
        stopped: false,
    };
    for (index, file) in review.files.iter().enumerate() {
        if stopped.load(Ordering::Relaxed) {
            result.stopped = true;
            for entry in &review.entries[index..] {
                result.items.push(item_result(
                    entry,
                    CacheCleanupDisposition::Retained,
                    Some("Cleanup stopped before this file".into()),
                ));
            }
            break;
        }
        let entry = &review.entries[index];
        let removal = revalidate(&review, file, false, &mut progress).and_then(|guard| {
            review.workspace.verify_current()?;
            if let Some(cache) = &review.cache {
                cache.verify_current()?;
            }
            progress.check()?;
            guard.verify()?;
            remove_owned(
                &file.candidate.path,
                file.identity,
                &file.version,
                file.digest,
                &guard.qualification.retained,
                &mut progress,
            )
        });
        let item = match removal {
            Ok(()) => item_result(entry, CacheCleanupDisposition::Removed, None),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                result.stopped = true;
                item_result(
                    entry,
                    CacheCleanupDisposition::Retained,
                    Some("Cleanup stopped".into()),
                )
            }
            Err(error) => item_result(
                entry,
                CacheCleanupDisposition::Failed,
                Some(error.to_string()),
            ),
        };
        result.items.push(item);
        progress.value.completed_files += 1;
        progress.report();
    }
    Ok(result)
}

/// The runner owns the workspace lock and calls this only after every transfer
/// writer and prepared reader has been closed. Seed reads use the qualified
/// published original, so the exact duplicate can now be retired.
pub(super) fn retire_completed_cache(
    run: &RunView<'_>,
    fingerprint: &str,
    workspace: &super::Workspace,
    readers: Option<&torrent::TorrentCacheLease>,
    stopped: &AtomicBool,
    observe: impl FnMut(StorageProgress),
) -> io::Result<CacheCleanupResult> {
    let status = recovery::inspect_view(run, fingerprint, workspace.root.path())?;
    let states = source_states(run, &status, workspace.root.path())?;
    let mut candidates = Vec::new();
    for state in states.into_values().filter(|state| state.complete) {
        let paths = match &state.source {
            ProviderLocator::BitTorrent(source) => {
                let path = workspace
                    .cache
                    .path()
                    .join(format!("torrent-{}-{}", source.info_hash, source.index))
                    .join("member.partial");
                if path.try_exists()? {
                    vec![path]
                } else {
                    Vec::new()
                }
            }
            _ => transfer::owned_cache_entries(&state.source, workspace.cache.path())?
                .into_iter()
                .filter_map(|(path, incomplete)| (!incomplete).then_some(path))
                .collect(),
        };
        for path in paths {
            candidates.push(Candidate {
                path,
                incomplete: false,
                source: state.source.clone(),
                verified: state.verified.clone(),
            });
        }
    }
    let mut progress = Progress {
        stopped,
        observe,
        value: StorageProgress {
            phase: StoragePhase::Removing,
            completed_files: 0,
            total_files: Some(candidates.len()),
            bytes_read: 0,
            total_bytes: None,
        },
    };
    let mut result = CacheCleanupResult {
        items: Vec::new(),
        stopped: false,
    };
    if candidates.is_empty() {
        return Ok(result);
    }
    progress.report();
    for candidate in candidates {
        if stopped.load(Ordering::Relaxed) {
            result.stopped = true;
            break;
        }
        let bytes = fs::symlink_metadata(&candidate.path)?.len();
        let entry = CacheCleanupEntry {
            relative_path: candidate
                .path
                .strip_prefix(&workspace.filesystem_root)
                .map_err(io::Error::other)?
                .to_owned(),
            bytes,
            incomplete: false,
        };
        let outcome = (|| {
            let reader_guard = if let ProviderLocator::BitTorrent(source) = &candidate.source {
                Some(
                    readers
                        .ok_or_else(|| {
                            io::Error::other("Sharing reader ownership is unknown; cache retained")
                        })?
                        .guard(&source.info_hash)?,
                )
            } else {
                None
            };
            let expected = identity_for(&candidate.path)?;
            let verify_raw = !matches!(candidate.source, ProviderLocator::BitTorrent(_));
            let qualification =
                qualify_candidate(&workspace.root, &candidate, verify_raw, &mut progress)?;
            let expected_digest = qualification.digest.ok_or_else(|| {
                io::Error::other("The completed cache has no retained byte proof")
            })?;
            workspace.verify_root()?;
            workspace.cache.verify_current()?;
            recovery::verify_plan(&workspace.root, fingerprint)?;
            progress.check()?;
            if let Some(guard) = &reader_guard {
                guard.verify()?;
            }
            remove_owned(
                &candidate.path,
                expected,
                &FileVersion::read(&open_owned(&candidate.path)?)?,
                expected_digest,
                &qualification.retained,
                &mut progress,
            )
        })();
        result.items.push(match outcome {
            Ok(()) => item_result(&entry, CacheCleanupDisposition::Removed, None),
            Err(error) => item_result(
                &entry,
                CacheCleanupDisposition::Retained,
                Some(error.to_string()),
            ),
        });
        progress.value.completed_files += 1;
        progress.report();
    }
    Ok(result)
}

fn item_result(
    entry: &CacheCleanupEntry,
    disposition: CacheCleanupDisposition,
    detail: Option<String>,
) -> CacheCleanupItemResult {
    CacheCleanupItemResult {
        relative_path: entry.relative_path.clone(),
        bytes: entry.bytes,
        disposition,
        detail,
    }
}

fn revalidate<F: FnMut(StorageProgress)>(
    review: &CacheCleanupReview,
    file: &FileReview,
    verify_raw: bool,
    progress: &mut Progress<'_, F>,
) -> io::Result<CandidateGuard> {
    progress.check()?;
    review.workspace.verify_current()?;
    if let Some(cache) = &review.cache {
        cache.verify_current()?;
    }
    recovery::verify_plan(&review.workspace, &review.fingerprint)?;
    let reader_guard = if let ProviderLocator::BitTorrent(source) = &file.candidate.source {
        Some(
            review
                .readers
                .as_ref()
                .ok_or_else(|| {
                    io::Error::other("Sharing reader ownership is unknown; cache retained")
                })?
                .guard(&source.info_hash)?,
        )
    } else {
        None
    };
    if file.candidate.incomplete
        && matches!(file.candidate.source, ProviderLocator::BitTorrent(_))
        && sharing_references(review.sharing_root.as_deref())? != review.sharing
    {
        return Err(io::Error::other(
            "Sharing references changed. Review cache cleanup again",
        ));
    }
    for (path, expected) in &file.parents {
        if directory_identity(path)? != *expected {
            return Err(io::Error::other(
                "A cleanup parent changed. Review cleanup again",
            ));
        }
    }
    let mut current = open_owned(&file.candidate.path)?;
    if identity(&current)? != file.identity || FileVersion::read(&current)? != file.version {
        return Err(io::Error::other(
            "A cleanup candidate changed. Review cleanup again",
        ));
    }
    let qualification =
        qualify_candidate(&review.workspace, &file.candidate, verify_raw, progress)?;
    let actual = match qualification.digest {
        Some(digest) => digest,
        None if verify_raw => digest(&mut current, progress)?,
        None => file.digest,
    };
    if actual != file.digest
        || identity_for(&file.candidate.path)? != file.identity
        || FileVersion::read(&current)? != file.version
        || FileVersion::read(&open_owned(&file.candidate.path)?)? != file.version
    {
        return Err(io::Error::other(
            "A cleanup candidate changed. Review cleanup again",
        ));
    }
    let guard = CandidateGuard {
        reader: reader_guard,
        qualification,
    };
    guard.verify()?;
    Ok(guard)
}

fn inspect(
    target: StorageTarget<'_>,
    sharing_root: Option<&Path>,
    discard_incomplete: bool,
    stopped: &AtomicBool,
    mut observe: impl FnMut(StorageProgress),
) -> io::Result<Inspection> {
    verification::check_stopped(stopped)?;
    observe(StorageProgress {
        phase: StoragePhase::Inspecting,
        completed_files: 0,
        total_files: None,
        bytes_read: 0,
        total_bytes: None,
    });
    let folder: PathBuf = target.folder.components().collect();
    let layout = match target.selected {
        Some(selected) => DesktopDestination::open_selected(&folder, selected, stopped)?,
        None => DesktopDestination::open(&folder)?,
    };
    let root = DirectoryAnchor::open(&folder)?;
    let workspace = DirectoryAnchor::open(&layout.workspace)?;
    let saved = workspace_plan::open_workspace_run(workspace.path())?;
    if let Some(selected) = target.selected
        && saved.fingerprint != selected.plan_sha256
    {
        return Err(io::Error::other(
            "The selected saved run changed during inspection. Select and inspect the run again before reviewing cleanup.",
        ));
    }
    let view = RunView::new(saved.plan.as_borrowed())?;
    let status = recovery::inspect_view(&view, &saved.fingerprint, workspace.path())?;
    let cache_path = workspace.path().join("downloads");
    let sharing = sharing_references(sharing_root)?;
    let active = match lock_workspace(&workspace) {
        Ok(lock) => {
            drop(lock);
            false
        }
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    let mut storage = WorkspaceStorage {
        folder: folder.clone(),
        workspace: layout.workspace.clone(),
        usage: Vec::new(),
        retained: Vec::new(),
        repair_required: Vec::new(),
        active,
    };
    if sharing.is_none() {
        storage.retained.push(
            "Sharing state was not supplied; possibly referenced partial torrent data is retained"
                .into(),
        );
    }
    let states = source_states(&view, &status, workspace.path())?;
    let mut known = HashMap::new();
    let mut candidates = Vec::new();
    for state in states.values() {
        verification::check_stopped(stopped)?;
        for (path, rom) in &state.verified {
            known.insert(path.clone(), StorageCategory::VerifiedHandoff);
            if let Some(output) = &layout.output
                && !matches!(state.source, ProviderLocator::BitTorrent(_))
                && let Some(relative) = super::portable_relative_path(&rom.name)
            {
                known.insert(output.join(relative), StorageCategory::FinalOutput);
            }
        }
        match &state.source {
            ProviderLocator::BitTorrent(source) => {
                let key = format!("torrent-{}-{}", source.info_hash, source.index);
                let member = cache_path.join(&key).join("member.partial");
                let boundary = cache_path.join(&key).join("boundary.partial");
                let marker = cache_path.join(format!("{key}.json"));
                let published =
                    super::open_published_torrent(workspace.path(), source, false, stopped);
                let has_published = matches!(&published, Ok(Some(_)));
                if has_published && let Some(output) = &layout.output {
                    known.insert(output.join(&source.path), StorageCategory::FinalOutput);
                }
                if !marker.try_exists()? {
                    if state.complete && !has_published {
                        storage.repair_required.push(format!("{}: original download and owned cache are missing; review and retry the download", source.path));
                    }
                    continue;
                }
                let owner = torrent::owned_cache_member(&cache_path, source);
                if let Err(error) = owner {
                    storage.retained.push(format!(
                        "{}: {}",
                        display_relative(&folder, &member),
                        error
                    ));
                    continue;
                }
                known.insert(marker, StorageCategory::Metadata);
                let referenced = sharing
                    .as_ref()
                    .is_none_or(|hashes| hashes.contains(&source.info_hash));
                let category = if referenced && !has_published {
                    StorageCategory::SharingRequired
                } else if state.complete {
                    StorageCategory::CompletedTransfers
                } else {
                    StorageCategory::IncompleteTransfers
                };
                known.insert(member.clone(), category);
                known.insert(
                    boundary.clone(),
                    if state.complete {
                        StorageCategory::Other
                    } else {
                        category
                    },
                );
                if state.complete && boundary.try_exists()? {
                    storage.retained.push(format!(
                        "{}: torrent boundary data retained for rechecking",
                        display_relative(&folder, &boundary)
                    ));
                }
                if state.complete && !has_published {
                    if !member.try_exists()? {
                        storage.repair_required.push(format!("{}: original download and cache are missing; review and retry the download", source.path));
                    }
                    storage.retained.push(format!(
                        "{}: retained until an unchanged published original is available",
                        source.path
                    ));
                }
                if state.complete && has_published && member.try_exists()? {
                    candidates.push(Candidate {
                        path: member,
                        incomplete: false,
                        source: state.source.clone(),
                        verified: state.verified.clone(),
                    });
                } else if !state.complete && discard_incomplete && !referenced {
                    for path in [member, boundary] {
                        if path.try_exists()? {
                            candidates.push(Candidate {
                                path,
                                incomplete: true,
                                source: state.source.clone(),
                                verified: Vec::new(),
                            });
                        }
                    }
                }
            }
            _ => match transfer::owned_cache_entries(&state.source, &cache_path) {
                Ok(entries) => {
                    for (path, incomplete) in entries {
                        known.insert(
                            path.clone(),
                            if incomplete {
                                StorageCategory::IncompleteTransfers
                            } else {
                                StorageCategory::CompletedTransfers
                            },
                        );
                        if (!incomplete && state.complete) || (incomplete && discard_incomplete) {
                            candidates.push(Candidate {
                                path,
                                incomplete,
                                source: state.source.clone(),
                                verified: state.verified.clone(),
                            });
                        }
                    }
                }
                Err(error) => storage
                    .retained
                    .push(format!("Transfer cache retained: {error}")),
            },
        }
    }
    let mut progress = Progress {
        stopped,
        observe,
        value: StorageProgress {
            phase: StoragePhase::Inspecting,
            completed_files: 0,
            total_files: None,
            bytes_read: 0,
            total_bytes: None,
        },
    };
    // Inventory only the selected run and its known final paths. A shared
    // destination may contain a large collection or independently active runs.
    for (path, category) in &known {
        if *category != StorageCategory::FinalOutput {
            continue;
        }
        progress.check()?;
        if let Some(metadata) = super::metadata_if_present(path)?
            && metadata.is_file()
            && !is_link(&metadata)
        {
            add_usage(&mut storage.usage, *category, metadata.len())?;
            progress.value.completed_files += 1;
            progress.value.bytes_read = progress
                .value
                .bytes_read
                .checked_add(metadata.len())
                .ok_or_else(|| io::Error::other("Storage byte count exceeds its limit"))?;
        }
    }
    let mut stack = vec![(workspace.path().to_owned(), 0_usize)];
    let mut visited_entries = 0_usize;
    while let Some((directory, depth)) = stack.pop() {
        if depth > MAX_STORAGE_DEPTH {
            return Err(io::Error::other(
                "Storage tree is too deep to inspect safely",
            ));
        }
        let anchor = DirectoryAnchor::open(&directory)?;
        for entry in fs::read_dir(anchor.path())? {
            progress.check()?;
            let entry = entry?;
            visited_entries += 1;
            if visited_entries > MAX_STORAGE_FILES {
                return Err(io::Error::other(
                    "Storage inventory exceeds one million entries",
                ));
            }
            let path = entry.path();
            if directory == workspace.path()
                && (entry.file_name() == super::desktop_destination::STATE
                    || (workspace
                        .path()
                        .file_name()
                        .is_some_and(|name| name == super::desktop_destination::STATE)
                        && entry.file_name() == "runs"))
            {
                continue;
            }
            let metadata = fs::symlink_metadata(&path)?;
            if is_link(&metadata) {
                storage.retained.push(format!(
                    "{}: linked entry retained without following it",
                    display_relative(&folder, &path)
                ));
                continue;
            }
            if metadata.is_dir() {
                stack.push((path, depth + 1));
                progress.report();
                continue;
            }
            if !metadata.is_file() {
                storage.retained.push(format!(
                    "{}: non-file entry retained",
                    display_relative(&folder, &path)
                ));
                continue;
            }
            if progress.value.completed_files == MAX_STORAGE_FILES {
                return Err(io::Error::other(
                    "Storage inventory exceeds one million files",
                ));
            }
            let category = known.get(&path).copied().unwrap_or_else(|| {
                if is_workspace_metadata(workspace.path(), &path) {
                    StorageCategory::Metadata
                } else {
                    StorageCategory::Other
                }
            });
            add_usage(&mut storage.usage, category, metadata.len())?;
            progress.value.completed_files += 1;
            progress.value.bytes_read = progress
                .value
                .bytes_read
                .checked_add(metadata.len())
                .ok_or_else(|| io::Error::other("Storage byte count exceeds its limit"))?;
            progress.report();
        }
        anchor.verify_current()?;
    }
    root.verify_current()?;
    workspace.verify_current()?;
    recovery::verify_plan(&workspace, &saved.fingerprint)?;
    if !discard_incomplete
        && storage
            .usage
            .iter()
            .any(|usage| usage.category == StorageCategory::IncompleteTransfers && usage.files > 0)
    {
        storage.retained.push("Incomplete transfers are retained. Discarding them is a separate reviewed choice and loses resume progress".into());
    }
    Ok(Inspection {
        storage,
        fingerprint: saved.fingerprint,
        candidates,
        sharing,
    })
}

fn source_states(
    view: &RunView<'_>,
    status: &super::WorkspaceStatus,
    workspace: &Path,
) -> io::Result<HashMap<ProviderLocator, SourceState>> {
    let mut sources = HashMap::new();
    for row in view.rows() {
        let Some(source) = &row.rom.source else {
            continue;
        };
        if row.rom.skipped {
            continue;
        }
        let Some(relative) = super::run_relative(&row) else {
            continue;
        };
        let state = sources
            .entry(source.clone())
            .or_insert_with(|| SourceState {
                source: source.clone(),
                complete: true,
                verified: Vec::new(),
            });
        state.complete &= matches!(
            status.rows[row.ordinal - 1].outcome,
            Outcome::Verified | Outcome::AlreadyVerified
        );
        let ordinary = view.kind() == PlanKind::ArchiveFiles;
        let expected = if ordinary {
            super::transport_expectation(row.rom, source)?
        } else {
            row.rom.clone()
        };
        state.verified.push((
            workspace
                .join(if ordinary { "files" } else { "verified" })
                .join(relative),
            expected,
        ));
    }
    Ok(sources)
}

fn qualify_candidate<F: FnMut(StorageProgress)>(
    workspace: &DirectoryAnchor,
    candidate: &Candidate,
    verify_raw: bool,
    progress: &mut Progress<'_, F>,
) -> io::Result<Qualification> {
    let stopped = progress.stopped;
    verification::check_stopped(stopped)?;
    if candidate.incomplete {
        match &candidate.source {
            ProviderLocator::BitTorrent(source) => {
                torrent::owned_cache_member(&workspace.path().join("downloads"), source)?;
            }
            _ => {
                let owned = transfer::owned_cache_entries(
                    &candidate.source,
                    &workspace.path().join("downloads"),
                )?;
                if !owned
                    .iter()
                    .any(|(path, incomplete)| *incomplete && path == &candidate.path)
                {
                    return Err(io::Error::other(
                        "The partial transfer no longer has its reviewed owner",
                    ));
                }
            }
        }
        return Ok(Qualification {
            digest: None,
            retained: Vec::new(),
        });
    }
    let output = super::desktop_destination::output_for_workspace(workspace.path())?;
    let retained_root = match &candidate.source {
        ProviderLocator::BitTorrent(_) => output
            .as_deref()
            .ok_or_else(|| io::Error::other("The original download folder is unavailable"))?,
        _ => workspace.path(),
    };
    let retained_paths = match &candidate.source {
        ProviderLocator::BitTorrent(source) => vec![retained_root.join(&source.path)],
        _ => candidate
            .verified
            .iter()
            .map(|(path, _)| path.clone())
            .collect(),
    };
    if retained_paths.len() > MAX_RETAINED_FILES {
        return Err(io::Error::other(
            "This archive requires more than 64 simultaneous retained-file checks; its cache is retained and final outputs are preserved",
        ));
    }
    let mut parent_paths = BTreeSet::new();
    for path in &retained_paths {
        parent_paths.extend(ancestor_paths(retained_root, path)?);
    }
    if parent_paths.len() > MAX_RETAINED_DIRECTORIES {
        return Err(io::Error::other(
            "The retained outputs span too many directories to protect safely in one cleanup step; cache retained",
        ));
    }
    let parents = parent_paths
        .into_iter()
        .map(|path| DirectoryAnchor::open(&path).map(|anchor| (path, Arc::new(anchor))))
        .collect::<io::Result<BTreeMap<_, _>>>()?;
    let mut retained = Vec::new();
    let proof = match &candidate.source {
        ProviderLocator::BitTorrent(source) => {
            retained.push(RetainedFile::open(
                retained_root,
                &retained_paths[0],
                &parents,
            )?);
            let (_published, expected) = super::publication::open_published_torrent_observed(
                workspace.path(),
                source,
                true,
                stopped,
                |count| progress.read(count),
            )?
            .ok_or_else(|| {
                io::Error::other("The original download is missing; cache is required for recovery")
            })?;
            let mut raw = torrent::owned_cache_member(&workspace.path().join("downloads"), source)?
                .ok_or_else(|| io::Error::other("The reviewed torrent cache is missing"))?;
            let raw_digest = if verify_raw {
                digest(&mut raw, progress)?
            } else {
                expected
            };
            if raw_digest != expected {
                return Err(io::Error::other(
                    "The cache differs from the published original; retained for review",
                ));
            }
            Some(raw_digest)
        }
        _ => {
            let mut read = 0;
            let digest = if verify_raw {
                transfer::verify_completed_cache(
                    &candidate.source,
                    &candidate.path,
                    stopped,
                    |total| {
                        let count = total.saturating_sub(read);
                        read = total;
                        progress.read(usize::try_from(count).map_err(io::Error::other)?)
                    },
                )?
            } else {
                if !transfer::owned_cache_entries(
                    &candidate.source,
                    &workspace.path().join("downloads"),
                )?
                .iter()
                .any(|(path, incomplete)| !incomplete && path == &candidate.path)
                {
                    return Err(io::Error::other(
                        "The completed transfer no longer has its reviewed owner",
                    ));
                }
                None
            };
            if candidate.verified.is_empty() {
                return Err(io::Error::other(
                    "This transfer has no retained verified files",
                ));
            }
            for (path, rom) in &candidate.verified {
                retained.push(RetainedFile::open(retained_root, path, &parents)?);
                progress.verify_file(path, rom)?;
            }
            digest
        }
    };
    workspace.verify_current()?;
    verify_retained(&retained)?;
    Ok(Qualification {
        digest: proof,
        retained,
    })
}

fn sharing_references(root: Option<&Path>) -> io::Result<Option<BTreeSet<String>>> {
    root.map(torrent::sharing_cache_references).transpose()
}

struct ProgressSink<'a, 'b, F> {
    progress: &'a mut Progress<'b, F>,
    write_error: Option<io::Error>,
}
impl<F: FnMut(StorageProgress)> Write for ProgressSink<'_, '_, F> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.progress
            .read(bytes.len())
            .map(|()| bytes.len())
            .map_err(|error| {
                // write_all retries Interrupted. Restore the actual observer or
                // Stop error after leaving that retry loop.
                self.write_error = Some(error);
                io::Error::other("Storage progress could not continue")
            })
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn is_workspace_metadata(workspace: &Path, path: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(workspace) else {
        return false;
    };
    if relative.parent() == Some(Path::new("published-torrents")) {
        return relative
            .extension()
            .is_some_and(|extension| extension == "sha256");
    }
    if relative.components().count() != 1 {
        return false;
    }
    let name = relative.to_string_lossy();
    matches!(
        name.as_ref(),
        "run.lock" | "reviewed-plan.json" | "reviewed-plan.sha256" | "sharing-choice.json"
    ) || (name.starts_with("results-") && (name.ends_with(".jsonl") || name.ends_with(".csv")))
}

fn add_usage(
    usage: &mut Vec<StorageUsage>,
    category: StorageCategory,
    bytes: u64,
) -> io::Result<()> {
    if let Some(row) = usage.iter_mut().find(|row| row.category == category) {
        row.files += 1;
        row.bytes = row
            .bytes
            .checked_add(bytes)
            .ok_or_else(|| io::Error::other("Storage byte count exceeds its limit"))?;
    } else {
        usage.push(StorageUsage {
            category,
            files: 1,
            bytes,
        });
    }
    Ok(())
}

fn lock_workspace(root: &DirectoryAnchor) -> io::Result<File> {
    root.verify_current()?;
    let path = root.path().join("run.lock");
    let file = recovery::open_regular(&path)?;
    file.try_lock().map_err(|error| {
        io::Error::new(
            io::ErrorKind::WouldBlock,
            format!("The workspace is in use: {error}"),
        )
    })?;
    if identity(&file)? != identity_for(&path)? {
        return Err(io::Error::other(
            "The workspace lock changed during inspection",
        ));
    }
    root.verify_current()?;
    Ok(file)
}

fn display_relative(folder: &Path, path: &Path) -> String {
    path.strip_prefix(folder)
        .unwrap_or(path)
        .display()
        .to_string()
}
fn open_owned(path: &Path) -> io::Result<File> {
    let file = recovery::open_regular(path)?;
    if identity(&file)?.links != 1 {
        return Err(io::Error::other("Linked cache files are retained"));
    }
    Ok(file)
}
fn identity_for(path: &Path) -> io::Result<Identity> {
    identity(&open_owned(path)?)
}

#[cfg(unix)]
fn identity(file: &File) -> io::Result<Identity> {
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata()?;
    Ok(Identity {
        volume: metadata.dev(),
        file: metadata.ino(),
        links: metadata.nlink(),
    })
}
#[cfg(windows)]
fn identity(file: &File) -> io::Result<Identity> {
    use std::mem::MaybeUninit;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    // The borrowed File owns a live handle and the output buffer is writable.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // A successful native call initialized the full output structure.
    let info = unsafe { info.assume_init() };
    Ok(Identity {
        volume: u64::from(info.dwVolumeSerialNumber),
        file: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        links: u64::from(info.nNumberOfLinks),
    })
}
fn directory_identity(path: &Path) -> io::Result<DirectoryIdentity> {
    let anchor = DirectoryAnchor::open(path)?;
    let handle = same_file::Handle::from_path(path)?;
    let observed = identity(handle.as_file())?;
    anchor.verify_current()?;
    Ok(DirectoryIdentity {
        volume: observed.volume,
        file: observed.file,
    })
}
fn parent_facts(root: &Path, file: &Path) -> io::Result<Vec<(PathBuf, DirectoryIdentity)>> {
    ancestor_paths(root, file)?
        .into_iter()
        .map(|path| directory_identity(&path).map(|identity| (path, identity)))
        .collect()
}

fn ancestor_paths(root: &Path, file: &Path) -> io::Result<Vec<PathBuf>> {
    let relative = file
        .parent()
        .and_then(|parent| parent.strip_prefix(root).ok())
        .ok_or_else(|| io::Error::other("Cleanup file is outside its cache"))?;
    let mut path = root.to_owned();
    let mut facts = vec![path.clone()];
    for part in relative.components() {
        path.push(part);
        facts.push(path.clone());
    }
    Ok(facts)
}

impl FileVersion {
    fn read(file: &File) -> io::Result<Self> {
        let metadata = file.metadata()?;
        Ok(Self {
            bytes: metadata.len(),
            modified: metadata.modified()?,
            created: metadata.created().ok(),
            #[cfg(unix)]
            changed: {
                use std::os::unix::fs::MetadataExt;
                (metadata.ctime(), metadata.ctime_nsec())
            },
        })
    }
}

impl RetainedFile {
    fn open(
        root: &Path,
        path: &Path,
        anchors: &BTreeMap<PathBuf, Arc<DirectoryAnchor>>,
    ) -> io::Result<Self> {
        let parents = ancestor_paths(root, path)?
            .into_iter()
            .map(|path| {
                anchors.get(&path).cloned().ok_or_else(|| {
                    io::Error::other("Retained output is outside its qualified parent directories")
                })
            })
            .collect::<io::Result<Vec<_>>>()?;
        #[cfg(windows)]
        let file = {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
            };
            fs::OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)?
        };
        #[cfg(unix)]
        let file = open_owned(path)?;
        let identity = identity(&file)?;
        if identity.links != 1 || identity_for(path)? != identity {
            return Err(io::Error::other(
                "The retained output is linked or changed; cache retained",
            ));
        }
        let retained = Self {
            path: path.to_owned(),
            version: FileVersion::read(&file)?,
            file,
            identity,
            parents,
        };
        retained.verify()?;
        Ok(retained)
    }

    fn verify(&self) -> io::Result<()> {
        for parent in &self.parents {
            parent.verify_current()?;
        }
        if identity(&self.file)? != self.identity
            || identity_for(&self.path)? != self.identity
            || FileVersion::read(&self.file)? != self.version
        {
            return Err(io::Error::other(
                "The retained output changed during cleanup; cache retained",
            ));
        }
        Ok(())
    }
}

fn verify_retained(retained: &[RetainedFile]) -> io::Result<()> {
    retained.iter().try_for_each(RetainedFile::verify)
}

fn digest<F: FnMut(StorageProgress)>(
    file: &mut File,
    progress: &mut Progress<'_, F>,
) -> io::Result<[u8; 32]> {
    file.rewind()?;
    let version = FileVersion::read(file)?;
    let size = file.metadata()?.len();
    if size > super::MAX_FILE_BYTES {
        return Err(io::Error::other("Cache file exceeds the supported size"));
    }
    let mut hash = Sha256::new();
    let mut bytes = [0; 64 * 1024];
    let mut total = 0;
    loop {
        progress.check()?;
        let count = file.read(&mut bytes)?;
        if count == 0 {
            break;
        }
        total += count as u64;
        if total > size {
            return Err(io::Error::other("Cache file changed while reading"));
        }
        hash.update(&bytes[..count]);
        progress.read(count)?;
    }
    if total != size || FileVersion::read(file)? != version {
        return Err(io::Error::other("Cache file changed while reading"));
    }
    Ok(hash.finalize().into())
}
fn remove_owned<F: FnMut(StorageProgress)>(
    path: &Path,
    expected: Identity,
    expected_version: &FileVersion,
    expected_digest: [u8; 32],
    retained: &[RetainedFile],
    progress: &mut Progress<'_, F>,
) -> io::Result<()> {
    remove_owned_at_boundary(
        path,
        expected,
        expected_version,
        expected_digest,
        retained,
        progress,
        || Ok(()),
    )
}

fn remove_owned_at_boundary<F: FnMut(StorageProgress)>(
    path: &Path,
    expected: Identity,
    expected_version: &FileVersion,
    expected_digest: [u8; 32],
    retained: &[RetainedFile],
    progress: &mut Progress<'_, F>,
    before_effect: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Cache file has no parent"))?;
    let anchor = DirectoryAnchor::open(parent)?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("Cache file has no filename"))?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
            FILE_SHARE_READ, FileDispositionInfo, SetFileInformationByHandle,
        };
        // The actual deletion handle denies concurrent writes, renames and
        // replacement. Delete this qualified object, never a later pathname.
        let mut file = fs::OpenOptions::new()
            .access_mode(FILE_GENERIC_READ | DELETE)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        if identity(&file)? != expected
            || identity_for(path)? != expected
            || FileVersion::read(&file)? != *expected_version
        {
            return Err(io::Error::other(
                "Cache file identity changed before removal",
            ));
        }
        anchor.verify_current()?;
        before_effect()?;
        if digest(&mut file, progress)? != expected_digest {
            return Err(io::Error::other(
                "Cache bytes changed before removal; the file was retained",
            ));
        }
        progress.check()?;
        verify_retained(retained)?;
        let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: file owns the live DELETE-capable handle. The initialized
        // disposition has the native layout/size and stays live for this call.
        if unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FileDispositionInfo,
                std::ptr::from_ref(&disposition).cast(),
                std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        drop(file);
        let _ = name;
        anchor.verify_current()
    }
    #[cfg(unix)]
    {
        use rustix::fs::{AtFlags, Mode, OFlags, linkat, openat, renameat, unlinkat};
        // POSIX unlink has no inode-conditional form. Stage only this reviewed
        // cache entry in a private random directory, then qualify the moved
        // object. A same-name replacement is restored or retained, never erased.
        let directory = same_file::Handle::from_path(parent)?;
        // Keep this handle alive through the rename. A replacement cannot reuse
        // its inode while it is open, even on filesystems with immediate reuse.
        let pinned = open_owned(path)?;
        if identity(&pinned)? != expected || FileVersion::read(&pinned)? != *expected_version {
            return Err(io::Error::other(
                "Cache file identity changed before removal",
            ));
        }
        anchor.verify_current()?;
        let quarantine = tempfile::Builder::new()
            .prefix(".retro-fetcher-cleanup-")
            .tempdir_in(parent)?
            .keep();
        let quarantine_anchor = DirectoryAnchor::open(&quarantine)?;
        let _empty_directory = EmptyDirectory(quarantine_anchor.reopen()?);
        let quarantine_directory = same_file::Handle::from_path(&quarantine)?;
        before_effect()?;
        anchor.verify_current()?;
        quarantine_anchor.verify_current()?;
        renameat(
            directory.as_file(),
            name,
            quarantine_directory.as_file(),
            "candidate",
        )
        .map_err(io::Error::from)?;
        let qualification = (|| {
            let mut file = File::from(openat(
                quarantine_directory.as_file(),
                "candidate",
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            )?);
            if identity(&file)? != expected || identity(&file)? != identity(&pinned)? {
                return Err(io::Error::other(
                    "Cache file identity changed before removal",
                ));
            }
            // Renaming changes Unix ctime. The stable size, modified time and
            // birth time must still match the reviewed file before unlink.
            let staged = FileVersion::read(&file)?;
            if staged.bytes != expected_version.bytes
                || staged.modified != expected_version.modified
                || staged.created != expected_version.created
            {
                return Err(io::Error::other(
                    "Cache file version changed before removal",
                ));
            }
            if digest(&mut file, progress)? != expected_digest {
                return Err(io::Error::other("Cache bytes changed before removal"));
            }
            progress.check()?;
            verify_retained(retained)?;
            anchor.verify_current()?;
            quarantine_anchor.verify_current()
        })();
        if let Err(error) = qualification {
            let restored = linkat(
                quarantine_directory.as_file(),
                "candidate",
                directory.as_file(),
                name,
                AtFlags::empty(),
            )
            .and_then(|()| {
                unlinkat(
                    quarantine_directory.as_file(),
                    "candidate",
                    AtFlags::empty(),
                )
            });
            if restored.is_ok() {
                return Err(io::Error::new(
                    error.kind(),
                    format!("{error}. The file was restored; review cleanup again"),
                ));
            }
            return Err(io::Error::new(
                error.kind(),
                format!(
                    "{error}. The file was preserved at {:?}; restore it after reviewing the changed cache path",
                    quarantine.join("candidate")
                ),
            ));
        }
        unlinkat(quarantine_directory.as_file(), "candidate", AtFlags::empty()).map_err(|error| io::Error::other(format!("Could not remove the reviewed cache file: {error}. Its bytes are preserved at {:?}", quarantine.join("candidate"))))?;
        Ok(())
    }
}

#[cfg(unix)]
struct EmptyDirectory(DirectoryAnchor);

#[cfg(unix)]
impl Drop for EmptyDirectory {
    fn drop(&mut self) {
        // Never recursively clean up: an interrupted or changed staged payload
        // remains available with the recovery path reported to the caller.
        if self.0.verify_current().is_ok() {
            let _ = fs::remove_dir(self.0.path());
        }
    }
}
