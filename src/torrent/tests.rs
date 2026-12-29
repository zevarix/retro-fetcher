use std::cell::{Cell, RefCell};
use std::fs;
use std::io::{Read, Seek, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::num::{NonZeroU32, NonZeroU64};
use std::process::{Command, Stdio};

use librqbit::limits::LimitsConfig;
use librqbit::spawn_utils::BlockingSpawner;
use librqbit::{CreateTorrentOptions, ListenerOptions, create_torrent};
use sha2::{Digest, Sha256};

use super::*;
use crate::application::{
    self, CompletedTorrent, DesktopSharing, DesktopSharingSettings, DownloadSelection, RatioLimit,
    SeedIntent, SeedOptions, SourcePreferences, TorrentShareAction, TorrentShareState,
    TorrentShareStatus,
};
use crate::download::{self, RecoveryFailure, RowOutcome};
use crate::plan::{Plan, ProviderLocator};

struct LoopbackFixture {
    peer: Option<SocketAddr>,
    stop_after_piece: bool,
    first_progress: Cell<Option<u64>>,
}

thread_local! {
    static BATCH_PEERS: RefCell<Option<Vec<SocketAddr>>> = const { RefCell::new(None) };
    static FIXTURE: RefCell<Option<LoopbackFixture>> = const { RefCell::new(None) };
}

pub(super) fn batch_fixture_peers() -> Option<Vec<SocketAddr>> {
    BATCH_PEERS.with_borrow(Clone::clone).or_else(|| {
        FIXTURE.with_borrow(|fixture| {
            fixture
                .as_ref()
                .map(|fixture| fixture.peer.as_slice().to_vec())
        })
    })
}

pub(super) fn fetch_from_loopback_fixture(
    session: &mut DownloadSession,
    member: DownloadMember<'_>,
    cache: &DirectoryAnchor,
    stopped: &AtomicBool,
    progress: &mut impl FnMut(TransferUpdate) -> io::Result<()>,
    capture_metainfo: bool,
) -> Option<io::Result<VerifiedTorrentMember>> {
    FIXTURE.with_borrow(|fixture| {
        let fixture = fixture.as_ref()?;
        Some(session.fetch_with_discovery(
            member,
            cache,
            stopped,
            &mut |update| {
                let TransferUpdate::Bytes(bytes, total) = update else {
                    return progress(update);
                };
                if fixture.first_progress.get().is_none() {
                    fixture.first_progress.set(Some(bytes));
                }
                progress(TransferUpdate::Bytes(bytes, total))?;
                if fixture.stop_after_piece && (1..total).contains(&bytes) {
                    stopped.store(true, Ordering::Relaxed);
                }
                Ok(())
            },
            capture_metainfo,
            Some(fixture.peer.as_slice()),
        ))
    })
}

#[test]
fn reuses_parent_metadata_for_later_reviewed_members() -> anyhow::Result<()> {
    let temporary = tempfile::tempdir()?;
    let input = temporary.path().join("input");
    let output = temporary.path().join("output");
    fs::create_dir(&input)?;
    fs::create_dir(&output)?;
    let cache = DirectoryAnchor::open(&output)?;
    let names = ["first.bin", "second.bin", "excluded.bin"];
    let expected = [vec![41; 32_768], vec![73; 32_768], vec![7; 32_769]];
    for (name, bytes) in names.into_iter().zip(&expected) {
        fs::write(input.join(name), bytes)?;
    }

    let seed_runtime = runtime()?;
    let (seed, peer, listing) = seed_runtime.block_on(async {
        let torrent = create_torrent(
            &input,
            CreateTorrentOptions {
                piece_length: Some(16 * 1024),
                ..Default::default()
            },
            &BlockingSpawner::new(1),
        )
        .await?;
        let (seed, peer) = start_fixture_seeder(&input, torrent.as_bytes()?).await?;
        let discovery = start_session(cache.path(), None).await?;
        let listing = resolve(
            &discovery,
            &torrent.info_hash().as_string(),
            &[peer],
            &AtomicBool::new(false),
        )
        .await?;
        discovery.stop().await;
        Ok::<_, anyhow::Error>((seed, peer, listing))
    })?;

    let stopped = AtomicBool::new(false);
    let first = selected_file_by_path(&listing, names[0])?;
    let second = selected_file_by_path(&listing, names[1])?;
    let excluded = selected_file_by_path(&listing, names[2])?;
    let reviewed = [&first, &second, &excluded];
    let mut session = DownloadSession::default();
    let mut searches = 0;
    let mut progress = |update| {
        if matches!(
            update,
            TransferUpdate::Torrent(TorrentDownloadStatus::FindingMetadata)
        ) {
            searches += 1;
        }
        Ok(())
    };

    for (file, expected) in [&first, &second].into_iter().zip(&expected) {
        let mut member = session.fetch_with_discovery(
            DownloadMember {
                file,
                reviewed_members: Some(&reviewed),
            },
            &cache,
            &stopped,
            &mut progress,
            true,
            Some(&[peer]),
        )?;
        let mut received = Vec::new();
        member.file.read_to_end(&mut received)?;
        assert_eq!(&received, expected);
        assert_eq!(member.metainfo.as_ref(), Some(&listing.torrent_bytes));
    }
    assert_eq!(searches, 1);
    assert!(
        !output
            .join(format!("torrent-{}-{}", excluded.info_hash, excluded.index))
            .exists()
    );
    drop(session);
    seed_runtime.block_on(seed.stop());
    Ok(())
}

#[test]
fn rejected_handshake_does_not_stall_an_accepted_peer() -> anyhow::Result<()> {
    let temporary = tempfile::tempdir()?;
    let input = temporary.path().join("seed");
    fs::create_dir(&input)?;
    fs::write(input.join("owned.bin"), b"Owned handshake fixture")?;
    let seed_runtime = runtime()?;
    let (seed, address, hash) = seed_runtime.block_on(async {
        let torrent = create_torrent(
            &input,
            CreateTorrentOptions {
                piece_length: Some(16 * 1024),
                ..Default::default()
            },
            &BlockingSpawner::new(1),
        )
        .await?;
        let hash: [u8; 20] = hex::decode(torrent.info_hash().as_string())?
            .try_into()
            .unwrap();
        let (seed, address) = start_fixture_seeder(&input, torrent.as_bytes()?).await?;
        Ok::<_, anyhow::Error>((seed, address, hash))
    })?;

    let result = (|| -> anyhow::Result<()> {
        let mut handshake = [0; 68];
        handshake[0] = 19;
        handshake[1..20].copy_from_slice(b"BitTorrent protocol");
        handshake[28..48].copy_from_slice(&hash);
        handshake[48..68].copy_from_slice(b"-RF0001-012345678901");

        let mut accepted = TcpStream::connect_timeout(&address, Duration::from_secs(3))?;
        accepted.set_read_timeout(Some(Duration::from_secs(5)))?;
        accepted.set_write_timeout(Some(Duration::from_secs(3)))?;
        // Leave this accepted connection waiting for the rest of its handshake.
        accepted.write_all(&handshake[..20])?;

        let mut rejected = TcpStream::connect_timeout(&address, Duration::from_secs(3))?;
        rejected.set_read_timeout(Some(Duration::from_secs(5)))?;
        rejected.set_write_timeout(Some(Duration::from_secs(3)))?;
        let mut wrong_hash = handshake;
        wrong_hash[28] ^= 1;
        wrong_hash[67] = b'2';
        rejected.write_all(&wrong_hash)?;
        // A close proves rejection completed before the valid handshake becomes
        // ready. No third connection may wake the listener's accept branch.
        match rejected.read(&mut [0; 1]) {
            Ok(0) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
                ) => {}
            result => anyhow::bail!("The wrong-info-hash peer was not rejected: {result:?}"),
        }

        accepted.write_all(&handshake[20..])?;
        let mut reply = [0; 68];
        accepted.read_exact(&mut reply).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("The accepted peer stalled after another handshake was rejected: {error}"),
            )
        })?;
        anyhow::ensure!(
            reply[0] == 19 && &reply[1..20] == b"BitTorrent protocol",
            "The accepted peer did not receive a BitTorrent handshake",
        );
        anyhow::ensure!(
            reply[28..48] == hash,
            "The accepted peer received a different torrent identity",
        );
        Ok(())
    })();
    seed_runtime.block_on(seed.stop());
    result
}

#[test]
fn verifies_healthy_members_before_a_stalled_sibling() -> anyhow::Result<()> {
    let temporary = tempfile::tempdir()?;
    let input = temporary.path().join("torrent");
    let other_input = temporary.path().join("another-torrent");
    fs::create_dir(&other_input)?;
    let staging = temporary.path().join("inspection");
    fs::create_dir(&input)?;
    fs::create_dir(&staging)?;
    let missing = vec![19; 65_536];
    let healthy = vec![241; 65_536 + 31];
    fs::write(input.join("missing.bin"), &missing)?;
    fs::write(input.join("healthy.bin"), &healthy)?;
    let independent = vec![51; 65_536 + 93];
    fs::write(other_input.join("independent.bin"), &independent)?;
    let seed_runtime = runtime()?;
    let (seed, peer, missing_file, healthy_file, other_seed, other_peer, other_file, metainfo) =
        seed_runtime.block_on(async {
            let torrent = create_torrent(
                &input,
                CreateTorrentOptions {
                    piece_length: Some(16 * 1024),
                    ..Default::default()
                },
                &BlockingSpawner::new(1),
            )
            .await?;
            let hash = torrent.info_hash().as_string();
            let (full_seed, full_peer) = start_fixture_seeder(&input, torrent.as_bytes()?).await?;
            let discovery = start_session(&staging, None).await?;
            let listing = resolve(&discovery, &hash, &[full_peer], &AtomicBool::new(false)).await?;
            let missing_file = selected_file_by_path(&listing, "missing.bin")?;
            let healthy_file = selected_file_by_path(&listing, "healthy.bin")?;
            let other = create_torrent(
                &other_input,
                CreateTorrentOptions {
                    piece_length: Some(16 * 1024),
                    ..Default::default()
                },
                &BlockingSpawner::new(1),
            )
            .await?;
            let (other_seed, other_peer) =
                start_fixture_seeder(&other_input, other.as_bytes()?).await?;
            let other_listing = resolve(
                &discovery,
                &other.info_hash().as_string(),
                &[other_peer],
                &AtomicBool::new(false),
            )
            .await?;
            let other_file = selected_file_by_path(&other_listing, "independent.bin")?;
            discovery.stop().await;
            full_seed.stop().await;
            drop(full_seed);

            // Corrupt an interior piece. The boundary bytes remain available for
            // the healthy member regardless of the filesystem's listing order.
            let mut bad = missing.clone();
            bad[16_384..49_152].fill(0);
            fs::write(input.join("missing.bin"), bad)?;
            let (seed, peer) = start_fixture_seeder_selected(
                &input,
                torrent.as_bytes()?,
                Some(vec![healthy_file.index]),
            )
            .await?;
            Ok::<_, anyhow::Error>((
                seed,
                peer,
                missing_file,
                healthy_file,
                other_seed,
                other_peer,
                other_file,
                torrent.as_bytes()?,
            ))
        })?;

    let initial = temporary.path().join("initial.json");
    let missing_hash = hex::encode(Sha256::digest(&missing));
    let healthy_hash = hex::encode(Sha256::digest(&healthy));
    let other_hash = hex::encode(Sha256::digest(&independent));
    save_plan_members(
        &initial,
        &[
            ("missing.bin", &missing_file, &missing_hash),
            ("healthy.bin", &healthy_file, &healthy_hash),
            ("independent.bin", &other_file, &other_hash),
        ],
    )?;
    let plan_path = temporary.path().join("reviewed.json");
    let mut plan = Plan::open(&initial)?;
    plan.set_torrent_piece_review(vec![missing_file.clone(), healthy_file, other_file], vec![])?;
    plan.save(&plan_path)?;
    let (plan, fingerprint) = Plan::open_with_fingerprint(&plan_path)?;
    let workspace = temporary.path().join("workspace");
    BATCH_PEERS.with_borrow_mut(|peers| *peers = Some(vec![peer, other_peer]));
    let mut finished = Vec::new();
    let mut current = 0;
    let mut diagnostics = Vec::new();
    let transfer = download::run_selection(
        &plan,
        &fingerprint,
        &workspace,
        download::RunSelection::All,
        &[],
        &AtomicBool::new(false),
        download::DownloadReporter {
            storage_readers: None,
            output: &mut diagnostics,
            on_torrent_completed: None,
            on_progress: Some(&mut |event| match event {
                download::DownloadProgress::RowStarted { row, .. } => current = row,
                download::DownloadProgress::RowFinished { outcome, .. } => {
                    finished.push((current, outcome));
                }
                _ => {}
            }),
        },
    );
    assert!(transfer.is_err());
    assert_eq!(
        finished.last(),
        Some(&(1, RowOutcome::Failed)),
        "{}",
        String::from_utf8_lossy(&diagnostics),
    );
    finished.sort_unstable_by_key(|(row, _)| *row);
    assert_eq!(
        finished,
        [
            (1, RowOutcome::Failed),
            (2, RowOutcome::Verified),
            (3, RowOutcome::Verified)
        ],
        "{}",
        String::from_utf8_lossy(&diagnostics)
    );
    let status = download::workspace_status(&plan, &fingerprint, &workspace)?;
    assert_eq!(status.rows[0].outcome, RowOutcome::Failed);
    assert_eq!(status.rows[1].outcome, RowOutcome::Verified);
    assert_eq!(status.rows[2].outcome, RowOutcome::Verified);
    let stalled_receipt = status.rows[0].clone();
    let member_cache = workspace
        .join("downloads")
        .join(format!(
            "torrent-{}-{}",
            missing_file.info_hash, missing_file.index
        ))
        .join("member.partial");
    assert!(fs::metadata(&member_cache)?.len() > 0);

    // Stop a second run after the healthy sibling has published and the
    // stalled member has retained partial data. Resume that exact workspace.
    let stopped = AtomicBool::new(false);
    let mut stop_current = 0;
    let mut healthy_published = false;
    let mut partial_received = false;
    let stop_workspace = temporary.path().join("stop-workspace");
    let interrupted = download::run_selection(
        &plan,
        &fingerprint,
        &stop_workspace,
        download::RunSelection::All,
        &[],
        &stopped,
        download::DownloadReporter {
            storage_readers: None,
            output: &mut io::sink(),
            on_torrent_completed: None,
            on_progress: Some(&mut |event| {
                use crate::application::TorrentBatchProgress;
                match event {
                    download::DownloadProgress::RowStarted { row, .. } => stop_current = row,
                    download::DownloadProgress::RowFinished {
                        outcome: RowOutcome::Verified,
                        ..
                    } if stop_current == 2 => healthy_published = true,
                    download::DownloadProgress::TorrentBatch(TorrentBatchProgress::Member {
                        group: 0,
                        index,
                        received,
                    }) if index == missing_file.index && received > 0 => partial_received = true,
                    _ => {}
                }
                if healthy_published && partial_received {
                    stopped.store(true, Ordering::Relaxed);
                }
            }),
        },
    )
    .unwrap_err();
    assert_eq!(interrupted.kind(), io::ErrorKind::Interrupted);
    assert!(stopped.load(Ordering::Relaxed));
    let kept = stop_workspace.join(member_cache.strip_prefix(&workspace)?);
    assert!(fs::metadata(kept)?.len() > 0);
    let stopped_status = download::workspace_status(&plan, &fingerprint, &stop_workspace)?;
    assert_eq!(stopped_status.rows[1].outcome, RowOutcome::Verified);
    let healthy_output = stop_workspace
        .join("verified")
        .join("000001-Owned fixture")
        .join("healthy.bin");
    let healthy_before = fs::read(&healthy_output)?;
    let healthy_modified = fs::metadata(&healthy_output)?.modified()?;

    let (repair_seed, repair_peer) = seed_runtime.block_on(async {
        seed.stop().await;
        drop(seed);
        fs::write(input.join("missing.bin"), &missing)?;
        start_fixture_seeder(&input, metainfo).await
    })?;
    BATCH_PEERS.with_borrow_mut(|peers| *peers = Some(vec![repair_peer, other_peer]));
    let resumed = download::run_selection(
        &plan,
        &fingerprint,
        &stop_workspace,
        download::RunSelection::All,
        &[],
        &AtomicBool::new(false),
        download::DownloadReporter {
            storage_readers: None,
            output: &mut io::sink(),
            on_torrent_completed: None,
            on_progress: None,
        },
    );
    BATCH_PEERS.take();
    seed_runtime.block_on(async {
        repair_seed.stop().await;
        other_seed.stop().await;
    });
    resumed?;
    let status = download::workspace_status(&plan, &fingerprint, &stop_workspace)?;
    assert!(status.rows.iter().all(|row| matches!(
        row.outcome,
        RowOutcome::Verified | RowOutcome::AlreadyVerified
    )));
    let diagnostic = stalled_receipt
        .torrent_diagnostics
        .as_ref()
        .expect("A shared stall must retain its group identity after receipt recovery");
    assert_eq!(diagnostic.info_hash, missing_file.info_hash);
    assert_eq!(
        diagnostic.phase,
        batch_download::TorrentBatchState::WaitingForPieces
    );
    assert_eq!(diagnostic.selected_members, 2);
    assert_eq!(diagnostic.unfinished_members, 1);
    assert_eq!(diagnostic.selected_member_bytes, 131_103);
    assert!(diagnostic.verified_member_bytes > 65_567);
    assert!(diagnostic.verified_member_bytes < diagnostic.selected_member_bytes);
    assert!(diagnostic.received_bytes.is_some_and(|bytes| bytes > 0));
    assert!(diagnostic.connected_peers.is_some());
    assert!(diagnostic.seeders.is_some());
    assert!(
        diagnostic
            .no_progress_ms
            .is_some_and(|idle| idle >= 30_000 && idle <= diagnostic.elapsed_ms)
    );
    assert!(
        stalled_receipt
            .bytes_downloaded
            .is_some_and(|bytes| bytes > 0 && bytes < missing_file.size)
    );
    assert_eq!(
        stalled_receipt.failure_kind,
        Some(RecoveryFailure::Retryable)
    );
    let detail = stalled_receipt.detail.as_deref().unwrap();
    assert!(detail.contains("No additional verified progress"));
    assert!(!detail.contains("peers are available"));
    assert_eq!(healthy_before, healthy);
    assert_eq!(fs::read(&healthy_output)?, healthy_before);
    assert_eq!(fs::metadata(&healthy_output)?.modified()?, healthy_modified);
    Ok(())
}

#[test]
fn starts_torrent_dht_from_a_small_desktop_worker_stack() -> io::Result<()> {
    // macOS dispatch workers have a smaller stack than Rust worker threads.
    std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(|| {
            let directory = tempfile::tempdir()?;
            runtime()?.block_on(async {
                let dht = DhtSessionConfig {
                    bootstrap_addrs: Some(Vec::new()),
                    ..ephemeral_dht_config()
                };
                let session = start_session(directory.path(), Some(dht)).await?;
                assert!(session.get_dht().is_some());
                session.stop().await;
                Ok(())
            })
        })?
        .join()
        .expect("desktop torrent worker panicked")
}

#[test]
fn only_accepts_a_single_agreed_magnet_index() {
    let prefix = "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567";
    assert_eq!(
        reviewed_selection(&format!("{prefix}&%73o=4&tr=ignored"), Some(4))
            .unwrap()
            .1,
        4
    );
    assert_eq!(reviewed_selection(prefix, Some(4)).unwrap().1, 4);
    assert!(reviewed_selection(prefix, None).is_err());
    assert!(reviewed_selection(&format!("{prefix}&so=3"), Some(4)).is_err());
    for hint in ["1,2", "1-18446744073709551615", "1&so=1", "", "100000"] {
        assert!(reviewed_selection(&format!("{prefix}&so={hint}"), Some(1)).is_err());
    }
    assert!(
        reviewed_selection(
            &format!("{prefix}&xt=urn:btih:0123456789abcdef0123456789abcdef01234567&so=0"),
            None
        )
        .is_err()
    );
    assert!(
        reviewed_selection(
            &format!("magnet:?xt=urn:btmh:1220{}&so=0", "ff".repeat(32)),
            None
        )
        .is_err()
    );
}

#[test]
fn torrent_queue_recovers_across_processes_using_only_loopback() -> anyhow::Result<()> {
    let temporary = tempfile::tempdir()?;
    runtime()?.block_on(async {
        let input = temporary.path().join("input");
        let staging = temporary.path().join("staging");
        fs::create_dir_all(input.join("nested"))?;
        fs::create_dir(&staging)?;
        let cache = DirectoryAnchor::open(&staging)?;
        let selected_path = Path::new("nested").join("member.bin");
        let expected: Vec<u8> = (0..(2 * 1024 * 1024 + 927))
            .map(|n| (n % 251) as u8)
            .collect();
        fs::write(input.join("a-before.bin"), vec![13; 4017])?;
        fs::write(input.join(&selected_path), &expected)?;
        fs::write(input.join("z-after.bin"), vec![29; 5061])?;
        let torrent = create_torrent(
            &input,
            CreateTorrentOptions {
                piece_length: Some(16 * 1024),
                ..Default::default()
            },
            &BlockingSpawner::new(1),
        )
        .await?;
        let (seed, peer) = start_fixture_seeder(&input, torrent.as_bytes()?).await?;

        let stopped = AtomicBool::new(false);
        let session = start_session(cache.path(), None).await?;
        let hash = torrent.info_hash().as_string();
        let listing = resolve(&session, &hash, &[peer], &stopped).await?;
        let index = listing
            .info
            .iter_file_details()
            .position(|details| details.filename.to_pathbuf() == selected_path)
            .unwrap();
        let file = selected_file(&listing, index)?;
        assert_eq!(file.path, "nested/member.bin");
        assert_eq!(file.size, expected.len() as u64);
        assert_eq!(selected_file_by_path(&listing, "nested/member.bin")?, file);
        assert!(selected_file_by_path(&listing, "other/member.bin").is_err());
        assert!(selected_file_by_path(&listing, "nested/Member.bin").is_err());
        assert!(selected_file(&listing, 99).is_err());
        let member_offset: u64 = listing.info.iter_file_lengths().take(index).sum();
        let torrent_size: u64 = listing.info.iter_file_lengths().sum();
        let before = selected_file_by_path(&listing, "a-before.bin")?;
        let after = selected_file_by_path(&listing, "z-after.bin")?;
        assert!(fs::read_dir(cache.path())?.next().is_none());
        session.stop().await;
        drop(session);

        let plan_path = temporary.path().join("reviewed.json");
        let legacy_path = temporary.path().join("legacy.json");
        save_plan(&legacy_path, &file, &hex::encode(Sha256::digest(&expected)))?;
        let mut reviewed = Plan::open(&legacy_path)?;
        reviewed
            .set_torrent_piece_review(vec![file.clone()], vec![before.clone(), after.clone()])?;
        reviewed.save(&plan_path)?;
        fs::write(plan_path.with_extension("torrent"), &listing.torrent_bytes)?;

        let mut stale = after;
        stale.size += 1;
        for (mode, companions) in [
            ("missing-companion", Vec::new()),
            ("stale-companion", vec![before, stale]),
        ] {
            let mut rejected = Plan::open(&plan_path)?;
            rejected.set_torrent_piece_review(vec![file.clone()], companions)?;
            let rejected_plan = temporary.path().join(mode).with_extension("json");
            rejected.save(&rejected_plan)?;
            let rejected_workspace = temporary.path().join(mode);
            run_worker(mode, &rejected_plan, &rejected_workspace, Some(peer))?;
            assert!(
                fs::read_dir(rejected_workspace.join("downloads"))?
                    .next()
                    .is_none()
            );
        }

        let workspace = temporary.path().join("resume");
        let approved = download::approve_workspace_plan(&workspace, &reviewed, None)?.unwrap();
        assert_eq!(approved.plan, reviewed);
        run_worker("stop", &plan_path, &workspace, Some(peer))?;
        assert!(
            !workspace
                .join("verified/000001-Owned fixture/member.bin")
                .exists()
        );
        let job = workspace
            .join("downloads")
            .join(format!("torrent-{hash}-{index}"));
        assert!(fs::metadata(job.join("member.partial"))?.len() > 0);
        let changed = temporary.path().join("missing-companion.json");
        let (changed, changed_fingerprint) = Plan::open_with_fingerprint(&changed)?;
        assert_ne!(approved.fingerprint, changed_fingerprint);
        assert!(
            download::workspace_status(&changed, &changed_fingerprint, &workspace)
                .unwrap_err()
                .to_string()
                .contains("different reviewed plan")
        );
        run_worker("resume", &plan_path, &workspace, Some(peer))?;
        let report = last_result(&workspace)?;
        let member = &report["torrent_member"];
        let piece_length = 16_384;
        let first = member_offset.div_ceil(piece_length);
        let file_end = member_offset + file.size;
        let end = if file_end == torrent_size {
            file_end.div_ceil(piece_length)
        } else {
            file_end / piece_length
        };
        assert_eq!(member["member_offset"], member_offset);
        assert_eq!(member["piece_length"], piece_length);
        assert_eq!(member["torrent_size"], torrent_size);
        assert_eq!(member["first_complete_piece"], first);
        assert_eq!(member["complete_piece_count"], end - first);
        let names: Vec<_> = fs::read_dir(&job)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<Result<_, _>>()?;
        assert_eq!(names.len(), 2);
        assert!(names.iter().any(|name| name == "member.partial"));
        assert!(names.iter().any(|name| name == "boundary.partial"));
        assert!(fs::metadata(job.join("boundary.partial"))?.len() > 0);
        let (plan, fingerprint) = Plan::open_with_fingerprint(&plan_path)?;
        let mut published = Vec::new();
        let handoff = download::verified_handoff(&plan, &fingerprint, &workspace, |path| {
            published.push(path.to_owned());
            Ok(())
        })?;
        assert_eq!(handoff.verified_row_indices, vec![1]);
        assert_eq!(published.len(), 1);
        assert_eq!(fs::read(handoff.folder.join(&published[0]))?, expected);
        let app = application::Session::open_plan(&plan_path)?;
        let settings_root = private_seed_state(temporary.path())?;
        let metainfo = torrent.as_bytes()?;
        let info_hash: [u8; 20] = hex::decode(&hash)?.try_into().unwrap();
        let ratio = RatioLimit::from_thousandths(NonZeroU64::new(16).unwrap());
        let settings = || SeedOptions {
            state_root: settings_root.path().to_owned(),
            bind: (Ipv4Addr::LOCALHOST, 0).into(),
            ratio_limit: Some(ratio),
            bytes_per_second: None,
            resume_paused: false,
        };
        let member_path = job.join("member.partial");
        let from = usize::try_from(first * piece_length - member_offset)?;
        {
            let mut member = fs::OpenOptions::new().write(true).open(&member_path)?;
            member.seek(io::SeekFrom::Start(u64::try_from(from)?))?;
            member.write_all(&[expected[from] ^ 1])?;
        }
        assert!(matches!(
            app.start_verified_seeding(&workspace, metainfo.clone(), &[1], settings()).await,
            Err(error) if error.kind() == io::ErrorKind::InvalidData
        ));
        {
            let mut member = fs::OpenOptions::new().write(true).open(&member_path)?;
            member.seek(io::SeekFrom::Start(u64::try_from(from)?))?;
            member.write_all(&[expected[from]])?;
        }
        let live = app
            .start_verified_seeding(&workspace, metainfo.clone(), &[1, 1], settings())
            .await?;
        let address = live.listen_addr().unwrap();
        let first_piece = u32::try_from(first)?;
        let denied_piece = if first > 0 { first - 1 } else { end };
        let (bitmap, denied) = tokio::task::spawn_blocking(move || {
            request_seed_block(address, info_hash, u32::try_from(denied_piece)?, b'1')
        })
        .await??;
        assert!(denied.is_empty());
        for piece in 0..torrent_size.div_ceil(piece_length) {
            let index = usize::try_from(piece)?;
            let advertised = bitmap[index / 8] & (0x80 >> (index % 8)) != 0;
            assert_eq!(advertised, (first..end).contains(&piece), "piece {piece}");
        }
        assert_eq!(live.status()?.confirmed_payload_bytes, 0);
        let (_, payload) = tokio::task::spawn_blocking(move || {
            request_seed_block(address, info_hash, first_piece, b'2')
        })
        .await??;
        assert_eq!(payload, expected[from..][..usize::try_from(piece_length)?]);
        let saved = live.close().await?;
        assert_eq!(saved.confirmed_payload_bytes, piece_length);
        assert_eq!(saved.confirmed_distinct_members, 1);
        assert_eq!(saved.intent, SeedIntent::Active);
        let live = app
            .start_verified_seeding(&workspace, metainfo.clone(), &[1], settings())
            .await?;
        let address = live.listen_addr().unwrap();
        assert_eq!(live.status()?.confirmed_payload_bytes, piece_length);
        assert_eq!(live.status()?.confirmed_distinct_members, 1);
        let (_, payload) = tokio::task::spawn_blocking(move || {
            request_seed_block(address, info_hash, first_piece, b'3')
        })
        .await??;
        assert_eq!(payload, expected[from..][..usize::try_from(piece_length)?]);
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if live.status()?.intent == SeedIntent::RatioStopped {
                    return Ok::<_, io::Error>(());
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await??;
        // Ledger settlement can become observable just before the listener
        // task handles cancellation. A racing peer must receive no payload.
        if let Ok((_, payload)) = tokio::task::spawn_blocking(move || {
            request_seed_block(address, info_hash, first_piece, b'9')
        })
        .await?
        {
            assert!(payload.is_empty());
        }
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let connection = tokio::task::spawn_blocking(move || {
                    TcpStream::connect_timeout(&address, Duration::from_secs(1))
                })
                .await
                .map_err(io::Error::other)?;
                match connection {
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::ConnectionRefused | io::ErrorKind::TimedOut
                        ) =>
                    {
                        return Ok::<_, io::Error>(());
                    }
                    Err(error) => return Err(error),
                    Ok(_) => tokio::time::sleep(Duration::from_millis(20)).await,
                }
            }
        })
        .await??;
        assert_eq!(
            live.close().await?.confirmed_payload_bytes,
            2 * piece_length
        );
        assert!(matches!(
            app.start_verified_seeding(&workspace, metainfo.clone(), &[1], settings()).await,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock
        ));

        let manual_root = private_seed_state(temporary.path())?;
        let manual = || SeedOptions {
            state_root: manual_root.path().to_owned(),
            ratio_limit: None,
            ..settings()
        };
        let live = app
            .start_verified_seeding(&workspace, metainfo.clone(), &[1], manual())
            .await?;
        assert_eq!(live.pause().await?.intent, SeedIntent::Paused);
        assert_eq!(live.close().await?.confirmed_payload_bytes, 0);
        assert!(matches!(
            app.start_verified_seeding(&workspace, metainfo.clone(), &[1], manual()).await,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock
        ));
        let resume = || SeedOptions {
            resume_paused: true,
            bytes_per_second: NonZeroU32::new(12 * 1024),
            ..manual()
        };
        let live = app
            .start_verified_seeding(&workspace, metainfo.clone(), &[1], resume())
            .await?;
        assert_eq!(live.status()?.intent, SeedIntent::Active);
        let address = live.listen_addr().unwrap();
        let started = std::time::Instant::now();
        let (peer_a, peer_b) = tokio::try_join!(
            tokio::task::spawn_blocking(move || request_seed_block(
                address,
                info_hash,
                first_piece,
                b'4'
            )),
            tokio::task::spawn_blocking(move || request_seed_block(
                address,
                info_hash,
                first_piece,
                b'5'
            )),
        )?;
        assert_eq!(
            peer_a?.1,
            expected[from..][..usize::try_from(piece_length)?]
        );
        assert_eq!(
            peer_b?.1,
            expected[from..][..usize::try_from(piece_length)?]
        );
        assert!(started.elapsed() >= Duration::from_millis(1250));
        assert_eq!(live.stop().await?.intent, SeedIntent::Stopped);
        assert_eq!(
            live.close().await?.confirmed_payload_bytes,
            2 * piece_length
        );
        assert!(matches!(
            app.start_verified_seeding(&workspace, metainfo.clone(), &[1], resume()).await,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock
        ));

        let reviewed = app.torrent_sharing_review(None).remove(0);
        let settings = DesktopSharingSettings {
            enabled: true,
            bytes_per_second: None,
            ratio_limit: None,
        };
        let jobs = temporary.path().join("desktop-sharing");
        let open_share = || {
            DesktopSharing::open_on(
                jobs.clone(),
                settings,
                (Ipv4Addr::LOCALHOST, 0).into(),
                false,
            )
        };
        let gated_jobs = temporary.path().join("gated-sharing");
        let gated =
            DesktopSharing::open_on(gated_jobs, settings, (Ipv4Addr::LOCALHOST, 0).into(), false)?;
        gated.register_verified(
            &plan_path,
            app.saved_plan_sha256().unwrap(),
            &workspace,
            &reviewed,
            CompletedTorrent {
                row: 1,
                origin: None,
                info_hash: hash.clone(),
                metainfo: metainfo.clone(),
            },
        )?;
        wait_for_sharing(&gated, TorrentShareState::Checking).await?;
        gated.configure(DesktopSharingSettings {
            enabled: false,
            ..settings
        })?;
        let disabled = wait_for_sharing(&gated, TorrentShareState::Unavailable).await?;
        assert!(disabled.listen_addr.is_none());
        assert!(disabled.snapshot.is_none());
        stop_sharing_manager(&gated).await?;
        let gated_jobs = temporary.path().join("gated-sharing");
        let open_gated = || {
            DesktopSharing::open_on(
                gated_jobs.clone(),
                settings,
                (Ipv4Addr::LOCALHOST, 0).into(),
                false,
            )
        };
        let recovered = open_gated()?;
        let recovered_status = wait_for_sharing(&recovered, TorrentShareState::Sharing).await?;
        assert!(recovered_status.listen_addr.is_some());
        stop_sharing_manager(&recovered).await?;
        // Once a transport was allowed to start, missing accounting is a hold.
        let ledger_path = gated_jobs.join(&hash);
        fs::rename(&ledger_path, temporary.path().join("retained-ledger"))?;
        let lost = open_gated()?;
        let held = wait_for_sharing(&lost, TorrentShareState::NeedsReview).await?;
        assert!(held.listen_addr.is_none());
        stop_sharing_manager(&lost).await?;

        let manager = open_share()?;
        manager.register_verified(
            &plan_path,
            app.saved_plan_sha256().unwrap(),
            &workspace,
            &reviewed,
            CompletedTorrent {
                row: 1,
                origin: None,
                info_hash: hash.clone(),
                metainfo: metainfo.clone(),
            },
        )?;
        let status = wait_for_sharing(&manager, TorrentShareState::Sharing).await?;
        let other = open_share()?;
        tokio::time::timeout(Duration::from_secs(10), async {
            while !other.is_closed() {
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await?;
        assert!(other.view().error.unwrap().contains("owns torrent sharing"));
        assert!(other.control(&hash, TorrentShareAction::Stop).is_err());
        let address = status.listen_addr.unwrap();
        let (_, payload) = tokio::task::spawn_blocking(move || {
            request_seed_block(address, info_hash, first_piece, b'7')
        })
        .await??;
        assert_eq!(payload, expected[from..][..usize::try_from(piece_length)?]);
        manager.control(&hash, TorrentShareAction::Pause)?;
        let paused = wait_for_sharing(&manager, TorrentShareState::Paused).await?;
        assert_eq!(
            paused.snapshot.unwrap().confirmed_payload_bytes,
            piece_length
        );
        stop_sharing_manager(&manager).await?;
        let reopened = open_share()?;
        assert_eq!(
            wait_for_sharing(&reopened, TorrentShareState::Paused)
                .await?
                .snapshot,
            paused.snapshot
        );
        reopened.control(&hash, TorrentShareAction::Resume)?;
        wait_for_sharing(&reopened, TorrentShareState::Sharing).await?;
        reopened.configure(DesktopSharingSettings {
            ratio_limit: Some(RatioLimit::from_thousandths(NonZeroU64::new(1).unwrap())),
            ..settings
        })?;
        let ratio_stopped = wait_for_sharing(&reopened, TorrentShareState::RatioStopped).await?;
        assert_eq!(
            ratio_stopped.snapshot.unwrap().confirmed_payload_bytes,
            piece_length
        );
        assert!(!ratio_stopped.resume_available);
        reopened.configure(settings)?;
        let can_resume = wait_for_sharing(&reopened, TorrentShareState::Paused).await?;
        assert!(can_resume.resume_available);
        reopened.control(&hash, TorrentShareAction::Resume)?;
        wait_for_sharing(&reopened, TorrentShareState::Sharing).await?;
        reopened.control(&hash, TorrentShareAction::Stop)?;
        wait_for_sharing(&reopened, TorrentShareState::Stopped).await?;
        stop_sharing_manager(&reopened).await?;
        let moved_workspace = temporary.path().join("moved-for-history");
        fs::rename(&workspace, &moved_workspace)?;
        let stopped = open_share()?;
        let status = wait_for_sharing(&stopped, TorrentShareState::Stopped).await?;
        assert_eq!(
            status.snapshot.unwrap().confirmed_payload_bytes,
            piece_length
        );
        assert!(status.listen_addr.is_none());
        assert!(!status.resume_available);
        assert!(status.review.is_none());
        let label = status.stopped_label.unwrap();
        assert_eq!(label.first_path, reviewed.members[0].path);
        assert_eq!(label.file_count, 1);
        stop_sharing_manager(&stopped).await?;
        let saved = seed::saved_history(
            &jobs.join(&hash),
            &hash,
            None,
            &tokio_util::sync::CancellationToken::new(),
        )
        .await?;
        assert_eq!(saved.stopped_label(&metainfo), Some(label));
        assert!(
            saved
                .stopped_label(&metainfo[..metainfo.len() / 2])
                .is_none()
        );
        assert_eq!(saved.snapshot(), status.snapshot.unwrap());
        fs::rename(moved_workspace, &workspace)?;

        let restore_root = private_seed_state(temporary.path())?;
        let restore = || SeedOptions {
            state_root: restore_root.path().to_owned(),
            ..manual()
        };
        let live = app
            .start_verified_seeding(&workspace, metainfo.clone(), &[1], restore())
            .await?;
        let original = live.close().await?;
        run_worker("already-verified", &plan_path, &workspace, None)?;
        let live = app
            .start_verified_seeding(&workspace, metainfo.clone(), &[1], restore())
            .await?;
        assert_eq!(live.close().await?, original);
        let new_root = private_seed_state(temporary.path())?;
        let new_job = SeedOptions {
            state_root: new_root.path().to_owned(),
            ..manual()
        };
        assert!(
            app.start_verified_seeding(&workspace, metainfo, &[1], new_job)
                .await
                .is_err()
        );

        run_worker(
            "unavailable",
            &plan_path,
            &temporary.path().join("no-peer"),
            None,
        )?;
        let mismatch = temporary.path().join("mismatch.json");
        save_plan(&mismatch, &file, &"00".repeat(32))?;
        run_worker(
            "mismatch",
            &mismatch,
            &temporary.path().join("bad-dat"),
            Some(peer),
        )?;
        let fixture_members = listing
            .info
            .iter_file_details()
            .enumerate()
            .map(|(index, details)| {
                let path = details.filename.to_pathbuf();
                let file = selected_file(&listing, index)?;
                let bytes = fs::read(input.join(path))?;
                let digest = hex::encode(Sha256::digest(&bytes));
                Ok::<_, io::Error>((file, bytes, digest))
            })
            .collect::<io::Result<Vec<_>>>()?;
        let fixture_rows = fixture_members
            .iter()
            .map(|(file, _, digest)| {
                let name = file.path.rsplit('/').next().unwrap();
                (name, file, digest.as_str())
            })
            .collect::<Vec<_>>();
        let multi_plan = temporary.path().join("all-members.json");
        save_plan_members(&multi_plan, &fixture_rows)?;
        let multi_workspace = temporary.path().join("all-member-downloads");
        run_worker("verify-all", &multi_plan, &multi_workspace, Some(peer))?;
        let multi_app = application::Session::open_plan(&multi_plan)?;
        let multi_root = private_seed_state(temporary.path())?;
        let multi_settings = || SeedOptions {
            state_root: multi_root.path().to_owned(),
            ..manual()
        };
        let metainfo = torrent.as_bytes()?;
        let mixed_piece = fixture_members[0].0.size / piece_length;
        let mixed_start = mixed_piece * piece_length;
        let mixed_end = mixed_start + piece_length;
        assert!(fixture_members[0].0.size % piece_length != 0);
        let mut distinct_members = 0;
        let mut expected_mixed = Vec::new();
        let mut offset = 0;
        for (file, bytes, _) in &fixture_members {
            let end = offset + file.size;
            let start_in_piece = mixed_start.max(offset);
            let end_in_piece = mixed_end.min(end);
            if start_in_piece < end_in_piece {
                distinct_members += 1;
                expected_mixed.extend_from_slice(
                    &bytes[usize::try_from(start_in_piece - offset)?
                        ..usize::try_from(end_in_piece - offset)?],
                );
            }
            offset = end;
        }
        assert!(distinct_members >= 2);
        let live = multi_app
            .start_verified_seeding(
                &multi_workspace,
                metainfo.clone(),
                &[1, 2, 3],
                multi_settings(),
            )
            .await?;
        let address = live.listen_addr().unwrap();
        let (_, received) = tokio::task::spawn_blocking(move || {
            request_seed_block(address, info_hash, u32::try_from(mixed_piece)?, b'6')
        })
        .await??;
        assert_eq!(received, expected_mixed);
        let settled = live.close().await?;
        assert_eq!(settled.confirmed_payload_bytes, piece_length);
        assert_eq!(settled.confirmed_distinct_members, distinct_members);
        let live = multi_app
            .start_verified_seeding(&multi_workspace, metainfo, &[3, 1, 2], multi_settings())
            .await?;
        assert_eq!(live.close().await?, settled);

        seed.stop().await;
        Ok(())
    })
}

#[test]
fn desktop_sharing_grows_a_verified_job_across_workspaces() -> anyhow::Result<()> {
    const PIECE_BYTES: usize = 16 * 1024;
    const MEMBER_BYTES: usize = PIECE_BYTES + PIECE_BYTES / 4;

    let temporary = tempfile::tempdir()?;
    runtime()?.block_on(async {
        let input = temporary.path().join("torrent-input");
        fs::create_dir(&input)?;
        for (name, byte) in [("a.bin", 13), ("b.bin", 29), ("c.bin", 73)] {
            fs::write(input.join(name), vec![byte; MEMBER_BYTES])?;
        }
        let torrent = create_torrent(
            &input,
            CreateTorrentOptions {
                piece_length: Some(PIECE_BYTES.try_into()?),
                ..Default::default()
            },
            &BlockingSpawner::new(1),
        )
        .await?;
        let (seed, peer) = start_fixture_seeder(&input, torrent.as_bytes()?).await?;
        let hash = torrent.info_hash().as_string();
        let info_hash: [u8; 20] = hex::decode(&hash)?.try_into().unwrap();
        let discovery = start_session(temporary.path(), None).await?;
        let listing = resolve(&discovery, &hash, &[peer], &AtomicBool::new(false)).await?;
        let first = selected_file(&listing, 0)?;
        let second = selected_file(&listing, 1)?;
        let third = selected_file(&listing, 2)?;
        discovery.stop().await;
        let first_bytes = fs::read(input.join(&first.path))?;
        let second_bytes = fs::read(input.join(&second.path))?;
        let third_bytes = fs::read(input.join(&third.path))?;

        let first_plan = temporary.path().join("partial-approval.json");
        let first_digest = hex::encode(Sha256::digest(&first_bytes));
        save_plan_members(
            &first_plan,
            &[
                (&first.path, &first, &first_digest),
                (&second.path, &second, &"00".repeat(32)),
            ],
        )?;
        let first_workspace = temporary.path().join("first-workspace");
        let jobs = temporary.path().join("sharing-jobs");
        let open_share = || {
            DesktopSharing::open_on(
                jobs.clone(),
                DesktopSharingSettings {
                    enabled: true,
                    bytes_per_second: None,
                    ratio_limit: None,
                },
                (Ipv4Addr::LOCALHOST, 0).into(),
                false,
            )
        };
        let sharing = open_share()?;
        let (result, status) =
            download_sharing_fixture(&first_plan, &first_workspace, peer, &sharing).await?;
        assert!(result.is_err());
        assert_eq!(status.rows[0].outcome, RowOutcome::Verified);
        assert_eq!(status.rows[1].outcome, RowOutcome::Failed);
        assert_eq!(
            status.rows[1].failure_kind,
            Some(RecoveryFailure::Verification)
        );

        let active = wait_for_sharing(&sharing, TorrentShareState::Sharing).await?;
        assert_eq!(active.info_hash, hash);
        assert_eq!(active.review.unwrap().members.len(), 1);
        let address = active.listen_addr.unwrap();
        let (bitmap, denied) =
            tokio::task::spawn_blocking(move || request_seed_block(address, info_hash, 1, b'A'))
                .await??;
        assert_eq!(bitmap, [0b1000_0000]);
        assert!(denied.is_empty(), "piece 1 spans a failed member");
        let (_, payload) =
            tokio::task::spawn_blocking(move || request_seed_block(address, info_hash, 0, b'B'))
                .await??;
        assert_eq!(payload, first_bytes[..PIECE_BYTES]);

        sharing.control(&hash, TorrentShareAction::Pause)?;
        let paused = wait_for_sharing(&sharing, TorrentShareState::Paused).await?;
        let before = paused.snapshot.unwrap();
        let piece_bytes = u64::try_from(PIECE_BYTES)?;
        assert_eq!(before.confirmed_payload_bytes, piece_bytes);
        assert_eq!(before.confirmed_distinct_members, 1);
        assert_eq!(before.verified_payload_bytes.get(), first.size);

        let second_plan = temporary.path().join("additional-approval.json");
        let second_digest = hex::encode(Sha256::digest(&second_bytes));
        save_plan_members(&second_plan, &[(&second.path, &second, &second_digest)])?;
        let second_workspace = temporary.path().join("second-workspace");
        let (result, status) =
            download_sharing_fixture(&second_plan, &second_workspace, peer, &sharing).await?;
        result?;
        assert_eq!(status.rows[0].outcome, RowOutcome::Verified);
        // Closing immediately after the queue delivers a second approval must
        // preserve it even if the manager has not processed it yet.
        stop_sharing_manager(&sharing).await?;
        let sharing = open_share()?;
        let added = wait_for_sharing_status(&sharing, TorrentShareState::Paused, |status| {
            status
                .review
                .as_ref()
                .is_some_and(|review| review.members.len() == 2)
        })
        .await?;
        assert!(added.listen_addr.is_none());
        assert_eq!(sharing.view().torrents.len(), 1);
        let mut members: Vec<_> = added
            .review
            .as_ref()
            .unwrap()
            .members
            .iter()
            .map(|member| member.index)
            .collect();
        members.sort_unstable();
        assert_eq!(members, [first.index, second.index]);
        let after = added.snapshot.unwrap();
        assert_eq!(after.intent, SeedIntent::Paused);
        assert_eq!(
            after.confirmed_payload_bytes,
            before.confirmed_payload_bytes
        );
        assert_eq!(
            after.confirmed_distinct_members,
            before.confirmed_distinct_members
        );
        assert_eq!(after.verified_payload_bytes.get(), first.size + second.size);
        stop_sharing_manager(&sharing).await?;

        let sharing = open_share()?;
        let restored = wait_for_sharing(&sharing, TorrentShareState::Paused).await?;
        assert!(restored.listen_addr.is_none());
        assert_eq!(restored.review, added.review);
        assert_eq!(restored.snapshot, Some(after));
        sharing.control(&hash, TorrentShareAction::Resume)?;
        let address = wait_for_sharing(&sharing, TorrentShareState::Sharing)
            .await?
            .listen_addr
            .unwrap();
        let (bitmap, denied) =
            tokio::task::spawn_blocking(move || request_seed_block(address, info_hash, 2, b'C'))
                .await??;
        assert_eq!(bitmap, [0b1100_0000]);
        assert!(denied.is_empty(), "piece 2 spans an unapproved member");
        let (_, payload) =
            tokio::task::spawn_blocking(move || request_seed_block(address, info_hash, 0, b'D'))
                .await??;
        assert_eq!(payload, first_bytes[..PIECE_BYTES]);
        let (_, mixed) =
            tokio::task::spawn_blocking(move || request_seed_block(address, info_hash, 1, b'E'))
                .await??;
        let first_fragment = &first_bytes[PIECE_BYTES..];
        let second_fragment = &second_bytes[..PIECE_BYTES - first_fragment.len()];
        assert_eq!(mixed, [first_fragment, second_fragment].concat());

        sharing.control(&hash, TorrentShareAction::Stop)?;
        let stopped = wait_for_sharing(&sharing, TorrentShareState::Stopped).await?;
        let settled = stopped.snapshot.unwrap();
        assert_eq!(settled.confirmed_payload_bytes, 3 * piece_bytes);
        assert_eq!(settled.confirmed_distinct_members, 2);

        let third_plan = temporary.path().join("approval-after-stop.json");
        let third_digest = hex::encode(Sha256::digest(&third_bytes));
        save_plan_members(&third_plan, &[(&third.path, &third, &third_digest)])?;
        let third_workspace = temporary.path().join("third-workspace");
        let (result, status) =
            download_sharing_fixture(&third_plan, &third_workspace, peer, &sharing).await?;
        result?;
        assert_eq!(status.rows[0].outcome, RowOutcome::Verified);
        stop_sharing_manager(&sharing).await?;

        let sharing = open_share()?;
        let restored = wait_for_sharing(&sharing, TorrentShareState::Stopped).await?;
        assert_eq!(sharing.view().torrents.len(), 1);
        assert!(restored.listen_addr.is_none());
        assert!(!restored.resume_available);
        assert!(restored.review.is_none());
        let label = restored.stopped_label.unwrap();
        assert_eq!(label.first_path, first.path);
        assert_eq!(label.file_count, 2, "the later approval was never shared");
        let historical = restored.snapshot.unwrap();
        assert_eq!(
            historical.confirmed_payload_bytes,
            settled.confirmed_payload_bytes
        );
        assert_eq!(
            historical.confirmed_distinct_members,
            settled.confirmed_distinct_members
        );
        stop_sharing_manager(&sharing).await?;
        seed.stop().await;
        Ok(())
    })
}

async fn download_sharing_fixture(
    plan: &Path,
    workspace: &Path,
    peer: SocketAddr,
    sharing: &DesktopSharing,
) -> anyhow::Result<(io::Result<()>, download::WorkspaceStatus)> {
    let plan = plan.to_owned();
    let workspace = workspace.to_owned();
    let sharing = sharing.clone();
    tokio::task::spawn_blocking(move || {
        let app = application::Session::open_plan(&plan)?;
        let reviews = app.torrent_sharing_review(None);
        let [review] = reviews.as_slice() else {
            anyhow::bail!("Expected one reviewed torrent");
        };
        let fingerprint = app.saved_plan_sha256().unwrap();
        let preferences =
            SourcePreferences::with_enabled_sources(&[crate::sources::SourceId::BitTorrentMagnet]);
        assert!(peer.ip().is_loopback());
        FIXTURE.with_borrow_mut(|fixture| {
            assert!(fixture.is_none());
            *fixture = Some(LoopbackFixture {
                peer: Some(peer),
                stop_after_piece: false,
                first_progress: Cell::new(None),
            });
        });
        let mut registration = None;
        let transfer = app.download_with_torrent_completions(
            &workspace,
            &preferences,
            DownloadSelection::All,
            &AtomicBool::new(false),
            &mut io::sink(),
            &mut |completion| {
                assert_eq!(completion.row, 1);
                assert!(registration.is_none());
                registration = Some(sharing.register_verified(
                    &plan,
                    fingerprint,
                    &workspace,
                    review,
                    completion,
                ));
            },
        );
        FIXTURE.take();
        registration.expect("Expected a fresh verified torrent member")?;
        Ok((transfer, app.workspace_status(&workspace)?))
    })
    .await?
}

async fn start_fixture_seeder(
    input: &Path,
    metainfo: Bytes,
) -> anyhow::Result<(Arc<Session>, SocketAddr)> {
    start_fixture_seeder_selected(input, metainfo, None).await
}

pub(super) async fn start_fixture_seeder_selected(
    input: &Path,
    metainfo: Bytes,
    only_files: Option<Vec<usize>>,
) -> anyhow::Result<(Arc<Session>, SocketAddr)> {
    let seed = Session::new_with_opts(
        input.to_owned(),
        SessionOptions {
            dht: None,
            listen: Some(ListenerOptions {
                listen_addr: (Ipv4Addr::LOCALHOST, 0).into(),
                ipv4_only: true,
                ..Default::default()
            }),
            ipv4_only: true,
            disable_trackers: true,
            disable_local_service_discovery: true,
            ratelimits: LimitsConfig {
                upload_bps: NonZeroU32::new(512 * 1024),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .await?;
    let peer = seed.listen_addr().unwrap();
    assert!(peer.ip().is_loopback());
    let seeded = seed
        .add_torrent(
            AddTorrent::from_bytes(metainfo),
            Some(AddTorrentOptions {
                only_files,
                output_folder: Some(input.to_str().unwrap().to_owned()),
                overwrite: true,
                disable_trackers: true,
                ..Default::default()
            }),
        )
        .await?
        .into_handle()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(20), seeded.wait_until_completed()).await??;
    Ok((seed, peer))
}

fn private_seed_state(parent: &Path) -> io::Result<tempfile::TempDir> {
    let directory = tempfile::tempdir_in(parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700))?;
    }
    Ok(directory)
}

async fn wait_for_sharing(
    sharing: &DesktopSharing,
    desired: TorrentShareState,
) -> anyhow::Result<TorrentShareStatus> {
    wait_for_sharing_status(sharing, desired, |_| true).await
}

async fn wait_for_sharing_status(
    sharing: &DesktopSharing,
    desired: TorrentShareState,
    matches: impl Fn(&TorrentShareStatus) -> bool,
) -> anyhow::Result<TorrentShareStatus> {
    let started = Instant::now();
    loop {
        let view = sharing.view();
        if let Some(status) = view
            .torrents
            .iter()
            .find(|torrent| torrent.state == desired && matches(torrent))
        {
            return Ok(status.clone());
        }
        if let Some(error) = view.error.as_deref() {
            anyhow::bail!("{error}");
        }
        if started.elapsed() > Duration::from_secs(20) {
            anyhow::bail!("Sharing did not reach {desired:?}. {view:?}");
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

async fn stop_sharing_manager(sharing: &DesktopSharing) -> anyhow::Result<()> {
    sharing.shutdown()?;
    tokio::time::timeout(Duration::from_secs(10), async {
        while !sharing.is_closed() {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await?;
    Ok(())
}

fn request_seed_block(
    address: SocketAddr,
    hash: [u8; 20],
    piece: u32,
    peer: u8,
) -> anyhow::Result<(Vec<u8>, Vec<u8>)> {
    fn frame(socket: &mut TcpStream) -> io::Result<Vec<u8>> {
        let mut prefix = [0; 4];
        socket.read_exact(&mut prefix)?;
        let count = u32::from_be_bytes(prefix);
        if count > 20 * 1024 {
            return Err(invalid("Oversized fixture message"));
        }
        let mut message = vec![0; count as usize];
        socket.read_exact(&mut message)?;
        Ok(message)
    }

    assert!(address.ip().is_loopback());
    let mut socket = TcpStream::connect_timeout(&address, Duration::from_secs(3))?;
    socket.set_read_timeout(Some(Duration::from_secs(2)))?;
    socket.set_write_timeout(Some(Duration::from_secs(3)))?;
    let mut handshake = [0; 68];
    handshake[0] = 19;
    handshake[1..20].copy_from_slice(b"BitTorrent protocol");
    handshake[28..48].copy_from_slice(&hash);
    handshake[48..68].copy_from_slice(b"-RF0001-012345678901");
    handshake[67] = peer;
    socket.write_all(&handshake)?;
    let mut reply = [0; 68];
    socket.read_exact(&mut reply)?;
    assert_eq!(reply[28..48], hash);
    let mut bitmap = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        anyhow::ensure!(std::time::Instant::now() < deadline, "seed did not unchoke");
        let message = frame(&mut socket)?;
        match message.first() {
            Some(5) => bitmap.extend_from_slice(&message[1..]),
            Some(1) => break,
            Some(6) => anyhow::bail!("upload-only seed requested a download"),
            _ => {}
        }
    }

    socket.write_all(&[0, 0, 0, 1, 2])?;
    let mut request = [0; 17];
    request[3] = 13;
    request[4] = 6;
    request[5..9].copy_from_slice(&piece.to_be_bytes());
    request[13..].copy_from_slice(&16_384_u32.to_be_bytes());
    socket.write_all(&request)?;
    loop {
        anyhow::ensure!(
            std::time::Instant::now() < deadline,
            "seed did not settle a request"
        );
        match frame(&mut socket) {
            Ok(message) if message.first() == Some(&7) => {
                assert_eq!(message[1..5], piece.to_be_bytes());
                assert_eq!(message[5..9], [0; 4]);
                return Ok((bitmap, message[9..].to_vec()));
            }
            Ok(message) if message.first() == Some(&6) => {
                anyhow::bail!("upload-only seed requested a download")
            }
            Ok(_) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::TimedOut
                        | io::ErrorKind::WouldBlock
                        | io::ErrorKind::UnexpectedEof
                        | io::ErrorKind::ConnectionReset
                ) =>
            {
                return Ok((bitmap, Vec::new()));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

fn last_result(workspace: &Path) -> anyhow::Result<serde_json::Value> {
    let mut reports = fs::read_dir(workspace)?
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            (path.extension()?.to_str()? == "jsonl").then_some(path)
        })
        .collect::<Vec<_>>();
    reports.sort();
    Ok(serde_json::from_str(
        fs::read_to_string(reports.last().unwrap())?.trim(),
    )?)
}

fn save_plan(path: &Path, file: &TorrentFile, sha256: &str) -> io::Result<()> {
    save_plan_members(path, &[("member.bin", file, sha256)])
}

fn save_plan_members(path: &Path, files: &[(&str, &TorrentFile, &str)]) -> io::Result<()> {
    let mut dat = String::from("<datafile><game name=\"Owned fixture\">");
    for (name, file, sha256) in files {
        use std::fmt::Write;
        write!(
            dat,
            "<rom name=\"{name}\" size=\"{}\" sha256=\"{sha256}\"/>",
            file.size
        )
        .unwrap();
    }
    dat.push_str("</game></datafile>");
    let dat_path = path.with_extension("dat");
    fs::write(&dat_path, dat)?;
    let mut plan = Plan::open_dat(&dat_path)?;
    for (rom, (_, file, _)) in plan.sets_mut()[0].roms.iter_mut().zip(files) {
        rom.source = Some(ProviderLocator::BitTorrent((*file).clone()));
    }
    plan.upgrade();
    plan.save(path)
}

fn run_worker(
    mode: &str,
    plan: &Path,
    workspace: &Path,
    peer: Option<SocketAddr>,
) -> anyhow::Result<()> {
    let mut log = tempfile::tempfile()?;
    let mut child = Command::new(std::env::current_exe()?)
        .args([
            "--ignored",
            "--exact",
            "torrent::tests::torrent_queue_worker",
        ])
        .env("RETRO_FETCHER_TORRENT_TEST_MODE", mode)
        .env("RETRO_FETCHER_TORRENT_TEST_PLAN", plan)
        .env("RETRO_FETCHER_TORRENT_TEST_WORKSPACE", workspace)
        .env(
            "RETRO_FETCHER_TORRENT_TEST_PEER",
            peer.map(|p| p.to_string()).unwrap_or_default(),
        )
        .stdout(Stdio::from(log.try_clone()?))
        .stderr(Stdio::from(log.try_clone()?))
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            result => {
                let _ = child.kill();
                child.wait()?;
                result?;
                anyhow::bail!("Torrent queue worker timed out in {mode}");
            }
        }
    };
    if !status.success() {
        log.rewind()?;
        let mut entries = Vec::new();
        log.take(8192).read_to_end(&mut entries)?;
        anyhow::bail!(
            "Torrent queue worker {mode} failed: {}",
            String::from_utf8_lossy(&entries)
        );
    }
    Ok(())
}

#[test]
#[ignore = "spawned in isolation by torrent_queue_recovers_across_processes_using_only_loopback"]
fn torrent_queue_worker() -> anyhow::Result<()> {
    let Ok(mode) = std::env::var("RETRO_FETCHER_TORRENT_TEST_MODE") else {
        return Ok(());
    };
    let input = std::env::var_os("RETRO_FETCHER_TORRENT_TEST_PLAN").expect("worker plan");
    let (plan, fingerprint) = Plan::open_with_fingerprint(Path::new(&input))?;
    let workspace =
        std::env::var_os("RETRO_FETCHER_TORRENT_TEST_WORKSPACE").expect("worker workspace");
    let workspace = Path::new(&workspace);
    let peer = std::env::var("RETRO_FETCHER_TORRENT_TEST_PEER")?;
    let peer = if peer.is_empty() {
        None
    } else {
        let address: SocketAddr = peer.parse()?;
        assert!(address.ip().is_loopback());
        Some(address)
    };
    assert_eq!(
        peer.is_none(),
        matches!(mode.as_str(), "unavailable" | "already-verified")
    );
    FIXTURE.with_borrow_mut(|fixture| {
        *fixture = Some(LoopbackFixture {
            peer,
            stop_after_piece: mode == "stop",
            first_progress: Cell::new(None),
        });
    });

    let stopped = AtomicBool::new(false);
    let mut completions = 0;
    let mut torrent_events = Vec::new();
    let mut payload = Vec::new();
    let result = if mode == "verify-all" {
        // Keep the existing download-only entry point in the loopback fixture.
        download::run(
            &plan,
            &fingerprint,
            workspace,
            &[],
            &stopped,
            &mut io::sink(),
        )
    } else {
        let selection = if mode == "resume" {
            DownloadSelection::RetryRow(1)
        } else {
            DownloadSelection::All
        };
        let app = application::Session::open_plan(Path::new(&input))?;
        let preferences =
            SourcePreferences::with_enabled_sources(&[crate::sources::SourceId::BitTorrentMagnet]);
        app.download_observed(
            workspace,
            &preferences,
            selection,
            &stopped,
            application::DownloadReporter {
                storage_readers: None,
                output: &mut io::sink(),
                on_progress: Some(&mut |event| match event {
                    application::DownloadProgress::Torrent(status) => torrent_events.push(status),
                    application::DownloadProgress::TorrentPayload { received } => {
                        payload.push(received)
                    }
                    _ => {}
                }),
                on_torrent_completed: Some(&mut |completion| {
                    assert_eq!(mode, "resume", "Unexpected torrent completion");
                    assert_eq!(completion.row, 1);
                    let Some(ProviderLocator::BitTorrent(source)) = &plan.sets()[0].roms[0].source
                    else {
                        panic!("Expected the reviewed torrent source");
                    };
                    assert_eq!(completion.info_hash, source.info_hash);
                    let expected = fs::read(Path::new(&input).with_extension("torrent")).unwrap();
                    assert_eq!(completion.metainfo.as_ref(), expected);
                    let receipts = download::workspace_torrent_receipts(
                        &plan,
                        &fingerprint,
                        workspace,
                        &[completion.row],
                    )
                    .unwrap();
                    assert!(
                        receipts
                            .get(&completion.row)
                            .is_some_and(|receipt| receipt.fresh)
                    );
                    completions += 1;
                }),
            },
        )
    };
    assert_eq!(completions, usize::from(mode == "resume"));
    if matches!(mode.as_str(), "stop" | "resume") {
        assert_eq!(payload.first(), Some(&0));
        assert!(payload.is_sorted());
        assert!(payload.last().is_some_and(|&bytes| bytes > 0));
    } else if matches!(
        mode.as_str(),
        "already-verified" | "missing-companion" | "stale-companion"
    ) {
        assert!(payload.is_empty());
    }
    if mode == "resume" {
        assert_eq!(
            &torrent_events[..2],
            &[
                TorrentDownloadStatus::FindingMetadata,
                TorrentDownloadStatus::CheckingFiles,
            ]
        );
        assert!(torrent_events.iter().any(|status| matches!(
            status,
            TorrentDownloadStatus::Receiving { connected, seeders, .. }
                if *connected > 0 && *seeders > 0
        )));
    }
    let status = download::workspace_status(&plan, &fingerprint, workspace).map_err(|error| {
        anyhow::anyhow!(
            "Could not inspect the {mode} workspace after queue result {result:?}. {error}"
        )
    })?;
    if mode == "verify-all" {
        result?;
        assert_eq!(status.rows.len(), 3);
        assert!(
            status
                .rows
                .iter()
                .all(|row| row.outcome == RowOutcome::Verified)
        );
        return Ok(());
    }
    let row = &status.rows[0];
    let report = last_result(workspace)?;
    assert_eq!(report.get("torrent_member").is_some(), mode == "resume");
    let size = plan.sets()[0].roms[0].size.unwrap();
    match mode.as_str() {
        "stop" => {
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
            assert_eq!(row.outcome, RowOutcome::Stopped);
            assert!((1..size).contains(&row.bytes_downloaded.unwrap()));
        }
        "resume" => {
            result?;
            let first =
                FIXTURE.with_borrow(|fixture| fixture.as_ref().unwrap().first_progress.get());
            assert!((1..size).contains(&first.unwrap()));
            assert_eq!(row.outcome, RowOutcome::Verified);
        }
        "already-verified" => {
            result?;
            assert_eq!(row.outcome, RowOutcome::AlreadyVerified);
            assert!(
                FIXTURE
                    .with_borrow(|fixture| fixture.as_ref().unwrap().first_progress.get())
                    .is_none()
            );
        }
        "unavailable" | "mismatch" | "missing-companion" | "stale-companion" => {
            assert!(result.is_err());
            assert_eq!(row.outcome, RowOutcome::Failed);
            let (failure, expected) = match mode.as_str() {
                "unavailable" => (
                    RecoveryFailure::Retryable,
                    "Could not resolve torrent metadata from peers",
                ),
                "missing-companion" => (
                    RecoveryFailure::Verification,
                    "Torrent boundary pieces include bytes outside the reviewed files",
                ),
                "stale-companion" => (
                    RecoveryFailure::Verification,
                    "Torrent metadata does not match the reviewed piece member",
                ),
                _ => (RecoveryFailure::Verification, "SHA-256 mismatch"),
            };
            assert_eq!(row.failure_kind, Some(failure));
            assert!(row.detail.as_deref().unwrap().contains(expected));
            assert!(
                download::verified_handoff(&plan, &fingerprint, workspace, |_| Ok(())).is_err()
            );
        }
        _ => anyhow::bail!("Unknown torrent queue test mode"),
    }
    Ok(())
}
