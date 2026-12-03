use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

use serde::Deserialize;

use crate::discovery::{CatalogMatches, Match};
use crate::internet_archive::{InternetArchive, ItemListing, ListedFile};
use crate::plan::{Plan, ProviderLocator, validate_internet_archive_item_id};
use crate::{path_error, safe_diagnostic};

const MAX_PREFERENCES_BYTES: usize = 16 * 1024;
const MAX_ITEMS: usize = 16;
const MAX_LISTED_FILES: usize = 100_000;
const MAX_CANDIDATE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourcePreferences {
    internet_archive: ArchivePreferences,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArchivePreferences {
    enabled: bool,
    items: Vec<String>,
}

impl SourcePreferences {
    fn open(path: &Path) -> io::Result<Self> {
        if !path.metadata()?.is_file() {
            return Err(invalid_data("Choose a regular source preferences file"));
        }
        let mut json = Vec::new();
        File::open(path)?
            .take(MAX_PREFERENCES_BYTES as u64 + 1)
            .read_to_end(&mut json)?;
        if json.len() > MAX_PREFERENCES_BYTES {
            return Err(invalid_data("Source preferences may be up to 16 KiB"));
        }
        let preferences: Self = serde_json::from_slice(&json).map_err(io::Error::other)?;
        if preferences.internet_archive.items.len() > MAX_ITEMS {
            return Err(invalid_data(format!(
                "Choose up to {MAX_ITEMS} Internet Archive items"
            )));
        }
        let mut seen = HashSet::new();
        for item in &preferences.internet_archive.items {
            validate_internet_archive_item_id(item)?;
            if !seen.insert(item) {
                return Err(invalid_data(format!(
                    "Duplicate Internet Archive item {item:?}"
                )));
            }
        }
        Ok(preferences)
    }
}

pub(crate) fn run(
    mut plan: Plan,
    preferences_path: &Path,
    save_to: Option<&Path>,
    output: &mut impl Write,
) -> io::Result<()> {
    let preferences = SourcePreferences::open(preferences_path)
        .map_err(|error| path_error("read source preferences", preferences_path, error))?;
    let review = (|| {
        let listings = load_listings(&preferences.internet_archive, output)?;
        review_candidates(
            &mut plan,
            &preferences.internet_archive,
            &listings,
            save_to.is_some(),
            output,
        )?;
        output.flush()?;
        if preferences.internet_archive.enabled
            && !preferences.internet_archive.items.is_empty()
            && listings.is_empty()
        {
            return Err(invalid_data(
                "No selected Internet Archive item could be read",
            ));
        }
        Ok(())
    })();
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

fn load_listings(
    preferences: &ArchivePreferences,
    output: &mut impl Write,
) -> io::Result<Vec<ItemListing>> {
    if !preferences.enabled {
        writeln!(
            output,
            "Internet Archive is disabled in source preferences."
        )?;
        return Ok(Vec::new());
    }
    if preferences.items.is_empty() {
        writeln!(
            output,
            "Choose Internet Archive items in source preferences to find candidates."
        )?;
        return Ok(Vec::new());
    }

    let archive = InternetArchive::new();
    let mut available = Vec::new();
    let mut files_left = MAX_LISTED_FILES;
    for item in &preferences.items {
        writeln!(output, "Reading Internet Archive item {item:?}")?;
        output.flush()?;
        match archive.list_item(item) {
            Ok(listing) => {
                files_left = files_left.checked_sub(listing.files.len()).ok_or_else(|| {
                    invalid_data(format!(
                        "Selected items exceed {MAX_LISTED_FILES} listed files. Choose fewer items."
                    ))
                })?;
                available.push(listing);
            }
            Err(error) => writeln!(
                output,
                "  Item {item:?} unavailable — {}",
                safe_diagnostic(&error.to_string())
            )?,
        }
    }
    Ok(available)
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
    preferences: &ArchivePreferences,
    listings: &[ItemListing],
    save_candidates: bool,
    output: &mut impl Write,
) -> io::Result<()> {
    let mut matches = CatalogMatches::new(listings);
    let mut listed_files = HashMap::new();
    for item in listings {
        for file in &item.files {
            listed_files.insert((item.item_id.as_str(), file.path.as_str()), file);
        }
    }
    let mut counts = ReviewCounts::default();
    let mut candidate_bytes_left = MAX_CANDIDATE_BYTES;
    writeln!(output, "DAT SHA-256 {}", plan.catalog().sha256)?;
    for set in plan.sets_mut() {
        writeln!(output, "\nSet {:?}", set.name)?;
        for rom in &mut set.roms {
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
                    for file in examples {
                        charge_candidate_bytes(&mut candidate_bytes_left, item_id, file)?;
                        writeln!(output, "      {:?}", file.path)?;
                    }
                }
                Match::Unresolved => {
                    counts.unresolved += 1;
                    writeln!(output, "    Source unresolved")?;
                }
            }
        }
    }
    writeln!(
        output,
        "\n{} new candidates, {} retained selections, {} unresolved without candidates, {} rows need review",
        counts.proposed, counts.retained, counts.unresolved, counts.needs_review,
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
    preferences: &ArchivePreferences,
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
}
