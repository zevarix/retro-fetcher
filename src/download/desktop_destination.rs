//! Resolve clean desktop destinations and existing unpacked workspaces.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::directory::DirectoryAnchor;
use crate::run_plan::BorrowedPlan;

pub(super) const STATE: &str = ".retro-fetcher";

pub(crate) struct DesktopDestination {
    pub(crate) workspace: PathBuf,
    pub(crate) output: Option<PathBuf>,
}

/// Observe destination conflicts without creating folders, snapshots, or locks.
/// This is a point-in-time review, not an approval or proof of writable space.
/// Starting the run must still prepare and bind the current native destination.
pub(crate) fn check_download_destination(
    destination: &Path,
    current: BorrowedPlan<'_>,
    previous_fingerprint: Option<&str>,
) -> io::Result<()> {
    let destination: PathBuf = destination.components().collect();
    if destination.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose a download folder",
        ));
    }
    let root = match DirectoryAnchor::open(&destination) {
        Ok(root) => root,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let parent = destination
                .parent()
                .filter(|path| !path.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            let parent = DirectoryAnchor::open(parent).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!(
                        "The download folder's parent must exist and be a real directory. {error}"
                    ),
                )
            })?;
            return parent.verify_current();
        }
        Err(error) => return Err(error),
    };
    let state = destination.join(STATE);
    if super::metadata_if_present(&state)?.is_some() {
        let internal = DirectoryAnchor::open(&state)?;
        check_new_state_output(&root, &internal)?;
        super::workspace_plan::check_workspace_run(&internal, current, previous_fingerprint)?;
    } else {
        // A legacy workspace uses its original root. The same exact-match
        // reader used by approval rejects unrelated nonempty destinations.
        super::workspace_plan::check_workspace_run(&root, current, previous_fingerprint)?;
    }
    root.verify_current()
}

fn check_new_state_output(root: &DirectoryAnchor, internal: &DirectoryAnchor) -> io::Result<()> {
    if fs::read_dir(internal.path())?.next().transpose()?.is_none() {
        for entry in fs::read_dir(root.path())? {
            if entry?.file_name() != STATE {
                return Err(io::Error::other(
                    "Choose an empty download folder for a new run",
                ));
            }
        }
    }
    internal.verify_current()?;
    root.verify_current()
}

impl DesktopDestination {
    pub(crate) fn open(destination: &Path) -> io::Result<Self> {
        Self::resolve(destination, false)
    }

    pub(crate) fn prepare(destination: &Path) -> io::Result<Self> {
        Self::resolve(destination, true)
    }

    fn resolve(destination: &Path, create: bool) -> io::Result<Self> {
        let destination: PathBuf = destination.components().collect();
        if create {
            match fs::create_dir(&destination) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => {
                    return Err(io::Error::new(
                        error.kind(),
                        format!(
                            "Could not create the download folder. Its parent must exist and be writable. {error}"
                        ),
                    ));
                }
            }
        }
        let root = match DirectoryAnchor::open(&destination) {
            Ok(root) => root,
            Err(error) if !create && error.kind() == io::ErrorKind::NotFound => {
                return Ok(Self {
                    workspace: destination,
                    output: None,
                });
            }
            Err(error) => return Err(error),
        };
        let state = destination.join(STATE);
        let legacy = super::metadata_if_present(&destination.join("reviewed-plan.json"))?.is_some()
            || super::metadata_if_present(&destination.join("reviewed-plan.sha256"))?.is_some();
        let state_exists = super::metadata_if_present(&state)?.is_some();
        if !state_exists && (legacy || !create) {
            return Ok(Self {
                workspace: destination,
                output: None,
            });
        }
        if !state_exists {
            if fs::read_dir(root.path())?.next().transpose()?.is_some() {
                return Err(io::Error::other(
                    "Choose an empty download folder for a new run",
                ));
            }
            root.verify_current()?;
            match fs::create_dir(&state) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        let internal = DirectoryAnchor::open(&state)?;
        root.verify_current()?;
        if create {
            check_new_state_output(&root, &internal)?;
            hide(&internal)?;
        }
        Ok(Self {
            workspace: state,
            output: Some(destination),
        })
    }
}

#[cfg(windows)]
fn hide(internal: &DirectoryAnchor) -> io::Result<()> {
    use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};
    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, SetFileAttributesW};

    let path = internal.extended_path()?;
    let attributes = fs::symlink_metadata(&path)?.file_attributes();
    if attributes & FILE_ATTRIBUTE_HIDDEN == 0 {
        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        wide.push(0);
        internal.verify_path(&path)?;
        // The path is NUL-terminated and kept alive for this call.
        if unsafe { SetFileAttributesW(wide.as_ptr(), attributes | FILE_ATTRIBUTE_HIDDEN) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    internal.verify_path(&path)
}

#[cfg(not(windows))]
fn hide(internal: &DirectoryAnchor) -> io::Result<()> {
    internal.verify_current()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::Plan;
    use crate::run_plan::BatchPlan;

    fn catalog(name: &str) -> Plan {
        Plan::from_dat(
            format!(
                "<datafile><header><name>{name}</name></header><game name='Owned'><rom name='owned.bin' size='3' md5='900150983cd24fb0d6963f7d28e17f72'/></game></datafile>",
            )
            .as_bytes(),
        )
        .unwrap()
    }

    fn batch(name: &str) -> Vec<BatchPlan> {
        vec![BatchPlan {
            plan: catalog(name),
            region: None,
        }]
    }

    #[test]
    fn destination_review_is_read_only_for_new_and_empty_folders() -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let plans = batch("Reviewed");
        let missing = owned.path().join("new");
        check_download_destination(&missing, BorrowedPlan::Batch(&plans), None)?;
        assert!(!missing.exists());
        fs::create_dir(&missing)?;
        check_download_destination(&missing, BorrowedPlan::Batch(&plans), None)?;
        assert_eq!(fs::read_dir(&missing)?.count(), 0);
        fs::create_dir(missing.join(STATE))?;
        check_download_destination(&missing, BorrowedPlan::Batch(&plans), None)?;
        assert_eq!(fs::read_dir(missing.join(STATE))?.count(), 0);
        assert_eq!(fs::read_dir(&missing)?.count(), 1);
        Ok(())
    }

    #[test]
    fn destination_review_rejects_unrelated_targets_without_changes() -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let plans = batch("Reviewed");
        let occupied = owned.path().join("occupied");
        fs::create_dir(&occupied)?;
        fs::write(occupied.join("sentinel"), b"keep existing data")?;
        let file = owned.path().join("file");
        fs::write(&file, b"keep existing file")?;
        let missing_parent = owned.path().join("missing-parent").join("new");
        for (name, destination) in [
            ("occupied directory", occupied.as_path()),
            ("regular file", file.as_path()),
            ("missing parent", missing_parent.as_path()),
            ("empty path", Path::new("")),
        ] {
            assert!(
                check_download_destination(destination, BorrowedPlan::Batch(&plans), None).is_err(),
                "{name}",
            );
        }
        // An empty app-state directory cannot make unrelated visible files
        // into a reviewed destination for a new run.
        fs::create_dir(occupied.join(STATE))?;
        assert!(check_download_destination(&occupied, BorrowedPlan::Batch(&plans), None).is_err());
        assert_eq!(fs::read(occupied.join("sentinel"))?, b"keep existing data");
        assert_eq!(fs::read(&file)?, b"keep existing file");
        assert!(!owned.path().join("missing-parent").exists());
        assert_eq!(fs::read_dir(occupied.join(STATE))?.count(), 0);
        Ok(())
    }

    #[test]
    fn destination_review_requires_the_exact_saved_batch() -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let destination = owned.path().join("download");
        let plans = batch("Reviewed");
        let layout = DesktopDestination::prepare(&destination)?;
        let saved = super::super::workspace_plan::approve_workspace_run(
            &layout.workspace,
            BorrowedPlan::Batch(&plans),
            None,
        )?
        .expect("batch approval has a saved definition");
        let before = fs::read(&saved.path)?;
        check_download_destination(&destination, BorrowedPlan::Batch(&plans), None)?;
        let different = batch("Different");
        assert!(
            check_download_destination(&destination, BorrowedPlan::Batch(&different), None)
                .is_err()
        );
        assert_eq!(fs::read(&saved.path)?, before);
        assert_eq!(fs::read_dir(&layout.workspace)?.count(), 1);
        assert_eq!(fs::read_dir(&destination)?.count(), 1);
        Ok(())
    }

    #[test]
    fn destination_approval_rechecks_changes_after_a_successful_preview() -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let plans = batch("Reviewed");
        for existing_state in [false, true] {
            let destination = owned.path().join(format!("download-{existing_state}"));
            fs::create_dir(&destination)?;
            if existing_state {
                fs::create_dir(destination.join(STATE))?;
            }
            check_download_destination(&destination, BorrowedPlan::Batch(&plans), None)?;
            fs::write(destination.join("sentinel"), b"arrived after review")?;
            assert!(DesktopDestination::prepare(&destination).is_err());
            assert_eq!(
                fs::read(destination.join("sentinel"))?,
                b"arrived after review"
            );
            assert_eq!(destination.join(STATE).exists(), existing_state);
            if existing_state {
                assert_eq!(fs::read_dir(destination.join(STATE))?.count(), 0);
            }
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn destination_review_rejects_directory_links_without_following_them() -> io::Result<()> {
        use std::os::unix::fs::symlink;

        let owned = tempfile::tempdir()?;
        let real = owned.path().join("real");
        fs::create_dir(&real)?;
        let linked = owned.path().join("linked");
        symlink(&real, &linked)?;
        let plans = batch("Reviewed");
        for destination in [&linked, &linked.join("new")] {
            assert!(
                check_download_destination(destination, BorrowedPlan::Batch(&plans), None).is_err()
            );
        }
        let destination = owned.path().join("download");
        fs::create_dir(&destination)?;
        symlink(&real, destination.join(STATE))?;
        assert!(
            check_download_destination(&destination, BorrowedPlan::Batch(&plans), None).is_err()
        );
        assert_eq!(fs::read_dir(&real)?.count(), 0);
        Ok(())
    }
}
