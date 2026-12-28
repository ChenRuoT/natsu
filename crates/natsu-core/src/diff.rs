//! The unified review's diff model: unifiedDiff.ts, lineDiff.ts and the hunk
//! staging in editorGit.ts. Files are compared line by line (each line with
//! its newline, as git and lineDiff.ts do), then grouped into chunks exactly
//! as CodeMirror's `Chunk.build` with `presentableDiff` does: changes less
//! than three UTF-16 units apart merge, and chunks cover whole lines.
use similar::{capture_diff_deadline, Algorithm, DiffOp};
use std::time::{Duration, Instant};

pub const CONTEXT_DEFAULT: usize = 3;
/// lineDiff.ts's line pass budget.
const LINE_PASS_TIMEOUT: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LineKind {
    Add,
    Del,
    Context,
    Hunk,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub kind: LineKind,
    pub text: String,
    pub old_number: Option<u32>,
    pub new_number: Option<u32>,
    /// The change chunk an added or deleted line belongs to: what TS keeps
    /// as `pos` to stage that hunk.
    pub chunk: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Hunk {
        lines: Vec<Line>,
        chunk: Option<usize>,
    },
    Fold {
        id: String,
        lines: Vec<Line>,
    },
}
impl Block {
    pub fn lines(&self) -> &[Line] {
        match self {
            Self::Hunk { lines, .. } | Self::Fold { lines, .. } => lines,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct UnifiedFile {
    pub additions: u32,
    pub deletions: u32,
    pub lines: Vec<Line>,
    pub blocks: Vec<Block>,
}

pub fn build_unified_file(original: &str, current: &str, context: usize) -> UnifiedFile {
    let lines = unified_lines(original, current);
    let additions = lines.iter().filter(|l| l.kind == LineKind::Add).count() as u32;
    let deletions = lines.iter().filter(|l| l.kind == LineKind::Del).count() as u32;
    let blocks = fold_unified_lines(&lines, context);
    UnifiedFile {
        additions,
        deletions,
        lines,
        blocks,
    }
}

/// Context beyond `context` lines from any change folds away; the rest
/// form hunks, each carrying its first line's chunk.
pub fn fold_unified_lines(lines: &[Line], context: usize) -> Vec<Block> {
    if lines.is_empty() {
        return Vec::new();
    }
    let mut visible: Vec<bool> = lines.iter().map(|l| l.kind != LineKind::Context).collect();
    if context > 0 {
        for (index, line) in lines.iter().enumerate() {
            if matches!(line.kind, LineKind::Context | LineKind::Hunk) {
                continue;
            }
            let from = index.saturating_sub(context);
            let to = index.saturating_add(context).min(lines.len() - 1);
            for inner in from..=to {
                if lines[inner].kind == LineKind::Context {
                    visible[inner] = true;
                }
            }
        }
    }
    let mut blocks = Vec::new();
    let mut index = 0;
    let mut fold_id = 0;
    while index < lines.len() {
        let hidden = |i: usize| lines[i].kind == LineKind::Context && !visible[i];
        if hidden(index) {
            let start = index;
            while index < lines.len() && hidden(index) {
                index += 1;
            }
            blocks.push(Block::Fold {
                id: format!("fold-{fold_id}"),
                lines: lines[start..index].to_vec(),
            });
            fold_id += 1;
            continue;
        }
        let start = index;
        let mut chunk = None;
        while index < lines.len() && !hidden(index) {
            chunk = chunk.or(lines[index].chunk);
            index += 1;
        }
        blocks.push(Block::Hunk {
            lines: lines[start..index].to_vec(),
            chunk,
        });
    }
    blocks
}

/// stageChunkText: `original` with only that chunk of `current` applied.
pub fn stage_chunk(original: &str, current: &str, chunk: usize) -> Option<String> {
    let old = Doc::new(original);
    let new = Doc::new(current);
    let range = chunks(&old, &new).into_iter().nth(chunk)?;
    // applySide: the chunk's lines without their last newline, plus one
    // when the replaced range ends inside the original.
    let mut insert = new.slice(range.from_b, range.from_b.max(range.to_b.saturating_sub(1)));
    if range.from_b != range.to_b && range.to_a <= old.len {
        insert.push('\n');
    }
    let from = old.byte(range.from_a);
    let to = old.byte(range.to_a.min(old.len));
    Some(format!(
        "{}{}{}",
        &original[..from],
        insert,
        &original[to..]
    ))
}

/// diffComment.ts's `diffCommentLocation`: `path:line`.
pub fn comment_location(path: &str, line: &Line) -> String {
    comment_range_location(path, std::slice::from_ref(line))
}

/// Formats a comment location for a contiguous slice of diff lines:
/// `path:line` for a single line, `path:start-end` for a multi-line range.
pub fn comment_range_location(path: &str, lines: &[Line]) -> String {
    if lines.is_empty() {
        return path.to_owned();
    }
    let all_deleted = lines.iter().all(|l| l.kind == LineKind::Del);
    let (start, end) = if all_deleted {
        (
            lines.iter().find_map(|l| l.old_number),
            lines.iter().rev().find_map(|l| l.old_number),
        )
    } else {
        let new_start = lines.iter().find_map(|l| l.new_number);
        let new_end = lines.iter().rev().find_map(|l| l.new_number);
        if new_start.is_some() {
            (new_start, new_end)
        } else {
            (
                lines.iter().find_map(|l| l.old_number),
                lines.iter().rev().find_map(|l| l.old_number),
            )
        }
    };
    match (start, end) {
        (Some(s), Some(e)) if s == e => format!("{path}:{s}"),
        (Some(s), Some(e)) => format!("{path}:{s}-{e}"),
        (Some(s), None) => format!("{path}:{s}"),
        _ => path.to_owned(),
    }
}

fn deleted_marker(lines: &[Line]) -> &'static str {
    if lines.len() == 1 && lines[0].kind == LineKind::Del {
        " (deleted line)"
    } else if !lines.is_empty() && lines.iter().all(|l| l.kind == LineKind::Del) {
        " (deleted lines)"
    } else {
        ""
    }
}

fn quote_diff_lines(lines: &[Line]) -> String {
    lines
        .iter()
        .map(|line| {
            let marker = match line.kind {
                LineKind::Add => "+",
                LineKind::Del => "-",
                _ => " ",
            };
            format!("> {marker}{}", line.text)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// formatDiffComment: a quoted line and the comment, for the composer.
pub fn format_comment(path: &str, line: &Line, comment: &str) -> String {
    format_range_comment(path, std::slice::from_ref(line), comment, false)
}

/// Says that a location and its code no longer match the file.
const OUTDATED: &str =
    " (outdated: the code changed after this comment was written; the line numbers and code are from then)";

/// Formats a comment attached to one or more contiguous diff lines. `outdated`:
/// the lines are no longer in the file as quoted.
pub fn format_range_comment(path: &str, lines: &[Line], comment: &str, outdated: bool) -> String {
    if lines.is_empty() {
        return String::new();
    }
    let body = comment.replace("\r\n", "\n").replace('\r', "\n");
    let body = body.trim();
    if body.is_empty() {
        return String::new();
    }
    let deleted = deleted_marker(lines);
    let location = comment_range_location(path, lines).replace('`', "\\`");
    let quoted = quote_diff_lines(lines);
    let outdated = if outdated { OUTDATED } else { "" };
    format!("Diff comment on `{location}`{deleted}{outdated}:\n\n{quoted}\n\n{body}")
}

/// One queued diff review annotation to include in a batched prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiffComment<'a> {
    pub path: &'a str,
    pub lines: &'a [Line],
    pub body: &'a str,
    /// The lines are no longer in the file as quoted.
    pub outdated: bool,
}

/// Groups queued diff annotations by file path and joins them into one
/// deterministic Markdown prompt block for the chat composer.
pub fn format_comment_batch(comments: &[DiffComment<'_>]) -> String {
    let mut groups: Vec<(&str, Vec<(&DiffComment<'_>, String)>)> = Vec::new();
    for item in comments {
        if item.lines.is_empty() {
            continue;
        }
        let normalized = item.body.replace("\r\n", "\n").replace('\r', "\n");
        let trimmed = normalized.trim();
        if trimmed.is_empty() {
            continue;
        }
        let body = trimmed.to_owned();
        if let Some((_, list)) = groups.iter_mut().find(|(path, _)| *path == item.path) {
            list.push((item, body));
        } else {
            groups.push((item.path, vec![(item, body)]));
        }
    }
    if groups.is_empty() {
        return String::new();
    }
    let total: usize = groups.iter().map(|(_, items)| items.len()).sum();
    let files = groups.len();
    let ann_word = if total == 1 {
        "annotation"
    } else {
        "annotations"
    };
    let file_word = if files == 1 { "file" } else { "files" };
    let mut sections = Vec::with_capacity(groups.len() + 1);
    sections.push(format!(
        "Diff review comments ({total} {ann_word} across {files} {file_word}):"
    ));
    for (path, items) in groups {
        let escaped_path = path.replace('`', "\\`");
        let mut block = format!("### `{escaped_path}`");
        for (item, body) in items {
            let location = comment_range_location(item.path, item.lines).replace('`', "\\`");
            let deleted = deleted_marker(item.lines);
            let quoted = quote_diff_lines(item.lines);
            let outdated = if item.outdated { OUTDATED } else { "" };
            block.push_str(&format!(
                "\n\n- `{location}`{deleted}{outdated}:\n{quoted}\n\n{body}"
            ));
        }
        sections.push(block);
    }
    sections.join("\n\n")
}

/// Monospace columns: tab stops of 4, wide CJK and emoji 2, marks 0.
pub fn visual_columns(text: &str) -> usize {
    use unicode_width::UnicodeWidthChar;
    let mut columns = 0;
    for ch in text.chars() {
        columns += match ch {
            '\t' => 4 - columns % 4,
            c if (c as u32) < 128 => 1,
            c => c.width().unwrap_or(1),
        };
    }
    columns
}

/// CodeMirror's `Text` over `value.split("\n")`, addressed in UTF-16 units.
struct Doc<'a> {
    source: &'a str,
    lines: Vec<&'a str>,
    /// UTF-16 offset of each line's start.
    starts: Vec<usize>,
    /// Byte offset of each line's start.
    bytes: Vec<usize>,
    len: usize,
}
impl<'a> Doc<'a> {
    fn new(source: &'a str) -> Self {
        let lines: Vec<&str> = source.split('\n').collect();
        let mut starts = Vec::with_capacity(lines.len());
        let mut bytes = Vec::with_capacity(lines.len());
        let (mut at, mut byte) = (0, 0);
        for line in &lines {
            starts.push(at);
            bytes.push(byte);
            at += utf16_len(line) + 1;
            byte += line.len() + 1;
        }
        Self {
            source,
            len: at - 1,
            lines,
            starts,
            bytes,
        }
    }
    /// The 0-based line containing `pos`.
    fn line_at(&self, pos: usize) -> usize {
        self.starts
            .partition_point(|start| *start <= pos)
            .saturating_sub(1)
    }
    fn line_to(&self, line: usize) -> usize {
        self.starts[line] + utf16_len(self.lines[line])
    }
    /// The byte offset of a UTF-16 offset.
    fn byte(&self, pos: usize) -> usize {
        let line = self.line_at(pos);
        let mut units = self.starts[line];
        let mut byte = self.bytes[line];
        for ch in self.lines[line].chars() {
            if units >= pos {
                break;
            }
            units += ch.len_utf16();
            byte += ch.len_utf8();
        }
        if units < pos {
            // Past the line's end: its newline.
            byte += 1;
        }
        byte.min(self.source.len())
    }
    fn slice(&self, from: usize, to: usize) -> String {
        self.source[self.byte(from)..self.byte(to.min(self.len))].to_owned()
    }
    /// linesInRange: 1-based numbers and texts of the lines `from..to` touches.
    fn lines_in_range(&self, from: usize, to: usize) -> Vec<(u32, &'a str)> {
        if from >= to || self.len == 0 {
            return Vec::new();
        }
        let end = from.max(to - 1).min(self.len.saturating_sub(1));
        let first = self.line_at(from.min(self.len));
        let last = self.line_at(end);
        (first..=last)
            .map(|i| (i as u32 + 1, self.lines[i]))
            .collect()
    }
}
fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Change {
    from_a: usize,
    to_a: usize,
    from_b: usize,
    to_b: usize,
}

/// lineDiff.ts: each line with its newline is one symbol; the result maps
/// back to UTF-16 offsets.
fn line_changes(old: &Doc, new: &Doc) -> Vec<Change> {
    fn tokens(source: &str) -> Vec<&str> {
        source.split_inclusive('\n').collect()
    }
    fn offsets(tokens: &[&str]) -> Vec<usize> {
        let mut out = Vec::with_capacity(tokens.len() + 1);
        let mut at = 0;
        out.push(0);
        for token in tokens {
            at += utf16_len(token);
            out.push(at);
        }
        out
    }
    let (a, b) = (tokens(old.source), tokens(new.source));
    let (oa, ob) = (offsets(&a), offsets(&b));
    let deadline = Instant::now() + LINE_PASS_TIMEOUT;
    let ops = capture_diff_deadline(
        Algorithm::Myers,
        &a,
        0..a.len(),
        &b,
        0..b.len(),
        Some(deadline),
    );
    let mut changes: Vec<Change> = Vec::new();
    for op in ops {
        let (old_range, new_range) = match op {
            DiffOp::Equal { .. } => continue,
            DiffOp::Delete {
                old_index,
                old_len,
                new_index,
            } => (old_index..old_index + old_len, new_index..new_index),
            DiffOp::Insert {
                old_index,
                new_index,
                new_len,
            } => (old_index..old_index, new_index..new_index + new_len),
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => (
                old_index..old_index + old_len,
                new_index..new_index + new_len,
            ),
        };
        let change = Change {
            from_a: oa[old_range.start],
            to_a: oa[old_range.end],
            from_b: ob[new_range.start],
            to_b: ob[new_range.end],
        };
        match changes.last_mut() {
            Some(last) if last.to_a == change.from_a && last.to_b == change.from_b => {
                last.to_a = change.to_a;
                last.to_b = change.to_b;
            }
            _ => changes.push(change),
        }
    }
    changes
}

/// `presentableDiff`'s final `mergeAdjacent(changes, 3)`.
fn merge_adjacent(changes: &mut Vec<Change>, min_gap: usize) {
    let mut i = 1;
    while i < changes.len() {
        let (prev, cur) = (changes[i - 1], changes[i]);
        if prev.to_a + min_gap > cur.from_a && prev.to_b + min_gap > cur.from_b {
            changes[i - 1] = Change {
                from_a: prev.from_a,
                to_a: cur.to_a,
                from_b: prev.from_b,
                to_b: cur.to_b,
            };
            changes.remove(i);
        } else {
            i += 1;
        }
    }
}

/// `toChunks`: changes widened to whole lines, merging those that touch.
fn chunks(old: &Doc, new: &Doc) -> Vec<Change> {
    let mut changes = line_changes(old, new);
    merge_adjacent(&mut changes, 3);
    let from_line = |fa: usize, fb: usize| {
        let (la, lb) = (old.line_at(fa), new.line_at(fb));
        if old.line_to(la) == fa && new.line_to(lb) == fb && fa < old.len && fb < new.len {
            (fa + 1, fb + 1)
        } else {
            (old.starts[la], new.starts[lb])
        }
    };
    let to_line = |ta: usize, tb: usize| {
        let (la, lb) = (old.line_at(ta), new.line_at(tb));
        if old.starts[la] == ta && new.starts[lb] == tb {
            (ta, tb)
        } else {
            (old.line_to(la) + 1, new.line_to(lb) + 1)
        }
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < changes.len() {
        let change = changes[i];
        let (from_a, from_b) = from_line(change.from_a, change.from_b);
        let (mut to_a, mut to_b) = to_line(change.to_a, change.to_b);
        while i + 1 < changes.len() {
            let next = changes[i + 1];
            let (next_a, next_b) = from_line(next.from_a, next.from_b);
            if next_a > to_a + 1 && next_b > to_b + 1 {
                break;
            }
            (to_a, to_b) = to_line(next.to_a, next.to_b);
            i += 1;
        }
        out.push(Change {
            from_a,
            to_a: from_a.max(to_a),
            from_b,
            to_b: from_b.max(to_b),
        });
        i += 1;
    }
    out
}

/// unifiedLinesFromTexts.
fn unified_lines(original: &str, current: &str) -> Vec<Line> {
    let old = Doc::new(original);
    let new = Doc::new(current);
    let context = |from_b: usize, to_b: usize, from_a: usize| -> Vec<Line> {
        let inserted = new.lines_in_range(from_b, to_b);
        if inserted.is_empty() {
            return Vec::new();
        }
        let deleted = old.lines_in_range(from_a, from_a + (to_b - from_b));
        inserted
            .iter()
            .enumerate()
            .map(|(i, (number, text))| Line {
                kind: LineKind::Context,
                text: (*text).to_owned(),
                old_number: Some(deleted.get(i).map_or(*number, |d| d.0)),
                new_number: Some(*number),
                chunk: None,
            })
            .collect()
    };
    if original == current {
        return context(0, new.len, 0);
    }
    let chunks = chunks(&old, &new);
    if chunks.is_empty() {
        return context(0, new.len, 0);
    }
    let mut lines = Vec::new();
    let (mut old_pos, mut new_pos) = (0, 0);
    for (index, chunk) in chunks.iter().enumerate() {
        if new_pos < chunk.from_b {
            lines.extend(context(new_pos, chunk.from_b, old_pos));
        }
        for (number, text) in old.lines_in_range(chunk.from_a, chunk.to_a) {
            lines.push(Line {
                kind: LineKind::Del,
                text: text.to_owned(),
                old_number: Some(number),
                new_number: None,
                chunk: Some(index),
            });
        }
        for (number, text) in new.lines_in_range(chunk.from_b, chunk.to_b) {
            lines.push(Line {
                kind: LineKind::Add,
                text: text.to_owned(),
                old_number: None,
                new_number: Some(number),
                chunk: Some(index),
            });
        }
        old_pos = chunk.to_a;
        new_pos = chunk.to_b;
    }
    if new_pos < new.len {
        lines.extend(context(new_pos, new.len, old_pos));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    fn changed(file: &UnifiedFile) -> Vec<(LineKind, &str, Option<u32>, Option<u32>)> {
        file.lines
            .iter()
            .filter(|l| l.kind != LineKind::Context)
            .map(|l| (l.kind, l.text.as_str(), l.old_number, l.new_number))
            .collect()
    }
    fn context(from: u32, to: u32) -> Vec<Line> {
        (from..=to)
            .map(|n| Line {
                kind: LineKind::Context,
                text: format!("c{n}"),
                old_number: Some(n),
                new_number: Some(n),
                chunk: None,
            })
            .collect()
    }

    #[test]
    fn replacement_is_a_delete_then_an_add() {
        let diff = build_unified_file("alpha\nbeta\ngamma\n", "alpha\nBETA\ngamma\n", 3);
        assert_eq!((diff.additions, diff.deletions), (1, 1));
        assert_eq!(
            changed(&diff),
            [
                (LineKind::Del, "beta", Some(2), None),
                (LineKind::Add, "BETA", None, Some(2))
            ]
        );
    }
    #[test]
    fn new_deleted_and_identical_files() {
        let added = build_unified_file("", "one\ntwo\n", 3);
        assert!(added.additions > 0 && added.deletions == 0);
        assert!(added.lines.iter().all(|l| l.kind == LineKind::Add));
        let deleted = build_unified_file("one\ntwo\n", "", 3);
        assert!(deleted.deletions > 0 && deleted.additions == 0);
        assert!(deleted.lines.iter().all(|l| l.kind == LineKind::Del));
        let same = build_unified_file("same\nfile\n", "same\nfile\n", 3);
        assert_eq!((same.additions, same.deletions), (0, 0));
        assert!(same.lines.iter().all(|l| l.kind == LineKind::Context));
    }
    #[test]
    fn unmodified_runs_fold_outside_the_context() {
        let original = (1..=20)
            .map(|i| format!("line-{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let current = original.replace("line-10", "LINE-10");
        let diff = build_unified_file(&original, &current, 3);
        let folds: Vec<_> = diff
            .blocks
            .iter()
            .filter(|b| matches!(b, Block::Fold { .. }))
            .collect();
        assert_eq!(folds.len(), 2);
        assert_eq!(folds[0].lines()[0].text, "line-1");
        assert_eq!(folds[0].lines().last().unwrap().text, "line-6");
        assert_eq!(folds[1].lines()[0].text, "line-14");
        let tiny = build_unified_file("a\nb\nc\n", "a\nB\nc\n", 3);
        assert!(tiny.blocks.iter().all(|b| matches!(b, Block::Hunk { .. })));
    }
    #[test]
    fn folding_keeps_context_around_changes() {
        let mut lines = context(1, 8);
        lines.push(Line {
            kind: LineKind::Del,
            text: "old".into(),
            old_number: Some(9),
            new_number: None,
            chunk: Some(0),
        });
        lines.push(Line {
            kind: LineKind::Add,
            text: "new".into(),
            old_number: None,
            new_number: Some(9),
            chunk: Some(0),
        });
        lines.extend(context(10, 16));
        let blocks = fold_unified_lines(&lines, 2);
        let kinds: Vec<_> = blocks
            .iter()
            .map(|b| matches!(b, Block::Hunk { .. }))
            .collect();
        assert_eq!(kinds, [false, true, false]);
        let texts: Vec<_> = blocks[1].lines().iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["c7", "c8", "old", "new", "c10", "c11"]);
        assert!(matches!(blocks[1], Block::Hunk { chunk: Some(0), .. }));
        assert_eq!(fold_unified_lines(&lines, usize::MAX).len(), 1);
    }
    #[test]
    fn missing_final_newline_shows_as_a_change() {
        let diff = build_unified_file("a\nb", "a\nb\n", 3);
        assert_eq!(
            changed(&diff),
            [
                (LineKind::Del, "b", Some(2), None),
                (LineKind::Add, "b", None, Some(2))
            ]
        );
    }
    #[test]
    fn nearby_short_lines_merge_into_one_chunk() {
        // `}` is shorter than CodeMirror's 3-unit gap, so the two edits
        // around it read as one hunk.
        let diff = build_unified_file("a\n}\nb\n", "A\n}\nB\n", 0);
        assert!(diff
            .lines
            .iter()
            .all(|l| l.chunk == Some(0) || l.kind == LineKind::Context));
        assert_eq!(diff.deletions, 3);
        let apart = build_unified_file("a\nkeep\nb\n", "A\nkeep\nB\n", 0);
        assert_eq!(apart.deletions, 2);
        assert!(apart.lines.iter().any(|l| l.chunk == Some(1)));
    }
    #[test]
    fn staging_one_chunk_leaves_the_others() {
        let original = "one\ntwo\nthree\nfour\nfive\nsix\n";
        let current = "ONE\ntwo\nthree\nfour\nfive\nSIX\n";
        assert_eq!(
            stage_chunk(original, current, 0).as_deref(),
            Some("ONE\ntwo\nthree\nfour\nfive\nsix\n")
        );
        assert_eq!(
            stage_chunk(original, current, 1).as_deref(),
            Some("one\ntwo\nthree\nfour\nfive\nSIX\n")
        );
        assert_eq!(stage_chunk(original, current, 2), None);
        // Insertions, deletions and a new final line without a newline.
        assert_eq!(
            stage_chunk("a\nc\n", "a\nb\nc\n", 0).as_deref(),
            Some("a\nb\nc\n")
        );
        assert_eq!(
            stage_chunk("a\nb\nc\n", "a\nc\n", 0).as_deref(),
            Some("a\nc\n")
        );
        assert_eq!(stage_chunk("a\n", "a\nz", 0).as_deref(), Some("a\nz"));
        assert_eq!(stage_chunk("", "x\ny\n", 0).as_deref(), Some("x\ny\n"));
        assert_eq!(
            stage_chunk("é\nb\n", "é\nB\n", 0).as_deref(),
            Some("é\nB\n")
        );
    }
    #[test]
    fn comments_quote_the_line() {
        let line = Line {
            kind: LineKind::Del,
            text: "let x = 1;".into(),
            old_number: Some(4),
            new_number: None,
            chunk: Some(0),
        };
        assert_eq!(comment_location("src/a`b.rs", &line), "src/a`b.rs:4");
        assert_eq!(
            format_comment("src/a`b.rs", &line, "  why?\r\n "),
            "Diff comment on `src/a\\`b.rs:4` (deleted line):\n\n> -let x = 1;\n\nwhy?"
        );
        assert_eq!(format_comment("a", &line, "  "), "");
    }
    #[test]
    fn comments_format_multiline_ranges_and_deleted_ranges() {
        let added_range = vec![
            Line {
                kind: LineKind::Add,
                text: "let x = 1;".into(),
                old_number: None,
                new_number: Some(10),
                chunk: Some(0),
            },
            Line {
                kind: LineKind::Add,
                text: "let y = 2;".into(),
                old_number: None,
                new_number: Some(11),
                chunk: Some(0),
            },
        ];
        assert_eq!(
            comment_range_location("src/lib.rs", &added_range),
            "src/lib.rs:10-11"
        );
        assert_eq!(
            format_range_comment("src/lib.rs", &added_range, "Combine these.", false),
            "Diff comment on `src/lib.rs:10-11`:\n\n> +let x = 1;\n> +let y = 2;\n\nCombine these."
        );

        let deleted_range = vec![
            Line {
                kind: LineKind::Del,
                text: "old_a();".into(),
                old_number: Some(4),
                new_number: None,
                chunk: Some(0),
            },
            Line {
                kind: LineKind::Del,
                text: "old_b();".into(),
                old_number: Some(5),
                new_number: None,
                chunk: Some(0),
            },
        ];
        assert_eq!(
            comment_range_location("src/lib.rs", &deleted_range),
            "src/lib.rs:4-5"
        );
        assert_eq!(
            format_range_comment("src/lib.rs", &deleted_range, "Keep these.", false),
            "Diff comment on `src/lib.rs:4-5` (deleted lines):\n\n> -old_a();\n> -old_b();\n\nKeep these."
        );
        assert_eq!(format_range_comment("src/lib.rs", &[], "Empty", false), "");
        assert_eq!(
            format_range_comment("src/lib.rs", &deleted_range, "Keep these.", true),
            format!(
                "Diff comment on `src/lib.rs:4-5` (deleted lines){OUTDATED}:\n\n> -old_a();\n> -old_b();\n\nKeep these."
            )
        );
    }
    #[test]
    fn comment_batch_groups_by_file_in_deterministic_order() {
        let a_lines_1 = vec![
            Line {
                kind: LineKind::Add,
                text: "let x = 1;".into(),
                old_number: None,
                new_number: Some(10),
                chunk: Some(0),
            },
            Line {
                kind: LineKind::Add,
                text: "let y = 2;".into(),
                old_number: None,
                new_number: Some(11),
                chunk: Some(0),
            },
        ];
        let a_lines_2 = vec![Line {
            kind: LineKind::Del,
            text: "old_call();".into(),
            old_number: Some(25),
            new_number: None,
            chunk: Some(1),
        }];
        let b_lines = vec![Line {
            kind: LineKind::Context,
            text: "return ok;".into(),
            old_number: Some(4),
            new_number: Some(4),
            chunk: None,
        }];
        let batch = format_comment_batch(&[
            DiffComment {
                path: "src/a.rs",
                lines: &a_lines_1,
                body: "Combine bindings.",
                outdated: false,
            },
            DiffComment {
                path: "src/b.rs",
                lines: &b_lines,
                body: "Handle error case.",
                outdated: false,
            },
            DiffComment {
                path: "src/a.rs",
                lines: &a_lines_2,
                body: "  Why removed?\r\n",
                outdated: false,
            },
            DiffComment {
                path: "src/ignored.rs",
                lines: &b_lines,
                body: "   ",
                outdated: false,
            },
        ]);
        let expected = "\
Diff review comments (3 annotations across 2 files):

### `src/a.rs`

- `src/a.rs:10-11`:
> +let x = 1;
> +let y = 2;

Combine bindings.

- `src/a.rs:25` (deleted line):
> -old_call();

Why removed?

### `src/b.rs`

- `src/b.rs:4`:
>  return ok;

Handle error case.";
        assert_eq!(batch, expected);
        assert_eq!(format_comment_batch(&[]), "");
        let outdated = format_comment_batch(&[DiffComment {
            path: "src/b.rs",
            lines: &b_lines,
            body: "Handle error case.",
            outdated: true,
        }]);
        assert!(
            outdated.contains(&format!(
                "- `src/b.rs:4`{OUTDATED}:\n>  return ok;\n\nHandle"
            )),
            "{outdated}"
        );
    }
    #[test]
    fn columns_count_tabs_and_wide_characters() {
        assert_eq!(visual_columns("ab\tc"), 5);
        assert_eq!(visual_columns("漢字"), 4);
        assert_eq!(visual_columns("e\u{301}"), 1);
    }
    #[test]
    fn large_files_diff_quickly_with_local_chunks() {
        let original: String = (0..50_000).map(|i| format!("line {i}\n")).collect();
        let mut current_lines: Vec<String> = (0..50_000).map(|i| format!("line {i}")).collect();
        for i in (0..50_000).step_by(5_000) {
            current_lines[i] = format!("edited {i}");
        }
        let current = current_lines.join("\n") + "\n";
        let start = Instant::now();
        let diff = build_unified_file(&original, &current, 3);
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "{:?}",
            start.elapsed()
        );
        assert_eq!((diff.additions, diff.deletions), (10, 10));
        assert_eq!(
            diff.blocks
                .iter()
                .filter(|b| matches!(b, Block::Hunk { .. }))
                .count(),
            10
        );
    }
}
