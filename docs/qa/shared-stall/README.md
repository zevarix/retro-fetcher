# Native shared-stall presentation acceptance

This qualification helper retains an authentic result from the existing test-only
loopback torrent engine. It uses deterministic synthetic bytes, production plan
approval through BatchSession/BatchRun, production transfers and result writing,
current-file Handoff and saved batch workspace reopen. One catalog contains six
rows; all persisted results retain the approved catalog/row origins. It does not
fabricate result records or retrofit batch metadata onto a single-session run.

## Generation boundary

The ignored test is:

    torrent::tests::stall_acceptance::prepare_native_shared_stall_fixture

It requires all three explicit environment values:

- RF165_NATIVE_FIXTURE_ROOT: a NEW absolute directory named stall-165-native-*,
  below the controller's already owned acceptance parent.
- RF165_NATIVE_FIXTURE_CREATE=owned-loopback-only.
- RF165_NATIVE_FIXTURE_REVISION: the exact clean generator checkout revision.

Review the helper and source provenance before running it. The target must not
exist; no existing directory is merged, cleaned, or reused. Normal test runs skip
generation. The small existing-directory regression verifies that a prior control
remains byte-for-byte and timestamp unchanged when creation is rejected.

Run only the exact ignored test using the established Rust toolchain and an
exclusively reserved build cache. The generator may take more than 30 seconds:
its existing loopback idle limit is 30 seconds after the last verified piece.
The production idle limit remains 120 seconds. Do not change either to force a
native timing claim.

The two seeders listen only on explicit loopback addresses. Trackers, DHT and local
service discovery are disabled for these fixtures. One shared torrent has a healthy
member plus two members whose unavailable interior pieces prevent completion;
their boundary pieces remain authentic. A second torrent is healthy. Seed input
bytes and original expected bytes are retained separately, along with metainfo.

The resulting six catalog rows must contain:

| Row | Expected authentic result |
| --- | --- |
| 1 | Shared group, unfinished member A |
| 2 | Shared group, verified healthy member |
| 3 | Shared group, unfinished member B |
| 4 | Independent group, verified healthy member |
| 5 | No selected source, unresolved control |
| 6 | Bad-dump metadata, needs-review control |

The generator rejects an unexpected outcome, missing positive partial coverage,
missing group diagnostics, publication of an unfinished member, or a changed
approval. Both failed rows must carry the same three-selected/two-unfinished
shared-group observation. Physical traffic and verified-piece coverage remain
distinct measurements. The seeders stop before the completed fixture is handed
off. fixture.json exists only after validation and contains the actual observed
summary. The production JSONL records are never rewritten. BatchRun::open_workspace is
checked both immediately after approval and after the actual transfer. The saved
batch fingerprint, six result origins, and two verified Handoff origins must agree.

## Native checks

Launch the frozen, separately qualified production GUI with child-only source and
theme preferences from config/sources.json and config/theme. Leave ordinary user
preferences and existing application instances untouched.

1. Open the fixture's output folder through the native approved-workspace
   workflow. The normal opener must load BatchRun, with one catalog and six rows;
   Session fallback is a fixture failure. Inspect actual Activity and its counts.
2. Inspect the one grouped stall and its two affected components. Check the phase,
   elapsed/idle duration, peer and seeder observations, physical received bytes
   and verified-member coverage. Unknown observations must remain unknown.
3. Select each failed row and inspect its exact member, positive partial coverage
   where present, reason and recovery action. Check that the healthy members and
   source-less controls are not described as failed transfers.
4. Inspect Handoff: two current verified components and four remaining. Verify
   the corresponding files against the baseline.
5. Open the native retry review. It must select only the two failed rows and
   preserve both healthy rows. Capture the reviewed identities/counts and close
   the review without submitting a transfer.
6. Reopen the saved result and inspect its grouped diagnostics again. Compare
   the approval, original result receipts, outputs and partial caches with the
   baseline, recording any application-owned metadata additions separately.

Capture and personally inspect every distinct native state, including row details,
group diagnostics, Handoff and retry review, on Windows and macOS. Include compact
layout and keyboard reachability where those controls introduce a distinct state.

## Limits and preservation

This is native presentation/reopen qualification of a real harness-generated
transfer result. It is not a native production transfer: normal builds have no
test peer override, and the loopback seeders are stopped. Submitting the final
native retry button would not reproduce the test's peer availability and is not
part of this fixture.

Preserve expected-inputs, the deliberately limited seed-inputs, metainfo, approved
plan/fingerprint, production result history, partial cache, current verified files,
ownership, source revision and baseline. No original collection or proprietary
payload is used. Existing end-to-end loopback recovery tests and the separate
authorized native download/retry runs remain distinct evidence; do not combine
them into an unsupported native transfer claim.
