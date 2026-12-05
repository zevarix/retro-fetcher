//! Durable approval for desktop workspaces.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use super::recovery::{open_regular, verify_legacy_plan, verify_plan};
use crate::directory::DirectoryAnchor;
use crate::plan::Plan;

const SNAPSHOT: &str = "reviewed-plan.json";

pub(crate) struct WorkspacePlan {
    pub(crate) path: PathBuf,
    pub(crate) plan: Plan,
    pub(crate) fingerprint: String,
}

pub(crate) fn open_workspace_plan(folder: &Path) -> io::Result<WorkspacePlan> {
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
    let snapshot = read_snapshot(&root);
    if let Ok(Some(saved)) = &snapshot
        && saved.plan == *current
    {
        return snapshot;
    }
    if let Some(previous_fingerprint) = previous_fingerprint
        && verify_legacy_plan(&root, previous_fingerprint)?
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

fn read_snapshot(root: &DirectoryAnchor) -> io::Result<Option<WorkspacePlan>> {
    let Some(file) = open_snapshot(root)? else {
        return Ok(None);
    };
    let (plan, fingerprint) = Plan::read_with_fingerprint(file)?;
    if !verify_legacy_plan(root, &fingerprint)? {
        require_unstarted_workspace(root)?;
    }
    root.verify_current()?;
    Ok(Some(WorkspacePlan {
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

fn save_snapshot(root: &DirectoryAnchor, plan: &Plan) -> io::Result<()> {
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
