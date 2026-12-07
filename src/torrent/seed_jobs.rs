//! Private restart records for desktop torrent sharing.

use std::ffi::OsString;
use std::fs::{self, File, Metadata};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

#[cfg(windows)]
use crate::directory::DirectoryAnchor;
use crate::directory::is_link;
use crate::plan::MAX_PLAN_RECORDS;

use super::{MAX_METADATA_BYTES, MAX_SEED_MEMBERS, invalid};

const JOB_SUFFIX: &str = ".seed-job";
const STOP_SUFFIX: &str = ".seed-stop";
const STOP_MAGIC: [u8; 8] = *b"RFSTOP01";
const READY_SUFFIX: &str = ".seed-ready";
const READY_MAGIC: [u8; 8] = *b"RFREADY1";
const MANAGER_LOCK: &str = "sharing.lock";
const ADDITION_SUFFIX: &str = ".seed-addition";
const ADDITIONS_LOCK: &str = "sharing-additions.lock";
const HASH_BYTES: usize = 40;
const FINGERPRINT_BYTES: usize = 64;
const MAX_PATH_BYTES: usize = 64 * 1024;
const ADDITION_HEADER_BYTES: usize = 8 + HASH_BYTES + FINGERPRINT_BYTES + 3 * 4;
const MAX_ADDITION_FILE_BYTES: usize =
    ADDITION_HEADER_BYTES + 2 * MAX_PATH_BYTES + 4 * MAX_PLAN_RECORDS;
// The member limit bounds the fragment count. Also bound the bytes restored for a job.
const MAX_SEED_ADDITION_BYTES: u64 = 16 * 1024 * 1024;

// Each platform encodes its native path representation. Reject files copied
// from another platform instead of decoding their paths with the wrong encoding.
#[cfg(unix)]
const JOB_MAGIC: [u8; 8] = *b"RFJOB01U";
#[cfg(windows)]
const JOB_MAGIC: [u8; 8] = *b"RFJOB01W";

#[cfg(unix)]
const ADDITION_MAGIC: [u8; 8] = *b"RFADD01U";
#[cfg(windows)]
const ADDITION_MAGIC: [u8; 8] = *b"RFADD01W";

#[derive(Clone)]
pub(crate) struct SavedSeedApproval {
    pub(crate) info_hash: String,
    pub(crate) plan_path: PathBuf,
    pub(crate) plan_fingerprint: String,
    pub(crate) workspace: PathBuf,
    pub(crate) rows: Vec<usize>,
}

pub(crate) struct SavedSeedJob {
    pub(crate) info_hash: String,
    pub(crate) plan_path: PathBuf,
    pub(crate) plan_fingerprint: String,
    pub(crate) workspace: PathBuf,
    pub(crate) rows: Vec<usize>,
    pub(crate) metainfo: Vec<u8>,
}

/// Registrations are immutable. Authorization and accounting remain with the
/// reviewed plan, verified workspace and existing seed ledger.
pub(crate) struct SeedJobStore {
    cache_readers: Option<super::TorrentCacheLease>,
    #[cfg(windows)]
    root: DirectoryAnchor,
    #[cfg(unix)]
    root: PathBuf,
    #[cfg(unix)]
    directory: File,
}

/// Inspect existing registrations, including paused and cross-workspace additions.
/// No directory, registration, ledger or lock file is created by inspection.
pub(crate) fn cache_references(root: &Path) -> anyhow::Result<std::collections::BTreeSet<String>> {
    let store = match SeedJobStore::open_existing(root) {
        Ok(store) => store,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(error) => return Err(error.into()),
    };
    let mut protected = std::collections::BTreeSet::new();
    for hash in store.list_hashes()? {
        let job = store.load(&hash)?;
        protected.insert(job.info_hash);
        for addition in store.load_additions(&hash)? {
            protected.insert(addition.info_hash);
        }
    }
    store.verify_root()?;
    Ok(protected)
}

impl SeedJobStore {
    pub(crate) fn open_existing(root: &Path) -> io::Result<Self> {
        let root = std::path::absolute(root)?;
        let metadata = fs::symlink_metadata(&root)?;
        if !metadata.is_dir() || is_link(&metadata) {
            return Err(invalid("Sharing state must be a real directory"));
        }
        #[cfg(windows)]
        let root = DirectoryAnchor::open(&root)?;
        #[cfg(unix)]
        let directory = {
            use rustix::fs::{Mode, OFlags, open};
            File::from(open(
                &root,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )?)
        };
        let store = Self {
            root,
            #[cfg(unix)]
            directory,
            cache_readers: None,
        };
        store.verify_root()?;
        Ok(store)
    }

    pub(crate) fn claim_existing_manager(&self) -> io::Result<Option<File>> {
        let (file, length) = match self.open_private(MANAGER_LOCK) {
            Ok(value) => value,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if length != 0 {
            return Err(invalid("Invalid torrent sharing manager lock"));
        }
        file.try_lock().map_err(|error| io::Error::new(io::ErrorKind::WouldBlock, format!("Another Retro Fetcher window owns sharing; its cache reader version is unknown. Cache retained. {error}")))?;
        self.verify_root()?;
        Ok(Some(file))
    }

    /// The parent is existing private app state. Windows inherits its ACL.
    pub(crate) fn open(root: &Path) -> anyhow::Result<Self> {
        let root = std::path::absolute(root)?;
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        let created = match builder.create(&root) {
            Ok(()) => true,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => false,
            Err(error) => return Err(error.into()),
        };

        #[cfg(windows)]
        let root = DirectoryAnchor::open(&root)?;
        #[cfg(unix)]
        let directory = {
            use rustix::fs::{Mode, OFlags, open};
            File::from(open(
                &root,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )?)
        };
        let store = Self {
            root,
            cache_readers: None,
            #[cfg(unix)]
            directory,
        };
        store.verify_root()?;
        #[cfg(unix)]
        if created {
            let parent = store
                .root()
                .parent()
                .ok_or_else(|| invalid("Missing seed job directory parent"))?;
            File::open(parent)?.sync_all()?;
        }
        #[cfg(windows)]
        let _ = created;
        Ok(store)
    }

    pub(crate) fn root(&self) -> &Path {
        #[cfg(windows)]
        return self.root.path();
        #[cfg(unix)]
        &self.root
    }

    pub(crate) fn set_cache_readers(&mut self, readers: super::TorrentCacheLease) {
        self.cache_readers = Some(readers);
    }

    pub(crate) fn cache_readers(&self) -> Option<&super::TorrentCacheLease> {
        self.cache_readers.as_ref()
    }

    /// One desktop manager owns live sharing and controls for this state root.
    pub(crate) fn claim_manager(&self) -> io::Result<File> {
        match self.write_private(MANAGER_LOCK, |_| Ok(())) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        let (file, length) = self.open_private(MANAGER_LOCK)?;
        if length != 0 {
            return Err(invalid("Invalid torrent sharing manager lock"));
        }
        file.try_lock().map_err(|error| {
            io::Error::other(format!(
                "Another Retro Fetcher window owns torrent sharing. {error}"
            ))
        })?;
        self.verify_root()?;
        Ok(file)
    }

    pub(crate) fn register(&self, job: &SavedSeedJob) -> anyhow::Result<()> {
        let name = job_name(&job.info_hash)?;
        validate_hex(&job.plan_fingerprint, FINGERPRINT_BYTES)?;
        let plan_path = encode_path(&job.plan_path)?;
        let workspace = encode_path(&job.workspace)?;
        validate_lengths(job.rows.len(), job.metainfo.len())?;
        if job
            .rows
            .iter()
            .any(|row| !(1..=MAX_PLAN_RECORDS).contains(row))
        {
            return Err(invalid("Invalid seed job row index").into());
        }

        self.write_private(&name, |output| {
            output.write_all(&JOB_MAGIC)?;
            output.write_all(job.info_hash.as_bytes())?;
            output.write_all(job.plan_fingerprint.as_bytes())?;
            for len in [
                plan_path.len(),
                workspace.len(),
                job.rows.len(),
                job.metainfo.len(),
            ] {
                write_number(output, len)?;
            }
            output.write_all(&plan_path)?;
            output.write_all(&workspace)?;
            for &row in &job.rows {
                write_number(output, row)?;
            }
            output.write_all(&job.metainfo)
        })?;
        Ok(())
    }

    /// Enumerate candidates without opening any saved metainfo. The caller can
    /// report an invalid record for its own hash and continue with other jobs.
    pub(crate) fn list_hashes(&self) -> anyhow::Result<Vec<String>> {
        self.verify_root()?;
        let mut hashes = Vec::new();
        for entry in fs::read_dir(self.root())? {
            let filename = entry?.file_name();
            if let Some(hash) = filename
                .to_str()
                .and_then(|name| name.strip_suffix(JOB_SUFFIX))
                && validate_hex(hash, HASH_BYTES).is_ok()
            {
                hashes.push(hash.to_owned());
            }
        }
        self.verify_root()?;
        hashes.sort_unstable();
        Ok(hashes)
    }

    pub(crate) fn load(&self, info_hash: &str) -> anyhow::Result<SavedSeedJob> {
        let (file, len) = self.open_private(&job_name(info_hash)?)?;
        let mut input = BufReader::new(file);
        if read_array::<8>(&mut input)? != JOB_MAGIC
            || read_array::<HASH_BYTES>(&mut input)? != info_hash.as_bytes()
        {
            return Err(invalid("Seed job version or identity does not match").into());
        }
        let fingerprint = read_array::<FINGERPRINT_BYTES>(&mut input)?;
        let fingerprint = String::from_utf8(fingerprint.to_vec())?;
        validate_hex(&fingerprint, FINGERPRINT_BYTES)?;
        let plan_len = read_number(&mut input)?;
        let workspace_len = read_number(&mut input)?;
        let row_count = read_number(&mut input)?;
        let metainfo_len = read_number(&mut input)?;
        validate_path_length(plan_len)?;
        validate_path_length(workspace_len)?;
        validate_lengths(row_count, metainfo_len)?;

        // Each addition has a validated input bound. Check the actual length
        // before allocating for any declared field.
        let expected = JOB_MAGIC.len()
            + HASH_BYTES
            + FINGERPRINT_BYTES
            + 16
            + plan_len
            + workspace_len
            + row_count * 4
            + metainfo_len;
        if u64::try_from(expected)? != len {
            return Err(invalid("Seed job length does not match its header").into());
        }
        let plan_path = read_path(&mut input, plan_len)?;
        let workspace = read_path(&mut input, workspace_len)?;
        let mut rows = Vec::with_capacity(row_count);
        for _ in 0..row_count {
            let row = read_number(&mut input)?;
            if !(1..=MAX_PLAN_RECORDS).contains(&row) {
                return Err(invalid("Invalid seed job row index").into());
            }
            rows.push(row);
        }
        let mut metainfo = vec![0; metainfo_len];
        input.read_exact(&mut metainfo)?;
        require_end(&mut input)?;
        self.verify_root()?;
        Ok(SavedSeedJob {
            info_hash: info_hash.to_owned(),
            plan_path,
            plan_fingerprint: fingerprint,
            workspace,
            rows,
            metainfo,
        })
    }

    /// Add an immutable approval to an existing registration. An exact retry
    /// succeeds without consuming another slot, including when the job is full.
    pub(crate) fn register_addition(&self, approval: &SavedSeedApproval) -> anyhow::Result<bool> {
        self.register_addition_with_limit(approval, MAX_SEED_MEMBERS)
    }

    fn register_addition_with_limit(
        &self,
        approval: &SavedSeedApproval,
        fragment_limit: usize,
    ) -> anyhow::Result<bool> {
        let _job = self.open_private(&job_name(&approval.info_hash)?)?;
        let contents = encode_addition(approval)?;
        let name = addition_name(&approval.info_hash, &contents);
        // Serialize the admission check and publication across store instances.
        let _admission = self.lock_additions()?;
        match self.open_private(&name) {
            Ok((file, len)) => {
                self.confirm_addition(file, len, &contents)?;
                return Ok(false);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }

        let names = self.addition_names(&approval.info_hash, fragment_limit)?;
        if names.len() == fragment_limit {
            return Err(invalid("Too many saved approvals for this seed job").into());
        }
        let mut total = u64::try_from(contents.len())?;
        for existing in names {
            let (_, len) = self.open_private(&existing)?;
            addition_length(len)?;
            total = account_addition_bytes(total, len)?;
        }

        match self.write_private(&name, |output| output.write_all(&contents)) {
            Ok(()) => {
                self.verify_root()?;
                Ok(true)
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                let (file, len) = self.open_private(&name)?;
                self.confirm_addition(file, len, &contents)?;
                Ok(false)
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Return approvals in content-key order, independent of filesystem times.
    pub(crate) fn load_additions(&self, info_hash: &str) -> anyhow::Result<Vec<SavedSeedApproval>> {
        let _job = self.open_private(&job_name(info_hash)?)?;
        let names = self.addition_names(info_hash, MAX_SEED_MEMBERS)?;
        let mut approvals = Vec::with_capacity(names.len());
        let mut total = 0;
        for name in names {
            let (file, len) = self.open_private(&name)?;
            total = account_addition_bytes(total, len)?;
            let contents = read_addition_bytes(file, len)?;
            if addition_name(info_hash, &contents) != name {
                return Err(invalid("Saved seed approval does not match its filename").into());
            }
            approvals.push(decode_addition(info_hash, &contents)?);
        }
        self.verify_root()?;
        Ok(approvals)
    }

    fn addition_names(&self, info_hash: &str, fragment_limit: usize) -> io::Result<Vec<String>> {
        self.verify_root()?;
        let prefix = format!("{info_hash}-");
        let mut names = Vec::new();
        for entry in fs::read_dir(self.root())? {
            let filename = entry?.file_name();
            if let Some((name, key)) = filename.to_str().and_then(|name| {
                let key = name.strip_prefix(&prefix)?.strip_suffix(ADDITION_SUFFIX)?;
                Some((name, key))
            }) {
                validate_hex(key, FINGERPRINT_BYTES)?;
                if names.len() == fragment_limit {
                    return Err(invalid("Too many saved approvals for this seed job"));
                }
                names.push(name.to_owned());
            }
        }
        self.verify_root()?;
        names.sort_unstable();
        Ok(names)
    }

    fn confirm_addition(&self, file: File, len: u64, contents: &[u8]) -> io::Result<()> {
        if u64::try_from(contents.len()).map_err(io::Error::other)? != len
            || read_addition_bytes(file, len)? != contents
        {
            return Err(invalid(
                "Existing seed approval differs from the requested approval",
            ));
        }
        self.verify_root()?;
        #[cfg(unix)]
        self.directory.sync_all()?;
        Ok(())
    }

    fn lock_additions(&self) -> io::Result<File> {
        let (file, len) = match self.open_private(ADDITIONS_LOCK) {
            Ok(opened) => opened,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                match self.write_private(ADDITIONS_LOCK, |_| Ok(())) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error),
                }
                self.open_private(ADDITIONS_LOCK)?
            }
            Err(error) => return Err(error),
        };
        if len != 0 {
            return Err(invalid("Invalid seed approval registration lock"));
        }
        file.lock()?;
        self.verify_root()?;
        Ok(file)
    }

    /// A user can stop even a registered job whose cache cannot be reopened.
    pub(crate) fn mark_stopped(&self, info_hash: &str) -> anyhow::Result<()> {
        self.write_marker(info_hash, STOP_SUFFIX, STOP_MAGIC)
    }

    pub(crate) fn is_stopped(&self, info_hash: &str) -> anyhow::Result<bool> {
        self.read_marker(info_hash, STOP_SUFFIX, STOP_MAGIC)
    }

    /// Commit the accounting boundary before starting a transport. A pending
    /// registration can initialize its ledger after an interrupted first start.
    pub(super) fn mark_ready(&self, info_hash: &str) -> anyhow::Result<()> {
        self.write_marker(info_hash, READY_SUFFIX, READY_MAGIC)
    }

    pub(super) fn is_ready(&self, info_hash: &str) -> anyhow::Result<bool> {
        self.read_marker(info_hash, READY_SUFFIX, READY_MAGIC)
    }

    fn write_marker(&self, info_hash: &str, suffix: &str, magic: [u8; 8]) -> anyhow::Result<()> {
        self.open_private(&job_name(info_hash)?)?;
        let name = format!("{info_hash}{suffix}");
        match self.write_private(&name, |output| {
            output.write_all(&magic)?;
            output.write_all(info_hash.as_bytes())
        }) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                if !self.read_marker(info_hash, suffix, magic)? {
                    return Err(invalid("Seed job marker changed during publication").into());
                }
                #[cfg(unix)]
                self.directory.sync_all()?;
                Ok(())
            }
            Err(error) => Err(error.into()),
        }
    }

    fn read_marker(&self, info_hash: &str, suffix: &str, magic: [u8; 8]) -> anyhow::Result<bool> {
        validate_hex(info_hash, HASH_BYTES)?;
        let name = format!("{info_hash}{suffix}");
        let (mut file, len) = match self.open_private(&name) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.verify_root()?;
                return Ok(false);
            }
            Err(error) => return Err(error.into()),
        };
        if len != u64::try_from(magic.len() + HASH_BYTES)?
            || read_array::<8>(&mut file)? != magic
            || read_array::<HASH_BYTES>(&mut file)? != info_hash.as_bytes()
        {
            return Err(invalid("Invalid seed job marker").into());
        }
        require_end(&mut file)?;
        self.verify_root()?;
        Ok(true)
    }

    #[cfg(unix)]
    fn verify_root(&self) -> io::Result<()> {
        use std::os::unix::fs::MetadataExt;

        let current = fs::symlink_metadata(self.root())?;
        let held = self.directory.metadata()?;
        if !current.is_dir()
            || current.dev() != held.dev()
            || current.ino() != held.ino()
            || !private_mode(&held)
        {
            return Err(invalid(
                "Seed job state requires its original private directory",
            ));
        }
        Ok(())
    }

    #[cfg(windows)]
    fn verify_root(&self) -> io::Result<()> {
        self.root.verify_current()
    }

    fn open_private(&self, name: &str) -> io::Result<(File, u64)> {
        self.verify_root()?;
        let file = self.open_anchored(name)?;
        let metadata = file.metadata()?;
        if !metadata.is_file()
            || is_link(&metadata)
            || !private_mode(&metadata)
            || link_count(&file, &metadata)? != 1
        {
            return Err(invalid("Seed job state requires a private regular file"));
        }
        self.verify_root()?;
        Ok((file, metadata.len()))
    }

    #[cfg(unix)]
    fn open_anchored(&self, name: &str) -> io::Result<File> {
        use rustix::fs::{AtFlags, FileType, Mode, OFlags, fstat, openat, statat};

        let before = statat(&self.directory, name, AtFlags::SYMLINK_NOFOLLOW)?;
        if FileType::from_raw_mode(before.st_mode) != FileType::RegularFile {
            return Err(invalid("Seed job state requires a regular file"));
        }
        let file = File::from(openat(
            &self.directory,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )?);
        let current = fstat(&file)?;
        if before.st_dev != current.st_dev || before.st_ino != current.st_ino {
            return Err(invalid("Seed job state changed while opening"));
        }
        Ok(file)
    }

    #[cfg(windows)]
    fn open_anchored(&self, name: &str) -> io::Result<File> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        };

        fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(self.root().join(name))
    }

    fn write_private(
        &self,
        name: &str,
        write: impl FnOnce(&mut BufWriter<&mut File>) -> io::Result<()>,
    ) -> io::Result<()> {
        self.verify_root()?;
        let mut temporary = tempfile::NamedTempFile::new_in(self.root())?;
        self.verify_root()?;
        if !private_mode(&temporary.as_file().metadata()?) {
            return Err(invalid("Seed job state requires a private temporary file"));
        }
        {
            let mut output = BufWriter::new(temporary.as_file_mut());
            write(&mut output)?;
            output.flush()?;
        }
        self.publish(temporary, name)
    }

    #[cfg(unix)]
    fn publish(&self, temporary: tempfile::NamedTempFile, name: &str) -> io::Result<()> {
        temporary.as_file().sync_all()?;
        self.verify_root()?;
        temporary
            .persist_noclobber(self.root().join(name))
            .map_err(|error| error.error)?;
        self.directory.sync_all()
    }

    #[cfg(windows)]
    fn publish(&self, temporary: tempfile::NamedTempFile, name: &str) -> io::Result<()> {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_NORMAL, MOVEFILE_WRITE_THROUGH, MoveFileExW, SetFileAttributesW,
        };

        let root = self.root.extended_path()?;
        let temp_name = temporary
            .path()
            .file_name()
            .ok_or_else(|| invalid("Missing seed job temporary filename"))?;
        let source: Vec<u16> = root
            .join(temp_name)
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect();
        let target: Vec<u16> = root
            .join(name)
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect();
        // SAFETY: Both paths contain NUL-terminated UTF-16. Clear the tempfile
        // cache hint before flushing and publishing the durable record.
        if unsafe { SetFileAttributesW(source.as_ptr(), FILE_ATTRIBUTE_NORMAL) } == 0 {
            return Err(io::Error::last_os_error());
        }
        temporary.as_file().sync_all()?;
        self.verify_root()?;
        // SAFETY: The initialized buffers stay live for the call. Both paths
        // are in the anchored directory and neither contains an interior NUL.
        if unsafe { MoveFileExW(source.as_ptr(), target.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
            return Err(io::Error::last_os_error());
        }
        temporary.into_temp_path().disable_cleanup(true);
        Ok(())
    }
}

fn addition_name(info_hash: &str, contents: &[u8]) -> String {
    let key = hex::encode(Sha256::digest(contents));
    format!("{info_hash}-{key}{ADDITION_SUFFIX}")
}

fn account_addition_bytes(total: u64, len: u64) -> io::Result<u64> {
    total
        .checked_add(len)
        .filter(|&bytes| bytes <= MAX_SEED_ADDITION_BYTES)
        .ok_or_else(|| invalid("Saved seed approvals exceed the per-job byte limit"))
}

fn addition_length(len: u64) -> io::Result<usize> {
    let len = usize::try_from(len).map_err(io::Error::other)?;
    if !(ADDITION_HEADER_BYTES..=MAX_ADDITION_FILE_BYTES).contains(&len) {
        return Err(invalid("Invalid saved seed approval size"));
    }
    Ok(len)
}

fn read_addition_bytes(mut file: File, len: u64) -> io::Result<Vec<u8>> {
    let mut contents = vec![0; addition_length(len)?];
    file.read_exact(&mut contents)?;
    require_end(&mut file)?;
    Ok(contents)
}

fn encode_addition(approval: &SavedSeedApproval) -> io::Result<Vec<u8>> {
    validate_hex(&approval.info_hash, HASH_BYTES)?;
    validate_hex(&approval.plan_fingerprint, FINGERPRINT_BYTES)?;
    let plan = encode_path(&approval.plan_path)?;
    let workspace = encode_path(&approval.workspace)?;
    let row_count = approval.rows.len();
    if !(1..=MAX_PLAN_RECORDS).contains(&row_count)
        || approval
            .rows
            .iter()
            .any(|row| !(1..=MAX_PLAN_RECORDS).contains(row))
    {
        return Err(invalid("Invalid saved seed approval rows"));
    }

    let mut output = Vec::new();
    output.extend_from_slice(&ADDITION_MAGIC);
    output.extend_from_slice(approval.info_hash.as_bytes());
    output.extend_from_slice(approval.plan_fingerprint.as_bytes());
    for len in [plan.len(), workspace.len(), row_count] {
        write_number(&mut output, len)?;
    }
    output.extend_from_slice(&plan);
    output.extend_from_slice(&workspace);
    for &row in &approval.rows {
        write_number(&mut output, row)?;
    }
    Ok(output)
}

fn decode_addition(info_hash: &str, mut input: &[u8]) -> io::Result<SavedSeedApproval> {
    if read_array::<8>(&mut input)? != ADDITION_MAGIC
        || read_array::<HASH_BYTES>(&mut input)? != info_hash.as_bytes()
    {
        return Err(invalid(
            "Saved seed approval version or identity does not match",
        ));
    }
    let fingerprint = read_array::<FINGERPRINT_BYTES>(&mut input)?;
    let plan_fingerprint = String::from_utf8(fingerprint.to_vec()).map_err(io::Error::other)?;
    validate_hex(&plan_fingerprint, FINGERPRINT_BYTES)?;
    let plan_len = read_number(&mut input)?;
    let workspace_len = read_number(&mut input)?;
    let row_count = read_number(&mut input)?;
    validate_path_length(plan_len)?;
    validate_path_length(workspace_len)?;
    if !(1..=MAX_PLAN_RECORDS).contains(&row_count) {
        return Err(invalid("Invalid saved seed approval row count"));
    }

    let expected = row_count
        .checked_mul(4)
        .and_then(|rows| rows.checked_add(plan_len))
        .and_then(|sum| sum.checked_add(workspace_len));
    if expected != Some(input.len()) {
        return Err(invalid(
            "Saved seed approval length does not match its header",
        ));
    }
    let plan_path = read_path(&mut input, plan_len)?;
    let workspace = read_path(&mut input, workspace_len)?;
    let mut rows = Vec::with_capacity(row_count);
    for _ in 0..row_count {
        let row = read_number(&mut input)?;
        if !(1..=MAX_PLAN_RECORDS).contains(&row) {
            return Err(invalid("Invalid saved seed approval row index"));
        }
        rows.push(row);
    }
    require_end(&mut input)?;
    Ok(SavedSeedApproval {
        info_hash: info_hash.to_owned(),
        plan_path,
        plan_fingerprint,
        workspace,
        rows,
    })
}

fn job_name(info_hash: &str) -> io::Result<String> {
    validate_hex(info_hash, HASH_BYTES)?;
    Ok(format!("{info_hash}{JOB_SUFFIX}"))
}

fn validate_hex(value: &str, len: usize) -> io::Result<()> {
    if value.len() != len
        || !value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(invalid("Invalid seed job fingerprint or info hash"));
    }
    Ok(())
}

fn validate_lengths(row_count: usize, metainfo_len: usize) -> io::Result<()> {
    if !(1..=MAX_PLAN_RECORDS).contains(&row_count)
        || !(1..=MAX_METADATA_BYTES).contains(&metainfo_len)
    {
        return Err(invalid("Seed job rows or metainfo exceed supported bounds"));
    }
    Ok(())
}

fn validate_path_length(len: usize) -> io::Result<()> {
    if !(1..=MAX_PATH_BYTES).contains(&len) {
        return Err(invalid("Invalid seed job path length"));
    }
    Ok(())
}

fn read_path(input: &mut impl Read, len: usize) -> io::Result<PathBuf> {
    let mut bytes = vec![0; len];
    input.read_exact(&mut bytes)?;
    let path = PathBuf::from(native_path(bytes)?);
    if !path.is_absolute() {
        return Err(invalid("Seed job paths must be absolute"));
    }
    Ok(path)
}

fn encode_path(path: &Path) -> io::Result<Vec<u8>> {
    if !path.is_absolute() {
        return Err(invalid("Seed job paths must be absolute"));
    }
    let bytes = native_bytes(path)?;
    validate_path_length(bytes.len())?;
    Ok(bytes)
}

#[cfg(unix)]
fn native_bytes(path: &Path) -> io::Result<Vec<u8>> {
    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    if bytes.contains(&0) {
        return Err(invalid("Seed job path contains a NUL"));
    }
    validate_path_length(bytes.len())?;
    Ok(bytes.to_vec())
}

#[cfg(windows)]
fn native_bytes(path: &Path) -> io::Result<Vec<u8>> {
    use std::os::windows::ffi::OsStrExt;
    let mut bytes = Vec::new();
    for unit in path.as_os_str().encode_wide() {
        if unit == 0 {
            return Err(invalid("Seed job path contains a NUL"));
        }
        if bytes.len() >= MAX_PATH_BYTES {
            return Err(invalid("Invalid seed job path length"));
        }
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    Ok(bytes)
}

#[cfg(unix)]
fn native_path(bytes: Vec<u8>) -> io::Result<OsString> {
    use std::os::unix::ffi::OsStringExt;
    if bytes.contains(&0) {
        return Err(invalid("Seed job path contains a NUL"));
    }
    Ok(OsString::from_vec(bytes))
}

#[cfg(windows)]
fn native_path(bytes: Vec<u8>) -> io::Result<OsString> {
    use std::os::windows::ffi::OsStringExt;
    let (units, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(invalid("Invalid seed job path encoding"));
    }
    let units: Vec<u16> = units.iter().copied().map(u16::from_le_bytes).collect();
    if units.contains(&0) {
        return Err(invalid("Seed job path contains a NUL"));
    }
    Ok(OsString::from_wide(&units))
}

fn read_number(input: &mut impl Read) -> io::Result<usize> {
    usize::try_from(u32::from_le_bytes(read_array(input)?)).map_err(io::Error::other)
}

fn write_number(output: &mut impl Write, number: usize) -> io::Result<()> {
    output.write_all(
        &u32::try_from(number)
            .map_err(io::Error::other)?
            .to_le_bytes(),
    )
}

fn read_array<const N: usize>(input: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn require_end(input: &mut impl Read) -> io::Result<()> {
    if input.read(&mut [0])? != 0 {
        return Err(invalid("Unexpected data after seed job state"));
    }
    Ok(())
}

#[cfg(unix)]
fn private_mode(metadata: &Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o077 == 0
}

#[cfg(windows)]
fn private_mode(_: &Metadata) -> bool {
    // Windows inherits the caller's private app-state ACL.
    true
}

#[cfg(unix)]
fn link_count(_: &File, metadata: &Metadata) -> io::Result<u64> {
    use std::os::unix::fs::MetadataExt;
    Ok(metadata.nlink())
}

#[cfg(windows)]
fn link_count(file: &File, _: &Metadata) -> io::Result<u64> {
    use std::mem::MaybeUninit;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };

    let mut info = MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    // SAFETY: The live File owns a valid handle, and the function initializes
    // the struct on success.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: The preceding call succeeded, so the struct is initialized.
    Ok(u64::from(unsafe { info.assume_init() }.nNumberOfLinks))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(base: &Path, digit: &str) -> SavedSeedJob {
        SavedSeedJob {
            info_hash: digit.repeat(HASH_BYTES),
            plan_path: base.join("reviewed.json"),
            plan_fingerprint: "a".repeat(FINGERPRINT_BYTES),
            workspace: base.join("workspace"),
            rows: vec![10, 5],
            metainfo: vec![0, 0xff, 2],
        }
    }

    fn approval(job: &SavedSeedJob, rows: Vec<usize>) -> SavedSeedApproval {
        SavedSeedApproval {
            info_hash: job.info_hash.clone(),
            plan_path: job.plan_path.clone(),
            plan_fingerprint: job.plan_fingerprint.clone(),
            workspace: job.workspace.clone(),
            rows,
        }
    }

    #[test]
    fn later_approvals_survive_restart_in_content_order() -> anyhow::Result<()> {
        let base = tempfile::tempdir()?;
        let root = base.path().join("seeds");
        let store = SeedJobStore::open(&root)?;
        let original = job(base.path(), "1");
        let first = approval(&original, vec![2, 1]);
        let mut second = approval(&original, vec![3]);
        #[cfg(unix)]
        let native_name = {
            use std::os::unix::ffi::OsStringExt;
            OsString::from_vec(vec![b'w', 0xfe])
        };
        #[cfg(windows)]
        let native_name = {
            use std::os::windows::ffi::OsStringExt;
            OsString::from_wide(&[b'w'.into(), 0xd800])
        };
        second.workspace.set_file_name(native_name);

        assert!(store.register_addition(&first).is_err());
        store.register(&original)?;
        assert!(store.load_additions(&original.info_hash)?.is_empty());
        store.mark_ready(&original.info_hash)?;
        store.mark_stopped(&original.info_hash)?;
        let mut approvals = [
            (
                addition_name(&original.info_hash, &encode_addition(&first)?),
                &first,
            ),
            (
                addition_name(&original.info_hash, &encode_addition(&second)?),
                &second,
            ),
        ];
        approvals.sort_by(|left, right| left.0.cmp(&right.0));
        for (_, approval) in approvals.iter().rev() {
            assert!(store.register_addition(approval)?);
            assert!(!store.register_addition(approval)?);
        }
        drop(store);

        let store = SeedJobStore::open(&root)?;
        assert_eq!(
            store.list_hashes()?,
            std::slice::from_ref(&original.info_hash)
        );
        assert!(store.is_ready(&original.info_hash)?);
        assert!(store.is_stopped(&original.info_hash)?);
        let registration = store.load(&original.info_hash)?;
        assert_eq!(registration.rows, original.rows);
        assert_eq!(registration.metainfo, original.metainfo);
        let restored = store.load_additions(&original.info_hash)?;
        assert_eq!(restored.len(), approvals.len());
        for (found, (_, expected)) in restored.iter().zip(approvals) {
            assert_eq!(found.info_hash, expected.info_hash);
            assert_eq!(found.plan_fingerprint, expected.plan_fingerprint);
            assert_eq!(found.plan_path.as_os_str(), expected.plan_path.as_os_str());
            assert_eq!(found.workspace.as_os_str(), expected.workspace.as_os_str());
            assert_eq!(found.rows, expected.rows);
        }
        Ok(())
    }

    #[test]
    fn one_torrent_can_restore_more_than_128_approvals() -> anyhow::Result<()> {
        let base = tempfile::tempdir()?;
        let root = base.path().join("seeds");
        let original = job(base.path(), "1");
        let store = SeedJobStore::open(&root)?;
        store.register(&original)?;
        for row in 1..=129 {
            assert!(store.register_addition(&approval(&original, vec![row]))?);
        }
        drop(store);

        let store = SeedJobStore::open(&root)?;
        let mut rows: Vec<_> = store
            .load_additions(&original.info_hash)?
            .into_iter()
            .flat_map(|approval| approval.rows)
            .collect();
        rows.sort_unstable();
        assert!(rows.into_iter().eq(1..=129));
        Ok(())
    }

    #[test]
    fn concurrent_approvals_share_the_fragment_limit() -> anyhow::Result<()> {
        const FRAGMENT_LIMIT: usize = 4;
        let base = tempfile::tempdir()?;
        let root = base.path().join("seeds");
        let store = SeedJobStore::open(&root)?;
        let original = job(base.path(), "1");
        store.register(&original)?;
        for row in 1..FRAGMENT_LIMIT {
            assert!(
                store.register_addition_with_limit(
                    &approval(&original, vec![row]),
                    FRAGMENT_LIMIT
                )?
            );
        }

        let start = std::sync::Barrier::new(2);
        let attempts = std::thread::scope(|scope| {
            let register = |row| {
                start.wait();
                let store = SeedJobStore::open(&root)?;
                store.register_addition_with_limit(&approval(&original, vec![row]), FRAGMENT_LIMIT)
            };
            let first = scope.spawn(move || register(FRAGMENT_LIMIT));
            let second = scope.spawn(move || register(FRAGMENT_LIMIT + 1));
            [first.join().unwrap(), second.join().unwrap()]
        });
        assert_eq!(attempts.iter().filter(|r| matches!(r, Ok(true))).count(), 1);
        let error = attempts.into_iter().find_map(Result::err).unwrap();
        assert_eq!(
            error.to_string(),
            "Too many saved approvals for this seed job"
        );
        assert_eq!(
            store.load_additions(&original.info_hash)?.len(),
            FRAGMENT_LIMIT
        );
        assert!(
            !store.register_addition_with_limit(&approval(&original, vec![1]), FRAGMENT_LIMIT)?
        );
        assert!(account_addition_bytes(MAX_SEED_ADDITION_BYTES, 1).is_err());
        assert!(account_addition_bytes(u64::MAX, 1).is_err());
        Ok(())
    }

    #[test]
    fn approvals_reject_tampering_and_invalid_declared_lengths() -> anyhow::Result<()> {
        let base = tempfile::tempdir()?;
        let root = base.path().join("seeds");
        let store = SeedJobStore::open(&root)?;
        let original = job(base.path(), "1");
        let addition = approval(&original, vec![1]);
        store.register(&original)?;
        assert!(store.register_addition(&addition)?);

        let mut contents = encode_addition(&addition)?;
        let name = addition_name(&original.info_hash, &contents);
        contents[ADDITION_HEADER_BYTES - 4..ADDITION_HEADER_BYTES]
            .copy_from_slice(&u32::MAX.to_le_bytes());
        let path = root.join(name);
        fs::write(&path, &contents)?;
        assert!(store.load_additions(&original.info_hash).is_err());
        assert!(store.register_addition(&addition).is_err());

        fs::rename(
            &path,
            root.join(addition_name(&original.info_hash, &contents)),
        )?;
        assert!(store.load_additions(&original.info_hash).is_err());
        assert_eq!(store.load(&original.info_hash)?.rows, original.rows);
        assert!(
            store
                .register_addition(&approval(&original, vec![0]))
                .is_err()
        );
        assert!(
            store
                .register_addition(&approval(&original, vec![]))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn restart_preserves_native_paths_and_maximum_metainfo_without_overwriting()
    -> anyhow::Result<()> {
        let base = tempfile::tempdir()?;
        let root = base.path().join("seeds");
        let mut job = job(base.path(), "1");
        #[cfg(unix)]
        let non_unicode = {
            use std::os::unix::ffi::OsStringExt;
            OsString::from_vec(vec![b'x', 0xff])
        };
        #[cfg(windows)]
        let non_unicode = {
            use std::os::windows::ffi::OsStringExt;
            OsString::from_wide(&[b'x'.into(), 0xd800])
        };
        job.plan_path.set_file_name(non_unicode);
        job.metainfo = vec![0xff; MAX_METADATA_BYTES];

        let store = SeedJobStore::open(&root)?;
        fs::create_dir(root.join(&job.info_hash))?;
        fs::write(root.join("incomplete.tmp"), b"orphan")?;
        store.register(&job)?;
        let replacement = SavedSeedJob {
            metainfo: vec![9],
            ..job
        };
        let error = store.register(&replacement).unwrap_err();
        assert_eq!(
            error.downcast_ref::<io::Error>().unwrap().kind(),
            io::ErrorKind::AlreadyExists
        );
        drop(store);

        let store = SeedJobStore::open(&root)?;
        assert_eq!(
            store.list_hashes()?,
            std::slice::from_ref(&replacement.info_hash)
        );
        let restored = store.load(&replacement.info_hash)?;
        assert_eq!(restored.info_hash, replacement.info_hash);
        assert_eq!(restored.plan_path, replacement.plan_path);
        assert_eq!(restored.plan_fingerprint, replacement.plan_fingerprint);
        assert_eq!(restored.workspace, replacement.workspace);
        assert_eq!(restored.rows, replacement.rows);
        assert_eq!(restored.metainfo.len(), MAX_METADATA_BYTES);
        assert!(restored.metainfo.iter().all(|&byte| byte == 0xff));
        Ok(())
    }

    #[test]
    fn corruption_isolated_and_stop_persists_for_unreadable_registration() -> anyhow::Result<()> {
        use std::io::{Seek, SeekFrom};

        let base = tempfile::tempdir()?;
        let root = base.path().join("seeds");
        let store = SeedJobStore::open(&root)?;
        let bad = job(base.path(), "1");
        let good = job(base.path(), "2");
        assert!(store.mark_stopped(&bad.info_hash).is_err());
        store.register(&bad)?;
        store.register(&good)?;
        let mut corrupted = fs::OpenOptions::new()
            .write(true)
            .open(root.join(job_name(&bad.info_hash)?))?;
        corrupted.seek(SeekFrom::Start(u64::try_from(
            JOB_MAGIC.len() + HASH_BYTES + FINGERPRINT_BYTES,
        )?))?;
        corrupted.write_all(&u32::MAX.to_le_bytes())?;
        drop(corrupted);
        assert_eq!(
            store.list_hashes()?,
            [bad.info_hash.clone(), good.info_hash.clone()]
        );
        assert!(store.load(&bad.info_hash).is_err());
        assert_eq!(store.load(&good.info_hash)?.metainfo, good.metainfo);
        assert!(!store.is_stopped(&bad.info_hash)?);
        store.mark_stopped(&bad.info_hash)?;
        drop(store);

        let store = SeedJobStore::open(&root)?;
        store.mark_stopped(&bad.info_hash)?;
        assert!(store.is_stopped(&bad.info_hash)?);
        assert!(!store.is_stopped(&good.info_hash)?);
        fs::write(
            root.join(format!("{}{STOP_SUFFIX}", bad.info_hash)),
            b"invalid",
        )?;
        assert!(store.is_stopped(&bad.info_hash).is_err());
        assert!(store.mark_stopped(&bad.info_hash).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn rejects_links_shared_state_and_replaced_root() -> anyhow::Result<()> {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let base = tempfile::tempdir()?;
        let root = base.path().join("seeds");
        let store = SeedJobStore::open(&root)?;
        let original = job(base.path(), "1");
        let other = job(base.path(), "2");
        store.register(&original)?;
        let original_path = root.join(job_name(&original.info_hash)?);
        let other_path = root.join(job_name(&other.info_hash)?);
        assert_eq!(fs::metadata(&root)?.permissions().mode() & 0o777, 0o700);
        assert_eq!(
            fs::metadata(&original_path)?.permissions().mode() & 0o777,
            0o600
        );
        symlink(&original_path, &other_path)?;
        assert!(store.load(&other.info_hash).is_err());
        assert!(store.register(&other).is_err());
        fs::remove_file(&other_path)?;
        fs::hard_link(&original_path, &other_path)?;
        assert!(store.load(&original.info_hash).is_err());
        fs::remove_file(&other_path)?;
        fs::set_permissions(&original_path, fs::Permissions::from_mode(0o644))?;
        assert!(store.load(&original.info_hash).is_err());
        assert!(store.load("../../outside").is_err());
        fs::set_permissions(&original_path, fs::Permissions::from_mode(0o600))?;

        let addition = approval(&original, vec![3]);
        assert!(store.register_addition(&addition)?);
        let approval_path = root.join(addition_name(
            &original.info_hash,
            &encode_addition(&addition)?,
        ));
        let second_link = root.join("unrelated");
        fs::hard_link(&approval_path, &second_link)?;
        assert!(store.load_additions(&original.info_hash).is_err());
        assert!(store.register_addition(&addition).is_err());
        fs::remove_file(second_link)?;

        let moved = base.path().join("moved");
        fs::rename(&root, &moved)?;
        let replacement = SeedJobStore::open(&root)?;
        assert!(store.list_hashes().is_err());
        assert!(store.register(&other).is_err());
        assert!(store.register_addition(&addition).is_err());
        assert!(store.load_additions(&original.info_hash).is_err());
        assert!(replacement.list_hashes()?.is_empty());
        assert!(moved.join(job_name(&original.info_hash)?).is_file());
        Ok(())
    }
}
