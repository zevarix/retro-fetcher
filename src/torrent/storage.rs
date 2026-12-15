//! Store the reviewed member and its boundary pieces on fixed workspace handles.
//! Names and attributes from torrent metadata never become local cache paths.

use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use librqbit::storage::filesystem::OurFileExt;
use librqbit::storage::{BoxStorageFactory, StorageFactory, StorageFactoryExt, TorrentStorage};
use librqbit::{ListOnlyResponse, ManagedTorrentShared, TorrentMetadata};
use same_file::Handle;
use tokio_util::bytes::Bytes;

use crate::directory::{DirectoryAnchor, is_link};

pub(super) mod batch;

use super::{TorrentFile, TorrentMemberVerification, VerifiedTorrentMember, invalid};

pub(super) struct Staging {
    directory: DirectoryAnchor,
    layout: Arc<Layout>,
    files: Arc<StagingFiles>,
}

impl Staging {
    pub(super) fn open(
        cache: &DirectoryAnchor,
        file: &TorrentFile,
        listing: &ListOnlyResponse,
    ) -> io::Result<(Self, BoxStorageFactory)> {
        let layout = Arc::new(Layout::new(file, listing)?);
        let staging = Self::open_with_layout(cache, file, layout)?;
        let factory = Factory {
            layout: staging.layout.clone(),
            files: staging.files.clone(),
        }
        .boxed();
        Ok((staging, factory))
    }

    fn open_with_layout(
        cache: &DirectoryAnchor,
        file: &TorrentFile,
        layout: Arc<Layout>,
    ) -> io::Result<Self> {
        let directory = open_owned_directory(cache, file)?;
        let files = Arc::new(StagingFiles {
            member: open_partial(&directory, "member.partial", file.size)?,
            boundary: open_partial(&directory, "boundary.partial", layout.boundary_size())?,
            running: RwLock::new(true),
        });
        cache.verify_current()?;
        directory.verify_current()?;
        Ok(Self {
            directory,
            layout,
            files,
        })
    }

    pub(super) fn sync(&self) -> io::Result<()> {
        // A peer task may remain queued after the engine's shutdown wait.
        // Wait for in-flight writes and disable further access before syncing.
        *self
            .files
            .running
            .write()
            .map_err(|_| io::Error::other("Torrent storage lock poisoned"))? = false;
        self.flush()
    }

    fn flush(&self) -> io::Result<()> {
        self.directory.verify_current()?;
        self.files.member.sync_all()?;
        self.files.boundary.sync_all()
    }

    pub(super) fn verified_member(
        &self,
        size: u64,
        metainfo: Option<Bytes>,
    ) -> io::Result<VerifiedTorrentMember> {
        self.directory.verify_current()?;
        let mut file = self.files.member.try_clone()?;
        if file.metadata()?.len() != size {
            return Err(invalid(
                "Torrent staging length disagrees with the reviewed file",
            ));
        }
        file.rewind()?;
        Ok(VerifiedTorrentMember {
            file,
            verification: self.layout.member_verification(),
            metainfo,
        })
    }
}

fn open_owned_directory(
    cache: &DirectoryAnchor,
    file: &TorrentFile,
) -> io::Result<DirectoryAnchor> {
    let key = format!("torrent-{}-{}", file.info_hash, file.index);
    let directory = cache.path().join(&key);
    let marker = cache.path().join(format!("{key}.json"));
    cache.verify_current()?;
    match fs::symlink_metadata(&marker) {
        Ok(_) => {
            verify_owner(&marker, file)?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            match fs::symlink_metadata(&directory) {
                Ok(_) => return Err(invalid("Unowned torrent staging directory already exists")),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            // Publish the marker first. A stop between the two creations leaves
            // a known owner with a missing directory, which can be reopened.
            let mut temp = tempfile::NamedTempFile::new_in(cache.path())?;
            serde_json::to_writer(&mut temp, file).map_err(io::Error::other)?;
            temp.flush()?;
            temp.as_file().sync_all()?;
            cache.verify_current()?;
            temp.persist_noclobber(&marker)
                .map_err(|error| error.error)?;
        }
        Err(error) => return Err(error),
    }
    cache.verify_current()?;
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        builder
    };
    #[cfg(not(unix))]
    let builder = fs::DirBuilder::new();
    match builder.create(&directory) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let directory = DirectoryAnchor::open(&directory)?;
    cache.verify_current()?;
    Ok(directory)
}

fn verify_owner(marker: &Path, file: &TorrentFile) -> io::Result<()> {
    let mut bytes = Vec::new();
    open_cache_file(marker, false, false)?
        .take(4097)
        .read_to_end(&mut bytes)?;
    if bytes.len() > 4096 {
        return Err(invalid("Torrent checkpoint owner is too large"));
    }
    let owner: TorrentFile =
        serde_json::from_slice(&bytes).map_err(|_| invalid("Unknown torrent checkpoint owner"))?;
    if owner != *file {
        return Err(invalid(
            "Torrent checkpoint is for a different reviewed file",
        ));
    }
    Ok(())
}

pub(super) fn verify_cache_owner(cache: &DirectoryAnchor, source: &TorrentFile) -> io::Result<()> {
    source.validate()?;
    cache.verify_current()?;
    verify_owner(
        &cache.path().join(format!(
            "torrent-{}-{}.json",
            source.info_hash, source.index
        )),
        source,
    )?;
    cache.verify_current()
}

pub(super) fn open_owned_member(cache: &DirectoryAnchor, source: &TorrentFile) -> io::Result<File> {
    located_member(cache, source).map(|(file, _)| file)
}

/// Return the exact path opened under the checked owner, for local display only.
pub(crate) fn located_member(
    cache: &DirectoryAnchor,
    source: &TorrentFile,
) -> io::Result<(File, PathBuf)> {
    source.validate()?;
    let key = format!("torrent-{}-{}", source.info_hash, source.index);
    cache.verify_current()?;
    verify_owner(&cache.path().join(format!("{key}.json")), source)?;
    let root = DirectoryAnchor::open(&cache.path().join(key))?;
    let path = root.path().join("member.partial");
    let file = open_cache_file(&path, false, false)?;
    if file.metadata()?.len() > source.size {
        return Err(invalid("Torrent checkpoint exceeds the reviewed file size"));
    }
    root.verify_current()?;
    cache.verify_current()?;
    Ok((file, path))
}

pub(super) fn open_seed_member(cache: &DirectoryAnchor, source: &TorrentFile) -> io::Result<File> {
    let file = open_owned_member(cache, source)?;
    if file.metadata()?.len() != source.size {
        return Err(invalid(
            "Torrent seed member length differs from the reviewed file",
        ));
    }
    Ok(file)
}

fn open_partial(directory: &DirectoryAnchor, name: &str, limit: u64) -> io::Result<File> {
    let path = directory.path().join(name);
    directory.verify_current()?;
    let file = match open_cache_file(&path, true, true) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            open_cache_file(&path, true, false)?
        }
        Err(error) => return Err(error),
    };
    directory.verify_current()?;
    if file.metadata()?.len() > limit {
        return Err(invalid(
            "Torrent checkpoint exceeds the approved storage limit",
        ));
    }
    Ok(file)
}

fn open_cache_file(path: &Path, write: bool, create: bool) -> io::Result<File> {
    if !create {
        let observed = fs::symlink_metadata(path)?;
        if !observed.is_file() || is_link(&observed) {
            return Err(invalid(
                "Torrent staging contains a link or non-regular file",
            ));
        }
    }
    let mut options = fs::OpenOptions::new();
    options.read(true).write(write).create_new(create);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        options
            .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
            .mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        options
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || is_link(&metadata)
        || link_count(&file, &metadata)? != 1
        || Handle::from_file(file.try_clone()?)? != Handle::from_path(path)?
    {
        return Err(invalid(
            "Torrent staging contains a link or changed file identity",
        ));
    }
    Ok(file)
}

#[cfg(unix)]
fn link_count(_file: &File, metadata: &fs::Metadata) -> io::Result<u64> {
    use std::os::unix::fs::MetadataExt;
    Ok(metadata.nlink())
}

#[cfg(windows)]
fn link_count(file: &File, _metadata: &fs::Metadata) -> io::Result<u64> {
    use std::mem::MaybeUninit;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };

    let mut info = MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    // The live File owns a valid HANDLE. The API initializes the output on success.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // Success above guarantees that the output contains the file information.
    Ok(u64::from(unsafe { info.assume_init() }.nNumberOfLinks))
}

struct Geometry {
    files: Arc<[Range<u64>]>,
    piece_size: u64,
    total: u64,
}

impl Geometry {
    fn new(listing: &ListOnlyResponse) -> io::Result<Self> {
        let piece_size = u64::from(listing.info.info().piece_length);
        if piece_size == 0 {
            return Err(invalid("Torrent piece length is zero"));
        }
        let mut total = 0_u64;
        let mut files = Vec::new();
        for length in listing.info.iter_file_lengths() {
            let end = total
                .checked_add(length)
                .ok_or_else(|| invalid("Torrent file lengths overflow"))?;
            files.push(total..end);
            total = end;
        }
        Ok(Self {
            files: files.into(),
            piece_size,
            total,
        })
    }
}

struct Layout {
    files: Arc<[Range<u64>]>,
    selected: usize,
    pieces: Range<u64>,
    piece_length: u64,
    torrent_size: u64,
    info_hash: String,
}

impl Layout {
    fn new(file: &TorrentFile, listing: &ListOnlyResponse) -> io::Result<Self> {
        let geometry = Geometry::new(listing)?;
        Self::from_geometry(file, &geometry)
    }

    fn from_geometry(file: &TorrentFile, geometry: &Geometry) -> io::Result<Self> {
        let Geometry {
            files,
            piece_size,
            total,
        } = geometry;
        let (piece_size, total) = (*piece_size, *total);
        let selected = files
            .get(file.index)
            .ok_or_else(|| invalid("Reviewed torrent index is out of bounds"))?;
        let first_piece = selected.start / piece_size * piece_size;
        let last_piece_end = selected
            .end
            .div_ceil(piece_size)
            .saturating_mul(piece_size)
            .min(total);
        Ok(Self {
            selected: file.index,
            files: files.clone(),
            pieces: first_piece..last_piece_end,
            piece_length: piece_size,
            torrent_size: total,
            info_hash: file.info_hash.clone(),
        })
    }

    fn member_verification(&self) -> TorrentMemberVerification {
        TorrentMemberVerification::from_range(
            &self.files[self.selected],
            self.piece_length,
            self.torrent_size,
        )
    }

    fn boundary_size(&self) -> u64 {
        let member = &self.files[self.selected];
        (self.pieces.end - self.pieces.start) - (member.end - member.start)
    }

    fn location(&self, id: usize, offset: u64, count: usize) -> io::Result<(bool, u64)> {
        let file = self
            .files
            .get(id)
            .ok_or_else(|| invalid("Torrent storage requested an unknown file index"))?;
        let start = file
            .start
            .checked_add(offset)
            .ok_or_else(|| invalid("Torrent file offset overflow"))?;
        let end = start
            .checked_add(count as u64)
            .ok_or_else(|| invalid("Torrent transfer range overflow"))?;
        if end > file.end || start < self.pieces.start || end > self.pieces.end {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Torrent storage range is outside the selected pieces",
            ));
        }
        if id == self.selected {
            return Ok((true, offset));
        }
        // This cache file concatenates only the prefix and suffix fragments of
        // pieces shared with neighboring files.
        let member = &self.files[self.selected];
        let absolute_offset = if id < self.selected {
            start - self.pieces.start
        } else {
            (member.start - self.pieces.start) + (start - member.end)
        };
        Ok((false, absolute_offset))
    }
}

struct StagingFiles {
    member: File,
    boundary: File,
    running: RwLock<bool>,
}

#[derive(Clone)]
struct Factory {
    layout: Arc<Layout>,
    files: Arc<StagingFiles>,
}

impl StorageFactory for Factory {
    type Storage = MemberStorage;

    fn create(
        &self,
        shared: &ManagedTorrentShared,
        _metadata: &TorrentMetadata,
    ) -> anyhow::Result<Self::Storage> {
        if shared.info_hash.as_string() != self.layout.info_hash {
            return Err(invalid("The torrent engine selected a different info hash").into());
        }
        Ok(MemberStorage {
            layout: self.layout.clone(),
            files: RwLock::new(Some(self.files.clone())),
        })
    }

    fn clone_box(&self) -> BoxStorageFactory {
        self.clone().boxed()
    }
}

struct MemberStorage {
    layout: Arc<Layout>,
    files: RwLock<Option<Arc<StagingFiles>>>,
}

impl MemberStorage {
    fn with_file<T>(
        &self,
        file_id: usize,
        offset: u64,
        count: usize,
        action: impl FnOnce(&File, u64) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        let (selected, offset) = self.layout.location(file_id, offset, count)?;
        let guard = self
            .files
            .read()
            .map_err(|_| io::Error::other("Torrent storage lock poisoned"))?;
        let files = guard
            .as_ref()
            .ok_or_else(|| io::Error::other("Torrent storage paused"))?;
        let running = files
            .running
            .read()
            .map_err(|_| io::Error::other("Torrent storage lock poisoned"))?;
        if !*running {
            return Err(
                io::Error::new(io::ErrorKind::Interrupted, "Torrent staging closed").into(),
            );
        }
        action(
            if selected {
                &files.member
            } else {
                &files.boundary
            },
            offset,
        )
    }
}

impl TorrentStorage for MemberStorage {
    fn init(&mut self, _: &ManagedTorrentShared, _: &TorrentMetadata) -> anyhow::Result<()> {
        Ok(())
    }

    fn pread_exact(&self, file_id: usize, offset: u64, bytes: &mut [u8]) -> anyhow::Result<()> {
        self.with_file(file_id, offset, bytes.len(), |file, offset| {
            file.pread_exact(offset, bytes)
        })
    }

    fn pwrite_all(&self, file_id: usize, offset: u64, bytes: &[u8]) -> anyhow::Result<()> {
        self.with_file(file_id, offset, bytes.len(), |file, offset| {
            file.pwrite_all(offset, bytes)
        })
    }

    fn remove_file(&self, _: usize, _: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn remove_directory_if_empty(&self, _: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn ensure_file_length(&self, file_id: usize, length: u64) -> anyhow::Result<()> {
        let file = &self.layout.files[self.layout.selected];
        if file_id != self.layout.selected || file.end - file.start != length {
            return Err(invalid("Torrent requested allocation outside the reviewed file").into());
        }
        // Grow only as verified pieces arrive. Preallocation is unnecessary.
        Ok(())
    }

    fn take(&self) -> anyhow::Result<Box<dyn TorrentStorage>> {
        let files = self
            .files
            .write()
            .map_err(|_| io::Error::other("Torrent storage lock poisoned"))?
            .take()
            .ok_or_else(|| io::Error::other("Torrent storage already paused"))?;
        Ok(Box::new(Self {
            layout: self.layout.clone(),
            files: RwLock::new(Some(files)),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sharing_geometry_excludes_neighbors_and_keeps_a_short_final_piece() {
        let mut layout = Layout {
            selected: 0,
            files: [0..36_864, 36_864..49_152, 49_152..66_533].into(),
            pieces: 0..49_152,
            piece_length: 16_384,
            torrent_size: 66_533,
            info_hash: String::new(),
        };
        let first = layout.member_verification();
        assert_eq!(
            (first.first_complete_piece, first.complete_piece_count),
            (0, 2)
        );
        layout.selected = 1;
        let middle = layout.member_verification();
        assert_eq!(middle.complete_piece_count, 0);
        layout.selected = 2;
        let last = layout.member_verification();
        assert_eq!(
            (last.first_complete_piece, last.complete_piece_count),
            (3, 2)
        );
    }

    #[test]
    fn refusing_a_checkpoint_hardlink_preserves_the_other_file() -> io::Result<()> {
        let temporary = tempfile::tempdir()?;
        let directory = DirectoryAnchor::open(temporary.path())?;
        let original = temporary.path().join("unrelated");
        fs::write(&original, b"original bytes")?;
        fs::hard_link(&original, temporary.path().join("member.partial"))?;
        let error = open_partial(&directory, "member.partial", 100).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(fs::read(&original)?, b"original bytes");
        Ok(())
    }
}
