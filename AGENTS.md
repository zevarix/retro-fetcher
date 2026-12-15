# Retro Fetcher repository guidance

## Scope

Read the owning GitHub issue and the [design](docs/superpowers/specs/2026-12-02-retro-fetcher-design.md) before changing behavior. Retro Fetcher owns discovery, reviewed plans, downloads, and verification in one installation. Retro Distro can send a FixDAT and review the verified results through its existing import workflow.

Keep provider-specific discovery, file identity, and transfer behavior in built-in adapters. Extend the shared Rust core where behavior applies across sources or to both interfaces. In code and documentation, name the adapter's responsibility and describe how the feature participates in the existing review, queue, recovery, and verification workflow.

Keep credentials, user collection files, output paths, and host-specific data local. Keep existing files intact when running reviewed plans and treat remote metadata, plans, and archive entries as untrusted input. Check current authority for merges, releases, and deployment.

## Rust Coding Standards

Retro Fetcher adopts the current [RCS main](https://github.com/zevarix/rust-coding-standards) for new or meaningfully changed Rust code and tests. Consult the [standards index](https://github.com/zevarix/rust-coding-standards/blob/main/docs/standards.md) and the rules for the changed behavior. Apply required rules within their stated scope. Use advisory guidance to identify specific improvements.

Prefer direct code, descriptive names, and cohesive modules. Review the actual call path and choose the simplest design that preserves its behavior. Use Rust’s standard tools and idioms. Give non-obvious assumptions, failure behavior, and safety invariants a clear explanation.

## Review and merge

Authors read their changes before handing them off. Before merging, the maintainer checks the exact PR base and head, confirms the author self-review, and records the reviewed commit, the RCS revision consulted, the checks run, and any relevant limits in the PR. A maintainer who authored the change performs the same self-review. Recheck affected behavior and evidence if the reviewed revision changes.

Use the [RCS review guide](https://github.com/zevarix/rust-coding-standards/blob/main/docs/review-guide.md) to assess the actual diff and its surrounding behavior. Resolve concrete correctness, data safety, and readability findings. Independent review can supplement this work. The normal checks are listed in [Contributing](CONTRIBUTING.md).

## Desktop messages and technical values

Use the [shared presentation helpers](gui/src/window/presentation.rs) and
[inspector example](gui/src/window/archive_inspection.rs) when changing a screen.

- Label the operation and keep its severity through rendering. Use Info for context,
  Success for the action that actually completed, Warning for a decision, Error for
  a failed check with a next step, and Stopped for cancellation with what was kept.
  Give each blocked item a persistent explanation. Use text and accessible roles
  with the theme's icons and colors. An inspection match leaves verification unchanged.
- Use the active theme's monospace for file names, paths, digests, versions and
  machine identifiers, including [editable paths](gui/src/window/document.rs).
  Keep labels and friendly titles in the ordinary font. Give long values their
  own space, a full accessible value and exact Copy from the original value.
  Preserve native path identity. Never copy a lossy rendering as the original.
- Check focus, caret, selection, paste, validation and copy readback with real
  values. Follow them through review, progress, results and reopening. Review
  both themes and available scales. Report gaps in native coverage.
