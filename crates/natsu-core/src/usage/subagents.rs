//! What a Claude turn's subagents used. The CLI's `result` covers only the main
//! conversation, and its running totals mix the subagents of every turn since
//! the session began, so the usage comes from the logs the subagents write.
use crate::agent::{SubagentUsage, TurnMetrics};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// How many main logs are remembered between turns.
const MAX_MAIN_LOGS: usize = 64;
/// How many bytes before the read position must still be the same for the rest
/// of a main log to count as appended.
const TAIL: usize = 4096;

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
    // The session can have logs in several projects, so all of them count.
    for project in &projects {
        remove_main_messages(&project.join(format!("{session}.jsonl")), &mut requests);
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
                    ..Default::default()
                },
            },
        );
    }
}

/// The id of the message in a row of the main conversation. Its log can be
/// large, so its rows are not parsed.
fn message_id(row: &str) -> Option<&str> {
    const KEY: &str = r#""id":"msg_"#;
    if !row.contains(r#""type":"assistant""#) {
        return None;
    }
    let id = &row[row.find(KEY)? + r#""id":""#.len()..];
    Some(&id[..id.find('"')?])
}

/// Remove the main conversation's messages in `log` from `requests`.
fn remove_main_messages(log: &Path, requests: &mut BTreeMap<String, Request>) {
    let Ok(mut file) = File::open(log) else {
        return;
    };
    let known = main_log(log);
    let mut known = known.lock().unwrap_or_else(PoisonError::into_inner);
    let unfinished = known.read(&mut file);
    requests.retain(|id, _| !known.ids.contains(id) && unfinished.as_ref() != Some(id));
}

/// What is known of the main log at `path`. Each log has a lock of its own, so
/// reading a large one holds up no other session.
fn main_log(path: &Path) -> Arc<Mutex<MainLog>> {
    /// The least recently used log comes first.
    static LOGS: Mutex<Vec<(PathBuf, Arc<Mutex<MainLog>>)>> = Mutex::new(Vec::new());
    let mut logs = LOGS.lock().unwrap_or_else(PoisonError::into_inner);
    let entry = match logs.iter().position(|(known, _)| known == path) {
        Some(index) => logs.remove(index),
        None => {
            if logs.len() >= MAX_MAIN_LOGS {
                logs.remove(0);
            }
            (path.to_owned(), Arc::default())
        }
    };
    let log = entry.1.clone();
    logs.push(entry);
    log
}

/// The message ids in a main log, read up to the end of its last whole line.
#[derive(Default)]
struct MainLog {
    ids: HashSet<String>,
    /// Where the next line starts.
    offset: u64,
    /// The last bytes before `offset`, at most `TAIL`.
    tail: Vec<u8>,
    /// Where the file ended, after a line still being written.
    end: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
}

impl MainLog {
    /// Read what was appended to `file`, or all of it when it was rewritten.
    /// Returns the message id in a line still being written.
    fn read(&mut self, file: &mut File) -> Option<String> {
        let meta = file.metadata().ok()?;
        let (modified, created) = (meta.modified().ok(), meta.created().ok());
        if !self.continues(file, meta.len(), modified, created) {
            *self = Self::default();
            file.seek(SeekFrom::Start(0)).ok()?;
        }
        (self.modified, self.created) = (modified, created);
        self.end = self.offset;
        let mut reader = BufReader::new(file);
        let mut line = Vec::new();
        // The file is now at `offset`.
        while let Ok(length @ 1..) = reader.read_until(b'\n', &mut line) {
            self.end += length as u64;
            let text = String::from_utf8_lossy(&line);
            let id = message_id(&text).map(str::to_owned);
            if line.last() != Some(&b'\n') {
                return id;
            }
            self.ids.extend(id);
            self.offset = self.end;
            let kept = TAIL.saturating_sub(length);
            self.tail.drain(..self.tail.len().saturating_sub(kept));
            self.tail
                .extend_from_slice(&line[length.saturating_sub(TAIL)..]);
            line.clear();
        }
        None
    }

    /// Whether `file` still starts with what was read, and leave it at
    /// `offset` if so. Only the tail is compared: rows differ in their ids and
    /// times, so a change that moves the rows after it changes the tail too.
    /// An earlier change of the same length shows only in the times, and not
    /// at all once the log has also grown.
    fn continues(
        &self,
        file: &mut File,
        length: u64,
        modified: Option<SystemTime>,
        created: Option<SystemTime>,
    ) -> bool {
        let rewritten = length < self.offset
            || created != self.created
            || (length <= self.end && modified != self.modified);
        !rewritten && self.tail_matches(file).unwrap_or(false)
    }

    fn tail_matches(&self, file: &mut File) -> io::Result<bool> {
        file.seek(SeekFrom::Start(self.offset - self.tail.len() as u64))?;
        let mut tail = vec![0; self.tail.len()];
        file.read_exact(&mut tail)?;
        Ok(tail == self.tail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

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
            ..Default::default()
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

    const CWD: &str = "E--repo";

    fn main_path(home: &Path, project: &str) -> PathBuf {
        let project = home.join("projects").join(project);
        project.join(format!("{SESSION}.jsonl"))
    }

    fn agent_path(home: &Path, project: &str) -> PathBuf {
        let project = home.join("projects").join(project);
        project.join(SESSION).join("subagents/agent-a.jsonl")
    }

    fn main_row(id: &str) -> String {
        row(id, "claude-opus-5-5", 1, 100) + "\n"
    }

    /// Output tokens of the subagents, all of one model.
    fn output(home: &Path) -> u64 {
        let used = claude(home, SESSION, SINCE);
        assert!(used.len() <= 1, "{used:?}");
        used.iter().map(|used| used.metrics.output_tokens).sum()
    }

    fn set_modified(path: &Path, time: SystemTime) {
        let file = File::options().write(true).open(path).unwrap();
        file.set_modified(time).unwrap();
    }

    #[test]
    fn a_session_split_over_projects_counts_all_its_logs() {
        // Whichever project is listed first, the other one matters too.
        for (main, agents) in [("a-first", "b-second"), ("b-second", "a-first")] {
            let home = tempfile::tempdir().unwrap();
            let main = main_path(home.path(), main);
            std::fs::create_dir_all(main.parent().unwrap()).unwrap();
            std::fs::write(&main, main_row("msg_main")).unwrap();
            write(
                agent_path(home.path(), agents),
                &[
                    row("msg_main", "claude-haiku-5-5", 1, 200),
                    row("msg_a", "claude-haiku-5-5", 2, 57),
                ],
            );
            assert_eq!(output(home.path()), 57);
            // The project's folder is renamed, then the session moves on in a
            // third one.
            let renamed = home.path().join("projects/c-renamed");
            std::fs::rename(main.parent().unwrap(), &renamed).unwrap();
            assert_eq!(output(home.path()), 57);
            let third = main_path(home.path(), "d-third");
            std::fs::create_dir_all(third.parent().unwrap()).unwrap();
            std::fs::write(third, main_row("msg_a")).unwrap();
            assert_eq!(output(home.path()), 0);
        }
    }

    #[test]
    fn a_rewritten_main_log_is_read_again() {
        let home = tempfile::tempdir().unwrap();
        let main = main_path(home.path(), CWD);
        write(
            agent_path(home.path(), CWD),
            &[
                row("msg_old", "claude-haiku-5-5", 1, 1),
                row("msg_new", "claude-haiku-5-5", 1, 10),
                row("msg_end", "claude-haiku-5-5", 1, 100),
                row("msg_a", "claude-haiku-5-5", 2, 1000),
            ],
        );
        let padding = main_row("msg_padding").repeat(2 * TAIL / 100);
        let time = SystemTime::now();
        let put = |text: String, time: SystemTime| {
            std::fs::write(&main, text).unwrap();
            set_modified(&main, time);
            output(home.path())
        };
        let (old, new, end) = (
            main_row("msg_old"),
            main_row("msg_new"),
            main_row("msg_end"),
        );
        assert_eq!(put(old.clone(), time), 1110);
        // The same size and time.
        assert_eq!(put(new.clone(), time), 1101);
        // Longer.
        assert_eq!(put(old.clone() + &end, time), 1010);
        // An early row of the same length, at another time.
        assert_eq!(put(old.clone() + &padding + &end, time), 1010);
        let later = time + Duration::from_secs(1);
        assert_eq!(put(new.clone() + &padding + &end, later), 1001);
        // An early row removed, and more appended than that.
        assert_eq!(put(padding.clone() + &end + &end + &end, later), 1011);
        // Shorter.
        assert_eq!(put(old, later), 1110);
    }

    #[test]
    fn a_growing_main_log_is_read_from_its_last_whole_line() {
        let home = tempfile::tempdir().unwrap();
        let main = main_path(home.path(), CWD);
        write(
            agent_path(home.path(), CWD),
            &[
                row("msg_1", "claude-haiku-5-5", 1, 1),
                row("msg_2", "claude-haiku-5-5", 1, 10),
                row("msg_3", "claude-haiku-5-5", 1, 100),
            ],
        );
        assert_eq!(output(home.path()), 111);
        let offset = || main_log(&main).lock().unwrap().offset;
        let append = |text: &str| {
            let mut file = File::options()
                .append(true)
                .create(true)
                .open(&main)
                .unwrap();
            file.write_all(text.as_bytes()).unwrap();
            drop(file);
            output(home.path())
        };
        let (first, second, third) = (main_row("msg_1"), main_row("msg_2"), main_row("msg_3"));
        assert_eq!(append(&first), 110);
        assert_eq!(offset(), first.len() as u64);
        // The second row up to the middle of its id.
        let (start, rest) = second.split_at(second.find("msg_2").unwrap() + 4);
        assert_eq!(append(start), 110);
        assert_eq!(offset(), first.len() as u64);
        // A row without its line break counts, but is read again.
        assert_eq!(append(rest.trim_end()), 100);
        assert_eq!(offset(), first.len() as u64);
        assert_eq!(append("\n"), 100);
        assert_eq!(offset(), (first.len() + second.len()) as u64);
        assert_eq!(append(&third), 0);
    }

    #[test]
    fn reading_one_main_log_does_not_hold_up_another() {
        let homes = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        for home in &homes {
            write(
                agent_path(home.path(), CWD),
                &[row("msg_a", "claude-haiku-5-5", 2, 57)],
            );
            std::fs::write(main_path(home.path(), CWD), main_row("msg_main")).unwrap();
        }
        let busy = main_log(&main_path(homes[0].path(), CWD));
        let _busy = busy.lock().unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        let home = homes[1].path().to_owned();
        std::thread::spawn(move || sender.send(output(&home)));
        assert_eq!(receiver.recv_timeout(Duration::from_secs(30)), Ok(57));
    }
}
