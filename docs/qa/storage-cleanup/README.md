# Native storage cleanup acceptance

Run the actual desktop application against an isolated, owned synthetic workspace.
Keep host paths and payloads local. Before applying cleanup, save a baseline of
every file's relative path, byte length and hash. Preserve original output,
verified Handoff files, approval/results, ownership records and unrelated controls.

## Review navigation regression

Use a completed-cache fixture with twelve removal candidates and twelve retained
boundary files, so the first details page has twenty rows and the last has four.

1. Open Settings and choose the fixture's download folder.
2. Inspect the category counts, then choose **Review completed cache**.
3. Review all twelve exact removal paths. Scroll to **Details 1–20 of 24**.
4. Select **Next**. The viewport must return to the Storage review summary and
   show the beginning of the new details page. It must not land in Sources or
   Torrent sharing. Scroll as needed to see **Details 21–24 of 24**.
5. Select **Previous**. The Storage review summary and the first page must be
   visible again. The selected removal count and byte total must remain unchanged.
6. Repeat at the minimum supported window size. Check that long folder and
   candidate paths remain readable and the pager and actions remain reachable.
7. Start another inspection/review from a scrolled state. The new storage result
   must remain discoverable at the top of Settings.

Capture and personally inspect the inventory, both review pages and the compact
layout on Windows and macOS. The original regression was caused by retaining the
whole Settings scroll offset when a shorter details page replaced the first.

## Apply and preservation

After reviewing exact paths, apply the completed-cache review. Compare the
workspace with the baseline: only the selected cache files may be absent. Recheck
the inventory and the reported released byte total.

Also qualify incomplete discard as an explicit separate choice; a byte change
after review must reject the stale candidate set before deletion; an old running
sharing manager must retain its cache until its lease is released and a fresh
review is accepted. Stop must report any removals already completed and preserve
the rest. Use the shared core's gated synthetic fixture generator where useful;
fixture setup checks do not replace native visual and functional acceptance.

## Busy progress and Stop delivery

Use an isolated synthetic fixture large enough to keep inspection or cleanup
active for several seconds. Inspect the initial busy label before the first
measurement, the live phase/count/byte display, and the determinate file bar when
a total is known. The two Storage spinners use the same paced indicator as the
main workflow; the file-progress value remains the measured file fraction.

Observe a complete operation without extra input, process sampling, or an action
intended to stimulate repaint. Phase/count/elapsed changes and the terminal
result must arrive while the window remains open. An animating spinner alone
does not establish that progress or completion delivery works.

For cleanup, first Stop during read-only validation and verify that no candidate
was removed. In a separate reviewed attempt, Stop after at least one removal;
the terminal result must accurately list completed removals and retained files.
Compare the final directory inventory and hashes with the baseline. Capture and
personally inspect active, stopping and settled states on Windows and macOS,
including a compact window. Preserve all original/Handoff files and prior
approval, result and sharing records.

During either Stop scenario, the local-byte total must settle with the work. A
recheck may read both the retained output and cache, but it must never repeatedly
count the same chunk while Stopping. Verify that cancellation during a retained
original/Handoff recheck returns promptly, preserves the current candidate, and
keeps any prior removals accurately reported.
