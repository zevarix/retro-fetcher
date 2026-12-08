# Retro Fetcher documentation site

This is the Astro/Starlight presentation of the repository's maintained Markdown
documentation. Authored pages stay in `docs/` and `CONTRIBUTING.md`. The curated
mapping in [scripts/pages.mjs](scripts/pages.mjs) selects the site pages, route
names, and descriptions. Source and research material outside that mapping stays
in the repository.

## Run locally

Use Node.js 22.23.4 or newer. Run these commands in `website/`:

```sh
npm ci
npm run dev
```

Astro prints the local development URL. The source integration generates ignored
Starlight pages before startup and watches the mapped Markdown and assets for
changes. Edit the canonical repository files while the development server runs.
Changes to the page mapping or Astro configuration require restarting the server.

Repository source and edit links use `main` by default. For a branch preview,
set `DOCS_REPOSITORY_REF` to the actual branch, tag, or commit before starting
development or building. For example, in a POSIX shell:

```sh
DOCS_REPOSITORY_REF=docs/my-change npm run build
```

In PowerShell, set `$env:DOCS_REPOSITORY_REF = 'docs/my-change'` before the npm
command. The setting applies to generated edit links and repository links from
the Markdown. Explicitly pinned source URLs keep their original revisions.
Restart the development server after changing this setting.

Build and check the static result:

```sh
npm run build
npm run preview
```

The build includes Starlight's search index, then checks local links, referenced
assets, and HTML anchors in `dist/`. `npm run check-links` repeats that check on an
existing build. `npm run prepare-docs` generates the pages and assets without
running Astro.

## Keep one source for each page

The preparation script adds front matter and uses the source H1 as the page
title. It removes that H1 from the generated body so Starlight renders the title
once. A focused remark transform preserves code examples while translating
Markdown links to site routes, copied diagram assets, or repository source links.
The per-page edit link points to the original Markdown file.

Do not edit or commit `src/content/docs/`, `public/diagrams/`, or `public/icons/`:
they are generated. The maintained diagram is
[`docs/diagrams/contributor-workflow.d2`](../docs/diagrams/contributor-workflow.d2);
its checked-in SVG supplies the site's diagram. The icon comes from the desktop
app's existing asset.

When adding a page, add its canonical source and route to `scripts/pages.mjs`,
include it in the explicit sidebar in `astro.config.mjs`, and run the build.
Routes must be unique flat names such as `getting-started`; the empty route is
reserved for the home page. Nested routes are not part of this site's mapping.
Screenshot placeholders are literal text until the redesigned native application
has been qualified. Design-study images should not be substituted for current
application screenshots.

## Scope of validation and deployment

The static link check does not exercise search, navigation controls, appearance,
or native application behavior. Inspect the generated site in a browser for
those website interactions and record which viewports and color schemes you
checked. Native app acceptance remains separate.

This directory includes no deployment workflow or hosting configuration. Choose
the production URL and any base path before deployment, then set Astro's `site`
and, when required, `base` and recheck the generated routes and assets. The local
site currently uses the root path.
