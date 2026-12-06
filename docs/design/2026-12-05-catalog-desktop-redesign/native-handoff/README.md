# Automatic Handoff qualification — issue #150

Qualified on 2026-12-06 for [#150](https://github.com/zevarix/retro-fetcher/issues/150), within the catalog/multi-DAT redesign [#145](https://github.com/zevarix/retro-fetcher/issues/145). This records the native Handoff result and its lifecycle boundaries. Final cross-screen and platform acceptance remains [#109](https://github.com/zevarix/retro-fetcher/issues/109).

## Exact source and environment

| Item | Identity |
| --- | --- |
| PR | [#161](https://github.com/zevarix/retro-fetcher/pull/161) |
| Base | `1601dbbf173062d836cf7edba965f4d2e2c27d05` |
| Final built/tested source | `a3e86bb00c0e9129ce207a38dbbc3a87bfe72b9d` |
| Earlier supplemental capture source | `cbab623a766162044e168a43fae6bd0958dd5aa9` |
| RCS consulted | `ad3eac4002dc3d512518582f5dd82dfeeae40b25` |
| Taste reference | [Leonxlnx/taste-skill at 952435f](https://github.com/Leonxlnx/taste-skill/blob/952435f63acece7d2fcb4b4d3c1786c1c43603e0/skills/taste-skill/SKILL.md), adapted to native GPUI |
| Native runtime | Ubuntu 26.04 x86_64 under WSL; isolated Xvfb display; software Vulkan; Rust 1.100.1 |
| Captured content sizes | 1280 × 800 and 1000 × 680 |
| Final Linux desktop binary SHA-256 | `17b9bc7b88db84971542cb8d74a7ac8cffa9327fdf1db323a129a69635804feb` |
| Final Linux CLI binary SHA-256 | `8c37583826e5941f9a601c21b2b9caee7e195589e532777fe64023496f8226ac` |

Every `final-*.png` was captured from the final built source above. The later PR evidence commits change only this documentation, its manifest and PNGs. Earlier supplemental captures are explicitly identified below; their source differs by one Activity caption line, not by Handoff, verification, recovery or layout behavior. The current caption is “Recorded outcomes. Handoff checks the files currently present.”

[screenshots.json](screenshots.json) records the source revision, state, dimensions, theme and SHA-256 of every retained PNG. Images were captured directly from the native window, copied without image transformation, and individually checked during visual review. Synthetic fixture payloads and build outputs are not committed.

## Design reference and intentional corrections

The exact supplied [HTML](../original.html) is pinned at `78a6611d4363eb670abad40ccf0ae7365d8265a3`, with SHA-256 `e6235a32c6a3a3813129d8a2a0dffe273a68970b9cf9743e3d2f15bd4e4c8a17`. Screen 9 partial/full/empty and screen 8's next action were inspected before implementation. The six settled screen 9 captures preserve those scenarios in both themes; [Handoff reference provenance](../reference-renders/handoff-reference-provenance.json) records their source and capture details.

| Reference scenario | Light | Dark |
| --- | --- | --- |
| Partial | [Light reference](../reference-renders/screen-09-partial-light.png) | [Dark reference](../reference-renders/screen-09-partial-dark.png) |
| Full | [Light reference](../reference-renders/screen-09-full-light.png) | [Dark reference](../reference-renders/screen-09-full-dark.png) |
| Empty | [Light reference](../reference-renders/screen-09-empty-light.png) | [Dark reference](../reference-renders/screen-09-empty-dark.png) |

The native implementation follows the approved typography, restrained palette, spacing and hierarchy. Its specific corrections are:

- The shared light/dark control stays at the bottom left, as directed by the owner. It remains reachable outside the scrolling content.
- Full means all requested components are currently verified: a nonzero verified count and zero remaining. The prototype's “Complete” scenario still has three remaining components and is not used as the semantic definition.
- The approved run, catalog identities, versions and original DAT digests come from the saved run. The selected editable draft does not redefine that run.
- Copy and Open use the qualified folder returned by the verifier—`.retro-fetcher/verified` for these desktop fixtures. Existing legacy workspace layouts retain their own qualified `verified` folder. The visible download destination still contains the original files and is not substituted for the qualified extracted-member tree.
- Catalog results use a scrollable, bounded 40-catalog page, with the header, actions and pager retained outside it.
- Guidance names the existing Retro Distro source/scan/hash/Archive Draft review. A ready Handoff does not perform or authorize an import.

## Required native state matrix

All twenty cells below are from final source `a3e86bb`. The ready states expose Copy/Open; empty, checking and error states do not expose a qualified folder action.

| State | Light 1280 × 800 | Dark 1280 × 800 | Light 1000 × 680 | Dark 1000 × 680 |
| --- | --- | --- | --- | --- |
| Empty: 0 verified, 6 remaining | [02](final-02-empty-light-1280.png) | [01](final-01-empty-dark-1280.png) | [03](final-03-empty-light-1000.png) | [04](final-04-empty-dark-1000.png) |
| Partial: 2 verified, 4 remaining | [07](final-07-partial-light-1280.png) | [08](final-08-partial-dark-1280.png) | [06](final-06-partial-light-1000.png) | [05](final-05-partial-dark-1000.png) |
| Full: 6 verified, 0 remaining | [19](final-19-full-light-1280.png) | [20](final-20-full-dark-1280.png) | [18](final-18-full-light-1000.png) | [17](final-17-full-dark-1000.png) |
| Checking: current relative file visible | [23](final-23-checking-light-1280.png) | [21, automatic reopen](final-21-automatic-checking-dark-1280.png) | [24](final-24-checking-light-1000.png) | [25](final-25-checking-dark-1000.png) |
| Error: changed file rejected | [10](final-10-error-light-1280.png) | [09](final-09-error-dark-1280.png) | [11](final-11-error-light-1000.png) | [12](final-12-error-dark-1000.png) |

![Full Handoff, dark, 1280 × 800](final-20-full-dark-1280.png)

![Partial Handoff, light, 1280 × 800](final-07-partial-light-1280.png)

## Lifecycle and integrity observations

### Automatic completion, recovery and Stop

The ordinary **Start download** path was exercised separately from recovery. A saved three-catalog/six-component draft was loaded, a different owned destination was checked, and Start was selected. [Start-ready](final-35-start-ready.png) leads to [Activity already reporting Handoff checked: 6 verified, 0 remaining](final-36-start-auto-activity.png), before selecting View Handoff. [The resulting Handoff](final-37-start-full-handoff.png) names `run-start`, has 2/0 for each catalog, and uses that run's qualified root.

A separate reopened destination began [empty](final-14-success-before-resume.png). Its [reviewed six-component recovery](final-15-success-resume-review.png) completed, and [Activity reported 6/0 automatically](final-16-success-auto-activity.png), before navigation. This is the full-state matrix fixture.

A real in-progress recovery was then stopped after the small component verified while the 1 GiB component was preparing. [Before Stop](final-43-download-before-stop.png), Activity showed one verified and one pending component. [After Stop](final-44-stop-auto-activity.png), the larger component was Stopped and Activity already reported a fresh 1/1 Handoff result. [View Handoff](final-45-stop-partial-handoff.png) showed the correct `run-stop` root, 1/0 for the small catalog and 0/1 for the large one. Thus the transfer's cancelled token does not poison the subsequent useful partial qualification.

### Run identity and editable drafts

Switching away from the partial run to another owned empty destination [cleared the old ready actions](final-13-switched-run-empty.png). Reopening the two-catalog large-file fixture launched qualification automatically.

Selecting the [small companion catalog](final-31-selected-companion-catalog.png) left [Handoff attached to the entire approved two-catalog run](final-32-handoff-keeps-approved-batch.png). Loading a [new three-catalog draft](final-33c-new-draft-loaded.png) also [retained the old approved run's exact identity and 2/0 result](final-34-new-draft-keeps-run-identity.png). The sidebar honestly reflects the editable draft; the Handoff heading identifies the approved run independently.

The GUI tests additionally cover rejecting obsolete check results by exact run key and unique inspection attempt, including a later request with the same folder/fingerprint. This protects asynchronous progress and completion from overwriting a newer request.

### Changed and missing files, Copy and Open

Handoff counts describe the completed qualification; they are not a continuous filesystem watch. Recheck, Copy and Open obtain fresh qualification.

With a ready result displayed, an owned verified file was changed to different bytes. Selecting Copy launched fresh qualification, reported the hash failure, removed ready actions and left the X11 clipboard sentinel unchanged. The final-source error matrix records that result. Restoring the original owned bytes made the result recoverable through Recheck.

In the earlier `cbab623` fixture, deleting the only qualified file changed the result to [0 verified / 6 remaining](15-empty-light-1000.png), even though the run retained its recorded outcomes. No stale root action survived. The fixture was restored afterward.

A successful native Copy placed exactly the qualified internal folder on the actual X11 clipboard. A successful Open requalified and dispatched that same folder to the OS-opening boundary. For isolation, the QA process used a local `xdg-open` recorder; its argument was inspected. This proves the dispatched target, not the appearance or behavior of an interactive file-manager window.

### Retry and retained Activity history

The earlier source's [failed-only recovery review](21-retry-failed-review.png) contained the eligible failed row. After applying it, [Activity automatically reported 2 verified / 4 remaining](22-retry-auto-activity.png) before navigation, and [Handoff showed the same exact per-catalog result](23-retry-auto-handoff.png). The already verified internal and visible files retained both their hashes and modification times.

[Activity diagnostics before](19-activity-diagnostics-before.png) and [after returning from Handoff](20-activity-diagnostics-after.png) are byte-identical PNGs. The later populated [post-retry history](24-retry-history-after-handoff.png) also remained available. Handoff qualification preserves the run's queue and recorded history.

### Long checks, cancellation, scrolling and pagination

A 1 GiB zero-filled owned file made current-file hashing observable. Reopening produced the checking state, which displayed the current relative filename, disabled Recheck, retained Back/Stop/theme controls and exposed no qualified folder action. Stopping that check produced the [explicit stopped state](final-26-check-stopped.png). Recheck subsequently completed successfully.

The user could navigate to [Browse during a check](final-27-browser-during-check.png); its admission control correctly reflected the busy operation. [After Stop](final-28-browser-after-stop.png), the busy message cleared in the same view. This exercises synchronization at both check start and completion.

The compact catalog panel scrolls to the final catalog's complete digest in [light](16-partial-scrolled-light-1000.png) and [dark](17-partial-scrolled-dark-1000.png), preserving its offset across the theme change. Header/actions/pager and bottom-left theme remain reachable.

A 42-catalog/84-component owned fixture displayed [catalogs 1–40](final-38-pager-first.png), then [41–42](final-39-pager-second.png). [Changing theme](final-40-pager-theme.png) retained that page and its identities. Long names remained readable alongside the per-catalog counts.

## Owned fixtures

All names, metadata and payloads used for these Handoff scenarios are owned synthetic fixtures. Small payloads are three bytes; the larger observation fixture is zero-filled. Cached payloads exercise the real executor and publication/verification paths without a provider payload download. There is no new live-throughput, peer telemetry or remote-provider success claim here.

| Fixture | Approved plan SHA-256 | Relevant result |
| --- | --- | --- |
| Partial, 3 catalogs / 6 rows | `59ff58fb6e37c650fb7f7db0509248c75dd3656501f9dffa3649cdb2aaf55661` | Recorded outcomes initially: 1 verified, 1 failed, 1 stopped, 3 unresolved; failed-only retry produces qualified Handoff of 2 verified / 4 remaining |
| Success, 3 catalogs / 6 rows | `4f1c18b83df9569902c4643ccf3f52ca913328df2faf726bbb28b03d092fefc7` | Recovery and ordinary Start each reach 6/0 in different destinations |
| Empty, 3 catalogs / 6 rows | `6e8dd1f2ed9f0928ad18d6a37a7b09deef7cace5876310705cc6b8aa94f363b2` | 0/6 with 0/2 per catalog |
| Checking, 2 catalogs / 2 rows | `02b27a9e2fc01d9efd86e69dd524c1aa421e71c0d2ba622ae168cb9a7f820e68` | Large and small components both verified; observable check and cancellation |
| Stop, 2 catalogs / 2 rows | `4e748042f0d1eda77a4bb7426b4188181ccbb43a484b37875ad9a56b0e28a915` | Small component first; Stop leaves useful 1/1 handoff |
| Long list, 42 catalogs / 84 rows | `79034aaeda7e998cc8365832d40f38088251a41c68dfb7f2021a0d4253b2f938` | 0/84; two bounded pages |

These are separate, deliberately scoped observations. They do not constitute the parent's still-required end-to-end run with at least three real supported DATs from distinct systems.

## Automated validation and review

On Windows 11 x64, Rust 1.100.1, all four commands passed at final source `a3e86bb`:

```text
cargo +1.100.1 fmt --all -- --check
cargo +1.100.1 test --workspace --locked --offline -j4 -- --test-threads=4
cargo +1.100.1 clippy --workspace --all-targets --locked --offline -j4 -- -D warnings
cargo +1.100.1 build --workspace --locked --offline -j4
```

The workspace reported **399 tests passed**: 338 core, 6 integration and 55 GUI. Two existing declared-ignored core tests remained ignored; there were no failures. The retained runner exit status was zero. Local log SHA-256 identities:

| Log | SHA-256 |
| --- | --- |
| Formatting | `e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855` |
| Tests | `3322cb5e6f9b688ed5a568c3140ebc0bba1916a64a4e88ec5bdaf62eab1dfec1` |
| Strict Clippy | `ba6e5c1a1ce943b5c86b0407757ae1bb50de89facd8b0a303cf4cbcabe6e9e67` |
| Build | `b4582d93bbebc80ff7beb2f9410bdf6a234236cafd9306797ef49267352b6dae` |

Final Linux desktop and CLI builds also passed. The focused Linux command below passed **10 Handoff tests**, including the Unix link-rejection test, at `cbab623`. The core source is identical at final `a3e86bb`.

```text
cargo +1.100.1 test --locked --offline -j4 -p retro-fetcher --lib handoff -- --test-threads=4
```

Focused core tests cover empty/partial/full transitions, corrupt and missing files, exact identity/counts, cancellation before/during inspection, changed approval/fingerprint, unrelated outputs, legacy empty-result behavior and Unix link rejection. GUI tests cover check state, exact-run/attempt matching and qualified folder availability.

The author reviewed the integrated diff and lifecycle; an independent reviewer traced the verification, exact-run identity, cancellation, recovery hooks and view. Early Catalog Browser availability findings were fixed at both check start and completion before final validation. A separate visual reviewer inspected all affected state families and the final Start/Stop/pagination evidence; no concrete issue remained. The exact final review, evidence-only diff confirmation and integration record belong to PR #161.

## Limits and continuation

This is native Linux/WSL visual and interaction evidence, plus Windows compilation, automated tests and static analysis. It is not interactive Windows or macOS acceptance. No Retro Distro import, archive mutation, installation, release or deployment was performed. Open was checked at its OS dispatch boundary as described above. Existing destination/publication regression coverage and the preserved earlier files support the clean-visible-output contract.

Issue #109 retains the full cross-screen keyboard/focus/theme persistence matrix, platform qualification, previous Internet Archive/Settings regressions, and the one complete workflow across at least three real supported DATs. Continue from current GitHub state and the parent's active checkpoint; do not treat these fixtures or screenshots as authority to alter user collections.
