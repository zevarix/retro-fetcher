use std::collections::HashSet;
use std::io::{self, Write};
use std::path::Path;

use super::{BatchEstimate, RowComparison, Session, SourcePreferences, SourceReview};
use crate::batch;
use crate::discover_command::SearchNote;
use crate::internet_archive::{InternetArchive, ItemListing};
use crate::plan::ProviderLocator;

impl Session {
    pub fn estimate(&self) -> BatchEstimate {
        batch::estimate(&self.plan)
    }

    pub fn export_csv(&self, path: &Path) -> io::Result<()> {
        self.export_csv_with_preferences(path, None)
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
        self.compare_row_with(row, preferences, output, |id| archive.list_item(id))
    }

    fn compare_row_with(
        &mut self,
        row: usize,
        preferences: &SourcePreferences,
        output: &mut impl Write,
        list_item: impl FnMut(&str) -> io::Result<ItemListing>,
    ) -> io::Result<()> {
        self.require_dat()?;
        self.comparison = None;
        if !preferences.internet_archive_enabled() {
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
        let scoped = SourcePreferences::from_internet_archive_items(true, items)?;
        self.comparison = Some(batch::compare(row, set, rom, &scoped, output, list_item)?);
        Ok(())
    }

    pub fn choose_candidate(&mut self, row: usize, candidate: usize) -> io::Result<()> {
        let choice = self
            .comparison
            .as_ref()
            .filter(|comparison| comparison.row == row)
            .and_then(|comparison| comparison.candidates.get(candidate))
            .ok_or_else(|| io::Error::other("Compare this row before choosing a candidate"))?;
        let locator = choice.locator();
        let method = choice.method;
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

        // Deliberate choices survive subsequent searches. A new file fingerprint
        // is still required before the edited plan can start a download.
        if self.saved_sources.len() <= row {
            self.saved_sources.resize(row + 1, false);
        }
        self.saved_sources[row] = true;
        self.checked_sources.record_search_check(row, Ok(()));
        if let Some(previous) = self.evidence.get_mut(row) {
            *previous = SearchNote::Candidate(method.label());
        }
        self.mark_selection_changed();
        Ok(())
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
        if rom.skipped != skipped {
            if kind == crate::plan::PlanKind::ArchiveFiles {
                if !skipped && let Some(reason) = kind.review_reason(rom) {
                    return Err(io::Error::other(reason));
                }
                rom.skipped = skipped;
            } else {
                skip(rom, skipped);
                self.forget_row(row);
            }
            self.mark_selection_changed();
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
            self.mark_selection_changed();
            return Ok(());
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
            if rom.skipped != skipped {
                skip(rom, skipped);
                changes.push(row);
            }
        }
        if !changes.is_empty() {
            for row in changes {
                self.forget_row(row);
            }
            self.mark_selection_changed();
        }
        Ok(())
    }

    fn forget_row(&mut self, row: usize) {
        if let Some(retained) = self.saved_sources.get_mut(row) {
            *retained = false;
        }
        if let Some(note) = self.evidence.get_mut(row) {
            *note = SearchNote::Review("No source selected");
        }
    }

    fn mark_selection_changed(&mut self) {
        self.plan.upgrade();
        self.fingerprint = None;
        self.comparison = None;
        self.checked_sources
            .update_pending_after_search(&self.saved_sources);
    }
}

fn skip(rom: &mut crate::plan::Rom, skipped: bool) {
    rom.skipped = skipped;
    rom.source = None;
    rom.evidence = None;
}

fn invalid_row() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "Choose an existing ROM row")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::internet_archive::ListedFile;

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
        session.compare_row_with(0, &preferences, &mut Vec::new(), |item| {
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
        })?;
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
