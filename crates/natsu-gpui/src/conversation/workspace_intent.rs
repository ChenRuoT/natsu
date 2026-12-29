//! Only direct native submissions can carry an explicit grant. Other turns
//! (delegated, queued, restored, generated) can propose, never self-authorize.
use super::*;
use crate::runtime::workspace::{self, Choice};

impl Conversation {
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

    pub(super) fn refresh_workspace_intent(&mut self, cx: &mut Context<Self>) {
        if self.is_remote() || self.workspace_deciding {
            return;
        }
        self.workspace_epoch += 1;
        let epoch = self.workspace_epoch;
        let store = self.store.clone();
        let id = self.summary.id;
        let task = cx
            .background_executor()
            .spawn(async move { workspace::load(&*locked(&store)?, id, None) });
        cx.spawn(async move |this, cx| {
            if let Ok(intent) = task.await {
                let _ = this.update(cx, |this, cx| {
                    if this.workspace_epoch == epoch {
                        this.workspace_intent = intent;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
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
        self.workspace_epoch += 1;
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
                    }
                    Err(e) => {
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
        let intent = self.workspace_intent.as_ref()?;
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
            "authorized" => tr("Move authorized. Execution stays here until handoff."),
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
                .child(div().text_color(content(0.7)).child(target))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .children(actions.into_iter().map(|(id, label, choice)| {
                            tool_pill(id, label).child(label).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.decide_workspace(choice, cx)
                                }),
                            )
                        })),
                )
                .into_any_element(),
        )
    }
}
