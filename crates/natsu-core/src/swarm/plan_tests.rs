//! Port of `src/features/swarm/model/plan.test.ts`.
use super::*;
use crate::swarm::preferences::ModelRef;
use std::collections::BTreeMap;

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

fn draft() -> SwarmProposal {
    let choices = choices();
    SwarmProposal::draft(
        "lead",
        "/repo",
        None,
        "Rewrite the parser",
        choices[0].clone(),
        choices,
    )
}

fn member(patch: Value) -> Value {
    let mut base = json!({
        "name": "parser",
        "role": "Owns the parser",
        "brief": "Rewrite src/parse.ts",
        "harness": "codex",
        "model": "gpt",
        "files": ["src/parse.ts"],
    });
    for (key, value) in patch.as_object().unwrap() {
        base[key] = value.clone();
    }
    base
}

fn pick(harness: &str, model: &str, name: &str, settings: &[(&str, &str)]) -> PreferenceChoice {
    PreferenceChoice {
        harness: harness.into(),
        model: model.into(),
        name: name.into(),
        model_settings: (!settings.is_empty()).then(|| {
            settings
                .iter()
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect()
        }),
    }
}

fn kinds(entries: Vec<(&str, PreferenceChoice)>) -> BTreeMap<String, PreferenceChoice> {
    entries
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

#[test]
fn validates_the_limits_the_user_picks() {
    assert_eq!(
        validate_limits(&json!({"active": 2, "turns": 80})).unwrap(),
        SwarmLimits {
            active: 2,
            turns: 80
        }
    );
    assert!(validate_limits(&json!({"active": 5, "turns": 40}))
        .unwrap_err()
        .contains("1 to 4"));
    assert!(validate_limits(&json!({"active": 2, "turns": 2}))
        .unwrap_err()
        .contains("budget"));
    assert!(validate_limits(&json!({"active": 2.5, "turns": 40})).is_err());
    assert_eq!(
        validate_limits(&json!({"active": 2.0, "turns": 40.0}))
            .unwrap()
            .turns,
        40
    );
}

#[test]
fn gives_each_file_one_owner_and_lets_members_watch_only_each_other() {
    let choices = choices();
    let both = json!([
        member(json!({})),
        member(json!({"name": "tests", "files": ["src"]}))
    ]);
    assert!(validate_swarm_members(&both, &choices, Some("/repo"))
        .unwrap_err()
        .contains("both write"));
    let ghost = json!([member(json!({"watches": ["ghost"]}))]);
    assert!(validate_swarm_members(&ghost, &choices, Some("/repo"))
        .unwrap_err()
        .contains("not another member"));
    let lead = json!([member(json!({"name": "lead"}))]);
    assert!(validate_swarm_members(&lead, &choices, None)
        .unwrap_err()
        .contains("handle"));
    let missing = json!([member(json!({"model": "missing"}))]);
    assert!(validate_swarm_members(&missing, &choices, None)
        .unwrap_err()
        .contains("catalog"));
    let asleep = json!([member(json!({"wake": false}))]);
    assert!(validate_swarm_members(&asleep, &choices, None)
        .unwrap_err()
        .contains("start at once"));
    let numeric = json!([member(json!({"harness": 5}))]);
    assert_eq!(
        validate_swarm_members(&numeric, &choices, None).unwrap_err(),
        "parser uses 5 / gpt, which is not in the available catalog"
    );
}

#[test]
fn fills_defaults_read_only_members_inferred_harness_watchers_wait() {
    let members = validate_swarm_members(
        &json!([
            member(json!({"harness": null})),
            member(json!({"name": "review", "harness": "claude", "model": "haiku", "files": [], "watches": ["parser"]})),
        ]),
        &choices(),
        Some("/repo"),
    )
    .unwrap();
    assert_eq!(members[0].harness, "codex");
    assert!(members[0].wake);
    assert!(members[0].watches.is_empty());
    assert!(members[1].files.is_empty());
    assert!(!members[1].wake);
    assert_eq!(members[1].watches, ["parser"]);
}

#[test]
fn describes_the_runtime_in_the_planning_prompt() {
    let draft = draft();
    let prompt = swarm_planning_prompt("Rewrite the parser", &draft);
    assert!(prompt.contains("final reply each turn is its post"));
    assert!(prompt.contains("at most 3 members run at once"));
    assert!(prompt.contains("<user_request>\nRewrite the parser\n</user_request>"));
    assert!(prompt.contains("its own checkout of \"/repo\""));
    assert!(prompt.contains(
        r#"<available_models>
[{"harness":"codex","model":"gpt","name":"GPT"},{"harness":"claude","model":"haiku","name":"Haiku"}]
</available_models>"#
    ));
    let mut shared = draft.clone();
    shared.isolation = Some(SwarmIsolation::Shared);
    let shared = swarm_planning_prompt("Rewrite the parser", &shared);
    assert!(shared.contains("not a Git repository with a commit"));
    assert!(!shared.contains("merge members' checkouts"));
}

#[test]
fn completes_a_tagged_response_and_keeps_an_invalid_one_for_repair() {
    let draft = draft();
    let body = json!({"title": "Parser", "summary": "One member", "members": [member(json!({}))]});
    let ready = complete_swarm_proposal(
        &draft,
        &format!("Plan:\n<natsu_proposal>{body}</natsu_proposal>"),
        None,
    );
    assert_eq!(ready.status, ProposalStatus::Ready);
    assert_eq!(ready.title, "Parser");
    assert_eq!(ready.error, None);
    assert_eq!(ready.members[0].name, "parser");
    let fenced = complete_swarm_proposal(&draft, &format!("```json\n{body}\n```"), None);
    assert_eq!(fenced.status, ProposalStatus::Ready);
    let invalid = complete_swarm_proposal(&draft, "no json here", None);
    assert_eq!(invalid.status, ProposalStatus::Invalid);
    assert_eq!(invalid.response.as_deref(), Some("no json here"));
    assert!(invalid
        .error
        .unwrap()
        .starts_with("Could not prepare the Swarm card: "));
    assert_eq!(
        complete_swarm_proposal(&draft, "", Some("Provider failed"))
            .error
            .as_deref(),
        Some("Provider failed")
    );
}

#[test]
fn never_restores_a_half_made_card_as_runnable() {
    let mut planning = draft();
    planning.status = ProposalStatus::Planning;
    assert_eq!(
        restore_swarm_proposal(planning).status,
        ProposalStatus::Invalid
    );
    let mut starting = draft();
    starting.status = ProposalStatus::Starting;
    assert_eq!(
        restore_swarm_proposal(starting).status,
        ProposalStatus::Ready
    );
}

#[test]
fn starts_without_the_card_only_where_the_mode_already_acts_without_asking() {
    for isolation in [
        Some(SwarmIsolation::Worktree),
        Some(SwarmIsolation::Shared),
        None,
    ] {
        assert!(starts_without_confirmation(Some("full-access"), isolation));
        assert!(!starts_without_confirmation(Some("supervised"), isolation));
        assert!(!starts_without_confirmation(
            Some("auto-accept-edits"),
            isolation
        ));
        assert!(!starts_without_confirmation(None, isolation));
    }
    assert!(starts_without_confirmation(
        Some("auto"),
        Some(SwarmIsolation::Worktree)
    ));
    assert!(starts_without_confirmation(Some("auto"), None));
    // In a shared folder writes land unreviewed; Auto still asks.
    assert!(!starts_without_confirmation(
        Some("auto"),
        Some(SwarmIsolation::Shared)
    ));
}

#[test]
fn leaves_the_prompt_unchanged_without_available_preferences() {
    let draft = draft();
    let baseline = swarm_planning_prompt("Rewrite the parser", &draft);
    let mut unavailable = draft.clone();
    unavailable.preferences = Some(SwarmPreferenceSnapshot {
        unavailable: Some(
            [(
                "decide".to_owned(),
                ModelRef {
                    harness: "claude".into(),
                    model: "missing".into(),
                },
            )]
            .into(),
        ),
        ..Default::default()
    });
    assert_eq!(
        swarm_planning_prompt("Rewrite the parser", &unavailable),
        baseline
    );
    assert!(!baseline.contains("<user_model_preferences>"));
    assert!(!baseline.contains("\"modelSettings\""));
}

#[test]
fn injects_role_preferences_as_guidance_and_reuses_them_on_repair() {
    let mut with_prefs = draft();
    with_prefs.preferences = Some(SwarmPreferenceSnapshot {
        kinds: kinds(vec![
            (
                "decide",
                pick("codex", "gpt", "GPT", &[("reasoning", "high")]),
            ),
            ("investigate", pick("claude", "haiku", "Haiku", &[])),
        ]),
        unavailable: Some(
            [(
                "execute".to_owned(),
                ModelRef {
                    harness: "cursor".into(),
                    model: "cursor:gone".into(),
                },
            )]
            .into(),
        ),
        ..Default::default()
    });
    let prompt = swarm_planning_prompt("Rewrite the parser", &with_prefs);
    assert!(prompt.contains("<user_model_preferences>"));
    assert!(prompt.contains("preferences, not rules"));
    assert!(prompt.contains(r#"- decision (planning, design, review, judging results): {"harness":"codex","model":"gpt","modelSettings":{"reasoning":"high"}}"#));
    assert!(prompt.contains(r#"- investigation (read-only research: reading code, docs and logs): {"harness":"claude","model":"haiku"}"#));
    assert!(!prompt.contains("cursor:gone"));
    assert!(prompt.contains("\"modelSettings\" is optional"));
    assert!(
        prompt.find("<available_models>").unwrap()
            < prompt.find("<user_model_preferences>").unwrap()
    );
    assert!(
        prompt.find("<user_model_preferences>").unwrap() < prompt.find("<user_request>").unwrap()
    );
    let mut invalid = with_prefs.clone();
    invalid.status = ProposalStatus::Invalid;
    invalid.error = Some("Invalid JSON".into());
    invalid.response = Some("oops".into());
    let repair = swarm_repair_prompt(&invalid);
    assert!(repair.contains("<user_model_preferences>"));
    assert!(repair.contains("\"reasoning\":\"high\""));
    assert!(repair.contains("Validation error: Invalid JSON"));
    assert!(repair.contains("<previous_response>\noops\n</previous_response>"));
}

#[test]
fn omits_the_model_settings_hint_without_settings() {
    let mut proposal = draft();
    proposal.preferences = Some(SwarmPreferenceSnapshot {
        kinds: kinds(vec![("execute", pick("codex", "gpt", "GPT", &[]))]),
        ..Default::default()
    });
    let prompt = swarm_planning_prompt("Rewrite the parser", &proposal);
    assert!(prompt.contains("<user_model_preferences>"));
    assert!(!prompt.contains("\"modelSettings\""));
}

#[test]
fn injects_specialty_overrides_with_precedence_guidance() {
    let mut proposal = draft();
    proposal.preferences = Some(SwarmPreferenceSnapshot {
        kinds: kinds(vec![("execute", pick("codex", "gpt", "GPT", &[]))]),
        specialties: Some(kinds(vec![
            (
                "frontend",
                pick("claude", "haiku", "Haiku", &[("effort", "high")]),
            ),
            ("backend", pick("codex", "gpt", "GPT", &[])),
        ])),
        ..Default::default()
    });
    let prompt = swarm_planning_prompt("Build dashboard and docs", &proposal);
    assert!(prompt
        .contains("By specialty (takes precedence over execution when a member's work matches):"));
    assert!(prompt.contains(r#"- frontend coding (UI, components, styling, client interactions): {"harness":"claude","model":"haiku","modelSettings":{"effort":"high"}}"#));
    assert!(prompt.contains(r#"- backend coding (business logic, APIs, data, systems code): {"harness":"codex","model":"gpt"}"#));
    assert!(prompt.contains("\"modelSettings\" is optional"));
    // Specialties follow the desktop's order: frontend before backend.
    assert!(prompt.find("frontend coding").unwrap() < prompt.find("backend coding").unwrap());
}

#[test]
fn proposals_round_trip_as_the_desktop_stores_them() {
    let mut proposal = draft();
    proposal.auto_started = Some("auto".into());
    let value = serde_json::to_value(&proposal).unwrap();
    assert_eq!(value["kind"], "swarm");
    assert_eq!(value["leadId"], "lead");
    assert_eq!(value["status"], "planning");
    assert_eq!(value["autoStarted"], "auto");
    assert!(value.get("checkoutCwd").is_none());
    let back: SwarmProposal = serde_json::from_value(value).unwrap();
    assert_eq!(back, proposal);
}
