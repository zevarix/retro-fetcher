//! Runs a reviewed plan in a dedicated workspace and publishes verified files.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;

use crate::plan::{Plan, ProviderLocator, Rom};
use crate::{safe_diagnostic, transfer, verification};

const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024 * 1024;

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

    'sets: for (index, set) in plan.sets().iter().enumerate() {
        let directory = workspace.verified.join(set_directory(index, &set.name));
        let mut filenames = HashSet::new();
        for rom in &set.roms {
            if stopped.load(Ordering::Relaxed) {
                break 'sets;
            }
            writeln!(output, "Set {:?}, ROM {:?}", set.name, rom.name)?;
            let (outcome, detail) = match rom.review_reason() {
                Some(reason) => (Outcome::NeedsReview, Some(reason.into())),
                None => match &rom.source {
                    Some(_) if !portable_filename(&rom.name) => (
                        Outcome::NeedsReview,
                        Some("The ROM name cannot be used as a portable output filename".into()),
                    ),
                    Some(_) if !filenames.insert(rom.name.to_lowercase()) => (
                        Outcome::NeedsReview,
                        Some("Another row uses this output filename in the same set".into()),
                    ),
                    Some(source) => {
                        match stage_rom(rom, source, &directory, &workspace, stopped, output) {
                            Ok(outcome) => (outcome, None),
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
                    set: &set.name,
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
    let (_, report_path) = report.keep().map_err(|error| error.error)?;
    writeln!(output, "Verified files in {:?}", workspace.verified)?;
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
    if counts.failed != 0 {
        return Err(io::Error::other(
            "Some files could not be verified. Check the results before retrying.",
        ));
    }
    Ok(())
}

fn stage_rom(
    rom: &Rom,
    source: &ProviderLocator,
    directory: &Path,
    workspace: &Workspace,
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
    let destination = directory.join(&rom.name);
    ensure_directory(directory)?;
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

    let mut last_report = None;
    let download = transfer::fetch(source, &workspace.cache, stopped, &mut |written, total| {
        if written == total
            || (last_report == Some(0) && written > 0)
            || last_report.is_none_or(|last| written.saturating_sub(last) >= 1024 * 1024)
        {
            writeln!(
                output,
                "  Downloading {file_path:?} — {written}/{total} bytes"
            )?;
            output.flush()?;
            last_report = Some(written);
        }
        Ok(())
    })?;
    let zip_container = has_zip_extension(file_path) && !has_zip_extension(&rom.name);
    let mut temporary = tempfile::NamedTempFile::new_in(&workspace.cache)?;
    verification::write_verified(
        &download,
        zip_container,
        rom,
        temporary.as_file_mut(),
        stopped,
    )?;
    temporary.as_file().sync_all()?;
    if stopped.load(Ordering::Relaxed) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Stopped before publishing",
        ));
    }
    temporary
        .persist_noclobber(&destination)
        .map_err(|error| error.error)?;
    Ok(Outcome::Verified)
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
    set: &'a str,
    rom: &'a str,
    source: Option<&'a ProviderLocator>,
    outcome: &'a Outcome,
    detail: Option<&'a str>,
}

struct Workspace {
    cache: PathBuf,
    verified: PathBuf,
    _lock: File,
}

impl Workspace {
    fn open(folder: &Path, fingerprint: &str) -> io::Result<Self> {
        let new = match fs::create_dir(folder) {
            Ok(()) => true,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => false,
            Err(error) => return Err(error),
        };
        require_directory(&fs::symlink_metadata(folder)?, folder)?;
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
            let mut temporary = tempfile::NamedTempFile::new_in(folder)?;
            temporary.write_all(fingerprint.as_bytes())?;
            temporary.as_file().sync_all()?;
            temporary
                .persist_noclobber(&marker)
                .map_err(|error| error.error)?;
        }
        let cache = folder.join("downloads");
        let verified = folder.join("verified");
        ensure_directory(&cache)?;
        ensure_directory(&verified)?;
        Ok(Self {
            cache,
            verified,
            _lock: lock,
        })
    }
}

fn ensure_directory(path: &Path) -> io::Result<()> {
    match fs::create_dir(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            require_directory(&fs::symlink_metadata(path)?, path)
        }
        Err(error) => Err(error),
    }
}

fn metadata_if_present(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn require_directory(metadata: &fs::Metadata, path: &Path) -> io::Result<()> {
    if !metadata.is_dir() || is_link(metadata) {
        return Err(io::Error::other(format!(
            "Choose a real directory at {path:?}"
        )));
    }
    Ok(())
}

fn require_regular(metadata: &fs::Metadata, path: &Path) -> io::Result<()> {
    if !metadata.is_file() || is_link(metadata) {
        return Err(io::Error::other(format!(
            "Expected a regular file at {path:?}"
        )));
    }
    Ok(())
}

#[cfg(windows)]
fn is_link(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_link(metadata: &fs::Metadata) -> bool {
    metadata.is_symlink()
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

fn portable_filename(name: &str) -> bool {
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
