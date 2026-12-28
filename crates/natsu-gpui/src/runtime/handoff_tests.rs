use super::*;
use natsu_core::tool::{ToolCall, ToolState};
use std::{os::unix::fs::PermissionsExt, path::PathBuf};

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn transfer(rows: &[Row]) -> Option<ToolCall> {
    rows.iter()
        .filter(|row| row.role == "tool")
        .filter_map(|row| serde_json::from_str::<ToolCall>(&row.text).ok())
        .find(ToolCall::is_handoff)
}

#[test]
fn a_provider_switch_shows_its_transfer_before_the_new_provider_answers() {
    let fixture = Fixture(std::env::temp_dir().join(format!(
        "natsu-runtime-handoff-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )));
    std::fs::create_dir_all(&fixture.0).unwrap();
    let binary = fixture.0.join("mock-provider");
    std::fs::write(
        &binary,
        r#"#!/usr/bin/env python3
import json, sys
def send(value):
    print(json.dumps(value), flush=True)
for line in sys.stdin:
    value = json.loads(line)
    method = value.get('method')
    if method == 'initialize':
        send({'id': value['id'], 'result': {}})
    elif method == 'thread/start':
        send({'id': value['id'], 'result': {'thread': {'id': 'thread'}}})
    elif method == 'turn/start':
        send({'id': value['id'], 'result': {'turn': {'id': 'turn'}}})
        send({'method': 'item/agentMessage/delta', 'params': {'itemId': 'answer', 'delta': 'Answer'}})
        send({'method': 'turn/completed', 'params': {'turn': {'status': 'completed'}}})
        break
"#,
    )
    .unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    let store = Store::open_natsu(&fixture.0.join("sessions.db")).unwrap();
    let summary = store.create("codex", fixture.0.to_str().unwrap()).unwrap();
    let session = summary.id;
    let store = Arc::new(Mutex::new(store));
    let worker_store = store.clone();
    let (updates, receive) = async_channel::bounded(64);
    let (_controls, control_rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        run_turn_using(
            TurnInput {
                control: None,
                summary,
                prompt: "Carry on".into(),
                settings: Settings {
                    text_only: true,
                    pending_provider_switch: Some(natsu_core::agent::ProviderSwitch {
                        from: "claude".into(),
                        model_label: "Opus 5.5".into(),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            },
            control_rx,
            worker_store,
            Arc::new(AtomicBool::new(false)),
            updates,
            |_| Some(binary),
        );
    });
    let mut running_seen = false;
    let final_status = loop {
        let update = receive
            .recv_blocking()
            .expect("Runtime closed before its final update");
        if let Some(tool) = transfer(&update.rows)
            && tool.state == ToolState::Running
        {
            assert_eq!(tool.summary().0, "Transferring from Opus 5.5");
            assert!(
                update.rows.iter().all(|row| row.text != "Answer"),
                "the transfer shows before the new provider answers"
            );
            running_seen = true;
        }
        if update.finished {
            break update.status;
        }
    };
    worker.join().unwrap();
    assert_eq!(final_status, "Ready");
    assert!(running_seen);
    let saved = locked(&store).unwrap().load(session).unwrap();
    let settled = transfer(&saved.rows).unwrap();
    assert_eq!(settled.state, ToolState::Completed);
    assert_eq!(settled.summary().0, "Transferred from Opus 5.5");
    assert!(saved.rows.iter().any(|row| row.text == "Answer"));
}

#[test]
fn antigravity_quota_end_turn_saves_error_row_and_emits_usage_limit() {
    let fixture = Fixture(std::env::temp_dir().join(format!(
        "natsu-runtime-agy-quota-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )));
    std::fs::create_dir_all(&fixture.0).unwrap();
    let binary = fixture.0.join("mock-agy");
    std::fs::write(
        &binary,
        r#"#!/usr/bin/env python3
import json, sys
if '--help' in sys.argv:
    print('Usage: agy acp [flags]\nRuns ACP over stdio')
    sys.exit(0)
def send(value):
    print(json.dumps(value), flush=True)
for line in sys.stdin:
    value = json.loads(line)
    method = value.get('method')
    if method == 'initialize':
        send({'jsonrpc': '2.0', 'id': value['id'], 'result': {}})
    elif method == 'session/new':
        send({'jsonrpc': '2.0', 'id': value['id'], 'result': {'sessionId': 'agy-session-1'}})
    elif method == 'session/prompt':
        for update in [
            {'sessionUpdate': 'agent_message_chunk', 'content': {'type': 'text', 'text': 'Parser done, lexer next.'}},
            {'sessionUpdate': 'tool_call', 'toolCallId': 't', 'title': 'Read', 'kind': 'read', 'status': 'completed'},
        ]:
            send({'jsonrpc': '2.0', 'method': 'session/update', 'params': {'update': update}})
        send({
            'jsonrpc': '2.0',
            'method': 'session/update',
            'params': {
                'update': {
                    'sessionUpdate': 'agent_message_chunk',
                    'content': {
                        'type': 'text',
                        'text': '\n⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 4h36m24s.\n'
                    }
                }
            }
        })
        send({'jsonrpc': '2.0', 'id': value['id'], 'result': {'stopReason': 'end_turn'}})
        break
    else:
        send({'jsonrpc': '2.0', 'id': value['id'], 'result': {}})
"#,
    )
    .unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    let store = Store::open_natsu(&fixture.0.join("sessions.db")).unwrap();
    let summary = store
        .create("antigravity", fixture.0.to_str().unwrap())
        .unwrap();
    let session = summary.id;
    let store = Arc::new(Mutex::new(store));
    let worker_store = store.clone();
    let (updates, receive) = async_channel::bounded(64);
    let (_controls, control_rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        run_turn_using(
            TurnInput {
                control: None,
                summary,
                prompt: "Continue the refactor".into(),
                settings: Settings {
                    text_only: true,
                    ..Default::default()
                },
            },
            control_rx,
            worker_store,
            Arc::new(AtomicBool::new(false)),
            updates,
            |_| Some(binary),
        );
    });
    let final_update = loop {
        let update = receive
            .recv_blocking()
            .expect("Runtime closed before its final update");
        if update.finished {
            break update;
        }
    };
    worker.join().unwrap();
    let limit = final_update.usage_limit.unwrap_or_else(|| {
        panic!(
            "quota stop must emit usage_limit (status={:?}, rows={:?})",
            final_update.status, final_update.rows
        )
    });
    assert!(limit.resets_at.is_some());
    assert!(final_update.status.contains("Individual quota reached"));
    let saved = locked(&store).unwrap().load(session).unwrap();
    let replies: Vec<_> = saved
        .rows
        .iter()
        .filter(|row| row.role == "assistant")
        .map(|row| row.text.as_str())
        .collect();
    assert_eq!(
        replies,
        ["Parser done, lexer next."],
        "only the notice is an error"
    );
    assert!(
        saved
            .rows
            .iter()
            .any(|row| row.role == "error" && row.text.contains("Individual quota reached")),
        "quota notice must be saved as an error row: {:?}",
        saved.rows
    );
}

/// Run the first message after a switch and return what the new provider got.
fn prompt_after_switch(handoff: Option<natsu_core::agent::Handoff>) -> String {
    let fixture = Fixture(std::env::temp_dir().join(format!(
        "natsu-runtime-handoff-edit-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )));
    std::fs::create_dir_all(&fixture.0).unwrap();
    let captured_prompt = fixture.0.join("captured-prompt.txt");
    let captured_path = captured_prompt.clone();
    let binary = fixture.0.join("mock-codex");
    std::fs::write(
        &binary,
        format!(
            r#"#!/usr/bin/env python3
import json, sys
def send(value):
    print(json.dumps(value), flush=True)
for line in sys.stdin:
    value = json.loads(line)
    method = value.get('method')
    if method == 'initialize':
        send({{'id': value['id'], 'result': {{}}}})
    elif method == 'thread/start':
        send({{'id': value['id'], 'result': {{'thread': {{'id': 'thread'}}}}}})
    elif method == 'turn/start':
        text = ''.join(item.get('text', '') for item in value['params'].get('input', []))
        with open({:?}, 'w') as f:
            f.write(text)
        send({{'id': value['id'], 'result': {{'turn': {{'id': 'turn'}}}}}})
        send({{'method': 'item/agentMessage/delta', 'params': {{'itemId': 'answer', 'delta': 'Resumed cleanly'}}}})
        send({{'method': 'turn/completed', 'params': {{'turn': {{'status': 'completed'}}}}}})
        break
"#,
            captured_path.to_str().unwrap()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();

    let mut store = Store::open_natsu(&fixture.0.join("sessions.db")).unwrap();
    let summary = store.create("codex", fixture.0.to_str().unwrap()).unwrap();
    let mut earlier = Transcript::default();
    earlier.begin("user");
    earlier.append("Original request");
    earlier.begin("assistant");
    earlier.append("Original progress");
    store.write_rows(summary.id, 0, &earlier.rows).unwrap();
    let store = Arc::new(Mutex::new(store));
    let worker_store = store.clone();
    let (updates, receive) = async_channel::bounded(64);
    let (_controls, control_rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        run_turn_using(
            TurnInput {
                control: None,
                summary,
                prompt: "Continue from my edited brief".into(),
                settings: Settings {
                    text_only: true,
                    handoff,
                    pending_provider_switch: Some(natsu_core::agent::ProviderSwitch {
                        from: "antigravity".into(),
                        model_label: "Antigravity".into(),
                        reason: natsu_core::agent::SwitchReason::QuotaExhausted,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            },
            control_rx,
            worker_store,
            Arc::new(AtomicBool::new(false)),
            updates,
            |_| Some(binary),
        );
    });
    loop {
        let update = receive
            .recv_blocking()
            .expect("Runtime closed before its final update");
        if update.finished {
            assert_eq!(update.status, "Ready");
            break;
        }
    }
    worker.join().unwrap();
    std::fs::read_to_string(&captured_prompt).unwrap()
}

#[test]
fn the_new_provider_gets_exactly_the_brief_the_card_showed() {
    use natsu_core::agent::{Handoff, SwitchReason};
    for (edited, reason, says) in [
        (true, SwitchReason::QuotaExhausted, "usage quota limit"),
        (false, SwitchReason::ManualSwitch, "The user switched"),
    ] {
        let prompt = prompt_after_switch(Some(Handoff {
            from: "antigravity".into(),
            brief: "Summary of parser work.".into(),
            reason,
            edited,
            ..Default::default()
        }));
        assert!(prompt.contains(says), "{prompt}");
        assert!(
            prompt.contains("<handoff>\nSummary of parser work.\n</handoff>"),
            "{prompt}"
        );
        assert!(
            prompt.contains("<user_message>\nContinue from my edited brief\n</user_message>"),
            "{prompt}"
        );
        assert!(!prompt.contains("Original progress"), "{prompt}");
    }
}

#[test]
fn a_switch_saved_without_a_card_sends_the_local_summary() {
    let prompt = prompt_after_switch(None);
    assert!(
        prompt.contains("<handoff>\n## Session so far\nUser: Original request"),
        "{prompt}"
    );
    assert!(prompt.contains("Original progress"), "{prompt}");
}

#[test]
fn a_closed_handoff_card_sends_nothing_about_the_earlier_work() {
    let prompt = prompt_after_switch(Some(natsu_core::agent::Handoff {
        from: "antigravity".into(),
        brief: "Summary of parser work.".into(),
        dismissed: true,
        ..Default::default()
    }));
    assert!(prompt.contains("Continue from my edited brief"), "{prompt}");
    for earlier in ["Summary of parser", "Original", "handoff", "Antigravity"] {
        assert!(!prompt.contains(earlier), "{earlier}: {prompt}");
    }
}
