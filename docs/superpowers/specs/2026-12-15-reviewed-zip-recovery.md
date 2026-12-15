# Review verified copies from oversized ZIP members

**Proposed for product review** · [Issue #287](https://github.com/zevarix/retro-fetcher/issues/287)

A failed download can contain the exact bytes of a catalog entry followed by extra data. Offer an offline review in Activity. Keep the original ZIP, its failed result and the original Handoff intact. Creating a separate copy requires a new decision. This proposal adds no runtime behavior.

## What the real run established

The [investigation in #167](https://github.com/zevarix/retro-fetcher/issues/167#issuecomment-7729135174) covered a saved Download only plan. Of 1,158 rows, 492 were in region. The run verified 473, failed 10, left 7 unresolved and flagged 2 for review. The other 666 were outside the region.

A separate read-only check compared the saved catalog and plan, streamed ten retained single-member ZIPs through EOF and checked their CRCs. None of the ten complete members matched a catalog identity. Ten distinct leading byte sequences totaling 156 MiB matched all declared hashes, including SHA-256. Trailing bytes varied, so their pattern cannot identify a safe cut point.

| Matching target | Distinct rows | Potential coverage if approved and reverified |
| --- | ---: | ---: |
| Original failed row | 8 | 481 of 492 |
| A different failed row | 1 | 482 of 492 |
| A previously unresolved row | 1 | 483 of 492 |

These counts are cumulative. A source row can supply a copy for a different row while remaining missing itself. The full scenario leaves one failed identity, six unresolved identities and two requiring review. The original verified count stays **473**. The check created no recovered files and established no import result.

## Inspect without writing

1. In saved Activity, select failed rows and choose **Review recoverable files**. Show progress and allow cancellation. This action never starts discovery, retry, partial restart, a transfer or sharing.
2. Under the existing run lock, validate the saved plan digest, catalog identity, region, run ownership and terminal row outcomes. Require structured verification failure evidence and a retained, complete local archive that belongs to that attempt. The adapter supplies the exact retained location and expected member identity. Never infer ownership from a filename, a suffix or an error string. If the existing record cannot prove the link, report the row as unavailable.
3. Bind the review to the run key, plan digest, catalog digest, source and target row IDs (catalog and ordinal), attempt and outcome versions, anchored location, file identity, size, version evidence and whole-archive SHA-256. Reject active writers, partial transfers, changed files, missing markers, links, reparse points, multiple hard links and nonregular inputs. Recheck after reading. Release the lock before displaying choices.
4. Keep matching in the shared Rust core. The desktop presents the result and any future CLI must use the same checks. Keep the ordinary verifier strict. An oversized member still fails whole-member verification.

### Bound the work before suggesting a match

Accept one unencrypted regular ZIP member with the expected safe name. Reject inconsistent headers, duplicate or extra entries, unsupported encodings or compression, unsafe paths and malformed or truncated streams. Reuse [verification bounds](../../../src/verification/bounds.rs) for 64 KiB reads, checked arithmetic, EOF probes and the 32 MiB directory ceiling.

Proposed initial limits are 256 MiB each for the archive and expanded member, 64 sources, 4 GiB total input and 4 GiB total expansion per review, 100,000 catalog records and 4,096 distinct candidate lengths per member. Check declared sizes before work and enforce actual byte counts while reading. Stop on overflow or excess. Never search a truncated candidate set. Check cancellation between bounded reads and candidate comparisons. Discard incomplete results.

Build a size index from the frozen catalog. Consider only positive lengths starting at byte zero. Stream the expanded member once, taking digest snapshots at ascending candidate lengths. Finish through EOF, checking the declared length and ZIP CRC even after finding a candidate. A complete catalog match takes precedence and leaves this recovery flow. Never search arbitrary offsets, strip a guessed amount of padding or accept a name match.

Require exact size and SHA-256 plus every other declared digest, including CRC32, MD5 and SHA-1 where present. Reject missing strong evidence, conflicting digests, unsupported required hashes, ambiguous identities or multiple matching lengths. Check uniqueness before filtering by approval. Never use region or selection to break a tie. Suppress duplicate claims on one target and explain the conflict.

## Review identity and consent

For each candidate, show the original request beside the matching record, including revision, region, current status, expected length, actual expanded length, proposed copy length, trailing byte count and digest evidence. Explain why the original failed and which identity will remain missing. Show blocked rows with their reasons.

- **Same row** — start unchecked. Allow bulk selection only for unique matches to their own failed requests.
- **Different failed row** — require individual confirmation of the specific source and target. Keep both original outcomes.
- **Previously unresolved** — require an additional explicit acknowledgment that the target was never selected for download. Limit this option to the same frozen catalog and approved region. Declining leaves it untouched.
- **Unavailable** — exclude skipped, out-of-region, already verified, ambiguous and needs-review targets. Never infer a wider scope from permission for a transfer.

Show the exact selected mappings, total bytes and proposed paths before **Create verified copies**. Changing a mapping, destination or input invalidates approval. Closing review has no filesystem effect.

## Publish and recheck separately

Follow the [shared destination design](2026-12-08-shared-download-destinations-design.md). A chosen parent can contain other files. Plan a new, uniquely named child with an isolated payload directory. Keep receipts and temporary data outside that directory. Reject overlap with source archives, managed run state and verified payloads. Validate every target component and reject collisions under the destination filesystem’s naming rules. Never replace, merge into or silently rename an existing target.

On apply, reacquire the run lock. Reopen through pinned directory handles and revalidate plan, attempts, ownership, versions, destination identity and available space. Repeat the complete source and matching checks against the reviewed mappings. Stale evidence requires a fresh review. Do not hold a lock while requesting a decision.

Create exclusive staging files on the destination volume. Write only each approved prefix, finish consuming the member and recheck the archive and source identity. Flush and independently hash the closed staged copy against the target record. Record each mapping, lengths, input and output hashes, plan identity and confirmation scope in a versioned local receipt. Keep collection details private.

Publish a completed payload directory with an atomic no-replace operation after a final identity and collision check. Refuse unsupported filesystem guarantees. On interruption or cancellation, preserve originals and any existing destination. Keep incomplete staging outside the payload and report its location. Never reuse unproven staging or count an interrupted operation as complete. If publication succeeded before receipt finalization, reconcile the exact published files by rechecking them before recording success. A repeat request cannot overwrite prior results.

Report reverified copies separately and compute coverage by the union of distinct target IDs with original verified IDs. Exclude missing or changed copies on recheck. Preserve all original Activity, Handoff, retry and sharing records. Users can explicitly add the separate payload folder as another source in Retro Distro and review its normal import plan. No automatic import, cleanup or seeding follows.

## Evidence required before shipping

- Reproduce the table from the preserved real run through native Activity. Compare the saved plan, outcomes, source identities and archive hashes before and after inspection. Confirm cancellation and declining review produce no copies.
- Exercise same-row selection alone, cross-row confirmation and refusal of the unresolved target separately. Verify each published byte count and digest independently. Confirm Handoff remains at 473 and ordinary verification still rejects all ten originals.
- Check changed inputs, stale attempts, duplicate destinations, ambiguous or weak records, excluded rows, resource limits, cancellation and interrupted publication. Use isolated working copies for destructive failure tests. Record any unexercised cases as open.
- Check the separate folder through Retro Distro’s normal review only with explicit import authority. Keep provider and collection details out of public evidence.

Implementation, platform qualification and live copy acceptance remain open. The first implementation step is a read-only inspector with no publication path.
