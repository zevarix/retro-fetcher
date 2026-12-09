#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod activity;
mod activity_table;
mod batch_workflow;
mod busy;
mod catalog_browser;
mod catalog_document;
mod picker;
mod review;
mod table_controls;
mod theme;
mod window;

use gpui_kit::*;
use retro_fetcher::application::{SourcePreferences, desktop_handoff};
use std::{ffi::OsStr, path::PathBuf, process::ExitCode};
use window::FetcherWindow;

fn main() -> ExitCode {
    #[cfg(target_os = "macos")]
    picker::run_helper();

    let mut args = std::env::args_os().skip(1);
    let request = match (args.next(), args.next(), args.next()) {
        (None, None, None) => None,
        (Some(flag), None, None) if flag == OsStr::new("--collection-handoff-version") => {
            println!("{}", desktop_handoff::VERSION);
            return ExitCode::SUCCESS;
        }
        (Some(flag), Some(path), None) if flag == OsStr::new("--collection-request") => {
            Some(PathBuf::from(path))
        }
        _ => {
            eprintln!("Usage: retro-fetcher-desktop [--collection-request PATH]");
            return ExitCode::FAILURE;
        }
    };
    let profile = SourcePreferences::local_path();
    let inbox = match profile.as_deref().and_then(std::path::Path::parent) {
        Some(profile) => match desktop_handoff::Inbox::deliver(profile, request.as_deref()) {
            Ok(None) if request.is_some() => return ExitCode::SUCCESS,
            Ok(inbox) => inbox,
            Err(error) if request.is_some() => {
                eprintln!("Could not deliver the collection request. {error}");
                return ExitCode::FAILURE;
            }
            Err(error) => {
                eprintln!("Could not open the collection request inbox. {error}");
                None
            }
        },
        None if request.is_some() => {
            eprintln!("Could not locate this Retro Fetcher profile.");
            return ExitCode::FAILURE;
        }
        None => None,
    };

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            #[cfg(target_os = "macos")]
            set_dock_icon();
            gpui_kit::init(cx);
            FetcherWindow::bind_activity_keys(cx);
            FetcherWindow::bind_settings_keys(cx);
            let appearance = theme::Preference::load();
            theme::apply(appearance.mode(), cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            let options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(None, size(px(1280.), px(800.)), cx)),
                window_min_size: Some(size(px(1000.), px(680.))),
                #[cfg(target_os = "linux")]
                app_id: Some("com.retrodistro.retrofetcher".into()),
                #[cfg(target_os = "linux")]
                icon: desktop_icon(),
                ..Default::default()
            };
            if let Err(error) = gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| {
                    let mut view = FetcherWindow::new(appearance, window, cx);
                    if let Some(inbox) = inbox {
                        view.watch_collection_requests(inbox, cx);
                    }
                    view
                })
            }) {
                eprintln!("Could not open Retro Fetcher. {error}");
                cx.quit();
            }
        });
    ExitCode::SUCCESS
}

#[cfg(target_os = "linux")]
fn desktop_icon() -> Option<std::sync::Arc<::image::RgbaImage>> {
    let png = include_bytes!("../assets/retro-fetcher-256.png");
    match ::image::load_from_memory_with_format(png, ::image::ImageFormat::Png) {
        Ok(image) => Some(std::sync::Arc::new(image.into_rgba8())),
        Err(error) => {
            eprintln!("Could not load the Retro Fetcher window icon. {error}");
            None
        }
    }
}

#[cfg(target_os = "macos")]
fn set_dock_icon() {
    use objc2::{AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    let Some(main_thread) = MainThreadMarker::new() else {
        eprintln!("Could not set the Retro Fetcher Dock icon outside the main thread.");
        return;
    };
    let data = NSData::with_bytes(include_bytes!("../assets/retro-fetcher.png"));
    let Some(icon) = NSImage::initWithData(NSImage::alloc(), &data) else {
        eprintln!("Could not load the Retro Fetcher Dock icon.");
        return;
    };
    let application = NSApplication::sharedApplication(main_thread);
    // SAFETY: The main-thread marker qualifies the AppKit call, and the
    // retained icon supplies a live, non-null NSImage for the setter.
    unsafe { application.setApplicationIconImage(Some(&icon)) };
}
