# Native macOS file-panel editing

The picker helper installs standard Cut, Copy, Paste and Select All actions
before presenting its system Open or Save panel. Each menu item has a nil
target, so AppKit uses and validates the focused field's responder chain.
Path handling, cancellation and the helper startup boundary are unchanged.

## Regression

On macOS, run:

    cargo test --locked -p retro-fetcher-desktop --test macos_picker_menu

This test runs on the real process main thread and inspects the application's
installed menu, action selectors, Command equivalents and nil targets. The
other-platform executable states that this native check is not run.
The test does not access the clipboard or create a panel.

## Native acceptance

Use an isolated application configuration and owned test files. Preserve
any existing clipboard representations, and restore them only if no outside
clipboard change occurred during the check. Keep copied strings out of logs.

1. Open the native document picker from the app. Open Go to Folder, focus
   its field, and verify Command-A selects the entire value.
2. With owned text, verify Command-C, Command-X and Command-V copy, cut and
   paste the selection. Replace the path and confirm that only the exact
   selected test file opens. Repeat Cancel and folder selection.
3. Import an owned plan, then export it through the normal Save panel.
   Verify the same shortcuts in its filename field; Cancel leaves no output.
   Finally select an absent owned destination and independently verify the
   exported plan.
4. Inspect actual screenshots of focused selection, replacement, Open,
   Save, cancellation and returned app state. Bind results to the exact
   source and installed executable.
