-- Frozen copy of the team tables and session indexes in the Tauri desktop app, whose databases Natsu still opens.
CREATE TABLE IF NOT EXISTS worktree_removals (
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
CREATE INDEX IF NOT EXISTS swarm_runs_lead ON swarm_runs(lead_id, updated_at);
CREATE INDEX IF NOT EXISTS sessions_legacy_inbox
ON sessions (id) WHERE inbox_ask IS NOT NULL;
CREATE INDEX IF NOT EXISTS sessions_cwd_cover_idx
  ON sessions (cwd, has_user_message, updated_at DESC, id, harness,
               model, runtime_mode, title, provider_session_id,
               created_at, branch, archived, pinned,
               linked_work_item_json, worktree_cwd, worktree_removed,
               is_draft, automation_id, sidebar_hidden);
