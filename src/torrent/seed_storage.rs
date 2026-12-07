//! Read-only storage for locally approved torrent payloads.

use std::collections::{HashMap, hash_map::Entry};
use std::fs::File;
use std::io;
use std::num::NonZeroU32;
use std::ops::Range;
use std::path::Path;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use librqbit::storage::filesystem::OurFileExt;
use librqbit::storage::{BoxStorageFactory, StorageFactory, StorageFactoryExt, TorrentStorage};
use librqbit::{ListOnlyResponse, ManagedTorrentShared, TorrentMetadata};
use sha1::{Digest, Sha1};

use crate::directory::DirectoryAnchor;
use crate::package::ArchiveFormat;
use crate::verification::{PreparedDownload, SevenZipBudget};

use super::{
    MAX_METADATA_BYTES, MAX_PIECE_BYTES, MAX_TORRENT_FILES, TorrentFile, TorrentMemberVerification,
    invalid, seed::ApprovedSeedMember, selected_file,
};

pub(super) struct SeedWorkspace {
    root: DirectoryAnchor,
    cache: DirectoryAnchor,
}

impl SeedWorkspace {
    pub(super) fn open(workspace: &Path) -> io::Result<Self> {
        let root = DirectoryAnchor::open(workspace)?;
        #[cfg(windows)]
        let workspace = root.extended_path()?;
        let cache = DirectoryAnchor::open(&workspace.join("downloads"))?;
        root.verify_current()?;
        Ok(Self { root, cache })
    }

    pub(super) fn cache_path(&self) -> &Path {
        self.cache.path()
    }

    pub(super) fn verify_current(&self) -> io::Result<()> {
        self.root.verify_current()?;
        self.cache.verify_current()
    }
}

#[derive(Clone)]
pub(super) struct SeedStorageFactory(Arc<SeedPayload>);

struct SeedPayload {
    info_hash: String,
    files: Vec<SeedFile>,
    total: u64,
    piece_length: u64,
    piece_hashes: Vec<u8>,
    bitmap: Vec<u8>,
    initializing: AtomicBool,
    // Cache only bytes already checked against the torrent hash. A later
    // in-place cache-file change cannot alter bytes handed to the writer.
    piece: Mutex<Option<(usize, Vec<u8>)>>,
}

struct SeedFile {
    range: Range<u64>,
    member: Option<SeedMember>,
}

struct SeedMember {
    workspace: Arc<SeedWorkspace>,
    source: TorrentFile,
}

impl SeedMember {
    fn open(&self) -> io::Result<File> {
        self.workspace.root.verify_current()?;
        let file = match crate::download::open_published_torrent(
            self.workspace.root.path(),
            &self.source,
            false,
            &AtomicBool::new(false),
        )? {
            Some(file) => file,
            None => super::storage::open_seed_member(&self.workspace.cache, &self.source)?,
        };
        self.workspace.root.verify_current()?;
        Ok(file)
    }
}

impl SeedStorageFactory {
    pub(super) fn open(
        listing: &ListOnlyResponse,
        approved: &[ApprovedSeedMember<'_>],
        first_workspace: SeedWorkspace,
    ) -> io::Result<(Self, Vec<Arc<SeedWorkspace>>)> {
        let info = listing.info.info();
        let piece_length = u64::from(info.piece_length);
        if piece_length == 0
            || piece_length > u64::from(MAX_PIECE_BYTES)
            || listing.torrent_bytes.len() > MAX_METADATA_BYTES
            || listing.info.iter_file_lengths().count() > MAX_TORRENT_FILES
        {
            return Err(invalid(
                "Torrent seed metadata exceeds the supported limits",
            ));
        }
        let mut files = Vec::new();
        let mut total = 0_u64;
        for length in listing.info.iter_file_lengths() {
            let end = total
                .checked_add(length)
                .ok_or_else(|| invalid("Torrent file lengths overflow"))?;
            files.push(SeedFile {
                range: total..end,
                member: None,
            });
            total = end;
        }
        let first_path = first_workspace.root.path().to_owned();
        let mut workspaces = HashMap::from([(first_path.as_path(), Arc::new(first_workspace))]);
        let stopped = AtomicBool::new(false);
        let mut seven_zip_budget = SevenZipBudget::default();
        for approved_member in approved {
            let source = approved_member.source;
            let rom = approved_member.rom;
            if selected_file(listing, source.index)? != *source
                || files[source.index].member.is_some()
            {
                return Err(invalid(
                    "Torrent seed member differs from the approved locator",
                ));
            }
            let member = &files[source.index].range;
            if TorrentMemberVerification::from_range(member, piece_length, total)
                != approved_member.receipt.member
            {
                return Err(invalid(
                    "Torrent seed member differs from the recorded geometry",
                ));
            }
            let workspace = match workspaces.entry(approved_member.workspace) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    entry.insert(Arc::new(SeedWorkspace::open(approved_member.workspace)?))
                }
            };
            // Keep the approved locator and shared directory anchors. Each
            // operation opens a single member and releases it after use.
            let member = SeedMember {
                workspace: workspace.clone(),
                source: source.clone(),
            };
            let format = ArchiveFormat::for_member(&source.path, &rom.name);
            let file = crate::download::open_published_torrent(
                member.workspace.root.path(),
                source,
                true,
                &stopped,
            )?
            .map_or_else(|| member.open(), Ok)?;
            let mut package = PreparedDownload::from_file(file, format, &stopped)?;
            package.write_verified(rom, &mut io::sink(), &stopped, &mut seven_zip_budget)?;
            files[source.index].member = Some(member);
        }

        let piece_count =
            usize::try_from(total.div_ceil(piece_length)).map_err(io::Error::other)?;
        let piece_hashes: &[u8] = info.pieces.as_ref();
        if piece_count.checked_mul(20) != Some(piece_hashes.len()) {
            return Err(invalid("Torrent seed piece count differs from its hashes"));
        }
        let mut bitmap = vec![0; piece_count.div_ceil(8)];
        let mut spans: Vec<Range<u64>> = Vec::new();
        for file in files.iter().filter(|entry| entry.member.is_some()) {
            if let Some(last) = spans.last_mut()
                && last.end == file.range.start
            {
                last.end = file.range.end;
            } else {
                spans.push(file.range.clone());
            }
        }
        for span in spans {
            let first = span.start.div_ceil(piece_length);
            let end = if span.end == total {
                span.end.div_ceil(piece_length)
            } else {
                span.end / piece_length
            };
            for piece in first..end {
                let piece = usize::try_from(piece).map_err(io::Error::other)?;
                bitmap[piece / 8] |= 0x80 >> (piece % 8);
            }
        }
        if bitmap.iter().all(|byte| *byte == 0) {
            return Err(invalid(
                "The approved torrent files cover no complete pieces",
            ));
        }
        let storage = Self(Arc::new(SeedPayload {
            info_hash: listing.info_hash.as_string(),
            files,
            total,
            piece_length,
            piece_hashes: piece_hashes.to_owned(),
            bitmap,
            initializing: AtomicBool::new(true),
            piece: Mutex::new(None),
        }));
        Ok((storage, workspaces.into_values().collect()))
    }

    pub(super) fn minimum_request_bytes(&self) -> io::Result<NonZeroU32> {
        // librqbit v1 requests use 16 KiB chunks, with a shorter final
        // chunk when the piece length is not an exact multiple.
        const BLOCK_BYTES: u64 = 16 * 1024;
        let tail = |length: u64| (length - 1) % BLOCK_BYTES + 1;
        let last =
            usize::try_from((self.0.total - 1) / self.0.piece_length).map_err(io::Error::other)?;
        let byte = last / 8;
        let in_byte = last % 8;
        let has_regular_piece = self.0.bitmap[..byte].iter().any(|&bits| bits != 0)
            || (0..in_byte).any(|bit| self.0.bitmap[byte] & (0x80 >> bit) != 0);
        let regular = has_regular_piece.then(|| tail(self.0.piece_length));
        let final_piece = self
            .0
            .piece_range(last)
            .map(|piece| tail(piece.end - piece.start));
        let minimum = regular
            .into_iter()
            .chain(final_piece)
            .min()
            .ok_or_else(|| invalid("No eligible torrent upload block"))?;
        NonZeroU32::new(u32::try_from(minimum).map_err(io::Error::other)?)
            .ok_or_else(|| invalid("No eligible torrent upload block"))
    }

    pub(super) fn finish_initialization(&self) {
        self.0.initializing.store(false, Ordering::Release);
    }

    pub(super) fn expected_bitmap(&self) -> &[u8] {
        &self.0.bitmap
    }

    pub(super) fn allows_block(&self, piece: u32, offset: u32, length: u32) -> bool {
        let Ok(piece) = usize::try_from(piece) else {
            return false;
        };
        let Some(range) = self.0.piece_range(piece) else {
            return false;
        };
        length != 0 && u64::from(offset) + u64::from(length) <= range.end - range.start
    }
}

impl SeedPayload {
    fn piece_range(&self, piece: usize) -> Option<Range<u64>> {
        if self.bitmap.get(piece / 8)? & (0x80 >> (piece % 8)) == 0 {
            return None;
        }
        let start = u64::try_from(piece).ok()?.checked_mul(self.piece_length)?;
        Some(start..start.saturating_add(self.piece_length).min(self.total))
    }

    fn read_piece(&self, piece: usize) -> io::Result<Vec<u8>> {
        let range = self
            .piece_range(piece)
            .ok_or_else(|| invalid("Torrent request needs unapproved data"))?;
        let mut bytes =
            vec![0; usize::try_from(range.end - range.start).map_err(io::Error::other)?];
        let first = self
            .files
            .partition_point(|file| file.range.end <= range.start);
        for entry in &self.files[first..] {
            if entry.range.start >= range.end {
                break;
            }
            let start = entry.range.start.max(range.start);
            let end = entry.range.end.min(range.end);
            if end <= start {
                continue;
            }
            let file = entry
                .member
                .as_ref()
                .ok_or_else(|| invalid("Torrent piece crosses unapproved data"))?
                .open()?;
            let from = usize::try_from(start - range.start).map_err(io::Error::other)?;
            let to = usize::try_from(end - range.start).map_err(io::Error::other)?;
            file.pread_exact(start - entry.range.start, &mut bytes[from..to])
                .map_err(io::Error::other)?;
        }
        let digest = Sha1::digest(&bytes);
        if digest.as_slice() != &self.piece_hashes[piece * 20..(piece + 1) * 20] {
            return Err(invalid(
                "Torrent seed piece no longer matches its verified hash",
            ));
        }
        Ok(bytes)
    }

    fn read(&self, file_id: usize, offset: u64, mut out: &mut [u8]) -> io::Result<()> {
        let file = self
            .files
            .get(file_id)
            .ok_or_else(|| invalid("Torrent requested an unapproved seed member"))?;
        let member = file
            .member
            .as_ref()
            .ok_or_else(|| invalid("Torrent requested an unapproved seed member"))?;
        let mut cursor = file
            .range
            .start
            .checked_add(offset)
            .ok_or_else(|| invalid("Torrent seed offset overflow"))?;
        let end = cursor
            .checked_add(u64::try_from(out.len()).map_err(io::Error::other)?)
            .filter(|end| *end <= file.range.end)
            .ok_or_else(|| invalid("Torrent request exceeds the approved seed member"))?;
        if self.initializing.load(Ordering::Acquire) {
            // The engine checks full pieces while paused. A failed read marks
            // an entire member unreadable, so let it read an approved slice
            // of a boundary piece and reject its unapproved neighbor.
            return member
                .open()?
                .pread_exact(offset, out)
                .map_err(io::Error::other);
        }
        let mut cached = self
            .piece
            .lock()
            .map_err(|_| invalid("Torrent seed piece cache is unavailable"))?;
        while cursor < end {
            let piece = usize::try_from(cursor / self.piece_length).map_err(io::Error::other)?;
            if cached.as_ref().is_none_or(|(index, _)| *index != piece) {
                *cached = Some((piece, self.read_piece(piece)?));
            }
            let (_, bytes) = cached
                .as_ref()
                .ok_or_else(|| invalid("Missing verified torrent piece"))?;
            let offset = usize::try_from(cursor % self.piece_length).map_err(io::Error::other)?;
            let count = (bytes.len() - offset).min(out.len());
            out[..count].copy_from_slice(&bytes[offset..offset + count]);
            out = &mut out[count..];
            cursor += u64::try_from(count).map_err(io::Error::other)?;
        }
        Ok(())
    }
}

pub(super) struct SeedStorage {
    payload: Arc<SeedPayload>,
    active: AtomicBool,
}

impl StorageFactory for SeedStorageFactory {
    type Storage = SeedStorage;

    fn create(
        &self,
        shared: &ManagedTorrentShared,
        _: &TorrentMetadata,
    ) -> anyhow::Result<SeedStorage> {
        if shared.info_hash.as_string() != self.0.info_hash {
            return Err(invalid("Seed storage was opened for a different torrent").into());
        }
        Ok(SeedStorage {
            payload: self.0.clone(),
            active: AtomicBool::new(true),
        })
    }

    fn clone_box(&self) -> BoxStorageFactory {
        self.clone().boxed()
    }
}

impl TorrentStorage for SeedStorage {
    fn init(&mut self, _: &ManagedTorrentShared, _: &TorrentMetadata) -> anyhow::Result<()> {
        Ok(())
    }

    fn pread_exact(&self, file_id: usize, offset: u64, bytes: &mut [u8]) -> anyhow::Result<()> {
        if !self.active.load(Ordering::Acquire) {
            return Err(
                io::Error::new(io::ErrorKind::Interrupted, "Torrent seed storage closed").into(),
            );
        }
        if !bytes.is_empty() {
            self.payload.read(file_id, offset, bytes)?;
        }
        Ok(())
    }

    fn pwrite_all(&self, _: usize, _: u64, _: &[u8]) -> anyhow::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Torrent seed storage is read-only",
        )
        .into())
    }

    fn remove_file(&self, _: usize, _: &Path) -> anyhow::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Torrent seed storage is read-only",
        )
        .into())
    }

    fn remove_directory_if_empty(&self, _: &Path) -> anyhow::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Torrent seed storage is read-only",
        )
        .into())
    }

    fn ensure_file_length(&self, _: usize, _: u64) -> anyhow::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Torrent seed storage is read-only",
        )
        .into())
    }

    fn take(&self) -> anyhow::Result<Box<dyn TorrentStorage>> {
        if !self.active.swap(false, Ordering::AcqRel) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Torrent seed storage already closed",
            )
            .into());
        }
        Ok(Box::new(Self {
            payload: self.payload.clone(),
            active: AtomicBool::new(true),
        }))
    }
}

#[cfg(test)]
mod tests;
