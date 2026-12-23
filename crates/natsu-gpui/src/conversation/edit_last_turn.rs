//! Last-turn editing recalls first, and rewinds only when the user resubmits.
use super::*;
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::{provider, store::EditSnapshot, transcript::Row};
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct State {
    active: bool,
    prepared: Option<EditSnapshot>,
    /// Target turn awaiting user confirmation before replacing drafts/attachments/queue.
    pending_confirm_turn: Option<usize>,
    /// A confirmed provider mutation followed by a storage conflict requires a
    /// history reload, rather than silently appending to inconsistent context.
    blocked: bool,
}
impl State {
    pub(super) fn pending(&self) -> bool {
        self.active || self.prepared.is_some() || self.blocked
    }
    pub(super) fn confirming(&self) -> bool {
        self.pending_confirm_turn.is_some()
    }
}

fn provider_turn_id_for_row(
    rows: &[Row],
    turns: &std::collections::HashMap<usize, natsu_core::agent::TurnInfo>,
    turn: usize,
) -> Option<String> {
    let next_user = (turn + 1..rows.len())
        .find(|&i| rows[i].first && rows[i].role == "user")
        .unwrap_or(rows.len());
    turns
        .iter()
        .filter(|&(&row, _)| row >= turn && row < next_user)
        .min_by_key(|(row, _)| **row)
        .and_then(|(_, info)| info.provider_turn_id.clone())
}
impl Conversation {
    pub(super) fn cancel_edit_last_turn(&mut self, cx: &mut Context<Self>) -> bool {
        if self.editing_last_turn.active || self.editing_last_turn.blocked {
            return false;
        }
        let had_confirm = self.editing_last_turn.pending_confirm_turn.take().is_some();
        let had_prepared = self.editing_last_turn.prepared.take().is_some();
        if !had_confirm && !had_prepared {
            return false;
        }
        self.status = "Ready".into();
        self.run_history_actions(cx);
        cx.notify();
        true
    }
    pub(super) fn dismiss_edit_confirm(&mut self, cx: &mut Context<Self>) {
        if self.editing_last_turn.pending_confirm_turn.take().is_some() {
            self.status = "Ready".into();
            cx.notify();
        }
    }
    pub(super) fn confirm_edit_turn(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(turn) = self.editing_last_turn.pending_confirm_turn.take() else {
            return;
        };
        if let Some(reason) = self.hard_edit_blocker(cx) {
            self.status = reason;
            cx.notify();
            return;
        }
        self.input
            .update(cx, |input, cx| input.set_text(String::new(), cx));
        self.attachments.clear();
        self.follow_ups.edit = None;
        let cleared_follow_ups =
            !self.follow_ups.state.messages.is_empty() || self.follow_ups.state.draft.is_some();
        let cleared_state = if cleared_follow_ups {
            self.follow_ups.state.messages.clear();
            self.follow_ups.state.draft = None;
            self.follow_ups.state.paused = false;
            self.follow_ups.state.revision += 1;
            self.follow_ups.persisted = self.follow_ups.state.revision;
            self.transcript
                .update(cx, |view, cx| view.set_saved_draft(None, cx));
            Some(self.follow_ups.state.clone())
        } else {
            None
        };
        self.start_prepare_edit_turn(turn, cleared_state, window, cx);
    }
    pub(super) fn defer_edit_transfer(
        &mut self,
        settings: Settings,
        prompt: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.history_actions.push_back(Box::new(move |this, cx| {
            if let Some(prompt) = prompt {
                if this.preserve_new_composer(cx) {
                    this.install_transfer(settings, None, cx);
                    this.enqueue_restored_prompt(prompt, cx);
                } else {
                    this.install_transfer(settings, Some(prompt), cx);
                }
            } else {
                this.install_transfer(settings, None, cx);
            }
        }));
        self.status = tr("Finish or cancel the current message edit to continue").into();
        cx.notify();
    }
    fn hard_edit_blocker(&self, cx: &gpui::App) -> Option<String> {
        if !self.history_ready() {
            return Some(tr("Conversation is still loading").into());
        }
        if self.busy || self.stopping {
            return Some(tr("Stop the current turn before editing a message").into());
        }
        if self.editing_last_turn.pending() {
            return Some(tr("Finish or cancel the current message edit to continue").into());
        }
        if self.settings.mono.is_some() {
            return Some(tr("Editing messages is unavailable in Mono chats").into());
        }
        if self.settings.worktree_removed {
            return Some(tr("Cannot edit messages after the worktree was removed").into());
        }
        if !provider::supports_rewind(Kind::from_id(&self.summary.provider)) {
            return Some(tr("This provider does not support editing messages").into());
        }
        if self.account_switching
            || self.preparing_worktree
            || self.attaching
            || self.planning_orchestration
            || self.orchestration_progress.is_some()
        {
            return Some(
                tr("Wait for the current workspace action to finish before editing").into(),
            );
        }
        if self.needs_approval() || !self.questions.is_empty() || self.controls.is_some() {
            return Some(tr("Resolve pending approvals or questions before editing").into());
        }
        if self.follow_ups.sending.is_some()
            || self.follow_ups.requested.is_some()
            || self.follow_ups.state.revision != self.follow_ups.persisted
        {
            return Some(tr("Wait for queued messages to sync before editing").into());
        }
        if self.input.read(cx).is_composing() {
            return Some(tr("Finish composing input before editing a message").into());
        }
        None
    }
    fn has_edit_confirmation_conflicts(&self, cx: &gpui::App) -> bool {
        !self.follow_ups.state.messages.is_empty()
            || self.follow_ups.state.draft.is_some()
            || self.follow_ups.edit.is_some()
            || !self.input.read(cx).content.is_empty()
            || !self.attachments.is_empty()
    }
    pub(super) fn begin_edit_last_turn(
        &mut self,
        turn: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_remote() {
            self.status = tr("Editing messages is not supported by this remote host.").into();
            cx.notify();
            return;
        }
        if let Some(reason) = self.hard_edit_blocker(cx) {
            self.status = reason;
            cx.notify();
            return;
        }
        let rows = self.transcript.read(cx).source_rows();
        if !rows
            .get(turn)
            .is_some_and(|row| row.first && row.role == "user")
        {
            self.status = tr("Selected message is not an editable user turn").into();
            cx.notify();
            return;
        }
        if self.has_edit_confirmation_conflicts(cx) {
            self.editing_last_turn.pending_confirm_turn = Some(turn);
            self.status =
                tr("Confirm replacing current draft, attachments, or queued messages to edit")
                    .into();
            cx.notify();
            return;
        }
        self.editing_last_turn.pending_confirm_turn = None;
        self.start_prepare_edit_turn(turn, None, window, cx);
    }
    fn start_prepare_edit_turn(
        &mut self,
        turn: usize,
        cleared_follow_ups: Option<natsu_core::follow_up::State>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rows = self.transcript.read(cx).source_rows().to_vec();
        let exact = provider_turn_id_for_row(&rows, &self.settings.turns, turn);
        self.editing_last_turn.active = true;
        self.status = tr("Preparing edit…").into();
        self.response_menu = None;
        let store = self.store.clone();
        let id = self.summary.id;
        let binding = self.summary.provider_id.clone();
        let work = cx.background_executor().spawn(async move {
            if let Some(mut state) = cleared_follow_ups {
                let directory = locked(&store)?.data_dir().map(Path::to_path_buf);
                state.retain_attachments(id, directory.as_deref())?;
                locked(&store)?.save_follow_ups(id, &state)?;
            }
            locked(&store)?.prepare_edit_turn(id, &rows, Some(turn), exact.as_deref())
        });
        window.focus(&self.input.focus_handle(cx), cx);
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.editing_last_turn.active = false;
                match result {
                    Ok(edit)
                        if this.summary.provider_id == binding
                            && edit.matches(this.transcript.read(cx).source_rows())
                            && this.input.read(cx).content.is_empty()
                            && this.attachments.is_empty()
                            && !this.busy
                            && !this.input.read(cx).is_composing() =>
                    {
                        this.input
                            .update(cx, |input, cx| input.set_text(edit.prompt.clone(), cx));
                        this.attachments = edit.attachments.clone();
                        this.editing_last_turn.prepared = Some(edit);
                        this.status =
                            tr("Editing message — send to rewind and replay from this turn").into();
                    }
                    Ok(_) => {
                        this.status = tr("Composer or conversation changed; edit cancelled").into()
                    }
                    Err(error) => {
                        this.status =
                            tr_fmt("Could not edit message: {error}", &[("error", &error)])
                    }
                }
                if !this.editing_last_turn.pending() {
                    this.run_history_actions(cx);
                }
                cx.emit(SessionChanged);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Called before ordinary send consumes composer text or attachments.
    /// Returns true while this edit owns the submission (including rejection).
    pub(super) fn submit_edited(&mut self, cx: &mut Context<Self>) -> bool {
        if self.editing_last_turn.active || self.editing_last_turn.blocked {
            return true;
        }
        let recovery =
            locked(&self.store).and_then(|store| store.edit_recovery_reason(self.summary.id));
        match recovery {
            Ok(Some(reason)) => {
                self.editing_last_turn.blocked = true;
                self.status = reason;
                cx.notify();
                return true;
            }
            Err(error) => {
                self.status = tr_fmt(
                    "Could not verify conversation history: {error}. Your draft is preserved.",
                    &[("error", &error)],
                );
                cx.notify();
                return true;
            }
            Ok(None) => {}
        }
        let Some(edit) = self.editing_last_turn.prepared.clone() else {
            return false;
        };
        if self.input.read(cx).content.is_empty() && self.attachments.is_empty() {
            // Clearing the recalled prompt cancels the edit without touching
            // either provider or history. The next new prompt sends normally.
            self.editing_last_turn.prepared = None;
            self.status = "Ready".into();
            self.run_history_actions(cx);
            cx.notify();
            return true;
        }
        let text = self.input.read(cx).content.trim();
        if text.eq_ignore_ascii_case("/compact")
            || text.eq_ignore_ascii_case("/mcp")
            || ["btw", "draft", "add-to-folder"]
                .iter()
                .any(|command| natsu_core::composer::consume_command(text, command).is_some())
            || self.draft_active(cx)
        {
            self.status = tr("Cancel message editing before running a local command").into();
            cx.notify();
            return true;
        }
        if !self.input.read(cx).has_message_text() && self.attachments.is_empty() {
            return true;
        }
        if self.busy
            || self.stopping
            || self.attaching
            || self.account_switching
            || self.preparing_worktree
            || self.settings.worktree_removed
            || self.input.read(cx).is_composing()
            || !self.follow_ups.state.messages.is_empty()
            || self.follow_ups.state.draft.is_some()
            || self.follow_ups.edit.is_some()
            || self.follow_ups.sending.is_some()
            || self.follow_ups.state.revision != self.follow_ups.persisted
            || !edit.matches(self.transcript.read(cx).source_rows())
            || self.summary.provider_id.as_deref() != Some(edit.provider_id.as_str())
            || self.summary.provider != edit.provider()
            || self.settings.account.id != edit.account_id
            || self.execution_cwd() != edit.cwd
        {
            self.status = tr("Conversation changed; cancel the edit before sending").into();
            cx.notify();
            return true;
        }
        let kind = Kind::from_id(&self.summary.provider);
        let Some(binary) = provider::resolve(kind) else {
            self.status = tr_fmt(
                "{provider} executable was not found; edited prompt preserved",
                &[("provider", &kind.label())],
            );
            cx.notify();
            return true;
        };
        self.attach_account(cx);
        let mut settings = self.settings.clone();
        settings.environment.extend(self.app_environment.clone());
        let request = provider::Request {
            kind,
            binary,
            cwd: PathBuf::from(self.execution_cwd()),
            prompt: String::new(),
            provider_id: Some(edit.provider_id.clone()),
            model: self.model.clone(),
            settings,
        };
        let prompt = self.input.read(cx).content.to_string();
        let attachments = self.attachments.clone();
        let checked_attachments = attachments.clone();
        self.editing_last_turn.active = true;
        // Keep the visible draft in place until confirmation, including on a
        // rejected RPC. IME composition was checked before making it read-only.
        self.input.update(cx, |input, _| input.set_read_only(true));
        self.status = tr("Rewinding last turn…").into();
        let store = self.store.clone();
        let id = self.summary.id;
        let work = cx.background_executor().spawn(async move {
            natsu_core::composer::validate_attachments(&checked_attachments)?;
            locked(&store)?.validate_edit_last_turn(id, &edit)?;
            let target = provider::RewindTarget {
                before_turn: edit.provider_turn_id.as_deref(),
                user_turn_index: Some(edit.user_turn_index),
            };
            let binding = match provider::rewind_turn(request, target) {
                Ok(binding) => binding,
                Err(error) => {
                    if error.provider_may_have_changed {
                        locked(&store)?.mark_edit_recovery_required(id)?;
                        return Err(format!("Provider recovery required: {error}"));
                    }
                    return Err(error.to_string());
                }
            };
            // Provider confirmation is the only path to the destructive write.
            match locked(&store)?.finish_edit_last_turn(id, &edit, &binding) {
                Ok(()) => {
                    let mut checkpoint_warning = None;
                    if let (Some(cp_turn_id), Some(cp_store)) = (
                        edit.checkpoint_turn_id.as_deref(),
                        natsu_core::checkpoint::store(),
                    ) {
                        let session_key = id.to_string();
                        if let Err(err) = cp_store.exclusive(|cp| {
                            cp.restore_turn_before(&session_key, &edit.cwd, cp_turn_id)
                        }) {
                            checkpoint_warning = Some(err);
                        }
                    }
                    Ok((edit, binding, checkpoint_warning))
                }
                Err(error) => Err(format!(
                    "Provider recovery required: Provider rewound, but local history changed: {error}"
                )),
            }
        });
        cx.spawn(async move |this,cx| {
            let result: Result<(EditSnapshot,String,Option<String>),String> = work.await;
            let _ = this.update(cx,|this,cx| {
                this.editing_last_turn.active = false;
                this.input.update(cx,|input,_| input.set_read_only(false));
                match result {
                    Ok((edit,binding,checkpoint_warning)) => {
                        this.editing_last_turn.prepared = None;
                        this.summary.provider_id = Some(binding);
                        this.settings.turns.retain(|&row,_| row < edit.start);
                        this.transcript.update(cx,|view,cx| view.replace_history(edit.rows[..edit.start].to_vec(),cx));
                        this.summary.has_messages = edit.start > 0;
                        this.context = None;
                        if let Some(warning) = checkpoint_warning {
                            this.status = tr_fmt(
                                "Rewound conversation; kept current workspace files ({warning})",
                                &[("warning", &warning)],
                            );
                        }
                        if this.input.read(cx).content.as_str() == prompt && this.attachments == attachments {
                            // Normal submit still owns mode commands, attachments,
                            // account checks, durable acceptance and failure recovery.
                            this.send(cx);
                        } else {
                            // Programmatic composer updates can bypass read-only.
                            // Preserve both the new composer and the accepted edit.
                            this.preserve_interrupted_edit(prompt,attachments,edit.start,cx);
                        }
                        this.run_history_actions(cx);
                    }
                    Err(error) => {
                        if error.starts_with("Provider recovery required:") {
                            this.editing_last_turn.blocked = true;
                            this.editing_last_turn.prepared = None;
                            this.status = format!("{error}. Start a new conversation; your edited draft is preserved here.");
                        } else {
                            this.status = tr_fmt("Could not rewind last turn: {error}. Your edited prompt is preserved.", &[("error", &error)]);
                        }
                    }
                }
                cx.emit(SessionChanged); cx.notify();
            });
        }).detach();
        cx.notify();
        true
    }
    fn preserve_interrupted_edit(
        &mut self,
        text: String,
        attachments: Vec<PathBuf>,
        at: usize,
        cx: &mut Context<Self>,
    ) {
        let message = natsu_core::follow_up::Message {
            id: format!("edited-{}-{}", self.summary.id, natsu_core::time::now_ms()),
            text,
            attachments,
            at,
            ..Default::default()
        };
        if self.follow_ups.state.draft.is_none() {
            self.follow_ups.state.draft = Some(message);
        } else {
            self.follow_ups.state.paused = true;
            self.follow_ups.state.messages.push(message);
        }
        self.save_follow_ups(cx);
        self.status = tr("Last turn rewound; the edited prompt was saved as a draft because the composer changed").into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use natsu_core::{store::Store, transcript::Transcript};
    use std::sync::Mutex;
    #[gpui::test]
    fn cancelled_recall_preserves_history_and_native_provider_binding(cx: &mut TestAppContext) {
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        let mut session = store.create("codex", "/project").unwrap();
        store.provider_id(session.id, "thread").unwrap();
        session.provider_id = Some("thread".into());
        let mut transcript = Transcript::default();
        transcript.begin("user");
        transcript.append("Original");
        transcript.begin("assistant");
        transcript.append("Answer");
        store.write_rows(session.id, 0, &transcript.rows).unwrap();
        let edit = store
            .prepare_edit_last_turn(session.id, &transcript.rows, Some("turn"))
            .unwrap();
        let chat = cx.new(|cx| Conversation::new(session, Arc::new(Mutex::new(store)), cx));
        chat.update(cx, |chat, cx| {
            chat.loaded = true;
            chat.transcript
                .update(cx, |view, cx| view.patch(0, transcript.rows.clone(), cx));
            chat.editing_last_turn.prepared = Some(edit);
            assert!(chat.submit_edited(cx));
            assert!(!chat.editing_last_turn.pending());
            assert_eq!(chat.transcript.read(cx).source_rows(), transcript.rows);
            assert_eq!(chat.summary.provider_id.as_deref(), Some("thread"));
            assert_eq!(
                locked(&chat.store)
                    .unwrap()
                    .load(chat.summary.id)
                    .unwrap()
                    .rows,
                transcript.rows
            );
        });
    }
    #[gpui::test]
    fn newer_composer_and_saved_draft_survive_interrupted_edit_recovery(cx: &mut TestAppContext) {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let session = store.create("codex", "/project").unwrap();
        let chat = cx.new(|cx| Conversation::new(session, Arc::new(Mutex::new(store)), cx));
        chat.update(cx, |chat, cx| {
            chat.loaded = true;
            chat.input
                .update(cx, |input, cx| input.set_text("New draft".into(), cx));
            chat.attachments.push("/tmp/new.png".into());
            chat.follow_ups.state.draft = Some(natsu_core::follow_up::Message {
                id: "saved".into(),
                text: "Existing draft".into(),
                ..Default::default()
            });
            chat.preserve_interrupted_edit("Edited prompt".into(), Vec::new(), 0, cx);
            assert_eq!(chat.input.read(cx).content, "New draft");
            assert_eq!(chat.attachments, vec![PathBuf::from("/tmp/new.png")]);
            assert_eq!(
                chat.follow_ups.state.draft.as_ref().unwrap().text,
                "Existing draft"
            );
            assert_eq!(chat.follow_ups.state.messages[0].text, "Edited prompt");
            assert!(chat.follow_ups.state.paused);
        });
    }
    #[gpui::test]
    fn local_commands_and_cancel_never_remove_recalled_history(cx: &mut TestAppContext) {
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        let mut session = store.create("codex", "/project").unwrap();
        store.provider_id(session.id, "thread").unwrap();
        session.provider_id = Some("thread".into());
        let mut transcript = Transcript::default();
        transcript.begin("user");
        transcript.append("Original");
        transcript.begin("assistant");
        transcript.append("Answer");
        store.write_rows(session.id, 0, &transcript.rows).unwrap();
        let edit = store
            .prepare_edit_last_turn(session.id, &transcript.rows, Some("turn"))
            .unwrap();
        let chat = cx.new(|cx| Conversation::new(session, Arc::new(Mutex::new(store)), cx));
        chat.update(cx, |chat, cx| {
            chat.loaded = true;
            chat.transcript
                .update(cx, |view, cx| view.patch(0, transcript.rows.clone(), cx));
            chat.editing_last_turn.prepared = Some(edit);
            chat.input
                .update(cx, |input, cx| input.set_text("/compact".into(), cx));
            assert!(chat.submit_edited(cx));
            assert!(chat.editing_last_turn.pending());
            assert_eq!(chat.input.read(cx).content, "/compact");
            assert!(chat.cancel_edit_last_turn(cx));
            assert!(!chat.editing_last_turn.pending());
            assert_eq!(chat.input.read(cx).content, "/compact");
            assert_eq!(
                locked(&chat.store)
                    .unwrap()
                    .load(chat.summary.id)
                    .unwrap()
                    .rows,
                transcript.rows
            );
        });
    }
    #[gpui::test]
    fn persisted_recovery_guard_preserves_a_new_composer_before_normal_send(
        cx: &mut TestAppContext,
    ) {
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        let mut session = store.create("pi", "/project").unwrap();
        store.provider_id(session.id, "original").unwrap();
        session.provider_id = Some("original".into());
        let mut transcript = Transcript::default();
        transcript.begin("user");
        transcript.append("Original");
        store.write_rows(session.id, 0, &transcript.rows).unwrap();
        let edit = store
            .prepare_edit_last_turn(session.id, &transcript.rows, None)
            .unwrap();
        store.provider_id(session.id, "changed").unwrap();
        assert!(
            store
                .finish_edit_last_turn(session.id, &edit, "fork")
                .is_err()
        );
        let chat = cx.new(|cx| Conversation::new(session, Arc::new(Mutex::new(store)), cx));
        chat.update(cx, |chat, cx| {
            chat.loaded = true;
            chat.input.update(cx, |input, cx| {
                input.set_text("Unsent edited prompt".into(), cx)
            });
            assert!(chat.submit_edited(cx));
            assert!(chat.editing_last_turn.blocked);
            assert_eq!(chat.input.read(cx).content, "Unsent edited prompt");
            assert!(!chat.cancel_edit_last_turn(cx));
        });
    }
    #[gpui::test]
    fn hard_blockers_report_status_and_drafts_trigger_confirmation_guard(cx: &mut TestAppContext) {
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        let mut session = store.create("codex", "/project").unwrap();
        store.provider_id(session.id, "thread").unwrap();
        session.provider_id = Some("thread".into());
        let mut transcript = Transcript::default();
        transcript.begin("user");
        transcript.append("First");
        transcript.begin("assistant");
        transcript.append("Reply 1");
        transcript.begin("user");
        transcript.append("Second");
        transcript.begin("assistant");
        transcript.append("Reply 2");
        store.write_rows(session.id, 0, &transcript.rows).unwrap();
        let chat = cx.new(|cx| Conversation::new(session, Arc::new(Mutex::new(store)), cx));
        chat.update(cx, |chat, cx| {
            chat.loaded = true;
            chat.transcript
                .update(cx, |view, cx| view.patch(0, transcript.rows.clone(), cx));
            // Hard blocker: busy sets a clear message instead of failing silently.
            chat.busy = true;
            assert!(chat.hard_edit_blocker(cx).is_some());
            chat.busy = false;
            assert!(chat.hard_edit_blocker(cx).is_none());

            // Soft conflict: active composer text triggers confirmation instead of blocking.
            chat.input
                .update(cx, |input, cx| input.set_text("Unsent draft".into(), cx));
            assert!(chat.has_edit_confirmation_conflicts(cx));

            // Provider turn id lookup resolves per-turn rather than only the last turn.
            chat.settings.turns.insert(
                1,
                natsu_core::agent::TurnInfo {
                    provider_turn_id: Some("turn-1".into()),
                    ..Default::default()
                },
            );
            chat.settings.turns.insert(
                3,
                natsu_core::agent::TurnInfo {
                    provider_turn_id: Some("turn-2".into()),
                    ..Default::default()
                },
            );
            assert_eq!(
                provider_turn_id_for_row(&transcript.rows, &chat.settings.turns, 0).as_deref(),
                Some("turn-1")
            );
            assert_eq!(
                provider_turn_id_for_row(&transcript.rows, &chat.settings.turns, 2).as_deref(),
                Some("turn-2")
            );
        });
    }
}
