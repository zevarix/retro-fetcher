//! System magnets are published on the parent page. Use the validated
//! metainfo as the file index only on the explicit peer-checking path.
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::io;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use super::{BatchSearch, DirectoryIndex, Scope, SearchNames, SearchResults, directory};
use crate::discovery_diagnostics::{DiscoverySourcePhase, copy_catalog_error};
use crate::torrent::catalog_batch::MetadataCache;

/// One Find operation can cover several DATs. Do not persist provider failures
/// or peer metadata in a saved plan, a session, or an unrelated search.
#[derive(Default)]
pub struct DiscoveryCache {
    parents: BTreeMap<&'static str, io::Result<BTreeMap<String, Option<String>>>>,
    pub(crate) metadata: MetadataCache,
    limited: bool,
    pub(crate) observations: Vec<String>,
}

impl DiscoveryCache {
    /// Move the last catalog's request counts and timings into the operation
    /// summary before per-file diagnostics displace them from the activity log.
    pub fn take_observations(&mut self) -> Vec<String> {
        std::mem::take(&mut self.observations)
    }

    fn parent(
        &mut self,
        group: &'static str,
        agent: &ureq::Agent,
        stopped: &AtomicBool,
        before: &mut dyn FnMut(DiscoverySourcePhase) -> io::Result<()>,
    ) -> io::Result<&BTreeMap<String, Option<String>>> {
        let record = match self.parents.entry(group) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                before(DiscoverySourcePhase::Listing)?;
                let start = Instant::now();
                let result = directory::fetch_observed(
                    agent,
                    group,
                    directory::DIRECTORY_TIMEOUT,
                    stopped,
                    None,
                );
                let details = match &result {
                    Ok(index) => format!(
                        "{} decoded bytes, {} systems",
                        index.decoded_bytes,
                        index.systems.len()
                    ),
                    Err(error) => format!("failed ({:?})", error.kind()),
                };
                self.observations.push(format!(
                    "MiNERVA {group} directory: {details} in {} ms.",
                    start.elapsed().as_millis()
                ));
                entry.insert(result.map(|index| index.systems))
            }
        };
        record.as_ref().map_err(copy_catalog_error)
    }
}

impl BatchSearch {
    pub(crate) fn search_catalog(
        &mut self,
        cache: &mut DiscoveryCache,
        stopped: &AtomicBool,
        rom: &str,
        set: &str,
        scope: &str,
        before: &mut dyn FnMut(DiscoverySourcePhase) -> io::Result<()>,
    ) -> io::Result<Option<SearchResults>> {
        if cache.limited {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let result = self.search_system(cache, stopped, rom, set, scope, before);
        if result
            .as_ref()
            .is_err_and(|error| error.kind() == io::ErrorKind::WouldBlock)
        {
            cache.limited = true;
        }
        result
    }

    fn search_system(
        &mut self,
        cache: &mut DiscoveryCache,
        stopped: &AtomicBool,
        rom: &str,
        set: &str,
        input: &str,
        before: &mut dyn FnMut(DiscoverySourcePhase) -> io::Result<()>,
    ) -> io::Result<Option<SearchResults>> {
        let scope = Scope::parse(input)?;
        let Some(system) = scope.directory.or(self.no_intro_directory.as_deref()) else {
            return self.search_fallback(rom, set, input, before);
        };
        let root = system.split('/').next().ok_or_else(super::invalid_scope)?;
        let group = scope.group;
        let path = format!("{group}/{system}");
        if !self.directories.contains_key(&path) {
            let parent = cache.parent(group, &self.agent, stopped, before)?;
            match parent.get(root).cloned() {
                Some(Some(hash)) if !self.check_torrents => {
                    before(DiscoverySourcePhase::Listing)?;
                    let start = Instant::now();
                    let index = directory::fetch_observed(
                        &self.agent,
                        &path,
                        directory::DIRECTORY_TIMEOUT,
                        stopped,
                        Some(&hash),
                    );
                    if let Ok(index) = &index {
                        cache.observations.push(format!(
                            "MiNERVA {group} files: {} decoded bytes in {} ms.",
                            index.decoded_bytes,
                            start.elapsed().as_millis(),
                        ));
                    }
                    self.directories.insert(path.clone(), index);
                }
                Some(Some(hash)) => {
                    let start = Instant::now();
                    let (listing, fetched) = cache.metadata.resolve(&hash, stopped, before)?;
                    let index = DirectoryIndex::from_torrent(listing, &path, stopped);
                    cache.observations.push(format!(
                        "MiNERVA {group} metadata: {} ({} bytes), {} files, {} ms.",
                        if fetched { "resolved" } else { "reused" },
                        listing.torrent_bytes.len(),
                        listing.info.iter_file_details().count(),
                        start.elapsed().as_millis()
                    ));
                    self.directories.insert(path.clone(), index);
                }
                Some(None) => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "MiNERVA system has no unambiguous whole-directory magnet",
                    ));
                }
                None if scope.directory.is_none()
                    && cache.parents.values().any(|result| {
                        result
                            .as_ref()
                            .is_ok_and(|systems| systems.contains_key(root))
                    }) =>
                {
                    // A recognized platform has no equivalent system in this group.
                    // A group-wide title hit cannot establish the missing system identity.
                    return Ok(Some(SearchResults {
                        candidates: Vec::new(),
                        truncated: false,
                    }));
                }
                None => return self.search_fallback(rom, set, input, before),
            }
        }
        let index = self.directories[&path]
            .as_ref()
            .map_err(copy_catalog_error)?;
        let names = SearchNames::new(rom, set)?;
        let mut budget = directory::MAX_DIRECTORY_ROWS;
        // Unknown completeness is a provider result, never a reason to
        // issue one global search per missing file or defer the entire DAT.
        Ok(Some(index.search(&names, &mut budget).unwrap_or_else(
            || SearchResults {
                candidates: Vec::new(),
                truncated: true,
            },
        )))
    }
}
