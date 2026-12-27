//! Long chats are stored one row per block, in the tables the Tauri app made
//! for its Monos. A save then writes only the blocks it changed; as one
//! `blocks_json` value it rewrote the whole history every time, which is what
//! filled the WAL (#248) and held up other chats (#185). Every GPUI beta reads
//! these tables for any chat, so an older build still opens an indexed one.
use super::*;

/// The JSON size from which a chat is worth indexing.
pub(super) const LONG: usize = 1 << 20;

/// The Tauri app's schema, so both kinds of database end up the same.
const SCHEMA: &str = include_str!("mono_schema.sql");

impl Store {
    /// Index a long blob nothing has numbered rows of yet, so its window can
    /// start at the newest turns. Returns whether the chat is indexed now.
    pub(super) fn shared_index_long(&self, id: i64, original: &str) -> Result<bool, String> {
        let shared = self.shared.as_ref().unwrap();
        if shared.read_only || !shared.numbered.borrow_mut().insert(id) {
            return Ok(false);
        }
        // Every column that stands in for the emptied blob must exist.
        if !shared.has_column("has_user_message") {
            return Ok(false);
        }
        // octet_length does not read the value, however long it is.
        let long = sql(self
            .conn
            .query_row(
                "SELECT octet_length(blocks_json)>=?2 FROM sessions WHERE id=?1",
                params![original, LONG as i64],
                |row| row.get::<_, bool>(0),
            )
            .optional())?;
        if long != Some(true) {
            return Ok(false);
        }
        let mut blocks = self.shared_blob_blocks(original)?;
        // Receipts only the sidecar holds are numbered from the first block,
        // which the window will not be. Move them into their blocks now.
        if let Some(settings) = self.shared_agent_with_blocks(id, Some(&mut blocks))? {
            self.shared_apply_turns(id, &mut blocks, &settings.turns)?;
        }
        Ok(self.shared_index(original, &blocks))
    }

    /// Index a chat that grew long while open. Its rows are already numbered
    /// from the first block, so its window starts there until a restart.
    pub(super) fn shared_index_grown(
        &self,
        id: i64,
        original: &str,
        blocks: &[Value],
    ) -> Result<bool, String> {
        let shared = self.shared.as_ref().unwrap();
        if !shared.has_column("has_user_message") || !self.shared_index(original, blocks) {
            return Ok(false);
        }
        shared.windows.borrow_mut().insert(id, Window::default());
        let seqs: Vec<i64> = (1..=blocks.len() as i64).collect();
        if let Ok(state) = IndexedWindowState::from_blocks_with_seqs(
            0,
            self.shared_data_version()?,
            self.conn.total_changes(),
            blocks,
            &seqs,
        ) {
            shared.indexed_windows.borrow_mut().insert(id, state);
        }
        Ok(true)
    }

    /// Move a history into rows, all or nothing. False leaves the blob, which
    /// still works, as it was: a chat whose blocks have no unique IDs cannot be
    /// indexed, and a failure must not keep a chat from opening or saving.
    fn shared_index(&self, original: &str, blocks: &[Value]) -> bool {
        let ids: HashSet<_> = blocks.iter().filter_map(|b| b["id"].as_str()).collect();
        if ids.len() != blocks.len() || ids.contains("") {
            return false;
        }
        // A savepoint, because a save may already have a transaction open.
        if self.conn.execute_batch("SAVEPOINT index_chat").is_err() {
            return false;
        }
        let indexed = (|| {
            sql(self.conn.execute_batch(SCHEMA))?;
            sql(self.conn.execute(
                "INSERT INTO mono_transcripts(session_id) VALUES(?1)",
                [original],
            ))?;
            self.shared_store_indexed_blocks(original, 0, blocks)?;
            if self.shared_indexed_blocks(original, 0, i64::MAX)? != blocks {
                return Err("The indexed history does not match its source".to_owned());
            }
            sql(self.conn.execute(
                "UPDATE sessions SET blocks_json='[]' WHERE id=?1",
                [original],
            ))?;
            sql(self.conn.execute_batch("RELEASE index_chat"))
        })();
        if let Err(error) = &indexed {
            eprintln!("A long chat stays in one piece: {error}");
            // If SQLite already rolled everything back, there is no savepoint
            // left, and the caller's own commit reports the failure.
            let _ = self
                .conn
                .execute_batch("ROLLBACK TO index_chat; RELEASE index_chat");
        }
        indexed.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{atomic::AtomicBool, Arc};

    /// Two blocks per turn; 25 turns are over the limit, the last 10 are the window.
    fn long(turns: usize) -> Vec<Value> {
        (0..turns)
            .flat_map(|turn| {
                [
                    json!({"id":format!("u{turn}"),"role":"user","text":format!("Question {turn}"),
                        "natsu":turn == 0,"providerTurnId":format!("turn-{turn}"),"startedAt":1000 + turn,
                        "durationMs":5,"turnModel":{"harness":"codex","id":"codex:m","name":"M"},
                        "appRequestId":format!("request-{turn}"),
                        "turnMetrics":{"inputTokens":7,"outputTokens":3,"cacheHitPercent":95.12525746447635}}),
                    json!({"id":format!("a{turn}"),"role":"assistant","text":format!("Answer {turn} {}", "x".repeat(60_000))}),
                ]
            })
            .collect()
    }
    fn blob(path: &Path, blocks: &[Value]) -> String {
        let store = Store::open_natsu(path).unwrap();
        let id = store.create("codex", "/project").unwrap().id;
        let original = store.persisted_session_id(id).unwrap();
        store
            .conn
            .execute(
                "UPDATE sessions SET blocks_json=?2,provider_session_id='thread',has_user_message=1 WHERE id=?1",
                params![original, encode(&blocks).unwrap()],
            )
            .unwrap();
        original
    }
    fn stored(store: &Store, original: &str) -> String {
        store
            .conn
            .query_row(
                "SELECT blocks_json FROM sessions WHERE id=?1",
                [original],
                |r| r.get(0),
            )
            .unwrap()
    }

    #[test]
    fn a_long_chat_opens_on_its_newest_turns_and_keeps_its_whole_history() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("natsu.db");
        let blocks = long(25);
        let original = blob(&path, &blocks);
        let reader = Store::read_natsu(&path).unwrap();
        let usage = reader.usage_turns(0).unwrap();
        assert_eq!(usage.len(), 25);

        let store = Store::open_natsu(&path).unwrap();
        let id = store.resolve_existing_session_id(&original).unwrap();
        // Reading settings first must number turns as the later load does.
        let settings = store.agent_settings(id).unwrap().unwrap();
        assert!(settings.operator_enabled, "granted before the window");
        assert_eq!(settings.turns[&1].started_at, Some(1015));
        let loaded = store.load_session(id).unwrap();
        assert_eq!(loaded.transcript.rows[0].text, "Question 15");
        assert_eq!(stored(&store, &original), "[]");
        assert_eq!(store.shared_all_blocks(id).unwrap(), blocks);

        let page = store
            .load_before(id, loaded.history_before.unwrap(), true)
            .unwrap();
        assert_eq!(page.rows, blocks::project(&blocks[..30]).unwrap());

        // What asks about the whole chat still sees all of it.
        assert!(store.shared_delivered(id, "request-0").unwrap());
        assert!(store.session_mentions(id, &["Answer 0 "]).unwrap());
        assert_eq!(reader.usage_turns(0).unwrap(), usage);
        let (hits, _) = reader
            .search_sessions("Question 3", Arc::new(AtomicBool::new(false)))
            .unwrap();
        assert!(!hits.is_empty());
        // A read-only store never converts, and reads what another did.
        let other = Store::read_natsu(&path).unwrap();
        assert_eq!(other.shared_all_blocks(id).unwrap(), blocks);
    }

    #[test]
    fn a_read_only_store_leaves_a_long_chat_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("natsu.db");
        let original = blob(&path, &long(25));
        let reader = Store::read_natsu(&path).unwrap();
        let id = reader.resolve_existing_session_id(&original).unwrap();
        assert_eq!(reader.load(id).unwrap().rows[0].text, "Question 0");
        assert_ne!(stored(&reader, &original), "[]");
    }

    #[test]
    fn a_chat_that_grows_long_keeps_its_row_numbers_and_then_saves_little() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("natsu.db");
        let blocks = long(12);
        let original = blob(&path, &blocks);
        let mut store = Store::open_natsu(&path).unwrap();
        let id = store.resolve_existing_session_id(&original).unwrap();
        let mut chat = store.load(id).unwrap();
        assert_ne!(stored(&store, &original), "[]", "still short");
        let add = |store: &mut Store, chat: &mut Transcript, turn: usize| {
            let from = chat.begin("user");
            chat.append(&format!("Question {turn}"));
            chat.begin("assistant");
            chat.append(&"y".repeat(60_000));
            store.write_rows(id, from, &chat.rows[from..]).unwrap();
        };
        for turn in 12..25 {
            add(&mut store, &mut chat, turn);
        }
        assert_eq!(stored(&store, &original), "[]");
        assert_eq!(store.load(id).unwrap().rows, chat.rows);
        assert_eq!(store.history_before(id).unwrap(), None);

        // A streamed word now costs the block it is in, not the history.
        store
            .conn
            .execute_batch("PRAGMA wal_autocheckpoint=0; PRAGMA wal_checkpoint(TRUNCATE)")
            .unwrap();
        let last = chat.rows.len() - 1;
        chat.rows[last].text.push_str(" more");
        store.write_rows(id, last, &chat.rows[last..]).unwrap();
        let wal = std::fs::metadata(dir.path().join("natsu.db-wal"))
            .unwrap()
            .len();
        assert!(wal < 200_000, "one word wrote {wal} bytes");

        drop(store);
        let store = Store::open_natsu(&path).unwrap();
        assert_eq!(store.load(id).unwrap().rows[0].text, "Question 15");
        assert!(store.history_before(id).unwrap().is_some());
    }

    #[test]
    fn a_chat_that_cannot_be_indexed_still_opens_and_saves_in_one_piece() {
        for broken_table in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("natsu.db");
            let mut blocks = long(25);
            if !broken_table {
                blocks[3]["id"] = json!("u0");
            }
            let original = blob(&path, &blocks);
            let mut store = Store::open_natsu(&path).unwrap();
            if broken_table {
                store
                    .conn
                    .execute_batch("CREATE TABLE mono_blocks(session_id TEXT, seq INTEGER, is_user, is_draft, block_id)")
                    .unwrap();
            }
            let id = store.resolve_existing_session_id(&original).unwrap();
            let mut chat = store.load(id).unwrap();
            assert_eq!(chat.rows[0].text, "Question 0");
            assert!(!store.shared_indexed(&original).unwrap());
            let from = chat.begin("user");
            chat.append("Continue");
            store.write_rows(id, from, &chat.rows[from..]).unwrap();
            assert_eq!(store.load(id).unwrap().rows, chat.rows);
            assert_ne!(stored(&store, &original), "[]");
        }
    }

    #[test]
    fn editing_counts_the_messages_before_the_window() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("natsu.db");
        let mut blocks = long(25);
        // Turn 15 is a steer of turn 14, whose prompt precedes the window.
        blocks[30]["providerTurnId"] = json!("turn-14");
        let original = blob(&path, &blocks);
        let mut store = Store::open_natsu(&path).unwrap();
        let id = store.resolve_existing_session_id(&original).unwrap();
        let rows = store.load(id).unwrap().rows;
        let error = store
            .prepare_edit_turn(id, &rows, Some(0), None)
            .err()
            .unwrap();
        assert!(error.contains("older messages"), "{error}");

        let second = (1..rows.len())
            .find(|&at| rows[at].role == "user" && rows[at].first)
            .unwrap();
        let edit = store
            .prepare_edit_turn(id, &rows, Some(second), None)
            .unwrap();
        assert_eq!((edit.position.index, edit.position.total), (16, 25));
        store.finish_edit_last_turn(id, &edit, "thread-2").unwrap();
        assert_eq!(store.shared_all_blocks(id).unwrap(), blocks[..32]);
        assert!(store.history_before(id).unwrap().is_some());
        assert!(store.sessions().unwrap()[0].has_messages);
    }

    #[test]
    fn deleting_a_lead_releases_its_long_workers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("natsu.db");
        let store = Store::open_natsu(&path).unwrap();
        let lead = store.create("codex", "/project").unwrap().id;
        let lead_id = store.persisted_session_id(lead).unwrap();
        drop(store);
        let mut blocks = long(25);
        blocks[0]["orchestrationLeadId"] = json!(lead_id);
        let original = blob(&path, &blocks);
        let mut store = Store::open_natsu(&path).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO orchestration_workers(session_id,lead_id) VALUES(?1,?2)",
                [&original, &lead_id],
            )
            .unwrap();
        let id = store.resolve_existing_session_id(&original).unwrap();
        let mut chat = store.load(id).unwrap();
        store.shared_delete(lead).unwrap();
        blocks[0]
            .as_object_mut()
            .unwrap()
            .remove("orchestrationLeadId");
        assert_eq!(store.shared_all_blocks(id).unwrap(), blocks);
        let from = chat.begin("user");
        chat.append("Continue");
        store.write_rows(id, from, &chat.rows[from..]).unwrap();
    }

    fn seed_grown_indexed_chat(path: &Path, turns: usize) -> (Store, i64, String, Transcript) {
        assert!(turns >= 25);
        // Start below index::LONG so the chat loads with Window.from == 0, then
        // grow past 1 MiB in-session via shared_index_grown.
        let initial = long(12);
        let original = blob(path, &initial);
        let mut store = Store::open_natsu(path).unwrap();
        let id = store.resolve_existing_session_id(&original).unwrap();
        let mut chat = store.load(id).unwrap();
        assert_ne!(stored(&store, &original), "[]");
        for turn in 12..turns {
            let from = chat.begin("user");
            chat.append(&format!("Question {turn}"));
            chat.begin("assistant");
            chat.append(&format!("Answer {turn} {}", "y".repeat(60_000)));
            store.write_rows(id, from, &chat.rows[from..]).unwrap();
        }
        assert_eq!(stored(&store, &original), "[]");
        assert_eq!(store.history_before(id).unwrap(), None);
        (store, id, original, chat)
    }

    #[test]
    fn streaming_flush_benchmark_25_and_200_turns() {
        for turns in [25usize, 200usize] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("natsu.db");
            let (mut store, id, _original, mut chat) = seed_grown_indexed_chat(&path, turns);
            let last = chat.rows.len() - 1;
            reset_block_json_parses();
            let started = std::time::Instant::now();
            for step in 0..50 {
                chat.rows[last].text.push_str(&format!(" token-{step:02}"));
                store.write_rows(id, last, &chat.rows[last..]).unwrap();
            }
            let elapsed_ms = started.elapsed().as_secs_f64() * 1_000.0;
            let parses = block_json_parses();
            assert_eq!(
                parses, 50,
                "expected 1 block JSON parse per tail flush for {turns} turns, got {parses}"
            );
            eprintln!(
                "[bench] turns={turns} blocks={} flushes=50 elapsed_ms={elapsed_ms:.2} per_flush_ms={:.2} block_json_parses={parses} parses_per_flush={:.1}",
                turns * 2,
                elapsed_ms / 50.0,
                parses as f64 / 50.0,
            );
        }
    }

    #[test]
    fn tail_streaming_flush_parses_only_dirty_tail_blocks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("natsu.db");
        let (mut store, id, _original, mut chat) = seed_grown_indexed_chat(&path, 25);

        // 1. Streaming append to last assistant row parses only 1 block.
        let last = chat.rows.len() - 1;
        chat.rows[last].text.push_str(" streamed-delta");
        reset_block_json_parses();
        store.write_rows(id, last, &chat.rows[last..]).unwrap();
        assert_eq!(block_json_parses(), 1);

        // 2. Appending a new user turn with an attachment manifest attaches to
        //    the user block and parses only the tail.
        let user_row = chat.begin("user");
        chat.append("Please check the attached file");
        let att_row = chat.rows.len();
        chat.rows.push(Row {
            role: crate::transcript::attachments::ROLE.into(),
            text: json!([{"id":"att-1","path":"/tmp/spec.md","name":"spec.md"}]).to_string(),
            first: true,
            sent_at: None,
        });
        reset_block_json_parses();
        store
            .write_rows(id, user_row, &chat.rows[user_row..att_row])
            .unwrap();
        assert_eq!(block_json_parses(), 1);

        reset_block_json_parses();
        store
            .write_rows(id, att_row, &chat.rows[att_row..])
            .unwrap();
        assert_eq!(block_json_parses(), 1);

        // 3. Message receipt (appRequestId) on tail write stays tail-scoped.
        let msg_row = chat.begin("user");
        chat.append("Queued prompt delivered");
        reset_block_json_parses();
        store
            .write_rows_with_message(id, msg_row, &chat.rows[msg_row..], Some("req-tail-1"))
            .unwrap();
        assert!(
            block_json_parses() <= 2,
            "expected tail-only parses with message_id, got {}",
            block_json_parses()
        );
        assert!(store.shared_delivered(id, "req-tail-1").unwrap());

        // Reload on a fresh connection to verify full-history parity.
        let verify = Store::open_natsu(&path).unwrap();
        let all_blocks = verify.shared_all_blocks(id).unwrap();
        assert_eq!(blocks::project(&all_blocks).unwrap(), chat.rows);
        assert_eq!(
            all_blocks[all_blocks.len() - 2]["attachments"][0]["name"],
            "spec.md"
        );
        assert_eq!(all_blocks.last().unwrap()["appRequestId"], "req-tail-1");
    }

    #[test]
    fn cross_connection_mutation_invalidates_fast_path_and_rejects_stale_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("natsu.db");
        let (mut store1, id, original, mut chat) = seed_grown_indexed_chat(&path, 25);
        let store2 = Store::open_natsu(&path).unwrap();

        // Warm fast path on store1.
        let last = chat.rows.len() - 1;
        chat.rows[last].text.push_str(" warm");
        reset_block_json_parses();
        store1.write_rows(id, last, &chat.rows[last..]).unwrap();
        assert_eq!(block_json_parses(), 1);

        // Unrelated session write on store2 bumps PRAGMA data_version without
        // modifying `id`. store1 falls back, verifies revision, succeeds, and
        // re-warms its fast path.
        let other = store2.create("codex", "/other").unwrap().id;
        store2.title(other, "Other chat").unwrap();
        chat.rows[last].text.push_str(" after-other-write");
        store1.write_rows(id, last, &chat.rows[last..]).unwrap();

        // Next flush on store1 is back on the O(delta) fast path.
        chat.rows[last].text.push_str(" fast-again");
        reset_block_json_parses();
        store1.write_rows(id, last, &chat.rows[last..]).unwrap();
        assert_eq!(block_json_parses(), 1);

        // Mutate block seq=1 (far before the tail) on store2 and commit.
        store2
            .conn
            .execute(
                "UPDATE mono_blocks SET block_json=json_set(block_json,'$.future.external',true) WHERE session_id=?1 AND seq=1",
                [&original],
            )
            .unwrap();

        // store1 must detect the PRAGMA data_version change, fall back to a
        // full-window revision check, and reject the stale write.
        chat.rows[last].text.push_str(" stale");
        let err = store1.write_rows(id, last, &chat.rows[last..]).unwrap_err();
        assert!(err.contains("changed in another window"), "{err}");
    }

    #[test]
    fn concurrent_streaming_across_two_indexed_chats_stays_on_fast_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("natsu.db");
        let (mut store, id1, _orig1, mut chat1) = seed_grown_indexed_chat(&path, 25);

        // Seed a second indexed chat in the same Store.
        let id2 = store.create("codex", "/project-2").unwrap().id;
        let orig2 = store.persisted_session_id(id2).unwrap();
        store
            .conn
            .execute(
                "UPDATE sessions SET blocks_json=?2,provider_session_id='thread-2',has_user_message=1 WHERE id=?1",
                params![orig2, encode(&long(12)).unwrap()],
            )
            .unwrap();
        let mut chat2 = store.load(id2).unwrap();
        for turn in 12..25 {
            let from = chat2.begin("user");
            chat2.append(&format!("Chat2 Q {turn}"));
            chat2.begin("assistant");
            chat2.append(&format!("Chat2 A {turn} {}", "z".repeat(60_000)));
            store.write_rows(id2, from, &chat2.rows[from..]).unwrap();
        }
        // Re-sync chat1 once after chat2's initial seeding, then interleave.
        let last1 = chat1.rows.len() - 1;
        let last2 = chat2.rows.len() - 1;
        chat1.rows[last1].text.push_str(" sync");
        store.write_rows(id1, last1, &chat1.rows[last1..]).unwrap();

        for step in 0..5 {
            chat1.rows[last1].text.push_str(&format!(" a{step}"));
            reset_block_json_parses();
            store.write_rows(id1, last1, &chat1.rows[last1..]).unwrap();
            assert_eq!(block_json_parses(), 1);

            chat2.rows[last2].text.push_str(&format!(" b{step}"));
            reset_block_json_parses();
            store.write_rows(id2, last2, &chat2.rows[last2..]).unwrap();
            assert_eq!(block_json_parses(), 1);
        }
    }
}
