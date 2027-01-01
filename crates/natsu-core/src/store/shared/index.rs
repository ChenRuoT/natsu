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
            self.sync_search_index_from_blocks(original, blocks)?;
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
            delivered: false,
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
    fn a_reply_delivered_during_background_work_is_saved_once_and_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("natsu.db");
        let (mut store, id, original, mut chat) = seed_grown_indexed_chat(&path, 25);
        let turn = chat.begin("user");
        chat.append("Scan the workspace");
        let answer = chat.begin("assistant");
        // Longer than one row, as a real answer is.
        chat.append(&format!("The scan is running. {}", "z".repeat(20_000)));
        assert!(chat.rows.len() > answer + 1);
        store.write_rows(id, turn, &chat.rows[turn..]).unwrap();

        // The provider yields: only the mark changes, on the fast path.
        chat.rows[answer].delivered = true;
        reset_block_json_parses();
        store.write_rows(id, answer, &chat.rows[answer..]).unwrap();
        assert_eq!(block_json_parses(), 1);
        // The app may stop here, while the background work still runs.
        let reopened = Store::open_natsu(&path).unwrap();
        let saved = reopened.shared_all_blocks(id).unwrap();
        assert_eq!(blocks::project(&saved).unwrap(), chat.rows);
        assert_eq!(saved.last().unwrap()["delivered"], true);
        drop(reopened);

        // It wakes up. The follow-up is another message, streamed over saves.
        let follow_up = chat.begin("assistant");
        for part in ["Correction: ", "nothing ", "was found."] {
            chat.append(part);
            store
                .write_rows(id, follow_up, &chat.rows[follow_up..])
                .unwrap();
        }
        drop(store);

        let reopened = Store::open_natsu(&path).unwrap();
        let saved = reopened.shared_all_blocks(id).unwrap();
        assert_eq!(blocks::project(&saved).unwrap(), chat.rows);
        assert_eq!(saved[saved.len() - 2]["delivered"], true);
        assert!(saved[saved.len() - 1].get("delivered").is_none());
        // The window a restart shows has both, and only the answer's mark.
        let window = reopened.load(id).unwrap();
        let marked: Vec<_> = window.rows.iter().filter(|row| row.delivered).collect();
        assert_eq!(marked.len(), 1);
        assert!(marked[0].text.starts_with("The scan is running."));
        assert_eq!(
            window.rows.last().unwrap().text,
            "Correction: nothing was found."
        );
        assert_eq!(stored(&reopened, &original), "[]");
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

    #[test]
    fn a_change_that_lands_right_after_a_save_is_never_overwritten() {
        // `fallback`: the save itself had to check the whole window first.
        for fallback in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("natsu.db");
            let (mut store, id, original, mut chat) = seed_grown_indexed_chat(&path, 25);
            let other = Store::open_natsu(&path).unwrap();
            let last = chat.rows.len() - 1;
            if fallback {
                let unrelated = other.create("codex", "/other").unwrap().id;
                other.title(unrelated, "Unrelated").unwrap();
            }
            after_next_commit(move || {
                other
                    .conn
                    .execute(
                        "UPDATE mono_blocks SET block_json=json_set(block_json,'$.future',1) WHERE session_id=?1 AND seq=(SELECT max(seq) FROM mono_blocks WHERE session_id=?1)",
                        [&original],
                    )
                    .unwrap();
            });
            chat.rows[last].text.push_str(" saved");
            store.write_rows(id, last, &chat.rows[last..]).unwrap();

            chat.rows[last].text.push_str(" stale");
            let error = store.write_rows(id, last, &chat.rows[last..]).unwrap_err();
            assert!(error.contains("changed in another window"), "{error}");
            let kept = store.shared_all_blocks(id).unwrap();
            assert_eq!(kept.last().unwrap()["future"], 1);
        }
    }

    #[test]
    fn saving_one_chat_does_not_hide_a_change_to_another() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("natsu.db");
        let (mut store, first, _, mut chat) = seed_grown_indexed_chat(&path, 25);
        let second = blob(&path, &long(25));
        let second_id = store.resolve_existing_session_id(&second).unwrap();
        let mut second_chat = store.load(second_id).unwrap();
        // Bring both chats up to the same database version.
        let last = chat.rows.len() - 1;
        store.write_rows(first, last, &chat.rows[last..]).unwrap();
        let second_last = second_chat.rows.len() - 1;
        store
            .write_rows(second_id, second_last, &second_chat.rows[second_last..])
            .unwrap();

        let other = Store::open_natsu(&path).unwrap();
        after_next_commit(move || {
            other
                .conn
                .execute(
                    "UPDATE mono_blocks SET block_json=json_set(block_json,'$.future',true) WHERE session_id=?1 AND seq=50",
                    [&second],
                )
                .unwrap();
        });
        chat.rows[last].text.push_str(" more");
        store.write_rows(first, last, &chat.rows[last..]).unwrap();
        second_chat.rows[second_last].text.push_str(" stale");
        let error = store
            .write_rows(second_id, second_last, &second_chat.rows[second_last..])
            .unwrap_err();
        assert!(error.contains("changed in another window"), "{error}");
    }

    #[derive(Clone, Copy, Debug)]
    enum Fault {
        /// Every statement works and COMMIT itself fails.
        Commit,
        /// The file cannot grow, as on a full disk.
        FullDisk,
    }
    /// Make writes fail until `repair`.
    fn sabotage(store: &Store, fault: Fault) {
        match fault {
            Fault::Commit => store
                .conn
                .execute_batch(
                    "PRAGMA foreign_keys=ON;
                     CREATE TABLE IF NOT EXISTS nowhere(id INTEGER PRIMARY KEY);
                     CREATE TABLE IF NOT EXISTS unsaved(id REFERENCES nowhere(id) DEFERRABLE INITIALLY DEFERRED);
                     CREATE TRIGGER refuse_commit AFTER UPDATE ON sessions BEGIN INSERT INTO unsaved VALUES(1); END;",
                )
                .unwrap(),
            Fault::FullDisk => {
                // Leave no free pages a write could still use.
                store.conn.execute_batch("VACUUM").unwrap();
                let pages: i64 = store
                    .conn
                    .query_row("PRAGMA page_count", [], |row| row.get(0))
                    .unwrap();
                let _: i64 = store
                    .conn
                    .query_row(&format!("PRAGMA max_page_count={pages}"), [], |row| {
                        row.get(0)
                    })
                    .unwrap();
            }
        }
    }
    fn repair(store: &Store, fault: Fault) {
        match fault {
            Fault::Commit => store
                .conn
                .execute_batch("DROP TRIGGER refuse_commit")
                .unwrap(),
            Fault::FullDisk => {
                let _: i64 = store
                    .conn
                    .query_row("PRAGMA max_page_count=1000000", [], |row| row.get(0))
                    .unwrap();
            }
        }
    }
    fn refused(result: Result<(), String>, fault: Fault) {
        let error = result.unwrap_err();
        let expected = match fault {
            Fault::Commit => "FOREIGN KEY",
            Fault::FullDisk => "full",
        };
        assert!(error.contains(expected), "{fault:?}: {error}");
    }
    /// The chat still saves, cheaply again, and nothing was lost.
    fn still_saves(store: &mut Store, id: i64, chat: &mut Transcript, path: &Path) {
        let last = chat.rows.len() - 1;
        for word in [" one", " two"] {
            chat.rows[last].text.push_str(word);
            reset_block_json_parses();
            store.write_rows(id, last, &chat.rows[last..]).unwrap();
        }
        assert_eq!(block_json_parses(), 1);
        assert_eq!(store.load(id).unwrap().rows, chat.rows);
        let reopened = Store::read_natsu(path).unwrap();
        let blocks = reopened.shared_all_blocks(id).unwrap();
        assert!(blocks::project(&blocks).unwrap().ends_with(&chat.rows));
    }

    #[test]
    fn a_failed_streaming_save_can_be_retried() {
        for fault in [Fault::Commit, Fault::FullDisk] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("natsu.db");
            let (mut store, id, _, mut chat) = seed_grown_indexed_chat(&path, 25);
            let last = chat.rows.len() - 1;
            // Leave only the fast path's record of the newest revision.
            chat.rows[last].text.push_str(" warm");
            store.write_rows(id, last, &chat.rows[last..]).unwrap();
            sabotage(&store, fault);
            chat.append(&"z".repeat(300_000));
            for _ in 0..2 {
                refused(store.write_rows(id, last, &chat.rows[last..]), fault);
            }
            repair(&store, fault);
            store.write_rows(id, last, &chat.rows[last..]).unwrap();
            still_saves(&mut store, id, &mut chat, &path);
        }
    }

    #[test]
    fn a_failed_turn_receipt_can_be_retried() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("natsu.db");
        let (mut store, id, _, mut chat) = seed_grown_indexed_chat(&path, 25);
        let last = chat.rows.len() - 1;
        chat.rows[last].text.push_str(" warm");
        store.write_rows(id, last, &chat.rows[last..]).unwrap();
        // Turns are keyed by the row after their prompt.
        let turn = chat.rows.iter().rposition(Row::is_prompt).unwrap() + 1;
        let mut settings = store.agent_settings(id).unwrap().unwrap();
        settings.turns.insert(
            turn,
            crate::agent::TurnInfo {
                provider: "codex".into(),
                model: "M".into(),
                duration_ms: 77,
                duration_known: true,
                ..Default::default()
            },
        );
        sabotage(&store, Fault::Commit);
        refused(store.save_agent_settings(id, &settings), Fault::Commit);
        repair(&store, Fault::Commit);
        // Streaming goes on whether or not the receipt is saved again.
        chat.rows[last].text.push_str(" streamed");
        store.write_rows(id, last, &chat.rows[last..]).unwrap();
        store.save_agent_settings(id, &settings).unwrap();
        still_saves(&mut store, id, &mut chat, &path);
        let saved = store.agent_settings(id).unwrap().unwrap();
        assert_eq!(saved.turns[&turn].duration_ms, 77);
    }

    #[test]
    fn a_failed_edit_of_an_older_message_can_be_retried() {
        for retry in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("natsu.db");
            let (mut store, id, _, mut chat) = seed_grown_indexed_chat(&path, 25);
            let last = chat.rows.len() - 1;
            chat.rows[last].text.push_str(" warm");
            store.write_rows(id, last, &chat.rows[last..]).unwrap();
            // One of the turns with a saved provider turn.
            let target = chat
                .rows
                .iter()
                .position(|row| row.text == "Question 11")
                .unwrap();
            let edit = store
                .prepare_edit_turn(id, &chat.rows, Some(target), None)
                .unwrap();
            sabotage(&store, Fault::Commit);
            refused(
                store.finish_edit_last_turn(id, &edit, "thread-2"),
                Fault::Commit,
            );
            repair(&store, Fault::Commit);
            // Either the edit is saved after all, or the chat keeps its history.
            if retry {
                store.finish_edit_last_turn(id, &edit, "thread-2").unwrap();
                chat.rows.truncate(target);
            }
            still_saves(&mut store, id, &mut chat, &path);
        }
    }

    #[test]
    fn a_failed_conversion_to_rows_can_be_retried() {
        for fault in [Fault::Commit, Fault::FullDisk] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("natsu.db");
            let original = blob(&path, &long(17));
            let mut store = Store::open_natsu(&path).unwrap();
            let id = store.resolve_existing_session_id(&original).unwrap();
            let mut chat = store.load(id).unwrap();
            let from = chat.begin("user");
            chat.append("Past the limit");
            chat.begin("assistant");
            chat.append(&"y".repeat(60_000));
            sabotage(&store, fault);
            refused(store.write_rows(id, from, &chat.rows[from..]), fault);
            assert_ne!(stored(&store, &original), "[]");
            assert_eq!(store.load(id).unwrap().rows, chat.rows[..from]);
            repair(&store, fault);
            store.write_rows(id, from, &chat.rows[from..]).unwrap();
            assert_eq!(stored(&store, &original), "[]");
            still_saves(&mut store, id, &mut chat, &path);
        }
    }

    #[test]
    fn a_failed_first_write_does_not_renumber_a_long_chat() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("natsu.db");
        let blocks = long(25);
        let original = blob(&path, &blocks);
        let mut store = Store::open_natsu(&path).unwrap();
        let id = store.resolve_existing_session_id(&original).unwrap();
        let draft = crate::follow_up::State {
            revision: 1,
            ..Default::default()
        };
        // The first thing to read this chat is a write, which converts it.
        sabotage(&store, Fault::Commit);
        refused(store.shared_save_follow_ups(id, &draft), Fault::Commit);
        repair(&store, Fault::Commit);
        assert_ne!(stored(&store, &original), "[]");
        let mut chat = store.load(id).unwrap();
        assert_eq!(chat.rows[0].text, "Question 15");
        still_saves(&mut store, id, &mut chat, &path);
        assert_eq!(store.shared_all_blocks(id).unwrap()[..49], blocks[..49]);
    }

    #[test]
    fn reading_a_chat_that_was_never_loaded_does_not_guard_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("natsu.db");
        let original = blob(&path, &long(25));
        drop({
            let store = Store::open_natsu(&path).unwrap();
            let id = store.resolve_existing_session_id(&original).unwrap();
            store.load(id).unwrap();
            store
        });
        let store = Store::open_natsu(&path).unwrap();
        let id = store.resolve_existing_session_id(&original).unwrap();
        let mut settings = store.agent_settings(id).unwrap().unwrap();
        let other = Store::open_natsu(&path).unwrap();
        other
            .conn
            .execute(
                "UPDATE mono_blocks SET block_json=json_set(block_json,'$.future',true) WHERE session_id=?1 AND seq=50",
                [&original],
            )
            .unwrap();
        settings.turns.get_mut(&1).unwrap().duration_ms = 9;
        store.save_agent_settings(id, &settings).unwrap();
        assert_eq!(store.shared_all_blocks(id).unwrap()[49]["future"], 1);
    }
}
