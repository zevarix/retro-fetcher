use super::*;
use crate::application::{BatchSelection, BatchSession, CatalogId};
use crate::run_plan::MAX_CATALOGS;

fn dat(version: &str) -> String {
    format!(
        r#"<datafile><header><name>Owned catalog</name><version>{version}</version></header>
        <game name="Owned title (USA)"><rom name="owned.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/></game>
        <game name="Owned title (Europe)"><rom name="owned.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/></game>
        </datafile>"#
    )
}

fn selected_offer(xml: &str, provider: &str, version: &str) -> CatalogOffer {
    let mut row = raw_offer(xml.as_bytes());
    row["provider"] = provider.into();
    row["version"] = version.into();
    index(vec![row], CatalogIndexVersion::V2).offers.remove(0)
}

// These application-boundary fixtures use owned DAT bytes and internally
// consistent offers. The first test also exercises the actual feed download.
fn qualified(xml: &str, provider: &str, version: &str) -> VerifiedCatalog {
    let plan = Plan::from_dat(xml.as_bytes()).unwrap();
    let offer = selected_offer(xml, provider, version);
    assert_eq!(plan.catalog().sha256, offer.sha256());
    let counts = CatalogCounts {
        sets: plan.sets().len(),
        roms: plan.sets().iter().map(|set| set.roms.len()).sum(),
        unsupported_components: plan.sets().iter().map(|set| set.unsupported.len()).sum(),
    };
    VerifiedCatalog {
        plan,
        offer,
        counts,
    }
}

#[test]
fn verified_download_admits_the_exact_offer_and_preserves_its_distinct_dat_version() {
    let xml = dat("inside-dat-7");
    let selected = selected_offer(&xml, "owned_publisher", "feed-9");
    let (feed, worker) = server(vec![response(200, xml.as_bytes(), &[])]);
    let verified = feed
        .download(&selected, &AtomicBool::new(false), &mut |_| {})
        .unwrap();
    assert_eq!(
        worker.join().unwrap(),
        [format!("/v1/dat/{}", selected.sha256())]
    );
    let counts = verified.counts();
    let mut batch = BatchSession::new();
    let id = batch.add_verified_catalog(verified).unwrap();
    let admitted = batch.catalog(id).unwrap();
    assert_eq!(id.to_string(), selected.sha256());
    assert_eq!(admitted.mirror_offer(), Some(&selected));
    assert_eq!(admitted.session().catalog_header().1, Some("inside-dat-7"));
    assert_eq!(admitted.mirror_offer().unwrap().version(), "feed-9");
    assert_eq!(counts.sets, 2);
    assert_eq!(counts.roms, 2);
    assert_eq!(batch.summary().components, 2);
    assert_eq!(batch.selection(), BatchSelection::All);
    assert_eq!(admitted.session().saved_plan_sha256(), None);
    assert!(!admitted.session().can_download());
    assert!(
        admitted
            .session()
            .review_rows()
            .all(|row| row.provider.is_none())
    );
}

#[test]
fn partial_admission_keeps_successes_selection_workers_and_original_provenance() {
    let first = qualified(&dat("one"), "first_publisher", "feed-one");
    let first_offer = first.offer().clone();
    let mut batch = BatchSession::new();
    let first_id = batch.add_verified_catalog(first).unwrap();
    let usa = batch
        .catalog(first_id)
        .unwrap()
        .session()
        .regions()
        .iter()
        .copied()
        .find(|region| region.label() == "USA")
        .unwrap();
    batch.set_region(first_id, Some(usa)).unwrap();
    batch.select(BatchSelection::Catalog(first_id)).unwrap();
    let frozen = batch.snapshot().unwrap();
    let (token, mut worker) = batch.begin_catalog_work(first_id).unwrap();
    let results: Vec<_> = [
        qualified(&dat("two"), "second_publisher", "feed-two"),
        qualified(
            &dat("one"),
            "another_publisher_of_same_bytes",
            "other-feed-version",
        ),
        qualified(&dat("three"), "third_publisher", "feed-three"),
    ]
    .into_iter()
    .map(|catalog| batch.add_verified_catalog(catalog))
    .collect();
    assert!(results[0].is_ok());
    assert_eq!(
        results[1].as_ref().unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    let third = *results[2].as_ref().unwrap();
    assert_eq!(batch.catalogs().len(), 3);
    assert_eq!(batch.selection(), BatchSelection::Catalog(first_id));
    assert_eq!(frozen.catalog_count(), 1);
    assert!(batch.is_current_work(&token));
    assert_eq!(
        batch.catalog(first_id).unwrap().mirror_offer(),
        Some(&first_offer)
    );
    assert_eq!(
        batch.catalog(first_id).unwrap().session().region(),
        Some(usa)
    );
    batch.select(BatchSelection::Catalog(third)).unwrap();
    worker.set_region(None).unwrap();
    assert!(batch.complete_catalog_work(token, worker).unwrap());
    assert_eq!(batch.selection(), BatchSelection::Catalog(third));
    assert_eq!(
        batch.catalog(first_id).unwrap().mirror_offer(),
        Some(&first_offer)
    );
    assert_eq!(batch.catalog(first_id).unwrap().session().region(), None);
}

#[test]
fn a_full_batch_rejects_another_verified_catalog_without_changing_review() {
    let mut batch = BatchSession::new();
    let mut ids = Vec::new();
    for number in 0..MAX_CATALOGS {
        ids.push(
            batch
                .add_verified_catalog(qualified(&dat(&number.to_string()), "publisher", "feed"))
                .unwrap(),
        );
    }
    batch.select(BatchSelection::Catalog(ids[1])).unwrap();
    let before = batch.snapshot().unwrap();
    let (token, worker) = batch.begin_catalog_work(ids[0]).unwrap();
    let error = batch
        .add_verified_catalog(qualified(&dat("over-limit"), "publisher", "feed"))
        .unwrap_err();
    assert!(
        error.to_string().contains("at most 256 catalogs"),
        "{error}"
    );
    assert_eq!(
        batch.snapshot().unwrap().fingerprint(),
        before.fingerprint()
    );
    assert_eq!(batch.selection(), BatchSelection::Catalog(ids[1]));
    assert!(batch.is_current_work(&token));
    assert!(batch.complete_catalog_work(token, worker).unwrap());
}

#[test]
fn verified_catalog_admission_enforces_the_combined_record_budget() {
    let mut batch = BatchSession::new();
    let first = batch
        .add_verified_catalog(qualified(&dat("existing"), "publisher", "feed"))
        .unwrap();
    let before = batch.snapshot().unwrap();
    let (token, worker) = batch.begin_catalog_work(first).unwrap();
    let games = (0..MAX_PLAN_RECORDS)
        .map(|index| format!("<game name=\"Owned empty set {index}\"/>"))
        .collect::<String>();
    let xml = format!("<datafile>{games}</datafile>");
    assert!(xml.len() < MAX_METADATA_BYTES);
    let catalog = qualified(&xml, "publisher", "record-boundary");
    assert_eq!(catalog.counts().sets, MAX_PLAN_RECORDS);
    let error = batch.add_verified_catalog(catalog).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Combined batch record limit exceeded"),
        "{error}"
    );
    assert_eq!(
        batch.snapshot().unwrap().fingerprint(),
        before.fingerprint()
    );
    assert!(batch.is_current_work(&token));
    assert!(batch.complete_catalog_work(token, worker).unwrap());
}

#[test]
fn verified_catalog_admission_enforces_the_combined_metadata_byte_budget() {
    let large = |version| {
        let header = "x".repeat(MAX_METADATA_BYTES / 2);
        let xml = format!(
            "<datafile><header><name>{header}</name><version>{version}</version></header><game name=\"Owned empty set\"/></datafile>"
        );
        qualified(&xml, "publisher", version)
    };
    let mut batch = BatchSession::new();
    let first = batch.add_verified_catalog(large("one")).unwrap();
    batch.select(BatchSelection::Catalog(first)).unwrap();
    let before = batch.snapshot().unwrap();
    let error = batch.add_verified_catalog(large("two")).unwrap_err();
    assert!(error.to_string().contains("64 MiB"), "{error}");
    assert_eq!(batch.catalogs().len(), 1);
    assert_eq!(batch.selection(), BatchSelection::Catalog(first));
    assert_eq!(
        batch
            .catalog(first)
            .unwrap()
            .mirror_offer()
            .unwrap()
            .version(),
        "one"
    );
    assert_eq!(
        batch.snapshot().unwrap().fingerprint(),
        before.fingerprint()
    );
}

#[test]
fn an_inconsistent_verified_identity_cannot_change_the_existing_draft() {
    let mut batch = BatchSession::new();
    let first = batch
        .add_verified_catalog(qualified(&dat("existing"), "publisher", "feed"))
        .unwrap();
    batch.select(BatchSelection::Catalog(first)).unwrap();
    let before = batch.snapshot().unwrap();
    let (token, worker) = batch.begin_catalog_work(first).unwrap();
    let mut inconsistent = qualified(&dat("pinned"), "publisher", "feed");
    inconsistent.plan = Plan::from_dat(dat("different").as_bytes()).unwrap();
    let error = batch.add_verified_catalog(inconsistent).unwrap_err();
    assert!(error.to_string().contains("pinned DAT identity"), "{error}");
    assert_eq!(
        batch.snapshot().unwrap().fingerprint(),
        before.fingerprint()
    );
    assert_eq!(batch.selection(), BatchSelection::Catalog(first));
    assert!(batch.is_current_work(&token));
    assert!(batch.complete_catalog_work(token, worker).unwrap());
}

#[test]
fn local_and_portable_routes_keep_v1_without_claiming_mirror_provenance() {
    let directory = tempfile::tempdir().unwrap();
    let local = directory.path().join("local.dat");
    std::fs::write(&local, dat("local")).unwrap();
    let mut batch = BatchSession::new();
    let local_id = batch.add_dat(&local).unwrap();
    assert!(batch.catalog(local_id).unwrap().mirror_offer().is_none());
    let mirror_id = batch
        .add_verified_catalog(qualified(&dat("mirror"), "publisher", "feed"))
        .unwrap();
    let path = directory.path().join("portable.json");
    batch.export_plan(&path).unwrap();
    let document: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(document["format"], "retro-fetcher-batch");
    assert_eq!(document["schema_version"], 1);
    for entry in document["catalogs"].as_array().unwrap() {
        let fields = entry.as_object().unwrap();
        assert_eq!(fields.len(), 2);
        assert!(fields.contains_key("plan") && fields.contains_key("region"));
    }
    let reopened = BatchSession::open_plan(&path).unwrap();
    let ids: Vec<CatalogId> = reopened
        .catalogs()
        .iter()
        .map(|catalog| catalog.id())
        .collect();
    assert_eq!(ids, [local_id, mirror_id]);
    assert!(
        reopened
            .catalogs()
            .iter()
            .all(|catalog| catalog.mirror_offer().is_none())
    );
    assert_eq!(
        reopened.snapshot().unwrap().fingerprint(),
        batch.snapshot().unwrap().fingerprint()
    );
}
