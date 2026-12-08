import { defineConfig } from 'astro/config';
import { unified } from '@astrojs/markdown-remark';
import starlight from '@astrojs/starlight';
import path from 'node:path';
import { assets, pages, repositoryRefPath, repositoryRoot, repositoryUrl } from './scripts/pages.mjs';
import { prepareDocs } from './scripts/prepare-docs.mjs';
import repositoryLinks from './scripts/repository-links.mjs';

function repositoryDocs() {
  return {
    name: 'retro-fetcher-repository-docs',
    hooks: {
      'astro:config:setup': async () => prepareDocs(),
      'astro:server:setup': ({ server, logger }) => {
        const sources = new Set([...pages, ...assets].map(({ source }) => path.join(repositoryRoot, source)));
        server.watcher.add([...sources]);
        let pending = Promise.resolve();
        server.watcher.on('all', (event, filename) => {
          if (!['add', 'change', 'unlink'].includes(event) || !sources.has(filename)) return;
          pending = pending.then(prepareDocs).catch((error) => logger.error(error.message));
        });
      },
    },
  };
}

export default defineConfig({
  site: 'https://retrofetcher.com',
  trailingSlash: 'always',
  markdown: { processor: unified({ remarkPlugins: [repositoryLinks] }) },
  integrations: [
    repositoryDocs(),
    starlight({
      title: 'Retro Fetcher',
      description: 'Guides for reviewed downloads, verification, recovery, and contributing to Retro Fetcher.',
      logo: { src: '../gui/assets/retro-fetcher-256.png' },
      favicon: '/icons/retro-fetcher.png',
      // The theme selector owns the palette; Safari must not auto-darken light mode.
      head: [{ tag: 'meta', attrs: { name: 'color-scheme', content: 'light dark' } }],
      social: [{ icon: 'github', label: 'GitHub', href: 'https://github.com/zevarix/retro-fetcher' }],
      editLink: { baseUrl: `${repositoryUrl}/edit/${repositoryRefPath}/` },
      components: { Header: './src/components/ProductHeader.astro' },
      sidebar: [
        {
          label: 'Start here',
          items: [
            { label: 'Product homepage', link: '/' },
            { label: 'Documentation overview', slug: 'docs' },
            { label: 'Install a candidate', slug: 'install' },
            { label: 'First verified download', slug: 'getting-started' },
            { label: 'Understanding DATs', slug: 'understanding-dats' },
          ],
        },
        {
          label: 'Use Retro Fetcher',
          items: [
            { label: 'Browse catalogs', slug: 'browsing-catalogs' },
            { label: 'Sources and settings', slug: 'sources' },
            { label: 'Catalog batches and recovery', slug: 'catalog-batches' },
            { label: 'Download activity', slug: 'activity' },
            { label: 'Torrents and sharing', slug: 'torrent-sharing' },
            { label: 'Verification explained', slug: 'verification' },
            { label: 'Retro Distro handoff', slug: 'retro-distro-handoff' },
            { label: 'Troubleshooting', slug: 'troubleshooting' },
          ],
        },
        {
          label: 'Reference',
          items: [
            { label: 'Settings reference', slug: 'settings' },
            { label: 'Command-line workflow', slug: 'cli' },
            { label: 'Privacy and responsible use', slug: 'responsible-use' },
            { label: 'FAQ', slug: 'faq' },
          ],
        },
        {
          label: 'Contribute',
          items: [
            { label: 'Understand the workflow', slug: 'contributor-workflow' },
            { label: 'Development and checks', slug: 'contributing' },
            { label: 'Build a candidate', slug: 'candidate-build' },
          ],
        },
        { label: 'Candidate notes', slug: 'first-release-notes' },
      ],
    }),
  ],
});
