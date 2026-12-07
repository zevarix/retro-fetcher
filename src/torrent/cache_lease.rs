//! Proof that cache cleanup cannot strand an older native sharing reader.
//!
//! These guards retain the existing manager lock. They add no persistent state
//! format or job system. An unknown live manager is never treated as compatible.

use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};

use tokio_util::sync::CancellationToken;

use super::seed_jobs::SeedJobStore;
use crate::directory::DirectoryAnchor;

#[derive(Clone)]
pub struct TorrentCacheLease(Arc<ManagerLease>);

struct ManagerLease {
    root: DirectoryAnchor,
    lock: File,
    published_readers: bool,
    admission: Mutex<Admission>,
}

#[derive(Default)]
struct Admission {
    readers: HashMap<String, Weak<super::seed::UploadReaderLease>>,
    cleanups: HashMap<String, Weak<Cleanup>>,
}

pub(crate) struct CacheReadGuard(Arc<Cleanup>);

struct Cleanup {
    lease: TorrentCacheLease,
    upload: Option<UploadGuard>,
    directory: Option<DirectoryAnchor>,
    hash_path: std::path::PathBuf,
    finished: CancellationToken,
}

enum UploadGuard {
    Exclusive(File),
    Current(Arc<super::seed::UploadReaderLease>),
}

enum ReaderAdmission<T> {
    Opened(T),
    Waiting(CancellationToken),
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
            admission: Mutex::new(Admission::default()),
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
        let mut admission = self
            .0
            .admission
            .lock()
            .map_err(|_| io::Error::other("Sharing reader ownership is unavailable"))?;
        admission
            .cleanups
            .retain(|_, cleanup| cleanup.strong_count() != 0);
        if admission.cleanups.contains_key(hash) {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Another current cleanup is checking this torrent; cache retained",
            ));
        }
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
                        let reader = admission
                            .readers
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
        let guard = CacheReadGuard(Arc::new(Cleanup {
            lease: self.clone(),
            upload,
            directory,
            hash_path: path,
            finished: CancellationToken::new(),
        }));
        guard.verify()?;
        admission
            .cleanups
            .insert(hash.to_owned(), Arc::downgrade(&guard.0));
        Ok(guard)
    }

    #[cfg(test)]
    pub(super) fn register_reader(
        &self,
        hash: &str,
        reader: &Arc<super::seed::UploadReaderLease>,
    ) -> io::Result<()> {
        let mut admission = self
            .0
            .admission
            .lock()
            .map_err(|_| io::Error::other("Sharing reader ownership is unavailable"))?;
        self.record_reader(&mut admission, hash, reader)
    }

    fn record_reader(
        &self,
        admission: &mut Admission,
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
        admission
            .readers
            .retain(|_, reader| reader.strong_count() != 0);
        admission
            .readers
            .insert(hash.to_owned(), Arc::downgrade(reader));
        Ok(())
    }

    /// Only a live cleanup owned by this manager can defer seed admission.
    /// Native locks held by other callers retain their existing fail-closed
    /// behavior. No manager mutex is held while waiting or checking payloads.
    pub(super) async fn admit_reader<T>(
        &self,
        hash: &str,
        cancelled: &CancellationToken,
        open: impl FnOnce() -> io::Result<(T, Arc<super::seed::UploadReaderLease>)>,
    ) -> io::Result<T> {
        self.admit(hash, cancelled, || {
            open().map(|(value, reader)| (value, Some(reader)))
        })
        .await
    }

    pub(super) async fn admit_metadata<T>(
        &self,
        hash: &str,
        cancelled: &CancellationToken,
        action: impl FnOnce() -> io::Result<T>,
    ) -> io::Result<T> {
        self.admit(hash, cancelled, || action().map(|value| (value, None)))
            .await
    }

    async fn admit<T>(
        &self,
        hash: &str,
        cancelled: &CancellationToken,
        open: impl FnOnce() -> io::Result<(T, Option<Arc<super::seed::UploadReaderLease>>)>,
    ) -> io::Result<T> {
        let mut open = Some(open);
        loop {
            if cancelled.is_cancelled() {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Torrent sharing Settings changed",
                ));
            }
            match self.try_admit(hash, &mut open)? {
                ReaderAdmission::Opened(value) => return Ok(value),
                ReaderAdmission::Waiting(finished) => {
                    tokio::select! {
                        biased;
                        () = cancelled.cancelled() => {},
                        () = finished.cancelled() => {},
                    }
                }
            }
        }
    }

    fn try_admit<T, F>(&self, hash: &str, open: &mut Option<F>) -> io::Result<ReaderAdmission<T>>
    where
        F: FnOnce() -> io::Result<(T, Option<Arc<super::seed::UploadReaderLease>>)>,
    {
        self.verify()?;
        let mut admission = self
            .0
            .admission
            .lock()
            .map_err(|_| io::Error::other("Sharing reader ownership is unavailable"))?;
        if let Some(cleanup) = admission.cleanups.get(hash).and_then(Weak::upgrade) {
            cleanup.verify()?;
            return Ok(ReaderAdmission::Waiting(cleanup.finished.clone()));
        }
        // Hold admission only across native ledger acquisition and registration
        // of that exact live lock. Qualification and async work happen outside.
        let open = open
            .take()
            .ok_or_else(|| io::Error::other("Sharing admission was already consumed"))?;
        let (value, reader) = open()?;
        if let Some(reader) = reader {
            self.record_reader(&mut admission, hash, &reader)?;
        }
        Ok(ReaderAdmission::Opened(value))
    }
}

impl CacheReadGuard {
    pub(crate) fn verify(&self) -> io::Result<()> {
        self.0.verify()
    }
}

impl Cleanup {
    fn verify(&self) -> io::Result<()> {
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

impl Drop for Cleanup {
    fn drop(&mut self) {
        // A waiter must not wake until this cleanup has released its own native
        // upload guard. Observers retain only the cancellation token.
        self.upload = None;
        self.finished.cancel();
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
