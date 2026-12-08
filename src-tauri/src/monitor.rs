use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use notify::event::{ModifyKind, RenameMode};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc::UnboundedSender;

use crate::models::{ChangeKind, Folder, FsChange, Source};
use crate::state::Shared;
use crate::util;

/// Owns the live monitoring backends. Every watched folder is served by exactly one of them:
/// the USN change journal where the volume offers it, otherwise the `notify` watcher.
#[derive(Default)]
pub struct Monitor {
    watcher: Option<RecommendedWatcher>,
    #[cfg(windows)]
    journals: Vec<crate::usn::JournalReader>,
    /// Folder id -> "usn" | "notify".
    pub sources: HashMap<i64, &'static str>,
    pub notes: Vec<String>,
}

impl Monitor {
    /// Stops every backend; journal readers persist their position as they exit.
    pub fn shutdown(&mut self) {
        self.watcher = None;
        #[cfg(windows)]
        self.journals.clear();
        self.sources.clear();
        self.notes.clear();
    }

    pub fn rebuild(&mut self, state: &Shared) {
        self.shutdown();

        let cfg = state.config();
        let folders: Vec<&Folder> = cfg
            .folders
            .iter()
            .map(|w| &w.folder)
            .filter(|f| f.enabled && Path::new(&f.path).is_dir())
            .collect();
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut fallback: Vec<&Folder> = Vec::new();

        #[cfg(windows)]
        {
            let mut by_volume: HashMap<String, Vec<&Folder>> = HashMap::new();
            for folder in folders {
                match crate::usn::volume_of(&folder.path).filter(|_| cfg.settings.use_usn) {
                    Some(volume) => by_volume.entry(volume).or_default().push(folder),
                    None => fallback.push(folder),
                }
            }
            for (volume, group) in by_volume {
                let roots = group.iter().map(|f| f.path.clone()).collect();
                match crate::usn::JournalReader::start(&volume, roots, state.clone()) {
                    Ok(reader) => {
                        self.journals.push(reader);
                        self.sources.extend(group.iter().map(|f| (f.id, "usn")));
                    }
                    Err(reason) => {
                        self.notes
                            .push(format!("{volume} USN journal unavailable ({reason}); using the standard watcher."));
                        fallback.extend(group);
                    }
                }
            }
        }
        #[cfg(not(windows))]
        fallback.extend(folders);

        if fallback.is_empty() {
            return;
        }
        match notify::recommended_watcher(handler(state.tx.clone())) {
            Ok(mut watcher) => {
                for folder in fallback {
                    let mode = if folder.recursive {
                        RecursiveMode::Recursive
                    } else {
                        RecursiveMode::NonRecursive
                    };
                    match watcher.watch(Path::new(&folder.path), mode) {
                        Ok(()) => {
                            self.sources.insert(folder.id, "notify");
                        }
                        Err(err) => self.notes.push(format!("Cannot watch {}: {err}", folder.path)),
                    }
                }
                self.watcher = Some(watcher);
            }
            Err(err) => self.notes.push(format!("File watcher failed to start: {err}")),
        }
    }
}

fn rename_kind(old: &str, new: &str) -> ChangeKind {
    if util::eq_path(util::parent(old), util::parent(new)) {
        ChangeKind::Renamed
    } else {
        ChangeKind::Moved
    }
}

/// Translates raw `notify` events into normalised changes, pairing rename halves.
fn handler(tx: UnboundedSender<FsChange>) -> impl FnMut(notify::Result<notify::Event>) + Send + 'static {
    const RENAME_GRACE: Duration = Duration::from_millis(150);
    let mut rename_from: Option<(String, Instant, tauri::async_runtime::JoinHandle<()>)> = None;
    move |result| {
        let Ok(event) = result else { return };
        let at = util::now_ms();
        let send = |kind: ChangeKind, path: String, old_path: Option<String>| {
            let _ = tx.send(FsChange {
                kind,
                path,
                old_path,
                is_dir: None,
                at,
                source: Source::Notify,
            });
        };
        let paths: Vec<String> = event.paths.iter().map(|p| util::norm(p)).collect();
        match event.kind {
            EventKind::Create(_) => paths.into_iter().for_each(|p| send(ChangeKind::Created, p, None)),
            EventKind::Remove(_) => paths.into_iter().for_each(|p| send(ChangeKind::Deleted, p, None)),
            EventKind::Modify(ModifyKind::Name(mode)) => match mode {
                RenameMode::From => {
                    if let Some(path) = paths.into_iter().next() {
                        let seen = Instant::now();
                        let sender = tx.clone();
                        let old_path = path.clone();
                        let timeout = tauri::async_runtime::spawn(async move {
                            tokio::time::sleep_until((seen + RENAME_GRACE).into()).await;
                            let _ = sender.send(FsChange {
                                kind: ChangeKind::Deleted,
                                path: old_path,
                                old_path: None,
                                is_dir: None,
                                at,
                                source: Source::Notify,
                            });
                        });
                        rename_from = Some((path, seen, timeout));
                    }
                }
                RenameMode::To => {
                    if let Some(new) = paths.into_iter().next() {
                        match rename_from.take() {
                            Some((old, seen, timeout)) if seen.elapsed() < RENAME_GRACE => {
                                timeout.abort();
                                send(rename_kind(&old, &new), new, Some(old));
                            }
                            _ => send(ChangeKind::Created, new, None),
                        }
                    }
                }
                RenameMode::Both if paths.len() >= 2 => {
                    if let Some((_, _, timeout)) = rename_from.take() {
                        timeout.abort();
                    }
                    let (old, new) = (paths[0].clone(), paths[1].clone());
                    send(rename_kind(&old, &new), new, Some(old));
                }
                _ => {
                    for path in paths {
                        let kind = if Path::new(&path).exists() {
                            ChangeKind::Created
                        } else {
                            ChangeKind::Deleted
                        };
                        send(kind, path, None);
                    }
                }
            },
            EventKind::Modify(ModifyKind::Metadata(_)) => {}
            EventKind::Modify(_) => paths.into_iter().for_each(|p| send(ChangeKind::Modified, p, None)),
            _ => {}
        }
    }
}
