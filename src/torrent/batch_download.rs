//! Bounded BitTorrent jobs, one selected file list per approved parent.

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::thread;

use super::*;

const ACTIVE_JOBS: usize = 3;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TorrentBatchState {
    FindingMetadata,
    CheckingFiles,
    Downloading,
    WaitingForPieces,
    Finished,
    Retry,
    Stopped,
}

impl TorrentBatchState {
    pub fn label(self) -> &'static str {
        match self {
            Self::FindingMetadata => "Finding metadata",
            Self::CheckingFiles => "Checking files",
            Self::Downloading => "Downloading",
            Self::WaitingForPieces => "Waiting for pieces",
            Self::Finished => "Finished",
            Self::Retry => "Retry incomplete files",
            Self::Stopped => "Stopped",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TorrentBatchStats {
    pub state: TorrentBatchState,
    /// Time of the live engine observation, before bounded event delivery.
    /// Absent during preparation or terminal transitions without a new sample.
    pub observed_at: Option<Instant>,
    pub received: u64,
    pub total: u64,
    pub downloaded_this_run: u64,
    pub down_bytes_per_second: u64,
    pub up_bytes_per_second: u64,
    pub connected: u32,
    pub seeders: u32,
}

impl TorrentBatchStats {
    fn empty(state: TorrentBatchState, total: u64) -> Self {
        Self {
            state,
            total,
            observed_at: None,
            received: 0,
            downloaded_this_run: 0,
            down_bytes_per_second: 0,
            up_bytes_per_second: 0,
            connected: 0,
            seeders: 0,
        }
    }

    fn finish(&mut self, state: TorrentBatchState) {
        self.state = state;
        self.observed_at = None;
        self.down_bytes_per_second = 0;
        self.up_bytes_per_second = 0;
        self.connected = 0;
        self.seeders = 0;
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TorrentBatchProgress<'a> {
    Queued {
        group: usize,
        index: usize,
        name: &'a str,
        size: u64,
    },
    Parent {
        group: usize,
        name: &'a str,
    },
    Transfer {
        group: usize,
        stats: TorrentBatchStats,
    },
    Member {
        group: usize,
        index: usize,
        received: u64,
    },
    Outcome {
        group: usize,
        index: usize,
        outcome: crate::download::RowOutcome,
    },
}

pub(crate) struct Group<'a> {
    pub(crate) members: Vec<DownloadMember<'a>>,
}

pub(crate) enum Event {
    Parent(usize, String),
    Transfer(usize, TorrentBatchStats),
    Member(usize, usize, u64),
    Completed(usize, usize, u64, io::Result<VerifiedTorrentMember>),
}

pub(crate) fn run(
    groups: &[Group<'_>],
    cache: &DirectoryAnchor,
    stopped: &AtomicBool,
    capture_metainfo: bool,
    mut observe: impl FnMut(Event) -> io::Result<()>,
) -> io::Result<()> {
    let cancel = AtomicBool::new(false);
    let next = AtomicUsize::new(0);
    #[cfg(test)]
    let fixture = tests::batch_fixture_peers();
    #[cfg(not(test))]
    let fixture: Option<Vec<SocketAddr>> = None;
    thread::scope(|scope| {
        let (send, receive) = mpsc::sync_channel(12);
        let mut workers = Vec::new();
        for _ in 0..ACTIVE_JOBS.min(groups.len()) {
            let send = send.clone();
            let next = &next;
            let cancel = &cancel;
            let fixture = fixture.as_deref();
            workers.push(
                thread::Builder::new()
                    .name("torrent-batch".into())
                    .spawn_scoped(scope, move || {
                        run_worker(groups, cache, cancel, capture_metainfo, next, send, fixture)
                    })?,
            );
        }
        drop(send);
        let result = loop {
            if stopped.load(Ordering::Relaxed) {
                cancel.store(true, Ordering::Relaxed);
            }
            match receive.recv_timeout(POLL_INTERVAL) {
                Ok(event) => {
                    if let Err(error) = observe(event) {
                        break Err(error);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break Ok(()),
            }
        };
        cancel.store(true, Ordering::Relaxed);
        drop(receive);
        let mut worker_result = Ok(());
        for worker in workers {
            match worker.join() {
                Ok(Ok(())) => {}
                Ok(Err(error)) => worker_result = Err(error),
                Err(_) => worker_result = Err(io::Error::other("Torrent download worker failed")),
            }
        }
        result.and(worker_result)
    })
}

fn run_worker(
    groups: &[Group<'_>],
    cache: &DirectoryAnchor,
    cancel: &AtomicBool,
    capture_metainfo: bool,
    next: &AtomicUsize,
    send: SyncSender<Event>,
    fixture: Option<&[SocketAddr]>,
) -> io::Result<()> {
    let runtime = runtime()?;
    runtime.block_on(async {
        let dht = fixture.is_none().then(ephemeral_dht_config);
        let session = start_session(cache.path(), dht).await?;
        while !cancel.load(Ordering::Relaxed) {
            let id = next.fetch_add(1, Ordering::Relaxed);
            let Some(group) = groups.get(id) else { break };
            let job = GroupJob {
                id,
                send: &send,
                cancel,
                capture_metainfo,
                peers: fixture.unwrap_or_default(),
                // rqbit's first reconnect waits 10 to 20 seconds with jitter.
                // Allow that retry plus scheduler overhead in loopback fixtures.
                idle_limit: if fixture.is_some() {
                    Duration::from_secs(30)
                } else {
                    TRANSFER_IDLE_TIMEOUT
                },
            };
            if let Err(error) = job.transfer(&session, cache, group).await
                && !cancel.load(Ordering::Relaxed)
            {
                session.stop().await;
                return Err(error);
            }
        }
        session.stop().await;
        Ok(())
    })
}

struct GroupJob<'a> {
    id: usize,
    send: &'a SyncSender<Event>,
    cancel: &'a AtomicBool,
    capture_metainfo: bool,
    peers: &'a [SocketAddr],
    idle_limit: Duration,
}

struct LiveObservation {
    received_bytes: u64,
    connected_peers: u32,
    seeders: u32,
}

struct GroupObservation {
    info_hash: String,
    selected_members: usize,
    started: Instant,
    last_progress: Option<Instant>,
    live: Option<LiveObservation>,
    stats: TorrentBatchStats,
}

impl GroupObservation {
    fn failure(&self, unfinished_members: usize) -> diagnostics::TorrentFailureDiagnostics {
        let millis = |duration: Duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX);
        diagnostics::TorrentFailureDiagnostics {
            info_hash: self.info_hash.clone(),
            phase: self.stats.state,
            elapsed_ms: millis(self.started.elapsed()),
            no_progress_ms: self.last_progress.map(|last| millis(last.elapsed())),
            connected_peers: self.live.as_ref().map(|live| live.connected_peers),
            seeders: self.live.as_ref().map(|live| live.seeders),
            received_bytes: self.live.as_ref().map(|live| live.received_bytes),
            verified_member_bytes: self.stats.received,
            selected_member_bytes: self.stats.total,
            selected_members: self.selected_members,
            unfinished_members,
        }
    }
}

struct Pending<'a> {
    file: &'a TorrentFile,
    received: u64,
}

impl GroupJob<'_> {
    fn send(&self, event: Event) -> io::Result<()> {
        self.send
            .send(event)
            .map_err(|_| io::Error::new(io::ErrorKind::Interrupted, "Torrent results closed"))
    }

    async fn transfer(
        &self,
        session: &Arc<Session>,
        cache: &DirectoryAnchor,
        group: &Group<'_>,
    ) -> io::Result<()> {
        let Some(first) = group.members.first() else {
            return Ok(());
        };
        let mut observation = GroupObservation {
            info_hash: first.file.info_hash.clone(),
            selected_members: group.members.len(),
            started: Instant::now(),
            last_progress: None,
            live: None,
            stats: TorrentBatchStats::empty(
                TorrentBatchState::FindingMetadata,
                group.members.iter().map(|member| member.file.size).sum(),
            ),
        };
        let mut remaining: BTreeMap<_, _> = group
            .members
            .iter()
            .map(|member| {
                (
                    member.file.index,
                    Pending {
                        file: member.file,
                        received: 0,
                    },
                )
            })
            .collect();
        self.send(Event::Transfer(self.id, observation.stats))?;
        let transfer = async {
            cache.verify_current()?;
            let listing = resolve(session, &first.file.info_hash, self.peers, self.cancel).await?;
            if let Some(name) = &listing.info.info().name {
                let name = String::from_utf8_lossy(name.as_ref());
                let label = name.chars().take(200).collect();
                self.send(Event::Parent(self.id, label))?;
            }
            self.run_selection(
                session,
                cache,
                group,
                &listing,
                &mut remaining,
                &mut observation,
            )
            .await
        }
        .await;
        let failure = transfer.err().map(|error| {
            diagnostics::with_diagnostics(error, observation.failure(remaining.len()))
        });
        let state = if self.cancel.load(Ordering::Relaxed) {
            TorrentBatchState::Stopped
        } else if failure.is_some() || !remaining.is_empty() {
            TorrentBatchState::Retry
        } else {
            TorrentBatchState::Finished
        };
        let all_reported = remaining.is_empty();
        for (index, member) in remaining {
            let error = failure.as_ref().map_or_else(
                || io::Error::other("The torrent stopped before this file was complete"),
                diagnostics::copy_error,
            );
            self.send(Event::Completed(
                self.id,
                index,
                member.received,
                Err(error),
            ))?;
        }
        observation.stats.finish(state);
        self.send(Event::Transfer(self.id, observation.stats))?;
        if all_reported && let Some(error) = failure {
            return Err(error);
        }
        Ok(())
    }

    async fn run_selection(
        &self,
        session: &Arc<Session>,
        cache: &DirectoryAnchor,
        group: &Group<'_>,
        listing: &ListOnlyResponse,
        remaining: &mut BTreeMap<usize, Pending<'_>>,
        observation: &mut GroupObservation,
    ) -> io::Result<()> {
        observation.stats.state = TorrentBatchState::CheckingFiles;
        self.send(Event::Transfer(self.id, observation.stats))?;
        let mut storage = storage::batch::BatchStaging::new(cache, listing)?;
        let review = piece_review::PieceReview::new(listing)?;
        let reviewed = reviewed_union(group)?;
        let approved = review.approved(&reviewed);
        let coverage = review.cover(&approved);
        for member in &group.members {
            check_stopped(self.cancel)?;
            let allow = review.exact(member.file).and_then(|_| {
                if member.reviewed_members.is_some()
                    && coverage
                        .as_ref()
                        .and_then(|pieces| pieces.covering(member.file.index))
                        .is_none()
                {
                    return Err(invalid(
                        "Torrent boundary pieces include bytes outside the reviewed files",
                    ));
                }
                storage.admit(member.file)
            });
            if let Err(error) = allow {
                remaining.remove(&member.file.index);
                self.send(Event::Completed(self.id, member.file.index, 0, Err(error)))?;
            }
        }
        if remaining.is_empty() {
            return Ok(());
        }
        let staging = Arc::new(storage);
        let options = AddTorrentOptions {
            only_files: Some(remaining.keys().copied().collect()),
            initial_peers: Some(
                listing
                    .seen_peers
                    .iter()
                    .copied()
                    .take(PEER_LIMIT)
                    .collect(),
            ),
            storage_factory: Some(staging.factory()),
            paused: true,
            disable_trackers: true,
            ..Default::default()
        };
        let run = async {
            check_stopped(self.cancel)?;
            let session_for_add = session.clone();
            let torrent_bytes = listing.torrent_bytes.clone();
            let mut add = tokio::spawn(async move {
                session_for_add
                    .add_torrent(AddTorrent::from_bytes(torrent_bytes), Some(options))
                    .await
            });
            let result = wait_task(&mut add, METADATA_TIMEOUT, self.cancel)
                .await
                .map_err(|error| {
                    timeout_context(error, "Timed out preparing the torrent transfer.")
                })?
                .map_err(io::Error::other)?;
            let AddTorrentResponse::Added(_, handle) = result else {
                return Err(invalid(
                    "The BitTorrent engine did not prepare a new transfer",
                ));
            };
            wait_until(
                handle.wait_until_initialized(),
                TRANSFER_IDLE_TIMEOUT,
                self.cancel,
            )
            .await
            .map_err(|error| {
                timeout_context(error, "Timed out checking the existing torrent data.")
            })?
            .map_err(io::Error::other)?;
            if !handle.stats().finished {
                session.unpause(&handle).await.map_err(io::Error::other)?;
            }
            self.receive(
                &handle,
                &staging,
                remaining,
                observation,
                self.capture_metainfo.then_some(&listing.torrent_bytes),
            )
            .await
        }
        .await;
        let id = TorrentIdOrHash::Hash(listing.info_hash);
        let detach = if session.get(id).is_some() {
            session.delete(id, false).await.map_err(io::Error::other)
        } else {
            Ok(())
        };
        staging.sync()?;
        detach?;
        run
    }

    async fn receive(
        &self,
        job: &librqbit::ManagedTorrent,
        staging: &storage::batch::BatchStaging,
        remaining: &mut BTreeMap<usize, Pending<'_>>,
        observation: &mut GroupObservation,
        metainfo: Option<&Bytes>,
    ) -> io::Result<()> {
        let mut last_piece = Instant::now();
        observation.last_progress = Some(last_piece);
        let mut complete = Vec::new();
        let mut progressed = Vec::new();
        let mut previous = observation.stats;
        let mut finished_bytes = 0_u64;
        loop {
            check_stopped(self.cancel)?;
            let snapshot = job.stats();
            let observed_at = Instant::now();
            observation.live = snapshot.live.as_ref().map(|live| LiveObservation {
                received_bytes: live.snapshot.fetched_bytes,
                connected_peers: live.snapshot.peer_stats.live,
                seeders: live.snapshot.peer_stats.live_seeders,
            });
            if let Some(error) = snapshot.error {
                return Err(diagnostics::with_diagnostics(
                    io::Error::other(format!("Torrent transfer failed. {error}")),
                    observation.failure(remaining.len()),
                ));
            }
            let stats = &mut observation.stats;
            let mut received = finished_bytes;
            for (&index, member) in remaining.iter_mut() {
                let bytes = snapshot
                    .file_progress
                    .get(index)
                    .copied()
                    .unwrap_or(0)
                    .min(member.file.size);
                received += bytes;
                if bytes > member.received {
                    member.received = bytes;
                    progressed.push((index, bytes));
                }
                if bytes == member.file.size {
                    complete.push(index);
                }
            }
            if !progressed.is_empty() {
                last_piece = Instant::now();
                observation.last_progress = Some(last_piece);
            }
            stats.received = received;
            stats.state = if last_piece.elapsed() >= Duration::from_secs(3)
                || snapshot
                    .live
                    .as_ref()
                    .is_some_and(|live| live.snapshot.peer_stats.live == 0)
            {
                TorrentBatchState::WaitingForPieces
            } else {
                TorrentBatchState::Downloading
            };
            stats.observed_at = snapshot.live.as_ref().map(|_| observed_at);
            if let Some(live) = snapshot.live {
                stats.down_bytes_per_second = live.download_speed.as_bytes();
                stats.up_bytes_per_second = live.upload_speed.as_bytes();
                stats.downloaded_this_run = live.snapshot.fetched_bytes;
                stats.connected = live.snapshot.peer_stats.live;
                stats.seeders = live.snapshot.peer_stats.live_seeders;
            }
            let stats = *stats;
            // Notifications and completion publication can block behind the bounded
            // consumer queue. Decide idle failure from this fresh engine sample
            // before sending them, then sample again after any such backpressure.
            if last_piece.elapsed() >= self.idle_limit {
                return Err(diagnostics::with_diagnostics(
                    timed_out(format!(
                        "No additional verified progress for selected torrent files for {} seconds. Partial data is retained; review the unfinished files before retrying.",
                        self.idle_limit.as_secs()
                    )),
                    observation.failure(remaining.len()),
                ));
            }
            for (index, bytes) in progressed.drain(..) {
                self.send(Event::Member(self.id, index, bytes))?;
            }
            if stats != previous {
                self.send(Event::Transfer(self.id, stats))?;
                previous = stats;
            }
            for index in complete.drain(..) {
                let member = remaining.remove(&index).unwrap();
                let verified = staging.complete(member.file, metainfo.cloned());
                finished_bytes += member.received;
                self.send(Event::Completed(self.id, index, member.received, verified))?;
            }
            if remaining.is_empty() {
                return Ok(());
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
}

/// Combine only files explicitly reviewed for this parent. Multiple selected
/// targets may carry disjoint approved companions; none may expand the union
/// from metadata discovered after approval.
fn reviewed_union<'a>(group: &Group<'a>) -> io::Result<Vec<&'a TorrentFile>> {
    let mut members = BTreeMap::new();
    let mut seen_slices = HashSet::new();
    for member in &group.members {
        let Some(reviewed) = member.reviewed_members else {
            continue;
        };
        // The shared run projection reuses one immutable slice for many targets.
        // Skip repeated traversal of that same slice; file equality below remains
        // authoritative when separate catalog slices contain the same member.
        if !seen_slices.insert((reviewed.as_ptr(), reviewed.len())) {
            continue;
        }
        for &file in reviewed {
            if file.info_hash != member.file.info_hash {
                return Err(invalid("Reviewed torrent member belongs to another parent"));
            }
            if let Some(previous) = members.insert(file.index, file)
                && previous != file
            {
                return Err(invalid("Reviewed torrent member identity is inconsistent"));
            }
            if members.len() > crate::plan::MAX_TORRENT_REVIEW_MEMBERS {
                return Err(invalid("Combined torrent review member limit exceeded"));
            }
        }
    }
    Ok(members.into_values().collect())
}

#[cfg(test)]
mod receive_tests {
    use std::fs;
    use std::io::Read;

    use librqbit::spawn_utils::BlockingSpawner;
    use librqbit::{CreateTorrentOptions, create_torrent};

    use super::*;

    #[derive(Clone, Copy, Debug)]
    enum PendingResult {
        Complete,
        Partial,
    }

    #[test]
    fn refreshes_progress_after_slow_completion_consumption() -> anyhow::Result<()> {
        for pending_result in [PendingResult::Complete, PendingResult::Partial] {
            check_slow_completion(pending_result)?;
        }
        Ok(())
    }

    fn check_slow_completion(pending_result: PendingResult) -> anyhow::Result<()> {
        const PIECE: usize = 16 * 1024;
        // One consumed completion plus twelve queued completions still leaves
        // a fourteenth send blocked on the production-sized event channel.
        const CACHED_MEMBERS: usize = 14;
        let idle_limit = Duration::from_millis(250);
        let temporary = tempfile::tempdir()?;
        let input = temporary.path().join("input");
        let output = temporary.path().join("cache");
        fs::create_dir(&input)?;
        fs::create_dir(&output)?;
        let mut expected = BTreeMap::new();
        for index in 0..CACHED_MEMBERS {
            expected.insert(format!("cached-{index:02}.bin"), vec![71; PIECE]);
        }
        expected.insert("pending.bin".to_owned(), vec![173; PIECE * 2]);
        for (name, bytes) in &expected {
            fs::write(input.join(name), bytes)?;
        }
        let runtime = runtime()?;
        let (session, seed, handle, staging, files, pending) = runtime.block_on(async {
            let torrent = create_torrent(
                &input,
                CreateTorrentOptions {
                    piece_length: Some(PIECE.try_into()?),
                    ..Default::default()
                },
                &BlockingSpawner::new(1),
            )
            .await?;
            let metainfo = torrent.as_bytes()?;
            let session = start_session(&output, None).await?;
            let AddTorrentResponse::ListOnly(listing) = session
                .add_torrent(
                    AddTorrent::from_bytes(metainfo.clone()),
                    Some(AddTorrentOptions {
                        list_only: true,
                        disable_trackers: true,
                        ..Default::default()
                    }),
                )
                .await?
            else {
                anyhow::bail!("Owned torrent listing was not returned");
            };
            let files: Vec<_> = expected
                .keys()
                .map(|name| selected_file_by_path(&listing, name))
                .collect::<io::Result<_>>()?;
            let pending = selected_file_by_path(&listing, "pending.bin")?;
            let cache = DirectoryAnchor::open(&output)?;
            let mut staging = storage::batch::BatchStaging::new(&cache, &listing)?;
            for file in &files {
                staging.admit(file)?;
                if file.index != pending.index {
                    fs::write(
                        output
                            .join(format!("torrent-{}-{}", file.info_hash, file.index))
                            .join("member.partial"),
                        &expected[&file.path],
                    )?;
                }
            }
            let selected_seed_files = match pending_result {
                PendingResult::Complete => None,
                PendingResult::Partial => {
                    let mut incomplete = expected["pending.bin"].clone();
                    incomplete[PIECE..].fill(0);
                    fs::write(input.join("pending.bin"), incomplete)?;
                    Some(
                        files
                            .iter()
                            .filter(|file| file.index != pending.index)
                            .map(|file| file.index)
                            .collect(),
                    )
                }
            };
            let (seed, peer) = super::super::tests::start_fixture_seeder_selected(
                &input,
                metainfo.clone(),
                selected_seed_files,
            )
            .await?;
            let staging = Arc::new(staging);
            let handle = session
                .add_torrent(
                    AddTorrent::from_bytes(metainfo),
                    Some(AddTorrentOptions {
                        only_files: Some(files.iter().map(|file| file.index).collect()),
                        initial_peers: Some(vec![peer]),
                        storage_factory: Some(staging.factory()),
                        paused: true,
                        disable_trackers: true,
                        ..Default::default()
                    }),
                )
                .await?
                .into_handle()
                .ok_or_else(|| anyhow::anyhow!("Owned receiver was not created"))?;
            tokio::time::timeout(Duration::from_secs(10), handle.wait_until_initialized())
                .await??;
            let initial = handle.stats();
            for file in &files {
                assert_eq!(
                    initial.file_progress[file.index],
                    if file.index == pending.index {
                        0
                    } else {
                        file.size
                    },
                    "The receiver must begin with only the owned cached members"
                );
            }
            Ok::<_, anyhow::Error>((session, seed, handle, staging, files, pending))
        })?;
        let cancel = AtomicBool::new(false);
        let mut remaining: BTreeMap<_, _> = files
            .iter()
            .map(|file| (file.index, Pending { file, received: 0 }))
            .collect();
        let mut observation = GroupObservation {
            info_hash: pending.info_hash.clone(),
            selected_members: files.len(),
            started: Instant::now(),
            last_progress: None,
            live: None,
            stats: TorrentBatchStats::empty(
                TorrentBatchState::CheckingFiles,
                files.iter().map(|file| file.size).sum(),
            ),
        };
        let (send, receive) = mpsc::sync_channel(12);
        let mut completed = BTreeMap::new();
        let mut released = None;
        let result = thread::scope(|scope| {
            let runtime = &runtime;
            let handle = &handle;
            let staging = &staging;
            let remaining = &mut remaining;
            let observation = &mut observation;
            let cancel = &cancel;
            let worker = scope.spawn(move || {
                let job = GroupJob {
                    id: 0,
                    send: &send,
                    cancel,
                    capture_metainfo: false,
                    peers: &[],
                    idle_limit,
                };
                runtime.block_on(job.receive(handle, staging, remaining, observation, None))
            });
            let consume = (|| -> anyhow::Result<()> {
                loop {
                    match receive.recv_timeout(Duration::from_secs(15)) {
                        Ok(Event::Completed(_, index, _, member)) => {
                            let mut member = member?;
                            let mut bytes = Vec::new();
                            member.file.read_to_end(&mut bytes)?;
                            anyhow::ensure!(
                                completed.insert(index, bytes).is_none(),
                                "A completed member was emitted twice"
                            );
                            if released.is_none() {
                                let held = Instant::now();
                                runtime.block_on(session.unpause(handle))?;
                                let required = match pending_result {
                                    PendingResult::Complete => pending.size,
                                    PendingResult::Partial => u64::try_from(PIECE)?,
                                };
                                while handle.stats().file_progress[pending.index] < required {
                                    anyhow::ensure!(
                                        held.elapsed() < Duration::from_secs(10),
                                        "The loopback peer did not make the required real progress"
                                    );
                                    thread::sleep(Duration::from_millis(10));
                                }
                                // Keep the completion consumer blocked beyond the idle
                                // limit even when the owned loopback transfer is fast.
                                thread::sleep(
                                    idle_limit.saturating_mul(3).saturating_sub(held.elapsed()),
                                );
                                released = Some(Instant::now());
                            }
                        }
                        Ok(_) => {}
                        Err(RecvTimeoutError::Disconnected) => return Ok(()),
                        Err(RecvTimeoutError::Timeout) => {
                            anyhow::bail!("The owned receiver did not finish");
                        }
                    }
                }
            })();
            if consume.is_err() {
                cancel.store(true, Ordering::Relaxed);
            }
            // Release any blocked sender before joining, including fixture failure.
            drop(receive);
            let transfer = worker
                .join()
                .map_err(|_| anyhow::anyhow!("Owned receiver worker panicked"))?;
            consume?;
            Ok::<_, anyhow::Error>(transfer)
        });
        runtime.block_on(async {
            session.stop().await;
            seed.stop().await;
        });
        let transfer = result?;
        let released = released.expect("The completed-member consumer must have blocked");
        assert!(
            observation
                .last_progress
                .is_some_and(|last| last >= released),
            "case {pending_result:?}: real progress during backpressure was never refreshed; receiver result: {transfer:?}"
        );
        for file in files.iter().filter(|file| file.index != pending.index) {
            assert_eq!(
                completed.get(&file.index),
                Some(&expected[&file.path]),
                "case {pending_result:?}: a cached member changed"
            );
        }
        match pending_result {
            PendingResult::Complete => {
                transfer?;
                assert!(remaining.is_empty());
                assert_eq!(completed.len(), files.len());
                assert_eq!(completed[&pending.index], expected["pending.bin"]);
            }
            PendingResult::Partial => {
                let error = transfer.expect_err("An actually stalled remainder must time out");
                assert_eq!(error.kind(), io::ErrorKind::TimedOut);
                assert_eq!(completed.len(), CACHED_MEMBERS);
                assert_eq!(remaining[&pending.index].received, u64::try_from(PIECE)?);
                let diagnostic = diagnostics::failure_diagnostics(&error)
                    .expect("The current failure observation must be retained");
                assert_eq!(diagnostic.unfinished_members, 1);
                assert_eq!(
                    diagnostic.verified_member_bytes,
                    u64::try_from((CACHED_MEMBERS + 1) * PIECE)?
                );
                assert!(diagnostic.received_bytes.is_some_and(|bytes| bytes > 0));
                assert!(
                    diagnostic
                        .no_progress_ms
                        .is_some_and(|idle| { u128::from(idle) >= idle_limit.as_millis() })
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod union_tests {
    use super::*;

    #[test]
    fn failure_observation_distinguishes_unknown_live_stats_from_known_zeroes() {
        let mut observed = GroupObservation {
            info_hash: "a".repeat(40),
            selected_members: 2,
            started: Instant::now() - Duration::from_secs(5),
            last_progress: None,
            live: None,
            stats: TorrentBatchStats::empty(TorrentBatchState::FindingMetadata, 24),
        };
        let unknown = observed.failure(2);
        assert_eq!(unknown.connected_peers, None);
        assert_eq!(unknown.seeders, None);
        assert_eq!(unknown.received_bytes, None);
        assert_eq!(unknown.no_progress_ms, None);
        assert!(unknown.elapsed_ms >= 5_000);
        observed.stats.state = TorrentBatchState::WaitingForPieces;
        observed.stats.received = 12;
        observed.last_progress = Some(Instant::now() - Duration::from_secs(3));
        observed.live = Some(LiveObservation {
            received_bytes: 20,
            connected_peers: 0,
            seeders: 0,
        });
        let known = observed.failure(1);
        assert_eq!(known.connected_peers, Some(0));
        assert_eq!(known.seeders, Some(0));
        assert_eq!(known.received_bytes, Some(20));
        assert_eq!(known.verified_member_bytes, 12);
        assert_eq!(known.selected_member_bytes, 24);
        assert_eq!(known.selected_members, 2);
        assert_eq!(known.unfinished_members, 1);
        assert!(
            known
                .no_progress_ms
                .is_some_and(|idle| idle >= 3_000 && idle < known.elapsed_ms)
        );
    }

    #[test]
    fn distinct_reviewed_slices_cover_only_their_approved_pieces() -> io::Result<()> {
        let listing = piece_review::tests::listing(&[
            ("first.bin", 4, ""),
            ("first-companion.bin", 4, ""),
            ("second.bin", 4, ""),
            ("second-companion.bin", 4, ""),
            ("excluded.bin", 4, ""),
            ("unapproved-boundary.bin", 4, ""),
        ]);
        let files: Vec<_> = [
            "first.bin",
            "first-companion.bin",
            "second.bin",
            "second-companion.bin",
            "excluded.bin",
            "unapproved-boundary.bin",
        ]
        .into_iter()
        .enumerate()
        .map(|(index, path)| TorrentFile {
            info_hash: listing.info_hash.as_string(),
            index,
            path: path.into(),
            size: 4,
        })
        .collect();
        let first = [&files[0], &files[1]];
        let second = [&files[2], &files[3]];
        let excluded = [&files[4]];
        let group = Group {
            members: vec![
                DownloadMember {
                    file: &files[0],
                    reviewed_members: Some(&first),
                },
                DownloadMember {
                    file: &files[2],
                    reviewed_members: Some(&second),
                },
                DownloadMember {
                    file: &files[4],
                    reviewed_members: Some(&excluded),
                },
                DownloadMember {
                    file: &files[1],
                    reviewed_members: Some(&first),
                },
            ],
        };
        let union = reviewed_union(&group)?;
        assert_eq!(
            union.iter().map(|file| file.index).collect::<Vec<_>>(),
            [0, 1, 2, 3, 4]
        );
        let review = piece_review::PieceReview::new(&listing)?;
        let approved = review.approved(&union);
        let coverage = review
            .cover(&approved)
            .expect("Valid reviewed member order");
        assert_eq!(coverage.covering(0).map(|(range, _)| range), Some(0..8));
        assert_eq!(coverage.covering(2).map(|(range, _)| range), Some(8..16));
        assert!(
            coverage.covering(4).is_none(),
            "Unapproved boundary must remain unavailable"
        );
        Ok(())
    }

    #[test]
    fn rejects_conflicting_reviewed_metadata_without_widening_approval() {
        let first = TorrentFile {
            info_hash: "a".repeat(40),
            index: 0,
            path: "first.bin".into(),
            size: 4,
        };
        let wrong = TorrentFile {
            path: "other.bin".into(),
            ..first.clone()
        };
        let a = [&first];
        let b = [&wrong];
        let group = Group {
            members: vec![
                DownloadMember {
                    file: &first,
                    reviewed_members: Some(&a),
                },
                DownloadMember {
                    file: &first,
                    reviewed_members: Some(&b),
                },
            ],
        };
        assert!(
            reviewed_union(&group)
                .unwrap_err()
                .to_string()
                .contains("inconsistent")
        );
    }
}
