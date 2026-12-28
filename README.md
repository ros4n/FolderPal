# FolderPal

FolderPal is a Windows desktop app that records file changes during work sessions and checks watched folders against rules you define. Use it to see what changed during a task and spot files that violate your folder’s conventions.

## Features

- **Work sessions** record activity such as file creation, edits, renames, and deletions in watched folders. Review live activity, browse session history, search across sessions, or export a session as CSV or JSON.
- **Folder contracts** check filename patterns, allowed or forbidden extensions, file size, empty files, filename length, folder depth, and duplicate content. Apply a rule to one watched folder or to all watched folders.
- **Live monitoring** can use the NTFS USN change journal when available and falls back to the standard filesystem watcher. Session history and settings are stored locally in SQLite.

## Screenshots

These show FolderPal on Windows with sample files.

**History: every change in a work session**

![Session history listing created, modified and renamed files](docs/screenshots/history.png)

**Alerts: files that break a folder's rules**

![Four open violations, including an empty file and a duplicate](docs/screenshots/alerts.png)

**Folders: watched folders, delivery check and rules**

![Watched folders with their contract rules](docs/screenshots/folders.png)

**The timer, while a session is running**

<img src="docs/screenshots/timer.png" width="390" alt="Session timer with recent file activity">

## Getting started

1. Open **Folders** and add a folder to watch. Enable recursive monitoring if you want to include subfolders.
2. Add any rules you want that folder to follow. For example, allow only PDF files in a final deliverables folder.
3. Give your work session a name in the timer, and start it before making changes. Press **Ctrl+Alt+Space** to expand the timer and see its extra controls.
4. Finish the session when you’re done. Use **History** to review or export activity, **Search** to find changes across sessions, and **Alerts** to review contract issues.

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
