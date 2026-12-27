//! Read-only notification snapshots and request-specific approval actions.

use super::*;
use crate::notifications::approvals::{InputKind, PendingInput};
use natsu_core::i18n::tr;

/// More than the notice has room for, so a longer request is cut here.
const NOTICE_REQUEST: usize = 1024;

impl Conversation {
    pub(crate) fn notification_was_cancelled(&self) -> bool {
        self.notification_cancelled
    }
    pub(crate) fn pending_notification_inputs(&self, cx: &gpui::App) -> Vec<PendingInput> {
        self.approvals
            .iter()
            .map(|approval| {
                let (request, complete) = mobile::shown_request(approval, NOTICE_REQUEST);
                PendingInput {
                    request_id: approval.id.clone(),
                    kind: InputKind::Approval,
                    label: approval.title.clone(),
                    heading: approvals::heading(&approval.title),
                    request: request.to_owned(),
                    can_allow: complete && approval.allow_once,
                }
            })
            .chain(self.questions.iter().map(|(card, _)| {
                let question = card.read(cx);
                PendingInput {
                    request_id: question.id().to_owned(),
                    kind: InputKind::Question,
                    label: question.notification_label().to_owned(),
                    heading: question.notification_label().to_owned(),
                    request: String::new(),
                    can_allow: false,
                }
            }))
            .collect()
    }

    /// The host also checks the active tab and pane before suppressing a notice.
    pub(crate) fn composer_focused(&self, window: &Window, cx: &gpui::App) -> bool {
        self.input.focus_handle(cx).is_focused(window)
    }

    pub(crate) fn notification_reply_body(&self, cx: &gpui::App) -> String {
        self.transcript.read(cx).notification_reply_body()
    }

    pub(crate) fn notification_turn_failed(&self, cx: &gpui::App) -> bool {
        self.transcript.read(cx).turn_failed()
    }

    /// Resolve the exact approval represented by the card, even if a newer
    /// request arrived or an older one was resolved while the card was visible.
    /// Questions must open their answer form; they cannot be approved generically.
    pub(crate) fn decide_notification_request(
        &mut self,
        request_id: &str,
        decision: Decision,
        cx: &mut Context<Self>,
    ) -> bool {
        self.decide_request(request_id, decision, None, cx)
    }

    /// As above, by a paired phone when `device` names one.
    pub(super) fn decide_request(
        &mut self,
        request_id: &str,
        decision: Decision,
        device: Option<&str>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(index) = self
            .approvals
            .iter()
            .position(|approval| approval.id == request_id)
        else {
            return false;
        };
        if !matches!(
            decision,
            Decision::Allow | Decision::Session | Decision::Deny
        ) || (matches!(decision, Decision::Session) && !self.approvals[index].can_remember)
        {
            return false;
        }
        let allowed = !matches!(decision, Decision::Deny);
        let Some(controls) = &self.controls else {
            self.status = tr("The provider is no longer waiting for this approval").into();
            cx.notify();
            return false;
        };
        if controls
            .send(Control {
                id: request_id.to_owned(),
                decision,
            })
            .is_err()
        {
            self.status = tr("The provider is no longer waiting for this approval").into();
            cx.notify();
            return false;
        }
        self.approvals.remove(index);
        self.approval_instances.decided(request_id, allowed, device);
        self.status = if !self.approvals.is_empty() {
            tr("Waiting for approval")
        } else if !self.questions.is_empty() {
            tr("Waiting for your answer")
        } else {
            tr("Working…")
        }
        .into();
        // Request-level observers need an update even if another request remains.
        cx.emit(SessionChanged);
        cx.notify();
        true
    }
}
