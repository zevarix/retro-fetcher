//! Proof that cache cleanup cannot strand an older native sharing reader.
//!
//! These guards retain the existing manager lock. They add no persistent state
//! format or job system. An unknown live manager is never treated as compatible.

use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};

use super::seed_jobs::SeedJobStore;
use crate::directory::DirectoryAnchor;

#[derive(Clone)]
pub struct TorrentCacheLease(Arc<ManagerLease>);

struct ManagerLease {
    root: DirectoryAnchor,
    lock: File,
    published_readers: bool,
    readers: Mutex<HashMap<String, Weak<super::seed::UploadReaderLease>>>,
}

pub(crate) struct CacheReadGuard {
    lease: TorrentCacheLease,
    upload: Option<UploadGuard>,
    directory: Option<DirectoryAnchor>,
    hash_path: std::path::PathBuf,
}

enum UploadGuard {
    Exclusive(File),
    Current(Arc<super::seed::UploadReaderLease>),
}

impl TorrentCacheLease {
    pub(super) fn from_manager(
        root: &Path,
        lock: File,
        published_readers: bool,
    ) -> io::Result<Self> {
        let lease = Self(Arc::new(ManagerLease {
            root: DirectoryAnchor::open(root)?,
            lock,
            published_readers,
            readers: Mutex::new(HashMap::new()),
        }));
        lease.verify()?;
        Ok(lease)
    }

    pub(crate) fn inspect_exclusive(root: &Path) -> io::Result<Option<Self>> {
        let store = match SeedJobStore::open_existing(root) {
            Ok(store) => store,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        store
            .claim_existing_manager()?
            .map(|lock| Self::from_manager(root, lock, false))
            .transpose()
    }

    pub(crate) fn exclusive(root: &Path) -> io::Result<Self> {
        let store = SeedJobStore::open(root).map_err(io::Error::other)?;
        Self::from_manager(root, store.claim_manager()?, false)
    }

    pub(crate) fn verify_root(&self, root: &Path) -> io::Result<()> {
        self.0.root.verify_path(root)?;
        self.verify()
    }

    fn verify(&self) -> io::Result<()> {
        self.0.root.verify_current()?;
        let held = same_file::Handle::from_file(self.0.lock.try_clone()?)?;
        let current = same_file::Handle::from_path(self.0.root.path().join("sharing.lock"))?;
        if held != current {
            return Err(io::Error::other(
                "The sharing manager lock changed; cache retained",
            ));
        }
        Ok(())
    }

    pub(crate) fn guard(&self, hash: &str) -> io::Result<CacheReadGuard> {
        self.verify()?;
        let path = self.0.root.path().join(hash);
        let directory = match DirectoryAnchor::open(&path) {
            Ok(directory) => Some(directory),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let upload = if let Some(directory) = &directory {
            Some(
                match super::seed::open_cache_reader_lock(directory.path()) {
                    Ok(file) => UploadGuard::Exclusive(file),
                    Err(error)
                        if error.kind() == io::ErrorKind::WouldBlock
                            && self.0.published_readers =>
                    {
                        let reader = self
                            .0
                            .readers
                            .lock()
                            .map_err(|_| {
                                io::Error::other("Sharing reader ownership is unavailable")
                            })?
                            .get(hash)
                            .and_then(Weak::upgrade)
                            .ok_or(error)?;
                        reader.verify_path(directory.path())?;
                        UploadGuard::Current(reader)
                    }
                    Err(error) => return Err(error),
                },
            )
        } else {
            None
        };
        let guard = CacheReadGuard {
            lease: self.clone(),
            upload,
            directory,
            hash_path: path,
        };
        guard.verify()?;
        Ok(guard)
    }

    pub(super) fn register_reader(
        &self,
        hash: &str,
        reader: &Arc<super::seed::UploadReaderLease>,
    ) -> io::Result<()> {
        self.verify()?;
        if !self.0.published_readers {
            return Err(io::Error::other(
                "This manager lease cannot attest to active readers",
            ));
        }
        reader.verify_path(&self.0.root.path().join(hash))?;
        let mut readers = self
            .0
            .readers
            .lock()
            .map_err(|_| io::Error::other("Sharing reader ownership is unavailable"))?;
        readers.retain(|_, reader| reader.strong_count() != 0);
        readers.insert(hash.to_owned(), Arc::downgrade(reader));
        Ok(())
    }
}

impl CacheReadGuard {
    pub(crate) fn verify(&self) -> io::Result<()> {
        self.lease.verify()?;
        if let Some(directory) = &self.directory {
            directory.verify_current()?;
        } else if self.hash_path.try_exists()? {
            return Err(io::Error::other(
                "Sharing reader state changed; review cache cleanup again",
            ));
        }
        if let (Some(upload), Some(directory)) = (&self.upload, &self.directory) {
            match upload {
                UploadGuard::Exclusive(file) => {
                    if same_file::Handle::from_file(file.try_clone()?)?
                        != same_file::Handle::from_path(directory.path().join("upload.lock"))?
                    {
                        return Err(io::Error::other(
                            "The sharing reader lock changed; cache retained",
                        ));
                    }
                }
                UploadGuard::Current(reader) => reader.verify_path(directory.path())?,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, OpenOptions};

    #[test]
    fn current_reader_lease_keeps_the_original_manager_lock_until_last_clone_drops()
    -> anyhow::Result<()> {
        let temporary = tempfile::tempdir()?;
        let root = temporary.path().join("sharing");
        let store = SeedJobStore::open(&root)?;
        let manager = TorrentCacheLease::from_manager(&root, store.claim_manager()?, true)?;
        let observer = manager.clone();
        drop(manager);
        observer.verify()?;
        assert!(store.claim_manager().is_err());
        drop(observer);
        assert!(store.claim_manager().is_ok());
        Ok(())
    }

    #[test]
    fn an_unregistered_upload_reader_is_excluded_by_its_actual_lock() -> anyhow::Result<()> {
        let temporary = tempfile::tempdir()?;
        let root = temporary.path().join("sharing");
        let store = SeedJobStore::open(&root)?;
        let manager = TorrentCacheLease::from_manager(&root, store.claim_manager()?, true)?;
        let hash = "b".repeat(40);
        let directory = root.join(&hash);
        fs::create_dir(&directory)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
        }
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let reader = options.open(directory.join("upload.lock"))?;
        reader.try_lock()?;
        assert!(manager.guard(&hash).is_err());
        drop(reader);
        let held = manager.guard(&hash)?;
        assert!(super::super::seed::open_cache_reader_lock(&directory).is_err());
        held.verify()?;
        drop(held);
        assert!(super::super::seed::open_cache_reader_lock(&directory).is_ok());
        Ok(())
    }
}
