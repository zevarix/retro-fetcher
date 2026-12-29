//! Offline inspection and optional reviewed staging. A prefix never satisfies ordinary verification.
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::sync::atomic::AtomicBool;

use super::{CHUNK_BYTES, Crc32, Digest, Md5, Sha1, Sha256, ZipIterable, ZipReadOptions};
use super::{Config, check_stopped, invalid_data, is_safe_member_name, zip_failure};
use crate::plan::{Hashes, Rom};
use crate::run_plan::RunRow;

const MAX_STREAM: u64 = 256 * 1024 * 1024;
const MAX_TOTAL: u64 = 4 * 1024 * 1024 * 1024;
const MAX_LENGTHS: usize = 4096;

#[derive(Default)]
pub(crate) struct Budget {
    input: u64,
    expanded: u64,
}

fn charge(total: &mut u64, size: u64) -> io::Result<()> {
    if size == 0 || size > MAX_STREAM || size > MAX_TOTAL - *total {
        return Err(invalid_data("Archive exceeds the inspection limits"));
    }
    *total += size;
    Ok(())
}

pub(crate) type Lengths<'a> = BTreeMap<u64, Vec<RunRow<'a>>>;

pub(crate) struct Prefix<'a> {
    pub target: RunRow<'a>,
    pub expanded: u64,
    pub length: u64,
    pub sha256: String,
    pub archive_sha256: String,
}

pub(crate) fn archive_digest(
    file: &mut File,
    bytes: u64,
    stopped: &AtomicBool,
) -> io::Result<String> {
    let mut digest = Sha256::new();
    let mut buffer = [0; CHUNK_BYTES];
    let mut remaining = bytes;
    while remaining > 0 {
        check_stopped(stopped)?;
        let count = remaining.min(CHUNK_BYTES as u64) as usize;
        file.read_exact(&mut buffer[..count])?;
        digest.update(&buffer[..count]);
        remaining -= count as u64;
    }
    if file.read(&mut buffer[..1])? != 0 {
        return Err(invalid_data("Archive changed size"));
    }
    file.rewind()?;
    Ok(hex::encode(digest.finalize()))
}

#[derive(Default)]
struct Digests {
    crc: Crc32,
    md5: Md5,
    sha1: Sha1,
    sha256: Sha256,
}

impl Digests {
    fn extend(&mut self, chunk: &[u8]) {
        self.crc.update(chunk);
        self.md5.update(chunk);
        self.sha1.update(chunk);
        self.sha256.update(chunk);
    }

    fn snapshot(&self) -> Hashes {
        Hashes {
            crc32: Some(hex::encode(self.crc.clone().finalize().to_be_bytes())),
            md5: Some(hex::encode(self.md5.clone().finalize())),
            sha1: Some(hex::encode(self.sha1.clone().finalize())),
            sha256: Some(hex::encode(self.sha256.clone().finalize())),
        }
    }
}

fn matches(expected: &Hashes, actual: &Hashes) -> bool {
    let agrees = |wanted: &Option<String>, found: &Option<String>| {
        wanted.as_ref().is_none_or(|value| {
            found
                .as_ref()
                .is_some_and(|digest| digest.eq_ignore_ascii_case(value))
        })
    };
    expected.sha256.is_some()
        && agrees(&expected.sha256, &actual.sha256)
        && agrees(&expected.sha1, &actual.sha1)
        && agrees(&expected.md5, &actual.md5)
        && agrees(&expected.crc32, &actual.crc32)
}

/// Check every identity before considering region or selection. Never use a
/// name, row order or trailing byte pattern to resolve competing lengths.
pub(crate) fn inspect<'a>(
    file: File,
    original: &Rom,
    lengths: &Lengths<'a>,
    budget: &mut Budget,
    stopped: &AtomicBool,
) -> io::Result<Prefix<'a>> {
    inspect_into(file, original, lengths, budget, stopped, None)
}

/// Only stage into a new, private file. Consume the entire member even after
/// the reviewed length and discard the proposed result on any mismatch.
pub(crate) fn inspect_into<'a>(
    mut file: File,
    original: &Rom,
    lengths: &Lengths<'a>,
    budget: &mut Budget,
    stopped: &AtomicBool,
    mut output: Option<(&mut File, u64, &str)>,
) -> io::Result<Prefix<'a>> {
    let bytes = file.metadata()?.len();
    charge(&mut budget.input, bytes)?;
    let archive_sha256 = archive_digest(&mut file, bytes, stopped)?;
    if let Some((_, length, digest)) = &output
        && (archive_sha256 != *digest || !lengths.contains_key(length))
    {
        return Err(invalid_data(
            "Archive or reviewed length changed. Inspect again.",
        ));
    }
    let mut archive = ZipIterable::try_new(&mut file, Config::default()).map_err(zip_failure)?;
    if archive.len() != 1 {
        return Err(invalid_data("Expected one ZIP member"));
    }
    let records = archive.files().map_err(zip_failure)?;
    let start = records.reader_mut().stream_position()?;
    let entry: super::OwnedZipFileEntry = records
        .next()
        .ok_or_else(|| invalid_data("Missing ZIP member"))?
        .map_err(zip_failure)?
        .into();
    let end = records.reader_mut().stream_position()?;
    if !super::bounds::zip_directory_fits(start, end)
        || entry.header_start() != 0
        || !entry.is_file()
        || entry.encrypted()
        || entry
            .unix_mode()
            .is_some_and(|mode| !matches!(mode & 0o170000, 0 | 0o100000))
        || !is_safe_member_name(&original.name)
        || entry.name().map_err(zip_failure)? != original.name
    {
        return Err(invalid_data(
            "Expected one regular, unencrypted ZIP member with the requested name",
        ));
    }
    let expanded = entry.size();
    if original
        .size
        .is_none_or(|size| size == 0 || size >= expanded)
    {
        return Err(invalid_data("The member is not oversized"));
    }
    charge(&mut budget.expanded, expanded)?;
    if lengths.range(..=expanded).take(MAX_LENGTHS + 1).count() > MAX_LENGTHS {
        return Err(invalid_data("Too many candidate lengths"));
    }
    let crc = entry.crc32();
    let options = ZipReadOptions::new().enforce_header_consistency(true);
    let mut member = entry
        .as_ref()
        .with_reader(records.reader_mut(), options)
        .map_err(zip_failure)?;
    let mut buffer = [0; CHUNK_BYTES];
    let mut digests = Digests::default();
    let mut offset = 0;
    let mut candidate = None;
    let mut ambiguous = false;
    let mut whole = false;
    for endpoint in lengths
        .range(..expanded)
        .map(|(&size, _)| size)
        .chain([expanded])
    {
        while offset < endpoint {
            check_stopped(stopped)?;
            let count = (endpoint - offset).min(CHUNK_BYTES as u64) as usize;
            member.read_exact(&mut buffer[..count])?;
            // Each endpoint is a catalog length, including the approved one.
            if let Some((sink, length, _)) = &mut output
                && endpoint <= *length
            {
                sink.write_all(&buffer[..count])?;
            }
            digests.extend(&buffer[..count]);
            offset += count as u64;
        }
        if let Some(rows) = lengths.get(&endpoint) {
            let observed = digests.snapshot();
            for row in rows {
                check_stopped(stopped)?;
                if matches(&row.rom.hashes, &observed) {
                    if endpoint == expanded {
                        whole = true;
                    } else if candidate.replace((*row, endpoint)).is_some() {
                        ambiguous = true;
                    }
                }
            }
        }
    }
    check_stopped(stopped)?;
    if member.read(&mut buffer[..1])? != 0 || digests.crc.finalize() != crc {
        return Err(invalid_data("Invalid ZIP length or CRC"));
    }
    if whole {
        return Err(invalid_data("Complete member matches a catalog entry"));
    }
    if ambiguous {
        return Err(invalid_data("Multiple catalog identities or lengths match"));
    }
    let (target, length) = candidate
        .ok_or_else(|| invalid_data("No exact prefix with SHA-256 and all declared digests"))?;
    if let Some((_, approved, _)) = output
        && approved != length
    {
        return Err(invalid_data("The matching length changed. Inspect again."));
    }
    let sha256 = target
        .rom
        .hashes
        .sha256
        .clone()
        .ok_or_else(|| invalid_data("Missing SHA-256"))?;
    Ok(Prefix {
        target,
        expanded,
        length,
        sha256,
        archive_sha256,
    })
}
