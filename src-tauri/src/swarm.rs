//! Swarm storage. A swarm is one JSON document owned by the frontend engine;
//! this module keeps it, indexes it for the sidebar, and writes the board
//! file members read. It decides nothing about how a swarm runs.
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use tauri::State;

use crate::session_store::{validate_id, SessionStore};

const MAX_STATE: usize = 8_000_000;
const MAX_BOARD: usize = 32_000_000;

pub(crate) fn ensure_table(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS swarm_runs (
           id TEXT PRIMARY KEY,
           lead_id TEXT NOT NULL,
           state TEXT NOT NULL,
           updated_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS swarm_runs_lead ON swarm_runs(lead_id, updated_at);",
    )
}

/// A member's state in the sidebar's shared task vocabulary.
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

/// The sidebar shows a lead's latest team, and hides members as chats.
fn index(conn: &Connection, lead: &str, run: &Value) -> rusqlite::Result<()> {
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
    let summary = json!({ "status": run["status"], "swarm": true, "tasks": tasks });
    conn.execute(
        "INSERT INTO orchestration_sidebar(lead_id, summary) VALUES (?1, ?2)
         ON CONFLICT(lead_id) DO UPDATE SET summary = excluded.summary",
        params![lead, summary.to_string()],
    )?;
    Ok(())
}

pub(crate) fn save(conn: &Connection, id: &str, lead: &str, state: &str) -> Result<(), String> {
    validate_id(id, "Swarm")?;
    validate_id(lead, "Lead")?;
    if state.len() > MAX_STATE {
        return Err("The swarm is too large to save".into());
    }
    let run: Value = serde_json::from_str(state).map_err(|_| "Invalid swarm state")?;
    if run["id"] != id || run["leadId"] != lead {
        return Err("Swarm state does not match its id".into());
    }
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let owner: Option<String> = tx
        .query_row(
            "SELECT lead_id FROM swarm_runs WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if owner.is_some_and(|owner| owner != lead) {
        return Err("This swarm belongs to another lead".into());
    }
    tx.execute(
        "INSERT INTO swarm_runs(id, lead_id, state, updated_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(id) DO UPDATE SET state = excluded.state, updated_at = excluded.updated_at",
        params![id, lead, state, crate::session_store::now_millis()],
    )
    .map_err(|e| e.to_string())?;
    index(&tx, lead, &run).map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

pub(crate) fn list(conn: &Connection, lead: &str) -> Result<Vec<String>, String> {
    validate_id(lead, "Lead")?;
    let mut statement = conn
        .prepare("SELECT state FROM swarm_runs WHERE lead_id = ?1 ORDER BY updated_at, id")
        .map_err(|e| e.to_string())?;
    let rows = statement
        .query_map([lead], |row| row.get(0))
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<Vec<String>>>()
        .map_err(|e| e.to_string())?;
    Ok(rows)
}

/// The database is removing a session: a lead takes its swarms with it, and
/// a member is retired in the swarms it belonged to.
pub(crate) fn forget_session(conn: &Connection, session_id: &str) -> rusqlite::Result<()> {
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
            index(conn, &lead, &run)?;
        }
    }
    Ok(())
}

fn board_path(id: &str) -> Result<std::path::PathBuf, String> {
    validate_id(id, "Swarm")?;
    Ok(std::env::temp_dir()
        .join(format!("natsu-swarm-{id}"))
        .join("board.md"))
}

#[tauri::command]
pub fn swarm_save(
    store: State<'_, SessionStore>,
    id: String,
    lead_id: String,
    state: String,
) -> Result<(), String> {
    let conn = store.lock_conn()?;
    save(&conn, &id, &lead_id, &state)
}

#[tauri::command]
pub fn swarm_list(store: State<'_, SessionStore>, lead_id: String) -> Result<Vec<String>, String> {
    let conn = store.lock_conn()?;
    list(&conn, &lead_id)
}

/// "worktree" when writers can each get their own Git worktree here,
/// otherwise "shared": writers work in the lead's folder.
#[tauri::command]
pub async fn swarm_isolation(cwd: String) -> Result<String, String> {
    let root = crate::fs::expand_home(&cwd);
    tauri::async_runtime::spawn_blocking(move || {
        if crate::worktrees::can_isolate(&root) {
            "worktree"
        } else {
            "shared"
        }
        .to_string()
    })
    .await
    .map_err(|e| e.to_string())
}

/// Write the board Markdown members read, and return its path.
#[tauri::command]
pub async fn swarm_board(id: String, text: String) -> Result<String, String> {
    if text.len() > MAX_BOARD {
        return Err("The board is too large to write".into());
    }
    let path = board_path(&id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let dir = path.parent().ok_or("Invalid board path")?;
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        // Replace atomically so a member never reads half a board.
        let partial = dir.join("board.md.partial");
        std::fs::write(&partial, text).map_err(|e| e.to_string())?;
        std::fs::rename(&partial, &path).map_err(|e| e.to_string())?;
        Ok(path.to_string_lossy().into_owned())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE orchestration_sidebar (lead_id TEXT PRIMARY KEY, summary TEXT NOT NULL);
             CREATE TABLE orchestration_workers (session_id TEXT PRIMARY KEY, lead_id TEXT NOT NULL);",
        )
        .unwrap();
        ensure_table(&conn).unwrap();
        conn
    }

    fn run(id: &str, status: &str, member_state: &str) -> String {
        json!({
            "version": 1, "id": id, "leadId": "lead", "status": status,
            "members": [
                {"name": "parser", "sessionId": "m1", "harness": "codex", "model": "gpt", "state": member_state},
                {"name": "review", "sessionId": "m2", "harness": "claude", "model": "haiku", "state": "stopped", "stoppedBy": "boundary"}
            ],
            "posts": []
        })
        .to_string()
    }

    #[test]
    fn saves_lists_and_indexes_swarms_per_lead() {
        let conn = conn();
        save(&conn, "s1", "lead", &run("s1", "finished", "idle")).unwrap();
        save(&conn, "s2", "lead", &run("s2", "active", "running")).unwrap();
        save(&conn, "s2", "lead", &run("s2", "active", "merging")).unwrap();
        let saved = list(&conn, "lead").unwrap();
        assert_eq!(saved.len(), 2);
        assert!(saved[1].contains("merging"));
        let summary: String = conn
            .query_row(
                "SELECT summary FROM orchestration_sidebar WHERE lead_id = 'lead'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let summary: Value = serde_json::from_str(&summary).unwrap();
        assert_eq!(summary["swarm"], true);
        assert_eq!(summary["tasks"][0]["status"], "running");
        assert_eq!(summary["tasks"][1]["status"], "blocked");
        let workers: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM orchestration_workers WHERE lead_id = 'lead'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(workers, 2);
    }

    #[test]
    fn rejects_mismatched_or_foreign_state() {
        let conn = conn();
        assert!(save(&conn, "s1", "lead", &run("other", "active", "idle")).is_err());
        assert!(save(&conn, "../x", "lead", &run("../x", "active", "idle")).is_err());
        save(&conn, "s1", "lead", &run("s1", "active", "idle")).unwrap();
        let foreign = run("s1", "active", "idle").replace("\"lead\"", "\"intruder\"");
        assert!(save(&conn, "s1", "intruder", &foreign).is_err());
    }

    #[test]
    fn deleting_a_member_retires_it_and_deleting_the_lead_drops_its_swarms() {
        let conn = conn();
        save(&conn, "s1", "lead", &run("s1", "active", "running")).unwrap();
        forget_session(&conn, "m1").unwrap();
        let saved: Value = serde_json::from_str(&list(&conn, "lead").unwrap()[0]).unwrap();
        assert_eq!(saved["members"][0]["state"], "retired");
        assert_eq!(saved["members"][1]["state"], "stopped");
        forget_session(&conn, "lead").unwrap();
        assert!(list(&conn, "lead").unwrap().is_empty());
    }

    #[test]
    fn board_paths_stay_in_their_own_directory() {
        assert!(board_path("../escape").is_err());
        assert!(board_path("").is_err());
        let path = board_path("abc-123").unwrap();
        assert!(path.ends_with("natsu-swarm-abc-123/board.md"));
    }
}
