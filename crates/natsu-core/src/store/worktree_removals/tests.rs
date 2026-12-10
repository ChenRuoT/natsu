use super::*;
use serde_json::Value;

struct Fixture {
    _temp: tempfile::TempDir,
    db: std::path::PathBuf,
    main: String,
    tree: String,
}

impl Fixture {
    /// A main checkout and a worktree whose Git link (`.git`) exists.
    fn new(db: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let main = temp.path().join("project");
        let tree = temp.path().join("project-worktrees").join("feature");
        std::fs::create_dir_all(&main).unwrap();
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::write(tree.join(".git"), "gitdir: elsewhere\n").unwrap();
        Self {
            db: temp.path().join(db),
            main: crate::scm::path_to_js(&main),
            tree: crate::scm::path_to_js(&tree),
            _temp: temp,
        }
    }
    fn open(&self) -> Store {
        if self.db.ends_with("natsu.db") {
            Store::open_natsu(&self.db).unwrap()
        } else {
            Store::open(&self.db).unwrap()
        }
    }
    /// Git removed the worktree: its link is gone.
    fn unlink(&self) {
        std::fs::remove_file(Path::new(&self.tree).join(".git")).unwrap();
    }
}

fn cwd(store: &Store, id: i64) -> String {
    store
        .sessions()
        .unwrap()
        .into_iter()
        .find(|s| s.id == id)
        .unwrap()
        .cwd
}

fn removed(store: &Store, id: i64) -> bool {
    store
        .agent_settings(id)
        .unwrap()
        .unwrap_or_default()
        .worktree_removed
}

fn journal(store: &Store) -> Vec<(String, Value)> {
    store
        .conn
        .prepare("SELECT path, sessions_json FROM worktree_removals")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get::<_, String>(1)?)))
        .unwrap()
        .map(|row| {
            let (path, raw) = row.unwrap();
            (path, serde_json::from_str(&raw).unwrap())
        })
        .collect()
}

fn removal_restores_or_settles(db: &str) {
    let f = Fixture::new(db);
    let store = f.open();
    let id = store.create("codex", &f.tree).unwrap().id;
    let other = store.create("codex", &f.main).unwrap().id;

    // Git fails: the sessions get their worktree back and the journal goes.
    let detached = store.begin_worktree_removal(&f.tree, &f.main).unwrap();
    assert_eq!(detached.len(), 1);
    assert_eq!(cwd(&store, id), f.main);
    assert!(removed(&store, id));
    let rows = journal(&store);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, f.tree);
    // The desktop app's SessionBeforeRemoval fields.
    let entry = &rows[0].1[0];
    assert_eq!(entry["cwd"], f.tree.as_str());
    assert_eq!(entry["detached_cwd"], f.main.as_str());
    assert!(entry["id"].is_string());
    store.finish_worktree_removal(&f.tree, true).unwrap();
    assert_eq!(cwd(&store, id), f.tree);
    assert!(!removed(&store, id));
    assert_eq!(cwd(&store, other), f.main);
    assert!(journal(&store).is_empty());

    // A crash before Git finished: reopening restores them.
    store.begin_worktree_removal(&f.tree, &f.main).unwrap();
    drop(store);
    let store = f.open();
    assert_eq!(cwd(&store, id), f.tree);
    assert!(!removed(&store, id));
    assert!(journal(&store).is_empty());

    // A crash after Git removed it: reopening keeps them detached.
    store.begin_worktree_removal(&f.tree, &f.main).unwrap();
    f.unlink();
    drop(store);
    let store = f.open();
    assert_eq!(cwd(&store, id), f.main);
    assert!(removed(&store, id));
    assert!(journal(&store).is_empty());
}

#[test]
fn shared_database_removal_restores_or_settles_its_sessions() {
    removal_restores_or_settles("natsu.db");
}

#[test]
fn prototype_removal_restores_or_settles_its_sessions() {
    removal_restores_or_settles("native.db");
}

#[test]
fn a_session_changed_since_detaching_is_not_restored() {
    let f = Fixture::new("natsu.db");
    let store = f.open();
    let id = store.create("codex", &f.tree).unwrap().id;
    store.begin_worktree_removal(&f.tree, &f.main).unwrap();
    // The user moved it elsewhere before the failed removal was settled.
    let original = store.persisted_session_id(id).unwrap();
    store
        .conn
        .execute(
            "UPDATE sessions SET cwd = '/elsewhere' WHERE id = ?1",
            [&original],
        )
        .unwrap();
    store.finish_worktree_removal(&f.tree, true).unwrap();
    assert_eq!(cwd(&store, id), "/elsewhere");
    assert!(journal(&store).is_empty());
}

#[test]
fn a_journal_the_desktop_app_left_is_settled_on_open() {
    let f = Fixture::new("natsu.db");
    let store = f.open();
    let id = store.create("codex", &f.main).unwrap().id;
    let original = store.persisted_session_id(id).unwrap();
    // As src-tauri prepare_removal leaves a session it detached.
    store
        .conn
        .execute(
            "UPDATE sessions SET worktree_removed = 1, worktree_cwd = ?2, cwd = ?3,
               branch = NULL, provider_session_id = NULL WHERE id = ?1",
            params![original, f.tree, f.main],
        )
        .unwrap();
    let entry = serde_json::json!([{
        "id": original, "cwd": f.tree, "worktree_cwd": null, "branch": "feature",
        "provider_session_id": "thread-1", "context_used": null, "context_window": null,
        "in_flight_cwd": null, "in_flight_sort_index": null, "detached_cwd": f.main
    }]);
    store
        .conn
        .execute(
            "INSERT INTO worktree_removals (path, sessions_json) VALUES (?1, ?2)",
            params![f.tree, entry.to_string()],
        )
        .unwrap();
    drop(store);
    let store = f.open();
    assert!(journal(&store).is_empty());
    let (cwd, branch, thread, removed): (String, Option<String>, Option<String>, bool) = store
        .conn
        .query_row(
            "SELECT cwd, branch, provider_session_id, worktree_removed FROM sessions WHERE id = ?1",
            [&original],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        (cwd.as_str(), branch.as_deref(), thread.as_deref(), removed),
        (f.tree.as_str(), Some("feature"), Some("thread-1"), false)
    );
}

fn provider(store: &Store, id: i64) -> Option<String> {
    store
        .sessions()
        .unwrap()
        .into_iter()
        .find(|s| s.id == id)
        .unwrap()
        .provider_id
}

/// A session an earlier removal detached lives on the main copy; removing a
/// new worktree at the same path must neither detach it again (wiping its
/// live thread) nor, when Git fails, attach it to the new worktree.
fn an_already_detached_session_is_left_alone(db: &str) {
    let f = Fixture::new(db);
    let store = f.open();
    let old = store.create("codex", &f.tree).unwrap().id;
    store.begin_worktree_removal(&f.tree, &f.main).unwrap();
    store.finish_worktree_removal(&f.tree, false).unwrap();
    assert!(removed(&store, old));
    store.provider_id(old, "thread-on-main").unwrap();

    // A new worktree at the same path, with its own session.
    let fresh = store.create("codex", &f.tree).unwrap().id;
    let detached = store.begin_worktree_removal(&f.tree, &f.main).unwrap();
    assert_eq!(
        detached.iter().map(|(s, _)| s.id).collect::<Vec<_>>(),
        [fresh]
    );
    assert_eq!(provider(&store, old).as_deref(), Some("thread-on-main"));
    assert_eq!(journal(&store)[0].1.as_array().unwrap().len(), 1);

    // Git fails: only the new worktree's session goes back.
    store.finish_worktree_removal(&f.tree, true).unwrap();
    assert_eq!(cwd(&store, fresh), f.tree);
    assert!(!removed(&store, fresh));
    assert_eq!(cwd(&store, old), f.main);
    assert!(removed(&store, old));
    assert_eq!(provider(&store, old).as_deref(), Some("thread-on-main"));
}

#[test]
fn shared_database_leaves_an_already_detached_session_alone() {
    an_already_detached_session_is_left_alone("natsu.db");
}

#[test]
fn prototype_leaves_an_already_detached_session_alone() {
    an_already_detached_session_is_left_alone("native.db");
}

#[test]
fn shared_detach_clears_what_the_desktop_app_clears() {
    let f = Fixture::new("natsu.db");
    let store = f.open();
    let id = store.create("codex", &f.tree).unwrap().id;
    let original = store.persisted_session_id(id).unwrap();
    // An empty worktree_cwd falls back to cwd, as NULLIF does.
    store
        .conn
        .execute(
            "UPDATE sessions SET worktree_cwd = '', branch = 'feature',
               context_used = 10, context_window = 100 WHERE id = ?1",
            [&original],
        )
        .unwrap();
    store
        .conn
        .execute(
            "INSERT INTO in_flight_sessions (session_id, cwd, sort_index) VALUES (?1, ?2, 3)",
            params![original, f.tree],
        )
        .unwrap();
    assert_eq!(
        store
            .begin_worktree_removal(&f.tree, &f.main)
            .unwrap()
            .len(),
        1
    );
    let row: (Option<String>, Option<i64>, Option<i64>, String, i64) = store
        .conn
        .query_row(
            "SELECT branch, context_used, context_window, worktree_cwd,
               (SELECT COUNT(*) FROM in_flight_sessions WHERE session_id = ?1)
             FROM sessions WHERE id = ?1",
            [&original],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap();
    assert_eq!(row, (None, None, None, f.tree.clone(), 0));

    // Restoring brings all of it back.
    store.finish_worktree_removal(&f.tree, true).unwrap();
    let row: (Option<String>, Option<i64>, i64) = store
        .conn
        .query_row(
            "SELECT branch, context_used,
               (SELECT COUNT(*) FROM in_flight_sessions WHERE session_id = ?1)
             FROM sessions WHERE id = ?1",
            [&original],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(row, (Some("feature".into()), Some(10), 1));
}

#[test]
fn a_journal_row_is_found_however_its_path_is_spelled() {
    let f = Fixture::new("native.db");
    let store = f.open();
    let id = store.create("codex", &f.tree).unwrap().id;
    store.begin_worktree_removal(&f.tree, &f.main).unwrap();
    let spelled = if cfg!(windows) {
        format!("{}\\", f.tree.replace('/', "\\").to_uppercase())
    } else {
        format!("{}/", f.tree)
    };
    store.finish_worktree_removal(&spelled, true).unwrap();
    assert!(journal(&store).is_empty());
    assert_eq!(cwd(&store, id), f.tree);
}

#[test]
fn reconciling_continues_past_a_row_it_cannot_settle() {
    let f = Fixture::new("natsu.db");
    let store = f.open();
    let id = store.create("codex", &f.tree).unwrap().id;
    store.begin_worktree_removal(&f.tree, &f.main).unwrap();
    // A damaged row for another worktree whose link survived, so it must be
    // read to restore, sorted before the good one.
    let broken = Path::new(&f.main).join("aaa-broken");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join(".git"), "gitdir: elsewhere\n").unwrap();
    let broken = crate::scm::path_to_js(&broken);
    store
        .conn
        .execute(
            "INSERT INTO worktree_removals (path, sessions_json) VALUES (?1, 'not json')",
            [&broken],
        )
        .unwrap();
    assert!(store.reconcile_worktree_removals().is_err());
    // The good row was settled anyway; the broken one waits.
    assert_eq!(cwd(&store, id), f.tree);
    let rows = journal_paths(&store);
    assert_eq!(rows, [broken]);
}

fn journal_paths(store: &Store) -> Vec<String> {
    store
        .conn
        .prepare("SELECT path FROM worktree_removals")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}
