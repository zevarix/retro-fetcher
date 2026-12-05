//! Check explicit member approvals against the raw, current torrent metadata.

use std::io;
use std::ops::Range;

use librqbit::{ByteBufOwned, FileDetails, ListOnlyResponse};

use super::piece_coverage::{ReviewedMember, ReviewedPieces, piece_window};
use super::{TorrentFile, invalid};

pub(super) struct PieceReview<'a> {
    files: Vec<PieceMember<'a>>,
    hash: String,
    piece_size: u64,
    total: u64,
}

pub(super) struct PieceMember<'a> {
    pub(super) details: FileDetails<'a, ByteBufOwned>,
    bytes: Range<u64>,
}

impl<'a> PieceReview<'a> {
    /// Index the file order and byte offsets once for the bounded peer listing.
    pub(super) fn new(listing: &'a ListOnlyResponse) -> io::Result<Self> {
        let mut files = Vec::new();
        let mut total = 0_u64;
        for details in listing.info.iter_file_details() {
            let end = total
                .checked_add(details.len)
                .ok_or_else(|| invalid("Torrent file lengths overflow"))?;
            files.push(PieceMember {
                details,
                bytes: total..end,
            });
            total = end;
        }
        let piece_size = u64::from(listing.info.info().piece_length);
        let hashes = listing.info.info().pieces.as_ref();
        if piece_size == 0
            || total != listing.info.lengths().total_length()
            || !hashes.len().is_multiple_of(20)
            || Some(hashes.len() / 20) != usize::try_from(total.div_ceil(piece_size)).ok()
        {
            return Err(invalid(
                "Torrent file lengths disagree with the piece hashes",
            ));
        }
        Ok(Self {
            files,
            hash: listing.info_hash.as_string(),
            piece_size,
            total,
        })
    }

    pub(super) fn files(&self) -> &[PieceMember<'a>] {
        &self.files
    }

    /// Find the metadata indices that may supply bytes of the target's pieces.
    /// Empty ranges inside the window do not contribute bytes.
    pub(super) fn touched_files(&self, index: usize) -> Option<Range<usize>> {
        let bytes = &self.files.get(index)?.bytes;
        let window = piece_window(bytes, self.piece_size, self.total)?;
        let first = self
            .files
            .partition_point(|file| file.bytes.end <= window.start);
        let end = self
            .files
            .partition_point(|file| file.bytes.start < window.end);
        Some(first..end)
    }

    /// Check the target and its exact piece window. The other reviewed
    /// locators may share its hash and must exclude the target itself.
    /// An empty slice still requires every touched byte to belong to the target.
    pub(super) fn verify(
        &self,
        target: &TorrentFile,
        other_reviewed: &[&TorrentFile],
    ) -> io::Result<Range<u64>> {
        let file = self
            .files
            .get(target.index)
            .ok_or_else(|| invalid("Reviewed torrent index is out of bounds"))?;
        let target_member = self.exact_member(target, file)?;
        let window = piece_window(&target_member.bytes, self.piece_size, self.total)
            .ok_or_else(|| invalid("Torrent piece boundaries are invalid"))?;
        let mut reviewed = vec![target_member];
        for locator in other_reviewed {
            let Some(file) = self.files.get(locator.index) else {
                continue;
            };
            let bytes = &file.bytes;
            if !bytes.is_empty() && bytes.start < window.end && bytes.end > window.start {
                reviewed.push(self.exact_member(locator, file)?);
            }
        }
        reviewed.sort_unstable_by_key(|member| member.index);
        ReviewedPieces::new(&reviewed, self.piece_size, self.total)
            .and_then(|pieces| pieces.covering(target.index))
            .map(|(window, _)| window)
            .ok_or_else(|| {
                invalid("Torrent boundary pieces include bytes outside the reviewed files")
            })
    }

    pub(super) fn exact(&self, file: &TorrentFile) -> io::Result<ReviewedMember> {
        self.exact_member(
            file,
            self.files
                .get(file.index)
                .ok_or_else(|| invalid("Reviewed torrent index is out of bounds"))?,
        )
    }

    pub(super) fn approved(&self, files: &[&TorrentFile]) -> Vec<ReviewedMember> {
        let mut members: Vec<_> = files
            .iter()
            .filter_map(|file| self.exact(file).ok())
            .collect();
        members.sort_unstable_by_key(|member| member.index);
        members
    }

    pub(super) fn cover<'b>(&self, members: &'b [ReviewedMember]) -> Option<ReviewedPieces<'b>> {
        ReviewedPieces::new(members, self.piece_size, self.total)
    }

    fn exact_member(
        &self,
        locator: &TorrentFile,
        file: &PieceMember<'_>,
    ) -> io::Result<ReviewedMember> {
        locator.validate()?;
        if locator.info_hash != self.hash
            || locator.size != file.details.len
            || !is_regular_member(&file.details)
            || !file
                .details
                .filename
                .iter_components_bytes()
                .eq(locator.path.split('/').map(str::as_bytes))
        {
            return Err(invalid(
                "Torrent metadata does not match the reviewed piece member",
            ));
        }
        Ok(ReviewedMember {
            index: locator.index,
            bytes: file.bytes.clone(),
        })
    }
}

pub(super) fn is_regular_member(file: &FileDetails<'_, ByteBufOwned>) -> bool {
    let attrs = file.attrs();
    !attrs.symlink && !attrs.padding && file.symlink_path.is_none()
}

#[cfg(test)]
pub(super) mod tests {
    use std::fmt::Write;

    use librqbit::CloneToOwned;

    use super::*;

    pub(in crate::torrent) fn listing(files: &[(&str, usize, &str)]) -> ListOnlyResponse {
        let total: usize = files.iter().map(|(_, len, _)| len).sum();
        listing_with_hash_count(files, total.div_ceil(8) * 20)
    }

    fn listing_with_hash_count(
        files: &[(&str, usize, &str)],
        hash_bytes: usize,
    ) -> ListOnlyResponse {
        let mut bytes = String::from("d4:infod5:filesl");
        for (path, len, attrs) in files {
            bytes.push('d');
            if !attrs.is_empty() {
                write!(bytes, "4:attr{}:{attrs}", attrs.len()).unwrap();
            }
            write!(bytes, "6:lengthi{len}e4:pathl").unwrap();
            for component in path.split('/') {
                write!(bytes, "{}:{component}", component.len()).unwrap();
            }
            bytes.push_str("ee");
        }
        let piece_hashes = "0".repeat(hash_bytes);
        write!(
            bytes,
            "e4:name7:fixture12:piece lengthi8e6:pieces{}:{piece_hashes}ee",
            piece_hashes.len()
        )
        .unwrap();
        let metadata = librqbit::torrent_from_bytes(bytes.as_bytes())
            .unwrap()
            .clone_to_owned(None);
        ListOnlyResponse {
            info_hash: metadata.info_hash,
            info: metadata.info.data.validate().unwrap(),
            only_files: None,
            output_folder: Default::default(),
            seen_peers: Vec::new(),
            torrent_bytes: bytes.into(),
        }
    }

    fn locator(listing: &ListOnlyResponse, index: usize, path: &str, size: u64) -> TorrentFile {
        TorrentFile {
            info_hash: listing.info_hash.as_string(),
            index,
            path: path.into(),
            size,
        }
    }

    #[test]
    fn verifies_all_intersecting_reviewed_ranges_and_the_short_final_piece() {
        let listing = listing(&[
            ("before.bin", 4, ""),
            ("prefix.bin", 6, ""),
            ("tiny.bin", 1, ""),
            ("nested/Target.bin", 2, ""),
            ("suffix.bin", 5, ""),
            ("later.bin", 6, ""),
            ("final.bin", 5, ""),
        ]);
        let review = PieceReview::new(&listing).unwrap();
        let target = locator(&listing, 3, "nested/Target.bin", 2);
        let prefix = locator(&listing, 1, "prefix.bin", 6);
        let tiny = locator(&listing, 2, "tiny.bin", 1);
        let suffix = locator(&listing, 4, "suffix.bin", 5);
        let final_member = locator(&listing, 6, "final.bin", 5);
        assert_eq!(
            review.verify(&target, &[&suffix, &prefix, &tiny]).unwrap(),
            8..16
        );
        assert_eq!(review.verify(&final_member, &[]).unwrap(), 24..29);
        assert!(review.verify(&target, &[]).is_err());
        assert!(review.verify(&target, &[&prefix, &suffix]).is_err());
        assert!(review.verify(&target, &[&prefix, &tiny]).is_err());
        assert!(
            review
                .verify(&target, &[&prefix, &tiny, &suffix, &suffix])
                .is_err()
        );
    }

    #[test]
    fn rejects_a_stale_index_path_size_or_info_hash_for_a_touched_member() {
        let listing = listing(&[("nested/Left.bin", 4, ""), ("target.bin", 4, "")]);
        let review = PieceReview::new(&listing).unwrap();
        let target = locator(&listing, 1, "target.bin", 4);
        let left = locator(&listing, 0, "nested/Left.bin", 4);
        assert_eq!(review.verify(&target, &[&left]).unwrap(), 0..8);
        assert!(review.verify(&left, &[&left]).is_err());
        for stale in [
            locator(&listing, 2, &left.path, left.size),
            locator(&listing, left.index, "nested/left.bin", left.size),
            locator(&listing, left.index, &left.path, left.size + 1),
            TorrentFile {
                info_hash: "0".repeat(40),
                ..left.clone()
            },
        ] {
            assert!(review.verify(&target, &[&stale]).is_err());
            assert!(review.verify(&stale, &[&target]).is_err());
        }
    }

    #[test]
    fn rejects_padding_symlinks_and_nonportable_reviewed_paths() {
        for (path, attrs) in [("pad.bin", "p"), ("link.bin", "l"), ("CON", "")] {
            let listing = listing(&[(path, 4, attrs), ("target.bin", 4, "")]);
            let review = PieceReview::new(&listing).unwrap();
            let target = locator(&listing, 1, "target.bin", 4);
            let forbidden = locator(&listing, 0, path, 4);
            assert!(review.verify(&target, &[&forbidden]).is_err());
        }
    }

    #[test]
    fn requires_exactly_one_hash_per_piece() {
        let files = [("a.bin", 8, ""), ("tail.bin", 1, "")];
        for hash_bytes in [20, 39, 41, 60] {
            let listing = listing_with_hash_count(&files, hash_bytes);
            assert!(PieceReview::new(&listing).is_err());
        }
        assert!(PieceReview::new(&listing(&files)).is_ok());
    }
}
