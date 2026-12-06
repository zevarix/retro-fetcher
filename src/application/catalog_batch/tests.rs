use super::*;
use std::collections::HashSet;
use std::io::Cursor;

use crate::plan::{MAX_METADATA_BYTES, MAX_PLAN_RECORDS, Plan, ProviderLocator};

fn session(version: &str) -> io::Result<Session> {
    let xml = format!(
        r#"<datafile><header><name>Shared display name</name><version>{version}</version></header>
      <game name="Shared title (USA)"><rom name="sample.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/></game>
      <game name="Shared title (Europe)"><rom name="sample.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/></game></datafile>"#
    );
    let mut plan = Plan::from_dat(xml.as_bytes())?;
    plan.sets_mut()[0].roms[0].source = Some(ProviderLocator::InternetArchive {
        item_id: "owned-fixture".into(),
        file_path: format!("{version}/sample.bin"),
        file_size: Some(3),
        file_md5: Some("900150983cd24fb0d6963f7d28e17f72".into()),
    });
    Ok(Session::new(plan, None))
}

fn three_catalogs() -> io::Result<(BatchSession, Vec<CatalogId>)> {
    let mut batch = BatchSession::new();
    let ids = batch.add_sessions(vec![session("one")?, session("two")?, session("three")?])?;
    Ok((batch, ids))
}

#[test]
fn selecting_each_catalog_preserves_identity_review_and_combined_totals() -> io::Result<()> {
    let (mut batch, ids) = three_catalogs()?;
    let fingerprint = batch.snapshot()?.fingerprint().clone();
    let expected = BatchSummary {
        catalogs: 3,
        components: 6,
        with_sources: 3,
        without_sources: 3,
        needs_review: 3,
        skipped: 0,
        warnings: 0,
    };
    assert_eq!(batch.summary(), expected);
    for (id, version) in ids.iter().zip(["one", "two", "three"]) {
        batch.select(BatchSelection::Catalog(*id))?;
        let rows: Vec<_> = batch.review_rows(None).collect();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row.catalog == *id));
        assert_eq!(
            rows[0].id(),
            Some(BatchRowId {
                catalog: *id,
                row: 0
            })
        );
        assert_eq!(
            rows[0].row.file_path,
            Some(format!("{version}/sample.bin").as_str())
        );
        assert_eq!(
            batch.catalog(*id).unwrap().session().catalog_header().1,
            Some(version)
        );
        assert_eq!(batch.summary(), expected);
        assert_eq!(batch.snapshot()?.fingerprint(), &fingerprint);
    }
    batch.select(BatchSelection::All)?;
    assert_eq!(batch.review_rows(None).count(), 6);
    let first_rows: HashSet<_> = batch.review_rows(None).filter_map(|row| row.id()).collect();
    assert_eq!(
        first_rows.len(),
        6,
        "same names/local row indices must remain distinct"
    );
    Ok(())
}

#[test]
fn tray_admission_is_atomic_and_removal_preserves_other_catalogs() -> io::Result<()> {
    let mut batch = BatchSession::new();
    let first = batch.add_session(session("one")?)?;
    batch.select(BatchSelection::Catalog(first))?;
    for additions in [
        vec![session("one")?],
        vec![session("two")?, session("two")?],
    ] {
        assert_eq!(
            batch.add_sessions(additions).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(batch.catalogs().len(), 1);
        assert_eq!(batch.selection(), BatchSelection::Catalog(first));
    }
    let missing: CatalogId = "ab".repeat(32).parse()?;
    assert_eq!(
        batch
            .select(BatchSelection::Catalog(missing))
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(batch.selection(), BatchSelection::Catalog(first));
    let second = batch.add_session(session("two")?)?;
    let removed = batch.remove(first)?;
    assert_eq!(removed.catalog_header().1, Some("one"));
    assert_eq!(batch.selection(), BatchSelection::All);
    assert_eq!(
        batch
            .catalog(second)
            .unwrap()
            .session()
            .review_rows()
            .next()
            .unwrap()
            .file_path,
        Some("two/sample.bin")
    );
    assert!(batch.remove(first).is_err());
    Ok(())
}

#[test]
fn snapshots_freeze_scope_while_region_changes_remain_per_catalog() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let (mut batch, ids) = three_catalogs()?;
    let frozen = batch.snapshot()?;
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
    assert_eq!(batch.summary().components, 5);
    assert_eq!(batch.catalog(ids[0]).unwrap().session().region(), None);
    assert_ne!(batch.snapshot()?.fingerprint(), frozen.fingerprint());
    let frozen_path = directory.path().join("frozen.json");
    frozen.export_plan(&frozen_path)?;
    let old = BatchSession::open_plan(&frozen_path)?;
    assert_eq!(old.summary().components, 6);
    assert_eq!(old.snapshot()?.fingerprint(), frozen.fingerprint());
    assert_eq!(
        hex::encode(Sha256::digest(std::fs::read(frozen_path)?)),
        frozen.fingerprint().as_str()
    );
    batch.remove(ids[2])?;
    assert_eq!(frozen.catalog_count(), 3);
    assert_eq!(batch.catalogs().len(), 2);
    Ok(())
}

#[test]
fn portable_batch_round_trip_retains_catalogs_regions_and_review_without_approval() -> io::Result<()>
{
    let directory = tempfile::tempdir()?;
    let (mut batch, ids) = three_catalogs()?;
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
    batch.select(BatchSelection::Catalog(ids[2]))?;
    let path = directory.path().join("portable.json");
    batch.export_plan(&path)?;
    let reopened = BatchSession::open_plan(&path)?;
    assert_eq!(
        reopened
            .catalogs()
            .iter()
            .map(BatchCatalog::id)
            .collect::<Vec<_>>(),
        ids
    );
    assert_eq!(reopened.selection(), BatchSelection::All);
    assert_eq!(reopened.summary(), batch.summary());
    assert_eq!(
        reopened.snapshot()?.fingerprint(),
        batch.snapshot()?.fingerprint()
    );
    assert_eq!(
        reopened
            .catalog(ids[0])
            .unwrap()
            .session()
            .region()
            .map(Region::label),
        Some("USA")
    );
    for catalog in reopened.catalogs() {
        assert_eq!(catalog.session().saved_plan_sha256(), None);
        assert!(catalog.session().can_start_download());
        assert!(!catalog.session().can_download());
    }
    let text = std::fs::read_to_string(path)?;
    assert!(!text.contains(&directory.path().display().to_string()));
    Ok(())
}

#[test]
fn legacy_plan_import_and_export_preserve_existing_files() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("legacy.json");
    let mut original = session("legacy")?;
    original.save(&path)?;
    let expected_fingerprint = original.saved_plan_sha256().unwrap().to_owned();
    let reopened = BatchSession::open_plan(&path)?;
    assert_eq!(reopened.catalogs().len(), 1);
    assert_eq!(
        reopened.catalogs()[0].session().saved_plan_sha256(),
        Some(expected_fingerprint.as_str())
    );
    let sentinel = directory.path().join("existing.json");
    std::fs::write(&sentinel, b"keep existing bytes")?;
    assert_eq!(
        reopened.export_plan(&sentinel).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(std::fs::read(sentinel)?, b"keep existing bytes");
    let empty = directory.path().join("empty.json");
    assert!(BatchSession::new().export_plan(&empty).is_err());
    assert!(!empty.exists());
    Ok(())
}

#[test]
fn malformed_or_incompatible_batch_metadata_never_becomes_a_session() -> io::Result<()> {
    let (batch, _) = three_catalogs()?;
    let mut bytes = Vec::new();
    write_batch(
        batch
            .catalogs
            .iter()
            .map(|catalog| (&catalog.session.plan, None)),
        &mut bytes,
    )?;
    let valid: serde_json::Value = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    let mut cases = Vec::new();
    let mut changed = valid.clone();
    changed["schema_version"] = 999.into();
    cases.push(("future version", changed));
    let mut changed = valid.clone();
    changed["format"] = "unrelated".into();
    cases.push(("wrong format", changed));
    let mut changed = valid.clone();
    changed["catalogs"] = serde_json::json!([]);
    cases.push(("empty batch", changed));
    let mut changed = valid.clone();
    changed["catalogs"][1] = changed["catalogs"][0].clone();
    cases.push(("duplicate catalog", changed));
    let mut changed = valid.clone();
    changed["catalogs"][0]["region"] = "Unknown region".into();
    cases.push(("invalid region", changed));
    let mut changed = valid.clone();
    changed["catalogs"][0]["plan"]["catalog"]["sha256"] = "invalid".into();
    cases.push(("invalid identity", changed));
    let mut changed = valid.clone();
    changed["destination"] = "untrusted-path".into();
    cases.push(("machine-local field", changed));
    for (name, value) in cases {
        let bytes = serde_json::to_vec(&value).map_err(io::Error::other)?;
        assert!(
            BatchSession::read_plan(Cursor::new(bytes)).is_err(),
            "case: {name}"
        );
    }
    for (name, bytes) in [
        ("truncated", &bytes[..bytes.len() - 3]),
        ("trailing", [bytes.as_slice(), b"junk"].concat().as_slice()),
    ] {
        assert!(
            BatchSession::read_plan(Cursor::new(bytes)).is_err(),
            "case: {name}"
        );
    }
    Ok(())
}

#[test]
fn record_budget_applies_across_nested_catalogs_before_plan_allocation() -> io::Result<()> {
    let half = MAX_PLAN_RECORDS / 2;
    let entry = serde_json::json!({"plan":{"sets":[{"roms":vec![serde_json::Value::Null;half]}]}});
    let value = serde_json::json!({"format":"retro-fetcher-batch","schema_version":1,"catalogs":[entry.clone(),entry]});
    let bytes = serde_json::to_vec(&value).map_err(io::Error::other)?;
    let error = BatchSession::read_plan(Cursor::new(bytes))
        .err()
        .expect("aggregate budget rejects before invalid nested plans");
    assert!(
        error
            .to_string()
            .contains("Combined batch record limit exceeded"),
        "{error}"
    );
    let entry = serde_json::json!({"plan":{"sets":[]}});
    let value = serde_json::json!({"format":"retro-fetcher-batch","schema_version":1,"catalogs":vec![entry;MAX_CATALOGS+1]});
    let bytes = serde_json::to_vec(&value).map_err(io::Error::other)?;
    let error = BatchSession::read_plan(Cursor::new(bytes))
        .err()
        .expect("catalog budget must be enforced");
    assert!(error.to_string().contains("Too many catalogs"), "{error}");
    Ok(())
}

#[test]
fn warning_rows_do_not_get_component_ids_or_disappear_from_totals() -> io::Result<()> {
    let mut batch = BatchSession::new();
    let plan = Plan::from_dat(b"<datafile><game name=\"Empty set\"/></datafile>")?;
    batch.add_session(Session::new(plan, None))?;
    assert_eq!(batch.summary().components, 0);
    assert_eq!(batch.summary().warnings, 1);
    assert!(batch.review_rows(None).next().unwrap().id().is_none());
    Ok(())
}

#[test]
fn metadata_byte_admission_is_atomic_even_when_record_counts_are_small() -> io::Result<()> {
    let mut batch = BatchSession::new();
    let original = batch.add_session(session("original")?)?;
    batch.select(BatchSelection::Catalog(original))?;
    let before = batch.snapshot()?.fingerprint().clone();
    let mut additions = Vec::new();
    for version in ["large-one", "large-two"] {
        let header = "x".repeat(crate::plan::MAX_METADATA_BYTES / 2);
        let xml = format!(
            "<datafile><header><name>{header}</name><version>{version}</version></header><game name=\"Owned empty set\"/></datafile>"
        );
        assert!(xml.len() < crate::plan::MAX_METADATA_BYTES);
        additions.push(Session::new(Plan::from_dat(xml.as_bytes())?, None));
    }
    let error = batch.add_sessions(additions).unwrap_err();
    assert!(error.to_string().contains("64 MiB"), "{error}");
    assert_eq!(batch.catalogs().len(), 1);
    assert_eq!(batch.selection(), BatchSelection::Catalog(original));
    assert_eq!(batch.snapshot()?.fingerprint(), &before);
    Ok(())
}

fn source_path_mut(session: &mut Session) -> &mut String {
    let Some(ProviderLocator::InternetArchive { file_path, .. }) =
        &mut session.plan.sets_mut()[0].roms[0].source
    else {
        panic!("fixture must have an Internet Archive locator");
    };
    file_path
}

fn source_path(batch: &BatchSession, id: CatalogId) -> Option<&str> {
    batch
        .catalog(id)
        .unwrap()
        .session()
        .review_rows()
        .next()
        .unwrap()
        .file_path
}

#[test]
fn current_work_returns_to_its_catalog_independently_of_the_visible_view() -> io::Result<()> {
    let (mut batch, ids) = three_catalogs()?;
    let before = batch.snapshot()?;
    let (token, mut worker) = batch.begin_catalog_work(ids[0])?;
    let (other_token, other_worker) = batch.begin_catalog_work(ids[1])?;
    assert_eq!(token.catalog(), ids[0]);
    *source_path_mut(&mut worker) = "current/sample.bin".into();
    batch.select(BatchSelection::Catalog(ids[2]))?;
    assert!(batch.is_current_work(&token));
    assert_eq!(batch.snapshot()?.fingerprint(), before.fingerprint());
    assert_eq!(source_path(&batch, ids[0]), Some("one/sample.bin"));

    let replay = token.clone();
    assert!(batch.complete_catalog_work(token, worker)?);
    assert!(!batch.is_current_work(&replay));
    assert!(batch.is_current_work(&other_token));
    assert_eq!(batch.selection(), BatchSelection::Catalog(ids[2]));
    assert_eq!(source_path(&batch, ids[0]), Some("current/sample.bin"));
    assert_eq!(source_path(&batch, ids[1]), Some("two/sample.bin"));
    assert_eq!(source_path(&batch, ids[2]), Some("three/sample.bin"));
    assert!(!batch.complete_catalog_work(replay, session("one")?)?);
    assert_eq!(source_path(&batch, ids[0]), Some("current/sample.bin"));
    assert!(batch.complete_catalog_work(other_token, other_worker)?);
    Ok(())
}

#[test]
fn newer_catalog_operation_rejects_the_earlier_return_and_progress() -> io::Result<()> {
    let (mut batch, ids) = three_catalogs()?;
    let before = batch.snapshot()?;
    let (old_token, mut old_worker) = batch.begin_catalog_work(ids[0])?;
    let (new_token, mut new_worker) = batch.begin_catalog_work(ids[0])?;
    *source_path_mut(&mut old_worker) = "old/sample.bin".into();
    *source_path_mut(&mut new_worker) = "new/sample.bin".into();
    assert!(!batch.is_current_work(&old_token));
    assert!(batch.is_current_work(&new_token));
    assert!(!batch.complete_catalog_work(old_token, old_worker)?);
    assert_eq!(batch.snapshot()?.fingerprint(), before.fingerprint());
    assert!(batch.complete_catalog_work(new_token, new_worker)?);
    assert_eq!(source_path(&batch, ids[0]), Some("new/sample.bin"));
    Ok(())
}

#[test]
fn removing_and_readding_the_exact_dat_cannot_resurrect_old_work() -> io::Result<()> {
    let (mut batch, ids) = three_catalogs()?;
    batch.select(BatchSelection::Catalog(ids[0]))?;
    let (old_token, mut old_worker) = batch.begin_catalog_work(ids[0])?;
    *source_path_mut(&mut old_worker) = "obsolete/sample.bin".into();
    let removed = batch.remove(ids[0])?;
    assert!(!batch.is_current_work(&old_token));
    assert_eq!(batch.selection(), BatchSelection::All);
    assert_eq!(batch.add_session(removed)?, ids[0]);
    let (new_token, mut new_worker) = batch.begin_catalog_work(ids[0])?;
    assert!(!batch.is_current_work(&old_token));
    assert!(!batch.complete_catalog_work(old_token, old_worker)?);
    assert_eq!(source_path(&batch, ids[0]), Some("one/sample.bin"));
    assert_eq!(source_path(&batch, ids[1]), Some("two/sample.bin"));
    assert!(batch.is_current_work(&new_token));
    *source_path_mut(&mut new_worker) = "replacement/sample.bin".into();
    assert!(batch.complete_catalog_work(new_token, new_worker)?);
    assert_eq!(source_path(&batch, ids[0]), Some("replacement/sample.bin"));
    Ok(())
}

#[test]
fn identical_catalogs_in_separate_drafts_do_not_share_operation_tokens() -> io::Result<()> {
    let mut first = BatchSession::new();
    let mut second = BatchSession::new();
    let id = first.add_session(session("one")?)?;
    assert_eq!(second.add_session(session("one")?)?, id);
    let (first_token, mut first_worker) = first.begin_catalog_work(id)?;
    let (second_token, second_worker) = second.begin_catalog_work(id)?;
    *source_path_mut(&mut first_worker) = "first-draft/sample.bin".into();
    assert!(!second.is_current_work(&first_token));
    assert!(!second.complete_catalog_work(first_token.clone(), first_worker.worker_copy())?);
    assert!(first.is_current_work(&first_token));
    assert!(second.is_current_work(&second_token));
    assert_eq!(source_path(&second, id), Some("one/sample.bin"));
    assert!(first.complete_catalog_work(first_token, first_worker)?);
    assert!(second.complete_catalog_work(second_token, second_worker)?);
    assert_eq!(source_path(&first, id), Some("first-draft/sample.bin"));
    assert_eq!(source_path(&second, id), Some("one/sample.bin"));
    Ok(())
}

#[test]
fn only_successful_catalog_edits_invalidate_that_catalogs_operation() -> io::Result<()> {
    let (mut batch, ids) = three_catalogs()?;
    let before = batch.snapshot()?;
    let (token, worker) = batch.begin_catalog_work(ids[0])?;
    let (other_token, other_worker) = batch.begin_catalog_work(ids[1])?;
    let foreign = Session::new(
        Plan::from_dat(b"<datafile><game name=\"Owned game (Japan)\"/></datafile>")?,
        None,
    );
    let japan = foreign.regions()[0];
    assert_eq!(
        batch.set_region(ids[0], Some(japan)).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
    assert!(batch.add_session(session("one")?).is_err());
    batch.set_region(ids[0], None)?;
    assert!(batch.is_current_work(&token));
    assert!(batch.is_current_work(&other_token));
    assert_eq!(batch.snapshot()?.fingerprint(), before.fingerprint());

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
    assert!(!batch.is_current_work(&token));
    assert!(batch.is_current_work(&other_token));
    assert!(!batch.complete_catalog_work(token, worker)?);
    assert_eq!(batch.catalog(ids[0]).unwrap().session().region(), Some(usa));
    assert!(batch.complete_catalog_work(other_token, other_worker)?);
    assert_eq!(batch.summary().components, 5);
    Ok(())
}

#[test]
fn invalid_current_returns_preserve_the_draft_and_keep_its_token_usable() -> io::Result<()> {
    let (mut batch, ids) = three_catalogs()?;
    batch.select(BatchSelection::Catalog(ids[1]))?;
    let before = batch.snapshot()?;
    let (token, worker) = batch.begin_catalog_work(ids[0])?;
    let error = batch
        .complete_catalog_work(token.clone(), session("different-dat")?)
        .unwrap_err();
    assert!(error.to_string().contains("different catalog"), "{error}");
    assert!(batch.is_current_work(&token));
    assert_eq!(batch.snapshot()?.fingerprint(), before.fingerprint());

    let mut invalid = worker.worker_copy();
    *source_path_mut(&mut invalid) = "../escape.bin".into();
    assert!(batch.complete_catalog_work(token.clone(), invalid).is_err());
    assert!(batch.is_current_work(&token));
    assert_eq!(batch.snapshot()?.fingerprint(), before.fingerprint());
    assert_eq!(batch.selection(), BatchSelection::Catalog(ids[1]));
    assert!(batch.complete_catalog_work(token, worker)?);
    Ok(())
}

#[test]
fn a_returned_candidate_must_fit_the_combined_metadata_budget() -> io::Result<()> {
    let mut batch = BatchSession::new();
    let first = batch.add_session(session("small")?)?;
    let mut large = session("large")?;
    *source_path_mut(&mut large) = "x".repeat(MAX_METADATA_BYTES / 2);
    let second = batch.add_session(large)?;
    batch.select(BatchSelection::Catalog(second))?;
    let (token, mut worker) = batch.begin_catalog_work(first)?;
    *source_path_mut(&mut worker) = "y".repeat(MAX_METADATA_BYTES / 2);
    let error = batch
        .complete_catalog_work(token.clone(), worker)
        .unwrap_err();
    assert!(error.to_string().contains("64 MiB"), "{error}");
    assert!(batch.is_current_work(&token));
    assert_eq!(batch.catalogs().len(), 2);
    assert_eq!(batch.selection(), BatchSelection::Catalog(second));
    assert_eq!(source_path(&batch, first), Some("small/sample.bin"));
    assert_eq!(
        source_path(&batch, second).unwrap().len(),
        MAX_METADATA_BYTES / 2
    );
    assert!(batch.complete_catalog_work(token, session("small")?)?);
    Ok(())
}

#[test]
fn checkout_retains_saved_review_and_regional_state_without_taking_the_draft() -> io::Result<()> {
    use crate::discover_command::SearchNote;
    use crate::source_suggestions::{ItemAvailability, ItemSuggestion, ItemSuggestions};
    use crate::sources::SourceReview;

    let directory = tempfile::tempdir()?;
    let mut original = session("saved")?;
    original.save(&directory.path().join("saved.json"))?;
    let saved_fingerprint = original.saved_plan_sha256().unwrap().to_owned();
    let usa = original
        .regions()
        .iter()
        .copied()
        .find(|region| region.label() == "USA")
        .unwrap();
    original.set_region(Some(usa))?;
    original
        .checked_sources
        .record_search_check(0, Err(SourceReview::Unavailable));
    original
        .evidence
        .push(SearchNote::Unchecked("Fixture remains unchecked"));
    original.last_items.push("owned-fixture".into());
    original.suggestions = Some(ItemSuggestions {
        catalog_terms: vec!["shared".into()],
        searchable_rows: 1,
        sampled_rows: 1,
        items: vec![ItemSuggestion {
            item_id: "suggested-fixture".into(),
            title: Some("Fixture suggestion".into()),
            collections: Vec::new(),
            matching_terms: vec!["shared".into()],
            system_collection: None,
            availability: ItemAvailability::Unavailable("Fixture requires review".into()),
        }],
    });
    let mut batch = BatchSession::new();
    let id = batch.add_session(original)?;
    let before = batch.snapshot()?;
    let (token, mut worker) = batch.begin_catalog_work(id)?;
    let visible = batch.catalog(id).unwrap().session();
    assert_eq!(worker.region(), Some(usa));
    assert_eq!(worker.saved_sources, visible.saved_sources);
    assert_eq!(worker.saved_source_ids, visible.saved_source_ids);
    assert_eq!(
        worker.checked_sources.review(0),
        Some(Err(SourceReview::Unavailable))
    );
    assert!(matches!(
        worker.evidence[0],
        SearchNote::Unchecked("Fixture remains unchecked")
    ));
    assert_eq!(worker.last_items, ["owned-fixture"]);
    let suggestions = worker.item_suggestions().unwrap();
    assert_eq!(suggestions.catalog_terms, ["shared"]);
    assert_eq!(suggestions.items[0].item_id, "suggested-fixture");
    assert!(matches!(&suggestions.items[0].availability,
        ItemAvailability::Unavailable(reason) if reason == "Fixture requires review"));
    worker.suggestions.as_mut().unwrap().items.clear();
    assert_eq!(visible.item_suggestions().unwrap().items.len(), 1);
    worker.set_region(None)?;
    assert_eq!(worker.saved_plan_sha256(), Some(saved_fingerprint.as_str()));
    assert_eq!(visible.region(), Some(usa));
    assert_eq!(batch.snapshot()?.fingerprint(), before.fingerprint());
    assert!(batch.complete_catalog_work(token, worker)?);
    assert_eq!(batch.catalog(id).unwrap().session().region(), None);
    assert_eq!(batch.summary().components, 2);
    Ok(())
}

#[test]
fn revision_exhaustion_cannot_wrap_into_a_live_operation() -> io::Result<()> {
    let mut batch = BatchSession::new();
    let id = batch.add_session(session("one")?)?;
    let (token, worker) = batch.begin_catalog_work(id)?;
    let before = batch.snapshot()?;
    batch.next_revision = u64::MAX;
    assert!(batch.begin_catalog_work(id).is_err());
    assert!(batch.add_session(session("two")?).is_err());
    assert!(batch.complete_catalog_work(token.clone(), worker).is_err());
    assert!(batch.is_current_work(&token));
    assert_eq!(batch.snapshot()?.fingerprint(), before.fingerprint());
    Ok(())
}

#[test]
fn copying_a_standalone_session_preserves_saved_identity_and_region_review() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let mut original = session("standalone")?;
    original.save(&directory.path().join("saved.json"))?;
    let saved_fingerprint = original.saved_plan_sha256().unwrap().to_owned();
    let usa = original
        .regions()
        .iter()
        .copied()
        .find(|region| region.label() == "USA")
        .unwrap();
    original.set_region(Some(usa))?;
    original.checked_sources.record_search_check(0, Ok(()));
    let mut batch = BatchSession::new();
    let id = batch.add_session_copy(&original)?;
    let copied = batch.catalog(id).unwrap();
    assert!(copied.mirror_offer().is_none());
    assert_eq!(copied.session().region(), Some(usa));
    assert_eq!(copied.session().checked_sources.review(0), Some(Ok(())));
    let (token, mut worker) = batch.begin_catalog_work(id)?;
    worker.set_region(None)?;
    assert_eq!(worker.saved_plan_sha256(), Some(saved_fingerprint.as_str()));
    assert!(batch.complete_catalog_work(token, worker)?);
    assert_eq!(original.region(), Some(usa));
    assert_eq!(original.saved_plan_sha256(), None);
    assert_eq!(original.checked_sources.review(0), Some(Ok(())));
    Ok(())
}

#[test]
fn a_rejected_session_copy_preserves_the_standalone_and_existing_batch() -> io::Result<()> {
    let large = |version| -> io::Result<Session> {
        let header = "x".repeat(MAX_METADATA_BYTES / 2);
        let xml = format!(
            "<datafile><header><name>{header}</name><version>{version}</version></header><game name=\"Owned empty set\"/></datafile>"
        );
        Ok(Session::new(Plan::from_dat(xml.as_bytes())?, None))
    };
    let directory = tempfile::tempdir()?;
    let mut original = large("standalone")?;
    original.save(&directory.path().join("saved.json"))?;
    let fingerprint = original.saved_plan_sha256().unwrap().to_owned();
    let mut batch = BatchSession::new();
    let existing = batch.add_session(large("existing")?)?;
    batch.select(BatchSelection::Catalog(existing))?;
    let before = batch.snapshot()?;
    let error = batch.add_session_copy(&original).unwrap_err();
    assert!(error.to_string().contains("64 MiB"), "{error}");
    assert_eq!(original.saved_plan_sha256(), Some(fingerprint.as_str()));
    assert_eq!(original.catalog_header().1, Some("standalone"));
    assert_eq!(batch.selection(), BatchSelection::Catalog(existing));
    assert_eq!(batch.snapshot()?.fingerprint(), before.fingerprint());
    Ok(())
}
