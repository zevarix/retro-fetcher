//! An inspection result can be proposed for a separate, reviewed copy. It does
//! not change the original verifier, run journal, Handoff or sharing intent.
use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};

use super::copy_receipt;
use super::inspection::{ArchiveInspection, Evidence, LockedRun, RunSnapshot, SourceFile};
use crate::directory::DirectoryAnchor;
use crate::download::{
    BatchVerifiedHandoff, DesktopDestination, RowOutcome, metadata_if_present, portable_component,
};
use crate::run_plan::{BatchRowId, RunView};
use crate::verification::check_stopped;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CopyConsent {
    Original,
    Alternate,
    PreviouslyUnselected,
}

/// Exact reviewed mapping, also recorded in the local receipt. The row numbers
/// are one-based in this run. The two identities are local to the frozen catalog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveCopyEntry {
    pub row: usize,
    pub target_row: usize,
    pub origin: BatchRowId,
    pub target: BatchRowId,
    pub requested: String,
    pub name: String,
    pub length: u64,
    pub expanded: u64,
    pub sha256: String,
    pub archive_sha256: String,
    pub consent: CopyConsent,
}

impl ArchiveCopyEntry {
    fn from_inspection(item: &ArchiveInspection) -> io::Result<Self> {
        let found = item
            .result
            .as_ref()
            .map_err(|reason| io::Error::other(reason.clone()))?;
        let consent = match (item.origin == found.target, found.target_outcome) {
            (true, RowOutcome::Failed) => CopyConsent::Original,
            (false, RowOutcome::Failed) => CopyConsent::Alternate,
            (false, RowOutcome::Unresolved) => CopyConsent::PreviouslyUnselected,
            _ => {
                return Err(io::Error::other(
                    "This target is no longer eligible for recovery.",
                ));
            }
        };
        if item.origin.catalog != found.target.catalog
            || !portable_component(&found.target_name, 255)
        {
            return Err(io::Error::other(
                "This target needs one safe file name in the same catalog.",
            ));
        }
        Ok(Self {
            row: item.row,
            target_row: found.target_row,
            origin: item.origin,
            target: found.target,
            requested: item.requested.clone(),
            name: found.target_name.clone(),
            length: found.length,
            expanded: found.expanded,
            sha256: found.sha256.clone(),
            archive_sha256: found.archive_sha256.clone(),
            consent,
        })
    }
}

/// User decision for one observed mapping, never supplied by a saved plan.
#[derive(Clone)]
pub struct ArchiveCopyChoice {
    entry: ArchiveCopyEntry,
    evidence: Evidence,
}

impl ArchiveCopyChoice {
    pub fn new(
        item: &ArchiveInspection,
        confirm_alternate: bool,
        acknowledge_unselected: bool,
    ) -> io::Result<Self> {
        let entry = ArchiveCopyEntry::from_inspection(item)?;
        if entry.consent != CopyConsent::Original && !confirm_alternate {
            return Err(io::Error::other(
                "Confirm this different revision individually.",
            ));
        }
        if entry.consent == CopyConsent::PreviouslyUnselected && !acknowledge_unselected {
            return Err(io::Error::other(
                "Acknowledge that this target was never selected for download.",
            ));
        }
        let found = item
            .result
            .as_ref()
            .map_err(|reason| io::Error::other(reason.clone()))?;
        Ok(Self {
            entry,
            evidence: found.evidence.clone(),
        })
    }
}

/// Frozen review, kept in memory only. The chosen parent remains anchored.
/// The source workspace lock is reacquired only for actual apply.
pub struct ArchiveCopyReview {
    snapshot: Arc<RunSnapshot>,
    parent: DirectoryAnchor,
    child: String,
    payload: PathBuf,
    entries: Vec<ArchiveCopyEntry>,
    files: Vec<SourceFile>,
    bytes: u64,
}

impl ArchiveCopyReview {
    pub fn payload(&self) -> &Path {
        &self.payload
    }

    pub fn entries(&self) -> &[ArchiveCopyEntry] {
        &self.entries
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    fn check_destination(&self, layout: &DesktopDestination) -> io::Result<()> {
        outside_run(&self.parent, layout)?;
        if metadata_if_present(&self.parent.path().join(&self.child))?.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "The reviewed recovery folder already exists. Recheck existing copies or choose another parent.",
            ));
        }
        if available_bytes(&self.parent)? < self.bytes {
            return Err(io::Error::other(
                "Insufficient space for the reviewed copies. Choose another parent.",
            ));
        }
        self.parent.verify_current()
    }

    fn validate(
        &self,
        locked: &LockedRun<'_, '_>,
        stage: Option<&DirectoryAnchor>,
        stopped: &AtomicBool,
        progress: impl FnMut(usize),
    ) -> io::Result<()> {
        let selected = self
            .entries
            .iter()
            .map(|entry| entry.row)
            .collect::<Vec<_>>();
        let results = locked.scan(
            &selected,
            stage.map(|stage| (stage, self.entries.as_slice())),
            stopped,
            progress,
        )?;
        for ((item, expected), file) in results.iter().zip(&self.entries).zip(&self.files) {
            if ArchiveCopyEntry::from_inspection(item)? != *expected
                || !item
                    .result
                    .as_ref()
                    .is_ok_and(|found| found.evidence.file == *file)
            {
                return Err(io::Error::other(
                    "A source or its matching identity changed. Inspect again.",
                ));
            }
        }
        Ok(())
    }
}

/// Keep the native path separate so a diagnostic never becomes a copyable path.
#[derive(Clone, Debug)]
pub struct ArchiveCopyIssue {
    pub folder: PathBuf,
    pub message: String,
}

/// Only independently reverified targets count. Handoff is checked separately.
#[derive(Clone, Debug)]
pub struct ArchiveCopyReport {
    pub parent: PathBuf,
    pub payloads: Vec<PathBuf>,
    pub verified: usize,
    pub issues: Vec<ArchiveCopyIssue>,
    pub(super) origins: HashSet<BatchRowId>,
}

impl ArchiveCopyReport {
    pub(super) fn record_issue(&mut self, folder: &Path, message: String) {
        self.issues.push(ArchiveCopyIssue {
            folder: folder.to_owned(),
            message,
        });
    }

    /// A fresh Handoff can include files that were added since the failed
    /// attempt. Count a target once regardless of which folder supplies it.
    pub fn combined_count(&self, original: &BatchVerifiedHandoff) -> usize {
        let mut targets = self.origins.clone();
        targets.extend(original.verified_origins.iter().copied());
        targets.len()
    }
}

pub(crate) fn review(
    run: &RunView<'_>,
    layout: &DesktopDestination,
    fingerprint: &str,
    parent: &Path,
    choices: &[ArchiveCopyChoice],
    stopped: &AtomicBool,
    progress: impl FnMut(usize),
) -> io::Result<ArchiveCopyReview> {
    let locked = LockedRun::open(run, &layout.workspace, fingerprint, stopped)?;
    let Some(first) = choices.first() else {
        return Err(io::Error::other("Choose the exact copies to review."));
    };
    if choices.len() > run.len() || first.evidence.run != locked.snapshot {
        return Err(io::Error::other("The saved run changed. Inspect again."));
    }
    let parent = DirectoryAnchor::open(&std::path::absolute(parent)?)?;
    let mut ordered = choices.iter().collect::<Vec<_>>();
    ordered.sort_unstable_by_key(|choice| choice.entry.row);
    let mut names = HashSet::new();
    let mut targets = HashSet::new();
    let mut bytes = 0u64;
    let mut entries = Vec::with_capacity(choices.len());
    let mut files = Vec::with_capacity(choices.len());
    for choice in ordered {
        check_stopped(stopped)?;
        if !Arc::ptr_eq(&first.evidence.run, &choice.evidence.run) {
            return Err(io::Error::other("Choose mappings from one inspection."));
        }
        let entry = &choice.entry;
        if !targets.insert(entry.target) || !names.insert(entry.name.to_uppercase()) {
            return Err(io::Error::other(
                "Two choices have the same target or a conflicting file name.",
            ));
        }
        bytes = bytes
            .checked_add(entry.length)
            .ok_or_else(|| io::Error::other("Copy size overflow"))?;
        entries.push(entry.clone());
        files.push(choice.evidence.file);
    }
    let child = copy_receipt::child_name(fingerprint, &entries)?;
    let review = ArchiveCopyReview {
        snapshot: Arc::clone(&locked.snapshot),
        payload: parent.path().join(&child).join("files"),
        parent,
        child,
        entries,
        files,
        bytes,
    };
    review.check_destination(layout)?;
    review.validate(&locked, None, stopped, progress)?;
    review.check_destination(layout)?;
    Ok(review)
}

pub(crate) fn create(
    run: &RunView<'_>,
    layout: &DesktopDestination,
    fingerprint: &str,
    review: &ArchiveCopyReview,
    stopped: &AtomicBool,
    mut progress: impl FnMut(usize),
) -> io::Result<ArchiveCopyReport> {
    let locked = LockedRun::open(run, &layout.workspace, fingerprint, stopped)?;
    if review.snapshot != locked.snapshot {
        return Err(io::Error::other("The saved run changed. Inspect again."));
    }
    locked.check_sources(&review.entries, &review.files, stopped)?;
    review.check_destination(layout)?;
    check_stopped(stopped)?;
    let child = review.parent.create_subdir(&review.child)?;
    let mut apply = || {
        let stage = child.create_subdir("staging")?;
        review.validate(&locked, Some(&stage), stopped, &mut progress)?;
        let verified = copy_receipt::verify(&stage, run, &review.entries, stopped)?;
        locked.check_sources(&review.entries, &review.files, stopped)?;
        locked.verify()?;
        outside_run(&review.parent, layout)?;
        check_stopped(stopped)?;
        copy_receipt::publish(
            &review.parent,
            &child,
            stage,
            verified,
            fingerprint,
            &review.entries,
            stopped,
        )
    };
    apply().map_err(|error| {
        io::Error::new(
            error.kind(),
            format!(
                "{error} Check the retained recovery folder at {:?} before retrying.",
                child.path()
            ),
        )
    })?;

    // Publication is irreversible at this point. A failed or stopped readback
    // cannot imply the folder was never published, nor license a retry.
    let report = recheck_locked(
        &locked,
        run,
        fingerprint,
        &review.parent,
        stopped,
        |count| {
            // Each phase is bounded to 100,000 rows. Do not reset progress
            // at the transition from staging to checking all published sets.
            progress(review.entries.len() + count);
        },
    )
    .map_err(|error| {
        io::Error::new(
            error.kind(),
            format!(
                "Copies were published at {:?}. Recheck this recovery parent. {error}",
                review.payload()
            ),
        )
    })?;
    // Checking a previous set successfully cannot certify this operation.
    child.verify_current()?;
    if !report.payloads.contains(&review.payload)
        || review
            .entries
            .iter()
            .any(|entry| !report.origins.contains(&entry.target))
    {
        return Err(io::Error::other(format!(
            "Could not verify the newly published copies at {:?}. Recheck the parent folder.",
            review.payload()
        )));
    }
    Ok(report)
}

pub(crate) fn recheck(
    run: &RunView<'_>,
    layout: &DesktopDestination,
    fingerprint: &str,
    parent: &Path,
    stopped: &AtomicBool,
    progress: impl FnMut(usize),
) -> io::Result<ArchiveCopyReport> {
    let locked = LockedRun::open(run, &layout.workspace, fingerprint, stopped)?;
    let parent = DirectoryAnchor::open(&std::path::absolute(parent)?)?;
    outside_run(&parent, layout)?;
    recheck_locked(&locked, run, fingerprint, &parent, stopped, progress)
}

fn recheck_locked(
    locked: &LockedRun<'_, '_>,
    run: &RunView<'_>,
    fingerprint: &str,
    parent: &DirectoryAnchor,
    stopped: &AtomicBool,
    progress: impl FnMut(usize),
) -> io::Result<ArchiveCopyReport> {
    let report = copy_receipt::recheck(
        parent,
        run,
        &locked.snapshot.status,
        fingerprint,
        stopped,
        progress,
    )?;
    locked.verify()?;
    check_stopped(stopped)?;
    Ok(report)
}

fn outside_run(parent: &DirectoryAnchor, layout: &DesktopDestination) -> io::Result<()> {
    parent.verify_current()?;
    let folder = layout.output.as_deref().unwrap_or(&layout.workspace);
    // Compare actual ancestors, including the resolved parent itself. Merely
    // comparing path text would miss case aliases and redirected parents.
    let canonical = parent.path().canonicalize()?;
    parent.verify_path(&canonical)?;
    let source = same_file::Handle::from_path(folder)?;
    for ancestor in canonical.ancestors() {
        // An existing recovery set must also stay isolated. Adding a new
        // child inside it would invalidate its exact payload inventory.
        if ancestor
            .file_name()
            .and_then(|v| v.to_str())
            .is_some_and(|name| name.starts_with("recovery-"))
            && metadata_if_present(&ancestor.join("recovery.json"))?.is_some()
        {
            return Err(io::Error::other(
                "Choose the parent folder outside existing recovery sets.",
            ));
        }
        if same_file::Handle::from_path(ancestor)? == source {
            return Err(io::Error::other(
                "Choose a recovery parent outside the download folder.",
            ));
        }
    }
    parent.verify_current()
}

#[cfg(unix)]
fn available_bytes(parent: &DirectoryAnchor) -> io::Result<u64> {
    let info = rustix::fs::statvfs(parent.path())?;
    info.f_bavail
        .checked_mul(info.f_frsize)
        .ok_or_else(|| io::Error::other("Free space exceeds the supported range"))
}

#[cfg(windows)]
fn available_bytes(parent: &DirectoryAnchor) -> io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let mut path = parent
        .extended_path()?
        .as_os_str()
        .encode_wide()
        .collect::<Vec<_>>();
    path.push(0);
    let mut bytes = 0;
    // The path is a live, nul-terminated extended Windows path. Only the
    // caller's available byte count is requested, in a writable u64.
    if unsafe {
        GetDiskFreeSpaceExW(
            path.as_ptr(),
            &mut bytes,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests;
