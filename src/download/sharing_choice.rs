//! Local sharing intent, bound to the exact approved batch rather than a portable plan.

#[cfg(unix)]
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::directory::DirectoryAnchor;

use super::{Workspace, recovery, workspace_plan};

const NAME: &str = "sharing-choice.json";
const MAX_BYTES: u64 = 512;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BatchSharingChoice {
    DownloadOnly,
    ShareVerified,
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
    let snapshot = workspace_plan::open_snapshot(&workspace.root)?.ok_or_else(invalid_choice)?;
    workspace_plan::verify_fingerprint(snapshot, fingerprint)?;
    let previous = read_at(&workspace.root, fingerprint)?;
    if (workspace.started_before && choice == BatchSharingChoice::ShareVerified)
        || previous.is_some_and(|previous| previous != choice)
    {
        return Err(io::Error::other(
            "Open the saved batch and review recovery before changing its sharing choice.",
        ));
    }
    if previous.is_some() {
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
    temporary
        .persist_noclobber(workspace.filesystem_root.join(NAME))
        .map_err(|error| error.error)?;
    workspace.verify_root()?;
    #[cfg(unix)]
    File::open(workspace.root.path())?.sync_all()?;
    Ok(())
}

fn invalid_choice() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "The saved batch sharing choice does not match this reviewed run.",
    )
}
