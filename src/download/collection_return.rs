//! Publish metadata for one original request in an approved, freshly checked run.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use serde::Serialize;

use super::{handoff, require_approved_batch};
use crate::collection_request::read_bundle;
use crate::directory::DirectoryAnchor;
use crate::run_plan::RunView;
use crate::verification::check_stopped;

/// The metadata is relocatable. Copy the verified folder separately when needed.
#[derive(Debug)]
pub struct CollectionReturnOutput {
    pub manifest: PathBuf,
    pub qualification: handoff::BatchVerifiedHandoff,
    pub components: usize,
}

#[derive(Serialize)]
struct Reference {
    path: String,
    size: u64,
    sha256: String,
}

#[derive(Serialize)]
struct Component<'a> {
    set: &'a str,
    member: &'a str,
    file: Reference,
}

#[derive(Serialize)]
struct Return<'a> {
    schema_version: u32,
    kind: &'static str,
    request_id: &'a str,
    request: Reference,
    run_sha256: &'a str,
    components: Vec<Component<'a>>,
}

pub(crate) fn save(
    run: &RunView<'_>,
    fingerprint: &str,
    workspace: &Path,
    original_request: &Path,
    output_parent: &Path,
    stopped: &AtomicBool,
    progress: impl FnMut(&handoff::HandoffProgress) -> io::Result<()>,
) -> io::Result<CollectionReturnOutput> {
    check_stopped(stopped)?;
    require_approved_batch(run, fingerprint, workspace)?;
    let original = read_bundle(original_request)?;
    let catalog = run
        .catalogs()
        .iter()
        .find(|entry| entry.plan.catalog().collection_origin.as_deref() == Some(&original.origin))
        .ok_or_else(|| {
            io::Error::other(
                "Choose the exact original request for one catalog in this approved run.",
            )
        })?;

    let filename = portable_path(Path::new(&original.filename))?;
    portable_path(&original.fixdat_path)?;
    let output_parent = DirectoryAnchor::open(&std::path::absolute(output_parent)?)?;
    let (qualified, evidence) = handoff::inspect_current(
        run,
        fingerprint,
        workspace,
        stopped,
        progress,
        Some(catalog.id),
    )?;
    if evidence.is_empty() {
        return Err(io::Error::other(
            "This request has no currently verified files to return.",
        ));
    }
    if evidence.len() > 500_000 {
        return Err(io::Error::other(
            "Review a smaller subset before saving this collection return.",
        ));
    }
    if output_parent
        .path()
        .canonicalize()?
        .starts_with(qualified.folder.canonicalize()?)
    {
        return Err(io::Error::other(
            "Choose a folder outside the verified folder for the return metadata.",
        ));
    }
    let components = evidence
        .into_iter()
        .map(|file| {
            check_stopped(stopped)?;
            Ok(Component {
                set: file.set,
                member: file.member,
                file: Reference {
                    path: portable_path(&file.path)?,
                    size: file.size,
                    sha256: file.sha256,
                },
            })
        })
        .collect::<io::Result<Vec<_>>>()?;
    let count = components.len();
    let body = Return {
        schema_version: 1,
        kind: "retro-distro.collection-return",
        request_id: original.origin.request_id(),
        request: Reference {
            path: format!("request/{filename}"),
            size: original.request_bytes().len() as u64,
            sha256: original.origin.request_sha256(),
        },
        run_sha256: fingerprint,
        components,
    };
    check_stopped(stopped)?;
    output_parent.verify_current()?;
    let output = tempfile::Builder::new()
        .prefix("collection-return-")
        .tempdir_in(output_parent.path())?;
    let request_dir = output.path().join("request");
    let companion = request_dir.join(&original.fixdat_path);
    fs::create_dir_all(companion.parent().expect("relative FixDAT has a parent"))?;
    write_new(
        &request_dir.join(&original.filename),
        original.request_bytes(),
        stopped,
    )?;
    write_new(&companion, &original.fixdat, stopped)?;

    require_approved_batch(run, fingerprint, workspace)?;
    output_parent.verify_current()?;
    // Publish the manifest last. No completed return is exposed on Stop/failure.
    let mut manifest = tempfile::NamedTempFile::new_in(output.path())?;
    let mut output_stream = BoundedManifest {
        writer: io::BufWriter::new(manifest.as_file_mut()),
        remaining: 64 * 1024 * 1024,
        stopped,
    };
    let encoded = serde_json::to_writer_pretty(&mut output_stream, &body);
    check_stopped(stopped)?;
    encoded?;
    output_stream.write_all(b"\n")?;
    output_stream.flush()?;
    drop(output_stream);
    manifest.as_file().sync_all()?;
    check_stopped(stopped)?;
    let target = output.path().join("collection-return.json");
    drop(
        manifest
            .persist_noclobber(&target)
            .map_err(|error| error.error)?,
    );
    let _ = output.keep();
    Ok(CollectionReturnOutput {
        manifest: target,
        qualification: qualified,
        components: count,
    })
}

struct BoundedManifest<'a> {
    writer: io::BufWriter<&'a mut fs::File>,
    remaining: usize,
    stopped: &'a AtomicBool,
}

impl Write for BoundedManifest<'_> {
    fn write(&mut self, chunk: &[u8]) -> io::Result<usize> {
        // Write::write_all retries Interrupted. Stop must end serialization.
        check_stopped(self.stopped).map_err(io::Error::other)?;
        if chunk.len() > self.remaining {
            return Err(io::Error::other(
                "Review a smaller subset before saving this collection return.",
            ));
        }
        let written = self.writer.write(chunk)?;
        self.remaining -= written;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

fn portable_path(path: &Path) -> io::Result<String> {
    let mut names = Vec::new();
    for component in path.components() {
        match component {
            std::path::Component::Normal(name)
                if name
                    .to_str()
                    .is_some_and(|name| super::portable_component(name, 255)) =>
            {
                names.push(name.to_str().expect("validated portable component"));
            }
            _ => {
                return Err(io::Error::other(format!(
                    "Nonportable collection return path {path:?}"
                )));
            }
        }
    }
    let names = names.join("/");
    if names.is_empty() || names.len() > 4096 {
        return Err(io::Error::other(format!(
            "Nonportable collection return path {path:?}"
        )));
    }
    Ok(names)
}

fn write_new(path: &Path, bytes: &[u8], stopped: &AtomicBool) -> io::Result<()> {
    let mut output = fs::File::create_new(path)?;
    write_bytes(&mut output, bytes, stopped)
}

fn write_bytes(output: &mut fs::File, bytes: &[u8], stopped: &AtomicBool) -> io::Result<()> {
    for chunk in bytes.chunks(64 * 1024) {
        check_stopped(stopped)?;
        output.write_all(chunk)?;
    }
    output.sync_all()
}
