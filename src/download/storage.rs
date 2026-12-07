//! Measured workspace storage and an exact, reviewed cache cleanup.
//!
//! Inventory and review are read-only. Apply owns the existing run lock and
//! rechecks identities, ownership, retained outputs and sharing references.
//! Unknown files and all user-visible/Handoff/approval/history data are retained.

use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use sha2::{Digest, Sha256};

use super::{DesktopDestination, Outcome, recovery, workspace_plan};
use crate::directory::{DirectoryAnchor, is_link};
use crate::plan::{ProviderLocator, Rom};
use crate::run_plan::RunView;
use crate::{torrent, transfer, verification};

const MAX_STORAGE_FILES: usize = 1_000_000;
const MAX_STORAGE_DEPTH: usize = 64;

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
            Self::FinalOutput => "Completed downloads",
            Self::CompletedTransfers => "Completed transfer cache",
            Self::IncompleteTransfers => "Incomplete transfers",
            Self::VerifiedHandoff => "Verified Handoff files",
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
    Inspecting,
    Reviewing,
    Revalidating,
    Removing,
}
impl StoragePhase {
    pub fn label(self) -> &'static str {
        match self {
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

#[derive(Clone)]
struct Candidate {
    path: PathBuf,
    incomplete: bool,
    source: ProviderLocator,
}
struct FileReview {
    candidate: Candidate,
    identity: Identity,
    digest: [u8; 32],
    parents: Vec<(PathBuf, Identity)>,
}
pub struct CacheCleanupReview {
    folder: PathBuf,
    workspace: DirectoryAnchor,
    cache: DirectoryAnchor,
    fingerprint: String,
    sharing_root: Option<PathBuf>,
    sharing: Option<BTreeSet<String>>,
    entries: Vec<CacheCleanupEntry>,
    retained: Vec<String>,
    files: Vec<FileReview>,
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
        (self.observe)(self.value.clone());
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
}

pub fn inspect_workspace_storage(
    folder: &Path,
    sharing_root: Option<&Path>,
    stopped: &AtomicBool,
    progress: impl FnMut(StorageProgress),
) -> io::Result<WorkspaceStorage> {
    Ok(inspect(folder, sharing_root, false, stopped, progress)?.storage)
}

pub fn review_workspace_cache_cleanup(
    folder: &Path,
    sharing_root: Option<&Path>,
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
    let inspection = inspect(folder, sharing_root, discard_incomplete, stopped, |_| {})?;
    if inspection.storage.active {
        return Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "This workspace is in use. Finish or stop its download before reviewing cleanup",
        ));
    }
    let workspace = DirectoryAnchor::open(&inspection.storage.workspace)?;
    let cache = DirectoryAnchor::open(&workspace.path().join("downloads"))?;
    let mut entries = Vec::new();
    let mut files = Vec::new();
    let mut retained = inspection.storage.retained;
    progress.value.total_files = Some(inspection.candidates.len());
    progress.report();
    for candidate in inspection.candidates {
        progress.check()?;
        match qualify_candidate(&workspace, &candidate, stopped) {
            Ok(()) => {}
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
        }
        let mut file = open_owned(&candidate.path)?;
        let identity = identity(&file)?;
        let bytes = file.metadata()?.len();
        let parents = parent_facts(cache.path(), &candidate.path)?;
        let digest = digest(&mut file, &mut progress)?;
        workspace.verify_current()?;
        cache.verify_current()?;
        if identity != identity_for(&candidate.path)? {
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
    })
}

pub fn apply_workspace_cache_cleanup(
    review: CacheCleanupReview,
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
    review.cache.verify_current()?;
    let _lock = lock_workspace(&review.workspace)?;
    recovery::verify_plan(&review.workspace, &review.fingerprint)?;
    if sharing_references(review.sharing_root.as_deref())? != review.sharing {
        return Err(io::Error::other(
            "Sharing references changed. Review cache cleanup again",
        ));
    }
    // Reject a stale review before any removal. Recheck again at each effect.
    for file in &review.files {
        revalidate(&review, file, &mut progress)?;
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
        let removal = revalidate(&review, file, &mut progress).and_then(|_| {
            review.workspace.verify_current()?;
            review.cache.verify_current()?;
            remove_owned(&file.candidate.path, file.identity)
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
    progress: &mut Progress<'_, F>,
) -> io::Result<()> {
    progress.check()?;
    review.workspace.verify_current()?;
    review.cache.verify_current()?;
    recovery::verify_plan(&review.workspace, &review.fingerprint)?;
    for (path, expected) in &file.parents {
        if directory_identity(path)? != *expected {
            return Err(io::Error::other(
                "A cleanup parent changed. Review cleanup again",
            ));
        }
    }
    let mut current = open_owned(&file.candidate.path)?;
    if identity(&current)? != file.identity || digest(&mut current, progress)? != file.digest {
        return Err(io::Error::other(
            "A cleanup candidate changed. Review cleanup again",
        ));
    }
    qualify_candidate(&review.workspace, &file.candidate, progress.stopped)
}

fn inspect(
    folder: &Path,
    sharing_root: Option<&Path>,
    discard_incomplete: bool,
    stopped: &AtomicBool,
    observe: impl FnMut(StorageProgress),
) -> io::Result<Inspection> {
    let folder: PathBuf = folder.components().collect();
    let layout = DesktopDestination::open(&folder)?;
    let root = DirectoryAnchor::open(&folder)?;
    let workspace = DirectoryAnchor::open(&layout.workspace)?;
    let saved = workspace_plan::open_workspace_run(workspace.path())?;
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
    let states = source_states(&view, &status, workspace.path());
    let mut known = HashMap::new();
    let mut candidates = Vec::new();
    for state in states.values() {
        verification::check_stopped(stopped)?;
        match &state.source {
            ProviderLocator::BitTorrent(source) => {
                let key = format!("torrent-{}-{}", source.info_hash, source.index);
                let member = cache_path.join(&key).join("member.partial");
                let boundary = cache_path.join(&key).join("boundary.partial");
                let marker = cache_path.join(format!("{key}.json"));
                if !marker.try_exists()? {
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
                let published =
                    super::open_published_torrent(workspace.path(), source, false, stopped);
                let has_published = matches!(&published, Ok(Some(_)));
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
                        StorageCategory::SharingRequired
                    } else {
                        category
                    },
                );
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
                    });
                } else if !state.complete && discard_incomplete && !referenced {
                    for path in [member, boundary] {
                        if path.try_exists()? {
                            candidates.push(Candidate {
                                path,
                                incomplete: true,
                                source: state.source.clone(),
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
    let mut stack = vec![(folder.clone(), 0_usize)];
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
            let path = entry.path();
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
                if path.starts_with(workspace.path().join("verified")) {
                    StorageCategory::VerifiedHandoff
                } else if path.starts_with(&cache_path) {
                    StorageCategory::Other
                } else if path.starts_with(workspace.path()) {
                    StorageCategory::Metadata
                } else {
                    StorageCategory::FinalOutput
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
) -> HashMap<ProviderLocator, SourceState> {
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
        state
            .verified
            .push((workspace.join("verified").join(relative), row.rom.clone()));
    }
    sources
}

fn qualify_candidate(
    workspace: &DirectoryAnchor,
    candidate: &Candidate,
    stopped: &AtomicBool,
) -> io::Result<()> {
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
        return Ok(());
    }
    match &candidate.source {
        ProviderLocator::BitTorrent(source) => {
            let published = super::open_published_torrent(workspace.path(), source, true, stopped)?
                .ok_or_else(|| {
                    io::Error::other(
                        "The original download is missing; cache is required for recovery",
                    )
                })?;
            let mut raw = torrent::owned_cache_member(&workspace.path().join("downloads"), source)?
                .ok_or_else(|| io::Error::other("The reviewed torrent cache is missing"))?;
            let mut original = published;
            let mut ignored = Progress {
                stopped,
                observe: |_| {},
                value: StorageProgress {
                    phase: StoragePhase::Reviewing,
                    completed_files: 0,
                    total_files: None,
                    bytes_read: 0,
                    total_bytes: None,
                },
            };
            if digest(&mut raw, &mut ignored)? != digest(&mut original, &mut ignored)? {
                return Err(io::Error::other(
                    "The cache differs from the published original; retained for review",
                ));
            }
        }
        _ => {
            transfer::verify_completed_cache(&candidate.source, &candidate.path, stopped)?;
            let saved = workspace_plan::open_workspace_run(workspace.path())?;
            let view = RunView::new(saved.plan.as_borrowed())?;
            let status = recovery::inspect_view(&view, &saved.fingerprint, workspace.path())?;
            let states = source_states(&view, &status, workspace.path());
            let state = states
                .get(&candidate.source)
                .filter(|state| state.complete)
                .ok_or_else(|| io::Error::other("This transfer still serves unfinished rows"))?;
            for (path, rom) in &state.verified {
                verification::write_verified(path, rom, &mut io::sink(), stopped)?;
            }
        }
    }
    workspace.verify_current()
}

fn sharing_references(root: Option<&Path>) -> io::Result<Option<BTreeSet<String>>> {
    root.map(torrent::sharing_cache_references).transpose()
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
    let _ = recovery::open_regular(&path)?;
    let file = OpenOptions::new().read(true).write(true).open(&path)?;
    file.try_lock().map_err(|error| {
        io::Error::new(
            io::ErrorKind::WouldBlock,
            format!("The workspace is in use: {error}"),
        )
    })?;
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
fn directory_identity(path: &Path) -> io::Result<Identity> {
    let anchor = DirectoryAnchor::open(path)?;
    let handle = same_file::Handle::from_path(path)?;
    let observed = identity(handle.as_file())?;
    anchor.verify_current()?;
    Ok(observed)
}
fn parent_facts(root: &Path, file: &Path) -> io::Result<Vec<(PathBuf, Identity)>> {
    let relative = file
        .parent()
        .and_then(|parent| parent.strip_prefix(root).ok())
        .ok_or_else(|| io::Error::other("Cleanup file is outside its cache"))?;
    let mut path = root.to_owned();
    let mut facts = vec![(path.clone(), directory_identity(&path)?)];
    for part in relative.components() {
        path.push(part);
        facts.push((path.clone(), directory_identity(&path)?));
    }
    Ok(facts)
}
fn digest<F: FnMut(StorageProgress)>(
    file: &mut File,
    progress: &mut Progress<'_, F>,
) -> io::Result<[u8; 32]> {
    file.rewind()?;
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
    if total != size {
        return Err(io::Error::other("Cache file changed while reading"));
    }
    Ok(hash.finalize().into())
}
fn remove_owned(path: &Path, expected: Identity) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Cache file has no parent"))?;
    let anchor = DirectoryAnchor::open(parent)?;
    if identity_for(path)? != expected {
        return Err(io::Error::other(
            "Cache file identity changed before removal",
        ));
    }
    anchor.verify_current()?;
    #[cfg(unix)]
    {
        // Use the held directory namespace so a later parent rename cannot
        // redirect this removal into another directory.
        let directory = same_file::Handle::from_path(parent)?;
        anchor.verify_current()?;
        rustix::fs::unlinkat(
            directory.as_file(),
            path.file_name().unwrap(),
            rustix::fs::AtFlags::empty(),
        )
        .map_err(io::Error::from)?;
    }
    #[cfg(windows)]
    fs::remove_file(path)?;
    anchor.verify_current()
}
