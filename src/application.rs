//! Shared plan and source operations for the desktop presentation.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};

use crate::directory::{DirectoryAnchor, is_link};
use crate::discover_command::{search, validate_settings};
use crate::download;
use crate::plan::{Plan, ProviderLocator};

const MAX_PREFERENCES_BYTES: usize = 16 * 1024;

/// A plan and the fingerprint of the exact saved version available for review.
pub struct Session {
    plan: Plan,
    fingerprint: Option<String>,
}

impl Session {
    pub fn open_dat(path: &Path) -> io::Result<Self> {
        Ok(Self {
            plan: Plan::open_dat(path)?,
            fingerprint: None,
        })
    }

    pub fn open_plan(path: &Path) -> io::Result<Self> {
        let (plan, fingerprint) = Plan::open_with_fingerprint(path)?;
        Ok(Self {
            plan,
            fingerprint: Some(fingerprint),
        })
    }

    /// Save to a new path and bind the reviewed plan to the bytes read back.
    pub fn save(&mut self, path: &Path) -> io::Result<()> {
        self.plan.save(path)?;
        let (saved, fingerprint) = Plan::open_with_fingerprint(path)?;
        if saved != self.plan {
            return Err(io::Error::other("The plan changed after it was saved"));
        }
        self.fingerprint = Some(fingerprint);
        Ok(())
    }

    pub fn search(
        &mut self,
        preferences: &SourcePreferences,
        output: &mut impl Write,
    ) -> io::Result<()> {
        // A failed search can still have proposed locators before the error.
        self.fingerprint = None;
        search(
            &mut self.plan,
            preferences.enabled,
            &preferences.items,
            true,
            output,
        )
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
        self.plan.sets().iter().flat_map(|set| {
            set.roms.iter().map(move |rom| {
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
                ReviewRow {
                    set: &set.name,
                    rom: &rom.name,
                    item_id,
                    file_path,
                    size: rom.size,
                    md5: rom.hashes.md5.as_deref(),
                    sha1: rom.hashes.sha1.as_deref(),
                    sha256: rom.hashes.sha256.as_deref(),
                    review_reason: rom.review_reason().or(source_review),
                }
            })
        })
    }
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
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.is_file() || is_link(&metadata) {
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

    /// Atomically update an existing settings file or create a new one.
    pub fn save(&self, path: &Path) -> io::Result<()> {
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
        let original = existing_preferences(path)?;
        let mut temporary = tempfile::NamedTempFile::new_in(directory.path())?;
        temporary.write_all(&json)?;
        temporary.as_file().sync_all()?;
        directory.verify_current()?;
        if existing_preferences(path)? != original {
            return Err(io::Error::other(
                "Source preferences changed while saving. Reopen the file and try again.",
            ));
        }

        if original.is_some() {
            temporary.persist(path)
        } else {
            temporary.persist_noclobber(path)
        }
        .map(|_| ())
        .map_err(|failure| failure.error)
    }
}

fn existing_preferences(path: &Path) -> io::Result<Option<SourcePreferences>> {
    match SourcePreferences::open(path) {
        Ok(preferences) => Ok(Some(preferences)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn preferences_too_large() -> io::Error {
    invalid_preferences("Source preferences may be up to 16 KiB")
}

fn invalid_preferences(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
