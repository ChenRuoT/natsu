use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use rusqlite::{params, Connection};
use serde::Serialize;
use serde_json::{json, Value};
use tauri::State;
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

use crate::fs::path_to_js;
use crate::session_store::SessionStore;

const MAX_FILES_PER_HISTORY_ROOT: usize = 600;
const MAX_DIRECTORY_ENTRIES: usize = 1_200;
const MAX_SCAN_ENTRIES: usize = 10_000;
const MAX_PROJECTS: usize = 100;
const PREVIEW_BYTES: u64 = 128 * 1024;
const MAX_TRANSCRIPT_BYTES: u64 = 16 * 1024 * 1024;
const MAX_IMPORT_BYTES: u64 = 128 * 1024 * 1024;
const MAX_RECORD_BYTES: usize = 512 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Provider {
    Codex,
    Claude,
}

impl Provider {
    fn name(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
        }
    }

    fn history_home(self) -> Option<PathBuf> {
        let (key, directory) = match self {
            Self::Codex => ("CODEX_HOME", ".codex"),
            Self::Claude => ("CLAUDE_CONFIG_DIR", ".claude"),
        };
        std::env::var_os(key)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| crate::dirs_home().map(|home| PathBuf::from(home).join(directory)))
            .filter(|path| path.is_absolute())
    }

    fn recognizes(self, path: &Path) -> bool {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            return false;
        };
        match self {
            Self::Codex => {
                name.starts_with("rollout-")
                    && (name.ends_with(".jsonl") || name.ends_with(".jsonl.zst"))
            }
            Self::Claude => name.ends_with(".jsonl"),
        }
    }
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredProject {
    path: String,
    natsu_sessions: usize,
    codex_sessions: usize,
    claude_sessions: usize,
    #[serde(skip)]
    updated_at: i64,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionImportReport {
    imported: usize,
    existing: usize,
    skipped: usize,
}

struct HistoryFile {
    path: PathBuf,
    provider: Provider,
    provider_session_id: String,
    project: String,
    updated_at: i64,
}

#[tauri::command(async)]
pub fn first_launch_discover_projects(
    store: State<'_, SessionStore>,
) -> Result<Vec<DiscoveredProject>, String> {
    let mut projects = {
        let conn = store.lock_conn()?;
        stored_projects(&conn).map_err(|error| error.to_string())?
    };
    for history in local_histories() {
        let project = projects
            .entry(project_key(&history.project))
            .or_insert_with(|| DiscoveredProject {
                path: history.project,
                ..DiscoveredProject::default()
            });
        project.updated_at = project.updated_at.max(history.updated_at);
        match history.provider {
            Provider::Codex => project.codex_sessions += 1,
            Provider::Claude => project.claude_sessions += 1,
        }
    }
    let mut projects = projects.into_values().collect::<Vec<_>>();
    projects.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.path.cmp(&b.path))
    });
    projects.truncate(MAX_PROJECTS);
    Ok(projects)
}

#[tauri::command(async)]
pub fn first_launch_import_sessions(
    store: State<'_, SessionStore>,
    paths: Vec<String>,
) -> Result<SessionImportReport, String> {
    if paths.len() > MAX_PROJECTS {
        return Err("Too many projects to import".into());
    }
    let projects: HashMap<_, _> = paths
        .iter()
        .filter_map(|path| local_project(path))
        .map(|path| (project_key(&path), path))
        .collect();
    let mut report = SessionImportReport::default();
    if projects.is_empty() {
        return Ok(report);
    }

    let mut budget = MAX_IMPORT_BYTES;
    for history in local_histories() {
        let Some(project) = projects.get(&project_key(&history.project)) else {
            continue;
        };
        {
            let conn = store.lock_conn()?;
            if already_stored(&conn, &history).map_err(|error| error.to_string())? {
                report.existing += 1;
                continue;
            }
        }
        let Some(transcript) = load_transcript(&history, &mut budget) else {
            report.skipped += 1;
            continue;
        };

        let conn = store.lock_conn()?;
        if insert_transcript(&conn, &history, project, transcript)
            .map_err(|error| error.to_string())?
        {
            report.imported += 1;
        } else {
            report.existing += 1;
        }
    }
    Ok(report)
}

fn project_key(path: &str) -> String {
    if cfg!(windows) {
        path.to_lowercase()
    } else {
        path.to_string()
    }
}

fn local_project(path: &str) -> Option<String> {
    let path = Path::new(path);
    if !path.is_absolute() || path.parent().is_none() {
        return None;
    }
    #[cfg(windows)]
    if !matches!(
        path.components().next(),
        Some(std::path::Component::Prefix(prefix)) if matches!(
            prefix.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)
        )
    ) {
        return None;
    }
    if !path.is_dir() {
        return None;
    }
    let path = path_to_js(path);
    #[cfg(windows)]
    let path = path.strip_prefix("//?/").unwrap_or(&path);
    Some(path.trim_end_matches('/').to_owned())
}

fn stored_projects(conn: &Connection) -> rusqlite::Result<HashMap<String, DiscoveredProject>> {
    let mut statement = conn.prepare(
        "SELECT cwd, COUNT(*), MAX(updated_at) FROM sessions
         WHERE has_user_message = 1 AND inbox_ask IS NULL AND sidebar_hidden = 0
           AND id NOT IN (SELECT session_id FROM orchestration_workers)
         GROUP BY cwd ORDER BY MAX(updated_at) DESC LIMIT ?1",
    )?;
    let rows = statement.query_map([MAX_PROJECTS as i64], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, i64>(2)?,
        ))
    })?;
    let mut projects: HashMap<String, DiscoveredProject> = HashMap::new();
    for row in rows {
        let (path, count, updated_at) = row?;
        let Some(path) = local_project(&path) else {
            continue;
        };
        let project = projects
            .entry(project_key(&path))
            .or_insert_with(|| DiscoveredProject {
                path,
                ..DiscoveredProject::default()
            });
        project.natsu_sessions += usize::try_from(count).unwrap_or_default();
        project.updated_at = project.updated_at.max(updated_at);
    }
    Ok(projects)
}

fn local_histories() -> Vec<HistoryFile> {
    let mut histories = Vec::new();
    let mut seen = HashSet::new();
    for provider in [Provider::Codex, Provider::Claude] {
        let Some(home) = provider.history_home() else {
            continue;
        };
        let roots: &[(&str, usize)] = match provider {
            Provider::Codex => &[("sessions", 3), ("archived_sessions", 0)],
            Provider::Claude => &[("projects", 1)],
        };
        for (name, depth) in roots.iter().copied() {
            let root = home.join(name);
            if fs::symlink_metadata(&root).is_ok_and(|metadata| metadata.file_type().is_dir()) {
                let mut files = Vec::new();
                let mut entries_remaining = MAX_SCAN_ENTRIES;
                history_paths(&root, depth, provider, &mut files, &mut entries_remaining);
                for path in files {
                    let Some(history) = preview_history(path, provider) else {
                        continue;
                    };
                    if seen.insert((provider, history.provider_session_id.clone())) {
                        histories.push(history);
                    }
                }
            }
        }
    }
    histories.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.path.cmp(&b.path))
    });
    histories
}

fn history_paths(
    directory: &Path,
    depth: usize,
    provider: Provider,
    files: &mut Vec<PathBuf>,
    entries_remaining: &mut usize,
) {
    if *entries_remaining == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let entries = Vec::from_iter(entries.take(MAX_DIRECTORY_ENTRIES.min(*entries_remaining)));
    *entries_remaining -= entries.len();
    let mut entries = entries.into_iter().flatten().collect::<Vec<_>>();
    entries.sort_unstable_by_key(|entry| std::cmp::Reverse(entry.file_name()));
    for entry in entries {
        if files.len() == MAX_FILES_PER_HISTORY_ROOT {
            return;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_file() && provider.recognizes(&path) {
            files.push(path);
        } else if depth > 0 && kind.is_dir() {
            if provider == Provider::Codex
                && !entry
                    .file_name()
                    .to_string_lossy()
                    .bytes()
                    .all(|byte| byte.is_ascii_digit())
            {
                continue;
            }
            history_paths(&path, depth - 1, provider, files, entries_remaining);
        }
    }
}

fn preview_history(path: PathBuf, provider: Provider) -> Option<HistoryFile> {
    let file = open_history_file(&path).ok()?;
    let updated_at = modified_at(&file);
    let reader = history_reader(&path, file).ok()?;
    let mut meta = None;
    visit_records(reader, PREVIEW_BYTES, |record| {
        // Use the first record to identify a Codex thread and the first normal
        // Claude user message to recover its real (unencoded) project path.
        meta = history_meta(record, provider, &path);
        meta.is_none()
    })
    .ok()?;
    let (provider_session_id, project) = meta?;
    Some(HistoryFile {
        path,
        provider,
        provider_session_id,
        project,
        updated_at,
    })
}

fn history_meta(record: &Value, provider: Provider, path: &Path) -> Option<(String, String)> {
    let (id, cwd) = match provider {
        Provider::Codex if record["type"] == "session_meta" => {
            let payload = &record["payload"];
            if payload["source"] == "subagent" || payload["source"].get("subagent").is_some() {
                return None;
            }
            let id = payload["id"].as_str()?;
            if !crate::codex_mono_store::rollout_matches(path, id) {
                return None;
            }
            (id, payload["cwd"].as_str()?)
        }
        Provider::Claude if is_claude_message(record) && record["type"] == "user" => {
            let id = record["sessionId"].as_str()?;
            if path.file_stem().and_then(|stem| stem.to_str()) != Some(id) {
                return None;
            }
            (id, record["cwd"].as_str()?)
        }
        _ => return None,
    };
    crate::codex_mono_store::validate_thread_id(id).ok()?;
    Some((id.to_owned(), local_project(cwd)?))
}

fn open_history_file(path: &Path) -> io::Result<File> {
    if !fs::symlink_metadata(path)?.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Expected a regular history file",
        ));
    }
    File::open(path)
}

fn modified_at(file: &File) -> i64 {
    file.metadata()
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| {
            i64::try_from(modified.duration_since(UNIX_EPOCH).ok()?.as_millis()).ok()
        })
        .unwrap_or_default()
}

fn history_reader(path: &Path, file: File) -> io::Result<Box<dyn Read>> {
    let length = file.metadata()?.len();
    if path.extension().is_none_or(|extension| extension != "zst") {
        return Ok(Box::new(file.take(length)));
    }
    let mut compressed = zstd::stream::read::Decoder::new(file.take(length))?;
    compressed.window_log_max(24)?;
    // A compressed Codex rollout can have a later plain-JSONL append tail.
    let tail = path.with_extension("");
    if let Ok(file) = open_history_file(&tail) {
        let length = file.metadata()?.len();
        let mut tail = BufReader::new(file.take(length));
        let mut first = Vec::new();
        tail.by_ref()
            .take(PREVIEW_BYTES)
            .read_until(b'\n', &mut first)?;
        let is_complete = serde_json::from_slice::<Value>(&first)
            .is_ok_and(|record| record["type"] == "session_meta");
        let tail = io::Cursor::new(first).chain(tail);
        if is_complete {
            return Ok(Box::new(tail));
        }
        return Ok(Box::new(
            compressed.chain(io::Cursor::new(b"\n")).chain(tail),
        ));
    }
    Ok(Box::new(compressed))
}

fn visit_records(
    reader: impl Read,
    byte_limit: u64,
    mut visit: impl FnMut(&Value) -> bool,
) -> io::Result<u64> {
    let mut reader = BufReader::new(reader.take(byte_limit));
    let mut line = Vec::new();
    let mut bytes = 0;
    loop {
        line.clear();
        let length = reader.read_until(b'\n', &mut line)?;
        if length == 0 {
            break;
        }
        bytes += length as u64;
        if line.len() <= MAX_RECORD_BYTES {
            if let Ok(record) = serde_json::from_slice(&line) {
                if !visit(&record) {
                    break;
                }
            }
        }
    }
    Ok(bytes)
}

struct Transcript {
    title: String,
    model: String,
    created_at: i64,
    updated_at: i64,
    blocks: Vec<Value>,
}

fn load_transcript(history: &HistoryFile, budget: &mut u64) -> Option<Transcript> {
    let file = open_history_file(&history.path).ok()?;
    let byte_limit = MAX_TRANSCRIPT_BYTES.min(*budget);
    if byte_limit == 0 || file.metadata().ok()?.len() > byte_limit {
        return None;
    }
    let reader = history_reader(&history.path, file).ok()?;
    let mut transcript = Transcript {
        title: String::new(),
        model: String::new(),
        created_at: 0,
        updated_at: 0,
        blocks: Vec::new(),
    };
    let mut validated = false;
    let read = visit_records(reader, byte_limit + 1, |record| {
        if !validated {
            validated =
                history_meta(record, history.provider, &history.path).is_some_and(|(id, path)| {
                    id == history.provider_session_id
                        && project_key(&path) == project_key(&history.project)
                });
            if !validated {
                return true;
            }
        }
        if let Some(model) = model_from(record, history.provider) {
            transcript.model = model.to_owned();
        }
        let Some((role, message)) = message_from(record, history.provider) else {
            return true;
        };
        if role == "user" && transcript.title.is_empty() {
            transcript.title = message
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(96)
                .collect();
        }
        if transcript.title.is_empty() {
            return true;
        }
        let mut block = json!({
            "id": format!("imported-{}", transcript.blocks.len()),
            "role": role,
            "text": message,
        });
        if let Some(timestamp) = message_timestamp(record) {
            if transcript.created_at == 0 {
                transcript.created_at = timestamp;
            }
            transcript.updated_at = transcript.updated_at.max(timestamp);
            if role == "user" {
                block["startedAt"] = json!(timestamp);
            }
        }
        transcript.blocks.push(block);
        true
    });
    *budget = budget.saturating_sub(*read.as_ref().unwrap_or(&byte_limit));
    if read.ok()? > byte_limit || transcript.title.is_empty() {
        return None;
    }
    if transcript.created_at == 0 {
        transcript.created_at = history.updated_at;
        transcript.updated_at = history.updated_at;
    }
    Some(transcript)
}

fn message_timestamp(record: &Value) -> Option<i64> {
    let timestamp = OffsetDateTime::parse(record["timestamp"].as_str()?, &Rfc3339).ok()?;
    i64::try_from(timestamp.unix_timestamp_nanos() / 1_000_000).ok()
}

fn is_claude_message(record: &Value) -> bool {
    !record["isSidechain"].as_bool().unwrap_or(false)
        && !record["isMeta"].as_bool().unwrap_or(false)
}

fn model_from(record: &Value, provider: Provider) -> Option<&str> {
    match provider {
        Provider::Codex if record["type"] == "turn_context" => record["payload"]["model"].as_str(),
        Provider::Claude if is_claude_message(record) && record["type"] == "assistant" => {
            record["message"]["model"].as_str()
        }
        _ => None,
    }
}

fn message_from(record: &Value, provider: Provider) -> Option<(&'static str, String)> {
    let (role, message) = match provider {
        Provider::Codex if record["type"] == "event_msg" => {
            let payload = &record["payload"];
            let role = match payload["type"].as_str()? {
                "user_message" => "user",
                "agent_message" => "assistant",
                _ => return None,
            };
            (role, payload["message"].as_str()?.trim().to_owned())
        }
        Provider::Claude if is_claude_message(record) => {
            let role = match record["type"].as_str()? {
                "user" => "user",
                "assistant" => "assistant",
                _ => return None,
            };
            let content = &record["message"]["content"];
            let text = if let Some(text) = content.as_str() {
                text.trim().to_owned()
            } else {
                content
                    .as_array()?
                    .iter()
                    .filter(|item| item["type"] == "text")
                    .filter_map(|item| item["text"].as_str())
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n\n")
            };
            (role, text)
        }
        _ => return None,
    };
    (!message.is_empty()).then_some((role, message))
}

fn already_stored(conn: &Connection, history: &HistoryFile) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sessions WHERE harness = ?1 AND provider_session_id = ?2
            AND NULLIF(TRIM(provider_account_id), '') IS NULL AND cwd NOT LIKE 'remote://%')",
        params![history.provider.name(), history.provider_session_id],
        |row| row.get(0),
    )
}

fn insert_transcript(
    conn: &Connection,
    history: &HistoryFile,
    project: &str,
    transcript: Transcript,
) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        "INSERT INTO sessions (id, cwd, harness, model, runtime_mode, title, provider_session_id,
            blocks_json, created_at, updated_at, has_user_message)
         SELECT ?1, ?2, ?3, ?4, 'supervised', ?5, ?6, ?7, ?8, ?9, 1
         WHERE NOT EXISTS (SELECT 1 FROM sessions WHERE harness = ?3 AND provider_session_id = ?6
            AND NULLIF(TRIM(provider_account_id), '') IS NULL AND cwd NOT LIKE 'remote://%')",
        params![
            uuid::Uuid::new_v4().to_string(),
            project,
            history.provider.name(),
            transcript.model,
            transcript.title,
            history.provider_session_id,
            Value::Array(transcript.blocks).to_string(),
            transcript.created_at,
            transcript.updated_at,
        ],
    )?;
    Ok(changed > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("natsu-first-launch-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn write(&self, file: &str, records: &[Value]) -> PathBuf {
            let path = self.0.join(file);
            let jsonl = records
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n");
            fs::write(&path, jsonl).unwrap();
            path
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn codex_import_retains_text_thread_and_original_dates_without_duplicate_rows() {
        let fixture = Fixture::new();
        let project = path_to_js(&fixture.0);
        let path = fixture.write("rollout-thread-1.jsonl", &[
            json!({"type":"session_meta", "payload":{"cwd":project, "id":"thread-1"}}),
            json!({"type":"turn_context", "payload":{"model":"gpt-test"}}),
            json!({"type":"response_item", "payload":{"role":"user", "content":"system context"}}),
            json!({"type":"event_msg", "timestamp":"2026-10-01T00:00:00Z", "payload":{"type":"user_message", "message":"First prompt"}}),
            json!({"type":"event_msg", "payload":{"type":"exec_command_end", "message":"Tool output"}}),
            json!({"type":"event_msg", "timestamp":"2026-10-01T00:00:05Z", "payload":{"type":"agent_message", "message":"First answer"}}),
        ]);
        let history = preview_history(path, Provider::Codex).unwrap();
        // The file can report different casing from the project chosen in the
        // picker. SQLite's history queries use the chosen cwd verbatim.
        #[cfg(windows)]
        let project = project.to_ascii_lowercase();
        let store = SessionStore::open_in_memory().unwrap();
        let conn = store.lock_conn().unwrap();
        for expected_insert in [true, false] {
            let mut budget = MAX_IMPORT_BYTES;
            let transcript = load_transcript(&history, &mut budget).unwrap();
            assert_eq!(transcript.blocks.len(), 2);
            assert_eq!(transcript.blocks[0]["role"], "user");
            assert_eq!(transcript.blocks[1]["text"], "First answer");
            assert_eq!(transcript.updated_at - transcript.created_at, 5_000);
            assert_eq!(
                insert_transcript(&conn, &history, &project, transcript).unwrap(),
                expected_insert
            );
        }
        assert!(already_stored(&conn, &history).unwrap());
        let projects = stored_projects(&conn).unwrap();
        assert_eq!(projects[&project_key(&project)].natsu_sessions, 1);
        let id: String = conn
            .query_row(
                "SELECT id FROM sessions INDEXED BY sessions_cwd_cover_idx
                 WHERE cwd = ?1 AND has_user_message = 1 AND blocks_json LIKE '%First answer%'",
                [&project],
                |row| row.get(0),
            )
            .unwrap();
        let saved = crate::session_store::get_session(&conn, &id)
            .unwrap()
            .unwrap();
        assert_eq!(saved.provider_session_id.as_deref(), Some("thread-1"));
        assert_eq!(saved.model, "gpt-test");
        assert_eq!(saved.title, "First prompt");
    }

    #[test]
    fn a_thread_in_an_isolated_account_or_remote_context_does_not_block_default_import() {
        let fixture = Fixture::new();
        let project = path_to_js(&fixture.0);
        let path = fixture.write(
            "rollout-thread-1.jsonl",
            &[
                json!({"type":"session_meta", "payload":{"cwd":project, "id":"thread-1"}}),
                json!({"type":"event_msg", "payload":{"type":"user_message", "message":"Prompt"}}),
            ],
        );
        let history = preview_history(path, Provider::Codex).unwrap();
        let store = SessionStore::open_in_memory().unwrap();
        let conn = store.lock_conn().unwrap();
        for (id, cwd, account) in [
            ("managed", project.as_str(), Some("account")),
            ("remote", "remote://host/project", None),
        ] {
            conn.execute(
                "INSERT INTO sessions (id, cwd, harness, model, runtime_mode, title,
                    provider_session_id, provider_account_id, created_at, updated_at)
                 VALUES (?1, ?2, 'codex', 'gpt-test', 'supervised', 'Different context', 'thread-1', ?3, 5, 5)",
                params![id, cwd, account],
            ).unwrap();
        }
        assert!(!already_stored(&conn, &history).unwrap());
        let mut budget = MAX_IMPORT_BYTES;
        let transcript = load_transcript(&history, &mut budget).unwrap();
        assert!(insert_transcript(&conn, &history, &project, transcript).unwrap());
        assert!(already_stored(&conn, &history).unwrap());
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 3);
    }

    #[test]
    fn claude_import_uses_real_project_path_and_skips_tools_and_subagents() {
        let fixture = Fixture::new();
        let project = path_to_js(&fixture.0);
        let path = fixture.write("session-1.jsonl", &[
            json!({"type":"progress", "cwd":"~", "sessionId":"session-1"}),
            json!({"type":"user", "cwd":project, "sessionId":"session-1", "message":{"content":"Ask"}}),
            json!({"type":"user", "isMeta":true, "message":{"content":"Internal instruction"}}),
            json!({"type":"user", "message":{"content":[{"type":"tool_result","content":"Tool output"}]}}),
            json!({"type":"assistant", "isSidechain":true, "message":{"content":"Subagent message"}}),
            json!({"type":"assistant", "message":{"model":"claude-test","content":[{"type":"thinking","thinking":"private"},{"type":"text","text":"Answer"}]}}),
        ]);
        let history = preview_history(path, Provider::Claude).unwrap();
        let mut budget = MAX_IMPORT_BYTES;
        let transcript = load_transcript(&history, &mut budget).unwrap();
        assert_eq!(history.project, project);
        assert_eq!(transcript.model, "claude-test");
        assert_eq!(transcript.blocks.len(), 2);
        assert_eq!(transcript.blocks[1]["text"], "Answer");
        assert!(load_transcript(&history, &mut 4).is_none());
    }

    #[test]
    fn compressed_codex_threads_include_later_plain_messages() {
        let fixture = Fixture::new();
        let project = path_to_js(&fixture.0);
        let base = fixture.write(
            "compressed-base.jsonl",
            &[
                json!({"type":"session_meta", "payload":{"cwd":project, "id":"thread-1"}}),
                json!({"type":"event_msg", "payload":{"type":"user_message", "message":"Prompt"}}),
            ],
        );
        let compressed = fixture.0.join("rollout-thread-1.jsonl.zst");
        fs::write(
            &compressed,
            zstd::stream::encode_all(File::open(base).unwrap(), 0).unwrap(),
        )
        .unwrap();
        fixture.write(
            "rollout-thread-1.jsonl",
            &[json!({"type":"event_msg", "payload":{"type":"agent_message", "message":"Answer"}})],
        );
        let history = preview_history(compressed, Provider::Codex).unwrap();
        let mut budget = MAX_IMPORT_BYTES;
        let transcript = load_transcript(&history, &mut budget).unwrap();
        assert_eq!(transcript.blocks.len(), 2);
        assert_eq!(transcript.blocks[1]["text"], "Answer");
    }

    #[test]
    fn relative_remote_and_missing_workspace_paths_are_not_discovered() {
        let fixture = Fixture::new();
        for cwd in ["~", "relative/path", "remote://host/path", "missing"] {
            let path = fixture.write(
                "rollout-thread-1.jsonl",
                &[json!({"type":"session_meta", "payload":{"cwd":cwd, "id":"thread-1"}})],
            );
            assert!(preview_history(path, Provider::Codex).is_none());
        }
    }
}
