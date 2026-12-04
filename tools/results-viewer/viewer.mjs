import perspective from "@perspective-dev/client";
import workerSource from "@perspective-dev/client/dist/cdn/perspective-server.worker.js";
import perspectiveViewer from "@perspective-dev/viewer";
import "@perspective-dev/viewer-datagrid";
import server from "@perspective-dev/server/dist/wasm/perspective-server.wasm";
import viewerWasm from "@perspective-dev/viewer/dist/wasm/perspective-viewer.wasm";
import { readReport } from "./report.mjs";

const file = document.querySelector("#file");
const grid = document.querySelector("perspective-viewer");
const statusLine = document.querySelector("#status-line");
const toolbar = document.querySelector("#toolbar");
const summary = document.querySelector("#summary");
const provider = document.querySelector("#provider");
const status = document.querySelector("#status-filter");
const layout = document.querySelector("#layout");
const maxReportBytes = 64 * 1024 * 1024;
const format = new Intl.NumberFormat();
const rowColumns = [
  "Provider", "Status", "Set", "Component",
  "Expected bytes", "Listed transfer bytes", "Source file", "Detail",
];

let engine;
let table;
try {
  await perspectiveViewer.init({ server, viewer: viewerWasm });
  // The default worker falls back to dynamic JavaScript evaluation on file URLs.
  // Supply the bundled worker directly so the page can keep evaluation disabled.
  const workerUrl = URL.createObjectURL(new Blob([workerSource], { type: "text/javascript" }));
  try {
    // The bundled source has no module imports; classic works with file:// opaque origins.
    const worker = new Worker(workerUrl, { type: "classic" });
    engine = await perspective.worker(Promise.resolve(worker));
  } finally {
    URL.revokeObjectURL(workerUrl);
  }
  file.disabled = false;
} catch {
  statusLine.textContent = "The viewer could not start in this browser.";
}

file.addEventListener("change", async () => {
  const chosen = file.files[0];
  file.value = "";
  if (!chosen) return;
  file.disabled = true;
  toolbar.disabled = true;
  statusLine.textContent = "Reading report…";
  try {
    if (chosen.size > maxReportBytes) {
      throw new Error("The viewer accepts CSV reports up to 64 MiB.");
    }
    const result = readReport(await chosen.text());
    await showReport(result);
    statusLine.textContent = chosen.name;
  } catch (error) {
    statusLine.textContent = error.message;
  } finally {
    file.disabled = false;
    toolbar.disabled = !table;
  }
});

toolbar.addEventListener("change", async () => {
  toolbar.disabled = true;
  try {
    await updateView();
  } catch {
    statusLine.textContent = "The grid could not apply this view.";
  } finally {
    toolbar.disabled = false;
  }
});

async function showReport(result) {
  const next = await engine.table(
    Object.fromEntries(rowColumns.map((column) => [column, "string"])),
  );
  const previous = table;
  try {
    await next.update(result.rows);
    resetFilter(provider, "All providers", result.rows.map((row) => row.Provider));
    resetFilter(status, "All outcomes", result.rows.map((row) => row.Status));
    layout.value = "grouped";
    grid.hidden = false;
    await grid.load(next);
    await updateView();
  } catch (error) {
    if (previous) await grid.load(previous);
    else grid.hidden = true;
    await next.delete();
    throw error;
  }
  table = next;
  if (previous) await previous.delete();
  summary.hidden = false;
  document.querySelector("#components").textContent = format.format(result.rows.length);
  document.querySelector("#verified").textContent = format.format(result.verified);
  document.querySelector("#output-bytes").textContent =
    formatBytes(result.expected, result.unknownExpected);
  document.querySelector("#transfer-bytes").textContent =
    formatBytes(result.listed, result.unknownTransfers);
}

function resetFilter(select, label, values) {
  const options = Array.from(new Set(values)).sort();
  select.replaceChildren(new Option(label, ""), ...options.map((value) => new Option(value, value)));
}

function formatBytes(bytes, unknown) {
  return format.format(bytes) + (unknown ? ` + ${format.format(unknown)} unknown` : "");
}

async function updateView() {
  const filter = [];
  if (provider.value) filter.push(["Provider", "==", provider.value]);
  if (status.value) filter.push(["Status", "==", status.value]);
  const grouped = layout.value === "grouped";
  await grid.restore({
    plugin: "Datagrid",
    group_by: grouped ? ["Provider", "Status"] : [],
    columns: grouped ? ["Component"] : rowColumns,
    aggregates: { Component: "count" },
    filter,
  });
}
