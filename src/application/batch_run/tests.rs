use super::*;
use crate::application::{BatchSelection, CatalogId, RowOutcome};
use crate::plan::Plan;
use crate::run_plan::BatchPlan;
use crate::sources::SourceId;
use crate::torrent::TorrentFile;
use std::fs;
use std::sync::atomic::Ordering;

struct HandoffFixture {
    _root: tempfile::TempDir,
    run: BatchRun,
    destination: PathBuf,
    workspace: PathBuf,
    saved: PathBuf,
    outputs: Vec<PathBuf>,
}

impl HandoffFixture {
    fn new() -> io::Result<Self> {
        let root = tempfile::tempdir()?;
        let (batch, _) = draft()?;
        let mut run = batch.prepare_run(&preferences())?;
        let destination = root.path().join("visible-downloads");
        let (workspace, saved) = run.approve_download_destination(&destination, &preferences())?;
        fs::write(
            workspace.join("reviewed-plan.sha256"),
            run.reviewed_fingerprint()?,
        )?;
        let verified = workspace.join("verified");
        fs::create_dir(&verified)?;
        let outputs = run
            .view()?
            .rows()
            .map(|row| verified.join(download::run_relative(&row).unwrap()))
            .collect();
        Ok(Self {
            _root: root,
            run,
            destination,
            workspace,
            saved,
            outputs,
        })
    }

    fn write_outputs(&self, count: usize) -> io::Result<()> {
        for path in self.outputs.iter().take(count) {
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, b"abc")?;
        }
        Ok(())
    }

    fn inspect(&self) -> io::Result<BatchVerifiedHandoff> {
        self.run
            .verified_handoff_observed(&self.destination, &AtomicBool::new(false), |_| Ok(()))
    }
}

#[test]
fn observed_handoff_tracks_empty_partial_full_changed_and_missing_output() -> io::Result<()> {
    let fixture = HandoffFixture::new()?;
    let saved = fs::read(&fixture.saved)?;
    let view = fixture.run.view()?;
    let origins: Vec<_> = view.rows().map(|row| row.origin).collect();
    let empty = fixture.inspect()?;
    assert_eq!(empty.folder, fixture.workspace.join("verified"));
    assert_ne!(empty.folder, fixture.destination);
    assert_eq!(empty.plan_sha256, fixture.run.reviewed_fingerprint()?);
    assert_eq!((empty.verified_rows, empty.remaining_rows), (0, 6));
    assert!(empty.verified_origins.is_empty());
    assert_eq!(empty.catalogs.len(), 3);
    for (actual, expected) in empty.catalogs.iter().zip(view.catalogs()) {
        assert_eq!(actual.catalog_sha256, expected.plan.catalog().sha256);
        assert_eq!(actual.catalog_name, expected.plan.catalog().header.name);
        assert_eq!(
            actual.catalog_version,
            expected.plan.catalog().header.version
        );
        assert_eq!((actual.verified_rows, actual.remaining_rows), (0, 2));
        assert!(actual.verified_row_indices.is_empty());
    }
    assert!(
        fixture
            .run
            .verified_handoff(&fixture.destination)
            .unwrap_err()
            .to_string()
            .contains("no DAT-verified files")
    );

    fixture.write_outputs(1)?;
    let partial = fixture.inspect()?;
    assert_eq!((partial.verified_rows, partial.remaining_rows), (1, 5));
    assert_eq!(partial.verified_origins, origins[..1]);
    assert_eq!(partial.catalogs[0].verified_row_indices, [1]);
    assert_eq!(partial.catalogs[0].remaining_rows, 1);
    for catalog in &partial.catalogs[1..] {
        assert_eq!((catalog.verified_rows, catalog.remaining_rows), (0, 2));
    }

    fixture.write_outputs(6)?;
    let full = fixture.inspect()?;
    assert_eq!((full.verified_rows, full.remaining_rows), (6, 0));
    assert_eq!(full.verified_origins, origins);
    for catalog in &full.catalogs {
        assert_eq!((catalog.verified_rows, catalog.remaining_rows), (2, 0));
    }

    fs::write(&fixture.outputs[0], b"bad")?;
    assert!(
        fixture
            .inspect()
            .unwrap_err()
            .to_string()
            .contains("failed import qualification")
    );
    assert_eq!(fs::read(&fixture.outputs[0])?, b"bad");
    fs::remove_file(&fixture.outputs[0])?;
    let missing = fixture.inspect()?;
    assert_eq!((missing.verified_rows, missing.remaining_rows), (5, 1));
    assert_eq!(missing.verified_origins, origins[1..]);
    for path in &fixture.outputs[1..] {
        assert_eq!(fs::read(path)?, b"abc");
        fs::remove_file(path)?;
    }
    assert_eq!(fixture.inspect()?, empty);
    assert_eq!(fs::read(&fixture.saved)?, saved);
    assert!(!fixture.workspace.join("run.lock").exists());
    Ok(())
}

#[test]
fn typed_handoff_progress_counts_current_files_without_changing_catalog_outcomes() -> io::Result<()>
{
    let fixture = HandoffFixture::new()?;
    fixture.write_outputs(4)?;
    let mut progress = Vec::new();
    let handoff = fixture.run.verified_handoff_with_progress(
        &fixture.destination,
        &AtomicBool::new(false),
        |value| {
            progress.push(value.clone());
            Ok(())
        },
    )?;
    assert_eq!(handoff, fixture.inspect()?);
    assert_eq!((handoff.verified_rows, handoff.remaining_rows), (4, 2));
    let finalizing = progress.last().unwrap();
    assert_eq!(finalizing.phase, download::HandoffPhase::Finalizing);
    assert_eq!(
        (finalizing.completed_files, finalizing.total_files),
        (4, Some(4))
    );
    assert_eq!(
        (finalizing.bytes_read, finalizing.total_bytes),
        (12, Some(12))
    );
    assert!(
        progress
            .iter()
            .filter_map(|value| value.current_path.as_ref())
            .all(|path| path.is_relative())
    );
    Ok(())
}

#[test]
fn observed_handoff_stops_before_empty_scan_and_during_file_inspection() -> io::Result<()> {
    let fixture = HandoffFixture::new()?;
    let saved = fs::read(&fixture.saved)?;
    let stopped = AtomicBool::new(true);
    let mut visited = Vec::new();
    let error = fixture
        .run
        .verified_handoff_observed(&fixture.destination, &stopped, |path| {
            visited.push(path.to_owned());
            Ok(())
        })
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    assert!(visited.is_empty());

    fixture.write_outputs(6)?;
    stopped.store(false, Ordering::Relaxed);
    let error = fixture
        .run
        .verified_handoff_observed(&fixture.destination, &stopped, |path| {
            visited.push(path.to_owned());
            stopped.store(true, Ordering::Relaxed);
            Ok(())
        })
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    assert_eq!(visited.len(), 1);
    let current = fixture.workspace.join("verified").join(&visited[0]);
    assert!(fixture.outputs.contains(&current));
    for path in &fixture.outputs {
        assert_eq!(fs::read(path)?, b"abc");
    }
    assert_eq!(fixture.inspect()?.verified_rows, 6);
    assert_eq!(fs::read(&fixture.saved)?, saved);
    assert!(!fixture.workspace.join("run.lock").exists());
    Ok(())
}

#[test]
fn observed_handoff_rejects_changed_approval_and_unqualified_entries() -> io::Result<()> {
    let fixture = HandoffFixture::new()?;
    fixture.write_outputs(1)?;
    let original = fixture.inspect()?;
    let mut definition = fixture.run.definition.clone();
    let ReviewedPlan::Batch(catalogs) = &mut definition else {
        panic!("The fixture is a batch");
    };
    catalogs.swap(0, 1);
    let changed = BatchRun::from_definition(definition, fixture.run.fingerprint.clone())?;
    assert!(
        changed
            .verified_handoff_observed(&fixture.destination, &AtomicBool::new(false), |_| {
                Ok(())
            })
            .unwrap_err()
            .to_string()
            .contains("exact reviewed batch")
    );

    let marker = fixture.workspace.join("reviewed-plan.sha256");
    let original_marker = fs::read(&marker)?;
    fs::write(&marker, "0".repeat(64))?;
    assert!(fixture.inspect().is_err());
    assert_eq!(fs::read(&marker)?, "0".repeat(64).as_bytes());
    fs::write(&marker, original_marker)?;
    let extra = original.folder.join("unapproved.bin");
    fs::write(&extra, b"abc")?;
    assert!(
        fixture
            .inspect()
            .unwrap_err()
            .to_string()
            .contains("unqualified entry")
    );
    assert_eq!(fs::read(&extra)?, b"abc");
    fs::remove_file(extra)?;
    assert_eq!(fixture.inspect()?, original);
    Ok(())
}

fn preferences() -> SourcePreferences {
    SourcePreferences::with_enabled_sources(&[SourceId::InternetArchiveItems])
}

#[test]
fn collection_return_uses_current_approved_files_from_one_exact_request() -> io::Result<()> {
    use sha2::{Digest, Sha256};

    let root = tempfile::tempdir()?;
    let dat = b"<datafile><header><name>Shared display name</name><version>one</version></header><game name='Title (USA)'><rom name='owned.bin' size='3' md5='900150983cd24fb0d6963f7d28e17f72'/></game></datafile>";
    fs::write(root.path().join("missing.dat"), dat)?;
    let digest = hex::encode(Sha256::digest(dat));
    let request = |name: &str, id: &str| -> io::Result<(PathBuf, Session)> {
        let path = root.path().join(name);
        let document = serde_json::json!({
            "schema_version": 1, "kind": "retro-distro.collection-request", "request_id": id,
            "archive_id": "owned-archive",
            "catalog": {"dataset_id": "owned-catalog", "provider": "owned", "system": "owned.system", "version": "one", "sha256": "2".repeat(64)},
            "scope": {"region": {"mode": "named", "value": "USA"}, "variant": null},
            "fixdat": {"path": "missing.dat", "size": dat.len(), "sha256": digest}
        });
        fs::write(&path, serde_json::to_vec_pretty(&document)?)?;
        let mut plan = Plan::open_catalog(&path)?;
        plan.sets_mut()[0].roms[0].source = Some(ProviderLocator::InternetArchive {
            item_id: "owned-fixture".into(),
            file_path: "source.bin".into(),
            file_size: Some(3),
            file_md5: Some("900150983cd24fb0d6963f7d28e17f72".into()),
        });
        plan.upgrade();
        Ok((path, Session::new(plan, None)))
    };
    let (first, one) = request("request-a.json", "aaaaaaaa-1111-4111-8111-aaaaaaaaaaaa")?;
    let (second, two) = request("request-b.json", "bbbbbbbb-2222-4222-8222-bbbbbbbbbbbb")?;
    let mut batch = BatchSession::new();
    batch.add_sessions(vec![one, two, catalog("plain")?])?;
    let mut run = batch.prepare_run(&preferences())?;
    let (workspace, approved) =
        run.approve_download_destination(&root.path().join("downloads"), &preferences())?;
    let fingerprint = run.reviewed_fingerprint()?.to_owned();
    fs::write(workspace.join("reviewed-plan.sha256"), &fingerprint)?;
    let verified = workspace.join("verified");
    fs::create_dir(&verified)?;
    let paths = run
        .view()?
        .rows()
        .map(|row| verified.join(download::run_relative(&row).unwrap()))
        .collect::<Vec<_>>();
    for path in [&paths[0], &paths[2]] {
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, b"abc")?;
    }
    let output = root.path().join("exports");
    fs::create_dir(&output)?;
    let run = super::SavedRun::open_for_workspace(&approved, &workspace)?;
    let view = run.view()?;
    let stop = AtomicBool::new(false);
    let save = |request, observe: fn(&download::HandoffProgress) -> io::Result<()>| {
        download::save_collection_return(
            &view,
            &fingerprint,
            &workspace,
            request,
            &output,
            &stop,
            observe,
        )
    };
    assert!(
        save(&second, |_| Ok(()))
            .unwrap_err()
            .to_string()
            .contains("no currently verified files")
    );
    let saved = save(&first, |_| Ok(()))?;
    assert_eq!(saved.components, 1);
    assert_eq!(saved.qualification.verified_rows, 2);
    let result: serde_json::Value = serde_json::from_slice(&fs::read(&saved.manifest)?)?;
    assert_eq!(result["run_sha256"], fingerprint);
    assert_eq!(result["request_id"], "aaaaaaaa-1111-4111-8111-aaaaaaaaaaaa");
    assert_eq!(result["components"][0]["member"], "owned.bin");
    assert_eq!(
        result["components"][0]["file"]["sha256"],
        hex::encode(Sha256::digest(b"abc"))
    );
    let parent = saved.manifest.parent().unwrap();
    assert_eq!(
        fs::read(parent.join("request/request-a.json"))?,
        fs::read(&first)?
    );
    assert_eq!(fs::read(parent.join("request/missing.dat"))?, dat);

    let interrupted = download::save_collection_return(
        &view,
        &fingerprint,
        &workspace,
        &first,
        &output,
        &stop,
        |progress| {
            if progress.bytes_read > 0 {
                stop.store(true, Ordering::Relaxed);
            }
            Ok(())
        },
    )
    .unwrap_err();
    assert_eq!(interrupted.kind(), io::ErrorKind::Interrupted);
    assert_eq!(fs::read_dir(&output)?.count(), 1);
    stop.store(false, Ordering::Relaxed);
    fs::create_dir_all(paths[1].parent().unwrap())?;
    fs::write(&paths[1], b"abc")?;
    assert_eq!(save(&second, |_| Ok(()))?.components, 1);
    fs::write(&paths[0], b"bad")?;
    assert!(
        save(&first, |_| Ok(()))
            .unwrap_err()
            .to_string()
            .contains("failed import qualification")
    );
    assert_eq!(fs::read(&paths[0])?, b"bad");
    assert_eq!(fs::read_dir(&output)?.count(), 2);
    Ok(())
}

fn catalog(version: &str) -> io::Result<Session> {
    let dat = format!(
        r#"<datafile><header><name>Shared display name</name><version>{version}</version></header>
        <game name="Title (USA)"><rom name="{version}-usa.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/></game>
        <game name="Title (Europe)"><rom name="{version}-europe.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/></game></datafile>"#,
    );
    let mut plan = Plan::from_dat(dat.as_bytes())?;
    for rom in plan.sets_mut().iter_mut().flat_map(|set| &mut set.roms) {
        rom.source = Some(ProviderLocator::InternetArchive {
            item_id: "owned-fixture".into(),
            file_path: "shared.bin".into(),
            file_size: Some(3),
            file_md5: Some("900150983cd24fb0d6963f7d28e17f72".into()),
        });
    }
    plan.upgrade();
    Ok(Session::new(plan, None))
}

fn draft() -> io::Result<(BatchSession, Vec<CatalogId>)> {
    let mut batch = BatchSession::new();
    let ids = batch.add_sessions(vec![catalog("one")?, catalog("two")?, catalog("three")?])?;
    Ok((batch, ids))
}

#[test]
fn desktop_start_retains_sharing_choice_and_rejects_unreviewed_changes() -> io::Result<()> {
    use download::BatchSharingChoice;

    let root = tempfile::tempdir()?;
    let (batch, _) = draft()?;
    let preferences = preferences();
    let mut run = batch.prepare_run(&preferences)?;
    let destination = root.path().join("new");
    let (workspace, snapshot) = run.approve_download_destination(&destination, &preferences)?;
    let approved_bytes = fs::read(&snapshot)?;
    assert_eq!(run.saved_sharing_choice(&destination)?, None);

    let stopped = AtomicBool::new(false);
    let mut progress = |event: download::DownloadProgress<'_>| {
        if matches!(event, download::DownloadProgress::Started { .. }) {
            stopped.store(true, Ordering::Relaxed);
        }
    };
    let mut completion = |_| panic!("Stopped before any source transfer");
    let result = run.start_desktop_observed(
        &destination,
        &preferences,
        &stopped,
        DownloadReporter {
            output: &mut io::sink(),
            on_torrent_completed: Some(&mut completion),
            on_progress: Some(&mut progress),
            storage_readers: None,
        },
    );
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
    let (reopened, _) = BatchRun::open_workspace(&destination)?;
    assert_eq!(
        reopened.saved_sharing_choice(&destination)?,
        Some(BatchSharingChoice::ShareVerified)
    );
    let record_path = workspace.join("sharing-choice.json");
    let record = fs::read(&record_path)?;

    // A new draft cannot silently replace an existing saved choice.
    let result = reopened.start_desktop_observed(
        &destination,
        &preferences,
        &AtomicBool::new(false),
        DownloadReporter {
            output: &mut io::sink(),
            on_torrent_completed: None,
            on_progress: Some(&mut |_| panic!("Unreviewed change started a transfer")),
            storage_readers: None,
        },
    );
    assert!(result.unwrap_err().to_string().contains("review recovery"));
    assert_eq!(fs::read(&record_path)?, record);
    assert_eq!(fs::read(&snapshot)?, approved_bytes);

    // A legacy started run has no recorded approval for sharing.
    let mut legacy = batch.prepare_run(&preferences)?;
    let legacy_destination = root.path().join("legacy");
    let (legacy_workspace, _) =
        legacy.approve_download_destination(&legacy_destination, &preferences)?;
    fs::write(
        legacy_workspace.join("reviewed-plan.sha256"),
        legacy.reviewed_fingerprint()?,
    )?;
    assert_eq!(legacy.saved_sharing_choice(&legacy_destination)?, None);
    let result = legacy.start_desktop_observed(
        &legacy_destination,
        &preferences,
        &AtomicBool::new(false),
        DownloadReporter {
            output: &mut io::sink(),
            on_torrent_completed: Some(&mut |_| panic!("Legacy sharing was not approved")),
            on_progress: Some(&mut |_| panic!("Unreviewed legacy transfer started")),
            storage_readers: None,
        },
    );
    assert!(result.unwrap_err().to_string().contains("review recovery"));
    assert!(!legacy_workspace.join("sharing-choice.json").exists());
    assert_eq!(fs::read(&record_path)?, record);

    // Invalid identity cannot be interpreted as consent or overwritten.
    let wrong = serde_json::json!({
        "schema_version": 1,
        "plan_sha256": "0".repeat(64),
        "choice": "share_verified"
    });
    let wrong = serde_json::to_vec(&wrong)?;
    fs::write(&record_path, &wrong)?;
    assert_eq!(
        reopened
            .saved_sharing_choice(&destination)
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    let result = reopened.start_desktop_observed(
        &destination,
        &preferences,
        &AtomicBool::new(false),
        DownloadReporter {
            output: &mut io::sink(),
            on_torrent_completed: None,
            on_progress: Some(&mut |_| panic!("Invalid choice started a transfer")),
            storage_readers: None,
        },
    );
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
    assert_eq!(fs::read(&record_path)?, wrong);
    assert_eq!(fs::read(&snapshot)?, approved_bytes);
    Ok(())
}

#[test]
fn ordinary_batch_retry_cannot_bypass_reviewed_sharing_intent() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let (batch, _) = draft()?;
    let preferences = preferences();
    let mut run = batch.prepare_run(&preferences)?;
    let destination = root.path().join("download");
    let (workspace, _) = run.approve_download_destination(&destination, &preferences)?;
    let stopped = AtomicBool::new(false);
    run.start_desktop_observed(
        &destination,
        &preferences,
        &stopped,
        DownloadReporter {
            output: &mut io::sink(),
            on_torrent_completed: None,
            on_progress: Some(&mut |_| stopped.store(true, Ordering::Relaxed)),
            storage_readers: None,
        },
    )
    .unwrap_err();
    let before = fs::read_dir(&workspace)?.count();
    let mut started = false;
    stopped.store(false, Ordering::Relaxed);
    let result = run.download_observed(
        &destination,
        &preferences,
        DownloadSelection::RetryRows(vec![1]),
        &stopped,
        DownloadReporter {
            output: &mut io::sink(),
            on_torrent_completed: Some(&mut |_| panic!("Unreviewed sharing callback")),
            on_progress: Some(&mut |_| {
                started = true;
                stopped.store(true, Ordering::Relaxed);
            }),
            storage_readers: None,
        },
    );
    assert!(!started, "Unreviewed sharing must fail before transfer");
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("Review the saved batch sharing choice")
    );
    assert_eq!(fs::read_dir(workspace)?.count(), before);
    Ok(())
}

#[test]
fn reviewed_retry_persists_choice_and_rejects_stale_approval() -> io::Result<()> {
    use download::BatchSharingChoice::{DownloadOnly, ShareVerified};

    let fixture = HandoffFixture::new()?;
    fixture.write_outputs(1)?;
    let run = &fixture.run;
    let destination = &fixture.destination;
    let mut preferences = preferences();
    preferences.set_enabled(SourceId::BitTorrentMagnet, true);
    let snapshot = fs::read(&fixture.saved)?;
    let review = run.review_desktop_retry(destination, &preferences, vec![2, 1])?;
    assert_eq!(review.rows(), [1, 2]);
    assert_eq!(review.choice(), DownloadOnly);
    assert_eq!(run.saved_sharing_choice(destination)?, None);
    assert!(
        run.review_desktop_retry(destination, &preferences, vec![1, 1])
            .is_err()
    );

    // Equal plan bytes at another destination do not grant that workspace's authority.
    let other = HandoffFixture::new()?;
    assert_eq!(run.saved_plan_sha256(), other.run.saved_plan_sha256());
    let before_other = fs::read_dir(&other.workspace)?.count();
    let rejected = other.run.retry_desktop_observed(
        &other.destination,
        &preferences,
        run.review_desktop_retry(destination, &preferences, vec![1])?,
        &AtomicBool::new(false),
        DownloadReporter {
            output: &mut io::sink(),
            on_torrent_completed: None,
            on_progress: Some(&mut |_| panic!("Wrong workspace started a transfer")),
            storage_readers: None,
        },
    );
    assert!(rejected.is_err());
    assert_eq!(fs::read_dir(&other.workspace)?.count(), before_other);
    assert_eq!(other.run.saved_sharing_choice(&other.destination)?, None);

    let mut changed_preferences = preferences.clone();
    changed_preferences.set_enabled(SourceId::BitTorrentMagnet, false);
    let rejected = run.retry_desktop_observed(
        destination,
        &changed_preferences,
        run.review_desktop_retry(destination, &preferences, vec![1])?,
        &AtomicBool::new(false),
        DownloadReporter {
            output: &mut io::sink(),
            on_torrent_completed: None,
            on_progress: Some(&mut |_| panic!("Stale settings started a transfer")),
            storage_readers: None,
        },
    );
    assert!(
        rejected
            .unwrap_err()
            .to_string()
            .contains("Source settings")
    );

    let stopped = AtomicBool::new(false);
    let mismatched = run.retry_desktop_observed(
        destination,
        &preferences,
        review,
        &stopped,
        DownloadReporter {
            output: &mut io::sink(),
            on_torrent_completed: Some(&mut |_| panic!("Unexpected sharing")),
            on_progress: Some(&mut |_| panic!("Unreviewed sharing started a transfer")),
            storage_readers: None,
        },
    );
    assert!(
        mismatched
            .unwrap_err()
            .to_string()
            .contains("reviewed retry")
    );
    assert_eq!(run.saved_sharing_choice(destination)?, None);

    let stale_choice = run.review_desktop_retry(destination, &preferences, vec![2])?;
    let mut accepted = run.review_desktop_retry(destination, &preferences, vec![1])?;
    accepted.set_sharing_choice(ShareVerified);
    let result = run.retry_desktop_observed(
        destination,
        &preferences,
        accepted,
        &stopped,
        DownloadReporter {
            output: &mut io::sink(),
            on_torrent_completed: Some(&mut |_| panic!("Stopped before transfers")),
            on_progress: Some(&mut |_| stopped.store(true, Ordering::Relaxed)),
            storage_readers: None,
        },
    );
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
    let (reopened, _) = BatchRun::open_workspace(destination)?;
    assert_eq!(
        reopened.saved_sharing_choice(destination)?,
        Some(ShareVerified)
    );
    let record_path = fixture.workspace.join("sharing-choice.json");
    let record = fs::read(&record_path)?;
    let before = fs::read_dir(&fixture.workspace)?.count();
    let rejected = |review| {
        reopened.retry_desktop_observed(
            destination,
            &preferences,
            review,
            &AtomicBool::new(false),
            DownloadReporter {
                output: &mut io::sink(),
                on_torrent_completed: None,
                on_progress: Some(&mut |_| panic!("Stale approval started a transfer")),
                storage_readers: None,
            },
        )
    };
    assert!(
        rejected(stale_choice)
            .unwrap_err()
            .to_string()
            .contains("Review recovery")
    );
    assert_eq!(fs::read(&record_path)?, record);
    assert_eq!(fs::read_dir(&fixture.workspace)?.count(), before);

    let mut stale_rows = reopened.review_desktop_retry(destination, &preferences, vec![1, 2])?;
    assert_eq!(stale_rows.choice(), ShareVerified);
    stale_rows.set_sharing_choice(DownloadOnly);
    // The existing verified fixture file is rechecked by the real executor;
    // no network or fabricated receipt is needed to change the row outcome.
    reopened.download_observed(
        destination,
        &preferences,
        DownloadSelection::RetryRows(vec![1]),
        &AtomicBool::new(false),
        DownloadReporter {
            output: &mut io::sink(),
            on_torrent_completed: None,
            on_progress: None,
            storage_readers: None,
        },
    )?;
    let status = reopened.workspace_status(destination)?;
    assert!(matches!(
        status.rows[0].outcome,
        RowOutcome::Verified | RowOutcome::AlreadyVerified
    ));
    let before = fs::read_dir(&fixture.workspace)?.count();
    assert!(
        rejected(stale_rows)
            .unwrap_err()
            .to_string()
            .contains("Review recovery")
    );
    assert_eq!(fs::read(&record_path)?, record);
    assert_eq!(fs::read_dir(&fixture.workspace)?.count(), before);

    let mut accepted = reopened.review_desktop_retry(destination, &preferences, vec![2])?;
    accepted.set_sharing_choice(DownloadOnly);
    let stopped = AtomicBool::new(false);
    let result = reopened.retry_desktop_observed(
        destination,
        &preferences,
        accepted,
        &stopped,
        DownloadReporter {
            output: &mut io::sink(),
            on_torrent_completed: None,
            on_progress: Some(&mut |_| stopped.store(true, Ordering::Relaxed)),
            storage_readers: None,
        },
    );
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
    let (reopened, _) = BatchRun::open_workspace(destination)?;
    assert_eq!(
        reopened.saved_sharing_choice(destination)?,
        Some(DownloadOnly)
    );
    assert_eq!(fs::read(&fixture.saved)?, snapshot);
    assert_eq!(fs::read(&fixture.outputs[0])?, b"abc");
    assert_eq!(
        reopened.workspace_status(destination)?.rows[0],
        status.rows[0]
    );
    Ok(())
}

fn write_definition(path: &Path, definition: &ReviewedPlan) -> io::Result<()> {
    let mut bytes = Vec::new();
    definition.as_borrowed().write_json(&mut bytes)?;
    fs::write(path, bytes)
}

#[test]
fn draft_review_survives_view_changes_and_metadata_worker_revisions() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let (mut batch, ids) = draft()?;
    let preferences = preferences();
    let mut run = batch.prepare_run(&preferences)?;
    let destination = root.path().join("reviewed");
    let (_, saved) = run.approve_download_destination(&destination, &preferences)?;
    let bytes = fs::read(&saved)?;
    let fingerprint = run.saved_plan_sha256().unwrap().to_owned();

    for selection in [
        BatchSelection::Catalog(ids[2]),
        BatchSelection::All,
        BatchSelection::Catalog(ids[0]),
    ] {
        batch.select(selection)?;
        let (token, unchanged) = batch.begin_catalog_work(ids[1])?;
        assert!(batch.complete_catalog_work(token, unchanged)?);
        assert!(run.matches_draft(&batch));
        run.check_draft(&batch, &preferences)?;
        assert_eq!(run.saved_plan_sha256(), Some(fingerprint.as_str()));
        assert_eq!(fs::read(&saved)?, bytes);
    }
    Ok(())
}

#[test]
fn draft_review_requires_the_same_ordered_catalogs_scope_and_expected_bytes() -> io::Result<()> {
    for change in [
        "region", "skip", "source", "digest", "order", "remove", "identity",
    ] {
        let (mut batch, ids) = draft()?;
        let preferences = preferences();
        let run = batch.prepare_run(&preferences)?;
        let frozen = run.definition.clone();
        match change {
            "region" => {
                let usa = batch
                    .catalog(ids[0])
                    .unwrap()
                    .session()
                    .regions()
                    .iter()
                    .copied()
                    .find(|region| region.label() == "USA")
                    .unwrap();
                batch.set_region(ids[0], Some(usa))?;
            }
            "skip" | "source" | "digest" => {
                let (token, mut edited) = batch.begin_catalog_work(ids[0])?;
                match change {
                    "skip" => edited.set_skipped(0, true)?,
                    "source" => {
                        let Some(ProviderLocator::InternetArchive { file_path, .. }) =
                            &mut edited.plan.sets_mut()[0].roms[0].source
                        else {
                            unreachable!()
                        };
                        *file_path = "replacement.bin".into();
                    }
                    _ => {
                        edited.plan.sets_mut()[0].roms[0].hashes.md5 =
                            Some("d16fb36f0911f878998c136191af705e".into())
                    }
                }
                assert!(batch.complete_catalog_work(token, edited)?);
            }
            "order" => {
                let first = batch.remove(ids[0])?;
                batch.add_session(first)?;
            }
            "remove" => {
                batch.remove(ids[1])?;
            }
            _ => {
                batch.remove(ids[2])?;
                batch.add_session(catalog("replacement")?)?;
            }
        }
        assert!(!run.matches_draft(&batch), "accepted changed {change}");
        let error = run.check_draft(&batch, &preferences).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{change}");
        assert_eq!(run.definition, frozen, "{change} changed the frozen run");
        assert!(run.saved_plan_sha256().is_none());
    }
    Ok(())
}

#[test]
fn current_source_checks_can_block_and_restore_an_unchanged_review() -> io::Result<()> {
    let (mut batch, ids) = draft()?;
    let mut preferences = preferences();
    let run = batch.prepare_run(&preferences)?;
    let (token, mut checked) = batch.begin_catalog_work(ids[0])?;
    checked
        .checked_sources
        .record_search_check(0, Err(crate::application::SourceReview::Changed));
    assert!(batch.complete_catalog_work(token, checked)?);
    assert!(run.matches_draft(&batch));
    assert!(
        run.check_draft(&batch, &preferences)
            .unwrap_err()
            .to_string()
            .contains("file identity")
    );

    let (token, mut checked) = batch.begin_catalog_work(ids[0])?;
    checked.checked_sources.record_search_check(0, Ok(()));
    assert!(batch.complete_catalog_work(token, checked)?);
    run.check_draft(&batch, &preferences)?;
    preferences.set_enabled(SourceId::InternetArchiveItems, false);
    assert!(run.matches_draft(&batch));
    assert!(
        run.check_draft(&batch, &preferences)
            .unwrap_err()
            .to_string()
            .contains("disabled")
    );
    preferences.set_enabled(SourceId::InternetArchiveItems, true);
    run.check_draft(&batch, &preferences)?;
    Ok(())
}

#[test]
fn changing_reviewed_torrent_companions_requires_a_new_batch_review() -> io::Result<()> {
    let mut plan = catalog("torrent")?.plan;
    let target = TorrentFile {
        info_hash: "3".repeat(40),
        index: 0,
        path: "torrent-usa.bin".into(),
        size: 3,
    };
    plan.sets_mut()[0].roms[0].source = Some(ProviderLocator::BitTorrent(target.clone()));
    plan.set_torrent_piece_review(vec![target.clone()], Vec::new())?;
    plan.upgrade();
    let mut batch = BatchSession::new();
    let id = batch.add_session(Session::new(plan, None))?;
    let mut preferences = preferences();
    preferences.set_enabled(SourceId::BitTorrentMagnet, true);
    let run = batch.prepare_run(&preferences)?;
    assert!(run.matches_draft(&batch));

    let (token, mut edited) = batch.begin_catalog_work(id)?;
    let companion = TorrentFile {
        index: 1,
        path: "companion.bin".into(),
        ..target.clone()
    };
    edited
        .plan
        .set_torrent_piece_review(vec![target], vec![companion])?;
    assert!(batch.complete_catalog_work(token, edited)?);
    assert!(!run.matches_draft(&batch));
    assert!(run.check_draft(&batch, &preferences).is_err());
    Ok(())
}

#[test]
fn frozen_run_survives_draft_selection_region_edit_and_membership_changes() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let (mut batch, ids) = draft()?;
    let mut run = batch.prepare_run(&preferences())?;
    let original = run.definition.clone();
    let original_origins: Vec<_> = run.view()?.rows().map(|row| row.origin).collect();
    assert_eq!(run.catalog_count(), 3);
    let estimate = run.estimate()?;
    assert_eq!(
        (
            estimate.selected,
            estimate.transfer_files,
            estimate.transfer_bytes,
            estimate.output_bytes
        ),
        (6, 1, 3, 18)
    );
    assert!(run.saved_plan_sha256().is_none());

    batch.select(BatchSelection::Catalog(ids[2]))?;
    let usa = batch
        .catalog(ids[1])
        .unwrap()
        .session()
        .regions()
        .iter()
        .copied()
        .find(|region| region.label() == "USA")
        .unwrap();
    batch.set_region(ids[1], Some(usa))?;
    let (token, mut edited) = batch.begin_catalog_work(ids[0])?;
    edited.set_skipped(0, true)?;
    assert!(batch.complete_catalog_work(token, edited)?);
    batch.remove(ids[2])?;
    assert_eq!(run.definition, original);
    assert_eq!(
        run.view()?.rows().map(|row| row.origin).collect::<Vec<_>>(),
        original_origins
    );

    let destination = root.path().join("visible-downloads");
    let (workspace, saved_path) = run.approve_download_destination(&destination, &preferences())?;
    assert_eq!(
        workspace.parent(),
        Some(destination.join(".retro-fetcher/runs").as_path())
    );
    assert!(saved_path.is_file());
    let error = run
        .download(
            &destination,
            &preferences(),
            &AtomicBool::new(true),
            &mut io::sink(),
        )
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    let (reopened, reopened_path) = BatchRun::open_workspace(&destination)?;
    assert_eq!(reopened_path, saved_path);
    assert_eq!(reopened.definition, original);
    assert_eq!(reopened.saved_plan_sha256(), run.saved_plan_sha256());
    let status = reopened.workspace_status(&destination)?;
    assert_eq!(status.rows.len(), 6);
    for (row, origin) in status.rows.iter().zip(original_origins) {
        assert_eq!(row.origin, Some(origin));
        assert_eq!(row.outcome, RowOutcome::Pending);
    }
    Ok(())
}

#[test]
fn portable_metadata_cannot_create_or_redirect_a_download_workspace() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let (batch, _) = draft()?;
    let prepared = batch.prepare_run(&preferences())?;
    let portable = root.path().join("portable.json");
    prepared.export_plan(&portable)?;
    assert!(prepared.saved_plan_sha256().is_none());
    let imported = BatchRun::open_plan(&portable)?;
    assert!(imported.saved_plan_sha256().is_some());
    for (name, run) in [("prepared", &prepared), ("imported", &imported)] {
        let workspace = root.path().join(name);
        assert!(
            run.download(
                &workspace,
                &preferences(),
                &AtomicBool::new(true),
                &mut io::sink()
            )
            .is_err()
        );
        assert!(
            !workspace.exists(),
            "metadata alone must not create a workspace"
        );
    }
    let missing = root.path().join("read-only-missing");
    assert!(SavedRun::open_for_workspace(&portable, &missing).is_err());
    assert!(!missing.exists());

    let mut approved = BatchRun::open_plan(&portable)?;
    let workspace = root.path().join("approved");
    let snapshot = approved.approve_workspace(&workspace, &preferences())?;
    let original = fs::read(&snapshot)?;
    let mut altered = approved.definition.clone();
    let ReviewedPlan::Batch(catalogs) = &mut altered else {
        unreachable!()
    };
    catalogs.swap(0, 2);
    write_definition(&snapshot, &altered)?;
    assert!(
        approved
            .download(
                &workspace,
                &preferences(),
                &AtomicBool::new(true),
                &mut io::sink()
            )
            .is_err()
    );
    assert!(!workspace.join("downloads").exists());
    assert!(!workspace.join("verified").exists());
    assert!(!workspace.join("run.lock").exists());
    fs::write(&snapshot, original)?;
    Ok(())
}

#[test]
fn compact_portable_approval_reopens_exact_saved_run_without_rewriting() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let (batch, _) = draft()?;
    let pretty = root.path().join("pretty.json");
    batch.export_plan(&pretty)?;
    let value: serde_json::Value = serde_json::from_slice(&fs::read(&pretty)?)?;
    let compact = root.path().join("compact.json");
    fs::write(&compact, serde_json::to_vec(&value)?)?;
    let mut run = SavedRun::open_plan(&compact)?;
    let raw_fingerprint = run.reviewed_fingerprint()?.to_owned();
    let workspace = root.path().join("workspace");
    let saved = run
        .approve_batch_workspace(&workspace, &preferences())?
        .unwrap();
    assert_ne!(run.reviewed_fingerprint()?, raw_fingerprint);
    let saved_bytes = fs::read(&saved)?;
    let saved_fingerprint = run.reviewed_fingerprint()?.to_owned();
    for input in [&compact, &pretty] {
        let reopened = SavedRun::open_for_workspace(input, &workspace)?;
        assert_eq!(reopened.reviewed_fingerprint()?, saved_fingerprint);
        assert_eq!(reopened.workspace_status(&workspace)?.rows.len(), 6);
        assert_eq!(fs::read(&saved)?, saved_bytes);
    }
    for kind in ["source", "order", "region"] {
        let mut changed = value.clone();
        match kind {
            "source" => {
                let source = changed["catalogs"][0]["plan"]["sets"][0]["roms"][0]["source"]
                    .as_object_mut()
                    .unwrap();
                source.insert("file_path".into(), serde_json::json!("changed.bin"));
            }
            "order" => changed["catalogs"].as_array_mut().unwrap().swap(0, 2),
            _ => changed["catalogs"][0]["region"] = serde_json::json!("USA"),
        }
        let path = root.path().join(format!("changed-{kind}.json"));
        fs::write(&path, serde_json::to_vec(&changed)?)?;
        assert!(
            SavedRun::open_for_workspace(&path, &workspace).is_err(),
            "{kind} drift must fail"
        );
        assert_eq!(fs::read(&saved)?, saved_bytes);
    }
    Ok(())
}

#[test]
fn region_label_must_match_the_frozen_rows_and_piece_companions() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let original = catalog("regions")?.plan;
    let path = root.path().join("scope.json");
    for label in ["USA", "Missing region"] {
        let definition = ReviewedPlan::Batch(vec![BatchPlan {
            plan: original.clone(),
            region: Some(label.into()),
        }]);
        write_definition(&path, &definition)?;
        let bytes = fs::read(&path)?;
        assert!(BatchRun::open_plan(&path).is_err());
        assert_eq!(fs::read(&path)?, bytes);
    }
    let mut plan = original;
    let target = TorrentFile {
        info_hash: "1".repeat(40),
        index: 0,
        path: "regions-usa.bin".into(),
        size: 3,
    };
    let companion = TorrentFile {
        index: 1,
        path: "regions-europe.bin".into(),
        ..target.clone()
    };
    plan.sets_mut()[0].roms[0].source = Some(ProviderLocator::BitTorrent(target.clone()));
    let excluded = &mut plan.sets_mut()[1].roms[0];
    excluded.skipped = true;
    excluded.source = None;
    excluded.evidence = None;
    plan.set_torrent_piece_review(vec![target], vec![companion])?;
    plan.upgrade();
    plan.validate()?;
    let definition = ReviewedPlan::Batch(vec![BatchPlan {
        plan: plan.clone(),
        region: Some("USA".into()),
    }]);
    write_definition(&path, &definition)?;
    let bytes = fs::read(&path)?;
    assert!(
        BatchRun::open_plan(&path).is_err(),
        "a legacy or deliberate skip cannot survive as a companion"
    );
    assert_eq!(fs::read(&path)?, bytes);

    plan.sets_mut()[1].roms[0].region_excluded = true;
    assert!(
        plan.validate().is_err(),
        "a legacy plan cannot assert the new marker"
    );
    plan.upgrade();
    plan.validate()?;
    let definition = ReviewedPlan::Batch(vec![BatchPlan {
        plan: plan.clone(),
        region: Some("USA".into()),
    }]);
    write_definition(&path, &definition)?;
    let bytes = fs::read(&path)?;
    let run = BatchRun::open_plan(&path)?;
    assert_eq!(run.definition, definition);
    assert_eq!(fs::read(&path)?, bytes);

    plan.sets_mut()[1].roms[0].skipped = false;
    assert!(
        plan.validate().is_err(),
        "a region-excluded row cannot become output"
    );
    Ok(())
}

#[test]
fn conflicting_outputs_fail_before_visible_destination_creation() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let first = catalog("one")?.plan;
    let mut second = catalog("two")?.plan;
    let rom = &mut second.sets_mut()[0].roms[0];
    rom.name = first.sets()[0].roms[0].name.clone();
    rom.hashes.md5 = Some("d16fb36f0911f878998c136191af705e".into());
    let mut run = BatchRun::from_definition(
        ReviewedPlan::Batch(vec![
            BatchPlan {
                plan: first,
                region: None,
            },
            BatchPlan {
                plan: second,
                region: None,
            },
        ]),
        None,
    )?;
    let destination = root.path().join("must-not-exist");
    assert!(
        run.approve_download_destination(&destination, &preferences())
            .is_err()
    );
    assert!(!destination.exists());
    assert!(run.saved_plan_sha256().is_none());
    Ok(())
}

#[test]
fn approved_region_round_trip_keeps_frozen_torrent_review_and_scope() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let mut first = catalog("one")?.plan;
    let target = TorrentFile {
        info_hash: "2".repeat(40),
        index: 0,
        path: "one-usa.bin".into(),
        size: 3,
    };
    first.sets_mut()[0].roms[0].source = Some(ProviderLocator::BitTorrent(target.clone()));
    first.set_torrent_piece_review(vec![target.clone()], Vec::new())?;
    first.upgrade();
    let mut batch = BatchSession::new();
    let ids = batch.add_sessions(vec![
        Session::new(first, None),
        catalog("two")?,
        catalog("three")?,
    ])?;
    let usa = batch
        .catalog(ids[0])
        .unwrap()
        .session()
        .regions()
        .iter()
        .copied()
        .find(|region| region.label() == "USA")
        .unwrap();
    batch.set_region(ids[0], Some(usa))?;
    let mut preferences = preferences();
    preferences.set_enabled(SourceId::BitTorrentMagnet, true);
    let mut run = batch.prepare_run(&preferences)?;
    assert_eq!((run.estimate()?.selected, run.estimate()?.skipped), (5, 1));
    let workspace = root.path().join("workspace");
    run.approve_workspace(&workspace, &preferences)?;
    let (reopened, _) = BatchRun::open_workspace(&workspace)?;
    assert_eq!(reopened.definition, run.definition);
    assert_eq!(reopened.saved_plan_sha256(), run.saved_plan_sha256());
    let view = reopened.view()?;
    assert_eq!(view.catalogs()[0].region, Some("USA"));
    assert_eq!(view.catalogs()[0].plan.torrent_piece_targets(), [target]);
    assert!(view.row(2).unwrap().rom.skipped);
    assert!(view.row(2).unwrap().rom.source.is_none());
    Ok(())
}

#[test]
fn remaining_source_draft_preserves_the_completed_workspace_and_downloads_only_new_work()
-> io::Result<()> {
    use crate::directory::DirectoryAnchor;
    use crate::internet_archive::{ItemListing, ListedFile};
    use crate::transfer;

    let root = tempfile::tempdir()?;
    let preferences =
        SourcePreferences::from_internet_archive_items(true, vec!["owned-fixture".into()])?;
    let make = |name: &str, selected: bool| -> io::Result<Session> {
        let dat = format!(
            "<datafile><header><name>{name}</name></header><game name='Fixture (USA)'><rom name='{name}.bin' size='3' md5='900150983cd24fb0d6963f7d28e17f72'/></game></datafile>"
        );
        let mut plan = Plan::from_dat(dat.as_bytes())?;
        if selected {
            plan.sets_mut()[0].roms[0].source = Some(ProviderLocator::InternetArchive {
                item_id: "owned-fixture".into(),
                file_path: format!("{name}.bin"),
                file_size: Some(3),
                file_md5: Some("900150983cd24fb0d6963f7d28e17f72".into()),
            });
            plan.upgrade();
        }
        Ok(Session::new(plan, None))
    };
    let mut batch = BatchSession::new();
    let ids = batch.add_sessions(vec![make("first", true)?, make("second", false)?])?;
    let mut old = batch.prepare_run(&preferences)?;
    let old_destination = root.path().join("original");
    let (old_workspace, old_saved) =
        old.approve_download_destination(&old_destination, &preferences)?;
    let seed = |run: &BatchRun, workspace: &Path, ordinal: usize| -> io::Result<()> {
        fs::write(
            workspace.join("reviewed-plan.sha256"),
            run.reviewed_fingerprint()?,
        )?;
        let cache = workspace.join("downloads");
        fs::create_dir_all(&cache)?;
        let anchor = DirectoryAnchor::open(&cache)?;
        transfer::cache_fixture(run.reviewed_source(ordinal)?, &anchor, b"abc")
    };
    seed(&old, &old_workspace, 1)?;
    old.download(
        &old_destination,
        &preferences,
        &AtomicBool::new(false),
        &mut io::sink(),
    )?;
    let old_plan_bytes = fs::read(&old_saved)?;
    let old_status = old.workspace_status(&old_destination)?;
    assert_eq!(
        old_status
            .rows
            .iter()
            .map(|row| row.outcome)
            .collect::<Vec<_>>(),
        [RowOutcome::Verified, RowOutcome::Unresolved]
    );
    let old_handoff = old.verified_handoff(&old_destination)?;
    assert_eq!(
        (old_handoff.verified_rows, old_handoff.remaining_rows),
        (1, 1)
    );
    let old_output = old_handoff
        .folder
        .join(download::run_relative(&old.view()?.row(1).unwrap()).unwrap());
    assert_eq!(fs::read(&old_output)?, b"abc");

    // Reopening takes the same public path as Activity, rather than trusting a
    // caller's retained receipt or replacing the existing reviewed definition.
    let (reopened, _) = BatchRun::open_workspace(&old_destination)?;
    let mut remaining = reopened.remaining_sources_draft()?;
    assert_eq!(reopened.remaining_source_count()?, 1);
    assert_eq!(
        remaining
            .catalogs()
            .iter()
            .map(|catalog| catalog.id())
            .collect::<Vec<_>>(),
        ids
    );
    assert!(
        remaining.catalogs()[0]
            .session()
            .review_rows()
            .next()
            .unwrap()
            .skipped
    );
    assert!(
        !remaining.catalogs()[1]
            .session()
            .review_rows()
            .next()
            .unwrap()
            .skipped
    );

    let (token, mut next_catalog) = remaining.begin_catalog_work(ids[1])?;
    next_catalog.search_with(&preferences, &mut io::sink(), |item| {
        Ok(ItemListing {
            item_id: item.into(),
            files: vec![ListedFile {
                path: "second.bin".into(),
                size: Some(3),
                md5: Some("900150983cd24fb0d6963f7d28e17f72".into()),
                sha1: None,
                crc32: None,
            }],
        })
    })?;
    assert!(remaining.complete_catalog_work(token, next_catalog)?);
    let mut next = remaining.prepare_run(&preferences)?;
    assert_eq!(next.estimate()?.selected, 1);
    next.check_download_destination(&old_destination, &preferences)?;
    assert_eq!(fs::read(&old_saved)?, old_plan_bytes);

    let next_destination = old_destination.clone();
    let (next_workspace, _) = next.approve_download_destination(&next_destination, &preferences)?;
    assert_ne!(next_workspace, old_workspace);
    seed(&next, &next_workspace, 2)?;
    let mut transferred = Vec::new();
    next.download_observed(
        &next_destination,
        &preferences,
        DownloadSelection::All,
        &AtomicBool::new(false),
        DownloadReporter {
            storage_readers: None,
            output: &mut io::sink(),
            on_torrent_completed: None,
            on_progress: Some(&mut |event| {
                if let crate::application::DownloadProgress::RowStarted {
                    row,
                    source: Some(_),
                    ..
                } = event
                {
                    transferred.push(row);
                }
            }),
        },
    )?;
    assert_eq!(transferred, [2]);
    let status = next.workspace_status(&next_destination)?;
    assert_eq!(
        status
            .rows
            .iter()
            .map(|row| row.outcome)
            .collect::<Vec<_>>(),
        [RowOutcome::Skipped, RowOutcome::Verified]
    );
    assert_eq!(
        status.rows[1].origin,
        Some(BatchRowId {
            catalog: ids[1],
            row: 0
        })
    );
    assert_eq!(old.workspace_status(&old_destination)?, old_status);
    assert_eq!(old.verified_handoff(&old_destination)?, old_handoff);
    assert_eq!(fs::read(&old_saved)?, old_plan_bytes);
    assert_eq!(fs::read(&old_output)?, b"abc");
    Ok(())
}

#[test]
fn remaining_source_draft_keeps_new_choices_but_rejects_changed_prior_scope() -> io::Result<()> {
    let (mut batch, ids) = draft()?;
    let (token, mut second) = batch.begin_catalog_work(ids[1])?;
    for rom in second
        .plan
        .sets_mut()
        .iter_mut()
        .flat_map(|set| &mut set.roms)
    {
        rom.source = None;
    }
    second = Session::new(second.plan, None);
    assert!(batch.complete_catalog_work(token, second)?);
    let run = batch.prepare_run(&preferences())?;
    let original = run.definition.clone();

    let (token, mut second) = batch.begin_catalog_work(ids[1])?;
    let choice = catalog("two")?.plan.sets()[0].roms[0].source.clone();
    second.plan.sets_mut()[0].roms[0].source = choice.clone();
    second.checked_sources.record_search_check(0, Ok(()));
    second.mark_selection_changed()?;
    assert!(batch.complete_catalog_work(token, second)?);
    let continued = run.remaining_sources_draft_from(&batch)?;
    assert_eq!(
        continued.catalogs()[1].session().plan.sets()[0].roms[0].source,
        choice
    );
    assert_eq!(
        continued.catalogs()[1]
            .session()
            .source_readiness(&preferences())
            .ready,
        1
    );
    assert!(
        continued.catalogs()[0]
            .session()
            .review_rows()
            .all(|row| row.skipped)
    );
    assert_eq!(run.definition, original);

    let (token, mut first) = batch.begin_catalog_work(ids[0])?;
    first.plan.sets_mut()[0].roms[0].size = Some(4);
    assert!(batch.complete_catalog_work(token, first)?);
    assert!(run.remaining_sources_draft_from(&batch).is_err());
    let (token, mut first) = batch.begin_catalog_work(ids[0])?;
    first.plan.sets_mut()[0].roms[0].size = Some(3);
    first.plan.sets_mut()[0].roms[0].source = None;
    assert!(batch.complete_catalog_work(token, first)?);
    assert!(run.remaining_sources_draft_from(&batch).is_err());

    let mut wrong_order = BatchSession::new();
    wrong_order.add_sessions(vec![catalog("two")?, catalog("one")?, catalog("three")?])?;
    assert!(run.remaining_sources_draft_from(&wrong_order).is_err());
    let mut changed_region = BatchSession::from_definition(original.clone(), None)?;
    let region = changed_region.catalogs()[1].session().regions()[0];
    changed_region.set_region(ids[1], Some(region))?;
    assert!(run.remaining_sources_draft_from(&changed_region).is_err());
    assert_eq!(run.definition, original);
    Ok(())
}

#[test]
fn remaining_sources_preserve_region_skips_and_never_inherit_torrent_approval() -> io::Result<()> {
    let mut selected = catalog("torrent")?;
    let target = TorrentFile {
        info_hash: "a".repeat(40),
        index: 0,
        path: "first.zip".into(),
        size: 3,
    };
    selected.plan.sets_mut()[0].roms[0].source = Some(ProviderLocator::BitTorrent(target.clone()));
    selected.plan.sets_mut()[1].roms[0].source = None;
    selected.plan.set_torrent_piece_review(
        vec![target.clone()],
        vec![TorrentFile {
            index: 1,
            path: "neighbor.zip".into(),
            ..target
        }],
    )?;
    selected.plan.upgrade();
    let mut batch = BatchSession::new();
    batch.add_session(Session::new(selected.plan, None))?;
    let mut preferences = preferences();
    preferences.set_enabled(SourceId::BitTorrentMagnet, true);
    let run = batch.prepare_run(&preferences)?;
    let remaining = run.remaining_sources_draft()?;
    assert_eq!(run.remaining_source_count()?, 1);
    let session = remaining.catalogs()[0].session();
    assert!(session.plan.sets()[0].roms[0].skipped);
    assert!(session.plan.torrent_piece_targets().is_empty());
    assert!(session.plan.torrent_piece_companions().is_empty());
    assert!(!session.plan.sets()[1].roms[0].skipped);
    assert!(!session.can_start_download());

    let mut constrained = catalog("region")?;
    constrained.plan.sets_mut()[0].roms[0].source = None;
    constrained.plan.sets_mut()[1].roms[0].source = None;
    let usa = constrained
        .regions()
        .iter()
        .copied()
        .find(|region| region.label() == "USA")
        .unwrap();
    constrained.set_region(Some(usa))?;
    let id = batch.add_session(constrained)?;
    let frozen = batch.snapshot()?.into_catalogs();
    let run = BatchRun::from_definition(ReviewedPlan::Batch(frozen), None)?;
    let continued = run.remaining_sources_draft()?;
    let session = continued.catalog(id).unwrap().session();
    assert_eq!(session.region(), Some(usa));
    assert_eq!(session.review_rows().count(), 1);
    assert!(session.effective_plan().sets()[1].roms[0].skipped);
    Ok(())
}
