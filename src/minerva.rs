//! Read-only candidate discovery through the MiNERVA catalog.

use std::collections::BTreeMap;
use std::fmt;
use std::io::{self, ErrorKind, Read};
use std::time::Duration;

use serde::de::{self, IgnoredAny, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};

use crate::download::portable_relative_path;
use crate::package::ArchiveFormat;
use crate::torrent::reviewed_selection;

const SEARCH_URL: &str = "https://minerva-archive.org/v1/api/rom/search";
const MAX_QUERY_BYTES: usize = 1024;
const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const PAGE_SIZE: usize = 100;

#[derive(Debug)]
pub(crate) struct SearchResults {
    pub(crate) candidates: Vec<Candidate>,
    pub(crate) truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub(crate) path: String,
    pub(crate) info_hash: String,
    pub(crate) file_index: usize,
    pub(crate) id: u64,
}

impl Candidate {
    pub(crate) fn key(&self) -> String {
        format!("{}:{}:{}", self.id, self.info_hash, self.file_index)
    }

    pub(crate) fn basename(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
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
    let config = ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_global(Some(Duration::from_secs(20)))
        .user_agent(concat!("retro-fetcher/", env!("CARGO_PKG_VERSION")))
        .build();
    let agent = ureq::Agent::new_with_config(config);
    let mut candidates = BTreeMap::new();
    let mut truncated = false;

    for query in queries.into_iter().flatten() {
        let page = search_page(&agent, &query, scope.group)?;
        truncated |= page.truncated;
        collect_candidates(&mut candidates, page, &scope, &names);
    }

    Ok(SearchResults {
        candidates: candidates.into_values().flatten().collect(),
        truncated,
    })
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

impl<'a> SearchNames<'a> {
    fn new(rom_name: &'a str, set_name: &'a str) -> io::Result<Self> {
        let rom_basename = rom_name.rsplit(['/', '\\']).next().unwrap_or(rom_name);
        let rom_stem = rom_basename
            .rsplit_once('.')
            .map(|(stem, _)| stem)
            .filter(|stem| !stem.is_empty())
            .unwrap_or(rom_basename);
        for name in [rom_basename, rom_stem, set_name] {
            if name.trim().is_empty() || name.chars().any(char::is_control) {
                return Err(io::Error::new(
                    ErrorKind::InvalidInput,
                    "MiNERVA search needs nonempty DAT names without control characters",
                ));
            }
        }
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

fn search_page(agent: &ureq::Agent, query: &str, group: &str) -> io::Result<CatalogPage> {
    let mut response = agent
        .get(SEARCH_URL)
        .header("Accept", "application/json")
        .query("query", query)
        .query("offset", "0")
        .query("group", group)
        .call()
        .map_err(|error| {
            let kind = match error {
                ureq::Error::Timeout(_) => ErrorKind::TimedOut,
                ureq::Error::HostNotFound => ErrorKind::HostUnreachable,
                ureq::Error::ConnectionFailed => ErrorKind::ConnectionAborted,
                ureq::Error::Io(error) => error.kind(),
                _ => ErrorKind::Other,
            };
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
    fn candidate(self, scope: &Scope<'_>, names: &SearchNames<'_>) -> Option<Candidate> {
        let path = self.full_path.strip_prefix("./")?;
        let (_, basename) = path.rsplit_once('/')?;
        if self.id == 0 || !scope.contains(path) || !names.matches(basename) {
            return None;
        }
        portable_relative_path(path)?;
        let explicit_index = match self.so_id {
            Some(index) => Some(usize::try_from(index).ok()?),
            None => None,
        };
        let (info_hash, file_index) =
            reviewed_selection(self.magnet.as_deref()?, explicit_index).ok()?;
        Some(Candidate {
            path: self.full_path,
            info_hash,
            file_index,
            id: self.id,
        })
    }
}

fn collect_candidates(
    candidates: &mut BTreeMap<u64, Option<Candidate>>,
    page: CatalogPage,
    scope: &Scope<'_>,
    names: &SearchNames<'_>,
) {
    for row in page.rows {
        if let Some(candidate) = row.candidate(scope, names) {
            // An ID can repeat across queries. Retire it when its evidence disagrees.
            candidates
                .entry(candidate.id)
                .and_modify(|prior| {
                    if prior.as_ref() != Some(&candidate) {
                        *prior = None;
                    }
                })
                .or_insert(Some(candidate));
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
        let mut candidates = BTreeMap::new();
        collect_candidates(&mut candidates, page, &scope, &names);
        let candidates: Vec<_> = candidates.into_values().flatten().collect();
        assert_eq!(
            candidates
                .iter()
                .map(Candidate::basename)
                .collect::<Vec<_>>(),
            ["ENTRY.bin", "Entry.ZIP", "Set.7Z"]
        );
        assert_eq!(candidates[0].path, "./No-Intro/System/ENTRY.bin");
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
        let mut candidates = BTreeMap::new();
        collect_candidates(&mut candidates, page, &scope, &names);
        assert_eq!(
            candidates
                .into_values()
                .flatten()
                .map(|candidate| candidate.file_index)
                .collect::<Vec<_>>(),
            [4, 5, 6]
        );
    }

    #[test]
    fn identical_rows_collapse_and_conflicting_ids_stay_excluded() {
        let path = "./Redump/System/Entry.bin";
        let keep = candidate_fixture(1, path, 1);
        let conflict = candidate_fixture(2, path, 2);
        let scope = Scope::parse("redump").unwrap();
        let names = SearchNames::new("Entry.bin", "Set").unwrap();
        let mut candidates = BTreeMap::new();
        collect_candidates(
            &mut candidates,
            parse_page(&[keep.clone(), conflict.clone()]),
            &scope,
            &names,
        );
        collect_candidates(
            &mut candidates,
            parse_page(&[keep, candidate_fixture(2, path, 3), conflict]),
            &scope,
            &names,
        );
        assert_eq!(
            candidates
                .into_values()
                .flatten()
                .map(|candidate| candidate.id)
                .collect::<Vec<_>>(),
            [1]
        );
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
