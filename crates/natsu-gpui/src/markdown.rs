//! GPUI port of AgentMarkdown.tsx and its .agent-markdown CSS.
use natsu_core::i18n::tr;
mod cache;
mod math;
pub(crate) mod mermaid;
mod search;
use crate::markdown_model::{Block, InlineRun, TableAlign};
use crate::syntax::HighlightedDocument;
use crate::theme::*;
use crate::transcript::selection::TextSelection;
pub(crate) use cache::{PathExistenceCache, PreparedRow, RenderCache};
use gpui::Window;
use gpui::{
    AnyElement, App, ClickEvent, Div, FontStyle, FontWeight, HighlightStyle, InteractiveText,
    MouseButton, Pixels, Point, Role, SharedString, StrikethroughStyle, StyledText, div,
    prelude::*, px, rgb,
};
pub(crate) use search::{mark_row, mark_styles, row_text};

#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(namespace = markdown, no_json)]
pub(crate) struct LinkMenu {
    pub url: String,
    pub file: Option<Arc<crate::file_editor::FileLink>>,
    pub position: Point<Pixels>,
}

pub(crate) fn link_menu(
    url: &str,
    file: Option<Arc<crate::file_editor::FileLink>>,
    position: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    window.dispatch_action(
        Box::new(LinkMenu {
            url: url.into(),
            file,
            position,
        }),
        cx,
    );
}

/// The label is untrusted Markdown. Use the destination for both the
/// tooltip and the decision to show a file icon.
struct LinkTip(String);
impl gpui::Render for LinkTip {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(480.))
            .px_2()
            .py_1()
            .rounded_md()
            .bg(pane_fill())
            .border_1()
            .border_color(content(0.15))
            .text_color(content(1.))
            .text_size(px(12.))
            .child(crate::file_editor::display_link_target(&self.0).to_owned())
    }
}

pub(crate) fn web_link(url: &str) -> bool {
    ["https://", "http://", "mailto:"].iter().any(|scheme| {
        url.get(..scheme.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(scheme))
    })
}

pub(crate) fn local_link(url: &str) -> bool {
    let literal = crate::file_editor::strip_literal_file(url).is_some();
    let url = crate::file_editor::display_link_target(url);
    if url.is_empty() || url.starts_with(['#', '?']) {
        return false;
    }
    if url.starts_with("file://") {
        return !literal;
    }
    // Keep Windows drives and file:line[:column], never dispatch an
    // unsupported scheme as a system URL.
    !url.contains("://") && !web_link(url)
}

fn activate_link(event: &ClickEvent, selection: Option<&TextSelection>) -> bool {
    event.click_count() == 1
        && !event.modifiers().shift
        && !selection.is_some_and(TextSelection::has_selection)
}
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
    sync::Arc,
    time::Instant,
};

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Tone {
    Normal,
    Work,
    Reasoning,
}
impl Tone {
    fn prose(self) -> f32 {
        match self {
            Self::Normal => 0.78,
            Self::Work => 0.65,
            Self::Reasoning => 0.48,
        }
    }
    fn strong(self) -> f32 {
        match self {
            Self::Normal => 1.,
            Self::Work => 0.8,
            Self::Reasoning => 0.62,
        }
    }
}
const PART_BYTES: usize = 2048;
const PART_LINES: usize = 24;

#[derive(Clone, PartialEq)]
pub(crate) struct Fence {
    pub code: SharedString,
    pub language: String,
    pub label: String,
    pub path: Option<String>,
    pub start_line: usize,
    pub numbered: bool,
    pub lines: Vec<Range<usize>>,
    pub key: u64,
}
impl Fence {
    fn new(info: &str, code: &str) -> Self {
        let mut words = info.split_whitespace();
        let first = words.next().unwrap_or("");
        let mut language = first.to_owned();
        let mut label = first.to_owned();
        let mut path = None;
        let mut start_line = 1;
        let citation: Vec<_> = first.splitn(3, ':').collect();
        if citation.len() == 3
            && let (Ok(start), Ok(_)) = (citation[0].parse::<usize>(), citation[1].parse::<usize>())
        {
            start_line = start;
            label = citation[2].into();
            path = Some(label.clone());
            language = citation[2].rsplit('.').next().unwrap_or("").into();
        } else if first.contains('/') || first.contains('\\') {
            language = first.rsplit('.').next().unwrap_or("").into();
            path = Some(first.to_owned());
        }

        // Match parseCodeFence: language, optional path/title and startLine.
        for word in words {
            if let Some(value) = word.strip_prefix("startLine=") {
                start_line = value.parse().unwrap_or(1);
            } else if let Some(value) = word
                .strip_prefix("title=")
                .or_else(|| word.strip_prefix("file="))
            {
                label = value.trim_matches(['\'', '"']).to_owned();
                path = Some(label.clone());
            } else if word.contains('/') || word.contains('.') {
                label = word.trim_matches(['\'', '"']).to_owned();
                path = Some(label.clone());
            }
        }
        if matches!(language.as_str(), "" | "text" | "plaintext" | "txt") {
            language = "text".into();
        }
        let mut hash = DefaultHasher::new();
        language.hash(&mut hash);
        code.hash(&mut hash);
        let mut at = 0;
        let mut lines = Vec::new();
        for line in code.split_inclusive('\n') {
            let end = at + line.trim_end_matches(['\n', '\r']).len();
            lines.push(at..end);
            at += line.len();
        }
        if lines.is_empty() {
            lines.push(0..0);
        }
        Self {
            code: code.to_owned().into(),
            language,
            label,
            path,
            start_line,
            numbered: !info.contains("noLineNumbers"),
            lines,
            key: hash.finish(),
        }
    }
}

#[derive(Clone, PartialEq)]
pub(crate) enum Part {
    Text {
        runs: Vec<InlineRun>,
        heading: u8,
    },
    Code {
        fence: Arc<Fence>,
        lines: Range<usize>,
    },
    Mermaid {
        fence: Arc<Fence>,
    },
    Table {
        cells: Vec<Vec<Vec<InlineRun>>>,
        columns: Arc<[f32]>,
        align: Vec<TableAlign>,
        header: bool,
        last: bool,
    },
    Rule,
    Math(String),
    Visual {
        id: String,
        caption: String,
    },
}
#[derive(Clone, PartialEq)]
pub(crate) struct MarkdownRow {
    pub part: Part,
    pub indent: usize,
    pub quote: usize,
    pub marker: Option<String>,
    pub gap: f32,
    pub word_start: usize,
}

pub(crate) fn rows(block: &Block) -> Vec<MarkdownRow> {
    let mut rows = Vec::new();
    flatten(block, 0, 0, None, &mut rows);
    rows
}
fn flatten(
    block: &Block,
    indent: usize,
    quote: usize,
    marker: Option<String>,
    out: &mut Vec<MarkdownRow>,
) {
    let first = out.len();
    let mut add = |part, gap| {
        out.push(MarkdownRow {
            part,
            indent,
            quote,
            marker: None,
            gap,
            word_start: 0,
        })
    };
    match block {
        Block::Paragraph { runs } | Block::Heading { runs, .. } => {
            let heading = match block {
                Block::Heading { level, .. } => *level,
                _ => 0,
            };
            for (ix, runs) in split_runs(runs).into_iter().enumerate() {
                add(
                    Part::Text { runs, heading },
                    if ix == 0 {
                        if heading > 0 { 24. } else { 16. }
                    } else {
                        0.
                    },
                );
            }
        }
        Block::CodeBlock { language, code } => {
            let fence = Arc::new(Fence::new(language.as_deref().unwrap_or(""), code));
            if fence.language.eq_ignore_ascii_case("mermaid") {
                add(Part::Mermaid { fence }, 16.);
            } else {
                for at in (0..fence.lines.len()).step_by(PART_LINES) {
                    add(
                        Part::Code {
                            fence: fence.clone(),
                            lines: at..(at + PART_LINES).min(fence.lines.len()),
                        },
                        if at == 0 { 16. } else { 0. },
                    );
                }
            }
        }
        Block::List {
            ordered_start,
            items,
        } => {
            for (ix, children) in items.iter().enumerate() {
                let start = out.len();
                let bullet =
                    ordered_start.map_or_else(|| "•".into(), |n| format!("{}.", n + ix as u64));
                for child in children {
                    flatten(child, indent + 1, quote, None, out);
                }
                if let Some(row) = out.get_mut(start) {
                    row.marker = Some(bullet);
                    row.gap = if ix == 0 { 8. } else { 4. };
                }
            }
        }
        Block::BlockQuote { children } => {
            for child in children {
                flatten(child, indent, quote + 1, None, out);
            }
        }
        Block::Table {
            header,
            rows,
            align,
        } => {
            let all: Vec<_> = std::iter::once(header.clone())
                .chain(rows.iter().cloned())
                .collect();
            let columns = table_column_widths(&all);
            for (ix, cells) in all.chunks(PART_LINES).enumerate() {
                add(
                    Part::Table {
                        cells: cells.to_vec(),
                        columns: columns.clone(),
                        align: align.clone(),
                        header: ix == 0,
                        last: (ix + 1) * PART_LINES >= all.len(),
                    },
                    if ix == 0 { 16. } else { 0. },
                );
            }
        }
        Block::Rule => add(Part::Rule, 24.),
        Block::Math { tex } => add(Part::Math(tex.clone()), 16.),
        Block::Visual { id, caption } => add(
            Part::Visual {
                id: id.clone(),
                caption: caption.clone(),
            },
            16.,
        ),
    }
    if let Some(row) = out.get_mut(first)
        && marker.is_some()
    {
        row.marker = marker;
    }
}

fn table_column_widths(rows: &[Vec<Vec<InlineRun>>]) -> Arc<[f32]> {
    let count = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
    let mut widths = vec![160_f32; count];
    // These are preferred flex widths, not fixed cell widths. Sample the whole
    // table once so virtualized chunks use the same columns. Short labels keep
    // the stylesheet's 160px minimum; prose receives more of the available room.
    for row in rows {
        for (col, cell) in row.iter().enumerate() {
            let chars = runs_text(cell)
                .lines()
                .map(|line| line.chars().count())
                .max()
                .unwrap_or(0);
            widths[col] = widths[col].max((chars as f32 * 6. + 20.).clamp(160., 480.));
        }
    }
    widths.into()
}

/// Split text while keeping every byte and its inline style; storage boundaries
/// never become paragraph, list, or code-fence boundaries.
fn split_runs(runs: &[InlineRun]) -> Vec<Vec<InlineRun>> {
    let mut parts = Vec::new();
    let mut part = Vec::new();
    let mut bytes = 0;
    let mut lines = 0;
    for run in runs {
        if run.style.math {
            bytes += run.text.len();
            part.push(run.clone());
            continue;
        }
        let mut text = run.text.as_str();
        while !text.is_empty() {
            if bytes >= PART_BYTES || lines >= 12 {
                parts.push(std::mem::take(&mut part));
                bytes = 0;
                lines = 0;
            }
            let mut end = text.len().min(PART_BYTES - bytes);
            while end > 0 && !text.is_char_boundary(end) {
                end -= 1;
            }
            if end == 0 {
                parts.push(std::mem::take(&mut part));
                bytes = 0;
                lines = 0;
                continue;
            }
            if let Some((at, _)) = text[..end].match_indices('\n').nth(11 - lines) {
                end = at + 1;
            }
            let slice = &text[..end];
            part.push(InlineRun {
                text: slice.to_owned(),
                style: run.style.clone(),
            });
            bytes += end;
            lines += slice.matches('\n').count();
            text = &text[end..];
        }
    }
    if !part.is_empty() {
        parts.push(part);
    }
    parts
}

pub(crate) fn word_count(row: &MarkdownRow) -> usize {
    let count = |runs: &[InlineRun]| {
        runs.iter()
            .filter(|r| !r.style.code && !r.style.math && r.style.link.is_none())
            .map(|r| r.text.split_whitespace().count())
            .sum::<usize>()
    };
    match &row.part {
        Part::Text { runs, .. } => count(runs),
        Part::Table { cells, .. } => cells.iter().flatten().map(|r| count(r)).sum(),
        _ => 0,
    }
}
#[allow(clippy::too_many_arguments)]
fn inline_selected(
    runs: &[InlineRun],
    id: SharedString,
    tone: Tone,
    fade: Option<&crate::reveal::WordFades>,
    now: Instant,
    word_base: usize,
    font_size: f32,
    selection: Option<TextSelection>,
    prepared: Option<&cache::PreparedInline>,
) -> AnyElement {
    if runs.iter().any(|r| r.style.code || r.style.math) {
        return rich_inline(runs, id, tone, fade, now, word_base, font_size, selection);
    }
    let uncached;
    let prepared = if let Some(prepared) = prepared {
        prepared
    } else {
        uncached = cache::PreparedInline::new(runs, false);
        &uncached
    };
    let mut highlights = Vec::new();
    for run in &prepared.runs {
        let style = &run.style;
        let color = if style.link.is_some() {
            accent_color()
        } else if style.bold || style.italic || style.code {
            content(tone.strong())
        } else {
            content(tone.prose())
        };
        let base_opacity = color.a;
        let mut opaque_color = color;
        opaque_color.a = 1.;
        let highlight = HighlightStyle {
            color: Some(opaque_color),
            background_color: style.search.map(search::search_background),
            fade_out: Some(1. - base_opacity),
            font_weight: style.bold.then_some(FontWeight::SEMIBOLD),
            font_style: style.italic.then_some(FontStyle::Italic),
            strikethrough: style.strikethrough.then_some(StrikethroughStyle {
                thickness: px(1.),
                color: None,
            }),
            ..Default::default()
        };
        if fade.is_some_and(|fade| {
            fade.intersects(word_base + run.word_start..word_base + run.word_start + run.words)
        }) {
            for (range, word) in &run.pieces {
                let mut highlight = highlight;
                if let Some(word) = word {
                    let alpha = fade.map_or(1., |fade| fade.opacity(word_base + *word));
                    highlight.fade_out = Some(1. - (1. - highlight.fade_out.unwrap_or(0.)) * alpha);
                }
                highlights.push((range.clone(), highlight));
            }
        } else {
            highlights.push((run.range.clone(), highlight));
        }
    }
    let text = prepared.text.clone();
    let links = prepared.links.clone();
    let urls = prepared.urls.clone();
    let files: Vec<_> = prepared
        .runs
        .iter()
        .filter(|r| r.style.link.is_some())
        .map(|r| r.style.file.clone())
        .collect();
    let clicked_files = files.clone();
    let styled = StyledText::new(text.clone())
        .with_highlights(highlights)
        .with_font_family_overrides(prepared.fonts.clone());
    let layout = styled.layout().clone();
    let clicked_selection = selection.clone();
    let clicked_layout = layout.clone();
    let menu_layout = layout.clone();
    let clicked_links = links.clone();
    let menu_links = links.clone();
    let clicked_urls = urls.clone();
    let text_id: SharedString = format!("{id}-text").into();
    let mut interactive = InteractiveText::new(text_id, styled);
    if !links.is_empty() {
        let tips = urls.clone();
        interactive =
            interactive
                .on_click(links.clone(), |_, _, _| {})
                .tooltip(move |byte, _, cx| {
                    let index = links.iter().position(|range| range.contains(&byte))?;
                    Some(cx.new(|_| LinkTip(tips[index].clone())).into())
                });
    }
    let child = div()
        .id(id)
        .child(interactive)
        .on_click(move |event, window, cx| {
            if !activate_link(event, clicked_selection.as_ref()) {
                return;
            }
            let Ok(byte) = clicked_layout.index_for_position(event.position()) else {
                return;
            };
            if let Some(ix) = clicked_links.iter().position(|range| range.contains(&byte)) {
                // A drag starting on another link must not activate this one.
                if let ClickEvent::Mouse(mouse) = event {
                    let Ok(down) = clicked_layout.index_for_position(mouse.down.position) else {
                        return;
                    };
                    if !clicked_links[ix].contains(&down) {
                        return;
                    }
                }
                open_link(&clicked_urls[ix], clicked_files[ix].as_deref(), window, cx);
            }
        })
        .on_mouse_down(MouseButton::Right, move |event, window, cx| {
            if let Ok(byte) = menu_layout.index_for_position(event.position)
                && let Some(ix) = menu_links.iter().position(|range| range.contains(&byte))
            {
                link_menu(&urls[ix], files[ix].clone(), event.position, window, cx);
                cx.stop_propagation();
            }
        })
        .into_any_element();
    if let Some(selection) = selection {
        selection.wrap(text, layout, child)
    } else {
        child
    }
}
fn closing_mark(c: char) -> bool {
    "，。！？、；：）】》〉」』〕”’…".contains(c)
}

// Flex can wrap between boxes but not within a box beside a code chip.
// Split at phrase boundaries, keeping consecutive closing marks together.
// Only the last phrase advances the whitespace-based streaming fade.
fn inline_parts(text: &str) -> impl Iterator<Item = (&str, bool)> {
    text.split_inclusive(char::is_whitespace)
        .flat_map(|mut rest| {
            std::iter::from_fn(move || {
                if rest.is_empty() {
                    return None;
                }
                let end = rest.find(closing_mark).map_or(rest.len(), |start| {
                    let tail = rest[start..].trim_start_matches(closing_mark);
                    if tail.trim().is_empty() {
                        rest.len()
                    } else {
                        rest.len() - tail.len()
                    }
                });
                let (part, tail) = rest.split_at(end);
                rest = tail;
                Some((part, rest.is_empty()))
            })
        })
}

#[allow(clippy::too_many_arguments)]
fn rich_inline(
    runs: &[InlineRun],
    id: SharedString,
    tone: Tone,
    fade: Option<&crate::reveal::WordFades>,
    _now: Instant,
    mut word: usize,
    font_size: f32,
    selection: Option<TextSelection>,
) -> AnyElement {
    let mut children = Vec::new();
    let mut offset = 0;
    for (run_ix, run) in runs.iter().enumerate() {
        let style = &run.style;
        if style.math {
            children.push(
                math::Formula {
                    id: format!("{id}-math-{run_ix}").into(),
                    source: run.text.clone().into(),
                    display: style.display_math,
                    font_size,
                    selection: selection.as_ref().map(|s| s.offset(offset)),
                    search: style.search,
                }
                .into_any_element(),
            );
            offset += run.text.len();
            continue;
        }
        if style.code {
            let text = run.text.clone();
            let target = style.link.clone().or_else(|| {
                (is_file_chip(&text) && !is_bare_file_chip(&text)).then(|| text.clone())
            });
            let styled = StyledText::new(text.clone());
            let layout = styled.layout().clone();
            let selected = selection.as_ref().map(|s| {
                let selected = s.offset(offset);
                if target.is_some() {
                    selected.with_cursor(gpui::CursorStyle::PointingHand)
                } else {
                    selected
                }
            });
            let clicked_selection = selected.clone();
            let child = styled.into_any_element();
            let child = if let Some(selected) = selected {
                selected.wrap(text.clone().into(), layout, child)
            } else {
                child
            };
            children.push(
                div()
                    .id(SharedString::from(format!("{id}-code-{run_ix}")))
                    .debug_selector(move || format!("rich-code-{run_ix}"))
                    .flex()
                    .items_center()
                    .gap_1()
                    .min_h(px(24.))
                    .max_w_full()
                    .px(px(6.))
                    .rounded(px(6.))
                    .bg(style
                        .search
                        .map(search::search_background)
                        .unwrap_or_else(|| content(0.08)))
                    .font_family(crate::fonts::mono())
                    .text_size(px(font_size * 0.8))
                    .line_height(px(24.))
                    .text_color(if style.link.is_some() {
                        accent_color()
                    } else {
                        content(1.)
                    })
                    .when_some(target, |d, path| {
                        let menu_path = path.clone();
                        let file = style.file.clone();
                        let menu_file = file.clone();
                        let tip = path.clone();
                        // A bare chip can become clickable after layout. Adding an
                        // icon then changes wrapping, hit boxes and scroll anchors.
                        d.when(
                            local_link(&path) && !(is_bare_file_chip(&text) && is_file_chip(&text)),
                            |d| {
                                d.child(crate::activity::file_icon(
                                    crate::file_editor::display_link_target(&path),
                                    14.,
                                ))
                            },
                        )
                        .tooltip(move |_, cx| cx.new(|_| LinkTip(tip.clone())).into())
                        .cursor(gpui::CursorStyle::PointingHand)
                        .hover(|s| s.bg(content(0.13)))
                        .on_click(move |event, window, cx| {
                            if activate_link(event, clicked_selection.as_ref()) {
                                open_link(&path, file.as_deref(), window, cx)
                            }
                        })
                        .on_mouse_down(
                            MouseButton::Right,
                            move |event, window, cx| {
                                link_menu(
                                    &menu_path,
                                    menu_file.clone(),
                                    event.position,
                                    window,
                                    cx,
                                );
                                cx.stop_propagation();
                            },
                        )
                    })
                    .child(div().min_w_0().child(child))
                    .into_any_element(),
            );
            offset += run.text.len();
            continue;
        }
        for (part_ix, (part, last)) in inline_parts(&run.text).enumerate() {
            let text = part.trim_end_matches(char::is_whitespace);
            if !text.is_empty() {
                let alpha = if style.link.is_some() || style.math {
                    1.
                } else {
                    let value = fade.map_or(1., |fade| fade.opacity(word));
                    if last {
                        word += 1;
                    }
                    value
                };
                let color = if style.link.is_some() {
                    accent_color()
                } else if style.bold || style.italic {
                    content(tone.strong())
                } else {
                    content(tone.prose())
                };
                let base_opacity = color.a;
                let mut opaque_color = color;
                opaque_color.a = 1.;
                let highlight = HighlightStyle {
                    color: Some(opaque_color),
                    background_color: style.search.map(search::search_background),
                    fade_out: Some(1. - base_opacity),
                    font_weight: style.bold.then_some(FontWeight::SEMIBOLD),
                    font_style: style.italic.then_some(FontStyle::Italic),
                    strikethrough: style.strikethrough.then_some(StrikethroughStyle {
                        thickness: px(1.),
                        color: None,
                    }),
                    ..Default::default()
                };
                let link = style.link.clone();
                let menu_link = link.clone();
                let file = style.file.clone();
                let menu_file = file.clone();
                let styled =
                    StyledText::new(text.to_owned()).with_highlights([(0..text.len(), highlight)]);
                let layout = styled.layout().clone();
                let child = styled.into_any_element();
                let selected = selection.as_ref().map(|s| {
                    let selected = s.offset(offset);
                    if link.is_some() {
                        selected.with_cursor(gpui::CursorStyle::PointingHand)
                    } else {
                        selected
                    }
                });
                let clicked_selection = selected.clone();
                let child = if let Some(selected) = selected {
                    selected.wrap(text.to_owned().into(), layout, child)
                } else {
                    child
                };
                let prose = div()
                    .id(SharedString::from(format!("{id}-{run_ix}-{part_ix}")))
                    .debug_selector(move || format!("rich-prose-{run_ix}-{part_ix}"))
                    .max_w_full()
                    .text_size(px(font_size))
                    .line_height(px(24.))
                    .opacity(alpha)
                    .when_some(link.clone(), |d, url| {
                        d.cursor(gpui::CursorStyle::PointingHand)
                            .tooltip(move |_, cx| cx.new(|_| LinkTip(url.clone())).into())
                    })
                    .child(child)
                    .on_click(move |event, window, cx| {
                        if let Some(url) = &link
                            && activate_link(event, clicked_selection.as_ref())
                        {
                            open_link(url, file.as_deref(), window, cx);
                        }
                    })
                    .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                        if let Some(url) = &menu_link {
                            link_menu(url, menu_file.clone(), event.position, window, cx);
                            cx.stop_propagation();
                        }
                    })
                    .into_any_element();
                if part_ix == 0
                    && run_ix > 0
                    && runs[run_ix - 1].style.code
                    && text.starts_with(closing_mark)
                    && let Some(code) = children.pop()
                {
                    // Keep punctuation outside the code link and selection range.
                    // A full-width chip may still wrap inside this group.
                    children.push(
                        div()
                            .flex()
                            .flex_wrap()
                            .max_w_full()
                            .items_center()
                            .child(code)
                            .child(prose)
                            .into_any_element(),
                    );
                } else {
                    children.push(prose);
                }
            }
            offset += part.len();
            if part.ends_with('\n') {
                children.push(div().w_full().h(px(0.)).into_any_element());
            } else if part.len() > text.len() {
                children.push(div().w(px(font_size * 0.25)).h(px(1.)).into_any_element());
            }
        }
    }
    div()
        .id(id)
        .role(Role::Label)
        .aria_label(runs.iter().map(|run| run.text.as_str()).collect::<String>())
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .children(children)
        .into_any_element()
}
fn is_file_chip(text: &str) -> bool {
    if text.chars().any(char::is_whitespace) || !text.contains('.') || !local_link(text) {
        return false;
    }
    let name = text.rsplit(['/', '\\']).next().unwrap_or_default();
    let name = name.split([':', '#']).next().unwrap_or_default();
    let Some((_, extension)) = name.rsplit_once('.') else {
        return false;
    };
    // Bare identifiers such as array.length and versions like v0.1.0
    // are common in code. An explicit Markdown target never needs this guess.
    !extension.is_empty()
        && (name.starts_with('.')
            || text.contains(['/', '\\'])
            || crate::file_icons::file_icon_name(name) != "file")
}
fn is_bare_file_chip(text: &str) -> bool {
    !text.contains(['/', '\\'])
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PathExistence {
    Exists,
    Missing,
    Pending,
}

/// Bind preview links to their document, independent of the focused pane.
pub(crate) fn resolve_file_links(row: &mut MarkdownRow, base: &str) {
    bind_file_links(row, &crate::file_editor::FileContext::new(base));
}

pub(crate) fn bind_file_links(row: &mut MarkdownRow, base: &crate::file_editor::FileContext) {
    let _ = bind_file_links_with(row, base, |path| {
        if std::path::Path::new(path).is_file() {
            PathExistence::Exists
        } else {
            PathExistence::Missing
        }
    });
}

pub(crate) fn bind_file_links_with<F>(
    row: &mut MarkdownRow,
    base: &crate::file_editor::FileContext,
    mut probe: F,
) -> bool
where
    F: FnMut(&str) -> PathExistence,
{
    fn resolve<F: FnMut(&str) -> PathExistence>(
        runs: &mut [InlineRun],
        base: &crate::file_editor::FileContext,
        probe: &mut F,
    ) -> bool {
        let mut has_pending = false;
        for run in runs {
            let explicit = run.style.link.is_some();
            let target =
                run.style.link.clone().or_else(|| {
                    (run.style.code && is_file_chip(&run.text)).then(|| run.text.clone())
                });
            if let Some(target) = target
                && run.style.file.is_none()
                && local_link(&target)
            {
                let literal = crate::file_editor::strip_literal_file(&target).is_some();
                let mut file = base.link(&target, None);
                if !explicit && is_bare_file_chip(&target) {
                    // Bare inline-code filenames (no `/` or `\`) are only promoted
                    // when at least one resolved target exists on disk (or is remote).
                    // Disappearance of one historical candidate cannot prove another.
                    file.confirm |= file.choices.len() > 1;
                    file.choices.retain(|choice| {
                        if natsu_core::remote::parse_remote_path(&choice.path).is_some() {
                            return true;
                        }
                        match probe(&choice.path) {
                            PathExistence::Exists => true,
                            PathExistence::Missing => false,
                            PathExistence::Pending => {
                                has_pending = true;
                                false
                            }
                        }
                    });
                    if file.choices.is_empty() {
                        continue;
                    }
                }
                let file = Arc::new(file);
                run.style.file = Some(file.clone());
                let Some(resolved) = file.single() else {
                    run.style.link = Some(target);
                    continue;
                };
                let path = resolved.path.clone();
                let location = resolved.location;
                run.style.link = Some(if literal {
                    crate::file_editor::literal_file_url(&path)
                } else {
                    location.map_or_else(
                        || path.clone(),
                        |(line, col)| format!("{path}:{line}:{col}"),
                    )
                });
            }
        }
        has_pending
    }
    match &mut row.part {
        Part::Text { runs, .. } => resolve(runs, base, &mut probe),
        Part::Table { cells, .. } => {
            let mut has_pending = false;
            for runs in cells.iter_mut().flatten() {
                has_pending |= resolve(runs, base, &mut probe);
            }
            has_pending
        }
        _ => false,
    }
}

fn open_link(
    url: &str,
    file: Option<&crate::file_editor::FileLink>,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(file) = file {
        window.dispatch_action(Box::new(crate::file_editor::OpenPath(file.clone())), cx);
    } else if web_link(url) {
        cx.open_url(url);
    } else if local_link(url) {
        window.dispatch_action(
            Box::new(crate::file_editor::OpenPath(
                crate::file_editor::FileContext::default().link(url, None),
            )),
            cx,
        );
    }
}

pub(crate) fn body(
    row: &MarkdownRow,
    id: SharedString,
    tone: Tone,
    fade: Option<&crate::reveal::WordFades>,
    now: Instant,
) -> AnyElement {
    body_selected(row, id, tone, fade, now, None, None)
}
pub(crate) fn body_selected(
    row: &MarkdownRow,
    id: SharedString,
    tone: Tone,
    fade: Option<&crate::reveal::WordFades>,
    now: Instant,
    selection: Option<TextSelection>,
    prepared: Option<&PreparedRow>,
) -> AnyElement {
    // Share one logical row across its styled fragments. Selection boundaries
    // then span inline code and formatting without scanning transcript history.
    let selection = selection.map(|selection| {
        selection.with_text(prepared.map_or_else(
            || selection_text(row).into(),
            |prepared| prepared.selection.clone(),
        ))
    });
    let mut body = div()
        .w_full()
        .min_w_0()
        .text_size(px(14.))
        .line_height(px(24.));
    match &row.part {
        Part::Text { runs, heading } => {
            let mut runs = std::borrow::Cow::Borrowed(runs.as_slice());
            if *heading > 0 && prepared.and_then(|p| p.inline.as_ref()).is_none() {
                for run in runs.to_mut() {
                    run.style.bold = true;
                }
            }
            let heading = if tone == Tone::Work { 0 } else { *heading };
            if heading > 0 {
                body = body
                    .text_size(px(match heading {
                        1 => 22.,
                        2 => 18.,
                        _ => 16.,
                    }))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_height(px(if heading == 1 { 30. } else { 27. }));
            }
            body.child(inline_selected(
                &runs,
                id,
                tone,
                fade,
                now,
                row.word_start,
                match heading {
                    1 => 22.,
                    2 => 18.,
                    0 => 14.,
                    _ => 16.,
                },
                selection,
                prepared.and_then(|prepared| prepared.inline.as_ref()),
            ))
            .into_any_element()
        }
        Part::Rule => body
            .py_2()
            .child(div().w_full().h(px(1.)).bg(content(0.1)))
            .into_any_element(),
        // Only the transcript can draw a session's visuals; elsewhere the
        // caption stands in for it.
        Part::Visual { caption, .. } => body
            .text_color(content(0.5))
            .child(if caption.is_empty() {
                tr("Visual").to_owned()
            } else {
                caption.clone()
            })
            .into_any_element(),
        Part::Math(tex) => body
            .child(math::Formula {
                id,
                source: tex.clone().into(),
                display: true,
                font_size: 16.,
                selection,
                search: None,
            })
            .into_any_element(),
        Part::Table {
            cells,
            columns,
            align,
            header,
            last,
        } => body
            .id(id.clone())
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .rounded_t(px(if *header { 10. } else { 0. }))
            .rounded_b(px(if *last { 10. } else { 0. }))
            .border_1()
            .border_color(content(0.1))
            .bg(content(0.06))
            .child(
                div()
                    .w_full()
                    .min_w(px(columns.len() as f32 * 160.))
                    .flex()
                    .flex_col()
                    .children(cells.iter().enumerate().map(|(ix, cells)| {
                        div()
                            .w_full()
                            .flex()
                            .when(ix > 0 || !*header, |d| {
                                d.border_t_1().border_color(content(0.05))
                            })
                            .children(columns.iter().enumerate().map(|(col, width)| {
                                let cell = cells.get(col).map(Vec::as_slice).unwrap_or_default();
                                div()
                                    .debug_selector(move || format!("table-cell-{ix}-{col}"))
                                    .w(px(*width))
                                    .min_w(px(160.))
                                    .flex_grow(*width)
                                    .flex_shrink_1()
                                    .px(px(10.))
                                    .py_2()
                                    .text_size(px(12.))
                                    .line_height(px(18.))
                                    .when(*header && ix == 0, |d| {
                                        d.font_weight(FontWeight::SEMIBOLD)
                                    })
                                    .when(align.get(col) == Some(&TableAlign::Center), |d| {
                                        d.text_center()
                                    })
                                    .when(align.get(col) == Some(&TableAlign::Right), |d| {
                                        d.text_right()
                                    })
                                    .child(inline_selected(
                                        cell,
                                        format!("{id}-{ix}-{col}").into(),
                                        tone,
                                        None,
                                        now,
                                        0,
                                        12.,
                                        selection.as_ref().map(|selection| {
                                            selection.offset(table_offset(&row.part, ix, col))
                                        }),
                                        None,
                                    ))
                            }))
                    })),
            )
            .into_any_element(),
        Part::Code { .. } => body.into_any_element(),
        Part::Mermaid { fence } => body
            .child(mermaid::Diagram {
                id,
                fence: fence.clone(),
                selection,
            })
            .into_any_element(),
    }
}

pub(crate) fn code_lines(
    fence: &Fence,
    range: Range<usize>,
    highlighted: Option<&HighlightedDocument>,
    query: &str,
    current: bool,
) -> Div {
    code_lines_selected(fence, range, highlighted, query, current, None)
}
pub(crate) fn code_lines_selected(
    fence: &Fence,
    range: Range<usize>,
    highlighted: Option<&HighlightedDocument>,
    query: &str,
    current: bool,
    selection: Option<TextSelection>,
) -> Div {
    let selection = selection.map(|selection| {
        selection.with_text(
            range
                .clone()
                .map(|ix| fence.code[fence.lines[ix].clone()].to_owned())
                .collect::<Vec<_>>()
                .join("\n")
                .into(),
        )
    });
    let start = range.start;
    let longest = fence
        .lines
        .iter()
        .map(|r| fence.code[r.clone()].chars().count())
        .max()
        .unwrap_or(0);
    div()
        .w(px(longest as f32 * 7.3 + 48.))
        .min_w_full()
        .flex()
        .flex_col()
        .children(range.map(|ix| {
            let line = &fence.code[fence.lines[ix].clone()];
            let styles = highlighted
                .and_then(|h| h.lines.get(ix))
                .into_iter()
                .flatten()
                .map(|span| {
                    (
                        span.range.clone(),
                        HighlightStyle {
                            color: Some(rgb(span.color).into()),
                            ..Default::default()
                        },
                    )
                })
                .collect();
            let styles = mark_styles(line, styles, query, current);
            let text: SharedString = if line.is_empty() {
                " ".into()
            } else {
                line.to_owned().into()
            };
            let styled = StyledText::new(text.clone()).with_highlights(styles);
            let layout = styled.layout().clone();
            let child = styled.into_any_element();
            let child = if let Some(selection) = selection.as_ref() {
                let offset = (start..ix).map(|line| fence.lines[line].len() + 1).sum();
                selection.offset(offset).wrap(text, layout, child)
            } else {
                child
            };
            div()
                .flex()
                .min_w_full()
                .line_height(px(20.))
                .text_size(px(12.))
                .font_family(crate::fonts::mono())
                .when(fence.numbered, |d| {
                    d.child(
                        div()
                            .w(px(24.))
                            .mr_2()
                            .flex_shrink_0()
                            .text_right()
                            .text_size(px(10.))
                            .text_color(content(0.35))
                            .child((ix + fence.start_line).to_string()),
                    )
                })
                .when(!fence.numbered, |d| d.pl(px(10.)))
                .child(child)
        }))
}

fn table_offset(part: &Part, row: usize, col: usize) -> usize {
    let Part::Table { cells, .. } = part else {
        return 0;
    };
    cells
        .iter()
        .take(row)
        .map(|row| {
            row.iter().map(|cell| runs_text(cell).len()).sum::<usize>()
                + row.len().saturating_sub(1)
                + 1
        })
        .sum::<usize>()
        + cells[row]
            .iter()
            .take(col)
            .map(|cell| runs_text(cell).len() + 1)
            .sum::<usize>()
}
fn runs_text(runs: &[InlineRun]) -> String {
    let rich = runs.iter().any(|run| run.style.code);
    runs.iter()
        .map(|run| {
            format!(
                "{}{}",
                if rich {
                    String::new()
                } else {
                    run.style.task.as_ref().map_or(String::new(), |task| {
                        if task.checked {
                            "☑ ".into()
                        } else {
                            "☐ ".into()
                        }
                    })
                },
                run.text
            )
        })
        .collect()
}
pub(crate) fn selection_text(row: &MarkdownRow) -> String {
    match &row.part {
        Part::Text { runs, .. } => runs_text(runs),
        Part::Table { cells, .. } => cells
            .iter()
            .map(|row| {
                row.iter()
                    .map(|cell| runs_text(cell))
                    .collect::<Vec<_>>()
                    .join("\t")
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => row_text(row),
    }
}

#[cfg(test)]
mod file_link_tests {
    use super::*;
    use crate::markdown_model::InlineStyle;

    /// Windows joins the document base with `\`; the test names paths with `/`.
    fn slashes(link: Option<&str>) -> Option<String> {
        link.map(|link| link.replace('\\', "/"))
    }

    #[test]
    fn file_chips_distinguish_identifiers_from_paths() {
        for code in [
            "array.length",
            "v0.1.0",
            "obj.method()",
            "example.com",
            "useState",
        ] {
            assert!(!is_file_chip(code), "{code}");
        }
        for file in [
            "Cargo.toml",
            "README.md",
            "src/code.xyz:2:3",
            r"C:\notes\a.md",
            ".gitignore",
        ] {
            assert!(is_file_chip(file), "{file}");
        }
        assert!(!local_link("https://example.com/file.rs"));
        assert!(web_link("HTTPS://example.com/file.rs"));
    }

    struct CodeLink;
    impl gpui::Render for CodeLink {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            let tree =
                crate::markdown_model::parse_full("[`useState`](https://react.dev) and `v0.1.0`");
            let Block::Paragraph { runs } = &tree.blocks[0].block else {
                panic!()
            };
            rich_inline(
                runs,
                "code-link".into(),
                Tone::Normal,
                None,
                Instant::now(),
                0,
                14.,
                None,
            )
        }
    }
    #[gpui::test]
    fn explicit_code_label_opens_the_web_destination(cx: &mut gpui::TestAppContext) {
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| cx.new(|_| CodeLink))
                .unwrap()
        });
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        visual.refresh().unwrap();
        let bounds = visual.debug_bounds("rich-code-0").unwrap();
        visual.simulate_click(bounds.center(), Default::default());
        visual.run_until_parked();
        assert_eq!(visual.opened_url().as_deref(), Some("https://react.dev"));
    }

    #[test]
    fn preview_links_keep_their_document_base_and_display_text() {
        let runs = vec![
            InlineRun {
                text: "source".into(),
                style: InlineStyle {
                    link: Some("../main.rs:5".into()),
                    ..Default::default()
                },
            },
            InlineRun {
                text: "src/lib.rs".into(),
                style: InlineStyle {
                    code: true,
                    ..Default::default()
                },
            },
            InlineRun {
                text: "web".into(),
                style: InlineStyle {
                    link: Some("https://example.com".into()),
                    ..Default::default()
                },
            },
        ];
        let mut row = rows(&Block::Paragraph { runs }).remove(0);
        resolve_file_links(&mut row, "/project/docs");
        let Part::Text { runs, .. } = row.part else {
            panic!()
        };
        assert_eq!(runs[0].text, "source");
        assert_eq!(
            slashes(runs[0].style.link.as_deref()).as_deref(),
            Some("/project/main.rs:5:1")
        );
        assert_eq!(runs[1].text, "src/lib.rs");
        assert_eq!(
            slashes(runs[1].style.link.as_deref()).as_deref(),
            Some("/project/docs/src/lib.rs")
        );
        assert_eq!(runs[2].style.link.as_deref(), Some("https://example.com"));
        let literal_path = if cfg!(windows) {
            "C:/demo/100%20done.md"
        } else {
            "/demo/100%20done.md"
        };
        let expected_url = format!("natsu-literal-file:{literal_path}");
        let mut literal = rows(&Block::Paragraph {
            runs: vec![InlineRun {
                text: "100%20done.md".into(),
                style: InlineStyle {
                    link: Some(crate::file_editor::literal_file_url(literal_path)),
                    ..Default::default()
                },
            }],
        })
        .remove(0);
        resolve_file_links(&mut literal, "/project/docs");
        let Part::Text { runs, .. } = literal.part else {
            panic!()
        };
        assert_eq!(
            slashes(runs[0].style.link.as_deref()).as_deref(),
            Some(expected_url.as_str())
        );
        assert!(local_link(runs[0].style.link.as_deref().unwrap()));
    }

    #[test]
    fn multi_root_resolution_matches_second_project_and_skips_missing_bare_filenames() {
        let root = std::env::temp_dir().join(format!(
            "natsu-multi-root-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let project_a = root.join("project-a");
        let project_b = root.join("project-b");
        let mono_home = root.join("mono-home");
        std::fs::create_dir_all(&project_a).unwrap();
        std::fs::create_dir_all(&project_b).unwrap();
        std::fs::create_dir_all(&mono_home).unwrap();
        std::fs::write(project_b.join("Cargo.toml"), "[package]\nname = \"b\"\n").unwrap();
        std::fs::write(mono_home.join("notes.md"), "# notes\n").unwrap();

        let bases = vec![
            project_a.to_string_lossy().into_owned(),
            project_b.to_string_lossy().into_owned(),
            mono_home.to_string_lossy().into_owned(),
        ];
        let runs = vec![
            InlineRun {
                text: "Cargo.toml".into(),
                style: InlineStyle {
                    code: true,
                    ..Default::default()
                },
            },
            InlineRun {
                text: "notes.md".into(),
                style: InlineStyle {
                    code: true,
                    ..Default::default()
                },
            },
            InlineRun {
                text: "foo.rs".into(),
                style: InlineStyle {
                    code: true,
                    ..Default::default()
                },
            },
            InlineRun {
                text: "explicit".into(),
                style: InlineStyle {
                    link: Some("missing.md".into()),
                    ..Default::default()
                },
            },
        ];
        let mut row = rows(&Block::Paragraph { runs }).remove(0);
        let mut context = crate::file_editor::FileContext::new(&bases[2]);
        context.dirs = bases.clone();
        bind_file_links(&mut row, &context);
        let Part::Text { runs, .. } = row.part else {
            panic!()
        };
        for (run, expected) in runs
            .iter()
            .zip([project_b.join("Cargo.toml"), mono_home.join("notes.md")])
        {
            let link = run.style.file.as_ref().unwrap();
            assert_eq!(link.choices.len(), 1);
            assert_eq!(std::path::Path::new(&link.choices[0].path), expected);
            assert!(link.confirm && link.single().is_none());
        }
        assert_eq!(
            runs[2].style.link, None,
            "non-existent bare filename must not become a clickable file chip"
        );
        assert_eq!(
            runs[3].style.link.as_deref(),
            Some("missing.md"),
            "explicit Markdown links stay clickable"
        );
        assert_eq!(
            runs[3].style.file.as_ref().map(|file| file.choices.len()),
            Some(3),
            "explicit Markdown links keep all candidate roots for disambiguation"
        );
        // A new assignment with the same filename cannot replace the missing origin.
        let mut saved = crate::file_editor::FileContext::new(&bases[0]);
        saved.candidates = vec![bases[1].clone()];
        let old = saved.link("Cargo.toml", None);
        assert!(old.single().unwrap().clone().checkout().is_err());
        saved.legacy = true;
        let mut unbound = rows(&Block::Paragraph {
            runs: vec![InlineRun {
                text: "Cargo.toml".into(),
                style: InlineStyle {
                    code: true,
                    ..Default::default()
                },
            }],
        })
        .remove(0);
        bind_file_links(&mut unbound, &saved);
        let Part::Text { runs, .. } = unbound.part else {
            panic!()
        };
        let choice = runs[0].style.file.as_ref().unwrap();
        assert_eq!(choice.choices.len(), 1);
        assert!(choice.confirm && choice.single().is_none());
        let inner = project_b.join("inner");
        std::fs::create_dir_all(project_b.join(".git")).unwrap();
        std::fs::create_dir_all(inner.join(".git")).unwrap();
        std::fs::write(inner.join("a.rs"), "").unwrap();
        let nested = saved.link(inner.join("a.rs").to_str().unwrap(), None);
        assert_eq!(
            nested.single().unwrap().clone().checkout().unwrap().0,
            inner.to_string_lossy()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn nonblocking_bind_file_links_defers_pending_bare_chips_and_keeps_explicit_and_remote_links() {
        let mut context = crate::file_editor::FileContext::new("/proj-a");
        context.dirs = vec![
            "/proj-a".into(),
            "/proj-b".into(),
            "remote://dev/repo".into(),
        ];
        let runs = vec![
            InlineRun {
                text: "Cargo.toml".into(),
                style: InlineStyle {
                    code: true,
                    ..Default::default()
                },
            },
            InlineRun {
                text: "explicit".into(),
                style: InlineStyle {
                    link: Some("notes.md".into()),
                    ..Default::default()
                },
            },
        ];
        let mut row = rows(&Block::Paragraph { runs }).remove(0);
        let mut probed = Vec::new();
        let has_pending = bind_file_links_with(&mut row, &context, |path| {
            probed.push(path.to_owned());
            PathExistence::Pending
        });
        assert!(has_pending);
        assert_eq!(
            probed
                .iter()
                .map(std::path::PathBuf::from)
                .collect::<Vec<_>>(),
            vec![
                std::path::Path::new("/proj-a").join("Cargo.toml"),
                std::path::Path::new("/proj-b").join("Cargo.toml"),
            ]
        );
        let Part::Text { runs, .. } = row.part else {
            panic!()
        };
        // Remote candidate was exempt from probing and retained with confirm=true.
        let bare = runs[0].style.file.as_ref().unwrap();
        assert!(bare.confirm);
        assert_eq!(bare.choices.len(), 1);
        assert_eq!(bare.choices[0].path, "remote://dev/repo/Cargo.toml");
        // Explicit link is immediately bound without probing.
        assert_eq!(runs[1].style.link.as_deref(), Some("notes.md"));
        assert_eq!(runs[1].style.file.as_ref().unwrap().choices.len(), 3);

        // Local-only context with Pending leaves bare chip unlinked on current frame.
        let mut local_only = crate::file_editor::FileContext::new("/proj-a");
        local_only.dirs = vec!["/proj-a".into(), "/proj-b".into()];
        let mut row2 = rows(&Block::Paragraph {
            runs: vec![InlineRun {
                text: "Cargo.toml".into(),
                style: InlineStyle {
                    code: true,
                    ..Default::default()
                },
            }],
        })
        .remove(0);
        assert!(bind_file_links_with(&mut row2, &local_only, |_| {
            PathExistence::Pending
        }));
        let Part::Text { runs, .. } = row2.part else {
            panic!()
        };
        assert_eq!(runs[0].style.link, None);
        assert!(runs[0].style.file.is_none());
    }
}

#[cfg(test)]
mod fence_highlight_tests {
    use super::Fence;
    use crate::syntax::{HighlightRequest, highlight};

    #[test]
    fn prose_fences_do_not_carry_regex_or_string_colors_after_paths() {
        let source = "Don't open ~/Library, or docs/ROADMAP.md.\nThe owner's next step.\n";
        for tag in ["", "text", "plaintext", "txt"] {
            let fence = Fence::new(tag, source);
            assert_eq!(fence.language, "text");
            let result = highlight(HighlightRequest {
                source,
                path: None,
                fence_tag: Some(&fence.language),
            })
            .unwrap();
            assert_eq!(result.lines.len(), 2);
            for line in result.lines {
                assert!(!line.is_empty());
                assert!(line.iter().all(|span| span.color == 0xD4D4D4));
            }
        }
        assert_eq!(Fence::new("javascript", source).language, "javascript");
    }
}

#[cfg(test)]
mod table_scroll_tests {
    use super::*;
    use gpui::{Context, TestAppContext};

    struct ScrollTable;
    impl gpui::Render for ScrollTable {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let tree = crate::markdown_model::parse_full(
                "| File | Notes |\n| --- | --- |\n| `sample.txt` | value |",
            );
            let row = rows(&tree.blocks[0].block).remove(0);
            div()
                .id("document")
                .w(px(240.))
                .h(px(120.))
                .overflow_y_scroll()
                .restrict_scroll_to_axis()
                .child(body(
                    &row,
                    "table".into(),
                    Tone::Normal,
                    None,
                    Instant::now(),
                ))
                .child(div().h(px(500.)))
        }
    }

    #[gpui::test]
    fn a_wide_table_only_pans_with_horizontal_input(cx: &mut TestAppContext) {
        use gpui::{ScrollDelta, ScrollWheelEvent, point};
        let window = cx.add_window(|_, _| ScrollTable);
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let mut scroll = |x, y| {
            visual.simulate_event(ScrollWheelEvent {
                position: point(px(40.), px(25.)),
                delta: ScrollDelta::Pixels(point(px(x), px(y))),
                ..Default::default()
            });
            visual.run_until_parked();
            visual.refresh().unwrap();
            visual.debug_bounds("rich-code-0").unwrap().origin
        };
        let start = scroll(0., 0.);
        let down = scroll(0., -15.);
        assert_eq!(down.x, start.x);
        assert!(down.y < start.y);
        let across = scroll(-15., 0.);
        assert!(across.x < down.x);
        assert_eq!(across.y, down.y);
    }
}

#[cfg(test)]
mod rich_wrap_tests {
    use super::*;
    use crate::markdown_model::InlineStyle;
    use gpui::{Context, TestAppContext};

    struct PathTable(f32);
    impl gpui::Render for PathTable {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let path = "C:/项目/资料/Archive/VeryLongUnbrokenFileNameThatMustStayInsideTheFirstColumnOfTheTableAndWrapAroundWithoutChangingTheText/参考文档.md";
            let tree = crate::markdown_model::parse_full(&format!(
                "| File | Result | Notes |\n| --- | --- | --- |\n| `{path}` | VISIBLE | Third cell |"
            ));
            let row = rows(&tree.blocks[0].block).remove(0);
            assert!(selection_text(&row).contains(path));
            div().w(px(self.0)).child(body(
                &row,
                "table".into(),
                Tone::Normal,
                None,
                Instant::now(),
            ))
        }
    }

    #[gpui::test]
    fn long_paths_wrap_before_the_next_table_cell(cx: &mut TestAppContext) {
        for width in [530., 850.] {
            let window = cx.add_window(|_, _| PathTable(width));
            let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
            visual.run_until_parked();
            visual.refresh().unwrap();
            let cell = visual.debug_bounds("table-cell-1-0").unwrap();
            let next = visual.debug_bounds("table-cell-1-1").unwrap();
            let code = visual.debug_bounds("rich-code-0").unwrap();
            assert!(
                code.right() <= cell.right() && code.right() <= next.left(),
                "{width}: {code:?} overflows {cell:?}"
            );
            assert!(
                code.size.height > px(24.),
                "expected wrapped code, got {code:?}"
            );
        }
    }

    struct Heading;
    impl gpui::Render for Heading {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let tree =
                crate::markdown_model::parse_full("### 发版前提醒（当前未在 `main` 中的内容）");
            let Block::Heading { runs, .. } = &tree.blocks[0].block else {
                unreachable!()
            };
            // GPUI's test font advances by 0.6 em. Match 16px full-width glyphs.
            div().w(px(600.)).child(rich_inline(
                runs,
                "heading".into(),
                Tone::Normal,
                None,
                Instant::now(),
                0,
                16. / 0.6,
                None,
            ))
        }
    }

    #[gpui::test]
    fn exact_fit_cjk_around_inline_code_stays_on_one_line_at_fractional_zoom(
        cx: &mut TestAppContext,
    ) {
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| cx.new(|_| Heading))
                .unwrap()
        });
        window
            .update(cx, |_, window, cx| window.set_content_zoom(1.1, cx))
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.simulate_scale_factor_change(1.5);
        visual.run_until_parked();
        visual.refresh().unwrap();
        let before = visual.debug_bounds("rich-prose-0-0").unwrap();
        let code = visual.debug_bounds("rich-code-1").unwrap();
        let after = visual.debug_bounds("rich-prose-2-1").unwrap();
        for prose in [before, after] {
            assert_eq!(prose.top(), code.top(), "{prose:?} beside {code:?}");
            assert_eq!(prose.bottom(), code.bottom(), "{prose:?} beside {code:?}");
        }
    }

    #[test]
    fn inline_phrases_preserve_byte_offsets_and_streaming_words() {
        let text = "也就是说，完成了。” 次の文、確認。\nEnglish path/file.rs ";
        let parts: Vec<_> = inline_parts(text).collect();
        assert_eq!(parts[0], ("也就是说，", false));
        assert_eq!(parts[1], ("完成了。” ", true));
        assert_eq!(parts[2], ("次の文、", false));
        assert_eq!(
            parts.iter().map(|(part, _)| *part).collect::<String>(),
            text
        );
        assert_eq!(
            parts.iter().filter(|(_, last)| *last).count(),
            text.split_whitespace().count()
        );
        assert_eq!(
            inline_parts("plain words").collect::<Vec<_>>(),
            [("plain ", true), ("words", true)]
        );
    }

    struct Punctuated(bool);
    impl gpui::Render for Punctuated {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let runs = vec![
                InlineRun {
                    text: if self.0 {
                        "第一行有一段很长的话，"
                    } else {
                        "第一行有一段很长的话，第二段。"
                    }
                    .into(),
                    style: InlineStyle::default(),
                },
                InlineRun {
                    text: "x".into(),
                    style: InlineStyle {
                        code: true,
                        ..Default::default()
                    },
                },
                InlineRun {
                    text: "，再试，后面有更多的文字，测试换行。".into(),
                    style: InlineStyle::default(),
                },
            ];
            div()
                .w(px(if self.0 { 135. } else { 140. }))
                .child(rich_inline(
                    &runs,
                    "punctuated".into(),
                    Tone::Normal,
                    None,
                    Instant::now(),
                    0,
                    10. / 0.6,
                    None,
                ))
        }
    }

    #[gpui::test]
    fn chinese_phrases_share_lines_with_code_and_keep_closing_marks(cx: &mut TestAppContext) {
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| cx.new(|_| Punctuated(false)))
                .unwrap()
        });
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        for zoom in [1., 1.1] {
            window
                .update(visual, |_, w, cx| w.set_content_zoom(zoom, cx))
                .unwrap();
            visual.run_until_parked();
            visual.refresh().unwrap();
            let code = visual.debug_bounds("rich-code-1").unwrap();
            let punctuation = visual.debug_bounds("rich-prose-2-0").unwrap();
            assert_eq!(punctuation.top(), code.top());
            assert_eq!(
                visual.debug_bounds("rich-prose-0-1").unwrap().top(),
                code.top()
            );
            assert_eq!(
                visual.debug_bounds("rich-prose-2-1").unwrap().top(),
                code.top()
            );
        }
    }

    #[gpui::test]
    fn code_moves_with_its_comma_when_only_the_chip_would_fit(cx: &mut TestAppContext) {
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| cx.new(|_| Punctuated(true)))
                .unwrap()
        });
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        visual.refresh().unwrap();
        let code = visual.debug_bounds("rich-code-1").unwrap();
        assert!(code.top() > visual.debug_bounds("rich-prose-0-0").unwrap().top());
        assert_eq!(
            code.top(),
            visual.debug_bounds("rich-prose-2-0").unwrap().top()
        );
    }

    struct Fixture;
    impl gpui::Render for Fixture {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let runs = vec![
                InlineRun {
                    text: "メモには".into(),
                    style: InlineStyle::default(),
                },
                InlineRun {
                    text: "example".into(),
                    style: InlineStyle {
                        code: true,
                        ..Default::default()
                    },
                },
                InlineRun {
                    text: "午後は近所を散歩してから部屋に戻り夕方まで穏やかな時間を過ごしました"
                        .repeat(4),
                    style: InlineStyle::default(),
                },
            ];
            div()
                .w(px(220.))
                .debug_selector(|| "rich-wrap".into())
                .child(rich_inline(
                    &runs,
                    "fixture".into(),
                    Tone::Normal,
                    None,
                    Instant::now(),
                    0,
                    14.,
                    None,
                ))
        }
    }
    #[gpui::test]
    fn cjk_prose_with_inline_code_wraps_within_column(cx: &mut TestAppContext) {
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| cx.new(|_| Fixture))
                .unwrap()
        });
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        visual.refresh().unwrap();
        let bounds = visual.debug_bounds("rich-wrap").unwrap();
        let prose = visual.debug_bounds("rich-prose-2-0").unwrap();
        assert!(
            prose.right() <= bounds.right(),
            "prose {prose:?} exceeds {bounds:?}"
        );
        assert!(
            prose.size.height > px(24.),
            "long prose did not wrap: {prose:?}"
        );
    }

    #[gpui::test]
    fn uax14_wrapping_and_truncation_avoid_prohibited_cjk_punctuation_breaks(
        cx: &mut TestAppContext,
    ) {
        let text = "用过这个功能的用户升级以后登录仍然可能失败，因为目录里的 auth.json 还是硬链接，所以需要先删除旧文件再重新登录一次，然后运行 codex login status 确认账号已经恢复正常，最后重启应用即可。";
        let closing = [
            '，', '。', '）', '！', '？', '、', '：', '；', '”', '」', '》',
        ];
        let opening = ['（', '“', '「', '《'];

        cx.update(|cx| {
            let text_system = cx.text_system();
            let font_id = text_system.resolve_font(&gpui::font(".SystemUIFont"));
            let font_size = px(14.);

            // 1. LineWrapper::wrap_line across a range of column widths.
            let mut wrapper = text_system.line_wrapper(gpui::font(".SystemUIFont"), font_size);
            for width_px in (96..=420).step_by(12) {
                let boundaries: Vec<usize> = wrapper
                    .wrap_line(
                        &[gpui::LineFragment::text(text)],
                        px(width_px as f32),
                        gpui::IndentAdjustment::NoIndent,
                    )
                    .map(|b| b.ix)
                    .collect();
                assert!(!boundaries.is_empty(), "expected wrapping at {width_px}px");
                let mut start = 0;
                for &end in boundaries.iter().chain(std::iter::once(&text.len())) {
                    let line = &text[start..end];
                    if let Some(first) = line.chars().next() {
                        assert!(
                            !closing.contains(&first),
                            "wrap_line width={width_px}: line starts with {first:?}: {line:?}"
                        );
                    }
                    if end < text.len()
                        && let Some(last) = line.chars().next_back()
                    {
                        assert!(
                            !opening.contains(&last),
                            "wrap_line width={width_px}: line ends with {last:?}: {line:?}"
                        );
                    }
                    start = end;
                }
            }

            // 2. LineLayout::compute_wrap_boundaries via WindowTextSystem::shape_text.
            let window_text = gpui::WindowTextSystem::new(text_system.clone());
            let run = gpui::TextRun {
                len: text.len(),
                font: gpui::font(".SystemUIFont"),
                color: gpui::black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            for width_px in (96..=420).step_by(12) {
                let shaped = window_text
                    .shape_text(
                        text.into(),
                        font_size,
                        std::slice::from_ref(&run),
                        Some(px(width_px as f32)),
                        None,
                    )
                    .unwrap();
                assert_eq!(shaped.len(), 1);
                let wrapped = &shaped[0];
                let mut start = 0usize;
                let mut cut_indices: Vec<usize> = wrapped
                    .wrap_boundaries
                    .iter()
                    .map(|b| wrapped.unwrapped_layout.runs[b.run_ix].glyphs[b.glyph_ix].index)
                    .collect();
                cut_indices.push(text.len());
                for end in cut_indices {
                    let line = &text[start..end];
                    if let Some(first) = line.chars().next() {
                        assert!(
                            !closing.contains(&first),
                            "layout width={width_px}: line starts with {first:?}: {line:?}"
                        );
                    }
                    if end < text.len()
                        && let Some(last) = line.chars().next_back()
                    {
                        assert!(
                            !opening.contains(&last),
                            "layout width={width_px}: line ends with {last:?}: {line:?}"
                        );
                    }
                    start = end;
                }
            }

            // 3. Opening brackets and quotes stay attached to the following word.
            let quoted = "测试（括号内容）与“引用内容”以及长路径 https://example.com/a/b/c/d/e";
            let quoted_run = gpui::TextRun {
                len: quoted.len(),
                font: gpui::font(".SystemUIFont"),
                color: gpui::black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            for width_px in (84..=240).step_by(8) {
                let shaped = window_text
                    .shape_text(
                        quoted.into(),
                        font_size,
                        std::slice::from_ref(&quoted_run),
                        Some(px(width_px as f32)),
                        None,
                    )
                    .unwrap();
                let wrapped = &shaped[0];
                let mut start = 0usize;
                let mut cut_indices: Vec<usize> = wrapped
                    .wrap_boundaries
                    .iter()
                    .map(|b| wrapped.unwrapped_layout.runs[b.run_ix].glyphs[b.glyph_ix].index)
                    .collect();
                cut_indices.push(quoted.len());
                for end in cut_indices {
                    let line = &quoted[start..end];
                    if let Some(first) = line.chars().next() {
                        assert!(
                            !closing.contains(&first),
                            "quoted width={width_px}: line starts with {first:?}: {line:?}"
                        );
                    }
                    if end < quoted.len()
                        && let Some(last) = line.chars().next_back()
                    {
                        assert!(
                            !opening.contains(&last),
                            "quoted width={width_px}: line ends with {last:?}: {line:?}"
                        );
                    }
                    start = end;
                }
            }

            // 4. Multiline truncation with ellipsis preserves UAX 14 wrapping.
            let (truncated, _) = wrapper.truncate_wrapped_line(
                text.into(),
                px(160.),
                3,
                "…",
                std::slice::from_ref(&run),
                gpui::TruncateFrom::End,
            );
            assert!(truncated.ends_with('…'), "expected ellipsis: {truncated:?}");
            assert!(truncated.len() < text.len());
            let _ = font_id;
        });
    }
}
