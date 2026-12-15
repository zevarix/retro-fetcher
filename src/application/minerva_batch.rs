use std::collections::HashSet;
use std::io::{self, ErrorKind, Write};

use crate::torrent::catalog_batch::{
    self, BATCH_LIMIT, CatalogGroups, CatalogMember, MAX_BATCH_MEMBERS, MAX_BATCH_TORRENTS,
    MemberChecks,
};

use super::{
    DiscoveryControl, DiscoveryProgress, ProviderLocator, SearchNote, Session, SourceId,
    SourcePreferences,
};

impl Session {
    /// Prepare unambiguous MiNERVA matches by checking peer metadata only.
    pub fn find_and_check_minerva(
        &mut self,
        preferences: &SourcePreferences,
        output: &mut impl Write,
        control: DiscoveryControl<'_>,
    ) -> io::Result<()> {
        if !preferences.is_enabled(SourceId::BitTorrentMagnet)
            || preferences.minerva_scopes().next().is_none()
        {
            return Err(io::Error::other(
                "Enable a MiNERVA catalog and BitTorrent magnet links to check torrent metadata",
            ));
        }
        control.check_stopped()?;
        self.minerva_review.discard_unselected_checks(&self.plan);
        let DiscoveryControl {
            stopped,
            on_progress,
        } = control;
        let mut cache = super::DiscoveryCache::default();
        self.search_using(
            preferences,
            output,
            Some(DiscoveryControl {
                stopped,
                on_progress: &mut *on_progress,
            }),
            Some(crate::discover_command::DiscoveryMode::PeerChecks(
                &mut cache,
            )),
        )?;
        self.check_minerva_batch(
            output,
            DiscoveryControl {
                stopped,
                on_progress,
            },
            |groups, output, completed| {
                catalog_batch::inspect(&cache.minerva.metadata, groups, stopped, output, completed)
            },
        )
    }

    /// Continue unresolved catalog lookups and check their exact torrent metadata.
    /// Earlier selections and candidate reviews remain intact while internal batches advance.
    pub fn find_and_check_remaining_minerva(
        &mut self,
        preferences: &SourcePreferences,
        output: &mut impl Write,
        control: DiscoveryControl<'_>,
    ) -> io::Result<()> {
        self.find_remaining_with_cache(
            preferences,
            output,
            control,
            &mut super::DiscoveryCache::default(),
        )
    }

    /// Reuse immutable system listings within this one multi-catalog operation.
    pub fn find_remaining_with_cache(
        &mut self,
        preferences: &SourcePreferences,
        output: &mut impl Write,
        control: DiscoveryControl<'_>,
        cache: &mut super::DiscoveryCache,
    ) -> io::Result<()> {
        if !preferences.is_enabled(SourceId::BitTorrentMagnet)
            || preferences.minerva_scopes().next().is_none()
        {
            return Err(io::Error::other(
                "Enable a MiNERVA catalog and BitTorrent magnet links to check torrent metadata",
            ));
        }
        control.check_stopped()?;
        let DiscoveryControl {
            stopped,
            on_progress,
        } = control;
        self.search_remaining_using(
            preferences,
            output,
            DiscoveryControl {
                stopped,
                on_progress: &mut *on_progress,
            },
            Some(crate::discover_command::DiscoveryMode::PeerChecks(cache)),
        )?;
        self.check_minerva_batch(
            output,
            DiscoveryControl {
                stopped,
                on_progress,
            },
            |groups, output, completed| {
                catalog_batch::inspect(&cache.minerva.metadata, groups, stopped, output, completed)
            },
        )
    }

    fn check_minerva_batch<W: Write>(
        &mut self,
        output: &mut W,
        control: DiscoveryControl<'_>,
        mut inspect: impl FnMut(&CatalogGroups, &mut W, &mut MemberChecks) -> io::Result<()>,
    ) -> io::Result<()> {
        control.check_stopped()?;
        (control.on_progress)(DiscoveryProgress::CheckingTorrentMetadata);
        // Internal batches bound work and retained metadata, not the user's search.
        // A completed batch automatically advances any candidates it could not reach.
        loop {
            control.check_stopped()?;
            let mut groups = CatalogGroups::new();
            let mut queued = 0;
            let mut pending = 0;
            let eligible_rows: HashSet<_> = self
                .review_rows()
                .filter(|row| !row.skipped && !row.warning && row.provider.is_none())
                .filter_map(|row| row.index)
                .collect();
            for (row, note) in self.evidence.iter_mut().enumerate() {
                if !eligible_rows.contains(&row) {
                    continue;
                }
                let SearchNote::Minerva(listing) = note else {
                    continue;
                };
                if listing.truncated || (listing.review_reason.is_some() && !listing.deferred) {
                    continue;
                }
                listing.deferred = false;
                let [candidate] = listing.candidates.as_slice() else {
                    listing.review_reason =
                        Some("Several MiNERVA candidates need individual review.");
                    continue;
                };
                let Some(path) = candidate.path.strip_prefix("./") else {
                    listing.review_reason = Some("The MiNERVA catalog member path is invalid.");
                    continue;
                };
                pending += 1;
                if queued == MAX_BATCH_MEMBERS
                    || (groups.len() == MAX_BATCH_TORRENTS
                        && !groups.contains_key(&candidate.info_hash))
                {
                    listing.review_reason = Some(BATCH_LIMIT);
                    listing.deferred = true;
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
            let result = inspect(&groups, output, &mut checks);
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
                        if let std::collections::btree_map::Entry::Vacant(entry) =
                            checks.entry(member.row)
                        {
                            entry.insert(Err(reason));
                            if let Some(SearchNote::Minerva(listing)) =
                                self.evidence.get_mut(member.row)
                            {
                                listing.deferred = true;
                            }
                        }
                    }
                }
            }
            let ready = self.apply_minerva_checks(checks)?;
            result?;
            writeln!(
                output,
                "{ready} torrent members ready out of {queued} queued for metadata checks."
            )?;
            let remaining = eligible_rows
                .iter()
                .filter(|&&row| {
                    matches!(
                        self.evidence.get(row),
                        Some(SearchNote::Minerva(listing))
                            if listing.deferred && listing.review_reason == Some(BATCH_LIMIT)
                    )
                })
                .count();
            if remaining == 0 {
                return Ok(());
            }
            if remaining >= pending {
                // Retrying an unchanged set would spin forever. Preserve candidates
                // with an actionable resource error instead of pretending they were checked.
                // Only classify candidates actually attempted in this batch.
                // Later groups must still get their turn, even if the first
                // group could not make progress.
                for member in groups.values().flatten() {
                    if let Some(SearchNote::Minerva(listing)) = self.evidence.get_mut(member.row)
                        && listing.deferred
                        && listing.review_reason == Some(BATCH_LIMIT)
                    {
                        listing.deferred = false;
                        listing.review_reason = Some(
                            "Torrent metadata review cannot advance within its supported resource bounds. Review this candidate individually.",
                        );
                    }
                }
            }
            writeln!(
                output,
                "Continuing metadata checks for {remaining} remaining candidates."
            )?;
        }
    }

    fn apply_minerva_checks(&mut self, mut checks: MemberChecks) -> io::Result<usize> {
        let mut checked_rows = HashSet::new();
        let mut retained_bytes = self.minerva_review.retained_bytes();
        for (row, rom) in self
            .plan
            .sets()
            .iter()
            .flat_map(|set| &set.roms)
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
            let member = match result {
                Ok(member)
                    if candidate.path.strip_prefix("./") == Some(member.file.path.as_str())
                        && candidate.info_hash == member.file.info_hash
                        && candidate
                            .file_index
                            .is_none_or(|index| index == member.file.index)
                        && member.file.validate().is_ok() =>
                {
                    member
                }
                Ok(_) => {
                    listing.review_reason =
                        Some("Torrent metadata does not match the exact MiNERVA catalog member.");
                    continue;
                }
                Err(reason) => {
                    listing.review_reason = Some(reason);
                    listing.deferred |= reason == BATCH_LIMIT;
                    continue;
                }
            };
            if let Some(reason) = rom.torrent_review_reason(&member.file) {
                listing.review_reason = Some(reason);
                continue;
            }
            if crate::download::portable_relative_path(&rom.name).is_none() {
                listing.review_reason =
                    Some("This file name cannot be used as a portable output path");
                continue;
            }
            if self.minerva_review.record(row, member, &mut retained_bytes) {
                checked_rows.insert(row);
            } else {
                listing.review_reason = Some(
                    "The retained torrent review reached its supported capacity. Review the remaining candidates separately.",
                );
                listing.deferred = false;
            }
        }
        if !checked_rows.is_empty() {
            self.mark_selection_changed()?;
        }
        Ok(self
            .plan
            .sets()
            .iter()
            .flat_map(|set| &set.roms)
            .enumerate()
            .filter(|(row, rom)| {
                checked_rows.contains(row)
                    && matches!(rom.source, Some(ProviderLocator::BitTorrent(_)))
            })
            .count())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discover_command::MinervaListing;
    use crate::minerva::{Candidate, CandidateOrigin};
    use crate::torrent::{TorrentFile, catalog_batch::CheckedMember};
    use std::sync::atomic::AtomicBool;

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
                deferred: false,
                review_reason: truncated
                    .then_some("Incomplete results. Review candidates individually."),
            }))
        };
        let candidate = |id, name| Candidate {
            id,
            path: format!("./No-Intro/Example/{name}.zip"),
            info_hash: hash.clone(),
            file_index: None,
            origin: CandidateOrigin::Directory,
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
        let mut progress = Vec::new();
        let interrupted = session
            .check_minerva_batch(
                &mut Vec::new(),
                DiscoveryControl {
                    stopped: &AtomicBool::new(false),
                    on_progress: &mut |event| progress.push(event),
                },
                |groups, _, results| {
                    assert_eq!(groups.len(), 1);
                    let members = &groups[&hash];
                    assert_eq!(
                        members.iter().map(|member| member.row).collect::<Vec<_>>(),
                        [0, 1, 4]
                    );
                    results.insert(
                        0,
                        Ok(CheckedMember {
                            file: TorrentFile {
                                info_hash: hash.clone(),
                                index: 17,
                                path: members[0].path.clone(),
                                size: 16,
                            },
                            companions: Vec::new(),
                            transfer_bytes: 16,
                        }),
                    );
                    results.insert(1, Err("Torrent boundary pieces include neighboring files."));
                    Err(io::Error::new(ErrorKind::Interrupted, "stopped"))
                },
            )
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
        assert_eq!(progress, [DiscoveryProgress::CheckingTorrentMetadata]);
        assert_eq!(
            rows[4].unresolved_discovery,
            Some(super::super::UnresolvedDiscovery::Deferred)
        );
        assert!(session.has_remaining_discovery());
        let first_source = session.plan.sets()[0].roms[0].source.clone();
        session.check_minerva_batch(
            &mut io::sink(),
            DiscoveryControl {
                stopped: &AtomicBool::new(false),
                on_progress: &mut |_| {},
            },
            |groups, _, results| {
                let members = &groups[&hash];
                assert_eq!(
                    members.iter().map(|member| member.row).collect::<Vec<_>>(),
                    [4]
                );
                results.insert(
                    4,
                    Ok(CheckedMember {
                        file: TorrentFile {
                            info_hash: hash.clone(),
                            index: 18,
                            path: members[0].path.clone(),
                            size: 16,
                        },
                        companions: Vec::new(),
                        transfer_bytes: 16,
                    }),
                );
                Ok(())
            },
        )?;
        assert_eq!(session.plan.sets()[0].roms[0].source, first_source);
        assert!(
            session
                .review_rows()
                .nth(1)
                .unwrap()
                .review_reason
                .unwrap()
                .contains("boundary pieces")
        );
        assert!(session.review_rows().nth(4).unwrap().provider.is_some());
        assert!(!session.has_remaining_discovery());
        Ok(())
    }

    #[test]
    fn cancellation_before_metadata_leaves_the_phase_unstarted() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let dat = root.path().join("batch.dat");
        std::fs::write(
            &dat,
            r#"<datafile><game name="Sample"><rom name="sample.gb" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/></game></datafile>"#,
        )?;
        let mut session = Session::open_dat(&dat)?;
        let error = session
            .check_minerva_batch(
                &mut Vec::new(),
                DiscoveryControl {
                    stopped: &AtomicBool::new(true),
                    on_progress: &mut |_| panic!("cancelled before entering the metadata phase"),
                },
                |_, _, _| panic!("cancelled before contacting peers"),
            )
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Interrupted);
        Ok(())
    }
}

/// Exercise the production discovery and portable review path with an actual
/// full DAT. This contacts public catalogs and peers for metadata only.
#[cfg(test)]
#[test]
#[ignore = "requires a pinned full DAT with more than one batch of eligible torrent members and live peer metadata"]
fn live_multi_batch_review() -> Result<(), Box<dyn std::error::Error>> {
    use std::sync::atomic::AtomicBool;

    let path = std::path::PathBuf::from(std::env::var("FETCHER_LARGE_DAT")?);
    let expected = std::env::var("FETCHER_LARGE_DAT_SHA256")?;
    let mut session = Session::open_dat(&path)?;
    assert_eq!(session.plan.catalog().sha256, expected);
    let preferences = SourcePreferences::default();
    let mut cache = super::DiscoveryCache::default();
    session.find_remaining_with_cache(
        &preferences,
        &mut io::sink(),
        DiscoveryControl {
            stopped: &AtomicBool::new(false),
            on_progress: &mut |_| {},
        },
        &mut cache,
    )?;
    for observation in cache.take_observations() {
        eprintln!("{observation}");
    }
    let status = session.source_readiness(&preferences);
    eprintln!("{status:?}");
    assert_eq!(status.remaining_discovery(), 0);
    let review = session
        .torrent_batch_review()
        .ok_or("No reviewed targets")?;
    eprintln!(
        "{} targets, {} boundary members",
        review.targets.len(),
        review.companions.len()
    );
    assert!(review.targets.len() > MAX_BATCH_MEMBERS);
    let folder = tempfile::tempdir()?;
    let saved = folder.path().join("checked.json");
    session.export_plan(&saved)?;
    let reopened = Session::open_plan(&saved)?;
    let loaded = reopened
        .torrent_batch_review()
        .ok_or("Missing saved review")?;
    assert_eq!(loaded.targets, review.targets);
    assert_eq!(loaded.companions, review.companions);
    Ok(())
}
