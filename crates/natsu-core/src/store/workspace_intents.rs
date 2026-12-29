//! Workspace intents are separate from provider settings and transcript edits.
//! A request is claimed before any effect. Never replay an interrupted creation.
use super::Store;
use rusqlite::{params, OptionalExtension};

impl Store {
    pub fn workspace_intent(
        &self,
        id: i64,
        request: Option<&str>,
    ) -> Result<Option<String>, String> {
        let key = self.persisted_session_id(id)?;
        if !super::shared::has_table(&self.conn, "workspace_intents")? {
            return Ok(None);
        }
        self.conn
            .query_row(
                "SELECT payload FROM workspace_intents WHERE session_id=?1 AND
             (request_id=?2 OR (?2 IS NULL AND status IN ('pending','authorized','applying','blocked')))
             ORDER BY rowid DESC LIMIT 1",
                params![key, request],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn save_workspace_intent(
        &self,
        id: i64,
        request: &str,
        previous: Option<&str>,
        status: &str,
        payload: &str,
    ) -> Result<(), String> {
        let key = self.persisted_session_id(id)?;
        let count = if let Some(old) = previous {
            self.conn.execute(
                "UPDATE workspace_intents SET status=?3,payload=?4
                 WHERE session_id=?1 AND request_id=?2 AND status=?5",
                params![key, request, status, payload, old],
            )
        } else {
            self.conn.execute(
                "INSERT INTO workspace_intents(session_id,request_id,status,payload)
                 SELECT ?1,?2,?3,?4 WHERE NOT EXISTS
                 (SELECT 1 FROM workspace_intents WHERE session_id=?1
                  AND status IN ('pending','authorized','applying','blocked'))",
                params![key, request, status, payload],
            )
        }
        .map_err(|e| e.to_string())?;
        if count != 1 {
            return Err("A workspace decision is already pending or has changed".into());
        }
        Ok(())
    }
}

impl Store {
    pub fn start_workspace_turn(&self, id: i64, turn: &str) -> Result<(), String> {
        let key = self.persisted_session_id(id)?;
        self.conn
            .execute(
                "INSERT INTO workspace_boundaries(session_id,turn,settled) VALUES(?1,?2,0)
          ON CONFLICT(session_id) DO UPDATE SET turn=excluded.turn, settled=0",
                params![key, turn],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn settle_workspace_turn(&self, id: i64, turn: &str) -> Result<(), String> {
        let key = self.persisted_session_id(id)?;
        let n = self
            .conn
            .execute(
                "UPDATE workspace_boundaries SET settled=1 WHERE session_id=?1 AND turn=?2",
                params![key, turn],
            )
            .map_err(|e| e.to_string())?;
        if n != 1 {
            return Err("Workspace turn expired".into());
        }
        Ok(())
    }

    pub fn workspace_boundary(&self, id: i64) -> Result<Option<(String, bool, u64)>, String> {
        if !super::shared::has_table(&self.conn, "workspace_boundaries")? {
            return Ok(None);
        }
        self.conn
            .query_row(
                "SELECT turn,settled,revision FROM workspace_boundaries WHERE session_id=?1",
                [self.persisted_session_id(id)?],
                |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? as u64)),
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn last_workspace_move(&self, id: i64) -> Result<Option<String>, String> {
        if !super::shared::has_table(&self.conn, "workspace_intents")? {
            return Ok(None);
        }
        self.conn.query_row("SELECT payload FROM workspace_intents WHERE session_id=?1 AND status='moved' ORDER BY rowid DESC LIMIT 1",
            [self.persisted_session_id(id)?], |r|r.get(0)).optional().map_err(|e|e.to_string())
    }

    /// Commit the exact approved receipt and the binding in the same database.
    /// Never edit transcript blocks, queue or the separate preferences DB here.
    pub fn commit_workspace_move(
        &self,
        id: i64,
        request: &str,
        turn: &str,
        expected: &str,
        target: &crate::git::inventory::Observation,
        cwd: &str,
    ) -> Result<u64, String> {
        let key = self.persisted_session_id(id)?;
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|e| e.to_string())?;
        let mut settings = self.agent_settings(id)?.ok_or("Missing session settings")?;
        let receipt: serde_json::Value =
            serde_json::from_str(expected).map_err(|e| e.to_string())?;
        let mut owner = self.ownership(id)?.ok_or("Missing checkout owner")?;
        if receipt["session"] != id
            || receipt["source"]["id"] != serde_json::json!(owner.primary.id)
            || receipt["target"] != serde_json::json!(target)
            || receipt["destination"].as_str().unwrap_or(&target.path) != cwd
        {
            return Err("Workspace receipt and checkout disagree".into());
        }
        let binding = (receipt["project"].as_str() != Some(cwd)).then_some(cwd);
        let revision = settings.revision.saturating_add(1).max(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos() as u64,
        );
        let n=tx.execute("UPDATE workspace_boundaries SET revision=?3 WHERE session_id=?1 AND turn=?2 AND settled=1",
            params![key,turn,i64::try_from(revision).map_err(|e|e.to_string())?]).map_err(|e|e.to_string())?;
        if n != 1 {
            return Err("No completed turn for this move".into());
        }
        let n=tx.execute("UPDATE workspace_intents SET status='moved',payload=json_set(payload,'$.status','moved')
            WHERE session_id=?1 AND request_id=?2 AND status='authorized' AND payload=?3
            AND json_extract(payload,'$.turn')=?4 AND json_extract(payload,'$.choice')='move'
            AND json_extract(payload,'$.authorization') IN ('composer','native-choice')",
            params![key,request,expected,turn]).map_err(|e|e.to_string())?;
        if n != 1 {
            return Err("Workspace authorization has changed".into());
        }
        owner.primary = target.clone();
        owner.recent.retain(|t| t.id != target.id);
        self.save_owner(id, &owner)?;
        self.reset_provider_id(id)?;
        self.save_context_usage(id, &Default::default())?;
        if self.shared.is_some() {
            self.shared_patch(id, &[("worktree_cwd", serde_json::json!(binding))])?;
        } else {
            settings.usage_grant = None;
            if let Some(limit) = settings.usage_limit.as_mut() {
                limit.resume_at_reset = false;
            }
            settings.worktree_cwd = binding.map(str::to_owned);
            settings.revision = revision;
            self.save_agent_settings(id, &settings)?;
        }
        if self
            .agent_settings(id)?
            .and_then(|s| s.worktree_cwd)
            .as_deref()
            != binding
        {
            return Err("The session database cannot persist this worktree".into());
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(revision)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::inventory::{Identity, Observation};
    use serde_json::json;

    #[test]
    fn workspace_move_sql_failure_rolls_back_provider_owner_context_and_grant() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let id = store.create("codex", "/a").unwrap().id;
        store
            .configure_agent(id, "codex", &Default::default())
            .unwrap();
        store.provider_id(id, "thread").unwrap();
        let tree = |name: &str| Observation {
            id: Identity {
                host: "local".into(),
                repository: "repo".into(),
                checkout: name.into(),
            },
            path: format!("/{name}"),
            branch: Some(name.into()),
            head: "abc".into(),
        };
        let a = tree("a");
        let b = tree("b");
        store.record_execution(id, &a, false).unwrap();
        store.start_workspace_turn(id, "turn").unwrap();
        store.settle_workspace_turn(id, "turn").unwrap();
        let receipt=json!({"session":id,"turn":"turn","choice":"move","source":a,"target":b,"authorization":"native-choice","project":"/a"}).to_string();
        store
            .save_workspace_intent(id, "req", None, "authorized", &receipt)
            .unwrap();
        store
            .conn
            .execute_batch(
                "CREATE TEMP TRIGGER fail_binding BEFORE UPDATE ON native_settings
                WHEN NEW.key LIKE 'agent:%' BEGIN SELECT RAISE(ABORT, 'simulated failure'); END;",
            )
            .unwrap();
        let error = store
            .commit_workspace_move(id, "req", "turn", &receipt, &b, "/b")
            .unwrap_err();
        assert!(error.contains("simulated failure"), "{error}");
        assert_eq!(store.ownership(id).unwrap().unwrap().primary, a);
        assert_eq!(
            store.sessions().unwrap()[0].provider_id.as_deref(),
            Some("thread")
        );
        assert!(store.context_usage(id).unwrap().is_none());
        assert_eq!(store.workspace_intent(id, None).unwrap(), Some(receipt));
        assert_eq!(store.workspace_boundary(id).unwrap().unwrap().2, 0);
    }
}
