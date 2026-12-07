# Bring verified files into Retro Distro

## Start with your collection gaps

1. In Retro Distro, open **Catalogs → Overview → Collection completeness** for the catalog and scope you want to complete. Use **Preview FixDAT → Save FixDAT…** to save the missing ROM list. Keep the original full DAT that produced the catalog.
2. In Retro Fetcher, open the FixDAT and review exact sources. If you already have a saved plan from this FixDAT, open it and review its catalog identity and file selections. Choose a workspace and start the reviewed download.
3. The desktop app records the approved batch when you start a new run. Its final verification checks the current output against that saved batch and supplies the Handoff result. If the run stops before that check finishes, Handoff checks the output that remains. Keep the download folder intact so you can reopen and recheck it later.

You can also prepare and review the plan from a terminal. Replace `ITEM_ID` with an authorized Internet Archive item ID and `PLAN_SHA256` with the digest from `preview`.

```sh
retro-fetcher discover --dat "missing.dat" --item ITEM_ID --save "reviewed.json"
retro-fetcher preview "reviewed.json"
retro-fetcher download "reviewed.json" --workspace "fetch-workspace" --approve PLAN_SHA256
```

## Check the handoff

In the desktop app, choose **View Handoff** in Activity or open **Retro Distro handoff**. The result is populated automatically after a batch finishes, stops, or is reopened with **Open download folder**. Activity keeps the run's recorded results; Handoff checks the files currently present. Selecting another catalog or editing a draft does not change the saved run being checked.

While Handoff is checking, Activity, the Handoff page and the status bar show its progress. Preparation identifies the current files to check; file and byte totals appear when known. The byte count measures data read for this check, including work within a large file. A file counts as checked only after its size and hashes match. Finalizing completes the saved-run and folder checks before a result is available. These counts describe verification work, not additional network downloads.

Handoff shows a verified partial or full result, an empty result, or the reason qualification failed. The combined and per-catalog counts describe the exact reviewed batch. A full result means all requested components were verified; a completed FixDAT batch does not establish completeness of a larger original catalog. A partial result can still supply a useful verified folder. Empty, failed, and stopped checks offer no folder to copy or open.

The displayed result records the latest completed check. A batch that finishes qualification uses that result directly, without immediately reading every file a second time. External changes after the check can change what is available.

Use **Copy folder path** or **Open folder** for the qualified source folder. These actions check the current files again before using the returned path. This folder can differ from the clean visible download destination. The check is read-only; **Stop** cancels checking without removing verified output. Use **Recheck verified folder** after external changes or a stopped check. Nothing is imported into Retro Distro automatically.

For a legacy single-catalog workspace, enter its path in **Retro Distro handoff**, use **Open workspace** to restore the plan if needed, then select **Recheck verified folder**. For an older workspace without a saved plan, open the original saved plan first. The terminal workflow remains explicit:

```sh
retro-fetcher handoff "reviewed.json" --workspace "fetch-workspace"
retro-fetcher workspace-status "reviewed.json" --workspace "fetch-workspace"
```

The handoff check gives you the verified source folder, the input DAT identity, and the currently verified and remaining ROM rows. The CLI also shows the exact ROM sizes and hashes alongside their reviewed provider and file locators. Workspace status and the workspace's result files record previous attempts and reasons for failures, skips, or unresolved rows.

Use the reported `verified` folder for import. The workspace's `downloads` folder holds transfers and partial files. Keep both folders out of your archive target. If a check rejects the handoff, read the reported path or row and resolve it before scanning. Files in the verified folder must match the selected plan rows and their DAT hashes.

For a handoff on a different machine, copy the verified folder with its contents and relative paths intact. Keep the plan, FixDAT, and result files outside the verified folder for reference. Use the copied folder's local path in Retro Distro.

## Scan and review in Retro Distro

1. Open **Setup → Sources → Add source** and select the verified folder as a directory source.
2. Scan that source and open **Catalogs → Import DAT**. Match the original full DAT to the source using the same system, DAT provider, and content convention as the catalog that generated the FixDAT.
3. Open the collection archive workflow and select the verified source and intended archive target. Review the draft's exact source, target paths, and files. Apply it only after confirming the changes you want.
4. Return to **Catalogs → Overview → Collection completeness**, select the same catalog and scope, and choose **Refresh completeness**. Compare the remaining gaps with the FixDAT. Retro Distro retains the verified source files when applying its collection import.

### Retro Distro CLI

Run these commands against the archive that produced the FixDAT. Replace the names in capitals with your local values. `SOURCE_ID` comes from `source add`. The `source bind` prompts let you confirm the physical folder. The example uses a No-Intro catalog with raw file matching and a flat layout. Use the provider, content convention, and layout for your own collection.

```sh
retro-distro --archive "ARCHIVE" source add --name fetcher-verified --kind directory --label "Retro Fetcher verified"
retro-distro --archive "ARCHIVE" source bind SOURCE_ID --path "VERIFIED_FOLDER"
retro-distro --archive "ARCHIVE" scan start --source SOURCE_ID
retro-distro --archive "ARCHIVE" catalog import no-intro --system SYSTEM --source SOURCE_ID --file "ORIGINAL_FULL_DAT" --content-convention raw
retro-distro --archive "ARCHIVE" target list
retro-distro --archive "ARCHIVE" plan create collection --system SYSTEM --target TARGET_ID --source SOURCE_ID --layout flat
retro-distro --archive "ARCHIVE" plan review PLAN_ID --verify-current
```

If the reviewed import should create missing target directories, include `--create-directories` when creating the draft. Check the planned files and targets, then use the approval fingerprint from that exact review.

```sh
retro-distro --archive "ARCHIVE" plan apply PLAN_ID --approve REVIEWED_FINGERPRINT
retro-distro --archive "ARCHIVE" plan review PLAN_ID --verify-current
```

Refresh completeness in the Retro Distro desktop app to see which gaps closed.
