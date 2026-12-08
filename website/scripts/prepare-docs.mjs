import { mkdir, readFile, readdir, rm, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { assets, pageFile, pages, repositoryRefPath, repositoryRoot, repositoryUrl, websiteRoot } from './pages.mjs';

const contentDirectory = path.join(websiteRoot, 'src/content/docs');

async function writeChanged(filename, content) {
  let previous;
  try {
    previous = await readFile(filename);
  } catch (error) {
    if (error.code !== 'ENOENT') throw error;
  }
  const bytes = Buffer.isBuffer(content) ? content : Buffer.from(content);
  if (previous?.equals(bytes)) return;
  await mkdir(path.dirname(filename), { recursive: true });
  await writeFile(filename, bytes);
}

export async function prepareDocs() {
  // Read every source first. A missing source must fail without publishing a
  // partial set of generated pages.
  const generated = await Promise.all(pages.map(async (page) => {
    const source = await readFile(path.join(repositoryRoot, page.source), 'utf8');
    const heading = source.match(/^# ([^\r\n]+)\r?\n/);
    if (!heading) throw new Error(`${page.source} must begin with one Markdown H1 title.`);
    const metadata = [
      '---',
      `title: ${JSON.stringify(heading[1])}`,
      `description: ${JSON.stringify(page.description)}`,
      `editUrl: ${JSON.stringify(`${repositoryUrl}/edit/${repositoryRefPath}/${page.source}`)}`,
      '---',
      '',
    ].join('\n');
    return {
      filename: pageFile(page),
      content: metadata + source.slice(heading[0].length).replace(/^\r?\n/, ''),
    };
  }));
  await mkdir(contentDirectory, { recursive: true });
  const expected = new Set(generated.map((page) => page.filename));
  for (const entry of await readdir(contentDirectory, { withFileTypes: true })) {
    if (entry.isFile() && entry.name.endsWith('.md') && !expected.has(entry.name)) {
      await rm(path.join(contentDirectory, entry.name));
    }
  }
  for (const page of generated) {
    await writeChanged(path.join(contentDirectory, page.filename), page.content);
  }
  for (const asset of assets) {
    const content = await readFile(path.join(repositoryRoot, asset.source));
    await writeChanged(path.join(websiteRoot, 'public', asset.output), content);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  await prepareDocs();
  console.log(`Prepared ${pages.length} documentation pages and ${assets.length} assets.`);
}
