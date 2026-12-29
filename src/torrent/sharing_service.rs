//! Owns desktop-only sharing jobs and their independently controlled sessions.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_util::bytes::Bytes;
use tokio_util::sync::CancellationToken;

use super::MAX_SEED_MEMBERS;
use super::seed::{
    DesktopSeedOptions, Pacing, RatioLimit, SeedIntent, SeedOptions, SeedSnapshot, SeedStart,
    VerifiedSeed,
};
use super::seed_jobs::{SavedSeedApproval, SavedSeedJob, SeedJobStore};
use crate::application::{
    CompletedTorrent, SavedRun, SharingCompletion, TorrentShareReview, VerifiedSeedRows,
};
use crate::run_plan::BatchRowId;

const COMMAND_CAPACITY: usize = 64;
const APPROVAL_SETTLE_DELAY: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DesktopSharingSettings {
    pub enabled: bool,
    pub bytes_per_second: Option<NonZeroU32>,
    pub ratio_limit: Option<RatioLimit>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TorrentShareAction {
    Pause,
    Resume,
    Stop,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TorrentShareState {
    Checking,
    Sharing,
    Paused,
    Stopped,
    RatioStopped,
    NeedsReview,
    Unavailable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TorrentShareStatus {
    pub info_hash: String,
    pub review: Option<TorrentShareReview>,
    pub stopped_label: Option<super::seed::StoppedShareLabel>,
    pub snapshot: Option<SeedSnapshot>,
    pub state: TorrentShareState,
    pub pending: bool,
    pub resume_available: bool,
    #[cfg(test)]
    pub listen_addr: Option<SocketAddr>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DesktopSharingView {
    pub torrents: Vec<TorrentShareStatus>,
    pub error: Option<String>,
}

#[derive(Clone)]
pub struct DesktopSharing {
    command: mpsc::Sender<Command>,
    registration: mpsc::Sender<Box<PendingRegistration>>,
    configuration: watch::Sender<Configuration>,
    events: Arc<Mutex<DesktopSharingView>>,
    closed: Arc<AtomicBool>,
    cache_readers: Arc<Mutex<Option<super::TorrentCacheLease>>>,
}

enum Command {
    Control(String, TorrentShareAction),
    Shutdown,
}

struct PendingRegistration {
    approval: SavedSeedApproval,
    metainfo: Bytes,
    recent_row: usize,
    recent_origin: Option<BatchRowId>,
}

struct RegistrationBatch {
    first: Box<PendingRegistration>,
    completions: Vec<SharingCompletion>,
}

impl RegistrationBatch {
    fn new(registration: Box<PendingRegistration>) -> Self {
        let completion = SharingCompletion {
            row: registration.recent_row,
            origin: registration.recent_origin,
        };
        Self {
            first: registration,
            completions: vec![completion],
        }
    }

    fn matches(&self, next: &PendingRegistration) -> bool {
        let first = &self.first.approval;
        let other = &next.approval;
        first.plan_path == other.plan_path
            && first.plan_fingerprint == other.plan_fingerprint
            && first.workspace == other.workspace
            && first.info_hash == other.info_hash
            && first.rows == other.rows
            && self.first.metainfo == next.metainfo
    }
}

// Read only the already-queued bounded wave; do not wait for another completion.
fn take_registration_batches(
    first: Box<PendingRegistration>,
    pending: &mut mpsc::Receiver<Box<PendingRegistration>>,
) -> Vec<RegistrationBatch> {
    let mut batches = vec![RegistrationBatch::new(first)];
    for _ in 1..COMMAND_CAPACITY {
        let Ok(registration) = pending.try_recv() else {
            break;
        };
        if let Some(batch) = batches
            .iter_mut()
            .find(|batch| batch.matches(&registration))
        {
            batch.completions.push(SharingCompletion {
                row: registration.recent_row,
                origin: registration.recent_origin,
            });
        } else {
            batches.push(RegistrationBatch::new(registration));
        }
    }
    batches
}

#[derive(Clone)]
struct Configuration {
    settings: DesktopSharingSettings,
    pacing: Option<Arc<Pacing>>,
    bind: SocketAddr,
    discover: bool,
    generation: CancellationToken,
}

#[derive(Clone, Copy)]
enum StartReason {
    Restore,
    Resume,
}

struct CheckedRegistration {
    registration: Box<PendingRegistration>,
    review: TorrentShareReview,
    existing_indices: Option<BTreeSet<usize>>,
}

struct JobHandle {
    transport: Option<JobTransport>,
    member_indices: Option<BTreeSet<usize>>,
    original: SavedSeedApproval,
}

struct JobTransport {
    commands: mpsc::Sender<TorrentShareAction>,
    additions: watch::Sender<()>,
    worker: JoinHandle<()>,
}

impl DesktopSharing {
    pub fn open(root: PathBuf, settings: DesktopSharingSettings) -> io::Result<Self> {
        Self::open_on(root, settings, (Ipv4Addr::UNSPECIFIED, 0).into(), true)
    }

    pub(super) fn open_on(
        root: PathBuf,
        settings: DesktopSharingSettings,
        bind: SocketAddr,
        discover: bool,
    ) -> io::Result<Self> {
        let (command, receive) = mpsc::channel(COMMAND_CAPACITY);
        let (registration, approvals) = mpsc::channel(COMMAND_CAPACITY);
        let (configuration, configurations) = watch::channel(Configuration {
            pacing: settings.bytes_per_second.map(Pacing::new),
            settings,
            bind,
            discover,
            generation: CancellationToken::new(),
        });
        let events = Arc::new(Mutex::new(DesktopSharingView::default()));
        let closed = Arc::new(AtomicBool::new(false));
        let view = events.clone();
        let finished = closed.clone();
        let cache_readers = Arc::new(Mutex::new(None));
        let reader_state = cache_readers.clone();
        std::thread::Builder::new()
            .name("torrent-sharing".into())
            .spawn(move || {
                let result = sharing_runtime(
                    &root,
                    configurations,
                    receive,
                    approvals,
                    &view,
                    &reader_state,
                );
                if let Ok(mut readers) = reader_state.lock() {
                    *readers = None;
                }
                if let Err(error) = result {
                    set_service_error(&view, error);
                }
                finished.store(true, Ordering::Release);
            })?;
        Ok(Self {
            command,
            registration,
            configuration,
            events,
            closed,
            cache_readers,
        })
    }

    pub fn view(&self) -> DesktopSharingView {
        self.events
            .lock()
            .map(|events| events.clone())
            .unwrap_or_default()
    }

    /// Keep the actual native manager lease while retiring redundant cache.
    /// No capability is returned until this process owns sharing exclusively.
    pub fn cache_reader_lease(&self) -> Option<super::TorrentCacheLease> {
        if self.is_closed() {
            return None;
        }
        self.cache_readers.lock().ok()?.clone()
    }

    pub fn configure(&self, settings: DesktopSharingSettings) -> io::Result<()> {
        if self.is_closed() {
            return Err(io::Error::other("Torrent sharing is unavailable"));
        }
        self.configuration.send_if_modified(|current| {
            if current.settings == settings {
                return false;
            }
            // A saved policy change closes every old writer, even if a job is
            // still verifying data or waiting for its next paced write.
            current.generation.cancel();
            if current.settings.bytes_per_second != settings.bytes_per_second {
                current.pacing = settings.bytes_per_second.map(Pacing::new);
            }
            current.settings = settings;
            current.generation = CancellationToken::new();
            true
        });
        Ok(())
    }

    pub fn control(&self, hash: &str, action: TorrentShareAction) -> io::Result<()> {
        self.send(Command::Control(hash.to_owned(), action))
    }

    /// Pass the exact receipt and the sharing rows reviewed before this transfer.
    pub fn register_verified(
        &self,
        plan: &Path,
        fingerprint: &str,
        workspace: &Path,
        review: &TorrentShareReview,
        completion: CompletedTorrent,
    ) -> io::Result<()> {
        if review.info_hash != completion.info_hash
            || !review
                .members
                .iter()
                .any(|member| member.row == completion.row && member.origin == completion.origin)
        {
            return Err(io::Error::other(
                "Torrent completion differs from its sharing approval",
            ));
        }
        let approval = SavedSeedApproval {
            info_hash: completion.info_hash,
            plan_path: std::path::absolute(plan)?,
            plan_fingerprint: fingerprint.to_owned(),
            workspace: std::path::absolute(workspace)?,
            rows: review.members.iter().map(|member| member.row).collect(),
        };
        let registration = Box::new(PendingRegistration {
            approval,
            metainfo: completion.metainfo,
            recent_row: completion.row,
            recent_origin: completion.origin,
        });
        match self.registration.try_send(registration) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Closed(_)) => {
                Err(io::Error::other("Torrent sharing is unavailable"))
            }
            Err(mpsc::error::TrySendError::Full(registration)) => {
                // The desktop download worker is synchronous. Backpressure keeps
                // a burst of verified rows from losing approvals. Controls use
                // a separate channel and can still stop another torrent.
                if tokio::runtime::Handle::try_current().is_ok() {
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "Torrent sharing is busy",
                    ));
                }
                #[cfg(test)]
                let waiting = std::time::Instant::now();
                let result = self
                    .registration
                    .blocking_send(registration)
                    .map_err(|_| io::Error::other("Torrent sharing is unavailable"));
                #[cfg(test)]
                crate::test_work::record(|work| {
                    work.backpressured_registrations += 1;
                    work.admission_wait += waiting.elapsed();
                });
                result
            }
        }
    }

    pub fn shutdown(&self) -> io::Result<()> {
        if self.is_closed() {
            return Ok(());
        }
        self.send(Command::Shutdown)
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    fn send(&self, command: Command) -> io::Result<()> {
        self.command.try_send(command).map_err(|error| match error {
            mpsc::error::TrySendError::Closed(_) => {
                io::Error::other("Torrent sharing is unavailable")
            }
            mpsc::error::TrySendError::Full(_) => {
                io::Error::new(io::ErrorKind::WouldBlock, "Torrent sharing is busy")
            }
        })
    }
}

fn sharing_runtime(
    root: &Path,
    configurations: watch::Receiver<Configuration>,
    commands: mpsc::Receiver<Command>,
    registrations: mpsc::Receiver<Box<PendingRegistration>>,
    view: &Arc<Mutex<DesktopSharingView>>,
    cache_readers: &Arc<Mutex<Option<super::TorrentCacheLease>>>,
) -> anyhow::Result<()> {
    let parent = root
        .parent()
        .ok_or_else(|| io::Error::other("Sharing storage needs a local app directory"))?;
    std::fs::create_dir_all(parent)?;
    let mut store = SeedJobStore::open(root)?;
    let manager = super::TorrentCacheLease::from_manager(root, store.claim_manager()?, true)?;
    *cache_readers
        .lock()
        .map_err(|_| io::Error::other("Sharing reader lease is unavailable"))? =
        Some(manager.clone());
    store.set_cache_readers(manager);
    let store = Arc::new(store);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()?;
    runtime.block_on(run(store, configurations, commands, registrations, view))
}

async fn run(
    store: Arc<SeedJobStore>,
    configurations: watch::Receiver<Configuration>,
    mut commands: mpsc::Receiver<Command>,
    mut registrations: mpsc::Receiver<Box<PendingRegistration>>,
    view: &Arc<Mutex<DesktopSharingView>>,
) -> anyhow::Result<()> {
    let mut jobs = BTreeMap::new();
    for hash in store.list_hashes()? {
        match store.load(&hash) {
            Ok(job) => {
                jobs.insert(
                    hash,
                    spawn_job(
                        job,
                        None,
                        configurations.clone(),
                        store.clone(),
                        view.clone(),
                    ),
                );
            }
            Err(error) => {
                let mut status = TorrentShareStatus::checking(hash);
                status.restore_failed(&store, error);
                publish(view, &status);
            }
        }
    }
    let mut checking: Option<JoinHandle<Vec<io::Result<Option<CheckedRegistration>>>>> = None;
    let mut closing = false;
    let mut workers = Vec::new();
    loop {
        tokio::select! {
            biased;
            command = commands.recv(), if !closing => match command {
                Some(Command::Control(hash, action)) => {
                    if let Some(transport) = jobs.get(&hash).and_then(|job| job.transport.as_ref()) {
                        if transport.commands.try_send(action).is_err() {
                            set_service_error(view, "The torrent sharing job cannot accept another command");
                        }
                    } else if action == TorrentShareAction::Stop {
                        match store.mark_stopped(&hash) {
                            Ok(()) => publish(view, &TorrentShareStatus::stopped(hash)),
                            Err(error) => set_service_error(view, error),
                        }
                    }
                }
                Some(Command::Shutdown) | None => {
                    // Stop admission and uploads, then persist all approvals
                    // already accepted from the verification queue.
                    registrations.close();
                    configurations.borrow().generation.cancel();
                    workers = take_workers(&mut jobs);
                    closing = true;
                }
            },
            result = async { checking.as_mut().expect("registration check is pending").await }, if checking.is_some() => {
                checking = None;
                match result {
                    Ok(results) => for result in results {
                        match result {
                            Ok(Some(checked)) if configurations.borrow().settings.enabled => {
                                if let Err(error) = save_approval(
                                    checked, &mut jobs, &configurations, closing, &store, view,
                                ) {
                                    set_service_error(view, error);
                                }
                            }
                            Ok(_) => {}
                            Err(error) => set_service_error(view, error),
                        }
                    },
                    Err(error) => set_service_error(view, error),
                }
            }
            registration = registrations.recv(), if checking.is_none() => {
                let Some(registration) = registration else { break };
                if configurations.borrow().settings.enabled {
                    let batches = take_registration_batches(registration, &mut registrations);
                    let pending = batches.into_iter().map(|batch| {
                        let original = jobs.get(&batch.first.approval.info_hash)
                            .filter(|job| job.member_indices.is_none())
                            .map(|job| job.original.clone());
                        (batch, original)
                    }).collect::<Vec<_>>();
                    let store = store.clone();
                    checking = Some(tokio::task::spawn_blocking(move || {
                        pending.into_iter().map(|(batch, original)| {
                            let Some(review) = verified_registration_batch(&batch)? else {
                                return Ok(None);
                            };
                            let existing_indices = original
                                .map(|approval| saved_member_indices(approval, &store))
                                .transpose()?;
                            Ok(Some(CheckedRegistration {
                                registration: batch.first, review, existing_indices,
                            }))
                        }).collect()
                    }));
                }
            }
        }
    }
    registrations.close();
    workers.extend(take_workers(&mut jobs));
    for worker in workers {
        worker.await?;
    }
    Ok(())
}

fn verified_registration_batch(
    batch: &RegistrationBatch,
) -> io::Result<Option<TorrentShareReview>> {
    let saved = SavedRun::open_plan(&batch.first.approval.plan_path)?;
    saved.verified_sharing_completions(&batch.first.approval, &batch.completions)
}

#[cfg(test)]
fn verified_registration(
    registration: &PendingRegistration,
) -> io::Result<Option<TorrentShareReview>> {
    let saved = SavedRun::open_plan(&registration.approval.plan_path)?;
    saved.verified_sharing_completions(
        &registration.approval,
        &[SharingCompletion {
            row: registration.recent_row,
            origin: registration.recent_origin,
        }],
    )
}

fn take_workers(jobs: &mut BTreeMap<String, JobHandle>) -> Vec<JoinHandle<()>> {
    jobs.values_mut()
        .filter_map(|job| job.transport.take())
        .map(|transport| {
            drop(transport.commands);
            drop(transport.additions);
            transport.worker
        })
        .collect()
}

fn saved_member_indices(
    original: SavedSeedApproval,
    store: &SeedJobStore,
) -> io::Result<BTreeSet<usize>> {
    let mut indices = BTreeSet::new();
    for saved in grouped_approvals(original, store)? {
        let session = SavedRun::open_plan(&saved.plan_path)?;
        let review = session.saved_seed_addition(&saved)?;
        indices.extend(review.members.into_iter().map(|member| member.index));
    }
    Ok(indices)
}

fn save_approval(
    checked: CheckedRegistration,
    jobs: &mut BTreeMap<String, JobHandle>,
    configurations: &watch::Receiver<Configuration>,
    closing: bool,
    store: &Arc<SeedJobStore>,
    view: &Arc<Mutex<DesktopSharingView>>,
) -> anyhow::Result<()> {
    let CheckedRegistration {
        registration,
        mut review,
        existing_indices,
    } = checked;
    let mut approval = registration.approval;
    if let Some(job) = jobs.get_mut(&approval.info_hash) {
        if job.member_indices.is_none() {
            job.member_indices = existing_indices;
        }
        let known = job
            .member_indices
            .as_mut()
            .ok_or_else(|| io::Error::other("The existing torrent approval could not be loaded"))?;
        review
            .members
            .retain(|member| !known.contains(&member.index));
        if review.members.is_empty() {
            return Ok(());
        }
        let new_members: BTreeSet<_> = review.members.iter().map(|member| member.index).collect();
        if known.len() + new_members.len() > MAX_SEED_MEMBERS {
            anyhow::bail!("The new approvals would exceed this torrent's sharing limit");
        }
        approval.rows = review
            .members
            .into_iter()
            .map(|member| member.row)
            .collect();
        store.register_addition(&approval)?;
        known.extend(new_members);
        // Persisted approval fragments are the queue. This notification only
        // asks the worker to load the latest union between upload sessions.
        if let Some(transport) = &job.transport {
            transport.additions.send_replace(());
        }
        return Ok(());
    }
    let known: BTreeSet<_> = review.members.iter().map(|member| member.index).collect();
    if known.len() > MAX_SEED_MEMBERS {
        anyhow::bail!("The approved torrent exceeds its sharing limit");
    }
    let job = SavedSeedJob {
        info_hash: approval.info_hash,
        plan_path: approval.plan_path,
        plan_fingerprint: approval.plan_fingerprint,
        workspace: approval.workspace,
        rows: review
            .members
            .into_iter()
            .map(|member| member.row)
            .collect(),
        metainfo: registration.metainfo.to_vec(),
    };
    store.register(&job)?;
    let hash = job.info_hash.clone();
    let handle = if closing {
        JobHandle {
            transport: None,
            member_indices: Some(known),
            original: original_approval(&job),
        }
    } else {
        spawn_job(
            job,
            Some(known),
            configurations.clone(),
            store.clone(),
            view.clone(),
        )
    };
    jobs.insert(hash, handle);
    Ok(())
}

fn original_approval(job: &SavedSeedJob) -> SavedSeedApproval {
    SavedSeedApproval {
        info_hash: job.info_hash.clone(),
        plan_path: job.plan_path.clone(),
        plan_fingerprint: job.plan_fingerprint.clone(),
        workspace: job.workspace.clone(),
        rows: job.rows.clone(),
    }
}

fn spawn_job(
    job: SavedSeedJob,
    member_indices: Option<BTreeSet<usize>>,
    configurations: watch::Receiver<Configuration>,
    store: Arc<SeedJobStore>,
    view: Arc<Mutex<DesktopSharingView>>,
) -> JobHandle {
    let (commands, receive) = mpsc::channel(8);
    let (additions, changed) = watch::channel(());
    let original = original_approval(&job);
    let worker = tokio::spawn(run_job(job, configurations, store, view, receive, changed));
    JobHandle {
        transport: Some(JobTransport {
            commands,
            additions,
            worker,
        }),
        member_indices,
        original,
    }
}

async fn run_job(
    job: SavedSeedJob,
    mut configurations: watch::Receiver<Configuration>,
    store: Arc<SeedJobStore>,
    view: Arc<Mutex<DesktopSharingView>>,
    mut commands: mpsc::Receiver<TorrentShareAction>,
    mut additions: watch::Receiver<()>,
) {
    let job = Arc::new(job);
    let mut config = configurations.borrow_and_update().clone();
    let mut state = TorrentShareStatus::checking(job.info_hash.clone());
    let mut live = None;
    start_job(
        &job,
        &store,
        &config,
        StartReason::Restore,
        &mut state,
        &mut live,
        &view,
    )
    .await;
    let mut clock = tokio::time::interval(Duration::from_millis(500));
    clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut approvals_due = None::<Instant>;
    loop {
        tokio::select! {
            biased;
            command = commands.recv() => match command {
                None => break,
                Some(TorrentShareAction::Pause) => {
                    if let Some(seed) = live.take() {
                        let result = seed.pause().await;
                        let closed = seed.close().await;
                        match result.and(closed) {
                            Ok(snapshot) => state.update(snapshot, config.settings.enabled),
                            Err(error) => state.failed(TorrentShareState::NeedsReview, error),
                        }
                        publish(&view, &state);
                    } else if state.snapshot.is_some() && state.state != TorrentShareState::Stopped {
                        match super::seed::pause_saved(&store.root().join(&job.info_hash), &job.info_hash, store.cache_readers(), &config.generation).await {
                            Ok(snapshot) => state.update(snapshot, config.settings.enabled),
                            Err(error) => state.failed(TorrentShareState::NeedsReview, error),
                        }
                        publish(&view, &state);
                    }
                }
                Some(TorrentShareAction::Stop) => {
                    let result = if let Some(seed) = live.take() {
                        let result = seed.stop().await;
                        let closed = seed.close().await;
                        result.and(closed).map(Some)
                    } else {
                        Ok(None)
                    };
                    match (store.mark_stopped(&job.info_hash), result) {
                        (Ok(()), Ok(snapshot)) => {
                            state.snapshot = snapshot.or(state.snapshot);
                            state.stopped_in_place();
                        }
                        (Ok(()), Err(error)) => {
                            state.stopped_in_place();
                            state.error = Some(safe_message(error));
                        }
                        (Err(error), _) => state.failed(TorrentShareState::NeedsReview, error),
                    }
                    publish(&view, &state);
                }
                Some(TorrentShareAction::Resume) => {
                    if live.is_none() || state.state == TorrentShareState::RatioStopped {
                        if let Err(error) = close_seed(&mut live).await {
                            state.failed(TorrentShareState::NeedsReview, error);
                            publish(&view, &state);
                        } else {
                            start_job(&job, &store, &config, StartReason::Resume, &mut state, &mut live, &view).await;
                        }
                    }
                }
            },
            changed = configurations.changed() => {
                if changed.is_err() {
                    break;
                }
                config = configurations.borrow_and_update().clone();
                if state.state != TorrentShareState::Stopped {
                    if let Err(error) = close_seed(&mut live).await {
                        state.failed(TorrentShareState::NeedsReview, error);
                        publish(&view, &state);
                    } else {
                        start_job(&job, &store, &config, StartReason::Restore, &mut state, &mut live, &view).await;
                    }
                }
            },
            changed = additions.changed() => {
                if changed.is_err() {
                    break;
                }
                if state.state != TorrentShareState::Stopped {
                    schedule_approval_start(&mut approvals_due, Instant::now());
                }
            },
            () = async {
                tokio::time::sleep_until(approvals_due.expect("approvals are pending")).await;
            }, if approvals_due.is_some() => {
                approvals_due = None;
                if state.state != TorrentShareState::Stopped {
                    match close_seed(&mut live).await {
                        Err(error) => {
                            state.failed(TorrentShareState::NeedsReview, error);
                            publish(&view, &state);
                        }
                        Ok(snapshot) => {
                            state.snapshot = snapshot.or(state.snapshot);
                            start_job(&job, &store, &config, StartReason::Restore, &mut state, &mut live, &view).await;
                        }
                    }
                }
            },
            _ = clock.tick(), if live.is_some() => {
                if let Some(seed) = &live {
                    match seed.status() {
                        Ok(snapshot) if state.snapshot != Some(snapshot) => {
                            state.update(snapshot, config.settings.enabled);
                            publish(&view, &state);
                        }
                        Ok(_) => {}
                        Err(error) => {
                            state.failed(TorrentShareState::NeedsReview, error);
                            let _ = close_seed(&mut live).await;
                            publish(&view, &state);
                        }
                    }
                }
            }
        }
    }
    if let Err(error) = close_seed(&mut live).await {
        set_service_error(&view, error);
    }
}

fn schedule_approval_start(due: &mut Option<Instant>, now: Instant) {
    // Keep sharing the current proved subset until this completion burst settles.
    *due = Some(now + APPROVAL_SETTLE_DELAY);
}

fn merge_reviews(review: &mut TorrentShareReview, addition: TorrentShareReview) {
    let mut seen: BTreeSet<_> = review.members.iter().map(|member| member.index).collect();
    review.members.extend(
        addition
            .members
            .into_iter()
            .filter(|member| seen.insert(member.index)),
    );
    review.members.sort_unstable_by_key(|member| member.index);
}

async fn close_seed(live: &mut Option<VerifiedSeed>) -> io::Result<Option<SeedSnapshot>> {
    match live.take() {
        Some(seed) => seed.close().await.map(Some),
        None => Ok(None),
    }
}

async fn start_job(
    job: &Arc<SavedSeedJob>,
    store: &Arc<SeedJobStore>,
    config: &Configuration,
    reason: StartReason,
    state: &mut TorrentShareStatus,
    live: &mut Option<VerifiedSeed>,
    view: &Mutex<DesktopSharingView>,
) {
    let mut history = None;
    if state.snapshot.is_none() {
        let ledger = store.root().join(&job.info_hash);
        match super::seed::saved_history(
            &ledger,
            &job.info_hash,
            store.cache_readers(),
            &config.generation,
        )
        .await
        {
            Ok(saved) => {
                state.snapshot = Some(saved.snapshot());
                history = Some(saved);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                state.restore_failed(store, error);
                publish(view, state);
                return;
            }
        }
    }
    match store.is_stopped(&job.info_hash) {
        Ok(true) => {
            state.stopped_in_place();
            if let Some(saved) = history {
                // A failed or panicking metadata decoder can only cost us the label.
                // Never open a plan, inspect payload bytes or start a transport here.
                let job = Arc::clone(job);
                state.stopped_label =
                    tokio::task::spawn_blocking(move || saved.stopped_label(&job.metainfo))
                        .await
                        .ok()
                        .flatten();
            }
            publish(view, state);
            return;
        }
        Ok(false) => {}
        Err(error) => {
            state.failed(TorrentShareState::NeedsReview, error);
            publish(view, state);
            return;
        }
    }
    if !config.settings.enabled {
        if let Some(snapshot) = state.snapshot {
            state.update(snapshot, false);
        } else {
            state.failed(
                TorrentShareState::Unavailable,
                "Enable BitTorrent in Settings to share.",
            );
        }
        publish(view, state);
        return;
    }
    state.state = TorrentShareState::Checking;
    state.pending = true;
    state.error = None;
    publish(view, state);
    match start(job, store, config, reason, state).await {
        Ok(SeedStart::Live(seed)) => match seed.status() {
            Ok(snapshot) => {
                state.update(snapshot, config.settings.enabled);
                #[cfg(test)]
                {
                    state.listen_addr = seed.listen_addr();
                }
                *live = Some(seed);
            }
            Err(error) => state.failed(TorrentShareState::NeedsReview, error),
        },
        Ok(SeedStart::Inactive(snapshot)) => state.update(snapshot, config.settings.enabled),
        Err(error) => state.failed(TorrentShareState::NeedsReview, error),
    }
    publish(view, state);
}

async fn start(
    job: &SavedSeedJob,
    store: &Arc<SeedJobStore>,
    config: &Configuration,
    reason: StartReason,
    state: &mut TorrentShareStatus,
) -> io::Result<SeedStart> {
    let original = original_approval(job);
    let approved_store = store.clone();
    let prepared = tokio::task::spawn_blocking(move || prepare_job(original, &approved_store))
        .await
        .map_err(io::Error::other)??;
    state.review = Some(prepared.review);
    let mut seen = BTreeSet::new();
    let approved = prepared
        .rows
        .iter()
        .flat_map(VerifiedSeedRows::members)
        .filter(|member| seen.insert(member.source.index))
        .collect::<Vec<_>>();
    super::seed::start_with_options(
        Bytes::copy_from_slice(&job.metainfo),
        &approved,
        SeedOptions {
            state_root: store.root().to_owned(),
            bind: config.bind,
            ratio_limit: config.settings.ratio_limit,
            bytes_per_second: None,
            resume_paused: matches!(reason, StartReason::Resume),
        },
        Some(DesktopSeedOptions {
            discover: config.discover,
            enabled: config.settings.enabled,
            initialize: !store.is_ready(&job.info_hash).map_err(io::Error::other)?,
            pacing: config.pacing.clone(),
            generation: config.generation.clone(),
            store: store.clone(),
            original_member_indices: prepared.original_member_indices,
        }),
    )
    .await
}

struct PreparedJob {
    review: TorrentShareReview,
    rows: Vec<VerifiedSeedRows>,
    original_member_indices: Vec<u64>,
}

fn grouped_approvals(
    original: SavedSeedApproval,
    store: &SeedJobStore,
) -> io::Result<Vec<SavedSeedApproval>> {
    // Keep the original workspace first when an index was approved in more
    // than one workspace, and consolidate repeated approvals in each workspace.
    let original_key = approval_key(&original);
    let mut groups = BTreeMap::from([(original_key.clone(), original)]);
    for approval in store
        .load_additions(&original_key.2)
        .map_err(io::Error::other)?
    {
        let key = approval_key(&approval);
        match groups.entry(key) {
            std::collections::btree_map::Entry::Occupied(mut existing) => {
                existing.get_mut().rows.extend(approval.rows);
            }
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(approval);
            }
        }
    }
    let first = groups
        .remove(&original_key)
        .expect("original approval remains grouped");
    let mut ordered = Vec::with_capacity(groups.len() + 1);
    ordered.push(first);
    ordered.extend(groups.into_values());
    for approval in &mut ordered {
        approval.rows.sort_unstable();
        approval.rows.dedup();
    }
    Ok(ordered)
}

fn approval_key(approval: &SavedSeedApproval) -> (PathBuf, PathBuf, String, String) {
    (
        approval.plan_path.clone(),
        approval.workspace.clone(),
        approval.info_hash.clone(),
        approval.plan_fingerprint.clone(),
    )
}

fn prepare_job(original: SavedSeedApproval, store: &SeedJobStore) -> io::Result<PreparedJob> {
    let original_session = SavedRun::open_plan(&original.plan_path)?;
    let mut review = original_session.saved_seed_addition(&original)?;
    let original_member_indices = review
        .members
        .iter()
        .map(|member| u64::try_from(member.index))
        .collect::<Result<BTreeSet<_>, _>>()
        .map_err(io::Error::other)?
        .into_iter()
        .collect();

    let groups = grouped_approvals(original, store)?;
    let mut rows = Vec::with_capacity(groups.len());
    let mut groups = groups.into_iter();
    let first = groups
        .next()
        .expect("the original approval is always first");
    merge_reviews(&mut review, original_session.saved_seed_addition(&first)?);
    rows.push(original_session.prepare_verified_seed_rows(&first.workspace, &first.rows)?);
    for approval in groups {
        let session = SavedRun::open_plan(&approval.plan_path)?;
        merge_reviews(&mut review, session.saved_seed_addition(&approval)?);
        rows.push(session.prepare_verified_seed_rows(&approval.workspace, &approval.rows)?);
    }
    Ok(PreparedJob {
        review,
        rows,
        original_member_indices,
    })
}

impl TorrentShareStatus {
    fn checking(info_hash: String) -> Self {
        Self {
            info_hash,
            review: None,
            stopped_label: None,
            snapshot: None,
            state: TorrentShareState::Checking,
            pending: true,
            resume_available: false,
            #[cfg(test)]
            listen_addr: None,
            error: None,
        }
    }

    fn stopped(info_hash: String) -> Self {
        let mut state = Self::checking(info_hash);
        state.stopped_in_place();
        state
    }

    fn restore_failed(&mut self, store: &SeedJobStore, error: impl std::fmt::Display) {
        self.failed(TorrentShareState::NeedsReview, error);
        if matches!(store.is_stopped(&self.info_hash), Ok(true)) {
            self.state = TorrentShareState::Stopped;
            self.resume_available = false;
        }
    }

    fn stopped_in_place(&mut self) {
        self.state = TorrentShareState::Stopped;
        self.pending = false;
        self.resume_available = false;
        self.error = None;
    }

    fn update(&mut self, snapshot: SeedSnapshot, enabled: bool) {
        self.snapshot = Some(snapshot);
        #[cfg(test)]
        if !enabled || snapshot.intent != SeedIntent::Active {
            self.listen_addr = None;
        }
        self.pending = false;
        self.error = None;
        self.resume_available = enabled && snapshot.can_resume;
        self.state = if snapshot.hold.is_some() {
            TorrentShareState::NeedsReview
        } else {
            match snapshot.intent {
                SeedIntent::Active if enabled => TorrentShareState::Sharing,
                SeedIntent::Active => TorrentShareState::Unavailable,
                SeedIntent::Paused => TorrentShareState::Paused,
                SeedIntent::Stopped => TorrentShareState::Stopped,
                SeedIntent::RatioStopped => TorrentShareState::RatioStopped,
            }
        };
        if !enabled && self.state == TorrentShareState::Unavailable {
            self.error = Some("Enable BitTorrent in Settings to share.".into());
        }
    }

    fn failed(&mut self, state: TorrentShareState, error: impl std::fmt::Display) {
        self.state = state;
        self.pending = false;
        self.resume_available = state == TorrentShareState::NeedsReview;
        self.error = Some(safe_message(error));
    }
}

fn publish(view: &Mutex<DesktopSharingView>, status: &TorrentShareStatus) {
    if let Ok(mut current) = view.lock() {
        match current
            .torrents
            .binary_search_by(|entry| entry.info_hash.cmp(&status.info_hash))
        {
            Ok(index) => current.torrents[index] = status.clone(),
            Err(index) => current.torrents.insert(index, status.clone()),
        }
    }
}

fn set_service_error(view: &Mutex<DesktopSharingView>, error: impl std::fmt::Display) {
    if let Ok(mut current) = view.lock() {
        current.error = Some(safe_message(error));
    }
}

fn safe_message(error: impl std::fmt::Display) -> String {
    crate::safe_diagnostic(&error.to_string())
        .chars()
        .take(480)
        .collect()
}

#[cfg(test)]
mod tests;
