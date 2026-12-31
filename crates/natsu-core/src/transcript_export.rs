//! Markdown and JSON transcript exporters for single sessions and batch archives.
use crate::{
    store::{Session, Store},
    tool::ToolCall,
    transcript::{Row, Transcript},
};
use chrono::{DateTime, SecondsFormat};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fmt::Write as _, path::Path};

/// Schema version embedded in exported JSON payloads.
pub const EXPORT_SCHEMA_VERSION: u32 = 1;

/// Supported transcript export formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ExportFormat {
    Markdown,
    Json,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Markdown => "md",
            ExportFormat::Json => "json",
        }
    }
}

/// Options controlling Markdown transcript rendering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MarkdownExportOptions {
    pub include_tools: bool,
    pub include_reasoning: bool,
}

impl Default for MarkdownExportOptions {
    fn default() -> Self {
        Self {
            include_tools: true,
            include_reasoning: true,
        }
    }
}

/// A logical message aggregated from consecutive `Row` chunks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportMessage {
    pub role: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_at: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub delivered: bool,
}

/// Single-session JSON export payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionExport {
    pub schema_version: u32,
    pub exported_at: u64,
    pub session: Session,
    pub messages: Vec<ExportMessage>,
}

/// Details of a session that could not be exported during a batch run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchExportFailure {
    pub session_id: i64,
    pub title: String,
    pub error: String,
}

/// Multi-session JSON export archive payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchExport {
    pub schema_version: u32,
    pub exported_at: u64,
    pub sessions: Vec<SessionExport>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<BatchExportFailure>,
}

/// Summary of a batch export run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BatchExportReport {
    pub exported: usize,
    pub failed: Vec<BatchExportFailure>,
}

/// Groups consecutive `Row` chunks into logical messages by `Row.first` and role transitions,
/// preserving full UTF-8 text without truncation.
pub fn aggregate_rows(rows: &[Row]) -> Vec<ExportMessage> {
    let mut messages = Vec::new();
    let mut start = 0;
    while start < rows.len() {
        let end = rows[start + 1..]
            .iter()
            .position(|row| row.first || row.role != rows[start].role)
            .map_or(rows.len(), |next| start + 1 + next);
        let group = &rows[start..end];
        let total_len: usize = group.iter().map(|r| r.text.len()).sum();
        let mut text = String::with_capacity(total_len);
        for row in group {
            text.push_str(&row.text);
        }
        let sent_at = group.iter().find_map(|r| r.sent_at);
        let delivered = group.iter().any(|r| r.delivered);
        messages.push(ExportMessage {
            role: rows[start].role.clone(),
            text,
            sent_at,
            delivered,
        });
        start = end;
    }
    messages
}

/// Loads the complete transcript for `session_id`, including any earlier paged turns.
pub fn load_full_transcript(store: &Store, session_id: i64) -> Result<Transcript, String> {
    let recent = store.load(session_id)?;
    let Some(before) = store.history_before(session_id)? else {
        return Ok(recent);
    };
    let older = store.load_before(session_id, before, true)?;
    if older.rows.is_empty() {
        return Ok(recent);
    }
    let mut rows = older.rows;
    rows.extend(recent.rows);
    Ok(Transcript { rows })
}

/// Formats a Unix millisecond timestamp as an RFC 3339 UTC string.
fn format_timestamp_ms(ms: u64) -> Option<String> {
    if ms == 0 {
        return None;
    }
    let millis = i64::try_from(ms).ok()?;
    DateTime::from_timestamp_millis(millis).map(|dt| dt.to_rfc3339_opts(SecondsFormat::Secs, true))
}

/// Returns a Markdown code fence safely longer than any backtick run inside `content`.
fn fenced_block(lang: &str, content: &str) -> String {
    let mut longest = 0usize;
    let mut current = 0usize;
    for ch in content.chars() {
        if ch == '`' {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }
    let fence = "`".repeat(longest.max(2) + 1);
    let body = content.trim_end_matches('\n');
    format!("{fence}{lang}\n{body}\n{fence}")
}

fn role_heading(role: &str) -> String {
    match role {
        "user" => "User".into(),
        "assistant" => "Assistant".into(),
        "mono-system" => "System".into(),
        "error" => "Error".into(),
        other => other.into(),
    }
}

fn render_tool_markdown(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Ok(tool) = serde_json::from_str::<ToolCall>(trimmed) {
        let (action, target) = tool.summary();
        let target = target.split_whitespace().collect::<Vec<_>>().join(" ");
        let summary_text = format!("{action} {target}").trim().to_string();
        let summary = if summary_text.is_empty() {
            format!("Tool: {}", tool.name)
        } else {
            format!("Tool: {summary_text}")
        };
        let mut body = String::new();
        let input = tool.input_detail();
        let input = input.trim();
        if !input.is_empty() {
            let lang = if serde_json::from_str::<serde_json::Value>(input).is_ok() {
                "json"
            } else {
                ""
            };
            body.push_str(&fenced_block(lang, input));
        }
        let output = tool.output.trim();
        if !output.is_empty() {
            if !body.is_empty() {
                body.push_str("\n\n");
            }
            body.push_str(&fenced_block("", output));
        }
        if body.is_empty() {
            format!("<details>\n<summary>{summary}</summary>\n</details>\n")
        } else {
            format!("<details>\n<summary>{summary}</summary>\n\n{body}\n\n</details>\n")
        }
    } else {
        let block = fenced_block("", trimmed);
        format!("<details>\n<summary>Tool</summary>\n\n{block}\n\n</details>\n")
    }
}

fn render_reasoning_markdown(text: &str) -> String {
    let body = text.trim();
    format!("<details>\n<summary>Reasoning</summary>\n\n{body}\n\n</details>\n")
}

/// Renders a session and its transcript as Markdown with default options (including collapsible
/// tool calls and reasoning blocks).
pub fn export_markdown(session: &Session, transcript: &Transcript) -> String {
    export_markdown_with_options(session, transcript, &MarkdownExportOptions::default())
}

/// Renders a session and its transcript as Markdown with explicit options.
pub fn export_markdown_with_options(
    session: &Session,
    transcript: &Transcript,
    options: &MarkdownExportOptions,
) -> String {
    let mut out = String::new();
    let title = session.title.trim();
    let title = if title.is_empty() {
        "Untitled session"
    } else {
        title
    };
    let _ = writeln!(out, "# {title}\n");
    let _ = writeln!(out, "- **Session ID**: {}", session.id);
    if !session.provider.trim().is_empty() {
        let _ = writeln!(out, "- **Provider**: {}", session.provider.trim());
    }
    if !session.cwd.trim().is_empty() {
        let _ = writeln!(out, "- **Working Directory**: `{}`", session.cwd.trim());
    }
    if let Some(updated) = format_timestamp_ms(session.updated_at) {
        let _ = writeln!(out, "- **Updated**: {updated}");
    }
    if session.archived {
        let _ = writeln!(out, "- **Archived**: yes");
    }
    out.push_str("\n---\n\n");

    let messages = aggregate_rows(&transcript.rows);
    let mut rendered_any = false;
    for message in messages {
        if message.text.trim().is_empty() {
            continue;
        }
        match message.role.as_str() {
            "tool" => {
                if !options.include_tools {
                    continue;
                }
                if rendered_any {
                    out.push('\n');
                }
                out.push_str(&render_tool_markdown(&message.text));
                rendered_any = true;
            }
            "reasoning" => {
                if !options.include_reasoning {
                    continue;
                }
                if rendered_any {
                    out.push('\n');
                }
                out.push_str(&render_reasoning_markdown(&message.text));
                rendered_any = true;
            }
            role => {
                if rendered_any {
                    out.push('\n');
                }
                let heading = role_heading(role);
                if let Some(ts) = message.sent_at.and_then(format_timestamp_ms) {
                    let _ = writeln!(out, "## {heading} ({ts})\n");
                } else {
                    let _ = writeln!(out, "## {heading}\n");
                }
                out.push_str(message.text.trim_end_matches('\n'));
                out.push('\n');
                rendered_any = true;
            }
        }
    }

    if !rendered_any {
        out.push_str("_No messages._\n");
    }
    out
}

/// Builds a structured `SessionExport` value ready for JSON serialization.
pub fn build_session_export(session: &Session, transcript: &Transcript) -> SessionExport {
    SessionExport {
        schema_version: EXPORT_SCHEMA_VERSION,
        exported_at: crate::time::now_ms(),
        session: session.clone(),
        messages: aggregate_rows(&transcript.rows),
    }
}

/// Serializes a session and its transcript as pretty-printed JSON.
pub fn export_json(session: &Session, transcript: &Transcript) -> Result<String, String> {
    let payload = build_session_export(session, transcript);
    serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())
}

/// Serializes a session and its transcript in the requested format.
pub fn export_session(
    session: &Session,
    transcript: &Transcript,
    format: ExportFormat,
) -> Result<String, String> {
    match format {
        ExportFormat::Markdown => Ok(export_markdown(session, transcript)),
        ExportFormat::Json => export_json(session, transcript),
    }
}

fn is_windows_reserved_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name);
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Sanitizes a session title into a cross-platform filename stem (without extension).
pub fn sanitize_filename(title: &str, session_id: i64) -> String {
    const MAX_CHARS: usize = 80;
    let mut cleaned = String::new();
    let mut prev_sep = false;

    for ch in title.trim().chars() {
        let invalid =
            ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|');
        if invalid {
            if !prev_sep && !cleaned.is_empty() {
                cleaned.push('-');
                prev_sep = true;
            }
        } else if ch.is_whitespace() {
            if !prev_sep && !cleaned.is_empty() {
                cleaned.push(' ');
                prev_sep = true;
            }
        } else {
            cleaned.push(ch);
            prev_sep = false;
        }
    }

    let trimmed = cleaned
        .trim_matches(|c: char| c.is_whitespace() || c == '.' || c == '-')
        .chars()
        .take(MAX_CHARS)
        .collect::<String>();
    let trimmed = trimmed
        .trim_matches(|c: char| c.is_whitespace() || c == '.' || c == '-')
        .to_string();

    if trimmed.is_empty() {
        return format!("session-{session_id}");
    }
    if is_windows_reserved_name(&trimmed) {
        return format!("{trimmed}-{session_id}");
    }
    trimmed
}

/// Suggests a default filename (with extension) for exporting a single session.
pub fn suggested_filename(session: &Session, format: ExportFormat) -> String {
    format!(
        "{}.{}",
        sanitize_filename(&session.title, session.id),
        format.extension()
    )
}

/// Returns a case-insensitively unique filename within `used`, appending `-<session_id>` on collisions.
pub fn unique_filename(
    base: &str,
    session_id: i64,
    extension: &str,
    used: &mut HashSet<String>,
) -> String {
    let first = format!("{base}.{extension}");
    if used.insert(first.to_lowercase()) {
        return first;
    }
    let with_id = format!("{base}-{session_id}.{extension}");
    if used.insert(with_id.to_lowercase()) {
        return with_id;
    }
    let mut n = 2usize;
    loop {
        let candidate = format!("{base}-{session_id}-{n}.{extension}");
        if used.insert(candidate.to_lowercase()) {
            return candidate;
        }
        n += 1;
    }
}

/// Exports every session in `store` as an individual Markdown file inside `dir`.
/// Unreachable or unreadable sessions are skipped and recorded in `BatchExportReport::failed`.
pub fn export_all_to_markdown_dir(store: &Store, dir: &Path) -> Result<BatchExportReport, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let sessions = store.sessions()?;
    let mut used = HashSet::new();
    let mut report = BatchExportReport::default();

    for session in sessions {
        match load_full_transcript(store, session.id) {
            Ok(transcript) => {
                let content = export_markdown(&session, &transcript);
                let base = sanitize_filename(&session.title, session.id);
                let filename = unique_filename(&base, session.id, "md", &mut used);
                let target = dir.join(filename);
                match std::fs::write(&target, content) {
                    Ok(()) => report.exported += 1,
                    Err(err) => report.failed.push(BatchExportFailure {
                        session_id: session.id,
                        title: session.title,
                        error: err.to_string(),
                    }),
                }
            }
            Err(error) => report.failed.push(BatchExportFailure {
                session_id: session.id,
                title: session.title,
                error,
            }),
        }
    }

    Ok(report)
}

/// Exports every session in `store` into a single JSON archive file at `path`.
/// Unreachable or unreadable sessions are skipped and recorded in both the JSON `failed` array
/// and `BatchExportReport::failed`.
pub fn export_all_to_json_file(store: &Store, path: &Path) -> Result<BatchExportReport, String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let sessions = store.sessions()?;
    let mut exported = Vec::new();
    let mut failed = Vec::new();

    for session in sessions {
        match load_full_transcript(store, session.id) {
            Ok(transcript) => exported.push(build_session_export(&session, &transcript)),
            Err(error) => failed.push(BatchExportFailure {
                session_id: session.id,
                title: session.title,
                error,
            }),
        }
    }

    let payload = BatchExport {
        schema_version: EXPORT_SCHEMA_VERSION,
        exported_at: crate::time::now_ms(),
        sessions: exported,
        failed: failed.clone(),
    };
    let json = serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?;
    std::fs::write(path, json).map_err(|e| e.to_string())?;

    Ok(BatchExportReport {
        exported: payload.sessions.len(),
        failed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool::ToolState;

    fn sample_session(id: i64, title: &str) -> Session {
        Session {
            id,
            title: title.into(),
            provider: "claude".into(),
            cwd: "/tmp/demo-repo".into(),
            provider_id: Some("prov-123".into()),
            has_messages: true,
            updated_at: 1_700_000_000_000,
            archived: false,
            pinned: false,
            work_item: None,
        }
    }

    #[test]
    fn aggregates_multi_row_unicode_messages_without_truncation() {
        let mut transcript = Transcript::default();
        transcript.begin("user");
        let long_unicode = "排查日志 🙂e\u{301}漢字\n".repeat(400);
        transcript.append(&long_unicode);
        assert!(
            transcript.rows.len() > 3,
            "fixture must span multiple Row chunks"
        );

        transcript.begin("assistant");
        transcript.append("已定位根因。");

        let messages = aggregate_rows(&transcript.rows);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].role, "user");
        assert_eq!(messages[0].text, long_unicode);
        assert!(messages[0].sent_at.is_some());
        assert_eq!(messages[1].role, "assistant");
        assert_eq!(messages[1].text, "已定位根因。");
    }

    #[test]
    fn exports_markdown_for_legacy_session_without_sent_at() {
        let mut session = sample_session(7, "Legacy Session");
        session.updated_at = 0;
        let transcript = Transcript {
            rows: vec![
                Row {
                    role: "user".into(),
                    text: "Hello ".into(),
                    first: true,
                    sent_at: None,
                    delivered: false,
                },
                Row {
                    role: "user".into(),
                    text: "world".into(),
                    first: false,
                    sent_at: None,
                    delivered: false,
                },
                Row {
                    role: "assistant".into(),
                    text: "Hi there!".into(),
                    first: true,
                    sent_at: None,
                    delivered: true,
                },
            ],
        };

        let md = export_markdown(&session, &transcript);
        assert!(md.contains("# Legacy Session"));
        assert!(md.contains("- **Session ID**: 7"));
        assert!(!md.contains("**Updated**"));
        assert!(md.contains("## User\n\nHello world\n"));
        assert!(md.contains("## Assistant\n\nHi there!\n"));
    }

    #[test]
    fn renders_tool_and_reasoning_rows_and_respects_options() {
        let session = sample_session(9, "Debug Trace");
        let tool = ToolCall {
            id: "call-1".into(),
            name: "bash".into(),
            input: r#"{"command":"cargo test"}"#.into(),
            output: "test result: ok\n```nested```".into(),
            state: ToolState::Completed,
            panel: None,
            display: None,
        };
        let transcript = Transcript {
            rows: vec![
                Row {
                    role: "user".into(),
                    text: "Run tests".into(),
                    first: true,
                    sent_at: Some(1_700_000_000_000),
                    delivered: false,
                },
                Row {
                    role: "reasoning".into(),
                    text: "Checking the workspace tests first.".into(),
                    first: true,
                    sent_at: None,
                    delivered: false,
                },
                Row {
                    role: "tool".into(),
                    text: serde_json::to_string(&tool).unwrap(),
                    first: true,
                    sent_at: None,
                    delivered: false,
                },
                Row {
                    role: "assistant".into(),
                    text: "All tests pass.".into(),
                    first: true,
                    sent_at: Some(1_700_000_060_000),
                    delivered: true,
                },
            ],
        };

        let md = export_markdown(&session, &transcript);
        assert!(md.contains("<summary>Reasoning</summary>"));
        assert!(md.contains("Checking the workspace tests first."));
        assert!(md.contains("<summary>Tool:"));
        assert!(md.contains("cargo test"));
        assert!(md.contains("````\ntest result: ok\n```nested```\n````"));
        assert!(md.contains("## User (2023-11-14T22:13:20Z)"));
        assert!(md.contains("All tests pass."));

        let stripped = export_markdown_with_options(
            &session,
            &transcript,
            &MarkdownExportOptions {
                include_tools: false,
                include_reasoning: false,
            },
        );
        assert!(!stripped.contains("<summary>Reasoning</summary>"));
        assert!(!stripped.contains("<summary>Tool:"));
        assert!(stripped.contains("All tests pass."));
    }

    #[test]
    fn exports_structured_json_with_schema_version_and_round_trips() {
        let session = sample_session(42, "JSON Export");
        let mut transcript = Transcript::default();
        transcript.begin("user");
        transcript.append("Explain architecture");
        transcript.begin("assistant");
        transcript.append("It has core and gpui crates.");

        let json = export_json(&session, &transcript).unwrap();
        let decoded: SessionExport = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.schema_version, EXPORT_SCHEMA_VERSION);
        assert_eq!(decoded.session, session);
        assert_eq!(decoded.messages.len(), 2);
        assert_eq!(decoded.messages[0].text, "Explain architecture");
        assert_eq!(decoded.messages[1].text, "It has core and gpui crates.");
    }

    #[test]
    fn sanitizes_illegal_filename_characters_and_reserved_names() {
        assert_eq!(
            sanitize_filename("fix: path/to\\file*name?<>|\"", 12),
            "fix-path-to-file-name"
        );
        assert_eq!(sanitize_filename("   ...  ", 5), "session-5");
        assert_eq!(sanitize_filename("CON", 8), "CON-8");
        assert_eq!(sanitize_filename("nul.txt", 9), "nul.txt-9");
        assert_eq!(sanitize_filename("排查 / 日志", 3), "排查 日志");
    }

    #[test]
    fn exports_placeholder_for_empty_transcript() {
        let session = sample_session(1, "");
        let md = export_markdown(&session, &Transcript::default());
        assert!(md.contains("# Untitled session"));
        assert!(md.contains("_No messages._"));
    }

    #[test]
    fn deduplicates_filenames_case_insensitively_in_batch_export() {
        let mut used = HashSet::new();
        assert_eq!(unique_filename("Report", 1, "md", &mut used), "Report.md");
        assert_eq!(unique_filename("report", 2, "md", &mut used), "report-2.md");
        assert_eq!(
            unique_filename("REPORT", 2, "md", &mut used),
            "REPORT-2-2.md"
        );
    }

    #[test]
    fn batch_exports_to_markdown_dir_and_json_file_with_duplicate_titles() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("natsu.db");
        let mut store = Store::open(&db_path).unwrap();

        let first = store.create("claude", "/tmp/project").unwrap();
        store.title(first.id, "Incident / Review").unwrap();
        let mut t1 = Transcript::default();
        t1.begin("user");
        t1.append("First session prompt");
        t1.begin("assistant");
        t1.append("First session answer");
        store.write_rows(first.id, 0, &t1.rows).unwrap();

        let second = store.create("codex", "/tmp/project").unwrap();
        store.title(second.id, "Incident / Review").unwrap();
        let mut t2 = Transcript::default();
        t2.begin("user");
        t2.append("Second session prompt");
        store.write_rows(second.id, 0, &t2.rows).unwrap();

        let md_dir = dir.path().join("md-out");
        let md_report = export_all_to_markdown_dir(&store, &md_dir).unwrap();
        assert_eq!(md_report.exported, 2);
        assert!(md_report.failed.is_empty());

        let mut files: Vec<String> = std::fs::read_dir(&md_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        files.sort();
        assert_eq!(files.len(), 2);
        assert!(files.iter().any(|name| name == "Incident Review.md"));
        assert!(files
            .iter()
            .any(|name| name.starts_with("Incident Review-") && name.ends_with(".md")));

        let json_path = dir.path().join("all.json");
        let json_report = export_all_to_json_file(&store, &json_path).unwrap();
        assert_eq!(json_report.exported, 2);
        assert!(json_report.failed.is_empty());

        let archive: BatchExport =
            serde_json::from_str(&std::fs::read_to_string(&json_path).unwrap()).unwrap();
        assert_eq!(archive.schema_version, EXPORT_SCHEMA_VERSION);
        assert_eq!(archive.sessions.len(), 2);
        assert!(archive.failed.is_empty());
    }
}
