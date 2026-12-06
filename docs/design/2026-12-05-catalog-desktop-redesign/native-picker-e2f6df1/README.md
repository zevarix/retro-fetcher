# Native picker interaction evidence: e2f6df1

This is the interaction qualification for issue #147 and PR #158, recorded on 2026-12-05 (America/Phoenix). The final source revision received its own build, layout matrix, repeated three-catalog admission, and scope-guard checks; see [final d341ce3 qualification](../native-picker-d341ce3/README.md). The two sets complement each other. This interaction sequence was not repeated in full at the final revision.

## Exact build and environment

- Source: `e2f6df10f4bd79904562cf604e965bed1eed6506`, exported with `git archive`.
- Desktop binary SHA-256: `1aa1a63dc51c302c213eee8b58c384674461cf58b12927c3183f584a615befe9`.
- Rust/Cargo 1.100.1; locked, offline Linux desktop build with four jobs.
- Native Linux/X11 application under WSL Ubuntu-26.04 and a fresh isolated Xvfb session, with isolated application settings and data directories.
- Captures are raw application-window PNGs, not HTML mockups or reconstructed layouts. The build revision is visible in the sidebar.
- Only catalog index/DAT metadata was requested. No ROMs, game files, firmware, source discovery, or payload transfers were requested.

## Live index and admitted catalogs

The real mirror returned 1,202 offers: libretro 71, mame_list_xml 1, mame_software_list 777, no_intro 246, and redump 107.

| Catalog | Publisher | Pinned feed version | Advertised DAT size | Admitted review rows |
| --- | --- | --- | --- | --- |
| Nintendo - Game Boy | no_intro | 20261202-074803 | 804.1 KiB | 2,006 |
| Sega - 32X | no_intro | 20261010-152927 | 106.2 KiB | 213 |
| 3DO Interactive Multiplayer | redump | 2026-11-25 23-19-10 | 347.4 KiB | 1,338 |

All three were fetched, verified, and admitted through the native picker. The resulting All overview showed **3 catalogs, 3,557 components, and 0 selected sources**.

## Observed interactions

| Check | Observed result | Evidence |
| --- | --- | --- |
| Initial native window and real mirror fetch | The actual desktop opened and displayed the populated mirror index. | [01 initial](01-initial-1280-light.png), [02 browser](02-browser-1280-light.png) |
| Search with retained picks | A picked Game Boy offer stayed in the tray when the query changed to Sega - 32X. | [04 hidden pick](04-hidden-gameboy-pick-1280-light.png) |
| Remove and re-add | Picking 32X produced two picks; removing it reduced the count to one; re-adding it restored two before the third catalog was picked. | [05 two picks](05-two-picks-1280-light.png), [06 removed](06-32x-removed-1280-light.png), [09 three picks](09-browser-1000-light-three-picks.png) |
| Minimum window and retained tray | At 1000 x 680, three choices remained retained while the table, inspector, and tray had separate scroll bounds. Add remained visible. | [09 minimum light](09-browser-1000-light-three-picks.png) |
| Admission and catalog selection | All showed the three admitted catalogs; selecting Game Boy showed its own review. | [11 All overview](11-three-catalog-admission.png), [12 Game Boy dark](12-gameboy-review-1000-dark.png) |
| Provider filtering | A no_intro filter hid the selected Redump result while its pinned inspector and retained choice survived. The inspector explicitly marked the offer outside the current filter. | [13 filtered inspector](13-nointro-filtered-out-redump.png) |
| Unsupported format | The real mame_software_list 32x 0.289 offer (125.1 KiB) was fetched and rejected as unsupported Logiqx datafile XML. The full reason and Retry/Remove controls remained available; previously admitted catalogs survived. | [14 retained failure](14-unsupported-mame-retained.png) |
| Cancel refresh | Refresh followed by Cancel refresh produced "Refresh cancelled. Picks are retained." The previous 1,202-offer index and retained failed choice survived. | [15 refresh cancellation](15-refresh-cancel-preserves-state.png) |
| Cancel import | Retrying the failed offer and cancelling the import retained a Cancelled choice. The inspector stated that retry fetches the same pinned metadata; no additional catalog was admitted. | [16 cancelled import](16-import-cancel-retained.png) |
| Keyboard row navigation | With the Game Boy results table focused, two Down presses changed the inspector to the third result, the already-admitted No-Intro Game Boy. The retained choice was unchanged. | [17 keyboard selection](17-keyboard-table-down.png) |
| Long label and metadata scrolling | Nintendo - Game Boy Advance (Multiboot) wrapped in the minimum-size inspector. Scrolling reached the digest, Copy control, and upstream provenance. | [18 long title](18-long-system-inspector.png), [19 integrity details](19-long-system-integrity-details.png) |
| Catalog workspace preservation | Distinct Game Boy and Sega workspace paths were entered. Native dropdown arrow/Enter selection switched catalogs; returning to Game Boy restored its exact original field value, checked through the clipboard. | [21 Sega field](21-sega-separate-workspace.png), [22 restored Game Boy](22-gameboy-workspace-restored.png) |
| Supported local input | Open DAT loaded an owned synthetic Logiqx XML fixture named "Owned local native QA", with one entry and three expected bytes. This explicitly replaced the current document. No corresponding payload file existed or was created. | [23 local DAT](23-owned-local-dat-open.png) |

The bottom-left appearance control switched themes without clearing the current search, filter, selected inspector, or retained choices. The workspace preservation check only edited text fields; it did not create workspace directories or initiate transfers.

## Limits and cleanup

These are native Linux/X11 observations, not manual Windows GUI qualification. Keyboard checks cover table arrow navigation and the native catalog selector; they are not a complete accessibility audit. No verified-output, resume, or game transfer flow was exercised. Parser, aggregate-budget, identity, and asynchronous stale-return boundaries remain covered by the automated tests recorded on the owning PR rather than forced live failures.

No application panic was observed. This QA application and its own Xvfb session were stopped before the final-revision session was started. The final qualification records the subsequent cleanup and final visual review.
