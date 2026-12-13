//! The Swarm core: pure functions over [`SwarmRun`], ported from the
//! desktop's `src/features/swarm/model/core.ts` (named `rules` here so it does
//! not shadow the `core` crate).
//!
//! Natsu keeps the boundaries and leaves every other decision to the agents.
//! It gives them one general primitive, the post; their memory as a file, the
//! board; and a meter instead of rules.
//!
//!   - A member's final reply each turn is its post. @name delivers it;
//!     members who watch the author receive it either way.
//!   - A post that reaches a member wakes it for a turn, unless it is quiet or
//!     mentions nobody. That is the whole scheduler for members.
//!   - The lead is woken when a post mentions it, when Natsu has to report an
//!     event (a member stopped at a boundary, a pending approval, the budget
//!     spent), and when the swarm goes quiet with posts it has not seen.
//!   - Boundaries: exclusive write scopes in separate checkouts, merges only by
//!     the lead, at most `limits.active` members running, `limits.turns` turns.
//!
//! Prompts describe how the runtime works; they do not prescribe a workflow.
use super::js;
use super::types::{
    MemberState, StopKind, SwarmIsolation, SwarmMember, SwarmPost, SwarmRun, SwarmStatus,
};
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

pub const LEAD: &str = "lead";
pub const USER: &str = "user";
pub const ALL: &str = "all";
const RESERVED: [&str; 6] = [LEAD, USER, ALL, "natsu", "you", "board"];
pub const MAX_MEMBERS: usize = 12;
pub const MAX_POSTS: usize = 1000;
/// The most one post holds. A longer reply loses its middle, and the post says
/// how much; the board file holds what the post holds.
pub const MAX_POST: usize = 20_000;
/// All posts together; the run is saved whole, and this keeps it saveable.
pub const MAX_BOARD: usize = 2_000_000;
/// Characters of one post shown inside a turn prompt.
const SHOWN: usize = 6_000;

pub fn busy(member: &SwarmMember) -> bool {
    matches!(
        member.state,
        MemberState::Running | MemberState::Stopping | MemberState::Merging
    )
}

pub fn live(member: &SwarmMember) -> bool {
    member.state != MemberState::Retired
}

pub fn read_only(member: &SwarmMember) -> bool {
    member.files.is_empty()
}

/// Writers edit the lead's folder directly; there is nothing to merge.
pub fn shared_folder(run: &SwarmRun) -> bool {
    run.isolation == Some(SwarmIsolation::Shared)
}

pub fn valid_handle(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 32
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
        && !RESERVED.contains(&value)
}

/// `name` as an address: trimmed, without a leading @, lowercase.
pub fn handle(name: &str) -> String {
    let name = name.trim();
    name.strip_prefix('@').unwrap_or(name).to_lowercase()
}

pub fn member<'a>(run: &'a SwarmRun, name: &str) -> Option<&'a SwarmMember> {
    let key = handle(name);
    run.members.iter().find(|entry| entry.name == key)
}

pub fn member_mut<'a>(run: &'a mut SwarmRun, name: &str) -> Option<&'a mut SwarmMember> {
    let key = handle(name);
    run.members.iter_mut().find(|entry| entry.name == key)
}

/// Whether a post is delivered to a member.
pub fn reaches(post: &SwarmPost, to: &SwarmMember) -> bool {
    if post.from == to.name {
        return false;
    }
    post.to.iter().any(|name| *name == to.name || name == ALL) || to.watches.contains(&post.from)
}

/// Posts delivered to a member that it has not been given yet, up to `through`.
pub fn inbox_through<'a>(run: &'a SwarmRun, to: &SwarmMember, through: u32) -> Vec<&'a SwarmPost> {
    run.posts
        .iter()
        .filter(|post| post.n > to.seen && post.n <= through && reaches(post, to))
        .collect()
}

/// Posts delivered to a member that it has not been given yet.
pub fn inbox<'a>(run: &'a SwarmRun, to: &SwarmMember) -> Vec<&'a SwarmPost> {
    inbox_through(run, to, run.posts.len() as u32)
}

fn from_lead(post: &SwarmPost) -> bool {
    post.from == LEAD || post.from == USER
}

/// Whether a post wakes the members it reaches. A quiet post does not, and
/// neither does one that mentions nobody: watchers still receive it, at their
/// next turn.
pub fn wakes(post: &SwarmPost) -> bool {
    !post.quiet && !post.to.is_empty()
}

/// Whether a member has a reason to run a turn now.
pub fn wanted(run: &SwarmRun, to: &SwarmMember) -> bool {
    match to.state {
        MemberState::Idle => to.retry.is_some() || inbox(run, to).into_iter().any(wakes),
        // Natsu or the lead stopped it, so only the lead or the user restarts
        // it, and only by naming it: a post to everyone is not a decision about it.
        MemberState::Stopped => inbox(run, to)
            .into_iter()
            .any(|post| wakes(post) && from_lead(post) && post.to.contains(&to.name)),
        _ => false,
    }
}

pub fn remaining_turns(run: &SwarmRun) -> u32 {
    run.limits.turns.saturating_sub(run.turns)
}

fn running(run: &SwarmRun) -> u32 {
    run.members
        .iter()
        .filter(|entry| matches!(entry.state, MemberState::Running | MemberState::Stopping))
        .count() as u32
}

/// Members to start now, oldest waiting mail first, within the limits.
pub fn next_turns(run: &SwarmRun) -> Vec<&SwarmMember> {
    if run.status != SwarmStatus::Active {
        return Vec::new();
    }
    let slots = run
        .limits
        .active
        .saturating_sub(running(run))
        .min(remaining_turns(run)) as usize;
    if slots == 0 {
        return Vec::new();
    }
    let waiting_since = |entry: &SwarmMember| {
        if entry.retry.is_some() {
            0
        } else {
            inbox(run, entry)
                .into_iter()
                .find(|post| wakes(post))
                .map_or(0, |post| post.n)
        }
    };
    let mut wanted: Vec<&SwarmMember> = run
        .members
        .iter()
        .filter(|entry| wanted(run, entry))
        .collect();
    wanted.sort_by_key(|entry| waiting_since(entry));
    wanted.truncate(slots);
    wanted
}

/// Nothing will happen until the lead or the user acts.
pub fn quiet(run: &SwarmRun) -> bool {
    !run.members.iter().any(busy) && next_turns(run).is_empty()
}

/// Fenced and inline code, where @ is syntax (decorators, scoped packages).
static CODE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"```[\s\S]*?(?:```|$)|`[^`\n]*`").expect("valid code pattern"));

fn word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// One `@handle` in plain text: the byte range of `@name` and the name.
///
/// This is the desktop's
/// `/(^|[^\w@./\\-])@([a-z0-9][a-z0-9_-]*)(?![\w/\\]|\.\w)/gi`, including the
/// backtracking: the name is the longest prefix not followed by a word
/// character, a slash, or a dot before a word character. `@types/node` and
/// `@app.route` name nobody.
fn mention_matches(text: &str) -> Vec<(usize, usize, String)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'@' {
            index += 1;
            continue;
        }
        let before_ok = index == 0 || {
            let before = bytes[index - 1];
            !(word(before) || matches!(before, b'@' | b'.' | b'/' | b'\\' | b'-'))
        };
        let start = index + 1;
        let mut end = start;
        while end < bytes.len() && (word(bytes[end]) || bytes[end] == b'-') {
            end += 1;
        }
        if !before_ok || end == start || !(bytes[start].is_ascii_alphanumeric()) {
            index += 1;
            continue;
        }
        let allowed_after = |at: usize| match bytes.get(at) {
            None => true,
            Some(&next) if word(next) || next == b'/' || next == b'\\' => false,
            Some(b'.') => !bytes.get(at + 1).is_some_and(|&after| word(after)),
            Some(_) => true,
        };
        let found = (start + 1..=end).rev().find(|&cut| allowed_after(cut));
        match found {
            Some(cut) => {
                out.push((index, cut, text[start..cut].to_ascii_lowercase()));
                index = cut;
            }
            None => index += 1,
        }
    }
    out
}

/// Known handles mentioned with @ in a text, in order of first mention.
pub fn mentions(text: &str, known: &HashSet<String>) -> Vec<String> {
    let plain = CODE.replace_all(text, " ");
    let mut found: Vec<String> = Vec::new();
    for (_, _, name) in mention_matches(&plain) {
        if known.contains(&name) && !found.contains(&name) {
            found.push(name);
        }
    }
    found
}

/// A stretch of post text; `mention` is set when it is an @handle of a known name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextSegment {
    pub text: String,
    pub mention: Option<String>,
}

/// A post's text cut into plain stretches and @mentions of `known` handles,
/// under the same rules as [`mentions`]: code and longer tokens name nobody.
/// The segments always join back to the original text.
pub fn mention_segments(text: &str, known: &HashSet<String>) -> Vec<TextSegment> {
    let mut out = Vec::new();
    let mut push = |chunk: &str, mention: Option<String>| {
        if !chunk.is_empty() {
            out.push(TextSegment {
                text: chunk.to_owned(),
                mention,
            });
        }
    };
    let plain = |chunk: &str, push: &mut dyn FnMut(&str, Option<String>)| {
        let mut last = 0;
        for (start, end, name) in mention_matches(chunk) {
            if !known.contains(&name) {
                continue;
            }
            push(&chunk[last..start], None);
            push(&chunk[start..end], Some(name));
            last = end;
        }
        push(&chunk[last..], None);
    };
    let mut last = 0;
    for code in CODE.find_iter(text) {
        plain(&text[last..code.start()], &mut push);
        push(code.as_str(), None);
        last = code.end();
    }
    plain(&text[last..], &mut push);
    out
}

/// The round each post belongs to (1-based, index-aligned with `posts`). A
/// round opens when the lead or the user speaks after members have;
/// consecutive lead or user posts share a round.
pub fn rounds(posts: &[SwarmPost]) -> Vec<u32> {
    let mut round = 0;
    let mut previous_member = true;
    posts
        .iter()
        .map(|post| {
            let dispatch = from_lead(post);
            if dispatch && previous_member {
                round += 1;
            } else if round == 0 {
                round = 1;
            }
            previous_member = !dispatch;
            round
        })
        .collect()
}

/// The post an @name in post `from` should lead to: that member's next post
/// (usually the reply), else its latest earlier one.
pub fn jump_target(posts: &[SwarmPost], name: &str, from: u32) -> Option<u32> {
    let mut mine = posts.iter().filter(|post| post.from == name);
    mine.clone()
        .find(|post| post.n > from)
        .or_else(|| mine.rfind(|post| post.n < from))
        .map(|post| post.n)
}

/// A text cut to `max` UTF-16 units by dropping its middle. The cut is stated
/// where it happened, with its size: a reader must be able to tell a short
/// post from a shortened one.
pub fn clip(text: &str, max: usize) -> String {
    let length = js::len(text);
    if length <= max {
        return text.to_owned();
    }
    let note = |omitted: usize| {
        format!("\n… ({omitted} characters omitted here: a post holds at most {max})\n")
    };
    // Sized for the longest note, so a post never exceeds `max`.
    let room = max.saturating_sub(js::len(&note(length)));
    let head = room * 7 / 10;
    let tail = room - head;
    let head_text = js::prefix(text, head);
    let tail_text = if tail > 0 { js::suffix(text, tail) } else { "" };
    let omitted = length - js::len(head_text) - js::len(tail_text);
    format!("{head_text}{}{tail_text}", note(omitted))
}

/// The post a member's final reply becomes: recipients from the whole reply,
/// text clipped to [`MAX_POST`].
pub fn reply_post(run: &SwarmRun, from: &SwarmMember, reply: &str) -> (Vec<String>, String) {
    let trimmed = reply.trim();
    let text = if trimmed.is_empty() {
        "(Ended the turn without a reply.)"
    } else {
        trimmed
    };
    let mut known: HashSet<String> = [LEAD.to_owned(), ALL.to_owned()].into();
    known.extend(
        run.members
            .iter()
            .filter(|entry| live(entry) && entry.name != from.name)
            .map(|entry| entry.name.clone()),
    );
    (mentions(text, &known), clip(text, MAX_POST))
}

/// Add a post. Recipients must be live members, "lead" or "all".
pub fn add_post(
    run: &mut SwarmRun,
    from: &str,
    to: &[String],
    text: &str,
    quiet: bool,
    at: i64,
) -> Result<u32, String> {
    check_post(run, from, to, text)?;
    let mut recipients: Vec<String> = Vec::new();
    for name in to.iter().map(|name| handle(name)) {
        if !recipients.contains(&name) {
            recipients.push(name);
        }
    }
    let n = run.posts.len() as u32 + 1;
    run.posts.push(SwarmPost {
        n,
        from: from.to_owned(),
        to: recipients,
        text: clip(text.trim(), MAX_POST),
        at,
        quiet,
    });
    Ok(n)
}

/// Whether [`add_post`] would accept this post, without adding it.
pub fn check_post(run: &SwarmRun, from: &str, to: &[String], text: &str) -> Result<(), String> {
    if run.posts.len() >= MAX_POSTS {
        return Err(format!(
            "The board holds at most {MAX_POSTS} posts. Finish this swarm and start another."
        ));
    }
    let text = text.trim();
    if text.is_empty() {
        return Err("Write some text to post.".into());
    }
    let size: usize = run.posts.iter().map(|post| js::len(&post.text)).sum();
    if size + js::len(text).min(MAX_POST) > MAX_BOARD {
        return Err(format!(
            "The board holds at most {MAX_BOARD} characters. Finish this swarm and start another."
        ));
    }
    for name in to.iter().map(|name| handle(name)) {
        if name == from {
            return Err("A post cannot be addressed to its author.".into());
        }
        if name == LEAD || name == ALL {
            continue;
        }
        let Some(target) = member(run, &name) else {
            let mut names = vec![LEAD.to_owned(), ALL.to_owned()];
            names.extend(
                run.members
                    .iter()
                    .filter(|entry| live(entry))
                    .map(|entry| entry.name.clone()),
            );
            return Err(format!(
                "Unknown member \"{name}\". Address {}.",
                names.join(", ")
            ));
        };
        if !live(target) {
            return Err(format!("{name} is retired."));
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeadEvent {
    pub key: String,
    pub text: String,
}

/// Things Natsu did or noticed that the lead has to hear about.
pub fn run_events(run: &SwarmRun) -> Vec<LeadEvent> {
    let mut events: Vec<LeadEvent> = run
        .members
        .iter()
        .filter(|entry| {
            entry.state == MemberState::Stopped
                && matches!(
                    entry.stopped_by,
                    Some(StopKind::Boundary | StopKind::Failure)
                )
        })
        .map(|entry| LeadEvent {
            key: format!("stop:{}:{}", entry.name, entry.stopped_at.unwrap_or(0)),
            text: format!(
                "{} was stopped{}: {}",
                entry.name,
                if entry.stopped_by == Some(StopKind::Boundary) {
                    " at a boundary"
                } else {
                    ""
                },
                entry.note.as_deref().unwrap_or("its turn failed")
            ),
        })
        .collect();
    if remaining_turns(run) == 0 && !run.members.iter().any(busy) {
        events.push(LeadEvent {
            key: format!("budget:{}", run.limits.turns),
            text: format!(
                "The turn budget ({}) is spent; members start no new turns.",
                run.limits.turns
            ),
        });
    }
    events
}

#[derive(Clone, Debug, PartialEq)]
pub struct LeadWake {
    /// Unseen posts that mention the lead (post numbers).
    pub mail: Vec<u32>,
    /// Every post the lead has not seen, mail included (post numbers).
    pub unseen: Vec<u32>,
    pub events: Vec<LeadEvent>,
    pub quiet: bool,
}

/// Why the lead should run a turn now, if it should.
pub fn lead_wake(run: &SwarmRun, extra: &[LeadEvent]) -> Option<LeadWake> {
    if run.status != SwarmStatus::Active {
        return None;
    }
    let unseen: Vec<&SwarmPost> = run
        .posts
        .iter()
        .filter(|post| post.n > run.lead_seen && post.from != LEAD)
        .collect();
    let mail: Vec<u32> = unseen
        .iter()
        .filter(|post| post.to.iter().any(|name| name == LEAD) && !post.quiet)
        .map(|post| post.n)
        .collect();
    let events: Vec<LeadEvent> = run_events(run)
        .into_iter()
        .chain(extra.iter().cloned())
        .filter(|event| !run.announced.contains(&event.key))
        .collect();
    let still = quiet(run);
    if mail.is_empty() && events.is_empty() && !(still && !unseen.is_empty()) {
        return None;
    }
    Some(LeadWake {
        mail,
        unseen: unseen.iter().map(|post| post.n).collect(),
        events,
        quiet: still,
    })
}

fn minutes(ms: i64) -> String {
    let total = ((ms as f64 / 60_000.0) + 0.5).floor().max(0.0) as i64;
    if total < 60 {
        format!("{total}m")
    } else {
        format!("{}h{}m", total / 60, total % 60)
    }
}

/// The one-line status every turn starts with.
pub fn meter(run: &SwarmRun, now: i64) -> String {
    meter_with_memory(run, now, crate::resources::memory_usage())
}

fn meter_with_memory(run: &SwarmRun, now: i64, memory: crate::resources::MemoryUsage) -> String {
    let named = |state: MemberState| {
        run.members
            .iter()
            .filter(|entry| entry.state == state)
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>()
    };
    let working = named(MemberState::Running);
    let stopped = named(MemberState::Stopped);
    let mut parts = vec![
        format!("turn {}/{}", run.turns, run.limits.turns),
        format!(
            "running: {}",
            if working.is_empty() {
                "none".to_owned()
            } else {
                working.join(", ")
            }
        ),
    ];
    if !stopped.is_empty() {
        parts.push(format!("stopped: {}", stopped.join(", ")));
    }
    parts.push(format!("board #{}", run.posts.len()));
    parts.push(minutes(now - run.started_at));
    // Advisory only. No memory sample changes a turn budget or a member's state.
    let mut readings = Vec::new();
    if let Some(ram) = memory.physical_percent {
        readings.push(format!("RAM {ram}%"));
    }
    if let Some(commit) = memory.commit_percent {
        readings.push(format!("commit {commit}%"));
    }
    if let Some(level) = memory.kernel_pressure {
        readings.push(format!(
            "pressure {}",
            match level {
                0 | 1 => "normal",
                2 => "high",
                _ => "critical",
            }
        ));
    }
    if !readings.is_empty() {
        parts.push(format!("memory: {}", readings.join(", ")));
    }
    format!("[swarm] {}", parts.join(" · "))
}

fn address(post: &SwarmPost) -> String {
    if post.to.is_empty() {
        "board".into()
    } else {
        post.to.join(", ")
    }
}

fn shown(post: &SwarmPost) -> String {
    let text = if js::len(&post.text) > SHOWN {
        format!(
            "{}\n… (continues in the board file, post #{})",
            js::prefix(&post.text, SHOWN),
            post.n
        )
    } else {
        post.text.clone()
    };
    format!("#{} {} → {}\n{}", post.n, post.from, address(post), text)
}

fn first_line(text: &str) -> String {
    let line = text
        .split('\n')
        .find(|entry| !entry.trim().is_empty())
        .map(str::trim)
        .unwrap_or("");
    if js::len(line) > 140 {
        format!("{}…", js::prefix(line, 137))
    } else {
        line.to_owned()
    }
}

/// Roster lines; `you` marks the reader.
pub fn roster(run: &SwarmRun, you: Option<&str>) -> String {
    let mut lines: Vec<String> = run
        .members
        .iter()
        .filter(|entry| live(entry))
        .map(|entry| {
            let mut parts = vec![
                format!(
                    "- {}{}: {}",
                    entry.name,
                    if Some(entry.name.as_str()) == you {
                        " (you)"
                    } else {
                        ""
                    },
                    entry.role
                ),
                format!("{}/{}", entry.harness, entry.model),
                if read_only(entry) {
                    "read-only".to_owned()
                } else {
                    format!("writes {}", entry.files.join(", "))
                },
            ];
            if !entry.watches.is_empty() {
                parts.push(format!("watches {}", entry.watches.join(", ")));
            }
            if let Some(workspace) = &entry.workspace {
                parts.push(format!("checkout {}", workspace.checkout_cwd));
            }
            parts.push(entry.state.as_str().to_owned());
            parts.join(" · ")
        })
        .collect();
    lines.push(if shared_folder(run) {
        format!(
            "- lead: works in {}, the folder every writer edits",
            run.workspace.checkout_cwd
        )
    } else {
        format!("- lead: merges members into {}", run.workspace.checkout_cwd)
    });
    lines.join("\n")
}

fn envelope(body: &str) -> String {
    format!("<natsu_assignment>\n{body}\n</natsu_assignment>")
}

/// Where a member's turn runs.
#[derive(Clone, Debug, Default)]
pub struct TurnContext<'a> {
    pub now: i64,
    pub checkout: Option<&'a str>,
    pub scratch_dir: Option<&'a str>,
}

/// A member's turn: the meter and its new mail, visible in its transcript,
/// and the runtime description, which the transcript hides.
pub fn member_turn(run: &SwarmRun, to: &SwarmMember, context: &TurnContext) -> String {
    let mut visible = vec![meter(run, context.now)];
    if let Some(retry) = &to.retry {
        visible.push(format!("Natsu: {retry}"));
    }
    visible.extend(inbox(run, to).into_iter().map(shown));
    let visible = visible.join("\n\n");
    let board = run
        .board_file
        .as_ref()
        .map(|file| format!("The whole board, every post as it was posted, is the file {file}."))
        .unwrap_or_default();
    let scratch = context
        .scratch_dir
        .map(|dir| format!(" and your scratch directory {dir} (TMPDIR points there)"))
        .unwrap_or_default();
    let checkout_cwd = &run.workspace.checkout_cwd;
    let boundary = if read_only(to) {
        let place = if scratch.is_empty() {
            " a temporary directory".to_owned()
        } else {
            scratch.strip_prefix(" and").unwrap_or(&scratch).to_owned()
        };
        format!("You are read-only: write nothing in any checkout; you may write only in{place}. Read anything, other members' checkouts included.")
    } else if shared_folder(run) {
        format!(
            "You write only {} in the project folder {checkout_cwd}{scratch}; other members edit their own files in the same folder at the same time. Read anything.",
            to.files.join(", ")
        )
    } else {
        format!(
            "You write only {} in your own checkout{}{scratch}. Read anything, other members' checkouts included.",
            to.files.join(", "),
            context.checkout.map(|checkout| format!(" {checkout}")).unwrap_or_default()
        )
    };
    let landing = if shared_folder(run) {
        "your writes land in the project as you make them."
    } else {
        "the lead merges your checkout into the project."
    };
    // Where the members' work can be seen together is a fact of the runtime,
    // and not one a member can work out from its own checkout.
    let apart = if shared_folder(run) {
        String::new()
    } else {
        format!(
            "Checkouts are separate. {} The members' work exists together only in the lead's checkout, once the lead has merged it.",
            if read_only(to) {
                "You work in the lead's checkout, which holds only what the lead has merged; a writer's unmerged changes are only in its own checkout (listed under Members)."
            } else {
                "Yours started from the lead's checkout as it was when yours was created; another writer's unmerged changes are only in its own checkout (listed under Members), and yours only in yours."
            }
        )
    };
    let mut description = vec![
        format!("You are \"{}\" in a Natsu Swarm: CLI agents working toward one goal and talking on a shared board. Nothing else is decided for you; how you approach your part is yours to manage.", to.name),
        "- Each turn starts with a status line (turns spent against the swarm's budget, who is running, board size, elapsed time, and local memory usage when available) and the posts that reached you since your last turn.".to_owned(),
        format!("- Your final reply is posted to the board under your name and ends your turn. A post holds {MAX_POST} characters; a longer reply loses its middle. Mention @name to deliver it to a member, @lead for the lead, @all for everyone; members who watch you receive it either way. A post that mentions nobody wakes no one: watchers read it at their next turn, and the lead when the swarm goes quiet."),
        "- A post that reaches you and mentions someone wakes you for another turn; you keep this conversation between turns.".to_owned(),
    ];
    if !board.is_empty() {
        description.push(format!(
            "- {board} Read or search it when you need earlier posts."
        ));
    }
    description.push(format!(
        "- Natsu keeps these boundaries: {boundary} A write outside them stops your turn. Never commit, push, switch branches, create worktrees or start other agents; {landing}"
    ));
    if !apart.is_empty() {
        description.push(format!("- {apart}"));
    }
    let members = format!("Members:\n{}", roster(run, Some(&to.name)));
    let body = if to.turns == 0 {
        description.push(format!("Goal: {}", run.goal));
        description.push(members);
        description.join("\n")
    } else {
        [members, board]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    };
    format!("{visible}\n\n{}", envelope(&body))
}

/// How the lead acts on the swarm.
#[derive(Clone, Debug, Default)]
pub struct LeadControl<'a> {
    pub command: &'a str,
    pub mcp: bool,
    pub note: Option<&'a str>,
}

/// What a lead turn is told about the swarm while it is active.
pub fn lead_runtime(run: &SwarmRun, control: &LeadControl) -> String {
    let act = if control.mcp {
        r#"Act through the natsu_swarm MCP tool "swarm" with {"action": ..., "input": {...}}; {"action":"help"} lists every field."#.to_owned()
    } else {
        format!(
            "Act with {} ACTION --json '{{...}}'; {} help lists every field. Each call prints one JSON line; if it failed after reaching Natsu, retry with the requestId it returned.{}",
            control.command,
            control.command,
            control.note.unwrap_or("")
        )
    };
    let has_preferences = run.preferences.as_ref().is_some_and(|preferences| {
        !preferences.kinds.is_empty()
            || preferences
                .specialties
                .as_ref()
                .is_some_and(|specialties| !specialties.is_empty())
    });
    let shared = shared_folder(run);
    let checkout = &run.workspace.checkout_cwd;
    let lines = [
        "<natsu_swarm>".to_owned(),
        format!(
            "You lead the Natsu Swarm \"{}\". Members are CLI agents, {}, talking on a shared board. You decide how the work is divided, who talks to whom, when a result is good enough and when the swarm is done. Nothing else is decided for you.",
            run.title,
            if shared { "all working in your folder" } else { "each in its own checkout" }
        ),
        format!(
            "- {act} Actions: board, post, add, scope, {}steer, stop, retire, respond, answer, finish.",
            if shared { "" } else { "merge, " }
        ),
        if has_preferences {
            "- The user configured model preferences for roles/specialties; check board.preferences as guidance when calling add (you may pass modelSettings too).".to_owned()
        } else {
            String::new()
        },
        "- A post wakes the members it reaches, unless it is quiet or mentions nobody. A member's final reply is its post; a member that watches another receives all of its posts.".to_owned(),
        "- You are woken when a post mentions @lead, when Natsu stops a member or one needs your approval or answer, and when the swarm goes quiet with posts you have not seen. Each wake starts with a status line and those posts.".to_owned(),
        run.board_file
            .as_ref()
            .map(|file| format!("- The whole board is the file {file}."))
            .unwrap_or_default(),
        if shared {
            format!("- Natsu keeps these boundaries: members write only their own files, all in your folder {checkout} (it is not a Git repository with a commit, so there are no separate checkouts and nothing to merge: their writes land as they make them); at most {} members run at once; the swarm has {} turns, yours included.", run.limits.active, run.limits.turns)
        } else {
            format!("- Natsu keeps these boundaries: members write only their own files, each in its own checkout; nothing reaches your checkout {checkout} until you merge a member; at most {} members run at once; the swarm has {} turns, yours included. Members never commit or push.", run.limits.active, run.limits.turns)
        },
        if shared {
            String::new()
        } else {
            "- Checkouts are separate: a writer's starts from yours as it is when the checkout is created, and never holds another member's unmerged changes. The members' work exists together only in your checkout, once you have merged it; read-only members work in your checkout.".to_owned()
        },
        if shared {
            "- finish needs no member in a turn.".to_owned()
        } else {
            "- finish needs every member's changes merged or the member retired. Any Git finalization the user asked for is yours to do after finish.".to_owned()
        },
        "</natsu_swarm>".to_owned(),
    ];
    lines
        .into_iter()
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn post(run: &SwarmRun, n: u32) -> Option<&SwarmPost> {
    run.posts
        .get((n as usize).wrapping_sub(1))
        .filter(|post| post.n == n)
        .or_else(|| run.posts.iter().find(|post| post.n == n))
}

/// The text of a lead wake.
pub fn lead_wake_text(run: &SwarmRun, wake: &LeadWake, now: i64) -> String {
    let mut parts = vec![meter(run, now)];
    if !wake.mail.is_empty() {
        parts.push("Posts to you:".into());
        parts.extend(wake.mail.iter().filter_map(|n| post(run, *n)).map(shown));
    }
    let others: Vec<&SwarmPost> = wake
        .unseen
        .iter()
        .filter(|n| !wake.mail.contains(n))
        .filter_map(|n| post(run, *n))
        .collect();
    if !others.is_empty() {
        parts.push(format!(
            "Also new on the board:\n{}",
            others
                .iter()
                .map(|post| format!(
                    "#{} {} → {}: {} ({} chars)",
                    post.n,
                    post.from,
                    address(post),
                    first_line(&post.text),
                    js::len(&post.text)
                ))
                .collect::<Vec<_>>()
                .join("\n")
        ));
    }
    if !wake.events.is_empty() {
        parts.push(format!(
            "Natsu:\n{}",
            wake.events
                .iter()
                .map(|event| format!("- {}", event.text))
                .collect::<Vec<_>>()
                .join("\n")
        ));
    }
    if wake.quiet {
        parts.push("The swarm is quiet: no member is running or has a reason to start.".into());
    }
    parts.push(format!("Members:\n{}", roster(run, None)));
    parts.join("\n\n")
}

/// The board as a file members read with their own tools.
pub fn board_markdown(run: &SwarmRun) -> String {
    let time = |at: i64| {
        chrono::DateTime::from_timestamp_millis(at)
            .map(|time| time.format("%H:%M").to_string())
            .unwrap_or_else(|| "00:00".into())
    };
    let mut parts = vec![
        format!("# Swarm: {}", run.title),
        format!("Goal: {}", run.goal),
        format!("## Members\n{}", roster(run, None)),
        "## Posts".to_owned(),
    ];
    parts.extend(run.posts.iter().map(|post| {
        format!(
            "### #{} {} → {}{} · {}\n\n{}",
            post.n,
            post.from,
            address(post),
            if post.quiet { " (quiet)" } else { "" },
            time(post.at),
            post.text
        )
    }));
    parts.join("\n\n")
}

#[cfg(test)]
#[path = "rules_tests.rs"]
mod tests;
