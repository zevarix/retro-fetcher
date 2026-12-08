use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem};
use objc2_foundation::NSString;

/// Give the native panel's focused field the ordinary macOS edit shortcuts.
pub(super) fn install(app: &NSApplication, main_thread: MainThreadMarker) {
    let main_menu = NSMenu::new(main_thread);
    let edit_menu = NSMenu::initWithTitle(NSMenu::alloc(main_thread), &NSString::from_str("Edit"));
    for (title, key, action) in [
        ("Cut", "x", sel!(cut:)),
        ("Copy", "c", sel!(copy:)),
        ("Paste", "v", sel!(paste:)),
        ("Select All", "a", sel!(selectAll:)),
    ] {
        // SAFETY: These are standard AppKit single-sender action selectors.
        // A new item has no target, so AppKit resolves the currently focused
        // native field through its responder chain and validates the action.
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(main_thread),
                &NSString::from_str(title),
                Some(action),
                &NSString::from_str(key),
            )
        };
        item.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
        edit_menu.addItem(&item);
    }
    let edit_item = NSMenuItem::new(main_thread);
    edit_item.setTitle(&NSString::from_str("Edit"));
    edit_item.setSubmenu(Some(&edit_menu));
    main_menu.addItem(&edit_item);
    // The application retains the menu, whose items retain their submenus.
    app.setMainMenu(Some(&main_menu));
}
