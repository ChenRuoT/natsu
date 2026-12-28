//! What a Claude turn's subagents used. The CLI's `result` covers only the main
//! conversation, and its running totals mix the subagents of every turn since
//! the session began, so the usage comes from the logs the subagents write.
use crate::agent::{SubagentUsage, TurnMetrics};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    io::{BufRead, BufReader, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, UNIX_EPOCH},
};

const MAX_CACHED_PROJECTS: usize = 128;
const MAX_CACHED_TRANSCRIPTS: usize = 64;

/// Small bounded LRU cache for in-process project and transcript lookups.
struct LruCache<K, V> {
    entries: Vec<(K, V)>,
    capacity: usize,
}

impl<K: PartialEq, V> LruCache<K, V> {
    fn new(capacity: usize) -> Self {
        Self {
            entries: Vec::new(),
            capacity,
        }
    }

    fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        let index = self.entries.iter().position(|(k, _)| k == key)?;
        let last = self.entries.len() - 1;
        if index != last {
            let entry = self.entries.remove(index);
            self.entries.push(entry);
        }
        self.entries.last_mut().map(|(_, v)| v)
    }

    fn insert(&mut self, key: K, value: V) -> &mut V {
        if let Some(index) = self.entries.iter().position(|(k, _)| k == &key) {
            self.entries.remove(index);
        } else if self.entries.len() >= self.capacity {
            self.entries.remove(0);
        }
        self.entries.push((key, value));
        &mut self.entries.last_mut().expect("just pushed").1
    }

    fn remove(&mut self, key: &K) {
        if let Some(index) = self.entries.iter().position(|(k, _)| k == key) {
            self.entries.remove(index);
        }
    }
}

#[derive(Default)]
struct TranscriptIdCache {
    offset: u64,
    ids: HashSet<String>,
}

fn project_cache() -> &'static Mutex<LruCache<(PathBuf, String), PathBuf>> {
    static CACHE: OnceLock<Mutex<LruCache<(PathBuf, String), PathBuf>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(LruCache::new(MAX_CACHED_PROJECTS)))
}

fn transcript_cache() -> &'static Mutex<LruCache<PathBuf, TranscriptIdCache>> {
    static CACHE: OnceLock<Mutex<LruCache<PathBuf, TranscriptIdCache>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(LruCache::new(MAX_CACHED_TRANSCRIPTS)))
}

/// The requests that the subagents of `session` sent since `since` (Unix ms),
/// by model. `home` is the account's Claude directory, and `cwd` is the turn's
/// effective working directory when known.
pub fn claude(home: &Path, session: &str, since: u64, cwd: Option<&Path>) -> Vec<SubagentUsage> {
    // The id becomes part of a path.
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
    if session.is_empty() || !session.chars().all(plain) {
        return Vec::new();
    }
    let Some(project) = find_project(home, session, cwd) else {
        return Vec::new();
    };
    let mut logs = Vec::new();
    agent_logs(&project.join(session).join("subagents"), since, &mut logs);
    let mut requests = BTreeMap::new();
    for log in &logs {
        read_requests(log, &mut requests);
    }
    requests.retain(|_, request| request.at >= since as i64);
    if requests.is_empty() {
        return Vec::new();
    }
    // A forked agent's log opens with a copy of the conversation it left.
    remove_main_message_ids(&project.join(format!("{session}.jsonl")), &mut requests);
    let mut used = Vec::new();
    for request in requests.values() {
        SubagentUsage::add(&mut used, Some(&request.model), request.metrics);
    }
    used
}

/// Encode a working directory the way Claude Code names `projects/<slug>`:
/// normalize path separators and non-ASCII-alphanumeric characters to `-`.
fn project_slug(cwd: &Path) -> Option<String> {
    let raw = cwd.to_string_lossy();
    let trimmed = raw.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return None;
    }
    Some(
        trimmed
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '-'
                }
            })
            .collect(),
    )
}

fn project_has_session(project: &Path, session: &str) -> bool {
    project.join(session).join("subagents").is_dir()
        || project.join(format!("{session}.jsonl")).is_file()
}

fn find_project(home: &Path, session: &str, cwd: Option<&Path>) -> Option<PathBuf> {
    let key = (home.to_path_buf(), session.to_owned());
    {
        let mut cache = project_cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cached) = cache.get_mut(&key).cloned() {
            if project_has_session(&cached, session) {
                return Some(cached);
            }
            cache.remove(&key);
        }
    }

    let projects_dir = home.join("projects");
    let direct_candidate = cwd
        .and_then(project_slug)
        .map(|slug| projects_dir.join(slug));
    if let Some(candidate) = &direct_candidate {
        if project_has_session(candidate, session) {
            project_cache()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(key, candidate.clone());
            return Some(candidate.clone());
        }
    }

    let entries = std::fs::read_dir(&projects_dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if direct_candidate.as_ref() == Some(&path) {
            continue;
        }
        if project_has_session(&path, session) {
            project_cache()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(key, path.clone());
            return Some(path);
        }
    }
    None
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

/// Extract `"id":"msg_..."` from an assistant transcript line without full JSON parsing.
fn extract_message_id(line: &str) -> Option<&str> {
    const KEY: &str = r#""id":"msg_"#;
    if !line.contains(r#""type":"assistant""#) {
        return None;
    }
    let id = &line[line.find(KEY)? + r#""id":""#.len()..];
    Some(&id[..id.find('"')?])
}

/// Remove main-conversation message ids from `requests`, reading only newly
/// appended bytes of `log` since the last committed newline-terminated offset.
fn remove_main_message_ids(log: &Path, requests: &mut BTreeMap<String, Request>) {
    let Ok(mut file) = File::open(log) else {
        return;
    };
    let Ok(meta) = file.metadata() else {
        return;
    };
    let file_len = meta.len();
    let key = log.to_path_buf();

    let mut cache = transcript_cache().lock().unwrap_or_else(|e| e.into_inner());
    let entry = if cache.get_mut(&key).is_some() {
        cache.get_mut(&key).expect("just checked")
    } else {
        cache.insert(key, TranscriptIdCache::default())
    };

    if file_len < entry.offset {
        entry.offset = 0;
        entry.ids.clear();
    }

    let mut trailing_id: Option<String> = None;
    if file_len > entry.offset && file.seek(SeekFrom::Start(entry.offset)).is_ok() {
        let mut reader = BufReader::new(file);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let Ok(read) = reader.read_until(b'\n', &mut buf) else {
                break;
            };
            if read == 0 {
                break;
            }
            let complete = buf.ends_with(b"\n");
            let line = String::from_utf8_lossy(&buf);
            if complete {
                if let Some(id) = extract_message_id(&line) {
                    entry.ids.insert(id.to_owned());
                }
                entry.offset += read as u64;
            } else {
                trailing_id = extract_message_id(&line).map(str::to_owned);
                break;
            }
        }
    }

    requests.retain(|id, _| !entry.ids.contains(id) && trailing_id.as_deref() != Some(id.as_str()));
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

    fn full_scan_message_ids(log: &Path) -> HashSet<String> {
        assistant_lines(log)
            .filter_map(|line| extract_message_id(&line).map(str::to_owned))
            .collect()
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
            claude(home.path(), SESSION, SINCE, None),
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
        assert!(claude(home.path(), SESSION, SINCE, None).is_empty());
        let project = home.path().join("projects").join("E--repo");
        write(
            project.join("other/subagents/agent-a.jsonl"),
            &[row("msg_a", "claude-haiku-5-5", 2, 10)],
        );
        for id in [SESSION, "", "..", "../E--repo/other"] {
            assert!(claude(home.path(), id, SINCE, None).is_empty(), "{id}");
        }
    }

    #[test]
    fn project_slug_normalizes_posix_and_windows_paths() {
        assert_eq!(
            project_slug(Path::new("/Users/me/app")).as_deref(),
            Some("-Users-me-app")
        );
        assert_eq!(
            project_slug(Path::new("/Users/me/app/")).as_deref(),
            Some("-Users-me-app")
        );
        assert_eq!(
            project_slug(Path::new(r"E:\repo")).as_deref(),
            Some("E--repo")
        );
        assert_eq!(
            project_slug(Path::new(r"E:\repo\")).as_deref(),
            Some("E--repo")
        );
        assert_eq!(
            project_slug(Path::new(r"C:\Users\me\my_app.v2")).as_deref(),
            Some("C--Users-me-my-app-v2")
        );
        assert_eq!(project_slug(Path::new("")), None);
        assert_eq!(project_slug(Path::new("/")), None);
        assert_eq!(project_slug(Path::new(r"\")), None);
    }

    #[test]
    fn direct_slug_lookup_hits_posix_and_windows_projects() {
        let home = tempfile::tempdir().unwrap();
        let posix_project = home.path().join("projects").join("-Users-me-app");
        let win_project = home.path().join("projects").join("E--repo");
        // Distractor project directories.
        for i in 0..10 {
            std::fs::create_dir_all(home.path().join("projects").join(format!("distractor-{i}")))
                .unwrap();
        }
        write(
            posix_project.join("sess-posix.jsonl"),
            &[row("msg_main_p", "claude-opus-5-5", 1, 100)],
        );
        write(
            posix_project.join("sess-posix/subagents/agent-1.jsonl"),
            &[
                row("msg_main_p", "claude-opus-5-5", 1, 100),
                row("msg_sub_p", "claude-haiku-5-5", 2, 11),
            ],
        );
        write(
            win_project.join("sess-win.jsonl"),
            &[row("msg_main_w", "claude-opus-5-5", 1, 100)],
        );
        write(
            win_project.join("sess-win/subagents/agent-1.jsonl"),
            &[
                row("msg_main_w", "claude-opus-5-5", 1, 100),
                row("msg_sub_w", "claude-sonnet-5-5", 2, 22),
            ],
        );

        let posix_used = claude(
            home.path(),
            "sess-posix",
            SINCE,
            Some(Path::new("/Users/me/app")),
        );
        assert_eq!(posix_used.len(), 1);
        assert_eq!(posix_used[0].model.as_deref(), Some("claude-haiku-5-5"));
        assert_eq!(posix_used[0].metrics.output_tokens, 11);

        let win_used = claude(home.path(), "sess-win", SINCE, Some(Path::new(r"E:\repo")));
        assert_eq!(win_used.len(), 1);
        assert_eq!(win_used[0].model.as_deref(), Some("claude-sonnet-5-5"));
        assert_eq!(win_used[0].metrics.output_tokens, 22);
    }

    #[test]
    fn fallback_scan_handles_mismatched_or_missing_cwd_and_caches_project() {
        let home = tempfile::tempdir().unwrap();
        for i in 0..5 {
            std::fs::create_dir_all(home.path().join("projects").join(format!("other-{i}")))
                .unwrap();
        }
        let actual = home.path().join("projects").join("symlink-real-target");
        let session = "sess-fallback";
        write(
            actual.join(format!("{session}.jsonl")),
            &[row("msg_main", "claude-opus-5-5", 1, 100)],
        );
        write(
            actual.join(format!("{session}/subagents/agent-1.jsonl")),
            &[
                row("msg_main", "claude-opus-5-5", 1, 100),
                row("msg_sub", "claude-haiku-5-5", 2, 17),
            ],
        );

        // Mismatched cwd (e.g. "~" or symlink) falls back to scan and caches the match.
        let used = claude(home.path(), session, SINCE, Some(Path::new("~")));
        assert_eq!(used.len(), 1);
        assert_eq!(used[0].metrics.output_tokens, 17);

        let cached = project_cache()
            .lock()
            .unwrap()
            .get_mut(&(home.path().to_path_buf(), session.to_owned()))
            .cloned();
        assert_eq!(cached.as_deref(), Some(actual.as_path()));
    }

    #[test]
    fn incremental_main_log_reads_appended_bytes_and_matches_full_scan() {
        let home = tempfile::tempdir().unwrap();
        let cwd = Path::new("/Users/me/incremental-app");
        let project = home
            .path()
            .join("projects")
            .join(project_slug(cwd).unwrap());
        let session = "sess-incremental";
        let main_log = project.join(format!("{session}.jsonl"));
        let agent_log = project.join(format!("{session}/subagents/agent-1.jsonl"));
        std::fs::create_dir_all(agent_log.parent().unwrap()).unwrap();

        let mut main_file = File::create(&main_log).unwrap();
        for turn in 0..5_i64 {
            let main_id = format!("msg_main_{turn}");
            let sub_id = format!("msg_sub_{turn}");
            writeln!(main_file, "{}", row(&main_id, "claude-opus-5-5", turn, 500)).unwrap();
            main_file.flush().unwrap();

            write(
                agent_log.clone(),
                &[
                    row(&main_id, "claude-opus-5-5", turn, 500),
                    row(&sub_id, "claude-haiku-5-5", turn + 1, 10 + turn as u64),
                ],
            );

            let used = claude(home.path(), session, SINCE, Some(cwd));
            assert_eq!(used.len(), 1);
            assert_eq!(used[0].metrics.output_tokens, 10 + turn as u64);

            let expected_len = std::fs::metadata(&main_log).unwrap().len();
            let expected_ids = full_scan_message_ids(&main_log);
            let mut cache = transcript_cache().lock().unwrap();
            let cached = cache.get_mut(&main_log).expect("transcript cached");
            assert_eq!(cached.offset, expected_len);
            assert_eq!(cached.ids, expected_ids);
        }
    }

    #[test]
    fn truncated_main_log_resets_offset_and_clears_stale_ids() {
        let home = tempfile::tempdir().unwrap();
        let cwd = Path::new("/Users/me/truncate-app");
        let project = home
            .path()
            .join("projects")
            .join(project_slug(cwd).unwrap());
        let session = "sess-truncate";
        let main_log = project.join(format!("{session}.jsonl"));
        let agent_log = project.join(format!("{session}/subagents/agent-1.jsonl"));

        // Turn 1: longer main log with two messages.
        let initial = format!(
            "{}\n{}\n",
            row("msg_old_1", "claude-opus-5-5", 1, 100),
            row("msg_old_2", "claude-opus-5-5", 2, 100),
        );
        std::fs::create_dir_all(main_log.parent().unwrap()).unwrap();
        std::fs::write(&main_log, &initial).unwrap();
        write(
            agent_log.clone(),
            &[
                row("msg_old_1", "claude-opus-5-5", 1, 100),
                row("msg_sub_1", "claude-haiku-5-5", 3, 12),
            ],
        );
        let used = claude(home.path(), session, SINCE, Some(cwd));
        assert_eq!(used.len(), 1);
        assert_eq!(used[0].metrics.output_tokens, 12);

        // Truncate/replace main log with a shorter file containing only msg_new_1.
        let rotated = format!("{}\n", row("msg_new_1", "claude-opus-5-5", 4, 100));
        assert!(rotated.len() < initial.len());
        std::fs::write(&main_log, &rotated).unwrap();
        write(
            agent_log,
            &[
                row("msg_new_1", "claude-opus-5-5", 4, 100),
                row("msg_old_1", "claude-haiku-5-5", 5, 20),
                row("msg_sub_2", "claude-haiku-5-5", 6, 5),
            ],
        );

        let used = claude(home.path(), session, SINCE, Some(cwd));
        assert_eq!(used.len(), 1);
        // msg_old_1 is no longer in the truncated main log, so it is counted alongside msg_sub_2.
        assert_eq!(used[0].metrics.output_tokens, 25);

        let mut cache = transcript_cache().lock().unwrap();
        let cached = cache.get_mut(&main_log).expect("transcript cached");
        assert_eq!(cached.offset, rotated.len() as u64);
        assert_eq!(cached.ids, HashSet::from(["msg_new_1".to_owned()]));
    }

    #[test]
    fn unterminated_trailing_line_does_not_advance_offset_until_completed() {
        let home = tempfile::tempdir().unwrap();
        let cwd = Path::new("/Users/me/partial-line-app");
        let project = home
            .path()
            .join("projects")
            .join(project_slug(cwd).unwrap());
        let session = "sess-partial";
        let main_log = project.join(format!("{session}.jsonl"));
        let agent_log = project.join(format!("{session}/subagents/agent-1.jsonl"));

        let line1 = format!("{}\n", row("msg_first", "claude-opus-5-5", 1, 100));
        let full_line2 = format!("{}\n", row("msg_second_full", "claude-opus-5-5", 2, 100));
        let split_at = full_line2.find("msg_second").unwrap() + "msg_sec".len();
        let (line2_prefix, line2_suffix) = full_line2.split_at(split_at);

        std::fs::create_dir_all(main_log.parent().unwrap()).unwrap();
        std::fs::write(&main_log, format!("{line1}{line2_prefix}")).unwrap();
        write(
            agent_log.clone(),
            &[
                row("msg_first", "claude-opus-5-5", 1, 100),
                row("msg_sub", "claude-haiku-5-5", 3, 9),
            ],
        );

        let used = claude(home.path(), session, SINCE, Some(cwd));
        assert_eq!(used.len(), 1);
        assert_eq!(used[0].metrics.output_tokens, 9);

        {
            let mut cache = transcript_cache().lock().unwrap();
            let cached = cache.get_mut(&main_log).expect("transcript cached");
            // Offset must stay at end of line1, not past the incomplete line2_prefix.
            assert_eq!(cached.offset, line1.len() as u64);
            assert_eq!(cached.ids, HashSet::from(["msg_first".to_owned()]));
        }

        // Complete the trailing line and verify msg_second_full is picked up on the next call.
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&main_log)
            .unwrap();
        file.write_all(line2_suffix.as_bytes()).unwrap();
        file.flush().unwrap();

        write(
            agent_log,
            &[
                row("msg_second_full", "claude-opus-5-5", 2, 100),
                row("msg_sub_after", "claude-haiku-5-5", 4, 13),
            ],
        );

        let used = claude(home.path(), session, SINCE, Some(cwd));
        assert_eq!(used.len(), 1);
        assert_eq!(used[0].metrics.output_tokens, 13);

        let mut cache = transcript_cache().lock().unwrap();
        let cached = cache.get_mut(&main_log).expect("transcript cached");
        assert_eq!(cached.offset, (line1.len() + full_line2.len()) as u64);
        assert!(cached.ids.contains("msg_first"));
        assert!(cached.ids.contains("msg_second_full"));
    }

    #[test]
    fn lru_cache_evicts_least_recently_used_entry() {
        let mut cache = LruCache::new(2);
        cache.insert("a", 1);
        cache.insert("b", 2);
        assert_eq!(cache.get_mut(&"a"), Some(&mut 1));
        cache.insert("c", 3);
        assert_eq!(cache.get_mut(&"b"), None);
        assert_eq!(cache.get_mut(&"a"), Some(&mut 1));
        assert_eq!(cache.get_mut(&"c"), Some(&mut 3));
    }
}
