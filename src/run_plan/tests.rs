use super::*;
use std::io::Cursor;

fn catalog(version: &str) -> Plan {
    Plan::from_dat(
        format!(
            r#"<datafile><header><name>Same title</name><version>{version}</version></header>
            <game name="Same set (USA)">
                <rom name="same.bin" size="3" sha1="a9993e364706816aba3e25717850c26c9cd0d89d"/>
                <rom name="next.bin" size="3" sha1="a9993e364706816aba3e25717850c26c9cd0d89d"/>
            </game>
            <game name="Other set (Japan)">
                <rom name="same.bin" size="3" sha1="a9993e364706816aba3e25717850c26c9cd0d89d"/>
            </game></datafile>"#
        )
        .as_bytes(),
    )
    .unwrap()
}

#[test]
fn three_catalogs_preserve_original_rows_and_global_ordinals() -> io::Result<()> {
    let plans: Vec<_> = ["first", "middle", "last"]
        .into_iter()
        .map(|version| BatchPlan {
            plan: catalog(version),
            region: None,
        })
        .collect();
    let view = RunView::new(BorrowedPlan::Batch(&plans))?;
    assert!(view.is_batch());
    assert!(!view.is_empty());
    assert_eq!(view.kind(), PlanKind::Dat);
    assert_eq!(view.len(), 9);
    assert_eq!(view.catalogs().len(), 3);
    for (index, row) in view.rows().enumerate() {
        let catalog_index = index / 3;
        let local_row = index % 3;
        let local_set = usize::from(local_row == 2);
        assert_eq!(row.ordinal, index + 1);
        assert_eq!(row.origin.row, local_row);
        assert_eq!(
            row.origin.catalog,
            plans[catalog_index].plan.catalog().sha256.parse()?
        );
        assert_eq!(row.global_set_index, catalog_index * 2 + local_set);
        assert_eq!(row.local_set_index, local_set);
        assert!(std::ptr::eq(row.plan, &plans[catalog_index].plan));
        assert!(std::ptr::eq(
            row.set,
            &plans[catalog_index].plan.sets()[local_set],
        ));
    }
    assert!(view.row(0).is_none());
    assert!(view.row(10).is_none());
    assert_eq!(view.row(5).unwrap().origin.row, 1);
    Ok(())
}

#[test]
fn single_definition_preserves_legacy_bytes_and_exact_read_fingerprint() -> io::Result<()> {
    let original = catalog("legacy");
    let mut canonical = Vec::new();
    original.write_json(&mut canonical)?;
    let mut rewritten = Vec::new();
    BorrowedPlan::Single(&original).write_json(&mut rewritten)?;
    assert_eq!(rewritten, canonical);

    // Existing saved files need not use this version's canonical whitespace.
    let mut supplied = serde_json::to_vec(&original).unwrap();
    supplied.extend_from_slice(b"\n \t");
    let expected = hex::encode(Sha256::digest(&supplied));
    let (definition, fingerprint) = ReviewedPlan::read_with_fingerprint(Cursor::new(&supplied))?;
    assert_eq!(fingerprint, expected);
    assert_eq!(definition, ReviewedPlan::Single(original.clone()));
    assert_eq!(definition.clone().into_single()?, original);
    let view = RunView::new(definition.as_borrowed())?;
    assert!(!view.is_batch());
    assert_eq!(view.len(), 3);
    assert_eq!(view.row(3).unwrap().global_set_index, 1);
    Ok(())
}

#[test]
fn batch_round_trip_keeps_regions_and_uses_existing_v1_format() -> io::Result<()> {
    let definition = ReviewedPlan::Batch(vec![
        BatchPlan {
            plan: catalog("one"),
            region: Some("USA".into()),
        },
        BatchPlan {
            plan: catalog("two"),
            region: None,
        },
    ]);
    let mut bytes = Vec::new();
    definition.as_borrowed().write_json(&mut bytes)?;
    assert!(
        bytes.starts_with(
            b"{\"format\":\"retro-fetcher-batch\",\"schema_version\":1,\"catalogs\":["
        )
    );
    let expected = hex::encode(Sha256::digest(&bytes));
    let (restored, fingerprint) = ReviewedPlan::read_with_fingerprint(Cursor::new(&bytes))?;
    assert_eq!(restored, definition);
    assert_eq!(fingerprint, expected);
    assert!(restored.clone().into_single().is_err());
    assert_eq!(
        RunView::new(restored.as_borrowed())?.catalogs()[0].region,
        Some("USA")
    );
    let temporary = tempfile::tempdir()?;
    let saved = temporary.path().join("batch.json");
    let ReviewedPlan::Batch(plans) = &definition else {
        unreachable!()
    };
    save_batch(
        plans
            .iter()
            .map(|entry| (&entry.plan, entry.region.as_deref())),
        &saved,
    )?;
    assert_eq!(
        ReviewedPlan::open_with_fingerprint(&saved)?,
        (definition, expected)
    );
    Ok(())
}

#[test]
fn malformed_batch_definitions_do_not_become_run_views() -> io::Result<()> {
    let plan = catalog("one");
    let value = serde_json::json!({
        "format": BATCH_FORMAT,
        "schema_version": 1,
        "catalogs": [{"region": null, "plan": plan}]
    });
    for (case, document) in [
        ("unknown format", {
            let mut value = value.clone();
            value["format"] = "other".into();
            value
        }),
        ("unknown version", {
            let mut value = value.clone();
            value["schema_version"] = 2.into();
            value
        }),
        ("empty batch", {
            let mut value = value.clone();
            value["catalogs"] = serde_json::json!([]);
            value
        }),
        ("duplicate catalog", {
            let mut value = value.clone();
            let duplicate = value["catalogs"][0].clone();
            value["catalogs"].as_array_mut().unwrap().push(duplicate);
            value
        }),
        ("unknown field", {
            let mut value = value.clone();
            value["catalogs"][0]["approved"] = true.into();
            value
        }),
    ] {
        let bytes = serde_json::to_vec(&document)?;
        assert!(
            ReviewedPlan::read_with_fingerprint(Cursor::new(bytes)).is_err(),
            "{case}"
        );
    }
    Ok(())
}

#[test]
fn catalog_budget_is_checked_before_authoritative_plan_decoding() -> io::Result<()> {
    let mut plan = serde_json::to_value(catalog("bounded"))?;
    plan["schema_version"] = 0.into();
    let document = serde_json::json!({
        "format": BATCH_FORMAT,
        "schema_version": 1,
        "catalogs": vec![serde_json::json!({"plan": plan}); MAX_CATALOGS + 1],
    });
    let error = ReviewedPlan::read_with_fingerprint(Cursor::new(serde_json::to_vec(&document)?))
        .unwrap_err();
    assert!(error.to_string().contains("Too many catalogs"));
    Ok(())
}

#[test]
fn catalog_origins_require_complete_digests_and_serialize_canonically() -> io::Result<()> {
    let id: CatalogId = "A".repeat(64).parse()?;
    assert_eq!(
        serde_json::to_string(&id)?,
        format!("\"{}\"", "a".repeat(64))
    );
    let origin = BatchRowId {
        catalog: id,
        row: 0,
    };
    let bytes = serde_json::to_vec(&origin)?;
    assert_eq!(serde_json::from_slice::<BatchRowId>(&bytes)?, origin);
    for identity in ["", "abc", &"x".repeat(64), &"a".repeat(63)] {
        assert!(
            serde_json::from_str::<CatalogId>(&format!("\"{identity}\"")).is_err(),
            "{identity}"
        );
    }
    assert!(
        serde_json::from_value::<BatchRowId>(serde_json::json!({
            "catalog": "a".repeat(64), "row": -1
        }))
        .is_err()
    );
    Ok(())
}
