//! Small sidebar metadata can be gathered before the UI constructs chat entities.
use super::{shared, Session, Store};
use crate::{agent::AccessMode, orchestration, session_groups};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct SessionSidebarMetadata {
    pub owners: HashMap<i64, super::ownership::Ownership>,
    pub worktrees: HashMap<i64, Option<String>>,
    pub details: HashMap<i64, MobileSessionMetadata>,
    pub drafts: HashSet<i64>,
    pub sidebar_hidden: HashSet<i64>,
    pub started_by: HashMap<i64, i64>,
    pub orchestrations: HashMap<i64, orchestration::Summary>,
    pub orchestration_workers: HashMap<i64, i64>,
    pub groups: HashMap<String, session_groups::Groups>,
    pub reminders: Vec<super::Reminder>,
    /// `details` is still empty; the shell loads it after the window opens.
    pub details_deferred: bool,
}

/// First-frame startup snapshot gathered in a single `sessions` scan.
#[derive(Default)]
pub struct StartupSnapshot {
    pub sessions: Vec<Session>,
    pub owners: HashMap<i64, super::ownership::Ownership>,
    pub worktrees: HashMap<i64, Option<String>>,
    pub drafts: HashSet<i64>,
    pub sidebar_hidden: HashSet<i64>,
    pub started_by: HashMap<i64, i64>,
}

impl StartupSnapshot {
    /// Add what the shell needs before it can act. Groups, reminders and team
    /// links are edited and saved as a whole, so a change made before they were
    /// loaded would overwrite the saved ones. `details` only labels rows and
    /// may arrive later.
    pub fn into_sidebar_metadata(
        self,
        store: &Store,
        projects: &[String],
    ) -> (Vec<Session>, SessionSidebarMetadata) {
        let metadata = SessionSidebarMetadata {
            owners: self.owners,
            worktrees: self.worktrees,
            details: HashMap::new(),
            drafts: self.drafts,
            sidebar_hidden: self.sidebar_hidden,
            started_by: self.started_by,
            orchestrations: store.orchestration_summaries().unwrap_or_default(),
            orchestration_workers: store.orchestration_workers().unwrap_or_default(),
            groups: store.groups_batch(projects).unwrap_or_default(),
            reminders: store.reminders().unwrap_or_default(),
            details_deferred: true,
        };
        (self.sessions, metadata)
    }
}

/// Scalar fields sent to paired phones, including sessions with no live view.
/// Model IDs use the native representation, as agent_settings does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MobileSessionMetadata {
    pub model: Option<String>,
    pub branch: Option<String>,
    pub worktree_cwd: Option<String>,
    pub worktree_removed: bool,
    pub access: AccessMode,
}

type SidebarScanResult = (
    HashMap<i64, Option<String>>,
    HashMap<i64, MobileSessionMetadata>,
    HashSet<i64>,
    HashSet<i64>,
    HashMap<i64, i64>,
);

impl Store {
    fn saved_started_links(&self) -> Result<HashMap<i64, i64>, String> {
        self.settings_with_prefix("started-by:")?
            .into_iter()
            .map(|(child, value)| Ok((child, value.trim().parse().map_err(|_| "Invalid caller")?)))
            .collect()
    }

    fn shared_startup_snapshot_sql(&self, has_cover_idx: bool, inline_inbox_ask: bool) -> String {
        let index = if has_cover_idx {
            " INDEXED BY sessions_cwd_cover_idx"
        } else {
            ""
        };
        let inbox_expr = if inline_inbox_ask {
            "CASE WHEN inbox_ask IS NOT NULL THEN 1 ELSE 0 END"
        } else {
            "0"
        };
        format!(
            "SELECT id,title,harness,cwd,provider_session_id,updated_at,{},{},{},{},{},{},{},{} FROM sessions{index}",
            self.shared_field(
                "has_user_message",
                "CASE WHEN blocks_json!='[]' THEN 1 ELSE 0 END"
            ),
            self.shared_field("archived", "0"),
            self.shared_field("pinned", "0"),
            self.shared_field("linked_work_item_json", "NULL"),
            self.shared_field("sidebar_hidden", "0"),
            self.shared_field("worktree_cwd", "NULL"),
            self.shared_field("is_draft", "0"),
            inbox_expr,
        )
    }

    fn shared_sidebar_scan_sql(&self, has_cover_idx: bool) -> String {
        let index = if has_cover_idx {
            " INDEXED BY sessions_cwd_cover_idx"
        } else {
            ""
        };
        format!(
            "SELECT id,harness,substr(model,1,512),substr({},1,512),{},coalesce({},0),coalesce({},'supervised'),{},{} FROM sessions{index}",
            self.shared_field("branch", "NULL"),
            self.shared_field("worktree_cwd", "NULL"),
            self.shared_field("worktree_removed", "0"),
            self.shared_field("runtime_mode", "'supervised'"),
            self.shared_field("is_draft", "0"),
            self.shared_field("sidebar_hidden", "0"),
        )
    }

    /// Reads the startup session list and first-frame session-level metadata
    /// (`worktrees`, `drafts`, `sidebar_hidden`, `started_by`, plus `owners`)
    /// in a single scan of `sessions` (shared mode) or `native_sessions`
    /// (native mode), without querying `reminders`, `orchestrations`,
    /// `orchestration_workers` (unless needed to filter hidden `/operator`
    /// launches), or project `groups`.
    pub fn startup_snapshot(&self) -> Result<StartupSnapshot, String> {
        if self.shared.is_some() {
            self.shared_startup_snapshot()
        } else {
            self.native_startup_snapshot()
        }
    }

    fn shared_startup_snapshot(&self) -> Result<StartupSnapshot, String> {
        let has_cover_idx = self.shared_has_index("sessions_cwd_cover_idx")?;
        let has_inbox_col = self.shared_has_column("inbox_ask");
        let inline_inbox_ask = has_inbox_col && !has_cover_idx;
        let inbox_ask_ids = if has_inbox_col && has_cover_idx {
            let mut stmt = self
                .conn
                .prepare("SELECT id FROM sessions WHERE inbox_ask IS NOT NULL")
                .map_err(|e| e.to_string())?;
            let ids = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?
                .collect::<rusqlite::Result<HashSet<_>>>()
                .map_err(|e| e.to_string())?;
            ids
        } else {
            HashSet::new()
        };

        let query_sql = self.shared_startup_snapshot_sql(has_cover_idx, inline_inbox_ask);
        let mut stmt = self.conn.prepare(&query_sql).map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;

        let mut sessions = Vec::new();
        let mut worktrees = HashMap::new();
        let mut drafts = HashSet::new();
        let mut sidebar_hidden = HashSet::new();
        let mut originals = HashMap::new();
        let mut all_ids = HashSet::new();
        let mut shown_for_links = HashSet::new();
        let mut link_rows: Vec<(i64, String, bool)> = Vec::new();

        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let original: String = row.get(0).map_err(|e| e.to_string())?;
            let id = self.shared_register(&original)?;
            let is_hidden: bool = row.get(10).map_err(|e| e.to_string())?;
            let worktree_cwd: Option<String> = row.get(11).map_err(|e| e.to_string())?;
            let is_draft: bool = row.get(12).map_err(|e| e.to_string())?;
            let is_inbox_ask = if inline_inbox_ask {
                row.get::<_, bool>(13).map_err(|e| e.to_string())?
            } else {
                inbox_ask_ids.contains(&original)
            };

            worktrees.insert(id, worktree_cwd);
            if is_draft {
                drafts.insert(id);
            }
            if is_hidden {
                sidebar_hidden.insert(id);
            } else {
                shown_for_links.insert(original.clone());
            }
            all_ids.insert(original.clone());
            link_rows.push((id, original.clone(), is_hidden));

            if !is_inbox_ask {
                originals.insert(id, original);
                sessions.push(Session {
                    id,
                    title: row.get(1).map_err(|e| e.to_string())?,
                    provider: row.get(2).map_err(|e| e.to_string())?,
                    cwd: row.get(3).map_err(|e| e.to_string())?,
                    provider_id: row.get(4).map_err(|e| e.to_string())?,
                    updated_at: row.get::<_, i64>(5).map_err(|e| e.to_string())?.max(0) as u64,
                    has_messages: row.get(6).map_err(|e| e.to_string())?,
                    archived: row.get(7).map_err(|e| e.to_string())?,
                    pinned: row.get(8).map_err(|e| e.to_string())?,
                    work_item: row
                        .get::<_, Option<String>>(9)
                        .map_err(|e| e.to_string())?
                        .and_then(|raw| serde_json::from_str(&raw).ok()),
                });
            }
        }
        drop(rows);
        drop(stmt);

        // Preserve shared_session_index(SessionIndex::All)'s hidden `/operator`
        // filtering. Only query `orchestration_workers` if there is actually a
        // hidden `app-*` session whose caller could be a team worker.
        let has_hidden_sessions = sessions.iter().any(|s| sidebar_hidden.contains(&s.id));
        if has_hidden_sessions {
            let needs_team_check = sessions
                .iter()
                .any(|s| sidebar_hidden.contains(&s.id) && originals[&s.id].starts_with("app-"));
            let team =
                if needs_team_check && shared::has_table(&self.conn, "orchestration_workers")? {
                    let mut query = self
                        .conn
                        .prepare("SELECT session_id FROM orchestration_workers")
                        .map_err(|e| e.to_string())?;
                    let workers = query
                        .query_map([], |r| r.get::<_, String>(0))
                        .map_err(|e| e.to_string())?
                        .collect::<rusqlite::Result<HashSet<_>>>()
                        .map_err(|e| e.to_string())?;
                    workers
                } else {
                    HashSet::new()
                };
            let shown: HashMap<_, _> = sessions
                .iter()
                .filter(|s| {
                    !sidebar_hidden.contains(&s.id)
                        && s.has_messages
                        && !team.contains(&originals[&s.id])
                })
                .map(|s| (originals[&s.id].clone(), s.cwd.clone()))
                .collect();
            let shown_ids: HashSet<String> = shown.keys().cloned().collect();
            sessions.retain(|s| {
                !sidebar_hidden.contains(&s.id)
                    || shared::started_caller(&originals[&s.id], &shown_ids)
                        .is_some_and(|caller| shown[caller] == s.cwd)
            });
        }

        let mut started_by = HashMap::new();
        for (id, original, is_hidden) in &link_rows {
            let pool = if *is_hidden {
                &shown_for_links
            } else {
                &all_ids
            };
            if let Some(caller) = shared::started_caller(original, pool) {
                started_by.insert(*id, self.shared_register(caller)?);
            }
        }
        started_by.extend(self.saved_started_links()?);

        let sessions = self.merge_remote_sessions(sessions)?;
        let owners = self.checkout_owners().unwrap_or_default();

        Ok(StartupSnapshot {
            sessions,
            owners,
            worktrees,
            drafts,
            sidebar_hidden,
            started_by,
        })
    }

    fn native_startup_snapshot(&self) -> Result<StartupSnapshot, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT s.id,s.title,s.provider,s.cwd,s.provider_id,
                 CASE WHEN EXISTS(SELECT 1 FROM native_rows WHERE session_id=s.id)
                   OR (json_valid(f.value) AND (json_type(f.value,'$.draft')='object' OR coalesce(json_array_length(f.value,'$.messages'),0)>0))
                 THEN 1 ELSE 0 END,
                 s.updated_at,s.archived,s.pinned,s.work_item,
                 CASE WHEN json_valid(a.value) AND json_type(a.value,'$.worktree_cwd')='text' THEN json_extract(a.value,'$.worktree_cwd') END,
                 CASE WHEN json_valid(f.value) AND json_type(f.value,'$.draft')='object' THEN 1 ELSE 0 END,
                 EXISTS(SELECT 1 FROM native_settings WHERE key='inbox-ask:'||s.id)
                 FROM native_sessions s
                 LEFT JOIN native_settings a ON a.key='agent:'||s.id
                 LEFT JOIN native_settings f ON f.key='follow-up:'||s.id",
            )
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;

        let mut sessions = Vec::new();
        let mut worktrees = HashMap::new();
        let mut drafts = HashSet::new();
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let id: i64 = row.get(0).map_err(|e| e.to_string())?;
            let worktree_cwd: Option<String> = row.get(10).map_err(|e| e.to_string())?;
            let is_draft: bool = row.get(11).map_err(|e| e.to_string())?;
            let is_inbox_ask: bool = row.get(12).map_err(|e| e.to_string())?;
            worktrees.insert(id, worktree_cwd);
            if is_draft {
                drafts.insert(id);
            }
            if !is_inbox_ask {
                sessions.push(Session {
                    id,
                    title: row.get(1).map_err(|e| e.to_string())?,
                    provider: row.get(2).map_err(|e| e.to_string())?,
                    cwd: row.get(3).map_err(|e| e.to_string())?,
                    provider_id: row.get(4).map_err(|e| e.to_string())?,
                    has_messages: row.get(5).map_err(|e| e.to_string())?,
                    updated_at: row.get::<_, i64>(6).map_err(|e| e.to_string())?.max(0) as u64,
                    archived: row.get(7).map_err(|e| e.to_string())?,
                    pinned: row.get(8).map_err(|e| e.to_string())?,
                    work_item: row
                        .get::<_, Option<String>>(9)
                        .map_err(|e| e.to_string())?
                        .and_then(|text| serde_json::from_str(&text).ok()),
                });
            }
        }
        drop(rows);
        drop(stmt);

        let sessions = self.merge_remote_sessions(sessions)?;
        let started_by = self.saved_started_links()?;
        let owners = self.checkout_owners().unwrap_or_default();

        Ok(StartupSnapshot {
            sessions,
            owners,
            worktrees,
            drafts,
            sidebar_hidden: HashSet::new(),
            started_by,
        })
    }

    /// Loads `Groups` for multiple projects, using a single batched SQL query
    /// in native mode and in-memory lookups in shared mode.
    pub fn groups_batch(
        &self,
        projects: &[String],
    ) -> Result<HashMap<String, session_groups::Groups>, String> {
        if projects.is_empty() {
            return Ok(HashMap::new());
        }
        if self.shared.is_some() {
            return Ok(projects
                .iter()
                .filter_map(|project| {
                    self.shared_groups(project)
                        .ok()
                        .map(|groups| (project.clone(), groups))
                })
                .collect());
        }

        let mut out: HashMap<String, session_groups::Groups> = projects
            .iter()
            .map(|project| (project.clone(), session_groups::Groups::default()))
            .collect();
        for chunk in projects.chunks(500) {
            let placeholders = (1..=chunk.len())
                .map(|i| format!("?{i}"))
                .collect::<Vec<_>>()
                .join(",");
            let sql =
                format!("SELECT key, value FROM native_settings WHERE key IN ({placeholders})");
            let keys: Vec<String> = chunk.iter().map(|cwd| format!("groups:{cwd}")).collect();
            let mut stmt = self.conn.prepare(&sql).map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(rusqlite::params_from_iter(keys.iter()), |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })
                .map_err(|e| e.to_string())?;
            for row in rows {
                let (key, value) = row.map_err(|e| e.to_string())?;
                if let Some(project) = key.strip_prefix("groups:") {
                    let parsed = serde_json::from_str(&value).unwrap_or_default();
                    out.insert(project.to_string(), parsed);
                }
            }
        }
        Ok(out)
    }

    fn sidebar_session_scan(&self) -> Result<SidebarScanResult, String> {
        if self.shared.is_some() {
            let has_cover_idx = self.shared_has_index("sessions_cwd_cover_idx")?;
            let query_sql = self.shared_sidebar_scan_sql(has_cover_idx);
            let mut stmt = self.conn.prepare(&query_sql).map_err(|e| e.to_string())?;
            let mut rows = stmt.query([]).map_err(|e| e.to_string())?;

            let mut worktrees = HashMap::new();
            let mut details = HashMap::new();
            let mut drafts = HashSet::new();
            let mut sidebar_hidden = HashSet::new();
            let mut all_ids = HashSet::new();
            let mut shown_for_links = HashSet::new();
            let mut link_rows: Vec<(i64, String, bool)> = Vec::new();

            while let Some(row) = rows.next().map_err(|e| e.to_string())? {
                let original: String = row.get(0).map_err(|e| e.to_string())?;
                let provider: String = row.get(1).map_err(|e| e.to_string())?;
                let model: Option<String> = row.get(2).map_err(|e| e.to_string())?;
                let branch: Option<String> = row.get(3).map_err(|e| e.to_string())?;
                let worktree_cwd: Option<String> = row.get(4).map_err(|e| e.to_string())?;
                let worktree_removed: bool = row.get(5).map_err(|e| e.to_string())?;
                let access: String = row.get(6).map_err(|e| e.to_string())?;
                let is_draft: bool = row.get(7).map_err(|e| e.to_string())?;
                let is_hidden: bool = row.get(8).map_err(|e| e.to_string())?;

                let id = self.shared_register(&original)?;
                let mobile_worktree = worktree_cwd
                    .as_deref()
                    .map(|value| value.chars().take(4096).collect::<String>());
                worktrees.insert(id, worktree_cwd);
                details.insert(
                    id,
                    MobileSessionMetadata {
                        model: model
                            .as_deref()
                            .and_then(|model| super::native_model(model, &provider)),
                        branch,
                        worktree_cwd: mobile_worktree,
                        worktree_removed,
                        access: AccessMode::from_id(&access),
                    },
                );
                if is_draft {
                    drafts.insert(id);
                }
                if is_hidden {
                    sidebar_hidden.insert(id);
                } else {
                    shown_for_links.insert(original.clone());
                }
                all_ids.insert(original.clone());
                link_rows.push((id, original, is_hidden));
            }
            drop(rows);
            drop(stmt);

            let mut started_by = HashMap::new();
            for (id, original, is_hidden) in &link_rows {
                let pool = if *is_hidden {
                    &shown_for_links
                } else {
                    &all_ids
                };
                if let Some(caller) = shared::started_caller(original, pool) {
                    started_by.insert(*id, self.shared_register(caller)?);
                }
            }
            started_by.extend(self.saved_started_links()?);

            Ok((worktrees, details, drafts, sidebar_hidden, started_by))
        } else {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT n.id,n.provider,
                     CASE WHEN json_valid(a.value) THEN substr(json_extract(a.value,'$.model'),1,512) END,
                     CASE WHEN json_valid(a.value) AND json_type(a.value,'$.worktree_cwd')='text' THEN json_extract(a.value,'$.worktree_cwd') END,
                     CASE WHEN json_valid(a.value) THEN substr(json_extract(a.value,'$.worktree_cwd'),1,4096) END,
                     CASE WHEN json_valid(a.value) THEN coalesce(json_extract(a.value,'$.worktree_removed'),0) ELSE 0 END,
                     CASE WHEN json_valid(a.value) THEN coalesce(json_extract(a.value,'$.access'),'supervised') ELSE 'supervised' END,
                     CASE WHEN json_valid(f.value) AND json_type(f.value,'$.draft')='object' THEN 1 ELSE 0 END
                     FROM native_sessions n
                     LEFT JOIN native_settings a ON a.key='agent:'||n.id
                     LEFT JOIN native_settings f ON f.key='follow-up:'||n.id",
                )
                .map_err(|e| e.to_string())?;
            let mut rows = stmt.query([]).map_err(|e| e.to_string())?;

            let mut worktrees = HashMap::new();
            let mut details = HashMap::new();
            let mut drafts = HashSet::new();
            while let Some(row) = rows.next().map_err(|e| e.to_string())? {
                let id: i64 = row.get(0).map_err(|e| e.to_string())?;
                let provider: String = row.get(1).map_err(|e| e.to_string())?;
                let model: Option<String> = row.get(2).map_err(|e| e.to_string())?;
                let worktree_cwd: Option<String> = row.get(3).map_err(|e| e.to_string())?;
                let mobile_worktree: Option<String> = row.get(4).map_err(|e| e.to_string())?;
                let worktree_removed: bool = row.get(5).map_err(|e| e.to_string())?;
                let access: String = row.get(6).map_err(|e| e.to_string())?;
                let is_draft: bool = row.get(7).map_err(|e| e.to_string())?;

                worktrees.insert(id, worktree_cwd);
                details.insert(
                    id,
                    MobileSessionMetadata {
                        model: model
                            .as_deref()
                            .and_then(|model| super::native_model(model, &provider)),
                        branch: None,
                        worktree_cwd: mobile_worktree,
                        worktree_removed,
                        access: AccessMode::from_id(&access),
                    },
                );
                if is_draft {
                    drafts.insert(id);
                }
            }
            drop(rows);
            drop(stmt);

            let started_by = self.saved_started_links()?;
            Ok((worktrees, details, drafts, HashSet::new(), started_by))
        }
    }

    /// One bounded metadata query per publication. Never decode transcript
    /// bodies or model controls, or load a Conversation just to list it.
    pub fn mobile_session_metadata(&self) -> Result<HashMap<i64, MobileSessionMetadata>, String> {
        let shared = self.shared.is_some();
        let query = if shared {
            let index = if self.shared_has_index("sessions_cwd_cover_idx")? {
                " INDEXED BY sessions_cwd_cover_idx"
            } else {
                ""
            };
            format!(
                "SELECT id,harness,substr(model,1,512),substr({},1,512),substr({},1,4096),coalesce({},0),coalesce({},'supervised') FROM sessions{index}",
                self.shared_field("branch", "NULL"),
                self.shared_field("worktree_cwd", "NULL"),
                self.shared_field("worktree_removed", "0"),
                self.shared_field("runtime_mode", "'supervised'"),
            )
        } else {
            "SELECT cast(n.id AS TEXT),n.provider,
             CASE WHEN json_valid(s.value) THEN substr(json_extract(s.value,'$.model'),1,512) END,
             NULL,
             CASE WHEN json_valid(s.value) THEN substr(json_extract(s.value,'$.worktree_cwd'),1,4096) END,
             CASE WHEN json_valid(s.value) THEN coalesce(json_extract(s.value,'$.worktree_removed'),0) ELSE 0 END,
             CASE WHEN json_valid(s.value) THEN coalesce(json_extract(s.value,'$.access'),'supervised') ELSE 'supervised' END
             FROM native_sessions n LEFT JOIN native_settings s ON s.key='agent:'||n.id".into()
        };
        let mut statement = self.conn.prepare(&query).map_err(|e| e.to_string())?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, bool>(5)?,
                    row.get::<_, String>(6)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        let mut result = HashMap::new();
        for row in rows {
            let (id, provider, model, branch, worktree_cwd, worktree_removed, access) =
                row.map_err(|e| e.to_string())?;
            let id = if shared {
                self.shared_register(&id)?
            } else {
                id.parse::<i64>().map_err(|e| e.to_string())?
            };
            result.insert(
                id,
                MobileSessionMetadata {
                    model: model
                        .as_deref()
                        .and_then(|model| super::native_model(model, &provider)),
                    branch,
                    worktree_cwd,
                    worktree_removed,
                    access: AccessMode::from_id(&access),
                },
            );
        }
        Ok(result)
    }

    /// Reads no transcript bodies or full agent settings. Call this on a loader
    /// thread, before handing the snapshot to the interactive shell.
    pub fn session_sidebar_metadata(&self, projects: &[String]) -> SessionSidebarMetadata {
        let (worktrees, details, drafts, sidebar_hidden, started_by) =
            self.sidebar_session_scan().unwrap_or_default();
        SessionSidebarMetadata {
            owners: self.checkout_owners().unwrap_or_default(),
            worktrees,
            details,
            drafts,
            sidebar_hidden,
            started_by,
            orchestrations: self.orchestration_summaries().unwrap_or_default(),
            orchestration_workers: self.orchestration_workers().unwrap_or_default(),
            groups: self.groups_batch(projects).unwrap_or_default(),
            reminders: self.reminders().unwrap_or_default(),
            details_deferred: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn mobile_metadata_keeps_saved_branches_worktrees_models_and_access_without_decoding_history() {
        let store = Store::open_natsu(Path::new(":memory:")).unwrap();
        let session = store.create("claude", "/project").unwrap();
        let id = store.persisted_session_id(session.id).unwrap();
        store.conn.execute("UPDATE sessions SET model='claude:opus-5-5[effort=high]',branch='feature/mobile',worktree_cwd='/project-worktrees/mobile',runtime_mode='full-access',model_settings='broken JSON',blocks_json='broken JSON' WHERE id=?1", [&id]).unwrap();
        let metadata = store
            .mobile_session_metadata()
            .unwrap()
            .remove(&session.id)
            .unwrap();
        assert_eq!(metadata.model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(metadata.branch.as_deref(), Some("feature/mobile"));
        assert_eq!(
            metadata.worktree_cwd.as_deref(),
            Some("/project-worktrees/mobile")
        );
        assert_eq!(metadata.access, AccessMode::FullAccess);
        assert!(!metadata.worktree_removed);
        // Scalar updates need not change updated_at to appear on the phone.
        store.conn.execute("UPDATE sessions SET model='claude:sonnet',branch='main',worktree_removed=1,runtime_mode='read-only' WHERE id=?1", [&id]).unwrap();
        let next = store
            .mobile_session_metadata()
            .unwrap()
            .remove(&session.id)
            .unwrap();
        assert_eq!(next.model.as_deref(), Some("sonnet"));
        assert_eq!(next.branch.as_deref(), Some("main"));
        assert!(next.worktree_removed);
        assert_eq!(next.access, AccessMode::ReadOnly);
    }

    #[test]
    fn mobile_metadata_supports_legacy_defaults_and_invalid_settings_without_history_reads() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let first = store.create("codex", "/project").unwrap();
        let second = store.create("claude", "/other").unwrap();
        store.conn.execute("INSERT INTO native_settings(key,value) VALUES('agent:'||?1,?2)", rusqlite::params![first.id, serde_json::json!({"model":"codex:gpt-6.1-sol", "worktree_cwd":"/linked", "access":"auto", "worktree_removed":true}).to_string()]).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO native_settings(key,value) VALUES('agent:'||?1,'broken JSON')",
                [second.id],
            )
            .unwrap();
        store.conn.execute_batch("DROP TABLE native_rows").unwrap();
        let metadata = store.mobile_session_metadata().unwrap();
        assert_eq!(metadata[&first.id].model.as_deref(), Some("gpt-6.1-sol"));
        assert_eq!(metadata[&first.id].worktree_cwd.as_deref(), Some("/linked"));
        assert_eq!(metadata[&first.id].access, AccessMode::Auto);
        assert!(metadata[&first.id].worktree_removed);
        assert_eq!(metadata[&second.id], MobileSessionMetadata::default());
    }

    #[test]
    fn sidebar_snapshot_keeps_old_history_without_reading_transcripts() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let first = store.create("codex", "/work/first").unwrap();
        let second = store.create("claude", "/work/second").unwrap();
        // A malformed body must not be decoded while gathering sidebar state.
        store.conn.execute("INSERT INTO native_rows(session_id,row_ix,role,body,first) VALUES(?1,0,'user','not JSON',1)", [first.id]).unwrap();
        let snapshot = store.session_sidebar_metadata(&["/work/first".into()]);
        assert!(snapshot.worktrees.contains_key(&first.id));
        assert!(snapshot.worktrees.contains_key(&second.id));
        assert!(snapshot.details.contains_key(&first.id));
        assert!(snapshot.details.contains_key(&second.id));
        assert!(snapshot.groups.contains_key("/work/first"));
        assert!(!snapshot.groups.contains_key("/work/second"));
    }

    #[test]
    fn startup_snapshot_and_sidebar_scan_use_covering_index_on_v19_shared_db() {
        let store = Store::open_natsu(Path::new(":memory:")).unwrap();
        let _ = store.create("codex", "/project").unwrap();
        assert!(store.shared_has_index("sessions_cwd_cover_idx").unwrap());

        for sql in [
            store.shared_startup_snapshot_sql(true, false),
            store.shared_sidebar_scan_sql(true),
        ] {
            assert!(
                !sql.contains("blocks_json"),
                "v19+ query must not reference blocks_json: {sql}"
            );
            let mut stmt = store
                .conn
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap();
            let details: Vec<String> = stmt
                .query_map([], |r| r.get::<_, String>(3))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            assert_eq!(details.len(), 1, "expected single scan plan: {details:?}");
            assert!(
                details[0].contains("USING COVERING INDEX sessions_cwd_cover_idx"),
                "expected covering index scan, got: {:?}",
                details
            );
        }
    }

    #[test]
    fn startup_snapshot_matches_sessions_and_sidebar_metadata_in_v19_shared_db() {
        let mut store = Store::open_natsu(Path::new(":memory:")).unwrap();
        let caller = store.create("codex", "/project-a").unwrap();
        let caller_id = store.persisted_session_id(caller.id).unwrap();
        store
            .conn
            .execute(
                "UPDATE sessions SET has_user_message=1, worktree_cwd='/wt/a', is_draft=1, model='codex:gpt-5', branch='feat/a', runtime_mode='auto' WHERE id=?1",
                [&caller_id],
            )
            .unwrap();

        let (child, _) = store
            .shared_create_named("claude", "/project-a", &format!("app-{caller_id}-subtask"))
            .unwrap();
        let child_id = store.persisted_session_id(child.id).unwrap();
        store
            .conn
            .execute(
                "UPDATE sessions SET sidebar_hidden=1 WHERE id=?1",
                [&child_id],
            )
            .unwrap();

        let (inbox, _) = store
            .shared_create_named("codex", "/project-a", "inbox-hidden")
            .unwrap();
        let inbox_id = store.persisted_session_id(inbox.id).unwrap();
        store
            .conn
            .execute(
                "UPDATE sessions SET inbox_ask='{\"question\":\"hi\"}' WHERE id=?1",
                [&inbox_id],
            )
            .unwrap();

        let other = store.create("claude", "/project-b").unwrap();
        let mut groups_a = session_groups::Groups::default();
        groups_a.create_folder(&[caller.id], "folder-a".into());
        store.save_groups("/project-a", &groups_a).unwrap();
        let mut groups_b = session_groups::Groups::default();
        groups_b.create_folder(&[other.id], "folder-b".into());
        store.save_groups("/project-b", &groups_b).unwrap();
        store
            .set_reminders(&[caller.id], 1_900_000_000_000)
            .unwrap();

        let projects = vec!["/project-a".to_string(), "/project-b".to_string()];
        let expected_sessions = store.sessions().unwrap();
        let expected_meta = store.session_sidebar_metadata(&projects);

        let snapshot = store.startup_snapshot().unwrap();
        assert_eq!(snapshot.sessions, expected_sessions);
        assert_eq!(snapshot.owners, expected_meta.owners);
        assert_eq!(snapshot.worktrees, expected_meta.worktrees);
        assert_eq!(snapshot.drafts, expected_meta.drafts);
        assert_eq!(snapshot.sidebar_hidden, expected_meta.sidebar_hidden);
        assert_eq!(snapshot.started_by, expected_meta.started_by);
        assert!(snapshot.drafts.contains(&caller.id));
        assert!(snapshot.sidebar_hidden.contains(&child.id));
        assert_eq!(snapshot.started_by.get(&child.id), Some(&caller.id));
        assert!(!snapshot.sessions.iter().any(|s| s.id == inbox.id));
        assert_eq!(store.groups_batch(&projects).unwrap(), expected_meta.groups);
    }

    #[test]
    fn startup_snapshot_supports_legacy_and_readonly_shared_dbs_without_ddl() {
        let dir = std::env::temp_dir().join(format!(
            "natsu-startup-legacy-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("natsu.db");
        {
            // Minimal pre-v19 schema lacking sessions_cwd_cover_idx and optional columns.
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY);
                 INSERT INTO schema_migrations VALUES (10);
                 CREATE TABLE sessions (
                     id TEXT PRIMARY KEY,
                     cwd TEXT NOT NULL,
                     harness TEXT NOT NULL,
                     model TEXT NOT NULL,
                     model_settings TEXT NOT NULL,
                     runtime_mode TEXT NOT NULL,
                     title TEXT NOT NULL,
                     provider_session_id TEXT,
                     blocks_json TEXT NOT NULL,
                     created_at INTEGER NOT NULL,
                     updated_at INTEGER NOT NULL
                 );
                 INSERT INTO sessions VALUES(
                     'legacy-1', '/legacy', 'codex', 'codex:gpt-5', '{}',
                     'supervised', 'Legacy Chat', NULL, '[{\"role\":\"user\"}]', 100, 200
                 );",
            )
            .unwrap();
        }
        let before_bytes = std::fs::read(&path).unwrap();
        let store = Store::read_natsu(&path).unwrap();
        assert!(!store.shared_has_index("sessions_cwd_cover_idx").unwrap());

        let expected_sessions = store.sessions().unwrap();
        let expected_meta = store.session_sidebar_metadata(&["/legacy".into()]);
        let snapshot = store.startup_snapshot().unwrap();
        assert_eq!(snapshot.sessions, expected_sessions);
        assert_eq!(snapshot.sessions.len(), 1);
        assert!(snapshot.sessions[0].has_messages);
        assert_eq!(snapshot.worktrees, expected_meta.worktrees);
        assert_eq!(snapshot.drafts, expected_meta.drafts);
        assert_eq!(snapshot.sidebar_hidden, expected_meta.sidebar_hidden);
        assert_eq!(snapshot.started_by, expected_meta.started_by);
        assert_eq!(std::fs::read(&path).unwrap(), before_bytes);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn startup_snapshot_and_groups_batch_match_in_native_mode() {
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        let first = store.create("codex", "/work/a").unwrap();
        let second = store.create("claude", "/work/b").unwrap();
        let inbox = store.create("codex", "/work/a").unwrap();
        store
            .conn
            .execute(
                "INSERT INTO native_settings(key,value) VALUES('agent:'||?1,?2)",
                rusqlite::params![
                    first.id,
                    serde_json::json!({"worktree_cwd": "/work/a-wt", "model": "codex:gpt-5"})
                        .to_string()
                ],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO native_settings(key,value) VALUES('follow-up:'||?1,?2)",
                rusqlite::params![
                    first.id,
                    serde_json::json!({"draft": {"text": "wip"}}).to_string()
                ],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO native_settings(key,value) VALUES('inbox-ask:'||?1,'1')",
                [inbox.id],
            )
            .unwrap();
        store.save_started_link(second.id, first.id).unwrap();

        let mut groups_a = session_groups::Groups::default();
        groups_a.create_folder(&[first.id], "fa".into());
        store.save_groups("/work/a", &groups_a).unwrap();
        let mut groups_b = session_groups::Groups::default();
        groups_b.create_folder(&[second.id], "fb".into());
        store.save_groups("/work/b", &groups_b).unwrap();
        store
            .set_reminders(&[second.id], 1_900_000_000_000)
            .unwrap();

        let projects = vec![
            "/work/a".to_string(),
            "/work/b".to_string(),
            "/work/empty".to_string(),
        ];
        let expected_sessions = store.sessions().unwrap();
        let expected_meta = store.session_sidebar_metadata(&projects);
        let snapshot = store.startup_snapshot().unwrap();

        assert_eq!(snapshot.sessions, expected_sessions);
        assert!(!snapshot.sessions.iter().any(|s| s.id == inbox.id));
        assert_eq!(snapshot.worktrees, expected_meta.worktrees);
        assert_eq!(snapshot.drafts, expected_meta.drafts);
        assert!(snapshot.drafts.contains(&first.id));
        assert_eq!(snapshot.started_by, expected_meta.started_by);
        assert_eq!(snapshot.started_by.get(&second.id), Some(&first.id));

        let batched = store.groups_batch(&projects).unwrap();
        assert_eq!(batched["/work/a"], groups_a);
        assert_eq!(batched["/work/b"], groups_b);
        assert_eq!(batched["/work/empty"], session_groups::Groups::default());
        assert_eq!(batched, expected_meta.groups);
    }
}
