use super::*;
use crate::orchestration::{Summary, SummaryTask};
use std::collections::HashSet;

const DESKTOP_TEAM_SCHEMA: &str = include_str!("../fixtures/desktop_teams.sql");

fn squash(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

fn objects(conn: &Connection) -> HashSet<String> {
    conn.prepare("SELECT name FROM sqlite_master WHERE type IN ('table','index') AND name NOT LIKE 'sqlite_%'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn master_sql(conn: &Connection) -> Vec<(String, Option<String>)> {
    conn.prepare("SELECT name, sql FROM sqlite_master ORDER BY name")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn versions(conn: &Connection) -> Vec<(i64, i64)> {
    conn.prepare("SELECT version, applied_at FROM schema_migrations ORDER BY version")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

const TEAM_OBJECTS: [&str; 8] = [
    "worktree_removals",
    "orchestration_runs",
    "orchestration_sidebar",
    "orchestration_workers",
    "swarm_runs",
    "swarm_runs_lead",
    "sessions_legacy_inbox",
    "sessions_cwd_cover_idx",
];

/// The schema a Tauri build at v19 wrote before any team table existed.
fn tauri_v19_without_teams(path: &std::path::Path) -> Connection {
    let schema = include_str!("../shared_schema.sql")
        .split("CREATE TABLE worktree_removals")
        .next()
        .unwrap();
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(schema).unwrap();
    conn
}

#[test]
fn team_ddl_is_exactly_the_desktop_apps() {
    let tauri = squash(DESKTOP_TEAM_SCHEMA);
    for statement in [TEAM_TABLES, LEGACY_INBOX_INDEX, COVER_INDEX]
        .iter()
        .flat_map(|batch| batch.split(';'))
        .map(squash)
        .filter(|statement| !statement.is_empty())
    {
        assert!(tauri.contains(&statement), "not Tauri DDL: {statement}");
    }
}

#[test]
fn fresh_database_has_every_team_table_at_v19() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("natsu.db");
    let store = Store::open_natsu(&path).unwrap();
    let names = objects(&store.conn);
    for name in TEAM_OBJECTS {
        assert!(names.contains(name), "missing {name}");
    }
    assert_eq!(versions(&store.conn), vec![(19, 0)]);
    let before = master_sql(&store.conn);
    drop(store);
    let store = Store::open_natsu(&path).unwrap();
    assert_eq!(master_sql(&store.conn), before);
}

#[test]
fn tauri_v19_database_gains_team_tables_without_migration() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("natsu.db");
    let conn = tauri_v19_without_teams(&path);
    // A preview build saved an orchestration run before the sidebar index.
    conn.execute_batch(
        "CREATE TABLE orchestration_runs (lead_id TEXT PRIMARY KEY, state TEXT NOT NULL);",
    )
    .unwrap();
    for (id, blocks) in [
        ("lead", r#"[{"role":"user","text":"Plan"}]"#),
        (
            "worker-a",
            r#"[{"role":"user","text":"Task","orchestrationLeadId":"lead"}]"#,
        ),
        (
            "worker-b",
            r#"[{"role":"user","text":"Old","orchestrationLeadId":"old-lead"}]"#,
        ),
    ] {
        conn.execute("INSERT INTO sessions(id,cwd,harness,model,runtime_mode,title,blocks_json,created_at,updated_at,has_user_message) VALUES(?1,'/p','codex','m','supervised',?1,?2,1,2,1)", params![id, blocks]).unwrap();
    }
    conn.execute(
        "INSERT INTO orchestration_runs VALUES('lead', ?1)",
        [json!({"status":"finished","tasks":[{"id":"t1","sessionId":"worker-a","title":"A","harness":"codex","model":"m","status":"completed"}]}).to_string()],
    )
    .unwrap();
    let rows_before: Vec<String> = conn
        .prepare("SELECT id||blocks_json||updated_at FROM sessions ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();

    let store = Store::open_natsu(&path).unwrap();
    let names = objects(&conn);
    for name in TEAM_OBJECTS {
        assert!(names.contains(name), "missing {name}");
    }
    assert_eq!(versions(&conn), vec![(19, 0)]);
    let rows_after: Vec<String> = conn
        .prepare("SELECT id||blocks_json||updated_at FROM sessions ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(rows_after, rows_before);
    // The one-time history pass the desktop app would have run.
    let workers: Vec<(String, String)> = conn
        .prepare("SELECT session_id, lead_id FROM orchestration_workers ORDER BY session_id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        workers,
        vec![
            ("worker-a".into(), "lead".into()),
            ("worker-b".into(), "old-lead".into())
        ]
    );
    let summary: String = conn
        .query_row(
            "SELECT summary FROM orchestration_sidebar WHERE lead_id='lead'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&summary).unwrap(),
        json!({"status":"finished","tasks":[{"sessionId":"worker-a","title":"A","harness":"codex","model":"m","status":"completed"}]})
    );
    // Tauri's own ensure step finds nothing to change: same DDL, idempotent.
    let schema = master_sql(&conn);
    let schema_version: i64 = conn
        .query_row("PRAGMA schema_version", [], |r| r.get(0))
        .unwrap();
    conn.execute_batch(TEAM_TABLES).unwrap();
    conn.execute_batch(LEGACY_INBOX_INDEX).unwrap();
    conn.execute_batch(COVER_INDEX).unwrap();
    drop(store);
    let _store = Store::open_natsu(&path).unwrap();
    assert_eq!(master_sql(&conn), schema);
    assert_eq!(
        conn.query_row("PRAGMA schema_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        schema_version
    );
    // Search's `INDEXED BY` plan works on the restored index.
    conn.prepare("SELECT id FROM sessions INDEXED BY sessions_cwd_cover_idx WHERE cwd='/p'")
        .unwrap();
}

#[test]
fn read_only_and_pre_v19_databases_are_left_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("natsu.db");
    let conn = tauri_v19_without_teams(&path);
    let before = master_sql(&conn);
    let reader = Store::read_natsu(&path).unwrap();
    assert_eq!(master_sql(&conn), before);
    assert!(reader.swarms("lead").unwrap().is_empty());
    assert!(reader
        .save_swarm("s", "lead", r#"{"id":"s","leadId":"lead"}"#)
        .is_err());
    drop(reader);
    conn.execute("UPDATE schema_migrations SET version = 18", [])
        .unwrap();
    let store = Store::open_natsu(&path).unwrap();
    assert!(!objects(&conn).contains("swarm_runs"));
    assert!(!objects(&conn).contains("sessions_updated_at_idx"));
    assert!(!objects(&conn).contains("idx_sessions_harness_provider_session_id"));
    assert!(store
        .save_swarm("s", "lead", r#"{"id":"s","leadId":"lead"}"#)
        .unwrap_err()
        .contains("too old"));
}

fn index_columns(conn: &Connection, index: &str) -> Vec<String> {
    conn.prepare(&format!("PRAGMA index_info({index})"))
        .unwrap()
        .query_map([], |row| row.get(2))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn session_indexes(conn: &Connection) -> HashSet<String> {
    conn.prepare("PRAGMA index_list(sessions)")
        .unwrap()
        .query_map([], |row| row.get(1))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn fresh_and_existing_v19_databases_have_sessions_updated_at_idx() {
    let dir = tempfile::tempdir().unwrap();

    let fresh_path = dir.path().join("fresh.db");
    let fresh = Store::open_natsu(&fresh_path).unwrap();
    assert!(session_indexes(&fresh.conn).contains("sessions_updated_at_idx"));
    assert_eq!(
        index_columns(&fresh.conn, "sessions_updated_at_idx"),
        vec!["updated_at"]
    );
    assert_eq!(versions(&fresh.conn), vec![(19, 0)]);

    let v19_path = dir.path().join("v19.db");
    let conn = tauri_v19_without_teams(&v19_path);
    assert!(!session_indexes(&conn).contains("sessions_updated_at_idx"));
    let _upgraded = Store::open_natsu(&v19_path).unwrap();
    assert!(session_indexes(&conn).contains("sessions_updated_at_idx"));
    assert_eq!(
        index_columns(&conn, "sessions_updated_at_idx"),
        vec!["updated_at"]
    );
    assert_eq!(versions(&conn), vec![(19, 0)]);
}

#[test]
fn a_locked_database_opens_without_the_statistics_index_and_gains_it_later() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("natsu.db");
    drop(Store::open_natsu(&path).unwrap());
    // As an earlier version left it: everything but the new index.
    let writer = Connection::open(&path).unwrap();
    writer
        .execute_batch("DROP INDEX sessions_updated_at_idx; BEGIN IMMEDIATE;")
        .unwrap();

    let started = std::time::Instant::now();
    let store = Store::open_natsu(&path).unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(4));
    assert!(!session_indexes(&store.conn).contains("sessions_updated_at_idx"));
    assert!(store.usage_turns(0).unwrap().is_empty());
    let wait: i64 = store
        .conn
        .query_row("PRAGMA busy_timeout", [], |row| row.get(0))
        .unwrap();
    assert_eq!(wait, 5_000, "other writes still wait for a lock");
    drop(store);

    writer.execute_batch("COMMIT;").unwrap();
    let store = Store::open_natsu(&path).unwrap();
    assert!(session_indexes(&store.conn).contains("sessions_updated_at_idx"));
}

#[test]
fn fresh_and_existing_v19_databases_have_harness_provider_session_idx() {
    let dir = tempfile::tempdir().unwrap();

    let fresh_path = dir.path().join("fresh.db");
    let fresh = Store::open_natsu(&fresh_path).unwrap();
    assert!(session_indexes(&fresh.conn).contains("idx_sessions_harness_provider_session_id"));
    assert_eq!(
        index_columns(&fresh.conn, "idx_sessions_harness_provider_session_id"),
        vec!["harness", "provider_session_id"]
    );
    assert_eq!(versions(&fresh.conn), vec![(19, 0)]);

    let v19_path = dir.path().join("v19.db");
    let conn = tauri_v19_without_teams(&v19_path);
    assert!(!session_indexes(&conn).contains("idx_sessions_harness_provider_session_id"));
    let _upgraded = Store::open_natsu(&v19_path).unwrap();
    assert!(session_indexes(&conn).contains("idx_sessions_harness_provider_session_id"));
    assert_eq!(
        index_columns(&conn, "idx_sessions_harness_provider_session_id"),
        vec!["harness", "provider_session_id"]
    );
    assert_eq!(versions(&conn), vec![(19, 0)]);
}

#[test]
fn a_locked_database_opens_without_the_onboarding_index_and_gains_it_later() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("natsu.db");
    drop(Store::open_natsu(&path).unwrap());
    let writer = Connection::open(&path).unwrap();
    writer
        .execute_batch("DROP INDEX idx_sessions_harness_provider_session_id; BEGIN IMMEDIATE;")
        .unwrap();

    let started = std::time::Instant::now();
    let store = Store::open_natsu(&path).unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(4));
    assert!(!session_indexes(&store.conn).contains("idx_sessions_harness_provider_session_id"));
    let wait: i64 = store
        .conn
        .query_row("PRAGMA busy_timeout", [], |row| row.get(0))
        .unwrap();
    assert_eq!(wait, 5_000, "other writes still wait for a lock");
    drop(store);

    writer.execute_batch("COMMIT;").unwrap();
    let store = Store::open_natsu(&path).unwrap();
    assert!(session_indexes(&store.conn).contains("idx_sessions_harness_provider_session_id"));
}

#[test]
fn a_failed_required_migration_still_refuses_to_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("natsu.db");
    drop(Store::open_natsu(&path).unwrap());
    let writer = Connection::open(&path).unwrap();
    writer
        .execute_batch("DROP TABLE swarm_runs; BEGIN IMMEDIATE;")
        .unwrap();
    let error = Store::open_natsu(&path).err().unwrap();
    assert!(error.contains("locked"), "{error}");
    writer.execute_batch("COMMIT;").unwrap();
    assert!(objects(&Store::open_natsu(&path).unwrap().conn).contains("swarm_runs"));
}

fn swarm(id: &str, lead: &str, members: Value) -> String {
    json!({"version":1,"id":id,"leadId":lead,"status":"active","members":members}).to_string()
}

fn sidebar(conn: &Connection, lead: &str) -> Option<Value> {
    json_column(
        conn,
        "SELECT summary FROM orchestration_sidebar WHERE lead_id = ?1",
        lead,
    )
    .unwrap()
}

fn workers(conn: &Connection) -> Vec<(String, String)> {
    conn.prepare("SELECT session_id, lead_id FROM orchestration_workers ORDER BY session_id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn swarm_save_checks_ownership_size_and_identity_and_indexes_members() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_natsu(&dir.path().join("natsu.db")).unwrap();
    let members = json!([
        {"name":"lead","sessionId":"lead","harness":"claude","model":"opus","state":"idle"},
        {"name":"core","sessionId":"m1","harness":"codex","model":"gpt","state":"running"},
        {"name":"ui","sessionId":"m2","harness":"claude","model":"opus","state":"stopped","stoppedBy":"boundary"},
        {"name":"bad","sessionId":"../x","harness":"claude","model":"opus","state":"stopping"}
    ]);
    store
        .save_swarm("s1", "lead", &swarm("s1", "lead", members))
        .unwrap();
    assert_eq!(
        workers(&store.conn),
        vec![("m1".into(), "lead".into()), ("m2".into(), "lead".into())]
    );
    let summary = sidebar(&store.conn, "lead").unwrap();
    assert_eq!(summary["swarm"], true);
    assert_eq!(summary["status"], "active");
    let statuses: Vec<_> = summary["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["status"].as_str().unwrap())
        .collect();
    assert_eq!(statuses, ["completed", "running", "blocked", "cancelling"]);
    assert_eq!(summary["tasks"][1]["title"], "core");

    assert_eq!(
        store
            .save_swarm("s1", "other", &swarm("s1", "other", json!([])))
            .unwrap_err(),
        "This swarm belongs to another lead"
    );
    assert_eq!(
        store
            .save_swarm("s1", "lead", &swarm("s2", "lead", json!([])))
            .unwrap_err(),
        "Swarm state does not match its id"
    );
    assert_eq!(
        store.save_swarm("s1", "lead", "not json").unwrap_err(),
        "Invalid swarm state"
    );
    assert!(store.save_swarm("../s", "lead", "{}").is_err());
    let big = json!({"id":"s1","leadId":"lead","pad":"x".repeat(MAX_SWARM_STATE)}).to_string();
    assert_eq!(
        store.save_swarm("s1", "lead", &big).unwrap_err(),
        "The swarm is too large to save"
    );

    store
        .save_swarm("s0", "lead", &swarm("s0", "lead", json!([])))
        .unwrap();
    let listed: Vec<Value> = store
        .swarms("lead")
        .unwrap()
        .iter()
        .map(|raw| serde_json::from_str(raw).unwrap())
        .collect();
    assert_eq!(listed.len(), 2);
    assert!(listed.iter().any(|run| run["id"] == "s1"));
    assert!(store.swarms("nobody").unwrap().is_empty());
    assert!(store.swarms("bad id").is_err());
}

#[test]
fn deleting_a_member_retires_it_and_deleting_the_lead_removes_its_swarms() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open_natsu(&dir.path().join("natsu.db")).unwrap();
    let lead = store.create("claude", "/project").unwrap().id;
    let member = store.create("codex", "/project").unwrap().id;
    let other = store.create("codex", "/project").unwrap().id;
    let (lead_id, member_id, other_id) = (
        store.persisted_session_id(lead).unwrap(),
        store.persisted_session_id(member).unwrap(),
        store.persisted_session_id(other).unwrap(),
    );
    let members = json!([
        {"name":"core","sessionId":member_id,"harness":"codex","model":"m","state":"running","turn":{"id":1}},
        {"name":"ui","sessionId":other_id,"harness":"codex","model":"m","state":"stopped"}
    ]);
    store
        .save_swarm("s1", &lead_id, &swarm("s1", &lead_id, members))
        .unwrap();

    store.delete(member).unwrap();
    let run: Value = serde_json::from_str(&store.swarms(&lead_id).unwrap()[0]).unwrap();
    assert_eq!(run["members"][0]["state"], "retired");
    assert!(run["members"][0].get("turn").is_none());
    assert_eq!(run["members"][1]["state"], "stopped");
    assert_eq!(
        sidebar(&store.conn, &lead_id).unwrap()["tasks"][0]["status"],
        "cancelled"
    );
    assert_eq!(
        workers(&store.conn),
        vec![(other_id.clone(), lead_id.clone())]
    );

    store.delete(lead).unwrap();
    assert!(store.swarms(&lead_id).unwrap().is_empty());
    assert!(sidebar(&store.conn, &lead_id).is_none());
    // The lead's remaining member is listed as a chat again.
    assert!(workers(&store.conn).is_empty());
}

#[test]
fn deleting_a_worker_updates_its_leads_desktop_run() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open_natsu(&dir.path().join("natsu.db")).unwrap();
    let lead = store.create("claude", "/project").unwrap().id;
    let worker = store.create("codex", "/project").unwrap().id;
    let (lead_id, worker_id) = (
        store.persisted_session_id(lead).unwrap(),
        store.persisted_session_id(worker).unwrap(),
    );
    let run = json!({"status":"active","requests":{"r":1},"tasks":[
        {"id":"a","sessionId":worker_id,"title":"A","harness":"codex","model":"m","status":"running"},
        {"id":"b","sessionId":"later","title":"B","harness":"codex","model":"m","status":"queued","dependsOn":["a"]}
    ]});
    store
        .conn
        .execute(
            "INSERT INTO orchestration_runs VALUES(?1, ?2)",
            params![lead_id, run.to_string()],
        )
        .unwrap();
    index_orchestration(&store.conn, &lead_id, &run).unwrap();
    store.delete(worker).unwrap();
    let run = json_column(
        &store.conn,
        "SELECT state FROM orchestration_runs WHERE lead_id = ?1",
        &lead_id,
    )
    .unwrap()
    .unwrap();
    assert_eq!(run["status"], "stopped");
    assert_eq!(run["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(run["tasks"][0]["status"], "cancelled");
    assert_eq!(run["tasks"][0]["dependsOn"], json!([]));
    assert_eq!(run["requests"], json!({}));
    let summary = sidebar(&store.conn, &lead_id).unwrap();
    assert_eq!(summary["tasks"].as_array().unwrap().len(), 1);
}

#[test]
fn native_orchestration_summary_writes_the_shared_sidebar_and_stays_readable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("natsu.db");
    let store = Store::open_natsu(&path).unwrap();
    let lead = store.create("claude", "/project").unwrap().id;
    let worker = store.create("codex", "/project").unwrap().id;
    let (lead_id, worker_id) = (
        store.persisted_session_id(lead).unwrap(),
        store.persisted_session_id(worker).unwrap(),
    );
    let summary = Summary {
        live: true,
        swarm: false,
        tasks: vec![
            SummaryTask {
                session: Some(worker),
                title: "Port".into(),
                provider: "codex".into(),
                model: Some("gpt".into()),
                status: "running".into(),
            },
            SummaryTask {
                session: None,
                title: "Queued".into(),
                provider: "codex".into(),
                model: None,
                status: "queued".into(),
            },
        ],
    };
    store.save_orchestration_summary(lead, &summary).unwrap();
    assert_eq!(
        workers(&store.conn),
        vec![(worker_id.clone(), lead_id.clone())]
    );
    assert_eq!(
        sidebar(&store.conn, &lead_id).unwrap(),
        json!({"status":"active","tasks":[{"sessionId":worker_id,"title":"Port","harness":"codex","model":"gpt","status":"running"}]})
    );
    // The native summary keeps its queued task while the index is unchanged.
    drop(store);
    let store = Store::open_natsu(&path).unwrap();
    assert_eq!(store.orchestration_summaries().unwrap()[&lead], summary);
    // The indexed worker still loads, so the lead's rail can open it; the
    // native shell hides it from the chat list through the summary.
    let listed: Vec<i64> = store.sessions().unwrap().iter().map(|s| s.id).collect();
    assert!(
        listed.contains(&worker) && listed.contains(&lead),
        "{listed:?}"
    );

    // The desktop app indexes a later run: its row wins.
    store
        .conn
        .execute(
            "UPDATE orchestration_sidebar SET summary = ?1 WHERE lead_id = ?2",
            params![
                json!({"status":"finished","swarm":true,"tasks":[{"sessionId":worker_id,"title":"Swarm member","harness":"codex","model":"","status":"completed"}]}).to_string(),
                lead_id
            ],
        )
        .unwrap();
    let read = &store.orchestration_summaries().unwrap()[&lead];
    assert!(!read.live);
    assert!(read.swarm);
    assert_eq!(read.tasks.len(), 1);
    assert_eq!(read.tasks[0].session, Some(worker));
    assert_eq!(read.tasks[0].title, "Swarm member");
    assert_eq!(read.tasks[0].model, None);
    assert_eq!(
        store.orchestration_workers().unwrap().get(&worker),
        Some(&lead)
    );

    // An old key-only summary is still read.
    store
        .conn
        .execute("DELETE FROM orchestration_sidebar", [])
        .unwrap();
    assert_eq!(store.orchestration_summaries().unwrap()[&lead], summary);
}
fn task(session: Option<i64>, title: &str) -> SummaryTask {
    SummaryTask {
        session,
        title: title.into(),
        provider: "codex".into(),
        model: None,
        status: "running".into(),
    }
}

#[test]
fn deleted_leads_and_workers_do_not_come_back_from_saved_summaries() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("natsu.db");
    let mut store = Store::open_natsu(&path).unwrap();
    let lead = store.create("claude", "/project").unwrap().id;
    let kept = store.create("codex", "/project").unwrap().id;
    let gone = store.create("codex", "/project").unwrap().id;
    let other = store.create("claude", "/project").unwrap().id;
    let other_worker = store.create("codex", "/project").unwrap().id;
    let summary = Summary {
        live: true,
        swarm: false,
        tasks: vec![
            task(Some(kept), "Kept"),
            task(Some(gone), "Gone"),
            task(None, "Queued"),
        ],
    };
    store.save_orchestration_summary(lead, &summary).unwrap();
    store
        .save_orchestration_summary(
            other,
            &Summary {
                live: true,
                swarm: false,
                tasks: vec![task(Some(other_worker), "Other")],
            },
        )
        .unwrap();

    // A deleted worker leaves its lead's summary at once and after a restart.
    let gone_id = store.persisted_session_id(gone).unwrap();
    store.delete(gone).unwrap();
    assert!(store.persisted_session_id(gone).is_err());
    let titles = |store: &Store| -> Vec<String> {
        store.orchestration_summaries().unwrap()[&lead]
            .tasks
            .iter()
            .map(|t| t.title.clone())
            .collect()
    };
    assert_eq!(titles(&store), ["Kept", "Queued"]);
    drop(store);
    let mut store = Store::open_natsu(&path).unwrap();
    assert_eq!(titles(&store), ["Kept", "Queued"]);
    assert!(store.resolve_existing_session_id(&gone_id).is_none());

    // A deleted lead takes its summary and sidecar key with it.
    store.delete(lead).unwrap();
    assert!(!store.orchestration_summaries().unwrap().contains_key(&lead));
    assert!(store
        .settings_with_prefix("orchestration:")
        .unwrap()
        .iter()
        .all(|(id, _)| *id != lead));
    drop(store);
    let store = Store::open_natsu(&path).unwrap();
    assert!(!store.orchestration_summaries().unwrap().contains_key(&lead));

    // The desktop app deletes the other lead while this app is closed.
    let other_id = store.persisted_session_id(other).unwrap();
    drop(store);
    let desktop = Connection::open(&path).unwrap();
    desktop
        .execute("DELETE FROM sessions WHERE id = ?1", [&other_id])
        .unwrap();
    desktop
        .execute(
            "DELETE FROM orchestration_sidebar WHERE lead_id = ?1",
            [&other_id],
        )
        .unwrap();
    drop(desktop);
    let store = Store::open_natsu(&path).unwrap();
    assert!(store.orchestration_summaries().unwrap().is_empty());
}

#[test]
fn deleting_a_lead_keeps_a_loaded_worker_saveable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("natsu.db");
    let mut store = Store::open_natsu(&path).unwrap();
    let lead = store.create("claude", "/project").unwrap().id;
    let worker = store.create("codex", "/project").unwrap().id;
    let (lead_id, worker_id) = (
        store.persisted_session_id(lead).unwrap(),
        store.persisted_session_id(worker).unwrap(),
    );
    store
        .conn
        .execute(
            "UPDATE sessions SET blocks_json = ?2 WHERE id = ?1",
            params![
                worker_id,
                json!([{"id":"u","role":"user","text":"Port it","orchestrationLeadId":lead_id}])
                    .to_string()
            ],
        )
        .unwrap();
    store
        .save_orchestration_summary(
            lead,
            &Summary {
                live: true,
                swarm: false,
                tasks: vec![task(Some(worker), "Port")],
            },
        )
        .unwrap();
    let loaded = store.load(worker).unwrap();

    store.delete(lead).unwrap();
    let blocks: String = store
        .conn
        .query_row(
            "SELECT blocks_json FROM sessions WHERE id = ?1",
            [&worker_id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!blocks.contains("orchestrationLeadId"), "{blocks}");
    // Not refused as a change from another window.
    store.write_rows(worker, 0, &loaded.rows).unwrap();
    assert_eq!(store.load(worker).unwrap().rows, loaded.rows);
}

#[test]
fn the_native_prototype_store_saves_lists_and_deletes_swarms() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("native.db")).unwrap();
    let lead = store.create("claude", "/project").unwrap().id;
    let member = store.create("codex", "/project").unwrap().id;
    let (lead_id, member_id) = (lead.to_string(), member.to_string());
    assert_eq!(store.persisted_session_id(lead).unwrap(), lead_id);
    let members = json!([
        {"name":"core","sessionId":member_id,"harness":"codex","model":"m","state":"running","turn":{"id":1}}
    ]);
    store
        .save_swarm("s1", &lead_id, &swarm("s1", &lead_id, members))
        .unwrap();
    assert!(store
        .save_swarm("s1", &member_id, &swarm("s1", &member_id, json!([])))
        .unwrap_err()
        .contains("another lead"));
    assert_eq!(store.swarms(&lead_id).unwrap().len(), 1);
    assert_eq!(
        workers(&store.conn),
        vec![(member_id.clone(), lead_id.clone())]
    );

    store.delete(member).unwrap();
    let run: Value = serde_json::from_str(&store.swarms(&lead_id).unwrap()[0]).unwrap();
    assert_eq!(run["members"][0]["state"], "retired");
    assert!(workers(&store.conn).is_empty());

    store.delete(lead).unwrap();
    assert!(store.swarms(&lead_id).unwrap().is_empty());
    assert!(sidebar(&store.conn, &lead_id).is_none());
}
