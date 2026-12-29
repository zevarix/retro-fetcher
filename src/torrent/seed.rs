//! Starts and controls a separately approved, upload-only torrent session.

#[path = "seed_ledger.rs"]
mod ledger;

use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::num::{NonZeroU32, NonZeroU64};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use librqbit::storage::StorageFactoryExt;
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, Api, ListenerOptions, ManagedTorrent,
    Session, SessionOptions, UploadBlock, UploadHook, UploadReservation,
};
use tokio::sync::{Mutex as AsyncMutex, OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use ledger::{
    ApprovedMembers, Reservation, ReserveOutcome, SeedLedger, VerifiedBlock, VerifiedMemberRange,
};
pub use ledger::{RatioLimit, SeedHold, SeedIntent, SeedSnapshot, StoppedShareLabel};
pub(crate) use ledger::{UploadReaderLease, open_cache_reader_lock};

use super::{
    MAX_METADATA_BYTES, METADATA_TIMEOUT, TorrentFile, invalid,
    seed_storage::{SeedStorageFactory, SeedWorkspace},
};
use crate::download::TorrentReceipt;
use crate::plan::Rom;

pub(crate) struct ApprovedSeedMember<'a> {
    pub(crate) workspace: &'a Path,
    pub(crate) source: &'a TorrentFile,
    pub(crate) receipt: &'a TorrentReceipt,
    pub(crate) rom: &'a Rom,
}

pub struct SeedOptions {
    /// Dedicated, owner-private state root supplied by the application.
    pub state_root: PathBuf,
    pub bind: SocketAddr,
    pub ratio_limit: Option<RatioLimit>,
    pub bytes_per_second: Option<NonZeroU32>,
    /// Explicitly resume a previously paused job after rechecking its payload.
    pub resume_paused: bool,
}

pub struct VerifiedSeed {
    session: Arc<Session>,
    job: Arc<ManagedTorrent>,
    control: Arc<UploadControl>,
}

struct UploadControl {
    storage: SeedStorageFactory,
    ledger: Arc<Mutex<SeedLedger>>,
    cancelled: CancellationToken,
    writer: Arc<Semaphore>,
    info_hash: [u8; 20],
    piece_length: u64,
    pacing: Option<Arc<Pacing>>,
}

pub(super) struct Pacing {
    bytes_per_second: NonZeroU32,
    next: AsyncMutex<Instant>,
}

impl Pacing {
    pub(super) fn new(bytes_per_second: NonZeroU32) -> Arc<Self> {
        Arc::new(Self {
            bytes_per_second,
            next: AsyncMutex::new(Instant::now()),
        })
    }
}

pub(crate) struct DesktopSeedOptions {
    pub(super) discover: bool,
    pub(super) enabled: bool,
    pub(super) initialize: bool,
    /// The approved indices recorded by a legacy ledger before it could grow.
    pub(super) original_member_indices: Vec<u64>,
    pub(super) pacing: Option<Arc<Pacing>>,
    pub(super) generation: CancellationToken,
    pub(super) store: Arc<super::seed_jobs::SeedJobStore>,
}

pub(crate) enum SeedStart {
    Live(VerifiedSeed),
    Inactive(SeedSnapshot),
}

struct UploadPermit {
    ledger: Arc<Mutex<SeedLedger>>,
    reservation: Reservation,
    cancelled: CancellationToken,
    _writer: OwnedSemaphorePermit,
}

impl UploadHook for UploadControl {
    fn reserve(
        &self,
        block: UploadBlock,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<Option<Box<dyn UploadReservation>>>> + Send + '_>>
    {
        Box::pin(async move {
            if block.info_hash != self.info_hash
                || !self
                    .storage
                    .allows_block(block.piece_index, block.offset, block.length)
            {
                return Ok(None);
            }
            let writer = tokio::select! {
                biased;
                () = self.cancelled.cancelled() => return Ok(None),
                writer = self.writer.clone().acquire_owned() => writer?,
            };
            if let Some(pacing) = &self.pacing {
                let mut next = pacing.next.lock().await;
                let allowed = (*next).max(Instant::now());
                tokio::select! {
                    biased;
                    () = self.cancelled.cancelled() => return Ok(None),
                    () = tokio::time::sleep_until(allowed) => {}
                }
                let nanos = (u64::from(block.length) * 1_000_000_000)
                    .div_ceil(u64::from(pacing.bytes_per_second.get()));
                *next = allowed + Duration::from_nanos(nanos);
            }
            // A single outstanding frame makes the uncertain crash window one block.
            let offset = u64::from(block.piece_index)
                .checked_mul(self.piece_length)
                .and_then(|offset| offset.checked_add(u64::from(block.offset)))
                .ok_or_else(|| invalid("Torrent upload offset overflow"))?;
            let mut ledger = self
                .ledger
                .lock()
                .map_err(|_| invalid("Torrent upload ledger is unavailable"))?;
            if self.cancelled.is_cancelled() {
                return Ok(None);
            }
            let reservation = ledger.reserve(VerifiedBlock::new(offset, block.length)?)?;
            match reservation {
                ReserveOutcome::Reserved(reservation) => {
                    let permit: Box<dyn UploadReservation> = Box::new(UploadPermit {
                        ledger: self.ledger.clone(),
                        reservation,
                        cancelled: self.cancelled.clone(),
                        _writer: writer,
                    });
                    Ok(Some(permit))
                }
                ReserveOutcome::BeyondBudget => Ok(None),
                ReserveOutcome::Inactive(intent) => {
                    self.cancelled.cancel();
                    debug_assert_ne!(intent, SeedIntent::Active);
                    Ok(None)
                }
                ReserveOutcome::Held(hold) => {
                    self.cancelled.cancel();
                    anyhow::bail!("Torrent upload accounting is held: {hold:?}");
                }
                ReserveOutcome::Busy => {
                    self.cancelled.cancel();
                    anyhow::bail!("Torrent upload already has an outstanding reservation");
                }
            }
        })
    }
}

impl UploadReservation for UploadPermit {
    fn cancellation_token(&self) -> Option<&CancellationToken> {
        Some(&self.cancelled)
    }

    fn settle(self: Box<Self>, written: u32) {
        let snapshot = self
            .ledger
            .lock()
            .map_err(|_| invalid("Torrent upload ledger is unavailable"))
            .and_then(|mut ledger| ledger.settle(&self.reservation, written));
        if snapshot.as_ref().is_err()
            || snapshot
                .is_ok_and(|state| state.intent != SeedIntent::Active || state.hold.is_some())
        {
            self.cancelled.cancel();
        }
    }
}

impl VerifiedSeed {
    pub fn listen_addr(&self) -> Option<SocketAddr> {
        self.session.listen_addr()
    }

    pub fn status(&self) -> io::Result<SeedSnapshot> {
        self.control
            .ledger
            .lock()
            .map(|ledger| ledger.snapshot())
            .map_err(|_| invalid("Torrent upload ledger is unavailable"))
    }

    /// Persist Pause and wait for accepted bytes to settle before returning.
    pub async fn pause(&self) -> io::Result<SeedSnapshot> {
        self.finish(false).await
    }

    /// Persist Stop and wait for accepted bytes to settle before returning.
    pub async fn stop(&self) -> io::Result<SeedSnapshot> {
        self.finish(true).await
    }

    /// Close the running session and settle the writer while preserving saved intent.
    pub async fn close(self) -> io::Result<SeedSnapshot> {
        self.control.cancelled.cancel();
        let _idle = self
            .control
            .writer
            .acquire()
            .await
            .map_err(io::Error::other)?;
        self.session.stop().await;
        self.status()
    }

    async fn finish(&self, stop: bool) -> io::Result<SeedSnapshot> {
        self.control.cancelled.cancel();
        {
            let mut ledger = self
                .control
                .ledger
                .lock()
                .map_err(|_| invalid("Torrent upload ledger is unavailable"))?;
            if stop {
                ledger.stop()?;
            } else {
                ledger.pause()?;
            }
        }
        let _idle = self
            .control
            .writer
            .acquire()
            .await
            .map_err(io::Error::other)?;
        if self.job.live().is_some() {
            self.session
                .pause(&self.job)
                .await
                .map_err(io::Error::other)?;
        }
        self.status()
    }
}

impl Drop for VerifiedSeed {
    fn drop(&mut self) {
        self.control.cancelled.cancel();
        self.session.cancellation_token().cancel();
    }
}

pub(super) async fn saved_history(
    directory: &Path,
    info_hash: &str,
    readers: Option<&super::TorrentCacheLease>,
    cancelled: &CancellationToken,
) -> io::Result<ledger::SavedHistory> {
    let read = || SeedLedger::saved_history(directory, info_hash);
    match readers {
        Some(readers) => readers.admit_metadata(info_hash, cancelled, read).await,
        None => read(),
    }
}

pub(super) async fn pause_saved(
    directory: &Path,
    info_hash: &str,
    readers: Option<&super::TorrentCacheLease>,
    cancelled: &CancellationToken,
) -> io::Result<SeedSnapshot> {
    let pause = || SeedLedger::pause_saved(directory, info_hash);
    match readers {
        Some(readers) => readers.admit_metadata(info_hash, cancelled, pause).await,
        None => pause(),
    }
}

pub(crate) async fn start_with_options(
    metainfo: tokio_util::bytes::Bytes,
    approved: &[ApprovedSeedMember<'_>],
    settings: SeedOptions,
    desktop: Option<DesktopSeedOptions>,
) -> io::Result<SeedStart> {
    let generation = desktop.as_ref().map(|options| &options.generation);
    let cancelled = generation.map_or_else(CancellationToken::new, CancellationToken::child_token);
    let abort_if_superseded = || {
        if cancelled.is_cancelled() {
            Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Torrent sharing Settings changed",
            ))
        } else {
            Ok(())
        }
    };
    abort_if_superseded()?;
    if metainfo.is_empty() || metainfo.len() > MAX_METADATA_BYTES {
        return Err(invalid(
            "Torrent seed metadata exceeds the supported limits",
        ));
    }
    let first = approved
        .first()
        .ok_or_else(|| invalid("Select verified torrent members to share"))?;
    let hash = first.source.info_hash.clone();
    let info_hash: [u8; 20] = hex::decode(&hash)
        .map_err(io::Error::other)?
        .try_into()
        .map_err(|_| invalid("Invalid seed info hash"))?;
    let workspace: PathBuf = first.workspace.components().collect();
    let first_workspace = SeedWorkspace::open(&workspace)?;
    let cache_path = first_workspace.cache_path().to_owned();
    let meta_session = super::start_session(&cache_path, None).await?;
    let reader = meta_session.clone();
    let mut inspect = tokio::spawn(async move {
        reader
            .add_torrent(
                AddTorrent::from_bytes(metainfo),
                Some(AddTorrentOptions {
                    list_only: true,
                    disable_trackers: true,
                    ..AddTorrentOptions::default()
                }),
            )
            .await
    });
    let result = super::wait_task(
        &mut inspect,
        METADATA_TIMEOUT,
        &std::sync::atomic::AtomicBool::new(false),
    )
    .await;
    meta_session.stop().await;
    let AddTorrentResponse::ListOnly(listing) = result?.map_err(io::Error::other)? else {
        return Err(invalid("Torrent seed metadata could not be inspected"));
    };
    if listing.info_hash.as_string() != hash {
        return Err(invalid(
            "Torrent seed metadata differs from the reviewed torrent",
        ));
    }
    first_workspace.verify_current()?;
    let inputs = approved
        .iter()
        .map(|member| {
            (
                member.workspace.components().collect::<PathBuf>(),
                member.source.clone(),
                TorrentReceipt {
                    member: member.receipt.member,
                    fresh: member.receipt.fresh,
                },
                member.rom.clone(),
            )
        })
        .collect::<Vec<_>>();
    let (storage, listing, workspaces) = tokio::task::spawn_blocking(move || {
        let approved = inputs
            .iter()
            .map(|(workspace, source, receipt, rom)| ApprovedSeedMember {
                workspace,
                source,
                receipt,
                rom,
            })
            .collect::<Vec<_>>();
        let (storage, workspaces) = SeedStorageFactory::open(&listing, &approved, first_workspace)?;
        Ok::<_, io::Error>((storage, listing, workspaces))
    })
    .await
    .map_err(io::Error::other)??;
    workspaces
        .iter()
        .try_for_each(|workspace| workspace.verify_current())?;
    let members = approved
        .iter()
        .map(|member| {
            let file = member.source;
            let index = u64::try_from(file.index).map_err(io::Error::other)?;
            let size = NonZeroU64::new(file.size)
                .ok_or_else(|| invalid("Torrent seed needs verified bytes"))?;
            VerifiedMemberRange::new(index, member.receipt.member.member_offset, size)
        })
        .collect::<io::Result<Vec<_>>>()?;
    let members = ApprovedMembers::new(members, storage.minimum_request_bytes()?)?;
    abort_if_superseded()?;
    let state = settings.state_root.join(&hash);
    let open_ledger = || {
        let ledger = if state.try_exists()? {
            match &desktop {
                Some(desktop) if desktop.enabled => SeedLedger::open_expanding(
                    &state,
                    &hash,
                    members,
                    &desktop.original_member_indices,
                )?,
                _ => SeedLedger::open(&state, &hash, members)?,
            }
        } else {
            let can_initialize = match &desktop {
                Some(desktop) => desktop.enabled && desktop.initialize,
                None => approved.iter().all(|member| member.receipt.fresh),
            };
            if !can_initialize {
                return Err(invalid("A new sharing job needs a fresh verified download"));
            }
            SeedLedger::initialize(&state, &hash, members, settings.ratio_limit)?
        };
        let reader = ledger.cache_reader_lease();
        Ok((ledger, reader))
    };
    let mut ledger = match desktop
        .as_ref()
        .and_then(|options| options.store.cache_readers())
    {
        Some(readers) => readers.admit_reader(&hash, &cancelled, open_ledger).await?,
        None => open_ledger()?.0,
    };
    let mut snapshot = ledger.snapshot();
    if let Some(desktop) = &desktop {
        abort_if_superseded()?;
        if desktop.enabled {
            desktop.store.mark_ready(&hash).map_err(io::Error::other)?;
        }
        if snapshot.hold.is_none() && snapshot.intent != SeedIntent::Stopped {
            ledger.set_ratio_limit(settings.ratio_limit)?;
            snapshot = ledger.snapshot();
        }
        if !desktop.enabled {
            return Ok(SeedStart::Inactive(snapshot));
        }
    } else if snapshot.ratio_limit != settings.ratio_limit {
        return Err(invalid(
            "Torrent seed ratio setting differs from the saved sharing job",
        ));
    }
    let resume = settings.resume_paused
        && matches!(
            snapshot.intent,
            SeedIntent::Paused | SeedIntent::RatioStopped,
        );
    if snapshot.hold.is_some() || (snapshot.intent != SeedIntent::Active && !resume) {
        return Ok(SeedStart::Inactive(snapshot));
    }
    let pacing = match &desktop {
        Some(desktop) => desktop.pacing.clone(),
        None => settings.bytes_per_second.map(Pacing::new),
    };
    let discover = desktop.is_some_and(|desktop| desktop.discover);
    let control = Arc::new(UploadControl {
        storage: storage.clone(),
        ledger: Arc::new(Mutex::new(ledger)),
        cancelled: cancelled.clone(),
        writer: Arc::new(Semaphore::new(1)),
        info_hash,
        piece_length: u64::from(listing.info.info().piece_length),
        pacing,
    });

    workspaces
        .iter()
        .try_for_each(|workspace| workspace.verify_current())?;
    abort_if_superseded()?;
    let session = Session::new_with_opts(
        cache_path,
        SessionOptions {
            dht: discover.then(|| librqbit::DhtSessionConfig {
                persistence: None,
                ..Default::default()
            }),
            ipv4_only: settings.bind.is_ipv4(),
            disable_upload: false,
            disable_trackers: true,
            disable_local_service_discovery: true,
            listen: Some(ListenerOptions {
                listen_addr: settings.bind,
                ipv4_only: settings.bind.is_ipv4(),
                ..Default::default()
            }),
            peer_limit: Some(super::PEER_LIMIT),
            upload_hook: Some(control.clone()),
            cancellation_token: Some(control.cancelled.clone()),
            ..Default::default()
        },
    )
    .await
    .map_err(io::Error::other)?;
    let result = async {
        let job = session
            .add_torrent(
                AddTorrent::from_bytes(listing.torrent_bytes),
                Some(AddTorrentOptions {
                    paused: true,
                    only_files: Some(Vec::new()),
                    storage_factory: Some(storage.clone().boxed()),
                    disable_trackers: true,
                    ..Default::default()
                }),
            )
            .await
            .map_err(io::Error::other)?
            .into_handle()
            .ok_or_else(|| invalid("Torrent engine did not create a seed job"))?;
        wait_for_piece_check(&job, &cancelled).await?;
        let (have, _) = Api::new(session.clone(), None)
            .api_dump_haves(job.id().into())
            .map_err(io::Error::other)?;
        if have.as_raw_slice() != storage.expected_bitmap() {
            return Err(invalid("Torrent seed has a different verified piece set"));
        }
        workspaces
            .iter()
            .try_for_each(|workspace| workspace.verify_current())?;
        abort_if_superseded()?;
        if resume {
            let mut ledger = control
                .ledger
                .lock()
                .map_err(|_| invalid("Torrent upload ledger is unavailable"))?;
            let snapshot = ledger.resume()?;
            if snapshot.intent != SeedIntent::Active {
                return Ok(Err(snapshot));
            }
        }
        storage.finish_initialization();
        session.unpause(&job).await.map_err(io::Error::other)?;
        Ok::<_, io::Error>(Ok(job))
    }
    .await;
    match result {
        Ok(Ok(job)) => Ok(SeedStart::Live(VerifiedSeed {
            session,
            job,
            control,
        })),
        Ok(Err(snapshot)) => {
            control.cancelled.cancel();
            session.stop().await;
            Ok(SeedStart::Inactive(snapshot))
        }
        Err(error) => {
            control.cancelled.cancel();
            session.stop().await;
            Err(error)
        }
    }
}

struct PieceCheckProgress {
    checked: u64,
    advanced_at: Instant,
}

impl PieceCheckProgress {
    fn observe(&mut self, bytes: u64, now: Instant) -> io::Result<()> {
        const IDLE_LIMIT: Duration = Duration::from_secs(60);
        if bytes > self.checked {
            self.checked = bytes;
            self.advanced_at = now;
        } else if now.duration_since(self.advanced_at) >= IDLE_LIMIT {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "The local piece check made no progress for 60 seconds. Check the drive and retry sharing.",
            ));
        }
        Ok(())
    }
}

/// The engine reads local pieces while paused. Its byte counter proves activity
/// only. The caller still verifies the complete piece bitmap before unpausing.
async fn wait_for_piece_check(
    job: &ManagedTorrent,
    cancelled: &CancellationToken,
) -> io::Result<()> {
    let mut ready = job.wait_until_initialized();
    let mut progress = PieceCheckProgress {
        checked: 0,
        advanced_at: Instant::now(),
    };
    loop {
        tokio::select! {
            biased;
            () = cancelled.cancelled() => {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "Sharing check cancelled"));
            }
            result = &mut ready => return result.map_err(io::Error::other),
            () = tokio::time::sleep(Duration::from_secs(1)) => {
                progress.observe(job.stats().progress_bytes, Instant::now())?;
            }
        }
    }
}

#[test]
fn piece_check_times_out_only_after_a_full_idle_interval() -> io::Result<()> {
    let start = Instant::now();
    let mut progress = PieceCheckProgress {
        checked: 0,
        advanced_at: start,
    };
    let at = |seconds| start + Duration::from_secs(seconds);
    progress.observe(262_144, at(59))?;
    progress.observe(262_144, at(60))?;
    progress.observe(524_288, at(118))?;
    progress.observe(262_144, at(177))?;
    let error = progress.observe(524_288, at(178)).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    Ok(())
}
