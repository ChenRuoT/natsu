//! The swarm engine, ported from the desktop's `engine.ts`: it starts member
//! turns, turns their replies into posts, wakes the lead, enforces write
//! boundaries and carries out the lead's control actions.
//!
//! The desktop engine is asynchronous; this one is a synchronous state
//! machine the app drives. Every method takes the [`SwarmHost`] for that
//! call, runs to completion and returns. Host methods may block (a merge, a
//! new worktree), but a turn never does: [`SwarmHost::submit`] only starts
//! it, and the app reports its end later with [`SwarmEngine::turn_ended`].
//!
//! A host must never call back into the engine from inside a host method;
//! queue the event and deliver it once the engine call has returned. Call
//! [`SwarmEngine::sync`] when a session's state changes (a lead turn ended,
//! a member asks for approval), so the lead is woken when it has news.
use super::host::{PendingInput, PendingKind, QuestionReply, SwarmHost};
use super::paths::{
    checkouts_overlap, orchestration_path_key, paths_outside_scopes, project_relative_scope,
    same_checkout, scope_contains, scopes_overlap, shell_note, shell_path,
};
use super::plan::{validate_model_settings, validate_swarm_members, SwarmProposal};
use super::rules::{
    add_post, board_markdown, busy, lead_runtime, lead_wake, lead_wake_text, live, member,
    member_mut, member_turn, meter, next_turns, read_only, remaining_turns, reply_post,
    shared_folder, valid_handle, wakes, wanted, LeadControl, LeadEvent, TurnContext, LEAD,
    MAX_MEMBERS, MAX_POST, USER,
};
use super::types::{
    MemberState, MemberTurn, Receipt, StopKind, SwarmIsolation, SwarmMember, SwarmRun, SwarmStatus,
    TurnOutcome, TurnStatus, Workspace,
};
use super::{js, ProposalStatus};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

/// Keep the most recent receipts so long multi-round swarms never hit a hard cap.
pub const MAX_RECEIPTS: usize = 500;
/// Minimum remaining turn budget guaranteed when continuing a finished or
/// stopped swarm.
pub const REOPEN_TURNS: u32 = 20;

/// Each action's input fields; unknown fields fail loudly instead of
/// silently changing an action.
const FIELDS: [(&str, &[&str]); 11] = [
    ("board", &["after"]),
    ("post", &["to", "text", "quiet"]),
    (
        "add",
        &[
            "name",
            "role",
            "brief",
            "harness",
            "model",
            "modelSettings",
            "files",
            "watches",
            "wake",
        ],
    ),
    ("scope", &["member", "files"]),
    ("merge", &["member", "force"]),
    ("steer", &["member", "text"]),
    ("stop", &["member"]),
    ("retire", &["member"]),
    ("respond", &["member", "requestId", "decision"]),
    ("answer", &["member", "requestId", "answers", "skip"]),
    ("finish", &[]),
];

/// The lead's control actions, in the order `help` lists them.
pub const SWARM_ACTIONS: [&str; 11] = [
    "board", "post", "add", "scope", "merge", "steer", "stop", "retire", "respond", "answer",
    "finish",
];

fn resume_note(reason: &str) -> String {
    format!(
        "Your previous turn was interrupted ({reason}). Your conversation and checkout are as you left them; continue from there."
    )
}

fn text(value: &Value, label: &str, max: usize) -> Result<String, String> {
    let Some(raw) = value.as_str().filter(|raw| !raw.trim().is_empty()) else {
        return Err(format!("Invalid {label}: provide a non-empty string"));
    };
    if js::len(raw) > max {
        return Err(format!("Invalid {label}: keep it under {max} characters"));
    }
    Ok(raw.trim().to_owned())
}

fn strings(value: &Value, label: &str, max: usize) -> Result<Vec<String>, String> {
    let Some(items) = value.as_array() else {
        return Err(format!("Invalid {label}: provide an array of strings"));
    };
    if items.len() > max {
        return Err(format!("Invalid {label}: at most {max} entries"));
    }
    let mut out: Vec<String> = Vec::new();
    for item in items {
        let item = text(item, label, 512)?;
        if !out.contains(&item) {
            out.push(item);
        }
    }
    Ok(out)
}

/// `value ?? []` for list inputs.
fn strings_or_empty(value: &Value, label: &str, max: usize) -> Result<Vec<String>, String> {
    if value.is_null() {
        Ok(Vec::new())
    } else {
        strings(value, label, max)
    }
}

fn check_fields(action: &str, input: &Map<String, Value>) -> Result<(), String> {
    let Some((_, allowed)) = FIELDS.iter().find(|(name, _)| *name == action) else {
        return Err(format!(
            "Unknown action \"{action}\". Use one of: {}.",
            SWARM_ACTIONS.join(", ")
        ));
    };
    let unknown: Vec<&str> = input
        .keys()
        .map(String::as_str)
        .filter(|key| !allowed.contains(key))
        .collect();
    if unknown.is_empty() {
        return Ok(());
    }
    let accepts = if allowed.is_empty() {
        format!("{action} takes no input.")
    } else {
        format!("{action} accepts: {}.", allowed.join(", "))
    };
    Err(format!(
        "Unknown {action} field{}: {}. {accepts}",
        if unknown.len() > 1 { "s" } else { "" },
        unknown.join(", ")
    ))
}

fn question_answers(value: &Value, questions: Option<&Value>) -> Result<QuestionReply, String> {
    let Some(entries) = value.as_object() else {
        return Err(
            r#"answers must be an object of questionId -> [optionId], or pass {"skip":true}"#
                .into(),
        );
    };
    let questions: &[Value] = questions
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let id_of = |entry: &Value| entry["id"].as_str().unwrap_or_default().to_owned();
    let mut answers = Vec::new();
    for (id, chosen) in entries {
        let Some(question) = questions.iter().find(|entry| entry["id"] == id.as_str()) else {
            let ids: Vec<String> = questions.iter().map(id_of).collect();
            return Err(format!(
                "Unknown question \"{id}\". Ask for: {}.",
                if ids.is_empty() {
                    "none".to_owned()
                } else {
                    ids.join(", ")
                }
            ));
        };
        let options: Vec<String> = question["options"]
            .as_array()
            .map(|options| options.iter().map(id_of).collect())
            .unwrap_or_default();
        let ids = strings(chosen, &format!("answers.{id}"), 16)?;
        let unknown: Vec<&str> = ids
            .iter()
            .map(String::as_str)
            .filter(|option| !options.iter().any(|entry| entry == option))
            .collect();
        if !unknown.is_empty() {
            return Err(format!(
                "Unknown option for \"{id}\": {}. Choose from: {}.",
                unknown.join(", "),
                options.join(", ")
            ));
        }
        answers.push((id.clone(), ids));
    }
    if answers.is_empty() {
        return Err(r#"Answer at least one question, or pass {"skip":true}"#.into());
    }
    Ok(QuestionReply::Answered(answers))
}

/// A copy of `run` with one member changed.
fn with_member(run: &SwarmRun, name: &str, change: impl FnOnce(&mut SwarmMember)) -> SwarmRun {
    let mut next = run.clone();
    if let Some(found) = member_mut(&mut next, name) {
        change(found);
    }
    next
}

/// Running members stop; the swarm waits for the user to resume it.
fn interrupted(run: &SwarmRun, reason: &str, at: i64) -> SwarmRun {
    let mut next = run.clone();
    if run.status == SwarmStatus::Active {
        next.status = SwarmStatus::Paused;
        next.error = Some(reason.to_owned());
    }
    for entry in &mut next.members {
        match entry.state {
            MemberState::Running | MemberState::Stopping => {
                entry.state = MemberState::Stopped;
                entry.stopped_by = Some(StopKind::Interrupt);
                entry.stopped_at = Some(at);
                entry.note = Some(reason.to_owned());
                entry.retry = Some(resume_note(reason));
                entry.seen = entry
                    .seen
                    .max(entry.turn.as_ref().map_or(0, |turn| turn.through));
                entry.turn = None;
            }
            MemberState::Merging => entry.state = MemberState::Idle,
            _ => {}
        }
    }
    next
}

fn inactive(run: &SwarmRun) -> String {
    if run.status == SwarmStatus::Paused {
        format!(
            "This swarm is paused: {}. board still works. Tell the user and ask them to resume it in Natsu.",
            run.error.as_deref().unwrap_or("it was interrupted")
        )
    } else {
        format!(
            "This swarm is {}. board still works; other actions do not.",
            run.status.as_str()
        )
    }
}

fn names(members: &[&SwarmMember]) -> String {
    members
        .iter()
        .map(|entry| entry.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// A lead wake in flight, and what to restore if it fails so resuming
/// delivers it again.
#[derive(Clone, Debug)]
struct LeadTurn {
    run: String,
    lead_seen: u32,
    announced: Vec<String>,
}

/// What a lead or user action did; `Value` is the JSON the client prints.
pub type ActionResult = Result<Value, String>;

#[derive(Default)]
pub struct SwarmEngine {
    /// Runs in memory, the most recently changed last.
    runs: Vec<SwarmRun>,
    loaded: HashSet<String>,
    starting: HashSet<String>,
    /// The last board file written per run, so unchanged boards are skipped.
    boards: HashMap<String, String>,
    lead_turns: HashMap<String, LeadTurn>,
}

impl SwarmEngine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Every run in memory.
    pub fn runs(&self) -> &[SwarmRun] {
        &self.runs
    }

    pub fn run(&self, id: &str) -> Option<&SwarmRun> {
        self.runs.iter().find(|run| run.id == id)
    }

    /// The lead's swarm that is active or paused.
    pub fn for_lead(&self, lead_id: &str) -> Option<&SwarmRun> {
        self.runs.iter().find(|run| {
            run.lead_id == lead_id
                && matches!(run.status, SwarmStatus::Active | SwarmStatus::Paused)
        })
    }

    /// The live swarm a session leads or belongs to.
    pub fn for_session(&self, id: &str) -> Option<&SwarmRun> {
        self.runs.iter().find(|run| {
            (matches!(run.status, SwarmStatus::Active | SwarmStatus::Paused)
                || run.members.iter().any(busy))
                && (run.lead_id == id
                    || run
                        .members
                        .iter()
                        .any(|entry| entry.session_id == id && live(entry)))
        })
    }

    /// The swarm member running in a session, with its run.
    pub fn member_of(&self, session_id: &str) -> Option<(&SwarmRun, &SwarmMember)> {
        self.runs.iter().rev().find_map(|run| {
            run.members
                .iter()
                .find(|entry| entry.session_id == session_id && live(entry))
                .map(|entry| (run, entry))
        })
    }

    fn replace(&mut self, host: &mut dyn SwarmHost, run: SwarmRun) {
        self.runs.retain(|entry| entry.id != run.id);
        host.changed(&run);
        self.runs.push(run);
    }

    /// Update memory now, then persist. A failed save pauses the swarm.
    fn commit(&mut self, host: &mut dyn SwarmHost, run: SwarmRun) -> Result<(), String> {
        let id = run.id.clone();
        self.replace(host, run);
        let saved = host.save(self.run(&id).expect("just replaced"));
        match saved {
            Ok(()) => {
                self.write_board(host, &id);
                Ok(())
            }
            Err(error) => {
                if let Some(current) = self
                    .run(&id)
                    .filter(|run| run.status == SwarmStatus::Active)
                {
                    let reason = format!("Could not save the swarm: {error}");
                    let running: Vec<String> = current
                        .members
                        .iter()
                        .filter(|entry| {
                            matches!(entry.state, MemberState::Running | MemberState::Stopping)
                        })
                        .map(|entry| entry.session_id.clone())
                        .collect();
                    let paused = interrupted(current, &reason, host.now());
                    self.replace(host, paused);
                    for session in running {
                        host.stop(&session);
                    }
                }
                Err(error)
            }
        }
    }

    fn write_board(&mut self, host: &mut dyn SwarmHost, id: &str) {
        let Some(run) = self.run(id) else { return };
        let signature = format!(
            "{}|{}",
            run.posts.len(),
            run.members
                .iter()
                .map(|entry| format!(
                    "{}:{}:{}:{}",
                    entry.name,
                    entry.state.as_str(),
                    entry.files.join(";"),
                    entry
                        .workspace
                        .as_ref()
                        .map_or("", |workspace| workspace.checkout_cwd.as_str())
                ))
                .collect::<Vec<_>>()
                .join(",")
        );
        if self.boards.get(id) == Some(&signature) {
            return;
        }
        let markdown = board_markdown(run);
        match host.write_board(id, &markdown) {
            Ok(_) => {
                self.boards.insert(id.to_owned(), signature);
            }
            Err(error) => eprintln!("Could not write the swarm board: {error}"),
        }
    }

    /// For the planning prompt; `start` detects it again.
    pub fn isolation(&self, host: &dyn SwarmHost, cwd: &str) -> SwarmIsolation {
        host.isolation(cwd)
    }

    /// Load a lead's saved runs once. A run that was active when Natsu
    /// stopped is paused, its members' turns stopped.
    pub fn hydrate(&mut self, host: &mut dyn SwarmHost, lead_id: &str) -> Result<(), String> {
        if !self.loaded.insert(lead_id.to_owned()) {
            return Ok(());
        }
        let saved = match host.list(lead_id) {
            Ok(saved) => saved,
            Err(error) => {
                self.loaded.remove(lead_id);
                return Err(error);
            }
        };
        for saved in saved {
            if self.run(&saved.id).is_some() {
                continue;
            }
            if saved.status != SwarmStatus::Active && !saved.members.iter().any(busy) {
                self.replace(host, saved);
                continue;
            }
            for entry in saved.members.iter().filter(|entry| busy(entry)) {
                host.stop(&entry.session_id);
            }
            host.disable_control(lead_id);
            let paused = interrupted(
                &saved,
                "Natsu stopped while the swarm was active.",
                host.now(),
            );
            if let Err(error) = self.commit(host, paused) {
                self.loaded.remove(lead_id);
                return Err(error);
            }
        }
        Ok(())
    }

    /// Start an approved plan. `block_id` is the plan card's ID and becomes
    /// the run's.
    pub fn start(
        &mut self,
        host: &mut dyn SwarmHost,
        lead_id: &str,
        block_id: &str,
        proposal: &SwarmProposal,
    ) -> Result<(), String> {
        if !self.starting.insert(lead_id.to_owned()) {
            return Err("The swarm is already starting".into());
        }
        let result = self.begin(host, lead_id, block_id, proposal);
        self.starting.remove(lead_id);
        result?;
        self.after(host);
        Ok(())
    }

    fn begin(
        &mut self,
        host: &mut dyn SwarmHost,
        lead_id: &str,
        block_id: &str,
        proposal: &SwarmProposal,
    ) -> Result<(), String> {
        if proposal.status != ProposalStatus::Ready {
            return Err("Review a finished plan before starting".into());
        }
        let lead = host
            .session(lead_id)
            .ok_or("The lead session is unavailable")?;
        if lead.busy {
            return Err("Wait for the lead's current turn to finish".into());
        }
        let checkout = lead.checkout().to_owned();
        if !same_checkout(&lead.cwd, &proposal.cwd)
            || !same_checkout(&checkout, proposal.checkout())
        {
            return Err("Return to the plan's checkout before starting".into());
        }
        if self.for_lead(lead_id).is_some() {
            return Err("Stop the current swarm before starting another".into());
        }
        if self.run(block_id).is_some() {
            return Err("This plan has already run".into());
        }
        let limits = proposal.limits.validate()?;
        // Detected again here: the folder may have changed since planning.
        let isolation = host.isolation(&checkout);
        if isolation == SwarmIsolation::Shared {
            check_shared_blocker(host, lead_id, &checkout, "starting")?;
        }
        let choices: Vec<_> = proposal
            .choices
            .iter()
            .filter(|choice| host.available(&choice.harness, &choice.model))
            .cloned()
            .collect();
        let planned = validate_swarm_members(
            &serde_json::to_value(&proposal.members).map_err(|error| error.to_string())?,
            &choices,
            Some(&checkout),
        )?;
        let mut members = Vec::with_capacity(planned.len());
        for entry in &planned {
            members.push(SwarmMember {
                name: entry.name.clone(),
                session_id: host.new_id(),
                role: entry.role.clone(),
                harness: entry.harness.clone(),
                model: entry.model.clone(),
                model_settings: entry.model_settings.clone(),
                files: entry.files.clone(),
                scopes: if entry.files.is_empty() {
                    Vec::new()
                } else {
                    host.scopes(&checkout, &entry.files)?
                },
                watches: entry.watches.clone(),
                state: MemberState::Idle,
                ..Default::default()
            });
        }
        // The plan compared scopes as written; resolved ones (symlinks, case
        // on a case-insensitive disk) can still meet, as `add` and `scope`
        // check.
        for (index, entry) in members.iter().enumerate() {
            let other = members[index + 1..].iter().find(|next| {
                !entry.scopes.is_empty()
                    && !next.scopes.is_empty()
                    && scopes_overlap(&entry.scopes, &next.scopes)
            });
            if let Some(other) = other {
                return Err(format!(
                    "{} and {} would both write {}. Each file has one owner.",
                    entry.name,
                    other.name,
                    other.files.join(", ")
                ));
            }
        }
        let cli = host.enable_control_with_label(
            lead_id,
            &checkout,
            isolation == SwarmIsolation::Shared,
            Some(&proposal.title),
        )?;
        let result = (|| {
            // The lead's next process starts with its control grant.
            host.stop(lead_id);
            self.clear_lead_turns(block_id);
            let now = host.now();
            let mut run = SwarmRun {
                version: 1,
                id: block_id.to_owned(),
                lead_id: lead_id.to_owned(),
                title: proposal.title.clone(),
                goal: proposal.request.clone(),
                workspace: Workspace::identity(&lead.cwd, &checkout, lead.branch.as_deref()),
                isolation: Some(isolation),
                status: SwarmStatus::Active,
                limits,
                choices,
                preferences: proposal.preferences.clone(),
                members,
                started_at: now,
                cli,
                epoch: host.new_id(),
                ..Default::default()
            };
            for entry in &planned {
                add_post(
                    &mut run,
                    LEAD,
                    std::slice::from_ref(&entry.name),
                    &entry.brief,
                    !entry.wake,
                    now,
                )?;
            }
            run.lead_seen = run.posts.len() as u32;
            run.board_file = Some(host.write_board(&run.id, &board_markdown(&run))?);
            self.commit(host, run)
        })();
        if result.is_err() {
            host.disable_control(lead_id);
        }
        result
    }

    /// Start turns, then wake leads: what every action ends with.
    fn after(&mut self, host: &mut dyn SwarmHost) {
        self.pump(host);
        self.sync(host);
    }

    /// Start the turns the rules allow now.
    fn pump(&mut self, host: &mut dyn SwarmHost) {
        loop {
            let mut launched = false;
            let ids: Vec<String> = self.runs.iter().map(|run| run.id.clone()).collect();
            for id in ids {
                let Some(run) = self
                    .run(&id)
                    .filter(|run| run.status == SwarmStatus::Active)
                else {
                    continue;
                };
                let starts: Vec<(String, u32)> = next_turns(run)
                    .into_iter()
                    .map(|entry| (entry.name.clone(), entry.seen))
                    .collect();
                if starts.is_empty() {
                    continue;
                }
                if host.session(&run.lead_id).is_none() {
                    self.stop_run(host, &id);
                    continue;
                }
                let now = host.now();
                // `through` is what the turn has been given; launch raises it
                // when the prompt is actually submitted.
                let turns: Vec<(String, MemberTurn)> = starts
                    .into_iter()
                    .map(|(name, seen)| {
                        (
                            name,
                            MemberTurn {
                                id: host.new_id(),
                                through: seen,
                                started_at: now,
                            },
                        )
                    })
                    .collect();
                let mut next = run.clone();
                next.turns += turns.len() as u32;
                for (name, turn) in &turns {
                    if let Some(entry) = member_mut(&mut next, name) {
                        entry.state = MemberState::Running;
                        entry.turn = Some(turn.clone());
                        entry.stopped_by = None;
                        entry.stopped_at = None;
                        entry.note = None;
                    }
                }
                if let Err(error) = self.commit(host, next) {
                    eprintln!("Swarm dispatch failed: {error}");
                    continue;
                }
                launched = true;
                for (name, turn) in turns {
                    self.launch(host, &id, &name, &turn.id);
                }
            }
            if !launched {
                break;
            }
        }
    }

    /// The member's turn, if it is still the one in flight.
    fn current(&self, run_id: &str, name: &str, turn_id: &str) -> Option<(SwarmRun, SwarmMember)> {
        let run = self.run(run_id)?;
        let found = member(run, name)?;
        (run.status == SwarmStatus::Active
            && found.state == MemberState::Running
            && found.turn.as_ref().is_some_and(|turn| turn.id == turn_id))
        .then(|| (run.clone(), found.clone()))
    }

    fn launch(&mut self, host: &mut dyn SwarmHost, run_id: &str, name: &str, turn_id: &str) {
        if let Err(error) = self.try_launch(host, run_id, name, turn_id) {
            self.settle(host, run_id, name, turn_id, TurnOutcome::failed(error));
        }
    }

    fn try_launch(
        &mut self,
        host: &mut dyn SwarmHost,
        run_id: &str,
        name: &str,
        turn_id: &str,
    ) -> Result<(), String> {
        let Some((run, found)) = self.current(run_id, name, turn_id) else {
            return Ok(());
        };
        if !host.available(&found.harness, &found.model) {
            return Err(format!(
                "{}/{} is no longer available.",
                found.harness, found.model
            ));
        }
        let prepared = host.prepare(&run, &found)?;
        let write_scopes = if read_only(&found) {
            Vec::new()
        } else {
            host.scopes(&prepared.workspace.checkout_cwd, &found.files)?
        };
        // Deliver everything on the board right now, and record exactly that.
        let through = run.posts.len() as u32;
        let mut ready = with_member(&run, name, |entry| {
            entry.workspace = Some(prepared.workspace.clone());
            entry.scratch_dir = prepared.scratch_dir.clone();
            entry.write_scopes = Some(write_scopes);
            if let Some(turn) = &mut entry.turn {
                turn.through = through;
            }
        });
        let prompt = member_turn(
            &ready,
            member(&ready, name).expect("member exists"),
            &TurnContext {
                now: host.now(),
                checkout: (!read_only(&found)).then_some(prepared.workspace.checkout_cwd.as_str()),
                scratch_dir: prepared.scratch_dir.as_deref(),
            },
        );
        if let Some(entry) = member_mut(&mut ready, name) {
            entry.retry = None;
        }
        self.commit(host, ready)?;
        let submitted = host.submit(&found.session_id, turn_id, &prompt);
        if submitted.is_err() {
            // Nothing reached the member: keep its unread posts and retry
            // text for the next turn instead of marking them delivered.
            if let Ok(run) = self.latest(run_id) {
                let restored = with_member(&run, name, |entry| {
                    entry.retry = found.retry.clone();
                    if let (Some(turn), Some(before)) = (&mut entry.turn, &found.turn) {
                        turn.through = before.through;
                    }
                });
                let _ = self.commit(host, restored);
            }
        }
        submitted
    }

    /// Files a writer changed in its own checkout outside its write scope.
    /// Tool events only report structured edits; this sees shell writes too.
    /// `Err`: the checkout could not be checked (no baseline, a moved HEAD),
    /// which stops the member as a boundary would.
    fn stray_changes(
        &self,
        host: &mut dyn SwarmHost,
        run: &SwarmRun,
        found: &SwarmMember,
    ) -> Result<Vec<String>, String> {
        if read_only(found) || shared_folder(run) {
            return Ok(Vec::new());
        }
        let Some(workspace) = found
            .workspace
            .as_ref()
            .filter(|workspace| workspace.kind == "worktree")
        else {
            return Ok(Vec::new());
        };
        let scopes = match &found.write_scopes {
            Some(scopes) => scopes.clone(),
            // A writer's turn always records its scopes; without them, check
            // against the files it owns in its own checkout.
            None => host.scopes(&workspace.checkout_cwd, &found.files)?,
        };
        let changed = host.changes(run, found)?;
        let host: &dyn SwarmHost = host;
        let scopes = &scopes;
        let outside = paths_outside_scopes(&changed, scopes, |path| host.resolve_path(path));
        let root = format!("{}/", orchestration_path_key(&workspace.checkout_cwd));
        Ok(outside
            .into_iter()
            .map(|path| {
                let key = orchestration_path_key(&path);
                if !key.starts_with(&root) {
                    return path;
                }
                let keep = key.chars().count() - root.chars().count();
                let skip = path.chars().count().saturating_sub(keep);
                path.chars().skip(skip).collect()
            })
            .collect())
    }

    /// Why a member's turn end leaves it stopped at its boundary, if it
    /// does: changes outside its files, or a checkout Natsu could not check.
    fn boundary_at_turn_end(
        &self,
        host: &mut dyn SwarmHost,
        run: &SwarmRun,
        found: &SwarmMember,
    ) -> Option<String> {
        match self.stray_changes(host, run, found) {
            Ok(stray) if stray.is_empty() => None,
            Ok(stray) => Some(format!(
                "its checkout changes {}, outside its files ({}). Its checkout was kept as it is.",
                stray.iter().take(8).cloned().collect::<Vec<_>>().join(", "),
                found.files.join(", ")
            )),
            Err(error) => Some(format!(
                "Natsu could not check its checkout: {error} Its checkout was kept as it is."
            )),
        }
    }

    /// A member's turn ended: its reply becomes a post.
    fn settle(
        &mut self,
        host: &mut dyn SwarmHost,
        run_id: &str,
        name: &str,
        turn_id: &str,
        outcome: TurnOutcome,
    ) {
        // Only the turn still in flight settles; a stopped or paused one does not.
        let Some(run) = self.run(run_id).cloned() else {
            return;
        };
        let Some(found) = member(&run, name).cloned().filter(|found| {
            found.state == MemberState::Running
                && found.turn.as_ref().is_some_and(|turn| turn.id == turn_id)
        }) else {
            return;
        };
        let through = found.turn.as_ref().map_or(0, |turn| turn.through);
        // Whatever ended the turn, what it left in the checkout is checked:
        // a failed or cancelled turn may have written outside its files too.
        let boundary = self.boundary_at_turn_end(host, &run, &found);
        let now = host.now();
        let failed = |note: String| {
            with_member(&run, name, |entry| {
                entry.state = MemberState::Stopped;
                entry.stopped_by = Some(if boundary.is_some() {
                    StopKind::Boundary
                } else {
                    StopKind::Failure
                });
                entry.stopped_at = Some(now);
                entry.note = Some(boundary.clone().unwrap_or(note));
                // Posts already in its conversation are not new mail next time.
                entry.seen = entry.seen.max(through);
                entry.turn = None;
            })
        };
        let next = if outcome.status == TurnStatus::Completed {
            let (to, reply) = reply_post(&run, &found, &outcome.text);
            let mut next = run.clone();
            match add_post(&mut next, name, &to, &reply, false, now) {
                Ok(_) => with_member(&next, name, |entry| {
                    entry.state = MemberState::Idle;
                    entry.seen = through;
                    entry.turn = None;
                    entry.turns = found.turns + 1;
                    // Its reply is posted either way; the lead hears why it is stopped.
                    if let Some(note) = &boundary {
                        entry.state = MemberState::Stopped;
                        entry.stopped_by = Some(StopKind::Boundary);
                        entry.stopped_at = Some(now);
                        entry.note = Some(note.clone());
                    }
                }),
                Err(error) => failed(error),
            }
        } else {
            failed(outcome.error.clone().unwrap_or_else(|| {
                if outcome.status == TurnStatus::Cancelled {
                    "The turn was cancelled.".into()
                } else {
                    "The turn did not complete.".into()
                }
            }))
        };
        if let Err(error) = self.commit(host, next) {
            eprintln!("Could not save a swarm member's turn: {error}");
        }
    }

    /// Stop a member's turn in flight and record why.
    fn halt(
        &mut self,
        host: &mut dyn SwarmHost,
        run_id: &str,
        name: &str,
        turn_id: Option<&str>,
        kind: StopKind,
        note: &str,
    ) -> Result<bool, String> {
        let Some(run) = self.run(run_id).cloned() else {
            return Ok(false);
        };
        let Some(found) = member(&run, name).cloned().filter(|found| {
            found.state == MemberState::Running
                && turn_id.is_none_or(|id| found.turn.as_ref().is_some_and(|turn| turn.id == id))
        }) else {
            return Ok(false);
        };
        self.commit(
            host,
            with_member(&run, name, |entry| entry.state = MemberState::Stopping),
        )?;
        host.stop(&found.session_id);
        let latest = self
            .run(run_id)
            .cloned()
            .ok_or("This swarm no longer exists.")?;
        let now = host.now();
        self.commit(
            host,
            with_member(&latest, name, |entry| {
                entry.state = MemberState::Stopped;
                entry.stopped_by = Some(kind);
                entry.stopped_at = Some(now);
                entry.note = Some(note.to_owned());
                entry.seen = found
                    .seen
                    .max(found.turn.as_ref().map_or(0, |turn| turn.through));
                entry.turn = None;
                if kind == StopKind::Interrupt {
                    entry.retry = Some(resume_note(note));
                }
            }),
        )?;
        Ok(true)
    }

    /// A member's turn ended. Late reports for turns already stopped are
    /// ignored. The host reports each turn it started with `submit`.
    pub fn turn_ended(&mut self, host: &mut dyn SwarmHost, turn_id: &str, outcome: TurnOutcome) {
        if let Some(lead) = self.lead_turns.remove(turn_id) {
            if outcome.status != TurnStatus::Completed {
                if let Some(latest) = self
                    .run(&lead.run)
                    .filter(|run| run.status == SwarmStatus::Active)
                    .cloned()
                {
                    // Resume delivers this wake again.
                    let mut restored = latest;
                    restored.lead_seen = lead.lead_seen;
                    restored.announced = lead.announced;
                    let reason = outcome
                        .error
                        .unwrap_or_else(|| "The lead's turn was interrupted.".into());
                    if let Err(error) = self.pause(host, restored, &reason) {
                        eprintln!("Could not pause the swarm: {error}");
                    }
                }
            }
        } else if let Some((run_id, name)) = self.runs.iter().find_map(|run| {
            run.members
                .iter()
                .find(|entry| entry.turn.as_ref().is_some_and(|turn| turn.id == turn_id))
                .map(|entry| (run.id.clone(), entry.name.clone()))
        }) {
            self.settle(host, &run_id, &name, turn_id, outcome);
        }
        self.after(host);
    }

    /// Writes reported by a member's harness (tool start or update events
    /// with a write preview that did not fail), checked against its
    /// boundary. `paths` may be relative to its checkout.
    pub fn observe_write(&mut self, host: &mut dyn SwarmHost, session_id: &str, paths: &[String]) {
        let Some((run, found)) = self.runs.iter().find_map(|run| {
            (run.status == SwarmStatus::Active)
                .then(|| {
                    run.members.iter().find(|entry| {
                        entry.session_id == session_id && entry.state == MemberState::Running
                    })
                })
                .flatten()
                .map(|entry| (run.clone(), entry.clone()))
        }) else {
            return;
        };
        let Some(turn_id) = found.turn.as_ref().map(|turn| turn.id.clone()) else {
            return;
        };
        let base = found
            .workspace
            .as_ref()
            .map_or(run.workspace.checkout_cwd.as_str(), |workspace| {
                workspace.checkout_cwd.as_str()
            });
        let mut allowed: Vec<String> = if read_only(&found) {
            Vec::new()
        } else {
            found
                .write_scopes
                .clone()
                .unwrap_or_else(|| found.scopes.clone())
        };
        allowed.extend(found.scratch_dir.clone());
        let allowed: Vec<String> = allowed
            .iter()
            .map(|scope| orchestration_path_key(scope))
            .collect();
        for path in paths {
            let absolute = if absolute_path(path) {
                path.clone()
            } else {
                format!("{base}/{path}")
            };
            let note = match host.resolve_path(&absolute) {
                Err(error) => format!("could not verify its write to {path}: {error}"),
                Ok(resolved) => {
                    let key = orchestration_path_key(&resolved);
                    if allowed.iter().any(|scope| scope_contains(scope, &key)) {
                        continue;
                    }
                    format!(
                        "it wrote {path}, outside {}. {}",
                        if read_only(&found) {
                            "its read-only boundary".to_owned()
                        } else {
                            format!("its files ({})", found.files.join(", "))
                        },
                        if shared_folder(&run) {
                            "What it wrote stays in the folder."
                        } else {
                            "Its checkout was kept as it is."
                        }
                    )
                }
            };
            if let Err(error) = self.halt(
                host,
                &run.id,
                &found.name,
                Some(&turn_id),
                StopKind::Boundary,
                &note,
            ) {
                eprintln!("Could not stop a swarm member at its boundary: {error}");
            }
            // Only a stop changes what can run or whom to wake.
            self.after(host);
            break;
        }
    }

    /// What a member is blocked on, if anything. The lead answers for it.
    pub fn pending_input(&self, host: &dyn SwarmHost, entry: &SwarmMember) -> Option<PendingInput> {
        host.session(&entry.session_id)?.pending
    }

    fn approvals(&self, host: &dyn SwarmHost, run: &SwarmRun) -> Vec<LeadEvent> {
        run.members
            .iter()
            .filter(|entry| entry.state == MemberState::Running)
            .filter_map(|entry| {
                let pending = self.pending_input(host, entry)?;
                let mut text = format!(
                    "{} needs {} (requestId {}): {}",
                    entry.name,
                    if pending.kind == PendingKind::Approval {
                        "an approval"
                    } else {
                        "an answer"
                    },
                    pending.request_id,
                    pending.label
                );
                if let Some(detail) = pending
                    .detail
                    .as_deref()
                    .filter(|detail| !detail.is_empty())
                {
                    text.push('\n');
                    text.push_str(js::prefix(detail, 2000));
                }
                if let Some(questions) = &pending.questions {
                    text.push('\n');
                    text.push_str(&questions.to_string());
                }
                Some(LeadEvent {
                    key: format!("input:{}:{}", entry.name, pending.request_id),
                    text,
                })
            })
            .collect()
    }

    /// Wake the lead of every active swarm that has a reason to hear from
    /// it. Call when a session's state changes; never interrupts the user's
    /// own input or a lead turn in flight.
    pub fn sync(&mut self, host: &mut dyn SwarmHost) {
        let ids: Vec<String> = self
            .runs
            .iter()
            .filter(|run| run.status == SwarmStatus::Active)
            .filter(|run| !self.lead_turns.values().any(|turn| turn.run == run.id))
            .map(|run| run.id.clone())
            .collect();
        for id in ids {
            if let Err(error) = self.wake_lead(host, &id) {
                eprintln!("Could not wake the swarm lead: {error}");
            }
        }
    }

    fn wake_lead(&mut self, host: &mut dyn SwarmHost, run_id: &str) -> Result<(), String> {
        let Some(run) = self
            .run(run_id)
            .filter(|run| run.status == SwarmStatus::Active)
            .cloned()
        else {
            return Ok(());
        };
        let Some(lead) = host.session(&run.lead_id) else {
            return Ok(());
        };
        if lead.busy || lead.queued {
            return Ok(());
        }
        let Some(wake) = lead_wake(&run, &self.approvals(host, &run)) else {
            return Ok(());
        };
        let body = lead_wake_text(&run, &wake, host.now());
        let before = LeadTurn {
            run: run.id.clone(),
            lead_seen: run.lead_seen,
            announced: run.announced.clone(),
        };
        let mut next = run.clone();
        next.turns += 1;
        next.lead_seen = run.posts.len() as u32;
        next.announced
            .extend(wake.events.iter().map(|event| event.key.clone()));
        let excess = next.announced.len().saturating_sub(500);
        next.announced.drain(..excess);
        self.commit(host, next)?;
        let turn_id = host.new_id();
        self.lead_turns.insert(turn_id.clone(), before);
        if let Err(error) = host.submit(&run.lead_id, &turn_id, &body) {
            self.turn_ended(host, &turn_id, TurnOutcome::failed(error));
        }
        Ok(())
    }

    fn clear_lead_turns(&mut self, run_id: &str) {
        self.lead_turns.retain(|_, turn| turn.run != run_id);
    }

    fn pause(
        &mut self,
        host: &mut dyn SwarmHost,
        run: SwarmRun,
        reason: &str,
    ) -> Result<(), String> {
        if run.status != SwarmStatus::Active {
            return Ok(());
        }
        let id = run.id.clone();
        let mut next = run;
        next.status = SwarmStatus::Paused;
        next.error = Some(reason.to_owned());
        self.commit(host, next)?;
        let running: Vec<String> = self
            .run(&id)
            .map(|run| {
                run.members
                    .iter()
                    .filter(|entry| entry.state == MemberState::Running)
                    .map(|entry| entry.name.clone())
                    .collect()
            })
            .unwrap_or_default();
        for name in running {
            self.halt(host, &id, &name, None, StopKind::Interrupt, reason)?;
        }
        Ok(())
    }

    /// Resume a paused swarm: control is granted again and members stopped
    /// by the interruption continue.
    pub fn resume(&mut self, host: &mut dyn SwarmHost, run_id: &str) -> Result<(), String> {
        let run = self
            .run(run_id)
            .filter(|run| run.status == SwarmStatus::Paused)
            .cloned()
            .ok_or("This swarm is not paused")?;
        let lead = host
            .session(&run.lead_id)
            .ok_or("The lead session is unavailable")?;
        if lead.busy {
            return Err("Wait for the lead's turn to finish before resuming".into());
        }
        if !same_checkout(lead.checkout(), &run.workspace.checkout_cwd) {
            return Err("Return the lead to its checkout before resuming".into());
        }
        if run
            .members
            .iter()
            .any(|entry| matches!(entry.state, MemberState::Running | MemberState::Stopping))
        {
            return Err("Wait for members to stop before resuming".into());
        }
        let cli = host.enable_control_with_label(
            &run.lead_id,
            &run.workspace.checkout_cwd,
            shared_folder(&run),
            Some(&run.title),
        )?;
        host.stop(&run.lead_id);
        self.clear_lead_turns(run_id);
        let mut latest = self
            .run(run_id)
            .cloned()
            .ok_or("This swarm no longer exists.")?;
        let reason = latest
            .error
            .clone()
            .unwrap_or_else(|| "the swarm was paused".into());
        latest.status = SwarmStatus::Active;
        latest.error = None;
        latest.cli = cli;
        latest.epoch = host.new_id();
        for entry in &mut latest.members {
            if entry.state == MemberState::Stopped && entry.stopped_by == Some(StopKind::Interrupt)
            {
                entry.state = MemberState::Idle;
                entry.stopped_by = None;
                entry.stopped_at = None;
                entry.note = None;
                entry.retry = Some(entry.retry.take().unwrap_or_else(|| resume_note(&reason)));
            }
        }
        if let Err(error) = self.commit(host, latest) {
            host.disable_control(&run.lead_id);
            return Err(error);
        }
        self.after(host);
        Ok(())
    }

    /// Continue a finished or stopped swarm with a follow-up user post.
    /// Re-grants lead control, tops up a low turn budget, keeps member
    /// conversations and history, and wakes the addressed recipients.
    pub fn reopen(
        &mut self,
        host: &mut dyn SwarmHost,
        run_id: &str,
        to: &[String],
        body: &str,
    ) -> Result<(), String> {
        let lead_id = self
            .run(run_id)
            .filter(|run| matches!(run.status, SwarmStatus::Finished | SwarmStatus::Stopped))
            .map(|run| run.lead_id.clone())
            .ok_or("Only a finished or stopped swarm can be continued")?;
        if !self.starting.insert(lead_id.clone()) {
            return Err("The swarm is already starting".into());
        }
        let result = self.reopen_run(host, run_id, to, body);
        self.starting.remove(&lead_id);
        result?;
        self.after(host);
        Ok(())
    }

    fn reopen_run(
        &mut self,
        host: &mut dyn SwarmHost,
        run_id: &str,
        to: &[String],
        body: &str,
    ) -> Result<(), String> {
        let run = self
            .run(run_id)
            .cloned()
            .ok_or("This swarm no longer exists.")?;
        let lead = host
            .session(&run.lead_id)
            .ok_or("The lead session is unavailable")?;
        if lead.busy {
            return Err("Wait for the lead's turn to finish before continuing".into());
        }
        let checkout = lead.checkout().to_owned();
        if !same_checkout(&checkout, &run.workspace.checkout_cwd) {
            return Err("Return the lead to its checkout before continuing".into());
        }
        if self.for_lead(&run.lead_id).is_some() {
            return Err("Stop the current swarm before continuing another".into());
        }
        if run.members.iter().any(busy) {
            return Err("Wait for members to stop before continuing".into());
        }
        if shared_folder(&run) {
            check_shared_blocker(host, &run.lead_id, &checkout, "continuing")?;
        }
        let targets: Vec<String> = if to.is_empty() {
            vec![LEAD.to_owned()]
        } else {
            to.to_vec()
        };
        // Validate recipients, text and board limits before touching control grants.
        super::rules::check_post(&run, USER, &targets, body)?;
        let cli = host.enable_control_with_label(
            &run.lead_id,
            &run.workspace.checkout_cwd,
            shared_folder(&run),
            Some(&run.title),
        )?;
        let result = (|| {
            host.stop(&run.lead_id);
            self.clear_lead_turns(run_id);
            let latest = self
                .run(run_id)
                .cloned()
                .ok_or("This swarm no longer exists.")?;
            let now = host.now();
            let prior = latest.posts.len() as u32;
            let mut next = latest.clone();
            if remaining_turns(&latest) < REOPEN_TURNS {
                next.limits.turns += REOPEN_TURNS;
            }
            for entry in &mut next.members {
                if entry.state == MemberState::Stopped
                    && entry.stopped_by == Some(StopKind::Lead)
                    && entry.note.as_deref() == Some("The swarm was stopped.")
                {
                    entry.state = MemberState::Idle;
                    entry.stopped_by = None;
                    entry.stopped_at = None;
                    entry.note = None;
                    entry.retry = None;
                    entry.seen = entry.seen.max(prior);
                } else if entry.state == MemberState::Idle
                    && wanted(&latest, member(&latest, &entry.name).expect("same member"))
                {
                    entry.retry = None;
                    entry.seen = entry.seen.max(prior);
                }
            }
            next.status = SwarmStatus::Active;
            next.ended_at = None;
            next.error = None;
            next.cli = cli;
            next.epoch = host.new_id();
            next.lead_seen = prior;
            next.announced.retain(|key| !key.starts_with("budget:"));
            next.requests.clear();
            add_post(&mut next, USER, &targets, body, false, now)?;
            if next.board_file.is_none() {
                next.board_file = Some(host.write_board(&next.id, &board_markdown(&next))?);
            }
            self.commit(host, next)
        })();
        if result.is_err() {
            host.disable_control(&run.lead_id);
        }
        result
    }

    /// Stop the swarm. Unchanged checkouts are removed; changed ones are kept.
    pub fn stop(&mut self, host: &mut dyn SwarmHost, run_id: &str) {
        self.stop_run(host, run_id);
        self.after(host);
    }

    fn stop_run(&mut self, host: &mut dyn SwarmHost, run_id: &str) {
        let Some(run) = self
            .run(run_id)
            .filter(|run| {
                matches!(run.status, SwarmStatus::Active | SwarmStatus::Paused)
                    || run.members.iter().any(busy)
            })
            .cloned()
        else {
            return;
        };
        let mut stopped = run.clone();
        stopped.status = SwarmStatus::Stopped;
        stopped.ended_at = Some(host.now());
        if let Err(error) = self.commit(host, stopped) {
            eprintln!("Could not save the stopped swarm: {error}");
        }
        host.stop(&run.lead_id);
        self.clear_lead_turns(run_id);
        for entry in run
            .members
            .iter()
            .filter(|entry| matches!(entry.state, MemberState::Running | MemberState::Stopping))
        {
            host.stop(&entry.session_id);
        }
        if let Some(mut latest) = self.run(run_id).cloned() {
            let now = host.now();
            for entry in latest.members.iter_mut().filter(|entry| busy(entry)) {
                entry.state = MemberState::Stopped;
                entry.stopped_by = Some(StopKind::Lead);
                entry.stopped_at = Some(now);
                entry.note = Some("The swarm was stopped.".into());
                entry.turn = None;
            }
            if let Err(error) = self.commit(host, latest) {
                eprintln!("Could not save the stopped swarm: {error}");
            }
        }
        let writers: Vec<String> = self
            .run(run_id)
            .map(|latest| {
                latest
                    .members
                    .iter()
                    .filter(|entry| {
                        entry.workspace.is_some() && !read_only(entry) && !shared_folder(&run)
                    })
                    .map(|entry| entry.name.clone())
                    .collect()
            })
            .unwrap_or_default();
        for name in writers {
            self.discard_if_unchanged(host, run_id, &name);
        }
        host.disable_control(&run.lead_id);
    }

    fn discard_if_unchanged(&mut self, host: &mut dyn SwarmHost, run_id: &str, name: &str) -> bool {
        let Some(run) = self.run(run_id).cloned() else {
            return true;
        };
        let Some(found) = member(&run, name).filter(|found| found.workspace.is_some()) else {
            return true;
        };
        let cleaned = host.discard(&run, found, true).unwrap_or(false);
        if cleaned {
            let next = with_member(&run, name, |entry| {
                entry.workspace = None;
                entry.write_scopes = None;
            });
            if let Err(error) = self.commit(host, next) {
                eprintln!("Could not save the swarm: {error}");
            }
        }
        cleaned
    }

    /// The user stopped a session: a lead stops its swarm, a member its turn.
    /// Returns whether the session belonged to a live swarm.
    pub fn stop_for_session(&mut self, host: &mut dyn SwarmHost, id: &str) -> bool {
        let Some(run) = self.for_session(id) else {
            return false;
        };
        let run_id = run.id.clone();
        if run.lead_id == id {
            self.stop(host, &run_id);
            return true;
        }
        let Some(name) = run
            .members
            .iter()
            .find(|entry| entry.session_id == id)
            .map(|entry| entry.name.clone())
        else {
            return false;
        };
        if let Err(error) = self.halt(
            host,
            &run_id,
            &name,
            None,
            StopKind::Lead,
            "Stopped by the user.",
        ) {
            eprintln!("Could not stop the swarm member: {error}");
        }
        self.after(host);
        true
    }

    /// Stop what a session leads or runs, let the database remove it
    /// (`remove`), then drop the lead's swarms or retire the member in
    /// memory as the database did.
    pub fn delete_session(
        &mut self,
        host: &mut dyn SwarmHost,
        id: &str,
        remove: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        if let Some(run_id) = self.for_session(id).map(|run| run.id.clone()) {
            self.stop_run(host, &run_id);
        }
        remove()?;
        self.forget_session(id);
        self.after(host);
        Ok(())
    }

    /// Mirror a session delete the database already applied.
    pub fn forget_session(&mut self, id: &str) {
        self.runs.retain(|run| run.lead_id != id);
        for run in &mut self.runs {
            for entry in run
                .members
                .iter_mut()
                .filter(|entry| entry.session_id == id)
            {
                entry.state = MemberState::Retired;
            }
        }
        self.loaded.remove(id);
    }

    /// Why the user may not send this session a turn now, if not.
    /// `managed`: the engine itself is submitting. `read_only`: a Plan turn.
    pub fn submission_error(
        &self,
        host: &dyn SwarmHost,
        id: &str,
        managed: bool,
        read_only: bool,
    ) -> Option<SwarmRefusal> {
        if managed {
            return None;
        }
        let session = host.session(id)?;
        let checkout = session.checkout();
        submission_refusal(&self.runs, Some(id), checkout, read_only)
    }

    /// The lead's turn text, with the runtime description while it leads.
    /// A Codex lead acts through the MCP server instead of the CLI.
    pub fn prompt(&self, host: &dyn SwarmHost, id: &str, text: &str) -> String {
        let Some(run) = self
            .for_lead(id)
            .filter(|run| run.status == SwarmStatus::Active)
        else {
            return text.to_owned();
        };
        let command = format!("{} swarm", shell_path(&run.cli));
        let note = shell_note(&command);
        format!(
            "{text}\n\n{}",
            lead_runtime(
                run,
                &LeadControl {
                    command: &command,
                    mcp: host
                        .session(id)
                        .is_some_and(|session| session.harness == "codex"),
                    note: Some(&note),
                }
            )
        )
    }

    /// The control client a Codex lead mounts as an MCP server:
    /// `(cli, epoch)`; the epoch changes whenever control is granted again.
    pub fn control(&self, id: &str) -> Option<(&str, &str)> {
        self.for_lead(id)
            .filter(|run| run.status == SwarmStatus::Active)
            .map(|run| (run.cli.as_str(), run.epoch.as_str()))
    }

    /// Whether this session leads an active swarm.
    pub fn leads(&self, id: &str) -> bool {
        self.for_lead(id)
            .is_some_and(|run| run.status == SwarmStatus::Active)
    }

    /// The user raises the turn budget; it is theirs to set, not the agents'.
    pub fn extend(
        &mut self,
        host: &mut dyn SwarmHost,
        run_id: &str,
        turns: i64,
    ) -> Result<(), String> {
        let run = self
            .run(run_id)
            .filter(|run| run.status == SwarmStatus::Active)
            .cloned()
            .ok_or("This swarm is not active.")?;
        if !(1..=400).contains(&turns) {
            return Err("Add between 1 and 400 turns".into());
        }
        let mut next = run;
        next.limits.turns += turns as u32;
        self.commit(host, next)?;
        self.after(host);
        Ok(())
    }

    /// A post written by the user from the board.
    pub fn post(
        &mut self,
        host: &mut dyn SwarmHost,
        run_id: &str,
        to: &[String],
        body: &str,
    ) -> Result<(), String> {
        let mut next = self
            .run(run_id)
            .filter(|run| run.status == SwarmStatus::Active)
            .cloned()
            .ok_or("This swarm is not active.")?;
        add_post(&mut next, USER, to, body, false, host.now())?;
        let result = self.commit(host, next);
        self.after(host);
        result
    }

    /// A lead control request from the CLI or MCP client.
    pub fn handle(
        &mut self,
        host: &mut dyn SwarmHost,
        lead_id: &str,
        request_id: &str,
        action: &str,
        input: &Value,
    ) -> ActionResult {
        let fields = input_object(input)?;
        check_fields(action, &fields)?;
        let run_id = self
            .for_lead(lead_id)
            .or_else(|| self.runs.iter().rev().find(|run| run.lead_id == lead_id))
            .map(|run| run.id.clone())
            .ok_or("This session leads no swarm.")?;
        self.dispatch(host, &run_id, request_id, action, &fields)
    }

    /// The same actions, taken by the user on the card.
    pub fn act(
        &mut self,
        host: &mut dyn SwarmHost,
        run_id: &str,
        action: &str,
        input: &Value,
    ) -> ActionResult {
        let fields = input_object(input)?;
        check_fields(action, &fields)?;
        let request_id = host.new_id();
        self.dispatch(host, run_id, &request_id, action, &fields)
    }

    fn dispatch(
        &mut self,
        host: &mut dyn SwarmHost,
        run_id: &str,
        request_id: &str,
        action: &str,
        input: &Map<String, Value>,
    ) -> ActionResult {
        let signature = json!({"action": action, "input": input}).to_string();
        if let Some(receipt) = self.run(run_id).and_then(|run| run.receipt(request_id)) {
            if receipt.signature != signature {
                return Err("Request ID was already used with different input".into());
            }
            return Ok(receipt.result.clone());
        }
        let result = (|| {
            let run = self.run(run_id).ok_or("This swarm no longer exists.")?;
            if action == "board" {
                return self.board_view(host, run, input);
            }
            if run.status != SwarmStatus::Active {
                return Err(inactive(run));
            }
            self.execute(host, run_id, action, input, request_id, &signature)
        })();
        self.after(host);
        result
    }

    fn board_view(
        &self,
        host: &dyn SwarmHost,
        run: &SwarmRun,
        input: &Map<String, Value>,
    ) -> ActionResult {
        let after = match input.get("after").filter(|value| !value.is_null()) {
            None => run.posts.len().saturating_sub(30) as u64,
            Some(value) => value
                .as_f64()
                .filter(|after| after.fract() == 0.0 && *after >= 0.0)
                .map(|after| after as u64)
                .ok_or("after must be a post number")?,
        };
        let members: Vec<Value> = run
            .members
            .iter()
            .map(|entry| {
                let mut out = json!({
                    "name": entry.name,
                    "role": entry.role,
                    "harness": entry.harness,
                    "model": entry.model,
                    "state": entry.state.as_str(),
                    "turns": entry.turns,
                });
                let fields = out.as_object_mut().expect("object");
                if read_only(entry) {
                    fields.insert("readOnly".into(), json!(true));
                } else {
                    fields.insert("files".into(), json!(entry.files));
                }
                if !entry.watches.is_empty() {
                    fields.insert("watches".into(), json!(entry.watches));
                }
                if let Some(percent) = host
                    .session(&entry.session_id)
                    .and_then(|session| session.context_percent)
                {
                    fields.insert("contextPercent".into(), json!(percent));
                }
                if let Some(workspace) = entry.workspace.as_ref().filter(|_| !read_only(entry)) {
                    fields.insert("checkout".into(), json!(workspace.checkout_cwd));
                }
                if let Some(kind) = entry.stopped_by {
                    fields.insert("stoppedBy".into(), json!(kind.as_str()));
                    if let Some(note) = &entry.note {
                        fields.insert("note".into(), json!(note));
                    }
                }
                if let Some(pending) = self.pending_input(host, entry) {
                    fields.insert("needsInput".into(), pending_json(&pending));
                }
                out
            })
            .collect();
        let posts: Vec<Value> = run
            .posts
            .iter()
            .filter(|post| u64::from(post.n) > after)
            .map(|post| {
                let mut value = serde_json::to_value(post).expect("a post serializes");
                if js::len(&post.text) > 6000 {
                    value["text"] = json!(format!(
                        "{}\n… (full text in the board file)",
                        js::prefix(&post.text, 6000)
                    ));
                }
                value
            })
            .collect();
        let mut out = json!({
            "status": run.status.as_str(),
            "meter": meter(run, host.now()),
            "goal": run.goal,
            "limits": run.limits,
            "members": members,
            "posts": posts,
            "choices": run.choices,
        });
        let fields = out.as_object_mut().expect("object");
        if let Some(board_file) = &run.board_file {
            fields.insert("boardFile".into(), json!(board_file));
        }
        if let Some(error) = &run.error {
            fields.insert("error".into(), json!(error));
        }
        if let Some(preferences) = &run.preferences {
            fields.insert("preferences".into(), json!(preferences));
        }
        Ok(out)
    }

    /// Record a receipt with the new state, so a retry returns `result`.
    fn record(
        &mut self,
        host: &mut dyn SwarmHost,
        mut next: SwarmRun,
        request_id: &str,
        signature: &str,
        result: Value,
    ) -> ActionResult {
        if next.requests.len() >= MAX_RECEIPTS {
            let excess = next.requests.len() - (MAX_RECEIPTS - 1);
            next.requests.drain(..excess);
        }
        next.requests.retain(|(id, _)| id != request_id);
        next.requests.push((
            request_id.to_owned(),
            Receipt {
                signature: signature.to_owned(),
                result: result.clone(),
            },
        ));
        self.commit(host, next)?;
        Ok(result)
    }

    fn latest(&self, run_id: &str) -> Result<SwarmRun, String> {
        self.run(run_id)
            .cloned()
            .ok_or_else(|| "This swarm no longer exists.".to_owned())
    }

    fn target(&self, run_id: &str, input: &Map<String, Value>) -> Result<SwarmMember, String> {
        let name = text(input.get("member").unwrap_or(&Value::Null), "member", 64)?;
        let run = self.latest(run_id)?;
        member(&run, &name).cloned().ok_or_else(|| {
            let live: Vec<&SwarmMember> = run.members.iter().filter(|entry| live(entry)).collect();
            format!("Unknown member \"{name}\". Members: {}.", names(&live))
        })
    }

    fn execute(
        &mut self,
        host: &mut dyn SwarmHost,
        run_id: &str,
        action: &str,
        input: &Map<String, Value>,
        request_id: &str,
        signature: &str,
    ) -> ActionResult {
        let field = |name: &str| input.get(name).unwrap_or(&Value::Null);
        match action {
            "post" => {
                let to = match field("to") {
                    Value::String(to) => vec![to.clone()],
                    other => strings(other, "to", 16)?,
                };
                if to.is_empty() {
                    return Err(
                        r#"Address the post: "to" is a member name, "all", or a list of names."#
                            .into(),
                    );
                }
                let body = text(field("text"), "text", MAX_POST)?;
                let mut next = self.latest(run_id)?;
                add_post(
                    &mut next,
                    LEAD,
                    &to,
                    &body,
                    field("quiet") == &Value::Bool(true),
                    host.now(),
                )?;
                let n = next.posts.len();
                self.record(host, next, request_id, signature, json!({"n": n}))
            }
            "add" => self.add(host, run_id, input, request_id, signature),
            "scope" => self.scope(host, run_id, input, request_id, signature),
            "merge" => self.merge(host, run_id, input, request_id, signature),
            "steer" => {
                let found = self.target(run_id, input)?;
                if found.state != MemberState::Running {
                    return Err(format!(
                        "{} is {}; steer only reaches a member during its turn. Post to it instead.",
                        found.name,
                        found.state.as_str()
                    ));
                }
                host.steer(&found.session_id, &text(field("text"), "text", 30_000)?)?;
                let next = self.latest(run_id)?;
                self.record(host, next, request_id, signature, json!({"steered": true}))
            }
            "stop" => {
                let found = self.target(run_id, input)?;
                if !self.halt(
                    host,
                    run_id,
                    &found.name,
                    None,
                    StopKind::Lead,
                    "Stopped by the lead.",
                )? {
                    return Err(format!(
                        "{} is {}, not in a turn.",
                        found.name,
                        found.state.as_str()
                    ));
                }
                let next = self.latest(run_id)?;
                self.record(host, next, request_id, signature, json!({"stopped": true}))
            }
            "retire" => {
                let found = self.target(run_id, input)?;
                if !live(&found) {
                    return Err(format!("{} is already retired.", found.name));
                }
                if found.state == MemberState::Merging {
                    return Err(format!("{} is being merged.", found.name));
                }
                if found.state == MemberState::Running {
                    self.halt(
                        host,
                        run_id,
                        &found.name,
                        None,
                        StopKind::Lead,
                        "Retired by the lead.",
                    )?;
                }
                let run = self.latest(run_id)?;
                let latest = member(&run, &found.name).cloned().ok_or("Unknown member")?;
                let mut kept = None;
                if let Some(workspace) = latest
                    .workspace
                    .as_ref()
                    .filter(|_| !read_only(&latest) && !shared_folder(&run))
                {
                    if !host.discard(&run, &latest, true).unwrap_or(false) {
                        kept = Some(workspace.checkout_cwd.clone());
                    }
                }
                let next = with_member(&run, &found.name, |entry| {
                    entry.state = MemberState::Retired;
                    entry.turn = None;
                    if kept.is_none() {
                        entry.workspace = None;
                    }
                });
                let result = match kept {
                    Some(kept) => json!({
                        "retired": true,
                        "kept": kept,
                        "note": "Its unmerged changes stay in that checkout.",
                    }),
                    None => json!({"retired": true}),
                };
                self.record(host, next, request_id, signature, result)
            }
            "respond" => {
                let found = self.target(run_id, input)?;
                let pending = self
                    .pending_input(host, &found)
                    .filter(|pending| pending.kind == PendingKind::Approval)
                    .ok_or_else(|| format!("{} is not waiting on an approval.", found.name))?;
                if field("requestId").as_f64() != Some(pending.request_id as f64) {
                    return Err(format!(
                        "Stale requestId. {} is waiting on {}.",
                        found.name, pending.request_id
                    ));
                }
                let decision = text(field("decision"), "decision", 16)?;
                if decision != "allow" && decision != "deny" {
                    return Err(r#"decision must be "allow" or "deny""#.into());
                }
                host.respond_approval(&found.session_id, pending.request_id, decision == "allow");
                let next = self.latest(run_id)?;
                self.record(
                    host,
                    next,
                    request_id,
                    signature,
                    json!({"decision": decision}),
                )
            }
            "answer" => {
                let found = self.target(run_id, input)?;
                let pending = self
                    .pending_input(host, &found)
                    .filter(|pending| pending.kind == PendingKind::Question)
                    .ok_or_else(|| format!("{} is not waiting on a question.", found.name))?;
                if field("requestId").as_f64() != Some(pending.request_id as f64) {
                    return Err(format!(
                        "Stale requestId. {} is waiting on {}.",
                        found.name, pending.request_id
                    ));
                }
                let reply = if field("skip") == &Value::Bool(true) {
                    QuestionReply::Skipped
                } else {
                    question_answers(field("answers"), pending.questions.as_ref())?
                };
                let answered = matches!(reply, QuestionReply::Answered(_));
                host.answer_question(&found.session_id, pending.request_id, reply);
                let next = self.latest(run_id)?;
                self.record(
                    host,
                    next,
                    request_id,
                    signature,
                    json!({"answered": answered}),
                )
            }
            "finish" => {
                let run = self.latest(run_id)?;
                let working: Vec<&SwarmMember> =
                    run.members.iter().filter(|entry| busy(entry)).collect();
                if !working.is_empty() {
                    let one = working.len() == 1;
                    return Err(format!(
                        "{} {} still in a turn. Wait, or stop {}.",
                        names(&working),
                        if one { "is" } else { "are" },
                        if one { "it" } else { "them" }
                    ));
                }
                let writers: Vec<(String, String)> =
                    run.members
                        .iter()
                        .filter(|entry| live(entry) && !read_only(entry) && !shared_folder(&run))
                        .filter_map(|entry| {
                            entry.workspace.as_ref().map(|workspace| {
                                (entry.name.clone(), workspace.checkout_cwd.clone())
                            })
                        })
                        .collect();
                let mut unmerged = Vec::new();
                for (name, checkout) in writers {
                    if !self.discard_if_unchanged(host, run_id, &name) {
                        unmerged.push(format!("{name} ({checkout})"));
                    }
                }
                if !unmerged.is_empty() {
                    return Err(format!(
                        "Unmerged changes: {}. Merge or retire each first.",
                        unmerged.join(", ")
                    ));
                }
                let mut next = self.latest(run_id)?;
                next.status = SwarmStatus::Finished;
                next.ended_at = Some(host.now());
                let lead_id = next.lead_id.clone();
                let result =
                    self.record(host, next, request_id, signature, json!({"finished": true}))?;
                host.disable_control(&lead_id);
                self.clear_lead_turns(run_id);
                Ok(result)
            }
            _ => Err(format!("Unknown action \"{action}\".")),
        }
    }

    /// Resolve and check a member's new files against every other live
    /// member's: `(files, scopes)`.
    fn files_for(
        &self,
        host: &dyn SwarmHost,
        run_id: &str,
        value: &Value,
        owner: &str,
        other_hint: impl Fn(&str) -> String,
    ) -> Result<(Vec<String>, Vec<String>), String> {
        let run = self.latest(run_id)?;
        let checkout = run.workspace.checkout_cwd.as_str();
        let files = strings_or_empty(value, "files", 64)?
            .iter()
            .map(|path| project_relative_scope(path, Some(checkout), owner))
            .collect::<Result<Vec<_>, _>>()?;
        let scopes = if files.is_empty() {
            Vec::new()
        } else {
            host.scopes(checkout, &files)?
        };
        if let Some(found) = run.members.iter().find(|entry| {
            live(entry)
                && entry.name != owner
                && !entry.scopes.is_empty()
                && !scopes.is_empty()
                && scopes_overlap(&entry.scopes, &scopes)
        }) {
            return Err(format!(
                "{} already writes {}. Each file has one owner: {}",
                found.name,
                found.files.join(", "),
                other_hint(&found.name)
            ));
        }
        Ok((files, scopes))
    }

    fn add(
        &mut self,
        host: &mut dyn SwarmHost,
        run_id: &str,
        input: &Map<String, Value>,
        request_id: &str,
        signature: &str,
    ) -> ActionResult {
        let field = |name: &str| input.get(name).unwrap_or(&Value::Null);
        let run = self.latest(run_id)?;
        if run.members.iter().filter(|entry| live(entry)).count() >= MAX_MEMBERS {
            return Err(format!(
                "A swarm has at most {MAX_MEMBERS} members. Retire one first."
            ));
        }
        let name = text(field("name"), "name", 32)?.to_lowercase();
        if !valid_handle(&name) || member(&run, &name).is_some() {
            let taken: Vec<&SwarmMember> = run.members.iter().collect();
            return Err(format!(
                "Choose a new lowercase handle (letters, digits, - and _). Taken: {}.",
                names(&taken)
            ));
        }
        let harness = text(field("harness"), "harness", 32)?;
        let allowed: Vec<&str> = run
            .choices
            .iter()
            .filter(|choice| choice.harness == harness)
            .map(|choice| choice.model.as_str())
            .collect();
        let model = if field("model").is_null() {
            allowed.first().map(|model| (*model).to_owned())
        } else {
            Some(text(field("model"), "model", 256)?)
        };
        let Some(model) = model.filter(|model| allowed.contains(&model.as_str())) else {
            return Err(format!(
                "Choose a harness and model from board.choices. {harness}: {}.",
                if allowed.is_empty() {
                    "not allowed".to_owned()
                } else {
                    allowed.join(", ")
                }
            ));
        };
        if !host.available(&harness, &model) {
            return Err(format!("{harness}/{model} is not available right now."));
        }
        let model_settings = validate_model_settings(field("modelSettings"))?;
        let (files, scopes) = self.files_for(host, run_id, field("files"), &name, |owner| {
            format!("choose other files, or retire {owner} first.")
        })?;
        let watches: Vec<String> = strings_or_empty(field("watches"), "watches", MAX_MEMBERS)?
            .into_iter()
            .map(|entry| entry.to_lowercase())
            .collect();
        for watched in &watches {
            if !member(&run, watched).is_some_and(live) {
                return Err(format!(
                    "watches names members of this swarm; unknown or retired: {watched}."
                ));
            }
        }
        let wake = field("wake").as_bool().unwrap_or(watches.is_empty());
        let brief = text(field("brief"), "brief", 30_000)?;
        let added = SwarmMember {
            name: name.clone(),
            session_id: host.new_id(),
            role: text(field("role"), "role", 160)?,
            harness,
            model,
            model_settings,
            files: files.clone(),
            scopes,
            watches,
            state: MemberState::Idle,
            ..Default::default()
        };
        let mut next = self.latest(run_id)?;
        next.members.push(added);
        add_post(
            &mut next,
            LEAD,
            std::slice::from_ref(&name),
            &brief,
            !wake,
            host.now(),
        )?;
        let mut result = json!({"name": name, "n": next.posts.len()});
        if files.is_empty() {
            result["readOnly"] = json!(true);
        }
        self.record(host, next, request_id, signature, result)
    }

    fn scope(
        &mut self,
        host: &mut dyn SwarmHost,
        run_id: &str,
        input: &Map<String, Value>,
        request_id: &str,
        signature: &str,
    ) -> ActionResult {
        let found = self.target(run_id, input)?;
        if !live(&found) {
            return Err(format!("{} is retired.", found.name));
        }
        if busy(&found) {
            return Err(format!(
                "{} is {}. Wait for its turn or merge to finish before changing its files.",
                found.name,
                found.state.as_str()
            ));
        }
        if found.state == MemberState::Stopped && found.stopped_by == Some(StopKind::Boundary) {
            return Err(boundary_error(&found));
        }
        let (files, scopes) = self.files_for(
            host,
            run_id,
            input.get("files").unwrap_or(&Value::Null),
            &found.name,
            |owner| format!("choose other files, change {owner}'s files, or retire {owner} first."),
        )?;
        let run = self.latest(run_id)?;
        if let Some(workspace) = found
            .workspace
            .as_ref()
            .filter(|_| !shared_folder(&run) && !read_only(&found))
        {
            if !self.discard_if_unchanged(host, run_id, &found.name) {
                return Err(format!(
                    "{} has unmerged changes in {}. Merge or retire it before changing its files.",
                    found.name, workspace.checkout_cwd
                ));
            }
        }
        let next = with_member(&self.latest(run_id)?, &found.name, |entry| {
            entry.files = files.clone();
            entry.scopes = scopes;
            entry.write_scopes = None;
            entry.workspace = None;
        });
        let mut result = json!({"member": found.name, "files": files});
        if files.is_empty() {
            result["readOnly"] = json!(true);
        }
        self.record(host, next, request_id, signature, result)
    }

    fn merge(
        &mut self,
        host: &mut dyn SwarmHost,
        run_id: &str,
        input: &Map<String, Value>,
        request_id: &str,
        signature: &str,
    ) -> ActionResult {
        let found = self.target(run_id, input)?;
        let run = self.latest(run_id)?;
        if shared_folder(&run) {
            let note = format!(
                "This swarm works in one folder ({} is not a Git repository with a commit): {}'s writes are already there. There is nothing to merge.",
                run.workspace.checkout_cwd, found.name
            );
            return self.record(
                host,
                run,
                request_id,
                signature,
                json!({"merged": false, "note": note}),
            );
        }
        if read_only(&found) {
            return Err(format!(
                "{} is read-only; it has nothing to merge.",
                found.name
            ));
        }
        match found.state {
            MemberState::Running | MemberState::Stopping => {
                return Err(format!(
                    "{} is in a turn. Merge it after the turn ends, or stop it first.",
                    found.name
                ))
            }
            MemberState::Merging => return Err(format!("{} is already being merged.", found.name)),
            MemberState::Retired => return Err(format!("{} is retired.", found.name)),
            MemberState::Stopped if found.stopped_by == Some(StopKind::Boundary) => {
                return Err(boundary_error(&found))
            }
            _ => {}
        }
        let Some(workspace) = found.workspace.clone() else {
            let note = format!(
                "{} has no checkout: nothing changed since its last merge.",
                found.name
            );
            return self.record(
                host,
                run,
                request_id,
                signature,
                json!({"merged": false, "note": note}),
            );
        };
        if input.get("force") != Some(&Value::Bool(true)) {
            // Only a post that woke its watchers is one they owe a turn to.
            if let Some(last) = run
                .posts
                .iter()
                .rev()
                .find(|post| post.from == found.name && wakes(post))
            {
                let watching: Vec<&SwarmMember> = run
                    .members
                    .iter()
                    .filter(|entry| {
                        live(entry)
                            && entry.state != MemberState::Stopped
                            && entry.watches.contains(&found.name)
                            && entry.seen < last.n
                    })
                    .collect();
                if !watching.is_empty() {
                    let one = watching.len() == 1;
                    return Err(format!(
                        "{} {} {} and {} not finished a turn since its post #{}. Wait, or pass \"force\": true to merge anyway.",
                        names(&watching),
                        if one { "watches" } else { "watch" },
                        found.name,
                        if one { "has" } else { "have" },
                        last.n
                    ));
                }
            }
        }
        let previous = found.state;
        self.commit(
            host,
            with_member(&run, &found.name, |entry| {
                entry.state = MemberState::Merging
            }),
        )?;
        let merged = (|| {
            let run = self.latest(run_id)?;
            let merging = member(&run, &found.name).cloned().ok_or("Unknown member")?;
            let files = host.merge(&run, &merging)?;
            let cleaned = host.discard(&run, &merging, false).unwrap_or(false);
            Ok::<_, String>((files, cleaned))
        })();
        let (files, cleaned) = match merged {
            Ok(merged) => merged,
            Err(error) => {
                if let Ok(run) = self.latest(run_id) {
                    let _ = self.commit(
                        host,
                        with_member(&run, &found.name, |entry| entry.state = previous),
                    );
                }
                return Err(error);
            }
        };
        // The merge happened. Settle the member at once, so a save that fails
        // while refreshing the others below cannot leave it merging or
        // pointing at the checkout just removed.
        let settle = |entry: &mut SwarmMember| {
            entry.state = previous;
            if cleaned {
                entry.workspace = None;
                entry.write_scopes = None;
            }
        };
        let run = self.latest(run_id)?;
        let mut saving = self
            .commit(host, with_member(&run, &found.name, settle))
            .is_ok();
        // Recycle clean checkouts of other idle writers so their next turn
        // starts from the newly merged lead checkout instead of a stale one.
        // A failed save pauses the swarm and ends the recycling; the merge
        // is still recorded below.
        let mut refreshed: Vec<String> = Vec::new();
        let candidates: Vec<String> = if !saving {
            Vec::new()
        } else {
            let run = self.latest(run_id)?;
            run.members
                .iter()
                .filter(|entry| {
                    live(entry)
                        && entry.name != found.name
                        && entry.state == MemberState::Idle
                        && !wanted(&run, entry)
                        && !read_only(entry)
                        && entry.workspace.is_some()
                })
                .map(|entry| entry.name.clone())
                .collect()
        };
        for other in candidates {
            if !saving {
                break;
            }
            let run = self.latest(run_id)?;
            if !member(&run, &other)
                .is_some_and(|entry| entry.state == MemberState::Idle && entry.workspace.is_some())
            {
                continue;
            }
            let marked = self.commit(
                host,
                with_member(&run, &other, |entry| entry.state = MemberState::Merging),
            );
            if marked.is_err() {
                // `commit` already returned it to idle and paused the swarm.
                break;
            }
            if self.discard_if_unchanged(host, run_id, &other) {
                refreshed.push(other.clone());
            }
            let run = self.latest(run_id)?;
            if member(&run, &other).is_some_and(|entry| entry.state == MemberState::Merging) {
                saving = self
                    .commit(
                        host,
                        with_member(&run, &other, |entry| entry.state = MemberState::Idle),
                    )
                    .is_ok();
            }
        }
        // Checks a member ran in its own checkout say nothing about the
        // combination, so say which checkouts this merge did not reach.
        let run = self.latest(run_id)?;
        let apart: Vec<&SwarmMember> = run
            .members
            .iter()
            .filter(|entry| {
                live(entry)
                    && entry.name != found.name
                    && !read_only(entry)
                    && entry.workspace.is_some()
            })
            .collect();
        let note = if apart.is_empty() {
            format!(
                "{} now holds {}'s changes with everything merged before. No other member has a checkout of its own.",
                run.workspace.checkout_cwd, found.name
            )
        } else {
            let one = apart.len() == 1;
            format!(
                "{} now holds {}'s changes. {} {} created before this merge, which {} not hold them.",
                run.workspace.checkout_cwd,
                found.name,
                names(&apart),
                if one { "has a checkout" } else { "have checkouts" },
                if one { "does" } else { "do" }
            )
        };
        let mut result = json!({"merged": true, "files": files, "note": note});
        if !cleaned {
            result["kept"] = json!(workspace.checkout_cwd);
        }
        if !refreshed.is_empty() {
            result["refreshed"] = json!(refreshed);
        }
        // Settled again: a failed save above may have paused the run since.
        let next = with_member(&run, &found.name, settle);
        self.record(host, next, request_id, signature, result)
    }
}

fn boundary_error(found: &SwarmMember) -> String {
    format!(
        "{} was stopped at a boundary ({}). Post to it so it can correct its checkout, or retire it.",
        found.name,
        found.note.as_deref().unwrap_or("")
    )
}

fn pending_json(pending: &PendingInput) -> Value {
    let mut out = json!({
        "kind": pending.kind.as_str(),
        "requestId": pending.request_id,
        "label": pending.label,
    });
    if pending.kind == PendingKind::Approval {
        if let Some(detail) = &pending.detail {
            out["detail"] = json!(detail.trim());
        }
    }
    if let Some(questions) = &pending.questions {
        out["questions"] = questions.clone();
    }
    out
}

fn input_object(input: &Value) -> Result<Map<String, Value>, String> {
    match input {
        Value::Null => Ok(Map::new()),
        Value::Object(fields) => Ok(fields.clone()),
        _ => Err("input must be a JSON object".into()),
    }
}

fn absolute_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    matches!(bytes.first(), Some(b'/' | b'\\'))
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'/' | b'\\'))
}

/// In shared-folder mode no other session may be running in the checkout.
fn check_shared_blocker(
    host: &dyn SwarmHost,
    lead_id: &str,
    checkout: &str,
    doing: &str,
) -> Result<(), String> {
    let blocker = host.sessions().into_iter().find(|session| {
        session.id != lead_id && session.busy && same_checkout(session.checkout(), checkout)
    });
    match blocker {
        Some(session) => {
            let title = session.title.trim();
            Err(format!(
                "\"{}\" is still running in this checkout. Stop it before {doing} the swarm.",
                if title.is_empty() { &session.id } else { title }
            ))
        }
        None => Ok(()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwarmRefusalKind {
    MemberSession,
    MemberWorktree,
    PausedLead,
    LeadCheckoutMoved,
    SharedFolder,
}

/// Structured explanation when a running or paused Swarm blocks a user turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwarmRefusal {
    pub kind: SwarmRefusalKind,
    pub message: String,
    pub title: String,
    pub checkout_cwd: String,
    pub lead_id: String,
    pub can_switch_to_plan: bool,
}

/// Shared submission check used by both [`SwarmEngine::submission_error`] and
/// the UI's mirrored run snapshot.
pub fn submission_refusal(
    runs: &[SwarmRun],
    id: Option<&str>,
    checkout: &str,
    read_only: bool,
) -> Option<SwarmRefusal> {
    let live_run = |run: &SwarmRun| {
        matches!(run.status, SwarmStatus::Active | SwarmStatus::Paused)
            || run.members.iter().any(busy)
    };
    let live = || runs.iter().filter(|run| live_run(run));
    if let Some(id) = id {
        if let Some(run) = live().find(|run| {
            run.members
                .iter()
                .any(|entry| entry.session_id == id && entry.state != MemberState::Retired)
        }) {
            return Some(SwarmRefusal {
                kind: SwarmRefusalKind::MemberSession,
                message: "This agent is a Swarm member. Post to it on the Swarm board, or stop the swarm first.".into(),
                title: run.title.clone(),
                checkout_cwd: run.workspace.checkout_cwd.clone(),
                lead_id: run.lead_id.clone(),
                can_switch_to_plan: false,
            });
        }
    }
    if let Some((run, worktree_cwd)) = live().find_map(|run| {
        run.members.iter().find_map(|entry| {
            (entry.state != MemberState::Retired && Some(entry.session_id.as_str()) != id)
                .then_some(entry.workspace.as_ref())
                .flatten()
                .filter(|workspace| {
                    workspace.kind == "worktree"
                        && checkouts_overlap(&workspace.checkout_cwd, checkout)
                })
                .map(|workspace| (run, workspace.checkout_cwd.as_str()))
        })
    }) {
        let title = run.title.trim();
        let message = if title.is_empty() {
            format!(
                "Worktree {worktree_cwd} belongs to an active swarm member. Stop or finish the swarm before starting independent work here."
            )
        } else {
            format!(
                "Worktree {worktree_cwd} belongs to an active swarm member of \"{title}\". Stop or finish the swarm before starting independent work here."
            )
        };
        return Some(SwarmRefusal {
            kind: SwarmRefusalKind::MemberWorktree,
            message,
            title: run.title.clone(),
            checkout_cwd: worktree_cwd.to_owned(),
            lead_id: run.lead_id.clone(),
            can_switch_to_plan: false,
        });
    }
    if let Some(own) = id.and_then(|id| {
        runs.iter().find(|run| {
            run.lead_id == id && matches!(run.status, SwarmStatus::Active | SwarmStatus::Paused)
        })
    }) {
        if own.status == SwarmStatus::Paused {
            return Some(SwarmRefusal {
                kind: SwarmRefusalKind::PausedLead,
                message: "Resume or stop the swarm before sending the lead another turn.".into(),
                title: own.title.clone(),
                checkout_cwd: own.workspace.checkout_cwd.clone(),
                lead_id: own.lead_id.clone(),
                can_switch_to_plan: false,
            });
        }
        if !same_checkout(&own.workspace.checkout_cwd, checkout) {
            return Some(SwarmRefusal {
                kind: SwarmRefusalKind::LeadCheckoutMoved,
                message: "Return the lead to its checkout or stop the swarm first.".into(),
                title: own.title.clone(),
                checkout_cwd: own.workspace.checkout_cwd.clone(),
                lead_id: own.lead_id.clone(),
                can_switch_to_plan: false,
            });
        }
    }
    if !read_only {
        if let Some(run) = live().find(|run| {
            shared_folder(run)
                && Some(run.lead_id.as_str()) != id
                && checkouts_overlap(&run.workspace.checkout_cwd, checkout)
        }) {
            let title = run.title.trim();
            let path = &run.workspace.checkout_cwd;
            let message = if title.is_empty() {
                format!(
                    "An active swarm controls {path} in shared-folder mode. Stop it or switch to Plan mode before starting independent work."
                )
            } else {
                format!(
                    "Swarm \"{title}\" controls {path} in shared-folder mode. Stop it or switch to Plan mode before starting independent work."
                )
            };
            return Some(SwarmRefusal {
                kind: SwarmRefusalKind::SharedFolder,
                message,
                title: run.title.clone(),
                checkout_cwd: run.workspace.checkout_cwd.clone(),
                lead_id: run.lead_id.clone(),
                can_switch_to_plan: true,
            });
        }
    }
    None
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
