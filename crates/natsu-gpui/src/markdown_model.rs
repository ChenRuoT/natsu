//! Native Markdown model for AgentMarkdown's Streamdown elements.
use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::{borrow::Cow, iter::Peekable, ops::Range, sync::Arc};

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct InlineStyle {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strikethrough: bool,
    pub link: Option<String>,
    pub file: Option<Arc<crate::file_editor::FileLink>>,
    pub task: Option<TaskMarker>,
    pub math: bool,
    pub display_math: bool,
    pub search: Option<bool>,
}
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TaskMarker {
    pub checked: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct InlineRun {
    pub text: String,
    pub style: InlineStyle,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum TableAlign {
    Left,
    Center,
    Right,
}
#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::enum_variant_names)] // Markdown terms: code block and block quote.
pub(crate) enum Block {
    Paragraph {
        runs: Vec<InlineRun>,
    },
    Heading {
        level: u8,
        runs: Vec<InlineRun>,
    },
    CodeBlock {
        language: Option<String>,
        code: String,
    },
    List {
        ordered_start: Option<u64>,
        items: Vec<Vec<Block>>,
    },
    BlockQuote {
        children: Vec<Block>,
    },
    Table {
        header: Vec<Vec<InlineRun>>,
        rows: Vec<Vec<Vec<InlineRun>>>,
        align: Vec<TableAlign>,
    },
    Rule,
    Math {
        tex: String,
    },
    /// `![caption](visual:id)` on its own line: a published visual placed
    /// in the prose.
    Visual {
        id: String,
        caption: String,
    },
}
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TopBlock {
    range: Range<usize>,
    pub block: Block,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct BlockTree {
    pub blocks: Vec<Arc<TopBlock>>,
}
#[derive(Default)]
pub(crate) struct MarkdownParser {
    source: String,
    tree: BlockTree,
    mender: IncrementalMender,
    full_display: Option<DisplayCache>,
    display_dirty: bool,
    full_only: bool,
    #[cfg(test)]
    parsed_bytes: usize,
    #[cfg(test)]
    display_parsed_bytes: usize,
}
impl MarkdownParser {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn set_text(&mut self, text: &str) {
        if self.source == text {
            return;
        }
        let append = text.starts_with(&self.source);
        self.display_dirty = true;
        if !append {
            self.mender.reset();
            self.full_display = None;
        }
        // Reference definitions can change links anywhere in the document.
        // Check the new bytes (including a split `]:`) and use a full parse
        // for that uncommon case, including definitions inside containers.
        self.full_only = if append {
            self.full_only
                || text.as_bytes()[self.source.len().saturating_sub(1)..]
                    .windows(2)
                    .any(|pair| pair == b"]:")
        } else {
            text.contains("]:")
        };
        let mut boundary = 0;
        if append && !self.full_only && self.tree.blocks.len() > 2 {
            // Keep two trailing blocks reparsable: an append can turn a
            // paragraph into a table/heading or merge it into a loose list.
            let n = self.tree.blocks.len();
            boundary = self.tree.blocks[n - 2].range.start;
            let previous = self.tree.blocks[n - 3].range.start;
            let between = &text[previous..boundary];
            if matches!(
                self.tree.blocks[n - 3].block,
                Block::List { .. } | Block::BlockQuote { .. }
            ) && between[between.trim_end().len()..].matches('\n').count() < 2
            {
                boundary = previous;
            }
            boundary = text[..boundary].rfind('\n').map_or(0, |at| at + 1);
        }
        self.source
            .truncate(if append { self.source.len() } else { 0 });
        self.source.push_str(&text[self.source.len()..]);
        #[cfg(test)]
        {
            self.parsed_bytes += text.len() - boundary;
        }
        self.tree.blocks.retain(|block| block.range.end <= boundary);
        self.tree
            .blocks
            .extend(parse_at(&text[boundary..], boundary, false).blocks);
    }
    pub fn tree(&self) -> &BlockTree {
        &self.tree
    }
    pub fn display_tree(&mut self) -> BlockTree {
        if !self.display_dirty {
            return self
                .full_display
                .as_ref()
                .map_or_else(|| self.tree.clone(), |display| display.tree.clone());
        }
        self.display_dirty = false;
        let (repaired, divergence) = self.mender.update(&self.source);
        let display = self.full_display.get_or_insert_with(DisplayCache::default);
        let (kept, _parsed) = display.set_text(repaired, divergence, self.full_only);
        #[cfg(test)]
        {
            self.display_parsed_bytes += _parsed;
        }
        // Unrepaired blocks at or after the reparsed tail boundary share
        // canonical storage, including once a closing marker arrives, while
        // settled prefix blocks retain their existing `Arc<TopBlock>` identity.
        for (display, canonical) in display
            .tree
            .blocks
            .iter_mut()
            .skip(kept)
            .zip(self.tree.blocks.iter().skip(kept))
        {
            if !Arc::ptr_eq(display, canonical) && display == canonical {
                *display = canonical.clone();
            }
        }
        display.tree.clone()
    }
    pub fn finish_display(&mut self) {
        self.full_display = None;
        self.mender.reset();
        self.display_dirty = true;
    }
}

/// Stateful incremental mender that mirrors `mend_stream`'s line-level state
/// machine while finalizing completed blank-line-delimited prose blocks and
/// fence lines so each flush only repairs the active tail.
#[derive(Default)]
struct IncrementalMender {
    finalized_source: usize,
    scanned_source: usize,
    finalized_out_len: usize,
    finalized_fence: Option<(u8, usize)>,
    repaired: String,
    #[cfg(test)]
    mended_bytes: usize,
}
impl IncrementalMender {
    fn reset(&mut self) {
        self.finalized_source = 0;
        self.scanned_source = 0;
        self.finalized_out_len = 0;
        self.finalized_fence = None;
        self.repaired.clear();
    }
    fn update(&mut self, source: &str) -> (&str, usize) {
        let divergence = self.finalized_out_len;
        self.repaired.truncate(self.finalized_out_len);
        while let Some(rel_nl) = source[self.scanned_source..].find('\n') {
            let line_start = self.scanned_source;
            let line_end = line_start + rel_nl + 1;
            let line = &source[line_start..line_end];
            self.scanned_source = line_end;
            let fence_line = parse_fence_line(line);
            if let Some((opened, count)) = self.finalized_fence {
                self.repaired.push_str(line);
                #[cfg(test)]
                {
                    self.mended_bytes += line.len();
                }
                if let Some((marker, width, rest)) = fence_line
                    && marker == opened
                    && width >= count
                    && rest.trim().is_empty()
                {
                    self.finalized_fence = None;
                }
                self.finalized_source = line_end;
                self.finalized_out_len = self.repaired.len();
            } else if let Some((marker, width, _)) = fence_line {
                let prose = &source[self.finalized_source..line_start];
                if !prose.is_empty() {
                    #[cfg(test)]
                    {
                        self.mended_bytes += prose.len();
                    }
                    self.repaired.push_str(&mend_prose(prose));
                }
                self.repaired.push_str(line);
                #[cfg(test)]
                {
                    self.mended_bytes += line.len();
                }
                self.finalized_fence = Some((marker, width));
                self.finalized_source = line_end;
                self.finalized_out_len = self.repaired.len();
            } else if line.trim().is_empty() {
                let prose = &source[self.finalized_source..line_end];
                #[cfg(test)]
                {
                    self.mended_bytes += prose.len();
                }
                self.repaired.push_str(&mend_prose(prose));
                self.finalized_source = line_end;
                self.finalized_out_len = self.repaired.len();
            }
        }
        let tail = &source[self.finalized_source..];
        if !tail.is_empty() {
            #[cfg(test)]
            {
                self.mended_bytes += tail.len();
            }
            mend_tail_into(tail, self.finalized_fence, &mut self.repaired);
        }
        (&self.repaired, divergence)
    }
}

/// Synthetic closing markers may change at the tail of a display repair.
/// Keep the prefix before that edit and preserve whole-source fence context.
#[derive(Default)]
struct DisplayCache {
    tree: BlockTree,
}
impl DisplayCache {
    fn set_text(&mut self, text: &str, common: usize, full_only: bool) -> (usize, usize) {
        let prefix = self
            .tree
            .blocks
            .partition_point(|block| block.range.end <= common);
        let boundary = if full_only || prefix < 3 {
            0
        } else {
            let at = self.tree.blocks[prefix - 3].range.start;
            text[..at].rfind('\n').map_or(0, |at| at + 1)
        };
        self.tree.blocks.retain(|block| block.range.end <= boundary);
        let kept = self.tree.blocks.len();
        let parsed = text.len() - boundary;
        self.tree
            .blocks
            .extend(parse_at(&text[boundary..], boundary, false).blocks);
        (kept, parsed)
    }
}

fn parse_fence_line(line: &str) -> Option<(u8, usize, &str)> {
    let trimmed = line.trim_start_matches(' ');
    let indent = line.len() - trimmed.len();
    let marker = trimmed.as_bytes().first().copied().unwrap_or(0);
    let width = trimmed.bytes().take_while(|b| *b == marker).count();
    if indent <= 3 && matches!(marker, b'`' | b'~') && width >= 3 {
        Some((marker, width, &trimmed[width..]))
    } else {
        None
    }
}

fn mend_tail_into(source: &str, mut fence: Option<(u8, usize)>, out: &mut String) {
    let mut prose = String::new();
    for line in source.split_inclusive('\n') {
        let fence_line = parse_fence_line(line);
        if let Some((opened, count)) = fence {
            out.push_str(line);
            if let Some((marker, width, rest)) = fence_line
                && marker == opened
                && width >= count
                && rest.trim().is_empty()
            {
                fence = None;
            }
        } else if let Some((marker, width, _)) = fence_line {
            if !prose.is_empty() {
                out.push_str(&mend_prose(&prose));
                prose.clear();
            }
            out.push_str(line);
            fence = Some((marker, width));
        } else {
            prose.push_str(line);
            if line.trim().is_empty() {
                out.push_str(&mend_prose(&prose));
                prose.clear();
            }
        }
    }
    if !prose.is_empty() {
        out.push_str(&mend_prose(&prose));
    }
}

// streamingMarkdown.ts / remend: repair prose blocks while leaving literal
// fences untouched. Repairs affect only the display tree, never stored text.
#[cfg(test)]
fn mend_stream(source: &str) -> String {
    let mut out = String::with_capacity(source.len() + 32);
    mend_tail_into(source, None, &mut out);
    out
}
fn mend_prose(source: &str) -> String {
    let mut text = source.to_owned();
    let mut stack: Vec<String> = Vec::new();
    let (_, math) = math_spans(source, Options::ENABLE_TABLES);
    let mut math = math.into_iter().peekable();
    let mut brackets = Vec::new();
    let mut code = None;
    let mut at = 0;
    while at < text.len() {
        while math.peek().is_some_and(|(r, ..)| r.end <= at) {
            math.next();
        }
        if let Some((r, ..)) = math.peek()
            && r.start == at
        {
            at = r.end;
            continue;
        }
        let byte = text.as_bytes()[at];
        if byte == b'\\' {
            at += 1;
            if at < text.len() {
                at += text[at..].chars().next().unwrap().len_utf8();
            }
            continue;
        }
        if byte == b'`' {
            let n = text[at..].bytes().take_while(|b| *b == b'`').count();
            match code {
                Some(width) if width == n => code = None,
                None => code = Some(n),
                _ => {}
            }
            at += n;
            continue;
        }
        if code.is_some() {
            at += text[at..].chars().next().unwrap().len_utf8();
            continue;
        }
        if byte == b'<'
            && !text[at..].contains('>')
            && text[at + 1..]
                .trim_start_matches('/')
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
        {
            text.truncate(at);
            break;
        }
        if byte == b'[' {
            brackets.push(at);
        }
        if byte == b']'
            && let Some(open) = brackets.pop()
            && text.as_bytes().get(at + 1) == Some(&b'(')
        {
            let mut depth = 1;
            let mut end = at + 2;
            while end < text.len() {
                match text.as_bytes()[end] {
                    b'\\' => {
                        end = (end + 2).min(text.len());
                        continue;
                    }
                    b'(' => depth += 1,
                    b')' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                end += 1;
            }
            if depth != 0 {
                if open > 0 && text.as_bytes()[open - 1] == b'!' {
                    text.truncate(open - 1);
                } else {
                    text.truncate(at + 2);
                    text.push_str("streamdown:incomplete-link)");
                }
                break;
            }
            at = end + 1;
            continue;
        }
        if let Some(end) = parse_codex_citation_at(&text, at).map(|(end, _)| end) {
            at = end;
            continue;
        }
        if matches!(byte, b'*' | b'_' | b'~') {
            let n = text[at..].bytes().take_while(|b| *b == byte).count();
            let previous = text[..at].chars().next_back();
            let next = text[at + n..].chars().next();
            let line_start = text[..at]
                .rsplit('\n')
                .next()
                .unwrap_or("")
                .trim()
                .is_empty();
            let line_rest = text[at..].split('\n').next().unwrap_or("");
            let rule = n >= 3
                && line_start
                && line_rest
                    .chars()
                    .all(|c| c == byte as char || c.is_whitespace());
            let list = line_start && n == 1 && byte == b'*' && next.is_none_or(char::is_whitespace);
            let intraword = byte == b'_'
                && previous.is_some_and(char::is_alphanumeric)
                && next.is_some_and(char::is_alphanumeric);
            if !rule && !list && !intraword && (byte != b'~' || n == 2) && n <= 3 {
                let delimiter = text[at..at + n].to_owned();
                if previous.is_some_and(|c| !c.is_whitespace()) && stack.last() == Some(&delimiter)
                {
                    stack.pop();
                } else if next.is_some_and(|c| !c.is_whitespace()) {
                    stack.push(delimiter);
                }
            }
            at += n;
        } else {
            at += text[at..].chars().next().unwrap().len_utf8();
        }
    }
    if code.is_none()
        && let Some(open) = brackets.last().copied()
    {
        if open > 0 && text.as_bytes()[open - 1] == b'!' {
            text.truncate(open - 1);
        } else if !text[open + 1..].trim().is_empty() {
            text.push_str("](streamdown:incomplete-link)");
        }
    }
    let whitespace = text.len() - text.trim_end().len();
    let tail = text.split_off(text.len() - whitespace);
    if let Some(width) = code {
        text.push_str(&"`".repeat(width));
    }
    for delimiter in stack.into_iter().rev() {
        text.push_str(&delimiter);
    }
    text.push_str(&tail);
    let last = text.trim_end().rsplit('\n').next().unwrap_or("");
    if matches!(last.trim(), "-" | "--" | "=" | "==") && text.trim_end().contains('\n') {
        let at = text.trim_end().len();
        text.insert(at, '\u{200b}');
    }
    text
}
type Events<'a> = Peekable<std::vec::IntoIter<Event<'a>>>;
pub(crate) fn parse_full(text: &str) -> BlockTree {
    parse_with_breaks(text, false)
}

/// Notes preserve prose line breaks, matching AgentMarkdown's hardBreaks flag.
pub(crate) fn parse_full_hard_breaks(text: &str) -> BlockTree {
    parse_with_breaks(text, true)
}

fn parse_with_breaks(text: &str, hard_breaks: bool) -> BlockTree {
    parse_at(text, 0, hard_breaks)
}

// Preserve byte offsets for streaming. Protect formulas before CommonMark
// consumes their backslashes, pipes, emphasis and other TeX punctuation.
type MathSpan = (Range<usize>, usize, bool);
fn math_spans(source: &str, options: Options) -> (Cow<'_, str>, Vec<MathSpan>) {
    if !source.contains('$') && !source.contains(r"\(") && !source.contains(r"\[") {
        return (Cow::Borrowed(source), vec![]);
    }
    let mut protected = Parser::new_ext(source, options)
        .into_offset_iter()
        .filter_map(|(e, r)| {
            matches!(
                e,
                Event::Code(_)
                    | Event::Html(_)
                    | Event::InlineHtml(_)
                    | Event::Start(Tag::CodeBlock(_) | Tag::Link { .. } | Tag::Image { .. })
            )
            .then_some(r)
        })
        .peekable();
    let mut spans = Vec::new();
    let bytes = source.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while protected.peek().is_some_and(|r| r.end <= i) {
            protected.next();
        }
        let limit = protected.peek().map_or(bytes.len(), |r| r.start);
        if i >= limit {
            i = protected.next().unwrap().end;
            continue;
        }
        let (close, display): (&[u8], _) = match &bytes[i..limit] {
            [b'\\', b'(', ..] => (b"\\)", false),
            [b'\\', b'[', ..] => (b"\\]", true),
            [b'\\', b'\\' | b'$', ..] => {
                i += 2;
                continue;
            }
            [b'$', b'$', ..] => (b"$$", true),
            [b'$', next, ..] if !next.is_ascii_whitespace() => (b"$", false),
            _ => {
                i += 1;
                continue;
            }
        };
        let n = close.len();
        let start = i + n;
        let mut j = start;
        while j < limit {
            let rest = &bytes[j..limit];
            if rest.starts_with(close)
                || rest.starts_with(b"\n\n")
                || rest.starts_with(b"\r\n\r\n")
                || (bytes[i] == b'\\' && rest.starts_with(&bytes[i..start]))
                || (!display && rest[0] == b'\n')
            {
                break;
            }
            j += if rest[0] == b'\\' && rest.len() > 1 && rest[1].is_ascii() {
                2
            } else {
                1
            };
        }
        let end = j + n;
        if j > start
            && end <= limit
            && &bytes[j..end] == close
            && !(close == b"$"
                && (bytes[j - 1].is_ascii_whitespace()
                    || bytes.get(end).is_some_and(u8::is_ascii_digit)
                    || bytes.get(end) == Some(&b'$')))
        {
            spans.push((i..end, n, display));
            i = end;
        } else {
            // Keep the opening backslash visible while streaming.
            if bytes[i] == b'\\' {
                spans.push((i..start, 0, false));
            }
            i = start;
        }
    }
    if spans.is_empty() {
        return (Cow::Borrowed(source), spans);
    }
    let mut masked = source.as_bytes().to_vec();
    for (range, ..) in &spans {
        masked[range.clone()].fill(0x1d);
    }
    (Cow::Owned(String::from_utf8(masked).unwrap()), spans)
}

const CODEX_CITATION_PREFIX: &str = ":codex-file-citation{";
const CITATION_START: char = '\x1e';
const CITATION_END: char = '\x1f';

struct CodexCitation {
    raw: String,
    label: String,
    path: String,
}

fn is_supported_citation_path(path: &str) -> bool {
    if path.trim().is_empty()
        || path.contains(['\0', '\r', '\n'])
        || path.starts_with(['#', '?'])
        || path.contains("://")
    {
        return false;
    }
    let bytes = path.as_bytes();
    let is_windows_drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\');
    if !is_windows_drive {
        let lower = path.to_ascii_lowercase();
        if [
            "mailto:",
            "javascript:",
            "data:",
            "blob:",
            "vbscript:",
            "file:",
        ]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
        {
            return false;
        }
    }
    true
}

fn parse_quoted_value(input: &str, start: usize) -> Option<(usize, String)> {
    if input.as_bytes().get(start) != Some(&b'"') {
        return None;
    }
    let mut at = start + 1;
    let mut value = String::new();
    while at < input.len() {
        let byte = input.as_bytes()[at];
        match byte {
            b'"' => return Some((at + 1, value)),
            b'\\' => {
                let next = input.as_bytes().get(at + 1)?;
                match next {
                    b'"' | b'\\' => {
                        value.push(*next as char);
                        at += 2;
                    }
                    _ => {
                        value.push('\\');
                        at += 1;
                    }
                }
            }
            b'\r' | b'\n' | b'\0' => return None,
            _ => {
                let ch = input[at..].chars().next()?;
                value.push(ch);
                at += ch.len_utf8();
            }
        }
    }
    None
}

/// Parses a complete `:codex-file-citation{path="..." purpose="source|output"}`
/// starting at `start`. Returns `(end_offset, (path, label))` if valid.
fn parse_codex_citation_at(text: &str, start: usize) -> Option<(usize, (String, String))> {
    if !text[start..].starts_with(CODEX_CITATION_PREFIX) {
        return None;
    }
    let mut at = start + CODEX_CITATION_PREFIX.len();
    let mut path: Option<String> = None;
    let mut purpose: Option<String> = None;
    loop {
        while at < text.len() && matches!(text.as_bytes()[at], b' ' | b'\t') {
            at += 1;
        }
        if at >= text.len() {
            return None;
        }
        if text.as_bytes()[at] == b'}' {
            let end = at + 1;
            let path = path?;
            let purpose = purpose?;
            if !matches!(purpose.as_str(), "source" | "output")
                || !is_supported_citation_path(&path)
            {
                return None;
            }
            let label = path
                .rsplit(['/', '\\'])
                .find(|part| !part.is_empty())
                .unwrap_or(&path)
                .to_owned();
            return Some((end, (path, label)));
        }
        let key_start = at;
        while at < text.len() && text.as_bytes()[at].is_ascii_alphabetic() {
            at += 1;
        }
        let key = &text[key_start..at];
        if key.is_empty() || text.as_bytes().get(at) != Some(&b'=') {
            return None;
        }
        let (next, value) = parse_quoted_value(text, at + 1)?;
        match key {
            "path" if path.is_none() => path = Some(value),
            "purpose" if purpose.is_none() => purpose = Some(value),
            _ => return None,
        }
        at = next;
        match text.as_bytes().get(at) {
            Some(b' ' | b'\t' | b'}') => {}
            _ => return None,
        }
    }
}

fn mask_codex_citations(text: &str) -> (Cow<'_, str>, Vec<CodexCitation>) {
    if !text.contains(CODEX_CITATION_PREFIX) || text.contains([CITATION_START, CITATION_END]) {
        return (Cow::Borrowed(text), Vec::new());
    }
    let bytes = text.as_bytes();
    let mut out = String::new();
    let mut citations = Vec::new();
    let mut copied = 0;
    let mut at = 0;
    let mut line_start = true;
    let mut fence: Option<(u8, usize)> = None;
    let mut code_span: Option<usize> = None;

    while at < text.len() {
        let byte = bytes[at];
        if byte == b'\n' {
            line_start = true;
            at += 1;
            continue;
        }
        if line_start && code_span.is_none() {
            let mut probe = at;
            let mut spaces = 0;
            while probe < text.len() && bytes[probe] == b' ' && spaces < 3 {
                probe += 1;
                spaces += 1;
            }
            let marker = bytes.get(probe).copied();
            if let Some(m @ (b'`' | b'~')) = marker {
                let count = text[probe..].bytes().take_while(|b| *b == m).count();
                if count >= 3 {
                    let rest = text[probe + count..].split('\n').next().unwrap_or_default();
                    if let Some((open, open_len)) = fence {
                        if m == open && count >= open_len && rest.trim().is_empty() {
                            fence = None;
                        }
                    } else if m == b'~' || !rest.contains('`') {
                        fence = Some((m, count));
                    }
                    if let Some(nl) = text[at..].find('\n') {
                        at += nl + 1;
                        line_start = true;
                        continue;
                    }
                    break;
                }
            }
            line_start = false;
        }
        if fence.is_some() {
            if let Some(nl) = text[at..].find('\n') {
                at += nl + 1;
                line_start = true;
                continue;
            }
            break;
        }
        if byte == b'\\' && code_span.is_none() {
            at = (at + 2).min(text.len());
            continue;
        }
        if byte == b'`' {
            let count = text[at..].bytes().take_while(|b| *b == b'`').count();
            match code_span {
                Some(open) if open == count => code_span = None,
                None => code_span = Some(count),
                _ => {}
            }
            at += count;
            continue;
        }
        if code_span.is_none()
            && byte == b':'
            && let Some((end, (path, label))) = parse_codex_citation_at(text, at)
        {
            let raw = &text[at..end];
            let index = citations.len();
            let prefix = format!("{CITATION_START}CX{index:x}Z");
            if prefix.len() < raw.len() {
                if out.is_empty() {
                    out.reserve(text.len());
                }
                out.push_str(&text[copied..at]);
                out.push_str(&prefix);
                out.extend(std::iter::repeat_n('0', raw.len() - prefix.len() - 1));
                out.push(CITATION_END);
                citations.push(CodexCitation {
                    raw: raw.to_owned(),
                    label,
                    path,
                });
                copied = end;
                at = end;
                continue;
            }
        }
        at += text[at..].chars().next().map_or(1, char::len_utf8);
    }

    if citations.is_empty() {
        (Cow::Borrowed(text), citations)
    } else {
        out.push_str(&text[copied..]);
        (Cow::Owned(out), citations)
    }
}

fn find_citation_token(text: &str) -> Option<(Range<usize>, usize)> {
    let start = text.find(CITATION_START)?;
    let rest = &text[start + 1..];
    let end_rel = rest.find(CITATION_END)?;
    let body = &rest[..end_rel];
    let body = body.strip_prefix("CX")?;
    let (hex, pad) = body.split_once('Z')?;
    if !pad.bytes().all(|b| b == b'0') {
        return None;
    }
    let index = usize::from_str_radix(hex, 16).ok()?;
    Some((start..start + 1 + end_rel + 1, index))
}

fn restore_citations(text: &str, citations: &[CodexCitation]) -> String {
    if citations.is_empty() || !text.contains(CITATION_START) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((range, index)) = find_citation_token(rest) {
        out.push_str(&rest[..range.start]);
        if let Some(citation) = citations.get(index) {
            out.push_str(&citation.raw);
        } else {
            out.push_str(&rest[range.clone()]);
        }
        rest = &rest[range.end..];
    }
    out.push_str(rest);
    out
}

fn push_text_with_citations(
    out: &mut Vec<InlineRun>,
    text: &str,
    style: &InlineStyle,
    citations: &[CodexCitation],
) {
    if citations.is_empty() || !text.contains(CITATION_START) {
        out.push(InlineRun {
            text: text.to_owned(),
            style: style.clone(),
        });
        return;
    }
    let mut rest = text;
    while let Some((range, index)) = find_citation_token(rest) {
        if range.start > 0 {
            out.push(InlineRun {
                text: rest[..range.start].to_owned(),
                style: style.clone(),
            });
        }
        if let Some(citation) = citations.get(index) {
            let mut link_style = style.clone();
            link_style.link = Some(crate::file_editor::literal_file_url(&citation.path));
            out.push(InlineRun {
                text: citation.label.clone(),
                style: link_style,
            });
        } else {
            out.push(InlineRun {
                text: rest[range.clone()].to_owned(),
                style: style.clone(),
            });
        }
        rest = &rest[range.end..];
    }
    if !rest.is_empty() {
        out.push(InlineRun {
            text: rest.to_owned(),
            style: style.clone(),
        });
    }
}

fn parse_at(text: &str, base: usize, hard_breaks: bool) -> BlockTree {
    let (masked, citations) = mask_codex_citations(text);
    let source = masked.as_ref();
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_CJK_FRIENDLY_EMPHASIS;
    let (markdown, math) = math_spans(source, options);
    let mut math = math.into_iter().peekable();
    let parser = Parser::new_ext(&markdown, options);
    let mut tree = BlockTree::default();
    let mut pending = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (event, range) in parser.into_offset_iter() {
        if pending.is_empty() {
            start = range.start;
        }
        match &event {
            Event::Start(_) => depth += 1,
            Event::End(_) => depth = depth.saturating_sub(1),
            _ => {}
        }
        let event = match event {
            Event::SoftBreak if hard_breaks => Event::HardBreak,
            Event::Text(text) if text.contains('\x1d') && math.peek().is_some() => {
                let mut cursor = 0;
                while math.peek().is_some_and(|(r, ..)| r.end <= range.end) {
                    let (r, n, display) = math.next().unwrap();
                    if r.start < range.start {
                        continue;
                    }
                    // Pulldown may normalize escapes before a marker.
                    let Some(marker) = text[cursor..].find('\x1d') else {
                        break;
                    };
                    let pos = cursor + marker;
                    if !text.as_bytes()[pos..]
                        .get(..r.len())
                        .is_some_and(|bytes| bytes.iter().all(|b| *b == 0x1d))
                    {
                        break;
                    }
                    if pos > cursor {
                        pending.push(Event::Text(text[cursor..pos].to_owned().into()));
                    }
                    let body = &source[r.start + n..r.end - n];
                    pending.push(if n == 0 {
                        Event::Text(body.into())
                    } else if display {
                        Event::DisplayMath(body.into())
                    } else {
                        Event::InlineMath(body.into())
                    });
                    cursor = pos + r.len();
                }
                if cursor < text.len() {
                    pending.push(Event::Text(text[cursor..].to_owned().into()));
                }
                continue;
            }
            other => other,
        };
        pending.push(event);
        if depth == 0 {
            let mut events = std::mem::take(&mut pending).into_iter().peekable();
            tree.blocks.extend(
                blocks(&mut events, None, 0, &citations)
                    .into_iter()
                    .map(|block| {
                        Arc::new(TopBlock {
                            range: base + start..base + range.end,
                            block,
                        })
                    }),
            );
        }
    }
    tree
}
fn blocks(
    events: &mut Events<'_>,
    until: Option<TagEnd>,
    depth: usize,
    citations: &[CodexCitation],
) -> Vec<Block> {
    let mut out = Vec::new();
    while let Some(event) = events.next() {
        match event {
            Event::End(end) if until == Some(end) => break,
            Event::Start(tag) if depth < 32 => match tag {
                Tag::Paragraph => {
                    if let Some(visual) = placed_visual(events, citations) {
                        out.push(visual);
                        continue;
                    }
                    // pulldown-cmark wraps even a standalone display formula in a paragraph.
                    let starts_with_display = matches!(events.peek(), Some(Event::DisplayMath(_)));
                    let mut runs = inlines(events, TagEnd::Paragraph, citations);
                    if starts_with_display && runs.len() == 1 {
                        out.push(Block::Math {
                            tex: runs.remove(0).text,
                        });
                    } else {
                        out.push(Block::Paragraph { runs });
                    }
                }
                Tag::Heading { level, .. } => {
                    let number = match level {
                        HeadingLevel::H1 => 1,
                        HeadingLevel::H2 => 2,
                        HeadingLevel::H3 => 3,
                        HeadingLevel::H4 => 4,
                        HeadingLevel::H5 => 5,
                        HeadingLevel::H6 => 6,
                    };
                    out.push(Block::Heading {
                        level: number,
                        runs: inlines(events, TagEnd::Heading(level), citations),
                    });
                }
                Tag::CodeBlock(kind) => {
                    let language = match kind {
                        CodeBlockKind::Fenced(info) if !info.is_empty() => Some(info.into_string()),
                        _ => None,
                    };
                    let mut code = String::new();
                    for event in events.by_ref() {
                        match event {
                            Event::End(TagEnd::CodeBlock) => break,
                            Event::Text(text) => code.push_str(&text),
                            _ => {}
                        }
                    }
                    out.push(Block::CodeBlock {
                        language,
                        code: restore_citations(&code, citations),
                    });
                }
                Tag::BlockQuote(kind) => out.push(Block::BlockQuote {
                    children: blocks(events, Some(TagEnd::BlockQuote(kind)), depth + 1, citations),
                }),
                Tag::List(start) => {
                    let mut items = Vec::new();
                    while let Some(event) = events.next() {
                        match event {
                            Event::End(TagEnd::List(_)) => break,
                            Event::Start(Tag::Item) => {
                                items.push(blocks(events, Some(TagEnd::Item), depth + 1, citations))
                            }
                            _ => {}
                        }
                    }
                    out.push(Block::List {
                        ordered_start: start,
                        items,
                    });
                }
                Tag::Table(alignment) => {
                    let align = alignment
                        .into_iter()
                        .map(|a| match a {
                            Alignment::Center => TableAlign::Center,
                            Alignment::Right => TableAlign::Right,
                            _ => TableAlign::Left,
                        })
                        .collect();
                    let mut rows = Vec::new();
                    let mut row = Vec::new();
                    let mut header = Vec::new();
                    let mut head = false;
                    while let Some(event) = events.next() {
                        match event {
                            Event::End(TagEnd::Table) => break,
                            Event::Start(Tag::TableHead) => head = true,
                            Event::Start(Tag::TableCell) => {
                                row.push(inlines(events, TagEnd::TableCell, citations))
                            }
                            Event::End(TagEnd::TableHead) => {
                                header = std::mem::take(&mut row);
                                head = false;
                            }
                            Event::End(TagEnd::TableRow) if !head => {
                                rows.push(std::mem::take(&mut row))
                            }
                            _ => {}
                        }
                    }
                    out.push(Block::Table {
                        header,
                        rows,
                        align,
                    });
                }
                tag @ (Tag::Strong | Tag::Emphasis | Tag::Strikethrough | Tag::Link { .. }) => {
                    let mut runs = Vec::new();
                    inline_span(events, tag, InlineStyle::default(), &mut runs, citations);
                    if let Some(Block::Paragraph { runs: previous }) = out.last_mut() {
                        previous.extend(runs);
                    } else {
                        out.push(Block::Paragraph { runs });
                    }
                }
                _ => {}
            },
            Event::Rule => out.push(Block::Rule),
            Event::DisplayMath(tex) => out.push(Block::Math {
                tex: tex.into_string(),
            }),
            // Tight list items have no paragraph event around their inline runs.
            event @ (Event::Text(_)
            | Event::Code(_)
            | Event::TaskListMarker(_)
            | Event::SoftBreak
            | Event::HardBreak
            | Event::InlineMath(_)) => {
                let mut runs = vec![];
                append_run(&mut runs, event, InlineStyle::default(), citations);
                while let Some(next) = events.peek() {
                    if matches!(
                        next,
                        Event::Start(
                            Tag::List(_) | Tag::BlockQuote(_) | Tag::CodeBlock(_) | Tag::Paragraph
                        ) | Event::End(TagEnd::Item)
                    ) {
                        break;
                    }
                    if matches!(next, Event::End(_)) {
                        break;
                    }
                    let next = events.next().unwrap();
                    match next {
                        Event::Start(tag) => {
                            inline_span(events, tag, InlineStyle::default(), &mut runs, citations)
                        }
                        event => append_run(&mut runs, event, InlineStyle::default(), citations),
                    }
                }
                if let Some(Block::Paragraph { runs: previous }) = out.last_mut() {
                    previous.extend(runs);
                } else {
                    out.push(Block::Paragraph { runs });
                }
            }
            Event::Start(
                tag @ (Tag::Strong | Tag::Emphasis | Tag::Strikethrough | Tag::Link { .. }),
            ) => {
                let mut runs = vec![];
                inline_span(events, tag, InlineStyle::default(), &mut runs, citations);
                if let Some(Block::Paragraph { runs: previous }) = out.last_mut() {
                    previous.extend(runs);
                } else {
                    out.push(Block::Paragraph { runs });
                }
            }
            _ => {}
        }
    }
    out
}
/// A paragraph that is only a `visual:` image places that visual. Consumes
/// the paragraph when it matches; leaves the events untouched otherwise.
fn placed_visual(events: &mut Events<'_>, citations: &[CodexCitation]) -> Option<Block> {
    let id = match events.peek()? {
        Event::Start(Tag::Image { dest_url, .. }) => dest_url
            .strip_prefix("visual:")
            .filter(|id| {
                !id.is_empty()
                    && id.len() <= 96
                    && id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
            })?
            .to_owned(),
        _ => return None,
    };
    events.next();
    let mut caption = String::new();
    for event in events.by_ref() {
        match event {
            Event::End(TagEnd::Image) => break,
            Event::Text(text) | Event::Code(text) => caption.push_str(&text),
            _ => {}
        }
    }
    // Anything after the image on the same line stays prose.
    let rest = inlines(events, TagEnd::Paragraph, citations);
    let rest: String = rest.iter().map(|r| r.text.as_str()).collect();
    if !rest.trim().is_empty() {
        caption = format!("{caption} {}", rest.trim()).trim().to_owned();
    }
    Some(Block::Visual { id, caption })
}
fn inlines(events: &mut Events<'_>, end: TagEnd, citations: &[CodexCitation]) -> Vec<InlineRun> {
    let mut out = Vec::new();
    while let Some(event) = events.next() {
        match event {
            Event::End(tag) if tag == end => break,
            Event::Start(tag) => {
                inline_span(events, tag, InlineStyle::default(), &mut out, citations)
            }
            event => append_run(&mut out, event, InlineStyle::default(), citations),
        }
    }
    out
}
fn inline_span(
    events: &mut Events<'_>,
    tag: Tag<'_>,
    mut style: InlineStyle,
    out: &mut Vec<InlineRun>,
    citations: &[CodexCitation],
) {
    let end = tag.to_end();
    match tag {
        Tag::Strong => style.bold = true,
        Tag::Emphasis => style.italic = true,
        Tag::Strikethrough => style.strikethrough = true,
        Tag::Link { dest_url, .. } if dest_url.as_ref() != "streamdown:incomplete-link" => {
            style.link = Some(dest_url.into_string());
        }
        _ => {}
    }
    while let Some(event) = events.next() {
        match event {
            Event::End(tag) if tag == end => break,
            Event::Start(tag) => inline_span(events, tag, style.clone(), out, citations),
            event => append_run(out, event, style.clone(), citations),
        }
    }
}
fn append_run(
    out: &mut Vec<InlineRun>,
    event: Event<'_>,
    mut style: InlineStyle,
    citations: &[CodexCitation],
) {
    style.display_math = matches!(event, Event::DisplayMath(_));
    let text = match event {
        Event::Text(text) => {
            push_text_with_citations(out, text.as_ref(), &style, citations);
            return;
        }
        Event::Code(text) => {
            style.code = true;
            restore_citations(text.as_ref(), citations)
        }
        Event::SoftBreak => " ".into(),
        Event::HardBreak => "\n".into(),
        Event::TaskListMarker(checked) => {
            style.task = Some(TaskMarker { checked });
            "\u{200b}".into()
        }
        Event::InlineMath(text) | Event::DisplayMath(text) => {
            style.math = true;
            text.into_string()
        }
        _ => return,
    };
    out.push(InlineRun { text, style });
}

#[cfg(test)]
mod note_break_tests {
    use super::*;

    #[test]
    fn explicit_tex_only_and_protected_markdown() {
        fn runs_of(text: &str) -> Vec<InlineRun> {
            let tree = parse_full(text);
            let Block::Paragraph { runs } = &tree.blocks[0].block else {
                panic!("{text}: {tree:?}")
            };
            runs.clone()
        }
        for text in [
            r"\mathcal L \vdash \forall x",
            r"$20 and $30",
            r"cost \$5 and \$6",
            r"\$x\$",
            r"\\(x\\)",
            r"`$x$ \[y\]`",
            r"[$x$](https://a/$y$)",
            r"\(unfinished",
            r"\[unfinished",
            r"$$x$",
            r"$x_1",
        ] {
            assert!(runs_of(text).iter().all(|r| !r.style.math), "{text}");
        }
        let text = r"甲 \(x_1\) and $y^2$ \mathcal L";
        let runs = runs_of(text);
        assert_eq!(
            runs.iter()
                .filter(|r| r.style.math)
                .map(|r| r.text.as_str())
                .collect::<Vec<_>>(),
            ["x_1", "y^2"]
        );
        assert_eq!(
            runs.iter().map(|r| r.text.as_str()).collect::<String>(),
            r"甲 x_1 and y^2 \mathcal L"
        );
        assert!(
            matches!(&parse_full("\\[\n\\frac{1}{2}\n\\]").blocks[0].block,Block::Math{tex} if tex.trim()==r"\frac{1}{2}")
        );
        assert!(
            matches!(&parse_full("```\n$x$\n```").blocks[0].block,Block::CodeBlock{code,..} if code.trim()=="$x$")
        );
        for text in [r"\(x_1\)", r"\[x_1\]", r"$x_1$", r"$$x_1$$"] {
            let mut parser = MarkdownParser::new();
            for i in 1..text.len() {
                parser.set_text(&text[..i]);
                for block in parser.display_tree().blocks {
                    assert!(
                        matches!(&block.block,Block::Paragraph{runs} if runs.iter().all(|r|!r.style.math)),
                        "{}",
                        &text[..i]
                    );
                }
            }
            parser.set_text(text);
            assert_eq!(parser.display_tree(), parse_full(text));
        }
    }

    #[test]
    fn display_math_survives_paragraph_and_inline_parsing() {
        let tree = parse_full(r"$$\mathcal{L}$$");
        assert!(matches!(&tree.blocks[0].block, Block::Math { tex } if tex == r"\mathcal{L}"));

        let tree = parse_full("A $$x$$ B");
        let Block::Paragraph { runs } = &tree.blocks[0].block else {
            panic!("expected surrounding prose");
        };
        assert_eq!(
            runs.iter().map(|r| r.text.as_str()).collect::<String>(),
            "A x B"
        );
        assert!(runs[1].style.math);

        let tree = parse_full("$x$");
        assert!(matches!(&tree.blocks[0].block, Block::Paragraph { .. }));
    }

    #[test]
    fn currency_pairs_preserve_dollars_alongside_math() {
        for text in [
            "Costs $1,000 and ($7,800).",
            "$1-$2",
            "Prices $20 and $30",
            "$1.50\u{2013}$2.75",
        ] {
            let tree = parse_full(text);
            let Block::Paragraph { runs } = &tree.blocks[0].block else {
                panic!()
            };
            assert_eq!(
                runs.iter().map(|r| r.text.as_str()).collect::<String>(),
                text
            );
            assert!(runs.iter().all(|r| !r.style.math));
        }
        let tree = parse_full(r"Range $1-$2 and $x+y$, $2x$, $1-2$ and $\alpha$.");
        let Block::Paragraph { runs } = &tree.blocks[0].block else {
            panic!()
        };
        assert_eq!(
            runs.iter()
                .filter(|r| r.style.math)
                .map(|r| r.text.as_str())
                .collect::<Vec<_>>(),
            ["x+y", "2x", "1-2", r"\alpha"]
        );
    }

    #[test]
    fn notes_preserve_prose_breaks_without_changing_chat_or_code() {
        fn prose(tree: &BlockTree) -> String {
            let Block::Paragraph { runs } = &tree.blocks[0].block else {
                panic!("expected paragraph")
            };
            runs.iter().map(|run| run.text.as_str()).collect()
        }
        assert_eq!(prose(&parse_full("one\ntwo")), "one two");
        assert_eq!(prose(&parse_full_hard_breaks("one\ntwo")), "one\ntwo");
        let tree = parse_full_hard_breaks("```text\none\ntwo\n```");
        let Block::CodeBlock { code, .. } = &tree.blocks[0].block else {
            panic!("expected code")
        };
        assert_eq!(code, "one\ntwo\n");
    }

    #[test]
    fn codex_file_citations_become_literal_links_without_markdown_injection() {
        let base = if cfg!(windows) { "C:/demo" } else { "/demo" };
        let input = format!(
            ":codex-file-citation{{path=\"{base}/report.docx\" purpose=\"output\"}}\n\n\
             :codex-file-citation{{path=\"{base}/报告.md\" purpose=\"output\"}}\n\n\
             参考了:codex-file-citation{{path=\"{base}/Team Notes/资料[2](final).pdf\" purpose=\"source\"}}\
             和:codex-file-citation{{path=\"{base}/100%20done+a.md\" purpose=\"source\"}}。\n\n\
             [报告.md]({base}/报告.md)"
        );
        let tree = parse_full(&input);
        assert_eq!(tree.blocks.len(), 4);
        assert_eq!(tree.blocks[0].range.start, 0);
        assert_eq!(tree.blocks[0].range.end, input.find("\n\n").unwrap() + 1);

        let expected_report = format!("{base}/report.docx");
        let expected_report_url = format!("natsu-literal-file:{expected_report}");
        let Block::Paragraph { runs } = &tree.blocks[0].block else {
            panic!("expected paragraph 0");
        };
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].text, "report.docx");
        assert_eq!(
            runs[0].style.link.as_deref(),
            Some(expected_report_url.as_str())
        );
        let (resolved, loc) =
            crate::file_editor::file_location(runs[0].style.link.as_deref().unwrap(), "/repo");
        assert_eq!(resolved.replace('\\', "/"), expected_report);
        assert_eq!(loc, None);

        let Block::Paragraph { runs } = &tree.blocks[2].block else {
            panic!("expected paragraph 2");
        };
        assert_eq!(
            runs.iter().map(|r| r.text.as_str()).collect::<String>(),
            "参考了资料[2](final).pdf和100%20done+a.md。"
        );
        let expected_pdf_url = format!("natsu-literal-file:{base}/Team Notes/资料[2](final).pdf");
        let expected_pct = format!("{base}/100%20done+a.md");
        let expected_pct_url = format!("natsu-literal-file:{expected_pct}");
        let links: Vec<_> = runs
            .iter()
            .filter_map(|r| r.style.link.as_deref())
            .collect();
        assert_eq!(
            links,
            vec![expected_pdf_url.as_str(), expected_pct_url.as_str()]
        );
        let (resolved, loc) = crate::file_editor::file_location(links[1], "/repo");
        assert_eq!(resolved.replace('\\', "/"), expected_pct);
        assert_eq!(loc, None);

        let expected_md = format!("{base}/报告.md");
        let Block::Paragraph { runs } = &tree.blocks[3].block else {
            panic!("expected control markdown link");
        };
        assert_eq!(runs[0].text, "报告.md");
        assert_eq!(runs[0].style.link.as_deref(), Some(expected_md.as_str()));
    }

    #[test]
    fn codex_file_citations_stay_inert_in_code_and_when_malformed_or_unsupported() {
        let code_sample = "`:codex-file-citation{path=\"C:/demo/a.md\" purpose=\"source\"}`\n\n```text\n:codex-file-citation{path=\"C:/demo/b.md\" purpose=\"output\"}\n```\n\n    :codex-file-citation{path=\"C:/demo/c.md\" purpose=\"output\"}";
        let tree = parse_full(code_sample);
        assert_eq!(tree.blocks.len(), 3);
        let Block::Paragraph { runs } = &tree.blocks[0].block else {
            panic!("expected inline code paragraph");
        };
        assert!(runs[0].style.code);
        assert!(runs[0].style.link.is_none());
        assert_eq!(
            runs[0].text,
            ":codex-file-citation{path=\"C:/demo/a.md\" purpose=\"source\"}"
        );
        let Block::CodeBlock { code, .. } = &tree.blocks[1].block else {
            panic!("expected fenced code");
        };
        assert!(code.contains(":codex-file-citation{path=\"C:/demo/b.md\" purpose=\"output\"}"));
        let Block::CodeBlock { code, .. } = &tree.blocks[2].block else {
            panic!("expected indented code");
        };
        assert!(code.contains(":codex-file-citation{path=\"C:/demo/c.md\" purpose=\"output\"}"));

        for invalid in [
            ":codex-file-citation{path=\"C:/demo/unclosed.md\" purpose=\"source\"",
            ":codex-file-citation{path=\"https://example.com/a.md\" purpose=\"source\"}",
            ":codex-file-citation{path=\"C:/demo/a.md\" purpose=\"other\"}",
            ":codex-file-citation{path=\"\" purpose=\"source\"}",
            ":codex-file-citation{path=\"file:///C:/demo/a.md\" purpose=\"source\"}",
        ] {
            let tree = parse_full(invalid);
            let Block::Paragraph { runs } = &tree.blocks[0].block else {
                panic!("expected paragraph for {invalid}");
            };
            assert!(
                runs.iter().all(|r| r.style.link.is_none()),
                "expected inert output for {invalid}: {runs:?}"
            );
        }
    }

    #[test]
    fn codex_file_citations_stream_cleanly_across_split_deltas() {
        let full =
            "参考了:codex-file-citation{path=\"C:/demo/my_report.docx\" purpose=\"source\"}。";
        let mut parser = MarkdownParser::new();
        for split in [10, 35, 58, full.len()] {
            let mut end = split.min(full.len());
            while !full.is_char_boundary(end) {
                end += 1;
            }
            parser.set_text(&full[..end]);
            let _ = parser.display_tree();
        }
        parser.finish_display();
        let tree = parser.tree();
        let Block::Paragraph { runs } = &tree.blocks[0].block else {
            panic!("expected paragraph");
        };
        assert_eq!(
            runs.iter().map(|r| r.text.as_str()).collect::<String>(),
            "参考了my_report.docx。"
        );
        let links: Vec<_> = runs
            .iter()
            .filter_map(|r| r.style.link.as_deref())
            .collect();
        assert_eq!(links, vec!["natsu-literal-file:C:/demo/my_report.docx"]);
    }

    #[test]
    fn cjk_bold_with_fullwidth_punctuation_closes_without_raw_asterisks() {
        fn para_runs(text: &str) -> Vec<(String, bool)> {
            let tree = parse_full(text);
            let Block::Paragraph { runs } = &tree.blocks[0].block else {
                panic!("expected paragraph for {text:?}");
            };
            let mut merged: Vec<(String, bool)> = Vec::new();
            for run in runs {
                if let Some((last_text, last_bold)) = merged.last_mut()
                    && *last_bold == run.style.bold
                {
                    last_text.push_str(&run.text);
                } else {
                    merged.push((run.text.clone(), run.style.bold));
                }
            }
            merged
        }

        assert_eq!(
            para_runs("**重点：**先看这里。"),
            vec![("重点：".into(), true), ("先看这里。".into(), false)]
        );
        assert_eq!(
            para_runs("他提出**“意向性”**这个词。"),
            vec![
                ("他提出".into(), false),
                ("“意向性”".into(), true),
                ("这个词。".into(), false),
            ]
        );
        assert_eq!(
            para_runs("使用**热力图（heatmap）**来显示。"),
            vec![
                ("使用".into(), false),
                ("热力图（heatmap）".into(), true),
                ("来显示。".into(), false),
            ]
        );
        assert_eq!(
            para_runs("**甲：**乙**丙**丁"),
            vec![
                ("甲：".into(), true),
                ("乙".into(), false),
                ("丙".into(), true),
                ("丁".into(), false),
            ]
        );
        assert_eq!(
            para_runs("**重点**：正常"),
            vec![("重点".into(), true), ("：正常".into(), false)]
        );
        assert_eq!(
            para_runs("Use **heatmap (grid)** here."),
            vec![
                ("Use ".into(), false),
                ("heatmap (grid)".into(), true),
                (" here.".into(), false),
            ]
        );
        assert_eq!(
            para_runs(r"转义 \*\*不加粗\*\*。"),
            vec![("转义 **不加粗**。".into(), false)]
        );

        // List item and table cell.
        let list_tree = parse_full("- **重点：**先看这里。");
        let Block::List { items, .. } = &list_tree.blocks[0].block else {
            panic!("expected list");
        };
        let Block::Paragraph { runs } = &items[0][0] else {
            panic!("expected list paragraph");
        };
        assert_eq!(
            runs.iter()
                .map(|r| (r.text.as_str(), r.style.bold))
                .collect::<Vec<_>>(),
            vec![("重点：", true), ("先看这里。", false)]
        );

        let table_tree = parse_full("| 列 |\n| --- |\n| **重点：**先看这里。 |");
        let Block::Table { rows, .. } = &table_tree.blocks[0].block else {
            panic!("expected table");
        };
        assert_eq!(
            rows[0][0]
                .iter()
                .map(|r| (r.text.as_str(), r.style.bold))
                .collect::<Vec<_>>(),
            vec![("重点：", true), ("先看这里。", false)]
        );
    }

    #[test]
    fn cjk_bold_streams_without_reverting_to_raw_asterisks() {
        let full = "**重点：**先看这里。**甲：**乙**丙**丁";
        let mut parser = MarkdownParser::new();
        for (ix, ch) in full.char_indices() {
            let end = ix + ch.len_utf8();
            parser.set_text(&full[..end]);
            let tree = parser.display_tree();
            if end >= "**重点：**".len() {
                let Block::Paragraph { runs } = &tree.blocks[0].block else {
                    panic!("expected paragraph");
                };
                assert_eq!(
                    (runs[0].text.as_str(), runs[0].style.bold),
                    ("重点：", true),
                    "prefix={:?}",
                    &full[..end]
                );
                assert!(
                    runs.iter().all(|r| !r.text.contains("**")),
                    "raw asterisks leaked for prefix={:?}: {runs:?}",
                    &full[..end]
                );
            }
        }
    }
}

#[cfg(test)]
#[path = "markdown_model/streaming_tests.rs"]
mod streaming_tests;
