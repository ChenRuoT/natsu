//! The editor shares native selection/IME handling with Input and retains glyph
//! runs for visible lines. Scroll position is independent of the caret.
use super::*;
use crate::{
    editor_analysis::Analysis,
    editor_scrollbar::{Metrics, WIDTH},
};
use gpui::{AnyElement, Task};
use natsu_core::i18n::tr;
use std::{cell::Cell, sync::Arc};

const TOP_PADDING: f32 = 8.;
const BOTTOM_PADDING: f32 = 32.;

#[derive(Clone)]
struct MarkerHit {
    bounds: Bounds<Pixels>,
    pos: usize,
    diagnostic: bool,
    message: String,
}

/// Earlier or later texts, with their selection.
type Steps = Vec<(SharedString, Range<usize>)>;
#[derive(Default)]
pub(super) struct History {
    undo: Steps,
    redo: Steps,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum DirtyLayout {
    Clean,
    Rows(Range<usize>),
    Full,
}

#[derive(Clone, Copy)]
struct FontWidthBounds {
    font_size: f32,
    ascii: f32,
    tab: f32,
    wide: f32,
}

struct CodeSnapshot {
    offsets: Arc<Vec<usize>>,
    folded: Arc<Vec<crate::editor_analysis::Fold>>,
    analysis: Arc<Analysis>,
    search_matches: Arc<Vec<Range<usize>>>,
    diff: bool,
}

impl CodeSnapshot {
    fn fold_at(&self, row: usize) -> Option<&crate::editor_analysis::Fold> {
        fold_at_row(&self.offsets, &self.folded, row)
    }
    fn display_offset(&self, row: usize, at: usize) -> usize {
        display_offset_for_row(&self.offsets, &self.folded, row, at)
    }
    fn source_end(&self, row: usize, len: usize) -> usize {
        source_end_for_row(&self.offsets, &self.folded, row, len)
    }
    fn gutter(&self) -> f32 {
        gutter_width(self.offsets.len(), self.diff)
    }
}

fn row_for_offset(offsets: &[usize], offset: usize) -> usize {
    offsets
        .partition_point(|start| *start <= offset)
        .saturating_sub(1)
}

fn fold_at_row<'a>(
    offsets: &[usize],
    folded: &'a [crate::editor_analysis::Fold],
    row: usize,
) -> Option<&'a crate::editor_analysis::Fold> {
    if folded.is_empty() {
        return None;
    }
    let start = offsets[row];
    let end = offsets.get(row + 1).copied().unwrap_or(usize::MAX);
    let idx = folded.partition_point(|f| f.from < start);
    folded.get(idx).filter(|f| f.from < end)
}

fn display_offset_for_row(
    offsets: &[usize],
    folded: &[crate::editor_analysis::Fold],
    row: usize,
    at: usize,
) -> usize {
    let start = offsets[row];
    if let Some(f) = fold_at_row(offsets, folded, row) {
        if at >= f.to {
            return f.from - start + "…".len() + at - f.to;
        }
        if at > f.from {
            return f.from - start;
        }
    }
    at.saturating_sub(start)
}

fn source_end_for_row(
    offsets: &[usize],
    folded: &[crate::editor_analysis::Fold],
    row: usize,
    len: usize,
) -> usize {
    let row = fold_at_row(offsets, folded, row).map_or(row, |f| row_for_offset(offsets, f.to));
    offsets.get(row + 1).map_or(len, |s| s - 1)
}

fn gutter_width(line_count: usize, diff: bool) -> f32 {
    let digits = line_count.to_string().len() as f32;
    if diff {
        4. + 12. + digits * 7.5 + 5. + 16. + 1. + 6.
    } else {
        4. + (digits * 7.5 + 12.).max(36.) + 12. + 1. + 6.
    }
}

pub(super) struct Code {
    hovered_change: Option<usize>,
    can_stage: bool,
    suppress_completion: bool,
    diff: bool,
    deleted_rows: Vec<(f32, f32, String, usize, Vec<crate::editor_analysis::Token>)>,
    deleted_sources: Vec<(usize, usize)>,
    deleted_height_cache: std::collections::HashMap<String, Vec<f32>>,
    deleted_dirty: bool,
    path: String,
    completions: Vec<crate::editor_analysis::Completion>,
    completion_index: usize,
    completion_task: Option<Task<()>>,
    completion_source: Option<(SharedString, usize)>,
    folded: Arc<Vec<crate::editor_analysis::Fold>>,
    search_matches: Arc<Vec<Range<usize>>>,
    offsets: Arc<Vec<usize>>,
    row_heights: Vec<f32>,
    dirty: DirtyLayout,
    width_bounds: Option<FontWidthBounds>,
    visible: Vec<(usize, WrappedLine)>,
    reveal: bool,
    max_width: Pixels,
    undo: Steps,
    redo: Steps,
    wrap: bool,
    layout_width: Option<Pixels>,
    tops: Arc<Vec<f32>>,
    analysis: Arc<Analysis>,
    /// The buffer as of the last change, which `analysis` offsets follow.
    text: SharedString,
    rail: Option<Bounds<Pixels>>,
    drag_offset: Option<f32>,
    hovered: bool,
    markers: Vec<MarkerHit>,
    hovered_marker: Option<usize>,
    affinity: Cell<Option<(usize, bool)>>,
    #[cfg(test)]
    layout_shape_calls: Cell<usize>,
    #[cfg(test)]
    full_layout_passes: Cell<usize>,
}
impl Code {
    fn new() -> Self {
        Self {
            hovered_change: None,
            can_stage: false,
            suppress_completion: false,
            diff: false,
            deleted_rows: Vec::new(),
            deleted_sources: Vec::new(),
            deleted_height_cache: std::collections::HashMap::new(),
            deleted_dirty: true,
            path: String::new(),
            completions: Vec::new(),
            completion_index: 0,
            completion_task: None,
            completion_source: None,
            folded: Arc::new(Vec::new()),
            search_matches: Arc::new(Vec::new()),
            offsets: Arc::new(vec![0]),
            row_heights: vec![20.],
            dirty: DirtyLayout::Full,
            width_bounds: None,
            visible: Vec::new(),
            reveal: true,
            max_width: px(0.),
            undo: Vec::new(),
            redo: Vec::new(),
            wrap: true,
            layout_width: None,
            tops: Arc::new(vec![TOP_PADDING, TOP_PADDING + 20.]),
            analysis: Arc::new(Analysis::default()),
            text: SharedString::default(),
            rail: None,
            drag_offset: None,
            hovered: false,
            markers: Vec::new(),
            hovered_marker: None,
            affinity: Cell::new(None),
            #[cfg(test)]
            layout_shape_calls: Cell::new(0),
            #[cfg(test)]
            full_layout_passes: Cell::new(0),
        }
    }
    fn snapshot(&self) -> CodeSnapshot {
        CodeSnapshot {
            offsets: Arc::clone(&self.offsets),
            folded: Arc::clone(&self.folded),
            analysis: Arc::clone(&self.analysis),
            search_matches: Arc::clone(&self.search_matches),
            diff: self.diff,
        }
    }
    fn mark_dirty_full(&mut self) {
        self.dirty = DirtyLayout::Full;
        if self.diff {
            self.deleted_dirty = true;
        }
    }
    fn mark_dirty_rows(&mut self, range: Range<usize>) {
        if range.is_empty() {
            return;
        }
        self.dirty = match &self.dirty {
            DirtyLayout::Full => DirtyLayout::Full,
            DirtyLayout::Clean => DirtyLayout::Rows(range),
            DirtyLayout::Rows(prev) => {
                DirtyLayout::Rows(prev.start.min(range.start)..prev.end.max(range.end))
            }
        };
    }
    fn row(&self, offset: usize) -> usize {
        row_for_offset(&self.offsets, offset)
    }
    fn fold_at(&self, row: usize) -> Option<&crate::editor_analysis::Fold> {
        fold_at_row(&self.offsets, &self.folded, row)
    }
    fn hidden(&self, row: usize) -> bool {
        if self.folded.is_empty() {
            return false;
        }
        let start = self.offsets[row];
        let idx = self.folded.partition_point(|f| f.from < start);
        self.folded[..idx].iter().rev().any(|f| start <= f.to)
    }
    fn display_row(&self, at: usize) -> usize {
        let row = self.row(at);
        if self.folded.is_empty() {
            return row;
        }
        let start = self.offsets[row];
        let idx = self.folded.partition_point(|f| f.from < start);
        self.folded[..idx]
            .iter()
            .find(|f| start <= f.to)
            .map_or(row, |f| self.row(f.from))
    }
    fn display_offset(&self, row: usize, at: usize) -> usize {
        display_offset_for_row(&self.offsets, &self.folded, row, at)
    }
    fn source_offset(&self, row: usize, at: usize) -> usize {
        let start = self.offsets[row];
        if let Some(f) = self.fold_at(row) {
            let prefix = f.from - start;
            if at > prefix {
                return f.to + at.saturating_sub(prefix + "…".len());
            }
        }
        start + at
    }
    fn source_end(&self, row: usize, len: usize) -> usize {
        source_end_for_row(&self.offsets, &self.folded, row, len)
    }
    fn gutter(&self) -> f32 {
        gutter_width(self.offsets.len(), self.diff)
    }
    fn top(&self, row: usize, line_height: f32) -> f32 {
        self.tops
            .get(row)
            .copied()
            .unwrap_or(TOP_PADDING + row as f32 * line_height)
    }
    fn total(&self) -> f32 {
        self.tops.last().copied().unwrap_or(TOP_PADDING) + BOTTOM_PADDING
    }
    fn row_at_y(&self, y: f32) -> usize {
        self.tops
            .partition_point(|top| *top <= y)
            .saturating_sub(1)
            .min(self.offsets.len() - 1)
    }
}
impl Input {
    pub(crate) fn editor(cx: &mut Context<Self>) -> Self {
        let mut input = Self::new(cx);
        input.code = Some(Code::new());
        input.code.as_mut().unwrap().wrap = cx
            .try_global::<crate::settings::Preferences>()
            .is_none_or(|p| p.file_word_wrap);
        input.label = super::LocalizedText::Key("File editor");
        input.placeholder = super::LocalizedText::Custom("".into());
        input.font_size = 12.5;
        input.line_height = 20.;
        input.secondary_submit = true;
        input
    }
    pub(crate) fn set_editor_diff(&mut self, diff: bool, can_stage: bool) {
        if let Some(code) = &mut self.code {
            code.can_stage = can_stage;
        }
        if let Some(code) = &mut self.code
            && code.diff != diff
        {
            code.diff = diff;
            code.layout_width = None;
            code.dirty = DirtyLayout::Full;
            code.deleted_dirty = true;
            if !diff {
                code.deleted_rows.clear();
                code.deleted_sources.clear();
                code.deleted_height_cache.clear();
            }
        }
    }
    pub(crate) fn set_editor_path(&mut self, path: String) {
        if let Some(code) = &mut self.code {
            code.path = path;
        }
    }
    pub(crate) fn selection_range(&self) -> Range<usize> {
        self.selection.clone()
    }
    pub(crate) fn replace_bytes(
        &mut self,
        range: Range<usize>,
        text: &str,
        cursor: usize,
        cx: &mut Context<Self>,
    ) {
        if self.read_only || self.is_composing() || !self.accept_code_edit(&range, text, cx) {
            return;
        }
        self.record_undo();
        self.map_code_folds(&range, text.len());
        self.content = format!(
            "{}{}{}",
            &self.content[..range.start],
            text,
            &self.content[range.end..]
        )
        .into();
        let at = range.start + cursor.min(text.len());
        self.selection = at..at;
        self.reversed = false;
        self.code_edited(range, text);
        if let Some(code) = &mut self.code {
            code.suppress_completion = true;
        }
        cx.emit(Changed);
        cx.notify();
    }
    pub(super) fn unfold_range(&mut self, range: &Range<usize>) {
        if let Some(code) = &mut self.code {
            if code.folded.is_empty() {
                return;
            }
            let mut dirty_range: Option<Range<usize>> = None;
            let offsets = Arc::clone(&code.offsets);
            Arc::make_mut(&mut code.folded).retain(|f| {
                let keep = !(range.start > f.from && range.start < f.to
                    || range.end > f.from && range.end < f.to);
                if !keep {
                    let from_row = row_for_offset(&offsets, f.from);
                    let to_row = row_for_offset(&offsets, f.to) + 1;
                    dirty_range = Some(match dirty_range.take() {
                        Some(prev) => prev.start.min(from_row)..prev.end.max(to_row),
                        None => from_row..to_row,
                    });
                }
                keep
            });
            if let Some(dirty_range) = dirty_range {
                code.mark_dirty_rows(dirty_range);
                if code.diff {
                    code.deleted_dirty = true;
                }
            }
        }
    }
    pub(crate) fn set_search_matches(
        &mut self,
        mut matches: Vec<Range<usize>>,
        cx: &mut Context<Self>,
    ) {
        if let Some(code) = &mut self.code {
            if !matches.is_sorted_by_key(|r| r.start) {
                matches.sort_by_key(|r| r.start);
            }
            code.search_matches = Arc::new(matches);
        }
        cx.notify();
    }
    pub(crate) fn schedule_completion(&mut self, explicit: bool, cx: &mut Context<Self>) {
        if self.is_composing() || !self.selection.is_empty() {
            return;
        }
        let at = self.cursor();
        if !explicit
            && !self.content[..at]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.')
        {
            return;
        }
        let Some(code) = &mut self.code else {
            return;
        };
        if !explicit && std::mem::take(&mut code.suppress_completion) {
            return;
        }
        let source = self.content.clone();
        let path = code.path.clone();
        code.completion_source = Some((source.clone(), at));
        code.completion_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(if explicit {
                    0
                } else {
                    100
                }))
                .await;
            let text = source.clone();
            let result = cx
                .background_executor()
                .spawn(async move { crate::editor_analysis::complete(&path, &text, at, explicit) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.content == source
                    && this.cursor() == at
                    && !this.is_composing()
                    && let Some(code) = &mut this.code
                    && code.completion_source.as_ref() == Some(&(source, at))
                {
                    code.completions = result.unwrap_or_default();
                    code.completion_index = 0;
                    cx.notify();
                }
            });
        }));
    }
    pub(super) fn clear_completion(&mut self) {
        if let Some(code) = &mut self.code {
            code.completions.clear();
            code.completion_task = None;
            code.completion_source = None;
        }
    }
    pub(super) fn start_completion(
        &mut self,
        _: &Complete,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.schedule_completion(true, cx);
    }
    pub(super) fn accept_completion(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(code) = &self.code else {
            return false;
        };
        if self.is_composing()
            || code.completion_source.as_ref() != Some(&(self.content.clone(), self.cursor()))
        {
            return false;
        }
        let Some(option) = code.completions.get(code.completion_index).cloned() else {
            return false;
        };
        self.replace_bytes(option.from..option.to, &option.insert, option.cursor, cx);
        true
    }
    pub(super) fn completion_step(&mut self, backwards: bool, cx: &mut Context<Self>) -> bool {
        let Some(code) = &mut self.code else {
            return false;
        };
        if code.completions.is_empty() {
            return false;
        }
        code.completion_index = (code.completion_index
            + code.completions.len()
            + if backwards {
                code.completions.len() - 1
            } else {
                1
            })
            % code.completions.len();
        cx.notify();
        true
    }
    pub(super) fn dismiss_completion(
        &mut self,
        _: &DismissCompletion,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(code) = &mut self.code else {
            cx.propagate();
            return;
        };
        if code.completions.is_empty() && code.completion_task.is_none() {
            cx.propagate();
            return;
        }
        code.completions.clear();
        code.completion_task = None;
        code.completion_source = None;
        cx.notify();
    }
    fn expand_emmet(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(code) = &self.code else {
            return false;
        };
        let path = code.path.clone();
        // Expansion is requested explicitly with Tab. The same bounded worker
        // service is used here, and stale results never replace newer typing.
        let source = self.content.clone();
        let at = self.cursor();
        if !matches!(
            std::path::Path::new(&path)
                .extension()
                .and_then(|s| s.to_str()),
            Some("html" | "htm" | "jsx" | "tsx" | "md" | "mdx" | "markdown")
        ) {
            return false;
        }
        let token = source[..at].split_whitespace().last().unwrap_or("");
        if token.is_empty() || token.contains(['<', '=', ';', '"', '\'']) {
            return false;
        }
        cx.spawn(async move |this, cx| {
            let text = source.clone();
            let result = cx
                .background_executor()
                .spawn(async move { crate::editor_analysis::emmet(&path, &text, at) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.content == source && this.cursor() == at && !this.is_composing() {
                    if let Ok(Some(result)) = result {
                        this.replace_bytes(0..source.len(), &result.formatted, result.cursor, cx);
                    } else {
                        this.replace_bytes(at..at, "  ", 2, cx);
                    }
                }
            });
        })
        .detach();
        true
    }
    pub(super) fn completion_popup(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let code = self.code.as_ref()?;
        if code.completions.is_empty()
            || code.completion_source.as_ref() != Some(&(self.content.clone(), self.cursor()))
        {
            return None;
        }
        let p = self.code_position(self.cursor());
        let gutter = code.gutter();
        let height = (code.completions.len().min(10) as f32 * 22.).min(240.);
        let viewport = self.bounds.map_or(400., |b| b.size.height.as_f32());
        let y = (p.y - self.scroll_y).as_f32();
        let top = if y + self.line_height + height > viewport {
            (y - height).max(0.)
        } else {
            y + self.line_height
        };
        let first = code.completion_index.saturating_sub(9);
        let viewport_width = self.bounds.map_or(400., |b| b.size.width.as_f32() + gutter);
        let width = code
            .completions
            .iter()
            .map(|o| (o.label.chars().count() + o.detail.chars().count()) as f32 * 7.2 + 44.)
            .fold(180., f32::max)
            .min(400.)
            .min((viewport_width - 8.).max(1.));
        let left = (gutter + (p.x - self.scroll_x).as_f32())
            .clamp(4., (viewport_width - width - 4.).max(4.));
        Some(
            div()
                .id("editor-completions")
                .role(Role::List)
                .aria_label(tr("Autocomplete"))
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(width))
                .rounded(px(6.))
                .border_1()
                .border_color(crate::theme::content(0.12))
                .bg(crate::theme::shell_fill().opacity(1.))
                .shadow_md()
                .overflow_hidden()
                .py_1()
                .children(
                    code.completions
                        .iter()
                        .enumerate()
                        .skip(first)
                        .take(10)
                        .map(|(n, option)| {
                            div()
                                .id(("completion", n))
                                .role(Role::ListItem)
                                .aria_label(option.label.clone())
                                .px_2()
                                .h(px(22.))
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_size(px(12.))
                                .text_color(crate::theme::content(1.))
                                .when(n == code.completion_index, |d| {
                                    d.bg(crate::theme::accent_color().opacity(0.25))
                                })
                                .child(div().text_color(crate::theme::content(0.5)).child(
                                    match option.kind.as_str() {
                                        "function" => "ƒ",
                                        "keyword" => "k",
                                        "variable" => "v",
                                        _ => "·",
                                    },
                                ))
                                .child(option.label.clone())
                                .child(div().flex_1())
                                .child(
                                    div()
                                        .text_color(crate::theme::content(0.5))
                                        .child(option.detail.clone()),
                                )
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .tab_index(0)
                                .focus_visible(crate::theme::focus_ring)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(code) = &mut this.code {
                                        code.completion_index = n;
                                    }
                                    this.accept_completion(cx);
                                }))
                        }),
                )
                .into_any_element(),
        )
    }
    fn toggle_fold_row(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(code) = &mut self.code else {
            return;
        };
        let affected = if let Some(n) = code.folded.iter().position(|f| code.row(f.from) == row) {
            let fold = Arc::make_mut(&mut code.folded).remove(n);
            Some(code.row(fold.from)..code.row(fold.to) + 1)
        } else {
            let start = code.offsets[row];
            let end = code.offsets.get(row + 1).copied().unwrap_or(usize::MAX);
            let idx = code.analysis.folds.partition_point(|f| f.from < start);
            if let Some(fold) = code
                .analysis
                .folds
                .get(idx)
                .filter(|f| f.from < end)
                .cloned()
            {
                if self.selection.end > fold.from && self.selection.start < fold.to {
                    self.selection = fold.from..fold.from;
                }
                let range = code.row(fold.from)..code.row(fold.to) + 1;
                let folded = Arc::make_mut(&mut code.folded);
                let insert_at = folded.partition_point(|f| f.from < fold.from);
                folded.insert(insert_at, fold);
                Some(range)
            } else {
                None
            }
        };
        if let Some(range) = affected {
            code.mark_dirty_rows(range);
            if code.diff {
                code.deleted_dirty = true;
            }
        }
        cx.notify();
    }
    pub(super) fn fold(&mut self, _: &FoldCode, _: &mut Window, cx: &mut Context<Self>) {
        let Some(code) = &self.code else {
            cx.propagate();
            return;
        };
        let row = code.row(self.cursor());
        if code.fold_at(row).is_none() {
            self.toggle_fold_row(row, cx);
        }
    }
    pub(super) fn unfold(&mut self, _: &UnfoldCode, _: &mut Window, cx: &mut Context<Self>) {
        let Some(code) = &self.code else {
            cx.propagate();
            return;
        };
        let row = code.display_row(self.cursor());
        if code.fold_at(row).is_some() {
            self.toggle_fold_row(row, cx);
        }
    }
    pub(super) fn fold_all(&mut self, _: &FoldAll, _: &mut Window, cx: &mut Context<Self>) {
        let Some(code) = &mut self.code else {
            cx.propagate();
            return;
        };
        let mut next = code.analysis.folds.clone();
        next.sort_by_key(|f| f.from);
        let mut end = 0;
        next.retain(|f| {
            if f.from < end {
                false
            } else {
                end = f.to;
                true
            }
        });
        if *code.folded != next {
            code.folded = Arc::new(next);
            code.mark_dirty_full();
        }
        self.selection = 0..0;
        cx.notify();
    }
    pub(super) fn unfold_all(&mut self, _: &UnfoldAll, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(code) = &mut self.code {
            if !code.folded.is_empty() {
                Arc::make_mut(&mut code.folded).clear();
                code.mark_dirty_full();
            }
            cx.notify();
        }
    }
    pub(super) fn code_fold_down(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) -> bool {
        let (Some(code), Some(bounds)) = (&self.code, self.bounds) else {
            return false;
        };
        if e.position.x < bounds.left() - px(14.)
            || e.position.x >= bounds.left()
            || e.position.y < bounds.top()
            || e.position.y > bounds.bottom()
        {
            return false;
        }
        let row = code.row_at_y((e.position.y - bounds.top() + self.scroll_y).as_f32());
        self.toggle_fold_row(row, cx);
        true
    }
    pub(crate) fn word_wrap(&self) -> bool {
        self.code.as_ref().is_some_and(|c| c.wrap)
    }
    pub(super) fn code_rail_hovered(&self) -> bool {
        self.code
            .as_ref()
            .is_some_and(|code| code.hovered || code.drag_offset.is_some())
    }
    pub(crate) fn editor_analysis(&self) -> &Analysis {
        &self.code.as_ref().unwrap().analysis
    }
    pub(crate) fn set_word_wrap(&mut self, wrap: bool, cx: &mut Context<Self>) {
        if let Some(code) = &mut self.code
            && code.wrap != wrap
        {
            code.wrap = wrap;
            code.layout_width = None;
            code.dirty = DirtyLayout::Full;
            code.deleted_dirty = true;
            code.deleted_height_cache.clear();
            code.reveal = true;
            if wrap {
                self.scroll_x = px(0.);
            }
            cx.notify();
        }
    }
    pub(crate) fn set_editor_analysis(&mut self, mut analysis: Analysis, cx: &mut Context<Self>) {
        if let Some(code) = &mut self.code {
            if !analysis.folds.is_sorted_by_key(|f| f.from) {
                analysis.folds.sort_by_key(|f| f.from);
            }
            if !analysis.changes.is_sorted_by_key(|c| c.from) {
                analysis.changes.sort_by_key(|c| c.from);
            }
            let mut folded_dirty: Option<Range<usize>> = None;
            if !code.folded.is_empty() {
                let offsets = Arc::clone(&code.offsets);
                Arc::make_mut(&mut code.folded).retain(|fold| {
                    let keep = analysis.folds.contains(fold);
                    if !keep {
                        let from_row = row_for_offset(&offsets, fold.from);
                        let to_row = row_for_offset(&offsets, fold.to) + 1;
                        folded_dirty = Some(match folded_dirty.take() {
                            Some(prev) => prev.start.min(from_row)..prev.end.max(to_row),
                            None => from_row..to_row,
                        });
                    }
                    keep
                });
            }
            let changes_changed =
                code.diff && !deletion_changes_equal(&code.analysis.changes, &analysis.changes);
            code.analysis = Arc::new(analysis);
            if let Some(range) = folded_dirty {
                code.mark_dirty_rows(range);
                if code.diff {
                    code.deleted_dirty = true;
                }
            }
            if changes_changed {
                code.deleted_dirty = true;
            }
            cx.notify();
        }
    }
    pub(crate) fn cursor_location(&self) -> (usize, usize) {
        let at = self.cursor();
        let row = self.code.as_ref().map_or(0, |c| c.row(at));
        let start = self.code.as_ref().map_or(0, |c| c.offsets[row]);
        (row + 1, self.content[start..at].chars().count() + 1)
    }
    pub(crate) fn editor_line_count(&self) -> usize {
        self.code.as_ref().map_or(1, |code| code.offsets.len())
    }
    pub(crate) fn reload_file(
        &mut self,
        text: String,
        preserve_viewport: bool,
        cx: &mut Context<Self>,
    ) {
        let selection = self.selection.clone();
        let scroll = point(self.scroll_x, self.scroll_y);
        self.set_text(text, cx);
        self.reset_editor_history();
        if preserve_viewport {
            let clamp = |at: usize| {
                let mut at = at.min(self.content.len());
                while !self.content.is_char_boundary(at) {
                    at -= 1;
                }
                at
            };
            self.selection = clamp(selection.start)..clamp(selection.end);
            self.scroll_x = scroll.x;
            self.scroll_y = scroll.y;
            if let Some(code) = &mut self.code {
                code.reveal = false;
            }
        } else {
            self.select_range(0..0, cx);
        }
    }
    pub(crate) fn reset_editor_history(&mut self) {
        if let Some(code) = &mut self.code {
            code.undo.clear();
            code.redo.clear();
        }
    }
    pub(super) fn accept_code_edit(
        &self,
        range: &Range<usize>,
        text: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        use natsu_core::files::document::{MAX_LINE_BYTES, MAX_TEXT_BYTES};
        if self.content.len() - range.len() + text.len() > MAX_TEXT_BYTES {
            cx.emit(Rejected(tr("Edit exceeds the 2 MB file limit.")));
            return false;
        }
        let start = self.content[..range.start].rfind('\n').map_or(0, |n| n + 1);
        let end = self.content[range.end..]
            .find('\n')
            .map_or(self.content.len(), |n| range.end + n);
        let changed = format!(
            "{}{}{}",
            &self.content[start..range.start],
            text,
            &self.content[range.end..end]
        );
        if changed.split('\n').any(|line| line.len() > MAX_LINE_BYTES) {
            cx.emit(Rejected(tr("Edit exceeds the 16 KB line limit.")));
            return false;
        }
        true
    }
    pub(super) fn map_code_folds(&mut self, range: &Range<usize>, inserted: usize) {
        if let Some(code) = &mut self.code {
            if code.folded.is_empty() {
                return;
            }
            let mut removed = false;
            Arc::make_mut(&mut code.folded).retain_mut(|f| {
                if range.end <= f.from {
                    f.from = f.from + inserted - range.len();
                    f.to = f.to + inserted - range.len();
                    true
                } else if range.start >= f.to {
                    true
                } else {
                    removed = true;
                    false
                }
            });
            if removed {
                code.mark_dirty_full();
            }
        }
    }
    pub(super) fn clear_folds(&mut self) {
        if let Some(code) = &mut self.code
            && !code.folded.is_empty()
        {
            Arc::make_mut(&mut code.folded).clear();
            code.mark_dirty_full();
        }
    }
    pub(super) fn folded_boundary(&self, at: usize, backwards: bool) -> Option<usize> {
        self.code.as_ref()?.folded.iter().find_map(|f| {
            if backwards && at == f.to {
                Some(f.from)
            } else if !backwards && at == f.from {
                Some(f.to)
            } else {
                None
            }
        })
    }
    pub(super) fn code_changed(&mut self) {
        self.annotation_notes = Default::default();
        if let Some(code) = &mut self.code {
            code.completions.clear();
            code.completion_task = None;
            code.completion_source = None;
            code.deleted_rows.clear();
            code.deleted_sources.clear();
            code.deleted_dirty = true;
            code.hovered_change = None;
            let offsets: Vec<usize> = std::iter::once(0)
                .chain(self.content.match_indices('\n').map(|(at, _)| at + 1))
                .collect();
            let count = offsets.len();
            code.offsets = Arc::new(offsets);
            code.row_heights = vec![self.line_height; count];
            code.visible.clear();
            code.reveal = true;
            code.max_width = px(0.);
            code.layout_width = None;
            code.dirty = DirtyLayout::Full;
            code.tops = Arc::new(
                (0..=count)
                    .map(|row| TOP_PADDING + row as f32 * self.line_height)
                    .collect(),
            );
            // Carry the last results through the edit until fresh analysis
            // lands; clearing them would flash the whole buffer uncoloured.
            let previous = std::mem::replace(&mut code.text, self.content.clone());
            if let Some(edit) = crate::editor_analysis::Edit::between(&previous, &self.content) {
                code.analysis = Arc::new(code.analysis.remapped(edit));
            }
            code.markers.clear();
            code.affinity.set(None);
        }
    }
    pub(super) fn code_edited(&mut self, range: Range<usize>, inserted: &str) {
        self.annotation_notes
            .edited(range.clone(), inserted.len(), &self.content);
        if let Some(code) = &mut self.code {
            code.completions.clear();
            code.completion_task = None;
            code.completion_source = None;
            code.hovered_change = None;
            // Formatting and Emmet replace the whole document. Only the text
            // that differs is dirty; the rest keeps its rows and highlighting.
            let (range, inserted) = match code.text.get(range.clone()) {
                Some(old) => match crate::editor_analysis::Edit::between(old, inserted) {
                    Some(edit) => (
                        range.start + edit.start..range.start + edit.old_end,
                        &inserted[edit.start..edit.new_end],
                    ),
                    None => (range.start..range.start, ""),
                },
                None => (range, inserted),
            };
            let start_row = code.row(range.start);
            let end_row = code.row(range.end);
            let display_start = code.display_row(range.start);
            let removed_rows = end_row - start_row;
            let new_line_starts: Vec<usize> = inserted
                .match_indices('\n')
                .map(|(at, _)| range.start + at + 1)
                .collect();
            let added_rows = new_line_starts.len();
            let row_delta = added_rows as isize - removed_rows as isize;
            let byte_delta = inserted.len() as isize - range.len() as isize;
            {
                let offsets = Arc::make_mut(&mut code.offsets);
                if added_rows != 0 || removed_rows != 0 {
                    offsets.splice((start_row + 1)..(end_row + 1), new_line_starts);
                }
                if byte_delta != 0 {
                    let tail = start_row + 1 + added_rows;
                    for offset in &mut offsets[tail..] {
                        *offset = (*offset as isize + byte_delta) as usize;
                    }
                }
            }
            if added_rows != 0 || removed_rows != 0 {
                code.row_heights.splice(
                    (start_row + 1)..(end_row + 1),
                    std::iter::repeat_n(self.line_height, added_rows),
                );
                let tops = Arc::make_mut(&mut code.tops);
                let base_top = tops[start_row];
                let old_after = tops[end_row + 1];
                let new_after = base_top + (added_rows + 1) as f32 * self.line_height;
                let dy = new_after - old_after;
                tops.splice(
                    (start_row + 1)..(end_row + 1),
                    (1..=added_rows).map(|k| base_top + k as f32 * self.line_height),
                );
                if dy != 0. {
                    for top in &mut tops[(start_row + added_rows + 1)..] {
                        *top += dy;
                    }
                }
            }
            let dirty_start = display_start.min(start_row);
            let dirty_end = start_row + added_rows + 1;
            code.dirty = match &code.dirty {
                DirtyLayout::Full => DirtyLayout::Full,
                DirtyLayout::Clean => DirtyLayout::Rows(dirty_start..dirty_end),
                DirtyLayout::Rows(prev) => {
                    let mapped_start = prev.start.min(dirty_start);
                    let mapped_end = if prev.end <= end_row + 1 {
                        dirty_end
                    } else {
                        ((prev.end as isize + row_delta) as usize).max(dirty_end)
                    };
                    DirtyLayout::Rows(mapped_start..mapped_end)
                }
            };
            code.visible.clear();
            code.reveal = true;
            code.max_width = px(0.);
            code.text = self.content.clone();
            if range.start != range.end || !inserted.is_empty() {
                let edit = crate::editor_analysis::Edit {
                    start: range.start,
                    old_end: range.end,
                    new_end: range.start + inserted.len(),
                };
                code.analysis = Arc::new(code.analysis.remapped(edit));
                if code.diff && !code.analysis.changes.is_empty() {
                    code.deleted_dirty = true;
                }
            }
            code.markers.clear();
            code.affinity.set(None);
        }
    }
    pub(super) fn reveal_code(&mut self) {
        if let Some(code) = &mut self.code {
            code.reveal = true;
        }
    }
    /// The texts to undo to and to redo to, where the field keeps them.
    fn stacks(&mut self) -> Option<(&mut Steps, &mut Steps)> {
        match (&mut self.code, &mut self.history) {
            (Some(code), _) => Some((&mut code.undo, &mut code.redo)),
            (None, Some(history)) => Some((&mut history.undo, &mut history.redo)),
            (None, None) => None,
        }
    }
    pub(super) fn record_undo(&mut self) {
        let step = (self.content.clone(), self.selection.clone());
        if self.marked.is_none()
            && let Some((undo, redo)) = self.stacks()
        {
            undo.push(step);
            let mut bytes = 0;
            let mut keep = 0;
            for (text, _) in undo.iter().rev().take(100) {
                bytes += text.len();
                if bytes > 8 * 1024 * 1024 {
                    break;
                }
                keep += 1;
            }
            let discard = undo.len().saturating_sub(keep.max(1));
            undo.drain(..discard);
            redo.clear();
        }
    }
    pub(super) fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        self.history(false, cx);
    }
    pub(super) fn history_available(&self, redo: bool) -> bool {
        let steps = match (&self.code, &self.history) {
            (Some(code), _) => Some(if redo { &code.redo } else { &code.undo }),
            (None, Some(history)) => Some(if redo { &history.redo } else { &history.undo }),
            (None, None) => None,
        };
        !self.read_only && self.marked.is_none() && steps.is_some_and(|steps| !steps.is_empty())
    }
    pub(super) fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        self.history(true, cx);
    }
    fn history(&mut self, redo: bool, cx: &mut Context<Self>) {
        let current = (self.content.clone(), self.selection.clone());
        let composing = self.marked.is_some();
        let field = self.code.is_none();
        let Some((undo, redone)) = self.stacks() else {
            cx.propagate();
            return;
        };
        if composing {
            return;
        }
        let (source, target) = if redo { (redone, undo) } else { (undo, redone) };
        let Some((text, selection)) = source.pop() else {
            // Nothing typed in a field: what surrounds it may have a step.
            if field {
                cx.propagate();
            }
            return;
        };
        target.push(current);
        self.clear_folds();
        self.content = text;
        self.selection = selection;
        self.reversed = false;
        self.code_changed();
        cx.emit(Changed);
        cx.notify();
    }
    pub(super) fn indent(&mut self, _: &Indent, w: &mut Window, cx: &mut Context<Self>) {
        if self.code.is_none() || self.tab_moves_focus {
            cx.propagate();
            return;
        }
        if self.accept_completion(cx) {
            return;
        }
        if self.selection.is_empty() {
            if self.expand_emmet(cx) {
                return;
            }
            self.replace_text_in_range(None, "  ", w, cx);
        } else {
            self.indent_lines(false, w, cx);
        }
    }
    pub(super) fn outdent(&mut self, _: &Outdent, w: &mut Window, cx: &mut Context<Self>) {
        if self.code.is_none() || self.tab_moves_focus {
            cx.propagate();
            return;
        }
        self.indent_lines(true, w, cx);
    }
    fn indent_lines(&mut self, outdent: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.marked.is_some() {
            return;
        }
        let selection = self.selection.clone();
        let start = self.content[..selection.start]
            .rfind('\n')
            .map_or(0, |at| at + 1);
        let last = if selection.end > selection.start
            && self.content.as_bytes().get(selection.end - 1) == Some(&b'\n')
        {
            selection.end - 1
        } else {
            selection.end
        };
        let end = self.content[last..]
            .find('\n')
            .map_or(self.content.len(), |n| last + n);
        let replacement = self.content[start..end]
            .split('\n')
            .map(|line| {
                if outdent {
                    let remove = if line.starts_with('\t') {
                        1
                    } else {
                        line.bytes().take(4).take_while(|c| *c == b' ').count()
                    };
                    line[remove..].to_owned()
                } else {
                    format!("    {line}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let removed = (end - start).saturating_sub(replacement.len());
        let inserted = replacement.len();
        self.replace_text_in_range(Some(self.range16(start..end)), &replacement, w, cx);
        if selection.is_empty() {
            self.move_to(selection.start.saturating_sub(removed).max(start), cx);
        } else {
            self.select_range(start..start + inserted, cx);
        }
    }
    pub(super) fn code_position(&self, at: usize) -> Point<Pixels> {
        let code = self.code.as_ref().unwrap();
        let row = code.display_row(at);
        let p = code
            .visible
            .iter()
            .find(|(ix, _)| *ix == row)
            .map(|(_, line)| {
                line_position(
                    line,
                    code.display_offset(row, at),
                    self.line_height(),
                    code.affinity.get() == Some((at, true)),
                )
            })
            .unwrap_or_default();
        p + point(px(0.), px(code.top(row, self.line_height)))
    }
    pub(super) fn code_index(&self, p: Point<Pixels>) -> usize {
        let code = self.code.as_ref().unwrap();
        let row = code.row_at_y(p.y.as_f32());
        let start = code.offsets[row];
        let at = code
            .visible
            .iter()
            .find(|(ix, _)| *ix == row)
            .map_or(start, |(_, line)| {
                code.source_offset(
                    row,
                    line.closest_index_for_position(
                        point(p.x, p.y - px(code.top(row, self.line_height))),
                        self.line_height(),
                    )
                    .unwrap_or_else(|ix| ix),
                )
            });
        if let Some((_, line)) = code.visible.iter().find(|(ix, _)| *ix == row) {
            let local_y = (p.y.as_f32() - code.top(row, self.line_height)).max(0.);
            let downstream = line_position(
                line,
                code.display_offset(row, at),
                self.line_height(),
                false,
            );
            code.affinity.set(Some((
                at,
                (local_y / self.line_height).floor()
                    < (downstream.y.as_f32() / self.line_height).floor(),
            )));
        }
        at
    }
    pub(super) fn code_vertical(&self, down: bool) -> usize {
        let code = self.code.as_ref().unwrap();
        if code.wrap {
            let p = self.code_position(self.cursor());
            return self.code_index(point(
                p.x,
                (p.y + self.line_height() * if down { 1. } else { -1. }).max(px(0.)),
            ));
        }
        let row = code.row(self.cursor());
        let col = self.content[code.offsets[row]..self.cursor()]
            .graphemes(true)
            .count();
        let mut row = if down {
            (row + 1).min(code.offsets.len() - 1)
        } else {
            row.saturating_sub(1)
        };
        while code.hidden(row) && row > 0 && row + 1 < code.offsets.len() {
            if down {
                row += 1;
            } else {
                row -= 1;
            }
        }
        let start = code.offsets[row];
        let end = code
            .offsets
            .get(row + 1)
            .map_or(self.content.len(), |s| s - 1);
        start
            + self.content[start..end]
                .grapheme_indices(true)
                .nth(col)
                .map_or(end - start, |(at, _)| at)
    }
    pub(super) fn code_scroll(
        &mut self,
        e: &gpui::ScrollWheelEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(code) = &mut self.code {
            let delta = e.delta.pixel_delta(px(self.line_height));
            let height = self.bounds.map_or(px(0.), |b| b.size.height);
            self.scroll_y = (self.scroll_y - delta.y)
                .max(px(0.))
                .min((px(code.total()) - height).max(px(0.)));
            self.scroll_x = (self.scroll_x - delta.x).max(px(0.)).min(code.max_width);
            code.reveal = false;
            cx.stop_propagation();
            cx.notify();
        }
    }
    pub(super) fn code_scrollbar_down(
        &mut self,
        e: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(code) = &mut self.code else {
            return false;
        };
        let Some(rail) = code.rail.filter(|b| b.contains(&e.position)) else {
            return false;
        };
        cx.stop_propagation();
        if let Some(marker) = code
            .markers
            .iter()
            .rev()
            .find(|m| m.bounds.contains(&e.position))
            .cloned()
        {
            if marker.diagnostic {
                self.move_to(marker.pos, cx);
            }
            let code = self.code.as_mut().unwrap();
            let row = code.row(marker.pos);
            self.scroll_y =
                px((code.top(row, self.line_height) - rail.size.height.as_f32() / 2.).max(0.));
            code.reveal = false;
            w.focus(&self.focus, cx);
        } else {
            let metrics = Metrics::new(
                self.scroll_y.as_f32(),
                code.total(),
                rail.size.height.as_f32(),
                rail.size.height.as_f32(),
            );
            if !metrics.scrollable {
                return true;
            }
            let y = (e.position.y - rail.top()).as_f32();
            let offset = if e.position.x >= rail.left() + px(3.)
                && e.position.x <= rail.right() - px(3.)
                && y >= metrics.thumb_top
                && y <= metrics.thumb_top + metrics.thumb_height
            {
                y - metrics.thumb_top
            } else {
                metrics.thumb_height / 2.
            };
            code.drag_offset = Some(offset);
            self.scroll_y = px(metrics.scroll_from_pointer(y, offset));
            code.reveal = false;
        }
        cx.notify();
        true
    }
    pub(super) fn code_scrollbar_move(
        &mut self,
        e: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(code) = &mut self.code else {
            return false;
        };
        let Some(rail) = code.rail else {
            return false;
        };
        let hovered = rail.contains(&e.position);
        if code.hovered != hovered {
            code.hovered = hovered;
            cx.notify();
        }
        let marker = code
            .markers
            .iter()
            .rposition(|m| m.bounds.contains(&e.position) && !m.message.is_empty());
        if code.hovered_marker != marker {
            code.hovered_marker = marker;
            cx.notify();
        }
        if let Some(offset) = code.drag_offset {
            if e.pressed_button != Some(MouseButton::Left) {
                code.drag_offset = None;
                return false;
            }
            let metrics = Metrics::new(
                self.scroll_y.as_f32(),
                code.total(),
                rail.size.height.as_f32(),
                rail.size.height.as_f32(),
            );
            self.scroll_y =
                px(metrics.scroll_from_pointer((e.position.y - rail.top()).as_f32(), offset));
            code.reveal = false;
            cx.notify();
            return true;
        }
        false
    }
    pub(super) fn code_max_scroll_y(&self) -> Pixels {
        let height = self.bounds.map_or(px(0.), |b| b.size.height);
        self.code
            .as_ref()
            .map_or(px(0.), |code| (px(code.total()) - height).max(px(0.)))
    }
    pub(super) fn code_scrollbar_up(&mut self) {
        if let Some(code) = &mut self.code {
            code.drag_offset = None;
        }
    }
    pub(super) fn code_hover(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let (Some(code), Some(bounds)) = (&mut self.code, self.bounds) else {
            return;
        };
        if !code.diff {
            return;
        }
        let y = (e.position.y - bounds.top() + self.scroll_y).as_f32();
        let row = code.row_at_y(y);
        let hovered = if e.position.x >= bounds.left() - px(code.gutter())
            && e.position.x <= bounds.right()
            && e.position.y >= bounds.top()
            && e.position.y <= bounds.bottom()
        {
            code.analysis
                .changes
                .iter()
                .position(|c| code.row(c.from) <= row && code.row(c.to) >= row)
        } else {
            None
        };
        if hovered != code.hovered_change {
            code.hovered_change = hovered;
            cx.notify();
        }
    }
    pub(super) fn hunk_actions(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let code = self.code.as_ref()?;
        let index = code.hovered_change?;
        let change = code.analysis.changes.get(index)?;
        let row = code.row(change.from);
        let top = (code.top(row, self.line_height) - self.scroll_y.as_f32()).max(0.);
        Some(
            div()
                .id("editor-hunk-actions")
                .absolute()
                .left(px(code.gutter() - 18.))
                .top(px(top))
                .w(px(18.))
                .flex()
                .flex_col()
                .overflow_hidden()
                .rounded(px(4.))
                .border_1()
                .border_color(crate::theme::content(0.14))
                .bg(crate::theme::shell_fill().opacity(0.92))
                .shadow_md()
                .when(code.can_stage, |d| {
                    d.child(
                        crate::right_panel::icon_action(
                            "stage-change",
                            tr("Stage change"),
                            "plus",
                            true,
                        )
                        .size(px(18.))
                        .tab_index(0)
                        .focus_visible(crate::theme::focus_ring)
                        .on_click(
                            cx.listener(move |_, _, _, cx| cx.emit(CodeAction::Stage(index))),
                        ),
                    )
                })
                .child(
                    crate::right_panel::icon_action(
                        "revert-change",
                        tr("Revert change"),
                        "rotate-ccw",
                        true,
                    )
                    .size(px(18.))
                    .tab_index(0)
                    .focus_visible(crate::theme::focus_ring)
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(CodeAction::Revert(index)))),
                )
                .into_any_element(),
        )
    }
    pub(super) fn code_tooltip(&self) -> Option<AnyElement> {
        let code = self.code.as_ref()?;
        let marker = code.markers.get(code.hovered_marker?)?;
        let rail = code.rail?;
        Some(
            div()
                .absolute()
                .right(px(WIDTH + 6.))
                .top(
                    (marker.bounds.top() - rail.top())
                        .min((rail.size.height - px(32.)).max(px(0.))),
                )
                .max_w(px(360.))
                .px_2()
                .py_1()
                .rounded_md()
                .bg(crate::theme::pane_fill())
                .border_1()
                .border_color(crate::theme::content(0.14))
                .text_size(px(12.))
                .text_color(crate::theme::content(1.))
                .child(marker.message.clone())
                .into_any_element(),
        )
    }
}

// GPUI resolves an index at a soft boundary to the end of the previous row.
// Keep the clicked/navigation side of that boundary for the caret and IME.
fn line_position(line: &WrappedLine, at: usize, lh: Pixels, upstream: bool) -> Point<Pixels> {
    if !upstream {
        for (row, boundary) in line.wrap_boundaries().iter().enumerate() {
            let glyph = &line.runs()[boundary.run_ix].glyphs[boundary.glyph_ix];
            if glyph.index == at {
                return point(px(0.), lh * (row + 1));
            }
        }
    }
    line.position_for_index(at, lh).unwrap_or_default()
}

fn paint_rail(
    i: &Input,
    rail: Bounds<Pixels>,
    scroll: Pixels,
    w: &mut Window,
    cx: &App,
) -> Vec<MarkerHit> {
    let code = i.code.as_ref().unwrap();
    let height = rail.size.height.as_f32();
    let total = code.total().max(1.);
    let metrics = Metrics::new(scroll.as_f32(), total, height, height);
    let mut markers = Vec::new();
    w.with_content_mask(Some(ContentMask { bounds: rail }), |w| {
        w.paint_quad(fill(
            Bounds::new(rail.origin, size(px(1.), rail.size.height)),
            crate::theme::content(0.07),
        ));
        if metrics.scrollable {
            w.paint_quad(
                fill(
                    Bounds::new(
                        rail.origin + point(px(3.), px(metrics.thumb_top)),
                        size(px(WIDTH - 6.), px(metrics.thumb_height)),
                    ),
                    crate::theme::content(if code.hovered || code.drag_offset.is_some() {
                        0.38 * 0.88
                    } else {
                        0.30 * 0.72
                    }),
                )
                .corner_radii(px(2.)),
            );
        }
        // Exactly one diagnostic per logical line, strongest severity wins.
        let mut diagnostics = std::collections::BTreeMap::new();
        for diagnostic in &code.analysis.diagnostics {
            let row = code.row(diagnostic.from);
            let current = diagnostics.entry(row).or_insert(diagnostic);
            if diagnostic.priority() > current.priority() {
                *current = diagnostic;
            }
        }
        for (row, diagnostic) in diagnostics {
            let bounds = Bounds::new(
                rail.origin
                    + point(
                        px(3.),
                        px(row as f32 / code.offsets.len().max(1) as f32 * height),
                    ),
                size(px(WIDTH - 5.), px(3.)),
            );
            let color = match diagnostic.severity.as_str() {
                "error" => 0xf87171,
                "warning" => 0xfbbf24,
                "info" => 0x60a5fa,
                _ => 0x969696,
            };
            let ink = if diagnostic.severity == "hint" {
                crate::theme::content(0.48)
            } else {
                rgb(color).into()
            };
            w.paint_quad(fill(bounds, ink).corner_radii(px(1.)));
            markers.push(MarkerHit {
                bounds,
                pos: diagnostic.from,
                diagnostic: true,
                message: diagnostic.message.clone(),
            });
        }
        let cursor_y = code.row(i.cursor()) as f32 / code.offsets.len().max(1) as f32 * height;
        let mut cursor_color = crate::theme::accent_color();
        cursor_color.a *= if i.focus.is_focused(w) { 1. } else { 0.6 };
        w.paint_quad(fill(
            Bounds::new(
                rail.origin + point(px(0.), px(cursor_y)),
                size(rail.size.width, px(2.)),
            ),
            cursor_color,
        ));
        let (add, del) = crate::editor_scrollbar::diff_colors(cx);
        // Git's layer is above the cursor/diagnostic layer in editorGit.ts.
        for change in &code.analysis.changes {
            let row = code.row(change.from);
            let top = code.top(row, i.line_height);
            let bottom = if change.kind == "del" {
                top + change.deleted.max(1) as f32 * i.line_height
            } else {
                code.top(code.row(change.to.saturating_sub(1)) + 1, i.line_height)
            };
            let bounds = Bounds::new(
                rail.origin + point(px(3.), px(top / total * height)),
                size(
                    px(WIDTH - 5.),
                    px(((bottom - top).max(0.) / total * height).max(3.)),
                ),
            );
            if change.kind == "mod" {
                let half = bounds.size.width / 2.;
                w.paint_quad(
                    fill(
                        Bounds::new(bounds.origin, size(half, bounds.size.height)),
                        rgb(del),
                    )
                    .corner_radii(px(1.)),
                );
                w.paint_quad(
                    fill(
                        Bounds::new(
                            bounds.origin + point(half, px(0.)),
                            size(half, bounds.size.height),
                        ),
                        rgb(add),
                    )
                    .corner_radii(px(1.)),
                );
            } else {
                w.paint_quad(
                    fill(bounds, rgb(if change.kind == "del" { del } else { add }))
                        .corner_radii(px(1.)),
                );
            }
            markers.push(MarkerHit {
                bounds,
                pos: change.from,
                diagnostic: false,
                message: String::new(),
            });
        }
    });
    markers
}

pub(super) struct CodeElement {
    pub input: Entity<Input>,
}
pub(super) struct CodePaint {
    lines: Vec<(usize, WrappedLine)>,
    deleted: Vec<(f32, WrappedLine, usize)>,
    scroll: Point<Pixels>,
    text_bounds: Bounds<Pixels>,
}
impl IntoElement for CodeElement {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
fn deletion_changes_equal(
    a: &[crate::editor_analysis::Change],
    b: &[crate::editor_analysis::Change],
) -> bool {
    // `deleted_sources` refers to changes by index, so an added block that
    // shifts a deletion counts as a difference too.
    let mut ia = a.iter().enumerate().filter(|(_, c)| c.kind != "add");
    let mut ib = b.iter().enumerate().filter(|(_, c)| c.kind != "add");
    loop {
        match (ia.next(), ib.next()) {
            (None, None) => return true,
            (Some((ix, x)), Some((iy, y))) => {
                if ix != iy
                    || x.from != y.from
                    || x.to != y.to
                    || x.old_line != y.old_line
                    || x.original != y.original
                {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

fn font_width_bounds(font_size: f32, w: &mut Window) -> FontWidthBounds {
    let measure = |sample: &'static str, w: &mut Window| -> f32 {
        w.text_system()
            .shape_line(
                sample.into(),
                px(font_size),
                &[TextRun {
                    len: sample.len(),
                    font: gpui::font(crate::fonts::mono()),
                    color: crate::theme::content(1.),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }],
                None,
            )
            .width
            .as_f32()
    };
    let ascii = measure("M", w).max(1.);
    let tab = measure("\t", w).max(ascii * 8.);
    let wide = measure("漢", w).max(measure("🙂", w)).max(ascii * 2.2);
    FontWidthBounds {
        font_size,
        ascii,
        tab,
        wide,
    }
}

fn line_width_upper_bound(text: &str, bounds: FontWidthBounds) -> f32 {
    if text.is_ascii() {
        let tabs = text.bytes().filter(|&b| b == b'\t').count();
        (text.len() - tabs) as f32 * bounds.ascii + tabs as f32 * bounds.tab
    } else {
        let mut total = 0.0_f32;
        for ch in text.chars() {
            total += if ch == '\t' {
                bounds.tab
            } else if ch.is_ascii() {
                bounds.ascii
            } else {
                bounds.wide
            };
        }
        total
    }
}

#[derive(Clone, Copy)]
struct LayoutMeasure {
    wrap: bool,
    width: Pixels,
    font_size: f32,
    line_height: f32,
    bounds: FontWidthBounds,
}

fn measure_text_height(
    text: &str,
    measure: LayoutMeasure,
    w: &mut Window,
    #[cfg(test)] shape_counter: &Cell<usize>,
) -> f32 {
    if !measure.wrap || line_width_upper_bound(text, measure.bounds) <= measure.width.as_f32() {
        return measure.line_height;
    }
    #[cfg(test)]
    shape_counter.set(shape_counter.get() + 1);
    plain_line(
        text,
        Some(measure.width),
        measure.font_size,
        w,
        crate::theme::content(1.),
    )
    .size(px(measure.line_height))
    .height
    .as_f32()
}

fn measure_row_height(
    content: &str,
    code: &Code,
    row: usize,
    measure: LayoutMeasure,
    w: &mut Window,
) -> f32 {
    if code.hidden(row) {
        return 0.;
    }
    let start = code.offsets[row];
    if let Some(fold) = code.fold_at(row) {
        let end = code.source_end(row, content.len());
        let prefix = &content[start..fold.from];
        let suffix = &content[fold.to..end];
        if !measure.wrap
            || line_width_upper_bound(prefix, measure.bounds)
                + measure.bounds.wide
                + line_width_upper_bound(suffix, measure.bounds)
                <= measure.width.as_f32()
        {
            return measure.line_height;
        }
        let folded = format!("{prefix}…{suffix}");
        #[cfg(test)]
        code.layout_shape_calls
            .set(code.layout_shape_calls.get() + 1);
        return plain_line(
            &folded,
            Some(measure.width),
            measure.font_size,
            w,
            crate::theme::content(1.),
        )
        .size(px(measure.line_height))
        .height
        .as_f32();
    }
    let end = code.offsets.get(row + 1).map_or(content.len(), |n| n - 1);
    let text = &content[start..end];
    measure_text_height(
        text,
        measure,
        w,
        #[cfg(test)]
        &code.layout_shape_calls,
    )
}

fn slice_change_tokens(
    tokens: &[crate::editor_analysis::Token],
    offset: usize,
    len: usize,
) -> Vec<crate::editor_analysis::Token> {
    let end = offset + len;
    let first = tokens.partition_point(|t| t.to <= offset);
    tokens[first..]
        .iter()
        .take_while(|t| t.from < end)
        .map(|t| crate::editor_analysis::Token {
            from: t.from.saturating_sub(offset),
            to: t.to.min(end) - offset,
            kind: t.kind.clone(),
        })
        .collect()
}

fn plain_line(
    text: &str,
    width: Option<Pixels>,
    font_size: f32,
    w: &mut Window,
    color: Hsla,
) -> WrappedLine {
    w.text_system()
        .shape_text(
            text.to_owned().into(),
            px(font_size),
            &[TextRun {
                len: text.len(),
                font: gpui::font(crate::fonts::mono()),
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            }],
            width,
            None,
        )
        .unwrap()
        .remove(0)
}
fn token_line(
    text: &str,
    tokens: &[crate::editor_analysis::Token],
    width: Option<Pixels>,
    font_size: f32,
    w: &mut Window,
) -> WrappedLine {
    let base = TextRun {
        len: 0,
        font: gpui::font(crate::fonts::mono()),
        color: crate::theme::content(1.),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let mut runs = Vec::new();
    let mut at = 0;
    for token in tokens {
        if token.from > at {
            runs.push(TextRun {
                len: token.from - at,
                ..base.clone()
            });
        }
        runs.push(TextRun {
            len: token.to - token.from,
            color: crate::theme::syntax_color(&token.kind),
            ..base.clone()
        });
        at = token.to;
    }
    if at < text.len() || runs.is_empty() {
        runs.push(TextRun {
            len: text.len() - at,
            ..base
        });
    }
    w.text_system()
        .shape_text(text.to_owned().into(), px(font_size), &runs, width, None)
        .unwrap()
        .remove(0)
}
fn shape(i: &Input, row: usize, width: Option<Pixels>, w: &mut Window) -> WrappedLine {
    let code = i.code.as_ref().unwrap();
    let start = code.offsets[row];
    let end = code.source_end(row, i.content.len());
    let text: SharedString = if let Some(fold) = code.fold_at(row) {
        format!(
            "{}…{}",
            &i.content[start..fold.from],
            &i.content[fold.to..end]
        )
        .into()
    } else {
        i.content[start..end].to_string().into()
    };
    let base = TextRun {
        len: text.len(),
        font: gpui::font(crate::fonts::mono()),
        color: crate::theme::content(1.),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let mut runs = Vec::new();
    let tokens = &code.analysis.tokens;
    let first = tokens.partition_point(|t| t.to <= start);
    let mut spans = Vec::new();
    for token in tokens.iter().skip(first).take_while(|t| t.from < end) {
        let from = token.from.max(start);
        let to = token.to.min(end);
        let color = crate::theme::syntax_color(&token.kind);
        if let Some(fold) = code.fold_at(row) {
            if from < fold.from {
                spans.push((from - start, to.min(fold.from) - start, color));
            }
            if to > fold.to {
                spans.push((
                    code.display_offset(row, from.max(fold.to)),
                    code.display_offset(row, to),
                    color,
                ));
            }
        } else {
            spans.push((from - start, to - start, color));
        }
    }
    if let Some(fold) = code.fold_at(row) {
        spans.push((
            fold.from - start,
            fold.from - start + "…".len(),
            crate::theme::content(0.4),
        ));
    }
    spans.sort_by_key(|s| s.0);
    let mut at = 0;
    for (from, to, color) in spans {
        if from > at {
            runs.push(TextRun {
                len: from - at,
                ..base.clone()
            });
        }
        if to > from {
            runs.push(TextRun {
                len: to - from,
                color,
                ..base.clone()
            });
        }
        at = to;
    }
    if at < text.len() || runs.is_empty() {
        runs.push(TextRun {
            len: text.len() - at,
            ..base
        });
    }
    if let Some(marked) = &i.marked {
        let marked = marked.start.saturating_sub(start).min(text.len())
            ..marked.end.saturating_sub(start).min(text.len());
        if !marked.is_empty() {
            let mut at = 0;
            let mut decorated = Vec::new();
            for run in runs {
                let end = at + run.len;
                let a = marked.start.clamp(at, end);
                let b = marked.end.clamp(at, end);
                if at < a {
                    decorated.push(TextRun {
                        len: a - at,
                        ..run.clone()
                    });
                }
                if a < b {
                    decorated.push(TextRun {
                        len: b - a,
                        underline: Some(UnderlineStyle {
                            color: Some(run.color),
                            thickness: px(1.),
                            wavy: false,
                        }),
                        ..run.clone()
                    });
                }
                if b < end {
                    decorated.push(TextRun {
                        len: end - b,
                        ..run
                    });
                }
                at = end;
            }
            runs = decorated;
        }
    }
    for diagnostic in code
        .analysis
        .diagnostics
        .iter()
        .filter(|_| code.fold_at(row).is_none())
    {
        let range = diagnostic.range();
        if range.end <= start || range.start >= end {
            continue;
        }
        let from = range.start.saturating_sub(start).min(text.len());
        let to = range.end.saturating_sub(start).min(text.len());
        let mut at = 0;
        let mut decorated = Vec::new();
        for run in runs {
            let end = at + run.len;
            let a = from.clamp(at, end);
            let b = to.clamp(at, end);
            if at < a {
                decorated.push(TextRun {
                    len: a - at,
                    ..run.clone()
                });
            }
            if a < b {
                decorated.push(TextRun {
                    len: b - a,
                    underline: Some(UnderlineStyle {
                        color: Some(rgb(0xf87171).into()),
                        thickness: px(1.),
                        wavy: true,
                    }),
                    ..run.clone()
                });
            }
            if b < end {
                decorated.push(TextRun {
                    len: end - b,
                    ..run
                });
            }
            at = end;
        }
        runs = decorated;
    }
    w.text_system()
        .shape_text(text, px(i.font_size), &runs, width, None)
        .unwrap()
        .remove(0)
}
impl Element for CodeElement {
    type RequestLayoutState = ();
    type PrepaintState = CodePaint;
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        w: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (w.request_layout(style, [], cx), ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        w: &mut Window,
        cx: &mut App,
    ) -> CodePaint {
        // Measure wrapped block heights incrementally for dirty rows, or
        // across the document when pane width, gutter width, or wrap changes.
        // Short lines use a conservative column-width bound; offscreen lines
        // use lightweight plain-text shaping and do not retain glyph runs.
        self.input.update(cx, |i, _| {
            let gutter = px(i.code.as_ref().unwrap().gutter());
            let width = (bounds.size.width - gutter - px(WIDTH + 12.)).max(px(1.));
            let (width_changed, need_full, dirty_rows, need_deleted) = {
                let code = i.code.as_ref().unwrap();
                let width_changed = code.layout_width != Some(width);
                let need_full = width_changed || matches!(code.dirty, DirtyLayout::Full);
                let dirty_rows = match &code.dirty {
                    DirtyLayout::Rows(range) if !need_full => Some(range.clone()),
                    _ => None,
                };
                let need_deleted = code.diff && (width_changed || code.deleted_dirty || need_full);
                (width_changed, need_full, dirty_rows, need_deleted)
            };
            if !need_full && dirty_rows.is_none() && !need_deleted {
                return;
            }
            let width_bounds = {
                let code = i.code.as_mut().unwrap();
                if width_changed {
                    code.deleted_height_cache.clear();
                }
                match code.width_bounds {
                    Some(cached) if cached.font_size == i.font_size => cached,
                    _ => {
                        let computed = font_width_bounds(i.font_size, w);
                        code.width_bounds = Some(computed);
                        computed
                    }
                }
            };
            let row_count = i.code.as_ref().unwrap().offsets.len();
            let measure = LayoutMeasure {
                wrap: i.code.as_ref().unwrap().wrap,
                width,
                font_size: i.font_size,
                line_height: i.line_height,
                bounds: width_bounds,
            };
            if need_full {
                #[cfg(test)]
                {
                    let code = i.code.as_ref().unwrap();
                    code.full_layout_passes
                        .set(code.full_layout_passes.get() + 1);
                }
                let mut heights = Vec::with_capacity(row_count);
                {
                    let code = i.code.as_ref().unwrap();
                    for row in 0..row_count {
                        heights.push(measure_row_height(&i.content, code, row, measure, w));
                    }
                }
                let code = i.code.as_mut().unwrap();
                code.row_heights = heights;
            } else if let Some(range) = &dirty_rows {
                let start = range.start.min(row_count);
                let end = range.end.min(row_count);
                let mut updated = Vec::with_capacity(end.saturating_sub(start));
                {
                    let code = i.code.as_ref().unwrap();
                    for row in start..end {
                        updated.push(measure_row_height(&i.content, code, row, measure, w));
                    }
                }
                let code = i.code.as_mut().unwrap();
                for (offset, height) in updated.into_iter().enumerate() {
                    code.row_heights[start + offset] = height;
                }
            }
            let diff = i.code.as_ref().unwrap().diff;
            if diff {
                let code = i.code.as_mut().unwrap();
                let mut tops = Vec::with_capacity(row_count + 1);
                let mut y = TOP_PADDING;
                let mut deleted_rows = Vec::new();
                let mut deleted_sources = Vec::new();
                let mut next_cache = std::collections::HashMap::new();
                let mut deletion_changes = code
                    .analysis
                    .changes
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| c.kind != "add")
                    .peekable();
                for row in 0..row_count {
                    while deletion_changes
                        .peek()
                        .is_some_and(|(_, c)| code.row(c.from) < row)
                    {
                        deletion_changes.next();
                    }
                    if !code.hidden(row) {
                        while deletion_changes
                            .peek()
                            .is_some_and(|(_, c)| code.row(c.from) == row)
                        {
                            let (change_idx, change) = deletion_changes.next().unwrap();
                            let lines: Vec<&str> = change
                                .original
                                .strip_suffix('\n')
                                .unwrap_or(&change.original)
                                .split('\n')
                                .collect();
                            let cached_heights =
                                if let Some(h) = code.deleted_height_cache.get(&change.original) {
                                    h.clone()
                                } else {
                                    lines
                                        .iter()
                                        .map(|text| {
                                            measure_text_height(
                                                text,
                                                measure,
                                                w,
                                                #[cfg(test)]
                                                &code.layout_shape_calls,
                                            )
                                        })
                                        .collect()
                                };
                            let mut offset = 0;
                            for (n, (&text, &height)) in
                                lines.iter().zip(&cached_heights).enumerate()
                            {
                                deleted_rows.push((
                                    y,
                                    height,
                                    text.to_owned(),
                                    change.old_line + n,
                                    Vec::new(),
                                ));
                                deleted_sources.push((change_idx, offset));
                                offset += text.len() + 1;
                                y += height;
                            }
                            next_cache.insert(change.original.clone(), cached_heights);
                        }
                    }
                    tops.push(y);
                    y += code.row_heights[row];
                }
                tops.push(y);
                code.tops = Arc::new(tops);
                code.deleted_rows = deleted_rows;
                code.deleted_sources = deleted_sources;
                code.deleted_height_cache = next_cache;
            } else if need_full {
                let code = i.code.as_mut().unwrap();
                let mut tops = Vec::with_capacity(row_count + 1);
                let mut y = TOP_PADDING;
                for &height in &code.row_heights {
                    tops.push(y);
                    y += height;
                }
                tops.push(y);
                code.tops = Arc::new(tops);
                code.deleted_rows.clear();
                code.deleted_sources.clear();
            } else if let Some(range) = dirty_rows {
                let code = i.code.as_mut().unwrap();
                let start = range.start.min(row_count);
                let end = range.end.min(row_count);
                let mut y = if start == 0 {
                    TOP_PADDING
                } else {
                    code.tops[start]
                };
                let mut changed = start == 0 && code.tops[0] != TOP_PADDING;
                if !changed {
                    for row in start..end {
                        y += code.row_heights[row];
                        if code.tops[row + 1] != y {
                            changed = true;
                            break;
                        }
                    }
                }
                if changed {
                    let prev_after = code.tops[end];
                    let tops = Arc::make_mut(&mut code.tops);
                    let mut y = if start == 0 {
                        tops[0] = TOP_PADDING;
                        TOP_PADDING
                    } else {
                        tops[start]
                    };
                    for row in start..end {
                        y += code.row_heights[row];
                        tops[row + 1] = y;
                    }
                    if end < row_count && prev_after != y {
                        for row in end..row_count {
                            y += code.row_heights[row];
                            tops[row + 1] = y;
                        }
                    }
                }
            }
            let code = i.code.as_mut().unwrap();
            code.layout_width = Some(width);
            code.dirty = DirtyLayout::Clean;
            code.deleted_dirty = false;
        });
        let i = self.input.read(cx);
        let code = i.code.as_ref().unwrap();
        let gutter = px(code.gutter());
        let text_bounds = Bounds::new(
            bounds.origin + point(gutter, px(0.)),
            size(
                (bounds.size.width - gutter - px(WIDTH + 12.)).max(px(1.)),
                bounds.size.height,
            ),
        );
        let wrap = code.wrap.then_some(text_bounds.size.width);
        let mut scroll = point(i.scroll_x, i.scroll_y);
        if code.reveal {
            let row = code.display_row(i.cursor());
            let caret_line = shape(i, row, wrap, w);
            let p = line_position(
                &caret_line,
                code.display_offset(row, i.cursor()),
                i.line_height(),
                code.affinity.get() == Some((i.cursor(), true)),
            );
            let y = px(code.top(row, i.line_height)) + p.y;
            if y < scroll.y {
                scroll.y = y;
            }
            if y + i.line_height() > scroll.y + bounds.size.height {
                scroll.y = y + i.line_height() - bounds.size.height;
            }
            if p.x < scroll.x {
                scroll.x = p.x;
            }
            if p.x + px(8.) > scroll.x + text_bounds.size.width {
                scroll.x = p.x + px(8.) - text_bounds.size.width;
            }
        }
        if code.wrap {
            scroll.x = px(0.);
        }
        scroll.y = scroll
            .y
            .max(px(0.))
            .min((px(code.total()) - bounds.size.height).max(px(0.)));
        let start = code.row_at_y(scroll.y.as_f32());
        let end =
            (code.row_at_y((scroll.y + bounds.size.height).as_f32()) + 2).min(code.offsets.len());
        let lines = (start..end)
            .filter(|row| !code.hidden(*row))
            .map(|row| (row, shape(i, row, wrap, w)))
            .collect();
        let view_top = scroll.y.as_f32();
        let view_bottom = (scroll.y + bounds.size.height).as_f32();
        let first_deleted = code
            .deleted_rows
            .partition_point(|(top, height, _, _, _)| *top + *height < view_top);
        let deleted = code.deleted_rows[first_deleted..]
            .iter()
            .zip(&code.deleted_sources[first_deleted..])
            .take_while(|((top, _, _, _, _), _)| *top < view_bottom)
            .map(|((top, _, text, number, _), &(change_idx, offset))| {
                let tokens = code
                    .analysis
                    .changes
                    .get(change_idx)
                    .map(|c| slice_change_tokens(&c.tokens, offset, text.len()))
                    .unwrap_or_default();
                (
                    *top,
                    token_line(text, &tokens, wrap, i.font_size, w),
                    *number,
                )
            })
            .collect();
        CodePaint {
            lines,
            deleted,
            scroll,
            text_bounds,
        }
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        state: &mut CodePaint,
        w: &mut Window,
        cx: &mut App,
    ) {
        paint_drag_listener(&self.input, w, cx);
        let i = self.input.read(cx);
        let code = i.code.as_ref().unwrap();
        let lh = i.line_height();
        let cursor = i.cursor();
        let selected = i.selection.clone();
        let focused = i.focus.is_focused(w);
        let line_height = i.line_height;
        let code_affinity = code.affinity.get();
        let starts: Vec<_> = state
            .lines
            .iter()
            .map(|(row, _)| code.offsets[*row])
            .collect();
        let tops: Vec<_> = state
            .lines
            .iter()
            .map(|(row, _)| code.top(*row, line_height))
            .collect();
        let rail = Bounds::new(
            point(bounds.right() - px(WIDTH), bounds.top()),
            size(px(WIDTH), bounds.size.height),
        );
        let markers = paint_rail(i, rail, state.scroll.y, w, cx);
        let content_len = i.content.len();
        let snapshot = code.snapshot();
        let code = &snapshot;
        w.handle_input(
            &i.focus,
            ElementInputHandler::new(state.text_bounds, self.input.clone()),
            cx,
        );
        w.with_content_mask(Some(ContentMask { bounds }), |w| {
            if code.diff {
                for (top, line, number) in &state.deleted {
                    let y = bounds.top() + px(*top) - state.scroll.y;
                    w.paint_quad(fill(
                        Bounds::new(
                            point(bounds.left(), y),
                            size(bounds.size.width - px(WIDTH), line.size(lh).height),
                        ),
                        crate::theme::diff_background(false, false),
                    ));
                    w.paint_quad(fill(
                        Bounds::new(
                            point(bounds.left(), y),
                            size(px(code.gutter() - 22.), line.size(lh).height),
                        ),
                        crate::theme::diff_background(false, true),
                    ));
                    let number = plain_line(
                        &number.to_string(),
                        None,
                        11.,
                        w,
                        crate::theme::diff_foreground(false),
                    );
                    let _ = number.paint(
                        point(state.text_bounds.left() - px(26.) - number.width(), y),
                        lh,
                        TextAlign::Left,
                        None,
                        w,
                        cx,
                    );
                    let minus = plain_line("−", None, 12., w, crate::theme::diff_foreground(false));
                    let _ = minus.paint(
                        point(state.text_bounds.left() - px(12.), y),
                        lh,
                        TextAlign::Left,
                        None,
                        w,
                        cx,
                    );
                }
                let mut change_idx = starts.first().map_or(0, |&first_start| {
                    code.analysis
                        .changes
                        .partition_point(|c| c.to < first_start)
                });
                for (((_, line), &start), top) in state.lines.iter().zip(&starts).zip(&tops) {
                    while change_idx < code.analysis.changes.len()
                        && code.analysis.changes[change_idx].to < start
                    {
                        change_idx += 1;
                    }
                    if code.analysis.changes[change_idx..]
                        .iter()
                        .take_while(|c| c.from <= start)
                        .any(|c| c.kind != "del" && start <= c.to)
                    {
                        let y = bounds.top() + px(*top) - state.scroll.y;
                        w.paint_quad(fill(
                            Bounds::new(
                                point(bounds.left(), y),
                                size(bounds.size.width - px(WIDTH), line.size(lh).height),
                            ),
                            crate::theme::diff_background(true, false),
                        ));
                        let plus =
                            plain_line("+", None, 12., w, crate::theme::diff_foreground(true));
                        let _ = plus.paint(
                            point(state.text_bounds.left() - px(12.), y),
                            lh,
                            TextAlign::Left,
                            None,
                            w,
                            cx,
                        );
                    }
                }
            }
            for (((row, shaped), &start), top) in state.lines.iter().zip(&starts).zip(&tops) {
                let line_end = code.offsets.get(*row + 1).copied().unwrap_or(usize::MAX);
                let fold_idx = code.analysis.folds.partition_point(|f| f.from < start);
                if code
                    .analysis
                    .folds
                    .get(fold_idx)
                    .is_some_and(|f| f.from < line_end)
                {
                    let is_folded = code.fold_at(*row).is_some();
                    let arrow: SharedString = if is_folded { "›" } else { "⌄" }.into();
                    let arrow_line = w.text_system().shape_line(
                        arrow,
                        px(12.),
                        &[TextRun {
                            len: if is_folded { "›".len() } else { "⌄".len() },
                            font: gpui::font(crate::fonts::mono()),
                            color: crate::theme::content(0.45),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        }],
                        None,
                    );
                    let _ = arrow_line.paint(
                        point(
                            state.text_bounds.left() - px(12.),
                            bounds.top() + px(*top) - state.scroll.y,
                        ),
                        lh,
                        TextAlign::Left,
                        None,
                        w,
                        cx,
                    );
                }
                let _ = shaped;
                let number: SharedString = (row + 1).to_string().into();
                let len = number.len();
                let line = w.text_system().shape_line(
                    number,
                    px(11.),
                    &[TextRun {
                        len,
                        font: gpui::font(crate::fonts::mono()),
                        color: crate::theme::content(0.3),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    }],
                    None,
                );
                let _ = line.paint(
                    point(
                        state.text_bounds.left() - px(26.) - line.width,
                        bounds.top() + px(*top) - state.scroll.y,
                    ),
                    lh,
                    TextAlign::Left,
                    None,
                    w,
                    cx,
                );
            }
        });
        w.with_content_mask(
            Some(ContentMask {
                bounds: state.text_bounds,
            }),
            |w| {
                for (top, line, _) in &state.deleted {
                    let _ = line.paint(
                        point(
                            state.text_bounds.left() - state.scroll.x,
                            bounds.top() + px(*top) - state.scroll.y,
                        ),
                        lh,
                        TextAlign::Left,
                        None,
                        w,
                        cx,
                    );
                }
                for (((row, line), &start), top) in state.lines.iter().zip(&starts).zip(&tops) {
                    let y = bounds.top() + px(*top) - state.scroll.y;
                    let x = state.text_bounds.left() - state.scroll.x;
                    let row_end = code.source_end(*row, content_len);
                    if cursor >= start && cursor <= row_end {
                        w.paint_quad(fill(
                            Bounds::new(
                                point(state.text_bounds.left(), y),
                                size(state.text_bounds.size.width, line.size(lh).height),
                            ),
                            crate::theme::content(0.1),
                        ));
                    }
                    if !code.search_matches.is_empty() {
                        let first_match = code.search_matches.partition_point(|r| r.end <= start);
                        for range in code.search_matches[first_match..]
                            .iter()
                            .take_while(|r| r.start < row_end)
                        {
                            let a = code.display_offset(*row, range.start).min(line.len());
                            let b = code.display_offset(*row, range.end).min(line.len());
                            if a < b {
                                let a = line_position(line, a, lh, false);
                                let b = line.position_for_index(b, lh).unwrap_or_default();
                                if a.y == b.y {
                                    w.paint_quad(fill(
                                        Bounds::new(
                                            point(x + a.x, y + a.y),
                                            size((b.x - a.x).max(px(2.)), lh),
                                        ),
                                        rgb(0xe2c08d).opacity(0.46),
                                    ));
                                }
                            }
                        }
                    }
                    let a = code.display_offset(*row, selected.start).min(line.len());
                    let b = code.display_offset(*row, selected.end).min(line.len());
                    if a < b
                        || (selected.start <= start + line.len()
                            && selected.end > start + line.len())
                    {
                        let a = line_position(line, a, lh, false);
                        let b = line.position_for_index(b, lh).unwrap_or_default();
                        let mut sy = a.y;
                        while sy <= b.y {
                            let left = if sy == a.y { a.x } else { px(0.) };
                            let right = if sy == b.y && selected.end <= start + line.len() {
                                b.x
                            } else {
                                state.text_bounds.size.width
                            };
                            w.paint_quad(fill(
                                Bounds::new(
                                    point(x + left, y + sy),
                                    size((right - left).max(px(2.)), lh),
                                ),
                                crate::theme::text_selection(),
                            ));
                            sy += lh;
                        }
                    }
                    let _ = line.paint(point(x, y), lh, TextAlign::Left, None, w, cx);
                    if focused
                        && selected.is_empty()
                        && cursor >= start
                        && cursor <= code.source_end(*row, content_len)
                    {
                        let p = line_position(
                            line,
                            code.display_offset(*row, cursor),
                            lh,
                            code_affinity == Some((cursor, true)),
                        );
                        w.paint_quad(fill(
                            Bounds::new(point(x + p.x, y + p.y), size(px(1.5), lh)),
                            crate::theme::content(1.),
                        ));
                    }
                }
            },
        );
        let ime_caret_moved = self.input.update(cx, |i, _| {
            i.bounds = Some(state.text_bounds);
            i.scroll_x = state.scroll.x;
            i.scroll_y = state.scroll.y;
            let code = i.code.as_mut().unwrap();
            code.reveal = false;
            code.rail = Some(rail);
            code.markers = markers;
            for (_, line) in &state.lines {
                code.max_width = code
                    .max_width
                    .max(line.width() - state.text_bounds.size.width + px(20.));
            }
            code.visible = std::mem::take(&mut state.lines);
            i.ime_caret_moved()
        });
        if ime_caret_moved {
            w.invalidate_character_coordinates();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, WindowBounds, WindowOptions};
    #[gpui::test]
    fn wrapped_editor_keeps_unicode_selection_visual_navigation_and_resize_in_sync(
        cx: &mut TestAppContext,
    ) {
        let window = cx.update(|cx| {
            bind(cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(400.), px(240.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| cx.new(Input::editor),
            )
            .unwrap()
        });
        let text = format!("{}🙂漢字\nsecond line\n", "word ".repeat(30));
        window
            .update(cx, |i, w, cx| {
                w.focus(&i.focus, cx);
                i.set_text(text.clone(), cx);
                i.move_to(0, cx);
            })
            .unwrap();
        cx.refresh().unwrap();
        let height = window
            .update(cx, |i, _, _| {
                let code = i.code.as_ref().unwrap();
                assert!(code.tops[1] - code.tops[0] > i.line_height * 2.);
                for (at, _) in text
                    .char_indices()
                    .take_while(|(at, _)| *at < text.find('\n').unwrap())
                {
                    assert_eq!(i.code_index(i.code_position(at)), at, "UTF-8 offset {at}");
                }
                code.total()
            })
            .unwrap();
        cx.simulate_keystrokes(window.into(), "down");
        window
            .update(cx, |i, _, _| {
                assert_eq!(
                    i.cursor_location().0,
                    1,
                    "Down moves within a wrapped logical line"
                );
                assert!(i.cursor() > 0);
                assert_eq!(
                    i.code_position(i.cursor()).y,
                    px(TOP_PADDING + i.line_height)
                );
            })
            .unwrap();
        cx.simulate_window_resize(window.into(), size(px(260.), px(240.)));
        cx.refresh().unwrap();
        window
            .update(cx, |i, _, cx| {
                assert!(i.code.as_ref().unwrap().total() > height);
                i.set_word_wrap(false, cx);
            })
            .unwrap();
        cx.refresh().unwrap();
        window
            .update(cx, |i, _, _| {
                assert_eq!(i.content.as_ref(), text);
                assert_eq!(
                    i.code.as_ref().unwrap().tops[1] - TOP_PADDING,
                    i.line_height
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn overview_markers_jump_and_the_thumb_drags_without_editing_or_selecting(
        cx: &mut TestAppContext,
    ) {
        use crate::editor_analysis::{Change, Diagnostic};
        let window = cx.update(|cx| {
            bind(cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(400.), px(240.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| cx.new(Input::editor),
            )
            .unwrap()
        });
        let text: String = (0..200).map(|n| format!("line {n}\n")).collect();
        let diagnostic = text.find("line 150").unwrap();
        let change = text.find("line 80").unwrap();
        window
            .update(cx, |i, w, cx| {
                w.focus(&i.focus, cx);
                i.set_text(text.clone(), cx);
                i.set_editor_analysis(
                    Analysis {
                        diagnostics: vec![Diagnostic {
                            from: diagnostic,
                            to: diagnostic + 4,
                            severity: "error".into(),
                            message: "Unexpected token".into(),
                        }],
                        changes: vec![Change {
                            kind: "mod".into(),
                            from: change,
                            to: change + 7,
                            deleted: 1,
                            original: "old line\n".into(),
                            old_line: 80,
                            tokens: Vec::new(),
                        }],
                        folds: Vec::new(),
                        tokens: Vec::new(),
                    },
                    cx,
                );
            })
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let (rail, error_tick, change_tick) = window
            .update(visual, |i, _, _| {
                let code = i.code.as_ref().unwrap();
                (
                    code.rail.unwrap(),
                    code.markers[0].bounds.center(),
                    code.markers[1].bounds.center(),
                )
            })
            .unwrap();
        assert_eq!(rail.size.width, px(18.));
        visual.simulate_click(error_tick, Default::default());
        visual.run_until_parked();
        window
            .update(visual, |i, _, _| {
                assert_eq!(i.cursor(), diagnostic);
                assert!(i.scroll_y > px(2000.));
                assert!(!i.selecting);
            })
            .unwrap();
        visual.simulate_click(change_tick, Default::default());
        visual.run_until_parked();
        let thumb = window
            .update(visual, |i, _, _| {
                assert_eq!(i.cursor(), diagnostic, "Git navigation preserves the caret");
                assert!(i.scroll_y < px(2000.));
                let code = i.code.as_ref().unwrap();
                let m = Metrics::new(
                    i.scroll_y.as_f32(),
                    code.total(),
                    rail.size.height.as_f32(),
                    rail.size.height.as_f32(),
                );
                // Grab the thumb away from the change tick, which deliberately
                // takes priority over dragging in the frontend.
                rail.origin + point(px(8.), px(m.thumb_top + 4.))
            })
            .unwrap();
        visual.simulate_mouse_down(thumb, MouseButton::Left, Default::default());
        let end = point(thumb.x, rail.bottom() - px(1.));
        visual.simulate_mouse_move(end, MouseButton::Left, Default::default());
        visual.simulate_mouse_up(end, MouseButton::Left, Default::default());
        visual.run_until_parked();
        window
            .update(visual, |i, _, _| {
                assert_eq!(i.content.as_ref(), text);
                assert_eq!(i.cursor(), diagnostic);
                assert!(i.scroll_y > px(3500.), "drag ended at {:?}", i.scroll_y);
                assert!(i.code.as_ref().unwrap().drag_offset.is_none());
                assert!(!i.selecting);
            })
            .unwrap();
    }
    #[gpui::test]
    fn drag_selection_keeps_scrolling_past_the_viewport_edge(cx: &mut TestAppContext) {
        let window = cx.update(|cx| {
            bind(cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(400.), px(240.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| cx.new(Input::editor),
            )
            .unwrap()
        });
        window
            .update(cx, |input, w, cx| {
                w.focus(&input.focus, cx);
                input.set_text((0..1_000).map(|n| format!("line {n}\n")).collect(), cx);
                input.move_to(0, cx);
            })
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let bounds = window.update(visual, |i, _, _| i.bounds.unwrap()).unwrap();
        let start = bounds.origin + point(px(4.), px(10.));
        visual.simulate_mouse_down(start, MouseButton::Left, Default::default());
        let anchor = window.update(visual, |i, _, _| i.cursor()).unwrap();
        // Leave the editor and hold still: the selection must keep growing.
        let below = point(start.x, bounds.bottom() + px(40.));
        visual.simulate_mouse_move(below, MouseButton::Left, Default::default());
        visual
            .executor()
            .advance_clock(std::time::Duration::from_millis(500));
        visual.run_until_parked();
        let (scrolled, row) = window
            .update(visual, |i, _, _| {
                assert!(i.autoscroll.is_some());
                (i.scroll_y, i.code.as_ref().unwrap().row(i.selection.end))
            })
            .unwrap();
        assert!(scrolled > bounds.size.height, "scrolled {scrolled:?}");
        assert!(row > 20, "selected to row {row}");
        visual.simulate_mouse_up(below, MouseButton::Left, Default::default());
        visual.run_until_parked();
        window
            .update(visual, |i, _, _| {
                assert!(!i.selecting);
                assert!(i.autoscroll.is_none());
                assert_eq!(i.selection.start, anchor);
                assert_eq!(i.scroll_y, scrolled);
            })
            .unwrap();
    }
    #[gpui::test]
    fn editor_keyboard_undo_ime_and_viewport_are_native_and_bounded(cx: &mut TestAppContext) {
        let window = cx.update(|cx| {
            bind(cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(400.), px(240.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| cx.new(Input::editor),
            )
            .unwrap()
        });
        window
            .update(cx, |input, w, cx| {
                w.focus(&input.focus, cx);
                input.set_text((0..10_000).map(|n| format!("line {n}: 🙂\n")).collect(), cx);
                input.move_to(0, cx);
                input.reset_editor_history();
            })
            .unwrap();
        cx.refresh().unwrap();
        window
            .update(cx, |input, _, _| {
                assert!(input.code.as_ref().unwrap().visible.len() < 20);
                assert_eq!(input.cursor_location(), (1, 1));
            })
            .unwrap();
        let m = if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "ctrl"
        };
        cx.simulate_keystrokes(window.into(), "tab enter");
        window
            .update(cx, |i, _, _| assert!(i.content.starts_with("  \n  line 0")))
            .unwrap();
        cx.simulate_keystrokes(window.into(), &format!("{m}-z {m}-z"));
        window
            .update(cx, |i, _, _| assert!(i.content.starts_with("line 0")))
            .unwrap();
        cx.simulate_keystrokes(window.into(), &format!("{m}-shift-z"));
        window
            .update(cx, |i, w, cx| {
                assert!(i.content.starts_with("  line 0"));
                i.replace_and_mark_text_in_range(None, "漢", None, w, cx);
                i.replace_text_in_range(None, "漢字", w, cx);
                assert!(i.content.starts_with("  漢字line"));
                i.undo(&Undo, w, cx);
                assert!(i.content.starts_with("  line"));
                i.move_to(i.content.len(), cx);
            })
            .unwrap();
        cx.refresh().unwrap();
        window
            .update(cx, |i, _, cx| {
                assert!(i.scroll_y > px(100_000.));
                let code = i.code.as_mut().unwrap();
                assert!(code.visible.len() < 20);
                i.scroll_y = px(0.);
                code.reveal = false;
                cx.notify();
            })
            .unwrap();
        cx.refresh().unwrap();
        window
            .update(cx, |i, w, cx| {
                assert_eq!(
                    i.scroll_y,
                    px(0.),
                    "scrolling away must not snap back to the caret"
                );
                i.move_to(0, cx);
                let before = i.content.clone();
                i.replace_text_in_range(None, &"x".repeat(document_limit()), w, cx);
                assert_eq!(
                    i.content, before,
                    "oversized edits must be rejected in full"
                );
            })
            .unwrap();
    }
    fn document_limit() -> usize {
        natsu_core::files::document::MAX_LINE_BYTES + 1
    }

    #[gpui::test]
    fn incremental_layout_shapes_only_dirty_rows_and_matches_full_recompute_on_10k_lines(
        cx: &mut TestAppContext,
    ) {
        let window = cx.update(|cx| {
            bind(cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(500.), px(300.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| cx.new(Input::editor),
            )
            .unwrap()
        });
        // 10,000 lines: 20% wrapped long lines, 20% Tab-indented short lines,
        // 20% short Chinese lines, 40% normal short ASCII lines.
        let mut text = String::with_capacity(600_000);
        for n in 0..10_000 {
            match n % 5 {
                0 => text.push_str(&format!(
                    "\t\tlet long_wrapped_line_{n} = \"{}\";\n",
                    "word ".repeat(24)
                )),
                1 => text.push_str(&format!("\t\tif err != nil {{ return {n} }}\n")),
                2 => text.push_str(&format!("中文短行测试第 {n} 行\n")),
                _ => text.push_str(&format!("const value_{n} = {n};\n")),
            }
        }
        window
            .update(cx, |i, w, cx| {
                w.focus(&i.focus, cx);
                i.set_text(text.clone(), cx);
                i.move_to(0, cx);
            })
            .unwrap();
        cx.refresh().unwrap();

        let (base_passes, initial_shapes, offsets_ptr, tops_ptr, folded_ptr, search_ptr) = window
            .update(cx, |i, _, cx| {
                let code = i.code.as_ref().unwrap();
                let passes = code.full_layout_passes.get();
                assert!(passes >= 1);
                // Only the ~2,000 wrapped lines should have been shaped;
                // short Tab and short Chinese lines must hit the fast path.
                let shapes = code.layout_shape_calls.get();
                assert!(
                    (1_900..=2_500).contains(&shapes),
                    "expected ~2000 wrapped shapes on 10k lines, got {shapes}"
                );
                // Trigger a pure repaint frame (no edits) to verify zero O(N) cloning.
                cx.notify();
                (
                    passes,
                    shapes,
                    Arc::as_ptr(&code.offsets),
                    Arc::as_ptr(&code.tops),
                    Arc::as_ptr(&code.folded),
                    Arc::as_ptr(&code.search_matches),
                )
            })
            .unwrap();
        cx.refresh().unwrap();
        window
            .update(cx, |i, _, _| {
                let code = i.code.as_ref().unwrap();
                assert_eq!(code.full_layout_passes.get(), base_passes);
                assert_eq!(code.layout_shape_calls.get(), initial_shapes);
                assert_eq!(Arc::as_ptr(&code.offsets), offsets_ptr);
                assert_eq!(Arc::as_ptr(&code.tops), tops_ptr);
                assert_eq!(Arc::as_ptr(&code.folded), folded_ptr);
                assert_eq!(Arc::as_ptr(&code.search_matches), search_ptr);
            })
            .unwrap();

        // 1) Single-char edit on a short line -> 0 layout shapes, 0 full passes.
        let short_line_offset = window
            .update(cx, |i, _, _| i.code.as_ref().unwrap().offsets[3] + 5)
            .unwrap();
        window
            .update(cx, |i, w, cx| {
                i.move_to(short_line_offset, cx);
                i.replace_text_in_range(None, "x", w, cx);
            })
            .unwrap();
        cx.refresh().unwrap();
        window
            .update(cx, |i, _, _| {
                let code = i.code.as_ref().unwrap();
                assert_eq!(code.full_layout_passes.get(), base_passes);
                assert_eq!(
                    code.layout_shape_calls.get() - initial_shapes,
                    0,
                    "short line edit must hit fast path with 0 layout shapes"
                );
            })
            .unwrap();

        // 2) Single-char edit on a wrapped line -> at most 1 layout shape, 0 full passes.
        let before_wrapped = window
            .update(cx, |i, w, cx| {
                let before = i.code.as_ref().unwrap().layout_shape_calls.get();
                i.move_to(4, cx);
                i.replace_text_in_range(None, "a", w, cx);
                before
            })
            .unwrap();
        cx.refresh().unwrap();
        window
            .update(cx, |i, _, _| {
                let code = i.code.as_ref().unwrap();
                assert_eq!(code.full_layout_passes.get(), base_passes);
                assert_eq!(
                    code.layout_shape_calls.get() - before_wrapped,
                    1,
                    "wrapped line edit must shape only the 1 dirty row"
                );
            })
            .unwrap();

        // 3) Enter newline + IME preedit + commit + backspace newline.
        let before_multi = window
            .update(cx, |i, w, cx| {
                let before = i.code.as_ref().unwrap().layout_shape_calls.get();
                i.replace_text_in_range(None, "\n", w, cx);
                i.replace_and_mark_text_in_range(None, "漢", None, w, cx);
                i.replace_text_in_range(None, "漢字", w, cx);
                before
            })
            .unwrap();
        cx.refresh().unwrap();
        window
            .update(cx, |i, w, cx| {
                let code = i.code.as_ref().unwrap();
                assert_eq!(code.full_layout_passes.get(), base_passes);
                assert!(
                    code.layout_shape_calls.get() - before_multi <= 2,
                    "multi-edit on 2 rows must shape at most 2 dirty rows"
                );
                // Delete the newline we inserted to merge lines back.
                let row1 = code.offsets[1];
                i.select_range(row1 - 1..row1, cx);
                i.replace_text_in_range(None, "", w, cx);
            })
            .unwrap();
        cx.refresh().unwrap();

        // Verify incremental tops match a fresh full recomputation row-for-row.
        let incremental_tops = window
            .update(cx, |i, _, cx| {
                let code = i.code.as_mut().unwrap();
                assert_eq!(code.full_layout_passes.get(), base_passes);
                let snap = (*code.tops).clone();
                code.mark_dirty_full();
                cx.notify();
                snap
            })
            .unwrap();
        cx.refresh().unwrap();
        window
            .update(cx, |i, _, _| {
                let code = i.code.as_ref().unwrap();
                assert_eq!(code.full_layout_passes.get(), base_passes + 1);
                assert_eq!(*code.tops, incremental_tops);
            })
            .unwrap();
    }

    #[gpui::test]
    fn diff_and_folds_keep_layout_sync_and_skip_relayout_on_highlight_only_analysis(
        cx: &mut TestAppContext,
    ) {
        use crate::editor_analysis::{Change, Diagnostic, Fold, Token};
        let window = cx.update(|cx| {
            bind(cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(500.), px(300.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| cx.new(Input::editor),
            )
            .unwrap()
        });
        let source =
            "const a = 1;\nfunction block() {\n  const x = 1;\n  return x;\n}\nconst z = 2;\n";
        let fold_from = source.find('{').unwrap() + 1;
        let fold_to = source.find('}').unwrap();
        let change_from = source.find("const z").unwrap();
        let base_analysis = Analysis {
            diagnostics: Vec::new(),
            changes: vec![Change {
                kind: "mod".into(),
                from: change_from,
                to: change_from + 12,
                deleted: 2,
                original: "const old_1 = 0;\nconst old_2 = 0;\n".into(),
                old_line: 6,
                tokens: vec![Token {
                    from: 0,
                    to: 5,
                    kind: "keyword".into(),
                }],
            }],
            folds: vec![Fold {
                from: fold_from,
                to: fold_to,
            }],
            tokens: Vec::new(),
        };
        window
            .update(cx, |i, w, cx| {
                w.focus(&i.focus, cx);
                i.set_text(source.into(), cx);
                i.set_editor_diff(true, true);
                i.set_editor_analysis(base_analysis.clone(), cx);
                i.toggle_fold_row(1, cx);
            })
            .unwrap();
        cx.refresh().unwrap();

        let (passes_before, shapes_before) = window
            .update(cx, |i, _, cx| {
                let code = i.code.as_ref().unwrap();
                assert_eq!(code.folded.len(), 1);
                assert_eq!(code.deleted_rows.len(), 2);
                let passes = code.full_layout_passes.get();
                let shapes = code.layout_shape_calls.get();
                // Push an async analysis that only updates tokens & diagnostics.
                let mut updated = base_analysis.clone();
                updated.tokens.push(Token {
                    from: 0,
                    to: 5,
                    kind: "keyword".into(),
                });
                updated.diagnostics.push(Diagnostic {
                    from: 0,
                    to: 5,
                    severity: "warning".into(),
                    message: "hint".into(),
                });
                i.set_editor_analysis(updated, cx);
                (passes, shapes)
            })
            .unwrap();
        cx.refresh().unwrap();
        window
            .update(cx, |i, _, cx| {
                let code = i.code.as_ref().unwrap();
                assert_eq!(
                    code.full_layout_passes.get(),
                    passes_before,
                    "highlight/diagnostic-only analysis must not trigger full relayout"
                );
                assert_eq!(
                    code.layout_shape_calls.get(),
                    shapes_before,
                    "highlight/diagnostic-only analysis must not re-shape layout"
                );
                // Edit before the fold and verify fold + deleted rows stay valid.
                i.replace_bytes(0..0, "// top\n", 7, cx);
            })
            .unwrap();
        cx.refresh().unwrap();
        let incremental_tops = window
            .update(cx, |i, _, cx| {
                let code = i.code.as_mut().unwrap();
                assert_eq!(code.full_layout_passes.get(), passes_before);
                assert_eq!(code.folded.len(), 1);
                assert_eq!(code.deleted_rows.len(), 2);
                let snap = (*code.tops).clone();
                code.mark_dirty_full();
                cx.notify();
                snap
            })
            .unwrap();
        cx.refresh().unwrap();
        window
            .update(cx, |i, _, _| {
                assert_eq!(*i.code.as_ref().unwrap().tops, incremental_tops);
            })
            .unwrap();
    }

    #[gpui::test]
    fn gutter_digit_boundary_resize_and_word_wrap_trigger_full_resync(cx: &mut TestAppContext) {
        let window = cx.update(|cx| {
            bind(cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(400.), px(240.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| cx.new(Input::editor),
            )
            .unwrap()
        });
        // 99 lines with diff=true (gutter depends on 2 digits vs 3 digits).
        let text: String = (0..98)
            .map(|n| format!("line {n} {}\n", "abcd ".repeat(14)))
            .collect();
        window
            .update(cx, |i, w, cx| {
                w.focus(&i.focus, cx);
                i.set_editor_diff(true, false);
                i.set_text(text, cx);
                i.move_to(i.content.len(), cx);
            })
            .unwrap();
        cx.refresh().unwrap();
        let passes_at_99 = window
            .update(cx, |i, w, cx| {
                assert_eq!(i.editor_line_count(), 99);
                let passes = i.code.as_ref().unwrap().full_layout_passes.get();
                // Crossing 99 -> 100 lines widens gutter() and shrinks text width.
                i.replace_text_in_range(None, "line 99\n", w, cx);
                passes
            })
            .unwrap();
        cx.refresh().unwrap();
        let total_at_100 = window
            .update(cx, |i, _, _| {
                assert_eq!(i.editor_line_count(), 100);
                let code = i.code.as_ref().unwrap();
                assert_eq!(
                    code.full_layout_passes.get(),
                    passes_at_99 + 1,
                    "crossing 99 -> 100 lines with diff must trigger full resync"
                );
                code.total()
            })
            .unwrap();

        // Window resize triggers full resync and updates total().
        cx.simulate_window_resize(window.into(), size(px(260.), px(240.)));
        cx.refresh().unwrap();
        window
            .update(cx, |i, _, cx| {
                let code = i.code.as_ref().unwrap();
                assert_eq!(code.full_layout_passes.get(), passes_at_99 + 2);
                assert!(code.total() > total_at_100);
                i.set_word_wrap(false, cx);
            })
            .unwrap();
        cx.refresh().unwrap();
        window
            .update(cx, |i, _, _| {
                let code = i.code.as_ref().unwrap();
                assert_eq!(code.full_layout_passes.get(), passes_at_99 + 3);
                assert_eq!(
                    code.total(),
                    TOP_PADDING + 100. * i.line_height + BOTTOM_PADDING
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn benchmark_incremental_vs_full_prepaint_on_10k_lines(cx: &mut TestAppContext) {
        use std::time::Instant;
        let window = cx.update(|cx| {
            bind(cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(500.), px(300.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| cx.new(Input::editor),
            )
            .unwrap()
        });
        let mut text = String::with_capacity(650_000);
        for n in 0..10_000 {
            if n % 5 == 0 {
                text.push_str(&format!(
                    "\tlet wrapped_{n} = \"{}\";\n",
                    "token ".repeat(22)
                ));
            } else if n % 5 == 1 {
                text.push_str(&format!("\t\treturn value_{n};\n"));
            } else if n % 5 == 2 {
                text.push_str(&format!("中文内容行 {n}\n"));
            } else {
                text.push_str(&format!("let x_{n} = {n};\n"));
            }
        }
        window
            .update(cx, |i, w, cx| {
                w.focus(&i.focus, cx);
                i.set_text(text, cx);
                i.move_to(0, cx);
            })
            .unwrap();
        cx.refresh().unwrap();

        let before_full_shapes = window
            .update(cx, |i, _, _| {
                i.code.as_ref().unwrap().layout_shape_calls.get()
            })
            .unwrap();
        let t_full = Instant::now();
        window
            .update(cx, |i, _, cx| {
                i.code.as_mut().unwrap().mark_dirty_full();
                cx.notify();
            })
            .unwrap();
        cx.refresh().unwrap();
        let full_elapsed = t_full.elapsed();
        let full_shapes = window
            .update(cx, |i, _, _| {
                i.code.as_ref().unwrap().layout_shape_calls.get() - before_full_shapes
            })
            .unwrap();

        let before_inc_shapes = window
            .update(cx, |i, _, _| {
                i.code.as_ref().unwrap().layout_shape_calls.get()
            })
            .unwrap();
        let edits = 20usize;
        let t_inc = Instant::now();
        for _ in 0..edits {
            window
                .update(cx, |i, w, cx| {
                    i.replace_text_in_range(None, "a", w, cx);
                })
                .unwrap();
            cx.refresh().unwrap();
        }
        let inc_elapsed = t_inc.elapsed();
        let inc_shapes = window
            .update(cx, |i, _, _| {
                i.code.as_ref().unwrap().layout_shape_calls.get() - before_inc_shapes
            })
            .unwrap();
        let avg_inc_us = inc_elapsed.as_micros() / edits as u128;
        eprintln!(
            "[bench 10k lines] full={}us ({full_shapes} shapes), incremental_avg={}us ({inc_shapes} shapes over {edits} edits)",
            full_elapsed.as_micros(),
            avg_inc_us,
        );
        assert!(
            inc_shapes <= edits,
            "expected <= 1 layout shape per edit, got {inc_shapes} over {edits} edits"
        );
        assert!(
            inc_elapsed / edits as u32 <= full_elapsed,
            "incremental edit ({avg_inc_us}us) should be faster than full layout ({}us)",
            full_elapsed.as_micros()
        );
    }
}

#[cfg(test)]
mod feature_tests {
    use super::*;
    use gpui::{TestAppContext, WindowBounds, WindowOptions};
    fn editor(cx: &mut TestAppContext) -> gpui::WindowHandle<Input> {
        cx.update(|cx| {
            bind(cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(500.), px(300.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| cx.new(Input::editor),
            )
            .unwrap()
        })
    }
    #[gpui::test]
    fn whole_document_replacements_only_dirty_what_differs(cx: &mut TestAppContext) {
        use crate::editor_analysis::{Change, Token};
        let window = editor(cx);
        let source = "let a = 1;\nlet b = 2;\nlet 中 = 3;\nlet d = 4;\n";
        let next = source.replace("中 = 3;", "文 =\n  3;");
        let token = |from| Token {
            from,
            to: from + 3,
            kind: "keyword".into(),
        };
        let deleted = |from| Change {
            kind: "del".into(),
            from,
            to: from,
            deleted: 1,
            original: "let old = 0;\n".into(),
            old_line: 2,
            tokens: vec![token(0)],
        };
        let last = source.find("let d").unwrap();
        window
            .update(cx, |i, _, cx| {
                i.set_text(source.into(), cx);
                i.set_editor_diff(true, true);
                i.set_editor_analysis(
                    Analysis {
                        tokens: vec![token(0), token(last)],
                        changes: vec![deleted(last)],
                        ..Default::default()
                    },
                    cx,
                );
            })
            .unwrap();
        cx.refresh().unwrap();
        window
            .update(cx, |i, _, cx| {
                i.replace_bytes(0..source.len(), &next, 0, cx);
                let code = i.code.as_ref().unwrap();
                assert_eq!(code.dirty, DirtyLayout::Rows(2..4));
                let starts: Vec<_> = next.match_indices('\n').map(|(at, _)| at + 1).collect();
                assert_eq!(code.offsets[1..], starts[..]);
                // Colours outside the edit survive until fresh analysis lands.
                let last = next.find("let d").unwrap();
                let tokens: Vec<_> = code.analysis.tokens.iter().map(|t| t.from).collect();
                assert_eq!(tokens, [0, last]);
            })
            .unwrap();
        cx.refresh().unwrap();
        // An added block before the deletion shifts its index, nothing else.
        window
            .update(cx, |i, _, cx| {
                assert_eq!(i.code.as_ref().unwrap().deleted_sources, [(0, 0)]);
                let mut add = deleted(0);
                add.kind = "add".into();
                add.original.clear();
                add.tokens.clear();
                i.set_editor_analysis(
                    Analysis {
                        changes: vec![add, deleted(next.find("let d").unwrap())],
                        ..Default::default()
                    },
                    cx,
                );
            })
            .unwrap();
        cx.refresh().unwrap();
        window
            .update(cx, |i, _, _| {
                assert_eq!(i.code.as_ref().unwrap().deleted_sources, [(1, 0)]);
            })
            .unwrap();
    }
    #[gpui::test]
    fn folds_keep_source_offsets_and_expand_when_search_reveals_hidden_text(
        cx: &mut TestAppContext,
    ) {
        let window = editor(cx);
        let source = "function hello() {\n  const emoji = '🙂';\n  return emoji;\n}\n";
        window
            .update(cx, |i, _, cx| {
                i.set_text(source.into(), cx);
                i.set_editor_analysis(
                    crate::editor_analysis::analyze("a.js", source, None).unwrap(),
                    cx,
                );
                i.toggle_fold_row(0, cx);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |i, _, cx| {
                let code = i.code.as_ref().unwrap();
                let fold = code.folded[0].clone();
                assert_eq!(i.content.as_ref(), source);
                assert!(code.hidden(1) && code.hidden(2) && code.hidden(3));
                assert_eq!(i.next(fold.from), fold.to);
                let p = i.code_position(fold.to);
                assert_eq!(i.code_index(p), fold.to);
                i.replace_bytes(0..0, "// header\n", 10, cx);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |i, _, cx| {
                assert_eq!(
                    i.code.as_ref().unwrap().folded.len(),
                    1,
                    "editing before a fold keeps it collapsed"
                );
                let at = i.content.find("emoji").unwrap();
                i.select_range(at..at + 5, cx);
                assert!(i.code.as_ref().unwrap().folded.is_empty());
            })
            .unwrap();
    }
    #[gpui::test]
    fn autocomplete_accepts_with_tab_and_deleted_diff_rows_remain_outside_the_document(
        cx: &mut TestAppContext,
    ) {
        let window = editor(cx);
        window
            .update(cx, |i, _, cx| {
                i.set_editor_path("a.ts".into());
                i.set_text("cons".into(), cx);
                i.schedule_completion(true, cx);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |i, w, cx| {
                let code = i.code.as_mut().unwrap();
                code.completion_index = code
                    .completions
                    .iter()
                    .position(|c| c.label == "const")
                    .unwrap();
                i.indent(&Indent, w, cx);
                assert_eq!(i.content.as_ref(), "const");
                i.undo(&Undo, w, cx);
                assert_eq!(i.content.as_ref(), "cons");
                i.set_text("const value = 2;\n".into(), cx);
                i.set_editor_diff(true, true);
                let analysis =
                    crate::editor_analysis::analyze("a.ts", &i.content, Some("const value = 1;\n"))
                        .unwrap();
                i.set_editor_analysis(analysis, cx);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |i, _, _| {
                let code = i.code.as_ref().unwrap();
                assert_eq!(code.deleted_rows.len(), 1);
                assert_eq!(code.deleted_rows[0].2, "const value = 1;");
                assert_eq!(code.tops[0], TOP_PADDING + i.line_height);
                assert_eq!(i.content.as_ref(), "const value = 2;\n");
            })
            .unwrap();
    }
}
