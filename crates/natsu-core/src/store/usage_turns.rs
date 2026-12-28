//! The Usage Statistics page's turns: src-tauri's `session_usage_turns`, which
//! projects only accounting fields so transcript text is never loaded.
use super::Store;
use crate::usage::statistics::UsageTurn;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

/// The metered prompts of `source`, which joins the sessions `s` to their
/// blocks as `{block}`. `s.updated_at >= ?1` runs first so SQLite prunes old
/// sessions via `sessions_updated_at_idx` before reading `blocks_json` or
/// probing `mono_blocks`.
fn metered(source: &str, filter: &str, block: &str, account: &str) -> String {
    format!(
        "SELECT s.updated_at AS updated, json_object(
    'id', {block} ->> '$.id', 'at', {block} ->> '$.startedAt',
    'provider', coalesce({block} ->> '$.turnModel.harness', s.harness),
    'model', coalesce({block} ->> '$.turnModel.resolvedId', {block} ->> '$.turnModel.id'),
    'alias', {block} ->> '$.turnModel.id',
    'project', s.cwd, 'harness', s.harness, 'account', {account},
    'metrics', json_extract({block}, '$.turnMetrics'),
    'subagents', json_extract({block}, '$.subagentMetrics')) AS turn
 FROM {source}
 WHERE s.updated_at >= ?1
   AND {filter}
   AND {block} ->> '$.role' = 'user'
   AND {block} ->> '$.startedAt' >= ?1
   AND (json_type({block}, '$.turnMetrics') = 'object'
     OR json_type({block}, '$.subagentMetrics') = 'array')"
    )
}

/// The desktop query, guarded so sessions without metered turns never expand
/// their entire `blocks_json` with `json_each`. With `monos` it also reads the
/// long Mono conversations, whose blocks are rows of `mono_blocks` instead.
fn query(account: &str, monos: bool) -> String {
    let mut sources = metered(
        "sessions s, json_each(s.blocks_json) b",
        "(instr(s.blocks_json, '\"turnMetrics\"') > 0
     OR instr(s.blocks_json, '\"subagentMetrics\"') > 0)",
        "b.value",
        account,
    );
    if monos {
        sources.push_str(" UNION ALL ");
        sources.push_str(&metered(
            "sessions s CROSS JOIN mono_blocks m ON m.session_id = s.id",
            "m.is_user = 1",
            "m.block_json",
            account,
        ));
    }
    format!("SELECT turn FROM ({sources}) ORDER BY updated")
}

impl Store {
    /// Metered user turns that started at or after `since` (Unix ms), each
    /// followed by an entry for every model its subagents used. The
    /// legacy prototype store keeps no desktop blocks and has none.
    pub fn usage_turns(&self, since: i64) -> Result<Vec<UsageTurn>, String> {
        self.usage_turns_cancellable(since, &Arc::new(AtomicBool::new(false)))
    }

    /// Same as [`Self::usage_turns`], interrupting SQLite promptly when
    /// `cancel` becomes `true`.
    pub fn usage_turns_cancellable(
        &self,
        since: i64,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<UsageTurn>, String> {
        if self.shared.is_none() || cancel.load(Ordering::Acquire) {
            return Ok(Vec::new());
        }
        let flag = cancel.clone();
        self.conn
            .progress_handler(2000, Some(move || flag.load(Ordering::Acquire)))
            .map_err(|e| e.to_string())?;
        let result = (|| {
            // A database from an older desktop has no accounts yet.
            let account = self.shared_field("provider_account_id", "NULL");
            // Only a database the older desktop app opened has the Mono table.
            let monos = super::shared::has_table(&self.conn, "mono_blocks")?;
            let query = query(&account, monos);
            let mut stmt = self.conn.prepare(&query).map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([since], |row| row.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            let mut turns = Vec::new();
            for row in rows {
                if cancel.load(Ordering::Acquire) {
                    return Ok(Vec::new());
                }
                let value: serde_json::Value =
                    serde_json::from_str(&row.map_err(|e| e.to_string())?)
                        .map_err(|e| e.to_string())?;
                turns.extend(UsageTurn::with_subagents(&value));
            }
            Ok(turns)
        })();
        let _ = self.conn.progress_handler(0, None::<fn() -> bool>);
        if cancel.load(Ordering::Acquire) {
            Ok(Vec::new())
        } else {
            result
        }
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
                     "turnModel":{"harness":"claude","id":"claude:opus","resolvedId":"claude:claude-opus-5-5"},
                     "turnMetrics":{"inputTokens":10,"outputTokens":20,"cacheReadTokens":5,"costUsd":0.5,
                        "timedOutputTokens":15,"timedOutputMs":750}},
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
        assert_eq!(turns[0].metrics.timed_output_ms, Some(750.));
        assert_eq!(turns[0].provider, "claude");
        // The concrete model wins; the picked alias stays for its rates.
        assert_eq!(turns[0].model.as_deref(), Some("claude:claude-opus-5-5"));
        assert_eq!(turns[0].alias.as_deref(), Some("claude:opus"));
        assert_eq!(turns[0].metrics.cache_read_tokens, Some(5.));
        assert_eq!(turns[0].metrics.cost_usd, Some(0.5));
        assert_eq!(turns[0].project, "/repo");
        assert_eq!(turns[0].account.as_deref(), Some("default"));
        // Without a turn model, the session's harness names the provider.
        assert_eq!(turns[1].provider, "claude");
        assert_eq!(turns[1].model, None);
        assert_eq!(turns[1].metrics.timed_output_ms, None);
    }

    #[test]
    fn long_mono_conversations_count_from_their_own_table() {
        let turn = |id: &str, at: i64| {
            json!({"id":id,"role":"user","startedAt":at,"turnModel":{"harness":"codex","id":"codex:gpt"},
                "turnMetrics":{"inputTokens":7}})
        };
        let (_dir, store) = store_with(&[
            ("chat", "codex", 5_000, json!([turn("c1", 3_000)])),
            ("mono", "codex", 4_000, json!([])),
            ("stale", "codex", 900, json!([])),
        ]);
        store
            .conn
            .execute_batch(
                "CREATE TABLE mono_blocks(session_id TEXT, seq INTEGER, block_id TEXT,
                   block_json TEXT, search_text TEXT, is_user INTEGER, is_draft INTEGER);",
            )
            .unwrap();
        for (session, seq, block) in [
            ("mono", 1, turn("m1", 2_000)),
            (
                "mono",
                2,
                json!({"id":"a","role":"assistant","text":"answer"}),
            ),
            ("mono", 3, turn("early", 500)),
            ("mono", 4, json!({"id":"u","role":"user","startedAt":2_500})),
            ("stale", 1, turn("s1", 2_000)),
        ] {
            store
                .conn
                .execute(
                    "INSERT INTO mono_blocks VALUES(?1,?2,?3,?4,'',?5,0)",
                    rusqlite::params![
                        session,
                        seq,
                        block["id"].as_str(),
                        block.to_string(),
                        block["role"] == "user"
                    ],
                )
                .unwrap();
        }
        let turns = store.usage_turns(1_000).unwrap();
        let ids: Vec<_> = turns.iter().map(|t| t.id.as_deref().unwrap()).collect();
        // Older sessions first, so the last copy of a forked turn wins.
        assert_eq!(ids, ["m1", "c1"]);
        assert_eq!(turns[0].provider, "codex");
        assert_eq!(turns[0].model.as_deref(), Some("codex:gpt"));
        assert_eq!(turns[0].metrics.input_tokens, Some(7.));
        assert_eq!(turns[0].project, "/repo");
        assert_eq!(turns[0].account.as_deref(), Some("default"));
    }

    #[test]
    fn subagents_follow_their_turn_under_their_own_models() {
        let used = |model: &str| json!({"model":model,"inputTokens":3,"outputTokens":4,"cacheReadTokens":5,"cacheWriteTokens":6});
        let (_dir, store) = store_with(&[(
            "a",
            "claude",
            5_000,
            json!([
                {"id":"u1","role":"user","startedAt":2_000,"durationMs":4_000,
                 "turnModel":{"harness":"claude","id":"claude:opus[1m]","resolvedId":"claude:claude-opus-5-5"},
                 "turnMetrics":{"outputTokens":7,"timedOutputTokens":7,"timedOutputMs":350},
                 "subagentMetrics":[used("claude:claude-haiku-5-5"),used("claude:claude-opus-5-5")]},
                // A stopped turn can have usage of its subagents alone.
                {"id":"u2","role":"user","startedAt":3_000,"subagentMetrics":[used("claude:claude-haiku-5-5")]}
            ]),
        )]);
        let turns = store.usage_turns(1_000).unwrap();
        let rows: Vec<_> = turns
            .iter()
            .map(|turn| {
                (
                    turn.id.as_deref().unwrap(),
                    turn.subagent,
                    turn.model.as_deref().unwrap(),
                    turn.alias.as_deref().unwrap(),
                    turn.metrics.output_tokens,
                    turn.metrics.timed_output_ms,
                )
            })
            .collect();
        let haiku = ("claude:claude-haiku-5-5", "claude:haiku");
        let opus = ("claude:claude-opus-5-5", "claude:opus[1m]");
        assert_eq!(
            rows,
            [
                ("u1", false, opus.0, opus.1, Some(7.), Some(350.)),
                ("u1", true, haiku.0, haiku.1, Some(4.), None),
                ("u1", true, opus.0, opus.1, Some(4.), None),
                ("u2", true, haiku.0, haiku.1, Some(4.), None),
            ]
        );
        assert_eq!(turns[1].metrics.cache_write_tokens, Some(6.));
        assert_eq!(turns[1].project, "/repo");
        assert_eq!(turns[1].account.as_deref(), Some("default"));
    }

    #[test]
    fn a_turn_takes_its_sessions_account_unless_the_provider_changed() {
        let turn = |id: &str, harness: &str| {
            json!({"id":id,"role":"user","startedAt":2_000,"turnModel":{"harness":harness,"id":"m"},
                "turnMetrics":{"inputTokens":1}})
        };
        let (_dir, store) = store_with(&[(
            "a",
            "claude",
            5_000,
            json!([turn("before", "codex"), turn("now", "claude")]),
        )]);
        store
            .conn
            .execute("UPDATE sessions SET provider_account_id='work'", [])
            .unwrap();
        let turns = store.usage_turns(0).unwrap();
        assert_eq!(turns[0].account, None);
        assert_eq!(turns[1].account.as_deref(), Some("work"));
    }

    #[test]
    fn the_legacy_store_has_no_turns() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        assert!(store.usage_turns(0).unwrap().is_empty());
    }

    #[test]
    fn cancelled_read_and_unmetered_sessions_return_empty() {
        let (_dir, store) = store_with(&[(
            "no-metrics",
            "claude",
            5_000,
            json!([
                {"id":"u1","role":"user","text":"long unmetered chat","startedAt":2_000},
                {"id":"a1","role":"assistant","text":"answer without metrics"}
            ]),
        )]);
        assert!(store.usage_turns(1_000).unwrap().is_empty());
        let cancel = Arc::new(AtomicBool::new(true));
        assert!(store
            .usage_turns_cancellable(0, &cancel)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn turns_are_the_same_without_the_updated_at_index() {
        let turn = |id: &str, at: i64| {
            json!({"id":id,"role":"user","startedAt":at,"turnModel":{"harness":"codex","id":"codex:gpt"},
                "turnMetrics":{"inputTokens":7}})
        };
        // Sessions saved at the same moment keep their order either way.
        let (_dir, store) = store_with(&[
            (
                "z",
                "codex",
                5_000,
                json!([turn("z1", 3_000), turn("z0", 10)]),
            ),
            ("mono-b", "codex", 5_000, json!([])),
            ("a", "claude", 5_000, json!([turn("a1", 4_000)])),
            ("newer", "codex", 9_000, json!([turn("n1", 2_000)])),
            ("mono-a", "claude", 4_000, json!([])),
            ("old", "codex", 900, json!([turn("o1", 2_000)])),
        ]);
        store
            .conn
            .execute_batch(include_str!("shared/mono_schema.sql"))
            .unwrap();
        for (session, id) in [("mono-b", "b1"), ("mono-a", "m1"), ("old", "o2")] {
            store
                .conn
                .execute("INSERT INTO mono_transcripts VALUES(?1)", [session])
                .unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO mono_blocks(session_id,seq,block_id,block_json,search_text,is_user,is_draft)
                     VALUES(?1,1,?2,?3,'',1,0)",
                    rusqlite::params![session, id, turn(id, 2_000).to_string()],
                )
                .unwrap();
        }
        let indexed: Vec<_> = [0, 1_000, 4_500, 9_001]
            .map(|since| format!("{:?}", store.usage_turns(since).unwrap()))
            .into();
        assert!(indexed[1].contains("m1") && !indexed[1].contains("o1"));
        store
            .conn
            .execute_batch("DROP INDEX sessions_updated_at_idx")
            .unwrap();
        let scanned: Vec<_> = [0, 1_000, 4_500, 9_001]
            .map(|since| format!("{:?}", store.usage_turns(since).unwrap()))
            .into();
        assert_eq!(scanned, indexed);
    }

    #[test]
    fn query_plan_uses_updated_at_and_mono_blocks_user_indexes_without_analyze() {
        let (_dir, store) = store_with(&[]);
        store
            .conn
            .execute_batch(include_str!("shared/mono_schema.sql"))
            .unwrap();

        let sql = format!(
            "EXPLAIN QUERY PLAN {}",
            query("coalesce(s.provider_account_id, 'default')", true)
        );
        let plan: Vec<String> = store
            .conn
            .prepare(&sql)
            .unwrap()
            .query_map([0_i64], |row| row.get::<_, String>(3))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let joined = plan.join("\n");

        let sessions_idx_hits = plan
            .iter()
            .filter(|line| line.contains("SEARCH s USING INDEX sessions_updated_at_idx"))
            .count();
        assert_eq!(
            sessions_idx_hits, 2,
            "expected both branches to search sessions via sessions_updated_at_idx:\n{joined}"
        );
        assert!(
            plan.iter()
                .any(|line| line.contains("SEARCH m USING INDEX mono_blocks_user")),
            "expected mono_blocks branch to search via mono_blocks_user:\n{joined}"
        );
        assert!(
            !plan
                .iter()
                .any(|line| line.contains("SCAN s") || line.contains("SCAN m")),
            "expected no full table scans on sessions or mono_blocks:\n{joined}"
        );
    }
}
