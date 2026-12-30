-- New installations only. An existing v19+ database gets only the CREATE ... IF NOT EXISTS
-- tables and indexes the desktop app restores on every open (store/teams.rs).
CREATE TABLE sessions (
 id TEXT PRIMARY KEY, cwd TEXT NOT NULL, harness TEXT NOT NULL,
 model TEXT NOT NULL, model_settings TEXT NOT NULL DEFAULT '{}',
 runtime_mode TEXT NOT NULL, title TEXT NOT NULL, provider_session_id TEXT,
 blocks_json TEXT NOT NULL DEFAULT '[]', created_at INTEGER NOT NULL,
 updated_at INTEGER NOT NULL, branch TEXT, context_used INTEGER, context_window INTEGER,
 archived INTEGER NOT NULL DEFAULT 0, worktree_cwd TEXT,
 has_user_message INTEGER NOT NULL DEFAULT 0, pinned INTEGER NOT NULL DEFAULT 0,
 linked_work_item_json TEXT, provider_account_id TEXT,
 worktree_removed INTEGER NOT NULL DEFAULT 0, is_draft INTEGER NOT NULL DEFAULT 0,
 automation_id TEXT, queued_messages_json TEXT NOT NULL DEFAULT '[]',
 queue_status TEXT, sidebar_hidden INTEGER NOT NULL DEFAULT 0, inbox_ask TEXT
);
CREATE TABLE schema_migrations(version INTEGER PRIMARY KEY, applied_at INTEGER NOT NULL);
INSERT INTO schema_migrations VALUES(19,0);
CREATE TABLE workspace_snapshot(id INTEGER PRIMARY KEY CHECK(id=1),
 snapshot_json TEXT NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE in_flight_sessions(session_id TEXT PRIMARY KEY,cwd TEXT NOT NULL,sort_index INTEGER NOT NULL);
CREATE TABLE notes(id TEXT PRIMARY KEY,slug TEXT NOT NULL UNIQUE,title TEXT NOT NULL,
 body TEXT NOT NULL DEFAULT '',tags_json TEXT NOT NULL DEFAULT '[]',source_session_id TEXT,
 source_cwd TEXT,slug_pending INTEGER NOT NULL DEFAULT 0,created_at INTEGER NOT NULL,
 updated_at INTEGER NOT NULL,content_kind TEXT NOT NULL DEFAULT 'note',artifact_kind TEXT);
CREATE TABLE session_reminders(session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
 due_at INTEGER NOT NULL CHECK(due_at>0),fired_at INTEGER);
CREATE INDEX session_reminders_pending ON session_reminders(due_at) WHERE fired_at IS NULL;
CREATE TABLE worktree_removals(path TEXT PRIMARY KEY,sessions_json TEXT NOT NULL);
CREATE TABLE orchestration_runs(lead_id TEXT PRIMARY KEY,state TEXT NOT NULL);
CREATE TABLE orchestration_sidebar(lead_id TEXT PRIMARY KEY,summary TEXT NOT NULL);
CREATE TABLE orchestration_workers(session_id TEXT PRIMARY KEY,lead_id TEXT NOT NULL);
CREATE TABLE swarm_runs(id TEXT PRIMARY KEY,lead_id TEXT NOT NULL,state TEXT NOT NULL,updated_at INTEGER NOT NULL);
CREATE INDEX swarm_runs_lead ON swarm_runs(lead_id,updated_at);
CREATE INDEX sessions_legacy_inbox ON sessions(id) WHERE inbox_ask IS NOT NULL;
CREATE INDEX sessions_cwd_cover_idx ON sessions(cwd,has_user_message,updated_at DESC,id,harness,
 model,runtime_mode,title,provider_session_id,created_at,branch,archived,pinned,
 linked_work_item_json,worktree_cwd,worktree_removed,is_draft,automation_id,sidebar_hidden);
CREATE INDEX IF NOT EXISTS sessions_updated_at_idx ON sessions(updated_at);
CREATE INDEX IF NOT EXISTS idx_sessions_harness_provider_session_id ON sessions(harness, provider_session_id) WHERE provider_session_id IS NOT NULL;
