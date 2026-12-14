import { readFile, readdir, stat } from 'node:fs/promises';
import path from 'node:path';
import { websiteRoot } from './pages.mjs';
import { keyFile, validateKey } from './notify-indexnow.mjs';

const output = path.join(websiteRoot, 'dist');
const origin = 'https://documentation.invalid';

async function htmlFiles(directory) {
  const entries = await readdir(directory, { withFileTypes: true });
  const files = await Promise.all(entries.map((entry) => {
    const filename = path.join(directory, entry.name);
    return entry.isDirectory() ? htmlFiles(filename) : entry.name.endsWith('.html') ? [filename] : [];
  }));
  return files.flat();
}

function attribute(tag, name) {
  const match = tag.match(new RegExp(`\\b${name}=(?:"([^"]*)"|'([^']*)')`));
  return match?.[1] ?? match?.[2];
}

function decoded(value) {
  return value.replaceAll('&amp;', '&').replaceAll('&#38;', '&');
}

const files = await htmlFiles(output);
const ids = new Map();
for (const filename of files) {
  const html = await readFile(filename, 'utf8');
  ids.set(filename, new Set([...html.matchAll(/\bid=(?:"([^"]*)"|'([^']*)')/g)].map((m) => m[1] ?? m[2])));
}
let checked = 0;
const failures = [];
validateKey(await readFile(path.join(output, keyFile)));
// Crawlers need the canonical sitemap discovery endpoint at the site root.
const robots = await readFile(path.join(output, 'robots.txt'), 'utf8');
const expectedRobots = 'User-agent: *\nAllow: /\nSitemap: https://retrofetcher.com/sitemap-index.xml\n';
if (robots !== expectedRobots) {
  failures.push('robots.txt: expected public crawling and the canonical sitemap index URL');
}
const sitemap = await readFile(path.join(output, 'sitemap-index.xml'), 'utf8');
if (!sitemap.includes('<loc>https://retrofetcher.com/sitemap-0.xml</loc>')) {
  failures.push('sitemap-index.xml: expected the canonical generated sitemap URL');
}
if (!(await stat(path.join(output, 'sitemap-0.xml'))).isFile()) {
  failures.push('sitemap-0.xml: expected the generated sitemap');
}
for (const filename of files) {
  const relative = path.relative(output, filename).split(path.sep).join('/');
  const location = new URL(relative.endsWith('index.html') ? relative.slice(0, -10) : relative, `${origin}/`);
  const html = await readFile(filename, 'utf8');
  // Declare both supported themes in the initial HTML, before scripts run.
  const head = html.match(/<head\b[^>]*>([\s\S]*?)<\/head>/i)?.[1] ?? '';
  const schemes = [...head.matchAll(/<meta\b[^>]*>/gi)]
    .map(([tag]) => tag)
    .filter((tag) => attribute(tag, 'name') === 'color-scheme');
  if (schemes.length !== 1 || attribute(schemes[0], 'content') !== 'light dark') {
    failures.push(`${relative}: expected one color-scheme meta tag declaring light dark`);
  }
  for (const [tag] of html.matchAll(/<(?:a|link|script|img|source)\b[^>]*>/g)) {
    const value = attribute(tag, 'href') ?? attribute(tag, 'src');
    if (!value || /^(?:[a-z][a-z0-9+.-]*:|\/\/)/i.test(value)) continue;
    const url = new URL(decoded(value), location);
    let target = path.join(output, decodeURIComponent(url.pathname));
    try {
      if ((await stat(target)).isDirectory()) target = path.join(target, 'index.html');
      if (!(await stat(target)).isFile()) throw new Error('not a file');
      if (url.hash && target.endsWith('.html') && !ids.get(target)?.has(decodeURIComponent(url.hash.slice(1)))) {
        throw new Error(`missing anchor ${url.hash}`);
      }
      checked++;
    } catch (error) {
      failures.push(`${relative}: ${value} (${error.code || error.message})`);
    }
  }
}
if (failures.length) throw new Error(`Built-site validation failed:\n${failures.join('\n')}`);
console.log(`Checked ${checked} local links/assets and their HTML anchors across ${files.length} built pages; verified color-scheme declarations.`);
