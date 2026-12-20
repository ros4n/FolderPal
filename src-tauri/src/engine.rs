use std::fs;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::contract::{self, IndexEntry, Observed};
use crate::db;
use crate::error::Result;
use crate::models::{ChangeKind, FileEvent, FsChange, Source};
use crate::state::{Config, Shared};
use crate::util;

/// How long a path must stay quiet before a create/modify is processed.
const SETTLE: Duration = Duration::from_millis(600);
/// How long a delete waits for a matching create that turns it into a move or an in-place save.
const DELETE_GRACE: Duration = Duration::from_millis(350);

const DOWNLOAD_TEMP_EXTENSIONS: [&str; 5] =
    ["crdownload", "part", "partial", "download", "opdownload"];

pub struct Pending {
    change: FsChange,
    due: Instant,
}

fn is_download_temp(path: &str) -> bool {
    util::extension(util::file_name(path))
        .is_some_and(|ext| DOWNLOAD_TEMP_EXTENSIONS.contains(&ext.as_str()))
}

/// Drops changes outside watched folders and reinterprets renames that cross the boundary of
/// what is tracked (ignored temp names, paths outside every watched folder).
pub fn normalize(cfg: &Config, mut change: FsChange) -> Option<FsChange> {
    let new_tracked = cfg.tracked_folder(&change.path).is_some();
    let Some(old) = change.old_path.clone() else {
        return new_tracked.then_some(change);
    };
    let old_tracked = cfg.tracked_folder(&old).is_some();
    match (old_tracked, new_tracked) {
        (true, true) => Some(change),
        (false, true) => {
            if is_download_temp(&old) {
                change.kind = ChangeKind::Downloaded;
                change.old_path = None;
            } else if cfg.folder_for(&old).is_some() {
                // The old name was an ignored temporary: to the user this file just appeared.
                change.kind = ChangeKind::Created;
                change.old_path = None;
            } else {
                change.kind = ChangeKind::Moved;
            }
            Some(change)
        }
        (true, false) => {
            if cfg.folder_for(&change.path).is_some() {
                // Renamed to an ignored name inside a watched folder.
                change.kind = ChangeKind::Deleted;
                change.path = old;
                change.old_path = None;
            } else {
                change.kind = ChangeKind::Moved;
            }
            Some(change)
        }
        (false, false) => None,
    }
}

fn position(pending: &[Pending], path: &str) -> Option<usize> {
    pending
        .iter()
        .position(|p| util::eq_path(&p.change.path, path))
}

/// Folds a new change into the pending set and returns the changes that are ready right now.
pub fn coalesce(pending: &mut Vec<Pending>, change: FsChange, now: Instant) -> Vec<FsChange> {
    let mut ready = Vec::new();
    match change.kind {
        ChangeKind::Modified | ChangeKind::Created | ChangeKind::Downloaded => {
            if let Some(i) = position(pending, &change.path) {
                let entry = &mut pending[i];
                if entry.change.kind == ChangeKind::Deleted {
                    // Deleted and written again straight away: an editor replacing the file.
                    entry.change.kind = ChangeKind::Modified;
                    entry.change.at = change.at;
                } else if change.kind == ChangeKind::Downloaded {
                    entry.change.kind = ChangeKind::Downloaded;
                }
                entry.due = now + SETTLE;
                return ready;
            }
            // The standard watcher reports a move between directories as delete + create.
            let moved_from = (change.kind == ChangeKind::Created
                && change.source == Source::Notify)
                .then(|| {
                    pending.iter().position(|p| {
                        p.change.kind == ChangeKind::Deleted
                            && p.change.source == Source::Notify
                            && util::eq_path(
                                util::file_name(&p.change.path),
                                util::file_name(&change.path),
                            )
                    })
                })
                .flatten();
            match moved_from {
                Some(i) => {
                    let old = pending.remove(i).change;
                    ready.push(FsChange {
                        kind: ChangeKind::Moved,
                        old_path: Some(old.path),
                        ..change
                    });
                }
                None => pending.push(Pending {
                    change,
                    due: now + SETTLE,
                }),
            }
        }
        ChangeKind::Deleted => {
            let superseded = position(pending, &change.path).map(|i| pending.remove(i).change.kind);
            // A file created and deleted within the settle window never mattered.
            if !matches!(
                superseded,
                Some(ChangeKind::Created | ChangeKind::Downloaded)
            ) {
                pending.push(Pending {
                    change,
                    due: now + DELETE_GRACE,
                });
            }
        }
        ChangeKind::Renamed | ChangeKind::Moved => {
            let carried = change
                .old_path
                .as_deref()
                .and_then(|old| position(pending, old))
                .map(|i| pending.remove(i).change.kind);
            match carried {
                Some(kind @ (ChangeKind::Created | ChangeKind::Downloaded)) => {
                    // Created under one name and renamed before settling: report the final name.
                    pending.push(Pending {
                        change: FsChange {
                            kind,
                            old_path: None,
                            ..change
                        },
                        due: now + SETTLE,
                    });
                }
                Some(ChangeKind::Modified) => {
                    pending.push(Pending {
                        change: FsChange {
                            kind: ChangeKind::Modified,
                            old_path: None,
                            ..change.clone()
                        },
                        due: now + SETTLE,
                    });
                    ready.push(change);
                }
                _ => ready.push(change),
            }
        }
    }
    ready
}

pub fn take_due(pending: &mut Vec<Pending>, now: Instant) -> Vec<FsChange> {
    let mut due = Vec::new();
    let mut i = 0;
    while i < pending.len() {
        if pending[i].due <= now {
            due.push(pending.remove(i).change);
        } else {
            i += 1;
        }
    }
    due.sort_by_key(|c| c.at);
    due
}

/// Background task: receives raw changes from the monitors, debounces them, then records
/// session events and enforces folder contracts.
pub async fn run(app: AppHandle, state: Shared, mut rx: UnboundedReceiver<FsChange>) {
    let mut pending: Vec<Pending> = Vec::new();
    let mut tripwire = crate::safety::Tripwire::default();
    loop {
        let deadline = pending.iter().map(|entry| entry.due).min();
        let ready = tokio::select! {
            received = rx.recv() => match received {
                Some(change) => {
                    let now = Instant::now();
                    let mut ready = take_due(&mut pending, now);
                    tripwire.observe(&app, &state, &change);
                    if let Some(change) = normalize(&state.config(), change) {
                        ready.extend(coalesce(&mut pending, change, now));
                    }
                    ready
                }
                None => break,
            },
            _ = async {
                match deadline {
                    Some(at) => tokio::time::sleep_until(at.into()).await,
                    None => std::future::pending().await,
                }
            } => take_due(&mut pending, Instant::now()),
        };
        if ready.is_empty() {
            continue;
        }
        let (app, state) = (app.clone(), state.clone());
        let _ = tauri::async_runtime::spawn_blocking(move || {
            let _work = state.lock_contract();
            for change in ready {
                if let Err(err) = process(&app, &state, change) {
                    eprintln!("failed to process change: {err}")
                }
            }
            match contract::finish_batch(&state, &state.config()) {
                Ok(delta) => contract::announce(&app, &state, &delta, None),
                Err(e) => eprintln!("Folder checks failed: {e}"),
            }
            let _ = app.emit("catalog-changed", ());
        })
        .await;
    }
}

fn process(app: &AppHandle, state: &Shared, change: FsChange) -> Result<()> {
    let cfg = state.config();
    let meta = fs::symlink_metadata(&change.path).ok();
    if meta.as_ref().is_some_and(|m| !crate::safety::ordinary(m)) {
        return Ok(());
    }
    let is_dir = meta
        .as_ref()
        .map(|m| m.is_dir())
        .or(change.is_dir)
        .unwrap_or(false);
    let mut kind = change.kind;
    if is_dir && kind == ChangeKind::Modified {
        return Ok(());
    }
    if kind == ChangeKind::Created && !is_dir && util::has_zone_identifier(&change.path) {
        kind = ChangeKind::Downloaded;
    }

    let folder = cfg.tracked_folder(&change.path);
    let session_id = db::session_at(&state.db(), change.at)?;
    let file_meta = meta.filter(|m| m.is_file() && kind != ChangeKind::Deleted);
    let file = file_meta.map(|m| {
        let (mtime, created) = util::times(&m);
        let wants_hash = folder.is_some_and(|f| session_id.is_some() || cfg.needs_hash(f.id));
        let hash = (wants_hash && m.len() > 0 && m.len() <= cfg.max_hash_bytes())
            .then(|| util::hash_file(&change.path).ok())
            .flatten();
        IndexEntry {
            path: change.path.clone(),
            size: m.len(),
            mtime,
            created,
            hash,
        }
    });

    if let Some(session_id) = session_id {
        let name = util::file_name(&change.path);
        let mut event = FileEvent {
            id: 0,
            session_id,
            folder_id: folder
                .or_else(|| {
                    change
                        .old_path
                        .as_deref()
                        .and_then(|old| cfg.folder_for(old))
                })
                .map(|f| f.id),
            kind: kind.as_str().to_string(),
            path: change.path.clone(),
            old_path: change.old_path.clone(),
            file_name: name.to_string(),
            extension: if is_dir { None } else { util::extension(name) },
            size: file.as_ref().map(|f| f.size as i64),
            hash: file.as_ref().and_then(|f| f.hash.clone()),
            is_dir,
            source: change.source.as_str().to_string(),
            occurred_at: change.at,
        };
        let conn = state.db();
        if db::session_at(&conn, change.at)? == Some(session_id) {
            db::insert_event(&conn, &mut event)?;
            drop(conn);
            let _ = app.emit("file-event", &event);
        }
    }

    let delta = contract::apply_pending(
        state,
        &cfg,
        Observed {
            kind,
            path: &change.path,
            old_path: change.old_path.as_deref(),
            is_dir,
            file,
        },
    )?;
    contract::announce(app, state, &delta, None);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Folder, Settings};

    fn change(kind: ChangeKind, path: &str, old: Option<&str>, source: Source) -> FsChange {
        FsChange {
            kind,
            path: path.into(),
            old_path: old.map(str::to_string),
            is_dir: None,
            at: 0,
            source,
        }
    }

    fn notify(kind: ChangeKind, path: &str) -> FsChange {
        change(kind, path, None, Source::Notify)
    }

    fn config() -> Config {
        Config::new(
            vec![Folder {
                id: 1,
                path: r"D:\w".into(),
                recursive: true,
                enabled: true,
                created_at: 0,
            }],
            Vec::new(),
            Settings::default(),
        )
    }

    fn kinds(changes: &[FsChange]) -> Vec<ChangeKind> {
        changes.iter().map(|c| c.kind).collect()
    }

    #[test]
    fn burst_of_writes_settles_into_one_created() {
        let (mut pending, t0) = (Vec::new(), Instant::now());
        assert!(coalesce(&mut pending, notify(ChangeKind::Created, r"D:\w\a.txt"), t0).is_empty());
        for ms in [100, 200, 300] {
            let at = t0 + Duration::from_millis(ms);
            assert!(coalesce(
                &mut pending,
                notify(ChangeKind::Modified, r"d:\W\A.txt"),
                at
            )
            .is_empty());
        }
        assert!(take_due(&mut pending, t0 + Duration::from_millis(800)).is_empty());
        let due = take_due(&mut pending, t0 + Duration::from_millis(901));
        assert_eq!(kinds(&due), [ChangeKind::Created]);
        assert!(pending.is_empty());
    }

    #[test]
    fn delete_then_create_elsewhere_becomes_a_move() {
        let (mut pending, t0) = (Vec::new(), Instant::now());
        coalesce(
            &mut pending,
            notify(ChangeKind::Deleted, r"D:\w\a\doc.txt"),
            t0,
        );
        let ready = coalesce(
            &mut pending,
            notify(ChangeKind::Created, r"D:\w\b\doc.txt"),
            t0,
        );
        assert_eq!(kinds(&ready), [ChangeKind::Moved]);
        assert_eq!(ready[0].old_path.as_deref(), Some(r"D:\w\a\doc.txt"));
        assert!(pending.is_empty());
    }

    #[test]
    fn delete_then_recreate_same_path_is_a_modification() {
        let (mut pending, t0) = (Vec::new(), Instant::now());
        coalesce(
            &mut pending,
            notify(ChangeKind::Deleted, r"D:\w\doc.txt"),
            t0,
        );
        coalesce(
            &mut pending,
            notify(ChangeKind::Created, r"D:\w\doc.txt"),
            t0,
        );
        let due = take_due(&mut pending, t0 + Duration::from_secs(1));
        assert_eq!(kinds(&due), [ChangeKind::Modified]);
    }

    #[test]
    fn lone_delete_is_released_after_the_grace_period() {
        let (mut pending, t0) = (Vec::new(), Instant::now());
        coalesce(
            &mut pending,
            notify(ChangeKind::Deleted, r"D:\w\doc.txt"),
            t0,
        );
        assert!(take_due(&mut pending, t0 + Duration::from_millis(300)).is_empty());
        assert_eq!(
            kinds(&take_due(&mut pending, t0 + Duration::from_millis(351))),
            [ChangeKind::Deleted]
        );
    }

    #[test]
    fn transient_file_produces_nothing() {
        let (mut pending, t0) = (Vec::new(), Instant::now());
        coalesce(&mut pending, notify(ChangeKind::Created, r"D:\w\x.txt"), t0);
        assert!(coalesce(&mut pending, notify(ChangeKind::Deleted, r"D:\w\x.txt"), t0).is_empty());
        assert!(pending.is_empty());
    }

    #[test]
    fn create_then_quick_rename_reports_the_final_name_as_created() {
        let (mut pending, t0) = (Vec::new(), Instant::now());
        coalesce(
            &mut pending,
            notify(ChangeKind::Created, r"D:\w\New Text Document.txt"),
            t0,
        );
        let rename = change(
            ChangeKind::Renamed,
            r"D:\w\notes.txt",
            Some(r"D:\w\New Text Document.txt"),
            Source::Notify,
        );
        assert!(coalesce(&mut pending, rename, t0).is_empty());
        let due = take_due(&mut pending, t0 + Duration::from_secs(1));
        assert_eq!(kinds(&due), [ChangeKind::Created]);
        assert_eq!(due[0].path, r"D:\w\notes.txt");
        assert!(due[0].old_path.is_none());
    }

    #[test]
    fn normalize_filters_and_reclassifies_boundary_renames() {
        let cfg = config();
        let usn = |kind, path, old| change(kind, path, old, Source::Usn);

        assert!(normalize(&cfg, usn(ChangeKind::Created, r"D:\other\a.txt", None)).is_none());
        assert!(normalize(&cfg, usn(ChangeKind::Modified, r"D:\w\~$a.docx", None)).is_none());

        let downloaded = normalize(
            &cfg,
            usn(
                ChangeKind::Renamed,
                r"D:\w\setup.zip",
                Some(r"D:\w\Unconfirmed 12.crdownload"),
            ),
        )
        .unwrap();
        assert_eq!(downloaded.kind, ChangeKind::Downloaded);
        assert!(downloaded.old_path.is_none());

        let saved = normalize(
            &cfg,
            usn(ChangeKind::Renamed, r"D:\w\a.docx", Some(r"D:\w\a1b2.tmp")),
        )
        .unwrap();
        assert_eq!(saved.kind, ChangeKind::Created);

        let hidden = normalize(
            &cfg,
            usn(ChangeKind::Renamed, r"D:\w\a1b2.tmp", Some(r"D:\w\a.docx")),
        )
        .unwrap();
        assert_eq!(
            (hidden.kind, hidden.path.as_str()),
            (ChangeKind::Deleted, r"D:\w\a.docx")
        );

        let moved_out = normalize(
            &cfg,
            usn(ChangeKind::Renamed, r"D:\other\a.txt", Some(r"D:\w\a.txt")),
        )
        .unwrap();
        assert_eq!(moved_out.kind, ChangeKind::Moved);
        assert_eq!(moved_out.old_path.as_deref(), Some(r"D:\w\a.txt"));

        let moved_in = normalize(
            &cfg,
            usn(ChangeKind::Renamed, r"D:\w\a.txt", Some(r"D:\other\a.txt")),
        )
        .unwrap();
        assert_eq!(moved_in.kind, ChangeKind::Moved);
    }
}
