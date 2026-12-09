//! Read-only qualification of the directory offered to Retro Distro.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::path::{self, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use sha2::{Digest, Sha256};

use super::recovery::verify_plan;
use super::{MAX_FILE_BYTES, PROGRESS_INTERVAL, Workspace, run_relative};
use crate::directory::{DirectoryAnchor, is_link};
use crate::plan::{Plan, PlanKind, Rom};
use crate::run_plan::{BatchRowId, BorrowedPlan, CatalogId, RunRow, RunView};
use crate::verification;

const MAX_HANDOFF_ENTRIES: usize = 1_000_000;

/// Local file qualification is separate from downloading and durable row outcomes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HandoffPhase {
    Preparing,
    Checking,
    Finalizing,
}

/// A bounded observation of this inspection, never proof that a file or folder
/// qualified. Bytes can reach their total before a digest or final binding fails.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HandoffProgress {
    pub phase: HandoffPhase,
    pub completed_files: usize,
    pub total_files: Option<usize>,
    pub bytes_read: u64,
    pub total_bytes: Option<u64>,
    /// Relative to the verified folder; absent during preparation/finalization.
    pub current_path: Option<PathBuf>,
}

struct Progress<'a, F> {
    stopped: &'a AtomicBool,
    observer: F,
    current: HandoffProgress,
    reported_at: Instant,
    reported_bytes: bool,
    write_error: Option<io::Error>,
    file_digest: Option<Sha256>,
}

impl<'a, F: FnMut(&HandoffProgress) -> io::Result<()>> Progress<'a, F> {
    fn new(stopped: &'a AtomicBool, observer: F) -> io::Result<Self> {
        let mut progress = Self {
            stopped,
            observer,
            current: HandoffProgress {
                phase: HandoffPhase::Preparing,
                completed_files: 0,
                total_files: None,
                bytes_read: 0,
                total_bytes: None,
                current_path: None,
            },
            reported_at: Instant::now(),
            reported_bytes: false,
            write_error: None,
            file_digest: None,
        };
        progress.report(true)?;
        Ok(progress)
    }

    fn report(&mut self, force: bool) -> io::Result<()> {
        verification::check_stopped(self.stopped)?;
        if force || self.reported_at.elapsed() >= PROGRESS_INTERVAL {
            (self.observer)(&self.current)?;
            verification::check_stopped(self.stopped)?;
            self.reported_at = Instant::now();
        }
        Ok(())
    }

    fn checking<'rom>(&mut self, rows: impl Iterator<Item = &'rom Rom>) -> io::Result<()> {
        let mut files = 0;
        let mut bytes = 0_u64;
        for rom in rows {
            files += 1;
            let size = rom
                .size
                .ok_or_else(|| io::Error::other("The DAT omits the expected file size"))?;
            bytes = bytes.checked_add(size).ok_or_else(|| {
                io::Error::other("The files to qualify exceed the byte-count limit")
            })?;
            self.report(false)?;
        }
        self.current.phase = HandoffPhase::Checking;
        self.current.total_files = Some(files);
        self.current.total_bytes = Some(bytes);
        self.report(true)
    }

    fn begin_file(&mut self, relative: &Path) -> io::Result<()> {
        self.current.current_path = Some(relative.to_owned());
        // Retain the path observer's before-file boundary. Chunk updates within
        // a large file are coalesced, rather than turning every read into an event.
        self.report(true)
    }

    fn completed_file(&mut self) -> io::Result<()> {
        self.current.completed_files += 1;
        self.report(false)
    }

    fn finalizing(&mut self) -> io::Result<()> {
        self.current.phase = HandoffPhase::Finalizing;
        self.current.current_path = None;
        self.report(true)
    }
}

impl<F: FnMut(&HandoffProgress) -> io::Result<()>> Write for Progress<'_, F> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let result = (|| {
            verification::check_stopped(self.stopped)?;
            if let Some(digest) = &mut self.file_digest {
                digest.update(bytes);
            }
            self.current.bytes_read = self
                .current
                .bytes_read
                .checked_add(bytes.len() as u64)
                .ok_or_else(|| io::Error::other("The checked byte count overflowed"))?;
            // One immediate positive observation makes even a single large file
            // visibly advance. Later chunks are limited by PROGRESS_INTERVAL.
            let first_bytes = !bytes.is_empty() && !self.reported_bytes;
            self.reported_bytes |= first_bytes;
            self.report(first_bytes)?;
            Ok(bytes.len())
        })();
        result.map_err(|error| {
            // write_all retries Interrupted. Preserve the actual callback/Stop
            // error outside that loop instead of repeatedly retrying cancellation.
            self.write_error = Some(error);
            io::Error::other("Handoff progress could not continue")
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        verification::check_stopped(self.stopped)
    }
}

/// Current DAT-verified outputs for one reviewed workspace. Row numbers
/// are one-based, in ascending order, and match the plan and workspace results.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VerifiedHandoff {
    pub folder: PathBuf,
    pub catalog_sha256: String,
    pub catalog_name: Option<String>,
    pub catalog_version: Option<String>,
    pub verified_rows: usize,
    pub remaining_rows: usize,
    pub verified_row_indices: Vec<usize>,
}

/// Current verified components from the original catalogs in one frozen run.
/// Catalog summaries use the same global ordinals as transfer and recovery;
/// origins preserve each zero-based local row and its exact catalog identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BatchVerifiedHandoff {
    pub folder: PathBuf,
    pub plan_sha256: String,
    pub catalogs: Vec<VerifiedHandoff>,
    pub verified_rows: usize,
    pub remaining_rows: usize,
    pub verified_origins: Vec<BatchRowId>,
}

pub(super) struct FileEvidence<'a> {
    pub(super) ordinal: usize,
    pub(super) set: &'a str,
    pub(super) member: &'a str,
    pub(super) path: PathBuf,
    pub(super) size: u64,
    pub(super) sha256: String,
}

pub(crate) fn inspect(
    plan: &Plan,
    fingerprint: &str,
    folder: &Path,
    progress: impl FnMut(&Path) -> io::Result<()>,
) -> io::Result<VerifiedHandoff> {
    let run = RunView::new(BorrowedPlan::Single(plan))?;
    inspect_run(&run, fingerprint, folder, progress)?
        .catalogs
        .into_iter()
        .next()
        .ok_or_else(|| io::Error::other("The reviewed run has no catalog"))
}

pub(crate) fn inspect_run(
    run: &RunView<'_>,
    fingerprint: &str,
    folder: &Path,
    progress: impl FnMut(&Path) -> io::Result<()>,
) -> io::Result<BatchVerifiedHandoff> {
    let handoff =
        inspect_run_observed(run, fingerprint, folder, &AtomicBool::new(false), progress)?;
    if handoff.verified_rows == 0 {
        return Err(io::Error::other(
            "There are no DAT-verified files to hand off. Check the workspace results.",
        ));
    }
    Ok(handoff)
}

/// Inspect the complete current tree, including a valid empty result. Progress
/// names a file before its bytes are checked; only the final result qualifies it.
pub(crate) fn inspect_run_observed(
    run: &RunView<'_>,
    fingerprint: &str,
    folder: &Path,
    stopped: &AtomicBool,
    mut progress: impl FnMut(&Path) -> io::Result<()>,
) -> io::Result<BatchVerifiedHandoff> {
    let mut previous = None;
    inspect_run_with_progress(run, fingerprint, folder, stopped, |observation| {
        if let Some(path) = &observation.current_path
            && previous.as_ref() != Some(path)
        {
            progress(path)?;
            previous = Some(path.clone());
        }
        Ok(())
    })
}

/// Current-file inspection with measured byte/file progress. Only the returned
/// value qualifies the folder; a callback or Stop failure returns no result.
pub(crate) fn inspect_run_with_progress(
    run: &RunView<'_>,
    fingerprint: &str,
    folder: &Path,
    stopped: &AtomicBool,
    observer: impl FnMut(&HandoffProgress) -> io::Result<()>,
) -> io::Result<BatchVerifiedHandoff> {
    Ok(inspect_current(run, fingerprint, folder, stopped, observer, None)?.0)
}

pub(super) fn inspect_current<'a>(
    run: &RunView<'a>,
    fingerprint: &str,
    folder: &Path,
    stopped: &AtomicBool,
    observer: impl FnMut(&HandoffProgress) -> io::Result<()>,
    capture_catalog: Option<CatalogId>,
) -> io::Result<(BatchVerifiedHandoff, Vec<FileEvidence<'a>>)> {
    let mut progress = Progress::new(stopped, observer)?;
    if run.kind() != PlanKind::Dat {
        return Err(io::Error::other(
            "Retro Distro handoff requires a DAT or FixDAT plan",
        ));
    }
    // Strip a trailing slash before opening the directory so a link at the
    // final component cannot be followed by symlink_metadata.
    let folder: PathBuf = folder.components().collect();
    let root = DirectoryAnchor::open(&path::absolute(folder)?)?;
    verify_plan(&root, fingerprint)?;
    let verified = DirectoryAnchor::open(&root.path().join("verified"))?;
    let verified_root = verified.path().canonicalize()?;

    let mut expected = HashMap::new();
    let mut current_set = None;
    let mut filenames = HashSet::new();
    for row in run.rows() {
        progress.report(false)?;
        if current_set != Some(row.global_set_index) {
            current_set = Some(row.global_set_index);
            filenames.clear();
        }
        let rom = row.rom;
        let Some(source) = rom.source.as_ref() else {
            continue;
        };
        if rom.skipped || rom.review_reason().is_some() {
            continue;
        }
        if let Some(relative) = run_relative(&row)
            && filenames.insert(rom.name.to_lowercase())
            && rom.size.is_some_and(|size| size <= MAX_FILE_BYTES)
            && source.file_size().is_none_or(|size| size <= MAX_FILE_BYTES)
        {
            // Resolve the same native path used by transfer, including on
            // case-insensitive filesystems. Policy keys cannot replace this.
            let destination = verified.path().join(relative);
            let current = match destination.canonicalize() {
                Ok(current) => current,
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                    ) =>
                {
                    continue;
                }
                Err(error) => return Err(error),
            };
            if !current.starts_with(&verified_root) {
                return Err(io::Error::other(format!(
                    "The output path {destination:?} resolves outside the verified folder"
                )));
            }
            if !fs::symlink_metadata(&current)?.is_file() {
                continue;
            }
            if expected.insert(current, row).is_some() {
                return Err(io::Error::other(format!(
                    "Multiple plan rows resolve to the output path {destination:?}"
                )));
            }
        }
    }

    progress.checking(expected.values().map(|row| row.rom))?;
    let mut verified_components = Vec::new();
    let mut evidence = Vec::new();
    check_files(
        &verified,
        &mut progress,
        capture_catalog,
        |path| Ok(expected.remove(&path.canonicalize()?)),
        |row, relative, digest| {
            verified_components.push((row.ordinal, row.origin));
            if let Some(sha256) = digest {
                evidence.push(FileEvidence {
                    ordinal: row.ordinal,
                    set: &row.set.name,
                    member: &row.rom.name,
                    path: relative.to_owned(),
                    size: row
                        .rom
                        .size
                        .expect("current file qualified against DAT size"),
                    sha256,
                });
            }
        },
    )?;
    progress.finalizing()?;
    verify_plan(&root, fingerprint)?;
    verified.verify_current()?;
    verification::check_stopped(stopped)?;
    evidence.sort_unstable_by_key(|file| file.ordinal);
    Ok((
        summarize(run, fingerprint, verified.path(), verified_components),
        evidence,
    ))
}

/// Reuse the strict download-finalization scan for a display snapshot. Unlike
/// a later standalone inventory, every file qualified by this run must remain
/// present. Copy/Open/Recheck still require a new current-file inspection.
pub(super) fn inspect_download(
    run: &RunView<'_>,
    fingerprint: &str,
    workspace: &Workspace,
    qualified: &HashMap<PathBuf, RunRow<'_>>,
    stopped: &AtomicBool,
    observer: impl FnMut(&HandoffProgress) -> io::Result<()>,
) -> io::Result<BatchVerifiedHandoff> {
    let mut progress = Progress::new(stopped, observer)?;
    verify_download_binding(run, fingerprint, workspace)?;
    progress.checking(qualified.values().map(|row| row.rom))?;
    let encountered = check_files(
        &workspace.verified,
        &mut progress,
        None,
        |path| Ok(qualified.get(&path.canonicalize()?).copied()),
        |_, _, _| {},
    )?;
    if encountered != qualified.len() {
        return Err(io::Error::other(
            "A verified file is missing. Check the workspace before import.",
        ));
    }
    progress.finalizing()?;
    verify_download_binding(run, fingerprint, workspace)?;
    let folder = path::absolute(workspace.root.path())?.join("verified");
    workspace.verified.verify_path(&folder)?;
    verification::check_stopped(stopped)?;
    Ok(summarize(
        run,
        fingerprint,
        &folder,
        qualified
            .values()
            .map(|row| (row.ordinal, row.origin))
            .collect(),
    ))
}

fn verify_download_binding(
    run: &RunView<'_>,
    fingerprint: &str,
    workspace: &Workspace,
) -> io::Result<()> {
    workspace.verify_root()?;
    super::require_approved_batch(run, fingerprint, workspace.root.path())?;
    verify_plan(&workspace.root, fingerprint)
}

fn summarize(
    run: &RunView<'_>,
    fingerprint: &str,
    folder: &Path,
    mut verified_components: Vec<(usize, BatchRowId)>,
) -> BatchVerifiedHandoff {
    let verified_rows = verified_components.len();
    verified_components.sort_unstable_by_key(|(ordinal, _)| *ordinal);
    let verified_origins = verified_components
        .iter()
        .map(|(_, origin)| *origin)
        .collect();
    let mut by_catalog = HashMap::<_, Vec<usize>>::new();
    for (ordinal, origin) in verified_components {
        by_catalog.entry(origin.catalog).or_default().push(ordinal);
    }
    let catalogs = run
        .catalogs()
        .iter()
        .map(|entry| {
            let catalog = entry.plan.catalog();
            let verified_row_indices = by_catalog.remove(&entry.id).unwrap_or_default();
            let verified_rows = verified_row_indices.len();
            let total: usize = entry.plan.sets().iter().map(|set| set.roms.len()).sum();
            VerifiedHandoff {
                folder: folder.to_owned(),
                catalog_sha256: catalog.sha256.clone(),
                catalog_name: catalog.header.name.clone(),
                catalog_version: catalog.header.version.clone(),
                verified_rows,
                remaining_rows: total - verified_rows,
                verified_row_indices,
            }
        })
        .collect();
    BatchVerifiedHandoff {
        folder: folder.to_owned(),
        plan_sha256: fingerprint.to_owned(),
        catalogs,
        verified_rows,
        remaining_rows: run.len() - verified_rows,
        verified_origins,
    }
}

/// Check the files actually present, one bounded DAT verification per file.
/// The caller decides whether an absent row represents an error or a gap.
fn check_files<'a>(
    verified: &DirectoryAnchor,
    progress: &mut Progress<'_, impl FnMut(&HandoffProgress) -> io::Result<()>>,
    capture_catalog: Option<CatalogId>,
    mut expectation: impl FnMut(&Path) -> io::Result<Option<RunRow<'a>>>,
    mut checked: impl FnMut(RunRow<'a>, &Path, Option<String>),
) -> io::Result<usize> {
    let stopped = progress.stopped;
    verification::check_stopped(stopped)?;
    verified.verify_current()?;
    let mut directories = vec![PathBuf::new()];
    let mut encountered = 0;
    let mut entries_left = MAX_HANDOFF_ENTRIES;
    while let Some(directory) = directories.pop() {
        verification::check_stopped(stopped)?;
        verified.verify_current()?;
        let path = if directory.as_os_str().is_empty() {
            verified.path().to_owned()
        } else {
            verified.path().join(&directory)
        };
        let current = DirectoryAnchor::open(&path)?;
        for entry in fs::read_dir(current.path())? {
            if stopped.load(Ordering::Relaxed) {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "Stopped"));
            }
            entries_left = entries_left.checked_sub(1).ok_or_else(|| {
                io::Error::other("The verified folder has too many entries to qualify")
            })?;
            let entry = entry?;
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path)?;
            let relative = directory.join(entry.file_name());
            if is_link(&metadata) {
                return Err(io::Error::other(format!(
                    "The verified folder contains a link at {relative:?}. Check it before import."
                )));
            }
            if metadata.is_dir() && relative.components().count() <= 17 {
                directories.push(relative);
            } else if metadata.is_file()
                && let Some(row) = expectation(&path)?
            {
                progress.begin_file(&relative)?;
                progress.file_digest =
                    (capture_catalog == Some(row.origin.catalog)).then(Sha256::new);
                let held = current.open_child_file(&entry.file_name())?;
                let identity = same_file::Handle::from_file(held.try_clone()?)?;
                let verification = verification::PreparedDownload::from_file(held, None, stopped)?
                    .write_verified(
                        row.rom,
                        progress,
                        stopped,
                        &mut verification::SevenZipBudget::default(),
                    );
                if let Some(error) = progress.write_error.take() {
                    return Err(error);
                }
                verification.map_err(|error| {
                    io::Error::new(
                        error.kind(),
                        format!(
                            "The current file at {relative:?} failed import qualification. {error}"
                        ),
                    )
                })?;
                if same_file::Handle::from_file(current.open_child_file(&entry.file_name())?)?
                    != identity
                {
                    return Err(io::Error::other(format!(
                        "The current file at {relative:?} changed during qualification."
                    )));
                }
                checked(
                    row,
                    &relative,
                    progress
                        .file_digest
                        .take()
                        .map(|digest| hex::encode(digest.finalize())),
                );
                encountered += 1;
                progress.completed_file()?;
            } else {
                return Err(io::Error::other(format!(
                    "The verified folder has an unqualified entry at {relative:?}. Check existing files before import."
                )));
            }
        }
        current.verify_current()?;
    }
    verified.verify_current()?;
    verification::check_stopped(stopped)?;
    Ok(encountered)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::Session;
    use crate::internet_archive::{ItemListing, ListedFile};
    use crate::plan::ProviderLocator;
    use sha2::{Digest, Sha256};

    #[test]
    fn byte_progress_precedes_digest_success_and_stop_interrupts_the_same_read() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let bytes = vec![0x5a; 3 * 64 * 1024 + 17];
        let digest = hex::encode(Sha256::digest(&bytes));
        let mut plan = Plan::from_dat(format!(
            "<datafile><game name='Owned'><rom name='large.bin' size='{}' sha256='{digest}'/></game></datafile>",
            bytes.len(),
        ).as_bytes())?;
        plan.sets_mut()[0].roms[0].source = Some(ProviderLocator::InternetArchive {
            item_id: "owned-fixture".into(),
            file_path: "large.bin".into(),
            file_size: Some(bytes.len() as u64),
            file_md5: None,
        });
        let run = RunView::new(BorrowedPlan::Single(&plan))?;
        let fingerprint = "f".repeat(64);
        let folder = directory.path().join("workspace");
        let workspace = Workspace::open(&folder, &fingerprint)?;
        let relative = run_relative(&run.row(1).unwrap()).unwrap();
        let file = workspace.verified.path().join(&relative);
        fs::create_dir_all(file.parent().unwrap())?;
        fs::write(&file, &bytes)?;
        let stopped = AtomicBool::new(false);
        let mut observations = Vec::new();
        let checked =
            inspect_run_with_progress(&run, &fingerprint, &folder, &stopped, |progress| {
                observations.push(progress.clone());
                Ok(())
            })?;
        assert_eq!(checked.verified_rows, 1);
        assert_eq!(observations[0].phase, HandoffPhase::Preparing);
        assert_eq!(observations[0].total_files, None);
        let first_bytes = observations
            .iter()
            .find(|progress| progress.bytes_read > 0)
            .unwrap();
        assert_eq!(first_bytes.phase, HandoffPhase::Checking);
        assert_eq!(first_bytes.bytes_read, 64 * 1024);
        assert_eq!(first_bytes.completed_files, 0);
        assert_eq!(
            first_bytes.current_path.as_deref(),
            Some(relative.as_path())
        );
        assert_eq!(first_bytes.total_bytes, Some(bytes.len() as u64));
        assert!(
            observations
                .windows(2)
                .all(|pair| pair[0].bytes_read <= pair[1].bytes_read)
        );
        let finalizing = observations.last().unwrap();
        assert_eq!(finalizing.phase, HandoffPhase::Finalizing);
        assert_eq!(finalizing.completed_files, 1);
        assert_eq!(finalizing.total_files, Some(1));
        assert_eq!(finalizing.bytes_read, bytes.len() as u64);
        assert!(finalizing.current_path.is_none());

        for stop in [true, false] {
            let mut last = None;
            let error =
                inspect_run_with_progress(&run, &fingerprint, &folder, &stopped, |progress| {
                    last = Some(progress.clone());
                    if progress.bytes_read > 0 {
                        if stop {
                            stopped.store(true, Ordering::Relaxed);
                        } else {
                            return Err(io::Error::new(
                                io::ErrorKind::PermissionDenied,
                                "owned observer failure",
                            ));
                        }
                    }
                    Ok(())
                })
                .unwrap_err();
            assert_eq!(
                error.kind(),
                if stop {
                    io::ErrorKind::Interrupted
                } else {
                    io::ErrorKind::PermissionDenied
                }
            );
            let last = last.unwrap();
            assert_eq!(last.bytes_read, 64 * 1024);
            assert_eq!(last.completed_files, 0);
            assert_eq!(last.phase, HandoffPhase::Checking);
            stopped.store(false, Ordering::Relaxed);
            assert_eq!(fs::read(&file)?, bytes);
        }

        let changed = vec![0x5b; bytes.len()];
        fs::write(&file, &changed)?;
        let mut completed = 0;
        let error = inspect_run_with_progress(&run, &fingerprint, &folder, &stopped, |progress| {
            completed = progress.completed_files;
            Ok(())
        })
        .unwrap_err();
        assert!(error.to_string().contains("SHA-256 mismatch"));
        assert_eq!(
            completed, 0,
            "Measured bytes cannot mark a bad digest complete"
        );
        assert_eq!(fs::read(&file)?, changed);
        Ok(())
    }

    #[test]
    fn chunk_notifications_are_coalesced_but_finalization_is_always_reported() -> io::Result<()> {
        let stopped = AtomicBool::new(false);
        let mut observations = Vec::new();
        {
            let mut progress = Progress::new(&stopped, |value: &HandoffProgress| {
                observations.push(value.clone());
                Ok(())
            })?;
            progress.write_all(&[0; 64 * 1024])?;
            // Hold the cadence clock in the future to exercise coalescing
            // deterministically, without sleeps or a machine-speed assertion.
            progress.reported_at = Instant::now() + std::time::Duration::from_secs(3600);
            for _ in 0..100 {
                progress.write_all(&[0; 64 * 1024])?;
            }
            progress.finalizing()?;
        }
        assert_eq!(observations.len(), 3);
        assert_eq!(observations[1].bytes_read, 64 * 1024);
        assert_eq!(observations[2].bytes_read, 101 * 64 * 1024);
        assert_eq!(observations[2].phase, HandoffPhase::Finalizing);
        Ok(())
    }

    struct Fixture {
        _temporary: tempfile::TempDir,
        session: Session,
        workspace: PathBuf,
        staged: PathBuf,
    }

    impl Fixture {
        fn new() -> io::Result<Self> {
            let temporary = tempfile::tempdir()?;
            let dat = temporary.path().join("missing.dat");
            fs::write(
                &dat,
                r#"<datafile>
                    <header><name>Missing ROMs</name><version>Fixture 1</version></header>
                    <game name="Local Test">
                        <rom name="staged/demo.bin" size="3" sha1="a9993e364706816aba3e25717850c26c9cd0d89d"/>
                        <rom name="unresolved.bin" size="3" sha1="a9993e364706816aba3e25717850c26c9cd0d89d"/>
                        <rom name="staged/demo.bin/absent.bin" size="3" sha1="a9993e364706816aba3e25717850c26c9cd0d89d"/>
                    </game>
                </datafile>"#,
            )?;
            let mut plan = Plan::open_dat(&dat)?;
            let source = ProviderLocator::InternetArchive {
                item_id: "fixture".into(),
                file_path: "synthetic.zip".into(),
                file_size: Some(100),
                file_md5: None,
            };
            plan.sets_mut()[0].roms[0].source = Some(source.clone());
            plan.sets_mut()[0].roms[2].source = Some(source);
            let saved = temporary.path().join("reviewed.json");
            plan.save(&saved)?;
            let session = Session::open_plan(&saved)?;
            let workspace = temporary.path().join("workspace");
            let staged = workspace.join("verified/000001-Local Test/staged");
            fs::create_dir_all(&staged)?;
            let fingerprint = session
                .plan_fingerprint()
                .ok_or_else(|| io::Error::other("Missing fixture fingerprint"))?;
            fs::write(workspace.join("reviewed-plan.sha256"), fingerprint)?;
            let staged = staged.join("demo.bin");
            fs::write(&staged, b"abc")?;
            Ok(Self {
                _temporary: temporary,
                session,
                workspace,
                staged,
            })
        }

        fn inspect(&self) -> io::Result<VerifiedHandoff> {
            self.session.verified_handoff(&self.workspace)
        }
    }

    #[test]
    fn qualifies_only_present_rows_and_leaves_the_workspace_intact() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let handoff = fixture.inspect()?;
        assert_eq!(handoff.folder, fixture.workspace.join("verified"));
        assert_eq!(handoff.catalog_name.as_deref(), Some("Missing ROMs"));
        assert_eq!(handoff.catalog_version.as_deref(), Some("Fixture 1"));
        assert_eq!(handoff.catalog_sha256.len(), 64);
        assert_eq!(handoff.verified_row_indices, [1]);
        assert_eq!((handoff.verified_rows, handoff.remaining_rows), (1, 2));
        assert_eq!(fs::read(&fixture.staged)?, b"abc");
        assert_eq!(fs::read_dir(&fixture.workspace)?.count(), 2);
        assert!(!fixture.workspace.join("run.lock").exists());
        Ok(())
    }

    #[test]
    fn rejects_wrong_plan_changed_missing_or_unqualified_files() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let marker = fixture.workspace.join("reviewed-plan.sha256");
        let original = fs::read(&marker)?;
        fs::write(&marker, "a".repeat(64))?;
        assert!(
            fixture
                .inspect()
                .unwrap_err()
                .to_string()
                .contains("different reviewed plan")
        );
        fs::write(&marker, original)?;

        fs::write(&fixture.staged, b"xyz")?;
        assert!(
            fixture
                .inspect()
                .unwrap_err()
                .to_string()
                .contains("failed import qualification")
        );
        assert_eq!(fs::read(&fixture.staged)?, b"xyz");
        fs::write(&fixture.staged, b"abc")?;

        // Matching bytes are insufficient when this path has no reviewed source.
        let unexpected = fixture
            .workspace
            .join("verified/000001-Local Test/unresolved.bin");
        fs::write(&unexpected, b"abc")?;
        assert!(
            fixture
                .inspect()
                .unwrap_err()
                .to_string()
                .contains("unqualified entry")
        );
        assert_eq!(fs::read(&unexpected)?, b"abc");
        fs::remove_file(&unexpected)?;

        fs::remove_file(&fixture.staged)?;
        assert!(
            fixture
                .inspect()
                .unwrap_err()
                .to_string()
                .contains("no DAT-verified files")
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn rejects_a_link_in_the_verified_folder() -> io::Result<()> {
        use std::os::unix::fs::symlink;

        let fixture = Fixture::new()?;
        let outside = fixture.workspace.join("outside.bin");
        fs::rename(&fixture.staged, &outside)?;
        symlink(&outside, &fixture.staged)?;
        assert!(
            fixture
                .inspect()
                .unwrap_err()
                .to_string()
                .contains("resolves outside the verified folder")
        );
        assert_eq!(fs::read(&outside)?, b"abc");
        Ok(())
    }

    #[test]
    fn rejects_listing_verified_downloads_before_opening_the_workspace() -> io::Result<()> {
        let plan = Plan::from_archive_listing(
            ItemListing {
                item_id: "fixture".into(),
                files: vec![ListedFile {
                    path: "demo.bin".into(),
                    size: Some(3),
                    md5: Some("900150983cd24fb0d6963f7d28e17f72".into()),
                    sha1: None,
                    crc32: None,
                }],
            },
            Some("demo.bin"),
        )?;
        let temporary = tempfile::tempdir()?;
        let workspace = temporary.path().join("workspace");
        let error = inspect(&plan, &"f".repeat(64), &workspace, |_| Ok(())).unwrap_err();
        assert!(error.to_string().contains("requires a DAT or FixDAT plan"));
        assert!(!workspace.exists());
        Ok(())
    }
}
