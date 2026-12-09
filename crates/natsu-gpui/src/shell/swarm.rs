//! The native Swarm host: the shell receives the plan card's commands and
//! drives `natsu_core::swarm`'s engine with real native sessions. Until the
//! engine is wired in, commands that need it report that it is unavailable.
use super::*;
use crate::conversation::composer_features::SwarmEvent;
use crate::swarm::SwarmCommand;

impl Shell {
    pub(super) fn observe_swarm(
        &mut self,
        view: &Entity<Conversation>,
        lead: i64,
        cx: &mut Context<Self>,
    ) {
        self.observations
            .push(cx.subscribe(view, move |this, _, event: &SwarmEvent, cx| {
                this.swarm_command(lead, event.0.clone(), cx)
            }));
    }

    fn swarm_command(&mut self, lead: i64, command: SwarmCommand, cx: &mut Context<Self>) {
        let result = match command {
            SwarmCommand::OpenPreferences => {
                cx.spawn(async move |this, cx| {
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.open_settings(crate::settings::Section::Providers, window, cx)
                    });
                })
                .detach();
                Ok(())
            }
            SwarmCommand::OpenMembers { run } => self.open_swarm_members(lead, &run, cx),
            _ => Err(tr("The Swarm engine is not available in this build yet.").to_owned()),
        };
        self.settle_swarm(lead, result, cx);
    }

    /// Open each member's conversation, as View members does on the desktop.
    fn open_swarm_members(
        &mut self,
        lead: i64,
        run: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let card = self
            .sessions
            .get(&lead)
            .and_then(|view| view.read(cx).swarm_card.clone())
            .ok_or_else(|| tr("This swarm is no longer open.").to_owned())?;
        let members: Vec<String> = card
            .read(cx)
            .run
            .as_ref()
            .filter(|current| current.id == run)
            .map(|current| {
                current
                    .members
                    .iter()
                    .map(|member| member.session_id.clone())
                    .collect()
            })
            .unwrap_or_default();
        let ids: Vec<i64> = {
            let store = locked(&self.store)?;
            members
                .iter()
                .filter_map(|id| store.resolve_session_id(id).ok())
                .collect()
        };
        cx.spawn(async move |this, cx| {
            let _ = this.update_in(cx, |this, window, cx| {
                for id in ids {
                    this.open(id, window, cx);
                }
            });
        })
        .detach();
        Ok(())
    }

    fn settle_swarm(&mut self, lead: i64, result: Result<(), String>, cx: &mut Context<Self>) {
        if let Some(card) = self
            .sessions
            .get(&lead)
            .and_then(|view| view.read(cx).swarm_card.clone())
        {
            card.update(cx, |card, cx| card.settle(result, cx));
        }
    }
}
