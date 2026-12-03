//! Runs a reviewed plan in a dedicated workspace and publishes verified files.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;

use crate::directory::{DirectoryAnchor, is_link};
use crate::plan::{Plan, ProviderLocator, Rom};
use crate::verification::{self, PreparedDownload};
use crate::{safe_diagnostic, transfer};

const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const MAX_HANDOFF_ENTRIES: usize = 1_000_000;

pub(crate) fn run(
    plan: &Plan,
    fingerprint: &str,
    folder: &Path,
    stopped: &AtomicBool,
    output: &mut impl Write,
) -> io::Result<()> {
    let workspace = Workspace::open(folder, fingerprint)?;
    let mut report = tempfile::Builder::new()
        .prefix("results-")
        .suffix(".jsonl")
        .tempfile_in(folder)?;
    let mut outcomes = BufWriter::new(report.as_file_mut());
    let mut counts = RunCounts::default();
    let mut qualified_paths = HashMap::new();
    let mut active = ActiveTransfers {
        current: [None, None],
        prepared_archives: HashSet::new(),
        repeat_bytes_left: MAX_FILE_BYTES,
    };

    'sets: for (index, set) in plan.sets().iter().enumerate() {
        writeln!(output, "Set {:?}", set.name)?;
        let directory = PathBuf::from(set_directory(index, &set.name));
        let mut filenames = HashSet::new();
        for rom in &set.roms {
            if stopped.load(Ordering::Relaxed) {
                break 'sets;
            }
            writeln!(output, "  ROM {:?}", rom.name)?;
            let relative = portable_relative_path(&rom.name).map(|file| directory.join(file));
            let (outcome, detail) = match rom.review_reason() {
                Some(reason) => (Outcome::NeedsReview, Some(reason.into())),
                None => match &rom.source {
                    Some(_) if relative.is_none() => (
                        Outcome::NeedsReview,
                        Some("The ROM name cannot be used as a portable output path".into()),
                    ),
                    Some(_) if !filenames.insert(rom.name.to_lowercase()) => (
                        Outcome::NeedsReview,
                        Some("Another row uses this output filename in the same set".into()),
                    ),
                    Some(source) => {
                        let path = relative.as_deref().ok_or_else(|| {
                            io::Error::other("The ROM has no portable output path")
                        })?;
                        match stage_rom(rom, source, path, &workspace, &mut active, stopped, output)
                        {
                            Ok(outcome) => {
                                let published =
                                    workspace.verified.path().join(path).canonicalize()?;
                                qualified_paths.insert(published, rom);
                                (outcome, None)
                            }
                            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                                (Outcome::Stopped, Some(error.to_string()))
                            }
                            Err(error) => (Outcome::Failed, Some(error.to_string())),
                        }
                    }
                    None => (
                        Outcome::Unresolved,
                        Some("Choose a source for this ROM".into()),
                    ),
                },
            };
            match outcome {
                Outcome::Verified | Outcome::AlreadyVerified => counts.verified += 1,
                Outcome::Failed => counts.failed += 1,
                Outcome::Stopped => counts.stopped = true,
                _ => counts.skipped += 1,
            }
            serde_json::to_writer(
                &mut outcomes,
                &RowResult {
                    set_index: index + 1,
                    rom: &rom.name,
                    source: rom.source.as_ref(),
                    outcome: &outcome,
                    detail: detail.as_deref(),
                },
            )
            .map_err(io::Error::other)?;
            writeln!(outcomes)?;
            if let Some(detail) = &detail {
                writeln!(
                    output,
                    "  {} — {}",
                    outcome.label(),
                    safe_diagnostic(detail)
                )?;
            } else {
                writeln!(output, "  {}", outcome.label())?;
            }
            if counts.stopped {
                break 'sets;
            }
        }
    }
    outcomes.flush()?;
    drop(outcomes);
    report.as_file().sync_all()?;
    workspace.root.verify_current()?;
    let (_, report_path) = report.keep().map_err(|error| error.error)?;
    let handoff = check_handoff(&workspace.verified, &qualified_paths, stopped);
    if handoff.is_ok() && !qualified_paths.is_empty() {
        writeln!(output, "Verified files in {:?}", workspace.verified.path())?;
    }
    writeln!(output, "Results in {report_path:?}")?;
    writeln!(
        output,
        "{} verified, {} skipped, {} failed",
        counts.verified, counts.skipped, counts.failed
    )?;
    if counts.stopped || stopped.load(Ordering::Relaxed) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Stopped. Run the same command to resume the reviewed plan.",
        ));
    }
    handoff?;
    if counts.failed != 0 {
        return Err(io::Error::other(
            "Some files could not be verified. Check the results before retrying.",
        ));
    }
    Ok(())
}

fn stage_rom<'a>(
    rom: &Rom,
    source: &'a ProviderLocator,
    relative: &Path,
    workspace: &Workspace,
    active: &mut ActiveTransfers<'a>,
    stopped: &AtomicBool,
    output: &mut impl Write,
) -> io::Result<Outcome> {
    let ProviderLocator::InternetArchive {
        file_path,
        file_size,
        ..
    } = source;
    if rom.size.is_some_and(|size| size > MAX_FILE_BYTES)
        || file_size.is_some_and(|size| size > MAX_FILE_BYTES)
    {
        return Err(io::Error::other(
            "A download or verified member may be up to 8 GiB",
        ));
    }
    let destination = workspace.verified.path().join(relative);
    let parents = workspace.prepare_parent(relative)?;
    if let Some(existing) = metadata_if_present(&destination)? {
        require_regular(&existing, &destination)?;
        verification::write_verified(&destination, false, rom, &mut io::sink(), stopped).map_err(
            |error| {
                io::Error::new(
                    error.kind(),
                    format!("Could not verify existing output {destination:?}. {error}"),
                )
            },
        )?;
        return Ok(Outcome::AlreadyVerified);
    }

    let zip_container = has_zip_extension(file_path) && !has_zip_extension(&rom.name);
    // A raw file between two members of one ZIP does not evict the prepared archive.
    let slot = &mut active.current[usize::from(zip_container)];
    if slot.as_ref().is_none_or(|active| active.source != source) {
        if zip_container && !active.prepared_archives.insert(source) {
            active.repeat_bytes_left = active.repeat_bytes_left
                .checked_sub(file_size.unwrap_or(0))
                .ok_or_else(|| io::Error::other("Repeated ZIP preparation exceeds 8 GiB. Group rows by package or split the plan."))?;
        }
        let mut last_report = None;
        let package = transfer::fetch(source, &workspace.cache, stopped, &mut |written, total| {
            if written == total
                || (last_report == Some(0) && written > 0)
                || last_report.is_none_or(|last| written.saturating_sub(last) >= 1024 * 1024)
            {
                writeln!(
                    output,
                    "    Downloading {file_path:?} — {written}/{total} bytes"
                )?;
                output.flush()?;
                last_report = Some(written);
            }
            Ok(())
        })
        .and_then(|file| PreparedDownload::from_file(file, zip_container, stopped));
        *slot = Some(ActiveTransfer { source, package });
    }
    let package = slot
        .as_mut()
        .ok_or_else(|| io::Error::other("No prepared download"))?
        .package
        .as_mut()
        .map_err(|error| io::Error::new(error.kind(), error.to_string()))?;
    workspace.cache.verify_current()?;
    let mut temporary = tempfile::NamedTempFile::new_in(workspace.cache.path())?;
    package.write_verified(rom, temporary.as_file_mut(), stopped)?;
    temporary.as_file().sync_all()?;
    if stopped.load(Ordering::Relaxed) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Stopped before publishing",
        ));
    }
    workspace.root.verify_current()?;
    workspace.cache.verify_current()?;
    workspace.verified.verify_current()?;
    for parent in parents {
        parent.verify_current()?;
    }
    temporary
        .persist_noclobber(&destination)
        .map_err(|error| error.error)?;
    Ok(Outcome::Verified)
}

struct ActiveTransfers<'a> {
    current: [Option<ActiveTransfer<'a>>; 2],
    prepared_archives: HashSet<&'a ProviderLocator>,
    repeat_bytes_left: u64,
}

struct ActiveTransfer<'a> {
    source: &'a ProviderLocator,
    package: io::Result<PreparedDownload>,
}

#[derive(Default)]
struct RunCounts {
    verified: usize,
    skipped: usize,
    failed: usize,
    stopped: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Verified,
    AlreadyVerified,
    NeedsReview,
    Unresolved,
    Failed,
    Stopped,
}

impl Outcome {
    fn label(&self) -> &'static str {
        match self {
            Self::Verified => "Verified",
            Self::AlreadyVerified => "Already verified",
            Self::NeedsReview => "Needs review",
            Self::Unresolved => "Unresolved",
            Self::Failed => "Failed",
            Self::Stopped => "Stopped",
        }
    }
}

#[derive(Serialize)]
struct RowResult<'a> {
    set_index: usize,
    rom: &'a str,
    source: Option<&'a ProviderLocator>,
    outcome: &'a Outcome,
    detail: Option<&'a str>,
}

struct Workspace {
    root: DirectoryAnchor,
    cache: DirectoryAnchor,
    verified: DirectoryAnchor,
    _lock: File,
}

impl Workspace {
    fn open(folder: &Path, fingerprint: &str) -> io::Result<Self> {
        let new = match fs::create_dir(folder) {
            Ok(()) => true,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => false,
            Err(error) => return Err(error),
        };
        let root = DirectoryAnchor::open(folder)?;
        let marker = folder.join("reviewed-plan.sha256");
        if !new {
            let existing = fs::symlink_metadata(&marker).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    "Choose a new folder or resume a Retro Fetcher workspace",
                )
            })?;
            require_regular(&existing, &marker)?;
            let mut identity = String::new();
            File::open(&marker)?
                .take(65)
                .read_to_string(&mut identity)?;
            if identity != fingerprint {
                return Err(io::Error::other(
                    "This workspace belongs to a different reviewed plan",
                ));
            }
        }

        let lock_path = folder.join("run.lock");
        root.verify_current()?;
        if let Some(existing) = metadata_if_present(&lock_path)? {
            require_regular(&existing, &lock_path)?;
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)?;
        lock.try_lock().map_err(|error| {
            io::Error::other(format!(
                "Could not lock the Retro Fetcher workspace. {error}"
            ))
        })?;
        if new {
            root.verify_current()?;
            let mut temporary = tempfile::NamedTempFile::new_in(folder)?;
            temporary.write_all(fingerprint.as_bytes())?;
            temporary.as_file().sync_all()?;
            root.verify_current()?;
            temporary
                .persist_noclobber(&marker)
                .map_err(|error| error.error)?;
        }
        let cache = folder.join("downloads");
        let verified = folder.join("verified");
        root.verify_current()?;
        let cache = ensure_directory(&cache)?;
        root.verify_current()?;
        let verified = ensure_directory(&verified)?;
        Ok(Self {
            root,
            cache,
            verified,
            _lock: lock,
        })
    }

    fn prepare_parent(&self, relative: &Path) -> io::Result<Vec<DirectoryAnchor>> {
        self.root.verify_current()?;
        self.verified.verify_current()?;
        let mut path = self.verified.path().to_owned();
        let mut parents = Vec::<DirectoryAnchor>::new();
        if let Some(parent) = relative.parent() {
            for component in parent {
                if let Some(previous) = parents.last() {
                    previous.verify_current()?;
                }
                path.push(component);
                parents.push(ensure_directory(&path)?);
            }
        }
        Ok(parents)
    }
}

fn ensure_directory(path: &Path) -> io::Result<DirectoryAnchor> {
    match fs::create_dir(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    DirectoryAnchor::open(path)
}

fn check_handoff(
    verified: &DirectoryAnchor,
    qualified: &HashMap<PathBuf, &Rom>,
    stopped: &AtomicBool,
) -> io::Result<()> {
    verified.verify_current()?;
    let mut directories = vec![PathBuf::new()];
    let mut encountered = 0;
    let mut entries_left = MAX_HANDOFF_ENTRIES;
    while let Some(directory) = directories.pop() {
        for entry in fs::read_dir(verified.path().join(&directory))? {
            entries_left = entries_left.checked_sub(1).ok_or_else(|| {
                io::Error::other("The verified folder has too many entries to qualify")
            })?;
            let entry = entry?;
            let metadata = fs::symlink_metadata(entry.path())?;
            let relative = directory.join(entry.file_name());
            if is_link(&metadata) {
                return Err(io::Error::other(
                    "The verified folder contains a link. Check it before import.",
                ));
            }
            if metadata.is_dir() && relative.components().count() <= 17 {
                directories.push(relative);
            } else if metadata.is_file()
                && let Some(rom) = qualified.get(&entry.path().canonicalize()?)
            {
                verification::write_verified(&entry.path(), false, rom, &mut io::sink(), stopped)
                    .map_err(|error| {
                    io::Error::new(
                        error.kind(),
                        format!(
                            "The current file at {relative:?} failed import qualification. {error}"
                        ),
                    )
                })?;
                encountered += 1;
            } else {
                return Err(io::Error::other(format!(
                    "The verified folder has an unqualified entry at {relative:?}. Check existing files before import."
                )));
            }
        }
    }
    if encountered != qualified.len() {
        return Err(io::Error::other(
            "A verified file is missing. Check the workspace before import.",
        ));
    }
    verified.verify_current()
}

fn metadata_if_present(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn require_regular(metadata: &fs::Metadata, path: &Path) -> io::Result<()> {
    if !metadata.is_file() || is_link(metadata) {
        return Err(io::Error::other(format!(
            "Expected a regular file at {path:?}"
        )));
    }
    Ok(())
}

fn set_directory(index: usize, set_name: &str) -> String {
    let label: String = set_name
        .chars()
        .take(48)
        .map(|character| {
            if character.is_alphanumeric() || matches!(character, ' ' | '-' | '_' | '(' | ')') {
                character
            } else {
                '_'
            }
        })
        .collect();
    format!("{:06}-{}", index + 1, label.trim_end())
}

fn portable_relative_path(name: &str) -> Option<PathBuf> {
    let parts = name.split('/');
    if name.len() > 1024 || parts.clone().count() > 16 || !parts.clone().all(portable_component) {
        return None;
    }
    Some(parts.collect())
}

fn portable_component(name: &str) -> bool {
    if name.is_empty()
        || name.len() > 240
        || name.ends_with([' ', '.'])
        || name
            .chars()
            .any(|character| character.is_control() || "<>:\"/\\|?*".contains(character))
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return false;
    }
    !(stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|suffix| {
            matches!(
                suffix,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        }))
}

fn has_zip_extension(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("zip"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::Hashes;

    #[test]
    fn handoff_checks_the_current_contents_of_a_qualified_path() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let verified = DirectoryAnchor::open(directory.path())?;
        let file = directory.path().join("game.bin");
        fs::write(&file, b"abc")?;
        let rom = Rom {
            name: "game.bin".into(),
            size: Some(3),
            hashes: Hashes {
                sha1: Some("a9993e364706816aba3e25717850c26c9cd0d89d".into()),
                ..Hashes::default()
            },
            merge: None,
            status: None,
            source: None,
        };
        let qualified = HashMap::from([(file.canonicalize()?, &rom)]);
        let stopped = AtomicBool::new(false);
        check_handoff(&verified, &qualified, &stopped)?;
        fs::write(&file, b"changed")?;
        let error = check_handoff(&verified, &qualified, &stopped).unwrap_err();
        assert!(error.to_string().contains("failed import qualification"));
        assert_eq!(fs::read(&file)?, b"changed");
        Ok(())
    }
}
