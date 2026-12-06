# Activity queue and recovery — native qualification

Issue [#149](https://github.com/zevarix/retro-fetcher/issues/149), parent [#145](https://github.com/zevarix/retro-fetcher/issues/145). Qualification date: 2026-12-06 (America/Phoenix).

## Identity and scope

- Base: `522df9ae77e5a14520aca529bb2a4dc17c2948bd`.
- Final tested implementation: `4f3c2a489866a22a55c1c34742212a29cb641bf4`.
- Earlier recovery interaction captures: `f28e26dc6f1895ae0bbcc203193a5ddae3b2432a`; those files are explicitly grouped under `prior-source-f28/` below. Later changes correct preview replacement, resize rendering, recorded-history wording, and live completed file bytes. They do not change the retry executor exercised by those earlier captures.
- RCS consulted: `ad3eac4002dc3d512518582f5dd82dfeeae40b25`.
- Design reference: [original HTML at its pinned commit](https://github.com/zevarix/retro-fetcher/blob/78a6611d4363eb670abad40ccf0ae7365d8265a3/docs/design/2026-12-05-catalog-desktop-redesign/original.html), screens 6–8 in both themes. Untouched renders are in [reference-renders](../reference-renders/). Taste guidance was read at `Leonxlnx/taste-skill@952435f63acece7d2fcb4b4d3c1786c1c43603e0` and adapted to the native desktop.

The screenshots are actual GPUI windows running under isolated Linux/X11 on Ubuntu 26.04/WSL, with Rust 1.100.1 and software rendering. They are not HTML prototype renders. The supported 1280 × 800 and 1000 × 680 sizes were exercised. The theme toggle remains at the bottom left. Windows qualification here is compilation and Rust tests, not a Windows UI claim. No macOS qualification, release, installation, or deployment is claimed.

## Final executable identities

| Artifact | SHA-256 |
| --- | --- |
| Linux desktop | `5e2772b5039c7f39169fa17837ccf928aaf03d2da04e3b121ce563541b769902` |
| Linux CLI | `fbb87bbd9e2e36b2b3e744b2e47495fbd549b75da4c0d68a06e2fef8ec7fbca5` |
| Windows desktop | `a4b01056d2ad3f0a398f00baa253d86da1c06c1ca94ca8311c2fad05df76c3d1` |
| Windows CLI | `5ab83b90b0674d95d6f9584ba9ca70265cf699ef657559b3c22122398d613690` |

## Native visual matrix

All `final-*` captures below show implementation `4f3c2a4` in the sidebar.

| State | Light | Dark |
| --- | --- | --- |
| Empty Activity | [1280 × 800](final-01-empty-light.png) | [1000 × 680](final-02-empty-dark.png) |
| Mixed results, including real verification failure | [1280 × 800](final-20-mixed-failure-light.png) | [1000 × 680](final-19-mixed-failure-dark.png) |
| All eight requested components recorded verified | [1000 × 680](final-12-success-light.png) | [1280 × 800](final-13-success-dark.png) |
| Source policy blocks the remaining retry | [1000 × 680](final-07-disabled-source-light.png) | [1000 × 680](final-06-disabled-source-dark.png) |

[Resize without another input event](final-05-resize-no-extra-input.png) confirms that the compact header and body columns agree immediately. [The long-name inspector](final-23-long-name-inspector.png) exposes the complete component name and catalog-qualified identity while the queue keeps compact rows. [Current successful Handoff](final-14-success-handoff.png) reports eight verified components and zero remaining, with four per catalog.

## Owned fixtures and real outcomes

The only payload bytes are generated `abc` and `xyz`. Catalog names, identifiers, plans and expected digests are owned synthetic metadata. Complete owned cache/checkpoint entries are consumed through the real core executor; no ROMs, artwork, credentials, public provider downloads, or private collection data are used. Application settings, output folders and displays are isolated from the installed preview.

| Frozen plan | Components | Fingerprint |
| --- | ---: | --- |
| Mixed, two catalogs | 6,000 | `500f8252b546c48c7646c4459e44ac6e02491acea44e84da8e9830a80ee49960` |
| Stop/Resume and live stability, two catalogs | 3,000 | `7a9a538557051d5464bf7d6d6840bbca9a3ab944fb48077b3c0aadac8ec2cc25` |
| Complete, two catalogs | 8 | `991bc5677760910f355c8876f6e0293e5fa661a61829ffe372c1437bbd011224` |

Fresh mixed runs contain one verified, one failed, one stopped, and 5,997 unresolved components. The failure is a real expected-digest mismatch. The stopped component has an approved source but no completed result. Unresolved components have no selected source; they remain distinct from failure. The two catalogs and every original global ordinal survive reopening.

The final native filter pass exercised all eleven menu entries against this mixed run: All 6,000; Queued 0; Active 0; Verified 1; Failed 1; Unresolved 5,997; Needs review 0; Skipped 0; Not attempted 0; Stopped 1; Remaining 5,999. Clear restored All. Earlier interaction also combined Failed with the other catalog, producing an empty result, and exercised search and Clear against the same run. Model tests additionally exercise active/shared-transfer states and identity rejection.

## Live updates and bounded presentation

The final 3,000-component native run retained the filtered page `201–400 of 1499`, first visible component `alpha-component-000208.bin`, selected run component 1, and focused search input while verified totals advanced from 394 to 995:

- [First live frame](final-16-live-stability-first.png).
- [Later live frame, with no intervening input](final-17-live-stability-second.png).
- [Typing `-000` without refocusing](final-18-live-focus-retained.png) changed the existing search to `alpha-component-000` and its actual result count to 999. The resulting page reset is the intended response to an explicit filter edit.

Verified cached aliases already show `3 B / 3 B` in the live frames, before final reconciliation. The displayed aggregate network total remains zero: the bytes came from the owned cache. File completion does not synthesize received bytes or throughput. The queue uses stable immutable metadata, coalesced row updates and ranked visible-page selection; focused tests also exercise 60,000 components and late pages. The native retry preview reached [components 2801–3000](prior-source-f28/34-retry-late-page.png) without rendering the full list.

## Recovery and current Handoff

The earlier `f28e26d` native sequence exercised the same final retry executor:

1. [Retry failed review](prior-source-f28/26-retry-failed-review.png) listed exactly the one failed component despite other active filters. Applying it after reseeding its owned checkpoint produced two verified components. The original verified file retained SHA-256 `ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad`; the newly verified `xyz` component had SHA-256 `3608bca1e44ea6c4d268eb6db02260269892c0b42b86bbf1e77a6fa16c3c9282`.
2. [Retry remaining review](prior-source-f28/29-retry-remaining-review.png) listed only the stopped component and excluded all 5,997 unresolved rows. Fresh Handoff then reported two verified and 5,998 remaining for that exact run.
3. [Native Stop](prior-source-f28/39-native-stopped-partial.png) retained 351 verified components, one stopped component, and 2,648 not attempted. A new Resume review selected exactly 2,649 components.
4. [The current draft was edited](prior-source-f28/46-draft-edited.png) to skip its first row. [Activity still reviewed the frozen saved run](prior-source-f28/47-frozen-run-resume-review.png). Resume finished with all 3,000 approved components verified. All 351 pre-existing published files retained both SHA-256 and nanosecond modification time; the saved fingerprint did not change. Some requested components share identical physical output, so component counts are not asserted to equal unique filenames.
5. [Fresh Handoff](prior-source-f28/50-full-current-handoff.png) reported 3,000 verified and zero remaining, split 1,500 per catalog.

Final-source native checks then confirmed:

- Disabling the remaining component's source yields zero eligible components, 5,998 blocked/unresolved components, two recorded verified results, and a disabled Apply action. It performs no transfer.
- Opening another saved workspace while that preview is present [clears the old preview and shows the new eight-component queue](final-10-preview-cleared-on-reopen.png).
- Executing that eight-component queue through recovery and selecting View Handoff produces the matching current-file result, not another run's cached result.

Activity explicitly labels durable receipt history as recorded outcomes. Manual Handoff reopens the exact folder/fingerprint and verifies current files. Automatic population remains the separate scope of [#150](https://github.com/zevarix/retro-fetcher/issues/150).

## Diagnostics, retained telemetry, and limits

[Diagnostics](final-21-diagnostics.png) remains reachable and names the actual reopened run. No in-memory diagnostic messages are invented when reopening a prior session. [Sharing](final-22-sharing.png) remains reachable and truthfully reports that these non-torrent fixtures have no approved active sharing.

The final full suite retains real owned loopback transfer/sharing tests and the measured-history, physical-transfer deduplication, torrent peer/seeder and waiting-phase models. Earlier [#132 native HTTPS/history evidence](https://github.com/zevarix/retro-fetcher/pull/132#issuecomment-7431794868), [#134 loopback scheduling evidence](https://github.com/zevarix/retro-fetcher/pull/134#issuecomment-7433241477), and [#75 sharing qualification](https://github.com/zevarix/retro-fetcher/pull/75) remain relevant to the reused telemetry and sharing behavior.

This native pass does **not** newly qualify active torrent peers/upload telemetry in the final Linux view. Production intentionally has no test-only loopback peer injection; no native telemetry claim is inferred from the cached fixtures. Unknown ETA and absent rate history are displayed honestly. The inherited `TorrentActivity` snapshot path can still copy the full physical-member map on a subsequent member/outcome update. The bounded queue tests and cached native runs do not establish the scaling of that distinct many-file torrent path; it needs separate measurement before claiming every progress path is page-bounded.

## Final gates and review

At exact implementation `4f3c2a4`, Rust 1.100.1:

- `cargo fmt --all -- --check`: passed.
- `cargo test --workspace --locked --offline -j 4 -- --test-threads=4`: **390 passed** (335 core, six integration, 49 desktop); **two existing ignored**.
- `cargo clippy --workspace --all-targets --locked --offline -j 4 -- -D warnings`: passed.
- `cargo build --workspace --locked --offline -j 4`: passed on Windows.
- Locked/offline Linux CLI and desktop builds: passed; final copied executables have the hashes above.
- `git diff --check`: passed.

The first default-concurrency full test run encountered a read timeout in the existing owned loopback fixture `catalog_feed::tests::only_v2_http_404_permits_the_reduced_v1_inventory`. That exact test passed in isolation (0.07 seconds), and the complete suite passed with bounded test concurrency. No test was removed or ignored to obtain the result.

Author self-review and two independent final-source reviews found no remaining blocking correctness/data-safety issues. Final PR review must bind the exact base and final PR HEAD; any following evidence-only commit retains this source tree and is reviewed as such. The installed Windows preview remained running and was not replaced.
