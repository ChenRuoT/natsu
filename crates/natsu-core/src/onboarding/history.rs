//! Port of the desktop app's `first_launch.rs`: the projects first launch
//! offers (saved Natsu sessions plus local Codex and Claude Code history) and
//! the import of that history into the desktop schema's `sessions` table.
//!
//! It works on its own connection to the database file, so the UI thread's
//! store stays free while a large history is read.
use rusqlite::{params, Connection, OpenFlags};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const MAX_FILES_PER_HISTORY_ROOT: usize = 600;
const MAX_DIRECTORY_ENTRIES: usize = 1_200;
const MAX_SCAN_ENTRIES: usize = 10_000;
const MAX_PROJECTS: usize = 100;
const PREVIEW_BYTES: u64 = 128 * 1024;
const MAX_TRANSCRIPT_BYTES: u64 = 16 * 1024 * 1024;
const MAX_IMPORT_BYTES: u64 = 128 * 1024 * 1024;
const MAX_RECORD_BYTES: usize = 512 * 1024;
const IMPORT_BATCH_SIZE: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Provider {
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

    /// `CODEX_HOME` / `CLAUDE_CONFIG_DIR`, else `~/.codex` / `~/.claude`.
    fn history_home(self) -> Option<PathBuf> {
        let (key, directory) = match self {
            Self::Codex => ("CODEX_HOME", ".codex"),
            Self::Claude => ("CLAUDE_CONFIG_DIR", ".claude"),
        };
        std::env::var_os(key)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| crate::accounts::home().map(|home| home.join(directory)))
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

/// Where each provider keeps its history. The real homes in the app; tests
/// point them at fixtures.
#[derive(Clone, Debug, Default)]
pub struct HistoryHomes(pub Vec<(Provider, PathBuf)>);

impl HistoryHomes {
    pub fn local() -> Self {
        Self(
            [Provider::Codex, Provider::Claude]
                .into_iter()
                .filter_map(|provider| Some((provider, provider.history_home()?)))
                .collect(),
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiscoveredProject {
    pub path: String,
    pub natsu_sessions: usize,
    pub codex_sessions: usize,
    pub claude_sessions: usize,
    updated_at: i64,
}

impl DiscoveredProject {
    /// A folder the user picked, with no history behind it.
    pub fn chosen(path: String) -> Self {
        Self {
            path,
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub imported: usize,
    pub existing: usize,
    pub too_large: usize,
    pub unreadable: usize,
    pub not_reached: usize,
    pub too_large_files: Vec<PathBuf>,
    pub unreadable_files: Vec<PathBuf>,
    pub not_reached_files: Vec<PathBuf>,
}

impl ImportReport {
    pub fn not_imported(&self) -> usize {
        self.too_large + self.unreadable + self.not_reached
    }

    pub fn can_retry(&self) -> bool {
        self.not_reached > 0
    }
}

enum SkipReason {
    TooLarge,
    Unreadable,
    Deferred,
}

struct HistoryFile {
    path: PathBuf,
    provider: Provider,
    provider_session_id: String,
    project: String,
    updated_at: i64,
}

fn sql<T>(result: rusqlite::Result<T>) -> Result<T, String> {
    result.map_err(|error| error.to_string())
}

fn open(database: &Path, read_only: bool) -> Result<Connection, String> {
    if database == Path::new(":memory:") {
        return Err("This database is in memory and cannot be shared".into());
    }
    let flags = if read_only {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    };
    let conn = sql(Connection::open_with_flags(database, flags))?;
    sql(conn.busy_timeout(std::time::Duration::from_secs(5)))?;
    Ok(conn)
}

/// first_launch_discover_projects: the most recent projects, by saved Natsu
/// sessions and local history, newest first.
pub fn discover_projects(
    database: Option<&Path>,
    homes: &HistoryHomes,
) -> Result<Vec<DiscoveredProject>, String> {
    let mut projects = match database {
        Some(database) => stored_projects(&open(database, true)?)?,
        None => HashMap::new(),
    };
    for history in local_histories(homes) {
        let project = projects
            .entry(project_key(&history.project))
            .or_insert_with(|| DiscoveredProject::chosen(history.project));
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

/// first_launch_import_sessions: copies local history for `paths` into the
/// desktop schema once. Each new row gets the folder as it was chosen.
pub fn import_sessions(
    database: &Path,
    paths: &[String],
    homes: &HistoryHomes,
) -> Result<ImportReport, String> {
    import_sessions_skipping(database, paths, homes, &HashSet::new())
}

/// Like [`import_sessions`], but skips paths already known to be unreadable
/// without re-reading them or charging them to the run's byte budget.
pub fn import_sessions_skipping(
    database: &Path,
    paths: &[String],
    homes: &HistoryHomes,
    known_unreadable: &HashSet<PathBuf>,
) -> Result<ImportReport, String> {
    import_sessions_with_budget(
        database,
        paths,
        homes,
        known_unreadable,
        MAX_TRANSCRIPT_BYTES,
        MAX_IMPORT_BYTES,
    )
}

struct PendingTranscript {
    history: HistoryFile,
    project: String,
    transcript: Transcript,
}

fn ensure_provider_session_index(conn: &Connection) {
    let Ok(wait) = conn.query_row("PRAGMA busy_timeout", [], |row| row.get::<_, u32>(0)) else {
        return;
    };
    if conn.busy_timeout(std::time::Duration::ZERO).is_ok() {
        let _ = conn.execute_batch(crate::store::HARNESS_PROVIDER_SESSION_INDEX);
        let _ = conn.busy_timeout(std::time::Duration::from_millis(wait.into()));
    }
}

fn load_stored_session_keys(conn: &Connection) -> rusqlite::Result<HashSet<(String, String)>> {
    let mut statement = conn.prepare(
        "SELECT harness, provider_session_id FROM sessions
         WHERE provider_session_id IS NOT NULL
           AND NULLIF(TRIM(provider_account_id), '') IS NULL
           AND cwd NOT LIKE 'remote://%'",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    rows.collect()
}

fn flush_transcript_batch(
    conn: &mut Connection,
    batch: &mut Vec<PendingTranscript>,
    stored_keys: &mut HashSet<(String, String)>,
    report: &mut ImportReport,
) -> Result<(), String> {
    if batch.is_empty() {
        return Ok(());
    }
    let tx = sql(conn.transaction())?;
    let mut batch_imported = 0usize;
    let mut batch_existing = 0usize;
    let mut committed_keys = Vec::with_capacity(batch.len());
    for item in batch.drain(..) {
        if sql(insert_transcript(
            &tx,
            &item.history,
            &item.project,
            item.transcript,
        ))? {
            batch_imported += 1;
        } else {
            batch_existing += 1;
        }
        committed_keys.push((
            item.history.provider.name().to_owned(),
            item.history.provider_session_id,
        ));
    }
    sql(tx.commit())?;
    report.imported += batch_imported;
    report.existing += batch_existing;
    stored_keys.extend(committed_keys);
    Ok(())
}

fn import_sessions_with_budget(
    database: &Path,
    paths: &[String],
    homes: &HistoryHomes,
    known_unreadable: &HashSet<PathBuf>,
    max_transcript_bytes: u64,
    max_import_bytes: u64,
) -> Result<ImportReport, String> {
    if paths.len() > MAX_PROJECTS {
        return Err("Too many projects to import".into());
    }
    let projects: HashMap<_, _> = paths
        .iter()
        .filter_map(|path| local_project(path))
        .map(|path| (project_key(&path), path))
        .collect();
    let mut report = ImportReport::default();
    if projects.is_empty() {
        return Ok(report);
    }
    let mut conn = open(database, false)?;
    ensure_provider_session_index(&conn);
    let mut stored_keys = sql(load_stored_session_keys(&conn))?;
    let mut batch = Vec::with_capacity(IMPORT_BATCH_SIZE);
    let mut budget = max_import_bytes;
    for history in local_histories(homes) {
        let Some(project) = projects.get(&project_key(&history.project)) else {
            continue;
        };
        if stored_keys.contains(&(
            history.provider.name().to_owned(),
            history.provider_session_id.clone(),
        )) {
            report.existing += 1;
            continue;
        }
        if known_unreadable.contains(&history.path) {
            report.unreadable += 1;
            report.unreadable_files.push(history.path);
            continue;
        }
        let transcript = match load_transcript(&history, max_transcript_bytes, &mut budget) {
            Ok(transcript) => transcript,
            Err(SkipReason::TooLarge) => {
                report.too_large += 1;
                report.too_large_files.push(history.path);
                continue;
            }
            Err(SkipReason::Unreadable) => {
                report.unreadable += 1;
                report.unreadable_files.push(history.path);
                continue;
            }
            Err(SkipReason::Deferred) => {
                report.not_reached += 1;
                report.not_reached_files.push(history.path);
                continue;
            }
        };
        batch.push(PendingTranscript {
            history,
            project: project.clone(),
            transcript,
        });
        if batch.len() >= IMPORT_BATCH_SIZE {
            flush_transcript_batch(&mut conn, &mut batch, &mut stored_keys, &mut report)?;
        }
    }
    flush_transcript_batch(&mut conn, &mut batch, &mut stored_keys, &mut report)?;
    Ok(report)
}

/// Windows paths compare without case.
pub fn project_key(path: &str) -> String {
    if cfg!(windows) {
        path.to_lowercase()
    } else {
        path.to_string()
    }
}

/// `path` as the desktop app records project folders: absolute, existing,
/// forward slashes, without Windows' verbatim prefix or a trailing slash.
pub fn local_project(path: &str) -> Option<String> {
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
    let path = slashed(path);
    #[cfg(windows)]
    let path = path.strip_prefix("//?/").unwrap_or(&path).to_owned();
    Some(path.trim_end_matches('/').to_owned())
}

fn slashed(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.into_owned()
    }
}

fn stored_projects(conn: &Connection) -> Result<HashMap<String, DiscoveredProject>, String> {
    let has_workers = sql(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='orchestration_workers')",
        [],
        |row| row.get::<_, bool>(0),
    ))?;
    let workers = if has_workers {
        "AND id NOT IN (SELECT session_id FROM orchestration_workers)"
    } else {
        ""
    };
    let mut statement = sql(conn.prepare(&format!(
        "SELECT cwd, COUNT(*), MAX(updated_at) FROM sessions
         WHERE has_user_message = 1 AND inbox_ask IS NULL AND sidebar_hidden = 0 {workers}
         GROUP BY cwd ORDER BY MAX(updated_at) DESC LIMIT ?1",
    )))?;
    let rows = sql(statement.query_map([MAX_PROJECTS as i64], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, i64>(2)?,
        ))
    }))?;
    let mut projects: HashMap<String, DiscoveredProject> = HashMap::new();
    for row in rows {
        let (path, count, updated_at) = sql(row)?;
        let Some(path) = local_project(&path) else {
            continue;
        };
        let project = projects
            .entry(project_key(&path))
            .or_insert_with(|| DiscoveredProject::chosen(path));
        project.natsu_sessions += usize::try_from(count).unwrap_or_default();
        project.updated_at = project.updated_at.max(updated_at);
    }
    Ok(projects)
}

fn local_histories(homes: &HistoryHomes) -> Vec<HistoryFile> {
    let mut histories = Vec::new();
    let mut seen = HashSet::new();
    for (provider, home) in &homes.0 {
        let provider = *provider;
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
        // The first record identifies a Codex thread; the first normal Claude
        // user message carries its real (unencoded) project path.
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

fn rollout_matches(path: &Path, id: &str) -> bool {
    path.file_name().is_some_and(|name| {
        let name = name.to_string_lossy();
        name.ends_with(&format!("-{id}.jsonl")) || name.ends_with(&format!("-{id}.jsonl.zst"))
    })
}

fn valid_thread_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn history_meta(record: &Value, provider: Provider, path: &Path) -> Option<(String, String)> {
    let (id, cwd) = match provider {
        Provider::Codex if record["type"] == "session_meta" => {
            let payload = &record["payload"];
            if payload["source"] == "subagent" || payload["source"].get("subagent").is_some() {
                return None;
            }
            let id = payload["id"].as_str()?;
            if !rollout_matches(path, id) {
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
    if !valid_thread_id(id) {
        return None;
    }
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

fn load_transcript(
    history: &HistoryFile,
    max_transcript_bytes: u64,
    budget: &mut u64,
) -> Result<Transcript, SkipReason> {
    let file = open_history_file(&history.path).map_err(|_| SkipReason::Unreadable)?;
    let file_len = file.metadata().map_err(|_| SkipReason::Unreadable)?.len();
    if file_len > max_transcript_bytes {
        return Err(SkipReason::TooLarge);
    }
    if *budget == 0 || file_len > *budget {
        return Err(SkipReason::Deferred);
    }
    let byte_limit = max_transcript_bytes.min(*budget);
    let reader = history_reader(&history.path, file).map_err(|_| SkipReason::Unreadable)?;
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
    match read {
        Ok(bytes) if bytes > max_transcript_bytes => Err(SkipReason::TooLarge),
        Ok(bytes) if bytes > *budget => Err(SkipReason::Deferred),
        Ok(bytes) => {
            *budget = budget.saturating_sub(bytes);
            if transcript.title.is_empty() {
                return Err(SkipReason::Unreadable);
            }
            if transcript.created_at == 0 {
                transcript.created_at = history.updated_at;
                transcript.updated_at = history.updated_at;
            }
            Ok(transcript)
        }
        Err(_) => {
            *budget = budget.saturating_sub(file_len);
            Err(SkipReason::Unreadable)
        }
    }
}

fn message_timestamp(record: &Value) -> Option<i64> {
    let timestamp = chrono::DateTime::parse_from_rfc3339(record["timestamp"].as_str()?).ok()?;
    Some(timestamp.timestamp_millis())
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

fn text_from_parts(content: &Value) -> Option<String> {
    let text = content
        .as_array()?
        .iter()
        .filter(|item| {
            item["type"]
                .as_str()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("text"))
        })
        .filter_map(|item| item["text"].as_str())
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    (!text.is_empty()).then_some(text)
}

fn message_from(record: &Value, provider: Provider) -> Option<(&'static str, String)> {
    let (role, message) = match provider {
        Provider::Codex if record["type"] == "event_msg" => {
            let payload = &record["payload"];
            match payload["type"].as_str()? {
                "user_message" => ("user", payload["message"].as_str()?.trim().to_owned()),
                "agent_message" => ("assistant", payload["message"].as_str()?.trim().to_owned()),
                "item_completed" => {
                    let item = &payload["item"];
                    let role = match item["type"].as_str()? {
                        "UserMessage" => "user",
                        "AgentMessage" => "assistant",
                        _ => return None,
                    };
                    (role, text_from_parts(&item["content"])?)
                }
                _ => return None,
            }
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
                text_from_parts(content)?
            };
            (role, text)
        }
        _ => return None,
    };
    (!message.is_empty()).then_some((role, message))
}

#[cfg(test)]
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
                std::env::temp_dir().join(format!("natsu-onboarding-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn write(&self, file: &str, records: &[Value]) -> PathBuf {
            let path = self.0.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let jsonl = records
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n");
            fs::write(&path, jsonl).unwrap();
            path
        }

        fn project(&self) -> String {
            local_project(&self.0.to_string_lossy()).unwrap()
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
        let project = fixture.project();
        let path = fixture.write("rollout-thread-1.jsonl", &[
            json!({"type":"session_meta", "payload":{"cwd":project, "id":"thread-1"}}),
            json!({"type":"turn_context", "payload":{"model":"gpt-test"}}),
            json!({"type":"response_item", "payload":{"role":"user", "content":"system context"}}),
            json!({"type":"event_msg", "timestamp":"2026-10-01T00:00:00Z", "payload":{"type":"user_message", "message":"First prompt"}}),
            json!({"type":"event_msg", "payload":{"type":"exec_command_end", "message":"Tool output"}}),
            json!({"type":"event_msg", "timestamp":"2026-10-01T00:00:05Z", "payload":{"type":"agent_message", "message":"First answer"}}),
        ]);
        let history = preview_history(path, Provider::Codex).unwrap();
        let database = fixture.0.join("natsu.db");
        drop(crate::store::Store::open_natsu(&database).unwrap());
        let conn = open(&database, false).unwrap();
        for expected_insert in [true, false] {
            let mut budget = MAX_IMPORT_BYTES;
            let transcript = load_transcript(&history, MAX_TRANSCRIPT_BYTES, &mut budget)
                .ok()
                .unwrap();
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
        drop(conn);
        let store = crate::store::Store::open_natsu(&database).unwrap();
        let session = store
            .sessions()
            .unwrap()
            .into_iter()
            .find(|session| session.cwd == project)
            .unwrap();
        assert_eq!(session.title, "First prompt");
        assert_eq!(session.provider, "codex");
        assert_eq!(session.provider_id.as_deref(), Some("thread-1"));
    }

    #[test]
    fn claude_import_uses_real_project_path_and_skips_tools_and_subagents() {
        let fixture = Fixture::new();
        let project = fixture.project();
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
        let transcript = load_transcript(&history, MAX_TRANSCRIPT_BYTES, &mut budget)
            .ok()
            .unwrap();
        assert_eq!(history.project, project);
        assert_eq!(transcript.model, "claude-test");
        assert_eq!(transcript.blocks.len(), 2);
        assert_eq!(transcript.blocks[1]["text"], "Answer");
        assert!(matches!(
            load_transcript(&history, MAX_TRANSCRIPT_BYTES, &mut 4),
            Err(SkipReason::Deferred)
        ));
    }

    #[test]
    fn compressed_codex_threads_include_later_plain_messages() {
        let fixture = Fixture::new();
        let project = fixture.project();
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
        let transcript = load_transcript(&history, MAX_TRANSCRIPT_BYTES, &mut budget)
            .ok()
            .unwrap();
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

    #[test]
    fn discovery_and_import_read_the_provider_homes() {
        let fixture = Fixture::new();
        let project_dir = fixture.0.join("app");
        fs::create_dir_all(&project_dir).unwrap();
        let project = local_project(&project_dir.to_string_lossy()).unwrap();
        let codex = fixture.0.join("codex-home");
        let claude = fixture.0.join("claude-home");
        fixture.write(
            "codex-home/sessions/2026/10/01/rollout-2026-thread-7.jsonl",
            &[
                json!({"type":"session_meta", "payload":{"cwd":project, "id":"thread-7"}}),
                json!({"type":"event_msg", "payload":{"type":"user_message", "message":"Codex prompt"}}),
            ],
        );
        fixture.write(
            "claude-home/projects/encoded/session-9.jsonl",
            &[json!({"type":"user", "cwd":project, "sessionId":"session-9", "message":{"content":"Claude prompt"}})],
        );
        let homes = HistoryHomes(vec![(Provider::Codex, codex), (Provider::Claude, claude)]);
        let database = fixture.0.join("natsu.db");
        drop(crate::store::Store::open_natsu(&database).unwrap());

        let found = discover_projects(Some(&database), &homes).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, project);
        assert_eq!((found[0].codex_sessions, found[0].claude_sessions), (1, 1));

        let report = import_sessions(&database, std::slice::from_ref(&project), &homes).unwrap();
        assert_eq!(
            report,
            ImportReport {
                imported: 2,
                ..ImportReport::default()
            }
        );
        let again = import_sessions(&database, std::slice::from_ref(&project), &homes).unwrap();
        assert_eq!(again.existing, 2);
        let found = discover_projects(Some(&database), &homes).unwrap();
        assert_eq!(found[0].natsu_sessions, 2);
        assert!(discover_projects(Some(Path::new(":memory:")), &homes).is_err());
    }

    #[test]
    fn codex_item_completed_messages_are_imported_with_title_and_both_roles() {
        let fixture = Fixture::new();
        let project = fixture.project();
        let path = fixture.write(
            "rollout-thread-2.jsonl",
            &[
                json!({"type":"session_meta", "payload":{"cwd":project, "id":"thread-2"}}),
                json!({"type":"turn_context", "payload":{"model":"gpt-codex"}}),
                json!({"type":"response_item", "payload":{"role":"user", "content":"injected context"}}),
                json!({"type":"event_msg", "timestamp":"2026-12-01T10:00:00Z", "payload":{"type":"item_completed", "item":{"type":"UserMessage", "content":[{"type":"text", "text":"New prompt line 1"},{"type":"text", "text":"line 2"}]}}}),
                json!({"type":"event_msg", "timestamp":"2026-12-01T10:00:04Z", "payload":{"type":"item_completed", "item":{"type":"AgentMessage", "content":[{"type":"Text", "text":"New answer"}]}}}),
            ],
        );
        let history = preview_history(path, Provider::Codex).unwrap();
        let mut budget = MAX_IMPORT_BYTES;
        let transcript = load_transcript(&history, MAX_TRANSCRIPT_BYTES, &mut budget)
            .ok()
            .unwrap();
        assert_eq!(transcript.title, "New prompt line 1");
        assert_eq!(transcript.model, "gpt-codex");
        assert_eq!(transcript.blocks.len(), 2);
        assert_eq!(transcript.blocks[0]["role"], "user");
        assert_eq!(transcript.blocks[0]["text"], "New prompt line 1\n\nline 2");
        assert_eq!(transcript.blocks[1]["role"], "assistant");
        assert_eq!(transcript.blocks[1]["text"], "New answer");
        assert_eq!(transcript.updated_at - transcript.created_at, 4_000);
    }

    #[test]
    fn import_reports_reasons_separately_and_retry_advances_past_budget_and_dead_files() {
        let fixture = Fixture::new();
        let project_dir = fixture.0.join("app");
        fs::create_dir_all(&project_dir).unwrap();
        let project = local_project(&project_dir.to_string_lossy()).unwrap();
        let codex = fixture.0.join("codex-home");
        let sessions_dir = codex.join("sessions/2026/12/01");
        fs::create_dir_all(&sessions_dir).unwrap();

        let write_rollout = |name: &str, records: &[Value]| {
            fixture.write(&format!("codex-home/sessions/2026/12/01/{name}"), records)
        };
        let oversized = write_rollout(
            "rollout-oversized.jsonl",
            &[
                json!({"type":"session_meta", "payload":{"cwd":project, "id":"oversized"}}),
                json!({"type":"event_msg", "payload":{"type":"user_message", "message":"Huge"}}),
            ],
        );
        fs::OpenOptions::new()
            .write(true)
            .open(&oversized)
            .unwrap()
            .set_len(MAX_TRANSCRIPT_BYTES + 1)
            .unwrap();

        let unreadable_1 = write_rollout(
            "rollout-unreadable-1.jsonl",
            &[
                json!({"type":"session_meta", "payload":{"cwd":project, "id":"unreadable-1"}}),
                json!({"type":"event_msg", "payload":{"type":"unknown_event", "message":"Ignored"}}),
            ],
        );
        let unreadable_2 = write_rollout(
            "rollout-unreadable-2.jsonl",
            &[
                json!({"type":"session_meta", "payload":{"cwd":project, "id":"unreadable-2"}}),
                json!({"type":"event_msg", "payload":{"type":"unknown_event", "message":"Ignored"}}),
            ],
        );
        let valid_1 = write_rollout(
            "rollout-valid-1.jsonl",
            &[
                json!({"type":"session_meta", "payload":{"cwd":project, "id":"valid-1"}}),
                json!({"type":"event_msg", "payload":{"type":"item_completed", "item":{"type":"UserMessage", "content":[{"type":"text", "text":"First valid"}]}}}),
            ],
        );
        let valid_2 = write_rollout(
            "rollout-valid-2.jsonl",
            &[
                json!({"type":"session_meta", "payload":{"cwd":project, "id":"valid-2"}}),
                json!({"type":"event_msg", "payload":{"type":"item_completed", "item":{"type":"UserMessage", "content":[{"type":"text", "text":"Second valid"}]}}}),
            ],
        );
        let max_valid = [unreadable_1, unreadable_2, valid_1, valid_2]
            .iter()
            .map(|p| fs::metadata(p).unwrap().len())
            .max()
            .unwrap();

        let homes = HistoryHomes(vec![(Provider::Codex, codex)]);
        let database = fixture.0.join("natsu.db");
        drop(crate::store::Store::open_natsu(&database).unwrap());
        let found = discover_projects(Some(&database), &homes).unwrap();
        assert_eq!(found[0].codex_sessions, 5);

        let mut known_unreadable = HashSet::new();
        let mut runs = 0;
        let last = loop {
            runs += 1;
            assert!(runs <= 6, "Retry must finish without looping forever");
            let report = import_sessions_with_budget(
                &database,
                std::slice::from_ref(&project),
                &homes,
                &known_unreadable,
                MAX_TRANSCRIPT_BYTES,
                max_valid,
            )
            .unwrap();
            assert_eq!(
                report.imported + report.existing + report.not_imported(),
                5,
                "every run's counts must add up to discovered files"
            );
            assert_eq!(report.too_large, 1);
            assert_eq!(report.too_large_files, vec![oversized.clone()]);
            known_unreadable.extend(report.unreadable_files.iter().cloned());
            if !report.can_retry() {
                break report;
            }
        };
        assert!(runs >= 3, "tight budget forces multiple Retry passes");
        assert_eq!(last.not_reached, 0);
        assert_eq!(last.too_large, 1);
        assert_eq!(last.unreadable, 2);
        assert_eq!(last.imported + last.existing, 2);
        assert!(!last.can_retry());
    }

    #[test]
    fn batched_import_handles_more_than_one_batch_and_deduplicates_on_reimport() {
        let fixture = Fixture::new();
        let project_dir = fixture.0.join("app");
        fs::create_dir_all(&project_dir).unwrap();
        let project = local_project(&project_dir.to_string_lossy()).unwrap();
        let codex = fixture.0.join("codex-home");
        let total = IMPORT_BATCH_SIZE + 25;
        for index in 0..total {
            let id = format!("thread-{index:03}");
            fixture.write(
                &format!("codex-home/sessions/2026/12/01/rollout-2026-{id}.jsonl"),
                &[
                    json!({"type":"session_meta", "payload":{"cwd":project, "id":id}}),
                    json!({"type":"event_msg", "payload":{"type":"user_message", "message":format!("Prompt {index}")}}),
                ],
            );
        }
        let homes = HistoryHomes(vec![(Provider::Codex, codex)]);
        let database = fixture.0.join("natsu.db");
        drop(crate::store::Store::open_natsu(&database).unwrap());

        let first = import_sessions(&database, std::slice::from_ref(&project), &homes).unwrap();
        assert_eq!(
            first,
            ImportReport {
                imported: total,
                ..ImportReport::default()
            }
        );

        let conn = open(&database, true).unwrap();
        let stored: i64 = conn
            .query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get(0))
            .unwrap();
        assert_eq!(stored, total as i64);
        drop(conn);

        let second = import_sessions(&database, std::slice::from_ref(&project), &homes).unwrap();
        assert_eq!(
            second,
            ImportReport {
                existing: total,
                ..ImportReport::default()
            }
        );
    }

    #[test]
    fn preloaded_dedup_ignores_account_scoped_and_remote_sessions_and_isolates_providers() {
        let fixture = Fixture::new();
        let project_dir = fixture.0.join("app");
        fs::create_dir_all(&project_dir).unwrap();
        let project = local_project(&project_dir.to_string_lossy()).unwrap();
        let codex = fixture.0.join("codex-home");
        let claude = fixture.0.join("claude-home");

        for id in [
            "acct-session",
            "remote-session",
            "shared-id",
            "local-existing",
        ] {
            fixture.write(
                &format!("codex-home/sessions/2026/12/01/rollout-2026-{id}.jsonl"),
                &[
                    json!({"type":"session_meta", "payload":{"cwd":project, "id":id}}),
                    json!({"type":"event_msg", "payload":{"type":"user_message", "message":format!("Codex {id}")}}),
                ],
            );
        }
        fixture.write(
            "claude-home/projects/encoded/shared-id.jsonl",
            &[json!({"type":"user", "cwd":project, "sessionId":"shared-id", "message":{"content":"Claude shared"}})],
        );

        let database = fixture.0.join("natsu.db");
        drop(crate::store::Store::open_natsu(&database).unwrap());
        let conn = open(&database, false).unwrap();
        // Account-scoped session with same provider_session_id must not block local import.
        conn.execute(
            "INSERT INTO sessions (id, cwd, harness, model, runtime_mode, title, provider_session_id,
                provider_account_id, blocks_json, created_at, updated_at, has_user_message)
             VALUES ('s-acct', ?1, 'codex', 'm', 'supervised', 'Acct', 'acct-session', 'acct-1', '[]', 1, 1, 1)",
            params![project],
        )
        .unwrap();
        // Remote session with same provider_session_id must not block local import.
        conn.execute(
            "INSERT INTO sessions (id, cwd, harness, model, runtime_mode, title, provider_session_id,
                blocks_json, created_at, updated_at, has_user_message)
             VALUES ('s-remote', 'remote://host/app', 'codex', 'm', 'supervised', 'Remote', 'remote-session', '[]', 1, 1, 1)",
            [],
        )
        .unwrap();
        // Existing local session with whitespace-only provider_account_id must be deduplicated.
        conn.execute(
            "INSERT INTO sessions (id, cwd, harness, model, runtime_mode, title, provider_session_id,
                provider_account_id, blocks_json, created_at, updated_at, has_user_message)
             VALUES ('s-local', ?1, 'codex', 'm', 'supervised', 'Local', 'local-existing', '   ', '[]', 1, 1, 1)",
            params![project],
        )
        .unwrap();
        drop(conn);

        let homes = HistoryHomes(vec![(Provider::Codex, codex), (Provider::Claude, claude)]);
        let report = import_sessions(&database, std::slice::from_ref(&project), &homes).unwrap();
        assert_eq!(
            report,
            ImportReport {
                imported: 4,
                existing: 1,
                ..ImportReport::default()
            }
        );

        let again = import_sessions(&database, std::slice::from_ref(&project), &homes).unwrap();
        assert_eq!(
            again,
            ImportReport {
                existing: 5,
                ..ImportReport::default()
            }
        );
    }

    #[test]
    fn dedup_queries_use_harness_provider_session_partial_index() {
        let fixture = Fixture::new();
        let database = fixture.0.join("natsu.db");
        drop(crate::store::Store::open_natsu(&database).unwrap());
        let conn = open(&database, false).unwrap();

        let explain = |sql: &str, params: &[&dyn rusqlite::ToSql]| -> Vec<String> {
            conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap()
                .query_map(params, |row| row.get::<_, String>(3))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };

        let exists_plan = explain(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE harness = ?1 AND provider_session_id = ?2
                AND NULLIF(TRIM(provider_account_id), '') IS NULL AND cwd NOT LIKE 'remote://%')",
            &[&"codex", &"thread-1"],
        );
        let exists_joined = exists_plan.join("\n");
        assert!(
            exists_plan.iter().any(|line| {
                line.contains("SEARCH sessions USING INDEX idx_sessions_harness_provider_session_id")
            }),
            "expected EXISTS dedup query to use idx_sessions_harness_provider_session_id:\n{exists_joined}"
        );
        assert!(
            !exists_plan
                .iter()
                .any(|line| line.contains("SCAN sessions")),
            "expected no full table scan in EXISTS dedup query:\n{exists_joined}"
        );

        let insert_plan = explain(
            "INSERT INTO sessions (id, cwd, harness, model, runtime_mode, title, provider_session_id,
                blocks_json, created_at, updated_at, has_user_message)
             SELECT ?1, ?2, ?3, ?4, 'supervised', ?5, ?6, ?7, ?8, ?9, 1
             WHERE NOT EXISTS (SELECT 1 FROM sessions WHERE harness = ?3 AND provider_session_id = ?6
                AND NULLIF(TRIM(provider_account_id), '') IS NULL AND cwd NOT LIKE 'remote://%')",
            &[
                &"id-1",
                &"/tmp/project",
                &"codex",
                &"gpt-test",
                &"Title",
                &"thread-1",
                &"[]",
                &1_i64,
                &1_i64,
            ],
        );
        let insert_joined = insert_plan.join("\n");
        assert!(
            insert_plan.iter().any(|line| {
                line.contains("SEARCH sessions USING INDEX idx_sessions_harness_provider_session_id")
            }),
            "expected INSERT WHERE NOT EXISTS to use idx_sessions_harness_provider_session_id:\n{insert_joined}"
        );
        assert!(
            !insert_plan
                .iter()
                .any(|line| line.contains("SCAN sessions")),
            "expected no full table scan in INSERT WHERE NOT EXISTS:\n{insert_joined}"
        );
    }
}
