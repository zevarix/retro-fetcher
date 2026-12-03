//! Retrieve an exact Internet Archive file before verifying its DAT contents.

use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use md5::Md5;
use same_file::Handle;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;
use ureq::http::{HeaderMap, Response, Uri};

use crate::directory::{DirectoryAnchor, is_link};
use crate::plan::{
    ProviderLocator, validate_internet_archive_file_path, validate_internet_archive_item_id,
};
use crate::sources::TransferCapability;

const MAX_REDIRECTS: usize = 5;
const MAX_ETAG_BYTES: usize = 1024;
const MAX_RESUME_BYTES: u64 = 4 * 1024;
const BUFFER_BYTES: usize = 32 * 1024;

pub(crate) fn fetch(
    source: &ProviderLocator,
    cache: &DirectoryAnchor,
    stopped: &AtomicBool,
    progress: &mut impl FnMut(u64, u64) -> io::Result<()>,
) -> io::Result<File> {
    let identity = match source.source_id().definition().transfer {
        Some(TransferCapability::InternetArchiveFile) => TransferIdentity::from_source(source)?,
        None => {
            return Err(io::Error::other(
                "The selected source has no transfer adapter",
            ));
        }
    };
    cache.verify_current()?;
    check_stopped(stopped)?;
    let paths = CachePaths::new(cache.path(), &identity.key);
    if let Some(mut completed) = open_existing_file(&paths.complete)? {
        if completed.metadata()?.len() != identity.size {
            return Err(restart_required(
                "Cached transfer size disagrees with the plan",
            ));
        }
        verify_file(&mut completed, &identity, stopped)?;
        progress(identity.size, identity.size)?;
        cache.verify_current()?;
        return Ok(completed);
    }

    let partial = open_existing_file(&paths.partial)?
        .map(Handle::from_file)
        .transpose()?;
    let prior_length = partial
        .as_ref()
        .map(|held| held.as_file().metadata().map(|metadata| metadata.len()))
        .transpose()?;
    let resume = read_resume(&paths.state, &identity.key)?;
    if prior_length.is_some_and(|length| length > identity.size) {
        return Err(restart_required(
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
        // A marker can survive alone if the first checkpoint could not be published.
        // Require its original ETag before pairing it with any bytes from a full request.
        let prior_state = resume.as_ref().map(|(state, _)| state);
        let etag = prior_state.map(|state| state.etag.as_str());
        let (download, resource_uri) = request_file(&identity.uri, offset, etag, stopped)?;
        let resource_sha256 = checked_resume_resource(&resource_uri, prior_state)?;
        let response_etag = validate_response(
            download.status().as_u16(),
            download.headers(),
            identity.size,
            offset,
            etag,
        )?;
        let state = response_etag.map(|etag| ResumeState {
            key: identity.key.clone(),
            etag,
            resource_sha256,
        });
        Some((download, state))
    };

    // A fresh file keeps the previous checkpoint intact during a failed continuation.
    cache.verify_current()?;
    let mut payload = Payload::new(NamedTempFile::new_in(cache.path())?);
    if let Some(held) = &partial {
        payload.read_from(held.as_file(), offset, stopped, |_| Ok(()))?;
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
            && let Some((_, Some(state))) = pending_download
        {
            save_checkpoint(
                payload,
                &paths,
                &state,
                resume.as_ref().map(|(_, held)| held),
                partial.as_ref(),
                cache,
            )?;
        }
        if prior_length == Some(identity.size)
            && matches!(
                error.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
            )
        {
            return Err(restart_required(format!(
                "Full-size checkpoint could not be verified. {error}"
            )));
        }
        return Err(error);
    }

    cache.verify_current()?;
    let completed = payload
        .output
        .persist_noclobber(&paths.complete)
        .map_err(|error| error.error)?;

    // The verified file is authoritative even if a separate checkpoint cleanup fails.
    if let Some(held) = &partial {
        cache.verify_current()?;
        remove_checkpoint(&paths.partial, held);
    }
    if let Some((_, held)) = &resume {
        cache.verify_current()?;
        remove_checkpoint(&paths.state, held);
    }
    cache.verify_current()?;
    Ok(completed)
}

#[cfg(test)]
pub(crate) fn cache_fixture(
    source: &ProviderLocator,
    cache: &DirectoryAnchor,
    bytes: &[u8],
) -> io::Result<()> {
    let identity = TransferIdentity::from_source(source)?;
    fs::write(CachePaths::new(cache.path(), &identity.key).complete, bytes)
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
    resource_sha256: String,
}

fn read_resume(path: &Path, key: &str) -> io::Result<Option<(ResumeState, Handle)>> {
    let Some(file) = open_existing_file(path)? else {
        return Ok(None);
    };
    if file.metadata()?.len() > MAX_RESUME_BYTES {
        return Err(invalid_data("Transfer resume state exceeds its size limit"));
    }
    let mut bytes = Vec::new();
    (&file).take(MAX_RESUME_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_RESUME_BYTES {
        return Err(invalid_data("Transfer resume state exceeds its size limit"));
    }
    let state: ResumeState = serde_json::from_slice(&bytes)
        .map_err(|error| invalid_data(format!("Could not read transfer resume state. {error}")))?;
    if state.key != key
        || !is_strong_etag(&state.etag)
        || state.resource_sha256.len() != 64
        || !state
            .resource_sha256
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(invalid_data(
            "Transfer resume state disagrees with the plan",
        ));
    }
    Ok(Some((state, Handle::from_file(file)?)))
}

fn save_checkpoint(
    payload: Payload<NamedTempFile>,
    paths: &CachePaths,
    state: &ResumeState,
    prior_state: Option<&Handle>,
    prior_partial: Option<&Handle>,
    cache: &DirectoryAnchor,
) -> io::Result<()> {
    let file = payload.output;
    // A failed write may have left part of a chunk beyond the acknowledged count.
    file.as_file().set_len(payload.bytes)?;
    file.as_file().sync_all()?;
    let created_marker;
    let held_marker = if let Some(held) = prior_state {
        held
    } else {
        cache.verify_current()?;
        let mut marker = NamedTempFile::new_in(cache.path())?;
        serde_json::to_writer(&mut marker, state).map_err(io::Error::other)?;
        marker.as_file().sync_all()?;
        cache.verify_current()?;
        let marker = marker
            .persist_noclobber(&paths.state)
            .map_err(|error| error.error)?;
        created_marker = Handle::from_file(marker)?;
        &created_marker
    };
    cache.verify_current()?;
    verify_checkpoint(&paths.state, held_marker)?;
    if let Some(held) = prior_partial {
        verify_checkpoint(&paths.partial, held)?;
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
    verification.read_from(&mut *file, identity.size, stopped, |_| Ok(()))?;
    if hex::encode(verification.output.0.finalize()) != identity.md5 {
        return Err(invalid_data(
            "Transfer MD5 disagrees with the Internet Archive listing",
        ));
    }
    file.rewind()
}

fn request_file(
    uri: &Uri,
    offset: u64,
    etag: Option<&str>,
    stopped: &AtomicBool,
) -> io::Result<(Response<ureq::Body>, Uri)> {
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
            return Ok((response, uri));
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

fn checked_resume_resource(uri: &Uri, resume: Option<&ResumeState>) -> io::Result<String> {
    // ETags are scoped to a resource. Keep the exact URI identity without storing its query.
    let resource = hex::encode(Sha256::digest(uri.to_string()));
    if resume.is_some_and(|state| state.resource_sha256 != resource) {
        return Err(restart_required(
            "Internet Archive redirected to a different transfer resource",
        ));
    }
    Ok(resource)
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
        return Err(restart_required(format!(
            "Internet Archive returned HTTP {status} for a resume"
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
            return Err(restart_required(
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
        return Err(restart_required("Internet Archive ETag changed"));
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

fn open_existing_file(path: &Path) -> io::Result<Option<File>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !is_link(&metadata) => {}
        Ok(_) => {
            return Err(invalid_data(format!(
                "Transfer cache entry {path:?} must be a regular file"
            )));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    let file = File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || is_link(&metadata) {
        return Err(invalid_data(format!(
            "Transfer cache entry {path:?} must be a regular file"
        )));
    }
    Ok(Some(file))
}

fn verify_checkpoint(path: &Path, held: &Handle) -> io::Result<()> {
    let current = open_existing_file(path)?
        .map(Handle::from_file)
        .transpose()?;
    if current.as_ref() != Some(held) {
        return Err(restart_required(format!(
            "Transfer checkpoint {path:?} changed during the operation"
        )));
    }
    Ok(())
}

fn remove_checkpoint(path: &Path, held: &Handle) {
    if verify_checkpoint(path, held).is_ok() {
        let _ = fs::remove_file(path);
    }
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

fn restart_required(reason: impl std::fmt::Display) -> io::Error {
    invalid_data(format!(
        "{reason}. Review the source and use a new workspace to restart the download."
    ))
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
        let cache_directory = DirectoryAnchor::open(cache.path())?;
        let stopped = AtomicBool::new(false);
        let mut checkpoint = 0;
        let error = fetch(
            &source,
            &cache_directory,
            &stopped,
            &mut |written, total| {
                if (1..total).contains(&written) {
                    checkpoint = written;
                    stopped.store(true, Ordering::Relaxed);
                }
                Ok(())
            },
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert!(checkpoint > 0 && checkpoint < 210_975);

        stopped.store(false, Ordering::Relaxed);
        let mut resumed_at = None;
        let mut completed = fetch(
            &source,
            &cache_directory,
            &stopped,
            &mut |written, _total| {
                resumed_at.get_or_insert(written);
                Ok(())
            },
        )?;
        assert_eq!(resumed_at, Some(checkpoint));
        let mut bytes = Vec::new();
        completed.read_to_end(&mut bytes)?;
        assert_eq!(
            hex::encode(Sha256::digest(bytes)),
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
    fn a_full_response_must_match_the_etag_from_an_orphan_resume_marker() {
        let mut headers = HeaderMap::new();
        headers.insert("content-length", "10".parse().unwrap());
        headers.insert("etag", "\"current\"".parse().unwrap());
        let error = validate_response(200, &headers, 10, 0, Some("\"orphaned\"")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("ETag changed"));
        assert!(error.to_string().contains("use a new workspace"));
    }

    #[test]
    fn a_resume_etag_is_scoped_to_the_exact_final_uri() -> io::Result<()> {
        let original = checked_uri("https://one.archive.org/items/example/file?download=1")?;
        let moved = checked_uri("https://two.archive.org/items/example/file?download=1")?;
        let state = ResumeState {
            key: "example".into(),
            etag: "\"revision\"".into(),
            resource_sha256: checked_resume_resource(&original, None)?,
        };
        assert_eq!(
            checked_resume_resource(&original, Some(&state))?,
            state.resource_sha256
        );
        let error = checked_resume_resource(&moved, Some(&state)).unwrap_err();
        assert!(error.to_string().contains("use a new workspace"));
        Ok(())
    }

    #[test]
    fn a_corrupt_full_size_checkpoint_stays_unpublished() -> io::Result<()> {
        let source = ProviderLocator::InternetArchive {
            item_id: "example".into(),
            file_path: "file".into(),
            file_size: Some(3),
            file_md5: Some("900150983cd24fb0d6963f7d28e17f72".into()),
        };
        let cache = tempfile::tempdir()?;
        let directory = DirectoryAnchor::open(cache.path())?;
        let identity = TransferIdentity::from_source(&source)?;
        let paths = CachePaths::new(directory.path(), &identity.key);
        fs::write(&paths.partial, b"bad")?;
        let state = ResumeState {
            key: identity.key,
            etag: "\"revision\"".into(),
            resource_sha256: checked_resume_resource(&identity.uri, None)?,
        };
        let marker = serde_json::to_vec(&state).map_err(io::Error::other)?;
        fs::write(&paths.state, &marker)?;

        let error = fetch(&source, &directory, &AtomicBool::new(false), &mut |_, _| {
            Ok(())
        })
        .unwrap_err();
        assert!(error.to_string().contains("use a new workspace"));
        assert_eq!(fs::read(paths.partial)?, b"bad");
        assert_eq!(fs::read(paths.state)?, marker);
        assert!(!paths.complete.exists());
        Ok(())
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
