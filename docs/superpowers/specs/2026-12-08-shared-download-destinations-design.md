# Shared download destinations

Issue: [#221](https://github.com/zevarix/retro-fetcher/issues/221)

## Outcome and authority

The owner has approved allowing independent reviewed runs to use any chosen download folder when their actual outputs do not conflict. Folder names, catalog systems, providers, and downstream applications are not admission rules. Retro Distro remains optional. This replaces the blanket empty-folder/one-plan restriction introduced in #115 while retaining its protection of existing files and exact recovery identity.

## Separate output from recovery

The chosen folder is the visible output root. New runs keep their private state in `.retro-fetcher/runs/<canonical-plan-sha256>/` beneath it. Each run retains its own immutable reviewed snapshot, cache, verified intermediates, results, and lock. Repeating the same reviewed definition resolves the same run; changing its approved content resolves another run.

The canonical run key and the exact saved snapshot byte hash are distinct. The application exposes both through `DownloadRun`; callers treat the run key as opaque and use the saved hash to bind an existing Activity entry. Resolution returns a validated workspace/output pair. Publication, recovery, sharing, Handoff, and Storage use that pair rather than inferring an output root from one directory name.

Legacy direct CLI workspaces and the existing `.retro-fetcher` layout remain in place. A legacy unstarted workspace may contain the new namespace only after its structure and snapshots are validated. No files are moved or rewritten to migrate old runs. No destination registry, daemon, or new scheduling layer is needed.

## Admission and publication

Review inspects the paths the approved run will actually publish and their parents. It does not inventory or hash unrelated destination contents. Ordinary outputs use their approved component paths; torrent outputs use the actual approved torrent member/container paths. Shared archive paths are checked as one output with all applicable constraints.

Existing unrelated files remain untouched. A matching ordinary file may be reused only after the current approved identity verifies its bytes. An existing raw torrent container without adequate current-run proof is an explicit conflict; a filename, length, or another run's completion receipt does not establish verification. The existing run may reuse its own verified publication proof.

Conflicts include different or unverifiable contents at the same output, a file where a directory is needed, filesystem aliases, redirected parents, and attempts to publish into reserved recovery paths. Errors identify the affected path and explain how to continue. The same checks are repeated at effects, with anchored paths and no-clobber publication, so late races cannot overwrite a file. Disjoint runs do not share a recovery lock.

Existing-file verification observes the active operation's Stop flag. Identical output expectations are checked once within a folder review; differing expectations remain independent. Read-only UI completions recheck the exact operation's Stop flag before accepting results or starting a selected-run open.

## Open, Resume, and Storage

`list_download_runs` reads saved run summaries from a chosen destination. A single run opens directly. Multiple runs produce an ordinary in-app selection screen showing catalog names, component counts, and a stable short identifier. The app never guesses the newest run. Cancel leaves the existing plan and inspected Storage review intact.

After selection, the visible Download folder remains the user-chosen output root. Resume and retry bind the selected snapshot hash. An Activity entry locates the saved run by its exact retained fingerprint before opening it. The run's Handoff review credits only its own verified outcomes.

Storage uses the same selection when needed, inspects one selected workspace, and retains the visible output context. It resolves the opaque run key and exact saved hash again before inspection or cleanup review. Subsequent apply uses the exact reviewed workspace. Selecting a different run requires a new inspection; cleanup never widens to another run or unrelated output.

## Verification

Core regressions cover populated destinations, two disjoint runs, repeated definitions, changed selections, equal verified outputs, conflicting files, parent/prefix aliases, reserved paths, redirection, legacy started and unstarted workspaces, and concurrent/late conflicts. Recovery tests cover interruption, reopen, and run-specific results. Existing torrent publication and cache-retirement tests remain applicable.

Desktop tests cover multi-run selection, cancellation, exact Activity recovery, and Storage selection without replacing the current plan. Windows and Intel Mac qualification uses generated fixtures outside ordinary previews and user collections. The actual candidate must pass formatting, strict Clippy, relevant tests, and native builds. Independent review binds the exact final revision and the current Rust Coding Standards revision. Native evidence includes personally inspected screens and preservation checks.

The separate #167 preview delivery remains on its previously qualified revision. This change does not start the user's queued download or modify original collections.
