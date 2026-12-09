use std::io;
use std::path::{Path, PathBuf};

use gpui_kit::*;

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub(crate) use macos::run_helper;

#[derive(Clone, Copy)]
pub(crate) enum OpenKind {
    Document,
    Workspace,
}

impl OpenKind {
    fn prompt(self) -> &'static str {
        match self {
            Self::Document => "Open a catalog, collection request, or plan",
            Self::Workspace => "Choose a workspace folder",
        }
    }
}

pub(crate) fn open(
    cx: &App,
    kind: OpenKind,
    directory: Option<&Path>,
) -> Task<io::Result<Option<PathBuf>>> {
    #[cfg(target_os = "macos")]
    {
        macos::pick(
            cx,
            macos::Request::Open(kind, directory.map(Path::to_owned)),
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = directory;
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: matches!(kind, OpenKind::Document),
            directories: matches!(kind, OpenKind::Workspace),
            multiple: false,
            prompt: Some(kind.prompt().into()),
        });
        cx.background_executor().spawn(async move {
            let paths = receiver
                .await
                .map_err(io::Error::other)?
                .map_err(|error| io::Error::other(error.to_string()))?;
            Ok(paths.and_then(|paths| paths.into_iter().next()))
        })
    }
}

pub(crate) fn save(
    cx: &App,
    directory: &Path,
    filename: &'static str,
) -> Task<io::Result<Option<PathBuf>>> {
    #[cfg(target_os = "macos")]
    {
        macos::pick(
            cx,
            macos::Request::Save {
                directory: directory.to_owned(),
                filename: filename.into(),
            },
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        let receiver = cx.prompt_for_new_path(directory, Some(filename));
        cx.background_executor().spawn(async move {
            receiver
                .await
                .map_err(io::Error::other)?
                .map_err(|error| io::Error::other(error.to_string()))
        })
    }
}
