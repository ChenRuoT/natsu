use super::*;

/// Tables the Tauri desktop app added for indexed Mono transcripts.
const DESKTOP_MONO_SCHEMA: &str = include_str!("mono_schema.sql");

#[test]
fn desktop_operator_access_restores_only_from_submitted_user_messages() {
    for (block, enabled) in [
        (
            json!({"role":"user", "text":"Start a session", "natsu":true}),
            true,
        ),
        (
            json!({"role":"user", "text":"Start a session", "monocode":true}),
            true,
        ),
        (json!({"role":"user", "text":"/mono Start a session"}), true),
        (
            json!({"role":"user", "text":"/natsu Start a session"}),
            true,
        ),
        (
            json!({"role":"user", "text":"/monocode Start a session"}),
            true,
        ),
        (
            json!({"role":"user", "text":"Start a session", "natsu":true, "draft":true}),
            false,
        ),
        (
            json!({"role":"user", "text":"Start a session", "monocode":true, "draft":true}),
            false,
        ),
        (
            json!({"role":"user", "text":"Start a session", "natsu":true, "internal":true}),
            false,
        ),
        (
            json!({"role":"user", "text":"Start a session", "monocode":true, "internal":true}),
            false,
        ),
        (
            json!({"role":"assistant", "text":"/mono Start a session", "natsu":true}),
            false,
        ),
        (json!({"role":"user", "text":"Start a session"}), false),
    ] {
        let store = Store::open_natsu(Path::new(":memory:")).unwrap();
        let (id, _) = saved(&store, json!([block]));
        assert_eq!(
            store.agent_settings(id).unwrap().unwrap().operator_enabled,
            enabled
        );
    }
}

#[test]
fn saved_turn_metrics_reload_with_the_same_revision() {
    // Without exact float parsing these reload one ULP away, and the next
    // save reports the conversation as changed in another window.
    let store = Store::open_natsu(Path::new(":memory:")).unwrap();
    let id = store.create("codex", "/project").unwrap().id;
    let blocks = [95.12525746447635, 99.55200675204587, 98.15813953488373]
        .map(|percent| {
            json!({"id":percent.to_string(),"role":"assistant","text":"Done",
            "turnMetrics":{"cacheHitPercent":percent}})
        })
        .to_vec();
    store.shared_store_blocks(id, &blocks).unwrap();
    assert!(HistoryRevision::of(&blocks).matches(&store.shared_blocks(id).unwrap()));
}

#[test]
fn streamed_indexed_mono_load_preserves_projection_and_revision_guards() {
    let mut store = Store::open_natsu(Path::new(":memory:")).unwrap();
    store.conn.execute_batch(DESKTOP_MONO_SCHEMA).unwrap();
    let blocks = (0..1_000)
        .map(|i| {
            json!({
                "id":format!("block-{i}"), "role":if i % 2 == 0 { "user" } else { "assistant" },
                "text":format!("Saved message {i}: 🙂 café 漢字"),
                "future":{"preserved":true,"ordinal":i},
            })
        })
        .collect::<Vec<_>>();
    for blocks in [Vec::new(), blocks] {
        let id = store.create("codex", "/project").unwrap().id;
        let original = store.persisted_session_id(id).unwrap();
        store
            .conn
            .execute("INSERT INTO mono_transcripts VALUES(?1)", [&original])
            .unwrap();
        store.shared_store_blocks(id, &blocks).unwrap();
        let mut loaded = store.load(id).unwrap();
        assert_eq!(loaded.rows, blocks::project(&blocks).unwrap());
        assert_eq!(
            store.shared.as_ref().unwrap().snapshots.borrow()[&id],
            HistoryRevision::of(&blocks)
        );
        let from = loaded.begin("user");
        loaded.append("Continue the same conversation");
        store.write_rows(id, from, &loaded.rows[from..]).unwrap();
        assert_eq!(&store.shared_blocks(id).unwrap()[..blocks.len()], &blocks);
        store.conn.execute("UPDATE mono_blocks SET block_json=json_set(block_json,'$.future.external',true) WHERE session_id=?1 AND seq=1", [&original]).unwrap();
        let error = store
            .write_rows(id, from, &loaded.rows[from..])
            .unwrap_err();
        assert!(error.contains("changed in another window"), "{error}");
    }
}

fn indexed_mono(store: &mut Store, turns: usize) -> (i64, String, Vec<Value>) {
    store.conn.execute_batch(DESKTOP_MONO_SCHEMA).unwrap();
    let blocks = (0..turns)
        .flat_map(|turn| {
            [
                json!({"id":format!("prompt-{turn}"),"role":"user","text":format!("Question {turn}"),
                       "sentAt":turn,"startedAt":turn,"durationMs":5,
                       "turnModel":{"harness":"codex","id":"codex:model","name":"Model"}}),
                json!({"id":format!("answer-{turn}"),"role":"assistant","text":format!("Answer {turn}")}),
            ]
        })
        .collect::<Vec<_>>();
    let id = store.create("codex", "/project").unwrap().id;
    let original = store.persisted_session_id(id).unwrap();
    store
        .conn
        .execute("INSERT INTO mono_transcripts VALUES(?1)", [&original])
        .unwrap();
    store.shared_store_blocks(id, &blocks).unwrap();
    // As a newly opened store would: no window or revision chosen yet.
    store.shared.as_ref().unwrap().windows.borrow_mut().clear();
    store
        .shared
        .as_ref()
        .unwrap()
        .snapshots
        .borrow_mut()
        .clear();
    (id, original, blocks)
}

#[test]
fn desktop_habit_reports_are_dated_by_their_run() {
    let rows = blocks::project(&[
        json!({"id":"habit","role":"assistant","text":"Report","monoHabit":{"at":1792224228054u64,"id":"h"}}),
        json!({"id":"sent","role":"assistant","text":"Reply","sentAt":5,"monoHabit":{"at":9}}),
    ])
    .unwrap();
    assert_eq!(rows[0].sent_at, Some(1792224228054));
    assert_eq!(rows[1].sent_at, Some(5), "an explicit send time wins");
}

#[test]
fn a_long_indexed_mono_opens_on_its_newest_turns_and_pages_older_ones() {
    let mut store = Store::open_natsu(Path::new(":memory:")).unwrap();
    let (id, _, blocks) = indexed_mono(&mut store, 25);

    let window = store.load(id).unwrap();
    assert_eq!(window.rows, blocks::project(&blocks[30..]).unwrap());
    assert_eq!(window.rows[0].text, "Question 15");
    let turns = store.agent_settings(id).unwrap().unwrap().turns;
    assert!(turns.contains_key(&1), "receipts count from the window");
    assert_eq!(turns[&1].started_at, Some(15));

    let before = store.history_before(id).unwrap().unwrap();
    let page = store.load_before(id, before, false).unwrap();
    assert_eq!(page.rows, blocks::project(&blocks[10..30]).unwrap());
    assert_eq!(page.turns[&1].started_at, Some(5));
    let last = store.load_before(id, page.before.unwrap(), false).unwrap();
    assert_eq!(last.rows, blocks::project(&blocks[..10]).unwrap());
    assert_eq!(last.before, None);
    let all = store.load_before(id, before, true).unwrap();
    assert_eq!(all.rows, blocks::project(&blocks[..30]).unwrap());
    assert_eq!(all.before, None);

    // The window stays put once rows are numbered from it.
    let mut grown = Transcript {
        rows: window.rows.clone(),
    };
    let from = grown.begin("user");
    grown.append("Continue");
    store.write_rows(id, from, &grown.rows[from..]).unwrap();
    assert_eq!(store.load(id).unwrap().rows, grown.rows);
    assert_eq!(store.history_before(id).unwrap(), Some(before));
}

#[test]
fn window_saves_never_rewrite_or_drop_turns_before_it() {
    let mut store = Store::open_natsu(Path::new(":memory:")).unwrap();
    let (id, original, blocks) = indexed_mono(&mut store, 25);
    let older = |store: &Store| {
        let mut query = store
            .conn
            .prepare("SELECT seq,block_json FROM mono_blocks WHERE session_id=?1 AND block_id GLOB '*-[0-9]' ORDER BY seq")
            .unwrap();
        query
            .query_map([&original], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    let before = older(&store);
    assert_eq!(before.len(), 20, "turns 0-9 sit before the window");

    // Rewriting the window's first message re-sequences the window only.
    let mut window = store.load(id).unwrap();
    window.rows[0].text = "Edited question".into();
    store.write_rows(id, 0, &window.rows[..1]).unwrap();
    let mut inserted = store.shared_blocks(id).unwrap();
    inserted.insert(
        1,
        json!({"id":"inserted","role":"assistant","text":"Inserted"}),
    );
    store.shared_store_blocks(id, &inserted).unwrap();

    assert_eq!(older(&store), before);
    assert_eq!(store.shared_all_blocks(id).unwrap()[..30], blocks[..30]);
    assert_eq!(store.shared_blocks(id).unwrap(), inserted);
    assert_eq!(
        store.shared_blocks(id).unwrap()[0]["text"],
        "Edited question"
    );
    let turns: i64 = store
        .conn
        .query_row(
            "SELECT count(*) FROM mono_turns WHERE session_id=?1",
            [&original],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(turns, 25);
    // A store opened after the insertion still sees all 25 turns in order.
    store.shared.as_ref().unwrap().windows.borrow_mut().clear();
    let page = store
        .load_before(id, store.history_before(id).unwrap().unwrap(), true)
        .unwrap();
    assert_eq!(page.rows, blocks::project(&blocks[..30]).unwrap());
}

#[test]
fn desktop_sidebar_recovers_only_hidden_launches_of_listed_callers_without_history_reads() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("natsu.db");
    let store = Store::open_natsu(&path).unwrap();
    store.conn.execute_batch("CREATE TABLE IF NOT EXISTS orchestration_workers(session_id TEXT PRIMARY KEY, lead_id TEXT NOT NULL)").unwrap();
    for (id, cwd, hidden, user) in [
        ("listed-caller", "/project", false, true),
        ("app-listed-caller-review-task", "/project", true, true),
        ("app-listed-caller-other-project", "/other", true, true),
        ("mono-conversation", "/project", true, true),
        ("app-mono-conversation-task", "/project", true, true),
        ("blank-caller", "/project", false, false),
        ("app-blank-caller-task", "/project", true, true),
        ("worker", "/project", false, true),
        ("app-worker-task", "/project", true, true),
        ("inbox", "/project", false, true),
    ] {
        store.conn.execute("INSERT INTO sessions(id,cwd,harness,model,runtime_mode,title,blocks_json,created_at,updated_at,has_user_message,sidebar_hidden) VALUES(?1,?2,'codex','codex:model','supervised',?1,'not JSON',1,2,?3,?4)", params![id,cwd,user,hidden]).unwrap();
    }
    store
        .conn
        .execute(
            "INSERT INTO orchestration_workers VALUES('worker','listed-caller')",
            [],
        )
        .unwrap();
    store
        .conn
        .execute("UPDATE sessions SET inbox_ask='ask' WHERE id='inbox'", [])
        .unwrap();
    let schema_version: i64 = store
        .conn
        .query_row("PRAGMA schema_version", [], |r| r.get(0))
        .unwrap();
    drop(store);
    let original = std::fs::read(&path).unwrap();
    let store = Store::read_natsu(&path).unwrap();
    let child = handle("app-mono-conversation-task");
    assert!(!store.started_links().unwrap().contains_key(&child));
    assert_eq!(
        store.contribution_links().unwrap()[&child],
        handle("mono-conversation")
    );
    let sessions = store.sessions().unwrap();
    let ids: HashSet<_> = sessions
        .iter()
        .map(|s| store.persisted_session_id(s.id).unwrap())
        .collect();
    assert_eq!(
        ids,
        HashSet::from([
            "listed-caller".into(),
            "app-listed-caller-review-task".into(),
            "blank-caller".into(),
            // The native shell keeps the worker on its lead's rail; its
            // hidden launch stays hidden.
            "worker".into()
        ])
    );
    let metadata = store.session_sidebar_metadata(&["/project".into()]);
    let child = store
        .resolve_existing_session_id("app-listed-caller-review-task")
        .unwrap();
    let parent = store.resolve_existing_session_id("listed-caller").unwrap();
    assert!(metadata.sidebar_hidden.contains(&child));
    assert_eq!(metadata.started_by[&child], parent);
    assert_eq!(
        store
            .conn
            .query_row("PRAGMA schema_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        schema_version
    );
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert!(!path.with_file_name("natsu.db.gpui.json").exists());
}

#[test]
fn desktop_workspace_snapshot_restores_existing_ids_and_keeps_native_override() {
    let store = Store::open_natsu(Path::new(":memory:")).unwrap();
    let session = store.create("codex", "/project").unwrap();
    let original = store.persisted_session_id(session.id).unwrap();
    let source = json!({"projectCwd":"/project","activeTabId":"saved-tab","tabs":[
        {"id":"saved-tab","focusedId":original,"layout":{"type":"leaf","id":original}},
        {"id":"stale-tab","layout":{"type":"leaf","id":"999999"}}
    ]});
    store
        .conn
        .execute(
            "INSERT INTO workspace_snapshot VALUES(1,?1,1)",
            [source.to_string()],
        )
        .unwrap();
    assert_eq!(
        store.resolve_existing_session_id(&original),
        Some(session.id)
    );
    assert_eq!(store.resolve_existing_session_id("999999"), None);
    let workspace: Value = parse(&store.ui_state().unwrap().unwrap()).unwrap();
    assert_eq!(workspace["tabs"], json!([session.id]));
    assert_eq!(workspace["active"], session.id);
    assert_eq!(workspace["desktop_workspace_snapshot"], source);
    store
        .save_ui_state(r#"{"project":"/native","tabs":[]}"#)
        .unwrap();
    let workspace: Value = parse(&store.ui_state().unwrap().unwrap()).unwrap();
    assert_eq!(workspace["project"], "/native");
    assert_eq!(workspace["tabs"], json!([]));
    assert_eq!(workspace["desktop_workspace_snapshot"], source);
}

#[test]
fn search_connections_share_the_same_read_only_preference_snapshot() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open_natsu(&directory.path().join("natsu.db")).unwrap();
    let reader = store.search_reader().unwrap().unwrap();
    assert!(std::ptr::eq(
        store.desktop_preferences().unwrap(),
        reader.desktop_preferences().unwrap()
    ));
    assert!(reader.create("codex", "/project").is_err());
}

#[test]
fn original_desktop_schema_opens_without_schema_or_history_migration() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("natsu.db");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(include_str!("../fixtures/desktop_v1.sql"))
        .unwrap();
    conn.execute("INSERT INTO sessions VALUES('old-string-id','/project','codex','codex:old','{}','supervised','Old title','thread','[{\"id\":\"u\",\"role\":\"user\",\"text\":\"Old history\"}]',1,2)",[]).unwrap();
    let version: i64 = conn
        .query_row("PRAGMA schema_version", [], |r| r.get(0))
        .unwrap();
    let original = std::fs::read(&path).unwrap();
    let store = Store::open_natsu(&path).unwrap();
    let session = store.sessions().unwrap().pop().unwrap();
    assert_eq!(
        store.persisted_session_id(session.id).unwrap(),
        "old-string-id"
    );
    assert_eq!(store.load(session.id).unwrap().rows[0].text, "Old history");
    assert!(store.ownership(session.id).unwrap().is_none());
    assert!(store.checkout_owners().unwrap().is_empty());
    assert_eq!(
        conn.query_row("PRAGMA schema_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        version
    );
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert!(!path.with_file_name("natsu.db.gpui.json").exists());
}

#[test]
fn indexed_mono_history_stays_in_its_desktop_tables_with_block_ids_intact() {
    let store = Store::open_natsu(Path::new(":memory:")).unwrap();
    let (id, source) = saved(&store, json!([]));
    store.conn.execute_batch(DESKTOP_MONO_SCHEMA).unwrap();
    store
        .conn
        .execute("INSERT INTO mono_transcripts VALUES(?1)", [&source])
        .unwrap();
    let blocks = vec![
        json!({"id":"mono-prompt","role":"user","text":"Mono history","future":"keep"}),
        json!({"id":"mono-answer","role":"assistant","text":"Original answer"}),
        json!({"id":"mono-draft","role":"user","text":"Draft","draft":true}),
    ];
    let tx = store.conn.unchecked_transaction().unwrap();
    store.shared_store_blocks(id, &blocks).unwrap();
    tx.commit().unwrap();
    let first_raw: String = store
        .conn
        .query_row(
            "SELECT block_json FROM mono_blocks WHERE block_id='mono-prompt'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let t = store.load(id).unwrap();
    assert_eq!(t.rows[0].text, "Mono history");
    let mut state = store.follow_ups(id).unwrap();
    state.draft = None;
    state.revision += 1;
    store.save_follow_ups(id, &state).unwrap();
    let mut t = store.load(id).unwrap();
    let from = t.begin("user");
    t.append("Continue");
    let mut store = store;
    store.write_rows(id, from, &t.rows[from..]).unwrap();
    assert_eq!(
        store
            .conn
            .query_row(
                "SELECT blocks_json FROM sessions WHERE id=?1",
                [&source],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
        "[]"
    );
    assert_eq!(
        store
            .conn
            .query_row(
                "SELECT block_json FROM mono_blocks WHERE block_id='mono-prompt'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
        first_raw
    );
    assert_eq!(store.shared_blocks(id).unwrap()[0], blocks[0]);
    assert_eq!(
        store.shared_blocks(id).unwrap().last().unwrap()["text"],
        "Continue"
    );
}

#[test]
fn desktop_open_uses_existing_records_and_does_not_rewrite_the_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("natsu.db");
    let store = Store::open_natsu(&path).unwrap();
    let row = store.create("codex", "/project").unwrap();
    let id = store.persisted_session_id(row.id).unwrap();
    assert!(id.parse::<i64>().is_err());
    assert_eq!(store.sessions().unwrap().len(), 1);
    drop(store);
    let original = std::fs::read(&path).unwrap();
    let store = Store::open_natsu(&path).unwrap();
    assert_eq!(store.sessions().unwrap()[0].id, row.id);
    assert_eq!(store.persisted_session_id(row.id).unwrap(), id);
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert!(!has_table(&store.conn, "native_sessions").unwrap());
}

fn saved(store: &Store, blocks: Value) -> (i64, String) {
    let original = "existing-session-uuid";
    store.conn.execute("INSERT INTO sessions(id,cwd,harness,model,model_settings,runtime_mode,title,provider_session_id,
        blocks_json,created_at,updated_at,has_user_message,provider_account_id)
        VALUES(?1,'/project','codex','codex:model-one','{\"reasoningEffort\":\"high\",\"futureSetting\":\"keep\"}',
        'auto-accept-edits','Original title','provider-thread',?2,100,200,1,'account-original')",
        params![original,blocks.to_string()]).unwrap();
    let session = store
        .sessions()
        .unwrap()
        .into_iter()
        .find(|s| store.persisted_session_id(s.id).unwrap() == original)
        .unwrap();
    (session.id, original.into())
}

#[test]
fn desktop_model_and_effort_decode_and_round_trip_without_rewriting_the_title() {
    let store = Store::open_natsu(Path::new(":memory:")).unwrap();
    let (id, source) = saved(&store, json!([]));
    store.conn.execute(
        "UPDATE sessions SET model='codex:gpt-6.1-sol',model_settings=?2,title='codex · Fix sidebar' WHERE id=?1",
        params![source, r#"{"reasoningEffort":"xhigh","serviceTier":"default"}"#],
    ).unwrap();
    let mut settings = store.agent_settings(id).unwrap().unwrap();
    assert_eq!(settings.model.as_deref(), Some("gpt-6.1-sol"));
    assert_eq!(settings.effort.as_deref(), Some("xhigh"));
    settings.effort = Some("high".into());
    store.save_agent_settings(id, &settings).unwrap();
    let saved = store.agent_settings(id).unwrap().unwrap();
    assert_eq!(saved.model, settings.model);
    assert_eq!(saved.effort, settings.effort);
    let (model, title, controls): (String, String, String) = store
        .conn
        .query_row(
            "SELECT model,title,model_settings FROM sessions WHERE id=?1",
            [&source],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(model, "codex:gpt-6.1-sol");
    assert_eq!(title, "codex · Fix sidebar");
    let controls: Value = parse(&controls).unwrap();
    assert_eq!(controls["reasoningEffort"], "high");
    assert_eq!(controls["serviceTier"], "default");
}

#[test]
fn writes_are_visible_in_desktop_tables_and_preserve_rich_history() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("natsu.db");
    let mut store = Store::open_natsu(&path).unwrap();
    let original = json!([
        {"id":"prompt","role":"user","text":"Original 🙂","startedAt":100,
            "attachments":[{"id":"a","path":"/image.png","mimeType":"image/png","kind":"image","size":50}],
            "turnModel":{"harness":"codex","id":"codex:model-one","name":"Model"},
            "futureMetadata":{"keep":[1,2,3]}},
        {"id":"hidden","role":"user","text":"Internal","internal":true,"unknown":"preserve"},
        {"id":"image","role":"image","text":"","image":{"path":"/generated.png","future":"keep"}},
        {"id":"tool","role":"tool","text":"Read file","tool":{"callId":"call","kind":"read","title":"Read file",
            "status":"completed","detail":"🙂".repeat(30000),"preview":{"path":"/source.rs"},"futureToolField":[1,2]}},
        {"id":"reply","role":"assistant","text":"Original reply","artifactCards":[{"id":"document","future":true}]}
    ]);
    let (id, source) = saved(&store, original.clone());
    let mut t = store.load(id).unwrap();
    let from = t.rows.len();
    t.begin("user");
    t.append("New turn");
    t.begin("assistant");
    t.append("New reply");
    store.write_rows(id, from, &t.rows[from..]).unwrap();
    let raw: String = store
        .conn
        .query_row(
            "SELECT blocks_json FROM sessions WHERE id=?1",
            [&source],
            |r| r.get(0),
        )
        .unwrap();
    let blocks: Vec<Value> = parse(&raw).unwrap();
    assert_eq!(&blocks[..5], original.as_array().unwrap());
    assert_eq!(blocks[5]["role"], "user");
    assert_eq!(blocks[6]["text"], "New reply");
    t.append(" continued");
    store
        .write_rows(id, t.rows.len() - 1, &t.rows[t.rows.len() - 1..])
        .unwrap();
    let blocks = store.shared_blocks(id).unwrap();
    assert_eq!(blocks[6]["text"], "New reply continued");
    assert_eq!(&blocks[..5], original.as_array().unwrap());
    store.title(id, "Renamed").unwrap();
    store.set_pinned(&[id], true).unwrap();
    store.set_archived(id, true).unwrap();
    let mut settings = store.agent_settings(id).unwrap().unwrap();
    assert_eq!(settings.account.id, "account-original");
    assert_eq!(settings.model.as_deref(), Some("model-one"));
    settings.effort = Some("low".into());
    store.save_agent_settings(id, &settings).unwrap();
    let (title,pinned,archived,controls,provider,model):(String,bool,bool,String,String,String)=store.conn.query_row(
        "SELECT title,pinned,archived,model_settings,provider_session_id,model FROM sessions WHERE id=?1",[&source],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).unwrap();
    assert_eq!(title, "Renamed");
    assert!(pinned && archived);
    assert_eq!(provider, "provider-thread");
    assert_eq!(model, "codex:model-one");
    let controls: Value = parse(&controls).unwrap();
    assert_eq!(controls["futureSetting"], "keep");
    assert_eq!(controls["reasoningEffort"], "low");
    drop(store);
    let store = Store::open_natsu(&path).unwrap();
    assert_eq!(store.persisted_session_id(id).unwrap(), source);
    assert_eq!(
        store
            .load(id)
            .unwrap()
            .rows
            .iter()
            .filter(|r| r.first && r.role == "user")
            .count(),
        2
    );
}

#[test]
fn concurrent_desktop_changes_are_never_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("natsu.db");
    let mut store = Store::open_natsu(&path).unwrap();
    let (id, source) = saved(&store, json!([{"id":"u","role":"user","text":"Original"}]));
    let t = store.load(id).unwrap();
    let other = Connection::open(&path).unwrap();
    let changed = json!([{"id":"u","role":"user","text":"Edited in desktop","futureField":42}]);
    other
        .execute(
            "UPDATE sessions SET blocks_json=?2 WHERE id=?1",
            params![source, changed.to_string()],
        )
        .unwrap();
    let error = store.write_rows(id, 0, &t.rows).unwrap_err();
    assert!(error.contains("changed in another window"));
    assert_eq!(
        store.shared_blocks(id).unwrap(),
        changed.as_array().unwrap().clone()
    );
    assert!(store.save_follow_ups(id, &Default::default()).is_err());
}

#[test]
fn configuring_the_same_provider_preserves_its_resume_id() {
    let store = Store::open_natsu(Path::new(":memory:")).unwrap();
    let (id, _) = saved(&store, json!([]));
    let settings = store.agent_settings(id).unwrap().unwrap();
    store.configure_agent(id, "codex", &settings).unwrap();
    assert_eq!(
        store.sessions().unwrap()[0].provider_id.as_deref(),
        Some("provider-thread")
    );
    store
        .reset_provider_id_if(id, Some("another-thread"))
        .unwrap();
    assert_eq!(
        store.sessions().unwrap()[0].provider_id.as_deref(),
        Some("provider-thread")
    );
    store.change_provider(id, "claude").unwrap();
    assert_eq!(store.sessions().unwrap()[0].provider, "claude");
    assert!(store.sessions().unwrap()[0].provider_id.is_none());
}

#[test]
fn concurrent_queue_changes_are_preserved_and_transaction_is_rolled_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("natsu.db");
    let store = Store::open_natsu(&path).unwrap();
    let (id, source) = saved(&store, json!([]));
    let mut state = store.follow_ups(id).unwrap();
    state.revision += 1;
    let other = Connection::open(&path).unwrap();
    let queued = json!([{"id":"desktop-message","text":"Keep this","future":true}]).to_string();
    other
        .execute(
            "UPDATE sessions SET queued_messages_json=?2 WHERE id=?1",
            params![source, queued],
        )
        .unwrap();
    assert!(store
        .save_follow_ups(id, &state)
        .unwrap_err()
        .contains("queue changed"));
    let raw: String = other
        .query_row(
            "SELECT queued_messages_json FROM sessions WHERE id=?1",
            [&source],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(raw, queued);
    // The failed save releases its transaction and permits a fresh load/save.
    let mut fresh = store.follow_ups(id).unwrap();
    fresh.revision += 1;
    store.save_follow_ups(id, &fresh).unwrap();
    assert_eq!(store.follow_ups(id).unwrap().messages[0].text, "Keep this");
}

#[test]
fn drafts_queues_and_receipts_keep_desktop_metadata_and_do_not_replay() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("natsu.db");
    let mut store = Store::open_natsu(&path).unwrap();
    let (id, source) = saved(
        &store,
        json!([
            {"id":"u","role":"user","text":"Sent"},
            {"id":"draft","role":"user","text":"Unsent","draft":true,"futureDraft":"keep"}
        ]),
    );
    let queued = json!([{"id":"queued","text":"Next","attachments":[{"id":"image","path":"/image.png","future":"keep"}],"futureQueue":true}]);
    store
        .conn
        .execute(
            "UPDATE sessions SET queued_messages_json=?2,is_draft=1 WHERE id=?1",
            params![source, queued.to_string()],
        )
        .unwrap();
    let mut t = store.load(id).unwrap();
    let mut state = store.follow_ups(id).unwrap();
    assert!(state.paused);
    assert_eq!(state.messages.len(), 1);
    assert_eq!(state.draft.as_ref().unwrap().text, "Unsent");
    state.messages[0].text = "Edited queued text".into();
    state.revision += 1;
    store.save_follow_ups(id, &state).unwrap();
    let raw: String = store
        .conn
        .query_row(
            "SELECT queued_messages_json FROM sessions WHERE id=?1",
            [&source],
            |r| r.get(0),
        )
        .unwrap();
    let queue: Value = parse(&raw).unwrap();
    assert_eq!(queue[0]["futureQueue"], true);
    assert_eq!(queue[0]["attachments"], queued[0]["attachments"]);
    assert_eq!(store.shared_blocks(id).unwrap()[1]["futureDraft"], "keep");
    let from = t.begin("user");
    t.append("Edited queued text");
    store
        .write_rows_with_message(id, from, &t.rows[from..], Some("queued"))
        .unwrap();
    drop(store);
    let store = Store::open_natsu(&path).unwrap();
    assert!(store.follow_ups(id).unwrap().messages.is_empty());
    let raw: String = store
        .conn
        .query_row(
            "SELECT queued_messages_json FROM sessions WHERE id=?1",
            [&source],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(raw, "[]");
    assert_eq!(
        store
            .setting(&format!("mono-delivered:{id}:queued"))
            .unwrap(),
        Some("1".into())
    );
}

#[test]
fn notes_reminders_search_and_read_only_connections_use_the_same_data() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("natsu.db");
    let mut store = Store::open_natsu(&path).unwrap();
    let (id, source) = saved(
        &store,
        json!([{"id":"u","role":"user","text":"A searchable message"}]),
    );
    store.conn.execute("INSERT INTO notes(id,slug,title,body,tags_json,source_session_id,source_cwd,created_at,updated_at,artifact_kind)
        VALUES('existing-note','stable-slug','Note','Body','[\"tag\"]',?1,'/project',1,2,'document')",[&source]).unwrap();
    let mut note = store.notes().unwrap().pop().unwrap();
    assert_eq!(note.source_session, id);
    note.body = "Edited note".into();
    store.save_note(&note).unwrap();
    let (slug, body, kind): (String, String, String) = store
        .conn
        .query_row(
            "SELECT slug,body,artifact_kind FROM notes WHERE id='existing-note'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        (slug.as_str(), body.as_str(), kind.as_str()),
        ("stable-slug", "Edited note", "document")
    );
    store.set_reminders(&[id], 1000).unwrap();
    let source_reminder: String = store
        .conn
        .query_row("SELECT session_id FROM session_reminders", [], |r| r.get(0))
        .unwrap();
    assert_eq!(source_reminder, source);
    assert_eq!(store.take_due_reminders(2000).unwrap().len(), 1);
    assert!(store.take_due_reminders(2000).unwrap().is_empty());
    let reader = store.search_reader().unwrap().unwrap();
    let (hits, _) = reader
        .search_sessions(
            "searchable",
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        )
        .unwrap();
    assert!(!hits.is_empty());
    assert!(reader.title(id, "Must not write").is_err());
    store.delete(id).unwrap();
    assert_eq!(
        store
            .conn
            .query_row("SELECT count(*) FROM sessions WHERE id=?1", [source], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(store.reminders().unwrap().is_empty());
}

#[test]
fn history_revision_is_fixed_size_and_covers_original_rich_metadata() {
    assert_eq!(std::mem::size_of::<HistoryRevision>(), 32);
    let blocks = vec![
        json!({"id":"u","role":"user","text":"same", "future":{"attachment":"x".repeat(1_000_000)}}),
    ];
    let revision = HistoryRevision::of(&blocks);
    assert!(revision.matches(&blocks));
    let mut changed = blocks.clone();
    changed[0]["future"]["attachment"] = json!("another source attachment");
    assert!(!revision.matches(&changed));
    assert!(!revision.matches(&[]));
}

#[test]
fn history_revision_ignores_object_key_order_and_source_whitespace() {
    let first: Vec<Value> =
        parse(r#"[{"id":"u","text":"same","future":{"a":1,"b":true}}]"#).unwrap();
    let second: Vec<Value> =
        parse(r#"[ { "future": {"b": true, "a": 1}, "text": "same", "id": "u" } ]"#).unwrap();
    assert_eq!(first, second);
    assert_eq!(HistoryRevision::of(&first), HistoryRevision::of(&second));
    let arrays = vec![json!(["a", "bc"])];
    assert_ne!(
        HistoryRevision::of(&arrays),
        HistoryRevision::of(&[json!(["ab", "c"])])
    );
}

#[test]
fn equivalent_desktop_json_can_be_saved_without_losing_rich_source_fields() {
    let mut store = Store::open_natsu(Path::new(":memory:")).unwrap();
    let (id, original) = saved(
        &store,
        json!([{"id":"u","role":"user","text":"Original","future":{"x":42}}]),
    );
    let history = store.load(id).unwrap();
    store
        .conn
        .execute(
            "UPDATE sessions SET blocks_json=?2 WHERE id=?1",
            params![
                original,
                r#"[ { "future": {"x": 42}, "text": "Original", "role": "user", "id": "u" } ]"#
            ],
        )
        .unwrap();
    store.write_rows(id, 0, &history.rows).unwrap();
    assert_eq!(
        store.shared_blocks(id).unwrap()[0]["future"],
        json!({"x":42})
    );
    assert_eq!(store.shared.as_ref().unwrap().snapshots.borrow().len(), 1);
}

#[test]
fn history_revision_keeps_numeric_types_and_normalizes_float_zero() {
    let negative = vec![json!(-0.0)];
    let positive = vec![json!(0.0)];
    assert_eq!(negative, positive);
    assert_eq!(
        HistoryRevision::of(&negative),
        HistoryRevision::of(&positive)
    );
    assert_ne!(
        HistoryRevision::of(&positive),
        HistoryRevision::of(&[json!(0)])
    );
}

#[test]
fn existing_side_questions_import_their_exact_source_bound_without_writes() {
    let store = Store::open_natsu(Path::new(":memory:")).unwrap();
    let thread = json!({
        "id":"saved-side", "sourceEndBlockId":"answer", "createdAt":30, "updatedAt":40,
        "status":"error", "harness":"claude", "model":"claude:claude-opus-4-6",
        "modelSettings":{"reasoningEffort":"high","futureSetting":"preserved"},
        "providerThreadId":"original-provider-side-id", "error":"Saved failure", "futureField":42,
        "messages":[
            {"id":"side-question","role":"user","text":"Why that choice?","createdAt":31},
            {"id":"side-answer","role":"assistant","text":"Fallback answer","createdAt":32,
                "blocks":[{"id":"rich-side-answer","role":"assistant","text":"Rich side answer"}]}
        ]
    });
    let original = json!([
        {"id":"question","role":"user","text":"Main question","btwThreads":[thread.clone(),
            {"id":"missing-bound","sourceEndBlockId":"absent","messages":[]},
            {"id":"future-bound","sourceEndBlockId":"later-answer","messages":[]}]},
        {"id":"private","role":"reasoning","text":"Private main reasoning"},
        {"id":"hidden","role":"assistant","text":"Internal instruction","internal":true},
        {"id":"answer","role":"assistant","text":"Original main answer"},
        {"id":"later-question","role":"user","text":"Later question"},
        {"id":"later-answer","role":"assistant","text":"Later answer"}
    ]);
    let (session, source) = saved(&store, original.clone());
    let schema: i64 = store
        .conn
        .query_row("PRAGMA schema_version", [], |row| row.get(0))
        .unwrap();
    let imported = store.desktop_side_threads(session).unwrap();
    assert_eq!(imported.len(), 1);
    let imported = &imported[0];
    assert_eq!(imported.id, "saved-side");
    assert_eq!(imported.provider, "claude");
    assert_eq!(imported.model.as_deref(), Some("claude-opus-4-6"));
    assert_eq!(imported.model_settings["futureSetting"], "preserved");
    assert_eq!(imported.status, "error");
    assert_eq!(imported.error.as_deref(), Some("Saved failure"));
    assert_eq!(imported.original, thread);
    assert_eq!(imported.rows[0].sent_at, Some(31));
    assert_eq!(
        imported
            .rows
            .iter()
            .map(|row| row.text.as_str())
            .collect::<String>(),
        "Why that choice?Rich side answer"
    );
    assert!(imported.snapshot.contains("Original main answer"));
    assert!(!imported.snapshot.contains("Later answer"));
    assert!(!imported.snapshot.contains("Private main reasoning"));
    assert!(!imported.snapshot.contains("Internal instruction"));
    let after: String = store
        .conn
        .query_row(
            "SELECT blocks_json FROM sessions WHERE id=?1",
            [&source],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(parse::<Value>(&after).unwrap(), original);
    assert_eq!(
        store
            .conn
            .query_row("PRAGMA schema_version", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        schema
    );
    assert!(store.setting(&format!("btw:{session}")).unwrap().is_none());
}

#[test]
fn desktop_turn_receipts_restore_exact_model_timing_metrics_and_projected_offsets() {
    let store = Store::open_natsu(Path::new(":memory:")).unwrap();
    let source = json!([
        {"id":"hidden","role":"system","text":"","future":true},
        {"id":"first","role":"user","text":"Saved prompt","sentAt":90,"startedAt":100,
         "durationMs":9500,"providerTurnId":"provider-turn",
         "turnModel":{"harness":"claude","id":"claude:old-model","name":"Saved Model","future":true},
         "turnMetrics":{"inputTokens":100,"outputTokens":20,"cacheReadTokens":40,"cacheHitPercent":40,"future":1},
         "noteCard":{"id":"note-one","title":"Saved context"}},
        {"id":"answer","role":"assistant","text":"Saved answer"},
        {"id":"second","role":"user","text":"Completion","internal":true,"startedAt":20000,"durationMs":0,
         "turnModel":{"harness":"codex","id":"codex:actual-model","name":"Actual Model"}},
        {"id":"reply","role":"assistant","text":"Done"},
        {"id":"legacy","role":"user","text":"Unknown old model"},
        {"id":"legacy-answer","role":"assistant","text":"Old answer"}
    ]);
    let (id, original) = saved(&store, source.clone());
    let raw: String = store
        .conn
        .query_row(
            "SELECT blocks_json FROM sessions WHERE id=?1",
            [&original],
            |row| row.get(0),
        )
        .unwrap();
    let history = store.load(id).unwrap();
    let settings = store.agent_settings(id).unwrap().unwrap();
    let first = history
        .rows
        .iter()
        .rposition(|row| row.role == "user" && row.text == "Saved prompt")
        .unwrap()
        + 1;
    let second = history
        .rows
        .iter()
        .position(|row| row.role == "mono-system")
        .unwrap()
        + 1;
    assert!(
        second > 3,
        "hidden note metadata contributes to row offsets"
    );
    let receipt = &settings.turns[&first];
    assert_eq!(receipt.provider, "claude");
    assert_eq!(receipt.model, "Saved Model");
    assert_eq!(receipt.model_id.as_deref(), Some("claude:old-model"));
    assert_eq!(receipt.provider_turn_id.as_deref(), Some("provider-turn"));
    assert_eq!(receipt.started_at, Some(100));
    assert_eq!(receipt.duration_ms, 9500);
    assert_eq!(receipt.completed_at, Some(9600));
    assert_eq!(receipt.metrics.unwrap().cache_hit_percent, Some(40.));
    assert_eq!(receipt.metrics.unwrap().cache_write_tokens, 0);
    assert_eq!(
        history.rows[first - 1].sent_at,
        Some(90),
        "send and start times remain distinct"
    );
    assert!(
        settings.turns[&second].has_duration(),
        "measured zero is present"
    );
    assert_eq!(settings.turns[&second].completed_at, Some(20000));
    assert_eq!(
        settings.turns.len(),
        2,
        "legacy model/time are not fabricated from the current picker"
    );
    assert_eq!(
        store.shared_blocks(id).unwrap(),
        source.as_array().unwrap().clone()
    );
    assert_eq!(
        store
            .conn
            .query_row(
                "SELECT blocks_json FROM sessions WHERE id=?1",
                [&original],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
        raw,
        "reading metadata never rewrites source JSON"
    );
}

#[test]
fn fresh_native_turn_receipts_persist_source_fields_without_changing_saved_provenance() {
    let mut store = Store::open_natsu(Path::new(":memory:")).unwrap();
    let session = store.create("codex", "/project").unwrap();
    let mut transcript = Transcript::default();
    let prompt = transcript.begin("user");
    transcript.rows[prompt].sent_at = Some(100);
    transcript.append("New request");
    let turn = transcript.begin("assistant");
    transcript.append("Answer");
    store.write_rows(session.id, 0, &transcript.rows).unwrap();
    let mut settings = store.agent_settings(session.id).unwrap().unwrap();
    settings.turns.insert(
        turn,
        crate::agent::TurnInfo {
            provider: "codex".into(),
            model: "Chosen Model".into(),
            execution_cwd: Some("/original".into()),
            started_at: Some(100),
            ..Default::default()
        },
    );
    store.save_agent_settings(session.id, &settings).unwrap();
    let initial = store.shared_blocks(session.id).unwrap();
    assert_eq!(initial[0]["startedAt"], 100);
    assert!(
        initial[0]["durationMs"].is_null(),
        "a live turn has no invented duration"
    );
    let receipt = settings.turns.get_mut(&turn).unwrap();
    receipt.execution_cwd = Some("/later".into());
    receipt.model_id = Some("actual-model".into());
    receipt.resolved_model = Some("actual-model-2".into());
    receipt.provider_turn_id = Some("provider-turn".into());
    receipt.duration_ms = 5000;
    receipt.duration_known = true;
    receipt.completed_at = Some(5100);
    receipt.metrics = Some(crate::agent::TurnMetrics {
        input_tokens: 25,
        output_tokens: 10,
        first_token_ms: Some(700),
        ..Default::default()
    });
    let used = |model: Option<&str>| crate::agent::SubagentUsage {
        model: model.map(str::to_owned),
        metrics: crate::agent::TurnMetrics {
            output_tokens: 3,
            ..Default::default()
        },
    };
    receipt.subagents = vec![used(Some("small-model")), used(None)];
    // Arrives after the turn's first receipt is saved.
    receipt.checkpoint_turn_id = Some("checkpoint".into());
    store.save_agent_settings(session.id, &settings).unwrap();
    let source = store.shared_blocks(session.id).unwrap();
    // Usage without a model of its own ran on the turn's.
    assert_eq!(
        source[0]["subagentMetrics"][0]["model"],
        "codex:small-model"
    );
    assert_eq!(source[0]["subagentMetrics"][0]["outputTokens"], 3);
    assert_eq!(
        source[0]["subagentMetrics"][1]["model"],
        "codex:actual-model-2"
    );
    assert_eq!(
        source[0]["turnModel"],
        json!({"harness":"codex","id":"codex:actual-model","name":"Chosen Model","resolvedId":"codex:actual-model-2"})
    );
    assert_eq!(source[0]["checkpointTurnId"], "checkpoint");
    assert_eq!(source[0]["providerTurnId"], "provider-turn");
    assert_eq!(source[0]["durationMs"], 5000);
    assert_eq!(source[0]["turnMetrics"]["outputTokens"], 10);
    assert_eq!(source[0]["turnMetrics"]["firstTokenMs"], 700);
    assert!(source[0]["turnMetrics"].get("timedOutputMs").is_none());
    let restored = store.agent_settings(session.id).unwrap().unwrap();
    assert_eq!(restored.turns[&turn].completed_at, Some(5100));
    assert_eq!(
        restored.turns[&turn].execution_cwd.as_deref(),
        Some("/original")
    );
    assert_eq!(
        restored.turns[&turn].subagents,
        [
            used(Some("codex:small-model")),
            used(Some("codex:actual-model-2"))
        ]
    );
    assert_eq!(
        restored.turns[&turn].resolved_model.as_deref(),
        Some("codex:actual-model-2")
    );
    assert_eq!(store.load(session.id).unwrap().rows, transcript.rows);
    settings.model = Some("new-picker-value".into());
    settings.turns.get_mut(&turn).unwrap().model = "Wrong later picker".into();
    store.save_agent_settings(session.id, &settings).unwrap();
    assert_eq!(
        store.shared_blocks(session.id).unwrap(),
        source,
        "existing source turn provenance is immutable"
    );
    assert_eq!(
        store.agent_settings(session.id).unwrap().unwrap().turns[&turn].model,
        "Chosen Model"
    );
    // The output's timing can come later than the usage it belongs to, which
    // stays as it was saved.
    let metrics = settings.turns.get_mut(&turn).unwrap().metrics.as_mut();
    let metrics = metrics.unwrap();
    (metrics.output_tokens, metrics.first_token_ms) = (11, Some(900));
    (metrics.timed_output_tokens, metrics.timed_output_ms) = (10, 400);
    store.save_agent_settings(session.id, &settings).unwrap();
    let metrics = &store.shared_blocks(session.id).unwrap()[0]["turnMetrics"];
    assert_eq!(metrics["outputTokens"], 10);
    assert_eq!(metrics["firstTokenMs"], 700);
    assert_eq!(metrics["timedOutputTokens"], 10);
    let restored = store.agent_settings(session.id).unwrap().unwrap();
    let restored = restored.turns[&turn].metrics.unwrap();
    assert_eq!(restored.first_token_ms, Some(700));
    assert_eq!(restored.output_speed(), Some(25.));
}

#[test]
fn indexed_mono_turn_receipts_restore_and_save_in_the_original_block_table() {
    let mut store = Store::open_natsu(Path::new(":memory:")).unwrap();
    let (id, original) = saved(&store, json!([]));
    store.conn.execute_batch(DESKTOP_MONO_SCHEMA).unwrap();
    store
        .conn
        .execute("INSERT INTO mono_transcripts VALUES(?1)", [&original])
        .unwrap();
    let source = vec![
        json!({"id":"mono-prompt","role":"user","text":"Saved Mono","startedAt":100,"durationMs":7000,
          "turnModel":{"harness":"codex","id":"codex:model","name":"Saved Model"},"future":{"keep":true}}),
        json!({"id":"mono-answer","role":"assistant","text":"Done"}),
    ];
    store.shared_store_blocks(id, &source).unwrap();
    let mut transcript = store.load(id).unwrap();
    assert_eq!(
        store.agent_settings(id).unwrap().unwrap().turns[&1].model,
        "Saved Model"
    );
    let start = transcript.begin("mono-system");
    transcript.rows[start].sent_at = Some(9000);
    transcript.append("Follow up");
    let turn = transcript.begin("assistant");
    transcript.append("New report");
    store
        .write_rows(id, start, &transcript.rows[start..])
        .unwrap();
    let mut settings = store.agent_settings(id).unwrap().unwrap();
    settings.turns.insert(
        turn,
        crate::agent::TurnInfo {
            provider: "claude".into(),
            model: "New Model".into(),
            model_id: Some("new-model".into()),
            execution_cwd: Some("/linked".into()),
            started_at: Some(9000),
            duration_ms: 2000,
            duration_known: true,
            ..Default::default()
        },
    );
    store.save_agent_settings(id, &settings).unwrap();
    assert_eq!(store.shared_blocks(id).unwrap()[0], source[0]);
    assert_eq!(store.shared_blocks(id).unwrap()[2]["durationMs"], 2000);
    assert_eq!(
        store.agent_settings(id).unwrap().unwrap().turns[&turn]
            .execution_cwd
            .as_deref(),
        Some("/linked")
    );
    assert_eq!(
        store.agent_settings(id).unwrap().unwrap().turns[&turn].completed_at,
        Some(11000)
    );
    assert_eq!(store.load(id).unwrap().rows, transcript.rows);
    assert_eq!(
        store
            .conn
            .query_row(
                "SELECT blocks_json FROM sessions WHERE id=?1",
                [&original],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
        "[]"
    );
}

#[test]
fn fresh_receipt_preserves_the_matching_desktop_model_id_spelling() {
    let mut store = Store::open_natsu(Path::new(":memory:")).unwrap();
    let (id, original) = saved(&store, json!([]));
    store
        .conn
        .execute(
            "UPDATE sessions SET harness='claude',model='claude:sonnet-4.6' WHERE id=?1",
            [&original],
        )
        .unwrap();
    let mut transcript = Transcript::default();
    transcript.begin("user");
    transcript.append("New request");
    let turn = transcript.begin("assistant");
    store.write_rows(id, 0, &transcript.rows).unwrap();
    let mut settings = store.agent_settings(id).unwrap().unwrap();
    settings.turns.insert(
        turn,
        crate::agent::TurnInfo {
            provider: "claude".into(),
            model: "Sonnet 4.6".into(),
            model_id: Some("claude-sonnet-4-6".into()),
            started_at: transcript.rows[0].sent_at,
            ..Default::default()
        },
    );
    store.save_agent_settings(id, &settings).unwrap();
    assert_eq!(
        store.shared_blocks(id).unwrap()[0]["turnModel"]["id"],
        "claude:sonnet-4.6"
    );
}
#[test]
fn desktop_steers_restore_the_original_turn_without_needing_model_metadata() {
    let turns = project_turns(&[
        json!({"id":"first","role":"user","text":"what","startedAt":100}),
        json!({"id":"progress","role":"assistant","text":"Opening thought"}),
        json!({"id":"steer","role":"user","text":"is","sentAt":110}),
        json!({"id":"answer","role":"assistant","text":"Final answer"}),
        json!({"id":"next","role":"user","text":"Next turn","startedAt":200}),
    ])
    .unwrap();
    assert_eq!(turns[&1].joined_turn, None);
    assert_eq!(turns[&3].joined_turn, Some(1));
    assert_eq!(turns[&5].joined_turn, None);
}
#[test]
fn a_steer_with_an_earlier_turns_start_still_joins_the_running_turn() {
    // Saved by a receipt keyed to the wrong row: the steer carried a start
    // from before it was sent, and reopening split it from its turn.
    let turns = project_turns(&[
        json!({"id":"old","role":"user","text":"merge it","sentAt":500,"startedAt":500}),
        json!({"id":"done","role":"assistant","text":"Merged"}),
        json!({"id":"first","role":"user","text":"windows fails","sentAt":1_000_000,"startedAt":1_000_000}),
        json!({"id":"work","role":"assistant","text":"Checking"}),
        json!({"id":"steer","role":"user","text":"is it the pr","sentAt":1_017_000,"startedAt":500}),
        json!({"id":"answer","role":"assistant","text":"Shared test code"}),
    ])
    .unwrap();
    assert_eq!(turns[&5].joined_turn, Some(3));
    assert_eq!(turns[&5].started_at, None);
}

#[test]
fn new_chat_writes_nothing_until_the_first_message_and_retries_with_the_same_id() {
    let mut store = Store::open_natsu(Path::new(":memory:")).unwrap();
    let chat = store.new_chat("codex", "/project").unwrap();
    let id = chat.id;
    let settings = Settings {
        model: Some("sonnet".into()),
        worktree_cwd: Some("/feature".into()),
        revision: 1,
        ..Default::default()
    };
    store.configure_agent(id, "claude", &settings).unwrap();
    store.title(id, "First message").unwrap();
    assert!(store.sessions().unwrap().is_empty());
    assert!(store.setting(&format!("agent:{id}")).unwrap().is_none());
    assert!(store.load(id).unwrap().rows.is_empty());
    assert!(store.history_before(id).unwrap().is_none());
    assert!(store.follow_ups(id).unwrap().draft.is_none());
    assert!(store.context_usage(id).unwrap().is_none());
    assert_eq!(
        store.agent_settings(id).unwrap().unwrap().model,
        settings.model
    );

    let mut transcript = Transcript::default();
    transcript.begin("user");
    transcript.append("first");
    store.conn.execute_batch("CREATE TRIGGER reject_prompt BEFORE UPDATE OF blocks_json ON sessions BEGIN SELECT RAISE(ABORT, 'test'); END;").unwrap();
    assert!(store.write_rows(id, 0, &transcript.rows).is_err());
    assert!(store.sessions().unwrap().is_empty());
    assert!(store.setting(&format!("agent:{id}")).unwrap().is_none());
    store
        .conn
        .execute_batch("DROP TRIGGER reject_prompt")
        .unwrap();
    store.write_rows(id, 0, &transcript.rows).unwrap();
    let next = transcript.begin("assistant");
    transcript.append("second");
    store
        .write_rows(id, next, &transcript.rows[next..])
        .unwrap();
    let saved = store.sessions().unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].id, id);
    assert_eq!(saved[0].provider, "claude");
    assert_eq!(saved[0].title, "First message");
    let restored = store.agent_settings(id).unwrap().unwrap();
    assert_eq!(restored.model, settings.model);
    assert_eq!(restored.worktree_cwd, settings.worktree_cwd);
    assert_eq!(store.load(id).unwrap().rows.len(), 2);
}

#[test]
fn search_prefilter_token_extracts_safe_ascii_and_falls_back_when_unsafe() {
    assert_eq!(search_prefilter_token("Needle").as_deref(), Some("needle"));
    assert_eq!(search_prefilter_token("CAFÉ").as_deref(), Some("caf"));
    assert_eq!(
        search_prefilter_token("CAFÉ and 100%_literal").as_deref(),
        Some(" and 100%_literal")
    );
    assert_eq!(
        search_prefilter_token("100%_literal").as_deref(),
        Some("100%_literal")
    );
    assert_eq!(
        search_prefilter_token("\"quoted\"").as_deref(),
        Some("quoted")
    );
    assert_eq!(
        search_prefilter_token("a\\b\\longer").as_deref(),
        Some("longer")
    );
    assert_eq!(
        search_prefilter_token("line1\nline22").as_deref(),
        Some("line22")
    );
    assert_eq!(search_prefilter_token("漢字"), None);
    assert_eq!(search_prefilter_token("É"), None);
    assert_eq!(search_prefilter_token("\"\\"), None);
    assert_eq!(search_prefilter_token("\n\t"), None);
}

#[test]
fn shared_search_prefilters_non_matching_blob_and_indexed_sessions() {
    use std::sync::{atomic::AtomicBool, Arc};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("prefilter.db");
    let store = Store::open_natsu(&path).unwrap();
    store.conn.execute_batch(DESKTOP_MONO_SCHEMA).unwrap();

    // 40 non-matching blob sessions.
    for i in 0..40 {
        let id = store.create("codex", "/project").unwrap().id;
        store
            .shared_store_blocks(
                id,
                &[
                    json!({"id":format!("u-{i}"),"role":"user","text":format!("Unrelated prompt {i}")}),
                    json!({"id":format!("a-{i}"),"role":"assistant","text":format!("Unrelated reply {i}")}),
                ],
            )
            .unwrap();
    }
    // 10 non-matching indexed sessions (half empty search_text, half populated).
    for i in 0..10 {
        let id = store.create("codex", "/project").unwrap().id;
        let original = store.persisted_session_id(id).unwrap();
        store
            .conn
            .execute("INSERT INTO mono_transcripts VALUES(?1)", [&original])
            .unwrap();
        store
            .shared_store_blocks(
                id,
                &[
                    json!({"id":format!("mu-{i}"),"role":"user","text":format!("Indexed unrelated {i}")}),
                    json!({"id":format!("ma-{i}"),"role":"assistant","text":format!("Indexed reply {i}")}),
                ],
            )
            .unwrap();
        if i % 2 == 0 {
            store
                .conn
                .execute(
                    "UPDATE mono_blocks SET search_text = LOWER(block_json) WHERE session_id = ?1",
                    [&original],
                )
                .unwrap();
        }
    }

    // 1 matching blob session.
    let match_blob = store.create("codex", "/project").unwrap().id;
    store
        .shared_store_blocks(
            match_blob,
            &[
                json!({"id":"mb-u","role":"user","text":"Locate rare_blob_needle_991"}),
                json!({"id":"mb-a","role":"assistant","text":"Found rare_blob_needle_991"}),
            ],
        )
        .unwrap();

    // 1 matching indexed session (empty search_text, as written by Natsu GPUI).
    let match_indexed = store.create("codex", "/project").unwrap().id;
    let match_indexed_orig = store.persisted_session_id(match_indexed).unwrap();
    store
        .conn
        .execute(
            "INSERT INTO mono_transcripts VALUES(?1)",
            [&match_indexed_orig],
        )
        .unwrap();
    store
        .shared_store_blocks(
            match_indexed,
            &[
                json!({"id":"mi-u","role":"user","text":"Locate rare_indexed_needle_772"}),
                json!({"id":"mi-a","role":"assistant","text":"Found rare_indexed_needle_772"}),
            ],
        )
        .unwrap();

    // 1 matching legacy indexed session with populated Unicode-lowercased search_text.
    let match_legacy = store.create("codex", "/project").unwrap().id;
    let match_legacy_orig = store.persisted_session_id(match_legacy).unwrap();
    store
        .conn
        .execute(
            "INSERT INTO mono_transcripts VALUES(?1)",
            [&match_legacy_orig],
        )
        .unwrap();
    store
        .shared_store_blocks(
            match_legacy,
            &[json!({"id":"ml-u","role":"user","text":"Legacy indexed café legacy_needle_553"})],
        )
        .unwrap();
    store
        .conn
        .execute(
            "UPDATE mono_blocks SET search_text = 'legacy indexed café legacy_needle_553' WHERE session_id = ?1",
            [&match_legacy_orig],
        )
        .unwrap();

    store.backfill_search_index_batch(1000).unwrap();
    let reader = store.search_reader().unwrap().unwrap();
    let cancel = Arc::new(AtomicBool::new(false));

    // Unmatched query decodes zero blobs.
    BLOB_DECODES.with(|c| c.set(0));
    let (hits, truncated) = reader
        .search_sessions("zz_no_such_term_404", cancel.clone())
        .unwrap();
    assert!(!truncated);
    assert!(hits.is_empty());
    assert_eq!(BLOB_DECODES.with(Cell::get), 0);

    // Rare blob query decodes only the 1 matching blob session.
    BLOB_DECODES.with(|c| c.set(0));
    let (hits, truncated) = reader
        .search_sessions("rare_blob_needle_991", cancel.clone())
        .unwrap();
    assert!(!truncated);
    assert_eq!(hits.len(), 2);
    assert!(hits.iter().all(|h| matches!(
        h.target,
        crate::search::Target::Message { session, .. } if session == match_blob
    )));
    assert_eq!(BLOB_DECODES.with(Cell::get), 1);

    // Rare indexed query decodes zero blobs and still finds the indexed session.
    BLOB_DECODES.with(|c| c.set(0));
    let (hits, truncated) = reader
        .search_sessions("rare_indexed_needle_772", cancel.clone())
        .unwrap();
    assert!(!truncated);
    assert_eq!(hits.len(), 2);
    assert!(hits.iter().all(|h| matches!(
        h.target,
        crate::search::Target::Message { session, .. } if session == match_indexed
    )));
    assert_eq!(BLOB_DECODES.with(Cell::get), 0);

    // Legacy indexed query with populated search_text decodes zero blobs.
    BLOB_DECODES.with(|c| c.set(0));
    let (hits, truncated) = reader.search_sessions("legacy_needle_553", cancel).unwrap();
    assert!(!truncated);
    assert_eq!(hits.len(), 1);
    assert_eq!(
        hits[0].target,
        crate::search::Target::Message {
            session: match_legacy,
            row: 0
        }
    );
    assert_eq!(BLOB_DECODES.with(Cell::get), 0);
}

#[test]
fn shared_search_preserves_unicode_literals_tools_split_rows_and_exclusions() {
    use std::sync::{atomic::AtomicBool, Arc};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shared_search_equiv.db");
    let store = Store::open_natsu(&path).unwrap();
    store.conn.execute_batch(DESKTOP_MONO_SCHEMA).unwrap();

    // Blob session: Unicode café, literal 100%_literal, split row (> ROW_BYTES),
    // reasoning exclusion, tool call match, and pure non-ASCII fallback.
    let blob_id = store.create("codex", "/project").unwrap().id;
    store.title(blob_id, "TitleOnlyMatch").unwrap();
    let long_split = format!(
        "{}split_boundary_phrase",
        "a".repeat(crate::transcript::ROW_BYTES - 5)
    );
    store
        .shared_store_blocks(
            blob_id,
            &[
                json!({"id":"b1","role":"user","text":"find the café and 100%_literal plus 漢字"}),
                json!({"id":"b2","role":"reasoning","text":"hidden_reasoning_only_secret"}),
                json!({"id":"b3","role":"assistant","text":long_split}),
                json!({"id":"b4","role":"tool","tool":{
                    "nativeName":"Read",
                    "nativeInput":"{\"path\":\"src/tool_café_target.rs\"}",
                    "detail":"tool_output_marker_88"
                }}),
            ],
        )
        .unwrap();

    // Indexed session: Unicode café, literal 100%_literal, pure non-ASCII fallback.
    let idx_id = store.create("codex", "/project").unwrap().id;
    let idx_orig = store.persisted_session_id(idx_id).unwrap();
    store
        .conn
        .execute("INSERT INTO mono_transcripts VALUES(?1)", [&idx_orig])
        .unwrap();
    store
        .shared_store_blocks(
            idx_id,
            &[
                json!({"id":"i1","role":"user","text":"indexed café and 100%_literal plus 漢字"}),
                json!({"id":"i2","role":"reasoning","text":"hidden_reasoning_only_secret"}),
            ],
        )
        .unwrap();

    // Archived session: must be excluded from message search.
    let archived_id = store.create("codex", "/project").unwrap().id;
    store
        .shared_store_blocks(
            archived_id,
            &[json!({"id":"ar1","role":"user","text":"archived_only_token_321"})],
        )
        .unwrap();
    store.set_archived(archived_id, true).unwrap();

    store.backfill_search_index_batch(1000).unwrap();
    let reader = store.search_reader().unwrap().unwrap();
    let cancel = Arc::new(AtomicBool::new(false));

    // Unicode case-folding + literal % and _ across both blob and indexed sessions.
    let (hits, truncated) = reader
        .search_sessions("CAFÉ and 100%_literal", cancel.clone())
        .unwrap();
    assert!(!truncated);
    assert_eq!(hits.len(), 2);
    assert!(hits.iter().any(|h| matches!(
        h.target,
        crate::search::Target::Message { session, row: 0 } if session == blob_id
    )));
    assert!(hits.iter().any(|h| matches!(
        h.target,
        crate::search::Target::Message { session, row: 0 } if session == idx_id
    )));

    // Wildcards % and _ must match literally, not as LIKE wildcards.
    assert!(reader
        .search_sessions("100Xliteral", cancel.clone())
        .unwrap()
        .0
        .is_empty());

    // Pure non-ASCII fallback matches both blob and indexed sessions.
    let (hits, _) = reader.search_sessions("漢字", cancel.clone()).unwrap();
    assert_eq!(hits.len(), 2);

    // Split row spanning > ROW_BYTES is rejoined and matched.
    let (hits, _) = reader
        .search_sessions("split_boundary_phrase", cancel.clone())
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert!(matches!(
        hits[0].target,
        crate::search::Target::Message { session, .. } if session == blob_id
    ));

    // Tool call input and output are searchable.
    let (hits, _) = reader
        .search_sessions("tool_café_target.rs", cancel.clone())
        .unwrap();
    assert_eq!(hits.len(), 1);
    let (hits, _) = reader
        .search_sessions("tool_output_marker_88", cancel.clone())
        .unwrap();
    assert_eq!(hits.len(), 1);

    // Reasoning rows and archived sessions are excluded.
    assert!(reader
        .search_sessions("hidden_reasoning_only_secret", cancel.clone())
        .unwrap()
        .0
        .is_empty());
    assert!(reader
        .search_sessions("archived_only_token_321", cancel.clone())
        .unwrap()
        .0
        .is_empty());

    // Title search still works via crate::search::titles.
    let (hits, _) = reader
        .search_sessions("TitleOnlyMatch", cancel.clone())
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].target, crate::search::Target::Conversation(blob_id));

    // Cancellation returns empty and does not break subsequent store operations.
    assert!(reader
        .search_sessions("100%_literal", Arc::new(AtomicBool::new(true)))
        .unwrap()
        .0
        .is_empty());
    let (hits, _) = reader.search_sessions("100%_literal", cancel).unwrap();
    assert_eq!(hits.len(), 2);
}

#[test]
fn multiple_drafts_migrate_and_reopen_per_session() {
    use crate::follow_up::Message;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("natsu.db");
    let store = Store::open_natsu(&path).unwrap();
    let (id, _) = saved(
        &store,
        json!([{"role":"user","id":"old","draft":true,"text":"Legacy"}]),
    );
    let other = store.create("codex", "/other").unwrap().id;
    let mut state = store.follow_ups(id).unwrap();
    state.push_draft(Message {
        id: "new".into(),
        text: "New".into(),
        mode: Some("plan".into()),
        ..Default::default()
    });
    state.revision += 1;
    store.save_follow_ups(id, &state).unwrap();
    assert!(store.follow_ups(other).unwrap().draft.is_none());
    drop(store);
    let store = Store::open_natsu(&path).unwrap();
    let mut state = store.follow_ups(id).unwrap();
    assert_eq!(
        state.drafts().map(|m| m.text.as_str()).collect::<Vec<_>>(),
        ["Legacy", "New"]
    );
    assert_eq!(
        state.take_draft("new").unwrap().mode.as_deref(),
        Some("plan")
    );
    state.revision += 1;
    store.save_follow_ups(id, &state).unwrap();
    assert_eq!(store.follow_ups(id).unwrap().draft.unwrap().id, "old");
}

#[test]
fn shared_search_fts5_cjk_short_queries_and_special_syntax() {
    use std::sync::{atomic::AtomicBool, Arc};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fts5_cjk.db");
    let store = Store::open_natsu(&path).unwrap();
    store.conn.execute_batch(DESKTOP_MONO_SCHEMA).unwrap();

    // 40 unrelated blob sessions.
    for i in 0..40 {
        let id = store.create("codex", "/project").unwrap().id;
        store
            .shared_store_blocks(
                id,
                &[
                    json!({"id":format!("u-{i}"),"role":"user","text":format!("无关的历史对话内容 {i}")}),
                    json!({"id":format!("a-{i}"),"role":"assistant","text":format!("普通英文回复 {i}")}),
                ],
            )
            .unwrap();
    }
    // 10 unrelated indexed sessions.
    for i in 0..10 {
        let id = store.create("codex", "/project").unwrap().id;
        let original = store.persisted_session_id(id).unwrap();
        store
            .conn
            .execute("INSERT INTO mono_transcripts VALUES(?1)", [&original])
            .unwrap();
        store
            .shared_store_blocks(
                id,
                &[json!({"id":format!("mu-{i}"),"role":"user","text":format!("索引对话 {i}")})],
            )
            .unwrap();
    }

    // Matching blob session with 3+ char CJK, 1-2 char CJK, and FTS5 special syntax chars.
    let match_blob = store.create("codex", "/project").unwrap().id;
    store
        .shared_store_blocks(
            match_blob,
            &[
                json!({"id":"cb-u","role":"user","text":"讨论数据库迁移方案与漢字还有桜以及 say \"hello\" OR NOT * : - \\ 100%_literal"}),
                json!({"id":"cb-r","role":"reasoning","text":"仅在思考过程中出现的秘密词组"}),
            ],
        )
        .unwrap();

    // Matching indexed session with 3+ char CJK.
    let match_indexed = store.create("codex", "/project").unwrap().id;
    let match_indexed_orig = store.persisted_session_id(match_indexed).unwrap();
    store
        .conn
        .execute(
            "INSERT INTO mono_transcripts VALUES(?1)",
            [&match_indexed_orig],
        )
        .unwrap();
    store
        .shared_store_blocks(
            match_indexed,
            &[json!({"id":"ci-u","role":"user","text":"使用分布式事务索引加速检索"})],
        )
        .unwrap();

    store.backfill_search_index_batch(1000).unwrap();
    let reader = store.search_reader().unwrap().unwrap();
    let cancel = Arc::new(AtomicBool::new(false));

    // 3+ char pure CJK in blob session hits FTS5 and decodes only that 1 blob.
    BLOB_DECODES.with(|c| c.set(0));
    let (hits, truncated) = reader
        .search_sessions("数据库迁移方案", cancel.clone())
        .unwrap();
    assert!(!truncated);
    assert_eq!(hits.len(), 1);
    assert!(matches!(
        hits[0].target,
        crate::search::Target::Message { session, row: 0 } if session == match_blob
    ));
    assert_eq!(BLOB_DECODES.with(Cell::get), 1);

    // Unmatched 3+ char pure CJK decodes zero blobs.
    BLOB_DECODES.with(|c| c.set(0));
    let (hits, _) = reader
        .search_sessions("完全不存在的中文短语", cancel.clone())
        .unwrap();
    assert!(hits.is_empty());
    assert_eq!(BLOB_DECODES.with(Cell::get), 0);

    // Reasoning-only CJK text is excluded from session_search_text and decodes zero blobs.
    BLOB_DECODES.with(|c| c.set(0));
    let (hits, _) = reader
        .search_sessions("仅在思考过程中出现的秘密词组", cancel.clone())
        .unwrap();
    assert!(hits.is_empty());
    assert_eq!(BLOB_DECODES.with(Cell::get), 0);

    // 3+ char pure CJK in indexed session decodes zero blobs.
    BLOB_DECODES.with(|c| c.set(0));
    let (hits, _) = reader
        .search_sessions("分布式事务索引", cancel.clone())
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert!(matches!(
        hits[0].target,
        crate::search::Target::Message { session, row: 0 } if session == match_indexed
    ));
    assert_eq!(BLOB_DECODES.with(Cell::get), 0);

    // 2-char and 1-char CJK queries use the compact short filter
    // and decode only the 1 matching blob.
    for short_query in ["漢字", "桜"] {
        BLOB_DECODES.with(|c| c.set(0));
        let (hits, _) = reader.search_sessions(short_query, cancel.clone()).unwrap();
        assert_eq!(hits.len(), 1, "short query {short_query:?}");
        assert!(matches!(
            hits[0].target,
            crate::search::Target::Message { session, row: 0 } if session == match_blob
        ));
        assert_eq!(
            BLOB_DECODES.with(Cell::get),
            1,
            "short query {short_query:?}"
        );
    }

    // FTS5 special syntax characters must match literally without syntax errors.
    BLOB_DECODES.with(|c| c.set(0));
    let (hits, _) = reader
        .search_sessions("\"hello\" OR NOT * : - \\", cancel.clone())
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(BLOB_DECODES.with(Cell::get), 1);

    // Cancellation interrupts immediately and returns empty without error.
    let (hits, truncated) = reader
        .search_sessions("数据库迁移方案", Arc::new(AtomicBool::new(true)))
        .unwrap();
    assert!(!truncated);
    assert!(hits.is_empty());
}

#[test]
fn shared_search_external_sql_update_and_incremental_backfill() {
    use std::sync::{atomic::AtomicBool, Arc};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("external_update.db");
    let store = Store::open_natsu(&path).unwrap();

    for i in 0..20 {
        let id = store.create("codex", "/project").unwrap().id;
        store
            .shared_store_blocks(
                id,
                &[json!({"id":format!("u-{i}"),"role":"user","text":format!("历史记录 {i}")})],
            )
            .unwrap();
    }
    let target = store.create("codex", "/project").unwrap().id;
    let target_orig = store.persisted_session_id(target).unwrap();
    store
        .shared_store_blocks(
            target,
            &[json!({"id":"t-1","role":"user","text":"旧版本的对话内容"})],
        )
        .unwrap();

    store.backfill_search_index_batch(1000).unwrap();
    // Simulate an external process (e.g. Tauri desktop app) updating blocks_json
    // and updated_at directly via SQL without touching session_search_text.
    let external_blocks =
        json!([{"id":"t-1","role":"user","text":"外部进程写入的最新中文内容"}]).to_string();
    store
        .conn
        .execute(
            "UPDATE sessions SET blocks_json = ?1, updated_at = updated_at + 1000 WHERE id = ?2",
            params![external_blocks, &target_orig],
        )
        .unwrap();

    let reader = store.search_reader().unwrap().unwrap();
    let cancel = Arc::new(AtomicBool::new(false));

    // Read-only connection immediately finds the externally updated session via
    // stale-session fallback, decoding only that 1 stale session (not the 20 synced ones).
    BLOB_DECODES.with(|c| c.set(0));
    let (hits, _) = reader
        .search_sessions("外部进程写入的最新中文内容", cancel.clone())
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert!(matches!(
        hits[0].target,
        crate::search::Target::Message { session, row: 0 } if session == target
    ));
    assert_eq!(BLOB_DECODES.with(Cell::get), 1);

    // Unmatched CJK query only falls back on the 1 stale session, never the 20 synced ones.
    BLOB_DECODES.with(|c| c.set(0));
    let (hits, _) = reader
        .search_sessions("不存在的词组测试", cancel.clone())
        .unwrap();
    assert!(hits.is_empty());
    assert_eq!(BLOB_DECODES.with(Cell::get), 1);

    // Incremental backfill brings the stale session back in sync.
    assert_eq!(store.backfill_search_index_batch(10).unwrap(), 1);
    assert_eq!(store.backfill_search_index_batch(10).unwrap(), 0);

    // After backfill, unmatched CJK query decodes 0 blobs and matched query hits FTS5.
    BLOB_DECODES.with(|c| c.set(0));
    assert!(reader
        .search_sessions("不存在的词组测试", cancel.clone())
        .unwrap()
        .0
        .is_empty());
    assert_eq!(BLOB_DECODES.with(Cell::get), 0);

    BLOB_DECODES.with(|c| c.set(0));
    let (hits, _) = reader
        .search_sessions("外部进程写入的最新中文内容", cancel)
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(BLOB_DECODES.with(Cell::get), 1);
}

#[test]
fn shared_search_read_only_legacy_db_without_fts_tables_falls_back_cleanly() {
    use std::sync::{atomic::AtomicBool, Arc};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy_no_fts.db");
    {
        let store = Store::open_natsu(&path).unwrap();
        let id = store.create("codex", "/project").unwrap().id;
        store
            .shared_store_blocks(
                id,
                &[json!({"id":"l-1","role":"user","text":"Legacy ASCII_needle and 中文回退验证"})],
            )
            .unwrap();
        // Remove FTS tables to simulate a database last opened by an older version.
        store
            .conn
            .execute_batch(
                "DROP TRIGGER IF EXISTS session_search_dirty;
                 DROP TRIGGER IF EXISTS session_search_text_ad;
                 DROP TRIGGER IF EXISTS session_search_text_au;
                 DROP TABLE IF EXISTS session_search_fts;
                 DROP TABLE IF EXISTS session_search_text;",
            )
            .unwrap();
    }

    let reader = Store::read_natsu(&path).unwrap();
    assert!(!has_table(&reader.conn, "session_search_text").unwrap());
    assert!(!has_table(&reader.conn, "session_search_fts").unwrap());

    let cancel = Arc::new(AtomicBool::new(false));
    let (ascii_hits, _) = reader
        .search_sessions("ASCII_needle", cancel.clone())
        .unwrap();
    assert_eq!(ascii_hits.len(), 1);

    let (cjk_hits, _) = reader.search_sessions("中文回退验证", cancel).unwrap();
    assert_eq!(cjk_hits.len(), 1);

    // Still no DDL performed by read-only connection.
    assert!(!has_table(&reader.conn, "session_search_text").unwrap());
    assert!(!has_table(&reader.conn, "session_search_fts").unwrap());
}

#[test]
fn shared_search_delete_session_removes_fts_and_text_entries() {
    use std::sync::{atomic::AtomicBool, Arc};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("delete_fts.db");
    let mut store = Store::open_natsu(&path).unwrap();
    let id = store.create("codex", "/project").unwrap().id;
    store
        .shared_store_blocks(
            id,
            &[json!({"id":"d-1","role":"user","text":"即将删除的会话关键短语"})],
        )
        .unwrap();

    store.backfill_search_index_batch(1000).unwrap();
    let reader = store.search_reader().unwrap().unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    assert_eq!(
        reader
            .search_sessions("即将删除的会话关键短语", cancel.clone())
            .unwrap()
            .0
            .len(),
        1
    );

    store.delete(id).unwrap();

    let text_rows: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM session_search_text", [], |r| r.get(0))
        .unwrap();
    assert_eq!(text_rows, 0);
    let fts_rows: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM session_search_fts WHERE session_search_fts MATCH '\"即将删\"'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(fts_rows, 0);
    assert!(reader
        .search_sessions("即将删除的会话关键短语", cancel)
        .unwrap()
        .0
        .is_empty());
}

#[test]
fn transcript_export_reads_all_indexed_turns_without_moving_the_window() {
    let mut store = Store::open_natsu(Path::new(":memory:")).unwrap();
    let (id, _, blocks) = indexed_mono(&mut store, 25);
    let window = store.load(id).unwrap();
    let before = store.history_before(id).unwrap().unwrap();
    let full = crate::transcript_export::load_full_transcript(&store, id).unwrap();
    assert_eq!(full.rows, blocks::project(&blocks).unwrap());
    assert_eq!(store.history_before(id).unwrap(), Some(before));
    assert_eq!(store.load(id).unwrap().rows, window.rows);
}

#[test]
fn transcript_export_excludes_internal_and_synthetic_messages() {
    let rows = Store::export_blocks(&[
        json!({"role":"user","text":"你好","attachments":[{"path":"private"}]}),
        json!({"role":"assistant","text":"draft","draft":true}),
        json!({"role":"user","internal":true,"text":"private"}),
        json!({"role":"tasks","text":"private"}),
        json!({"role":"plan","text":"private"}),
        json!({"role":"assistant","text":"回答"}),
    ])
    .unwrap()
    .rows;
    assert_eq!(
        rows.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(),
        ["你好", "回答"]
    );
}

#[test]
fn shared_search_resumes_after_partial_fill_and_same_timestamp_edits() {
    use std::{
        sync::atomic::AtomicBool,
        time::{Duration, Instant},
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("resume.db");
    {
        let store = Store::open_natsu(&path).unwrap();
        for i in 0..12 {
            let id = store.create("codex", "/project").unwrap().id;
            store
                .shared_store_blocks(
                    id,
                    &[json!({"role":"user","text":format!("needle{i} 中文搜索")})],
                )
                .unwrap();
        }
        store
            .conn
            .execute("UPDATE sessions SET updated_at=1", [])
            .unwrap();
        assert_eq!(store.backfill_search_index_batch(3).unwrap(), 3);
    }
    let store = Store::open_natsu(&path).unwrap();
    let hits = |q: &str| {
        store
            .search_sessions(q, Arc::new(AtomicBool::new(false)))
            .unwrap()
            .0
            .len()
    };
    assert_eq!(hits("中文搜索"), 12);
    let start = Instant::now();
    while store
        .conn
        .query_row("SELECT count(*) FROM session_search_text", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap()
        != 12
    {
        assert!(start.elapsed() < Duration::from_secs(15));
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(hits("中文搜索"), 12);
    let id = store
        .conn
        .query_row("SELECT id FROM sessions ORDER BY id LIMIT 1", [], |r| {
            r.get::<_, String>(0)
        })
        .unwrap();
    let handle = store.resolve_existing_session_id(&id).unwrap();
    for word in ["abcXbcd", "abcd", "a\0b后半部分"] {
        store
            .conn
            .execute(
                "UPDATE sessions SET blocks_json=?1 WHERE id=?2",
                params![json!([{"role":"user","text":word}]).to_string(), id],
            )
            .unwrap();
        assert_eq!(hits(word), 1);
        assert_eq!(store.backfill_search_index_batch(5).unwrap(), 1);
        assert_eq!(hits(word), 1);
        assert_eq!(hits("abcd"), usize::from(word == "abcd"));
        assert_eq!(hits("中文搜索"), 11);
    }
    assert_eq!(hits("后半部分"), 1);
    store.set_archived(handle, true).unwrap();
    assert_eq!(hits("半部"), 0);
    store.set_archived(handle, false).unwrap();
    assert_eq!(hits("半部"), 1);
    store
        .conn
        .execute_batch(
            "INSERT INTO session_search_fts(session_search_fts) VALUES('integrity-check')",
        )
        .unwrap();
}

#[test]
#[ignore = "forced FTS churn, separate from foreground timing"]
fn search_reindex_churn() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("churn.db");
    let mut store = Store::open_natsu(&path).unwrap();
    drop(store.shared.as_mut().unwrap().search_backfill.take());
    let id = store.create("codex", "/project").unwrap().id;
    let body = (0..1500u64)
        .map(|n| {
            format!(
                "module_{n} {:016x} 中英文检索\n",
                n.wrapping_mul(0x9e3779b97f4a7c15)
            )
        })
        .collect::<String>();
    for round in 1..=100 {
        store
            .shared_store_blocks(
                id,
                &[json!({"role":"user","text":format!("{body} version {round}")})],
            )
            .unwrap();
        assert_eq!(store.backfill_search_index_batch(1).unwrap(), 1);
        if [1, 10, 50, 100].contains(&round) {
            let c = &store.conn;
            let value = |q: &str| c.query_row(q, [], |r| r.get::<_, i64>(0)).unwrap();
            eprintln!(
                "cycle={round} db={} reusable={} fts={}",
                value("PRAGMA page_count") * value("PRAGMA page_size"),
                value("PRAGMA freelist_count") * value("PRAGMA page_size"),
                value("SELECT sum(pgsize) FROM dbstat WHERE name LIKE 'session_search_fts_%'")
            );
            assert_eq!(value("SELECT count(*) FROM session_search_fts"), 1);
            c.execute_batch(
                "INSERT INTO session_search_fts(session_search_fts) VALUES('integrity-check')",
            )
            .unwrap();
        }
    }
}

#[test]
fn search_budget_stops_high_entropy_growth_and_preserves_fallback() {
    use std::sync::atomic::AtomicBool;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("entropy.db");
    let mut store = Store::open_natsu(&path).unwrap();
    drop(store.shared.as_mut().unwrap().search_backfill.take());
    let mut seed = 5u64;
    for i in 0..32 {
        let text = (0..20000)
            .map(|_| {
                seed = seed * 16807 % 2147483647;
                char::from_u32(19968 + (seed % 1000) as u32).unwrap()
            })
            .collect::<String>();
        let raw = json!([{"role":"user","text":format!("{text} needle-{i:02}")}]).to_string();
        store.conn.execute("INSERT INTO sessions(id,cwd,harness,model,runtime_mode,title,blocks_json,created_at,updated_at,has_user_message)
              VALUES(?1,'/project','codex','gpt-5','default','seed',?2,1,1,1)",params![format!("{i:02}"),raw]).unwrap();
    }
    drop(store);
    let mut store = Store::open_natsu(&path).unwrap();
    drop(store.shared.as_mut().unwrap().search_backfill.take());
    let scalar = |q: &str| store.conn.query_row(q, [], |r| r.get::<_, i64>(0)).unwrap();
    let before = scalar("PRAGMA page_count");
    search_index::run_test_backfill(&path);
    let count = scalar("SELECT count(*) FROM session_search_text");
    let growth = (scalar("PRAGMA page_count") - before) * scalar("PRAGMA page_size");
    let tracked = scalar("SELECT used_bytes FROM session_search_budget");
    eprintln!("indexed={count} allocated_delta={growth} live_delta={tracked}");
    assert!((1..32).contains(&count));
    assert!((4 << 20..6 << 20).contains(&tracked));
    assert!(growth < 7 << 20);
    for q in ["needle-00", "needle-31"] {
        assert_eq!(
            store
                .search_sessions(q, Arc::new(AtomicBool::new(false)))
                .unwrap()
                .0
                .len(),
            1
        );
    }
}
