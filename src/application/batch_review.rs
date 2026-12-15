use std::collections::HashSet;
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::AtomicBool;

use super::{BatchEstimate, RowComparison, Session, SourcePreferences, SourceReview};
use crate::batch::{self, CandidateChoice, CandidateSource};
use crate::discover_command::{DiscoveryProviders, MinervaListing, SearchNote};
use crate::edgeemu::{self, EdgeEmu, EdgeEmuAsset, EdgeEmuCandidate};
use crate::github_releases::{GithubReleaseListing, GithubReleaseScope, GithubReleases};
use crate::internet_archive::{InternetArchive, ItemListing};
use crate::minerva;
use crate::plan::ProviderLocator;
use crate::sources::{SourceDefinition, SourceId};
use crate::torrent::TorrentFile;

impl Session {
    pub fn estimate(&self) -> BatchEstimate {
        batch::estimate_with(
            self.effective_plan(),
            |set| self.region_includes(set),
            |row, file| self.checked_piece_bytes(row, file),
        )
    }

    pub fn export_csv(&self, path: &Path) -> io::Result<()> {
        self.export_csv_with_preferences(path, None)
    }

    /// Save the latest recorded workspace outcome for each row of this plan.
    pub fn export_workspace_csv(&self, workspace: &Path, path: &Path) -> io::Result<()> {
        let status = self.workspace_status(workspace)?;
        batch::export_workspace_csv(self.effective_plan(), status, path)
    }

    pub fn export_csv_with_preferences(
        &self,
        path: &Path,
        preferences: Option<&SourcePreferences>,
    ) -> io::Result<()> {
        batch::export_csv(
            self.plan.catalog(),
            self.review_rows_with_preferences(preferences),
            path,
        )
    }

    pub fn comparison(&self) -> Option<&RowComparison> {
        self.comparison.as_ref()
    }

    pub fn compare_row(
        &mut self,
        row: usize,
        preferences: &SourcePreferences,
        output: &mut impl Write,
    ) -> io::Result<()> {
        let archive = InternetArchive::new();
        let github = GithubReleases::new();
        self.compare_row_with(
            row,
            preferences,
            output,
            DiscoveryProviders {
                list_item: |id: &str| archive.list_item(id),
                list_release: |scope: &GithubReleaseScope| github.list_release(scope),
            },
        )
    }

    fn compare_row_with(
        &mut self,
        row: usize,
        preferences: &SourcePreferences,
        output: &mut impl Write,
        providers: DiscoveryProviders<
            impl FnMut(&str) -> io::Result<ItemListing>,
            impl FnMut(&GithubReleaseScope) -> io::Result<GithubReleaseListing>,
        >,
    ) -> io::Result<()> {
        self.require_dat()?;
        self.comparison = None;
        if !preferences.internet_archive_enabled()
            && !preferences.is_enabled(SourceId::GithubReleases)
            && !preferences.is_enabled(SourceId::CustomHttps)
        {
            return Err(io::Error::other(SourceReview::Disabled.reason()));
        }
        let (set, rom) = self
            .plan
            .sets()
            .iter()
            .flat_map(|set| set.roms.iter().map(move |rom| (set.name.as_str(), rom)))
            .nth(row)
            .ok_or_else(invalid_row)?;
        if let Some(reason) = rom.review_reason() {
            return Err(io::Error::other(reason));
        }
        let items = if !self.last_items.is_empty() {
            self.last_items.clone()
        } else if !preferences.internet_archive_items().is_empty() {
            preferences.internet_archive_items().to_vec()
        } else if let Some(ProviderLocator::InternetArchive { item_id, .. }) = &rom.source {
            vec![item_id.clone()]
        } else {
            Vec::new()
        };
        let scoped = preferences.with_internet_archive_items(items)?;
        self.comparison = Some(batch::compare(row, set, rom, &scoped, output, providers)?);
        Ok(())
    }

    /// Review existing batch candidates or search enabled MiNERVA scopes in priority order.
    pub fn compare_minerva(
        &mut self,
        row: usize,
        preferences: &SourcePreferences,
        output: &mut impl Write,
    ) -> io::Result<()> {
        self.compare_minerva_with(row, preferences, output, minerva::search)
    }

    pub fn has_minerva_batch_candidates(
        &self,
        row: usize,
        preferences: &SourcePreferences,
    ) -> bool {
        self.minerva_batch_listing(row, preferences).is_some()
    }

    fn minerva_batch_listing(
        &self,
        row: usize,
        preferences: &SourcePreferences,
    ) -> Option<(&MinervaListing, &'static SourceDefinition)> {
        let SearchNote::Minerva(listing) = self.evidence.get(row)? else {
            return None;
        };
        let (source, _) = preferences
            .minerva_scopes()
            .find(|(source, scope)| source.id == listing.source && *scope == listing.scope)?;
        Some((listing, source))
    }

    fn compare_minerva_with(
        &mut self,
        row: usize,
        preferences: &SourcePreferences,
        output: &mut impl Write,
        mut search: impl FnMut(&str, &str, &str) -> io::Result<minerva::SearchResults>,
    ) -> io::Result<()> {
        self.comparison = None;
        let (rom, set) = self.reviewable_dat_names(row)?;
        if let Some((listing, source)) = self.minerva_batch_listing(row, preferences) {
            let scope = &listing.scope;
            writeln!(
                output,
                "Reviewing batch results from {} catalog {scope:?}",
                source.name
            )?;
            if listing.truncated {
                writeln!(
                    output,
                    "The MiNERVA listing is incomplete or has conflicting results."
                )?;
            }
            let candidates = listing
                .candidates
                .iter()
                .cloned()
                .map(|candidate| CandidateChoice::minerva(source, scope, candidate))
                .collect();
            self.comparison = Some(RowComparison { row, candidates });
            return Ok(());
        }
        let mut candidates = Vec::new();
        let mut seen = HashSet::new();
        let mut any_reachable = false;
        let mut last_error = None;
        for (source, scope) in preferences.minerva_scopes() {
            writeln!(output, "Reading {} catalog {scope:?}", source.name)?;
            output.flush()?;
            let results = match search(rom, set, scope) {
                Ok(results) => results,
                Err(error) => {
                    writeln!(
                        output,
                        "{} search failed — {}",
                        source.name,
                        crate::safe_diagnostic(&error.to_string())
                    )?;
                    last_error = Some(error);
                    continue;
                }
            };
            any_reachable = true;
            if results.truncated {
                writeln!(
                    output,
                    "{} has an incomplete or conflicting catalog listing",
                    source.name
                )?;
            }
            for candidate in results.candidates {
                let unindexed_path = candidate
                    .file_index
                    .is_none()
                    .then(|| candidate.path.clone());
                if seen.insert((
                    candidate.info_hash.clone(),
                    candidate.file_index,
                    unindexed_path,
                )) {
                    candidates.push(CandidateChoice::minerva(source, scope, candidate));
                }
            }
        }
        if !any_reachable {
            return Err(last_error.unwrap_or_else(|| {
                io::Error::other("Enable a MiNERVA catalog in Sources before searching")
            }));
        }
        self.comparison = Some(RowComparison { row, candidates });
        Ok(())
    }

    /// Resolve the approved candidate's metadata after checking peer access.
    pub fn choose_minerva_candidate(
        &mut self,
        row: usize,
        index: usize,
        preferences: &SourcePreferences,
        stopped: &AtomicBool,
    ) -> io::Result<()> {
        self.choose_minerva_candidate_with(row, index, preferences, |magnet, index, path| {
            Self::inspect_minerva_member(magnet, index, path, stopped)
        })
    }

    fn choose_minerva_candidate_with(
        &mut self,
        row: usize,
        index: usize,
        preferences: &SourcePreferences,
        inspect: impl FnOnce(&str, Option<usize>, &str) -> io::Result<TorrentFile>,
    ) -> io::Result<()> {
        let choice = self.compared_candidate(row, index)?;
        let CandidateSource::Minerva(source, candidate) = &choice.source else {
            return Err(io::Error::other("Choose a MiNERVA catalog candidate"));
        };
        if !preferences.is_enabled(SourceId::BitTorrentMagnet) {
            return Err(io::Error::other(
                "Enable BitTorrent magnet links in Sources to contact peers",
            ));
        }
        if !preferences
            .minerva_scopes()
            .any(|(definition, scope)| definition.id == *source && scope == choice.item_id)
        {
            return Err(io::Error::other(
                "MiNERVA scope changed. Find candidates again.",
            ));
        }
        let candidate = candidate.clone();
        self.choose_minerva_with(row, &candidate, inspect)?;
        self.retain_reviewed_row(row, SearchNote::Candidate("Torrent file metadata checked"))
    }

    pub fn choose_candidate(&mut self, row: usize, candidate: usize) -> io::Result<()> {
        let choice = self.compared_candidate(row, candidate)?;
        let CandidateSource::Listed(locator, method) = &choice.source else {
            return Err(io::Error::other(if choice.requires_peers() {
                "Check torrent metadata before selecting this file"
            } else {
                "Check ZIP metadata before selecting this file"
            }));
        };
        let locator = locator.clone();
        let method = *method;
        let rom = self
            .plan
            .sets_mut()
            .iter_mut()
            .flat_map(|set| &mut set.roms)
            .nth(row)
            .ok_or_else(invalid_row)?;
        rom.source = Some(locator);
        rom.evidence = Some(method);
        rom.skipped = false;
        rom.region_excluded = false;
        self.retain_reviewed_row(row, SearchNote::Candidate(method.label()))
    }

    /// Review the retained batch results or search this row in the public catalog.
    pub fn compare_edge_emu(
        &mut self,
        row: usize,
        preferences: &SourcePreferences,
        output: &mut impl Write,
    ) -> io::Result<()> {
        let provider = EdgeEmu::new();
        self.compare_edge_emu_with(row, preferences, output, |title| provider.search(title))
    }

    pub fn has_edge_emu_batch_candidates(
        &self,
        row: usize,
        preferences: &SourcePreferences,
    ) -> bool {
        preferences.is_enabled(SourceId::EdgeEmu)
            && matches!(self.evidence.get(row), Some(SearchNote::EdgeEmu(_)))
    }

    fn compare_edge_emu_with(
        &mut self,
        row: usize,
        preferences: &SourcePreferences,
        output: &mut impl Write,
        search: impl FnOnce(&str) -> io::Result<Vec<EdgeEmuCandidate>>,
    ) -> io::Result<()> {
        self.comparison = None;
        if !preferences.is_enabled(SourceId::EdgeEmu) {
            return Err(io::Error::other(
                "Enable EdgeEmu in Sources before searching",
            ));
        }
        let (rom, set) = self.reviewable_dat_names(row)?;
        let candidates = if let Some(SearchNote::EdgeEmu(candidates)) = self.evidence.get(row) {
            writeln!(output, "Reviewing EdgeEmu batch results")?;
            candidates.clone()
        } else {
            writeln!(output, "Reading public EdgeEmu listing")?;
            output.flush()?;
            let mut candidates = search(edgeemu::search_title(set))?;
            candidates.retain(|candidate| candidate.matches_component(set, rom));
            candidates
        };
        self.comparison = Some(RowComparison {
            row,
            candidates: candidates
                .into_iter()
                .map(CandidateChoice::edge_emu)
                .collect(),
        });
        Ok(())
    }

    /// Inspect only the exact listing the user selected before saving it to a plan.
    pub fn choose_edge_emu_candidate(
        &mut self,
        row: usize,
        index: usize,
        preferences: &SourcePreferences,
    ) -> io::Result<()> {
        let provider = EdgeEmu::new();
        self.choose_edge_emu_candidate_with(row, index, preferences, |candidate| {
            provider.inspect(candidate)
        })
    }

    fn choose_edge_emu_candidate_with(
        &mut self,
        row: usize,
        index: usize,
        preferences: &SourcePreferences,
        inspect: impl FnOnce(&EdgeEmuCandidate) -> io::Result<EdgeEmuAsset>,
    ) -> io::Result<()> {
        let choice = self.compared_candidate(row, index)?;
        let CandidateSource::EdgeEmu(candidate) = &choice.source else {
            return Err(io::Error::other("Choose an EdgeEmu ZIP candidate"));
        };
        if !preferences.is_enabled(SourceId::EdgeEmu) {
            return Err(io::Error::other(
                "Enable EdgeEmu in Sources to check ZIP metadata",
            ));
        }
        let candidate = candidate.clone();
        self.choose_edge_emu_with(row, &candidate, inspect)?;
        self.retain_reviewed_row(row, SearchNote::Candidate("ZIP metadata checked"))
    }

    fn compared_candidate(&self, row: usize, index: usize) -> io::Result<&CandidateChoice> {
        self.comparison
            .as_ref()
            .filter(|comparison| comparison.row == row)
            .and_then(|comparison| comparison.candidates.get(index))
            .ok_or_else(|| io::Error::other("Compare this row before choosing a candidate"))
    }

    fn retain_reviewed_row(&mut self, row: usize, note: SearchNote) -> io::Result<()> {
        // Deliberate choices survive subsequent searches. A new file fingerprint
        // is still required before the edited plan can start a download.
        if self.saved_sources.len() <= row {
            self.saved_sources.resize(row + 1, false);
        }
        self.saved_sources[row] = true;
        self.checked_sources.record_search_check(row, Ok(()));
        if let Some(previous) = self.evidence.get_mut(row) {
            *previous = note;
        }
        self.mark_selection_changed()
    }

    pub fn set_skipped(&mut self, row: usize, skipped: bool) -> io::Result<()> {
        let kind = self.plan.kind();
        let rom = self
            .plan
            .sets_mut()
            .iter_mut()
            .flat_map(|set| &mut set.roms)
            .nth(row)
            .ok_or_else(invalid_row)?;
        if rom.skipped != skipped || rom.region_excluded {
            if kind == crate::plan::PlanKind::ArchiveFiles {
                if !skipped && let Some(reason) = kind.review_reason(rom) {
                    return Err(io::Error::other(reason));
                }
                rom.skipped = skipped;
            } else {
                self.minerva_review.set_excluded(row, rom, skipped);
                skip(rom, skipped);
                self.forget_row(row);
            }
            self.mark_selection_changed()?;
        }
        Ok(())
    }

    /// Exclude a group without repeatedly rebuilding torrent coverage per row.
    pub(super) fn exclude_rows(&mut self, rows: &HashSet<usize>) -> io::Result<()> {
        let count: usize = self.plan.sets().iter().map(|set| set.roms.len()).sum();
        if rows.iter().any(|row| *row >= count) {
            return Err(invalid_row());
        }
        let mut changed = Vec::new();
        for (row, rom) in self
            .plan
            .sets_mut()
            .iter_mut()
            .flat_map(|set| &mut set.roms)
            .enumerate()
        {
            if rows.contains(&row) && (!rom.skipped || rom.region_excluded) {
                self.minerva_review.set_excluded(row, rom, true);
                skip(rom, true);
                changed.push(row);
            }
        }
        if !changed.is_empty() {
            for row in changed {
                self.forget_row(row);
            }
            self.mark_selection_changed()?;
        }
        Ok(())
    }

    pub(crate) fn select_only(&mut self, keep: &HashSet<usize>) -> io::Result<()> {
        let count = self
            .plan
            .sets()
            .iter()
            .map(|set| set.roms.len())
            .sum::<usize>();
        if keep.is_empty() || keep.iter().any(|row| *row >= count) {
            return Err(invalid_row());
        }
        if self.is_archive_download() {
            let files = &mut self.plan.sets_mut()[0].roms;
            for &row in keep {
                if let Some(reason) = crate::plan::PlanKind::ArchiveFiles.review_reason(&files[row])
                {
                    return Err(io::Error::other(reason));
                }
            }
            for (row, file) in files.iter_mut().enumerate() {
                file.skipped = !keep.contains(&row);
            }
            return self.mark_selection_changed();
        }
        let mut changes = Vec::new();
        for (row, rom) in self
            .plan
            .sets_mut()
            .iter_mut()
            .flat_map(|set| &mut set.roms)
            .enumerate()
        {
            let skipped = !keep.contains(&row);
            if rom.skipped != skipped || rom.region_excluded {
                self.minerva_review.set_excluded(row, rom, skipped);
                skip(rom, skipped);
                changes.push(row);
            }
        }
        if !changes.is_empty() {
            for row in changes {
                self.forget_row(row);
            }
            self.mark_selection_changed()?;
        }
        Ok(())
    }

    fn forget_row(&mut self, row: usize) {
        if let Some(retained) = self.saved_sources.get_mut(row) {
            *retained = false;
        }
        if let Some(note) = self.evidence.get_mut(row) {
            *note = SearchNote::Unchecked("No source selected");
        }
    }

    pub(super) fn mark_selection_changed(&mut self) -> io::Result<()> {
        self.plan.upgrade();
        self.fingerprint = None;
        self.comparison = None;
        let review = self.refresh_minerva_review();
        self.checked_sources
            .update_pending_after_search(&self.saved_sources);
        review
    }
}

fn skip(rom: &mut crate::plan::Rom, skipped: bool) {
    rom.skipped = skipped;
    rom.region_excluded = false;
    rom.source = None;
    rom.evidence = None;
}

fn invalid_row() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "Choose an existing ROM row")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discover_command::unexpected_release;
    use crate::github_releases::GithubReleaseAsset;
    use crate::internet_archive::ListedFile;

    #[test]
    fn edge_emu_review_uses_ranked_candidates_and_checks_only_an_enabled_choice() -> io::Result<()>
    {
        let directory = tempfile::tempdir()?;
        let dat = directory.path().join("tobu.dat");
        std::fs::write(
            &dat,
            r#"<datafile><game name="Tobu Tobu Girl (World)">
            <rom name="Tobu Tobu Girl (World) (Aftermarket) (Unl).gb" size="262144"
                 md5="48ea776eace6f2582b70dc965cf2df1f"
                 sha1="8a8f3c1f21f903ea5a7df8fc8b0a6aa5a602e150"/>
            </game></datafile>"#,
        )?;
        let mut session = Session::open_dat(&dat)?;
        let candidate = EdgeEmuCandidate {
            system: "nintendo-gameboy".into(),
            name: "Tobu Tobu Girl (World) (Aftermarket) (Homebrew).zip".into(),
        };
        session
            .evidence
            .push(SearchNote::EdgeEmu(vec![candidate.clone()]));
        let mut preferences =
            SourcePreferences::with_enabled_sources(&[SourceId::InternetArchiveItems]);
        assert!(!session.has_edge_emu_batch_candidates(0, &preferences));
        assert!(preferences.set_enabled(SourceId::EdgeEmu, true));
        assert!(session.has_edge_emu_batch_candidates(0, &preferences));
        session.compare_edge_emu_with(0, &preferences, &mut io::sink(), |_| {
            panic!("Retained ranked results should not search again")
        })?;
        let choices = &session.comparison().unwrap().candidates;
        assert_eq!(choices.len(), 1);
        assert!(choices[0].requires_zip_metadata());
        assert!(!choices[0].requires_peers());
        assert_eq!(choices[0].item_id, candidate.system);
        assert_eq!(choices[0].file_path, candidate.name);
        assert!(session.choose_candidate(0, 0).is_err());
        assert!(preferences.set_enabled(SourceId::EdgeEmu, false));
        assert!(
            session
                .choose_edge_emu_candidate_with(0, 0, &preferences, |_| {
                    panic!("Disabling a source before approval must prevent inspection")
                })
                .is_err()
        );
        assert!(preferences.set_enabled(SourceId::EdgeEmu, true));
        assert!(
            session
                .choose_edge_emu_candidate_with(0, 0, &preferences, |_| {
                    Err(io::ErrorKind::ConnectionAborted.into())
                })
                .is_err()
        );
        assert!(session.plan.sets()[0].roms[0].source.is_none());
        let asset = EdgeEmuAsset {
            candidate: candidate.clone(),
            size: 59038,
            etag: "\"68cf12b1-e69e\"".into(),
        };
        session.choose_edge_emu_candidate_with(0, 0, &preferences, |selected| {
            assert_eq!(selected, &candidate);
            Ok(asset.clone())
        })?;
        session.search_with(&preferences, &mut io::sink(), |_| {
            panic!("No Internet Archive scope was configured")
        })?;
        assert_eq!(
            session.plan.sets()[0].roms[0].source,
            Some(ProviderLocator::EdgeEmu(asset.clone()))
        );
        let path = directory.path().join("reviewed.json");
        session.save(&path)?;
        let mut reopened = Session::open_plan(&path)?;
        let scoped = preferences.for_internet_archive_search(vec!["scope-item".into()])?;
        let mut activity = Vec::new();
        reopened.search_with(&scoped, &mut activity, |item| {
            assert_eq!(item, "scope-item");
            Ok(ItemListing {
                item_id: item.into(),
                files: Vec::new(),
            })
        })?;
        let activity = String::from_utf8(activity).unwrap();
        assert!(activity.contains("Retained EdgeEmu"));
        assert!(!activity.contains(SourceReview::Disabled.reason()));
        assert_ne!(
            reopened.review_rows().next().unwrap().source_review,
            Some(SourceReview::Disabled)
        );
        assert_eq!(
            reopened.plan.sets()[0].roms[0].source,
            Some(ProviderLocator::EdgeEmu(asset.clone()))
        );
        assert_eq!(
            crate::plan::Plan::open(&path)?.sets()[0].roms[0].source,
            Some(ProviderLocator::EdgeEmu(asset))
        );
        Ok(())
    }

    #[test]
    fn minerva_batch_review_reuses_exact_scope_and_requires_peer_approval() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let dat = root.path().join("minerva.dat");
        std::fs::write(
            &dat,
            r#"<datafile><game name="Sample"><rom name="sample.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/></game></datafile>"#,
        )?;
        let mut session = Session::open_dat(&dat)?;
        let mut preferences = SourcePreferences::with_enabled_sources(&[]);
        let cached_scope = "path:TOSEC/Example";
        let other_scope = "path:TOSEC/Alternate";
        let hash = "0".repeat(40);
        let path = "./TOSEC/Example/Sample.zip";
        session
            .evidence
            .push(SearchNote::Minerva(Box::new(MinervaListing {
                source: SourceId::MinervaCustom,
                scope: cached_scope.into(),
                candidates: vec![minerva::Candidate {
                    path: path.into(),
                    info_hash: hash.clone(),
                    file_index: None,
                    id: 11,
                    origin: minerva::CandidateOrigin::Directory,
                }],
                truncated: true,
                deferred: false,
                review_reason: None,
            })));
        assert!(preferences.set_enabled(SourceId::MinervaCustom, true));
        assert!(preferences.set_minerva_custom_scope(Some(other_scope))?);
        assert!(!session.has_minerva_batch_candidates(0, &preferences));
        let mut searches = 0;
        session.compare_minerva_with(0, &preferences, &mut io::sink(), |rom, set, scope| {
            assert_eq!((rom, set, scope), ("sample.bin", "Sample", other_scope));
            searches += 1;
            Ok(minerva::SearchResults {
                candidates: Vec::new(),
                truncated: false,
            })
        })?;
        assert_eq!(searches, 1);
        assert!(session.comparison().unwrap().candidates.is_empty());

        assert!(preferences.set_minerva_custom_scope(Some(cached_scope))?);
        assert!(session.has_minerva_batch_candidates(0, &preferences));
        session.compare_minerva_with(0, &preferences, &mut io::sink(), |_, _, _| {
            panic!("Reviewing batch candidates must not query the catalog")
        })?;
        let comparison = session.comparison().unwrap();
        assert_eq!(comparison.row, 0);
        assert_eq!(comparison.candidates.len(), 1);
        let choice = &comparison.candidates[0];
        assert_eq!(choice.item_id, cached_scope);
        assert_eq!(choice.file_path, path);
        assert!(choice.requires_peers());
        assert!(session.choose_candidate(0, 0).is_err());
        assert!(
            session
                .choose_minerva_candidate_with(0, 0, &preferences, |_, _, _| {
                    panic!("Reviewing batch candidates must not grant peer access")
                })
                .is_err()
        );
        assert!(session.plan.sets()[0].roms[0].source.is_none());

        assert!(preferences.set_enabled(SourceId::BitTorrentMagnet, true));
        let file = TorrentFile {
            path: "TOSEC/Example/Sample.zip".into(),
            info_hash: hash.clone(),
            index: 3,
            size: 42,
        };
        session.choose_minerva_candidate_with(0, 0, &preferences, |magnet, index, path| {
            assert_eq!(magnet, format!("magnet:?xt=urn:btih:{hash}"));
            assert_eq!(index, None);
            assert_eq!(path, file.path);
            Ok(file.clone())
        })?;
        assert_eq!(
            session.plan.sets()[0].roms[0].source,
            Some(ProviderLocator::BitTorrent(file))
        );
        assert!(!session.can_download());
        Ok(())
    }

    #[test]
    fn minerva_review_obeys_source_order_and_requires_current_opt_in() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let dat = root.path().join("minerva.dat");
        std::fs::write(
            &dat,
            r#"<datafile><game name="Sample"><rom name="sample.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/></game></datafile>"#,
        )?;
        let mut session = Session::open_dat(&dat)?;
        let mut preferences = SourcePreferences::with_enabled_sources(&[]);
        assert!(
            session
                .compare_minerva_with(0, &preferences, &mut Vec::new(), |_, _, _| {
                    panic!("Disabled MiNERVA scopes must not be queried")
                })
                .is_err()
        );
        assert!(preferences.set_enabled(SourceId::MinervaNoIntro, true));
        assert!(preferences.set_enabled(SourceId::MinervaTosec, true));
        assert!(preferences.move_source(SourceId::MinervaTosec, SourceId::MinervaNoIntro));
        let hash = "0".repeat(40);
        let mut scopes = Vec::new();
        session.compare_minerva_with(0, &preferences, &mut Vec::new(), |rom, set, scope| {
            assert_eq!((rom, set), ("sample.bin", "Sample"));
            scopes.push(scope.to_owned());
            Ok(minerva::SearchResults {
                candidates: vec![minerva::Candidate {
                    path: "./TOSEC/Example/Sample.zip".into(),
                    info_hash: hash.clone(),
                    file_index: Some(3),
                    id: 11,
                    origin: minerva::CandidateOrigin::Targeted,
                }],
                truncated: false,
            })
        })?;
        assert_eq!(scopes, ["tosec", "no-intro"]);
        let choice = &session.comparison().unwrap().candidates;
        assert_eq!(choice.len(), 1);
        assert_eq!(choice[0].item_id, "tosec");
        assert!(choice[0].requires_peers());
        assert!(session.choose_candidate(0, 0).is_err());

        let must_not_contact_peers =
            |_: &str, _: Option<usize>, _: &str| panic!("Peer inspection was not approved");
        assert!(
            session
                .choose_minerva_candidate_with(0, 0, &preferences, must_not_contact_peers)
                .is_err()
        );
        assert!(preferences.set_enabled(SourceId::BitTorrentMagnet, true));
        assert!(preferences.set_enabled(SourceId::MinervaTosec, false));
        assert!(
            session
                .choose_minerva_candidate_with(0, 0, &preferences, must_not_contact_peers)
                .is_err()
        );
        assert!(preferences.set_enabled(SourceId::MinervaTosec, true));
        session.choose_minerva_candidate_with(0, 0, &preferences, |magnet, index, path| {
            assert_eq!(magnet, format!("magnet:?xt=urn:btih:{hash}"));
            assert_eq!(index, Some(3));
            assert_eq!(path, "TOSEC/Example/Sample.zip");
            Ok(TorrentFile {
                path: "TOSEC/Example/Sample.zip".into(),
                info_hash: hash,
                index: index.unwrap(),
                size: 42,
            })
        })?;
        assert!(session.comparison().is_none());
        assert!(!session.can_download());
        assert!(session.saved_sources[0]);
        let plan_path = root.path().join("reviewed.json");
        session.save(&plan_path)?;
        let reopened = Session::open_plan(&plan_path)?;
        assert_eq!(
            reopened.review_rows().next().unwrap().file_path,
            Some("TOSEC/Example/Sample.zip")
        );
        Ok(())
    }

    #[test]
    fn row_comparison_keeps_both_providers_and_saves_the_exact_chosen_asset() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let dat = root.path().join("sample.dat");
        let reviewed = root.path().join("reviewed.json");
        let report = root.path().join("review.csv");
        let digest = "a".repeat(64);
        std::fs::write(
            &dat,
            format!(
                r#"<datafile><game name="Example">
            <rom name="test.gb" size="4" sha256="{digest}"/>
            </game></datafile>"#
            ),
        )?;
        let mut session = Session::open_dat(&dat)?;
        let mut preferences =
            SourcePreferences::from_internet_archive_items(true, vec!["archive-item".into()])?;
        let scope = GithubReleaseScope::parse("owner/game@v1")?;
        preferences.add_github_release(scope.clone())?;
        assert!(preferences.set_enabled(SourceId::GithubReleases, true));
        let asset = GithubReleaseAsset {
            scope: scope.clone(),
            release_id: 10,
            asset_id: 20,
            name: "renamed.gb".into(),
            size: 4,
            sha256: Some(digest.clone()),
        };
        let list_release = |current: &GithubReleaseScope| {
            assert_eq!(current, &scope);
            Ok(GithubReleaseListing {
                scope: scope.clone(),
                release_id: 10,
                assets: vec![asset.clone()],
            })
        };
        session.compare_row_with(
            0,
            &preferences,
            &mut Vec::new(),
            DiscoveryProviders {
                list_item: |item: &str| {
                    Ok(ItemListing {
                        item_id: item.into(),
                        files: vec![ListedFile {
                            path: "test.gb".into(),
                            size: Some(4),
                            md5: None,
                            sha1: None,
                            crc32: None,
                        }],
                    })
                },
                list_release,
            },
        )?;
        let candidates = &session.comparison().unwrap().candidates;
        assert_eq!(
            candidates
                .iter()
                .map(|candidate| candidate.provider)
                .collect::<Vec<_>>(),
            ["Internet Archive", "GitHub Releases"]
        );
        assert_eq!(candidates[1].listing_sha256(), Some(digest.as_str()));
        assert!(preferences.set_enabled(SourceId::InternetArchiveItems, false));
        session.compare_row_with(
            0,
            &preferences,
            &mut Vec::new(),
            DiscoveryProviders {
                list_item: |_: &str| panic!("Disabled Internet Archive source was queried"),
                list_release,
            },
        )?;
        let candidates = &session.comparison().unwrap().candidates;
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].provider, "GitHub Releases");
        session.choose_candidate(0, 0)?;
        session.save(&reviewed)?;
        let reopened = Session::open_plan(&reviewed)?;
        assert_eq!(
            reopened.plan.sets()[0].roms[0].source,
            Some(ProviderLocator::GithubRelease(asset))
        );
        reopened.export_csv(&report)?;
        let report = std::fs::read_to_string(report)?;
        assert!(report.contains(
            r#""GitHub Releases","owner/game@v1","renamed.gb","4","listing SHA-256 matches""#
        ));
        assert!(report.contains(&format!("\"{digest}\"\r\n")));
        Ok(())
    }

    #[test]
    fn competing_candidates_replace_only_the_reviewed_row_and_require_a_new_fingerprint()
    -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let dat = root.path().join("sample.dat");
        let original = root.path().join("original.json");
        let reviewed = root.path().join("reviewed.json");
        let digest = "098f6bcd4621d373cade4e832627b4f6";
        std::fs::write(
            &dat,
            format!(
                r#"<datafile><game name="Example">
                <rom name="test.bin" size="4" md5="{digest}"/>
                <rom name="other.bin" size="4" md5="{digest}"/>
            </game></datafile>"#
            ),
        )?;
        let mut session = Session::open_dat(&dat)?;
        session.save(&original)?;
        let before = session.plan_fingerprint().unwrap().to_owned();
        let preferences = SourcePreferences::from_internet_archive_items(
            true,
            vec!["first".into(), "second".into()],
        )?;
        session.compare_row_with(
            0,
            &preferences,
            &mut Vec::new(),
            DiscoveryProviders {
                list_item: |item: &str| {
                    Ok(ItemListing {
                        item_id: item.to_owned(),
                        files: vec![ListedFile {
                            path: format!("{item}/test.bin"),
                            size: Some(4),
                            md5: Some(digest.into()),
                            sha1: None,
                            crc32: None,
                        }],
                    })
                },
                list_release: unexpected_release,
            },
        )?;
        let comparison = session.comparison().unwrap();
        assert_eq!(comparison.candidates.len(), 2);
        assert_eq!(comparison.candidates[1].file_path, "second/test.bin");
        assert!(session.choose_candidate(1, 1).is_err());
        assert_eq!(session.plan_fingerprint(), Some(before.as_str()));

        session.choose_candidate(0, 1)?;
        session.set_skipped(1, true)?;
        assert!(!session.can_download());
        session.save(&reviewed)?;
        assert_ne!(session.plan_fingerprint(), Some(before.as_str()));
        let reopened = Session::open_plan(&reviewed)?;
        let rows: Vec<_> = reopened.review_rows().collect();
        assert_eq!(rows[0].file_path, Some("second/test.bin"));
        assert_eq!(rows[0].evidence, Some("listing MD5 matches"));
        assert!(rows[1].skipped);
        let report = root.path().join("disabled.csv");
        let mut disabled = preferences;
        assert!(disabled.set_enabled(crate::sources::SourceId::InternetArchiveItems, false));
        reopened.export_csv_with_preferences(&report, Some(&disabled))?;
        let text = std::fs::read_to_string(report)?;
        assert!(text.contains("\"needs_review\",\"Internet Archive\",\"second\""));
        assert!(text.contains(SourceReview::Disabled.reason()));
        assert!(text.contains("listing MD5 matches"));
        Ok(())
    }

    #[test]
    fn csv_reports_the_item_and_reason_for_a_live_tie() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let dat = root.path().join("sample.dat");
        let digest = "098f6bcd4621d373cade4e832627b4f6";
        std::fs::write(
            &dat,
            format!(
                r#"<datafile><game name="Example"><rom name="test.bin" size="4" md5="{digest}"/></game></datafile>"#
            ),
        )?;
        let mut session = Session::open_dat(&dat)?;
        let preferences =
            SourcePreferences::from_internet_archive_items(true, vec!["item".into()])?;
        session.search_with(&preferences, &mut Vec::new(), |id| {
            Ok(ItemListing {
                item_id: id.to_owned(),
                files: ["one", "two"]
                    .into_iter()
                    .map(|folder| ListedFile {
                        path: format!("{folder}/test.bin"),
                        size: Some(4),
                        md5: Some(digest.into()),
                        sha1: None,
                        crc32: None,
                    })
                    .collect(),
            })
        })?;
        let report = root.path().join("review.csv");
        session.export_csv(&report)?;
        let text = std::fs::read_to_string(report)?;
        assert!(text.contains("\"ambiguous\""));
        assert!(text.contains("2 equally ranked candidates in \"\"item\"\""));
        Ok(())
    }
}
