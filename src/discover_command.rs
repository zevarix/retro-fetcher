use std::collections::HashMap;
use std::io::{self, Write};
use std::path::Path;

use crate::discovery::{CatalogMatches, Match};
use crate::internet_archive::{InternetArchive, ItemListing, ListedFile};
use crate::plan::{Plan, ProviderLocator};
use crate::sources::{DiscoveryCapability, SourcePreferences, SourceReview, SourceScope};
use crate::{path_error, safe_diagnostic};

pub(crate) const MAX_LISTED_FILES: usize = 100_000;
pub(crate) const MAX_CANDIDATE_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const AMBIGUOUS_REVIEW: &str =
    "Multiple equally ranked candidates. Review the item listing or choose a different item.";

/// Listing evidence retained for an unresolved match in desktop review.
pub struct ItemAmbiguity {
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
    search_with_listings(plan, preferences, save_candidates, record, output, |id| {
        archive.list_item(id)
    })
}

pub(crate) fn search_with_listings(
    plan: &mut Plan,
    preferences: &SourcePreferences,
    save_candidates: bool,
    record: &mut impl FnMut(SearchNote),
    output: &mut impl Write,
    list_item: impl FnMut(&str) -> io::Result<ItemListing>,
) -> io::Result<()> {
    let loaded = load_listings(preferences, list_item, output)?;
    if save_candidates {
        plan.upgrade();
    }
    review_candidates(plan, preferences, &loaded, save_candidates, record, output)?;
    output.flush()?;
    if !loaded.unavailable.is_empty() && loaded.listings.is_empty() {
        return Err(invalid_data(
            "No selected source scope could be read. Retry or choose another public item.",
        ));
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct LoadedListings {
    pub(crate) listings: Vec<ItemListing>,
    pub(crate) unavailable: Vec<(String, io::Error)>,
}

pub(crate) fn load_listings(
    preferences: &SourcePreferences,
    mut list_item: impl FnMut(&str) -> io::Result<ItemListing>,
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
                    match list_item(item) {
                        Ok(listing) => {
                            files_left = files_left.checked_sub(listing.files.len()).ok_or_else(|| {
                                invalid_data(format!(
                                    "Selected items exceed {MAX_LISTED_FILES} listed files. Choose fewer items."
                                ))
                            })?;
                            loaded.listings.push(listing);
                        }
                        Err(error) => loaded.unavailable.push((item.clone(), error)),
                    }
                }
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
    let mut listed_files = HashMap::new();
    for item in &loaded.listings {
        for file in &item.files {
            listed_files.insert((item.item_id.as_str(), file.path.as_str()), file);
        }
    }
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
                let ProviderLocator::InternetArchive {
                    item_id, file_path, ..
                } = source;
                counts.retained += 1;
                writeln!(
                    output,
                    "    Retained Internet Archive item {item_id:?}, file {file_path:?}"
                )?;
                let source_check =
                    selected_source_check(source, preferences, &listed_files, &loaded.unavailable);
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
                Match::Candidate {
                    item_id,
                    file,
                    evidence,
                } => {
                    charge_candidate_bytes(&mut candidate_bytes_left, item_id, file)?;
                    counts.proposed += 1;
                    record(SearchNote::Candidate(evidence.label()));
                    writeln!(
                        output,
                        "    Candidate {} — Internet Archive item {item_id:?}, file {:?}",
                        evidence.label(),
                        file.path
                    )?;
                    if save_candidates {
                        rom.source = Some(ProviderLocator::InternetArchive {
                            item_id: item_id.to_owned(),
                            file_path: file.path.clone(),
                            file_size: file.size,
                            file_md5: file.md5.clone(),
                        });
                        rom.evidence = Some(evidence);
                    }
                }
                Match::Ambiguous {
                    item_id,
                    evidence,
                    total,
                    examples,
                } => {
                    counts.needs_review += 1;
                    writeln!(
                        output,
                        "    Source unresolved. {total} equally ranked candidates for {} in item {item_id:?}",
                        evidence.label()
                    )?;
                    for file in &examples {
                        charge_candidate_bytes(&mut candidate_bytes_left, item_id, file)?;
                        writeln!(output, "      {:?}", file.path)?;
                    }
                    writeln!(
                        output,
                        "    Review the item listing or choose a different item."
                    )?;
                    record(SearchNote::Ambiguous(Box::new(ItemAmbiguity {
                        item_id: item_id.to_owned(),
                        total,
                        examples: examples.into_iter().map(|file| file.path.clone()).collect(),
                    })));
                }
                Match::Unresolved => {
                    counts.unresolved += 1;
                    let reason = if loaded.listings.is_empty() && !loaded.unavailable.is_empty() {
                        "Selected items are unavailable. Retry or choose another public item."
                    } else if !loaded.unavailable.is_empty() {
                        "No candidate in the available listings. Retry unavailable items or choose another item."
                    } else {
                        "No compatible source in the current listings. Choose another item."
                    };
                    record(SearchNote::Review(reason));
                    writeln!(output, "    Source unresolved. {reason}")?;
                }
            }
        }
    }
    for (item, error) in &loaded.unavailable {
        writeln!(
            output,
            "Item {item:?} unavailable. {}",
            safe_diagnostic(&error.to_string())
        )?;
    }
    writeln!(
        output,
        "\nChecked {checked}/{total} ROM rows. {} new candidates, {} retained selections, {} unresolved without candidates, {} rows need review",
        counts.proposed, counts.retained, counts.unresolved, counts.needs_review
    )
}

pub(crate) fn charge_candidate_bytes(
    remaining: &mut usize,
    item_id: &str,
    file: &ListedFile,
) -> io::Result<()> {
    // The same locator can be proposed for many ROMs, even within one set.
    let bytes = item_id.len() + file.path.len() + file.md5.as_ref().map_or(0, String::len);
    *remaining = remaining.checked_sub(bytes).ok_or_else(|| {
        invalid_data("Candidate locators exceed 16 MiB. Choose fewer items or split the DAT.")
    })?;
    Ok(())
}

fn selected_source_check(
    source: &ProviderLocator,
    preferences: &SourcePreferences,
    listed_files: &HashMap<(&str, &str), &ListedFile>,
    unavailable: &[(String, io::Error)],
) -> Option<Result<(), SourceReview>> {
    let ProviderLocator::InternetArchive {
        item_id, file_path, ..
    } = source;
    if !preferences.internet_archive_enabled() {
        return Some(Err(SourceReview::Disabled));
    }
    if !preferences.internet_archive_items().contains(item_id) {
        // Saved selections outside this search's scope are eligible for an exact check.
        return None;
    }
    if let Some((_, error)) = unavailable.iter().find(|(id, _)| id == item_id) {
        return Some(Err(SourceReview::from_listing_error(error.kind())));
    }
    let Some(file) = listed_files.get(&(item_id.as_str(), file_path.as_str())) else {
        return Some(Err(SourceReview::Unavailable));
    };
    if !source.matches_listing(file.size, file.md5.as_deref()) {
        return Some(Err(SourceReview::Changed));
    }
    Some(Ok(()))
}

fn invalid_data(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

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
            |item_id| {
                if item_id == "unavailable-item" {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "restricted",
                    ));
                }
                let mut names: Vec<_> = (0..129).map(|index| format!("test-{index}.bin")).collect();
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
                matches!(notes[count - 1], SearchNote::Review(reason) if reason.contains("Retry unavailable items"))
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
