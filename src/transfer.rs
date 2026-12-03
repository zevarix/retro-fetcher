//! Retrieve an exact provider file before verifying its DAT contents.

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
use crate::github_releases::github_status_error;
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
    before_request: impl FnOnce() -> io::Result<()>,
    progress: &mut impl FnMut(u64, u64) -> io::Result<()>,
) -> io::Result<File> {
    let identity = TransferIdentity::from_source(source)?;
    cache.verify_current()?;
    check_stopped(stopped)?;
    let paths = CachePaths::new(cache.path(), &identity.key);
    if identity.digest.is_some()
        && let Some(mut completed) = open_existing_file(&paths.complete)?
    {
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

    let mut partial = open_existing_file(&paths.partial)?
        .map(Handle::from_file)
        .transpose()?;
    let prior_length = partial
        .as_ref()
        .map(|held| held.as_file().metadata().map(|metadata| metadata.len()))
        .transpose()?;
    let mut resume = read_resume(&paths.state, &identity.key)?;
    if prior_length.is_some_and(|length| length > identity.size) {
        return Err(restart_required(
            "Partial transfer is larger than the listed file",
        ));
    }
    if prior_length.is_some() && resume.is_none() {
        return Err(invalid_data("Partial transfer is missing its resume state"));
    }
    let mut offset = prior_length.unwrap_or(0);
    progress(offset, identity.size)?;
    check_stopped(stopped)?;

    let mut pending_download = if prior_length == Some(identity.size) {
        None
    } else {
        before_request()?;
        // A marker can survive alone if the first checkpoint could not be published.
        // Require its original ETag before pairing it with any bytes from a full request.
        let prior_state = resume.as_ref().map(|(state, _)| state);
        let (mut download, resource_uri) = request_file(&identity, offset, prior_state, stopped)?;
        let resource_sha256 = resume_resource(&resource_uri);
        let is_github = identity.provider == TransferCapability::GithubReleaseAsset;
        let restart = is_github
            && prior_state.is_some_and(|state| {
                state.resource_sha256 != resource_sha256
                    || (offset != 0 && download.status().as_u16() == 200)
            });
        let (response_offset, expected_state) = if restart {
            (0, None)
        } else {
            (offset, prior_state)
        };
        if !is_github {
            check_archive_resume_resource(&resource_sha256, expected_state)?;
        }
        let from_github_api = is_github && resource_uri.host() == Some("api.github.com");
        if is_github && !matches!(download.status().as_u16(), 200 | 206) {
            let error = github_status_error("release asset download", &mut download);
            if !from_github_api
                && matches!(
                    error.kind(),
                    io::ErrorKind::PermissionDenied | io::ErrorKind::NotFound
                )
            {
                return Err(io::Error::new(
                    error.kind(),
                    format!(
                        "{error} The temporary download link may have expired. Resume to request a fresh link."
                    ),
                ));
            }
            return Err(error);
        }
        if from_github_api {
            validate_github_api_body(download.headers())?;
        }
        let response_etag = validate_response(
            identity.provider,
            download.status().as_u16(),
            download.headers(),
            identity.size,
            response_offset,
            expected_state.map(|state| state.etag.as_str()),
        )?;
        if restart {
            discard_checkpoint(&paths, partial.take(), resume.take(), cache)?;
            offset = 0;
            progress(offset, identity.size)?;
        }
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
            let reader = TransferReader {
                body: response.body_mut().as_reader(),
                provider: identity.provider,
            };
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

    if identity.digest.is_none() {
        // The existing DAT verifier will check these bytes before staging them.
        // A disposable file leaves future retries free to attempt a new transfer.
        discard_checkpoint(&paths, partial, resume, cache)?;
        cache.verify_current()?;
        return Ok(payload.output.into_file());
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

#[cfg(test)]
pub(crate) fn checkpoint_fixture(
    source: &ProviderLocator,
    cache: &DirectoryAnchor,
    bytes: &[u8],
) -> io::Result<()> {
    let identity = TransferIdentity::from_source(source)?;
    let paths = CachePaths::new(cache.path(), &identity.key);
    fs::write(paths.partial, bytes)?;
    let marker = serde_json::to_vec(&ResumeState {
        key: identity.key,
        etag: "\"fixture\"".to_owned(),
        resource_sha256: resume_resource(&identity.uri),
    })
    .map_err(io::Error::other)?;
    fs::write(paths.state, marker)
}

struct TransferIdentity {
    provider: TransferCapability,
    key: String,
    uri: Uri,
    size: u64,
    digest: Option<TransferDigest>,
}

enum TransferDigest {
    ArchiveMd5(String),
    GithubSha256(String),
}

impl TransferIdentity {
    fn from_source(source: &ProviderLocator) -> io::Result<Self> {
        let provider = source
            .source_id()
            .definition()
            .transfer
            .ok_or_else(|| io::Error::other("The selected source has no transfer adapter"))?;
        if let ProviderLocator::GithubRelease(asset) = source {
            let uri = asset
                .asset_url()?
                .parse()
                .map_err(|_| invalid_data("Invalid GitHub release asset API URL"))?;
            let locator = serde_json::to_vec(&("github_release_asset_v1", asset))
                .map_err(io::Error::other)?;
            return Ok(Self {
                provider,
                key: hex::encode(Sha256::digest(locator)),
                uri,
                size: asset.size,
                digest: asset.sha256.clone().map(TransferDigest::GithubSha256),
            });
        }
        let ProviderLocator::InternetArchive {
            item_id,
            file_path,
            file_size,
            file_md5,
        } = source
        else {
            return Err(invalid_data("Invalid Internet Archive transfer locator"));
        };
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
        let uri = checked_uri(
            &format!(
                "https://archive.org/download/{item_id}/{}",
                encode_file_path(file_path)
            ),
            provider,
        )?;
        Ok(Self {
            provider,
            key,
            uri,
            size,
            digest: Some(TransferDigest::ArchiveMd5(md5)),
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

fn discard_checkpoint(
    paths: &CachePaths,
    partial: Option<Handle>,
    resume: Option<(ResumeState, Handle)>,
    cache: &DirectoryAnchor,
) -> io::Result<()> {
    // Removing the partial first leaves a valid orphan marker if interrupted.
    if let Some(held) = partial {
        cache.verify_current()?;
        verify_checkpoint(&paths.partial, &held)?;
        fs::remove_file(&paths.partial)?;
    }
    if let Some((_, held)) = resume {
        cache.verify_current()?;
        verify_checkpoint(&paths.state, &held)?;
        fs::remove_file(&paths.state)?;
    }
    Ok(())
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

struct Checksum<D>(D);

impl<D: Digest> Write for Checksum<D> {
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
    match &identity.digest {
        Some(TransferDigest::ArchiveMd5(expected)) => verify_checksum::<Md5>(
            file,
            identity.size,
            expected,
            "Transfer MD5 disagrees with the Internet Archive listing",
            stopped,
        ),
        Some(TransferDigest::GithubSha256(expected)) => verify_checksum::<Sha256>(
            file,
            identity.size,
            expected,
            "Transfer SHA-256 disagrees with the GitHub release listing",
            stopped,
        ),
        None => {
            if file.metadata()?.len() != identity.size {
                return Err(invalid_data(
                    "Transfer size disagrees with the GitHub release listing",
                ));
            }
            file.rewind()
        }
    }
}

fn verify_checksum<D: Digest>(
    file: &mut File,
    size: u64,
    expected: &str,
    mismatch: &str,
    stopped: &AtomicBool,
) -> io::Result<()> {
    file.rewind()?;
    let mut verification = Payload::new(Checksum(D::new()));
    verification.read_from(&mut *file, size, stopped, |_| Ok(()))?;
    if !hex::encode(verification.output.0.finalize()).eq_ignore_ascii_case(expected) {
        return Err(invalid_data(mismatch));
    }
    file.rewind()
}

struct TransferReader<R> {
    body: R,
    provider: TransferCapability,
}

impl<R: Read> Read for TransferReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.body.read(buffer).map_err(|error| match self.provider {
            TransferCapability::InternetArchiveFile => error,
            TransferCapability::GithubReleaseAsset => {
                io::Error::new(error.kind(), "Could not read the GitHub release asset body")
            }
        })
    }
}

fn request_file(
    identity: &TransferIdentity,
    offset: u64,
    prior: Option<&ResumeState>,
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
    let mut uri = identity.uri.clone();
    let is_github = identity.provider == TransferCapability::GithubReleaseAsset;
    for redirects in 0..=MAX_REDIRECTS {
        check_stopped(stopped)?;
        let mut request = agent.get(uri.clone()).header("Accept-Encoding", "identity");
        if is_github && redirects == 0 {
            request = request
                .header("Accept", "application/octet-stream")
                .header("X-GitHub-Api-Version", "2022-11-28");
        }
        if offset != 0 {
            let state = prior.ok_or_else(|| invalid_data("Partial transfer has no strong ETag"))?;
            // For GitHub, request a full body if a new signed location breaks the
            // exact resource match. The caller can use it to restart immediately.
            if !is_github || state.resource_sha256 == resume_resource(&uri) {
                request = request
                    .header("Range", format!("bytes={offset}-"))
                    .header("If-Range", state.etag.as_str());
            }
        }
        let response = request.call().map_err(|error| match identity.provider {
            TransferCapability::InternetArchiveFile => {
                io::Error::other(format!("Internet Archive transfer request failed. {error}"))
            }
            TransferCapability::GithubReleaseAsset => {
                io::Error::other("GitHub release asset transfer request failed")
            }
        })?;
        if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            return Ok((response, uri));
        }
        if redirects == MAX_REDIRECTS {
            break;
        }
        let location =
            one_header(response.headers(), "location", identity.provider)?.ok_or_else(|| {
                invalid_data(format!(
                    "{} redirect has no location",
                    provider_name(identity.provider)
                ))
            })?;
        uri = redirect_uri(&uri, location, identity.provider)?;
    }
    Err(invalid_data(format!(
        "{} transfer exceeded the redirect limit",
        provider_name(identity.provider)
    )))
}

fn resume_resource(uri: &Uri) -> String {
    // ETags are scoped to a resource. Keep the exact URI identity without storing its query.
    hex::encode(Sha256::digest(uri.to_string()))
}

fn check_archive_resume_resource(resource: &str, resume: Option<&ResumeState>) -> io::Result<()> {
    if resume.is_some_and(|state| state.resource_sha256 != resource) {
        return Err(restart_required(
            "Internet Archive redirected to a different transfer resource",
        ));
    }
    Ok(())
}

fn validate_github_api_body(headers: &HeaderMap) -> io::Result<()> {
    let provider = TransferCapability::GithubReleaseAsset;
    if let Some(media_type) = one_header(headers, "content-type", provider)? {
        let media_type = media_type.split(';').next().unwrap_or_default().trim();
        if media_type.eq_ignore_ascii_case("application/json")
            || media_type.to_ascii_lowercase().ends_with("+json")
        {
            return Err(invalid_data(
                "The GitHub API returned asset metadata instead of download bytes. Review the public release and try again.",
            ));
        }
    }
    Ok(())
}

fn validate_response(
    provider: TransferCapability,
    status: u16,
    headers: &HeaderMap,
    size: u64,
    offset: u64,
    prior_etag: Option<&str>,
) -> io::Result<Option<String>> {
    let name = provider_name(provider);
    let remaining = size
        .checked_sub(offset)
        .ok_or_else(|| invalid_data("Resume offset exceeds the listed size"))?;
    if offset != 0 && remaining == 0 {
        return Err(invalid_data("Resume offset leaves no bytes to retrieve"));
    }
    if offset == 0 && status != 200 {
        return Err(io::Error::other(format!(
            "{name} returned HTTP {status} for the selected file"
        )));
    }
    if offset != 0 && status != 206 {
        return Err(restart_required(format!(
            "{name} returned HTTP {status} for a resume"
        )));
    }
    if one_header(headers, "content-encoding", provider)?
        .is_some_and(|coding| !coding.eq_ignore_ascii_case("identity"))
    {
        return Err(invalid_data(format!(
            "{name} returned an unsupported transfer content encoding"
        )));
    }
    let range = one_header(headers, "content-range", provider)?;
    if offset != 0 {
        let expected = format!("bytes {offset}-{}/{size}", size - 1);
        if range != Some(expected.as_str()) {
            return Err(restart_required(format!(
                "{name} content range disagrees with the requested continuation"
            )));
        }
    } else if range.is_some() {
        return Err(invalid_data(format!(
            "{name} returned a content range for a full transfer"
        )));
    }
    if let Some(length) = one_header(headers, "content-length", provider)?
        && length.parse::<u64>().ok() != Some(remaining)
    {
        return Err(invalid_data(format!(
            "{name} response length disagrees with the listing"
        )));
    }
    let etag = one_header(headers, "etag", provider)?.filter(|etag| is_strong_etag(etag));
    if prior_etag.is_some() && etag != prior_etag {
        return Err(restart_required(format!("{name} ETag changed")));
    }
    Ok(etag.map(str::to_owned))
}

fn provider_name(provider: TransferCapability) -> &'static str {
    match provider {
        TransferCapability::InternetArchiveFile => "Internet Archive",
        TransferCapability::GithubReleaseAsset => "GitHub",
    }
}

fn one_header<'a>(
    headers: &'a HeaderMap,
    name: &str,
    provider: TransferCapability,
) -> io::Result<Option<&'a str>> {
    let mut values = headers.get_all(name).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(invalid_data(format!(
            "{} sent repeated {name} headers",
            provider_name(provider)
        )));
    }
    value.to_str().map(Some).map_err(|_| {
        invalid_data(format!(
            "{} sent a malformed {name} header",
            provider_name(provider)
        ))
    })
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

fn checked_uri(value: &str, provider: TransferCapability) -> io::Result<Uri> {
    let name = provider_name(provider);
    let uri: Uri = value
        .parse()
        .map_err(|_| invalid_data(format!("Invalid {name} transfer URL")))?;
    let Some(authority) = uri.authority() else {
        return Err(invalid_data(format!("{name} transfer URL requires a host")));
    };
    let host = authority.host().to_ascii_lowercase();
    let standard_authority = authority.as_str().eq_ignore_ascii_case(&host)
        || authority
            .as_str()
            .eq_ignore_ascii_case(&format!("{host}:443"));
    let allowed = match provider {
        TransferCapability::InternetArchiveFile => {
            host == "archive.org" || host.ends_with(".archive.org")
        }
        TransferCapability::GithubReleaseAsset => {
            matches!(
                host.as_str(),
                "release-assets.githubusercontent.com" | "objects.githubusercontent.com"
            ) && !value.contains('#')
        }
    };
    if uri.scheme_str() != Some("https") || !standard_authority || !allowed {
        return Err(invalid_data(match provider {
            TransferCapability::InternetArchiveFile => {
                "Internet Archive transfer URL must use HTTPS at archive.org or its CDN"
            }
            TransferCapability::GithubReleaseAsset => {
                "GitHub release asset redirect must use HTTPS at a GitHub release asset host"
            }
        }));
    }
    Ok(uri)
}

fn redirect_uri(current: &Uri, location: &str, provider: TransferCapability) -> io::Result<Uri> {
    if location.starts_with("//") {
        return checked_uri(&format!("https:{location}"), provider);
    }
    if location.starts_with('/') {
        let authority = current.authority().ok_or_else(|| {
            invalid_data(format!(
                "{} transfer URL requires a host",
                provider_name(provider)
            ))
        })?;
        return checked_uri(&format!("https://{authority}{location}"), provider);
    }
    checked_uri(location, provider)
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
    use crate::github_releases::{GithubReleaseAsset, GithubReleaseScope};

    const ARCHIVE: TransferCapability = TransferCapability::InternetArchiveFile;
    const GITHUB: TransferCapability = TransferCapability::GithubReleaseAsset;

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
            || Ok(()),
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
            || Ok(()),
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
        let origin = checked_uri("https://archive.org/download/item/file", ARCHIVE)?;
        assert!(
            redirect_uri(
                &origin,
                "https://dn710206.ca.archive.org/item/file",
                ARCHIVE
            )
            .is_ok()
        );
        assert!(redirect_uri(&origin, "/new/file", ARCHIVE).is_ok());
        for target in [
            "http://archive.org/file",
            "https://archive.org.invalid/file",
            "//other.invalid/file",
            "https://account@archive.org/file",
            "https://archive.org:8443/file",
        ] {
            assert!(redirect_uri(&origin, target, ARCHIVE).is_err(), "{target}");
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
            validate_response(ARCHIVE, 206, &headers, 10, 4, Some("\"revision\""))
                .unwrap()
                .as_deref(),
            Some("\"revision\"")
        );
        assert!(validate_response(ARCHIVE, 200, &headers, 10, 4, Some("\"revision\"")).is_err());
        assert!(validate_response(ARCHIVE, 206, &headers, 10, 3, Some("\"revision\"")).is_err());
        assert!(validate_response(ARCHIVE, 206, &headers, 10, 4, Some("\"older\"")).is_err());
        headers.insert("etag", "W/\"revision\"".parse().unwrap());
        assert!(validate_response(ARCHIVE, 206, &headers, 10, 4, Some("\"revision\"")).is_err());
    }

    #[test]
    fn a_full_response_must_match_the_etag_from_an_orphan_resume_marker() {
        let mut headers = HeaderMap::new();
        headers.insert("content-length", "10".parse().unwrap());
        headers.insert("etag", "\"current\"".parse().unwrap());
        let error =
            validate_response(ARCHIVE, 200, &headers, 10, 0, Some("\"orphaned\"")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("ETag changed"));
        assert!(error.to_string().contains("use a new workspace"));
    }

    #[test]
    fn a_resume_etag_is_scoped_to_the_exact_final_uri() -> io::Result<()> {
        let original = checked_uri(
            "https://one.archive.org/items/example/file?download=1",
            ARCHIVE,
        )?;
        let moved = checked_uri(
            "https://two.archive.org/items/example/file?download=1",
            ARCHIVE,
        )?;
        let state = ResumeState {
            key: "example".into(),
            etag: "\"revision\"".into(),
            resource_sha256: resume_resource(&original),
        };
        check_archive_resume_resource(&resume_resource(&original), Some(&state))?;
        let error =
            check_archive_resume_resource(&resume_resource(&moved), Some(&state)).unwrap_err();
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
            resource_sha256: resume_resource(&identity.uri),
        };
        let marker = serde_json::to_vec(&state).map_err(io::Error::other)?;
        fs::write(&paths.state, &marker)?;

        let error = fetch(
            &source,
            &directory,
            &AtomicBool::new(false),
            || Ok(()),
            &mut |_, _| Ok(()),
        )
        .unwrap_err();
        assert!(error.to_string().contains("use a new workspace"));
        assert_eq!(fs::read(paths.partial)?, b"bad");
        assert_eq!(fs::read(paths.state)?, marker);
        assert!(!paths.complete.exists());
        Ok(())
    }

    #[test]
    fn a_github_release_redirect_uses_only_known_cdn_hosts() -> io::Result<()> {
        let origin: Uri = "https://api.github.com/repos/owner/repo/releases/assets/3"
            .parse()
            .unwrap();
        let original = redirect_uri(
            &origin,
            "https://release-assets.githubusercontent.com/fixture?signature=one",
            GITHUB,
        )?;
        let renewed = redirect_uri(&original, "/fixture?signature=two", GITHUB)?;
        assert_ne!(resume_resource(&original), resume_resource(&renewed));
        for target in [
            "http://release-assets.githubusercontent.com/file",
            "https://release-assets.githubusercontent.com.invalid/file",
            "//other.githubusercontent.com/file",
            "https://account@release-assets.githubusercontent.com/file",
            "https://release-assets.githubusercontent.com:8443/file",
            "https://github.com/owner/repo/releases/download/v1/file",
            "/repos/other/release/assets/3",
        ] {
            let error = redirect_uri(&origin, target, GITHUB).unwrap_err();
            assert!(!error.to_string().contains(target));
        }

        let mut headers = HeaderMap::new();
        headers.insert(
            "content-type",
            "application/vnd.github+json; charset=utf-8"
                .parse()
                .unwrap(),
        );
        assert!(validate_github_api_body(&headers).is_err());
        headers.insert("content-type", "application/octet-stream".parse().unwrap());
        validate_github_api_body(&headers)
    }

    #[test]
    fn github_caches_only_transfers_with_verified_provider_digests() -> io::Result<()> {
        let mut asset = GithubReleaseAsset {
            scope: GithubReleaseScope::parse("example/repository@v1")?,
            release_id: 3,
            asset_id: 4,
            name: "file.gb".to_owned(),
            size: 3,
            sha256: None,
        };
        let cache = tempfile::tempdir()?;
        let directory = DirectoryAnchor::open(cache.path())?;
        let stopped = AtomicBool::new(false);
        let source = ProviderLocator::GithubRelease(asset.clone());
        cache_fixture(&source, &directory, b"bad")?;
        let error = fetch(
            &source,
            &directory,
            &stopped,
            || Err(io::Error::other("About to use the network")),
            &mut |_, _| Ok(()),
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "About to use the network");

        asset.sha256 = Some(hex::encode(Sha256::digest(b"abc")));
        let source = ProviderLocator::GithubRelease(asset);
        cache_fixture(&source, &directory, b"bad")?;
        let error = fetch(
            &source,
            &directory,
            &stopped,
            || panic!("A digest-backed cache is verified before the network"),
            &mut |_, _| Ok(()),
        )
        .unwrap_err();
        assert!(error.to_string().contains("Transfer SHA-256 disagrees"));

        cache_fixture(&source, &directory, b"abc")?;
        let mut verified = fetch(
            &source,
            &directory,
            &stopped,
            || panic!("A verified digest-backed cache can be used directly"),
            &mut |_, _| Ok(()),
        )?;
        let mut bytes = Vec::new();
        verified.read_to_end(&mut bytes)?;
        assert_eq!(bytes, b"abc");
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
