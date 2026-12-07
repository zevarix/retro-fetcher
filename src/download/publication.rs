//! Publish only verified data into the user-visible download folder.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use sha2::{Digest, Sha256};

use crate::directory::DirectoryAnchor;
use crate::plan::{Hashes, ProviderLocator};
use crate::run_plan::{RunRow, RunView};
use crate::torrent::TorrentFile;
use crate::verification::check_stopped;

use super::{anchored_parents, ensure_directory, portable_relative_path, recovery};

pub(super) struct Publication {
    root: DirectoryAnchor,
    records: DirectoryAnchor,
}

/// Reject conflicting portable output names before creating a destination.
/// The case-folded keys are a conservative portability policy, not physical
/// filesystem identity. Publication still qualifies native parents and bytes.
pub(crate) fn preflight(run: &RunView<'_>) -> io::Result<()> {
    let mut paths = BTreeMap::<String, OutputClaim<'_>>::new();
    for row in run.rows() {
        let rom = row.rom;
        if rom.skipped || row.plan.kind().review_reason(rom).is_some() {
            continue;
        }
        let Some(source) = rom.source.as_ref() else {
            continue;
        };
        let name = match source {
            ProviderLocator::BitTorrent(file) => file.path.as_str(),
            _ => rom.name.as_str(),
        };
        output_path(name)?;
        let key = name.to_lowercase();
        if let Some(previous) = paths.get_mut(&key) {
            if !previous.include(row) {
                return Err(conflict(&previous.first, &row, name));
            }
        } else {
            paths.insert(
                key,
                OutputClaim {
                    first: row,
                    digests: digest_values(&rom.hashes),
                },
            );
        }
    }
    for (name, row) in &paths {
        for (separator, _) in name.match_indices('/') {
            if let Some(parent) = paths.get(&name[..separator]) {
                return Err(conflict(&parent.first, &row.first, name));
            }
        }
    }
    Ok(())
}

fn conflict(first: &RunRow<'_>, second: &RunRow<'_>, name: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!(
            "Download path {name:?} conflicts between catalog {} row {} and catalog {} row {}. Review the output selection before starting.",
            first.origin.catalog,
            first.origin.row + 1,
            second.origin.catalog,
            second.origin.row + 1,
        ),
    )
}

/// Retain every known constraint for a shared ordinary output. Pairwise
/// comparison with only the first row is insufficient when digest sets overlap.
struct OutputClaim<'a> {
    first: RunRow<'a>,
    digests: [Option<&'a str>; 4],
}

impl<'a> OutputClaim<'a> {
    fn include(&mut self, row: RunRow<'a>) -> bool {
        match (&self.first.rom.source, &row.rom.source) {
            (
                Some(ProviderLocator::BitTorrent(first)),
                Some(ProviderLocator::BitTorrent(second)),
            ) => {
                return first == second;
            }
            (Some(ProviderLocator::BitTorrent(_)), _)
            | (_, Some(ProviderLocator::BitTorrent(_))) => {
                return false;
            }
            _ => {}
        }
        if self.first.rom.size != row.rom.size {
            return false;
        }
        let incoming = digest_values(&row.rom.hashes);
        let mut shared_strong_digest = false;
        for (index, (known, candidate)) in self.digests.iter().zip(incoming).enumerate() {
            if let (Some(known), Some(candidate)) = (known, candidate) {
                if !known.eq_ignore_ascii_case(candidate) {
                    return false;
                }
                shared_strong_digest |= index < 3;
            }
        }
        if !shared_strong_digest {
            return false;
        }
        for (known, candidate) in self.digests.iter_mut().zip(incoming) {
            if known.is_none() {
                *known = candidate;
            }
        }
        true
    }
}

fn digest_values(hashes: &Hashes) -> [Option<&str>; 4] {
    [
        hashes.md5.as_deref(),
        hashes.sha1.as_deref(),
        hashes.sha256.as_deref(),
        hashes.crc32.as_deref(),
    ]
}

impl Publication {
    pub(super) fn open(output: &Path, state: &Path) -> io::Result<Self> {
        let root = DirectoryAnchor::open(output)?;
        #[cfg(windows)]
        let root = DirectoryAnchor::open(&root.extended_path()?)?;
        let records = ensure_directory(&state.join("published-torrents"))?;
        root.verify_current()?;
        Ok(Self { root, records })
    }

    pub(super) fn publish_file(
        &self,
        name: &str,
        file: &mut File,
        stopped: &AtomicBool,
    ) -> io::Result<()> {
        self.publish(name, file, None, stopped)
    }

    pub(super) fn publish_torrent(
        &self,
        source: &TorrentFile,
        file: &mut File,
        stopped: &AtomicBool,
    ) -> io::Result<()> {
        self.publish(&source.path, file, Some(self.record(source)?), stopped)
    }

    pub(super) fn recover_torrent(
        &self,
        source: &TorrentFile,
        cache: &DirectoryAnchor,
        stopped: &AtomicBool,
    ) -> io::Result<bool> {
        let record = self.record(source)?;
        let expected = record.digest.ok_or_else(|| io::Error::other(
            "The original torrent file has no publication receipt. Check the download workspace.",
        ))?;
        let relative = output_path(&source.path)?;
        let parents = anchored_parents(&self.root, &relative)?;
        if self.check_existing(&relative, &expected, stopped)? {
            for parent in parents {
                parent.verify_current()?;
            }
            return Ok(true);
        }
        let mut file = match crate::torrent::reopen_cache_member(cache, source) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        };
        if file.metadata()?.len() < source.size {
            return Ok(false);
        }
        self.publish(&source.path, &mut file, Some(record), stopped)?;
        Ok(true)
    }

    fn record(&self, source: &TorrentFile) -> io::Result<Receipt> {
        source.validate()?;
        let path = self
            .records
            .path()
            .join(format!("{}-{}.sha256", source.info_hash, source.index));
        self.records.verify_current()?;
        let digest = match recovery::open_regular(&path) {
            Ok(file) => {
                let mut bytes = Vec::new();
                file.take(33).read_to_end(&mut bytes)?;
                Some(
                    bytes
                        .try_into()
                        .map_err(|_| io::Error::other("Invalid torrent publication receipt"))?,
                )
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        self.records.verify_current()?;
        Ok(Receipt { path, digest })
    }

    fn check_existing(
        &self,
        relative: &Path,
        expected: &[u8; 32],
        stopped: &AtomicBool,
    ) -> io::Result<bool> {
        let path = self.root.path().join(relative);
        let mut file = match recovery::open_regular(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        };
        let digest = copy_digest(&mut file, &mut io::sink(), stopped, super::MAX_FILE_BYTES)?;
        self.root.verify_current()?;
        if &digest != expected {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("The download destination already has a different file at {relative:?}"),
            ));
        }
        Ok(true)
    }

    fn publish(
        &self,
        name: &str,
        file: &mut File,
        receipt: Option<Receipt>,
        stopped: &AtomicBool,
    ) -> io::Result<()> {
        let relative = output_path(name)?;
        let parents = anchored_parents(&self.root, &relative)?;
        let verify = || {
            self.root.verify_current()?;
            for parent in &parents {
                parent.verify_current()?;
            }
            Ok::<_, io::Error>(())
        };
        if let Some(expected) = receipt.as_ref().and_then(|entry| entry.digest)
            && self.check_existing(&relative, &expected, stopped)?
        {
            return verify();
        }
        self.records.verify_current()?;
        let mut temp = tempfile::NamedTempFile::new_in(self.records.path())?;
        let digest = copy_digest(file, temp.as_file_mut(), stopped, super::MAX_FILE_BYTES)?;
        if let Some(receipt) = receipt {
            if let Some(expected) = receipt.digest {
                if digest != expected {
                    return Err(io::Error::other(
                        "The staged torrent file no longer matches its publication receipt",
                    ));
                }
            } else {
                let mut record = tempfile::NamedTempFile::new_in(self.records.path())?;
                record.write_all(&digest)?;
                record.as_file().sync_all()?;
                self.records.verify_current()?;
                record
                    .persist_noclobber(&receipt.path)
                    .map_err(|error| error.error)?;
            }
        }
        temp.as_file().sync_all()?;
        check_stopped(stopped)?;
        self.records.verify_current()?;
        verify()?;
        if !self.check_existing(&relative, &digest, stopped)? {
            verify()?;
            temp.persist_noclobber(self.root.path().join(relative))
                .map_err(|error| error.error)?;
        }
        Ok(())
    }
}

struct Receipt {
    path: PathBuf,
    digest: Option<[u8; 32]>,
}

fn output_path(name: &str) -> io::Result<PathBuf> {
    portable_relative_path(name)
        .filter(|path| {
            !path
                .iter()
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case(super::desktop_destination::STATE))
        })
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "The file has no portable download destination",
            )
        })
}

fn copy_digest(
    file: &mut File,
    output: &mut impl Write,
    stopped: &AtomicBool,
    limit: u64,
) -> io::Result<[u8; 32]> {
    let size = file.metadata()?.len();
    if size > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The download exceeds the supported file size",
        ));
    }
    file.rewind()?;
    let mut reader = file.take(size + 1);
    let mut total = 0;
    let mut buffer = [0_u8; 64 * 1024];
    let mut hash = Sha256::new();
    loop {
        check_stopped(stopped)?;
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        total += count as u64;
        hash.update(&buffer[..count]);
        output.write_all(&buffer[..count])?;
    }
    if total != size {
        return Err(io::Error::other(
            "The download changed while it was being published",
        ));
    }
    Ok(hash.finalize().into())
}

/// Open a published original without creating state or changing user files.
/// The receipt binds the original container bytes; seed reads additionally
/// check every served piece. Legacy workspaces retain their owned cache route.
pub(crate) fn open_published_torrent(
    workspace: &Path,
    source: &TorrentFile,
    verify_bytes: bool,
    stopped: &AtomicBool,
) -> io::Result<Option<File>> {
    open_published_torrent_observed(workspace, source, verify_bytes, stopped, |_| Ok(()))
        .map(|published| published.map(|(file, _)| file))
}

pub(super) fn open_published_torrent_observed(
    workspace: &Path,
    source: &TorrentFile,
    verify_bytes: bool,
    stopped: &AtomicBool,
    observe: impl FnMut(usize) -> io::Result<()>,
) -> io::Result<Option<(File, [u8; 32])>> {
    source.validate()?;
    let workspace: PathBuf = workspace.components().collect();
    if workspace
        .file_name()
        .is_none_or(|name| name != super::desktop_destination::STATE)
    {
        return Ok(None);
    }
    let Some(output) = workspace.parent() else {
        return Ok(None);
    };
    let state = DirectoryAnchor::open(&workspace)?;
    let root = DirectoryAnchor::open(output)?;
    let records = match DirectoryAnchor::open(&workspace.join("published-torrents")) {
        Ok(records) => records,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let publication = Publication { root, records };
    let Some(expected) = publication.record(source)?.digest else {
        return Ok(None);
    };
    let relative = output_path(&source.path)?;
    let mut parents = Vec::new();
    let mut parent = output.to_owned();
    if let Some(path) = relative.parent() {
        for component in path.components() {
            parent.push(component);
            match DirectoryAnchor::open(&parent) {
                Ok(anchor) => parents.push(anchor),
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error),
            }
        }
    }
    let mut file = match recovery::open_regular(&output.join(&relative)) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if file.metadata()?.len() != source.size {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "The published torrent file changed size; preserve it and review the destination",
        ));
    }
    if verify_bytes {
        let mut sink = ObservedSink {
            observe,
            write_error: None,
        };
        let result = copy_digest(&mut file, &mut sink, stopped, super::MAX_FILE_BYTES);
        if sink.write_error.map_or(result, Err)? != expected {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "The published torrent file no longer matches its publication receipt",
            ));
        }
    }
    state.verify_current()?;
    publication.root.verify_current()?;
    publication.records.verify_current()?;
    for parent in parents {
        parent.verify_current()?;
    }
    file.rewind()?;
    Ok(Some((file, expected)))
}

struct ObservedSink<F> {
    observe: F,
    write_error: Option<io::Error>,
}
impl<F: FnMut(usize) -> io::Result<()>> Write for ObservedSink<F> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        (self.observe)(bytes.len())
            .map(|()| bytes.len())
            .map_err(|error| {
                // write_all retries Interrupted. Restore the actual observer or
                // Stop error after leaving that retry loop.
                self.write_error = Some(error);
                io::Error::other("Publication progress could not continue")
            })
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn publishes_unchanged_torrent_container_and_preserves_a_collision() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let state = folder.path().join(super::super::desktop_destination::STATE);
        fs::create_dir(&state)?;
        let publication = Publication::open(folder.path(), &state)?;
        let source = TorrentFile {
            info_hash: "a".repeat(40),
            index: 7,
            path: "Catalog/Original Name.zip".into(),
            size: 0,
        };
        let mut package = tempfile::tempfile_in(&state)?;
        {
            let mut zip = zip::ZipWriter::new(&mut package);
            zip.start_file("component.bin", zip::write::SimpleFileOptions::default())?;
            zip.write_all(b"verified fixture bytes")?;
            zip.finish()?;
        }
        let source = TorrentFile {
            size: package.metadata()?.len(),
            ..source
        };
        package.rewind()?;
        let mut original = Vec::new();
        package.read_to_end(&mut original)?;
        let stopped = AtomicBool::new(false);
        publication.publish_torrent(&source, &mut package, &stopped)?;
        let path = folder.path().join(&source.path);
        assert_eq!(fs::read(&path)?, original);
        assert_eq!(fs::read_dir(path.parent().unwrap())?.count(), 1);
        publication.publish_torrent(&source, &mut package, &stopped)?;
        fs::write(&path, b"keep existing")?;
        assert_eq!(
            publication
                .publish_torrent(&source, &mut package, &stopped)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&path)?, b"keep existing");
        let cache = state.join("downloads");
        let member = format!("torrent-{}-{}", source.info_hash, source.index);
        fs::create_dir_all(cache.join(&member))?;
        fs::write(
            cache.join(format!("{member}.json")),
            serde_json::to_vec(&source)?,
        )?;
        let partial = cache.join(member).join("member.partial");
        fs::write(&partial, &original)?;
        let cache = DirectoryAnchor::open(&cache)?;
        fs::remove_file(&path)?;
        publication.recover_torrent(&source, &cache, &stopped)?;
        assert_eq!(fs::read(&path)?, original);
        fs::remove_file(&path)?;
        fs::write(&partial, vec![0; original.len()])?;
        assert!(
            publication
                .recover_torrent(&source, &cache, &stopped)
                .is_err()
        );
        assert!(!path.exists());
        assert!(output_path("../outside").is_err());
        assert!(output_path(".Retro-Fetcher/internal.txt").is_err());
        Ok(())
    }
    #[test]
    fn published_original_remains_available_after_raw_cache_removal() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let state = root.path().join(super::super::desktop_destination::STATE);
        fs::create_dir(&state)?;
        let publication = Publication::open(root.path(), &state)?;
        let source = TorrentFile {
            info_hash: "c".repeat(40),
            index: 0,
            path: "Owned/original.bin".into(),
            size: 3,
        };
        let stopped = AtomicBool::new(false);
        let mut original = tempfile::tempfile_in(&state)?;
        original.write_all(b"abc")?;
        publication.publish_torrent(&source, &mut original, &stopped)?;
        let mut reopened = open_published_torrent(&state, &source, true, &stopped)?.unwrap();
        let mut bytes = Vec::new();
        reopened.read_to_end(&mut bytes)?;
        assert_eq!(bytes, b"abc");
        drop(reopened);
        fs::write(root.path().join(&source.path), b"bad")?;
        assert!(open_published_torrent(&state, &source, true, &stopped).is_err());
        assert_eq!(fs::read(root.path().join(&source.path))?, b"bad");
        Ok(())
    }
}
