//! Ordered local settings and migration from Internet Archive-only settings.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::num::NonZeroU32;
use std::ops::Range;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::SourceReview;
use super::catalog::{ProviderId, SOURCE_CATALOG, SourceDefinition, SourceId};
use crate::directory::{DirectoryAnchor, is_link};
use crate::github_releases::GithubReleaseScope;
use crate::https_manifest::HttpsManifestScope;
use crate::minerva::validate_custom_scope;
use crate::path_error;
use crate::plan::validate_internet_archive_item_id;
use crate::torrent::seed::RatioLimit;

const PREFERENCES_VERSION: u32 = 1;
// The catalog rows add overhead to legacy files near the original limit.
const MAX_PREFERENCES_BYTES: usize = 32 * 1024;
const MAX_ITEM_BYTES: usize = 16 * 1024;
const MAX_ITEMS: usize = 16;
const MAX_GITHUB_RELEASES: usize = 16;
const MAX_HTTPS_MANIFESTS: usize = 16;

/// Source order, toggles, scopes, and torrent sharing limits for one installation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourcePreferences {
    sources: Vec<SourceSetting>,
    sharing: SharingSettings,
    // A one-off discovery scope must not change saved-source eligibility.
    archive_search_only: bool,
}

/// Local sharing limits. Both limits are off by default.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SharingSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes_per_second: Option<NonZeroU32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ratio_limit: Option<RatioLimit>,
}

impl SharingSettings {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }

    fn validate(self) -> io::Result<()> {
        // Settings edits use whole KiB/s so saved values must round-trip exactly.
        if self
            .bytes_per_second
            .is_some_and(|rate| !rate.get().is_multiple_of(1_024))
        {
            return Err(invalid_preferences(
                "Maximum upload rate must be a whole number of KiB/s",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct SourceSetting {
    id: SourceId,
    enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scope: Option<SourceScope>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum SourceScope {
    InternetArchiveItems(Vec<String>),
    GithubReleases(Vec<GithubReleaseScope>),
    HttpsManifests(Vec<HttpsManifestScope>),
    MinervaCustom(String),
}

pub(crate) enum DiscoveryRoute<'a> {
    InternetArchive(&'a [String]),
    GithubReleases(&'a [GithubReleaseScope]),
    HttpsManifests(&'a [HttpsManifestScope]),
    Minerva(SourceId, &'a str),
    EdgeEmu,
}

impl SourceSetting {
    fn new(id: SourceId, enabled: bool) -> Self {
        Self {
            id,
            enabled,
            scope: match id {
                SourceId::InternetArchiveItems => {
                    Some(SourceScope::InternetArchiveItems(Vec::new()))
                }
                SourceId::GithubReleases => Some(SourceScope::GithubReleases(Vec::new())),
                _ => None,
            },
        }
    }

    fn is_minerva(&self) -> bool {
        self.id.definition().provider == ProviderId::Minerva
    }

    fn minerva_scope(&self) -> Option<&str> {
        if !self.enabled {
            return None;
        }
        match (self.id, &self.scope) {
            (SourceId::MinervaNoIntro, _) => Some("no-intro"),
            (SourceId::MinervaRedump, _) => Some("redump"),
            (SourceId::MinervaTosec, _) => Some("tosec"),
            (SourceId::MinervaCustom, Some(SourceScope::MinervaCustom(scope))) => Some(scope),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum PreferencesFile {
    Current(CurrentFile),
    Legacy(LegacyFile),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CurrentFile {
    schema_version: u32,
    sources: Vec<SourceSetting>,
    #[serde(default)]
    sharing: SharingSettings,
}

#[derive(Serialize)]
struct PreferencesOutput<'a> {
    schema_version: u32,
    sources: &'a [SourceSetting],
    #[serde(skip_serializing_if = "SharingSettings::is_default")]
    sharing: SharingSettings,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyFile {
    internet_archive: LegacyInternetArchive,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyInternetArchive {
    enabled: bool,
    items: Vec<String>,
}

impl Default for SourcePreferences {
    fn default() -> Self {
        Self::with_enabled_sources(&[
            SourceId::BitTorrentMagnet,
            SourceId::MinervaNoIntro,
            SourceId::MinervaRedump,
            SourceId::MinervaTosec,
        ])
    }
}

impl SourcePreferences {
    pub(crate) fn with_enabled_sources(enabled: &[SourceId]) -> Self {
        Self {
            sources: SOURCE_CATALOG
                .iter()
                .map(|source| SourceSetting::new(source.id, enabled.contains(&source.id)))
                .collect(),
            sharing: SharingSettings::default(),
            archive_search_only: false,
        }
    }

    /// Find this installation's source settings path.
    pub fn local_path() -> Option<PathBuf> {
        if let Some(path) =
            std::env::var_os("RETRO_FETCHER_SOURCE_PREFERENCES").filter(|path| !path.is_empty())
        {
            return Some(PathBuf::from(path));
        }
        if cfg!(windows) {
            std::env::var_os("LOCALAPPDATA").map(|folder| {
                PathBuf::from(folder)
                    .join("Retro Fetcher")
                    .join("sources.json")
            })
        } else {
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config"))
                })
                .map(|folder| folder.join("retro-fetcher").join("sources.json"))
        }
    }

    /// Open local settings or use the clean-install defaults when the file is absent.
    pub fn open_local() -> io::Result<Self> {
        let Some(path) = Self::local_path() else {
            return Ok(Self::default());
        };
        match Self::open(&path) {
            Ok(preferences) => Ok(preferences),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(path_error("read source preferences", &path, error)),
        }
    }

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
        match file {
            PreferencesFile::Current(file) => Self::from_current(file),
            PreferencesFile::Legacy(file) => {
                let LegacyInternetArchive { enabled, items } = file.internet_archive;
                Self::from_internet_archive_items(enabled, items)
            }
        }
    }

    pub(crate) fn from_internet_archive_items(
        enabled: bool,
        items: Vec<String>,
    ) -> io::Result<Self> {
        let enabled = if enabled {
            &[SourceId::InternetArchiveItems][..]
        } else {
            &[]
        };
        Self::with_enabled_sources(enabled).with_internet_archive_items(items)
    }

    pub(crate) fn with_internet_archive_items(&self, items: Vec<String>) -> io::Result<Self> {
        validate_internet_archive_items(&items)?;
        let mut preferences = self.clone();
        preferences.internet_archive_setting().scope =
            Some(SourceScope::InternetArchiveItems(items));
        Ok(preferences)
    }

    pub(crate) fn for_internet_archive_search(&self, items: Vec<String>) -> io::Result<Self> {
        let mut preferences = self.with_internet_archive_items(items)?;
        preferences.github_releases_mut().clear();
        for source in &mut preferences.sources {
            if source.id.definition().provider == ProviderId::Minerva {
                source.enabled = false;
            }
        }
        preferences.archive_search_only = true;
        Ok(preferences)
    }

    fn from_current(file: CurrentFile) -> io::Result<Self> {
        if file.schema_version != PREFERENCES_VERSION {
            return Err(invalid_preferences(
                "Unsupported source preferences version",
            ));
        }
        file.sharing.validate()?;
        let mut seen = HashSet::new();
        let mut sources = file.sources;
        for source in &mut sources {
            if !seen.insert(source.id) {
                return Err(invalid_preferences("Duplicate source in preferences"));
            }
            match (&source.scope, source.id) {
                (
                    Some(SourceScope::InternetArchiveItems(items)),
                    SourceId::InternetArchiveItems,
                ) => {
                    validate_internet_archive_items(items)?;
                }
                (Some(SourceScope::GithubReleases(releases)), SourceId::GithubReleases) => {
                    validate_github_releases(releases)?;
                }
                (Some(SourceScope::HttpsManifests(manifests)), SourceId::CustomHttps) => {
                    validate_https_manifests(manifests)?;
                }
                (Some(SourceScope::MinervaCustom(scope)), SourceId::MinervaCustom) => {
                    validate_custom_scope(scope)?;
                }
                (None, id) => {
                    source.scope = SourceSetting::new(id, false).scope;
                }
                _ => {
                    return Err(invalid_preferences(
                        "Source preferences use an incompatible scope",
                    ));
                }
            }
        }
        // An existing file keeps its saved settings and the historical
        // defaults for omitted entries. Clean installs use Default.
        sources.extend(
            SOURCE_CATALOG
                .iter()
                .filter(|source| !seen.contains(&source.id))
                .map(|source| {
                    SourceSetting::new(source.id, source.id == SourceId::InternetArchiveItems)
                }),
        );
        // Older lists could interleave individual MiNERVA catalogs with
        // other providers. Keep the first position and the saved child order.
        if let Some(first) = sources.iter().position(SourceSetting::is_minerva) {
            let mut next = first;
            for index in first..sources.len() {
                if sources[index].is_minerva() {
                    sources[next..=index].rotate_right(1);
                    next += 1;
                }
            }
        }
        Ok(Self {
            sources,
            sharing: file.sharing,
            archive_search_only: false,
        })
    }

    pub fn sharing_settings(&self) -> SharingSettings {
        self.sharing
    }

    pub fn set_sharing_settings(&mut self, settings: SharingSettings) -> io::Result<()> {
        settings.validate()?;
        self.sharing = settings;
        Ok(())
    }

    /// The complete catalog in locally configured priority order.
    pub fn ordered_sources(&self) -> impl Iterator<Item = (&'static SourceDefinition, bool)> {
        self.sources
            .iter()
            .map(|source| (source.id.definition(), source.enabled))
    }

    pub fn is_enabled(&self, id: SourceId) -> bool {
        id.definition().availability.is_available()
            && self
                .sources
                .iter()
                .any(|source| source.id == id && source.enabled)
    }

    pub fn set_enabled(&mut self, id: SourceId, enabled: bool) -> bool {
        if !id.definition().availability.is_available() {
            return false;
        }
        let Some(source) = self.sources.iter_mut().find(|source| source.id == id) else {
            return false;
        };
        let changed = source.enabled != enabled;
        source.enabled = enabled;
        changed
    }

    /// Move a source to another available position. Cross-provider moves
    /// treat the MiNERVA catalogs as a single block.
    pub fn move_source(&mut self, id: SourceId, target: SourceId) -> bool {
        if id == target
            || !id.definition().availability.is_available()
            || !target.definition().availability.is_available()
        {
            return false;
        }
        let from = self.sources.iter().position(|source| source.id == id);
        let to = self.sources.iter().position(|source| source.id == target);
        let (Some(from), Some(to)) = (from, to) else {
            return false;
        };
        let from_minerva = self.sources[from].is_minerva();
        let to_minerva = self.sources[to].is_minerva();
        let from = self.reorder_range(from, from_minerva && !to_minerva);
        let to = self.reorder_range(to, to_minerva && !from_minerva);
        if from.start < to.start {
            self.sources[from.start..to.end].rotate_left(from.len());
        } else {
            self.sources[to.start..from.end].rotate_right(from.len());
        }
        true
    }

    fn reorder_range(&self, index: usize, whole_minerva: bool) -> Range<usize> {
        if !whole_minerva {
            return index..index + 1;
        }
        let before = self.sources[..index]
            .iter()
            .rev()
            .take_while(|source| source.is_minerva())
            .count();
        let after = self.sources[index..]
            .iter()
            .take_while(|source| source.is_minerva())
            .count();
        index - before..index + after
    }

    pub(crate) fn discovery_routes(&self) -> impl Iterator<Item = DiscoveryRoute<'_>> {
        self.sources
            .iter()
            .filter(|source| {
                source.enabled
                    && (!self.archive_search_only || source.id == SourceId::InternetArchiveItems)
            })
            .filter_map(|source| match &source.scope {
                Some(SourceScope::InternetArchiveItems(items)) if !items.is_empty() => {
                    Some(DiscoveryRoute::InternetArchive(items))
                }
                Some(SourceScope::GithubReleases(releases)) if !releases.is_empty() => {
                    Some(DiscoveryRoute::GithubReleases(releases))
                }
                Some(SourceScope::HttpsManifests(manifests)) if !manifests.is_empty() => {
                    Some(DiscoveryRoute::HttpsManifests(manifests))
                }
                None if source.id == SourceId::EdgeEmu => Some(DiscoveryRoute::EdgeEmu),
                _ => source
                    .minerva_scope()
                    .map(|scope| DiscoveryRoute::Minerva(source.id, scope)),
            })
    }

    pub fn has_configured_discovery(&self) -> bool {
        self.discovery_routes().next().is_some()
    }

    pub(crate) fn https_manifests(&self) -> &[HttpsManifestScope] {
        self.sources
            .iter()
            .filter(|source| source.enabled)
            .find_map(|source| match &source.scope {
                Some(SourceScope::HttpsManifests(manifests)) => Some(manifests.as_slice()),
                _ => None,
            })
            .unwrap_or_default()
    }

    pub(crate) fn for_https_manifest_search(&self, id: &str) -> io::Result<Self> {
        if !self.is_enabled(SourceId::CustomHttps) {
            return Err(io::Error::other(SourceReview::Disabled.reason()));
        }
        let manifest = self
            .https_manifests()
            .iter()
            .find(|manifest| manifest.id == id)
            .ok_or_else(|| {
                io::Error::other("The HTTPS manifest ID is not configured in Sources")
            })?;
        let mut preferences = Self::default();
        for source in &mut preferences.sources {
            source.enabled = source.id == SourceId::CustomHttps;
        }
        preferences.add_https_manifest(manifest.clone())?;
        Ok(preferences)
    }

    pub(crate) fn add_https_manifest(&mut self, manifest: HttpsManifestScope) -> io::Result<()> {
        let source = self
            .sources
            .iter_mut()
            .find(|source| source.id == SourceId::CustomHttps)
            .expect("preferences contain the complete source catalog");
        let mut manifests = match &source.scope {
            Some(SourceScope::HttpsManifests(manifests)) => manifests.clone(),
            _ => Vec::new(),
        };
        manifests.push(manifest);
        validate_https_manifests(&manifests)?;
        source.scope = Some(SourceScope::HttpsManifests(manifests));
        Ok(())
    }

    /// Enabled MiNERVA scopes for selected-row search, in source priority order.
    pub fn minerva_scopes(&self) -> impl Iterator<Item = (&'static SourceDefinition, &str)> {
        self.sources.iter().filter_map(|source| {
            let scope = source.minerva_scope()?;
            Some((source.id.definition(), scope))
        })
    }

    pub fn minerva_custom_scope(&self) -> Option<&str> {
        self.sources.iter().find_map(|source| match &source.scope {
            Some(SourceScope::MinervaCustom(scope)) => Some(scope.as_str()),
            _ => None,
        })
    }

    /// Set or clear the custom directory, returning whether the preference changed.
    pub fn set_minerva_custom_scope(&mut self, scope: Option<&str>) -> io::Result<bool> {
        if let Some(scope) = scope {
            validate_custom_scope(scope)?;
        }
        if self.minerva_custom_scope() == scope {
            return Ok(false);
        }
        let source = self
            .sources
            .iter_mut()
            .find(|source| source.id == SourceId::MinervaCustom)
            .expect("preferences contain the complete source catalog");
        source.scope = scope.map(|scope| SourceScope::MinervaCustom(scope.to_owned()));
        Ok(true)
    }

    pub fn internet_archive_enabled(&self) -> bool {
        self.is_enabled(SourceId::InternetArchiveItems)
    }

    pub fn internet_archive_items(&self) -> &[String] {
        self.sources
            .iter()
            .find_map(|source| match &source.scope {
                Some(SourceScope::InternetArchiveItems(items)) => Some(items.as_slice()),
                _ => None,
            })
            .unwrap_or_default()
    }

    pub fn add_internet_archive_item(&mut self, item_id: &str) -> io::Result<()> {
        let mut items = self.internet_archive_items().to_vec();
        items.push(item_id.to_owned());
        validate_internet_archive_items(&items)?;
        self.internet_archive_setting().scope = Some(SourceScope::InternetArchiveItems(items));
        Ok(())
    }

    pub fn remove_internet_archive_item(&mut self, item_id: &str) -> bool {
        let items = self.internet_archive_items_mut();
        let before = items.len();
        items.retain(|item| item != item_id);
        items.len() != before
    }

    pub fn move_internet_archive_item(&mut self, item_id: &str, target: usize) -> bool {
        let items = self.internet_archive_items_mut();
        let Some(from) = items.iter().position(|item| item == item_id) else {
            return false;
        };
        if from == target || target >= items.len() {
            return false;
        }
        let item = items.remove(from);
        items.insert(target, item);
        true
    }

    fn internet_archive_setting(&mut self) -> &mut SourceSetting {
        self.sources
            .iter_mut()
            .find(|source| source.id == SourceId::InternetArchiveItems)
            .expect("preferences contain the complete source catalog")
    }

    fn internet_archive_items_mut(&mut self) -> &mut Vec<String> {
        match &mut self.internet_archive_setting().scope {
            Some(SourceScope::InternetArchiveItems(items)) => items,
            _ => unreachable!("Internet Archive item preferences always have an item scope"),
        }
    }

    pub fn github_releases(&self) -> &[GithubReleaseScope] {
        self.sources
            .iter()
            .find_map(|source| match &source.scope {
                Some(SourceScope::GithubReleases(releases)) => Some(releases.as_slice()),
                _ => None,
            })
            .unwrap_or_default()
    }

    pub fn add_github_release(&mut self, scope: GithubReleaseScope) -> io::Result<()> {
        let releases = self.github_releases_mut();
        scope.validate()?;
        if releases.len() >= MAX_GITHUB_RELEASES {
            return Err(invalid_preferences("Choose up to 16 GitHub releases"));
        }
        if releases.contains(&scope) {
            return Err(invalid_preferences("This GitHub release is already listed"));
        }
        releases.push(scope);
        Ok(())
    }

    pub fn remove_github_release(&mut self, scope: &GithubReleaseScope) -> bool {
        let releases = self.github_releases_mut();
        let before = releases.len();
        releases.retain(|release| release != scope);
        releases.len() != before
    }

    pub fn move_github_release(&mut self, scope: &GithubReleaseScope, target: usize) -> bool {
        let releases = self.github_releases_mut();
        let Some(from) = releases.iter().position(|release| release == scope) else {
            return false;
        };
        if from == target || target >= releases.len() {
            return false;
        }
        let release = releases.remove(from);
        releases.insert(target, release);
        true
    }

    fn github_releases_mut(&mut self) -> &mut Vec<GithubReleaseScope> {
        self.sources
            .iter_mut()
            .find_map(|source| match &mut source.scope {
                Some(SourceScope::GithubReleases(releases)) => Some(releases),
                _ => None,
            })
            .expect("preferences contain a GitHub Releases scope")
    }

    /// Save only if the on-disk settings still match the last settings read.
    ///
    /// Pass no baseline to create a new settings file.
    pub fn save(&self, path: &Path, expected: Option<&Self>) -> io::Result<()> {
        let file = PreferencesOutput {
            schema_version: PREFERENCES_VERSION,
            sources: &self.sources,
            sharing: self.sharing,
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

fn validate_internet_archive_items(items: &[String]) -> io::Result<()> {
    if items.len() > MAX_ITEMS {
        return Err(invalid_preferences(&format!(
            "Choose up to {MAX_ITEMS} Internet Archive items"
        )));
    }
    let mut seen = HashSet::new();
    let mut bytes_left = MAX_ITEM_BYTES;
    for item in items {
        bytes_left = bytes_left.checked_sub(item.len()).ok_or_else(|| {
            invalid_preferences("Internet Archive item IDs may total up to 16 KiB")
        })?;
        validate_internet_archive_item_id(item)?;
        if !seen.insert(item) {
            return Err(invalid_preferences(&format!(
                "Duplicate Internet Archive item {item:?}"
            )));
        }
    }
    Ok(())
}

fn validate_https_manifests(manifests: &[HttpsManifestScope]) -> io::Result<()> {
    if manifests.len() > MAX_HTTPS_MANIFESTS {
        return Err(invalid_preferences(
            "Configure up to 16 local HTTPS manifests",
        ));
    }
    let mut seen = HashSet::new();
    for manifest in manifests {
        manifest.validate()?;
        if !seen.insert(&manifest.id) {
            return Err(invalid_preferences("Duplicate local HTTPS manifest ID"));
        }
    }
    Ok(())
}

fn validate_github_releases(releases: &[GithubReleaseScope]) -> io::Result<()> {
    if releases.len() > MAX_GITHUB_RELEASES {
        return Err(invalid_preferences("Choose up to 16 GitHub releases"));
    }
    let mut seen = HashSet::new();
    for release in releases {
        release.validate()?;
        if !seen.insert(release) {
            return Err(invalid_preferences("Duplicate GitHub release"));
        }
    }
    Ok(())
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
    invalid_preferences("Source preferences may be up to 32 KiB")
}

fn invalid_preferences(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_settings_match_the_source_order_and_toggles_in_settings() {
        use SourceId::{
            BitTorrentMagnet, CustomHttps, EdgeEmu, GithubReleases, InternetArchiveItems,
            MinervaCustom, MinervaNoIntro, MinervaRedump, MinervaTosec,
        };
        let preferences = SourcePreferences::default();
        assert_eq!(
            preferences
                .ordered_sources()
                .filter(|(source, _)| source.availability.is_available())
                .map(|(source, enabled)| (source.id, enabled))
                .collect::<Vec<_>>(),
            [
                (BitTorrentMagnet, true),
                (MinervaNoIntro, true),
                (MinervaRedump, true),
                (MinervaTosec, true),
                (MinervaCustom, false),
                (InternetArchiveItems, false),
                (GithubReleases, false),
                (EdgeEmu, false),
                (CustomHttps, false),
            ],
        );
        assert!(matches!(
            preferences
                .discovery_routes()
                .collect::<Vec<_>>()
                .as_slice(),
            [
                DiscoveryRoute::Minerva(MinervaNoIntro, "no-intro"),
                DiscoveryRoute::Minerva(MinervaRedump, "redump"),
                DiscoveryRoute::Minerva(MinervaTosec, "tosec"),
            ]
        ));
    }

    #[test]
    fn grouped_minerva_keeps_catalog_order_and_moves_as_one_source() -> io::Result<()> {
        use SourceId::{
            BitTorrentMagnet, EdgeEmu, GithubReleases, InternetArchiveItems, MinervaCustom,
            MinervaNoIntro, MinervaRedump, MinervaTosec,
        };
        let ordered = |preferences: &SourcePreferences| {
            preferences
                .ordered_sources()
                .filter(|(source, _)| source.availability.is_available())
                .map(|(source, _)| source.id)
                .collect::<Vec<_>>()
        };
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("sources.json");
        fs::write(
            &path,
            r#"{"schema_version":1,"sources":[
                {"id":"bit_torrent_magnet","enabled":true},
                {"id":"minerva_no_intro","enabled":true},
                {"id":"internet_archive_items","enabled":true,
                 "scope":{"internet_archive_items":["example"]}},
                {"id":"github_releases","enabled":false},
                {"id":"minerva_tosec","enabled":true},
                {"id":"edge_emu","enabled":false},
                {"id":"minerva_redump","enabled":false},
                {"id":"minerva_custom","enabled":true,"scope":{"minerva_custom":"path:TOSEC/Demo"}}
            ]}"#,
        )?;
        let mut settings = SourcePreferences::open(&path)?;
        let baseline = settings.clone();
        assert_eq!(
            ordered(&settings)[..8],
            [
                BitTorrentMagnet,
                MinervaNoIntro,
                MinervaTosec,
                MinervaRedump,
                MinervaCustom,
                InternetArchiveItems,
                GithubReleases,
                EdgeEmu
            ],
        );
        assert!(!settings.is_enabled(MinervaRedump));
        assert_eq!(settings.minerva_custom_scope(), Some("path:TOSEC/Demo"));
        assert_eq!(settings.internet_archive_items(), ["example"]);
        assert!(settings.move_source(MinervaNoIntro, GithubReleases));
        assert!(settings.move_source(MinervaRedump, MinervaNoIntro));
        assert_eq!(
            ordered(&settings)[..8],
            [
                BitTorrentMagnet,
                InternetArchiveItems,
                GithubReleases,
                MinervaRedump,
                MinervaNoIntro,
                MinervaTosec,
                MinervaCustom,
                EdgeEmu
            ],
        );
        assert!(settings.move_source(EdgeEmu, MinervaTosec));
        assert_eq!(
            ordered(&settings)[..8],
            [
                BitTorrentMagnet,
                InternetArchiveItems,
                GithubReleases,
                EdgeEmu,
                MinervaRedump,
                MinervaNoIntro,
                MinervaTosec,
                MinervaCustom
            ],
        );
        assert!(matches!(
            settings.discovery_routes().next(),
            Some(DiscoveryRoute::InternetArchive(_))
        ));
        settings.save(&path, Some(&baseline))?;
        assert_eq!(SourcePreferences::open(&path)?, settings);
        Ok(())
    }

    #[test]
    fn legacy_settings_migrate_and_reopen_with_toggles_and_order() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("sources.json");
        let long_item = "a".repeat(16_000);
        fs::write(
            &path,
            format!(
                r#"{{"internet_archive":{{"enabled":false,"items":["{long_item}","first"]}}}}"#
            ),
        )?;
        let original = SourcePreferences::open(&path)?;
        assert!(!original.internet_archive_enabled());
        assert_eq!(original.sharing_settings(), SharingSettings::default());
        assert!(original.minerva_scopes().next().is_none());
        assert_eq!(
            original.internet_archive_items(),
            [long_item.as_str(), "first"]
        );

        let mut edited = original.clone();
        assert!(edited.set_enabled(SourceId::InternetArchiveItems, true));
        assert!(edited.move_internet_archive_item("first", 0));
        assert!(!edited.is_enabled(SourceId::GithubReleases));
        edited.save(&path, Some(&original))?;

        let reopened = SourcePreferences::open(&path)?;
        assert_eq!(reopened, edited);
        assert_eq!(reopened.internet_archive_items(), ["first", &long_item]);
        let settings = fs::read_to_string(&path)?;
        assert!(settings.contains(r#""schema_version": 1"#));
        assert!(settings.contains(r#""id": "internet_archive_items""#));
        Ok(())
    }

    #[test]
    fn stale_preferences_cannot_replace_another_save() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("sources.json");
        let original = SourcePreferences::default();
        original.save(&path, None)?;
        let recent = SourcePreferences::from_internet_archive_items(true, vec!["recent".into()])?;
        recent.save(&path, Some(&original))?;
        let stale = SourcePreferences::from_internet_archive_items(false, vec!["stale".into()])?;
        assert!(stale.save(&path, Some(&original)).is_err());
        assert_eq!(SourcePreferences::open(&path)?, recent);
        Ok(())
    }

    #[test]
    fn sharing_limits_round_trip_and_preserve_prior_source_preferences() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("sources.json");
        fs::write(
            &path,
            r#"{"schema_version":1,"sources":[
                {"id":"github_releases","enabled":true},
                {"id":"internet_archive_items","enabled":false,
                 "scope":{"internet_archive_items":["second","first"]}}
            ]}"#,
        )?;
        let original = SourcePreferences::open(&path)?;
        assert_eq!(original.sharing_settings(), SharingSettings::default());
        assert!(original.is_enabled(SourceId::GithubReleases));
        assert!(!original.internet_archive_enabled());
        assert_eq!(original.internet_archive_items(), ["second", "first"]);
        assert!(!original.is_enabled(SourceId::BitTorrentMagnet));
        assert!(original.minerva_scopes().next().is_none());
        assert_eq!(
            original
                .ordered_sources()
                .take(2)
                .map(|(source, _)| source.id)
                .collect::<Vec<_>>(),
            [SourceId::GithubReleases, SourceId::InternetArchiveItems],
        );

        let mut edited = original.clone();
        edited.set_sharing_settings(SharingSettings {
            bytes_per_second: NonZeroU32::new(8_192),
            ratio_limit: std::num::NonZeroU64::new(500).map(RatioLimit::from_thousandths),
        })?;
        edited.save(&path, Some(&original))?;
        assert_eq!(SourcePreferences::open(&path)?, edited);

        let mut stale_source_edit = original.clone();
        assert!(stale_source_edit.set_enabled(SourceId::GithubReleases, false));
        assert!(stale_source_edit.save(&path, Some(&original)).is_err());
        assert_eq!(SourcePreferences::open(&path)?, edited);

        let mut cleared = edited.clone();
        cleared.set_sharing_settings(SharingSettings::default())?;
        cleared.save(&path, Some(&edited))?;
        assert_eq!(SourcePreferences::open(&path)?, original);
        Ok(())
    }

    #[test]
    fn invalid_saved_sharing_limits_do_not_open_as_unrestricted() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("sources.json");
        for limits in [
            r#"{"bytes_per_second":0}"#,
            r#"{"bytes_per_second":1025}"#,
            r#"{"bytes_per_second":4294967296}"#,
            r#"{"ratio_limit":0}"#,
        ] {
            fs::write(
                &path,
                format!(r#"{{"schema_version":1,"sources":[],"sharing":{limits}}}"#),
            )?;
            assert!(SourcePreferences::open(&path).is_err(), "{limits}");
        }
        Ok(())
    }

    #[test]
    fn explicit_github_releases_round_trip_in_source_and_scope_order() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("sources.json");
        let first = GithubReleaseScope::parse("Example/Project@v1")?;
        let second = GithubReleaseScope::parse("example/project@builds/v2")?;
        let mut preferences = SourcePreferences::with_enabled_sources(&[]);
        assert!(!preferences.is_enabled(SourceId::GithubReleases));
        preferences.add_github_release(first.clone())?;
        preferences.add_github_release(second.clone())?;
        assert!(!preferences.has_configured_discovery());
        assert!(preferences.add_github_release(first.clone()).is_err());
        assert!(preferences.set_enabled(SourceId::GithubReleases, true));
        assert!(preferences.move_github_release(&second, 0));
        assert!(preferences.move_source(SourceId::GithubReleases, SourceId::InternetArchiveItems));
        assert!(preferences.has_configured_discovery());
        preferences.save(&path, None)?;

        let reopened = SourcePreferences::open(&path)?;
        assert_eq!(reopened, preferences);
        assert_eq!(reopened.github_releases(), &[second, first]);
        assert_eq!(
            reopened
                .ordered_sources()
                .filter_map(|(source, _)| matches!(
                    source.id,
                    SourceId::GithubReleases | SourceId::InternetArchiveItems
                )
                .then_some(source.id))
                .collect::<Vec<_>>(),
            [SourceId::GithubReleases, SourceId::InternetArchiveItems]
        );
        let targeted = reopened.for_internet_archive_search(vec!["public-item".into()])?;
        assert!(targeted.is_enabled(SourceId::GithubReleases));
        assert!(targeted.github_releases().is_empty());
        assert_eq!(targeted.internet_archive_items(), ["public-item"]);
        Ok(())
    }

    #[test]
    fn minerva_scopes_follow_priority_and_require_enabled_configured_sources() -> io::Result<()> {
        let mut preferences =
            SourcePreferences::with_enabled_sources(&[SourceId::InternetArchiveItems]);
        assert!(preferences.minerva_scopes().next().is_none());
        for id in [
            SourceId::MinervaNoIntro,
            SourceId::MinervaRedump,
            SourceId::MinervaTosec,
            SourceId::MinervaCustom,
        ] {
            assert!(preferences.set_enabled(id, true));
        }
        assert_eq!(
            preferences
                .minerva_scopes()
                .map(|(source, scope)| (source.id, scope))
                .collect::<Vec<_>>(),
            [
                (SourceId::MinervaNoIntro, "no-intro"),
                (SourceId::MinervaRedump, "redump"),
                (SourceId::MinervaTosec, "tosec"),
            ]
        );

        let custom = "path:TOSEC/Vendor/System";
        assert!(preferences.set_minerva_custom_scope(Some(custom))?);
        assert!(preferences.move_source(SourceId::MinervaCustom, SourceId::MinervaNoIntro));
        assert!(preferences.set_enabled(SourceId::MinervaRedump, false));
        assert_eq!(
            preferences
                .minerva_scopes()
                .map(|(source, scope)| (source.id, scope))
                .collect::<Vec<_>>(),
            [
                (SourceId::MinervaCustom, custom),
                (SourceId::MinervaNoIntro, "no-intro"),
                (SourceId::MinervaTosec, "tosec"),
            ]
        );
        assert_eq!(preferences.discovery_routes().count(), 3);
        assert!(preferences.has_configured_discovery());
        assert!(preferences.set_enabled(SourceId::EdgeEmu, true));
        assert!(preferences.move_source(SourceId::EdgeEmu, SourceId::MinervaCustom));
        assert!(matches!(
            preferences.discovery_routes().next(),
            Some(DiscoveryRoute::EdgeEmu)
        ));
        let archive_only = preferences.for_internet_archive_search(vec!["public-item".into()])?;
        assert!(matches!(
            archive_only
                .discovery_routes()
                .collect::<Vec<_>>()
                .as_slice(),
            [DiscoveryRoute::InternetArchive(_)]
        ));
        assert!(archive_only.is_enabled(SourceId::EdgeEmu));
        assert!(preferences.is_enabled(SourceId::EdgeEmu));
        Ok(())
    }

    #[test]
    fn minerva_custom_scope_can_be_edited_and_cleared_in_existing_preferences() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("sources.json");
        fs::write(
            &path,
            r#"{"schema_version":1,"sources":[{"id":"minerva_custom","enabled":false},{"id":"github_releases","enabled":true}]}"#,
        )?;
        let original = SourcePreferences::open(&path)?;
        assert_eq!(original.minerva_custom_scope(), None);
        assert!(original.is_enabled(SourceId::GithubReleases));
        let mut edited = original.clone();
        let first = "path:No-Intro/Demo System";
        assert!(edited.set_minerva_custom_scope(Some(first))?);
        assert!(!edited.set_minerva_custom_scope(Some(first))?);
        assert!(
            edited
                .set_minerva_custom_scope(Some("path:TOSEC/../outside"))
                .is_err()
        );
        assert_eq!(edited.minerva_custom_scope(), Some(first));
        assert!(edited.minerva_scopes().next().is_none());

        let replacement = "path:Redump/Demo System";
        assert!(edited.set_minerva_custom_scope(Some(replacement))?);
        assert!(edited.set_enabled(SourceId::MinervaCustom, true));
        edited.save(&path, Some(&original))?;
        let saved = SourcePreferences::open(&path)?;
        assert_eq!(saved, edited);
        assert_eq!(saved.minerva_custom_scope(), Some(replacement));

        assert!(edited.set_minerva_custom_scope(None)?);
        assert!(!edited.set_minerva_custom_scope(None)?);
        edited.save(&path, Some(&saved))?;
        let cleared = SourcePreferences::open(&path)?;
        assert_eq!(cleared, edited);
        assert!(cleared.is_enabled(SourceId::MinervaCustom));
        assert!(cleared.minerva_scopes().next().is_none());
        Ok(())
    }

    #[test]
    fn invalid_settings_never_become_a_usable_search_configuration() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("sources.json");
        let cases = [
            (
                "duplicate source",
                r#"{"schema_version":1,"sources":[{"id":"internet_archive_items","enabled":true},{"id":"internet_archive_items","enabled":false}]}"#,
            ),
            (
                "wrong scope",
                r#"{"schema_version":1,"sources":[{"id":"github_releases","enabled":true,"scope":{"internet_archive_items":["other-item"]}}]}"#,
            ),
            (
                "MiNERVA custom directory on the wrong source",
                r#"{"schema_version":1,"sources":[{"id":"minerva_tosec","enabled":true,"scope":{"minerva_custom":"path:TOSEC/Demo"}}]}"#,
            ),
            (
                "MiNERVA custom directory requires a directory",
                r#"{"schema_version":1,"sources":[{"id":"minerva_custom","enabled":true,"scope":{"minerva_custom":"tosec"}}]}"#,
            ),
            ("future version", r#"{"schema_version":2,"sources":[]}"#),
            (
                "duplicate scope items",
                r#"{"internet_archive":{"enabled":true,"items":["first","first"]}}"#,
            ),
            (
                "invalid item ID",
                r#"{"internet_archive":{"enabled":true,"items":["../outside"]}}"#,
            ),
        ];
        for (name, json) in cases {
            fs::write(&path, json)?;
            assert!(SourcePreferences::open(&path).is_err(), "{name}");
            assert!(
                SourcePreferences::default().save(&path, None).is_err(),
                "{name}"
            );
            assert_eq!(fs::read_to_string(&path)?, json, "{name}");
        }
        Ok(())
    }
}
