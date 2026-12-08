use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use gpui_kit::{App, BackgroundExecutor, Task};
use objc2::{MainThreadMarker, class, msg_send, rc::Retained};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationOptions, NSApplicationActivationPolicy,
    NSModalResponseOK, NSOpenPanel, NSRunningApplication, NSSavePanel,
};
use objc2_foundation::{NSProcessInfo, NSString, NSURL};

use super::OpenKind;

mod edit_menu;

const HELPER: &str = "--native-file-picker";
const READY: u8 = b'R';
const MAX_PATH_BYTES: usize = 4096;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(35);

pub(super) enum Request {
    Open(OpenKind, Option<PathBuf>),
    Save {
        directory: PathBuf,
        filename: String,
    },
}

pub(super) fn pick(cx: &App, request: Request) -> Task<io::Result<Option<PathBuf>>> {
    let executor = cx.background_executor().clone();
    cx.foreground_executor().spawn(async move {
        let mut command = Command::new(std::env::current_exe()?);
        command.arg(HELPER);
        match request {
            Request::Open(kind, directory) => {
                command.arg(match kind {
                    OpenKind::Document => "document",
                    OpenKind::Workspace => "workspace",
                });
                command.args(directory)
            }
            Request::Save {
                directory,
                filename,
            } => command.arg("save").arg(directory).arg(filename),
        };
        wait_for_picker(&executor, command, STARTUP_TIMEOUT).await
    })
}

struct PickerProcess(Child);

impl Drop for PickerProcess {
    fn drop(&mut self) {
        // A canceled task only owns this picker process. Reap it before releasing the handle.
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

async fn wait_for_picker(
    executor: &BackgroundExecutor,
    mut command: Command,
    startup_timeout: Duration,
) -> io::Result<Option<PathBuf>> {
    // AppKit can wait on the macOS File Provider while constructing a panel.
    // The helper has its own main thread. The first byte marks successful setup.
    let (mut reader, writer) = UnixStream::pair()?;
    reader.set_nonblocking(true)?;
    let mut picker = PickerProcess(
        command
            .stdin(Stdio::null())
            .stdout(Stdio::from(OwnedFd::from(writer)))
            .stderr(Stdio::null())
            .spawn()?,
    );
    drop(command);
    let started = Instant::now();
    let mut reply = Vec::new();
    let mut opened = false;
    loop {
        let exit = picker.0.try_wait()?;
        let remaining = MAX_PATH_BYTES + 2 - reply.len();
        match (&mut reader).take(remaining as u64).read_to_end(&mut reply) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(error),
        }
        if reply.len() > MAX_PATH_BYTES + 1 {
            return Err(io::Error::other(
                "macOS returned a file path that is too long.",
            ));
        }
        if let Some(exit) = exit {
            return match (exit.success(), reply.as_slice()) {
                (true, [READY]) => Ok(None),
                (true, [READY, path @ ..]) => Ok(Some(PathBuf::from(OsStr::from_bytes(path)))),
                _ => Err(io::Error::other(
                    "The macOS file picker closed unexpectedly. Try again.",
                )),
            };
        }
        if !opened && reply.first() == Some(&READY) {
            activate_picker(picker.0.id());
            opened = true;
        }
        if !opened && started.elapsed() >= startup_timeout {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "The macOS file picker took too long to open. Try again.",
            ));
        }
        executor.timer(Duration::from_millis(50)).await;
    }
}

fn activate_picker(pid: u32) {
    let (Some(main_thread), Ok(pid)) = (MainThreadMarker::new(), i32::try_from(pid)) else {
        return;
    };
    let Some(picker) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid) else {
        return;
    };
    let app = NSApplication::sharedApplication(main_thread);
    if NSProcessInfo::processInfo()
        .operatingSystemVersion()
        .majorVersion
        >= 14
    {
        app.yieldActivationToApplication(&picker);
        picker.activateWithOptions(NSApplicationActivationOptions::empty());
    } else {
        #[allow(deprecated)]
        picker.activateWithOptions(NSApplicationActivationOptions::ActivateIgnoringOtherApps);
    }
}

pub(crate) fn run_helper() {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(OsStr::new(HELPER)) {
        return;
    }
    let request = match args.next().as_deref().and_then(OsStr::to_str) {
        Some("document") => Request::Open(OpenKind::Document, args.next().map(PathBuf::from)),
        Some("workspace") => Request::Open(OpenKind::Workspace, args.next().map(PathBuf::from)),
        Some("save") => {
            let (Some(directory), Some(filename)) = (args.next(), args.next()) else {
                std::process::exit(2);
            };
            let Ok(filename) = filename.into_string() else {
                std::process::exit(2);
            };
            Request::Save {
                directory: directory.into(),
                filename,
            }
        }
        _ => std::process::exit(2),
    };
    let result = objc2::rc::autoreleasepool(|_| show_panel(request));
    std::process::exit(if result.is_ok() { 0 } else { 1 });
}

fn show_panel(request: Request) -> io::Result<()> {
    let main_thread = MainThreadMarker::new().ok_or_else(|| {
        io::Error::other("The macOS file picker requires its process's main thread.")
    })?;
    let app = NSApplication::sharedApplication(main_thread);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    edit_menu::install(&app, main_thread);
    app.finishLaunching();
    let is_save = matches!(request, Request::Save { .. });
    let panel: Retained<NSSavePanel> = match request {
        Request::Open(kind, directory) => {
            // SAFETY: This is the helper's main thread. The factory can return nil,
            // so receive an Option rather than using its generated nonnull binding.
            let panel: Option<Retained<NSOpenPanel>> =
                unsafe { msg_send![class!(NSOpenPanel), openPanel] };
            let panel =
                panel.ok_or_else(|| io::Error::other("macOS could not create the open panel."))?;
            if let Some(directory) = directory {
                panel.setDirectoryURL(NSURL::from_directory_path(directory).as_deref());
            }
            panel.setCanChooseFiles(matches!(kind, OpenKind::Document));
            panel.setCanChooseDirectories(matches!(kind, OpenKind::Workspace));
            panel.setAllowsMultipleSelection(false);
            panel.setCanCreateDirectories(true);
            panel.setResolvesAliases(false);
            panel.setPrompt(Some(&NSString::from_str(kind.prompt())));
            panel.into_super()
        }
        Request::Save {
            directory,
            filename,
        } => {
            // SAFETY: The same AppKit main-thread and nullable return contract apply here.
            let panel: Option<Retained<NSSavePanel>> =
                unsafe { msg_send![class!(NSSavePanel), savePanel] };
            let panel =
                panel.ok_or_else(|| io::Error::other("macOS could not create the save panel."))?;
            panel.setDirectoryURL(NSURL::from_directory_path(directory).as_deref());
            panel.setNameFieldStringValue(&NSString::from_str(&filename));
            panel
        }
    };

    panel.makeKeyAndOrderFront(None);
    let mut output = io::stdout().lock();
    output.write_all(&[READY])?;
    output.flush()?;
    if panel.runModal() == NSModalResponseOK {
        let mut path = panel
            .URL()
            .and_then(|url| url.to_file_path())
            .ok_or_else(|| io::Error::other("macOS did not provide a local file path."))?;
        if is_save
            && NSProcessInfo::processInfo()
                .operatingSystemVersion()
                .majorVersion
                >= 15
        {
            // Keep GPUI's workaround for an extra extension appended by the Sequoia save panel.
            if let Some(filename) = path.file_name() {
                let mut parts = filename.as_bytes().split(|&byte| byte == b'.');
                if let (Some(_), Some(extension), Some(extra), None) =
                    (parts.next(), parts.next(), parts.next(), parts.next())
                    && extension.starts_with(extra)
                {
                    path.set_extension("");
                }
            }
        }
        let bytes = path.into_os_string().into_vec();
        if bytes.len() > MAX_PATH_BYTES {
            return Err(io::Error::other(
                "macOS returned a file path that is too long.",
            ));
        }
        output.write_all(&bytes)?;
        output.flush()?;
    }
    Ok(())
}
