use crate::{
    contract::IndexEntry,
    error::{Error, Result},
    models::Folder,
    state::{AppState, Config, Shared},
    util,
};
use rusqlite::{params, Connection, OptionalExtension};
use std::sync::atomic::Ordering;
use walkdir::WalkDir;

fn attributes(path: &str) -> u32 {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        return std::fs::symlink_metadata(path)
            .map(|m| m.file_attributes())
            .unwrap_or_default();
    }
    #[cfg(not(windows))]
    {
        0
    }
}
/// Stores the entry and returns the content hash it replaced, if any.
pub fn upsert_index(
    conn: &Connection,
    folder_id: i64,
    entry: &IndexEntry,
    dir: bool,
) -> Result<Option<String>> {
    let previous: Option<Option<String>> = conn
        .prepare_cached("SELECT hash FROM files WHERE path = ?1")?
        .query_row([&entry.path], |r| r.get(0))
        .optional()?;
    conn.prepare_cached(
        "INSERT INTO files(path, folder_id, size, mtime, created, hash,parent_path,name,extension,is_dir,attributes,indexed_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6,?7,?8,?9,?10,?11,?12)
         ON CONFLICT(path) DO UPDATE SET path=excluded.path,name=excluded.name,parent_path=excluded.parent_path,extension=excluded.extension,is_dir=excluded.is_dir,attributes=excluded.attributes,indexed_at=excluded.indexed_at,folder_id = excluded.folder_id, size = excluded.size,
             mtime = excluded.mtime, created = excluded.created, hash = coalesce(excluded.hash,case when files.size=excluded.size and files.mtime=excluded.mtime and files.is_dir=excluded.is_dir then files.hash end)")?.execute(
        params![
            entry.path,
            folder_id,
            entry.size as i64,
            entry.mtime,
            entry.created,
            entry.hash,util::parent(&entry.path),util::file_name(&entry.path),(!dir).then(||util::extension(util::file_name(&entry.path))).flatten(),dir,attributes(&entry.path),util::now_ms()
        ],
    )?;
    Ok(previous.flatten())
}

pub fn walk(
    state: &AppState,
    cfg: &Config,
    folder: &Folder,
    start: &str,
    is_root: bool,
) -> Result<(Vec<IndexEntry>, Vec<IndexEntry>)> {
    let generation = state.cancel.load(Ordering::Relaxed);
    let need_hash = cfg.needs_hash(folder.id);
    let max_hash = cfg.max_hash_bytes();
    let mut entries = Vec::new();
    let walker = WalkDir::new(start)
        .follow_root_links(false)
        .min_depth(is_root as usize)
        .max_depth(if folder.recursive {
            usize::MAX
        } else {
            is_root as usize
        })
        .into_iter()
        .filter_entry(|e| {
            (e.depth() == 0 || !cfg.is_ignored_name(&e.file_name().to_string_lossy()))
                && !e.metadata().is_ok_and(|m| !crate::safety::ordinary(&m))
        });
    let mut dirs = Vec::new();
    for item in walker {
        if state.cancel.load(Ordering::Relaxed) != generation {
            return Err(Error::msg("Scan cancelled"));
        }
        let item = item.map_err(|err| crate::error::Error::msg(err.to_string()))?;
        if !item.file_type().is_file() && !item.file_type().is_dir() {
            continue;
        }
        let meta = item
            .metadata()
            .map_err(|err| crate::error::Error::msg(err.to_string()))?;
        let path = util::norm(item.path());
        let (mtime, created) = util::times(&meta);
        let size = meta.len();
        if !crate::safety::ordinary(&meta) {
            continue;
        }
        if meta.is_dir() {
            dirs.push(IndexEntry {
                path,
                size: 0,
                mtime,
                created,
                hash: None,
            });
            continue;
        }
        let known: Option<(i64, i64, Option<String>)> = if need_hash {
            state
                .reader()
                .query_row(
                    "SELECT size, mtime, hash FROM files WHERE path = ?1",
                    [&path],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?
        } else {
            None
        };
        let hash = if need_hash && size > 0 && size <= max_hash {
            match known {
                Some((s, m, Some(hash))) if s == size as i64 && m == mtime => Some(hash),
                _ => util::hash_file(&path).ok(),
            }
        } else {
            None
        };
        entries.push(IndexEntry {
            path,
            size,
            mtime,
            created,
            hash,
        });
    }

    Ok((entries, dirs))
}

pub fn rollup(c: &Connection) -> Result<()> {
    let mut paths = c
        .prepare("SELECT path FROM dirty WHERE path IS NOT NULL")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<std::collections::HashSet<_>>>()?;
    c.execute("DELETE FROM dirty", [])?;
    for p in paths.clone() {
        for a in std::path::Path::new(&p).ancestors().skip(1) {
            paths.insert(util::norm(a));
        }
    }
    let mut paths: Vec<_> = paths.into_iter().collect();
    paths.sort_by_key(|p| std::cmp::Reverse(p.len()));
    for p in paths {
        c.prepare_cached("DELETE FROM dir_totals WHERE path=?")?
            .execute([&p])?;
        c.prepare_cached("INSERT INTO dir_totals SELECT ?1,coalesce(sum(case when f.is_dir then d.bytes else f.size end),0),coalesce(sum(case when f.is_dir then d.count else 1 end),0)
 FROM files f LEFT JOIN dir_totals d ON d.path=f.path WHERE f.parent_path=?1
 HAVING EXISTS(SELECT 1 FROM files WHERE path=?1 AND is_dir) OR EXISTS(SELECT 1 FROM folders WHERE path=?1)")?.execute([p])?;
    }
    Ok(())
}

#[tauri::command]
pub fn cancel_task(state: tauri::State<Shared>) {
    state.cancel.fetch_add(1, Ordering::Relaxed);
}

#[derive(serde::Deserialize)]
pub struct Query {
    pub folder: Option<i64>,
    pub parent: Option<String>,
    pub path: Option<String>,
    pub name: Option<String>,
    pub ext: Option<String>,
    pub min: Option<i64>,
    pub max: Option<i64>,
    pub since: Option<i64>,
    pub until: Option<i64>,
    pub offset: usize,
    pub count: bool,
}

#[tauri::command(async)]
pub fn search_files(
    state: tauri::State<'_, Shared>,
    query: Query,
) -> Result<Vec<serde_json::Value>> {
    search(&state.reader(), query)
}
fn search(c: &Connection, q: Query) -> Result<Vec<serde_json::Value>> {
    let mut extra = "";
    let mut term = None;
    for (field, text) in [("name", &q.name), ("path", &q.path)] {
        if let Some(t) = text.as_ref().filter(|t| t.chars().count() >= 3) {
            if c.prepare("SELECT 1 FROM sqlite_master WHERE name='files_fts'")?
                .exists([])?
            {
                extra = " AND f.rowid IN (SELECT rowid FROM files_fts WHERE files_fts MATCH ?11)";
                term = Some(format!("{field} : \"{}\"", t.replace('"', "\"\"")));
            }
            break;
        }
    }
    let order = if q.parent.is_none() {
        "f.name,f.path"
    } else if q.count {
        "n DESC,f.name"
    } else {
        "b DESC,f.name"
    };
    let sql=format!("SELECT f.folder_id,f.path,f.parent_path,f.name,f.extension,f.is_dir,coalesce(d.bytes,f.size) b,coalesce(d.count,1) n,f.mtime
 FROM files f JOIN folders w ON w.id=f.folder_id LEFT JOIN dir_totals d ON d.path=f.path
 WHERE w.enabled AND (?1 IS NULL OR f.folder_id=?1) AND (?2 IS NULL OR f.parent_path=?2)
 AND instr(lower(f.path),lower(coalesce(?3,''))) AND instr(lower(f.name),lower(coalesce(?4,'')))
 AND (?5 IS NULL OR f.extension=?5) AND b>=coalesce(?6,0) AND (?7 IS NULL OR b<=?7)
 AND (?8 IS NULL OR f.mtime>=?8) AND (?9 IS NULL OR f.mtime<?9) AND (?11 IS NULL OR 1) {extra} ORDER BY {order} LIMIT ?12 OFFSET ?10");
    let mut stmt = c.prepare(&sql)?;
    let limit = if q.parent.is_some() { 201 } else { 51 };
    let rows=stmt.query_map(params![q.folder,q.parent,q.path,q.name,q.ext,q.min,q.max,q.since,q.until,q.offset,term,limit],|r|Ok(serde_json::json!({"folder":r.get::<_,i64>(0)?,"path":r.get::<_,String>(1)?,"parent":r.get::<_,String>(2)?,"name":r.get::<_,String>(3)?,"ext":r.get::<_,Option<String>>(4)?,"dir":r.get::<_,bool>(5)?,"bytes":r.get::<_,i64>(6)?,"count":r.get::<_,i64>(7)?,"mtime":r.get::<_,i64>(8)?})))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[test]
fn substring_and_fallback() {
    let c = crate::db::memory();
    c.execute_batch(r"INSERT INTO folders VALUES(1,'D:\docs',1,1,0);INSERT INTO files(path,folder_id,size,mtime,created,name,parent_path) VALUES('D:\docs\hello',1,3,0,0,'hello','D:\docs');").unwrap();
    for _ in 0..2 {
        let q = serde_json::from_str(r#"{"name":"ell","count":false,"offset":0}"#).unwrap();
        assert_eq!(search(&c, q).unwrap().len(), 1);
        c.execute_batch("DROP TABLE IF EXISTS files_fts").unwrap();
    }
}
