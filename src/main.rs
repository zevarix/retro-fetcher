mod dat;
mod directory;
mod discover_command;
mod discovery;
mod download;
mod internet_archive;
mod plan;
mod transfer;
mod verification;

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use plan::{PLAN_VERSION, Plan, ProviderLocator};

const APP_VERSION: &str = concat!("Retro Fetcher ", env!("CARGO_PKG_VERSION"));
const HELP: &str = "\
Find, download, and verify files from a portable plan.

Usage:
  retro-fetcher preview-dat <dat>
  retro-fetcher plan <dat> <new-plan.json>
  retro-fetcher preview <plan.json>
  retro-fetcher discover --dat <dat> --sources <sources.json> [--save <new-plan.json>]
  retro-fetcher discover --plan <plan.json> --sources <sources.json> [--save <new-plan.json>]
  retro-fetcher download <plan.json> --workspace <folder> --approve <plan-sha256>
  retro-fetcher --version";

fn main() -> ExitCode {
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
        [command, input] if command == "preview" => {
            let path = Path::new(input);
            let (plan, fingerprint) = Plan::open_with_fingerprint(path)
                .map_err(|error| path_error("read plan", path, error))?;
            preview(&plan, output)?;
            writeln!(output, "Plan SHA-256 {fingerprint}")
        }
        [command, kind, input, sources_flag, sources, save @ ..]
            if command == "discover" && sources_flag == "--sources" =>
        {
            let path = Path::new(input);
            let plan = match kind.to_str() {
                Some("--dat") => {
                    Plan::open_dat(path).map_err(|error| path_error("read DAT", path, error))?
                }
                Some("--plan") => {
                    Plan::open(path).map_err(|error| path_error("read plan", path, error))?
                }
                _ => return Err(invalid_usage()),
            };
            let save_to = match save {
                [] => None,
                [flag, file] if flag == "--save" => Some(Path::new(file)),
                _ => return Err(invalid_usage()),
            };
            discover_command::run(plan, Path::new(sources), save_to, output)
        }
        [
            command,
            input,
            workspace_flag,
            workspace,
            approve_flag,
            approval,
        ] if command == "download"
            && workspace_flag == "--workspace"
            && approve_flag == "--approve" =>
        {
            let path = Path::new(input);
            let (plan, fingerprint) = Plan::open_with_fingerprint(path)
                .map_err(|error| path_error("read plan", path, error))?;
            if approval
                .to_str()
                .is_none_or(|approval| !approval.eq_ignore_ascii_case(&fingerprint))
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Plan SHA-256 differs from the approval. Preview this plan again before downloading.",
                ));
            }
            let stopped = Arc::new(AtomicBool::new(false));
            let signal = Arc::clone(&stopped);
            ctrlc::set_handler(move || signal.store(true, Ordering::Relaxed))
                .map_err(io::Error::other)?;
            download::run(&plan, &fingerprint, Path::new(workspace), &stopped, output).map_err(
                |error| {
                    if error.kind() == io::ErrorKind::BrokenPipe {
                        io::Error::other(
                            "Output closed during download. Reopen the workspace to resume.",
                        )
                    } else {
                        error
                    }
                },
            )
        }
        _ => Err(invalid_usage()),
    }
}

fn invalid_usage() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "Choose a command and supply its file paths. Use --help for usage.",
    )
}

fn preview(plan: &Plan, output: &mut impl Write) -> io::Result<()> {
    let catalog = plan.catalog();
    let name = catalog.header.name.as_deref().unwrap_or("Unnamed DAT");
    let sets = plan.sets();
    writeln!(output, "Catalog {name:?}")?;
    if let Some(version) = &catalog.header.version {
        writeln!(output, "Version {version:?}")?;
    }
    writeln!(output, "DAT SHA-256 {}", catalog.sha256)?;
    let rom_count: usize = sets.iter().map(|set| set.roms.len()).sum();
    writeln!(
        output,
        "Plan version {PLAN_VERSION}, {} sets, {rom_count} ROMs",
        sets.len()
    )?;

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
            write!(output, "  ROM {:?}", rom.name)?;
            if let Some(size) = rom.size {
                write!(output, ", {size} bytes")?;
            }
            for (label, value, _) in rom.hashes.digests() {
                write!(output, ", {label} {value}")?;
            }
            writeln!(output)?;
            if let Some(merge) = &rom.merge {
                writeln!(output, "    Merges from {merge:?}")?;
            }
            if let Some(source) = &rom.source {
                let ProviderLocator::InternetArchive {
                    item_id, file_path, ..
                } = source;
                writeln!(
                    output,
                    "    Internet Archive item {item_id:?}, file {file_path:?}"
                )?;
            } else {
                writeln!(output, "    Source unresolved")?;
            }
            if let Some(reason) = rom.review_reason() {
                writeln!(output, "    Needs review — {reason}")?;
            } else if rom.source.is_some() {
                writeln!(
                    output,
                    "    Source selected — file contents await verification"
                )?;
            }
        }
    }
    Ok(())
}

fn path_error(action: &str, path: &Path, error: io::Error) -> io::Error {
    io::Error::new(
        error.kind(),
        format!("Could not {action} at {path:?}. {error}"),
    )
}

fn safe_diagnostic(message: &str) -> String {
    let mut safe = String::new();
    for character in message.chars() {
        if character.is_control() {
            safe.extend(character.escape_default());
        } else {
            safe.push(character);
        }
    }
    safe
}

#[cfg(test)]
mod tests {
    use super::safe_diagnostic;

    #[test]
    fn diagnostic_text_cannot_send_terminal_controls() {
        assert_eq!(safe_diagnostic("a\n\u{1b}[2J"), r"a\n\u{1b}[2J");
    }
}
