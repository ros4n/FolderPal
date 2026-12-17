use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::Instant;

use regex::Regex;
use rusqlite::Connection;
use tauri::menu::MenuItem;
use tauri::Wry;
use tokio::sync::mpsc::UnboundedSender;

use crate::db;
use crate::error::Result;
use crate::models::{Folder, FsChange, RuleSpec, Settings};
use crate::monitor::Monitor;
use crate::rules::{wildcard_regex, CompiledRule};
use crate::util;

pub struct WatchedFolder {
    pub folder: Folder,
    lower: String,
}

/// Immutable snapshot of folders, rules and settings, swapped atomically whenever one changes.
pub struct Config {
    pub folders: Vec<WatchedFolder>,
    pub rules: Vec<CompiledRule>,
    pub settings: Settings,
    ignore: Vec<Regex>,
}

impl Config {
    pub fn load(conn: &Connection) -> Result<Self> {
        let settings = db::load_settings(conn)?;
        Ok(Self::new(
            db::load_folders(conn)?,
            db::load_rules(conn)?
                .into_iter()
                .filter_map(|rule| CompiledRule::compile(rule).ok())
                .collect(),
            settings,
        ))
    }

    pub fn new(folders: Vec<Folder>, rules: Vec<CompiledRule>, settings: Settings) -> Self {
        let ignore = settings
            .ignore_patterns
            .iter()
            .filter_map(|p| wildcard_regex(p).ok().flatten())
            .collect();
        Config {
            folders: folders
                .into_iter()
                .map(|folder| WatchedFolder {
                    lower: folder.path.to_lowercase(),
                    folder,
                })
                .collect(),
            rules,
            settings,
            ignore,
        }
    }

    fn watched_for(&self, path_lower: &str) -> Option<(&WatchedFolder, usize)> {
        self.folders
            .iter()
            .filter(|w| w.folder.enabled)
            .find_map(|w| {
                let rel = util::relative(path_lower, &w.lower)?;
                (w.folder.recursive || !rel.contains('\\')).then_some((w, rel.len()))
            })
    }

    /// The enabled watched folder that contains `path`, honouring its recursive flag.
    pub fn folder_for(&self, path: &str) -> Option<&Folder> {
        self.watched_for(&path.to_lowercase())
            .map(|(w, _)| &w.folder)
    }

    pub fn folder_by_id(&self, id: i64) -> Option<&Folder> {
        self.folders
            .iter()
            .map(|w| &w.folder)
            .find(|f| f.id == id && f.enabled)
    }

    /// Watched and not excluded by an ignore pattern on any path component below the root.
    pub fn tracked_folder(&self, path: &str) -> Option<&Folder> {
        let lower = path.to_lowercase();
        let (watched, rel_len) = self.watched_for(&lower)?;
        let rel = &lower[lower.len() - rel_len..];
        (!self.ignored_rel(rel)).then_some(&watched.folder)
    }

    fn ignored_rel(&self, rel_lower: &str) -> bool {
        rel_lower.split('\\').any(|part| self.is_ignored_name(part))
    }

    pub fn is_ignored_name(&self, name: &str) -> bool {
        name.eq_ignore_ascii_case(crate::safety::CANARY_NAME)
            || self.ignore.iter().any(|re| re.is_match(name))
    }

    /// Number of sub-folders between the watched root and the file.
    pub fn depth(&self, folder: &Folder, path: &str) -> usize {
        util::relative(&path.to_lowercase(), &folder.path.to_lowercase())
            .map_or(0, |rel| rel.matches('\\').count())
    }

    /// Content hashes are only needed where a duplicate rule can use them.
    pub fn needs_hash(&self, folder_id: i64) -> bool {
        self.rules.iter().any(|r| {
            r.rule.enabled
                && r.rule.folder_id.map_or(true, |id| id == folder_id)
                && r.rule.spec == RuleSpec::NoDuplicates
        })
    }

    pub fn max_hash_bytes(&self) -> u64 {
        self.settings.max_hash_mb.saturating_mul(1024 * 1024)
    }
}

#[derive(Clone, Copy)]
pub struct ActiveSession {
    pub id: i64,
}

pub struct AppState {
    pub pro_until: Mutex<Option<Instant>>,
    pub data_dir: std::path::PathBuf,
    pub safety_work: Mutex<()>,
    pub db_path: Option<String>,
    readers: Vec<Mutex<Connection>>,
    next: AtomicUsize,
    pub cancel: AtomicUsize,
    pub task: Mutex<()>,
    db: Mutex<Connection>,
    config: RwLock<Arc<Config>>,
    session: RwLock<Option<ActiveSession>>,
    pub tx: UnboundedSender<FsChange>,
    pub monitor: Mutex<Monitor>,
    pub contract_work: Mutex<()>,
    pub scanning: AtomicUsize,
    pub last_toast: Mutex<Option<Instant>>,
    pub tray_session_item: Mutex<Option<MenuItem<Wry>>>,
}

pub type Shared = Arc<AppState>;

impl AppState {
    pub fn new(
        conn: Connection,
        tx: UnboundedSender<FsChange>,
        data_dir: std::path::PathBuf,
    ) -> Result<Shared> {
        let config = Config::load(&conn)?;
        let session = db::active_session(&conn)?.map(|s| ActiveSession { id: s.id });
        Ok(Arc::new(AppState {
            pro_until: Mutex::new(None),
            db_path: conn.path().filter(|p| !p.is_empty()).map(String::from),
            readers: if let Some(path) = conn.path().filter(|p| !p.is_empty()) {
                (0..3)
                    .map(|_| {
                        Connection::open_with_flags(
                            path,
                            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
                        )
                        .map(Mutex::new)
                    })
                    .collect::<rusqlite::Result<_>>()?
            } else {
                vec![]
            },
            next: AtomicUsize::new(0),
            cancel: AtomicUsize::new(0),
            task: Mutex::new(()),
            db: Mutex::new(conn),
            data_dir,
            safety_work: Mutex::new(()),
            config: RwLock::new(Arc::new(config)),
            session: RwLock::new(session),
            tx,
            monitor: Mutex::new(Monitor::default()),
            contract_work: Mutex::new(()),
            scanning: AtomicUsize::new(0),
            last_toast: Mutex::new(None),
            tray_session_item: Mutex::new(None),
        }))
    }

    pub fn reader(&self) -> MutexGuard<'_, Connection> {
        if self.db_path.is_none() {
            return self.db();
        }
        self.readers
            [self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % self.readers.len()]
        .lock()
        .unwrap_or_else(|e| e.into_inner())
    }

    pub fn db(&self) -> MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn lock_safety(&self) -> MutexGuard<'_, ()> {
        self.safety_work.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn lock_contract(&self) -> MutexGuard<'_, ()> {
        self.contract_work.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn config(&self) -> Arc<Config> {
        self.config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn reload_config(&self) -> Result<()> {
        let config = Config::load(&self.db())?;
        *self.config.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(config);
        Ok(())
    }

    pub fn session(&self) -> Option<ActiveSession> {
        *self.session.read().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_session(&self, session: Option<ActiveSession>) {
        *self.session.write().unwrap_or_else(|e| e.into_inner()) = session;
    }

    pub fn rebuild_monitor(self: &Arc<Self>) {
        self.monitor
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .rebuild(self);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(id: i64, path: &str, recursive: bool) -> Folder {
        Folder {
            id,
            path: path.into(),
            recursive,
            enabled: true,
            created_at: 0,
        }
    }

    fn config() -> Config {
        Config::new(
            vec![
                folder(1, r"D:\Work", true),
                folder(2, r"D:\Inbox", false),
                folder(3, r"E:\", true),
            ],
            Vec::new(),
            Settings::default(),
        )
    }

    #[test]
    fn folder_lookup_respects_boundaries_case_and_recursion() {
        let cfg = config();
        assert_eq!(cfg.folder_for(r"d:\work\a\b.txt").unwrap().id, 1);
        assert!(cfg.folder_for(r"D:\Workshop\b.txt").is_none());
        assert!(cfg.folder_for(r"D:\Work").is_none());
        assert_eq!(cfg.folder_for(r"D:\Inbox\b.txt").unwrap().id, 2);
        assert!(cfg.folder_for(r"D:\Inbox\sub\b.txt").is_none());
        assert_eq!(cfg.folder_for(r"E:\x\y.txt").unwrap().id, 3);
    }

    #[test]
    fn ignore_patterns_apply_to_every_component_below_the_root() {
        let cfg = config();
        assert!(cfg.tracked_folder(r"D:\Work\notes.txt").is_some());
        assert!(cfg.tracked_folder(r"D:\Work\~$notes.docx").is_none());
        assert!(cfg
            .tracked_folder(r"D:\Work\node_modules\pkg\index.js")
            .is_none());
        assert!(cfg.tracked_folder(r"D:\Work\file.CRDOWNLOAD").is_none());
    }

    #[test]
    fn depth_counts_subfolders_below_the_root() {
        let cfg = config();
        let work = cfg.folder_by_id(1).unwrap();
        assert_eq!(cfg.depth(work, r"D:\Work\a.txt"), 0);
        assert_eq!(cfg.depth(work, r"D:\Work\x\y\a.txt"), 2);
        let root = cfg.folder_by_id(3).unwrap();
        assert_eq!(cfg.depth(root, r"E:\x\a.txt"), 1);
    }
}
