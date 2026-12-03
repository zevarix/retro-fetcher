use std::io::{self, Write};
use std::path::Path;

use crate::discovery::{CatalogMatches, ListedCandidate, ListedScope, Match};
use crate::github_releases::{GithubReleaseListing, GithubReleaseScope, GithubReleases};
use crate::internet_archive::{InternetArchive, ItemListing};
use crate::plan::{Plan, ProviderLocator, Rom};
use crate::sources::{DiscoveryCapability, SourcePreferences, SourceReview, SourceScope};
use crate::{path_error, safe_diagnostic};

pub(crate) const MAX_LISTED_FILES: usize = 100_000;
pub(crate) const MAX_CANDIDATE_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const AMBIGUOUS_REVIEW: &str = "Multiple equally ranked candidates. Compare the candidates or choose a different source scope.";

/// Listing evidence retained for an unresolved match in desktop review.
pub struct ItemAmbiguity {
    pub provider: &'static str,
    pub item_id: String,
    pub total: usize,
    pub examples: Vec<String>,
}

pub(crate) enum SearchNote {
    Candidate(&'static str),
    Review(&'static str),
    SavedSourceCheck(Result<(), SourceReview>),
    Ambiguous(Box<ItemAmbiguity>),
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
    let scoped = SourcePreferences::from_internet_archive_items(true, items)?;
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
    providers: DiscoveryProviders<
        impl FnMut(&str) -> io::Result<ItemListing>,
        impl FnMut(&GithubReleaseScope) -> io::Result<GithubReleaseListing>,
    >,
) -> io::Result<()> {
    let loaded = load_listings(preferences, providers, output)?;
    if save_candidates {
        plan.upgrade();
    }
    review_candidates(plan, preferences, &loaded, save_candidates, record, output)?;
    output.flush()?;
    if !loaded.unavailable.is_empty() && loaded.listings.is_empty() {
        return Err(invalid_data(
            "No selected source scope could be read. Retry or choose another public source scope.",
        ));
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct LoadedListings {
    pub(crate) listings: Vec<ListedScope>,
    unavailable: Vec<(UnavailableScope, io::Error)>,
}

enum UnavailableScope {
    InternetArchive(String),
    GithubRelease(GithubReleaseScope),
}

pub(crate) fn load_listings(
    preferences: &SourcePreferences,
    mut providers: DiscoveryProviders<
        impl FnMut(&str) -> io::Result<ItemListing>,
        impl FnMut(&GithubReleaseScope) -> io::Result<GithubReleaseListing>,
    >,
    output: &mut impl Write,
) -> io::Result<LoadedListings> {
    let mut loaded = LoadedListings::default();
    let mut files_left = MAX_LISTED_FILES;
    // Preserve source priority, then scope priority within the source.
    for (capability, scope) in preferences.discovery_routes() {
        match (capability, scope) {
            (
                DiscoveryCapability::InternetArchiveItems,
                SourceScope::InternetArchiveItems(items),
            ) => {
                for (index, item) in items.iter().enumerate() {
                    writeln!(
                        output,
                        "Reading Internet Archive item {}/{} {item:?}",
                        index + 1,
                        items.len(),
                    )?;
                    output.flush()?;
                    match (providers.list_item)(item) {
                        Ok(listing) => {
                            charge_listed_files(&mut files_left, listing.files.len())?;
                            loaded.listings.push(ListedScope::InternetArchive(listing));
                        }
                        Err(error) => loaded
                            .unavailable
                            .push((UnavailableScope::InternetArchive(item.clone()), error)),
                    }
                }
            }
            (DiscoveryCapability::GithubReleases, SourceScope::GithubReleases(releases)) => {
                let mut rate_limited = false;
                for (index, release) in releases.iter().enumerate() {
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
                    match (providers.list_release)(release) {
                        Ok(listing) => {
                            charge_listed_files(&mut files_left, listing.assets.len())?;
                            loaded.listings.push(ListedScope::GithubRelease(listing));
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
            _ => {
                return Err(invalid_data(
                    "The configured scope is incompatible with the discovery provider",
                ));
            }
        }
    }
    if loaded.listings.is_empty() && loaded.unavailable.is_empty() {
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
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct ReviewCounts {
    proposed: usize,
    retained: usize,
    unresolved: usize,
    needs_review: usize,
}

fn review_candidates(
    plan: &mut Plan,
    preferences: &SourcePreferences,
    loaded: &LoadedListings,
    save_candidates: bool,
    record: &mut impl FnMut(SearchNote),
    output: &mut impl Write,
) -> io::Result<()> {
    let mut matches = CatalogMatches::new(&loaded.listings);
    let mut counts = ReviewCounts::default();
    let mut candidate_bytes_left = MAX_CANDIDATE_BYTES;
    writeln!(output, "DAT SHA-256 {}", plan.catalog().sha256)?;
    let total: usize = plan.sets().iter().map(|set| set.roms.len()).sum();
    let mut checked = 0;
    for set in plan.sets_mut() {
        writeln!(output, "\nSet {:?}", set.name)?;
        for rom in &mut set.roms {
            if checked % 100 == 0 {
                writeln!(output, "Matching ROM rows {checked}/{total}")?;
                output.flush()?;
            }
            checked += 1;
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
                let rom_issue = rom.review_reason();
                if let Some(check) =
                    source_check.filter(|check| *check != Err(SourceReview::Disabled))
                {
                    record(SearchNote::SavedSourceCheck(check));
                } else if let Some(reason) = rom_issue {
                    record(SearchNote::Review(reason));
                } else {
                    record(SearchNote::Candidate("Saved source retained"));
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
                record(SearchNote::Review(reason));
                writeln!(output, "    Source unresolved. Needs review — {reason}")?;
                continue;
            }
            match matches.find(&set.name, rom)? {
                Match::Candidate { file, evidence } => {
                    let scope = file.scope_label();
                    charge_candidate_bytes(&mut candidate_bytes_left, &scope, file)?;
                    counts.proposed += 1;
                    record(SearchNote::Candidate(evidence.label()));
                    writeln!(
                        output,
                        "    Candidate {} — {} scope {scope:?}, file {:?}",
                        evidence.label(),
                        file.provider_name(),
                        file.file_path(),
                    )?;
                    if save_candidates {
                        rom.source = Some(file.locator());
                        rom.evidence = Some(evidence);
                    }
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
                    }
                    writeln!(
                        output,
                        "    Compare the candidates or choose a different source scope."
                    )?;
                    record(SearchNote::Ambiguous(Box::new(ItemAmbiguity {
                        provider,
                        item_id: scope.into_owned(),
                        total,
                        examples: examples
                            .into_iter()
                            .map(|file| file.file_path().to_owned())
                            .collect(),
                    })));
                }
                Match::Review(reason) => {
                    counts.needs_review += 1;
                    record(SearchNote::Review(reason));
                    writeln!(output, "    Source unresolved. Needs review — {reason}")?;
                }
                Match::Unresolved => {
                    counts.unresolved += 1;
                    let reason = if loaded.listings.is_empty() && !loaded.unavailable.is_empty() {
                        "Selected source scopes are unavailable. Retry or choose another public source scope."
                    } else if !loaded.unavailable.is_empty() {
                        "No candidate in the available listings. Retry unavailable scopes or choose another source scope."
                    } else {
                        "No compatible source in the current listings. Choose another source scope."
                    };
                    record(SearchNote::Review(reason));
                    writeln!(output, "    Source unresolved. {reason}")?;
                }
            }
        }
    }
    loaded.write_unavailable(output)?;
    writeln!(
        output,
        "\nChecked {checked}/{total} ROM rows. {} new candidates, {} retained selections, {} unresolved without candidates, {} rows need review",
        counts.proposed, counts.retained, counts.unresolved, counts.needs_review
    )
}

pub(crate) fn charge_candidate_bytes(
    remaining: &mut usize,
    scope: &str,
    file: ListedCandidate<'_>,
) -> io::Result<()> {
    // The same locator can be proposed for many ROMs, even within one set.
    let bytes = scope.len() + file.file_path().len() + file.digest().map_or(0, str::len);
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
    use std::fs;

    use crate::github_releases::GithubReleaseAsset;
    use crate::internet_archive::ListedFile;
    use crate::sources::SourceId;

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
            review_candidates(
                &mut plan,
                &preferences,
                &loaded,
                true,
                &mut |note| notes.push(note),
                &mut output,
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
                matches!(notes[count - 1], SearchNote::Review(reason) if reason.contains("Retry unavailable scopes"))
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
            assert!(report.contains(&format!("Checked {count}/{count} ROM rows")));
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
}
