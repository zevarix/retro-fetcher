//! Synthetic batch acceptance: original origins, shared transport, and recovery.

use super::*;
use crate::github_releases::GithubReleaseAsset;
use crate::run_plan::{BatchPlan, ReviewedPlan};
use sha2::{Digest, Sha256};

fn catalog(
    folder: &Path,
    index: usize,
    name: &str,
    expected: &[u8],
    source: ProviderLocator,
) -> io::Result<BatchPlan> {
    let path = folder.join(format!("catalog-{index}.dat"));
    let digest = hex::encode(Sha256::digest(expected));
    fs::write(
        &path,
        format!(
            "<datafile><header><name>Catalog {index}</name></header><game name='Repeated'><rom name='{name}' size='{}' sha256='{digest}'/></game></datafile>",
            expected.len(),
        ),
    )?;
    let mut plan = Plan::open_dat(&path)?;
    plan.sets_mut()[0].roms[0].source = Some(source);
    plan.upgrade();
    Ok(BatchPlan { plan, region: None })
}

fn source(index: u64) -> io::Result<ProviderLocator> {
    Ok(ProviderLocator::GithubRelease(GithubReleaseAsset {
        scope: GithubReleaseScope::parse("example/repository@v1")?,
        release_id: 1,
        asset_id: index,
        name: format!("source-{index}.bin"),
        size: 3,
        sha256: None,
    }))
}

#[test]
fn selected_run_cleanup_leaves_neighboring_locked_run_and_all_outputs_intact() -> io::Result<()> {
    shared_cleanup_preserves_sibling(FirstWorkspace::Named)
}

#[test]
fn selected_legacy_storage_keeps_its_binding_with_a_named_sibling() -> io::Result<()> {
    for layout in [FirstWorkspace::DesktopLegacy, FirstWorkspace::DirectLegacy] {
        shared_cleanup_preserves_sibling(layout)?;
    }
    Ok(())
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum FirstWorkspace {
    Named,
    DesktopLegacy,
    DirectLegacy,
}

fn fixture_file_bytes(folder: &Path) -> io::Result<Vec<(PathBuf, Vec<u8>)>> {
    let mut files = Vec::new();
    let mut pending = vec![folder.to_owned()];
    while let Some(path) = pending.pop() {
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                pending.push(entry.path());
            } else {
                files.push((entry.path(), fs::read(entry.path())?));
            }
        }
    }
    files.sort();
    Ok(files)
}

fn shared_cleanup_preserves_sibling(first_layout: FirstWorkspace) -> io::Result<()> {
    let temporary = tempfile::tempdir()?;
    let output = temporary.path().join("shared existing collection");
    fs::create_dir(&output)?;
    let mut runs = Vec::new();
    for (index, name) in ["first.bin", "second.bin"].into_iter().enumerate() {
        let source = ProviderLocator::InternetArchive {
            item_id: "owned-shared-fixture".into(),
            file_path: name.into(),
            file_size: Some(3),
            file_md5: Some("900150983cd24fb0d6963f7d28e17f72".into()),
        };
        let plans = [catalog(
            temporary.path(),
            index,
            name,
            b"abc",
            source.clone(),
        )?];
        let run = RunView::new(BorrowedPlan::Batch(&plans))?;
        let layout = match (index, first_layout) {
            (0, FirstWorkspace::DesktopLegacy) => DesktopDestination {
                workspace: output.join(".retro-fetcher"),
                output: Some(output.clone()),
                approved_fingerprint: None,
            },
            (0, FirstWorkspace::DirectLegacy) => DesktopDestination {
                workspace: output.clone(),
                output: None,
                approved_fingerprint: None,
            },
            _ => DesktopDestination::prepare_for_plan(&output, BorrowedPlan::Batch(&plans), None)?,
        };
        let saved =
            approve_workspace_run(&layout.workspace, BorrowedPlan::Batch(&plans), None)?.unwrap();
        let workspace = Workspace::open(&layout.workspace, &saved.fingerprint)?;
        transfer::cache_fixture(&source, &workspace.cache, b"abc")?;
        drop(workspace);
        run_selection_view_at(
            &run,
            &saved.fingerprint,
            DownloadPaths {
                workspace: &layout.workspace,
                output: layout.output.as_deref(),
            },
            RunSelection::All,
            &[],
            &AtomicBool::new(false),
            DownloadReporter {
                storage_readers: None,
                output: &mut io::sink(),
                on_progress: None,
                on_torrent_completed: None,
            },
        )?;
        assert_eq!(
            verified_batch_handoff(&run, &saved.fingerprint, &layout.workspace, |_| Ok(()))?
                .verified_rows,
            1
        );
        // Retain a redundant transport cache for an explicit cleanup review.
        transfer::cache_fixture(
            &source,
            &DirectoryAnchor::open(&layout.workspace.join("downloads"))?,
            b"abc",
        )?;
        runs.push((layout.workspace, saved, source));
    }
    fs::write(output.join("unrelated.control"), b"preserve user content")?;
    let (first, _, first_source) = &runs[0];
    let (second, second_saved, second_source) = &runs[1];
    let before = fixture_file_bytes(second)?;
    let held = Workspace::open(second, &second_saved.fingerprint)?;
    let selected = list_download_runs(&output)?
        .into_iter()
        .find(|run| run.workspace == *first)
        .unwrap();
    if first_layout != FirstWorkspace::Named {
        assert!(inspect_workspace_storage(first, None, &AtomicBool::new(false), |_| {}).is_err());
    }
    let inspection =
        inspect_download_run_storage(&output, &selected, None, &AtomicBool::new(false), |_| {})?;
    assert_eq!(inspection.folder, output);
    assert_eq!(inspection.workspace, *first);
    assert!(!inspection.active);
    assert_eq!(
        inspection
            .usage
            .iter()
            .find(|usage| usage.category == StorageCategory::FinalOutput)
            .map_or(0, |usage| usage.files),
        usize::from(first_layout != FirstWorkspace::DirectLegacy),
    );
    assert_eq!(
        inspection
            .usage
            .iter()
            .find(|usage| usage.category == StorageCategory::CompletedTransfers)
            .unwrap()
            .files,
        1
    );
    let review = review_download_run_cache_cleanup_with_readers(
        &output,
        &selected,
        None,
        None,
        false,
        &AtomicBool::new(false),
        |_| {},
    )?;
    assert_eq!(review.entries().len(), 1);
    assert_eq!(review.folder(), output.as_path());
    assert!(
        output
            .join(&review.entries()[0].relative_path)
            .starts_with(first.join("downloads"))
    );
    apply_workspace_cache_cleanup(review, &AtomicBool::new(false), |_| {})?;
    assert!(transfer::owned_cache_entries(first_source, &first.join("downloads"))?.is_empty());
    assert_eq!(
        transfer::owned_cache_entries(second_source, &second.join("downloads"))?.len(),
        1
    );
    if first_layout != FirstWorkspace::DirectLegacy {
        assert_eq!(fs::read(output.join("first.bin"))?, b"abc");
    } else {
        assert!(!output.join("first.bin").exists());
    }
    assert_eq!(fs::read(output.join("second.bin"))?, b"abc");
    assert_eq!(
        fs::read(output.join("unrelated.control"))?,
        b"preserve user content"
    );
    let lock_probe = OpenOptions::new()
        .read(true)
        .write(true)
        .open(second.join("run.lock"))?;
    assert!(matches!(
        lock_probe.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    drop(lock_probe);
    // Windows byte-range locks also prevent an independent reader from
    // reading run.lock. Keep the sibling locked through the entire operation,
    // then release our test lease before comparing every retained file.
    drop(held);
    assert_eq!(fixture_file_bytes(second)?, before);
    Ok(())
}

#[test]
fn storage_selection_rejects_changed_snapshot_bytes_at_the_same_named_run() -> io::Result<()> {
    let temporary = tempfile::tempdir()?;
    let output = temporary.path().join("shared output");
    let plans = [catalog(
        temporary.path(),
        0,
        "sample.bin",
        b"abc",
        source(1)?,
    )?];
    let layout = DesktopDestination::prepare_for_plan(&output, BorrowedPlan::Batch(&plans), None)?;
    let saved =
        approve_workspace_run(&layout.workspace, BorrowedPlan::Batch(&plans), None)?.unwrap();
    let selected = list_download_runs(&output)?.pop().unwrap();
    let compact = serde_json::to_vec(&serde_json::from_slice::<serde_json::Value>(&fs::read(
        &saved.path,
    )?)?)?;
    let changed_hash = hex::encode(Sha256::digest(&compact));
    assert_ne!(changed_hash, selected.plan_sha256);
    fs::write(&saved.path, &compact)?;
    let current = list_download_runs(&output)?.pop().unwrap();
    assert_eq!(current.run_id, selected.run_id);
    assert_eq!(current.plan_sha256, changed_hash);
    assert!(
        inspect_download_run_storage(&output, &selected, None, &AtomicBool::new(false), |_| {})
            .is_err()
    );
    assert!(
        review_download_run_cache_cleanup_with_readers(
            &output,
            &selected,
            None,
            None,
            false,
            &AtomicBool::new(false),
            |_| {}
        )
        .is_err()
    );
    let mut forged_paths = current.clone();
    forged_paths.workspace = temporary.path().join("unrelated path");
    forged_paths.plan_path = forged_paths.workspace.join("unrelated.json");
    assert_eq!(
        inspect_download_run_storage(
            &output,
            &forged_paths,
            None,
            &AtomicBool::new(false),
            |_| {}
        )?
        .workspace,
        layout.workspace,
    );
    assert_eq!(fs::read(&saved.path)?, compact);
    assert!(!layout.workspace.join("run.lock").exists());
    Ok(())
}

#[test]
fn a_completed_http_cache_is_retired_after_output_and_handoff_verification() -> io::Result<()> {
    let temporary = tempfile::tempdir()?;
    let source = ProviderLocator::InternetArchive {
        item_id: "synthetic-owned".into(),
        file_path: "owned.bin".into(),
        file_size: Some(3),
        file_md5: Some("900150983cd24fb0d6963f7d28e17f72".into()),
    };
    let plans = [catalog(
        temporary.path(),
        1,
        "owned.bin",
        b"abc",
        source.clone(),
    )?];
    let run = RunView::new(BorrowedPlan::Batch(&plans))?;
    let output = temporary.path().join("output");
    let layout = DesktopDestination::prepare_for_plan(&output, BorrowedPlan::Batch(&plans), None)?;
    let approved =
        approve_workspace_run(&layout.workspace, BorrowedPlan::Batch(&plans), None)?.unwrap();
    let workspace = Workspace::open(&layout.workspace, &approved.fingerprint)?;
    transfer::cache_fixture(&source, &workspace.cache, b"abc")?;
    let unrelated = workspace.cache.path().join("unrelated.bin");
    fs::write(&unrelated, b"preserve")?;
    drop(workspace);
    run_selection_view_at(
        &run,
        &approved.fingerprint,
        DownloadPaths {
            workspace: &layout.workspace,
            output: Some(&output),
        },
        RunSelection::All,
        &[],
        &AtomicBool::new(false),
        DownloadReporter {
            storage_readers: None,
            output: &mut io::sink(),
            on_progress: None,
            on_torrent_completed: None,
        },
    )?;
    assert_eq!(fs::read(output.join("owned.bin"))?, b"abc");
    assert_eq!(fs::read(&unrelated)?, b"preserve");
    assert!(
        transfer::owned_cache_entries(&source, &layout.workspace.join("downloads"))?.is_empty()
    );
    let handoff =
        verified_batch_handoff(&run, &approved.fingerprint, &layout.workspace, |_| Ok(()))?;
    assert_eq!(handoff.verified_rows, 1);
    Ok(())
}

#[test]
fn http_retirement_retains_cache_if_its_verified_handoff_changes_during_cleanup() -> io::Result<()>
{
    let temporary = tempfile::tempdir()?;
    let source = ProviderLocator::InternetArchive {
        item_id: "synthetic-owned".into(),
        file_path: "owned.bin".into(),
        file_size: Some(3),
        file_md5: Some("900150983cd24fb0d6963f7d28e17f72".into()),
    };
    let plans = [catalog(
        temporary.path(),
        1,
        "owned.bin",
        b"abc",
        source.clone(),
    )?];
    let run = RunView::new(BorrowedPlan::Batch(&plans))?;
    let output = temporary.path().join("output");
    let layout = DesktopDestination::prepare_for_plan(&output, BorrowedPlan::Batch(&plans), None)?;
    let approved =
        approve_workspace_run(&layout.workspace, BorrowedPlan::Batch(&plans), None)?.unwrap();
    let workspace = Workspace::open(&layout.workspace, &approved.fingerprint)?;
    transfer::cache_fixture(&source, &workspace.cache, b"abc")?;
    let retained = workspace
        .verified
        .path()
        .join(run_relative(&run.row(1).unwrap()).unwrap());
    drop(workspace);
    let mut attempted = false;
    let mut changed = false;
    run_selection_view_at(
        &run,
        &approved.fingerprint,
        DownloadPaths {
            workspace: &layout.workspace,
            output: Some(&output),
        },
        RunSelection::All,
        &[],
        &AtomicBool::new(false),
        DownloadReporter {
            storage_readers: None,
            output: &mut io::sink(),
            on_torrent_completed: None,
            on_progress: Some(&mut |event| {
                if let DownloadProgress::Storage(value) = event
                    && !attempted
                    && value.phase == StoragePhase::Removing
                    && value.bytes_read == 6
                {
                    attempted = true;
                    changed = fs::write(&retained, b"xyz").is_ok();
                }
            }),
        },
    )?;
    assert!(attempted);
    let remaining = transfer::owned_cache_entries(&source, &layout.workspace.join("downloads"))?;
    if changed {
        assert_eq!(remaining.len(), 1);
        assert_eq!(fs::read(&remaining[0].0)?, b"abc");
    } else {
        assert!(remaining.is_empty());
    }
    assert_eq!(fs::read(output.join("owned.bin"))?, b"abc");
    Ok(())
}

#[test]
fn many_outputs_bound_cleanup_handles_without_failing_a_verified_download() -> io::Result<()> {
    for count in [64, 65] {
        let temporary = tempfile::tempdir()?;
        let source = ProviderLocator::InternetArchive {
            item_id: "synthetic-owned".into(),
            file_path: "owned.bin".into(),
            file_size: Some(3),
            file_md5: Some("900150983cd24fb0d6963f7d28e17f72".into()),
        };
        let mut plans = [catalog(
            temporary.path(),
            1,
            "part-0.bin",
            b"abc",
            source.clone(),
        )?];
        let template = plans[0].plan.sets()[0].roms[0].clone();
        for index in 1..count {
            let mut rom = template.clone();
            rom.name = format!("part-{index}.bin");
            plans[0].plan.sets_mut()[0].roms.push(rom);
        }
        plans[0].plan.upgrade();
        let run = RunView::new(BorrowedPlan::Batch(&plans))?;
        let output = temporary.path().join("output");
        let layout =
            DesktopDestination::prepare_for_plan(&output, BorrowedPlan::Batch(&plans), None)?;
        let approved =
            approve_workspace_run(&layout.workspace, BorrowedPlan::Batch(&plans), None)?.unwrap();
        let workspace = Workspace::open(&layout.workspace, &approved.fingerprint)?;
        transfer::cache_fixture(&source, &workspace.cache, b"abc")?;
        drop(workspace);
        let mut cleanup_bytes = 0;
        run_selection_view_at(
            &run,
            &approved.fingerprint,
            DownloadPaths {
                workspace: &layout.workspace,
                output: Some(&output),
            },
            RunSelection::All,
            &[],
            &AtomicBool::new(false),
            DownloadReporter {
                storage_readers: None,
                output: &mut io::sink(),
                on_torrent_completed: None,
                on_progress: Some(&mut |event| {
                    if let DownloadProgress::Storage(value) = event {
                        cleanup_bytes = value.bytes_read;
                    }
                }),
            },
        )?;
        let remaining =
            transfer::owned_cache_entries(&source, &layout.workspace.join("downloads"))?;
        if count == 64 {
            assert!(remaining.is_empty());
            assert!(cleanup_bytes > 0);
        } else {
            assert_eq!(remaining.len(), 1);
            assert_eq!(
                cleanup_bytes, 0,
                "The cleanup limit must be checked before reading any payload"
            );
        }
        for index in 0..count {
            assert_eq!(fs::read(output.join(format!("part-{index}.bin")))?, b"abc");
        }
        assert_eq!(
            verified_batch_handoff(&run, &approved.fingerprint, &layout.workspace, |_| Ok(()))?
                .verified_rows,
            count
        );
    }
    Ok(())
}

#[test]
fn mixed_download_failure_retains_only_the_successful_strict_handoff_snapshot() -> io::Result<()> {
    let temporary = tempfile::tempdir()?;
    let plans = [
        catalog(temporary.path(), 1, "good.bin", b"abc", source(1)?)?,
        catalog(temporary.path(), 2, "bad.bin", b"xyz", source(1)?)?,
    ];
    let run = RunView::new(BorrowedPlan::Batch(&plans))?;
    let folder = temporary.path().join("workspace");
    let saved = approve_workspace_run(&folder, BorrowedPlan::Batch(&plans), None)?.unwrap();
    let workspace = Workspace::open(&folder, &saved.fingerprint)?;
    transfer::checkpoint_fixture(&source(1)?, &workspace.cache, b"abc")?;
    drop(workspace);
    let stopped = AtomicBool::new(false);
    let mut snapshots = Vec::new();
    let mut progress = Vec::new();
    let mut visited = Vec::new();
    let error = run_selection_view_at(
        &run,
        &saved.fingerprint,
        DownloadPaths {
            workspace: &folder,
            output: None,
        },
        RunSelection::All,
        &[],
        &stopped,
        DownloadReporter {
            storage_readers: None,
            output: &mut io::sink(),
            on_torrent_completed: None,
            on_progress: Some(&mut |event| match event {
                DownloadProgress::RowStarted { row, .. } => {
                    assert_eq!(row, visited.len() + 1);
                    visited.push(row);
                }
                DownloadProgress::Handoff(value) => progress.push(value.clone()),
                DownloadProgress::HandoffQualified(value) => snapshots.push(value.clone()),
                _ => {}
            }),
        },
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Some files could not be verified")
    );
    assert_eq!(visited, [1, 2]);
    assert_eq!(snapshots.len(), 1);
    let snapshot = &snapshots[0];
    assert_eq!(snapshot.plan_sha256, saved.fingerprint);
    assert_eq!((snapshot.verified_rows, snapshot.remaining_rows), (1, 1));
    assert_eq!(snapshot.verified_origins, [run.row(1).unwrap().origin]);
    assert_eq!(snapshot.catalogs[0].verified_row_indices, [1]);
    assert!(snapshot.catalogs[1].verified_row_indices.is_empty());
    let finalizing = progress.last().unwrap();
    assert_eq!(finalizing.phase, HandoffPhase::Finalizing);
    assert_eq!(
        (finalizing.completed_files, finalizing.total_files),
        (1, Some(1))
    );
    assert_eq!(
        (finalizing.bytes_read, finalizing.total_bytes),
        (3, Some(3))
    );
    assert_eq!(
        *snapshot,
        verified_batch_handoff(&run, &saved.fingerprint, &folder, |_| Ok(()))?
    );
    let status = workspace_status_view(&run, &saved.fingerprint, &folder)?;
    assert_eq!(status.rows[0].outcome, RowOutcome::Verified);
    assert_eq!(status.rows[1].outcome, RowOutcome::Failed);
    Ok(())
}

#[test]
fn final_handoff_rejects_changed_approval_missing_and_replaced_outputs() -> io::Result<()> {
    #[derive(Clone, Copy, Debug)]
    enum Change {
        MissingFile,
        ReplacedFile,
        PlanBefore,
        PlanAfter,
        MarkerBefore,
        MarkerAfter,
    }
    for change in [
        Change::MissingFile,
        Change::ReplacedFile,
        Change::PlanBefore,
        Change::PlanAfter,
        Change::MarkerBefore,
        Change::MarkerAfter,
    ] {
        let temporary = tempfile::tempdir()?;
        let plans = [catalog(
            temporary.path(),
            1,
            "good.bin",
            b"abc",
            source(1)?,
        )?];
        let run = RunView::new(BorrowedPlan::Batch(&plans))?;
        let folder = temporary.path().join("workspace");
        let saved = approve_workspace_run(&folder, BorrowedPlan::Batch(&plans), None)?.unwrap();
        let workspace = Workspace::open(&folder, &saved.fingerprint)?;
        let output = workspace
            .verified
            .path()
            .join(run_relative(&run.row(1).unwrap()).unwrap());
        fs::create_dir_all(output.parent().unwrap())?;
        fs::write(&output, b"abc")?;
        drop(workspace);
        let stopped = AtomicBool::new(false);
        let mut changed = false;
        let mut qualified = false;
        let error = run_selection_view_at(
            &run,
            &saved.fingerprint,
            DownloadPaths { workspace: &folder, output: None },
            RunSelection::All,
            &[],
            &stopped,
            DownloadReporter { storage_readers: None,
                output: &mut io::sink(),
                on_torrent_completed: None,
                on_progress: Some(&mut |event| {
                    let before = matches!(event, DownloadProgress::Finalizing);
                    let after = matches!(event, DownloadProgress::Handoff(value) if value.phase == HandoffPhase::Finalizing);
                    let change_now = match change {
                        Change::PlanAfter | Change::MarkerAfter => after,
                        _ => before,
                    };
                    if change_now && !changed {
                        match change {
                            Change::MissingFile => fs::remove_file(&output).unwrap(),
                            Change::ReplacedFile => {
                                fs::remove_file(&output).unwrap();
                                fs::write(&output, b"bad").unwrap();
                            }
                            Change::PlanBefore | Change::PlanAfter => fs::write(&saved.path, b"{}").unwrap(),
                            Change::MarkerBefore | Change::MarkerAfter => fs::write(folder.join("reviewed-plan.sha256"), "0".repeat(64)).unwrap(),
                        }
                        changed = true;
                    }
                    qualified |= matches!(event, DownloadProgress::HandoffQualified(_));
                }),
            },
        ).unwrap_err();
        assert!(changed, "case {change:?}: mutation boundary was reached");
        assert!(!qualified, "case {change:?}: {error}");
        match change {
            Change::MissingFile => {
                assert!(
                    error.to_string().contains("verified file is missing"),
                    "{error}"
                );
                assert!(!output.exists());
            }
            Change::ReplacedFile => {
                assert!(
                    error.to_string().contains("failed import qualification"),
                    "{error}"
                );
                assert_eq!(fs::read(&output)?, b"bad");
            }
            _ => assert_eq!(fs::read(&output)?, b"abc"),
        }
    }
    Ok(())
}

#[test]
fn one_batch_reuses_transport_but_checks_every_component_and_reopens_partial_results()
-> io::Result<()> {
    let temporary = tempfile::tempdir()?;
    let plans = [
        catalog(temporary.path(), 1, "first.bin", b"abc", source(1)?)?,
        catalog(temporary.path(), 2, "second.bin", b"xyz", source(2)?)?,
        // Same complete raw locator as row 1; this catalog expects other bytes.
        catalog(temporary.path(), 3, "third.bin", b"xyz", source(1)?)?,
    ];
    let run = RunView::new(BorrowedPlan::Batch(&plans))?;
    let estimate = batch::estimate_run(&run);
    assert_eq!((estimate.selected, estimate.transfer_files), (3, 2));
    assert_eq!((estimate.transfer_bytes, estimate.output_bytes), (6, 9));
    assert_eq!(
        (estimate.unknown_transfers, estimate.unknown_outputs),
        (0, 0)
    );

    let folder = temporary.path().join("workspace");
    let saved = approve_workspace_run(&folder, BorrowedPlan::Batch(&plans), None)?
        .expect("A new batch has a durable definition");
    let definition = fs::read(&saved.path)?;
    let fingerprint = &saved.fingerprint;
    let workspace = Workspace::open(&folder, fingerprint)?;
    transfer::checkpoint_fixture(&source(1)?, &workspace.cache, b"abc")?;
    transfer::checkpoint_fixture(&source(2)?, &workspace.cache, b"xyz")?;
    drop(workspace);

    let stopped = AtomicBool::new(false);
    let mut visited = Vec::new();
    let mut transferring = HashSet::new();
    let mut current = 0;
    let mut final_handoffs = Vec::new();
    let error = run_selection_view_at(
        &run,
        fingerprint,
        DownloadPaths {
            workspace: &folder,
            output: None,
        },
        RunSelection::All,
        &[],
        &stopped,
        DownloadReporter {
            storage_readers: None,
            output: &mut io::sink(),
            on_torrent_completed: None,
            on_progress: Some(&mut |event| match event {
                DownloadProgress::RowStarted { row, origin, .. } => {
                    // Check grouping before a regression could request an already
                    // consumed disposable fixture from an external provider.
                    assert_eq!(row, [1, 3][visited.len()]);
                    assert_eq!(origin, Some(run.row(row).unwrap().origin));
                    visited.push(row);
                    current = row;
                }
                DownloadProgress::Transferring { .. } => {
                    transferring.insert(current);
                }
                DownloadProgress::RowFinished {
                    outcome: RowOutcome::Failed,
                    detail,
                } => {
                    assert_eq!(current, 3);
                    assert!(detail.unwrap().contains("SHA-256 mismatch"));
                    stopped.store(true, Ordering::Relaxed);
                }
                DownloadProgress::HandoffQualified(handoff) => final_handoffs.push(handoff.clone()),
                _ => {}
            }),
        },
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    assert_eq!(visited, [1, 3]);
    assert_eq!(transferring, HashSet::from([1]));
    assert!(
        final_handoffs.is_empty(),
        "A stopped final scan cannot qualify a snapshot"
    );

    let reopened = open_workspace_run(&folder)?;
    assert_eq!(reopened.fingerprint, *fingerprint);
    assert!(matches!(&reopened.plan, ReviewedPlan::Batch(entries) if entries.len() == 3));
    let reopened_run = RunView::new(reopened.plan.as_borrowed())?;
    let status = workspace_status_view(&reopened_run, fingerprint, &folder)?;
    assert_eq!(
        status
            .rows
            .iter()
            .map(|row| row.outcome)
            .collect::<Vec<_>>(),
        [
            RowOutcome::Verified,
            RowOutcome::Pending,
            RowOutcome::Failed
        ]
    );
    for (status, row) in status.rows.iter().zip(reopened_run.rows()) {
        assert_eq!((status.row, status.origin), (row.ordinal, Some(row.origin)));
    }
    let handoff = verified_batch_handoff(&reopened_run, fingerprint, &folder, |_| Ok(()))?;
    assert_eq!((handoff.verified_rows, handoff.remaining_rows), (1, 2));
    assert_eq!(handoff.plan_sha256, *fingerprint);
    assert_eq!(handoff.catalogs.len(), 3);
    assert_eq!(handoff.catalogs[0].verified_row_indices, [1]);
    assert!(handoff.catalogs[1].verified_row_indices.is_empty());
    assert_eq!(handoff.verified_origins, [run.row(1).unwrap().origin]);

    stopped.store(false, Ordering::Relaxed);
    // The owned provider fixture can now satisfy the previously failed catalog.
    // Already verified rows must keep their earlier bytes and receipts.
    let workspace = Workspace::open(&folder, fingerprint)?;
    transfer::checkpoint_fixture(&source(1)?, &workspace.cache, b"xyz")?;
    drop(workspace);
    let first_before = status.rows[0].clone();
    let mut retried = Vec::new();
    let mut starts = Vec::new();
    run_selection_view_at(
        &reopened_run,
        fingerprint,
        DownloadPaths {
            workspace: &folder,
            output: None,
        },
        RunSelection::Rows(vec![3, 2, 1, 3]),
        &[],
        &stopped,
        DownloadReporter {
            storage_readers: None,
            output: &mut io::sink(),
            on_torrent_completed: None,
            on_progress: Some(&mut |event| match event {
                DownloadProgress::Started { rows } => starts.push(rows),
                DownloadProgress::RowStarted { row, origin, .. } => {
                    assert_eq!(origin, Some(run.row(row).unwrap().origin));
                    retried.push(row);
                }
                DownloadProgress::HandoffQualified(handoff) => final_handoffs.push(handoff.clone()),
                _ => {}
            }),
        },
    )?;
    assert_eq!(
        starts,
        [2],
        "One attempt reports only unfinished selected rows"
    );
    assert_eq!(
        retried,
        [3, 2],
        "Original ordinals survive physical grouping"
    );
    let status = workspace_status_view(&reopened_run, fingerprint, &folder)?;
    assert_eq!(
        status.rows[0], first_before,
        "Verified receipts are preserved"
    );
    assert_eq!(
        status
            .rows
            .iter()
            .map(|row| row.outcome)
            .collect::<Vec<_>>(),
        [
            RowOutcome::Verified,
            RowOutcome::Verified,
            RowOutcome::Verified
        ]
    );
    let handoff = verified_batch_handoff(&reopened_run, fingerprint, &folder, |_| Ok(()))?;
    assert_eq!((handoff.verified_rows, handoff.remaining_rows), (3, 0));
    assert_eq!(
        final_handoffs.as_slice(),
        std::slice::from_ref(&handoff),
        "Selective recovery carries a whole-batch final snapshot"
    );
    assert_eq!(handoff.catalogs[1].verified_row_indices, [2]);
    assert_eq!(
        handoff.verified_origins,
        [
            run.row(1).unwrap().origin,
            run.row(2).unwrap().origin,
            run.row(3).unwrap().origin
        ]
    );
    assert_eq!(
        fs::read_dir(folder.join("downloads"))?.count(),
        0,
        "Digestless transports are shared in memory, not silently made trusted cache entries"
    );
    assert_eq!(fs::read(&saved.path)?, definition);

    let export = temporary.path().join("batch.csv");
    batch::export_run_workspace_csv(&reopened_run, status.clone(), &export)?;
    let csv = fs::read_to_string(&export)?;
    assert!(csv.starts_with("\"run_row\",\"catalog_row\",\"catalog_sha256\""));
    for row in reopened_run.rows() {
        assert!(csv.contains(&format!(
            "\"{}\",\"0\",\"{}\"",
            row.ordinal, row.origin.catalog
        )));
    }
    let mut wrong = status;
    wrong.rows[1].origin = wrong.rows[0].origin;
    let rejected = temporary.path().join("wrong.csv");
    assert!(batch::export_run_workspace_csv(&reopened_run, wrong, &rejected).is_err());
    assert!(!rejected.exists());

    let first = folder
        .join("verified")
        .join(run_relative(&run.row(1).unwrap()).unwrap());
    fs::write(&first, b"bad")?;
    assert!(verified_batch_handoff(&reopened_run, fingerprint, &folder, |_| Ok(())).is_err());
    assert_eq!(
        fs::read(&first)?,
        b"bad",
        "Handoff never repairs source bytes"
    );
    Ok(())
}

#[test]
fn batch_execution_requires_the_exact_persisted_definition_before_effects() -> io::Result<()> {
    let temporary = tempfile::tempdir()?;
    let mut plans = [
        catalog(temporary.path(), 1, "first.bin", b"abc", source(1)?)?,
        catalog(temporary.path(), 2, "second.bin", b"abc", source(1)?)?,
    ];
    let folder = temporary.path().join("unapproved");
    let attempt = |plans: &[BatchPlan], fingerprint: &str, folder: &Path| {
        run_selection_view_at(
            &RunView::new(BorrowedPlan::Batch(plans))?,
            fingerprint,
            DownloadPaths {
                workspace: folder,
                output: None,
            },
            RunSelection::All,
            &[],
            &AtomicBool::new(true),
            DownloadReporter {
                storage_readers: None,
                output: &mut io::sink(),
                on_progress: None,
                on_torrent_completed: None,
            },
        )
    };
    let wrong_fingerprint = "a".repeat(64);
    assert!(attempt(&plans, &wrong_fingerprint, &folder).is_err());
    assert!(!folder.exists());
    fs::create_dir(&folder)?;
    fs::write(folder.join("reviewed-plan.sha256"), &wrong_fingerprint)?;
    assert!(attempt(&plans, &wrong_fingerprint, &folder).is_err());
    assert_eq!(fs::read_dir(&folder)?.count(), 1);

    let approved = temporary.path().join("approved");
    let saved = approve_workspace_run(&approved, BorrowedPlan::Batch(&plans), None)?.unwrap();
    let original = fs::read(&saved.path)?;
    assert!(attempt(&plans, &wrong_fingerprint, &approved).is_err());
    plans[0].region = Some("USA".into());
    assert!(attempt(&plans, &saved.fingerprint, &approved).is_err());
    plans[0].region = None;
    plans.swap(0, 1);
    assert!(attempt(&plans, &saved.fingerprint, &approved).is_err());
    assert_eq!(fs::read(&saved.path)?, original);
    assert_eq!(fs::read_dir(&approved)?.count(), 1);
    assert!(!approved.join("downloads").exists());
    assert!(!approved.join("verified").exists());
    Ok(())
}

#[test]
fn publication_conflicts_fail_before_workspace_creation() -> io::Result<()> {
    let temporary = tempfile::tempdir()?;
    for names in [
        ["same.bin", "same.bin", "unrelated.bin"],
        ["a", "a/b", "a-b"],
    ] {
        let plans = [
            catalog(temporary.path(), 1, names[0], b"abc", source(1)?)?,
            catalog(temporary.path(), 2, names[1], b"xyz", source(2)?)?,
            catalog(temporary.path(), 3, names[2], b"abc", source(1)?)?,
        ];
        let run = RunView::new(BorrowedPlan::Batch(&plans))?;
        let folder = temporary.path().join("must-not-exist");
        let result = run_selection_view_at(
            &run,
            &"a".repeat(64),
            DownloadPaths {
                workspace: &folder,
                output: None,
            },
            RunSelection::All,
            &[],
            &AtomicBool::new(true),
            DownloadReporter {
                storage_readers: None,
                output: &mut io::sink(),
                on_progress: None,
                on_torrent_completed: None,
            },
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert!(!folder.exists());
    }
    let plans = [
        catalog(temporary.path(), 1, "same.bin", b"abc", source(1)?)?,
        catalog(temporary.path(), 2, "same.bin", b"abc", source(1)?)?,
    ];
    validate_publication(&RunView::new(BorrowedPlan::Batch(&plans))?)?;
    Ok(())
}

#[test]
fn shared_output_accumulates_digest_constraints_before_any_effects() -> io::Result<()> {
    let temporary = tempfile::tempdir()?;
    let mut plans = [
        catalog(temporary.path(), 1, "same.bin", b"abc", source(1)?)?,
        catalog(temporary.path(), 2, "same.bin", b"abc", source(1)?)?,
        catalog(temporary.path(), 3, "same.bin", b"xyz", source(1)?)?,
    ];
    for entry in &mut plans {
        entry.plan.sets_mut()[0].roms[0].hashes.sha1 =
            Some("a9993e364706816aba3e25717850c26c9cd0d89d".into());
    }
    plans[0].plan.sets_mut()[0].roms[0].hashes.sha256 = None;
    let run = RunView::new(BorrowedPlan::Batch(&plans))?;
    let folder = temporary.path().join("conflicting-digests");
    let error = run_selection_view_at(
        &run,
        &"a".repeat(64),
        DownloadPaths {
            workspace: &folder,
            output: None,
        },
        RunSelection::All,
        &[],
        &AtomicBool::new(true),
        DownloadReporter {
            storage_readers: None,
            output: &mut io::sink(),
            on_progress: None,
            on_torrent_completed: None,
        },
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    assert!(!folder.exists());
    plans[2].plan.sets_mut()[0].roms[0].hashes.sha256 =
        plans[1].plan.sets()[0].roms[0].hashes.sha256.clone();
    validate_publication(&RunView::new(BorrowedPlan::Batch(&plans))?)?;
    Ok(())
}

#[test]
fn torrent_publication_uses_the_raw_member_path() -> io::Result<()> {
    let temporary = tempfile::tempdir()?;
    let torrent = ProviderLocator::BitTorrent(TorrentFile {
        info_hash: "a".repeat(40),
        index: 0,
        path: "same.zip".into(),
        size: 3,
    });
    let plans = [
        catalog(
            temporary.path(),
            1,
            "different-component.bin",
            b"abc",
            torrent.clone(),
        )?,
        catalog(temporary.path(), 2, "same.zip", b"abc", source(1)?)?,
    ];
    assert!(validate_publication(&RunView::new(BorrowedPlan::Batch(&plans))?).is_err());
    let plans = [
        catalog(
            temporary.path(),
            3,
            "component-a.bin",
            b"abc",
            torrent.clone(),
        )?,
        catalog(temporary.path(), 4, "component-b.bin", b"xyz", torrent)?,
    ];
    // Distinct DAT members can come from the exact same raw torrent archive.
    validate_publication(&RunView::new(BorrowedPlan::Batch(&plans))?)?;
    let mut plans = plans;
    let Some(ProviderLocator::BitTorrent(file)) = &mut plans[1].plan.sets_mut()[0].roms[0].source
    else {
        unreachable!("Synthetic torrent source");
    };
    file.path = "conflicting.zip".into();
    let run = RunView::new(BorrowedPlan::Batch(&plans))?;
    assert!(validate_publication(&run).is_err());
    let folder = temporary.path().join("conflicting-parent");
    let error = run_selection_view_at(
        &run,
        &"a".repeat(64),
        DownloadPaths {
            workspace: &folder,
            output: None,
        },
        RunSelection::All,
        &[],
        &AtomicBool::new(true),
        DownloadReporter {
            storage_readers: None,
            output: &mut io::sink(),
            on_progress: None,
            on_torrent_completed: None,
        },
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(
        error
            .to_string()
            .contains("conflicting reviewed torrent member identities")
    );
    assert!(!folder.exists());
    Ok(())
}

#[test]
fn restarting_one_shared_component_allows_ordinary_retry_of_its_peer() -> io::Result<()> {
    let temporary = tempfile::tempdir()?;
    let source = ProviderLocator::InternetArchive {
        item_id: "owned-shared-fixture".into(),
        file_path: "shared.bin".into(),
        file_size: Some(3),
        file_md5: Some("900150983cd24fb0d6963f7d28e17f72".into()),
    };
    let plans = [
        catalog(temporary.path(), 1, "first.bin", b"abc", source.clone())?,
        catalog(temporary.path(), 2, "second.bin", b"abc", source.clone())?,
    ];
    let run = RunView::new(BorrowedPlan::Batch(&plans))?;
    let folder = temporary.path().join("workspace");
    let saved = approve_workspace_run(&folder, BorrowedPlan::Batch(&plans), None)?.unwrap();
    let fingerprint = &saved.fingerprint;
    let paths = DownloadPaths {
        workspace: &folder,
        output: None,
    };
    let attempt = |run: &RunView<'_>, selection| {
        run_selection_view_at(
            run,
            fingerprint,
            paths,
            selection,
            &[],
            &AtomicBool::new(false),
            DownloadReporter {
                storage_readers: None,
                output: &mut io::sink(),
                on_torrent_completed: None,
                on_progress: None,
            },
        )
    };

    // Oversized partial fails every alias before any network request.
    let workspace = Workspace::open(&folder, fingerprint)?;
    transfer::checkpoint_fixture(&source, &workspace.cache, b"abcd")?;
    drop(workspace);
    assert!(attempt(&run, RunSelection::All).is_err());
    let status = workspace_status_view_at(&run, fingerprint, paths)?;
    assert!(
        status
            .rows
            .iter()
            .all(|row| row.failure_kind == Some(RecoveryFailure::RestartPartial))
    );
    let review = review_partial_restart(&folder, fingerprint, 1, &source)?;
    // Supply the valid transfer offline without changing the reviewed partial.
    let workspace = Workspace::open(&folder, fingerprint)?;
    transfer::cache_fixture(&source, &workspace.cache, b"abc")?;
    drop(workspace);
    attempt(
        &run,
        RunSelection::Row {
            number: 1,
            restart: Some(Box::new(review)),
        },
    )?;

    let reopened = open_workspace_run(&folder)?;
    let run = RunView::new(reopened.plan.as_borrowed())?;
    let status = workspace_status_view_at(&run, fingerprint, paths)?;
    assert_eq!(status.rows[0].outcome, RowOutcome::Verified);
    assert_eq!(status.rows[1].outcome, RowOutcome::Failed);
    assert_eq!(
        status.rows[1].failure_kind,
        Some(RecoveryFailure::Retryable)
    );
    // Row 1 is outside the retry selection but its receipt resolves row 2's
    // shared restart. The review must still inspect both catalog histories.
    let preferences = crate::sources::SourcePreferences::with_enabled_sources(&[]);
    let retry = review_batch_retry(&run, fingerprint, paths, vec![2], &preferences)?;
    assert_eq!(retry.rows(), [2]);
    assert_eq!(retry.choice(), BatchSharingChoice::DownloadOnly);

    // A new checkpoint between review and apply must still block bulk retry.
    let workspace = Workspace::open(&folder, fingerprint)?;
    transfer::checkpoint_fixture(&source, &workspace.cache, b"a")?;
    let changed = review_partial_restart(&folder, fingerprint, 2, &source)?;
    let error =
        sharing_choice::admit_retry(&workspace, &run, fingerprint, None, &retry).unwrap_err();
    assert!(error.to_string().contains("explicit partial restart"));
    assert!(read_batch_sharing_choice(&folder, fingerprint)?.is_none());
    drop(workspace);
    assert!(review_batch_retry(&run, fingerprint, paths, vec![2], &preferences).is_err());
    let error = attempt(&run, RunSelection::Rows(vec![2])).unwrap_err();
    assert!(error.to_string().contains("explicit partial restart"));
    let workspace = Workspace::open(&folder, fingerprint)?;
    transfer::restart_partial(&source, &workspace.cache, changed.checkpoint)?;
    drop(workspace);
    attempt(&run, RunSelection::Rows(vec![2]))?;
    let after = workspace_status_view_at(&run, fingerprint, paths)?;
    assert_eq!(after.rows[0], status.rows[0]);
    assert_eq!(after.rows[1].outcome, RowOutcome::Verified);
    Ok(())
}

#[test]
fn bulk_retry_rejects_unrunnable_and_restart_only_rows_before_writing() -> io::Result<()> {
    let temporary = tempfile::tempdir()?;
    let mut plans = [
        catalog(temporary.path(), 1, "first.bin", b"abc", source(1)?)?,
        catalog(temporary.path(), 2, "unresolved.bin", b"abc", source(2)?)?,
    ];
    plans[1].plan.sets_mut()[0].roms[0].source = None;
    let run = RunView::new(BorrowedPlan::Batch(&plans))?;
    let folder = temporary.path().join("workspace");
    let saved = approve_workspace_run(&folder, BorrowedPlan::Batch(&plans), None)?
        .expect("The fixture has a saved batch");
    let before = fs::read_dir(&folder)?.count();
    let attempt = |rows| {
        run_selection_view_at(
            &run,
            &saved.fingerprint,
            DownloadPaths {
                workspace: &folder,
                output: None,
            },
            RunSelection::Rows(rows),
            &[],
            &AtomicBool::new(false),
            DownloadReporter {
                storage_readers: None,
                output: &mut io::sink(),
                on_torrent_completed: None,
                on_progress: Some(&mut |_| panic!("Rejected recovery must not start")),
            },
        )
    };
    for rows in [vec![], vec![0], vec![3], vec![1, 2]] {
        assert!(attempt(rows).is_err());
        assert_eq!(fs::read_dir(&folder)?.count(), before);
    }

    let workspace = Workspace::open(&folder, &saved.fingerprint)?;
    let row = run.row(1).unwrap();
    let record = RowResult {
        plan_sha256: &saved.fingerprint,
        origin: Some(row.origin),
        row_index: 1,
        set_index: row.global_set_index + 1,
        rom: &row.rom.name,
        source: row.rom.source.as_ref(),
        verification: None,
        outcome: &RowOutcome::Failed,
        detail: Some("Owned incomplete transfer requires explicit restart"),
        bytes_downloaded: Some(1),
        total_bytes: Some(3),
        torrent_member: None,
        failure_kind: Some(RecoveryFailure::RestartPartial),
        torrent_diagnostics: None,
    };
    fs::write(
        workspace
            .filesystem_root
            .join("results-000001-fixture.jsonl"),
        format!("{}\n", serde_json::to_string(&record)?),
    )?;
    drop(workspace);
    let before = fs::read_dir(&folder)?.count();
    let error = attempt(vec![1]).unwrap_err();
    assert!(error.to_string().contains("explicit partial restart"));
    assert_eq!(fs::read_dir(&folder)?.count(), before);
    Ok(())
}

#[test]
fn torrent_queue_identifies_every_requested_component_alias() -> io::Result<()> {
    let temporary = tempfile::tempdir()?;
    let source = |index| {
        ProviderLocator::BitTorrent(TorrentFile {
            info_hash: "a".repeat(40),
            index,
            path: format!("member-{index}.bin"),
            size: 3,
        })
    };
    let plans = [
        catalog(temporary.path(), 1, "member-0.bin", b"abc", source(0))?,
        catalog(temporary.path(), 2, "member-0.bin", b"abc", source(0))?,
        catalog(temporary.path(), 3, "member-1.bin", b"xyz", source(1))?,
    ];
    let run = RunView::new(BorrowedPlan::Batch(&plans))?;
    let mut queued = QueuedTorrents::default();
    for row in planned_rows(&run) {
        let Some(ProviderLocator::BitTorrent(file)) = &row.row.rom.source else {
            unreachable!("Owned torrent locator");
        };
        queued.add(row, file, None);
    }
    let mut aliases = Vec::new();
    let mut physical = Vec::new();
    queued.report_waiting(
        &mut DownloadReporter {
            storage_readers: None,
            output: &mut io::sink(),
            on_torrent_completed: None,
            on_progress: Some(&mut |event| match event {
                DownloadProgress::TorrentRowQueued {
                    row,
                    origin,
                    group,
                    index,
                } => {
                    aliases.push((row, origin, group, index));
                }
                DownloadProgress::TorrentBatch(TorrentBatchProgress::Queued {
                    group,
                    index,
                    ..
                }) => {
                    physical.push((group, index));
                }
                _ => {}
            }),
        },
        true,
    );
    assert_eq!(physical, [(0, 0), (0, 1)]);
    assert_eq!(
        aliases,
        [
            (1, Some(run.row(1).unwrap().origin), 0, 0),
            (2, Some(run.row(2).unwrap().origin), 0, 0),
            (3, Some(run.row(3).unwrap().origin), 0, 1),
        ]
    );
    Ok(())
}
