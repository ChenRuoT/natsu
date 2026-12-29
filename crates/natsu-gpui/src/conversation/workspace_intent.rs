//! Only direct native submissions can carry an explicit grant. Other turns
//! (delegated, queued, restored, generated) can propose, never self-authorize.
use super::*;
use crate::runtime::workspace::{self, Choice};

impl Conversation {
    pub(crate) fn workspace_live(&self) -> Option<natsu_core::store::workspace_map::LiveSession> {
        use natsu_core::store::workspace_map::{Activity, LiveSession};
        if !self.loaded || self.is_remote() {
            return None;
        }
        let waiting = self.needs_approval()
            || self
                .workspace_intent
                .as_ref()
                .is_some_and(|m| matches!(m.status.as_str(), "pending" | "blocked"));
        Some(LiveSession {
            summary: self.summary.clone(),
            worktree_cwd: self.settings.worktree_cwd.clone(),
            removed: self.settings.worktree_removed,
            model: self.settings.model.clone(),
            activity: if waiting {
                Activity::Waiting
            } else if self.busy || self.workspace_deciding {
                Activity::Running
            } else {
                Activity::Idle
            },
        })
    }

    pub(super) fn send_composer(&mut self, alternate: bool, cx: &mut Context<Self>) {
        let text = self.input.read(cx).content.to_string();
        if !self.busy
            && !self.is_remote()
            && self.settings.mono.is_none()
            && !self.settings.internal_message
            && self.settings.prepared_prompt.is_none()
            && !self.sends_as_follow_up()
            && self.loaded
        {
            self.settings.workspace_directive = workspace::directive(text.trim());
        }
        self.send_follow_up(alternate, cx);
        self.settings.workspace_directive = None;
    }

    pub(super) fn workspace_waiting(&self) -> bool {
        self.workspace_checking
            || self.workspace_deciding
            || self
                .workspace_intent
                .as_ref()
                .is_some_and(|i| matches!(i.status.as_str(), "authorized" | "blocked" | "applying"))
    }

    pub(super) fn refresh_workspace_intent(&mut self, cx: &mut Context<Self>) {
        if self.is_remote() || self.settings.mono.is_some() || self.workspace_deciding {
            return;
        }
        self.workspace_checking = !self.busy;
        self.workspace_epoch += 1;
        let epoch = self.workspace_epoch;
        let db = self.store.clone();
        let id = self.summary.id;
        let task = cx.background_executor().spawn(async move {
            let store = locked(&db)?;
            Ok::<_, String>((
                workspace::load(&store, id, None)?,
                workspace::previous(&store, id)?,
            ))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.workspace_epoch != epoch {
                    return;
                }
                this.workspace_checking = false;
                match result {
                    Ok((intent, last)) => {
                        this.workspace_intent = intent;
                        this.previous_workspace =
                            last.filter(|m| m.destination() == Some(this.execution_cwd()));
                        if !this.busy
                            && this
                                .workspace_intent
                                .as_ref()
                                .is_some_and(|m| m.status == "authorized")
                        {
                            this.move_workspace(false, cx);
                        }
                        this.pump_follow_ups(cx);
                        this.run_pending_workspace_usage_resume(cx);
                    }
                    Err(error) => {
                        this.status = error;
                        this.follow_ups.state.paused = true;
                        if this.pending_workspace_usage_resume.take().is_some() {
                            this.usage_resume_pending = false;
                            cx.emit(SessionChanged);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn move_workspace(&mut self, back: bool, cx: &mut Context<Self>) {
        if self.workspace_deciding
            || self.busy
            || self.stopping
            || !self.loaded
            || self.needs_approval()
            || !self.background.tasks.is_empty()
            || self.account_switching
            || self.editing_last_turn.pending()
            || self.handoff_summary.is_some()
        {
            return;
        }
        let Some(intent) = (if back {
            &self.previous_workspace
        } else {
            &self.workspace_intent
        })
        .clone() else {
            return;
        };
        let db = self.store.clone();
        let control = cx
            .try_global::<crate::swarm::host::SwarmGlobal>()
            .and_then(|g| g.control.clone());
        let cancel = Arc::new(AtomicBool::new(false));
        let restricted = self.settings.plan
            || self.settings.orchestrator
            || self.settings.access == AccessMode::ReadOnly
            || self.settings.pending_provider_switch.is_some();
        self.workspace_cancel = Some(cancel.clone());
        self.workspace_deciding = true;
        self.workspace_epoch += 1;
        self.workspace_checking = false;
        let task = cx.background_executor().spawn(async move {
            let mut intent = if back {
                intent.return_request(&db)?
            } else {
                intent
            };
            let result = if restricted {
                Err("Current session settings prevent a workspace move".into())
            } else {
                intent.transfer(&db, control.as_ref(), &cancel)
            };
            match result {
                Ok(revision) => Ok((intent, Some(revision))),
                Err(e) => {
                    intent.block(&db, e)?;
                    Ok((intent, None))
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.workspace_deciding = false;
                this.workspace_cancel = None;
                match result {
                    Ok((intent, None)) => {
                        this.hold_workspace_queue(cx);
                        this.status = intent.failure.clone().unwrap_or_default();
                        this.workspace_intent = Some(intent);
                    }
                    Ok((intent, Some(revision))) => {
                        if this.settings.usage_grant.take().is_some() {
                            this.workspace_settings_deferred = true;
                        }
                        if let Some(limit) = this.settings.usage_limit.as_mut() {
                            limit.resume_at_reset = false;
                        }
                        this.bump_usage_resume_generation();
                        this.settings.worktree_cwd = intent
                            .destination()
                            .filter(|s| *s != this.summary.cwd)
                            .map(str::to_owned);
                        this.settings.revision = revision;
                        this.summary.provider_id = None;
                        this.context = None;
                        this.branch = None;
                        this.git = None;
                        this.workspace_intent = None;
                        this.status = "Ready".into();
                        this.refresh_git(cx);
                        this.refresh_workspace_intent(cx);
                        cx.emit(CheckoutChanged);
                        cx.emit(SessionChanged);
                    }
                    Err(e) => {
                        this.hold_workspace_queue(cx);
                        this.status = e;
                    }
                }
                if this.workspace_settings_deferred {
                    this.workspace_settings_deferred = false;
                    this.save_settings(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn hold_workspace_queue(&mut self, cx: &mut Context<Self>) {
        if !self.follow_ups.state.messages.is_empty() {
            self.follow_ups.state.paused = true;
            self.follow_ups.requested = None;
            self.follow_ups.continuations.clear();
            self.save_follow_ups(cx);
        }
    }

    fn decide_workspace(&mut self, choice: Choice, cx: &mut Context<Self>) {
        let Some(intent) = self.workspace_intent.clone() else {
            return;
        };
        if self.workspace_deciding
            || (choice != Choice::Dismiss
                && (self.settings.plan
                    || self.settings.access == AccessMode::ReadOnly
                    || self.busy && self.app_read_only))
        {
            return;
        }
        if choice == Choice::Dismiss && matches!(intent.status.as_str(), "authorized" | "blocked") {
            self.hold_workspace_queue(cx);
        }
        self.workspace_epoch += 1;
        self.workspace_checking = false;
        self.workspace_deciding = true;
        let store = self.store.clone();
        let control = cx
            .try_global::<crate::swarm::host::SwarmGlobal>()
            .and_then(|g| g.control.clone());
        let task = cx
            .background_executor()
            .spawn(async move { intent.decide(choice, &store, control.as_ref()) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.workspace_deciding = false;
                match result {
                    Ok(intent) => {
                        if let Some(id) = intent.child {
                            cx.emit(LinkedDraft(id));
                        }
                        this.workspace_intent = (intent.status == "authorized").then_some(intent);
                        cx.emit(CheckoutChanged);
                        this.refresh_workspace_intent(cx);
                    }
                    Err(e) => {
                        this.hold_workspace_queue(cx);
                        this.status = e;
                        this.refresh_workspace_intent(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn workspace_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(intent) = self.workspace_intent.as_ref() else {
            return self.workspace_history_card(cx);
        };
        let target = if let Some(tree) = &intent.target {
            format!(
                "{} · {}",
                tree.branch.as_deref().unwrap_or(&tree.head),
                tree.path
            )
        } else {
            tr_fmt(
                "Create worktree for {branch}",
                &[("branch", &intent.create.as_deref().unwrap_or(""))],
            )
        };
        let title = match intent.status.as_str() {
            "authorized" => tr("Move authorized. Waiting for a safe handoff."),
            "blocked" => tr("Move stopped. The current checkout is unchanged."),
            "applying" => tr("Check the worktree before retrying this interrupted action."),
            _ => match intent.choice {
                Choice::Linked => tr("Requested a linked session draft"),
                Choice::Temporary => tr("Requested temporary use"),
                _ => tr("Requested a session move"),
            },
        };
        let mut actions = vec![];
        if !(self.workspace_deciding || self.busy && intent.status == "applying") {
            if intent.status == "pending"
                && !self.settings.plan
                && self.settings.access != AccessMode::ReadOnly
                && !(self.busy && self.app_read_only)
            {
                actions.extend([
                    ("workspace-move", tr("Move this session"), Choice::Move),
                    (
                        "workspace-temporary",
                        tr("Use temporarily"),
                        Choice::Temporary,
                    ),
                    (
                        "workspace-linked",
                        tr("Start a linked draft"),
                        Choice::Linked,
                    ),
                ]);
            }
            actions.push(("workspace-dismiss", tr("Dismiss"), Choice::Dismiss));
        }
        if !self.workspace_deciding
            && intent.status == "blocked"
            && intent.target.is_some()
            && !self.settings.plan
            && self.settings.access != AccessMode::ReadOnly
            && !self.settings.orchestrator
        {
            actions.push((
                "workspace-linked",
                tr("Start a linked draft"),
                Choice::Linked,
            ));
        }
        Some(
            div()
                .mb_2()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(content(0.12))
                .text_size(px(12.))
                .flex()
                .flex_col()
                .gap_1()
                .child(title)
                .children(intent.failure.clone())
                .when(self.workspace_cancel.is_some(), |d| {
                    d.child(
                        tool_pill("cancel-move", tr("Cancel move"))
                            .tab_index(0)
                            .focus_visible(crate::theme::focus_ring)
                            .child(tr("Cancel move"))
                            .on_click(cx.listener(|this, _, _, _| {
                                if let Some(cancel) = &this.workspace_cancel {
                                    cancel.store(true, Ordering::Release);
                                }
                            })),
                    )
                })
                .child(div().text_color(content(0.7)).child(target))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .children(actions.into_iter().map(|(id, label, choice)| {
                            tool_pill(id, label)
                                .tab_index(0)
                                .focus_visible(crate::theme::focus_ring)
                                .child(label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.decide_workspace(choice, cx)
                                }))
                        })),
                )
                .into_any_element(),
        )
    }
}

impl Conversation {
    fn workspace_history_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let last = self.previous_workspace.as_ref();
        let cwd = self.execution_cwd();
        let mut outside = std::collections::BTreeSet::new();
        for info in self.transcript.read(cx).turns.values() {
            for visit in &info.checkouts {
                if !natsu_core::files::is_equal_or_inside(cwd, &visit.tree.path) {
                    outside.insert(visit.tree.path.clone());
                }
            }
        }
        if last.is_none() && outside.is_empty() {
            return None;
        }
        let mut card = div()
            .mb_2()
            .px_2()
            .text_size(px(12.))
            .text_color(content(0.75))
            .child(tr_fmt("Review covers {path} only.", &[("path", &cwd)]));
        if !outside.is_empty() {
            card = card.child(tr_fmt(
                "Outside this Review: {paths}",
                &[("paths", &outside.into_iter().collect::<Vec<_>>().join(", "))],
            ));
        }
        if self.workspace_cancel.is_some() {
            card = card.child(
                tool_pill("cancel-return", tr("Cancel move"))
                    .tab_index(0)
                    .focus_visible(crate::theme::focus_ring)
                    .child(tr("Cancel move"))
                    .on_click(cx.listener(|this, _, _, _| {
                        if let Some(cancel) = &this.workspace_cancel {
                            cancel.store(true, Ordering::Release);
                        }
                    })),
            );
        }
        if let Some(last) = last {
            let prior = last.origin().to_owned();
            let label = tr_fmt("Return to {path}", &[("path", &prior)]);
            card = card.child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        tool_pill("prior-review", tr("Previous Review"))
                            .tab_index(0)
                            .focus_visible(crate::theme::focus_ring)
                            .child(tr("Previous Review"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.emit(OpenSessionChanges(crate::review::ReviewTab::Session {
                                    cwd: prior.clone(),
                                    session: this.summary.id,
                                    path: None,
                                }));
                            })),
                    )
                    .when(!self.busy && !self.workspace_deciding, |d| {
                        d.child(
                            tool_pill("return-workspace", tr("Return to previous checkout"))
                                .tab_index(0)
                                .focus_visible(crate::theme::focus_ring)
                                .child(label)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.move_workspace(true, cx)),
                                ),
                        )
                    }),
            );
        }
        Some(card.into_any_element())
    }
}
