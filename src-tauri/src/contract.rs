use std::collections::HashSet;
use std::fs;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use rusqlite::{params, Connection, OptionalExtension};
use tauri::{AppHandle, Emitter};

use crate::db;
use crate::error::Result;
use crate::models::{ChangeKind, Folder, RuleSpec};
use crate::rules::Facts;
use crate::state::{AppState, Config, Shared};
use crate::util;

/// What a batch of contract work changed: newly opened violations and whether anything moved.
#[derive(Default, Debug)]
pub struct Delta {
    pub new_ids: Vec<i64>,
    pub changed: bool,
}

impl Delta {
    fn merge(&mut self, other: Delta) {
        self.changed |= other.changed;
        self.new_ids.extend(other.new_ids);
    }
}

pub struct IndexEntry {
    pub path: String,
    pub size: u64,
    pub mtime: i64,
    pub created: i64,
    pub hash: Option<String>,
}

use crate::catalog::upsert_index;
/// The oldest other file in the folder with the same content, which makes `entry` the duplicate.
fn original_of(conn: &Connection, folder_id: i64, entry: &IndexEntry) -> Result<Option<String>> {
    let Some(hash) = entry.hash.as_deref().filter(|_| entry.size > 0) else {
        return Ok(None);
    };
    Ok(conn
        .query_row(
            "SELECT path FROM files
             WHERE is_dir=0 AND folder_id = ?1 AND hash = ?2 AND path <> ?3
               AND (created < ?4 OR (created = ?4 AND path < ?3))
             ORDER BY created, path LIMIT 1",
            params![folder_id, hash, entry.path, entry.created],
            |r| r.get(0),
        )
        .optional()?)
}

/// Checks one indexed file against every applicable rule and reconciles its open violations.
fn evaluate(conn: &Connection, cfg: &Config, folder: &Folder, entry: &IndexEntry) -> Result<Delta> {
    let file_name = util::file_name(&entry.path);
    let facts = Facts {
        file_name,
        size: entry.size,
        depth: cfg.depth(folder, &entry.path),
    };
    let mut findings = Vec::new();
    for compiled in cfg
        .rules
        .iter()
        .filter(|r| r.rule.target == "file" && r.applies(folder.id, file_name))
    {
        let message = if compiled.rule.spec == RuleSpec::NoDuplicates {
            original_of(conn, folder.id, entry)?
                .map(|original| format!("Duplicate of {}", util::file_name(&original)))
        } else {
            compiled.contextual(&facts, &entry.path, entry.mtime)
        };
        if let Some(message) = message {
            findings.push((compiled.rule.id, message, compiled.rule.severity.clone()));
        }
    }
    sync_violations(conn, folder.id, &entry.path, findings)
}

fn folder_checks(c: &Connection, cfg: &Config) -> Result<Delta> {
    crate::catalog::rollup(c)?;
    let mut delta = Delta::default();
    for w in cfg.folders.iter().filter(|w| w.folder.enabled) {
        let f = &w.folder;
        let rules: Vec<_> = cfg
            .rules
            .iter()
            .filter(|r| {
                r.rule.target == "folder"
                    && r.rule.enabled
                    && r.rule.folder_id.is_none_or(|id| id == f.id)
            })
            .collect();
        if rules.is_empty() && !c.prepare("SELECT 1 FROM violations v JOIN rules r ON r.id=v.rule_id WHERE v.folder_id=? AND r.target='folder' AND v.resolved_at IS NULL")?.exists([f.id])?{continue}
        let mut stmt=c.prepare("SELECT p,coalesce(bytes,0),coalesce(count,0) FROM (SELECT path p FROM files WHERE folder_id=?1 AND is_dir UNION SELECT ?2) LEFT JOIN dir_totals ON dir_totals.path=p")?;
        let rows = stmt.query_map(params![f.id, f.path], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, u64>(1)?,
                r.get::<_, u64>(2)?,
            ))
        })?;
        for row in rows {
            let (path, size, n) = row?;
            let root = util::eq_path(&path, &f.path);
            let file_name = util::file_name(&path);
            let mut findings = vec![];
            for rule in rules.iter().filter(|r| r.applies(f.id, file_name)) {
                use RuleSpec::*;
                let message = match &rule.rule.spec {
                    RequiredPaths { paths } | ForbiddenPaths { paths } if root => {
                        let required = matches!(rule.rule.spec, RequiredPaths { .. });
                        let mut bad = vec![];
                        for p in paths {
                            if c.prepare("SELECT 1 FROM files WHERE folder_id=? AND path=?")?
                                .exists(params![
                                    f.id,
                                    util::norm(&std::path::Path::new(&path).join(p))
                                ])?
                                != required
                            {
                                bad.push(p.as_str());
                            }
                        }
                        (!bad.is_empty()).then(|| {
                            format!(
                                "{} {}",
                                if required { "Missing" } else { "Forbidden" },
                                bad.join(", ")
                            )
                        })
                    }
                    MaxFiles { count } if root && n > *count => {
                        Some(format!("{n} files exceed limit {count}"))
                    }
                    MinFiles { count } if root && n < *count => {
                        Some(format!("{n} files below minimum {count}"))
                    }
                    MaxTotalSize { bytes } if root && size > *bytes => {
                        Some(format!("{size} bytes exceed limit {bytes}"))
                    }
                    NoEmptyFolders if n == 0 => Some("Folder contains no files".into()),
                    _ if !root => rule.contextual(
                        &Facts {
                            file_name,
                            size,
                            depth: 0,
                        },
                        &path,
                        0,
                    ),
                    _ => None,
                };
                if let Some(msg) = message {
                    findings.push((rule.rule.id, msg, rule.rule.severity.clone()))
                }
            }
            delta.merge(sync_violations(c, f.id, &path, findings)?);
        }
    }
    Ok(delta)
}

fn sync_violations(
    conn: &Connection,
    folder_id: i64,
    path: &str,
    findings: Vec<(i64, String, String)>,
) -> Result<Delta> {
    let mut delta = Delta::default();
    let open: Vec<(i64, i64, String, String)> = {
        let mut stmt = conn.prepare_cached(
            "SELECT id, rule_id, message, severity FROM violations WHERE path = ?1 AND resolved_at IS NULL",
        )?;
        let rows = stmt.query_map([path], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let now = util::now_ms();
    for (id, rule_id, _, _) in &open {
        if !findings.iter().any(|(found, _, _)| found == rule_id) {
            conn.execute(
                "UPDATE violations SET resolved_at = ?1 WHERE id = ?2",
                params![now, id],
            )?;
            delta.changed = true;
        }
    }
    for (rule_id, message, severity) in findings {
        match open
            .iter()
            .find(|(_, open_rule, _, _)| *open_rule == rule_id)
        {
            Some((id, _, old_message, old_severity)) => {
                if *old_message != message || *old_severity != severity {
                    conn.execute(
                        "UPDATE violations SET message = ?1, severity = ?2 WHERE id = ?3",
                        params![message, severity, id],
                    )?;
                    delta.changed = true;
                }
            }
            None => {
                conn.execute(
                    "INSERT INTO violations(folder_id, rule_id, path, message, severity, detected_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![folder_id, rule_id, path, message, severity, now],
                )?;
                delta.new_ids.push(conn.last_insert_rowid());
                delta.changed = true;
            }
        }
    }
    Ok(delta)
}

/// Re-evaluates the files sharing `hash`, since which copy counts as the duplicate may have changed.
fn recheck_hash(
    conn: &Connection,
    cfg: &Config,
    folder_id: i64,
    hash: &str,
    except: Option<&str>,
) -> Result<Delta> {
    let mut delta = Delta::default();
    let Some(folder) = cfg.folder_by_id(folder_id) else {
        return Ok(delta);
    };
    let entries: Vec<IndexEntry> = {
        let mut stmt = conn.prepare_cached(
            "SELECT path, size, mtime, created, hash FROM files
             WHERE is_dir=0 AND folder_id = ?1 AND hash = ?2",
        )?;
        let rows = stmt.query_map(params![folder_id, hash], |r| {
            Ok(IndexEntry {
                path: r.get(0)?,
                size: r.get::<_, i64>(1)? as u64,
                mtime: r.get(2)?,
                created: r.get(3)?,
                hash: r.get(4)?,
            })
        })?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for entry in entries {
        if except.map_or(true, |skip| !util::eq_path(skip, &entry.path)) {
            delta.merge(evaluate(conn, cfg, folder, &entry)?);
        }
    }
    Ok(delta)
}

/// Indexes and validates a single file, then re-checks files whose duplicate status it affects.
pub fn check_file(
    conn: &Connection,
    cfg: &Config,
    folder: &Folder,
    entry: &IndexEntry,
) -> Result<Delta> {
    let previous = upsert_index(conn, folder.id, entry, false)?;
    let mut delta = evaluate(conn, cfg, folder, entry)?;
    if previous != entry.hash {
        for hash in [previous.as_deref(), entry.hash.as_deref()]
            .into_iter()
            .flatten()
        {
            delta.merge(recheck_hash(conn, cfg, folder.id, hash, Some(&entry.path))?);
        }
    }
    Ok(delta)
}

/// Forgets a file, or a directory and everything below it, resolving its open violations.
pub fn remove_path(conn: &Connection, cfg: &Config, path: &str) -> Result<Delta> {
    // Children sort strictly between `path\` and `path]` (']' follows '\' in ASCII).
    let (low, high) = (format!("{path}\\"), format!("{path}]"));
    let range = "(path = ?1 OR (path > ?2 AND path < ?3))";
    let hashes: Vec<(i64, String)> = {
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT DISTINCT folder_id, hash FROM files
             WHERE {range} AND hash IS NOT NULL"
        ))?;
        let rows = stmt.query_map(params![path, low, high], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    conn.execute(
        &format!("DELETE FROM files WHERE {range}"),
        params![path, low, high],
    )?;
    let resolved = conn.execute(
        &format!("UPDATE violations SET resolved_at = ?4 WHERE resolved_at IS NULL AND {range}"),
        params![path, low, high, util::now_ms()],
    )?;
    let mut delta = Delta {
        new_ids: Vec::new(),
        changed: resolved > 0,
    };
    for (folder_id, hash) in hashes {
        delta.merge(recheck_hash(conn, cfg, folder_id, &hash, None)?);
    }
    Ok(delta)
}

/// Details of a change the engine has already inspected on disk.
pub struct Observed<'a> {
    pub kind: ChangeKind,
    pub path: &'a str,
    pub old_path: Option<&'a str>,
    pub is_dir: bool,
    /// Present when the path currently exists as a regular file.
    pub file: Option<IndexEntry>,
}

/// Applies one live filesystem change to the index and the violation list.
#[cfg(test)]
pub fn apply_change(state: &AppState, cfg: &Config, change: Observed) -> Result<Delta> {
    let mut delta = apply_pending(state, cfg, change)?;
    delta.merge(finish_batch(state, cfg)?);
    Ok(delta)
}
pub fn finish_batch(state: &AppState, cfg: &Config) -> Result<Delta> {
    let mut c = state.db();
    let tx = c.transaction()?;
    let delta = folder_checks(&tx, cfg)?;
    tx.commit()?;
    Ok(delta)
}
pub fn apply_pending(state: &AppState, cfg: &Config, change: Observed) -> Result<Delta> {
    let mut delta = Delta::default();
    let mut rescan: Option<&Folder> = None;
    {
        let mut conn = state.db();
        let tx = conn.transaction()?;
        if let Some(old) = change.old_path {
            delta.merge(remove_path(&tx, cfg, old)?);
        }
        if change.kind == ChangeKind::Deleted {
            delta.merge(remove_path(&tx, cfg, change.path)?);
        } else if let Some(folder) = cfg.tracked_folder(change.path) {
            if change.is_dir {
                // The watcher may report a populated directory without reporting its children.
                rescan = Some(folder);
            } else if let Some(entry) = &change.file {
                delta.merge(check_file(&tx, cfg, folder, entry)?);
            }
        }

        tx.commit()?;
    }
    if let Some(folder) = rescan {
        delta.merge(scan_tree(state, cfg, folder, change.path, false)?);
    }
    Ok(delta)
}

/// Walks `start` (the folder root or a directory inside it), refreshes the index and validates
/// every file. With `prune`, entries for files that no longer exist are dropped.
pub fn scan_tree(
    state: &AppState,
    cfg: &Config,
    folder: &Folder,
    start: &str,
    prune: bool,
) -> Result<Delta> {
    let mut delta = Delta::default();
    let is_root = util::eq_path(start, &folder.path);
    let generation = state.cancel.load(Ordering::Relaxed);
    let (entries, dirs) = crate::catalog::walk(state, cfg, folder, start, is_root)?;
    let mut conn = state.db();
    let tx = conn.transaction()?;
    // Index everything first so duplicate detection sees the whole folder, then validate.
    let mut affected_hashes = HashSet::new();
    for chunk in dirs.chunks(256) {
        if state.cancel.load(Ordering::Relaxed) != generation {
            return Err(crate::error::Error::msg("Scan cancelled"));
        }
        for dir in chunk {
            upsert_index(&tx, folder.id, dir, true)?;
        }
    }
    for batch in entries.chunks(256) {
        if state.cancel.load(Ordering::Relaxed) != generation {
            return Err(crate::error::Error::msg("Scan cancelled"));
        }
        for entry in batch {
            let previous = upsert_index(&tx, folder.id, entry, false)?;
            if !prune && previous != entry.hash {
                affected_hashes.extend([previous, entry.hash.clone()].into_iter().flatten());
            }
        }
    }
    if prune {
        let seen: HashSet<String> = entries
            .iter()
            .chain(&dirs)
            .map(|e| e.path.to_lowercase())
            .collect();
        let indexed: Vec<String> = {
            let mut stmt = tx.prepare("SELECT path FROM files WHERE folder_id = ?1")?;
            let rows = stmt.query_map([folder.id], |r| r.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for stale in indexed.iter().filter(|p| !seen.contains(&p.to_lowercase())) {
            tx.execute("DELETE FROM files WHERE path = ?1", [stale])?;
        }
        let resolved = tx.execute(
            "UPDATE violations SET resolved_at = ?1
             WHERE folder_id = ?2 AND resolved_at IS NULL
               AND path <> (SELECT path FROM folders WHERE id=?2) AND path NOT IN (SELECT path FROM files WHERE folder_id = ?2)",
            params![util::now_ms(), folder.id],
        )?;
        delta.changed |= resolved > 0;
    }
    for entry in &entries {
        delta.merge(evaluate(&tx, cfg, folder, entry)?);
    }
    for hash in affected_hashes {
        delta.merge(recheck_hash(&tx, cfg, folder.id, &hash, None)?);
    }
    tx.execute("INSERT OR IGNORE INTO dirty VALUES(?)", [&folder.path])?;
    delta.merge(folder_checks(&tx, cfg)?);
    tx.commit()?;
    Ok(delta)
}

/// Full scan of one watched folder, reporting progress and results to the UI.
pub fn scan_folder(app: &AppHandle, state: &Shared, folder_id: i64) -> Result<()> {
    let _work = state.lock_contract();
    let cfg = state.config();
    let Some(folder) = cfg.folder_by_id(folder_id) else {
        return Ok(());
    };
    if !folder.enabled {
        return Ok(());
    }
    if !fs::metadata(&folder.path)
        .map(|m| m.is_dir())
        .unwrap_or(false)
    {
        return Err(crate::error::Error::msg(format!(
            "Folder unavailable: {}",
            folder.path
        )));
    }
    state.scanning.fetch_add(1, Ordering::SeqCst);
    let _ = app.emit("scan-state", true);
    let _ = app.emit("scan-folder", &folder.path);
    let result = scan_tree(state, &cfg, folder, &folder.path, true);
    let remaining = state.scanning.fetch_sub(1, Ordering::SeqCst) - 1;
    let _ = app.emit("scan-state", remaining > 0);
    let delta = result.map_err(|err| {
        crate::error::Error::msg(format!("Could not scan {}: {err}", folder.path))
    })?;
    announce(app, state, &delta, Some(folder));
    Ok(())
}

pub fn scan_all(app: &AppHandle, state: &Shared) -> Result<()> {
    let ids: Vec<i64> = state
        .config()
        .folders
        .iter()
        .filter(|w| w.folder.enabled)
        .map(|w| w.folder.id)
        .collect();
    let generation = state.cancel.load(Ordering::Relaxed);
    let errors: Vec<String> = ids
        .into_iter()
        .take_while(|_| state.cancel.load(Ordering::Relaxed) == generation)
        .filter_map(|id| scan_folder(app, state, id).err().map(|err| err.to_string()))
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(crate::error::Error::msg(errors.join("\n")))
    }
}

pub fn scan_in_background(app: AppHandle, state: Shared) {
    tauri::async_runtime::spawn_blocking(move || {
        if let Err(err) = scan_all(&app, &state) {
            let _ = app.emit("scan-error", err.to_string());
            eprintln!("{err}");
        }
    });
}

/// Tells the UI what changed and raises an in-app alert for new violations.
pub fn announce(app: &AppHandle, state: &AppState, delta: &Delta, scanned: Option<&Folder>) {
    if !delta.changed {
        return;
    }
    let _ = app.emit("violations-changed", delta.new_ids.len());
    if delta.new_ids.is_empty() || !state.config().settings.notifications {
        return;
    }
    if scanned.is_none() {
        // Live changes can arrive in bursts; one toast every few seconds is enough.
        let mut last = state.last_toast.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|at| at.elapsed() < Duration::from_secs(3)) {
            return;
        }
        *last = Some(Instant::now());
    }
    let (title, body) = match (delta.new_ids.as_slice(), scanned) {
        ([id], None) => match db::get_violation(&state.db(), *id) {
            Ok(Some(v)) => (
                format!("Contract violation: {}", v.rule_name),
                format!("{}\n{}", v.file_name, v.message),
            ),
            _ => return,
        },
        (ids, Some(folder)) => (
            "Folder scan found violations".to_string(),
            format!("{} new in {}", ids.len(), folder.path),
        ),
        (ids, None) => (
            "Contract violations".to_string(),
            format!("{} files broke a folder rule", ids.len()),
        ),
    };
    let _ = app.emit("violation-alert", Alert { title, body });
}

/// Payload for the in-app alert the window shows when a rule is broken.
#[derive(Clone, serde::Serialize)]
struct Alert {
    title: String,
    body: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{FsChange, MatchMode};

    #[test]
    fn live_directory_arrival_validates_files_already_inside() {
        let dir = tempfile::tempdir().unwrap();
        let arrived = dir.path().join("arrived");
        fs::create_dir(&arrived).unwrap();
        fs::write(arrived.join("bad name.txt"), b"content").unwrap();

        let conn = db::memory();
        setup(&conn, &util::norm(dir.path()), &[no_spaces()]);
        let (tx, _) = tokio::sync::mpsc::unbounded_channel();
        let state = AppState::new(conn, tx, dir.path().to_path_buf()).unwrap();
        let cfg = state.config();
        apply_change(
            &state,
            &cfg,
            Observed {
                kind: ChangeKind::Created,
                path: &util::norm(&arrived),
                old_path: None,
                is_dir: true,
                file: None,
            },
        )
        .unwrap();
        let indexed: String = state
            .db()
            .query_row("SELECT path FROM files WHERE is_dir=0", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(indexed, util::norm(&arrived.join("bad name.txt")));
        assert_eq!(open_paths(&state.db()), [indexed]);
    }

    fn setup(conn: &Connection, root: &str, specs: &[RuleSpec]) {
        conn.execute(
            "INSERT INTO folders(id, path, created_at) VALUES (1, ?1, 0)",
            [root],
        )
        .unwrap();
        for (i, spec) in specs.iter().enumerate() {
            conn.execute(
                "INSERT INTO rules(id, name, spec, created_at) VALUES (?1, ?2, ?3, 0)",
                params![
                    i as i64 + 1,
                    format!("rule {i}"),
                    serde_json::to_string(spec).unwrap()
                ],
            )
            .unwrap();
        }
    }

    fn entry(path: &str, size: u64, created: i64, hash: Option<&str>) -> IndexEntry {
        IndexEntry {
            path: path.into(),
            size,
            mtime: created,
            created,
            hash: hash.map(str::to_string),
        }
    }

    fn open_paths(conn: &Connection) -> Vec<String> {
        let mut stmt = conn
            .prepare("SELECT path FROM violations WHERE resolved_at IS NULL ORDER BY path")
            .unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.map(|r| r.unwrap()).collect()
    }

    fn no_spaces() -> RuleSpec {
        RuleSpec::FilenamePattern {
            pattern: r"\s".into(),
            mode: MatchMode::MustNot,
        }
    }

    #[test]
    fn violation_opens_once_and_resolves_when_the_file_is_fixed() {
        let conn = db::memory();
        setup(&conn, r"D:\w", &[no_spaces(), RuleSpec::NotEmpty]);
        let cfg = Config::load(&conn).unwrap();
        let folder = cfg.folder_by_id(1).unwrap();

        let first =
            check_file(&conn, &cfg, folder, &entry(r"D:\w\my file.txt", 0, 1, None)).unwrap();
        assert_eq!(first.new_ids.len(), 2);
        let again =
            check_file(&conn, &cfg, folder, &entry(r"D:\w\my file.txt", 0, 1, None)).unwrap();
        assert!(again.new_ids.is_empty() && !again.changed);

        let fixed =
            check_file(&conn, &cfg, folder, &entry(r"D:\w\my file.txt", 5, 1, None)).unwrap();
        assert!(fixed.changed && fixed.new_ids.is_empty());
        let open: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM violations WHERE resolved_at IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(open, 1);
    }

    #[test]
    fn newer_copy_is_the_duplicate_until_the_original_goes_away() {
        let conn = db::memory();
        setup(&conn, r"D:\w", &[RuleSpec::NoDuplicates]);
        let cfg = Config::load(&conn).unwrap();
        let folder = cfg.folder_by_id(1).unwrap();

        // The copy is indexed first to prove the outcome does not depend on arrival order.
        check_file(
            &conn,
            &cfg,
            folder,
            &entry(r"D:\w\copy.bin", 9, 200, Some("h")),
        )
        .unwrap();
        check_file(
            &conn,
            &cfg,
            folder,
            &entry(r"D:\w\original.bin", 9, 100, Some("h")),
        )
        .unwrap();
        assert_eq!(open_paths(&conn), [r"D:\w\copy.bin"]);

        let delta = remove_path(&conn, &cfg, r"D:\w\original.bin").unwrap();
        assert!(delta.changed);
        assert!(open_paths(&conn).is_empty());
    }

    #[test]
    fn empty_files_are_not_reported_as_duplicates() {
        let conn = db::memory();
        setup(&conn, r"D:\w", &[RuleSpec::NoDuplicates]);
        let cfg = Config::load(&conn).unwrap();
        let folder = cfg.folder_by_id(1).unwrap();
        check_file(&conn, &cfg, folder, &entry(r"D:\w\a", 0, 1, Some("e"))).unwrap();
        check_file(&conn, &cfg, folder, &entry(r"D:\w\b", 0, 2, Some("e"))).unwrap();
        assert!(open_paths(&conn).is_empty());
    }

    #[test]
    fn removing_a_directory_resolves_only_its_own_subtree() {
        let conn = db::memory();
        setup(&conn, r"D:\w", &[no_spaces()]);
        let cfg = Config::load(&conn).unwrap();
        let folder = cfg.folder_by_id(1).unwrap();
        for path in [
            r"D:\w\sub\a b.txt",
            r"D:\w\sub\deep\c d.txt",
            r"D:\w\sub2\e f.txt",
            r"D:\w\sub x.txt",
        ] {
            check_file(&conn, &cfg, folder, &entry(path, 1, 1, None)).unwrap();
        }
        remove_path(&conn, &cfg, r"D:\w\SUB").unwrap();
        assert_eq!(open_paths(&conn), [r"D:\w\sub x.txt", r"D:\w\sub2\e f.txt"]);
    }

    #[test]
    fn scan_finds_violations_skips_ignored_files_and_prunes_deleted_ones() {
        let dir = tempfile::tempdir().unwrap();
        let root = util::norm(dir.path());
        fs::create_dir_all(dir.path().join("sub")).unwrap();
        fs::write(dir.path().join("good.txt"), b"one").unwrap();
        fs::write(dir.path().join("bad name.txt"), b"two").unwrap();
        fs::write(dir.path().join("sub").join("dupe.txt"), b"one").unwrap();
        fs::write(dir.path().join("bad temp.tmp"), b"x").unwrap();

        let conn = db::memory();
        setup(&conn, &root, &[no_spaces(), RuleSpec::NoDuplicates]);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<FsChange>();
        let state = AppState::new(conn, tx, dir.path().to_path_buf()).unwrap();
        let cfg = state.config();
        let folder = cfg.folder_by_id(1).unwrap();

        let delta = scan_tree(&state, &cfg, folder, &root, true).unwrap();
        assert_eq!(delta.new_ids.len(), 2);
        let open = open_paths(&state.db());
        assert_eq!(open.len(), 2);
        assert!(open.iter().any(|p| p.ends_with("bad name.txt")));
        assert!(open
            .iter()
            .any(|p| p.ends_with("dupe.txt") || p.ends_with("good.txt")));

        fs::remove_file(dir.path().join("bad name.txt")).unwrap();
        fs::remove_file(dir.path().join("sub").join("dupe.txt")).unwrap();
        let rescan = scan_tree(&state, &cfg, folder, &root, true).unwrap();
        assert!(rescan.changed && rescan.new_ids.is_empty());
        assert!(open_paths(&state.db()).is_empty());
    }
}
