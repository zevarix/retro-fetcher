# Shared destination implementation plan

Issue: [#221](https://github.com/zevarix/retro-fetcher/issues/221)

Design: [Shared download destinations](../specs/2026-12-08-shared-download-destinations-design.md)

Starting revision: `3f9a1af2d6e74a9206580ad63dc89b7b0dc5bd8d`.

Working branch: `feat/221-shared-destinations`.

## Ownership

- Core implementer owns `src/**` and focused core tests.
- Root owns `gui/**`, documentation, integration, and final qualification.
- #167's Mac delivery worker and reviewer own their host update evidence and do not edit this product branch.

## 1. Resolve independent runs

Add focused failing tests for two disjoint reviewed runs and unrelated pre-existing content. Implement the private per-definition namespace and a validated workspace/output binding. Preserve direct CLI and legacy workspace behavior. Expose run summaries, explicit run opening, and instance-bound workspace lookup. Check canonical selection keys separately from raw snapshot hashes.

## 2. Preserve effects and recovery

Route admission, publication, status, Resume, retry, sharing registration, Handoff, and Storage through the selected run. Verify only actual output candidates. Retain no-clobber writes and exact saved-plan matching. Add regression coverage for matching-file reuse, real collisions, legacy coexistence, interruption, and late competing publication.

## 3. Select saved runs in the desktop

Add one reusable run-selection screen for Open and Storage. A single saved run proceeds directly; multiple runs require an explicit selection. Keep the current draft and Storage review until a successful selection/operation. Keep visible destinations separate from hidden workspaces. Resolve Activity's saved fingerprint to the corresponding run, and update single-session retry/sharing lookup.

Remove obsolete empty/new-folder instructions from current user guidance. Explain run-specific Storage and recovery without requiring users to navigate hidden paths.

## 4. Integrate and review

Self-review the exact combined diff and call paths. Run meaningful regressions, formatting, strict desktop/core Clippy, and optimized builds in dedicated Windows and Intel Mac checkouts/targets. Exercise native fixture workflows for two disjoint runs in one populated folder, conflict refusal, saved-run selection, Resume, Handoff, and Storage preservation. Keep ordinary previews and user collections untouched during qualification.

Request independent review of the exact candidate; address findings and rerun affected checks. Publish the PR, evidence, and current continuation state on #221. Integrate only under current authority after the required gates, then qualify any separately authorized private-preview delivery.

## Evidence discipline

Scratch has no Cargo toolchain. Test results must come from actual execution on an available supported host; source inspection is not a passing test. Distinguish unchanged candidate tests from any fixture-only seams. Record limits and failures instead of counting them as passes.
