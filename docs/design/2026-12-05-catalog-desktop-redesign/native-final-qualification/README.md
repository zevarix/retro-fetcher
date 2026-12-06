# Native desktop redesign qualification — #109

The available native qualification passes on application source **5a78b43967c3209acbc6d1dedfb1ea63bf910754**. The continuous three-catalog workflow completed explicit source review, Start, Stop, normal close/reopen, remainder-only Resume, an intentional HTTP failure, failed-row retry, and automatic Handoff. The final result is **3 verified, 0 failed, 0 remaining**. Independent file checks confirm every output against the original DAT identity, with previously verified files and history preserved.

Two reproduced lifecycle defects were corrected: catalog admission could remain disabled after a picker closed or a recovery review finished while Browse catalogs stayed selected. The final native checks restore admission in place and preserve the user's catalog choice.

This report qualifies the available **Linux/X11 native runtime** and the exact Windows build/test gates. It does not assert current interactive Windows or macOS acceptance. Integration is tracked in [PR #162](https://github.com/zevarix/retro-fetcher/pull/162); its review binds the final documentation HEAD to the tested application source. Release and installed-preview publication remain separate.

## Source, review and evidence identity

| Item | Identity |
| --- | --- |
| Owning work | [#109](https://github.com/zevarix/retro-fetcher/issues/109), under [#145](https://github.com/zevarix/retro-fetcher/issues/145) |
| Integration base | a9213d1625b8d32370b1009cf388737ce1d5bbbd |
| First lifecycle correction | c3876213aeae3f2408a5f7192a36068dfd3a42dc |
| Final application source | **5a78b43967c3209acbc6d1dedfb1ea63bf910754** |
| Captures snapshot | **5de25d036f7ab53386abb82cf21833718f28665b**, from work/109-native-evidence |
| RCS revision consulted | [ad3eac4002dc3d512518582f5dd82dfeeae40b25](https://github.com/zevarix/rust-coding-standards/commit/ad3eac4002dc3d512518582f5dd82dfeeae40b25) |
| Author review | Exact application diff self-review completed |
| Independent review | **PASS at 5a78b43967c3209acbc6d1dedfb1ea63bf910754**; the recovery completion finding was fixed before that review |
| Integration record | [PR #162](https://github.com/zevarix/retro-fetcher/pull/162), including the exact final base/head and review |

[Exact application comparison](https://github.com/zevarix/retro-fetcher/compare/a9213d1625b8d32370b1009cf388737ce1d5bbbd...5a78b43967c3209acbc6d1dedfb1ea63bf910754)

The application source remained unchanged throughout the final runtime sequence. A later documentation-only commit does not change the source identity recorded in the binaries, validation or screenshots. Earlier captures are labelled with their actual a9213d1 or c387621 source; they are not relabelled as final-build evidence.

The accompanying records separate the claims:

- [manifest.json](manifest.json): selected original PNG bytes, hashes, source revision, viewport, theme and claim mapping.
- [validation.json](validation.json): exact-source gates, test totals, binary identities, review and runtime closeout.
- [transfer-verification.json](transfer-verification.json): sanitized Stop/Mixed/Final evidence, preservation, native export, Copy/Open and the metadata-only empty-output check.
- [fixture-provenance.json](fixture-provenance.json): public catalog metadata, unchanged record identity, upstream revision, expected digests and publisher evidence. No ROM payload bytes are included.

## Reference and implementation scope

The approved reference is [original.html at 78a6611d](https://github.com/zevarix/retro-fetcher/blob/78a6611d4363eb670abad40ccf0ae7365d8265a3/docs/design/2026-12-05-catalog-desktop-redesign/original.html), read with its [screen map and implementation corrections](https://github.com/zevarix/retro-fetcher/blob/78a6611d4363eb670abad40ccf0ae7365d8265a3/docs/design/2026-12-05-catalog-desktop-redesign/README.md). The owner's **bottom-left sidebar theme control** explicitly supersedes the prototype's top-left placement.

Taste guidance was consulted at [952435f63acece7d2fcb4b4d3c1786c1c43603e0](https://github.com/Leonxlnx/taste-skill/blob/952435f63acece7d2fcb4b4d3c1786c1c43603e0/skills/taste-skill/SKILL.md). The review applied its native-relevant principles: consistent typography and spacing, restrained emphasis, useful density, visible focus, coherent light/dark controls, and continuity during state changes. HTML renders remain reference material, not native acceptance evidence.

The final code change is narrow: 19 insertions and 4 deletions across gui/src/window.rs and the batch, batch_flow, batch_recovery, handoff and recovery helpers. Existing operation/admission synchronization is called at the missing lifecycle transitions. No parallel busy-state mechanism was added. The change was reviewed through the actual callbacks and failure/completion paths.

The implementation keeps the reference's warm light surfaces, charcoal sidebar, restrained red accents and readable dark palette, with native controls and actual data. Compact tables elide long labels; the selected-row inspector exposes the full name and relevant identity. The shell, footer, current catalog/run context and theme action remain reachable while content scrolls.

## Reproduced defects and final native regression checks

### Picker cancellation

At a9213d1, [baseline-03](baseline-03-browse-after-cancel.png) shows a settled Ready footer while Browse still displays the busy admission explanation after the picker has closed. At c387621, [fixed-02](fixed-02-browse-after-cancel.png) restores Add 1 without leaving Browse, retaining the picked catalog.

The final-source check repeats the real native cancellation at 1000×680: [pending picker](final-shell-15-native-picker-pending.png) → [native cancellation settled](final-shell-16-native-cancel-restored.png). **Escape dismisses the native Linux chooser; Add 1 returns immediately**, and the selected/picked ACT catalog and list position remain intact.

The app's separate **Cancel picker** button is compiled only for macOS through cfg!(target_os = "macos"). It was not activated on Linux, and this report makes no such claim. Any earlier macOS cancellation observation retains its original source/runtime scope.

### Recovery-review completion

At c387621, [the settled recovery review](recovery-before-08-stale-after-review.png) reports “Retry remaining: 0 ready, 5998 blocked” but leaves Browse disabled. At final 5a78b43, [the corresponding settled view](recovery-fixed-12-admission-restored.png) clears the busy explanation and enables Add 1 in place. [The next action](recovery-fixed-13-catalog-added.png) actually admits the picked Apricot catalog.

The bounded reproduction copied an existing owned 6,000-row fixture and expanded only a report in the copy. It prepended 277,309 exact repetitions of one complete, identity-valid verified record before the unchanged original report. The later report, approved plan, row identities and effective outcomes were unchanged. Aggregate history was 134,219,675 bytes, below the reader's 512 MiB bound. Read-only status completed in 0.240 s for the original and 2.979 s for the expanded copy; normalized results were identical. This supplied a genuine interval for navigating into Browse during review.

The 0-ready result was expected under the isolated source preferences used for this reproduction. It qualifies completion/admission behavior, not transfer execution. The separate real network run below supplies the execution proof.

## Exact-source validation

All local gates used Rust **1.100.1**, a clean tracked source tree, and final application revision **5a78b43967c3209acbc6d1dedfb1ea63bf910754**.

| Gate | Command | Result |
| --- | --- | --- |
| Formatting | cargo +1.100.1 fmt --all -- --check | Exit 0 |
| Workspace/all-target tests | cargo +1.100.1 test --workspace --all-targets --locked --offline -j4 -- --test-threads=4 | Exit 0 |
| Strict Clippy | cargo +1.100.1 clippy --workspace --all-targets --locked --offline -j4 -- -D warnings | Exit 0 |
| Windows CLI and desktop build | cargo +1.100.1 build --locked --offline -p retro-fetcher -p retro-fetcher-desktop -j4 | Exit 0 |
| Linux CLI and desktop build | cargo +1.100.1 build --locked --offline -p retro-fetcher -p retro-fetcher-desktop -j 4 | Exit 0 |

| Test group | Passed | Failed | Ignored |
| --- | ---: | ---: | ---: |
| Core | 338 | 0 | 2 existing |
| Integration binaries | 6 (2 + 2 + 2) | 0 | 0 |
| GUI | 55 | 0 | 0 |
| **Total** | **399** | **0** | **2 existing** |

These are local gate results; no GitHub CI result is inferred. The Linux binaries embed the same exact source revision. Their SHA-256 identities are:

| Artifact | SHA-256 |
| --- | --- |
| Desktop | 45958e8f1390767e21ce8436a6b995a6cc5632da1a6941bd6abd89663e54c5c2 |
| CLI | dd9e9d7b3602c9ebfd712e82fc1d0503ffa7f1fda05b67cbc33711ae66c27555 |

Final closeout rechecked both hashes unchanged. The app exited normally through WM_DELETE, its last stderr file contained zero bytes, and the task-only proxy stopped. The persisted theme at closeout was Light. Gate log hashes and the closeout receipt are recorded in [validation.json](validation.json).

## Catalog qualification: two separate scopes

### Complete real-mirror metadata intake

The [full mirror overview](mirror-01-overview-light-1280.png) admits **three complete catalogs totaling 1,452 components**, with zero selected payload sources:

| Catalog | Components | Displayed mirror version |
| --- | ---: | --- |
| Redump — 3DO Interactive Multiplayer | 1,338 | 2026-11-25 23-19-10 |
| No-Intro — ACT – Apricot PC Xi | 11 | 20211125-165629 |
| No-Intro — APF – Imagination Machine | 103 | 20220416-042756 |
| **Total** | **1,452** | |

This is metadata intake/review, not a transfer of those collections. A separate unsupported MAME 32x catalog remains visibly failed and retryable while supported catalogs are admitted: [partial admission](fixed-06-mirror-partial-admission-dark.png).

On the full 1,338-component 3DO catalog, the [Dark page-two view](mirror-06-page2-scrolled-dark-1000.png) and [Light view after switching](mirror-07-theme-retains-page-selection-scroll-light.png) preserve rows 201–400, the scrolled table, selected row 202 and the D no Shokutaku disc-2 details. These captures retain their actual c387621 revision.

The final-source browser separately refreshes **1,202 catalog entries** in [Light](final-shell-13-browse-light.png), retains a picked catalog in [Dark](final-shell-14-browse-picked-dark.png), and passes the final native cancellation sequence above.

### Three real one-record exports for bounded transfers

The transfer scenario uses **three supported one-record Logiqx exports** derived from actual upstream DAT records. Their original game/ROM names, sizes, CRC32, MD5 and SHA-1 are unchanged. They are not three unmodified full mirror catalogs. Upstream Libretro revision: **5be9953e8eeb78db39ae269e8db40aadb03843f0**.

| System and record | Expected raw bytes | Export SHA-256 |
| --- | ---: | --- |
| Game Boy — Tobu Tobu Girl (World) | 262,144 | fbbbf8690f3f23243adb174725cf8fa1ec765ba3ce4a3fdcbe0b54c0d8ce4e6c |
| Game Boy Color — Tobu Tobu Girl Deluxe (World) (GB Compatible) | 262,144 | 9dda9ca3994e4b229ce8878a7467e3c1e3525257f32a40cec4e21d34f9ae4921 |
| Game Boy Advance — Celeste Classic v1.2 | 5,418,424 | a1ddaf5d76c1bd14919896c39d5f92c73610271f49d72c9c31dac9e06d879b2f |

GB/GBC use the production EdgeEmu adapter and ZIP metadata review. The [GB candidate](transfer-07-gb-edge-review.png), [checked/selected GB source](transfer-08-gb-zip-checked.png), and [GBC review](transfer-10-gbc-review.png) show the real review state. A ZIP-member name containing “Homebrew” does not replace the original DAT's output name containing “Unl.”

GBA uses the developer's [public v1.2 release asset](https://github.com/JeffRuLz/Celeste-Classic-GBA/releases/tag/v1.2) through the Custom HTTPS manifest adapter. The initial manifest deliberately selects a missing URL, and the eventual repair changes only that URL while preserving asset identity and expected hashes.

A process-only loopback CONNECT proxy paces approved connections so Stop and progress are observable. It does not intercept TLS or alter trust stores. Its counters are encrypted transport bytes, not payload-byte measurements or a throughput benchmark. Publisher evidence and the full metadata/expected-digest chain are recorded in [fixture-provenance.json](fixture-provenance.json). Payloads remain local; no general redistribution licence is inferred for the Celeste release.

## Continuous three-catalog native workflow

### Start, destination protection and Stop

The reviewed batch contains three catalogs and three selected files. An occupied folder is rejected before Start, with a clear explanation and disabled action: [destination protection](transfer-18-occupied-protected.png). Its unrelated 48-byte sentinel remains unchanged through the qualification. The first Check folder on the fresh destination does not create the run output before Start.

After explicit Start, [live wide Activity](transfer-21-live-light.png) shows actual transfer samples and the batch advancing while the selected GB row remains selected. The selected result and inspector are not displaced by progress in another row.

[Stop](transfer-22-stopped-result.png) yields **1 verified, 1 stopped, 1 pending/not attempted**. The Stop snapshot freezes:

- A 4,143-byte approved plan with three catalog identities.
- Plan-file SHA-256 and approved fingerprint both **3dca1a7fea4b87565bbcf4e877c7f4006a3d03225e22554ccf0d1f932b72770a**.
- A verified 262,144-byte GB output, with matching internal/published copies and all original DAT digests.
- **81,549 of 94,387 GBC archive bytes**, plus valid resume metadata. The retained bytes match the original ZIP prefix, and no unverified GBC output is published.
- No GBA receipt or published output. Its pending state means selected but not attempted, not a fabricated transfer receipt.

Automatic Handoff checks the current files and reports **1 verified, 2 remaining**. [Compact inner scrolling](transfer-25-handoff-compact-scrolled.png) reaches the last catalog while the authoritative verified-root action, result counts and theme control remain accessible.

### Reopen and remainder-only Resume

The app closes normally and restarts. Reopening the saved workspace restores the [same stopped outcomes](transfer-31-reopened-activity.png). The [Resume review](transfer-32-resume-review.png) presents exactly **2 eligible components, 1 recorded verified result preserved, 0 blocked** in the original approved destination.

[Resumed Activity](transfer-33-resume-live.png) starts GBC with its retained progress. The mixed snapshot then establishes:

- The approved plan, catalog export hashes and original outcome receipt are unchanged.
- GB has no new receipt; its internal and published path, size, hash, modification time and inode are unchanged.
- GBC advances to 94,387 archive bytes: **exactly 12,838 bytes remained**. Its verified raw output matches the original DAT identity, and its partial/resume sidecars are removed after success.
- One new EdgeEmu connection receives 17,212 encrypted bytes, fewer than the full 94,387-byte archive. Together with the receipt delta, this supports remainder-only resume. The proxy does not inspect HTTP Range headers.
- GBA records **HTTP 404**, zero downloaded bytes and no published output.

The resulting native state is **2 verified, 1 failed**. [Light failure diagnostics](transfer-42-failure-detail.png) and [Dark failure diagnostics](transfer-43-failure-detail-dark.png) show the same selected GBA row and scrolled explanation: “Custom HTTPS manifest returned HTTP 404 for the selected file.” The CSV result agrees. Automatic Handoff advances to **2 verified, 1 remaining**, shown in both [Dark](transfer-37-mixed-handoff-dark.png) and [Light](transfer-38-mixed-handoff-light.png).

[Sharing status](transfer-40-sharing-status.png) truthfully states that no approved torrent sharing is active in this HTTP session. No peer or upload result is fabricated.

### Explicit failed-row retry and completion

After the local manifest URL is repaired, [Retry failed review](transfer-45-retry-reviewed.png) limits execution to **1 eligible component**, preserves **2 recorded verified results**, and includes **0 blocked components**. Apply remains explicit.

The final retry runs in the compact layout:

| Capture | Viewport/theme | Actual observation |
| --- | --- | --- |
| [Compact live Dark](transfer-46-live-compact-dark.png) | 1000×680, Dark | GBA downloading; 236.2 KiB/s; 1.1 MiB received; ETA 00:17 |
| [Compact live Light](transfer-47-live-compact-light.png) | 1000×680, Light | Same selected row/inspector and scroll; 236.2 KiB/s; 2.1 MiB received; ETA 00:13 |

The theme switch retains the active run while progress continues. Earlier GB/GBC rows remain verified. The chart contains actual paced transfer samples.

[Final wide Activity](transfer-49-retry-complete.png) reports all three components verified, with **0 failed, unresolved, needs-review, skipped, pending or stopped**. Its footer already records automatic Handoff **3 verified, 0 remaining**. The done state is also readable in both compact [Light](transfer-57-done-compact-light.png) and [Dark](transfer-58-done-compact-dark.png).

### Independent byte and preservation result

The final snapshot verifies all six raw files: three visible outputs and their three authoritative internal counterparts. Each matches the original DAT size, CRC32, MD5 and SHA-1, plus the preserved payload SHA-256. The visible outputs total **5,942,712 bytes**.

| Original visible filename | Bytes | Verified SHA-256 |
| --- | ---: | --- |
| Tobu Tobu Girl (World) (Aftermarket) (Unl).gb | 262,144 | 5d3871cae77db2287807e8914fd21f76203e73aa3fec20955489d45cb4571d8f |
| Tobu Tobu Girl Deluxe (World) (GB Compatible) (Aftermarket) (Unl).gbc | 262,144 | 0a0e8018dbbc8d7f8cd99f05e7cdc7b4cc9e358ecfe9377ebfb2291a84c6e310 |
| Celeste Classic (v1.2).gba | 5,418,424 | 4463620519f9c60a435ef0a6fa2cca123409380881fb0d00c63f2daed0c4f85b |

The visible destination contains exactly those three original ROM names, with app state confined to its managed hidden directory. The final retry writes a new receipt for **GBA only**. GB/GBC files retain their hashes, modification times and inodes; prior receipts remain byte-identical. The separate sentinel is unchanged.

The approved plan fingerprint, all exported catalog hashes, source preferences and pacing remain unchanged. The manifest diff is exactly **files[0].url**; its asset identity and expected payload hashes are unchanged. This is recovery of the same approved row, not a regenerated plan or substituted payload.

| Attempt | GB | GBC | GBA |
| --- | --- | --- | --- |
| First Start, then Stop | Verified | Stopped at 81,549/94,387 archive bytes | Not attempted |
| Reopened Resume | Existing verified output preserved | Verified after 12,838 remaining archive bytes | Failed, HTTP 404 |
| Retry failed | Existing verified output preserved | Existing verified output preserved | Verified |

The corresponding receipts, original-source digests and normalized path relationships are in [transfer-verification.json](transfer-verification.json).

## Handoff, current-file truth and native export

### Complete Handoff and action checks

Complete Handoff is captured at 1280×800 in [Light](transfer-50-complete-handoff-light.png) and [Dark](transfer-54-complete-handoff-dark.png), and at 1000×680 in [Dark](transfer-55-complete-handoff-compact-dark.png) and [Light](transfer-56-complete-handoff-compact-light.png). Every catalog reports one verified and zero remaining; the overall state is Ready, **3 verified / 0 remaining**.

[Copy](transfer-51-handoff-copied.png), [Open](transfer-52-handoff-opened.png) and [Recheck](transfer-53-handoff-rechecked.png) each follow a current-file check. Direct clipboard readback and opener-dispatch readback identify the same authoritative internal verified root, rather than the visible download folder. Recheck again reports 3/0.

Open dispatch is recorded by a shim in this environment. **An actual file-manager window was not launched.** The UI's “sent to the system file manager” status is qualified by that observed harness boundary. Copy uses the actual clipboard.

### Historical receipts cannot qualify missing files

A second, explicitly prepared workspace contains **eight exact metadata files and zero payload files**: the original saved plan and fingerprint, three history receipts, and three CSV reports. It has no download cache, copied run lock or publication payload. Historical latest outcomes still record three verified rows.

The final native Handoff correctly reports **0 verified, 3 remaining**, with **Copy/Open absent**, in both compact [Dark](final-shell-18-no-current-verified-dark.png) and [Light](final-shell-19-no-current-verified-light.png). Each catalog reports zero current verified files. The complete original workspace and all six original outputs remain unchanged.

This is distinct from the no-approved-run state: it proves that an approved history containing verified outcomes cannot make missing current files actionable. The normalized metadata-copy record and original-file comparisons are in [transfer-verification.json](transfer-verification.json).

### Native portable plan export

[The native Save result](transfer-68-plan-exported.png) reports “Complete plan exported.” The actual saved file is **4,143 bytes**, contains root keys format, schema_version and catalogs, and contains all **three catalogs**. Its SHA-256 is **3dca1a7fea4b87565bbcf4e877c7f4006a3d03225e22554ccf0d1f932b72770a**, exactly matching the frozen approved plan.

This proof uses the saved file readback, not the appearance of a Save dialog. The export result is recorded in [transfer-verification.json](transfer-verification.json).

## Cross-screen visual, focus and state matrix

All rows marked final below use 5a78b43. Earlier evidence retains c387621 identity. Viewports are 1280×800 and 1000×680; the manifest records each PNG's actual dimensions and theme.

| Surface or behavior | Native evidence and observation |
| --- | --- |
| Browse catalogs / multi-pick | Final [Light catalog list](final-shell-13-browse-light.png), [Dark picked catalog](final-shell-14-browse-picked-dark.png), and final native-cancel restoration; current mirror count 1,202 |
| Combined loaded Plan | Final compact [Light](transfer-62-combined-plan-light.png) / [Dark](transfer-63-combined-plan-dark.png); all three catalogs and selected sources retained, current context and Review download reachable |
| Empty Plan | Final compact [Light](final-shell-01-empty-plan-light.png) / [Dark](final-shell-02-empty-plan-dark.png); clear catalog/open/reopen actions and explained disabled review |
| Discovery and selected review | Actual [candidate/ZIP review](transfer-07-gb-edge-review.png), [selected result](transfer-08-gb-zip-checked.png), and final compact selected GBC details in [Dark](transfer-64b-selected-details-dark.png) / [Light](transfer-65-selected-details-light.png); long original name remains readable in details |
| Download setup / content scrolling | Final compact [Dark](transfer-60-download-compact-scrolled-dark.png) / [Light](transfer-61-download-compact-scrolled-light.png); last catalog reached by inner scrolling, destination and fixed action/footer retained |
| Activity live | Wide actual transfer and compact [Dark](transfer-46-live-compact-dark.png) / [Light](transfer-47-live-compact-light.png); real speed, ETA, current source and progress preserved across theme switch |
| Activity failed | Final compact [Light](transfer-42-failure-detail.png) / [Dark](transfer-43-failure-detail-dark.png); actual HTTP failure, selected row, diagnostics scroll and retry actions retained |
| Activity done | Final wide completion plus compact [Light](transfer-57-done-compact-light.png) / [Dark](transfer-58-done-compact-dark.png); all outcome counts and View Handoff remain readable |
| Activity empty | Final compact [Dark](final-shell-03-empty-activity-dark.png) / [Light](final-shell-04-empty-activity-light.png); no approved run, zero counts and a Go to Plan action |
| Handoff partial / complete | Actual current-file progression 1/2 → 2/1 → 3/0; partial and complete both themes, complete both sizes, and real compact inner scrolling |
| Handoff without approved run | Final compact [Light](final-shell-05-empty-handoff-light.png) / [Dark](final-shell-06-empty-handoff-dark.png); clear workspace/Plan route and disabled unavailable actions |
| Approved run with no current verified output | Final compact [Dark](final-shell-18-no-current-verified-dark.png) / [Light](final-shell-19-no-current-verified-light.png); 0/3, no Copy/Open despite historical verified receipts |
| Settings | Final compact [Dark](final-shell-07-settings-dark.png) / [Light](final-shell-08-settings-light.png), and lower reference content in [Light](final-shell-09-settings-bottom-light.png) / [Dark](final-shell-10-settings-bottom-dark.png); source choices, Save state and shell remain coherent |
| Internet Archive | Final compact [Dark](final-shell-11-archive-dark.png) / [Light](final-shell-12-archive-light.png); no-DAT guidance and disabled suggestions are clear. Earlier [invalid input](archive-02-invalid-input-light-1000.png) remains editable and gives the expected syntax |
| Invalid plan input | Earlier [failed open](fixed-11-invalid-plan-preserves-three.png) retains the three-catalog plan and readable error |
| Theme keyboard activation | Final [Space → Light](keyboard-theme-space-light.png), [Enter → Dark](keyboard-theme-enter-dark.png); visible theme-button focus ring, unchanged review/path/scroll |
| Larger-list state continuity | Earlier full-mirror [Dark page/selection](mirror-06-page2-scrolled-dark-1000.png) → [Light](mirror-07-theme-retains-page-selection-scroll-light.png); page, selected row and table scroll retained |
| Preference persistence | Earlier [saved source preferences](resumed-06-settings-saved-dark.png) are present in the final Settings view after normal process restart |

Native Tab/Shift+Tab traversal reaches the persistent shell/theme controls; Space and Enter activate the theme button. The bottom-left control names its target action, states the current theme, and remains visible independently of main-content scrolling. Screenshots support the visible focus and continuity claims; they are not a claim of a separate screen-reader audit.

## Evidence exclusions and retained limits

The curated manifest excludes failed or mislabelled attempts:

- mirror-08-theme-space-focus-dark.png and mirror-09-theme-enter-light.png are identical Light frames with the ROM table focused. They are not theme-keyboard proof.
- Early recovery-fixed-01 through recovery-fixed-04 attempts precede the correct loaded workspace. The report uses the settled before/after and successful follow-on action.
- transfer-28-folder-picker.png and transfer-29-folder-navigated.png are not successful workspace-selection proof.
- transfer-14/15/16 keyboard attempts, transfer-66/67 Save-dialog setup, final-shell-17-picker-plan-controls.png, and every final-shell picker-attempt/step/parent frame are not successful activation/export/cancellation proof.
- Filenames alone do not establish an action. The actual saved export, recorded outcomes, clipboard, file comparisons and selected final captures supply those claims.

The remaining scope limits are explicit:

- Current native evidence is the actual GPUI app on Linux/X11 under Ubuntu 26.04 in WSL/Xvfb with software Vulkan. Windows local gates pass at exact source, but no current interactive Windows result is claimed.
- No current macOS or Apple Silicon interactive result is claimed. Prior Intel Mac behavior and any macOS-only app Cancel control observation retain their older revision/runtime scope.
- The HTTP homebrew run does not qualify live torrent peers, upload or broad collection transfer. Owned 3,000/6,000/60,000-row exercises retain their measured scope; they do not establish many-physical-file torrent scaling. The inherited TorrentActivity member-map snapshot caveat remains.
- Earlier valid Archive item/exact-file routes, native CSV export, both paging directions, region and torrent review remain traceable to their original issue/child acceptance records. This final session adds current shell/theme/empty/error, source review, portable-plan export and continuous recovery evidence; it does not relabel historical platform checks.
- Handoff Open qualifies dispatch to the correct currently checked root, not an actual file-manager launch. No Retro Distro import, archive equivalence or reclaim operation was performed.
- No installed preview, release or deployment is part of this qualification. Human product/visual sign-off remains distinct from the technical evidence.

Three minor copy observations remain: “Retry 1 picks” in the failed catalog tray, “1 review rows” in combined Plan, and “1 components” in retry review. Their counts and action scopes are correct. No unresolved blocking defect was found in the reviewed exact-source workflow.

## Integration record

The runtime work and source review are complete within the platform limits above. [PR #162](https://github.com/zevarix/retro-fetcher/pull/162) records the exact final base/head, author and independent review, and application-input equivalence. The application qualification remains bound to **5a78b43967c3209acbc6d1dedfb1ea63bf910754**; later changes in this PR contain only this evidence and its index link.
