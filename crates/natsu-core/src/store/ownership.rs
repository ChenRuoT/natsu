//! Bounded sidebar projection. Full turn and tool observations live on prompt receipts.
use super::Store;
use crate::git::inventory::Observation;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ownership {
    pub primary: Observation,
    pub legacy_history: bool,
    pub recent: Vec<Observation>,
}

impl Store {
    pub fn ownership(&self, id: i64) -> Result<Option<Ownership>, String> {
        // Pre-v19 desktop files are deliberately opened without DDL.
        if !super::shared::has_table(&self.conn, "checkout_ownership")? {
            return Ok(None);
        }
        let key = self.persisted_session_id(id)?;
        let raw: Option<String> = self
            .conn
            .query_row(
                "SELECT summary FROM checkout_ownership WHERE session_id=?1",
                [key],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        raw.map(|s| serde_json::from_str(&s).map_err(|e| e.to_string()))
            .transpose()
    }

    pub fn checkout_owners(&self) -> Result<HashMap<i64, Ownership>, String> {
        if !super::shared::has_table(&self.conn, "checkout_ownership")? {
            return Ok(HashMap::new());
        }
        let mut stmt = self
            .conn
            .prepare("SELECT session_id,summary FROM checkout_ownership")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        let mut owners = HashMap::new();
        for row in rows {
            let (key, value) = row.map_err(|e| e.to_string())?;
            let id = if self.shared.is_some() {
                self.shared_register(&key)?
            } else {
                key.parse::<i64>().map_err(|e| e.to_string())?
            };
            if let Ok(owner) = serde_json::from_str(&value) {
                owners.insert(id, owner);
            }
        }
        Ok(owners)
    }

    pub fn record_execution(
        &self,
        id: i64,
        execution: &Observation,
        has_history: bool,
    ) -> Result<(), String> {
        if let Some(saved) = self.ownership(id)? {
            if saved.primary.id != execution.id {
                return Err(crate::i18n::tr("The original checkout is unavailable or has changed. Check the worktree before continuing.").into());
            }
            return Ok(());
        }
        self.save_owner(
            id,
            &Ownership {
                primary: execution.clone(),
                legacy_history: has_history,
                recent: vec![],
            },
        )
    }

    pub fn record_temporary(&self, id: i64, target: &Observation) -> Result<(), String> {
        let Some(mut owner) = self.ownership(id)? else {
            return Ok(());
        };
        if target.id == owner.primary.id {
            return Ok(());
        }
        owner.recent.retain(|c| c.id != target.id);
        owner.recent.insert(0, target.clone());
        owner.recent.truncate(3);
        self.save_owner(id, &owner)
    }

    pub(super) fn save_owner(&self, id: i64, owner: &Ownership) -> Result<(), String> {
        let key = self.persisted_session_id(id)?;
        let summary = serde_json::to_string(owner).map_err(|e| e.to_string())?;
        if super::shared::has_table(&self.conn, "checkout_ownership")? {
            self.conn
                .execute(
                    "INSERT INTO checkout_ownership(session_id,summary) VALUES(?1,?2)
                     ON CONFLICT(session_id) DO UPDATE SET summary=excluded.summary",
                    params![key, summary],
                )
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub(super) fn clear_owner(&self, id: i64) -> Result<(), String> {
        if !super::shared::has_table(&self.conn, "checkout_ownership")? {
            return Ok(());
        }
        self.conn
            .execute(
                "DELETE FROM checkout_ownership WHERE session_id=?1",
                [self.persisted_session_id(id)?],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::inventory::Identity;
    #[test]
    fn checkout_ownership_persists_per_tool_and_turn_without_migrating_legacy_history() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("history.db");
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
        let (a, b) = (tree("a"), tree("b"));
        let id = {
            let mut store = Store::open_natsu(&db).unwrap();
            let id = store.create("codex", "/a").unwrap().id;
            assert_eq!(store.ownership(id).unwrap(), None);
            store.record_execution(id, &a, true).unwrap();
            for _ in 0..3 {
                store.record_temporary(id, &b).unwrap();
            }
            let mut transcript = crate::transcript::Transcript::default();
            transcript.begin("user");
            transcript.append("test");
            store.write_rows(id, 0, &transcript.rows).unwrap();
            let mut settings = store.agent_settings(id).unwrap().unwrap();
            let info = settings.turns.entry(1).or_default();
            info.execution_cwd = Some("/a".into());
            info.checkouts = vec![
                crate::git::inventory::Visit {
                    tree: a.clone(),
                    tool: None,
                },
                crate::git::inventory::Visit {
                    tree: b.clone(),
                    tool: Some("op1".into()),
                },
            ];
            store.save_agent_settings(id, &settings).unwrap();
            let mut now = a.clone();
            now.branch = None;
            store.record_execution(id, &now, true).unwrap();
            store.record_temporary(id, &b).unwrap();
            id
        };
        let mut store = Store::open_natsu(&db).unwrap();
        let owners = store.checkout_owners().unwrap();
        assert_eq!(owners.len(), 1);
        assert_eq!(owners[&id].primary, a);
        assert!(owners[&id].legacy_history);
        assert_eq!(owners[&id].recent, vec![b]);
        let settings = store.agent_settings(id).unwrap().unwrap();
        assert_eq!(settings.turns[&1].checkouts[0].tree, a);
        assert_eq!(settings.turns[&1].checkouts[1].tool.as_deref(), Some("op1"));
        assert_eq!(settings.worktree_cwd, None);
        store.delete(id).unwrap();
        assert!(store.checkout_owners().unwrap().is_empty());
    }
}
