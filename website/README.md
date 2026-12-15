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

Do not edit or commit `src/content/docs/`, `public/diagrams/`, `public/icons/`,
or `public/screenshots/`: they are generated. The maintained diagram is
[`docs/diagrams/contributor-workflow.d2`](../docs/diagrams/contributor-workflow.d2);
its checked-in SVG supplies the site's diagram. The icon comes from the desktop
app's existing asset.

When adding a page, add its canonical source and route to `scripts/pages.mjs`,
include it in the explicit sidebar in `astro.config.mjs`, and run the build.
Routes must be unique nonempty flat names such as `getting-started`. The
canonical documentation overview is `/docs/`; existing guide URLs remain at
the domain root. The product homepage is authored separately in
[`src/pages/index.astro`](src/pages/index.astro) with the Starlight splash layout,
shared search/theme controls and a homepage-only header. Nested routes are not
part of the generated documentation mapping.
Keep native screenshots in [`docs/screenshots/`](../docs/screenshots/README.md),
with the source revision, capture provenance, dimensions, and privacy review.
Register each image in `scripts/pages.mjs`. Use literal capture briefs for
screens not yet qualified; do not substitute design-study mockups for current
native application screenshots.

## Scope of validation

The static link check does not exercise search, navigation controls, appearance,
or native application behavior. Inspect the generated site in a browser for
those website interactions and record which viewports and color schemes you
checked. Native app acceptance remains separate.

## Publish with GitHub Pages

The canonical site is **https://retrofetcher.com**. Astro's `site` setting owns
that origin, and routes use the domain root. Keep `base` unset for this custom
domain; `/retro-fetcher/` is not part of the public URL structure.
The maintained `public/robots.txt` advertises the generated
`sitemap-index.xml` at the canonical origin; built-site validation checks
that both crawler-discovery files are published.

The [Documentation site workflow](../.github/workflows/documentation-pages.yml)
builds on relevant pull requests and pushes to `main`. It can also be run from
Actions with **Run workflow**.

| Event | Build and validation | Publication |
| --- | --- | --- |
| Pull request targeting `main` | Install locked dependencies, build all site pages and search, and check local links/assets/anchors. | Build only. |
| Relevant push to `main` | Run the same checks and upload the resulting Pages artifact. | Deploy that artifact after the build succeeds. |
| Manual run on `main` | Run the same build and checks. | Deploy after success. |
| Manual run on another branch | Run the same build and checks. | Build only. |

Only the deployment job has `pages: write` and `id-token: write` permissions.
PR builds use a read-only repository token. Deployments target the `github-pages`
environment and are serialized without cancelling a publication already in
progress. Superseded builds for the same PR or branch can be cancelled.

Repository Pages settings own the GitHub Actions publishing source, custom
domain, and HTTPS configuration. DNS is managed separately. The workflow reads
that Pages configuration and publishes the verified static output; it does not
need a hosting password or an additional deployment secret.

### Search discovery notifications

The maintained root IndexNow text file is a deliberately public,
host-specific ownership marker, not a private credential. Build validation
checks that the marker is present and valid in the generated site.

After the reviewed website has actually been published, use the following
explicit command from this directory to notify participating search engines
of selected new or changed canonical pages. Use the matching built artifact
in the ignored dist directory; do not submit a speculative preview.

    node scripts/notify-indexnow.mjs / /docs/

Supply only genuinely new or changed sitemap paths. The command validates
the selection, matches the live marker and each page's exact bytes against
the reviewed build, and sends a single HTTPS POST only if all checks pass.
It accepts HTTP 200 (receipt) or 202 (key validation pending), neither of
which establishes indexing or ranking. It does not automatically retry or
run on ordinary native-app or documentation builds. Record the receipt
before considering another submission; never repeat an uncertain POST.
Google sitemap submission is separate. See the
[official IndexNow protocol](https://www.indexnow.org/documentation).

### Domain operations

In the repository's [Pages settings](https://github.com/zevarix/retro-fetcher/settings/pages),
use GitHub Actions as the publishing source and `retrofetcher.com` as the custom
domain. Manage DNS in Hostinger and retain this domain's existing nameservers:
`orbit.dns-parking.com` and `horizon.dns-parking.com`.

Use these target web records when configuring the domain. Preserve the existing
MX, SPF, and unrelated records.

| Name | Type | Target values |
| --- | --- | --- |
| `@` | `A` | `185.199.108.153`, `185.199.109.153`, `185.199.110.153`, `185.199.111.153` |
| `@` | `AAAA`, if IPv6 is enabled | `2606:50c0:8000::153`, `2606:50c0:8001::153`, `2606:50c0:8002::153`, `2606:50c0:8003::153` |
| `www` | `CNAME` | `zevarix.github.io` |

Retain the account verification TXT record named
`_github-pages-challenge-zevarix`. Its value comes from the GitHub account's Pages
domain-verification UI; keep that value out of the repository. After applying
the web records, verify public DNS and the Pages domain check, then enable
**Enforce HTTPS** when GitHub makes it available.

### Build scope and maintenance

The triggers cover `docs/`, `CONTRIBUTING.md`, `website/`, and the desktop icon.
They also cover the root files and source directories whose existence is checked
by the Markdown link transform. This catches removed or renamed source-link
targets; content-only changes in those directories also start the documentation
build. When adding a new kind of input, update both event path lists.

Each matching event adds one Ubuntu build job using Node.js 24, `npm ci`, and
`npm run build`. The npm download cache is keyed by `website/package-lock.json`.
A trusted `main` run adds artifact upload and one Pages deployment job. These
jobs build the static documentation; native application checks have their own
scope. Runner execution and queue costs have not been measured. Action versions
are pinned to immutable commits with their release tags recorded alongside them.
