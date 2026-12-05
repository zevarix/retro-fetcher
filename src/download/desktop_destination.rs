//! Resolve clean desktop destinations and existing unpacked workspaces.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::directory::DirectoryAnchor;

pub(super) const STATE: &str = ".retro-fetcher";

pub(crate) struct DesktopDestination {
    pub(crate) workspace: PathBuf,
    pub(crate) output: Option<PathBuf>,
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
