use super::*;
use std::fs::{self, File};
use std::io::Write;

use crate::application::{BatchRun, Session};
use crate::download;
use crate::plan::{Plan, ProviderLocator};
use crate::run_plan::{BatchPlan, BatchRowId, BorrowedPlan, CatalogId, RunView};
use crate::torrent::{TorrentFile, TorrentMemberVerification};

fn catalog(version: &str, indices: &[usize]) -> io::Result<Plan> {
    let roms = indices.iter().map(|index| format!(
        "<rom name=\"file-{index}.bin\" size=\"3\" md5=\"900150983cd24fb0d6963f7d28e17f72\"/>"
    )).collect::<String>();
    let xml = format!(
        "<datafile><header><name>Shared catalog</name><version>{version}</version></header><game name=\"Shared set\">{roms}</game></datafile>"
    );
    let mut plan = Plan::from_dat(xml.as_bytes())?;
    for (rom, &index) in plan.sets_mut()[0].roms.iter_mut().zip(indices) {
        rom.source = Some(ProviderLocator::BitTorrent(TorrentFile {
            info_hash: "ab".repeat(20),
            index,
            path: format!("owned/file-{index}.bin"),
            size: 3,
        }));
    }
    plan.upgrade();
    Ok(plan)
}

fn batch_catalogs() -> io::Result<Vec<BatchPlan>> {
    Ok(vec![
        BatchPlan {
            plan: catalog("one", &[0])?,
            region: None,
        },
        BatchPlan {
            plan: catalog("two", &[1])?,
            region: None,
        },
    ])
}

fn receipt(index: usize) -> TorrentMemberVerification {
    let start = u64::try_from(index).unwrap() * 3;
    TorrentMemberVerification::from_range(&(start..start + 3), 3, 9)
}

fn report_path(approval: &SavedSeedApproval) -> PathBuf {
    approval
        .workspace
        .join("results-00000000000000000001-sharing.jsonl")
}

fn write_records(approval: &SavedSeedApproval, records: &[serde_json::Value]) -> io::Result<()> {
    let mut report = File::create(report_path(approval))?;
    for record in records {
        serde_json::to_writer(&mut report, record).map_err(io::Error::other)?;
        writeln!(report)?;
    }
    Ok(())
}

fn read_records(approval: &SavedSeedApproval) -> io::Result<Vec<serde_json::Value>> {
    fs::read_to_string(report_path(approval))?
        .lines()
        .map(|line| serde_json::from_str(line).map_err(io::Error::other))
        .collect()
}

// Owned metadata fixtures exercise persisted approval and receipt restoration.
// Preparing a job here does not start a peer session or authorize an upload.
fn saved_fixture(
    root: &Path,
    name: &str,
    definition: BorrowedPlan<'_>,
) -> io::Result<SavedSeedApproval> {
    let workspace = root.join(name);
    let saved = download::approve_workspace_run(&workspace, definition, None)?
        .expect("a new workspace retains its reviewed definition");
    let view = RunView::new(saved.plan.as_borrowed())?;
    let mut records = Vec::new();
    for row in view.rows() {
        let Some(ProviderLocator::BitTorrent(source)) = &row.rom.source else {
            panic!("fixture must select a torrent member");
        };
        let mut record = serde_json::json!({
            "row_index": row.ordinal,
            "plan_sha256": saved.fingerprint,
            "set_index": row.global_set_index + 1,
            "rom": row.rom.name,
            "source": row.rom.source,
            "outcome": "verified",
            "bytes_downloaded": 3,
            "total_bytes": 3,
            "torrent_member": receipt(source.index),
        });
        if view.is_batch() {
            record["origin"] = serde_json::to_value(row.origin).map_err(io::Error::other)?;
        }
        records.push(record);
    }
    let approval = SavedSeedApproval {
        info_hash: "ab".repeat(20),
        plan_path: saved.path,
        plan_fingerprint: saved.fingerprint,
        workspace,
        rows: view.rows().map(|row| row.ordinal).collect(),
    };
    // Transfer start binds this marker before any result records are published.
    fs::write(
        approval.workspace.join("reviewed-plan.sha256"),
        &approval.plan_fingerprint,
    )?;
    write_records(&approval, &records)?;
    Ok(approval)
}

fn stored_job(approval: &SavedSeedApproval) -> SavedSeedJob {
    SavedSeedJob {
        info_hash: approval.info_hash.clone(),
        plan_path: approval.plan_path.clone(),
        plan_fingerprint: approval.plan_fingerprint.clone(),
        workspace: approval.workspace.clone(),
        rows: approval.rows.clone(),
        metainfo: b"owned fixture metadata".to_vec(),
    }
}

#[test]
fn saved_batch_jobs_reload_original_catalog_rows_and_exact_receipts() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let catalogs = batch_catalogs()?;
    let ids: Vec<CatalogId> = catalogs
        .iter()
        .map(|entry| entry.plan.catalog().sha256.parse())
        .collect::<io::Result<_>>()?;
    let approval = saved_fixture(directory.path(), "batch", BorrowedPlan::Batch(&catalogs))?;
    let job = stored_job(&approval);
    let state = directory.path().join("sharing");
    let store = SeedJobStore::open(&state).map_err(io::Error::other)?;
    store.register(&job).map_err(io::Error::other)?;
    drop(store);
    let store = SeedJobStore::open(&state).map_err(io::Error::other)?;
    let reloaded = store.load(&job.info_hash).map_err(io::Error::other)?;
    let prepared = prepare_job(original_approval(&reloaded), &store)?;
    assert_eq!(prepared.original_member_indices, [0, 1]);
    assert_eq!(prepared.review.members.len(), 2);
    for (index, member) in prepared.review.members.iter().enumerate() {
        assert_eq!(member.row, index + 1);
        assert_eq!(member.index, index);
        assert_eq!(
            member.origin,
            Some(BatchRowId {
                catalog: ids[index],
                row: 0
            })
        );
    }
    assert_eq!(prepared.rows.len(), 1);
    for (index, member) in prepared.rows[0].members().enumerate() {
        assert_eq!(member.source.index, index);
        assert_eq!(member.rom.name, format!("file-{index}.bin"));
        assert_eq!(member.receipt.member, receipt(index));
        assert!(member.receipt.fresh);
        assert_eq!(member.workspace, approval.workspace);
    }
    let saved = SavedRun::open_plan(&approval.plan_path)?;
    assert!(matches!(saved, SavedRun::Batch(_)));
    assert_eq!(
        saved.verified_sharing_completion(&approval, 2)?,
        Some(prepared.review.clone())
    );
    let batch = BatchRun::open_plan(&approval.plan_path)?;
    let second = batch.torrent_sharing_review(Some(2))?;
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].members, vec![prepared.review.members[1].clone()]);
    Ok(())
}

#[test]
fn saved_batch_sharing_rejects_reassigned_missing_or_changed_receipts() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let catalogs = batch_catalogs()?;
    let approval = saved_fixture(directory.path(), "batch", BorrowedPlan::Batch(&catalogs))?;
    let original = read_records(&approval)?;
    let store = SeedJobStore::open(&directory.path().join("sharing")).map_err(io::Error::other)?;
    store
        .register(&stored_job(&approval))
        .map_err(io::Error::other)?;
    assert_eq!(
        prepare_job(approval.clone(), &store)?.review.members.len(),
        2
    );
    let mut cases = Vec::new();
    let mut changed = original.clone();
    changed[1]["origin"] = changed[0]["origin"].clone();
    cases.push(("another catalog with the same local row", changed));
    let mut changed = original.clone();
    changed[1].as_object_mut().unwrap().remove("origin");
    cases.push(("missing batch origin", changed));
    let mut changed = original.clone();
    changed[1]["row_index"] = 1.into();
    cases.push(("another global ordinal", changed));
    let mut changed = original.clone();
    changed[1]["source"] = changed[0]["source"].clone();
    cases.push(("another torrent member", changed));
    let mut changed = original.clone();
    changed[1]["plan_sha256"] = "00".repeat(32).into();
    cases.push(("another saved fingerprint", changed));
    for (name, records) in cases {
        write_records(&approval, &records)?;
        assert!(
            prepare_job(approval.clone(), &store).is_err(),
            "case: {name}"
        );
    }
    let mut missing = original;
    missing[1].as_object_mut().unwrap().remove("torrent_member");
    write_records(&approval, &missing)?;
    let saved = SavedRun::open_plan(&approval.plan_path)?;
    assert!(saved.verified_sharing_completion(&approval, 2)?.is_none());
    assert!(prepare_job(approval, &store).is_err());
    Ok(())
}

#[test]
fn batch_sharing_approval_requires_exact_fingerprint_and_unique_global_rows() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let catalogs = batch_catalogs()?;
    let approval = saved_fixture(directory.path(), "batch", BorrowedPlan::Batch(&catalogs))?;
    let saved = SavedRun::open_plan(&approval.plan_path)?;
    for rows in [vec![0], vec![3], vec![2, 2]] {
        let mut changed = approval.clone();
        changed.rows = rows;
        assert!(saved.saved_seed_addition(&changed).is_err());
    }
    let mut changed = approval.clone();
    changed.plan_fingerprint = "00".repeat(32);
    assert!(saved.saved_seed_addition(&changed).is_err());
    changed = approval.clone();
    changed.info_hash = "cd".repeat(20);
    assert!(saved.saved_seed_addition(&changed).is_err());
    assert_eq!(saved.saved_seed_addition(&approval)?.members.len(), 2);
    Ok(())
}

#[test]
fn batch_sharing_requires_its_full_snapshot_even_with_a_matching_legacy_marker() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let catalogs = batch_catalogs()?;
    let approval = saved_fixture(directory.path(), "batch", BorrowedPlan::Batch(&catalogs))?;
    let saved = SavedRun::open_plan(&approval.plan_path)?;
    fs::write(
        approval.workspace.join("reviewed-plan.sha256"),
        &approval.plan_fingerprint,
    )?;
    fs::remove_file(&approval.plan_path)?;
    assert!(saved.verified_sharing_completion(&approval, 2).is_err());
    assert!(
        saved
            .prepare_verified_seed_rows(&approval.workspace, &approval.rows)
            .is_err()
    );

    let foreign = vec![BatchPlan {
        plan: catalog("foreign", &[0])?,
        region: None,
    }];
    BorrowedPlan::Batch(&foreign).write_json(File::create(&approval.plan_path)?)?;
    assert!(saved.verified_sharing_completion(&approval, 2).is_err());
    assert!(
        saved
            .prepare_verified_seed_rows(&approval.workspace, &approval.rows)
            .is_err()
    );
    Ok(())
}

#[test]
fn mixed_saved_jobs_keep_the_original_batch_origin_and_legacy_additions() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let catalogs = batch_catalogs()?;
    let mut original = saved_fixture(directory.path(), "batch", BorrowedPlan::Batch(&catalogs))?;
    original.rows = vec![2];
    let legacy_plan = catalog("legacy", &[1, 2])?;
    let legacy = saved_fixture(
        directory.path(),
        "legacy",
        BorrowedPlan::Single(&legacy_plan),
    )?;
    let legacy_bytes = fs::read(&legacy.plan_path)?;
    let session = Session::open_plan(&legacy.plan_path)?;
    let legacy_review = session.torrent_sharing_review(None);
    assert_eq!(
        legacy_review[0]
            .members
            .iter()
            .map(|member| member.row)
            .collect::<Vec<_>>(),
        [1, 2]
    );
    assert!(
        legacy_review[0]
            .members
            .iter()
            .all(|member| member.origin.is_none())
    );
    assert!(
        read_records(&legacy)?
            .iter()
            .all(|record| record.get("origin").is_none())
    );
    let reopened = SavedRun::open_plan(&legacy.plan_path)?;
    assert_eq!(reopened.saved_seed_addition(&legacy)?, legacy_review[0]);
    assert_eq!(
        reopened.verified_sharing_completion(&legacy, 1)?,
        Some(legacy_review[0].clone())
    );
    let store = SeedJobStore::open(&directory.path().join("sharing")).map_err(io::Error::other)?;
    store
        .register(&stored_job(&original))
        .map_err(io::Error::other)?;
    store.register_addition(&legacy).map_err(io::Error::other)?;
    let prepared = prepare_job(original.clone(), &store)?;
    assert_eq!(prepared.original_member_indices, [1]);
    assert_eq!(
        prepared
            .review
            .members
            .iter()
            .map(|member| member.index)
            .collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(
        prepared.review.members[0].origin,
        Some(BatchRowId {
            catalog: catalogs[1].plan.catalog().sha256.parse()?,
            row: 0,
        })
    );
    assert_eq!(prepared.review.members[0].row, 2);
    assert!(prepared.review.members[1].origin.is_none());
    assert_eq!(prepared.rows.len(), 2);
    assert_eq!(
        prepared.rows[0].members().next().unwrap().workspace,
        original.workspace
    );
    assert_eq!(prepared.rows[1].members().count(), 2);
    assert_eq!(fs::read(&legacy.plan_path)?, legacy_bytes);
    Ok(())
}

#[test]
fn sharing_registration_binds_the_claimed_origin_to_the_saved_run() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let catalogs = batch_catalogs()?;
    let approval = saved_fixture(directory.path(), "batch", BorrowedPlan::Batch(&catalogs))?;
    let review = SavedRun::open_plan(&approval.plan_path)?.saved_seed_addition(&approval)?;
    let (registration, mut pending) = mpsc::channel(1);
    let sharing = DesktopSharing {
        cache_readers: Default::default(),
        command: mpsc::channel(1).0,
        registration,
        configuration: watch::channel(Configuration {
            settings: DesktopSharingSettings {
                enabled: true,
                bytes_per_second: None,
                ratio_limit: None,
            },
            pacing: None,
            bind: (Ipv4Addr::LOCALHOST, 0).into(),
            discover: false,
            generation: CancellationToken::new(),
        })
        .0,
        events: Arc::new(Mutex::new(DesktopSharingView::default())),
        closed: Arc::new(AtomicBool::new(false)),
    };
    let completion = |origin| CompletedTorrent {
        row: 2,
        origin,
        info_hash: approval.info_hash.clone(),
        metainfo: Bytes::from_static(b"owned fixture metadata"),
    };
    assert!(
        sharing
            .register_verified(
                &approval.plan_path,
                &approval.plan_fingerprint,
                &approval.workspace,
                &review,
                completion(review.members[0].origin),
            )
            .is_err()
    );
    assert!(matches!(
        pending.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
    let mut wrong_review = review.clone();
    wrong_review.members[1].origin = review.members[0].origin;
    sharing.register_verified(
        &approval.plan_path,
        &approval.plan_fingerprint,
        &approval.workspace,
        &wrong_review,
        completion(wrong_review.members[1].origin),
    )?;
    let contradictory = pending.try_recv().unwrap();
    assert!(verified_registration(&contradictory).is_err());
    sharing.register_verified(
        &approval.plan_path,
        &approval.plan_fingerprint,
        &approval.workspace,
        &review,
        completion(review.members[1].origin),
    )?;
    let admitted = pending.try_recv().unwrap();
    assert_eq!(admitted.recent_row, 2);
    assert_eq!(admitted.recent_origin, review.members[1].origin);
    assert_eq!(
        admitted.approval.plan_fingerprint,
        approval.plan_fingerprint
    );
    assert_eq!(verified_registration(&admitted)?, Some(review));
    Ok(())
}

#[test]
fn growing_approvals_wait_for_the_last_addition_before_restarting() {
    let first = Instant::now();
    let mut due = None;
    schedule_approval_start(&mut due, first);
    schedule_approval_start(&mut due, first + Duration::from_millis(100));
    schedule_approval_start(&mut due, first + Duration::from_millis(200));
    // The original 150 ms deadline must not restart a still-growing union.
    assert!(due.unwrap() > first + Duration::from_millis(300));
    assert_eq!(due, Some(first + Duration::from_millis(350)));
}

fn pending_completion(
    approval: &SavedSeedApproval,
    row: usize,
    origin: Option<BatchRowId>,
) -> Box<PendingRegistration> {
    Box::new(PendingRegistration {
        approval: approval.clone(),
        metainfo: Bytes::from_static(b"owned fixture metadata"),
        recent_row: row,
        recent_origin: origin,
    })
}

#[test]
fn queued_completion_wave_keeps_the_final_durable_member_union() -> io::Result<()> {
    exercise_completion_wave(true).map(|_| ())
}

fn exercise_completion_wave(coalesce: bool) -> io::Result<serde_json::Value> {
    let directory = tempfile::tempdir()?;
    let catalogs = vec![BatchPlan {
        plan: catalog("owned wave", &(0..1706).collect::<Vec<_>>())?,
        region: None,
    }];
    let approval = saved_fixture(directory.path(), "wave", BorrowedPlan::Batch(&catalogs))?;
    let review = SavedRun::open_plan(&approval.plan_path)?.saved_seed_addition(&approval)?;
    let mut records = read_records(&approval)?;
    for (index, record) in records.iter_mut().enumerate() {
        let offset = u64::try_from(index).unwrap() * 3;
        record["torrent_member"] = serde_json::to_value(TorrentMemberVerification::from_range(
            &(offset..offset + 3),
            3,
            5118,
        ))
        .map_err(io::Error::other)?;
    }
    let store =
        Arc::new(SeedJobStore::open(&directory.path().join("sharing")).map_err(io::Error::other)?);
    let config = watch::channel(Configuration {
        settings: DesktopSharingSettings {
            enabled: true,
            bytes_per_second: None,
            ratio_limit: None,
        },
        pacing: None,
        bind: (Ipv4Addr::LOCALHOST, 0).into(),
        discover: false,
        generation: CancellationToken::new(),
    });
    let view = Arc::new(Mutex::new(DesktopSharingView::default()));
    let mut jobs = BTreeMap::new();
    let (send, mut receive) = mpsc::channel(COMMAND_CAPACITY);
    let mut checked_batches = 0;
    let mut completed = Vec::new();
    let mut validation_time = Duration::ZERO;
    let mut persistence_time = Duration::ZERO;
    let mut admission_time = Duration::ZERO;
    let mut work = crate::test_work::SharingWork::default();
    let elapsed = std::time::Instant::now();
    // 374 previously qualified members, followed by the measured 1,332-completion shape.
    for wave in review.members[374..].chunks(COMMAND_CAPACITY) {
        write_records(&approval, &records[..wave.last().unwrap().row])?;
        let admitted = std::time::Instant::now();
        for member in wave {
            send.try_send(pending_completion(&approval, member.row, member.origin))
                .unwrap();
        }
        if wave.len() == COMMAND_CAPACITY {
            assert!(matches!(
                send.try_send(pending_completion(&approval, 1, review.members[0].origin)),
                Err(mpsc::error::TrySendError::Full(_))
            ));
        }
        admission_time += admitted.elapsed();
        while !receive.is_empty() {
            let first = receive.try_recv().unwrap();
            let batches = if coalesce {
                take_registration_batches(first, &mut receive)
            } else {
                // Matched per-completion reference: same validator and durable writes,
                // without coalescing. Used only by the opt-in owned measurement.
                vec![RegistrationBatch::new(first)]
            };
            assert_eq!(
                batches.len(),
                1,
                "a queued wave with one exact approval needs one validation"
            );
            for batch in batches {
                checked_batches += 1;
                completed.extend(batch.completions.iter().map(|completion| completion.row));
                crate::test_work::take();
                let checking = std::time::Instant::now();
                let qualified =
                    verified_registration_batch(&batch)?.expect("fresh receipts qualify");
                validation_time += checking.elapsed();
                let observed = crate::test_work::take();
                assert_eq!(
                    observed,
                    crate::test_work::SharingWork {
                        plan_opens: 1,
                        fingerprint_reads: 2,
                        receipt_scans: 1,
                        ..Default::default()
                    }
                );
                work.plan_opens += observed.plan_opens;
                work.fingerprint_reads += observed.fingerprint_reads;
                work.receipt_scans += observed.receipt_scans;
                let persisted = std::time::Instant::now();
                save_approval(
                    CheckedRegistration {
                        registration: batch.first,
                        review: qualified,
                        existing_indices: None,
                    },
                    &mut jobs,
                    &config.1,
                    true,
                    &store,
                    &view,
                )
                .map_err(io::Error::other)?;
                persistence_time += persisted.elapsed();
            }
        }
        assert!(receive.is_empty());
    }
    drop(send);
    let execution_elapsed = elapsed.elapsed();
    assert_eq!(checked_batches, if coalesce { 21 } else { 1332 });
    assert_eq!(completed, (375..=1706).collect::<Vec<_>>());
    assert!(matches!(
        receive.try_recv(),
        Err(mpsc::error::TryRecvError::Disconnected)
    ));
    let reloaded = store.load(&approval.info_hash).map_err(io::Error::other)?;
    let restored = grouped_approvals(original_approval(&reloaded), &store)?;
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].rows, (1..=1706).collect::<Vec<_>>());
    assert_eq!(
        saved_member_indices(original_approval(&reloaded), &store)?.len(),
        1706
    );
    Ok(serde_json::json!({
        "mode": if coalesce { "batched" } else { "per_completion" },
        "completions": 1332,
        "approved_members": 1706,
        "validation_batches": checked_batches,
        "saved_plan_opens": work.plan_opens,
        "fingerprint_reads_including_bound_snapshot": work.fingerprint_reads,
        "receipt_scans": work.receipt_scans,
        "validation_seconds": validation_time.as_secs_f64(),
        "persistence_seconds": persistence_time.as_secs_f64(),
        "admission_seconds": admission_time.as_secs_f64(),
        "execution_seconds_including_fixture_receipt_updates": execution_elapsed.as_secs_f64(),
    }))
}

#[test]
#[ignore = "owned native measurement; run explicitly in an optimized profile"]
fn measure_owned_sharing_completion_wave() -> io::Result<()> {
    let mode = std::env::var("RF_SHARING_MEASUREMENT").unwrap_or_else(|_| "batched".into());
    let coalesce = match mode.as_str() {
        "batched" => true,
        "per_completion" => false,
        _ => {
            return Err(io::Error::other(
                "Choose batched or per_completion measurement",
            ));
        }
    };
    println!("{}", exercise_completion_wave(coalesce)?);
    Ok(())
}

#[test]
fn registration_batches_keep_distinct_approval_identities_separate() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let catalogs = batch_catalogs()?;
    let approval = saved_fixture(directory.path(), "batch", BorrowedPlan::Batch(&catalogs))?;
    let review = SavedRun::open_plan(&approval.plan_path)?.saved_seed_addition(&approval)?;
    let mut alternatives = Vec::new();
    let mut other = approval.clone();
    other.workspace = directory.path().join("another workspace");
    alternatives.push((
        "workspace",
        other,
        Bytes::from_static(b"owned fixture metadata"),
    ));
    let mut other = approval.clone();
    other.plan_path = directory.path().join("another plan");
    alternatives.push((
        "plan path",
        other,
        Bytes::from_static(b"owned fixture metadata"),
    ));
    let mut other = approval.clone();
    other.plan_fingerprint = "cd".repeat(32);
    alternatives.push((
        "plan fingerprint",
        other,
        Bytes::from_static(b"owned fixture metadata"),
    ));
    let mut other = approval.clone();
    other.info_hash = "cd".repeat(20);
    alternatives.push((
        "torrent",
        other,
        Bytes::from_static(b"owned fixture metadata"),
    ));
    let mut other = approval.clone();
    other.rows = vec![2];
    alternatives.push((
        "reviewed rows",
        other,
        Bytes::from_static(b"owned fixture metadata"),
    ));
    alternatives.push((
        "metainfo",
        approval.clone(),
        Bytes::from_static(b"different metadata"),
    ));
    for (name, other, metainfo) in alternatives {
        let (send, mut receive) = mpsc::channel(COMMAND_CAPACITY);
        let first = pending_completion(&approval, 1, review.members[0].origin);
        let mut different = pending_completion(&other, 2, review.members[1].origin);
        different.metainfo = metainfo;
        send.try_send(different).unwrap();
        send.try_send(pending_completion(&approval, 2, review.members[1].origin))
            .unwrap();
        let batches = take_registration_batches(first, &mut receive);
        assert_eq!(batches.len(), 2, "case: {name}");
        assert_eq!(batches[0].completions.len(), 2, "case: {name}");
        assert_eq!(batches[1].completions.len(), 1, "case: {name}");
    }
    Ok(())
}

#[test]
fn coalesced_registration_checks_every_catalog_origin() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let catalogs = batch_catalogs()?;
    let approval = saved_fixture(directory.path(), "batch", BorrowedPlan::Batch(&catalogs))?;
    let review = SavedRun::open_plan(&approval.plan_path)?.saved_seed_addition(&approval)?;
    let (send, mut receive) = mpsc::channel(COMMAND_CAPACITY);
    send.try_send(pending_completion(&approval, 2, review.members[0].origin))
        .unwrap();
    let batches = take_registration_batches(
        pending_completion(&approval, 1, review.members[0].origin),
        &mut receive,
    );
    assert_eq!(batches.len(), 1);
    assert!(verified_registration_batch(&batches[0]).is_err());
    Ok(())
}

#[test]
fn registration_drain_is_bounded_and_keeps_work_after_channel_close() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let plan = catalog("bounded", &[0])?;
    let approval = saved_fixture(directory.path(), "single", BorrowedPlan::Single(&plan))?;
    let (send, mut receive) = mpsc::channel(2 * COMMAND_CAPACITY);
    for _ in 0..2 * COMMAND_CAPACITY {
        send.try_send(pending_completion(&approval, 1, None))
            .unwrap();
    }
    drop(send);
    for remaining in [COMMAND_CAPACITY, 0] {
        let first = receive.try_recv().unwrap();
        let batches = take_registration_batches(first, &mut receive);
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].completions.len(), COMMAND_CAPACITY);
        assert_eq!(receive.len(), remaining);
    }
    assert!(matches!(
        receive.try_recv(),
        Err(mpsc::error::TryRecvError::Disconnected)
    ));
    Ok(())
}

#[test]
#[ignore = "owned native backpressure measurement; run explicitly in an optimized profile"]
fn measure_owned_sharing_registration_backpressure() -> io::Result<()> {
    let mode = std::env::var("RF_SHARING_MEASUREMENT").unwrap_or_else(|_| "batched".into());
    let coalesce = match mode.as_str() {
        "batched" => true,
        "per_completion" => false,
        _ => {
            return Err(io::Error::other(
                "Choose batched or per_completion measurement",
            ));
        }
    };
    let directory = tempfile::tempdir()?;
    let catalogs = vec![BatchPlan {
        plan: catalog("owned backpressure", &(0..1706).collect::<Vec<_>>())?,
        region: None,
    }];
    let approval = saved_fixture(directory.path(), "wave", BorrowedPlan::Batch(&catalogs))?;
    let review = SavedRun::open_plan(&approval.plan_path)?.saved_seed_addition(&approval)?;
    let mut records = read_records(&approval)?;
    for (index, record) in records.iter_mut().enumerate() {
        let offset = u64::try_from(index).unwrap() * 3;
        record["torrent_member"] = serde_json::to_value(TorrentMemberVerification::from_range(
            &(offset..offset + 3),
            3,
            5118,
        ))
        .map_err(io::Error::other)?;
    }
    write_records(&approval, &records)?;
    let store =
        Arc::new(SeedJobStore::open(&directory.path().join("sharing")).map_err(io::Error::other)?);
    let config = watch::channel(Configuration {
        settings: DesktopSharingSettings {
            enabled: true,
            bytes_per_second: None,
            ratio_limit: None,
        },
        pacing: None,
        bind: (Ipv4Addr::LOCALHOST, 0).into(),
        discover: false,
        generation: CancellationToken::new(),
    });
    let view = Arc::new(Mutex::new(DesktopSharingView::default()));
    let mut jobs = BTreeMap::new();
    let (registration, mut receive) = mpsc::channel(COMMAND_CAPACITY);
    let sharing = DesktopSharing {
        cache_readers: Default::default(),
        command: mpsc::channel(1).0,
        registration,
        configuration: config.0,
        events: view.clone(),
        closed: Arc::new(AtomicBool::new(false)),
    };
    let producer_approval = approval.clone();
    let elapsed = std::time::Instant::now();
    let producer = std::thread::spawn(move || -> io::Result<_> {
        crate::test_work::take();
        for member in &review.members[374..] {
            sharing.register_verified(
                &producer_approval.plan_path,
                &producer_approval.plan_fingerprint,
                &producer_approval.workspace,
                &review,
                CompletedTorrent {
                    row: member.row,
                    origin: member.origin,
                    info_hash: producer_approval.info_hash.clone(),
                    metainfo: Bytes::from_static(b"owned fixture metadata"),
                },
            )?;
        }
        Ok(crate::test_work::take())
    });
    let mut completed = Vec::new();
    let mut validations = 0;
    let mut work = crate::test_work::SharingWork::default();
    let mut validation_time = Duration::ZERO;
    let mut persistence_time = Duration::ZERO;
    let outcome = (|| -> io::Result<()> {
        while let Some(first) = receive.blocking_recv() {
            let batches = if coalesce {
                take_registration_batches(first, &mut receive)
            } else {
                vec![RegistrationBatch::new(first)]
            };
            for batch in batches {
                validations += 1;
                completed.extend(batch.completions.iter().map(|item| item.row));
                crate::test_work::take();
                let started = std::time::Instant::now();
                let review = verified_registration_batch(&batch)?.expect("fresh receipt view");
                validation_time += started.elapsed();
                let observed = crate::test_work::take();
                work.plan_opens += observed.plan_opens;
                work.fingerprint_reads += observed.fingerprint_reads;
                work.receipt_scans += observed.receipt_scans;
                let started = std::time::Instant::now();
                save_approval(
                    CheckedRegistration {
                        registration: batch.first,
                        review,
                        existing_indices: None,
                    },
                    &mut jobs,
                    &config.1,
                    true,
                    &store,
                    &view,
                )
                .map_err(io::Error::other)?;
                persistence_time += started.elapsed();
            }
        }
        Ok(())
    })();
    // Release a producer even if a fixture unexpectedly fails validation.
    drop(receive);
    let producer_work = producer
        .join()
        .map_err(|_| io::Error::other("Owned producer panicked"))??;
    outcome?;
    let seconds = elapsed.elapsed().as_secs_f64();
    assert_eq!(completed, (375..=1706).collect::<Vec<_>>());
    assert_eq!(work.plan_opens, validations);
    assert_eq!(work.fingerprint_reads, validations * 2);
    assert_eq!(work.receipt_scans, validations);
    let reloaded = store.load(&approval.info_hash).map_err(io::Error::other)?;
    assert_eq!(reloaded.rows, (1..=1706).collect::<Vec<_>>());
    println!(
        "{}",
        serde_json::json!({
            "fixture": "registration_backpressure",
            "mode": mode, "completions": 1332, "approved_members": 1706,
            "validation_batches": validations, "saved_plan_opens": work.plan_opens,
            "fingerprint_reads_including_bound_snapshot": work.fingerprint_reads,
            "receipt_scans": work.receipt_scans,
            "backpressured_registrations": producer_work.backpressured_registrations,
            "blocked_admission_seconds": producer_work.admission_wait.as_secs_f64(),
            "validation_seconds": validation_time.as_secs_f64(),
            "persistence_seconds": persistence_time.as_secs_f64(),
            "execution_seconds": seconds,
        })
    );
    Ok(())
}
