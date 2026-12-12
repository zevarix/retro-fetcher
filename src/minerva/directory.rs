//! The directory page lists exact member names and magnets without fetching payload.

use std::collections::BTreeMap;
use std::io::{self, ErrorKind, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{
    BufferQueue, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer,
};
use url::Url;

use super::{Candidate, CandidateOrigin, SearchNames, SearchResults};
use crate::discovery_diagnostics::{certificate_error, is_certificate_error};
use crate::download::portable_relative_path;
use crate::torrent::magnet_selection;

// Allow a large, progressing stream, with a separate per-read stall timeout.
pub(super) const DIRECTORY_TIMEOUT: Duration = Duration::from_secs(300);
const DIRECTORY_URL: &str = "https://minerva-archive.org/browse/";
// A directory is metadata. Apply the same decoded-byte and listing work
// budgets as the other catalog readers, independent of DAT size.
const MAX_DIRECTORY_BYTES: usize = crate::plan::MAX_METADATA_BYTES;
pub(super) const MAX_DIRECTORY_ROWS: usize = crate::discover_command::MAX_LISTED_FILES;

pub(super) struct DirectoryIndex {
    by_stem: BTreeMap<String, Vec<Candidate>>,
    pub(super) systems: BTreeMap<String, Option<String>>,
    pub(super) decoded_bytes: usize,
    complete: bool,
}

impl DirectoryIndex {
    pub(super) fn from_torrent(
        listing: &librqbit::ListOnlyResponse,
        scope: &str,
        stopped: &AtomicBool,
    ) -> io::Result<Self> {
        let mut by_stem = BTreeMap::<String, Vec<Candidate>>::new();
        let hash = listing.info_hash.as_string();
        let prefix = format!("{scope}/");
        for (index, file) in listing.info.iter_file_details().enumerate() {
            if stopped.load(Ordering::Relaxed) {
                return Err(ErrorKind::Interrupted.into());
            }
            let Some(path) =
                crate::torrent::catalog_batch::raw_path(file.filename.iter_components_bytes())
            else {
                continue;
            };
            let Some(name) = path.strip_prefix(&prefix) else {
                continue;
            };
            if name.contains('/') || portable_relative_path(&path).is_none() {
                continue;
            }
            let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
            by_stem
                .entry(stem.to_ascii_lowercase())
                .or_default()
                .push(Candidate {
                    path: format!("./{path}"),
                    info_hash: hash.clone(),
                    file_index: Some(index),
                    // This identity is scoped to the hash, never used as a provider ROM ID.
                    id: u64::try_from(index)
                        .map_err(|_| invalid("Invalid torrent member index"))?,
                    origin: CandidateOrigin::Torrent,
                });
        }
        if by_stem.is_empty() {
            return Err(invalid(
                "No exact member paths in this MiNERVA system torrent",
            ));
        }
        Ok(Self {
            by_stem,
            complete: true,
            systems: BTreeMap::new(),
            decoded_bytes: 0,
        })
    }

    pub(super) fn search(
        &self,
        names: &SearchNames<'_>,
        remaining: &mut usize,
    ) -> Option<SearchResults> {
        let rom = names.rom_stem.to_ascii_lowercase();
        let set = names.set_name.to_ascii_lowercase();
        let mut candidates = Vec::new();
        for stem in [Some(rom.as_str()), (rom != set).then_some(set.as_str())]
            .into_iter()
            .flatten()
        {
            if let Some(bucket) = self.by_stem.get(stem) {
                let Some(budget) = remaining.checked_sub(bucket.len()) else {
                    *remaining = 0;
                    return None;
                };
                *remaining = budget;
                candidates.extend(
                    bucket
                        .iter()
                        .filter(|candidate| {
                            names.matches(candidate.path.rsplit('/').next().unwrap_or_default())
                        })
                        .cloned(),
                );
            }
        }
        candidates.sort_unstable_by_key(|candidate| candidate.id);
        (self.complete || !candidates.is_empty()).then_some(SearchResults {
            candidates,
            truncated: !self.complete,
        })
    }
}

pub(super) fn fetch(
    agent: &ureq::Agent,
    scope: &str,
    timeout: Duration,
) -> io::Result<DirectoryIndex> {
    fetch_observed(agent, scope, timeout, &AtomicBool::new(false), None)
}

pub(super) fn fetch_observed(
    agent: &ureq::Agent,
    scope: &str,
    timeout: Duration,
    stopped: &AtomicBool,
    system_hash: Option<&str>,
) -> io::Result<DirectoryIndex> {
    let url = directory_url(scope);
    let mut response = agent
        .get(url.as_str())
        .header("Accept", "text/html")
        .config()
        .timeout_global(Some(timeout))
        .timeout_per_read(Some(super::REQUEST_TIMEOUT))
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
            let context = format!("Could not read MiNERVA directory ({kind})");
            if is_certificate_error(&error) {
                certificate_error(kind, context)
            } else {
                io::Error::new(kind, context)
            }
        })?;
    let status = response.status().as_u16();
    if status != 200 {
        let kind = match status {
            401 | 403 => ErrorKind::PermissionDenied,
            404 => ErrorKind::NotFound,
            408 => ErrorKind::TimedOut,
            429 => ErrorKind::WouldBlock,
            500..=599 => ErrorKind::ConnectionAborted,
            _ => ErrorKind::InvalidData,
        };
        return Err(io::Error::new(
            kind,
            format!("MiNERVA directory returned HTTP {status}"),
        ));
    }
    parse_directory(response.body_mut().as_reader(), scope, stopped, system_hash)
}

fn directory_url(scope: &str) -> Url {
    let mut url = Url::parse(DIRECTORY_URL).expect("literal HTTPS directory URL");
    url.path_segments_mut()
        .expect("HTTPS URLs have path segments")
        .pop_if_empty()
        .extend(scope.split('/'))
        .push("");
    url
}

#[cfg(test)]
pub(super) fn read_directory(body: impl Read, scope: &str) -> io::Result<DirectoryIndex> {
    parse_directory(body, scope, &AtomicBool::new(false), None)
}

fn parse_directory(
    mut body: impl Read,
    scope: &str,
    stopped: &AtomicBool,
    system_hash: Option<&str>,
) -> io::Result<DirectoryIndex> {
    let sink = DirectoryRows {
        system_hash,
        scope,
        depth: 0,
        container: None,
        closed: false,
        incomplete: false,
        overflow: false,
        count: 0,
        row: None,
        candidates: BTreeMap::new(),
        systems: BTreeMap::new(),
    };
    let mut tokenizer = Tokenizer::new(sink, Default::default());
    let mut input = BufferQueue::default();
    // Feed complete UTF-8 prefixes and carry at most one split codepoint.
    // Do not retain the response or trust a partial directory after an I/O error.
    let mut buffer = [0u8; 32 * 1024];
    let mut carry = 0;
    let mut total = 0;
    loop {
        if stopped.load(Ordering::Relaxed) {
            return Err(ErrorKind::Interrupted.into());
        }
        let count = body.read(&mut buffer[carry..]).map_err(|error| {
            io::Error::new(error.kind(), "Could not read MiNERVA directory results")
        })?;
        if count == 0 {
            if carry != 0 {
                return Err(invalid("Incomplete UTF-8 in MiNERVA directory"));
            }
            break;
        }
        total += count;
        if total > MAX_DIRECTORY_BYTES {
            return Err(invalid(
                "MiNERVA directory exceeds the decoded metadata limit",
            ));
        }
        let chunk = &buffer[..carry + count];
        let prefix = match std::str::from_utf8(chunk) {
            Ok(text) => text,
            Err(error) if error.error_len().is_none() => {
                std::str::from_utf8(&chunk[..error.valid_up_to()])
                    .map_err(|_| invalid("MiNERVA directory must be UTF-8"))?
            }
            Err(_) => return Err(invalid("MiNERVA directory must be UTF-8")),
        };
        let valid = prefix.len();
        let end = chunk.len();
        if !prefix.is_empty() {
            input.push_back(prefix.into());
            let _ = tokenizer.feed(&mut input);
        }
        if tokenizer.sink.overflow {
            return Err(invalid(
                "MiNERVA directory exceeds the supported listing limit",
            ));
        }
        buffer.copy_within(valid..end, 0);
        carry = end - valid;
    }
    tokenizer.end();
    tokenizer.sink.into_index(total)
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message)
}

struct DirectoryRows<'a> {
    system_hash: Option<&'a str>,
    scope: &'a str,
    depth: usize,
    container: Option<usize>,
    closed: bool,
    incomplete: bool,
    overflow: bool,
    count: usize,
    row: Option<DirectoryRow>,
    candidates: BTreeMap<u64, Option<Candidate>>,
    systems: BTreeMap<String, Option<String>>,
}

impl DirectoryRows<'_> {
    fn open_div(&mut self, tag: &Tag) {
        self.depth += 1;
        if self.container.is_none() && !self.closed && has_class(tag, "dir") {
            self.container = Some(self.depth);
        } else if self.container == self.depth.checked_sub(1)
            && has_class(tag, "entry")
            && !has_class(tag, "search_back")
        {
            self.count += 1;
            if self.count > MAX_DIRECTORY_ROWS {
                self.overflow = true;
                return;
            }
            self.row = attribute(tag, "data-name").map(|name| DirectoryRow {
                depth: self.depth,
                listed_name: name.to_owned(),
                ..DirectoryRow::default()
            });
            if self.row.is_none() {
                self.incomplete = true;
            }
        }
    }

    fn close_div(&mut self) {
        if self.row.as_ref().is_some_and(|row| row.depth == self.depth) {
            let Some(row) = self.row.take() else { return };
            if let Some(href) = &row.folder {
                if let Some(name) = row.name.strip_suffix('/') {
                    let path = format!("{}/{name}", self.scope);
                    // Only trust an exact, immediate child. Never follow a provider-supplied URL.
                    let magnet = row
                        .magnet
                        .as_deref()
                        .and_then(|value| magnet_selection(value).ok());
                    let hash = match magnet {
                        Some((hash, None))
                            if !row.invalid
                                && !name.contains('/')
                                && name.to_lowercase() == row.listed_name
                                && portable_relative_path(&path).is_some()
                                && *href == directory_url(&path).path() =>
                        {
                            Some(hash)
                        }
                        _ => None,
                    };
                    self.systems
                        .entry(name.to_owned())
                        .and_modify(|prior| {
                            if *prior != hash {
                                *prior = None;
                            }
                        })
                        .or_insert(hash);
                }
                self.incomplete = true;
            } else {
                let candidate = row.candidate(self.scope, self.system_hash);
                if candidate.is_none() {
                    self.incomplete = true;
                }
                if let Some(id) = row.id {
                    self.candidates
                        .entry(id)
                        .and_modify(|prior| {
                            if *prior != candidate {
                                *prior = None;
                                self.incomplete = true;
                            }
                        })
                        .or_insert(candidate);
                }
            }
        }
        if self.container == Some(self.depth) {
            self.closed = true;
            self.container = None;
        }
        self.depth = self.depth.saturating_sub(1);
    }

    fn into_index(self, decoded_bytes: usize) -> io::Result<DirectoryIndex> {
        if self.overflow {
            return Err(invalid("MiNERVA directory exceeds the supported row limit"));
        }
        if !self.closed {
            return Err(invalid("MiNERVA directory listing is incomplete"));
        }
        let mut by_stem = BTreeMap::<String, Vec<Candidate>>::new();
        for candidate in self.candidates.into_values().flatten() {
            let filename = candidate.path.rsplit('/').next().unwrap_or_default();
            let stem = filename.rsplit_once('.').map_or(filename, |(stem, _)| stem);
            by_stem
                .entry(stem.to_ascii_lowercase())
                .or_default()
                .push(candidate);
        }
        if by_stem.is_empty() && self.systems.is_empty() {
            return Err(invalid("MiNERVA directory has no usable member listings"));
        }
        Ok(DirectoryIndex {
            by_stem,
            systems: self.systems,
            decoded_bytes,
            complete: !self.incomplete,
        })
    }
}

impl TokenSink for DirectoryRows<'_> {
    type Handle = ();

    fn process_token(&mut self, token: Token, _: u64) -> TokenSinkResult<()> {
        match token {
            Token::TagToken(tag) => match (tag.kind, tag.name.as_ref()) {
                (TagKind::StartTag, "script") => {
                    return TokenSinkResult::RawData(RawKind::ScriptData);
                }
                (
                    TagKind::StartTag,
                    "style" | "iframe" | "xmp" | "noframes" | "noembed" | "noscript",
                ) => {
                    return TokenSinkResult::RawData(RawKind::Rawtext);
                }
                (TagKind::StartTag, "title" | "textarea") => {
                    return TokenSinkResult::RawData(RawKind::Rcdata);
                }
                (TagKind::StartTag, "plaintext") => return TokenSinkResult::Plaintext,
                (TagKind::StartTag, "div") => self.open_div(&tag),
                (TagKind::EndTag, "div") => self.close_div(),
                (TagKind::StartTag, "a") => {
                    if let Some(row) = &mut self.row {
                        row.open_link(&tag);
                    }
                }
                (TagKind::EndTag, "a") => {
                    if let Some(row) = &mut self.row {
                        row.read_name = false;
                    }
                }
                _ => {}
            },
            Token::CharacterTokens(text) => {
                if let Some(row) = &mut self.row
                    && row.read_name
                {
                    row.name.push_str(&text);
                }
            }
            Token::NullCharacterToken => {
                if let Some(row) = &mut self.row
                    && row.read_name
                {
                    row.invalid = true;
                }
            }
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

#[derive(Default)]
struct DirectoryRow {
    depth: usize,
    listed_name: String,
    name: String,
    id: Option<u64>,
    download_id: Option<u64>,
    magnet: Option<String>,
    folder: Option<String>,
    read_name: bool,
    invalid: bool,
}

impl DirectoryRow {
    fn open_link(&mut self, tag: &Tag) {
        let href = attribute(tag, "href").unwrap_or_default();
        if href.starts_with("/browse/") {
            self.invalid |= self.folder.is_some() || self.id.is_some();
            self.folder = Some(href.to_owned());
            self.read_name = true;
        } else if let Some(id) = href.strip_prefix("/rom?id=") {
            let id = id.parse::<u64>().ok().filter(|id| *id != 0);
            self.invalid |= id.is_none() || self.folder.is_some();
            if has_class(tag, "magnet-link-btn") {
                // The button links to a details page. Its id must match the
                // title, and the icon text is never part of the member name.
                let advertised =
                    attribute(tag, "data-rom-id").and_then(|value| value.parse::<u64>().ok());
                self.invalid |= self.download_id.is_some() || id != advertised;
                self.download_id = id;
                self.read_name = false;
            } else {
                self.invalid |= self.id.is_some();
                self.id = id;
                self.read_name = true;
            }
        } else {
            let magnet = attribute(tag, "data-magnet")
                .or_else(|| href.starts_with("magnet:?").then_some(href))
                .or_else(|| {
                    attribute(tag, "onclick")?
                        .strip_prefix("downloadMagnet('")?
                        .strip_suffix("')")
                });
            if let Some(magnet) = magnet {
                self.invalid |= self.magnet.is_some();
                self.magnet = Some(magnet.to_owned());
            }
        }
    }

    fn candidate(&self, scope: &str, system_hash: Option<&str>) -> Option<Candidate> {
        if self.invalid || self.name.contains('/') || self.name.to_lowercase() != self.listed_name {
            return None;
        }
        let path = format!("{scope}/{}", self.name);
        portable_relative_path(&path)?;
        // The directory's data-m identifies a UI entry, not a torrent member.
        let (info_hash, file_index) = match (&self.magnet, self.download_id) {
            (Some(value), None) => {
                let selection = magnet_selection(value).ok()?;
                if system_hash.is_some_and(|hash| hash != selection.0) {
                    return None;
                }
                selection
            }
            (None, Some(id)) if id == self.id? => (system_hash?.to_owned(), None),
            _ => return None,
        };
        Some(Candidate {
            path: format!("./{path}"),
            info_hash,
            file_index,
            id: self.id?,
            origin: CandidateOrigin::Directory,
        })
    }
}

fn has_class(tag: &Tag, class: &str) -> bool {
    attribute(tag, "class")
        .is_some_and(|attr| attr.split_ascii_whitespace().any(|word| word == class))
}

fn attribute<'a>(tag: &'a Tag, name: &str) -> Option<&'a str> {
    tag.attrs
        .iter()
        .find(|attr| attr.name.local.as_ref() == name)
        .map(|attr| attr.value.as_ref())
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    use super::*;

    const HASH: &str = "0123456789abcdef0123456789abcdef01234567";
    const SCOPE: &str = "No-Intro/Example - Portable";

    fn entry(id: u64, listed: &str, actual: &str, hint: &str) -> String {
        format!(
            "<div class='entry' data-name=\"{listed}\"><a href='/rom?id={id}'>{actual}</a>\
             <span>40 KB</span><a href='javascript:void(0)' data-m='4' \
             onclick=\"downloadMagnet('magnet:?xt=urn:btih:{HASH}{hint}')\">Magnet</a></div>"
        )
    }

    #[test]
    fn decodes_exact_member_names_without_guessing_the_file_index() {
        let fixture = format!(
            "<html><script>const placeholder = \"<div class='dir'>\";</script>\
             <div class='dir'><div class='entry search_back'><a href='/browse/'>../</a></div>{}{}</div></html>",
            entry(
                41,
                "rock &amp; roll (world).zip",
                "Rock &amp; Roll (World).zip",
                ""
            ),
            entry(
                42,
                "rock &amp; roll (world).7z",
                "Rock &amp; Roll (World).7z",
                "&amp;so=87"
            )
        );
        let index = read_directory(fixture.as_bytes(), SCOPE).unwrap();
        let mut budget = 4;
        let names = SearchNames::new("Rock & Roll (World).gb", "Rock & Roll (World)").unwrap();
        let results = index.search(&names, &mut budget).unwrap();
        assert!(!results.truncated);
        assert_eq!(results.candidates.len(), 2);
        assert_eq!(results.candidates[0].file_index, None);
        assert_eq!(results.candidates[1].file_index, Some(87));
        assert_eq!(
            results.candidates[0].path,
            format!("./{SCOPE}/Rock & Roll (World).zip")
        );
        assert_eq!(budget, 2);
        let missing = SearchNames::new("Other.gb", "Other").unwrap();
        assert!(
            index
                .search(&missing, &mut budget)
                .unwrap()
                .candidates
                .is_empty()
        );
    }

    #[test]
    fn directory_keys_bind_the_exact_path_and_optional_index() {
        let search_fixture = |actual: &str, hint| {
            let fixture = format!(
                "<div class='dir'>{}</div>",
                entry(42, &actual.to_ascii_lowercase(), actual, hint)
            );
            let index = read_directory(fixture.as_bytes(), SCOPE).unwrap();
            let names = SearchNames::new("sample.gb", "Sample").unwrap();
            let mut budget = 1;
            index
                .search(&names, &mut budget)
                .unwrap()
                .candidates
                .pop()
                .unwrap()
        };
        let plain = search_fixture("Sample.zip", "");
        let hinted = search_fixture("Sample.zip", "&amp;so=87");
        let path = hex::encode(Sha256::digest(plain.path.as_bytes()));
        assert_eq!(plain.key(), format!("42:{HASH}:{path}:directory"));
        assert_eq!(hinted.key(), format!("42:{HASH}:{path}:87:directory"));
        assert_eq!(
            hinted.key(),
            search_fixture("Sample.zip", "&amp;so=87").key()
        );
        assert_ne!(
            hinted.key(),
            search_fixture("Sample.zip", "&amp;so=88").key()
        );
        assert_ne!(
            hinted.key(),
            search_fixture("SAMPLE.ZIP", "&amp;so=87").key()
        );
    }

    #[test]
    fn directory_rejects_conflicting_identifiers_and_falls_back_on_incomplete_misses() {
        let fixture = format!(
            "<div class='dir'>{}{}{}{}<div class='entry'><a href='/browse/sub'>Subdirs</a></div></div>",
            entry(1, "dup.zip", "Dup.zip", ""),
            entry(1, "dup.zip", "Dup.zip", "&amp;so=4"),
            entry(2, "safe.zip", "Safe.zip", ""),
            entry(3, "../other.zip", "../Other.zip", "")
        );
        let index = read_directory(fixture.as_bytes(), SCOPE).unwrap();
        let mut budget = 4;
        let dup = SearchNames::new("Dup.gb", "Dup").unwrap();
        assert!(index.search(&dup, &mut budget).is_none());
        let safe = SearchNames::new("Safe.gb", "Safe").unwrap();
        let result = index.search(&safe, &mut budget).unwrap();
        assert!(result.truncated);
        assert_eq!(result.candidates[0].id, 2);
        assert!(
            read_directory(fixture.split_once("Subdirs").unwrap().0.as_bytes(), SCOPE).is_err()
        );
    }

    #[test]
    fn only_builds_urls_under_the_provider_directory_origin() {
        let url = directory_url("No-Intro/Example - #tags and 100% complete");
        assert_eq!(
            url.as_str(),
            "https://minerva-archive.org/browse/No-Intro/Example%20-%20%23tags%20and%20100%25%20complete/"
        );
    }
}

/// Replay an operator-supplied, unmodified public directory capture offline.
/// Keep provider metadata out of the repository. The expected system and
/// info hash come from an independent inspection of the same snapshot.
#[cfg(test)]
#[test]
#[ignore = "requires a real MiNERVA parent listing, scope, system, and expected info hash"]
fn captured_system_directory() -> Result<(), Box<dyn std::error::Error>> {
    let capture = std::env::var("MINERVA_DIRECTORY_HTML")?;
    let scope = std::env::var("MINERVA_GROUP")?;
    let name = std::env::var("MINERVA_SYSTEM")?;
    let expected = std::env::var("MINERVA_INFO_HASH")?;
    let index = read_directory(std::fs::File::open(capture)?, &scope)?;
    assert_eq!(index.systems.get(&name), Some(&Some(expected.clone())));
    assert_eq!(
        index.decoded_bytes as u64,
        std::fs::metadata(std::env::var("MINERVA_DIRECTORY_HTML")?)?.len()
    );
    if let Ok(file) = std::env::var("MINERVA_MEMBER_HTML") {
        let scope = format!("{scope}/{name}");
        let members = parse_directory(
            std::fs::File::open(&file)?,
            &scope,
            &AtomicBool::new(false),
            Some(&expected),
        )?;
        let expected_count = std::env::var("MINERVA_MEMBER_COUNT")?.parse::<usize>()?;
        assert_eq!(members.decoded_bytes as u64, std::fs::metadata(file)?.len());
        assert!(members.complete);
        assert_eq!(
            members.by_stem.values().map(Vec::len).sum::<usize>(),
            expected_count
        );
        for candidate in members.by_stem.values().flatten() {
            assert_eq!(candidate.info_hash, expected);
            assert!(candidate.file_index.is_none());
            assert!(candidate.path.starts_with(&format!("./{scope}/")));
        }
    }
    Ok(())
}
