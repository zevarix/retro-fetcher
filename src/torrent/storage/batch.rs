//! Route one rqbit job to the existing per-member workspace checkpoints.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Mutex, MutexGuard};

use super::*;

// Three concurrent jobs must fit within macOS's desktop file descriptor limit.
const OPEN_MEMBERS: usize = 12;

pub(in crate::torrent) struct BatchStaging {
    cache: DirectoryAnchor,
    geometry: Geometry,
    hash: String,
    members: BTreeMap<usize, (TorrentFile, Arc<Layout>)>,
    state: Mutex<OpenMembers>,
}

#[derive(Default)]
struct OpenMembers {
    recent: VecDeque<Staging>,
    closed: bool,
}

impl BatchStaging {
    pub(in crate::torrent) fn new(
        cache: &DirectoryAnchor,
        listing: &ListOnlyResponse,
    ) -> io::Result<Self> {
        let held = DirectoryAnchor::open(cache.path())?;
        cache.verify_path(held.path())?;
        Ok(Self {
            cache: held,
            geometry: Geometry::new(listing)?,
            hash: listing.info_hash.as_string(),
            members: BTreeMap::new(),
            state: Mutex::default(),
        })
    }

    pub(in crate::torrent) fn admit(&mut self, file: &TorrentFile) -> io::Result<()> {
        let layout = Arc::new(Layout::from_geometry(file, &self.geometry)?);
        // Isolate a bad checkpoint before starting the shared engine job.
        let staged = Staging::open_with_layout(&self.cache, file, layout.clone())?;
        drop(staged);
        self.members.insert(file.index, (file.clone(), layout));
        Ok(())
    }

    pub(in crate::torrent) fn factory(self: &Arc<Self>) -> BoxStorageFactory {
        BatchFactory(self.clone()).boxed()
    }

    fn lock(&self) -> io::Result<MutexGuard<'_, OpenMembers>> {
        self.state
            .lock()
            .map_err(|_| io::Error::other("Torrent storage lock poisoned"))
    }

    pub(in crate::torrent) fn sync(&self) -> io::Result<()> {
        let mut state = self.lock()?;
        state.closed = true;
        let mut result = Ok(());
        for staged in state.recent.drain(..) {
            if let Err(error) = staged.flush() {
                result = Err(error);
            }
        }
        result
    }

    pub(in crate::torrent) fn complete(
        &self,
        file: &TorrentFile,
        metainfo: Option<Bytes>,
    ) -> io::Result<VerifiedTorrentMember> {
        let mut guard = self.lock()?;
        let staged = self.open(&mut guard, file.index)?;
        staged.flush()?;
        // Windows positional I/O updates the underlying file cursor. Give the
        // verifier its own open description and confirm it is the held file.
        let reader = open_cache_file(
            &staged.directory.path().join("member.partial"),
            false,
            false,
        )?;
        if reader.metadata()?.len() != file.size
            || Handle::from_file(reader.try_clone()?)?
                != Handle::from_file(staged.files.member.try_clone()?)?
        {
            return Err(invalid("Torrent staging changed before verification"));
        }
        staged.directory.verify_current()?;
        Ok(VerifiedTorrentMember {
            file: reader,
            verification: staged.layout.member_verification(),
            metainfo,
        })
    }

    fn open<'a>(&self, state: &'a mut OpenMembers, index: usize) -> io::Result<&'a Staging> {
        if state.closed {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Torrent staging closed",
            ));
        }
        if let Some(position) = state
            .recent
            .iter()
            .position(|staged| staged.layout.selected == index)
            && let Some(staged) = state.recent.remove(position)
        {
            state.recent.push_back(staged);
        } else {
            if state.recent.len() == OPEN_MEMBERS {
                // A failed sync leaves the checkpoint available for a later retry.
                if let Some(oldest) = state.recent.front() {
                    oldest.flush()?;
                }
                state.recent.pop_front();
            }
            let (file, layout) = self
                .members
                .get(&index)
                .ok_or_else(|| invalid("Requested an unapproved torrent checkpoint"))?;
            state.recent.push_back(Staging::open_with_layout(
                &self.cache,
                file,
                layout.clone(),
            )?);
        }
        state
            .recent
            .back()
            .ok_or_else(|| invalid("Could not open torrent checkpoint"))
    }

    fn location(&self, index: usize, offset: u64, len: usize) -> io::Result<(usize, bool, u64)> {
        if let Some((_, layout)) = self.members.get(&index) {
            let (member, position) = layout.location(index, offset, len)?;
            return Ok((index, member, position));
        }
        // Only a selected file on either side can cover a piece of this file.
        // Prefer the same owner for reads and writes so a fragment is stored once.
        let before = self.members.range(..index).next_back();
        let after = self.members.range(index..).next();
        for (owner, (_, layout)) in before.into_iter().chain(after) {
            if let Ok((member, position)) = layout.location(index, offset, len) {
                return Ok((*owner, member, position));
            }
        }
        Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "Torrent storage range is outside the selected pieces",
        ))
    }

    fn access<T>(
        &self,
        index: usize,
        offset: u64,
        len: usize,
        operate: impl FnOnce(&File, u64) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        let (owner, member, position) = self.location(index, offset, len)?;
        let mut state = self.lock()?;
        let checkpoint = self.open(&mut state, owner)?;
        operate(
            if member {
                &checkpoint.files.member
            } else {
                &checkpoint.files.boundary
            },
            position,
        )
    }
}

#[derive(Clone)]
struct BatchFactory(Arc<BatchStaging>);

impl StorageFactory for BatchFactory {
    type Storage = BatchStorage;

    fn create(
        &self,
        shared: &ManagedTorrentShared,
        _: &TorrentMetadata,
    ) -> anyhow::Result<Self::Storage> {
        if shared.info_hash.as_string() != self.0.hash {
            return Err(invalid("The torrent engine selected a different info hash").into());
        }
        Ok(BatchStorage(RwLock::new(Some(self.0.clone()))))
    }

    fn clone_box(&self) -> BoxStorageFactory {
        self.clone().boxed()
    }
}

struct BatchStorage(RwLock<Option<Arc<BatchStaging>>>);

impl BatchStorage {
    fn with<T>(
        &self,
        use_staging: impl FnOnce(&BatchStaging) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        let staging = self
            .0
            .read()
            .map_err(|_| io::Error::other("Torrent storage lock poisoned"))?;
        let staging = staging
            .as_ref()
            .ok_or_else(|| io::Error::other("Torrent storage paused"))?;
        use_staging(staging)
    }
}

impl TorrentStorage for BatchStorage {
    fn init(&mut self, _: &ManagedTorrentShared, _: &TorrentMetadata) -> anyhow::Result<()> {
        Ok(())
    }

    fn pread_exact(&self, index: usize, offset: u64, bytes: &mut [u8]) -> anyhow::Result<()> {
        self.with(|staging| {
            staging.access(index, offset, bytes.len(), |file, offset| {
                file.pread_exact(offset, bytes)
            })
        })
    }

    fn pwrite_all(&self, index: usize, offset: u64, bytes: &[u8]) -> anyhow::Result<()> {
        self.with(|staging| {
            staging.access(index, offset, bytes.len(), |file, offset| {
                file.pwrite_all(offset, bytes)
            })
        })
    }

    fn remove_file(&self, _: usize, _: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn remove_directory_if_empty(&self, _: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn ensure_file_length(&self, index: usize, length: u64) -> anyhow::Result<()> {
        self.with(|staging| {
            if staging
                .members
                .get(&index)
                .is_none_or(|(file, _)| file.size != length)
            {
                return Err(
                    invalid("Torrent requested allocation outside the reviewed files").into(),
                );
            }
            Ok(())
        })
    }

    fn take(&self) -> anyhow::Result<Box<dyn TorrentStorage>> {
        let storage = self
            .0
            .write()
            .map_err(|_| io::Error::other("Torrent storage lock poisoned"))?
            .take()
            .ok_or_else(|| io::Error::other("Torrent storage already paused"))?;
        Ok(Box::new(Self(RwLock::new(Some(storage)))))
    }
}
