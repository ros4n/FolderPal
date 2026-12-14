use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};

use crate::error::{Error, Result};
use crate::models::{Folder, RuleSpec, Violation};
use crate::rules::Facts;
use crate::safety::{checked_path, validate_root};
use crate::state::{AppState, Config, Shared};
use crate::{contract, db, util};

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fix {
    source: PathBuf,
    destination: Option<PathBuf>,
    hash: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryPlan {
    violations: Vec<Violation>,
    fixes: Vec<Fix>,
    token: String,
    undo_available: bool,
    unverified_duplicates: usize,
}

#[derive(Serialize, Deserialize)]
struct Journal {
    root: PathBuf,
    fixes: Vec<Fix>,
}

fn journal_root(state: &AppState, folder: &Folder) -> PathBuf {
    let key = blake3::hash(folder.path.to_lowercase().as_bytes())
        .to_hex()
        .to_string();
    state.data_dir.join("delivery").join(key)
}

fn latest_journal(state: &AppState, folder: &Folder) -> Result<Option<PathBuf>> {
    let root = journal_root(state, folder);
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

fn hash(path: &Path) -> Result<String> {
    Ok(util::hash_file(&path.to_string_lossy())?)
}

fn proposed_name(cfg: &Config, folder: &Folder, path: &Path, size: u64) -> Option<String> {
    let old = path.file_name()?.to_str()?;
    let stem = path.file_stem()?.to_str()?;
    let suffix = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map_or(String::new(), |ext| format!(".{ext}"));
    let limit = cfg
        .rules
        .iter()
        .filter(|rule| rule.applies(folder.id, old))
        .filter_map(|rule| match rule.rule.spec {
            RuleSpec::MaxNameLength { length } => Some(length),
            _ => None,
        })
        .min()
        .unwrap_or(255);
    let available = limit.checked_sub(suffix.chars().count())?;
    let cleaned: String = stem
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(available)
        .collect();
    if cleaned.is_empty() {
        return None;
    }
    let name = format!("{cleaned}{suffix}");
    let facts = Facts {
        file_name: &name,
        size,
        depth: cfg.depth(folder, &util::norm(path)),
    };
    (name != old
        && !cfg.is_ignored_name(&name)
        && cfg
            .rules
            .iter()
            .filter(|rule| rule.applies(folder.id, old) || rule.applies(folder.id, &name))
            .all(|rule| rule.check(&facts).is_none()))
    .then_some(name)
}

fn plan(app: &AppHandle, state: &Shared, folder_id: i64) -> Result<DeliveryPlan> {
    let cfg = state.config();
    let folder = cfg
        .folder_by_id(folder_id)
        .ok_or_else(|| Error::msg("Choose an enabled watched folder"))?;
    let root = validate_root(state, Path::new(&folder.path))?;
    contract::scan_folder(app, state, folder_id)?;
    let conn = state.db();
    let mut stmt = conn.prepare(&format!(
        "SELECT {} FROM violations v JOIN rules r ON r.id = v.rule_id
         WHERE v.folder_id = ?1 AND v.resolved_at IS NULL AND r.enabled = 1 ORDER BY v.path, v.rule_id",
        db::VIOLATION_COLUMNS
    ))?;
    let violations = stmt
        .query_map([folder_id], db::violation_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut by_path = BTreeMap::<&str, Vec<&RuleSpec>>::new();
    for violation in &violations {
        if let Some(rule) = cfg
            .rules
            .iter()
            .find(|rule| rule.rule.id == violation.rule_id)
        {
            by_path
                .entry(&violation.path)
                .or_default()
                .push(&rule.rule.spec);
        }
    }
    let mut fixes = Vec::new();
    let mut reserved = HashSet::new();
    for (filename, specs) in &by_path {
        let Some(relative) = filename
            .get(folder.path.len()..)
            .and_then(|rest| rest.strip_prefix('\\'))
        else {
            continue;
        };
        if !util::is_under(&filename.to_lowercase(), &folder.path.to_lowercase()) {
            continue;
        }
        let source = checked_path(&root, Path::new(relative))?;
        let meta = fs::symlink_metadata(&source)?;
        if !meta.is_file() {
            continue;
        }
        let destination = if specs.iter().any(|spec| {
            matches!(
                spec,
                RuleSpec::ForbiddenExtensions { .. } | RuleSpec::AllowedExtensions { .. }
            )
        }) {
            None
        } else if specs
            .iter()
            .all(|spec| matches!(spec, RuleSpec::NoDuplicates))
        {
            let digest = hash(&source)?;
            let mut peers = conn.prepare(
                "SELECT path FROM file_index WHERE folder_id = ?1 AND hash = ?2 ORDER BY path",
            )?;
            let paths = peers.query_map(rusqlite::params![folder_id, digest], |row| {
                row.get::<_, String>(0)
            })?;
            let mut retained = false;
            for peer in paths {
                let peer = peer?;
                if by_path.contains_key(peer.as_str()) {
                    continue;
                }
                let Some(relative) = peer
                    .get(folder.path.len()..)
                    .and_then(|rest| rest.strip_prefix('\\'))
                else {
                    continue;
                };
                if !util::is_under(&peer.to_lowercase(), &folder.path.to_lowercase()) {
                    continue;
                }
                let peer = checked_path(&root, Path::new(relative))?;
                if hash(&peer).is_ok_and(|value| value == digest) {
                    retained = true;
                    break;
                }
            }
            if !retained {
                continue;
            }
            fixes.push(Fix {
                source,
                destination: None,
                hash: digest,
            });
            continue;
        } else {
            if specs
                .iter()
                .any(|spec| matches!(spec, RuleSpec::NoDuplicates))
            {
                continue;
            }
            let Some(name) = proposed_name(&cfg, folder, &source, meta.len()) else {
                continue;
            };
            let next = source.with_file_name(name);
            if next.try_exists()? || !reserved.insert(util::norm(&next).to_lowercase()) {
                continue;
            }
            Some(next)
        };
        let digest = hash(&source)?;
        fixes.push(Fix {
            source,
            destination,
            hash: digest,
        });
    }
    let mut stmt = conn.prepare(
        "SELECT path FROM file_index WHERE folder_id = ?1 AND size > 0 AND hash IS NULL",
    )?;
    let unverified_duplicates = stmt
        .query_map([folder_id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .iter()
        .filter(|path| {
            cfg.rules.iter().any(|rule| {
                rule.rule.spec == RuleSpec::NoDuplicates
                    && rule.applies(folder_id, util::file_name(path))
            })
        })
        .count();
    let token = blake3::hash(&serde_json::to_vec(&(
        folder_id,
        &violations,
        &fixes,
        unverified_duplicates,
    ))?)
    .to_hex()
    .to_string();
    Ok(DeliveryPlan {
        violations,
        fixes,
        token,
        undo_available: latest_journal(state, folder)?.is_some(),
        unverified_duplicates,
    })
}

#[tauri::command(async)]
pub fn delivery_plan(
    app: AppHandle,
    state: State<'_, Shared>,
    folder_id: i64,
) -> Result<DeliveryPlan> {
    let _lock = state.lock_safety();
    plan(&app, &state, folder_id)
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

#[tauri::command(async)]
pub fn delivery_apply(
    app: AppHandle,
    state: State<'_, Shared>,
    folder_id: i64,
    token: String,
) -> Result<()> {
    let _lock = state.lock_safety();
    let proposal = plan(&app, &state, folder_id)?;
    if proposal.token != token || proposal.fixes.is_empty() {
        return Err(Error::msg(
            "The delivery plan changed. Run the gate again before applying fixes.",
        ));
    }
    let cfg = state.config();
    let folder = cfg
        .folder_by_id(folder_id)
        .ok_or_else(|| Error::msg("Watched folder changed"))?;
    let root = validate_root(&state, Path::new(&folder.path))?;
    let parent = journal_root(&state, folder);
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
    let journal = Journal {
        root,
        fixes: proposal.fixes,
    };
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
            move_verified(&source, &target, &fix.hash)?;
        }
        Ok(())
    })();
    contract::scan_in_background(app, state.inner().clone());
    result
}

#[tauri::command(async)]
pub fn delivery_undo(app: AppHandle, state: State<'_, Shared>, folder_id: i64) -> Result<()> {
    let _lock = state.lock_safety();
    let cfg = state.config();
    let folder = cfg
        .folder_by_id(folder_id)
        .ok_or_else(|| Error::msg("Choose an enabled watched folder"))?;
    let folder_journal =
        latest_journal(&state, folder)?.ok_or_else(|| Error::msg("No delivery fixes to undo"))?;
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
    contract::scan_in_background(app, state.inner().clone());
    result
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
