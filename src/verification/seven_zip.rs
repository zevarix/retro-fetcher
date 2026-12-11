use std::error::Error as _;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use sevenz_turbo::{
    Archive, ArchiveEntry, ArchiveLimits, BlockDecoder, EncoderMethod, Error, Password,
};

use super::{
    CHUNK_BYTES, MemberNames, check_size, check_stopped, invalid_data, is_safe_member_name,
    verify_bytes,
};
use crate::package::ArchiveFormat;
use crate::plan::Rom;

const MIB: u64 = 1024 * 1024;
const MAX_HEADER_BYTES: u64 = 16 * MIB;
const MAX_MEMBER_INPUT_BYTES: u64 = 8 * 1024 * MIB;
const MAX_DECODER_MEMORY_BYTES: u64 = 128 * MIB;
const MAX_ARCHIVE_OUTPUT_BYTES: u64 = 64 * 1024 * MIB;
const MAX_SOLID_PREFIX_BYTES: u64 = 8 * 1024 * MIB;
const MAX_BLOCK_ENTRY_VISITS: usize = 5_000_000;

pub(crate) struct SevenZipBudget {
    pub(super) prefix_bytes_left: u64,
    pub(super) entries_left: usize,
}

impl Default for SevenZipBudget {
    fn default() -> Self {
        Self {
            prefix_bytes_left: MAX_SOLID_PREFIX_BYTES,
            entries_left: MAX_BLOCK_ENTRY_VISITS,
        }
    }
}

fn limits() -> ArchiveLimits {
    ArchiveLimits {
        max_end_header_bytes: MAX_HEADER_BYTES,
        max_header_unpacked_bytes: MAX_HEADER_BYTES,
        max_entries: 50_000,
        max_total_coders: 100_000,
        max_name_bytes: 8 * 1024,
        max_total_name_bytes: MAX_HEADER_BYTES,
        max_unpack_bytes: MAX_ARCHIVE_OUTPUT_BYTES,
        memory_limit_bytes: MAX_DECODER_MEMORY_BYTES,
        ..ArchiveLimits::default()
    }
}

pub(super) struct SevenZipMembers {
    archive: Archive,
    names: MemberNames,
}

impl SevenZipMembers {
    pub(super) fn read(file: &mut File, stopped: &AtomicBool) -> io::Result<Self> {
        let mut input = ArchiveInput {
            file,
            stopped,
            bytes_left: 2 * MAX_HEADER_BYTES,
        };
        let archive = Archive::read_with_limits(&mut input, &Password::empty(), &limits())
            .map_err(|error| failure(error, stopped))?;
        let mut names = MemberNames::default();
        for (index, entry) in archive.files.iter().enumerate() {
            check_stopped(stopped)?;
            if is_safe_member_name(entry.name()) {
                names.insert(entry.name().to_owned(), index);
            }
        }
        Ok(Self { archive, names })
    }

    pub(super) fn write_verified(
        &self,
        file: &mut File,
        rom: &Rom,
        expected_size: u64,
        output: &mut impl Write,
        stopped: &AtomicBool,
        budget: &mut SevenZipBudget,
    ) -> io::Result<()> {
        let index = self.names.lookup(ArchiveFormat::SevenZip, &rom.name)?;
        let entry = &self.archive.files[index];
        if !is_regular_member(entry) {
            return Err(invalid_data(
                "The requested 7z member must be a regular file",
            ));
        }
        check_size(expected_size, entry.size())?;
        if !entry.has_stream() {
            return verify_bytes(
                &mut io::empty(),
                expected_size,
                &rom.hashes,
                None,
                output,
                stopped,
            );
        }

        let bad_mapping = || invalid_data("The requested 7z member has an invalid data block");
        let stream_map = &self.archive.stream_map;
        let block_index = stream_map
            .file_block_index
            .get(index)
            .copied()
            .flatten()
            .ok_or_else(bad_mapping)?;
        let block = self
            .archive
            .blocks
            .get(block_index)
            .ok_or_else(bad_mapping)?;
        if block
            .coders
            .iter()
            .any(|coder| coder.encoder_method_id() == EncoderMethod::ID_AES256_SHA256)
        {
            return Err(encrypted());
        }
        let first = *stream_map
            .block_first_file_index
            .get(block_index)
            .ok_or_else(bad_mapping)?;
        let prefix = self
            .archive
            .files
            .get(first..index)
            .ok_or_else(bad_mapping)?;
        // The decoder scans block metadata through the next block containing data.
        // Empty blocks share the next first-file index, including the archive end.
        let following_blocks = &stream_map.block_first_file_index[block_index + 1..];
        let next_file = following_blocks
            .first()
            .copied()
            .unwrap_or(self.archive.files.len());
        let matching_starts = following_blocks.partition_point(|&index| index == next_file);
        let entry_visits = super::bounds::block_entry_visits(first, next_file, matching_starts)
            .ok_or_else(bad_mapping)?;
        budget.entries_left = budget.entries_left.checked_sub(entry_visits).ok_or_else(|| {
            invalid_data("Repeated 7z block processing exceeds the entry limit. Choose a non-solid package or split the plan.")
        })?;
        // Solid blocks restart from their first member for every request.
        // Refuse known excess work up front, then charge the reads as they are attempted.
        prefix
            .iter()
            .try_fold(budget.prefix_bytes_left, |left, earlier| {
                left.checked_sub(earlier.size()).ok_or_else(solid_limit)
            })?;

        let mut input = ArchiveInput {
            file,
            stopped,
            bytes_left: MAX_MEMBER_INPUT_BYTES,
        };
        let password = Password::empty();
        let decoder = BlockDecoder::with_limits(
            1,
            block_index,
            &self.archive,
            &password,
            &mut input,
            limits(),
        );
        let mut indices = first..=index;
        decoder
            .for_each_entries(&mut |entry, reader| {
                check_stopped(stopped)?;
                if indices.next() == Some(index) {
                    verify_bytes(reader, expected_size, &rom.hashes, None, output, stopped)?;
                    return Ok(false);
                }
                // Drain intervening entries ourselves so Stop and the run budget apply
                // between chunks. Nothing from these entries is written to disk.
                discard(reader, entry.size(), stopped, &mut budget.prefix_bytes_left)?;
                Ok(true)
            })
            .map_err(|error| failure(error, stopped))?;
        check_stopped(stopped)?;
        if !indices.is_empty() {
            return Err(invalid_data(
                "The requested 7z member was absent from its data block",
            ));
        }
        Ok(())
    }
}

fn is_regular_member(entry: &ArchiveEntry) -> bool {
    const WINDOWS_DIRECTORY_ATTRIBUTE: u32 = 0x10;
    !entry.is_directory()
        && !entry.is_anti_item()
        && !entry.is_symlink()
        && entry.windows_attributes() & WINDOWS_DIRECTORY_ATTRIBUTE == 0
        && entry
            .unix_mode()
            .is_none_or(|mode| matches!(mode & 0o170000, 0 | 0o100000))
}

fn discard(
    reader: &mut dyn Read,
    mut entry_bytes_left: u64,
    stopped: &AtomicBool,
    remaining_solid_bytes: &mut u64,
) -> io::Result<()> {
    let mut buffer = [0; CHUNK_BYTES];
    while entry_bytes_left > 0 {
        check_stopped(stopped)?;
        let available = entry_bytes_left.min(*remaining_solid_bytes);
        if available == 0 {
            return Err(solid_limit());
        }
        let count = available.min(CHUNK_BYTES as u64) as usize;
        // A decoder can produce bytes and then reject the checksum in the same read.
        *remaining_solid_bytes -= count as u64;
        let read = match reader.read(&mut buffer[..count]) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        } as u64;
        if read == 0 {
            return Err(invalid_data(
                "The 7z solid block ended before the requested member",
            ));
        }
        *remaining_solid_bytes += count as u64 - read;
        entry_bytes_left -= read;
    }
    Ok(())
}

struct ArchiveInput<'a> {
    file: &'a mut File,
    stopped: &'a AtomicBool,
    bytes_left: u64,
}

impl ArchiveInput<'_> {
    fn check_stopped(&self) -> io::Result<()> {
        if self.stopped.load(Ordering::Relaxed) {
            // Read::read_exact and decoder loops retry Interrupted. The archive
            // boundary restores the public Stop outcome once the decoder returns.
            return Err(io::Error::other("7z verification stopped"));
        }
        Ok(())
    }
}

impl Read for ArchiveInput<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.check_stopped()?;
        if buffer.is_empty() {
            return Ok(0);
        }
        if self.bytes_left == 0 {
            return Err(invalid_data(
                "The 7z reader exceeded its packed input limit. Choose a smaller package.",
            ));
        }
        let count = self.bytes_left.min(buffer.len() as u64) as usize;
        let read = self.file.read(&mut buffer[..count])?;
        self.bytes_left -= read as u64;
        Ok(read)
    }
}

impl Seek for ArchiveInput<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.check_stopped()?;
        self.file.seek(position)
    }
}

fn solid_limit() -> io::Error {
    invalid_data(
        "7z solid blocks exceed the 8 GiB limit for decoding earlier members in one run. Choose a smaller or non-solid package.",
    )
}

fn encrypted() -> io::Error {
    invalid_data("The 7z package or member is encrypted. Choose an unencrypted source.")
}

fn failure(error: Error, stopped: &AtomicBool) -> io::Error {
    if let Err(stopped) = check_stopped(stopped) {
        return stopped;
    }
    if error.has_checksum_mismatch() {
        return invalid_data("The 7z package has a checksum mismatch. Choose an intact source.");
    }
    let cause = error
        .source()
        .and_then(|cause| cause.downcast_ref::<Error>())
        .unwrap_or(&error);
    match cause {
        Error::UnsupportedCompressionMethod(method)
            if method == EncoderMethod::AES256_SHA256.name() =>
        {
            encrypted()
        }
        Error::PasswordRequired | Error::MaybeBadPassword(_) => encrypted(),
        Error::UnsupportedCompressionMethod(_)
        | Error::Unsupported(_)
        | Error::UnsupportedVersion { .. }
        | Error::ExternalUnsupported => invalid_data(format!(
            "Unsupported 7z package or compression method. Choose another source. {cause}"
        )),
        Error::EndHeaderTooLarge { .. }
        | Error::MaxMemLimited { .. }
        | Error::MemoryLimited { .. }
        | Error::LimitExceeded { .. } => invalid_data(format!(
            "The 7z package exceeds a processing limit. Choose a smaller package. {cause}"
        )),
        _ => {
            if let Some(io) = error.io_error() {
                match io.kind() {
                    io::ErrorKind::UnexpectedEof => {
                        invalid_data("The 7z package is truncated. Choose an intact source.")
                    }
                    io::ErrorKind::InvalidData => {
                        invalid_data(format!("Could not verify the 7z package. {io}"))
                    }
                    kind => io::Error::new(kind, format!("Could not process the 7z package. {io}")),
                }
            } else {
                invalid_data(format!("Malformed 7z package. {cause}"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_streamed_members_with_the_windows_directory_attribute() {
        let mut entry = ArchiveEntry::new_file("game.rom");
        assert!(is_regular_member(&entry));

        entry.has_windows_attributes = true;
        entry.windows_attributes = 0x10;
        assert!(entry.has_stream());
        assert!(!entry.is_directory());
        assert!(!is_regular_member(&entry));
    }

    #[test]
    fn failed_prefix_read_spends_its_decode_budget() {
        struct ChecksumFailure;

        impl Read for ChecksumFailure {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                buffer.fill(0);
                Err(invalid_data("Decoder checksum mismatch"))
            }
        }

        let stopped = AtomicBool::new(false);
        let size = CHUNK_BYTES as u64;
        let mut budget = size;
        let error = discard(&mut ChecksumFailure, size, &stopped, &mut budget)
            .expect_err("the decoder rejected the bytes it produced");
        assert_eq!(error.to_string(), "Decoder checksum mismatch");
        assert_eq!(budget, 0);
        let error = discard(&mut ChecksumFailure, size, &stopped, &mut budget)
            .expect_err("a retry must fit the remaining budget");
        assert!(
            error
                .to_string()
                .contains("limit for decoding earlier members")
        );
    }

    #[test]
    fn discard_honors_stop_between_solid_prefix_chunks() {
        struct StopAfterRead<'a>(&'a AtomicBool);

        impl Read for StopAfterRead<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                self.0.store(true, Ordering::Relaxed);
                buffer.fill(0);
                Ok(buffer.len())
            }
        }

        let stopped = AtomicBool::new(false);
        let size = 2 * CHUNK_BYTES as u64;
        let mut budget = size;
        let error = discard(&mut StopAfterRead(&stopped), size, &stopped, &mut budget)
            .expect_err("discarding unrequested bytes must honor Stop");
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(budget, CHUNK_BYTES as u64);
    }
}
