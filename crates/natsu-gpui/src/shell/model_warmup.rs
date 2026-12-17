// Starts issue 91's model warm-up from the shell, which knows the active
// session. See `crate::model_warmup` for the policy.
use super::*;
use crate::model_warmup::{self, Interest, Tier};

impl Shell {
    /// After the first frame presents: never on the launch path.
    pub(super) fn schedule_model_warmup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shell = cx.weak_entity();
        window.on_next_frame(move |_, cx| {
            let _ = shell.update(cx, |this, cx| {
                if let Some(interest) = this.model_warmup_interest(cx) {
                    model_warmup::start(interest, cx);
                }
            });
        });
    }
    /// The active local session and the picker preferences. A remote session
    /// or project lists its host's models, so nothing local is warmed for it.
    fn model_warmup_interest(&self, cx: &App) -> Option<Interest> {
        let active = self
            .workspace
            .active
            .and_then(|id| self.sessions.get(&id))
            .map(|view| view.read(cx));
        let (active, project) = match active {
            Some(view) if natsu_core::remote::parse_remote_path(&view.summary.cwd).is_some() => {
                return None;
            }
            Some(view) => (
                Some((
                    Kind::from_id(&view.summary.provider),
                    view.settings.account.clone(),
                )),
                view.summary.cwd.clone(),
            ),
            // No session yet: the open project's accounts and hidden providers.
            None if natsu_core::remote::parse_remote_path(&self.workspace.project).is_some() => {
                return None;
            }
            None => (None, self.workspace.project.clone()),
        };
        Some(Interest::from_preferences(active, project, cx))
    }
    /// A sign-in invalidated an account's catalog; if the active local
    /// session uses it, fetch it again in the background.
    pub(super) fn rewarm_session_model(&self, kind: Kind, id: &str, cx: &mut App) {
        let Some(Interest {
            active: Some((active, profile)),
            ..
        }) = self.model_warmup_interest(cx)
        else {
            return;
        };
        if active == kind && profile.id == id {
            model_warmup::enqueue(vec![(kind, profile)], Tier::Startup, cx);
        }
    }
}
