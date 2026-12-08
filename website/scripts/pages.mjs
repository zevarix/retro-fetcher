import { fileURLToPath } from 'node:url';

export const repositoryRoot = fileURLToPath(new URL('../../', import.meta.url));
export const websiteRoot = fileURLToPath(new URL('../', import.meta.url));
export const repositoryUrl = 'https://github.com/zevarix/retro-fetcher';
export const repositoryRefPath = (process.env.DOCS_REPOSITORY_REF?.trim() || 'main')
  .split('/').map(encodeURIComponent).join('/');

// Authored prose stays in these repository files. The generated copies only add
// Starlight metadata; do not edit website/src/content/docs/ directly.
export const pages = [
  {
    source: 'docs/README.md', route: '',
    description: 'Find the right Retro Fetcher guide for installation, acquisition, recovery, and contributing.',
  },
  {
    source: 'docs/getting-started.md', route: 'getting-started',
    description: 'Complete a small reviewed download and understand the verified result.',
  },
  {
    source: 'docs/install.md', route: 'install',
    description: 'Verify and run a packaged Retro Fetcher candidate on Windows, Linux, or macOS.',
  },
  {
    source: 'docs/sources.md', route: 'sources',
    description: 'Configure available source adapters, search order, local scopes, and sharing preferences.',
  },
  {
    source: 'docs/catalog-batches.md', route: 'catalog-batches',
    description: 'Review multiple catalogs, approve a batch, and continue or recover its work.',
  },
  {
    source: 'docs/retro-distro-handoff.md', route: 'retro-distro-handoff',
    description: 'Qualify current verified files for a separate reviewed import into Retro Distro.',
  },
  {
    source: 'docs/troubleshooting.md', route: 'troubleshooting',
    description: 'Diagnose discovery, download, recovery, and verification problems.',
  },
  {
    source: 'docs/cli.md', route: 'cli',
    description: 'Use the command-line workflow for plans, approvals, downloads, and recovery.',
  },
  {
    source: 'docs/contributor-workflow.md', route: 'contributor-workflow',
    description: 'Follow acquisition through the shared Rust core and locate the code for a contribution.',
  },
  {
    source: 'CONTRIBUTING.md', route: 'contributing',
    description: 'Set up a source checkout, check the affected packages, and review your changes.',
  },
  {
    source: 'docs/candidate-build.md', route: 'candidate-build',
    description: 'Package an exact reviewed revision and record native qualification evidence.',
  },
  {
    source: 'docs/first-release-notes.md', route: 'first-release-notes',
    description: 'Read the development candidate scope and its relationship to the desktop redesign.',
  },
];

export const assets = [
  {
    source: 'docs/diagrams/contributor-workflow.svg',
    output: 'diagrams/contributor-workflow.svg',
  },
  {
    source: 'gui/assets/retro-fetcher-256.png',
    output: 'icons/retro-fetcher.png',
  },
];

export function pageFile(page) {
  return `${page.route || 'index'}.md`;
}

export function pageUrl(page) {
  return page.route ? `/${page.route}/` : '/';
}

const routes = new Set();
for (const { route } of pages) {
  if (typeof route !== 'string' || (route !== '' && !/^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(route)) || route === 'index') {
    throw new Error(`Documentation routes must be flat names; use an empty route for the home page: ${route}`);
  }
  if (routes.has(route)) throw new Error(`Duplicate documentation route: ${route}`);
  routes.add(route);
}
