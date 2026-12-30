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

/// Per-lead state for the shared Swarm member split pane.
#[derive(Default, Clone, Debug)]
pub(super) struct MemberInspector {
    /// Member currently occupying this lead's shared split pane, if still there.
    pub(super) pane_member: Option<i64>,
    /// Keep the last member associated with this lead even outside the split.
    pub(super) last_member: Option<i64>,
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
    /// Shared split pane state per Swarm lead.
    inspectors: HashMap<i64, MemberInspector>,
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
        self.swarm
            .inspectors
            .retain(|lead, _| self.session_summaries.contains_key(lead));
        for inspector in self.swarm.inspectors.values_mut() {
            if inspector
                .pane_member
                .is_some_and(|member| !self.session_summaries.contains_key(&member))
            {
                inspector.pane_member = None;
            }
            if inspector
                .last_member
                .is_some_and(|member| !self.session_summaries.contains_key(&member))
            {
                inspector.last_member = None;
            }
        }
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
            SwarmCommand::OpenMember { run, session_id } => {
                cx.spawn(async move |this, cx| {
                    let _ = this.update_in(cx, |this, window, cx| {
                        if let Some(member) = this.board_member(lead, &run, &session_id, cx) {
                            this.open_swarm_member(lead, member, window, cx);
                        }
                    });
                })
                .detach();
                return;
            }
            SwarmCommand::OpenLead { lead_id } => {
                cx.spawn(async move |this, cx| {
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.open_swarm_lead(&lead_id, window, cx);
                    });
                })
                .detach();
                return;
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
                    view.update(cx, |view, cx| {
                        view.stop_if_busy(natsu_core::agent::StopReason::Swarm, cx)
                    });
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

    /// The Swarm lead that owns `member`, if `member` belongs to a Swarm
    /// (never an Orchestrator worker or ordinary chat).
    pub(super) fn swarm_lead_for_member(&self, member: i64) -> Option<i64> {
        if let Some((&lead, _)) = self.orchestration_summaries.iter().find(|(_, summary)| {
            summary.swarm
                && summary
                    .tasks
                    .iter()
                    .any(|task| task.session == Some(member))
        }) {
            return Some(lead);
        }
        if let Some(&lead) = self.orchestration_workers.get(&member) {
            match self.orchestration_summaries.get(&lead) {
                Some(summary) if summary.swarm => return Some(lead),
                Some(_) => return None,
                None if self.swarm.ids.contains_key(&member) => return Some(lead),
                None => {}
            }
        }
        self.swarm.inspectors.iter().find_map(|(&lead, inspector)| {
            (inspector.pane_member == Some(member) || inspector.last_member == Some(member))
                .then_some(lead)
        })
    }

    /// Available members of `lead`'s Swarm, in run order, excluding the lead itself.
    pub(super) fn swarm_team_members(&self, lead: i64, cx: &App) -> Vec<(i64, String)> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let push =
            |out: &mut Vec<(i64, String)>, seen: &mut HashSet<i64>, id: i64, name: String| {
                if id != lead
                    && self.session_summaries.contains_key(&id)
                    && !self.deleting.contains(&id)
                    && seen.insert(id)
                {
                    let label = if name.trim().is_empty() {
                        self.session_metadata(id, cx).display_title()
                    } else {
                        name
                    };
                    out.push((id, label));
                }
            };
        if let Some(card) = self
            .sessions
            .get(&lead)
            .and_then(|view| view.read(cx).swarm_card.clone())
            && let Some(current) = card.read(cx).run.as_ref()
        {
            let store = locked(&self.store).ok();
            for entry in &current.members {
                if entry.session_id == current.lead_id || entry.name == natsu_core::swarm::LEAD {
                    continue;
                }
                let handle = self
                    .swarm
                    .handles
                    .get(&entry.session_id)
                    .copied()
                    .or_else(|| {
                        store
                            .as_ref()
                            .and_then(|s| s.team_session(&entry.session_id))
                    });
                if let Some(handle) = handle {
                    push(&mut out, &mut seen, handle, entry.name.clone());
                }
            }
            if !out.is_empty() {
                return out;
            }
        }
        if let Some(summary) = self
            .orchestration_summaries
            .get(&lead)
            .filter(|summary| summary.swarm)
        {
            for task in &summary.tasks {
                if let Some(id) = task.session {
                    push(&mut out, &mut seen, id, task.title.clone());
                }
            }
        }
        out
    }

    /// Forget a member as the shared split pane when it is closed or moved
    /// manually by the user.
    pub(super) fn swarm_clear_pane_member(&mut self, id: i64) {
        for inspector in self.swarm.inspectors.values_mut() {
            if inspector.pane_member == Some(id) {
                inspector.pane_member = None;
            }
        }
    }

    /// Open or focus a Swarm's lead session from a checkout conflict notice.
    pub(super) fn open_swarm_lead(
        &mut self,
        lead_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let handle = self
            .swarm
            .handles
            .get(lead_id)
            .copied()
            .or_else(|| {
                cx.try_global::<SwarmGlobal>().and_then(|global| {
                    global
                        .shared
                        .lock()
                        .ok()?
                        .ids
                        .iter()
                        .find_map(|(&h, id)| (id == lead_id).then_some(h))
                })
            })
            .or_else(|| locked(&self.store).ok()?.team_session(lead_id));
        if let Some(handle) = handle {
            self.open(handle, window, cx);
        }
    }

    /// Open a Swarm member beside its lead in the lead's tab by default.
    /// If the member is already open in any pane or tab, focus its existing
    /// view without moving it.
    pub(super) fn open_swarm_member(
        &mut self,
        lead: i64,
        member: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if member == lead
            || !self.session_summaries.contains_key(&member)
            || self.deleting.contains(&member)
        {
            return;
        }
        self.orchestration_workers.entry(member).or_insert(lead);
        self.swarm.inspectors.entry(lead).or_default().last_member = Some(member);
        // Check existing placement first so user-arranged panes or tabs stay put.
        if self.is_detached(member) || self.workspace.tab_of(member).is_some() {
            self.navigation_revision += 1;
            self.activate_session(member, window, cx);
            self.invalidate_chrome(cx);
            return;
        }
        if self.workspace.tab_of(lead).is_none() {
            if !self.session_summaries.contains_key(&lead) || self.deleting.contains(&lead) {
                self.open(member, window, cx);
                return;
            }
            self.activate_session(lead, window, cx);
        }
        let Some(lead_tab) = self.workspace.tab_of(lead) else {
            return;
        };
        if let Some(lead_view) = self.sessions.get(&lead).cloned() {
            lead_view.update(cx, |view, cx| view.load(cx));
        }
        let Some(_) = self.ensure_session(member, cx) else {
            return;
        };
        let reuse = self
            .swarm
            .inspectors
            .get(&lead)
            .and_then(|inspector| inspector.pane_member)
            .filter(|&prev| {
                prev != member
                    && prev != lead
                    && self.workspace.tab_of(prev) == Some(lead_tab)
                    && self.workspace.layout(lead_tab).is_split()
            });
        let animate = self.workspace.active_tab() == Some(lead_tab);
        let before = animate.then(|| self.active_leaves());
        if let Some(prev) = reuse {
            self.workspace.swap_session(prev, member);
            self.workspace.active = Some(member);
        } else {
            self.workspace.place(member, lead, Edge::Right);
            if let Some(before) = before {
                self.begin_pane_motion(before, cx);
            }
        }
        let inspector = self.swarm.inspectors.entry(lead).or_default();
        inspector.pane_member = Some(member);
        inspector.last_member = Some(member);
        self.navigation_revision += 1;
        self.activate_session(member, window, cx);
        self.fit_sidebar(cx);
        self.invalidate_chrome(cx);
    }

    /// Switch the shared Swarm member pane from `current` to `target`, reusing
    /// the pane unless `target` already has its own open pane or tab.
    pub(super) fn switch_swarm_member(
        &mut self,
        lead: i64,
        current: i64,
        target: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if target == lead
            || !self.session_summaries.contains_key(&target)
            || self.deleting.contains(&target)
        {
            return;
        }
        self.orchestration_workers.entry(target).or_insert(lead);
        self.swarm.inspectors.entry(lead).or_default().last_member = Some(target);
        if target == current || self.is_detached(target) || self.workspace.tab_of(target).is_some()
        {
            self.navigation_revision += 1;
            self.activate_session(target, window, cx);
            self.invalidate_chrome(cx);
            return;
        }
        if self.workspace.tab_of(current).is_some() {
            if self.ensure_session(target, cx).is_none() {
                return;
            }
            self.workspace.swap_session(current, target);
            self.workspace.active = Some(target);
            if self.workspace.tab_of(target) == self.workspace.tab_of(lead) {
                self.swarm.inspectors.entry(lead).or_default().pane_member = Some(target);
            }
            self.navigation_revision += 1;
            self.activate_session(target, window, cx);
            self.invalidate_chrome(cx);
            return;
        }
        self.open_swarm_member(lead, target, window, cx);
    }

    /// Explicit opt-out: open a Swarm member in its own top-level tab,
    /// detaching it if it is currently shown in a split pane.
    pub(super) fn open_swarm_member_in_tab(
        &mut self,
        member: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.session_summaries.contains_key(&member) || self.deleting.contains(&member) {
            return;
        }
        if let Some(lead) = self.swarm_lead_for_member(member) {
            let inspector = self.swarm.inspectors.entry(lead).or_default();
            inspector.last_member = Some(member);
            if inspector.pane_member == Some(member) {
                inspector.pane_member = None;
            }
        }
        if self
            .workspace
            .tab_of(member)
            .is_some_and(|tab| self.workspace.layout(tab).is_split())
        {
            self.workspace.detach(member, self.workspace.tabs.len());
            self.pane_motion = None;
            self.fit_sidebar(cx);
        }
        self.navigation_revision += 1;
        self.activate_session(member, window, cx);
        self.invalidate_chrome(cx);
    }

    /// Menu entries for the split pane's Swarm member picker.
    pub(super) fn swarm_members_menu_items(
        &self,
        lead: i64,
        current: i64,
        cx: &App,
    ) -> Vec<MenuItem> {
        let mut items: Vec<MenuItem> = self
            .swarm_team_members(lead, cx)
            .into_iter()
            .map(|(id, name)| {
                let (needs_approval, working) = self
                    .sessions
                    .get(&id)
                    .map(|view| {
                        let view = view.read(cx);
                        (view.needs_approval(), view.responding())
                    })
                    .unwrap_or((false, false));
                let mut action = MenuAction::new(id.to_string(), name).checked(id == current);
                if needs_approval {
                    action = action.badge(tr("Need approval"));
                } else if working {
                    action = action.badge(tr("Working"));
                }
                action.into()
            })
            .collect();
        items.push(MenuItem::Separator);
        items.push(
            MenuAction::new("open-in-tab", tr("Open in tab"))
                .icon("external-link")
                .into(),
        );
        items
    }

    /// A delayed click must never open a different member or a replacement run.
    fn board_member(&self, lead: i64, run: &str, session_id: &str, cx: &App) -> Option<i64> {
        let card = self.sessions.get(&lead)?.read(cx).swarm_card.as_ref()?;
        let current = card.read(cx).run.as_ref()?;
        if current.id != run
            || !current.members.iter().any(|entry| {
                entry.session_id == session_id && entry.name != natsu_core::swarm::LEAD
            })
        {
            return None;
        }
        self.swarm
            .handles
            .get(session_id)
            .copied()
            .or_else(|| locked(&self.store).ok()?.team_session(session_id))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::swarm::SwarmCard;
    use gpui::TestAppContext;
    use natsu_core::swarm::{
        MemberState, ProposalStatus, SwarmIsolation, SwarmMember, SwarmProposal, SwarmRun,
        SwarmStatus, Workspace as SwarmWorkspace,
    };

    fn make_member(
        shell: &mut Shell,
        lead: i64,
        engine_id: &str,
        name: &str,
        cx: &mut Context<Shell>,
    ) -> i64 {
        let project = shell.workspace.project.clone();
        let (mut summary, _) = locked(&shell.store)
            .unwrap()
            .create_team_session(engine_id, "codex", &project)
            .unwrap();
        summary.title = name.into();
        let _ = locked(&shell.store).unwrap().title(summary.id, name);
        let id = summary.id;
        shell.swarm_ui(
            UiCommand::Member {
                lead: Some(lead),
                id: engine_id.into(),
                summary,
                settings: Box::new(natsu_core::agent::Settings::default()),
                created: true,
            },
            cx,
        );
        shell.sessions[&id].update(cx, |s, _| {
            s.summary.has_messages = true;
        });
        id
    }

    fn install_swarm_run(
        shell: &mut Shell,
        lead: i64,
        members: &[(&str, &str, i64)],
        cx: &mut Context<Shell>,
    ) {
        let lead_persisted = locked(&shell.store)
            .unwrap()
            .persisted_session_id(lead)
            .unwrap();
        shell.register_swarm_session(lead, &lead_persisted);
        let project = shell.workspace.project.clone();
        let run = SwarmRun {
            version: 1,
            id: "run-1".into(),
            lead_id: lead_persisted.clone(),
            title: "Test Swarm".into(),
            goal: "Verify split member inspection".into(),
            status: SwarmStatus::Active,
            isolation: Some(SwarmIsolation::Worktree),
            workspace: SwarmWorkspace::identity(&project, &project, None),
            members: members
                .iter()
                .map(|(engine_id, name, _)| SwarmMember {
                    name: (*name).into(),
                    session_id: (*engine_id).into(),
                    harness: "codex".into(),
                    model: "gpt".into(),
                    state: MemberState::Idle,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let proposal = SwarmProposal {
            lead_id: lead_persisted.clone(),
            title: "Test Swarm".into(),
            status: ProposalStatus::Approved,
            ..Default::default()
        };
        let card = cx.new(|cx| {
            let mut card = SwarmCard::new("run-1".into(), proposal, cx);
            card.set_run(Some(run.clone()), cx);
            card
        });
        shell.sessions[&lead].update(cx, |view, cx| view.install_swarm_card(card, cx));
        let mut handles = vec![(lead_persisted, lead)];
        for (engine_id, _, handle) in members {
            handles.push(((*engine_id).into(), *handle));
        }
        shell.swarm_changed(run, handles, cx);
    }

    #[gpui::test]
    fn detached_member_stays_in_its_window_when_inspected_or_selected(cx: &mut TestAppContext) {
        let (main, lead, _) = crate::shell::tests::window(cx);
        main.update(cx, |shell, window, cx| {
            shell.open(lead, window, cx);
            let first = make_member(shell, lead, "m-1", "parser", cx);
            let second = make_member(shell, lead, "m-2", "ui", cx);
            install_swarm_run(
                shell,
                lead,
                &[("m-1", "parser", first), ("m-2", "ui", second)],
                cx,
            );
            shell.open_swarm_member(lead, first, window, cx);
            shell.detach_chat(first, window, cx);
            assert_eq!(shell.swarm.inspectors[&lead].pane_member, None);
            shell.open_swarm_member(lead, first, window, cx);
            assert!(shell.is_detached(first));
            assert!(shell.workspace.tab_of(first).is_none());
            shell.open_swarm_member(lead, second, window, cx);
            shell.switch_swarm_member(lead, second, first, window, cx);
            assert!(shell.is_detached(first));
            assert!(shell.workspace.tab_of(first).is_none());
            assert_eq!(shell.workspace.layout(lead).leaf_ids(), vec![lead, second]);
        })
        .unwrap();
        cx.run_until_parked();
    }

    #[gpui::test]
    fn see_details_opens_swarm_member_beside_lead_and_preserves_unrelated_splits(
        cx: &mut TestAppContext,
    ) {
        let (window, lead, unrelated) = crate::shell::tests::window(cx);
        window
            .update(cx, |shell, window, cx| {
                // Start with a single tab holding the lead.
                shell.workspace.close(unrelated);
                shell.open(lead, window, cx);
                assert_eq!(shell.workspace.tabs, vec![lead]);
                assert_eq!(shell.workspace.active, Some(lead));

                let m1 = make_member(shell, lead, "m-1", "parser", cx);
                let m2 = make_member(shell, lead, "m-2", "ui", cx);
                install_swarm_run(shell, lead, &[("m-1", "parser", m1), ("m-2", "ui", m2)], cx);
                // Starting / updating a Swarm does not open member conversations automatically.
                assert_eq!(shell.workspace.tabs, vec![lead]);
                assert_eq!(shell.workspace.layout(lead).leaf_ids(), vec![lead]);

                // See details opens m1 to the right of lead without adding a top-level tab.
                shell.open_swarm_member(lead, m1, window, cx);
                assert_eq!(shell.workspace.tabs, vec![lead]);
                assert_eq!(shell.workspace.layout(lead).leaf_ids(), vec![lead, m1]);
                assert_eq!(shell.workspace.active, Some(m1));

                // Reopening the same member focuses it without changing the layout or tabs.
                shell.focus_pane(lead, window, cx);
                assert_eq!(shell.workspace.active, Some(lead));
                shell.open_swarm_member(lead, m1, window, cx);
                assert_eq!(shell.workspace.tabs, vec![lead]);
                assert_eq!(shell.workspace.layout(lead).leaf_ids(), vec![lead, m1]);
                assert_eq!(shell.workspace.active, Some(m1));

                // Closing the member split returns focus to the lead.
                shell.close_pane(m1, window, cx);
                assert_eq!(shell.workspace.tabs, vec![lead]);
                assert_eq!(shell.workspace.layout(lead).leaf_ids(), vec![lead]);
                assert_eq!(shell.workspace.active, Some(lead));

                // With an unrelated split already open and focused (with an unsent draft),
                // inspecting a member anchors beside the lead and preserves the unrelated pane.
                shell.workspace.place(unrelated, lead, Edge::Right);
                shell.activate_session(unrelated, window, cx);
                shell.sessions[&unrelated].update(cx, |view, cx| {
                    view.input
                        .update(cx, |input, cx| input.set_text("keep my draft".into(), cx));
                });
                assert_eq!(shell.workspace.active, Some(unrelated));

                shell.open_swarm_member(lead, m2, window, cx);
                assert_eq!(shell.workspace.tabs, vec![lead]);
                assert_eq!(
                    shell.workspace.layout(lead).leaf_ids(),
                    vec![lead, m2, unrelated]
                );
                assert_eq!(shell.workspace.active, Some(m2));
                assert_eq!(
                    shell.sessions[&unrelated]
                        .read(cx)
                        .input
                        .read(cx)
                        .content
                        .to_string(),
                    "keep my draft"
                );

                // Closing m2 returns focus to lead while leaving unrelated untouched.
                shell.close_pane(m2, window, cx);
                assert_eq!(
                    shell.workspace.layout(lead).leaf_ids(),
                    vec![lead, unrelated]
                );
                assert_eq!(shell.workspace.active, Some(lead));
                assert_eq!(
                    shell.sessions[&unrelated]
                        .read(cx)
                        .input
                        .read(cx)
                        .content
                        .to_string(),
                    "keep my draft"
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn board_member_reuses_one_pane_preserves_running_state_and_supports_open_in_tab(
        cx: &mut TestAppContext,
    ) {
        let (window, lead, ordinary) = crate::shell::tests::window(cx);
        let (m1, m2, m3) = window
            .update(cx, |shell, window, cx| {
                shell.workspace.close(ordinary);
                shell.open(lead, window, cx);
                shell.sessions[&ordinary].update(cx, |s, _| s.summary.has_messages = true);
                let m1 = make_member(shell, lead, "m-1", "core", cx);
                let m2 = make_member(shell, lead, "m-2", "ui", cx);
                let m3 = make_member(shell, lead, "m-3", "docs", cx);
                install_swarm_run(
                    shell,
                    lead,
                    &[("m-1", "core", m1), ("m-2", "ui", m2), ("m-3", "docs", m3)],
                    cx,
                );
                assert_eq!(shell.board_member(lead, "old-run", "m-1", cx), None);
                assert_eq!(shell.board_member(lead, "run-1", "unknown", cx), None);
                // The clicked member opens in the shared split pane.
                shell.swarm_command(
                    lead,
                    SwarmCommand::OpenMember {
                        run: "run-1".into(),
                        session_id: "m-1".into(),
                    },
                    cx,
                );
                (m1, m2, m3)
            })
            .unwrap();
        cx.run_until_parked();

        window
            .update(cx, |shell, window, cx| {
                assert_eq!(shell.workspace.tabs, vec![lead]);
                assert_eq!(shell.workspace.layout(lead).leaf_ids(), vec![lead, m1]);
                assert_eq!(shell.workspace.active, Some(m1));

                // Give m1 a running turn, a pending approval, and unsent input.
                shell.sessions[&m1].update(cx, |view, cx| {
                    view.busy = true;
                    view.push_test_approval("req-m1", "Run cargo test?", cx);
                    view.input
                        .update(cx, |input, cx| input.set_text("unsent m1 input".into(), cx));
                });

                // Picker lists all three members plus Open in tab.
                let items = shell.swarm_members_menu_items(lead, m1, cx);
                let action_ids: Vec<String> = items
                    .iter()
                    .filter_map(|item| match item {
                        MenuItem::Action(action) => Some(action.id.to_string()),
                        _ => None,
                    })
                    .collect();
                assert_eq!(
                    action_ids,
                    vec![
                        m1.to_string(),
                        m2.to_string(),
                        m3.to_string(),
                        "open-in-tab".to_owned()
                    ]
                );

                // Switching through m2 -> m3 -> m1 reuses the same pane without new tabs.
                shell.run_menu(
                    MenuTarget::SwarmMembers { lead, current: m1 },
                    &m2.to_string(),
                    None,
                    window,
                    cx,
                );
                assert_eq!(shell.workspace.tabs, vec![lead]);
                assert_eq!(shell.workspace.layout(lead).leaf_ids(), vec![lead, m2]);
                assert_eq!(shell.workspace.active, Some(m2));

                shell.run_menu(
                    MenuTarget::SwarmMembers { lead, current: m2 },
                    &m3.to_string(),
                    None,
                    window,
                    cx,
                );
                assert_eq!(shell.workspace.tabs, vec![lead]);
                assert_eq!(shell.workspace.layout(lead).leaf_ids(), vec![lead, m3]);
                assert_eq!(shell.workspace.active, Some(m3));

                // Returning to m1 preserves its running turn, approval, and unsent draft.
                shell.run_menu(
                    MenuTarget::SwarmMembers { lead, current: m3 },
                    &m1.to_string(),
                    None,
                    window,
                    cx,
                );
                assert_eq!(shell.workspace.layout(lead).leaf_ids(), vec![lead, m1]);
                let view = shell.sessions[&m1].read(cx);
                assert!(view.busy && view.responding());
                assert!(view.needs_approval());
                assert_eq!(view.input.read(cx).content.to_string(), "unsent m1 input");

                // Clicking another row swaps the shared pane rather than adding a third pane.
                shell.swarm_command(
                    lead,
                    SwarmCommand::OpenMember {
                        run: "run-1".into(),
                        session_id: "m-3".into(),
                    },
                    cx,
                );
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, window, cx| {
                assert_eq!(shell.workspace.layout(lead).leaf_ids(), vec![lead, m3]);
                assert_eq!(shell.workspace.active, Some(m3));
                // Neither the first nor the last inspected member should override a click.
                shell.close_pane(m3, window, cx);
                assert_eq!(shell.workspace.layout(lead).leaf_ids(), vec![lead]);
                assert_eq!(shell.workspace.active, Some(lead));
                shell.swarm_command(
                    lead,
                    SwarmCommand::OpenMember {
                        run: "run-1".into(),
                        session_id: "m-2".into(),
                    },
                    cx,
                );
            })
            .unwrap();
        cx.run_until_parked();

        window
            .update(cx, |shell, window, cx| {
                assert_eq!(shell.workspace.tabs, vec![lead]);
                assert_eq!(shell.workspace.layout(lead).leaf_ids(), vec![lead, m2]);
                assert_eq!(shell.workspace.active, Some(m2));

                // Explicit Open in tab detaches m2 to its own tab; reopening focuses that tab.
                shell.open_swarm_member_in_tab(m2, window, cx);
                assert_eq!(shell.workspace.tabs, vec![lead, m2]);
                assert_eq!(shell.workspace.layout(lead).leaf_ids(), vec![lead]);
                assert_eq!(shell.workspace.active, Some(m2));

                shell.open(lead, window, cx);
                assert_eq!(shell.workspace.active, Some(lead));
                shell.open_swarm_member(lead, m2, window, cx);
                assert_eq!(shell.workspace.tabs, vec![lead, m2]);
                assert_eq!(shell.workspace.layout(lead).leaf_ids(), vec![lead]);
                assert_eq!(shell.workspace.active, Some(m2));

                // Opening an ordinary chat still follows existing tab behavior.
                shell.open(ordinary, window, cx);
                assert_eq!(shell.workspace.tabs, vec![lead, m2, ordinary]);
                assert_eq!(shell.workspace.active, Some(ordinary));
            })
            .unwrap();
    }

    #[gpui::test]
    fn mono_exempt_from_swarm_refusal_and_ordinary_session_shows_details_and_opens_lead(
        cx: &mut TestAppContext,
    ) {
        let (window, lead, ordinary) = crate::shell::tests::window(cx);
        let shared = Arc::new(Mutex::new(crate::swarm::host::Shared::default()));
        let lead_persisted = window
            .update(cx, |shell, window, cx| {
                let lead_persisted = locked(&shell.store)
                    .unwrap()
                    .persisted_session_id(lead)
                    .unwrap();
                shell.register_swarm_session(lead, &lead_persisted);
                {
                    let mut guard = shared.lock().unwrap();
                    guard.ids.insert(lead, lead_persisted.clone());
                    guard.runs.push(SwarmRun {
                        version: 1,
                        id: "shared-run".into(),
                        lead_id: lead_persisted.clone(),
                        title: "Release Prep".into(),
                        goal: "Ship beta".into(),
                        status: SwarmStatus::Active,
                        isolation: Some(SwarmIsolation::Shared),
                        workspace: SwarmWorkspace::identity(
                            "/home/user/project",
                            "/home/user/project",
                            None,
                        ),
                        ..Default::default()
                    });
                }
                cx.set_global(SwarmGlobal {
                    shared: shared.clone(),
                    control: None,
                });

                // Ordinary project session in parent, same, and child folders is refused
                // with Swarm title, checkout directory, Plan switch, and OpenLead jump.
                shell.open(ordinary, window, cx);
                assert_eq!(shell.workspace.active, Some(ordinary));
                for path in ["/home/user", "/home/user/project", "/home/user/project/sub"] {
                    shell.sessions[&ordinary].update(cx, |view, cx| {
                        view.summary.cwd = path.into();
                        view.settings.mono = None;
                        view.settings.plan = false;
                        view.settings.access = natsu_core::agent::AccessMode::FullAccess;
                        let refusal = view
                            .swarm_send_notice(cx)
                            .expect("ordinary project session should be refused");
                        assert_eq!(refusal.title, "Release Prep");
                        assert_eq!(refusal.checkout_cwd, "/home/user/project");
                        assert_eq!(refusal.lead_id, lead_persisted);
                        assert!(refusal.can_switch_to_plan);
                        assert!(view.refuse_for_swarm(cx));
                        assert!(
                            view.status_text().contains("Release Prep"),
                            "{}",
                            view.status_text()
                        );
                        assert!(
                            view.status_text().contains("/home/user/project"),
                            "{}",
                            view.status_text()
                        );
                    });
                }

                // Mono session in home directory is exempt for both Active and Paused swarms.
                for status in [SwarmStatus::Active, SwarmStatus::Paused] {
                    shared.lock().unwrap().runs[0].status = status;
                    shell.sessions[&ordinary].update(cx, |view, cx| {
                        view.summary.cwd = "/home/user".into();
                        view.settings.mono = Some(natsu_core::agent::MonoContext {
                            mono: natsu_core::mono::Mono {
                                id: "mono-1".into(),
                                name: "Natsu".into(),
                                ..Default::default()
                            },
                            root: std::path::PathBuf::from("/home/user/.mono"),
                            executable: std::path::PathBuf::from("natsu"),
                        });
                        assert_eq!(view.swarm_send_notice(cx), None);
                        assert!(!view.refuse_for_swarm(cx));
                    });
                }

                // Emitting OpenLead from the ordinary conversation focuses the Swarm lead.
                shell.swarm_command(
                    ordinary,
                    SwarmCommand::OpenLead {
                        lead_id: lead_persisted.clone(),
                    },
                    cx,
                );
                lead_persisted
            })
            .unwrap();
        cx.run_until_parked();

        window
            .update(cx, |shell, _, _| {
                assert_eq!(shell.workspace.active, Some(lead));
                assert_eq!(shell.swarm.handles.get(&lead_persisted), Some(&lead));
            })
            .unwrap();
    }
}
