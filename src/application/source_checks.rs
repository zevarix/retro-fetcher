//! Review current listings for exact saved locators, on request.

use std::collections::{HashMap, HashSet};
use std::io::{self, Write};

use crate::discover_command::{DiscoveryProviders, MAX_LISTED_FILES};
use crate::discovery::ListedManifestAsset;
use crate::edgeemu::{EdgeEmu, EdgeEmuAsset};
use crate::github_releases::{GithubReleaseAsset, GithubReleaseScope, GithubReleases};
use crate::internet_archive::{InternetArchive, ItemListing};
use crate::plan::{Plan, ProviderLocator, Rom};
use crate::safe_diagnostic;
use crate::sources::{SourceId, SourcePreferences, SourceReview};
use crate::torrent::TorrentFile;

const MAX_CHECKED_ITEMS: usize = 16;
// Keep the origin preview short enough to leave room for other results in Activity.
const MAX_REPORTED_MANIFEST_ASSETS: usize = 64;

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

pub(super) fn local_locator_review(
    source: &ProviderLocator,
    preferences: &SourcePreferences,
) -> Option<SourceReview> {
    local_review(source.source_id(), preferences).or_else(|| match source {
        ProviderLocator::HttpsManifest(asset)
            if !preferences
                .https_manifests()
                .iter()
                .any(|manifest| manifest.id == asset.manifest_id) =>
        {
            Some(SourceReview::MissingManifest)
        }
        _ => None,
    })
}

#[derive(Clone, Default)]
pub(super) struct CheckedSources {
    rows: Vec<Option<Result<(), SourceReview>>>,
    pending: bool,
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum CheckedScope<'a> {
    InternetArchive(&'a str),
    Github(&'a GithubReleaseScope),
    BitTorrent(&'a TorrentFile),
    EdgeEmu(&'a EdgeEmuAsset),
    HttpsManifest(&'a str),
}

impl<'a> From<&'a ProviderLocator> for CheckedScope<'a> {
    fn from(source: &'a ProviderLocator) -> Self {
        match source {
            ProviderLocator::InternetArchive { item_id, .. } => Self::InternetArchive(item_id),
            ProviderLocator::GithubRelease(asset) => Self::Github(&asset.scope),
            ProviderLocator::BitTorrent(file) => Self::BitTorrent(file),
            ProviderLocator::EdgeEmu(asset) => Self::EdgeEmu(asset),
            ProviderLocator::HttpsManifest(asset) => Self::HttpsManifest(&asset.manifest_id),
        }
    }
}

enum ScopeCheck {
    InternetArchive(HashMap<String, ExactFile>),
    Github {
        release_id: u64,
        assets: HashMap<u64, GithubReleaseAsset>,
        names: HashSet<String>,
    },
    BitTorrent,
    EdgeEmu(EdgeEmuAsset),
    HttpsManifest(HashMap<String, ListedManifestAsset>),
    NeedsReview(SourceReview),
}

struct ExactFile {
    size: Option<u64>,
    md5: Option<String>,
}

impl ScopeCheck {
    fn review(&self, rom: &Rom, source: &ProviderLocator) -> Result<Option<&str>, SourceReview> {
        match (self, source) {
            (Self::NeedsReview(issue), _) => Err(*issue),
            (Self::BitTorrent, ProviderLocator::BitTorrent(_)) => Ok(None),
            (Self::HttpsManifest(files), ProviderLocator::HttpsManifest(saved)) => {
                match files.get(&saved.asset_id) {
                    Some(current) if current.asset == *saved => Ok(Some(&current.host)),
                    Some(_) => Err(SourceReview::Changed),
                    None => Err(SourceReview::Unavailable),
                }
            }
            (Self::EdgeEmu(current), ProviderLocator::EdgeEmu(saved)) => {
                if current == saved {
                    Ok(None)
                } else {
                    Err(SourceReview::Changed)
                }
            }
            (Self::InternetArchive(files), ProviderLocator::InternetArchive { file_path, .. }) => {
                match files.get(file_path) {
                    Some(file) if source.matches_listing(file.size, file.md5.as_deref()) => {
                        Ok(None)
                    }
                    Some(_) => Err(SourceReview::Changed),
                    None => Err(SourceReview::Unavailable),
                }
            }
            (
                Self::Github {
                    release_id,
                    assets,
                    names,
                },
                ProviderLocator::GithubRelease(saved),
            ) => {
                if *release_id != saved.release_id {
                    return Err(SourceReview::Changed);
                }
                match assets.get(&saved.asset_id) {
                    Some(current)
                        if saved == current
                            && rom.github_release_review_reason(current).is_none() =>
                    {
                        Ok(None)
                    }
                    Some(_) => Err(SourceReview::Changed),
                    None if names.contains(&saved.name) => Err(SourceReview::Changed),
                    None => Err(SourceReview::Unavailable),
                }
            }
            _ => Err(SourceReview::CouldNotCheck),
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
        let github = GithubReleases::new();
        self.check_with_providers(
            plan,
            saved_sources,
            preferences,
            output,
            DiscoveryProviders {
                list_item: |id: &str| archive.list_item(id),
                list_release: |scope: &GithubReleaseScope| github.list_release(scope),
            },
        )
    }

    #[cfg(test)]
    pub(super) fn check_with(
        &self,
        plan: &Plan,
        saved_sources: &[bool],
        preferences: &SourcePreferences,
        output: &mut impl Write,
        list_item: impl FnMut(&str) -> io::Result<ItemListing>,
    ) -> io::Result<Self> {
        self.check_with_providers(
            plan,
            saved_sources,
            preferences,
            output,
            DiscoveryProviders {
                list_item,
                list_release: |_: &GithubReleaseScope| Err(io::ErrorKind::NotFound.into()),
            },
        )
    }

    fn check_with_providers(
        &self,
        plan: &Plan,
        saved_sources: &[bool],
        preferences: &SourcePreferences,
        output: &mut impl Write,
        mut providers: DiscoveryProviders<
            impl FnMut(&str) -> io::Result<ItemListing>,
            impl FnMut(&GithubReleaseScope) -> io::Result<crate::github_releases::GithubReleaseListing>,
        >,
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
        let mut github_rate_limited = false;
        let mut edge_emu_rate_limited = false;
        let edge_emu = EdgeEmu::new();
        for (index, _, source) in saved_locators(plan, saved_sources) {
            if checked.review(index).is_some()
                || local_locator_review(source, preferences).is_some()
            {
                continue;
            }
            let scope = CheckedScope::from(source);
            if batch.contains_key(&scope) {
                continue;
            }
            if batch.len() >= MAX_CHECKED_ITEMS {
                checked.pending = true;
                break;
            }

            writeln!(
                output,
                "Checking saved {} scope {:?}",
                source.provider_name(),
                source.scope_label()
            )?;
            output.flush()?;
            let listing = match scope {
                CheckedScope::InternetArchive(item_id) => {
                    (providers.list_item)(item_id).map(|listing| {
                        let count = listing.files.len();
                        let files = listing.files.into_iter().map(|file| {
                            (
                                file.path,
                                ExactFile {
                                    size: file.size,
                                    md5: file.md5,
                                },
                            )
                        });
                        (count, ScopeCheck::InternetArchive(files.collect()))
                    })
                }
                CheckedScope::Github(_) if github_rate_limited => {
                    Ok((0, ScopeCheck::NeedsReview(SourceReview::CouldNotCheck)))
                }
                CheckedScope::Github(scope) => (providers.list_release)(scope).map(|listing| {
                    let count = listing.assets.len();
                    let names = listing
                        .assets
                        .iter()
                        .map(|asset| asset.name.clone())
                        .collect();
                    let assets = listing
                        .assets
                        .into_iter()
                        .map(|asset| (asset.asset_id, asset))
                        .collect();
                    (
                        count,
                        ScopeCheck::Github {
                            release_id: listing.release_id,
                            assets,
                            names,
                        },
                    )
                }),
                CheckedScope::BitTorrent(_) => {
                    writeln!(
                        output,
                        "  BitTorrent metadata is rechecked before payload transfer."
                    )?;
                    Ok((0, ScopeCheck::BitTorrent))
                }
                CheckedScope::EdgeEmu(_) if edge_emu_rate_limited => {
                    Ok((0, ScopeCheck::NeedsReview(SourceReview::CouldNotCheck)))
                }
                CheckedScope::EdgeEmu(saved) => edge_emu
                    .inspect(&saved.candidate)
                    .map(|current| (1, ScopeCheck::EdgeEmu(current))),
                CheckedScope::HttpsManifest(id) => preferences
                    .https_manifests()
                    .iter()
                    .find(|manifest| manifest.id == id)
                    .ok_or_else(|| io::Error::other(SourceReview::MissingManifest.reason()))
                    .and_then(|manifest| manifest.load())
                    .and_then(|listing| {
                        let files = listing
                            .files
                            .into_iter()
                            .map(|entry| {
                                let host = entry.url.host_str().ok_or_else(|| {
                                    io::Error::other(
                                        "HTTPS manifest URL is missing an approved host",
                                    )
                                })?;
                                Ok((
                                    entry.asset.asset_id.clone(),
                                    ListedManifestAsset {
                                        asset: entry.asset,
                                        host: host.to_owned(),
                                    },
                                ))
                            })
                            .collect::<io::Result<HashMap<_, _>>>()?;
                        Ok((files.len(), ScopeCheck::HttpsManifest(files)))
                    }),
            };
            let check = match listing {
                Ok((count, listing)) => {
                    let Some(remaining) = files_left.checked_sub(count) else {
                        checked.pending = true;
                        break;
                    };
                    files_left = remaining;
                    listing
                }
                Err(error) => {
                    writeln!(output, "  {}", safe_diagnostic(&error.to_string()))?;
                    if matches!(scope, CheckedScope::Github(_))
                        && error.kind() == io::ErrorKind::WouldBlock
                    {
                        github_rate_limited = true;
                    }
                    if matches!(scope, CheckedScope::EdgeEmu(_))
                        && error.kind() == io::ErrorKind::WouldBlock
                    {
                        edge_emu_rate_limited = true;
                    }
                    ScopeCheck::NeedsReview(SourceReview::from_listing_error(error.kind()))
                }
            };
            batch.insert(scope, check);
        }
        // Keep per-locator outcomes across batches and release the remote listings.
        let mut checked_manifest_assets = HashSet::new();
        for (index, rom, source) in saved_locators(plan, saved_sources) {
            if let Some(check) = batch.get(&CheckedScope::from(source)) {
                let review = check.review(rom, source);
                if let (Ok(Some(host)), ProviderLocator::HttpsManifest(asset)) = (review, source)
                    && checked_manifest_assets.insert((&asset.manifest_id, &asset.asset_id))
                    && checked_manifest_assets.len() <= MAX_REPORTED_MANIFEST_ASSETS
                {
                    writeln!(
                        output,
                        "  Manifest {:?} asset {:?}, approved initial HTTPS host {host:?}",
                        asset.manifest_id, asset.asset_id,
                    )?;
                }
                checked.rows[index] = Some(review.map(|_| ()));
            }
        }
        let omitted = checked_manifest_assets
            .len()
            .saturating_sub(MAX_REPORTED_MANIFEST_ASSETS);
        if omitted != 0 {
            writeln!(output, "  Checked {omitted} more HTTPS manifest assets.")?;
        }
        if checked.pending {
            writeln!(
                output,
                "More saved scopes remain unchecked. Choose Check next saved sources to continue."
            )?;
        }
        output.flush()?;
        Ok(checked)
    }
}

fn saved_locators<'a>(
    plan: &'a Plan,
    saved: &'a [bool],
) -> impl Iterator<Item = (usize, &'a Rom, &'a ProviderLocator)> {
    plan.sets()
        .iter()
        .flat_map(|set| &set.roms)
        .zip(saved)
        .enumerate()
        .filter_map(|(index, (rom, saved))| {
            rom.source
                .as_ref()
                .filter(|_| *saved)
                .map(|source| (index, rom, source))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::https_manifest::{HttpsManifestAsset, HttpsManifestScope};
    use crate::internet_archive::ListedFile;

    #[test]
    fn reopened_manifest_selections_report_the_current_approved_host() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let dat = directory.path().join("catalog.dat");
        let manifest_path = directory.path().join("machine-manifest-secret.json");
        let portable = directory.path().join("approved.json");
        let digest = "a".repeat(64);
        std::fs::write(
            &dat,
            format!(
                r#"<datafile><game name="Example">
                <rom name="a.bin" size="4" sha256="{digest}"/>
                <rom name="a.bin" size="4" sha256="{digest}"/>
                <rom name="changed.bin" size="4" sha256="{digest}"/>
                <rom name="missing.bin" size="4" sha256="{digest}"/>
                </game></datafile>"#
            ),
        )?;
        let mut plan = Plan::open_dat(&dat)?;
        for (rom, id) in plan.sets_mut()[0]
            .roms
            .iter_mut()
            .zip(["original", "original", "changed", "missing"])
        {
            rom.source = Some(ProviderLocator::HttpsManifest(HttpsManifestAsset {
                manifest_id: "example".into(),
                asset_id: id.into(),
                name: rom.name.clone(),
                size: 4,
                sha256: digest.clone(),
            }));
        }
        plan.upgrade();
        plan.save(&portable)?;
        let reopened = Plan::open(&portable)?;
        let bytes = std::fs::read(&portable)?;

        let original = "first.files.example.test";
        let rotated = "renewed.files.example.test";
        let unverified = "changed.files.example.test";
        let mut preferences = SourcePreferences::default();
        preferences.add_https_manifest(HttpsManifestScope {
            id: "example".into(),
            path: manifest_path.clone(),
            hosts: [original, rotated, unverified].map(str::to_owned).into(),
        })?;
        preferences.set_enabled(SourceId::CustomHttps, true);

        let mut checked = CheckedSources::default();
        for (host, old_host) in [(original, rotated), (rotated, original)] {
            std::fs::write(
                &manifest_path,
                serde_json::to_vec(&serde_json::json!({
                    "schema_version": 1,
                    "id": "example",
                    "files": [
                        {"id": "original", "name": "a.bin", "size": 4, "sha256": digest,
                         "url": format!("https://{host}/signed-download?secret=local-token")},
                        {"id": "changed", "name": "changed.bin", "size": 5, "sha256": digest,
                         "url": format!("https://{unverified}/private-path")}
                    ]
                }))?,
            )?;
            let mut output = Vec::new();
            checked =
                checked.check_with(&reopened, &[true; 4], &preferences, &mut output, |_| {
                    panic!("Saved manifest review must not request Internet Archive")
                })?;
            assert_eq!(checked.review(0), Some(Ok(())));
            assert_eq!(checked.review(1), Some(Ok(())));
            assert_eq!(checked.review(2), Some(Err(SourceReview::Changed)));
            assert_eq!(checked.review(3), Some(Err(SourceReview::Unavailable)));
            let output = String::from_utf8(output).unwrap();
            let expected = format!(
                r#"Manifest "example" asset "original", approved initial HTTPS host "{host}""#
            );
            assert_eq!(output.matches(&expected).count(), 1);
            for private in [
                old_host,
                unverified,
                "signed-download",
                "local-token",
                "machine-manifest-secret.json",
            ] {
                assert!(!output.contains(private));
            }
        }

        preferences.set_enabled(SourceId::CustomHttps, false);
        let mut output = Vec::new();
        let disabled =
            checked.check_with(&reopened, &[true; 4], &preferences, &mut output, |_| {
                panic!("Disabled manifest review must not request Internet Archive")
            })?;
        assert_eq!(disabled.review(0), None);
        assert!(output.is_empty());
        assert_eq!(std::fs::read(&portable)?, bytes);
        Ok(())
    }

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
        let preferences =
            SourcePreferences::with_enabled_sources(&[SourceId::InternetArchiveItems]);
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

        let preferences =
            SourcePreferences::with_enabled_sources(&[SourceId::InternetArchiveItems]);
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

    #[test]
    fn rechecks_saved_github_asset_identity_without_editing_the_plan() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("catalog.dat");
        std::fs::write(
            &path,
            r#"<datafile><game name="Sample"><rom name="a.bin" size="4" md5="0123456789abcdef0123456789abcdef"/></game></datafile>"#,
        )?;
        let mut plan = Plan::open_dat(&path)?;
        let scope = GithubReleaseScope::parse("example/project@v1")?;
        let saved = GithubReleaseAsset {
            scope: scope.clone(),
            release_id: 12,
            asset_id: 13,
            name: "a.bin".into(),
            size: 4,
            sha256: None,
        };
        plan.sets_mut()[0].roms[0].source = Some(ProviderLocator::GithubRelease(saved.clone()));
        let mut preferences = SourcePreferences::default();
        preferences.set_enabled(SourceId::GithubReleases, true);
        let checked = CheckedSources::default().check_with_providers(
            &plan,
            &[true],
            &preferences,
            &mut Vec::new(),
            DiscoveryProviders {
                list_item: |_: &str| Err(io::ErrorKind::NotFound.into()),
                list_release: |requested: &GithubReleaseScope| {
                    assert_eq!(requested, &scope);
                    let mut replacement = saved.clone();
                    replacement.asset_id += 1;
                    Ok(crate::github_releases::GithubReleaseListing {
                        scope: scope.clone(),
                        release_id: saved.release_id,
                        assets: vec![replacement],
                    })
                },
            },
        )?;
        assert_eq!(checked.review(0), Some(Err(SourceReview::Changed)));
        assert_eq!(
            plan.sets()[0].roms[0].source.as_ref(),
            Some(&ProviderLocator::GithubRelease(saved))
        );
        Ok(())
    }
}
