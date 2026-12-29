use std::process::Command;

use super::*;

const INFO_HASH: &str = "0123456789abcdef0123456789abcdef01234567";
const OTHER_INFO_HASH: &str = "1123456789abcdef0123456789abcdef01234567";
const WORKER_PATH: &str = "RETRO_FETCHER_TEST_LEDGER_PATH";
const WORKER_ACTION: &str = "RETRO_FETCHER_TEST_LEDGER_ACTION";
const CRASH_EXIT: i32 = 91;
const CONTENDED_EXIT: i32 = 92;
const EXPANDED_EXIT: i32 = 93;

fn member(file_index: u64, offset: u64, bytes: u64) -> VerifiedMemberRange {
    VerifiedMemberRange::new(
        file_index,
        offset,
        NonZeroU64::new(bytes).expect("positive fixture member"),
    )
    .expect("valid fixture member range")
}

fn approve(ranges: Vec<VerifiedMemberRange>) -> io::Result<ApprovedMembers> {
    ApprovedMembers::new(ranges, NonZeroU32::MIN)
}

fn with_tail_request() -> ApprovedMembers {
    ApprovedMembers::new(
        vec![member(0, 0, 36_864), member(1, 36_864, 12_288)],
        NonZeroU32::new(8_192).expect("positive fixture tail"),
    )
    .expect("valid fixture layout")
}

fn fixture_members() -> ApprovedMembers {
    approve(vec![member(0, 0, 36_864), member(1, 36_864, 12_288)]).expect("valid fixture layout")
}

fn expanded_fixture_members() -> io::Result<ApprovedMembers> {
    let mut members = fixture_members().ranges;
    members.push(member(2, 49_152, 16_384));
    approve(members)
}

fn ratio(value: u64) -> RatioLimit {
    RatioLimit::from_thousandths(NonZeroU64::new(value).expect("positive fixture ratio"))
}

fn private_state() -> io::Result<tempfile::TempDir> {
    let builder = tempfile::Builder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::PermissionsExt;
        let mut builder = builder;
        builder.permissions(fs::Permissions::from_mode(0o700));
        builder
    };
    builder.tempdir()
}

fn current_ledger(dir: &Path) -> io::Result<SeedLedger> {
    SeedLedger::open(dir, INFO_HASH, fixture_members())
}

#[test]
fn cleanup_needs_live_upload_ownership_and_pins_it_beyond_the_seed_lifetime() -> anyhow::Result<()>
{
    use crate::torrent::{
        TorrentCacheLease,
        seed_jobs::{SavedSeedJob, SeedJobStore},
    };
    let root = private_state()?;
    let sharing = root.path().join("sharing");
    let store = SeedJobStore::open(&sharing)?;
    let manager = TorrentCacheLease::from_manager(&sharing, store.claim_manager()?, true)?;
    let path = sharing.join(INFO_HASH);
    let ledger = SeedLedger::initialize(&path, INFO_HASH, fixture_members(), None)?;
    store.register(&SavedSeedJob {
        info_hash: INFO_HASH.into(),
        plan_path: root.path().join("plan.json"),
        plan_fingerprint: "a".repeat(64),
        workspace: root.path().join("workspace"),
        rows: vec![1],
        metainfo: vec![1],
    })?;
    assert!(
        manager.guard(INFO_HASH).is_err(),
        "A persisted registration does not prove who owns upload.lock"
    );
    manager.register_reader(INFO_HASH, &ledger.cache_reader_lease())?;
    let cleanup = manager.guard(INFO_HASH)?;
    drop(ledger);
    assert!(
        current_ledger(&path).is_err(),
        "Cleanup must keep the exact native upload lock after the seed closes"
    );
    cleanup.verify()?;
    drop(cleanup);
    let reopened = current_ledger(&path)?;
    assert_eq!(reopened.snapshot().confirmed_payload_bytes, 0);
    assert!(
        manager.guard(INFO_HASH).is_err(),
        "An expired Weak proof cannot authorize a different reader"
    );
    Ok(())
}

#[test]
fn current_seed_admission_waits_for_its_cleanup_and_can_be_cancelled() -> anyhow::Result<()> {
    use crate::torrent::{TorrentCacheLease, seed_jobs::SeedJobStore};
    use std::future::Future;
    use std::task::{Context, Poll, Waker};
    use tokio_util::sync::CancellationToken;

    let root = private_state()?;
    let sharing = root.path().join("sharing");
    let store = SeedJobStore::open(&sharing)?;
    let manager = TorrentCacheLease::from_manager(&sharing, store.claim_manager()?, true)?;
    let path = sharing.join(INFO_HASH);
    drop(SeedLedger::initialize(
        &path,
        INFO_HASH,
        fixture_members(),
        None,
    )?);
    crate::torrent::runtime()?.block_on(async {
        let cancelled = CancellationToken::new();
        let cleanup = manager.guard(INFO_HASH)?;
        let open = || {
            let ledger = current_ledger(&path)?;
            let reader = ledger.cache_reader_lease();
            Ok((ledger, reader))
        };
        let mut admission = std::pin::pin!(manager.admit_reader(INFO_HASH, &cancelled, open));
        assert!(matches!(admission.as_mut().poll(&mut Context::from_waker(Waker::noop())), Poll::Pending), "A proven current cleanup must postpone startup instead of failing its native lock");
        cleanup.verify()?;
        drop(cleanup);
        let ledger = admission.await?;
        assert_eq!(ledger.snapshot().confirmed_payload_bytes, 0);
        let pinned = manager.guard(INFO_HASH)?;
        drop(ledger);
        drop(pinned);

        let cleanup = manager.guard(INFO_HASH)?;
        let mut admission = std::pin::pin!(manager.admit_reader(INFO_HASH, &cancelled, open));
        assert!(matches!(admission.as_mut().poll(&mut Context::from_waker(Waker::noop())), Poll::Pending));
        cancelled.cancel();
        let error = admission.await.err().expect("Settings cancellation must interrupt admission");
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        cleanup.verify()?;
        drop(cleanup);

        // The expired local cleanup observation must not hide a new standalone
        // native lock owner or turn its collision into an indefinite wait.
        let outside = current_ledger(&path)?;
        let current = CancellationToken::new();
        let mut admission = std::pin::pin!(manager.admit_reader(INFO_HASH, &current, open));
        assert!(matches!(admission.as_mut().poll(&mut Context::from_waker(Waker::noop())), Poll::Ready(Err(error)) if error.kind() == io::ErrorKind::WouldBlock));
        drop(outside);
        Ok::<_, anyhow::Error>(())
    })
}

#[test]
fn current_metadata_admission_preserves_the_saved_pause_operation() -> anyhow::Result<()> {
    use crate::torrent::{TorrentCacheLease, seed_jobs::SeedJobStore};
    use std::future::Future;
    use std::task::{Context, Poll, Waker};
    use tokio_util::sync::CancellationToken;

    let root = private_state()?;
    let sharing = root.path().join("sharing");
    let store = SeedJobStore::open(&sharing)?;
    let manager = TorrentCacheLease::from_manager(&sharing, store.claim_manager()?, true)?;
    let path = sharing.join(INFO_HASH);
    drop(SeedLedger::initialize(
        &path,
        INFO_HASH,
        fixture_members(),
        None,
    )?);
    crate::torrent::runtime()?.block_on(async {
        let cancelled = CancellationToken::new();
        let cleanup = manager.guard(INFO_HASH)?;
        let mut paused = std::pin::pin!(super::super::pause_saved(
            &path,
            INFO_HASH,
            Some(&manager),
            &cancelled
        ));
        assert!(matches!(
            paused
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop())),
            Poll::Pending
        ));
        cleanup.verify()?;
        drop(cleanup);
        assert_eq!(paused.await?.intent, SeedIntent::Paused);

        let cleanup = manager.guard(INFO_HASH)?;
        let mut snapshot = std::pin::pin!(super::super::saved_history(
            &path,
            INFO_HASH,
            Some(&manager),
            &cancelled
        ));
        assert!(matches!(
            snapshot
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop())),
            Poll::Pending
        ));
        drop(cleanup);
        assert_eq!(snapshot.await?.snapshot().intent, SeedIntent::Paused);
        Ok::<_, anyhow::Error>(())
    })
}

fn reserve(ledger: &mut SeedLedger, offset: u64, count: u32) -> io::Result<Reservation> {
    match ledger.reserve(VerifiedBlock::new(offset, count)?)? {
        ReserveOutcome::Reserved(reservation) => Ok(reservation),
        outcome => panic!("unexpected reservation result {outcome:?}"),
    }
}

#[test]
fn large_request_leaves_room_for_a_tail_then_settlement_stops() -> io::Result<()> {
    let root = private_state()?;
    let path = root.path().join("seed");
    let mut ledger =
        SeedLedger::initialize(&path, INFO_HASH, with_tail_request(), Some(ratio(510)))?;
    let first = reserve(&mut ledger, 0, 16_384)?;
    assert_eq!(
        ledger.settle(&first, 16_384)?.confirmed_ratio_thousandths(),
        333
    );

    assert!(matches!(
        ledger.reserve(VerifiedBlock::new(16_384, 16_384)?)?,
        ReserveOutcome::BeyondBudget
    ));
    let after_denial = ledger.snapshot();
    assert_eq!(after_denial.intent, SeedIntent::Active);
    assert_eq!(after_denial.unsettled_payload_bytes, None);
    assert_eq!(after_denial.confirmed_payload_bytes, 16_384);
    drop(ledger);

    let mut ledger = SeedLedger::open(&path, INFO_HASH, with_tail_request())?;
    assert_eq!(ledger.snapshot(), after_denial);
    let tail = reserve(&mut ledger, 40_960, 8_192)?;
    let stopped = ledger.settle(&tail, 8_192)?;
    assert_eq!(stopped.confirmed_payload_bytes, 24_576);
    assert_eq!(stopped.confirmed_ratio_thousandths(), 500);
    assert_eq!(stopped.ratio_limit, Some(ratio(510)));
    assert_eq!(stopped.intent, SeedIntent::RatioStopped);
    assert_eq!(stopped.unsettled_payload_bytes, None);
    drop(ledger);

    let mut ledger = SeedLedger::open(&path, INFO_HASH, with_tail_request())?;
    assert_eq!(ledger.snapshot(), stopped);
    assert_eq!(ledger.resume()?.intent, SeedIntent::RatioStopped);
    assert!(matches!(
        ledger.reserve(VerifiedBlock::new(40_960, 8_192)?)?,
        ReserveOutcome::Inactive(SeedIntent::RatioStopped)
    ));
    Ok(())
}

#[test]
fn cap_below_minimum_stops_before_the_first_reservation() -> io::Result<()> {
    let root = private_state()?;
    let path = root.path().join("seed");
    let ledger = SeedLedger::initialize(&path, INFO_HASH, with_tail_request(), Some(ratio(100)))?;
    assert_eq!(ledger.snapshot().intent, SeedIntent::RatioStopped);
    assert_eq!(ledger.snapshot().confirmed_payload_bytes, 0);
    drop(ledger);

    let different_minimum = SeedLedger::open(&path, INFO_HASH, fixture_members());
    assert_eq!(
        different_minimum
            .err()
            .expect("changed minimum request geometry")
            .kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        SeedLedger::open(&path, INFO_HASH, with_tail_request())?
            .snapshot()
            .intent,
        SeedIntent::RatioStopped
    );
    Ok(())
}

#[test]
fn exact_cap_allows_last_full_block_and_counts_partial_prefix() -> io::Result<()> {
    let root = private_state()?;
    let path = root.path().join("seed");
    let mut ledger = SeedLedger::initialize(&path, INFO_HASH, fixture_members(), Some(ratio(500)))?;
    let first = reserve(&mut ledger, 0, 16_384)?;
    assert_eq!(first.block().offset(), 0);
    assert_eq!(ledger.settle(&first, 8_192)?.confirmed_payload_bytes, 8_192);
    drop(ledger);

    let mut ledger = current_ledger(&path)?;
    assert_eq!(ledger.snapshot().confirmed_payload_bytes, 8_192);
    let last = reserve(&mut ledger, 16_384, 16_384)?;
    let snapshot = ledger.settle(&last, 16_384)?;
    assert_eq!(snapshot.confirmed_payload_bytes, 24_576);
    assert_eq!(snapshot.intent, SeedIntent::RatioStopped);
    assert_eq!(snapshot.confirmed_ratio_thousandths(), 500);
    Ok(())
}

#[test]
fn fractional_byte_cap_uses_exact_thousandths() -> io::Result<()> {
    let root = private_state()?;
    let path = root.path().join("seed");
    let mut ledger = SeedLedger::initialize(
        &path,
        INFO_HASH,
        approve(vec![member(0, 0, 3)])?,
        Some(ratio(500)),
    )?;
    let one = reserve(&mut ledger, 0, 1)?;
    let snapshot = ledger.settle(&one, 1)?;
    assert_eq!(snapshot.intent, SeedIntent::RatioStopped);
    assert_eq!(snapshot.confirmed_ratio_thousandths(), 333);
    assert_eq!(snapshot.confirmed_payload_bytes, 1);
    Ok(())
}

#[test]
fn pause_and_stop_keep_pending_prefixes_and_survive_reopen() -> io::Result<()> {
    let root = private_state()?;
    let path = root.path().join("seed");
    let mut ledger = SeedLedger::initialize(&path, INFO_HASH, fixture_members(), Some(ratio(500)))?;
    let block = VerifiedBlock::new(0, 16_384)?;
    let first = reserve(&mut ledger, 0, 16_384)?;
    assert!(matches!(ledger.reserve(block)?, ReserveOutcome::Busy));

    let pause = ledger.pause()?;
    assert_eq!(pause.intent, SeedIntent::Paused);
    assert_eq!(pause.unsettled_payload_bytes, Some(block.byte_count()));
    assert_eq!(pause.confirmed_payload_bytes, 0);
    assert!(matches!(
        ledger.reserve(block)?,
        ReserveOutcome::Inactive(SeedIntent::Paused)
    ));
    assert_eq!(
        ledger.resume().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(ledger.settle(&first, 4_097)?.confirmed_payload_bytes, 4_097);
    drop(ledger);

    let mut ledger = current_ledger(&path)?;
    assert_eq!(ledger.snapshot().intent, SeedIntent::Paused);
    assert_eq!(ledger.resume()?.intent, SeedIntent::Active);
    let last = reserve(&mut ledger, 0, 16_384)?;
    let stop = ledger.stop()?;
    assert_eq!(stop.intent, SeedIntent::Stopped);
    assert_eq!(stop.unsettled_payload_bytes, Some(block.byte_count()));
    assert!(matches!(
        ledger.reserve(block)?,
        ReserveOutcome::Inactive(SeedIntent::Stopped)
    ));
    assert_eq!(ledger.settle(&last, 8)?.confirmed_payload_bytes, 4_105);
    drop(ledger);

    let mut ledger = current_ledger(&path)?;
    assert_eq!(ledger.snapshot().confirmed_payload_bytes, 4_105);
    assert_eq!(ledger.resume()?.intent, SeedIntent::Stopped);
    assert_eq!(ledger.snapshot().unsettled_payload_bytes, None);
    Ok(())
}

#[test]
fn stale_and_oversized_settlements_preserve_the_pending_block() -> io::Result<()> {
    let root = private_state()?;
    let path = root.path().join("seed");
    let mut ledger = SeedLedger::initialize(&path, INFO_HASH, fixture_members(), None)?;
    let first = reserve(&mut ledger, 0, 10)?;
    assert_eq!(ledger.settle(&first, 0)?.confirmed_payload_bytes, 0);
    let second = reserve(&mut ledger, 0, 10)?;

    for attempt in [ledger.settle(&first, 10), ledger.settle(&second, 11)] {
        assert_eq!(attempt.unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }
    assert_eq!(
        ledger.snapshot().unsettled_payload_bytes,
        NonZeroU32::new(10)
    );
    assert_eq!(ledger.settle(&second, 7)?.confirmed_payload_bytes, 7);
    Ok(())
}

#[test]
fn identity_and_bounds_are_checked_before_admission() -> io::Result<()> {
    let root = private_state()?;
    let path = root.path().join("seed");
    assert!(SeedLedger::initialize(&path, "invalid", fixture_members(), None).is_err());
    assert!(
        SeedLedger::initialize(&path, &INFO_HASH.to_uppercase(), fixture_members(), None).is_err()
    );
    assert!(!path.exists());

    let ledger = SeedLedger::initialize(&path, INFO_HASH, fixture_members(), None)?;
    assert_eq!(
        SeedLedger::initialize(&path, INFO_HASH, fixture_members(), None)
            .err()
            .expect("existing ledger")
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    drop(ledger);
    assert!(SeedLedger::open(&path, OTHER_INFO_HASH, fixture_members()).is_err());
    assert!(SeedLedger::open(&path, INFO_HASH, approve(vec![member(0, 0, 1)])?).is_err());
    let mut ledger = current_ledger(&path)?;
    assert!(VerifiedBlock::new(0, 0).is_err());
    assert!(VerifiedBlock::new(0, 16_385).is_err());
    assert!(VerifiedBlock::new(u64::MAX, 1).is_err());
    assert!(
        ledger
            .reserve(VerifiedBlock {
                offset: u64::MAX,
                byte_count: NonZeroU32::MIN
            })
            .is_err()
    );
    assert_eq!(ledger.snapshot().confirmed_payload_bytes, 0);
    assert_eq!(ledger.snapshot().unsettled_payload_bytes, None);
    Ok(())
}

#[test]
fn corruption_and_missing_ledgers_do_not_reset_accounting() -> io::Result<()> {
    let root = private_state()?;
    let path = root.path().join("seed");
    drop(SeedLedger::initialize(
        &path,
        INFO_HASH,
        fixture_members(),
        None,
    )?);
    let record = path.join(LEDGER_FILE);
    let initial: serde_json::Value = serde_json::from_slice(&fs::read(&record)?)?;
    for field in ["pending", "ratio_limit", "member_indices"] {
        let mut incomplete = initial.clone();
        incomplete
            .as_object_mut()
            .expect("ledger object")
            .remove(field);
        let bytes = serde_json::to_vec(&incomplete)?;
        fs::write(&record, &bytes)?;
        assert_eq!(
            SeedLedger::pause_saved(&path, INFO_HASH)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(fs::read(&record)?, bytes);
        assert_eq!(
            current_ledger(&path)
                .err()
                .expect("incomplete ledger")
                .kind(),
            io::ErrorKind::InvalidData
        );
    }
    fs::write(&record, b"{ partial")?;
    assert_eq!(
        current_ledger(&path).err().expect("invalid ledger").kind(),
        io::ErrorKind::InvalidData
    );
    fs::write(&record, serde_json::to_vec(&initial)?)?;
    let legacy = write_legacy_record(&path)?;
    for (mut bytes, bound) in [
        (legacy, MAX_LEGACY_RECORD_BYTES),
        (serde_json::to_vec(&initial)?, MAX_RECORD_BYTES),
    ] {
        bytes.resize(usize::try_from(bound).expect("test record bound") + 1, b' ');
        fs::write(&record, bytes)?;
        assert_eq!(
            current_ledger(&path)
                .err()
                .expect("oversized ledger")
                .kind(),
            io::ErrorKind::InvalidData
        );
    }
    fs::remove_file(record)?;
    assert_eq!(
        current_ledger(&path).err().expect("missing ledger").kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(
        SeedLedger::initialize(&path, INFO_HASH, fixture_members(), None)
            .err()
            .expect("existing seed")
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    Ok(())
}

#[test]
fn lost_store_fails_closed_in_the_current_process() -> io::Result<()> {
    let root = private_state()?;
    let path = root.path().join("seed");
    let mut ledger = SeedLedger::initialize(&path, INFO_HASH, fixture_members(), Some(ratio(500)))?;
    let first = reserve(&mut ledger, 0, 10)?;
    fs::remove_file(path.join(LEDGER_FILE))?;
    assert!(ledger.settle(&first, 10).is_err());
    let snapshot = ledger.snapshot();
    assert_eq!(snapshot.hold, Some(SeedHold::PersistenceFailed));
    assert_eq!(snapshot.confirmed_payload_bytes, 0);
    assert_eq!(snapshot.unsettled_payload_bytes, NonZeroU32::new(10));
    assert!(matches!(
        ledger.reserve(VerifiedBlock::new(0, 1)?)?,
        ReserveOutcome::Held(SeedHold::PersistenceFailed)
    ));
    assert!(ledger.stop().is_err());
    Ok(())
}

#[test]
fn process_exit_holds_uncertain_reservation_and_keeps_confirmed_totals() -> io::Result<()> {
    let root = private_state()?;
    let path = root.path().join("seed");
    let mut ledger = SeedLedger::initialize(&path, INFO_HASH, fixture_members(), Some(ratio(500)))?;
    let first = reserve(&mut ledger, 0, 1_024)?;
    assert_eq!(ledger.settle(&first, 7)?.confirmed_payload_bytes, 7);
    drop(ledger);

    run_worker(&path, "interrupt", CRASH_EXIT)?;
    let before_expansion = fs::read(path.join(LEDGER_FILE))?;
    let expansion = SeedLedger::open_expanding(&path, INFO_HASH, expanded_fixture_members()?, &[]);
    assert_eq!(
        expansion.err().expect("interrupted reservation").kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(fs::read(path.join(LEDGER_FILE))?, before_expansion);
    let mut ledger = SeedLedger::open_expanding(&path, INFO_HASH, fixture_members(), &[])?;
    let snapshot = ledger.snapshot();
    assert_eq!(snapshot.intent, SeedIntent::Paused);
    assert_eq!(snapshot.hold, Some(SeedHold::InterruptedUpload));
    assert_eq!(snapshot.confirmed_payload_bytes, 7);
    assert_eq!(snapshot.confirmed_distinct_members, 1);
    assert_eq!(snapshot.unsettled_payload_bytes, NonZeroU32::new(16_384));
    assert!(matches!(
        ledger.reserve(VerifiedBlock::new(0, 1)?)?,
        ReserveOutcome::Held(SeedHold::InterruptedUpload)
    ));
    assert_eq!(
        ledger.resume().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(ledger.stop()?.intent, SeedIntent::Stopped);
    drop(ledger);

    let snapshot = current_ledger(&path)?.snapshot();
    assert_eq!(snapshot.intent, SeedIntent::Stopped);
    assert_eq!(snapshot.hold, Some(SeedHold::InterruptedUpload));
    assert_eq!(snapshot.confirmed_payload_bytes, 7);
    Ok(())
}

#[test]
fn second_process_cannot_acquire_the_same_ledger() -> io::Result<()> {
    let root = private_state()?;
    let path = root.path().join("seed");
    let ledger = SeedLedger::initialize(&path, INFO_HASH, fixture_members(), None)?;
    assert_eq!(
        current_ledger(&path).err().expect("held lock").kind(),
        io::ErrorKind::WouldBlock
    );
    run_worker(&path, "contended", CONTENDED_EXIT)?;
    drop(ledger);
    assert_eq!(current_ledger(&path)?.snapshot().intent, SeedIntent::Active);
    Ok(())
}

fn run_worker(path: &Path, action: &str, expected_exit: i32) -> io::Result<()> {
    let (_, test_module) = module_path!()
        .split_once("::")
        .expect("module within crate");
    let output = Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            &format!("{test_module}::ledger_worker"),
            "--nocapture",
        ])
        .env(WORKER_PATH, path)
        .env(WORKER_ACTION, action)
        .output()?;
    assert_eq!(
        output.status.code(),
        Some(expected_exit),
        "worker stdout {}\nworker stderr {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

#[test]
fn accepted_prefix_counts_only_the_distinct_members_it_touches() -> io::Result<()> {
    let root = private_state()?;
    let path = root.path().join("seed");
    let mut ledger = SeedLedger::initialize(&path, INFO_HASH, fixture_members(), None)?;
    let start = 32_768;
    let length = 16_384;
    let crossing = reserve(&mut ledger, start, length)?;
    assert_eq!(ledger.snapshot().confirmed_distinct_members, 0);
    assert_eq!(ledger.settle(&crossing, 0)?.confirmed_distinct_members, 0);

    let crossing = reserve(&mut ledger, start, length)?;
    let prefix = ledger.settle(&crossing, 4_096)?;
    assert_eq!(prefix.confirmed_distinct_members, 1);
    assert_eq!(prefix.confirmed_payload_bytes, 4_096);
    let crossing = reserve(&mut ledger, start, length)?;
    let prefix = ledger.settle(&crossing, 4_097)?;
    assert_eq!(prefix.confirmed_distinct_members, 2);
    assert_eq!(prefix.confirmed_payload_bytes, 8_193);
    drop(ledger);

    let mut ledger = current_ledger(&path)?;
    assert_eq!(ledger.snapshot().confirmed_distinct_members, 2);
    let crossing = reserve(&mut ledger, start, length)?;
    let replay = ledger.settle(&crossing, length)?;
    assert_eq!(replay.confirmed_distinct_members, 2);
    assert_eq!(replay.confirmed_payload_bytes, 24_577);
    Ok(())
}

#[test]
fn ledger_rejects_changed_approval_even_with_the_same_byte_denominator() -> io::Result<()> {
    let root = private_state()?;
    let path = root.path().join("seed");
    assert!(approve(vec![member(2, 100, 10), member(3, 109, 10)]).is_err());
    assert!(approve(vec![member(2, 100, 10), member(2, 110, 10)]).is_err());
    let members = approve(vec![member(2, 100, 10), member(4, 115, 10)])?;
    assert_eq!(members.payload_bytes().get(), 20);
    drop(SeedLedger::initialize(
        &path,
        INFO_HASH,
        members,
        Some(ratio(100)),
    )?);

    for changed in [
        vec![member(2, 100, 10), member(3, 115, 10)],
        vec![member(2, 100, 10), member(4, 110, 10)],
        vec![member(2, 100, 11), member(4, 115, 9)],
    ] {
        let reopened = SeedLedger::open(&path, INFO_HASH, approve(changed)?);
        assert_eq!(
            reopened.err().expect("different approved members").kind(),
            io::ErrorKind::InvalidData
        );
    }
    let reversed = approve(vec![member(4, 115, 10), member(2, 100, 10)])?;
    let mut ledger = SeedLedger::open(&path, INFO_HASH, reversed)?;
    assert_eq!(ledger.snapshot().verified_payload_bytes.get(), 20);
    let rejected = ledger.reserve(VerifiedBlock::new(109, 7)?).unwrap_err();
    assert_eq!(rejected.kind(), io::ErrorKind::InvalidInput);
    assert_eq!(ledger.snapshot().intent, SeedIntent::Active);
    assert_eq!(ledger.snapshot().unsettled_payload_bytes, None);
    let sparse = reserve(&mut ledger, 115, 1)?;
    assert_eq!(ledger.settle(&sparse, 1)?.confirmed_distinct_members, 1);
    Ok(())
}

#[test]
fn all_approved_member_positions_fit_the_saved_record_bound() -> io::Result<()> {
    let root = private_state()?;
    let path = root.path().join("seed");
    let count = u64::try_from(MAX_APPROVED_MEMBERS).expect("fixture member count");
    let ranges: Vec<_> = (0..count)
        .map(|offset| member(u64::MAX - count + offset, offset, 1))
        .collect();
    let mut ledger = SeedLedger::initialize(&path, INFO_HASH, approve(ranges.clone())?, None)?;
    let reservation = reserve(
        &mut ledger,
        0,
        u32::try_from(count).expect("fixture upload size"),
    )?;
    let snapshot = ledger.settle(
        &reservation,
        u32::try_from(count).expect("fixture upload size"),
    )?;
    assert_eq!(u64::from(snapshot.confirmed_distinct_members), count);
    assert!(fs::metadata(path.join(LEDGER_FILE))?.len() <= MAX_RECORD_BYTES);
    drop(ledger);
    let reopened = SeedLedger::open(&path, INFO_HASH, approve(ranges)?)?;
    assert_eq!(reopened.snapshot(), snapshot);
    assert!(approve(vec![member(0, 0, 1); MAX_APPROVED_MEMBERS + 1]).is_err());
    Ok(())
}

fn write_legacy_record(path: &Path) -> io::Result<Vec<u8>> {
    let stored = path.join(LEDGER_FILE);
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(&stored)?)?;
    record["version"] = LEGACY_SCHEMA_VERSION.into();
    record
        .as_object_mut()
        .expect("ledger object")
        .remove("member_indices");
    let legacy = serde_json::to_vec(&record)?;
    fs::write(stored, &legacy)?;
    Ok(legacy)
}

#[test]
fn legacy_expansion_remaps_contributors_across_words_and_survives_repeated_expansion()
-> io::Result<()> {
    let root = private_state()?;
    let path = root.path().join("seed");
    let original: Vec<_> = (1..=65).map(|i| member(2 * i, 2 * i, 1)).collect();
    let mut ledger = SeedLedger::initialize(&path, INFO_HASH, approve(original.clone())?, None)?;
    for index in [128, 130] {
        let reservation = reserve(&mut ledger, index, 1)?;
        ledger.settle(&reservation, 1)?;
    }
    let old_snapshot = ledger.snapshot();
    drop(ledger);
    let legacy_bytes = write_legacy_record(&path)?;
    let reopen = SeedLedger::open(&path, INFO_HASH, approve(original.clone())?)?;
    assert_eq!(reopen.snapshot(), old_snapshot);
    drop(reopen);
    assert_eq!(
        SeedLedger::saved_history(&path, INFO_HASH)?.snapshot(),
        old_snapshot
    );
    assert_eq!(fs::read(path.join(LEDGER_FILE))?, legacy_bytes);

    let mut expanded = original.clone();
    expanded.extend([member(1, 1, 1), member(129, 129, 1)]);
    let reverse_indices: Vec<_> = original
        .iter()
        .rev()
        .map(|member| member.file_index)
        .collect();
    let mut ledger = SeedLedger::open_expanding(
        &path,
        INFO_HASH,
        approve(expanded.clone())?,
        &reverse_indices,
    )?;
    assert_eq!(ledger.snapshot().confirmed_payload_bytes, 2);
    assert_eq!(ledger.snapshot().confirmed_distinct_members, 2);
    for (index, distinct) in [(128, 2), (130, 2), (1, 3), (129, 4)] {
        let reservation = reserve(&mut ledger, index, 1)?;
        assert_eq!(
            ledger.settle(&reservation, 1)?.confirmed_distinct_members,
            distinct
        );
    }
    drop(ledger);

    expanded.push(member(0, 0, 1));
    let ledger = SeedLedger::open_expanding(&path, INFO_HASH, approve(expanded.clone())?, &[])?;
    let snapshot = ledger.snapshot();
    assert_eq!(snapshot.confirmed_payload_bytes, 6);
    assert_eq!(snapshot.confirmed_distinct_members, 4);
    assert_eq!(snapshot.verified_payload_bytes.get(), 68);
    drop(ledger);
    assert_eq!(
        SeedLedger::open_expanding(&path, INFO_HASH, approve(expanded)?, &reverse_indices)?
            .snapshot(),
        snapshot
    );
    assert_eq!(
        SeedLedger::saved_history(&path, INFO_HASH)?.snapshot(),
        snapshot
    );

    let before_downgrade = fs::read(path.join(LEDGER_FILE))?;
    let downgrade =
        SeedLedger::open_expanding(&path, INFO_HASH, approve(original)?, &reverse_indices);
    assert_eq!(
        downgrade.err().expect("approval shrink").kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(fs::read(path.join(LEDGER_FILE))?, before_downgrade);
    Ok(())
}

#[test]
fn approved_expansion_reuses_saved_ratio_and_respects_explicit_intent() -> io::Result<()> {
    let root = private_state()?;
    let old_minimum = NonZeroU32::new(2).expect("positive fixture minimum");
    let previous = || ApprovedMembers::new(vec![member(1, 4, 4)], old_minimum);
    let expanded = || approve(vec![member(0, 0, 4), member(1, 4, 4)]);
    let path = root.path().join("ratio");
    let mut ledger = SeedLedger::initialize(&path, INFO_HASH, previous()?, Some(ratio(500)))?;
    let reservation = reserve(&mut ledger, 4, 2)?;
    assert_eq!(
        ledger.settle(&reservation, 2)?.intent,
        SeedIntent::RatioStopped
    );
    drop(ledger);
    write_legacy_record(&path)?;

    let mut ledger = SeedLedger::open_expanding(&path, INFO_HASH, expanded()?, &[1])?;
    let snapshot = ledger.snapshot();
    assert_eq!(snapshot.intent, SeedIntent::Active);
    assert_eq!(snapshot.ratio_limit, Some(ratio(500)));
    assert_eq!(snapshot.confirmed_payload_bytes, 2);
    assert_eq!(snapshot.verified_payload_bytes.get(), 8);
    assert!(matches!(
        ledger.reserve(VerifiedBlock::new(0, 3)?)?,
        ReserveOutcome::BeyondBudget
    ));
    let reservation = reserve(&mut ledger, 0, 2)?;
    assert_eq!(
        ledger.settle(&reservation, 2)?.intent,
        SeedIntent::RatioStopped
    );
    drop(ledger);
    let insufficient = approve(vec![member(0, 0, 4), member(1, 4, 4), member(2, 8, 1)])?;
    assert_eq!(
        SeedLedger::open_expanding(&path, INFO_HASH, insufficient, &[])?
            .snapshot()
            .intent,
        SeedIntent::RatioStopped
    );

    for (name, expected) in [
        ("paused", SeedIntent::Paused),
        ("stopped", SeedIntent::Stopped),
    ] {
        let path = root.path().join(name);
        let mut ledger = SeedLedger::initialize(&path, INFO_HASH, previous()?, Some(ratio(500)))?;
        if expected == SeedIntent::Paused {
            ledger.pause()?;
        } else {
            ledger.stop()?;
        }
        drop(ledger);
        let expanded = SeedLedger::open_expanding(&path, INFO_HASH, expanded()?, &[])?;
        assert_eq!(expanded.snapshot().intent, expected, "{name}");
        assert_eq!(expanded.snapshot().ratio_limit, Some(ratio(500)), "{name}");
    }
    Ok(())
}

#[test]
fn explicit_pause_after_ratio_stop_still_holds_after_expansion() -> io::Result<()> {
    let root = private_state()?;
    for (name, saved) in [("live", false), ("saved", true)] {
        let path = root.path().join(name);
        let first = member(1, 4, 4);
        let mut ledger =
            SeedLedger::initialize(&path, INFO_HASH, approve(vec![first])?, Some(ratio(500)))?;
        let reservation = reserve(&mut ledger, 4, 2)?;
        assert_eq!(
            ledger.settle(&reservation, 2)?.intent,
            SeedIntent::RatioStopped
        );

        let paused = if saved {
            drop(ledger);
            SeedLedger::pause_saved(&path, INFO_HASH)?
        } else {
            let paused = ledger.pause()?;
            drop(ledger);
            paused
        };
        assert_eq!(paused.intent, SeedIntent::Paused, "{name}");
        assert!(!paused.can_resume, "{name}");

        let expanded = || approve(vec![member(0, 0, 4), first]);
        let ledger = SeedLedger::open_expanding(&path, INFO_HASH, expanded()?, &[])?;
        drop(ledger);
        let mut ledger = SeedLedger::open(&path, INFO_HASH, expanded()?)?;
        let snapshot = ledger.snapshot();
        assert_eq!(snapshot.intent, SeedIntent::Paused, "{name}");
        assert_eq!(snapshot.confirmed_payload_bytes, 2, "{name}");
        assert_eq!(snapshot.ratio_limit, Some(ratio(500)), "{name}");
        assert!(snapshot.can_resume, "{name}");
        assert!(matches!(
            ledger.reserve(VerifiedBlock::new(0, 1)?)?,
            ReserveOutcome::Inactive(SeedIntent::Paused)
        ));
    }
    Ok(())
}

#[test]
fn saved_pause_keeps_the_lock_and_interrupted_upload_invariants() -> io::Result<()> {
    let root = private_state()?;
    let path = root.path().join("seed");
    let mut ledger = SeedLedger::initialize(&path, INFO_HASH, fixture_members(), Some(ratio(500)))?;
    let confirmed = reserve(&mut ledger, 0, 7)?;
    ledger.settle(&confirmed, 7)?;
    let _interrupted = reserve(&mut ledger, 0, 10)?;
    assert_eq!(
        SeedLedger::pause_saved(&path, INFO_HASH)
            .unwrap_err()
            .kind(),
        io::ErrorKind::WouldBlock
    );
    drop(ledger);

    let paused = SeedLedger::pause_saved(&path, INFO_HASH)?;
    assert_eq!(paused.intent, SeedIntent::Paused);
    assert_eq!(paused.confirmed_payload_bytes, 7);
    assert_eq!(paused.confirmed_distinct_members, 1);
    assert_eq!(paused.ratio_limit, Some(ratio(500)));
    assert_eq!(paused.hold, Some(SeedHold::InterruptedUpload));
    assert_eq!(paused.unsettled_payload_bytes, NonZeroU32::new(10));
    assert!(!paused.can_resume);

    let mut ledger = current_ledger(&path)?;
    assert_eq!(ledger.snapshot(), paused);
    let stopped = ledger.stop()?;
    drop(ledger);
    assert_eq!(SeedLedger::pause_saved(&path, INFO_HASH)?, stopped);
    assert_eq!(stopped.intent, SeedIntent::Stopped);
    Ok(())
}

#[test]
fn ledger_rejects_contributor_bits_outside_the_approved_members() -> io::Result<()> {
    let root = private_state()?;
    let path = root.path().join("seed");
    let mut ledger = SeedLedger::initialize(&path, INFO_HASH, fixture_members(), None)?;
    let permit = reserve(&mut ledger, 0, 1)?;
    assert_eq!(ledger.settle(&permit, 1)?.confirmed_distinct_members, 1);
    drop(ledger);
    let path_record = path.join(LEDGER_FILE);
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(&path_record)?)?;
    record["contributed_members"][0] = serde_json::json!(4);
    fs::write(path_record, serde_json::to_vec(&record)?)?;
    assert_eq!(
        current_ledger(&path)
            .err()
            .expect("invalid contributor slot")
            .kind(),
        io::ErrorKind::InvalidData
    );
    Ok(())
}

#[test]
fn expansion_refuses_lost_or_rebound_legacy_approval_without_rewriting() -> io::Result<()> {
    let root = private_state()?;
    let path = root.path().join("seed");
    let original = vec![member(2, 20, 10), member(4, 40, 10)];
    let earlier = member(0, 0, 10);
    let expanded = vec![earlier, original[0], original[1]];
    drop(SeedLedger::initialize(
        &path,
        INFO_HASH,
        approve(original.clone())?,
        None,
    )?);
    let legacy = write_legacy_record(&path)?;
    for (case, hash, members, witness) in [
        ("no witness", INFO_HASH, expanded.clone(), vec![]),
        ("incomplete witness", INFO_HASH, expanded.clone(), vec![2]),
        ("duplicate witness", INFO_HASH, expanded.clone(), vec![2, 2]),
        ("wrong witness", INFO_HASH, expanded.clone(), vec![0, 2]),
        (
            "wrong torrent",
            OTHER_INFO_HASH,
            expanded.clone(),
            vec![2, 4],
        ),
        (
            "same size rebind",
            INFO_HASH,
            vec![earlier, original[0]],
            vec![2, 4],
        ),
        (
            "lost member",
            INFO_HASH,
            vec![earlier, member(1, 10, 10), original[0]],
            vec![2, 4],
        ),
        (
            "changed offset",
            INFO_HASH,
            vec![earlier, original[0], member(4, 41, 10)],
            vec![2, 4],
        ),
        (
            "changed length",
            INFO_HASH,
            vec![earlier, original[0], member(4, 40, 11)],
            vec![2, 4],
        ),
    ] {
        let attempt = SeedLedger::open_expanding(&path, hash, approve(members)?, &witness);
        assert_eq!(
            attempt.err().expect(case).kind(),
            io::ErrorKind::InvalidData,
            "{case}"
        );
        assert_eq!(fs::read(path.join(LEDGER_FILE))?, legacy, "{case}");
    }
    assert_eq!(
        SeedLedger::open(&path, INFO_HASH, approve(original)?)?
            .snapshot()
            .verified_payload_bytes
            .get(),
        20
    );
    Ok(())
}

#[test]
fn expansion_reopens_after_process_exit_and_rejects_corrupt_member_indices() -> io::Result<()> {
    let root = private_state()?;
    let path = root.path().join("seed");
    let mut ledger = SeedLedger::initialize(&path, INFO_HASH, fixture_members(), Some(ratio(500)))?;
    let reservation = reserve(&mut ledger, 0, 7)?;
    ledger.settle(&reservation, 7)?;
    drop(ledger);
    write_legacy_record(&path)?;

    run_worker(&path, "expand", EXPANDED_EXIT)?;
    let ledger = SeedLedger::open(&path, INFO_HASH, expanded_fixture_members()?)?;
    assert_eq!(ledger.snapshot().confirmed_payload_bytes, 7);
    assert_eq!(ledger.snapshot().confirmed_distinct_members, 1);
    assert_eq!(ledger.snapshot().verified_payload_bytes.get(), 65_536);
    assert_eq!(ledger.snapshot().ratio_limit, Some(ratio(500)));
    drop(ledger);

    let stored = path.join(LEDGER_FILE);
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(&stored)?)?;
    // A different, ordered index list must still match the recorded geometry.
    record["member_indices"] = serde_json::json!([0, 1, 3]);
    let corrupt = serde_json::to_vec(&record)?;
    fs::write(&stored, &corrupt)?;
    assert!(SeedLedger::open(&path, INFO_HASH, expanded_fixture_members()?).is_err());
    let mut candidate = expanded_fixture_members()?.ranges;
    candidate.push(member(3, 65_536, 1));
    assert!(SeedLedger::open_expanding(&path, INFO_HASH, approve(candidate)?, &[0, 1, 2]).is_err());
    assert_eq!(fs::read(stored)?, corrupt);
    Ok(())
}

#[test]
fn ledger_worker() -> io::Result<()> {
    let Some(path) = std::env::var_os(WORKER_PATH) else {
        return Ok(());
    };
    let path = Path::new(&path);
    match std::env::var(WORKER_ACTION).as_deref() {
        Ok("interrupt") => {
            let mut ledger = current_ledger(path)?;
            let _reservation = reserve(&mut ledger, 32_768, 16_384)?;
            assert_eq!(ledger.pause()?.intent, SeedIntent::Paused);
            // Simulate process loss with an outstanding durable reservation,
            // before the reservation or its ledger can run their destructors.
            std::process::exit(CRASH_EXIT);
        }
        Ok("expand") => {
            let _ledger =
                SeedLedger::open_expanding(path, INFO_HASH, expanded_fixture_members()?, &[0, 1])?;
            std::process::exit(EXPANDED_EXIT);
        }
        Ok("contended") => {
            assert_eq!(
                current_ledger(path).err().expect("held lock").kind(),
                io::ErrorKind::WouldBlock
            );
            std::process::exit(CONTENDED_EXIT);
        }
        state => panic!("unknown ledger test worker action {state:?}"),
    }
}
