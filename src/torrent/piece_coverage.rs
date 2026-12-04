//! Plan a piece window using only member ranges the caller reviewed explicitly.

use std::ops::Range;

/// An exact metadata index and its byte range in the torrent's file order.
pub(super) struct ReviewedMember {
    pub(super) index: usize,
    pub(super) bytes: Range<u64>,
}

/// A reviewed subset of one torrent. Missing indices provide no coverage.
pub(super) struct ReviewedPieces<'a> {
    members: &'a [ReviewedMember],
    piece_size: u64,
    total: u64,
}

impl<'a> ReviewedPieces<'a> {
    /// Validated metadata lists members in ascending index and byte order.
    /// Reject ambiguous geometry before using binary search over that order.
    pub(super) fn new(members: &'a [ReviewedMember], piece_size: u64, total: u64) -> Option<Self> {
        if piece_size == 0
            || members
                .iter()
                .any(|member| member.bytes.is_empty() || member.bytes.end > total)
            || members.windows(2).any(|pair| {
                pair[0].index >= pair[1].index || pair[0].bytes.end > pair[1].bytes.start
            })
        {
            return None;
        }
        Some(Self {
            members,
            piece_size,
            total,
        })
    }

    /// Return the exact byte window and reviewed members intersecting it.
    /// The first and last members can extend beyond the window.
    pub(super) fn covering(
        &self,
        target_index: usize,
    ) -> Option<(Range<u64>, &'a [ReviewedMember])> {
        let target = self
            .members
            .binary_search_by_key(&target_index, |member| member.index)
            .ok()?;
        let window = piece_window(&self.members[target].bytes, self.piece_size, self.total)?;
        let first = self
            .members
            .partition_point(|member| member.bytes.end <= window.start);
        let after_last = self
            .members
            .partition_point(|member| member.bytes.start < window.end);
        let members = self.members.get(first..after_last)?;
        if members.first()?.bytes.start > window.start
            || members.last()?.bytes.end < window.end
            || members
                .windows(2)
                .any(|pair| pair[0].bytes.end != pair[1].bytes.start)
        {
            return None;
        }
        Some((window, members))
    }
}

pub(super) fn piece_window(bytes: &Range<u64>, piece_size: u64, total: u64) -> Option<Range<u64>> {
    if piece_size == 0 || bytes.is_empty() || bytes.end > total {
        return None;
    }
    let start = bytes.start / piece_size * piece_size;
    // The torrent's final piece may be shorter than the nominal length.
    let end = bytes
        .end
        .div_ceil(piece_size)
        .saturating_mul(piece_size)
        .min(total);
    Some(start..end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(index: usize, bytes: Range<u64>) -> ReviewedMember {
        ReviewedMember { index, bytes }
    }

    #[test]
    fn covers_every_touched_byte_using_only_reviewed_members() {
        let approved = [
            member(3, 4..10),
            member(4, 10..11),
            member(5, 11..13),
            member(6, 13..18),
            member(7, 18..24),
        ];
        let cover = ReviewedPieces::new(&approved, 8, 24).unwrap();
        let (window, sources) = cover.covering(5).unwrap();
        assert_eq!(window, 8..16);
        assert_eq!(
            sources
                .iter()
                .map(|member| member.index)
                .collect::<Vec<_>>(),
            [3, 4, 5, 6]
        );
        assert!(cover.covering(2).is_none());

        let gap = [member(3, 4..10), member(5, 11..13), member(6, 13..18)];
        assert!(
            ReviewedPieces::new(&gap, 8, 24)
                .unwrap()
                .covering(5)
                .is_none()
        );
        assert!(
            ReviewedPieces::new(&approved[..3], 8, 24)
                .unwrap()
                .covering(5)
                .is_none()
        );
        assert!(
            ReviewedPieces::new(&approved[2..], 8, 24)
                .unwrap()
                .covering(5)
                .is_none()
        );
    }

    #[test]
    fn rejects_ambiguous_geometry_and_accepts_a_short_final_piece() {
        assert!(ReviewedPieces::new(&[member(0, 8..12), member(0, 12..16)], 8, 16).is_none());
        assert!(ReviewedPieces::new(&[member(0, 8..12), member(1, 11..16)], 8, 16).is_none());
        assert!(ReviewedPieces::new(&[member(1, 8..12), member(0, 12..16)], 8, 16).is_none());
        assert!(ReviewedPieces::new(&[member(0, 8..8)], 8, 16).is_none());
        assert!(ReviewedPieces::new(&[member(0, 8..17)], 8, 16).is_none());
        assert!(ReviewedPieces::new(&[member(0, 8..16)], 0, 16).is_none());

        let approved = [member(1, 8..13)];
        let (window, _) = ReviewedPieces::new(&approved, 8, 13)
            .unwrap()
            .covering(1)
            .unwrap();
        assert_eq!(window, 8..13);

        let approved = [member(2, (u64::MAX - 7)..u64::MAX)];
        let (window, _) = ReviewedPieces::new(&approved, 8, u64::MAX)
            .unwrap()
            .covering(2)
            .unwrap();
        assert_eq!(window, (u64::MAX - 7)..u64::MAX);
    }
}
