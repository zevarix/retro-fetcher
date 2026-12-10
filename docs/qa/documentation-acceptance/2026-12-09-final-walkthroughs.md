# Final native walkthroughs and documentation publication

Owner: [#211](https://github.com/zevarix/retro-fetcher/issues/211).
Guide revision: `1275bc6293a8c9dca0af471473dcb8ae47d4d983`.

This record continues the
[recovery, Storage and sharing qualification](2026-12-09-recovery-storage-sharing.md).
It preserves the identified application builds and earlier unsuccessful checks;
later observations do not relabel them as current-main native acceptance.
The [20-guide audit](2026-12-09-guide-audit.md) and
[capture inventory](README.md) retain the wider documentation coverage.

## Published guide slice

[PR #241](https://github.com/zevarix/retro-fetcher/pull/241) was squash-merged as
`1275bc6293a8c9dca0af471473dcb8ae47d4d983`. Its tree,
`b721fad7df6d00b7fb54276574852415957aa8f0`, exactly matches reviewed candidate
`fbb313acc1246ce913695ca237d23b1d6d59531e`. The parent is
`eec533ec46fbf967c4678bf23a75289d2ace3693`. The maintainer read back the PR,
main, commit/tree relationship and deleted branch.

The [main documentation workflow](https://github.com/zevarix/retro-fetcher/actions/runs/48431149887)
completed both the build/check and publication jobs successfully, including
**Deploy the verified artifact**. The
[publication receipt](https://github.com/zevarix/retro-fetcher/pull/241#issuecomment-7569740376)
records the independent website worker's live checks and their scope.

| Check | Observed result |
| --- | --- |
| Exact candidate build | 22 pages; 1,334 local link, asset and HTML-anchor checks passed. |
| Reused website evidence | 39 of 42 mapped inputs are byte-identical to the earlier candidate. Only index, catalog-batches and Handoff prose changed; website implementation stayed unchanged. |
| Final private and live delta | Each passed 12 route checks, 16 captures and eight actual navigation/search interactions. |
| Live prose | All ten revised maintained pages' headings and normalized prose exactly match the reviewed build. |
| Live original images | All 20 screenshot assets match their qualified byte lengths and SHA-256 values. |
| Full-size navigation | All seven new screenshot links and the existing versioned Sources image link opened correctly. |
| Browser errors and layout | No JavaScript errors or document overflow were recorded. |
| Owned runtime cleanup | The private server, its loopback listener, recorded helpers and owned browsers are absent after identity-checked cleanup. |

Desktop coverage was 1363 × 936; phone coverage was 390 × 844 mobile/touch
emulation, in both site themes, using Chrome 153.0.8010.36 on Linux. The worker
personally inspected complementary private and live originals. The maintainer
separately inspected three private changed-page originals. This is not a
physical-phone or Safari result. The earlier 36-route, 60-capture and
12-interaction matrix remains evidence for the unchanged inputs.

Three unsuccessful harness receipts remain retained. The first search wait
expected plural “results,” while the correct response was one result; the
corrected wait and actual result navigation passed. A full-size image probe
initially used Settings instead of the built Sources route; the corrected
Sources check passed. Its first retry exceeded the temporary Chrome Unix
socket path limit; a shorter owned temporary path passed. These observations
do not establish product defects.

The final private site supplement contains 65 proof files plus its manifest,
including 32 original private/live captures. Its 5,262,689-byte archive has
SHA-256 `5752f14618f29b63d330b10786a1179f6bd0faac09685754b63bce33ecfc837a`.
The 12,848-byte manifest has SHA-256
`5413396197a2dde296b2fe2fb04a9d57e748455d5c539c9da648a495bc15a2c6`.
Private host paths and process details are not published here.

## Mac continuation after the input hold

The user explicitly released the earlier hold, as recorded in the
[owning issue](https://github.com/zevarix/retro-fetcher/issues/211#issuecomment-7569582406).
The canceled action was reconciled without replay. A new, uniquely logged
sequence on the unchanged `2b44a78` QA application exercised the reviewed
**Download only** choice at `2026-12-09T23:42:08Z` and `23:42:09Z`:

1. The checked choice presented **Start download**.
2. Clearing it presented **Download and share**.
3. Checking it again restored **Start download**.

Each action used the exact executable, process start and frontmost-window
guard. The proposed destination remained empty; no download approval was
submitted by this sequence. Its accessibility snapshots establish the control
transition, not a newly inspected screenshot.

The old QA application then received its normal close request. Its driver
reported an assertion failure, while independent operating-system readback
confirmed the process had exited. The close was not replayed. Both ordinary
application processes retained their original start identities and executable
paths. This reconciliation does not infer a missing return field or discard
the failed helper receipt.

## Mac sharing runtime and persistence

The corrected fixture uses application base
`7200ef19cbd87b5a31e9fe7bd3e53da3e379a23b` and the previously reviewed complete
patch `95208617feef57d309eb43b2a7295b629d1ef69e867c8d9ae7da76cb634746f7`.
The raw GUI remains
`a0ecc83273aa370fc6d4e9ef0e272c30d5b9ecf4eb3a13ec527511586796f7ea`;
the separately packaged, ad-hoc-signed GUI is
`f0fc0f55567c42112f11d6715a2eea286fe39e0b2ce986eab4c2a0bf00378196`.
The window visibly identifies **QA loopback**. It is not a production package.

Before approval, the bounded peer had only its observed IPv4 loopback TCP
listener and no UDP endpoint. The native expanded scope showed exactly one
24 KiB approved target and the whole-piece limitation. **Download and share**
was selected at `2026-12-09T23:55:55Z` in the empty isolated destination.

Run `eb2cf559045d9795a8d071b01c9fdc16c22e2e9a345dd3b0d4b9a6a93a49b2d1`
completed real transfer and DAT verification. The 24,576-byte visible and
qualified targets both have SHA-256
`335d76093d507a393b223546a57b19bdff804e3dab816bba215fe77624bb4ecd`.
The 8,192-byte companion stayed in the boundary cache, with SHA-256
`8875c350fd6de54af6a599e7049a242301b3f1f16159c98ecf8c4751865b5ced`.
Only member index 0 was approved; one complete 16,384-byte piece was eligible
for sharing. The seeder reported 32,768 uploaded bytes. Application-confirmed
sharing upload remained **zero**; those counters are not interchangeable.

| Native action | Observed result |
| --- | --- |
| Open Activity → Sharing after verification | Active target label, **Pause**, **Stop sharing**, and zero confirmed bytes shared. Current Handoff reported 1 verified / 0 remaining. |
| Pause, close and relaunch | **Paused** was restored with **Resume** and **Stop sharing**. |
| Resume | Active intent and the loopback sharing listener returned. |
| Stop sharing, close and relaunch | **Stopped** was restored, without Pause/Resume/Stop controls or an active sharing listener. The stop marker was present. |
| Final close and bounded peer stop | All three fixture GUI process identities and the peer exited; the peer listener was closed. |

All ten saved-run files retained exact membership, length, SHA-256, modification
time and inode through the controls, relaunches and cleanup. The ordinary
application process identities stayed intact. Torrent/seeder/sharing listeners
were loopback-only and no UDP socket was observed. The test application's
separate startup catalog HTTPS connections were recorded; paused or stopped
sharing does not imply that the whole application has no network connection.

Both executor and maintainer personally inspected the original scope, active,
restored-Paused and restored-Stopped PNGs. All are 2560 × 1600 originals at
1280 × 800 logical size in the Light theme. They were not edited or added as
redundant public illustrations. Stopped restore showed the opaque info hash
instead of the earlier target name, reproducing existing
[#245](https://github.com/zevarix/retro-fetcher/issues/245); its saved Stop state
was correct.

The original harness failures remain in the private evidence: the reconciled
close assertions/returns, an unavailable capture context, clipped-viewport
input, undispatched Gateway calls and an incorrect stop-marker filename probe.
The corresponding actual process exits, supported-context captures, newly
logged visible input and correct stop marker were checked without silently
replaying uncertain actions. The unsuccessful probe is not counted as product
evidence.

The exact result JSON is 5,824 bytes, SHA-256
`f5f8750030a1d1a906449bf3005cedc23c39ea5cc2e605bbb9b0c25f7e49b37f`.
The privately saved 1,896,916-byte proof archive has SHA-256
`8d25c864c880ad29690d39deb5a7db49c9e9cd893b01ab7f4cb26d7783de5827`.
All 93 originals plus the manifest were verified after transfer. The manifest
has SHA-256 `40808694d484db6a20da79abc30cdd8c75e8ee7ef877a577e2a1014a3f34475d`.

This completes the bounded Mac S10 transfer/control/persistence observation.
It does not establish public-peer availability, nonzero application upload,
limit enforcement or a native current-main run.

## Receiving-app source boundary

The receiver recipe uses the retained Retro Distro
`88ebc6cb92523b2aff57f65269511832dd5a1265` candidate. The unchanged preparation
helper is 11,704 bytes, SHA-256
`81cf4e0ace7682ecdd4b81cf764f2818ded9e7c36d97223630cd93f711bf8db5`.
Its plan uses ordinary CLI initialization, root binding and import operations,
with a copied sample left unregistered for the later native walkthrough.
It checks actual root evidence before binding and never writes matches,
classifications, approval markers or completed Plans directly.

The original command/schema review missed a parser prerequisite. Actual
execution rejected the 288-byte Getting Started DAT because its Logiqx header
omitted `<version>`. The failed root and original input remain intact; no GUI,
scan, hashing or Plan had run. The parser and documented contract require that
version on both retained and compared current source. `--provider-version`
checks agreement with an existing header and is not a repair for its absence.

The corrected synthetic example adds only `<version>1</version>`. Its
308-byte UTF-8/LF form has SHA-256
`4a3f994c19cbf67043be9a20c99687c4d4fd8880aeb7aa1fce4747a0ff0655ce`;
name, ROM path, payload size and expected payload hash are unchanged. A narrowly
revised helper, SHA-256
`8301797764cb5e3531e0cfad45d7b9a315d33351b3ea1475b4357950e001d9ed`,
successfully prepared a new isolated receiver with one catalog entry, zero
matches/scans/Plans, one empty intake and one Archive target. It wrote no
classification override. The guide now includes that version, while earlier
captures and first-download receipts retain their original input identity.
This is a documentation correction within #211, not an alleged parser defect
or a reason to alter third-party catalogs arbitrarily.

### Revised Fetcher sample admission

The unchanged retained `2b44a78` CLI, SHA-256
`83771588c1ffb6a2b91969a97517c9d8c192074e009de1678ede981f4dbbf126`,
separately checked the exact revised DAT in another fresh isolated profile.
`--version`, `preview-dat`, `discover` and `preview` all exited zero with empty
stderr at `2026-12-10T00:10:13Z`. Only the documented
`mattcurrie/dmg-acid2@v1.0` GitHub source was enabled.

Admission retained header version 1. The saved plan and preview both reported
one selected sample, zero skipped and zero unresolved, with the expected
32,768-byte payload and SHA-256
`464e14b7d42e7feea0b7ede42be7071dc88913f75b9ffa444299424b63d1dff1`.
The source was the public release ID 25637964 and asset ID 19942984.
The new saved-plan/preview digest is
`be98436f74819a06b1f8ffe1ee977c841007bba0394dbefa3c3108ebd424eed9`.
No earlier approval was reused: changed DAT bytes give this plan its own identity.

No download approval, payload transfer or GUI action was performed in this
bounded metadata check. The CLI, previously verified public sample, DAT and
source preferences remained exact, and the isolated profile directories stayed
empty. Earlier Windows/Intel Mac first-download evidence still establishes its
identified payload transfers and controls, not a new transfer of this revised
definition. The 14,063-byte qualification receipt has SHA-256
`7ef234d1a5bb325ed2e7311a35c8554ad5c50cad9f44d39177fe70d491a320d7`.

### Retained receiver and current-source comparison

The reviewer [compared the guide-critical paths](https://github.com/zevarix/retro-distro/compare/88ebc6cb92523b2aff57f65269511832dd5a1265...1d6705e10ea646a14f8627eccc7dc76b810c5335)
with current Retro Distro main `1d6705e10ea646a14f8627eccc7dc76b810c5335`.
The documented ordinary controls
retain their exact labels: **Choose source folder**, **Add source**, **Scan
source**, **Queue hashing**, **Create Archive Draft**, **Review current Archive**,
**Run reviewed Archive**, **Verify completed Archive**, **Continue completeness**,
**Refresh completeness**, **Preview FixDAT**, and **Save FixDAT…**.

The ordinary FixDAT ROM selection/XML writer and completeness matching/filter
logic remain equivalent; the newer preview additionally carries Archive/catalog
identity. The inspected Unix Archive planning, materialization, verification
and policy files are byte-identical. Current source adds saved-FixDAT path
controls, collection request/return controls, Finder focus and Scan/Hash
lifecycle improvements. Those additions, the specialized collection-return
source gate and Windows destination-admission changes are outside the retained
Mac walkthrough. Matching labels do not qualify the newer executable.

Fresh triage subsequently found main at
`b9ff6556e38b6bda045232231334f1da8c65b084`. Its intervening #1169 adds portable
handoff launch wiring without changing the ordinary raw matching or held-Archive
recovery path discussed here. That is an additional source comparison, not a
new native run.

The synthetic DAT is a parser fixture, not an official No-Intro publication.
The walkthrough made no classification override. The recorded provider authority
is unchecked, field observations are unreviewed, and `classification_inferred`
is false. That last field does not by itself establish a downstream variant
classification: the provider's name interpretation is evaluated separately.
An automatic strong match does not establish publisher authority.

### Ordinary native receiving workflow

The native receiver used the retained GUI with SHA-256
`a37377d02e94bdf6b166e5cf23f3c6e12c90fdfe3a423b0cc92e5c1f77ca734f`
and read-only CLI checks using
`96ca0d83d25ffd27192ff4e16b020e783ce5a82a5944b6ba9531ba1ac323c35b`.
The verified source was a copy of the already qualified public 32 KiB sample.
This continuation did not download it again or exercise a collection-request
or collection-return exchange.

| Step | Actual native result |
| --- | --- |
| Open the version-1 catalog and its completeness report | All regions / All release types reported 1 Missing. |
| Preview and save FixDAT | Preview showed 1 missing ROM / 0 Need review, and the native Save action produced the FixDAT. |
| Add the qualified source, Scan source and Queue hashing | The 32 KiB file was discovered and hashed; Library still reported **Not identified**. |
| Attempt Create Archive Draft before matching | The request was correctly held with “There are no games ready to archive for this system and source selection.” Read-only evidence showed zero active matches and zero Plans. |
| Follow Review catalog evidence | The view opened an empty Conflicts list; it did not expose the missing matching step. |
| Import the same original full DAT and activate | **Catalogs → Import DAT → Import and activate**, using the unchanged version-1 DAT, `game-boy`, No-Intro and Raw ROM bytes, refreshed the matches. Library showed **DMG Acid2 (World)**, **Matched**, **available** and **Hashed**. |
| Return to the held request and Check again | A real Archive Draft became available. |
| Review current Archive | The review showed one 32,768-byte stage with the expected SHA-256, one new Game Boy folder and no existing output. |
| Run reviewed Archive | The bounded copy completed. |
| Verify completed Archive | The UI reported **1 files / 32768 bytes checked; 1 read now, 0 reused after checking for changes**. |
| Refresh completeness | The original catalog and selected scope reported **1 Verified / 0 Missing**. |

The initial imported catalog was already active, but standalone hashing does not
automatically run matching. The implementation has separate scan, hash and match
stages. Reimporting identical DAT bytes reuses the dataset and still performs
activation and rematching. The guide's former “if needed” wording omitted this
action for a catalog loaded before the source arrived. It now explicitly
requires matching after hashing and checking Library before Archive review.
The empty **Review catalog evidence** destination is tracked separately in
[Retro Distro #1170](https://github.com/zevarix/retro-distro/issues/1170), after
checking current issues, PRs and adjacent ownership. It does not allege a
matching-integrity failure or change classification authority.

Raw matching uses stored content hashes across the index. The field **Source for
normalized hashes** applies to normalized conventions; it was not a source
restriction on this raw sample. Independent review added the source-selection
instruction for normalized conventions. That conditional instruction is
source-checked, not a new native normalized-content walkthrough.

The final managed file independently matches the source's 32,768-byte length and
SHA-256 `464e14b7d42e7feea0b7ede42be7071dc88913f75b9ffa444299424b63d1dff1`.
The source copy and original qualified public sample retain their bytes and
metadata. No source deletion, direct database edit, fabricated match, approval
marker or classification override was used.

Completeness can improve after source hashing and matching before any copy.
Here, the actual reviewed Archive execution, completed verification and separate
output-byte check establish the managed copy independently of completeness.

The saved FixDAT is 455 bytes, SHA-256
`d93c4dc314da7b7079d988f8d0a6eba73f2ca587dec78a7d2b8d426567c87313`.
The completed Plan is `plan:264c39d2-a770-459a-b8d5-a686396f8672`, reviewed
fingerprint `sha256:1c53948949cf174da83370ec4d1f676cb861850917106996a8e31c52eca1dd21`.
The private result JSON is 14,861 bytes, SHA-256
`73c95f92370b71d0222171d796be53455ddde04968532732de6a724ca6e0b10b`.

The executor and maintainer inspected three unedited Light originals at
2560 × 1600 pixels (1280 × 800 logical). They show the reviewed Archive, completed verification and
final completeness. Initial Missing/FixDAT states have accessibility and actual
saved-file proof; their unsuccessful capture attempts are retained, not counted
as images. A generic Save helper failed before creating a file, and fresh
readback established the same Save dialog before a new guarded action succeeded.
A native Open-panel ownership-walker failure was resolved by the separately
verified picker reader. No unobserved inner error cause is asserted.

### Final Mac cleanup and preservation

The owned receiver closed normally with accessibility result 0; independent
operating-system readback confirmed it was absent. All seven recorded owned
QA, seeder and picker process identities were absent. Both ordinary Fetcher and
Retro Distro processes retained their original start identities and executable
hashes.

The final ordinary Fetcher configuration inventory still contains exactly 3,839 files.
Of those, 3,838 are byte-identical. The one already active ordinary sharing
ledger advanced only its confirmed-byte and contributed-member counters,
including 524,288 additional confirmed payload bytes relative to the original
baseline; its approved scope, member indices, limits and active intent are
unchanged. This is the existing session's activity, not QA upload, and is not
an additional increment on top of the earlier hold comparison.

All 1,229 retained Library fixture files and all seven generated large-Handoff
fixture files retain exact membership, bytes and recorded metadata. The receiver
source and previously qualified sample are preserved. Earlier failed helpers,
the rejected versionless fixture and the historical #222 process-continuity
limitation remain recorded; successful continuation does not erase them.

The private receiver proof archive is 1,076,726 bytes, SHA-256
`a79b40a2facb2a9b5e6fd977f634d7f2313d6358d9489edc25f5ac394e0b2ea5`.
It retains 178 files plus its manifest, including failed and corrected receipts,
the closed isolated synthetic database and three original images. It excludes
ROM/executable payloads and ordinary user configuration contents. Local recovery
independently verified its exact bytes and all 178 files against the manifest.
The final preservation receipt has SHA-256
`370b8f92fdb3ad0363e8e8e42d4ea83f77305631007f4624d2c262c6ae724cda`.

## Final two-guide rendering and review

The completion changes only two maintained pages: Getting Started and Handoff.
The other 40 of 42 mapped inputs, all screenshot bytes and the complete website
implementation match `1275bc6`. The sample's original images retain their earlier
DAT/approval identity; the provenance and first-download record explain the
version-only change without relabelling those pixels.

The branch was reconciled with newer integration base
`750fb8dcdd2ef677f0b5d883124db400190ee0fd` from #247. That seven-file application
change adds incoming portable requests and desktop launch of a saved collection
return; no mapped guide, asset or website input changed. The
[source audit](2026-12-09-guide-audit.md#integration-base-reconciliation) records
the ordinary-path review and keeps new inbox/launch qualification with #235.

The final page SHA-256 values are:

- Getting Started: `d193587c291e8890c96857413beeffcbd52f922575b84f9083aab6daa8a19a0b`.
- Handoff: `1ed6a108615b2a7022db3b8fa781074baea7765032e507ad64e82d9fe0e884c0`.

The local and isolated website builds passed 22 pages and 1,334 local link,
asset and HTML-anchor checks. The focused private delta passed eight routes,
20 captures and 18 interactions, covering both pages at 1363 × 936 desktop and
390 × 844 mobile/touch emulation in Light and Dark. It exercised sidebar/mobile
navigation, sample-to-Handoff navigation, current-query search, the sample Copy
control and horizontal code scrolling on narrow screens. All four unchanged
sample images opened through their full-size links and retained their hashes.
No page errors or document overflow occurred.

Copy returned valid version-1 XML with the expected ROM name, size and hash in
all four contexts. It omits the code block's terminal newline: 307 copied bytes,
SHA-256 `db3f18bf392e7fd7f16a0537d5d6feaad2d2014cae72c2099c8a453a372d973b`,
versus the separately qualified 308-byte saved fixture. Each reviewed plan uses
the identity of its actual input; an older approval is not transferred to it.

The website worker inspected the original focused captures; the maintainer
separately inspected the desktop sample/explanation, Dark phone matching step
and Light phone held-request recovery. Text and controls are readable, and the
long digest remains available through code scrolling and Copy. This is Chrome
153.0.8010.36 on Linux, not physical-phone or Safari qualification. The completed
probe browser/helper exited. Exact candidate binding, publication, live readback
and final private-server cleanup are recorded on the closing PR and owning issue.

Earlier harness assumptions about duplicate navigation names, the native
popover menu and typography-sensitive text assertions were corrected and their
unsuccessful receipts retained. They do not establish product defects. The
independent guide review did find the missing normalized-source selection;
that instruction was corrected and both pages passed rereview before the final
focused rendering run.
