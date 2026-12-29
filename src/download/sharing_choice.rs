//! Local sharing intent, bound to the exact approved batch rather than a portable plan.

#[cfg(unix)]
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::directory::DirectoryAnchor;
use crate::run_plan::RunView;
use crate::sources::SourcePreferences;

use super::{DownloadPaths, Workspace, recovery, unfinished_retry_rows, workspace_plan};

const NAME: &str = "sharing-choice.json";
const MAX_BYTES: u64 = 512;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BatchSharingChoice {
    DownloadOnly,
    ShareVerified,
}

/// A read-only review of one saved run. Only the effective sharing choice
/// is editable in the confirmation; the identity and selected rows are fixed.
pub struct BatchRetryReview {
    workspace: DirectoryAnchor,
    fingerprint: String,
    rows: Vec<usize>,
    previous: Option<BatchSharingChoice>,
    choice: BatchSharingChoice,
    preferences: SourcePreferences,
}

impl BatchRetryReview {
    pub fn rows(&self) -> &[usize] {
        &self.rows
    }

    pub fn choice(&self) -> BatchSharingChoice {
        self.choice
    }

    pub fn set_sharing_choice(&mut self, choice: BatchSharingChoice) {
        self.choice = choice;
    }

    pub(crate) fn preferences(&self) -> &SourcePreferences {
        &self.preferences
    }

    pub(super) fn verify_identity(&self, folder: &Path, fingerprint: &str) -> io::Result<()> {
        if fingerprint != self.fingerprint {
            return Err(changed_review());
        }
        self.workspace.verify_current()?;
        self.workspace.verify_path(folder)
    }
}

pub(crate) fn review_retry(
    run: &RunView<'_>,
    fingerprint: &str,
    paths: DownloadPaths<'_>,
    mut rows: Vec<usize>,
    preferences: &SourcePreferences,
) -> io::Result<BatchRetryReview> {
    let folder: PathBuf = paths.workspace.components().collect();
    let workspace = DirectoryAnchor::open(&folder)?;
    verify_snapshot(&workspace, fingerprint)?;
    let previous = read_at(&workspace, fingerprint)?;
    rows.sort_unstable();
    if rows.is_empty()
        || rows.windows(2).any(|pair| pair[0] == pair[1])
        || rows.iter().any(|&row| row == 0 || row > run.len())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose distinct rows in the reviewed batch",
        ));
    }
    // Review only consumes the selected ordinals. Recheck their files even
    // when a receipt says verified, since an original or Handoff file can
    // disappear or be restored. Admission still checks full status under lock.
    let status = super::inspect_status(run, fingerprint, paths, |number| {
        rows.binary_search(&number).is_ok()
    })?;
    if super::unfinished_rows(&status, &rows)? != rows {
        return Err(changed_review());
    }
    workspace.verify_current()?;
    Ok(BatchRetryReview {
        workspace,
        fingerprint: fingerprint.to_owned(),
        rows,
        previous,
        choice: previous.unwrap_or(BatchSharingChoice::DownloadOnly),
        preferences: preferences.clone(),
    })
}

pub(super) fn admit_retry(
    workspace: &Workspace,
    run: &RunView<'_>,
    fingerprint: &str,
    output: Option<&Path>,
    review: &BatchRetryReview,
) -> io::Result<()> {
    review.verify_identity(workspace.root.path(), fingerprint)?;
    workspace.verify_root()?;
    verify_snapshot(&workspace.root, fingerprint)?;
    if read_at(&workspace.root, fingerprint)? != review.previous
        || unfinished_retry_rows(
            run,
            fingerprint,
            DownloadPaths {
                workspace: workspace.root.path(),
                output,
            },
            &review.rows,
        )? != review.rows
    {
        return Err(changed_review());
    }
    write_choice(workspace, fingerprint, review.previous, review.choice)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ChoiceRecord {
    schema_version: u8,
    plan_sha256: String,
    choice: BatchSharingChoice,
}

pub(crate) fn read(folder: &Path, fingerprint: &str) -> io::Result<Option<BatchSharingChoice>> {
    let root = DirectoryAnchor::open(folder)?;
    recovery::verify_plan(&root, fingerprint)?;
    read_at(&root, fingerprint)
}

fn read_at(root: &DirectoryAnchor, fingerprint: &str) -> io::Result<Option<BatchSharingChoice>> {
    let file = match root.open_child_file(NAME.as_ref()) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            root.verify_current()?;
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(invalid_choice());
    }
    let record: ChoiceRecord = serde_json::from_slice(&bytes).map_err(|_| invalid_choice())?;
    if record.schema_version != 1 || record.plan_sha256 != fingerprint {
        return Err(invalid_choice());
    }
    root.verify_current()?;
    Ok(Some(record.choice))
}

/// Called only while the executor owns the workspace run lock, before any
/// transfer or attempt report. A fresh draft must not broaden a saved run's
/// permission: changing an existing choice requires reviewed recovery.
pub(super) fn record_start(
    workspace: &Workspace,
    fingerprint: &str,
    choice: BatchSharingChoice,
) -> io::Result<()> {
    workspace.verify_root()?;
    verify_snapshot(&workspace.root, fingerprint)?;
    let previous = read_at(&workspace.root, fingerprint)?;
    if (workspace.started_before && choice == BatchSharingChoice::ShareVerified)
        || previous.is_some_and(|previous| previous != choice)
    {
        return Err(io::Error::other(
            "Open the saved batch and review recovery before changing its sharing choice.",
        ));
    }
    write_choice(workspace, fingerprint, previous, choice)
}

fn verify_snapshot(root: &DirectoryAnchor, fingerprint: &str) -> io::Result<()> {
    let snapshot = workspace_plan::open_snapshot(root)?.ok_or_else(invalid_choice)?;
    workspace_plan::verify_fingerprint(snapshot, fingerprint)
}

/// The run lock serializes Fetcher writers; retain unrelated or invalid files
/// instead of treating their path as permission to overwrite.
fn write_choice(
    workspace: &Workspace,
    fingerprint: &str,
    previous: Option<BatchSharingChoice>,
    choice: BatchSharingChoice,
) -> io::Result<()> {
    workspace.verify_root()?;
    if read_at(&workspace.root, fingerprint)? != previous {
        return Err(changed_review());
    }
    if previous == Some(choice) {
        return Ok(());
    }
    let record = ChoiceRecord {
        schema_version: 1,
        plan_sha256: fingerprint.to_owned(),
        choice,
    };
    let mut temporary = tempfile::NamedTempFile::new_in(&workspace.filesystem_root)?;
    serde_json::to_writer(temporary.as_file_mut(), &record).map_err(io::Error::other)?;
    temporary.write_all(b"\n")?;
    temporary.as_file().sync_all()?;
    workspace.verify_root()?;
    verify_snapshot(&workspace.root, fingerprint)?;
    if read_at(&workspace.root, fingerprint)? != previous {
        return Err(changed_review());
    }
    let target = workspace.filesystem_root.join(NAME);
    if previous.is_some() {
        temporary.persist(target)
    } else {
        temporary.persist_noclobber(target)
    }
    .map_err(|error| error.error)?;
    workspace.verify_root()?;
    #[cfg(unix)]
    File::open(workspace.root.path())?.sync_all()?;
    Ok(())
}

fn changed_review() -> io::Error {
    io::Error::other("The saved batch or sharing choice changed. Review recovery again.")
}

fn invalid_choice() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "The saved batch sharing choice does not match this reviewed run.",
    )
}
