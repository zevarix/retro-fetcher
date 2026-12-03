# Offline results viewer

Open a Retro Fetcher CSV and inspect its components by provider and outcome. Choose **Component rows** after filtering to inspect the original set, component, and result. The summary shows whole-report totals even when the grid is filtered.

## Build and open

From the repository root with Node.js 22 or later, run:

```sh
npm --prefix tools/results-viewer ci
npm --prefix tools/results-viewer run build
```

Open `tools/results-viewer/dist/results-viewer.html` in a browser. The built page embeds Perspective's grid, worker, and WebAssembly. It reads a selected CSV from memory and runs offline without a web server.

Choose an existing `results-*.csv` to inspect a single attempt, or create a report that reconciles retries.

```sh
retro-fetcher workspace-status reviewed.json --workspace collection-download --export-csv workspace-results.csv
```

That export uses the saved plan's latest recorded workspace outcomes. A CSV from `export-csv` shows plan review rows, so its selected rows are still awaiting verification.

**Expected output bytes** sums the known DAT sizes across all rows. **Listed transfer bytes** sums the known sizes across distinct CSV source listings, counting a shared package once. It describes the listed package sizes, which can differ from the bytes moved on a retry. Blank sizes stay visible. Reports up to 64 MiB can be opened.

This repository tool keeps the experiment outside the native desktop package. It adds about 6.3 MiB for the generated page and requires Node.js at build time. The provider and outcome grid passed an offline Chromium check. Keep it optional while evaluating which results views belong in the desktop.
