use super::*;
use crate::provider::UserPosition;
use crate::store::EditSnapshot;

impl Store {
    pub(in crate::store) fn shared_validate_edit_rows(
        &self,
        id: i64,
        expected: &[Value],
        rows: &[Row],
    ) -> Result<(), String> {
        let current = self.shared_blocks(id)?;
        if current != expected
            || !super::super::edit::rows_match_for_edit(&blocks::project(&current)?, rows)
        {
            return Err("Conversation metadata changed; its history was preserved".into());
        }
        Ok(())
    }
    pub(in crate::store) fn shared_edit_queue_empty(&self, id: i64) -> Result<(), String> {
        // Validation must not refresh the optimistic queue/history revision:
        // a failed edit leaves the visible revision old and still guarded.
        let field = self.shared_field("queued_messages_json", "'[]'");
        let raw: String = sql(self.conn.query_row(
            &format!("SELECT {field} FROM sessions WHERE id=?1"),
            [self.persisted_session_id(id)?],
            |row| row.get(0),
        ))?;
        let queued: Vec<Value> = parse(&raw)?;
        if !queued.is_empty()
            || self
                .shared_blocks(id)?
                .iter()
                .any(|block| block["draft"] == true)
        {
            return Err(
                "Clear queued messages and saved drafts before editing the last message".into(),
            );
        }
        Ok(())
    }
    pub(in crate::store) fn shared_prepare_edit(
        &self,
        id: i64,
        expected: &[Row],
        target_row: Option<usize>,
        turn_id: Option<&str>,
    ) -> Result<EditSnapshot, String> {
        self.shared_writable()?;
        self.edit_queue_empty(id)?;
        let session = self
            .sessions()?
            .into_iter()
            .find(|s| s.id == id)
            .ok_or("Conversation no longer exists")?;
        if !crate::provider::supports_rewind(crate::provider::Kind::from_id(&session.provider)) {
            return Err("This provider does not support editing messages".into());
        }
        let blocks = self.shared_blocks(id)?;
        if self
            .shared_all_blocks(id)?
            .iter()
            .any(|b| b["role"] == "handoff")
        {
            return Err("Editing a turn across a provider handoff is unavailable".into());
        }
        let rows = blocks::project(&blocks)?;
        if !super::super::edit::rows_match_for_edit(&rows, expected) {
            return Err("Conversation changed; reopen it before editing".into());
        }
        let older = self.shared_older(id)?.unwrap_or_default();
        let target = match target_row {
            Some(row_index) => {
                let mut offset = 0;
                let mut found = None;
                for (index, candidate) in blocks.iter().enumerate() {
                    let count = blocks::project(std::slice::from_ref(candidate))?.len();
                    if offset == row_index
                        && candidate["role"] == "user"
                        && candidate["internal"] != true
                        && candidate["draft"] != true
                    {
                        found = Some(index);
                        break;
                    }
                    offset += count;
                }
                found.ok_or("Selected message is not an editable user turn")?
            }
            None => blocks
                .iter()
                .rposition(|b| b["role"] == "user" && b["internal"] != true && b["draft"] != true)
                .ok_or("No user message to edit")?,
        };
        let block = &blocks[target];
        if ["secondOpinion", "noteCard", "ciContext"]
            .iter()
            .any(|field| !block[*field].is_null())
        {
            return Err("This contextual user message cannot be edited".into());
        }
        let settings = self.agent_settings(id)?.unwrap_or_default();
        let target_row_start = blocks::project(&blocks[..target])?.len();
        let resolved_turn_id =
            super::super::edit::turn_info(&rows, &settings.turns, target_row_start)
                .and_then(|info| info.provider_turn_id.as_deref());
        let provider_turn_id = block["providerTurnId"]
            .as_str()
            .or(turn_id)
            .or(resolved_turn_id)
            .filter(|id| !id.trim().is_empty())
            .map(str::to_owned);
        let mut first = target;
        if session.provider == "codex" {
            let exact = match provider_turn_id.as_deref() {
                Some(exact) => exact,
                None => {
                    if block["nativeStopped"] == true
                        || super::super::edit::turn_info(&rows, &settings.turns, target_row_start)
                            .is_some_and(|info| info.stopped)
                    {
                        return Err(super::super::edit::STOPPED_CODEX_TURN_ERROR.into());
                    }
                    return Err("Codex did not expose an exact user turn to edit".into());
                }
            };
            // The turn may have opened before the loaded window.
            let mut opens_earlier = older.last_turn.as_deref() == Some(exact);
            for index in (0..target).rev() {
                let prior = &blocks[index];
                if prior["role"] == "user" {
                    if prior["providerTurnId"].as_str() != Some(exact) {
                        opens_earlier = false;
                        break;
                    }
                    if prior["internal"] != true && prior["draft"] != true {
                        first = index;
                    }
                }
            }
            if opens_earlier {
                return Err("This turn began in older messages; edit a later message".into());
            }
            if block["providerTurnId"].is_null() {
                if let Some(row_start) =
                    super::super::edit::codex_turn_start(&rows, &settings, exact)
                {
                    let mut offset = 0;
                    for (index, candidate) in blocks.iter().enumerate().take(target + 1) {
                        if offset == row_start
                            && candidate["role"] == "user"
                            && candidate["internal"] != true
                        {
                            first = index;
                            break;
                        }
                        offset += blocks::project(std::slice::from_ref(candidate))?.len();
                    }
                } else if blocks
                    .iter()
                    .filter(|block| {
                        block["role"] == "user"
                            && block["internal"] != true
                            && block["draft"] != true
                    })
                    .count()
                    + older.users
                    > 1
                {
                    return Err(
                        "Codex user-turn boundaries are unavailable; history was preserved".into(),
                    );
                }
            }
        }
        let start = blocks::project(&blocks[..first])?.len();
        let users = |blocks: &[Value]| {
            blocks
                .iter()
                .filter(|b| b["role"] == "user" && b["internal"] != true && b["draft"] != true)
                .count()
        };
        let position = UserPosition {
            index: older.users + users(&blocks[..first]),
            total: older.users + users(&blocks),
        };
        // Receipts live in the blocks here, not in the saved settings.
        let checkpoint_turns =
            super::super::edit::replaced_checkpoints(&rows, &project_turns(&blocks)?, start);
        let mut prompt = block["text"].as_str().unwrap_or("").to_owned();
        if block["natsu"] == true || block["monocode"] == true {
            prompt = format!("/operator {prompt}");
        }
        let attachments = block["attachments"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|a| {
                a["path"]
                    .as_str()
                    .map(PathBuf::from)
                    .ok_or("An original attachment cannot be restored safely".to_owned())
            })
            .collect::<Result<Vec<_>, _>>()?;
        if attachments.is_empty() && super::super::edit::untracked_attachment_tail(&prompt) {
            return Err("This message has attachment links without a saved attachment manifest and cannot be edited safely".into());
        }
        if prompt.trim().is_empty() && attachments.is_empty() {
            return Err("No editable prompt text or attachments".into());
        }
        Ok(EditSnapshot {
            start,
            position,
            prompt,
            attachments,
            provider_turn_id,
            checkpoint_turns,
            provider_id: session.provider_id.ok_or("No provider session to edit")?,
            account_id: settings.account.id,
            cwd: settings.worktree_cwd.unwrap_or(session.cwd),
            rows,
            blocks: Some(blocks),
            block_start: first,
            provider: session.provider,
        })
    }
    pub(in crate::store) fn shared_finish_edit(
        &self,
        id: i64,
        edit: &EditSnapshot,
        provider_id: &str,
    ) -> Result<(), String> {
        self.shared_writable()?;
        let shared = self.shared.as_ref().unwrap();
        let cache = ChatCacheRollback::new(shared);
        let tx = self.shared_immediate_tx()?;
        self.validate_edit_last_turn(id, edit)?;
        let blocks = edit
            .blocks
            .as_ref()
            .ok_or("Missing source revision for edit")?;
        let next = &blocks[..edit.block_start];
        let older = self.shared_older(id)?.is_some_and(|older| older.users > 0);
        self.shared_store_blocks(id, next)?;
        self.shared_patch(
            id,
            &[
                ("provider_session_id", json!(provider_id)),
                ("updated_at", json!(crate::time::now_ms())),
                (
                    "has_user_message",
                    json!(
                        older
                            || next.iter().any(|b| b["role"] == "user"
                                && b["internal"] != true
                                && b["draft"] != true)
                    ),
                ),
            ],
        )?;
        if let Some(mut settings) = self.agent_settings(id)? {
            settings.turns.retain(|&row, _| row < edit.start);
            // The validated prefix already retains its original rich turn
            // receipts. Save only the trimmed sidecar/preferences in this tx.
            self.shared_save_agent_preferences(id, &settings)?;
        }
        self.save_context_usage(id, &Default::default())?;
        sql(tx.commit())?;
        cache.keep();
        for block in &blocks[edit.block_start..] {
            if let Some(reply) = block["nativeReplyId"].as_str() {
                self.mark_reply_read(id, reply)?;
            }
        }
        shared
            .snapshots
            .borrow_mut()
            .insert(id, HistoryRevision::of(next));
        shared.indexed_windows.borrow_mut().remove(&id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(blocks: Value) -> (Store, i64) {
        let store = Store::open_natsu(Path::new(":memory:")).unwrap();
        let session = store.create("codex", "/project").unwrap();
        store.provider_id(session.id, "thread").unwrap();
        store
            .shared_store_blocks(session.id, blocks.as_array().unwrap())
            .unwrap();
        (store, session.id)
    }
    #[test]
    fn rich_prefix_and_hidden_metadata_survive_grouped_codex_turn_replacement() {
        let blocks = json!([
            {"id":"initial","role":"user","text":"Earlier","providerTurnId":"old","future":{"keep":true},
             "startedAt":100,"durationMs":5000,"turnModel":{"harness":"codex","id":"codex:old-model","name":"Earlier Model"}},
            {"id":"answer","role":"assistant","text":"Kept","citations":["source"]},
            {"id":"hidden","role":"system","internal":true,"text":"Prior metadata","future":7},
            {"id":"original","role":"user","text":"Original turn","providerTurnId":"turn"},
            {"id":"work","role":"assistant","text":"Working"},
            {"id":"steer","role":"user","text":"Edited follow-up","providerTurnId":"turn","attachments":[{"id":"image","path":"/tmp/image.png","future":true}]},
            {"id":"replaced","role":"assistant","text":"Old answer"}
        ]);
        let (mut store, id) = fixture(blocks.clone());
        let rows = store.load(id).unwrap().rows;
        let edit = store.prepare_edit_last_turn(id, &rows, None).unwrap();
        assert_eq!(edit.start, 2);
        assert_eq!(edit.prompt, "Edited follow-up");
        assert_eq!(edit.attachments, vec![PathBuf::from("/tmp/image.png")]);
        assert_eq!(
            store.shared_blocks(id).unwrap(),
            blocks.as_array().unwrap().to_vec()
        );
        store.finish_edit_last_turn(id, &edit, "thread").unwrap();
        assert_eq!(
            store.shared_blocks(id).unwrap(),
            blocks.as_array().unwrap()[..3]
        );
        assert_eq!(store.load(id).unwrap().rows, rows[..2]);
        let retained = store.agent_settings(id).unwrap().unwrap();
        assert_eq!(retained.turns.len(), 1);
        assert_eq!(retained.turns[&1].model, "Earlier Model");
        assert_eq!(retained.turns[&1].duration_ms, 5000);
    }
    #[test]
    fn hidden_metadata_changes_during_provider_rewind_preserve_every_source_block() {
        let (mut store, id) = fixture(json!([
            {"id":"user","role":"user","text":"Prompt","providerTurnId":"turn"},
            {"id":"answer","role":"assistant","text":"Answer","future":"first"}
        ]));
        let rows = store.load(id).unwrap().rows;
        let edit = store.prepare_edit_last_turn(id, &rows, None).unwrap();
        let mut newer = store.shared_blocks(id).unwrap();
        newer[1]["future"] = json!("another window");
        store.shared_store_blocks(id, &newer).unwrap();
        assert!(store.finish_edit_last_turn(id, &edit, "fork").is_err());
        assert_eq!(store.shared_blocks(id).unwrap(), newer);
        assert_eq!(
            store.sessions().unwrap()[0].provider_id.as_deref(),
            Some("thread")
        );
    }
    #[test]
    fn saved_drafts_queues_handoffs_and_missing_provider_ids_do_not_allow_rewind() {
        for blocks in [
            json!([{"role":"user","id":"u","text":"Prompt"}]),
            json!([{"role":"handoff","id":"h","text":"Handoff"},{"role":"user","id":"u","text":"Prompt","providerTurnId":"turn"}]),
            json!([{"role":"user","id":"u","text":"Prompt","providerTurnId":"turn"},{"role":"user","id":"draft","draft":true,"text":"Saved"}]),
            json!([{"role":"user","id":"u","text":"Prompt","providerTurnId":"turn","noteCard":{"title":"Context"}}]),
        ] {
            let (store, id) = fixture(blocks.clone());
            let rows = store.load(id).unwrap().rows;
            assert!(store.prepare_edit_last_turn(id, &rows, None).is_err());
            assert_eq!(
                store.shared_blocks(id).unwrap(),
                blocks.as_array().unwrap().to_vec()
            );
        }
    }
    #[test]
    fn a_queue_added_after_preparation_is_never_removed_by_confirmed_rewind() {
        let (mut store, id) =
            fixture(json!([{"role":"user","id":"u","text":"Prompt","providerTurnId":"turn"}]));
        let rows = store.load(id).unwrap().rows;
        let edit = store.prepare_edit_last_turn(id, &rows, None).unwrap();
        let queue = crate::follow_up::State {
            revision: 1,
            messages: vec![crate::follow_up::Message {
                id: "queued".into(),
                text: "New queued prompt".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        store.save_follow_ups(id, &queue).unwrap();
        assert!(store.finish_edit_last_turn(id, &edit, "fork").is_err());
        assert_eq!(store.load(id).unwrap().rows, rows);
        assert_eq!(
            store.follow_ups(id).unwrap().messages[0].text,
            "New queued prompt"
        );
    }
    #[test]
    fn shared_store_prepares_and_truncates_an_earlier_user_turn() {
        let blocks = json!([
            {"id":"u1","role":"user","text":"First","providerTurnId":"t1","checkpointTurnId":"cp1"},
            {"id":"a1","role":"assistant","text":"Answer 1"},
            {"id":"u2","role":"user","text":"Second","providerTurnId":"t2","checkpointTurnId":"cp2"},
            {"id":"a2","role":"assistant","text":"Answer 2"},
            {"id":"u3","role":"user","text":"Third","providerTurnId":"t3","checkpointTurnId":"cp3"},
            {"id":"a3","role":"assistant","text":"Answer 3"}
        ]);
        let (mut store, id) = fixture(blocks.clone());
        let rows = store.load(id).unwrap().rows;
        let edit = store.prepare_edit_turn(id, &rows, Some(2), None).unwrap();
        assert_eq!(edit.start, 2);
        assert_eq!(edit.position, UserPosition { index: 1, total: 3 });
        assert_eq!(edit.prompt, "Second");
        assert_eq!(edit.provider_turn_id.as_deref(), Some("t2"));
        assert_eq!(
            edit.checkpoint_turns,
            Some(vec!["cp2".to_owned(), "cp3".to_owned()])
        );
        store.finish_edit_last_turn(id, &edit, "thread").unwrap();
        assert_eq!(
            store.shared_blocks(id).unwrap(),
            blocks.as_array().unwrap()[..2]
        );
    }
    #[test]
    fn live_tool_rows_without_display_metadata_edit_without_reloading() {
        let mut store = Store::open_natsu(Path::new(":memory:")).unwrap();
        let session = store.create("codex", "/project").unwrap();
        store.provider_id(session.id, "thread").unwrap();

        let mut call = crate::tool::ToolCall::new("call-1", "commandExecution");
        call.input = r#"{"command":"git status"}"#.into();
        call.output = "clean".into();
        call.state = crate::tool::ToolState::Completed;

        let mut transcript = Transcript::default();
        transcript.begin("user");
        transcript.append("Run git status");
        transcript.begin("tool");
        transcript.append(&serde_json::to_string(&call).unwrap());
        transcript.begin("assistant");
        transcript.append("Working tree is clean.");
        transcript.begin("user");
        transcript.append("Follow-up to edit");
        transcript.begin("assistant");
        transcript.append("Follow-up answer");
        let live_rows = transcript.rows;

        store.write_rows(session.id, 0, &live_rows).unwrap();
        let mut settings = crate::agent::Settings::default();
        settings.turns.insert(
            1,
            crate::agent::TurnInfo {
                provider_turn_id: Some("turn-1".into()),
                ..Default::default()
            },
        );
        settings.turns.insert(
            4,
            crate::agent::TurnInfo {
                provider_turn_id: Some("turn-2".into()),
                ..Default::default()
            },
        );
        store.save_agent_settings(session.id, &settings).unwrap();

        // Projected rows have derived ToolCall.display, so strict equality fails.
        let loaded_rows = store.load(session.id).unwrap().rows;
        assert_ne!(live_rows, loaded_rows);
        let loaded_tool: crate::tool::ToolCall =
            serde_json::from_str(&loaded_rows[1].text).unwrap();
        assert!(loaded_tool.display.is_some());

        // Preparing, matching, validating, and finishing with live rows succeeds.
        let edit = store
            .prepare_edit_turn(session.id, &live_rows, Some(3), None)
            .unwrap();
        assert!(edit.matches(&live_rows));
        assert_eq!(edit.start, 3);
        assert_eq!(edit.prompt, "Follow-up to edit");
        store.validate_edit_last_turn(session.id, &edit).unwrap();

        // Substantive tool changes or non-tool changes are still rejected.
        let mut changed_tool = call.clone();
        changed_tool.output = "modified".into();
        let mut changed_rows = live_rows.clone();
        changed_rows[1].text = serde_json::to_string(&changed_tool).unwrap();
        assert!(!edit.matches(&changed_rows));
        assert!(store
            .prepare_edit_turn(session.id, &changed_rows, Some(3), None)
            .is_err());

        let mut changed_text_rows = live_rows.clone();
        changed_text_rows[2].text = "Different answer".into();
        assert!(!edit.matches(&changed_text_rows));
        assert!(store
            .prepare_edit_turn(session.id, &changed_text_rows, Some(3), None)
            .is_err());

        // Finishing the edit keeps projected display metadata on the retained prefix.
        store
            .finish_edit_last_turn(session.id, &edit, "thread")
            .unwrap();
        assert_eq!(store.load(session.id).unwrap().rows, loaded_rows[..3]);
        let retained_tool: crate::tool::ToolCall =
            serde_json::from_str(&edit.rows[1].text).unwrap();
        assert!(retained_tool.display.is_some());
    }
    #[test]
    fn stopped_codex_turn_without_provider_turn_id_returns_clear_error_and_preserves_blocks() {
        let blocks = json!([
            {"id":"u1","role":"user","text":"Earlier","providerTurnId":"t1"},
            {"id":"a1","role":"assistant","text":"Done"},
            {"id":"u2","role":"user","text":"Stopped early","nativeStopped":true}
        ]);
        let (store, id) = fixture(blocks.clone());
        let rows = store.load(id).unwrap().rows;

        let error = store.prepare_edit_last_turn(id, &rows, None).unwrap_err();
        assert_eq!(error, crate::store::edit::STOPPED_CODEX_TURN_ERROR);
        assert_eq!(
            store.shared_blocks(id).unwrap(),
            blocks.as_array().unwrap().to_vec()
        );
    }
}
