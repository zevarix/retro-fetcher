//! Public catalog search and file listings from Internet Archive.

use std::collections::HashSet;
use std::fmt;
use std::io::{self, Read};
use std::time::Duration;

use serde::de::{Error as _, IgnoredAny, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};

use crate::plan::{validate_internet_archive_file_path, validate_internet_archive_item_id};

const MAX_METADATA_BYTES: u64 = 16 * 1024 * 1024;
const MAX_LISTED_FILES: usize = 50_000;
const MAX_SEARCH_BYTES: u64 = 256 * 1024;
pub(crate) const MAX_SEARCH_ITEMS: usize = 6;
pub(crate) const MAX_SEARCH_ITEM_ID_BYTES: usize = 256;

pub(crate) struct InternetArchive {
    agent: ureq::Agent,
}

#[derive(Debug)]
pub(crate) struct ItemListing {
    pub item_id: String,
    pub files: Vec<ListedFile>,
}

#[derive(Debug)]
pub(crate) struct InspectedItem {
    pub identity: ItemIdentity,
    pub listing: ItemListing,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ItemIdentity {
    #[serde(rename = "identifier")]
    pub item_id: String,
    #[serde(default, deserialize_with = "optional_title")]
    pub title: Option<String>,
    #[serde(default)]
    pub collection: TextValues,
    #[serde(default)]
    pub subject: TextValues,
}

// Internet Archive metadata can represent a single value as a string or array.
// Optional display fields can be skipped if an uploader used another shape.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(crate) enum TextValues {
    One(String),
    Many(Vec<String>),
    Other(IgnoredAny),
}

impl Default for TextValues {
    fn default() -> Self {
        Self::Other(IgnoredAny)
    }
}

impl TextValues {
    pub(crate) fn as_slice(&self) -> &[String] {
        match self {
            Self::One(value) => std::slice::from_ref(value),
            Self::Many(values) => values,
            Self::Other(_) => &[],
        }
    }
}

#[derive(Debug)]
pub(crate) struct ListedFile {
    pub path: String,
    pub size: Option<u64>,
    pub md5: Option<String>,
    pub sha1: Option<String>,
    pub crc32: Option<String>,
}

impl InternetArchive {
    pub(crate) fn new() -> Self {
        let config = ureq::Agent::config_builder()
            .https_only(true)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_global(Some(Duration::from_secs(20)))
            .user_agent(concat!("retro-fetcher/", env!("CARGO_PKG_VERSION")))
            .build();
        Self {
            agent: ureq::Agent::new_with_config(config),
        }
    }

    pub(crate) fn list_item(&self, item_id: &str) -> io::Result<ItemListing> {
        Ok(self.inspect_item(item_id)?.listing)
    }

    pub(crate) fn search_items(&self, query: &str) -> io::Result<Vec<ItemIdentity>> {
        let mut request = self
            .agent
            .get("https://archive.org/advancedsearch.php")
            .header("Accept", "application/json")
            .query("q", query)
            .query("rows", MAX_SEARCH_ITEMS.to_string())
            .query("page", "1")
            .query("output", "json");
        for field in ["identifier", "title", "collection", "subject"] {
            request = request.query("fl[]", field);
        }
        let mut response = request.call().map_err(|error| {
            io::Error::other(format!(
                "Could not reach Internet Archive catalog search. {error}"
            ))
        })?;
        let status = response.status().as_u16();
        if status != 200 {
            return Err(io::Error::other(format!(
                "Internet Archive catalog search returned HTTP {status}"
            )));
        }
        let mut bytes = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(MAX_SEARCH_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("Could not read Internet Archive search results. {error}"),
                )
            })?;
        if bytes.len() as u64 > MAX_SEARCH_BYTES {
            return Err(invalid_data(
                "Internet Archive catalog search response is too large".into(),
            ));
        }
        parse_search_results(&bytes)
    }

    pub(crate) fn inspect_item(&self, item_id: &str) -> io::Result<InspectedItem> {
        validate_internet_archive_item_id(item_id)?;
        let mut response = self
            .agent
            .get(format!("https://archive.org/metadata/{item_id}"))
            .header("Accept", "application/json")
            .call()
            .map_err(|error| {
                use crate::discovery_diagnostics::{certificate_error, is_certificate_error};

                let context = format!("Could not reach Internet Archive for {item_id:?}");
                if is_certificate_error(&error) {
                    return certificate_error(
                        io::ErrorKind::Other,
                        format!("{context}. TLS certificate validation failed"),
                    );
                }
                let kind = match &error {
                    ureq::Error::Timeout(_) => io::ErrorKind::TimedOut,
                    ureq::Error::Io(error) => error.kind(),
                    _ => io::ErrorKind::Other,
                };
                io::Error::new(kind, format!("{context}. {error}"))
            })?;
        match response.status().as_u16() {
            200 => {}
            401 | 403 => return Err(restricted_item(item_id)),
            404 | 410 => return Err(missing_item(item_id)),
            status => {
                let kind = match status {
                    408 => io::ErrorKind::TimedOut,
                    429 => io::ErrorKind::WouldBlock,
                    _ => io::ErrorKind::Other,
                };
                return Err(io::Error::new(
                    kind,
                    format!("Internet Archive returned HTTP {status} for {item_id:?}"),
                ));
            }
        }

        let mut bytes = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(MAX_METADATA_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("Could not read the Internet Archive listing for {item_id:?}. {error}"),
                )
            })?;
        if bytes.len() as u64 > MAX_METADATA_BYTES {
            return Err(invalid_data(format!(
                "Internet Archive listing for {item_id:?} exceeds {} MiB",
                MAX_METADATA_BYTES / (1024 * 1024)
            )));
        }
        parse_item(item_id, &bytes)
    }
}

fn parse_search_results(bytes: &[u8]) -> io::Result<Vec<ItemIdentity>> {
    #[derive(Deserialize)]
    struct SearchResponse {
        response: SearchPage,
    }

    #[derive(Deserialize)]
    struct SearchPage {
        docs: Vec<ItemIdentity>,
    }

    let result: SearchResponse = serde_json::from_slice(bytes).map_err(|error| {
        invalid_data(format!(
            "Invalid Internet Archive catalog search response. {error}"
        ))
    })?;
    let items = result.response.docs;
    if items.len() > MAX_SEARCH_ITEMS {
        return Err(invalid_data(
            "Internet Archive returned too many search results".into(),
        ));
    }
    let mut seen = HashSet::new();
    for item in &items {
        if item.item_id.len() > MAX_SEARCH_ITEM_ID_BYTES
            || validate_internet_archive_item_id(&item.item_id).is_err()
        {
            return Err(invalid_data(
                "Internet Archive search returned an invalid item ID".into(),
            ));
        }
        if !seen.insert(&item.item_id) {
            return Err(invalid_data(
                "Internet Archive search returned a duplicate item ID".into(),
            ));
        }
    }
    Ok(items)
}

fn parse_item(item_id: &str, bytes: &[u8]) -> io::Result<InspectedItem> {
    let listing: MetadataResponse = serde_json::from_slice(bytes).map_err(|error| {
        invalid_data(format!(
            "Invalid Internet Archive listing for {item_id:?}. {error}"
        ))
    })?;
    if listing.is_dark.is_some_and(|flag| flag.0) {
        return Err(restricted_item(item_id));
    }
    if listing.nodownload.is_some_and(|flag| flag.0) {
        return Err(io::Error::other(format!(
            "Internet Archive item {item_id:?} is not ready for downloading"
        )));
    }
    if let Some(error) = listing.error {
        let reason: String = error.chars().take(200).collect();
        return Err(io::Error::other(format!(
            "Internet Archive reported an error for {item_id:?}. {reason:?}"
        )));
    }
    let metadata = listing.metadata.ok_or_else(|| missing_item(item_id))?;
    if metadata.identifier != item_id {
        return Err(invalid_data(format!(
            "Internet Archive returned a different item identifier for {item_id:?}"
        )));
    }
    if metadata.access_restricted_item.is_some_and(|flag| flag.0)
        || metadata.access_restricted.is_some_and(|flag| flag.0)
    {
        return Err(restricted_item(item_id));
    }

    let BoundedFiles(records) = listing.files.ok_or_else(|| {
        invalid_data(format!(
            "Internet Archive item {item_id:?} has no file listing"
        ))
    })?;
    if listing
        .files_count
        .is_some_and(|count| count != records.len() as u64)
    {
        return Err(invalid_data(format!(
            "Internet Archive returned an incomplete file listing for {item_id:?}"
        )));
    }

    let mut paths = HashSet::new();
    let mut files = Vec::new();
    for (index, record) in records.into_iter().enumerate() {
        let file_number = index + 1;
        if !paths.insert(record.name.clone()) {
            return Err(invalid_data(format!(
                "Internet Archive item {item_id:?} has a duplicate file name at row {file_number}"
            )));
        }
        if record.private.as_ref().is_some_and(|flag| flag.0) {
            continue;
        }
        let file = record.into_listed_file().map_err(|error| {
            invalid_data(format!(
                "Invalid file row {file_number} in Internet Archive item {item_id:?}. {error}"
            ))
        })?;
        files.push(file);
    }
    Ok(InspectedItem {
        identity: ItemIdentity {
            item_id: metadata.identifier,
            title: metadata.title,
            collection: metadata.collection,
            subject: metadata.subject,
        },
        listing: ItemListing {
            item_id: item_id.to_owned(),
            files,
        },
    })
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct MetadataResponse {
    metadata: Option<ItemMetadata>,
    files: Option<BoundedFiles>,
    files_count: Option<u64>,
    is_dark: Option<Flag>,
    nodownload: Option<Flag>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct ItemMetadata {
    identifier: String,
    #[serde(default, deserialize_with = "optional_title")]
    title: Option<String>,
    #[serde(default)]
    collection: TextValues,
    #[serde(default)]
    subject: TextValues,
    #[serde(rename = "access-restricted-item")]
    access_restricted_item: Option<Flag>,
    #[serde(rename = "access-restricted")]
    access_restricted: Option<Flag>,
}

fn optional_title<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    let title = TextValues::deserialize(deserializer)?;
    Ok(match title {
        TextValues::One(text) => Some(text),
        TextValues::Many(text) => text.into_iter().next(),
        TextValues::Other(_) => None,
    })
}

#[derive(Deserialize)]
struct FileRecord {
    name: String,
    size: Option<FileSize>,
    md5: Option<String>,
    sha1: Option<String>,
    crc32: Option<String>,
    private: Option<Flag>,
}

impl FileRecord {
    fn into_listed_file(self) -> io::Result<ListedFile> {
        validate_internet_archive_file_path(&self.name)?;
        Ok(ListedFile {
            path: self.name,
            size: self.size.map(|size| size.0),
            md5: self
                .md5
                .map(|hash| normalize_hash(hash, 32, "MD5"))
                .transpose()?,
            sha1: self
                .sha1
                .map(|hash| normalize_hash(hash, 40, "SHA-1"))
                .transpose()?,
            crc32: self
                .crc32
                .map(|hash| normalize_hash(hash, 8, "CRC32"))
                .transpose()?,
        })
    }
}

fn normalize_hash(mut hash: String, width: usize, label: &str) -> io::Result<String> {
    // The API can report CRC32 without its leading zeroes.
    let valid_width = if width == 8 {
        (1..=width).contains(&hash.len())
    } else {
        hash.len() == width
    };
    if !valid_width || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(invalid_data(format!(
            "Invalid {label} digest in the file listing"
        )));
    }
    hash.make_ascii_lowercase();
    if hash.len() < width {
        return Ok(format!("{hash:0>width$}"));
    }
    Ok(hash)
}

struct BoundedFiles(Vec<FileRecord>);

impl<'de> Deserialize<'de> for BoundedFiles {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct FilesVisitor;

        impl<'de> Visitor<'de> for FilesVisitor {
            type Value = BoundedFiles;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an Internet Archive file listing")
            }

            fn visit_seq<S: SeqAccess<'de>>(
                self,
                mut sequence: S,
            ) -> Result<Self::Value, S::Error> {
                let mut files = Vec::new();
                while files.len() < MAX_LISTED_FILES {
                    let Some(file) = sequence.next_element()? else {
                        return Ok(BoundedFiles(files));
                    };
                    files.push(file);
                }
                if sequence.next_element::<IgnoredAny>()?.is_some() {
                    return Err(S::Error::custom(format!(
                        "Internet Archive listing exceeds {MAX_LISTED_FILES} file records"
                    )));
                }
                Ok(BoundedFiles(files))
            }
        }

        input.deserialize_seq(FilesVisitor)
    }
}

struct FileSize(u64);

impl<'de> Deserialize<'de> for FileSize {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct SizeVisitor;

        impl Visitor<'_> for SizeVisitor {
            type Value = FileSize;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an unsigned file size or decimal string")
            }

            fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<FileSize, E> {
                Ok(FileSize(value))
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<FileSize, E> {
                if value.bytes().all(|byte| byte.is_ascii_digit()) {
                    return value.parse().map(FileSize).map_err(E::custom);
                }
                Err(E::custom("invalid decimal file size"))
            }
        }

        input.deserialize_any(SizeVisitor)
    }
}

struct Flag(bool);

impl<'de> Deserialize<'de> for Flag {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct FlagVisitor;

        impl Visitor<'_> for FlagVisitor {
            type Value = Flag;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an Internet Archive boolean flag")
            }

            fn visit_bool<E: serde::de::Error>(self, value: bool) -> Result<Flag, E> {
                Ok(Flag(value))
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Flag, E> {
                match value {
                    "true" => Ok(Flag(true)),
                    "false" => Ok(Flag(false)),
                    _ => Err(E::custom("invalid Internet Archive boolean flag")),
                }
            }
        }

        input.deserialize_any(FlagVisitor)
    }
}

fn missing_item(item_id: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        format!("Internet Archive item {item_id:?} was not found"),
    )
}

fn restricted_item(item_id: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("Internet Archive item {item_id:?} is restricted or unavailable to public access"),
    )
}

fn invalid_data(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_unsupported_display_fields_in_exact_file_listings() -> io::Result<()> {
        let item = parse_item(
            "test-item",
            br#"{
                "metadata":{
                    "identifier":"test-item",
                    "title":{"en":"Test"},
                    "collection":"software",
                    "subject":["Game",null]
                },
                "files_count":1,
                "files":[{"name":"data/game.bin","size":"4","md5":"00000000000000000000000000000001"}]
            }"#,
        )?;
        assert_eq!(item.identity.title, None);
        assert_eq!(item.identity.collection.as_slice(), ["software"]);
        assert!(item.identity.subject.as_slice().is_empty());
        assert_eq!(item.listing.item_id, "test-item");
        assert_eq!(item.listing.files.len(), 1);
        let file = &item.listing.files[0];
        assert_eq!(file.path, "data/game.bin");
        assert_eq!(file.size, Some(4));
        assert_eq!(
            file.md5.as_deref(),
            Some("00000000000000000000000000000001")
        );
        Ok(())
    }

    #[test]
    fn search_keeps_item_ids_and_supported_display_fields() -> io::Result<()> {
        let items = parse_search_results(
            br#"{"response":{"docs":[
                {"identifier":"odd-fields","title":{"en":"Test"},"collection":42,"subject":["Game",null]},
                {"identifier":"normal-fields","title":["Normal"],"subject":"Game"}
            ]}}"#,
        )?;
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].item_id, "odd-fields");
        assert_eq!(items[0].title, None);
        assert!(items[0].collection.as_slice().is_empty());
        assert!(items[0].subject.as_slice().is_empty());
        assert_eq!(items[1].item_id, "normal-fields");
        assert_eq!(items[1].title.as_deref(), Some("Normal"));
        assert_eq!(items[1].subject.as_slice(), ["Game"]);
        Ok(())
    }

    #[test]
    fn reads_bounded_catalog_search_results_with_public_item_identity() -> io::Result<()> {
        let items = parse_search_results(
            br#"{"response":{"numFound":23,"docs":[
                {"identifier":"example-game","title":"Homebrew Example","collection":"software"},
                {"identifier":"example-collection","subject":["Test System","Homebrew"]}
            ]}}"#,
        )?;
        assert_eq!(items[0].item_id, "example-game");
        assert_eq!(items[0].title.as_deref(), Some("Homebrew Example"));
        assert_eq!(items[0].collection.as_slice(), ["software"]);
        assert_eq!(items[1].subject.as_slice(), ["Test System", "Homebrew"]);

        for docs in [
            r#"[{"identifier":"../outside"}]"#.to_owned(),
            r#"[{"identifier":"example"},{"identifier":"example"}]"#.to_owned(),
            format!(
                "[{}]",
                (0..=MAX_SEARCH_ITEMS)
                    .map(|index| format!(r#"{{"identifier":"example-{index}"}}"#))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        ] {
            let response = format!(r#"{{"response":{{"docs":{docs}}}}}"#);
            assert_eq!(
                parse_search_results(response.as_bytes())
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidData
            );
        }
        Ok(())
    }

    #[test]
    fn reads_public_files_with_exact_paths_and_normalized_hashes() -> io::Result<()> {
        let item = parse_item(
            "test-item",
            br#"{
                "metadata":{"identifier":"test-item","title":"Test"},
                "files_count":3,
                "files":[
                    {
                        "name":"Data Folder/sample & demo.bin",
                        "size":"12345",
                        "md5":"0123456789ABCDEF0123456789ABCDEF",
                        "sha1":"0123456789ABCDEF0123456789ABCDEF01234567",
                        "crc32":"F6606B",
                        "source":"original"
                    },
                    {"name":"manual.bin","size":25,"private":false},
                    {"name":"private.bin","private":"true"}
                ]
            }"#,
        )?;
        assert_eq!(item.identity.title.as_deref(), Some("Test"));
        let listing = item.listing;
        assert_eq!(listing.item_id, "test-item");
        assert_eq!(listing.files.len(), 2);
        let first = &listing.files[0];
        assert_eq!(first.path, "Data Folder/sample & demo.bin");
        assert_eq!(first.size, Some(12_345));
        assert_eq!(
            first.md5.as_deref(),
            Some("0123456789abcdef0123456789abcdef")
        );
        assert_eq!(
            first.sha1.as_deref(),
            Some("0123456789abcdef0123456789abcdef01234567")
        );
        assert_eq!(first.crc32.as_deref(), Some("00f6606b"));
        assert_eq!(listing.files[1].size, Some(25));
        assert_eq!(listing.files[1].md5, None);
        Ok(())
    }

    #[test]
    fn reports_missing_or_restricted_items_before_offering_files() {
        let cases = [
            ("[]", io::ErrorKind::NotFound),
            ("{}", io::ErrorKind::NotFound),
            (r#"{"is_dark":true}"#, io::ErrorKind::PermissionDenied),
            (
                r#"{"nodownload":true,"metadata":{"identifier":"test-item"},"files":[{"name":"queued.bin"}]}"#,
                io::ErrorKind::Other,
            ),
            (
                r#"{"metadata":{"identifier":"test-item","access-restricted-item":"true"},"files":[{"name":"hidden.bin"}]}"#,
                io::ErrorKind::PermissionDenied,
            ),
        ];
        for (json, expected) in cases {
            let error = parse_item("test-item", json.as_bytes()).unwrap_err();
            assert_eq!(error.kind(), expected, "{json}");
        }
    }

    #[test]
    fn rejects_mismatched_or_unsafe_file_listings() {
        let cases = [
            (
                r#"{"metadata":{"identifier":"wrong-item"},"files":[]}"#,
                "different item identifier",
            ),
            (
                r#"{"metadata":{"identifier":"test-item"}}"#,
                "has no file listing",
            ),
            (
                r#"{"metadata":{"identifier":"test-item"},"files":[],"files_count":1}"#,
                "incomplete file listing",
            ),
            (
                r#"{"metadata":{"identifier":"test-item"},"files":[{"name":"file.bin"},{"name":"file.bin","private":true}]}"#,
                "duplicate file name",
            ),
            (
                r#"{"metadata":{"identifier":"test-item"},"files":[{"name":"../unsafe.bin"}]}"#,
                "file row 1",
            ),
            (
                r#"{"metadata":{"identifier":"test-item"},"files":[{"name":"file.bin","md5":"invalid"}]}"#,
                "MD5",
            ),
            (
                r#"{"metadata":{"identifier":"test-item"},"files":[{"name":"file.bin","size":[1]}]}"#,
                "unsigned file size",
            ),
        ];
        for (json, expected) in cases {
            let error = parse_item("test-item", json.as_bytes()).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{json}");
            assert!(error.to_string().contains(expected), "{error}");
        }
    }
}
