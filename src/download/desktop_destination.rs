//! Bind a shared output directory to one independently recoverable reviewed run.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use sha2::{Digest, Sha256};

use crate::directory::DirectoryAnchor;
use crate::run_plan::{BorrowedPlan, RunView};

pub(super) const STATE: &str = ".retro-fetcher";
const RUNS: &str = "runs";

/// One saved run offered by a download destination. `run_id` is an opaque,
/// destination-local selection key. Namespaced runs use their canonical
/// definition digest; legacy keys retain their original location and byte hash.
/// `plan_sha256` always identifies the exact retained snapshot bytes, which may
/// differ from the canonical digest. Neither value grants filesystem authority.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DownloadRun {
    pub run_id: String,
    pub workspace: PathBuf,
    pub plan_path: PathBuf,
    pub plan_sha256: String,
    pub catalog_names: Vec<String>,
    pub components: usize,
    pub is_batch: bool,
}

pub(crate) struct DesktopDestination {
    pub(crate) workspace: PathBuf,
    pub(crate) output: Option<PathBuf>,
    /// Set only when this resolver has read a definition equal to the requested
    /// plan (or validated the exact marker for a legacy single-plan workspace).
    pub(crate) approved_fingerprint: Option<String>,
}

/// List only saved recovery definitions, without inventorying or hashing output
/// files. The caller selects a run explicitly when more than one is present.
pub fn list_download_runs(destination: &Path) -> io::Result<Vec<DownloadRun>> {
    list_download_runs_with_stop(destination, &AtomicBool::new(false))
}

/// List saved runs with cancellation between bounded metadata reads.
pub fn list_download_runs_with_stop(
    destination: &Path,
    stopped: &AtomicBool,
) -> io::Result<Vec<DownloadRun>> {
    crate::verification::check_stopped(stopped)?;
    let destination = normalized(destination)?;
    let root = DirectoryAnchor::open(&destination)?;
    if is_named_workspace(&root)? {
        let run = named_summary(&root)?;
        crate::verification::check_stopped(stopped)?;
        return Ok(vec![run]);
    }
    let internal_state = is_state_workspace(&root)?;
    let mut runs = Vec::new();
    if has_snapshot(&destination)? {
        match summary(
            &root,
            if internal_state {
                "legacy"
            } else {
                "workspace"
            },
        ) {
            Ok(run) => runs.push(run),
            Err(error) if internal_state || has_marker(&destination)? => return Err(error),
            Err(_) => {} // An unrelated visible file can have this ordinary filename.
        }
    }
    let state_path = if internal_state {
        destination.clone()
    } else {
        destination.join(STATE)
    };
    if super::metadata_if_present(&state_path)?.is_some() {
        let state = DirectoryAnchor::open(&state_path)?;
        if state.path() != destination && has_snapshot(state.path())? {
            runs.push(summary(&state, "legacy")?);
        }
        validate_state(&state)?;
        runs.extend(namespace_runs_with_stop(&state, stopped)?);
        state.verify_current()?;
    }
    root.verify_current()?;
    crate::verification::check_stopped(stopped)?;
    runs.sort_by(|first, second| first.run_id.cmp(&second.run_id));
    Ok(runs)
}

/// Observe the actual proposed output paths without creating directories,
/// snapshots or locks. Admission repeats this review; publication still checks
/// native parents and uses atomic no-clobber persistence.
#[cfg(test)]
pub(crate) fn check_download_destination(
    destination: &Path,
    current: BorrowedPlan<'_>,
    previous_fingerprint: Option<&str>,
) -> io::Result<()> {
    check_download_destination_with_stop(
        destination,
        current,
        previous_fingerprint,
        &AtomicBool::new(false),
    )
}

pub(crate) fn check_download_destination_with_stop(
    destination: &Path,
    current: BorrowedPlan<'_>,
    previous_fingerprint: Option<&str>,
    stopped: &AtomicBool,
) -> io::Result<()> {
    crate::verification::check_stopped(stopped)?;
    let destination = normalized(destination)?;
    let run = RunView::new(current)?;
    super::publication::preflight(&run)?;
    let root =
        match DirectoryAnchor::open(&destination) {
            Ok(root) => root,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let parent = destination
                    .parent()
                    .filter(|path| !path.as_os_str().is_empty())
                    .unwrap_or_else(|| Path::new("."));
                let parent = DirectoryAnchor::open(parent).map_err(|error| {
                io::Error::new(error.kind(), format!(
                    "The download folder's parent must exist and be a real directory. {error}"
                ))
            })?;
                parent.verify_current()?;
                return crate::verification::check_stopped(stopped);
            }
            Err(error) => return Err(error),
        };
    let layout =
        DesktopDestination::resolve_plan(&destination, current, previous_fingerprint, true)?;
    if let Some(output) = &layout.output {
        super::publication::check_destination(&run, output, &layout.workspace, stopped)?;
    }
    root.verify_current()?;
    crate::verification::check_stopped(stopped)
}

impl DesktopDestination {
    pub(crate) fn uses_shared_output(destination: &Path) -> io::Result<bool> {
        if super::metadata_if_present(&destination.join(STATE))?.is_some() {
            return Ok(true);
        }
        if super::metadata_if_present(destination)?.is_none() {
            return Ok(false);
        }
        let root = DirectoryAnchor::open(destination)?;
        Ok(is_named_workspace(&root)? || is_state_workspace(&root)?)
    }
    /// Resolve a direct workspace or the only saved run in a visible folder.
    pub(crate) fn open(destination: &Path) -> io::Result<Self> {
        let destination = normalized(destination)?;
        if super::metadata_if_present(&destination)?.is_none() {
            return Ok(Self {
                workspace: destination,
                output: None,
                approved_fingerprint: None,
            });
        }
        let runs = list_download_runs(&destination)?;
        match runs.as_slice() {
            [run] => Self::from_workspace(run.workspace.clone()),
            [] => {
                let state = destination.join(STATE);
                if super::metadata_if_present(&state)?.is_some() {
                    Self::from_workspace(state)
                } else {
                    Self::from_workspace(destination)
                }
            }
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "This download folder contains several saved runs. Choose the reviewed run to open.",
            )),
        }
    }

    pub(crate) fn open_run(destination: &Path, run_id: &str) -> io::Result<Self> {
        let selected = Self::select_run(destination, run_id, &AtomicBool::new(false))?;
        Self::from_workspace(selected.workspace)
    }

    /// Revalidate a displayed selection. Its labels and paths are never used
    /// as authority, and a changed retained snapshot requires a fresh choice.
    pub(crate) fn open_selected(
        destination: &Path,
        selected: &DownloadRun,
        stopped: &AtomicBool,
    ) -> io::Result<Self> {
        let current = Self::select_run(destination, &selected.run_id, stopped)?;
        if current.plan_sha256 != selected.plan_sha256 {
            return Err(io::Error::other(
                "The selected saved run changed. Select and inspect the run again before reviewing cleanup.",
            ));
        }
        Self::from_matched(current.workspace, current.plan_sha256)
    }

    fn select_run(
        destination: &Path,
        run_id: &str,
        stopped: &AtomicBool,
    ) -> io::Result<DownloadRun> {
        list_download_runs_with_stop(destination, stopped)?
            .into_iter()
            .find(|run| run.run_id == run_id)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "The selected saved run is no longer present in this download folder",
                )
            })
    }

    /// Resolve a known definition without selecting another run by recency or
    /// display name. Plain CLI workspaces retain their original direct layout.
    pub(crate) fn open_for_plan(
        destination: &Path,
        current: BorrowedPlan<'_>,
        previous_fingerprint: Option<&str>,
    ) -> io::Result<Self> {
        Self::resolve_plan(
            &normalized(destination)?,
            current,
            previous_fingerprint,
            false,
        )
    }

    #[cfg(test)]
    pub(crate) fn prepare_for_plan(
        destination: &Path,
        current: BorrowedPlan<'_>,
        previous_fingerprint: Option<&str>,
    ) -> io::Result<Self> {
        Self::prepare_for_plan_with_stop(
            destination,
            current,
            previous_fingerprint,
            &AtomicBool::new(false),
        )
    }

    pub(crate) fn prepare_for_plan_with_stop(
        destination: &Path,
        current: BorrowedPlan<'_>,
        previous_fingerprint: Option<&str>,
        stopped: &AtomicBool,
    ) -> io::Result<Self> {
        check_download_destination_with_stop(destination, current, previous_fingerprint, stopped)?;
        let destination = normalized(destination)?;
        let layout = Self::resolve_plan(&destination, current, previous_fingerprint, true)?;
        crate::verification::check_stopped(stopped)?;
        if layout.output.is_none()
            || has_snapshot(&layout.workspace)?
            || super::metadata_if_present(&layout.workspace.join("reviewed-plan.sha256"))?.is_some()
        {
            return Ok(layout);
        }
        match fs::create_dir(&destination) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(io::Error::new(
                    error.kind(),
                    format!(
                        "Could not create the download folder. Its parent must exist and be writable. {error}"
                    ),
                ));
            }
        }
        let root = DirectoryAnchor::open(&destination)?;
        let state = super::ensure_directory(&destination.join(STATE))?;
        validate_state(&state)?;
        root.verify_current()?;
        hide(&state)?;
        let runs = super::ensure_directory(&state.path().join(RUNS))?;
        root.verify_current()?;
        state.verify_current()?;
        let workspace = super::ensure_directory(&layout.workspace)?;
        hide(&workspace)?;
        runs.verify_current()?;
        state.verify_current()?;
        root.verify_current()?;
        Ok(layout)
    }

    fn resolve_plan(
        destination: &Path,
        current: BorrowedPlan<'_>,
        previous_fingerprint: Option<&str>,
        desktop: bool,
    ) -> io::Result<Self> {
        if super::metadata_if_present(destination)?.is_none() {
            return if desktop {
                Ok(Self {
                    workspace: destination
                        .join(STATE)
                        .join(RUNS)
                        .join(canonical_fingerprint(current)?),
                    output: Some(destination.to_owned()),
                    approved_fingerprint: None,
                })
            } else {
                Ok(Self {
                    workspace: destination.to_owned(),
                    output: None,
                    approved_fingerprint: None,
                })
            };
        }
        let root = DirectoryAnchor::open(destination)?;
        let direct = read_existing(&root, current, previous_fingerprint, false)?;
        let named = if named_output(destination).is_some()
            && let Some(ExistingRun::Snapshot(saved)) = &direct
        {
            destination.file_name().and_then(|name| name.to_str())
                == Some(canonical_fingerprint(saved.plan.as_borrowed())?.as_str())
        } else {
            false
        };
        // A qualified internal workspace is already an explicit selection.
        // Ordinary directories with these names or shapes remain destinations.
        if named || (is_state(destination) && direct.is_some()) {
            let saved = direct
                .ok_or_else(|| io::Error::other("The selected run has no reviewed definition"))?;
            if !saved.matches(current) {
                return Err(io::Error::other(
                    "This selected workspace belongs to a different reviewed run. Choose its visible download folder for new work.",
                ));
            }
            return Self::from_matched(destination.to_owned(), saved.into_fingerprint());
        }
        if is_state_workspace(&root)? {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Choose the visible download folder, then select its intended saved run.",
            ));
        }
        let mut matches = Vec::new();
        if let Some(saved) = direct
            && saved.matches(current)
        {
            matches.push((destination.to_owned(), saved.into_fingerprint()));
        }
        let state_path = destination.join(STATE);
        let state_exists = super::metadata_if_present(&state_path)?.is_some();
        if state_exists {
            let state = DirectoryAnchor::open(&state_path)?;
            let saved = read_existing(&state, current, previous_fingerprint, true)?;
            if saved.is_none() {
                validate_state(&state)?;
            }
            if let Some(saved) = saved
                && saved.matches(current)
            {
                matches.push((state_path.clone(), saved.into_fingerprint()));
            }
            validate_runs_directory(&state)?;
        } else if !desktop {
            return match matches.pop() {
                Some((workspace, fingerprint)) => Self::from_matched(workspace, fingerprint),
                None => Self::from_workspace(destination.to_owned()),
            };
        }
        let canonical = match canonical_fingerprint(current) {
            Ok(canonical) => canonical,
            // A qualified compact legacy input can exceed the pretty-output
            // budget. Such a definition cannot have a valid new named run.
            Err(_) if matches.len() == 1 => {
                let (workspace, fingerprint) = matches.pop().unwrap();
                return Self::from_matched(workspace, fingerprint);
            }
            Err(error) => return Err(error),
        };
        let workspace = state_path.join(RUNS).join(canonical);
        if super::metadata_if_present(&workspace)?.is_some() {
            let named = DirectoryAnchor::open(&workspace)?;
            match read_existing(&named, current, previous_fingerprint, true)? {
                Some(ExistingRun::Snapshot(saved)) if current.matches(&saved.plan) => {
                    matches.push((workspace.clone(), saved.fingerprint));
                }
                Some(_) => {
                    return Err(io::Error::other(
                        "The saved run directory does not match its reviewed definition",
                    ));
                }
                None => super::workspace_plan::check_workspace_run(
                    &named,
                    current,
                    previous_fingerprint,
                )?,
            }
        }
        root.verify_current()?;
        match matches.len() {
            0 if desktop => Ok(Self {
                workspace,
                output: Some(destination.to_owned()),
                approved_fingerprint: None,
            }),
            0 => Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Approve this reviewed run for the download folder before starting or resuming it",
            )),
            1 => {
                let (workspace, fingerprint) = matches.pop().unwrap();
                Self::from_matched(workspace, fingerprint)
            }
            _ => Err(io::Error::other(
                "This download folder contains duplicate recovery histories for the same reviewed run. Preserve both histories and use another download folder for new work. The individual saved workspaces remain readable for inspection.",
            )),
        }
    }

    fn from_matched(workspace: PathBuf, fingerprint: String) -> io::Result<Self> {
        let mut layout = Self::from_workspace(workspace)?;
        layout.approved_fingerprint = Some(fingerprint);
        Ok(layout)
    }

    fn from_workspace(workspace: PathBuf) -> io::Result<Self> {
        let output = output_for_workspace(&workspace)?;
        Ok(Self {
            workspace,
            output,
            approved_fingerprint: None,
        })
    }
}

fn normalized(destination: &Path) -> io::Result<PathBuf> {
    let destination: PathBuf = destination.components().collect();
    if destination.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose a download folder",
        ));
    }
    Ok(destination)
}

fn is_state(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == STATE)
}

fn has_snapshot(path: &Path) -> io::Result<bool> {
    Ok(super::metadata_if_present(&path.join("reviewed-plan.json"))?.is_some())
}

fn has_marker(path: &Path) -> io::Result<bool> {
    Ok(super::metadata_if_present(&path.join("reviewed-plan.sha256"))?.is_some())
}

fn valid_marker(path: &Path) -> io::Result<bool> {
    let file = match super::recovery::open_regular(&path.join("reviewed-plan.sha256")) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(65).read_to_end(&mut bytes)?;
    Ok(bytes.len() == 64 && bytes.iter().all(u8::is_ascii_hexdigit))
}

fn is_named_workspace(root: &DirectoryAnchor) -> io::Result<bool> {
    if named_output(root.path()).is_none() || !has_snapshot(root.path())? {
        return Ok(false);
    }
    let Ok(saved) = super::workspace_plan::open_workspace_run(root.path()) else {
        return Ok(false);
    };
    Ok(root.path().file_name().and_then(|name| name.to_str())
        == Some(canonical_fingerprint(saved.plan.as_borrowed())?.as_str()))
}

fn is_state_workspace(root: &DirectoryAnchor) -> io::Result<bool> {
    if !is_state(root.path()) {
        return Ok(false);
    }
    if valid_marker(root.path())?
        || (has_snapshot(root.path())?
            && super::workspace_plan::open_workspace_run(root.path()).is_ok())
    {
        return Ok(true);
    }
    Ok(namespace_runs(root).is_ok_and(|runs| !runs.is_empty()))
}

enum ExistingRun {
    Snapshot(Box<super::workspace_plan::WorkspaceRun>),
    Legacy(String),
}

impl ExistingRun {
    fn matches(&self, current: BorrowedPlan<'_>) -> bool {
        match self {
            Self::Snapshot(saved) => current.matches(&saved.plan),
            Self::Legacy(_) => true, // Constructed only after exact legacy-marker verification.
        }
    }

    fn into_fingerprint(self) -> String {
        match self {
            Self::Snapshot(saved) => saved.fingerprint,
            Self::Legacy(fingerprint) => fingerprint,
        }
    }
}

fn read_existing(
    root: &DirectoryAnchor,
    current: BorrowedPlan<'_>,
    previous: Option<&str>,
    internal: bool,
) -> io::Result<Option<ExistingRun>> {
    let legacy = || -> Option<String> {
        if named_output(root.path()).is_none()
            && matches!(current, BorrowedPlan::Single(_))
            && let Some(previous) = previous
            && matches!(
                super::recovery::verify_legacy_plan(root, previous),
                Ok(true)
            )
        {
            Some(previous.to_owned())
        } else {
            None
        }
    };
    if has_snapshot(root.path())? {
        match super::workspace_plan::open_workspace_run(root.path()) {
            Ok(saved) => return Ok(Some(ExistingRun::Snapshot(Box::new(saved)))),
            Err(error) => {
                if let Some(fingerprint) = legacy() {
                    return Ok(Some(ExistingRun::Legacy(fingerprint)));
                }
                if !internal && !has_marker(root.path())? {
                    return Ok(None);
                }
                return Err(error);
            }
        }
    }
    Ok(legacy().map(ExistingRun::Legacy))
}

fn summary(root: &DirectoryAnchor, prefix: &str) -> io::Result<DownloadRun> {
    let saved = super::workspace_plan::open_workspace_run(root.path())?;
    summary_of(root, saved, prefix)
}

fn summary_of(
    root: &DirectoryAnchor,
    saved: super::workspace_plan::WorkspaceRun,
    prefix: &str,
) -> io::Result<DownloadRun> {
    let view = RunView::new(saved.plan.as_borrowed())?;
    Ok(DownloadRun {
        run_id: format!("{prefix}:{}", saved.fingerprint),
        workspace: root.path().to_owned(),
        plan_path: saved.path,
        plan_sha256: saved.fingerprint,
        catalog_names: view
            .catalogs()
            .iter()
            .map(|catalog| {
                catalog
                    .plan
                    .catalog()
                    .header
                    .name
                    .clone()
                    .unwrap_or_else(|| "Unnamed catalog".into())
            })
            .collect(),
        components: view.len(),
        is_batch: view.is_batch(),
    })
}

fn named_summary(root: &DirectoryAnchor) -> io::Result<DownloadRun> {
    let id = root
        .path()
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| is_run_id(name))
        .ok_or_else(|| io::Error::other("The saved run directory has an invalid identity"))?;
    let saved = super::workspace_plan::open_workspace_run(root.path())?;
    if canonical_fingerprint(saved.plan.as_borrowed())? != id {
        return Err(io::Error::other(
            "The saved run directory does not match its reviewed definition",
        ));
    }
    let mut run = summary_of(root, saved, "run")?;
    run.run_id = format!("run:{id}");
    Ok(run)
}

fn is_run_id(name: &str) -> bool {
    name.len() == 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(super) fn canonical_fingerprint(plan: BorrowedPlan<'_>) -> io::Result<String> {
    struct Writer(Sha256);
    impl Write for Writer {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut writer = Writer(Sha256::new());
    plan.write_json(&mut writer)?;
    Ok(hex::encode(writer.0.finalize()))
}

fn validate_state(state: &DirectoryAnchor) -> io::Result<()> {
    if has_snapshot(state.path())? {
        super::workspace_plan::open_workspace_run(state.path())?;
    } else if has_marker(state.path())? {
        if !valid_marker(state.path())? {
            return Err(io::Error::other(
                "The existing workspace has an invalid approval marker; preserve it and review its saved plan",
            ));
        }
    } else {
        for entry in fs::read_dir(state.path())? {
            if entry?.file_name() != RUNS {
                return Err(io::Error::other(
                    "The reserved .retro-fetcher directory contains unrecognized data. Preserve it and choose another download folder.",
                ));
            }
        }
    }
    state.verify_current()
}

fn validate_runs_directory(state: &DirectoryAnchor) -> io::Result<()> {
    let path = state.path().join(RUNS);
    if super::metadata_if_present(&path)?.is_some() {
        DirectoryAnchor::open(&path)?.verify_current()?;
    }
    state.verify_current()
}

fn namespace_runs(state: &DirectoryAnchor) -> io::Result<Vec<DownloadRun>> {
    namespace_runs_with_stop(state, &AtomicBool::new(false))
}

fn namespace_runs_with_stop(
    state: &DirectoryAnchor,
    stopped: &AtomicBool,
) -> io::Result<Vec<DownloadRun>> {
    crate::verification::check_stopped(stopped)?;
    let path = state.path().join(RUNS);
    if super::metadata_if_present(&path)?.is_none() {
        return Ok(Vec::new());
    }
    let runs = DirectoryAnchor::open(&path)?;
    let mut saved = Vec::new();
    for entry in fs::read_dir(runs.path())? {
        crate::verification::check_stopped(stopped)?;
        let entry = entry?;
        if !entry.file_name().to_str().is_some_and(is_run_id) {
            return Err(io::Error::other(
                "The saved runs directory contains an unrecognized entry",
            ));
        }
        let root = DirectoryAnchor::open(&entry.path())?;
        if fs::read_dir(root.path())?.next().transpose()?.is_none() {
            continue; // An interrupted initial approval has no completed definition.
        }
        saved.push(named_summary(&root)?);
    }
    runs.verify_current()?;
    state.verify_current()?;
    Ok(saved)
}

/// Allow a validated sibling-run namespace in a legacy, approved-but-unstarted
/// desktop workspace. It is independent recovery state, never transfer evidence
/// for the legacy plan whose marker has not been published yet.
pub(super) fn validate_legacy_runs(root: &DirectoryAnchor) -> io::Result<()> {
    if !is_state(root.path()) {
        return Err(io::Error::other(
            "Unexpected runs directory in the legacy workspace",
        ));
    }
    let runs = DirectoryAnchor::open(&root.path().join(RUNS))?;
    for entry in fs::read_dir(runs.path())? {
        let entry = entry?;
        if !entry.file_name().to_str().is_some_and(is_run_id) {
            return Err(io::Error::other(
                "The saved runs directory contains an unrecognized entry",
            ));
        }
        DirectoryAnchor::open(&entry.path())?.verify_current()?;
    }
    runs.verify_current()?;
    root.verify_current()
}

pub(super) fn validate_sibling_state(root: &DirectoryAnchor) -> io::Result<()> {
    let state = DirectoryAnchor::open(&root.path().join(STATE))?;
    validate_state(&state)?;
    namespace_runs(&state)?;
    root.verify_current()
}

fn named_output(workspace: &Path) -> Option<&Path> {
    let runs = workspace.parent()?;
    if runs.file_name()? != RUNS {
        return None;
    }
    let state = runs.parent()?;
    is_state(state).then(|| state.parent()).flatten()
}

/// Qualify the native anchors for both supported desktop layouts. No absolute
/// output path is deserialized from a plan or publication receipt.
pub(super) fn output_for_workspace(workspace: &Path) -> io::Result<Option<PathBuf>> {
    let output = if let Some(output) = named_output(workspace) {
        let root = DirectoryAnchor::open(workspace)?;
        let Some(id) = workspace
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| is_run_id(name))
        else {
            return Ok(None);
        };
        if !has_snapshot(workspace)? {
            return Ok(None);
        }
        if !matches!(super::recovery::verify_legacy_plan(&root, id), Ok(true))
            && !is_named_workspace(&root)?
        {
            return Ok(None);
        }
        let runs = DirectoryAnchor::open(workspace.parent().unwrap())?;
        let state = DirectoryAnchor::open(runs.path().parent().unwrap())?;
        runs.verify_current()?;
        state.verify_current()?;
        root.verify_current()?;
        output
    } else if is_state(workspace) {
        let root = DirectoryAnchor::open(workspace)?;
        let retained_publication = valid_marker(workspace)?
            && (has_snapshot(workspace)?
                || super::metadata_if_present(&workspace.join("published-torrents"))?.is_some());
        if !retained_publication
            && !(has_snapshot(workspace)?
                && super::workspace_plan::open_workspace_run(workspace).is_ok())
        {
            return Ok(None);
        }
        let Some(output) = workspace.parent() else {
            return Ok(None);
        };
        root.verify_current()?;
        output
    } else {
        return Ok(None);
    };
    DirectoryAnchor::open(output)?.verify_current()?;
    Ok(Some(output.to_owned()))
}

#[cfg(windows)]
fn hide(internal: &DirectoryAnchor) -> io::Result<()> {
    use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};
    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, SetFileAttributesW};

    let path = internal.extended_path()?;
    let attributes = fs::symlink_metadata(&path)?.file_attributes();
    if attributes & FILE_ATTRIBUTE_HIDDEN == 0 {
        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        wide.push(0);
        internal.verify_path(&path)?;
        // The path is NUL-terminated and kept alive for this call.
        if unsafe { SetFileAttributesW(wide.as_ptr(), attributes | FILE_ATTRIBUTE_HIDDEN) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    internal.verify_path(&path)
}

#[cfg(not(windows))]
fn hide(internal: &DirectoryAnchor) -> io::Result<()> {
    internal.verify_current()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::Plan;
    use crate::run_plan::BatchPlan;

    fn catalog(name: &str) -> Plan {
        let mut plan = Plan::from_dat(
            format!(
                "<datafile><header><name>{name}</name></header><game name='Owned'><rom name='owned.bin' size='3' md5='900150983cd24fb0d6963f7d28e17f72'/></game></datafile>",
            )
            .as_bytes(),
        )
        .unwrap();
        plan.sets_mut()[0].roms[0].source = Some(crate::plan::ProviderLocator::InternetArchive {
            item_id: "owned-fixture".into(),
            file_path: "owned.bin".into(),
            file_size: Some(3),
            file_md5: Some("900150983cd24fb0d6963f7d28e17f72".into()),
        });
        plan.upgrade();
        plan
    }

    fn batch(name: &str) -> Vec<BatchPlan> {
        vec![BatchPlan {
            plan: catalog(name),
            region: None,
        }]
    }

    #[test]
    fn disjoint_runs_share_a_populated_destination_without_changing_saved_runs() -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let destination = owned.path().join("arbitrary existing destination");
        fs::create_dir(&destination)?;
        fs::write(destination.join("unrelated.notes"), b"preserve these bytes")?;
        let first = batch("First reviewed catalog");
        let mut second = batch("Second reviewed catalog");
        second[0].plan.sets_mut()[0].roms[0].name = "another.bin".into();
        let mut snapshots = Vec::new();
        for plans in [&first, &second] {
            check_download_destination(&destination, BorrowedPlan::Batch(plans), None)?;
            let layout = DesktopDestination::prepare_for_plan(
                &destination,
                BorrowedPlan::Batch(plans),
                None,
            )?;
            let saved = super::super::workspace_plan::approve_workspace_run(
                &layout.workspace,
                BorrowedPlan::Batch(plans),
                None,
            )?
            .expect("a distinct reviewed run has its own snapshot");
            assert_eq!(layout.output.as_deref(), Some(destination.as_path()));
            snapshots.push((saved.path.clone(), fs::read(saved.path)?));
        }
        let runs = list_download_runs(&destination)?;
        assert_eq!(runs.len(), 2);
        assert_ne!(runs[0].workspace, runs[1].workspace);
        assert_ne!(runs[0].run_id, runs[1].run_id);
        assert!(DesktopDestination::open(&destination).is_err());
        for run in &runs {
            let selected = DesktopDestination::open_run(&destination, &run.run_id)?;
            assert_eq!(selected.workspace, run.workspace);
            assert_eq!(selected.output.as_deref(), Some(destination.as_path()));
        }
        for (path, bytes) in snapshots {
            assert_eq!(fs::read(path)?, bytes);
        }
        assert_eq!(
            fs::read(destination.join("unrelated.notes"))?,
            b"preserve these bytes"
        );
        Ok(())
    }

    #[test]
    fn destination_review_is_read_only_for_new_and_empty_folders() -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let plans = batch("Reviewed");
        let missing = owned.path().join("new");
        check_download_destination(&missing, BorrowedPlan::Batch(&plans), None)?;
        assert!(!missing.exists());
        fs::create_dir(&missing)?;
        check_download_destination(&missing, BorrowedPlan::Batch(&plans), None)?;
        assert_eq!(fs::read_dir(&missing)?.count(), 0);
        fs::create_dir(missing.join(STATE))?;
        check_download_destination(&missing, BorrowedPlan::Batch(&plans), None)?;
        assert_eq!(fs::read_dir(missing.join(STATE))?.count(), 0);
        assert_eq!(fs::read_dir(&missing)?.count(), 1);
        Ok(())
    }

    #[test]
    fn canceled_folder_review_and_admission_do_not_create_or_modify_state() -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let plans = batch("Stopped before admission");
        let stopped = AtomicBool::new(true);
        for present in [false, true] {
            let destination = owned.path().join(format!("canceled-{present}"));
            if present {
                fs::create_dir(&destination)?;
                fs::write(destination.join("owned.bin"), b"abc")?;
            }
            assert_eq!(
                check_download_destination_with_stop(
                    &destination,
                    BorrowedPlan::Batch(&plans),
                    None,
                    &stopped
                )
                .unwrap_err()
                .kind(),
                io::ErrorKind::Interrupted
            );
            assert_eq!(
                DesktopDestination::prepare_for_plan_with_stop(
                    &destination,
                    BorrowedPlan::Batch(&plans),
                    None,
                    &stopped
                )
                .err()
                .unwrap()
                .kind(),
                io::ErrorKind::Interrupted
            );
            assert_eq!(destination.exists(), present);
            assert!(!destination.join(STATE).exists());
            if present {
                assert_eq!(fs::read(destination.join("owned.bin"))?, b"abc");
            }
        }
        assert_eq!(
            list_download_runs_with_stop(owned.path(), &stopped)
                .unwrap_err()
                .kind(),
            io::ErrorKind::Interrupted
        );
        Ok(())
    }

    #[test]
    fn arbitrary_destination_names_and_shapes_do_not_claim_internal_workspace_identity()
    -> io::Result<()> {
        for name in [
            ".retro-fetcher".to_owned(),
            format!(".retro-fetcher/runs/{}", "a".repeat(64)),
        ] {
            for populated in [false, true] {
                let owned = tempfile::tempdir()?;
                let destination = owned.path().join(&name);
                fs::create_dir_all(&destination)?;
                if populated {
                    fs::write(destination.join("reviewed-plan.json"), b"unrelated file")?;
                    fs::write(destination.join("runs"), b"ordinary user file")?;
                }
                let plans = batch("Arbitrary destination");
                check_download_destination(&destination, BorrowedPlan::Batch(&plans), None)?;
                assert!(!destination.join(STATE).exists());
                let layout = DesktopDestination::prepare_for_plan(
                    &destination,
                    BorrowedPlan::Batch(&plans),
                    None,
                )?;
                assert_eq!(
                    layout.output.as_deref(),
                    Some(destination.as_path()),
                    "{name}, populated={populated}"
                );
                assert_eq!(
                    layout.workspace.parent(),
                    Some(destination.join(STATE).join(RUNS).as_path())
                );
                super::super::workspace_plan::approve_workspace_run(
                    &layout.workspace,
                    BorrowedPlan::Batch(&plans),
                    None,
                )?;
                let listed = list_download_runs(&destination)?;
                assert_eq!(listed.len(), 1);
                assert_eq!(listed[0].workspace, layout.workspace);
                assert_eq!(
                    output_for_workspace(&layout.workspace)?.as_deref(),
                    Some(destination.as_path())
                );
                if populated {
                    assert_eq!(
                        fs::read(destination.join("reviewed-plan.json"))?,
                        b"unrelated file"
                    );
                    assert_eq!(fs::read(destination.join("runs"))?, b"ordinary user file");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn destination_review_preserves_unrelated_content_and_rejects_non_directory_targets()
    -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let plans = batch("Reviewed");
        let occupied = owned.path().join("occupied");
        fs::create_dir(&occupied)?;
        fs::write(occupied.join("sentinel"), b"keep existing data")?;
        let file = owned.path().join("file");
        fs::write(&file, b"keep existing file")?;
        let missing_parent = owned.path().join("missing-parent").join("new");
        for (name, destination) in [
            ("regular file", file.as_path()),
            ("missing parent", missing_parent.as_path()),
            ("empty path", Path::new("")),
        ] {
            assert!(
                check_download_destination(destination, BorrowedPlan::Batch(&plans), None).is_err(),
                "{name}",
            );
        }
        check_download_destination(&occupied, BorrowedPlan::Batch(&plans), None)?;
        fs::create_dir(occupied.join(STATE))?;
        check_download_destination(&occupied, BorrowedPlan::Batch(&plans), None)?;
        assert_eq!(fs::read(occupied.join("sentinel"))?, b"keep existing data");
        assert_eq!(fs::read(&file)?, b"keep existing file");
        assert!(!owned.path().join("missing-parent").exists());
        assert_eq!(fs::read_dir(occupied.join(STATE))?.count(), 0);
        Ok(())
    }

    #[test]
    fn destination_review_preserves_each_exact_saved_batch() -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let destination = owned.path().join("download");
        let plans = batch("Reviewed");
        let layout =
            DesktopDestination::prepare_for_plan(&destination, BorrowedPlan::Batch(&plans), None)?;
        let saved = super::super::workspace_plan::approve_workspace_run(
            &layout.workspace,
            BorrowedPlan::Batch(&plans),
            None,
        )?
        .expect("batch approval has a saved definition");
        let before = fs::read(&saved.path)?;
        check_download_destination(&destination, BorrowedPlan::Batch(&plans), None)?;
        let different = batch("Different");
        check_download_destination(&destination, BorrowedPlan::Batch(&different), None)?;
        assert_eq!(fs::read(&saved.path)?, before);
        assert_eq!(fs::read_dir(&layout.workspace)?.count(), 1);
        assert_eq!(fs::read_dir(&destination)?.count(), 1);
        Ok(())
    }

    #[test]
    fn unstarted_legacy_approval_survives_independent_named_runs() -> io::Result<()> {
        for direct in [false, true] {
            let owned = tempfile::tempdir()?;
            let destination = owned.path().join("existing destination");
            fs::create_dir(&destination)?;
            let legacy = if direct {
                destination.clone()
            } else {
                destination.join(STATE)
            };
            if !direct {
                fs::create_dir(&legacy)?;
            }
            let old = batch("Legacy catalog");
            let saved = super::super::workspace_plan::approve_workspace_run(
                &legacy,
                BorrowedPlan::Batch(&old),
                None,
            )?
            .unwrap();
            let old_bytes = fs::read(&saved.path)?;
            let mut next = batch("Another catalog");
            next[0].plan.sets_mut()[0].roms[0].name = "different.bin".into();
            let layout = DesktopDestination::prepare_for_plan(
                &destination,
                BorrowedPlan::Batch(&next),
                None,
            )?;
            super::super::workspace_plan::approve_workspace_run(
                &layout.workspace,
                BorrowedPlan::Batch(&next),
                None,
            )?;
            assert_eq!(
                list_download_runs(&destination)?.len(),
                2,
                "direct legacy: {direct}"
            );
            let restored = DesktopDestination::open_for_plan(
                &destination,
                BorrowedPlan::Batch(&old),
                Some(&saved.fingerprint),
            )?;
            assert_eq!(restored.workspace, legacy);
            assert_eq!(fs::read(&saved.path)?, old_bytes);
            assert!(!legacy.join("reviewed-plan.sha256").exists());
            assert_eq!(
                super::super::workspace_plan::open_workspace_run(&legacy)?.fingerprint,
                saved.fingerprint
            );
        }
        Ok(())
    }

    #[test]
    fn copied_duplicate_histories_never_silently_select_the_legacy_run() -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let destination = owned.path().join("copied histories");
        let plans = batch("Same reviewed definition");
        let layout =
            DesktopDestination::prepare_for_plan(&destination, BorrowedPlan::Batch(&plans), None)?;
        let saved = super::super::workspace_plan::approve_workspace_run(
            &layout.workspace,
            BorrowedPlan::Batch(&plans),
            None,
        )?
        .unwrap();
        let legacy = destination.join(STATE);
        let snapshot = fs::read(&saved.path)?;
        fs::write(legacy.join("reviewed-plan.json"), &snapshot)?;
        for workspace in [&legacy, &layout.workspace] {
            fs::write(workspace.join("reviewed-plan.sha256"), &saved.fingerprint)?;
        }
        fs::write(legacy.join("history.control"), b"legacy history")?;
        fs::write(layout.workspace.join("history.control"), b"named history")?;
        assert_eq!(list_download_runs(&destination)?.len(), 2);
        let error = DesktopDestination::open_for_plan(
            &destination,
            BorrowedPlan::Batch(&plans),
            Some(&saved.fingerprint),
        )
        .err()
        .expect("a visible folder cannot guess between duplicate histories");
        assert!(
            error.to_string().contains("duplicate recovery histories"),
            "{error}"
        );
        assert!(
            check_download_destination(
                &destination,
                BorrowedPlan::Batch(&plans),
                Some(&saved.fingerprint)
            )
            .is_err()
        );
        assert!(
            DesktopDestination::prepare_for_plan(
                &destination,
                BorrowedPlan::Batch(&plans),
                Some(&saved.fingerprint)
            )
            .is_err()
        );
        for workspace in [&legacy, &layout.workspace] {
            let selected = DesktopDestination::open_for_plan(
                workspace,
                BorrowedPlan::Batch(&plans),
                Some(&saved.fingerprint),
            )?;
            assert_eq!(&selected.workspace, workspace);
            assert_eq!(fs::read(workspace.join("reviewed-plan.json"))?, snapshot);
        }
        assert_eq!(fs::read(legacy.join("history.control"))?, b"legacy history");
        assert_eq!(
            fs::read(layout.workspace.join("history.control"))?,
            b"named history"
        );
        Ok(())
    }

    #[test]
    fn a_package_containing_matching_bytes_is_not_an_existing_final_file() -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let destination = owned.path().join("wrong final bytes");
        fs::create_dir(&destination)?;
        let target = destination.join("owned.bin");
        let mut zip = zip::ZipWriter::new(fs::File::create(&target)?);
        zip.start_file("owned.bin", zip::write::SimpleFileOptions::default())?;
        zip.write_all(b"abc")?;
        zip.finish()?;
        let before = fs::read(&target)?;
        let plans = batch("Expected raw bytes");
        let error = check_download_destination(&destination, BorrowedPlan::Batch(&plans), None)
            .unwrap_err();
        assert!(error.to_string().contains("owned.bin"), "{error}");
        assert!(!destination.join(STATE).exists());
        assert_eq!(fs::read(&target)?, before);
        Ok(())
    }

    #[test]
    fn proposed_output_paths_detect_real_conflicts_before_creating_run_state() -> io::Result<()> {
        struct Case {
            name: &'static str,
            output: &'static str,
            existing: &'static str,
            directory: bool,
        }
        for case in [
            Case {
                name: "different file",
                output: "owned.bin",
                existing: "owned.bin",
                directory: false,
            },
            Case {
                name: "directory at file",
                output: "owned.bin",
                existing: "owned.bin",
                directory: true,
            },
            Case {
                name: "file at parent",
                output: "folder/owned.bin",
                existing: "folder",
                directory: false,
            },
            Case {
                name: "reserved recovery",
                output: ".retro-fetcher/owned.bin",
                existing: "notes",
                directory: false,
            },
        ] {
            let owned = tempfile::tempdir()?;
            let destination = owned.path().join("populated");
            fs::create_dir(&destination)?;
            let existing = destination.join(case.existing);
            if case.directory {
                fs::create_dir(&existing)?;
            } else {
                fs::write(&existing, b"preserve existing content")?;
            }
            let mut plans = batch("Reviewed");
            plans[0].plan.sets_mut()[0].roms[0].name = case.output.into();
            assert!(
                check_download_destination(&destination, BorrowedPlan::Batch(&plans), None)
                    .is_err(),
                "{}",
                case.name
            );
            assert!(!destination.join(STATE).exists(), "{}", case.name);
            if !case.directory {
                assert_eq!(
                    fs::read(&existing)?,
                    b"preserve existing content",
                    "{}",
                    case.name
                );
            }
        }
        Ok(())
    }

    #[test]
    fn torrent_collision_uses_the_original_container_path_without_borrowing_receipts()
    -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let destination = owned.path().join("torrent output");
        fs::create_dir(&destination)?;
        let mut plans = batch("Torrent catalog");
        plans[0].plan.sets_mut()[0].roms[0].source = Some(
            crate::plan::ProviderLocator::BitTorrent(crate::torrent::TorrentFile {
                info_hash: "a".repeat(40),
                index: 0,
                path: "Original.zip".into(),
                size: 3,
            }),
        );
        plans[0].plan.upgrade();
        fs::write(destination.join("Original.zip"), b"abc")?;
        let error = check_download_destination(&destination, BorrowedPlan::Batch(&plans), None)
            .unwrap_err();
        assert!(error.to_string().contains("Original.zip"), "{error}");
        assert!(
            error.to_string().contains("no verification receipt"),
            "{error}"
        );
        assert_eq!(fs::read(destination.join("Original.zip"))?, b"abc");
        assert!(!destination.join(STATE).exists());
        Ok(())
    }

    #[test]
    fn existing_case_and_normalization_aliases_follow_native_filesystem_identity() -> io::Result<()>
    {
        for (existing, proposed) in [("Owned.bin", "owned.bin"), ("café.bin", "café.bin")] {
            let owned = tempfile::tempdir()?;
            let destination = owned.path().join("native aliases");
            fs::create_dir(&destination)?;
            fs::write(destination.join(existing), b"xyz")?;
            let mut plans = batch("Reviewed");
            plans[0].plan.sets_mut()[0].roms[0].name = proposed.into();
            let aliases = super::super::metadata_if_present(&destination.join(proposed))?.is_some();
            let result =
                check_download_destination(&destination, BorrowedPlan::Batch(&plans), None);
            assert_eq!(result.is_err(), aliases, "{existing:?} / {proposed:?}");
            assert_eq!(fs::read(destination.join(existing))?, b"xyz");
            assert!(!destination.join(STATE).exists());
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn redirected_output_files_and_parents_are_never_followed() -> io::Result<()> {
        use std::os::unix::fs::symlink;
        let owned = tempfile::tempdir()?;
        let outside = owned.path().join("outside");
        fs::create_dir(&outside)?;
        fs::write(outside.join("owned.bin"), b"preserve outside")?;
        for parent_link in [false, true] {
            let destination = owned.path().join(format!("output-{parent_link}"));
            fs::create_dir(&destination)?;
            let mut plans = batch("Reviewed");
            if parent_link {
                symlink(&outside, destination.join("redirect"))?;
                plans[0].plan.sets_mut()[0].roms[0].name = "redirect/owned.bin".into();
            } else {
                symlink(outside.join("owned.bin"), destination.join("owned.bin"))?;
            }
            assert!(
                check_download_destination(&destination, BorrowedPlan::Batch(&plans), None)
                    .is_err()
            );
            assert!(!destination.join(STATE).exists());
            assert_eq!(fs::read(outside.join("owned.bin"))?, b"preserve outside");
        }
        Ok(())
    }

    #[test]
    fn destination_approval_rechecks_changes_after_a_successful_preview() -> io::Result<()> {
        let owned = tempfile::tempdir()?;
        let plans = batch("Reviewed");
        for existing_state in [false, true] {
            let destination = owned.path().join(format!("download-{existing_state}"));
            fs::create_dir(&destination)?;
            if existing_state {
                fs::create_dir(destination.join(STATE))?;
            }
            check_download_destination(&destination, BorrowedPlan::Batch(&plans), None)?;
            fs::write(destination.join("owned.bin"), b"arrived after review")?;
            assert!(
                DesktopDestination::prepare_for_plan(
                    &destination,
                    BorrowedPlan::Batch(&plans),
                    None
                )
                .is_err()
            );
            assert_eq!(
                fs::read(destination.join("owned.bin"))?,
                b"arrived after review"
            );
            assert_eq!(destination.join(STATE).exists(), existing_state);
            if existing_state {
                assert_eq!(fs::read_dir(destination.join(STATE))?.count(), 0);
            }
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn destination_review_rejects_directory_links_without_following_them() -> io::Result<()> {
        use std::os::unix::fs::symlink;

        let owned = tempfile::tempdir()?;
        let real = owned.path().join("real");
        fs::create_dir(&real)?;
        let linked = owned.path().join("linked");
        symlink(&real, &linked)?;
        let plans = batch("Reviewed");
        for destination in [&linked, &linked.join("new")] {
            assert!(
                check_download_destination(destination, BorrowedPlan::Batch(&plans), None).is_err()
            );
        }
        let destination = owned.path().join("download");
        fs::create_dir(&destination)?;
        symlink(&real, destination.join(STATE))?;
        assert!(
            check_download_destination(&destination, BorrowedPlan::Batch(&plans), None).is_err()
        );
        assert_eq!(fs::read_dir(&real)?.count(), 0);
        Ok(())
    }
}
