//! Composite keyboard navigation (`tab_group()` + roving `tab_stop`) and shared
//! focusable interactive row primitives.
//!
//! Composite widgets (rails, lists, toolbars, radio groups, tab strips) expose a
//! single Tab stop in visual order (avoiding positive `tab_index` values per WCAG
//! 2.2 F44) and move focus across siblings with Arrow keys, Home, and End.

use crate::theme;
#[cfg(test)]
use gpui::Orientation;
use gpui::{
    App, Div, ElementId, FocusHandle, KeyDownEvent, Role, SharedString, Stateful, Window, div,
    prelude::*,
};

/// Axis along which arrow keys move focus inside a composite container.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NavOrientation {
    Horizontal,
    Vertical,
}

#[cfg(test)]
impl NavOrientation {
    fn aria(self) -> Orientation {
        match self {
            Self::Horizontal => Orientation::Horizontal,
            Self::Vertical => Orientation::Vertical,
        }
    }
}

/// Roving-focus state for a composite widget (list, rail, toolbar, tab strip, or
/// radio group). Owns one [`FocusHandle`] per sibling item so Tab enters the
/// group once at `active`, while arrow keys, Home, and End move focus across
/// siblings without adding every item to the global Tab sequence.
#[derive(Default)]
pub(crate) struct CompositeFocus {
    handles: Vec<FocusHandle>,
    active: usize,
}

impl CompositeFocus {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Resize the tracked handles to match the current item count.
    pub(crate) fn sync(&mut self, len: usize, cx: &mut App) {
        if self.handles.len() < len {
            self.handles
                .resize_with(len, || cx.focus_handle().tab_index(0));
        } else if self.handles.len() > len {
            self.handles.truncate(len);
        }
        if len == 0 {
            self.active = 0;
        } else if self.active >= len {
            self.active = len - 1;
        }
    }

    #[cfg(test)]
    pub(crate) fn active(&self) -> usize {
        self.active
    }

    pub(crate) fn set_active(&mut self, index: usize) {
        if self.handles.is_empty() {
            self.active = 0;
        } else {
            self.active = index.min(self.handles.len() - 1);
        }
    }

    /// Returns a cloned [`FocusHandle`] configured with `tab_index(0)` and
    /// `tab_stop(index == active)` for passing to `.track_focus(...)`.
    pub(crate) fn handle(&self, index: usize) -> Option<FocusHandle> {
        self.handles
            .get(index)
            .map(|h| h.clone().tab_index(0).tab_stop(index == self.active))
    }

    pub(crate) fn is_tab_stop(&self, index: usize) -> bool {
        index == self.active
    }

    /// Handle arrow keys, Home, and End when one of the composite items currently
    /// holds keyboard focus. Returns `Some(new_index)` only when a navigation key
    /// was handled; callers should call `cx.stop_propagation()` and `cx.notify()`
    /// only in that case so text inputs and global shortcuts stay untouched.
    pub(crate) fn handle_key_down(
        &mut self,
        orientation: NavOrientation,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<usize> {
        if self.handles.is_empty() || event.keystroke.modifiers.modified() {
            return None;
        }
        let current = self.handles.iter().position(|h| h.is_focused(window))?;
        let len = self.handles.len();
        let next = match (orientation, event.keystroke.key.as_str()) {
            (NavOrientation::Vertical, "up") | (NavOrientation::Horizontal, "left") => {
                if current == 0 { len - 1 } else { current - 1 }
            }
            (NavOrientation::Vertical, "down") | (NavOrientation::Horizontal, "right") => {
                (current + 1) % len
            }
            (_, "home") => 0,
            (_, "end") => len - 1,
            _ => return None,
        };
        self.active = next;
        window.focus(&self.handles[next], cx);
        Some(next)
    }
}

/// Composite widget container built on GPUI's `tab_group()` with explicit
/// `aria_orientation`.
#[cfg(test)]
pub(crate) fn composite_container(
    id: impl Into<ElementId>,
    orientation: NavOrientation,
) -> Stateful<Div> {
    div()
        .id(id)
        .tab_group()
        .aria_orientation(orientation.aria())
}

/// Decorate an existing focusable element as an item in a [`CompositeFocus`]
/// group, exposing it as a Tab stop only when `is_active` is true.
pub(crate) fn apply_composite_item<E: InteractiveElement>(
    el: E,
    handle: &FocusHandle,
    is_active: bool,
) -> E {
    let handle = handle.clone().tab_index(0).tab_stop(is_active);
    el.track_focus(&handle)
        .tab_index(0)
        .tab_stop(is_active)
        .focus_visible(theme::focus_ring)
}

/// Create a focusable composite item `div()` tracked by `handle`.
#[cfg(test)]
pub(crate) fn composite_item(
    id: impl Into<ElementId>,
    handle: &FocusHandle,
    is_active: bool,
) -> Stateful<Div> {
    apply_composite_item(div().id(id), handle, is_active)
}

/// Shared focusable interactive row primitive with `.tab_index(0)` and
/// `.focus_visible(theme::focus_ring)` for repeated clickable cards and list
/// items.
pub(crate) fn focusable_row(id: impl Into<ElementId>) -> Stateful<Div> {
    div().id(id).tab_index(0).focus_visible(theme::focus_ring)
}

/// Shared focusable interactive row primitive with explicit AccessKit role and
/// label.
pub(crate) fn interactive_row(
    id: impl Into<ElementId>,
    role: Role,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    focusable_row(id).role(role).aria_label(label)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, TestAppContext, VisualTestContext};
    use std::cell::Cell;
    use std::rc::Rc;

    struct CompositeHarness {
        before: FocusHandle,
        after: FocusHandle,
        nav: CompositeFocus,
        orientation: NavOrientation,
        activated: Rc<Cell<Option<usize>>>,
    }

    impl Render for CompositeHarness {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.nav.sync(3, cx);
            let orientation = self.orientation;
            let activated = self.activated.clone();
            div()
                .flex()
                .flex_col()
                .child(
                    div().tab_group().child(
                        div()
                            .id("before")
                            .track_focus(&self.before)
                            .tab_index(0)
                            .child("Before"),
                    ),
                )
                .child(
                    composite_container("group", orientation)
                        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                            if this
                                .nav
                                .handle_key_down(orientation, event, window, cx)
                                .is_some()
                            {
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
                        .children((0..3).map(|ix| {
                            let handle = self.nav.handle(ix).unwrap();
                            let active = self.nav.is_tab_stop(ix);
                            let activated = activated.clone();
                            composite_item(("item", ix), &handle, active)
                                .role(Role::ListItem)
                                .aria_selected(active)
                                .on_click(move |_, _, _| {
                                    activated.set(Some(ix));
                                })
                                .child(format!("Item {ix}"))
                        })),
                )
                .child(
                    div().tab_group().child(
                        div()
                            .id("after")
                            .track_focus(&self.after)
                            .tab_index(0)
                            .child("After"),
                    ),
                )
        }
    }

    #[gpui::test]
    fn composite_navigation_uses_single_tab_stop_and_arrow_keys(cx: &mut TestAppContext) {
        let activated = Rc::new(Cell::new(None));
        let activated_view = activated.clone();
        let (view, visual) = cx.add_window_view(|_, cx| CompositeHarness {
            before: cx.focus_handle().tab_index(0).tab_stop(true),
            after: cx.focus_handle().tab_index(0).tab_stop(true),
            nav: CompositeFocus::new(),
            orientation: NavOrientation::Vertical,
            activated: activated_view,
        });
        let visual: &mut VisualTestContext = visual;
        visual.run_until_parked();

        // Focus `before`, then Tab once -> lands on item 0 (the single active stop).
        visual.update(|window, cx| {
            let before = view.read(cx).before.clone();
            window.focus(&before, cx);
        });
        visual.run_until_parked();
        visual.update(|window, cx| window.focus_next(cx));
        visual.run_until_parked();
        view.read_with(visual, |this, _| {
            assert_eq!(this.nav.active(), 0);
        });
        visual.update(|window, cx| {
            let h0 = view.read(cx).nav.handle(0).unwrap();
            assert!(h0.is_focused(window));
        });

        // ArrowDown moves focus to item 1, End moves to item 2, Home moves back to 0.
        visual.simulate_keystrokes("down");
        visual.run_until_parked();
        visual.update(|window, cx| {
            let h1 = view.read(cx).nav.handle(1).unwrap();
            assert!(h1.is_focused(window));
            assert_eq!(view.read(cx).nav.active(), 1);
        });

        // Pressing and releasing Enter activates item 1's on_click handler.
        visual.simulate_keystrokes("enter");
        visual.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
        });
        visual.run_until_parked();
        assert_eq!(activated.get(), Some(1));

        // End jumps to last item (2); Home jumps to first item (0).
        visual.simulate_keystrokes("end");
        visual.run_until_parked();
        assert_eq!(view.read_with(visual, |this, _| this.nav.active()), 2);

        visual.simulate_keystrokes("home");
        visual.run_until_parked();
        assert_eq!(view.read_with(visual, |this, _| this.nav.active()), 0);

        // Tab once from the composite group exits straight to `after` (skipping items 1 and 2).
        visual.update(|window, cx| window.focus_next(cx));
        visual.run_until_parked();
        visual.update(|window, cx| {
            assert!(view.read(cx).after.is_focused(window));
        });
    }
}
