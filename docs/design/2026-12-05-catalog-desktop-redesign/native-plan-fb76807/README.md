# Final native Plan and Download qualification

Final evidence for [#148](https://github.com/zevarix/retro-fetcher/issues/148) at source [`fb76807263a524ba3efb56bfd3dda61fc3da095b`](https://github.com/zevarix/retro-fetcher/commit/fb76807263a524ba3efb56bfd3dda61fc3da095b). The native Linux/X11 GUI ran in an isolated Xvfb session under WSL; its footer displays `fb76807`. Windows interactive qualification is not claimed.

The [e28cb01 pass](../native-plan-e28cb01/README.md) covers destination errors, keyboard/Browse cancellation, actual Start/Stop/Resume, policy blocking and legacy Single compatibility. Only Plan row/name/size presentation changed afterward. This final pass verifies the correction, both viewport/theme matrices, mixed mirror/local Start and torrent review controls.

## Build pins and gates

Rust 1.100.1; locked/offline dependencies; four build jobs; full source SHA supplied through `RETRO_FETCHER_BUILD_REVISION`.

| Linux artifact | SHA-256 |
| --- | --- |
| Desktop | `1c278cd549baa18ec5fb15d38a6486ab55a2d7157331d47b5066aed490951832` |
| CLI | `4e1e73cc29a0efb9503073fc60598ac59c4070fc3503b376d1f887bef90bd81e` |

At this exact source, the integrating worker recorded passing Windows formatting, strict workspace/all-target Clippy, workspace build and **373 tests** (332 core, 6 integration, 35 desktop; 2 existing ignored, zero failed). Final Linux GUI/CLI build passed. The Unix directory-link destination test passed on e28cb01 and was not repeated for the presentation-only delta.

## Final capture matrices

Plan uses the live mirror's 2,006-row Game Boy catalog, including long set/ROM names. Download shows the stopped mixed batch described below.

| Surface | 1280×800 light | 1280×800 dark | 1000×680 light | 1000×680 dark |
| --- | --- | --- | --- | --- |
| Loaded Plan | [01](01-1280-light-plan.png) | [04](04-1280-dark-plan.png) | [02](02-1000-light-plan.png) | [03](03-1000-dark-plan.png) |
| Download | [07](07-1280-light-download-setup.png) | [06](06-mixed-mirror-local-start-stop.png) | [08](08-1000-light-download-setup.png) | [09](09-1000-dark-download-setup.png) |

The initial overlap is resolved: set and ROM names each occupy one line; wider windows give the name column more width; sizes use compact units. Full selected details remain in the inspector. Table/footer bounds, inspector, overflow cue, fixed actions and bottom-left theme remain visible. Download scrolls above its fixed footer. Root and an independent visual reviewer approved these layouts; visual approval is separate from the interaction results below.

## Mixed mirror/local Start and early Stop

The owned legacy Single fixture was reopened, then the real no_intro Game Boy offer was admitted. The shared review contained:

| Catalog | Catalog identity | Components |
| --- | --- | ---: |
| Owned native fixture — Legacy | `05c09dca2b198d577743ea34dd4f6990e92dbaa597db364e60f649bcef43c943` | 2 |
| Nintendo - Game Boy, version `20261202-074803` | `c4c40d50d2965c79bd7d87d2eae96c42bdcb5e3222e92d21e3ea0326a2ec53c0` | 2,006 |

A new owned `mixed-download` path passed read-only checking. Start bound the full review; Stop after snapshot creation returned to a stopped run with Resume available. See [ready](05-mixed-mirror-local-ready.png) and [stopped](06-mixed-mirror-local-start-stop.png), both 1280×800 dark.

Stop landed **before queue execution**: only the reviewed snapshot existed, with no marker, receipts or visible output. This is an early bound Stop, not receipt-backed progress; the earlier 60,002-row run proves that separate boundary. Mixed snapshot SHA-256:

```text
e652c63397f8e3e85ab645adde962b1fb8c62865b934b6d7af05c050ecce6c55
```

An independent read-only audit reopened this snapshot-only workspace with the final CLI (`workspace-status`, exit 0). All **2,008 global/catalog-local origins** matched: **2,005 Unresolved, 1 Pending, 2 Needs review**. The latter are actual bad-dump DAT rows. The legacy definition matched after omitted-default normalization; Game Boy identity/version/count matched admission. Snapshot and original legacy hashes, sizes and modification times were unchanged. No independent raw DAT re-download was performed; the audit checks admitted identity and complete saved scope.

## Torrent and sharing controls

Synthetic `fixtures/owned-torrent-review.json` contains **27 DAT targets, 14 companion-only files and 2 torrents**, with long names. SHA-256:

```text
85ea6f922d6177a8a8d504dcd30fb3b6663b2b39bd1133a6fe117e958570d65d
```

The existing CLI successfully parsed/previewed it before the final GUI opened it. Its internal `QA e28cb01` catalog label identifies the fixture; the app is `fb76807`. The generator produced owned metadata and no payload files.

All following captures are **1000×680 dark**:

| Captures | Observed interaction |
| --- | --- |
| [10](10-torrent-metadata-plan.png)–[11](11-torrent-target-inspector.png) | Loaded metadata and bounded long-target inspector |
| [12](12-torrent-files-first-page.png)–[13](13-torrent-targets-second-page.png) | Target pages 1–12 → 13–24 of 27 |
| [14](14-torrent-companions-first-page.png)–[15](15-torrent-companions-second-page.png) | Companion pages 1–12 → 13–14 of 14, explicit role/publication explanation |
| [16](16-torrent-download-review.png) | Whole reviewed scope in Download |
| [17](17-torrent-sharing-off.png) | Download only checked: Sharing Off / Start download |
| [18](18-torrent-sharing-on.png) | Unchecked: Sharing On / two torrents / Download and share |
| [19](19-approved-sharing-files.png)–[20](20-approved-sharing-files-second-page.png) | Approved-sharing pages 1–12 → 13–24 of 25 |

BitTorrent was enabled in the isolated QA preferences. Both sharing choices matched the displayed Start action. Independent visual review passed target/companion pagination, Sharing On and approved-sharing pagination without a fit blocker.

**Start was never clicked for this fixture.** Its checked `torrent-review-only` destination remained uncreated, including after cleanup. These are metadata/control checks, not peer-transfer or upload evidence.

## Limits

No public ROM/game/BIOS payload or successful payload completion is claimed. The owned lifecycle source has a pre-network size guard; the final mixed run stopped before queue records; torrent metadata was never started. Native checks cover the changed integration. The pass did not repeat every region/provider permutation; automated semantic/integrity tests and earlier provider qualification complement these interactions.

## Cleanup

After independent visual approval, the final QA app's identity was checked against its owned binary, then stopped. Its process and own Xvfb server were verified exited. The earlier e28cb01 QA app/server had already exited. No QA app/display was intentionally left running.

The review-only torrent destination remained absent; final app logs had no panic match. The unrelated pre-existing Windows desktop process remained running. No unrelated runtime, source worktree or user collection was removed. No release or installed preview was produced.
