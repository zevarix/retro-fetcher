//! Bounded BitTorrent jobs, one selected file list per approved parent.

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::thread;

use super::*;

const ACTIVE_JOBS: usize = 3;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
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
        let mut stats = TorrentBatchStats::empty(
            TorrentBatchState::FindingMetadata,
            group.members.iter().map(|member| member.file.size).sum(),
        );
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
        self.send(Event::Transfer(self.id, stats))?;
        let transfer = async {
            cache.verify_current()?;
            let listing = resolve(session, &first.file.info_hash, self.peers, self.cancel).await?;
            if let Some(name) = &listing.info.info().name {
                let name = String::from_utf8_lossy(name.as_ref());
                let label = name.chars().take(200).collect();
                self.send(Event::Parent(self.id, label))?;
            }
            self.run_selection(session, cache, group, &listing, &mut remaining, &mut stats)
                .await
        }
        .await;
        let failure = transfer.err();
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
                |error| io::Error::new(error.kind(), error.to_string()),
            );
            self.send(Event::Completed(
                self.id,
                index,
                member.received,
                Err(error),
            ))?;
        }
        stats.finish(state);
        self.send(Event::Transfer(self.id, stats))?;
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
        stats: &mut TorrentBatchStats,
    ) -> io::Result<()> {
        stats.state = TorrentBatchState::CheckingFiles;
        self.send(Event::Transfer(self.id, *stats))?;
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
                stats,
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
        stats: &mut TorrentBatchStats,
        metainfo: Option<&Bytes>,
    ) -> io::Result<()> {
        let mut last_piece = Instant::now();
        let mut complete = Vec::new();
        let mut previous = *stats;
        let mut finished_bytes = 0_u64;
        loop {
            check_stopped(self.cancel)?;
            let snapshot = job.stats();
            if let Some(error) = snapshot.error {
                return Err(io::Error::other(format!(
                    "Torrent transfer failed. {error}"
                )));
            }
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
                    last_piece = Instant::now();
                    member.received = bytes;
                    self.send(Event::Member(self.id, index, bytes))?;
                }
                if bytes == member.file.size {
                    complete.push(index);
                }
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
            if let Some(live) = snapshot.live {
                stats.down_bytes_per_second = live.download_speed.as_bytes();
                stats.up_bytes_per_second = live.upload_speed.as_bytes();
                stats.downloaded_this_run = live.snapshot.fetched_bytes;
                stats.connected = live.snapshot.peer_stats.live;
                stats.seeders = live.snapshot.peer_stats.live_seeders;
            }
            if *stats != previous {
                self.send(Event::Transfer(self.id, *stats))?;
                previous = *stats;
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
            if last_piece.elapsed() >= self.idle_limit {
                return Err(timed_out(
                    "No torrent pieces arrived. Retry when peers are available.",
                ));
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
mod union_tests {
    use super::*;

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
