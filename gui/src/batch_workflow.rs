//! One frozen review for the entire editable catalog draft.
//!
//! The window keeps the cheap Arc view while a worker owns the approval. The
//! transfer definition has one owner and stays outside per-catalog UI state;
//! selecting another catalog cannot replace it or imply a new approval.

use std::io;
use std::sync::Arc;

use retro_fetcher::application::{
    BatchEstimate, BatchRun, BatchSession, BatchSummary, CatalogId, Region, SourcePreferences,
    SourceReadiness, TorrentShareReview,
};

pub(crate) struct BatchApproval {
    run: BatchRun,
    review: Arc<BatchReview>,
}

/// Immutable presentation derived at the same review boundary as the run.
/// Catalog/summary counts describe the selected regions; the core estimate
/// describes the complete frozen transfer definition, including excluded rows.
pub(crate) struct BatchReview {
    pub(crate) catalogs: Vec<ReviewedCatalog>,
    pub(crate) summary: BatchSummary,
    pub(crate) readiness: SourceReadiness,
    pub(crate) estimate: BatchEstimate,
    pub(crate) sharing: Vec<TorrentShareReview>,
    pub(crate) remaining_sources: usize,
}

pub(crate) struct ReviewedCatalog {
    pub(crate) id: CatalogId,
    pub(crate) name: String,
    pub(crate) version: Option<String>,
    pub(crate) region: Option<Region>,
    pub(crate) readiness: SourceReadiness,
}

impl BatchApproval {
    /// Prepare after returning checked-out editor changes to the BatchSession.
    /// This performs no export, destination creation, approval, or transfer.
    /// The bounded core creates one frozen definition; this view has no Plan
    /// copies. Presentation is computed once on the same worker, never by
    /// rendering or switching catalog views.
    pub(crate) fn prepare(
        draft: &BatchSession,
        preferences: &SourcePreferences,
    ) -> io::Result<Self> {
        let run = draft.prepare_run(preferences)?;
        Self::with_reviewed_run(run, draft, preferences)
    }

    /// Restore an already reviewed run without replacing its exact saved
    /// identity. Reading an approved workspace does not require its sources to
    /// be currently enabled; the caller checks readiness separately before Start.
    pub(crate) fn restore(
        run: BatchRun,
        draft: &BatchSession,
        preferences: &SourcePreferences,
    ) -> io::Result<Self> {
        if !run.matches_draft(draft) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "The opened workspace does not match the complete catalog draft",
            ));
        }
        Self::with_reviewed_run(run, draft, preferences)
    }

    fn with_reviewed_run(
        run: BatchRun,
        draft: &BatchSession,
        preferences: &SourcePreferences,
    ) -> io::Result<Self> {
        let estimate = run.estimate()?;
        let sharing = run.proposed_torrent_sharing(None)?;
        let remaining_sources = run.remaining_source_count()?;
        let catalogs: Vec<_> = draft
            .catalogs()
            .iter()
            .map(|catalog| {
                let session = catalog.session();
                let (name, version) = session.catalog_header();
                ReviewedCatalog {
                    id: catalog.id(),
                    name: name
                        .filter(|name| !name.trim().is_empty())
                        .unwrap_or("Untitled catalog")
                        .to_owned(),
                    version: version.map(str::to_owned),
                    region: session.region(),
                    readiness: session.source_readiness(preferences),
                }
            })
            .collect();
        let readiness = aggregate_readiness(catalogs.iter().map(|catalog| catalog.readiness));
        Ok(Self {
            run,
            review: Arc::new(BatchReview {
                catalogs,
                summary: draft.summary(),
                readiness,
                estimate,
                sharing,
                remaining_sources,
            }),
        })
    }

    /// Retain this view while moving the unique approval into a worker.
    pub(crate) fn review(&self) -> Arc<BatchReview> {
        Arc::clone(&self.review)
    }

    pub(crate) fn run(&self) -> &BatchRun {
        &self.run
    }

    /// Destination approval can bind the same reviewed definition to exact saved
    /// bytes. It does not rebuild the run from the currently inspected catalog.
    pub(crate) fn run_mut(&mut self) -> &mut BatchRun {
        &mut self.run
    }
}

/// Aggregate the same mutually exclusive, region-scoped states shown per catalog.
fn aggregate_readiness(catalogs: impl Iterator<Item = SourceReadiness>) -> SourceReadiness {
    catalogs.fold(SourceReadiness::default(), |mut total, catalog| {
        total.components += catalog.components;
        total.ready += catalog.ready;
        total.source_review += catalog.source_review;
        total.unchecked += catalog.unchecked;
        total.deferred += catalog.deferred;
        total.no_match += catalog.no_match;
        total.needs_review += catalog.needs_review;
        total.skipped += catalog.skipped;
        total
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use retro_fetcher::application::{BatchSelection, Session};
    use retro_fetcher::sources::SourceId;
    use std::fs;
    use std::path::Path;

    fn catalog(folder: &Path, identity: char, version: &str) -> io::Result<Session> {
        // Owned metadata, loaded through the public portable-plan boundary.
        // Distinct catalogs deliberately share a name and transfer locator.
        let path = folder.join(format!("{version}.json"));
        let digest = identity.to_string().repeat(64);
        fs::write(
            &path,
            format!(
                r#"{{
            "schema_version": 2,
            "catalog": {{"sha256":"{digest}","header":{{"name":"Shared name","version":"{version}"}}}},
            "sets": [
                {{"name":"Owned title (USA)","roms":[{{
                    "name":"{version}-usa.bin","size":3,
                    "hashes":{{"md5":"900150983cd24fb0d6963f7d28e17f72"}},
                    "source":{{"internet_archive":{{
                        "item_id":"owned-fixture","file_path":"shared.bin","file_size":3,
                        "file_md5":"900150983cd24fb0d6963f7d28e17f72"
                    }}}}
                }}]}},
                {{"name":"Owned title (Europe)","roms":[{{
                    "name":"{version}-europe.bin","size":3,
                    "hashes":{{"md5":"900150983cd24fb0d6963f7d28e17f72"}}
                }}]}}
            ]
        }}"#
            ),
        )?;
        Session::open_plan(&path)
    }

    fn draft(folder: &Path) -> io::Result<(BatchSession, SourcePreferences)> {
        let mut draft = BatchSession::new();
        draft.add_sessions(vec![
            catalog(folder, '1', "one")?,
            catalog(folder, '2', "two")?,
            catalog(folder, '3', "three")?,
        ])?;
        let mut preferences = SourcePreferences::default();
        preferences.set_enabled(SourceId::InternetArchiveItems, true);
        Ok((draft, preferences))
    }

    #[test]
    fn review_captures_every_catalog_and_the_shared_transfer_estimate() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let (draft, preferences) = draft(folder.path())?;
        let files_before = fs::read_dir(folder.path())?.count();
        let approval = BatchApproval::prepare(&draft, &preferences)?;
        let review = approval.review();
        assert_eq!(review.catalogs.len(), 3);
        assert_eq!(review.summary.components, 6);
        assert_eq!(review.summary.with_sources, 3);
        assert_eq!(review.summary.without_sources, 3);
        assert_eq!(review.readiness.components, 6);
        assert_eq!(review.readiness.ready, 3);
        assert_eq!(review.readiness.unchecked, 3);
        assert_eq!(review.readiness.needs_review, 0);
        assert_eq!(review.remaining_sources, 3);
        assert_eq!(
            (
                review.estimate.selected,
                review.estimate.transfer_files,
                review.estimate.transfer_bytes
            ),
            (3, 1, 3)
        );
        assert_eq!(review.estimate.output_bytes, 9);
        assert!(review.sharing.is_empty());
        for (reviewed, original) in review.catalogs.iter().zip(draft.catalogs()) {
            assert_eq!(reviewed.id, original.id());
            assert_eq!(reviewed.name, "Shared name");
            assert_eq!(
                reviewed.version.as_deref(),
                original.session().catalog_header().1
            );
            assert!(reviewed.region.is_none());
            assert_eq!(
                (
                    reviewed.readiness.components,
                    reviewed.readiness.ready,
                    reviewed.readiness.skipped
                ),
                (2, 1, 0)
            );
        }
        assert!(approval.run().saved_plan_sha256().is_none());
        assert_eq!(fs::read_dir(folder.path())?.count(), files_before);
        Ok(())
    }

    #[test]
    fn batch_readiness_keeps_distinct_source_outcomes_across_catalogs() {
        let first = SourceReadiness {
            components: 20,
            ready: 2,
            source_review: 1,
            unchecked: 3,
            deferred: 4,
            no_match: 5,
            needs_review: 4,
            skipped: 1,
        };
        let second = SourceReadiness {
            components: 10,
            ready: 3,
            source_review: 2,
            unchecked: 1,
            deferred: 1,
            no_match: 1,
            needs_review: 1,
            skipped: 1,
        };
        assert_eq!(
            aggregate_readiness([first, second].into_iter()),
            SourceReadiness {
                components: 30,
                ready: 5,
                source_review: 3,
                unchecked: 4,
                deferred: 5,
                no_match: 6,
                needs_review: 5,
                skipped: 2,
            }
        );
    }

    #[test]
    fn review_view_survives_navigation_and_later_draft_edits() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let (mut draft, preferences) = draft(folder.path())?;
        let approval = BatchApproval::prepare(&draft, &preferences)?;
        let displayed = approval.review();
        let id = draft.catalogs()[0].id();
        draft.select(BatchSelection::Catalog(draft.catalogs()[2].id()))?;
        assert!(approval.run().matches_draft(&draft));
        assert!(Arc::ptr_eq(&displayed, &approval.review()));

        let (token, mut edited) = draft.begin_catalog_work(id)?;
        edited.set_skipped(0, true)?;
        assert!(draft.complete_catalog_work(token, edited)?);
        assert!(!approval.run().matches_draft(&draft));
        assert!(approval.run().check_draft(&draft, &preferences).is_err());
        assert_eq!(displayed.estimate.selected, 3);
        assert_eq!(displayed.summary.skipped, 0);
        let updated = BatchApproval::prepare(&draft, &preferences)?;
        assert_eq!(updated.review().estimate.selected, 2);
        assert_eq!(updated.review().summary.skipped, 1);
        assert!(!Arc::ptr_eq(&displayed, &updated.review()));
        Ok(())
    }

    #[test]
    fn binding_the_review_keeps_its_view_and_does_not_require_export() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let (draft, preferences) = draft(folder.path())?;
        let mut approval = BatchApproval::prepare(&draft, &preferences)?;
        let displayed = approval.review();
        let destination = folder.path().join("downloads");
        approval
            .run()
            .check_download_destination(&destination, &preferences)?;
        assert!(!destination.exists());
        let (_, snapshot) = approval
            .run_mut()
            .approve_download_destination(&destination, &preferences)?;
        assert!(snapshot.is_file());
        assert!(approval.run().saved_plan_sha256().is_some());
        assert!(approval.run().matches_draft(&draft));
        assert!(Arc::ptr_eq(&displayed, &approval.review()));
        assert_eq!(displayed.estimate.selected, 3);
        Ok(())
    }

    #[test]
    fn restoring_a_workspace_keeps_saved_identity_and_requires_the_complete_draft() -> io::Result<()>
    {
        let folder = tempfile::tempdir()?;
        let (mut draft, mut preferences) = draft(folder.path())?;
        let regional = draft.catalogs()[1].id();
        let usa = draft
            .catalog(regional)
            .unwrap()
            .session()
            .regions()
            .iter()
            .copied()
            .find(|region| region.label() == "USA")
            .unwrap();
        draft.set_region(regional, Some(usa))?;
        let mut approval = BatchApproval::prepare(&draft, &preferences)?;
        let destination = folder.path().join("downloads");
        let (_, snapshot) = approval
            .run_mut()
            .approve_download_destination(&destination, &preferences)?;
        let original_bytes = fs::read(&snapshot)?;
        let fingerprint = approval.run().saved_plan_sha256().unwrap().to_owned();

        let (run, opened_snapshot) = BatchRun::open_workspace(&destination)?;
        let mut reopened_draft = BatchSession::open_plan(&opened_snapshot)?;
        let inspected = reopened_draft.catalogs()[2].id();
        reopened_draft.select(BatchSelection::Catalog(inspected))?;
        preferences.set_enabled(SourceId::InternetArchiveItems, false);
        let reopened = BatchApproval::restore(run, &reopened_draft, &preferences)?;
        assert_eq!(
            reopened.run().saved_plan_sha256(),
            Some(fingerprint.as_str())
        );
        assert_eq!(reopened.review().summary, approval.review().summary);
        assert_eq!(reopened.review().catalogs[1].region, Some(usa));
        assert_eq!(reopened.review().catalogs.len(), 3);
        assert_eq!(reopened.review().estimate.selected, 3);
        assert_eq!(reopened.review().estimate.transfer_files, 1);
        assert!(
            reopened
                .run()
                .check_draft(&reopened_draft, &preferences)
                .is_err()
        );
        assert_eq!(fs::read(&snapshot)?, original_bytes);

        let (wrong_run, _) = BatchRun::open_workspace(&destination)?;
        let (token, mut edited) = reopened_draft.begin_catalog_work(inspected)?;
        edited.set_skipped(0, true)?;
        assert!(reopened_draft.complete_catalog_work(token, edited)?);
        let error = BatchApproval::restore(wrong_run, &reopened_draft, &preferences)
            .err()
            .expect("a workspace must not be attached to a different draft");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(fs::read(&snapshot)?, original_bytes);
        Ok(())
    }
}
