use std::borrow::Cow;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use crc32fast::Hasher as Crc32;
use md5::Md5;
use sha1::Sha1;
use sha2::{Digest, Sha256};
use zip::read::{Config, OwnedZipFileEntry, ZipReadOptions};
use zip::result::ZipError;
use zip::unstable::read::ZipIterable;

use crate::package::ArchiveFormat;
use crate::plan::{Hashes, ProviderLocator, Rom};

mod bounds;
pub(crate) mod prefix;
mod seven_zip;
use bounds::{CHUNK_BYTES, MAX_ZIP_DIRECTORY_BYTES};
pub(crate) use seven_zip::SevenZipBudget;
use seven_zip::SevenZipMembers;

const MAX_ZIP_ENTRIES: usize = 50_000;

/// Write a verified standalone file to a disposable output.
pub(crate) fn write_verified(
    download: &Path,
    rom: &Rom,
    output: &mut impl Write,
    stopped: &AtomicBool,
) -> io::Result<()> {
    PreparedDownload::open(download, None, stopped)?.write_verified(
        rom,
        output,
        stopped,
        &mut SevenZipBudget::default(),
    )
}

/// Holds one download and its member index across verifications from the same package.
pub(crate) struct PreparedDownload {
    file: File,
    members: Option<ArchiveMembers>,
}

enum ArchiveMembers {
    Zip(ZipMembers),
    SevenZip(Box<SevenZipMembers>),
}

impl PreparedDownload {
    fn open(path: &Path, format: Option<ArchiveFormat>, stopped: &AtomicBool) -> io::Result<Self> {
        check_stopped(stopped)?;
        if !fs::symlink_metadata(path)?.is_file() {
            return Err(invalid_data("The downloaded file must be a regular file"));
        }
        Self::from_file(File::open(path)?, format, stopped)
    }

    pub(crate) fn from_file(
        mut file: File,
        format: Option<ArchiveFormat>,
        stopped: &AtomicBool,
    ) -> io::Result<Self> {
        check_stopped(stopped)?;
        if !file.metadata()?.is_file() {
            return Err(invalid_data("The downloaded file must be a regular file"));
        }
        let members = match format {
            Some(ArchiveFormat::Zip) => {
                Some(ArchiveMembers::Zip(ZipMembers::read(&mut file, stopped)?))
            }
            Some(ArchiveFormat::SevenZip) => Some(ArchiveMembers::SevenZip(Box::new(
                SevenZipMembers::read(&mut file, stopped)?,
            ))),
            None => None,
        };
        Ok(Self { file, members })
    }

    pub(crate) fn original(&mut self) -> &mut File {
        &mut self.file
    }

    /// The caller publishes this output only if verification succeeds.
    pub(crate) fn write_verified(
        &mut self,
        rom: &Rom,
        output: &mut impl Write,
        stopped: &AtomicBool,
        seven_zip_budget: &mut SevenZipBudget,
    ) -> io::Result<()> {
        check_stopped(stopped)?;
        if let Some(reason) = rom.review_reason() {
            return Err(invalid_data(reason));
        }
        let expected_size = rom
            .size
            .ok_or_else(|| invalid_data("The DAT omits the expected file size"))?;

        match &self.members {
            Some(ArchiveMembers::Zip(members)) => {
                // EdgeEmu relabels some No-Intro aftermarket homebrew entries.
                // Keep the original DAT filename and use the alias only for lookup.
                let alternate = if matches!(rom.source, Some(ProviderLocator::EdgeEmu(_)))
                    && members.names.find(&rom.name).is_none()
                {
                    crate::edgeemu::homebrew_name(&rom.name)
                } else {
                    None
                };
                let requested = alternate.as_deref().unwrap_or(&rom.name);
                let index = members.verification_index(rom, requested, expected_size)?;
                let entry = &members.entries[index];
                if !entry.is_file() || entry.encrypted() {
                    return Err(invalid_data(
                        "The requested ZIP member must be a regular, unencrypted file",
                    ));
                }
                check_size(expected_size, entry.size())?;
                let options = ZipReadOptions::new().enforce_header_consistency(true);
                let mut member = entry
                    .as_ref()
                    .with_reader(&mut self.file, options)
                    .map_err(zip_failure)?;
                verify_bytes(
                    &mut member,
                    expected_size,
                    &rom.hashes,
                    None,
                    output,
                    stopped,
                )
            }
            Some(ArchiveMembers::SevenZip(members)) => members.write_verified(
                &mut self.file,
                rom,
                expected_size,
                output,
                stopped,
                seven_zip_budget,
            ),
            None => {
                check_size(expected_size, self.file.metadata()?.len())?;
                self.file.rewind()?;
                let listing_sha256 = rom
                    .source
                    .as_ref()
                    .filter(|source| {
                        ArchiveFormat::for_member(source.file_path(), &rom.name).is_none()
                    })
                    .and_then(|source| source.listing_sha256());
                verify_bytes(
                    &mut self.file,
                    expected_size,
                    &rom.hashes,
                    listing_sha256,
                    output,
                    stopped,
                )
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct ZipMembers {
    single_record: bool,
    entries: Vec<OwnedZipFileEntry>,
    names: MemberNames,
}

pub(crate) enum ZipMemberListing<'a> {
    Listed { path: Cow<'a, str>, size: u64 },
    Missing,
    Ambiguous,
    Unsupported,
}

#[derive(Default)]
struct MemberNames {
    exact_paths: HashMap<String, MemberMatch>,
    basenames: HashMap<String, MemberMatch>,
}

enum MemberMatch {
    Unique(usize),
    Ambiguous,
}

impl ZipMembers {
    pub(crate) fn read(reader: impl Read + Seek, stopped: &AtomicBool) -> io::Result<Self> {
        // Stream the central directory and check its size before retaining each record.
        let mut archive = ZipIterable::try_new(reader, Config::default()).map_err(zip_failure)?;
        if archive.len() > MAX_ZIP_ENTRIES {
            return Err(invalid_data(format!(
                "The ZIP package exceeds {MAX_ZIP_ENTRIES} entries"
            )));
        }
        let single_record = archive.len() == 1;
        let records = archive.files().map_err(zip_failure)?;
        let directory_start = records.reader_mut().stream_position()?;
        let mut members = Self {
            single_record,
            ..Self::default()
        };
        loop {
            check_stopped(stopped)?;
            let Some(record) = records.next() else {
                break;
            };
            let entry = record.map_err(zip_failure)?;
            let record_end = records.reader_mut().stream_position()?;
            if !bounds::zip_directory_fits(directory_start, record_end) {
                return Err(invalid_data(format!(
                    "The ZIP central directory exceeds {} MiB",
                    MAX_ZIP_DIRECTORY_BYTES / (1024 * 1024)
                )));
            }

            let name = entry.name().map_err(zip_failure)?.into_owned();
            if !is_safe_member_name(&name) {
                members.single_record = false;
                continue;
            }
            let index = members.entries.len();
            members.names.insert(name, index);
            members.entries.push(entry.into());
        }
        Ok(members)
    }

    // A reviewed torrent ZIP can use a different extension for the same
    // payload. Never broaden an ambiguous match or scan for a substitute.
    // This chooses a reader only. Publication still requires verify_bytes.
    fn verification_index(&self, rom: &Rom, requested: &str, size: u64) -> io::Result<usize> {
        let exact = || self.names.lookup(ArchiveFormat::Zip, requested);
        if !self.single_record
            || !matches!(rom.source, Some(ProviderLocator::BitTorrent(_)))
            || rom.hashes.sha256.is_none()
            || !is_safe_member_name(requested)
            || self.names.find(requested).is_some()
        {
            return exact();
        }

        let [entry] = self.entries.as_slice() else {
            return exact();
        };
        let regular = entry
            .unix_mode()
            .is_none_or(|mode| matches!(mode & 0o170000, 0 | 0o100000));
        let name = entry.name().map_err(zip_failure)?;
        if regular
            && entry.is_file()
            && !entry.encrypted()
            && entry.size() == size
            && let Some(stem) = member_stem(requested)
            && member_stem(&name) == Some(stem)
        {
            return Ok(0);
        }
        exact()
    }

    pub(crate) fn listing(&self, requested: &str) -> io::Result<ZipMemberListing<'_>> {
        if !is_safe_member_name(requested) {
            return Ok(ZipMemberListing::Unsupported);
        }
        match self.names.find(requested) {
            Some(MemberMatch::Unique(index)) => {
                let entry = &self.entries[*index];
                if !entry.is_file() || entry.encrypted() {
                    return Ok(ZipMemberListing::Unsupported);
                }
                Ok(ZipMemberListing::Listed {
                    path: entry.name().map_err(zip_failure)?,
                    size: entry.size(),
                })
            }
            Some(MemberMatch::Ambiguous) => Ok(ZipMemberListing::Ambiguous),
            None => Ok(ZipMemberListing::Missing),
        }
    }
}

impl MemberNames {
    fn insert(&mut self, name: String, index: usize) {
        if let Some((_, basename)) = name.rsplit_once('/') {
            record_match(&mut self.basenames, basename.to_owned(), index);
        }
        record_match(&mut self.exact_paths, name, index);
    }

    fn find(&self, requested: &str) -> Option<&MemberMatch> {
        self.exact_paths
            .get(requested)
            .or_else(|| self.basenames.get(requested))
    }

    fn lookup(&self, format: ArchiveFormat, requested: &str) -> io::Result<usize> {
        let label = format.label();
        if !is_safe_member_name(requested) {
            return Err(invalid_data(format!(
                "The DAT names an invalid {label} member path"
            )));
        }
        match self.find(requested) {
            Some(MemberMatch::Unique(index)) => Ok(*index),
            Some(MemberMatch::Ambiguous) if self.exact_paths.contains_key(requested) => {
                Err(invalid_data(format!(
                    "The {label} package contains duplicate entries named {requested:?}"
                )))
            }
            Some(MemberMatch::Ambiguous) => Err(invalid_data(format!(
                "More than one {label} member has the filename {requested:?}"
            ))),
            None => Err(invalid_data(format!(
                "The {label} package is missing the requested member {requested:?}"
            ))),
        }
    }
}

fn record_match(matches: &mut HashMap<String, MemberMatch>, name: String, index: usize) {
    matches
        .entry(name)
        .and_modify(|candidate| *candidate = MemberMatch::Ambiguous)
        .or_insert(MemberMatch::Unique(index));
}

// Retain the entire path and case. Only the final extension may vary.
fn member_stem(path: &str) -> Option<&str> {
    let (stem, extension) = path.rsplit_once('.')?;
    (!stem.is_empty() && !stem.ends_with('/') && !extension.is_empty() && !extension.contains('/'))
        .then_some(stem)
}

fn is_safe_member_name(name: &str) -> bool {
    !name
        .chars()
        .any(|c| matches!(c, '\\' | ':') || c.is_control())
        && name
            .split('/')
            .all(|part| !part.is_empty() && !matches!(part, "." | ".."))
}

fn verify_bytes(
    source: &mut (impl Read + ?Sized),
    expected_size: u64,
    hashes: &Hashes,
    listing_sha256: Option<&str>,
    output: &mut impl Write,
    stopped: &AtomicBool,
) -> io::Result<()> {
    let mut crc32 = hashes.crc32.as_ref().map(|_| Crc32::new());
    let mut md5 = hashes.md5.as_ref().map(|_| Md5::new());
    let mut sha1 = hashes.sha1.as_ref().map(|_| Sha1::new());
    let expected_sha256 = hashes.sha256.as_deref().or(listing_sha256);
    let mut sha256 = expected_sha256.map(|_| Sha256::new());
    let mut bytes_written = 0;
    let mut buffer = [0; CHUNK_BYTES];
    loop {
        check_stopped(stopped)?;
        let to_read = bounds::read_limit(expected_size - bytes_written);
        let read = match source.read(&mut buffer[..to_read]) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if read == 0 {
            break;
        }
        let Some(end) = bounds::chunk_end(bytes_written, read, expected_size) else {
            if read > to_read {
                return Err(invalid_data(
                    "The reader reported more bytes than requested",
                ));
            }
            return Err(invalid_data(format!(
                "The file is larger than the expected {expected_size} bytes"
            )));
        };
        let chunk = &buffer[..read];
        if let Some(hasher) = &mut crc32 {
            hasher.update(chunk);
        }
        if let Some(hasher) = &mut md5 {
            hasher.update(chunk);
        }
        if let Some(hasher) = &mut sha1 {
            hasher.update(chunk);
        }
        if let Some(hasher) = &mut sha256 {
            hasher.update(chunk);
        }
        output.write_all(chunk)?;
        bytes_written = end;
    }
    check_stopped(stopped)?;
    check_size(expected_size, bytes_written)?;

    if let Some((expected, hasher)) = hashes.crc32.as_deref().zip(crc32) {
        check_digest(
            "CRC32",
            expected,
            &hex::encode(hasher.finalize().to_be_bytes()),
        )?;
    }
    if let Some((expected, hasher)) = hashes.md5.as_deref().zip(md5) {
        check_digest("MD5", expected, &hex::encode(hasher.finalize()))?;
    }
    if let Some((expected, hasher)) = hashes.sha1.as_deref().zip(sha1) {
        check_digest("SHA-1", expected, &hex::encode(hasher.finalize()))?;
    }
    if let Some((expected, hasher)) = expected_sha256.zip(sha256) {
        check_digest("SHA-256", expected, &hex::encode(hasher.finalize()))?;
    }
    Ok(())
}

fn check_digest(label: &str, expected: &str, actual: &str) -> io::Result<()> {
    if !actual.eq_ignore_ascii_case(expected) {
        return Err(invalid_data(format!(
            "{label} mismatch. Expected {expected}, calculated {actual}"
        )));
    }
    Ok(())
}

fn check_size(expected: u64, actual: u64) -> io::Result<()> {
    if actual != expected {
        return Err(invalid_data(format!(
            "Size mismatch. Expected {expected} bytes, found {actual}"
        )));
    }
    Ok(())
}

pub(crate) fn check_stopped(stopped: &AtomicBool) -> io::Result<()> {
    if stopped.load(Ordering::Relaxed) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Verification stopped",
        ));
    }
    Ok(())
}

fn zip_failure(error: ZipError) -> io::Error {
    match error {
        ZipError::Io(error) => error,
        other => invalid_data(format!("Could not read ZIP package. {other}")),
    }
}

fn invalid_data(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

    const ROM_BYTES: &[u8] = b"hello world";

    fn test_rom(name: &str) -> Rom {
        Rom {
            name: name.to_owned(),
            size: Some(ROM_BYTES.len() as u64),
            hashes: Hashes {
                crc32: Some("0d4a1185".to_owned()),
                md5: Some("5eb63bbbe01eeed093cb22bb8f5acdc3".to_owned()),
                sha1: Some("2AAE6C35C94FCFB415DBE95F408B9CE91EE846ED".to_owned()),
                sha256: Some(
                    "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9".to_owned(),
                ),
            },
            merge: None,
            status: None,
            source: None,
            skipped: false,
            region_excluded: false,
            evidence: None,
        }
    }

    fn zip_file(entries: &[(&str, &[u8])]) -> io::Result<tempfile::NamedTempFile> {
        let file = tempfile::NamedTempFile::new()?;
        let mut writer = ZipWriter::new(file.reopen()?);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for &(name, content) in entries {
            writer.start_file(name, options).map_err(zip_failure)?;
            writer.write_all(content)?;
        }
        writer.finish().map_err(zip_failure)?;
        Ok(file)
    }

    #[test]
    fn verifies_every_supplied_digest_for_a_raw_file() -> io::Result<()> {
        let file = tempfile::NamedTempFile::new()?;
        fs::write(file.path(), ROM_BYTES)?;
        let mut rom = test_rom("requested.rom");
        let stopped = AtomicBool::new(false);
        let mut downloaded = file.reopen()?;
        downloaded.seek(io::SeekFrom::End(0))?;
        let mut prepared = PreparedDownload::from_file(downloaded, None, &stopped)?;
        for _ in 0..2 {
            let mut output = Vec::new();
            prepared.write_verified(&rom, &mut output, &stopped, &mut SevenZipBudget::default())?;
            assert_eq!(output, ROM_BYTES);
        }

        rom.hashes.sha256 = Some("0".repeat(64));
        let error = write_verified(file.path(), &rom, &mut io::sink(), &stopped)
            .expect_err("a mismatched digest invalidates the output");
        assert!(error.to_string().contains("SHA-256 mismatch"));
        Ok(())
    }

    #[test]
    fn rechecks_a_published_member_against_dat_digests() -> io::Result<()> {
        let package = zip_file(&[("requested.rom", ROM_BYTES)])?;
        let published = tempfile::NamedTempFile::new()?;
        let mut rom = test_rom("requested.rom");
        rom.hashes.sha256 = None;
        rom.source = Some(crate::plan::ProviderLocator::HttpsManifest(
            crate::https_manifest::HttpsManifestAsset {
                manifest_id: "homebrew".into(),
                asset_id: "test-archive".into(),
                name: "release.zip".into(),
                size: package.as_file().metadata()?.len(),
                sha256: hex::encode(Sha256::digest(fs::read(package.path())?)),
            },
        ));
        fs::write(published.path(), ROM_BYTES)?;
        let stopped = AtomicBool::new(false);
        write_verified(published.path(), &rom, &mut io::sink(), &stopped)?;
        fs::write(published.path(), b"hello world".map(|byte| byte ^ 1))?;
        assert!(write_verified(published.path(), &rom, &mut io::sink(), &stopped).is_err());
        Ok(())
    }

    #[test]
    fn reuses_one_zip_for_exact_and_nested_members() -> io::Result<()> {
        let second_bytes = b"another ROM";
        let file = zip_file(&[
            ("first/requested.rom", ROM_BYTES),
            ("second/another.rom", second_bytes),
            ("extra.txt", b"must not be copied"),
            ("../requested.rom", b"unsafe path"),
        ])?;
        let stopped = AtomicBool::new(false);
        let mut package = PreparedDownload::open(file.path(), Some(ArchiveFormat::Zip), &stopped)?;
        let mut second = test_rom("another.rom");
        second.size = Some(second_bytes.len() as u64);
        second.hashes = Hashes {
            sha256: Some(hex::encode(Sha256::digest(second_bytes))),
            ..Hashes::default()
        };
        for (rom, expected) in [
            (test_rom("first/requested.rom"), ROM_BYTES),
            (second, second_bytes.as_slice()),
            (test_rom("requested.rom"), ROM_BYTES),
        ] {
            let mut output = Vec::new();
            package.write_verified(&rom, &mut output, &stopped, &mut SevenZipBudget::default())?;
            assert_eq!(output, expected);
        }
        Ok(())
    }

    #[test]
    fn ambiguous_zip_member_writes_nothing() -> io::Result<()> {
        let file = zip_file(&[
            ("first/requested.rom", ROM_BYTES),
            ("second/requested.rom", ROM_BYTES),
        ])?;
        let mut output = Vec::new();
        let stopped = AtomicBool::new(false);
        let mut package = PreparedDownload::open(file.path(), Some(ArchiveFormat::Zip), &stopped)?;
        let error = package
            .write_verified(
                &test_rom("requested.rom"),
                &mut output,
                &stopped,
                &mut SevenZipBudget::default(),
            )
            .expect_err("a basename match must be unique");
        assert!(error.to_string().contains("More than one ZIP member"));
        assert!(output.is_empty());
        Ok(())
    }

    #[test]
    fn zip_listing_reports_the_same_safe_paths_as_the_verifier() -> io::Result<()> {
        use ZipMemberListing::{Ambiguous, Listed, Missing, Unsupported};

        let file = zip_file(&[
            ("first/requested.rom", ROM_BYTES),
            ("second/requested.rom", ROM_BYTES),
            ("third/unique.rom", ROM_BYTES),
            ("../excluded.rom", ROM_BYTES),
        ])?;
        let members = ZipMembers::read(file.reopen()?, &AtomicBool::new(false))?;
        assert!(matches!(members.listing("requested.rom")?, Ambiguous));
        assert!(matches!(members.listing("excluded.rom")?, Missing));
        assert!(matches!(members.listing("../excluded.rom")?, Unsupported));
        for (requested, expected) in [
            ("second/requested.rom", "second/requested.rom"),
            ("unique.rom", "third/unique.rom"),
        ] {
            assert!(matches!(members.listing(requested)?, Listed { path, size }
                if path == expected && size == ROM_BYTES.len() as u64));
        }
        Ok(())
    }

    fn seven_zip_file(bytes: &[u8]) -> io::Result<tempfile::NamedTempFile> {
        let mut file = tempfile::NamedTempFile::new()?;
        file.write_all(bytes)?;
        Ok(file)
    }

    #[test]
    fn looks_up_exact_and_unambiguous_seven_zip_members() -> io::Result<()> {
        let file = seven_zip_file(include_bytes!("../tests/fixtures/ambiguous-members.7z"))?;
        let stopped = AtomicBool::new(false);
        let mut package =
            PreparedDownload::open(file.path(), Some(ArchiveFormat::SevenZip), &stopped)?;
        let mut output = Vec::new();
        package.write_verified(
            &test_rom("first/c-good.rom"),
            &mut output,
            &stopped,
            &mut SevenZipBudget::default(),
        )?;
        assert_eq!(output, ROM_BYTES);

        let mut empty = test_rom("empty.rom");
        empty.size = Some(0);
        empty.hashes = Hashes {
            sha256: Some(hex::encode(Sha256::digest([]))),
            ..Hashes::default()
        };
        let mut output = Vec::new();
        package.write_verified(
            &empty,
            &mut output,
            &stopped,
            &mut SevenZipBudget::default(),
        )?;
        assert!(output.is_empty());

        for (name, message) in [
            ("c-good.rom", "More than one 7z member"),
            ("missing.rom", "missing the requested member"),
            ("../c-good.rom", "invalid 7z member path"),
        ] {
            let result = package.write_verified(
                &test_rom(name),
                &mut output,
                &stopped,
                &mut SevenZipBudget::default(),
            );
            assert!(result.expect_err(name).to_string().contains(message));
            assert!(output.is_empty());
        }
        Ok(())
    }

    #[test]
    fn refuses_encrypted_and_unsupported_seven_zip_formats() -> io::Result<()> {
        let stopped = AtomicBool::new(false);
        let header = seven_zip_file(include_bytes!("../tests/fixtures/encrypted-header.7z"))?;
        let result = PreparedDownload::open(header.path(), Some(ArchiveFormat::SevenZip), &stopped);
        let Err(error) = result else {
            panic!("an encrypted header cannot be opened");
        };
        assert!(error.to_string().contains("encrypted"), "{error}");
        for (bytes, message) in [
            (
                include_bytes!("../tests/fixtures/encrypted-member.7z").as_slice(),
                "encrypted",
            ),
            (
                include_bytes!("../tests/fixtures/ppmd-member.7z").as_slice(),
                "Unsupported 7z",
            ),
        ] {
            let file = seven_zip_file(bytes)?;
            let mut archive =
                PreparedDownload::open(file.path(), Some(ArchiveFormat::SevenZip), &stopped)?;
            let mut output = Vec::new();
            let error = archive
                .write_verified(
                    &test_rom("c-good.rom"),
                    &mut output,
                    &stopped,
                    &mut SevenZipBudget::default(),
                )
                .expect_err("the decoder must reject this member");
            assert!(error.to_string().contains(message), "{error}");
            assert!(output.is_empty());
        }
        Ok(())
    }

    #[test]
    fn refuses_a_truncated_seven_zip_header() -> io::Result<()> {
        let fixture = include_bytes!("../tests/fixtures/solid-members.7z");
        let file = seven_zip_file(&fixture[..fixture.len() - 1])?;
        let stopped = AtomicBool::new(false);
        assert!(
            PreparedDownload::open(file.path(), Some(ArchiveFormat::SevenZip), &stopped).is_err()
        );
        Ok(())
    }

    #[test]
    fn charges_solid_prefix_work_and_retries_a_stopped_seven_zip_member() -> io::Result<()> {
        struct StopOnWrite<'a>(&'a AtomicBool);

        impl Write for StopOnWrite<'_> {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.store(true, Ordering::Relaxed);
                Ok(bytes.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let file = seven_zip_file(include_bytes!("../tests/fixtures/solid-members.7z"))?;
        let stopped = AtomicBool::new(false);
        let mut package =
            PreparedDownload::open(file.path(), Some(ArchiveFormat::SevenZip), &stopped)?;
        let rom = test_rom("c-good.rom");
        let prefix_bytes = 131_072 + ROM_BYTES.len() as u64;
        let mut solid_budget = SevenZipBudget {
            prefix_bytes_left: prefix_bytes - 1,
            ..SevenZipBudget::default()
        };
        let mut output = Vec::new();
        let error = package
            .write_verified(&rom, &mut output, &stopped, &mut solid_budget)
            .expect_err("the solid prefix does not fit");
        assert!(
            error
                .to_string()
                .contains("limit for decoding earlier members")
        );
        assert_eq!(solid_budget.prefix_bytes_left, prefix_bytes - 1);
        assert!(output.is_empty());

        let mut solid_budget = SevenZipBudget {
            prefix_bytes_left: prefix_bytes,
            ..SevenZipBudget::default()
        };
        let error = package
            .write_verified(
                &rom,
                &mut StopOnWrite(&stopped),
                &stopped,
                &mut solid_budget,
            )
            .expect_err("verification must check Stop after writing");
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(solid_budget.prefix_bytes_left, 0);

        stopped.store(false, Ordering::Relaxed);
        let mut solid_budget = SevenZipBudget {
            prefix_bytes_left: prefix_bytes,
            ..SevenZipBudget::default()
        };
        package.write_verified(&rom, &mut output, &stopped, &mut solid_budget)?;
        assert_eq!(output, ROM_BYTES);
        assert_eq!(solid_budget.prefix_bytes_left, 0);
        Ok(())
    }

    #[test]
    fn bounds_repeated_seven_zip_block_entry_visits() -> io::Result<()> {
        let file = seven_zip_file(include_bytes!("../tests/fixtures/solid-members.7z"))?;
        let stopped = AtomicBool::new(false);
        let mut package =
            PreparedDownload::open(file.path(), Some(ArchiveFormat::SevenZip), &stopped)?;
        let rom = test_rom("c-good.rom");
        let mut budget = SevenZipBudget {
            entries_left: 3,
            ..SevenZipBudget::default()
        };
        package.write_verified(&rom, &mut io::sink(), &stopped, &mut budget)?;
        let mut output = Vec::new();
        let error = package
            .write_verified(&rom, &mut output, &stopped, &mut budget)
            .expect_err("repeated scans of the solid block must be bounded");
        assert!(error.to_string().contains("exceeds the entry limit"));
        assert!(output.is_empty());
        Ok(())
    }

    #[test]
    fn chunk_bounds_at_the_largest_file_size() {
        assert_eq!(bounds::read_limit(u64::MAX), CHUNK_BYTES);
        assert_eq!(bounds::read_limit(0), 1);
        assert_eq!(bounds::chunk_end(u64::MAX - 1, 1, u64::MAX), Some(u64::MAX));
        assert_eq!(bounds::chunk_end(u64::MAX, 1, u64::MAX), None);
    }

    #[test]
    fn zip_directory_accepts_the_limit_and_rejects_reversed_positions() {
        let limit = 32 * 1024 * 1024;
        assert!(bounds::zip_directory_fits(u64::MAX - limit, u64::MAX));
        assert!(!bounds::zip_directory_fits(1, limit + 2));
        assert!(!bounds::zip_directory_fits(10, 9));
    }

    #[test]
    fn seven_zip_visits_include_repeated_starts_without_wrapping() {
        assert_eq!(bounds::block_entry_visits(2, 5, 2), Some(5));
        assert_eq!(bounds::block_entry_visits(5, 2, 3), None);
        assert_eq!(bounds::block_entry_visits(0, usize::MAX, 1), None);
    }

    #[test]
    fn checks_eof_even_after_a_full_chunk_or_an_empty_file() -> io::Result<()> {
        let stopped = AtomicBool::new(false);
        for size in [0, CHUNK_BYTES - 1, CHUNK_BYTES, CHUNK_BYTES + 1] {
            let bytes = vec![0x5a; size];
            let mut output = Vec::new();
            verify_bytes(
                &mut bytes.as_slice(),
                size as u64,
                &Hashes::default(),
                None,
                &mut output,
                &stopped,
            )?;
            assert_eq!(output, bytes);

            let mut extra = bytes.as_slice().chain(&b"!"[..]);
            output.clear();
            let error = verify_bytes(
                &mut extra,
                size as u64,
                &Hashes::default(),
                None,
                &mut output,
                &stopped,
            )
            .expect_err("the final read must catch an extra byte");
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert_eq!(output, bytes, "only earlier, in-range reads may be staged");
        }
        Ok(())
    }

    #[test]
    fn early_eof_is_a_size_mismatch() {
        let mut output = Vec::new();
        let error = verify_bytes(
            &mut &b"ab"[..],
            3,
            &Hashes::default(),
            None,
            &mut output,
            &AtomicBool::new(false),
        )
        .expect_err("a short file must not pass verification");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("Size mismatch"));
        assert_eq!(output, b"ab");
    }

    #[test]
    fn rejects_a_reported_read_larger_than_the_buffer() {
        struct InvalidReader;

        impl Read for InvalidReader {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                Ok(buffer.len() + 1)
            }
        }

        let mut output = Vec::new();
        let error = verify_bytes(
            &mut InvalidReader,
            u64::MAX,
            &Hashes::default(),
            None,
            &mut output,
            &AtomicBool::new(false),
        )
        .expect_err("the reader reported more bytes than it received space for");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(output.is_empty());
    }

    #[test]
    fn rejects_extra_decoded_bytes_before_writing_them() {
        let mut source = &b"ab"[..];
        let mut output = Vec::new();
        let stopped = AtomicBool::new(false);
        let error = verify_bytes(
            &mut source,
            1,
            &Hashes::default(),
            None,
            &mut output,
            &stopped,
        )
        .expect_err("actual decode output must stay within the byte budget");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(output.is_empty());
    }

    #[test]
    fn stopped_verification_writes_nothing() -> io::Result<()> {
        let file = tempfile::NamedTempFile::new()?;
        fs::write(file.path(), ROM_BYTES)?;
        let mut output = Vec::new();
        let stopped = AtomicBool::new(true);
        let error = write_verified(
            file.path(),
            &test_rom("requested.rom"),
            &mut output,
            &stopped,
        )
        .expect_err("verification must honor stop");
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert!(output.is_empty());
        Ok(())
    }
}

/// Run only against a locally reviewed plan and its original, independently
/// verified ZIP. Never store provider archives or catalog data in this crate.
#[cfg(test)]
#[test]
#[ignore = "needs FETCHER_REVIEWED_RUN and a real FETCHER_REVIEWED_ROW with a changed extension"]
fn replay_reviewed_zip_extension() -> Result<(), Box<dyn std::error::Error>> {
    use crate::run_plan::{ReviewedPlan, RunView};
    let root = std::path::PathBuf::from(std::env::var("FETCHER_REVIEWED_RUN")?);
    let ordinal = std::env::var("FETCHER_REVIEWED_ROW")?.parse::<usize>()?;
    let (plan, fingerprint) =
        ReviewedPlan::open_with_fingerprint(&root.join("reviewed-plan.json"))?;
    assert_eq!(
        root.file_name().and_then(|name| name.to_str()),
        Some(fingerprint.as_str())
    );
    let run = RunView::new(plan.as_borrowed())?;
    let row = run
        .rows()
        .find(|row| row.ordinal == ordinal)
        .ok_or("no reviewed row")?;
    let Some(ProviderLocator::BitTorrent(file)) = &row.rom.source else {
        return Err("expected a reviewed torrent member".into());
    };
    let zip = root
        .join("downloads")
        .join(format!("torrent-{}-{}", file.info_hash, file.index))
        .join("member.partial");
    let stopped = AtomicBool::new(false);
    let mut prepared = PreparedDownload::open(&zip, Some(ArchiveFormat::Zip), &stopped)?;
    let Some(ArchiveMembers::Zip(members)) = &prepared.members else {
        return Err("expected a ZIP".into());
    };
    assert!(matches!(
        members.listing(&row.rom.name)?,
        ZipMemberListing::Missing
    ));
    prepared.write_verified(
        row.rom,
        &mut io::sink(),
        &stopped,
        &mut SevenZipBudget::default(),
    )?;
    Ok(())
}
