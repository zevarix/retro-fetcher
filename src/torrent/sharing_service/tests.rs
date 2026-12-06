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
