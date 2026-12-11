//! Standalone Kani proofs against the production verification arithmetic.

#[path = "../src/verification/bounds.rs"]
mod bounds;

#[kani::proof]
fn verification_read_limit() {
    let remaining: u64 = kani::any();
    let request = bounds::read_limit(remaining);
    let expected = (u128::from(remaining) + 1).min(65_536);
    assert!(request as u128 == expected);
}

#[kani::proof]
fn verification_chunk_end() {
    let written: u64 = kani::any();
    let count: usize = kani::any();
    let expected: u64 = kani::any();
    let end = u128::from(written) + count as u128;
    let fits = count <= 65_536 && end <= u128::from(expected);
    let result = bounds::chunk_end(written, count, expected);
    assert!(result.map(u128::from) == fits.then_some(end));
    if result.is_some() {
        assert!(count <= bounds::read_limit(expected - written));
    }
}

#[kani::proof]
fn verification_zip_directory() {
    let start: u64 = kani::any();
    let end: u64 = kani::any();
    let limit = u128::from(start) + 33_554_432;
    assert!(bounds::zip_directory_fits(start, end) == (start <= end && u128::from(end) <= limit));
}

#[kani::proof]
fn verification_seven_zip_visits() {
    let first: usize = kani::any();
    let next: usize = kani::any();
    let matching_starts: usize = kani::any();
    let visits = bounds::block_entry_visits(first, next, matching_starts);
    let end = next as u128 + matching_starts as u128;
    let fits = first <= next && end <= first as u128 + usize::MAX as u128;
    assert!(visits.is_some() == fits);
    if let Some(count) = visits {
        assert!(first as u128 + count as u128 == end);
    }
}
