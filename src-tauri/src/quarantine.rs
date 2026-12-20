use crate::{
    contract,
    error::{Error, Result},
    models::Folder,
    safety::{checked_path, validate_root},
    state::{AppState, Shared},
    task::Task,
    util,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};
use tauri::{AppHandle, State};
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Fix {
    pub(crate) source: PathBuf,
    pub(crate) destination: Option<PathBuf>,
    pub(crate) hash: String,
}

#[derive(Serialize, Deserialize)]
struct Journal {
    root: PathBuf,
    fixes: Vec<Fix>,
}

pub fn journal_root(state: &AppState, folder: &Folder, kind: &str) -> PathBuf {
    let key = blake3::hash(folder.path.to_lowercase().as_bytes())
        .to_hex()
        .to_string();
    state.data_dir.join(kind).join(key)
}

pub fn latest_journal(root: PathBuf) -> Result<Option<PathBuf>> {
    if !root.try_exists()? {
        return Ok(None);
    }
    let mut latest = None;
    for entry in fs::read_dir(root)? {
        let path = entry?.path();
        if path.file_name().is_some_and(|name| {
            name.to_string_lossy()
                .starts_with(|c: char| c.is_ascii_digit())
        }) && path.join("manifest.json").is_file()
            && latest.as_ref().is_none_or(|previous| &path > previous)
        {
            latest = Some(path);
        }
    }
    Ok(latest)
}

pub fn hash(path: &Path) -> Result<String> {
    Ok(util::hash_file(&path.to_string_lossy())?)
}

fn move_verified(from: &Path, to: &Path, expected: &str) -> Result<()> {
    if hash(from)? != expected {
        return Err(Error::msg(format!("File changed: {}", from.display())));
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Foundation::ERROR_NOT_SAME_DEVICE;
        use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

        let wide = |path: &Path| {
            path.as_os_str()
                .encode_wide()
                .chain(Some(0))
                .collect::<Vec<_>>()
        };
        let (source, destination) = (wide(from), wide(to));
        // With zero flags the move preserves file metadata and refuses to replace a destination.
        if unsafe { MoveFileExW(source.as_ptr(), destination.as_ptr(), 0) } != 0 {
            return Ok(());
        }
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_NOT_SAME_DEVICE as i32) {
            return Err(error.into());
        }
    }
    let parent = to
        .parent()
        .ok_or_else(|| Error::msg("Invalid delivery destination"))?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    std::io::copy(&mut File::open(from)?, &mut temporary)?;
    temporary.as_file().sync_all()?;
    if hash(temporary.path())? != expected || hash(from)? != expected {
        return Err(Error::msg(format!(
            "File changed while copying: {}",
            from.display()
        )));
    }
    temporary
        .persist_noclobber(to)
        .map_err(|error| error.error)?;
    fs::remove_file(from)?;
    Ok(())
}

fn location(root: &Path, path: &Path) -> Result<PathBuf> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| Error::msg("Fix path exceeds the watched folder"))?;
    checked_path(root, relative)
}

pub fn apply(
    root: PathBuf,
    parent: PathBuf,
    fixes: Vec<Fix>,
    keepers: &HashMap<String, PathBuf>,
) -> Result<()> {
    fs::create_dir_all(&parent)?;
    let staged = tempfile::tempdir_in(&parent)?;
    let folder_journal = parent.join(format!(
        "{:020}-{}",
        util::now_ms(),
        staged
            .path()
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
    ));
    let journal = Journal { root, fixes };
    fs::write(
        staged.path().join("manifest.json"),
        serde_json::to_vec(&journal)?,
    )?;
    fs::rename(staged.path(), &folder_journal)?;

    let result = (|| {
        for (index, fix) in journal.fixes.iter().enumerate() {
            let source = location(&journal.root, &fix.source)?;
            let target = match &fix.destination {
                Some(target) => location(&journal.root, target)?,
                None => folder_journal.join(index.to_string()),
            };
            if let Some(keep) = keepers.get(&fix.hash) {
                let keep = location(&journal.root, keep)?;
                if hash(&keep)? != fix.hash
                    || journal
                        .fixes
                        .iter()
                        .any(|f| util::eq_path(&util::norm(&f.source), &util::norm(&keep)))
                {
                    return Err(Error::msg("The retained copy changed. Scan again."));
                }
            }
            move_verified(&source, &target, &fix.hash)?;
        }
        Ok(())
    })();
    result
}
pub fn undo(state: &AppState, folder: &Folder, folder_journal: PathBuf) -> Result<()> {
    let journal: Journal =
        serde_json::from_slice(&fs::read(folder_journal.join("manifest.json"))?)?;
    if validate_root(&state, Path::new(&folder.path))? != journal.root {
        return Err(Error::msg("The original delivery folder has changed"));
    }
    let result = (|| {
        for (index, fix) in journal.fixes.iter().enumerate().rev() {
            let original = location(&journal.root, &fix.source)?;
            let target = match &fix.destination {
                Some(target) => location(&journal.root, target)?,
                None => folder_journal.join(index.to_string()),
            };
            if !target.try_exists()? {
                if hash(&original).is_ok_and(|digest| digest == fix.hash) {
                    continue;
                }
                return Err(Error::msg(format!(
                    "Recovery copy unavailable: {}",
                    original.display()
                )));
            }
            if original.try_exists()? {
                if hash(&original)? == fix.hash && hash(&target)? == fix.hash {
                    // Both copies can exist if an interrupted cross-volume move finished copying.
                    fs::remove_file(target)?;
                    continue;
                }
                return Err(Error::msg(format!(
                    "Undo would overwrite {}",
                    original.display()
                )));
            }
            move_verified(&target, &original, &fix.hash)?;
        }
        fs::remove_dir_all(folder_journal)?;
        Ok(())
    })();
    result
}

#[derive(Serialize)]
pub struct Group {
    hash: String,
    bytes: u64,
    paths: Vec<String>,
}

#[tauri::command(async)]
pub fn duplicates(
    app: AppHandle,
    state: State<'_, Shared>,
    folder: i64,
    min: u64,
) -> Result<Vec<Group>> {
    let task = Task::new(&state, Some(&app))?;
    find(&state, &task, folder, min)
}

fn find(state: &AppState, task: &Task, folder: i64, min: u64) -> Result<Vec<Group>> {
    let cfg = state.config();
    let f = cfg
        .folder_by_id(folder)
        .ok_or_else(|| Error::msg("Choose an enabled folder"))?;
    let root = validate_root(state, Path::new(&f.path))?;
    let rows = {
        let c = state.reader();
        let mut stmt=c.prepare("SELECT path,size,mtime,hash FROM files WHERE folder_id=?1 AND is_dir=0 AND size IN (SELECT size FROM files WHERE folder_id=?1 AND is_dir=0 AND size>=?2 GROUP BY size HAVING count(*)>1) ORDER BY created,path")?;
        let rows = stmt.query_map((folder, min), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, u64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut partial = HashMap::new();
    for (i, (path, size, mtime, cached)) in rows.into_iter().enumerate() {
        task.progress("Sampling files", i)?;
        let relative = Path::new(&path)
            .strip_prefix(&f.path)
            .map_err(|_| Error::msg("Invalid catalog path"))?;
        let p = checked_path(&root, relative)?;
        let mut file = File::open(p)?;
        let m = file.metadata()?;
        if m.len() != size || util::times(&m).0 != mtime {
            return Err(Error::msg("Catalog changed. Reconcile and retry."));
        }
        let mut sample = vec![0; size.min(65536) as usize];
        file.read_exact(&mut sample)?;
        partial
            .entry((size, blake3::hash(&sample)))
            .or_insert_with(Vec::new)
            .push((path, mtime, cached));
    }
    let mut groups = HashMap::new();
    let mut i = 0;
    for ((size, _), items) in partial {
        if items.len() < 2 {
            continue;
        }
        for (path, mtime, cached) in items {
            task.progress("Comparing files", i)?;
            i += 1;
            let digest = match cached {
                Some(h) => h,
                None => {
                    let h = util::hash_file(&path)?;
                    state.db().execute(
                        "UPDATE files SET hash=? WHERE path=? AND size=? AND mtime=? AND is_dir=0",
                        (&h, &path, size, mtime),
                    )?;
                    h
                }
            };
            groups
                .entry(digest.clone())
                .or_insert_with(|| Group {
                    hash: digest,
                    bytes: size,
                    paths: vec![],
                })
                .paths
                .push(path)
        }
    }
    let mut out: Vec<_> = groups.into_values().filter(|g| g.paths.len() > 1).collect();
    out.sort_by_key(|g| std::cmp::Reverse(g.bytes * (g.paths.len() - 1) as u64));
    Ok(out)
}

#[tauri::command(async)]
pub fn duplicate_batch(
    app: AppHandle,
    state: State<'_, Shared>,
    folder: i64,
    paths: Option<Vec<String>>,
) -> Result<()> {
    crate::pro::require(&state)?;
    let _guard = state.lock_safety();
    let result = batch(&state, folder, paths);
    contract::scan_in_background(app, state.inner().clone());
    result
}
fn batch(state: &AppState, folder: i64, paths: Option<Vec<String>>) -> Result<()> {
    let cfg = state.config();
    let f = cfg
        .folder_by_id(folder)
        .ok_or_else(|| Error::msg("Choose an enabled folder"))?;
    let parent = journal_root(state, f, "duplicates");
    let Some(paths) = paths else {
        return undo(
            state,
            f,
            latest_journal(parent)?.ok_or_else(|| Error::msg("No quarantine batch to undo"))?,
        );
    };
    if paths.is_empty() {
        return Err(Error::msg("Select copies first"));
    }
    let root = validate_root(state, Path::new(&f.path))?;
    let resolve = |path: &str| {
        checked_path(
            &root,
            Path::new(path)
                .strip_prefix(&f.path)
                .map_err(|_| Error::msg("Invalid path"))?,
        )
    };
    let mut fixes = vec![];
    let mut keepers = HashMap::new();
    let c = state.reader();
    for p in &paths {
        let h: String = c.query_row(
            "SELECT hash FROM files WHERE folder_id=? AND path=? AND is_dir=0",
            (folder, p),
            |r| r.get(0),
        )?;
        if !keepers.contains_key(&h) {
            let mut stmt =
                c.prepare("SELECT path FROM files WHERE folder_id=? AND hash=? AND is_dir=0")?;
            let candidates = stmt.query_map((folder, &h), |r| r.get::<_, String>(0))?;
            for candidate in candidates {
                let other = candidate?;
                if !paths.iter().any(|p| util::eq_path(p, &other)) {
                    let k = resolve(&other)?;
                    if hash(&k)? == h {
                        keepers.insert(h.clone(), k);
                        break;
                    }
                }
            }
            if !keepers.contains_key(&h) {
                return Err(Error::msg("Keep at least one verified copy of each file"));
            }
        }
        fixes.push(Fix {
            source: resolve(p)?,
            destination: None,
            hash: h,
        })
    }
    drop(c);
    apply(root, parent, fixes, &keepers)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verified_move_refuses_changes_and_occupied_destinations() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source.txt");
        let target = temp.path().join("target.txt");
        fs::write(&source, b"to be moved").unwrap();
        let expected = hash(&source).unwrap();
        assert!(move_verified(&source, &target, "wrong hash").is_err());
        fs::write(&target, b"keep me").unwrap();
        assert!(move_verified(&source, &target, &expected).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"keep me");
        fs::remove_file(&target).unwrap();
        move_verified(&source, &target, &expected).unwrap();
        assert!(!source.exists());
        move_verified(&target, &source, &expected).unwrap();
        assert_eq!(fs::read(source).unwrap(), b"to be moved");
    }
}

#[test]
fn verified_batch() {
    use crate::integration::*;
    let d = tempfile::tempdir().unwrap();
    let state = fixture(d.path());
    let root = d.path().join("source");
    let a = root.join("a");
    let b = root.join("b");
    fs::write(&a, b"same").unwrap();
    fs::copy(&a, &b).unwrap();
    scan(&state);
    let task = Task::new(&state, None).unwrap();
    let g = find(&state, &task, 1, 0).unwrap();
    assert_eq!(g.len(), 1);
    assert!(batch(&state, 1, Some(g[0].paths.clone())).is_err());
    batch(&state, 1, Some(vec![util::norm(&b)])).unwrap();
    assert!(!b.exists() && a.exists());
    batch(&state, 1, None).unwrap();
    assert_eq!(fs::read(&b).unwrap(), b"same");
    fs::write(&a, b"different").unwrap();
    assert!(batch(&state, 1, Some(vec![util::norm(&b)])).is_err());
    scan(&state);
    assert!(find(&state, &task, 1, 0).unwrap().is_empty());
    assert!(state
        .db()
        .prepare("SELECT 1 FROM files WHERE hash IS NULL AND size=9")
        .unwrap()
        .exists([])
        .unwrap());
}
