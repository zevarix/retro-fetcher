//! Review the current public listing for exact saved locators, on request.

use std::collections::HashMap;
use std::io::{self, Write};

use crate::discover_command::MAX_LISTED_FILES;
use crate::internet_archive::{InternetArchive, ItemListing};
use crate::plan::{Plan, ProviderLocator};
use crate::safe_diagnostic;
use crate::sources::{SourceId, SourcePreferences, SourceReview};

const MAX_CHECKED_ITEMS: usize = 16;

pub(super) fn local_review(id: SourceId, preferences: &SourcePreferences) -> Option<SourceReview> {
    let definition = id.definition();
    if !definition.availability.is_available() || definition.transfer.is_none() {
        Some(SourceReview::Unavailable)
    } else if !preferences.is_enabled(id) {
        Some(SourceReview::Disabled)
    } else {
        None
    }
}

#[derive(Default)]
pub(super) struct CheckedSources {
    rows: Vec<Option<Result<(), SourceReview>>>,
    pending: bool,
}

enum ItemCheck {
    Listed(HashMap<String, ExactFile>),
    NeedsReview(SourceReview),
}

struct ExactFile {
    size: Option<u64>,
    md5: Option<String>,
}

impl ItemCheck {
    fn review(&self, source: &ProviderLocator) -> Result<(), SourceReview> {
        let ProviderLocator::InternetArchive { file_path, .. } = source;
        match self {
            Self::NeedsReview(issue) => Err(*issue),
            Self::Listed(files) => match files.get(file_path) {
                Some(file) if source.matches_listing(file.size, file.md5.as_deref()) => Ok(()),
                Some(_) => Err(SourceReview::Changed),
                None => Err(SourceReview::Unavailable),
            },
        }
    }
}

impl CheckedSources {
    pub(super) fn review(&self, index: usize) -> Option<Result<(), SourceReview>> {
        self.rows.get(index).copied().flatten()
    }

    pub(super) fn record_search_check(&mut self, index: usize, outcome: Result<(), SourceReview>) {
        if index >= self.rows.len() {
            self.rows.resize(index + 1, None);
        }
        self.rows[index] = Some(outcome);
    }

    pub(super) fn update_pending_after_search(&mut self, saved_sources: &[bool]) {
        if self.pending {
            self.pending = saved_sources
                .iter()
                .enumerate()
                .any(|(index, saved)| *saved && self.review(index).is_none());
        }
    }

    pub(super) fn has_pending(&self) -> bool {
        self.pending
    }

    pub(super) fn check(
        &self,
        plan: &Plan,
        saved_sources: &[bool],
        preferences: &SourcePreferences,
        output: &mut impl Write,
    ) -> io::Result<Self> {
        let archive = InternetArchive::new();
        self.check_with(plan, saved_sources, preferences, output, |id| {
            archive.list_item(id)
        })
    }

    pub(super) fn check_with(
        &self,
        plan: &Plan,
        saved_sources: &[bool],
        preferences: &SourcePreferences,
        output: &mut impl Write,
        mut list: impl FnMut(&str) -> io::Result<ItemListing>,
    ) -> io::Result<Self> {
        let mut checked = Self {
            rows: if self.pending {
                self.rows.clone()
            } else {
                vec![None; saved_sources.len()]
            },
            pending: false,
        };
        checked.rows.resize(saved_sources.len(), None);
        let mut batch = HashMap::new();
        let mut files_left = MAX_LISTED_FILES;
        for (index, source) in saved_locators(plan, saved_sources) {
            if checked.review(index).is_some()
                || local_review(source.source_id(), preferences).is_some()
            {
                continue;
            }
            let ProviderLocator::InternetArchive { item_id, .. } = source;
            if batch.contains_key(item_id.as_str()) {
                continue;
            }
            if batch.len() >= MAX_CHECKED_ITEMS {
                checked.pending = true;
                break;
            }

            writeln!(output, "Checking saved Internet Archive item {item_id:?}")?;
            output.flush()?;
            let check = match list(item_id) {
                Ok(listing) => {
                    let Some(remaining) = files_left.checked_sub(listing.files.len()) else {
                        checked.pending = true;
                        break;
                    };
                    files_left = remaining;
                    let files = listing.files.into_iter().map(|file| {
                        (
                            file.path,
                            ExactFile {
                                size: file.size,
                                md5: file.md5,
                            },
                        )
                    });
                    ItemCheck::Listed(files.collect())
                }
                Err(error) => {
                    writeln!(output, "  {}", safe_diagnostic(&error.to_string()))?;
                    ItemCheck::NeedsReview(SourceReview::from_listing_error(error.kind()))
                }
            };
            batch.insert(item_id.as_str(), check);
        }
        // Keep per-locator outcomes across batches and release the remote listings.
        for (index, source) in saved_locators(plan, saved_sources) {
            let ProviderLocator::InternetArchive { item_id, .. } = source;
            if let Some(check) = batch.get(item_id.as_str()) {
                checked.rows[index] = Some(check.review(source));
            }
        }
        if checked.pending {
            writeln!(
                output,
                "More saved items remain unchecked. Choose Check next saved sources to continue."
            )?;
        }
        output.flush()?;
        Ok(checked)
    }
}

fn saved_locators<'a>(
    plan: &'a Plan,
    saved: &'a [bool],
) -> impl Iterator<Item = (usize, &'a ProviderLocator)> {
    plan.sets()
        .iter()
        .flat_map(|set| &set.roms)
        .zip(saved)
        .enumerate()
        .filter_map(|(index, (rom, saved))| {
            rom.source
                .as_ref()
                .filter(|_| *saved)
                .map(|source| (index, source))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::internet_archive::ListedFile;

    #[test]
    fn exact_saved_items_report_access_and_file_identity_issues_outside_search_scope()
    -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("catalog.dat");
        std::fs::write(
            &path,
            r#"<datafile><game name="Sample"><rom name="a.bin"/><rom name="b.bin"/><rom name="c.bin"/><rom name="d.bin"/></game></datafile>"#,
        )?;
        let mut plan = Plan::open_dat(&path)?;
        for (rom, (item, file)) in plan.sets_mut()[0].roms.iter_mut().zip([
            ("public-item", "Exact Folder/a.bin"),
            ("public-item", "Exact Folder/b.bin"),
            ("public-item", "Exact Folder/c.bin"),
            ("restricted-item", "Exact Folder/d.bin"),
        ]) {
            rom.source = Some(ProviderLocator::InternetArchive {
                item_id: item.into(),
                file_path: file.into(),
                file_size: Some(4),
                file_md5: Some("0123456789abcdef0123456789abcdef".into()),
            });
        }

        // Saved locators can be checked on another machine with empty search scopes.
        let preferences = SourcePreferences::default();
        let mut requested = Vec::new();
        let checked = CheckedSources::default().check_with(
            &plan,
            &[true; 4],
            &preferences,
            &mut Vec::new(),
            |item| {
                requested.push(item.to_owned());
                if item == "restricted-item" {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                let files = [("Exact Folder/a.bin", 4), ("Exact Folder/c.bin", 6)]
                    .into_iter()
                    .map(|(name, size)| ListedFile {
                        path: name.into(),
                        size: Some(size),
                        md5: Some("0123456789abcdef0123456789abcdef".into()),
                        sha1: None,
                        crc32: None,
                    })
                    .collect();
                Ok(ItemListing {
                    item_id: item.into(),
                    files,
                })
            },
        )?;
        let actual: Vec<_> = (0..4).map(|index| checked.review(index)).collect();
        assert_eq!(requested, ["public-item", "restricted-item"]);
        assert_eq!(
            actual,
            [
                Some(Ok(())),
                Some(Err(SourceReview::Unavailable)),
                Some(Err(SourceReview::Changed)),
                Some(Err(SourceReview::NeedsAccess)),
            ]
        );
        Ok(())
    }

    #[test]
    fn continues_bounded_checks_without_requesting_already_checked_items() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("catalog.dat");
        let rows = (0..=MAX_CHECKED_ITEMS)
            .map(|index| format!(r#"<rom name="sample-{index}.bin"/>"#))
            .collect::<String>();
        std::fs::write(
            &path,
            format!(r#"<datafile><game name="Sample">{rows}</game></datafile>"#),
        )?;
        let mut plan = Plan::open_dat(&path)?;
        for (index, rom) in plan.sets_mut()[0].roms.iter_mut().enumerate() {
            rom.source = Some(ProviderLocator::InternetArchive {
                item_id: format!("public-item-{index}"),
                file_path: "sample.bin".into(),
                file_size: None,
                file_md5: None,
            });
        }

        let preferences = SourcePreferences::default();
        let saved = [true; MAX_CHECKED_ITEMS + 1];
        let mut calls = 0;
        let first = CheckedSources::default().check_with(
            &plan,
            &saved,
            &preferences,
            &mut Vec::new(),
            |id| {
                calls += 1;
                Ok(ItemListing {
                    item_id: id.into(),
                    files: Vec::new(),
                })
            },
        )?;
        assert_eq!(calls, MAX_CHECKED_ITEMS);
        assert!(first.has_pending());
        assert_eq!(first.review(0), Some(Err(SourceReview::Unavailable)));
        assert_eq!(first.review(MAX_CHECKED_ITEMS), None);

        let next = first.check_with(&plan, &saved, &preferences, &mut Vec::new(), |id| {
            assert_eq!(id, format!("public-item-{MAX_CHECKED_ITEMS}"));
            calls += 1;
            Err(io::ErrorKind::PermissionDenied.into())
        })?;
        assert_eq!(calls, MAX_CHECKED_ITEMS + 1);
        assert!(!next.has_pending());
        assert_eq!(next.review(0), first.review(0));
        assert_eq!(
            next.review(MAX_CHECKED_ITEMS),
            Some(Err(SourceReview::NeedsAccess))
        );
        Ok(())
    }
}
