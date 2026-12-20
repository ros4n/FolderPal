use crate::{
    error::{Error, Result},
    report::{decode, hex, signing_key},
    safety::{checked_path, ordinary, validate_root},
    state::{AppState, Shared},
    task::Task,
    util,
};
use ed25519_dalek::{Signature, Signer};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};
use tauri::{AppHandle, State};
use tempfile::NamedTempFile;
use walkdir::WalkDir;

const MIN: u32 = 65536;
const AVG: u32 = 262144;
const MAX: u32 = 1048576;

#[derive(Serialize, Deserialize)]
struct Entry {
    path: PathBuf,
    mtime: i64,
    size: u64,
    hash: String,
    chunks: Vec<String>,
}
#[derive(Serialize, Deserialize)]
struct Snapshot {
    id: String,
    root: PathBuf,
    files: Vec<Entry>,
    dirs: Vec<PathBuf>,
    skipped: Vec<String>,
    respect: bool,
}
#[derive(Serialize, Deserialize)]
struct Signed {
    snapshot: Snapshot,
    signature: String,
}
#[derive(Deserialize)]
pub struct Request {
    repo: PathBuf,
    folder: i64,
    action: String,
    id: Option<String>,
    respect: bool,
    overwrite: bool,
}

fn atomic(path: &Path, data: &[u8]) -> Result<()> {
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir)?;
    let mut file = NamedTempFile::new_in(dir)?;
    file.write_all(data)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path).map_err(|e| e.error)?;
    Ok(())
}
fn chunk_path(repo: &Path, h: &str) -> Result<PathBuf> {
    if h.len() != 64 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::msg("Invalid chunk identifier"));
    }
    checked_path(
        repo,
        &Path::new("chunks")
            .join(&h[..2])
            .join(&h[2..4])
            .join(format!("{h}.zst")),
    )
}
fn load(repo: &Path, h: &str) -> Result<Vec<u8>> {
    let read = || -> Result<Vec<u8>> {
        let mut data = vec![];
        let mut decoder = zstd::stream::read::Decoder::new(File::open(chunk_path(repo, h)?)?)?;
        decoder.window_log_max(23)?;
        decoder.take(MAX as u64 + 1).read_to_end(&mut data)?;
        if data.len() > MAX as usize || blake3::hash(&data).to_hex().as_str() != h {
            return Err(Error::msg("Corrupt content"));
        }
        Ok(data)
    };
    read().map_err(|e| Error::msg(format!("Chunk {h} unavailable or corrupt ({e})")))
}

fn capture(
    repo: &Path,
    root: &Path,
    path: &Path,
    task: &Task,
    stored: &mut u64,
) -> Result<Option<Entry>> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| Error::msg("Invalid source"))?;
    if checked_path(root, relative).is_err() {
        return Ok(None);
    }
    let file = match File::open(path) {
        Ok(file) => file,
        Err(_) => return Ok(None),
    };
    let Ok(before) = file.metadata() else {
        return Ok(None);
    };
    let mut entry = Entry {
        path: relative.into(),
        mtime: util::times(&before).0,
        size: before.len(),
        hash: String::new(),
        chunks: vec![],
    };
    let mut digest = blake3::Hasher::new();
    let mut len = 0;
    for piece in fastcdc::v2020::StreamCDC::new(file, MIN, AVG, MAX) {
        task.check()?;
        let Ok(piece) = piece else { return Ok(None) };
        digest.update(&piece.data);
        len += piece.data.len() as u64;
        let h = blake3::hash(&piece.data).to_hex().to_string();
        let dest = chunk_path(repo, &h)?;
        if dest.try_exists()? {
            load(repo, &h)?;
        } else {
            let compressed = zstd::bulk::compress(&piece.data, 3)?;
            atomic(&dest, &compressed)?;
            *stored += compressed.len() as u64;
        }
        entry.chunks.push(h);
    }
    let Ok(after) = fs::symlink_metadata(path) else {
        return Ok(None);
    };
    if !ordinary(&after)
        || len != entry.size
        || len != after.len()
        || filetime::FileTime::from(before.modified()?)
            != filetime::FileTime::from(after.modified()?)
    {
        return Ok(None);
    }
    entry.hash = digest.finalize().to_hex().to_string();
    Ok(Some(entry))
}

fn stream(repo: &Path, entry: &Entry, mut out: impl Write, task: &Task) -> Result<()> {
    let mut digest = blake3::Hasher::new();
    let mut len = 0;
    for h in &entry.chunks {
        task.check()?;
        let bytes = load(repo, h)?;
        digest.update(&bytes);
        out.write_all(&bytes)?;
        len += bytes.len() as u64;
    }
    if len != entry.size || digest.finalize().to_hex().as_str() != entry.hash {
        return Err(Error::msg(format!(
            "File hash mismatch for {}",
            entry.path.display()
        )));
    }
    Ok(())
}
fn message(s: &Snapshot) -> Result<Vec<u8>> {
    let mut bytes = b"folderpal-backup-v1\0".to_vec();
    bytes.extend(serde_json::to_vec(s)?);
    Ok(bytes)
}
fn restore(repo: &Path, s: &Snapshot, overwrite: bool, task: &Task) -> Result<()> {
    for d in &s.dirs {
        checked_path(&s.root, d)?;
    }
    for entry in &s.files {
        let dest = checked_path(&s.root, &entry.path)?;
        if dest.try_exists()? && !overwrite {
            return Err(Error::msg("Confirm replacement of existing files first"));
        }
    }
    for d in &s.dirs {
        task.check()?;
        fs::create_dir_all(checked_path(&s.root, d)?)?;
    }
    for (i, entry) in s.files.iter().enumerate() {
        task.progress("Restoring", i)?;
        let dest = checked_path(&s.root, &entry.path)?;
        let dir = dest.parent().unwrap();
        fs::create_dir_all(dir)?;
        let mut temp = NamedTempFile::new_in(dir)?;
        stream(repo, entry, &mut temp, task)?;
        temp.as_file().set_modified(
            std::time::UNIX_EPOCH + std::time::Duration::from_millis(entry.mtime as u64),
        )?;
        temp.as_file().sync_all()?;
        task.check()?;
        if overwrite {
            temp.persist(dest)
        } else {
            temp.persist_noclobber(dest)
        }
        .map_err(|e| e.error)?;
    }
    Ok(())
}

#[tauri::command(async)]
pub fn backup(app: AppHandle, state: State<'_, Shared>, request: Request) -> Result<Value> {
    crate::pro::require(&state)?;
    let _safety = state.lock_safety();
    let task = Task::new(&state, Some(&app))?;
    let result = run(&state, &task, &request);
    if request.action == "restore" {
        if result.is_ok() {
            state.inner().rebuild_monitor();
        }
        crate::contract::scan_in_background(app.clone(), state.inner().clone())
    }
    result
}

fn run(state: &AppState, task: &Task, q: &Request) -> Result<Value> {
    task.progress("Checking repository", 0)?;
    let cfg = state.config();
    let folder = cfg
        .folder_by_id(q.folder)
        .ok_or_else(|| Error::msg("Choose an enabled watched folder"))?;
    let repo = validate_root(state, &q.repo)?;
    for w in &cfg.folders {
        let source = Path::new(&w.folder.path)
            .canonicalize()
            .map(|p| util::norm(&p))
            .unwrap_or_else(|_| w.folder.path.clone())
            .to_lowercase();
        let dest = util::norm(&repo).to_lowercase();
        if dest == source || util::is_under(&dest, &source) || util::is_under(&source, &dest) {
            return Err(Error::msg(
                "Choose a repository separate from watched folders",
            ));
        }
    }
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(checked_path(&repo, Path::new("lock"))?)?;
    fs2::FileExt::try_lock_exclusive(&lock).map_err(|_| Error::msg("Repository is busy"))?;
    let config = checked_path(&repo, Path::new("repository.json"))?;
    let snapshots = checked_path(&repo, Path::new("snapshots"))?;
    let key = signing_key(&state.data_dir)?;
    let format = json!({"version":1,"algorithm":"FastCDC v2020","normalization":1,"min":MIN,"avg":AVG,"max":MAX,"publicKey":hex(key.verifying_key().as_bytes())});
    if !config.try_exists()? && q.action == "create" {
        atomic(&config, &serde_json::to_vec_pretty(&format)?)?;
        fs::create_dir_all(&snapshots)?;
    }
    if !config.try_exists()? {
        return Err(Error::msg("No repository here yet. Create a backup first."));
    }
    if serde_json::from_slice::<Value>(&fs::read(config)?)? != format {
        return Err(Error::msg("Repository format or local signing key differs"));
    }
    if q.action == "create" {
        let root = validate_root(state, Path::new(&folder.path))?;
        let mut stored = 0;
        let mut s = Snapshot {
            id: util::now_ms().to_string(),
            root: root.clone(),
            files: vec![],
            dirs: vec![],
            skipped: vec![],
            respect: q.respect,
        };
        let walker = WalkDir::new(&root)
            .min_depth(1)
            .max_depth(if folder.recursive { usize::MAX } else { 1 })
            .into_iter()
            .filter_entry(|e| {
                e.depth() == 0
                    || (!q.respect || !cfg.is_ignored_name(&e.file_name().to_string_lossy()))
                        && !fs::symlink_metadata(e.path()).is_ok_and(|m| !ordinary(&m))
            });
        for item in walker {
            task.progress("Backing up", s.files.len())?;
            let item = match item {
                Ok(it) => it,
                Err(e) => {
                    s.skipped.push(e.to_string());
                    continue;
                }
            };
            let p = item.path();
            if item.file_type().is_dir() {
                s.dirs.push(p.strip_prefix(&root).unwrap().into());
                continue;
            }
            let mut entry = capture(&repo, &root, p, task, &mut stored)?;
            if entry.is_none() {
                entry = capture(&repo, &root, p, task, &mut stored)?;
            }
            if let Some(e) = entry {
                s.files.push(e)
            } else {
                s.skipped
                    .push(format!("Changed or unreadable · {}", p.display()))
            }
        }
        let result = json!({"id":s.id,"files":s.files.len(),"bytes":s.files.iter().map(|e|e.size).sum::<u64>(),"stored":stored,"skipped":s.skipped});
        let path = snapshots.join(format!("{}.json", s.id));
        let signed = Signed {
            signature: hex(&key.sign(&message(&s)?).to_bytes()),
            snapshot: s,
        };
        task.check()?;
        atomic(&path, &serde_json::to_vec(&signed)?)?;
        return Ok(result);
    }
    let mut ids = vec![];
    let mut issues = vec![];
    let mut checked = 0;
    for item in fs::read_dir(&snapshots)? {
        task.check()?;
        let p = item?.path();
        if p.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let id = p.file_stem().unwrap().to_string_lossy().to_string();
        if q.action == "restore" && q.id.as_ref() != Some(&id) {
            continue;
        }
        let read = || -> Result<Snapshot> {
            let signed: Signed = serde_json::from_slice(&fs::read(checked_path(
                &snapshots,
                Path::new(p.file_name().unwrap()),
            )?)?)?;
            let s = signed.snapshot;
            if s.id != id
                || key
                    .verifying_key()
                    .verify_strict(
                        &message(&s)?,
                        &Signature::from_bytes(&decode(&signed.signature)?),
                    )
                    .is_err()
            {
                return Err(Error::msg("Invalid snapshot signature"));
            }
            Ok(s)
        };
        let s = match read() {
            Ok(s) => s,
            Err(e) => {
                issues.push(format!("{id} · {e}"));
                continue;
            }
        };
        let selected = util::eq_path(&util::norm(&s.root), &folder.path);
        if selected {
            ids.push(id.clone())
        }
        if q.action == "list" {
            continue;
        }
        use rayon::prelude::*;
        for batch in s.files.chunks(10) {
            task.progress("Verifying", checked)?;
            let problems: Vec<_> = batch
                .par_iter()
                .filter_map(|entry| {
                    stream(&repo, entry, std::io::sink(), task)
                        .err()
                        .map(|e| format!("{id} · {} · {e}", entry.path.display()))
                })
                .collect();
            issues.extend(problems);
            checked += batch.len();
        }
        if q.action == "restore" && selected && issues.is_empty() {
            task.check()?;
            let target = Path::new(&folder.path);
            if !target.try_exists()? {
                // Recreate only the signed root, below its original ordinary parent.
                let parent = target
                    .parent()
                    .ok_or_else(|| Error::msg("Source parent unavailable"))?;
                if Some(parent.canonicalize()?.as_path()) != s.root.parent()
                    || !parent
                        .ancestors()
                        .all(|p| fs::symlink_metadata(p).is_ok_and(|m| ordinary(&m)))
                {
                    return Err(Error::msg("Source parent changed"));
                }
                fs::create_dir(target)?;
            }
            if validate_root(state, target)? != s.root {
                return Err(Error::msg("Source folder changed"));
            }
            restore(&repo, &s, q.overwrite, task)?;
            return Ok(json!({"files":s.files.len(),"skipped":s.skipped}));
        }
    }
    task.check()?;
    if q.action == "restore" {
        return Err(Error::msg(
            issues
                .first()
                .cloned()
                .unwrap_or("Snapshot unavailable for this folder".into()),
        ));
    }
    ids.sort_unstable_by(|a, b| b.cmp(a));
    Ok(json!({"ids":ids,"issues":issues,"checked":checked}))
}

#[test]
fn round_trip() {
    let d = tempfile::tempdir().unwrap();
    let state = crate::integration::fixture(d.path());
    let task = Task::new(&state, None).unwrap();
    let repo = d.path().join("repo");
    fs::create_dir(&repo).unwrap();
    let file = d.path().join("source").join("notes 你好.txt");
    let bytes = vec![7; 2_000_000];
    fs::write(&file, &bytes).unwrap();
    let mut q = Request {
        repo: repo.clone(),
        folder: 1,
        action: "create".into(),
        id: None,
        respect: false,
        overwrite: false,
    };
    let first = run(&state, &task, &q).unwrap();
    state
        .cancel
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    assert!(run(&state, &task, &q).is_err());
    assert_eq!(fs::read_dir(repo.join("snapshots")).unwrap().count(), 1);
    drop(task);
    let task = Task::new(&state, None).unwrap();
    assert_eq!(first["files"], 1);
    std::thread::sleep(std::time::Duration::from_millis(10));
    assert_eq!(run(&state, &task, &q).unwrap()["stored"], 0);
    fs::remove_file(&file).unwrap();
    fs::remove_dir(file.parent().unwrap()).unwrap();
    q.action = "restore".into();
    q.id = Some(first["id"].as_str().unwrap().into());
    run(&state, &task, &q).unwrap();
    assert_eq!(fs::read(&file).unwrap(), bytes);
    assert!(run(&state, &task, &q).is_err());
    let chunk = WalkDir::new(repo.join("chunks"))
        .into_iter()
        .flatten()
        .find(|e| e.file_type().is_file())
        .unwrap()
        .into_path();
    fs::write(&chunk, b"bad").unwrap();
    q.overwrite = true;
    assert!(run(&state, &task, &q).is_err());
    assert_eq!(fs::read(&file).unwrap(), bytes);
    fs::remove_file(chunk).unwrap();
    q.action = "verify".into();
    assert!(!run(&state, &task, &q).unwrap()["issues"]
        .as_array()
        .unwrap()
        .is_empty());
}
