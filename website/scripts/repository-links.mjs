import { existsSync, statSync } from 'node:fs';
import path from 'node:path';
import { assets, pageFile, pages, pageUrl, repositoryRefPath, repositoryRoot, repositoryUrl, websiteRoot } from './pages.mjs';

const pagesByFile = new Map(pages.map((page) => [pageFile(page), page]));
const pagesBySource = new Map(pages.map((page) => [page.source, page]));
const assetsBySource = new Map(assets.map((asset) => [asset.source, asset]));
const contentDirectory = path.join(websiteRoot, 'src/content/docs');

function walk(node, visit) {
  visit(node);
  for (const child of node.children || []) walk(child, visit);
}

// Rewrite Markdown AST links only. Code examples and literal screenshot
// placeholders remain exactly as authored in the canonical source.
export default function repositoryLinks() {
  return (tree, file) => {
    const page = pagesByFile.get(path.relative(contentDirectory, file.path));
    if (!page) return;
    const sourceDirectory = path.dirname(path.join(repositoryRoot, page.source));
    const imageDefinitions = new Set();
    walk(tree, (node) => {
      if (node.type === 'imageReference') imageDefinitions.add(node.identifier);
    });
    walk(tree, (node) => {
      if (!['link', 'image', 'definition'].includes(node.type)) return;
      let original = node.url;
      const repositoryPrefix = `${repositoryUrl}/blob/main/`;
      const repositoryRelative = original.startsWith(repositoryPrefix);
      if (repositoryRelative) original = original.slice(repositoryPrefix.length);
      else if (/^(?:[a-z][a-z0-9+.-]*:|\/\/|#)/i.test(original)) return;

      const separator = original.search(/[?#]/);
      const pathname = separator < 0 ? original : original.slice(0, separator);
      const suffix = separator < 0 ? '' : original.slice(separator);
      const target = path.resolve(repositoryRelative ? repositoryRoot : sourceDirectory, decodeURIComponent(pathname));
      const relative = path.relative(repositoryRoot, target).split(path.sep).join('/');
      if (relative.startsWith('../') || path.isAbsolute(relative) || !existsSync(target)) {
        file.fail(`Broken repository link in ${page.source}: ${node.url}`, node);
      }
      const destination = pagesBySource.get(relative);
      const asset = assetsBySource.get(relative);
      if (destination) node.url = pageUrl(destination) + suffix;
      else if (asset) node.url = `/${asset.output}${suffix}`;
      else {
        const isImage = node.type === 'image' || (node.type === 'definition' && imageDefinitions.has(node.identifier));
        if (isImage) file.fail(`Add ${relative} to the site's explicit asset list before embedding it.`, node);
        const kind = statSync(target).isDirectory() ? 'tree' : 'blob';
        node.url = `${repositoryUrl}/${kind}/${repositoryRefPath}/${relative.split('/').map(encodeURIComponent).join('/')}${suffix}`;
      }
    });
  };
}
