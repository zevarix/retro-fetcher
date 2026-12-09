//! Verified metadata intake from the public catalog mirror.
//!
//! Catalog publishers here are distinct from sources that provide game files.
//! Offers never authorize a download outside the fixed mirror origin. A selected
//! offer pins its identity, version, byte length and digest until explicitly
//! replaced by the caller; refreshing an index cannot mutate it.

use std::collections::HashSet;
use std::fmt;
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use quick_xml::Reader;
use quick_xml::events::Event;
use serde::de::{Error as _, IgnoredAny, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use sha2::{Digest, Sha256};

use crate::plan::{MAX_METADATA_BYTES, MAX_PLAN_RECORDS, Plan};

pub const CATALOG_MIRROR_ORIGIN: &str = "https://catalogs.retrodistro.com";

const MAX_INDEX_BYTES: usize = 8 * 1024 * 1024;
const MAX_CATALOG_OFFERS: usize = 20_000;
const MAX_LABEL_BYTES: usize = 1_024;
const MAX_UPSTREAM_BYTES: usize = 4_096;
const PROGRESS_BYTES: usize = 256 * 1024;

/// The stable publisher/system/series identity, independent of a published version.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct CatalogIdentity {
    provider: String,
    system: String,
    series: Option<String>,
}

impl CatalogIdentity {
    pub fn provider(&self) -> &str {
        &self.provider
    }

    pub fn system(&self) -> &str {
        &self.system
    }

    pub fn series(&self) -> Option<&str> {
        self.series.as_deref()
    }
}

/// An immutable selection from a validated index. The digest identifies DAT
/// metadata bytes, not the ROM/component hashes described by those bytes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CatalogOffer {
    identity: CatalogIdentity,
    version: String,
    sha256: String,
    bytes: u64,
    upstream: Option<String>,
}

impl CatalogOffer {
    pub fn identity(&self) -> &CatalogIdentity {
        &self.identity
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Publisher-supplied provenance text. It is never used as a download URL.
    pub fn upstream(&self) -> Option<&str> {
        self.upstream.as_deref()
    }

    /// The index does not specify format or record counts. A small enough offer
    /// remains unchecked until its actual bytes pass integrity and parser checks.
    pub fn compatibility(&self) -> CatalogCompatibility {
        if self.bytes > MAX_METADATA_BYTES as u64 {
            CatalogCompatibility::TooLarge {
                advertised_bytes: self.bytes,
                limit_bytes: MAX_METADATA_BYTES as u64,
            }
        } else {
            CatalogCompatibility::Unchecked
        }
    }

    fn same_selection(&self, other: &Self) -> bool {
        self.identity == other.identity
            && self.version == other.version
            && self.sha256 == other.sha256
            && self.bytes == other.bytes
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CatalogCompatibility {
    Unchecked,
    TooLarge {
        advertised_bytes: u64,
        limit_bytes: u64,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CatalogIndexVersion {
    V2,
    /// V1 is a reduced compatibility inventory. Absence is not proof of removal.
    V1Compatibility,
}

impl CatalogIndexVersion {
    fn path(self) -> &'static str {
        match self {
            Self::V2 => "/v2/catalogs",
            Self::V1Compatibility => "/v1/catalogs",
        }
    }
}

#[derive(Debug)]
pub struct CatalogIndex {
    version: CatalogIndexVersion,
    offers: Vec<CatalogOffer>,
}

impl CatalogIndex {
    pub fn version(&self) -> CatalogIndexVersion {
        self.version
    }

    pub fn offers(&self) -> &[CatalogOffer] {
        &self.offers
    }

    /// Compare a retained selection without substituting the refreshed offer.
    /// Changing only upstream presentation text does not change selected bytes.
    pub fn selection_status(&self, selected: &CatalogOffer) -> CatalogSelectionStatus<'_> {
        match self
            .offers
            .iter()
            .find(|offer| offer.identity == selected.identity)
        {
            Some(current) if current.same_selection(selected) => CatalogSelectionStatus::Current,
            Some(current) => CatalogSelectionStatus::Replaced(current),
            None if self.version == CatalogIndexVersion::V1Compatibility => {
                CatalogSelectionStatus::NotListedInCompatibilityIndex
            }
            None => CatalogSelectionStatus::NotListed,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CatalogSelectionStatus<'a> {
    Current,
    Replaced(&'a CatalogOffer),
    NotListed,
    NotListedInCompatibilityIndex,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CatalogFeedProgress {
    FetchingIndex(CatalogIndexVersion),
    ReadingIndex {
        version: CatalogIndexVersion,
        received_bytes: u64,
    },
    Downloading {
        received_bytes: u64,
        expected_bytes: u64,
    },
    Verifying,
    Parsing,
}

/// Metadata that passed the selected offer's exact byte length and SHA-256,
/// followed by the existing bounded UTF-8 Logiqx parser and plan validation.
///
/// Construction is private. Admission does not approve game-file downloads.
#[derive(Debug)]
pub struct VerifiedCatalog {
    pub(crate) offer: CatalogOffer,
    pub(crate) plan: Plan,
    counts: CatalogCounts,
}

/// Parsed row counts, not unique payloads or runnable download counts.
/// The combined set/ROM/unsupported count is bounded by the DAT record limit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CatalogCounts {
    pub sets: usize,
    pub roms: usize,
    pub unsupported_components: usize,
}

impl VerifiedCatalog {
    pub fn offer(&self) -> &CatalogOffer {
        &self.offer
    }

    pub fn name(&self) -> Option<&str> {
        self.plan.catalog().header.name.as_deref()
    }

    /// The version inside the DAT is separate from the selected feed version.
    pub fn dat_version(&self) -> Option<&str> {
        self.plan.catalog().header.version.as_deref()
    }

    pub fn counts(&self) -> CatalogCounts {
        self.counts
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CatalogResource {
    Index(CatalogIndexVersion),
    Dat,
}

impl fmt::Display for CatalogResource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Index(CatalogIndexVersion::V2) => "V2 catalog index",
            Self::Index(CatalogIndexVersion::V1Compatibility) => "V1 compatibility catalog index",
            Self::Dat => "selected catalog DAT",
        })
    }
}

#[derive(Debug)]
pub enum CatalogFeedError {
    Cancelled,
    Http {
        resource: CatalogResource,
        status: u16,
    },
    Network {
        resource: CatalogResource,
        source: io::Error,
    },
    IndexTooLarge,
    InvalidIndex(String),
    CatalogTooLarge {
        advertised_bytes: u64,
    },
    LengthMismatch {
        expected_bytes: u64,
        observed_bytes: u64,
    },
    DigestMismatch,
    UnsupportedEncoding,
    UnsupportedFormat,
    InvalidDat(String),
}

impl fmt::Display for CatalogFeedError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => formatter.write_str("Catalog operation cancelled"),
            Self::Http { resource, status } => {
                write!(formatter, "The mirror returned HTTP {status} for the {resource}")
            }
            Self::Network { resource, source } => {
                write!(formatter, "Could not read the {resource}. {source}")
            }
            Self::IndexTooLarge => write!(
                formatter,
                "The catalog index exceeds the {} MiB limit",
                MAX_INDEX_BYTES / (1024 * 1024)
            ),
            Self::InvalidIndex(reason) => write!(formatter, "Invalid catalog index. {reason}"),
            Self::CatalogTooLarge { advertised_bytes } => write!(
                formatter,
                "This catalog advertises {advertised_bytes} bytes; DAT metadata may be up to {} MiB",
                MAX_METADATA_BYTES / (1024 * 1024)
            ),
            Self::LengthMismatch {
                expected_bytes,
                observed_bytes,
            } => write!(
                formatter,
                "Catalog byte length mismatch: expected {expected_bytes}, observed {observed_bytes} before stopping"
            ),
            Self::DigestMismatch => formatter.write_str(
                "Catalog SHA-256 mismatch; the downloaded metadata was not admitted",
            ),
            Self::UnsupportedEncoding => {
                formatter.write_str("This catalog is not UTF-8; only UTF-8 Logiqx DATs are supported")
            }
            Self::UnsupportedFormat => formatter.write_str(
                "This catalog is not supported Logiqx datafile XML; MAME and ClrMamePro formats require separate adapters",
            ),
            Self::InvalidDat(reason) => write!(
                formatter,
                "This DAT could not be admitted (at most {MAX_PLAN_RECORDS} sets and components combined). {reason}"
            ),
        }
    }
}

impl std::error::Error for CatalogFeedError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Network { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Blocking metadata client intended for a worker thread. Requests have bounded
/// DNS/connect/read/global timeouts; cancellation is checked before and after
/// requests, each body read, and parser admission. A pending blocking read must
/// return or time out before cancellation is observed. Parsing uses the existing
/// byte/record limits and discards its result if cancellation arrived meanwhile.
pub struct CatalogFeed {
    agent: ureq::Agent,
    origin: String,
}

impl Default for CatalogFeed {
    fn default() -> Self {
        Self::new()
    }
}

impl CatalogFeed {
    pub fn new() -> Self {
        Self {
            agent: build_agent(true),
            origin: CATALOG_MIRROR_ORIGIN.into(),
        }
    }

    pub fn fetch_index(
        &self,
        stopped: &AtomicBool,
        progress: &mut impl FnMut(CatalogFeedProgress),
    ) -> Result<CatalogIndex, CatalogFeedError> {
        let mut version = CatalogIndexVersion::V2;
        loop {
            check_cancelled(stopped)?;
            progress(CatalogFeedProgress::FetchingIndex(version));
            let resource = CatalogResource::Index(version);
            let mut response = self.get(version.path(), resource, stopped)?;
            let status = response.status().as_u16();
            if version == CatalogIndexVersion::V2 && status == 404 {
                // No other status or parse/read failure authorizes a downgrade.
                version = CatalogIndexVersion::V1Compatibility;
                continue;
            }
            require_success(status, resource)?;
            let bytes = read_bounded(
                response.body_mut().as_reader(),
                MAX_INDEX_BYTES,
                stopped,
                |_| {},
                |received| {
                    progress(CatalogFeedProgress::ReadingIndex {
                        version,
                        received_bytes: received as u64,
                    });
                },
            )
            .map_err(|failure| match failure {
                ReadFailure::TooLarge { .. } => CatalogFeedError::IndexTooLarge,
                ReadFailure::Cancelled => CatalogFeedError::Cancelled,
                ReadFailure::Io(source) => CatalogFeedError::Network { resource, source },
            })?;
            check_cancelled(stopped)?;
            let index = parse_index(&bytes, version)?;
            check_cancelled(stopped)?;
            return Ok(index);
        }
    }

    /// Fetch exactly the retained digest. No latest-version lookup or upstream
    /// redirect can substitute bytes for the caller's selected offer.
    pub fn download(
        &self,
        offer: &CatalogOffer,
        stopped: &AtomicBool,
        progress: &mut impl FnMut(CatalogFeedProgress),
    ) -> Result<VerifiedCatalog, CatalogFeedError> {
        check_cancelled(stopped)?;
        if matches!(offer.compatibility(), CatalogCompatibility::TooLarge { .. }) {
            return Err(CatalogFeedError::CatalogTooLarge {
                advertised_bytes: offer.bytes,
            });
        }
        let expected =
            usize::try_from(offer.bytes).map_err(|_| CatalogFeedError::CatalogTooLarge {
                advertised_bytes: offer.bytes,
            })?;
        progress(CatalogFeedProgress::Downloading {
            received_bytes: 0,
            expected_bytes: offer.bytes,
        });
        let resource = CatalogResource::Dat;
        let mut response = self.get(&format!("/v1/dat/{}", offer.sha256), resource, stopped)?;
        require_success(response.status().as_u16(), resource)?;
        let mut digest = Sha256::new();
        let bytes = read_bounded(
            response.body_mut().as_reader(),
            expected,
            stopped,
            |chunk| digest.update(chunk),
            |received| {
                progress(CatalogFeedProgress::Downloading {
                    received_bytes: received as u64,
                    expected_bytes: offer.bytes,
                });
            },
        )
        .map_err(|failure| match failure {
            ReadFailure::TooLarge { observed } => CatalogFeedError::LengthMismatch {
                expected_bytes: offer.bytes,
                observed_bytes: observed as u64,
            },
            ReadFailure::Cancelled => CatalogFeedError::Cancelled,
            ReadFailure::Io(source) => CatalogFeedError::Network { resource, source },
        })?;
        check_cancelled(stopped)?;
        progress(CatalogFeedProgress::Verifying);
        if bytes.len() != expected {
            return Err(CatalogFeedError::LengthMismatch {
                expected_bytes: offer.bytes,
                observed_bytes: bytes.len() as u64,
            });
        }
        if hex::encode(digest.finalize()) != offer.sha256 {
            return Err(CatalogFeedError::DigestMismatch);
        }
        check_cancelled(stopped)?;
        progress(CatalogFeedProgress::Parsing);
        check_cancelled(stopped)?;
        let xml = std::str::from_utf8(&bytes).map_err(|_| CatalogFeedError::UnsupportedEncoding)?;
        require_logiqx(xml, stopped)?;
        let plan = Plan::from_dat(&bytes).map_err(|error| {
            let reason: String = error.to_string().chars().take(512).collect();
            CatalogFeedError::InvalidDat(crate::safe_diagnostic(&reason))
        })?;
        check_cancelled(stopped)?;
        // The parser's shared 500,000-record budget bounds these sums.
        let counts = CatalogCounts {
            sets: plan.sets().len(),
            roms: plan.sets().iter().map(|set| set.roms.len()).sum(),
            unsupported_components: plan.sets().iter().map(|set| set.unsupported.len()).sum(),
        };
        Ok(VerifiedCatalog {
            offer: offer.clone(),
            plan,
            counts,
        })
    }

    fn get(
        &self,
        path: &str,
        resource: CatalogResource,
        stopped: &AtomicBool,
    ) -> Result<ureq::http::Response<ureq::Body>, CatalogFeedError> {
        check_cancelled(stopped)?;
        let result = self
            .agent
            .get(format!("{}{path}", self.origin))
            .header(
                "Accept",
                match resource {
                    CatalogResource::Index(_) => "application/json",
                    CatalogResource::Dat => "application/xml, text/xml, application/octet-stream",
                },
            )
            .call();
        check_cancelled(stopped)?;
        result.map_err(|error| {
            let kind = match &error {
                ureq::Error::Timeout(_) => io::ErrorKind::TimedOut,
                ureq::Error::Io(error) => error.kind(),
                _ => io::ErrorKind::Other,
            };
            CatalogFeedError::Network {
                resource,
                source: io::Error::new(kind, error),
            }
        })
    }
}

fn build_agent(https_only: bool) -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .https_only(https_only)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_resolve(Some(Duration::from_secs(5)))
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_recv_response(Some(Duration::from_secs(10)))
            .timeout_per_read(Some(Duration::from_secs(2)))
            .timeout_global(Some(Duration::from_secs(60)))
            .user_agent(concat!("retro-fetcher/", env!("CARGO_PKG_VERSION")))
            .build(),
    )
}

fn require_success(status: u16, resource: CatalogResource) -> Result<(), CatalogFeedError> {
    if status == 200 {
        Ok(())
    } else {
        Err(CatalogFeedError::Http { resource, status })
    }
}

fn check_cancelled(stopped: &AtomicBool) -> Result<(), CatalogFeedError> {
    if stopped.load(Ordering::Relaxed) {
        Err(CatalogFeedError::Cancelled)
    } else {
        Ok(())
    }
}

enum ReadFailure {
    Cancelled,
    TooLarge { observed: usize },
    Io(io::Error),
}

/// Read at most limit + one sentinel byte. Declared HTTP lengths and compression
/// headers never replace accounting over actual decoded response bytes.
fn read_bounded(
    mut reader: impl Read,
    limit: usize,
    stopped: &AtomicBool,
    mut chunk: impl FnMut(&[u8]),
    mut progress: impl FnMut(usize),
) -> Result<Vec<u8>, ReadFailure> {
    let mut bytes = Vec::new();
    let mut buffer = [0; 64 * 1024];
    let mut reported = 0;
    loop {
        if stopped.load(Ordering::Relaxed) {
            return Err(ReadFailure::Cancelled);
        }
        // Every prior append fit the limit. The sentinel detects extra bytes
        // even when the server omits or understates Content-Length.
        let remaining = limit - bytes.len();
        let read_limit = remaining.min(buffer.len() - 1) + 1;
        let read = reader.read(&mut buffer[..read_limit]);
        if stopped.load(Ordering::Relaxed) {
            return Err(ReadFailure::Cancelled);
        }
        let count = match read {
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(ReadFailure::Io(error)),
        };
        if count == 0 {
            if bytes.len() != reported {
                progress(bytes.len());
            }
            return Ok(bytes);
        }
        if count > remaining {
            return Err(ReadFailure::TooLarge {
                observed: bytes.len() + count,
            });
        }
        chunk(&buffer[..count]);
        bytes.extend_from_slice(&buffer[..count]);
        if bytes.len() - reported >= PROGRESS_BYTES {
            progress(bytes.len());
            reported = bytes.len();
        }
    }
}

#[derive(Deserialize)]
struct IndexDocument {
    catalogs: BoundedOffers,
}

struct BoundedOffers(Vec<RawOffer>);

impl<'de> Deserialize<'de> for BoundedOffers {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OffersVisitor;
        impl<'de> Visitor<'de> for OffersVisitor {
            type Value = BoundedOffers;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a bounded array of catalog offers")
            }

            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> Result<Self::Value, A::Error> {
                let mut offers = Vec::new();
                while offers.len() < MAX_CATALOG_OFFERS {
                    let Some(offer) = sequence.next_element()? else {
                        return Ok(BoundedOffers(offers));
                    };
                    offers.push(offer);
                }
                if sequence.next_element::<IgnoredAny>()?.is_some() {
                    return Err(A::Error::custom("catalog offer count limit exceeded"));
                }
                Ok(BoundedOffers(offers))
            }
        }
        deserializer.deserialize_seq(OffersVisitor)
    }
}

#[derive(Deserialize)]
struct RawOffer {
    provider: String,
    system: String,
    series: Option<String>,
    version: String,
    sha256: String,
    bytes: u64,
    upstream: Option<String>,
}

/// Parse and validate a local mirror index using the feed's size, field and identity limits.
/// Offers describe advertised metadata. Downloaded DAT verification and admission are separate.
pub fn parse_index(
    bytes: &[u8],
    version: CatalogIndexVersion,
) -> Result<CatalogIndex, CatalogFeedError> {
    if bytes.len() > MAX_INDEX_BYTES {
        return Err(CatalogFeedError::IndexTooLarge);
    }
    let document: IndexDocument = serde_json::from_slice(bytes).map_err(|error| {
        // JSON error text can echo untrusted fields. Keep useful position only.
        CatalogFeedError::InvalidIndex(format!(
            "Expected a complete catalog array with at most {MAX_CATALOG_OFFERS} offers (line {}, column {})",
            error.line(),
            error.column()
        ))
    })?;
    let mut seen = HashSet::new();
    let mut offers = Vec::with_capacity(document.catalogs.0.len());
    for (index, row) in document.catalogs.0.into_iter().enumerate() {
        let row_number = index + 1;
        for (name, value) in [
            ("provider", Some(row.provider.as_str())),
            ("system", Some(row.system.as_str())),
            ("series", row.series.as_deref()),
            ("version", Some(row.version.as_str())),
        ] {
            if value.is_some_and(|value| !valid_text(value, MAX_LABEL_BYTES)) {
                return Err(CatalogFeedError::InvalidIndex(format!(
                    "Catalog row {row_number} has an empty, oversized or invalid {name}"
                )));
            }
        }
        if row
            .upstream
            .as_deref()
            .is_some_and(|value| !valid_text(value, MAX_UPSTREAM_BYTES))
        {
            return Err(CatalogFeedError::InvalidIndex(format!(
                "Catalog row {row_number} has invalid upstream provenance"
            )));
        }
        if row.sha256.len() != 64 || !row.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(CatalogFeedError::InvalidIndex(format!(
                "Catalog row {row_number} requires a 64-digit SHA-256"
            )));
        }
        let identity = CatalogIdentity {
            provider: row.provider,
            system: row.system,
            series: row.series,
        };
        if !seen.insert(identity.clone()) {
            return Err(CatalogFeedError::InvalidIndex(format!(
                "Catalog row {row_number} duplicates a provider/system/series identity"
            )));
        }
        offers.push(CatalogOffer {
            identity,
            version: row.version,
            sha256: row.sha256.to_ascii_lowercase(),
            bytes: row.bytes,
            upstream: row.upstream,
        });
    }
    Ok(CatalogIndex { version, offers })
}

fn valid_text(value: &str, limit: usize) -> bool {
    !value.trim().is_empty() && value.len() <= limit && !value.chars().any(char::is_control)
}

/// This only classifies the root. The existing DAT parser remains authoritative
/// for the complete document, XML declaration, records and component semantics.
fn require_logiqx(xml: &str, stopped: &AtomicBool) -> Result<(), CatalogFeedError> {
    let mut reader = Reader::from_str(xml);
    loop {
        check_cancelled(stopped)?;
        match reader.read_event() {
            Ok(Event::Start(tag) | Event::Empty(tag)) => {
                return if tag.name().into_inner() == "datafile" {
                    Ok(())
                } else {
                    Err(CatalogFeedError::UnsupportedFormat)
                };
            }
            Ok(Event::Eof) => return Err(CatalogFeedError::UnsupportedFormat),
            Ok(_) => {}
            Err(_) => {
                return Err(CatalogFeedError::InvalidDat(
                    "Malformed XML before the catalog root".into(),
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests;
