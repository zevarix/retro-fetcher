//! File-scoped BitTorrent transport. The queue owns authorization and DAT verification.

use std::fs::File;
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use librqbit::api::TorrentIdOrHash;
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, DhtSessionConfig, ListOnlyResponse, Magnet,
    Session, SessionOptions,
};
use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;
use tokio_util::bytes::Bytes;
use url::Url;

use crate::directory::DirectoryAnchor;
use crate::download::portable_relative_path;

pub(crate) mod batch_download;
mod cache_lease;
pub(crate) mod catalog_batch;
pub(crate) use cache_lease::CacheReadGuard;
pub use cache_lease::TorrentCacheLease;
pub(crate) mod diagnostics;
mod piece_coverage;
mod piece_review;
pub(crate) mod seed;
pub(crate) mod seed_jobs;
mod seed_storage;
pub(crate) mod sharing_service;
mod storage;
pub(crate) use storage::located_member;

const MAX_MAGNET_BYTES: usize = 16 * 1024;
const MAX_METADATA_BYTES: usize = 32 * 1024 * 1024;
const MAX_TORRENT_FILES: usize = 100_000;
const MAX_SEED_MEMBERS: usize = 8_192;
pub(crate) const MAX_PIECE_BYTES: u32 = 32 * 1024 * 1024;
const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(100);
const METADATA_TIMEOUT: Duration = Duration::from_secs(60);
const TRANSFER_IDLE_TIMEOUT: Duration = Duration::from_secs(120);
const PEER_LIMIT: usize = 16;

#[derive(Clone, Debug, Eq, Hash, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TorrentFile {
    pub info_hash: String,
    pub index: usize,
    pub path: String,
    pub size: u64,
}

impl TorrentFile {
    pub(crate) fn validate(&self) -> io::Result<()> {
        if self.info_hash.len() != 40
            || !self
                .info_hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(invalid("Expected a lowercase BitTorrent v1 info hash"));
        }
        if self.index >= MAX_TORRENT_FILES || portable_relative_path(&self.path).is_none() {
            return Err(invalid("Invalid torrent file path or index"));
        }
        if self.size == 0 || self.size > MAX_FILE_BYTES {
            return Err(invalid("Choose a nonempty torrent file of at most 8 GiB"));
        }
        Ok(())
    }
}

pub(crate) fn inspect(
    magnet: &str,
    index: Option<usize>,
    stopped: &AtomicBool,
) -> io::Result<TorrentFile> {
    let (hash, index) = reviewed_selection(magnet, index)?;
    inspect_listing(&hash, stopped, |listing| selected_file(&listing, index))
}

pub(crate) fn inspect_path(
    magnet: &str,
    path: &str,
    stopped: &AtomicBool,
) -> io::Result<TorrentFile> {
    let (hash, hint) = magnet_selection(magnet)?;
    if hint.is_some() || portable_relative_path(path).is_none() {
        return Err(invalid("Choose an exact portable torrent member path"));
    }
    inspect_listing(&hash, stopped, |listing| {
        selected_file_by_path(&listing, path)
    })
}

fn inspect_listing<T>(
    hash: &str,
    stopped: &AtomicBool,
    select: impl FnOnce(ListOnlyResponse) -> io::Result<T>,
) -> io::Result<T> {
    check_stopped(stopped)?;
    let directory = tempfile::tempdir()?;
    runtime()?.block_on(async {
        let session = start_session(directory.path(), Some(ephemeral_dht_config())).await?;
        let result = resolve(&session, hash, &[], stopped).await.and_then(select);
        session.stop().await;
        result
    })
}

pub(crate) fn owned_cache_member(cache: &Path, source: &TorrentFile) -> io::Result<Option<File>> {
    let cache = DirectoryAnchor::open(cache)?;
    storage::verify_cache_owner(&cache, source)?;
    match storage::open_owned_member(&cache, source) {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}
pub(crate) fn sharing_cache_references(
    root: &Path,
) -> io::Result<std::collections::BTreeSet<String>> {
    seed_jobs::cache_references(root).map_err(io::Error::other)
}

pub(crate) struct VerifiedTorrentMember {
    pub(crate) file: File,
    pub(crate) verification: TorrentMemberVerification,
    pub(crate) metainfo: Option<Bytes>,
}

/// Records the geometry of a verified torrent payload. Sharing still requires
/// local approval and rechecking every piece against current torrent metadata.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TorrentMemberVerification {
    member_offset: u64,
    piece_length: u64,
    torrent_size: u64,
    first_complete_piece: u64,
    complete_piece_count: u64,
}

impl TorrentMemberVerification {
    fn from_range(member: &std::ops::Range<u64>, piece_length: u64, torrent_size: u64) -> Self {
        let first = member.start.div_ceil(piece_length);
        // Only the actual last piece can be shorter than the nominal length.
        let end = if member.end == torrent_size {
            member.end.div_ceil(piece_length)
        } else {
            member.end / piece_length
        };
        Self {
            member_offset: member.start,
            piece_length,
            torrent_size,
            first_complete_piece: first,
            complete_piece_count: end.saturating_sub(first),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct DownloadMember<'a> {
    pub(crate) file: &'a TorrentFile,
    /// Includes the selected file. None keeps a legacy single-file review.
    pub(crate) reviewed_members: Option<&'a [&'a TorrentFile]>,
}

/// State reported by the BitTorrent adapter for the current approved member.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TorrentDownloadStatus {
    FindingMetadata,
    CheckingFiles,
    Receiving {
        connected: u32,
        seeders: u32,
        connecting: u32,
        waiting_for_pieces: bool,
    },
}

pub(crate) enum TransferUpdate {
    Bytes(u64, u64),
    TorrentPayload(u64),
    Torrent(TorrentDownloadStatus),
}

/// Run-local engine and metadata for the most recently used parent torrent.
/// Staging and verification remain scoped to the approved member.
#[derive(Default)]
pub(crate) struct DownloadSession {
    engine: Option<DownloadEngine>,
}

struct DownloadEngine {
    runtime: tokio::runtime::Runtime,
    session: Arc<Session>,
    listing: Option<ListOnlyResponse>,
}

impl Drop for DownloadEngine {
    fn drop(&mut self) {
        self.runtime.block_on(self.session.stop());
    }
}

impl DownloadSession {
    pub(crate) fn fetch(
        &mut self,
        member: DownloadMember<'_>,
        cache: &DirectoryAnchor,
        stopped: &AtomicBool,
        progress: &mut impl FnMut(TransferUpdate) -> io::Result<()>,
        capture_metainfo: bool,
    ) -> io::Result<VerifiedTorrentMember> {
        #[cfg(test)]
        if let Some(result) = tests::fetch_from_loopback_fixture(
            self,
            member,
            cache,
            stopped,
            progress,
            capture_metainfo,
        ) {
            return result;
        }
        self.fetch_with_discovery(member, cache, stopped, progress, capture_metainfo, None)
    }

    fn fetch_with_discovery(
        &mut self,
        member: DownloadMember<'_>,
        cache: &DirectoryAnchor,
        stopped: &AtomicBool,
        progress: &mut impl FnMut(TransferUpdate) -> io::Result<()>,
        capture_metainfo: bool,
        peers: Option<&[SocketAddr]>,
    ) -> io::Result<VerifiedTorrentMember> {
        member.file.validate()?;
        check_stopped(stopped)?;
        cache.verify_current()?;
        let needs_listing = self.engine.as_ref().is_none_or(|engine| {
            engine
                .listing
                .as_ref()
                .is_none_or(|listing| listing.info_hash.as_string() != member.file.info_hash)
        });
        if needs_listing {
            progress(TransferUpdate::Torrent(
                TorrentDownloadStatus::FindingMetadata,
            ))?;
        }
        let engine = match &mut self.engine {
            Some(engine) => engine,
            slot @ None => {
                let runtime = runtime()?;
                let dht = peers.is_none().then(ephemeral_dht_config);
                let session = runtime.block_on(start_session(cache.path(), dht))?;
                slot.insert(DownloadEngine {
                    runtime,
                    session,
                    listing: None,
                })
            }
        };
        engine.runtime.block_on(async {
            if needs_listing {
                engine.listing = None;
                engine.listing = Some(
                    resolve(
                        &engine.session,
                        &member.file.info_hash,
                        peers.unwrap_or_default(),
                        stopped,
                    )
                    .await?,
                );
            }
            let listing = engine
                .listing
                .as_ref()
                .ok_or_else(|| invalid("Missing torrent metadata"))?;
            let result = transfer_member(
                &engine.session,
                member,
                cache,
                stopped,
                progress,
                listing,
                capture_metainfo,
            )
            .await;
            // Re-resolve on the next row after a transfer timeout, so saved
            // metadata and discovery hints never pin the run to stale peers.
            if result
                .as_ref()
                .is_err_and(|error| error.kind() == io::ErrorKind::TimedOut)
            {
                engine.listing = None;
            }
            result
        })
    }
}

async fn transfer_member(
    session: &Arc<Session>,
    member: DownloadMember<'_>,
    cache: &DirectoryAnchor,
    stopped: &AtomicBool,
    progress: &mut impl FnMut(TransferUpdate) -> io::Result<()>,
    listing: &ListOnlyResponse,
    capture_metainfo: bool,
) -> io::Result<VerifiedTorrentMember> {
    let file = member.file;
    progress(TransferUpdate::Torrent(
        TorrentDownloadStatus::CheckingFiles,
    ))?;
    if let Some(reviewed) = member.reviewed_members {
        let other_members: Vec<_> = reviewed
            .iter()
            .copied()
            .filter(|other| *other != file)
            .collect();
        // Check the current metadata before opening partial files or permitting
        // the engine to fetch payload. Companions only cover this file's pieces.
        piece_review::PieceReview::new(listing)?.verify(file, &other_members)?;
    } else if selected_file(listing, file.index)? != *file {
        return Err(invalid("Torrent metadata does not match the reviewed file"));
    }
    check_stopped(stopped)?;
    let (staging, factory) = storage::Staging::open(cache, file, listing)?;
    let options = AddTorrentOptions {
        only_files: Some(vec![file.index]),
        initial_peers: Some(
            listing
                .seen_peers
                .iter()
                .copied()
                .take(PEER_LIMIT)
                .collect(),
        ),
        storage_factory: Some(factory),
        paused: true,
        disable_trackers: true,
        ..AddTorrentOptions::default()
    };
    check_stopped(stopped)?;
    let metainfo = capture_metainfo.then(|| listing.torrent_bytes.clone());
    // DownloadSession runs one member at a time. Its payload counter survives
    // detachment, unlike the live job, and excludes rechecked staging data.
    let baseline = session.stats_snapshot().counters.fetched_bytes;
    let fetched = || {
        session
            .stats_snapshot()
            .counters
            .fetched_bytes
            .saturating_sub(baseline)
    };
    let mut last_payload = 0;
    let result = async {
        let session_handle = session.clone();
        let torrent_bytes = listing.torrent_bytes.clone();
        let mut add = tokio::spawn(async move {
            session_handle
                .add_torrent(AddTorrent::from_bytes(torrent_bytes), Some(options))
                .await
        });
        let response = wait_task(&mut add, METADATA_TIMEOUT, stopped)
            .await
            .map_err(|error| timeout_context(error, "Timed out preparing the torrent transfer."))?
            .map_err(|error| {
                io::Error::other(format!("Could not prepare the torrent. {error:#}"))
            })?;
        let AddTorrentResponse::Added(_, job) = response else {
            return Err(invalid(
                "The BitTorrent engine did not prepare a new transfer",
            ));
        };
        wait_until(job.wait_until_initialized(), TRANSFER_IDLE_TIMEOUT, stopped)
            .await
            .map_err(|error| {
                timeout_context(error, "Timed out checking the existing torrent data.")
            })?
            .map_err(|error| {
                io::Error::other(format!("Could not check torrent staging. {error:#}"))
            })?;
        let resumed = job.stats();
        progress(TransferUpdate::TorrentPayload(0))?;
        progress(TransferUpdate::Bytes(
            resumed.progress_bytes.min(file.size),
            file.size,
        ))?;
        check_stopped(stopped)?;
        if !resumed.finished {
            session.unpause(&job).await.map_err(io::Error::other)?;
            let mut last_progress = resumed.progress_bytes;
            let mut last_piece = Instant::now();
            let mut previous_status = None;
            loop {
                check_stopped(stopped)?;
                let stats = job.stats();
                let received = fetched();
                if received > last_payload {
                    progress(TransferUpdate::TorrentPayload(received))?;
                    last_payload = received;
                }
                if let Some(error) = stats.error {
                    return Err(io::Error::other(format!(
                        "Torrent transfer failed. {error}"
                    )));
                }
                if stats.finished {
                    progress(TransferUpdate::Bytes(file.size, file.size))?;
                    break;
                }
                if stats.progress_bytes > last_progress {
                    last_progress = stats.progress_bytes;
                    last_piece = Instant::now();
                    progress(TransferUpdate::Bytes(
                        last_progress.min(file.size),
                        file.size,
                    ))?;
                }
                if let Some(live) = stats.live {
                    let peers = live.snapshot.peer_stats;
                    let status = TorrentDownloadStatus::Receiving {
                        connected: peers.live,
                        seeders: peers.live_seeders,
                        connecting: peers.connecting,
                        waiting_for_pieces: last_piece.elapsed() >= Duration::from_secs(3),
                    };
                    if previous_status != Some(status) {
                        progress(TransferUpdate::Torrent(status))?;
                        previous_status = Some(status);
                    }
                }
                if last_piece.elapsed() >= TRANSFER_IDLE_TIMEOUT {
                    return Err(timed_out(
                        "No torrent pieces arrived. Retry when peers are available.",
                    ));
                }
                tokio::time::sleep(POLL_INTERVAL).await;
            }
        }
        check_stopped(stopped)
    }
    .await;
    // The engine indexes jobs by info hash. Detach even after cancellation
    // during add, then fence off late storage accesses before returning.
    let id = TorrentIdOrHash::Hash(listing.info_hash);
    let detach = if session.get(id).is_some() {
        session.delete(id, false).await.map_err(io::Error::other)
    } else {
        Ok(())
    };
    staging.sync()?;
    detach?;
    // Stop or failure may interrupt polling before the final observation.
    let received = fetched();
    let observation = if received > last_payload {
        progress(TransferUpdate::TorrentPayload(received))
    } else {
        Ok(())
    };
    result.and(observation)?;
    check_stopped(stopped)?;
    staging.verified_member(file.size, metainfo)
}

pub(crate) fn reviewed_selection(
    magnet: &str,
    explicit: Option<usize>,
) -> io::Result<(String, usize)> {
    let (hash, hinted_index) = magnet_selection(magnet)?;
    if let (Some(explicit), Some(hint)) = (explicit, hinted_index)
        && explicit != hint
    {
        return Err(invalid(
            "The requested index disagrees with the magnet file selection",
        ));
    }
    let index = explicit
        .or(hinted_index)
        .filter(|&index| index < MAX_TORRENT_FILES)
        .ok_or_else(|| invalid("Choose one valid torrent file index"))?;
    Ok((hash, index))
}

pub(crate) fn magnet_selection(magnet: &str) -> io::Result<(String, Option<usize>)> {
    if magnet.len() > MAX_MAGNET_BYTES || !magnet.starts_with("magnet:?") {
        return Err(invalid("Expected a magnet link of at most 16 KiB"));
    }
    let url = Url::parse(magnet).map_err(|_| invalid("Invalid magnet link"))?;
    let mut hash = None;
    let mut hinted_index = None;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "xt" => {
                if let Some(value) = value.strip_prefix("urn:btih:") {
                    if hash.is_some()
                        || !matches!(value.len(), 32 | 40)
                        || !value.bytes().all(|byte| byte.is_ascii_alphanumeric())
                    {
                        return Err(invalid("Expected one unambiguous v1 info hash"));
                    }
                    hash = Magnet::parse(&format!("magnet:?xt=urn:btih:{value}"))
                        .ok()
                        .and_then(|parsed| parsed.as_id20())
                        .map(|id| id.as_string());
                    if hash.is_none() {
                        return Err(invalid("Invalid BitTorrent v1 info hash"));
                    }
                }
            }
            "so" => {
                if hinted_index.is_some() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                    return Err(invalid("The magnet must select exactly one file index"));
                }
                // Do not give the engine an untrusted BEP 53 range to expand.
                hinted_index = Some(
                    value
                        .parse::<usize>()
                        .map_err(|_| invalid("Invalid magnet file index"))?,
                );
            }
            _ => {}
        }
    }
    let hash = hash.ok_or_else(|| invalid("BitTorrent v2-only magnets are not supported"))?;
    if hinted_index.is_some_and(|index| index >= MAX_TORRENT_FILES) {
        return Err(invalid("Choose one valid torrent file index"));
    }
    Ok((hash, hinted_index))
}

async fn resolve(
    session: &Arc<Session>,
    hash: &str,
    peers: &[SocketAddr],
    stopped: &AtomicBool,
) -> io::Result<ListOnlyResponse> {
    resolve_with_timeout(session, hash, peers, stopped, METADATA_TIMEOUT).await
}

async fn resolve_with_timeout(
    session: &Arc<Session>,
    hash: &str,
    peers: &[SocketAddr],
    stopped: &AtomicBool,
    timeout: Duration,
) -> io::Result<ListOnlyResponse> {
    check_stopped(stopped)?;
    let magnet = format!("magnet:?xt=urn:btih:{hash}");
    let options = AddTorrentOptions {
        list_only: true,
        initial_peers: Some(peers.to_vec()),
        disable_trackers: true,
        ..AddTorrentOptions::default()
    };
    let session = session.clone();
    // A panic in the third-party metadata parser must not take down the caller.
    let mut task = tokio::spawn(async move {
        session
            .add_torrent(AddTorrent::from_url(magnet), Some(options))
            .await
    });
    match wait_task(&mut task, timeout, stopped)
        .await
        .map_err(|error| {
            timeout_context(error, "Timed out waiting for torrent metadata from peers.")
        })? {
        Ok(AddTorrentResponse::ListOnly(listing)) if listing.info_hash.as_string() == hash => {
            if listing.torrent_bytes.len() > MAX_METADATA_BYTES
                || listing.info.info().piece_length > MAX_PIECE_BYTES
                || listing.info.iter_file_details().count() > MAX_TORRENT_FILES
            {
                return Err(invalid("Torrent metadata exceeds the supported limits"));
            }
            Ok(listing)
        }
        Ok(_) => Err(invalid(
            "Torrent metadata did not confirm the reviewed info hash",
        )),
        Err(error) => Err(timed_out(format!(
            "Could not resolve torrent metadata from peers. {error:#}"
        ))),
    }
}

fn timeout_context(error: io::Error, message: &'static str) -> io::Error {
    if error.kind() == io::ErrorKind::TimedOut {
        timed_out(message)
    } else {
        error
    }
}

pub(crate) fn reopen_cache_member(
    cache: &DirectoryAnchor,
    source: &TorrentFile,
) -> io::Result<File> {
    // Publication recovery may encounter an interrupted repair. The caller
    // decides whether this owned, size-bounded checkpoint is complete enough.
    storage::open_owned_member(cache, source)
}

fn selected_file(listing: &ListOnlyResponse, index: usize) -> io::Result<TorrentFile> {
    let details = listing
        .info
        .iter_file_details()
        .nth(index)
        .ok_or_else(|| invalid("The magnet file index is missing from the torrent"))?;
    torrent_member(listing.info_hash.as_string(), index, details)
}

fn torrent_member(
    info_hash: String,
    index: usize,
    details: librqbit::FileDetails<'_, impl AsRef<[u8]>>,
) -> io::Result<TorrentFile> {
    if details.attrs().padding || details.attrs().symlink {
        return Err(invalid("Choose a regular torrent payload file"));
    }
    let components = details.filename.iter_components_bytes();
    let mut path = String::new();
    for component in components {
        let component = std::str::from_utf8(component)
            .map_err(|_| invalid("Torrent file path must be UTF-8"))?;
        if component.is_empty() {
            return Err(invalid("Torrent file path contains an empty component"));
        }
        if !path.is_empty() {
            path.push('/');
        }
        path.push_str(component);
    }
    let file = TorrentFile {
        info_hash,
        index,
        path,
        size: details.len,
    };
    file.validate()?;
    Ok(file)
}

fn selected_file_by_path(listing: &ListOnlyResponse, path: &str) -> io::Result<TorrentFile> {
    let components = path.split('/').map(str::as_bytes);
    let mut matches = listing
        .info
        .iter_file_details()
        .enumerate()
        .filter(|(_, details)| {
            details
                .filename
                .iter_components_bytes()
                .eq(components.clone())
        });
    let (index, _) = matches
        .next()
        .ok_or_else(|| invalid("Torrent metadata has no member at the MiNERVA catalog path"))?;
    if matches.next().is_some() {
        return Err(invalid(
            "Torrent metadata has more than one member at the MiNERVA catalog path",
        ));
    }
    selected_file(listing, index)
}

fn runtime() -> io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
}

fn ephemeral_dht_config() -> DhtSessionConfig {
    DhtSessionConfig {
        persistence: None,
        ..DhtSessionConfig::default()
    }
}

async fn start_session(path: &Path, dht: Option<DhtSessionConfig>) -> io::Result<Arc<Session>> {
    let path = path.to_owned();
    // Construct and poll librqbit's large startup future on a Tokio worker.
    // Calling it directly can exhaust a macOS dispatch worker's stack.
    tokio::spawn(async move {
        Session::new_with_opts(
            path,
            SessionOptions {
                dht,
                disable_local_service_discovery: true,
                disable_trackers: true,
                disable_upload: true,
                listen: None,
                peer_limit: Some(PEER_LIMIT),
                ..SessionOptions::default()
            },
        )
        .await
        .map_err(io::Error::other)
    })
    .await
    .map_err(io::Error::other)?
}

async fn wait_task<T>(
    task: &mut JoinHandle<T>,
    limit: Duration,
    stopped: &AtomicBool,
) -> io::Result<T> {
    match wait_until(&mut *task, limit, stopped).await {
        Ok(result) => {
            result.map_err(|_| invalid("The BitTorrent engine could not process the metadata"))
        }
        Err(error) => {
            task.abort();
            let _ = task.await;
            Err(error)
        }
    }
}

async fn wait_until<T>(
    future: impl Future<Output = T>,
    limit: Duration,
    stopped: &AtomicBool,
) -> io::Result<T> {
    let mut future = std::pin::pin!(future);
    let started = Instant::now();
    loop {
        check_stopped(stopped)?;
        let remaining = limit.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Err(timed_out("Timed out waiting for the BitTorrent engine"));
        }
        if let Ok(output) = tokio::time::timeout(remaining.min(POLL_INTERVAL), &mut future).await {
            return Ok(output);
        }
    }
}

fn check_stopped(stopped: &AtomicBool) -> io::Result<()> {
    if stopped.load(Ordering::Relaxed) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Torrent stopped",
        ));
    }
    Ok(())
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn timed_out(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, message.into())
}

#[cfg(test)]
mod tests;
