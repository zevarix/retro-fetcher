# Activity filter accessibility actions

Owning issue: [#197](https://github.com/zevarix/retro-fetcher/issues/197).

## Contract

The Activity catalog and state filters expose their actual expanded state.
An assistive-technology Expand request opens the existing PopupMenu; another
Expand keeps it open without recreating the menu or moving focus away from its
current item. Collapse closes it, and another Collapse does nothing. These
requests do not select a filter value. Pointer activation, keyboard navigation,
Escape dismissal, and the Popover's focus restoration retain their existing
behavior.

GPUI 0.3.15 handles registered accessibility callbacks before its default
Click/Focus/Blur fallback. Kit 0.12.0's styled Button delegates its native
interactivity but does not implement the stateful builder trait. The local
builder adapter attaches Expand/Collapse callbacks to that existing native
element; it adds no rendered element or accessibility node.

## Automated evidence

The regression at `cd1b3e666cd6b452b464df1a4f66bfa97c5ff741`
fails with `a filter advertising expanded state must handle Expand`.
It reads the production trigger's registered interactivity through GPUI's
public element projection. Earlier harness import/projection errors were
retained separately and are not counted as the behavioral regression.

The direct tests additionally exercise:

- Idempotent open/close requests, preservation of the live menu identity, and
  no focus movement on repeated requests.
- Pointer opening and selection using the real rendered menu and hit testing.
- Space opening, Escape dismissal, keyboard selection, and return focus using
  the real PopupMenu and controlled Popover.
- The production keyed MenuState, with no substituted test-state implementation.

The pinned GPUI headless platform does not expose native accessibility-action
dispatch. Registration and transition tests therefore do not replace the
native checks below. The suite uses existing GPUI test support; manifests,
dependency selections, and Cargo.lock are unchanged.

Run the applicable repository checks against the exact candidate:

```sh
cargo fmt --all -- --check
cargo clippy --locked -p retro-fetcher-desktop --all-targets -- -D warnings
cargo test --locked -p retro-fetcher-desktop
```

## Native qualification

Record the exact source tree, artifact hash, OS, and meaningful screenshots.
Use an isolated existing approved fixture and preserve its result files.

| Action | Expected result |
| --- | --- |
| Expand the closed Activity state filter through the platform accessibility API | The menu becomes visible and reports expanded |
| Expand again | The same menu stays open and focus/selection are retained |
| Collapse | The menu disappears and reports collapsed; focus returns appropriately |
| Collapse again | No menu or focus change |
| Repeat for the Activity catalog filter | Identical expansion contract |
| Select a value by pointer and by keyboard | The correct filter changes once and the menu dismisses |
| Open, navigate, and press Escape | The filter value remains unchanged and focus returns |
| Open then move focus elsewhere before Collapse | Closing does not steal focus from the other control |

Inspect actual Windows UI Automation ExpandCollapsePattern behavior and the
equivalent actions exposed by macOS. A successful automation call alone does
not prove that the rendered menu changed. If a platform exposes only activation,
record that limitation and verify the supported action without claiming
Expand/Collapse dispatch coverage.
