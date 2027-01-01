//! The database or remote host that owns execution also owns read progress.
//! Merely selecting a tab, polling the sidebar or loading history never writes it.
use super::*;
use crate::{conversation::ReplyChanged, transcript::ReplyDisplayed};
use natsu_core::mobile::Request;
use serde_json::json;

impl Shell {
    pub(super) fn observe_reply_reads(
        &mut self,
        id: i64,
        view: &Entity<Conversation>,
        cx: &mut Context<Self>,
    ) {
        let transcript = view.read(cx).transcript.clone();
        if let Some(reply) = self.unread_replies.get(&id) {
            transcript.update(cx, |t, cx| t.await_visible_reply(Some(reply.clone()), cx));
        }
        self.observations
            .push(cx.subscribe(view, move |this, _, ReplyChanged(reply), cx| {
                this.set_unread_reply(id, reply.clone(), cx);
            }));
        self.observations.push(cx.subscribe(
            &transcript,
            move |this, _, ReplyDisplayed(reply), cx| {
                if this.unread_replies.get(&id) == Some(reply) {
                    this.mark_reply_read(id, reply.clone(), None, cx);
                }
            },
        ));
    }

    pub(super) fn set_unread_reply(
        &mut self,
        id: i64,
        reply: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.unread_replies.get(&id) == reply.as_ref() {
            return;
        }
        if let Some(value) = &reply {
            self.unread_replies.insert(id, value.clone());
            self.unseen_finished.entry(id).or_insert(Outcome::Done);
        } else {
            self.unread_replies.remove(&id);
            if self.unseen_finished.get(&id) == Some(&Outcome::Done) {
                self.unseen_finished.remove(&id);
            }
        }
        if let Some(view) = self.sessions.get(&id) {
            view.read(cx)
                .transcript
                .clone()
                .update(cx, |t, cx| t.await_visible_reply(reply, cx));
            self.refresh_session_mark(id, cx);
        }
        self.invalidate_chrome(cx);
        cx.notify();
    }

    pub(super) fn mark_reply_read(
        &mut self,
        id: i64,
        reply: String,
        request: Option<Request>,
        cx: &mut Context<Self>,
    ) {
        let store = self.store.clone();
        let remote = self
            .session_summaries
            .get(&id)
            .is_some_and(|s| s.cwd.starts_with("remote://"));
        let client = self.remote.clone();
        let expected = reply.clone();
        let work = cx.background_executor().spawn(async move {
            if !remote {
                return locked(&store)?.mark_reply_read(id, &expected);
            }
            let binding = locked(&store)?
                .remote_session(id)?
                .ok_or("Missing remote conversation")?;
            let machine = binding.machine(&client)?;
            let session = binding
                .session_id
                .as_deref()
                .ok_or("Missing remote session identity")?;
            let answer = client.request(&machine.id, "sessions.markRead", json!({
                "projectId": binding.project.project_id, "sessionId": session, "replyId": expected
            }))?;
            answer["changed"]
                .as_bool()
                .ok_or_else(|| "Invalid read acknowledgement".to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let desktop = request.is_none();
            if let Some(request) = request {
                request.reply(result.clone().map(|changed| json!({"changed":changed})));
            }
            if result.is_err() && desktop {
                // Keep the badge while disconnected. The next attempt still
                // requires the matching text in the foreground, at the tail.
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(5))
                    .await;
            }
            let _ = this.update(cx, |this, cx| {
                if this.unread_replies.get(&id) != Some(&reply) {
                    return;
                }
                if result.is_ok() {
                    this.set_unread_reply(id, None, cx);
                    this.publish_mobile_catalog(cx);
                } else if desktop && let Some(view) = this.sessions.get(&id) {
                    view.read(cx)
                        .transcript
                        .clone()
                        .update(cx, |t, cx| t.await_visible_reply(Some(reply), cx));
                }
            });
        })
        .detach();
    }
}
