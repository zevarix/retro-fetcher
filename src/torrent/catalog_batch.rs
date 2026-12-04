//! Bound metadata-only checks for unique catalog members, grouped by torrent.

use std::collections::{BTreeMap, HashMap};
use std::io::{self, Write};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use librqbit::ListOnlyResponse;

use super::{
    MAX_FILE_BYTES, TorrentFile, check_stopped, portable_relative_path, resolve_with_timeout,
    runtime, start_session,
};

pub(crate) const MAX_BATCH_TORRENTS: usize = 16;
pub(crate) const MAX_BATCH_MEMBERS: usize = 8_192;
const BATCH_TIMEOUT: Duration = Duration::from_secs(90);
const GROUP_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const BATCH_LIMIT: &str =
    "Torrent metadata check reached its batch limit. Retry the remaining candidates.";

pub(crate) struct CatalogMember {
    pub(crate) row: usize,
    pub(crate) path: String,
    pub(crate) expected_index: Option<usize>,
}

pub(crate) type CatalogGroups = BTreeMap<String, Vec<CatalogMember>>;
pub(crate) type MemberChecks = BTreeMap<usize, Result<TorrentFile, &'static str>>;

pub(crate) fn inspect(
    groups: &CatalogGroups,
    stopped: &AtomicBool,
    output: &mut impl Write,
    completed: &mut MemberChecks,
) -> io::Result<()> {
    if groups.is_empty() {
        return Ok(());
    }
    check_stopped(stopped)?;
    let directory = tempfile::tempdir()?;
    runtime()?.block_on(async {
        let session = start_session(directory.path(), true).await?;
        let result = async {
            let deadline = Instant::now() + BATCH_TIMEOUT;
            for (group, (hash, members)) in groups.iter().enumerate() {
                check_stopped(stopped)?;
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    completed.extend(members.iter().map(|member| (member.row, Err(BATCH_LIMIT))));
                    continue;
                }
                writeln!(output, "Checking torrent {}/{} ({} file candidates)", group + 1, groups.len(), members.len())?;
                output.flush()?;
                match resolve_with_timeout(&session, hash, &[], stopped, remaining.min(GROUP_TIMEOUT)).await {
                    Ok(listing) => completed.extend(check_members(&listing, members)),
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => return Err(error),
                    Err(_) => {
                        completed.extend(members.iter().map(|member| {
                            (member.row, Err("Torrent metadata is unavailable. Retry this candidate when peers are reachable."))
                        }));
                    }
                }
            }
            Ok(())
        }
        .await;
        session.stop().await;
        result
    })
}

fn check_members(listing: &ListOnlyResponse, members: &[CatalogMember]) -> MemberChecks {
    let mut by_path: HashMap<&str, Option<Result<TorrentFile, &'static str>>> = members
        .iter()
        .map(|member| (member.path.as_str(), None))
        .collect();
    let piece_size = u64::from(listing.info.info().piece_length);
    let torrent_bytes = listing.info.lengths().total_length();
    let hash = listing.info_hash.as_string();
    let mut path = String::new();
    for (index, file) in listing.info.iter_file_details_ext().enumerate() {
        if write_path(&mut path, file.details.filename.iter_components_bytes()).is_none() {
            continue;
        }
        let Some(result) = by_path.get_mut(path.as_str()) else {
            continue;
        };
        if result.is_some() {
            *result = Some(Err(
                "Torrent metadata contains multiple files at the MiNERVA catalog path.",
            ));
            continue;
        }
        let attrs = file.details.attrs();
        *result = Some(
            if attrs.symlink
                || attrs.padding
                || file.details.len == 0
                || file.details.len > MAX_FILE_BYTES
                || portable_relative_path(&path).is_none()
            {
                Err("The catalog member is not a supported regular torrent file.")
            } else if !owns_its_pieces(file.offset, file.details.len, piece_size, torrent_bytes) {
                // Selection can change after checking metadata. Do not assume the
                // user will also approve any adjacent member sharing these pieces.
                Err(
                    "Torrent boundary pieces include neighboring files. Keep this member for individual review.",
                )
            } else {
                Ok(TorrentFile {
                    info_hash: hash.clone(),
                    index,
                    path: path.clone(),
                    size: file.details.len,
                })
            },
        );
    }
    members
        .iter()
        .map(|member| {
            let result = by_path
                .get(member.path.as_str())
                .and_then(Option::as_ref)
                .cloned()
                .unwrap_or(Err(
                    "Torrent metadata does not contain the exact MiNERVA catalog path.",
                ))
                .and_then(|file| {
                    if member
                        .expected_index
                        .is_some_and(|index| index != file.index)
                    {
                        Err("Torrent metadata does not match the MiNERVA catalog index.")
                    } else {
                        Ok(file)
                    }
                });
            (member.row, result)
        })
        .collect()
}

fn owns_its_pieces(start: u64, len: u64, piece_size: u64, total: u64) -> bool {
    piece_size != 0
        && start.is_multiple_of(piece_size)
        && start
            .checked_add(len)
            .is_some_and(|end| end <= total && (end == total || end.is_multiple_of(piece_size)))
}

fn write_path<'a>(path: &mut String, components: impl Iterator<Item = &'a [u8]>) -> Option<()> {
    path.clear();
    for component in components {
        let component = std::str::from_utf8(component).ok()?;
        if component.is_empty() || component.contains(['/', '\\']) {
            return None;
        }
        if !path.is_empty() {
            path.push('/');
        }
        path.push_str(component);
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_only_preselects_members_owning_their_boundary_pieces() {
        assert!(owns_its_pieces(16, 16, 16, 57));
        assert!(owns_its_pieces(48, 9, 16, 57));
        assert!(!owns_its_pieces(15, 17, 16, 57));
        assert!(!owns_its_pieces(16, 15, 16, 57));
        assert!(!owns_its_pieces(48, 10, 16, 57));
        assert!(!owns_its_pieces(0, 16, 0, 57));
    }
}
