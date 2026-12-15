use super::*;

#[test]
fn usa_scope_controls_review_export_and_workspace_approval() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let dat = root.path().join("regions.dat");
    std::fs::write(
        &dat,
        r#"<datafile>
            <game name="Single (USA) (Rev 1)"><rom name="usa.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/></game>
            <game name="Joint (USA, Europe) (En,Fr)"><rom name="joint.bin" size="4" md5="e2fc714c4727ee9395f324cd2e7f331f"/></game>
            <game name="Single (Europe)"><rom name="europe.bin" size="5" md5="ab56b4d92b40713acc5af89985d4b786"/></game>
            <game name="A Visit (USA) and Back"><rom name="unknown.bin" size="6" md5="e80b5017098950fc58aad83c8c14978e"/></game>
            <game name="Opted out (USA)"><rom name="excluded.bin" size="7" md5="7ac66c0f148de9519b8bd264312c4d64"/></game>
        </datafile>"#,
    )?;
    let mut plan = Plan::open_dat(&dat)?;
    for rom in plan.sets_mut().iter_mut().flat_map(|set| &mut set.roms) {
        rom.source = Some(ProviderLocator::InternetArchive {
            item_id: "synthetic".into(),
            file_path: rom.name.clone(),
            file_size: rom.size.map(|size| size * 10),
            file_md5: rom.hashes.md5.clone(),
        });
    }
    let mut session = Session::new(plan, None);
    session.set_skipped(4, true)?;
    let preferences = SourcePreferences::with_enabled_sources(&[SourceId::InternetArchiveItems]);
    let all_workspace = root.path().join("all");
    session.approve_workspace(&all_workspace, &preferences)?;
    let all_fingerprint = session.saved_plan_sha256().unwrap().to_owned();
    let legacy_workspace = root.path().join("legacy");
    std::fs::create_dir(&legacy_workspace)?;
    std::fs::write(
        legacy_workspace.join("reviewed-plan.sha256"),
        &all_fingerprint,
    )?;

    let regions = session.regions();
    assert_eq!(
        regions
            .iter()
            .map(|region| region.label())
            .collect::<Vec<_>>(),
        ["Europe", "USA"]
    );
    let usa = regions[1];
    session.set_region(Some(usa))?;
    assert!(!session.can_download());
    assert_eq!(
        session.review_rows().map(|row| row.rom).collect::<Vec<_>>(),
        ["usa.bin", "joint.bin", "excluded.bin"]
    );
    let estimate = session.estimate();
    assert_eq!(estimate.selected, 2);
    assert_eq!(estimate.transfer_files, 2);
    assert_eq!(estimate.transfer_bytes, 70);
    assert_eq!(estimate.output_bytes, 7);
    assert_eq!(estimate.skipped, 1);
    assert!(
        session
            .approve_workspace(&all_workspace, &preferences)
            .is_err()
    );

    let csv = root.path().join("usa.csv");
    session.export_csv(&csv)?;
    let csv = std::fs::read_to_string(csv)?;
    assert!(csv.contains("joint.bin"));
    assert!(!csv.contains("europe.bin"));

    let portable = root.path().join("usa.json");
    session.export_plan(&portable)?;
    let saved = Session::open_plan(&portable)?;
    let selected = |session: &Session| {
        session
            .review_rows()
            .filter(|row| row.provider.is_some() && !row.skipped)
            .map(|row| row.rom.to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(&saved), ["usa.bin", "joint.bin"]);
    let workspace = root.path().join("usa");
    session.approve_workspace(&workspace, &preferences)?;
    let error = session
        .download(
            &workspace,
            &preferences,
            &AtomicBool::new(true),
            &mut io::sink(),
        )
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    let (reopened, _) = Session::open_workspace(&workspace)?;
    assert_eq!(selected(&reopened), selected(&saved));
    for (folder, file, bytes) in [
        ("000001-Single (USA) (Rev 1)", "usa.bin", &b"abc"[..]),
        (
            "000002-Joint (USA_ Europe) (En_Fr)",
            "joint.bin",
            &b"abcd"[..],
        ),
    ] {
        let output = workspace.join("verified").join(folder);
        std::fs::create_dir_all(&output)?;
        std::fs::write(output.join(file), bytes)?;
    }
    session.download(
        &workspace,
        &preferences,
        &AtomicBool::new(false),
        &mut io::sink(),
    )?;
    let outcome = reopened.workspace_status(&workspace)?;
    assert_eq!(outcome.rows[0].outcome, RowOutcome::AlreadyVerified);
    assert_eq!(outcome.rows[1].outcome, RowOutcome::AlreadyVerified);
    assert_eq!(outcome.rows[2].outcome, RowOutcome::Skipped);
    assert_eq!(outcome.rows[3].outcome, RowOutcome::Skipped);
    assert_eq!(reopened.verified_handoff(&workspace)?.verified_rows, 2);

    session.set_region(None)?;
    assert_eq!(session.saved_plan_sha256(), Some(all_fingerprint.as_str()));
    assert!(
        session
            .approve_workspace(&legacy_workspace, &preferences)?
            .is_none()
    );
    assert_eq!(
        selected(&session),
        ["usa.bin", "joint.bin", "europe.bin", "unknown.bin"]
    );
    session.set_region(Some(usa))?;
    session.set_skipped(0, true)?;
    session.set_region(None)?;
    assert!(!session.can_download());
    assert!(
        session
            .approve_workspace(&legacy_workspace, &preferences)
            .is_err()
    );
    Ok(())
}

#[test]
fn region_exclusion_keeps_only_required_transport_companions() -> io::Result<()> {
    use crate::torrent::catalog_batch::CheckedMember;

    let root = tempfile::tempdir()?;
    let dat = root.path().join("torrent-regions.dat");
    std::fs::write(
        &dat,
        r#"<datafile>
            <game name="Single (USA)"><rom name="usa.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/></game>
            <game name="Single (Europe)"><rom name="europe.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/></game>
        </datafile>"#,
    )?;
    let first = TorrentFile {
        info_hash: "0".repeat(40),
        index: 0,
        path: "usa.bin".into(),
        size: 3,
    };
    let second = TorrentFile {
        index: 1,
        path: "europe.bin".into(),
        ..first.clone()
    };
    for dependent in [false, true] {
        let mut session = Session::open_dat(&dat)?;
        session.minerva_review.checked.extend([
            (
                0,
                CheckedMember {
                    file: first.clone(),
                    companions: dependent.then_some(second.clone()).into_iter().collect(),
                    transfer_bytes: if dependent { 6 } else { 3 },
                },
            ),
            (
                1,
                CheckedMember {
                    file: second.clone(),
                    companions: Vec::new(),
                    transfer_bytes: 3,
                },
            ),
        ]);
        session.mark_selection_changed()?;
        assert_eq!(
            session.torrent_batch_review().unwrap().targets,
            [first.clone(), second.clone()]
        );

        check_saved_region_windows(root.path(), session.plan.clone(), dependent)?;

        if dependent {
            let saved = root.path().join("reopened-boundary-plan.json");
            session.export_plan(&saved)?;
            let mut reopened = Session::open_plan(&saved)?;
            reopened.set_region(Some(reopened.regions()[1]))?;
            let preferences = SourcePreferences::with_enabled_sources(&[]);
            let readiness = reopened.source_readiness(&preferences);
            assert_eq!(readiness.needs_review, 1);
            assert_eq!((readiness.unchecked, readiness.deferred), (0, 0));
            assert!(!reopened.has_remaining_discovery());
            reopened.search_remaining_observed(
                &preferences,
                &mut io::sink(),
                DiscoveryControl {
                    stopped: &AtomicBool::new(false),
                    on_progress: &mut |_| {
                        panic!("A known region/boundary review must not start discovery")
                    },
                },
            )?;
            assert!(
                reopened
                    .review_rows()
                    .next()
                    .unwrap()
                    .discovery_needs_review
            );
        }
        session.set_region(Some(session.regions()[1]))?;
        assert!(session.can_start_download());
        let review = session.torrent_batch_review().unwrap();
        assert_eq!(review.targets, std::slice::from_ref(&first));
        assert_eq!(
            review.companions,
            if dependent {
                std::slice::from_ref(&second)
            } else {
                &[]
            }
        );
        assert_eq!(review.output_bytes, Some(3));
        assert_eq!(
            session.estimate().transfer_bytes,
            if dependent { 6 } else { 3 }
        );
        let excluded = &session.effective_plan().sets()[1].roms[0];
        assert!(excluded.skipped && excluded.region_excluded && excluded.source.is_none());
        assert_eq!(session.effective_plan().version(), 8);

        let saved = root
            .path()
            .join(format!("projected-boundary-plan-{dependent}.json"));
        session.export_plan(&saved)?;
        let original = std::fs::read(&saved)?;
        let mut reopened = Session::open_plan(&saved)?;
        reopened.mark_selection_changed()?;
        assert_eq!(
            reopened.torrent_batch_review().unwrap().targets,
            std::slice::from_ref(&first)
        );
        assert_eq!(
            reopened.torrent_batch_review().unwrap().companions,
            review.companions
        );
        reopened.set_skipped(1, true)?;
        assert!(!reopened.plan.sets()[1].roms[0].region_excluded);
        assert_eq!(reopened.can_start_download(), !dependent);
        assert_eq!(std::fs::read(&saved)?, original);

        session.set_region(None)?;
        assert_eq!(
            session.torrent_batch_review().unwrap().targets,
            [first.clone(), second.clone()]
        );

        session.set_skipped(1, true)?;
        session.set_region(Some(session.regions()[1]))?;
        assert!(!session.effective_plan().sets()[1].roms[0].region_excluded);
        assert_eq!(session.can_start_download(), !dependent);
    }
    Ok(())
}

fn check_saved_region_windows(
    root: &std::path::Path,
    mut manual: Plan,
    dependent: bool,
) -> io::Result<()> {
    // A saved manual review has a window for each checked target. It can
    // distinguish a shared boundary from two pieces that merely touch.
    let first = manual.torrent_piece_targets()[0].clone();
    let second = manual.torrent_piece_targets()[1].clone();
    manual.record_torrent_window(&first, 0..if dependent { 6 } else { 3 })?;
    let mut partial = Session::new(manual.clone(), None);
    partial.set_region(Some(partial.regions()[1]))?;
    assert!(!partial.can_start_download());
    manual.record_torrent_window(&second, if dependent { 0 } else { 3 }..6)?;
    let mut ambiguous = manual.clone();
    let extra = TorrentFile {
        index: 2,
        path: "third.bin".into(),
        ..second.clone()
    };
    ambiguous.set_torrent_piece_review(vec![first.clone(), second.clone()], vec![extra])?;
    let mut unresolved = Session::new(ambiguous, None);
    unresolved.set_region(Some(unresolved.regions()[1]))?;
    assert!(!unresolved.can_start_download());
    let path = root.join(format!("manual-{dependent}.json"));
    Session::new(manual, None).export_plan(&path)?;
    let original = std::fs::read(&path)?;
    let mut saved = Session::open_plan(&path)?;
    let usa = saved.regions()[1];
    saved.set_region(Some(usa))?;
    assert!(saved.can_start_download());
    let narrowed = saved.torrent_batch_review().unwrap();
    assert_eq!(narrowed.targets, std::slice::from_ref(&first));
    assert_eq!(
        narrowed.companions,
        if dependent {
            std::slice::from_ref(&second)
        } else {
            &[]
        }
    );
    assert_eq!(narrowed.transfer_bytes, Some(if dependent { 6 } else { 3 }));
    let projected = root.join(format!("narrow-{dependent}.json"));
    saved.export_plan(&projected)?;
    let reopened = Session::open_plan(&projected)?;
    assert_eq!(reopened.plan, *saved.effective_plan());
    saved.set_region(None)?;
    assert_eq!(saved.torrent_batch_review().unwrap().targets.len(), 2);
    saved.set_skipped(1, true)?;
    saved.set_region(Some(usa))?;
    assert!(!saved.can_start_download());
    assert_eq!(std::fs::read(path)?, original);
    Ok(())
}
