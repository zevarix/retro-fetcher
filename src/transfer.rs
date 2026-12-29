//! Retrieve an exact provider file before verifying its DAT contents.

use std::fmt;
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
use ureq::typestate::WithoutBody;
use url::Url;

use crate::directory::{DirectoryAnchor, is_link};
use crate::github_releases::github_status_error;
use crate::https_manifest::{HttpsManifestAsset, HttpsManifestScope, approved_url};
use crate::plan::{
    ProviderLocator, validate_internet_archive_file_path, validate_internet_archive_item_id,
};
use crate::sources::TransferCapability;

mod zip_preview;
pub(crate) use zip_preview::preview_zip;

const MAX_REDIRECTS: usize = 5;
const MAX_ETAG_BYTES: usize = 1024;
const MAX_RESUME_BYTES: u64 = 4 * 1024;
const BUFFER_BYTES: usize = 32 * 1024;

pub(crate) fn fetch(
    source: &ProviderLocator,
    cache: &DirectoryAnchor,
    stopped: &AtomicBool,
    manifest: Option<ManifestTarget>,
    before_request: impl FnOnce() -> io::Result<()>,
    progress: &mut impl FnMut(u64, u64) -> io::Result<()>,
) -> io::Result<File> {
    let identity = TransferIdentity::from_source(source)?.with_manifest(manifest)?;
    fetch_file(
        identity,
        cache,
        stopped,
        before_request,
        progress,
        request_file,
    )
}

fn fetch_file(
    identity: TransferIdentity,
    cache: &DirectoryAnchor,
    stopped: &AtomicBool,
    before_request: impl FnOnce() -> io::Result<()>,
    progress: &mut impl FnMut(u64, u64) -> io::Result<()>,
    request: impl FnOnce(
        &TransferIdentity,
        u64,
        Option<&ResumeState>,
        &AtomicBool,
    ) -> io::Result<(Response<ureq::Body>, Uri)>,
) -> io::Result<File> {
    cache.verify_current()?;
    check_stopped(stopped)?;
    let paths = CachePaths::new(cache.path(), &identity.key);
    if identity.digest.is_some()
        && let Some(mut completed) = open_existing_file(&paths.complete)?
    {
        if completed.metadata()?.len() != identity.size {
            return Err(invalid_data("Cached transfer size disagrees with the plan"));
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
    if prior_length.is_some() && resume.is_none() {
        return Err(unknown_checkpoint_owner());
    }
    if prior_length.is_some_and(|length| length > identity.size) {
        return Err(restart_required(
            "Partial transfer is larger than the listed file",
        ));
    }
    let mut offset = prior_length.unwrap_or(0);
    progress(offset, identity.size)?;
    check_stopped(stopped)?;

    let mut restarting = false;
    let mut pending_download = if prior_length == Some(identity.size) {
        None
    } else {
        before_request()?;
        // A marker can survive alone if the first checkpoint could not be published.
        // Require its original ETag before pairing it with any bytes from a full request.
        let prior_state = resume.as_ref().map(|(state, _)| state);
        let (mut download, resource_uri) = request(&identity, offset, prior_state, stopped)?;
        let resource_sha256 = resume_resource(&resource_uri);
        let is_github = identity.provider == TransferCapability::GithubReleaseAsset;
        restarting = can_refresh_resource(identity.provider)
            && prior_state.is_some_and(|state| {
                state.resource_sha256 != resource_sha256
                    || (offset != 0 && download.status().as_u16() == 200)
            });
        let (response_offset, expected_state) = if restarting {
            (0, None)
        } else {
            (offset, prior_state)
        };
        let from_github_api = is_github && resource_uri.host() == Some("api.github.com");
        let status = download.status().as_u16();
        if identity.edge_emu_etag.is_some() && status == 412 {
            return Err(edge_emu_changed());
        }
        let rejected_range = status == 416 && response_offset != 0;
        if is_github && !matches!(status, 200 | 206) && !rejected_range {
            let asks_to_wait = download.headers().contains_key("retry-after");
            let error = github_status_error("release asset download", &mut download);
            if matches!(status, 408 | 500..=599) {
                return Err(io::Error::new(
                    temporary_http_failure(status, asks_to_wait),
                    error,
                ));
            }
            if !from_github_api
                && matches!(
                    error.kind(),
                    io::ErrorKind::PermissionDenied | io::ErrorKind::NotFound
                )
            {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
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
            status,
            download.headers(),
            identity.size,
            response_offset,
            expected_state.map(|state| state.etag.as_str()),
        )?;
        if let Some(expected) = &identity.edge_emu_etag
            && response_etag.as_ref() != Some(expected)
        {
            return Err(edge_emu_changed());
        }
        if matches!(
            identity.provider,
            TransferCapability::EdgeEmuZip | TransferCapability::CustomHttpsFile
        ) && one_header(download.headers(), "content-length", identity.provider)?.is_none()
        {
            // ureq removes the length header when it decompresses the representation.
            return Err(invalid_data(format!(
                "{} did not return an exact transfer length",
                provider_name(identity.provider)
            )));
        }
        if !can_refresh_resource(identity.provider) {
            check_resume_resource(identity.provider, &resource_sha256, expected_state)?;
        }
        if restarting {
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
    if !restarting && let Some(held) = &partial {
        payload
            .read_from(held.as_file(), offset, stopped, |_| Ok(()))
            .map_err(checkpoint_verification_error)?;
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
        verify_file(payload.output.as_file_mut(), &identity, stopped).map_err(|error| {
            if !restarting && partial.is_some() {
                checkpoint_verification_error(error)
            } else {
                error
            }
        })?;
        check_stopped(stopped)
    })();
    if let Err(error) = result {
        if error.kind() != io::ErrorKind::InvalidData
            && payload.bytes > offset
            && let Some((_, Some(state))) = pending_download
        {
            // A failed write may have left bytes beyond the acknowledged prefix.
            payload.output.as_file().set_len(payload.bytes)?;
            payload.output.as_file().sync_all()?;
            if restarting {
                // Keep the old prefix until there is a durable replacement to save.
                discard_checkpoint(
                    &paths,
                    partial.take(),
                    resume.take().map(|(_, held)| held),
                    cache,
                )?;
            }
            save_checkpoint(
                payload,
                &paths,
                &state,
                resume.as_ref().map(|(_, held)| held),
                partial.as_ref(),
                cache,
                offset,
            )?;
        }
        return Err(error);
    }

    if identity.digest.is_none() {
        // The existing DAT verifier will check these bytes before staging them.
        // A disposable file leaves future retries free to attempt a new transfer.
        discard_checkpoint(&paths, partial, resume.map(|(_, held)| held), cache)?;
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

pub(crate) struct CheckpointReview {
    partial: Option<(Handle, u64, std::time::SystemTime)>,
    marker: Handle,
    marker_bytes: Vec<u8>,
}

impl CheckpointReview {
    pub(crate) fn bytes(&self) -> u64 {
        self.partial.as_ref().map_or(0, |(_, bytes, _)| *bytes)
    }
}

pub(crate) fn review_checkpoint(
    source: &ProviderLocator,
    cache: &DirectoryAnchor,
) -> io::Result<CheckpointReview> {
    let identity = TransferIdentity::from_source(source)?;
    let paths = CachePaths::new(cache.path(), &identity.key);
    cache.verify_current()?;
    let partial = open_existing_file(&paths.partial)?
        .map(Handle::from_file)
        .transpose()?;
    let (marker_bytes, marker) =
        read_resume_marker(&paths.state, &identity.key)?.ok_or_else(unknown_checkpoint_owner)?;
    if partial.as_ref() == Some(&marker) {
        return Err(unknown_checkpoint_owner());
    }
    for held in partial.iter().chain(std::iter::once(&marker)) {
        require_single_link(held.as_file())?;
    }
    let partial = partial
        .map(|held| {
            let metadata = held.as_file().metadata()?;
            Ok::<_, io::Error>((held, metadata.len(), metadata.modified()?))
        })
        .transpose()?;
    cache.verify_current()?;
    Ok(CheckpointReview {
        partial,
        marker,
        marker_bytes,
    })
}

/// Discard only the checkpoint captured by the review, under the workspace run lock.
pub(crate) fn restart_partial(
    source: &ProviderLocator,
    cache: &DirectoryAnchor,
    reviewed: CheckpointReview,
) -> io::Result<()> {
    let current = review_checkpoint(source, cache)?;
    if current.marker != reviewed.marker
        || current.marker_bytes != reviewed.marker_bytes
        || current.partial != reviewed.partial
    {
        return Err(restart_required("The partial transfer changed"));
    }
    drop(reviewed);
    let identity = TransferIdentity::from_source(source)?;
    let paths = CachePaths::new(cache.path(), &identity.key);
    discard_checkpoint(
        &paths,
        current.partial.map(|(held, _, _)| held),
        Some(current.marker),
        cache,
    )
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
        resource_sha256: resume_resource(identity.location.uri()?),
    })
    .map_err(io::Error::other)?;
    fs::write(paths.state, marker)
}

struct TransferIdentity {
    provider: TransferCapability,
    key: String,
    location: TransferLocation,
    size: u64,
    digest: Option<TransferDigest>,
    edge_emu_etag: Option<String>,
}

enum TransferDigest {
    ArchiveMd5(String),
    GithubSha256(String),
    ManifestSha256(String),
}

enum TransferLocation {
    Standard(Uri),
    Manifest(Option<ManifestTarget>),
}

impl TransferLocation {
    fn uri(&self) -> io::Result<&Uri> {
        match self {
            Self::Standard(uri) => Ok(uri),
            Self::Manifest(Some(target)) => Ok(&target.uri),
            Self::Manifest(None) => Err(missing_manifest()),
        }
    }

    fn redirect(
        &self,
        current: &Uri,
        location: &str,
        provider: TransferCapability,
    ) -> io::Result<Uri> {
        match self {
            Self::Standard(_) => redirect_uri(current, location, provider),
            Self::Manifest(Some(target)) => {
                let next = Url::parse(&current.to_string())
                    .and_then(|url| url.join(location))
                    .map_err(|_| invalid_data("Invalid custom HTTPS manifest redirect"))?;
                manifest_uri(&next, &target.hosts)
            }
            Self::Manifest(None) => Err(missing_manifest()),
        }
    }
}

pub(crate) struct ManifestTarget {
    uri: Uri,
    hosts: Vec<String>,
}

impl ManifestTarget {
    pub(crate) fn resolve(
        scope: &HttpsManifestScope,
        asset: &HttpsManifestAsset,
    ) -> io::Result<Self> {
        let url = scope.resolve(asset)?;
        Ok(Self {
            uri: manifest_uri(&url, &scope.hosts)?,
            hosts: scope.hosts.clone(),
        })
    }
}

fn manifest_uri(url: &Url, hosts: &[String]) -> io::Result<Uri> {
    approved_url(url, hosts)?;
    url.as_str()
        .parse()
        .map_err(|_| invalid_data("Invalid custom HTTPS manifest transfer URL"))
}

pub(crate) fn missing_manifest() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Configure the approved local HTTPS manifest before downloading its file",
    )
}

impl TransferIdentity {
    fn from_source(source: &ProviderLocator) -> io::Result<Self> {
        if matches!(source, ProviderLocator::BitTorrent(_)) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "BitTorrent checks its partial files on retry. Use Retry row to resume it.",
            ));
        }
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
                location: TransferLocation::Standard(uri),
                size: asset.size,
                digest: asset.sha256.clone().map(TransferDigest::GithubSha256),
                edge_emu_etag: None,
            });
        }
        if let ProviderLocator::EdgeEmu(asset) = source {
            asset.validate()?;
            let uri = checked_uri(&asset.candidate.url()?, provider)?;
            let locator =
                serde_json::to_vec(&("edge_emu_zip_v1", asset)).map_err(io::Error::other)?;
            return Ok(Self {
                provider,
                key: hex::encode(Sha256::digest(locator)),
                location: TransferLocation::Standard(uri),
                size: asset.size,
                digest: None,
                edge_emu_etag: Some(asset.etag.clone()),
            });
        }
        if let ProviderLocator::HttpsManifest(asset) = source {
            asset.validate()?;
            let locator =
                serde_json::to_vec(&("https_manifest_file_v1", asset)).map_err(io::Error::other)?;
            return Ok(Self {
                provider,
                key: hex::encode(Sha256::digest(locator)),
                location: TransferLocation::Manifest(None),
                size: asset.size,
                digest: Some(TransferDigest::ManifestSha256(asset.sha256.clone())),
                edge_emu_etag: None,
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
            location: TransferLocation::Standard(uri),
            size,
            digest: Some(TransferDigest::ArchiveMd5(md5)),
            edge_emu_etag: None,
        })
    }

    fn with_manifest(mut self, manifest: Option<ManifestTarget>) -> io::Result<Self> {
        match (&mut self.location, manifest) {
            (TransferLocation::Standard(_), None) => Ok(self),
            (TransferLocation::Manifest(target), Some(manifest)) => {
                *target = Some(manifest);
                Ok(self)
            }
            (TransferLocation::Manifest(_), None) => Err(missing_manifest()),
            (TransferLocation::Standard(_), Some(_)) => Err(invalid_data(
                "Unexpected custom HTTPS manifest transfer target",
            )),
        }
    }
}

/// Enumerate only paths derived from a reviewed source and its owned checkpoint.
pub(crate) fn owned_cache_entries(
    source: &ProviderLocator,
    cache: &Path,
) -> io::Result<Vec<(PathBuf, bool)>> {
    let identity = TransferIdentity::from_source(source)?;
    let paths = CachePaths::new(cache, &identity.key);
    let mut entries = Vec::new();
    if open_existing_file(&paths.complete)?.is_some() && identity.digest.is_some() {
        entries.push((paths.complete, false));
    }
    let partial = open_existing_file(&paths.partial)?;
    let marker = read_resume_marker(&paths.state, &identity.key)?;
    if partial.is_some() && marker.is_none() {
        return Err(unknown_checkpoint_owner());
    }
    if partial.is_some() {
        entries.push((paths.partial, true));
    }
    if marker.is_some() {
        entries.push((paths.state, true));
    }
    Ok(entries)
}

pub(crate) fn verify_completed_cache(
    source: &ProviderLocator,
    path: &Path,
    stopped: &AtomicBool,
    observe: impl FnMut(u64) -> io::Result<()>,
) -> io::Result<Option<[u8; 32]>> {
    let identity = TransferIdentity::from_source(source)?;
    if identity.digest.is_none() {
        return Err(unknown_checkpoint_owner());
    }
    let mut file = open_existing_file(path)?.ok_or_else(unknown_checkpoint_owner)?;
    if file.metadata()?.len() != identity.size {
        return Err(invalid_data("Cached transfer size changed"));
    }
    if let Some(TransferDigest::ArchiveMd5(expected)) = &identity.digest {
        let mut hashes = Payload::new(CacheChecksums {
            md5: Md5::new(),
            sha256: Sha256::new(),
        });
        hashes.read_from(&mut file, identity.size, stopped, observe)?;
        if !hex::encode(hashes.output.md5.finalize()).eq_ignore_ascii_case(expected) {
            return Err(invalid_data(
                "Transfer MD5 disagrees with the Internet Archive listing",
            ));
        }
        return Ok(Some(hashes.output.sha256.finalize().into()));
    }
    verify_file_observed(&mut file, &identity, stopped, observe)?;
    match identity.digest {
        Some(TransferDigest::GithubSha256(expected) | TransferDigest::ManifestSha256(expected)) => {
            let mut digest = [0; 32];
            hex::decode_to_slice(expected, &mut digest).map_err(io::Error::other)?;
            Ok(Some(digest))
        }
        _ => Ok(None),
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
    let Some((bytes, held)) = read_resume_marker(path, key)? else {
        return Ok(None);
    };
    let state: ResumeState = serde_json::from_slice(&bytes)
        .map_err(|_| restart_required("Transfer resume state is invalid"))?;
    if !is_strong_etag(&state.etag)
        || state.resource_sha256.len() != 64
        || !state
            .resource_sha256
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(restart_required("Transfer resume state is invalid"));
    }
    Ok(Some((state, held)))
}

fn read_resume_marker(path: &Path, key: &str) -> io::Result<Option<(Vec<u8>, Handle)>> {
    #[derive(Deserialize)]
    struct Owner {
        key: String,
    }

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
    // The locator key can still establish ownership if the validator fields are corrupt.
    if !bytes.trim_ascii_start().starts_with(b"{")
        || !serde_json::from_slice::<Owner>(&bytes).is_ok_and(|owner| owner.key == key)
    {
        return Err(unknown_checkpoint_owner());
    }
    Ok(Some((bytes, Handle::from_file(file)?)))
}

fn discard_checkpoint(
    paths: &CachePaths,
    partial: Option<Handle>,
    marker: Option<Handle>,
    cache: &DirectoryAnchor,
) -> io::Result<()> {
    cache.verify_current()?;
    if let Some(held) = &marker {
        verify_checkpoint(&paths.state, held)?;
    }
    // Removing the partial first keeps the ownership marker available after an interruption.
    for (path, held) in [(&paths.partial, partial), (&paths.state, marker)] {
        if let Some(held) = held {
            verify_checkpoint(path, &held)?;
            cache.verify_current()?;
            fs::remove_file(path)?;
        }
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
    offset: u64,
) -> io::Result<()> {
    let mut file = payload.output;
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
        let partial = open_cache_entry(&paths.partial, true)?
            .ok_or_else(|| invalid_data("Transfer checkpoint is missing"))?;
        let mut partial = Handle::from_file(partial)?;
        if &partial != held || partial.as_file().metadata()?.len() != offset {
            return Err(invalid_data(
                "Transfer checkpoint changed before saving new bytes",
            ));
        }
        cache.verify_current()?;
        verify_checkpoint(&paths.partial, held)?;
        require_single_link(partial.as_file())?;
        // A Windows file cannot be replaced while its identity handle is held.
        // Append only bytes confirmed for the same resource after the old prefix.
        file.as_file_mut().seek(io::SeekFrom::Start(offset))?;
        let appended = payload.bytes - offset;
        let copied = io::copy(
            &mut file.as_file_mut().take(appended),
            partial.as_file_mut(),
        )?;
        if copied != appended {
            return Err(invalid_data(
                "Could not save the entire transfer checkpoint",
            ));
        }
        partial.as_file().sync_all()?;
    } else {
        file.persist_noclobber(&paths.partial)
            .map_err(|error| error.error)?;
    }
    Ok(())
}

#[cfg(unix)]
fn require_single_link(file: &File) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    if file.metadata()?.nlink() != 1 {
        return Err(unknown_checkpoint_owner());
    }
    Ok(())
}

#[cfg(windows)]
fn require_single_link(file: &File) -> io::Result<()> {
    use std::mem::MaybeUninit;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };

    let mut info = MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    // The borrowed file owns a live handle, and the output buffer is writable.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // A successful call initializes the entire output structure.
    if unsafe { info.assume_init() }.nNumberOfLinks != 1 {
        return Err(unknown_checkpoint_owner());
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

struct CacheChecksums {
    md5: Md5,
    sha256: Sha256,
}
impl Write for CacheChecksums {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.md5.update(bytes);
        self.sha256.update(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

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
    verify_file_observed(file, identity, stopped, |_| Ok(()))
}

fn verify_file_observed(
    file: &mut File,
    identity: &TransferIdentity,
    stopped: &AtomicBool,
    observe: impl FnMut(u64) -> io::Result<()>,
) -> io::Result<()> {
    match &identity.digest {
        Some(TransferDigest::ArchiveMd5(expected)) => verify_checksum::<Md5>(
            file,
            identity.size,
            expected,
            "Transfer MD5 disagrees with the Internet Archive listing",
            stopped,
            observe,
        ),
        Some(TransferDigest::GithubSha256(expected)) => verify_checksum::<Sha256>(
            file,
            identity.size,
            expected,
            "Transfer SHA-256 disagrees with the GitHub release listing",
            stopped,
            observe,
        ),
        Some(TransferDigest::ManifestSha256(expected)) => verify_checksum::<Sha256>(
            file,
            identity.size,
            expected,
            "Transfer SHA-256 disagrees with the local HTTPS manifest",
            stopped,
            observe,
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
    observe: impl FnMut(u64) -> io::Result<()>,
) -> io::Result<()> {
    file.rewind()?;
    let mut verification = Payload::new(Checksum(D::new()));
    verification.read_from(&mut *file, size, stopped, observe)?;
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
        self.body
            .read(buffer)
            .map_err(|error| network_error(self.provider, "response body", error.into()))
    }
}

pub(crate) fn network_error(
    provider: TransferCapability,
    step: &str,
    error: ureq::Error,
) -> io::Error {
    use io::ErrorKind;

    let certificate_failed = crate::discovery_diagnostics::is_certificate_error(&error);
    let (kind, detail) = match error {
        ureq::Error::Timeout(_) => (ErrorKind::TimedOut, "timed out"),
        ureq::Error::HostNotFound => (ErrorKind::HostUnreachable, "could not resolve the host"),
        ureq::Error::ConnectionFailed => (ErrorKind::ConnectionAborted, "could not connect"),
        ureq::Error::Protocol(_) => (ErrorKind::InvalidData, "received invalid HTTP data"),
        ureq::Error::Io(error) => match error.kind() {
            ErrorKind::WouldBlock | ErrorKind::TimedOut => (ErrorKind::TimedOut, "timed out"),
            ErrorKind::Interrupted => (ErrorKind::ConnectionAborted, "connection interrupted"),
            kind @ (ErrorKind::ConnectionAborted
            | ErrorKind::ConnectionRefused
            | ErrorKind::ConnectionReset
            | ErrorKind::BrokenPipe
            | ErrorKind::NotConnected
            | ErrorKind::UnexpectedEof
            | ErrorKind::NetworkDown
            | ErrorKind::NetworkUnreachable
            | ErrorKind::HostUnreachable) => (kind, "connection failed"),
            _ => (ErrorKind::Other, "network I/O failed"),
        },
        _ => (ErrorKind::Other, "network request failed"),
    };
    if certificate_failed {
        return crate::discovery_diagnostics::certificate_error(
            kind,
            format!(
                "{} {step}: TLS certificate validation failed",
                provider_name(provider)
            ),
        );
    }
    // Library diagnostics may include the redirect URL or temporary credentials.
    io::Error::new(
        kind,
        format!("{} {step}: {detail}", provider_name(provider)),
    )
}

fn request_file(
    identity: &TransferIdentity,
    offset: u64,
    prior: Option<&ResumeState>,
    stopped: &AtomicBool,
) -> io::Result<(Response<ureq::Body>, Uri)> {
    let agent = transfer_agent(Duration::from_secs(60 * 60));
    request_resource(&agent, identity, stopped, |mut request, uri| {
        if let Some(etag) = &identity.edge_emu_etag {
            request = request.header("If-Match", etag.as_str());
        }
        if offset != 0 {
            let state = prior.ok_or_else(|| invalid_data("Partial transfer has no strong ETag"))?;
            // A new signed location cannot reuse another resource's ETag or bytes.
            // Request a full body that the caller can use to restart immediately.
            if !can_refresh_resource(identity.provider)
                || state.resource_sha256 == resume_resource(uri)
            {
                request = request
                    .header("Range", format!("bytes={offset}-"))
                    .header("If-Range", state.etag.as_str());
            }
        }
        Ok(request)
    })
}

fn transfer_agent(timeout: Duration) -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(8)))
        .timeout_recv_response(Some(Duration::from_secs(20)))
        .timeout_per_read(Some(Duration::from_secs(10)))
        .timeout_global(Some(timeout))
        .user_agent(concat!("retro-fetcher/", env!("CARGO_PKG_VERSION")))
        .build();
    ureq::Agent::new_with_config(config)
}

fn request_resource(
    agent: &ureq::Agent,
    identity: &TransferIdentity,
    stopped: &AtomicBool,
    configure: impl Fn(
        ureq::RequestBuilder<WithoutBody>,
        &Uri,
    ) -> io::Result<ureq::RequestBuilder<WithoutBody>>,
) -> io::Result<(Response<ureq::Body>, Uri)> {
    let mut uri = identity.location.uri()?.clone();
    let is_github = identity.provider == TransferCapability::GithubReleaseAsset;
    for redirects in 0..=MAX_REDIRECTS {
        check_stopped(stopped)?;
        let mut request = agent.get(uri.clone()).header("Accept-Encoding", "identity");
        if is_github && redirects == 0 {
            request = request
                .header("Accept", "application/octet-stream")
                .header("X-GitHub-Api-Version", "2022-11-28");
        }
        let response = configure(request, &uri)?
            .call()
            .map_err(|error| network_error(identity.provider, "transfer request", error))?;
        if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            return Ok((response, uri));
        }
        if identity.provider == TransferCapability::EdgeEmuZip {
            return Err(invalid_data(
                "EdgeEmu redirected the reviewed file. Review the source again.",
            ));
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
        uri = identity
            .location
            .redirect(&uri, location, identity.provider)?;
    }
    Err(invalid_data(format!(
        "{} transfer exceeded the redirect limit",
        provider_name(identity.provider)
    )))
}

fn can_refresh_resource(provider: TransferCapability) -> bool {
    matches!(
        provider,
        TransferCapability::GithubReleaseAsset | TransferCapability::CustomHttpsFile
    )
}

fn resume_resource(uri: &Uri) -> String {
    // ETags are scoped to a resource. Keep the exact URI identity without storing its query.
    hex::encode(Sha256::digest(uri.to_string()))
}

fn check_resume_resource(
    provider: TransferCapability,
    resource: &str,
    resume: Option<&ResumeState>,
) -> io::Result<()> {
    if resume.is_some_and(|state| state.resource_sha256 != resource) {
        return Err(restart_required(format!(
            "{} redirected to a different transfer resource",
            provider_name(provider)
        )));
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
    let expected_status = if offset == 0 { 200 } else { 206 };
    if status != expected_status {
        let message = format!("{name} returned HTTP {status} for the selected file");
        return Err(if offset != 0 && matches!(status, 200 | 416) {
            restart_required(message)
        } else {
            response_status_error(status, headers, message)
        });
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
        let message = format!("{name} response length disagrees with the listing");
        return Err(if offset == 0 {
            invalid_data(message)
        } else {
            restart_required(message)
        });
    }
    let etag = one_header(headers, "etag", provider)?.filter(|etag| is_strong_etag(etag));
    if prior_etag.is_some() && etag != prior_etag {
        return Err(restart_required(format!("{name} ETag changed")));
    }
    Ok(etag.map(str::to_owned))
}

pub(crate) fn response_status_error(
    status: u16,
    headers: &HeaderMap,
    message: String,
) -> io::Error {
    let asks_to_wait = headers.contains_key("retry-after");
    match status {
        429 => io::Error::new(io::ErrorKind::WouldBlock, retry_message(message, headers)),
        403 if asks_to_wait => {
            io::Error::new(io::ErrorKind::WouldBlock, retry_message(message, headers))
        }
        401 | 403 | 451 => io::Error::new(io::ErrorKind::PermissionDenied, message),
        404 | 410 => io::Error::new(io::ErrorKind::NotFound, message),
        408 | 500..=599 => io::Error::new(
            temporary_http_failure(status, asks_to_wait),
            retry_message(message, headers),
        ),
        _ => io::Error::other(message),
    }
}

fn edge_emu_changed() -> io::Error {
    invalid_data("The EdgeEmu file changed after review. Choose it again to save a new plan.")
}

fn retry_message(message: String, headers: &HeaderMap) -> String {
    if let Some(seconds) = headers
        .get("retry-after")
        .and_then(|value| value.to_str().ok()?.parse::<u64>().ok())
    {
        format!("{message}. Retry-After is {seconds} seconds.")
    } else {
        message
    }
}

fn temporary_http_failure(status: u16, asks_to_wait: bool) -> io::ErrorKind {
    if asks_to_wait {
        io::ErrorKind::WouldBlock
    } else if status == 408 {
        io::ErrorKind::TimedOut
    } else {
        io::ErrorKind::ConnectionAborted
    }
}

fn provider_name(provider: TransferCapability) -> &'static str {
    match provider {
        TransferCapability::InternetArchiveFile => "Internet Archive",
        TransferCapability::GithubReleaseAsset => "GitHub",
        TransferCapability::BitTorrentFile => "BitTorrent",
        TransferCapability::EdgeEmuZip => "EdgeEmu",
        TransferCapability::CustomHttpsFile => "Custom HTTPS manifest",
    }
}

pub(crate) fn one_header<'a>(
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

pub(crate) fn is_strong_etag(etag: &str) -> bool {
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
        TransferCapability::BitTorrentFile | TransferCapability::CustomHttpsFile => false,
        TransferCapability::EdgeEmuZip => {
            host == "edgeemu.net" && uri.path().starts_with("/download/") && uri.query().is_none()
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
            TransferCapability::BitTorrentFile => {
                "BitTorrent sources do not use HTTP transfer URLs"
            }
            TransferCapability::EdgeEmuZip => "EdgeEmu must use an exact HTTPS file at edgeemu.net",
            TransferCapability::CustomHttpsFile => "Custom HTTPS requires an approved local host",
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
    open_cache_entry(path, false)
}

fn open_cache_entry(path: &Path, append: bool) -> io::Result<Option<File>> {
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
    let mut options = fs::OpenOptions::new();
    options.read(true).append(append);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;

        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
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
        return Err(io::Error::other(format!(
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

fn unknown_checkpoint_owner() -> io::Error {
    io::Error::other("Transfer checkpoint ownership could not be confirmed for the reviewed file")
}

#[derive(Debug)]
struct RestartRequired(String);

impl fmt::Display for RestartRequired {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}. Review this row before restarting its partial download.",
            self.0
        )
    }
}

impl std::error::Error for RestartRequired {}

pub(crate) fn needs_restart(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|cause| cause.is::<RestartRequired>())
}

fn restart_required(reason: impl fmt::Display) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        RestartRequired(reason.to_string()),
    )
}

fn checkpoint_verification_error(error: io::Error) -> io::Error {
    if matches!(
        error.kind(),
        io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
    ) {
        restart_required(format!(
            "Partial transfer did not pass verification. {error}"
        ))
    } else {
        error
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github_releases::{GithubReleaseAsset, GithubReleaseScope};

    const ARCHIVE: TransferCapability = TransferCapability::InternetArchiveFile;
    const GITHUB: TransferCapability = TransferCapability::GithubReleaseAsset;

    #[test]
    fn cache_sha256_is_from_the_same_observation_as_the_provider_md5() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let source = archive_source("owned.bin");
        let identity = TransferIdentity::from_source(&source)?;
        let path = CachePaths::new(directory.path(), &identity.key).complete;
        fs::write(&path, b"abc")?;
        let proof = verify_completed_cache(&source, &path, &AtomicBool::new(false), |count| {
            assert_eq!(count, 3);
            fs::write(&path, b"xyz")
        })?;
        assert_eq!(proof, Some(Sha256::digest(b"abc").into()));
        assert_eq!(fs::read(path)?, b"xyz");
        Ok(())
    }

    fn restart_partial(source: &ProviderLocator, cache: &DirectoryAnchor) -> io::Result<()> {
        super::restart_partial(source, cache, review_checkpoint(source, cache)?)
    }

    #[test]
    fn bittorrent_cannot_discard_an_http_checkpoint() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let cache = DirectoryAnchor::open(directory.path())?;
        let archive = archive_source("selected.gb");
        checkpoint_fixture(&archive, &cache, b"partial")?;
        let paths = CachePaths::new(cache.path(), &TransferIdentity::from_source(&archive)?.key);
        let marker = fs::read(&paths.state)?;
        let torrent = ProviderLocator::BitTorrent(crate::torrent::TorrentFile {
            info_hash: "a".repeat(40),
            index: 0,
            path: "selected.gb".into(),
            size: 16,
        });

        let error = restart_partial(&torrent, &cache)
            .expect_err("BitTorrent retries must stay out of the HTTP checkpoint path");
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        assert!(error.to_string().contains("Retry row"));
        assert_eq!(fs::read(paths.partial)?, b"partial");
        assert_eq!(fs::read(paths.state)?, marker);
        Ok(())
    }

    #[test]
    fn a_later_interruption_extends_only_the_original_confirmed_checkpoint() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let cache = DirectoryAnchor::open(directory.path())?;
        let source = archive_source("selected.gb");
        let identity = TransferIdentity::from_source(&source)?;
        let paths = CachePaths::new(cache.path(), &identity.key);
        checkpoint_fixture(&source, &cache, b"a")?;
        let original = Handle::from_file(open_existing_file(&paths.partial)?.unwrap())?;
        let (state, marker) = read_resume(&paths.state, &identity.key)?.unwrap();
        let review = review_checkpoint(&source, &cache)?;
        let mut staged = NamedTempFile::new_in(cache.path())?;
        staged.write_all(b"ab")?;

        save_checkpoint(
            Payload {
                output: staged,
                bytes: 2,
            },
            &paths,
            &state,
            Some(&marker),
            Some(&original),
            &cache,
            1,
        )?;
        assert_eq!(fs::read(&paths.partial)?, b"ab");
        let error = super::restart_partial(&source, &cache, review).unwrap_err();
        assert!(needs_restart(&error));
        assert_eq!(
            error.to_string(),
            "The partial transfer changed. Review this row before restarting its partial download."
        );
        assert_eq!(fs::read(&paths.partial)?, b"ab");
        Ok(())
    }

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
            None,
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
            None,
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
        assert!(needs_restart(&error));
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
        check_resume_resource(ARCHIVE, &resume_resource(&original), Some(&state))?;
        let error =
            check_resume_resource(ARCHIVE, &resume_resource(&moved), Some(&state)).unwrap_err();
        assert!(needs_restart(&error));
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
            resource_sha256: resume_resource(identity.location.uri()?),
        };
        let marker = serde_json::to_vec(&state).map_err(io::Error::other)?;
        fs::write(&paths.state, &marker)?;

        let error = fetch(
            &source,
            &directory,
            &AtomicBool::new(false),
            None,
            || Ok(()),
            &mut |_, _| Ok(()),
        )
        .unwrap_err();
        assert!(needs_restart(&error));
        assert_eq!(fs::read(&paths.partial)?, b"bad");
        assert_eq!(fs::read(&paths.state)?, marker);
        assert!(!paths.complete.exists());

        restart_partial(&source, &directory)?;
        assert!(!paths.partial.exists());
        assert!(!paths.state.exists());
        Ok(())
    }

    fn archive_source(file_path: &str) -> ProviderLocator {
        ProviderLocator::InternetArchive {
            item_id: "example".into(),
            file_path: file_path.into(),
            file_size: Some(3),
            file_md5: Some("900150983cd24fb0d6963f7d28e17f72".into()),
        }
    }

    #[test]
    fn restarting_owned_invalid_state_preserves_the_rest_of_the_workspace() -> io::Result<()> {
        let workspace = tempfile::tempdir()?;
        let cache_path = workspace.path().join("downloads");
        fs::create_dir(&cache_path)?;
        let cache = DirectoryAnchor::open(&cache_path)?;
        let verified = workspace.path().join("verified.gb");
        fs::write(&verified, b"verified output")?;
        let source = archive_source("selected.gb");
        let identity = TransferIdentity::from_source(&source)?;
        let paths = CachePaths::new(cache.path(), &identity.key);
        let other = archive_source("other.gb");
        let other_paths =
            CachePaths::new(cache.path(), &TransferIdentity::from_source(&other)?.key);
        checkpoint_fixture(&other, &cache, b"a")?;
        cache_fixture(&other, &cache, b"abc")?;
        let other_marker = fs::read(&other_paths.state)?;

        let invalid_markers = [
            (
                "weak ETag",
                serde_json::json!({
                    "key": identity.key,
                    "etag": "W/\"revision\"",
                    "resource_sha256": resume_resource(identity.location.uri()?),
                }),
            ),
            (
                "missing validators",
                serde_json::json!({"key": identity.key}),
            ),
        ];
        for (name, marker) in invalid_markers {
            if paths.complete.exists() {
                fs::remove_file(&paths.complete)?;
            }
            fs::write(&paths.partial, b"ab")?;
            fs::write(&paths.state, marker.to_string())?;
            let error = fetch(
                &source,
                &cache,
                &AtomicBool::new(false),
                None,
                || panic!("An invalid marker must be detected before requesting bytes"),
                &mut |_, _| Ok(()),
            )
            .unwrap_err();
            assert!(needs_restart(&error), "{name}: {error}");

            cache_fixture(&source, &cache, b"abc")?;
            restart_partial(&source, &cache)?;
            assert!(!paths.partial.exists(), "{name}");
            assert!(!paths.state.exists(), "{name}");
            assert_eq!(fs::read(&paths.complete)?, b"abc", "{name}");
            assert_eq!(fs::read(&other_paths.partial)?, b"a", "{name}");
            assert_eq!(fs::read(&other_paths.state)?, other_marker, "{name}");
            assert_eq!(fs::read(&other_paths.complete)?, b"abc", "{name}");
            assert_eq!(fs::read(&verified)?, b"verified output", "{name}");
        }
        Ok(())
    }

    #[test]
    fn restart_refuses_a_checkpoint_whose_locator_key_cannot_be_proved() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let cache = DirectoryAnchor::open(directory.path())?;
        let source = archive_source("selected.gb");
        let identity = TransferIdentity::from_source(&source)?;
        let paths = CachePaths::new(cache.path(), &identity.key);
        fs::write(&paths.partial, b"unknown payload")?;
        assert!(restart_partial(&source, &cache).is_err());
        assert_eq!(fs::read(&paths.partial)?, b"unknown payload");

        let markers = [
            ("wrong key", r#"{"key":"different"}"#.to_owned()),
            (
                "damaged JSON",
                format!(r#"{{"key":"{}","etag":"#, identity.key),
            ),
            ("wrong shape", format!(r#"["{}"]"#, identity.key)),
            (
                "duplicate key",
                format!(r#"{{"key":"different","key":"{}"}}"#, identity.key),
            ),
        ];
        for (name, marker) in markers {
            fs::write(&paths.state, &marker)?;
            let error = restart_partial(&source, &cache).unwrap_err();
            assert!(!needs_restart(&error), "{name}: {error}");
            assert_eq!(fs::read(&paths.partial)?, b"unknown payload", "{name}");
            assert_eq!(fs::read_to_string(&paths.state)?, marker, "{name}");
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn restart_rejects_redirected_cache_and_linked_checkpoint_entries() -> io::Result<()> {
        use std::os::unix::fs::symlink;

        let workspace = tempfile::tempdir()?;
        let cache_path = workspace.path().join("downloads");
        fs::create_dir(&cache_path)?;
        let cache = DirectoryAnchor::open(&cache_path)?;
        let source = archive_source("selected.gb");
        let paths = CachePaths::new(cache.path(), &TransferIdentity::from_source(&source)?.key);
        checkpoint_fixture(&source, &cache, b"ab")?;
        let other_marker = workspace.path().join("marker.json");
        fs::rename(&paths.state, &other_marker)?;
        symlink(&other_marker, &paths.state)?;
        assert!(restart_partial(&source, &cache).is_err());
        assert!(fs::symlink_metadata(&paths.state)?.is_symlink());
        assert_eq!(fs::read(&paths.partial)?, b"ab");
        fs::remove_file(&paths.state)?;
        fs::hard_link(&other_marker, &paths.state)?;
        assert!(restart_partial(&source, &cache).is_err());
        assert_eq!(fs::read(&paths.partial)?, b"ab");
        assert_eq!(fs::read(&paths.state)?, fs::read(&other_marker)?);
        fs::remove_file(&paths.state)?;
        fs::rename(&other_marker, &paths.state)?;

        let moved = workspace.path().join("old-downloads");
        fs::rename(&cache_path, &moved)?;
        fs::create_dir(&cache_path)?;
        fs::copy(moved.join(paths.state.file_name().unwrap()), &paths.state)?;
        fs::write(&paths.partial, b"different payload")?;
        assert!(restart_partial(&source, &cache).is_err());
        assert_eq!(fs::read(&paths.partial)?, b"different payload");
        assert_eq!(
            fs::read(moved.join(paths.partial.file_name().unwrap()))?,
            b"ab"
        );
        Ok(())
    }

    #[test]
    fn failed_http_requests_do_not_invalidate_a_resumable_prefix() {
        use io::ErrorKind;

        for (status, retry_after, expected) in [
            (404, None, ErrorKind::NotFound),
            (403, None, ErrorKind::PermissionDenied),
            (403, Some("20"), ErrorKind::WouldBlock),
            (429, Some("20"), ErrorKind::WouldBlock),
            (408, None, ErrorKind::TimedOut),
            (503, None, ErrorKind::ConnectionAborted),
            (503, Some("20"), ErrorKind::WouldBlock),
        ] {
            let mut headers = HeaderMap::new();
            if let Some(seconds) = retry_after {
                headers.insert("retry-after", seconds.parse().unwrap());
            }
            let error = validate_response(ARCHIVE, status, &headers, 10, 4, Some("\"revision\""))
                .unwrap_err();
            assert_eq!(error.kind(), expected, "HTTP {status}: {error}");
            assert!(!needs_restart(&error), "HTTP {status}: {error}");
            if retry_after.is_some() {
                assert!(
                    error.to_string().contains("20 seconds"),
                    "HTTP {status}: {error}"
                );
            }
        }
    }

    #[test]
    fn network_errors_report_retryable_kinds_without_url_details() {
        let timeout = network_error(
            ARCHIVE,
            "transfer request",
            ureq::Error::Timeout(ureq::Timeout::RecvResponse),
        );
        assert_eq!(timeout.kind(), io::ErrorKind::TimedOut);
        let signature = "https://release-assets.githubusercontent.com/file?signature=temporary";
        let inner = io::Error::new(io::ErrorKind::UnexpectedEof, signature);
        let mut reader = TransferReader {
            body: ErrorReader(inner),
            provider: GITHUB,
        };
        struct ErrorReader(io::Error);
        impl Read for ErrorReader {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::new(self.0.kind(), self.0.to_string()))
            }
        }
        let disconnected = reader.read(&mut [0]).unwrap_err();
        assert_eq!(disconnected.kind(), io::ErrorKind::UnexpectedEof);
        assert!(!disconnected.to_string().contains("signature"));
        assert!(!format!("{disconnected:?}").contains("temporary"));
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
            None,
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
            None,
            || panic!("A digest-backed cache is verified before the network"),
            &mut |_, _| Ok(()),
        )
        .unwrap_err();
        assert!(error.to_string().contains("Transfer SHA-256 disagrees"));
        assert!(!needs_restart(&error));

        cache_fixture(&source, &directory, b"abc")?;
        let mut verified = fetch(
            &source,
            &directory,
            &stopped,
            None,
            || panic!("A verified digest-backed cache can be used directly"),
            &mut |_, _| Ok(()),
        )?;
        let mut bytes = Vec::new();
        verified.read_to_end(&mut bytes)?;
        assert_eq!(bytes, b"abc");
        Ok(())
    }

    #[test]
    fn manifest_requires_local_authorization_and_exact_cached_bytes() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let cache = DirectoryAnchor::open(directory.path())?;
        let stopped = AtomicBool::new(false);
        let asset = manifest_asset();
        let source = ProviderLocator::HttpsManifest(asset.clone());
        cache_fixture(&source, &cache, b"abc")?;

        let error = fetch(
            &source,
            &cache,
            &stopped,
            None,
            || panic!("An imported locator cannot authorize a request"),
            &mut |_, _| Ok(()),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);

        let scope = manifest_scope_fixture(directory.path(), &asset)?;
        let authorized = ManifestTarget::resolve(&scope, &asset)?;
        let mut completed = fetch(
            &source,
            &cache,
            &stopped,
            Some(authorized),
            || panic!("An authorized and verified cache can be used directly"),
            &mut |_, _| Ok(()),
        )?;
        let mut bytes = Vec::new();
        completed.read_to_end(&mut bytes)?;
        assert_eq!(bytes, b"abc");

        cache_fixture(&source, &cache, b"bad")?;
        let error = fetch(
            &source,
            &cache,
            &stopped,
            Some(ManifestTarget::resolve(&scope, &asset)?),
            || panic!("The verified cache is checked before requesting bytes"),
            &mut |_, _| Ok(()),
        )
        .unwrap_err();
        assert!(error.to_string().contains("Transfer SHA-256 disagrees"));
        Ok(())
    }

    #[test]
    fn manifest_redirects_gate_each_destination_and_keep_secrets_out_of_state() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let asset = manifest_asset();
        let source = ProviderLocator::HttpsManifest(asset.clone());
        let scope = manifest_scope_fixture(directory.path(), &asset)?;
        let identity = TransferIdentity::from_source(&source)?
            .with_manifest(Some(ManifestTarget::resolve(&scope, &asset)?))?;
        let initial = identity.location.uri()?;
        let current =
            identity
                .location
                .redirect(initial, "../file?sig=renewed", identity.provider)?;
        assert_eq!(current.host(), Some("assets.example"));
        let mirror =
            identity
                .location
                .redirect(&current, "//mirror.example/file", identity.provider)?;
        assert_eq!(mirror.host(), Some("mirror.example"));
        for target in [
            "http://mirror.example/file?sig=renewed",
            "https://unapproved.example/file?sig=renewed",
            "https://account@mirror.example/file?sig=renewed",
        ] {
            let error = identity
                .location
                .redirect(&current, target, identity.provider)
                .unwrap_err();
            assert!(!error.to_string().contains("sig=renewed"));
        }
        let state = ResumeState {
            key: identity.key,
            etag: "\"revision\"".into(),
            resource_sha256: resume_resource(initial),
        };
        assert_ne!(state.resource_sha256, resume_resource(&current));
        let marker = serde_json::to_string(&state).map_err(io::Error::other)?;
        assert!(!marker.contains("sig="));
        assert!(!marker.contains("assets.example"));
        Ok(())
    }

    #[test]
    fn renewed_link_only_replaces_a_checkpoint_with_recoverable_bytes() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let cache = DirectoryAnchor::open(directory.path())?;
        let stopped = AtomicBool::new(false);
        let asset = manifest_asset();
        let scope = manifest_scope_fixture(directory.path(), &asset)?;
        let source = ProviderLocator::HttpsManifest(asset.clone());
        let original = TransferIdentity::from_source(&source)?;
        let paths = CachePaths::new(cache.path(), &original.key);
        fs::write(&paths.partial, b"ab")?;
        let old_uri = "https://assets.example/previous?sig=expired"
            .parse()
            .unwrap();
        let marker = ResumeState {
            key: original.key,
            etag: "\"previous\"".into(),
            resource_sha256: resume_resource(&old_uri),
        };
        serde_json::to_writer(File::create(&paths.state)?, &marker).map_err(io::Error::other)?;
        let original_marker = fs::read(&paths.state)?;

        let refreshed = || {
            TransferIdentity::from_source(&source)?
                .with_manifest(Some(ManifestTarget::resolve(&scope, &asset)?))
        };
        let renewed = |bytes: &[u8]| {
            let response = Response::builder()
                .status(200)
                .header("content-length", "3")
                .header("etag", "\"renewed\"")
                .body(ureq::Body::builder().data(bytes))
                .map_err(io::Error::other)?;
            Ok((response, refreshed()?.location.uri()?.clone()))
        };
        for bytes in [b"".as_slice(), b"bad"] {
            let result = fetch_file(
                refreshed()?,
                &cache,
                &stopped,
                || Ok(()),
                &mut |_, _| Ok(()),
                |_, offset, state, _| {
                    assert_eq!(offset, 2);
                    assert!(state.is_some());
                    renewed(bytes)
                },
            );
            assert!(result.is_err());
            assert_eq!(fs::read(&paths.partial)?, b"ab");
            assert_eq!(fs::read(&paths.state)?, original_marker);
            assert!(!paths.complete.exists());
        }

        let error = fetch_file(
            refreshed()?,
            &cache,
            &stopped,
            || Ok(()),
            &mut |_, _| Ok(()),
            |_, _, _, _| renewed(b"a"),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(fs::read(&paths.partial)?, b"a");
        let next = refreshed()?;
        let new_uri = next.location.uri()?.clone();
        let mut verified = fetch_file(
            next,
            &cache,
            &stopped,
            || Ok(()),
            &mut |_, _| Ok(()),
            |_, offset, state, _| {
                assert_eq!(offset, 1);
                let state = state.expect("renewed checkpoint marker");
                assert_eq!(state.etag, "\"renewed\"");
                assert_eq!(state.resource_sha256, resume_resource(&new_uri));
                let response = Response::builder()
                    .status(206)
                    .header("content-length", "2")
                    .header("content-range", "bytes 1-2/3")
                    .header("etag", "\"renewed\"")
                    .body(ureq::Body::builder().data(b"bc".as_slice()))
                    .map_err(io::Error::other)?;
                Ok((response, new_uri))
            },
        )?;
        let mut bytes = Vec::new();
        verified.read_to_end(&mut bytes)?;
        assert_eq!(bytes, b"abc");
        assert!(!paths.partial.exists());
        assert!(!paths.state.exists());
        Ok(())
    }

    fn manifest_asset() -> HttpsManifestAsset {
        HttpsManifestAsset {
            manifest_id: "public-fixtures".into(),
            asset_id: "sample".into(),
            name: "sample.gb".into(),
            size: 3,
            sha256: hex::encode(Sha256::digest(b"abc")),
        }
    }

    fn manifest_scope_fixture(
        path: &Path,
        asset: &HttpsManifestAsset,
    ) -> io::Result<HttpsManifestScope> {
        let scope = HttpsManifestScope {
            id: asset.manifest_id.clone(),
            path: path.join("manifest.json"),
            hosts: vec!["assets.example".into(), "mirror.example".into()],
        };
        let manifest = serde_json::json!({
            "schema_version": 1,
            "id": scope.id,
            "files": [{
                "id": asset.asset_id,
                "name": asset.name,
                "size": asset.size,
                "sha256": asset.sha256,
                "url": "https://assets.example/samples/file?sig=current",
            }],
        });
        fs::write(&scope.path, manifest.to_string())?;
        Ok(scope)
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
