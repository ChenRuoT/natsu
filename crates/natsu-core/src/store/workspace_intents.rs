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
             (request_id=?2 OR (?2 IS NULL AND status IN ('pending','authorized','applying')))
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
                  AND status IN ('pending','authorized','applying'))",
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
