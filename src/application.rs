//! Shared plan and source operations for the desktop presentation.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};

use crate::directory::{DirectoryAnchor, is_link};
use crate::discover_command::{AMBIGUOUS_REVIEW, SearchNote, search, validate_settings};
use crate::download;
use crate::plan::{Plan, ProviderLocator, Rom};
use crate::source_suggestions::{self, AlreadySelected};

pub use crate::discover_command::ItemAmbiguity;
pub use crate::source_suggestions::{
    ItemAvailability, ItemSuggestion, ItemSuggestions, ListingCoverage, internet_archive_item_id,
};

const MAX_PREFERENCES_BYTES: usize = 16 * 1024;

/// A plan and the fingerprint of the exact saved version available for review.
pub struct Session {
    plan: Plan,
    fingerprint: Option<String>,
    saved_sources: Vec<bool>,
    evidence: Vec<SearchNote>,
    suggestions: Option<ItemSuggestions>,
}

impl Session {
    pub fn open_dat(path: &Path) -> io::Result<Self> {
        Ok(Self {
            plan: Plan::open_dat(path)?,
            fingerprint: None,
            saved_sources: Vec::new(),
            evidence: Vec::new(),
            suggestions: None,
        })
    }

    pub fn open_plan(path: &Path) -> io::Result<Self> {
        let (plan, fingerprint) = Plan::open_with_fingerprint(path)?;
        let saved_sources = source_rows(&plan);
        Ok(Self {
            plan,
            fingerprint: Some(fingerprint),
            saved_sources,
            evidence: Vec::new(),
            suggestions: None,
        })
    }

    /// Save to a new path and bind the reviewed plan to the bytes read back.
    pub fn save(&mut self, path: &Path) -> io::Result<()> {
        self.plan.save(path)?;
        let (saved, fingerprint) = Plan::open_with_fingerprint(path)?;
        if saved != self.plan {
            return Err(io::Error::other("The plan changed after it was saved"));
        }
        self.saved_sources = source_rows(&saved);
        self.fingerprint = Some(fingerprint);
        Ok(())
    }

    pub fn search(
        &mut self,
        preferences: &SourcePreferences,
        output: &mut impl Write,
    ) -> io::Result<()> {
        self.search_items(preferences.enabled, &preferences.items, output)
    }

    /// Search the explicitly reviewed item IDs in selection order.
    pub fn search_internet_archive(
        &mut self,
        items: &[String],
        output: &mut impl Write,
    ) -> io::Result<()> {
        self.search_items(true, items, output)
    }

    fn search_items(
        &mut self,
        enabled: bool,
        items: &[String],
        output: &mut impl Write,
    ) -> io::Result<()> {
        validate_settings(items)?;
        for (index, rom) in self
            .plan
            .sets_mut()
            .iter_mut()
            .flat_map(|set| &mut set.roms)
            .enumerate()
        {
            if !self.saved_sources.get(index).copied().unwrap_or(false) {
                rom.source = None;
            }
        }
        // A failed search can still have proposed locators before the error.
        self.fingerprint = None;
        self.evidence.clear();
        let evidence = &mut self.evidence;
        search(
            &mut self.plan,
            enabled,
            items,
            true,
            &mut |note| evidence.push(note),
            output,
        )
    }

    pub fn suggest_items(&mut self, item: Option<&str>, output: &mut impl Write) -> io::Result<()> {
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

    pub fn download(
        &self,
        workspace: &Path,
        stopped: &AtomicBool,
        output: &mut impl Write,
    ) -> io::Result<()> {
        let fingerprint = self.fingerprint.as_deref().ok_or_else(|| {
            io::Error::other("Save and review the current plan before downloading")
        })?;
        download::run(&self.plan, fingerprint, workspace, stopped, output)
    }

    pub fn can_download(&self) -> bool {
        self.fingerprint.is_some()
    }

    pub fn review_rows(&self) -> impl Iterator<Item = ReviewRow<'_>> {
        self.plan
            .sets()
            .iter()
            .scan(0, |offset, set| {
                let start = *offset;
                *offset += set.roms.len();
                Some((start, set))
            })
            .flat_map(move |(start, set)| {
                let set_name = set.name.as_str();
                let rows = set.roms.iter().enumerate().map(move |(index, rom)| {
                    ReviewRow::from_rom(set_name, rom, self.evidence.get(start + index))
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

fn source_rows(plan: &Plan) -> Vec<bool> {
    plan.sets()
        .iter()
        .flat_map(|set| &set.roms)
        .map(|rom| rom.source.is_some())
        .collect()
}

/// A borrowed view of one plan row for review before transfer.
pub struct ReviewRow<'a> {
    pub set: &'a str,
    pub rom: &'a str,
    pub item_id: Option<&'a str>,
    pub file_path: Option<&'a str>,
    pub size: Option<u64>,
    pub md5: Option<&'a str>,
    pub sha1: Option<&'a str>,
    pub sha256: Option<&'a str>,
    pub review_reason: Option<&'a str>,
    pub evidence: Option<&'a str>,
    pub ambiguity: Option<&'a ItemAmbiguity>,
    pub warning: bool,
}

impl<'a> ReviewRow<'a> {
    fn from_rom(set: &'a str, rom: &'a Rom, note: Option<&'a SearchNote>) -> Self {
        let (item_id, file_path, source_review) = match &rom.source {
            Some(ProviderLocator::InternetArchive {
                item_id,
                file_path,
                file_size,
                file_md5,
            }) => (
                Some(item_id.as_str()),
                Some(file_path.as_str()),
                (file_size.is_none() || file_md5.is_none())
                    .then_some("The source listing omits the expected size or MD5"),
            ),
            None => (None, None, Some("No source selected")),
        };
        let (evidence, listing_review, ambiguity) = match note {
            Some(SearchNote::Candidate(evidence)) => (Some(*evidence), None, None),
            Some(SearchNote::Review(reason)) => (None, Some(*reason), None),
            Some(SearchNote::Ambiguous(ambiguity)) => {
                (None, Some(AMBIGUOUS_REVIEW), Some(ambiguity.as_ref()))
            }
            None => (None, None, None),
        };
        Self {
            set,
            rom: &rom.name,
            item_id,
            file_path,
            size: rom.size,
            md5: rom.hashes.md5.as_deref(),
            sha1: rom.hashes.sha1.as_deref(),
            sha256: rom.hashes.sha256.as_deref(),
            review_reason: rom.review_reason().or(listing_review).or(source_review),
            evidence,
            ambiguity,
            warning: false,
        }
    }

    fn warning(set: &'a str, rom: &'a str, reason: &'a str) -> Self {
        Self {
            set,
            rom,
            item_id: None,
            file_path: None,
            size: None,
            md5: None,
            sha1: None,
            sha256: None,
            review_reason: Some(reason),
            evidence: None,
            ambiguity: None,
            warning: true,
        }
    }
}

/// Local discovery settings with items in search order.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SourcePreferences {
    pub enabled: bool,
    pub items: Vec<String>,
}

impl Default for SourcePreferences {
    fn default() -> Self {
        Self {
            enabled: true,
            items: Vec::new(),
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PreferencesFile {
    internet_archive: SourcePreferences,
}

impl SourcePreferences {
    pub fn open(path: &Path) -> io::Result<Self> {
        if !path.metadata()?.is_file() {
            return Err(invalid_preferences(
                "Choose a regular source preferences file",
            ));
        }
        let mut json = Vec::new();
        File::open(path)?
            .take(MAX_PREFERENCES_BYTES as u64 + 1)
            .read_to_end(&mut json)?;
        if json.len() > MAX_PREFERENCES_BYTES {
            return Err(preferences_too_large());
        }
        let file: PreferencesFile = serde_json::from_slice(&json).map_err(io::Error::other)?;
        validate_settings(&file.internet_archive.items)?;
        Ok(file.internet_archive)
    }

    /// Save against the settings previously read from this path.
    ///
    /// Pass no baseline when creating a new settings file.
    pub fn save(&self, path: &Path, expected: Option<&Self>) -> io::Result<()> {
        validate_settings(&self.items)?;
        if self.items.iter().map(String::len).sum::<usize>() > MAX_PREFERENCES_BYTES {
            return Err(preferences_too_large());
        }
        let file = PreferencesFile {
            internet_archive: self.clone(),
        };
        let mut json = serde_json::to_vec_pretty(&file).map_err(io::Error::other)?;
        json.push(b'\n');
        if json.len() > MAX_PREFERENCES_BYTES {
            return Err(preferences_too_large());
        }

        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let directory = DirectoryAnchor::open(parent)?;
        directory.verify_current()?;
        let _lock = lock_preferences(path)?;
        check_preferences_baseline(path, expected)?;
        let mut temporary = tempfile::NamedTempFile::new_in(directory.path())?;
        temporary.write_all(&json)?;
        temporary.as_file().sync_all()?;
        directory.verify_current()?;
        check_preferences_baseline(path, expected)?;

        if expected.is_some() {
            temporary.persist(path)
        } else {
            temporary.persist_noclobber(path)
        }
        .map(|_| ())
        .map_err(|failure| failure.error)
    }
}

fn check_preferences_baseline(path: &Path, expected: Option<&SourcePreferences>) -> io::Result<()> {
    let current = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !is_link(&metadata) => {
            Some(SourcePreferences::open(path)?)
        }
        Ok(_) => {
            return Err(invalid_preferences(
                "Choose a regular source preferences file",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    if current.as_ref() != expected {
        return Err(io::Error::other(
            "Source preferences changed since they were loaded. Reopen Retro Fetcher and try again.",
        ));
    }
    Ok(())
}

fn lock_preferences(path: &Path) -> io::Result<File> {
    let mut name = path
        .file_name()
        .ok_or_else(|| invalid_preferences("Choose a source preferences filename"))?
        .to_os_string();
    name.push(".lock");
    let lock_path = path.with_file_name(name);
    match fs::symlink_metadata(&lock_path) {
        Ok(metadata) if metadata.is_file() && !is_link(&metadata) => {}
        Ok(_) => {
            return Err(invalid_preferences(
                "The source preferences lock must be a regular file",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    // A stable adjacent lock serializes app saves even when settings are replaced.
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    lock.try_lock().map_err(|error| {
        io::Error::other(format!("Could not lock the source preferences. {error}"))
    })?;
    Ok(lock)
}

fn preferences_too_large() -> io::Error {
    invalid_preferences("Source preferences may be up to 16 KiB")
}

fn invalid_preferences(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::{ItemAmbiguity, SearchNote, Session, SourcePreferences};
    use std::io;

    #[test]
    fn stale_preferences_cannot_replace_another_save() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("sources.json");
        let original = SourcePreferences::default();
        original.save(&path, None)?;
        let recent = SourcePreferences {
            enabled: true,
            items: vec!["recent".into()],
        };
        recent.save(&path, Some(&original))?;
        let stale = SourcePreferences {
            enabled: false,
            items: vec!["stale".into()],
        };
        assert!(stale.save(&path, Some(&original)).is_err());
        assert_eq!(SourcePreferences::open(&path)?, recent);
        Ok(())
    }

    #[test]
    fn review_keeps_the_ambiguous_item_and_examples_without_a_selected_source() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let dat = directory.path().join("collection.dat");
        std::fs::write(
            &dat,
            r#"<datafile><game name="test"><rom name="test.bin" size="4" md5="00000000000000000000000000000001"/></game></datafile>"#,
        )?;
        let mut session = Session::open_dat(&dat)?;
        session
            .evidence
            .push(SearchNote::Ambiguous(Box::new(ItemAmbiguity {
                item_id: "test-item".to_owned(),
                total: 7,
                examples: vec!["test.bin".to_owned(), "alternate/test.bin".to_owned()],
            })));
        let row = session.review_rows().next().unwrap();
        let ambiguity = row.ambiguity.unwrap();
        assert_eq!(ambiguity.item_id, "test-item");
        assert_eq!(ambiguity.total, 7);
        assert_eq!(ambiguity.examples, ["test.bin", "alternate/test.bin"]);
        assert!(row.item_id.is_none());
        assert!(row.file_path.is_none());
        Ok(())
    }
}
