//! Retrieve an exact Internet Archive file before verifying its DAT contents.

use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use md5::Md5;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;
use ureq::http::{HeaderMap, Response, Uri};

use crate::plan::{
    ProviderLocator, validate_internet_archive_file_path, validate_internet_archive_item_id,
};

const MAX_REDIRECTS: usize = 5;
const MAX_ETAG_BYTES: usize = 1024;
const MAX_RESUME_BYTES: u64 = 4 * 1024;
const BUFFER_BYTES: usize = 32 * 1024;

pub(crate) fn fetch(
    source: &ProviderLocator,
    cache: &Path,
    stopped: &AtomicBool,
    progress: &mut impl FnMut(u64, u64) -> io::Result<()>,
) -> io::Result<PathBuf> {
    let identity = TransferIdentity::from_source(source)?;
    require_cache_directory(cache)?;
    check_stopped(stopped)?;
    let paths = CachePaths::new(cache, &identity.key);
    if let Some(length) = existing_file_length(&paths.complete)? {
        if length != identity.size {
            return Err(invalid_data("Cached transfer size disagrees with the plan"));
        }
        verify_file(&mut File::open(&paths.complete)?, &identity, stopped)?;
        progress(identity.size, identity.size)?;
        return Ok(paths.complete);
    }

    let prior_length = existing_file_length(&paths.partial)?;
    let resume = read_resume(&paths.state, &identity.key)?;
    if prior_length.is_some_and(|length| length > identity.size) {
        return Err(invalid_data(
            "Partial transfer is larger than the listed file",
        ));
    }
    if prior_length.is_some() && resume.is_none() {
        return Err(invalid_data("Partial transfer is missing its resume state"));
    }
    let offset = prior_length.unwrap_or(0);
    progress(offset, identity.size)?;
    check_stopped(stopped)?;

    let mut pending_download = if prior_length == Some(identity.size) {
        None
    } else {
        let etag = resume.as_ref().map(|state| state.etag.as_str());
        let download = request_file(&identity.uri, offset, etag, stopped)?;
        let response_etag = validate_response(
            download.status().as_u16(),
            download.headers(),
            identity.size,
            offset,
            etag,
        )?;
        Some((download, response_etag))
    };

    // A fresh file keeps the previous checkpoint intact during a failed continuation.
    require_cache_directory(cache)?;
    let mut payload = Payload::new(NamedTempFile::new_in(cache)?);
    if prior_length.is_some() {
        payload.read_from(File::open(&paths.partial)?, offset, stopped, |_| Ok(()))?;
    }
    let result = (|| {
        if let Some((response, _)) = &mut pending_download {
            let reader = response.body_mut().as_reader();
            payload.read_from(reader, identity.size, stopped, |done| {
                progress(done, identity.size)
            })?;
        }
        payload.output.as_file().sync_all()?;
        verify_file(payload.output.as_file_mut(), &identity, stopped)?;
        check_stopped(stopped)
    })();
    if let Err(error) = result {
        if error.kind() != io::ErrorKind::InvalidData
            && payload.bytes > offset
            && let Some((_, Some(etag))) = pending_download
        {
            require_cache_directory(cache)?;
            let state = ResumeState {
                key: identity.key,
                etag,
            };
            save_checkpoint(
                payload,
                &paths,
                &state,
                resume.is_some(),
                prior_length.is_some(),
            )?;
        }
        return Err(error);
    }

    require_cache_directory(cache)?;
    payload
        .output
        .persist_noclobber(&paths.complete)
        .map_err(|error| error.error)?;

    // The verified file is authoritative even if a separate checkpoint cleanup fails.
    if prior_length.is_some() {
        let _ = fs::remove_file(&paths.partial);
    }
    if resume.is_some() {
        let _ = fs::remove_file(&paths.state);
    }
    Ok(paths.complete)
}

struct TransferIdentity {
    key: String,
    uri: Uri,
    size: u64,
    md5: String,
}

impl TransferIdentity {
    fn from_source(source: &ProviderLocator) -> io::Result<Self> {
        let ProviderLocator::InternetArchive {
            item_id,
            file_path,
            file_size,
            file_md5,
        } = source;
        let size =
            file_size.ok_or_else(|| invalid_data("The selected file needs a listed size"))?;
        let md5 = file_md5
            .as_deref()
            .ok_or_else(|| invalid_data("The selected file needs a listed MD5"))?;
        if md5.len() != 32 || !md5.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(invalid_data("The selected file has an invalid listed MD5"));
        }
        validate_internet_archive_item_id(item_id)?;
        validate_internet_archive_file_path(file_path)?;
        let md5 = md5.to_ascii_lowercase();
        let locator = serde_json::to_vec(&("internet_archive_v1", item_id, file_path, size, &md5))
            .map_err(io::Error::other)?;
        let key = hex::encode(Sha256::digest(locator));
        let uri = checked_uri(&format!(
            "https://archive.org/download/{item_id}/{}",
            encode_file_path(file_path)
        ))?;
        Ok(Self {
            key,
            uri,
            size,
            md5,
        })
    }
}

struct CachePaths {
    complete: PathBuf,
    partial: PathBuf,
    state: PathBuf,
}

impl CachePaths {
    fn new(cache: &Path, key: &str) -> Self {
        Self {
            complete: cache.join(format!("{key}.download")),
            partial: cache.join(format!("{key}.part")),
            state: cache.join(format!("{key}.resume.json")),
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ResumeState {
    key: String,
    etag: String,
}

fn read_resume(path: &Path, key: &str) -> io::Result<Option<ResumeState>> {
    let Some(length) = existing_file_length(path)? else {
        return Ok(None);
    };
    if length > MAX_RESUME_BYTES {
        return Err(invalid_data("Transfer resume state exceeds its size limit"));
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_RESUME_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_RESUME_BYTES {
        return Err(invalid_data("Transfer resume state exceeds its size limit"));
    }
    let state: ResumeState = serde_json::from_slice(&bytes)
        .map_err(|error| invalid_data(format!("Could not read transfer resume state. {error}")))?;
    if state.key != key || !is_strong_etag(&state.etag) {
        return Err(invalid_data(
            "Transfer resume state disagrees with the plan",
        ));
    }
    Ok(Some(state))
}

fn save_checkpoint(
    payload: Payload<NamedTempFile>,
    paths: &CachePaths,
    state: &ResumeState,
    state_exists: bool,
    partial_exists: bool,
) -> io::Result<()> {
    let file = payload.output;
    // A failed write may have left part of a chunk beyond the acknowledged count.
    file.as_file().set_len(payload.bytes)?;
    file.as_file().sync_all()?;
    if !state_exists {
        let directory = paths
            .state
            .parent()
            .ok_or_else(|| invalid_data("Missing transfer cache directory"))?;
        let mut marker = NamedTempFile::new_in(directory)?;
        serde_json::to_writer(&mut marker, state).map_err(io::Error::other)?;
        marker.as_file().sync_all()?;
        marker
            .persist_noclobber(&paths.state)
            .map_err(|error| error.error)?;
    }
    if partial_exists {
        // The exclusive run lock protects this known checkpoint, and rename never writes through links.
        file.persist(&paths.partial).map_err(|error| error.error)?;
    } else {
        file.persist_noclobber(&paths.partial)
            .map_err(|error| error.error)?;
    }
    Ok(())
}

struct Payload<W> {
    output: W,
    bytes: u64,
}

impl<W: Write> Payload<W> {
    fn new(output: W) -> Self {
        Self { output, bytes: 0 }
    }

    fn read_from(
        &mut self,
        mut input: impl Read,
        end: u64,
        stopped: &AtomicBool,
        mut progress: impl FnMut(u64) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut buffer = [0; BUFFER_BYTES];
        while self.bytes < end {
            check_stopped(stopped)?;
            let limit = (end - self.bytes).min(BUFFER_BYTES as u64) as usize;
            let read = input.read(&mut buffer[..limit])?;
            if read == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "Transfer ended before the listed size",
                ));
            }
            self.output.write_all(&buffer[..read])?;
            self.bytes += read as u64;
            progress(self.bytes)?;
        }
        check_stopped(stopped)?;
        if input.read(&mut buffer[..1])? != 0 {
            return Err(invalid_data("Transfer exceeded the listed size"));
        }
        Ok(())
    }
}

struct Checksum(Md5);

impl Write for Checksum {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn verify_file(
    file: &mut File,
    identity: &TransferIdentity,
    stopped: &AtomicBool,
) -> io::Result<()> {
    file.rewind()?;
    let mut verification = Payload::new(Checksum(Md5::new()));
    verification.read_from(file, identity.size, stopped, |_| Ok(()))?;
    if hex::encode(verification.output.0.finalize()) != identity.md5 {
        return Err(invalid_data(
            "Transfer MD5 disagrees with the Internet Archive listing",
        ));
    }
    Ok(())
}

fn request_file(
    uri: &Uri,
    offset: u64,
    etag: Option<&str>,
    stopped: &AtomicBool,
) -> io::Result<Response<ureq::Body>> {
    let config = ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(8)))
        .timeout_recv_response(Some(Duration::from_secs(20)))
        .timeout_per_read(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(60 * 60)))
        .user_agent(concat!("retro-fetcher/", env!("CARGO_PKG_VERSION")))
        .build();
    let agent = ureq::Agent::new_with_config(config);
    let mut uri = uri.clone();
    for redirects in 0..=MAX_REDIRECTS {
        check_stopped(stopped)?;
        let mut request = agent.get(uri.clone()).header("Accept-Encoding", "identity");
        if offset != 0 {
            let etag = etag.ok_or_else(|| invalid_data("Partial transfer has no strong ETag"))?;
            request = request
                .header("Range", format!("bytes={offset}-"))
                .header("If-Range", etag);
        }
        let response = request.call().map_err(|error| {
            io::Error::other(format!("Internet Archive transfer request failed. {error}"))
        })?;
        if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            return Ok(response);
        }
        if redirects == MAX_REDIRECTS {
            break;
        }
        let location = one_header(response.headers(), "location")?
            .ok_or_else(|| invalid_data("Internet Archive redirect has no location"))?;
        uri = redirect_uri(&uri, location)?;
    }
    Err(invalid_data(
        "Internet Archive transfer exceeded the redirect limit",
    ))
}

fn validate_response(
    status: u16,
    headers: &HeaderMap,
    size: u64,
    offset: u64,
    prior_etag: Option<&str>,
) -> io::Result<Option<String>> {
    let remaining = size
        .checked_sub(offset)
        .ok_or_else(|| invalid_data("Resume offset exceeds the listed size"))?;
    if offset != 0 && remaining == 0 {
        return Err(invalid_data("Resume offset leaves no bytes to retrieve"));
    }
    if offset == 0 && status != 200 {
        return Err(io::Error::other(format!(
            "Internet Archive returned HTTP {status} for the selected file"
        )));
    }
    if offset != 0 && status != 206 {
        return Err(invalid_data(format!(
            "Internet Archive returned HTTP {status} for a resume. The partial file was preserved"
        )));
    }
    if one_header(headers, "content-encoding")?
        .is_some_and(|coding| !coding.eq_ignore_ascii_case("identity"))
    {
        return Err(invalid_data(
            "Internet Archive returned an unsupported transfer content encoding",
        ));
    }
    let range = one_header(headers, "content-range")?;
    if offset != 0 {
        let expected = format!("bytes {offset}-{}/{size}", size - 1);
        if range != Some(expected.as_str()) {
            return Err(invalid_data(
                "Internet Archive content range disagrees with the requested continuation",
            ));
        }
    } else if range.is_some() {
        return Err(invalid_data(
            "Internet Archive returned a content range for a full transfer",
        ));
    }
    if let Some(length) = one_header(headers, "content-length")?
        && length.parse::<u64>().ok() != Some(remaining)
    {
        return Err(invalid_data(
            "Internet Archive response length disagrees with the listing",
        ));
    }
    let etag = one_header(headers, "etag")?.filter(|etag| is_strong_etag(etag));
    if prior_etag.is_some() && etag != prior_etag {
        return Err(invalid_data(
            "Internet Archive ETag changed. The partial file was preserved",
        ));
    }
    Ok(etag.map(str::to_owned))
}

fn one_header<'a>(headers: &'a HeaderMap, name: &str) -> io::Result<Option<&'a str>> {
    let mut values = headers.get_all(name).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(invalid_data(format!(
            "Internet Archive sent repeated {name} headers"
        )));
    }
    value
        .to_str()
        .map(Some)
        .map_err(|_| invalid_data(format!("Internet Archive sent a malformed {name} header")))
}

fn is_strong_etag(etag: &str) -> bool {
    etag.len() <= MAX_ETAG_BYTES
        && etag
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
            .is_some_and(|value| {
                value
                    .bytes()
                    .all(|byte| (b'!'..=b'~').contains(&byte) && byte != b'"')
            })
}

fn checked_uri(value: &str) -> io::Result<Uri> {
    let uri: Uri = value
        .parse()
        .map_err(|_| invalid_data("Invalid Internet Archive transfer URL"))?;
    let Some(authority) = uri.authority() else {
        return Err(invalid_data(
            "Internet Archive transfer URL requires a host",
        ));
    };
    let host = authority.host().to_ascii_lowercase();
    let standard_authority = authority.as_str().eq_ignore_ascii_case(&host)
        || authority
            .as_str()
            .eq_ignore_ascii_case(&format!("{host}:443"));
    if uri.scheme_str() != Some("https")
        || !standard_authority
        || (host != "archive.org" && !host.ends_with(".archive.org"))
    {
        return Err(invalid_data(
            "Internet Archive transfer URL must use HTTPS at archive.org or its CDN",
        ));
    }
    Ok(uri)
}

fn redirect_uri(current: &Uri, location: &str) -> io::Result<Uri> {
    if location.starts_with("//") {
        return checked_uri(&format!("https:{location}"));
    }
    if location.starts_with('/') {
        let authority = current
            .authority()
            .ok_or_else(|| invalid_data("Internet Archive transfer URL requires a host"))?;
        return checked_uri(&format!("https://{authority}{location}"));
    }
    checked_uri(location)
}

fn encode_file_path(path: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = String::with_capacity(path.len());
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            encoded.push(char::from(HEX[usize::from(byte >> 4)]));
            encoded.push(char::from(HEX[usize::from(byte & 15)]));
        }
    }
    encoded
}

fn existing_file_length(path: &Path) -> io::Result<Option<u64>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !is_redirected(&metadata) => Ok(Some(metadata.len())),
        Ok(_) => Err(invalid_data(format!(
            "Transfer cache entry {path:?} must be a regular file"
        ))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn require_cache_directory(path: &Path) -> io::Result<()> {
    let directory = fs::symlink_metadata(path)?;
    if !directory.is_dir() || is_redirected(&directory) {
        return Err(invalid_data("Choose a regular transfer cache directory"));
    }
    Ok(())
}

#[cfg(windows)]
fn is_redirected(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_redirected(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

fn check_stopped(stopped: &AtomicBool) -> io::Result<()> {
    if stopped.load(Ordering::Relaxed) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Transfer stopped",
        ));
    }
    Ok(())
}

fn invalid_data(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires the public Internet Archive 240p Test Suite fixture"]
    fn stops_and_resumes_the_public_homebrew_package() -> io::Result<()> {
        let source = ProviderLocator::InternetArchive {
            item_id: "240p-test-suite-ps-1".into(),
            file_path: "240pTestSuitePS1-EMU.zip".into(),
            file_size: Some(210_975),
            file_md5: Some("12fcfbb9329fc1f1ba4d709bf304762a".into()),
        };
        let cache = tempfile::tempdir()?;
        let stopped = AtomicBool::new(false);
        let mut checkpoint = 0;
        let error = fetch(&source, cache.path(), &stopped, &mut |written, total| {
            if (1..total).contains(&written) {
                checkpoint = written;
                stopped.store(true, Ordering::Relaxed);
            }
            Ok(())
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert!(checkpoint > 0 && checkpoint < 210_975);

        stopped.store(false, Ordering::Relaxed);
        let mut resumed_at = None;
        let completed = fetch(&source, cache.path(), &stopped, &mut |written, _total| {
            resumed_at.get_or_insert(written);
            Ok(())
        })?;
        assert_eq!(resumed_at, Some(checkpoint));
        assert_eq!(
            hex::encode(Sha256::digest(fs::read(completed)?)),
            "63f64dcd61bd35d277f9164d17563afc2de8e1adcd316a8e0a45ea753bfbf542"
        );
        Ok(())
    }

    #[test]
    fn encodes_file_names_and_limits_redirects_to_internet_archive() -> io::Result<()> {
        let path = encode_file_path("folder/a #?%é.zip");
        assert_eq!(path, "folder/a%20%23%3F%25%C3%A9.zip");
        let origin = checked_uri("https://archive.org/download/item/file")?;
        assert!(redirect_uri(&origin, "https://dn710206.ca.archive.org/item/file").is_ok());
        assert!(redirect_uri(&origin, "/new/file").is_ok());
        for target in [
            "http://archive.org/file",
            "https://archive.org.invalid/file",
            "//other.invalid/file",
            "https://account@archive.org/file",
            "https://archive.org:8443/file",
        ] {
            assert!(redirect_uri(&origin, target).is_err(), "{target}");
        }
        Ok(())
    }

    #[test]
    fn a_continuation_must_match_the_prior_etag_and_exact_range() {
        let mut headers = HeaderMap::new();
        headers.insert("content-range", "bytes 4-9/10".parse().unwrap());
        headers.insert("content-length", "6".parse().unwrap());
        headers.insert("etag", "\"revision\"".parse().unwrap());
        assert_eq!(
            validate_response(206, &headers, 10, 4, Some("\"revision\""))
                .unwrap()
                .as_deref(),
            Some("\"revision\"")
        );
        assert!(validate_response(200, &headers, 10, 4, Some("\"revision\"")).is_err());
        assert!(validate_response(206, &headers, 10, 3, Some("\"revision\"")).is_err());
        assert!(validate_response(206, &headers, 10, 4, Some("\"older\"")).is_err());
        headers.insert("etag", "W/\"revision\"".parse().unwrap());
        assert!(validate_response(206, &headers, 10, 4, Some("\"revision\"")).is_err());
    }

    #[test]
    fn preserves_only_a_confirmed_prefix_on_stop_and_rejects_excess_bytes() {
        let stopped = AtomicBool::new(false);
        let mut payload = Payload::new(Vec::new());
        let bytes = b"sample bytes";
        let error = payload
            .read_from(&bytes[..], bytes.len() as u64, &stopped, |_| {
                stopped.store(true, Ordering::Relaxed);
                Ok(())
            })
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(payload.output, bytes);

        stopped.store(false, Ordering::Relaxed);
        let mut payload = Payload::new(Vec::new());
        let error = payload
            .read_from(&bytes[..], 6, &stopped, |_| Ok(()))
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(payload.output, b"sample");
    }
}
