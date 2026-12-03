import { parse } from "csv-parse/browser/esm/sync";

const REQUIRED_COLUMNS = [
  "catalog_sha256",
  "set",
  "component",
  "expected_bytes",
  "status",
  "provider",
  "source_item",
  "source_file",
  "transfer_bytes",
];

export function readReport(csv) {
  const report = parse(csv, {
    bom: true,
    skip_empty_lines: true,
    columns(headers) {
      if (new Set(headers).size !== headers.length ||
          REQUIRED_COLUMNS.some((column) => !headers.includes(column))) {
        throw new Error("Choose a Retro Fetcher results or review CSV.");
      }
      return headers;
    },
  });
  if (report.length === 0) {
    throw new Error("This CSV has no result rows.");
  }
  const catalog = report[0].catalog_sha256;
  if (!/^[0-9a-f]{64}$/i.test(catalog) ||
      report.some((row) => row.catalog_sha256 !== catalog || !row.status || !row.component)) {
    throw new Error("The CSV must describe one catalog with a component and status on every row.");
  }

  const transfers = new Map();
  let expected = 0n;
  let unknownExpected = 0;
  let verified = 0;
  const rows = report.map((row) => {
    const bytes = readBytes(row.expected_bytes);
    if (bytes === null) unknownExpected += 1;
    else expected += bytes;
    const status = displayStatus(row.status);
    if (status === "Verified" || status === "Already verified") verified += 1;
    if (row.provider && row.source_item && row.source_file) {
      // A CSV records a listed locator and its checksums. Keep different
      // listings distinct even if their displayed source and path coincide.
      const locator = [
        row.provider, row.source_item, row.source_file, row.transfer_bytes,
        row.listing_md5 ?? "", row.listing_sha256 ?? "",
      ];
      transfers.set(JSON.stringify(locator), readBytes(row.transfer_bytes));
    }
    return {
      Provider: row.provider || "No source",
      Status: status,
      Set: row.set,
      Component: row.component,
      "Expected bytes": row.expected_bytes,
      "Listed transfer bytes": row.transfer_bytes,
      "Source file": row.source_file,
      Detail: row.detail ?? "",
    };
  });

  let listed = 0n;
  let unknownTransfers = 0;
  for (const size of transfers.values()) {
    if (size === null) unknownTransfers += 1;
    else listed += size;
  }
  return { rows, verified, expected, unknownExpected, listed, unknownTransfers };
}

function displayStatus(value) {
  const status = value.replaceAll("_", " ");
  return status[0].toUpperCase() + status.slice(1);
}

function readBytes(value) {
  if (value === "") return null;
  if (!/^\d{1,20}$/.test(value) || BigInt(value) > 18446744073709551615n) {
    throw new Error("The CSV has an invalid byte count.");
  }
  return BigInt(value);
}
