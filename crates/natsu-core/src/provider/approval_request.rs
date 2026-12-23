//! What an approval lets the agent do, in full, from the provider's own
//! request. The card on the desktop shows a tool as the transcript does, which
//! may be shortened or retitled; whoever decides away from it (a phone) sees
//! this instead, and may allow nothing without it. Follows the host's
//! `approvalRequest.ts`.
use serde_json::{Map, Value};

/// Codex's own bookkeeping, which says nothing about what will run.
const CODEX_IDS: &[&str] = &[
    "threadId",
    "turnId",
    "itemId",
    "approvalId",
    "callId",
    "conversationId",
    "startedAtMs",
    "availableDecisions",
    "commandActions",
    "proposedExecpolicyAmendment",
    "proposedNetworkPolicyAmendments",
];

fn present(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(text) => !text.trim().is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
        _ => true,
    }
}

/// Spells out characters that make text read differently from what runs:
/// controls, bidi overrides and zero-width marks.
fn visible(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.replace("\r\n", "\n").chars() {
        match c {
            '\n' | '\t' => out.push(c),
            '\0'..='\u{1f}'
            | '\u{7f}'..='\u{9f}'
            | '\u{ad}'
            | '\u{61c}'
            | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}'
            | '\u{feff}' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// Every field of a request: a command first and bare, then the file it is
/// about, then the rest by name, so nothing that changes what runs is left out.
pub(super) fn describe(input: &Value) -> Option<String> {
    let text = match input {
        Value::String(text) => text.clone(),
        Value::Object(fields) => {
            let rank = |key: &str| match key {
                "command" => 0,
                "file_path" | "filePath" | "path" => 1,
                _ => 2,
            };
            let mut fields: Vec<_> = fields.iter().filter(|(_, value)| present(value)).collect();
            fields.sort_by_key(|(key, _)| rank(key));
            fields
                .into_iter()
                .map(|(key, value)| {
                    let text = match value {
                        Value::String(text) if key == "command" => return text.clone(),
                        Value::String(text) => text.clone(),
                        value => serde_json::to_string_pretty(value).unwrap_or_default(),
                    };
                    let gap = if text.contains('\n') { '\n' } else { ' ' };
                    format!("{key}:{gap}{text}")
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
        value if present(value) => serde_json::to_string_pretty(value).ok()?,
        _ => return None,
    };
    let text = visible(&text);
    (!text.trim().is_empty()).then_some(text)
}

/// A Codex request. A file change only cites its item, whose `changes` say
/// what it is.
pub(super) fn codex(method: &str, request: &Value, changes: Option<&Value>) -> Option<String> {
    let mut input: Map<String, Value> = request
        .as_object()?
        .iter()
        .filter(|(key, _)| !CODEX_IDS.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    if method.contains("fileChange") {
        input.insert("changes".into(), changes.filter(|c| present(c))?.clone());
    }
    // A reason or folder alone does not say what would be allowed.
    [
        "command",
        "permissions",
        "networkApprovalContext",
        "fileChanges",
        "changes",
    ]
    .iter()
    .any(|key| input.get(*key).is_some_and(present))
    .then(|| describe(&Value::Object(input)))
    .flatten()
}

/// The parts of an ACP tool call that say what it will do. Its diffs are kept
/// beside a raw input, which may name only the file.
pub(super) fn acp_input(tool: &Value) -> Map<String, Value> {
    let raw = ["rawInput", "raw_input", "input"]
        .iter()
        .map(|key| &tool[*key])
        .find(|value| !value.is_null());
    let mut input = match raw {
        Some(Value::Object(fields)) => fields.clone(),
        Some(value) if present(value) => Map::from_iter([("input".to_owned(), value.clone())]),
        _ => Map::new(),
    };
    if tool["command"].is_string() && !input.get("command").is_some_and(present) {
        input.insert("command".into(), tool["command"].clone());
    }
    let changes: Vec<Value> = tool["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|part| part["type"] == "diff")
        .map(|part| {
            serde_json::json!({
                "path": part["path"], "before": part["oldText"], "after": part["newText"],
            })
        })
        .collect();
    if !changes.is_empty() {
        input.insert("changes".into(), Value::Array(changes));
    }
    input.retain(|_, value| present(value));
    input
}

/// An OpenCode permission. Its patterns are what "allow" would match; only the
/// metadata says what the tool was given.
pub(super) fn opencode(permission: &Value) -> Option<String> {
    let mut input = permission["metadata"].as_object()?.clone();
    if !["input", "command", "diff"]
        .iter()
        .any(|key| input.get(*key).is_some_and(present))
    {
        return None;
    }
    for key in ["patterns", "resources"] {
        if present(&permission[key]) {
            input.insert(key.into(), permission[key].clone());
        }
    }
    describe(&Value::Object(input))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_request_names_every_field_and_spells_out_hidden_characters() {
        let shown = describe(&json!({
            "timeout": 5, "command": "rm \u{202e}x", "description": "", "env": {"A": "b"},
        }))
        .unwrap();
        assert!(shown.starts_with("rm \\u202ex\n"), "{shown}");
        assert!(shown.contains("timeout: 5") && shown.contains("\"A\": \"b\""));
        assert!(!shown.contains("description"));
        assert_eq!(describe(&json!({})), None);
        assert_eq!(describe(&json!("  ")), None);
    }

    #[test]
    fn codex_requests_need_what_they_would_do() {
        let method = "item/commandExecution/requestApproval";
        let request = json!({"itemId":"i","command":"npm test","cwd":"/repo",
            "additionalPermissions":{"network":true}});
        let shown = codex(method, &request, None).unwrap();
        assert!(shown.starts_with("npm test\n") && shown.contains("network"));
        assert!(!shown.contains("itemId"));
        let vague = json!({"reason":"needs it","cwd":"/repo"});
        assert_eq!(codex(method, &vague, None), None);
        let method = "item/fileChange/requestApproval";
        assert_eq!(
            codex(method, &json!({"itemId":"i","reason":"x"}), None),
            None
        );
        let moved = json!([{"path":"a","kind":{"type":"update","move_path":"b"},"diff":""}]);
        let shown = codex(method, &json!({"itemId":"i"}), Some(&moved)).unwrap();
        assert!(shown.contains("move_path"));
    }

    #[test]
    fn acp_and_opencode_requests_are_not_taken_from_labels() {
        assert!(acp_input(&json!({"title":"Edit a file","toolCallId":"t"})).is_empty());
        let input = acp_input(&json!({"rawInput":{"path":"a.rs"},
            "content":[{"type":"diff","path":"a.rs","oldText":"x","newText":"y"}]}));
        assert_eq!(input["changes"][0]["after"], "y");
        let vague = json!({"permission":"edit","patterns":["*"],"metadata":{"filepath":"a"}});
        assert_eq!(opencode(&vague), None);
        let clear = json!({"patterns":["ls *"],"metadata":{"command":"ls -la"}});
        assert!(opencode(&clear).unwrap().starts_with("ls -la\npatterns:"));
    }
}
