//! Non-destructive session forking across standalone and shared stores.
use super::*;
use crate::agent::{ForkMode, ForkOrigin, Settings};
use crate::provider::UserPosition;
use serde_json::{json, Value};
use std::collections::HashMap;

/// Snapshot of parent state needed to run native provider fork without holding the database lock during external I/O.
#[derive(Clone, Debug)]
pub struct ForkContext {
    pub parent: Session,
    pub settings: Settings,
    pub row_end: usize,
    pub user_position: UserPosition,
    pub next_user_turn_id: Option<String>,
    pub selected: Option<String>,
    pub prompts: Vec<String>,
    pub rows_through: Vec<Row>,
}

/// Native binding and local boundary to persist together.
#[derive(Clone, Debug)]
pub struct ForkSessionSpec {
    pub parent_id: i64,
    /// Exclusive row index in the parent's full transcript (`rows[..row_end]`),
    /// or `None` to fork through the entire parent history.
    pub row_end: Option<usize>,
    /// Optional title override; defaults to `<parent title> (Fork)`.
    pub title: Option<String>,
    pub provider_id: Option<String>,
    pub mode: ForkMode,
}

#[derive(Clone, Debug)]
pub struct ForkedSession {
    pub summary: Session,
    pub settings: Settings,
    pub origin: ForkOrigin,
    pub rows: Vec<Row>,
}

pub fn default_fork_title(parent_title: &str) -> String {
    let trimmed = parent_title.trim();
    if trimmed.is_empty() {
        "Forked session".into()
    } else if trimmed.ends_with("(Fork)") {
        trimmed.to_owned()
    } else {
        format!("{trimmed} (Fork)")
    }
}

fn inherit_settings(parent_settings: &Settings, row_end: usize, origin: ForkOrigin) -> Settings {
    Settings {
        account: parent_settings.account.clone(),
        revision: crate::time::now_ms().saturating_mul(1_000_000),
        model: parent_settings.model.clone(),
        effort: parent_settings.effort.clone(),
        access: parent_settings.access,
        fast: parent_settings.fast,
        service_tier: parent_settings.service_tier.clone(),
        thinking: parent_settings.thinking,
        model_settings: parent_settings.model_settings.clone(),
        plan: parent_settings.plan,
        operator: parent_settings.operator,
        operator_enabled: parent_settings.operator_enabled,
        orchestrator: false,
        new_worktree: false,
        worktree_base: parent_settings.worktree_base.clone(),
        worktree_cwd: parent_settings.worktree_cwd.clone(),
        worktree_removed: parent_settings.worktree_removed,
        fork_origin: Some(origin),
        pending_provider_switch: None,
        turns: parent_settings
            .turns
            .iter()
            .filter(|(&row, _)| row < row_end)
            .map(|(&row, info)| (row, info.clone()))
            .collect(),
        ..Settings::default()
    }
}

fn count_user_prompts(rows: &[Row]) -> usize {
    rows.iter()
        .filter(|row| row.role == "user" && row.first)
        .count()
}

fn slice_blocks_to_row_end(
    blocks: &[Value],
    row_end: usize,
) -> Result<(Vec<Value>, Vec<Row>), String> {
    let mut kept_blocks = Vec::new();
    let mut kept_rows = Vec::new();
    for block in blocks {
        let projected = shared::blocks::project(std::slice::from_ref(block))?;
        if kept_rows.len() + projected.len() > row_end {
            break;
        }
        kept_blocks.push(block.clone());
        kept_rows.extend(projected);
    }
    Ok((kept_blocks, kept_rows))
}

impl Store {
    pub fn fork_origin(&self, id: i64) -> Result<Option<ForkOrigin>, String> {
        let Some(raw) = self.setting(&format!("fork-origin:{id}"))? else {
            return Ok(None);
        };
        if raw.trim().is_empty() {
            return Ok(None);
        }
        serde_json::from_str(&raw)
            .map(Some)
            .map_err(|e| format!("Invalid fork origin metadata: {e}"))
    }

    pub fn fork_origins(&self) -> Result<HashMap<i64, ForkOrigin>, String> {
        let mut origins = HashMap::new();
        for (id, value) in self.settings_with_prefix("fork-origin:")? {
            if let Ok(origin) = serde_json::from_str::<ForkOrigin>(&value) {
                origins.insert(id, origin);
            }
        }
        Ok(origins)
    }

    fn save_fork_origin(&self, child: i64, origin: &ForkOrigin) -> Result<(), String> {
        let encoded = serde_json::to_string(origin).map_err(|e| e.to_string())?;
        self.save_setting(&format!("fork-origin:{child}"), &encoded)
    }

    /// Reads the parent's full history and computes exact turn indices when
    /// `tail_excluded` rows at the end of the transcript are omitted.
    pub fn prepare_fork_context_from_tail(
        &self,
        parent_id: i64,
        tail_excluded: usize,
    ) -> Result<ForkContext, String> {
        let total = if self.shared.is_some() {
            let blocks = self.shared_all_blocks(parent_id)?;
            shared::blocks::project(&blocks)?.len()
        } else {
            self.load(parent_id)?.rows.len()
        };
        let row_end = if tail_excluded == 0 {
            None
        } else {
            Some(total.saturating_sub(tail_excluded))
        };
        self.prepare_fork_context(parent_id, row_end)
    }

    /// Reads the parent's full history and computes exact turn indices for
    /// native provider forking without mutating any parent records.
    pub fn prepare_fork_context(
        &self,
        parent_id: i64,
        row_end: Option<usize>,
    ) -> Result<ForkContext, String> {
        if let Some(reason) = self.edit_recovery_reason(parent_id)? {
            return Err(reason);
        }
        let parent = self
            .sessions()?
            .into_iter()
            .find(|s| s.id == parent_id)
            .ok_or("Conversation no longer exists")?;
        if parent.cwd.starts_with("remote://") {
            return Err("Forking remote sessions is not supported yet".into());
        }
        let mut settings = self.agent_settings(parent_id)?.unwrap_or_default();
        let all_rows = if self.shared.is_some() {
            let blocks = self.shared_all_blocks(parent_id)?;
            // Window-relative receipts cannot address the full transcript.
            settings.turns = shared::project_turns(&blocks)?;
            shared::blocks::project(&blocks)?
        } else {
            self.load(parent_id)?.rows
        };
        let clamped_end = row_end.unwrap_or(all_rows.len());
        if clamped_end > all_rows.len() {
            return Err("History changed".into());
        }
        let rows_through = all_rows[..clamped_end].to_vec();
        let total_users = count_user_prompts(&all_rows);
        let kept_users = count_user_prompts(&rows_through);
        if kept_users == 0 {
            return Err("Send a message before forking this conversation".into());
        }
        let user_position = UserPosition {
            index: kept_users - 1,
            total: total_users,
        };
        let next_user_row = (clamped_end..all_rows.len())
            .find(|&ix| all_rows[ix].role == "user" && all_rows[ix].first);
        let next_user_turn_id = next_user_row
            .and_then(|i| edit::turn_info(&all_rows, &settings.turns, i))
            .and_then(|t| t.provider_turn_id.clone());
        if settings.mono.is_some()
            || settings.worktree_removed
            || settings.pending_provider_switch.is_some()
        {
            return Err("Session cannot be forked in its current state".into());
        }
        let start = rows_through
            .iter()
            .rposition(|r| r.role == "user" && r.first)
            .ok_or("No prompt")?;
        if !rows_through[start..].iter().any(|r| r.role == "assistant")
            || (clamped_end < all_rows.len() && next_user_row != Some(clamped_end))
        {
            return Err("Select a complete reply before forking".into());
        }
        let receipt = edit::turn_info(&all_rows, &settings.turns, start);
        if receipt.is_some_and(|i| !i.provider.is_empty() && i.provider != parent.provider)
            || next_user_row
                .and_then(|i| edit::turn_info(&all_rows, &settings.turns, i))
                .is_some_and(|i| i.joined_turn.is_some())
        {
            return Err("This reply is not a separate turn of the current provider".into());
        }
        let selected = receipt.and_then(|i| i.provider_turn_id.clone());
        if selected.is_some() && selected == next_user_turn_id {
            return Err("This reply shares a provider turn with the next prompt".into());
        }
        let prompts = all_rows
            .iter()
            .filter(|r| r.role == "user" && r.first)
            .map(|r| r.text.clone())
            .collect();
        Ok(ForkContext {
            selected,
            prompts,
            parent,
            settings,
            row_end: clamped_end,
            user_position,
            next_user_turn_id,
            rows_through,
        })
    }

    /// Creates a forked child session from `spec.parent_id` without
    /// modifying the parent's history, `provider_id`, or `agent_settings`.
    pub fn fork_session(&mut self, spec: &ForkSessionSpec) -> Result<ForkedSession, String> {
        if let Some(reason) = self.edit_recovery_reason(spec.parent_id)? {
            return Err(reason);
        }
        if spec
            .provider_id
            .as_deref()
            .is_none_or(|id| id.trim().is_empty())
        {
            return Err("Missing native fork binding".into());
        }
        let parent_binding = self
            .sessions()?
            .into_iter()
            .find(|s| s.id == spec.parent_id)
            .and_then(|p| p.provider_id);
        if parent_binding.is_none() || parent_binding == spec.provider_id {
            return Err("A fork requires a distinct native child binding".into());
        }
        if self.shared.is_some() {
            return self.shared_fork_session(spec);
        }
        let parent = self
            .sessions()?
            .into_iter()
            .find(|s| s.id == spec.parent_id)
            .ok_or("Conversation no longer exists")?;
        let parent_settings = self.agent_settings(spec.parent_id)?.unwrap_or_default();
        let parent_rows = self.load(spec.parent_id)?.rows;
        let row_end = spec
            .row_end
            .unwrap_or(parent_rows.len())
            .min(parent_rows.len());
        let cloned_rows = parent_rows[..row_end].to_vec();
        let title = spec
            .title
            .clone()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| default_fork_title(&parent.title));
        let now = crate::time::now_ms();
        let updated_at = now.min(i64::MAX as u64) as i64;
        let provider_id = spec
            .provider_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned);

        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO native_sessions(title,provider,cwd,provider_id,updated_at) VALUES(?1,?2,?3,?4,?5)",
            params![title, parent.provider, parent.cwd, provider_id, updated_at],
        )
        .map_err(|e| e.to_string())?;
        let child_id = tx.last_insert_rowid();
        for (ix, row) in cloned_rows.iter().enumerate() {
            tx.execute(
                "INSERT INTO native_rows(session_id,row_ix,role,body,first,sent_at,delivered) VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![
                    child_id,
                    ix as i64,
                    row.role,
                    row.text,
                    i64::from(row.first),
                    row.sent_at.map(|t| t.min(i64::MAX as u64) as i64),
                    i64::from(row.delivered),
                ],
            )
            .map_err(|e| e.to_string())?;
        }
        let origin = ForkOrigin {
            parent_id: spec.parent_id,
            row_end,
            mode: spec.mode,
        };
        let child_settings = inherit_settings(&parent_settings, row_end, origin.clone());
        self.save_agent_settings(child_id, &child_settings)?;
        self.save_started_link(child_id, spec.parent_id)?;
        self.save_fork_origin(child_id, &origin)?;
        tx.commit().map_err(|e| e.to_string())?;

        let summary = Session {
            id: child_id,
            title,
            provider: parent.provider,
            cwd: parent.cwd,
            provider_id,
            has_messages: !cloned_rows.is_empty(),
            updated_at: now,
            archived: false,
            pinned: false,
            work_item: None,
        };
        Ok(ForkedSession {
            summary,
            settings: child_settings,
            origin,
            rows: cloned_rows,
        })
    }

    fn shared_fork_session(&mut self, spec: &ForkSessionSpec) -> Result<ForkedSession, String> {
        self.shared_writable()?;
        let parent = self
            .sessions()?
            .into_iter()
            .find(|s| s.id == spec.parent_id)
            .ok_or("Conversation no longer exists")?;
        let parent_settings = self.agent_settings(spec.parent_id)?.unwrap_or_default();
        let all_blocks = self.shared_all_blocks(spec.parent_id)?;
        let all_rows = shared::blocks::project(&all_blocks)?;
        let target_row_end = spec.row_end.unwrap_or(all_rows.len()).min(all_rows.len());
        let (cloned_blocks, cloned_rows) = slice_blocks_to_row_end(&all_blocks, target_row_end)?;
        let actual_row_end = cloned_rows.len();
        if actual_row_end != target_row_end {
            return Err("Fork would split a transcript block".into());
        }
        let mut parent_settings = parent_settings;
        parent_settings.turns = shared::project_turns(&all_blocks)?;
        let title = spec
            .title
            .clone()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| default_fork_title(&parent.title));
        let now = crate::time::now_ms();
        let provider_id = spec
            .provider_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned);
        let origin = ForkOrigin {
            parent_id: spec.parent_id,
            row_end: actual_row_end,
            mode: spec.mode,
        };
        let child_settings = inherit_settings(&parent_settings, actual_row_end, origin.clone());

        let shared = self.shared.as_ref().unwrap();
        let cache = shared::ChatCacheRollback::new(shared);
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|e| e.to_string())?;
        let mut summary = self.shared_create(&parent.provider, &parent.cwd)?;
        summary.title = title.clone();
        summary.provider_id = provider_id.clone();
        summary.has_messages = !cloned_rows.is_empty();
        summary.updated_at = now;
        self.shared_store_blocks(summary.id, &cloned_blocks)?;
        let mut patches: Vec<(&str, Value)> = vec![
            ("title", json!(title)),
            ("updated_at", json!(now)),
            (
                "provider_session_id",
                provider_id
                    .as_deref()
                    .map(|id| json!(id))
                    .unwrap_or(Value::Null),
            ),
        ];
        if let Some(worktree) = &child_settings.worktree_cwd {
            patches.push(("worktree_cwd", json!(worktree)));
        }
        self.shared_patch(summary.id, &patches)?;
        self.shared_save_agent_preferences(summary.id, &child_settings)?;
        tx.commit().map_err(|e| e.to_string())?;
        cache.keep();
        self.shared_record_snapshot(summary.id, &cloned_blocks);
        // Sidecar lineage settings live in the extras DB (separate connection).
        self.shared_save_settings_batch(&[
            (
                format!("started-by:{}", summary.id),
                spec.parent_id.to_string(),
            ),
            (
                format!("fork-origin:{}", summary.id),
                serde_json::to_string(&origin).map_err(|e| e.to_string())?,
            ),
        ])?;

        Ok(ForkedSession {
            summary,
            settings: child_settings,
            origin,
            rows: cloned_rows,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::Profile;
    use crate::agent::{AccessMode, TurnInfo};

    fn seed_native_store() -> (Store, i64) {
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        let parent = store.create("pi", "/repo/project").unwrap();
        store.title(parent.id, "Architecture exploration").unwrap();
        store.provider_id(parent.id, "pi-parent-001").unwrap();
        let mut transcript = Transcript::default();
        for (role, text) in [
            ("user", "Inspect the codebase"),
            ("assistant", "Found three modules."),
            ("user", "Implement option A"),
            ("assistant", "Option A complete."),
        ] {
            transcript.begin(role);
            transcript.append(text);
        }
        store.write_rows(parent.id, 0, &transcript.rows).unwrap();
        let mut settings = Settings {
            model: Some("claude-sonnet-4".into()),
            effort: Some("high".into()),
            access: AccessMode::AutoAcceptEdits,
            worktree_cwd: Some("/repo/project-worktrees/feat-a".into()),
            account: Profile {
                id: "acct-1".into(),
                ..Default::default()
            },
            ..Settings::default()
        };
        settings
            .model_settings
            .insert("variant".into(), "fast".into());
        settings.turns.insert(
            1,
            TurnInfo {
                provider: "pi".into(),
                model: "Sonnet".into(),
                provider_turn_id: Some("turn-1".into()),
                duration_ms: 1200,
                duration_known: true,
                ..Default::default()
            },
        );
        settings.turns.insert(
            3,
            TurnInfo {
                provider: "pi".into(),
                model: "Sonnet".into(),
                provider_turn_id: Some("turn-2".into()),
                duration_ms: 1800,
                duration_known: true,
                ..Default::default()
            },
        );
        store.save_agent_settings(parent.id, &settings).unwrap();
        (store, parent.id)
    }

    #[test]
    fn native_store_fork_preserves_parent_and_inherits_settings_and_lineage() {
        let (mut store, parent_id) = seed_native_store();
        let parent_rows_before = store.load(parent_id).unwrap().rows;
        let ctx = store.prepare_fork_context(parent_id, Some(2)).unwrap();
        assert_eq!(ctx.user_position, UserPosition { index: 0, total: 2 });
        assert_eq!(ctx.next_user_turn_id.as_deref(), Some("turn-2"));
        assert_eq!(ctx.rows_through.len(), 2);

        let forked = store
            .fork_session(&ForkSessionSpec {
                parent_id,
                row_end: Some(2),
                title: None,
                provider_id: Some("pi-child-002".into()),
                mode: ForkMode::Native,
            })
            .unwrap();

        // Parent is completely untouched.
        let parent_after = store
            .sessions()
            .unwrap()
            .into_iter()
            .find(|s| s.id == parent_id)
            .unwrap();
        assert_eq!(parent_after.provider_id.as_deref(), Some("pi-parent-001"));
        assert_eq!(store.load(parent_id).unwrap().rows, parent_rows_before);
        assert_eq!(
            store
                .agent_settings(parent_id)
                .unwrap()
                .unwrap()
                .turns
                .len(),
            2
        );

        // Child has independent provider_id, truncated history, inherited settings, and lineage.
        assert_ne!(forked.summary.id, parent_id);
        assert_eq!(forked.summary.provider_id.as_deref(), Some("pi-child-002"));
        assert_eq!(forked.summary.cwd, "/repo/project");
        assert_eq!(forked.summary.title, "Architecture exploration (Fork)");
        assert_eq!(store.load(forked.summary.id).unwrap().rows.len(), 2);
        let child_settings = store.agent_settings(forked.summary.id).unwrap().unwrap();
        assert_eq!(child_settings.model.as_deref(), Some("claude-sonnet-4"));
        assert_eq!(child_settings.effort.as_deref(), Some("high"));
        assert_eq!(child_settings.access, AccessMode::AutoAcceptEdits);
        assert_eq!(
            child_settings.worktree_cwd.as_deref(),
            Some("/repo/project-worktrees/feat-a")
        );
        assert_eq!(child_settings.account.id, "acct-1");
        assert_eq!(
            child_settings
                .model_settings
                .get("variant")
                .map(String::as_str),
            Some("fast")
        );
        assert_eq!(child_settings.turns.len(), 1);
        assert!(child_settings.turns.contains_key(&1));
        assert!(child_settings.handoff.is_none());
        assert_eq!(
            store.started_links().unwrap().get(&forked.summary.id),
            Some(&parent_id)
        );
        assert_eq!(
            store.fork_origin(forked.summary.id).unwrap(),
            Some(ForkOrigin {
                parent_id,
                row_end: 2,
                mode: ForkMode::Native,
            })
        );
    }

    #[test]
    fn fork_maps_tail_to_full_history() {
        let db = Store::open_natsu(Path::new(":memory:")).unwrap();
        let p = db.create("codex", "/fixture").unwrap();
        let blocks=(0..25).flat_map(|i|[json!({"role":"user","id":format!("u{i}"),"text":"same","providerTurnId":format!("turn{i}")}),json!({"role":"assistant","id":format!("a{i}"),"text":"answer"})]).collect::<Vec<_>>();
        db.shared_store_blocks(p.id, &blocks).unwrap();
        let ctx = db.prepare_fork_context_from_tail(p.id, 36).unwrap();
        assert_eq!(ctx.selected.as_deref(), Some("turn6"));
        assert_eq!(ctx.rows_through.len(), 14);
        assert!(db.prepare_fork_context_from_tail(p.id, 37).is_err());
    }
    #[test]
    fn shared_store_native_fork_clones_blocks() {
        let mut store = Store::open_natsu(Path::new(":memory:")).unwrap();
        let parent = store.create("claude", "/repo/shared-project").unwrap();
        store.title(parent.id, "Refactor auth").unwrap();
        store.provider_id(parent.id, "claude-parent").unwrap();
        let blocks = json!([
            {"id":"u1","role":"user","text":"Audit auth middleware","providerTurnId":"t1"},
            {"id":"a1","role":"assistant","text":"Auth middleware audited."},
            {"id":"u2","role":"user","text":"Rewrite session store","providerTurnId":"t2"},
            {"id":"a2","role":"assistant","text":"Session store rewritten."}
        ]);
        store
            .shared_store_blocks(parent.id, blocks.as_array().unwrap())
            .unwrap();
        let settings = Settings {
            model: Some("claude:opus".into()),
            effort: Some("medium".into()),
            access: AccessMode::FullAccess,
            worktree_cwd: Some("/repo/shared-project-worktrees/auth".into()),
            ..Settings::default()
        };
        store
            .configure_agent(parent.id, "claude", &settings)
            .unwrap();

        store.prepare_fork_context(parent.id, Some(2)).unwrap();
        let forked = store
            .fork_session(&ForkSessionSpec {
                parent_id: parent.id,
                row_end: Some(2),
                title: None,
                provider_id: Some("child".into()),
                mode: ForkMode::Native,
            })
            .unwrap();

        // Parent remains untouched.
        assert_eq!(store.shared_all_blocks(parent.id).unwrap().len(), 4);
        assert_eq!(
            store
                .sessions()
                .unwrap()
                .into_iter()
                .find(|s| s.id == parent.id)
                .unwrap()
                .provider_id
                .as_deref(),
            Some("claude-parent")
        );

        assert_eq!(store.shared_all_blocks(forked.summary.id).unwrap().len(), 2);
        assert_eq!(forked.summary.provider_id.as_deref(), Some("child"));
        let child_settings = store.agent_settings(forked.summary.id).unwrap().unwrap();
        assert_eq!(child_settings.access, AccessMode::FullAccess);
        assert_eq!(
            child_settings.worktree_cwd.as_deref(),
            Some("/repo/shared-project-worktrees/auth")
        );
        assert!(child_settings.handoff.is_none());
        assert_eq!(
            store.started_links().unwrap().get(&forked.summary.id),
            Some(&parent.id)
        );
        assert_eq!(
            store.fork_origin(forked.summary.id).unwrap(),
            Some(ForkOrigin {
                parent_id: parent.id,
                row_end: 2,
                mode: ForkMode::Native,
            })
        );
    }
}
