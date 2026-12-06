use super::*;
use crate::plan::ProviderLocator;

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
    let value = serde_json::json!({"format":BATCH_FORMAT,"schema_version":BATCH_VERSION,"catalogs":[entry.clone(),entry]});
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
    let value = serde_json::json!({"catalogs":vec![entry;MAX_CATALOGS+1]});
    let error = serde_json::from_value::<BatchRecordCheck>(value)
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
