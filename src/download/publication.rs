//! Publish only verified data into the user-visible download folder.

use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use sha2::{Digest, Sha256};

use crate::directory::DirectoryAnchor;
use crate::plan::{Hashes, PlanKind, ProviderLocator, Rom};
use crate::run_plan::{RunRow, RunView};
use crate::torrent::TorrentFile;
use crate::verification::{PreparedDownload, SevenZipBudget, check_stopped};

use super::{anchored_parents, ensure_directory, portable_relative_path, recovery};

pub(super) struct Publication {
    root: DirectoryAnchor,
    records: DirectoryAnchor,
}

#[cfg(test)]
thread_local! {
    static EXISTING_FILE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Reject conflicting portable output names before creating a destination.
/// The case-folded keys are a conservative portability policy, not physical
/// filesystem identity. Publication still qualifies native parents and bytes.
pub(crate) fn preflight(run: &RunView<'_>) -> io::Result<()> {
    let mut paths = BTreeMap::<String, OutputClaim<'_>>::new();
    for row in run.rows() {
        let rom = row.rom;
        if rom.skipped || row.plan.kind().review_reason(rom).is_some() {
            continue;
        }
        let Some(source) = rom.source.as_ref() else {
            continue;
        };
        let name = match source {
            ProviderLocator::BitTorrent(file) => file.path.as_str(),
            _ => rom.name.as_str(),
        };
        output_path(name)?;
        let key = name.to_lowercase();
        if let Some(previous) = paths.get_mut(&key) {
            if !previous.include(row) {
                return Err(conflict(&previous.first, &row, name));
            }
        } else {
            paths.insert(
                key,
                OutputClaim {
                    first: row,
                    digests: digest_values(&rom.hashes),
                },
            );
        }
    }
    for (name, row) in &paths {
        for (separator, _) in name.match_indices('/') {
            if let Some(parent) = paths.get(&name[..separator]) {
                return Err(conflict(&parent.first, &row.first, name));
            }
        }
    }
    Ok(())
}

/// Inspect only this run's proposed paths. Existing bytes never acquire a
/// completion claim here; each admitted row is verified again when staged.
pub(super) fn check_destination(
    run: &RunView<'_>,
    output: &Path,
    workspace: &Path,
    stopped: &AtomicBool,
) -> io::Result<()> {
    let root = DirectoryAnchor::open(output)?;
    let legacy = super::metadata_if_present(&output.join("reviewed-plan.sha256"))?.is_some()
        || (super::metadata_if_present(&output.join("reviewed-plan.json"))?.is_some()
            && super::workspace_plan::open_workspace_run(output).is_ok());
    let mut torrent_checks = HashSet::new();
    let mut file_checks = HashSet::new();
    for row in run.rows() {
        check_stopped(stopped)?;
        if row.rom.skipped || row.plan.kind().review_reason(row.rom).is_some() {
            continue;
        }
        let Some(source) = &row.rom.source else {
            continue;
        };
        // Reuse an identical observation only inside this one review. Native
        // aliases and different digest/source expectations remain independent;
        // publication rechecks the current target at its own effect boundary.
        match source {
            ProviderLocator::BitTorrent(source) if !torrent_checks.insert(source) => continue,
            ProviderLocator::BitTorrent(_) => {}
            _ if !file_checks.insert((
                row.rom.name.as_str(),
                row.rom.size,
                digest_values(&row.rom.hashes),
                source,
            )) =>
            {
                continue;
            }
            _ => {}
        }
        let name = match source {
            ProviderLocator::BitTorrent(source) => &source.path,
            _ => &row.rom.name,
        };
        let relative = output_path(name)?;
        if legacy && reserved_legacy_path(&relative) {
            return Err(occupied(
                &relative,
                "the path is reserved for an existing run's recovery data",
            ));
        }
        let Some(parents) = existing_parents(&root, &relative)? else {
            continue;
        };
        let mut file = match recovery::open_regular(&root.path().join(&relative)) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(occupied(&relative, &error.to_string())),
        };
        match source {
            ProviderLocator::BitTorrent(source) => {
                let verified = if super::metadata_if_present(workspace)?.is_some() {
                    open_published_torrent(workspace, source, true, stopped)
                        .map_err(|error| existing_conflict(&relative, error))?
                } else {
                    None
                };
                if verified.is_none() {
                    return Err(occupied(
                        &relative,
                        "this run has no verification receipt for the existing original torrent file",
                    ));
                }
            }
            _ => {
                let expected = (row.plan.kind() == PlanKind::ArchiveFiles)
                    .then(|| super::transport_expectation(row.rom, source))
                    .transpose()?;
                verify_existing_file(
                    &mut file,
                    expected.as_ref().unwrap_or(row.rom),
                    &mut io::sink(),
                    stopped,
                )
                .map_err(|error| existing_conflict(&relative, error))?;
            }
        }
        for parent in parents {
            parent.verify_current()?;
        }
        root.verify_current()?;
    }
    root.verify_current()
}

fn occupied(relative: &Path, reason: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!(
            "Download path {relative:?} conflicts with existing content: {reason}. Preserve that content and choose another destination or review this run's output selection."
        ),
    )
}

fn existing_conflict(relative: &Path, error: io::Error) -> io::Error {
    if error.kind() == io::ErrorKind::Interrupted {
        error
    } else {
        occupied(relative, &error.to_string())
    }
}

fn reserved_legacy_path(relative: &Path) -> bool {
    let Some(first) = relative.iter().next().and_then(|part| part.to_str()) else {
        return true;
    };
    let first = first.to_ascii_lowercase();
    matches!(
        first.as_str(),
        "reviewed-plan.json"
            | "reviewed-plan.sha256"
            | "run.lock"
            | "downloads"
            | "verified"
            | "files"
            | "published-torrents"
    ) || first.starts_with("results-")
}

/// Open every existing parent as a real native directory. A missing component
/// means no target exists yet; a file, symlink or replaced parent is a conflict.
fn existing_parents(
    root: &DirectoryAnchor,
    relative: &Path,
) -> io::Result<Option<Vec<DirectoryAnchor>>> {
    root.verify_current()?;
    let mut parents = Vec::new();
    let mut path = root.path().to_owned();
    if let Some(parent) = relative.parent() {
        for component in parent {
            path.push(component);
            match DirectoryAnchor::open(&path) {
                Ok(anchor) => parents.push(anchor),
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(occupied(relative, &error.to_string())),
            }
        }
    }
    for parent in &parents {
        parent.verify_current()?;
    }
    root.verify_current()?;
    Ok(Some(parents))
}

fn verify_existing_file(
    file: &mut File,
    rom: &Rom,
    output: &mut impl Write,
    stopped: &AtomicBool,
) -> io::Result<()> {
    #[cfg(test)]
    EXISTING_FILE_READS.with(|reads| reads.set(reads.get() + 1));
    file.rewind()?;
    // None is deliberate: a final output is raw bytes, never a package to
    // unpack. A container holding the expected member cannot satisfy this file.
    PreparedDownload::from_file(file.try_clone()?, None, stopped)?.write_verified(
        rom,
        output,
        stopped,
        &mut SevenZipBudget::default(),
    )
}

fn conflict(first: &RunRow<'_>, second: &RunRow<'_>, name: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!(
            "Download path {name:?} conflicts between catalog {} row {} and catalog {} row {}. Review the output selection before starting.",
            first.origin.catalog,
            first.origin.row + 1,
            second.origin.catalog,
            second.origin.row + 1,
        ),
    )
}

/// Retain every known constraint for a shared ordinary output. Pairwise
/// comparison with only the first row is insufficient when digest sets overlap.
struct OutputClaim<'a> {
    first: RunRow<'a>,
    digests: [Option<&'a str>; 4],
}

impl<'a> OutputClaim<'a> {
    fn include(&mut self, row: RunRow<'a>) -> bool {
        match (&self.first.rom.source, &row.rom.source) {
            (
                Some(ProviderLocator::BitTorrent(first)),
                Some(ProviderLocator::BitTorrent(second)),
            ) => {
                return first == second;
            }
            (Some(ProviderLocator::BitTorrent(_)), _)
            | (_, Some(ProviderLocator::BitTorrent(_))) => {
                return false;
            }
            _ => {}
        }
        if self.first.rom.size != row.rom.size {
            return false;
        }
        let incoming = digest_values(&row.rom.hashes);
        let mut shared_strong_digest = false;
        for (index, (known, candidate)) in self.digests.iter().zip(incoming).enumerate() {
            if let (Some(known), Some(candidate)) = (known, candidate) {
                if !known.eq_ignore_ascii_case(candidate) {
                    return false;
                }
                shared_strong_digest |= index < 3;
            }
        }
        if !shared_strong_digest {
            return false;
        }
        for (known, candidate) in self.digests.iter_mut().zip(incoming) {
            if known.is_none() {
                *known = candidate;
            }
        }
        true
    }
}

fn digest_values(hashes: &Hashes) -> [Option<&str>; 4] {
    [
        hashes.md5.as_deref(),
        hashes.sha1.as_deref(),
        hashes.sha256.as_deref(),
        hashes.crc32.as_deref(),
    ]
}

impl Publication {
    pub(super) fn open(output: &Path, state: &Path) -> io::Result<Self> {
        let root = DirectoryAnchor::open(output)?;
        #[cfg(windows)]
        let root = DirectoryAnchor::open(&root.extended_path()?)?;
        let records = ensure_directory(&state.join("published-torrents"))?;
        root.verify_current()?;
        Ok(Self { root, records })
    }

    pub(super) fn publish_file(
        &self,
        name: &str,
        file: &mut File,
        stopped: &AtomicBool,
    ) -> io::Result<()> {
        self.publish(name, file, None, stopped)
    }

    /// Copy a currently verified ordinary output into this run's private
    /// staging file. Completion and Handoff remain local to the new run.
    pub(super) fn reuse_file(
        &self,
        rom: &Rom,
        output: &mut impl Write,
        stopped: &AtomicBool,
    ) -> io::Result<bool> {
        let relative = output_path(&rom.name)?;
        let Some(parents) = existing_parents(&self.root, &relative)? else {
            return Ok(false);
        };
        let path = self.root.path().join(&relative);
        let mut file = match recovery::open_regular(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(occupied(&relative, &error.to_string())),
        };
        let held = same_file::Handle::from_file(file.try_clone()?)?;
        verify_existing_file(&mut file, rom, output, stopped)
            .map_err(|error| existing_conflict(&relative, error))?;
        if same_file::Handle::from_file(recovery::open_regular(&path)?)? != held {
            return Err(occupied(
                &relative,
                "the file changed while it was being verified",
            ));
        }
        for parent in parents {
            parent.verify_current()?;
        }
        self.root.verify_current()?;
        Ok(true)
    }

    pub(super) fn publish_torrent(
        &self,
        source: &TorrentFile,
        file: &mut File,
        stopped: &AtomicBool,
    ) -> io::Result<()> {
        self.publish(&source.path, file, Some(self.record(source)?), stopped)
    }

    pub(super) fn recover_torrent(
        &self,
        source: &TorrentFile,
        cache: &DirectoryAnchor,
        stopped: &AtomicBool,
    ) -> io::Result<bool> {
        let record = self.record(source)?;
        let expected = record.digest.ok_or_else(|| io::Error::other(
            "The original torrent file has no publication receipt. Check the download workspace.",
        ))?;
        let relative = output_path(&source.path)?;
        let parents = anchored_parents(&self.root, &relative)?;
        if self.check_existing(&relative, &expected, stopped)? {
            for parent in parents {
                parent.verify_current()?;
            }
            return Ok(true);
        }
        let mut file = match crate::torrent::reopen_cache_member(cache, source) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        };
        if file.metadata()?.len() < source.size {
            return Ok(false);
        }
        self.publish(&source.path, &mut file, Some(record), stopped)?;
        Ok(true)
    }

    fn record(&self, source: &TorrentFile) -> io::Result<Receipt> {
        source.validate()?;
        let path = self
            .records
            .path()
            .join(format!("{}-{}.sha256", source.info_hash, source.index));
        self.records.verify_current()?;
        let digest = match recovery::open_regular(&path) {
            Ok(file) => {
                let mut bytes = Vec::new();
                file.take(33).read_to_end(&mut bytes)?;
                Some(
                    bytes
                        .try_into()
                        .map_err(|_| io::Error::other("Invalid torrent publication receipt"))?,
                )
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        self.records.verify_current()?;
        Ok(Receipt { path, digest })
    }

    fn check_existing(
        &self,
        relative: &Path,
        expected: &[u8; 32],
        stopped: &AtomicBool,
    ) -> io::Result<bool> {
        let path = self.root.path().join(relative);
        let mut file = match recovery::open_regular(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        };
        let digest = copy_digest(&mut file, &mut io::sink(), stopped, super::MAX_FILE_BYTES)?;
        self.root.verify_current()?;
        if &digest != expected {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("The download destination already has a different file at {relative:?}"),
            ));
        }
        Ok(true)
    }

    fn publish(
        &self,
        name: &str,
        file: &mut File,
        receipt: Option<Receipt>,
        stopped: &AtomicBool,
    ) -> io::Result<()> {
        let relative = output_path(name)?;
        let parents = anchored_parents(&self.root, &relative)?;
        let verify = || {
            self.root.verify_current()?;
            for parent in &parents {
                parent.verify_current()?;
            }
            Ok::<_, io::Error>(())
        };
        if let Some(expected) = receipt.as_ref().and_then(|entry| entry.digest)
            && self.check_existing(&relative, &expected, stopped)?
        {
            return verify();
        }
        self.records.verify_current()?;
        let mut temp = tempfile::NamedTempFile::new_in(self.records.path())?;
        let digest = copy_digest(file, temp.as_file_mut(), stopped, super::MAX_FILE_BYTES)?;
        if let Some(receipt) = receipt {
            if let Some(expected) = receipt.digest {
                if digest != expected {
                    return Err(io::Error::other(
                        "The staged torrent file no longer matches its publication receipt",
                    ));
                }
            } else {
                let mut record = tempfile::NamedTempFile::new_in(self.records.path())?;
                record.write_all(&digest)?;
                record.as_file().sync_all()?;
                self.records.verify_current()?;
                record
                    .persist_noclobber(&receipt.path)
                    .map_err(|error| error.error)?;
            }
        }
        temp.as_file().sync_all()?;
        check_stopped(stopped)?;
        self.records.verify_current()?;
        verify()?;
        if !self.check_existing(&relative, &digest, stopped)? {
            verify()?;
            match temp.persist_noclobber(self.root.path().join(&relative)) {
                Ok(_) => {}
                Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                    // A disjoint run needs no destination-wide lock. If another
                    // writer won this exact path, only current matching bytes
                    // may satisfy our publication; different bytes survive.
                    verify()?;
                    if !self.check_existing(&relative, &digest, stopped)? {
                        return Err(error.error);
                    }
                }
                Err(error) => return Err(error.error),
            }
        }
        Ok(())
    }
}

struct Receipt {
    path: PathBuf,
    digest: Option<[u8; 32]>,
}

fn output_path(name: &str) -> io::Result<PathBuf> {
    portable_relative_path(name)
        .filter(|path| {
            !path
                .iter()
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case(super::desktop_destination::STATE))
        })
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "The file has no portable download destination",
            )
        })
}

fn copy_digest(
    file: &mut File,
    output: &mut impl Write,
    stopped: &AtomicBool,
    limit: u64,
) -> io::Result<[u8; 32]> {
    let size = file.metadata()?.len();
    if size > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The download exceeds the supported file size",
        ));
    }
    file.rewind()?;
    let mut reader = file.take(size + 1);
    let mut total = 0;
    let mut buffer = [0_u8; 64 * 1024];
    let mut hash = Sha256::new();
    loop {
        check_stopped(stopped)?;
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        total += count as u64;
        hash.update(&buffer[..count]);
        output.write_all(&buffer[..count])?;
    }
    if total != size {
        return Err(io::Error::other(
            "The download changed while it was being published",
        ));
    }
    Ok(hash.finalize().into())
}

/// Open a published original without creating state or changing user files.
/// The receipt binds the original container bytes; seed reads additionally
/// check every served piece. Legacy workspaces retain their owned cache route.
pub(crate) fn open_published_torrent(
    workspace: &Path,
    source: &TorrentFile,
    verify_bytes: bool,
    stopped: &AtomicBool,
) -> io::Result<Option<File>> {
    open_published_torrent_observed(workspace, source, verify_bytes, stopped, |_| Ok(()))
        .map(|published| published.map(|(file, _)| file))
}

pub(super) fn open_published_torrent_observed(
    workspace: &Path,
    source: &TorrentFile,
    verify_bytes: bool,
    stopped: &AtomicBool,
    observe: impl FnMut(usize) -> io::Result<()>,
) -> io::Result<Option<(File, [u8; 32])>> {
    source.validate()?;
    let workspace: PathBuf = workspace.components().collect();
    let Some(output) = super::desktop_destination::output_for_workspace(&workspace)? else {
        return Ok(None);
    };
    let state = DirectoryAnchor::open(&workspace)?;
    let root = DirectoryAnchor::open(&output)?;
    let records = match DirectoryAnchor::open(&workspace.join("published-torrents")) {
        Ok(records) => records,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let publication = Publication { root, records };
    let Some(expected) = publication.record(source)?.digest else {
        return Ok(None);
    };
    let relative = output_path(&source.path)?;
    let mut parents = Vec::new();
    let mut parent = output.to_owned();
    if let Some(path) = relative.parent() {
        for component in path.components() {
            parent.push(component);
            match DirectoryAnchor::open(&parent) {
                Ok(anchor) => parents.push(anchor),
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error),
            }
        }
    }
    let mut file = match recovery::open_regular(&output.join(&relative)) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if file.metadata()?.len() != source.size {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "The published torrent file changed size; preserve it and review the destination",
        ));
    }
    if verify_bytes {
        #[cfg(test)]
        EXISTING_FILE_READS.with(|reads| reads.set(reads.get() + 1));
        let mut sink = ObservedSink {
            observe,
            write_error: None,
        };
        let result = copy_digest(&mut file, &mut sink, stopped, super::MAX_FILE_BYTES);
        if sink.write_error.map_or(result, Err)? != expected {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "The published torrent file no longer matches its publication receipt",
            ));
        }
    }
    state.verify_current()?;
    publication.root.verify_current()?;
    publication.records.verify_current()?;
    for parent in parents {
        parent.verify_current()?;
    }
    file.rewind()?;
    Ok(Some((file, expected)))
}

struct ObservedSink<F> {
    observe: F,
    write_error: Option<io::Error>,
}
impl<F: FnMut(usize) -> io::Result<()>> Write for ObservedSink<F> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        (self.observe)(bytes.len())
            .map(|()| bytes.len())
            .map_err(|error| {
                // write_all retries Interrupted. Restore the actual observer or
                // Stop error after leaving that retry loop.
                self.write_error = Some(error);
                io::Error::other("Publication progress could not continue")
            })
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn one_review_reuses_only_identical_existing_file_verification_expectations() -> io::Result<()>
    {
        use crate::plan::Plan;
        use crate::run_plan::{BatchPlan, BorrowedPlan};
        let owned = tempfile::tempdir()?;
        fs::write(owned.path().join("owned.bin"), b"abc")?;
        let mut plans = Vec::new();
        for name in ["First catalog", "Second catalog"] {
            let mut plan = Plan::from_dat(format!(
                "<datafile><header><name>{name}</name></header><game name='Owned'><rom name='owned.bin' size='3' md5='900150983cd24fb0d6963f7d28e17f72'/></game></datafile>"
            ).as_bytes())?;
            plan.sets_mut()[0].roms[0].source = Some(ProviderLocator::InternetArchive {
                item_id: "owned-fixture".into(),
                file_path: "owned.bin".into(),
                file_size: Some(3),
                file_md5: Some("900150983cd24fb0d6963f7d28e17f72".into()),
            });
            plan.upgrade();
            plans.push(BatchPlan { plan, region: None });
        }
        let check = |plans: &[BatchPlan]| -> io::Result<()> {
            let view = RunView::new(BorrowedPlan::Batch(plans))?;
            preflight(&view)?;
            check_destination(
                &view,
                owned.path(),
                &owned.path().join("uncreated-state"),
                &AtomicBool::new(false),
            )
        };
        EXISTING_FILE_READS.with(|reads| reads.set(0));
        check(&plans)?;
        assert_eq!(EXISTING_FILE_READS.with(|reads| reads.get()), 1);
        // The shared MD5 does not erase an additional, contradictory SHA-256
        // expectation from the other catalog at this exact same output path.
        plans[1].plan.sets_mut()[0].roms[0].hashes.sha256 = Some("0".repeat(64));
        EXISTING_FILE_READS.with(|reads| reads.set(0));
        assert!(check(&plans).is_err());
        assert_eq!(EXISTING_FILE_READS.with(|reads| reads.get()), 2);
        assert_eq!(fs::read(owned.path().join("owned.bin"))?, b"abc");
        assert_eq!(fs::read_dir(owned.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn existing_output_verification_honors_stop_without_changing_the_file() -> io::Result<()> {
        use std::sync::atomic::Ordering;
        struct StopOutput<'a>(&'a AtomicBool);
        impl Write for StopOutput<'_> {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.store(true, Ordering::Relaxed);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let owned = tempfile::tempdir()?;
        let state = owned.path().join("private-test-state");
        fs::create_dir(&state)?;
        fs::write(owned.path().join("owned.bin"), b"abc")?;
        let publication = Publication::open(owned.path(), &state)?;
        let plan = crate::plan::Plan::from_dat(b"<datafile><game name='Owned'><rom name='owned.bin' size='3' md5='900150983cd24fb0d6963f7d28e17f72'/></game></datafile>")?;
        let stopped = AtomicBool::new(false);
        let error = publication
            .reuse_file(&plan.sets()[0].roms[0], &mut StopOutput(&stopped), &stopped)
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(fs::read(owned.path().join("owned.bin"))?, b"abc");
        Ok(())
    }

    #[test]
    fn competing_publications_preserve_the_winner_without_a_destination_lock() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let barrier = std::sync::Barrier::new(2);
        let outcomes = std::thread::scope(|scope| {
            let mut workers = Vec::new();
            for (name, bytes) in [("first", b"abc"), ("second", b"xyz")] {
                let root = root.path();
                let barrier = &barrier;
                workers.push(scope.spawn(move || -> io::Result<()> {
                    let state = root.join(name);
                    fs::create_dir(&state)?;
                    let publication = Publication::open(root, &state)?;
                    let mut file = tempfile::tempfile_in(&state)?;
                    file.write_all(bytes)?;
                    barrier.wait();
                    publication.publish_file("same.bin", &mut file, &AtomicBool::new(false))
                }));
            }
            workers
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(outcomes.iter().filter(|result| result.is_ok()).count(), 1);
        assert_eq!(
            outcomes
                .iter()
                .filter_map(|result| result.as_ref().err())
                .next()
                .unwrap()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        let bytes = fs::read(root.path().join("same.bin"))?;
        assert!(bytes == b"abc" || bytes == b"xyz");
        assert_eq!(fs::read_dir(root.path())?.count(), 3);
        Ok(())
    }

    #[test]
    fn publishes_unchanged_torrent_container_and_preserves_a_collision() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let state = folder.path().join(super::super::desktop_destination::STATE);
        fs::create_dir(&state)?;
        let publication = Publication::open(folder.path(), &state)?;
        let source = TorrentFile {
            info_hash: "a".repeat(40),
            index: 7,
            path: "Catalog/Original Name.zip".into(),
            size: 0,
        };
        let mut package = tempfile::tempfile_in(&state)?;
        {
            let mut zip = zip::ZipWriter::new(&mut package);
            zip.start_file("component.bin", zip::write::SimpleFileOptions::default())?;
            zip.write_all(b"verified fixture bytes")?;
            zip.finish()?;
        }
        let source = TorrentFile {
            size: package.metadata()?.len(),
            ..source
        };
        package.rewind()?;
        let mut original = Vec::new();
        package.read_to_end(&mut original)?;
        let stopped = AtomicBool::new(false);
        publication.publish_torrent(&source, &mut package, &stopped)?;
        let path = folder.path().join(&source.path);
        assert_eq!(fs::read(&path)?, original);
        assert_eq!(fs::read_dir(path.parent().unwrap())?.count(), 1);
        publication.publish_torrent(&source, &mut package, &stopped)?;
        fs::write(&path, b"keep existing")?;
        assert_eq!(
            publication
                .publish_torrent(&source, &mut package, &stopped)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&path)?, b"keep existing");
        let cache = state.join("downloads");
        let member = format!("torrent-{}-{}", source.info_hash, source.index);
        fs::create_dir_all(cache.join(&member))?;
        fs::write(
            cache.join(format!("{member}.json")),
            serde_json::to_vec(&source)?,
        )?;
        let partial = cache.join(member).join("member.partial");
        fs::write(&partial, &original)?;
        let cache = DirectoryAnchor::open(&cache)?;
        fs::remove_file(&path)?;
        publication.recover_torrent(&source, &cache, &stopped)?;
        assert_eq!(fs::read(&path)?, original);
        fs::remove_file(&path)?;
        fs::write(&partial, vec![0; original.len()])?;
        assert!(
            publication
                .recover_torrent(&source, &cache, &stopped)
                .is_err()
        );
        assert!(!path.exists());
        assert!(output_path("../outside").is_err());
        assert!(output_path(".Retro-Fetcher/internal.txt").is_err());
        Ok(())
    }
    #[test]
    fn published_original_remains_available_after_raw_cache_removal() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let state = root.path().join(super::super::desktop_destination::STATE);
        fs::create_dir(&state)?;
        fs::write(state.join("reviewed-plan.sha256"), "d".repeat(64))?;
        let publication = Publication::open(root.path(), &state)?;
        let source = TorrentFile {
            info_hash: "c".repeat(40),
            index: 0,
            path: "Owned/original.bin".into(),
            size: 3,
        };
        let stopped = AtomicBool::new(false);
        let mut original = tempfile::tempfile_in(&state)?;
        original.write_all(b"abc")?;
        publication.publish_torrent(&source, &mut original, &stopped)?;
        let mut reopened = open_published_torrent(&state, &source, true, &stopped)?.unwrap();
        let mut bytes = Vec::new();
        reopened.read_to_end(&mut bytes)?;
        assert_eq!(bytes, b"abc");
        drop(reopened);
        fs::write(root.path().join(&source.path), b"bad")?;
        assert!(open_published_torrent(&state, &source, true, &stopped).is_err());
        assert_eq!(fs::read(root.path().join(&source.path))?, b"bad");
        Ok(())
    }
}
