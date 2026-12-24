//! What a Claude turn's subagents used. The CLI's `result` covers only the main
//! conversation, and its running totals mix the subagents of every turn since
//! the session began, so the usage comes from the logs the subagents write.
use crate::agent::{SubagentUsage, TurnMetrics};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

/// The requests that the subagents of `session` sent since `since` (Unix ms),
/// by model. `home` is the account's Claude directory.
pub fn claude(home: &Path, session: &str, since: u64) -> Vec<SubagentUsage> {
    // The id becomes part of a path.
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
    if session.is_empty() || !session.chars().all(plain) {
        return Vec::new();
    }
    let projects = std::fs::read_dir(home.join("projects"));
    let projects = projects.into_iter().flatten().flatten();
    let projects: Vec<_> = projects.map(|entry| entry.path()).collect();
    let mut logs = Vec::new();
    for project in &projects {
        agent_logs(&project.join(session).join("subagents"), since, &mut logs);
    }
    let mut requests = BTreeMap::new();
    for log in &logs {
        read_requests(log, &mut requests);
    }
    requests.retain(|_, request| request.at >= since as i64);
    if requests.is_empty() {
        return Vec::new();
    }
    // A forked agent's log opens with a copy of the conversation it left.
    for project in &projects {
        for id in message_ids(&project.join(format!("{session}.jsonl"))) {
            requests.remove(&id);
        }
    }
    let mut used = Vec::new();
    for request in requests.values() {
        SubagentUsage::add(&mut used, Some(&request.model), request.metrics);
    }
    used
}

struct Request {
    at: i64,
    model: String,
    metrics: TurnMetrics,
}

/// `agent-*.jsonl` files changed since `since`; workflows keep theirs in
/// folders of their own.
fn agent_logs(dir: &Path, since: u64, logs: &mut Vec<PathBuf>) {
    let since_time = UNIX_EPOCH + Duration::from_millis(since);
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            agent_logs(&entry.path(), since, logs);
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let changed = entry.metadata().and_then(|meta| meta.modified());
        if name.starts_with("agent-")
            && name.ends_with(".jsonl")
            && changed.is_ok_and(|changed| changed >= since_time)
        {
            logs.push(entry.path());
        }
    }
}

fn assistant_lines(log: &Path) -> impl Iterator<Item = String> {
    let lines = File::open(log)
        .ok()
        .map(|file| BufReader::new(file).lines());
    lines
        .into_iter()
        .flatten()
        .map_while(Result::ok)
        .filter(|line| line.contains(r#""type":"assistant""#))
}

/// Add a log's requests by message id. Every row of a message repeats its
/// usage, and agents forked from one another repeat whole messages.
fn read_requests(log: &Path, requests: &mut BTreeMap<String, Request>) {
    for line in assistant_lines(log) {
        let Ok(row) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let message = &row["message"];
        let at = row["timestamp"]
            .as_str()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok());
        // `<synthetic>` rows are the CLI's own notices, not requests.
        let (Some(at), Some(id), Some(model), true) = (
            at.map(|at| at.timestamp_millis()),
            message["id"].as_str(),
            message["model"].as_str().filter(|id| !id.starts_with('<')),
            message["usage"].is_object(),
        ) else {
            continue;
        };
        let count = |key: &str| message["usage"][key].as_u64().unwrap_or(0);
        let first = requests.get(id).map_or(at, |known| known.at.min(at));
        requests.insert(
            id.into(),
            Request {
                at: first,
                model: model.into(),
                metrics: TurnMetrics {
                    input_tokens: count("input_tokens"),
                    output_tokens: count("output_tokens"),
                    cache_read_tokens: count("cache_read_input_tokens"),
                    cache_write_tokens: count("cache_creation_input_tokens"),
                    cache_hit_percent: None,
                },
            },
        );
    }
}

/// The ids of the main conversation's messages. Its log can be large, so its
/// rows are not parsed.
fn message_ids(log: &Path) -> HashSet<String> {
    const KEY: &str = r#""id":"msg_"#;
    assistant_lines(log)
        .filter_map(|line| {
            let id = &line[line.find(KEY)? + r#""id":""#.len()..];
            Some(id[..id.find('"')?].to_owned())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SESSION: &str = "0a1b-session";
    /// In the past, so files written now count as changed since.
    const SINCE: u64 = 1_700_000_000_000;

    fn row(id: &str, model: &str, second: i64, output: u64) -> String {
        let at = chrono::DateTime::from_timestamp_millis(SINCE as i64 + second * 1000).unwrap();
        json!({"type":"assistant","timestamp":at.to_rfc3339(),"message":{"id":id,"model":model,
            "usage":{"input_tokens":2,"output_tokens":output,"cache_read_input_tokens":30,
                "cache_creation_input_tokens":4}}})
        .to_string()
    }

    fn write(path: PathBuf, rows: &[String]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, rows.join("\n")).unwrap();
    }

    #[test]
    fn a_turn_counts_each_request_of_its_subagents_once() {
        let home = tempfile::tempdir().unwrap();
        let project = home.path().join("projects").join("E--repo");
        let agents = project.join(SESSION).join("subagents");
        write(
            project.join(format!("{SESSION}.jsonl")),
            &[row("msg_main", "claude-opus-5-5", 1, 1000)],
        );
        write(
            agents.join("agent-a.jsonl"),
            &[
                row("msg_before", "claude-haiku-5-5", -5, 1000),
                // Two rows of one message, then the CLI's own notice.
                row("msg_a", "claude-haiku-5-5", 2, 10),
                row("msg_a", "claude-haiku-5-5", 3, 10),
                row("msg_note", "<synthetic>", 3, 1000),
                "{\"type\":\"assistant\", cut off".into(),
            ],
        );
        write(
            agents.join("workflows/wf_1/agent-b.jsonl"),
            &[
                // A fork repeats what it was started from.
                row("msg_main", "claude-opus-5-5", 1, 1000),
                row("msg_a", "claude-haiku-5-5", 2, 10),
                row("msg_b", "claude-haiku-5-5", 4, 5),
                row("msg_c", "claude-sonnet-5-5", 5, 7),
            ],
        );
        write(
            agents.join("workflows/wf_1/journal.jsonl"),
            &[row("msg_journal", "claude-haiku-5-5", 4, 1000)],
        );
        let used = |input, output, read, write| TurnMetrics {
            input_tokens: input,
            output_tokens: output,
            cache_read_tokens: read,
            cache_write_tokens: write,
            cache_hit_percent: None,
        };
        assert_eq!(
            claude(home.path(), SESSION, SINCE),
            [
                SubagentUsage {
                    model: Some("claude-haiku-5-5".into()),
                    metrics: used(4, 15, 60, 8),
                },
                SubagentUsage {
                    model: Some("claude-sonnet-5-5".into()),
                    metrics: used(2, 7, 30, 4),
                },
            ]
        );
    }

    #[test]
    fn a_turn_without_subagent_logs_used_nothing() {
        let home = tempfile::tempdir().unwrap();
        assert!(claude(home.path(), SESSION, SINCE).is_empty());
        let project = home.path().join("projects").join("E--repo");
        write(
            project.join("other/subagents/agent-a.jsonl"),
            &[row("msg_a", "claude-haiku-5-5", 2, 10)],
        );
        for id in [SESSION, "", "..", "../E--repo/other"] {
            assert!(claude(home.path(), id, SINCE).is_empty(), "{id}");
        }
    }
}
