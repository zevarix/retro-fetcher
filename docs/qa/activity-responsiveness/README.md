# Busy indicators and Activity delivery

This check qualifies the native UI behavior from #187. A successful file transfer
does not pass if Activity, elapsed time, progress or Stop remains stale.

## Native sequence on Windows and macOS

Use an isolated source configuration, a new owned output folder and authorized
files with known digests. Retain the stopped workspace's original records and
hashes before recovery.

1. Discover a catalog and visually inspect unknown/known discovery progress.
2. Start a transfer long enough to observe changing received bytes and elapsed
   time. Inspect the busy icon and determinate progress; activate Stop normally.
3. Confirm the stopped state and actual attempt byte counts. Close normally,
   reopen the saved workspace, inspect recorded Activity and review eligible
   recovery. Completed rows must remain preserved.
4. Start recovery, then provide no extra input to make it finish. Observe progress
   and inspect the terminal screen as soon as the output/result becomes verified.
   Activity must acknowledge completion promptly and show no obsolete pending or
   stopped state. A moving icon alone is not responsiveness evidence.
5. Inspect the verified handoff, its verification progress and final counts.
   Independently verify payload digests and original-record preservation.
6. Where a controlled torrent fixture is available, inspect indeterminate shared
   transfer preparation and its transition to measured progress.
7. Repeat with the system's existing reduced-motion setting when available;
   indicators should remain legible and static without suppressing real updates.

Inspect light/dark appearance and a compact window for changed layout or clipped
labels. Record exact source/binary identity, native interaction, screen evidence,
completion delay, actual hashes and any external provider limitation separately.

The regression uses a deterministic GPUI window to prove that the production
busy animation leaves immediate display-frame callbacks idle, continues from
timer ticks and schedules no animation work under reduced motion. Native Mac
qualification remains necessary for the platform dispatch starvation scenario.
