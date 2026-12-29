//! Opt-in Windows qualification against a saved run. Never create a catalog,
//! manufacture archive bytes, alter existing files or clean up user folders.
use std::fs;
use std::sync::atomic::Ordering;

use super::*;
use crate::application::{BatchRun, RecoveryFailure};
use crate::download::recovery;

fn authorized_mappings(items: &[ArchiveInspection]) -> io::Result<Vec<Vec<ArchiveCopyChoice>>> {
    let mut original = Vec::new();
    let mut alternate = std::env::var("FETCHER_RECOVERY_ALTERNATE").ok();
    let mut unselected = std::env::var("FETCHER_RECOVERY_UNSELECTED").ok();
    let mut later = Vec::new();
    for item in items {
        let found = item
            .result
            .as_ref()
            .map_err(|e| io::Error::other(e.clone()))?;
        if item.origin == found.target {
            original.push(ArchiveCopyChoice::new(item, false, false)?);
            continue;
        }
        assert!(ArchiveCopyChoice::new(item, false, false).is_err());
        let previously_unselected = found.target_outcome == RowOutcome::Unresolved;
        let decision = if previously_unselected {
            assert!(ArchiveCopyChoice::new(item, true, false).is_err());
            &mut unselected
        } else {
            &mut alternate
        };
        let expected = format!("{}:{}", item.row, found.target_row);
        if decision.as_ref() == Some(&expected) {
            later.push(ArchiveCopyChoice::new(item, true, previously_unselected)?);
            decision.take();
        }
    }
    assert!(
        alternate.is_none() && unselected.is_none(),
        "Review the exact source and target row numbers"
    );
    assert!(!original.is_empty());
    later.sort_by_key(|choice| choice.entry.consent == CopyConsent::PreviouslyUnselected);
    let mut batches = vec![original];
    batches.extend(later.into_iter().map(|choice| vec![choice]));
    Ok(batches)
}

#[test]
#[ignore = "requires FETCHER_INSPECTION_FOLDER, FETCHER_RECOVERY_PARENT and explicit FETCHER_RECOVERY_COPY_TEST=yes"]
fn replay_reviewed_archive_copies() -> Result<(), Box<dyn std::error::Error>> {
    assert_eq!(std::env::var("FETCHER_RECOVERY_COPY_TEST")?, "yes");
    let folder = PathBuf::from(
        std::env::var_os("FETCHER_INSPECTION_FOLDER").ok_or("Missing real saved run")?,
    );
    let base = PathBuf::from(
        std::env::var_os("FETCHER_RECOVERY_PARENT").ok_or("Missing private test folder")?,
    );
    let (run, _) = BatchRun::open_workspace(&folder)?;
    let layout = DesktopDestination::open(&folder)?;
    let status =
        || recovery::inspect_view(&run.view()?, run.reviewed_fingerprint()?, &layout.workspace);
    let before = status()?;
    let rows = before
        .rows
        .iter()
        .filter(|r| {
            r.outcome == RowOutcome::Failed && r.failure_kind == Some(RecoveryFailure::Verification)
        })
        .map(|r| r.row)
        .collect::<Vec<_>>();
    let stopped = AtomicBool::new(false);
    let items = run.inspect_archives(&folder, &rows, &stopped, |_| {})?;
    let batches = authorized_mappings(&items)?;
    let first = &batches[0];
    let parent = DirectoryAnchor::open(&base)?;
    outside_run(&parent, &layout)?;
    assert!(
        run.review_archive_copies(&folder, &folder, first, &stopped, |_| {})
            .is_err()
    );
    let private = tempfile::Builder::new()
        .prefix("archive-copy-test-")
        .tempdir_in(parent.path())?
        .keep();
    let interrupted = private.join("interrupted");
    fs::create_dir(&interrupted)?;
    let review = run.review_archive_copies(&folder, &interrupted, first, &stopped, |_| {})?;
    assert_eq!(fs::read_dir(&interrupted)?.count(), 0);
    let cut = run.create_archive_copies(&folder, &review, &stopped, |_| {
        stopped.store(true, Ordering::Relaxed)
    });
    assert_eq!(cut.unwrap_err().kind(), io::ErrorKind::Interrupted);
    assert!(!review.payload().try_exists()?);
    stopped.store(false, Ordering::Relaxed);
    assert_eq!(
        run.recheck_archive_copies(&folder, &interrupted, &stopped, |_| {})?
            .verified,
        0
    );

    // Between preview and apply, an independently occupied destination
    // must remain completely untouched.
    let occupied = private.join("occupied");
    fs::create_dir(&occupied)?;
    let stale = run.review_archive_copies(&folder, &occupied, first, &stopped, |_| {})?;
    let claimed = occupied.join(&stale.child);
    fs::create_dir(&claimed)?;
    assert_eq!(
        run.create_archive_copies(&folder, &stale, &stopped, |_| {})
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read_dir(&claimed)?.count(), 0);

    let output = private.join("complete");
    fs::create_dir(&output)?;
    let duplicate = [first[0].clone(), first[0].clone()];
    assert!(
        run.review_archive_copies(&folder, &output, &duplicate, &stopped, |_| {})
            .is_err()
    );
    let mut count = 0;
    for batch in &batches {
        let review = run.review_archive_copies(&folder, &output, batch, &stopped, |_| {})?;
        assert!(!review.payload().try_exists()?);
        // Stop the first set during its post-publication recheck. The
        // complete folder must survive, with no need to republish it.
        let result = run.create_archive_copies(&folder, &review, &stopped, |_| {
            if count == 0 && review.payload().is_dir() {
                stopped.store(true, Ordering::Relaxed);
            }
        });
        let published = if count == 0 {
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
            assert!(review.payload().is_dir());
            stopped.store(false, Ordering::Relaxed);
            let (reopened, _) = BatchRun::open_workspace(&folder)?;
            let report = reopened.recheck_archive_copies(&folder, &output, &stopped, |_| {})?;
            check_missing_and_changed(&reopened, &folder, &private, &review)?;
            check_late_changes(&reopened, &folder, &private, first)?;
            report
        } else {
            result?
        };
        count += batch.len();
        assert_eq!(published.verified, count);
        assert!(published.issues.is_empty(), "{:?}", published.issues);
        assert_eq!(fs::read_dir(review.payload())?.count(), batch.len());
        for entry in review.entries() {
            let file = review.payload().join(&entry.name);
            assert_eq!(file.metadata()?.len(), entry.length);
            let mut source = fs::File::open(file)?;
            assert_eq!(
                crate::verification::prefix::archive_digest(&mut source, entry.length, &stopped)?,
                entry.sha256.to_ascii_lowercase()
            );
        }
        assert!(
            run.review_archive_copies(&folder, review.payload(), batch, &stopped, |_| {})
                .is_err()
        );
        let collision = run.create_archive_copies(&folder, &review, &stopped, |_| {});
        assert_eq!(collision.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        let (reopened, _) = BatchRun::open_workspace(&folder)?;
        let checked = reopened.recheck_archive_copies(&folder, &output, &stopped, |_| {})?;
        assert!(checked.issues.is_empty());
        assert_eq!(checked.verified, count);
        assert_eq!(before, status()?);
        eprintln!("Rechecked {count} distinct targets after reopening the saved run.");
    }
    Ok(())
}

/// Use a second, test-owned copy of this run's new output. Omit one file,
/// then supply the bytes of a different real target under the omitted name.
/// Never edit the published set or any input to produce a failure.
fn check_missing_and_changed(
    run: &BatchRun,
    folder: &Path,
    private: &Path,
    review: &ArchiveCopyReview,
) -> io::Result<()> {
    let [missing, others @ ..] = review.entries() else {
        return Err(io::Error::other("Expected a published target"));
    };
    let different = others
        .iter()
        .find(|other| other.sha256 != missing.sha256)
        .ok_or_else(|| io::Error::other("Choose a run with two distinct original matches"))?;
    let test = DirectoryAnchor::open(private)?.create_subdir("changed")?;
    let set = test.create_subdir(&review.child)?;
    let payload = set.create_subdir("files")?;
    let original = DirectoryAnchor::open(&review.parent.path().join(&review.child))?;
    let files = DirectoryAnchor::open(review.payload())?;
    let copy = |source: &DirectoryAnchor,
                name: &str,
                target: &DirectoryAnchor,
                output: &str|
     -> io::Result<()> {
        io::copy(
            &mut source.open_child_file(name.as_ref())?,
            &mut target.create_file(output)?,
        )?;
        Ok(())
    };
    copy(&original, "recovery.json", &set, "recovery.json")?;
    for other in others {
        copy(&files, &other.name, &payload, &other.name)?;
    }
    let expect_gap = || -> io::Result<()> {
        let report =
            run.recheck_archive_copies(folder, test.path(), &AtomicBool::new(false), |_| {})?;
        assert!(!report.issues.is_empty());
        for issue in &report.issues {
            assert_eq!(issue.folder, set.path());
            assert!(!issue.message.contains(&review.child));
        }
        assert!(report.payloads.is_empty());
        assert_eq!(report.verified, others.len());
        assert!(!report.origins.contains(&missing.target));
        Ok(())
    };
    expect_gap()?;
    copy(&files, &different.name, &payload, &missing.name)?;
    expect_gap()
}

/// A progress callback for a later set cannot invalidate an earlier one
/// unnoticed. Only test-owned copies are linked, never a retained source
/// or the complete publication checked by the caller.
fn check_late_changes(
    run: &BatchRun,
    folder: &Path,
    private: &Path,
    originals: &[ArchiveCopyChoice],
) -> io::Result<()> {
    let test = DirectoryAnchor::open(private)?.create_subdir("late-changes")?;
    let stopped = AtomicBool::new(false);
    let mut sets = Vec::new();
    for choice in originals.iter().take(2) {
        assert_eq!(choice.entry.consent, CopyConsent::Original);
        let review = run.review_archive_copies(
            folder,
            test.path(),
            std::slice::from_ref(choice),
            &stopped,
            |_| {},
        )?;
        let report = run.create_archive_copies(folder, &review, &stopped, |_| {})?;
        assert!(report.issues.is_empty(), "{:?}", report.issues);
        assert_eq!(report.verified, sets.len() + 1);
        sets.push(review);
    }
    sets.sort_by(|a, b| a.child.cmp(&b.child));
    let [first, second] = sets.as_slice() else {
        return Err(io::Error::other("Choose a run with two original matches"));
    };
    let change_during_second = |file: &Path, link: &str| -> io::Result<ArchiveCopyReport> {
        let mut result = None;
        let report = run.recheck_archive_copies(folder, test.path(), &stopped, |count| {
            if count == 2 {
                result = Some(fs::hard_link(file, test.path().join(link)));
            }
        })?;
        result.ok_or_else(|| io::Error::other("Did not reach the second recovery set"))??;
        assert!(!report.issues.is_empty());
        Ok(report)
    };
    let file = first.payload().join(&first.entries()[0].name);
    let report = change_during_second(&file, "duplicate-copy")?;
    assert_eq!(report.verified, 1);
    assert_eq!(report.payloads, [second.payload()]);
    assert!(report.origins.contains(&second.entries()[0].target));

    let receipt = test.path().join(&second.child).join("recovery.json");
    let report = change_during_second(&receipt, "duplicate-receipt")?;
    assert_eq!(report.verified, 0);
    assert!(report.payloads.is_empty());
    Ok(())
}
