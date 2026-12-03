//! Locally configured HTTPS catalogs and the portable identities they resolve.

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use url::{Host, Url};

use crate::download::{MAX_FILE_BYTES, portable_relative_path};

const SCHEMA_VERSION: u32 = 1;
const MAX_MANIFEST_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ASSETS: usize = 1000;
const MAX_HOSTS: usize = 16;
const MAX_ID_BYTES: usize = 100;
const MAX_URL_BYTES: usize = 4096;
const MAX_QUERY_BYTES: usize = 2048;

/// A local manifest file and the exact HTTPS hosts approved for its transfers.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HttpsManifestScope {
    pub id: String,
    pub path: PathBuf,
    pub hosts: Vec<String>,
}

impl HttpsManifestScope {
    pub(crate) fn validate(&self) -> io::Result<()> {
        validate_id(&self.id, "manifest")?;
        if !self.path.is_absolute() {
            return Err(invalid_data("Choose an absolute local HTTPS manifest path"));
        }
        if self.hosts.is_empty() || self.hosts.len() > MAX_HOSTS {
            return Err(invalid_data(format!(
                "An HTTPS manifest requires 1 to {MAX_HOSTS} approved hosts"
            )));
        }
        let mut seen = HashSet::new();
        for host in &self.hosts {
            if !valid_host(host) {
                return Err(invalid_data(
                    "Approved manifest hosts must be lowercase ASCII DNS names",
                ));
            }
            if !seen.insert(host) {
                return Err(invalid_data("Duplicate approved HTTPS manifest host"));
            }
        }
        Ok(())
    }

    pub(crate) fn load(&self) -> io::Result<HttpsManifestListing> {
        self.validate()?;
        let file = open_manifest(&self.path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(invalid_data("Choose a regular HTTPS manifest file"));
        }
        if metadata.len() > MAX_MANIFEST_BYTES {
            return Err(manifest_too_large());
        }
        let mut json = Vec::new();
        file.take(MAX_MANIFEST_BYTES + 1).read_to_end(&mut json)?;
        if json.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(manifest_too_large());
        }
        let document: ManifestDocument = serde_json::from_slice(&json).map_err(|error| {
            // The parser's source text may contain a temporary download URL.
            invalid_data(format!(
                "Invalid HTTPS manifest JSON at line {}, column {}",
                error.line(),
                error.column()
            ))
        })?;
        if document.schema_version != SCHEMA_VERSION {
            return Err(invalid_data("Unsupported HTTPS manifest schema version"));
        }
        if document.id != self.id {
            return Err(invalid_data(
                "HTTPS manifest ID differs from the local setting",
            ));
        }
        if document.files.len() > MAX_ASSETS {
            return Err(invalid_data(format!(
                "An HTTPS manifest may contain up to {MAX_ASSETS} files"
            )));
        }

        let mut seen = HashSet::new();
        let mut files = Vec::with_capacity(document.files.len());
        for (index, row) in document.files.into_iter().enumerate() {
            let entry = row
                .into_entry(&document.id, &self.hosts)
                .map_err(|error| invalid_data(format!("Manifest file {}: {error}", index + 1)))?;
            if !seen.insert(entry.asset.asset_id.clone()) {
                return Err(invalid_data(format!(
                    "Manifest file {} has a duplicate asset ID",
                    index + 1
                )));
            }
            files.push(entry);
        }
        Ok(HttpsManifestListing {
            id: document.id,
            files,
        })
    }

    pub(crate) fn resolve(&self, asset: &HttpsManifestAsset) -> io::Result<Url> {
        asset.validate()?;
        if asset.manifest_id != self.id {
            return Err(invalid_data(
                "The HTTPS manifest scope differs from the approved source",
            ));
        }
        let listing = self.load()?;
        let entry = listing
            .files
            .into_iter()
            .find(|entry| entry.asset.asset_id == asset.asset_id)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "Approved asset is missing from the HTTPS manifest",
                )
            })?;
        if &entry.asset != asset {
            return Err(invalid_data(
                "The HTTPS manifest asset changed since review",
            ));
        }
        Ok(entry.url)
    }
}

/// The approved identity carried by a plan. The local URL can rotate independently.
#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HttpsManifestAsset {
    pub manifest_id: String,
    pub asset_id: String,
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

impl HttpsManifestAsset {
    pub(crate) fn validate(&self) -> io::Result<()> {
        validate_id(&self.manifest_id, "manifest")?;
        validate_id(&self.asset_id, "asset")?;
        if self.name.contains('/') || portable_relative_path(&self.name).is_none() {
            return Err(invalid_data(
                "HTTPS manifest asset name must be a portable basename",
            ));
        }
        if self.size > MAX_FILE_BYTES {
            return Err(invalid_data(
                "HTTPS manifest asset exceeds the download size limit",
            ));
        }
        if self.sha256.len() != 64
            || !self
                .sha256
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(invalid_data(
                "HTTPS manifest asset requires a 64-digit lowercase SHA-256 digest",
            ));
        }
        Ok(())
    }
}

pub(crate) struct HttpsManifestListing {
    pub id: String,
    pub files: Vec<HttpsManifestEntry>,
}

pub(crate) struct HttpsManifestEntry {
    pub asset: HttpsManifestAsset,
    pub url: Url,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestDocument {
    schema_version: u32,
    id: String,
    files: Vec<ManifestRow>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestRow {
    id: String,
    name: String,
    size: u64,
    sha256: String,
    url: String,
}

impl ManifestRow {
    fn into_entry(self, manifest_id: &str, hosts: &[String]) -> io::Result<HttpsManifestEntry> {
        let asset = HttpsManifestAsset {
            manifest_id: manifest_id.to_owned(),
            asset_id: self.id,
            name: self.name,
            size: self.size,
            sha256: self.sha256,
        };
        asset.validate()?;
        let url = parse_manifest_url(&self.url)?;
        approved_url(&url, hosts)?;
        Ok(HttpsManifestEntry { asset, url })
    }
}

fn validate_id(id: &str, kind: &str) -> io::Result<()> {
    if id.len() > MAX_ID_BYTES
        || !id.starts_with(|character: char| character.is_ascii_alphanumeric())
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
    {
        return Err(invalid_data(format!(
            "HTTPS {kind} ID must start with an ASCII letter or digit and use at most {MAX_ID_BYTES} letters, digits, periods, underscores, or hyphens"
        )));
    }
    Ok(())
}

fn open_manifest(path: &Path) -> io::Result<File> {
    if !path.metadata()?.is_file() {
        return Err(invalid_data("Choose a regular HTTPS manifest file"));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;

        // A local path replaced with a FIFO between metadata and open cannot block the reader.
        options.custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32);
    }
    options.open(path)
}

fn manifest_too_large() -> io::Error {
    invalid_data(format!(
        "HTTPS manifest files may be up to {} MiB",
        MAX_MANIFEST_BYTES / (1024 * 1024)
    ))
}

fn valid_host(host: &str) -> bool {
    let Some((_, suffix)) = host.rsplit_once('.') else {
        return false;
    };
    host.len() <= 253
        && !matches!(suffix, "localhost" | "local")
        && suffix.bytes().any(|byte| byte.is_ascii_lowercase())
        && host.split('.').all(|label| {
            label.len() <= 63
                && !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        })
}

fn parse_manifest_url(raw: &str) -> io::Result<Url> {
    if raw.len() > MAX_URL_BYTES
        || raw.contains('\\')
        || raw
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err(invalid_url());
    }
    let authority = raw
        .strip_prefix("https://")
        .and_then(|value| value.split(['/', '?', '#']).next())
        .filter(|value| !value.is_empty() && value.is_ascii() && !value.contains('@'));
    if authority.is_none() {
        return Err(invalid_url());
    }
    Url::parse(raw).map_err(|_| invalid_url())
}

/// Gates both the initial asset URL and each redirect before contacting a host.
pub(crate) fn approved_url(url: &Url, hosts: &[String]) -> io::Result<()> {
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.as_str().len() > MAX_URL_BYTES
        || url
            .query()
            .is_some_and(|query| query.len() > MAX_QUERY_BYTES)
    {
        return Err(invalid_url());
    }
    if let Some(Host::Domain(domain)) = url.host()
        && valid_host(domain)
        && hosts.iter().any(|host| host == domain)
    {
        return Ok(());
    }
    Err(invalid_data(
        "HTTPS manifest URL host is outside the local allowlist",
    ))
}

fn invalid_url() -> io::Error {
    invalid_data(
        "Expected a bounded HTTPS manifest URL using the default port, without user information or a fragment",
    )
}

fn invalid_data(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::{Value, json};

    use super::*;

    const SHA256: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    fn scope(folder: &Path) -> HttpsManifestScope {
        HttpsManifestScope {
            id: "public-homebrew".into(),
            path: folder.join("manifest.json"),
            hosts: vec!["catalog.example".into(), "assets.example".into()],
        }
    }

    fn row(url: &str) -> Value {
        json!({"id": "example", "name": "Example.gb", "size": 3, "sha256": SHA256, "url": url})
    }

    fn write_manifest(scope: &HttpsManifestScope, files: Vec<Value>) -> io::Result<()> {
        let document = json!({"schema_version": 1, "id": scope.id, "files": files});
        fs::write(&scope.path, serde_json::to_vec(&document)?)
    }

    #[test]
    fn resolves_rotated_urls_only_for_the_exact_approved_asset() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let scope = scope(folder.path());
        let original = "https://catalog.example/asset?signature=old";
        let replacement = "https://assets.example/download?signature=new";
        write_manifest(&scope, vec![row(original)])?;
        let listing = scope.load()?;
        assert_eq!(listing.id, scope.id);
        assert_eq!(listing.files.len(), 1);
        let approved = &listing.files[0].asset;
        assert_eq!(scope.resolve(approved)?.as_str(), original);
        assert_eq!(
            serde_json::to_value(approved)?,
            json!({"manifest_id": scope.id, "asset_id": "example", "name": "Example.gb", "size": 3, "sha256": SHA256})
        );

        write_manifest(&scope, vec![row(replacement)])?;
        assert_eq!(scope.resolve(approved)?.as_str(), replacement);
        for (field, value) in [
            ("name", json!("Other.gb")),
            ("size", json!(4)),
            ("sha256", json!("0".repeat(64))),
        ] {
            let mut changed = row(replacement);
            changed[field] = value;
            write_manifest(&scope, vec![changed])?;
            let error = scope.resolve(approved).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert!(error.to_string().contains("changed since review"));
        }
        write_manifest(&scope, Vec::new())?;
        assert_eq!(
            scope.resolve(approved).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        Ok(())
    }

    #[test]
    fn blocks_the_complete_manifest_when_any_row_is_invalid() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let scope = scope(folder.path());
        let url = "https://catalog.example/asset";
        let first = row(url);
        for (field, value) in [
            (
                "url",
                json!("https://hostile.example/asset?signature=private"),
            ),
            ("id", json!("../other")),
            ("name", json!("folder/Example.gb")),
            ("name", json!("CON.gb")),
            ("size", json!(MAX_FILE_BYTES + 1)),
            ("sha256", json!("b".repeat(63))),
        ] {
            let mut invalid = row(url);
            invalid["id"] = json!("other");
            invalid[field] = value;
            write_manifest(&scope, vec![first.clone(), invalid])?;
            let error = scope.load().err().expect("invalid row is rejected");
            assert!(error.to_string().contains("Manifest file 2"));
            assert!(!error.to_string().contains("signature=private"));
        }
        write_manifest(&scope, vec![first.clone(), first])?;
        let error = scope.load().err().expect("duplicate ID is rejected");
        assert!(error.to_string().contains("duplicate asset ID"));
        Ok(())
    }

    #[test]
    fn rejects_malformed_oversized_or_wrong_scope_documents() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let scope = scope(folder.path());
        for document in [
            r#"{"schema_version":2,"id":"public-homebrew","files":[]}"#,
            r#"{"schema_version":1,"id":"another-manifest","files":[]}"#,
            r#"{"schema_version":1,"id":"public-homebrew","files":[]"#,
            r#"{"schema_version":1,"id":"public-homebrew","files":[]}[]"#,
            r#"{"schema_version":1,"id":"public-homebrew","private-token-placeholder":true,"files":[]}"#,
        ] {
            fs::write(&scope.path, document)?;
            let error = scope.load().err().expect("invalid document is rejected");
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert!(!error.to_string().contains("private-token-placeholder"));
        }
        write_manifest(
            &scope,
            vec![row("https://catalog.example/asset"); MAX_ASSETS + 1],
        )?;
        let error = scope.load().err().expect("row limit applies");
        assert!(error.to_string().contains("up to 1000 files"));
        File::create(&scope.path)?.set_len(MAX_MANIFEST_BYTES + 1)?;
        let error = scope.load().err().expect("file size limit applies");
        assert!(error.to_string().contains("up to 4 MiB"));
        Ok(())
    }

    #[test]
    fn only_allows_approved_https_hosts_on_manifest_and_redirect_urls() -> io::Result<()> {
        let hosts = vec!["assets.example".into()];
        let allowed = parse_manifest_url("https://assets.example:443/asset?signature=local")?;
        approved_url(&allowed, &hosts)?;
        for raw in [
            "http://assets.example/file",
            "https:///assets.example/file",
            "https://@assets.example/file",
            "https://assets.example\\path",
            "https://assets.example/file\n",
        ] {
            assert!(parse_manifest_url(raw).is_err(), "accepted {raw:?}");
        }
        for raw in [
            "http://assets.example/file",
            "https://assets.example:8443/file",
            "https://assets.example/file#fragment",
            "https://person:private@assets.example/file",
            "https://assets.example.evil.test/file",
            "https://other.assets.example/file",
            "https://127.0.0.1/file",
        ] {
            let url = Url::parse(raw).map_err(io::Error::other)?;
            assert!(approved_url(&url, &hosts).is_err(), "accepted {raw:?}");
        }
        let long_query = format!(
            "https://assets.example/file?{}",
            "x".repeat(MAX_QUERY_BYTES + 1)
        );
        let url = parse_manifest_url(&long_query)?;
        assert!(approved_url(&url, &hosts).is_err());
        let long_path = format!("https://assets.example/{}", "x".repeat(MAX_URL_BYTES));
        assert!(parse_manifest_url(&long_path).is_err());
        Ok(())
    }

    #[test]
    fn scope_requires_an_absolute_file_and_unique_literal_dns_hosts() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let configured = scope(folder.path());
        configured.validate()?;
        for host in [
            "*.example.com",
            "EXAMPLE.com",
            "127.0.0.1",
            "assets.example.",
            "assets.local",
            "localhost",
        ] {
            let mut invalid = configured.clone();
            invalid.hosts = vec![host.into()];
            assert!(invalid.validate().is_err(), "accepted {host:?}");
        }
        let mut invalid = configured.clone();
        invalid.hosts.push(configured.hosts[0].clone());
        assert!(invalid.validate().is_err());
        let mut invalid = configured.clone();
        invalid.path = "manifest.json".into();
        assert!(invalid.validate().is_err());
        let mut invalid = configured;
        invalid.path = folder.path().to_owned();
        assert_eq!(
            invalid.load().err().expect("directory is rejected").kind(),
            io::ErrorKind::InvalidData
        );
        Ok(())
    }
}
