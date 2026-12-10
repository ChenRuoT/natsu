//! Select and copy the Swarm card's text: board posts, the plan summary and
//! read-only briefs. A smaller sibling of `transcript/selection.rs`: one text
//! at a time, with the same gestures (drag, double-click a word, triple-click
//! a line, shift-click to extend) and Ctrl/Cmd+C through the
//! `SwarmSelection` key context. A click that selects nothing on a mention
//! follows it, as the mention links did before.
use super::card::SwarmCard;
use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Context, Element, ElementId, FontWeight,
    GlobalElementId, HighlightStyle, InspectorElementId, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, StyledText, TextLayout,
    UnderlineStyle, Window, div, prelude::*, px, size,
};
use std::{cell::RefCell, collections::HashMap, ops::Range, rc::Rc};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Granularity {
    Character,
    Word,
    Line,
}

struct Drag {
    origin: Point<Pixels>,
    anchor: Range<usize>,
    granularity: Granularity,
    moved: bool,
}

/// One selectable text as it was last laid out.
struct Laid {
    text: SharedString,
    layout: TextLayout,
    /// Mention ranges and the post each one jumps to.
    links: Vec<(Range<usize>, u32)>,
}

#[derive(Default)]
struct State {
    /// The text the selection is in.
    key: Option<SharedString>,
    anchor: usize,
    head: usize,
    drag: Option<Drag>,
    laid: HashMap<SharedString, Laid>,
}

/// The card's selection, shared with the text elements that paint it.
#[derive(Clone, Default)]
pub(crate) struct CardSelection(Rc<RefCell<State>>);

impl CardSelection {
    fn range_in(&self, key: &SharedString, len: usize) -> Range<usize> {
        let state = self.0.borrow();
        if state.key.as_ref() != Some(key) {
            return 0..0;
        }
        let (a, b) = ordered(state.anchor, state.head);
        a.min(len)..b.min(len)
    }

    pub(crate) fn clear(&self) {
        let mut state = self.0.borrow_mut();
        state.key = None;
        state.anchor = 0;
        state.head = 0;
        state.drag = None;
    }

    fn active(&self) -> bool {
        let state = self.0.borrow();
        state.drag.is_some() || state.anchor != state.head
    }

    /// The selected text, or `None` when nothing is selected.
    pub(crate) fn selected_text(&self) -> Option<String> {
        let state = self.0.borrow();
        let laid = state.laid.get(state.key.as_ref()?)?;
        selected(&laid.text, state.anchor, state.head)
    }
}

fn ordered(a: usize, b: usize) -> (usize, usize) {
    if a <= b { (a, b) } else { (b, a) }
}

/// The text between two byte offsets, snapped to grapheme boundaries.
fn selected(text: &str, anchor: usize, head: usize) -> Option<String> {
    let (a, b) = ordered(anchor, head);
    let (a, b) = (snap(text, a), snap(text, b));
    (a < b).then(|| text[a..b].to_owned())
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

/// The unit a click at `byte` selects: nothing, its word, or its line.
fn unit(text: &str, byte: usize, granularity: Granularity) -> Range<usize> {
    let byte = snap(text, byte);
    match granularity {
        Granularity::Character => byte..byte,
        Granularity::Word => {
            let at = if byte >= text.len() {
                text.grapheme_indices(true)
                    .next_back()
                    .map_or(0, |(ix, _)| ix)
            } else {
                byte
            };
            text.split_word_bound_indices()
                .find(|(ix, s)| *ix <= at && at < *ix + s.len())
                .map(|(ix, s)| ix..ix + s.len())
                .unwrap_or(at..at)
        }
        Granularity::Line => {
            let start = text[..byte].rfind('\n').map_or(0, |ix| ix + 1);
            let end = text[byte..].find('\n').map_or(text.len(), |ix| byte + ix);
            start..end
        }
    }
}

/// The mention a click at `byte` lands on.
fn link_at(links: &[(Range<usize>, u32)], byte: usize) -> Option<u32> {
    links
        .iter()
        .find(|(range, _)| range.start <= byte && byte < range.end)
        .map(|(_, n)| *n)
}

/// How a mention reads inside selectable text: emphasized, and underlined
/// when it leads to a post.
pub(crate) fn mention_style(linked: bool) -> HighlightStyle {
    HighlightStyle {
        color: Some(super::glacier(1.)),
        font_weight: Some(FontWeight::MEDIUM),
        underline: linked.then(|| UnderlineStyle {
            thickness: px(1.),
            color: Some(super::glacier(0.5)),
            wavy: false,
        }),
        ..Default::default()
    }
}

impl SwarmCard {
    /// `text` as selectable text, `key` naming it among the card's texts.
    pub(super) fn selectable(
        &self,
        key: impl Into<SharedString>,
        text: impl Into<SharedString>,
        highlights: Vec<(Range<usize>, HighlightStyle)>,
        links: Vec<(Range<usize>, u32)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = key.into();
        let text = text.into();
        let styled = StyledText::new(text.clone()).with_highlights(highlights);
        let layout = styled.layout().clone();
        let (click_key, click_text, click_layout) = (key.clone(), text.clone(), layout.clone());
        div()
            .cursor(gpui::CursorStyle::IBeam)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    let byte = click_layout
                        .index_for_position(event.position)
                        .unwrap_or_else(|ix| ix);
                    let granularity = match event.click_count {
                        0 | 1 => Granularity::Character,
                        2 => Granularity::Word,
                        _ => Granularity::Line,
                    };
                    let range = unit(&click_text, byte, granularity);
                    let mut state = this.selection.0.borrow_mut();
                    let anchor = if event.modifiers.shift && state.key.as_ref() == Some(&click_key)
                    {
                        state.anchor..state.anchor
                    } else {
                        range.clone()
                    };
                    state.key = Some(click_key.clone());
                    state.anchor = anchor.start;
                    state.head = if range.start < anchor.start {
                        range.start
                    } else {
                        range.end
                    };
                    state.drag = Some(Drag {
                        origin: event.position,
                        anchor,
                        granularity,
                        moved: false,
                    });
                    drop(state);
                    window.focus(&this.selection_focus, cx);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(Painted {
                selection: self.selection.clone(),
                key,
                text,
                layout,
                links,
                child: styled.into_any_element(),
            })
            .into_any_element()
    }

    pub(super) fn move_selection(
        &mut self,
        event: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut state = self.selection.0.borrow_mut();
        let Some(drag) = state.drag.as_mut() else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            state.drag = None;
            return;
        }
        if !drag.moved {
            let delta = event.position - drag.origin;
            if delta.x.abs().max(delta.y.abs()) < px(3.) {
                return;
            }
            drag.moved = true;
        }
        let (anchor, granularity) = (drag.anchor.clone(), drag.granularity);
        let Some(laid) = state.key.as_ref().and_then(|key| state.laid.get(key)) else {
            return;
        };
        let byte = laid
            .layout
            .index_for_position(event.position)
            .unwrap_or_else(|ix| ix);
        let range = unit(&laid.text, byte, granularity);
        let (anchor, head) = if range.start < anchor.start {
            (anchor.end, range.start)
        } else {
            (anchor.start, range.end)
        };
        if state.anchor != anchor || state.head != head {
            state.anchor = anchor;
            state.head = head;
            drop(state);
            cx.notify();
        }
    }

    pub(super) fn finish_selection(
        &mut self,
        _: &MouseUpEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut state = self.selection.0.borrow_mut();
        let Some(drag) = state.drag.take() else {
            return;
        };
        let target = (!drag.moved
            && drag.granularity == Granularity::Character
            && state.anchor == state.head)
            .then(|| {
                let laid = state.laid.get(state.key.as_ref()?)?;
                link_at(&laid.links, state.anchor)
            })
            .flatten();
        drop(state);
        if let Some(n) = target {
            self.jump(n, cx);
        }
        cx.notify();
    }

    pub(super) fn copy_selection(
        &mut self,
        _: &crate::input::Copy,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(text) = self.selection.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            cx.stop_propagation();
        }
    }

    /// Clicks outside the card's text drop the selection; Escape too.
    pub(super) fn selection_root(
        &self,
        card: gpui::Stateful<gpui::Div>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        card.key_context("SwarmSelection")
            .on_action(cx.listener(Self::copy_selection))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.selection.active() {
                        this.selection.clear();
                        cx.notify();
                    }
                }),
            )
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && this.selection.active() {
                    this.selection.clear();
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .on_mouse_move(cx.listener(Self::move_selection))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::finish_selection))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::finish_selection))
            // Focus lives on an empty child, so clicking the card's buttons
            // leaves the composer focused; selecting text focuses it.
            .child(div().absolute().size_0().track_focus(&self.selection_focus))
    }
}

/// Records a text's layout for hit testing and paints its selection.
struct Painted {
    selection: CardSelection,
    key: SharedString,
    text: SharedString,
    layout: TextLayout,
    links: Vec<(Range<usize>, u32)>,
    child: AnyElement,
}

impl IntoElement for Painted {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for Painted {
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
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.prepaint(window, cx);
        self.selection.0.borrow_mut().laid.insert(
            self.key.clone(),
            Laid {
                text: self.text.clone(),
                layout: self.layout.clone(),
                links: std::mem::take(&mut self.links),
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
        let selected = self.selection.range_in(&self.key, self.text.len());
        if !selected.is_empty() {
            let bounds = self.layout.bounds();
            let height = self.layout.line_height();
            if let (Some(a), Some(b)) = (
                self.layout.position_for_index(selected.start),
                self.layout.position_for_index(selected.end),
            ) {
                let mut y = a.y;
                while y <= b.y {
                    let left = if y == a.y { a.x } else { bounds.left() };
                    let right = if y == b.y { b.x } else { bounds.right() };
                    if right > left {
                        window.paint_quad(gpui::fill(
                            Bounds::new(gpui::point(left, y), size(right - left, height)),
                            crate::theme::text_selection(),
                        ));
                    }
                    y += height;
                }
            }
        }
        self.child.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicks_select_nothing_a_word_or_a_line() {
        let text = "@lead merged src/a.rs\nnext line";
        assert_eq!(unit(text, 8, Granularity::Character), 8..8);
        assert_eq!(&text[unit(text, 8, Granularity::Word)], "merged");
        assert_eq!(
            &text[unit(text, 8, Granularity::Line)],
            "@lead merged src/a.rs"
        );
        assert_eq!(&text[unit(text, 25, Granularity::Line)], "next line");
        assert_eq!(&text[unit(text, text.len(), Granularity::Word)], "line");
    }

    #[test]
    fn the_selection_copies_whole_graphemes_in_either_direction() {
        let text = "完成 🙂 done";
        assert_eq!(selected(text, 0, 6).as_deref(), Some("完成"));
        assert_eq!(selected(text, 6, 0).as_deref(), Some("完成"));
        // A byte inside the emoji snaps back to its start.
        assert_eq!(selected(text, 7, 9), None);
        assert_eq!(selected(text, 3, 3), None);
        assert_eq!(selected(text, 0, 99).as_deref(), Some(text));
    }

    #[test]
    fn a_click_follows_only_the_mention_it_lands_on() {
        let links = vec![(0..5, 3), (10..14, 7)];
        assert_eq!(link_at(&links, 0), Some(3));
        assert_eq!(link_at(&links, 4), Some(3));
        assert_eq!(link_at(&links, 5), None);
        assert_eq!(link_at(&links, 13), Some(7));
    }

    #[test]
    fn selection_belongs_to_one_text() {
        let selection = CardSelection::default();
        {
            let mut state = selection.0.borrow_mut();
            state.key = Some("post-1".into());
            state.anchor = 9;
            state.head = 2;
        }
        assert_eq!(selection.range_in(&"post-1".into(), 20), 2..9);
        assert_eq!(selection.range_in(&"post-1".into(), 5), 2..5);
        assert_eq!(selection.range_in(&"post-2".into(), 20), 0..0);
        selection.clear();
        assert!(!selection.active());
        assert_eq!(selection.range_in(&"post-1".into(), 20), 0..0);
    }
}
