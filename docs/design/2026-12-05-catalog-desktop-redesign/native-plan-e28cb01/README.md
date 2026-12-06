# Native Plan behavior at e28cb01

Native Linux/X11 evidence for [#148](https://github.com/zevarix/retro-fetcher/issues/148), running under an isolated Xvfb session in WSL at source [`e28cb01d722d247646f483e8120d35cd00514c34`](https://github.com/zevarix/retro-fetcher/commit/e28cb01d722d247646f483e8120d35cd00514c34). The footer displays `e28cb01`. This is not Windows interactive qualification.

**Images 07–10 exposed table-name overlap and are superseded for visual acceptance by the [final fb76807 matrix](../native-plan-fb76807/README.md).** The subsequent source delta only corrects Plan row/name/size presentation in `gui/src/review.rs` and `gui/src/window/plan_flow.rs`. Interaction evidence here remains attributed to e28cb01.

## Build pins and gates

Rust 1.100.1; locked/offline dependencies; four build jobs; full source SHA supplied through `RETRO_FETCHER_BUILD_REVISION`.

| Linux artifact | SHA-256 |
| --- | --- |
| Desktop | `62984a558a88047502eff609fc5339eb1182fc20d18a7ef97e9f101979d59245` |
| CLI | `34c634f4ed52aa7d99af335c3d6e12eb1ddd2a6d40d620cf43d7060abf4b2e79` |

The integrating worker recorded passing Windows formatting, strict workspace/all-target Clippy, workspace build and **373 tests** (332 core, 6 integration, 35 desktop; 2 existing ignored, zero failed) at this exact source. Linux GUI/CLI build passed. The Unix-only test `download::desktop_destination::tests::destination_review_rejects_directory_links_without_following_them` passed: 1 passed, 338 filtered.

## Capture matrix

| Captures | Size; theme | Evidence |
| --- | --- | --- |
| [01](01-1280-light-empty.png)–[06](06-three-mirror-import.png) | 1280×800; light | Empty Plan, live mirror, retained picks and import |
| [07](07-1280-light-gameboy-plan.png) / [08](08-1000-light-gameboy-plan.png) | 1280×800 / 1000×680; light | Initial clipping finding; superseded |
| [09](09-1000-dark-gameboy-plan.png) / [10](10-1280-dark-gameboy-plan.png) | 1000×680 / 1280×800; dark | Initial clipping finding; superseded |
| [11](11-gameboy-expected-hashes.png)–[13](13-keyboard-next-rom.png) | 1280×800; dark | Hashes, catalog info, keyboard next ROM |
| [14](14-owned-batch-opened.png)–[18](18-browse-cancel-preserves-destination.png) | 1280×800; dark | Owned batch, folder errors, keyboard Check, Browse cancel |
| [19](19-owned-stop-batch.png)–[23](23-native-progress-stop.png) | 1280×800; dark | Whole-batch Start, Stop, Resume and activity |
| [24](24-1000-dark-download-setup.png) / [25](25-1000-light-download-setup.png) | 1000×680; dark / light | Bounded Download setup and fixed Resume |
| [26](26-catalog-navigation-keeps-resume.png)–[30](30-reenabled-source-keeps-resume.png) | 1000×680; light | Navigation, exact reopen, source-policy blocking/recovery |
| [31](31-legacy-single-reopened.png)–[34](34-legacy-plus-mirror-complete-review.png) | 1000×680; light | Legacy Single reopen and mirror admission into Batch |

## Interaction results

The live index returned **1,202 offers**. Choices survived searches, then verified DAT metadata was admitted into one draft:

| Provider | Catalog | Version | Components |
| --- | --- | --- | ---: |
| redump | 3DO Interactive Multiplayer | `2026-11-25 23-19-10` | 1,338 |
| no_intro | Sega - 32X | `20261010-152927` | 213 |
| no_intro | Nintendo - Game Boy | `20261202-074803` | 2,006 |

The draft contained **3 catalogs, 3,557 components, no selected sources**. Game Boy showed 2 needs-review and 2,004 unchecked rows. Keyboard Down updated ROM inspection; hashes and catalog information were reachable. Resize/theme changes retained the inspected ROM.

Destination checks confirmed: missing folder blocks Start; an occupied folder is rejected without changing its owned sentinel or creating hidden state; checking a new path creates nothing. Tab navigation and Space activated Check folder. Browse followed by Escape preserved the path and successful check.

## Actual stopped run and independent audit

The owned `fixtures/owned-stop-batch.json` has two catalogs of 30,001 rows each. Its SHA-256 is `499896fd871aa66e8235ec97b24f5dd1675476990b8a5b5a050e5681025b0f89`. Each catalog contains 30,000 unresolved rows, followed by one synthetic selected source advertised as 8 GiB + 1 byte. The executor's pre-network size guard blocks that source if reached; the expected owned component is three bytes. No payload files were supplied.

Native Start bound the entire **60,002-row** review to `native-download`. Initial Stop preserved a snapshot and Resume. A subsequent Resume stopped after **2,208 unresolved receipts**, with **0 B received and 57,794 remaining**. Snapshot SHA-256 stayed unchanged:

```text
a891336fc896c22094abbc3518164c7d0cfaa7b3491c4b074891e1ad23eb7f31
```

An independent read-only audit found the complete saved definition equal to the input after omitted-default normalization. Snapshot, marker and pre/post-Resume fingerprint agreed. Existing CLI `workspace-status` exited 0; all **60,002 global/catalog-local origins** matched. Derived status was **60,000 Unresolved, 2 Pending**, including unvisited rows; **2,208** is the separate count of actual receipts. Every receipt matched fingerprint, ordinal, origin, set, name and source. Visible output was empty; hashes, sizes and modification times were unchanged by the audit.

Changing inspected catalog retained the destination and Resume. Reopening restored the exact batch. Disabling Internet Archive kept that saved run readable while blocking Start; re-enabling and reviewing restored Resume without losing identity.

The owned unstarted `legacy-workspace` Single fixture reopened without mutation, with Resume available. Raw saved-plan SHA-256: `52bedb6994267b2ffd4b885aa4e4936e4a8d7265efbfae452c97af3ea68b0da9`. Admitting real Game Boy produced a **2-catalog, 2,008-row** Batch review and correctly rejected the old Single folder. The final evidence continues this into a new destination and early Stop.

## Limits and cleanup

Mirror intake downloaded DAT metadata only. No ROM/game/BIOS payload, successful transfer, peer verification or upload is claimed. Native coverage focused on #148; every unchanged provider/region permutation was not repeated. Automated semantic/integrity tests and earlier adapter qualification complement these interactions.

The e28cb01 QA app and its own Xvfb server were stopped and verified exited before launching the final candidate. See the [final cleanup record](../native-plan-fb76807/README.md#cleanup). Unrelated runtimes were preserved.
