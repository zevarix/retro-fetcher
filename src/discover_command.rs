use std::collections::{HashMap, HashSet};
use std::io::{self, Write};
use std::path::Path;

use crate::application::SourcePreferences;
use crate::discovery::{CatalogMatches, Match};
use crate::internet_archive::{InternetArchive, ItemListing, ListedFile};
use crate::plan::{Plan, ProviderLocator, validate_internet_archive_item_id};
use crate::{path_error, safe_diagnostic};

const MAX_ITEMS: usize = 16;
const MAX_LISTED_FILES: usize = 100_000;
const MAX_CANDIDATE_BYTES: usize = 16 * 1024 * 1024;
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
    Ambiguous(Box<ItemAmbiguity>),
}

pub(crate) fn validate_settings(items: &[String]) -> io::Result<()> {
    if items.len() > MAX_ITEMS {
        return Err(invalid_data(format!(
            "Choose up to {MAX_ITEMS} Internet Archive items"
        )));
    }
    let mut seen = HashSet::new();
    for item in items {
        validate_internet_archive_item_id(item)?;
        if !seen.insert(item) {
            return Err(invalid_data(format!(
                "Duplicate Internet Archive item {item:?}"
            )));
        }
    }
    Ok(())
}

pub(crate) fn run(
    plan: Plan,
    preferences_path: &Path,
    save_to: Option<&Path>,
    output: &mut impl Write,
) -> io::Result<()> {
    let preferences = SourcePreferences::open(preferences_path)
        .map_err(|error| path_error("read source preferences", preferences_path, error))?;
    run_items(
        plan,
        preferences.enabled,
        &preferences.items,
        save_to,
        output,
    )
}

pub(crate) fn run_items(
    mut plan: Plan,
    enabled: bool,
    items: &[String],
    save_to: Option<&Path>,
    output: &mut impl Write,
) -> io::Result<()> {
    let review = search(
        &mut plan,
        enabled,
        items,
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

pub(crate) fn search(
    plan: &mut Plan,
    enabled: bool,
    items: &[String],
    save_candidates: bool,
    record: &mut impl FnMut(SearchNote),
    output: &mut impl Write,
) -> io::Result<()> {
    validate_settings(items)?;
    let preferences = SourcePreferences {
        enabled,
        items: items.to_vec(),
    };
    let archive = InternetArchive::new();
    let loaded = load_listings(&preferences, |item| archive.list_item(item), output)?;
    review_candidates(plan, &preferences, &loaded, save_candidates, record, output)?;
    output.flush()?;
    if enabled && !items.is_empty() && loaded.listings.is_empty() {
        return Err(invalid_data(
            "No selected Internet Archive item could be read. Retry or choose another public item.",
        ));
    }
    Ok(())
}

#[derive(Default)]
struct LoadedListings {
    listings: Vec<ItemListing>,
    unavailable: Vec<(String, String)>,
}

fn load_listings(
    preferences: &SourcePreferences,
    list_item: impl Fn(&str) -> io::Result<ItemListing>,
    output: &mut impl Write,
) -> io::Result<LoadedListings> {
    if !preferences.enabled {
        writeln!(
            output,
            "Internet Archive is disabled in source preferences."
        )?;
        return Ok(LoadedListings::default());
    }
    if preferences.items.is_empty() {
        writeln!(
            output,
            "Choose Internet Archive items in source preferences to find candidates."
        )?;
        return Ok(LoadedListings::default());
    }

    let mut loaded = LoadedListings::default();
    let mut files_left = MAX_LISTED_FILES;
    let total = preferences.items.len();
    for (index, item) in preferences.items.iter().enumerate() {
        writeln!(
            output,
            "Reading Internet Archive item {}/{total} {item:?}",
            index + 1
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
            Err(error) => loaded.unavailable.push((item.clone(), error.to_string())),
        }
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
                let source_issue = selected_source_issue(source, preferences, &listed_files);
                let rom_issue = rom.review_reason();
                match source_issue.or(rom_issue) {
                    Some(reason) => record(SearchNote::Review(reason)),
                    None => record(SearchNote::Candidate("Saved source retained")),
                }
                if source_issue.is_some() || rom_issue.is_some() {
                    counts.needs_review += 1;
                }
                for reason in [source_issue, rom_issue].into_iter().flatten() {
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
            safe_diagnostic(error)
        )?;
    }
    writeln!(
        output,
        "\nChecked {checked}/{total} ROM rows. {} new candidates, {} retained selections, {} unresolved without candidates, {} rows need review",
        counts.proposed, counts.retained, counts.unresolved, counts.needs_review
    )
}

fn charge_candidate_bytes(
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

fn selected_source_issue(
    source: &ProviderLocator,
    preferences: &SourcePreferences,
    listed_files: &HashMap<(&str, &str), &ListedFile>,
) -> Option<&'static str> {
    let ProviderLocator::InternetArchive {
        item_id,
        file_path,
        file_size,
        file_md5,
    } = source;
    if !preferences.enabled {
        return Some("Internet Archive is disabled in source preferences");
    }
    if !preferences.items.contains(item_id) {
        return Some("the selected item is outside the current search scopes");
    }
    let Some(file) = listed_files.get(&(item_id.as_str(), file_path.as_str())) else {
        return Some("the selected file is unavailable in the current item listing");
    };
    if file_size.is_some_and(|expected| file.size != Some(expected))
        || file_md5.as_ref().is_some_and(|expected| {
            file.md5
                .as_ref()
                .is_none_or(|actual| !actual.eq_ignore_ascii_case(expected))
        })
    {
        return Some("the current listing does not confirm the selected file identity");
    }
    None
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
        let preferences = SourcePreferences {
            enabled: true,
            items: vec!["public-test-item".to_owned(), "unavailable-item".to_owned()],
        };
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
}
