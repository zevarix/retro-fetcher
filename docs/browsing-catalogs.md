# Browse catalogs and choose a scope

Browse is a way to add **catalog metadata** to a plan. It is separate from
searching file providers, downloading game files, and verifying their contents.
You can also open a local DAT or FixDAT without using the mirror.

## Find the right catalog

1. Open **Browse catalogs**. Inspect the catalog mirror status and choose
   **Refresh** if you need its current index.
2. Search by system, series, publisher, or version. Use **All publishers** or
   the current publisher filter to narrow the list. Use **Clear filters** if
   the intended system is not visible.
3. Select a catalog to inspect its version, DAT metadata size, and SHA-256 in
   **Catalog details**.
4. Choose **Pick catalog**. Picks remain in the expanded tray while you browse
   different results. Choose **Collapse picks** to make more room, then
   **Show picks** to restore the tray. Collapsing the tray does not remove a
   pick or add anything to the plan.
5. Inspect the retained picks and choose **Add N to plan**, where N is the
   number of picks. The app fetches and checks their metadata. The add action,
   summary, and applicable import controls remain available with the tray
   collapsed. Review the import result, then choose **View plan**.

Selecting a result only opens its details; picking retains a catalog for
import. A pick refers to a particular metadata identity. If a mirror refresh
lists a newer version, inspect it and explicitly replace the pick if desired.
A retained pick is not silently redirected to the new catalog version.

[![Native Browse view with two synthetic DATs picked, the selected catalog details, search and publisher filter, and the expanded tray with Add 2 to plan.](screenshots/browse-picks.png)](screenshots/browse-picks.png)

*Intel macOS, light theme. Two synthetic catalogs are picked, not yet imported.
Scroll the selected catalog details for the metadata SHA-256, then choose
**Add 2 to plan**. The capture is cropped to the Browse controls.*


## Review the scope in Plan

For each added catalog, confirm its identity and choose the intended region.
See [Understanding DATs](understanding-dats.md#regions-narrow-the-plan) for how
region tags are interpreted. A scope selection is not just a table filter: it
changes which components are included in the effective plan.

Add other catalogs when you need a combined run. The catalog overview records
each catalog's readiness. Use the [batch guide](catalog-batches.md) to find
sources, inspect selected and unresolved components, and review an approved
download. A successful metadata import is not a successful payload download.

## When Browse is unavailable

If the mirror cannot be loaded, try a refresh or open a local catalog in Plan.
The app distinguishes an unavailable index, an empty index, and an index with
no results matching your filters. An empty or unavailable mirror does not
invalidate the catalogs already in your plan. A retained pick may still require
the original metadata to be available before it can be imported.

Inspect the exact failure and retry a failed pick when offered. Do not
interpret a missing catalog listing as evidence that a game file is unavailable
from every provider.

Implementation references: [Browse presentation](../gui/src/catalog_browser/view.rs),
[pick model](../gui/src/catalog_browser/model.rs), and
[region selection](../src/application/regions.rs). The remaining walkthrough
and native screenshot checks are tracked in
[documentation audit #211](https://github.com/zevarix/retro-fetcher/issues/211).
