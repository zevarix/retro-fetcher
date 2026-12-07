//! Catalog-preserving review for a portable batch of DAT plans.
//!
//! Selection is presentation state. A snapshot freezes the exact reviewed
//! metadata, but does not approve a destination or authorize a transfer.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::Arc;

use sha2::{Digest, Sha256};

use super::{Region, ReviewRow, Session, SourcePreferences};
use crate::catalog_feed::{CatalogOffer, VerifiedCatalog};
use crate::plan::Plan;
use crate::run_plan::{
    BatchPlan, MAX_CATALOGS, ReviewedPlan, check_plans, save_batch, write_batch,
};
pub use crate::run_plan::{BatchRowId, CatalogId};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BatchSelection {
    #[default]
    All,
    Catalog(CatalogId),
}

/// Per-catalog state stays in the existing Session, including region and sources.
pub struct BatchCatalog {
    id: CatalogId,
    session: Session,
    mirror_offer: Option<CatalogOffer>,
    revision: u64,
}

impl BatchCatalog {
    pub fn id(&self) -> CatalogId {
        self.id
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    /// The exact mirror selection retained in this editable draft. Portable v1
    /// plans carry DAT identity, but do not serialize mirror offer provenance.
    pub fn mirror_offer(&self) -> Option<&CatalogOffer> {
        self.mirror_offer.as_ref()
    }
}

pub struct BatchReviewRow<'a> {
    pub catalog: CatalogId,
    pub row: ReviewRow<'a>,
}

impl BatchReviewRow<'_> {
    /// Warning-only rows do not identify a downloadable component.
    pub fn id(&self) -> Option<BatchRowId> {
        self.row.index.map(|row| BatchRowId {
            catalog: self.catalog,
            row,
        })
    }
}

/// Counts refer to requested catalog components, not unique transfer bytes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BatchSummary {
    pub catalogs: usize,
    pub components: usize,
    pub with_sources: usize,
    pub without_sources: usize,
    pub needs_review: usize,
    pub skipped: usize,
    pub warnings: usize,
}

/// One catalog operation on one in-memory draft. Its fields are deliberately
/// private: content identity alone cannot distinguish a removed/re-added catalog
/// or a separate document containing the same DAT.
#[derive(Clone, Debug)]
pub struct CatalogWorkToken {
    owner: Arc<()>,
    catalog: CatalogId,
    revision: u64,
}

impl CatalogWorkToken {
    pub fn catalog(&self) -> CatalogId {
        self.catalog
    }
}

#[derive(Default)]
pub struct BatchSession {
    catalogs: Vec<BatchCatalog>,
    selection: BatchSelection,
    identity: Arc<()>,
    next_revision: u64,
}

impl BatchSession {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn catalogs(&self) -> &[BatchCatalog] {
        &self.catalogs
    }

    pub fn catalog(&self, id: CatalogId) -> Option<&BatchCatalog> {
        self.catalogs.iter().find(|catalog| catalog.id == id)
    }

    pub fn selection(&self) -> BatchSelection {
        self.selection
    }

    /// Changes only the inspected catalog, without resetting any review state.
    pub fn select(&mut self, selection: BatchSelection) -> io::Result<()> {
        if let BatchSelection::Catalog(id) = selection
            && self.catalog(id).is_none()
        {
            return Err(missing_catalog());
        }
        self.selection = selection;
        Ok(())
    }

    pub fn add_dat(&mut self, path: &Path) -> io::Result<CatalogId> {
        self.add_session(Session::open_dat(path)?)
    }

    /// Admit an already parsed catalog without reparsing its DAT or losing review.
    pub fn add_session(&mut self, session: Session) -> io::Result<CatalogId> {
        let id = session.plan.catalog().sha256.parse()?;
        self.add_sessions(vec![session])?;
        Ok(id)
    }

    /// Register an existing DAT session while retaining its standalone review.
    /// Validate borrowed metadata before copying saved identity and review state.
    pub fn add_session_copy(&mut self, session: &Session) -> io::Result<CatalogId> {
        session.require_dat()?;
        let id = session.plan.catalog().sha256.parse()?;
        let revision = self.admission_revision(std::iter::once((
            &session.plan,
            session.region().map(Region::label),
        )))?;
        self.catalogs.push(BatchCatalog {
            id,
            session: session.worker_copy(),
            mirror_offer: None,
            revision,
        });
        self.next_revision = revision;
        Ok(id)
    }

    /// Move a mirror's already verified and parsed DAT into the editable batch.
    /// Each successful pick is retained; a failed pick leaves the draft intact.
    pub fn add_verified_catalog(&mut self, catalog: VerifiedCatalog) -> io::Result<CatalogId> {
        let id: CatalogId = catalog.offer.sha256().parse()?;
        if catalog.plan.catalog().sha256.parse::<CatalogId>()? != id {
            return Err(invalid(
                "The verified catalog does not match its pinned DAT identity",
            ));
        }
        let revision = self.admission_revision(std::iter::once((&catalog.plan, None)))?;
        self.catalogs.push(BatchCatalog {
            id,
            session: Session::new(catalog.plan, None),
            mirror_offer: Some(catalog.offer),
            revision,
        });
        self.next_revision = revision;
        Ok(id)
    }

    /// Admit a picker tray atomically, checking the combined budget once.
    pub fn add_sessions(&mut self, sessions: Vec<Session>) -> io::Result<Vec<CatalogId>> {
        if sessions.len() > MAX_CATALOGS.saturating_sub(self.catalogs.len()) {
            return Err(invalid("A batch supports at most 256 catalogs"));
        }
        let mut additions = Vec::with_capacity(sessions.len());
        for session in sessions {
            session.require_dat()?;
            let id = session.plan.catalog().sha256.parse()?;
            additions.push(BatchCatalog {
                id,
                session,
                mirror_offer: None,
                revision: 0,
            });
        }
        let final_revision = self.admission_revision(additions.iter().map(|catalog| {
            (
                &catalog.session.plan,
                catalog.session.region().map(Region::label),
            )
        }))?;
        let identities = additions.iter().map(|catalog| catalog.id).collect();
        let mut revision = self.next_revision;
        for catalog in &mut additions {
            revision += 1;
            catalog.revision = revision;
        }
        self.catalogs.extend(additions);
        self.next_revision = final_revision;
        Ok(identities)
    }

    fn admission_revision<'a>(
        &'a self,
        additions: impl Iterator<Item = (&'a Plan, Option<&'a str>)> + Clone,
    ) -> io::Result<u64> {
        let count = additions.clone().count();
        if count > MAX_CATALOGS.saturating_sub(self.catalogs.len()) {
            return Err(invalid("A batch supports at most 256 catalogs"));
        }
        check_plans(
            self.catalogs
                .iter()
                .map(|catalog| &catalog.session.plan)
                .chain(additions.clone().map(|(plan, _)| plan)),
        )?;
        // Header/source text can be large even in a catalog with few records.
        // Check the whole batch while candidates are still borrowed, before any
        // Session copy, provenance change, or revision becomes visible.
        write_batch(
            self.catalogs
                .iter()
                .map(|catalog| {
                    (
                        &catalog.session.plan,
                        catalog.session.region().map(Region::label),
                    )
                })
                .chain(additions),
            io::sink(),
        )?;
        // Reserve the complete revision range before changing the draft. A
        // removed catalog never gets the revision of an earlier incarnation.
        let count = u64::try_from(count).map_err(|_| invalid("Too many catalog revisions"))?;
        self.next_revision
            .checked_add(count)
            .ok_or_else(revisions_exhausted)
    }

    /// Removing the inspected catalog returns to All; other catalog state survives.
    pub fn remove(&mut self, id: CatalogId) -> io::Result<Session> {
        let index = self
            .catalogs
            .iter()
            .position(|catalog| catalog.id == id)
            .ok_or_else(missing_catalog)?;
        let removed = self.catalogs.remove(index);
        if self.selection == BatchSelection::Catalog(id) {
            self.selection = BatchSelection::All;
        }
        Ok(removed.session)
    }

    pub fn set_region(&mut self, id: CatalogId, region: Option<Region>) -> io::Result<()> {
        let index = self
            .catalogs
            .iter()
            .position(|catalog| catalog.id == id)
            .ok_or_else(missing_catalog)?;
        if self.catalogs[index].session.region() == region {
            return Ok(());
        }
        let revision = self.following_revision()?;
        self.catalogs[index].session.set_region(region)?;
        self.catalogs[index].revision = revision;
        self.next_revision = revision;
        Ok(())
    }

    /// Copy one catalog's metadata for background work without removing the
    /// visible draft. Starting another operation supersedes its earlier token.
    /// This does not approve a destination or authorize a separate download run.
    pub fn begin_catalog_work(&mut self, id: CatalogId) -> io::Result<(CatalogWorkToken, Session)> {
        let index = self
            .catalogs
            .iter()
            .position(|catalog| catalog.id == id)
            .ok_or_else(missing_catalog)?;
        let revision = self.following_revision()?;
        let session = self.catalogs[index].session.worker_copy();
        self.catalogs[index].revision = revision;
        self.next_revision = revision;
        let token = CatalogWorkToken {
            owner: Arc::clone(&self.identity),
            catalog: id,
            revision,
        };
        Ok((token, session))
    }

    /// A progress event is current only for the catalog operation that emitted
    /// it. Switching the inspected catalog has no effect on this identity.
    pub fn is_current_work(&self, token: &CatalogWorkToken) -> bool {
        self.work_index(token).is_some()
    }

    /// Accept a completed metadata operation only into its original draft and
    /// catalog revision. A stale result returns false without changing anything;
    /// invalid returned metadata is an error and preserves the previous state.
    pub fn complete_catalog_work(
        &mut self,
        token: CatalogWorkToken,
        session: Session,
    ) -> io::Result<bool> {
        let Some(index) = self.work_index(&token) else {
            return Ok(false);
        };
        session.require_dat()?;
        if session.plan.catalog() != self.catalogs[index].session.plan.catalog() {
            return Err(invalid("The worker returned a different catalog"));
        }
        check_plans(self.catalogs.iter().enumerate().map(|(position, catalog)| {
            if position == index {
                &session.plan
            } else {
                &catalog.session.plan
            }
        }))?;
        write_batch(
            self.catalogs.iter().enumerate().map(|(position, catalog)| {
                let candidate = if position == index {
                    &session
                } else {
                    &catalog.session
                };
                (&candidate.plan, candidate.region().map(Region::label))
            }),
            io::sink(),
        )?;
        let revision = self.following_revision()?;
        self.catalogs[index].session = session;
        self.catalogs[index].revision = revision;
        self.next_revision = revision;
        Ok(true)
    }

    fn work_index(&self, token: &CatalogWorkToken) -> Option<usize> {
        if !Arc::ptr_eq(&self.identity, &token.owner) {
            return None;
        }
        self.catalogs
            .iter()
            .position(|catalog| catalog.id == token.catalog && catalog.revision == token.revision)
    }

    fn following_revision(&self) -> io::Result<u64> {
        self.next_revision
            .checked_add(1)
            .ok_or_else(revisions_exhausted)
    }

    /// Rows retain their catalog identity even when names and local indices match.
    pub fn review_rows<'a>(
        &'a self,
        preferences: Option<&'a SourcePreferences>,
    ) -> impl Iterator<Item = BatchReviewRow<'a>> {
        self.catalogs
            .iter()
            .filter(|catalog| {
                self.selection == BatchSelection::All
                    || self.selection == BatchSelection::Catalog(catalog.id)
            })
            .flat_map(move |catalog| {
                catalog
                    .session
                    .review_rows_with_preferences(preferences)
                    .map(move |row| BatchReviewRow {
                        catalog: catalog.id,
                        row,
                    })
            })
    }

    /// Aggregate over the whole batch, independently of the active detail view.
    pub fn summary(&self) -> BatchSummary {
        let mut summary = BatchSummary {
            catalogs: self.catalogs.len(),
            ..BatchSummary::default()
        };
        for row in self
            .catalogs
            .iter()
            .flat_map(|catalog| catalog.session.review_rows())
        {
            if row.index.is_none() {
                summary.warnings += 1;
                continue;
            }
            summary.components += 1;
            if row.skipped {
                summary.skipped += 1;
            } else if row.provider.is_some() {
                summary.with_sources += 1;
            } else {
                summary.without_sources += 1;
            }
            if !row.skipped
                && (row.review_reason.is_some()
                    || row.source_review.is_some()
                    || row.discovery_needs_review)
            {
                summary.needs_review += 1;
            }
        }
        summary
    }

    /// Freeze effective region/source choices. This is not a download approval.
    pub fn snapshot(&self) -> io::Result<BatchSnapshot> {
        if self.catalogs.is_empty() {
            return Err(invalid(
                "Add a catalog before exporting or reviewing a batch",
            ));
        }
        check_plans(
            self.catalogs
                .iter()
                .map(|catalog| catalog.session.effective_plan()),
        )?;
        // Hash and bound borrowed plans before allocating the frozen copy. A
        // future draft edit cannot force an unbounded clone before rejection.
        let mut digest = DigestWriter(Sha256::new());
        write_batch(
            self.catalogs.iter().map(|catalog| {
                (
                    catalog.session.effective_plan(),
                    catalog.session.region().map(Region::label),
                )
            }),
            &mut digest,
        )?;
        let plans: Vec<_> = self
            .catalogs
            .iter()
            .map(|catalog| BatchPlan {
                plan: catalog.session.effective_plan().clone(),
                region: catalog
                    .session
                    .region()
                    .map(|region| region.label().to_owned()),
            })
            .collect();
        Ok(BatchSnapshot {
            plans,
            fingerprint: BatchFingerprint(hex::encode(digest.0.finalize())),
        })
    }

    /// Export portable metadata without approving or changing a destination.
    pub fn export_plan(&self, path: &Path) -> io::Result<()> {
        if self.catalogs.is_empty() {
            return Err(invalid("Add a catalog before exporting a batch"));
        }
        check_plans(
            self.catalogs
                .iter()
                .map(|catalog| catalog.session.effective_plan()),
        )?;
        save_batch(
            self.catalogs.iter().map(|catalog| {
                (
                    catalog.session.effective_plan(),
                    catalog.session.region().map(Region::label),
                )
            }),
            path,
        )
    }

    /// Open a bounded batch or an existing single-catalog portable plan.
    pub fn open_plan(path: &Path) -> io::Result<Self> {
        Self::read_plan(File::open(path)?)
    }

    fn read_plan(input: impl Read) -> io::Result<Self> {
        let (definition, fingerprint) = ReviewedPlan::read_with_fingerprint(input)?;
        Self::from_definition(definition, Some(fingerprint))
    }

    pub(super) fn from_definition(
        definition: ReviewedPlan,
        fingerprint: Option<String>,
    ) -> io::Result<Self> {
        definition.as_borrowed().validate()?;
        let mut batch = Self::new();
        match definition {
            ReviewedPlan::Single(plan) => {
                batch.add_session(Session::new(plan, fingerprint))?;
            }
            ReviewedPlan::Batch(catalogs) => {
                // The shared reader already checked the complete batch's
                // identity and resource limits. Region labels are application
                // state and must still match the original catalog's set names.
                for entry in catalogs {
                    let mut session = Session::new(entry.plan, None);
                    let id = session.plan.catalog().sha256.parse()?;
                    if let Some(label) = entry.region {
                        let region = session
                            .regions()
                            .iter()
                            .copied()
                            .find(|region| region.label() == label)
                            .ok_or_else(|| {
                                invalid("The saved region is not available in this catalog")
                            })?;
                        session.set_region(Some(region))?;
                    }
                    let revision = batch.following_revision()?;
                    batch.catalogs.push(BatchCatalog {
                        id,
                        session,
                        mirror_offer: None,
                        revision,
                    });
                    batch.next_revision = revision;
                }
            }
        }
        Ok(batch)
    }
}

/// Identity of an exact frozen batch; distinct from a DAT content identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BatchFingerprint(String);

impl BatchFingerprint {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub struct BatchSnapshot {
    plans: Vec<BatchPlan>,
    fingerprint: BatchFingerprint,
}

impl BatchSnapshot {
    pub fn fingerprint(&self) -> &BatchFingerprint {
        &self.fingerprint
    }

    pub fn catalog_count(&self) -> usize {
        self.plans.len()
    }

    pub(crate) fn into_catalogs(self) -> Vec<BatchPlan> {
        self.plans
    }

    pub fn export_plan(&self, path: &Path) -> io::Result<()> {
        save_batch(
            self.plans
                .iter()
                .map(|entry| (&entry.plan, entry.region.as_deref())),
            path,
        )
    }
}

struct DigestWriter(Sha256);

impl Write for DigestWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn revisions_exhausted() -> io::Error {
    io::Error::other("This draft cannot accept another catalog revision")
}

fn missing_catalog() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "This catalog is not in the batch")
}

#[cfg(test)]
mod tests;
