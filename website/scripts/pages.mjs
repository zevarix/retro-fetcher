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
    source: 'docs/understanding-dats.md', route: 'understanding-dats',
    description: 'Understand DATs, FixDATs, catalog identities, regions, and components.',
  },
  {
    source: 'docs/browsing-catalogs.md', route: 'browsing-catalogs',
    description: 'Choose catalog metadata, retain picks, and review the effective scope.',
  },
  {
    source: 'docs/activity.md', route: 'activity',
    description: 'Read selected-transfer progress, catalog outcomes, diagnostics, and recovery.',
  },
  {
    source: 'docs/torrent-sharing.md', route: 'torrent-sharing',
    description: 'Understand v1 torrent metadata, peer waits, reviewed sharing, and upload limits.',
  },
  {
    source: 'docs/settings.md', route: 'settings',
    description: 'Look up local settings, defaults, storage operations, and persistence.',
  },
  {
    source: 'docs/verification.md', route: 'verification',
    description: 'Distinguish listing evidence, transfer checks, DAT verification, and current Handoff.',
  },
  {
    source: 'docs/responsible-use.md', route: 'responsible-use',
    description: 'Understand local data, provider requests, peer participation, and responsible use.',
  },
  {
    source: 'docs/faq.md', route: 'faq',
    description: 'Answers to common questions about catalogs, downloads, recovery, and releases.',
  },
  {
    source: 'docs/README.md', route: 'docs',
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
  {
    source: 'docs/screenshots/browse-picks.png',
    output: 'screenshots/browse-picks.png',
  },
  {
    source: 'docs/screenshots/activity-components.png',
    output: 'screenshots/activity-components.png',
  },
  {
    source: 'docs/screenshots/activity-diagnostics.png',
    output: 'screenshots/activity-diagnostics.png',
  },
  {
    source: 'docs/screenshots/settings-sources.png',
    output: 'screenshots/settings-sources.png',
  },
  {
    source: 'docs/screenshots/settings-sharing-limits.png',
    output: 'screenshots/settings-sharing-limits.png',
  },
  {
    source: 'docs/screenshots/activity-reopened-run.png',
    output: 'screenshots/activity-reopened-run.png',
  },
  {
    source: 'docs/screenshots/recovery-review.png',
    output: 'screenshots/recovery-review.png',
  },
  {
    source: 'docs/screenshots/storage-inspection.png',
    output: 'screenshots/storage-inspection.png',
  },
  {
    source: 'docs/screenshots/storage-removal-review.png',
    output: 'screenshots/storage-removal-review.png',
  },
  {
    source: 'docs/screenshots/torrent-targets.png',
    output: 'screenshots/torrent-targets.png',
  },
  {
    source: 'docs/screenshots/torrent-companions.png',
    output: 'screenshots/torrent-companions.png',
  },
  {
    source: 'docs/screenshots/sharing-choice.png',
    output: 'screenshots/sharing-choice.png',
  },
  {
    source: 'docs/screenshots/sharing-session.png',
    output: 'screenshots/sharing-session.png',
  },
  {
    source: 'docs/screenshots/sample-review.png',
    output: 'screenshots/sample-review.png',
  },
  {
    source: 'docs/screenshots/sample-download-review.png',
    output: 'screenshots/sample-download-review.png',
  },
  {
    source: 'docs/screenshots/sample-verified.png',
    output: 'screenshots/sample-verified.png',
  },
  {
    source: 'docs/screenshots/sample-handoff.png',
    output: 'screenshots/sample-handoff.png',
  },
  {
    source: 'docs/screenshots/batch-catalogs.png',
    output: 'screenshots/batch-catalogs.png',
  },
  {
    source: 'docs/screenshots/batch-download-review.png',
    output: 'screenshots/batch-download-review.png',
  },
  {
    source: 'docs/screenshots/handoff-partial.png',
    output: 'screenshots/handoff-partial.png',
  },
];

export function pageFile(page) {
  return `${page.route}.md`;
}

export function pageUrl(page) {
  return `/${page.route}/`;
}

const routes = new Set();
for (const { route } of pages) {
  if (typeof route !== 'string' || !/^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(route) || route === 'index') {
    throw new Error(`Documentation routes must be nonempty flat names; the homepage is a separate Astro page: ${route}`);
  }
  if (routes.has(route)) throw new Error(`Duplicate documentation route: ${route}`);
  routes.add(route);
}

