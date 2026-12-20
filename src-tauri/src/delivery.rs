use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;

use serde::Serialize;
use tauri::{AppHandle, State};

use crate::error::{Error, Result};
use crate::models::{Folder, RuleSpec, Violation};
use crate::rules::Facts;
use crate::safety::{checked_path, validate_root};
use crate::state::{Config, Shared};
use crate::{contract, db, util};

use crate::quarantine::{self, hash, journal_root, latest_journal, Fix};
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryPlan {
    violations: Vec<Violation>,
    fixes: Vec<Fix>,
    token: String,
    undo_available: bool,
    unverified_duplicates: usize,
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
        .filter(|rule| rule.rule.target == "file" && rule.applies(folder.id, old))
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
            .filter(|rule| {
                rule.rule.target == "file" && rule.applies(folder.id, old)
                    || rule.rule.target == "file" && rule.applies(folder.id, &name)
            })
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
    let paid = crate::pro::require(state).is_ok();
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
        // Basic can run the gate but cannot quarantine duplicate copies through it.
        if !paid && specs.iter().any(|s| matches!(s, RuleSpec::NoDuplicates)) {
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
                "SELECT path FROM files WHERE is_dir=0 AND folder_id = ?1 AND hash = ?2 ORDER BY path",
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
        "SELECT path FROM files WHERE is_dir=0 AND folder_id = ?1 AND size > 0 AND hash IS NULL",
    )?;
    let unverified_duplicates = stmt
        .query_map([folder_id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .iter()
        .filter(|path| {
            cfg.rules.iter().any(|rule| {
                rule.rule.spec == RuleSpec::NoDuplicates
                    && rule.rule.target == "file"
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
        undo_available: latest_journal(journal_root(state, folder, "delivery"))?.is_some(),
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
    let parent = journal_root(&state, folder, "delivery");
    let result = quarantine::apply(root, parent, proposal.fixes, &Default::default());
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
    let folder_journal = latest_journal(journal_root(&state, folder, "delivery"))?
        .ok_or_else(|| Error::msg("No delivery fixes to undo"))?;
    let result = quarantine::undo(&state, folder, folder_journal);
    contract::scan_in_background(app, state.inner().clone());
    result
}
