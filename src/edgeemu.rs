//! Search EdgeEmu's public listings and inspect a selected ZIP without fetching it.

use std::collections::{HashMap, HashSet};
use std::io::{self, ErrorKind, Read};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use ureq::http::HeaderMap;
use url::Url;

use crate::discovery_diagnostics::DiscoverySourcePhase;
use crate::download::{MAX_FILE_BYTES, portable_relative_path};
use crate::sources::TransferCapability;
use crate::transfer::{is_strong_etag, network_error, one_header, response_status_error};

const ORIGIN: &str = "https://edgeemu.net/";
const SEARCH_URL: &str = "https://edgeemu.net/search.php";
const MAX_QUERY_BYTES: usize = 1024;
const MAX_SEARCH_BYTES: u64 = 2 * 1024 * 1024;
const MAX_CANDIDATES: usize = 100;
const MAX_SYSTEM_BYTES: usize = 64;
const MAX_NAME_BYTES: usize = 255;
const MAX_ENCODED_NAME_BYTES: usize = 3 * MAX_NAME_BYTES;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const BATCH_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_BATCH_REQUESTS: usize = 32;
const MAX_BATCH_ROW_CHECKS: usize = 500_000;
const PROVIDER: TransferCapability = TransferCapability::EdgeEmuZip;

#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EdgeEmuCandidate {
    pub(crate) system: String,
    pub(crate) name: String,
}

impl EdgeEmuCandidate {
    pub(crate) fn url(&self) -> io::Result<String> {
        self.validate()?;
        let mut url = Url::parse(ORIGIN).map_err(|_| invalid_data("Invalid EdgeEmu origin"))?;
        url.path_segments_mut()
            .map_err(|_| invalid_data("Invalid EdgeEmu URL path"))?
            .extend(["download", self.system.as_str(), self.name.as_str()]);
        Ok(url.into())
    }

    pub(crate) fn matches_component(&self, set: &str, rom: &str) -> bool {
        let Some(stem) = zip_stem(&self.name) else {
            return false;
        };
        let basename = rom.rsplit(['/', '\\']).next().unwrap_or(rom);
        let rom_stem = basename.rsplit_once('.').map_or(basename, |(stem, _)| stem);
        [set, rom_stem].into_iter().any(|name| {
            stem.eq_ignore_ascii_case(name)
                || (name.len() < stem.len()
                    && homebrew_name(name)
                        .is_some_and(|alternate| stem.eq_ignore_ascii_case(&alternate)))
        })
    }

    fn validate(&self) -> io::Result<()> {
        if self.system.is_empty()
            || self.system.len() > MAX_SYSTEM_BYTES
            || self.system.starts_with('-')
            || self.system.ends_with('-')
            || !self
                .system
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        {
            return Err(invalid_data("Invalid EdgeEmu system"));
        }
        // Keep one portable filename component and disallow another level of URL escaping.
        if self.name.len() > MAX_NAME_BYTES
            || self.name.contains(['/', '%'])
            || portable_relative_path(&self.name).is_none()
            || zip_stem(&self.name).is_none()
        {
            return Err(invalid_data("Invalid EdgeEmu ZIP filename"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EdgeEmuAsset {
    pub(crate) candidate: EdgeEmuCandidate,
    pub(crate) size: u64,
    pub(crate) etag: String,
}

impl EdgeEmuAsset {
    pub(crate) fn validate(&self) -> io::Result<()> {
        self.candidate.validate()?;
        if !(1..=MAX_FILE_BYTES).contains(&self.size) {
            return Err(invalid_data(
                "EdgeEmu ZIP size is outside the transfer limit",
            ));
        }
        if !is_strong_etag(&self.etag) {
            return Err(invalid_data("EdgeEmu ZIP needs a strong ETag"));
        }
        Ok(())
    }
}

pub(crate) struct EdgeEmu {
    agent: ureq::Agent,
}

impl EdgeEmu {
    pub(crate) fn new() -> Self {
        let config = ureq::Agent::config_builder()
            .https_only(true)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_global(Some(REQUEST_TIMEOUT))
            .user_agent(concat!("retro-fetcher/", env!("CARGO_PKG_VERSION")))
            .build();
        Self {
            agent: ureq::Agent::new_with_config(config),
        }
    }

    pub(crate) fn search(&self, query: &str) -> io::Result<Vec<EdgeEmuCandidate>> {
        self.search_with_timeout(query, REQUEST_TIMEOUT)
    }

    fn search_with_timeout(
        &self,
        query: &str,
        timeout: Duration,
    ) -> io::Result<Vec<EdgeEmuCandidate>> {
        let query = query.trim();
        validate_search_query(query)?;
        let form = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("search", query)
            .append_pair("system", "all")
            .finish();
        let mut response = self
            .agent
            .post(SEARCH_URL)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Accept", "text/html")
            .config()
            .timeout_global(Some(timeout))
            .build()
            .send(form.as_bytes())
            .map_err(|error| network_error(PROVIDER, "catalog search", error))?;
        require_ok(
            response.status().as_u16(),
            response.headers(),
            "catalog search",
        )?;
        if !media_type(response.headers())?
            .is_some_and(|kind| kind.eq_ignore_ascii_case("text/html"))
        {
            return Err(invalid_data("EdgeEmu catalog search did not return HTML"));
        }
        let mut bytes = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(MAX_SEARCH_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| network_error(PROVIDER, "catalog response", error.into()))?;
        if bytes.len() as u64 > MAX_SEARCH_BYTES {
            return Err(invalid_data("EdgeEmu catalog response exceeds 2 MiB"));
        }
        let html = std::str::from_utf8(&bytes)
            .map_err(|_| invalid_data("EdgeEmu catalog response is not UTF-8"))?;
        parse_search(html)
    }

    pub(crate) fn inspect(&self, candidate: &EdgeEmuCandidate) -> io::Result<EdgeEmuAsset> {
        let response = self
            .agent
            .head(candidate.url()?)
            .header("Accept-Encoding", "identity")
            .call()
            .map_err(|error| network_error(PROVIDER, "ZIP metadata", error))?;
        require_ok(
            response.status().as_u16(),
            response.headers(),
            "ZIP metadata",
        )?;
        asset_from_headers(candidate, response.headers())
    }
}

pub(crate) fn search_title(set: &str) -> &str {
    set.split_once(" (").map_or(set, |(title, _)| title).trim()
}

fn validate_search_query(query: &str) -> io::Result<()> {
    if query.is_empty() || query.len() > MAX_QUERY_BYTES || query.chars().any(char::is_control) {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "EdgeEmu needs a search term of 1–1024 bytes without control characters",
        ));
    }
    Ok(())
}

/// One batch reuses catalog responses for equivalent titles, including failures.
pub(crate) struct BatchSearch {
    provider: EdgeEmu,
    deadline: Instant,
    pages: HashMap<String, io::Result<Vec<EdgeEmuCandidate>>>,
    row_checks_left: usize,
}

impl BatchSearch {
    pub(crate) fn new() -> Self {
        Self {
            provider: EdgeEmu::new(),
            deadline: Instant::now() + BATCH_TIMEOUT,
            pages: HashMap::new(),
            row_checks_left: MAX_BATCH_ROW_CHECKS,
        }
    }

    /// Return `None` when this batch cannot check the title within its limits.
    pub(crate) fn search(
        &mut self,
        set: &str,
        rom: &str,
        before_request: &mut dyn FnMut(DiscoverySourcePhase) -> io::Result<()>,
    ) -> io::Result<Option<Vec<EdgeEmuCandidate>>> {
        self.search_with(set, rom, before_request, EdgeEmu::search_with_timeout)
    }

    fn search_with(
        &mut self,
        set: &str,
        rom: &str,
        before_request: &mut dyn FnMut(DiscoverySourcePhase) -> io::Result<()>,
        request: impl FnOnce(&EdgeEmu, &str, Duration) -> io::Result<Vec<EdgeEmuCandidate>>,
    ) -> io::Result<Option<Vec<EdgeEmuCandidate>>> {
        if self.row_checks_left == 0 {
            return Ok(None);
        }
        let title = search_title(set);
        validate_search_query(title)?;
        if !self.pages.contains_key(title) {
            let time_left = self.deadline.saturating_duration_since(Instant::now());
            if self.pages.len() >= MAX_BATCH_REQUESTS || time_left.is_zero() {
                return Ok(None);
            }
            before_request(DiscoverySourcePhase::Lookup)?;
            let response = request(&self.provider, title, time_left.min(REQUEST_TIMEOUT));
            self.pages.insert(title.to_owned(), response);
        }
        let page = self.pages[title]
            .as_ref()
            .map_err(crate::discovery_diagnostics::copy_catalog_error)?;
        let Some(remaining) = self.row_checks_left.checked_sub(page.len()) else {
            return Ok(None);
        };
        self.row_checks_left = remaining;
        Ok(Some(
            page.iter()
                .filter(|candidate| candidate.matches_component(set, rom))
                .cloned()
                .collect(),
        ))
    }
}

fn zip_stem(name: &str) -> Option<&str> {
    let (stem, extension) = name.rsplit_once('.')?;
    (!stem.trim().is_empty() && extension.eq_ignore_ascii_case("zip")).then_some(stem)
}

/// EdgeEmu labels these aftermarket releases as Homebrew where No-Intro uses Unl.
pub(crate) fn homebrew_name(name: &str) -> Option<String> {
    const NO_INTRO: &str = " (Aftermarket) (Unl)";
    const EDGE_EMU: &str = " (Aftermarket) (Homebrew)";
    if let Some(title) = name.strip_suffix(NO_INTRO) {
        return Some(format!("{title}{EDGE_EMU}"));
    }
    let (stem, extension) = name.rsplit_once('.')?;
    if extension.is_empty() || !extension.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return None;
    }
    let title = stem.strip_suffix(NO_INTRO)?;
    Some(format!("{title}{EDGE_EMU}.{extension}"))
}

fn require_ok(status: u16, headers: &HeaderMap, step: &str) -> io::Result<()> {
    if status == 200 {
        Ok(())
    } else {
        Err(response_status_error(
            status,
            headers,
            format!("EdgeEmu {step} returned HTTP {status}"),
        ))
    }
}

fn media_type(headers: &HeaderMap) -> io::Result<Option<&str>> {
    Ok(one_header(headers, "content-type", PROVIDER)?
        .map(|value| value.split_once(';').map_or(value, |(kind, _)| kind).trim()))
}

fn asset_from_headers(
    candidate: &EdgeEmuCandidate,
    headers: &HeaderMap,
) -> io::Result<EdgeEmuAsset> {
    let archive_type = media_type(headers)?.is_some_and(|kind| {
        ["application/octet-stream", "application/zip"]
            .iter()
            .any(|expected| kind.eq_ignore_ascii_case(expected))
    });
    if !archive_type
        || one_header(headers, "content-encoding", PROVIDER)?
            .is_some_and(|coding| !coding.eq_ignore_ascii_case("identity"))
        || one_header(headers, "content-range", PROVIDER)?.is_some()
    {
        return Err(invalid_data("EdgeEmu returned unexpected ZIP metadata"));
    }
    let size = one_header(headers, "content-length", PROVIDER)?
        .filter(|value| value.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| invalid_data("EdgeEmu ZIP needs an exact Content-Length"))?;
    let etag = one_header(headers, "etag", PROVIDER)?
        .ok_or_else(|| invalid_data("EdgeEmu ZIP needs a strong ETag"))?;
    let asset = EdgeEmuAsset {
        candidate: candidate.clone(),
        size,
        etag: etag.to_owned(),
    };
    asset.validate()?;
    Ok(asset)
}

fn parse_search(html: &str) -> io::Result<Vec<EdgeEmuCandidate>> {
    // An empty result is a normal grid with no rows. A challenge or an unknown
    // page layout should surface as a provider failure instead of a search miss.
    let grid = html
        .split_once("<h1>search results for ")
        .and_then(|(_, heading)| heading.split_once("</h1>"))
        .filter(|(_, after)| after.trim_start().starts_with("<div class=\"grid\">"))
        .and_then(|(_, after)| after.trim_start().strip_prefix("<div class=\"grid\">"))
        .and_then(|after| after.split_once("</body>"))
        .map(|(grid, _)| grid)
        .ok_or_else(|| invalid_data("EdgeEmu returned an unrecognized search page"))?;
    if grid.trim_start().starts_with("</div>") {
        return Ok(Vec::new());
    }

    let mut seen = HashSet::new();
    let mut candidates = Vec::new();
    for details in grid.split("<details data-name=\"").skip(1) {
        let (_, link) = details
            .split_once("</details>")
            .and_then(|(row, _)| row.split_once("<p><a href=\""))
            .ok_or_else(|| invalid_data("EdgeEmu returned an incomplete search row"))?;
        let (href, _) = link
            .split_once("\">download</a>")
            .ok_or_else(|| invalid_data("EdgeEmu returned an unrecognized download link"))?;
        if let Some(candidate) = candidate_from_link(href)
            && seen.insert(candidate.clone())
        {
            if candidates.len() == MAX_CANDIDATES {
                return Err(invalid_data(
                    "EdgeEmu returned more than 100 ZIP candidates. Search for a more specific title.",
                ));
            }
            candidates.push(candidate);
        }
    }
    if candidates.is_empty() {
        return Err(invalid_data(
            "EdgeEmu search returned rows without a supported ZIP link",
        ));
    }
    Ok(candidates)
}

fn candidate_from_link(href: &str) -> Option<EdgeEmuCandidate> {
    let (system, encoded_name) = href.strip_prefix("/download/")?.split_once('/')?;
    if encoded_name.len() > MAX_ENCODED_NAME_BYTES || encoded_name.contains(['/', '?', '#']) {
        return None;
    }
    let candidate = EdgeEmuCandidate {
        system: system.to_owned(),
        name: decode_path_segment(encoded_name)?,
    };
    candidate.validate().ok()?;
    Some(candidate)
}

fn decode_path_segment(encoded: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(encoded.len());
    let mut remaining = encoded.as_bytes();
    while let Some((&byte, rest)) = remaining.split_first() {
        if byte == b'%' {
            let mut decoded = [0];
            hex::decode_to_slice(rest.get(..2)?, &mut decoded).ok()?;
            bytes.push(decoded[0]);
            remaining = rest.get(2..)?;
        } else {
            bytes.push(byte);
            remaining = rest;
        }
    }
    String::from_utf8(bytes).ok()
}

fn invalid_data(detail: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, detail.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIGINAL: &str = "/download/nintendo-gameboy/Tobu%20Tobu%20Girl%20%28World%29%20%28Aftermarket%29%20%28Homebrew%29.zip";
    const DELUXE: &str = "/download/nintendo-gameboy-color/Tobu%20Tobu%20Girl%20Deluxe%20%28World%29%20%28GB%20Compatible%29%20%28Aftermarket%29%20%28Homebrew%29.zip";

    #[test]
    fn batch_reuses_title_results_without_reusing_a_different_rows_match() -> io::Result<()> {
        let mut batch = BatchSearch::new();
        let original = candidate_from_link(ORIGINAL).expect("original catalog path");
        let waits = std::cell::RefCell::new(Vec::new());
        let matches = batch.search_with(
            "Tobu Tobu Girl (World)",
            "Tobu Tobu Girl (World) (Aftermarket) (Unl).gb",
            &mut |phase| {
                waits.borrow_mut().push(phase);
                Ok(())
            },
            |_, query, remaining| {
                assert_eq!(
                    *waits.borrow(),
                    [DiscoverySourcePhase::Lookup],
                    "wait must precede the actual request"
                );
                assert_eq!(query, "Tobu Tobu Girl");
                assert!(!remaining.is_zero() && remaining <= REQUEST_TIMEOUT);
                Ok(vec![original.clone()])
            },
        )?;
        assert_eq!(matches, Some(vec![original]));
        batch.deadline = Instant::now();
        let matches = batch.search_with(
            "Tobu Tobu Girl (Japan)",
            "Tobu Tobu Girl (Japan).gb",
            &mut |_| panic!("a cache hit must not report another network wait"),
            |_, _, _| panic!("Same title should reuse the result page"),
        )?;
        assert_eq!(matches, Some(Vec::new()));
        assert!(
            batch
                .search_with(
                    "Tobu Tobu Girl Deluxe",
                    "tobudx.gbc",
                    &mut |_| panic!("an expired batch must not report network I/O"),
                    |_, _, _| { panic!("Do not request new titles after the batch deadline") }
                )?
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn stopping_before_a_lookup_does_not_start_or_cache_a_request() {
        let mut batch = BatchSearch::new();
        let error = batch
            .search_with(
                "Owned fixture",
                "owned.gb",
                &mut |phase| {
                    assert_eq!(phase, DiscoverySourcePhase::Lookup);
                    Err(io::ErrorKind::Interrupted.into())
                },
                |_, _, _| panic!("stop must prevent the source request"),
            )
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert!(batch.pages.is_empty());
    }

    #[test]
    fn batch_bounds_title_requests_and_reuses_failures() -> io::Result<()> {
        let mut batch = BatchSearch::new();
        for invalid in ["".into(), "Bad\0title".into(), "✓".repeat(MAX_QUERY_BYTES)] {
            let error = batch
                .search_with(&invalid, "test.gb", &mut |_| Ok(()), |_, _, _| {
                    panic!("An invalid title must not be requested or cached")
                })
                .unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidInput);
        }
        assert!(batch.pages.is_empty());
        let error = batch
            .search_with("First (World)", "first.gb", &mut |_| Ok(()), |_, _, _| {
                Err(io::ErrorKind::TimedOut.into())
            })
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        let error = batch
            .search_with("First (Europe)", "first.gb", &mut |_| Ok(()), |_, _, _| {
                panic!("Do not spend another request on a failed title in the same pass")
            })
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        for index in 1..MAX_BATCH_REQUESTS {
            batch.search_with(
                &format!("Title {index}"),
                "test.gb",
                &mut |_| Ok(()),
                |_, _, _| Ok(Vec::new()),
            )?;
        }
        assert!(
            batch
                .search_with("Another title", "another.gb", &mut |_| Ok(()), |_, _, _| {
                    panic!("Do not exceed the request limit")
                })?
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn reads_distinct_editions_from_the_public_catalog_shape() -> io::Result<()> {
        let html = format!(
            "<h1>search results for Tobu Tobu Girl</h1>
             <div class=\"grid\">
               <div class=\"item\"><details data-name=\"Tobu Tobu Girl Deluxe (World) (GB Compatible) (Aftermarket) (Homebrew).zip\">
                 <summary>Tobu Tobu Girl Deluxe (World) (GB Compatible) (Aftermarket) (Homebrew)</summary>
                 <p><a href=\"{DELUXE}\">download</a> (<span>92.17k, 75 DLs</span>)</p>
               </details></div>
               <div class=\"item\"><details data-name=\"Tobu Tobu Girl (World) (Aftermarket) (Homebrew).zip\">
                 <summary>Tobu Tobu Girl (World) (Aftermarket) (Homebrew)</summary>
                 <p><a href=\"{ORIGINAL}\">download</a> (<span>57.65k, 64 DLs</span>)</p>
               </details></div>
             </div></body>"
        );
        let candidates = parse_search(&html)?;
        let [deluxe, original] = candidates.as_slice() else {
            panic!("expected original and Deluxe Game Boy listings");
        };
        assert_eq!(original.system, "nintendo-gameboy");
        assert_eq!(deluxe.system, "nintendo-gameboy-color");
        assert!(
            original
                .matches_component("Tobu Tobu Girl (World) (Aftermarket) (Homebrew)", "tobu.gb")
        );
        assert!(original.matches_component(
            "Tobu Tobu Girl (World)",
            "Tobu Tobu Girl (World) (Aftermarket) (Unl).gb"
        ));
        assert!(deluxe.matches_component(
            "Different set",
            "owned\\tobu tobu girl deluxe (world) (gb compatible) (aftermarket) (homebrew).gbc"
        ));
        assert!(!original.matches_component("Tobu Tobu Girl", "tobu.gb"));
        assert_eq!(
            original.url()?,
            "https://edgeemu.net/download/nintendo-gameboy/Tobu%20Tobu%20Girl%20(World)%20(Aftermarket)%20(Homebrew).zip",
        );
        Ok(())
    }

    #[test]
    fn only_maps_the_known_trailing_catalog_label() {
        assert_eq!(
            homebrew_name("Tobu Tobu Girl (World) (Aftermarket) (Unl).gb").as_deref(),
            Some("Tobu Tobu Girl (World) (Aftermarket) (Homebrew).gb")
        );
        assert_eq!(
            homebrew_name("Tobu Tobu Girl (World) (Aftermarket) (Unl)").as_deref(),
            Some("Tobu Tobu Girl (World) (Aftermarket) (Homebrew)")
        );
        assert!(homebrew_name("Tobu Tobu Girl (World) (Unl).gb").is_none());
        assert!(homebrew_name("Tobu Tobu Girl (World) (Aftermarket) (Unl) (Beta).gb").is_none());
    }

    #[test]
    fn distinguishes_empty_results_from_an_unrecognized_response() -> io::Result<()> {
        assert!(
            parse_search(
                "<h1>search results for an unmatched name</h1><div class=\"grid\"></div></body>"
            )?
            .is_empty()
        );
        assert!(parse_search("<h1>Just a moment...</h1></body>").is_err());
        assert!(
            parse_search(
                "<h1>search results for a name</h1><div class=\"grid\"><div class=\"item\"></div></div></body>"
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn accepts_only_exact_site_relative_zip_paths() -> io::Result<()> {
        for href in [
            "https://edgeemu.net/download/nintendo-gameboy/tobu.zip",
            "//edgeemu.net/download/nintendo-gameboy/tobu.zip",
            "/download/../tobu.zip",
            "/download/nintendo-gameboy/sub/tobu.zip",
            "/download/nintendo-gameboy/%2e%2e%2fother.zip",
            "/download/nintendo-gameboy/%2e%2e%5cother.zip",
            "/download/nintendo-gameboy/%252e%252e%252fother.zip",
            "/download/nintendo-gameboy/tobu.zip?query=1",
            "/download/nintendo-gameboy/tobu.zip#fragment",
            "/download/nintendo-gameboy/%FF.zip",
            "/download/nintendo-gameboy/%0A.zip",
            "/download/nintendo-gameboy/%2.zip",
            "/download/nintendo-gameboy/tobu.7z",
        ] {
            assert!(candidate_from_link(href).is_none(), "{href}");
        }
        let candidate = candidate_from_link("/download/nintendo-gameboy/Fantasy%20%231.zip")
            .expect("encoded hash belongs to the filename");
        assert_eq!(candidate.name, "Fantasy #1.zip");
        assert!(candidate.url()?.ends_with("/Fantasy%20%231.zip"));
        Ok(())
    }

    #[test]
    fn binds_only_complete_zip_metadata_to_the_chosen_file() -> io::Result<()> {
        let candidate = candidate_from_link(ORIGINAL).expect("catalog path is valid");
        let mut headers = HeaderMap::new();
        headers.insert("content-type", "application/octet-stream".parse().unwrap());
        headers.insert("content-length", "59038".parse().unwrap());
        headers.insert("etag", "\"68cf12b1-e69e\"".parse().unwrap());
        let asset = asset_from_headers(&candidate, &headers)?;
        assert_eq!(asset.candidate, candidate);
        assert_eq!(asset.size, 59038);
        assert_eq!(asset.etag, "\"68cf12b1-e69e\"");

        let mut duplicate = headers.clone();
        duplicate.append("content-length", "59038".parse().unwrap());
        assert!(asset_from_headers(&candidate, &duplicate).is_err());

        for (name, value) in [
            ("content-type", "text/html; charset=UTF-8"),
            ("content-encoding", "gzip"),
            ("content-length", "0"),
            ("content-length", "8589934593"),
            ("content-range", "bytes 0-1/59038"),
            ("etag", "W/\"68cf12b1-e69e\""),
        ] {
            let mut unexpected = headers.clone();
            unexpected.insert(name, value.parse().unwrap());
            assert!(
                asset_from_headers(&candidate, &unexpected).is_err(),
                "{name}"
            );
        }
        headers.remove("etag");
        assert!(asset_from_headers(&candidate, &headers).is_err());

        for (status, kind) in [
            (302, ErrorKind::Other),
            (403, ErrorKind::PermissionDenied),
            (404, ErrorKind::NotFound),
            (429, ErrorKind::WouldBlock),
        ] {
            let error = require_ok(status, &headers, "ZIP metadata").unwrap_err();
            assert_eq!(error.kind(), kind);
        }
        Ok(())
    }
}
