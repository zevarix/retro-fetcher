use std::cell::{Cell, RefCell};
use std::fs;
use std::io::{Read, Seek};
use std::net::Ipv4Addr;
use std::num::NonZeroU32;
use std::process::{Command, Stdio};

use librqbit::limits::LimitsConfig;
use librqbit::spawn_utils::BlockingSpawner;
use librqbit::{CreateTorrentOptions, ListenerOptions, create_torrent};
use sha2::{Digest, Sha256};

use super::*;
use crate::download::{self, RecoveryFailure, RowOutcome};
use crate::plan::{Plan, ProviderLocator};

struct LoopbackFixture {
    peer: Option<SocketAddr>,
    stop_after_piece: bool,
    first_progress: Cell<Option<u64>>,
}

thread_local! {
    static FIXTURE: RefCell<Option<LoopbackFixture>> = const { RefCell::new(None) };
}

pub(super) fn fetch_from_loopback_fixture(
    file: &TorrentFile,
    cache: &DirectoryAnchor,
    stopped: &AtomicBool,
    progress: &mut impl FnMut(u64, u64) -> io::Result<()>,
) -> Option<io::Result<VerifiedTorrentMember>> {
    FIXTURE.with_borrow(|fixture| {
        let fixture = fixture.as_ref()?;
        Some(runtime().and_then(|runtime| {
            runtime.block_on(fetch_member(
                file,
                cache,
                stopped,
                &mut |bytes, total| {
                    if fixture.first_progress.get().is_none() {
                        fixture.first_progress.set(Some(bytes));
                    }
                    progress(bytes, total)?;
                    if fixture.stop_after_piece && (1..total).contains(&bytes) {
                        stopped.store(true, Ordering::Relaxed);
                    }
                    Ok(())
                },
                false,
                fixture.peer.as_slice(),
            ))
        }))
    })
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
        let seed = Session::new_with_opts(
            input.clone(),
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
                AddTorrent::from_bytes(torrent.as_bytes()?),
                Some(AddTorrentOptions {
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

        let stopped = AtomicBool::new(false);
        let session = start_session(cache.path(), false).await?;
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
        assert!(selected_file(&listing, 99).is_err());
        let member_offset: u64 = listing.info.iter_file_lengths().take(index).sum();
        let torrent_size: u64 = listing.info.iter_file_lengths().sum();
        assert!(fs::read_dir(cache.path())?.next().is_none());
        session.stop().await;
        drop(session);

        let plan_path = temporary.path().join("reviewed.json");
        save_plan(&plan_path, &file, &hex::encode(Sha256::digest(&expected)))?;
        let workspace = temporary.path().join("resume");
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
        run_worker("already-verified", &plan_path, &workspace, None)?;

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
        seed.stop().await;
        Ok(())
    })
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
    let dat = format!(
        "<datafile><game name=\"Owned fixture\"><rom name=\"member.bin\" size=\"{}\" sha256=\"{sha256}\"/></game></datafile>",
        file.size
    );
    let dat_path = path.with_extension("dat");
    fs::write(&dat_path, dat)?;
    let mut plan = Plan::open_dat(&dat_path)?;
    plan.sets_mut()[0].roms[0].source = Some(ProviderLocator::BitTorrent(file.clone()));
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
    let result = download::run(
        &plan,
        &fingerprint,
        workspace,
        &[],
        &stopped,
        &mut io::sink(),
    );
    let status = download::workspace_status(&plan, &fingerprint, workspace)?;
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
        "unavailable" | "mismatch" => {
            assert!(result.is_err());
            assert_eq!(row.outcome, RowOutcome::Failed);
            let failure = if mode == "unavailable" {
                RecoveryFailure::Retryable
            } else {
                RecoveryFailure::Verification
            };
            assert_eq!(row.failure_kind, Some(failure));
            let expected = if mode == "unavailable" {
                "Could not resolve torrent metadata from peers"
            } else {
                "SHA-256 mismatch"
            };
            assert!(row.detail.as_deref().unwrap().contains(expected));
            assert!(
                download::verified_handoff(&plan, &fingerprint, workspace, |_| Ok(())).is_err()
            );
        }
        _ => anyhow::bail!("Unknown torrent queue test mode"),
    }
    Ok(())
}
