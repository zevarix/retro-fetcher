//! Owns desktop-only sharing jobs and their independently controlled sessions.

use std::collections::BTreeMap;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio_util::bytes::Bytes;
use tokio_util::sync::CancellationToken;

use super::seed::{
    DesktopSeedOptions, Pacing, RatioLimit, SeedIntent, SeedOptions, SeedSnapshot, SeedStart,
    VerifiedSeed,
};
use super::seed_jobs::{SavedSeedJob, SeedJobStore};
use crate::application::{CompletedTorrent, Session, TorrentShareReview};

const COMMAND_CAPACITY: usize = 64;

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
    configuration: watch::Sender<Configuration>,
    events: Arc<Mutex<DesktopSharingView>>,
    closed: Arc<AtomicBool>,
}

enum Command {
    Register(Box<SavedSeedJob>, usize),
    Control(String, TorrentShareAction),
    Shutdown,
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

struct JobHandle {
    commands: mpsc::Sender<TorrentShareAction>,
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
        std::thread::Builder::new()
            .name("torrent-sharing".into())
            .spawn(move || {
                let result = sharing_runtime(&root, configurations, receive, &view);
                if let Err(error) = result {
                    set_service_error(&view, error);
                }
                finished.store(true, Ordering::Release);
            })?;
        Ok(Self {
            command,
            configuration,
            events,
            closed,
        })
    }

    pub fn view(&self) -> DesktopSharingView {
        self.events
            .lock()
            .map(|events| events.clone())
            .unwrap_or_default()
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
                .any(|member| member.row == completion.row)
        {
            return Err(io::Error::other(
                "Torrent completion differs from its sharing approval",
            ));
        }
        let job = SavedSeedJob {
            info_hash: completion.info_hash,
            plan_path: std::path::absolute(plan)?,
            plan_fingerprint: fingerprint.to_owned(),
            workspace: std::path::absolute(workspace)?,
            rows: review.members.iter().map(|member| member.row).collect(),
            metainfo: completion.metainfo.to_vec(),
        };
        self.send(Command::Register(Box::new(job), completion.row))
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
    view: &Arc<Mutex<DesktopSharingView>>,
) -> anyhow::Result<()> {
    let parent = root
        .parent()
        .ok_or_else(|| io::Error::other("Sharing storage needs a local app directory"))?;
    std::fs::create_dir_all(parent)?;
    let store = Arc::new(SeedJobStore::open(root)?);
    let _manager = store.claim_manager()?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()?;
    runtime.block_on(run(store, configurations, commands, view))
}

async fn run(
    store: Arc<SeedJobStore>,
    configurations: watch::Receiver<Configuration>,
    mut commands: mpsc::Receiver<Command>,
    view: &Arc<Mutex<DesktopSharingView>>,
) -> anyhow::Result<()> {
    let mut jobs = BTreeMap::new();
    for hash in store.list_hashes()? {
        match store.load(&hash) {
            Ok(job) => {
                jobs.insert(
                    hash,
                    spawn_job(job, configurations.clone(), store.clone(), view.clone()),
                );
            }
            Err(error) => {
                let mut status = TorrentShareStatus::checking(hash);
                status.failed(TorrentShareState::NeedsReview, error);
                publish(view, &status);
            }
        }
    }
    while let Some(command) = commands.recv().await {
        match command {
            Command::Register(job, row) => {
                if jobs.contains_key(&job.info_hash) || !configurations.borrow().settings.enabled {
                    continue;
                }
                let ready = Session::open_plan(&job.plan_path)
                    .and_then(|session| session.sharing_group_ready(&job, row));
                match ready {
                    Ok(true) => {
                        if let Err(error) = store.register(&job) {
                            set_service_error(view, error);
                            continue;
                        }
                        let hash = job.info_hash.clone();
                        jobs.insert(
                            hash,
                            spawn_job(*job, configurations.clone(), store.clone(), view.clone()),
                        );
                    }
                    // The next verified result for this torrent can complete its group.
                    Ok(false) => {}
                    Err(error) => set_service_error(view, error),
                }
            }
            Command::Control(hash, action) => {
                if let Some(job) = jobs.get(&hash) {
                    if job.commands.send(action).await.is_err() {
                        set_service_error(view, "The sharing job closed");
                    }
                } else if action == TorrentShareAction::Stop {
                    match store.mark_stopped(&hash) {
                        Ok(()) => publish(view, &TorrentShareStatus::stopped(hash)),
                        Err(error) => set_service_error(view, error),
                    }
                }
            }
            Command::Shutdown => break,
        }
    }
    let tasks = jobs
        .into_values()
        .map(|job| {
            drop(job.commands);
            job.worker
        })
        .collect::<Vec<_>>();
    for worker in tasks {
        worker.await?;
    }
    Ok(())
}

fn spawn_job(
    job: SavedSeedJob,
    configurations: watch::Receiver<Configuration>,
    store: Arc<SeedJobStore>,
    view: Arc<Mutex<DesktopSharingView>>,
) -> JobHandle {
    let (commands, receive) = mpsc::channel(8);
    let worker = tokio::spawn(run_job(job, configurations, store, view, receive));
    JobHandle { commands, worker }
}

async fn run_job(
    job: SavedSeedJob,
    mut configurations: watch::Receiver<Configuration>,
    store: Arc<SeedJobStore>,
    view: Arc<Mutex<DesktopSharingView>>,
    mut commands: mpsc::Receiver<TorrentShareAction>,
) {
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
    loop {
        tokio::select! {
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

async fn close_seed(live: &mut Option<VerifiedSeed>) -> io::Result<()> {
    if let Some(seed) = live.take() {
        seed.close().await?;
    }
    Ok(())
}

async fn start_job(
    job: &SavedSeedJob,
    store: &Arc<SeedJobStore>,
    config: &Configuration,
    reason: StartReason,
    state: &mut TorrentShareStatus,
    live: &mut Option<VerifiedSeed>,
    view: &Mutex<DesktopSharingView>,
) {
    if state.snapshot.is_none() {
        let ledger = store.root().join(&job.info_hash);
        match super::seed::saved_snapshot(&ledger, &job.info_hash) {
            Ok(snapshot) => state.snapshot = Some(snapshot),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                state.failed(TorrentShareState::NeedsReview, error);
                publish(view, state);
                return;
            }
        }
    }
    match store.is_stopped(&job.info_hash) {
        Ok(true) => {
            state.stopped_in_place();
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
    if !config.settings.enabled && !store.root().join(&job.info_hash).exists() {
        state.failed(
            TorrentShareState::Unavailable,
            "Enable BitTorrent in Settings to share.",
        );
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
    let plan = job.plan_path.clone();
    let session = tokio::task::spawn_blocking(move || Session::open_plan(&plan))
        .await
        .map_err(io::Error::other)??;
    state.review = Some(session.saved_seed_review(job)?);
    session
        .seed_reviewed_rows(
            &job.workspace,
            Bytes::copy_from_slice(&job.metainfo),
            &job.rows,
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
            }),
        )
        .await
}

impl TorrentShareStatus {
    fn checking(info_hash: String) -> Self {
        Self {
            info_hash,
            review: None,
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

    fn stopped_in_place(&mut self) {
        self.state = TorrentShareState::Stopped;
        self.pending = false;
        self.resume_available = false;
        self.error = None;
    }

    fn update(&mut self, snapshot: SeedSnapshot, enabled: bool) {
        self.snapshot = Some(snapshot);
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
