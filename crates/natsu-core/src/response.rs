//! Response actions use the same prose and recap rules as transcriptActivity.ts,
//! secondOpinion.ts and handoff.ts. Tool chrome and private reasoning aren't copied.
use crate::{
    tool::{ToolCall, ToolState},
    transcript::Row,
};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferKind {
    Handoff,
    SecondOpinion,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Target {
    pub provider: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    #[serde(default)]
    pub settings: std::collections::HashMap<String, String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Note {
    pub id: u64,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub source_session: i64,
    pub source_cwd: String,
}
pub use crate::time::now_ms;
fn clock_in<Tz: chrono::TimeZone>(epoch_ms: u64, tz: &Tz) -> String
where
    Tz::Offset: std::fmt::Display,
{
    i64::try_from(epoch_ms)
        .ok()
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|dt| dt.with_timezone(tz).format("%H:%M").to_string())
        .unwrap_or_else(|| {
            let minutes = epoch_ms / 60_000;
            format!("{:02}:{:02}", (minutes / 60) % 24, minutes % 60)
        })
}

pub fn local_clock(epoch_ms: u64) -> String {
    clock_in(epoch_ms, &chrono::Local)
}
pub fn limit(text: &str, count: usize) -> String {
    if text.chars().count() <= count {
        text.into()
    } else {
        format!(
            "{}\n\n[truncated]",
            text.chars()
                .take(count.saturating_sub(13))
                .collect::<String>()
        )
    }
}
pub fn prose(rows: &[Row]) -> String {
    let mut messages: Vec<String> = Vec::new();
    let mut previous = false;
    for row in rows {
        if row.role == "assistant" {
            if !previous || row.first {
                messages.push(String::new());
            }
            messages.last_mut().unwrap().push_str(&row.text);
            previous = true;
        } else {
            previous = false;
        }
    }
    messages
        .iter()
        .map(|s| s.trim().replace("\r\n", "\n").replace('\r', "\n"))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}
/// Whether `rows` contains any non-blank assistant prose.
/// Equivalent to `!prose(rows).is_empty()` without allocating.
pub fn has_prose(rows: &[Row]) -> bool {
    rows.iter()
        .any(|row| row.role == "assistant" && !row.text.trim().is_empty())
}
/// The final assistant message, including its virtualized continuation rows.
pub fn final_prose(rows: &[Row]) -> String {
    let start = rows
        .iter()
        .rposition(|row| row.first && row.role == "assistant")
        .unwrap_or(rows.len());
    prose(&rows[start..])
}
/// One message's text as reports and `sessions.read` both count it: trimmed,
/// with `\r\n` and `\r` as `\n`, so character offsets agree between them.
pub fn normalized(text: &str) -> String {
    text.trim().replace("\r\n", "\n").replace('\r', "\n")
}
/// Keeps the end of `text`, where a session's answer is, within `count` chars.
/// `marker` leads the kept part only when it fits; the result never exceeds `count`.
pub fn limit_tail(text: &str, count: usize, marker: &str) -> String {
    let total = text.chars().count();
    if total <= count {
        return text.into();
    }
    let room = marker.chars().count() + 2;
    if room >= count {
        return text.chars().skip(total - count).collect();
    }
    let keep = count - room;
    let tail: String = text.chars().skip(total - keep).collect();
    format!("{marker}\n\n{tail}")
}
/// How a delegated session's latest turn ended, as its turn receipt records it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TurnEnd {
    /// No receipt (Tauri, remote and legacy turns): only the rows can tell.
    #[default]
    Unknown,
    /// The receipt was closed without a stop: the turn ran to its end.
    Settled,
    /// The user or the Mono stopped it. Native stops leave no row.
    Stopped(Option<crate::agent::StopReason>),
    /// The receipt was opened but never closed: the app quit or restarted.
    Interrupted,
}
/// The latest turn's outcome from its receipt. A steer's receipt defers to
/// its root turn's, which the runtime closes for the whole provider run.
pub fn turn_end(
    rows: &[Row],
    turns: &std::collections::HashMap<usize, crate::agent::TurnInfo>,
) -> TurnEnd {
    let turn = rows.iter().rposition(Row::is_prompt).map_or(0, |i| i + 1);
    let Some(mut info) = turns.get(&turn) else {
        return TurnEnd::Unknown;
    };
    if let Some(root) = info.joined_turn.and_then(|root| turns.get(&root)) {
        info = root;
    }
    if info.stopped {
        TurnEnd::Stopped(info.stop_reason)
    } else if info.has_duration() {
        TurnEnd::Settled
    } else if info.started_at.is_some() {
        TurnEnd::Interrupted
    } else {
        TurnEnd::Unknown
    }
}
/// Whether the latest turn has direct evidence of an outcome: either a turn
/// receipt or, for legacy/remote turns without receipts, row-level output
/// (a non-blank assistant reply, an error row, or a tool record).
pub fn turn_has_outcome(rows: &[Row], end: TurnEnd) -> bool {
    if end != TurnEnd::Unknown {
        return true;
    }
    let turn = &rows[rows.iter().rposition(Row::is_prompt).map_or(0, |i| i + 1)..];
    turn.iter().any(|row| match row.role.as_str() {
        "assistant" => !normalized(&row.text).is_empty(),
        "error" => true,
        "tool" => serde_json::from_str::<ToolCall>(&row.text).is_ok(),
        _ => false,
    })
}
/// Completion report line when a delegated session's turn could not start.
pub fn launch_failure_report(reason: &str) -> String {
    let summary = normalized(reason)
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .trim()
        .chars()
        .take(300)
        .collect::<String>();
    if summary.is_empty() {
        "(its turn could not start)".into()
    } else {
        format!("(its turn could not start: {summary})")
    }
}
/// The `sessions.read` input that returns `session`'s latest final message.
/// `project` is the Mono project the session belongs to, when `sessions.read`
/// can resolve it. Remote sessions (negative IDs) can't be read that way.
pub fn read_call(session: i64, project: Option<&str>) -> Option<serde_json::Value> {
    let project = project?;
    (session > 0).then(
        || serde_json::json!({"sessionId":session,"project":project,"limit":1,"maxChars":6000}),
    )
}
/// A delegated session's completion report: the last non-blank assistant
/// message of its latest turn. Interim progress messages and earlier turns'
/// reports, which the Mono has already received, are left out. Over budget,
/// the end is kept, and `read` (from [`read_call`]) says how to read the start.
/// A turn that failed, was stopped or was interrupted is reported as
/// unfinished, so a progress line isn't passed off as the answer.
pub fn completion_report(
    rows: &[Row],
    end: TurnEnd,
    read: Option<&serde_json::Value>,
    count: usize,
) -> String {
    let turn = &rows[rows.iter().rposition(Row::is_prompt).map_or(0, |i| i + 1)..];
    // Assistant messages as (start, end) row ranges; continuation rows join theirs.
    let mut messages: Vec<(usize, usize)> = Vec::new();
    for (i, row) in turn.iter().enumerate() {
        if row.role != "assistant" {
            continue;
        }
        match messages.last_mut() {
            Some(last) if last.1 == i && !row.first => last.1 = i + 1,
            _ => messages.push((i, i + 1)),
        }
    }
    let answer = messages.iter().rev().find_map(|&(from, to)| {
        let text = normalized(
            &turn[from..to]
                .iter()
                .map(|r| r.text.as_str())
                .collect::<String>(),
        );
        (!text.is_empty()).then_some((to, text))
    });
    let after = &turn[answer.as_ref().map_or(0, |(to, _)| *to)..];
    let error = after
        .iter()
        .rev()
        .find(|r| r.role == "error")
        .map(|r| normalized(&r.text));
    let unfinished = match error.as_deref() {
        Some("Stopped") => Some(
            match end {
                TurnEnd::Stopped(Some(reason)) => reason.report_phrase(),
                _ => "it was stopped",
            }
            .to_string(),
        ),
        Some(error) => Some(format!(
            "it failed with an error: {}",
            error
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(300)
                .collect::<String>()
        )),
        None => match end {
            TurnEnd::Stopped(reason) => Some(
                reason
                    .map(crate::agent::StopReason::report_phrase)
                    .unwrap_or("it was stopped")
                    .into(),
            ),
            TurnEnd::Interrupted => Some("the app quit or restarted while it was running".into()),
            // A closed receipt is authoritative: a tool the provider cancelled
            // on its own, or one left Failed by an ACP background handoff, is
            // part of a turn that still finished.
            TurnEnd::Settled => None,
            // Without a receipt, settled turns mark leftover running tools
            // Cancelled (stop) or Failed. Tools update in place, so a stopped
            // tool can sit before the last message: look at the whole turn.
            // One still Running means the app went away mid-turn.
            TurnEnd::Unknown => turn
                .iter()
                .filter(|r| r.role == "tool")
                .filter_map(|r| serde_json::from_str::<ToolCall>(&r.text).ok())
                .find_map(|tool| match tool.state {
                    ToolState::Cancelled => Some("it was stopped".into()),
                    ToolState::Running => Some("it was interrupted during a tool call".into()),
                    _ => None,
                }),
        },
    };
    let Some((_, text)) = answer else {
        return match unfinished {
            Some(how) => format!("(its latest turn did not finish: {how}. It wrote no message.)"),
            None => "(no written reply on its latest turn)".into(),
        };
    };
    let header = unfinished.map(|how| {
        format!(
            "(its latest turn did not finish: {how}. This is the last message it wrote, not a final answer:)\n\n"
        )
    });
    let header_len = header.as_deref().map_or(0, |h| h.chars().count());
    let budget = count.saturating_sub(header_len);
    let total = text.chars().count();
    let marker = |omitted: usize| {
        match read {
        Some(call) => format!(
            "[the first {omitted} of {total} characters were cut. sessions.read {call} returns them from the start; repeat it with charOffset set to the nextCharOffset it returns, stopping at character {omitted}]"
        ),
        None => "[the start of this message was cut; open the session to read it in full]".into(),
    }
    };
    // The cut's length is written in the marker, so settle it against the
    // marker's own length; the digit count changes at most a couple of times.
    let mut text_marker = marker(0);
    for _ in 0..4 {
        let room = text_marker.chars().count() + 2;
        let omitted = total.saturating_sub(budget.saturating_sub(room));
        let next = marker(omitted);
        if next == text_marker {
            break;
        }
        text_marker = next;
    }
    let marker = text_marker;
    format!(
        "{}{}",
        header.unwrap_or_default(),
        limit_tail(&text, budget, &marker)
    )
}
pub fn request(rows: &[Row]) -> String {
    rows.iter()
        .take_while(|r| r.role == "user")
        .map(|r| r.text.as_str())
        .collect::<String>()
        .trim()
        .into()
}
pub fn edited_files(rows: &[Row]) -> Vec<String> {
    let mut files = Vec::new();
    for row in rows.iter().filter(|r| r.role == "tool") {
        if let Ok(tool) = serde_json::from_str::<ToolCall>(&row.text) {
            let (action, path) = tool.summary();
            if matches!(action.as_str(), "Edit" | "Write")
                && !path.is_empty()
                && !files.contains(&path)
            {
                files.push(path);
            }
        }
    }
    files.truncate(40);
    files
}
pub fn second_opinion(from: &str, rows: &[Row]) -> String {
    let title = crate::provider::Kind::from_id(from).label();
    let user = request(rows);
    let report = prose(rows);
    let files = edited_files(rows);
    let sections=[
        format!("Give a second opinion on work {title} just finished in this same working copy. The files are already on disk."),
        "Review that work: what is wrong, what is missing, and what you would have done differently. Fix anything you agree is broken or incomplete. If you would leave it, say so and stop. Do not redo the task from scratch unless the work is actually wrong. Read the listed files before changing anything.".into(),
        format!("## User request\n{}",if user.is_empty(){"(no user message on this turn)".into()}else{limit(&user,400)}),
        format!("## What {title} reported\n{}",if report.is_empty(){"(no written summary — inspect the files)".into()}else{limit(&report,900)}),
        format!("## Files it edited\n{}",if files.is_empty(){"(none recorded on this turn)".into()}else{files.iter().map(|f| format!("- {f}")).collect::<Vec<_>>().join("\n")}),
    ];
    limit(&sections.join("\n\n"), 1800)
}
/// A reply without the quota error agy may have written at its end.
fn without_quota_notice(text: &str) -> &str {
    crate::usage::antigravity_quota_notice(text)
        .map_or(text, |(start, _)| &text[..start])
        .trim()
}
/// Whether `text` is nothing but an error in a form providers print, so it is
/// never carried into a handoff. A reply that talks about errors is not one.
pub fn is_handoff_error_text(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    if without_quota_notice(trimmed).is_empty() {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    trimmed.chars().count() <= 300
        && trimmed.lines().count() <= 3
        && ["error:", "api error", "transport error", "provider exited"]
            .iter()
            .any(|prefix| lower.starts_with(prefix))
}

pub fn handoff(rows: &[Row]) -> String {
    handoff_with(rows, &[])
}
/// [`handoff`] for a chat of which `rows` are only the newest turns. `edited`
/// holds every file the whole chat edited, as full paths.
pub fn handoff_with(rows: &[Row], edited: &[String]) -> String {
    let mut users: Vec<String> = Vec::new();
    // Each reply with the turn it belongs to and whether it was delivered
    // while that turn stayed open.
    let mut assistants: Vec<(usize, bool, String)> = Vec::new();
    let mut current_role: Option<&str> = None;
    let mut current_text = String::new();
    let mut delivered = false;
    let flush = |role: Option<&str>,
                 text: &mut String,
                 delivered: bool,
                 users: &mut Vec<String>,
                 assistants: &mut Vec<(usize, bool, String)>| {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            match role {
                Some("user") => users.push(trimmed.to_owned()),
                Some("assistant") if !is_handoff_error_text(trimmed) => {
                    let reply = without_quota_notice(trimmed).to_owned();
                    assistants.push((users.len(), delivered, reply));
                }
                _ => {}
            }
        }
        text.clear();
    };
    for row in rows {
        let role = row.role.as_str();
        if matches!(role, "user" | "assistant") {
            if current_role != Some(role) || row.first {
                flush(
                    current_role,
                    &mut current_text,
                    delivered,
                    &mut users,
                    &mut assistants,
                );
                current_role = Some(role);
                delivered = row.delivered;
            }
            current_text.push_str(&row.text);
        } else {
            flush(
                current_role,
                &mut current_text,
                delivered,
                &mut users,
                &mut assistants,
            );
            current_role = None;
        }
    }
    flush(
        current_role,
        &mut current_text,
        delivered,
        &mut users,
        &mut assistants,
    );

    // The last reply, after the answer it may only be adding to: one the user
    // already got while background tasks kept the turn open.
    let mut reports = Vec::new();
    if let Some((turn, _, last)) = assistants.pop() {
        reports.extend(
            assistants
                .into_iter()
                .rfind(|(at, delivered, _)| *at == turn && *delivered)
                .map(|(_, _, answer)| answer),
        );
        reports.push(last);
    }
    let mut files = edited_files(rows);
    let listed: Vec<_> = files.iter().map(|file| file.replace('\\', "/")).collect();
    files.extend(
        edited
            .iter()
            .filter(|path| {
                let path = path.replace('\\', "/");
                !listed
                    .iter()
                    .any(|file| Path::new(&path).ends_with(file.trim_start_matches("./")))
            })
            .cloned(),
    );
    files.truncate(40);
    let mut sections = Vec::new();
    if !users.is_empty() {
        sections.push(format!(
            "## Session so far\n{}",
            users
                .iter()
                .rev()
                .take(2)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .map(|s| format!("User: {}", limit(s, 240).replace('\n', " ")))
                .collect::<Vec<_>>()
                .join("\n")
        ));
    }
    for report in reports.iter().filter(|report| !report.is_empty()) {
        sections.push(format!("Assistant: {}", limit(report, 500)));
    }
    if !files.is_empty() {
        sections.push(format!(
            "## Files edited in this session\n{}",
            files
                .iter()
                .map(|f| format!("- {f}"))
                .collect::<Vec<_>>()
                .join("\n")
        ));
    }
    limit(&strip_goal_sections(&sections.join("\n\n")), 1800)
}

pub fn wrap_handoff_prompt(
    from: &str,
    reason: crate::agent::SwitchReason,
    brief: &str,
    user_request: &str,
) -> String {
    let provider = crate::provider::Kind::from_id(from).label();
    let reason_line = match reason {
        crate::agent::SwitchReason::QuotaExhausted => {
            format!(
                "The previous agent ({provider}) stopped because it reached its usage quota limit."
            )
        }
        crate::agent::SwitchReason::ProviderError => {
            format!(
                "The previous agent ({provider}) stopped because it encountered a provider error."
            )
        }
        crate::agent::SwitchReason::ManualSwitch => {
            format!("The user switched this conversation from {provider}.")
        }
        crate::agent::SwitchReason::SessionFork => {
            format!(
                "This session was forked from an earlier {provider} conversation using portable history."
            )
        }
    };
    let body = strip_goal_sections(brief);
    let body = if is_handoff_error_text(&body) {
        String::new()
    } else {
        body
    };
    let user_msg = user_request.trim();
    if body.is_empty() {
        format!(
            "{reason_line} No summary of prior progress is available. Read the user's message below and respond to it directly without inventing prior work.\n\n<user_message>\n{user_msg}\n</user_message>"
        )
    } else {
        format!(
            "{reason_line} Read the user's message first. If it continues the earlier work, use the handoff summary below. If it asks about something else (including the switch or stoppage itself), answer that directly.\n\n<user_message>\n{user_msg}\n</user_message>\n\nSummary of prior work from {provider}:\n\n<handoff>\n{body}\n</handoff>"
        )
    }
}

/// Bounded portable history seed for forked sessions when native provider fork
/// is unavailable or fails. Keeps total length within `FORK_PORTABLE_MAX_CHARS`.
pub const FORK_PORTABLE_MAX_CHARS: usize = 16_000;
const FORK_PORTABLE_MESSAGE_CHARS: usize = 2_400;

pub fn fork_portable_context(rows: &[Row]) -> String {
    let mut turns: Vec<(&'static str, String)> = Vec::new();
    let mut current_role: Option<&'static str> = None;
    let mut current_text = String::new();
    let flush = |role: Option<&'static str>,
                 text: &mut String,
                 out: &mut Vec<(&'static str, String)>| {
        let trimmed = normalized(text);
        if !trimmed.is_empty() {
            match role {
                Some("user") => out.push(("User", limit(&trimmed, FORK_PORTABLE_MESSAGE_CHARS))),
                Some("assistant") if !is_handoff_error_text(&trimmed) => {
                    let reply = without_quota_notice(&trimmed);
                    if !reply.is_empty() {
                        out.push(("Assistant", limit(reply, FORK_PORTABLE_MESSAGE_CHARS)));
                    }
                }
                _ => {}
            }
        }
        text.clear();
    };
    for row in rows {
        let role = match row.role.as_str() {
            "user" => Some("user"),
            "assistant" => Some("assistant"),
            _ => None,
        };
        if let Some(role) = role {
            if current_role != Some(role) || row.first {
                flush(current_role, &mut current_text, &mut turns);
                current_role = Some(role);
            }
            current_text.push_str(&row.text);
        } else {
            flush(current_role, &mut current_text, &mut turns);
            current_role = None;
        }
    }
    flush(current_role, &mut current_text, &mut turns);

    let files = edited_files(rows);
    let mut sections = Vec::new();
    if !turns.is_empty() {
        let transcript = turns
            .into_iter()
            .map(|(role, text)| format!("### {role}\n{text}"))
            .collect::<Vec<_>>()
            .join("\n\n");
        let files_budget = if files.is_empty() { 0 } else { 1_200 };
        let transcript_budget = FORK_PORTABLE_MAX_CHARS.saturating_sub(files_budget + 128);
        let bounded = limit_tail(
            &transcript,
            transcript_budget,
            "[earlier conversation history truncated for context window]",
        );
        sections.push(format!("## Forked conversation history\n\n{bounded}"));
    }
    if !files.is_empty() {
        let list = files
            .iter()
            .map(|f| format!("- {f}"))
            .collect::<Vec<_>>()
            .join("\n");
        sections.push(format!(
            "## Files edited before fork\n{}",
            limit(&list, 1_100)
        ));
    }
    if sections.is_empty() {
        return handoff(rows);
    }
    limit(&sections.join("\n\n"), FORK_PORTABLE_MAX_CHARS)
}

pub fn strip_goal_sections(markdown: &str) -> String {
    let mut skip_section = false;
    let mut removed_goal_line = false;
    markdown
        .trim()
        .lines()
        .filter(|line| {
            let heading = line.trim_start_matches('#');
            let depth = line.len() - heading.len();
            if (1..=6).contains(&depth) && heading.starts_with(char::is_whitespace) {
                let title = heading.trim_start().to_lowercase();
                skip_section = title.strip_prefix("goal").is_some_and(|rest| {
                    rest.chars()
                        .next()
                        .is_none_or(|c| !c.is_alphanumeric() && c != '_')
                });
            }
            if skip_section {
                return false;
            }
            if !removed_goal_line && line.to_lowercase().starts_with("goal:") {
                removed_goal_line = true;
                return false;
            }
            true
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn final_prose_keeps_the_whole_last_message_without_opening_commentary() {
        let mut transcript = crate::transcript::Transcript::default();
        transcript.begin("mono-system");
        transcript.append("Run the scheduled check");
        assert_eq!(final_prose(&transcript.rows), "");
        transcript.begin("assistant");
        transcript.append("I'll check for updates.");
        transcript.begin("tool");
        transcript.append("{}");
        let report = format!("**Results**\r\n\r\n{}", "A useful finding.\n".repeat(200));
        transcript.begin("assistant");
        transcript.append(&report);
        transcript.begin("mono-document");
        transcript.append("{}");
        assert_eq!(
            final_prose(&transcript.rows),
            report.replace("\r\n", "\n").trim()
        );

        transcript.begin("assistant");
        transcript.append("`NOTHING_TO_REPORT`");
        assert!(
            crate::mono::habits::report(&final_prose(&transcript.rows)).is_none(),
            "a quiet final message must not post the opening commentary"
        );
        transcript.begin("assistant");
        assert_eq!(final_prose(&transcript.rows), "");
    }

    /// Rows as the runtime writes them: `begin` opens a message, `append`
    /// splits long text into continuation rows.
    fn rows(steps: &[(&str, &str)]) -> Vec<Row> {
        let mut transcript = crate::transcript::Transcript::default();
        for (role, text) in steps {
            transcript.begin(role);
            transcript.append(text);
        }
        transcript.rows
    }
    fn tool(state: ToolState) -> String {
        let mut call = ToolCall::new("t1", "Read");
        call.state = state;
        serde_json::to_string(&call).unwrap()
    }
    fn report(rows: &[Row]) -> String {
        completion_report(rows, TurnEnd::Unknown, None, 12000)
    }

    #[test]
    fn completion_report_is_the_latest_turns_final_message() {
        let done = tool(ToolState::Completed);
        let mut steps = vec![
            ("user", "Investigate the crash"),
            ("assistant", "Now reading main.rs..."),
            ("tool", done.as_str()),
            ("assistant", "Now checking the logs..."),
            ("assistant", "First answer: the crash is a null deref."),
        ];
        assert_eq!(
            report(&rows(&steps)),
            "First answer: the crash is a null deref."
        );
        steps.extend([
            ("user", "Now fix it"),
            ("assistant", "Editing main.rs..."),
            ("assistant", "Fixed: added a guard."),
        ]);
        assert_eq!(report(&rows(&steps)), "Fixed: added a guard.");
        steps.extend([("user", "Anything else?"), ("tool", done.as_str())]);
        assert_eq!(
            report(&rows(&steps)),
            "(no written reply on its latest turn)",
            "an earlier turn's answer must not stand in for a silent turn"
        );
    }

    #[test]
    fn completion_report_skips_blank_messages_after_the_answer() {
        let done = tool(ToolState::Completed);
        // ACP's background handoff opens an empty message; a "\n\n" delta
        // between tool calls opens a whitespace-only one.
        for steps in [
            vec![
                ("user", "Go"),
                ("assistant", "THE ANSWER"),
                ("assistant", ""),
                ("tool", done.as_str()),
            ],
            vec![
                ("user", "Go"),
                ("assistant", "THE ANSWER"),
                ("tool", done.as_str()),
                ("assistant", "\n\n"),
            ],
            vec![
                ("user", "Go"),
                ("assistant", "THE ANSWER"),
                ("assistant", " \r\n\t"),
                ("reasoning", "done"),
            ],
        ] {
            assert_eq!(report(&rows(&steps)), "THE ANSWER", "{steps:?}");
        }
    }

    #[test]
    fn completion_report_says_when_the_turn_did_not_finish() {
        let failed = tool(ToolState::Failed);
        let cancelled = tool(ToolState::Cancelled);
        let running = tool(ToolState::Running);
        let progress = "Now reading main.rs...";
        let cases = [
            // Native: a provider error settles running tools Failed and appends an error row.
            (
                vec![
                    ("user", "Go"),
                    ("assistant", progress),
                    ("tool", failed.as_str()),
                    ("error", "Provider rate limited\nretry later"),
                ],
                TurnEnd::Unknown,
                "it failed with an error: Provider rate limited.",
            ),
            // Tauri records a stop through the shared store as a "Stopped" error notice.
            (
                vec![
                    ("user", "Go"),
                    ("assistant", progress),
                    ("error", "Stopped"),
                ],
                TurnEnd::Unknown,
                "it was stopped.",
            ),
            // Native stops leave no row; the live view knows, and tools are Cancelled.
            (
                vec![
                    ("user", "Go"),
                    ("assistant", progress),
                    ("tool", cancelled.as_str()),
                ],
                TurnEnd::Stopped(None),
                "it was stopped.",
            ),
            (
                vec![
                    ("user", "Go"),
                    ("assistant", progress),
                    ("tool", cancelled.as_str()),
                ],
                TurnEnd::Unknown,
                "it was stopped.",
            ),
            (
                vec![("user", "Go"), ("assistant", progress)],
                TurnEnd::Stopped(None),
                "it was stopped.",
            ),
            // The app quit mid-turn: the receipt is open and a tool never settled.
            (
                vec![
                    ("user", "Go"),
                    ("assistant", progress),
                    ("tool", running.as_str()),
                ],
                TurnEnd::Interrupted,
                "the app quit or restarted while it was running.",
            ),
            (
                vec![
                    ("user", "Go"),
                    ("assistant", progress),
                    ("tool", running.as_str()),
                ],
                TurnEnd::Unknown,
                "it was interrupted during a tool call.",
            ),
        ];
        for (steps, end, how) in cases {
            let report = completion_report(&rows(&steps), end, None, 12000);
            assert_eq!(
                report,
                format!(
                    "(its latest turn did not finish: {how} This is the last message it wrote, not a final answer:)\n\n{progress}"
                ),
            );
        }
        assert_eq!(
            report(&rows(&[("user", "Go"), ("error", "boom")])),
            "(its latest turn did not finish: it failed with an error: boom. It wrote no message.)"
        );
        // An earlier turn's failure, or an error the turn recovered from, isn't this answer's.
        let steps = [
            ("user", "Go"),
            ("error", "boom"),
            ("user", "Retry"),
            ("error", "transient"),
            ("assistant", "Done."),
        ];
        assert_eq!(report(&rows(&steps)), "Done.");
    }

    #[test]
    fn turn_receipts_record_how_the_latest_turn_ended() {
        use crate::agent::TurnInfo;
        let rows = rows(&[
            ("user", "Go"),
            ("assistant", "Working"),
            ("user", "Also this"),
        ]);
        let open = TurnInfo {
            started_at: Some(1),
            ..Default::default()
        };
        let settled = TurnInfo {
            started_at: Some(1),
            duration_known: true,
            ..Default::default()
        };
        let stopped = TurnInfo {
            stopped: true,
            ..settled.clone()
        };
        let steer = TurnInfo {
            joined_turn: Some(1),
            ..Default::default()
        };
        let turns = |items: Vec<(usize, TurnInfo)>| items.into_iter().collect();
        let end = |items| turn_end(&rows, &turns(items));
        assert_eq!(end(vec![(3, open.clone())]), TurnEnd::Interrupted);
        assert_eq!(end(vec![(3, settled.clone())]), TurnEnd::Settled);
        assert_eq!(end(vec![(3, stopped.clone())]), TurnEnd::Stopped(None));
        assert_eq!(
            end(vec![(1, open.clone())]),
            TurnEnd::Unknown,
            "an earlier turn's receipt"
        );
        assert_eq!(
            end(vec![(1, open), (3, steer.clone())]),
            TurnEnd::Interrupted
        );
        assert_eq!(
            end(vec![(1, settled), (3, steer.clone())]),
            TurnEnd::Settled
        );
        assert_eq!(end(vec![(1, stopped), (3, steer)]), TurnEnd::Stopped(None));
        assert_eq!(
            end(vec![]),
            TurnEnd::Unknown,
            "legacy turns without receipts"
        );
        // The stop survives a round trip through saved settings; unstopped
        // receipts serialize as before.
        let saved = serde_json::to_value(TurnInfo {
            stopped: true,
            stop_reason: Some(crate::agent::StopReason::HabitTimeout),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(saved["stopped"], true);
        assert_eq!(saved["stop_reason"], "habit-timeout");
        let loaded = serde_json::from_value::<TurnInfo>(saved).unwrap();
        assert!(loaded.stopped);
        assert_eq!(
            loaded.stop_reason,
            Some(crate::agent::StopReason::HabitTimeout)
        );
        assert!(serde_json::to_value(TurnInfo::default())
            .unwrap()
            .get("stopped")
            .is_none());
        assert!(serde_json::to_value(TurnInfo::default())
            .unwrap()
            .get("stop_reason")
            .is_none());
        // Forward-compatible: unknown future stop reasons deserialize as Unknown.
        let future: crate::agent::StopReason =
            serde_json::from_value(serde_json::json!("future-source")).unwrap();
        assert_eq!(future, crate::agent::StopReason::Unknown);
        assert_eq!(future.report_phrase(), "it was stopped");

        // Completion reports name the specific stop reason when available.
        let reply = self::rows(&[("user", "Go"), ("assistant", "Partial")]);
        for (reason, expected) in [
            (
                crate::agent::StopReason::Composer,
                "it was stopped by the user",
            ),
            (
                crate::agent::StopReason::Escape,
                "it was stopped by the user",
            ),
            (
                crate::agent::StopReason::Resources,
                "it was stopped from the resource panel",
            ),
            (
                crate::agent::StopReason::Phone,
                "it was stopped from a paired phone",
            ),
            (
                crate::agent::StopReason::Agent,
                "it was stopped by another agent",
            ),
            (
                crate::agent::StopReason::HabitTimeout,
                "it was stopped by a habit timeout",
            ),
            (
                crate::agent::StopReason::Account,
                "it was stopped because the provider account became unavailable",
            ),
            (
                crate::agent::StopReason::ProviderSwitch,
                "it was stopped for a provider switch",
            ),
            (
                crate::agent::StopReason::ChatRemoved,
                "it was stopped because the chat was archived or removed",
            ),
        ] {
            let report = completion_report(&reply, TurnEnd::Stopped(Some(reason)), None, 12000);
            assert!(
                report.starts_with(&format!("(its latest turn did not finish: {expected}.")),
                "unexpected report for {reason:?}: {report}"
            );
        }
    }

    #[test]
    fn turn_has_outcome_gates_unstarted_turns_and_preserves_legacy_fallbacks() {
        let cancelled = tool(ToolState::Cancelled);
        let running = tool(ToolState::Running);
        let completed = tool(ToolState::Completed);

        assert!(!turn_has_outcome(&[], TurnEnd::Unknown));
        assert!(!turn_has_outcome(
            &rows(&[("user", "Go")]),
            TurnEnd::Unknown
        ));
        assert!(!turn_has_outcome(
            &rows(&[("user", "Go"), ("assistant", "  \n\t ")]),
            TurnEnd::Unknown
        ));

        // Any turn receipt is authoritative, including a silent settled turn.
        assert!(turn_has_outcome(&rows(&[("user", "Go")]), TurnEnd::Settled));
        assert!(turn_has_outcome(
            &rows(&[("user", "Go")]),
            TurnEnd::Stopped(None)
        ));
        assert!(turn_has_outcome(
            &rows(&[("user", "Go")]),
            TurnEnd::Interrupted
        ));

        // Legacy/remote turns without receipts fall back to row-level evidence.
        assert!(turn_has_outcome(
            &rows(&[("user", "Go"), ("assistant", "Done")]),
            TurnEnd::Unknown
        ));
        assert!(turn_has_outcome(
            &rows(&[("user", "Go"), ("error", "boom")]),
            TurnEnd::Unknown
        ));
        assert!(turn_has_outcome(
            &rows(&[("user", "Go"), ("tool", cancelled.as_str())]),
            TurnEnd::Unknown
        ));
        assert!(turn_has_outcome(
            &rows(&[("user", "Go"), ("tool", running.as_str())]),
            TurnEnd::Unknown
        ));
        assert!(turn_has_outcome(
            &rows(&[("user", "Go"), ("tool", completed.as_str())]),
            TurnEnd::Unknown
        ));
    }

    #[test]
    fn launch_failure_report_formats_reason_cleanly() {
        assert_eq!(
            launch_failure_report("Could not create worktree\ndetails"),
            "(its turn could not start: Could not create worktree)"
        );
        assert_eq!(
            launch_failure_report("   \n  "),
            "(its turn could not start)"
        );
    }

    /// Tools update their row in place, so a stopped tool can sit before the
    /// turn's last message. Without a receipt the whole turn counts; a closed
    /// receipt is authoritative.
    #[test]
    fn tool_outcomes_anywhere_in_the_turn_mark_it_unfinished() {
        let cancelled = tool(ToolState::Cancelled);
        let running = tool(ToolState::Running);
        let failed = tool(ToolState::Failed);
        let waiting = "Waiting for the delegated results";
        let header = |how: &str| {
            format!(
                "(its latest turn did not finish: {how} This is the last message it wrote, not a final answer:)\n\n{waiting}"
            )
        };
        let before = |state: &str| rows(&[("user", "Go"), ("tool", state), ("assistant", waiting)]);
        assert_eq!(report(&before(&cancelled)), header("it was stopped."));
        assert_eq!(
            report(&before(&running)),
            header("it was interrupted during a tool call.")
        );
        // An ACP background handoff that finished leaves its tool Failed.
        assert_eq!(report(&before(&failed)), waiting);
        assert_eq!(
            completion_report(&before(&cancelled), TurnEnd::Settled, None, 12000),
            waiting,
            "a tool the provider cancelled on its own, in a turn that settled"
        );
        assert_eq!(
            completion_report(&before(&failed), TurnEnd::Stopped(None), None, 12000),
            header("it was stopped.")
        );
    }

    #[test]
    fn completion_report_keeps_the_end_when_over_budget() {
        let answer = format!("{}THE CONCLUSION", "detail ".repeat(3000));
        let rows = rows(&[("user", "Go"), ("assistant", &answer)]);
        let call = read_call(42, Some("/repo")).unwrap();
        let report = completion_report(&rows, TurnEnd::Unknown, Some(&call), 12000);
        assert_eq!(report.chars().count(), 12000);
        assert!(report.ends_with("THE CONCLUSION"));
        let (marker, tail) = report.split_once("\n\n").unwrap();
        let omitted: usize = marker["[the first ".len()..]
            .split(' ')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(
            omitted + tail.chars().count(),
            21014,
            "the marker names exactly the cut part"
        );
        assert!(marker.ends_with(&format!("stopping at character {omitted}]")));
        assert!(marker.contains(&format!(
            "of 21014 characters were cut. sessions.read {call} returns"
        )));
        // Unfinished turns keep their header within the same budget.
        let unfinished = completion_report(&rows, TurnEnd::Stopped(None), Some(&call), 12000);
        assert_eq!(unfinished.chars().count(), 12000);
        assert!(unfinished.starts_with("(its latest turn did not finish: it was stopped."));
        assert!(unfinished.ends_with("THE CONCLUSION"));
        // Remote sessions can't be read through sessions.read, so no call is offered.
        assert_eq!(read_call(-5, Some("/repo")), None);
        assert_eq!(read_call(5, None), None);
        let remote = completion_report(&rows, TurnEnd::Unknown, None, 12000);
        assert!(remote.starts_with(
            "[the start of this message was cut; open the session to read it in full]\n\n"
        ));
        assert!(!remote.contains("sessions.read"));
    }

    #[test]
    fn limit_tail_never_exceeds_its_budget() {
        let marker = "[earlier text truncated....]";
        assert_eq!(limit_tail(&"y".repeat(50), 10, marker), "y".repeat(10));
        assert_eq!(limit_tail(&"y".repeat(50), 29, marker).chars().count(), 29);
        assert_eq!(
            limit_tail(&"y".repeat(50), 31, marker),
            format!("{marker}\n\ny")
        );
        assert_eq!(limit_tail("short", 10, marker), "short");
    }

    #[test]
    fn copied_prose_and_transfer_recaps_keep_message_boundaries() {
        let rows = vec![
            Row {
                role: "user".into(),
                text: "Check the footer".into(),
                first: true,
                sent_at: None,
                delivered: false,
            },
            Row {
                role: "assistant".into(),
                text: "I’ll inspect ".into(),
                first: true,
                sent_at: None,
                delivered: false,
            },
            Row {
                role: "assistant".into(),
                text: "the footer.".into(),
                first: false,
                sent_at: None,
                delivered: false,
            },
            Row {
                role: "reasoning".into(),
                text: "Private reasoning".into(),
                first: true,
                sent_at: None,
                delivered: false,
            },
            Row {
                role: "tool".into(),
                text: "Tool output".into(),
                first: true,
                sent_at: None,
                delivered: false,
            },
            Row {
                role: "assistant".into(),
                text: "**The footer is ready.**\n\n```rust\nlet ready = true;\n```".into(),
                first: true,
                sent_at: None,
                delivered: false,
            },
        ];
        assert_eq!(
            prose(&rows),
            "I’ll inspect the footer.\n\n**The footer is ready.**\n\n```rust\nlet ready = true;\n```"
        );
        let recap = handoff(&rows);
        assert!(recap.contains("User: Check the footer"));
        assert!(recap.contains("**The footer is ready.**"));
        assert!(!recap.contains("Private reasoning"));
        let mut edit = ToolCall::new("edit", "Edit");
        edit.input = serde_json::json!({"file_path":"src/footer.rs"}).to_string();
        let edited = [Row {
            role: "tool".into(),
            text: serde_json::to_string(&edit).unwrap(),
            first: true,
            sent_at: None,
            delivered: false,
        }];
        let recap = handoff_with(
            &edited,
            &["/work/src/footer.rs".into(), "/work/src/older.rs".into()],
        );
        assert_eq!(recap.matches("footer.rs").count(), 1, "{recap}");
        assert!(recap.contains("- /work/src/older.rs"), "{recap}");
        let review = second_opinion("codex", &rows);
        assert!(review.contains("## User request\nCheck the footer"));
        assert!(review.contains("## What Codex reported"));
        assert!(!review.contains("Tool output"));
    }

    #[test]
    fn handoff_filters_errors_and_quota_notices_and_preserves_prior_progress() {
        let mut edit = ToolCall::new("edit", "Edit");
        edit.input = serde_json::json!({"file_path":"src/parser.rs"}).to_string();
        let transcript = vec![
            Row {
                role: "user".into(),
                text: "Refactor the parser module".into(),
                first: true,
                sent_at: None,
                delivered: false,
            },
            Row {
                role: "tool".into(),
                text: serde_json::to_string(&edit).unwrap(),
                first: true,
                sent_at: None,
                delivered: false,
            },
            Row {
                role: "assistant".into(),
                text: "Updated src/parser.rs to stream tokens cleanly.".into(),
                first: true,
                sent_at: None,
                delivered: false,
            },
            Row {
                role: "system".into(),
                text: "Switched account".into(),
                first: true,
                sent_at: None,
                delivered: false,
            },
            Row {
                role: "error".into(),
                text: "transport error (ResourceExhausted, HTTP 429)".into(),
                first: true,
                sent_at: None,
                delivered: false,
            },
            Row {
                role: "assistant".into(),
                text: "⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 4h36m24s.".into(),
                first: true,
                sent_at: None,
                delivered: false,
            },
        ];
        let brief = handoff(&transcript);
        assert!(
            brief.contains("User: Refactor the parser module"),
            "{brief}"
        );
        assert!(
            brief.contains("Updated src/parser.rs to stream tokens cleanly."),
            "{brief}"
        );
        assert!(brief.contains("- src/parser.rs"), "{brief}");
        assert!(!brief.contains("Individual quota reached"), "{brief}");
        assert!(!brief.contains("ResourceExhausted"), "{brief}");
        assert!(!brief.contains("Switched account"), "{brief}");
        assert!(brief.chars().count() <= 1800);

        // Saved before quota stops were recognised: the error follows progress
        // in one reply. The progress stays.
        let mixed = rows(&[
            ("user", "Refactor the parser module"),
            (
                "assistant",
                "Parser done, lexer next.\n⚠ Individual quota reached. Resets in 1h20m.",
            ),
        ]);
        let brief = handoff(&mixed);
        assert!(brief.contains("Parser done, lexer next."), "{brief}");
        assert!(!brief.contains("quota"), "{brief}");

        // A reply about quotas is progress like any other.
        let about = "Done. The banner now appears when the provider reports quota exceeded.";
        let brief = handoff(&rows(&[("user", "Add a banner"), ("assistant", about)]));
        assert!(brief.contains(about), "{brief}");

        // A session with only error/quota rows synthesizes an empty brief.
        let error_only = rows(&[
            ("error", "Provider crashed"),
            ("assistant", "⚠ Individual quota reached. Resets in 1h20m."),
        ]);
        assert!(handoff(&error_only).is_empty());
    }

    #[test]
    fn handoff_keeps_an_answer_delivered_before_background_work_ended() {
        let mut chat = rows(&[
            ("user", "Find unused code"),
            ("assistant", "I'll search in the background."),
            ("tool", &tool(ToolState::Completed)),
            ("assistant", "The three unused modules are a, b and c."),
            ("tool", &tool(ToolState::Completed)),
            ("assistant", "Correction: c is used."),
        ]);
        assert!(!handoff(&chat).contains("three unused modules"));

        chat[3].delivered = true;
        let brief = handoff(&chat);
        for reply in ["The three unused modules are a, b and c.", "Correction: c"] {
            assert_eq!(brief.matches(reply).count(), 1, "{brief}");
        }
        assert!(!brief.contains("I'll search"), "{brief}");
        let rotated = crate::mono::rotation_brief(&chat);
        for reply in ["The three unused modules are a, b and c.", "Correction: c"] {
            assert_eq!(rotated.matches(reply).count(), 1, "{rotated}");
        }
        assert!(!rotated.contains("I'll search"), "{rotated}");

        // Before the follow-up, the answer is the last reply and appears once.
        let brief = handoff(&chat[..5]);
        assert_eq!(brief.matches("three unused modules").count(), 1, "{brief}");

        // An answer of an earlier turn is not part of the last one.
        chat.extend(rows(&[("user", "Thanks"), ("assistant", "Welcome.")]));
        assert!(!handoff(&chat).contains("three unused modules"));
    }

    #[test]
    fn wrap_handoff_prompt_includes_switch_reason_and_handles_empty_or_error_briefs() {
        use crate::agent::SwitchReason;

        let quota = wrap_handoff_prompt(
            "antigravity",
            SwitchReason::QuotaExhausted,
            "## Session so far\nUser: Fix tests\n\nAssistant: Updated auth.rs.",
            "Why did that stop?",
        );
        assert!(quota.contains("Antigravity"), "{quota}");
        assert!(quota.contains("usage quota limit"), "{quota}");
        assert!(
            quota.contains("<user_message>\nWhy did that stop?\n</user_message>"),
            "{quota}"
        );
        assert!(quota.contains("<handoff>\n## Session so far"), "{quota}");
        assert!(!quota.contains("not optional background"), "{quota}");
        assert!(
            !quota.contains("Do not say you have no prior context"),
            "{quota}"
        );

        let empty = wrap_handoff_prompt(
            "antigravity",
            SwitchReason::ProviderError,
            "",
            "Start fresh",
        );
        assert!(empty.contains("provider error"), "{empty}");
        assert!(
            empty.contains("No summary of prior progress is available"),
            "{empty}"
        );
        assert!(!empty.contains("<handoff>"), "{empty}");
        assert!(!empty.contains("not optional background"), "{empty}");

        let leaked_error = wrap_handoff_prompt(
            "antigravity",
            SwitchReason::QuotaExhausted,
            "⚠ Individual quota reached. Resets in 3h46m0s.",
            "Report this bug",
        );
        assert!(
            !leaked_error.contains("Individual quota reached"),
            "{leaked_error}"
        );
        assert!(!leaked_error.contains("<handoff>"), "{leaked_error}");

        let manual = wrap_handoff_prompt(
            "claude",
            SwitchReason::ManualSwitch,
            "Assistant: Ready for review.",
            "Take a second look",
        );
        assert!(
            manual.contains("switched this conversation from Claude"),
            "{manual}"
        );
        assert!(
            manual.contains("<handoff>\nAssistant: Ready for review.\n</handoff>"),
            "{manual}"
        );

        // Backward compatibility for Handoff deserialization without `reason` or `edited`.
        let legacy: crate::agent::Handoff =
            serde_json::from_str(r#"{"from":"claude","brief":"Prior summary"}"#).unwrap();
        assert_eq!(legacy.reason, SwitchReason::ManualSwitch);
        assert!(!legacy.edited);
    }

    #[test]
    fn local_clock_applies_timezone_offset_and_handles_out_of_range_values() {
        // 2023-11-14T13:05:00Z
        let epoch_ms = 1_699_967_100_000;
        let utc = chrono::FixedOffset::east_opt(0).unwrap();
        let utc_plus_8 = chrono::FixedOffset::east_opt(8 * 3600).unwrap();
        let utc_minus_5 = chrono::FixedOffset::west_opt(5 * 3600).unwrap();

        assert_eq!(clock_in(epoch_ms, &utc), "13:05");
        assert_eq!(clock_in(epoch_ms, &utc_plus_8), "21:05");
        assert_eq!(clock_in(epoch_ms, &utc_minus_5), "08:05");
        assert_eq!(local_clock(epoch_ms), clock_in(epoch_ms, &chrono::Local));
        // Out-of-range u64 falls back safely without panicking.
        assert_eq!(local_clock(u64::MAX).len(), 5);
    }

    #[test]
    fn has_prose_matches_prose_non_empty_across_edge_cases() {
        let cases: Vec<(&str, Vec<Row>, bool)> = vec![
            ("empty slice", vec![], false),
            (
                "user and tool only",
                rows(&[
                    ("user", "Run checks"),
                    ("tool", &tool(ToolState::Completed)),
                    ("reasoning", "Thinking..."),
                    ("error", "Failed"),
                ]),
                false,
            ),
            (
                "whitespace and crlf only assistant rows",
                vec![
                    Row {
                        role: "assistant".into(),
                        text: "   \t  ".into(),
                        first: true,
                        sent_at: None,
                        delivered: false,
                    },
                    Row {
                        role: "assistant".into(),
                        text: "\r\n\r\n\r".into(),
                        first: false,
                        sent_at: None,
                        delivered: false,
                    },
                ],
                false,
            ),
            (
                "blank first chunk followed by non-blank continuation",
                vec![
                    Row {
                        role: "assistant".into(),
                        text: " \r\n ".into(),
                        first: true,
                        sent_at: None,
                        delivered: false,
                    },
                    Row {
                        role: "assistant".into(),
                        text: "Hello\r\nworld".into(),
                        first: false,
                        sent_at: None,
                        delivered: false,
                    },
                ],
                true,
            ),
            (
                "multi-row assistant prose with tools between messages",
                rows(&[
                    ("user", "Inspect"),
                    ("assistant", "   "),
                    ("tool", &tool(ToolState::Completed)),
                    ("assistant", "Done.\r\n"),
                ]),
                true,
            ),
        ];

        for (name, sample, expected) in cases {
            assert_eq!(has_prose(&sample), expected, "has_prose failed for {name}");
            assert_eq!(
                has_prose(&sample),
                !prose(&sample).is_empty(),
                "has_prose diverged from !prose().is_empty() for {name}"
            );
        }
    }

    #[test]
    fn fork_portable_context_is_bounded_and_wraps_session_fork_reason() {
        let mut long_rows = Vec::new();
        for i in 0..30 {
            long_rows.extend(rows(&[
                ("user", &format!("Turn {i} question: {}", "q".repeat(400))),
                (
                    "assistant",
                    &format!("Turn {i} answer: {}", "a".repeat(800)),
                ),
            ]));
        }
        let context = fork_portable_context(&long_rows);
        assert!(
            context.chars().count() <= FORK_PORTABLE_MAX_CHARS,
            "portable context exceeded max char limit: {}",
            context.chars().count()
        );
        assert!(context.contains("Turn 29 answer:"));
        let wrapped = wrap_handoff_prompt(
            "claude",
            crate::agent::SwitchReason::SessionFork,
            &context,
            "Explore alternative B",
        );
        assert!(wrapped.contains("forked from an earlier Claude Code conversation"));
        assert!(wrapped.contains("<user_message>\nExplore alternative B\n</user_message>"));
        assert!(wrapped.contains("<handoff>"));
    }
}
