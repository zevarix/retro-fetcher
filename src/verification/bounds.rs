//! Byte and entry limits shared by the verification readers.

pub(super) const CHUNK_BYTES: usize = 64 * 1024;
pub(super) const MAX_ZIP_DIRECTORY_BYTES: u64 = 32 * 1024 * 1024;

/// Request one extra byte when it fits, including a one-byte probe at EOF.
pub(super) fn read_limit(remaining: u64) -> usize {
    remaining.saturating_add(1).min(CHUNK_BYTES as u64) as usize
}

/// Only advance to this position after writing the entire accepted chunk.
pub(super) fn chunk_end(written: u64, count: usize, expected: u64) -> Option<u64> {
    if count > CHUNK_BYTES {
        return None;
    }
    written
        .checked_add(count as u64)
        .filter(|end| *end <= expected)
}

pub(super) fn zip_directory_fits(start: u64, record_end: u64) -> bool {
    record_end
        .checked_sub(start)
        .is_some_and(|bytes| bytes <= MAX_ZIP_DIRECTORY_BYTES)
}

/// Count every following block visited at the next file index, including empty blocks.
pub(super) fn block_entry_visits(
    first: usize,
    next: usize,
    matching_starts: usize,
) -> Option<usize> {
    next.checked_sub(first)?.checked_add(matching_starts)
}
