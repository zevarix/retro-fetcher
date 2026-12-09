//! Durable approval for desktop workspaces.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use super::recovery::{open_regular, verify_legacy_plan, verify_plan};
use crate::directory::DirectoryAnchor;
use crate::plan::Plan;
use crate::run_plan::{BorrowedPlan, ReviewedPlan};

const SNAPSHOT: &str = "reviewed-plan.json";

pub(crate) struct WorkspacePlan {
    pub(crate) path: PathBuf,
    pub(crate) plan: Plan,
    pub(crate) fingerprint: String,
}

pub(crate) struct WorkspaceRun {
    pub(crate) path: PathBuf,
    pub(crate) plan: ReviewedPlan,
    pub(crate) fingerprint: String,
}

impl WorkspaceRun {
    fn into_single(self) -> io::Result<WorkspacePlan> {
        Ok(WorkspacePlan {
            path: self.path,
            plan: self.plan.into_single()?,
            fingerprint: self.fingerprint,
        })
    }
}

pub(crate) fn open_workspace_plan(folder: &Path) -> io::Result<WorkspacePlan> {
    open_workspace_run(folder)?.into_single()
}

pub(crate) fn open_workspace_run(folder: &Path) -> io::Result<WorkspaceRun> {
    let folder: PathBuf = folder.components().collect();
    let root = DirectoryAnchor::open(&folder)?;
    read_snapshot(&root)?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "Open the originally saved plan for a workspace without an approved plan file",
        )
    })
}

pub(crate) fn approve_workspace_plan(
    folder: &Path,
    current: &Plan,
    previous_fingerprint: Option<&str>,
) -> io::Result<Option<WorkspacePlan>> {
    approve_workspace_run(folder, BorrowedPlan::Single(current), previous_fingerprint)?
        .map(WorkspaceRun::into_single)
        .transpose()
}

pub(crate) fn approve_workspace_run(
    folder: &Path,
    current: BorrowedPlan<'_>,
    previous_fingerprint: Option<&str>,
) -> io::Result<Option<WorkspaceRun>> {
    // Bound a new batch before creating a directory. A legacy single-plan
    // resume keeps its original byte identity; compact valid input need not
    // fit a newly pretty-printed representation.
    match current {
        BorrowedPlan::Batch(_) => current.write_json(io::sink())?,
        BorrowedPlan::Single(plan) => plan.validate()?,
    }
    // Strip a trailing slash or dot before checking the workspace directory.
    let folder: PathBuf = folder.components().collect();
    match fs::create_dir(&folder) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => {
            return Err(io::Error::new(
                error.kind(),
                format!(
                    "Could not create the workspace folder. Its parent folder must exist and be writable. {error}"
                ),
            ));
        }
    }
    let root = DirectoryAnchor::open(&folder)?;
    if fs::read_dir(root.path())?.next().transpose()?.is_none() {
        match save_snapshot(&root, current) {
            Ok(()) => {}
            // A concurrent start may have bound this folder first. Read its
            // approval below and require an exact match before continuing.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    read_matching_run(&root, current, previous_fingerprint)
}

/// Inspect an existing workspace without creating its approval or transfer data.
/// An empty workspace is available for a new run; existing data must already
/// belong to the exact reviewed definition or a qualified legacy single plan.
pub(super) fn check_workspace_run(
    root: &DirectoryAnchor,
    current: BorrowedPlan<'_>,
    previous_fingerprint: Option<&str>,
) -> io::Result<()> {
    if fs::read_dir(root.path())?.next().transpose()?.is_none() {
        return root.verify_current();
    }
    read_matching_run(root, current, previous_fingerprint).map(|_| ())
}

fn read_matching_run(
    root: &DirectoryAnchor,
    current: BorrowedPlan<'_>,
    previous_fingerprint: Option<&str>,
) -> io::Result<Option<WorkspaceRun>> {
    let snapshot = read_snapshot(root);
    if let Ok(Some(saved)) = &snapshot
        && current.matches(&saved.plan)
    {
        return snapshot;
    }
    if matches!(current, BorrowedPlan::Single(_))
        && let Some(previous_fingerprint) = previous_fingerprint
        && verify_legacy_plan(root, previous_fingerprint)?
    {
        // Older workspaces could contain unrelated files at the new snapshot
        // name. The separately opened plan still matches their exact marker.
        root.verify_current()?;
        return Ok(None);
    }
    match snapshot {
        Ok(Some(_)) => Err(io::Error::other(
            "This workspace belongs to a different reviewed plan. Use Open workspace to reopen it, or choose an empty folder for this run.",
        )),
        Ok(None) => Err(io::Error::other(
            "This folder contains files from outside this plan. Choose an empty folder for a new run. To resume an older run, open its original saved plan.",
        )),
        Err(error) => Err(error),
    }
}

pub(crate) fn workspace_plan_path(folder: &Path, fingerprint: &str) -> io::Result<Option<PathBuf>> {
    let folder: PathBuf = folder.components().collect();
    let root = DirectoryAnchor::open(&folder)?;
    if !verify_legacy_plan(&root, fingerprint)? {
        verify_plan(&root, fingerprint)?;
        return Ok(Some(root.path().join(SNAPSHOT)));
    }
    let snapshot_matches = matches!(
        open_snapshot(&root).and_then(|file| {
            file.map(|file| verify_fingerprint(file, fingerprint))
                .transpose()
        }),
        Ok(Some(()))
    );
    root.verify_current()?;
    Ok(snapshot_matches.then(|| root.path().join(SNAPSHOT)))
}

pub(super) fn verify_fingerprint(file: File, expected: &str) -> io::Result<()> {
    if Plan::read_fingerprint(file)? != expected {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "This workspace belongs to a different reviewed plan",
        ));
    }
    Ok(())
}

fn read_snapshot(root: &DirectoryAnchor) -> io::Result<Option<WorkspaceRun>> {
    let Some(file) = open_snapshot(root)? else {
        return Ok(None);
    };
    let (plan, fingerprint) = ReviewedPlan::read_with_fingerprint(file)?;
    if !verify_legacy_plan(root, &fingerprint)? {
        require_unstarted_workspace(root)?;
    }
    root.verify_current()?;
    Ok(Some(WorkspaceRun {
        path: root.path().join(SNAPSHOT),
        plan,
        fingerprint,
    }))
}

pub(super) fn open_snapshot(root: &DirectoryAnchor) -> io::Result<Option<File>> {
    root.verify_current()?;
    match open_regular(&snapshot_path(root)?) {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) fn require_unstarted_workspace(root: &DirectoryAnchor) -> io::Result<()> {
    // A snapshot alone is valid only before the queue publishes its marker.
    // Receipts and staged data always belong to a separately bound identity.
    for entry in fs::read_dir(root.path())? {
        let entry = entry?;
        let name = entry.file_name();
        if name == "runs" {
            super::desktop_destination::validate_legacy_runs(root)?;
            continue;
        }
        if name == super::desktop_destination::STATE {
            super::desktop_destination::validate_sibling_state(root)?;
            continue;
        }
        if name != SNAPSHOT && name != "run.lock" {
            return Err(io::Error::other(
                "The workspace contains transfer data but its approval marker is missing",
            ));
        }
    }
    root.verify_current()
}

fn snapshot_path(root: &DirectoryAnchor) -> io::Result<PathBuf> {
    #[cfg(windows)]
    let path = root.extended_path()?;
    #[cfg(not(windows))]
    let path = root.path();
    Ok(path.join(SNAPSHOT))
}

fn save_snapshot(root: &DirectoryAnchor, plan: BorrowedPlan<'_>) -> io::Result<()> {
    root.verify_current()?;
    let path = snapshot_path(root)?;
    let directory = path.parent().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "Choose a workspace directory")
    })?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    plan.write_json(temporary.as_file_mut())?;
    temporary.as_file().sync_all()?;
    root.verify_current()?;
    // The snapshot itself is the approved identity. Publish it in one step
    // before the runner can open its cache or write transfer receipts.
    temporary
        .persist_noclobber(path)
        .map_err(|error| error.error)?;
    root.verify_current()?;
    #[cfg(unix)]
    File::open(root.path())?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run_plan::BatchPlan;
    use sha2::{Digest, Sha256};

    fn catalog(version: &str) -> Plan {
        Plan::from_dat(
            format!(
                r#"<datafile><header><name>Owned catalog</name><version>{version}</version></header>
                <game name="Owned"><rom name="owned.bin" size="3"
                sha1="a9993e364706816aba3e25717850c26c9cd0d89d"/></game></datafile>"#
            )
            .as_bytes(),
        )
        .unwrap()
    }

    #[test]
    fn batch_approval_reopens_original_catalogs_and_preserves_other_runs() -> io::Result<()> {
        let temporary = tempfile::tempdir()?;
        let folder = temporary.path().join("workspace");
        let plans = vec![
            BatchPlan {
                plan: catalog("one"),
                region: None,
            },
            BatchPlan {
                plan: catalog("two"),
                region: None,
            },
        ];
        let saved = approve_workspace_run(&folder, BorrowedPlan::Batch(&plans), None)?
            .expect("new workspace records its reviewed definition");
        assert_eq!(saved.plan, ReviewedPlan::Batch(plans.clone()));
        let before = fs::read(&saved.path)?;
        assert_eq!(saved.fingerprint, hex::encode(Sha256::digest(&before)));
        let reopened = open_workspace_run(&folder)?;
        assert_eq!(reopened.plan, saved.plan);
        assert_eq!(reopened.fingerprint, saved.fingerprint);
        assert!(open_workspace_plan(&folder).is_err());

        let same = approve_workspace_run(&folder, BorrowedPlan::Batch(&plans), None)?
            .expect("existing matching definition");
        assert_eq!(same.fingerprint, saved.fingerprint);
        let different = vec![BatchPlan {
            plan: catalog("different"),
            region: None,
        }];
        assert!(approve_workspace_run(&folder, BorrowedPlan::Batch(&different), None).is_err());
        assert_eq!(fs::read(&saved.path)?, before);
        assert_eq!(fs::read_dir(&folder)?.count(), 1);
        Ok(())
    }

    #[test]
    fn batch_approval_requires_a_persisted_definition_even_with_a_matching_marker() -> io::Result<()>
    {
        let temporary = tempfile::tempdir()?;
        let folder = temporary.path().join("workspace");
        fs::create_dir(&folder)?;
        let plans = vec![BatchPlan {
            plan: catalog("one"),
            region: None,
        }];
        let mut bytes = Vec::new();
        BorrowedPlan::Batch(&plans).write_json(&mut bytes)?;
        let fingerprint = hex::encode(Sha256::digest(&bytes));
        let marker = folder.join("reviewed-plan.sha256");
        fs::write(&marker, &fingerprint)?;
        assert!(
            approve_workspace_run(&folder, BorrowedPlan::Batch(&plans), Some(&fingerprint))
                .is_err()
        );
        assert_eq!(fs::read_to_string(&marker)?, fingerprint);
        assert!(!folder.join(SNAPSHOT).exists());
        assert_eq!(fs::read_dir(&folder)?.count(), 1);
        Ok(())
    }

    #[test]
    fn marker_only_legacy_resume_keeps_valid_compact_metadata_at_the_byte_limit() -> io::Result<()>
    {
        let mut plan = catalog("compact legacy");
        plan.sets_mut()[0].description = Some(String::new());
        let overhead = serde_json::to_vec(&plan)?.len();
        plan.sets_mut()[0].description =
            Some("x".repeat(crate::plan::MAX_METADATA_BYTES - overhead));
        let compact = serde_json::to_vec(&plan)?;
        assert_eq!(compact.len(), crate::plan::MAX_METADATA_BYTES);
        drop(plan);
        let (plan, fingerprint) = Plan::read_with_fingerprint(std::io::Cursor::new(compact))?;
        assert!(
            plan.write_json(io::sink()).is_err(),
            "pretty-printing this valid legacy input exceeds the current byte limit"
        );

        let temporary = tempfile::tempdir()?;
        let folder = temporary.path().join("legacy");
        fs::create_dir(&folder)?;
        let marker = folder.join("reviewed-plan.sha256");
        fs::write(&marker, &fingerprint)?;
        assert!(approve_workspace_plan(&folder, &plan, Some(&fingerprint))?.is_none());
        assert_eq!(fs::read_to_string(&marker)?, fingerprint);
        assert!(!folder.join(SNAPSHOT).exists());
        Ok(())
    }

    #[test]
    fn single_plan_api_and_legacy_marker_compatibility_are_preserved() -> io::Result<()> {
        let temporary = tempfile::tempdir()?;
        let plan = catalog("legacy");
        let folder = temporary.path().join("workspace");
        let saved = approve_workspace_plan(&folder, &plan, None)?.expect("approved snapshot");
        assert_eq!(saved.plan, plan);
        assert_eq!(open_workspace_plan(&folder)?.plan, plan);

        let legacy = temporary.path().join("legacy");
        fs::create_dir(&legacy)?;
        fs::write(legacy.join("reviewed-plan.sha256"), &saved.fingerprint)?;
        assert!(approve_workspace_plan(&legacy, &plan, Some(&saved.fingerprint))?.is_none());
        assert!(!legacy.join(SNAPSHOT).exists());
        Ok(())
    }
}
