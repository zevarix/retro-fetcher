use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::application::{Session, internet_archive_item_id};
use crate::edgeemu::EdgeEmu;
use crate::package::ArchiveFormat;
use crate::plan::{Plan, PlanKind, ProviderLocator, Rom};
use crate::source_suggestions::{self, AlreadySelected};
use crate::sources::{GithubReleaseScope, SourceId, SourcePreferences, SourceReview};
use crate::verification::ZipMemberListing;
use crate::{discover_command, path_error, safe_diagnostic};

const APP_VERSION: &str = concat!("Retro Fetcher ", env!("CARGO_PKG_VERSION"));
const HELP: &str = "\
Find, download, and verify files from a portable plan.

Usage:
  retro-fetcher preview-dat <dat>
  retro-fetcher plan <dat> <new-plan.json>
  retro-fetcher plan-torrent (--dat <dat> | --plan <plan.json>) <row> <magnet>
                             <new-plan.json> [--file-index <index>]
  retro-fetcher plan-minerva (--dat <dat> | --plan <plan.json>) <row> <scope>
                             [--choose <candidate-key> <new-plan.json>]
  retro-fetcher plan-edgeemu (--dat <dat> | --plan <plan.json>) <row>
                              [--choose <system> <archive.zip> <new-plan.json>]
  retro-fetcher plan-url <archive-url> <new-plan.json>
  retro-fetcher preview <plan.json>
  retro-fetcher preview-zip <plan.json> <row>
  retro-fetcher compare <plan.json> <row> [--item <item-id-or-link> | --release <owner/repo@tag>]
  retro-fetcher select <plan.json> <new-plan.json> [--skip <row>] [--restore <row>]
                       [--keep <row,row,...>] [--choose <row> <item> <exact-file-path>]
                       [--choose-release <row> <owner/repo@tag> <asset-name>]
                       [--choose-manifest <row> <manifest-id> <asset-id>]
  retro-fetcher export-csv <plan.json> <new-review.csv>
  retro-fetcher suggest (--dat <dat> | --plan <plan.json>) [--item <item-id-or-link>]
  retro-fetcher discover (--dat <dat> | --plan <plan.json>) --item <item-id-or-link> [--item <next-item>] [--save <new-plan.json>]
  retro-fetcher discover (--dat <dat> | --plan <plan.json>) --sources <sources.json> [--save <new-plan.json>]
  retro-fetcher workspace-status <plan.json> --workspace <folder> [--export-csv <new-results.csv>]
  retro-fetcher download <plan.json> --workspace <folder> --approve <plan-sha256>
                         [--allow-peers] [--retry-row <row> | --restart-row <row>]
  retro-fetcher handoff <plan.json> --workspace <folder>
  retro-fetcher --version";

pub fn run_cli() -> ExitCode {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    match run(&arguments, &mut io::stdout().lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Retro Fetcher: {}", safe_diagnostic(&error.to_string()));
            if error.kind() == io::ErrorKind::Interrupted {
                ExitCode::from(130)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

fn run(arguments: &[OsString], output: &mut impl Write) -> io::Result<()> {
    match arguments {
        [] => writeln!(output, "{APP_VERSION}"),
        [flag] if flag == "--version" || flag == "-V" => writeln!(output, "{APP_VERSION}"),
        [flag] if flag == "--help" || flag == "-h" => writeln!(output, "{APP_VERSION}\n\n{HELP}"),
        [command, input] if command == "preview-dat" => {
            let path = Path::new(input);
            let plan = Plan::open_dat(path).map_err(|error| path_error("read DAT", path, error))?;
            preview(&plan, output)
        }
        [command, input, output_path] if command == "plan" => {
            let input = Path::new(input);
            let path = Path::new(output_path);
            let plan =
                Plan::open_dat(input).map_err(|error| path_error("read DAT", input, error))?;
            plan.save(path)
                .map_err(|error| path_error("save plan", path, error))?;
            writeln!(output, "Saved plan to {path:?}")
        }
        [command, url, destination] if command == "plan-url" => {
            let url = url.to_str().ok_or_else(invalid_usage)?;
            let prefs = SourcePreferences::open_local()?;
            let mut session = Session::open_archive_url(url, &prefs, output)?;
            let path = Path::new(destination);
            session
                .save(path)
                .map_err(|error| path_error("save plan", path, error))?;
            writeln!(
                output,
                "Saved Archive file review to {path:?}. Run preview to review and select files."
            )
        }
        [
            command,
            input_kind,
            input,
            row,
            magnet,
            destination,
            selection @ ..,
        ] if command == "plan-torrent" => {
            let row = review_row(row)?;
            let magnet = magnet.to_str().ok_or_else(invalid_usage)?;
            let index = match selection {
                [] => None,
                [flag, index] if flag == "--file-index" => Some(
                    index
                        .to_str()
                        .and_then(|index| index.parse::<usize>().ok())
                        .ok_or_else(invalid_usage)?,
                ),
                _ => return Err(invalid_usage()),
            };
            let mut session = open_dat_session(input_kind, Path::new(input))?;
            let stopped = stop_signal()?;
            writeln!(output, "Contacting BitTorrent peers for file metadata.")?;
            output.flush()?;
            session.choose_torrent(row, magnet, index, &stopped)?;
            let path = Path::new(destination);
            session
                .save(path)
                .map_err(|error| path_error("save plan", path, error))?;
            writeln!(output, "Saved BitTorrent file review to {path:?}.")
        }
        [command, input_kind, input, row, scope, selection @ ..] if command == "plan-minerva" => {
            let row = review_row(row)?;
            let scope = scope.to_str().ok_or_else(invalid_usage)?;
            let selection = match selection {
                [] => None,
                [flag, key, destination] if flag == "--choose" => Some((
                    key.to_str().ok_or_else(invalid_usage)?,
                    Path::new(destination),
                )),
                _ => return Err(invalid_usage()),
            };
            let mut session = open_dat_session(input_kind, Path::new(input))?;
            plan_minerva(&mut session, row, scope, selection, output)
        }
        [command, input_kind, input, row, selection @ ..] if command == "plan-edgeemu" => {
            if !SourcePreferences::open_local()?.is_enabled(SourceId::EdgeEmu) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Enable EdgeEmu in Sources before searching it.",
                ));
            }
            let row = review_row(row)?;
            let selection = match selection {
                [] => None,
                [flag, system, name, destination] if flag == "--choose" => Some((
                    system.to_str().ok_or_else(invalid_usage)?,
                    name.to_str().ok_or_else(invalid_usage)?,
                    Path::new(destination),
                )),
                _ => return Err(invalid_usage()),
            };
            let mut session = open_dat_session(input_kind, Path::new(input))?;
            plan_edge_emu(&mut session, row, selection, output)
        }
        [command, input] if command == "preview" => {
            let path = Path::new(input);
            let (plan, fingerprint) = Plan::open_with_fingerprint(path)
                .map_err(|error| path_error("read plan", path, error))?;
            preview(&plan, output)?;
            writeln!(output, "Plan SHA-256 {fingerprint}")
        }
        [command, input, row] if command == "preview-zip" => {
            preview_zip_members(Path::new(input), review_row(row)?, output)
        }
        [command, input, row, scope @ ..] if command == "compare" => {
            let mut session = Session::open_plan(Path::new(input))?;
            let row = review_row(row)?;
            let preferences = match scope {
                [] => SourcePreferences::open_local()?,
                [flag, value] if flag == "--item" => comparison_scope(value)?,
                [flag, value] if flag == "--release" => comparison_release(value)?,
                _ => return Err(invalid_usage()),
            };
            session.compare_row(row, &preferences, output)?;
            if let Some(comparison) = session.comparison() {
                writeln!(
                    output,
                    "Row {} — candidates are unverified",
                    comparison.row + 1
                )?;
                for choice in &comparison.candidates {
                    let size = choice
                        .size
                        .map(|bytes| format!("{bytes} bytes"))
                        .unwrap_or_else(|| "unknown size".into());
                    writeln!(
                        output,
                        "  {} {:?}, file {:?}, {size} — {}",
                        choice.provider, choice.item_id, choice.file_path, choice.evidence
                    )?;
                    if let Some(id) = choice.manifest_asset_id() {
                        writeln!(output, "    Manifest asset {id}")?;
                    }
                    if let Some(host) = choice.local_transfer_host() {
                        writeln!(output, "    Transfer host {host}")?;
                    }
                }
                if comparison.candidates.is_empty() {
                    writeln!(output, "No compatible candidates in the selected sources")?;
                }
            }
            Ok(())
        }
        [command, input, destination, edits @ ..] if command == "select" => {
            let mut session = Session::open_plan(Path::new(input))?;
            edit_selection(&mut session, edits, output)?;
            let destination = Path::new(destination);
            session.save(destination)?;
            writeln!(output, "Saved reviewed selection to {destination:?}")?;
            writeln!(
                output,
                "Plan SHA-256 {}",
                session.plan_fingerprint().unwrap_or_default()
            )
        }
        [command, input, destination] if command == "export-csv" => {
            let session = Session::open_plan(Path::new(input))?;
            let destination = Path::new(destination);
            session.export_csv(destination)?;
            writeln!(output, "Exported review to {destination:?}")
        }
        [command, kind, input, scope @ ..] if command == "suggest" => {
            let item = match scope {
                [] => None,
                [flag, value] if flag == "--item" => Some(scope_item(value)?),
                _ => return Err(invalid_usage()),
            };
            let plan = open_discovery_input(kind, Path::new(input))?;
            if !SourcePreferences::open_local()?.internet_archive_enabled() {
                return Err(io::Error::other(SourceReview::Disabled.reason()));
            }
            let suggestions =
                source_suggestions::suggest(&plan, item, AlreadySelected::PlanSources, output)?;
            source_suggestions::report(&suggestions, output)
        }
        [command, kind, input, scope @ ..] if command == "discover" => {
            let plan = open_discovery_input(kind, Path::new(input))?;
            run_discovery(plan, scope, output)
        }
        [command, input, flag, workspace]
            if command == "workspace-status" && flag == "--workspace" =>
        {
            let session = Session::open_plan(Path::new(input))?;
            let status = session.workspace_status(Path::new(workspace))?;
            for row in status.rows {
                write!(output, "Row {} — {}", row.row, row.outcome.label())?;
                if let (Some(bytes), Some(total)) = (row.bytes_downloaded, row.total_bytes) {
                    write!(output, " — {bytes}/{total} bytes")?;
                }
                if let Some(failure) = row.failure_kind {
                    write!(output, " — {}", failure.label())?;
                }
                if let Some(detail) = row.detail {
                    write!(output, " — {}", safe_diagnostic(&detail))?;
                }
                writeln!(output)?;
            }
            Ok(())
        }
        [command, input, flag, workspace, export, destination]
            if command == "workspace-status"
                && flag == "--workspace"
                && export == "--export-csv" =>
        {
            let session = Session::open_plan(Path::new(input))?;
            let path = Path::new(destination);
            session
                .export_workspace_csv(Path::new(workspace), path)
                .map_err(|error| path_error("export workspace results", path, error))?;
            writeln!(output, "Exported workspace results to {path:?}")
        }
        [command, input, flag, workspace] if command == "handoff" && flag == "--workspace" => {
            let path = Path::new(input);
            let (plan, fingerprint) = Plan::open_with_fingerprint(path)
                .map_err(|error| path_error("read plan", path, error))?;
            report_handoff(&plan, &fingerprint, Path::new(workspace), output)
        }
        [
            command,
            input,
            workspace_flag,
            workspace,
            approve_flag,
            approval,
            recovery @ ..,
        ] if command == "download"
            && workspace_flag == "--workspace"
            && approve_flag == "--approve" =>
        {
            let path = Path::new(input);
            let session =
                Session::open_plan(path).map_err(|error| path_error("read plan", path, error))?;
            if approval
                .to_str()
                .zip(session.plan_fingerprint())
                .is_none_or(|(approval, fingerprint)| !approval.eq_ignore_ascii_case(fingerprint))
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Plan SHA-256 differs from the approval. Preview this plan again before downloading.",
                ));
            }
            let mut preferences = SourcePreferences::open_local()?;
            let recovery = match recovery {
                [flag, rest @ ..] if flag == "--allow-peers" => {
                    preferences.set_enabled(SourceId::BitTorrentMagnet, true);
                    rest
                }
                _ => recovery,
            };
            let retry = match recovery {
                [] => None,
                [flag, row] if flag == "--retry-row" || flag == "--restart-row" => {
                    Some((review_row(row)? + 1, flag == "--restart-row"))
                }
                _ => return Err(invalid_usage()),
            };
            let stopped = stop_signal()?;
            let result = if let Some((row, restart_partial)) = retry {
                session.retry_row(
                    Path::new(workspace),
                    &preferences,
                    row,
                    restart_partial,
                    &stopped,
                    output,
                )
            } else {
                session.download(Path::new(workspace), &preferences, &stopped, output)
            };
            result.map_err(|error| {
                if error.kind() == io::ErrorKind::BrokenPipe {
                    io::Error::other(
                        "Output closed during download. Reopen the workspace to resume.",
                    )
                } else {
                    error
                }
            })
        }
        _ => Err(invalid_usage()),
    }
}

fn stop_signal() -> io::Result<Arc<AtomicBool>> {
    let stopped = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&stopped);
    ctrlc::set_handler(move || signal.store(true, Ordering::Relaxed)).map_err(io::Error::other)?;
    Ok(stopped)
}

fn open_dat_session(kind: &OsStr, path: &Path) -> io::Result<Session> {
    match kind.to_str() {
        Some("--dat") => {
            Session::open_dat(path).map_err(|error| path_error("read DAT", path, error))
        }
        Some("--plan") => {
            Session::open_plan(path).map_err(|error| path_error("read plan", path, error))
        }
        _ => Err(invalid_usage()),
    }
}

fn plan_minerva(
    session: &mut Session,
    row: usize,
    scope: &str,
    selection: Option<(&str, &Path)>,
    output: &mut impl Write,
) -> io::Result<()> {
    writeln!(output, "Reading MiNERVA catalog for row {}", row + 1)?;
    output.flush()?;
    let from_directory = selection.is_some_and(|(key, _)| key.ends_with(":directory"));
    let results = if from_directory {
        session.search_minerva_directory(row, scope)?
    } else {
        session.search_minerva(row, scope)?
    };
    if let Some((key, destination)) = selection {
        let candidate = results
            .candidates
            .iter()
            .find(|candidate| {
                (from_directory && candidate.directory_key() == key)
                    || (!from_directory && candidate.key() == key)
            })
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "The selected candidate is no longer in the search results. Search again.",
                )
            })?;
        let stopped = stop_signal()?;
        writeln!(
            output,
            "Contacting BitTorrent peers for metadata for {:?}.",
            candidate.path
        )?;
        output.flush()?;
        session.choose_minerva(row, candidate, &stopped)?;
        session
            .save(destination)
            .map_err(|error| path_error("save plan", destination, error))?;
        return writeln!(
            output,
            "Saved MiNERVA file review to {destination:?}. Run preview before downloading."
        );
    }
    if results.candidates.is_empty() {
        writeln!(output, "No compatible file-scoped MiNERVA candidates.")?;
    }
    for candidate in results.candidates {
        writeln!(
            output,
            "  {} {:?} (unverified)",
            candidate.key(),
            candidate.path,
        )?;
    }
    if results.truncated {
        writeln!(
            output,
            "The MiNERVA listing is incomplete or has conflicting results."
        )?;
    }
    Ok(())
}

fn plan_edge_emu(
    session: &mut Session,
    row: usize,
    selection: Option<(&str, &str, &Path)>,
    output: &mut impl Write,
) -> io::Result<()> {
    let provider = EdgeEmu::new();
    writeln!(output, "Reading public EdgeEmu listing for row {}", row + 1)?;
    output.flush()?;
    let candidates = session.search_edge_emu(row, &provider)?;
    if let Some((system, name, destination)) = selection {
        let candidate = candidates
            .iter()
            .find(|candidate| candidate.system == system && candidate.name == name)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "The exact EdgeEmu candidate is no longer listed. Search again.",
                )
            })?;
        session.choose_edge_emu(row, candidate, &provider)?;
        session
            .save(destination)
            .map_err(|error| path_error("save plan", destination, error))?;
        return writeln!(
            output,
            "Saved EdgeEmu ZIP review to {destination:?}. Run preview before downloading."
        );
    }
    if candidates.is_empty() {
        writeln!(output, "No exact EdgeEmu ZIP matches for this DAT row.")?;
    }
    for candidate in candidates {
        writeln!(
            output,
            "  {} {:?} (unverified)",
            candidate.system, candidate.name
        )?;
    }
    Ok(())
}

fn open_discovery_input(kind: &OsString, path: &Path) -> io::Result<Plan> {
    match kind.to_str() {
        Some("--dat") => Plan::open_dat(path).map_err(|error| path_error("read DAT", path, error)),
        Some("--plan") => {
            let plan = Plan::open(path).map_err(|error| path_error("read plan", path, error))?;
            if plan.kind() == PlanKind::ArchiveFiles {
                Err(io::Error::other(
                    "Choose files from the Archive listing for this plan",
                ))
            } else {
                Ok(plan)
            }
        }
        _ => Err(invalid_usage()),
    }
}

fn scope_item(value: &OsString) -> io::Result<&str> {
    internet_archive_item_id(value.to_str().ok_or_else(invalid_usage)?)
}

fn comparison_scope(item: &OsString) -> io::Result<SourcePreferences> {
    if !SourcePreferences::open_local()?.internet_archive_enabled() {
        return Err(io::Error::other(SourceReview::Disabled.reason()));
    }
    SourcePreferences::from_internet_archive_items(true, vec![scope_item(item)?.to_owned()])
}

fn comparison_release(release: &OsString) -> io::Result<SourcePreferences> {
    if !SourcePreferences::open_local()?.is_enabled(SourceId::GithubReleases) {
        return Err(io::Error::other(SourceReview::Disabled.reason()));
    }
    let mut preferences = SourcePreferences::default();
    preferences.set_enabled(SourceId::InternetArchiveItems, false);
    preferences.set_enabled(SourceId::GithubReleases, true);
    preferences.add_github_release(GithubReleaseScope::parse(
        release.to_str().ok_or_else(invalid_usage)?,
    )?)?;
    Ok(preferences)
}

fn review_row(value: &OsStr) -> io::Result<usize> {
    value
        .to_str()
        .and_then(|value| value.parse::<usize>().ok())
        .and_then(|row| row.checked_sub(1))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "ROM row numbers start at 1"))
}

fn preview_zip_members(path: &Path, row: usize, output: &mut impl Write) -> io::Result<()> {
    let (plan, fingerprint) =
        Plan::open_with_fingerprint(path).map_err(|error| path_error("read plan", path, error))?;
    let rows = || plan.sets().iter().flat_map(|set| &set.roms);
    let selected = rows().nth(row).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "The ROM row is not in the plan",
        )
    })?;
    let source = selected.source.as_ref().filter(|source| {
        plan.kind() == PlanKind::Dat
            && !selected.skipped
            && matches!(source, ProviderLocator::InternetArchive { .. })
            && ArchiveFormat::for_member(source.file_path(), &selected.name)
                == Some(ArchiveFormat::Zip)
    });
    let Some(source) = source else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Select a DAT member row with an Internet Archive ZIP candidate first",
        ));
    };
    if !SourcePreferences::open_local()?.is_enabled(source.source_id()) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            SourceReview::Disabled.reason(),
        ));
    }

    let stopped = stop_signal()?;
    writeln!(
        output,
        "Checking ZIP directory for item {:?}, file {:?}",
        source.scope_label(),
        source.file_path()
    )?;
    output.flush()?;
    let members = crate::transfer::preview_zip(source, &stopped).map_err(|error| {
        let kind = error.kind();
        if matches!(
            kind,
            io::ErrorKind::Unsupported | io::ErrorKind::InvalidData
        ) {
            io::Error::new(
                kind,
                format!("{error}. Use preview to review the regular download plan."),
            )
        } else {
            error
        }
    })?;
    writeln!(
        output,
        "ZIP listing evidence only. The DAT hashes still need verification."
    )?;
    writeln!(output, "Plan SHA-256 {fingerprint}")?;
    for (index, rom) in rows().enumerate().filter(|(_, rom)| {
        !rom.skipped
            && rom.source.as_ref() == Some(source)
            && ArchiveFormat::for_member(source.file_path(), &rom.name) == Some(ArchiveFormat::Zip)
    }) {
        write!(output, "  Row {}, {:?} — ", index + 1, rom.name)?;
        match members.listing(&rom.name)? {
            ZipMemberListing::Listed { path, size } => {
                write!(output, "Listed as {path:?} ({size} bytes)")?;
                if rom.size.is_some_and(|expected| expected != size) {
                    write!(output, ", size differs from DAT")?;
                }
                writeln!(output)?;
            }
            ZipMemberListing::Missing => writeln!(output, "Missing")?,
            ZipMemberListing::Ambiguous => writeln!(output, "Ambiguous")?,
            ZipMemberListing::Unsupported => writeln!(output, "Unsupported member")?,
        }
    }
    Ok(())
}

fn edit_selection(
    session: &mut Session,
    mut edits: &[OsString],
    output: &mut impl Write,
) -> io::Result<()> {
    while !edits.is_empty() {
        edits = match edits {
            [flag, row, rest @ ..] if flag == "--skip" || flag == "--restore" => {
                session.set_skipped(review_row(row)?, flag == "--skip")?;
                rest
            }
            [flag, rows, rest @ ..] if flag == "--keep" => {
                let keep = rows
                    .to_str()
                    .ok_or_else(invalid_usage)?
                    .split(',')
                    .map(|row| review_row(OsStr::new(row.trim())))
                    .collect::<io::Result<HashSet<_>>>()?;
                session.select_only(&keep)?;
                rest
            }
            [flag, row, manifest_id, asset_id, rest @ ..] if flag == "--choose-manifest" => {
                let row = review_row(row)?;
                let manifest_id = manifest_id.to_str().ok_or_else(invalid_usage)?;
                let asset_id = asset_id.to_str().ok_or_else(invalid_usage)?;
                let preferences =
                    SourcePreferences::open_local()?.for_https_manifest_search(manifest_id)?;
                session.compare_row(row, &preferences, output)?;
                let index = session
                    .comparison()
                    .and_then(|comparison| {
                        comparison.candidates.iter().position(|choice| {
                            choice.item_id == manifest_id
                                && choice.manifest_asset_id() == Some(asset_id)
                        })
                    })
                    .ok_or_else(|| {
                        io::Error::other(
                            "The exact manifest asset is not among the ranked candidates",
                        )
                    })?;
                session.choose_candidate(row, index)?;
                rest
            }
            [flag, row, scope, file, rest @ ..]
                if flag == "--choose" || flag == "--choose-release" =>
            {
                let row = review_row(row)?;
                let preferences = if flag == "--choose" {
                    comparison_scope(scope)?
                } else {
                    comparison_release(scope)?
                };
                let file = file.to_str().ok_or_else(invalid_usage)?;
                session.compare_row(row, &preferences, output)?;
                let index = session
                    .comparison()
                    .and_then(|comparison| {
                        comparison
                            .candidates
                            .iter()
                            .position(|choice| choice.file_path == file)
                    })
                    .ok_or_else(|| {
                        io::Error::other(
                            "The exact file did not appear among the compatible candidates",
                        )
                    })?;
                session.choose_candidate(row, index)?;
                rest
            }
            _ => return Err(invalid_usage()),
        };
    }
    Ok(())
}

fn run_discovery(plan: Plan, scope: &[OsString], output: &mut impl Write) -> io::Result<()> {
    let (scope, save_to) = match scope {
        [scope @ .., flag, file] if flag == "--save" => (scope, Some(Path::new(file))),
        _ => (scope, None),
    };
    if let [flag, file] = scope
        && flag == "--sources"
    {
        return discover_command::run(plan, Path::new(file), save_to, output);
    }
    let mut items = Vec::new();
    for pair in scope.chunks(2) {
        let [flag, value] = pair else {
            return Err(invalid_usage());
        };
        if flag != "--item" {
            return Err(invalid_usage());
        }
        items.push(scope_item(value)?.to_owned());
    }
    if items.is_empty() {
        return Err(invalid_usage());
    }
    discover_command::run_items(
        plan,
        &SourcePreferences::open_local()?,
        items,
        save_to,
        output,
    )
}

fn invalid_usage() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "Choose a command and supply its file paths. Use --help for usage.",
    )
}

fn report_handoff(
    plan: &Plan,
    fingerprint: &str,
    workspace: &Path,
    output: &mut impl Write,
) -> io::Result<()> {
    writeln!(output, "Checking current files against the reviewed DAT")?;
    output.flush()?;
    let mut last_progress = None::<Instant>;
    let handoff = crate::download::verified_handoff(plan, fingerprint, workspace, |path| {
        if last_progress.is_none_or(|last| last.elapsed() >= Duration::from_secs(1)) {
            writeln!(output, "Checking {path:?}")?;
            output.flush()?;
            last_progress = Some(Instant::now());
        }
        Ok(())
    })?;
    let name = handoff.catalog_name.as_deref().unwrap_or("Unnamed DAT");
    writeln!(output, "Catalog {name:?}")?;
    if let Some(version) = handoff.catalog_version {
        writeln!(output, "Version {version:?}")?;
    }
    writeln!(output, "DAT SHA-256 {}", handoff.catalog_sha256)?;
    writeln!(output, "Plan SHA-256 {fingerprint}")?;
    let mut verified = handoff.verified_row_indices.into_iter().peekable();
    let mut row = 0;
    for set in plan.sets() {
        for rom in &set.roms {
            row += 1;
            let status = if verified.next_if_eq(&row).is_some() {
                "Verified"
            } else {
                "Remaining"
            };
            write!(
                output,
                "Row {row} — {status}, set {:?}, ROM {:?}",
                set.name, rom.name
            )?;
            write_rom_evidence(rom, output)?;
            write_source_evidence(rom, true, output)?;
            if let Some(reason) = rom.review_reason() {
                writeln!(output, "    {reason}")?;
            }
        }
    }
    writeln!(
        output,
        "{} verified, {} remaining",
        handoff.verified_rows, handoff.remaining_rows
    )?;
    writeln!(output, "Verified source folder {:?}", handoff.folder)?;
    writeln!(
        output,
        "Scan this folder as a source in Retro Distro and review the collection import."
    )
}

pub(crate) fn preview(plan: &Plan, output: &mut impl Write) -> io::Result<()> {
    let catalog = plan.catalog();
    let name = catalog.header.name.as_deref().unwrap_or("Unnamed DAT");
    let sets = plan.sets();
    writeln!(output, "Catalog {name:?}")?;
    if let Some(version) = &catalog.header.version {
        writeln!(output, "Version {version:?}")?;
    }
    let ordinary = plan.kind() == PlanKind::ArchiveFiles;
    if ordinary {
        writeln!(output, "Archive files — verify against the public listing")?;
        writeln!(output, "Listing SHA-256 {}", catalog.sha256)?;
    } else {
        writeln!(output, "DAT SHA-256 {}", catalog.sha256)?;
    }
    let rom_count: usize = sets.iter().map(|set| set.roms.len()).sum();
    writeln!(
        output,
        "Plan version {}, {} {}, {rom_count} {}",
        plan.version(),
        sets.len(),
        if ordinary { "items" } else { "sets" },
        if ordinary { "files" } else { "ROMs" },
    )?;
    let estimate = crate::batch::estimate(plan);
    writeln!(
        output,
        "{} selected, {} skipped, {} unresolved",
        estimate.selected, estimate.skipped, estimate.unresolved
    )?;
    writeln!(
        output,
        "New workspace estimate — {} known bytes across {} transfers ({} unknown sizes) plus {} known output bytes ({} unknown sizes)",
        estimate.transfer_bytes,
        estimate.transfer_files,
        estimate.unknown_transfers,
        estimate.output_bytes,
        estimate.unknown_outputs,
    )?;

    let mut row = 0;
    for set in sets {
        writeln!(output, "\nSet {:?}", set.name)?;
        if let Some(parent) = &set.clone_of {
            writeln!(output, "  Clone of {parent:?}")?;
        }
        if let Some(parent) = &set.rom_of {
            writeln!(output, "  ROM parent {parent:?}")?;
        }
        if let Some(parent) = &set.sample_of {
            writeln!(output, "  Needs review — inherits samples from {parent:?}")?;
        }
        if set.roms.is_empty() {
            writeln!(output, "  Needs review — set has no explicit ROM entries")?;
        }
        for entry in &set.unsupported {
            writeln!(output, "  Needs review — {entry:?}")?;
        }
        for rom in &set.roms {
            row += 1;
            let label = if ordinary { "File" } else { "ROM" };
            write!(output, "  {label} {:?}, row {row}", rom.name)?;
            write_rom_evidence(rom, output)?;
            if rom.skipped {
                writeln!(output, "    Skipped by review")?;
                if !ordinary {
                    continue;
                }
            }
            if let Some(merge) = &rom.merge {
                writeln!(output, "    Merges from {merge:?}")?;
            }
            write_source_evidence(rom, ordinary, output)?;
            if let Some(reason) = plan.kind().review_reason(rom) {
                writeln!(output, "    Needs review — {reason}")?;
            } else if !rom.skipped && rom.source.is_some() {
                writeln!(
                    output,
                    "    Source selected — file contents await verification"
                )?;
            }
        }
    }
    Ok(())
}

fn write_rom_evidence(rom: &Rom, output: &mut impl Write) -> io::Result<()> {
    if let Some(size) = rom.size {
        write!(output, ", {size} bytes")?;
    }
    for (label, value, _) in rom.hashes.digests() {
        write!(output, ", {label} {value}")?;
    }
    writeln!(output)
}

fn write_source_evidence(rom: &Rom, show_listing: bool, output: &mut impl Write) -> io::Result<()> {
    match &rom.source {
        Some(ProviderLocator::InternetArchive {
            item_id,
            file_path,
            file_md5,
            ..
        }) => {
            writeln!(
                output,
                "    Internet Archive item {item_id:?}, file {file_path:?}"
            )?;
            if show_listing && let Some(md5) = file_md5 {
                writeln!(output, "    Internet Archive listed MD5 {md5}")?;
            }
        }
        Some(ProviderLocator::GithubRelease(asset)) => {
            writeln!(
                output,
                "    GitHub release {:?}, release ID {}, asset {:?} (ID {}, {} bytes)",
                asset.scope.to_string(),
                asset.release_id,
                asset.name,
                asset.asset_id,
                asset.size
            )?;
            if let Some(sha256) = &asset.sha256 {
                writeln!(output, "    GitHub listed SHA-256 {sha256}")?;
            }
        }
        Some(ProviderLocator::BitTorrent(file)) => {
            writeln!(
                output,
                "    BitTorrent v1 {}, file #{} {:?} ({} bytes)",
                file.info_hash, file.index, file.path, file.size
            )?;
        }
        Some(ProviderLocator::EdgeEmu(asset)) => {
            writeln!(
                output,
                "    EdgeEmu system {:?}, ZIP {:?} ({} bytes)",
                asset.candidate.system, asset.candidate.name, asset.size
            )?;
        }
        Some(ProviderLocator::HttpsManifest(asset)) => {
            writeln!(
                output,
                "    HTTPS manifest {:?}, asset {:?}, file {:?} ({} bytes)",
                asset.manifest_id, asset.asset_id, asset.name, asset.size
            )?;
            if show_listing {
                writeln!(output, "    HTTPS manifest SHA-256 {}", asset.sha256)?;
            }
        }
        None => writeln!(output, "    Source unresolved")?,
    }
    if let Some(evidence) = rom.evidence {
        writeln!(output, "    Listing evidence — {}", evidence.label())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::safe_diagnostic;

    #[test]
    fn diagnostic_text_cannot_send_terminal_controls() {
        assert_eq!(safe_diagnostic("a\n\u{1b}[2J"), r"a\n\u{1b}[2J");
    }
}
