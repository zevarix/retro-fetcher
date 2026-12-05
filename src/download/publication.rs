//! Publish only verified data into the user-visible download folder.

use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use sha2::{Digest, Sha256};

use crate::directory::DirectoryAnchor;
use crate::torrent::TorrentFile;
use crate::verification::check_stopped;

use super::{anchored_parents, ensure_directory, portable_relative_path, recovery};

pub(super) struct Publication {
    root: DirectoryAnchor,
    records: DirectoryAnchor,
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
    ) -> io::Result<()> {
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
            return Ok(());
        }
        let mut file = crate::torrent::reopen_cache_member(cache, source)?;
        self.publish(&source.path, &mut file, Some(record), stopped)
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
}
