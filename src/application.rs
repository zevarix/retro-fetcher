//! Shared plan and source operations for the desktop presentation.

pub use crate::discover_command::DiscoveryCache;
pub use crate::torrent::TorrentCacheLease;

pub use crate::download::{
    ArchiveCopyChoice, ArchiveCopyEntry, ArchiveCopyIssue, ArchiveCopyReport, ArchiveCopyReview,
    ArchiveInspection, ArchiveMatch, CacheCleanupDisposition, CacheCleanupEntry,
    CacheCleanupItemResult, CacheCleanupResult, CacheCleanupReview, CopyConsent, DownloadRun,
    StorageCategory, StoragePhase, StorageProgress, StorageUsage, WorkspaceStorage,
    apply_workspace_cache_cleanup, inspect_download_run_storage, inspect_workspace_storage,
    list_download_runs, list_download_runs_with_stop,
    review_download_run_cache_cleanup_with_readers, review_workspace_cache_cleanup,
    review_workspace_cache_cleanup_with_readers,
};

mod batch_review;
mod batch_run;
mod catalog_batch;
pub mod desktop_handoff;
mod discovery_continuation;
mod minerva_batch;
mod minerva_review;
#[cfg(test)]
mod region_tests;
mod regions;
mod sharing;

pub use crate::download::BatchVerifiedHandoff;
pub use crate::torrent::sharing_service::{
    DesktopSharing, DesktopSharingSettings, DesktopSharingView, TorrentShareAction,
    TorrentShareState, TorrentShareStatus,
};
pub(crate) use batch_run::SavedRun;
pub use batch_run::{BatchRun, ReviewedRunRow};
pub use catalog_batch::{
    BatchCatalog, BatchFingerprint, BatchReviewRow, BatchRowId, BatchSelection, BatchSession,
    BatchSnapshot, BatchSummary, CatalogId, CatalogWorkToken,
};
pub use discovery_continuation::SourceReadiness;
pub use minerva_review::TorrentBatchReview;
pub use regions::Region;
use regions::RegionSelection;
pub(crate) use sharing::{SharingCompletion, VerifiedSeedRows};
pub use sharing::{TorrentShareMember, TorrentShareReview};
mod source_checks;

use std::borrow::Cow;
use std::collections::HashSet;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::AtomicBool;

use source_checks::{CheckedSources, local_locator_review, local_review};

pub use crate::batch::{BatchEstimate, CandidateChoice, RowComparison};
use crate::discover_command::{
    AMBIGUOUS_REVIEW, DiscoveryProviders, DiscoveryReporting, SearchNote,
    search_with_providers_observed,
};
pub use crate::discover_command::{
    DiscoveryControl, DiscoveryProgress, DiscoveryRowCounts, ItemAmbiguity,
};
pub use crate::discovery_diagnostics::{
    DiscoveryDiagnostic, DiscoveryProblem, DiscoverySourcePhase, UnresolvedDiscovery,
};
use crate::download::{self, DesktopDestination, DownloadPaths};
pub use crate::download::{
    BatchRetryReview, BatchSharingChoice, CompletedTorrent, DownloadProgress, DownloadReporter,
    DownloadSelection, HandoffPhase, HandoffProgress, PartialRestartReview, RecoveryFailure,
    RowOutcome, TransferRate, VerifiedHandoff, WorkspaceRow, WorkspaceStatus,
};
use crate::edgeemu::{self, EdgeEmu, EdgeEmuAsset, EdgeEmuCandidate};
use crate::github_releases::{GithubReleaseListing, GithubReleaseScope, GithubReleases};
use crate::internet_archive::{InternetArchive, ItemListing};
use crate::minerva;
use crate::plan::{Plan, PlanKind, ProviderLocator, Rom};
use crate::torrent;
pub use crate::torrent::TorrentDownloadStatus;
pub use crate::torrent::TorrentFile;
pub use crate::torrent::batch_download::{
    TorrentBatchProgress, TorrentBatchState, TorrentBatchStats,
};
pub use crate::torrent::diagnostics::TorrentFailureDiagnostics;
pub use crate::torrent::seed::{
    RatioLimit, SeedHold, SeedIntent, SeedOptions, SeedSnapshot, StoppedShareLabel, VerifiedSeed,
};

use crate::source_suggestions::{self, AlreadySelected};
pub use crate::source_suggestions::{
    ItemAvailability, ItemSuggestion, ItemSuggestions, ListingCoverage, internet_archive_item_id,
};
use crate::sources::SourceId;
pub use crate::sources::{SourcePreferences, SourceReview};

/// A plan and the fingerprint of the exact saved version available for review.
pub struct Session {
    plan: Plan,
    regions: OnceLock<Vec<Region>>,
    region_selection: Option<RegionSelection>,
    fingerprint: Option<String>,
    saved_sources: Vec<bool>,
    saved_source_ids: HashSet<SourceId>,
    checked_sources: CheckedSources,
    evidence: Vec<SearchNote>,
    discovery_diagnostics: Vec<DiscoveryDiagnostic>,
    suggestions: Option<ItemSuggestions>,
    comparison: Option<RowComparison>,
    last_items: Vec<String>,
    minerva_review: minerva_review::MinervaReview,
}

impl Session {
    /// Copy review metadata for a catalog worker while the visible draft stays intact.
    pub(crate) fn worker_copy(&self) -> Self {
        Self {
            plan: self.plan.clone(),
            regions: self.regions.clone(),
            region_selection: self.region_selection.clone(),
            fingerprint: self.fingerprint.clone(),
            saved_sources: self.saved_sources.clone(),
            saved_source_ids: self.saved_source_ids.clone(),
            checked_sources: self.checked_sources.clone(),
            evidence: self.evidence.clone(),
            discovery_diagnostics: self.discovery_diagnostics.clone(),
            suggestions: self.suggestions.clone(),
            comparison: self.comparison.clone(),
            last_items: self.last_items.clone(),
            minerva_review: self.minerva_review.clone(),
        }
    }

    pub fn open_dat(path: &Path) -> io::Result<Self> {
        Ok(Self::new(Plan::open_catalog(path)?, None))
    }

    /// An app-to-app open always admits a portable request, even after renaming.
    pub fn open_collection_request(path: &Path) -> io::Result<Self> {
        Ok(Self::new(crate::collection_request::open(path)?, None))
    }

    pub fn catalog_id(&self) -> io::Result<CatalogId> {
        self.plan.catalog_id()
    }

    pub fn open_plan(path: &Path) -> io::Result<Self> {
        let (plan, fingerprint) = Plan::open_with_fingerprint(path)?;
        Ok(Self::new(plan, Some(fingerprint)))
    }

    /// Reopen the approved plan stored with a desktop download workspace.
    pub fn open_workspace(workspace: &Path) -> io::Result<(Self, PathBuf)> {
        let saved = download::open_workspace_plan(&DesktopDestination::open(workspace)?.workspace)?;
        Ok((Self::new(saved.plan, Some(saved.fingerprint)), saved.path))
    }

    /// Reopen exactly the run selected from `list_download_runs`. Its opaque
    /// key is distinct from the retained plan's exact byte fingerprint.
    pub fn open_workspace_run(destination: &Path, run_id: &str) -> io::Result<(Self, PathBuf)> {
        let layout = DesktopDestination::open_run(destination, run_id)?;
        let saved = download::open_workspace_plan(&layout.workspace)?;
        Ok((Self::new(saved.plan, Some(saved.fingerprint)), saved.path))
    }

    pub fn open_archive_url(
        url: &str,
        preferences: &SourcePreferences,
        output: &mut impl Write,
    ) -> io::Result<Self> {
        let archive = InternetArchive::new();
        Self::open_archive_url_with(url, preferences, output, |item| archive.list_item(item))
    }

    fn open_archive_url_with(
        url: &str,
        preferences: &SourcePreferences,
        output: &mut impl Write,
        list_item: impl FnOnce(&str) -> io::Result<ItemListing>,
    ) -> io::Result<Self> {
        let url = crate::archive_url::parse(url)?;
        if !preferences.internet_archive_enabled() {
            return Err(io::Error::other(SourceReview::Disabled.reason()));
        }
        writeln!(
            output,
            "Reading public Internet Archive item {:?}",
            url.item_id
        )?;
        output.flush()?;
        let listing = list_item(&url.item_id)?;
        let plan = Plan::from_archive_listing(listing, url.file_path.as_deref())?;
        Ok(Self::new(plan, None))
    }

    pub fn is_archive_download(&self) -> bool {
        self.plan.kind() == PlanKind::ArchiveFiles
    }

    pub fn catalog_header(&self) -> (Option<&str>, Option<&str>) {
        let header = &self.plan.catalog().header;
        (header.name.as_deref(), header.version.as_deref())
    }

    pub(crate) fn choose_torrent(
        &mut self,
        row: usize,
        magnet: &str,
        index: Option<usize>,
        stopped: &AtomicBool,
    ) -> io::Result<()> {
        self.require_dat()?;
        let rom = self
            .plan
            .sets()
            .iter()
            .flat_map(|set| &set.roms)
            .nth(row)
            .ok_or_else(dat_row_required)?;
        if let Some(reason) = rom.review_reason() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, reason));
        }
        let (member, window) = torrent::catalog_batch::inspect_magnet(magnet, index, stopped)?;
        self.apply_magnet_review(row, member, window)
    }

    pub fn has_saved_torrent_sources(&self) -> bool {
        self.regional_plan()
            .map_or(&self.saved_source_ids, |scope| &scope.source_ids)
            .contains(&SourceId::BitTorrentMagnet)
    }

    pub(crate) fn search_minerva(
        &self,
        row: usize,
        scope: &str,
    ) -> io::Result<minerva::SearchResults> {
        let (rom, set) = self.reviewable_dat_names(row)?;
        minerva::search(rom, set, scope)
    }

    pub(crate) fn search_minerva_directory(
        &self,
        row: usize,
        scope: &str,
    ) -> io::Result<minerva::SearchResults> {
        let (rom, set) = self.reviewable_dat_names(row)?;
        minerva::BatchSearch::for_catalog(&self.plan.catalog().header)
            .search(rom, set, scope)?
            .ok_or_else(|| io::Error::other("MiNERVA catalog lookup limit reached"))
    }

    pub(crate) fn search_edge_emu(
        &self,
        row: usize,
        provider: &EdgeEmu,
    ) -> io::Result<Vec<EdgeEmuCandidate>> {
        let (rom, set) = self.reviewable_dat_names(row)?;
        let mut candidates = provider.search(edgeemu::search_title(set))?;
        candidates.retain(|candidate| candidate.matches_component(set, rom));
        Ok(candidates)
    }

    pub(crate) fn choose_edge_emu(
        &mut self,
        row: usize,
        candidate: &EdgeEmuCandidate,
        provider: &EdgeEmu,
    ) -> io::Result<()> {
        self.choose_edge_emu_with(row, candidate, |candidate| provider.inspect(candidate))
    }

    fn choose_edge_emu_with(
        &mut self,
        row: usize,
        candidate: &EdgeEmuCandidate,
        inspect: impl FnOnce(&EdgeEmuCandidate) -> io::Result<EdgeEmuAsset>,
    ) -> io::Result<()> {
        let (rom, set) = self.reviewable_dat_names(row)?;
        if !candidate.matches_component(set, rom) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "The EdgeEmu ZIP must match the set name or DAT filename",
            ));
        }
        let rom = self
            .plan
            .sets_mut()
            .iter_mut()
            .flat_map(|set| &mut set.roms)
            .nth(row)
            .ok_or_else(dat_row_required)?;
        if let Some(reason) = rom.edge_emu_review_reason(candidate) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, reason));
        }
        let asset = inspect(candidate)?;
        if asset.candidate != *candidate {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "ZIP metadata does not match the selected EdgeEmu file",
            ));
        }
        asset.validate()?;
        rom.source = Some(ProviderLocator::EdgeEmu(asset));
        rom.evidence = None;
        self.plan.upgrade();
        self.fingerprint = None;
        self.checked_sources = CheckedSources::default();
        self.refresh_minerva_review()
    }

    fn reviewable_dat_names(&self, row: usize) -> io::Result<(&str, &str)> {
        self.require_dat()?;
        let (set, rom) = self
            .plan
            .sets()
            .iter()
            .flat_map(|set| set.roms.iter().map(move |rom| (set, rom)))
            .nth(row)
            .ok_or_else(dat_row_required)?;
        if let Some(reason) = rom.review_reason() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, reason));
        }
        Ok((&rom.name, &set.name))
    }

    pub(crate) fn choose_minerva(
        &mut self,
        row: usize,
        candidate: &minerva::Candidate,
        stopped: &AtomicBool,
    ) -> io::Result<()> {
        self.choose_minerva_with(row, candidate, |magnet, index, path| {
            Self::inspect_minerva_member(magnet, index, path, stopped)
        })
    }

    fn inspect_minerva_member(
        magnet: &str,
        index: Option<usize>,
        path: &str,
        stopped: &AtomicBool,
    ) -> io::Result<TorrentFile> {
        if let Some(index) = index {
            torrent::inspect(magnet, Some(index), stopped)
        } else {
            torrent::inspect_path(magnet, path, stopped)
        }
    }

    fn choose_minerva_with(
        &mut self,
        row: usize,
        candidate: &minerva::Candidate,
        inspect: impl FnOnce(&str, Option<usize>, &str) -> io::Result<TorrentFile>,
    ) -> io::Result<()> {
        self.choose_torrent_with(row, || {
            let magnet = format!("magnet:?xt=urn:btih:{}", candidate.info_hash);
            let path = candidate.path.strip_prefix("./").ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "Invalid MiNERVA catalog path")
            })?;
            let file = inspect(&magnet, candidate.file_index, path)?;
            if file.path != path
                || file.info_hash != candidate.info_hash
                || candidate
                    .file_index
                    .is_some_and(|index| file.index != index)
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Torrent metadata does not match the MiNERVA catalog member",
                ));
            }
            Ok(file)
        })
    }

    fn choose_torrent_with(
        &mut self,
        row: usize,
        inspect: impl FnOnce() -> io::Result<TorrentFile>,
    ) -> io::Result<()> {
        self.require_dat()?;
        let rom = self
            .plan
            .sets_mut()
            .iter_mut()
            .flat_map(|set| &mut set.roms)
            .nth(row)
            .ok_or_else(dat_row_required)?;
        if let Some(reason) = rom.review_reason() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, reason));
        }
        let file = inspect()?;
        if let Some(reason) = rom.torrent_review_reason(&file) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, reason));
        }
        rom.source = Some(ProviderLocator::BitTorrent(file));
        rom.evidence = None;
        self.plan.upgrade();
        self.fingerprint = None;
        self.checked_sources = CheckedSources::default();
        self.refresh_minerva_review()
    }

    fn new(plan: Plan, fingerprint: Option<String>) -> Self {
        let (saved_sources, saved_source_ids) = source_rows(&plan);
        let minerva_review = minerva_review::MinervaReview::opened(&plan);
        Self {
            regions: OnceLock::new(),
            region_selection: None,
            plan,
            fingerprint,
            saved_sources,
            saved_source_ids,
            checked_sources: CheckedSources::default(),
            evidence: Vec::new(),
            discovery_diagnostics: Vec::new(),
            suggestions: None,
            comparison: None,
            last_items: Vec::new(),
            minerva_review,
        }
    }

    /// Save to a new path and bind the reviewed plan to the bytes read back.
    pub fn save(&mut self, path: &Path) -> io::Result<()> {
        self.export_plan(path)?;
        let (saved, fingerprint) = Plan::open_with_fingerprint(path)?;
        if saved != *self.effective_plan() {
            return Err(io::Error::other("The plan changed after it was saved"));
        }
        self.bind_reviewed_plan(&saved, fingerprint);
        Ok(())
    }

    /// Export a portable copy without changing the active workspace approval.
    pub fn export_plan(&self, path: &Path) -> io::Result<()> {
        self.effective_plan().save(path)
    }

    fn bind_reviewed_plan(&mut self, saved: &Plan, fingerprint: String) {
        let (rows, ids) = source_rows(saved);
        if self.region_selection.is_some() {
            for (original, approved) in self.saved_sources.iter_mut().zip(rows) {
                *original |= approved;
            }
            self.saved_source_ids.extend(ids);
        } else {
            (self.saved_sources, self.saved_source_ids) = (rows, ids);
        }
        self.fingerprint = Some(fingerprint);
    }

    /// Bind the current selection to a workspace before a desktop run. Legacy
    /// workspaces still use the fingerprint from their originally reviewed plan.
    pub fn approve_workspace(
        &mut self,
        workspace: &Path,
        preferences: &SourcePreferences,
    ) -> io::Result<Option<PathBuf>> {
        self.check_workspace_approval(preferences)?;
        self.bind_workspace(workspace)
    }

    /// Approve a desktop destination and return its private workspace and saved plan.
    pub fn approve_download_destination(
        &mut self,
        destination: &Path,
        preferences: &SourcePreferences,
    ) -> io::Result<(PathBuf, Option<PathBuf>)> {
        self.approve_download_destination_with_stop(
            destination,
            preferences,
            &AtomicBool::new(false),
        )
    }

    /// Approve after a cancellable verification of existing output paths.
    pub fn approve_download_destination_with_stop(
        &mut self,
        destination: &Path,
        preferences: &SourcePreferences,
        stopped: &AtomicBool,
    ) -> io::Result<(PathBuf, Option<PathBuf>)> {
        self.check_workspace_approval(preferences)?;
        let layout = DesktopDestination::prepare_for_plan_with_stop(
            destination,
            crate::run_plan::BorrowedPlan::Single(self.effective_plan()),
            self.fingerprint.as_deref(),
            stopped,
        )?;
        crate::verification::check_stopped(stopped)?;
        let plan = self.bind_workspace(&layout.workspace)?;
        Ok((layout.workspace, plan))
    }

    fn check_workspace_approval(&self, preferences: &SourcePreferences) -> io::Result<()> {
        if !self.can_start_download() {
            return Err(io::Error::other(
                "Choose at least one file with a reviewed source before downloading",
            ));
        }
        self.check_sources_for_approval(preferences)
    }

    fn check_sources_for_approval(&self, preferences: &SourcePreferences) -> io::Result<()> {
        if let Some(review) = self
            .effective_plan()
            .sets()
            .iter()
            .flat_map(|set| &set.roms)
            .enumerate()
            .find_map(|(index, rom)| {
                let source = rom.source.as_ref()?;
                local_locator_review(source, preferences).or_else(|| {
                    (!rom.skipped)
                        .then(|| self.checked_sources.review(index)?.err())
                        .flatten()
                })
            })
        {
            return Err(io::Error::other(review.reason()));
        }
        Ok(())
    }

    fn bind_workspace(&mut self, workspace: &Path) -> io::Result<Option<PathBuf>> {
        let saved = download::approve_workspace_plan(
            workspace,
            self.effective_plan(),
            self.fingerprint.as_deref(),
        )?;
        Ok(saved.map(|saved| {
            self.bind_reviewed_plan(&saved.plan, saved.fingerprint);
            saved.path
        }))
    }

    /// Find the workspace-owned copy for retry and torrent sharing.
    pub fn approved_workspace_plan_path(&self, workspace: &Path) -> io::Result<Option<PathBuf>> {
        let layout = self.bound_destination(workspace)?;
        download::workspace_plan_path(&layout.workspace, self.reviewed_fingerprint()?)
    }

    /// Locate the internal workspace for storing and reopening sharing approvals.
    pub fn download_workspace_path(destination: &Path) -> io::Result<PathBuf> {
        Ok(DesktopDestination::open(destination)?.workspace)
    }

    /// Locate this approved run without choosing another saved run in a shared
    /// output folder. Sharing and retries retain this exact workspace binding.
    pub fn download_workspace_path_for_run(&self, destination: &Path) -> io::Result<PathBuf> {
        Ok(self.bound_destination(destination)?.workspace)
    }

    fn bound_destination(&self, destination: &Path) -> io::Result<DesktopDestination> {
        DesktopDestination::open_for_plan(
            destination,
            crate::run_plan::BorrowedPlan::Single(self.effective_plan()),
            self.fingerprint.as_deref(),
        )
    }

    pub fn search(
        &mut self,
        preferences: &SourcePreferences,
        output: &mut impl Write,
    ) -> io::Result<()> {
        self.search_using(preferences, output, None, None)
    }

    /// Find candidates with typed progress and a stop request between provider calls.
    pub fn search_observed(
        &mut self,
        preferences: &SourcePreferences,
        output: &mut impl Write,
        control: DiscoveryControl<'_>,
    ) -> io::Result<()> {
        self.search_using(preferences, output, Some(control), None)
    }

    fn search_using(
        &mut self,
        preferences: &SourcePreferences,
        output: &mut impl Write,
        control: Option<DiscoveryControl<'_>>,
        cache: Option<crate::discover_command::DiscoveryMode<'_>>,
    ) -> io::Result<()> {
        let archive = InternetArchive::new();
        let github = GithubReleases::new();
        self.search_providers(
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

    #[cfg(test)]
    fn search_with(
        &mut self,
        preferences: &SourcePreferences,
        output: &mut impl Write,
        list_item: impl FnMut(&str) -> io::Result<ItemListing>,
    ) -> io::Result<()> {
        self.search_providers(
            preferences,
            output,
            None,
            None,
            DiscoveryProviders {
                list_item,
                list_release: |_: &GithubReleaseScope| Err(io::ErrorKind::NotFound.into()),
            },
        )
    }

    fn search_providers(
        &mut self,
        preferences: &SourcePreferences,
        output: &mut impl Write,
        control: Option<DiscoveryControl<'_>>,
        cache: Option<crate::discover_command::DiscoveryMode<'_>>,
        providers: DiscoveryProviders<
            impl FnMut(&str) -> io::Result<ItemListing>,
            impl FnMut(&GithubReleaseScope) -> io::Result<GithubReleaseListing>,
        >,
    ) -> io::Result<()> {
        self.require_dat()?;
        if let Some(control) = &control {
            control.check_stopped()?;
        }
        for (index, rom) in self
            .plan
            .sets_mut()
            .iter_mut()
            .flat_map(|set| &mut set.roms)
            .enumerate()
        {
            if !self.saved_sources.get(index).copied().unwrap_or(false) {
                rom.source = None;
                rom.evidence = None;
            }
        }
        // A failed search can still have proposed locators before the error.
        self.fingerprint = None;
        self.evidence.clear();
        self.discovery_diagnostics.clear();
        self.comparison = None;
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
                    evidence.push(note);
                },
                output,
                diagnostics: &mut self.discovery_diagnostics,
                control,
                selection: None,
            },
            providers,
        );
        checked.update_pending_after_search(&self.saved_sources);
        let review = self.refresh_minerva_review();
        result.and(review)
    }

    /// Redacted provider failures observed in the most recent discovery pass.
    pub fn discovery_diagnostics(&self) -> &[DiscoveryDiagnostic] {
        &self.discovery_diagnostics
    }

    /// Search the explicitly reviewed item IDs in selection order.
    pub fn search_internet_archive(
        &mut self,
        preferences: &SourcePreferences,
        items: &[String],
        output: &mut impl Write,
    ) -> io::Result<()> {
        self.search_internet_archive_using(preferences, items, output, None)
    }

    /// Observe and stop discovery within the explicitly reviewed item IDs.
    pub fn search_internet_archive_observed(
        &mut self,
        preferences: &SourcePreferences,
        items: &[String],
        output: &mut impl Write,
        control: DiscoveryControl<'_>,
    ) -> io::Result<()> {
        self.search_internet_archive_using(preferences, items, output, Some(control))
    }

    fn search_internet_archive_using(
        &mut self,
        preferences: &SourcePreferences,
        items: &[String],
        output: &mut impl Write,
        control: Option<DiscoveryControl<'_>>,
    ) -> io::Result<()> {
        if !preferences.internet_archive_enabled() {
            return Err(io::Error::other(SourceReview::Disabled.reason()));
        }
        let scoped = preferences.for_internet_archive_search(items.to_vec())?;
        self.search_using(&scoped, output, control, None)
    }

    pub fn suggest_items(
        &mut self,
        preferences: &SourcePreferences,
        item: Option<&str>,
        output: &mut impl Write,
    ) -> io::Result<()> {
        self.require_dat()?;
        if !preferences.internet_archive_enabled() {
            return Err(io::Error::other(SourceReview::Disabled.reason()));
        }
        self.suggestions = None;
        self.suggestions = Some(source_suggestions::suggest(
            &self.plan,
            item,
            AlreadySelected::SavedRows(&self.saved_sources),
            output,
        )?);
        Ok(())
    }

    pub fn item_suggestions(&self) -> Option<&ItemSuggestions> {
        self.suggestions.as_ref()
    }

    pub fn has_saved_sources(&self) -> bool {
        !self.saved_source_ids.is_empty()
    }

    pub fn has_more_saved_sources_to_check(&self) -> bool {
        self.checked_sources.has_pending()
    }

    pub fn saved_source_review(&self, preferences: &SourcePreferences) -> Option<SourceReview> {
        let ids = self
            .regional_plan()
            .map_or(&self.saved_source_ids, |scope| &scope.source_ids);
        ids.iter()
            .find_map(|id| local_review(*id, preferences))
            .or_else(|| {
                if !ids.contains(&SourceId::CustomHttps) {
                    return None;
                }
                self.effective_plan()
                    .sets()
                    .iter()
                    .flat_map(|set| &set.roms)
                    .zip(&self.saved_sources)
                    .filter(|(_, saved)| **saved)
                    .filter_map(|(rom, _)| rom.source.as_ref())
                    .find_map(|source| local_locator_review(source, preferences))
            })
    }

    /// Check the current listings without changing the reviewed locators or plan fingerprint.
    pub fn check_saved_sources(
        &mut self,
        preferences: &SourcePreferences,
        output: &mut impl Write,
    ) -> io::Result<()> {
        self.checked_sources =
            self.checked_sources
                .check(&self.plan, &self.saved_sources, preferences, output)?;
        Ok(())
    }

    pub fn download(
        &self,
        workspace: &Path,
        preferences: &SourcePreferences,
        stopped: &AtomicBool,
        output: &mut impl Write,
    ) -> io::Result<()> {
        download::run(
            self.effective_plan(),
            self.download_fingerprint(preferences)?,
            workspace,
            preferences.https_manifests(),
            stopped,
            output,
        )
    }

    /// Run a desktop download and report fresh torrent verification after its
    /// result receipt is written. The callback runs synchronously on the queue.
    pub fn download_with_torrent_completions(
        &self,
        workspace: &Path,
        preferences: &SourcePreferences,
        selection: DownloadSelection,
        stopped: &AtomicBool,
        output: &mut impl Write,
        on_torrent_completed: &mut dyn FnMut(CompletedTorrent),
    ) -> io::Result<()> {
        self.download_observed(
            workspace,
            preferences,
            selection,
            stopped,
            DownloadReporter {
                storage_readers: None,
                output,
                on_torrent_completed: Some(on_torrent_completed),
                on_progress: None,
            },
        )
    }

    /// Run the reviewed selection with live progress and optional torrent completion events.
    pub fn download_observed(
        &self,
        workspace: &Path,
        preferences: &SourcePreferences,
        selection: DownloadSelection,
        stopped: &AtomicBool,
        reporter: DownloadReporter<'_, impl Write>,
    ) -> io::Result<()> {
        let layout = self.bound_destination(workspace)?;
        self.run_observed(
            DownloadPaths {
                workspace: &layout.workspace,
                output: layout.output.as_deref(),
            },
            preferences,
            selection,
            stopped,
            reporter,
        )
    }

    fn run_observed(
        &self,
        paths: DownloadPaths<'_>,
        preferences: &SourcePreferences,
        selection: DownloadSelection,
        stopped: &AtomicBool,
        reporter: DownloadReporter<'_, impl Write>,
    ) -> io::Result<()> {
        match selection {
            DownloadSelection::All => download::run_selection_at(
                self.effective_plan(),
                self.download_fingerprint(preferences)?,
                paths,
                download::RunSelection::All,
                preferences.https_manifests(),
                stopped,
                reporter,
            ),
            DownloadSelection::RetryRow(row) => {
                self.submit_row(paths, preferences, row, None, stopped, reporter)
            }
            DownloadSelection::RetryRows(rows) => {
                let plan = self.effective_plan();
                let view =
                    crate::run_plan::RunView::new(crate::run_plan::BorrowedPlan::Single(plan))?;
                batch_run::check_retry_rows(&view, &rows, preferences)?;
                download::run_selection_at(
                    plan,
                    self.reviewed_fingerprint()?,
                    paths,
                    download::RunSelection::Rows(rows),
                    preferences.https_manifests(),
                    stopped,
                    reporter,
                )
            }
            DownloadSelection::RestartPartial(review) => self.submit_row(
                paths,
                preferences,
                review.row,
                Some(*review),
                stopped,
                reporter,
            ),
        }
    }

    fn download_fingerprint(&self, preferences: &SourcePreferences) -> io::Result<&str> {
        let fingerprint = self.reviewed_fingerprint()?;
        if let Some(review) = self.saved_source_review(preferences) {
            return Err(io::Error::other(review.reason()));
        }
        Ok(fingerprint)
    }

    /// Recover the most recent recorded outcome for each row of this reviewed plan.
    pub fn workspace_status(&self, workspace: &Path) -> io::Result<WorkspaceStatus> {
        let layout = self.bound_destination(workspace)?;
        let view = crate::run_plan::RunView::new(crate::run_plan::BorrowedPlan::Single(
            self.effective_plan(),
        ))?;
        download::workspace_status_view_at(
            &view,
            self.reviewed_fingerprint()?,
            DownloadPaths {
                workspace: &layout.workspace,
                output: layout.output.as_deref(),
            },
        )
    }

    /// Start upload-only sharing for selected torrent rows in this saved plan.
    pub async fn start_verified_seeding(
        &self,
        workspace: &Path,
        metainfo: impl Into<tokio_util::bytes::Bytes>,
        rows: &[usize],
        settings: SeedOptions,
    ) -> io::Result<VerifiedSeed> {
        use torrent::seed::SeedStart;
        let layout = self.bound_destination(workspace)?;
        match self
            .seed_reviewed_rows(&layout.workspace, metainfo.into(), rows, settings, None)
            .await?
        {
            SeedStart::Live(seed) => Ok(seed),
            SeedStart::Inactive(_) => Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Saved torrent sharing is paused, stopped, or needs review",
            )),
        }
    }

    /// Retry one one-based row of the exact approved plan in an existing workspace.
    pub fn retry_row(
        &self,
        workspace: &Path,
        preferences: &SourcePreferences,
        row: usize,
        restart_partial: bool,
        stopped: &AtomicBool,
        output: &mut impl Write,
    ) -> io::Result<()> {
        let restart = if restart_partial {
            Some(self.review_partial_restart(workspace, row)?)
        } else {
            None
        };
        let selection = restart.map_or(DownloadSelection::RetryRow(row), |review| {
            DownloadSelection::RestartPartial(Box::new(review))
        });
        self.download_observed(
            workspace,
            preferences,
            selection,
            stopped,
            DownloadReporter {
                storage_readers: None,
                output,
                on_torrent_completed: None,
                on_progress: None,
            },
        )
    }

    pub fn review_partial_restart(
        &self,
        workspace: &Path,
        row: usize,
    ) -> io::Result<PartialRestartReview> {
        download::review_partial_restart(
            &self.bound_destination(workspace)?.workspace,
            self.reviewed_fingerprint()?,
            row,
            self.reviewed_source(row)?,
        )
    }

    pub fn restart_reviewed_partial(
        &self,
        workspace: &Path,
        preferences: &SourcePreferences,
        review: PartialRestartReview,
        stopped: &AtomicBool,
        output: &mut impl Write,
    ) -> io::Result<()> {
        self.download_observed(
            workspace,
            preferences,
            DownloadSelection::RestartPartial(Box::new(review)),
            stopped,
            DownloadReporter {
                storage_readers: None,
                output,
                on_torrent_completed: None,
                on_progress: None,
            },
        )
    }

    fn reviewed_source(&self, row: usize) -> io::Result<&ProviderLocator> {
        self.reviewed_rom(row)?
            .source
            .as_ref()
            .ok_or_else(|| io::Error::other("Choose and approve a source for this row"))
    }

    fn reviewed_rom(&self, row: usize) -> io::Result<&Rom> {
        let plan = self.effective_plan();
        let rom = row
            .checked_sub(1)
            .and_then(|index| plan.sets().iter().flat_map(|set| &set.roms).nth(index))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Choose a row in the reviewed plan",
                )
            })?;
        if let Some(reason) = plan.kind().review_reason(rom) {
            return Err(io::Error::other(reason));
        }
        Ok(rom)
    }

    fn submit_row(
        &self,
        paths: DownloadPaths<'_>,
        preferences: &SourcePreferences,
        row: usize,
        restart: Option<PartialRestartReview>,
        stopped: &AtomicBool,
        reporter: DownloadReporter<'_, impl Write>,
    ) -> io::Result<()> {
        let fingerprint = self.reviewed_fingerprint()?;
        let source = self.reviewed_source(row)?;
        if let Some(review) = local_locator_review(source, preferences) {
            return Err(io::Error::other(review.reason()));
        }
        download::run_selection_at(
            self.effective_plan(),
            fingerprint,
            paths,
            download::RunSelection::Row {
                number: row,
                restart: restart.map(Box::new),
            },
            preferences.https_manifests(),
            stopped,
            reporter,
        )
    }

    fn reviewed_fingerprint(&self) -> io::Result<&str> {
        self.fingerprint.as_deref().ok_or_else(|| {
            io::Error::other("Save and review the current plan to use a download workspace")
        })
    }

    pub(crate) fn plan_fingerprint(&self) -> Option<&str> {
        self.fingerprint.as_deref()
    }

    /// Check the current files in a reviewed workspace for a read-only
    /// Retro Distro source scan. Retro Distro reviews its import separately.
    pub fn verified_handoff(&self, workspace: &Path) -> io::Result<VerifiedHandoff> {
        let fingerprint = self.fingerprint.as_deref().ok_or_else(|| {
            io::Error::other("Open the saved plan that was used for this workspace")
        })?;
        let layout = self.bound_destination(workspace)?;
        download::verified_handoff(
            self.effective_plan(),
            fingerprint,
            &layout.workspace,
            |_| Ok(()),
        )
    }

    pub fn can_download(&self) -> bool {
        self.fingerprint.is_some()
            && (!self.is_archive_download()
                || self.plan.sets()[0]
                    .roms
                    .iter()
                    .any(|rom| !rom.skipped && self.plan.kind().review_reason(rom).is_none()))
    }

    /// Whether the displayed selection has a source a fresh run can use.
    pub fn can_start_download(&self) -> bool {
        let plan = self.effective_plan();
        let kind = plan.kind();
        plan.sets().iter().flat_map(|set| &set.roms).any(|rom| {
            !rom.skipped
                && rom.source.is_some()
                && kind.review_reason(rom).is_none()
                && download::portable_relative_path(&rom.name).is_some()
        })
    }

    fn require_dat(&self) -> io::Result<()> {
        if self.is_archive_download() {
            return Err(io::Error::other(
                "Choose files from the Archive listing for this plan",
            ));
        }
        Ok(())
    }

    pub fn review_rows(&self) -> impl Iterator<Item = ReviewRow<'_>> {
        self.review_rows_with_preferences(None)
    }

    pub fn review_rows_with_preferences<'a>(
        &'a self,
        preferences: Option<&'a SourcePreferences>,
    ) -> impl Iterator<Item = ReviewRow<'a>> {
        let plan = self.effective_plan();
        plan.sets()
            .iter()
            .zip(self.plan.sets())
            .enumerate()
            .scan(0, |offset, (set_index, (set, original))| {
                let start = *offset;
                *offset += set.roms.len();
                Some((set_index, start, set, original))
            })
            .filter(|(set_index, ..)| self.region_includes(*set_index))
            .flat_map(move |(_, start, set, original)| {
                let set_name = set.name.as_str();
                let rows = set.roms.iter().zip(&original.roms).enumerate().map(move |(index, (rom, original))| {
                    let index = start + index;
                    let note = self.evidence.get(index);
                    let source_review = rom.source.as_ref().and_then(|source| {
                        preferences
                            .and_then(|prefs| local_locator_review(source, prefs))
                            .or_else(|| match self.checked_sources.review(index) {
                                Some(check) => check.err(),
                                None => (self.checked_sources.has_pending()
                                    && self.saved_sources.get(index) == Some(&true))
                                .then_some(SourceReview::CheckPending),
                            })
                    });
                    let mut row = ReviewRow::from_rom(index, set_name, rom, plan.kind(), note, source_review);
                    if rom.source.is_none() && original.source.is_some() {
                        row.review_reason = Some("This region excludes a required torrent member. Review the torrent selection before downloading.");
                        row.discovery_needs_review = true;
                    }
                    row
                });
                let unsupported = set
                    .unsupported
                    .iter()
                    .map(move |note| ReviewRow::warning(set_name, "Unsupported component", note));
                let inherited = set.sample_of.as_deref().map(|parent| {
                    ReviewRow::warning(set_name, parent, "Inherits samples from this set")
                });
                let empty = set.roms.is_empty().then(|| {
                    ReviewRow::warning(set_name, "Empty set", "Set has no explicit ROM entries")
                });
                rows.chain(unsupported).chain(inherited).chain(empty)
            })
    }
}

fn source_rows(plan: &Plan) -> (Vec<bool>, HashSet<SourceId>) {
    let mut ids = HashSet::new();
    let rows = plan
        .sets()
        .iter()
        .flat_map(|set| &set.roms)
        .map(|rom| {
            if let Some(source) = &rom.source {
                ids.insert(source.source_id());
                true
            } else {
                false
            }
        })
        .collect();
    (rows, ids)
}

/// A borrowed view of one plan row for review before transfer.
pub struct ReviewRow<'a> {
    pub index: Option<usize>,
    pub skipped: bool,
    pub provider: Option<&'static str>,
    pub set: &'a str,
    pub rom: &'a str,
    pub item_id: Option<Cow<'a, str>>,
    pub file_path: Option<&'a str>,
    pub size: Option<u64>,
    pub transfer_size: Option<u64>,
    pub transfer_md5: Option<&'a str>,
    pub source_listing_sha256: Option<&'a str>,
    pub crc32: Option<&'a str>,
    pub md5: Option<&'a str>,
    pub sha1: Option<&'a str>,
    pub sha256: Option<&'a str>,
    pub review_reason: Option<&'a str>,
    pub source_review: Option<SourceReview>,
    pub evidence: Option<&'a str>,
    pub ambiguity: Option<&'a ItemAmbiguity>,
    pub has_minerva_candidates: bool,
    pub has_edge_emu_candidates: bool,
    pub discovery_needs_review: bool,
    pub unresolved_discovery: Option<UnresolvedDiscovery>,
    pub warning: bool,
}

impl<'a> ReviewRow<'a> {
    fn from_rom(
        index: usize,
        set: &'a str,
        rom: &'a Rom,
        kind: PlanKind,
        note: Option<&'a SearchNote>,
        source_review: Option<SourceReview>,
    ) -> Self {
        let source = rom.source.as_ref();
        let source_issue = match source {
            Some(ProviderLocator::InternetArchive {
                file_size,
                file_md5,
                ..
            }) => (file_size.is_none() || file_md5.is_none())
                .then_some("The source listing omits the expected size or MD5"),
            Some(
                ProviderLocator::GithubRelease(_)
                | ProviderLocator::BitTorrent(_)
                | ProviderLocator::EdgeEmu(_)
                | ProviderLocator::HttpsManifest(_),
            ) => None,
            None => Some("No source selected"),
        };
        let (evidence, listing_review, ambiguity) = match note {
            Some(SearchNote::Candidate(evidence)) => (Some(*evidence), None, None),
            Some(
                SearchNote::Review(reason)
                | SearchNote::Unchecked(reason)
                | SearchNote::Deferred(reason)
                | SearchNote::NoMatch(reason),
            ) => (None, Some(*reason), None),
            Some(SearchNote::Ambiguous(ambiguity)) => {
                (None, Some(AMBIGUOUS_REVIEW), Some(ambiguity.as_ref()))
            }
            Some(SearchNote::Minerva(listing)) => (
                None,
                Some(listing.review_reason.unwrap_or(
                    if listing.candidates.len() == 1 && !listing.truncated {
                        "Torrent metadata has not been checked"
                    } else {
                        "MiNERVA candidates await review"
                    },
                )),
                None,
            ),
            Some(SearchNote::EdgeEmu(_)) => (None, Some("EdgeEmu candidates await review"), None),
            Some(SearchNote::SavedSourceCheck(Ok(()))) => {
                (Some("Saved source retained"), None, None)
            }
            None | Some(SearchNote::SavedSourceCheck(Err(_))) => (None, None, None),
        };
        let intrinsic_review = kind.review_reason(rom).or_else(|| {
            crate::download::portable_relative_path(&rom.name)
                .is_none()
                .then_some("This file name cannot be used as a portable output path")
        });
        Self {
            index: Some(index),
            skipped: rom.skipped,
            provider: source.map(ProviderLocator::provider_name),
            set,
            rom: &rom.name,
            item_id: source.map(ProviderLocator::scope_label),
            file_path: source.map(ProviderLocator::file_path),
            size: rom.size,
            transfer_size: source.and_then(ProviderLocator::file_size),
            transfer_md5: source.and_then(ProviderLocator::listing_md5),
            source_listing_sha256: source.and_then(ProviderLocator::listing_sha256),
            crc32: rom.hashes.crc32.as_deref(),
            md5: rom.hashes.md5.as_deref(),
            sha1: rom.hashes.sha1.as_deref(),
            sha256: rom.hashes.sha256.as_deref(),
            review_reason: intrinsic_review.or(listing_review).or(source_issue),
            source_review,
            evidence: if kind == PlanKind::ArchiveFiles && intrinsic_review.is_none() {
                Some("Internet Archive listing size and MD5")
            } else {
                rom.evidence
                    .map(crate::discovery::Evidence::label)
                    .or(evidence)
            },
            ambiguity,
            has_minerva_candidates: matches!(note, Some(SearchNote::Minerva(_))),
            has_edge_emu_candidates: matches!(note, Some(SearchNote::EdgeEmu(_))),
            discovery_needs_review: matches!(note, Some(SearchNote::Review(_))),
            unresolved_discovery: match note {
                Some(SearchNote::NoMatch(_)) => Some(UnresolvedDiscovery::NoMatch),
                Some(SearchNote::Deferred(_)) => Some(UnresolvedDiscovery::Deferred),
                Some(SearchNote::Minerva(listing)) if listing.deferred => {
                    Some(UnresolvedDiscovery::Deferred)
                }
                Some(SearchNote::Minerva(listing))
                    if !listing.truncated
                        && listing.review_reason.is_none()
                        && listing.candidates.len() == 1 =>
                {
                    Some(UnresolvedDiscovery::Unchecked)
                }
                Some(SearchNote::Unchecked(_)) => Some(UnresolvedDiscovery::Unchecked),
                None if source.is_none() => Some(UnresolvedDiscovery::Unchecked),
                _ => None,
            },
            warning: !rom.skipped && intrinsic_review.is_some(),
        }
    }

    fn warning(set: &'a str, rom: &'a str, reason: &'a str) -> Self {
        Self {
            index: None,
            skipped: false,
            provider: None,
            set,
            rom,
            item_id: None,
            file_path: None,
            size: None,
            transfer_size: None,
            transfer_md5: None,
            source_listing_sha256: None,
            crc32: None,
            md5: None,
            sha1: None,
            sha256: None,
            review_reason: Some(reason),
            source_review: None,
            evidence: None,
            ambiguity: None,
            has_minerva_candidates: false,
            has_edge_emu_candidates: false,
            discovery_needs_review: false,
            unresolved_discovery: None,
            warning: true,
        }
    }
}

fn dat_row_required() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "Choose a row in the DAT")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_rows_keep_expected_dat_hashes_separate_from_listing_evidence() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let dat = directory.path().join("expectations.dat");
        std::fs::write(
            &dat,
            r#"<datafile><game name="Example">
            <rom name="complete.bin" size="3" crc="352441c2" md5="900150983cd24fb0d6963f7d28e17f72" sha1="a9993e364706816aba3e25717850c26c9cd0d89d" sha256="ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"/>
            <rom name="fallback.bin" size="4" crc="ed82cd11" md5="e2fc714c4727ee9395f324cd2e7f331f" sha1="81fe8bfe87576c3ecb22426f8e57847382917acf"/>
            </game></datafile>"#,
        )?;
        let mut session = Session::open_dat(&dat)?;

        {
            let mut rows = session.review_rows();
            let complete = rows.next().unwrap();
            assert_eq!(complete.size, Some(3));
            assert_eq!(complete.crc32, Some("352441c2"));
            assert_eq!(complete.md5, Some("900150983cd24fb0d6963f7d28e17f72"));
            assert_eq!(
                complete.sha1,
                Some("a9993e364706816aba3e25717850c26c9cd0d89d")
            );
            assert_eq!(
                complete.sha256,
                Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
            );
            assert_eq!(complete.provider, None);
            assert_eq!(complete.transfer_md5, None);
            let fallback = rows.next().unwrap();
            assert_eq!(fallback.sha256, None);
            assert_eq!(fallback.crc32, Some("ed82cd11"));
            assert_eq!(fallback.md5, Some("e2fc714c4727ee9395f324cd2e7f331f"));
            assert_eq!(
                fallback.sha1,
                Some("81fe8bfe87576c3ecb22426f8e57847382917acf")
            );
        }

        session.plan.sets_mut()[0].roms[1].source = Some(ProviderLocator::InternetArchive {
            item_id: "sample".into(),
            file_path: "candidate.zip".into(),
            file_size: Some(100),
            file_md5: Some("0123456789abcdef0123456789abcdef".into()),
        });
        let selected = session.review_rows().nth(1).unwrap();
        assert!(selected.provider.is_some());
        assert_eq!(selected.crc32, Some("ed82cd11"));
        assert_eq!(selected.md5, Some("e2fc714c4727ee9395f324cd2e7f331f"));
        assert_eq!(selected.size, Some(4));
        assert_eq!(selected.transfer_size, Some(100));
        assert_eq!(
            selected.transfer_md5,
            Some("0123456789abcdef0123456789abcdef")
        );
        Ok(())
    }

    fn download_ready_dat(directory: &Path) -> io::Result<Session> {
        let dat = directory.join("catalog.dat");
        std::fs::write(
            &dat,
            r#"<datafile><game name="Sample"><rom name="sample.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/></game></datafile>"#,
        )?;
        let mut plan = Plan::open_dat(&dat)?;
        plan.sets_mut()[0].roms[0].source = Some(ProviderLocator::InternetArchive {
            item_id: "sample".into(),
            file_path: "sample.bin".into(),
            file_size: Some(3),
            file_md5: Some("900150983cd24fb0d6963f7d28e17f72".into()),
        });
        Ok(Session::new(plan, None))
    }

    #[test]
    fn direct_workspace_approval_reopens_and_exports_dat_and_archive_runs() -> io::Result<()> {
        use crate::internet_archive::ListedFile;

        let directory = tempfile::tempdir()?;
        let preferences =
            SourcePreferences::with_enabled_sources(&[SourceId::InternetArchiveItems]);
        let archive = Session::open_archive_url_with(
            "https://archive.org/download/sample/sample.bin",
            &preferences,
            &mut io::sink(),
            |item| {
                Ok(ItemListing {
                    item_id: item.into(),
                    files: vec![ListedFile {
                        path: "sample.bin".into(),
                        size: Some(3),
                        md5: Some("900150983cd24fb0d6963f7d28e17f72".into()),
                        sha1: None,
                        crc32: None,
                    }],
                })
            },
        )?;
        for (name, mut session, already_created) in [
            ("dat", download_ready_dat(directory.path())?, true),
            ("archive", archive, false),
        ] {
            assert!(session.can_start_download());
            assert!(!session.can_download());
            let workspace = directory.path().join(name);
            if already_created {
                std::fs::create_dir(&workspace)?;
            }
            let plan = session
                .approve_workspace(&workspace, &preferences)?
                .unwrap();
            assert_eq!(plan, workspace.join("reviewed-plan.json"));
            // Stop the real runner before its first network request.
            let result = session.download(
                &workspace,
                &preferences,
                &AtomicBool::new(true),
                &mut io::sink(),
            );
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
            assert_eq!(
                std::fs::read_to_string(workspace.join("reviewed-plan.sha256"))?,
                session.saved_plan_sha256().unwrap()
            );
            let (reopened, reopened_path) = Session::open_workspace(&workspace)?;
            assert_eq!(reopened_path, plan);
            assert_eq!(reopened.saved_plan_sha256(), session.saved_plan_sha256());
            assert_eq!(
                reopened.workspace_status(&workspace)?.rows[0].outcome,
                RowOutcome::Pending
            );
            // Simulate an already-verified output and exercise actual resume
            // without contacting the provider.
            let output_folder = workspace.join(if reopened.is_archive_download() {
                "files"
            } else {
                "verified/000001-Sample"
            });
            std::fs::create_dir_all(&output_folder)?;
            std::fs::write(output_folder.join("sample.bin"), b"abc")?;
            reopened.download(
                &workspace,
                &preferences,
                &AtomicBool::new(false),
                &mut io::sink(),
            )?;
            assert_eq!(
                reopened.workspace_status(&workspace)?.rows[0].outcome,
                RowOutcome::AlreadyVerified
            );
            if !reopened.is_archive_download() {
                assert_eq!(reopened.verified_handoff(&workspace)?.verified_rows, 1);
            }
            let portable = directory.path().join(format!("{name}-portable.json"));
            reopened.export_plan(&portable)?;
            assert_eq!(
                Session::open_plan(&portable)?.saved_plan_sha256(),
                reopened.saved_plan_sha256()
            );
            // A workspace with acquired transfer state must still carry its
            // independent approval marker when reopened.
            std::fs::remove_file(workspace.join("reviewed-plan.sha256"))?;
            assert!(Session::open_workspace(&workspace).is_err());
        }
        Ok(())
    }

    #[test]
    fn separate_reviewed_runs_can_share_an_existing_download_folder() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let destination = root.path().join("arbitrary user destination");
        std::fs::create_dir(&destination)?;
        let sentinel = destination.join("unrelated.notes");
        std::fs::write(&sentinel, b"user-owned sentinel")?;
        let preferences =
            SourcePreferences::with_enabled_sources(&[SourceId::InternetArchiveItems]);
        let mut first = download_ready_dat(root.path())?;
        let mut second = download_ready_dat(root.path())?;
        second.plan.sets_mut()[0].roms[0].name = "separate-output.bin".into();
        let (first_workspace, first_plan) =
            first.approve_download_destination(&destination, &preferences)?;
        let first_plan = first_plan.expect("first run records its own reviewed plan");
        let retained = std::fs::read(&first_plan)?;
        let (second_workspace, second_plan) =
            second.approve_download_destination(&destination, &preferences)?;
        assert_ne!(first_workspace, second_workspace);
        assert_ne!(Some(&first_plan), second_plan.as_ref());
        assert_eq!(std::fs::read(&first_plan)?, retained);
        assert_eq!(std::fs::read(&sentinel)?, b"user-owned sentinel");
        Ok(())
    }

    #[test]
    fn shared_matching_output_is_verified_into_independent_recovery_and_handoff() -> io::Result<()>
    {
        let root = tempfile::tempdir()?;
        let destination = root.path().join("existing collection");
        std::fs::create_dir(&destination)?;
        std::fs::write(destination.join("sample.bin"), b"abc")?;
        std::fs::write(
            destination.join("reviewed-plan.json"),
            b"unrelated ordinary file",
        )?;
        let preferences =
            SourcePreferences::with_enabled_sources(&[SourceId::InternetArchiveItems]);
        let mut first = download_ready_dat(root.path())?;
        let mut second = download_ready_dat(root.path())?;
        second.plan.sets_mut()[0].name = "Another reviewed set".into();
        let (first_workspace, first_plan) =
            first.approve_download_destination(&destination, &preferences)?;
        let (second_workspace, second_plan) =
            second.approve_download_destination(&destination, &preferences)?;
        let first_plan = first_plan.unwrap();
        let retained = std::fs::read(&first_plan)?;
        let download_desktop = |session: &Session, stopped: bool| {
            session.download_observed(
                &destination,
                &preferences,
                DownloadSelection::All,
                &AtomicBool::new(stopped),
                DownloadReporter {
                    storage_readers: None,
                    output: &mut io::sink(),
                    on_torrent_completed: None,
                    on_progress: None,
                },
            )
        };
        let stopped = download_desktop(&first, true);
        assert_eq!(stopped.unwrap_err().kind(), io::ErrorKind::Interrupted);
        // Another run's native lock does not reserve the entire output folder.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(first_workspace.join("run.lock"))?;
        held.try_lock().map_err(io::Error::other)?;
        // The CLI's saved-run adapter must also resolve the visible folder for
        // a single-plan run, rather than treating it as a private workspace.
        SavedRun::open_for_workspace(second_plan.as_ref().unwrap(), &destination)?.download(
            &destination,
            &preferences,
            &AtomicBool::new(false),
            &mut io::sink(),
        )?;
        assert_eq!(
            second.workspace_status(&destination)?.rows[0].outcome,
            RowOutcome::AlreadyVerified
        );
        assert_eq!(second.verified_handoff(&destination)?.verified_rows, 1);
        assert_eq!(std::fs::read(&first_plan)?, retained);
        drop(held);
        download_desktop(&first, false)?;
        assert_eq!(
            first.workspace_status(&destination)?.rows[0].outcome,
            RowOutcome::AlreadyVerified
        );
        assert_eq!(first.verified_handoff(&destination)?.verified_rows, 1);
        assert_ne!(first_workspace, second_workspace);
        let runs = list_download_runs(&destination)?;
        assert_eq!(runs.len(), 2);
        assert!(Session::open_workspace(&destination).is_err());
        for saved in &runs {
            let (reopened, plan) = Session::open_workspace_run(&destination, &saved.run_id)?;
            assert_eq!(
                reopened.saved_plan_sha256(),
                Some(saved.plan_sha256.as_str())
            );
            assert_eq!(plan, saved.plan_path);
            assert_eq!(
                reopened.download_workspace_path_for_run(&destination)?,
                saved.workspace
            );
        }
        let compact = root.path().join("compact-portable-plan.json");
        std::fs::write(&compact, serde_json::to_vec(&first.plan)?)?;
        let mut reconciled = SavedRun::open_for_workspace(&compact, &destination)?;
        assert_eq!(
            reconciled.reviewed_fingerprint()?,
            first.saved_plan_sha256().unwrap()
        );
        assert_eq!(
            reconciled.workspace_status(&destination)?.rows[0].outcome,
            RowOutcome::AlreadyVerified
        );
        assert_eq!(
            reconciled
                .approve_batch_workspace_with_stop(
                    &destination,
                    &preferences,
                    &AtomicBool::new(true)
                )
                .unwrap_err()
                .kind(),
            io::ErrorKind::Interrupted
        );
        assert_eq!(std::fs::read(&first_plan)?, retained);
        assert_eq!(std::fs::read(destination.join("sample.bin"))?, b"abc");
        assert_eq!(
            std::fs::read(destination.join("reviewed-plan.json"))?,
            b"unrelated ordinary file"
        );
        Ok(())
    }

    #[test]
    fn desktop_destination_keeps_recovery_private_and_republishes_verified_files() -> io::Result<()>
    {
        let directory = tempfile::tempdir()?;
        let destination = directory.path().join("download");
        let mut session = download_ready_dat(directory.path())?;
        let preferences =
            SourcePreferences::with_enabled_sources(&[SourceId::InternetArchiveItems]);
        let (state, plan) = session.approve_download_destination(&destination, &preferences)?;
        let run = |session: &Session, stop: bool| {
            session.download_observed(
                &destination,
                &preferences,
                DownloadSelection::All,
                &AtomicBool::new(stop),
                DownloadReporter {
                    storage_readers: None,
                    output: &mut io::sink(),
                    on_torrent_completed: None,
                    on_progress: None,
                },
            )
        };
        assert_eq!(
            run(&session, true).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        let verified = state.join("verified/000001-Sample");
        std::fs::create_dir_all(&verified)?;
        std::fs::write(verified.join("sample.bin"), b"abc")?;
        let (reopened, saved_plan) = Session::open_workspace(&destination)?;
        assert_eq!(Some(saved_plan), plan);
        run(&reopened, false)?;
        run(&reopened, false)?;
        assert_eq!(std::fs::read(destination.join("sample.bin"))?, b"abc");
        assert_eq!(std::fs::read_dir(&destination)?.count(), 2);
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN;
            assert_ne!(
                std::fs::metadata(&state)?.file_attributes() & FILE_ATTRIBUTE_HIDDEN,
                0
            );
        }
        assert_eq!(
            reopened.workspace_status(&destination)?.rows[0].outcome,
            RowOutcome::AlreadyVerified
        );
        assert_eq!(reopened.verified_handoff(&destination)?.verified_rows, 1);
        Ok(())
    }

    #[test]
    fn workspace_approval_can_retry_after_a_folder_error() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let mut session = download_ready_dat(directory.path())?;
        let preferences =
            SourcePreferences::with_enabled_sources(&[SourceId::InternetArchiveItems]);
        let occupied = directory.path().join("occupied");
        std::fs::create_dir(&occupied)?;
        let existing_file = occupied.join("notes.txt");
        std::fs::write(&existing_file, b"keep this")?;
        let missing_parent = directory.path().join("missing parent");
        for (folder, reason) in [
            (occupied.clone(), "This folder contains files"),
            (
                missing_parent.join("workspace"),
                "Its parent folder must exist",
            ),
        ] {
            let error = session
                .approve_workspace(&folder, &preferences)
                .expect_err("the workspace path should be rejected");
            assert!(error.to_string().contains(reason), "{error}");
            assert!(session.can_start_download());
            assert_eq!(session.saved_plan_sha256(), None);
        }
        assert_eq!(std::fs::read_dir(occupied)?.count(), 1);
        assert_eq!(std::fs::read(existing_file)?, b"keep this");
        assert!(!missing_parent.exists());

        let fresh = directory.path().join("new workspace");
        let approved = session
            .approve_workspace(&fresh, &preferences)?
            .expect("a fresh workspace has a plan snapshot");
        assert_eq!(approved.parent(), Some(fresh.as_path()));
        assert!(approved.is_file());
        let (reopened, reopened_path) = Session::open_workspace(&fresh)?;
        assert_eq!(reopened_path, approved);
        assert_eq!(reopened.saved_plan_sha256(), session.saved_plan_sha256());
        Ok(())
    }

    #[test]
    fn approval_preserves_existing_legacy_and_unrelated_workspaces() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let mut session = download_ready_dat(directory.path())?;
        let preferences =
            SourcePreferences::with_enabled_sources(&[SourceId::InternetArchiveItems]);
        let unrelated = directory.path().join("unrelated");
        std::fs::create_dir(&unrelated)?;
        let note = unrelated.join("notes.txt");
        std::fs::write(&note, b"keep me")?;
        assert!(session.approve_workspace(&unrelated, &preferences).is_err());
        assert_eq!(std::fs::read(&note)?, b"keep me");
        assert_eq!(std::fs::read_dir(&unrelated)?.count(), 1);

        let legacy = directory.path().join("legacy");
        std::fs::create_dir(&legacy)?;
        session.save(&directory.path().join("original.json"))?;
        let fingerprint = session.saved_plan_sha256().unwrap().to_owned();
        std::fs::write(legacy.join("reviewed-plan.sha256"), &fingerprint)?;
        let unrelated_snapshot = legacy.join("reviewed-plan.json");
        std::fs::write(&unrelated_snapshot, b"not a plan")?;
        assert!(Session::open_workspace(&legacy).is_err());
        assert!(session.approve_workspace(&legacy, &preferences)?.is_none());
        assert!(session.approved_workspace_plan_path(&legacy)?.is_none());
        assert_eq!(session.saved_plan_sha256(), Some(fingerprint.as_str()));
        assert_eq!(std::fs::read(&unrelated_snapshot)?, b"not a plan");
        assert_eq!(std::fs::read_dir(&legacy)?.count(), 2);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn legacy_workspace_ignores_a_snapshot_symlink() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let mut session = download_ready_dat(directory.path())?;
        let original = directory.path().join("original.json");
        session.save(&original)?;
        let workspace = directory.path().join("legacy");
        std::fs::create_dir(&workspace)?;
        std::fs::write(
            workspace.join("reviewed-plan.sha256"),
            session.saved_plan_sha256().unwrap(),
        )?;
        std::os::unix::fs::symlink(&original, workspace.join("reviewed-plan.json"))?;
        assert!(Session::open_workspace(&workspace).is_err());
        assert!(
            session
                .approve_workspace(
                    &workspace,
                    &SourcePreferences::with_enabled_sources(&[SourceId::InternetArchiveItems])
                )?
                .is_none()
        );
        assert!(session.approved_workspace_plan_path(&workspace)?.is_none());
        assert_eq!(
            std::fs::read_link(workspace.join("reviewed-plan.json"))?,
            original
        );
        Ok(())
    }

    #[test]
    fn discovery_keeps_good_matches_and_distinguishes_unchecked_rows_from_no_match()
    -> io::Result<()> {
        use crate::internet_archive::ListedFile;

        let directory = tempfile::tempdir()?;
        let dat = directory.path().join("catalog.dat");
        std::fs::write(
            &dat,
            r#"<datafile><game name="Example">
            <rom name="matched.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/>
            <rom name="missing.bin" size="3" md5="0123456789abcdef0123456789abcdef"/>
            </game></datafile>"#,
        )?;
        let mut session = Session::open_dat(&dat)?;
        let preferences = SourcePreferences::from_internet_archive_items(
            true,
            vec!["slow-item".into(), "test-item".into()],
        )?;
        assert!(
            session
                .review_rows()
                .all(|row| { row.unresolved_discovery == Some(UnresolvedDiscovery::Unchecked) })
        );

        let listing = |item: &str| ItemListing {
            item_id: item.into(),
            files: vec![ListedFile {
                path: "matched.bin".into(),
                size: Some(3),
                md5: Some("900150983cd24fb0d6963f7d28e17f72".into()),
                sha1: None,
                crc32: None,
            }],
        };
        session.search_with(&preferences, &mut io::sink(), |item| {
            if item == "slow-item" {
                Err(io::ErrorKind::TimedOut.into())
            } else {
                Ok(listing(item))
            }
        })?;
        assert_eq!(
            session.discovery_diagnostics(),
            [DiscoveryDiagnostic {
                source: SourceId::InternetArchiveItems,
                problem: DiscoveryProblem::TimedOut,
            }]
        );
        let rows: Vec<_> = session.review_rows().collect();
        assert!(rows[0].provider.is_some());
        assert_eq!(rows[0].unresolved_discovery, None);
        assert_eq!(
            rows[1].unresolved_discovery,
            Some(UnresolvedDiscovery::Unchecked)
        );
        assert!(
            rows[1]
                .review_reason
                .unwrap()
                .contains("Retry unavailable scopes")
        );

        session.search_with(&preferences, &mut io::sink(), |item| Ok(listing(item)))?;
        assert!(session.discovery_diagnostics().is_empty());
        let rows: Vec<_> = session.review_rows().collect();
        assert!(rows[0].provider.is_some());
        assert_eq!(
            rows[1].unresolved_discovery,
            Some(UnresolvedDiscovery::NoMatch)
        );
        Ok(())
    }

    #[test]
    fn minerva_selection_requires_exact_catalog_path() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let dat = directory.path().join("catalog.dat");
        std::fs::write(
            &dat,
            r#"<datafile><game name="Sample"><rom name="sample.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/></game></datafile>"#,
        )?;
        let mut session = Session::open_dat(&dat)?;
        let plan_path = directory.path().join("original.json");
        session.save(&plan_path)?;
        let fingerprint = session.fingerprint.clone();
        let candidate = minerva::Candidate {
            id: 11,
            path: "./No-Intro/Example/Sample.zip".into(),
            info_hash: "0000000000000000000000000000000000000001".into(),
            file_index: Some(7),
            origin: minerva::CandidateOrigin::Targeted,
        };

        for wrong_path in [
            "No-Intro/Example/Wrong.zip",
            "No-Intro/Other/Sample.zip",
            "Example/Sample.zip",
        ] {
            let error = session
                .choose_minerva_with(0, &candidate, |_, index, _| {
                    Ok(TorrentFile {
                        info_hash: candidate.info_hash.clone(),
                        index: index.unwrap(),
                        path: wrong_path.into(),
                        size: 42,
                    })
                })
                .expect_err(wrong_path);
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert_eq!(session.fingerprint, fingerprint);
            assert!(session.plan.sets()[0].roms[0].source.is_none());
        }

        session.choose_minerva_with(0, &candidate, |magnet, index, path| {
            assert_eq!(
                magnet,
                format!("magnet:?xt=urn:btih:{}", candidate.info_hash)
            );
            assert_eq!(index, Some(7));
            assert_eq!(path, "No-Intro/Example/Sample.zip");
            Ok(TorrentFile {
                info_hash: candidate.info_hash.clone(),
                index: index.unwrap(),
                path: "No-Intro/Example/Sample.zip".into(),
                size: 42,
            })
        })?;
        assert!(session.fingerprint.is_none());
        let preview = session.proposed_torrent_sharing(None);
        assert_eq!(Some(preview[0].members[0].index), candidate.file_index);
        assert!(session.torrent_sharing_review(None).is_empty());
        let preferences = SourcePreferences::with_enabled_sources(&[SourceId::BitTorrentMagnet]);
        let workspace = directory.path().join("torrent-workspace");
        let workspace_plan = session
            .approve_workspace(&workspace, &preferences)?
            .unwrap();
        assert_eq!(
            session.approved_workspace_plan_path(&workspace)?,
            Some(workspace_plan.clone())
        );
        let restored = Session::open_plan(&workspace_plan)?;
        assert_eq!(restored.torrent_sharing_review(None)[0].members[0].index, 7);
        let reviewed_path = directory.path().join("reviewed.json");
        session.save(&reviewed_path)?;
        let reviewed = Session::open_plan(&reviewed_path)?;
        let Some(ProviderLocator::BitTorrent(selected)) = &reviewed.plan.sets()[0].roms[0].source
        else {
            panic!("the reviewed plan must retain the selected torrent file");
        };
        assert_eq!(selected.index, 7);
        assert_eq!(selected.path, "No-Intro/Example/Sample.zip");
        assert_eq!(selected.size, 42);
        assert_eq!(selected.info_hash, candidate.info_hash);
        Ok(())
    }

    #[test]
    fn archive_url_review_defaults_to_explicit_selection_and_matches_exact_nested_files()
    -> io::Result<()> {
        use crate::internet_archive::ListedFile;
        let listed = |item: &str| {
            assert_eq!(item, "sample");
            Ok(ItemListing {
                item_id: item.into(),
                files: vec![ListedFile {
                    path: "nested/Exact Name.txt".into(),
                    size: Some(3),
                    md5: Some("900150983cd24fb0d6963f7d28e17f72".into()),
                    sha1: None,
                    crc32: None,
                }],
            })
        };
        let preferences =
            SourcePreferences::with_enabled_sources(&[SourceId::InternetArchiveItems]);
        let item = Session::open_archive_url_with(
            "https://archive.org/details/sample",
            &preferences,
            &mut io::sink(),
            listed,
        )?;
        assert!(item.is_archive_download());
        assert_eq!(item.estimate().skipped, 1);
        assert_eq!(item.estimate().selected, 0);
        assert!(!item.can_start_download());
        let file = Session::open_archive_url_with(
            "https://archive.org/download/sample/nested/Exact%20Name.txt",
            &preferences,
            &mut io::sink(),
            listed,
        )?;
        let row = file.review_rows().next().unwrap();
        assert_eq!(row.file_path, Some("nested/Exact Name.txt"));
        assert_eq!(row.transfer_md5, Some("900150983cd24fb0d6963f7d28e17f72"));
        assert_eq!(row.md5, None);
        assert_eq!(file.estimate().selected, 1);
        assert!(file.can_start_download());
        assert!(!file.can_download());

        let missing = Session::open_archive_url_with(
            "https://archive.org/download/sample/nested/exact%20Name.txt",
            &preferences,
            &mut io::sink(),
            listed,
        );
        assert_eq!(missing.err().unwrap().kind(), io::ErrorKind::NotFound);
        Ok(())
    }

    #[test]
    fn disabled_saved_source_is_reviewable_and_blocks_transfer_before_effects() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let dat = directory.path().join("catalog.dat");
        std::fs::write(
            &dat,
            r#"<datafile><game name="Sample"><rom name="sample.bin"/></game></datafile>"#,
        )?;
        let mut plan = Plan::open_dat(&dat)?;
        plan.sets_mut()[0].roms[0].source = Some(ProviderLocator::InternetArchive {
            item_id: "public-item".into(),
            file_path: "Exact Folder/Sample.bin".into(),
            file_size: Some(4),
            file_md5: Some("0123456789abcdef0123456789abcdef".into()),
        });
        let path = directory.path().join("reviewed.json");
        plan.save(&path)?;
        let mut session = Session::open_plan(&path)?;
        let fingerprint = session.fingerprint.clone();
        let mut preferences =
            SourcePreferences::with_enabled_sources(&[SourceId::InternetArchiveItems]);
        assert!(preferences.set_enabled(SourceId::InternetArchiveItems, false));
        assert_eq!(
            session.saved_source_review(&preferences),
            Some(SourceReview::Disabled)
        );
        // The disabled provider should receive no request from a saved-source check.
        session.check_saved_sources(&preferences, &mut Vec::new())?;
        let row = session
            .review_rows_with_preferences(Some(&preferences))
            .next()
            .unwrap();
        assert_eq!(row.file_path, Some("Exact Folder/Sample.bin"));
        assert_eq!(row.source_review, Some(SourceReview::Disabled));
        assert_eq!(session.fingerprint, fingerprint);
        let workspace = directory.path().join("workspace");
        let error = session
            .download(
                &workspace,
                &preferences,
                &AtomicBool::new(false),
                &mut Vec::new(),
            )
            .unwrap_err();
        assert_eq!(error.to_string(), SourceReview::Disabled.reason());
        assert!(!workspace.exists());
        Ok(())
    }

    #[test]
    fn search_refreshes_inspected_saved_rows_and_keeps_other_checks_and_continuation()
    -> io::Result<()> {
        use crate::internet_archive::ListedFile;

        let directory = tempfile::tempdir()?;
        let dat = directory.path().join("catalog.dat");
        let rows = (0..17)
            .map(|index| format!(r#"<rom name="sample-{index}.bin"/>"#))
            .collect::<String>();
        std::fs::write(
            &dat,
            format!(r#"<datafile><game name="Sample">{rows}</game></datafile>"#),
        )?;
        let mut plan = Plan::open_dat(&dat)?;
        for (index, rom) in plan.sets_mut()[0].roms.iter_mut().enumerate() {
            rom.source = Some(ProviderLocator::InternetArchive {
                item_id: format!("item-{index}"),
                file_path: "Exact Folder/Sample.bin".into(),
                file_size: Some(4),
                file_md5: Some("0123456789abcdef0123456789abcdef".into()),
            });
        }
        let path = directory.path().join("reviewed.json");
        plan.save(&path)?;
        let mut session = Session::open_plan(&path)?;
        let mut preferences =
            SourcePreferences::with_enabled_sources(&[SourceId::InternetArchiveItems]);
        session.checked_sources = session.checked_sources.check_with(
            &session.plan,
            &session.saved_sources,
            &preferences,
            &mut Vec::new(),
            |item| {
                if item == "item-0" {
                    Err(io::ErrorKind::PermissionDenied.into())
                } else {
                    Err(io::ErrorKind::NotFound.into())
                }
            },
        )?;
        assert!(session.has_more_saved_sources_to_check());
        assert_eq!(
            session.review_rows().nth(1).unwrap().source_review,
            Some(SourceReview::Unavailable)
        );
        assert_eq!(
            session.review_rows().nth(16).unwrap().source_review,
            Some(SourceReview::CheckPending)
        );

        preferences.add_internet_archive_item("item-1")?;
        session.search_with(&preferences, &mut Vec::new(), |item| {
            assert_eq!(item, "item-1");
            Ok(ItemListing {
                item_id: item.into(),
                files: vec![ListedFile {
                    path: "Exact Folder/Sample.bin".into(),
                    size: Some(4),
                    md5: Some("0123456789abcdef0123456789abcdef".into()),
                    sha1: None,
                    crc32: None,
                }],
            })
        })?;
        assert!(session.has_more_saved_sources_to_check());
        assert_eq!(
            session.review_rows().next().unwrap().source_review,
            Some(SourceReview::NeedsAccess)
        );
        assert_eq!(session.review_rows().nth(1).unwrap().source_review, None);
        assert_eq!(
            session.review_rows().nth(16).unwrap().source_review,
            Some(SourceReview::CheckPending)
        );

        session.checked_sources = session.checked_sources.check_with(
            &session.plan,
            &session.saved_sources,
            &preferences,
            &mut Vec::new(),
            |item| {
                assert_eq!(item, "item-16");
                Err(io::ErrorKind::NotFound.into())
            },
        )?;
        assert!(!session.has_more_saved_sources_to_check());
        assert_eq!(
            session.review_rows().next().unwrap().source_review,
            Some(SourceReview::NeedsAccess)
        );
        assert_eq!(
            session.review_rows().nth(16).unwrap().source_review,
            Some(SourceReview::Unavailable)
        );
        assert_eq!(session.plan, Plan::open(&path)?);
        Ok(())
    }
}
