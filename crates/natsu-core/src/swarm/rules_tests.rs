//! Port of `src/features/swarm/model/core.test.ts`.
use super::*;
use crate::swarm::preferences::{PreferenceChoice, SwarmPreferenceSnapshot};
use crate::swarm::types::{SwarmLimits, Workspace};

pub(crate) const AT: i64 = 1_000_000;

pub(crate) fn mate(name: &str) -> SwarmMember {
    SwarmMember {
        name: name.into(),
        session_id: format!("s-{name}"),
        role: format!("{name} role"),
        harness: "codex".into(),
        model: "gpt".into(),
        files: vec![format!("src/{name}")],
        scopes: vec![format!("/repo/src/{name}")],
        state: MemberState::Idle,
        ..Default::default()
    }
}

fn with(mut member: SwarmMember, patch: impl FnOnce(&mut SwarmMember)) -> SwarmMember {
    patch(&mut member);
    member
}

pub(crate) fn swarm_of(members: Vec<SwarmMember>) -> SwarmRun {
    SwarmRun {
        version: 1,
        id: "run".into(),
        lead_id: "lead-session".into(),
        title: "Parser rewrite".into(),
        goal: "Rewrite the parser".into(),
        workspace: Workspace {
            id: "repo".into(),
            project_cwd: "/repo".into(),
            checkout_cwd: "/repo".into(),
            kind: "main".into(),
            branch: None,
        },
        status: SwarmStatus::Active,
        limits: SwarmLimits {
            active: 2,
            turns: 10,
        },
        members,
        started_at: AT,
        cli: "natsu".into(),
        epoch: "e".into(),
        ..Default::default()
    }
}

fn known(names: &[&str]) -> HashSet<String> {
    names.iter().map(|name| name.to_string()).collect()
}

fn to(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| name.to_string()).collect()
}

fn post_to(run: &mut SwarmRun, from: &str, names: &[&str], text: &str) {
    add_post(run, from, &to(names), text, false, AT).unwrap();
}

fn numbers(posts: Vec<&SwarmPost>) -> Vec<u32> {
    posts.into_iter().map(|post| post.n).collect()
}

fn names(members: Vec<&SwarmMember>) -> Vec<String> {
    members
        .into_iter()
        .map(|entry| entry.name.clone())
        .collect()
}

#[test]
fn finds_only_known_mentions_not_emails_or_paths() {
    assert_eq!(
        mentions(
            "@parser please. cc mail@parser.dev, see ./@parser and @nobody; @LEAD @parser",
            &known(&["parser", "lead", "all"])
        ),
        ["parser", "lead"]
    );
}

#[test]
fn cuts_a_text_into_mentions_that_join_back_to_the_original() {
    let known = known(&["parser", "lead", "all"]);
    let text = "@parser see `@lead` and mail@parser.dev, then ping @Lead, @nobody.";
    let segments = mention_segments(text, &known);
    assert_eq!(
        segments
            .iter()
            .map(|entry| entry.text.as_str())
            .collect::<String>(),
        text
    );
    let mentioned: Vec<(String, String)> = segments
        .iter()
        .filter_map(|entry| Some((entry.text.clone(), entry.mention.clone()?)))
        .collect();
    assert_eq!(
        mentioned,
        [
            ("@parser".into(), "parser".into()),
            ("@Lead".into(), "lead".into())
        ]
    );
    assert_eq!(
        mention_segments("no one here", &known),
        [TextSegment {
            text: "no one here".into(),
            mention: None
        }]
    );
    assert!(mention_segments("", &known).is_empty());
}

#[test]
fn opens_a_round_when_the_lead_or_user_speaks_after_members() {
    let post = |n: u32, from: &str| SwarmPost {
        n,
        from: from.into(),
        text: "x".into(),
        at: AT,
        ..Default::default()
    };
    assert!(rounds(&[]).is_empty());
    let posts = [
        post(1, "lead"),
        post(2, "lead"),
        post(3, "parser"),
        post(4, "docs"),
        post(5, "user"),
        post(6, "lead"),
        post(7, "parser"),
        post(8, "lead"),
    ];
    assert_eq!(rounds(&posts), [1, 1, 1, 1, 2, 2, 2, 3]);
    assert_eq!(rounds(&[post(1, "parser"), post(2, "lead")]), [1, 2]);
}

#[test]
fn leads_an_at_name_to_the_reply_else_the_latest_earlier_post() {
    let post = |n: u32, from: &str| SwarmPost {
        n,
        from: from.into(),
        text: "x".into(),
        at: AT,
        ..Default::default()
    };
    let posts = [
        post(1, "parser"),
        post(2, "lead"),
        post(3, "parser"),
        post(4, "parser"),
    ];
    assert_eq!(jump_target(&posts, "parser", 2), Some(3));
    assert_eq!(jump_target(&posts, "parser", 4), Some(3));
    assert_eq!(jump_target(&posts, "lead", 1), Some(2));
    assert_eq!(jump_target(&posts, "docs", 2), None);
}

#[test]
fn does_not_read_code_or_longer_tokens_as_mentions() {
    let text = [
        "Installed @types/node and kept @app.route as it was.",
        "```py\n@app\ndef handler(): ...\n```",
        "The `@param` tag is documented. Over to you, @parser.",
        "@lead请看一下",
    ]
    .join("\n");
    assert_eq!(
        mentions(&text, &known(&["types", "app", "param", "lead", "parser"])),
        ["parser", "lead"]
    );
    // A shorter name before a hyphen is still a mention, as in the desktop's regex.
    assert_eq!(mentions("@foo-bar/x", &known(&["foo"])), ["foo"]);
}

#[test]
fn refuses_a_post_that_would_outgrow_what_the_swarm_can_save() {
    let mut run = swarm_of(vec![mate("parser")]);
    let long = "x".repeat(MAX_POST);
    for _ in 0..MAX_BOARD / MAX_POST {
        post_to(&mut run, "lead", &["parser"], &long);
    }
    let error = add_post(&mut run, "lead", &to(&["parser"]), "one more", false, AT).unwrap_err();
    assert!(error.contains("at most 2000000 characters"), "{error}");
}

#[test]
fn delivers_by_mention_to_all_and_to_watchers_never_back_to_the_author() {
    let mut run = swarm_of(vec![
        mate("parser"),
        with(mate("tests"), |m| m.watches = to(&["parser"])),
        mate("docs"),
    ]);
    post_to(&mut run, "parser", &["lead"], "Done with the lexer");
    post_to(&mut run, "lead", &["all"], "Everyone: rebase");
    post_to(&mut run, "docs", &["parser"], "Which API?");
    let (parser, tests, docs) = (&run.members[0], &run.members[1], &run.members[2]);
    assert_eq!(numbers(inbox(&run, parser)), [2, 3]);
    assert_eq!(numbers(inbox(&run, tests)), [1, 2]);
    assert_eq!(numbers(inbox(&run, docs)), [2]);
    assert_eq!(numbers(inbox_through(&run, parser, 2)), [2]);
}

#[test]
fn rejects_posts_to_unknown_retired_or_self_recipients() {
    let mut run = swarm_of(vec![
        mate("parser"),
        with(mate("old"), |m| m.state = MemberState::Retired),
    ]);
    let attempt = |run: &mut SwarmRun, names: &[&str], text: &str| {
        add_post(run, "parser", &to(names), text, false, AT).unwrap_err()
    };
    assert!(attempt(&mut run, &["ghost"], "x").contains("Unknown member"));
    assert!(attempt(&mut run, &["old"], "x").contains("retired"));
    assert!(attempt(&mut run, &["parser"], "x").contains("author"));
    assert!(attempt(&mut run, &[], "  ").contains("text"));
}

#[test]
fn turns_a_final_reply_into_a_post_addressed_by_its_mentions() {
    let run = swarm_of(vec![
        mate("parser"),
        mate("tests"),
        with(mate("old"), |m| m.state = MemberState::Retired),
    ]);
    let (to, _) = reply_post(
        &run,
        &run.members[0],
        "@tests the API is ready. @old @parser @lead",
    );
    assert_eq!(to, ["tests", "lead"]);
    assert!(reply_post(&run, &run.members[0], "  ")
        .1
        .contains("without a reply"));
}

#[test]
fn says_where_and_how_much_it_cut_from_a_long_reply() {
    let run = swarm_of(vec![mate("parser")]);
    let exact = "a".repeat(MAX_POST);
    assert_eq!(reply_post(&run, &run.members[0], &exact).1, exact);
    let reply = format!(
        "HEAD{} @lead {}TAIL",
        "a".repeat(15_000),
        "b".repeat(15_000)
    );
    let (to, text) = reply_post(&run, &run.members[0], &reply);
    assert!(js::len(&text) <= MAX_POST);
    assert!(text.starts_with("HEADaaa"));
    assert!(text.ends_with("bbbTAIL"));
    // The mention sat in the part that was cut; it is read from the whole reply.
    assert!(!text.contains("@lead"));
    assert_eq!(to, ["lead"]);
    let pattern =
        Regex::new(r"\n… \((\d+) characters omitted here: a post holds at most 20000\)\n").unwrap();
    let found = pattern.captures(&text).unwrap();
    let note = js::len(&found[0]);
    let omitted: usize = found[1].parse().unwrap();
    assert_eq!(omitted, js::len(&reply) - (js::len(&text) - note));
}

#[test]
fn wakes_for_mail_holds_quiet_posts_and_restarts_stopped_members_only_for_the_lead() {
    let mut run = swarm_of(vec![
        mate("parser"),
        with(mate("tests"), |m| {
            m.state = MemberState::Stopped;
            m.stopped_by = Some(StopKind::Failure);
        }),
        mate("docs"),
    ]);
    add_post(
        &mut run,
        "lead",
        &to(&["docs"]),
        "Wait for parser",
        true,
        AT,
    )
    .unwrap();
    post_to(&mut run, "parser", &["tests"], "Please rerun");
    assert!(!wanted(&run, &run.members[0]));
    assert!(!wanted(&run, &run.members[2]));
    assert!(!wanted(&run, &run.members[1]));
    // A post to everyone is not a decision to restart a stopped member.
    post_to(&mut run, "lead", &["all"], "Status?");
    assert!(!wanted(&run, &run.members[1]));
    assert!(wanted(&run, &run.members[2]));
    post_to(&mut run, "user", &["tests"], "Try again");
    assert!(wanted(&run, &run.members[1]));
    assert!(wanted(
        &run,
        &with(mate("x"), |m| m.retry = Some("resume".into()))
    ));
}

#[test]
fn delivers_a_post_that_mentions_nobody_to_watchers_without_waking_them() {
    let mut run = swarm_of(vec![
        mate("parser"),
        with(mate("review"), |m| m.watches = to(&["parser"])),
    ]);
    post_to(&mut run, "parser", &[], "No open items.");
    assert_eq!(numbers(inbox(&run, &run.members[1])), [1]);
    assert!(!wanted(&run, &run.members[1]));
    post_to(&mut run, "parser", &["lead"], "Ready for review");
    assert!(wanted(&run, &run.members[1]));
    assert_eq!(numbers(inbox(&run, &run.members[1])), [1, 2]);
}

#[test]
fn starts_the_members_waiting_longest_within_the_slots_and_the_budget() {
    let mut run = swarm_of(vec![
        mate("a"),
        mate("b"),
        mate("c"),
        with(mate("d"), |m| m.state = MemberState::Running),
    ]);
    post_to(&mut run, "lead", &["c"], "first");
    post_to(&mut run, "lead", &["b"], "second");
    post_to(&mut run, "lead", &["a"], "third");
    assert_eq!(names(next_turns(&run)), ["c"]);
    for entry in &mut run.members {
        entry.state = MemberState::Idle;
    }
    assert_eq!(names(next_turns(&run)), ["c", "b"]);
    run.turns = 9;
    assert_eq!(names(next_turns(&run)), ["c"]);
    run.turns = 10;
    assert!(next_turns(&run).is_empty());
    run.turns = 0;
    run.status = SwarmStatus::Paused;
    assert!(next_turns(&run).is_empty());
}

#[test]
fn wakes_the_lead_for_mail_events_and_a_quiet_swarm_once_per_event() {
    let mut run = swarm_of(vec![with(mate("parser"), |m| {
        m.state = MemberState::Running
    })]);
    post_to(&mut run, "parser", &[], "progress note");
    assert!(lead_wake(&run, &[]).is_none());
    post_to(&mut run, "parser", &["lead"], "Question for you");
    assert_eq!(lead_wake(&run, &[]).unwrap().mail, [2]);
    run.lead_seen = 2;
    run.members = vec![with(mate("parser"), |m| {
        m.state = MemberState::Stopped;
        m.stopped_by = Some(StopKind::Boundary);
        m.stopped_at = Some(5);
        m.note = Some("wrote README".into());
    })];
    let wake = lead_wake(&run, &[]).unwrap();
    assert_eq!(
        wake.events
            .iter()
            .map(|event| event.key.as_str())
            .collect::<Vec<_>>(),
        ["stop:parser:5"]
    );
    assert!(wake.quiet);
    let mut announced = run.clone();
    announced.announced = vec!["stop:parser:5".into()];
    assert!(lead_wake(&announced, &[]).is_none());
    let mut spent = swarm_of(vec![mate("parser")]);
    spent.turns = 10;
    assert_eq!(lead_wake(&spent, &[]).unwrap().events[0].key, "budget:10");
    let mut raised = spent.clone();
    raised.announced = vec!["budget:10".into()];
    raised.limits.turns = 30;
    assert!(lead_wake(&raised, &[]).is_none());
    assert!(quiet(&spent));
}

#[test]
fn writes_the_meter_member_turn_and_lead_wake_as_descriptions() {
    let mut run = swarm_of(vec![
        with(mate("parser"), |m| m.state = MemberState::Running),
        with(mate("tests"), |m| m.state = MemberState::Stopped),
    ]);
    run.turns = 3;
    run.board_file = Some("/tmp/board.md".into());
    post_to(&mut run, "lead", &["tests"], "Cover the lexer");
    assert_eq!(
        meter_with_memory(&run, AT + 18 * 60_000, Default::default()),
        "[swarm] turn 3/10 · running: parser · stopped: tests · board #1 · 18m"
    );
    let memory = crate::resources::MemoryUsage {
        physical_percent: Some(64),
        commit_percent: Some(96),
        kernel_pressure: None,
    };
    assert!(meter_with_memory(&run, AT, memory).ends_with("memory: RAM 64%, commit 96%"));
    let context = TurnContext {
        now: AT,
        checkout: Some("/wt/tests"),
        scratch_dir: None,
    };
    let first = member_turn(&run, &run.members[1], &context);
    assert!(first.starts_with("[swarm] turn 3/10"));
    assert!(first.contains("#1 lead → tests\nCover the lexer"));
    let envelope = Regex::new(r#"(?s)<natsu_assignment>.*You are "tests".*Goal: Rewrite the parser.*</natsu_assignment>$"#).unwrap();
    assert!(envelope.is_match(&first));
    assert!(first.contains("You write only src/tests in your own checkout /wt/tests"));
    let later_member = with(run.members[1].clone(), |m| {
        m.turns = 1;
        m.retry = Some("You were interrupted".into());
    });
    let later = member_turn(
        &run,
        &later_member,
        &TurnContext {
            now: AT,
            ..Default::default()
        },
    );
    assert!(later.contains("Natsu: You were interrupted"));
    assert!(!later.contains("Goal:"));
    assert!(later.contains("/tmp/board.md"));
    let mut answered = run.clone();
    post_to(&mut answered, "tests", &["lead"], "Done");
    let wake = lead_wake_text(&answered, &lead_wake(&answered, &[]).unwrap(), AT);
    assert!(wake.contains("Posts to you:"));
    assert!(wake.contains("#2 tests → lead\nDone"));
    assert!(board_markdown(&run).contains("### #1 lead → tests"));
    let mut shared = run.clone();
    shared.isolation = Some(SwarmIsolation::Shared);
    let now = TurnContext {
        now: AT,
        ..Default::default()
    };
    assert!(member_turn(&shared, &shared.members[0], &now).contains("in the project folder /repo"));
    let control = LeadControl {
        command: "natsu swarm",
        ..Default::default()
    };
    let runtime = lead_runtime(&shared, &control);
    assert!(runtime.contains("nothing to merge"));
    assert!(runtime.contains("add, scope,"));
    assert!(!runtime.contains("merge, steer"));
    assert!(!runtime.contains("board.preferences"));
    assert!(lead_runtime(&run, &control).contains("merge, steer"));
    let mut preferred = run.clone();
    preferred.preferences = Some(SwarmPreferenceSnapshot {
        kinds: [(
            "execute".to_owned(),
            PreferenceChoice {
                harness: "codex".into(),
                model: "gpt".into(),
                name: "GPT".into(),
                model_settings: None,
            },
        )]
        .into(),
        ..Default::default()
    });
    assert!(lead_runtime(&preferred, &control).contains("board.preferences"));
}

#[test]
fn tells_the_lead_and_every_member_where_the_work_exists_together() {
    let run = swarm_of(vec![
        mate("parser"),
        with(mate("review"), |m| {
            m.files = Vec::new();
            m.watches = to(&["parser"]);
        }),
    ]);
    let together = "The members' work exists together only in";
    let writer = member_turn(
        &run,
        &run.members[0],
        &TurnContext {
            now: AT,
            checkout: Some("/wt/parser"),
            scratch_dir: None,
        },
    );
    assert!(
        writer.contains("Yours started from the lead's checkout as it was when yours was created")
    );
    assert!(writer.contains(&format!(
        "{together} the lead's checkout, once the lead has merged it."
    )));
    let now = TurnContext {
        now: AT,
        ..Default::default()
    };
    let reader = member_turn(&run, &run.members[1], &now);
    assert!(reader
        .contains("You work in the lead's checkout, which holds only what the lead has merged"));
    assert!(reader.contains(together));
    assert!(writer.contains("A post holds 20000 characters"));
    let control = LeadControl {
        command: "natsu swarm",
        ..Default::default()
    };
    assert!(lead_runtime(&run, &control).contains(&format!(
        "{together} your checkout, once you have merged it"
    )));
    let mut shared = run.clone();
    shared.isolation = Some(SwarmIsolation::Shared);
    assert!(!member_turn(&shared, &shared.members[0], &now).contains(together));
    assert!(!lead_runtime(&shared, &control).contains(together));
}

#[test]
fn read_only_scratch_boundary_names_the_directory() {
    let run = swarm_of(vec![with(mate("review"), |m| m.files = Vec::new())]);
    let text = member_turn(
        &run,
        &run.members[0],
        &TurnContext {
            now: AT,
            checkout: None,
            scratch_dir: Some("/tmp/scratch"),
        },
    );
    assert!(text.contains(
        "you may write only in your scratch directory /tmp/scratch (TMPDIR points there)."
    ));
}

#[test]
fn runs_saved_by_the_desktop_round_trip_with_unknown_fields_and_receipt_order() {
    let raw = serde_json::json!({
        "version": 1, "id": "run", "leadId": "lead", "title": "T", "goal": "G",
        "workspace": {"id": "checkout:/repo", "projectCwd": "/repo", "checkoutCwd": "/repo", "kind": "main"},
        "status": "active", "limits": {"active": 3, "turns": 40},
        "choices": [{"harness": "codex", "model": "codex:gpt", "name": "GPT"}],
        "members": [{
            "name": "parser", "sessionId": "m1", "role": "r", "harness": "codex", "model": "codex:gpt",
            "files": ["src"], "scopes": ["/repo/src"], "watches": [], "state": "stopped",
            "seen": 2, "turns": 1, "stoppedBy": "boundary", "stoppedAt": 5, "note": "n", "future": {"x": 1}
        }],
        "posts": [{"n": 1, "from": "lead", "to": ["parser"], "text": "go", "at": 7, "quiet": true}],
        "turns": 2, "leadSeen": 1, "announced": [], "startedAt": 1, "cli": "natsu", "epoch": "e",
        "requests": "RECEIPTS",
        "isolation": "worktree", "newer": true
    });
    // Written by hand: json! would sort the receipts by key.
    let text = raw.to_string().replace(
        "\"RECEIPTS\"",
        r#"{"zeta":{"signature":"a","result":{"n":1}},"alpha":{"signature":"b","result":null}}"#,
    );
    let raw: serde_json::Value = serde_json::from_str(&text).unwrap();
    let run = SwarmRun::parse(&text).unwrap();
    assert_eq!(run.members[0].stopped_by, Some(StopKind::Boundary));
    assert!(run.posts[0].quiet);
    assert_eq!(run.requests[0].0, "zeta");
    assert_eq!(run.receipt("alpha").unwrap().signature, "b");
    let back: serde_json::Value = serde_json::from_str(&run.to_json()).unwrap();
    assert_eq!(back, raw);
    assert!(run.to_json().find("\"zeta\"").unwrap() < run.to_json().find("\"alpha\"").unwrap());
    assert!(SwarmRun::parse(r#"{"version":2,"id":"x","members":[],"posts":[]}"#).is_err());
    assert!(SwarmRun::parse("nope").is_err());
}
