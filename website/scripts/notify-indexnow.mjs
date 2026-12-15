import { readFile } from 'node:fs/promises';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const origin = 'https://retrofetcher.com';
const endpoint = 'https://api.indexnow.org/indexnow';
export const keyFile = "indexnow-c2a440c8b32e444ca93377033c687967.txt";

export function validateKey(bytes) {
  const key = bytes.toString('utf8');
  if (!/^[a-f0-9]{32}$/.test(key) || keyFile !== 'indexnow-' + key + '.txt') {
    throw new Error('Invalid public IndexNow ownership marker');
  }
  return key;
}

// The generated sitemap uses flat, canonical documentation routes.
// Refuse foreign, noncanonical, duplicate, or unlisted paths before any I/O.
export function selectPages(sitemap, paths) {
  const allowed = new Set([...sitemap.matchAll(/<loc>([^<]+)<\/loc>/g)].map(match => match[1]));
  if (!paths.length || paths.length > 25 || new Set(paths).size !== paths.length) {
    throw new Error('Provide 1–25 distinct canonical sitemap paths');
  }
  return paths.map(path => {
    if (!/^\/(?:[a-z0-9]+(?:-[a-z0-9]+)*\/)?$/.test(path) || !allowed.has(origin + path)) {
      throw new Error('Not a canonical sitemap path: ' + path);
    }
    return { url: origin + path, file: '.' + path + 'index.html' };
  });
}

async function matchLive(url, expected, request) {
  if (!expected.length) throw new Error('Empty reviewed artifact: ' + url);
  const response = await request(url, {
    redirect: 'error',
    signal: AbortSignal.timeout(10000),
    headers: { 'Accept-Encoding': 'identity' },
  });
  if (response.status !== 200 || !response.body) {
    await response.body?.cancel();
    throw new Error('Unexpected live response: ' + url + ' HTTP ' + response.status);
  }
  const reader = response.body.getReader();
  let received = 0;
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      const next = received + value.byteLength;
      if (next > expected.length || !expected.subarray(received, next).equals(Buffer.from(value))) {
        throw new Error('Live bytes differ: ' + url);
      }
      received = next;
    }
    if (received !== expected.length) throw new Error('Live length differs: ' + url);
  } finally {
    await reader.cancel();
  }
}

// This operation is explicitly invoked by a maintainer, never a build hook.
// No POST can occur until every selected canonical page and key is verified.
export async function notifyPages(sitemap, paths, readArtifact, request = fetch) {
  const pages = selectPages(sitemap, paths);
  const keyBytes = await readArtifact(keyFile);
  const key = validateKey(keyBytes);
  const keyLocation = origin + '/' + keyFile;
  await matchLive(keyLocation, keyBytes, request);
  for (const page of pages) {
    await matchLive(page.url, await readArtifact(page.file), request);
  }
  const response = await request(endpoint, {
    method: 'POST',
    redirect: 'error',
    signal: AbortSignal.timeout(20000),
    headers: { 'Content-Type': 'application/json; charset=utf-8' },
    body: JSON.stringify({ host: 'retrofetcher.com', key, keyLocation, urlList: pages.map(page => page.url) }),
  });
  await response.body?.cancel();
  if (response.status !== 200 && response.status !== 202) {
    throw new Error('IndexNow HTTP ' + response.status + '; no automatic retry');
  }
  return { status: response.status, urls: pages.map(page => page.url) };
}

async function main() {
  const output = new URL('../dist/', import.meta.url);
  const sitemap = await readFile(new URL('sitemap-0.xml', output), 'utf8');
  const result = await notifyPages(sitemap, process.argv.slice(2), file => readFile(new URL(file, output)));
  console.log('IndexNow receipt, not indexing: ' + JSON.stringify(result));
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  main().catch(error => { console.error(error.message); process.exitCode = 1; });
}
