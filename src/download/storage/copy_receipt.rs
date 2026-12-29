//! The receipt records intent before publication. A folder named "files" is
//! the commit point. Neither is proof of success without a fresh byte check.
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::copies::{ArchiveCopyEntry, ArchiveCopyReport, CopyConsent};
use super::{DirectoryIdentity, FileVersion, Identity, directory_identity, identity};
use crate::directory::DirectoryAnchor;
use crate::download::{RecoveryFailure, RowOutcome, WorkspaceStatus, portable_component};
use crate::plan::read_metadata_bytes;
use crate::run_plan::{RunRow, RunView};
use crate::verification::{PreparedDownload, SevenZipBudget, check_stopped};

const RECEIPT: &str = "recovery.json";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    version: u32,
    plan_sha256: String,
    entries: Vec<ArchiveCopyEntry>,
}

fn prefix(fingerprint: &str) -> io::Result<String> {
    if fingerprint.len() != 64 || !fingerprint.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(io::Error::other("Expected the saved plan SHA-256"));
    }
    Ok(format!("recovery-{}-", &fingerprint[..16]))
}

pub(super) fn child_name(fingerprint: &str, entries: &[ArchiveCopyEntry]) -> io::Result<String> {
    let encoded = serde_json::to_vec(entries)?;
    // Leave room for the version and plan identity in the bounded receipt.
    if encoded.len() > 64 * 1024 * 1024 - 256 {
        return Err(io::Error::other(
            "Review fewer copies to fit the recovery receipt.",
        ));
    }
    let digest = Sha256::digest(encoded);
    Ok(format!(
        "{}{}",
        prefix(fingerprint)?,
        hex::encode(&digest[..16])
    ))
}

struct CheckedFile {
    identity: Identity,
    version: FileVersion,
}

impl CheckedFile {
    fn read(file: &File) -> io::Result<Self> {
        let identity = identity(file)?;
        if identity.links != 1 {
            return Err(io::Error::other("A recovered file has multiple links"));
        }
        Ok(Self {
            identity,
            version: FileVersion::read(file)?,
        })
    }

    fn check(&self, folder: &DirectoryAnchor, name: &str) -> io::Result<()> {
        let file = folder.open_checked_file(name.as_ref())?;
        if identity(&file)? != self.identity || FileVersion::read(&file)? != self.version {
            return Err(io::Error::other(
                "A recovered file changed during verification",
            ));
        }
        Ok(())
    }
}

fn verify_file(
    folder: &DirectoryAnchor,
    target: RunRow<'_>,
    entry: &ArchiveCopyEntry,
    stopped: &AtomicBool,
) -> io::Result<CheckedFile> {
    if target.origin != entry.target
        || target.rom.name != entry.name
        || !portable_component(&entry.name, 255)
        || target.rom.size != Some(entry.length)
        || !target
            .rom
            .hashes
            .sha256
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case(&entry.sha256))
    {
        return Err(io::Error::other(
            "Recovery target differs from the saved catalog",
        ));
    }
    let file = folder.open_checked_file(entry.name.as_ref())?;
    let checked = CheckedFile::read(&file)?;
    PreparedDownload::from_file(file, None, stopped)?.write_verified(
        target.rom,
        &mut io::sink(),
        stopped,
        &mut SevenZipBudget::default(),
    )?;
    checked.check(folder, &entry.name)?;
    Ok(checked)
}

fn check_inventory(folder: &DirectoryAnchor, entries: &[ArchiveCopyEntry]) -> io::Result<()> {
    let mut names: HashSet<_> = entries.iter().map(|e| e.name.as_str()).collect();
    for file in fs::read_dir(folder.path())? {
        let name = file?.file_name();
        if !name.to_str().is_some_and(|s| names.remove(s)) {
            return Err(io::Error::other("Unexpected content in the copy folder"));
        }
    }
    if !names.is_empty() {
        return Err(io::Error::other("Missing files in the copy folder"));
    }
    folder.verify_current()
}

pub(super) struct VerifiedStage(Vec<CheckedFile>);

pub(super) fn verify(
    stage: &DirectoryAnchor,
    run: &RunView<'_>,
    entries: &[ArchiveCopyEntry],
    stopped: &AtomicBool,
) -> io::Result<VerifiedStage> {
    let rows: Vec<_> = run.rows().collect();
    let mut checked = Vec::with_capacity(entries.len());
    for entry in entries {
        let target = row(&rows, entry.target_row)?;
        checked.push(verify_file(stage, target, entry, stopped)?);
    }
    check_inventory(stage, entries)?;
    Ok(VerifiedStage(checked))
}

pub(super) fn publish(
    parent: &DirectoryAnchor,
    child: &DirectoryAnchor,
    stage: DirectoryAnchor,
    verified: VerifiedStage,
    fingerprint: &str,
    entries: &[ArchiveCopyEntry],
    stopped: &AtomicBool,
) -> io::Result<()> {
    let path = parent.path().join(child_name(fingerprint, entries)?);
    child.verify_path(&path)?;
    let receipt = Receipt {
        version: 1,
        plan_sha256: fingerprint.to_owned(),
        entries: entries.to_vec(),
    };
    let mut file = child.create_file(RECEIPT)?;
    let data = serde_json::to_vec(&receipt)?;
    file.write_all(&data)?;
    file.sync_all()?;
    let file_id = identity(&file)?;
    drop(file);
    let saved = child.open_checked_file(RECEIPT.as_ref())?;
    let receipt_stamp = CheckedFile::read(&saved)?;
    if receipt_stamp.identity != file_id || read_metadata_bytes(&saved)? != data {
        return Err(io::Error::other(
            "Recovery receipt changed before publication",
        ));
    }
    for (file, entry) in verified.0.iter().zip(entries) {
        check_stopped(stopped)?;
        file.check(&stage, &entry.name)?;
    }
    check_inventory(&stage, entries)?;
    parent.verify_current()?;
    child.verify_path(&path)?;
    receipt_stamp.check(child, RECEIPT)?;
    check_stopped(stopped)?;
    child.publish_staging(stage)
}

fn row<'a>(rows: &[RunRow<'a>], ordinal: usize) -> io::Result<RunRow<'a>> {
    ordinal
        .checked_sub(1)
        .and_then(|i| rows.get(i))
        .copied()
        .ok_or_else(|| io::Error::other("Recovery references an unknown catalog row"))
}

fn validate_mapping<'a>(
    rows: &[RunRow<'a>],
    status: &WorkspaceStatus,
    entry: &ArchiveCopyEntry,
) -> io::Result<RunRow<'a>> {
    let source = row(rows, entry.row)?;
    let target = row(rows, entry.target_row)?;
    let from = &status.rows[source.ordinal - 1];
    let to = &status.rows[target.ordinal - 1];
    let valid_consent = matches!(
        (entry.consent, source.origin == target.origin, to.outcome),
        (CopyConsent::Original, true, RowOutcome::Failed)
            | (CopyConsent::Alternate, false, RowOutcome::Failed)
            | (
                CopyConsent::PreviouslyUnselected,
                false,
                RowOutcome::Unresolved
            )
    );
    if source.origin != entry.origin
        || source.origin.catalog != target.origin.catalog
        || from.origin != Some(source.origin)
        || to.origin != Some(target.origin)
        || from.outcome != RowOutcome::Failed
        || from.failure_kind != Some(RecoveryFailure::Verification)
        || source.rom.name != entry.requested
        || source.rom.region_excluded
        || source.rom.skipped
        || source.rom.review_reason().is_some()
        || source.rom.source.is_none()
        || target.rom.skipped
        || (to.outcome == RowOutcome::Unresolved) != target.rom.source.is_none()
        || target.rom.region_excluded
        || target.rom.review_reason().is_some()
        || entry.expanded > 256 * 1024 * 1024
        || entry.expanded <= entry.length
        || entry.length == 0
        || entry.archive_sha256.len() != 64
        || !entry.archive_sha256.bytes().all(|b| b.is_ascii_hexdigit())
        || !valid_consent
    {
        return Err(io::Error::other(
            "Mapping is no longer eligible in this saved run",
        ));
    }
    Ok(target)
}

fn read_set(
    child: &DirectoryAnchor,
    fingerprint: &str,
    remaining_bytes: &mut u64,
    remaining_rows: &mut usize,
) -> io::Result<(DirectoryAnchor, Receipt, CheckedFile)> {
    let file = child.open_checked_file(RECEIPT.as_ref())?;
    let stamp = CheckedFile::read(&file)?;
    if stamp.version.bytes > *remaining_bytes || *remaining_rows == 0 {
        return Err(io::Error::other("Recovery metadata limit exceeded"));
    }
    // Charge the declared length even when parsing fails. Never let a
    // growing or invalid receipt bypass the aggregate read limit.
    *remaining_bytes -= stamp.version.bytes;
    let raw = read_metadata_bytes(file.take(stamp.version.bytes))?;
    if raw.len() as u64 != stamp.version.bytes {
        return Err(io::Error::other("Incomplete recovery receipt"));
    }
    let receipt: Receipt = serde_json::from_slice(&raw)?;
    stamp.check(child, RECEIPT)?;
    let entries = &receipt.entries;
    *remaining_rows = remaining_rows
        .checked_sub(entries.len())
        .ok_or_else(|| io::Error::other("Recovery mapping limit exceeded"))?;
    let mut names = HashSet::new();
    let mut targets = HashSet::new();
    if receipt.version != 1
        || receipt.plan_sha256 != fingerprint
        || entries.is_empty()
        || entries.windows(2).any(|pair| pair[0].row >= pair[1].row)
        || entries
            .iter()
            .any(|entry| !targets.insert(entry.target) || !names.insert(entry.name.to_uppercase()))
        || child.path().file_name() != Some(child_name(fingerprint, entries)?.as_ref())
    {
        return Err(io::Error::other(
            "Recovery receipt does not match this run and folder",
        ));
    }
    let folder = DirectoryAnchor::open(&child.path().join("files"))?;
    child.verify_current()?;
    Ok((folder, receipt, stamp))
}

/// Save facts rather than live handles for every file and directory in a
/// potentially large recovery parent. No set is credited until all hashing
/// and progress callbacks have finished, including callbacks for later sets.
struct CheckedSet {
    path: PathBuf,
    child_id: DirectoryIdentity,
    folder_id: DirectoryIdentity,
    receipt: CheckedFile,
    entries: Vec<ArchiveCopyEntry>,
    checked: Vec<(usize, CheckedFile)>,
}

impl CheckedSet {
    fn reconcile(self, report: &mut ArchiveCopyReport, stopped: &AtomicBool) -> io::Result<()> {
        let child = DirectoryAnchor::open(&self.path)?;
        let folder = DirectoryAnchor::open(&self.path.join("files"))?;
        if directory_identity(child.path())? != self.child_id
            || directory_identity(folder.path())? != self.folder_id
        {
            return Err(io::Error::other(
                "A recovery directory changed during recheck",
            ));
        }
        self.receipt.check(&child, RECEIPT)?;
        let mut valid = Vec::with_capacity(self.checked.len());
        for (index, stamp) in self.checked {
            check_stopped(stopped)?;
            let entry = &self.entries[index];
            match stamp.check(&folder, &entry.name) {
                Ok(()) => valid.push(entry.target),
                Err(e) => report.issues.push(format!(
                    "Target #{} changed during recheck in {:?}. {e}",
                    entry.target_row, self.path
                )),
            }
        }
        let complete = match check_inventory(&folder, &self.entries) {
            Ok(()) => valid.len() == self.entries.len(),
            Err(e) => {
                report
                    .issues
                    .push(format!("Check the contents of {:?}. {e}", self.path));
                false
            }
        };
        self.receipt.check(&child, RECEIPT)?;
        folder.verify_current()?;
        child.verify_current()?;
        report.origins.extend(valid);
        if complete {
            report.payloads.push(folder.path().to_owned());
        }
        Ok(())
    }
}

pub(super) fn recheck(
    parent: &DirectoryAnchor,
    run: &RunView<'_>,
    status: &WorkspaceStatus,
    fingerprint: &str,
    stopped: &AtomicBool,
    mut progress: impl FnMut(usize),
) -> io::Result<ArchiveCopyReport> {
    let prefix = prefix(fingerprint)?;
    let rows: Vec<_> = run.rows().collect();
    let mut report = ArchiveCopyReport {
        parent: parent.path().to_owned(),
        payloads: Vec::new(),
        verified: 0,
        origins: HashSet::new(),
        issues: Vec::new(),
    };
    let mut checked_sets = Vec::new();
    let mut count = 0;
    let mut remaining_bytes = 64 * 1024 * 1024u64;
    let mut remaining_rows = 100_000;
    let mut sets = Vec::new();
    for item in fs::read_dir(parent.path())? {
        check_stopped(stopped)?;
        let item = item?;
        if item
            .file_name()
            .to_str()
            .is_some_and(|s| s.starts_with(&prefix))
        {
            if sets.len() >= 4096 {
                return Err(io::Error::other("Too many recovery folders to recheck"));
            }
            sets.push(item.path());
        }
    }
    sets.sort();
    for path in sets {
        check_stopped(stopped)?;
        let result = DirectoryAnchor::open(&path).and_then(|child| {
            let (folder, receipt, stamp) = read_set(
                &child,
                fingerprint,
                &mut remaining_bytes,
                &mut remaining_rows,
            )?;
            let set = CheckedSet {
                path: path.clone(),
                child_id: directory_identity(child.path())?,
                folder_id: directory_identity(folder.path())?,
                receipt: stamp,
                checked: Vec::with_capacity(receipt.entries.len()),
                entries: receipt.entries,
            };
            Ok::<_, io::Error>((child, folder, set))
        });
        let (child, folder, mut set) = match result {
            Ok(v) => v,
            Err(e) => {
                report
                    .issues
                    .push(format!("Incomplete or invalid recovery at {path:?}. {e}"));
                continue;
            }
        };
        for (index, entry) in set.entries.iter().enumerate() {
            check_stopped(stopped)?;
            let result = validate_mapping(&rows, status, entry)
                .and_then(|target| verify_file(&folder, target, entry, stopped));
            match result {
                Ok(stamp) => set.checked.push((index, stamp)),
                Err(e) => {
                    check_stopped(stopped)?;
                    report.issues.push(format!(
                        "Could not verify target #{} in {path:?}. {e}",
                        entry.target_row
                    ));
                }
            }
            count += 1;
            progress(count);
        }
        child.verify_current()?;
        folder.verify_current()?;
        checked_sets.push(set);
    }
    for set in checked_sets {
        check_stopped(stopped)?;
        let path = set.path.clone();
        if let Err(e) = set.reconcile(&mut report, stopped) {
            check_stopped(stopped)?;
            report
                .issues
                .push(format!("Recovery changed at {path:?}. {e}"));
        }
    }
    parent.verify_current()?;
    report.verified = report.origins.len();
    Ok(report)
}
