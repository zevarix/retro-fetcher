#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod activity;
mod review;
mod window;

use gpui_kit::*;
use window::FetcherWindow;

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            let options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(None, size(px(1280.), px(800.)), cx)),
                window_min_size: Some(size(px(1000.), px(680.))),
                ..Default::default()
            };
            if let Err(error) = gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| FetcherWindow::new(window, cx))
            }) {
                eprintln!("Could not open Retro Fetcher. {error}");
                cx.quit();
            }
        });
}
