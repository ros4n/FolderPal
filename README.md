# FolderPal

FolderPal is a Windows desktop app that records file changes during work sessions and checks watched folders against rules you define. Use it to see what changed during a task and spot files that violate your folder’s conventions.

## Features

- **Work sessions** record activity such as file creation, edits, renames, and deletions in watched folders. Review live activity, browse session history, search across sessions, or export a session as CSV or JSON.
- **Folder contracts** check filename patterns, allowed or forbidden extensions, file size, empty files, filename length, folder depth, and duplicate content. Apply a rule to one watched folder or to all watched folders.
- **Live monitoring** can use the NTFS USN change journal when available and falls back to the standard filesystem watcher. Session history and settings are stored locally in SQLite.

## Getting started

1. Open **Contracts** and add a folder to watch. Enable recursive monitoring if you want to include subfolders.
2. Add any rules you want that folder to follow. For example, allow only PDF files in a final deliverables folder.
3. Open **Dashboard**, give your work session a name, and start it before making changes.
4. Stop the session when you’re done. Use **Sessions** to review or export activity, **Search** to find changes across sessions, and **Violations** to review contract issues.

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
