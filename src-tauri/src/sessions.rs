use rusqlite::params;
use tauri::{AppHandle, Emitter};

use crate::db;
use crate::error::{Error, Result};
use crate::models::Session;
use crate::state::{ActiveSession, AppState};
use crate::tray;
use crate::util;

pub fn start(app: &AppHandle, state: &AppState, name: &str, note: &str) -> Result<Session> {
    start_with_snapshot(app, state, name, note, false)
}

pub fn start_with_snapshot(app: &AppHandle, state: &AppState, name: &str, note: &str, protect: bool) -> Result<Session> {
    let _safety = state.lock_safety();
    if state.session().is_some() {
        return Err(Error::msg("A session is already running"));
    }
    if protect { crate::pro::require(state)?; }
    let staged = if protect { Some(crate::safety::baseline(state)?) } else { None };
    let session = {
        let mut conn = state.db();
        if state.session().is_some() {
            return Err(Error::msg("A session is already running"));
        }
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO sessions(name, note, started_at) VALUES (?1, ?2, ?3)",
            params![name.trim(), note.trim(), util::now_ms()],
        )?;
        let id = tx.last_insert_rowid();
        if name.trim().is_empty() {
            tx.execute(
                "UPDATE sessions SET name = ?1 WHERE id = ?2",
                params![format!("Session {id}"), id],
            )?;
        }
        let session = db::get_session(&tx, id)?.ok_or_else(|| Error::msg("Session could not be created"))?;
        if let Some(staged) = staged {
            crate::safety::save_baseline(state, staged, id)?;
            if let Err(error) = tx.commit() {
                let _ = crate::safety::remove_baseline(state, id);
                return Err(error.into());
            }
        } else {
            tx.commit()?;
        }
        state.set_session(Some(ActiveSession { id }));
        session
    };
    changed(app, state);
    Ok(session)
}

pub fn stop(app: &AppHandle, state: &AppState) -> Result<()> {
    let _safety = state.lock_safety();
    let conn = state.db();
    let Some(active) = state.session() else {
        return Ok(());
    };
    conn.execute(
        "UPDATE sessions SET ended_at = ?1 WHERE id = ?2",
        params![util::now_ms(), active.id],
    )?;
    state.set_session(None);
    drop(conn);
    changed(app, state);
    Ok(())
}

fn changed(app: &AppHandle, state: &AppState) {
    tray::refresh(state);
    let _ = app.emit("session-changed", ());
}
