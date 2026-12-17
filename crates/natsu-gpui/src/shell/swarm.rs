//! The native Swarm host, UI side: the shell turns the plan card's commands
//! into engine jobs (`crate::swarm::host`), carries out what the engine asks
//! of real sessions (turns, stops, approvals, members' conversations) and
//! reports back how those sessions change.
use super::*;
use crate::conversation::composer_features::SwarmEvent;
use crate::swarm::{
    SwarmCommand,
    host::{Runtime, SwarmGlobal, UiCommand},
};
use natsu_core::swarm::{SessionInfo, SwarmEngine, TurnOutcome};

/// A card command, run on the engine thread for the lead's persisted ID.
type CardJob = Box<
    dyn FnOnce(&mut SwarmEngine, &mut crate::swarm::host::NativeHost, &str) -> Result<(), String>
        + Send,
>;

/// A turn the engine submitted, until its conversation settles.
struct Turn {
    id: String,
    started: bool,
}

/// A lead's or member's transcript, read for the files its edit and write
/// tools name while an engine turn runs, as the desktop feeds every harness
/// event to `swarm.observe`.
struct WriteWatch {
    transcript: gpui::EntityId,
    _subscription: gpui::Subscription,
    /// Tool rows already read this turn, by position and text hash.
    seen: HashMap<usize, u64>,
    /// Paths already handed to the engine this turn.
    reported: std::collections::HashSet<String>,
}

#[derive(Default)]
pub(super) struct State {
    runtime: Option<Runtime>,
    /// Handles of the leads and members the engine knows, by persisted ID.
    handles: HashMap<String, i64>,
    ids: HashMap<i64, String>,
    turns: HashMap<i64, Turn>,
    published: HashMap<i64, SessionInfo>,
    writes: HashMap<i64, WriteWatch>,
    /// What each run's notices last read (`host::notice_key`), by run ID.
    notices: HashMap<String, String>,
}

impl Shell {
    pub(super) fn init_swarm(&mut self, cx: &mut Context<Self>) {
        if cx.is_test() {
            return;
        }
        let (tx, rx) = async_channel::unbounded();
        let (runtime, bridge) = Runtime::start(self.store.clone(), tx);
        if let Err(error) = bridge {
            eprintln!("Swarm control: {error}");
        }
        cx.set_global(SwarmGlobal {
            shared: runtime.shared.clone(),
            control: runtime.control.clone(),
        });
        self.swarm.runtime = Some(runtime);
        cx.spawn(async move |this, cx| {
            while let Ok(command) = rx.recv().await {
                if this
                    .update(cx, |this, cx| this.swarm_ui(command, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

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

    fn register_swarm_session(&mut self, handle: i64, id: &str) {
        self.swarm.handles.insert(id.to_owned(), handle);
        self.swarm.ids.insert(handle, id.to_owned());
        if let Some(runtime) = &self.swarm.runtime
            && let Ok(mut shared) = runtime.shared.lock()
        {
            shared.ids.insert(handle, id.to_owned());
        }
    }

    /// A session's provider environment: the Mono app bridge's and, for a
    /// lead or member, its Swarm control grant or scratch directory.
    pub(super) fn session_environment(&self, id: i64) -> HashMap<String, String> {
        let mut environment = self
            .app_bridge
            .as_ref()
            .map(|bridge| bridge.environment(id))
            .unwrap_or_default();
        if let (Some(runtime), Some(persisted)) = (&self.swarm.runtime, self.swarm.ids.get(&id)) {
            environment.extend(runtime.environment(persisted));
        }
        environment
    }

    /// Hand the engine this session's state; true when it changed.
    fn publish_swarm_session(&mut self, id: i64, cx: &mut Context<Self>) -> bool {
        let (Some(runtime), Some(persisted)) = (&self.swarm.runtime, self.swarm.ids.get(&id))
        else {
            return false;
        };
        let pending_turn = self.swarm.turns.get(&id).is_some_and(|turn| !turn.started);
        let info = match self.sessions.get(&id) {
            Some(view) => view
                .read(cx)
                .swarm_session_info(persisted.clone(), pending_turn, cx),
            None => {
                let Some(summary) = self.session_summaries.get(&id) else {
                    return false;
                };
                SessionInfo {
                    id: persisted.clone(),
                    cwd: summary.cwd.clone(),
                    worktree_cwd: self.session_worktrees.get(&id).cloned().flatten(),
                    title: summary.title.clone(),
                    harness: summary.provider.clone(),
                    busy: pending_turn,
                    ..Default::default()
                }
            }
        };
        if self.swarm.published.get(&id) == Some(&info) {
            return false;
        }
        if let Ok(mut shared) = runtime.shared.lock() {
            shared.sessions.insert(info.id.clone(), info.clone());
        }
        self.swarm.published.insert(id, info);
        true
    }

    /// Publish every loaded conversation, for checks across sessions (a
    /// shared folder another session is writing in).
    fn publish_all_sessions(&mut self, cx: &mut Context<Self>) {
        let unknown: Vec<i64> = self
            .sessions
            .keys()
            .filter(|id| **id >= 0 && !self.swarm.ids.contains_key(id))
            .copied()
            .collect();
        let resolved: Vec<(i64, String)> = if unknown.is_empty() {
            Vec::new()
        } else {
            match locked(&self.store) {
                Ok(store) => unknown
                    .into_iter()
                    .filter_map(|id| Some((id, store.persisted_session_id(id).ok()?)))
                    .collect(),
                Err(_) => Vec::new(),
            }
        };
        for (id, persisted) in resolved {
            self.register_swarm_session(id, &persisted);
        }
        let ids: Vec<i64> = self.sessions.keys().copied().collect();
        for id in ids {
            self.publish_swarm_session(id, cx);
        }
    }

    /// A lead or member changed: report the end of an engine turn, or wake
    /// the engine when what it decides on (busy, queued, waiting) changed.
    pub(super) fn swarm_session_changed(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.swarm.runtime.is_none() || !self.swarm.ids.contains_key(&id) {
            return;
        }
        let mut ended = None;
        if let (Some(turn), Some(view)) = (self.swarm.turns.get_mut(&id), self.sessions.get(&id)) {
            let view = view.read(cx);
            if view.busy {
                turn.started = true;
            } else if turn.started && view.swarm_turn_settled() {
                ended = Some((turn.id.clone(), view.swarm_outcome(cx)));
            }
        }
        if ended.is_some() {
            // The last rows can name a write first: the engine hears of it
            // before the turn's end, so it stops the member at its boundary.
            self.swarm_scan_writes(id, cx);
            self.swarm.turns.remove(&id);
        }
        let changed = self.publish_swarm_session(id, cx);
        if let Some(runtime) = &self.swarm.runtime {
            if let Some((turn, outcome)) = ended {
                runtime.run(move |engine, host| engine.turn_ended(host, &turn, outcome));
            } else if changed {
                runtime.run(|engine, host| engine.sync(host));
            }
        }
    }

    /// Sessions deleted since the last check leave the engine as they left
    /// the store.
    pub(super) fn swarm_forget_deleted(&mut self) {
        let deleted: Vec<(i64, String)> = self
            .swarm
            .ids
            .iter()
            .filter(|(id, _)| !self.session_summaries.contains_key(id))
            .map(|(id, persisted)| (*id, persisted.clone()))
            .collect();
        for (id, persisted) in deleted {
            self.swarm.ids.remove(&id);
            self.swarm.handles.remove(&persisted);
            self.swarm.turns.remove(&id);
            self.swarm.published.remove(&id);
            self.swarm.writes.remove(&id);
            if let Some(runtime) = &self.swarm.runtime {
                if let Ok(mut shared) = runtime.shared.lock() {
                    shared.ids.remove(&id);
                }
                runtime.run(move |engine, host| host.forget(engine, &persisted));
            }
        }
        self.orchestration_workers.retain(|worker, lead| {
            self.session_summaries.contains_key(worker) && self.session_summaries.contains_key(lead)
        });
    }

    fn swarm_command(&mut self, lead: i64, command: SwarmCommand, cx: &mut Context<Self>) {
        let job: CardJob = match command {
            SwarmCommand::OpenPreferences => {
                cx.spawn(async move |this, cx| {
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.open_settings(crate::settings::Section::Providers, window, cx)
                    });
                })
                .detach();
                return self.settle_swarm(lead, Ok(()), cx);
            }
            SwarmCommand::OpenMembers { run } => {
                let result = self.open_swarm_members(lead, &run, cx);
                return self.settle_swarm(lead, result, cx);
            }
            SwarmCommand::Retry => return,
            SwarmCommand::Hydrate => Box::new(|engine, host, id| engine.hydrate(host, id)),
            SwarmCommand::Start(proposal) => {
                let Some(block) = self
                    .sessions
                    .get(&lead)
                    .and_then(|view| view.read(cx).swarm_card.clone())
                    .map(|card| card.read(cx).block_id.clone())
                else {
                    return;
                };
                self.publish_all_sessions(cx);
                Box::new(move |engine, host, id| {
                    engine.hydrate(host, id)?;
                    engine.start(host, id, &block, &proposal)
                })
            }
            SwarmCommand::Act { run, action, input } => {
                Box::new(move |engine, host, _| engine.act(host, &run, &action, &input).map(|_| ()))
            }
            SwarmCommand::Post { run, to, text } => {
                Box::new(move |engine, host, _| engine.post(host, &run, &to, &text))
            }
            SwarmCommand::Reopen { run, to, text } => {
                self.publish_all_sessions(cx);
                Box::new(move |engine, host, _| engine.reopen(host, &run, &to, &text))
            }
            SwarmCommand::Extend { run, turns } => {
                Box::new(move |engine, host, _| engine.extend(host, &run, i64::from(turns)))
            }
            SwarmCommand::Resume { run } => {
                self.publish_all_sessions(cx);
                Box::new(move |engine, host, _| engine.resume(host, &run))
            }
            SwarmCommand::Stop { run } => Box::new(move |engine, host, _| {
                engine.stop(host, &run);
                Ok(())
            }),
        };
        if self.swarm.runtime.is_none() {
            return self.settle_swarm(
                lead,
                Err(tr("The Swarm engine is not available in this build yet.").to_owned()),
                cx,
            );
        }
        let persisted = match self.swarm.ids.get(&lead) {
            Some(id) => id.clone(),
            None => match locked(&self.store).and_then(|store| store.persisted_session_id(lead)) {
                Ok(id) => id,
                Err(error) => return self.settle_swarm(lead, Err(error), cx),
            },
        };
        self.register_swarm_session(lead, &persisted);
        self.publish_swarm_session(lead, cx);
        if let Some(runtime) = &self.swarm.runtime {
            runtime.run(move |engine, host| {
                let result = job(engine, host, &persisted);
                host.settle(lead, result);
            });
        }
    }

    /// What the engine thread asks of the UI.
    pub(super) fn swarm_ui(&mut self, command: UiCommand, cx: &mut Context<Self>) {
        match command {
            UiCommand::Member {
                lead,
                id,
                summary,
                settings,
                created,
            } => {
                let handle = summary.id;
                // Record team membership before adding the session to `order` so
                // Working and the sidebar never briefly list a member as standalone
                // before the next team summary arrives.
                if let Some(lead) = lead.filter(|&lead| lead != handle) {
                    self.orchestration_workers.insert(handle, lead);
                }
                self.register_swarm_session(handle, &id);
                self.session_worktrees
                    .insert(handle, settings.worktree_cwd.clone());
                match self.sessions.get(&handle).cloned() {
                    Some(view) if !created => {
                        view.update(cx, |view, cx| view.install_transfer(*settings, None, cx));
                    }
                    Some(_) => {}
                    None => {
                        if self.session_summaries.contains_key(&handle) {
                            self.ensure_session(handle, cx);
                        } else {
                            self.add(summary, cx);
                        }
                    }
                }
                self.swarm_environment(handle, cx);
                self.publish_swarm_session(handle, cx);
                self.invalidate_chrome(cx);
            }
            UiCommand::Submit { id, turn, text } => self.swarm_submit(&id, turn, text, cx),
            UiCommand::Stop(id) => {
                if let Some(view) = self.swarm_view(&id, cx) {
                    view.update(cx, |view, cx| view.stop_if_busy(cx));
                }
            }
            UiCommand::Steer { id, text } => {
                if let Some(view) = self.swarm_view(&id, cx) {
                    view.update(cx, |view, cx| view.swarm_steer(text, cx));
                }
            }
            UiCommand::Approval { id, request, allow } => {
                if let Some(view) = self.swarm_view(&id, cx) {
                    view.update(cx, |view, cx| view.swarm_respond(request, allow, cx));
                }
            }
            UiCommand::Answer { id, request, reply } => {
                if let Some(view) = self.swarm_view(&id, cx) {
                    view.update(cx, |view, cx| view.swarm_answer(request, reply, cx));
                }
            }
            UiCommand::Changed { run, handles } => self.swarm_changed(*run, handles, cx),
            UiCommand::Environment(id) => {
                if let Some(handle) = self.swarm.handles.get(&id).copied() {
                    self.swarm_environment(handle, cx);
                }
            }
            UiCommand::Detached(detached) => {
                for (summary, settings) in detached {
                    self.session_summaries.insert(summary.id, summary.clone());
                    self.session_worktrees
                        .insert(summary.id, settings.worktree_cwd.clone());
                    if let Some(view) = self.sessions.get(&summary.id) {
                        view.update(cx, |view, cx| view.worktree_deleted(summary, settings, cx));
                    }
                }
                self.invalidate_chrome(cx);
            }
            UiCommand::Settled { lead, result } => self.settle_swarm(lead, result, cx),
        }
    }

    /// A lead's or member's conversation, created if it is not open.
    fn swarm_view(&mut self, id: &str, cx: &mut Context<Self>) -> Option<Entity<Conversation>> {
        let handle = match self.swarm.handles.get(id) {
            Some(handle) => *handle,
            None => {
                let handle = locked(&self.store).ok()?.team_session(id)?;
                self.register_swarm_session(handle, id);
                handle
            }
        };
        self.ensure_session(handle, cx)
    }

    fn swarm_environment(&mut self, handle: i64, cx: &mut Context<Self>) {
        let environment = self.session_environment(handle);
        if let Some(view) = self.sessions.get(&handle) {
            view.update(cx, |view, _| view.set_app_environment(environment));
        }
    }

    /// Start an engine turn as an internal message; its end is reported
    /// once the conversation settles.
    fn swarm_submit(&mut self, id: &str, turn: String, text: String, cx: &mut Context<Self>) {
        let refuse = |this: &Self, turn: String, error: &str| {
            if let Some(runtime) = &this.swarm.runtime {
                let outcome = TurnOutcome::failed(error);
                runtime.run(move |engine, host| engine.turn_ended(host, &turn, outcome));
            }
        };
        let Some(view) = self.swarm_view(id, cx) else {
            return refuse(
                self,
                turn,
                "This agent's conversation is no longer available.",
            );
        };
        let handle = view.read(cx).summary.id;
        if !view.read(cx).swarm_turn_settled() {
            self.publish_swarm_session(handle, cx);
            return refuse(self, turn, "The agent is already running a turn.");
        }
        self.swarm_environment(handle, cx);
        view.update(cx, |view, cx| view.send_coordinator_report(text, cx));
        let started = view.read(cx).busy;
        self.swarm.turns.insert(handle, Turn { id: turn, started });
        self.watch_swarm_writes(handle, &view, cx);
        self.publish_swarm_session(handle, cx);
    }

    /// Read this conversation's transcript for writes while its engine turn
    /// runs. A new turn starts with nothing read.
    fn watch_swarm_writes(
        &mut self,
        handle: i64,
        view: &Entity<Conversation>,
        cx: &mut Context<Self>,
    ) {
        let transcript = view.read(cx).transcript.clone();
        let id = transcript.entity_id();
        if let Some(watch) = self
            .swarm
            .writes
            .get_mut(&handle)
            .filter(|watch| watch.transcript == id)
        {
            watch.seen.clear();
            watch.reported.clear();
            return;
        }
        let subscription = cx.observe(&transcript, move |this, _, cx| {
            if this
                .sessions
                .get(&handle)
                .is_some_and(|view| view.read(cx).busy)
            {
                this.swarm_scan_writes(handle, cx);
            }
            // Context use, approvals and the turn's end show here first.
            this.swarm_session_changed(handle, cx);
        });
        self.swarm.writes.insert(
            handle,
            WriteWatch {
                transcript: id,
                _subscription: subscription,
                seen: HashMap::new(),
                reported: Default::default(),
            },
        );
    }

    /// Hand the engine the paths this engine turn's tools wrote since the
    /// last look; it stops a member that wrote outside its boundary.
    fn swarm_scan_writes(&mut self, handle: i64, cx: &mut Context<Self>) {
        let Some(turn) = self.swarm.turns.get(&handle) else {
            return;
        };
        let (Some(runtime), Some(persisted), Some(view), Some(watch)) = (
            &self.swarm.runtime,
            self.swarm.ids.get(&handle),
            self.sessions.get(&handle),
            self.swarm.writes.get_mut(&handle),
        ) else {
            return;
        };
        let view = view.read(cx);
        // Until the turn's prompt is in, the last turn's rows are the newest.
        if !turn.started && !view.busy {
            return;
        }
        let paths: Vec<String> = view
            .swarm_turn_writes(&mut watch.seen, cx)
            .into_iter()
            .filter(|path| watch.reported.insert(path.clone()))
            .collect();
        if paths.is_empty() {
            return;
        }
        let persisted = persisted.clone();
        runtime.run(move |engine, host| engine.observe_write(host, &persisted, &paths));
    }

    /// The card and the lead's sidebar rail follow the run.
    fn swarm_changed(
        &mut self,
        run: natsu_core::swarm::SwarmRun,
        handles: Vec<(String, i64)>,
        cx: &mut Context<Self>,
    ) {
        for (id, handle) in &handles {
            if self.session_summaries.contains_key(handle) {
                self.register_swarm_session(*handle, id);
            }
        }
        let handles: HashMap<String, i64> = handles.into_iter().collect();
        self.swarm_refresh_notices(&run, &handles, cx);
        let Some(lead) = handles.get(&run.lead_id).copied() else {
            return;
        };
        for entry in &run.members {
            if entry.session_id != run.lead_id
                && entry.name != natsu_core::swarm::LEAD
                && let Some(&member) = handles.get(&entry.session_id)
                && member != lead
            {
                self.orchestration_workers.insert(member, lead);
            }
        }
        let summary = crate::swarm::host::summary(&run, &handles);
        if self.orchestration_summaries.get(&lead) != Some(&summary) {
            self.orchestration_summaries.insert(lead, summary);
            self.invalidate_chrome(cx);
        }
        let Some(view) = self.sessions.get(&lead).cloned() else {
            return;
        };
        let Some(card) = view.read(cx).swarm_card.clone() else {
            return;
        };
        let (mine, starting) = {
            let card = card.read(cx);
            (
                card.block_id == run.id || card.run.as_ref().is_some_and(|own| own.id == run.id),
                card.proposal.status == natsu_core::swarm::ProposalStatus::Starting,
            )
        };
        if !mine {
            return;
        }
        card.update(cx, |card, cx| {
            if starting {
                let mut proposal = card.proposal.clone();
                proposal.status = natsu_core::swarm::ProposalStatus::Approved;
                card.set_proposal(proposal, cx);
            }
            card.set_run(Some(run), cx);
        });
        if starting {
            view.update(cx, |view, cx| view.save_swarm_card(cx));
        }
    }

    /// Other tabs' pre-send notices follow the run: when what they read of
    /// it changed (it started, paused, stopped or finished, a member moved
    /// or retired), the open conversations of its lead and members and those
    /// on a checkout it holds render again.
    fn swarm_refresh_notices(
        &mut self,
        run: &natsu_core::swarm::SwarmRun,
        handles: &HashMap<String, i64>,
        cx: &mut Context<Self>,
    ) {
        let key = crate::swarm::host::notice_key(run);
        if self.swarm.notices.get(&run.id) == Some(&key) {
            return;
        }
        self.swarm.notices.insert(run.id.clone(), key);
        let affected: Vec<Entity<Conversation>> = self
            .sessions
            .iter()
            .filter(|(id, view)| {
                handles.values().any(|handle| handle == *id)
                    || crate::swarm::host::run_holds_checkout(run, view.read(cx).swarm_checkout())
            })
            .map(|(_, view)| view.clone())
            .collect();
        for view in affected {
            view.update(cx, |_, cx| cx.notify());
        }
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
                .filter_map(|id| store.team_session(id))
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
