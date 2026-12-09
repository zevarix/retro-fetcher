pub mod application;
mod archive_url;
mod batch;
pub mod catalog_feed;
mod cli;
mod collection_request;
mod dat;
mod directory;
mod discover_command;
mod discovery;
mod discovery_diagnostics;
mod download;
mod edgeemu;
mod github_releases;
mod https_manifest;
mod internet_archive;
mod minerva;
mod package;
mod plan;
mod run_plan;
mod source_suggestions;
pub mod sources;
#[cfg(test)]
mod test_work;
mod torrent;
mod transfer;
mod verification;

use std::io;
use std::path::Path;

#[cfg(test)]
pub(crate) use cli::preview;
pub use cli::run_cli;

pub(crate) fn path_error(action: &str, path: &Path, error: io::Error) -> io::Error {
    io::Error::new(
        error.kind(),
        format!("Could not {action} at {path:?}. {error}"),
    )
}

pub(crate) fn safe_diagnostic(message: &str) -> String {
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
