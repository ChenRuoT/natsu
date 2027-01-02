//! Composer commands are handled before taking a draft or entering the turn queue.
use super::*;
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::provider::{self, Event, Request};
use natsu_core::tool::{ToolCall, ToolState};
use natsu_core::transcript::Row;

impl Conversation {
    /// Returns true when this input belongs to a local command, including failures.
    /// A rejected command keeps its draft and attachments intact.
    pub(super) fn handle_local_command(&mut self, cx: &mut Context<Self>) -> bool {
        let text = self.input.read(cx).content.trim().to_owned();
        if text.eq_ignore_ascii_case("/mcp") {
            if self.input.read(cx).is_composing() {
                return true;
            }
            self.completion
                .update(cx, |completion, cx| completion.open_mcp(cx));
            return true;
        }
        if self.git_action_command(&text, cx) {
            return true;
        }
        if let Some(request) = natsu_core::composer::consume_command(&text, "visualize") {
            self.visualize_command(&text, request, cx);
            return true;
        }
        if let Some(question) = natsu_core::composer::consume_command(&text, "btw") {
            let question = question.trim().to_owned();
            self.open_btw(question, false, cx);
            return true;
        }
        if let Some(prompt) = natsu_core::composer::consume_command(&text, "fork") {
            let prompt = prompt.trim().to_owned();
            self.fork_command(prompt, cx);
            return true;
        }
        if !text.eq_ignore_ascii_case("/compact") {
            return false;
        }
        self.compact_context(cx);
        true
    }

    pub(crate) fn fork_blocker(&self, cx: &gpui::App) -> Option<String> {
        if self.terminal_owned() {
            return Some(tr("Return to Natsu").into());
        }
        if !self.loaded || !self.history_ready() {
            return Some(tr("Conversation is still loading.").into());
        }
        if self.busy || self.stopping || self.controls.is_some() {
            return Some(tr("Wait for the current turn to finish before forking.").into());
        }
        if !self.follow_ups.state.messages.is_empty() {
            return Some(tr("Clear queued messages before forking.").into());
        }
        if self.editing_last_turn.pending() || self.editing_last_turn.confirming() {
            return Some(tr("Finish or cancel the current message edit before forking.").into());
        }
        if self.needs_approval() || !self.questions.is_empty() {
            return Some(tr("Resolve pending approvals or questions before forking.").into());
        }
        if self.attaching
            || self.account_switching
            || self.preparing_worktree
            || self.is_remote()
            || self.settings.mono.is_some()
            || self.settings.worktree_removed
        {
            return Some(tr("Forking is not available in this session.").into());
        }
        let has_user = self
            .transcript
            .read(cx)
            .source_rows()
            .iter()
            .any(|row| row.role == "user" && row.first);
        if !has_user {
            return Some(tr("Send a message before forking this conversation.").into());
        }
        None
    }

    fn fork_command(&mut self, prompt: String, cx: &mut Context<Self>) {
        if self.input.read(cx).is_composing() {
            return;
        }
        let initial_prompt = (!prompt.is_empty()).then_some(prompt);
        if self.request_fork(None, initial_prompt, cx) {
            self.completion
                .update(cx, |completion, cx| completion.dismiss(cx));
        }
    }

    pub(super) fn request_fork(
        &mut self,
        turn: Option<usize>,
        initial_prompt: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(reason) = self.fork_blocker(cx) {
            self.show_notice(reason, cx);
            return false;
        }
        match locked(&self.store).and_then(|store| store.edit_recovery_reason(self.summary.id)) {
            Ok(Some(reason)) => {
                self.show_notice(reason, cx);
                return false;
            }
            Err(error) => {
                self.show_notice(error, cx);
                return false;
            }
            Ok(None) => {}
        }
        let tail_excluded = turn
            .map(|turn| self.transcript.read(cx).fork_tail_excluded(turn))
            .unwrap_or(0);
        let disable_claude_hooks = cx
            .try_global::<crate::settings::Preferences>()
            .is_some_and(|preferences| !preferences.claude_hooks);
        self.show_notice(tr("Forking session…"), cx);
        cx.emit(crate::response_actions::ForkRequest {
            parent_id: self.summary.id,
            tail_excluded,
            initial_prompt,
            environment: self.app_environment.clone(),
            disable_claude_hooks,
        });
        true
    }

    fn visualize_command(&mut self, text: &str, request: &str, cx: &mut Context<Self>) {
        if self.input.read(cx).is_composing() {
            return;
        }
        if self.busy || self.stopping || !self.follow_ups.state.messages.is_empty() {
            self.show_notice(
                tr("Wait for the current turn and queued messages before /visualize."),
                cx,
            );
            return;
        }
        if !self.history_ready()
            || self.attaching
            || self.account_switching
            || self.preparing_worktree
            || self.is_remote()
            || self.settings.mono.is_some()
            || self.settings.worktree_removed
        {
            self.status = tr("/visualize is not available in this session.").into();
            cx.notify();
            return;
        }
        let request = self.completion.read(cx).prepare_prompt(request);
        let attachments = std::mem::take(&mut self.attachments);
        let mut message = self.message(text.to_owned(), attachments, None, cx);
        message.prepared_prompt = Some(natsu_core::visual_bridge::requested_prompt(&request));
        self.input.update(cx, |input, cx| {
            input.take(cx);
        });
        self.completion
            .update(cx, |completion, cx| completion.dismiss(cx));
        self.launch_message(message, cx);
    }

    pub(super) fn compact_context(&mut self, cx: &mut Context<Self>) {
        if self.terminal_guard(cx) {
            return;
        }
        if !self.history_ready() {
            self.defer_history_action(|this, cx| this.compact_context(cx), cx);
            return;
        }
        if self.input.read(cx).is_composing() {
            return;
        }
        if self.busy
            || self.stopping
            || self.controls.is_some()
            || !self.follow_ups.state.messages.is_empty()
        {
            self.show_notice(
                tr("Wait for the current turn and queued messages before compacting context."),
                cx,
            );
            return;
        }
        if self.editing_last_turn.pending()
            || self.attaching
            || self.account_switching
            || self.needs_approval()
            || !self.questions.is_empty()
        {
            return;
        }
        let kind = Kind::from_id(&self.summary.provider);
        if !provider::supports_compact(kind) {
            self.status = tr_fmt(
                "Context compaction is not supported by the native {transport} transport.",
                &[("transport", &kind.label())],
            );
            cx.notify();
            return;
        }
        if self.summary.provider_id.is_none() {
            self.status = tr("Send a message before compacting this chat.").into();
            cx.notify();
            return;
        }
        if self.settings.worktree_removed || self.preparing_worktree || !self.loaded {
            return;
        }
        match locked(&self.store).and_then(|store| store.edit_recovery_reason(self.summary.id)) {
            Ok(Some(reason)) => {
                self.status = reason;
                cx.notify();
                return;
            }
            Err(error) => {
                self.status = error;
                cx.notify();
                return;
            }
            Ok(None) => {}
        }
        self.attach_account(cx);
        let mut settings = self.settings.clone();
        settings.environment.extend(self.app_environment.clone());
        settings.disable_claude_hooks = cx
            .try_global::<crate::settings::Preferences>()
            .is_some_and(|preferences| !preferences.claude_hooks);
        let cwd = self.execution_cwd().to_owned();
        let provider_id = self.summary.provider_id.clone();
        let model = self.model.clone();
        self.cancel = Arc::new(AtomicBool::new(false));
        let cancel = self.cancel.clone();
        let mut context = self.context.unwrap_or_default();
        self.busy = true;
        self.submission_generation = self.submission_generation.wrapping_add(1);
        let generation = self.submission_generation;
        self.show_notice(tr("Compacting context…"), cx);
        let compact_start = self.transcript.read(cx).source_rows().len();
        let mut compact_tool = ToolCall::new(
            &format!(
                "manual-compaction-{}-{generation}",
                natsu_core::time::now_ms()
            ),
            "contextCompaction",
        );
        let mut compact_row = Row {
            role: "tool".into(),
            text: serde_json::to_string(&compact_tool).unwrap(),
            first: true,
            sent_at: Some(natsu_core::time::now_ms()),
            delivered: false,
        };
        self.transcript.update(cx, |view, cx| {
            view.patch(compact_start, vec![compact_row.clone()], cx);
        });
        let compact_draft = self.input.read(cx).content.clone();
        let clear_command = compact_draft.trim().eq_ignore_ascii_case("/compact");
        let store = self.store.clone();
        let session = self.summary.id;
        let source_provider = self.summary.provider.clone();
        let source_account = self.settings.account.id.clone();
        let persist_provider = source_provider.clone();
        let persist_account = source_account.clone();
        self.completion
            .update(cx, |completion, cx| completion.dismiss(cx));
        let work = cx.background_executor().spawn(async move {
            let mut commands = None;
            let cancelled = cancel.clone();
            let result = (|| {
                locked(&store)?.write_rows(session, compact_start, &[compact_row.clone()])?;
                let binary = provider::resolve(kind).ok_or_else(|| kind.unavailable_hint())?;
                let request = Request {
                    kind,
                    binary,
                    cwd: cwd.into(),
                    prompt: String::new(),
                    provider_id,
                    model,
                    settings,
                };
                provider::compact(request, cancel, |events| {
                    for event in events {
                        match event {
                            Event::Context { used, window } => context.merge(used, window),
                            Event::Commands(discovered) => commands = Some(discovered),
                            _ => {}
                        }
                    }
                    Ok(())
                })?;
                let store = locked(&store)?;
                if store
                    .agent_settings(session)?
                    .is_some_and(|settings| settings.account.id == persist_account)
                    && store.sessions()?.iter().any(|current| {
                        current.id == session && current.provider == persist_provider
                    })
                {
                    store.save_context_usage(session, &context)?;
                }
                Ok(())
            })();
            compact_tool.state = if cancelled.load(Ordering::Relaxed) {
                ToolState::Cancelled
            } else if result.is_ok() {
                ToolState::Completed
            } else {
                ToolState::Failed
            };
            compact_tool.output = result.as_ref().err().cloned().unwrap_or_default();
            compact_row.text = serde_json::to_string(&compact_tool).unwrap();
            let saved = locked(&store).and_then(|mut store| {
                store.write_rows(session, compact_start, &[compact_row.clone()])
            });
            (result.and(saved), context, commands, compact_row)
        });
        cx.spawn(async move |this, cx| {
            let (result, context, commands, compact_row) = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.submission_generation != generation {
                    return;
                }
                this.busy = false;
                this.stopping = false;
                this.transcript.update(cx, |view, cx| {
                    view.patch(compact_start, vec![compact_row], cx);
                });
                let source_selected = this.summary.provider == source_provider
                    && this.settings.account.id == source_account;
                if let Some(commands) = commands.filter(|_| source_selected) {
                    this.completion.update(cx, |completion, cx| {
                        completion.set_native_commands(commands, cx)
                    });
                }
                if source_selected {
                    this.context = Some(context);
                }
                this.status = match result {
                    Ok(()) => {
                        if clear_command && this.input.read(cx).content == compact_draft {
                            this.input.update(cx, |input, cx| {
                                input.take(cx);
                            });
                        }
                        "Ready".into()
                    }
                    Err(error) if error == "Stopped" => "Ready".into(),
                    Err(error) => error,
                };
                if this.status == "Ready" {
                    this.run_history_actions(cx);
                    this.pump_follow_ups(cx);
                }
                cx.emit(SessionChanged);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use natsu_core::store::Store;
    use std::{path::PathBuf, sync::Mutex};

    #[gpui::test]
    fn visualize_command_preserves_rejected_drafts_and_starts_an_explicit_turn(
        cx: &mut TestAppContext,
    ) {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let mut summary = store.create("codex", "/missing/visual-command").unwrap();
        summary.provider = "fixture".into();
        let window = cx.update(|cx| {
            input::bind(cx);
            crate::popover::bind(cx);
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| {
                    let mut view = Conversation::new(summary, Arc::new(Mutex::new(store)), cx);
                    view.loaded = true;
                    view.summary.has_messages = true;
                    view
                })
            })
            .unwrap()
        });
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        window
            .update(visual, |view, _, cx| {
                for text in ["/visualizer", "Explain /visualize", "> /visualize"] {
                    view.input
                        .update(cx, |input, cx| input.set_text(text.into(), cx));
                    assert!(!view.handle_local_command(cx));
                }
                view.busy = true;
                view.attachments = vec![PathBuf::from("/tmp/visual-context.txt")];
                view.input
                    .update(cx, |input, cx| input.set_text("/visualize".into(), cx));
                view.send(cx);
                assert!(view.follow_ups.state.messages.is_empty());
                assert_eq!(view.input.read(cx).content, "/visualize");
                assert_eq!(view.attachments.len(), 1);
                assert!(view.status.contains("Wait for the current turn"));

                view.busy = false;
                view.attachments.clear();
                view.input.update(cx, |input, cx| {
                    input.set_text("/Visualize Compare the two approaches".into(), cx)
                });
                view.send(cx);
                assert!(view.busy);
                assert!(view.input.read(cx).content.is_empty());
                let rows = view.transcript.read(cx).source_rows();
                assert_eq!(
                    rows.iter()
                        .filter(|row| row.is_prompt())
                        .map(|row| row.text.as_str())
                        .collect::<String>(),
                    "/Visualize Compare the two approaches"
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn fork_command_enforces_state_guards_and_emits_fork_request(cx: &mut TestAppContext) {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let summary = store.create("pi", "/missing/fork-command").unwrap();
        let parent_id = summary.id;
        let emitted: Arc<Mutex<Vec<crate::response_actions::ForkRequest>>> =
            Arc::new(Mutex::new(Vec::new()));
        let emitted_sink = emitted.clone();
        let window = cx.update(|cx| {
            input::bind(cx);
            crate::popover::bind(cx);
            cx.open_window(Default::default(), |_, cx| {
                let entity = cx.new(|cx| {
                    let mut view = Conversation::new(summary, Arc::new(Mutex::new(store)), cx);
                    view.loaded = true;
                    view
                });
                cx.subscribe(
                    &entity,
                    move |_, event: &crate::response_actions::ForkRequest, _| {
                        emitted_sink.lock().unwrap().push(event.clone());
                    },
                )
                .detach();
                entity
            })
            .unwrap()
        });
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        window
            .update(visual, |view, _, cx| {
                // Non-matching slash prefixes are not consumed.
                for text in ["/forked", "Explain /fork", "> /fork"] {
                    view.input
                        .update(cx, |input, cx| input.set_text(text.into(), cx));
                    assert!(!view.handle_local_command(cx));
                }

                // Empty conversation cannot be forked yet.
                view.input
                    .update(cx, |input, cx| input.set_text("/fork".into(), cx));
                assert!(view.handle_local_command(cx));
                assert!(emitted.lock().unwrap().is_empty());
                assert!(view.status.contains("Send a message before forking"));

                // Seed a completed turn in the transcript.
                let mut transcript = natsu_core::transcript::Transcript::default();
                transcript.begin("user");
                transcript.append("Explore option A");
                transcript.begin("assistant");
                transcript.append("Option A summary");
                view.transcript
                    .update(cx, |t, cx| t.patch(0, transcript.rows, cx));

                // Streaming / busy conversation blocks /fork and preserves draft.
                view.busy = true;
                view.input
                    .update(cx, |input, cx| input.set_text("/fork try B".into(), cx));
                assert!(view.handle_local_command(cx));
                assert!(emitted.lock().unwrap().is_empty());
                assert_eq!(view.input.read(cx).content, "/fork try B");
                assert!(view.status.contains("Wait for the current turn"));

                // Idle conversation with completed turn emits ForkRequest with optional prompt.
                view.busy = false;
                assert!(view.handle_local_command(cx));
                assert_eq!(view.input.read(cx).content, "/fork try B");
            })
            .unwrap();
        visual.run_until_parked();
        let requests = emitted.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].parent_id, parent_id);
        assert_eq!(requests[0].tail_excluded, 0);
        assert_eq!(requests[0].initial_prompt.as_deref(), Some("try B"));
    }
}
