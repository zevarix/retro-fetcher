//! Read-only qualification of the directory offered to Retro Distro.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{self, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::recovery::verify_plan;
use super::{MAX_FILE_BYTES, run_relative};
use crate::directory::{DirectoryAnchor, is_link};
use crate::plan::{Plan, PlanKind, Rom};
use crate::run_plan::{BatchRowId, BorrowedPlan, RunView};
use crate::verification;

const MAX_HANDOFF_ENTRIES: usize = 1_000_000;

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
    verification::check_stopped(stopped)?;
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
        verification::check_stopped(stopped)?;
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
            if expected.insert(current, row).is_some() {
                return Err(io::Error::other(format!(
                    "Multiple plan rows resolve to the output path {destination:?}"
                )));
            }
        }
    }

    let mut verified_components = Vec::new();
    let verified_rows = check_files(&verified, stopped, |relative, path| {
        if let Some(row) = expected.remove(&path.canonicalize()?) {
            progress(relative)?;
            verified_components.push((row.ordinal, row.origin));
            Ok(Some(row.rom))
        } else {
            Ok(None)
        }
    })?;
    verify_plan(&root, fingerprint)?;
    verified.verify_current()?;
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
                folder: verified.path().to_owned(),
                catalog_sha256: catalog.sha256.clone(),
                catalog_name: catalog.header.name.clone(),
                catalog_version: catalog.header.version.clone(),
                verified_rows,
                remaining_rows: total - verified_rows,
                verified_row_indices,
            }
        })
        .collect();
    verification::check_stopped(stopped)?;
    Ok(BatchVerifiedHandoff {
        folder: verified.path().to_owned(),
        plan_sha256: fingerprint.to_owned(),
        catalogs,
        verified_rows,
        remaining_rows: run.len() - verified_rows,
        verified_origins,
    })
}

/// Check the files actually present, one bounded DAT verification per file.
/// The caller decides whether an absent row represents an error or a gap.
pub(super) fn check_files<'a>(
    verified: &DirectoryAnchor,
    stopped: &AtomicBool,
    mut expectation: impl FnMut(&Path, &Path) -> io::Result<Option<&'a Rom>>,
) -> io::Result<usize> {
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
                && let Some(rom) = expectation(&relative, &path)?
            {
                current.verify_current()?;
                verification::write_verified(&path, rom, &mut io::sink(), stopped).map_err(
                    |error| {
                        io::Error::new(
                            error.kind(),
                            format!(
                                "The current file at {relative:?} failed import qualification. {error}"
                            ),
                        )
                    },
                )?;
                encountered += 1;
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
