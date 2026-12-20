use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::Ordering;

use rusqlite::{params, params_from_iter, types::Value, Connection};
use tauri::{AppHandle, Emitter, State};

use crate::contract;
use crate::db;
use crate::error::{Error, Result};
use crate::models::{
    FileEvent, Folder, FolderInfo, PatternCheck, Rule, RuleInput, SearchHit, Session, SessionStats,
    Settings, Status, Violation, EVENT_KINDS,
};
use crate::rules::CompiledRule;
use crate::sessions;
use crate::state::Shared;
use crate::util;

/// Picks up changed folders/rules/settings: new config snapshot, new watchers, fresh scan.
fn refresh(app: &AppHandle, state: &Shared, rebuild_monitor: bool) -> Result<()> {
    state.reload_config()?;
    if rebuild_monitor {
        state.rebuild_monitor();
    }
    let _ = app.emit("violations-changed", 0);
    contract::scan_in_background(app.clone(), state.clone());
    Ok(())
}

fn count(conn: &Connection, sql: &str, id: i64) -> Result<i64> {
    Ok(conn.query_row(sql, [id], |r| r.get(0))?)
}

#[tauri::command(async)]
pub fn get_status(state: State<'_, Shared>) -> Result<Status> {
    let (sources, notes) = {
        let monitor = state.monitor.lock().unwrap_or_else(|e| e.into_inner());
        (monitor.sources.clone(), monitor.notes.clone())
    };
    let conn = state.db();
    let mut folders = Vec::new();
    for folder in db::load_folders(&conn)? {
        folders.push(FolderInfo {
            exists: Path::new(&folder.path).is_dir(),
            source: sources.get(&folder.id).copied().unwrap_or("off").to_string(),
            active_violations: count(
                &conn,
                "SELECT COUNT(*) FROM violations WHERE folder_id = ?1 AND resolved_at IS NULL AND dismissed = 0",
                folder.id,
            )?,
            file_count: count(&conn, "SELECT COUNT(*) FROM files WHERE is_dir=0 AND folder_id = ?1", folder.id)?,
            folder,
        });
    }
    Ok(Status {
        active_violations: folders.iter().map(|f| f.active_violations).sum(),
        folders,
        active_session: db::active_session(&conn)?,
        scanning: state.scanning.load(Ordering::SeqCst) > 0,
        monitor_notes: notes,
    })
}

#[tauri::command(async)]
pub fn add_folder(
    app: AppHandle,
    state: State<'_, Shared>,
    path: String,
    recursive: bool,
) -> Result<Folder> {
    let _work = state.lock_contract();
    let path = util::norm_str(path.trim());
    if !Path::new(&path).is_dir() {
        return Err(Error::msg("That folder does not exist"));
    }
    let id = {
        let conn = state.db();
        let lower = path.to_lowercase();
        for existing in db::load_folders(&conn)? {
            let other = existing.path.to_lowercase();
            if other == lower {
                return Err(Error::msg("That folder is already being watched"));
            }
            if util::is_under(&lower, &other) || util::is_under(&other, &lower) {
                return Err(Error::msg(format!(
                    "Overlaps with the watched folder {}; watch one or the other",
                    existing.path
                )));
            }
        }
        conn.execute(
            "INSERT INTO folders(path, recursive, enabled, created_at) VALUES (?1, ?2, 1, ?3)",
            params![path, recursive, util::now_ms()],
        )?;
        conn.last_insert_rowid()
    };
    refresh(&app, &state, true)?;
    Ok(Folder {
        id,
        path,
        recursive,
        enabled: true,
        created_at: util::now_ms(),
    })
}

#[tauri::command(async)]
pub fn update_folder(
    app: AppHandle,
    state: State<'_, Shared>,
    id: i64,
    recursive: bool,
    enabled: bool,
) -> Result<()> {
    let _work = state.lock_contract();
    {
        let conn = state.db();
        conn.execute(
            "UPDATE folders SET recursive = ?1, enabled = ?2 WHERE id = ?3",
            params![recursive, enabled, id],
        )?;
        if !enabled {
            // A folder that is no longer watched cannot keep its violations current.
            conn.execute(
                "UPDATE violations SET resolved_at = ?1 WHERE folder_id = ?2 AND resolved_at IS NULL",
                params![util::now_ms(), id],
            )?;
            conn.execute("DELETE FROM files WHERE folder_id = ?1", [id])?;
        }
    }
    refresh(&app, &state, true)
}

#[tauri::command(async)]
pub fn remove_folder(app: AppHandle, state: State<'_, Shared>, id: i64) -> Result<()> {
    let _work = state.lock_contract();
    state
        .db()
        .execute("DELETE FROM folders WHERE id = ?1", [id])?;
    refresh(&app, &state, true)
}

#[tauri::command(async)]
pub fn scan_folders(
    app: AppHandle,
    state: State<'_, Shared>,
    folder_id: Option<i64>,
) -> Result<()> {
    match folder_id {
        Some(id) => contract::scan_folder(&app, &state, id),
        None => contract::scan_all(&app, &state),
    }
}

#[tauri::command(async)]
pub fn list_rules(state: State<'_, Shared>) -> Result<Vec<Rule>> {
    db::load_rules(&state.db())
}

fn validate_rule(rule: &RuleInput) -> Result<(String, Option<String>)> {
    let name = rule.name.trim().to_string();
    if name.is_empty() {
        return Err(Error::msg("Give the rule a name"));
    }
    if !["info", "warning", "error"].contains(&rule.severity.as_str()) {
        return Err(Error::msg("Unknown severity"));
    }
    let scope = rule
        .scope
        .clone()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    // Compiling validates the regex, wildcard scope and extension list before anything is stored.
    CompiledRule::compile(Rule {
        id: 0,
        folder_id: rule.folder_id,
        name: name.clone(),
        scope: scope.clone(),
        severity: rule.severity.clone(),
        enabled: rule.enabled,
        target: rule.target.clone(),
        spec: rule.spec.clone(),
        created_at: 0,
    })?;
    Ok((name, scope))
}

#[tauri::command(async)]
pub fn import_rules(app: AppHandle, state: State<'_, Shared>, rules: Vec<RuleInput>) -> Result<()> {
    let _work = state.lock_contract();
    insert_rules(&mut state.db(), rules)?;
    refresh(&app, &state, false)
}

fn insert_rules(conn: &mut Connection, rules: Vec<RuleInput>) -> Result<()> {
    let tx = conn.transaction()?;
    for rule in rules {
        let (name, scope) = validate_rule(&rule)?;
        tx.execute(
            "INSERT INTO rules(folder_id,name,scope,severity,enabled,spec,created_at,target)
            VALUES(?,?,?,?,?,?,?,?)",
            params![
                rule.folder_id,
                name,
                scope,
                rule.severity,
                rule.enabled,
                serde_json::to_string(&rule.spec)?,
                util::now_ms(),
                rule.target
            ],
        )?;
    }
    tx.commit()?;
    Ok(())
}

#[tauri::command(async)]
pub fn rule_pack(
    state: State<'_, Shared>,
    path: std::path::PathBuf,
    export: bool,
) -> Result<serde_json::Value> {
    use std::io::Write;
    if path.extension().is_none_or(|e| e != "json") {
        return Err(Error::msg("Select a .json rule pack"));
    }
    if export {
        let c = state.reader();
        let pack = serde_json::json!({"version":1,"folders":db::load_folders(&c)?,"rules":db::load_rules(&c)?});
        let mut file = std::fs::File::create_new(path)?;
        file.write_all(&serde_json::to_vec_pretty(&pack)?)?;
        Ok(pack)
    } else {
        if std::fs::metadata(&path)?.len() > 8_388_608 {
            return Err(Error::msg("Rule pack exceeds 8 MiB"));
        }
        let pack: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
        if pack["version"] != 1 || !pack["rules"].is_array() || !pack["folders"].is_array() {
            return Err(Error::msg("Invalid rule pack"));
        }
        for rule in pack["rules"].as_array().unwrap() {
            let input = serde_json::from_value::<RuleInput>(rule.clone())?;
            validate_rule(&input)?;
            if input.folder_id.is_some_and(|id| {
                !pack["folders"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|f| f["id"] == id && f["path"].is_string())
            }) {
                return Err(Error::msg("Missing source folder in rule pack"));
            }
        }
        Ok(pack)
    }
}

#[tauri::command(async)]
pub fn save_rule(app: AppHandle, state: State<'_, Shared>, rule: RuleInput) -> Result<i64> {
    let (name, scope) = validate_rule(&rule)?;
    let spec = serde_json::to_string(&rule.spec)?;
    let _work = state.lock_contract();
    let id = {
        let conn = state.db();
        match rule.id {
            Some(id) => {
                conn.execute(
                    "UPDATE rules SET folder_id = ?1, name = ?2, scope = ?3, severity = ?4, enabled = ?5, spec = ?6,target=?8
                     WHERE id = ?7",
                    params![rule.folder_id, name, scope, rule.severity, rule.enabled, spec, id,rule.target],
                )?;
                conn.execute("UPDATE violations SET resolved_at=? WHERE rule_id=? AND resolved_at IS NULL AND (folder_id<>? OR (SELECT is_dir FROM files WHERE path=violations.path)<>? OR (?='file' AND path IN (SELECT path FROM folders)))",params![util::now_ms(),id,rule.folder_id,rule.target=="folder",rule.target])?;
                id
            }
            None => {
                conn.execute(
                    "INSERT INTO rules(folder_id, name, scope, severity, enabled, spec, created_at,target)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![rule.folder_id, name, scope, rule.severity, rule.enabled, spec, util::now_ms(),rule.target],
                )?;
                conn.last_insert_rowid()
            }
        }
    };
    refresh(&app, &state, false)?;
    Ok(id)
}

#[tauri::command(async)]
pub fn delete_rule(app: AppHandle, state: State<'_, Shared>, id: i64) -> Result<()> {
    let _work = state.lock_contract();
    state
        .db()
        .execute("DELETE FROM rules WHERE id = ?1", [id])?;
    refresh(&app, &state, false)
}

#[tauri::command(async)]
pub fn check_pattern(pattern: String, sample: String) -> PatternCheck {
    match regex::RegexBuilder::new(&pattern)
        .size_limit(1 << 20)
        .build()
    {
        Ok(re) => PatternCheck {
            valid: true,
            error: None,
            matches: re.is_match(&sample),
        },
        Err(err) => PatternCheck {
            valid: false,
            error: Some(err.to_string()),
            matches: false,
        },
    }
}

#[tauri::command(async)]
pub fn list_violations(
    state: State<'_, Shared>,
    status: String,
    folder_id: Option<i64>,
    limit: i64,
) -> Result<Vec<Violation>> {
    let filter = match status.as_str() {
        "active" => "v.resolved_at IS NULL AND v.dismissed = 0",
        "dismissed" => "v.resolved_at IS NULL AND v.dismissed = 1",
        "resolved" => "v.resolved_at IS NOT NULL",
        _ => "1 = 1",
    };
    let conn = state.db();
    let mut stmt = conn.prepare(&format!(
        "SELECT {} FROM violations v JOIN rules r ON r.id = v.rule_id
         WHERE {filter} AND (?1 IS NULL OR v.folder_id = ?1)
         ORDER BY COALESCE(v.resolved_at, v.detected_at) DESC, v.id DESC LIMIT ?2",
        db::VIOLATION_COLUMNS
    ))?;
    let rows = stmt.query_map(
        params![folder_id, limit.clamp(1, 5000)],
        db::violation_from_row,
    )?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[tauri::command(async)]
pub fn dismiss_violation(
    app: AppHandle,
    state: State<'_, Shared>,
    id: i64,
    dismissed: bool,
) -> Result<()> {
    state.db().execute(
        "UPDATE violations SET dismissed = ?1 WHERE id = ?2",
        params![dismissed, id],
    )?;
    let _ = app.emit("violations-changed", 0);
    Ok(())
}

#[tauri::command(async)]
pub fn clear_resolved_violations(app: AppHandle, state: State<'_, Shared>) -> Result<()> {
    state
        .db()
        .execute("DELETE FROM violations WHERE resolved_at IS NOT NULL", [])?;
    let _ = app.emit("violations-changed", 0);
    Ok(())
}

#[tauri::command(async)]
pub fn list_sessions(state: State<'_, Shared>) -> Result<Vec<Session>> {
    let conn = state.db();
    let mut stmt = conn.prepare(&format!(
        "SELECT {} FROM sessions s ORDER BY s.started_at DESC",
        db::SESSION_COLUMNS
    ))?;
    let rows = stmt.query_map([], db::session_from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[tauri::command(async)]
pub fn start_session(
    app: AppHandle,
    state: State<'_, Shared>,
    name: String,
    note: String,
    protect: Option<bool>,
) -> Result<Session> {
    sessions::start_with_snapshot(&app, &state, &name, &note, protect.unwrap_or(false))
}

#[tauri::command(async)]
pub fn stop_session(app: AppHandle, state: State<'_, Shared>) -> Result<()> {
    sessions::stop(&app, &state)
}

#[tauri::command(async)]
pub fn delete_session(app: AppHandle, state: State<'_, Shared>, id: i64) -> Result<()> {
    let _safety = state.lock_safety();
    if state.session().is_some_and(|s| s.id == id) {
        return Err(Error::msg("Stop the session before deleting it"));
    }
    crate::safety::remove_baseline(&state, id)?;
    {
        let mut conn = state.db();
        let tx = conn.transaction()?;
        // Deleted explicitly so the FTS triggers run for every event row.
        tx.execute("DELETE FROM file_events WHERE session_id = ?1", [id])?;
        tx.execute("DELETE FROM sessions WHERE id = ?1", [id])?;
        tx.commit()?;
    }
    let _ = app.emit("session-changed", ());
    Ok(())
}

#[tauri::command(async)]
pub fn session_stats(state: State<'_, Shared>, id: i64) -> Result<SessionStats> {
    let conn = state.db();
    let mut by_kind = HashMap::new();
    let mut stmt =
        conn.prepare("SELECT kind, COUNT(*) FROM file_events WHERE session_id = ?1 GROUP BY kind")?;
    for row in stmt.query_map([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
        let (kind, total) = row?;
        by_kind.insert(kind, total);
    }
    Ok(SessionStats {
        by_kind,
        distinct_files: count(
            &conn,
            "SELECT COUNT(DISTINCT path COLLATE NOCASE) FROM file_events WHERE session_id = ?1",
            id,
        )?,
        // Size of each file as last seen during the session.
        total_bytes: count(
            &conn,
            "SELECT COALESCE(SUM(size), 0) FROM file_events e
             WHERE session_id = ?1 AND size IS NOT NULL AND id = (
                 SELECT MAX(id) FROM file_events l
                 WHERE l.session_id = e.session_id AND l.path = e.path COLLATE NOCASE AND l.size IS NOT NULL)",
            id,
        )?,
    })
}

fn query_events(
    conn: &Connection,
    session_id: i64,
    kinds: &[String],
    query: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<FileEvent>> {
    let mut sql = format!("SELECT {} FROM file_events e", db::EVENT_COLUMNS);
    let mut args: Vec<Value> = vec![Value::Integer(session_id)];
    let mut filter = String::from(" WHERE e.session_id = ?1");
    match query.map(str::trim).filter(|q| !q.is_empty()) {
        Some(text) => {
            // Text with no searchable characters matches nothing rather than everything.
            let Some(fts) = db::fts_query(text) else {
                return Ok(Vec::new());
            };
            sql.push_str(" JOIN file_events_fts f ON f.rowid = e.id");
            filter.push_str(" AND file_events_fts MATCH ?2");
            args.push(Value::Text(fts));
        }
        None => {}
    }
    // Kind names are checked against the fixed list before being placed in the SQL text.
    let wanted: Vec<&str> = EVENT_KINDS
        .iter()
        .copied()
        .filter(|kind| kinds.iter().any(|k| k == kind))
        .collect();
    if !wanted.is_empty() {
        filter.push_str(&format!(" AND e.kind IN ('{}')", wanted.join("','")));
    }
    sql.push_str(&filter);
    sql.push_str(&format!(
        " ORDER BY e.occurred_at DESC, e.id DESC LIMIT {} OFFSET {}",
        limit.clamp(1, 100_000),
        offset.max(0)
    ));
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(args), db::event_from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[tauri::command(async)]
pub fn session_events(
    state: State<'_, Shared>,
    session_id: i64,
    kinds: Vec<String>,
    query: Option<String>,
    limit: i64,
    offset: i64,
) -> Result<Vec<FileEvent>> {
    query_events(
        &state.db(),
        session_id,
        &kinds,
        query.as_deref(),
        limit,
        offset,
    )
}

#[tauri::command(async)]
pub fn replay_events(
    state: State<'_, Shared>,
    session_id: i64,
    offset: i64,
) -> Result<Vec<FileEvent>> {
    crate::pro::require(&state)?;
    query_events(
        &state.db(),
        session_id,
        &[],
        None,
        1_000,
        offset.clamp(0, 9_000),
    )
}

#[tauri::command(async)]
pub fn search_events(
    state: State<'_, Shared>,
    query: String,
    limit: i64,
) -> Result<Vec<SearchHit>> {
    let Some(fts) = db::fts_query(&query) else {
        return Ok(Vec::new());
    };
    let conn = state.db();
    let mut stmt = conn.prepare(&format!(
        "SELECT {}, s.name FROM file_events_fts f
         JOIN file_events e ON e.id = f.rowid
         JOIN sessions s ON s.id = e.session_id
         WHERE file_events_fts MATCH ?1
         ORDER BY e.occurred_at DESC, e.id DESC LIMIT ?2",
        db::EVENT_COLUMNS
    ))?;
    let rows = stmt.query_map(params![fts, limit.clamp(1, 2000)], |r| {
        Ok(SearchHit {
            event: db::event_from_row(r)?,
            session_name: r.get(13)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn csv_field(text: &str) -> String {
    if text.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_string()
    }
}

fn events_csv(events: &[FileEvent]) -> String {
    let mut out = String::from("occurred_at_ms,kind,path,old_path,size,blake3,is_dir,source\r\n");
    for e in events {
        let fields = [
            e.occurred_at.to_string(),
            e.kind.clone(),
            csv_field(&e.path),
            csv_field(e.old_path.as_deref().unwrap_or("")),
            e.size.map(|s| s.to_string()).unwrap_or_default(),
            e.hash.clone().unwrap_or_default(),
            e.is_dir.to_string(),
            e.source.clone(),
        ];
        out.push_str(&fields.join(","));
        out.push_str("\r\n");
    }
    out
}

#[tauri::command(async)]
pub fn export_session(
    state: State<'_, Shared>,
    id: i64,
    path: String,
    format: String,
) -> Result<usize> {
    let (session, mut events) = {
        let conn = state.db();
        let session = db::get_session(&conn, id)?.ok_or_else(|| Error::msg("Session not found"))?;
        (session, query_events(&conn, id, &[], None, 100_000, 0)?)
    };
    events.reverse();
    let content = match format.as_str() {
        "csv" => events_csv(&events),
        "json" => serde_json::to_string_pretty(
            &serde_json::json!({ "session": session, "events": events }),
        )?,
        _ => return Err(Error::msg("Unknown export format")),
    };
    fs::write(&path, content)?;
    Ok(events.len())
}

#[tauri::command(async)]
pub fn get_settings(state: State<'_, Shared>) -> Result<Settings> {
    db::load_settings(&state.db())
}

#[tauri::command(async)]
pub fn save_settings(
    app: AppHandle,
    state: State<'_, Shared>,
    mut settings: Settings,
) -> Result<()> {
    let _work = state.lock_contract();
    settings.ignore_patterns = settings
        .ignore_patterns
        .iter()
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect();
    settings.max_hash_mb = settings.max_hash_mb.clamp(1, 1024 * 1024);
    let rebuild_monitor = settings.use_usn != state.config().settings.use_usn;
    db::set_setting(&state.db(), "app", &serde_json::to_string(&settings)?)?;
    refresh(&app, &state, rebuild_monitor)
}

#[tauri::command(async)]
pub fn reveal_path(path: String) -> Result<()> {
    // Windows paths cannot contain quotes, so a quote here could only be an attempt to add arguments.
    if path.contains('"') {
        return Err(Error::msg("Invalid path"));
    }
    let existing = Path::new(&path).exists();
    let target = if existing {
        path.as_str()
    } else {
        util::parent(&path)
    };
    if !Path::new(target).exists() {
        return Err(Error::msg("That location no longer exists"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut command = std::process::Command::new("explorer.exe");
        if existing {
            command.raw_arg(format!("/select,\"{target}\""));
        } else {
            command.raw_arg(format!("\"{target}\""));
        }
        command.spawn()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed(conn: &Connection) {
        conn.execute(
            "INSERT INTO sessions(id, name, started_at) VALUES (1, 's', 0)",
            [],
        )
        .unwrap();
        for (i, (kind, path)) in [
            ("created", r"D:\w\alpha report.txt"),
            ("modified", r"D:\w\alpha report.txt"),
            ("deleted", r#"D:\w\beta, "quoted".txt"#),
        ]
        .into_iter()
        .enumerate()
        {
            let mut event = FileEvent {
                id: 0,
                session_id: 1,
                folder_id: None,
                kind: kind.into(),
                path: path.into(),
                old_path: None,
                file_name: util::file_name(path).into(),
                extension: Some("txt".into()),
                size: Some(10),
                hash: None,
                is_dir: false,
                source: "notify".into(),
                occurred_at: i as i64,
            };
            db::insert_event(conn, &mut event).unwrap();
        }
    }

    #[test]
    fn events_filter_by_kind_and_text_newest_first() {
        let conn = db::memory();
        seed(&conn);
        let all = query_events(&conn, 1, &[], None, 50, 0).unwrap();
        assert_eq!(
            all.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(),
            ["deleted", "modified", "created"]
        );

        let kinds = vec!["created".to_string(), "x') OR 1=1 --".to_string()];
        assert_eq!(
            query_events(&conn, 1, &kinds, None, 50, 0).unwrap().len(),
            1
        );
        assert_eq!(
            query_events(&conn, 1, &[], Some("alph"), 50, 0)
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            query_events(&conn, 1, &["deleted".to_string()], Some("alpha"), 50, 0)
                .unwrap()
                .len(),
            0
        );
        assert!(query_events(&conn, 1, &[], Some("***"), 50, 0)
            .unwrap()
            .is_empty());
        assert_eq!(
            query_events(&conn, 1, &[], None, 1, 1).unwrap()[0].kind,
            "modified"
        );
    }

    #[test]
    fn csv_export_quotes_fields_that_need_it() {
        let conn = db::memory();
        seed(&conn);
        let csv =
            events_csv(&query_events(&conn, 1, &["deleted".to_string()], None, 50, 0).unwrap());
        let line = csv.lines().nth(1).unwrap();
        assert!(line.contains(r#""D:\w\beta, ""quoted"".txt""#), "{line}");
    }
}

#[test]
fn atomic_pack() {
    let mut c = db::memory();
    let input = || {
        serde_json::from_str::<RuleInput>(r#"{"id":null,"name":"Required","target":"folder","enabled":true,"scope":null,"severity":"warning","folderId":null,"spec":{"type":"required_paths","paths":["README.md"]}}"#).unwrap()
    };
    let mut bad = input();
    bad.folder_id = Some(42);
    assert!(insert_rules(&mut c, vec![input(), bad]).is_err());
    assert!(db::load_rules(&c).unwrap().is_empty());
    insert_rules(&mut c, vec![input()]).unwrap();
    assert_eq!(db::load_rules(&c).unwrap()[0].target, "folder");
}
