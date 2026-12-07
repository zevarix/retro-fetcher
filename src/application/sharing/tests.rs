use super::*;
use std::fs::{self, File};
use std::io::Write;

use crate::plan::Plan;
use crate::run_plan::BatchPlan;

struct Fixture {
    approval: SavedSeedApproval,
    records: Vec<serde_json::Value>,
}

impl Fixture {
    fn new(root: &Path, name: &str, definition: BorrowedPlan<'_>) -> io::Result<Self> {
        let workspace = root.join(name);
        let saved = download::approve_workspace_run(&workspace, definition, None)?
            .expect("owned workspace retains its definition");
        let view = RunView::new(saved.plan.as_borrowed())?;
        let mut records = Vec::new();
        for row in view.rows() {
            let Some(ProviderLocator::BitTorrent(source)) = &row.rom.source else {
                panic!("owned fixture selects torrent members");
            };
            let start = u64::try_from(source.index).unwrap() * 3;
            let mut record = serde_json::json!({
                "row_index": row.ordinal,
                "plan_sha256": saved.fingerprint,
                "set_index": row.global_set_index + 1,
                "rom": row.rom.name,
                "source": row.rom.source,
                "outcome": "verified",
                "bytes_downloaded": 3,
                "total_bytes": 3,
                "torrent_member": {
                    "member_offset": start,
                    "piece_length": 3,
                    "torrent_size": 9,
                    "first_complete_piece": source.index,
                    "complete_piece_count": 1,
                },
            });
            if view.is_batch() {
                record["origin"] = serde_json::to_value(row.origin).map_err(io::Error::other)?;
            }
            records.push(record);
        }
        let fixture = Self {
            approval: SavedSeedApproval {
                info_hash: "ab".repeat(20),
                plan_path: saved.path,
                plan_fingerprint: saved.fingerprint,
                workspace,
                rows: view.rows().map(|row| row.ordinal).collect(),
            },
            records,
        };
        fs::write(
            fixture.approval.workspace.join("reviewed-plan.sha256"),
            &fixture.approval.plan_fingerprint,
        )?;
        fixture.write_records(1, &fixture.records)?;
        Ok(fixture)
    }

    fn write_records(&self, attempt: usize, records: &[serde_json::Value]) -> io::Result<()> {
        let path = self
            .approval
            .workspace
            .join(format!("results-{attempt:020}-sharing.jsonl"));
        let mut file = File::create(path)?;
        for record in records {
            serde_json::to_writer(&mut file, record).map_err(io::Error::other)?;
            writeln!(file)?;
        }
        Ok(())
    }

    fn completion(&self, row: usize) -> SharingCompletion {
        SharingCompletion {
            row,
            origin: self.records[row - 1]
                .get("origin")
                .map(|origin| serde_json::from_value(origin.clone()).unwrap()),
        }
    }
}

fn catalog(version: &str, indices: &[usize]) -> io::Result<Plan> {
    let roms = indices
        .iter()
        .map(|index| {
            format!(
                "<rom name=\"file-{index}.bin\" size=\"3\" md5=\"900150983cd24fb0d6963f7d28e17f72\"/>"
            )
        })
        .collect::<String>();
    let xml = format!(
        "<datafile><header><name>Owned sharing</name><version>{version}</version></header><game name=\"Owned\">{roms}</game></datafile>"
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

fn batch() -> io::Result<Vec<BatchPlan>> {
    Ok(vec![
        BatchPlan {
            plan: catalog("one", &[0, 1])?,
            region: None,
        },
        BatchPlan {
            plan: catalog("two", &[2])?,
            region: None,
        },
    ])
}

#[test]
fn completion_batches_keep_current_receipt_union_and_validate_every_claim() -> io::Result<()> {
    let owned = tempfile::tempdir()?;
    let plans = batch()?;
    let fixture = Fixture::new(owned.path(), "batch", BorrowedPlan::Batch(&plans))?;
    let saved = SavedRun::open_plan(&fixture.approval.plan_path)?;
    let mut newest = fixture.records.clone();
    newest[0]["outcome"] = "already_verified".into();
    newest[0].as_object_mut().unwrap().remove("torrent_member");
    newest[2]["outcome"] = "failed".into();
    newest[2].as_object_mut().unwrap().remove("torrent_member");
    fixture.write_records(2, &newest)?;
    let [older, fresh, failed] = [
        fixture.completion(1),
        fixture.completion(2),
        fixture.completion(3),
    ];

    let cases = [
        ("mixed receipts", vec![older, fresh], Some(vec![1, 2])),
        ("duplicate event", vec![fresh, fresh], Some(vec![1, 2])),
        ("fresh and failed", vec![fresh, failed], Some(vec![1, 2])),
        ("older receipt alone", vec![older], None),
        ("failed receipt alone", vec![failed], None),
        ("empty group", vec![], None),
    ];
    for (name, completions, expected) in cases {
        let actual = saved
            .verified_sharing_completions(&fixture.approval, &completions)?
            .map(|review| {
                review
                    .members
                    .into_iter()
                    .map(|member| member.row)
                    .collect::<Vec<_>>()
            });
        assert_eq!(actual, expected, "case: {name}");
    }

    let cases = [
        (
            "fresh wrong origin",
            SharingCompletion {
                origin: failed.origin,
                ..fresh
            },
        ),
        (
            "older wrong origin",
            SharingCompletion {
                origin: failed.origin,
                ..older
            },
        ),
        (
            "failed wrong origin",
            SharingCompletion {
                origin: older.origin,
                ..failed
            },
        ),
        (
            "missing batch origin",
            SharingCompletion {
                origin: None,
                ..fresh
            },
        ),
        ("invalid ordinal", SharingCompletion { row: 0, ..fresh }),
    ];
    for (name, invalid) in cases {
        assert!(
            saved
                .verified_sharing_completions(&fixture.approval, &[fresh, invalid])
                .is_err(),
            "case: {name}"
        );
    }
    let mut narrower = fixture.approval.clone();
    narrower.rows = vec![1, 2];
    assert!(
        saved
            .verified_sharing_completions(&narrower, &[failed])
            .is_err()
    );
    Ok(())
}

#[test]
fn completion_batches_recheck_binding_and_changed_receipts() -> io::Result<()> {
    let owned = tempfile::tempdir()?;
    let plans = batch()?;
    let fixture = Fixture::new(owned.path(), "batch", BorrowedPlan::Batch(&plans))?;
    let saved = SavedRun::open_plan(&fixture.approval.plan_path)?;
    let completion = [fixture.completion(2)];
    let qualify = || saved.verified_sharing_completions(&fixture.approval, &completion);
    assert!(qualify()?.is_some());

    let marker = fixture.approval.workspace.join("reviewed-plan.sha256");
    fs::write(&marker, "00".repeat(32))?;
    assert!(qualify().is_err(), "changed workspace binding");
    fs::write(&marker, &fixture.approval.plan_fingerprint)?;

    let original_plan = fs::read(&fixture.approval.plan_path)?;
    fs::remove_file(&fixture.approval.plan_path)?;
    assert!(qualify().is_err(), "missing current batch snapshot");
    let foreign = vec![BatchPlan {
        plan: catalog("foreign", &[0, 1, 2])?,
        region: None,
    }];
    BorrowedPlan::Batch(&foreign).write_json(File::create(&fixture.approval.plan_path)?)?;
    assert!(qualify().is_err(), "changed current batch snapshot");
    fs::write(&fixture.approval.plan_path, original_plan)?;

    let mut cases = Vec::new();
    let mut changed = fixture.records.clone();
    changed[1]["origin"] = changed[2]["origin"].clone();
    cases.push(("receipt origin", changed));
    let mut changed = fixture.records.clone();
    changed[1]["source"] = changed[0]["source"].clone();
    cases.push(("receipt source", changed));
    let mut changed = fixture.records.clone();
    changed[1]["plan_sha256"] = "00".repeat(32).into();
    cases.push(("receipt fingerprint", changed));
    for (name, records) in cases {
        fixture.write_records(1, &records)?;
        assert!(qualify().is_err(), "case: {name}");
    }
    let mut missing = fixture.records.clone();
    missing[1].as_object_mut().unwrap().remove("torrent_member");
    fixture.write_records(1, &missing)?;
    assert!(
        qualify()?.is_none(),
        "a completion event is not receipt proof"
    );
    fixture.write_records(1, &fixture.records)?;
    assert!(
        qualify()?.is_some(),
        "restored owned metadata remains valid"
    );

    let mut changed = fixture.approval.clone();
    changed.plan_fingerprint = "00".repeat(32);
    assert!(
        saved
            .verified_sharing_completions(&changed, &completion)
            .is_err()
    );
    changed = fixture.approval.clone();
    changed.info_hash = "cd".repeat(20);
    assert!(
        saved
            .verified_sharing_completions(&changed, &completion)
            .is_err()
    );
    changed = fixture.approval.clone();
    changed.rows = vec![2, 2];
    assert!(
        saved
            .verified_sharing_completions(&changed, &completion)
            .is_err()
    );
    Ok(())
}

#[test]
fn same_plan_and_torrent_in_another_workspace_use_that_workspaces_receipts() -> io::Result<()> {
    let owned = tempfile::tempdir()?;
    let plans = batch()?;
    let first = Fixture::new(owned.path(), "first", BorrowedPlan::Batch(&plans))?;
    let second = Fixture::new(owned.path(), "second", BorrowedPlan::Batch(&plans))?;
    assert_eq!(
        first.approval.plan_fingerprint,
        second.approval.plan_fingerprint
    );
    assert_ne!(first.approval.workspace, second.approval.workspace);
    first.write_records(1, &first.records[..1])?;
    second.write_records(1, &second.records[1..2])?;
    let saved = SavedRun::open_plan(&first.approval.plan_path)?;
    let review = saved
        .verified_sharing_completions(&first.approval, &[first.completion(1)])?
        .expect("first workspace proves its first row");
    assert_eq!(
        review
            .members
            .iter()
            .map(|member| member.row)
            .collect::<Vec<_>>(),
        [1]
    );
    assert!(
        saved
            .verified_sharing_completions(&second.approval, &[second.completion(1)])?
            .is_none()
    );
    let review = saved
        .verified_sharing_completions(&second.approval, &[second.completion(2)])?
        .expect("second workspace proves only its own second row");
    assert_eq!(
        review
            .members
            .iter()
            .map(|member| member.row)
            .collect::<Vec<_>>(),
        [2]
    );
    Ok(())
}

#[test]
fn legacy_completion_batches_require_legacy_origins_and_current_receipts() -> io::Result<()> {
    let owned = tempfile::tempdir()?;
    let plan = catalog("legacy", &[0, 1, 2])?;
    let fixture = Fixture::new(owned.path(), "legacy", BorrowedPlan::Single(&plan))?;
    let saved = SavedRun::open_plan(&fixture.approval.plan_path)?;
    let completion = fixture.completion(2);
    assert_eq!(completion.origin, None);
    let review = saved
        .verified_sharing_completions(&fixture.approval, &[completion])?
        .expect("legacy receipt remains supported");
    assert_eq!(review.members.len(), 3);
    assert!(review.members.iter().all(|member| member.origin.is_none()));
    let invalid = SharingCompletion {
        origin: Some(BatchRowId {
            catalog: plan.catalog().sha256.parse()?,
            row: 1,
        }),
        ..completion
    };
    assert!(
        saved
            .verified_sharing_completions(&fixture.approval, &[invalid])
            .is_err()
    );
    Ok(())
}
