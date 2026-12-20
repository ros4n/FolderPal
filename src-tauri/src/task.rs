use crate::{
    error::{Error, Result},
    state::AppState,
};
use std::sync::{atomic::Ordering, MutexGuard};
use tauri::{AppHandle, Emitter};
pub struct Task<'a> {
    state: &'a AppState,
    app: Option<&'a AppHandle>,
    generation: usize,
    _guard: MutexGuard<'a, ()>,
}
impl<'a> Task<'a> {
    pub fn new(state: &'a AppState, app: Option<&'a AppHandle>) -> Result<Self> {
        let guard = state
            .task
            .try_lock()
            .map_err(|_| Error::msg("Another task is running"))?;
        Ok(Self {
            state,
            app,
            generation: state.cancel.load(Ordering::Relaxed),
            _guard: guard,
        })
    }
    pub fn check(&self) -> Result<()> {
        if self.generation != self.state.cancel.load(Ordering::Relaxed) {
            return Err(Error::msg("Cancelled"));
        }
        Ok(())
    }
    pub fn progress(&self, stage: &str, n: usize) -> Result<()> {
        self.check()?;
        if let Some(app) = self.app {
            if n % 10 == 0 {
                let _ = app.emit("task-progress", format!("{stage} · {n}"));
            }
        }
        Ok(())
    }
}
impl Drop for Task<'_> {
    fn drop(&mut self) {
        if let Some(app) = self.app {
            let _ = app.emit("task-progress", "");
        }
    }
}
