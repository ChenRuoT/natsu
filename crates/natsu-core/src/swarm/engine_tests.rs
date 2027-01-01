//! Ports of the desktop's `engine.test.ts`.
use super::*;
use crate::swarm::host::Prepared;
use crate::swarm::plan::{SwarmPlanMember, DEFAULT_LIMITS};
use crate::swarm::types::{Choice, SwarmLimits};
use crate::swarm::SessionInfo;

fn choices() -> Vec<Choice> {
    vec![
        Choice {
            harness: "codex".into(),
            model: "gpt".into(),
            name: "GPT".into(),
        },
        Choice {
            harness: "claude".into(),
            model: "haiku".into(),
            name: "Haiku".into(),
        },
    ]
}

fn writer(name: &str, brief: &str, files: &[&str]) -> SwarmPlanMember {
    SwarmPlanMember {
        name: name.into(),
        role: format!("Writes {name}"),
        brief: brief.into(),
        harness: "codex".into(),
        model: "gpt".into(),
        model_settings: None,
        files: files.iter().map(|file| (*file).to_owned()).collect(),
        watches: vec![],
        wake: true,
    }
}

fn proposal() -> SwarmProposal {
    SwarmProposal {
        version: 1,
        kind: "swarm".into(),
        lead_id: "lead".into(),
        cwd: "/repo".into(),
        request: "Rewrite the parser".into(),
        author: choices()[0].clone(),
        choices: choices(),
        limits: DEFAULT_LIMITS,
        status: ProposalStatus::Ready,
        title: "Parser rewrite".into(),
        summary: "A writer and a reviewer".into(),
        members: vec![
            SwarmPlanMember {
                role: "Writes the parser".into(),
                ..writer("parser", "Rewrite src/parse.ts", &["src/parse.ts"])
            },
            SwarmPlanMember {
                name: "review".into(),
                role: "Reviews the parser".into(),
                brief: "Review what parser posts".into(),
                harness: "claude".into(),
                model: "haiku".into(),
                model_settings: None,
                files: vec![],
                watches: vec!["parser".into()],
                wake: false,
            },
        ],
        ..Default::default()
    }
}

#[derive(Default)]
struct Fake {
    sessions: HashMap<String, SessionInfo>,
    /// (session, turn id, prompt) for each turn started and not finished.
    turns: Vec<(String, String, String)>,
    fail_save: bool,
    /// Saves fail while this member is merging (a refresh after a merge).
    fail_save_merging: Option<String>,
    /// Files whose scope resolves elsewhere, as a symlink would.
    scope_alias: HashMap<String, String>,
    /// What a writer's checkout holds when its turn ends.
    changed: Vec<String>,
    /// Why its checkout cannot be checked, when it cannot.
    changes_error: Option<String>,
    /// Writers whose checkout currently holds unmerged changes.
    dirty: HashSet<String>,
    shared: bool,
    now: i64,
    ids: u32,
    calls: Vec<String>,
}

impl Fake {
    fn new() -> Self {
        Self {
            now: 1_000,
            ..Default::default()
        }
    }
    fn shared() -> Self {
        Self {
            shared: true,
            ..Self::new()
        }
    }
    fn pending(&self, session: &str) -> Vec<&str> {
        self.turns
            .iter()
            .filter(|(id, _, _)| id == session)
            .map(|(_, _, text)| text.as_str())
            .collect()
    }
    fn called(&self, call: &str) -> usize {
        self.calls.iter().filter(|entry| *entry == call).count()
    }
    fn set_session(&mut self, session: SessionInfo) {
        self.sessions.insert(session.id.clone(), session);
    }
}

fn session(id: &str, cwd: &str) -> SessionInfo {
    SessionInfo {
        id: id.into(),
        cwd: cwd.into(),
        title: id.into(),
        harness: "codex".into(),
        ..Default::default()
    }
}

impl SwarmHost for Fake {
    fn now(&self) -> i64 {
        self.now
    }
    fn new_id(&mut self) -> String {
        self.ids += 1;
        format!("id-{}", self.ids)
    }
    fn session(&self, id: &str) -> Option<SessionInfo> {
        Some(
            self.sessions
                .get(id)
                .cloned()
                .unwrap_or_else(|| session(id, "/repo")),
        )
    }
    fn sessions(&self) -> Vec<SessionInfo> {
        self.sessions.values().cloned().collect()
    }
    fn available(&self, harness: &str, model: &str) -> bool {
        choices()
            .iter()
            .any(|choice| choice.harness == harness && choice.model == model)
    }
    fn prepare(&mut self, run: &SwarmRun, member: &SwarmMember) -> Result<Prepared, String> {
        self.now += 1000;
        let workspace = if !member.files.is_empty() && !shared_folder(run) {
            Workspace {
                id: format!("wt-{}", member.name),
                project_cwd: "/repo".into(),
                checkout_cwd: format!("/wt/{}", member.name),
                kind: "worktree".into(),
                branch: None,
            }
        } else {
            run.workspace.clone()
        };
        Ok(Prepared {
            workspace,
            scratch_dir: None,
        })
    }
    fn merge(&mut self, _run: &SwarmRun, _member: &SwarmMember) -> Result<Vec<String>, String> {
        self.calls.push("merge".into());
        Ok(vec!["src/parse.ts".into()])
    }
    fn discard(
        &mut self,
        _run: &SwarmRun,
        member: &SwarmMember,
        only_if_unchanged: bool,
    ) -> Result<bool, String> {
        self.calls.push("discard".into());
        Ok(!only_if_unchanged || !self.dirty.contains(&member.name))
    }
    fn changes(&mut self, _run: &SwarmRun, _member: &SwarmMember) -> Result<Vec<String>, String> {
        self.calls.push("changes".into());
        match &self.changes_error {
            Some(error) => Err(error.clone()),
            None => Ok(self.changed.clone()),
        }
    }
    fn submit(&mut self, session_id: &str, turn_id: &str, text: &str) -> Result<(), String> {
        self.turns
            .push((session_id.into(), turn_id.into(), text.into()));
        Ok(())
    }
    fn stop(&mut self, session_id: &str) {
        self.calls.push(format!("stop:{session_id}"));
    }
    fn steer(&mut self, _session_id: &str, _text: &str) -> Result<(), String> {
        Ok(())
    }
    fn respond_approval(&mut self, session_id: &str, request_id: i64, allow: bool) {
        self.calls
            .push(format!("respond:{session_id}:{request_id}:{allow}"));
    }
    fn answer_question(&mut self, session_id: &str, request_id: i64, reply: QuestionReply) {
        self.calls
            .push(format!("answer:{session_id}:{request_id}:{reply:?}"));
    }
    fn save(&mut self, run: &SwarmRun) -> Result<(), String> {
        self.now += 1000;
        let merging = self.fail_save_merging.as_deref().is_some_and(|name| {
            run.members
                .iter()
                .any(|entry| entry.name == name && entry.state == MemberState::Merging)
        });
        if self.fail_save || merging {
            return Err("disk full".into());
        }
        Ok(())
    }
    fn list(&mut self, _lead_id: &str) -> Result<Vec<SwarmRun>, String> {
        Ok(vec![])
    }
    fn write_board(&mut self, id: &str, _text: &str) -> Result<String, String> {
        Ok(format!("/tmp/natsu-swarm-{id}/board.md"))
    }
    fn enable_control(
        &mut self,
        lead_id: &str,
        cwd: &str,
        exclusive_lead: bool,
    ) -> Result<String, String> {
        self.calls
            .push(format!("enable:{lead_id}:{cwd}:{exclusive_lead}"));
        Ok("natsu".into())
    }
    fn disable_control(&mut self, lead_id: &str) {
        self.calls.push(format!("disable:{lead_id}"));
    }
    fn scopes(&self, cwd: &str, files: &[String]) -> Result<Vec<String>, String> {
        Ok(files
            .iter()
            .map(|file| {
                let file = self.scope_alias.get(file).unwrap_or(file);
                format!("{cwd}/{file}")
            })
            .collect())
    }
    fn resolve_path(&self, path: &str) -> Result<String, String> {
        Ok(path.into())
    }
    fn isolation(&self, _cwd: &str) -> SwarmIsolation {
        if self.shared {
            SwarmIsolation::Shared
        } else {
            SwarmIsolation::Worktree
        }
    }
}

fn plan(engine: &SwarmEngine) -> &SwarmRun {
    engine.run("plan").expect("the plan runs")
}

fn finish(engine: &mut SwarmEngine, host: &mut Fake, session: &str, text: &str) {
    let index = host
        .turns
        .iter()
        .rposition(|(id, _, _)| id == session)
        .expect("a turn in flight");
    let (_, turn, _) = host.turns.remove(index);
    engine.turn_ended(host, &turn, TurnOutcome::completed(text));
}

fn act(engine: &mut SwarmEngine, host: &mut Fake, action: &str, input: Value) -> ActionResult {
    engine.act(host, "plan", action, &input)
}

fn started(proposal: SwarmProposal, mut host: Fake) -> (SwarmEngine, Fake) {
    let mut engine = SwarmEngine::new();
    engine
        .start(&mut host, "lead", "plan", &proposal)
        .expect("the swarm starts");
    (engine, host)
}

fn session_of(engine: &SwarmEngine, index: usize) -> String {
    plan(engine).members[index].session_id.clone()
}

#[test]
fn runs_a_swarm_from_briefs_to_posts_wakes_a_guarded_merge_and_finish() {
    let (mut engine, mut host) = started(proposal(), Fake::new());
    let parser = session_of(&engine, 0);
    let review = session_of(&engine, 1);
    let posts: Vec<(String, Vec<String>, bool)> = plan(&engine)
        .posts
        .iter()
        .map(|post| (post.from.clone(), post.to.clone(), post.quiet))
        .collect();
    assert_eq!(
        posts,
        vec![
            ("lead".into(), vec!["parser".into()], false),
            ("lead".into(), vec!["review".into()], true),
        ]
    );
    // Only parser starts; review waits for a post that reaches it.
    assert_eq!(host.pending(&parser).len(), 1);
    assert_eq!(host.pending(&review).len(), 0);
    assert!(host.pending(&parser)[0].contains("Rewrite src/parse.ts"));
    assert!(host.pending(&parser)[0].contains("/tmp/natsu-swarm-plan/board.md"));

    finish(
        &mut engine,
        &mut host,
        &parser,
        "The lexer is rewritten. @lead please look.",
    );
    let last = plan(&engine).posts.last().unwrap();
    assert_eq!((last.n, last.from.as_str()), (3, "parser"));
    assert_eq!(last.to, vec!["lead".to_owned()]);
    // review watches parser, so the post wakes it; the lead was mentioned.
    assert_eq!(host.pending(&review).len(), 1);
    assert!(host.pending(&review)[0].contains("#2 lead → review"));
    assert!(host.pending(&review)[0].contains("#3 parser → lead"));
    assert_eq!(host.pending("lead").len(), 1);
    assert!(host.pending("lead")[0].contains("Posts to you:"));

    let refused = act(&mut engine, &mut host, "merge", json!({"member": "parser"})).unwrap_err();
    assert!(
        refused.contains("review watches parser and has not"),
        "{refused}"
    );
    finish(&mut engine, &mut host, &review, "Looks right. @lead");
    // A closing note that mentions nobody wakes no watcher, so it does not
    // hold the merge either.
    engine
        .post(&mut host, "plan", &["parser".into()], "Anything left?")
        .unwrap();
    finish(&mut engine, &mut host, &parser, "No open items.");
    let last = plan(&engine).posts.last().unwrap();
    assert_eq!(last.from, "parser");
    assert!(last.to.is_empty());
    assert_eq!(host.pending(&review).len(), 0);
    // review is read-only: it works in the lead's checkout and has none of its own.
    let merged = act(&mut engine, &mut host, "merge", json!({"member": "parser"})).unwrap();
    assert_eq!(merged["merged"], true);
    assert_eq!(
        merged["note"],
        "/repo now holds parser's changes with everything merged before. No other member has a checkout of its own."
    );
    assert_eq!(host.called("merge"), 1);
    assert!(plan(&engine).members[0].workspace.is_none());
    assert_eq!(
        act(&mut engine, &mut host, "finish", json!({})).unwrap(),
        json!({"finished": true})
    );
    assert_eq!(plan(&engine).status, SwarmStatus::Finished);
    assert_eq!(host.called("disable:lead"), 1);
    // Members' and the lead's turns all count against the budget.
    assert!(plan(&engine).turns >= 3);
}

#[test]
fn tells_the_lead_which_checkouts_a_merge_did_not_reach() {
    let mut proposal = proposal();
    proposal.members = vec![
        proposal.members[0].clone(),
        writer("format", "Write src/format.ts", &["src/format.ts"]),
    ];
    let (mut engine, mut host) = started(proposal, Fake::new());
    let (parser, format) = (session_of(&engine, 0), session_of(&engine, 1));
    host.dirty.insert("format".into());
    finish(&mut engine, &mut host, &parser, "Parser done. @lead");
    finish(&mut engine, &mut host, &format, "Formatter done. @lead");
    let merged = act(&mut engine, &mut host, "merge", json!({"member": "parser"})).unwrap();
    assert_eq!(
        merged["note"],
        "/repo now holds parser's changes. format has a checkout created before this merge, which does not hold them."
    );
    host.dirty.remove("format");
    let merged = act(&mut engine, &mut host, "merge", json!({"member": "format"})).unwrap();
    assert_eq!(
        merged["note"],
        "/repo now holds format's changes with everything merged before. No other member has a checkout of its own."
    );
}

#[test]
fn outside_git_writers_share_the_lead_folder_and_nothing_is_merged() {
    let (mut engine, mut host) = started(proposal(), Fake::shared());
    assert_eq!(plan(&engine).isolation, Some(SwarmIsolation::Shared));
    let parser = plan(&engine).members[0].clone();
    assert_eq!(parser.workspace.as_ref().unwrap().checkout_cwd, "/repo");
    assert_eq!(
        parser.write_scopes,
        Some(vec!["/repo/src/parse.ts".to_owned()])
    );
    let prompt = host.pending(&parser.session_id)[0].to_owned();
    assert!(prompt.contains("You write only src/parse.ts in the project folder /repo"));
    assert!(prompt.contains("your writes land in the project as you make them"));
    finish(&mut engine, &mut host, &parser.session_id, "Done. @lead");
    assert!(host.pending("lead")[0].contains("the folder every writer edits"));
    let merged = act(&mut engine, &mut host, "merge", json!({"member": "parser"})).unwrap();
    assert_eq!(merged["merged"], false);
    assert_eq!(host.called("merge"), 0);
    // review watches parser and is still in its turn; finish waits for it.
    let review = session_of(&engine, 1);
    finish(&mut engine, &mut host, &review, "Fine. @lead");
    assert_eq!(
        act(&mut engine, &mut host, "finish", json!({})).unwrap(),
        json!({"finished": true})
    );
    assert_eq!(host.called("discard"), 0);
}

#[test]
fn applies_a_lead_request_once_and_rejects_unknown_fields() {
    let (mut engine, mut host) = started(proposal(), Fake::new());
    let post = json!({"to": ["review"], "text": "Start reviewing"});
    let first = engine
        .handle(&mut host, "lead", "req-1", "post", &post)
        .unwrap();
    assert_eq!(
        engine
            .handle(&mut host, "lead", "req-1", "post", &post)
            .unwrap(),
        first
    );
    assert_eq!(
        plan(&engine)
            .posts
            .iter()
            .filter(|entry| entry.text == "Start reviewing")
            .count(),
        1
    );
    let other = json!({"to": ["review"], "text": "other"});
    let error = engine
        .handle(&mut host, "lead", "req-1", "post", &other)
        .unwrap_err();
    assert!(error.contains("different input"), "{error}");
    let urgent = json!({"to": ["review"], "text": "Start reviewing", "urgent": true});
    let error = engine
        .handle(&mut host, "lead", "req-2", "post", &urgent)
        .unwrap_err();
    assert!(error.contains("Unknown post field"), "{error}");
    let error = engine
        .handle(&mut host, "lead", "req-3", "dance", &json!({}))
        .unwrap_err();
    assert!(error.starts_with("Unknown action \"dance\""), "{error}");
}

#[test]
fn stops_a_member_that_writes_outside_its_files_and_tells_the_lead() {
    let (mut engine, mut host) = started(proposal(), Fake::new());
    let parser = session_of(&engine, 0);
    engine.observe_write(&mut host, &parser, &["README.md".into()]);
    let stopped = &plan(&engine).members[0];
    assert_eq!(stopped.state, MemberState::Stopped);
    assert_eq!(stopped.stopped_by, Some(StopKind::Boundary));
    assert!(stopped.note.as_deref().unwrap().contains("README.md"));
    assert_eq!(host.called(&format!("stop:{parser}")), 1);
    assert!(host
        .pending("lead")
        .last()
        .unwrap()
        .contains("parser was stopped at a boundary"));
    // The brief it was already given does not restart it: it waits for the lead.
    assert_eq!(plan(&engine).members[0].seen, 2);
    assert_eq!(host.pending(&parser).len(), 1);
    engine
        .handle(
            &mut host,
            "lead",
            "fix",
            "post",
            &json!({"to": ["parser"], "text": "Keep to src/parse.ts"}),
        )
        .unwrap();
    assert_eq!(host.pending(&parser).len(), 2);
    assert!(host.pending(&parser)[1].contains("Keep to src/parse.ts"));
    assert!(!host.pending(&parser)[1].contains("#1 lead"));
}

#[test]
fn a_write_inside_its_scope_or_scratch_dir_keeps_it_running() {
    let (mut engine, mut host) = started(proposal(), Fake::new());
    let parser = session_of(&engine, 0);
    engine.observe_write(&mut host, &parser, &["src/parse.ts".into()]);
    engine.observe_write(&mut host, &parser, &["/wt/parser/src/parse.ts".into()]);
    assert_eq!(plan(&engine).members[0].state, MemberState::Running);
}

#[test]
fn stops_a_writer_whose_checkout_holds_changes_outside_its_files_when_its_turn_ends() {
    let (mut engine, mut host) = started(proposal(), Fake::new());
    let parser = session_of(&engine, 0);
    // No tool event reported this one: a shell command wrote it.
    host.changed = vec![
        "/wt/parser/src/parse.ts".into(),
        "/wt/parser/package.json".into(),
    ];
    finish(&mut engine, &mut host, &parser, "Done. @lead");
    assert_eq!(host.called("changes"), 1);
    let last = plan(&engine).posts.last().unwrap();
    assert_eq!(last.from, "parser");
    assert_eq!(last.to, vec!["lead".to_owned()]);
    let stopped = &plan(&engine).members[0];
    assert_eq!(
        (stopped.state, stopped.stopped_by, stopped.turns),
        (MemberState::Stopped, Some(StopKind::Boundary), 1)
    );
    assert!(
        stopped
            .note
            .as_deref()
            .unwrap()
            .contains("changes package.json, outside its files (src/parse.ts)"),
        "{:?}",
        stopped.note
    );
    assert!(host
        .pending("lead")
        .last()
        .unwrap()
        .contains("parser was stopped at a boundary"));
    let error = act(&mut engine, &mut host, "merge", json!({"member": "parser"})).unwrap_err();
    assert!(error.contains("stopped at a boundary"), "{error}");
    // The read-only reviewer has no checkout of its own to check.
    let review = session_of(&engine, 1);
    finish(&mut engine, &mut host, &review, "Seen.");
    assert_eq!(host.called("changes"), 1);
}

#[test]
fn raises_the_budget_only_by_the_users_hand_and_pauses_when_saving_fails() {
    let mut proposal = proposal();
    proposal.limits = SwarmLimits {
        active: 1,
        turns: 4,
    };
    let (mut engine, mut host) = started(proposal, Fake::new());
    engine.extend(&mut host, "plan", 20).unwrap();
    assert_eq!(plan(&engine).limits.turns, 24);
    let error = engine.extend(&mut host, "plan", 0).unwrap_err();
    assert!(error.contains("between"), "{error}");
    host.fail_save = true;
    let error = engine
        .post(&mut host, "plan", &["parser".into()], "hello")
        .unwrap_err();
    assert!(error.contains("disk full"), "{error}");
    assert_eq!(plan(&engine).status, SwarmStatus::Paused);
    assert!(plan(&engine)
        .error
        .as_deref()
        .unwrap()
        .contains("Could not save"));
    let parser = &plan(&engine).members[0];
    assert_eq!(
        (parser.state, parser.stopped_by),
        (MemberState::Stopped, Some(StopKind::Interrupt))
    );
}

#[test]
fn unlocks_the_lead_checkout_in_worktree_mode_locks_member_worktrees_and_guards_shared_folders() {
    let (engine, mut host) = started(proposal(), Fake::new());
    assert_eq!(host.called("enable:lead:/repo:false"), 1);
    host.set_session(session("outsider-lead", "/repo/src"));
    host.set_session(SessionInfo {
        worktree_cwd: Some("/wt/parser".into()),
        ..session("outsider-wt", "/repo")
    });
    // Worktree mode allows independent work in the lead checkout, while
    // keeping member worktrees strictly exclusive (even in Plan mode).
    assert_eq!(
        engine.submission_error(&host, "outsider-lead", false, false),
        None
    );
    let wt_refusal = engine
        .submission_error(&host, "outsider-wt", false, false)
        .unwrap();
    assert!(wt_refusal.message.contains("active swarm member"));
    assert_eq!(wt_refusal.checkout_cwd, "/wt/parser");
    assert_eq!(wt_refusal.lead_id, "lead");
    assert!(!wt_refusal.can_switch_to_plan);
    let wt_plan_refusal = engine
        .submission_error(&host, "outsider-wt", false, true)
        .unwrap();
    assert!(wt_plan_refusal.message.contains("active swarm member"));
    assert_eq!(engine.submission_error(&host, "lead", false, false), None);

    // Shared-folder mode keeps the lead checkout write-locked, while allowing Plan turns.
    let (shared, mut host) = started(proposal(), Fake::shared());
    assert_eq!(host.called("enable:lead:/repo:true"), 1);
    host.set_session(session("outsider-shared", "/repo/src"));
    let shared_refusal = shared
        .submission_error(&host, "outsider-shared", false, false)
        .unwrap();
    assert!(shared_refusal.message.contains("shared-folder mode"));
    assert!(shared_refusal.message.contains("/repo"));
    assert_eq!(shared_refusal.checkout_cwd, "/repo");
    assert_eq!(shared_refusal.lead_id, "lead");
    assert!(shared_refusal.can_switch_to_plan);
    assert_eq!(
        shared.submission_error(&host, "outsider-shared", false, true),
        None
    );
}

#[test]
fn reopens_a_finished_or_stopped_swarm_with_fresh_control_budget_top_up_and_preserved_members() {
    let mut proposal = proposal();
    proposal.limits = SwarmLimits {
        active: 2,
        turns: 4,
    };
    let (mut engine, mut host) = started(proposal, Fake::new());
    let (parser, review) = (session_of(&engine, 0), session_of(&engine, 1));
    finish(&mut engine, &mut host, &parser, "Done round 1. @lead");
    finish(&mut engine, &mut host, &review, "Looks good. @lead");
    act(&mut engine, &mut host, "merge", json!({"member": "parser"})).unwrap();
    act(&mut engine, &mut host, "finish", json!({})).unwrap();
    assert_eq!(plan(&engine).status, SwarmStatus::Finished);
    assert!(plan(&engine).ended_at.is_some());
    assert!(!plan(&engine).requests.is_empty());

    let epoch = plan(&engine).epoch.clone();
    let turns = plan(&engine).limits.turns;
    engine
        .reopen(
            &mut host,
            "plan",
            &["lead".into()],
            "Now add edge-case handling",
        )
        .unwrap();
    assert_eq!(plan(&engine).status, SwarmStatus::Active);
    assert_eq!(plan(&engine).ended_at, None);
    assert_ne!(plan(&engine).epoch, epoch);
    assert_eq!(plan(&engine).limits.turns, turns + 20);
    assert!(plan(&engine).requests.is_empty());
    assert_eq!(
        host.calls
            .iter()
            .filter(|call| call.starts_with("enable:"))
            .count(),
        2
    );
    assert!(host.called("stop:lead") >= 1);
    assert_eq!(plan(&engine).members[0].session_id, parser);
    assert!(host
        .pending("lead")
        .last()
        .unwrap()
        .contains("Now add edge-case handling"));

    // Stopping mid-turn and reopening resets swarm-stopped members to idle
    // without re-firing pre-stop tasks when only the lead is addressed.
    engine
        .post(&mut host, "plan", &["parser".into()], "Work on edge cases")
        .unwrap();
    assert_eq!(plan(&engine).members[0].state, MemberState::Running);
    engine.stop(&mut host, "plan");
    assert_eq!(plan(&engine).status, SwarmStatus::Stopped);
    assert!(plan(&engine).ended_at.is_some());
    let stopped = &plan(&engine).members[0];
    assert_eq!(
        (stopped.state, stopped.stopped_by, stopped.note.as_deref()),
        (
            MemberState::Stopped,
            Some(StopKind::Lead),
            Some("The swarm was stopped.")
        )
    );

    let before = host.pending(&parser).len();
    engine
        .reopen(
            &mut host,
            "plan",
            &["lead".into()],
            "Let's try another approach",
        )
        .unwrap();
    assert_eq!(plan(&engine).status, SwarmStatus::Active);
    assert_eq!(plan(&engine).ended_at, None);
    assert_eq!(plan(&engine).members[0].state, MemberState::Idle);
    // Only the lead woke; parser did not spuriously re-run the pre-stop task.
    assert_eq!(host.pending(&parser).len(), before);
    assert!(host
        .pending("lead")
        .last()
        .unwrap()
        .contains("Let's try another approach"));
}

#[test]
fn persists_preferences_on_board_and_accepts_model_settings_on_add() {
    let preferences: crate::swarm::SwarmPreferenceSnapshot = serde_json::from_value(json!({
        "kinds": {"execute": {"harness": "codex", "model": "gpt", "name": "GPT", "modelSettings": {"reasoning": "high"}}}
    }))
    .unwrap();
    let mut proposal = proposal();
    proposal.preferences = Some(preferences.clone());
    let (mut engine, mut host) = started(proposal, Fake::new());
    let board = engine
        .handle(&mut host, "lead", "b1", "board", &json!({}))
        .unwrap();
    assert_eq!(board["preferences"], json!(preferences));

    let added = engine
        .handle(
            &mut host,
            "lead",
            "add-1",
            "add",
            &json!({
                "name": "tests", "role": "Writes unit tests", "brief": "Cover edge cases",
                "harness": "codex", "model": "gpt", "modelSettings": {"reasoning": "high"},
                "files": ["tests"], "wake": false,
            }),
        )
        .unwrap();
    assert_eq!(added["name"], "tests");
    let tests = plan(&engine)
        .members
        .iter()
        .find(|entry| entry.name == "tests")
        .unwrap();
    assert_eq!(
        tests.model_settings,
        Some([("reasoning".to_owned(), "high".to_owned())].into())
    );
    let error = engine
        .handle(
            &mut host,
            "lead",
            "add-bad",
            "add",
            &json!({
                "name": "bad", "role": "Bad settings", "brief": "Should fail",
                "harness": "codex", "model": "gpt", "modelSettings": "not-an-object", "files": [],
            }),
        )
        .unwrap_err();
    assert!(error.contains("Invalid model settings"), "{error}");
}

#[test]
fn rescopes_an_idle_clean_member_and_blocks_busy_overlapping_or_dirty_rescopes() {
    let (mut engine, mut host) = started(proposal(), Fake::new());
    let parser = session_of(&engine, 0);
    let scope = |engine: &mut SwarmEngine, host: &mut Fake, id: &str, input: Value| {
        engine.handle(host, "lead", id, "scope", &input)
    };
    // Refused while running.
    let error = scope(
        &mut engine,
        &mut host,
        "sc-busy",
        json!({"member": "parser", "files": ["src/lexer.ts"]}),
    )
    .unwrap_err();
    assert!(error.contains("running"), "{error}");
    finish(&mut engine, &mut host, &parser, "Checked code.");

    // Refused while dirty.
    host.dirty.insert("parser".into());
    let error = scope(
        &mut engine,
        &mut host,
        "sc-dirty",
        json!({"member": "parser", "files": ["src/lexer.ts"]}),
    )
    .unwrap_err();
    assert!(error.contains("unmerged changes"), "{error}");

    // Allowed once clean: recycles the stale worktree and updates files and scopes.
    host.dirty.remove("parser");
    assert_eq!(
        scope(
            &mut engine,
            &mut host,
            "sc-ok",
            json!({"member": "parser", "files": ["src/lexer.ts"]})
        )
        .unwrap(),
        json!({"member": "parser", "files": ["src/lexer.ts"]})
    );
    let rescoped = &plan(&engine).members[0];
    assert_eq!(rescoped.files, vec!["src/lexer.ts".to_owned()]);
    assert_eq!(rescoped.scopes, vec!["/repo/src/lexer.ts".to_owned()]);
    assert!(rescoped.workspace.is_none() && rescoped.write_scopes.is_none());

    // Overlapping scope with another live member is rejected.
    let error = scope(
        &mut engine,
        &mut host,
        "sc-overlap",
        json!({"member": "review", "files": ["src/lexer.ts"]}),
    )
    .unwrap_err();
    assert!(error.contains("already writes"), "{error}");

    // A read-only member can become a writer, and a writer read-only.
    assert_eq!(
        scope(
            &mut engine,
            &mut host,
            "sc-promote",
            json!({"member": "review", "files": ["docs"]})
        )
        .unwrap(),
        json!({"member": "review", "files": ["docs"]})
    );
    assert_eq!(
        scope(
            &mut engine,
            &mut host,
            "sc-ro",
            json!({"member": "parser", "files": []})
        )
        .unwrap(),
        json!({"member": "parser", "files": [], "readOnly": true})
    );
    assert!(plan(&engine).members[0].files.is_empty());
}

#[test]
fn recycles_clean_idle_sibling_checkouts_on_merge_while_preserving_dirty_ones() {
    let mut proposal = proposal();
    proposal.members = vec![
        proposal.members[0].clone(),
        writer("clean", "Inspect src/clean.ts", &["src/clean.ts"]),
        writer("dirty", "Edit src/dirty.ts", &["src/dirty.ts"]),
    ];
    let (mut engine, mut host) = started(proposal, Fake::new());
    let ids: Vec<String> = (0..3).map(|index| session_of(&engine, index)).collect();
    host.dirty.insert("dirty".into());
    finish(&mut engine, &mut host, &ids[0], "Parser done. @lead");
    finish(
        &mut engine,
        &mut host,
        &ids[1],
        "Only read files, no edits. @lead",
    );
    finish(
        &mut engine,
        &mut host,
        &ids[2],
        "Edited src/dirty.ts. @lead",
    );

    let merged = act(&mut engine, &mut host, "merge", json!({"member": "parser"})).unwrap();
    assert_eq!(merged["merged"], true);
    assert_eq!(merged["refreshed"], json!(["clean"]));
    assert_eq!(
        merged["note"],
        "/repo now holds parser's changes. dirty has a checkout created before this merge, which does not hold them."
    );
    let workspace = |name: &str| {
        plan(&engine)
            .members
            .iter()
            .find(|entry| entry.name == name)
            .unwrap()
            .workspace
            .clone()
    };
    assert!(workspace("clean").is_none());
    assert!(workspace("dirty").is_some());
}

#[test]
fn reports_member_context_percent_on_board_and_rolls_request_receipts_past_500_commands() {
    let (mut engine, mut host) = started(proposal(), Fake::new());
    let parser = session_of(&engine, 0);
    host.set_session(SessionInfo {
        context_percent: Some(60.0),
        ..session(&parser, "/repo")
    });
    let board = engine
        .handle(&mut host, "lead", "b-ctx", "board", &json!({}))
        .unwrap();
    let percent = |name: &str| {
        board["members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["name"] == name)
            .unwrap()
            .get("contextPercent")
            .cloned()
    };
    assert_eq!(percent("parser"), Some(json!(60.0)));
    assert_eq!(percent("review"), None);

    // Seed 520 prior receipts; commands keep succeeding with a rolling window of 500.
    let index = engine.runs.iter().position(|run| run.id == "plan").unwrap();
    engine.runs[index].requests = (0..520)
        .map(|i| {
            (
                format!("old-{i}"),
                Receipt {
                    signature: "s".into(),
                    result: json!({"ok": true}),
                },
            )
        })
        .collect();
    let posted = engine
        .handle(
            &mut host,
            "lead",
            "req-fresh",
            "post",
            &json!({"to": ["review"], "text": "Still working past 500 commands", "quiet": true}),
        )
        .unwrap();
    assert!(posted["n"].is_u64());
    let run = plan(&engine);
    assert_eq!(run.requests.len(), 500);
    assert!(run.receipt("req-fresh").is_some());
    assert!(run.receipt("old-0").is_none());
}

#[test]
fn a_failed_lead_turn_pauses_the_swarm_and_resume_delivers_the_wake_again() {
    let (mut engine, mut host) = started(proposal(), Fake::new());
    let parser = session_of(&engine, 0);
    finish(&mut engine, &mut host, &parser, "Done. @lead");
    let index = host
        .turns
        .iter()
        .rposition(|(id, _, _)| id == "lead")
        .unwrap();
    let (_, turn, _) = host.turns.remove(index);
    let seen_before = 2;
    engine.turn_ended(&mut host, &turn, TurnOutcome::failed("rate limited"));
    assert_eq!(plan(&engine).status, SwarmStatus::Paused);
    assert_eq!(plan(&engine).error.as_deref(), Some("rate limited"));
    assert_eq!(plan(&engine).lead_seen, seen_before);
    // board still works, other actions explain the pause.
    assert!(engine
        .handle(&mut host, "lead", "b", "board", &json!({}))
        .is_ok());
    let error = engine
        .handle(
            &mut host,
            "lead",
            "p",
            "post",
            &json!({"to": "parser", "text": "hi"}),
        )
        .unwrap_err();
    assert!(
        error.starts_with("This swarm is paused: rate limited"),
        "{error}"
    );
    assert_eq!(
        engine
            .submission_error(&host, "lead", false, false)
            .map(|r| r.message),
        Some("Resume or stop the swarm before sending the lead another turn.".into())
    );

    engine.resume(&mut host, "plan").unwrap();
    assert_eq!(plan(&engine).status, SwarmStatus::Active);
    assert!(host.pending("lead").last().unwrap().contains("Done."));
}

#[test]
fn hydrate_pauses_a_run_that_was_active_when_natsu_stopped() {
    struct Saved(Fake, Vec<SwarmRun>);
    impl std::ops::Deref for Saved {
        type Target = Fake;
        fn deref(&self) -> &Fake {
            &self.0
        }
    }
    let (engine, _) = started(proposal(), Fake::new());
    let saved = plan(&engine).clone();
    let mut host = Saved(Fake::new(), vec![saved]);
    // Only `list` differs from the fake; forward the rest.
    impl SwarmHost for Saved {
        fn now(&self) -> i64 {
            self.0.now
        }
        fn session(&self, id: &str) -> Option<SessionInfo> {
            self.0.session(id)
        }
        fn sessions(&self) -> Vec<SessionInfo> {
            self.0.sessions()
        }
        fn available(&self, harness: &str, model: &str) -> bool {
            self.0.available(harness, model)
        }
        fn prepare(&mut self, run: &SwarmRun, member: &SwarmMember) -> Result<Prepared, String> {
            self.0.prepare(run, member)
        }
        fn merge(&mut self, run: &SwarmRun, member: &SwarmMember) -> Result<Vec<String>, String> {
            self.0.merge(run, member)
        }
        fn discard(
            &mut self,
            run: &SwarmRun,
            member: &SwarmMember,
            only: bool,
        ) -> Result<bool, String> {
            self.0.discard(run, member, only)
        }
        fn changes(&mut self, run: &SwarmRun, member: &SwarmMember) -> Result<Vec<String>, String> {
            self.0.changes(run, member)
        }
        fn submit(&mut self, session: &str, turn: &str, text: &str) -> Result<(), String> {
            self.0.submit(session, turn, text)
        }
        fn stop(&mut self, session: &str) {
            self.0.stop(session)
        }
        fn steer(&mut self, session: &str, text: &str) -> Result<(), String> {
            self.0.steer(session, text)
        }
        fn respond_approval(&mut self, session: &str, request: i64, allow: bool) {
            self.0.respond_approval(session, request, allow)
        }
        fn answer_question(&mut self, session: &str, request: i64, reply: QuestionReply) {
            self.0.answer_question(session, request, reply)
        }
        fn save(&mut self, run: &SwarmRun) -> Result<(), String> {
            self.0.save(run)
        }
        fn list(&mut self, _lead: &str) -> Result<Vec<SwarmRun>, String> {
            Ok(std::mem::take(&mut self.1))
        }
        fn enable_control(
            &mut self,
            lead: &str,
            cwd: &str,
            exclusive: bool,
        ) -> Result<String, String> {
            self.0.enable_control(lead, cwd, exclusive)
        }
        fn disable_control(&mut self, lead: &str) {
            self.0.disable_control(lead)
        }
        fn write_board(&mut self, id: &str, text: &str) -> Result<String, String> {
            self.0.write_board(id, text)
        }
    }
    let mut fresh = SwarmEngine::new();
    fresh.hydrate(&mut host, "lead").unwrap();
    let run = fresh.run("plan").unwrap();
    assert_eq!(run.status, SwarmStatus::Paused);
    assert_eq!(
        run.error.as_deref(),
        Some("Natsu stopped while the swarm was active.")
    );
    assert_eq!(run.members[0].state, MemberState::Stopped);
    assert_eq!(run.members[0].stopped_by, Some(StopKind::Interrupt));
    assert!(run.members[0].retry.is_some());
    assert_eq!(host.called("disable:lead"), 1);
    // A second hydrate does not load again.
    fresh.hydrate(&mut host, "lead").unwrap();
    assert_eq!(fresh.runs().len(), 1);
}

#[test]
fn the_lead_answers_a_member_approval_and_question() {
    use crate::swarm::{PendingInput, PendingKind};
    let (mut engine, mut host) = started(proposal(), Fake::new());
    let parser = session_of(&engine, 0);
    host.set_session(SessionInfo {
        pending: Some(PendingInput {
            kind: PendingKind::Approval,
            request_id: 7,
            label: "Run npm test".into(),
            detail: Some("npm test".into()),
            questions: None,
        }),
        ..session(&parser, "/repo")
    });
    engine.sync(&mut host);
    assert!(host
        .pending("lead")
        .last()
        .unwrap()
        .contains("parser needs an approval (requestId 7): Run npm test"));
    let error = engine
        .handle(
            &mut host,
            "lead",
            "r0",
            "respond",
            &json!({"member": "parser", "requestId": 3, "decision": "allow"}),
        )
        .unwrap_err();
    assert!(error.starts_with("Stale requestId"), "{error}");
    engine
        .handle(
            &mut host,
            "lead",
            "r1",
            "respond",
            &json!({"member": "parser", "requestId": 7, "decision": "allow"}),
        )
        .unwrap();
    assert_eq!(host.called(&format!("respond:{parser}:7:true")), 1);

    host.set_session(SessionInfo {
        pending: Some(PendingInput {
            kind: PendingKind::Question,
            request_id: 8,
            label: "Which parser?".into(),
            detail: None,
            questions: Some(json!([{"id": "q", "options": [{"id": "pratt"}, {"id": "peg"}]}])),
        }),
        ..session(&parser, "/repo")
    });
    let error = engine
        .handle(
            &mut host,
            "lead",
            "a0",
            "answer",
            &json!({"member": "parser", "requestId": 8, "answers": {"q": ["lr"]}}),
        )
        .unwrap_err();
    assert!(error.contains("Unknown option for \"q\": lr"), "{error}");
    let answered = engine
        .handle(
            &mut host,
            "lead",
            "a1",
            "answer",
            &json!({"member": "parser", "requestId": 8, "answers": {"q": ["pratt"]}}),
        )
        .unwrap();
    assert_eq!(answered, json!({"answered": true}));
}

#[test]
fn deleting_a_lead_drops_its_swarms_and_deleting_a_member_retires_it() {
    let (mut engine, mut host) = started(proposal(), Fake::new());
    let review = session_of(&engine, 1);
    engine
        .delete_session(&mut host, &review, || Ok(()))
        .unwrap();
    // A member's delete stops the swarm it belongs to, then retires it.
    assert_eq!(plan(&engine).members[1].state, MemberState::Retired);
    engine.delete_session(&mut host, "lead", || Ok(())).unwrap();
    assert!(engine.run("plan").is_none());
}

#[test]
fn the_lead_prompt_describes_the_runtime_while_it_leads() {
    let (engine, host) = started(proposal(), Fake::new());
    let prompt = engine.prompt(&host, "lead", "Go on");
    assert!(prompt.starts_with("Go on\n\n"));
    assert!(prompt.contains("natsu_swarm MCP tool"), "{prompt}");
    assert_eq!(engine.control("lead").map(|(cli, _)| cli), Some("natsu"));
    assert!(engine.leads("lead"));
    assert_eq!(engine.prompt(&host, "other", "Go on"), "Go on");
}

#[test]
fn start_refuses_writers_whose_resolved_scopes_meet() {
    let mut proposal = proposal();
    proposal.members = vec![
        writer("parser", "Rewrite src", &["src"]),
        writer("linker", "Rewrite lib", &["lib"]),
    ];
    let mut host = Fake::new();
    // `lib` is a link to `src`: the plan's scopes differ, the resolved ones
    // are the same folder.
    host.scope_alias.insert("lib".into(), "src".into());
    let mut engine = SwarmEngine::new();
    let error = engine
        .start(&mut host, "lead", "plan", &proposal)
        .unwrap_err();
    assert_eq!(
        error,
        "parser and linker would both write lib. Each file has one owner."
    );
    assert!(engine.run("plan").is_none());
    assert_eq!(host.called("enable:lead:/repo:false"), 0);
}

#[test]
fn a_merge_is_recorded_when_refreshing_another_checkout_cannot_be_saved() {
    let mut proposal = proposal();
    proposal.members = vec![
        proposal.members[0].clone(),
        writer("clean", "Inspect src/clean.ts", &["src/clean.ts"]),
    ];
    let (mut engine, mut host) = started(proposal, Fake::new());
    let ids: Vec<String> = (0..2).map(|index| session_of(&engine, index)).collect();
    finish(&mut engine, &mut host, &ids[0], "Parser done. @lead");
    finish(&mut engine, &mut host, &ids[1], "Only read. @lead");
    host.fail_save_merging = Some("clean".into());

    let merged = engine
        .handle(
            &mut host,
            "lead",
            "m-1",
            "merge",
            &json!({"member": "parser"}),
        )
        .unwrap();
    assert_eq!(merged["merged"], true);
    assert!(merged.get("refreshed").is_none());
    let run = plan(&engine);
    // The failed save paused the swarm, but the merged member is settled
    // and the request is answered from its receipt on retry.
    assert_eq!(run.status, SwarmStatus::Paused);
    let parser = member(run, "parser").unwrap();
    assert_eq!(parser.state, MemberState::Idle);
    assert!(parser.workspace.is_none());
    let clean = member(run, "clean").unwrap();
    assert_eq!(clean.state, MemberState::Idle);
    assert!(clean.workspace.is_some());
    assert_eq!(
        run.receipt("m-1").map(|receipt| &receipt.result),
        Some(&merged)
    );
    assert_eq!(host.called("merge"), 1);
    let again = engine
        .handle(
            &mut host,
            "lead",
            "m-1",
            "merge",
            &json!({"member": "parser"}),
        )
        .unwrap();
    assert_eq!(again, merged);
    assert_eq!(host.called("merge"), 1);
}

/// The owner's M4 manual check: a writer whose files are `src` edits
/// README.md in its worktree because the user asked it to on the board.
fn readme_swarm() -> (SwarmEngine, Fake, String) {
    let mut proposal = proposal();
    proposal.members = vec![writer("coder", "Work in src", &["src"])];
    let (mut engine, mut host) = started(proposal, Fake::new());
    let coder = session_of(&engine, 0);
    finish(&mut engine, &mut host, &coder, "Ready. @lead");
    assert_eq!(plan(&engine).members[0].state, MemberState::Idle);
    finish(&mut engine, &mut host, "lead", "Noted.");
    // The user's post to it starts its next turn.
    engine
        .post(
            &mut host,
            "plan",
            &["coder".into()],
            "Please edit README.md too",
        )
        .unwrap();
    assert_eq!(host.pending(&coder).len(), 1);
    (engine, host, coder)
}

#[test]
fn an_out_of_scope_readme_edit_stops_the_member_at_turn_end_and_its_merge_is_refused() {
    let (mut engine, mut host, coder) = readme_swarm();
    host.changed = vec!["/wt/coder/src/lib.rs".into(), "/wt/coder/README.md".into()];
    finish(
        &mut engine,
        &mut host,
        &coder,
        "README updated as asked. @lead",
    );
    let stopped = &plan(&engine).members[0];
    assert_eq!(
        (stopped.state, stopped.stopped_by),
        (MemberState::Stopped, Some(StopKind::Boundary))
    );
    assert!(
        stopped
            .note
            .as_deref()
            .unwrap()
            .contains("changes README.md, outside its files (src)"),
        "{:?}",
        stopped.note
    );
    // Its reply is still posted, and the lead hears why it stopped.
    assert_eq!(plan(&engine).posts.last().unwrap().from, "coder");
    assert!(host
        .pending("lead")
        .iter()
        .any(|prompt| prompt.contains("coder was stopped at a boundary")));
    let refused = act(&mut engine, &mut host, "merge", json!({"member": "coder"})).unwrap_err();
    assert!(refused.contains("stopped at a boundary"), "{refused}");
    let forced = act(
        &mut engine,
        &mut host,
        "merge",
        json!({"member": "coder", "force": true}),
    )
    .unwrap_err();
    assert!(forced.contains("stopped at a boundary"), "{forced}");
    assert_eq!(host.called("merge"), 0);
}

#[test]
fn a_checkout_natsu_cannot_check_stops_the_member_instead_of_leaving_it_idle() {
    let (mut engine, mut host, coder) = readme_swarm();
    host.changes_error = Some(
        "The worker branch moved while this task was running. The worker worktree was kept for manual review."
            .into(),
    );
    finish(
        &mut engine,
        &mut host,
        &coder,
        "Committed the README change. @lead",
    );
    let stopped = &plan(&engine).members[0];
    assert_eq!(
        (stopped.state, stopped.stopped_by),
        (MemberState::Stopped, Some(StopKind::Boundary))
    );
    let note = stopped.note.as_deref().unwrap();
    assert!(note.contains("could not check its checkout"), "{note}");
    assert!(note.contains("branch moved"), "{note}");
    assert!(act(&mut engine, &mut host, "merge", json!({"member": "coder"})).is_err());
    assert_eq!(host.called("merge"), 0);
}

#[test]
fn a_failed_turn_that_wrote_outside_its_files_stops_at_its_boundary() {
    let (mut engine, mut host, coder) = readme_swarm();
    host.changed = vec!["/wt/coder/README.md".into()];
    let index = host
        .turns
        .iter()
        .rposition(|(id, _, _)| id == &coder)
        .unwrap();
    let (_, turn, _) = host.turns.remove(index);
    engine.turn_ended(&mut host, &turn, TurnOutcome::failed("Rate limited"));
    let stopped = &plan(&engine).members[0];
    assert_eq!(stopped.stopped_by, Some(StopKind::Boundary));
    assert!(stopped.note.as_deref().unwrap().contains("README.md"));
    assert!(act(&mut engine, &mut host, "merge", json!({"member": "coder"})).is_err());
    // Without a stray change a failure stays a failure.
    let (mut engine, mut host, coder) = readme_swarm();
    let index = host
        .turns
        .iter()
        .rposition(|(id, _, _)| id == &coder)
        .unwrap();
    let (_, turn, _) = host.turns.remove(index);
    engine.turn_ended(&mut host, &turn, TurnOutcome::failed("Rate limited"));
    let stopped = &plan(&engine).members[0];
    assert_eq!(stopped.stopped_by, Some(StopKind::Failure));
    assert_eq!(stopped.note.as_deref(), Some("Rate limited"));
}

#[test]
fn a_shared_folder_writer_is_checked_through_its_tool_writes() {
    let mut proposal = proposal();
    proposal.members = vec![writer("coder", "Work in src", &["src"])];
    let (mut engine, mut host) = started(proposal, Fake::shared());
    let coder = session_of(&engine, 0);
    // Shared folders have no checkout of their own to compare.
    engine.observe_write(&mut host, &coder, &["src/lib.rs".into()]);
    assert_eq!(plan(&engine).members[0].state, MemberState::Running);
    engine.observe_write(&mut host, &coder, &["/repo/README.md".into()]);
    let stopped = &plan(&engine).members[0];
    assert_eq!(
        (stopped.state, stopped.stopped_by),
        (MemberState::Stopped, Some(StopKind::Boundary))
    );
    let note = stopped.note.as_deref().unwrap();
    assert!(
        note.contains("it wrote /repo/README.md, outside its files (src)"),
        "{note}"
    );
    assert!(
        note.contains("What it wrote stays in the folder."),
        "{note}"
    );
    assert_eq!(host.called(&format!("stop:{coder}")), 1);
    // The turn's late end does not undo the stop.
    finish(&mut engine, &mut host, &coder, "Done. @lead");
    assert_eq!(
        plan(&engine).members[0].stopped_by,
        Some(StopKind::Boundary)
    );
    assert_eq!(host.called("changes"), 0);
}
