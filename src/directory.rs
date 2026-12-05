use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use same_file::Handle;

/// Holds the directory and confirms the path still reaches it before writes.
pub(crate) struct DirectoryAnchor {
    path: PathBuf,
    held: Handle,
}

impl DirectoryAnchor {
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        let held = open_directory(path)?;
        Ok(Self {
            path: path.to_owned(),
            held,
        })
    }

    pub(crate) fn reopen(&self) -> io::Result<Self> {
        let reopened = Self::open(&self.path)?;
        if reopened.held != self.held {
            return Err(self.changed());
        }
        Ok(reopened)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    #[cfg(windows)]
    pub(crate) fn extended_path(&self) -> io::Result<PathBuf> {
        // Native persistence calls need the extended path syntax for long names.
        let path = self.path.canonicalize()?;
        self.verify_path(&path)?;
        Ok(path)
    }

    pub(crate) fn verify_current(&self) -> io::Result<()> {
        self.verify_path(&self.path)
    }

    pub(crate) fn verify_path(&self, path: &Path) -> io::Result<()> {
        if open_directory(path)? != self.held {
            return Err(self.changed());
        }
        Ok(())
    }

    fn changed(&self) -> io::Error {
        io::Error::other(format!(
            "The workspace directory {:?} changed during the operation",
            self.path
        ))
    }
}

fn open_directory(path: &Path) -> io::Result<Handle> {
    require_directory(&fs::symlink_metadata(path)?, path)?;
    let file = directory_file(path)?;
    require_directory(&file.metadata()?, path)?;
    Handle::from_file(file)
}

fn require_directory(metadata: &fs::Metadata, path: &Path) -> io::Result<()> {
    if !metadata.is_dir() || is_link(metadata) {
        return Err(io::Error::other(format!(
            "Choose a real directory at {path:?}"
        )));
    }
    Ok(())
}

#[cfg(windows)]
fn directory_file(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_SHARE_READ_WRITE: u32 = 0x3;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

    // Hold the directory without FILE_SHARE_DELETE so it cannot be replaced.
    fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

#[cfg(not(windows))]
fn directory_file(path: &Path) -> io::Result<File> {
    File::open(path)
}

#[cfg(windows)]
pub(crate) fn is_link(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
pub(crate) fn is_link(metadata: &fs::Metadata) -> bool {
    metadata.is_symlink()
}
