//! Agent teams in the shared desktop database: the tables the Tauri app
//! restores on every open, Swarm runs (src-tauri/src/swarm.rs) and the
//! Orchestrator/Swarm sidebar index (src-tauri/src/session_store.rs), so a
//! team started in either app is listed the same way by both.
//!
//! The Swarm JSON is owned by the engine; this module stores, indexes and
//! retires members in it and decides nothing about how a swarm runs.
use super::{shared::has_table, Store};
use crate::orchestration::{Summary, SummaryTask};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

/// src-tauri/src/swarm.rs MAX_STATE.
pub const MAX_SWARM_STATE: usize = 8_000_000;

/// The first schema version whose files both apps open without migration.
const SHARED_VERSION: i64 = 19;

/// Native additions stay separate from the historical desktop DDL.
const NATIVE_TABLES: &str = "CREATE TABLE IF NOT EXISTS workspace_boundaries (
    session_id TEXT PRIMARY KEY, turn TEXT NOT NULL, settled INTEGER NOT NULL, revision INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS workspace_intents (
    session_id TEXT NOT NULL, request_id TEXT NOT NULL, status TEXT NOT NULL, payload TEXT NOT NULL,
    PRIMARY KEY(session_id,request_id));
CREATE TABLE IF NOT EXISTS checkout_ownership (
    session_id TEXT PRIMARY KEY, summary TEXT NOT NULL);";

const SEARCH_TABLES: &str = "CREATE TABLE IF NOT EXISTS session_search_budget (
    id INTEGER PRIMARY KEY CHECK(id=1), used_bytes INTEGER NOT NULL);
INSERT OR IGNORE INTO session_search_budget VALUES(1,0);
CREATE TABLE IF NOT EXISTS session_search_text (
    id INTEGER PRIMARY KEY,
    session_id TEXT UNIQUE NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    updated_at INTEGER,
    short_filter BLOB NOT NULL);
CREATE INDEX IF NOT EXISTS session_search_text_sync_idx
    ON session_search_text(session_id,updated_at);
CREATE VIRTUAL TABLE IF NOT EXISTS session_search_fts USING fts5(
    body, content='', contentless_delete=1, detail=none, tokenize='trigram case_sensitive 1');
CREATE TRIGGER IF NOT EXISTS session_search_text_ad AFTER DELETE ON session_search_text BEGIN
    DELETE FROM session_search_fts WHERE rowid=old.id;
END;
CREATE TRIGGER IF NOT EXISTS session_search_dirty AFTER UPDATE OF blocks_json ON sessions BEGIN
    UPDATE session_search_text SET updated_at=NULL WHERE session_id=new.id AND updated_at IS NOT NULL;
END;";

const TEAM_TABLES: &str = "CREATE TABLE IF NOT EXISTS worktree_removals (
   path TEXT PRIMARY KEY,
   sessions_json TEXT NOT NULL
 );
 CREATE TABLE IF NOT EXISTS orchestration_runs (lead_id TEXT PRIMARY KEY, state TEXT NOT NULL);
 CREATE TABLE IF NOT EXISTS orchestration_sidebar (lead_id TEXT PRIMARY KEY, summary TEXT NOT NULL);
 CREATE TABLE IF NOT EXISTS orchestration_workers (session_id TEXT PRIMARY KEY, lead_id TEXT NOT NULL);
 CREATE TABLE IF NOT EXISTS swarm_runs (
   id TEXT PRIMARY KEY,
   lead_id TEXT NOT NULL,
   state TEXT NOT NULL,
   updated_at INTEGER NOT NULL
 );
 CREATE INDEX IF NOT EXISTS swarm_runs_lead ON swarm_runs(lead_id, updated_at);";

const LEGACY_INBOX_INDEX: &str = "CREATE INDEX IF NOT EXISTS sessions_legacy_inbox
 ON sessions (id) WHERE inbox_ask IS NOT NULL;";

/// Usage statistics filter `sessions` by `updated_at >= ?1` before reading
/// `blocks_json` or joining `mono_blocks`.
const UPDATED_AT_INDEX: &str =
    "CREATE INDEX IF NOT EXISTS sessions_updated_at_idx ON sessions (updated_at);";

/// Onboarding history import deduplicates `sessions` by `(harness, provider_session_id)`
/// for non-null provider sessions.
pub(crate) const HARNESS_PROVIDER_SESSION_INDEX: &str =
    "CREATE INDEX IF NOT EXISTS idx_sessions_harness_provider_session_id ON sessions (harness, provider_session_id) WHERE provider_session_id IS NOT NULL;";

/// Unscoped search pins this index with `INDEXED BY`.
const COVER_INDEX: &str = "CREATE INDEX IF NOT EXISTS sessions_cwd_cover_idx
   ON sessions (cwd, has_user_message, updated_at DESC, id, harness,
                model, runtime_mode, title, provider_session_id,
                created_at, branch, archived, pinned,
                linked_work_item_json, worktree_cwd, worktree_removed,
                is_draft, automation_id, sidebar_hidden);";
const COVER_COLUMNS: [&str; 19] = [
    "cwd",
    "has_user_message",
    "updated_at",
    "id",
    "harness",
    "model",
    "runtime_mode",
    "title",
    "provider_session_id",
    "created_at",
    "branch",
    "archived",
    "pinned",
    "linked_work_item_json",
    "worktree_cwd",
    "worktree_removed",
    "is_draft",
    "automation_id",
    "sidebar_hidden",
];

fn sql<T>(result: rusqlite::Result<T>) -> Result<T, String> {
    result.map_err(|e| e.to_string())
}

/// src-tauri/src/session_store.rs validate_id.
pub fn validate_id(value: &str, label: &str) -> Result<(), String> {
    if value.is_empty()
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(format!("Invalid {label} id"));
    }
    Ok(())
}

fn now_millis() -> i64 {
    crate::time::now_ms().min(i64::MAX as u64) as i64
}

fn recorded_version(conn: &Connection) -> Result<Option<i64>, String> {
    if !has_table(conn, "schema_migrations")? {
        return Ok(None);
    }
    sql(
        conn.query_row("SELECT MAX(version) FROM schema_migrations", [], |r| {
            r.get(0)
        }),
    )
}

/// Restore the tables and indexes the Tauri app recreates on every open, on a
/// desktop database it has already brought to the shared version. Idempotent;
/// never changes schema_migrations or existing rows. An older file is left as
/// it is: the desktop app migrates it, and GPUI only reads what is there.
pub(super) fn ensure_shared_schema(
    conn: &Connection,
    columns: &std::collections::HashSet<String>,
) -> Result<(), String> {
    if recorded_version(conn)?.is_none_or(|version| version < SHARED_VERSION) {
        return Ok(());
    }
    let indexed = has_table(conn, "orchestration_sidebar")?;
    let tx = sql(conn.unchecked_transaction())?;
    sql(tx.execute_batch(TEAM_TABLES))?;
    sql(tx.execute_batch(NATIVE_TABLES))?;
    // Discard only the obsolete derived plaintext cache from preview builds.
    if sql(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('session_search_text') WHERE name='body')",
        [],
        |r| r.get::<_, bool>(0),
    ))? {
        sql(tx.execute_batch(
            "DROP TABLE IF EXISTS session_search_fts; DROP TABLE session_search_text;",
        ))?;
    }
    sql(tx.execute_batch(SEARCH_TABLES))?;
    if columns.contains("inbox_ask") {
        sql(tx.execute_batch(LEGACY_INBOX_INDEX))?;
    }
    if COVER_COLUMNS.iter().all(|column| columns.contains(*column)) {
        sql(tx.execute_batch(COVER_INDEX))?;
    }
    // Older native seeds created the index the desktop app drops at v8.
    sql(tx.execute_batch("DROP INDEX IF EXISTS sessions_cwd_updated_idx;"))?;
    if !indexed {
        // session_store.rs ensure_orchestration_history: the one-time pass
        // that indexes runs and workers saved before the sidebar table
        // existed. Creating the table here must not skip it.
        sql(index_history(&tx))?;
    }
    sql(tx.commit())?;
    if columns.contains("updated_at") {
        if let Err(error) = create_nonblocking_index(conn, UPDATED_AT_INDEX) {
            eprintln!("Statistics stay slower until the next launch adds their index: {error}");
        }
    }
    if columns.contains("harness") && columns.contains("provider_session_id") {
        if let Err(error) = create_nonblocking_index(conn, HARNESS_PROVIDER_SESSION_INDEX) {
            eprintln!(
                "Onboarding history import stays slower until the next launch adds its index: {error}"
            );
        }
    }
    Ok(())
}

/// Performance-only indexes must not keep the database closed. Each runs on its
/// own, after the required schema is committed, and does not wait for another
/// connection's write: the next open tries again.
fn create_nonblocking_index(conn: &Connection, ddl: &str) -> rusqlite::Result<()> {
    let wait: u32 = conn.query_row("PRAGMA busy_timeout", [], |row| row.get(0))?;
    conn.busy_timeout(std::time::Duration::ZERO)?;
    let created = conn.execute_batch(ddl);
    conn.busy_timeout(std::time::Duration::from_millis(wait.into()))?;
    created
}

/// Native prototype databases keep the same tables beside native_*.
pub(super) fn ensure_tables(conn: &Connection) -> Result<(), String> {
    sql(conn.execute_batch(TEAM_TABLES))?;
    sql(conn.execute_batch(NATIVE_TABLES))
}

fn index_history(conn: &Connection) -> rusqlite::Result<()> {
    let runs = conn
        .prepare("SELECT lead_id, state FROM orchestration_runs")?
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (lead, state) in runs {
        if let Ok(run) = serde_json::from_str::<Value>(&state) {
            index_orchestration(conn, &lead, &run)?;
        }
    }
    let workers = conn
        .prepare(
            "SELECT id, blocks_json FROM sessions WHERE blocks_json LIKE '%orchestrationLeadId%'",
        )?
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, blocks) in workers {
        let Ok(Value::Array(blocks)) = serde_json::from_str::<Value>(&blocks) else {
            continue;
        };
        if let Some(lead) = blocks
            .iter()
            .find(|block| block["role"] == "user" && block["orchestrationLeadId"].is_string())
            .and_then(|block| block["orchestrationLeadId"].as_str())
        {
            remember_worker(conn, &id, lead)?;
        }
    }
    Ok(())
}

fn remember_worker(conn: &Connection, id: &str, lead: &str) -> rusqlite::Result<()> {
    if id != lead && validate_id(id, "Worker").is_ok() && validate_id(lead, "Lead").is_ok() {
        // Keep earlier workers indexed when a lead starts a subsequent run.
        conn.execute(
            "INSERT OR IGNORE INTO orchestration_workers(session_id, lead_id) VALUES (?1, ?2)",
            params![id, lead],
        )?;
    }
    Ok(())
}

fn upsert_sidebar(conn: &Connection, lead: &str, summary: &Value) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO orchestration_sidebar(lead_id, summary) VALUES (?1, ?2)
         ON CONFLICT(lead_id) DO UPDATE SET summary = excluded.summary",
        params![lead, summary.to_string()],
    )?;
    Ok(())
}

/// session_store.rs index_orchestration, for a Tauri orchestration run.
fn index_orchestration(conn: &Connection, lead: &str, run: &Value) -> rusqlite::Result<()> {
    let Some(tasks) = run["tasks"].as_array() else {
        return Ok(());
    };
    let mut summaries = Vec::new();
    for task in tasks {
        let Some(id) = task["sessionId"].as_str() else {
            continue;
        };
        remember_worker(conn, id, lead)?;
        summaries.push(json!({
            "sessionId": id, "title": task["title"], "harness": task["harness"],
            "model": task["model"], "status": task["status"],
        }));
    }
    upsert_sidebar(
        conn,
        lead,
        &json!({ "status": run["status"], "tasks": summaries }),
    )
}

/// swarm.rs member_status: a member's state in the sidebar's task vocabulary.
fn member_status(member: &Value) -> &'static str {
    match member["state"].as_str() {
        Some("running" | "merging") => "running",
        Some("stopping") => "cancelling",
        Some("retired") => "cancelled",
        Some("stopped") => match member["stoppedBy"].as_str() {
            Some("boundary") => "blocked",
            Some("failure") => "failed",
            _ => "interrupted",
        },
        _ => "completed",
    }
}

/// swarm.rs index: the sidebar shows a lead's latest team and hides members
/// as chats.
fn index_swarm(conn: &Connection, lead: &str, run: &Value) -> rusqlite::Result<()> {
    let mut tasks = Vec::new();
    for member in run["members"].as_array().into_iter().flatten() {
        let Some(id) = member["sessionId"].as_str() else {
            continue;
        };
        if id != lead && validate_id(id, "Member").is_ok() {
            conn.execute(
                "INSERT OR IGNORE INTO orchestration_workers(session_id, lead_id) VALUES (?1, ?2)",
                params![id, lead],
            )?;
        }
        tasks.push(json!({
            "sessionId": id, "title": member["name"], "harness": member["harness"],
            "model": member["model"], "status": member_status(member),
        }));
    }
    upsert_sidebar(
        conn,
        lead,
        &json!({ "status": run["status"], "swarm": true, "tasks": tasks }),
    )
}

/// swarm.rs save: one swarm's JSON document, owned by its lead.
pub(super) fn save_swarm(
    conn: &Connection,
    id: &str,
    lead: &str,
    state: &str,
) -> Result<(), String> {
    validate_id(id, "Swarm")?;
    validate_id(lead, "Lead")?;
    if state.len() > MAX_SWARM_STATE {
        return Err("The swarm is too large to save".into());
    }
    let run: Value = serde_json::from_str(state).map_err(|_| "Invalid swarm state")?;
    if run["id"] != id || run["leadId"] != lead {
        return Err("Swarm state does not match its id".into());
    }
    if !has_table(conn, "swarm_runs")? {
        return Err(
            "This Natsu database is too old for Swarm. Open it once in the Natsu desktop app to upgrade it."
                .into(),
        );
    }
    let tx = sql(conn.unchecked_transaction())?;
    let owner: Option<String> = sql(tx
        .query_row(
            "SELECT lead_id FROM swarm_runs WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional())?;
    if owner.is_some_and(|owner| owner != lead) {
        return Err("This swarm belongs to another lead".into());
    }
    sql(tx.execute(
        "INSERT INTO swarm_runs(id, lead_id, state, updated_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(id) DO UPDATE SET state = excluded.state, updated_at = excluded.updated_at",
        params![id, lead, state, now_millis()],
    ))?;
    sql(index_swarm(&tx, lead, &run))?;
    sql(tx.commit())
}

/// swarm.rs list: a lead's swarms, oldest first.
pub(super) fn list_swarms(conn: &Connection, lead: &str) -> Result<Vec<String>, String> {
    validate_id(lead, "Lead")?;
    if !has_table(conn, "swarm_runs")? {
        return Ok(Vec::new());
    }
    let mut statement = sql(
        conn.prepare("SELECT state FROM swarm_runs WHERE lead_id = ?1 ORDER BY updated_at, id")
    )?;
    let rows = sql(statement.query_map([lead], |row| row.get(0)))?;
    sql(rows.collect::<rusqlite::Result<Vec<String>>>())
}

/// swarm.rs forget_session: a lead takes its swarms with it, and a member is
/// retired in the swarms it belonged to.
fn forget_swarm_session(conn: &Connection, session_id: &str) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM swarm_runs WHERE lead_id = ?1", [session_id])?;
    let pattern = format!("%{session_id}%");
    let rows = conn
        .prepare("SELECT id, lead_id, state FROM swarm_runs WHERE state LIKE ?1")?
        .query_map([pattern], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, lead, raw) in rows {
        let Ok(mut run) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let mut changed = false;
        for member in run["members"].as_array_mut().into_iter().flatten() {
            if member["sessionId"] == session_id && member["state"] != "retired" {
                member["state"] = json!("retired");
                if let Some(member) = member.as_object_mut() {
                    member.remove("turn");
                }
                changed = true;
            }
        }
        if changed {
            conn.execute(
                "UPDATE swarm_runs SET state = ?1 WHERE id = ?2",
                params![run.to_string(), id],
            )?;
            index_swarm(conn, &lead, &run)?;
        }
    }
    Ok(())
}

fn json_column(conn: &Connection, query: &str, id: &str) -> rusqlite::Result<Option<Value>> {
    Ok(conn
        .query_row(query, [id], |row| row.get::<_, String>(0))
        .optional()?
        .and_then(|raw| serde_json::from_str(&raw).ok()))
}

/// The team part of session_store.rs delete_session, run inside the caller's
/// transaction before the session row is removed. Tables an older desktop
/// database lacks are skipped.
pub(super) fn forget_session(conn: &Connection, session_id: &str) -> Result<(), String> {
    let has = |table| has_table(conn, table);
    if has("workspace_boundaries")? {
        sql(conn.execute(
            "DELETE FROM workspace_boundaries WHERE session_id=?1",
            [session_id],
        ))?;
    }
    if has("workspace_intents")? {
        sql(conn.execute(
            "DELETE FROM workspace_intents WHERE session_id=?1",
            [session_id],
        ))?;
    }
    if has("checkout_ownership")? {
        sql(conn.execute(
            "DELETE FROM checkout_ownership WHERE session_id=?1",
            [session_id],
        ))?;
    }
    let workers_table = has("orchestration_workers")?;
    let parent: Option<String> = if workers_table {
        sql(conn
            .query_row(
                "SELECT lead_id FROM orchestration_workers WHERE session_id = ?1",
                [session_id],
                |row| row.get(0),
            )
            .optional())?
    } else {
        None
    };
    if workers_table && has("sessions")? {
        // Ownership is also carried in transcripts for older clients. Release
        // it with the index so reopening a worker stays detached.
        let workers = sql(sql(conn.prepare(
            "SELECT id, blocks_json FROM sessions WHERE id IN
             (SELECT session_id FROM orchestration_workers WHERE lead_id = ?1)",
        ))?
        .query_map([session_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>()))?;
        for (id, raw) in workers {
            let Ok(mut blocks) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            let mut changed = false;
            for block in blocks.as_array_mut().into_iter().flatten() {
                if block["orchestrationLeadId"] == session_id {
                    if let Some(block) = block.as_object_mut() {
                        block.remove("orchestrationLeadId");
                        changed = true;
                    }
                }
            }
            if changed {
                sql(conn.execute(
                    "UPDATE sessions SET blocks_json = ?1 WHERE id = ?2",
                    params![blocks.to_string(), id],
                ))?;
            }
        }
        // A long worker chat keeps its blocks as rows instead.
        if has("mono_blocks")? {
            sql(conn.execute(
                "UPDATE mono_blocks SET block_json = json_remove(block_json, '$.orchestrationLeadId')
                 WHERE session_id IN (SELECT session_id FROM orchestration_workers WHERE lead_id = ?1)
                 AND is_user = 1 AND block_json ->> '$.orchestrationLeadId' = ?1",
                [session_id],
            ))?;
        }
    }
    let runs_table = has("orchestration_runs")?;
    let sidebar_table = has("orchestration_sidebar")?;
    if runs_table {
        sql(conn.execute(
            "DELETE FROM orchestration_runs WHERE lead_id = ?1",
            [session_id],
        ))?;
    }
    if sidebar_table {
        sql(conn.execute(
            "DELETE FROM orchestration_sidebar WHERE lead_id = ?1",
            [session_id],
        ))?;
    }
    if let Some(parent) = parent.filter(|id| id != session_id) {
        let run = if runs_table {
            sql(json_column(
                conn,
                "SELECT state FROM orchestration_runs WHERE lead_id = ?1",
                &parent,
            ))?
        } else {
            None
        };
        if let Some(mut run) = run {
            if remove_task(&mut run, session_id) {
                sql(conn.execute(
                    "UPDATE orchestration_runs SET state = ?1 WHERE lead_id = ?2",
                    params![run.to_string(), parent],
                ))?;
                sql(index_orchestration(conn, &parent, &run))?;
            }
        }
        // Also summaries left by a client without a run record (GPUI).
        let summary = if sidebar_table {
            sql(json_column(
                conn,
                "SELECT summary FROM orchestration_sidebar WHERE lead_id = ?1",
                &parent,
            ))?
        } else {
            None
        };
        if let Some(mut summary) = summary {
            if let Some(tasks) = summary["tasks"].as_array_mut() {
                tasks.retain(|task| task["sessionId"] != session_id);
            }
            sql(conn.execute(
                "UPDATE orchestration_sidebar SET summary = ?1 WHERE lead_id = ?2",
                params![summary.to_string(), parent],
            ))?;
        }
    }
    if has("swarm_runs")? {
        sql(forget_swarm_session(conn, session_id))?;
    }
    // A native store keeps the lead's unstarted plan card beside its rows; a
    // shared one keeps it in the sidecar (`Store::forget_swarm_card`).
    if has("native_settings")? {
        sql(conn.execute(
            "DELETE FROM native_settings WHERE key = ?1",
            [swarm_card_key(session_id)],
        ))?;
    }
    if workers_table {
        sql(conn.execute(
            "DELETE FROM orchestration_workers WHERE session_id = ?1 OR lead_id = ?1",
            [session_id],
        ))?;
    }
    Ok(())
}

/// Drop a deleted worker from its lead's Tauri run; true when it was there.
fn remove_task(run: &mut Value, session_id: &str) -> bool {
    let Some(tasks) = run["tasks"].as_array_mut() else {
        return false;
    };
    let ids: Vec<String> = tasks
        .iter()
        .filter(|task| task["sessionId"] == session_id)
        .filter_map(|task| task["id"].as_str().map(str::to_string))
        .collect();
    let before = tasks.len();
    tasks.retain(|task| task["sessionId"] != session_id);
    if before == tasks.len() {
        return false;
    }
    for task in tasks {
        if let Some(deps) = task["dependsOn"].as_array_mut() {
            deps.retain(|dep| !ids.iter().any(|id| dep == id));
        }
        // Removing a prerequisite must not release queued work.
        if matches!(
            task["status"].as_str(),
            Some("queued" | "running" | "cancelling")
        ) {
            task["status"] = json!("cancelled");
            task["accepted"] = json!(false);
            task["delivered"] = json!(true);
        }
    }
    if matches!(run["status"].as_str(), Some("active" | "paused")) {
        run["status"] = json!("stopped");
        run["error"] = json!("A worker conversation was deleted. Start a new run to continue.");
    }
    run["requests"] = json!({});
    true
}

/// The key of a lead's unstarted Swarm plan card in the app's settings (the
/// GPUI card's `swarm_card_key`).
fn swarm_card_key(lead: &str) -> String {
    format!("natsu.swarm.card:{lead}")
}

impl Store {
    /// Create a swarm member's session under the ID the engine gave it, or
    /// return the one an earlier attempt created (`true` when new). A shared
    /// store uses that ID as the row's own, as the desktop app does; a native
    /// store keeps a numeric row and remembers which member it belongs to.
    pub fn create_team_session(
        &self,
        id: &str,
        provider: &str,
        cwd: &str,
    ) -> Result<(super::Session, bool), String> {
        validate_id(id, "Member")?;
        if self.shared.is_some() {
            return self.shared_create_named(provider, cwd, id);
        }
        if let Some(existing) = self.team_session(id) {
            return self
                .sessions()?
                .into_iter()
                .find(|session| session.id == existing)
                .map(|session| (session, false))
                .ok_or_else(|| "The member's session was removed".into());
        }
        let transaction = sql(self.conn.unchecked_transaction())?;
        let session = self.create(provider, cwd)?;
        self.save_setting(&format!("team-session:{id}"), &session.id.to_string())?;
        sql(transaction.commit())?;
        Ok((session, true))
    }

    /// The handle of a lead or member session by its persisted (engine) ID,
    /// if the session still exists.
    pub fn team_session(&self, id: &str) -> Option<i64> {
        if self.shared.is_some() {
            return self.resolve_existing_session_id(id);
        }
        let handle = match self.setting(&format!("team-session:{id}")).ok()? {
            Some(raw) => raw.parse().ok()?,
            None => id.parse().ok()?,
        };
        self.team_session_exists(handle)
            .unwrap_or(false)
            .then_some(handle)
    }

    /// Drop a deleted lead's unstarted plan card. A native store already
    /// removed it with the session; the shared sidecar is cleared here.
    pub fn forget_swarm_card(&self, lead: &str) -> Result<(), String> {
        let key = swarm_card_key(lead);
        if self.setting(&key)?.is_some_and(|value| !value.is_empty()) {
            // The sidecar has no delete; an empty card reads as none.
            self.save_setting(&key, "")?;
        }
        Ok(())
    }

    /// Save a swarm's JSON document (`swarm_save`). `id` and `lead` are
    /// persisted ids (see [`Store::persisted_session_id`]); the document's
    /// `id`/`leadId` must match, it may be at most [`MAX_SWARM_STATE`] bytes,
    /// and an existing swarm keeps its lead. Also indexes its members for the
    /// shared sidebar.
    pub fn save_swarm(&self, id: &str, lead: &str, state: &str) -> Result<(), String> {
        if self.shared.is_some() {
            self.shared_writable()?;
        }
        save_swarm(&self.conn, id, lead, state)
    }

    /// A lead's swarm JSON documents, oldest first (`swarm_list`).
    pub fn swarms(&self, lead: &str) -> Result<Vec<String>, String> {
        list_swarms(&self.conn, lead)
    }

    /// The sidebar row this summary writes, in the desktop app's format.
    fn sidebar_summary(&self, summary: &Summary) -> Value {
        let tasks: Vec<Value> = summary
            .tasks
            .iter()
            .filter_map(|task| {
                let id = self.persisted_session_id(task.session?).ok()?;
                Some(json!({
                    "sessionId": id, "title": task.title, "harness": task.provider,
                    "model": task.model.clone().unwrap_or_default(), "status": task.status,
                }))
            })
            .collect();
        let status = if summary.live { "active" } else { "finished" };
        if summary.swarm {
            json!({ "status": status, "swarm": true, "tasks": tasks })
        } else {
            json!({ "status": status, "tasks": tasks })
        }
    }

    /// Index a native Orchestrator summary the way the desktop app indexes
    /// its runs: workers leave the chat list and the lead lists them.
    pub(super) fn index_orchestration_summary(
        &self,
        lead: i64,
        summary: &Summary,
    ) -> Result<(), String> {
        if (self.shared.is_some() && self.shared_writable().is_err())
            || !has_table(&self.conn, "orchestration_sidebar")?
        {
            return Ok(());
        }
        let lead = self.persisted_session_id(lead)?;
        let value = self.sidebar_summary(summary);
        let tx = sql(self.conn.unchecked_transaction())?;
        for task in value["tasks"].as_array().into_iter().flatten() {
            if let Some(id) = task["sessionId"].as_str() {
                sql(remember_worker(&tx, id, &lead))?;
            }
        }
        sql(upsert_sidebar(&tx, &lead, &value))?;
        sql(tx.commit())
    }

    /// Whether a lead or worker still exists: a summary saved before it was
    /// deleted, here or by the desktop app while this one was closed, must
    /// not bring it back.
    pub(super) fn team_session_exists(&self, id: i64) -> Result<bool, String> {
        if self.remote_session(id)?.is_some() {
            return Ok(true);
        }
        let (query, id) = if self.shared.is_some() {
            let Ok(original) = self.persisted_session_id(id) else {
                return Ok(false);
            };
            (
                "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?1)",
                original,
            )
        } else {
            (
                "SELECT EXISTS(SELECT 1 FROM native_sessions WHERE id = ?1)",
                id.to_string(),
            )
        };
        sql(self.conn.query_row(query, [id], |row| row.get(0)))
    }

    /// The workers whose transcripts name `lead` (see [`forget_session`]).
    pub(super) fn transcript_workers(&self, lead: &str) -> Result<Vec<String>, String> {
        if !has_table(&self.conn, "orchestration_workers")? {
            return Ok(Vec::new());
        }
        sql(sql(self
            .conn
            .prepare("SELECT session_id FROM orchestration_workers WHERE lead_id = ?1"))?
        .query_map([lead], |row| row.get(0))
        .and_then(|rows| rows.collect()))
    }

    fn team_handle(&self, id: &str) -> Option<i64> {
        self.team_session(id)
    }

    /// Persisted worker-to-lead links from `orchestration_workers`, covering
    /// both active and earlier Orchestrator/Swarm runs before their cards hydrate.
    pub fn orchestration_workers(&self) -> Result<std::collections::HashMap<i64, i64>, String> {
        if !has_table(&self.conn, "orchestration_workers")? {
            return Ok(std::collections::HashMap::new());
        }
        let rows = sql(sql(self
            .conn
            .prepare("SELECT session_id, lead_id FROM orchestration_workers"))?
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>()))?;
        let mut out = std::collections::HashMap::new();
        for (worker, lead) in rows {
            if let (Some(worker), Some(lead)) = (self.team_handle(&worker), self.team_handle(&lead))
            {
                if worker != lead {
                    out.insert(worker, lead);
                }
            }
        }
        Ok(out)
    }

    /// Merge the shared sidebar index into the native summaries. A native
    /// summary wins only while the index still holds what it wrote; a run
    /// the desktop app indexed later replaces it.
    pub(super) fn merge_sidebar_summaries(
        &self,
        summaries: &mut std::collections::HashMap<i64, Summary>,
    ) -> Result<(), String> {
        if !has_table(&self.conn, "orchestration_sidebar")? {
            return Ok(());
        }
        let rows = sql(sql(self
            .conn
            .prepare("SELECT lead_id, summary FROM orchestration_sidebar"))?
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>()))?;
        for (lead, raw) in rows {
            let (Some(lead), Ok(value)) =
                (self.team_handle(&lead), serde_json::from_str::<Value>(&raw))
            else {
                continue;
            };
            if summaries
                .get(&lead)
                .is_some_and(|saved| self.sidebar_summary(saved) == value)
            {
                continue;
            }
            let tasks = value["tasks"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|task| SummaryTask {
                    session: task["sessionId"]
                        .as_str()
                        .and_then(|id| self.team_handle(id)),
                    title: task["title"].as_str().unwrap_or_default().into(),
                    provider: task["harness"].as_str().unwrap_or_default().into(),
                    model: task["model"]
                        .as_str()
                        .filter(|model| !model.is_empty())
                        .map(str::to_owned),
                    status: task["status"].as_str().unwrap_or("completed").into(),
                })
                .collect();
            let swarm = value["swarm"].as_bool().unwrap_or(false);
            // A saved row outlives its run: the run is not live after a restart.
            summaries.insert(
                lead,
                Summary {
                    tasks,
                    live: false,
                    swarm,
                },
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod member_session_tests {
    use super::*;

    #[test]
    fn members_keep_their_engine_ids_and_deleted_leads_drop_their_plan_card() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("native.db")).unwrap();
        let (member, created) = store
            .create_team_session("member-1", "codex", "/repo")
            .unwrap();
        assert!(created);
        let (again, created) = store
            .create_team_session("member-1", "codex", "/repo")
            .unwrap();
        assert!(!created);
        assert_eq!(again.id, member.id);
        assert_eq!(store.team_session("member-1"), Some(member.id));
        assert!(store
            .create_team_session("bad id", "codex", "/repo")
            .is_err());

        let lead = store.create("codex", "/repo").unwrap();
        let key = swarm_card_key(&lead.id.to_string());
        store.save_setting(&key, "{}").unwrap();
        store.delete(lead.id).unwrap();
        assert_eq!(store.setting(&key).unwrap(), None);

        store.delete(member.id).unwrap();
        assert_eq!(store.team_session("member-1"), None);
    }
}
