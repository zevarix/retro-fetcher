//! Runs on the real process main thread, unlike libtest worker threads.
//! Native Open/Save keyboard and clipboard behavior is qualified separately.

#[cfg(target_os = "macos")]
#[path = "../src/picker/macos/edit_menu.rs"]
mod edit_menu;

#[cfg(target_os = "macos")]
fn main() {
    use objc2::{MainThreadMarker, sel};
    use objc2_app_kit::{NSApplication, NSEventModifierFlags};
    use objc2_foundation::NSString;

    objc2::rc::autoreleasepool(|_| {
        let main_thread = MainThreadMarker::new().expect("AppKit test must run on the main thread");
        let app = NSApplication::sharedApplication(main_thread);
        assert!(app.mainMenu().is_none(), "test owns a fresh application");
        edit_menu::install(&app, main_thread);

        let main_menu = app.mainMenu().expect("picker must install its main menu");
        let edit_menu = main_menu
            .itemWithTitle(&NSString::from_str("Edit"))
            .and_then(|item| item.submenu())
            .expect("picker must install an Edit submenu");
        assert!(
            edit_menu.autoenablesItems(),
            "AppKit validates the focused responder"
        );
        assert_eq!(edit_menu.numberOfItems(), 4);
        let actions = [
            ("Cut", "x", sel!(cut:)),
            ("Copy", "c", sel!(copy:)),
            ("Paste", "v", sel!(paste:)),
            ("Select All", "a", sel!(selectAll:)),
        ];
        for (title, key, action) in actions {
            let item = edit_menu
                .itemWithTitle(&NSString::from_str(title))
                .unwrap_or_else(|| panic!("missing {title}"));
            assert_eq!(item.keyEquivalent().to_string(), key, "{title} key");
            assert_eq!(
                item.keyEquivalentModifierMask(),
                NSEventModifierFlags::Command,
                "{title} modifier"
            );
            assert_eq!(item.action(), Some(action), "{title} action");
            assert!(
                item.target().is_none(),
                "{title} must use the responder chain"
            );
        }
        app.setMainMenu(None);
    });
    println!("native picker Edit menu: 4 standard responder actions passed");
}

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("native picker Edit menu: macOS-only check, not run on this platform");
}
