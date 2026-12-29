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

    /// Open one ordinary file immediately beneath this held directory.
    pub(crate) fn open_child_file(&self, name: &std::ffi::OsStr) -> io::Result<File> {
        self.open_child(name, false)
    }

    /// Deny concurrent writes and renames during Windows copy verification.
    /// Other readers (e.g. the live workspace journal) keep default sharing.
    pub(crate) fn open_checked_file(&self, name: &std::ffi::OsStr) -> io::Result<File> {
        self.open_child(name, true)
    }

    fn open_child(&self, name: &std::ffi::OsStr, checked: bool) -> io::Result<File> {
        #[cfg(not(windows))]
        let _ = checked;
        let mut components = Path::new(name).components();
        if !matches!(components.next(), Some(std::path::Component::Normal(_)))
            || components.next().is_some()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected one file name",
            ));
        }
        let path = self.path.join(name);
        self.verify_current()?;
        let before = fs::symlink_metadata(&path)?;
        require_file(&before, &path)?;
        #[cfg(unix)]
        let file = {
            use rustix::fs::{Mode, OFlags, openat};
            File::from(openat(
                self.held.as_file(),
                name,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            )?)
        };
        #[cfg(windows)]
        let file = {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
            let mut options = fs::OpenOptions::new();
            if checked {
                options.share_mode(windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ);
            }
            options
                .read(true)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(&path)?
        };
        require_file(&file.metadata()?, &path)?;
        self.verify_current()?;
        Ok(file)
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

fn require_file(metadata: &fs::Metadata, path: &Path) -> io::Result<()> {
    if !metadata.is_file() || is_link(metadata) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Choose an ordinary file at {path:?}"),
        ));
    }
    Ok(())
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

fn check_leaf(name: &str) -> io::Result<()> {
    if name.is_empty() || matches!(name, "." | "..") || name.contains(['/', '\\', ':', '\0']) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected one path component",
        ));
    }
    Ok(())
}

impl DirectoryAnchor {
    /// Always claim a fresh child. Never adopt a pre-existing staging directory.
    pub(crate) fn create_subdir(&self, name: &str) -> io::Result<Self> {
        check_leaf(name)?;
        self.verify_current()?;
        #[cfg(unix)]
        rustix::fs::mkdirat(self.held.as_file(), name, rustix::fs::Mode::RWXU)?;
        #[cfg(windows)]
        fs::create_dir(self.extended_path()?.join(name))?;
        let child = Self::open(&self.path.join(name))?;
        self.verify_current()?;
        Ok(child)
    }

    pub(crate) fn create_file(&self, name: &str) -> io::Result<File> {
        check_leaf(name)?;
        self.verify_current()?;
        #[cfg(unix)]
        let file = {
            use rustix::fs::{Mode, OFlags, openat};
            File::from(openat(
                self.held.as_file(),
                name,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::RUSR | Mode::WUSR,
            )?)
        };
        #[cfg(windows)]
        let file = {
            use std::os::windows::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .share_mode(0)
                .open(self.extended_path()?.join(name))?
        };
        self.verify_current()?;
        Ok(file)
    }

    /// Commit the entire private staging directory as one no-replace operation.
    pub(crate) fn publish_staging(&self, stage: Self) -> io::Result<()> {
        self.verify_current()?;
        stage.verify_path(&self.path.join("staging"))?;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            use rustix::fs::{RenameFlags, renameat_with};
            let dir = self.held.as_file();
            renameat_with(dir, "staging", dir, "files", RenameFlags::NOREPLACE)?;
            stage.verify_path(&self.path.join("files"))?;
            dir.sync_all()?;
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{
                DELETE, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
                FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
            };
            let root = self.extended_path()?;
            let source = root.join("staging");
            // Keep identity pinned while exchanging the no-delete anchor for a
            // handle that can rename the directory. Refuse a replacement even
            // if another process moved the directory during that exchange.
            let held = Handle::from_path(&source)?;
            if held != stage.held {
                return Err(stage.changed());
            }
            drop(stage);
            let file = fs::OpenOptions::new()
                .access_mode(DELETE | FILE_READ_ATTRIBUTES)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(source)?;
            let rename = Handle::from_file(file)?;
            if rename != held {
                return Err(self.changed());
            }
            self.verify_path(&root)?;
            rename_exclusive(rename.as_file(), &root.join("files"))?;
            drop(rename);
            if open_directory(&root.join("files"))? != held {
                return Err(self.changed());
            }
        }
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Exclusive directory publication is unavailable",
        ));
        self.verify_current()
    }
}

#[cfg(windows)]
fn rename_exclusive(file: &File, destination: &Path) -> io::Result<()> {
    use std::mem::{offset_of, size_of, size_of_val};
    use std::os::windows::{ffi::OsStrExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_RENAME_INFO, FileRenameInfo, SetFileInformationByHandle,
    };

    let path: Vec<u16> = destination.as_os_str().encode_wide().collect();
    let name_bytes = u32::try_from(size_of_val(path.as_slice()))
        .map_err(|_| io::Error::other("Recovery path is too long"))?;
    let len = size_of::<FILE_RENAME_INFO>()
        .checked_add(name_bytes as usize)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| io::Error::other("Recovery path is too long"))?;
    // FILE_RENAME_INFO ends in a variable-length UTF-16 field. Use aligned
    // storage with room for the full destination and the trailing zero.
    let mut words = vec![0usize; (len as usize).div_ceil(size_of::<usize>())];
    let buffer = words.as_mut_ptr().cast::<u8>();
    // SAFETY: The allocation covers the header and path and has pointer
    // alignment. The zeroed flags forbid replacement, and a null root uses
    // the absolute path. Both the allocation and the handle outlive the call.
    let ok = unsafe {
        (*buffer.cast::<FILE_RENAME_INFO>()).FileNameLength = name_bytes;
        let name = buffer
            .add(offset_of!(FILE_RENAME_INFO, FileName))
            .cast::<u16>();
        std::ptr::copy_nonoverlapping(path.as_ptr(), name, path.len());
        SetFileInformationByHandle(file.as_raw_handle(), FileRenameInfo, buffer.cast(), len)
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
