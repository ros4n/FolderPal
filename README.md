# FolderPal

FolderPal is a Windows desktop app that records file changes during work sessions and checks watched folders against rules you define. Use it to see what changed during a task and spot files that violate your folder’s conventions.

## Features

- **Work sessions** record activity such as file creation, edits, renames, and deletions in watched folders. Review live activity, browse session history, search across sessions, or export a session as CSV or JSON.
- **Folder contracts** check filename patterns, allowed or forbidden extensions, file size, empty files, filename length, folder depth, and duplicate content. Apply a rule to one watched folder or to all watched folders.
- **Live monitoring** can use the NTFS USN change journal when available and falls back to the standard filesystem watcher. Session history and settings are stored locally in SQLite.

## Getting started

1. Open **Folders** and add a folder to watch. Enable recursive monitoring if you want to include subfolders.
2. Add any rules you want that folder to follow. For example, allow only PDF files in a final deliverables folder.
3. Give your work session a name in the timer, and start it before making changes. Press **Ctrl+Alt+Space** to expand the timer and see its extra controls.
4. Finish the session when you’re done. Use **History** to review or export activity, **Search** to find changes across sessions, and **Alerts** to review contract issues.

## Explore watched folders in 0.2.0

**Search → Current files** searches enabled folders, including directories. Choose a row to reveal, open or copy its path, narrow the search, or switch tools. **Session history** searches recorded events. **Reconcile** checks disk contents again after a missed change. The first launch upgrades the SQLite catalog in place and scans enabled folders. The catalog follows recursion and ignore settings.

**Disk** loads one directory at a time. Choose bytes or file count, then select a rectangle for details. Double-click a directory or choose **Drill down**. Breadcrumbs return to ancestors. Each page shows up to 200 items, with area scaled to that page.

**Duplicates** compares sizes, BLAKE3 samples and full content hashes within a watched folder. Select the copies to quarantine. FolderPal checks the retained copy again and keeps a separate undo journal in app data. Quarantine moves files to storage and may not free space on the same drive. **Undo last batch** refuses to overwrite a changed file.

**Folders → New rule** supports required and forbidden paths relative to each watched root, counts and total bytes across its indexed tree, empty directories, name case, regular expressions on full paths and freshness cutoffs. Age is checked on scan or change. Export to a new JSON file. On import, preview the rules and map each source folder to a watched folder. Global rules still apply to all folders. Imports add rules and leave existing ones in place.

## Back up and restore

Choose one enabled folder in **Backup** and a dedicated repository outside watched folders and FolderPal data. Recursion follows the watch setting. **Respect ignore patterns** starts off, so ordinary files excluded from the catalog are backed up too. Links and special files are excluded. There is no VSS snapshot. Files that change or cannot be read are retried once and reported if skipped. Check the result before relying on the backup.

The repository stores FastCDC v2020 parameters in `repository.json`, signed Ed25519 manifests in `snapshots` and deduplicated BLAKE3 chunks compressed with Zstandard in `chunks`. Keep a secure separate copy of the local signing key `report-ed25519.key` in FolderPal app data. This release requires the same key to open the repository. **Backups are unencrypted.** Protect both the repository and the private key.

Use **Verify repository** to check signed manifests and referenced content. **List snapshots** shows snapshots of the selected source. Restore verifies all needed files before replacing individual files atomically at their original paths. Confirm overwrites carefully. Cancellation can leave previously restored files in place or unused chunks from a backup. Restore covers file contents, modification times and directories. Permissions, alternate streams, scheduling, retention and alternate destinations are outside this release.

## File Explorer

Enable **Show FolderPal in File Explorer** in Settings. Right-click a file, folder or folder background. On Windows 11 choose **Show more options → FolderPal**. Search uses the selected path. Rules, duplicates and backups use the containing watched root. FolderPal asks before adding an unwatched folder. Disable the toggle before moving a portable executable.

```powershell
folderpal.exe --action search --path "D:\Client files"
```

Available actions are `search`, `rules`, `duplicates` and `backup`. A running instance receives the action.

## Roll back a work session

Enable **Session rollback** before beginning a session. FolderPal copies the current contents and folder structure of enabled watched folders, up to **512 MiB and 25,000 entries** per snapshot. The snapshot respects recursion and ignore settings. Pick non-overlapping folders and wait for the snapshot to finish before running a script or tool.

After finishing, open **History**, select the session, and choose **Preview rollback**. Close other tools writing to those folders before applying the preview. Rollback compares the snapshot with the current folder, so its preview includes edits made after the session ended. FolderPal saves a recovery copy before it changes files. Use **Preview undo** to review and reverse a rollback. The snapshot covers file contents and ordinary directories. File timestamps, permissions, alternate streams, and link topology are outside its scope.

## Check a delivery

In **Folders → Delivery gate**, select a watched folder and run its contract checks. Review the suggested renames and quarantine moves before applying them. FolderPal can quarantine forbidden files and duplicate copies when it confirms a matching original will remain. Rules without a safe proposed fix require manual changes. Use **Undo latest fixes** to restore the last batch. If duplicate checking skips large or unreadable files, the gate shows an incomplete result.

## Export signed delivery evidence

For a finished session, choose **History → Delivery report → Export signed PDF** and select the actual files to include. FolderPal writes a PDF and a companion `.manifest.json` containing file hashes, timestamps, the PDF hash, and an Ed25519 signature. The report estimates active time from recorded file events that occur within five minutes of the previous event or session start.

Recipients can check the PDF and manifest in **Settings → Delivery report verification** and compare the displayed fingerprint with one shared through a trusted channel. The signing key is stored in FolderPal’s local app data. Report timestamps come from the local machine. The signature confirms the exported records and PDF are intact.

## Monitor suspicious changes

FolderPal raises a mass-change alert after at least 12 distinct watched paths are reported deleted, moved, or renamed within five seconds. In **Folders → Delivery gate**, choose **Plant canary** to add a decoy text file. A change to its contents or its disappearance triggers a one-time alert. To rearm it, plant it again after removing the damaged copy. Keep canaries out of client deliveries.

## FolderPal Pro

Pro adds playable session timelines and branded report templates. Unconfigured debug builds expose Pro for local development. For a release, set the build-time environment variable `FOLDERPAL_PRO_PUBLIC_KEY` to your issuer’s raw Ed25519 public key as 64 hexadecimal characters. Keep the issuer’s private key outside the repository and installer.

The license issuer signs the UTF-8 text `folderpal-pro-v1\n<licenseId>` with a single newline and no trailing newline. IDs may contain up to 100 ASCII letters, digits, or hyphens. A user activates Pro in **Settings** by pasting the issuer’s JSON with `licenseId` and `signature` fields. Encode the raw 64-byte signature as 128 hexadecimal characters. The app verifies licenses offline.

## Run from source

You’ll need Windows, Node.js 20.19+ on the 20.x line or 22.12+, npm, Rust with the Windows MSVC toolchain, Visual Studio C++ Build Tools with a Windows SDK, and Microsoft Edge WebView2.

From the repository root, run:

```powershell
npm ci
npm run tauri dev
```

FolderPal uses Svelte and TypeScript for the interface, with a Tauri and Rust backend.

## Check and build

```powershell
npm run check
cargo test --manifest-path src-tauri/Cargo.toml
npm run tauri build
```

The last command builds the desktop app and generates Windows installers. By default, Tauri puts them under `src-tauri/target/release/bundle/nsis/` and `src-tauri/target/release/bundle/msi/`.
