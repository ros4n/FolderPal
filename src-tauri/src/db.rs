use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::error::Result;
use crate::models::{FileEvent, Folder, Rule, Session, Settings, Violation};
use crate::util;

const SCHEMA: &str = r#"
CREATE TABLE folders (
    id         INTEGER PRIMARY KEY,
    path       TEXT NOT NULL UNIQUE COLLATE NOCASE,
    recursive  INTEGER NOT NULL DEFAULT 1,
    enabled    INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL
);

CREATE TABLE sessions (
    id         INTEGER PRIMARY KEY,
    name       TEXT NOT NULL,
    note       TEXT NOT NULL DEFAULT '',
    started_at INTEGER NOT NULL,
    ended_at   INTEGER
);

CREATE TABLE file_events (
    id          INTEGER PRIMARY KEY,
    session_id  INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    folder_id   INTEGER,
    kind        TEXT NOT NULL,
    path        TEXT NOT NULL,
    old_path    TEXT,
    file_name   TEXT NOT NULL,
    extension   TEXT,
    size        INTEGER,
    hash        TEXT,
    is_dir      INTEGER NOT NULL DEFAULT 0,
    source      TEXT NOT NULL,
    occurred_at INTEGER NOT NULL
);
CREATE INDEX idx_events_session ON file_events(session_id, occurred_at);

CREATE VIRTUAL TABLE file_events_fts USING fts5(
    path, old_path, file_name,
    content='file_events', content_rowid='id', prefix='2 3 4'
);
CREATE TRIGGER file_events_ai AFTER INSERT ON file_events BEGIN
    INSERT INTO file_events_fts(rowid, path, old_path, file_name)
    VALUES (new.id, new.path, new.old_path, new.file_name);
END;
CREATE TRIGGER file_events_ad AFTER DELETE ON file_events BEGIN
    INSERT INTO file_events_fts(file_events_fts, rowid, path, old_path, file_name)
    VALUES ('delete', old.id, old.path, old.old_path, old.file_name);
END;

CREATE TABLE rules (
    id         INTEGER PRIMARY KEY,
    folder_id  INTEGER REFERENCES folders(id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    scope      TEXT,
    severity   TEXT NOT NULL DEFAULT 'warning',
    enabled    INTEGER NOT NULL DEFAULT 1,
    spec       TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE TABLE violations (
    id          INTEGER PRIMARY KEY,
    folder_id   INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    rule_id     INTEGER NOT NULL REFERENCES rules(id) ON DELETE CASCADE,
    path        TEXT NOT NULL COLLATE NOCASE,
    message     TEXT NOT NULL,
    severity    TEXT NOT NULL,
    detected_at INTEGER NOT NULL,
    resolved_at INTEGER,
    dismissed   INTEGER NOT NULL DEFAULT 0
);
CREATE UNIQUE INDEX idx_violations_active ON violations(rule_id, path) WHERE resolved_at IS NULL;
CREATE INDEX idx_violations_path ON violations(path) WHERE resolved_at IS NULL;
CREATE INDEX idx_violations_folder ON violations(folder_id, detected_at);

CREATE TABLE file_index (
    path      TEXT PRIMARY KEY COLLATE NOCASE,
    folder_id INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    size      INTEGER NOT NULL,
    mtime     INTEGER NOT NULL,
    created   INTEGER NOT NULL,
    hash      TEXT
);
CREATE INDEX idx_file_index_hash ON file_index(folder_id, hash);

CREATE TABLE settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
"#;

pub fn open(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    init(&conn)?;
    Ok(conn)
}

pub fn init(conn: &Connection) -> Result<()> {
    conn.pragma_update(None, "foreign_keys", "ON")?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version < 1 {
        conn.execute_batch(&format!("BEGIN;{SCHEMA}PRAGMA user_version = 1;COMMIT;"))?;
    }
    if version < 2 {
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(include_str!("catalog.sql"))?;
        let paths = tx
            .prepare("SELECT path FROM files")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for path in paths {
            let name = util::file_name(&path);
            tx.execute(
                "UPDATE files SET parent_path=?,name=?,extension=? WHERE path=?",
                params![util::parent(&path), name, util::extension(name), path],
            )?;
        }
        crate::catalog::rollup(&tx)?;
        if tx
            .execute_batch(
                "CREATE VIRTUAL TABLE files_fts USING fts5(name,path,tokenize='trigram')",
            )
            .is_ok()
        {
            tx.execute_batch("INSERT INTO files_fts(rowid,name,path) SELECT rowid,name,path FROM files;
            CREATE TRIGGER search_add AFTER INSERT ON files BEGIN INSERT INTO files_fts(rowid,name,path) VALUES(new.rowid,new.name,new.path); END;
            CREATE TRIGGER search_remove AFTER DELETE ON files BEGIN DELETE FROM files_fts WHERE rowid=old.rowid; END;
            CREATE TRIGGER search_edit AFTER UPDATE OF path,name ON files BEGIN DELETE FROM files_fts WHERE rowid=old.rowid; INSERT INTO files_fts(rowid,name,path) VALUES(new.rowid,new.name,new.path); END;")?;
        }
        tx.pragma_update(None, "user_version", 2)?;
        tx.commit()?;
    }
    Ok(())
}

pub fn get_setting(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
            r.get(0)
        })
        .optional()?)
}

pub fn set_setting(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO settings(key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

pub fn load_settings(conn: &Connection) -> Result<Settings> {
    Ok(match get_setting(conn, "app")? {
        Some(json) => serde_json::from_str(&json).unwrap_or_default(),
        None => Settings::default(),
    })
}

pub fn load_folders(conn: &Connection) -> Result<Vec<Folder>> {
    let mut stmt =
        conn.prepare("SELECT id, path, recursive, enabled, created_at FROM folders ORDER BY path")?;
    let rows = stmt.query_map([], |r| {
        Ok(Folder {
            id: r.get(0)?,
            path: r.get(1)?,
            recursive: r.get(2)?,
            enabled: r.get(3)?,
            created_at: r.get(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn load_rules(conn: &Connection) -> Result<Vec<Rule>> {
    let mut stmt = conn.prepare(
        "SELECT id, folder_id, name, scope, severity, enabled, spec, created_at,target
         FROM rules ORDER BY name COLLATE NOCASE",
    )?;
    let rows = stmt.query_map([], |r| {
        let spec: String = r.get(6)?;
        Ok((
            r.get(0)?,
            r.get(1)?,
            r.get(2)?,
            r.get(3)?,
            r.get(4)?,
            r.get(5)?,
            spec,
            r.get(7)?,
            r.get(8)?,
        ))
    })?;
    let mut rules = Vec::new();
    for row in rows {
        let (id, folder_id, name, scope, severity, enabled, spec, created_at, target) = row?;
        // A spec this build cannot parse is skipped rather than blocking every other rule.
        if let Ok(spec) = serde_json::from_str(&spec) {
            rules.push(Rule {
                target,
                id,
                folder_id,
                name,
                scope,
                severity,
                enabled,
                spec,
                created_at,
            });
        }
    }
    Ok(rules)
}

pub const SESSION_COLUMNS: &str = "s.id, s.name, s.note, s.started_at, s.ended_at,
    (SELECT COUNT(*) FROM file_events e WHERE e.session_id = s.id)";

pub fn session_from_row(r: &Row) -> rusqlite::Result<Session> {
    Ok(Session {
        id: r.get(0)?,
        name: r.get(1)?,
        note: r.get(2)?,
        started_at: r.get(3)?,
        ended_at: r.get(4)?,
        event_count: r.get(5)?,
    })
}

pub fn get_session(conn: &Connection, id: i64) -> Result<Option<Session>> {
    Ok(conn
        .query_row(
            &format!("SELECT {SESSION_COLUMNS} FROM sessions s WHERE s.id = ?1"),
            [id],
            session_from_row,
        )
        .optional()?)
}

pub fn active_session(conn: &Connection) -> Result<Option<Session>> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT {SESSION_COLUMNS} FROM sessions s
                 WHERE s.ended_at IS NULL ORDER BY s.started_at DESC LIMIT 1"
            ),
            [],
            session_from_row,
        )
        .optional()?)
}

pub fn session_at(conn: &Connection, at: i64) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT id FROM sessions WHERE started_at <= ?1 AND (ended_at IS NULL OR ended_at >= ?1)
             ORDER BY started_at DESC, id DESC LIMIT 1",
            [at],
            |row| row.get(0),
        )
        .optional()?)
}

pub const EVENT_COLUMNS: &str = "e.id, e.session_id, e.folder_id, e.kind, e.path, e.old_path,
    e.file_name, e.extension, e.size, e.hash, e.is_dir, e.source, e.occurred_at";

pub fn event_from_row(r: &Row) -> rusqlite::Result<FileEvent> {
    Ok(FileEvent {
        id: r.get(0)?,
        session_id: r.get(1)?,
        folder_id: r.get(2)?,
        kind: r.get(3)?,
        path: r.get(4)?,
        old_path: r.get(5)?,
        file_name: r.get(6)?,
        extension: r.get(7)?,
        size: r.get(8)?,
        hash: r.get(9)?,
        is_dir: r.get(10)?,
        source: r.get(11)?,
        occurred_at: r.get(12)?,
    })
}

pub fn insert_event(conn: &Connection, event: &mut FileEvent) -> Result<()> {
    conn.execute(
        "INSERT INTO file_events
            (session_id, folder_id, kind, path, old_path, file_name, extension, size, hash,
             is_dir, source, occurred_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            event.session_id,
            event.folder_id,
            event.kind,
            event.path,
            event.old_path,
            event.file_name,
            event.extension,
            event.size,
            event.hash,
            event.is_dir,
            event.source,
            event.occurred_at
        ],
    )?;
    event.id = conn.last_insert_rowid();
    Ok(())
}

pub const VIOLATION_COLUMNS: &str = "v.id, v.folder_id, v.rule_id, r.name, v.path, v.message,
    v.severity, v.detected_at, v.resolved_at, v.dismissed";

pub fn violation_from_row(r: &Row) -> rusqlite::Result<Violation> {
    let path: String = r.get(4)?;
    Ok(Violation {
        id: r.get(0)?,
        folder_id: r.get(1)?,
        rule_id: r.get(2)?,
        rule_name: r.get(3)?,
        file_name: util::file_name(&path).to_string(),
        path,
        message: r.get(5)?,
        severity: r.get(6)?,
        detected_at: r.get(7)?,
        resolved_at: r.get(8)?,
        dismissed: r.get(9)?,
    })
}

pub fn get_violation(conn: &Connection, id: i64) -> Result<Option<Violation>> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT {VIOLATION_COLUMNS} FROM violations v
                 JOIN rules r ON r.id = v.rule_id WHERE v.id = ?1"
            ),
            [id],
            violation_from_row,
        )
        .optional()?)
}

/// Builds an FTS5 prefix query from free text: every word must appear as a token prefix.
pub fn fts_query(text: &str) -> Option<String> {
    let terms: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| format!("\"{t}\"*"))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

#[cfg(test)]
pub fn memory() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    init(&conn).unwrap();
    conn
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settled_events_use_the_session_active_at_the_event_time() {
        let conn = memory();
        conn.execute_batch(
            "INSERT INTO sessions (id, name, started_at, ended_at) VALUES
                (1, 'First', 100, 200), (2, 'Second', 300, NULL);",
        )
        .unwrap();
        assert_eq!(session_at(&conn, 99).unwrap(), None);
        assert_eq!(session_at(&conn, 199).unwrap(), Some(1));
        assert_eq!(session_at(&conn, 201).unwrap(), None);
        assert_eq!(session_at(&conn, 301).unwrap(), Some(2));
    }

    fn event(session_id: i64, path: &str, old_path: Option<&str>) -> FileEvent {
        FileEvent {
            id: 0,
            session_id,
            folder_id: None,
            kind: "created".into(),
            path: path.into(),
            old_path: old_path.map(str::to_string),
            file_name: util::file_name(path).into(),
            extension: None,
            size: None,
            hash: None,
            is_dir: false,
            source: "notify".into(),
            occurred_at: 1,
        }
    }

    fn search(conn: &Connection, text: &str) -> Vec<String> {
        let mut stmt = conn
            .prepare(
                "SELECT e.path FROM file_events_fts f JOIN file_events e ON e.id = f.rowid
                 WHERE file_events_fts MATCH ?1 ORDER BY e.path",
            )
            .unwrap();
        let rows = stmt
            .query_map([fts_query(text).unwrap()], |r| r.get(0))
            .unwrap();
        rows.map(|r| r.unwrap()).collect()
    }

    #[test]
    fn fts_query_quotes_terms_and_drops_punctuation() {
        assert_eq!(
            fts_query(r#"report "final" C:\work"#).unwrap(),
            r#""report"* "final"* "C"* "work"*"#
        );
        assert!(fts_query(" .. \\ ").is_none());
    }

    #[test]
    fn full_text_search_matches_prefixes_and_old_paths() {
        let conn = memory();
        conn.execute("INSERT INTO sessions(name, started_at) VALUES ('s', 0)", [])
            .unwrap();
        insert_event(&conn, &mut event(1, r"D:\work\quarterly_report.pdf", None)).unwrap();
        insert_event(
            &conn,
            &mut event(1, r"D:\work\final.docx", Some(r"D:\work\draft_notes.docx")),
        )
        .unwrap();

        assert_eq!(search(&conn, "quart"), [r"D:\work\quarterly_report.pdf"]);
        assert_eq!(search(&conn, "draft"), [r"D:\work\final.docx"]);
        assert_eq!(search(&conn, "work").len(), 2);
        assert!(search(&conn, "work missing").is_empty());
    }

    #[test]
    fn deleting_a_session_removes_its_events_from_the_search_index() {
        let conn = memory();
        conn.execute("INSERT INTO sessions(name, started_at) VALUES ('s', 0)", [])
            .unwrap();
        insert_event(&conn, &mut event(1, r"D:\work\budget.xlsx", None)).unwrap();
        conn.execute("DELETE FROM file_events WHERE session_id = 1", [])
            .unwrap();
        conn.execute("DELETE FROM sessions WHERE id = 1", [])
            .unwrap();
        assert!(search(&conn, "budget").is_empty());
    }
}

#[test]
fn migration() {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(SCHEMA).unwrap();
    c.execute_batch(r"PRAGMA user_version=1;INSERT INTO folders VALUES(1,'D:\docs',1,1,0);INSERT INTO file_index VALUES('D:\docs\hello.TXT',1,3,0,0,NULL);").unwrap();
    init(&c).unwrap();
    init(&c).unwrap();
    assert!(c.prepare(r"SELECT 1 FROM files WHERE parent_path='D:\docs' AND name='hello.TXT' AND extension='txt' AND is_dir=0").unwrap().exists([]).unwrap());
    assert!(c
        .prepare("SELECT 1 FROM files_fts WHERE files_fts MATCH 'ell'")
        .unwrap()
        .exists([])
        .unwrap());
    if let Ok(p) = std::env::var("FOLDERPAL_TEST_COPY") {
        let copy = Connection::open(p).unwrap();
        let n: i64 = copy
            .query_row("SELECT count(*) FROM file_index", [], |r| r.get(0))
            .unwrap();
        init(&copy).unwrap();
        assert_eq!(
            copy.query_row(
                "SELECT count(*) FROM files WHERE name IS NOT NULL AND is_dir=0",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            n
        );
        assert_eq!(
            copy.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "ok"
        );
    }
}
