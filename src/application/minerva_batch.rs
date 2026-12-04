use std::fmt;
use std::io::{self, ErrorKind, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::torrent::catalog_batch::{
    self, BATCH_LIMIT, CatalogGroups, CatalogMember, MAX_BATCH_MEMBERS, MAX_BATCH_TORRENTS,
    MemberChecks,
};

use super::{ProviderLocator, SearchNote, Session, SourceId, SourcePreferences};

impl Session {
    /// Prepare unambiguous MiNERVA matches by checking peer metadata only.
    pub fn find_and_check_minerva(
        &mut self,
        preferences: &SourcePreferences,
        stopped: &AtomicBool,
        output: &mut impl Write,
    ) -> io::Result<()> {
        if !preferences.is_enabled(SourceId::BitTorrentMagnet)
            || preferences.minerva_scopes().next().is_none()
        {
            return Err(io::Error::other(
                "Enable a MiNERVA catalog and BitTorrent magnet links to check torrent metadata",
            ));
        }
        let mut output = SearchOutput { output, stopped };
        output.flush().map_err(batch_error)?;
        self.search(preferences, &mut output).map_err(batch_error)?;
        self.check_minerva_batch(&mut output, |groups, output, completed| {
            catalog_batch::inspect(groups, stopped, output, completed)
        })
        .map_err(batch_error)
    }

    fn check_minerva_batch<W: Write>(
        &mut self,
        output: &mut W,
        inspect: impl FnOnce(&CatalogGroups, &mut W, &mut MemberChecks) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut groups = CatalogGroups::new();
        let mut queued = 0;
        for (row, note) in self.evidence.iter_mut().enumerate() {
            let SearchNote::Minerva(listing) = note else {
                continue;
            };
            if listing.truncated {
                continue;
            }
            let [candidate] = listing.candidates.as_slice() else {
                listing.review_reason = Some("Several MiNERVA candidates need individual review.");
                continue;
            };
            let Some(path) = candidate.path.strip_prefix("./") else {
                listing.review_reason = Some("The MiNERVA catalog member path is invalid.");
                continue;
            };
            if queued == MAX_BATCH_MEMBERS
                || (groups.len() == MAX_BATCH_TORRENTS
                    && !groups.contains_key(&candidate.info_hash))
            {
                listing.review_reason = Some(BATCH_LIMIT);
                continue;
            }
            groups
                .entry(candidate.info_hash.clone())
                .or_default()
                .push(CatalogMember {
                    row,
                    path: path.to_owned(),
                    expected_index: candidate.file_index,
                });
            queued += 1;
        }
        let mut checks = MemberChecks::new();
        let result = inspect(&groups, output, &mut checks).map_err(batch_error);
        if result.is_err() {
            let reason = if result
                .as_ref()
                .is_err_and(|error| error.kind() == ErrorKind::Interrupted)
            {
                "Batch metadata check stopped before reaching this candidate."
            } else {
                "Batch metadata check ended before reaching this candidate."
            };
            for members in groups.values() {
                for member in members {
                    checks.entry(member.row).or_insert(Err(reason));
                }
            }
        }
        let ready = self.apply_minerva_checks(checks);
        result?;
        writeln!(
            output,
            "{ready} torrent members ready out of {queued} queued for metadata checks."
        )
    }

    fn apply_minerva_checks(&mut self, mut checks: MemberChecks) -> usize {
        let mut ready = 0;
        for (row, rom) in self
            .plan
            .sets_mut()
            .iter_mut()
            .flat_map(|set| &mut set.roms)
            .enumerate()
        {
            let Some(result) = checks.remove(&row) else {
                continue;
            };
            let Some(note) = self.evidence.get_mut(row) else {
                continue;
            };
            let SearchNote::Minerva(listing) = note else {
                continue;
            };
            let [candidate] = listing.candidates.as_slice() else {
                continue;
            };
            if listing.truncated || rom.skipped || rom.source.is_some() {
                continue;
            }
            let file = match result {
                Ok(file)
                    if candidate.path.strip_prefix("./") == Some(file.path.as_str())
                        && candidate.info_hash == file.info_hash
                        && candidate.file_index.is_none_or(|index| index == file.index)
                        && file.validate().is_ok() =>
                {
                    file
                }
                Ok(_) => {
                    listing.review_reason =
                        Some("Torrent metadata does not match the exact MiNERVA catalog member.");
                    continue;
                }
                Err(reason) => {
                    listing.review_reason = Some(reason);
                    continue;
                }
            };
            if let Some(reason) = rom.torrent_review_reason(&file) {
                listing.review_reason = Some(reason);
                continue;
            }
            rom.source = Some(ProviderLocator::BitTorrent(file));
            rom.evidence = None;
            self.saved_sources[row] = true;
            self.checked_sources.record_search_check(row, Ok(()));
            *note = SearchNote::Candidate("Torrent file metadata checked");
            ready += 1;
        }
        if ready != 0 {
            self.mark_selection_changed();
        }
        ready
    }
}

struct SearchOutput<'a, W> {
    output: &'a mut W,
    stopped: &'a AtomicBool,
}

// Write::write_all retries Interrupted. Restore Interrupted only when the
// cancellation has returned from the Write boundary.
#[derive(Debug)]
struct SearchStopped;

impl fmt::Display for SearchStopped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Batch search stopped")
    }
}

impl std::error::Error for SearchStopped {}

fn batch_error(error: io::Error) -> io::Error {
    if error
        .get_ref()
        .is_some_and(|inner| inner.is::<SearchStopped>())
    {
        io::Error::new(ErrorKind::Interrupted, error)
    } else {
        error
    }
}

impl<W> SearchOutput<'_, W> {
    fn check_running(&self) -> io::Result<()> {
        if self.stopped.load(Ordering::Relaxed) {
            return Err(io::Error::other(SearchStopped));
        }
        Ok(())
    }
}

impl<W: Write> Write for SearchOutput<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.check_running()?;
        self.output.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.check_running()?;
        self.output.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discover_command::MinervaListing;
    use crate::minerva::Candidate;
    use crate::torrent::TorrentFile;

    #[test]
    fn batch_keeps_checked_rows_and_reports_exceptions_when_stopped() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let dat = root.path().join("batch.dat");
        let mut dat_contents = String::from("<datafile>");
        for name in [
            "first",
            "boundary",
            "ambiguous",
            "skipped",
            "waiting",
            "incomplete",
        ] {
            use std::fmt::Write as _;
            let _ = write!(
                dat_contents,
                "<game name=\"{name}\"><rom name=\"{name}.bin\" size=\"3\" md5=\"900150983cd24fb0d6963f7d28e17f72\"/></game>"
            );
        }
        dat_contents.push_str("</datafile>");
        std::fs::write(&dat, dat_contents)?;
        let mut session = Session::open_dat(&dat)?;
        session.set_skipped(3, true)?;
        let hash = "0".repeat(40);
        let listing = |candidates, truncated: bool| {
            SearchNote::Minerva(Box::new(MinervaListing {
                source: SourceId::MinervaNoIntro,
                scope: "no-intro".into(),
                candidates,
                truncated,
                review_reason: truncated
                    .then_some("Incomplete results. Review candidates individually."),
            }))
        };
        let candidate = |id, name| Candidate {
            id,
            path: format!("./No-Intro/Example/{name}.zip"),
            info_hash: hash.clone(),
            file_index: None,
        };
        session.evidence = vec![
            listing(vec![candidate(1, "first")], false),
            listing(vec![candidate(2, "boundary")], false),
            listing(
                vec![candidate(3, "ambiguous"), candidate(4, "other")],
                false,
            ),
            SearchNote::Review("Skipped by review"),
            listing(vec![candidate(5, "waiting")], false),
            listing(vec![candidate(6, "incomplete")], true),
        ];
        let interrupted = session
            .check_minerva_batch(&mut Vec::new(), |groups, _, results| {
                assert_eq!(groups.len(), 1);
                let members = &groups[&hash];
                assert_eq!(
                    members.iter().map(|member| member.row).collect::<Vec<_>>(),
                    [0, 1, 4]
                );
                results.insert(
                    0,
                    Ok(TorrentFile {
                        info_hash: hash.clone(),
                        index: 17,
                        path: members[0].path.clone(),
                        size: 16,
                    }),
                );
                results.insert(1, Err("Torrent boundary pieces include neighboring files."));
                Err(io::Error::new(ErrorKind::Interrupted, "stopped"))
            })
            .unwrap_err();
        assert_eq!(interrupted.kind(), ErrorKind::Interrupted);
        let rows = session.review_rows().collect::<Vec<_>>();
        assert_eq!(rows[0].file_path, Some("No-Intro/Example/first.zip"));
        assert!(session.saved_sources[0]);
        assert!(rows[1].review_reason.unwrap().contains("boundary pieces"));
        assert!(rows[2].review_reason.unwrap().contains("individual review"));
        assert!(rows[3].skipped);
        assert!(rows[4].review_reason.unwrap().contains("stopped"));
        assert!(
            rows[5]
                .review_reason
                .unwrap()
                .contains("Incomplete results")
        );
        assert!(rows[5].file_path.is_none());
        assert!(rows[5].has_minerva_candidates);
        assert!(!session.can_download());
        Ok(())
    }

    #[test]
    fn stopped_batch_output_returns_from_write_all_and_formatting() {
        let (send, receive) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let mut sink = Vec::new();
            let stopped = AtomicBool::new(true);
            let mut output = SearchOutput {
                output: &mut sink,
                stopped: &stopped,
            };
            for error in [
                output.write_all(b"stopped").unwrap_err(),
                writeln!(output, "stopped").unwrap_err(),
                output.flush().unwrap_err(),
            ] {
                assert_eq!(error.kind(), ErrorKind::Other);
                assert_eq!(batch_error(error).kind(), ErrorKind::Interrupted);
            }
            assert!(sink.is_empty());
            send.send(()).unwrap();
        });
        receive
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("sticky stop must not cause Write to retry");
        worker.join().unwrap();
        assert_eq!(
            batch_error(io::Error::other("disk write failed")).kind(),
            ErrorKind::Other
        );
    }
}
