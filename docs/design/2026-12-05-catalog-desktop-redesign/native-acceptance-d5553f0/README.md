# Native shell, theme, and discovery acceptance

This records the bounded #109 theme/sidebar slice and the #144 discovery-progress
slice under #145. These are unmodified captures of the native GPUI application,
using owned synthetic metadata. They are not HTML renders.

## Build and platform

- Source: `d5553f033c7154f248fe80231fdfd05f39ceeace`
- Desktop binary SHA-256: `5026ce993434d58e96381589df881c67c45f019dfcd25d5468eb8f9b507ed873`
- Date: 2026-12-06 UTC
- Platform: Ubuntu 26.04.1 LTS under WSL, native X11 GPUI window on Xvfb,
  software Vulkan rendering; Rust 1.100.1.
- Window sizes: 1280 × 800 and 1000 × 680.
- Build: `cargo build --locked --offline -p retro-fetcher-desktop -j 4`.
- Focused tests: `cargo test --locked --offline -p retro-fetcher-desktop theme::tests -j 4`
  passed all four tests: preference roundtrip/replacement, malformed preference,
  failed-save session choice, and linked-preference target preservation.
- All 220 regular files in the isolated source directory were compared with the
  exact Git archive: no content differences or unexpected files.

[manifest.json](manifest.json) records the source/archive/binary identity and
each screenshot's dimensions, capture timestamp, byte count, and SHA-256.

## Observed behavior

| Check | Evidence | Result |
| --- | --- | --- |
| Keyboard theme change | [1280 light](1280-light-keyboard.png), [1280 dark](1280-dark-keyboard.png) | Six Tab presses from the initial window reached the theme button. Enter changed Dark to Light; Space changed Light to Dark. The focus ring remained visible and the local preference file matched each choice. |
| Preference on reopening | [1280 dark reopened](1280-dark-reopened.png) | The app was closed through its window-close protocol and restarted using the same binary and isolated preference file. It reopened in Dark. |
| Live source wait in both themes | [1000 light wait](1000-light-source-wait.png), [1000 dark wait](1000-dark-source-wait.png) | The same active EdgeEmu lookup displayed 64 of 260 processed, 64 with candidates/retained selections, and 0 unchecked. The source, phase, progress bar, Stop button, and bottom-left theme control remained visible. |
| Stop during that request | [Stopping](1000-dark-stopping.png), [Stopped](1000-dark-stopped.png) | Stop showed “Stopping after this request…” until the existing request timed out. The app then showed “Discovery stopped”, 64 selected, and 196 unchecked. The proxy recorded one request and no subsequent request. |
| Selected row and table scroll | [1000 light row](1000-light-selected-row.png), [1000 dark row](1000-dark-selected-row.png) | Long names remained displayed, row 8 stayed selected, and the table retained its visible range when the theme changed. |
| Outer scroll and selected detail | [1000 dark detail](1000-dark-selected-detail.png), [1000 light detail](1000-light-selected-detail.png) | The outer scroll position and selected row 8 detail remained in place. The appearance control remained fixed at the bottom left. |
| Workspace rejection text | [1000 light error](1000-light-workspace-error.png) | A regular file supplied as the download folder was rejected beside the field. The Plan and 64 selections remained available. The owned file's SHA-256 was unchanged and no additional proxy request occurred. |

Theme changes reused the active window and session throughout the walkthrough.
The isolated app's stderr was empty. The owned app and proxy were stopped after
the captures; the installed user preview was not changed.

## Fixture provenance

`fixture.dat` contains 260 synthetic entries with deliberately long names.
`progress.dat` contains 260 synthetic entries with distinct synthetic digests.
A local Custom HTTPS manifest matches the first 64 progress rows. The remaining
EdgeEmu lookup used an app-scoped loopback proxy that accepts CONNECT and holds
TLS negotiation without opening an upstream socket or forwarding traffic.
The production adapter reached its ordinary connect timeout after about 5.25
seconds. No trust-store changes or provider response/payload bytes were needed.

The final 196 unchecked rows are the UI's aggregate. The native stopped view does
not separately display the completed failing row and the rows never visited.
Core progress tests cover that distinction.

The workspace rejection fixture is an owned regular text file containing only a
qualification note. All displayed paths are relative fixture paths. The fixture
hashes are in the manifest. No private collection, ROM, firmware, credential,
or machine configuration content is included.

## Scope and visual review

Both settled reference themes in [reference-renders](../reference-renders/README.md)
were inspected alongside the native renders. The warm gray/charcoal/red palette
and surface hierarchy are shared across the shell and controls. Native font and
control behavior are retained; filled red actions use a slightly darker shade
for readable small labels. The bottom-left sidebar location is the user's
explicit override of the reference's top-left theme control.

The long Plan still has outer overflow and download controls below the fold;
that remains #148 scope. This evidence does not complete the multi-DAT picker,
the full nine-screen redesign, Activity/Handoff acceptance, or a full download
workflow. These are Linux-native renders under WSL/Xvfb; interactive Windows and
macOS rendering and screen-reader behavior are not claimed here.
