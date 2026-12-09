//! Admission of Retro Distro's versioned request and its companion FixDAT.

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use same_file::Handle;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};

use crate::directory::DirectoryAnchor;
use crate::plan::{MAX_METADATA_BYTES, Plan};
use crate::run_plan::CatalogId;

const MAX_REQUEST_BYTES: usize = 64 * 1024;
const KIND: &str = "retro-distro.collection-request";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CollectionOrigin {
    bytes: String,
    request: Request,
    catalog_id: CatalogId,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    schema_version: u32,
    kind: String,
    request_id: String,
    archive_id: String,
    catalog: CatalogIdentity,
    scope: Scope,
    fixdat: FileReference,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct CatalogIdentity {
    dataset_id: String,
    provider: String,
    system: String,
    version: String,
    sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Scope {
    region: Region,
    // A required nullable field. Omitting it is a malformed request.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    variant: Option<Variant>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(
    tag = "mode",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
enum Region {
    All,
    Unknown,
    Named(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Variant {
    Official,
    Translation,
    Hack,
    Prototype,
    Beta,
    Demo,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileReference {
    path: String,
    size: u64,
    sha256: String,
}

impl CollectionOrigin {
    fn parse(bytes: String) -> io::Result<Self> {
        if bytes.len() > MAX_REQUEST_BYTES {
            return Err(invalid("Collection requests may be at most 64 KiB"));
        }
        let request: Request = serde_json::from_str(&bytes)
            .map_err(|error| invalid(format!("Invalid collection request. {error}")))?;
        if request.schema_version != 1 || request.kind != KIND {
            return Err(invalid(format!(
                "Unsupported collection request {:?} version {}. Open it with a compatible app.",
                request.kind, request.schema_version
            )));
        }
        let id = request.request_id.as_bytes();
        let canonical_v4 = id.len() == 36
            && id[14] == b'4'
            && matches!(id[19], b'8' | b'9' | b'a' | b'b')
            && id.iter().copied().enumerate().all(|(index, byte)| {
                if matches!(index, 8 | 13 | 18 | 23) {
                    byte == b'-'
                } else {
                    lower_hex(byte)
                }
            });
        if !canonical_v4 {
            return Err(invalid(
                "The collection request ID must be a canonical version 4 UUID",
            ));
        }
        let region = match &request.scope.region {
            Region::Named(name) => Some(name.as_str()),
            Region::All | Region::Unknown => None,
        };
        if [
            request.archive_id.as_str(),
            request.catalog.dataset_id.as_str(),
            request.catalog.provider.as_str(),
            request.catalog.system.as_str(),
            request.catalog.version.as_str(),
        ]
        .into_iter()
        .chain(region)
        .any(|value| {
            value.trim().is_empty() || value.len() > 512 || value.chars().any(char::is_control)
        }) {
            return Err(invalid(
                "The collection request has an invalid catalog or scope identity",
            ));
        }
        for digest in [&request.catalog.sha256, &request.fixdat.sha256] {
            if digest.len() != 64 || !digest.bytes().all(lower_hex) {
                return Err(invalid(
                    "Collection request digests must be lowercase SHA-256",
                ));
            }
        }
        if request.fixdat.size > MAX_METADATA_BYTES as u64 {
            return Err(invalid(
                "The referenced FixDAT exceeds the 64 MiB collection request limit",
            ));
        }
        portable_path(&request.fixdat.path)?;
        let mut catalog_id = Sha256::new();
        catalog_id.update(b"retro-fetcher.collection-request.v1\0");
        catalog_id.update(bytes.as_bytes());
        Ok(Self {
            bytes,
            request,
            catalog_id: CatalogId::from_digest(catalog_id.finalize().into()),
        })
    }

    pub(crate) fn request_id(&self) -> &str {
        &self.request.request_id
    }

    pub(crate) fn request_sha256(&self) -> String {
        hex::encode(Sha256::digest(self.bytes.as_bytes()))
    }

    pub(crate) fn catalog_id(&self) -> CatalogId {
        self.catalog_id
    }

    pub(crate) fn fixdat_sha256(&self) -> &str {
        &self.request.fixdat.sha256
    }
}

impl Serialize for CollectionOrigin {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.bytes)
    }
}

impl<'de> Deserialize<'de> for CollectionOrigin {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::parse(String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

pub(crate) struct RequestBundle {
    pub(crate) origin: CollectionOrigin,
    pub(crate) filename: std::ffi::OsString,
    pub(crate) fixdat_path: PathBuf,
    pub(crate) fixdat: Vec<u8>,
}

impl RequestBundle {
    pub(crate) fn request_bytes(&self) -> &[u8] {
        self.origin.bytes.as_bytes()
    }
}

pub(crate) fn read_bundle(path: &Path) -> io::Result<RequestBundle> {
    let absolute = std::path::absolute(path)?;
    let directory = absolute
        .parent()
        .ok_or_else(|| invalid("Choose a collection request file"))?;
    let root = DirectoryAnchor::open(directory)?;
    let manifest = absolute
        .file_name()
        .ok_or_else(|| invalid("Choose a collection request file"))?;
    let bytes = read(&root, manifest, MAX_REQUEST_BYTES, None)?;
    let text = String::from_utf8(bytes)
        .map_err(|_| invalid("The collection request must be valid UTF-8"))?;
    let origin = CollectionOrigin::parse(text)?;
    let reference = &origin.request.fixdat;
    let relative = portable_path(&reference.path)?;
    let bytes = read_companion(&root, &relative, reference.size).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!(
                "The companion FixDAT {:?} could not be read. Use the original saved file. {error}",
                reference.path
            ),
        )
    })?;
    if hex::encode(Sha256::digest(&bytes)) != reference.sha256 {
        return Err(invalid(format!(
            "The companion FixDAT {:?} has changed. Use the original saved file.",
            reference.path
        )));
    }
    Ok(RequestBundle {
        origin,
        filename: manifest.to_owned(),
        fixdat_path: relative,
        fixdat: bytes,
    })
}

pub(crate) fn open(path: &Path) -> io::Result<Plan> {
    let bundle = read_bundle(path)?;
    let mut plan = Plan::from_dat(&bundle.fixdat)?;
    let mut components = HashSet::new();
    for set in plan.sets() {
        for rom in &set.roms {
            if set.name.len() > 4096 || rom.name.len() > 4096 {
                return Err(invalid(
                    "The FixDAT contains a set or member name longer than 4,096 bytes",
                ));
            }
            if !components.insert((set.name.as_str(), rom.name.as_str())) {
                return Err(invalid(format!(
                    "Ambiguous FixDAT component {:?} / {:?}. Review and save a new request.",
                    set.name, rom.name
                )));
            }
        }
    }
    plan.set_collection_origin(bundle.origin);
    Ok(plan)
}

fn read_companion(root: &DirectoryAnchor, path: &Path, size: u64) -> io::Result<Vec<u8>> {
    let name = path
        .file_name()
        .ok_or_else(|| invalid("Missing FixDAT file name"))?;
    let mut ancestors = Vec::new();
    let mut current = root.path().to_owned();
    for segment in path.parent().into_iter().flat_map(Path::components) {
        current.push(segment.as_os_str());
        ancestors.push(DirectoryAnchor::open(&current)?);
    }
    root.verify_current()?;
    for ancestor in &ancestors {
        ancestor.verify_current()?;
    }
    let bytes = read(
        ancestors.last().unwrap_or(root),
        name,
        MAX_METADATA_BYTES,
        Some(size),
    )?;
    for ancestor in ancestors.iter().rev() {
        ancestor.verify_current()?;
    }
    root.verify_current()?;
    Ok(bytes)
}

fn read(
    root: &DirectoryAnchor,
    name: &std::ffi::OsStr,
    maximum: usize,
    expected: Option<u64>,
) -> io::Result<Vec<u8>> {
    let file: File = root.open_child_file(name)?;
    let before = file.metadata()?;
    let length = before.len();
    if length > maximum as u64 || expected.is_some_and(|size| size != length) {
        return Err(invalid(
            "File length does not match the collection request allowance",
        ));
    }
    let identity = Handle::from_file(file.try_clone()?)?;
    let mut bytes = Vec::new();
    (&file).take(length + 1).read_to_end(&mut bytes)?;
    let after = file.metadata()?;
    if bytes.len() as u64 != length
        || after.len() != length
        || after.modified()? != before.modified()?
        || Handle::from_file(root.open_child_file(name)?)? != identity
    {
        return Err(invalid(
            "The collection request file changed while it was read",
        ));
    }
    Ok(bytes)
}

fn portable_path(value: &str) -> io::Result<PathBuf> {
    if value.len() > 4096
        || !value.split('/').all(|part| {
            part.len() <= 255
                && part != "."
                && part != ".."
                && crate::download::portable_component(part, 255)
        })
    {
        return Err(invalid(format!(
            "Use a portable relative FixDAT path instead of {value:?}"
        )));
    }
    Ok(value.split('/').collect())
}

fn lower_hex(byte: u8) -> bool {
    byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::application::{BatchRun, BatchSession, Session};
    use serde_json::json;

    const FIRST: &str = "6ca0272e-6160-4d35-8fd2-b30945d08549";
    const SECOND: &str = "b21877cb-46d0-4bbf-ae30-c525737912ee";
    const DAT: &[u8] = br#"<datafile><game name="Owned"><rom name="owned.bin" size="3" md5="900150983cd24fb0d6963f7d28e17f72"/></game></datafile>"#;

    fn request(id: &str) -> serde_json::Value {
        json!({
            "schema_version": 1,
            "kind": KIND,
            "request_id": id,
            "archive_id": "owned-archive",
            "catalog": {
                "dataset_id": "owned-catalog",
                "provider": "owned",
                "system": "owned.system",
                "version": "one",
                "sha256": "2".repeat(64)
            },
            "scope": {"region": {"mode": "named", "value": "USA"}, "variant": null},
            "fixdat": {"path": "missing.dat", "size": DAT.len(), "sha256": hex::encode(Sha256::digest(DAT))}
        })
    }

    #[test]
    fn request_mixed_batch_preserves_distinct_origins_for_identical_fixdats() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let first = folder.path().join("first.json");
        let second = folder.path().join("second.json");
        let dat = folder.path().join("missing.dat");
        fs::write(&dat, DAT)?;
        let first_text = request(FIRST).to_string();
        fs::write(&first, &first_text)?;
        fs::write(&second, request(SECOND).to_string())?;

        let mut batch = BatchSession::new();
        let first_id = batch.add_dat(&first)?;
        let plain_id = batch.add_dat(&dat)?;
        let second_id = batch.add_dat(&second)?;
        assert_ne!(first_id, plain_id);
        assert_ne!(first_id, second_id);
        let saved = folder.path().join("batch.json");
        batch.export_plan(&saved)?;
        let reopened = BatchSession::open_plan(&saved)?;
        assert_eq!(
            reopened
                .catalogs()
                .iter()
                .map(|entry| entry.id())
                .collect::<Vec<_>>(),
            [first_id, plain_id, second_id]
        );
        let reopened_json: serde_json::Value = serde_json::from_slice(&fs::read(&saved)?)?;
        assert_eq!(
            reopened_json["catalogs"][0]["plan"]["catalog"]["collection_origin"],
            first_text
        );
        assert!(
            reopened_json["catalogs"][1]["plan"]["catalog"]
                .get("collection_origin")
                .is_none()
        );
        let successor = BatchRun::open_plan(&saved)?.remaining_sources_draft()?;
        let successor_path = folder.path().join("successor.json");
        successor.export_plan(&successor_path)?;
        let successor_json: serde_json::Value = serde_json::from_slice(&fs::read(successor_path)?)?;
        assert_eq!(successor_json, reopened_json);

        fs::write(&second, request(FIRST).to_string() + "\n")?;
        let conflict = Session::open_dat(&second)?;
        let error = batch.add_session(conflict).unwrap_err();
        assert!(error.to_string().contains("conflicting saved contents"));
        assert_eq!(batch.catalogs().len(), 3);
        Ok(())
    }

    #[test]
    fn request_requires_exact_companion_and_strict_scope() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let manifest = folder.path().join("request.json");
        let dat = folder.path().join("missing.dat");
        let mut document = request(FIRST);
        fs::write(&manifest, document.to_string())?;
        assert!(
            open(&manifest)
                .unwrap_err()
                .to_string()
                .contains("original saved file")
        );
        fs::write(&dat, vec![b'x'; DAT.len()])?;
        assert!(
            open(&manifest)
                .unwrap_err()
                .to_string()
                .contains("has changed")
        );
        fs::write(&dat, DAT)?;
        assert!(open(&manifest).is_ok());

        document["scope"].as_object_mut().unwrap().remove("variant");
        fs::write(&manifest, document.to_string())?;
        assert!(open(&manifest).unwrap_err().to_string().contains("variant"));
        let mut document = request(FIRST);
        document["fixdat"]["path"] = json!("../missing.dat");
        fs::write(&manifest, document.to_string())?;
        assert!(
            open(&manifest)
                .unwrap_err()
                .to_string()
                .contains("portable relative FixDAT path")
        );

        #[cfg(unix)]
        {
            let alias = folder.path().join("alias.dat");
            std::os::unix::fs::symlink(&dat, &alias)?;
            document["fixdat"]["path"] = json!("alias.dat");
            fs::write(&manifest, document.to_string())?;
            assert!(
                open(&manifest)
                    .unwrap_err()
                    .to_string()
                    .contains("ordinary file")
            );
        }
        Ok(())
    }
}
