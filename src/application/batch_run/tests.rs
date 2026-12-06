use super::*;
use crate::application::{BatchSelection, CatalogId, RowOutcome};
use crate::plan::Plan;
use crate::run_plan::BatchPlan;
use crate::sources::SourceId;
use crate::torrent::TorrentFile;
use std::fs;

fn preferences() -> SourcePreferences {
    SourcePreferences::with_enabled_sources(&[SourceId::InternetArchiveItems])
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
    assert_eq!(workspace, destination.join(".retro-fetcher"));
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
        plan,
        region: Some("USA".into()),
    }]);
    write_definition(&path, &definition)?;
    let bytes = fs::read(&path)?;
    assert!(
        BatchRun::open_plan(&path).is_err(),
        "excluded component cannot survive as a companion"
    );
    assert_eq!(fs::read(&path)?, bytes);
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
