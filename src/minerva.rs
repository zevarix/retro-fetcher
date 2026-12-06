//! Read-only candidate discovery through the MiNERVA catalog.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fmt;
use std::io::{self, ErrorKind, Read};
use std::time::{Duration, Instant};

use serde::de::{self, IgnoredAny, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use sha2::{Digest, Sha256};

use crate::discovery_diagnostics::{
    DiscoveryProblem, DiscoverySourcePhase, certificate_error, copy_catalog_error,
    is_certificate_error,
};
use crate::download::portable_relative_path;
use crate::package::ArchiveFormat;
use crate::torrent::reviewed_selection;

mod directory;

use directory::DirectoryIndex;

const SEARCH_URL: &str = "https://minerva-archive.org/v1/api/rom/search";
const MAX_QUERY_BYTES: usize = 1024;
const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const PAGE_SIZE: usize = 100;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const BATCH_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_BATCH_REQUESTS: usize = 32;
const MAX_BATCH_ROW_CHECKS: usize = 500_000;

#[derive(Debug)]
pub(crate) struct SearchResults {
    pub(crate) candidates: Vec<Candidate>,
    // A bounded page or rejected matching identity can hide another match.
    pub(crate) truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub(crate) path: String,
    pub(crate) info_hash: String,
    pub(crate) file_index: Option<usize>,
    pub(crate) id: u64,
    pub(crate) origin: CandidateOrigin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CandidateOrigin {
    Targeted,
    Directory,
}

impl Candidate {
    pub(crate) fn key(&self) -> String {
        if self.origin == CandidateOrigin::Targeted
            && let Some(index) = self.file_index
        {
            return format!("{}:{}:{index}", self.id, self.info_hash);
        }

        // A fresh directory lookup must preserve the row's exact path and
        // the file index when its magnet specifies one.
        let path = hex::encode(Sha256::digest(self.path.as_bytes()));
        match self.file_index {
            Some(index) => format!("{}:{}:{path}:{index}:directory", self.id, self.info_hash),
            None => format!("{}:{}:{path}:directory", self.id, self.info_hash),
        }
    }
}

pub(crate) fn validate_custom_scope(input: &str) -> io::Result<()> {
    if Scope::parse(input)?.directory.is_none() {
        return Err(invalid_scope());
    }
    Ok(())
}

/// Search catalog metadata for a DAT row without resolving or contacting peers.
pub(crate) fn search(rom_name: &str, set_name: &str, scope: &str) -> io::Result<SearchResults> {
    let scope = Scope::parse(scope)?;
    let names = SearchNames::new(rom_name, set_name)?;
    let queries = names.queries()?;
    let agent = search_agent();
    let mut matches = SearchMatches::default();
    for query in queries.into_iter().flatten() {
        let page = search_page(&agent, &query, scope.group, REQUEST_TIMEOUT)?;
        matches.add_page(&page, &scope, &names);
    }
    Ok(matches.into_results())
}

/// Reuse catalog pages for one batch across rows and directory scopes.
pub(crate) struct BatchSearch {
    agent: ureq::Agent,
    deadline: Instant,
    // One entry per attempted request, including failures, with each page limited to 100
    // rows from at most 2 MiB of JSON. Directory and DAT row filters are applied on lookup.
    pages: BTreeMap<(&'static str, String), io::Result<CatalogPage>>,
    directories: BTreeMap<String, io::Result<DirectoryIndex>>,
    no_intro_directory: Option<String>,
    remaining_row_checks: usize,
}

impl BatchSearch {
    pub(crate) fn new(catalog_name: Option<&str>) -> Self {
        Self {
            agent: search_agent(),
            deadline: Instant::now() + BATCH_TIMEOUT,
            pages: BTreeMap::new(),
            directories: BTreeMap::new(),
            // No-Intro's canonical platform titles match the system directory
            // names. Other catalog titles can describe arbitrary subdivisions.
            no_intro_directory: catalog_name
                .filter(|name| {
                    name.contains(" - ")
                        && !name.contains('/')
                        && portable_relative_path(name).is_some()
                })
                .map(str::to_owned),
            remaining_row_checks: MAX_BATCH_ROW_CHECKS,
        }
    }

    /// Return `None` if a missing page could not be fetched within the batch budgets.
    pub(crate) fn search(
        &mut self,
        rom_name: &str,
        set_name: &str,
        scope: &str,
    ) -> io::Result<Option<SearchResults>> {
        self.search_observed(rom_name, set_name, scope, &mut |_| Ok(()))
    }

    /// Observe actual requests while retaining the same per-batch cache and limits.
    pub(crate) fn search_observed(
        &mut self,
        rom_name: &str,
        set_name: &str,
        scope: &str,
        before_request: &mut dyn FnMut(DiscoverySourcePhase) -> io::Result<()>,
    ) -> io::Result<Option<SearchResults>> {
        self.search_using(
            rom_name,
            set_name,
            scope,
            before_request,
            directory::fetch,
            search_page,
        )
    }

    fn search_using(
        &mut self,
        rom_name: &str,
        set_name: &str,
        scope: &str,
        before_request: &mut dyn FnMut(DiscoverySourcePhase) -> io::Result<()>,
        mut fetch_directory: impl FnMut(&ureq::Agent, &str, Duration) -> io::Result<DirectoryIndex>,
        mut fetch_page: impl FnMut(&ureq::Agent, &str, &str, Duration) -> io::Result<CatalogPage>,
    ) -> io::Result<Option<SearchResults>> {
        match self.search_directory(rom_name, set_name, scope, |agent, path, timeout| {
            before_request(DiscoverySourcePhase::Listing)?;
            fetch_directory(agent, path, timeout)
        }) {
            Ok(Some(results)) => return Ok(Some(results)),
            Err(error)
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted)
                    || DiscoveryProblem::from_error(&error)
                        == DiscoveryProblem::CertificateValidation =>
            {
                return Err(error);
            }
            // The targeted API still works for systems without usable directory
            // pages. Cache a failed directory attempt as well as a successful one.
            _ => {}
        }
        self.search_with(rom_name, set_name, scope, |agent, query, group, timeout| {
            before_request(DiscoverySourcePhase::Lookup)?;
            fetch_page(agent, query, group, timeout)
        })
    }

    fn search_directory(
        &mut self,
        rom_name: &str,
        set_name: &str,
        scope: &str,
        mut fetch: impl FnMut(&ureq::Agent, &str, Duration) -> io::Result<DirectoryIndex>,
    ) -> io::Result<Option<SearchResults>> {
        let scope = Scope::parse(scope)?;
        let directory = scope.directory.or_else(|| {
            (scope.group == "No-Intro")
                .then_some(self.no_intro_directory.as_deref())
                .flatten()
        });
        let Some(directory) = directory else {
            return Ok(None);
        };
        let directory = format!("{}/{directory}", scope.group);
        let at_limit = self.directories.len() + self.pages.len() >= MAX_BATCH_REQUESTS;
        let index = match self.directories.entry(directory) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let remaining = self.deadline.saturating_duration_since(Instant::now());
                if at_limit || remaining.is_zero() {
                    return Ok(None);
                }
                let index = fetch(&self.agent, entry.key(), remaining.min(REQUEST_TIMEOUT));
                entry.insert(index)
            }
        };
        let index = index.as_ref().map_err(copy_catalog_error)?;
        let names = SearchNames::new(rom_name, set_name)?;
        Ok(index.search(&names, &mut self.remaining_row_checks))
    }

    fn search_with(
        &mut self,
        rom_name: &str,
        set_name: &str,
        scope: &str,
        mut fetch_page: impl FnMut(&ureq::Agent, &str, &str, Duration) -> io::Result<CatalogPage>,
    ) -> io::Result<Option<SearchResults>> {
        if self.remaining_row_checks == 0 {
            return Ok(None);
        }
        let scope = Scope::parse(scope)?;
        let names = SearchNames::new(rom_name, set_name)?;
        let mut matches = SearchMatches::default();

        for query in names.queries()?.into_iter().flatten() {
            let at_page_limit = self.pages.len() + self.directories.len() >= MAX_BATCH_REQUESTS;
            let page = match self.pages.entry((scope.group, query)) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    let remaining = self.deadline.saturating_duration_since(Instant::now());
                    if at_page_limit || remaining.is_zero() {
                        return Ok(None);
                    }
                    let (group, query) = entry.key();
                    let fetched =
                        fetch_page(&self.agent, query, group, remaining.min(REQUEST_TIMEOUT));
                    entry.insert(fetched)
                }
            };
            let page = page.as_ref().map_err(copy_catalog_error)?;
            let Some(remaining) = self.remaining_row_checks.checked_sub(page.rows.len()) else {
                return Ok(None);
            };
            self.remaining_row_checks = remaining;
            matches.add_page(page, &scope, &names);
        }

        Ok(Some(matches.into_results()))
    }
}

fn search_agent() -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(5)))
        .user_agent(concat!("retro-fetcher/", env!("CARGO_PKG_VERSION")))
        .build();
    ureq::Agent::new_with_config(config)
}

struct Scope<'a> {
    group: &'static str,
    directory: Option<&'a str>,
}

impl<'a> Scope<'a> {
    fn parse(input: &'a str) -> io::Result<Self> {
        let (group, directory) = if let Some(path) = input.strip_prefix("path:") {
            let (group, directory) = path.split_once('/').ok_or_else(invalid_scope)?;
            portable_relative_path(path).ok_or_else(invalid_scope)?;
            (group, Some(directory))
        } else {
            (input, None)
        };
        let group = ["No-Intro", "Redump", "TOSEC"]
            .into_iter()
            .find(|canonical| canonical.eq_ignore_ascii_case(group))
            .ok_or_else(invalid_scope)?;
        Ok(Self { group, directory })
    }

    fn contains(&self, path: &str) -> bool {
        let Some((group, relative_path)) = path.split_once('/') else {
            return false;
        };
        group == self.group
            && self.directory.is_none_or(|directory| {
                relative_path
                    .strip_prefix(directory)
                    .is_some_and(|suffix| suffix.starts_with('/'))
            })
    }
}

fn invalid_scope() -> io::Error {
    io::Error::new(
        ErrorKind::InvalidInput,
        "Choose a MiNERVA scope of no-intro, redump, tosec, or path:<group>/<directory>",
    )
}

struct SearchNames<'a> {
    rom_basename: &'a str,
    rom_stem: &'a str,
    set_name: &'a str,
}

pub(crate) fn rom_search_names<'a>(rom: &'a str, set: &str) -> Option<(&'a str, &'a str)> {
    let basename = rom.rsplit(['/', '\\']).next()?;
    let stem = basename
        .rsplit_once('.')
        .map(|(stem, _)| stem)
        .filter(|stem| !stem.is_empty())
        .unwrap_or(basename);
    [basename, stem, set]
        .into_iter()
        .all(|name| !name.trim().is_empty() && !name.chars().any(char::is_control))
        .then_some((basename, stem))
}

impl<'a> SearchNames<'a> {
    fn new(rom_name: &'a str, set_name: &'a str) -> io::Result<Self> {
        let (rom_basename, rom_stem) = rom_search_names(rom_name, set_name).ok_or_else(|| {
            io::Error::new(
                ErrorKind::InvalidInput,
                "MiNERVA search needs nonempty DAT names without control characters",
            )
        })?;
        Ok(Self {
            rom_basename,
            rom_stem,
            set_name,
        })
    }

    fn queries(&self) -> io::Result<[Option<String>; 2]> {
        if self.rom_stem.len() > MAX_QUERY_BYTES || self.set_name.len() > MAX_QUERY_BYTES {
            return Err(query_too_long());
        }
        let rom = self.rom_stem.to_lowercase();
        let set = self.set_name.to_lowercase();
        if rom.len() > MAX_QUERY_BYTES || set.len() > MAX_QUERY_BYTES {
            return Err(query_too_long());
        }
        let other = (set != rom).then_some(set);
        Ok([Some(rom), other])
    }

    fn matches(&self, basename: &str) -> bool {
        basename.eq_ignore_ascii_case(self.rom_basename)
            || (ArchiveFormat::for_member(basename, self.rom_basename).is_some()
                && basename.rsplit_once('.').is_some_and(|(stem, _)| {
                    stem.eq_ignore_ascii_case(self.rom_stem)
                        || stem.eq_ignore_ascii_case(self.set_name)
                }))
    }
}

fn query_too_long() -> io::Error {
    io::Error::new(
        ErrorKind::InvalidInput,
        "A MiNERVA search term exceeds the 1024-byte limit",
    )
}

fn search_page(
    agent: &ureq::Agent,
    query: &str,
    group: &str,
    timeout: Duration,
) -> io::Result<CatalogPage> {
    let mut response = agent
        .get(SEARCH_URL)
        .header("Accept", "application/json")
        .query("query", query)
        .query("offset", "0")
        .query("group", group)
        .config()
        .timeout_global(Some(timeout))
        .build()
        .call()
        .map_err(|error| {
            let kind = match &error {
                ureq::Error::Timeout(_) => ErrorKind::TimedOut,
                ureq::Error::HostNotFound => ErrorKind::HostUnreachable,
                ureq::Error::ConnectionFailed => ErrorKind::ConnectionAborted,
                ureq::Error::Io(error) => error.kind(),
                _ => ErrorKind::Other,
            };
            if is_certificate_error(&error) {
                return certificate_error(
                    kind,
                    "MiNERVA catalog search: TLS certificate validation failed".into(),
                );
            }
            io::Error::new(
                kind,
                format!("Could not reach MiNERVA catalog search ({kind})"),
            )
        })?;
    let status = response.status().as_u16();
    if status != 200 {
        let kind = match status {
            300..=399 => ErrorKind::InvalidData,
            401 | 403 => ErrorKind::PermissionDenied,
            408 => ErrorKind::TimedOut,
            429 => ErrorKind::WouldBlock,
            500..=599 => ErrorKind::ConnectionAborted,
            _ => ErrorKind::Other,
        };
        return Err(io::Error::new(
            kind,
            format!("MiNERVA catalog search returned HTTP {status}"),
        ));
    }
    read_page(response.body_mut().as_reader())
}

fn read_page(body: impl Read) -> io::Result<CatalogPage> {
    let mut bytes = Vec::new();
    body.take(MAX_RESPONSE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| io::Error::new(error.kind(), "Could not read MiNERVA catalog results"))?;
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "MiNERVA catalog search response exceeds the 2 MiB limit",
        ));
    }
    serde_json::from_slice(&bytes).map_err(|error| {
        // Serde's diagnostics may echo fields from the remote response.
        io::Error::new(
            ErrorKind::InvalidData,
            format!(
                "Invalid MiNERVA catalog search response at line {}, column {}",
                error.line(),
                error.column()
            ),
        )
    })
}

#[derive(Debug)]
struct CatalogPage {
    rows: Vec<CatalogRow>,
    truncated: bool,
}

impl<'de> Deserialize<'de> for CatalogPage {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct PageVisitor;

        impl<'de> Visitor<'de> for PageVisitor {
            type Value = CatalogPage;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a MiNERVA catalog result array")
            }

            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> Result<CatalogPage, A::Error> {
                let mut rows = Vec::new();
                while rows.len() < PAGE_SIZE {
                    let Some(row) = sequence.next_element()? else {
                        return Ok(CatalogPage {
                            rows,
                            truncated: false,
                        });
                    };
                    rows.push(row);
                }
                // The website uses the 101st row to indicate another page is available.
                let truncated = sequence.next_element::<IgnoredAny>()?.is_some();
                if truncated && sequence.next_element::<IgnoredAny>()?.is_some() {
                    return Err(de::Error::custom("too many MiNERVA catalog rows"));
                }
                Ok(CatalogPage { rows, truncated })
            }
        }

        deserializer.deserialize_seq(PageVisitor)
    }
}

#[derive(Debug, Deserialize)]
struct CatalogRow {
    id: u64,
    full_path: String,
    magnet: Option<String>,
    so_id: Option<u64>,
}

impl CatalogRow {
    fn matches(&self, scope: &Scope<'_>, names: &SearchNames<'_>) -> bool {
        let path = self.full_path.strip_prefix("./").unwrap_or(&self.full_path);
        let Some((_, basename)) = path.rsplit_once('/') else {
            return false;
        };
        scope.contains(path) && names.matches(basename)
    }

    fn candidate(&self) -> Option<Candidate> {
        if self.id == 0 {
            return None;
        }
        portable_relative_path(self.full_path.strip_prefix("./")?)?;
        let explicit_index = match self.so_id {
            Some(index) => Some(usize::try_from(index).ok()?),
            None => None,
        };
        let (info_hash, file_index) =
            reviewed_selection(self.magnet.as_deref()?, explicit_index).ok()?;
        Some(Candidate {
            path: self.full_path.clone(),
            info_hash,
            file_index: Some(file_index),
            id: self.id,
            origin: CandidateOrigin::Targeted,
        })
    }
}

#[derive(Default)]
struct SearchMatches {
    candidates: BTreeMap<u64, Option<Candidate>>,
    truncated: bool,
}

impl SearchMatches {
    fn add_page(&mut self, page: &CatalogPage, scope: &Scope<'_>, names: &SearchNames<'_>) {
        self.truncated |= page.truncated;
        for row in page.rows.iter().filter(|row| row.matches(scope, names)) {
            let candidate = row.candidate();
            self.truncated |= candidate.is_none();
            // Repeated in-scope rows must all supply the same valid selection.
            self.candidates
                .entry(row.id)
                .and_modify(|prior| {
                    if *prior != candidate {
                        *prior = None;
                        self.truncated = true;
                    }
                })
                .or_insert(candidate);
        }
    }

    fn into_results(self) -> SearchResults {
        SearchResults {
            candidates: self.candidates.into_values().flatten().collect(),
            truncated: self.truncated,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

    fn candidate_fixture(id: u64, path: &str, index: u64) -> Value {
        json!({
            "id": id,
            "full_path": path,
            "magnet": format!("magnet:?xt=urn:btih:{HASH}&tr=ignored"),
            "so_id": index,
        })
    }

    fn parse_page(rows: &[Value]) -> CatalogPage {
        read_page(serde_json::to_vec(rows).unwrap().as_slice()).unwrap()
    }

    #[test]
    fn queries_use_the_rom_basename_stem_and_distinct_set_name() {
        let names = SearchNames::new("parent\\nested/Entry (USA).BIN", "Set & More").unwrap();
        assert_eq!(
            names.queries().unwrap(),
            [Some("entry (usa)".into()), Some("set & more".into())]
        );
        let same = SearchNames::new("Entry (USA).BIN", "ENTRY (usa)").unwrap();
        assert_eq!(same.queries().unwrap(), [Some("entry (usa)".into()), None]);
        assert!(SearchNames::new("path/", "Set").is_err());
        assert!(SearchNames::new("Entry.bin", "Set\nName").is_err());
        let over_limit = "A".repeat(MAX_QUERY_BYTES + 1);
        let names = SearchNames::new("Entry.bin", &over_limit).unwrap();
        assert_eq!(names.queries().unwrap_err().kind(), ErrorKind::InvalidInput);
    }

    #[test]
    fn indexed_batch_reuses_one_system_directory_across_hits_and_misses() {
        let fixture = format!(
            "<div class='dir'><div class='entry' data-name='found.zip'>\
             <a href='/rom?id=41'>Found.zip</a><a href='magnet:?xt=urn:btih:{HASH}'>Magnet</a></div></div>",
        );
        let mut batch = BatchSearch::new(Some("Example - Portable"));
        let mut requests = Vec::new();
        for (rom, set, expected) in [
            ("Found.gb", "Found", 1),
            ("Missing.gb", "Missing", 0),
            ("FOUND.gb", "Found", 1),
        ] {
            let results = batch
                .search_directory(rom, set, "no-intro", |_, path, _| {
                    requests.push(path.to_owned());
                    directory::read_directory(fixture.as_bytes(), path)
                })
                .unwrap()
                .unwrap();
            assert_eq!(results.candidates.len(), expected);
        }
        assert_eq!(requests, ["No-Intro/Example - Portable"]);
        assert!(
            batch
                .search_directory("Found.gb", "Found", "redump", |_, _, _| {
                    panic!("Unknown Redump layout should use the existing targeted API")
                })
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn observed_batch_reports_actual_listing_and_lookup_requests_but_not_cache_hits()
    -> io::Result<()> {
        use std::cell::RefCell;
        let events = RefCell::new(Vec::new());
        let mut batch = BatchSearch::new(None);
        for _ in 0..2 {
            let result = batch
                .search_using(
                    "Entry.bin",
                    "Entry",
                    "path:no-intro/Example",
                    &mut |phase| {
                        events.borrow_mut().push(match phase {
                            DiscoverySourcePhase::Listing => "listing wait",
                            DiscoverySourcePhase::Lookup => "lookup wait",
                        });
                        Ok(())
                    },
                    |_, _, _| {
                        assert_eq!(events.borrow().last(), Some(&"listing wait"));
                        events.borrow_mut().push("listing request");
                        Err(io::ErrorKind::NotFound.into())
                    },
                    |_, _, _, _| {
                        assert_eq!(events.borrow().last(), Some(&"lookup wait"));
                        events.borrow_mut().push("lookup request");
                        Ok(parse_page(&[candidate_fixture(
                            41,
                            "./No-Intro/Example/Entry.bin",
                            0,
                        )]))
                    },
                )?
                .expect("the fixture supplies a complete cached lookup");
            assert_eq!(result.candidates.len(), 1);
        }
        assert_eq!(
            *events.borrow(),
            [
                "listing wait",
                "listing request",
                "lookup wait",
                "lookup request"
            ]
        );
        Ok(())
    }

    #[test]
    fn stopping_before_a_directory_request_does_not_start_a_fallback_lookup() {
        let mut batch = BatchSearch::new(None);
        let mut phases = Vec::new();
        let error = batch
            .search_using(
                "Entry.bin",
                "Entry",
                "path:no-intro/Example",
                &mut |phase| {
                    phases.push(phase);
                    Err(io::ErrorKind::Interrupted.into())
                },
                |_, _, _| panic!("stop must prevent the directory request"),
                |_, _, _, _| panic!("stop must prevent the targeted fallback request"),
            )
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(phases, [DiscoverySourcePhase::Listing]);
    }

    #[test]
    fn scope_uses_canonical_groups_and_requires_a_relative_directory() {
        for (input, expected) in [
            ("no-intro", "No-Intro"),
            ("redump", "Redump"),
            ("tosec", "TOSEC"),
        ] {
            assert_eq!(Scope::parse(input).unwrap().group, expected);
        }
        for input in [
            "anything",
            "https://minerva-archive.org/",
            "path:No-Intro",
            "path:No-Intro/",
            "path:No-Intro/../other",
            "path:/No-Intro/System",
            "path:No-Intro//System",
            "path:No-Intro/System\\Other",
            "path:Other/System",
            "path:No-Intro/System/",
        ] {
            assert_eq!(
                Scope::parse(input).err().unwrap().kind(),
                ErrorKind::InvalidInput,
                "{input}"
            );
        }
    }

    #[test]
    fn accepts_only_exact_basename_evidence_inside_the_selected_directory() {
        let page = parse_page(&[
            candidate_fixture(1, "./No-Intro/System/ENTRY.bin", 0),
            candidate_fixture(2, "./No-Intro/System/Entry.ZIP", 2),
            candidate_fixture(3, "./No-Intro/System/Nested/Set.7Z", 3),
            candidate_fixture(4, "./No-Intro/System Two/Entry.bin", 4),
            candidate_fixture(5, "./Redump/System/Entry.bin", 5),
            candidate_fixture(6, "./No-Intro/System/../Entry.bin", 6),
            candidate_fixture(7, "./No-Intro/System/Entry.bin.zip.exe", 7),
            candidate_fixture(8, "./No-Intro/System/Another Entry.bin", 8),
            candidate_fixture(9, "No-Intro/System/Entry.bin", 9),
            candidate_fixture(10, "./No-Intro/System.zip", 10),
            candidate_fixture(11, "./No-Intro/System/Entry.rar", 11),
        ]);
        let scope = Scope::parse("path:No-Intro/System").unwrap();
        let names = SearchNames::new("Entry.bin", "Set").unwrap();
        let mut matches = SearchMatches::default();
        matches.add_page(&page, &scope, &names);
        let candidates = matches.into_results().candidates;
        assert_eq!(
            candidates
                .iter()
                .map(|candidate| candidate.path.as_str())
                .collect::<Vec<_>>(),
            [
                "./No-Intro/System/ENTRY.bin",
                "./No-Intro/System/Entry.ZIP",
                "./No-Intro/System/Nested/Set.7Z",
            ]
        );
        assert_eq!(candidates[0].key(), format!("1:{HASH}:0"));
    }

    #[test]
    fn selection_requires_one_unambiguous_provider_file_index() {
        let path = "./TOSEC/System/Entry.bin";
        let magnet = format!("magnet:?xt=urn:btih:{HASH}");
        let page = parse_page(&[
            candidate_fixture(1, path, 4),
            json!({"id": 2, "full_path": path, "magnet": format!("{magnet}&so=5")}),
            json!({"id": 3, "full_path": path, "magnet": format!("{magnet}&so=6"), "so_id": 6}),
            json!({"id": 4, "full_path": path, "magnet": format!("{magnet}&so=7"), "so_id": 6}),
            json!({"id": 5, "full_path": path, "magnet": magnet, "so_id": null}),
            json!({"id": 6, "full_path": path, "magnet": null, "so_id": 4}),
            json!({"id": 7, "full_path": path, "magnet": format!("{magnet}&so=1-7")}),
            json!({"id": 8, "full_path": path, "magnet": "magnet:?xt=urn:btmh:deadbeef&so=0"}),
            candidate_fixture(9, path, u64::MAX),
            candidate_fixture(0, path, 0),
        ]);
        let scope = Scope::parse("tosec").unwrap();
        let names = SearchNames::new("Entry.bin", "Set").unwrap();
        let mut matches = SearchMatches::default();
        matches.add_page(&page, &scope, &names);
        assert_eq!(
            matches
                .into_results()
                .candidates
                .into_iter()
                .map(|candidate| candidate.file_index)
                .collect::<Vec<_>>(),
            [Some(4), Some(5), Some(6)]
        );
    }

    #[test]
    fn identical_rows_collapse_and_conflicting_ids_stay_excluded() {
        let path = "./Redump/System/Entry.bin";
        let keep = candidate_fixture(1, path, 1);
        let conflict = candidate_fixture(2, path, 2);
        let scope = Scope::parse("redump").unwrap();
        let names = SearchNames::new("Entry.bin", "Set").unwrap();
        let mut matches = SearchMatches::default();
        matches.add_page(
            &parse_page(&[keep.clone(), conflict.clone()]),
            &scope,
            &names,
        );
        matches.add_page(
            &parse_page(&[keep, candidate_fixture(2, path, 3), conflict]),
            &scope,
            &names,
        );
        assert_eq!(
            matches
                .into_results()
                .candidates
                .into_iter()
                .map(|candidate| candidate.id)
                .collect::<Vec<_>>(),
            [1]
        );
    }

    #[test]
    fn rejected_matching_row_cannot_make_its_surviving_sibling_look_unique() {
        let path = "./Redump/System/Entry.bin";
        let valid = candidate_fixture(1, path, 1);
        let malformed = json!({"id": 2, "full_path": path});
        let outside = json!({"id": 3, "full_path": "./No-Intro/System/Entry.bin"});
        let scope = Scope::parse("redump").unwrap();
        let names = SearchNames::new("Entry.bin", "Set").unwrap();

        let mut complete = SearchMatches::default();
        complete.add_page(&parse_page(&[valid.clone(), outside]), &scope, &names);
        assert!(!complete.into_results().truncated);

        let mut incomplete = SearchMatches::default();
        incomplete.add_page(&parse_page(&[valid.clone(), malformed]), &scope, &names);
        let results = incomplete.into_results();
        assert!(results.truncated);
        assert_eq!(results.candidates.len(), 1);
        assert_eq!(results.candidates[0].id, 1);

        let mut conflicting = SearchMatches::default();
        conflicting.add_page(
            &parse_page(&[
                valid,
                candidate_fixture(2, path, 2),
                candidate_fixture(2, path, 3),
            ]),
            &scope,
            &names,
        );
        let results = conflicting.into_results();
        assert!(results.truncated);
        assert_eq!(results.candidates.len(), 1);
        assert_eq!(results.candidates[0].id, 1);
    }

    #[test]
    fn conflicting_selection_retires_a_duplicate_catalog_id_in_either_order() {
        let magnet = format!("magnet:?xt=urn:btih:{HASH}");
        let path = "./Redump/System/Entry.bin";
        let valid =
            json!({"id": 1, "full_path": path, "magnet": format!("{magnet}&so=4"), "so_id": 4});
        let conflict =
            json!({"id": 1, "full_path": path, "magnet": format!("{magnet}&so=5"), "so_id": 4});
        let unaffected = candidate_fixture(2, path, 6);
        let outside = json!({"id": 2, "full_path": "./Redump/System Two/Entry.bin", "magnet": format!("{magnet}&so=7"), "so_id": 6});
        let scope = Scope::parse("path:Redump/System").unwrap();
        let names = SearchNames::new("Entry.bin", "Set").unwrap();

        for (first, next) in [(&valid, &conflict), (&conflict, &valid)] {
            let mut matches = SearchMatches::default();
            matches.add_page(
                &parse_page(&[first.clone(), unaffected.clone()]),
                &scope,
                &names,
            );
            matches.add_page(
                &parse_page(&[next.clone(), outside.clone()]),
                &scope,
                &names,
            );
            assert_eq!(
                matches
                    .into_results()
                    .candidates
                    .iter()
                    .map(|candidate| candidate.id)
                    .collect::<Vec<_>>(),
                [2],
            );
        }
    }

    #[test]
    fn batch_reuses_normalized_queries_across_rows_and_directories() {
        let mut batch = BatchSearch::new(None);
        let mut requests = Vec::new();
        let mut fetch = |_: &ureq::Agent, query: &str, group: &str, _: Duration| {
            requests.push((group.to_owned(), query.to_owned()));
            if query == "different" {
                return Ok(parse_page(&[]));
            }
            Ok(parse_page(&[
                candidate_fixture(1, "./No-Intro/First/Entry.bin", 0),
                candidate_fixture(2, "./No-Intro/Second/Entry.ZIP", 0),
                candidate_fixture(3, "./Redump/First/Entry.bin", 0),
            ]))
        };
        for (rom, scope, expected_id) in [
            ("folder/ENTRY.bin", "path:no-intro/First", 1),
            ("Different.bin", "path:NO-INTRO/Second", 2),
            ("Entry.bin", "redump", 3),
        ] {
            let result = batch
                .search_with(rom, "Entry", scope, &mut fetch)
                .unwrap()
                .unwrap();
            assert_eq!(result.candidates.len(), 1);
            assert_eq!(result.candidates[0].id, expected_id);
        }
        assert_eq!(
            requests
                .iter()
                .map(|(group, query)| (group.as_str(), query.as_str()))
                .collect::<Vec<_>>(),
            [
                ("No-Intro", "entry"),
                ("No-Intro", "different"),
                ("Redump", "entry")
            ]
        );
    }

    #[test]
    fn batch_counts_attempts_and_preserves_cached_pages_after_the_limit() {
        let mut batch = BatchSearch::new(None);
        let mut requests = 0;
        let mut fetch = |_: &ureq::Agent, query: &str, _: &str, _: Duration| {
            requests += 1;
            if query == "entry0" {
                let mut page = parse_page(&[candidate_fixture(1, "./TOSEC/First/Entry0.bin", 0)]);
                page.truncated = true;
                Ok(page)
            } else if query == "entry1" {
                Err(io::Error::new(ErrorKind::WouldBlock, "catalog busy"))
            } else {
                Ok(parse_page(&[]))
            }
        };
        for index in 0..MAX_BATCH_REQUESTS {
            let query = format!("entry{index}");
            let result = batch.search_with(&format!("{query}.bin"), &query, "tosec", &mut fetch);
            if index == 1 {
                assert_eq!(result.unwrap_err().kind(), ErrorKind::WouldBlock);
            } else {
                assert!(result.unwrap().is_some());
            }
        }
        assert_eq!(requests, MAX_BATCH_REQUESTS);
        let unexpected_request = |_: &ureq::Agent, _: &str, _: &str, _: Duration| {
            panic!("exhausted batch made an HTTP request")
        };

        for (rom, set) in [("New.bin", "New"), ("Entry0.bin", "New")] {
            let result = batch
                .search_with(rom, set, "tosec", unexpected_request)
                .unwrap();
            assert!(result.is_none());
        }

        let result = batch
            .search_with(
                "Entry0.bin",
                "Entry0",
                "path:TOSEC/First",
                unexpected_request,
            )
            .unwrap()
            .unwrap();
        assert_eq!(result.candidates[0].id, 1);
        assert!(result.truncated);
    }

    #[test]
    fn batch_limits_requests_to_the_remaining_time_and_keeps_cache_hits() {
        let mut batch = BatchSearch::new(None);
        let budget = Duration::from_secs(15);
        batch.deadline = Instant::now() + budget;
        let result = batch
            .search_with("Entry.bin", "Entry", "tosec", |_, _, _, timeout| {
                assert!(!timeout.is_zero() && timeout <= budget);
                Ok(parse_page(&[candidate_fixture(
                    1,
                    "./TOSEC/First/Entry.bin",
                    0,
                )]))
            })
            .unwrap()
            .unwrap();
        assert_eq!(result.candidates[0].id, 1);

        batch.deadline = Instant::now();
        let unexpected_request = |_: &ureq::Agent, _: &str, _: &str, _: Duration| {
            panic!("expired batch made an HTTP request")
        };
        let cached = batch
            .search_with("Entry.bin", "Entry", "path:tosec/First", unexpected_request)
            .unwrap()
            .unwrap();
        assert_eq!(cached.candidates[0].id, 1);
        let missing = batch
            .search_with("Entry.bin", "Entry", "redump", unexpected_request)
            .unwrap();
        assert!(missing.is_none());

        batch.remaining_row_checks = 0;
        let exhausted = batch
            .search_with("Entry.bin", "Entry", "tosec", unexpected_request)
            .unwrap();
        assert!(exhausted.is_none());
    }

    #[test]
    fn batch_reuses_transient_errors_without_retrying_the_failed_key() {
        let mut batch = BatchSearch::new(None);
        let original = batch
            .search_with("Entry.bin", "Entry", "tosec", |_, _, _, _| {
                Err(io::Error::new(ErrorKind::TimedOut, "catalog timed out"))
            })
            .unwrap_err();
        let repeated = batch
            .search_with("ENTRY.bin", "Entry", "path:TOSEC/First", |_, _, _, _| {
                panic!("failed key was requested again")
            })
            .unwrap_err();
        assert_eq!(repeated.kind(), ErrorKind::TimedOut);
        assert_eq!(repeated.to_string(), original.to_string());

        let unrelated = batch
            .search_with("Entry.bin", "Entry", "redump", |_, _, _, _| {
                Ok(parse_page(&[]))
            })
            .unwrap()
            .unwrap();
        assert!(unrelated.candidates.is_empty());
    }

    #[test]
    fn response_limits_reject_malformed_or_oversized_data_and_skip_the_sentinel() {
        let row = candidate_fixture(1, "./No-Intro/System/Entry.bin", 0);
        let mut rows = vec![row; PAGE_SIZE];
        let first_page = parse_page(&rows);
        assert_eq!(first_page.rows.len(), PAGE_SIZE);
        assert!(!first_page.truncated);
        rows.push(json!(null));
        let truncated_page = parse_page(&rows);
        assert_eq!(truncated_page.rows.len(), PAGE_SIZE);
        assert!(truncated_page.truncated);
        rows.push(json!(null));
        let overfull = serde_json::to_vec(&rows).unwrap();
        let oversized = vec![b' '; MAX_RESPONSE_BYTES + 1];
        for malformed in [
            overfull.as_slice(),
            oversized.as_slice(),
            b"{}",
            b"[]{}",
            b"[{",
            b"[null]",
            br#"[{"id":1,"full_path":42}]"#,
            br#"[{"id":1,"id":2,"full_path":"./No-Intro/System/Entry.bin"}]"#,
        ] {
            assert_eq!(
                read_page(malformed).unwrap_err().kind(),
                ErrorKind::InvalidData
            );
        }
    }
}
