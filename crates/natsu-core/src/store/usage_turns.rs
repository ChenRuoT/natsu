//! The Usage Statistics page's turns: src-tauri's `session_usage_turns`, which
//! projects only accounting fields so transcript text is never loaded.
use super::Store;
use crate::usage::statistics::UsageTurn;

/// The desktop query, unchanged, so both apps count the same turns.
const QUERY: &str = "SELECT json_object(
    'id', b.value ->> '$.id', 'at', b.value ->> '$.startedAt',
    'duration', b.value ->> '$.durationMs',
    'provider', coalesce(b.value ->> '$.turnModel.harness', s.harness),
    'model', b.value ->> '$.turnModel.id',
    'metrics', json_extract(b.value, '$.turnMetrics'))
 FROM sessions s, json_each(s.blocks_json) b
 WHERE s.updated_at >= ?1 AND b.value ->> '$.role' = 'user'
   AND b.value ->> '$.startedAt' >= ?1
   AND json_type(b.value, '$.turnMetrics') = 'object'
 ORDER BY s.updated_at";

impl Store {
    /// Metered user turns that started at or after `since` (Unix ms). The
    /// legacy prototype store keeps no desktop blocks and has none.
    pub fn usage_turns(&self, since: i64) -> Result<Vec<UsageTurn>, String> {
        if self.shared.is_none() {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(QUERY).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([since], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        let mut turns = Vec::new();
        for row in rows {
            let value: serde_json::Value = serde_json::from_str(&row.map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            turns.extend(UsageTurn::from_json(&value));
        }
        Ok(turns)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn store_with(sessions: &[(&str, &str, i64, serde_json::Value)]) -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("natsu.db");
        let store = Store::open_natsu(&path).unwrap();
        for (id, harness, updated_at, blocks) in sessions {
            store
                .conn
                .execute(
                    "INSERT INTO sessions(id,cwd,harness,model,model_settings,runtime_mode,title,blocks_json,created_at,updated_at)
                     VALUES(?1,'/repo',?2,'',  '{}','default','t',?3,?4,?4)",
                    rusqlite::params![id, harness, blocks.to_string(), updated_at],
                )
                .unwrap();
        }
        (dir, store)
    }

    #[test]
    fn projects_metered_user_turns_since_the_start() {
        let (_dir, store) = store_with(&[
            (
                "a",
                "claude",
                5_000,
                json!([
                    {"id":"u1","role":"user","text":"secret prompt","startedAt":2_000,"durationMs":4_000,
                     "turnModel":{"harness":"claude","id":"claude:opus"},
                     "turnMetrics":{"inputTokens":10,"outputTokens":20,"cacheReadTokens":5,"costUsd":0.5}},
                    {"id":"a1","role":"assistant","text":"answer","turnMetrics":{"inputTokens":1}},
                    {"id":"u0","role":"user","startedAt":500,"turnMetrics":{"inputTokens":1}},
                    {"id":"u2","role":"user","startedAt":3_000},
                    {"id":"u3","role":"user","startedAt":4_000,"turnMetrics":{"outputTokens":7}}
                ]),
            ),
            (
                "old",
                "codex",
                900,
                json!([{"id":"x","role":"user","startedAt":1_500,"turnMetrics":{"inputTokens":1}}]),
            ),
        ]);
        let turns = store.usage_turns(1_000).unwrap();
        assert_eq!(turns.len(), 2, "{turns:?}");
        assert_eq!(turns[0].id.as_deref(), Some("u1"));
        assert_eq!(turns[0].at, 2_000);
        assert_eq!(turns[0].duration, Some(4_000.));
        assert_eq!(turns[0].provider, "claude");
        assert_eq!(turns[0].model.as_deref(), Some("claude:opus"));
        assert_eq!(turns[0].metrics.cache_read_tokens, Some(5.));
        assert_eq!(turns[0].metrics.cost_usd, Some(0.5));
        // Without a turn model, the session's harness names the provider.
        assert_eq!(turns[1].provider, "claude");
        assert_eq!(turns[1].model, None);
        assert_eq!(turns[1].duration, None);
    }

    #[test]
    fn the_legacy_store_has_no_turns() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        assert!(store.usage_turns(0).unwrap().is_empty());
    }
}
