//! Markdown and JSON transcript exporters for single sessions and batch archives.
use crate::{
    store::{Session, Store},
    tool::ToolCall,
    transcript::{Row, Transcript},
};
use chrono::{DateTime, SecondsFormat};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fmt::Write as _, io::Write as _, path::Path};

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

/// Shared by both formats and every export entry point.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportOptions {
    pub include_tools: bool,
    pub include_reasoning: bool,
    pub include_metadata: bool,
}
impl ExportOptions {
    pub const FULL: Self = Self {
        include_tools: true,
        include_reasoning: true,
        include_metadata: true,
    };

    fn messages(self, transcript: &Transcript) -> Vec<ExportMessage> {
        aggregate_rows(&transcript.rows)
            .into_iter()
            .filter_map(|mut message| {
            match message.role.as_str() {
                "user" | "assistant" => (),
                "reasoning" if self.include_reasoning => (),
                "tool" if self.include_tools => {
                    // Never pass through an opaque tool envelope, panel or display metadata.
                    let tool: ToolCall = serde_json::from_str(&message.text).ok()?;
                    message.text = serde_json::json!({
                        "name":tool.name, "input":tool.input, "output":tool.output, "state":tool.state
                    }).to_string();
                }
                _ => return None,
            }
            if !self.include_metadata {
                message.sent_at = None;
                message.delivered = false;
            }
            Some(message)
        })
            .collect()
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exported_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionMetadata>,
    pub messages: Vec<ExportMessage>,
}

// Deliberately exclude provider resume IDs, work items and future Session fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionMetadata {
    id: i64,
    title: String,
    provider: String,
    cwd: String,
    updated_at: u64,
    archived: bool,
}

/// Summary of a batch export run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BatchExportReport {
    pub exported: usize,
    pub failed: usize,
}

/// Groups consecutive `Row` chunks into logical messages by `Row.first` and role transitions,
/// preserving full UTF-8 text without truncation.
fn aggregate_rows(rows: &[Row]) -> Vec<ExportMessage> {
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
    store.export_transcript(session_id)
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
    let tool: serde_json::Value = serde_json::from_str(raw).expect("projected tool");
    let name = tool["name"]
        .as_str()
        .unwrap_or_default()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let input = fenced_block("", tool["input"].as_str().unwrap_or_default());
    let output = fenced_block("", tool["output"].as_str().unwrap_or_default());
    format!("<details>\n<summary>Tool: {name}</summary>\n\n{input}\n\n{output}\n\n</details>\n")
}

fn render_reasoning_markdown(text: &str) -> String {
    let body = text.trim();
    format!("<details>\n<summary>Reasoning</summary>\n\n{body}\n\n</details>\n")
}

fn export_markdown(session: &Session, transcript: &Transcript, options: ExportOptions) -> String {
    let mut out = String::new();
    if options.include_metadata {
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
    }
    let messages = options.messages(transcript);
    let mut rendered_any = false;
    for message in messages {
        if message.text.trim().is_empty() {
            continue;
        }
        match message.role.as_str() {
            "tool" => {
                if rendered_any {
                    out.push('\n');
                }
                out.push_str(&render_tool_markdown(&message.text));
                rendered_any = true;
            }
            "reasoning" => {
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

fn build_session_export(
    session: &Session,
    transcript: &Transcript,
    options: ExportOptions,
) -> SessionExport {
    SessionExport {
        schema_version: EXPORT_SCHEMA_VERSION,
        exported_at: options.include_metadata.then(crate::time::now_ms),
        session: options.include_metadata.then(|| SessionMetadata {
            id: session.id,
            title: session.title.clone(),
            provider: session.provider.clone(),
            cwd: session.cwd.clone(),
            updated_at: session.updated_at,
            archived: session.archived,
        }),
        messages: options.messages(transcript),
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
        return format!("session-{session_id}-{trimmed}");
    }
    trimmed
}

pub fn suggested_filename(
    session: &Session,
    format: ExportFormat,
    options: ExportOptions,
) -> String {
    let base = if options.include_metadata {
        sanitize_filename(&session.title, session.id)
    } else {
        "conversation".into()
    };
    format!("{base}.{}", format.extension())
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

/// Reserve the destination atomically, even if the picker previously saw it as free.
fn create(path: &Path) -> Result<std::fs::File, String> {
    std::fs::File::create_new(path).map_err(|e| e.to_string())
}

pub fn export_single(
    session: &Session,
    transcript: &Transcript,
    format: ExportFormat,
    options: ExportOptions,
    path: &Path,
) -> Result<BatchExportReport, String> {
    let mut file = create(path)?;
    match format {
        ExportFormat::Markdown => file
            .write_all(export_markdown(session, transcript, options).as_bytes())
            .map_err(|e| e.to_string())?,
        ExportFormat::Json => {
            serde_json::to_writer_pretty(file, &build_session_export(session, transcript, options))
                .map_err(|e| e.to_string())?
        }
    }
    Ok(BatchExportReport {
        exported: 1,
        failed: 0,
    })
}

/// Stream one conversation at a time. The loader holds the store lock only during reads.
pub fn export_batch(
    sessions: &[Session],
    format: ExportFormat,
    options: ExportOptions,
    path: &Path,
    load: impl Fn(i64) -> Result<Transcript, String>,
) -> Result<BatchExportReport, String> {
    let mut report = BatchExportReport::default();
    let mut used = HashSet::new();
    let mut archive = match format {
        ExportFormat::Markdown => {
            std::fs::create_dir_all(path).map_err(|e| e.to_string())?;
            for entry in std::fs::read_dir(path).map_err(|e| e.to_string())? {
                used.insert(
                    entry
                        .map_err(|e| e.to_string())?
                        .file_name()
                        .to_string_lossy()
                        .to_lowercase(),
                );
            }
            None
        }
        ExportFormat::Json => {
            let mut file = std::io::BufWriter::new(create(path)?);
            write!(
                file,
                "{{\"schema_version\":{EXPORT_SCHEMA_VERSION},\"sessions\":["
            )
            .map_err(|e| e.to_string())?;
            Some(file)
        }
    };
    for (index, session) in sessions.iter().enumerate() {
        let Ok(transcript) = load(session.id) else {
            // Raw errors can include paths, session identifiers or fragments of content.
            report.failed += 1;
            continue;
        };
        if let Some(file) = archive.as_mut() {
            if report.exported > 0 {
                file.write_all(b",").map_err(|e| e.to_string())?;
            }
            serde_json::to_writer_pretty(
                file,
                &build_session_export(session, &transcript, options),
            )
            .map_err(|e| e.to_string())?;
        } else {
            let ordinal = index as i64 + 1;
            let base = if options.include_metadata {
                sanitize_filename(&session.title, session.id)
            } else {
                "conversation".into()
            };
            let name = unique_filename(&base, ordinal, "md", &mut used);
            if export_single(session, &transcript, format, options, &path.join(name)).is_err() {
                report.failed += 1;
                continue;
            }
        }
        report.exported += 1;
    }
    if let Some(mut file) = archive {
        file.write_all(b"]}")
            .and_then(|()| file.flush())
            .map_err(|e| e.to_string())?;
    }
    Ok(report)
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

        let md = export_markdown(&session, &transcript, ExportOptions::FULL);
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

        let md = export_markdown(&session, &transcript, ExportOptions::FULL);
        assert!(md.contains("<summary>Reasoning</summary>"));
        assert!(md.contains("Checking the workspace tests first."));
        assert!(md.contains("<summary>Tool:"));
        assert!(md.contains("cargo test"));
        assert!(md.contains("````\ntest result: ok\n```nested```\n````"));
        assert!(md.contains("## User (2023-11-14T22:13:20Z)"));
        assert!(md.contains("All tests pass."));

        let stripped = export_markdown(&session, &transcript, ExportOptions::default());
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

        let json = serde_json::to_string(&build_session_export(
            &session,
            &transcript,
            ExportOptions::FULL,
        ))
        .unwrap();
        let decoded: SessionExport = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.schema_version, EXPORT_SCHEMA_VERSION);
        assert_eq!(decoded.session.unwrap().title, session.title);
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
        assert_eq!(sanitize_filename("CON", 8), "session-8-CON");
        assert_eq!(sanitize_filename("nul.txt", 9), "session-9-nul.txt");
        assert_eq!(sanitize_filename("排查 / 日志", 3), "排查 日志");
    }

    #[test]
    fn exports_placeholder_for_empty_transcript() {
        let session = sample_session(1, "");
        let md = export_markdown(&session, &Transcript::default(), ExportOptions::FULL);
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
        let md_report = export_batch(
            &store.sessions().unwrap(),
            ExportFormat::Markdown,
            ExportOptions::FULL,
            &md_dir,
            |id| store.load(id),
        )
        .unwrap();
        assert_eq!(md_report.exported, 2);
        assert_eq!(md_report.failed, 0);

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
        let json_report = export_batch(
            &store.sessions().unwrap(),
            ExportFormat::Json,
            ExportOptions::default(),
            &json_path,
            |id| store.load(id),
        )
        .unwrap();
        assert_eq!(json_report.exported, 2);
        assert_eq!(json_report.failed, 0);

        let archive: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&json_path).unwrap()).unwrap();
        assert_eq!(archive["sessions"].as_array().unwrap().len(), 2);
        assert!(!archive.to_string().contains("Incident"));
    }

    #[test]
    fn transcript_export_all_option_combinations_and_collisions() {
        let dir = tempfile::tempdir().unwrap();
        let session = sample_session(812, "私密标题");
        let mut t = Transcript::default();
        let mut tool = ToolCall::new("private-id", "shell");
        tool.input = "工具参数".into();
        tool.output = "工具结果".into();
        tool.display = Some(serde_json::json!({"secret":"private-display"}));
        let raw = serde_json::to_string(&tool).unwrap();
        for (role, text) in [
            ("user", "提问"),
            ("assistant", "回复"),
            ("tool", raw.as_str()),
            ("tool", "private-malformed"),
            ("reasoning", "推理过程"),
            ("error", "private-error"),
            ("system", "private-system"),
            ("attachments", "private-path"),
        ] {
            t.begin(role);
            t.append(text);
        }
        t.rows[1].delivered = true;
        for bits in 0..8 {
            let options = ExportOptions {
                include_tools: bits & 1 != 0,
                include_reasoning: bits & 2 != 0,
                include_metadata: bits & 4 != 0,
            };
            for format in [ExportFormat::Json, ExportFormat::Markdown] {
                let name = suggested_filename(&session, format, options);
                assert_eq!(name.contains("私密标题"), options.include_metadata);
                let path = dir.path().join(format!("{bits}-{name}"));
                export_single(&session, &t, format, options, &path).unwrap();
                let content = std::fs::read_to_string(&path).unwrap();
                assert!(content.contains("提问") && content.contains("回复"));
                assert!(!content.contains("private") && !content.contains("prov-123"));
                for key in ["工具参数", "工具结果"] {
                    assert_eq!(content.contains(key), options.include_tools);
                }
                assert_eq!(content.contains("推理过程"), options.include_reasoning);
                for key in ["私密标题", "/tmp/demo-repo"] {
                    assert_eq!(content.contains(key), options.include_metadata);
                }
                if format == ExportFormat::Json {
                    for key in ["exported_at", "sent_at", "delivered", "\"session\""] {
                        assert_eq!(content.contains(key), options.include_metadata);
                    }
                } else {
                    assert_eq!(content.contains("## User ("), options.include_metadata);
                }
                assert!(
                    export_single(&session, &Transcript::default(), format, options, &path)
                        .is_err()
                );
                assert_eq!(std::fs::read_to_string(path).unwrap(), content);
            }
        }
        let path = dir.path().join("all.json");
        let sessions = [session, sample_session(900, "private-failed")];
        for format in [ExportFormat::Markdown, ExportFormat::Json] {
            let target = if format == ExportFormat::Markdown {
                dir.path()
            } else {
                &path
            };
            let existing = dir.path().join("Conversation.md");
            std::fs::write(&existing, "keep").unwrap();
            let report = export_batch(&sessions, format, ExportOptions::default(), target, |id| {
                if id == 812 {
                    Ok(Transcript {
                        rows: t.rows.clone(),
                    })
                } else {
                    Err("private-error".into())
                }
            })
            .unwrap();
            assert_eq!((report.exported, report.failed), (1, 1));
            assert_eq!(std::fs::read_to_string(existing).unwrap(), "keep");
            let output = if format == ExportFormat::Markdown {
                dir.path().join("conversation-1.md")
            } else {
                path.clone()
            };
            let content = std::fs::read_to_string(output).unwrap();
            for key in ["private", "私密标题", "工具结果", "推理过程", "812"] {
                assert!(!content.contains(key));
            }
            assert!(content.contains("提问"));
        }
    }
}
