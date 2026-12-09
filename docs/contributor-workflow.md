# Contributor guide: the acquisition workflow

Retro Fetcher turns a list of expected files into a reviewed download run, checks
the acquired bytes, and prepares the verified results for use. Its native desktop
app and CLI share a Rust core. Retro Distro can supply a FixDAT and later review
the verified files through its own import workflow.

This guide is a map of the implemented workflow and the code that owns it.
The linked modules define each operation's current contracts. For installation
and runnable user walkthroughs, start with the
[documentation index](README.md) and [first verified download](getting-started.md).

## The concepts to learn first

| Concept | Meaning in Retro Fetcher |
| --- | --- |
| **DAT** | Metadata describing the expected sets and components, including names, sizes, and available hashes. It does not contain the game files. |
| **FixDAT** | A DAT containing collection gaps. Fetcher processes its listed components; completing it does not establish that an entire larger catalog is complete. |
| **Candidate** | A possible source identified from provider metadata. Its actual bytes still need verification. |
| **Plan** | Versioned portable metadata containing the expected components, selected source locators, skips, and review evidence. A batch retains several catalog plans. |
| **Workspace** | Local execution state tied to a particular reviewed run: transfer cache, partials, results, and output. |
| **Handoff** | Qualification of the currently available DAT-verified files for a separate, reviewed Retro Distro import. |

The underlying contracts live in [plan.rs](../src/plan.rs),
[run_plan.rs](../src/run_plan.rs), and [download/handoff.rs](../src/download/handoff.rs).

## Follow one acquisition through the app

The diagram shows the DAT/FixDAT route. Dashed arrows are optional actions;
the export is a side branch, and retry keeps the existing approval. An approval
can cover a useful subset while other components remain unresolved or skipped.

![DAT or saved plan enters source review, selected downloads are approved against a workspace, acquired components are verified, and the current verified subset can be reviewed for import in Retro Distro. Export and retry are optional branches.](diagrams/contributor-workflow.svg)

[Open the diagram](diagrams/contributor-workflow.svg) ·
[Editable D2 source](diagrams/contributor-workflow.d2)

### 1. Establish what is expected

Open a full DAT, a FixDAT, or a saved plan. The desktop can also admit DATs from
the catalog browser and keep several catalogs in its editable batch. A supported
DAT ZIP must contain exactly one regular, unencrypted DAT/XML catalog.

`Plan::open_dat` and `Plan::from_dat` in [plan.rs](../src/plan.rs) lead to the XML
parser in [dat.rs](../src/dat.rs). They preserve catalog metadata, set
relationships, expected component sizes and hashes, and explicit reasons for
unsupported or review-blocked entries. The catalog SHA-256 identifies the original
DAT bytes. Catalog-feed download and admission checks live in
[catalog_feed.rs](../src/catalog_feed.rs).

### 2. Find possible sources

Discovery searches enabled, applicable source routes in local priority order.
For each component, the first route with a candidate or an ambiguity determines
that pass's result; different components can use different routes. Discovery does
not globally rank every provider against every other provider. A tied match
remains a review decision. Existing exact selections are retained rather than
silently replaced by a fresh search.

[discover_command.rs](../src/discover_command.rs) coordinates discovery;
[discovery.rs](../src/discovery.rs) indexes and ranks the listing evidence.
Provider adapters own their identifiers, catalogs, and transport rules. Local
source order, enablement, and scopes belong to
[sources/preferences.rs](../src/sources/preferences.rs).

For CLI examples, `discover --sources sources.json` uses that file for the search.
The later `download` command reads local preferences independently. The
[source settings guide](sources.md#use-the-same-settings-in-the-cli) explains how
`RETRO_FETCHER_SOURCE_PREFERENCES` keeps both operations pointed at the same
configuration. Importing a plan does not enable its providers locally.

### 3. Review and freeze the intended work

Review candidates, select exact files, resolve required checks, and skip entries
outside the intended download. A selected source is evidence for a proposed
transfer; it is not yet proof that the file matches the DAT.

The desktop's **Export plan** action saves a portable copy and is optional.
Starting the reviewed download binds the selection to a local destination.
The CLI uses `preview` to show the saved plan's SHA-256 and requires that exact
approval value with `download --approve`. Selection changes affect approval.
See [cli.rs](../src/cli.rs), `Session` in [application.rs](../src/application.rs),
and the [batch review operations](../src/application/batch_review.rs).

Four states are worth keeping separate when changing this code:

| State | Responsibility |
| --- | --- |
| Editable review | `Session` edits a single document; `BatchSession` retains the catalog tray and its current selections. |
| Portable export | A reusable metadata file for another review or installation. It carries neither the destination nor local credentials or source configuration. |
| Prepared run | `BatchSession::prepare_run` creates a separate `BatchRun` with the ordered catalog definitions. Preparation alone starts no transfer and creates no destination. |
| Approved workspace | Start binds the exact reviewed definition to local execution state. Reuse must match that run. |

[`BatchSession`](../src/application/catalog_batch.rs),
[`BatchRun`](../src/application/batch_run.rs), and
[workspace_plan.rs](../src/download/workspace_plan.rs) enforce these boundaries.
Selecting a different catalog or editing another draft must not redirect an
already approved run.

### 4. Transfer into local staging and verify components

The shared runner in [download.rs](../src/download.rs) checks the approved run,
source prerequisites, workspace ownership, and output conflicts before running
the selected work. Transport behavior is coordinated through
[transfer.rs](../src/transfer.rs) and the provider modules. A physical transfer
can serve several requested components, such as members of one archive.

DAT verification requires the expected size and at least one MD5, SHA-1, or
SHA-256 digest. CRC-only and hashless components remain in review. For an eligible
component, the verifier checks the exact size and every supplied DAT digest,
including CRC32 when present. A container's transfer evidence is separate from
the expected hashes of a member inside it.

[`PreparedDownload`](../src/verification.rs) reads raw files or the requested
ZIP/7z members and writes to disposable output. The runner publishes output only
after verification succeeds. Existing output is checked before reuse and is not
silently overwritten. A failed or stopped component can coexist with useful
completed components from the same run.

### 5. Record outcomes and continue the right work

The runner records per-component outcomes such as **Verified**, **AlreadyVerified**,
**NeedsReview**, **Skipped**, **Unresolved**, **Failed**, and **Stopped**. Workspace
status reconstructs the most recent recorded outcome per row. A completed
command does not necessarily mean every DAT component is available.

[recovery.rs](../src/download/recovery.rs) defines these outcomes and reads the
records. **Activity** presents the frozen run and its progress through
[activity/queue.rs](../gui/src/activity/queue.rs). Use the recovery table below
to distinguish continuing a transfer from choosing new sources.

### 6. Qualify the current files for Handoff

Handoff checks the current verified tree against the approved DAT definition.
It can return a useful verified subset and a count of remaining components;
recorded success in Activity alone is not current-file proof. Batch Handoff's
Copy/Open actions recheck files before returning the qualified folder.
Single-plan Handoff has a separate **Recheck verified folder** action; its copy
action uses the last checked result. Recheck before copying that folder if its
files may have changed.

The shared check is in [download/handoff.rs](../src/download/handoff.rs), with
desktop state and actions in [window/handoff.rs](../gui/src/window/handoff.rs).
Retro Distro owns the subsequent source scan, import review, and collection
changes. Follow the [handoff guide](retro-distro-handoff.md) for that user workflow.

## Know which files belong to which surface

The desktop's clean download destination and the DAT-qualified Handoff folder
serve different purposes. Follow the path returned by Handoff when preparing a
Retro Distro import.

| Surface | Layout and purpose |
| --- | --- |
| Desktop download folder | One or more runs publish completed ordinary outputs under their reviewed names. Torrent output preserves the reviewed torrent member path and can remain a container. Existing unrelated contents are preserved. |
| Desktop private workspace | New runs use `<destination>/.retro-fetcher/runs/<canonical-plan-sha256>/` for independent approval, cache, results, and internal output. Each `verified/` tree contains that run's DAT-qualified components. Legacy state directly under `.retro-fetcher/` remains readable in place. |
| CLI workspace | A direct `--workspace` directory retains its original `downloads/`, result records, and `verified/` layout. When addressing a desktop destination, shared core resolution binds the supplied reviewed definition to its own saved run. |
| Direct Internet Archive URL download | Uses listing size/MD5 verification and a separate `files/` output tree. It does not acquire DAT verification or a Retro Distro Handoff through download success. |

The layout is resolved by
[`DesktopDestination`](../src/download/desktop_destination.rs); visible publication
is handled by [publication.rs](../src/download/publication.rs). Direct URL review
uses `PlanKind::ArchiveFiles` in [plan.rs](../src/plan.rs).

`list_download_runs` supplies saved-run summaries for desktop Open and Storage.
Its opaque selection key is distinct from the exact saved-plan byte fingerprint.
The canonical definition digest determines a new run's location; recovery and
Activity still bind the retained snapshot bytes. Consumers use the validated
workspace/output pair instead of deriving ownership from directory names.

Desktop approvals and CLI batch approvals retain `reviewed-plan.json` in the
workspace. A CLI single-plan run in a direct workspace binds its original input
bytes with the `reviewed-plan.sha256` marker without automatically writing that
JSON snapshot; retain the original saved plan for that path. A single-plan CLI
run in a shared desktop destination retains its own saved snapshot. The distinction is implemented by
`SavedRun::approve_batch_workspace` and `reconcile_workspace` in
[batch_run.rs](../src/application/batch_run.rs).

## Recover without changing the approved run

| Situation | Correct continuation |
| --- | --- |
| Transfer stopped or a selected source failed | Reopen the approved run and review Resume/Retry in the same workspace. Existing output is checked before reuse. |
| A partial checkpoint requires a restart | Ordinary retry excludes it. Batch recovery currently requires the CLI's explicit `--restart-row` operation; single-plan recovery has a separate Plan Details review. See the [restart procedure](troubleshooting.md#when-a-partial-transfer-must-start-again). |
| Components never had selected sources | Use **Prepare remaining sources** to create a new draft, find and review those sources, then approve its outputs. It can share the original visible destination if compatible. |
| A selected file needs a different provider or locator | Review a replacement plan with separate recovery state. Its outputs can share a compatible destination; retain the original run and completed output. |
| Files changed outside the app | Recheck Handoff against the actual files. A stored result is a record of an earlier check. |

**Retry remaining** operates on eligible selected transfers in the saved run;
**Prepare remaining sources** addresses previously source-less components.
The latter does not transfer old completion claims to a new approval, even when
the visible destination is shared. See [catalog-batches.md](catalog-batches.md),
[batch recovery](../gui/src/window/batch_recovery.rs), and
[source continuation](../gui/src/window/continuation.rs).

Torrent sharing is a separate optional desktop activity. Review it during download
setup or choose **Download only**. Only qualified, approved completed members can
be registered for sharing, and sharing has its own Pause/Resume/Stop controls.
Stopping a download is not a command to stop every sharing job.
See [sharing_service.rs](../src/torrent/sharing_service.rs) and the
[desktop sharing actions](../gui/src/window/sharing.rs).

## Find the code for a contribution

| Change you are making | Start here |
| --- | --- |
| CLI command, arguments, or reporting | [src/main.rs](../src/main.rs) → [src/cli.rs](../src/cli.rs) |
| Desktop navigation or presentation | [gui/src/main.rs](../gui/src/main.rs), [window.rs](../gui/src/window.rs), then the corresponding `gui/src/window/` module |
| Shared single-document behavior | [src/application.rs](../src/application.rs) and its focused submodules |
| Catalog tray, draft scope, or frozen batch execution | [catalog_batch.rs](../src/application/catalog_batch.rs), [batch_review.rs](../src/application/batch_review.rs), [batch_run.rs](../src/application/batch_run.rs) |
| Plan format or input parsing | [plan.rs](../src/plan.rs), [dat.rs](../src/dat.rs), [run_plan.rs](../src/run_plan.rs) |
| Candidate matching or source ordering | [discovery.rs](../src/discovery.rs), [discover_command.rs](../src/discover_command.rs), [sources/preferences.rs](../src/sources/preferences.rs) |
| Provider-specific behavior | [internet_archive.rs](../src/internet_archive.rs), [github_releases.rs](../src/github_releases.rs), [https_manifest.rs](../src/https_manifest.rs), [edgeemu.rs](../src/edgeemu.rs), [minerva.rs](../src/minerva.rs), or [torrent.rs](../src/torrent.rs) |
| Transfer, cache, output, or recovery | [download.rs](../src/download.rs), [transfer.rs](../src/transfer.rs), and `src/download/` submodules |
| DAT byte verification or Handoff | [verification.rs](../src/verification.rs), [verification/seven_zip.rs](../src/verification/seven_zip.rs), [download/handoff.rs](../src/download/handoff.rs) |

The CLI and desktop share core behavior. Some CLI commands call core functions
directly instead of passing through `Session`; they do not call through GUI objects.
Trace the actual caller before changing a shared function. A provider feature
should explain how it participates in review, execution, recovery, and verification,
as required by [AGENTS.md](../AGENTS.md).

For a useful first reading pass, follow `main` → `run_cli` → `Session`/`BatchRun`
→ `run_selection_view_at` → `PreparedDownload::write_verified` →
`inspect_run_with_progress`. Then inspect the desktop call site for the same
operation. Integration examples live in [tests/batch_review.rs](../tests/batch_review.rs),
[tests/cli_source_preferences.rs](../tests/cli_source_preferences.rs), and
[tests/direct_archive_plan.rs](../tests/direct_archive_plan.rs); many unit tests
live beside their implementation.

For batch changes, preserve the identities in [run_plan.rs](../src/run_plan.rs):
`CatalogId` hashes the exact DAT, `BatchRowId` identifies a zero-based component
within it, and `RunRow::ordinal` is the one-based position in the frozen run.
A displayed row number or selected catalog is not a replacement for that identity.

Use the build and check commands in [Contributing](../CONTRIBUTING.md) for code
changes. Choose relevant success, failure, and recovery cases for the behavior
being changed, and distinguish automated checks from actual desktop qualification.

## Maintain the diagram

Edit [contributor-workflow.d2](diagrams/contributor-workflow.d2) and regenerate the
SVG from the repository root. The checked-in export was produced with
[D2 v0.10.1](https://github.com/d2lang/d2/releases/tag/v0.10.1), using ELK layout
and light/dark themes:

```sh
d2 --layout elk --theme 0 --dark-theme 200 --pad 24 \
  docs/diagrams/contributor-workflow.d2 \
  docs/diagrams/contributor-workflow.svg
```

The diagram has no manually placed coordinates or remote image assets. Keep
labels focused on the workflow; leave detailed contracts in the text and their
owning source. Inspect the regenerated SVG at its intended reading width and
in both color schemes. Make corrections in D2 so future regeneration preserves them.
