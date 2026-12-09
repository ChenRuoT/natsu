//! The crash-safe worktree removal journal, ported from src-tauri/src/
//! worktrees.rs (`prepare_removal`, `finish_removal`, `reconcile_removals`).
//!
//! Removing a worktree takes three steps: [`Store::begin_worktree_removal`]
//! journals the sessions that use it and detaches them, Git removes the
//! worktree, then [`Store::finish_worktree_removal`] drops the journal, or
//! restores the sessions when Git failed. A journal left by a crash is
//! settled when the store next opens: if the worktree's Git link survived,
//! removal did not finish and the sessions are restored; otherwise they stay
//! detached. In the shared database the rows use the desktop app's format, so
//! either app settles the other's journal.
use super::{shared::has_table, Session, Store};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// One session as it was before removal: src-tauri's `SessionBeforeRemoval`,
/// plus the native agent settings, which the desktop app ignores.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Before {
    id: String,
    cwd: String,
    #[serde(default)]
    worktree_cwd: Option<String>,
    #[serde(default)]
    branch: Option<String>,
    #[serde(default)]
    provider_session_id: Option<String>,
    #[serde(default)]
    context_used: Option<i64>,
    #[serde(default)]
    context_window: Option<i64>,
    #[serde(default)]
    in_flight_cwd: Option<String>,
    #[serde(default)]
    in_flight_sort_index: Option<i64>,
    detached_cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    native_settings: Option<String>,
}

/// The sessions columns a desktop journal entry restores.
const JOURNAL_COLUMNS: [&str; 7] = [
    "cwd",
    "worktree_cwd",
    "branch",
    "provider_session_id",
    "context_used",
    "context_window",
    "worktree_removed",
];

fn sql<T>(result: rusqlite::Result<T>) -> Result<T, String> {
    result.map_err(|e| e.to_string())
}

/// The journal's key for a worktree, with `/` as the desktop app writes it.
fn journal_key(path: &str) -> String {
    crate::scm::path_to_js(Path::new(path.trim()))
}

impl Store {
    fn removal_journal(&self) -> Result<bool, String> {
        if !has_table(&self.conn, "worktree_removals")? {
            return Ok(false);
        }
        Ok(match &self.shared {
            Some(shared) => {
                !shared.is_read_only()
                    && JOURNAL_COLUMNS
                        .iter()
                        .all(|column| shared.has_column(column))
                    && has_table(&self.conn, "in_flight_sessions")?
            }
            None => true,
        })
    }

    /// The sessions whose working copy is inside `path`, as `detach_worktree`
    /// chooses them, with what detaching changes.
    fn removal_snapshot(&self, path: &str, main: &str) -> Result<Vec<Before>, String> {
        let mut out = Vec::new();
        let sessions: Vec<Session> = self.local_sessions()?;
        for session in sessions {
            let settings = self.agent_settings(session.id)?.unwrap_or_default();
            let execution = settings.worktree_cwd.as_deref().unwrap_or(&session.cwd);
            if !crate::files::is_equal_or_inside(execution, path) {
                continue;
            }
            let native_settings = self.setting(&format!("agent:{}", session.id))?;
            let detached = |cwd: &str| {
                if crate::files::is_equal_or_inside(cwd, path) {
                    main.to_owned()
                } else {
                    cwd.to_owned()
                }
            };
            out.push(if self.shared.is_some() {
                let id = self.persisted_session_id(session.id)?;
                let mut before = sql(self.conn.query_row(
                    "SELECT s.cwd, s.worktree_cwd, s.branch, s.provider_session_id,
                        s.context_used, s.context_window, f.cwd, f.sort_index
                     FROM sessions s LEFT JOIN in_flight_sessions f ON f.session_id = s.id
                     WHERE s.id = ?1",
                    [&id],
                    |row| {
                        Ok(Before {
                            id: id.clone(),
                            cwd: row.get(0)?,
                            worktree_cwd: row.get(1)?,
                            branch: row.get(2)?,
                            provider_session_id: row.get(3)?,
                            context_used: row.get(4)?,
                            context_window: row.get(5)?,
                            in_flight_cwd: row.get(6)?,
                            in_flight_sort_index: row.get(7)?,
                            detached_cwd: String::new(),
                            native_settings: None,
                        })
                    },
                ))?;
                before.detached_cwd = detached(&before.cwd);
                before.native_settings = native_settings;
                before
            } else {
                Before {
                    id: session.id.to_string(),
                    cwd: session.cwd.clone(),
                    worktree_cwd: settings.worktree_cwd.clone(),
                    branch: None,
                    provider_session_id: session.provider_id.clone(),
                    context_used: None,
                    context_window: None,
                    in_flight_cwd: None,
                    in_flight_sort_index: None,
                    detached_cwd: detached(&session.cwd),
                    native_settings,
                }
            });
        }
        Ok(out)
    }

    /// Journal the sessions that use the worktree at `path`, then detach them
    /// onto `main` (see [`Store::detach_worktree`]). Call before Git removes
    /// it, and [`Store::finish_worktree_removal`] after.
    pub fn begin_worktree_removal(
        &self,
        path: &str,
        main: &str,
    ) -> Result<Vec<(Session, crate::agent::Settings)>, String> {
        if self.removal_journal()? {
            // An earlier attempt's journal is settled first, as on startup.
            self.settle_worktree_removal(path)?;
            let before = self.removal_snapshot(path, main)?;
            sql(self.conn.execute(
                "INSERT INTO worktree_removals (path, sessions_json) VALUES (?1, ?2)",
                params![
                    journal_key(path),
                    serde_json::to_string(&before).map_err(|e| e.to_string())?
                ],
            ))?;
        }
        // A crash before this point leaves the sessions as they were, which
        // settling the journal also leaves alone.
        self.detach_worktree(path, main)
    }

    /// Drop the journal of a removal that finished. With `restore`, Git
    /// failed: the sessions get back the working copy they had, unless they
    /// were reattached or changed since.
    pub fn finish_worktree_removal(&self, path: &str, restore: bool) -> Result<(), String> {
        if !self.removal_journal()? {
            return Ok(());
        }
        let key = journal_key(path);
        let Some(raw) = sql(self
            .conn
            .query_row(
                "SELECT sessions_json FROM worktree_removals WHERE path = ?1",
                [&key],
                |row| row.get::<_, String>(0),
            )
            .optional())?
        else {
            return Ok(());
        };
        if restore {
            let before: Vec<Before> = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
            for session in &before {
                self.restore_detached(session)?;
            }
        }
        sql(self
            .conn
            .execute("DELETE FROM worktree_removals WHERE path = ?1", [&key]))?;
        Ok(())
    }

    /// Settle every journal a crash left behind. Runs when the store opens.
    pub fn reconcile_worktree_removals(&self) -> Result<(), String> {
        if !self.removal_journal()? {
            return Ok(());
        }
        let paths = sql(
            sql(self.conn.prepare("SELECT path FROM worktree_removals"))?
                .query_map([], |row| row.get::<_, String>(0))
                .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>()),
        )?;
        for path in paths {
            self.settle_worktree_removal(&path)?;
        }
        Ok(())
    }

    /// A surviving Git link means removal did not finish. If the link is
    /// gone, the detached sessions are the final state.
    fn settle_worktree_removal(&self, path: &str) -> Result<(), String> {
        let unfinished = Path::new(path)
            .join(".git")
            .try_exists()
            .map_err(|e| e.to_string())?;
        self.finish_worktree_removal(path, unfinished)
    }

    fn restore_detached(&self, before: &Before) -> Result<(), String> {
        let restored = if self.shared.is_some() {
            let changed = sql(self.conn.execute(
                "UPDATE sessions SET cwd = ?2, worktree_cwd = ?3, branch = ?4,
                   provider_session_id = ?5, context_used = ?6, context_window = ?7,
                   worktree_removed = 0
                 WHERE id = ?1 AND worktree_removed = 1 AND cwd = ?8 AND worktree_cwd = ?9",
                params![
                    before.id,
                    before.cwd,
                    before.worktree_cwd,
                    before.branch,
                    before.provider_session_id,
                    before.context_used,
                    before.context_window,
                    before.detached_cwd,
                    before
                        .worktree_cwd
                        .as_deref()
                        .filter(|cwd| !cwd.is_empty())
                        .unwrap_or(&before.cwd)
                ],
            ))?;
            if changed > 0 {
                if let (Some(cwd), Some(index)) =
                    (&before.in_flight_cwd, before.in_flight_sort_index)
                {
                    sql(self.conn.execute(
                        "INSERT OR REPLACE INTO in_flight_sessions (session_id, cwd, sort_index) VALUES (?1, ?2, ?3)",
                        params![before.id, cwd, index],
                    ))?;
                }
            }
            (changed > 0)
                .then(|| self.resolve_existing_session_id(&before.id))
                .flatten()
        } else {
            let Ok(id) = before.id.parse::<i64>() else {
                return Ok(());
            };
            let detached = self
                .agent_settings(id)?
                .is_some_and(|settings| settings.worktree_removed);
            let changed = detached
                && sql(self.conn.execute(
                    "UPDATE native_sessions SET cwd = ?2, provider_id = ?3 WHERE id = ?1 AND cwd = ?4",
                    params![id, before.cwd, before.provider_session_id, before.detached_cwd],
                ))? > 0;
            changed.then_some(id)
        };
        match (restored, &before.native_settings) {
            (Some(id), Some(settings)) => self.save_setting(&format!("agent:{id}"), settings)?,
            // Settings detaching created; the shared columns already say
            // the worktree is back.
            (Some(id), None) if self.shared.is_none() => {
                sql(self.conn.execute(
                    "DELETE FROM native_settings WHERE key = ?1",
                    [format!("agent:{id}")],
                ))?;
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
