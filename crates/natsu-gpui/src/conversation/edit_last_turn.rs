//! Editing a sent message recalls it first, and rewinds only when the user
//! resubmits.
use super::*;
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::{provider, store::EditSnapshot};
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
    /// Why the files stayed as they are after a rewind. The new turn owns the
    /// status line at once, so this has a line of its own until dismissed.
    files_kept: Option<String>,
}
/// What recalling a message took out of the composer, to put back if the
/// message turns out not to be editable.
struct Replaced {
    text: String,
    attachments: Vec<PathBuf>,
    queue: natsu_core::follow_up::State,
    queue_edit: Option<follow_up::QueueEdit>,
}
impl State {
    pub(super) fn pending(&self) -> bool {
        self.active || self.prepared.is_some() || self.blocked
    }
    pub(super) fn confirming(&self) -> bool {
        self.pending_confirm_turn.is_some()
    }
    pub(super) fn files_kept(&self) -> Option<&str> {
        self.files_kept.as_deref()
    }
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
        let replaced = Replaced {
            text: self.input.read(cx).content.to_string(),
            attachments: std::mem::take(&mut self.attachments),
            queue: self.follow_ups.state.clone(),
            queue_edit: self.follow_ups.edit.take(),
        };
        self.input
            .update(cx, |input, cx| input.set_text(String::new(), cx));
        if !replaced.queue.messages.is_empty() || replaced.queue.draft.is_some() {
            let state = &mut self.follow_ups.state;
            state.messages.clear();
            state.draft = None;
            state.older_drafts.clear();
            state.paused = false;
            state.revision += 1;
            self.follow_ups.persisted = state.revision;
            self.transcript
                .update(cx, |view, cx| view.set_saved_draft(None, cx));
        }
        self.start_prepare_edit_turn(turn, Some(replaced), window, cx);
    }
    /// Anything typed since then follows what was there before.
    fn restore_replaced(&mut self, replaced: Replaced, cx: &mut Context<Self>) {
        let typed = self.input.read(cx).content.to_string();
        if !replaced.text.is_empty() {
            let text = if typed.is_empty() {
                replaced.text
            } else {
                format!("{}\n\n{typed}", replaced.text)
            };
            self.input.update(cx, |input, cx| input.set_text(text, cx));
        }
        self.attachments.splice(0..0, replaced.attachments);
        if self.follow_ups.edit.is_none() {
            self.follow_ups.edit = replaced.queue_edit;
        }
        if !replaced.queue.messages.is_empty() || replaced.queue.draft.is_some() {
            let state = &mut self.follow_ups.state;
            let added = std::mem::take(&mut state.messages);
            state.messages = replaced.queue.messages;
            state.messages.extend(added);
            let added = std::mem::take(&mut state.older_drafts);
            let latest = state.draft.take();
            state.older_drafts = replaced.queue.older_drafts;
            state.draft = replaced.queue.draft;
            for draft in added.into_iter().chain(latest) {
                state.push_draft(draft);
            }
            state.paused = replaced.queue.paused;
            let draft = state.draft.clone();
            self.transcript
                .update(cx, |view, cx| view.set_saved_draft(draft, cx));
            self.save_follow_ups(cx);
        }
    }
    pub(super) fn dismiss_files_kept(&mut self, cx: &mut Context<Self>) {
        self.editing_last_turn.files_kept = None;
        cx.notify();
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
        if !self.is_remote()
            && self.summary.provider_id.is_some()
            && locked(&self.store)
                .and_then(|db| db.terminal_returned(&self.summary))
                .unwrap_or(true)
        {
            return Some(
                tr("Terminal history is separate. Rewinding this chat could remove CLI messages.")
                    .into(),
            );
        }
        if self.terminal_owned() {
            return Some(tr("Return to Natsu").into());
        }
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
        replaced: Option<Replaced>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rows = self.transcript.read(cx).source_rows().to_vec();
        let exact = natsu_core::store::turn_info(&rows, &self.settings.turns, turn)
            .and_then(|info| info.provider_turn_id.clone());
        self.editing_last_turn.active = true;
        self.status = tr("Preparing edit…").into();
        self.response_menu = None;
        let store = self.store.clone();
        let id = self.summary.id;
        let binding = self.summary.provider_id.clone();
        self.editing_last_turn.files_kept = None;
        let cleared = replaced
            .as_ref()
            .filter(|was| was.queue.revision != self.follow_ups.state.revision)
            .map(|_| self.follow_ups.state.clone());
        let work = cx.background_executor().spawn(async move {
            if let Some(state) = cleared {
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
                        this.status = if edit.checkpoint_turns.is_some() {
                            tr("Editing message — sending rewinds the chat and its file changes to before it")
                        } else {
                            tr("Editing message — sending rewinds the chat; files stay as they are")
                        }
                        .into();
                        this.editing_last_turn.prepared = Some(edit);
                    }
                    Ok(_) => {
                        if let Some(replaced) = replaced {
                            this.restore_replaced(replaced, cx);
                        }
                        this.status = tr("Composer or conversation changed; edit cancelled").into()
                    }
                    Err(error) => {
                        if let Some(replaced) = replaced {
                            this.restore_replaced(replaced, cx);
                        }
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
        self.status = tr("Rewinding…").into();
        let store = self.store.clone();
        let id = self.summary.id;
        let work = cx.background_executor().spawn(async move {
            natsu_core::composer::validate_attachments(&checked_attachments)?;
            locked(&store)?.validate_edit_last_turn(id, &edit)?;
            let target = provider::RewindTarget {
                before_turn: edit.provider_turn_id.as_deref(),
                position: Some(edit.position),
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
                    let files_kept = match (
                        edit.checkpoint_turns.as_deref(),
                        natsu_core::checkpoint::store(),
                    ) {
                        (Some(turns), Some(checkpoints)) => checkpoints
                            .exclusive(|store| {
                                store.restore_before_turns(&id.to_string(), &edit.cwd, turns)
                            })
                            .err(),
                        // The composer said so before the message was sent.
                        _ => None,
                    };
                    Ok((edit, binding, files_kept))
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
                    Ok((edit,binding,files_kept)) => {
                        this.editing_last_turn.prepared = None;
                        this.summary.provider_id = Some(binding);
                        if this.settings.turns.iter().any(|(&row,turn)| row >= edit.start && turn.reply_id.is_some()) {
                            cx.emit(super::ReplyChanged(None));
                        }
                        this.settings.turns.retain(|&row,_| row < edit.start);
                        let pager = this.history_pager();
                        let older = this.transcript.update(cx,|view,cx| {
                            // The edit only replaces rows of the store's window.
                            let older = view.older_history_cursor();
                            view.replace_history(edit.rows[..edit.start].to_vec(),cx);
                            view.set_history_pager(older,Some(pager));
                            older.is_some()
                        });
                        this.summary.has_messages = edit.start > 0 || older;
                        this.context = None;
                        this.editing_last_turn.files_kept = files_kept.map(|reason| {
                            tr_fmt(
                                "Chat rewound, but files stayed as they are: {reason}",
                                &[("reason", &reason)],
                            )
                        });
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
                            this.status = tr_fmt("Could not rewind: {error}. Your edited prompt is preserved.", &[("error", &error)]);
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
            // A recovered edit is never eligible for automatic delivery.
            self.follow_ups.state.older_drafts.push(message);
        }
        self.save_follow_ups(cx);
        self.status =
            tr("Chat rewound; the edited prompt was saved as a draft because the composer changed")
                .into();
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
            assert_eq!(chat.follow_ups.state.older_drafts[0].text, "Edited prompt");
            assert!(chat.follow_ups.state.messages.is_empty());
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
        });
    }
    #[gpui::test]
    fn a_message_that_cannot_be_edited_gives_the_composer_and_queue_back(cx: &mut TestAppContext) {
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        let session = store.create("codex", "/project").unwrap();
        let mut transcript = Transcript::default();
        transcript.begin("user");
        transcript.append("First");
        store.write_rows(session.id, 0, &transcript.rows).unwrap();
        let chat = cx.new(|cx| Conversation::new(session, Arc::new(Mutex::new(store)), cx));
        let message = |id: &str| natsu_core::follow_up::Message {
            id: id.into(),
            text: id.into(),
            ..Default::default()
        };
        chat.update(cx, |chat, cx| {
            chat.loaded = true;
            let replaced = Replaced {
                text: "Unsent".into(),
                attachments: vec!["/tmp/a.png".into()],
                queue: natsu_core::follow_up::State {
                    revision: 3,
                    messages: vec![message("queued")],
                    paused: true,
                    draft: Some(message("draft")),
                    older_drafts: vec![],
                },
                queue_edit: None,
            };
            // Typed while the message was being looked up.
            chat.input
                .update(cx, |input, cx| input.set_text("typed".into(), cx));
            chat.restore_replaced(replaced, cx);
            assert_eq!(chat.input.read(cx).content, "Unsent\n\ntyped");
            assert_eq!(chat.attachments, vec![PathBuf::from("/tmp/a.png")]);
            assert_eq!(chat.follow_ups.state.messages, vec![message("queued")]);
            assert_eq!(chat.follow_ups.state.draft, Some(message("draft")));
            assert!(chat.follow_ups.state.paused);
        });
    }
}
