//! Keep the existing single-catalog editor attached to one shared draft.
//!
//! The window owns the checked-out Session while it is displayed or working.
//! Before another catalog is selected, admitted, or exported, its edits return
//! through the core's catalog-qualified completion boundary. UI paths and
//! workspace presentation remain with the window, keyed by CatalogId.

use std::io;

use retro_fetcher::application::{
    BatchSelection, BatchSession, BatchSummary, CatalogId, CatalogWorkToken, Session,
};
use retro_fetcher::catalog_feed::VerifiedCatalog;

#[derive(Default)]
pub(crate) struct CatalogDocument {
    batch: BatchSession,
    active: Option<CatalogWorkToken>,
}

impl CatalogDocument {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Restore the portable document without reducing it to the first catalog.
    /// The editor remains attached while the saved batch opens on All catalogs.
    pub(crate) fn from_batch(batch: BatchSession) -> io::Result<(Self, Option<Session>)> {
        let selected = match batch.selection() {
            BatchSelection::Catalog(id) => Some(id),
            BatchSelection::All => batch.catalogs().first().map(|catalog| catalog.id()),
        };
        let mut document = Self {
            batch,
            active: None,
        };
        let mut active = None;
        if let Some(id) = selected {
            document.checkout(id, &mut active)?;
        }
        Ok((document, active))
    }

    pub(crate) fn batch(&self) -> &BatchSession {
        &self.batch
    }

    pub(crate) fn selection(&self) -> BatchSelection {
        self.batch.selection()
    }

    /// The checked-out editor can remain attached while All is displayed.
    /// All is an overview; callers must hide catalog-specific actions there.
    pub(crate) fn active_id(&self) -> Option<CatalogId> {
        self.active.as_ref().map(CatalogWorkToken::catalog)
    }

    pub(crate) fn summary(&self) -> BatchSummary {
        self.batch.summary()
    }

    /// Copy a standalone DAT review into the draft without moving the original
    /// until both admission and checkout succeed. Saved Single approval stays
    /// on that Session; enrollment does not approve a combined download.
    pub(crate) fn enroll(&mut self, active: &mut Option<Session>) -> io::Result<()> {
        if self.active.is_some() {
            return active.as_ref().map(|_| ()).ok_or_else(editor_busy);
        }
        let Some(session) = active.as_ref() else {
            return Ok(());
        };
        let id = self.batch.add_session_copy(session)?;
        if let Err(error) = self.checkout(id, active) {
            // The borrowed admission preserved the original Session, so a
            // failed checkout can remove only the just-added draft copy.
            self.batch.remove(id)?;
            return Err(error);
        }
        self.batch.select(BatchSelection::Catalog(id))
    }

    /// Call after a worker returns as well as before reading combined draft
    /// state. Invalid or stale results restore the last valid catalog and return
    /// an error; the caller must display that error instead of implying success.
    pub(crate) fn sync_active(&mut self, active: &mut Option<Session>) -> io::Result<()> {
        match self.return_active(active)? {
            Some(id) => self.checkout(id, active),
            None => self.enroll(active),
        }
    }

    pub(crate) fn select_catalog(
        &mut self,
        id: CatalogId,
        active: &mut Option<Session>,
    ) -> io::Result<()> {
        if self.batch.catalog(id).is_none() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "The selected catalog is no longer in this draft",
            ));
        }
        let previous = self.return_active(active)?;
        if previous.is_none() {
            self.enroll(active)?;
        }
        // Checkout only the selected catalog, avoiding an unused copy of the
        // previous catalog after its edits were successfully retained.
        if let Err(error) = self.checkout(id, active) {
            if let Some(previous) = previous {
                self.checkout(previous, active)?;
            }
            return Err(error);
        }
        self.batch.select(BatchSelection::Catalog(id))
    }

    pub(crate) fn select_all(&mut self, active: &mut Option<Session>) -> io::Result<()> {
        self.sync_active(active)?;
        self.batch.select(BatchSelection::All)
    }

    pub(crate) fn admit_verified(
        &mut self,
        verified: VerifiedCatalog,
        active: &mut Option<Session>,
    ) -> io::Result<CatalogId> {
        self.sync_active(active)?;
        let id = self.batch.add_verified_catalog(verified)?;
        self.show_first_catalog(id, active)?;
        Ok(id)
    }

    pub(crate) fn admit_session(
        &mut self,
        session: Session,
        active: &mut Option<Session>,
    ) -> io::Result<CatalogId> {
        self.sync_active(active)?;
        let id = self.batch.add_session(session)?;
        self.show_first_catalog(id, active)?;
        Ok(id)
    }

    fn return_active(&mut self, active: &mut Option<Session>) -> io::Result<Option<CatalogId>> {
        let Some(token) = self.active.as_ref() else {
            return Ok(None);
        };
        let id = token.catalog();
        let session = active.take().ok_or_else(editor_busy)?;
        let result = self.batch.complete_catalog_work(token.clone(), session);
        self.active = None;
        let error = match result {
            Ok(true) => return Ok(Some(id)),
            Ok(false) => io::Error::other(
                "This catalog operation was superseded. The current draft review was restored.",
            ),
            Err(error) => io::Error::new(
                error.kind(),
                format!(
                    "The catalog update could not be retained. The previous review was restored. {error}"
                ),
            ),
        };
        self.checkout(id, active)?;
        Err(error)
    }

    fn show_first_catalog(
        &mut self,
        id: CatalogId,
        active: &mut Option<Session>,
    ) -> io::Result<()> {
        if self.active.is_none() {
            if let Err(error) = self.checkout(id, active) {
                self.batch.remove(id)?;
                return Err(error);
            }
            self.batch.select(BatchSelection::Catalog(id))?;
        }
        Ok(())
    }

    fn checkout(&mut self, id: CatalogId, active: &mut Option<Session>) -> io::Result<()> {
        let (token, session) = self.batch.begin_catalog_work(id)?;
        self.active = Some(token);
        *active = Some(session);
        Ok(())
    }
}

fn editor_busy() -> io::Error {
    io::Error::new(
        io::ErrorKind::WouldBlock,
        "Wait for the active catalog operation to finish before changing the draft",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    fn catalog(folder: &Path, name: &str) -> io::Result<Session> {
        let path = folder.join(format!("{name}.dat"));
        fs::write(
            &path,
            format!(
                "<datafile><header><name>{name}</name></header><game name='Same set (USA)'><rom name='same.bin' size='3' md5='900150983cd24fb0d6963f7d28e17f72'/></game></datafile>",
            ),
        )?;
        Session::open_dat(&path)
    }

    #[test]
    fn reopening_a_batch_retains_all_catalogs_and_their_review() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let mut batch = BatchSession::new();
        let first = batch.add_session(catalog(folder.path(), "First")?)?;
        let mut second = catalog(folder.path(), "Second")?;
        second.set_skipped(0, true)?;
        let second = batch.add_session(second)?;
        let path = folder.path().join("batch.json");
        batch.export_plan(&path)?;

        let (mut document, mut active) =
            CatalogDocument::from_batch(BatchSession::open_plan(&path)?)?;
        assert_eq!(document.selection(), BatchSelection::All);
        assert_eq!(document.active_id(), Some(first));
        assert_eq!(document.summary().catalogs, 2);
        document.select_catalog(second, &mut active)?;
        assert_eq!(active.as_ref().unwrap().catalog_header().0, Some("Second"));
        assert!(
            active
                .as_ref()
                .unwrap()
                .review_rows()
                .next()
                .unwrap()
                .skipped
        );
        document.select_all(&mut active)?;
        assert_eq!(document.summary().skipped, 1);
        assert_eq!(document.active_id(), Some(second));
        Ok(())
    }

    #[test]
    fn reopening_a_single_plan_preserves_its_saved_identity() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let mut session = catalog(folder.path(), "Single")?;
        let path = folder.path().join("single.json");
        session.save(&path)?;
        let saved_bytes = fs::read(&path)?;
        let fingerprint = session.saved_plan_sha256().unwrap().to_owned();
        let (document, active) = CatalogDocument::from_batch(BatchSession::open_plan(&path)?)?;
        assert_eq!(document.summary().catalogs, 1);
        assert_eq!(
            active.as_ref().unwrap().saved_plan_sha256(),
            Some(fingerprint.as_str())
        );
        assert_eq!(fs::read(path)?, saved_bytes);
        Ok(())
    }

    #[test]
    fn switching_preserves_distinct_catalog_edits_and_saved_single_identity() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let mut first = catalog(folder.path(), "First")?;
        let saved = folder.path().join("original.json");
        first.save(&saved)?;
        let saved_bytes = fs::read(&saved)?;
        let fingerprint = first.saved_plan_sha256().unwrap().to_owned();
        let mut active = Some(first);
        let mut document = CatalogDocument::new();
        document.enroll(&mut active)?;
        let first = document.active_id().unwrap();
        assert_eq!(
            active.as_ref().unwrap().saved_plan_sha256(),
            Some(fingerprint.as_str())
        );
        let second = document.admit_session(catalog(folder.path(), "Second")?, &mut active)?;
        assert_ne!(first, second);
        assert_eq!(document.active_id(), Some(first));
        assert_eq!(document.selection(), BatchSelection::Catalog(first));

        document.select_catalog(second, &mut active)?;
        active.as_mut().unwrap().set_skipped(0, true)?;
        document.select_catalog(first, &mut active)?;
        assert!(
            !active
                .as_ref()
                .unwrap()
                .review_rows()
                .next()
                .unwrap()
                .skipped
        );
        assert_eq!(
            active.as_ref().unwrap().saved_plan_sha256(),
            Some(fingerprint.as_str())
        );
        document.select_catalog(second, &mut active)?;
        assert!(
            active
                .as_ref()
                .unwrap()
                .review_rows()
                .next()
                .unwrap()
                .skipped
        );
        assert_eq!(document.summary().skipped, 1);
        assert_eq!(fs::read(saved)?, saved_bytes);
        Ok(())
    }

    #[test]
    fn all_overview_retains_the_active_editor_and_round_trips_its_edits() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let mut active = Some(catalog(folder.path(), "First")?);
        let mut document = CatalogDocument::new();
        document.enroll(&mut active)?;
        let first = document.active_id().unwrap();
        document.admit_session(catalog(folder.path(), "Second")?, &mut active)?;
        active.as_mut().unwrap().set_skipped(0, true)?;
        document.select_all(&mut active)?;
        assert_eq!(document.selection(), BatchSelection::All);
        assert_eq!(document.active_id(), Some(first));
        assert!(
            active
                .as_ref()
                .unwrap()
                .review_rows()
                .next()
                .unwrap()
                .skipped
        );
        assert_eq!(document.summary().catalogs, 2);
        assert_eq!(document.summary().skipped, 1);
        document.sync_active(&mut active)?;
        assert_eq!(document.selection(), BatchSelection::All);
        document.select_catalog(first, &mut active)?;
        assert!(
            active
                .as_ref()
                .unwrap()
                .review_rows()
                .next()
                .unwrap()
                .skipped
        );
        Ok(())
    }

    #[test]
    fn failed_admission_keeps_existing_catalogs_and_current_edits() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let mut active = Some(catalog(folder.path(), "First")?);
        let mut document = CatalogDocument::new();
        document.enroll(&mut active)?;
        let first = document.active_id().unwrap();
        active.as_mut().unwrap().set_skipped(0, true)?;
        let result = document.admit_session(catalog(folder.path(), "First")?, &mut active);
        assert!(result.is_err());
        assert_eq!(document.batch().catalogs().len(), 1);
        assert_eq!(document.active_id(), Some(first));
        assert_eq!(document.selection(), BatchSelection::Catalog(first));
        assert!(
            active
                .as_ref()
                .unwrap()
                .review_rows()
                .next()
                .unwrap()
                .skipped
        );
        assert_eq!(document.summary().skipped, 1);
        Ok(())
    }

    #[test]
    fn failed_enrollment_leaves_the_standalone_session_in_place() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let mut original = catalog(folder.path(), "First")?;
        let saved = folder.path().join("original.json");
        original.save(&saved)?;
        let fingerprint = original.saved_plan_sha256().unwrap().to_owned();
        let mut active = Some(original);
        let mut document = CatalogDocument::new();
        document
            .batch
            .add_session(catalog(folder.path(), "First")?)?;
        assert!(document.enroll(&mut active).is_err());
        assert!(document.active_id().is_none());
        assert_eq!(document.batch().catalogs().len(), 1);
        assert_eq!(active.as_ref().unwrap().catalog_header().0, Some("First"));
        assert_eq!(
            active.as_ref().unwrap().saved_plan_sha256(),
            Some(fingerprint.as_str())
        );
        Ok(())
    }

    #[test]
    fn invalid_or_stale_worker_results_restore_the_authoritative_catalog() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let mut active = Some(catalog(folder.path(), "First")?);
        let mut document = CatalogDocument::new();
        document.enroll(&mut active)?;
        let first = document.active_id().unwrap();
        active = Some(catalog(folder.path(), "Different")?);
        assert!(document.sync_active(&mut active).is_err());
        assert_eq!(document.active_id(), Some(first));
        assert_eq!(active.as_ref().unwrap().catalog_header().0, Some("First"));

        active.as_mut().unwrap().set_skipped(0, true)?;
        let _superseding = document.batch.begin_catalog_work(first)?;
        assert!(document.sync_active(&mut active).is_err());
        assert!(
            !active
                .as_ref()
                .unwrap()
                .review_rows()
                .next()
                .unwrap()
                .skipped
        );
        assert_eq!(document.summary().skipped, 0);
        Ok(())
    }

    #[test]
    fn a_checked_out_worker_blocks_catalog_changes_until_it_returns() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let mut active = Some(catalog(folder.path(), "First")?);
        let mut document = CatalogDocument::new();
        document.enroll(&mut active)?;
        let first = document.active_id().unwrap();
        let second = document.admit_session(catalog(folder.path(), "Second")?, &mut active)?;
        let working = active.take();
        let error = document.select_catalog(second, &mut active).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert_eq!(document.active_id(), Some(first));
        assert_eq!(document.selection(), BatchSelection::Catalog(first));
        active = working;
        document.select_catalog(second, &mut active)?;
        assert_eq!(document.active_id(), Some(second));
        Ok(())
    }

    #[test]
    fn export_synchronizes_the_active_catalog_and_keeps_approval_local() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let mut original = catalog(folder.path(), "First")?;
        original.save(&folder.path().join("single.json"))?;
        let fingerprint = original.saved_plan_sha256().unwrap().to_owned();
        let mut active = Some(original);
        let mut document = CatalogDocument::new();
        document.enroll(&mut active)?;
        let first = document.active_id().unwrap();
        let second = document.admit_session(catalog(folder.path(), "Second")?, &mut active)?;
        document.select_catalog(second, &mut active)?;
        active.as_mut().unwrap().set_skipped(0, true)?;
        let path = folder.path().join("batch.json");
        document.sync_active(&mut active)?;
        document.batch().export_plan(&path)?;
        let exported = BatchSession::open_plan(&path)?;
        assert_eq!(exported.summary().catalogs, 2);
        assert_eq!(exported.summary().skipped, 1);
        assert!(
            exported
                .catalog(second)
                .unwrap()
                .session()
                .review_rows()
                .next()
                .unwrap()
                .skipped
        );
        document.select_catalog(first, &mut active)?;
        assert_eq!(
            active.as_ref().unwrap().saved_plan_sha256(),
            Some(fingerprint.as_str())
        );
        let original_bytes = fs::read(&path)?;
        document.sync_active(&mut active)?;
        assert!(document.batch().export_plan(&path).is_err());
        assert_eq!(fs::read(&path)?, original_bytes);
        assert_eq!(document.active_id(), Some(first));
        assert_eq!(
            active.as_ref().unwrap().saved_plan_sha256(),
            Some(fingerprint.as_str())
        );
        Ok(())
    }
}
