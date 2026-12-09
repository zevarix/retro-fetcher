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
use window::FetcherWindow;

fn main() {
    #[cfg(target_os = "macos")]
    picker::run_helper();

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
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
                cx.new(|cx| FetcherWindow::new(appearance, window, cx))
            }) {
                eprintln!("Could not open Retro Fetcher. {error}");
                cx.quit();
            }
        });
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
