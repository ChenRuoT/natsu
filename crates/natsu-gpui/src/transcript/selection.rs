//! Select the rendered text, retaining byte anchors instead of shaped history.
use super::*;
use gpui::{
    AnyElement, App, Element, ElementId, GlobalElementId, InspectorElementId, LayoutId,
    MouseButton, Point, TextLayout, WeakEntity,
};
use natsu_core::i18n::{tr, tr_fmt};
use std::{cell::RefCell, ops::Range, rc::Rc};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Position {
    row: (usize, usize),
    byte: usize,
}
#[derive(Clone, Copy)]
enum Granularity {
    Character,
    Word,
    Paragraph,
}
struct Drag {
    origin: Point<Pixels>,
    pointer: Point<Pixels>,
    anchor: Range<Position>,
    granularity: Granularity,
    moved: bool,
    autoscroll: Option<gpui::Task<()>>,
}
#[derive(Default)]
struct State {
    anchor: Option<Position>,
    head: Option<Position>,
    response: usize,
    quote: bool,
    drag: Option<Drag>,
    menu: Option<Point<Pixels>>,
    layouts: HashMap<((usize, usize), usize, usize), Fragment>,
}
// A typeset formula has no one-to-one glyph mapping to TeX. Select it
// atomically, using the same source byte offsets as surrounding text.
#[derive(Clone)]
enum FragmentLayout {
    Text(TextLayout),
    Formula(Rc<std::cell::Cell<Bounds<Pixels>>>, usize),
}
impl FragmentLayout {
    fn bounds(&self) -> Bounds<Pixels> {
        match self {
            Self::Text(t) => t.bounds(),
            Self::Formula(b, _) => b.get(),
        }
    }
    fn line_height(&self) -> Pixels {
        match self {
            Self::Text(t) => t.line_height(),
            Self::Formula(b, _) => b.get().size.height,
        }
    }
    fn position_for_index(&self, ix: usize) -> Option<Point<Pixels>> {
        match self {
            Self::Text(t) => t.position_for_index(ix),
            Self::Formula(b, _) => {
                let b = b.get();
                Some(gpui::point(
                    if ix == 0 { b.left() } else { b.right() },
                    b.top(),
                ))
            }
        }
    }
    fn index_for_position(&self, p: Point<Pixels>) -> Result<usize, usize> {
        match self {
            Self::Text(t) => t.index_for_position(p),
            Self::Formula(b, len) => Ok(if p.x < b.get().center().x { 0 } else { *len }),
        }
    }
}
struct Fragment {
    row: (usize, usize),
    response: usize,
    offset: usize,
    text: SharedString,
    row_text: SharedString,
    layout: FragmentLayout,
}
#[derive(Clone, Default)]
pub(super) struct Selection(Rc<RefCell<State>>);
#[derive(Clone)]
pub(crate) struct TextSelection {
    state: Selection,
    view: WeakEntity<TranscriptView>,
    row: (usize, usize),
    response: usize,
    offset: usize,
    quote: bool,
    row_text: Option<SharedString>,
    cursor: gpui::CursorStyle,
}
impl Selection {
    pub(super) fn hide_menu(&self) {
        let mut state = self.0.borrow_mut();
        state.menu = None;
        state.drag = None;
    }
    pub(super) fn dragging(&self) -> bool {
        self.0.borrow().drag.is_some()
    }
    pub(super) fn stop_drag(&self) -> bool {
        self.0.borrow_mut().drag.take().is_some()
    }
    pub(super) fn clear_if_not_dragging(&self) {
        let dragging = self.0.borrow().drag.is_some();
        if !dragging {
            self.clear();
        }
    }
    pub(super) fn active(&self) -> bool {
        let state = self.0.borrow();
        state.drag.is_some() || state.menu.is_some() || state.anchor != state.head
    }
    pub(super) fn clear(&self) {
        let mut state = self.0.borrow_mut();
        state.anchor = None;
        state.head = None;
        state.drag = None;
        state.menu = None;
        state.layouts.clear();
    }
    pub(super) fn begin_frame(&self) {
        self.0.borrow_mut().layouts.clear();
    }
    fn range(
        &self,
        row: (usize, usize),
        response: usize,
        offset: usize,
        len: usize,
    ) -> Range<usize> {
        let s = self.0.borrow();
        let (Some(a), Some(b)) = (s.anchor, s.head) else {
            return 0..0;
        };
        if response != s.response {
            return 0..0;
        }
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        if row < a.row || row > b.row {
            return 0..0;
        }
        let start = if row == a.row {
            a.byte.saturating_sub(offset).min(len)
        } else {
            0
        };
        let end = if row == b.row {
            b.byte.saturating_sub(offset).min(len)
        } else {
            len
        };
        start.min(end)..end
    }
}
const MENU_DELAY: std::time::Duration = std::time::Duration::from_millis(300);
const AUTOSCROLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(16);
/// Matches `Input::autoscroll_step` (`line_height * 3.`) for transcript prose.
const AUTOSCROLL_MAX_STEP: f32 = 66.;

/// How far a dragging pointer is above (negative) or below (positive) the
/// transcript viewport. Returns `0` while inside the viewport.
fn drag_overshoot(pointer: Point<Pixels>, viewport: Bounds<Pixels>) -> Pixels {
    if viewport.size.height <= px(0.) {
        return px(0.);
    }
    if pointer.y < viewport.top() {
        pointer.y - viewport.top()
    } else if pointer.y > viewport.bottom() {
        pointer.y - viewport.bottom()
    } else {
        px(0.)
    }
}

/// One 16 ms autoscroll step for `overshoot`: negative scrolls up, positive
/// scrolls down, accelerating linearly with distance up to `AUTOSCROLL_MAX_STEP`.
fn autoscroll_delta(overshoot: Pixels) -> Pixels {
    let overshoot = f32::from(overshoot);
    if overshoot == 0. {
        return px(0.);
    }
    let step = (overshoot / 4.).clamp(-AUTOSCROLL_MAX_STEP, AUTOSCROLL_MAX_STEP);
    let step = if step.abs() < 1. { step.signum() } else { step };
    px(step)
}

/// Pins the pointer's vertical coordinate inside the viewport so drag
/// hit-testing follows the scroll instead of jumping past visible rows.
fn clamp_pointer_y_to_viewport(pointer: Point<Pixels>, viewport: Bounds<Pixels>) -> Point<Pixels> {
    if viewport.size.height <= px(0.) {
        return pointer;
    }
    let bottom = (viewport.bottom() - px(1.)).max(viewport.top());
    gpui::point(pointer.x, pointer.y.clamp(viewport.top(), bottom))
}

/// Clamps an anchor point (such as the selection menu fallback) into the
/// viewport so it stays visible even when the pointer was released outside.
fn clamp_point_to_viewport(point: Point<Pixels>, viewport: Bounds<Pixels>) -> Point<Pixels> {
    if viewport.size.width <= px(0.) || viewport.size.height <= px(0.) {
        return point;
    }
    let right = (viewport.right() - px(1.)).max(viewport.left());
    let bottom = (viewport.bottom() - px(1.)).max(viewport.top());
    gpui::point(
        point.x.clamp(viewport.left(), right),
        point.y.clamp(viewport.top(), bottom),
    )
}

/// GPUI only delivers `on_mouse_move` while the transcript is hovered, so an
/// active drag selection listens at the window level until the button is
/// released.
pub(super) fn paint_drag_listener(view: &Entity<TranscriptView>, window: &mut Window, cx: &App) {
    if !view.read(cx).selection.dragging() {
        return;
    }
    let move_view = view.clone();
    window.on_mouse_event(move |event: &gpui::MouseMoveEvent, phase, window, cx| {
        if phase == gpui::DispatchPhase::Capture {
            move_view.update(cx, |this, cx| this.move_selection(event, window, cx));
        }
    });
    let up_view = view.clone();
    window.on_mouse_event(move |event: &gpui::MouseUpEvent, phase, window, cx| {
        if phase == gpui::DispatchPhase::Capture && event.button == MouseButton::Left {
            up_view.update(cx, |this, cx| this.finish_selection(event, window, cx));
        }
    });
}
/// The top centre of the selection's first line, as React anchors to the
/// range's first client rect rather than the pointer.
fn menu_anchor(state: &State) -> Option<Point<Pixels>> {
    let (a, b) = (state.anchor?, state.head?);
    let (start, end) = if a < b { (a, b) } else { (b, a) };
    let fragment = state.layouts.values().find(|f| {
        f.response == state.response
            && f.row == start.row
            && f.offset <= start.byte
            && start.byte < f.offset + f.text.len()
    })?;
    let top = fragment
        .layout
        .position_for_index(start.byte - fragment.offset)?;
    let right = (end.row == start.row && end.byte <= fragment.offset + fragment.text.len())
        .then(|| {
            fragment
                .layout
                .position_for_index(end.byte - fragment.offset)
        })
        .flatten()
        .filter(|p| p.y == top.y)
        .map_or(fragment.layout.bounds().right(), |p| p.x);
    Some(gpui::point((top.x + right) / 2., top.y))
}
fn snap(text: &str, byte: usize) -> usize {
    if byte >= text.len() {
        return text.len();
    }
    text.grapheme_indices(true)
        .map(|(ix, _)| ix)
        .take_while(|ix| *ix <= byte)
        .last()
        .unwrap_or(0)
}
fn word(text: &str, byte: usize) -> Range<usize> {
    let at = if byte >= text.len() {
        text.grapheme_indices(true)
            .next_back()
            .map_or(0, |(ix, _)| ix)
    } else {
        snap(text, byte)
    };
    text.split_word_bound_indices()
        .find(|(ix, s)| *ix <= at && at < *ix + s.len())
        .map(|(ix, s)| ix..ix + s.len())
        .unwrap_or(at..at)
}
fn unit(text: &str, byte: usize, granularity: Granularity) -> Range<usize> {
    let byte = snap(text, byte);
    match granularity {
        Granularity::Character => byte..byte,
        Granularity::Word => word(text, byte),
        Granularity::Paragraph => {
            let start = text[..byte].rfind(['\n', '\t']).map_or(0, |ix| ix + 1);
            let end = text[byte..]
                .find(['\n', '\t'])
                .map_or(text.len(), |ix| byte + ix);
            start..end
        }
    }
}
impl TextSelection {
    pub(crate) fn with_text(mut self, text: SharedString) -> Self {
        self.row_text = Some(text);
        self
    }
    pub(crate) fn with_cursor(mut self, cursor: gpui::CursorStyle) -> Self {
        self.cursor = cursor;
        self
    }
    pub(crate) fn offset(&self, offset: usize) -> Self {
        let mut next = self.clone();
        next.offset += offset;
        next
    }
    pub(crate) fn has_selection(&self) -> bool {
        let state = self.state.0.borrow();
        state.anchor != state.head || state.drag.as_ref().is_some_and(|drag| drag.moved)
    }
    pub(crate) fn wrap(
        &self,
        text: SharedString,
        layout: TextLayout,
        child: AnyElement,
    ) -> AnyElement {
        self.wrap_fragment(text, FragmentLayout::Text(layout), child)
    }
    pub(crate) fn wrap_formula(&self, text: SharedString, child: AnyElement) -> AnyElement {
        let layout = FragmentLayout::Formula(Default::default(), text.len());
        self.wrap_fragment(text, layout, child)
    }
    fn wrap_fragment(
        &self,
        text: SharedString,
        layout: FragmentLayout,
        child: AnyElement,
    ) -> AnyElement {
        let selection = self.clone();
        let click_layout = layout.clone();
        let click_text = text.clone();
        let row_text = self.row_text.clone().unwrap_or_else(|| text.clone());
        div()
            .relative()
            .cursor(self.cursor)
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                let byte = click_layout
                    .index_for_position(event.position)
                    .unwrap_or_else(|ix| ix);
                let byte = snap(&click_text, byte);
                let granularity = if event.click_count >= 3 {
                    Granularity::Paragraph
                } else if event.click_count == 2 {
                    Granularity::Word
                } else {
                    Granularity::Character
                };
                let range = if event.click_count == 2
                    && matches!(click_layout, FragmentLayout::Formula(..))
                {
                    selection.offset..selection.offset + click_text.len()
                } else {
                    unit(&row_text, selection.offset + byte, granularity)
                };
                let _ = selection.view.update(cx, |view, cx| {
                    let mut state = selection.state.0.borrow_mut();
                    let start = Position {
                        row: selection.row,
                        byte: range.start,
                    };
                    let end = Position {
                        row: selection.row,
                        byte: range.end,
                    };
                    let extend = event.modifiers.shift
                        && state.anchor.is_some()
                        && state.response == selection.response;
                    let anchor = if extend {
                        let anchor = state.anchor.unwrap();
                        anchor..anchor
                    } else {
                        start..end
                    };
                    state.anchor = Some(anchor.start);
                    state.head = Some(if start < anchor.start { start } else { end });
                    state.response = selection.response;
                    state.quote = selection.quote;
                    state.drag = Some(Drag {
                        origin: event.position,
                        pointer: event.position,
                        anchor,
                        granularity,
                        moved: false,
                        autoscroll: None,
                    });
                    state.menu = None;
                    drop(state);
                    if let Some(focus) = &view.selection_focus {
                        window.focus(focus, cx)
                    }
                    cx.notify();
                });
            })
            .child(SelectedText {
                context: self.clone(),
                text,
                layout,
                child,
            })
            .into_any_element()
    }
}
struct SelectedText {
    context: TextSelection,
    text: SharedString,
    layout: FragmentLayout,
    child: AnyElement,
}
impl IntoElement for SelectedText {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for SelectedText {
    type RequestLayoutState = ();
    type PrepaintState = ();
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
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.prepaint(window, cx);
        if let FragmentLayout::Formula(area, _) = &self.layout {
            area.set(bounds);
        }
        self.context.state.0.borrow_mut().layouts.insert(
            (self.context.row, self.context.response, self.context.offset),
            Fragment {
                row: self.context.row,
                response: self.context.response,
                offset: self.context.offset,
                text: self.text.clone(),
                row_text: self
                    .context
                    .row_text
                    .clone()
                    .unwrap_or_else(|| self.text.clone()),
                layout: self.layout.clone(),
            },
        );
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let selected = self.context.state.range(
            self.context.row,
            self.context.response,
            self.context.offset,
            self.text.len(),
        );
        if !selected.is_empty() {
            let bounds = self.layout.bounds();
            let height = self.layout.line_height();
            if let (Some(a), Some(b)) = (
                self.layout.position_for_index(selected.start),
                self.layout.position_for_index(selected.end),
            ) {
                let mut y = a.y;
                while y <= b.y && height > px(0.) {
                    let left = if y == a.y { a.x } else { bounds.left() };
                    let right = if y == b.y { b.x } else { bounds.right() };
                    if right > left {
                        window.paint_quad(gpui::fill(
                            Bounds::new(gpui::point(left, y), size(right - left, height)),
                            crate::theme::text_selection(),
                        ))
                    }
                    y += height;
                }
            }
        }
        self.child.paint(window, cx);
    }
}
impl TranscriptView {
    pub(super) fn selection_turn(&self) -> Option<usize> {
        let state = self.selection.0.borrow();
        state.menu?;
        self.messages
            .iter()
            .find(|m| m.start == state.response)
            .map(|m| m.turn)
    }
    /// The selection context for one rendered row of `response`. Documents
    /// select and copy like chat, but "Add to chat/notes" are conversation
    /// actions, so `quote` is dropped there and their menu offers Copy alone.
    pub(super) fn text_selection(
        &self,
        row: (usize, usize),
        response: usize,
        quote: bool,
        cx: &Context<Self>,
    ) -> Option<TextSelection> {
        Some(TextSelection {
            state: self.selection.clone(),
            view: cx.weak_entity(),
            row,
            response,
            offset: 0,
            quote: quote && !self.document,
            row_text: None,
            cursor: gpui::CursorStyle::IBeam,
        })
    }
    fn update_selection_at_pointer(&self, pointer: Point<Pixels>) -> bool {
        let mut state = self.selection.0.borrow_mut();
        let Some(drag) = state.drag.as_ref() else {
            return false;
        };
        if !drag.moved {
            return false;
        }
        let anchor = drag.anchor.clone();
        let granularity = drag.granularity;
        let response = state.response;
        let clamped = clamp_pointer_y_to_viewport(pointer, self.viewport);
        let hit = state
            .layouts
            .values()
            .filter(|f| f.response == response)
            .min_by(|a, b| {
                let distance = |f: &Fragment| {
                    let bounds = f.layout.bounds();
                    let dx = (bounds.left() - clamped.x)
                        .max(px(0.))
                        .max(clamped.x - bounds.right());
                    let dy = (bounds.top() - clamped.y)
                        .max(px(0.))
                        .max(clamped.y - bounds.bottom());
                    f32::from(dy) * 10000. + f32::from(dx)
                };
                distance(a).total_cmp(&distance(b))
            });
        if let Some(fragment) = hit {
            let byte = fragment
                .layout
                .index_for_position(clamped)
                .unwrap_or_else(|ix| ix);
            let range = unit(&fragment.row_text, fragment.offset + byte, granularity);
            let start = Position {
                row: fragment.row,
                byte: range.start,
            };
            let end = Position {
                row: fragment.row,
                byte: range.end,
            };
            let (anchor, head) = if start < anchor.start {
                (anchor.end, start)
            } else {
                (anchor.start, end)
            };
            if state.anchor != Some(anchor) || state.head != Some(head) {
                state.anchor = Some(anchor);
                state.head = Some(head);
                return true;
            }
        }
        false
    }
    /// Refreshes the active drag selection against the newly laid-out fragments
    /// after a frame's list prepaint, so lines scrolled into view are selected
    /// before paint runs.
    pub(super) fn refresh_drag_selection(&self) {
        let pointer = {
            let state = self.selection.0.borrow();
            let Some(drag) = state.drag.as_ref() else {
                return;
            };
            if !drag.moved {
                return;
            }
            drag.pointer
        };
        self.update_selection_at_pointer(pointer);
    }
    fn autoscroll_step(&mut self, cx: &mut Context<Self>) -> bool {
        let overshoot = {
            let mut state = self.selection.0.borrow_mut();
            let Some(drag) = state.drag.as_mut() else {
                return false;
            };
            if !drag.moved {
                drag.autoscroll = None;
                return false;
            }
            let overshoot = drag_overshoot(drag.pointer, self.viewport);
            if overshoot == px(0.) {
                drag.autoscroll = None;
                return false;
            }
            overshoot
        };
        let mut delta = autoscroll_delta(overshoot);
        if delta == px(0.) {
            if let Some(drag) = self.selection.0.borrow_mut().drag.as_mut() {
                drag.autoscroll = None;
            }
            return false;
        }
        let top = self.list.logical_scroll_top();
        let current_y = -self.list.scroll_px_offset_for_scrollbar().y;
        let max_y = self.list.max_offset_for_scrollbar().y;
        let at_top = delta < px(0.) && top.item_ix == 0 && top.offset_in_item <= px(0.);
        let footer_measured = self.list.bounds_for_item(self.footer_ix()).is_some();
        let at_bottom = delta > px(0.) && footer_measured && current_y >= max_y - px(0.5);
        if at_top || at_bottom {
            self.refresh_drag_selection();
            if let Some(drag) = self.selection.0.borrow_mut().drag.as_mut() {
                drag.autoscroll = None;
            }
            return false;
        }
        if delta > px(0.) && footer_measured {
            delta = delta.min((max_y - current_y).max(px(0.)));
            if delta <= px(0.) {
                self.refresh_drag_selection();
                if let Some(drag) = self.selection.0.borrow_mut().drag.as_mut() {
                    drag.autoscroll = None;
                }
                return false;
            }
        }
        self.list.pause_following_tail();
        if delta < px(0.) && top.item_ix >= self.list.item_count() {
            // `ListAlignment::Bottom` reports `logical_scroll_top` at `item_count`
            // (total content height rather than `max_scroll_offset`), so a small
            // negative `scroll_by` stays past the bottom and snaps back on layout.
            self.list
                .set_offset_from_scrollbar(gpui::point(px(0.), -(current_y + delta).max(px(0.))));
        } else {
            self.list.scroll_by(delta);
        }
        cx.notify();
        true
    }
    pub(super) fn move_selection(
        &mut self,
        event: &gpui::MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (just_moved, should_start_autoscroll) = {
            let mut state = self.selection.0.borrow_mut();
            let Some(drag) = state.drag.as_mut() else {
                return;
            };
            if event.pressed_button != Some(MouseButton::Left) {
                state.drag = None;
                drop(state);
                cx.notify();
                return;
            }
            drag.pointer = event.position;
            let mut just_moved = false;
            if !drag.moved {
                let delta = event.position - drag.origin;
                if delta.x.abs().max(delta.y.abs()) < px(3.) {
                    return;
                }
                drag.moved = true;
                just_moved = true;
            }
            let overshoot = drag_overshoot(drag.pointer, self.viewport);
            if overshoot == px(0.) {
                drag.autoscroll = None;
                (just_moved, false)
            } else {
                (just_moved, drag.autoscroll.is_none())
            }
        };
        if just_moved {
            self.list.pause_following_tail();
        }
        let changed = self.update_selection_at_pointer(event.position);
        if should_start_autoscroll {
            let task = cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(AUTOSCROLL_INTERVAL).await;
                    if !this
                        .update(cx, |view, cx| view.autoscroll_step(cx))
                        .unwrap_or(false)
                    {
                        break;
                    }
                }
            });
            if let Some(drag) = self.selection.0.borrow_mut().drag.as_mut() {
                drag.autoscroll = Some(task);
            }
        }
        if changed {
            cx.notify();
        }
    }
    pub(super) fn finish_selection(
        &mut self,
        event: &gpui::MouseUpEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut state = self.selection.0.borrow_mut();
        if state.drag.take().is_none() {
            return;
        }
        state.menu = None;
        let (anchor, head) = (state.anchor, state.head);
        drop(state);
        cx.notify();
        if anchor == head {
            return;
        }
        // Wait out a quick select-and-go before offering the menu, and drop
        // it if the selection moved on in the meantime.
        let fallback = clamp_point_to_viewport(event.position, self.viewport);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(MENU_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                let mut state = this.selection.0.borrow_mut();
                if state.drag.is_some() || state.anchor != anchor || state.head != head {
                    return;
                }
                state.menu = Some(clamp_point_to_viewport(
                    menu_anchor(&state).unwrap_or(fallback),
                    this.viewport,
                ));
                drop(state);
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn pending_selection_response(&self, ix: usize) -> usize {
        self.source.len().saturating_add(ix)
    }
    fn row_selection_response(&self, row: &UiRow) -> Option<usize> {
        match row.body {
            Body::Pending(ix) => Some(self.pending_selection_response(ix)),
            _ => self.messages.get(row.message).map(|m| m.start),
        }
    }
    pub(super) fn selected_text(&self) -> Option<String> {
        let state = self.selection.0.borrow();
        let (a, b) = (state.anchor?, state.head?);
        if a == b {
            return None;
        }
        let (a, b) = if a < b { (a, b) } else { (b, a) };
        let mut parts = Vec::new();
        for row in self.rows.iter().filter(|row| {
            row.key >= a.row
                && row.key <= b.row
                && self.row_selection_response(row) == Some(state.response)
        }) {
            let text = match &row.body {
                Body::Markdown(md) => crate::markdown::selection_text(md),
                Body::Plain(text) => text.to_string(),
                Body::Interjection(note) => note.text.clone(),
                Body::Pending(ix) => self
                    .pending
                    .get(*ix)
                    .map(|m| m.text.to_string())
                    .unwrap_or_default(),
                _ => continue,
            };
            let start = if row.key == a.row {
                snap(&text, a.byte)
            } else {
                0
            };
            let end = if row.key == b.row {
                snap(&text, b.byte)
            } else {
                text.len()
            };
            if start <= end {
                parts.push(text[start..end].to_owned())
            }
        }
        let text = parts.join("\n").trim().to_owned();
        (!text.is_empty()).then_some(text)
    }
    pub(super) fn copy_selection(
        &mut self,
        _: &crate::input::Copy,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(text) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            cx.stop_propagation()
        }
    }
    pub(super) fn selection_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.selection.0.borrow();
        let position = state.menu?;
        let quote = state.quote;
        let response = state.response;
        drop(state);
        let text = self.selected_text()?;
        let copy = text.clone();
        let note = text.clone();
        let turn = self
            .messages
            .iter()
            .find(|m| m.start == response)
            .map_or(response, |m| m.turn);
        let button = |id: &'static str, label: &'static str, glyph: &'static str| {
            div()
                .id(id)
                .role(Role::Button)
                .aria_label(label)
                .flex()
                .items_center()
                .gap_2()
                .h(px(32.))
                .px_2p5()
                .rounded(px(8.))
                .text_size(px(13.))
                .hover(|s| s.bg(content(0.05)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(icon(glyph, 14.))
                .child(label)
        };
        let panel = div()
            .id("transcript-selection-actions")
            .role(Role::Toolbar)
            .aria_label(tr("Selected text actions"))
            .p_1()
            .min_w(px(144.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                button("selection-copy", tr("Copy"), "copy").on_click(cx.listener(
                    move |_, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                    },
                )),
            )
            .when(quote, |d| {
                d.child(
                    button("selection-chat", tr("Add to chat"), "comment-add").on_click(
                        cx.listener(move |this, _, window, cx| {
                            if this.mono {
                                cx.emit(MonoResponseAction::Quote {
                                    text: text.clone(),
                                    window: window.window_handle(),
                                })
                            } else {
                                cx.emit(ResponseRequest::QuoteSelection { text: text.clone() })
                            }
                            this.selection.clear();
                            cx.notify();
                        }),
                    ),
                )
            })
            .when(quote, |d| {
                d.child(
                    button("selection-note", tr("Add to notes"), "response-note").on_click(
                        cx.listener(move |this, _, _, cx| {
                            if this.note_pending.insert(turn) {
                                cx.emit(ResponseRequest::SaveNote {
                                    turn,
                                    text: note.clone(),
                                    selection: true,
                                });
                                cx.notify()
                            }
                        }),
                    ),
                )
            })
            .when_some(
                self.note_feedback
                    .get(&turn)
                    .and_then(|result| result.as_ref().err()),
                |d, error| {
                    d.child(
                        div()
                            .id("selection-note-error")
                            .role(Role::Alert)
                            .max_w(px(280.))
                            .px_2p5()
                            .py_1()
                            .text_size(px(11.))
                            .text_color(rgb(0xf87171))
                            .child(tr_fmt("Could not save note: {error}", &[("error", &error)])),
                    )
                },
            );
        let weak = cx.weak_entity();
        Some(
            popover("transcript-selection", Anchor::Point(position))
                .allow_outside_press()
                .side(Side::Top)
                .align(crate::popover::Align::Center)
                .child(panel)
                .on_dismiss(move |_, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.selection.0.borrow_mut().menu = None;
                        cx.notify()
                    });
                })
                .into_any_element(),
        )
    }
    #[cfg(test)]
    pub(crate) fn select_substring_for_test(
        &mut self,
        needle: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((key, response, start, end)) = self.rows.iter().find_map(|row| {
            let (text, response) = match &row.body {
                Body::Markdown(md) => (
                    crate::markdown::selection_text(md),
                    self.messages[row.message].start,
                ),
                Body::Pending(ix) => (
                    self.pending.get(*ix)?.text.to_string(),
                    self.pending_selection_response(*ix),
                ),
                _ => return None,
            };
            let start = text.find(needle)?;
            Some((row.key, response, start, start + needle.len()))
        }) else {
            return false;
        };
        if self.text_selection(key, response, true, cx).is_none() {
            return false;
        }
        let mut state = self.selection.0.borrow_mut();
        state.response = response;
        state.anchor = Some(Position {
            row: key,
            byte: start,
        });
        state.head = Some(Position {
            row: key,
            byte: end,
        });
        state.menu = Some(gpui::point(px(10.), px(10.)));
        true
    }

    #[cfg(test)]
    pub(crate) fn selected_text_for_test(&self) -> Option<String> {
        self.selected_text()
    }

    #[cfg(test)]
    pub(crate) fn has_selection_menu_for_test(&self, cx: &mut Context<Self>) -> bool {
        self.selection_menu(cx).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    #[gpui::test]
    fn rendered_selection_crosses_markdown_and_code_without_chrome_or_other_responses(
        cx: &mut TestAppContext,
    ) {
        let view = cx.new(|_| TranscriptView::new());
        view.update(cx,|view,cx|{
            view.patch(0,vec![Row{role:"assistant".into(),text:"Hello **café**.\n\n```rs\nlet x = 1;\n```\n\nTail".into(),first:true,sent_at:None, delivered: false},Row{role:"user".into(),text:"Next".into(),first:true,sent_at:None, delivered: false},Row{role:"assistant".into(),text:"Other response".into(),first:true,sent_at:None, delivered: false}],cx);
            let first=view.rows.iter().find(|row|matches!(&row.body,Body::Markdown(md) if crate::markdown::selection_text(md)=="Hello café.")).unwrap().key;
            let code=view.rows.iter().find(|row|matches!(&row.body,Body::Markdown(md) if matches!(md.part,Part::Code{..}))).unwrap().key;
            {let mut selection=view.selection.0.borrow_mut();selection.response=0;selection.quote=true;selection.anchor=Some(Position{row:first,byte:6});selection.head=Some(Position{row:code,byte:10});}
            assert_eq!(view.selected_text().as_deref(),Some("café.\nlet x = 1;"));
            {let mut selection=view.selection.0.borrow_mut();let anchor=selection.anchor;selection.anchor=selection.head;selection.head=anchor;}
            assert_eq!(view.selected_text().as_deref(),Some("café.\nlet x = 1;"));
            view.selection.clear();assert!(view.selected_text().is_none());
        });
    }
    #[test]
    fn selection_ranges_are_direction_independent_and_response_scoped() {
        let selection = Selection::default();
        {
            let mut state = selection.0.borrow_mut();
            state.response = 5;
            state.anchor = Some(Position {
                row: (5, 2),
                byte: 8,
            });
            state.head = Some(Position {
                row: (5, 0),
                byte: 3,
            });
        }
        assert_eq!(selection.range((5, 0), 5, 0, 10), 3..10);
        assert_eq!(selection.range((5, 1), 5, 0, 20), 0..20);
        assert_eq!(selection.range((5, 2), 5, 4, 20), 0..4);
        assert_eq!(selection.range((5, 1), 6, 0, 20), 0..0);
    }
    #[test]
    fn unicode_anchors_do_not_split_composed_graphemes() {
        assert_eq!(snap("e\u{301}🙂", 2), 0);
        assert_eq!(snap("e\u{301}🙂", 4), 3);
        assert_eq!(word("hello café", 7), 6..11);
    }
    #[gpui::test]
    fn documents_are_selectable_and_copy_without_chat_actions(cx: &mut TestAppContext) {
        let view =
            cx.new(|cx| TranscriptView::document("# QA note\n\nSelect **this** text.".into(), cx));
        view.update(cx, |view, cx| {
            let row = view
                .rows
                .iter()
                .find(|row| matches!(&row.body, Body::Markdown(md) if crate::markdown::selection_text(md) == "Select this text."))
                .unwrap();
            let (key, response) = (row.key, view.messages[row.message].start);
            let selection = view.text_selection(key, response, true, cx).expect("documents select");
            assert!(!selection.quote, "documents offer Copy alone");
            {
                let mut state = view.selection.0.borrow_mut();
                state.response = response;
                state.anchor = Some(Position { row: key, byte: 7 });
                state.head = Some(Position { row: key, byte: 11 });
                state.menu = Some(gpui::point(px(10.), px(10.)));
            }
            assert_eq!(view.selected_text().as_deref(), Some("this"));
            assert!(view.selection_menu(cx).is_some());
        });
    }

    #[test]
    fn drag_overshoot_and_autoscroll_delta_scale_and_clamp() {
        let viewport = Bounds::new(gpui::point(px(20.), px(40.)), size(px(500.), px(300.)));
        assert_eq!(
            drag_overshoot(gpui::point(px(100.), px(150.)), viewport),
            px(0.)
        );
        assert_eq!(
            drag_overshoot(gpui::point(px(100.), px(40.)), viewport),
            px(0.)
        );
        assert_eq!(
            drag_overshoot(gpui::point(px(100.), px(340.)), viewport),
            px(0.)
        );
        assert_eq!(
            drag_overshoot(
                gpui::point(px(100.), px(10.)),
                Bounds::new(gpui::point(px(0.), px(0.)), size(px(500.), px(0.)))
            ),
            px(0.)
        );

        let above_small = drag_overshoot(gpui::point(px(100.), px(38.)), viewport);
        let above_far = drag_overshoot(gpui::point(px(100.), px(-40.)), viewport);
        let above_huge = drag_overshoot(gpui::point(px(100.), px(-1000.)), viewport);
        assert_eq!(above_small, px(-2.));
        assert_eq!(above_far, px(-80.));
        assert_eq!(autoscroll_delta(px(0.)), px(0.));
        assert_eq!(autoscroll_delta(above_small), px(-1.));
        assert_eq!(autoscroll_delta(above_far), px(-20.));
        assert!(autoscroll_delta(above_far) < autoscroll_delta(above_small));
        assert_eq!(autoscroll_delta(above_huge), px(-AUTOSCROLL_MAX_STEP));

        let below_small = drag_overshoot(gpui::point(px(100.), px(341.)), viewport);
        let below_far = drag_overshoot(gpui::point(px(100.), px(420.)), viewport);
        let below_huge = drag_overshoot(gpui::point(px(100.), px(2000.)), viewport);
        assert_eq!(below_small, px(1.));
        assert_eq!(below_far, px(80.));
        assert_eq!(autoscroll_delta(below_small), px(1.));
        assert_eq!(autoscroll_delta(below_far), px(20.));
        assert!(autoscroll_delta(below_far) > autoscroll_delta(below_small));
        assert_eq!(autoscroll_delta(below_huge), px(AUTOSCROLL_MAX_STEP));

        let clamped = clamp_point_to_viewport(gpui::point(px(900.), px(500.)), viewport);
        assert!(clamped.x >= viewport.left() && clamped.x < viewport.right());
        assert!(clamped.y >= viewport.top() && clamped.y < viewport.bottom());
    }

    fn selection_window(
        cx: &mut TestAppContext,
        rows: Vec<Row>,
    ) -> gpui::WindowHandle<TranscriptView> {
        let window = cx.update(|cx| {
            cx.open_window(
                gpui::WindowOptions {
                    window_bounds: Some(gpui::WindowBounds::Windowed(Bounds::new(
                        gpui::point(px(0.), px(0.)),
                        size(px(640.), px(260.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| {
                    cx.new(|_| {
                        let mut view = TranscriptView::new();
                        view.smooth_reveal = false;
                        view
                    })
                },
            )
            .unwrap()
        });
        window
            .update(cx, |view, _, cx| {
                view.patch(0, rows, cx);
            })
            .unwrap();
        window
    }

    fn numbered_paragraphs(prefix: &str, count: usize) -> String {
        (0..count)
            .map(|i| format!("{prefix} {i:02} alpha beta gamma delta."))
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    fn fragment_start_for(view: &TranscriptView, needle: &str) -> Point<Pixels> {
        let state = view.selection.0.borrow();
        let frag = state
            .layouts
            .values()
            .find(|f| f.text.contains(needle))
            .unwrap_or_else(|| panic!("expected laid-out fragment containing {needle:?}"));
        let bounds = frag.layout.bounds();
        gpui::point(bounds.left() + px(2.), bounds.center().y)
    }

    fn fragment_end_for(view: &TranscriptView, needle: &str) -> Point<Pixels> {
        let state = view.selection.0.borrow();
        let frag = state
            .layouts
            .values()
            .find(|f| f.text.contains(needle))
            .unwrap_or_else(|| panic!("expected laid-out fragment containing {needle:?}"));
        let bounds = frag.layout.bounds();
        gpui::point(bounds.right() - px(2.), bounds.center().y)
    }

    #[gpui::test]
    fn math_drag_selects_tex_and_right_click_copies_source(cx: &mut TestAppContext) {
        let tex = r"\frac{x_1}{2}";
        let window = selection_window(
            cx,
            vec![Row {
                role: "assistant".into(),
                text: format!("Before ${tex}$ after."),
                first: true,
                sent_at: None,
                delivered: false,
            }],
        );
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let (start, end) =
            window
                .update(visual, |view, _, _| {
                    let state = view.selection.0.borrow();
                    assert!(state.layouts.values().any(|f| f.text.as_ref() == tex
                        && matches!(f.layout, FragmentLayout::Formula(..))));
                    (fragment_start_for(view, tex), fragment_end_for(view, tex))
                })
                .unwrap();
        visual.simulate_mouse_down(start, MouseButton::Right, Default::default());
        visual.simulate_mouse_up(start, MouseButton::Right, Default::default());
        window
            .update(visual, |_, _, cx| {
                assert_eq!(
                    cx.read_from_clipboard().unwrap().text().as_deref(),
                    Some(tex)
                )
            })
            .unwrap();
        visual.simulate_mouse_down(start, MouseButton::Left, Default::default());
        visual.simulate_mouse_move(end, MouseButton::Left, Default::default());
        visual.simulate_mouse_up(end, MouseButton::Left, Default::default());
        visual.run_until_parked();
        window
            .update(visual, |view, _, _| {
                assert_eq!(view.selected_text().as_deref(), Some(tex))
            })
            .unwrap();
    }

    #[gpui::test]
    fn drag_past_bottom_edge_autoscrolls_and_preserves_offscreen_selection(
        cx: &mut TestAppContext,
    ) {
        let body = numbered_paragraphs("Paragraph", 30);
        let window = selection_window(
            cx,
            vec![Row {
                role: "assistant".into(),
                text: body,
                first: true,
                sent_at: None,
                delivered: false,
            }],
        );
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        window
            .update(visual, |view, _, cx| {
                view.list.scroll_to(gpui::ListOffset {
                    item_ix: 0,
                    offset_in_item: px(0.),
                });
                cx.notify();
            })
            .unwrap();
        visual.run_until_parked();

        let (viewport, start, initial_scroll) = window
            .update(visual, |view, _, _| {
                (
                    view.viewport,
                    fragment_start_for(view, "Paragraph 00"),
                    -view.list.scroll_px_offset_for_scrollbar().y,
                )
            })
            .unwrap();

        visual.simulate_mouse_down(start, MouseButton::Left, Default::default());
        visual.run_until_parked();

        // Movement within the 3px drag threshold must not trigger autoscroll.
        visual.simulate_mouse_move(
            start + gpui::point(px(1.), px(1.)),
            MouseButton::Left,
            Default::default(),
        );
        visual
            .executor()
            .advance_clock(std::time::Duration::from_millis(80));
        visual.run_until_parked();
        window
            .update(visual, |view, _, _| {
                let state = view.selection.0.borrow();
                assert!(state.drag.as_ref().is_some_and(|d| !d.moved));
                assert!(state.drag.as_ref().is_some_and(|d| d.autoscroll.is_none()));
                assert_eq!(
                    -view.list.scroll_px_offset_for_scrollbar().y,
                    initial_scroll
                );
            })
            .unwrap();

        // Drag below the viewport edge and hold still: view scrolls and selection grows.
        let below = gpui::point(start.x, viewport.bottom() + px(48.));
        visual.simulate_mouse_move(below, MouseButton::Left, Default::default());
        for _ in 0..25 {
            visual
                .executor()
                .advance_clock(std::time::Duration::from_millis(16));
            visual.run_until_parked();
        }

        let (scrolled, selected_during_drag) = window
            .update(visual, |view, _, _| {
                assert!(view.selection.dragging());
                (
                    -view.list.scroll_px_offset_for_scrollbar().y,
                    view.selected_text().unwrap_or_default(),
                )
            })
            .unwrap();
        assert!(
            scrolled > initial_scroll + px(120.),
            "expected list to autoscroll down, before={initial_scroll:?}, after={scrolled:?}"
        );
        assert!(
            selected_during_drag.contains("Paragraph 00"),
            "expected off-screen start to stay selected: {selected_during_drag:?}"
        );
        assert!(
            selected_during_drag.contains("Paragraph 10")
                || selected_during_drag.contains("Paragraph 12")
                || selected_during_drag.contains("Paragraph 15"),
            "expected newly scrolled-in rows to be selected: {selected_during_drag:?}"
        );

        // Releasing the left button outside the viewport stops autoscroll immediately
        // and keeps the delayed menu anchor inside the viewport.
        visual.simulate_mouse_up(below, MouseButton::Left, Default::default());
        visual.run_until_parked();
        visual
            .executor()
            .advance_clock(MENU_DELAY + std::time::Duration::from_millis(80));
        visual.run_until_parked();

        window
            .update(visual, |view, _, _| {
                assert!(!view.selection.dragging());
                assert_eq!(-view.list.scroll_px_offset_for_scrollbar().y, scrolled);
                let menu = view
                    .selection
                    .0
                    .borrow()
                    .menu
                    .expect("selection menu should appear after release");
                assert!(
                    menu.x >= viewport.left()
                        && menu.x < viewport.right()
                        && menu.y >= viewport.top()
                        && menu.y < viewport.bottom(),
                    "menu anchor {menu:?} must remain inside viewport {viewport:?}"
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn drag_past_top_edge_autoscrolls_upward_and_escape_stops_timer(cx: &mut TestAppContext) {
        let body = numbered_paragraphs("Upper", 30);
        let window = selection_window(
            cx,
            vec![Row {
                role: "assistant".into(),
                text: body,
                first: true,
                sent_at: None,
                delivered: false,
            }],
        );
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();

        let (viewport, start, initial_top) = window
            .update(visual, |view, _, _| {
                (
                    view.viewport,
                    fragment_end_for(view, "Upper 29"),
                    view.list.logical_scroll_top(),
                )
            })
            .unwrap();
        assert!(initial_top.item_ix > 5);

        visual.simulate_mouse_down(start, MouseButton::Left, Default::default());
        visual.run_until_parked();

        let above = gpui::point(start.x, viewport.top() - px(48.));
        visual.simulate_mouse_move(above, MouseButton::Left, Default::default());
        for _ in 0..20 {
            visual
                .executor()
                .advance_clock(std::time::Duration::from_millis(16));
            visual.run_until_parked();
        }

        let (scrolled_top, text) = window
            .update(visual, |view, _, _| {
                (
                    view.list.logical_scroll_top(),
                    view.selected_text().unwrap_or_default(),
                )
            })
            .unwrap();
        assert!(
            scrolled_top.item_ix + 3 < initial_top.item_ix,
            "expected list to autoscroll up, before={initial_top:?}, after={scrolled_top:?}"
        );
        assert!(
            text.contains("Upper 29"),
            "expected starting bottom row to stay selected: {text:?}"
        );
        assert!(
            text.lines().count() > 5,
            "expected upward autoscroll to select multiple newly revealed rows: {text:?}"
        );

        // Pressing Escape cancels both selection and autoscroll immediately.
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        let after_escape = window
            .update(visual, |view, _, _| {
                assert!(!view.selection.dragging());
                assert!(view.selected_text().is_none());
                view.list.logical_scroll_top()
            })
            .unwrap();
        visual
            .executor()
            .advance_clock(std::time::Duration::from_millis(160));
        visual.run_until_parked();
        window
            .update(visual, |view, _, _| {
                let top = view.list.logical_scroll_top();
                assert_eq!(top.item_ix, after_escape.item_ix);
                assert_eq!(top.offset_in_item, after_escape.offset_in_item);
            })
            .unwrap();
    }

    #[gpui::test]
    fn drag_autoscroll_stays_within_single_response_boundary(cx: &mut TestAppContext) {
        let first_reply = numbered_paragraphs("FirstReply", 12);
        let second_reply = numbered_paragraphs("SecondReply", 12);
        let window = selection_window(
            cx,
            vec![
                Row {
                    role: "assistant".into(),
                    text: first_reply,
                    first: true,
                    sent_at: None,
                    delivered: false,
                },
                Row {
                    role: "user".into(),
                    text: "USER_PROMPT_BOUNDARY".into(),
                    first: true,
                    sent_at: None,
                    delivered: false,
                },
                Row {
                    role: "assistant".into(),
                    text: second_reply,
                    first: true,
                    sent_at: None,
                    delivered: false,
                },
            ],
        );
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        window
            .update(visual, |view, _, cx| {
                view.list.scroll_to(gpui::ListOffset {
                    item_ix: 0,
                    offset_in_item: px(0.),
                });
                cx.notify();
            })
            .unwrap();
        visual.run_until_parked();

        let (viewport, start) = window
            .update(visual, |view, _, _| {
                (view.viewport, fragment_start_for(view, "FirstReply 00"))
            })
            .unwrap();

        visual.simulate_mouse_down(start, MouseButton::Left, Default::default());
        visual.run_until_parked();
        let below = gpui::point(start.x, viewport.bottom() + px(80.));
        visual.simulate_mouse_move(below, MouseButton::Left, Default::default());
        for _ in 0..35 {
            visual
                .executor()
                .advance_clock(std::time::Duration::from_millis(16));
            visual.run_until_parked();
        }
        visual.simulate_mouse_up(below, MouseButton::Left, Default::default());
        visual.run_until_parked();

        window
            .update(visual, |view, _, _| {
                let selected = view.selected_text().unwrap_or_default();
                assert!(
                    selected.contains("FirstReply 00") && selected.contains("FirstReply 11"),
                    "expected selection to span first response: {selected:?}"
                );
                assert!(
                    !selected.contains("USER_PROMPT_BOUNDARY") && !selected.contains("SecondReply"),
                    "selection must not cross into another response: {selected:?}"
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn drag_selection_pauses_streaming_tail_follow(cx: &mut TestAppContext) {
        let initial = numbered_paragraphs("Stream", 24);
        let window = selection_window(
            cx,
            vec![Row {
                role: "assistant".into(),
                text: initial.clone(),
                first: true,
                sent_at: None,
                delivered: false,
            }],
        );
        window
            .update(cx, |view, _, cx| {
                view.streaming(true, cx);
            })
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();

        let (viewport, start) = window
            .update(visual, |view, _, _| {
                assert!(view.list.is_following_tail());
                (view.viewport, fragment_end_for(view, "Stream 23"))
            })
            .unwrap();

        visual.simulate_mouse_down(start, MouseButton::Left, Default::default());
        visual.run_until_parked();
        let above = gpui::point(start.x, viewport.top() - px(48.));
        visual.simulate_mouse_move(above, MouseButton::Left, Default::default());
        for _ in 0..10 {
            visual
                .executor()
                .advance_clock(std::time::Duration::from_millis(16));
            visual.run_until_parked();
        }

        let scrolled_before_stream = window
            .update(visual, |view, _, cx| {
                assert!(!view.list.is_following_tail());
                let pos = -view.list.scroll_px_offset_for_scrollbar().y;
                // Stream more output while the user is still dragging.
                let grown = format!("{initial}\n\n{}", numbered_paragraphs("StreamExtra", 8));
                view.patch(
                    0,
                    vec![Row {
                        role: "assistant".into(),
                        text: grown,
                        first: true,
                        sent_at: None,
                        delivered: false,
                    }],
                    cx,
                );
                pos
            })
            .unwrap();
        visual.run_until_parked();

        window
            .update(visual, |view, _, _| {
                assert!(
                    !view.list.is_following_tail(),
                    "streaming update during active drag must not resume tail-following"
                );
                assert_eq!(view.follow.offset, 0.);
                let pos_after = -view.list.scroll_px_offset_for_scrollbar().y;
                assert!(
                    pos_after <= scrolled_before_stream + px(2.),
                    "view must not jump back to bottom while dragging: before={scrolled_before_stream:?}, after={pos_after:?}"
                );
            })
            .unwrap();
        visual.simulate_mouse_up(above, MouseButton::Left, Default::default());
        visual.run_until_parked();
    }
}
