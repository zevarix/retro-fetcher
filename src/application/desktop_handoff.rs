//! Local desktop launch delivery for the current Retro Fetcher profile.

use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

use sha2::{Digest as _, Sha256};

use crate::directory::DirectoryAnchor;

pub const VERSION: &str = "1";
const SUFFIX: &str = ".request";
const MAX_PATH_BYTES: usize = 32 * 1024;
const MAX_PENDING: usize = 32;

/// Only the lock holder offers incoming files. Ordinary windows can still be
/// opened independently.
pub struct Inbox {
    folder: PathBuf,
    directory: DirectoryAnchor,
    _receiver: File,
}

pub struct Incoming {
    pub request: PathBuf,
    name: String,
}

impl Inbox {
    /// Return an inbox to the receiver, or queue the document for a warm receiver.
    pub fn deliver(profile: &Path, request: Option<&Path>) -> io::Result<Option<Self>> {
        let folder = std::path::absolute(profile)?.join("collection-handoff-v1");
        fs::create_dir_all(&folder)?;
        let directory = DirectoryAnchor::open(&folder)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(folder.join("receive.lock"))?;
        let owns_receiver = match lock.try_lock() {
            Ok(()) => true,
            Err(TryLockError::WouldBlock) => false,
            Err(TryLockError::Error(error)) => return Err(error),
        };
        if let Some(request) = request {
            enqueue(&folder, &directory, request)?;
        }
        Ok(owns_receiver.then_some(Self {
            folder,
            directory,
            _receiver: lock,
        }))
    }

    pub fn next(&self) -> io::Result<Option<Incoming>> {
        self.directory.verify_current()?;
        let Some(name) = pending(&self.folder)?.into_iter().next() else {
            return Ok(None);
        };
        let mut bytes = Vec::new();
        self.directory
            .open_child_file(name.as_ref())?
            .take(MAX_PATH_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        let request = std::str::from_utf8(&bytes)
            .map(PathBuf::from)
            .map_err(|_| invalid("An incoming request path is unreadable."))?;
        if bytes.len() > MAX_PATH_BYTES || !request.is_absolute() || request_name(&bytes) != name {
            return Err(invalid("An incoming request has an invalid path."));
        }
        Ok(Some(Incoming { request, name }))
    }

    pub fn acknowledge(&self, incoming: &Incoming) -> io::Result<()> {
        self.directory.verify_current()?;
        fs::remove_file(self.folder.join(&incoming.name))
    }
}

fn enqueue(folder: &Path, directory: &DirectoryAnchor, file: &Path) -> io::Result<()> {
    let path = file
        .to_str()
        .filter(|value| value.len() <= MAX_PATH_BYTES && file.is_absolute())
        .ok_or_else(|| invalid("Choose an absolute collection request path with readable text."))?;
    let name = request_name(path.as_bytes());
    directory.verify_current()?;
    let queued = pending(folder)?;
    if queued.contains(&name) {
        return Ok(());
    }
    if queued.len() >= MAX_PENDING {
        return Err(invalid(
            "Review the pending collection requests in Retro Fetcher first.",
        ));
    }
    let mut temporary = tempfile::NamedTempFile::new_in(folder)?;
    temporary.write_all(path.as_bytes())?;
    temporary.as_file().sync_all()?;
    directory.verify_current()?;
    match temporary.persist_noclobber(folder.join(name)) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error.error),
    }
}

fn pending(folder: &Path) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.strip_suffix(SUFFIX).is_some_and(|digest| {
            digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        }) {
            names.push(name);
        }
    }
    names.sort_unstable();
    Ok(names)
}

fn request_name(path: &[u8]) -> String {
    format!("{}{SUFFIX}", hex::encode(Sha256::digest(path)))
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Start the compatible local receiver. The saved manifest and verified
/// folder remain valid independently of receiver availability.
pub fn open_distro(program: &Path, manifest: &Path, verified: &Path) -> io::Result<()> {
    if !program.is_absolute() || !manifest.is_absolute() || !verified.is_absolute() {
        return Err(invalid(
            "Choose absolute paths for Retro Distro and the saved return.",
        ));
    }
    let program = if cfg!(target_os = "macos")
        && program
            .extension()
            .is_some_and(|extension| extension == "app")
    {
        program.join("Contents/MacOS/retro-distro-gui")
    } else {
        program.to_owned()
    };
    if !program.is_file() {
        return Err(invalid(
            "Choose the installed Retro Distro desktop application.",
        ));
    }
    let mut probe = Command::new(&program)
        .arg("--collection-handoff-version")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .stdin(Stdio::null())
        .spawn()?;
    let status = wait_briefly(&mut probe, Duration::from_secs(3))?;
    if status.is_none() {
        let _ = probe.kill();
        let _ = probe.wait();
        return Err(invalid(
            "Retro Distro did not respond to the collection handoff check.",
        ));
    }
    let mut output = String::new();
    if let Some(stdout) = probe.stdout.take() {
        stdout.take(32).read_to_string(&mut output)?;
    }
    if !status.is_some_and(|value| value.success()) || output.trim() != VERSION {
        return Err(invalid(
            "This Retro Distro version cannot open a collection return.",
        ));
    }
    let mut receiver = Command::new(&program)
        .arg("--collection-return")
        .arg(manifest)
        .arg("--verified")
        .arg(verified)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    if wait_briefly(&mut receiver, Duration::from_millis(750))?
        .is_some_and(|status| !status.success())
    {
        return Err(invalid(
            "Retro Distro could not receive the collection return.",
        ));
    }
    // Unix needs a reaper for a GUI child that outlives the short launch check.
    #[cfg(unix)]
    thread::spawn(move || {
        let _ = receiver.wait();
    });
    Ok(())
}

fn wait_briefly(child: &mut Child, timeout: Duration) -> io::Result<Option<ExitStatus>> {
    let start = Instant::now();
    loop {
        let status = child.try_wait()?;
        if status.is_some() || start.elapsed() >= timeout {
            return Ok(status);
        }
        thread::sleep(Duration::from_millis(25));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cold_and_warm_delivery_keep_pending_requests_until_acknowledged() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let profile = temp.path();
        let path = profile.join("Collection Ōkami/portable request.json");
        let receiver = Inbox::deliver(profile, Some(&path))?.expect("cold receiver");
        assert!(Inbox::deliver(profile, Some(&path))?.is_none());
        let incoming = receiver.next()?.expect("pending collection request");
        assert_eq!(incoming.request, path);
        drop(receiver);

        let receiver = Inbox::deliver(profile, None)?.expect("reopened receiver");
        let incoming = receiver.next()?.expect("unacknowledged request survived");
        receiver.acknowledge(&incoming)?;
        assert!(receiver.next()?.is_none());
        assert!(Inbox::deliver(profile, Some(Path::new("relative.json"))).is_err());
        assert!(receiver.next()?.is_none());
        Ok(())
    }
}
