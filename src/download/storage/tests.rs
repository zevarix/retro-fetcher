use super::*;
use crate::download::{
    self, DownloadPaths, DownloadProgress, DownloadReporter, RunSelection, Workspace,
};
use crate::plan::Plan;
use crate::run_plan::BorrowedPlan;
use crate::torrent::batch_download::TorrentBatchProgress;
use crate::torrent::seed_jobs::{SavedSeedJob, SeedJobStore};
use crate::torrent::{TorrentFile, TorrentMemberVerification};

struct Fixture {
    _temporary: tempfile::TempDir,
    folder: PathBuf,
    workspace: PathBuf,
    sharing: PathBuf,
    plan: Plan,
    fingerprint: String,
    raw: Vec<PathBuf>,
    originals: Vec<PathBuf>,
    verified: Vec<PathBuf>,
}

fn fixture(count: usize, complete: bool) -> io::Result<Fixture> {
    let temporary = tempfile::tempdir()?;
    let dat = temporary.path().join("owned.dat");
    let hash = hex::encode(Sha256::digest(b"abc"));
    let roms: String = (0..count)
        .map(|index| format!("<rom name='member-{index}.bin' size='3' sha256='{hash}'/>"))
        .collect();
    fs::write(
        &dat,
        format!("<datafile><game name='Owned'>{roms}</game></datafile>"),
    )?;
    let mut plan = Plan::open_dat(&dat)?;
    for (index, rom) in plan.sets_mut()[0].roms.iter_mut().enumerate() {
        rom.source = Some(ProviderLocator::BitTorrent(TorrentFile {
            info_hash: "a".repeat(40),
            index,
            path: format!("Original/member-{index}.bin"),
            size: 3,
        }));
    }
    plan.upgrade();
    let folder = temporary.path().join("output");
    fs::create_dir(&folder)?;
    let workspace = folder.join(".retro-fetcher");
    let approved = download::approve_workspace_plan(&workspace, &plan, None)?.unwrap();
    let opened = Workspace::open(&workspace, &approved.fingerprint)?;
    let publication =
        super::super::publication::Publication::open(&folder, &opened.filesystem_root)?;
    let view = RunView::new(BorrowedPlan::Single(&plan))?;
    let mut raw = Vec::new();
    let mut originals = Vec::new();
    let mut verified = Vec::new();
    let mut reports = String::new();
    for row in view.rows() {
        let Some(ProviderLocator::BitTorrent(source)) = &row.rom.source else {
            unreachable!()
        };
        let key = format!("torrent-{}-{}", source.info_hash, source.index);
        fs::write(
            opened.cache.path().join(format!("{key}.json")),
            serde_json::to_vec(source)?,
        )?;
        let cache = opened.cache.path().join(&key);
        fs::create_dir(&cache)?;
        fs::write(
            cache.join("member.partial"),
            if complete { b"abc".as_slice() } else { b"a" },
        )?;
        fs::write(cache.join("boundary.partial"), b"boundary")?;
        raw.push(workspace.join("downloads").join(key).join("member.partial"));
        originals.push(folder.join(&source.path));
        let relative = download::run_relative(&row).unwrap();
        opened.prepare_parent(&relative)?;
        verified.push(workspace.join("verified").join(&relative));
        if complete {
            fs::write(opened.verified.path().join(relative), b"abc")?;
            publication.publish_torrent(
                source,
                &mut File::open(cache.join("member.partial"))?,
                &AtomicBool::new(false),
            )?;
            let receipt: TorrentMemberVerification = serde_json::from_value(
                serde_json::json!({ "member_offset": 0, "piece_length": 16384, "torrent_size": 3, "first_complete_piece": 0, "complete_piece_count": 1 }),
            )?;
            let record = download::RowResult {
                plan_sha256: &approved.fingerprint,
                origin: None,
                row_index: row.ordinal,
                set_index: row.global_set_index + 1,
                rom: &row.rom.name,
                source: row.rom.source.as_ref(),
                verification: None,
                outcome: &Outcome::Verified,
                detail: None,
                bytes_downloaded: Some(3),
                total_bytes: Some(3),
                torrent_member: Some(receipt),
                failure_kind: None,
                torrent_diagnostics: None,
            };
            reports.push_str(&serde_json::to_string(&record)?);
            reports.push('\n');
        }
    }
    if complete {
        fs::write(
            opened.filesystem_root.join("results-000001-owned.jsonl"),
            reports,
        )?;
    }
    drop(publication);
    drop(opened);
    let sharing = temporary.path().join("sharing");
    Ok(Fixture {
        _temporary: temporary,
        folder,
        workspace,
        sharing,
        plan,
        fingerprint: approved.fingerprint,
        raw,
        originals,
        verified,
    })
}

fn review(fixture: &Fixture, discard: bool) -> io::Result<CacheCleanupReview> {
    review_workspace_cache_cleanup(
        &fixture.folder,
        Some(&fixture.sharing),
        discard,
        &AtomicBool::new(false),
        |_| {},
    )
}

fn silent_progress(stopped: &AtomicBool) -> Progress<'_, impl FnMut(StorageProgress)> {
    Progress {
        stopped,
        observe: |_| {},
        value: StorageProgress {
            phase: StoragePhase::Removing,
            completed_files: 0,
            total_files: Some(1),
            bytes_read: 0,
            total_bytes: None,
        },
    }
}

#[test]
fn reviewed_cleanup_removes_only_exact_redundant_cache() -> io::Result<()> {
    let fixture = fixture(1, true)?;
    let unrelated = fixture.folder.join("personal-notes.txt");
    fs::write(&unrelated, b"preserve")?;
    let approval = fs::read(fixture.workspace.join("reviewed-plan.json"))?;
    let mut progress = Vec::new();
    let inspection = inspect_workspace_storage(
        &fixture.folder,
        Some(&fixture.sharing),
        &AtomicBool::new(false),
        |event| progress.push(event),
    )?;
    assert!(!inspection.active);
    assert_eq!(
        inspection
            .usage
            .iter()
            .find(|row| row.category == StorageCategory::FinalOutput)
            .unwrap()
            .bytes,
        3
    );
    assert!(
        inspection
            .usage
            .iter()
            .any(|row| row.category == StorageCategory::Other && row.bytes >= 8)
    );
    let reviewed = review_workspace_cache_cleanup(
        &fixture.folder,
        Some(&fixture.sharing),
        false,
        &AtomicBool::new(false),
        |event| progress.push(event),
    )?;
    assert_eq!(reviewed.entries().len(), 1);
    assert_eq!(reviewed.bytes(), 3);
    assert!(
        progress
            .iter()
            .any(|event| event.phase == StoragePhase::Inspecting)
    );
    assert!(
        progress
            .iter()
            .any(|event| event.phase == StoragePhase::Reviewing && event.bytes_read >= 6)
    );
    let result = apply_workspace_cache_cleanup(reviewed, &AtomicBool::new(false), |_| {})?;
    assert_eq!(
        result.items[0].disposition,
        CacheCleanupDisposition::Removed
    );
    assert!(!fixture.raw[0].exists());
    assert_eq!(fs::read(&fixture.originals[0])?, b"abc");
    assert_eq!(fs::read(&fixture.verified[0])?, b"abc");
    assert_eq!(fs::read(&unrelated)?, b"preserve");
    assert_eq!(
        fs::read(fixture.workspace.join("reviewed-plan.json"))?,
        approval
    );
    assert!(fixture.raw[0].with_file_name("boundary.partial").exists());
    assert!(review(&fixture, false)?.entries().is_empty());
    assert!(fixture.sharing.join("sharing.lock").exists());
    Ok(())
}

#[test]
fn stale_bytes_or_identity_reject_the_whole_review_before_removal() -> io::Result<()> {
    for replace in [false, true] {
        let fixture = fixture(2, true)?;
        let reviewed = review(&fixture, false)?;
        if replace {
            fs::remove_file(&fixture.raw[1])?;
            fs::write(&fixture.raw[1], b"abc")?;
        } else {
            fs::write(&fixture.raw[1], b"xyz")?;
        }
        assert!(apply_workspace_cache_cleanup(reviewed, &AtomicBool::new(false), |_| {}).is_err());
        assert!(fixture.raw.iter().all(|path| path.exists()));
    }
    Ok(())
}

#[test]
fn a_same_inode_write_at_the_last_progress_boundary_is_not_erased() -> io::Result<()> {
    let fixture = fixture(1, true)?;
    let reviewed = review(&fixture, false)?;
    let mut attempted = false;
    let mut changed = false;
    let result = apply_workspace_cache_cleanup(reviewed, &AtomicBool::new(false), |event| {
        if !attempted
            && event.phase == StoragePhase::Removing
            && event.bytes_read == 6
            && event.completed_files == 0
        {
            attempted = true;
            changed = fs::write(&fixture.raw[0], b"xyz").is_ok();
        }
    })?;
    assert!(attempted);
    if changed {
        assert_eq!(
            fs::read(&fixture.raw[0])?,
            b"xyz",
            "An unexpected write must survive cleanup"
        );
    } else {
        assert!(
            !fixture.raw[0].exists(),
            "The protected original cache may be removed"
        );
    }
    assert_eq!(result.items.len(), 1);
    assert_eq!(fs::read(&fixture.originals[0])?, b"abc");
    assert_eq!(fs::read(&fixture.verified[0])?, b"abc");
    Ok(())
}

#[test]
fn a_changed_retained_original_cannot_authorize_cache_removal() -> io::Result<()> {
    for boundary in [3, 6] {
        let fixture = fixture(1, true)?;
        let reviewed = review(&fixture, false)?;
        let mut attempted = false;
        let mut changed = false;
        let result = apply_workspace_cache_cleanup(reviewed, &AtomicBool::new(false), |event| {
            if !attempted
                && event.phase == StoragePhase::Removing
                && event.bytes_read == boundary
                && event.completed_files == 0
            {
                attempted = true;
                changed = fs::write(&fixture.originals[0], b"xyz").is_ok();
            }
        })?;
        assert!(attempted);
        if changed {
            assert_eq!(
                fs::read(&fixture.raw[0])?,
                b"abc",
                "The only remaining verified original must survive cleanup"
            );
            assert_eq!(fs::read(&fixture.originals[0])?, b"xyz");
            assert_ne!(
                result.items[0].disposition,
                CacheCleanupDisposition::Removed
            );
        } else {
            assert_eq!(fs::read(&fixture.originals[0])?, b"abc");
        }
    }
    Ok(())
}

#[test]
fn collection_review_reads_each_payload_once_per_freshness_boundary() -> io::Result<()> {
    let fixture = fixture(128, true)?;
    let mut reviewed_bytes = 0;
    let reviewed = review_workspace_cache_cleanup(
        &fixture.folder,
        Some(&fixture.sharing),
        false,
        &AtomicBool::new(false),
        |event| {
            if event.phase == StoragePhase::Reviewing {
                reviewed_bytes = event.bytes_read;
            }
        },
    )?;
    assert_eq!(reviewed.entries().len(), 128);
    assert_eq!(
        reviewed_bytes,
        128 * 2 * 3,
        "One original and one raw-cache read per candidate"
    );
    let mut revalidated_bytes = 0;
    let mut removing_bytes = 0;
    let result = apply_workspace_cache_cleanup(reviewed, &AtomicBool::new(false), |event| {
        match event.phase {
            StoragePhase::Revalidating => revalidated_bytes = event.bytes_read,
            StoragePhase::Removing => removing_bytes = event.bytes_read,
            _ => {}
        }
    })?;
    assert_eq!(revalidated_bytes, 128 * 2 * 3);
    assert_eq!(removing_bytes, 128 * 2 * 3);
    assert_eq!(
        result
            .items
            .iter()
            .filter(|item| item.disposition == CacheCleanupDisposition::Removed)
            .count(),
        128
    );
    Ok(())
}

#[test]
fn stop_during_original_recheck_is_not_retried() -> io::Result<()> {
    for phase in [StoragePhase::Reviewing, StoragePhase::Revalidating] {
        let fixture = fixture(2, true)?;
        let approval = fs::read(fixture.workspace.join("reviewed-plan.json"))?;
        let stopped = AtomicBool::new(false);
        let mut observed = 0;
        let mut progress = |event: StorageProgress| {
            if event.phase == phase {
                observed = event.bytes_read;
                // Bound this regression even if a writer retries Interrupted.
                assert!(observed <= 3, "A canceled read notification was retried");
                if observed > 0 {
                    stopped.store(true, Ordering::Relaxed);
                }
            }
        };
        let result = if phase == StoragePhase::Reviewing {
            review_workspace_cache_cleanup(
                &fixture.folder,
                Some(&fixture.sharing),
                false,
                &stopped,
                &mut progress,
            )
            .map(|_| ())
        } else {
            apply_workspace_cache_cleanup(review(&fixture, false)?, &stopped, &mut progress)
                .map(|_| ())
        };
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(observed, 3);
        for path in fixture
            .raw
            .iter()
            .chain(&fixture.originals)
            .chain(&fixture.verified)
        {
            assert_eq!(fs::read(path)?, b"abc");
        }
        assert_eq!(
            fs::read(fixture.workspace.join("reviewed-plan.json"))?,
            approval
        );
    }
    Ok(())
}

#[test]
fn stop_during_retained_file_recheck_is_not_retried() -> io::Result<()> {
    let fixture = fixture(1, true)?;
    let stopped = AtomicBool::new(false);
    let mut progress = Progress {
        stopped: &stopped,
        observe: |event: StorageProgress| {
            // HTTP cleanup verifies retained Handoff bytes through this sink.
            assert_eq!(
                event.bytes_read, 3,
                "A canceled read notification was retried"
            );
            stopped.store(true, Ordering::Relaxed);
        },
        value: StorageProgress {
            phase: StoragePhase::Revalidating,
            completed_files: 0,
            total_files: Some(1),
            bytes_read: 0,
            total_bytes: None,
        },
    };
    let error = progress
        .verify_file(&fixture.verified[0], &fixture.plan.sets()[0].roms[0])
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    assert_eq!(progress.value.bytes_read, 3);
    assert_eq!(fs::read(&fixture.verified[0])?, b"abc");
    assert_eq!(fs::read(&fixture.raw[0])?, b"abc");
    Ok(())
}

#[test]
fn original_recheck_preserves_the_observer_error() -> io::Result<()> {
    let fixture = fixture(1, true)?;
    let Some(ProviderLocator::BitTorrent(source)) = &fixture.plan.sets()[0].roms[0].source else {
        unreachable!()
    };
    let mut observed = 0;
    let error = super::super::publication::open_published_torrent_observed(
        &fixture.workspace,
        source,
        true,
        &AtomicBool::new(false),
        |count| {
            observed += count;
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "The fixture observer rejected this read",
            ))
        },
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(error.to_string(), "The fixture observer rejected this read");
    assert_eq!(observed, 3);
    assert_eq!(fs::read(&fixture.originals[0])?, b"abc");
    assert_eq!(fs::read(&fixture.raw[0])?, b"abc");
    Ok(())
}

#[test]
fn stop_during_recheck_after_one_removal_keeps_an_accurate_partial_result() -> io::Result<()> {
    let fixture = fixture(2, true)?;
    let reviewed = review(&fixture, false)?;
    assert_eq!(reviewed.entries().len(), 2);
    let removed_path = reviewed.entries()[0].relative_path.clone();
    let retained_path = reviewed.entries()[1].relative_path.clone();
    let stopped = AtomicBool::new(false);
    let mut observed = 0;
    let result = apply_workspace_cache_cleanup(reviewed, &stopped, |event| {
        if event.phase == StoragePhase::Removing {
            observed = event.bytes_read;
            assert!(observed <= 9, "A canceled read notification was retried");
            if observed == 9 && !stopped.load(Ordering::Relaxed) {
                assert_eq!(event.completed_files, 1);
                stopped.store(true, Ordering::Relaxed);
            }
        }
    })?;
    assert!(result.stopped);
    assert_eq!(observed, 9);
    assert_eq!(result.items.len(), 2);
    assert_eq!(
        result.items[0].disposition,
        CacheCleanupDisposition::Removed
    );
    assert_eq!(
        result.items[1].disposition,
        CacheCleanupDisposition::Retained
    );
    assert_eq!(result.items[0].relative_path, removed_path);
    assert_eq!(result.items[1].relative_path, retained_path);
    assert!(!fixture.folder.join(&removed_path).exists());
    assert_eq!(fs::read(fixture.folder.join(&retained_path))?, b"abc");
    assert_eq!(fixture.raw.iter().filter(|path| path.exists()).count(), 1);
    for path in fixture.originals.iter().chain(&fixture.verified) {
        assert_eq!(fs::read(path)?, b"abc");
    }
    Ok(())
}

#[test]
fn stop_after_one_removal_preserves_an_accurate_partial_result() -> io::Result<()> {
    let fixture = fixture(2, true)?;
    let reviewed = review(&fixture, false)?;
    let stopped = AtomicBool::new(false);
    let result = apply_workspace_cache_cleanup(reviewed, &stopped, |event| {
        if event.phase == StoragePhase::Removing && event.completed_files == 1 {
            stopped.store(true, Ordering::Relaxed);
        }
    })?;
    assert!(result.stopped);
    assert_eq!(
        result
            .items
            .iter()
            .filter(|item| item.disposition == CacheCleanupDisposition::Removed)
            .count(),
        1
    );
    assert_eq!(
        result
            .items
            .iter()
            .filter(|item| item.disposition == CacheCleanupDisposition::Retained)
            .count(),
        1
    );
    assert_eq!(fixture.raw.iter().filter(|path| path.exists()).count(), 1);
    assert!(
        fixture
            .originals
            .iter()
            .chain(&fixture.verified)
            .all(|path| fs::read(path).unwrap() == b"abc")
    );
    Ok(())
}

#[test]
fn active_linked_and_unowned_cache_are_retained() -> io::Result<()> {
    let fixture = fixture(1, true)?;
    let lock = Workspace::open(&fixture.workspace, &fixture.fingerprint)?;
    assert!(
        inspect_workspace_storage(
            &fixture.folder,
            Some(&fixture.sharing),
            &AtomicBool::new(false),
            |_| {}
        )?
        .active
    );
    assert!(
        matches!(review(&fixture, false), Err(error) if error.kind() == io::ErrorKind::WouldBlock)
    );
    drop(lock);
    let outside = fixture.folder.parent().unwrap().join("unrelated.bin");
    fs::hard_link(&fixture.raw[0], &outside)?;
    assert!(review(&fixture, false)?.entries().is_empty());
    assert_eq!(fs::read(&outside)?, b"abc");
    fs::remove_file(&outside)?;
    let marker = fixture.raw[0].parent().unwrap().with_extension("json");
    fs::write(marker, b"unknown owner")?;
    assert!(review(&fixture, false)?.entries().is_empty());
    assert_eq!(fs::read(&fixture.raw[0])?, b"abc");
    Ok(())
}

#[test]
fn incomplete_discard_requires_explicit_choice_and_known_unreferenced_sharing() -> anyhow::Result<()>
{
    let fixture = fixture(1, false)?;
    assert!(review(&fixture, false)?.entries().is_empty());
    let unknown = review_workspace_cache_cleanup(
        &fixture.folder,
        None,
        true,
        &AtomicBool::new(false),
        |_| {},
    )?;
    assert!(unknown.entries().is_empty());
    let reviewed = review(&fixture, true)?;
    assert_eq!(reviewed.entries().len(), 2);
    let store = SeedJobStore::open(&fixture.sharing)?;
    store.register(&SavedSeedJob {
        info_hash: "a".repeat(40),
        plan_path: fixture.workspace.join("reviewed-plan.json"),
        plan_fingerprint: fixture.fingerprint.clone(),
        workspace: fixture.folder.parent().unwrap().join("another-workspace"),
        rows: vec![1],
        metainfo: vec![1],
    })?;
    assert!(apply_workspace_cache_cleanup(reviewed, &AtomicBool::new(false), |_| {}).is_err());
    assert!(review(&fixture, true)?.entries().is_empty());
    assert!(fixture.raw[0].exists());
    Ok(())
}

#[test]
fn an_idle_older_manager_retains_completed_cache_until_its_lease_is_released() -> anyhow::Result<()>
{
    let fixture = fixture(1, true)?;
    let store = SeedJobStore::open(&fixture.sharing)?;
    store.register(&SavedSeedJob {
        info_hash: "a".repeat(40),
        plan_path: fixture.workspace.join("reviewed-plan.json"),
        plan_fingerprint: fixture.fingerprint.clone(),
        workspace: fixture.workspace.clone(),
        rows: vec![1],
        metainfo: vec![1],
    })?;
    let old_manager = store.claim_manager()?;
    let retained = review(&fixture, false)?;
    assert!(retained.entries().is_empty());
    assert!(
        retained
            .retained()
            .iter()
            .any(|reason| reason.contains("reader version is unknown"))
    );
    assert_eq!(fs::read(&fixture.raw[0])?, b"abc");
    drop(retained);
    drop(old_manager);
    let reviewed = review(&fixture, false)?;
    assert_eq!(reviewed.entries().len(), 1);
    assert!(
        store.claim_manager().is_err(),
        "The reviewed lease must pin ownership until apply or cancellation"
    );
    let result = apply_workspace_cache_cleanup(reviewed, &AtomicBool::new(false), |_| {})?;
    assert_eq!(
        result.items[0].disposition,
        CacheCleanupDisposition::Removed
    );
    assert!(store.claim_manager().is_ok());
    Ok(())
}

#[test]
fn automatic_retirement_without_reader_authority_preserves_raw_cache() -> io::Result<()> {
    let fixture = fixture(1, true)?;
    let run = RunView::new(BorrowedPlan::Single(&fixture.plan))?;
    download::run_selection_view_at(
        &run,
        &fixture.fingerprint,
        DownloadPaths {
            workspace: &fixture.workspace,
            output: Some(&fixture.folder),
        },
        RunSelection::All,
        &[],
        &AtomicBool::new(false),
        DownloadReporter {
            storage_readers: None,
            output: &mut io::sink(),
            on_torrent_completed: None,
            on_progress: None,
        },
    )?;
    assert_eq!(fs::read(&fixture.raw[0])?, b"abc");
    Ok(())
}

#[test]
fn unreferenced_incomplete_discard_preserves_ownership_and_all_metadata() -> io::Result<()> {
    for reverse in [false, true] {
        let fixture = fixture(1, false)?;
        let mut reviewed = review(&fixture, true)?;
        if reverse {
            reviewed.files.reverse();
            reviewed.entries.reverse();
        }
        let result = apply_workspace_cache_cleanup(reviewed, &AtomicBool::new(false), |_| {})?;
        assert_eq!(result.items.len(), 2);
        assert!(
            result
                .items
                .iter()
                .all(|item| item.disposition == CacheCleanupDisposition::Removed),
            "Unexpected incomplete cleanup result (reverse={reverse}): {result:?}"
        );
        assert!(!fixture.raw[0].exists());
        assert!(!fixture.raw[0].with_file_name("boundary.partial").exists());
        assert!(
            fixture.raw[0]
                .parent()
                .unwrap()
                .with_extension("json")
                .exists()
        );
        assert!(fixture.workspace.join("reviewed-plan.json").exists());
    }
    Ok(())
}

#[test]
fn parent_identity_survives_entry_changes_but_rejects_directory_replacement() -> io::Result<()> {
    let temporary = tempfile::tempdir()?;
    let parent = temporary.path().join("owned-cache");
    fs::create_dir(&parent)?;
    let expected = directory_identity(&parent)?;
    fs::write(parent.join("first.partial"), b"first")?;
    fs::write(parent.join("second.partial"), b"second")?;
    assert_eq!(directory_identity(&parent)?, expected);
    fs::remove_file(parent.join("first.partial"))?;
    assert_eq!(directory_identity(&parent)?, expected);
    let retained = temporary.path().join("retained-cache");
    fs::rename(&parent, &retained)?;
    fs::create_dir(&parent)?;
    assert_ne!(directory_identity(&parent)?, expected);
    assert_eq!(fs::read(retained.join("second.partial"))?, b"second");
    Ok(())
}

#[test]
fn approval_without_transfer_directories_has_an_empty_read_only_review() -> io::Result<()> {
    let fixture = fixture(1, false)?;
    fs::remove_dir_all(fixture.workspace.join("downloads"))?;
    fs::remove_file(fixture.workspace.join("run.lock"))?;
    let reviewed = review(&fixture, false)?;
    assert!(reviewed.entries().is_empty());
    assert!(
        apply_workspace_cache_cleanup(reviewed, &AtomicBool::new(false), |_| {})?
            .items
            .is_empty()
    );
    assert!(!fixture.workspace.join("downloads").exists());
    assert!(!fixture.workspace.join("run.lock").exists());
    Ok(())
}

#[cfg(unix)]
#[test]
fn an_error_before_staging_leaves_no_empty_cleanup_directory() -> io::Result<()> {
    let fixture = fixture(1, true)?;
    let expected = identity_for(&fixture.raw[0])?;
    let result = remove_owned_at_boundary(
        &fixture.raw[0],
        expected,
        &FileVersion::read(&open_owned(&fixture.raw[0])?)?,
        Sha256::digest(b"abc").into(),
        &[],
        &mut silent_progress(&AtomicBool::new(false)),
        || Err(io::Error::other("fixture before movement")),
    );
    assert!(result.is_err());
    assert_eq!(fs::read(&fixture.raw[0])?, b"abc");
    assert!(
        fs::read_dir(fixture.raw[0].parent().unwrap())?.all(|entry| !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".retro-fetcher-cleanup-"))
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_replaced_empty_quarantine_directory_is_not_removed() -> io::Result<()> {
    let fixture = fixture(1, true)?;
    let reviewed = review(&fixture, false)?;
    let parent = fixture.raw[0].parent().unwrap();
    let mut replacement = None;
    let result = apply_workspace_cache_cleanup(reviewed, &AtomicBool::new(false), |event| {
        if replacement.is_none()
            && event.phase == StoragePhase::Removing
            && event.bytes_read == 6
            && event.completed_files == 0
        {
            let quarantine = fs::read_dir(parent)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .find(|path| {
                    path.file_name()
                        .unwrap()
                        .to_string_lossy()
                        .starts_with(".retro-fetcher-cleanup-")
                })
                .unwrap();
            fs::rename(&quarantine, parent.join("moved-cleanup")).unwrap();
            fs::create_dir(&quarantine).unwrap();
            replacement = Some(quarantine);
        }
    })?;
    assert_ne!(
        result.items[0].disposition,
        CacheCleanupDisposition::Removed
    );
    assert_eq!(fs::read(&fixture.raw[0])?, b"abc");
    assert!(
        replacement.as_ref().unwrap().is_dir(),
        "A replacement directory is outside cleanup ownership"
    );
    assert_eq!(fs::read_dir(replacement.unwrap())?.count(), 0);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_write_through_a_held_raw_handle_is_retained_after_staging() -> io::Result<()> {
    let fixture = fixture(1, true)?;
    let reviewed = review(&fixture, false)?;
    let mut writer = fs::OpenOptions::new().write(true).open(&fixture.raw[0])?;
    let mut changed = false;
    let result = apply_workspace_cache_cleanup(reviewed, &AtomicBool::new(false), |event| {
        if !changed
            && event.phase == StoragePhase::Removing
            && event.bytes_read == 6
            && event.completed_files == 0
        {
            writer.write_all(b"xyz").unwrap();
            writer.sync_all().unwrap();
            changed = true;
        }
    })?;
    assert!(changed);
    assert_ne!(
        result.items[0].disposition,
        CacheCleanupDisposition::Removed
    );
    assert_eq!(fs::read(&fixture.raw[0])?, b"xyz");
    assert_eq!(fs::read(&fixture.originals[0])?, b"abc");
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_last_instant_replacement_is_restored_instead_of_unlinked() -> io::Result<()> {
    let fixture = fixture(1, true)?;
    let expected = identity_for(&fixture.raw[0])?;
    let previous = fixture.raw[0].with_file_name("previous.partial");
    let error = remove_owned_at_boundary(
        &fixture.raw[0],
        expected,
        &FileVersion::read(&open_owned(&fixture.raw[0])?)?,
        Sha256::digest(b"abc").into(),
        &[],
        &mut silent_progress(&AtomicBool::new(false)),
        || {
            fs::rename(&fixture.raw[0], &previous)?;
            fs::write(&fixture.raw[0], b"unrelated sentinel")
        },
    )
    .unwrap_err();
    assert!(error.to_string().contains("restored"));
    assert_eq!(fs::read(&fixture.raw[0])?, b"unrelated sentinel");
    assert_eq!(fs::read(previous)?, b"abc");
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_same_inode_edit_before_staging_is_restored_with_its_changed_bytes() -> io::Result<()> {
    let fixture = fixture(1, true)?;
    let expected = identity_for(&fixture.raw[0])?;
    let error = remove_owned_at_boundary(
        &fixture.raw[0],
        expected,
        &FileVersion::read(&open_owned(&fixture.raw[0])?)?,
        Sha256::digest(b"abc").into(),
        &[],
        &mut silent_progress(&AtomicBool::new(false)),
        || fs::write(&fixture.raw[0], b"xyz"),
    )
    .unwrap_err();
    assert!(error.to_string().contains("restored"));
    assert_eq!(fs::read(&fixture.raw[0])?, b"xyz");
    Ok(())
}

#[cfg(windows)]
#[test]
fn native_deletion_handle_blocks_last_instant_replacement() -> io::Result<()> {
    let fixture = fixture(1, true)?;
    let expected = identity_for(&fixture.raw[0])?;
    remove_owned_at_boundary(
        &fixture.raw[0],
        expected,
        &FileVersion::read(&open_owned(&fixture.raw[0])?)?,
        Sha256::digest(b"abc").into(),
        &[],
        &mut silent_progress(&AtomicBool::new(false)),
        || {
            assert!(
                fs::rename(
                    &fixture.raw[0],
                    fixture.raw[0].with_file_name("replacement.partial")
                )
                .is_err()
            );
            assert!(fs::write(&fixture.raw[0], b"unrelated sentinel").is_err());
            Ok(())
        },
    )?;
    assert!(!fixture.raw[0].exists());
    assert_eq!(fs::read(&fixture.originals[0])?, b"abc");
    Ok(())
}

#[test]
fn completion_retires_duplicate_and_rebuilds_handoff_from_the_original() -> io::Result<()> {
    let fixture = fixture(1, true)?;
    let run = RunView::new(BorrowedPlan::Single(&fixture.plan))?;
    let paths = DownloadPaths {
        workspace: &fixture.workspace,
        output: Some(&fixture.folder),
    };
    let review_missing = || {
        download::review_batch_retry(
            &run,
            &fixture.fingerprint,
            paths,
            vec![1],
            &crate::sources::SourcePreferences::with_enabled_sources(&[]),
        )
    };
    let stopped = AtomicBool::new(false);
    let lease = torrent::TorrentCacheLease::exclusive(&fixture.sharing)?;
    let execute = |selection, progress: &mut dyn FnMut(DownloadProgress<'_>)| {
        download::run_selection_view_at(
            &run,
            &fixture.fingerprint,
            paths,
            selection,
            &[],
            &stopped,
            DownloadReporter {
                storage_readers: Some(lease.clone()),
                output: &mut io::sink(),
                on_torrent_completed: None,
                on_progress: Some(progress),
            },
        )
    };
    execute(RunSelection::All, &mut |_| {})?;
    assert!(!fixture.raw[0].exists());
    let original_modified = fs::metadata(&fixture.originals[0])?.modified()?;
    fs::remove_file(&fixture.verified[0])?;
    let retry = review_missing()?;
    assert_eq!(retry.rows(), [1]);
    let status =
        download::workspace_status(&fixture.plan, &fixture.fingerprint, &fixture.workspace)?;
    assert_eq!(status.rows[0].outcome, Outcome::Failed);
    let mut reused_bytes = None;
    let mut transferring_events = 0usize;
    let mut network_bytes = 0u64;
    execute(RunSelection::Rows(vec![1]), &mut |event| match event {
        DownloadProgress::Storage(progress) if progress.phase == StoragePhase::Reusing => {
            assert_eq!(progress.total_bytes, Some(3));
            reused_bytes = Some(progress.bytes_read);
        }
        DownloadProgress::Transferring { .. } => transferring_events += 1,
        DownloadProgress::TorrentBatch(TorrentBatchProgress::Transfer { stats, .. }) => {
            network_bytes = network_bytes.max(stats.downloaded_this_run)
        }
        _ => {}
    })?;
    assert_eq!(reused_bytes, Some(3), "read the published original locally");
    assert_eq!(
        transferring_events, 0,
        "local reuse must not fabricate a direct transfer observation"
    );
    assert_eq!(
        network_bytes, 0,
        "local reuse receives no new torrent bytes"
    );
    assert_eq!(fs::read(&fixture.verified[0])?, b"abc");
    // The receipt may still say verified while either file is absent.
    // Once repaired, neither fresh review nor a stale confirmation can retry it.
    assert!(review_missing().is_err_and(|error| error.to_string().contains("already verified")));
    {
        let workspace = Workspace::open(&fixture.workspace, &fixture.fingerprint)?;
        let error = download::sharing_choice::admit_retry(
            &workspace,
            &run,
            &fixture.fingerprint,
            paths.output,
            &retry,
        )
        .unwrap_err();
        assert!(error.to_string().contains("already verified"));
    }
    assert_eq!(
        fs::metadata(&fixture.originals[0])?.modified()?,
        original_modified
    );
    assert!(!fixture.raw[0].exists());
    let receipt = download::workspace_torrent_receipts(
        &fixture.plan,
        &fixture.fingerprint,
        &fixture.workspace,
        &[1],
    )?;
    assert!(receipt.contains_key(&1));
    fs::remove_file(&fixture.originals[0])?;
    assert_eq!(review_missing()?.rows(), [1]);
    let status =
        download::workspace_status(&fixture.plan, &fixture.fingerprint, &fixture.workspace)?;
    assert_eq!(status.rows[0].outcome, Outcome::Failed);
    assert_eq!(
        status.rows[0].failure_kind,
        Some(super::super::RecoveryFailure::Retryable)
    );
    assert_eq!(
        download::unfinished_retry_rows(&run, &fixture.fingerprint, paths, &[1])?,
        vec![1]
    );
    let cache = DirectoryAnchor::open(&fixture.workspace.join("downloads"))?;
    let publication =
        super::super::publication::Publication::open(&fixture.folder, &fixture.workspace)?;
    let ProviderLocator::BitTorrent(source) =
        fixture.plan.sets()[0].roms[0].source.as_ref().unwrap()
    else {
        unreachable!()
    };
    assert!(!publication.recover_torrent(source, &cache, &stopped)?);
    // A stopped repair can leave a shorter, still-owned checkpoint. The next
    // retry must reach transfer continuation rather than require seed length.
    fs::write(&fixture.raw[0], b"a")?;
    assert!(!publication.recover_torrent(source, &cache, &stopped)?);
    assert_eq!(fs::read(&fixture.raw[0])?, b"a");
    assert!(!fixture.originals[0].exists());
    fs::write(&fixture.raw[0], b"abc")?;
    assert!(publication.recover_torrent(source, &cache, &stopped)?);
    assert_eq!(fs::read(&fixture.originals[0])?, b"abc");
    fs::remove_file(&fixture.originals[0])?;
    fs::write(&fixture.raw[0], b"oversized")?;
    assert!(
        publication
            .recover_torrent(source, &cache, &stopped)
            .is_err()
    );
    assert_eq!(fs::read(&fixture.raw[0])?, b"oversized");
    assert!(!fixture.originals[0].exists());
    assert_eq!(fs::read(&fixture.verified[0])?, b"abc");
    Ok(())
}
