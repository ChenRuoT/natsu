//! RemoteSession.tsx's host observation and composer restrictions.
use super::*;
use natsu_core::i18n::tr;
use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct State {
    pub(super) client: Option<Arc<natsu_core::remote::Connections>>,
    clock: Option<gpui::Task<()>>,
    first_draft: Option<(String, natsu_core::follow_up::Message)>,
    pub(super) refreshing: bool,
    pub(super) pending: bool,
    pub(super) online: bool,
    error: Option<String>,
    rejected: Option<Value>,
    snapshot: Option<Value>,
    pub(super) capabilities: std::collections::HashSet<String>,
}
impl State {
    fn legacy_recovery_error(&self) -> Option<&str> {
        self.rejected.as_ref().filter(|rejected| rejected["legacyRecovery"] == true)
            .map(|rejected| rejected["error"].as_str().unwrap_or(tr("Older pending requests could not be linked to one conversation. Open the original desktop to recover them.")))
    }
}
impl Conversation {
    pub(super) fn is_remote(&self) -> bool {
        self.summary.cwd.starts_with("remote://")
    }
    pub(crate) fn remote_connection_error(&mut self, error: &str, cx: &mut Context<Self>) {
        if self.is_remote() && !self.busy {
            self.remote_state.online = false;
            self.remote_state.error = Some(error.into());
            self.status = error.into();
            cx.notify();
        }
    }
    pub(super) fn load_remote(&mut self, cx: &mut Context<Self>) {
        if self.remote_state.clock.is_none() && !cfg!(test) {
            self.remote_state.clock = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(3))
                        .await;
                    if this
                        .update(cx, |this, cx| {
                            // Live turns have their own 750 ms sync and control loop.
                            if !this.busy && !this.stopping && !this.history_unloaded {
                                this.refresh_remote_snapshot(cx);
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }
        if !self.loaded || self.history_unloaded {
            self.refresh_remote_snapshot(cx);
        }
    }
    pub(super) fn refresh_remote_snapshot(&mut self, cx: &mut Context<Self>) {
        if self.remote_state.refreshing || self.busy || self.stopping {
            return;
        }
        self.remote_state.refreshing = true;
        let initial = !self.loaded || self.history_unloaded;
        self.loading = initial;
        let store = self.store.clone();
        let id = self.summary.id;
        let known = self.remote_state.snapshot.clone();
        if self.remote_state.client.is_none() {
            self.remote_state.client = natsu_core::remote::default_connections().ok();
        }
        let client = self.remote_state.client.clone();
        let work = cx.background_executor().spawn(async move {
            let (mut remote, mut settings) = {
                let store = locked(&store)?;
                (
                    store
                        .remote_session(id)?
                        .ok_or(tr("Remote session no longer exists"))?,
                    store.agent_settings(id)?.unwrap_or_default(),
                )
            };
            let client = client.ok_or(tr("Remote connections are unavailable"))?;
            let machine = remote.machine(&client)?;
            let descriptor = if initial {
                Some(client.request(&machine.id, "environment.describe", json!({}))?)
            } else {
                None
            };
            let snapshot = remote
                .session_id
                .as_deref()
                .map(|session| client.load_session(&machine.id, session, known.as_ref()))
                .transpose()?;
            if let Some(snapshot) = snapshot.as_ref() {
                let store = locked(&store)?;
                let summary = store.register_remote_summary(&remote.project, snapshot)?;
                remote = store
                    .remote_session(summary.id)?
                    .ok_or(tr("Remote session identity is missing"))?;
                settings = store.agent_settings(summary.id)?.unwrap_or_default();
            }
            let changed = initial
                || known.as_ref().map(|s| &s["revision"])
                    != snapshot.as_ref().map(|s| &s["revision"]);
            let history = if changed {
                let qualified = snapshot.as_ref().map(|snapshot| {
                    let mut snapshot = snapshot.clone();
                    if let Some(id) = remote.session_id.as_deref() {
                        natsu_core::remote::attachments::qualify_snapshot(
                            &mut snapshot,
                            &remote.project.environment_id,
                            id,
                        );
                    }
                    snapshot
                });
                let (history, turns) = qualified
                    .as_ref()
                    .map(natsu_core::store::Store::project_remote_history)
                    .transpose()?
                    .unwrap_or_default();
                Some((
                    crate::transcript::PreparedHistory::new(history.rows, false),
                    turns,
                ))
            } else {
                None
            };
            Ok::<_, String>((remote, settings, snapshot, history, descriptor))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.remote_state.refreshing = false;
                this.loading = false;
                match result {
                    Ok((remote, settings, snapshot, history, descriptor)) => {
                        this.remote_state.online = true;
                        this.remote_state.error = remote
                            .rejected
                            .as_ref()
                            .and_then(|rejected| rejected["error"].as_str().map(str::to_owned));
                        this.remote_state.rejected = remote.rejected;
                        this.remote_state.pending = !remote.outbox.is_empty()
                            || this.remote_state.legacy_recovery_error().is_some();
                        this.summary = remote.summary;
                        if let Some(descriptor) = descriptor {
                            this.remote_state.capabilities = descriptor["capabilities"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|v| v.as_str().map(str::to_owned))
                                .collect();
                        }
                        if settings.revision > this.settings.revision
                            || (initial && settings.revision >= this.settings.revision)
                        {
                            this.settings = settings;
                            this.model = this.settings.model.clone();
                        }
                        if let Some((history, turns)) = history {
                            this.settings.turns = turns.clone();
                            this.transcript.update(cx, |view, cx| {
                                view.set_turns(turns);
                                view.install_prepared_history(history, cx);
                            });
                        }
                        this.loaded = true;
                        this.history_unloaded = false;
                        this.status = "Ready".into();
                        let running = snapshot.as_ref().is_some_and(|s| s["status"] == "running");
                        if let Some(snapshot) = &snapshot {
                            if let Some(unread) = snapshot.get("unreadReplyId") {
                                cx.emit(super::ReplyChanged(unread.as_str().map(str::to_owned)));
                            }
                            this.context = snapshot["session"]
                                .get("context")
                                .cloned()
                                .and_then(|context| serde_json::from_value(context).ok());
                            if let Some(title) = snapshot["session"]["title"].as_str() {
                                this.summary.title = title.into();
                            }
                            this.summary.provider_id = snapshot["session"]["providerSessionId"]
                                .as_str()
                                .map(str::to_owned);
                            this.summary.has_messages = snapshot["session"]["blocks"]
                                .as_array()
                                .is_some_and(|b| !b.is_empty());
                            this.install_remote_draft(snapshot, cx);
                            this.install_remote_plans(snapshot, cx);
                        }
                        this.remote_state.snapshot = snapshot;
                        if initial {
                            this.refresh_catalog(cx);
                            this.refresh_git(cx);
                        }
                        if let Some((row, query)) = this.pending_search.take() {
                            this.reveal_search(row, query, cx);
                        }
                        if running && !this.busy && !this.stopping {
                            this.settings.remote_action = Some(json!({"type":"attach"}));
                            this.launch_prompt(String::new(), cx);
                        } else {
                            this.run_history_actions(cx);
                        }
                    }
                    Err(error) => this.remote_connection_error(&error, cx),
                }
                cx.emit(SessionChanged);
                cx.notify();
            });
        })
        .detach();
    }
    fn install_remote_draft(&mut self, snapshot: &Value, cx: &mut Context<Self>) {
        let state = &mut self.follow_ups.state;
        state.draft = None;
        state.older_drafts.clear();
        for block in snapshot["session"]["blocks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|b| b["draft"] == true)
        {
            state.push_draft(natsu_core::follow_up::Message {
                id: block["id"].as_str().unwrap_or_default().to_owned(),
                text: block["text"].as_str().unwrap_or_default().to_owned(),
                mode: (block["intent"] == "plan").then(|| "plan".into()),
                // Display names only. Restore resolves the host references again.
                attachments: block["attachments"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|f| f["name"].as_str().map(std::path::PathBuf::from))
                    .collect(),
                at: self.transcript.read(cx).source_rows().len(),
                ..Default::default()
            });
        }
        let draft = state.draft.clone();
        self.transcript
            .update(cx, |view, cx| view.set_saved_draft(draft, cx));
    }

    fn multi_draft(&self) -> bool {
        self.remote_state
            .capabilities
            .contains("sessions.multiDraft")
    }

    pub(super) fn remote_send_guard(&mut self, cx: &mut Context<Self>) -> bool {
        let error = if !self.loaded {
            Some(tr("Wait for this remote conversation to load."))
        } else if !self.remote_state.online {
            Some(tr(
                "The machine is offline. Reconnect in Settings → Connections, then Retry.",
            ))
        } else if self.remote_state.pending {
            Some(self.remote_state.legacy_recovery_error().unwrap_or(tr(
                "A remote command needs confirmation. Choose Retry before sending another message.",
            )))
        } else if !self.multi_draft() && self.follow_ups.state.draft.is_some() {
            Some(tr(
                "Update Natsu Host to keep multiple drafts or send another message without losing this draft.",
            ))
        } else if self.stopping || (self.busy && !(self.multi_draft() && self.draft_active(cx))) {
            Some(tr(
                "Wait for this remote turn to finish before sending another message.",
            ))
        } else {
            None
        };
        if let Some(error) = error {
            self.status = error.into();
            cx.notify();
            return true;
        }
        if self.settings.new_worktree && self.settings.worktree_cwd.is_none() {
            if !self.preparing_worktree {
                self.prepare_worktree(cx);
            }
            return true;
        }
        if !self.attachments.is_empty()
            && !self
                .remote_state
                .capabilities
                .contains("attachments.upload")
        {
            self.status =
                tr("Update Natsu Host in Connections settings to send attachments.").into();
            cx.notify();
            return true;
        }
        if self.settings.plan && !self.remote_state.capabilities.contains("sessions.plan") {
            self.status = tr("Update Natsu Host in Connections settings to use Plan mode.").into();
            cx.notify();
            return true;
        }
        if self.draft_active(cx) && !self.remote_state.capabilities.contains("sessions.draft") {
            self.status = tr("Update Natsu Host in Connections settings to save drafts.").into();
            cx.notify();
            return true;
        }
        let text = self.input.read(cx).content.trim();
        if text == "/compact" {
            self.input
                .update(cx, |input, cx| input.set_text(String::new(), cx));
            self.launch_prompt("/compact".into(), cx);
            return true;
        }
        if text.starts_with('/')
            && !["/plan", "/draft"]
                .iter()
                .any(|command| text == *command || text.starts_with(&format!("{command} ")))
        {
            self.status =
                tr("Only /plan, /compact and saved drafts are supported by this remote host.")
                    .into();
            cx.notify();
            return true;
        }
        if self.settings.operator || self.settings.orchestrator {
            self.status =
                tr("Operator and orchestration are not available on remote projects.").into();
            cx.notify();
            return true;
        }
        false
    }
    pub(super) fn remote_draft_action(&mut self, id: &str, send: bool, cx: &mut Context<Self>) {
        if self.follow_ups.saving_draft
            || self.stopping
            || self.remote_state.pending
            || !self.remote_state.online
        {
            return;
        }
        if !send {
            self.remove_remote_draft(id.to_owned(), cx);
            return;
        }
        if self.busy {
            self.show_notice(
                tr("Wait for this remote turn to finish before sending another message."),
                cx,
            );
            return;
        }
        let Some(draft) = self.follow_ups.state.drafts().find(|m| m.id == id).cloned() else {
            return;
        };
        self.settings.remote_action = Some(
            json!({"type":"send","draftBlockId":draft.id,"intent":draft.mode.as_deref().unwrap_or("default")}),
        );
        self.launch_prompt(draft.text, cx);
    }

    fn remove_remote_draft(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(client) = self.remote_state.client.clone() else {
            return;
        };
        let store = self.store.clone();
        let session = self.summary.id;
        self.follow_ups.saving_draft = true;
        let work = cx.background_executor().spawn(async move {
            let binding = locked(&store)?
                .remote_session(session)?
                .ok_or(tr("Remote session no longer exists"))?;
            crate::runtime::remote::change_draft(&client, &binding, None, Some(&id))?;
            Ok::<_, String>(id)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.follow_ups.saving_draft = false;
                match result {
                    Err(e) => this.draft_error(e, cx),
                    Ok(id) => {
                        this.follow_ups.state.take_draft(&id);
                        this.sync_draft(cx);
                    }
                }
                cx.emit(SessionChanged);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn remote_save_draft(&mut self, cx: &mut Context<Self>) {
        if !self.remote_send_guard(cx) {
            self.remote_exchange(None, cx);
        }
    }

    pub(super) fn finish_first_draft(&mut self, success: bool, cx: &mut Context<Self>) {
        if let Some((raw, m)) = self.remote_state.first_draft.take() {
            self.follow_ups.saving_draft = false;
            if success
                && self.input.read(cx).content.as_ref() == raw
                && self.attachments == m.attachments
                && !self.input.read(cx).is_composing()
            {
                self.install_draft_input(None, cx);
            }
        }
    }

    pub(super) fn remote_exchange(&mut self, restore: Option<String>, cx: &mut Context<Self>) {
        if self.follow_ups.saving_draft
            || self.attaching
            || self.input.read(cx).is_composing()
            || self.remote_state.pending
            || !self.remote_state.online
            || self.stopping
        {
            return;
        }
        let raw = self.input.read(cx).content.to_string();
        let mut message = self.composer_draft(cx);
        message.id = natsu_core::mono::new_id();
        let save = !message.text.trim().is_empty() || !message.attachments.is_empty();
        if !save && restore.is_some() && !raw.is_empty() {
            self.show_notice(
                tr("Finish or clear the current command before restoring a draft."),
                cx,
            );
            return;
        }
        if !save && restore.is_none() {
            return;
        }
        if save && !self.multi_draft() && (restore.is_some() || self.busy || message.mode.is_some())
        {
            self.show_notice(tr("Update Natsu Host to keep multiple drafts or send another message without losing this draft."),cx);
            return;
        }
        if save && message.mode.as_deref().is_some_and(|m| m != "plan") {
            self.show_notice(tr("This mode is not available on remote projects."), cx);
            return;
        }
        let target = restore
            .as_ref()
            .and_then(|id| self.follow_ups.state.drafts().find(|m| &m.id == id))
            .cloned();
        if restore.is_some() && target.is_none() {
            return;
        }
        let Some(client) = self.remote_state.client.clone() else {
            return;
        };
        let binding = locked(&self.store).and_then(|s| {
            Ok((
                s.remote_session(self.summary.id)?
                    .ok_or(tr("Remote session no longer exists"))?,
                s.data_dir().map(Path::to_path_buf),
            ))
        });
        let (binding, dir) = match binding {
            Ok(v) => v,
            Err(e) => {
                self.draft_error(e, cx);
                return;
            }
        };
        if binding.session_id.is_none() {
            // Only the first draft needs the regular create + upload outbox.
            if self.busy || restore.is_some() {
                return;
            }
            self.settings.remote_action =
                Some(json!({"type":"draft","intent":message.mode.as_deref().unwrap_or("default")}));
            let launched = self.launch_prompt(message.text.clone(), cx);
            self.attachments = message.attachments.clone();
            if launched {
                self.remote_state.first_draft = Some((raw, message));
                self.follow_ups.saving_draft = true;
            }
            return;
        }
        self.follow_ups.saving_draft = true;
        let saved = save.then_some(message.clone());
        let work = cx.background_executor().spawn(async move {
            let mut target = target;
            if let Some(m) = &mut target {
                m.attachments.clear();
                let machine = binding.machine(&client)?;
                let session = binding
                    .session_id
                    .as_deref()
                    .ok_or(tr("Remote session no longer exists"))?;
                let snapshot = client.load_session(&machine.id, session, None)?;
                let block = snapshot["session"]["blocks"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|b| b["draft"] == true && b["id"] == m.id && b["text"] == m.text)
                    .ok_or(tr("Remote session no longer exists"))?;
                let key = natsu_core::mono::new_id();
                for (index, file) in block["attachments"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    let invalid = tr("Invalid remote attachment");
                    let name = file["name"]
                        .as_str()
                        .filter(|s| {
                            !s.is_empty()
                                && !s.contains(['/', '\\', ':'])
                                && *s != "."
                                && *s != ".."
                        })
                        .ok_or(invalid)?;
                    let bytes = natsu_core::remote::attachments::read_session_attachment(
                        &client,
                        &machine.id,
                        session,
                        file["id"].as_str().ok_or(invalid)?,
                        file["size"].as_u64().ok_or(invalid)? as usize,
                    )?;
                    let root = dir
                        .as_ref()
                        .ok_or(invalid)?
                        .join("composer-messages")
                        .join(binding.summary.id.to_string())
                        .join(&key)
                        .join(index.to_string());
                    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
                    let path = root.join(name);
                    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
                    m.attachments.push(path);
                }
            }
            if let Some(m) = &saved {
                crate::runtime::remote::change_draft(&client, &binding, Some(m), None)?;
            }
            Ok::<_, String>((saved, target))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.follow_ups.saving_draft = false;
                cx.notify();
                match result {
                    Err(e) => this.draft_error(e, cx),
                    Ok((saved, target)) => {
                        if let Some(m) = saved
                            && !this.follow_ups.state.drafts().any(|d| d.id == m.id)
                        {
                            this.follow_ups.state.push_draft(m);
                            this.sync_draft(cx);
                        }
                        cx.emit(SessionChanged);
                        if this.attaching
                            || this.input.read(cx).is_composing()
                            || this.input.read(cx).content.as_ref() != raw
                            || this.attachments != message.attachments
                            || this.composer_draft(cx).mode != message.mode
                        {
                            this.show_notice(
                                tr("The composer changed. Try again to save the current input."),
                                cx,
                            );
                            return;
                        }
                        this.install_draft_input(target, cx);
                        if let Some(id) = restore {
                            this.remove_remote_draft(id, cx);
                        }
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }
    pub(super) fn remote_notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.is_remote()
            || self.busy
            || (self.remote_state.error.is_none() && !self.remote_state.pending)
        {
            return None;
        }
        let legacy = self.remote_state.legacy_recovery_error();
        Some(div().mx_2().my_2().p_3().rounded_lg().bg(content(0.04)).flex().items_center().gap_2()
            .child(div().flex_1().text_size(px(12.)).child(if let Some(error) = legacy {error.to_owned()} else if self.remote_state.pending {tr("A remote command needs confirmation. Retry uses its original command ID.").to_owned()} else {self.remote_state.error.clone().unwrap_or_default()}))
            .when(legacy.is_none(), |d| d
            .child(crate::settings::widgets::secondary_button("remote-retry",if self.remote_state.rejected.is_some() {tr("Restore message")} else {"Retry"},true,false).debug_selector(|| "remote-retry".into()).child(if self.remote_state.rejected.is_some() {tr("Restore message")} else {"Retry"}).on_click(cx.listener(|this,_,_,cx| {
                if this.remote_state.rejected.is_some() { this.restore_remote_message(cx); } else {this.retry_remote(cx);}
            })))).into_any_element())
    }
    fn retry_remote(&mut self, cx: &mut Context<Self>) {
        if let Some(error) = self.remote_state.legacy_recovery_error() {
            self.status = error.to_owned();
            cx.notify();
            return;
        }
        if self.busy || self.stopping {
            return;
        }
        if self.remote_state.pending {
            self.settings.remote_action = Some(json!({"type": "retry"}));
            self.launch_prompt(String::new(), cx);
        } else {
            self.refresh_remote_snapshot(cx);
        }
    }
    pub(super) fn release_remote_snapshot(&mut self) {
        self.remote_state.snapshot = None;
    }
    fn restore_remote_message(&mut self, cx: &mut Context<Self>) {
        if let Some(error) = self.remote_state.legacy_recovery_error() {
            self.status = error.to_owned();
            cx.notify();
            return;
        }
        if !self.input.read(cx).content.trim().is_empty() || !self.attachments.is_empty() {
            self.status = tr("Clear the composer before restoring the rejected message.").into();
            cx.notify();
            return;
        }
        if let Some(rejected) = self.remote_state.rejected.as_ref() {
            let message = rejected["commands"]
                .as_array()
                .into_iter()
                .flatten()
                .rev()
                .find(|command| {
                    matches!(command["type"].as_str(), Some("send" | "draft" | "compact"))
                });
            if let Some(message) = message {
                let text = if message["type"] == "compact" {
                    "/compact"
                } else {
                    message["text"].as_str().unwrap_or("")
                };
                self.input
                    .update(cx, |input, cx| input.set_text(text.to_owned(), cx));
                self.attachments = rejected["uploads"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|upload| upload["path"].as_str().map(std::path::PathBuf::from))
                    .collect();
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
#[path = "remote_tests.rs"]
mod tests;
