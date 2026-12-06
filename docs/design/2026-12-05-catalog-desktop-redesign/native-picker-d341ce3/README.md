# Final native picker qualification: d341ce3

Issue [#147](https://github.com/zevarix/retro-fetcher/issues/147), PR [#158](https://github.com/zevarix/retro-fetcher/pull/158). Recorded on 2026-12-05 (America/Phoenix).

**Result:** no blocking native layout or interaction defect was found in the checks below. All four requested viewport/theme frames received an independent second-agent visual review with the same result. The light/dark control remains at the bottom left.

## Exact source and binary

| Item | Qualified value |
| --- | --- |
| Source revision | `d341ce354de9e92f8df80e110f54bbcdc53469ce` |
| Displayed native title | `Retro Fetcher 0.1.0-dev · d341ce3` |
| Linux binary SHA-256 | `05769ed17bbff904c757f05d0b4f6c1ab0d3433017829c7976251a97cfb56ac8` |
| Toolchain | Rust/Cargo 1.100.1 |
| Build | `cargo build --locked --offline -p retro-fetcher-desktop -j 4`, exit 0 |
| Native runtime | WSL Ubuntu-26.04, Linux/X11, fresh isolated Xvfb session |
| Application state | Isolated settings, configuration, cache, data, and runtime directories |

The source was exported from the exact commit with `git archive`; `RETRO_FETCHER_BUILD_REVISION` was set to that full revision. Captures are raw application-window PNGs from the actual binary, with no image editing or mockup substitution. Native window dimensions were set to the two sizes below.

The earlier [e2f6df1 interaction qualification](../native-picker-e2f6df1/README.md) covers search, provider filtering, hidden picks, remove/re-add, cancellation, unsupported format, long labels, keyboard navigation, catalog workspace restoration, and a supported local DAT. Final d341ce3 adds the early active-catalog scope guards. This final run repeated live fetching and three-catalog admission, checked those guards and the oversized-offer boundary, and captured the final layout matrix. It did not repeat the entire earlier interaction sequence.

## Final viewport and theme matrix

All four frames show the same three retained choices and the selected Redump 3DO inspector. Add, Remove, Refresh, and View plan remain visible. At 1000 x 680, table, inspector, and retained-tray scrolling remain separately bounded; scrolling the tray exposes its third choice without moving the Add action offscreen.

| Viewport | Theme | Evidence |
| --- | --- | --- |
| 1280 x 800 | Light | [01 browser light](01-browser-1280-light-picked.png) |
| 1280 x 800 | Dark | [02 browser dark](02-browser-1280-dark-picked.png) |
| 1000 x 680 | Dark | [03 minimum dark](03-browser-1000-dark-picked.png) |
| 1000 x 680 | Light | [04 minimum light](04-browser-1000-light-picked.png) |

The independent visual inspection found no clipping of the main actions, inconsistent retained selections, or displaced appearance control. The earlier failure-state capture contains a nonblocking copy issue, "Retry 1 picks"; no source change was made as part of this evidence task.

## Final-revision interaction checks

| Check | Actual result | Evidence |
| --- | --- | --- |
| Live fetch and repeated admission | The real mirror again returned 1,202 offers across five publishers. No-Intro Game Boy (20261202-074803), No-Intro Sega - 32X (20261010-152927), and Redump 3DO (2026-11-25 23-19-10) were fetched, verified, and admitted. The overview showed 3 catalogs, 3,557 components, and 0 selected sources. | [05 admitted overview](05-all-three-catalogs.png) |
| All overview scope | All displayed catalog summaries without an aggregate Download action. | [05 admitted overview](05-all-three-catalogs.png) |
| All to Internet Archive | The context remained All catalogs. Suggest from DAT was disabled; clicking the disabled control started no action and preserved the All context. | [06 Internet Archive guard](06-all-internet-archive-guard.png) |
| All to Handoff | The workspace field, Recheck, and Open workspace controls were disabled. The view requested selection of a catalog in Plan. Clicking disabled Recheck was inert; Go to Plan returned to the three-catalog overview. | [07 Handoff guard](07-all-handoff-guard.png) |
| Oversized metadata before admission | The real mame_list_xml mame 0.289 offer advertised 311.6 MiB / 326,688,140 bytes. Its inspector showed "Exceeds the 64 MiB DAT metadata limit." Pick was disabled; clicking it retained 0 picks. No request for this oversized DAT was attempted. | [09 oversized offer](09-oversized-before-admission.png), [10 explicit limit](10-oversized-limit-detail.png) |
| Existing draft retained after boundary checks | Returning to All after the guard and oversized-offer checks still showed the original 3 catalogs, 3,557 components, and 0 selected sources. | [11 final unchanged draft](11-three-catalogs-after-guards-and-oversize.png) |

The disabled-control checks exercise the reachable native UI. They do not claim to bypass disabled controls and directly invoke private callbacks. Source review and automated validation of the guard changes are recorded separately in PR #158.

## Scope, limitations, and cleanup

Only catalog index and DAT metadata was fetched. No ROM, game-file, firmware, or other payload download occurred. No source discovery or collection mutation was initiated. The oversized catalog was inspected from advertised index metadata and was never fetched.

This is manual native **Linux/X11** qualification. The integration owner separately records Windows build, formatting, Clippy, and test gates on the PR. No real transfer, verified-output handoff, resume, live outage, or huge download was forced. Deterministic adapter integrity, fallback, parser-limit, aggregate-budget, and asynchronous identity tests provide those boundary checks.

The final application's stderr file was empty and no panic was observed. Both QA applications and their own Xvfb sessions have exited, including verification that the QA display was no longer running. No runtime from this task is intentionally active. Older sessions and source worktrees were left untouched.

All files in this evidence set are PNG captures or Markdown documentation. They contain no source edits, runtime configuration, user collection data, credentials, or payload files.
