//! Source readiness and bounded continuation of unfinished discovery.
use std::io::{self, Write};

use super::{
    DiscoveryControl, ReviewRow, SearchNote, Session, SourcePreferences, UnresolvedDiscovery,
};
use crate::discover_command::{
    DiscoveryProviders, DiscoveryReporting, DiscoverySelection, MAX_CANDIDATE_BYTES,
    search_with_providers_observed,
};
use crate::github_releases::{GithubReleaseListing, GithubReleaseScope, GithubReleases};
use crate::internet_archive::{InternetArchive, ItemListing};

const NOT_SEARCHED: &str = "Not searched yet";

/// Mutually exclusive counts for the current region and current local source policy.
/// These describe source review, never downloaded bytes or current-file verification.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SourceReadiness {
    pub components: usize,
    pub ready: usize,
    pub source_review: usize,
    pub unchecked: usize,
    pub deferred: usize,
    pub no_match: usize,
    pub needs_review: usize,
    pub skipped: usize,
}

impl SourceReadiness {
    pub fn remaining_discovery(self) -> usize {
        self.unchecked + self.deferred
    }

    pub(crate) fn include(&mut self, row: &ReviewRow<'_>) {
        if row.index.is_none() {
            return;
        }
        self.components += 1;
        if row.skipped {
            self.skipped += 1;
        } else if row.warning || row.discovery_needs_review {
            self.needs_review += 1;
        } else if row.source_review.is_some() {
            self.source_review += 1;
        } else if row.provider.is_some() {
            if row.review_reason.is_none() {
                self.ready += 1;
            } else {
                self.needs_review += 1;
            }
        } else {
            match row.unresolved_discovery {
                Some(UnresolvedDiscovery::Unchecked) => self.unchecked += 1,
                Some(UnresolvedDiscovery::Deferred) => self.deferred += 1,
                Some(UnresolvedDiscovery::NoMatch) => self.no_match += 1,
                None => self.needs_review += 1,
            }
        }
    }
}

impl Session {
    pub fn source_readiness(&self, preferences: &SourcePreferences) -> SourceReadiness {
        let mut result = SourceReadiness::default();
        for row in self.review_rows_with_preferences(Some(preferences)) {
            result.include(&row);
        }
        result
    }

    /// Restored source-less rows are unknown until searched again: a portable
    /// plan deliberately does not claim to retain past provider search results.
    pub fn has_remaining_discovery(&self) -> bool {
        self.review_rows().any(|row| {
            !row.skipped
                && !row.warning
                && !row.discovery_needs_review
                && row.provider.is_none()
                && matches!(
                    row.unresolved_discovery,
                    Some(UnresolvedDiscovery::Unchecked | UnresolvedDiscovery::Deferred)
                )
        })
    }

    /// Search only still-unchecked/deferred rows, keeping earlier proposals,
    /// deliberate selections, ambiguities and no-match evidence intact.
    /// Per-request timeouts and provider failures remain distinct from internal cache windows.
    pub fn search_remaining_observed(
        &mut self,
        preferences: &SourcePreferences,
        output: &mut impl Write,
        control: DiscoveryControl<'_>,
    ) -> io::Result<()> {
        self.search_remaining_using(preferences, output, control, None)
    }

    /// Keep provider requests and rate limits shared across a listing-only search.
    pub fn search_remaining_with_cache(
        &mut self,
        preferences: &SourcePreferences,
        output: &mut impl Write,
        control: DiscoveryControl<'_>,
        cache: &mut super::DiscoveryCache,
    ) -> io::Result<()> {
        self.search_remaining_using(
            preferences,
            output,
            control,
            Some(crate::discover_command::DiscoveryMode::Listings(cache)),
        )
    }

    pub(super) fn search_remaining_using(
        &mut self,
        preferences: &SourcePreferences,
        output: &mut impl Write,
        control: DiscoveryControl<'_>,
        cache: Option<crate::discover_command::DiscoveryMode<'_>>,
    ) -> io::Result<()> {
        let archive = InternetArchive::new();
        let github = GithubReleases::new();
        self.search_remaining_providers(
            preferences,
            output,
            control,
            cache,
            DiscoveryProviders {
                list_item: |id: &str| archive.list_item(id),
                list_release: |scope: &GithubReleaseScope| github.list_release(scope),
            },
        )
    }

    fn remaining_lookup_rows(&self) -> Vec<bool> {
        let count = self.plan.sets().iter().map(|set| set.roms.len()).sum();
        let mut pending = vec![false; count];
        let mut retry = vec![false; count];
        for row in self.review_rows() {
            if let Some(index) = row.index
                && !row.skipped
                && !row.warning
                && !row.discovery_needs_review
                && row.provider.is_none()
                && matches!(
                    row.unresolved_discovery,
                    Some(UnresolvedDiscovery::Unchecked | UnresolvedDiscovery::Deferred)
                )
            {
                match self.evidence.get(index) {
                    // Existing catalog candidates only need their pending metadata
                    // check. Querying them again would consume the next lookup budget.
                    Some(SearchNote::Minerva(_)) => {}
                    Some(SearchNote::Deferred(_)) | None => pending[index] = true,
                    Some(SearchNote::Unchecked(NOT_SEARCHED)) => pending[index] = true,
                    _ => retry[index] = true,
                }
            }
        }
        // A failed prefix must not repeatedly consume every new lookup budget
        // before rows that were deferred by the previous pass can be visited.
        if pending.iter().any(|&selected| selected) {
            pending
        } else {
            retry
        }
    }

    fn search_remaining_providers(
        &mut self,
        preferences: &SourcePreferences,
        output: &mut impl Write,
        control: DiscoveryControl<'_>,
        cache: Option<crate::discover_command::DiscoveryMode<'_>>,
        providers: DiscoveryProviders<
            impl FnMut(&str) -> io::Result<ItemListing>,
            impl FnMut(&GithubReleaseScope) -> io::Result<GithubReleaseListing>,
        >,
    ) -> io::Result<()> {
        self.require_dat()?;
        control.check_stopped()?;
        let selected = self.remaining_lookup_rows();
        if !selected.iter().any(|selected| *selected) {
            return Ok(());
        }
        // A fresh request budget must not reset the cap on all retained candidates.
        let retained_candidate_bytes = retained_candidate_bytes(self)?;
        self.fingerprint = None;
        self.comparison = None;
        self.discovery_diagnostics.clear();
        self.last_items = preferences.internet_archive_items().to_vec();
        let evidence = &mut self.evidence;
        let checked = &mut self.checked_sources;
        let result = search_with_providers_observed(
            &mut self.plan,
            preferences,
            true,
            DiscoveryReporting {
                cache,
                record: &mut |row, note| {
                    if let SearchNote::SavedSourceCheck(outcome) = note {
                        checked.record_search_check(row, outcome);
                    }
                    if evidence.len() <= row {
                        evidence.resize(row + 1, SearchNote::Unchecked(NOT_SEARCHED));
                    }
                    evidence[row] = note;
                },
                output,
                diagnostics: &mut self.discovery_diagnostics,
                control: Some(control),
                selection: Some(DiscoverySelection {
                    rows: &selected,
                    retained_candidate_bytes,
                }),
            },
            providers,
        );
        checked.update_pending_after_search(&self.saved_sources);
        // An interrupted pass retains every completed row and untouched prior
        // note; refreshing does not turn incomplete torrent metadata into approval.
        result.and(self.refresh_minerva_review())
    }
}

fn retained_candidate_bytes(session: &Session) -> io::Result<usize> {
    let mut total = 0_usize;
    for note in &session.evidence {
        let bytes = match note {
            SearchNote::Minerva(listing) => {
                listing.scope.len()
                    + listing
                        .candidates
                        .iter()
                        .map(|candidate| {
                            std::mem::size_of::<crate::minerva::Candidate>()
                                + candidate.path.len()
                                + candidate.info_hash.len()
                        })
                        .sum::<usize>()
            }
            SearchNote::EdgeEmu(candidates) => candidates
                .iter()
                .map(|candidate| {
                    std::mem::size_of::<crate::edgeemu::EdgeEmuCandidate>()
                        + candidate.system.len()
                        + candidate.name.len()
                })
                .sum(),
            SearchNote::Ambiguous(ambiguity) => ambiguity
                .examples
                .iter()
                .map(|example| ambiguity.item_id.len() + example.len())
                .sum(),
            _ => 0,
        };
        charge_retained_bytes(&mut total, bytes)?;
    }
    for (row, rom) in session
        .plan
        .sets()
        .iter()
        .flat_map(|set| &set.roms)
        .enumerate()
    {
        if session.saved_sources.get(row) == Some(&true) {
            continue;
        }
        let Some(source) = &rom.source else { continue };
        let extra = match source {
            super::ProviderLocator::InternetArchive { file_md5, .. } => {
                file_md5.as_ref().map_or(0, String::len)
            }
            super::ProviderLocator::GithubRelease(asset) => {
                asset.sha256.as_ref().map_or(0, String::len)
            }
            super::ProviderLocator::HttpsManifest(asset) => {
                asset.asset_id.len() + asset.sha256.len()
            }
            // These providers require an explicit reviewed choice; their pending
            // candidates are accounted for above rather than proposed locators.
            super::ProviderLocator::BitTorrent(_) | super::ProviderLocator::EdgeEmu(_) => 0,
        };
        // Automatic proposals remain owned by the session across continuation.
        // Match the fresh candidate's scope/path/digest charge. A manifest's
        // display-only host is not retained in its portable selected locator.
        charge_retained_bytes(
            &mut total,
            source.scope_label().len() + source.file_path().len() + extra,
        )?;
    }
    Ok(total)
}

fn charge_retained_bytes(total: &mut usize, bytes: usize) -> io::Result<()> {
    *total = total
        .checked_add(bytes)
        .filter(|value| *value <= MAX_CANDIDATE_BYTES)
        .ok_or_else(|| {
            io::Error::other(
                "Retained candidates exceed 16 MiB. Review candidates or use a smaller catalog.",
            )
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::ItemAmbiguity;
    use crate::internet_archive::ListedFile;
    use crate::plan::{Plan, ProviderLocator};
    use std::sync::atomic::{AtomicBool, Ordering};

    fn fixture() -> io::Result<Session> {
        let mut dat = String::from(
            "<datafile><header><name>Owned continuation</name></header><game name='Fixture'>",
        );
        for row in 0..7 {
            dat.push_str(&format!(
                "<rom name='row-{row}.bin' size='3' md5='{:032x}'/>",
                row + 1
            ));
        }
        dat.push_str("</game></datafile>");
        let mut session = Session::new(Plan::from_dat(dat.as_bytes())?, None);
        session.plan.sets_mut()[0].roms[0].source = Some(source(0));
        // This is an earlier discovery proposal, not a deliberately saved choice.
        assert!(!session.saved_sources[0]);
        session.plan.sets_mut()[0].roms[5].skipped = true;
        session.plan.sets_mut()[0].roms[6].status = Some("baddump".into());
        session.evidence = vec![
            SearchNote::Candidate("Name and size"),
            SearchNote::Ambiguous(Box::new(ItemAmbiguity {
                provider: "Internet Archive",
                item_id: "owned-fixture".into(),
                total: 2,
                examples: vec!["one.bin".into(), "two.bin".into()],
            })),
            SearchNote::NoMatch("No compatible source in the current listings"),
            SearchNote::Deferred("MiNERVA search limit reached"),
            SearchNote::Unchecked(NOT_SEARCHED),
        ];
        Ok(session)
    }

    fn preferences() -> SourcePreferences {
        SourcePreferences::from_internet_archive_items(true, vec!["owned-fixture".into()]).unwrap()
    }

    fn source(row: usize) -> ProviderLocator {
        ProviderLocator::InternetArchive {
            item_id: "owned-fixture".into(),
            file_path: format!("row-{row}.bin"),
            file_size: Some(3),
            file_md5: Some(format!("{:032x}", row + 1)),
        }
    }

    fn listing() -> ItemListing {
        ItemListing {
            item_id: "owned-fixture".into(),
            files: (0..7)
                .map(|row| ListedFile {
                    path: format!("row-{row}.bin"),
                    size: Some(3),
                    md5: Some(format!("{:032x}", row + 1)),
                    sha1: None,
                    crc32: None,
                })
                .collect(),
        }
    }

    fn continue_with(
        session: &mut Session,
        stopped: &AtomicBool,
        output: &mut impl Write,
        observe: &mut dyn FnMut(crate::application::DiscoveryProgress),
    ) -> io::Result<()> {
        session.search_remaining_providers(
            &preferences(),
            output,
            DiscoveryControl {
                stopped,
                on_progress: observe,
            },
            None,
            DiscoveryProviders {
                list_item: |_: &str| Ok(listing()),
                list_release: crate::discover_command::unexpected_release,
            },
        )
    }

    #[test]
    fn readiness_separates_eligible_sources_unknown_deferred_no_match_and_review() -> io::Result<()>
    {
        let session = fixture()?;
        assert_eq!(
            session.source_readiness(&preferences()),
            SourceReadiness {
                components: 7,
                ready: 1,
                source_review: 0,
                unchecked: 1,
                deferred: 1,
                no_match: 1,
                needs_review: 2,
                skipped: 1,
            }
        );
        let disabled = session.source_readiness(&SourcePreferences::with_enabled_sources(&[]));
        assert_eq!((disabled.ready, disabled.source_review), (0, 1));
        assert_eq!(disabled.remaining_discovery(), 2);
        assert!(session.has_remaining_discovery());
        Ok(())
    }

    #[test]
    fn remaining_search_keeps_prior_proposals_reviews_and_unvisited_rows_after_stop()
    -> io::Result<()> {
        struct StopAfterCandidate<'a> {
            stopped: &'a AtomicBool,
            written: Vec<u8>,
        }
        impl Write for StopAfterCandidate<'_> {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.written.extend_from_slice(bytes);
                if String::from_utf8_lossy(&self.written).contains("Candidate") {
                    self.stopped.store(true, Ordering::Relaxed);
                }
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let mut session = fixture()?;
        let stopped = AtomicBool::new(false);
        let mut output = StopAfterCandidate {
            stopped: &stopped,
            written: Vec::new(),
        };
        let mut events = Vec::new();
        let error = continue_with(&mut session, &stopped, &mut output, &mut |event| {
            events.push(event)
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        let rows: Vec<_> = session.review_rows().collect();
        assert!(
            rows[0].provider.is_some(),
            "earlier unsaved source proposal survives"
        );
        assert_eq!(rows[1].ambiguity.unwrap().total, 2);
        assert_eq!(
            rows[2].unresolved_discovery,
            Some(UnresolvedDiscovery::NoMatch)
        );
        assert!(
            rows[3].provider.is_some(),
            "completed deferred row survives Stop"
        );
        assert_eq!(
            rows[4].unresolved_discovery,
            Some(UnresolvedDiscovery::Unchecked)
        );
        assert!(rows[5].skipped);
        assert!(rows[6].warning);
        let last = events.iter().rev().find_map(|event| event.rows()).unwrap();
        assert_eq!((last.completed, last.total), (1, 2));

        stopped.store(false, Ordering::Relaxed);
        events.clear();
        continue_with(&mut session, &stopped, &mut io::sink(), &mut |event| {
            events.push(event)
        })?;
        let last = events.iter().rev().find_map(|event| event.rows()).unwrap();
        assert_eq!(
            (last.completed, last.total),
            (1, 1),
            "only unvisited work remains"
        );
        assert_eq!(session.source_readiness(&preferences()).ready, 3);
        assert!(!session.has_remaining_discovery());
        assert_eq!(session.plan.sets()[0].roms[0].source, Some(source(0)));
        assert!(matches!(session.evidence[1], SearchNote::Ambiguous(_)));
        assert!(matches!(session.evidence[2], SearchNote::NoMatch(_)));
        Ok(())
    }

    #[test]
    fn reopening_portable_sources_does_not_invent_old_discovery_evidence() -> io::Result<()> {
        let session = fixture()?;
        let root = tempfile::tempdir()?;
        let path = root.path().join("plan.json");
        session.export_plan(&path)?;
        let restored = Session::open_plan(&path)?;
        let readiness = restored.source_readiness(&preferences());
        assert_eq!(
            (readiness.unchecked, readiness.deferred, readiness.no_match),
            (4, 0, 0)
        );
        assert_eq!((readiness.needs_review, readiness.skipped), (1, 1));
        assert_eq!(restored.plan.sets()[0].roms[0].source, Some(source(0)));
        Ok(())
    }

    #[test]
    fn continuing_search_cannot_reset_the_retained_candidate_budget() -> io::Result<()> {
        let mut session = fixture()?;
        let SearchNote::Ambiguous(ambiguity) = &mut session.evidence[1] else {
            panic!("fixture contains an ambiguity");
        };
        ambiguity.examples = vec!["x".repeat(MAX_CANDIDATE_BYTES)];
        let old_source = session.plan.sets()[0].roms[0].source.clone();
        let error = session
            .search_remaining_providers(
                &preferences(),
                &mut io::sink(),
                DiscoveryControl {
                    stopped: &AtomicBool::new(false),
                    on_progress: &mut |_| {},
                },
                None,
                DiscoveryProviders {
                    list_item: |_: &str| {
                        panic!("oversized retained evidence must fail before provider access")
                    },
                    list_release: crate::discover_command::unexpected_release,
                },
            )
            .unwrap_err();
        assert!(error.to_string().contains("16 MiB"));
        assert_eq!(session.plan.sets()[0].roms[0].source, old_source);
        assert!(matches!(session.evidence[3], SearchNote::Deferred(_)));
        Ok(())
    }
    #[test]
    fn deferred_and_unvisited_rows_advance_before_retrying_failed_prefixes() -> io::Result<()> {
        let mut session = fixture()?;
        session.plan.sets_mut()[0].roms[0].source = None;
        session.evidence[0] = SearchNote::Unchecked("A source lookup timed out");
        assert_eq!(
            session.remaining_lookup_rows(),
            [false, false, false, true, true, false, false]
        );
        continue_with(
            &mut session,
            &AtomicBool::new(false),
            &mut io::sink(),
            &mut |_| {},
        )?;
        assert!(matches!(session.evidence[0], SearchNote::Unchecked(_)));
        assert_eq!(
            session.remaining_lookup_rows(),
            [true, false, false, false, false, false, false]
        );
        continue_with(
            &mut session,
            &AtomicBool::new(false),
            &mut io::sink(),
            &mut |_| {},
        )?;
        assert_eq!(session.source_readiness(&preferences()).ready, 3);
        assert!(!session.has_remaining_discovery());
        Ok(())
    }

    #[test]
    fn nonportable_output_names_are_neither_ready_nor_searchable() -> io::Result<()> {
        let mut session = fixture()?;
        for row in [0, 3, 4] {
            session.plan.sets_mut()[0].roms[row].name = "../outside.bin".into();
        }
        let readiness = session.source_readiness(&preferences());
        assert_eq!((readiness.ready, readiness.remaining_discovery()), (0, 0));
        assert_eq!(readiness.needs_review, 5);
        assert!(!session.has_remaining_discovery());
        assert!(
            !session
                .remaining_lookup_rows()
                .iter()
                .any(|selected| *selected)
        );
        Ok(())
    }
    #[test]
    fn retained_automatic_locators_share_the_next_pass_candidate_budget() -> io::Result<()> {
        struct StopAfterCandidate<'a>(&'a AtomicBool);
        impl Write for StopAfterCandidate<'_> {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if bytes
                    .windows(b"Candidate".len())
                    .any(|part| part == b"Candidate")
                {
                    self.0.store(true, Ordering::Relaxed);
                }
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut session = fixture()?;
        session.plan.sets_mut()[0].roms[0].source = None;
        session.evidence.clear();
        let mut first_listing = listing();
        first_listing.files.truncate(1);
        let file = &mut first_listing.files[0];
        let charge_without_path = first_listing.item_id.len() + file.md5.as_ref().unwrap().len();
        let path_bytes = MAX_CANDIDATE_BYTES - charge_without_path - 1;
        let suffix = "/row-0.bin";
        file.path = "x".repeat(path_bytes - suffix.len()) + suffix;
        let mut first_listing = Some(first_listing);
        let stopped = AtomicBool::new(false);
        let error = session
            .search_remaining_providers(
                &preferences(),
                &mut StopAfterCandidate(&stopped),
                DiscoveryControl {
                    stopped: &stopped,
                    on_progress: &mut |_| {},
                },
                None,
                DiscoveryProviders {
                    list_item: |_: &str| {
                        Ok(first_listing.take().expect("one owned listing request"))
                    },
                    list_release: crate::discover_command::unexpected_release,
                },
            )
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert!(!session.saved_sources[0]);
        let prior = session.plan.sets()[0].roms[0].source.clone().unwrap();

        stopped.store(false, Ordering::Relaxed);
        let error =
            continue_with(&mut session, &stopped, &mut io::sink(), &mut |_| {}).unwrap_err();
        assert!(error.to_string().contains("16 MiB"));
        assert_eq!(session.plan.sets()[0].roms[0].source.as_ref(), Some(&prior));
        assert!(session.plan.sets()[0].roms[1].source.is_none());

        // A deliberate reviewed selection follows the existing full-search
        // contract: it is retained plan data, not a new automatic proposal.
        session.saved_sources[0] = true;
        continue_with(&mut session, &stopped, &mut io::sink(), &mut |_| {})?;
        assert_eq!(session.plan.sets()[0].roms[0].source.as_ref(), Some(&prior));
        assert!(session.plan.sets()[0].roms[1].source.is_some());
        Ok(())
    }
}
