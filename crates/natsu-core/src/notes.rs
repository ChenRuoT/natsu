//! Notes share their identities, slugs and storage format with the desktop app.
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use serde::{Deserialize, Serialize};

pub const MAX_TITLE: usize = 200;
pub const MAX_BODY: usize = 1_000_000;
pub const MAX_TAGS: usize = 20;
pub const MAX_TAG_LENGTH: usize = 48;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub id: String,
    pub slug: String,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_cwd: Option<String>,
    #[serde(default)]
    pub slug_pending: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteUpsert {
    pub id: String,
    pub title: String,
    pub body: String,
    pub tags: Vec<String>,
    pub source_session_id: Option<String>,
    /// Omit on update to keep the saved project directory. `~` means no project.
    pub source_cwd: Option<String>,
    pub finalize_slug: bool,
}

impl Note {
    pub fn upsert(&self, finalize_slug: bool) -> NoteUpsert {
        NoteUpsert {
            id: self.id.clone(),
            title: self.title.clone(),
            body: self.body.clone(),
            tags: self.tags.clone(),
            source_session_id: self.source_session_id.clone(),
            source_cwd: self.source_cwd.clone(),
            finalize_slug,
        }
    }

    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        query.is_empty()
            || [&self.title, &self.body, &self.slug]
                .iter()
                .any(|value| value.to_lowercase().contains(&query))
            || self
                .tags
                .iter()
                .any(|tag| tag.contains(query.trim_start_matches('#')))
            || self
                .project_name()
                .is_some_and(|name| name.to_lowercase().contains(&query))
    }

    pub fn project_name(&self) -> Option<String> {
        self.source_cwd
            .as_deref()
            .filter(|cwd| is_project(cwd))
            .map(crate::files::leaf_name)
    }

    pub fn in_project(&self, scope: Option<&str>) -> bool {
        let Some(scope) = scope else { return true };
        self.source_cwd
            .as_deref()
            .filter(|cwd| is_project(cwd))
            .is_none_or(|cwd| crate::files::path_key(cwd) == crate::files::path_key(scope))
    }

    pub fn preview(&self) -> String {
        preview_text(&self.body, &self.title)
    }
}

/// Longest preview in characters; a longer one ends with an ellipsis.
const PREVIEW_CHARS: usize = 120;
/// A long note is first read up to a blank line after this many bytes.
const PREVIEW_HEAD: usize = 8 * 1024;

fn preview_text(body: &str, title: &str) -> String {
    let head = preview_head(body);
    let mut text = scan_preview(head, title);
    // A short result is read again from the whole note. A long one is taken from the
    // head, which only differs when a list that starts near the top runs past the cut.
    if head.len() < body.len() && text.chars().count() < PREVIEW_CHARS {
        text = scan_preview(body, title);
    }
    if text.chars().count() > PREVIEW_CHARS {
        format!(
            "{}…",
            text.chars().take(PREVIEW_CHARS - 1).collect::<String>()
        )
    } else {
        text
    }
}

/// The start of a long note, ending after a blank line, so that a 1 MB note is not parsed on every draw.
fn preview_head(body: &str) -> &str {
    if body.len() <= PREVIEW_HEAD {
        return body;
    }
    let mut from = PREVIEW_HEAD;
    while !body.is_char_boundary(from) {
        from -= 1;
    }
    let Some(newline) = body[from..].find('\n') else {
        return body;
    };
    let mut end = from + newline + 1;
    for line in body[end..].split_inclusive('\n') {
        end += line.len();
        if line.trim().is_empty() {
            return &body[..end];
        }
    }
    body
}

fn scan_preview(markdown: &str, title: &str) -> String {
    let mut scan = PreviewScan {
        title,
        ..PreviewScan::default()
    };
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_CJK_FRIENDLY_EMPHASIS;
    for event in Parser::new_ext(markdown, options) {
        if scan.chars >= PREVIEW_CHARS {
            break;
        }
        scan.event(event);
    }
    scan.parts.join(" ")
}

/// Keeps the words of paragraphs and list items, the first column of a table and a
/// count of task-list items. Markup goes, identifiers such as `test_units` stay.
#[derive(Default)]
struct PreviewScan<'a> {
    title: &'a str,
    parts: Vec<String>,
    chars: usize,
    text: String,
    /// Open headings, code blocks and images: their text is not shown.
    hidden: usize,
    /// One entry per open list item: `Some(checked)` for a task.
    items: Vec<Option<bool>>,
    /// One entry per open list: tasks done and tasks open.
    lists: Vec<(usize, usize)>,
    /// First-column values of the table being read.
    table: Option<Vec<String>>,
    in_table_head: bool,
    table_cell: usize,
}

impl PreviewScan<'_> {
    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Text(value) | Event::Code(value) => {
                if self.hidden == 0 {
                    self.text.push_str(&value);
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if self.hidden == 0 && !self.text.is_empty() {
                    self.text.push(' ');
                }
            }
            Event::TaskListMarker(checked) => {
                if let Some(item) = self.items.last_mut() {
                    *item = Some(checked);
                }
                if let Some((done, open)) = self.lists.last_mut() {
                    if checked {
                        *done += 1;
                    } else {
                        *open += 1;
                    }
                }
            }
            Event::Start(tag) => {
                if matches!(
                    tag,
                    Tag::Paragraph
                        | Tag::Heading { .. }
                        | Tag::BlockQuote(..)
                        | Tag::CodeBlock(..)
                        | Tag::List(..)
                        | Tag::Item
                        | Tag::Table(..)
                ) {
                    self.finish_block();
                }
                match tag {
                    Tag::Heading { .. } | Tag::CodeBlock(..) | Tag::Image { .. } => {
                        self.hidden += 1
                    }
                    Tag::Item => self.items.push(None),
                    Tag::List(..) => self.lists.push((0, 0)),
                    Tag::Table(..) => self.table = Some(Vec::new()),
                    Tag::TableHead => {
                        self.in_table_head = true;
                        self.table_cell = 0;
                    }
                    Tag::TableRow => self.table_cell = 0,
                    _ => {}
                }
            }
            Event::End(tag) => match tag {
                TagEnd::Heading(_) | TagEnd::CodeBlock | TagEnd::Image => {
                    self.hidden = self.hidden.saturating_sub(1)
                }
                TagEnd::Paragraph => self.finish_block(),
                TagEnd::Item => {
                    if self.items.pop().flatten().is_some() {
                        self.text.clear();
                    } else {
                        self.commit();
                    }
                }
                TagEnd::List(_) => {
                    let (done, open) = self.lists.pop().unwrap_or_default();
                    if done + open > 0 {
                        self.push(format!("{done} done, {open} open"));
                    }
                }
                TagEnd::Table => {
                    if let Some(values) = self.table.take() {
                        if !values.is_empty() {
                            self.push(values.join(", "));
                        }
                    }
                }
                TagEnd::TableHead => self.in_table_head = false,
                TagEnd::TableCell => {
                    let value = std::mem::take(&mut self.text).trim().to_owned();
                    if !self.in_table_head && self.table_cell == 0 && !value.is_empty() {
                        if let Some(column) = self.table.as_mut() {
                            column.push(value);
                        }
                    }
                    self.table_cell += 1;
                }
                _ => {}
            },
            _ => {}
        }
    }

    /// A task item shows only its list's count, so its own text is dropped.
    fn finish_block(&mut self) {
        if matches!(self.items.last(), Some(Some(_))) {
            self.text.clear();
        } else {
            self.commit();
        }
    }

    fn commit(&mut self) {
        let text = std::mem::take(&mut self.text).trim().to_owned();
        if !text.is_empty() {
            self.push(text);
        }
    }

    fn push(&mut self, part: String) {
        // The first line is the title, which `title` has already unwrapped.
        if unwrap_markdown(&part) == self.title {
            return;
        }
        self.chars += part.chars().count() + 1;
        self.parts.push(part);
    }
}

pub fn is_project(cwd: &str) -> bool {
    let path = crate::files::path_key(cwd);
    if path.trim().is_empty()
        || path == "~"
        || path == "/"
        || path.contains(".app/")
        || cwd.contains(".app\\")
    {
        return false;
    }
    let parts = path
        .split('/')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    let drive = parts.first().is_some_and(|part| {
        part.len() == 2 && part.as_bytes()[0].is_ascii_alphabetic() && part.ends_with(':')
    });
    if (drive && parts.len() == 1)
        || (parts.len() == 2 && matches!(parts[0], "Users" | "home"))
        || (drive && parts.len() == 3 && parts[1].eq_ignore_ascii_case("Users"))
    {
        return false;
    }
    crate::accounts::home()
        .is_none_or(|home| crate::files::path_key(&home.to_string_lossy()) != path)
}

pub fn normalize_tags(tags: &[String]) -> Vec<String> {
    let mut result = Vec::new();
    for input in tags {
        let tag = input
            .trim()
            .trim_start_matches('#')
            .split_whitespace()
            .collect::<Vec<_>>()
            .join("-")
            .to_lowercase()
            .chars()
            .take(MAX_TAG_LENGTH)
            .collect::<String>()
            .trim_end_matches('-')
            .to_owned();
        if !tag.is_empty() && !result.contains(&tag) {
            result.push(tag);
        }
        if result.len() == MAX_TAGS {
            break;
        }
    }
    result
}

pub fn title(text: &str) -> String {
    for line in text.lines() {
        if let Some(heading) = heading(line) {
            let title = unwrap_markdown(heading);
            if !title.is_empty() {
                return title.chars().take(MAX_TITLE).collect();
            }
        }
    }
    let mut fence = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("```") {
            fence = !fence;
            continue;
        }
        if fence || line.is_empty() || line == "---" {
            continue;
        }
        let title = unwrap_markdown(line);
        if !title.is_empty() {
            return title.chars().take(MAX_TITLE).collect();
        }
    }
    "Untitled".into()
}

fn heading(line: &str) -> Option<&str> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let text = &line[indent..];
    let count = text.bytes().take_while(|c| *c == b'#').count();
    if (1..=6).contains(&count) && text[count..].starts_with(char::is_whitespace) {
        Some(text[count..].trim())
    } else {
        None
    }
}

fn unwrap_markdown(text: &str) -> String {
    static IMAGE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"!\[[^\]]*\]\([^)]*\)").unwrap());
    static LINK: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"\[([^\]]+)\]\([^)]*\)").unwrap());
    LINK.replace_all(&IMAGE.replace_all(text, ""), "$1")
        .chars()
        .filter(|ch| !matches!(ch, '*' | '_' | '`'))
        .collect::<String>()
        .trim()
        .to_owned()
}

/// The same prompt boundary as `injectNotePrompt` in the desktop composer.
pub fn inject_prompt(text: &str, notes: &[Note]) -> String {
    if notes.is_empty() {
        return text.into();
    }
    let blocks = notes
        .iter()
        .map(|note| {
            format!(
                "Referenced note \"{}\":\n\n{}",
                if note.title.trim().is_empty() {
                    "Untitled"
                } else {
                    note.title.trim()
                },
                note.body.trim()
            )
        })
        .collect::<Vec<_>>();
    format!("{}\n\n---\n{}", text.trim_end(), blocks.join("\n"))
}

pub fn compose_message(note: &Note, text: &str) -> String {
    inject_prompt(
        if text.trim().is_empty() {
            "Use this note."
        } else {
            text.trim()
        },
        std::slice::from_ref(note),
    )
}

pub fn slugs_in_text(text: &str) -> Vec<String> {
    static SLUG: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"(?:^|\s)@note/([A-Za-z0-9_-]+)").unwrap());
    let mut result = Vec::new();
    for capture in SLUG.captures_iter(text) {
        let slug = capture[1].to_owned();
        if !result.contains(&slug) {
            result.push(slug);
        }
    }
    result
}

#[derive(Clone, Debug)]
pub struct NoteImageAsset {
    pub name: String,
    pub markdown_path: String,
}

pub fn image_markdown(asset: &NoteImageAsset) -> String {
    let alt = asset
        .name
        .replace(['\r', '\n'], " ")
        .replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]");
    format!("![{alt}]({})", asset.markdown_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(body: &str) -> Note {
        Note {
            id: "n1".into(),
            slug: "n1".into(),
            title: "Untitled note".into(),
            body: body.into(),
            tags: Vec::new(),
            source_session_id: None,
            source_cwd: None,
            slug_pending: false,
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn preview_keeps_identifiers_and_drops_only_markup() {
        let preview = |body: &str| note(body).preview();
        assert_eq!(
            preview("`src/test_units.py`, see MAX_RETRIES"),
            "src/test_units.py, see MAX_RETRIES"
        );
        assert_eq!(preview("3 * 4 = 12"), "3 * 4 = 12");
        assert_eq!(
            preview(
                "| Unit | Factor |\n|---|---|\n| knots | 1.944 |\n| kilometres per hour | 1.852 |\n| Beaufort | 0.837 |"
            ),
            "knots, kilometres per hour, Beaufort"
        );
        assert_eq!(
            preview("- [x] run the tests\n- [x] fix the build\n- [ ] write the notes"),
            "2 done, 1 open"
        );
        assert_eq!(
            preview("**src/test_units.py** holds MAX_RETRIES"),
            "src/test_units.py holds MAX_RETRIES"
        );
        assert_eq!(
            preview("| Unit | Factor |\n|---|---|\n| knots | 1.944 |"),
            "knots"
        );
        assert_eq!(preview("**重点：**先看这里。"), "重点：先看这里。");
    }
}
