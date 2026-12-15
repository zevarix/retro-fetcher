use std::collections::HashSet;
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::discovery::{CatalogMatches, ListedCandidate, ListedManifestAsset, ListedScope, Match};
use crate::discovery_diagnostics::{DiscoveryDiagnostic, DiscoveryProblem, DiscoverySourcePhase};
use crate::edgeemu::{self, EdgeEmuCandidate};
use crate::github_releases::{GithubReleaseListing, GithubReleaseScope, GithubReleases};
use crate::internet_archive::{InternetArchive, ItemListing};
use crate::minerva::{self, BatchSearch};
use crate::plan::{Plan, ProviderLocator, Rom};
use crate::sources::{DiscoveryRoute, SourceId, SourcePreferences, SourceReview};
use crate::{path_error, safe_diagnostic};

pub(crate) const MAX_LISTED_FILES: usize = 100_000;
pub(crate) const MAX_CANDIDATE_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const AMBIGUOUS_REVIEW: &str = "Multiple equally ranked candidates. Compare the candidates or choose a different source scope.";
const MINERVA_INCOMPLETE_REVIEW: &str = "The MiNERVA listing is incomplete or has conflicting results. Review the candidates individually.";
const PROGRESS_INTERVAL: Duration = Duration::from_millis(120);

/// Provider state lives only for the current Find operation. Keep backoff and
/// lookup results across DAT boundaries, never across unrelated user actions.
#[derive(Default)]
pub struct DiscoveryCache {
    // A single bounded snapshot, including failed scopes. Reuse requires
    // identical source order, toggles and scope identities.
    configured: Option<(SourcePreferences, LoadedListings)>,
    pub(crate) minerva: minerva::CatalogCache,
    edge_emu: Option<edgeemu::BatchSearch>,
    edge_emu_rate_limited: bool,
}

impl DiscoveryCache {
    /// Move the last catalog's request counts and timings into the operation
    /// summary before per-file diagnostics displace them from the activity log.
    pub fn take_observations(&mut self) -> Vec<String> {
        std::mem::take(&mut self.minerva.observations)
    }
}

pub(crate) enum DiscoveryMode<'a> {
    Listings(&'a mut DiscoveryCache),
    PeerChecks(&'a mut DiscoveryCache),
}

/// Cumulative outcomes for one catalog's current discovery pass.
///
/// `completed` counts rows with a recorded outcome, including unchecked rows.
/// `candidates` counts rows with a candidate or retained selection, including
/// candidates still needing review. `unchecked` counts processed unresolved rows
/// whose source checks were incomplete; unvisited rows are `total - completed`.
/// A candidate does not prove that every source was checked or that bytes verify.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DiscoveryRowCounts {
    pub completed: usize,
    pub total: usize,
    pub candidates: usize,
    pub unchecked: usize,
}

/// Live discovery work, separate from successful completion or verified downloads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiscoveryProgress {
    LoadingSources,
    MatchingRows {
        rows: DiscoveryRowCounts,
    },
    WaitingForSource {
        source: SourceId,
        phase: DiscoverySourcePhase,
        rows: DiscoveryRowCounts,
    },
    CheckingTorrentMetadata,
}

impl DiscoveryProgress {
    /// Retain the last completed row counts while a source request is in flight.
    pub fn rows(self) -> Option<DiscoveryRowCounts> {
        match self {
            Self::MatchingRows { rows } | Self::WaitingForSource { rows, .. } => Some(rows),
            Self::LoadingSources | Self::CheckingTorrentMetadata => None,
        }
    }
}

/// Optional observation and cooperative cancellation of a discovery pass.
pub struct DiscoveryControl<'a> {
    pub stopped: &'a AtomicBool,
    pub on_progress: &'a mut dyn FnMut(DiscoveryProgress),
}

impl DiscoveryControl<'_> {
    pub fn check_stopped(&self) -> io::Result<()> {
        check_stopped(Some(self.stopped))
    }
}

fn check_stopped(stopped: Option<&AtomicBool>) -> io::Result<()> {
    if stopped.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Discovery stopped",
        ))
    } else {
        Ok(())
    }
}

fn report_source_wait(
    control: &mut Option<DiscoveryControl<'_>>,
    source: SourceId,
    phase: DiscoverySourcePhase,
    rows: DiscoveryRowCounts,
) -> io::Result<()> {
    if let Some(control) = control {
        control.check_stopped()?;
        (control.on_progress)(DiscoveryProgress::WaitingForSource {
            source,
            phase,
            rows,
        });
        // A stop requested by the observer must prevent a new request as well.
        control.check_stopped()?;
    }
    Ok(())
}

/// Listing evidence retained for an unresolved match in desktop review.
#[derive(Clone)]
pub struct ItemAmbiguity {
    pub provider: &'static str,
    pub item_id: String,
    pub total: usize,
    pub examples: Vec<String>,
}

#[derive(Clone)]
pub(crate) enum SearchNote {
    Candidate(&'static str),
    Review(&'static str),
    Unchecked(&'static str),
    Deferred(&'static str),
    NoMatch(&'static str),
    SavedSourceCheck(Result<(), SourceReview>),
    Ambiguous(Box<ItemAmbiguity>),
    Minerva(Box<MinervaListing>),
    EdgeEmu(Vec<EdgeEmuCandidate>),
}

#[derive(Clone)]
pub(crate) struct MinervaListing {
    pub(crate) source: SourceId,
    pub(crate) scope: String,
    pub(crate) candidates: Vec<minerva::Candidate>,
    pub(crate) truncated: bool,
    pub(crate) deferred: bool,
    pub(crate) review_reason: Option<&'static str>,
}

pub(crate) fn run(
    plan: Plan,
    preferences_path: &Path,
    save_to: Option<&Path>,
    output: &mut impl Write,
) -> io::Result<()> {
    let preferences = SourcePreferences::open(preferences_path)
        .map_err(|error| path_error("read source preferences", preferences_path, error))?;
    run_prepared(plan, &preferences, save_to, output)
}

pub(crate) fn run_items(
    plan: Plan,
    preferences: &SourcePreferences,
    items: Vec<String>,
    save_to: Option<&Path>,
    output: &mut impl Write,
) -> io::Result<()> {
    if !preferences.internet_archive_enabled() {
        return Err(io::Error::other(SourceReview::Disabled.reason()));
    }
    let scoped = preferences.for_internet_archive_search(items)?;
    run_prepared(plan, &scoped, save_to, output)
}

fn run_prepared(
    mut plan: Plan,
    preferences: &SourcePreferences,
    save_to: Option<&Path>,
    output: &mut impl Write,
) -> io::Result<()> {
    let review = search_preferences(
        &mut plan,
        preferences,
        save_to.is_some(),
        &mut |_| {},
        output,
    );
    review.map_err(|error| {
        if save_to.is_some() && error.kind() == io::ErrorKind::BrokenPipe {
            io::Error::other("Output closed before the candidate plan could be saved")
        } else {
            error
        }
    })?;
    if let Some(path) = save_to {
        plan.save(path)
            .map_err(|error| path_error("save plan", path, error))?;
        writeln!(output, "Saved candidate plan to {path:?}")?;
    }
    Ok(())
}

pub(crate) fn search_preferences(
    plan: &mut Plan,
    preferences: &SourcePreferences,
    save_candidates: bool,
    record: &mut impl FnMut(SearchNote),
    output: &mut impl Write,
) -> io::Result<()> {
    let archive = InternetArchive::new();
    let github = GithubReleases::new();
    search_with_providers(
        plan,
        preferences,
        save_candidates,
        record,
        output,
        &mut Vec::new(),
        DiscoveryProviders {
            list_item: |id: &str| archive.list_item(id),
            list_release: |scope: &GithubReleaseScope| github.list_release(scope),
        },
    )
}

#[cfg(test)]
pub(crate) fn search_with_listings(
    plan: &mut Plan,
    preferences: &SourcePreferences,
    save_candidates: bool,
    record: &mut impl FnMut(SearchNote),
    output: &mut impl Write,
    list_item: impl FnMut(&str) -> io::Result<ItemListing>,
) -> io::Result<()> {
    search_with_providers(
        plan,
        preferences,
        save_candidates,
        record,
        output,
        &mut Vec::new(),
        DiscoveryProviders {
            list_item,
            list_release: unexpected_release,
        },
    )
}

pub(crate) struct DiscoveryProviders<Item, Release> {
    pub(crate) list_item: Item,
    pub(crate) list_release: Release,
}

#[cfg(test)]
pub(crate) fn unexpected_release(_: &GithubReleaseScope) -> io::Result<GithubReleaseListing> {
    panic!("Unexpected GitHub Releases request in Internet Archive test")
}

pub(crate) fn search_with_providers(
    plan: &mut Plan,
    preferences: &SourcePreferences,
    save_candidates: bool,
    record: &mut impl FnMut(SearchNote),
    output: &mut impl Write,
    diagnostics: &mut Vec<DiscoveryDiagnostic>,
    providers: DiscoveryProviders<
        impl FnMut(&str) -> io::Result<ItemListing>,
        impl FnMut(&GithubReleaseScope) -> io::Result<GithubReleaseListing>,
    >,
) -> io::Result<()> {
    search_with_providers_observed(
        plan,
        preferences,
        save_candidates,
        DiscoveryReporting {
            cache: None,
            record: &mut |_, note| record(note),
            output,
            diagnostics,
            control: None,
            selection: None,
        },
        providers,
    )
}

/// A bounded continuation searches only these stable catalog row identities.
pub(crate) struct DiscoverySelection<'a> {
    pub(crate) rows: &'a [bool],
    pub(crate) retained_candidate_bytes: usize,
}

pub(crate) struct DiscoveryReporting<'a, 'control, Record, Output> {
    pub(crate) cache: Option<DiscoveryMode<'a>>,
    pub(crate) record: &'a mut Record,
    pub(crate) output: &'a mut Output,
    pub(crate) diagnostics: &'a mut Vec<DiscoveryDiagnostic>,
    pub(crate) control: Option<DiscoveryControl<'control>>,
    pub(crate) selection: Option<DiscoverySelection<'a>>,
}

pub(crate) fn search_with_providers_observed(
    plan: &mut Plan,
    preferences: &SourcePreferences,
    save_candidates: bool,
    reporting: DiscoveryReporting<'_, '_, impl FnMut(usize, SearchNote), impl Write>,
    providers: DiscoveryProviders<
        impl FnMut(&str) -> io::Result<ItemListing>,
        impl FnMut(&GithubReleaseScope) -> io::Result<GithubReleaseListing>,
    >,
) -> io::Result<()> {
    let DiscoveryReporting {
        cache,
        record,
        output,
        diagnostics,
        mut control,
        selection,
    } = reporting;
    let total: usize = plan.sets().iter().map(|set| set.roms.len()).sum();
    if selection
        .as_ref()
        .is_some_and(|selection| selection.rows.len() != total)
    {
        return Err(invalid_data(
            "Discovery continuation does not match the catalog rows",
        ));
    }
    let mut candidate_bytes_left = MAX_CANDIDATE_BYTES;
    if let Some(selection) = &selection {
        charge_candidate_budget(
            &mut candidate_bytes_left,
            selection.retained_candidate_bytes,
        )?;
    }
    if let Some(control) = &mut control {
        (control.on_progress)(DiscoveryProgress::LoadingSources);
    }
    let rows = DiscoveryRowCounts {
        total: selection.as_ref().map_or(total, |selection| {
            selection.rows.iter().filter(|&&selected| selected).count()
        }),
        ..DiscoveryRowCounts::default()
    };
    let mut catalog = BatchSearch::for_catalog(&plan.catalog().header);
    let running = AtomicBool::new(false);
    let stopped = control.as_ref().map_or(&running, |control| control.stopped);
    let mut local = DiscoveryCache::default();
    let cache = match cache {
        Some(DiscoveryMode::PeerChecks(cache)) => {
            catalog.check_torrents = true;
            cache
        }
        Some(DiscoveryMode::Listings(cache)) => cache,
        None => &mut local,
    };
    let start = Instant::now();
    cache.minerva.observations.clear();
    check_stopped(control.as_ref().map(|control| control.stopped))?;
    let (loaded, reused) = match &cache.configured {
        Some((saved, listings)) if saved == preferences => (listings, true),
        _ => {
            let snapshot = load_listings_until(preferences, providers, output, &mut control, rows)?;
            (
                &cache.configured.insert((preferences.clone(), snapshot)).1,
                false,
            )
        }
    };
    if !loaded.listings.is_empty() || !loaded.unavailable.is_empty() {
        cache.minerva.observations.push(format!(
            "Configured listings {}: {} available, {} unavailable.",
            if reused { "reused" } else { "read" },
            loaded.listings.len(),
            loaded.unavailable.len(),
        ));
    }
    for (scope, error) in &loaded.unavailable {
        record_diagnostic(
            diagnostics,
            scope.source(),
            DiscoveryProblem::from_error(error),
        );
    }
    let mut directories = 0usize;
    let mut lookups = 0usize;
    let mut resolutions = 0usize;
    let mut edge_lookups = 0usize;
    let mut pass = CatalogPass::new(
        |rom, set, scope, before_request| {
            let mut report = |phase| {
                before_request(phase)?;
                match phase {
                    DiscoverySourcePhase::Listing => directories += 1,
                    DiscoverySourcePhase::Lookup => lookups += 1,
                    DiscoverySourcePhase::TorrentMetadata => resolutions += 1,
                }
                Ok(())
            };
            catalog.search_catalog(&mut cache.minerva, stopped, rom, set, scope, &mut report)
        },
        |set, rom, before_request| {
            let edge_emu = cache.edge_emu.get_or_insert_with(edgeemu::BatchSearch::new);
            edge_emu.search(set, rom, &mut |phase| {
                before_request(phase)?;
                edge_lookups += 1;
                Ok(())
            })
        },
    );
    pass.edge_emu_rate_limited = cache.edge_emu_rate_limited;
    pass.control = control;
    pass.rows = rows;
    pass.selected_rows = selection.map(|selection| selection.rows.to_vec());
    pass.candidate_bytes_left = candidate_bytes_left;
    let result = review_loaded(
        plan,
        preferences,
        loaded,
        save_candidates,
        record,
        output,
        &mut pass,
    );
    cache.edge_emu_rate_limited = pass.edge_emu_rate_limited;
    let counts = pass.rows;
    diagnostics.extend(pass.diagnostics);
    if directories + lookups + resolutions + edge_lookups != 0
        || !cache.minerva.observations.is_empty()
    {
        cache.minerva.observations.push(format!(
            "MiNERVA: {directories} directory requests, {lookups} title lookups, {resolutions} peer metadata resolutions. EdgeEmu: {edge_lookups} title lookups."
        ));
        cache.minerva.observations.push(format!(
            "Matching: {} ms, {} rows processed, {} with candidates or retained sources, {} unchecked.",
            start.elapsed().as_millis(),
            counts.completed,
            counts.candidates,
            counts.unchecked
        ));
        for observation in &cache.minerva.observations {
            writeln!(output, "{observation}")?;
        }
    }
    result
}

fn review_loaded(
    plan: &mut Plan,
    preferences: &SourcePreferences,
    loaded: &LoadedListings,
    save_candidates: bool,
    record: &mut impl FnMut(usize, SearchNote),
    output: &mut impl Write,
    catalogs: &mut CatalogPass<
        '_,
        impl FnMut(
            &str,
            &str,
            &str,
            &mut dyn FnMut(DiscoverySourcePhase) -> io::Result<()>,
        ) -> io::Result<Option<minerva::SearchResults>>,
        impl FnMut(
            &str,
            &str,
            &mut dyn FnMut(DiscoverySourcePhase) -> io::Result<()>,
        ) -> io::Result<Option<Vec<EdgeEmuCandidate>>>,
    >,
) -> io::Result<()> {
    let reviewed = review_candidates(
        plan,
        preferences,
        loaded,
        save_candidates,
        record,
        output,
        catalogs,
    );
    catalogs.report_rows();
    if save_candidates {
        plan.upgrade();
    }
    reviewed?;
    output.flush()?;
    if loaded.listings.is_empty()
        && !catalogs.reachable
        && (!loaded.unavailable.is_empty() || !catalogs.failed.is_empty())
    {
        return Err(invalid_data(
            "No selected source scope could be read. Retry or choose another source scope.",
        ));
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct LoadedListings {
    pub(crate) listings: Vec<ListedScope>,
    unavailable: Vec<(UnavailableScope, io::Error)>,
    order: Vec<MatchRoute>,
}

enum MatchRoute {
    Listing,
    Minerva(SourceId, String),
    EdgeEmu,
}

enum UnavailableScope {
    InternetArchive(String),
    GithubRelease(GithubReleaseScope),
    HttpsManifest(String),
}

impl UnavailableScope {
    fn source(&self) -> SourceId {
        match self {
            Self::InternetArchive(_) => SourceId::InternetArchiveItems,
            Self::GithubRelease(_) => SourceId::GithubReleases,
            Self::HttpsManifest(_) => SourceId::CustomHttps,
        }
    }
}

fn record_diagnostic(
    diagnostics: &mut Vec<DiscoveryDiagnostic>,
    source: SourceId,
    problem: DiscoveryProblem,
) {
    let diagnostic = DiscoveryDiagnostic { source, problem };
    if !diagnostics.contains(&diagnostic) {
        diagnostics.push(diagnostic);
    }
}

pub(crate) fn load_listings(
    preferences: &SourcePreferences,
    providers: DiscoveryProviders<
        impl FnMut(&str) -> io::Result<ItemListing>,
        impl FnMut(&GithubReleaseScope) -> io::Result<GithubReleaseListing>,
    >,
    output: &mut impl Write,
) -> io::Result<LoadedListings> {
    load_listings_until(
        preferences,
        providers,
        output,
        &mut None,
        DiscoveryRowCounts::default(),
    )
}

fn load_listings_until(
    preferences: &SourcePreferences,
    mut providers: DiscoveryProviders<
        impl FnMut(&str) -> io::Result<ItemListing>,
        impl FnMut(&GithubReleaseScope) -> io::Result<GithubReleaseListing>,
    >,
    output: &mut impl Write,
    control: &mut Option<DiscoveryControl<'_>>,
    rows: DiscoveryRowCounts,
) -> io::Result<LoadedListings> {
    let stopped = control.as_ref().map(|control| control.stopped);
    let mut loaded = LoadedListings::default();
    let mut files_left = MAX_LISTED_FILES;
    // Preserve source priority, then scope priority within the source.
    for route in preferences.discovery_routes() {
        check_stopped(stopped)?;
        match route {
            DiscoveryRoute::InternetArchive(items) => {
                let mut rate_limited = false;
                for (index, item) in items.iter().enumerate() {
                    check_stopped(stopped)?;
                    if rate_limited {
                        loaded.unavailable.push((
                            UnavailableScope::InternetArchive(item.clone()),
                            io::Error::new(
                                io::ErrorKind::WouldBlock,
                                "Skipped after an Internet Archive rate limit",
                            ),
                        ));
                        continue;
                    }
                    writeln!(
                        output,
                        "Reading Internet Archive item {}/{} {item:?}",
                        index + 1,
                        items.len(),
                    )?;
                    output.flush()?;
                    report_source_wait(
                        control,
                        SourceId::InternetArchiveItems,
                        DiscoverySourcePhase::Listing,
                        rows,
                    )?;
                    match (providers.list_item)(item) {
                        Ok(listing) => {
                            charge_listed_files(&mut files_left, listing.files.len())?;
                            loaded.push_listing(ListedScope::InternetArchive(listing));
                        }
                        Err(error) => {
                            rate_limited = error.kind() == io::ErrorKind::WouldBlock;
                            loaded
                                .unavailable
                                .push((UnavailableScope::InternetArchive(item.clone()), error));
                        }
                    }
                }
            }
            DiscoveryRoute::GithubReleases(releases) => {
                let mut rate_limited = false;
                for (index, release) in releases.iter().enumerate() {
                    check_stopped(stopped)?;
                    if rate_limited {
                        loaded.unavailable.push((
                            UnavailableScope::GithubRelease(release.clone()),
                            io::Error::new(
                                io::ErrorKind::WouldBlock,
                                "Skipped after a GitHub rate limit",
                            ),
                        ));
                        continue;
                    }
                    writeln!(
                        output,
                        "Reading GitHub release {}/{} {:?}",
                        index + 1,
                        releases.len(),
                        release.to_string()
                    )?;
                    output.flush()?;
                    report_source_wait(
                        control,
                        SourceId::GithubReleases,
                        DiscoverySourcePhase::Listing,
                        rows,
                    )?;
                    match (providers.list_release)(release) {
                        Ok(listing) => {
                            charge_listed_files(&mut files_left, listing.assets.len())?;
                            loaded.push_listing(ListedScope::GithubRelease(listing));
                        }
                        Err(error) => {
                            rate_limited = error.kind() == io::ErrorKind::WouldBlock;
                            loaded
                                .unavailable
                                .push((UnavailableScope::GithubRelease(release.clone()), error));
                        }
                    }
                }
            }
            DiscoveryRoute::HttpsManifests(scopes) => {
                for (index, scope) in scopes.iter().enumerate() {
                    check_stopped(stopped)?;
                    writeln!(
                        output,
                        "Reading Custom HTTPS manifest {}/{} {:?}",
                        index + 1,
                        scopes.len(),
                        scope.id,
                    )?;
                    output.flush()?;
                    report_source_wait(
                        control,
                        SourceId::CustomHttps,
                        DiscoverySourcePhase::Listing,
                        rows,
                    )?;
                    let listing = scope.load().and_then(|listing| {
                        let files = listing
                            .files
                            .into_iter()
                            .map(|entry| {
                                let host = entry.url.host_str().ok_or_else(|| {
                                    invalid_data("HTTPS manifest URL is missing an approved host")
                                })?;
                                Ok(ListedManifestAsset {
                                    asset: entry.asset,
                                    host: host.to_owned(),
                                })
                            })
                            .collect::<io::Result<Vec<_>>>()?;
                        Ok((listing.id, files))
                    });
                    match listing {
                        Ok((id, files)) => {
                            charge_listed_files(&mut files_left, files.len())?;
                            loaded.push_listing(ListedScope::HttpsManifest { id, files });
                        }
                        Err(error) => loaded
                            .unavailable
                            .push((UnavailableScope::HttpsManifest(scope.id.clone()), error)),
                    }
                }
            }
            DiscoveryRoute::Minerva(source, scope) => {
                loaded
                    .order
                    .push(MatchRoute::Minerva(source, scope.to_owned()));
            }
            DiscoveryRoute::EdgeEmu => loaded.order.push(MatchRoute::EdgeEmu),
        }
    }
    check_stopped(stopped)?;
    if loaded.order.is_empty() && loaded.unavailable.is_empty() {
        writeln!(
            output,
            "Enable a discovery source and choose its scopes to find candidates."
        )?;
    }
    Ok(loaded)
}

fn charge_listed_files(remaining: &mut usize, files: usize) -> io::Result<()> {
    *remaining = remaining.checked_sub(files).ok_or_else(|| {
        invalid_data(format!(
            "Selected source scopes exceed {MAX_LISTED_FILES} listed files. Choose fewer scopes."
        ))
    })?;
    Ok(())
}

impl LoadedListings {
    fn push_listing(&mut self, listing: ListedScope) {
        self.listings.push(listing);
        self.order.push(MatchRoute::Listing);
    }

    pub(crate) fn write_unavailable(&self, output: &mut impl Write) -> io::Result<()> {
        for (scope, error) in &self.unavailable {
            let diagnostic = safe_diagnostic(&error.to_string());
            match scope {
                UnavailableScope::InternetArchive(item) => {
                    writeln!(output, "Item {item:?} unavailable. {diagnostic}")?
                }
                UnavailableScope::GithubRelease(release) => writeln!(
                    output,
                    "GitHub release {:?} unavailable. {diagnostic}",
                    release.to_string()
                )?,
                UnavailableScope::HttpsManifest(id) => writeln!(
                    output,
                    "Custom HTTPS manifest {id:?} unavailable. {diagnostic}"
                )?,
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct ReviewCounts {
    proposed: usize,
    torrent_review: usize,
    edge_emu_review: usize,
    retained: usize,
    unresolved: usize,
    needs_review: usize,
}

struct CatalogPass<'a, M, E> {
    search_minerva: M,
    search_edge_emu: E,
    failed: HashSet<SourceId>,
    reachable: bool,
    minerva_exceeded: bool,
    minerva_rate_limited: bool,
    edge_emu_exceeded: bool,
    edge_emu_rate_limited: bool,
    diagnostics: Vec<DiscoveryDiagnostic>,
    control: Option<DiscoveryControl<'a>>,
    rows: DiscoveryRowCounts,
    selected_rows: Option<Vec<bool>>,
    candidate_bytes_left: usize,
}

enum BatchMatch<'a> {
    Listed(Match<'a>),
    Unchecked(&'static str),
    Deferred(&'static str),
    Minerva(SourceId, &'a str, minerva::SearchResults),
    EdgeEmu(Vec<EdgeEmuCandidate>),
}

impl<M, E> CatalogPass<'_, M, E>
where
    M: FnMut(
        &str,
        &str,
        &str,
        &mut dyn FnMut(DiscoverySourcePhase) -> io::Result<()>,
    ) -> io::Result<Option<minerva::SearchResults>>,
    E: FnMut(
        &str,
        &str,
        &mut dyn FnMut(DiscoverySourcePhase) -> io::Result<()>,
    ) -> io::Result<Option<Vec<EdgeEmuCandidate>>>,
{
    fn new(search_minerva: M, search_edge_emu: E) -> Self {
        Self {
            search_minerva,
            search_edge_emu,
            failed: HashSet::new(),
            reachable: false,
            minerva_exceeded: false,
            minerva_rate_limited: false,
            edge_emu_exceeded: false,
            edge_emu_rate_limited: false,
            diagnostics: Vec::new(),
            control: None,
            rows: DiscoveryRowCounts::default(),
            selected_rows: None,
            candidate_bytes_left: MAX_CANDIDATE_BYTES,
        }
    }

    fn check_stopped(&self) -> io::Result<()> {
        self.control
            .as_ref()
            .map_or(Ok(()), DiscoveryControl::check_stopped)
    }

    fn report_rows(&mut self) {
        if let Some(control) = &mut self.control {
            (control.on_progress)(DiscoveryProgress::MatchingRows { rows: self.rows });
        }
    }

    fn record_row(
        &mut self,
        row: usize,
        rom: &Rom,
        note: SearchNote,
        record: &mut impl FnMut(usize, SearchNote),
    ) {
        self.rows.completed += 1;
        if rom.source.is_some()
            || matches!(
                note,
                SearchNote::Candidate(_)
                    | SearchNote::Ambiguous(_)
                    | SearchNote::Minerva(_)
                    | SearchNote::EdgeEmu(_)
            )
        {
            self.rows.candidates += 1;
        }
        if matches!(note, SearchNote::Unchecked(_) | SearchNote::Deferred(_)) {
            self.rows.unchecked += 1;
        }
        record(row, note);
    }

    fn find<'a>(
        &mut self,
        order: &'a [MatchRoute],
        matches: &mut CatalogMatches<'a>,
        set: &str,
        rom: &Rom,
        output: &mut impl Write,
    ) -> io::Result<BatchMatch<'a>> {
        // The ordered listing indexes are bounded independently of DAT length.
        // Only charge collisions for the row currently being matched.
        matches.begin_row();
        let mut listings = matches.find_each(set, rom);
        let mut review = None;
        let mut unchecked = None;
        let mut deferred = None;
        for route in order {
            self.check_stopped()?;
            match route {
                MatchRoute::Listing => {
                    match listings.next().expect("each listing route has an index")? {
                        Match::Unresolved => {}
                        Match::Review(reason) => {
                            review.get_or_insert(reason);
                        }
                        matched => return Ok(BatchMatch::Listed(matched)),
                    }
                }
                MatchRoute::Minerva(source, scope) if !self.minerva_rate_limited => {
                    let mut requested = false;
                    let rows = self.rows;
                    let control = &mut self.control;
                    let result = (self.search_minerva)(&rom.name, set, scope, &mut |phase| {
                        requested = true;
                        report_source_wait(control, *source, phase, rows)
                    });
                    if requested {
                        self.report_rows();
                    }
                    match result {
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                            return Err(error);
                        }
                        Ok(Some(results)) => {
                            self.reachable = true;
                            if results.truncated {
                                record_diagnostic(
                                    &mut self.diagnostics,
                                    *source,
                                    DiscoveryProblem::IncompleteListing,
                                );
                                writeln!(
                                    output,
                                    "    {} has an incomplete or conflicting catalog listing",
                                    source.definition().name
                                )?;
                                if results.candidates.is_empty() {
                                    unchecked.get_or_insert(MINERVA_INCOMPLETE_REVIEW);
                                }
                            }
                            if !results.candidates.is_empty() {
                                return Ok(BatchMatch::Minerva(*source, scope, results));
                            }
                        }
                        Ok(None) => {
                            record_diagnostic(
                                &mut self.diagnostics,
                                *source,
                                DiscoveryProblem::SearchLimit,
                            );
                            if !self.minerva_exceeded {
                                writeln!(
                                    output,
                                    "    MiNERVA batch search reached its request, time, or comparison limit."
                                )?;
                                self.minerva_exceeded = true;
                            }
                            deferred.get_or_insert(
                                "MiNERVA search limit reached. Continue the remaining search.",
                            );
                        }
                        Err(error) => {
                            record_diagnostic(
                                &mut self.diagnostics,
                                *source,
                                DiscoveryProblem::from_error(&error),
                            );
                            self.minerva_rate_limited = error.kind() == io::ErrorKind::WouldBlock;
                            if self.failed.insert(*source) {
                                writeln!(
                                    output,
                                    "    {} search failed — {}",
                                    source.definition().name,
                                    safe_diagnostic(&error.to_string()),
                                )?;
                            }
                            unchecked.get_or_insert("A MiNERVA scope could not be checked.");
                        }
                    }
                }
                MatchRoute::Minerva(source, _) => {
                    record_diagnostic(&mut self.diagnostics, *source, DiscoveryProblem::RetryLater);
                    unchecked.get_or_insert("MiNERVA rate limited the batch. Retry later.");
                }
                MatchRoute::EdgeEmu if !self.edge_emu_rate_limited => {
                    let mut requested = false;
                    let rows = self.rows;
                    let control = &mut self.control;
                    let result = (self.search_edge_emu)(set, &rom.name, &mut |phase| {
                        requested = true;
                        report_source_wait(control, SourceId::EdgeEmu, phase, rows)
                    });
                    if requested {
                        self.report_rows();
                    }
                    match result {
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                            return Err(error);
                        }
                        Ok(Some(mut candidates)) => {
                            self.reachable = true;
                            candidates.retain(|candidate| {
                                if let Some(reason) = rom.edge_emu_review_reason(candidate) {
                                    review.get_or_insert(reason);
                                    false
                                } else {
                                    true
                                }
                            });
                            if !candidates.is_empty() {
                                return Ok(BatchMatch::EdgeEmu(candidates));
                            }
                        }
                        Ok(None) => {
                            record_diagnostic(
                                &mut self.diagnostics,
                                SourceId::EdgeEmu,
                                DiscoveryProblem::SearchLimit,
                            );
                            if !self.edge_emu_exceeded {
                                writeln!(
                                    output,
                                    "    EdgeEmu batch search reached its request, time, or comparison limit."
                                )?;
                                self.edge_emu_exceeded = true;
                            }
                            deferred.get_or_insert(
                                "EdgeEmu search limit reached. Continue the remaining search.",
                            );
                        }
                        Err(error) => {
                            record_diagnostic(
                                &mut self.diagnostics,
                                SourceId::EdgeEmu,
                                DiscoveryProblem::from_error(&error),
                            );
                            self.edge_emu_rate_limited = error.kind() == io::ErrorKind::WouldBlock;
                            if self.failed.insert(SourceId::EdgeEmu) {
                                writeln!(
                                    output,
                                    "    EdgeEmu search failed — {}",
                                    safe_diagnostic(&error.to_string()),
                                )?;
                            }
                            unchecked.get_or_insert("The EdgeEmu catalog could not be checked.");
                        }
                    }
                }
                MatchRoute::EdgeEmu => {
                    unchecked.get_or_insert("EdgeEmu rate limited the batch. Retry later.");
                }
            }
        }
        Ok(match (review, deferred, unchecked) {
            (Some(reason), _, _) => BatchMatch::Listed(Match::Review(reason)),
            (None, Some(reason), _) => BatchMatch::Deferred(reason),
            (None, None, Some(reason)) => BatchMatch::Unchecked(reason),
            (None, None, None) => BatchMatch::Listed(Match::Unresolved),
        })
    }
}

fn review_candidates(
    plan: &mut Plan,
    preferences: &SourcePreferences,
    loaded: &LoadedListings,
    save_candidates: bool,
    record: &mut impl FnMut(usize, SearchNote),
    output: &mut impl Write,
    catalogs: &mut CatalogPass<
        '_,
        impl FnMut(
            &str,
            &str,
            &str,
            &mut dyn FnMut(DiscoverySourcePhase) -> io::Result<()>,
        ) -> io::Result<Option<minerva::SearchResults>>,
        impl FnMut(
            &str,
            &str,
            &mut dyn FnMut(DiscoverySourcePhase) -> io::Result<()>,
        ) -> io::Result<Option<Vec<EdgeEmuCandidate>>>,
    >,
) -> io::Result<()> {
    let mut matches = CatalogMatches::new(&loaded.listings);
    let mut counts = ReviewCounts::default();
    let mut candidate_bytes_left = catalogs.candidate_bytes_left;
    writeln!(output, "DAT SHA-256 {}", plan.catalog().sha256)?;
    let total: usize = catalogs.selected_rows.as_ref().map_or_else(
        || plan.sets().iter().map(|set| set.roms.len()).sum(),
        |rows| rows.iter().filter(|&&selected| selected).count(),
    );
    catalogs.rows = DiscoveryRowCounts {
        total,
        ..DiscoveryRowCounts::default()
    };
    let mut last_report = catalogs.control.as_ref().map(|_| Instant::now());
    catalogs.report_rows();
    let mut row_index = 0;
    for set in plan.sets_mut() {
        writeln!(output, "\nSet {:?}", set.name)?;
        for rom in &mut set.roms {
            let row = row_index;
            row_index += 1;
            if let Err(error) = catalogs.check_stopped() {
                catalogs.report_rows();
                return Err(error);
            }
            if catalogs
                .selected_rows
                .as_ref()
                .is_some_and(|rows| !rows[row])
            {
                continue;
            }
            if last_report.is_some_and(|time| time.elapsed() >= PROGRESS_INTERVAL) {
                catalogs.report_rows();
                last_report = Some(Instant::now());
            }
            if catalogs.rows.completed.is_multiple_of(100) {
                writeln!(
                    output,
                    "Matching ROM rows {}/{total}",
                    catalogs.rows.completed
                )?;
                output.flush()?;
            }
            writeln!(output, "  ROM {:?}", rom.name)?;
            if let Some(source) = &rom.source {
                counts.retained += 1;
                writeln!(
                    output,
                    "    Retained {} scope {:?}, file {:?}",
                    source.provider_name(),
                    source.scope_label(),
                    source.file_path()
                )?;
                let source_check =
                    selected_source_check(source, preferences, &matches, &loaded.unavailable, rom);
                if source_check == Some(Ok(()))
                    && let ProviderLocator::HttpsManifest(asset) = source
                {
                    write_manifest_origin(matches.manifest_origin(asset), output)?;
                }
                let rom_issue = rom.review_reason();
                if let Some(check) =
                    source_check.filter(|check| *check != Err(SourceReview::Disabled))
                {
                    catalogs.record_row(row, rom, SearchNote::SavedSourceCheck(check), record);
                } else if let Some(reason) = rom_issue {
                    catalogs.record_row(row, rom, SearchNote::Review(reason), record);
                } else {
                    catalogs.record_row(
                        row,
                        rom,
                        SearchNote::Candidate("Saved source retained"),
                        record,
                    );
                }
                let source_issue = source_check.and_then(Result::err);
                if source_issue.is_some() || rom_issue.is_some() {
                    counts.needs_review += 1;
                }
                for reason in [source_issue.map(SourceReview::reason), rom_issue]
                    .into_iter()
                    .flatten()
                {
                    writeln!(output, "    Needs review — {reason}")?;
                }
                continue;
            }
            if let Some(reason) = rom.review_reason() {
                counts.needs_review += 1;
                catalogs.record_row(row, rom, SearchNote::Review(reason), record);
                writeln!(output, "    Source unresolved. Needs review — {reason}")?;
                continue;
            }
            let found = catalogs.find(&loaded.order, &mut matches, &set.name, rom, output);
            if found
                .as_ref()
                .is_err_and(|error| error.kind() == io::ErrorKind::Interrupted)
            {
                catalogs.report_rows();
            }
            let found = match found? {
                BatchMatch::Listed(found) => found,
                BatchMatch::Deferred(reason) => {
                    counts.needs_review += 1;
                    catalogs.record_row(row, rom, SearchNote::Deferred(reason), record);
                    writeln!(output, "    Source search deferred - {reason}")?;
                    continue;
                }
                BatchMatch::Unchecked(reason) => {
                    counts.needs_review += 1;
                    catalogs.record_row(row, rom, SearchNote::Unchecked(reason), record);
                    writeln!(output, "    Source unresolved. Needs review — {reason}")?;
                    continue;
                }
                BatchMatch::Minerva(source, scope, results) => {
                    let candidates = results.candidates;
                    let bytes = scope.len()
                        + candidates
                            .iter()
                            .map(|candidate| {
                                std::mem::size_of::<minerva::Candidate>()
                                    + candidate.path.len()
                                    + candidate.info_hash.len()
                            })
                            .sum::<usize>();
                    charge_candidate_budget(&mut candidate_bytes_left, bytes)?;
                    counts.torrent_review += 1;
                    writeln!(
                        output,
                        "    {} {} candidate(s) in scope {scope:?}.",
                        candidates.len(),
                        source.definition().name,
                    )?;
                    for candidate in &candidates {
                        writeln!(output, "      {} {:?}", candidate.key(), candidate.path)?;
                    }
                    catalogs.record_row(
                        row,
                        rom,
                        SearchNote::Minerva(Box::new(MinervaListing {
                            source,
                            scope: scope.to_owned(),
                            candidates,
                            truncated: results.truncated,
                            deferred: false,
                            review_reason: results.truncated.then_some(MINERVA_INCOMPLETE_REVIEW),
                        })),
                        record,
                    );
                    continue;
                }
                BatchMatch::EdgeEmu(candidates) => {
                    let bytes = candidates
                        .iter()
                        .map(|candidate| {
                            std::mem::size_of::<EdgeEmuCandidate>()
                                + candidate.system.len()
                                + candidate.name.len()
                        })
                        .sum();
                    charge_candidate_budget(&mut candidate_bytes_left, bytes)?;
                    counts.edge_emu_review += 1;
                    writeln!(
                        output,
                        "    {} EdgeEmu candidate(s). Choose a ZIP to check its metadata.",
                        candidates.len()
                    )?;
                    for candidate in &candidates {
                        writeln!(output, "      {} {:?}", candidate.system, candidate.name)?;
                    }
                    catalogs.record_row(row, rom, SearchNote::EdgeEmu(candidates), record);
                    continue;
                }
            };
            match found {
                Match::Candidate { file, evidence } => {
                    let scope = file.scope_label();
                    charge_candidate_bytes(&mut candidate_bytes_left, &scope, file)?;
                    counts.proposed += 1;
                    writeln!(
                        output,
                        "    Candidate {} — {} scope {scope:?}, file {:?}",
                        evidence.label(),
                        file.provider_name(),
                        file.file_path(),
                    )?;
                    write_manifest_origin(file.manifest_origin(), output)?;
                    if save_candidates {
                        rom.source = Some(file.locator());
                        rom.evidence = Some(evidence);
                    }
                    catalogs.record_row(row, rom, SearchNote::Candidate(evidence.label()), record);
                }
                Match::Ambiguous {
                    first,
                    evidence,
                    total,
                    examples,
                } => {
                    counts.needs_review += 1;
                    let scope = first.scope_label();
                    let provider = first.provider_name();
                    writeln!(
                        output,
                        "    Source unresolved. {total} equally ranked candidates for {} in {provider} scope {scope:?}",
                        evidence.label(),
                    )?;
                    for &file in &examples {
                        charge_candidate_bytes(&mut candidate_bytes_left, &scope, file)?;
                        writeln!(output, "      {:?}", file.file_path())?;
                        write_manifest_origin(file.manifest_origin(), output)?;
                    }
                    writeln!(
                        output,
                        "    Compare the candidates or choose a different source scope."
                    )?;
                    catalogs.record_row(
                        row,
                        rom,
                        SearchNote::Ambiguous(Box::new(ItemAmbiguity {
                            provider,
                            item_id: scope.into_owned(),
                            total,
                            examples: examples
                                .into_iter()
                                .map(|file| file.file_path().to_owned())
                                .collect(),
                        })),
                        record,
                    );
                }
                Match::Review(reason) => {
                    counts.needs_review += 1;
                    catalogs.record_row(row, rom, SearchNote::Review(reason), record);
                    writeln!(output, "    Source unresolved. Needs review — {reason}")?;
                }
                Match::Unresolved => {
                    counts.unresolved += 1;
                    let reason = if loaded.listings.is_empty() && !loaded.unavailable.is_empty() {
                        "Selected source scopes are unavailable. Retry or choose another source scope."
                    } else if !loaded.unavailable.is_empty() {
                        "No candidate in the available listings. Retry unavailable scopes or choose another source scope."
                    } else {
                        "No compatible source in the current listings. Choose another source scope."
                    };
                    if loaded.order.is_empty() || !loaded.unavailable.is_empty() {
                        catalogs.record_row(row, rom, SearchNote::Unchecked(reason), record);
                    } else {
                        catalogs.record_row(row, rom, SearchNote::NoMatch(reason), record);
                    }
                    writeln!(output, "    Source unresolved. {reason}")?;
                }
            }
        }
    }
    let checked = catalogs.rows.completed;
    loaded.write_unavailable(output)?;
    writeln!(
        output,
        "\nProcessed {checked}/{total} ROM rows. {} new candidates, {} retained selections, {} unresolved without candidates, {} rows need review",
        counts.proposed, counts.retained, counts.unresolved, counts.needs_review
    )?;
    writeln!(
        output,
        "Row pass complete: {} rows with candidates or retained selections; {} processed rows remain unchecked.",
        catalogs.rows.candidates, catalogs.rows.unchecked,
    )?;
    if counts.torrent_review != 0 {
        writeln!(
            output,
            "{} rows have MiNERVA candidates awaiting review. Open the row's results or use plan-minerva to choose a file.",
            counts.torrent_review,
        )?;
    }
    if counts.edge_emu_review != 0 {
        writeln!(
            output,
            "{} rows have EdgeEmu candidates awaiting review. Open the row's results or use plan-edgeemu to choose a ZIP.",
            counts.edge_emu_review,
        )?;
    }
    Ok(())
}

fn write_manifest_origin(origin: Option<(&str, &str)>, output: &mut impl Write) -> io::Result<()> {
    if let Some((id, host)) = origin {
        writeln!(
            output,
            "      Manifest asset {id:?}, transfer host {host:?}"
        )?;
    }
    Ok(())
}

pub(crate) fn charge_candidate_bytes(
    remaining: &mut usize,
    scope: &str,
    file: ListedCandidate<'_>,
) -> io::Result<()> {
    // The same locator can be proposed for many ROMs, even within one set.
    let bytes = scope.len() + file.file_path().len() + file.extra_review_bytes();
    charge_candidate_budget(remaining, bytes)
}

fn charge_candidate_budget(remaining: &mut usize, bytes: usize) -> io::Result<()> {
    *remaining = remaining.checked_sub(bytes).ok_or_else(|| {
        invalid_data(
            "Candidate locators exceed 16 MiB. Choose fewer source scopes or split the DAT.",
        )
    })?;
    Ok(())
}

fn selected_source_check(
    source: &ProviderLocator,
    preferences: &SourcePreferences,
    matches: &CatalogMatches<'_>,
    unavailable: &[(UnavailableScope, io::Error)],
    rom: &Rom,
) -> Option<Result<(), SourceReview>> {
    if !preferences.is_enabled(source.source_id()) {
        return Some(Err(SourceReview::Disabled));
    }
    if let Some((_, error)) = unavailable.iter().find(|(scope, _)| match (scope, source) {
        (
            UnavailableScope::InternetArchive(item),
            ProviderLocator::InternetArchive { item_id, .. },
        ) => item == item_id,
        (UnavailableScope::GithubRelease(scope), ProviderLocator::GithubRelease(asset)) => {
            *scope == asset.scope
        }
        (UnavailableScope::HttpsManifest(id), ProviderLocator::HttpsManifest(asset)) => {
            id == &asset.manifest_id
        }
        _ => false,
    }) {
        return Some(Err(SourceReview::from_listing_error(error.kind())));
    }
    // Saved selections outside this search's scopes remain eligible for an exact check.
    matches.check_selection(source, rom)
}

fn invalid_data(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;
    use std::fs;

    use crate::github_releases::GithubReleaseAsset;
    use crate::https_manifest::HttpsManifestScope;
    use crate::internet_archive::ListedFile;
    use crate::sources::SourceId;

    fn unexpected_edge_emu(
        _: &str,
        _: &str,
        _: &mut dyn FnMut(DiscoverySourcePhase) -> io::Result<()>,
    ) -> io::Result<Option<Vec<EdgeEmuCandidate>>> {
        panic!("This discovery should not request EdgeEmu")
    }

    fn sample_plan(rows: usize) -> io::Result<Plan> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("sample.dat");
        let mut dat = String::from(r#"<datafile><game name="Sample">"#);
        for row in 1..=rows {
            write!(
                dat,
                r#"<rom name="row-{row}.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/>"#
            )
            .expect("writing to a String is infallible");
        }
        dat.push_str("</game></datafile>");
        fs::write(&path, dat)?;
        Plan::open_dat(&path)
    }

    #[test]
    fn observed_full_dat_reports_row_pass_without_changing_discovery_output() -> io::Result<()> {
        let total = 2006;
        let mut plan = sample_plan(total)?;
        let preferences = SourcePreferences::from_internet_archive_items(
            true,
            vec!["working-item".into(), "unavailable-item".into()],
        )?;
        let providers = || DiscoveryProviders {
            list_item: |id: &str| {
                if id == "unavailable-item" {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                Ok(ItemListing {
                    item_id: id.into(),
                    files: vec![ListedFile {
                        path: "row-1.bin".into(),
                        size: Some(3),
                        md5: None,
                        sha1: None,
                        crc32: None,
                    }],
                })
            },
            list_release: unexpected_release,
        };
        let mut notes = Vec::new();
        let mut output = Vec::new();
        let mut diagnostics = Vec::new();
        let mut progress = Vec::new();
        search_with_providers_observed(
            &mut plan,
            &preferences,
            true,
            DiscoveryReporting {
                cache: None,
                record: &mut |_, note| notes.push(note),
                output: &mut output,
                diagnostics: &mut diagnostics,
                control: Some(DiscoveryControl {
                    stopped: &AtomicBool::new(false),
                    on_progress: &mut |event| progress.push(event),
                }),
                selection: None,
            },
            providers(),
        )?;
        assert_eq!(progress[0], DiscoveryProgress::LoadingSources);
        assert_eq!(
            progress[1],
            DiscoveryProgress::WaitingForSource {
                source: SourceId::InternetArchiveItems,
                phase: DiscoverySourcePhase::Listing,
                rows: DiscoveryRowCounts {
                    total,
                    ..DiscoveryRowCounts::default()
                },
            }
        );
        assert_eq!(
            progress.last(),
            Some(&DiscoveryProgress::MatchingRows {
                rows: DiscoveryRowCounts {
                    completed: total,
                    total,
                    candidates: 1,
                    unchecked: total - 1
                },
            })
        );
        assert_eq!(notes.len(), total);
        assert!(matches!(notes[0], SearchNote::Candidate(_)));
        assert!(
            notes[1..]
                .iter()
                .all(|note| matches!(note, SearchNote::Unchecked(_)))
        );
        assert_eq!(diagnostics.len(), 1);
        let mut plain = Vec::new();
        search_with_providers(
            &mut sample_plan(total)?,
            &preferences,
            true,
            &mut |_| {},
            &mut plain,
            &mut Vec::new(),
            providers(),
        )?;
        // Only the independently measured wall-clock duration may differ.
        // Validate it and compare every other byte, including all row counts.
        let without_elapsed = |bytes: Vec<u8>| {
            let text = String::from_utf8(bytes).expect("UTF-8 discovery output");
            let (before, summary) = text.rsplit_once("\nMatching: ").expect("matching summary");
            let (elapsed, counts) = summary.split_once(" ms, ").expect("elapsed milliseconds");
            assert!(elapsed.parse::<u128>().is_ok());
            format!("{before}\nMatching: <elapsed> ms, {counts}")
        };
        let summary = |elapsed, rows| {
            without_elapsed(
                format!("\nMatching: {elapsed} ms, {rows} rows processed.\n").into_bytes(),
            )
        };
        assert_eq!(summary(14, 2006), summary(15, 2006));
        assert_ne!(summary(14, 2006), summary(15, 2005));
        assert_eq!(without_elapsed(output), without_elapsed(plain));
        Ok(())
    }

    #[test]
    fn a_full_row_pass_does_not_make_an_unavailable_source_a_success() -> io::Result<()> {
        let mut plan = sample_plan(2)?;
        let preferences =
            SourcePreferences::from_internet_archive_items(true, vec!["unavailable-item".into()])?;
        let mut progress = Vec::new();
        let mut notes = Vec::new();
        let result = search_with_providers_observed(
            &mut plan,
            &preferences,
            false,
            DiscoveryReporting {
                cache: None,
                record: &mut |_, note| notes.push(note),
                output: &mut io::sink(),
                diagnostics: &mut Vec::new(),
                control: Some(DiscoveryControl {
                    stopped: &AtomicBool::new(false),
                    on_progress: &mut |event| progress.push(event),
                }),
                selection: None,
            },
            DiscoveryProviders {
                list_item: |_: &str| Err(io::ErrorKind::TimedOut.into()),
                list_release: unexpected_release,
            },
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert_eq!(
            progress.last(),
            Some(&DiscoveryProgress::MatchingRows {
                rows: DiscoveryRowCounts {
                    completed: 2,
                    total: 2,
                    candidates: 0,
                    unchecked: 2
                },
            })
        );
        assert!(matches!(
            notes.as_slice(),
            [SearchNote::Unchecked(_), SearchNote::Unchecked(_)]
        ));
        Ok(())
    }

    #[test]
    fn stopping_during_row_review_keeps_only_completed_results() -> io::Result<()> {
        let mut plan = sample_plan(3)?;
        let preferences =
            SourcePreferences::from_internet_archive_items(true, vec!["working-item".into()])?;
        let stopped = AtomicBool::new(false);
        let mut progress = Vec::new();
        let mut notes = Vec::new();
        let result = search_with_providers_observed(
            &mut plan,
            &preferences,
            true,
            DiscoveryReporting {
                cache: None,
                record: &mut |_, note| {
                    notes.push(note);
                    stopped.store(true, Ordering::Relaxed);
                },
                output: &mut io::sink(),
                diagnostics: &mut Vec::new(),
                control: Some(DiscoveryControl {
                    stopped: &stopped,
                    on_progress: &mut |event| progress.push(event),
                }),
                selection: None,
            },
            DiscoveryProviders {
                list_item: |id: &str| {
                    Ok(ItemListing {
                        item_id: id.into(),
                        files: vec![ListedFile {
                            path: "row-1.bin".into(),
                            size: Some(3),
                            md5: None,
                            sha1: None,
                            crc32: None,
                        }],
                    })
                },
                list_release: unexpected_release,
            },
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(
            progress.last(),
            Some(&DiscoveryProgress::MatchingRows {
                rows: DiscoveryRowCounts {
                    completed: 1,
                    total: 3,
                    candidates: 1,
                    unchecked: 0
                },
            })
        );
        assert!(matches!(notes.as_slice(), [SearchNote::Candidate(_)]));
        assert!(plan.sets()[0].roms[0].source.is_some());
        assert!(
            plan.sets()[0].roms[1..]
                .iter()
                .all(|rom| rom.source.is_none())
        );
        Ok(())
    }

    #[test]
    fn stopping_in_source_setup_prevents_the_next_request() -> io::Result<()> {
        let mut plan = sample_plan(3)?;
        let preferences = SourcePreferences::from_internet_archive_items(
            true,
            vec!["first-item".into(), "second-item".into()],
        )?;
        let stopped = AtomicBool::new(false);
        let mut progress = Vec::new();
        let result = search_with_providers_observed(
            &mut plan,
            &preferences,
            false,
            DiscoveryReporting {
                cache: None,
                record: &mut |_, _| panic!("Cancelling source setup must prevent row evaluation"),
                output: &mut io::sink(),
                diagnostics: &mut Vec::new(),
                control: Some(DiscoveryControl {
                    stopped: &stopped,
                    on_progress: &mut |event| progress.push(event),
                }),
                selection: None,
            },
            DiscoveryProviders {
                list_item: |id: &str| {
                    assert_eq!(id, "first-item");
                    stopped.store(true, Ordering::Relaxed);
                    Ok(ItemListing {
                        item_id: id.into(),
                        files: Vec::new(),
                    })
                },
                list_release: unexpected_release,
            },
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(
            progress,
            [
                DiscoveryProgress::LoadingSources,
                DiscoveryProgress::WaitingForSource {
                    source: SourceId::InternetArchiveItems,
                    phase: DiscoverySourcePhase::Listing,
                    rows: DiscoveryRowCounts {
                        total: 3,
                        ..DiscoveryRowCounts::default()
                    },
                },
            ]
        );
        Ok(())
    }

    #[test]
    fn source_wait_keeps_completed_count_and_stop_preserves_the_returned_candidate()
    -> io::Result<()> {
        use std::sync::mpsc;

        for stop_during_wait in [false, true] {
            let total = 213;
            let mut plan = sample_plan(total)?;
            let preferences = SourcePreferences::with_enabled_sources(&[
                SourceId::InternetArchiveItems,
                SourceId::MinervaTosec,
            ]);
            let loaded = LoadedListings {
                listings: vec![ListedScope::InternetArchive(ItemListing {
                    item_id: "owned-fixture".into(),
                    files: (1..=total)
                        .filter(|row| *row != 2)
                        .map(|row| ListedFile {
                            path: format!("row-{row}.bin"),
                            size: Some(3),
                            md5: None,
                            sha1: None,
                            crc32: None,
                        })
                        .collect(),
                })],
                order: vec![
                    MatchRoute::Listing,
                    MatchRoute::Minerva(SourceId::MinervaTosec, "tosec".into()),
                ],
                ..LoadedListings::default()
            };
            let stopped = AtomicBool::new(false);
            let (progress_tx, progress_rx) = mpsc::channel();
            let (started_tx, started_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel();
            let (result, rows, notes) = std::thread::scope(|scope| {
                let stopped = &stopped;
                let worker = scope.spawn(move || {
                    let mut notes = Vec::new();
                    let mut on_progress = |event| {
                        progress_tx.send(event).expect("the test receives discovery progress");
                    };
                    let mut pass = CatalogPass::new(
                        |rom: &str, _: &str, _: &str, before: &mut dyn FnMut(DiscoverySourcePhase) -> io::Result<()>| {
                            assert_eq!(rom, "row-2.bin", "other rows must match the loaded listing");
                            before(DiscoverySourcePhase::Lookup)?;
                            started_tx.send(()).expect("the test receives the request boundary");
                            release_rx.recv_timeout(Duration::from_secs(5)).expect("the test releases the owned provider");
                            Ok(Some(minerva::SearchResults {
                                candidates: vec![minerva::Candidate {
                                    id: 41,
                                    path: "./TOSEC/Example/row-2.bin".into(),
                                    info_hash: "0123456789abcdef0123456789abcdef01234567".into(),
                                    file_index: Some(0),
                                    origin: minerva::CandidateOrigin::Targeted,
                                }],
                                truncated: false,
                            }))
                        },
                        unexpected_edge_emu,
                    );
                    pass.control = Some(DiscoveryControl { stopped, on_progress: &mut on_progress });
                    let result = review_loaded(
                        &mut plan, &preferences, &loaded, true, &mut |_, note| notes.push(note), &mut io::sink(), &mut pass,
                    );
                    assert!(plan.sets()[0].roms[0].source.is_some());
                    // Discovery never selects a torrent before its separate review.
                    assert!(plan.sets()[0].roms[1].source.is_none());
                    if stop_during_wait {
                        assert!(plan.sets()[0].roms[2..].iter().all(|rom| rom.source.is_none()));
                    }
                    (result, pass.rows, notes)
                });
                let waiting = loop {
                    let event = progress_rx
                        .recv_timeout(Duration::from_secs(5))
                        .expect("wait is observable before the blocked request finishes");
                    if matches!(event, DiscoveryProgress::WaitingForSource { .. }) {
                        break event;
                    }
                };
                assert_eq!(
                    waiting,
                    DiscoveryProgress::WaitingForSource {
                        source: SourceId::MinervaTosec,
                        phase: DiscoverySourcePhase::Lookup,
                        rows: DiscoveryRowCounts {
                            completed: 1,
                            total,
                            candidates: 1,
                            unchecked: 0
                        },
                    }
                );
                started_rx
                    .recv_timeout(Duration::from_secs(5))
                    .expect("provider is in flight");
                assert!(
                    progress_rx.try_recv().is_err(),
                    "in-flight work must not advance the count"
                );
                if stop_during_wait {
                    stopped.store(true, Ordering::Relaxed);
                }
                release_tx.send(()).expect("release the owned request");
                worker.join().expect("discovery worker completes")
            });
            let expected_completed = if stop_during_wait { 2 } else { total };
            if stop_during_wait {
                assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
            } else {
                result?;
            }
            assert_eq!(
                rows,
                DiscoveryRowCounts {
                    completed: expected_completed,
                    total,
                    candidates: expected_completed,
                    unchecked: 0,
                }
            );
            assert_eq!(notes.len(), expected_completed);
            assert!(matches!(notes[1], SearchNote::Minerva(_)));
            let events: Vec<_> = progress_rx.try_iter().collect();
            assert_eq!(
                events.last(),
                Some(&DiscoveryProgress::MatchingRows { rows })
            );
            assert!(
                events
                    .iter()
                    .all(|event| !matches!(event, DiscoveryProgress::WaitingForSource { .. })),
                "matching the remaining loaded rows must not pretend to wait on a source"
            );
        }
        Ok(())
    }

    #[test]
    fn source_failures_and_batch_limits_leave_unmatched_rows_unchecked() -> io::Result<()> {
        struct Case {
            name: &'static str,
            error: Option<io::ErrorKind>,
            problem: DiscoveryProblem,
            lookup_calls: usize,
        }
        for case in [
            Case {
                name: "timeout",
                error: Some(io::ErrorKind::TimedOut),
                problem: DiscoveryProblem::TimedOut,
                lookup_calls: 2,
            },
            Case {
                name: "rate limit",
                error: Some(io::ErrorKind::WouldBlock),
                problem: DiscoveryProblem::RetryLater,
                lookup_calls: 1,
            },
            Case {
                name: "batch limit",
                error: None,
                problem: DiscoveryProblem::SearchLimit,
                lookup_calls: 2,
            },
        ] {
            let mut plan = sample_plan(3)?;
            let preferences = SourcePreferences::with_enabled_sources(&[
                SourceId::InternetArchiveItems,
                SourceId::EdgeEmu,
            ]);
            let loaded = LoadedListings {
                listings: vec![ListedScope::InternetArchive(ItemListing {
                    item_id: "owned-fixture".into(),
                    files: vec![ListedFile {
                        path: "row-1.bin".into(),
                        size: Some(3),
                        md5: None,
                        sha1: None,
                        crc32: None,
                    }],
                })],
                order: vec![MatchRoute::Listing, MatchRoute::EdgeEmu],
                ..LoadedListings::default()
            };
            let mut progress = Vec::new();
            let mut on_progress = |event| progress.push(event);
            let mut calls = 0;
            let mut pass = CatalogPass::new(
                |_, _, _, _| panic!("MiNERVA is disabled"),
                |_: &str,
                 _: &str,
                 before: &mut dyn FnMut(DiscoverySourcePhase) -> io::Result<()>| {
                    calls += 1;
                    if let Some(kind) = case.error {
                        if calls == 1 {
                            before(DiscoverySourcePhase::Lookup)?;
                        }
                        // Subsequent attempts reuse the same cached source failure.
                        Err(kind.into())
                    } else {
                        Ok(None)
                    }
                },
            );
            let stopped = AtomicBool::new(false);
            pass.control = Some(DiscoveryControl {
                stopped: &stopped,
                on_progress: &mut on_progress,
            });
            let mut notes = Vec::new();
            review_loaded(
                &mut plan,
                &preferences,
                &loaded,
                true,
                &mut |_, note| notes.push(note),
                &mut io::sink(),
                &mut pass,
            )?;
            let rows = pass.rows;
            assert_eq!(
                pass.diagnostics,
                [DiscoveryDiagnostic {
                    source: SourceId::EdgeEmu,
                    problem: case.problem
                }],
                "{}",
                case.name
            );
            drop(pass);
            assert_eq!(calls, case.lookup_calls, "{}", case.name);
            assert_eq!(
                rows,
                DiscoveryRowCounts {
                    completed: 3,
                    total: 3,
                    candidates: 1,
                    unchecked: 2
                },
                "{}",
                case.name
            );
            assert!(
                matches!(notes[0], SearchNote::Candidate(_)),
                "{}",
                case.name
            );
            for note in &notes[1..] {
                assert!(
                    if case.error.is_none() {
                        matches!(note, SearchNote::Deferred(_))
                    } else {
                        matches!(note, SearchNote::Unchecked(_))
                    },
                    "{}",
                    case.name
                );
            }
            assert_eq!(
                progress.last(),
                Some(&DiscoveryProgress::MatchingRows { rows }),
                "{}",
                case.name
            );
            assert_eq!(
                progress
                    .iter()
                    .filter(|event| matches!(event, DiscoveryProgress::WaitingForSource { .. }))
                    .count(),
                usize::from(case.error.is_some()),
                "{}",
                case.name
            );
        }
        Ok(())
    }

    #[test]
    fn stopping_from_a_wait_observer_prevents_the_request_and_keeps_the_row_unvisited()
    -> io::Result<()> {
        let mut plan = sample_plan(1)?;
        let preferences = SourcePreferences::with_enabled_sources(&[SourceId::MinervaTosec]);
        let loaded = LoadedListings {
            order: vec![MatchRoute::Minerva(SourceId::MinervaTosec, "tosec".into())],
            ..LoadedListings::default()
        };
        let stopped = AtomicBool::new(false);
        let mut progress = Vec::new();
        let mut on_progress = |event| {
            if matches!(event, DiscoveryProgress::WaitingForSource { .. }) {
                stopped.store(true, Ordering::Relaxed);
            }
            progress.push(event);
        };
        let mut pass = CatalogPass::new(
            |_: &str,
             _: &str,
             _: &str,
             before: &mut dyn FnMut(DiscoverySourcePhase) -> io::Result<()>| {
                before(DiscoverySourcePhase::Listing)?;
                panic!("the observer stopped before this network request");
            },
            unexpected_edge_emu,
        );
        pass.control = Some(DiscoveryControl {
            stopped: &stopped,
            on_progress: &mut on_progress,
        });
        let error = review_loaded(
            &mut plan,
            &preferences,
            &loaded,
            true,
            &mut |_, _| panic!("an unvisited row must not acquire an outcome"),
            &mut io::sink(),
            &mut pass,
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(
            pass.rows,
            DiscoveryRowCounts {
                total: 1,
                ..DiscoveryRowCounts::default()
            }
        );
        assert!(
            pass.diagnostics.is_empty(),
            "a stop request is not a source failure"
        );
        assert!(plan.sets()[0].roms[0].source.is_none());
        Ok(())
    }

    #[test]
    fn local_manifest_discovery_and_comparison_keep_transfer_data_out_of_plans() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let dat = directory.path().join("catalog.dat");
        let manifest_path = directory.path().join("private-catalog-path.json");
        let sha256 = "a".repeat(64);
        fs::write(
            &dat,
            format!(
                r#"<datafile><game name="Example"><rom name="sample.gb" size="4" sha256="{sha256}"/></game></datafile>"#
            ),
        )?;
        fs::write(
            &manifest_path,
            serde_json::to_vec(&serde_json::json!({
                "schema_version": 1,
                "id": "local-example",
                "files": [{
                    "id": "sample-v1",
                    "name": "renamed.gb",
                    "size": 4,
                    "sha256": sha256,
                    "url": "https://files.example.test/ephemeral-route?signature=example-secret"
                }]
            }))?,
        )?;
        let mut preferences =
            SourcePreferences::from_internet_archive_items(true, vec!["archive-item".into()])?;
        preferences.add_https_manifest(HttpsManifestScope {
            id: "local-example".into(),
            path: manifest_path.clone(),
            hosts: vec!["files.example.test".into()],
        })?;
        assert!(preferences.set_enabled(SourceId::CustomHttps, true));
        assert!(preferences.move_source(SourceId::CustomHttps, SourceId::InternetArchiveItems));
        let list_item = |id: &str| {
            assert_eq!(id, "archive-item");
            Ok(ItemListing {
                item_id: id.into(),
                files: vec![ListedFile {
                    path: "sample.gb".into(),
                    size: Some(4),
                    md5: None,
                    sha1: None,
                    crc32: None,
                }],
            })
        };
        let providers = || DiscoveryProviders {
            list_item,
            list_release: unexpected_release,
        };
        let mut plan = Plan::open_dat(&dat)?;
        let mut output = Vec::new();
        search_with_providers(
            &mut plan,
            &preferences,
            true,
            &mut |_| {},
            &mut output,
            &mut Vec::new(),
            providers(),
        )?;
        let portable = directory.path().join("portable.json");
        plan.save(&portable)?;
        let saved = Plan::open(&portable)?;
        let rom = &saved.sets()[0].roms[0];
        assert!(
            matches!(&rom.source, Some(ProviderLocator::HttpsManifest(asset))
            if asset.asset_id == "sample-v1" && asset.name == "renamed.gb")
        );
        assert_eq!(rom.evidence, Some(crate::discovery::Evidence::Sha256));

        let compared =
            crate::batch::compare(0, "Example", rom, &preferences, &mut output, providers())?;
        assert_eq!(compared.candidates.len(), 2);
        assert_eq!(compared.candidates[0].item_id, "local-example");
        assert_eq!(
            compared.candidates[0].manifest_asset_id(),
            Some("sample-v1")
        );
        assert_eq!(
            compared.candidates[0].local_transfer_host(),
            Some("files.example.test")
        );
        assert_eq!(
            compared.candidates[0].listing_sha256(),
            Some(sha256.as_str())
        );
        assert_eq!(compared.candidates[1].item_id, "archive-item");

        fs::remove_file(&manifest_path)?;
        let mut notes = Vec::new();
        search_with_providers(
            &mut plan,
            &preferences,
            true,
            &mut |note| notes.push(note),
            &mut output,
            &mut Vec::new(),
            providers(),
        )?;
        assert!(matches!(
            notes.as_slice(),
            [SearchNote::SavedSourceCheck(Err(SourceReview::Unavailable))]
        ));
        let output = String::from_utf8(output).unwrap();
        assert!(output.contains(r#"Custom HTTPS manifest "local-example" unavailable"#));
        assert!(
            output.contains(r#"Manifest asset "sample-v1", transfer host "files.example.test""#)
        );
        let serialized = fs::read_to_string(&portable)?;
        assert!(!serialized.contains("files.example.test"));
        for private in [
            "ephemeral-route",
            "example-secret",
            "private-catalog-path.json",
        ] {
            assert!(!serialized.contains(private));
            assert!(!output.contains(private));
        }
        Ok(())
    }

    #[test]
    fn ranked_edge_emu_requires_review_and_falls_back_after_a_rate_limit() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let dat = directory.path().join("batch.dat");
        fs::write(
            &dat,
            r#"<datafile><game name="Sample">
            <rom name="first.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/>
            <rom name="second.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/>
            <rom name="third.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/>
            </game></datafile>"#,
        )?;
        let mut preferences =
            SourcePreferences::from_internet_archive_items(true, vec!["archive-item".into()])?;
        assert!(!preferences.is_enabled(SourceId::EdgeEmu));
        assert!(preferences.set_enabled(SourceId::EdgeEmu, true));
        assert!(preferences.move_source(SourceId::EdgeEmu, SourceId::InternetArchiveItems));
        let load = |preferences: &SourcePreferences| {
            load_listings(
                preferences,
                DiscoveryProviders {
                    list_item: |id: &str| {
                        Ok(ItemListing {
                            item_id: id.into(),
                            files: ["first.bin", "second.bin", "third.bin"]
                                .into_iter()
                                .map(|path| ListedFile {
                                    path: path.into(),
                                    size: Some(3),
                                    md5: None,
                                    sha1: None,
                                    crc32: None,
                                })
                                .collect(),
                        })
                    },
                    list_release: unexpected_release,
                },
                &mut io::sink(),
            )
        };
        let mut plan = Plan::open_dat(&dat)?;
        let mut checked = Vec::new();
        let mut notes = Vec::new();
        let mut output = Vec::new();
        review_loaded(
            &mut plan,
            &preferences,
            &load(&preferences)?,
            true,
            &mut |_, note| notes.push(note),
            &mut output,
            &mut CatalogPass::new(
                |_, _, _, _| panic!("MiNERVA is disabled"),
                |set, rom, _| {
                    assert_eq!(set, "Sample");
                    checked.push(rom.to_owned());
                    if rom == "first.bin" {
                        return Ok(Some(vec![EdgeEmuCandidate {
                            system: "nintendo-gameboy".into(),
                            name: "Sample.zip".into(),
                        }]));
                    }
                    assert_eq!(rom, "second.bin");
                    Err(io::ErrorKind::WouldBlock.into())
                },
            ),
        )?;
        assert_eq!(checked, ["first.bin", "second.bin"]);
        assert!(matches!(&notes[0], SearchNote::EdgeEmu(candidates)
            if candidates[0].name == "Sample.zip"));
        let portable = directory.path().join("review.json");
        plan.save(&portable)?;
        let saved = Plan::open(&portable)?;
        let roms = &saved.sets()[0].roms;
        assert!(roms[0].source.is_none());
        assert!(
            roms[1..]
                .iter()
                .all(|rom| matches!(rom.source, Some(ProviderLocator::InternetArchive { .. })))
        );
        let output = String::from_utf8(output).unwrap();
        assert!(output.contains("1 rows have EdgeEmu candidates awaiting review"));
        assert_eq!(output.matches("EdgeEmu search failed").count(), 1);

        assert!(preferences.move_source(SourceId::InternetArchiveItems, SourceId::EdgeEmu));
        let mut plan = Plan::open_dat(&dat)?;
        review_loaded(
            &mut plan,
            &preferences,
            &load(&preferences)?,
            true,
            &mut |_, _| {},
            &mut io::sink(),
            &mut CatalogPass::new(
                |_, _, _, _| panic!("MiNERVA is disabled"),
                unexpected_edge_emu,
            ),
        )?;
        assert!(plan.sets()[0].roms.iter().all(|rom| rom.source.is_some()));
        Ok(())
    }

    #[test]
    fn batch_minerva_respects_mixed_priority_and_never_saves_unreviewed_torrents() -> io::Result<()>
    {
        let root = tempfile::tempdir()?;
        let dat = root.path().join("sample.dat");
        fs::write(
            &dat,
            r#"<datafile><game name="Sample">
            <rom name="first.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/>
            <rom name="second.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/>
            </game></datafile>"#,
        )?;
        let mut preferences =
            SourcePreferences::from_internet_archive_items(true, vec!["archive-item".into()])?;
        assert!(preferences.set_enabled(SourceId::MinervaTosec, true));
        let load = |preferences: &SourcePreferences| {
            load_listings(
                preferences,
                DiscoveryProviders {
                    list_item: |item: &str| {
                        Ok(ItemListing {
                            item_id: item.into(),
                            files: ["first.bin", "second.bin"]
                                .into_iter()
                                .map(|name| ListedFile {
                                    path: name.into(),
                                    size: Some(3),
                                    md5: None,
                                    sha1: None,
                                    crc32: None,
                                })
                                .collect(),
                        })
                    },
                    list_release: unexpected_release,
                },
                &mut io::sink(),
            )
        };
        let mut plan = Plan::open_dat(&dat)?;
        let mut requested = Vec::new();
        let mut notes = Vec::new();
        let mut output = Vec::new();
        review_loaded(
            &mut plan,
            &preferences,
            &load(&preferences)?,
            true,
            &mut |_, note| notes.push(note),
            &mut output,
            &mut CatalogPass::new(
                |rom, set, scope, _| {
                    assert_eq!((set, scope), ("Sample", "tosec"));
                    requested.push(rom.to_owned());
                    if rom == "second.bin" {
                        return Ok(None);
                    }
                    Ok(Some(minerva::SearchResults {
                        candidates: vec![minerva::Candidate {
                            path: "./TOSEC/Demo/first.zip".into(),
                            info_hash: "0123456789abcdef0123456789abcdef01234567".into(),
                            file_index: Some(8),
                            id: 11,
                            origin: minerva::CandidateOrigin::Targeted,
                        }],
                        truncated: true,
                    }))
                },
                unexpected_edge_emu,
            ),
        )?;
        assert_eq!(requested, ["first.bin", "second.bin"]);
        assert!(matches!(&notes[0], SearchNote::Minerva(listing)
            if listing.candidates[0].file_index == Some(8)
                && listing.scope == "tosec"
                && listing.truncated
                && listing.review_reason == Some(MINERVA_INCOMPLETE_REVIEW)));
        assert!(matches!(notes[1], SearchNote::Candidate(_)));
        assert!(plan.sets()[0].roms[0].source.is_none());
        assert!(matches!(
            plan.sets()[0].roms[1].source,
            Some(ProviderLocator::InternetArchive { .. })
        ));
        let portable = root.path().join("review.json");
        plan.save(&portable)?;
        assert!(Plan::open(&portable)?.sets()[0].roms[0].source.is_none());
        let output = String::from_utf8(output).unwrap();
        assert!(output.contains("11:0123456789abcdef0123456789abcdef01234567:8"));
        assert!(output.contains("request, time, or comparison limit"));

        assert!(preferences.move_source(SourceId::InternetArchiveItems, SourceId::MinervaTosec));
        let mut plan = Plan::open_dat(&dat)?;
        review_loaded(
            &mut plan,
            &preferences,
            &load(&preferences)?,
            true,
            &mut |_, _| {},
            &mut io::sink(),
            &mut CatalogPass::new(
                |_, _, _, _| {
                    panic!("The higher priority archive has exact candidates for both rows")
                },
                unexpected_edge_emu,
            ),
        )?;
        assert!(plan.sets()[0].roms.iter().all(|rom| rom.source.is_some()));
        Ok(())
    }

    #[test]
    fn github_rate_limit_skips_later_releases_and_keeps_archive_available() -> io::Result<()> {
        let mut preferences =
            SourcePreferences::from_internet_archive_items(true, vec!["archive-item".into()])?;
        let first = GithubReleaseScope::parse("owner/game@v1")?;
        let skipped = GithubReleaseScope::parse("owner/game@v2")?;
        preferences.add_github_release(first.clone())?;
        preferences.add_github_release(skipped.clone())?;
        assert!(preferences.set_enabled(SourceId::GithubReleases, true));
        assert!(preferences.move_source(SourceId::GithubReleases, SourceId::InternetArchiveItems));
        let mut output = Vec::new();
        let loaded = load_listings(
            &preferences,
            DiscoveryProviders {
                list_item: |item: &str| {
                    Ok(ItemListing {
                        item_id: item.into(),
                        files: Vec::new(),
                    })
                },
                list_release: |scope: &GithubReleaseScope| {
                    assert_eq!(scope, &first);
                    Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "GitHub rate limit",
                    ))
                },
            },
            &mut output,
        )?;
        loaded.write_unavailable(&mut output)?;
        assert!(matches!(
            loaded.listings.as_slice(),
            [ListedScope::InternetArchive(_)]
        ));
        assert!(
            matches!(loaded.unavailable.as_slice(), [(_, _), (UnavailableScope::GithubRelease(scope), error)]
            if scope == &skipped && SourceReview::from_listing_error(error.kind()) == SourceReview::CouldNotCheck)
        );
        assert!(String::from_utf8_lossy(&output).contains("Skipped after a GitHub rate limit"));
        Ok(())
    }

    #[test]
    fn ordered_search_skips_unavailable_scopes_but_preserves_the_first_tie() -> io::Result<()> {
        use std::cell::RefCell;

        let directory = tempfile::tempdir()?;
        let dat = directory.path().join("catalog.dat");
        let digest = "a".repeat(64);
        let tied_digest = "b".repeat(64);
        let fallback_digest = "c".repeat(64);
        fs::write(
            &dat,
            format!(
                r#"<datafile><game name="Sample">
            <rom name="sample.gb" size="4" sha256="{digest}"/>
            <rom name="tied.gb" size="8" sha256="{tied_digest}"/>
            <rom name="fallback.gb" size="12" sha256="{fallback_digest}"/>
        </game></datafile>"#
            ),
        )?;
        let mut preferences =
            SourcePreferences::from_internet_archive_items(true, vec!["archive-item".into()])?;
        let unavailable = GithubReleaseScope::parse("owner/game@missing")?;
        let reachable = GithubReleaseScope::parse("owner/game@v1")?;
        preferences.add_github_release(unavailable.clone())?;
        preferences.add_github_release(reachable.clone())?;
        assert!(preferences.set_enabled(SourceId::GithubReleases, true));
        assert!(preferences.move_source(SourceId::GithubReleases, SourceId::InternetArchiveItems));
        let requested = RefCell::new(Vec::new());
        let mut plan = Plan::open_dat(&dat)?;
        let mut notes = Vec::new();
        let mut output = Vec::new();
        search_with_providers(
            &mut plan,
            &preferences,
            true,
            &mut |note| notes.push(note),
            &mut output,
            &mut Vec::new(),
            DiscoveryProviders {
                list_item: |item: &str| {
                    requested.borrow_mut().push(item.to_owned());
                    Ok(ItemListing {
                        item_id: item.into(),
                        files: [("sample.gb", 4), ("tied.gb", 8), ("fallback.gb", 12)]
                            .into_iter()
                            .map(|(path, size)| ListedFile {
                                path: path.into(),
                                size: Some(size),
                                md5: None,
                                sha1: None,
                                crc32: None,
                            })
                            .collect(),
                    })
                },
                list_release: |scope: &GithubReleaseScope| {
                    requested.borrow_mut().push(scope.to_string());
                    if *scope == unavailable {
                        return Err(io::ErrorKind::NotFound.into());
                    }
                    Ok(GithubReleaseListing {
                        scope: scope.clone(),
                        release_id: 40,
                        assets: [
                            (1, "renamed.gb", 4, digest.clone()),
                            (2, "tied.gb", 8, tied_digest.clone()),
                            (3, "other.gb", 8, tied_digest.clone()),
                            (4, "fallback.gb", 12, "d".repeat(64)),
                        ]
                        .into_iter()
                        .map(|(asset_id, name, size, sha256)| GithubReleaseAsset {
                            scope: scope.clone(),
                            release_id: 40,
                            asset_id,
                            name: name.into(),
                            size,
                            sha256: Some(sha256),
                        })
                        .collect(),
                    })
                },
            },
        )?;
        assert_eq!(
            requested.into_inner(),
            ["owner/game@missing", "owner/game@v1", "archive-item"]
        );
        let roms = &plan.sets()[0].roms;
        assert!(
            matches!(&roms[0].source, Some(ProviderLocator::GithubRelease(asset)) if asset.asset_id == 1 && asset.scope == reachable)
        );
        assert!(roms[1].source.is_none());
        assert!(
            matches!(&roms[2].source, Some(ProviderLocator::InternetArchive { item_id, .. }) if item_id == "archive-item")
        );
        assert!(
            matches!(notes.as_slice(), [SearchNote::Candidate("listing SHA-256 matches"), SearchNote::Ambiguous(ambiguity), SearchNote::Candidate(_)] if ambiguity.provider == "GitHub Releases" && ambiguity.total == 2)
        );
        assert!(
            String::from_utf8_lossy(&output)
                .contains(r#"GitHub release "owner/game@missing" unavailable"#)
        );
        Ok(())
    }

    #[test]
    fn closing_review_output_does_not_report_an_unsaved_plan_as_success() -> io::Result<()> {
        struct ClosedOutput;

        impl Write for ClosedOutput {
            fn write(&mut self, _bytes: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let directory = tempfile::tempdir()?;
        let dat = directory.path().join("catalog.dat");
        fs::write(&dat, "<datafile/>")?;
        let sources = directory.path().join("sources.json");
        fs::write(
            &sources,
            br#"{"internet_archive":{"enabled":false,"items":[]}}"#,
        )?;
        let destination = directory.path().join("candidate.json");
        let error = run(
            Plan::open_dat(&dat)?,
            &sources,
            Some(&destination),
            &mut ClosedOutput,
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert!(!destination.exists());
        Ok(())
    }

    #[test]
    fn selected_listings_search_every_requested_row_and_keep_fixdat_subset() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let preferences = SourcePreferences::from_internet_archive_items(
            true,
            vec!["public-test-item".to_owned(), "unavailable-item".to_owned()],
        )?;
        let mut output = Vec::new();
        let loaded = load_listings(
            &preferences,
            DiscoveryProviders {
                list_item: |item_id: &str| {
                    if item_id == "unavailable-item" {
                        return Err(io::Error::new(
                            io::ErrorKind::PermissionDenied,
                            "restricted",
                        ));
                    }
                    let mut names: Vec<_> =
                        (0..129).map(|index| format!("test-{index}.bin")).collect();
                    names.push("another-folder/test-128.bin".to_owned());
                    Ok(ItemListing {
                        item_id: item_id.to_owned(),
                        files: names
                            .into_iter()
                            .map(|path| ListedFile {
                                path,
                                size: Some(8),
                                md5: None,
                                sha1: None,
                                crc32: None,
                            })
                            .collect(),
                    })
                },
                list_release: unexpected_release,
            },
            &mut output,
        )?;
        let rows = (0..130)
            .map(|index| format!(r#"<rom name="test-{index}.bin" size="8" md5="{index:032x}"/>"#))
            .collect::<Vec<_>>();
        for (tag, request, expected_matches) in [
            ("Full", rows.join(""), 128),
            ("FixDAT", rows[127..].join(""), 1),
        ] {
            let dat = directory.path().join(format!("{tag}.dat"));
            fs::write(
                &dat,
                format!(
                    r#"<datafile><header><name>{tag}</name></header><game name="example">{request}</game></datafile>"#
                ),
            )?;
            let mut plan = Plan::open_dat(&dat)?;
            let count = plan.sets()[0].roms.len();
            assert!(plan.sets()[0].roms.iter().all(|rom| rom.source.is_none()));
            let mut notes = Vec::new();
            output.clear();
            review_loaded(
                &mut plan,
                &preferences,
                &loaded,
                true,
                &mut |_, note| notes.push(note),
                &mut output,
                &mut CatalogPass::new(
                    |_, _, _, _| panic!("No MiNERVA scope was enabled"),
                    unexpected_edge_emu,
                ),
            )?;
            assert_eq!(count, if tag == "Full" { 130 } else { 3 });
            assert_eq!(notes.len(), count);
            let SearchNote::Ambiguous(ambiguity) = &notes[count - 2] else {
                panic!("Expected unresolved ambiguity");
            };
            assert_eq!(ambiguity.item_id, "public-test-item");
            assert_eq!(ambiguity.total, 2);
            assert_eq!(
                ambiguity.examples,
                ["test-128.bin", "another-folder/test-128.bin"]
            );
            assert!(
                matches!(notes[count - 1], SearchNote::Unchecked(reason) if reason.contains("Retry unavailable scopes"))
            );
            let roms = &plan.sets()[0].roms;
            assert_eq!(
                roms.iter().filter(|rom| rom.source.is_some()).count(),
                expected_matches
            );
            assert_eq!(
                roms[0].name,
                if tag == "Full" {
                    "test-0.bin"
                } else {
                    "test-127.bin"
                }
            );
            assert!(roms[count - 2..].iter().all(|rom| rom.source.is_none()));
            let report = String::from_utf8(output.clone()).unwrap();
            assert!(report.contains(&format!("Processed {count}/{count} ROM rows")));
            assert!(report.contains(r#"Item "unavailable-item" unavailable"#));
        }
        Ok(())
    }

    #[test]
    fn new_search_uses_reopened_priority_and_keeps_saved_locators() -> io::Result<()> {
        use crate::sources::SourceId;

        let directory = tempfile::tempdir()?;
        let dat = directory.path().join("catalog.dat");
        fs::write(
            &dat,
            r#"<datafile><game name="Sample"><rom name="sample.bin" size="4" md5="0123456789abcdef0123456789abcdef"/></game></datafile>"#,
        )?;
        let preferences_path = directory.path().join("sources.json");
        let mut preferences = SourcePreferences::from_internet_archive_items(
            true,
            vec!["first-item".into(), "second-item".into()],
        )?;
        preferences.save(&preferences_path, None)?;

        let mut requested = Vec::new();
        let mut search = |plan: &mut Plan, preferences: &SourcePreferences| {
            requested.clear();
            search_with_listings(
                plan,
                preferences,
                true,
                &mut |_| {},
                &mut Vec::new(),
                |item| {
                    requested.push(item.to_owned());
                    Ok(ItemListing {
                        item_id: item.to_owned(),
                        files: vec![ListedFile {
                            path: "Exact Folder/Sample.bin".into(),
                            size: Some(4),
                            md5: Some("0123456789abcdef0123456789abcdef".into()),
                            sha1: None,
                            crc32: None,
                        }],
                    })
                },
            )?;
            Ok::<_, io::Error>(requested.clone())
        };

        let mut original = Plan::open_dat(&dat)?;
        assert_eq!(
            search(&mut original, &preferences)?,
            ["first-item", "second-item"]
        );
        let plan_path = directory.path().join("reviewed.json");
        original.save(&plan_path)?;
        let saved = fs::read(&plan_path)?;
        let original_source = original.sets()[0].roms[0].source.as_ref().unwrap();
        assert!(
            matches!(original_source, ProviderLocator::InternetArchive { item_id, file_path, .. }
            if item_id == "first-item" && file_path == "Exact Folder/Sample.bin")
        );
        assert!(!String::from_utf8_lossy(&saved).contains("second-item"));

        let baseline = preferences.clone();
        assert!(preferences.move_internet_archive_item("second-item", 0));
        preferences.save(&preferences_path, Some(&baseline))?;
        let mut reopened = SourcePreferences::open(&preferences_path)?;
        let mut fresh = Plan::open_dat(&dat)?;
        assert_eq!(
            search(&mut fresh, &reopened)?,
            ["second-item", "first-item"]
        );
        assert!(matches!(fresh.sets()[0].roms[0].source.as_ref(),
            Some(ProviderLocator::InternetArchive { item_id, .. }) if item_id == "second-item"));

        assert!(reopened.set_enabled(SourceId::InternetArchiveItems, false));
        let mut imported = Plan::open(&plan_path)?;
        assert!(search(&mut imported, &reopened)?.is_empty());
        assert_eq!(
            imported.sets()[0].roms[0].source.as_ref(),
            Some(original_source)
        );
        assert_eq!(fs::read(&plan_path)?, saved);
        let mut disabled = Plan::open_dat(&dat)?;
        assert!(search(&mut disabled, &reopened)?.is_empty());
        assert!(disabled.sets()[0].roms[0].source.is_none());
        Ok(())
    }

    #[test]
    fn search_reports_known_saved_source_issues_without_replacing_the_locator() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let dat = directory.path().join("catalog.dat");
        fs::write(
            &dat,
            r#"<datafile><game name="Sample"><rom name="changed.bin"/><rom name="missing.bin"/><rom name="restricted.bin"/></game></datafile>"#,
        )?;
        let mut plan = Plan::open_dat(&dat)?;
        for (rom, item) in plan.sets_mut()[0].roms.iter_mut().zip([
            "public-item",
            "public-item",
            "restricted-item",
        ]) {
            rom.source = Some(ProviderLocator::InternetArchive {
                item_id: item.into(),
                file_path: format!("Exact Folder/{}", rom.name),
                file_size: Some(4),
                file_md5: Some("0123456789abcdef0123456789abcdef".into()),
            });
        }
        let saved = directory.path().join("reviewed.json");
        plan.save(&saved)?;

        let preferences = SourcePreferences::from_internet_archive_items(
            true,
            vec!["public-item".into(), "restricted-item".into()],
        )?;
        let mut notes = Vec::new();
        search_with_listings(
            &mut plan,
            &preferences,
            true,
            &mut |note| notes.push(note),
            &mut Vec::new(),
            |item_id| {
                if item_id == "restricted-item" {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                Ok(ItemListing {
                    item_id: item_id.into(),
                    files: vec![ListedFile {
                        path: "Exact Folder/changed.bin".into(),
                        size: Some(9),
                        md5: Some("0123456789abcdef0123456789abcdef".into()),
                        sha1: None,
                        crc32: None,
                    }],
                })
            },
        )?;
        assert!(matches!(
            notes.as_slice(),
            [
                SearchNote::SavedSourceCheck(Err(SourceReview::Changed)),
                SearchNote::SavedSourceCheck(Err(SourceReview::Unavailable)),
                SearchNote::SavedSourceCheck(Err(SourceReview::NeedsAccess)),
            ]
        ));
        assert_eq!(plan, Plan::open(&saved)?);
        Ok(())
    }

    #[test]
    fn remaining_row_masks_advance_a_bounded_provider_through_every_tranche() -> io::Result<()> {
        let mut plan = sample_plan(3)?;
        let preferences = SourcePreferences::with_enabled_sources(&[SourceId::EdgeEmu]);
        let loaded = LoadedListings {
            order: vec![MatchRoute::EdgeEmu],
            ..LoadedListings::default()
        };
        let mut notes = vec![SearchNote::Unchecked("Not searched"); 3];
        let mut lookups = Vec::new();
        for completed in 0..3 {
            let mut budget = 1;
            let mut pass = CatalogPass::new(
                |_, _, _, _| panic!("MiNERVA is disabled"),
                |_: &str, name: &str, _: &mut dyn FnMut(DiscoverySourcePhase) -> io::Result<()>| {
                    if budget == 0 {
                        return Ok(None);
                    }
                    budget -= 1;
                    lookups.push(name.to_owned());
                    Ok(Some(Vec::new()))
                },
            );
            pass.selected_rows = Some(
                notes
                    .iter()
                    .map(|note| matches!(note, SearchNote::Unchecked(_) | SearchNote::Deferred(_)))
                    .collect(),
            );
            review_loaded(
                &mut plan,
                &preferences,
                &loaded,
                true,
                &mut |row, note| notes[row] = note,
                &mut io::sink(),
                &mut pass,
            )?;
            assert_eq!(pass.rows.total, 3 - completed);
            assert_eq!(pass.rows.completed, 3 - completed);
            assert!(
                notes[..=completed]
                    .iter()
                    .all(|note| matches!(note, SearchNote::NoMatch(_)))
            );
            assert!(
                notes[completed + 1..]
                    .iter()
                    .all(|note| matches!(note, SearchNote::Deferred(_)))
            );
        }
        assert_eq!(lookups, ["row-1.bin", "row-2.bin", "row-3.bin"]);
        assert!(
            plan.sets()
                .iter()
                .flat_map(|set| &set.roms)
                .all(|rom| rom.source.is_none())
        );
        Ok(())
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires two complete DATs and a public GitHub release with real assets"]
fn live_shared_release_listing() -> Result<(), Box<dyn std::error::Error>> {
    use crate::application::Session;

    let release = GithubReleaseScope::parse(&std::env::var("FETCHER_PUBLIC_RELEASE")?)?;
    let mut preferences = SourcePreferences::with_enabled_sources(&[SourceId::GithubReleases]);
    preferences.add_github_release(release)?;
    let mut cache = DiscoveryCache::default();
    let mut requests = 0;
    for (name, expected) in [
        ("FETCHER_FIRST_DAT", 1),
        ("FETCHER_SECOND_DAT", 1),
        ("FETCHER_FIRST_DAT", 2),
    ] {
        if expected == 2 {
            // Change a toggle without introducing an additional provider request.
            preferences.set_enabled(SourceId::BitTorrentMagnet, true);
        }
        let path = std::env::var(name)?;
        let mut session = Session::open_dat(Path::new(&path))?;
        session.search_remaining_with_cache(
            &preferences,
            &mut io::sink(),
            DiscoveryControl {
                stopped: &AtomicBool::new(false),
                on_progress: &mut |event| {
                    if matches!(
                        event,
                        DiscoveryProgress::WaitingForSource {
                            source: SourceId::GithubReleases,
                            phase: DiscoverySourcePhase::Listing,
                            ..
                        }
                    ) {
                        requests += 1;
                    }
                },
            },
            &mut cache,
        )?;
        let status = session.source_readiness(&preferences);
        eprintln!("{status:?}");
        assert_eq!(status.remaining_discovery(), 0);
        assert_eq!(requests, expected);
        let (saved, listings) = cache.configured.as_ref().ok_or("No listing snapshot")?;
        assert_eq!(saved, &preferences);
        assert!(matches!(listings.listings.as_slice(),
            [ListedScope::GithubRelease(listing)] if !listing.assets.is_empty()));
    }
    Ok(())
}
