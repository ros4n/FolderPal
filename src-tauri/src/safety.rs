use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_notification::NotificationExt;
use tempfile::TempDir;
use walkdir::WalkDir;

use crate::error::{Error, Result};
use crate::models::{ChangeKind, FsChange};
use crate::state::{AppState, Shared};
use crate::{contract, db, util};

const BYTE_LIMIT: u64 = 512 * 1024 * 1024;
const ENTRY_LIMIT: usize = 25_000;
pub const CANARY_NAME: &str = "FolderPal Safety Canary.txt";
const CANARY_CONTENT: &[u8] =
    b"FolderPal safety canary. Leave this file in place while monitoring.\r\n";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Root {
    pub path: PathBuf,
    pub recursive: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Snapshot {
    roots: Vec<Root>,
    ignore: Vec<String>,
    entries: BTreeMap<String, Entry>,
    #[serde(default)]
    missing_roots: BTreeSet<usize>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    root: usize,
    relative: PathBuf,
    hash: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RollbackPreview {
    token: String,
    restore: Vec<String>,
    remove: Vec<String>,
}

fn store(state: &AppState) -> Result<PathBuf> {
    let path = state.data_dir.join("snapshots");
    fs::create_dir_all(&path)?;
    Ok(path)
}

fn baseline_path(state: &AppState, id: i64) -> PathBuf {
    state
        .data_dir
        .join("snapshots")
        .join(format!("session-{id}"))
}

fn recovery_path(state: &AppState, id: i64) -> PathBuf {
    state
        .data_dir
        .join("snapshots")
        .join(format!("recovery-{id}"))
}

pub(crate) fn ordinary(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    !meta.file_type().is_symlink() && (meta.is_file() || meta.is_dir())
}

pub(crate) fn validate_root(state: &AppState, path: &Path) -> Result<PathBuf> {
    let root = path.canonicalize()?;
    let normalized = |p: &Path| util::norm(p).to_lowercase();
    let data = normalized(&state.data_dir);
    let candidate = normalized(&root);
    if candidate == data
        || util::is_under(&candidate, &data)
        || util::is_under(&data, &candidate)
        || root.parent().is_none()
        || !fs::symlink_metadata(path)?.is_dir()
        || path
            .ancestors()
            .filter(|ancestor| !ancestor.as_os_str().is_empty())
            .any(|ancestor| {
                fs::symlink_metadata(ancestor).is_ok_and(|metadata| !ordinary(&metadata))
            })
    {
        return Err(Error::msg(format!(
            "Choose a regular folder outside FolderPal storage: {}",
            path.display()
        )));
    }
    Ok(root)
}

pub(crate) fn checked_path(root: &Path, relative: &Path) -> Result<PathBuf> {
    let mut path = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err(Error::msg("Invalid relative path"));
        };
        if name.to_string_lossy().contains(':') {
            return Err(Error::msg(
                "Alternate data streams are outside the managed folder",
            ));
        }
        path.push(name);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if !ordinary(&metadata) => {
                return Err(Error::msg(format!(
                    "Unsupported link or special file: {}",
                    path.display()
                )));
            }
            Err(error)
                if !matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                return Err(error.into())
            }
            _ => {}
        }
    }
    Ok(path)
}

fn scan(roots: &[Root], ignore: &[String], destination: Option<&Path>) -> Result<Snapshot> {
    let patterns = ignore
        .iter()
        .map(|pattern| crate::rules::wildcard_regex(pattern))
        .collect::<Result<Vec<_>>>()?;
    let mut entries = BTreeMap::new();
    let mut bytes = 0u64;
    let mut missing_roots = BTreeSet::new();
    for (index, root) in roots.iter().enumerate() {
        match fs::symlink_metadata(&root.path) {
            Ok(meta)
                if ordinary(&meta) && meta.is_dir() && root.path.canonicalize()? == root.path => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let parent = root
                    .path
                    .parent()
                    .ok_or_else(|| Error::msg("Watched folder has no parent"))?;
                if !parent.is_dir() || parent.canonicalize()? != parent {
                    return Err(Error::msg(format!(
                        "Watched folder parent changed: {}",
                        parent.display()
                    )));
                }
                missing_roots.insert(index);
                continue;
            }
            _ => {
                return Err(Error::msg(format!(
                    "Watched folder changed: {}",
                    root.path.display()
                )))
            }
        }
        for item in WalkDir::new(&root.path)
            .min_depth(1)
            .max_depth(if root.recursive { usize::MAX } else { 1 })
            .follow_links(false)
            .into_iter()
            .filter_entry(|item| {
                !patterns
                    .iter()
                    .flatten()
                    .any(|p| p.is_match(&item.file_name().to_string_lossy()))
            })
        {
            let item = item.map_err(|error| Error::msg(error.to_string()))?;
            let relative = item
                .path()
                .strip_prefix(&root.path)
                .map_err(|error| Error::msg(error.to_string()))?;
            let path = checked_path(&root.path, relative)?;
            let meta = fs::symlink_metadata(&path)?;
            if meta.is_dir() && !root.recursive {
                continue;
            }
            if entries.len() >= ENTRY_LIMIT {
                return Err(Error::msg("Snapshot exceeds the 25,000 entry limit"));
            }
            let hash = if meta.is_file() {
                let remaining = BYTE_LIMIT - bytes;
                if meta.len() > remaining {
                    return Err(Error::msg("Snapshot exceeds the 512 MiB limit"));
                }
                let mut input = File::open(&path)?.take(remaining + 1);
                let mut hasher = blake3::Hasher::new();
                let mut temporary = destination
                    .map(tempfile::NamedTempFile::new_in)
                    .transpose()?;
                let mut buffer = [0; 64 * 1024];
                let mut size = 0;
                loop {
                    let count = input.read(&mut buffer)?;
                    if count == 0 {
                        break;
                    }
                    size += count as u64;
                    if size > remaining {
                        return Err(Error::msg("Snapshot exceeds the 512 MiB limit"));
                    }
                    hasher.update(&buffer[..count]);
                    if let Some(file) = &mut temporary {
                        file.write_all(&buffer[..count])?;
                    }
                }
                if size != meta.len() || fs::metadata(&path)?.modified()? != meta.modified()? {
                    return Err(Error::msg(format!(
                        "File changed during snapshot: {}",
                        path.display()
                    )));
                }
                bytes += size;
                let hash = hasher.finalize().to_hex().to_string();
                if let (Some(file), Some(dir)) = (temporary, destination) {
                    let blob = dir.join(&hash);
                    if !blob.exists() {
                        file.as_file().sync_all()?;
                        file.persist_noclobber(blob).map_err(|error| error.error)?;
                    }
                }
                Some(hash)
            } else {
                None
            };
            let key = format!(
                "{index}/{}",
                relative
                    .to_str()
                    .ok_or_else(|| Error::msg("Unsupported filename encoding"))?
            );
            entries.insert(
                key,
                Entry {
                    root: index,
                    relative: relative.into(),
                    hash,
                },
            );
        }
    }
    Ok(Snapshot {
        roots: roots.to_vec(),
        ignore: ignore.to_vec(),
        entries,
        missing_roots,
    })
}

fn stage(state: &AppState, roots: &[Root], ignore: &[String]) -> Result<(TempDir, Snapshot)> {
    let temporary = tempfile::tempdir_in(store(state)?)?;
    let snapshot = scan(roots, ignore, Some(temporary.path()))?;
    if scan(roots, ignore, None)? != snapshot {
        return Err(Error::msg(
            "Folder contents changed during snapshot. Close other tools and retry.",
        ));
    }
    fs::write(
        temporary.path().join("manifest.json"),
        serde_json::to_vec(&snapshot)?,
    )?;
    Ok((temporary, snapshot))
}

pub fn baseline(state: &AppState) -> Result<TempDir> {
    let config = state.config();
    let mut roots: Vec<Root> = Vec::new();
    for watched in config
        .folders
        .iter()
        .filter(|watched| watched.folder.enabled)
    {
        let path = validate_root(state, Path::new(&watched.folder.path))?;
        let lower = util::norm(&path).to_lowercase();
        if roots.iter().any(|root| {
            let other = util::norm(&root.path).to_lowercase();
            lower == other || util::is_under(&lower, &other) || util::is_under(&other, &lower)
        }) {
            return Err(Error::msg(
                "Protected sessions require watched folders that do not overlap",
            ));
        }
        roots.push(Root {
            path,
            recursive: watched.folder.recursive,
        });
    }
    if roots.is_empty() {
        return Err(Error::msg(
            "Add an enabled watched folder before starting a protected session",
        ));
    }
    let (temporary, snapshot) = stage(state, &roots, &config.settings.ignore_patterns)?;
    if !snapshot.missing_roots.is_empty() {
        return Err(Error::msg("A watched folder disappeared during snapshot"));
    }
    Ok(temporary)
}

pub fn save_baseline(state: &AppState, temporary: TempDir, id: i64) -> Result<()> {
    fs::rename(temporary.path(), baseline_path(state, id))?;
    Ok(())
}

pub fn remove_baseline(state: &AppState, id: i64) -> Result<()> {
    for path in [baseline_path(state, id), recovery_path(state, id)] {
        match fs::remove_dir_all(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn load_snapshot(path: &Path) -> Result<Snapshot> {
    Ok(serde_json::from_slice(&fs::read(
        path.join("manifest.json"),
    )?)?)
}

fn validate_snapshot(state: &AppState, snapshot: &Snapshot) -> Result<()> {
    let data = util::norm(&state.data_dir).to_lowercase();
    for root in &snapshot.roots {
        let path = util::norm(&root.path).to_lowercase();
        if !root.path.is_absolute()
            || root.path.parent().is_none()
            || path == data
            || util::is_under(&data, &path)
            || util::is_under(&path, &data)
        {
            return Err(Error::msg("Snapshot contains an invalid watched folder"));
        }
    }
    Ok(())
}

fn path_for(snapshot: &Snapshot, entry: &Entry) -> Result<PathBuf> {
    let root = snapshot
        .roots
        .get(entry.root)
        .ok_or_else(|| Error::msg("Invalid snapshot root"))?;
    checked_path(&root.path, &entry.relative)
}

fn plan(target: &Snapshot, current: &Snapshot) -> Result<RollbackPreview> {
    let mut restore = Vec::new();
    let mut remove = Vec::new();
    for (index, root) in target.roots.iter().enumerate() {
        if current.missing_roots.contains(&index) && !target.missing_roots.contains(&index) {
            restore.push(root.path.display().to_string());
        }
        if target.missing_roots.contains(&index) && !current.missing_roots.contains(&index) {
            remove.push(root.path.display().to_string());
        }
    }
    for (key, entry) in &target.entries {
        if current.entries.get(key) != Some(entry) {
            restore.push(path_for(target, entry)?.display().to_string());
        }
    }
    for (key, entry) in &current.entries {
        if target
            .entries
            .get(key)
            .is_none_or(|other| other.hash.is_some() != entry.hash.is_some())
        {
            remove.push(path_for(current, entry)?.display().to_string());
        }
    }
    let token = blake3::hash(&serde_json::to_vec(&(target, current))?)
        .to_hex()
        .to_string();
    Ok(RollbackPreview {
        token,
        restore,
        remove,
    })
}

fn check_session(state: &AppState, id: i64) -> Result<()> {
    if state.session().is_some() {
        return Err(Error::msg(
            "Finish the active session before restoring files",
        ));
    }
    if db::get_session(&state.db(), id)?.is_none() {
        return Err(Error::msg("Session unavailable"));
    }
    Ok(())
}

#[tauri::command(async)]
pub fn rollback_preview(
    state: State<'_, Shared>,
    id: i64,
    undo: bool,
) -> Result<Option<RollbackPreview>> {
    let _lock = state.lock_safety();
    crate::pro::require(&state)?;
    check_session(&state, id)?;
    let source = if undo {
        recovery_path(&state, id)
    } else {
        baseline_path(&state, id)
    };
    if !source.exists() {
        return Ok(None);
    }
    let target = load_snapshot(&source)?;
    validate_snapshot(&state, &target)?;
    let current = scan(&target.roots, &target.ignore, None)?;
    Ok(Some(plan(&target, &current)?))
}

fn restore_snapshot(source: &Path, target: &Snapshot, current: &Snapshot) -> Result<()> {
    for (key, entry) in &target.entries {
        if current.entries.get(key) == Some(entry) {
            continue;
        }
        if let Some(hash) = &entry.hash {
            if hash.len() != 64
                || !hash.bytes().all(|byte| byte.is_ascii_hexdigit())
                || util::hash_file(&source.join(hash).to_string_lossy())? != *hash
            {
                return Err(Error::msg("Snapshot content failed verification"));
            }
        }
    }
    for (key, entry) in current.entries.iter().rev() {
        let other = target.entries.get(key);
        if other == Some(entry) {
            continue;
        }
        let path = path_for(current, entry)?;
        if let Some(hash) = &entry.hash {
            if util::hash_file(&path.to_string_lossy())? != *hash {
                return Err(Error::msg(format!(
                    "File changed after preview: {}",
                    path.display()
                )));
            }
            fs::remove_file(path)?;
        } else {
            if let Err(error) = fs::remove_dir(&path) {
                if error.kind() != std::io::ErrorKind::DirectoryNotEmpty || other.is_some() {
                    return Err(error.into());
                }
            }
        }
    }
    for (index, root) in target.roots.iter().enumerate() {
        match (
            current.missing_roots.contains(&index),
            target.missing_roots.contains(&index),
        ) {
            (true, false) => fs::create_dir(&root.path)?,
            (false, true) => fs::remove_dir(&root.path)?,
            _ => {}
        }
    }
    for (key, entry) in &target.entries {
        if current.entries.get(key) == Some(entry) {
            continue;
        }
        let path = path_for(target, entry)?;
        if let Some(hash) = &entry.hash {
            let parent = path
                .parent()
                .ok_or_else(|| Error::msg("Invalid restore path"))?;
            let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
            std::io::copy(&mut File::open(source.join(hash))?, &mut temporary)?;
            temporary.as_file().sync_all()?;
            temporary
                .persist_noclobber(path)
                .map_err(|error| error.error)?;
        } else {
            fs::create_dir(path)?;
        }
    }
    Ok(())
}

#[tauri::command(async)]
pub fn rollback_apply(
    app: AppHandle,
    state: State<'_, Shared>,
    id: i64,
    undo: bool,
    token: String,
) -> Result<()> {
    let _lock = state.lock_safety();
    crate::pro::require(&state)?;
    check_session(&state, id)?;
    let recovery = recovery_path(&state, id);
    let source = if undo {
        recovery.clone()
    } else {
        baseline_path(&state, id)
    };
    if !undo && recovery.exists() {
        return Err(Error::msg(
            "Undo the previous rollback before creating another",
        ));
    }
    let target = load_snapshot(&source)?;
    validate_snapshot(&state, &target)?;
    let (saved, current) = stage(&state, &target.roots, &target.ignore)?;
    if plan(&target, &current)?.token != token {
        return Err(Error::msg(
            "Files changed since the preview. Review the new plan before applying.",
        ));
    }
    let checkpoint = if undo {
        saved.keep()
    } else {
        fs::rename(saved.path(), &recovery)?;
        recovery.clone()
    };
    let result = restore_snapshot(&source, &target, &current);
    state.inner().rebuild_monitor();
    contract::scan_in_background(app, state.inner().clone());
    if let Err(error) = result {
        return Err(Error::msg(format!(
            "Restore stopped: {error}. Recovery copy: {}",
            checkpoint.display()
        )));
    }
    if undo {
        fs::remove_dir_all(recovery)?;
        fs::remove_dir_all(checkpoint)?;
    }
    Ok(())
}

#[tauri::command(async)]
pub fn plant_canary(state: State<'_, Shared>, folder_id: i64) -> Result<String> {
    let _lock = state.lock_safety();
    let config = state.config();
    let folder = config
        .folder_by_id(folder_id)
        .ok_or_else(|| Error::msg("Choose an enabled watched folder"))?;
    let root = validate_root(&state, Path::new(&folder.path))?;
    let path = root.join(CANARY_NAME);
    let normalized = util::norm(&path);
    let conn = state.db();
    let key = format!("canary:{}", normalized.to_lowercase());
    if path.try_exists()? {
        if db::get_setting(&conn, &key)?.is_none()
            || !ordinary(&fs::symlink_metadata(&path)?)
            || !unchanged_canary(&path)
        {
            return Err(Error::msg(
                "A different file already has the canary name. Move it before planting another.",
            ));
        }
    } else {
        let mut temporary = tempfile::NamedTempFile::new_in(root)?;
        temporary.write_all(CANARY_CONTENT)?;
        temporary
            .persist_noclobber(&path)
            .map_err(|error| error.error)?;
    }
    db::set_setting(&conn, &key, "armed")?;
    Ok(normalized)
}

fn unchanged_canary(path: &Path) -> bool {
    File::open(path)
        .ok()
        .and_then(|file| {
            let mut content = Vec::new();
            file.take(CANARY_CONTENT.len() as u64 + 1)
                .read_to_end(&mut content)
                .ok()?;
            Some(content)
        })
        .as_deref()
        == Some(CANARY_CONTENT)
}

#[derive(Default)]
pub struct Tripwire {
    burst: HashMap<String, Instant>,
    last_burst: Option<Instant>,
}

impl Tripwire {
    pub fn observe(&mut self, app: &AppHandle, state: &AppState, change: &FsChange) {
        if util::now_ms().saturating_sub(change.at) > 10_000 {
            return;
        }
        let config = state.config();
        for path in [Some(change.path.as_str()), change.old_path.as_deref()]
            .into_iter()
            .flatten()
        {
            if !util::file_name(path).eq_ignore_ascii_case(CANARY_NAME)
                || config.folder_for(path).is_none()
            {
                continue;
            }
            let key = format!("canary:{}", path.to_lowercase());
            let conn = state.db();
            if db::get_setting(&conn, &key).ok().flatten().as_deref() == Some("armed")
                && (matches!(change.kind, ChangeKind::Deleted | ChangeKind::Moved)
                    || !unchanged_canary(Path::new(path)))
            {
                let _ = db::set_setting(&conn, &key, "triggered");
                drop(conn);
                notify(app, state, "FolderPal canary changed", path);
            }
        }
        if !matches!(
            change.kind,
            ChangeKind::Deleted | ChangeKind::Renamed | ChangeKind::Moved
        ) {
            return;
        }
        let path = change.old_path.as_deref().unwrap_or(&change.path);
        if config.tracked_folder(path).is_some() && self.record(Instant::now(), path) {
            notify(
                app,
                state,
                "FolderPal mass-change alert",
                "At least 12 watched paths were deleted, moved, or renamed within 5 seconds.",
            );
        }
    }

    fn record(&mut self, now: Instant, path: &str) -> bool {
        if self
            .last_burst
            .is_some_and(|time| now.duration_since(time) < Duration::from_secs(30))
        {
            return false;
        }
        self.burst
            .retain(|_, time| now.duration_since(*time) <= Duration::from_secs(5));
        self.burst.insert(path.to_lowercase(), now);
        if self.burst.len() < 12 {
            return false;
        }
        self.last_burst = Some(now);
        self.burst.clear();
        true
    }
}

fn notify(app: &AppHandle, state: &AppState, title: &str, body: &str) {
    let _ = app.emit("safety-alert", (title, body));
    if state.config().settings.notifications {
        let _ = app.notification().builder().title(title).body(body).show();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tripwire_counts_distinct_recent_paths_and_throttles_alerts() {
        let mut tripwire = Tripwire::default();
        let now = Instant::now();
        for index in 0..11 {
            assert!(!tripwire.record(now, &format!("file-{index}")));
        }
        assert!(!tripwire.record(now, "FILE-0"));
        assert!(tripwire.record(now, "file-11"));
        assert!(!tripwire.record(now + Duration::from_secs(1), "file-12"));
        let later = now + Duration::from_secs(31);
        for index in 0..11 {
            assert!(!tripwire.record(later, &format!("file-{index}")));
        }
        assert!(!tripwire.record(later + Duration::from_secs(6), "file-11"));
    }

    #[test]
    fn restores_and_undoes_content_and_structure() {
        let work = tempfile::tempdir().unwrap();
        let baseline = tempfile::tempdir().unwrap();
        let recovery = tempfile::tempdir().unwrap();
        let root = Root {
            path: work.path().canonicalize().unwrap(),
            recursive: true,
        };
        let roots = [root.clone()];
        let ignore = [".git".to_string()];
        let renamed = root.path.join("old");
        fs::create_dir(&renamed).unwrap();
        fs::create_dir(root.path.join(".git")).unwrap();
        fs::create_dir(root.path.join("empty")).unwrap();
        fs::write(renamed.join("original.txt"), b"before").unwrap();
        fs::write(root.path.join("modified.txt"), b"before").unwrap();
        let before = scan(&roots, &ignore, Some(baseline.path())).unwrap();

        let after_dir = root.path.join("new");
        fs::rename(&renamed, &after_dir).unwrap();
        fs::remove_dir(root.path.join("empty")).unwrap();
        fs::write(root.path.join("modified.txt"), b"after").unwrap();
        fs::write(root.path.join(".git").join("config"), b"untouched").unwrap();
        let after = scan(&roots, &ignore, Some(recovery.path())).unwrap();
        let preview = plan(&before, &after).unwrap();
        assert_eq!(preview.restore.len(), 4);
        assert_eq!(preview.remove.len(), 2);
        restore_snapshot(baseline.path(), &before, &after).unwrap();
        assert_eq!(fs::read(renamed.join("original.txt")).unwrap(), b"before");
        assert_eq!(fs::read(root.path.join("modified.txt")).unwrap(), b"before");
        assert!(!after_dir.exists());
        assert!(root.path.join("empty").is_dir());
        assert_eq!(
            fs::read(root.path.join(".git").join("config")).unwrap(),
            b"untouched"
        );

        restore_snapshot(recovery.path(), &after, &before).unwrap();
        assert_eq!(fs::read(root.path.join("modified.txt")).unwrap(), b"after");
        assert!(after_dir.join("original.txt").is_file());
        assert!(!renamed.exists());
    }

    #[test]
    fn restores_a_removed_watched_root() {
        let parent = tempfile::tempdir().unwrap();
        let path = parent.path().canonicalize().unwrap().join("watched");
        fs::create_dir(&path).unwrap();
        fs::write(path.join("a"), b"present").unwrap();
        let roots = [Root {
            path: path.clone(),
            recursive: true,
        }];
        let store = tempfile::tempdir().unwrap();
        let before = scan(&roots, &[], Some(store.path())).unwrap();
        fs::remove_dir_all(&path).unwrap();
        let after = scan(&roots, &[], None).unwrap();
        assert_eq!(plan(&before, &after).unwrap().restore.len(), 2);
        restore_snapshot(store.path(), &before, &after).unwrap();
        assert_eq!(fs::read(path.join("a")).unwrap(), b"present");
    }
}
