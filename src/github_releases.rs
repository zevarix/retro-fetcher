//! Exact asset listings from public GitHub releases.

use std::collections::HashSet;
use std::fmt;
use std::io::{self, Read};
use std::time::Duration;

use serde::de::{self, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use ureq::http::Response;

use crate::sources::SourceReview;

const MAX_LISTING_BYTES: usize = 4 * 1024 * 1024;
const MAX_ERROR_BYTES: usize = 16 * 1024;
const MAX_RELEASE_ASSETS: usize = 1000;
const MAX_TAG_BYTES: usize = 1024;

/// Identifies a user-selected GitHub release by repository and exact tag.
#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GithubReleaseScope {
    pub repository: String,
    pub tag: String,
}

impl GithubReleaseScope {
    /// Parses `owner/repo@tag`, preserving the tag and normalizing repository case.
    pub fn parse(input: &str) -> io::Result<Self> {
        let (repository, tag) = input.trim().split_once('@').ok_or_else(invalid_scope)?;
        let scope = Self {
            repository: repository.to_ascii_lowercase(),
            tag: tag.to_owned(),
        };
        scope.validate()?;
        Ok(scope)
    }

    pub(crate) fn validate(&self) -> io::Result<()> {
        let (owner, repository) = self.repository.split_once('/').ok_or_else(invalid_scope)?;
        let lowercase_alphanumeric = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
        if owner.len() > 39
            || !owner.starts_with(|character: char| character.is_ascii_alphanumeric())
            || !owner.ends_with(|character: char| character.is_ascii_alphanumeric())
            || !owner
                .bytes()
                .all(|byte| lowercase_alphanumeric(byte) || byte == b'-')
            || repository.is_empty()
            || repository.len() > 100
            || matches!(repository, "." | "..")
            || !repository
                .bytes()
                .all(|byte| lowercase_alphanumeric(byte) || b"-._".contains(&byte))
        {
            return Err(invalid_scope());
        }

        if self.tag.len() > MAX_TAG_BYTES
            || self.tag.contains([' ', '~', '^', ':', '?', '*', '[', '\\'])
            || self.tag.chars().any(char::is_control)
            || self.tag.contains("..")
            || self.tag.contains("@{")
            || self.tag.ends_with('.')
            || self
                .tag
                .split('/')
                .any(|part| part.is_empty() || part.starts_with('.') || part.ends_with(".lock"))
        {
            return Err(invalid_scope());
        }
        Ok(())
    }
}

impl fmt::Display for GithubReleaseScope {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}@{}", self.repository, self.tag)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GithubReleaseAsset {
    pub scope: GithubReleaseScope,
    pub release_id: u64,
    pub asset_id: u64,
    pub name: String,
    pub size: u64,
    pub sha256: Option<String>,
}

impl GithubReleaseAsset {
    pub(crate) fn validate(&self) -> io::Result<()> {
        self.scope.validate()?;
        if self.release_id == 0 || self.asset_id == 0 {
            return Err(invalid_data(
                "GitHub release and asset IDs must be positive",
            ));
        }
        if self.name.trim().is_empty()
            || self.name.len() > 255
            || matches!(self.name.as_str(), "." | "..")
            || self.name.contains(['/', '\\', ':'])
            || self.name.chars().any(char::is_control)
        {
            return Err(invalid_data("GitHub release asset name must be a basename"));
        }
        if self.sha256.as_deref().is_some_and(|digest| {
            digest.len() != 64
                || !digest
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        }) {
            return Err(invalid_digest());
        }
        Ok(())
    }

    pub(crate) fn asset_url(&self) -> io::Result<String> {
        self.validate()?;
        Ok(format!(
            "https://api.github.com/repos/{}/releases/assets/{}",
            self.scope.repository, self.asset_id
        ))
    }

    pub(crate) fn matches_listing(
        &self,
        listing: &GithubReleaseListing,
    ) -> Result<(), SourceReview> {
        if self.scope != listing.scope || self.release_id != listing.release_id {
            return Err(SourceReview::Changed);
        }
        if let Some(current) = listing
            .assets
            .iter()
            .find(|asset| self.asset_id == asset.asset_id)
        {
            return if self == current {
                Ok(())
            } else {
                Err(SourceReview::Changed)
            };
        }
        if listing.assets.iter().any(|asset| self.name == asset.name) {
            return Err(SourceReview::Changed);
        }
        Err(SourceReview::Unavailable)
    }
}

#[derive(Debug)]
pub(crate) struct GithubReleaseListing {
    pub scope: GithubReleaseScope,
    pub release_id: u64,
    pub assets: Vec<GithubReleaseAsset>,
}

pub(crate) struct GithubReleases {
    agent: ureq::Agent,
}

impl GithubReleases {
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

    pub(crate) fn list_release(
        &self,
        scope: &GithubReleaseScope,
    ) -> io::Result<GithubReleaseListing> {
        scope.validate()?;
        let mut response = self
            .agent
            .get(release_url(scope))
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .call()
            .map_err(|error| {
                crate::transfer::network_error(
                    crate::sources::TransferCapability::GithubReleaseAsset,
                    "release listing",
                    error,
                )
            })?;
        if response.status().as_u16() != 200 {
            return Err(github_status_error(
                &format!("listing for {scope}"),
                &mut response,
            ));
        }
        read_listing(scope, response.body_mut().as_reader()).map_err(|error| {
            io::Error::new(error.kind(), format!("GitHub listing for {scope}. {error}"))
        })
    }
}

fn release_url(scope: &GithubReleaseScope) -> String {
    format!(
        "https://api.github.com/repos/{}/releases/tags/{}",
        scope.repository,
        encode_path_segment(&scope.tag)
    )
}

fn read_listing(scope: &GithubReleaseScope, reader: impl Read) -> io::Result<GithubReleaseListing> {
    #[derive(Deserialize)]
    struct ReleaseResponse {
        id: u64,
        tag_name: String,
        draft: bool,
        #[serde(deserialize_with = "deserialize_assets")]
        assets: Vec<AssetResponse>,
    }

    let mut bytes = Vec::new();
    reader
        .take((MAX_LISTING_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_LISTING_BYTES {
        return Err(invalid_data("Release listing exceeds 4 MiB"));
    }
    let release: ReleaseResponse = serde_json::from_slice(&bytes)
        .map_err(|error| invalid_data(format!("Invalid release response. {error}")))?;
    if release.id == 0 || release.tag_name != scope.tag {
        return Err(invalid_data("Response has a different release identity"));
    }
    if release.draft {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Release is a draft. Choose a published public release.",
        ));
    }

    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    let mut assets = Vec::new();
    for asset in release
        .assets
        .into_iter()
        .filter(|asset| asset.state == "uploaded")
    {
        if !ids.insert(asset.id) || !names.insert(asset.name.clone()) {
            return Err(invalid_data("Duplicate uploaded asset ID or filename"));
        }
        let asset = GithubReleaseAsset {
            scope: scope.clone(),
            release_id: release.id,
            asset_id: asset.id,
            name: asset.name,
            size: asset.size,
            sha256: asset.digest.as_deref().map(canonical_sha256).transpose()?,
        };
        asset.validate()?;
        assets.push(asset);
    }
    Ok(GithubReleaseListing {
        scope: scope.clone(),
        release_id: release.id,
        assets,
    })
}

#[derive(Deserialize)]
struct AssetResponse {
    id: u64,
    name: String,
    state: String,
    size: u64,
    digest: Option<String>,
}

fn deserialize_assets<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<AssetResponse>, D::Error> {
    struct AssetsVisitor;

    impl<'de> Visitor<'de> for AssetsVisitor {
        type Value = Vec<AssetResponse>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(
                formatter,
                "at most {MAX_RELEASE_ASSETS} GitHub release assets"
            )
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Self::Value, A::Error> {
            let mut assets = Vec::new();
            while let Some(asset) = sequence.next_element()? {
                if assets.len() == MAX_RELEASE_ASSETS {
                    return Err(de::Error::invalid_length(MAX_RELEASE_ASSETS + 1, &self));
                }
                assets.push(asset);
            }
            Ok(assets)
        }
    }

    deserializer.deserialize_seq(AssetsVisitor)
}

fn canonical_sha256(digest: &str) -> io::Result<String> {
    let (algorithm, hash) = digest.split_once(':').ok_or_else(invalid_digest)?;
    if !algorithm.eq_ignore_ascii_case("sha256")
        || hash.len() != 64
        || !hash.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(invalid_digest());
    }
    Ok(hash.to_ascii_lowercase())
}

pub(crate) fn github_status_error(
    operation: &str,
    response: &mut Response<ureq::Body>,
) -> io::Error {
    let status = response.status().as_u16();
    let header_number = |name| {
        response
            .headers()
            .get(name)?
            .to_str()
            .ok()?
            .parse::<u64>()
            .ok()
    };
    let retry_after = header_number("retry-after");
    let remaining = header_number("x-ratelimit-remaining");
    let reset = header_number("x-ratelimit-reset");
    let rate_limited = status == 429
        || (status == 403
            && (retry_after.is_some() || remaining == Some(0) || has_rate_limit_message(response)));
    if rate_limited {
        let timing = match (retry_after, reset) {
            (Some(seconds), _) => format!(" Retry-After is {seconds} seconds."),
            (None, Some(timestamp)) if remaining == Some(0) => {
                format!(" Rate limit resets at Unix time {timestamp}.")
            }
            _ => String::new(),
        };
        return io::Error::new(
            io::ErrorKind::WouldBlock,
            format!("GitHub rate limit for {operation} (HTTP {status}).{timing}"),
        );
    }

    match status {
        401 | 403 | 451 => io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("GitHub denied access to {operation} (HTTP {status})."),
        ),
        404 | 410 => io::Error::new(
            io::ErrorKind::NotFound,
            format!("GitHub {operation} is missing or requires access (HTTP {status})."),
        ),
        408 | 500..=599 => {
            let timing = retry_after.map_or_else(String::new, |seconds| {
                format!(" Retry-After is {seconds} seconds.")
            });
            let kind = if response.headers().contains_key("retry-after") {
                io::ErrorKind::WouldBlock
            } else if status == 408 {
                io::ErrorKind::TimedOut
            } else {
                io::ErrorKind::ConnectionAborted
            };
            io::Error::new(
                kind,
                format!("GitHub temporarily unavailable for {operation} (HTTP {status}).{timing}"),
            )
        }
        300..=399 => invalid_data(format!(
            "Unexpected GitHub redirect for {operation} (HTTP {status})."
        )),
        _ => io::Error::other(format!("GitHub returned HTTP {status} for {operation}.")),
    }
}

fn has_rate_limit_message(response: &mut Response<ureq::Body>) -> bool {
    #[derive(Deserialize)]
    struct ErrorResponse {
        message: String,
    }

    let mut bytes = Vec::new();
    if response
        .body_mut()
        .as_reader()
        .take((MAX_ERROR_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() > MAX_ERROR_BYTES
    {
        return false;
    }
    serde_json::from_slice::<ErrorResponse>(&bytes)
        .is_ok_and(|error| error.message.to_ascii_lowercase().contains("rate limit"))
}

fn encode_path_segment(segment: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            encoded.push(char::from(HEX[usize::from(byte >> 4)]));
            encoded.push(char::from(HEX[usize::from(byte & 15)]));
        }
    }
    encoded
}

fn invalid_scope() -> io::Error {
    invalid_data("Choose a GitHub release in owner/repo@tag format")
}

fn invalid_digest() -> io::Error {
    invalid_data("GitHub release asset has an invalid SHA-256 digest")
}

fn invalid_data(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scopes_preserve_exact_tags_and_keep_url_segments_local() -> io::Result<()> {
        let scope = GithubReleaseScope::parse(" Owner/Repo@build/V1#é%2F ")?;
        assert_eq!(scope.to_string(), "owner/repo@build/V1#é%2F");
        assert_eq!(
            release_url(&scope),
            "https://api.github.com/repos/owner/repo/releases/tags/build%2FV1%23%C3%A9%252F"
        );
        let asset = GithubReleaseAsset {
            scope,
            release_id: 1,
            asset_id: 2,
            name: "ROM #1.gb".into(),
            size: 42,
            sha256: None,
        };
        assert_eq!(
            asset.asset_url()?,
            "https://api.github.com/repos/owner/repo/releases/assets/2"
        );
        for invalid in [
            "https://user:secret@github.com/owner/repo",
            "owner/repo/extra@v1",
            "owner/..@v1",
            "owner/repo@",
            "owner/repo@v1//final",
            "owner/repo@v1/../final",
            "owner/repo@v1\r\nfinal",
        ] {
            assert!(GithubReleaseScope::parse(invalid).is_err());
        }
        Ok(())
    }

    #[test]
    fn listing_filters_uploads_and_canonicalizes_optional_sha256() -> io::Result<()> {
        let scope = GithubReleaseScope::parse("owner/repo@v1")?;
        let digest = "ab".repeat(32);
        let listing = serde_json::json!({
            "id": 1,
            "tag_name": "v1",
            "draft": false,
            "tarball_url": "https://example.invalid/ignored",
            "assets": [
                {"id": 4, "name": "ready.gb", "size": 42, "state": "uploaded", "digest": format!("sha256:{}", digest.to_ascii_uppercase()), "browser_download_url": "https://example.invalid/ignored"},
                {"id": 5, "name": "another.gb", "size": 43, "state": "uploaded", "digest": null},
                {"id": 6, "name": "pending.gb", "size": 0, "state": "starter"}
            ]
        });
        let listing = read_listing(&scope, listing.to_string().as_bytes())?;
        assert_eq!(listing.scope, scope);
        assert_eq!(listing.release_id, 1);
        assert_eq!(listing.assets.len(), 2);
        assert_eq!(listing.assets[0].sha256.as_deref(), Some(digest.as_str()));
        assert_eq!(listing.assets[1].sha256, None);

        let mut saved = listing.assets[0].clone();
        assert_eq!(saved.matches_listing(&listing), Ok(()));
        saved.sha256 = None;
        assert_eq!(saved.matches_listing(&listing), Err(SourceReview::Changed));
        saved.size += 1;
        assert_eq!(saved.matches_listing(&listing), Err(SourceReview::Changed));
        saved.size -= 1;
        saved.asset_id += 100;
        assert_eq!(saved.matches_listing(&listing), Err(SourceReview::Changed));
        saved.name = "missing.gb".into();
        assert_eq!(
            saved.matches_listing(&listing),
            Err(SourceReview::Unavailable)
        );
        Ok(())
    }

    #[test]
    fn rejects_malformed_incomplete_and_oversized_listings() -> io::Result<()> {
        let scope = GithubReleaseScope::parse("owner/repo@v1")?;
        let asset =
            serde_json::json!({"id": 4, "name": "ready.gb", "size": 42, "state": "uploaded"});
        let mut release = serde_json::json!({"id": 1, "tag_name": "v1", "draft": false, "assets": [asset.clone()]});
        let parse = |json: &serde_json::Value| read_listing(&scope, json.to_string().as_bytes());
        parse(&release)?;

        release["tag_name"] = "V1".into();
        assert_eq!(
            parse(&release).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        release["tag_name"] = "v1".into();
        release["draft"] = true.into();
        assert_eq!(
            parse(&release).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        release["draft"] = false.into();
        release["assets"][0]["name"] = "a/ready.gb".into();
        assert!(parse(&release).is_err());
        release["assets"][0] = asset.clone();
        release["assets"][0]["digest"] = "sha256:bogus".into();
        assert!(parse(&release).is_err());
        release["assets"] = vec![asset.clone(), asset.clone()].into();
        assert!(
            parse(&release)
                .unwrap_err()
                .to_string()
                .contains("Duplicate")
        );
        release["assets"] = vec![asset; MAX_RELEASE_ASSETS + 1].into();
        assert!(
            parse(&release)
                .unwrap_err()
                .to_string()
                .contains("at most 1000")
        );
        assert!(read_listing(&scope, &b"{\"id\":1,"[..]).is_err());
        assert!(
            read_listing(&scope, io::repeat(b' '))
                .unwrap_err()
                .to_string()
                .contains("4 MiB")
        );
        Ok(())
    }

    #[test]
    fn distinguishes_missing_access_rate_limits_and_transient_responses()
    -> Result<(), ureq::http::Error> {
        let cases = [
            (404, None, "", io::ErrorKind::NotFound, "requires access"),
            (
                403,
                None,
                "",
                io::ErrorKind::PermissionDenied,
                "denied access",
            ),
            (
                429,
                Some(("retry-after", "12")),
                "",
                io::ErrorKind::WouldBlock,
                "Retry-After is 12 seconds",
            ),
            (
                403,
                Some(("x-ratelimit-remaining", "0")),
                "",
                io::ErrorKind::WouldBlock,
                "rate limit",
            ),
            (
                403,
                None,
                r#"{"message":"You have exceeded a secondary rate limit"}"#,
                io::ErrorKind::WouldBlock,
                "rate limit",
            ),
            (
                503,
                Some(("retry-after", "42")),
                "",
                io::ErrorKind::WouldBlock,
                "Retry-After is 42 seconds",
            ),
            (
                503,
                None,
                "",
                io::ErrorKind::ConnectionAborted,
                "temporarily unavailable",
            ),
            (
                302,
                None,
                "",
                io::ErrorKind::InvalidData,
                "Unexpected GitHub redirect",
            ),
        ];
        for (status, header, body, kind, detail) in cases {
            let mut response = Response::builder().status(status);
            if let Some((name, value)) = header {
                response = response.header(name, value);
            }
            let mut response = response.body(ureq::Body::builder().data(body))?;
            let error = github_status_error("listing", &mut response);
            assert_eq!(error.kind(), kind);
            assert!(error.to_string().contains(detail), "{error}");
        }
        Ok(())
    }
}
