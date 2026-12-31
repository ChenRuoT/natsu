//! Shared reorderable item primitive for keyboard and single-pointer reordering.
//!
//! Adds focused keyboard move shortcuts (`Alt+Arrow`, `Alt+Shift+Arrow`,
//! `Alt+Home`/`End`), standard single-pointer `popover.rs` menu actions
//! (`Move Earlier`, `Move Later`, `Move to Start`, `Move to End`), and
//! AccessKit `aria_position_in_set` / `aria_size_of_set` metadata while keeping
//! existing pointer drag-and-drop active (WCAG 2.2 SC 2.5.7, SC 2.1.1, SC 4.1.2).
use crate::{
    popover::{MenuAction, MenuItem},
    theme::accent_color,
};
use gpui::{App, Div, FocusHandle, KeyDownEvent, Stateful, Window, prelude::*};
use natsu_core::i18n::tr;

/// Layout axis of a reorderable collection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReorderAxis {
    Horizontal,
    Vertical,
}

/// Discrete reorder operations for keyboard shortcuts and context menus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(clippy::enum_variant_names)]
pub(crate) enum ReorderAction {
    MoveEarlier,
    MoveLater,
    MoveToStart,
    MoveToEnd,
}

pub(crate) const MENU_MOVE_EARLIER: &str = "reorder-earlier";
pub(crate) const MENU_MOVE_LATER: &str = "reorder-later";
pub(crate) const MENU_MOVE_START: &str = "reorder-start";
pub(crate) const MENU_MOVE_END: &str = "reorder-end";

/// Computes the destination index for `action` on an item at `index` in a
/// collection of length `count`, returning `None` when already at the bound.
pub(crate) fn reorder_target_index(
    index: usize,
    count: usize,
    action: ReorderAction,
) -> Option<usize> {
    if count < 2 || index >= count {
        return None;
    }
    match action {
        ReorderAction::MoveEarlier => index.checked_sub(1),
        ReorderAction::MoveLater => (index + 1 < count).then_some(index + 1),
        ReorderAction::MoveToStart => (index > 0).then_some(0),
        ReorderAction::MoveToEnd => (index + 1 < count).then_some(count - 1),
    }
}

/// Moves the element at `from` to `to` in `items` if both indices are in bounds
/// and distinct. Returns `true` when the order changed.
pub(crate) fn apply_reorder<T>(items: &mut Vec<T>, from: usize, to: usize) -> bool {
    if from == to || from >= items.len() || to >= items.len() {
        return false;
    }
    let item = items.remove(from);
    items.insert(to, item);
    true
}

/// Maps a focused reorderable item's keystroke to a `ReorderAction`.
///
/// Only bound on focused items (`on_key_down`) using `Alt` + navigation keys so
/// it never intercepts text editing or global workspace shortcuts.
pub(crate) fn reorder_action_from_key(
    event: &KeyDownEvent,
    axis: ReorderAxis,
) -> Option<ReorderAction> {
    let m = event.keystroke.modifiers;
    if !m.alt || m.control || m.platform || m.function {
        return None;
    }
    match (axis, event.keystroke.key.as_str(), m.shift) {
        (ReorderAxis::Horizontal, "left", false) | (ReorderAxis::Vertical, "up", false) => {
            Some(ReorderAction::MoveEarlier)
        }
        (ReorderAxis::Horizontal, "right", false) | (ReorderAxis::Vertical, "down", false) => {
            Some(ReorderAction::MoveLater)
        }
        (ReorderAxis::Horizontal, "left", true)
        | (ReorderAxis::Vertical, "up", true)
        | (_, "home", _) => Some(ReorderAction::MoveToStart),
        (ReorderAxis::Horizontal, "right", true)
        | (ReorderAxis::Vertical, "down", true)
        | (_, "end", _) => Some(ReorderAction::MoveToEnd),
        _ => None,
    }
}

/// Standard single-pointer reorder actions for `popover.rs` menus.
pub(crate) fn reorder_menu_items(index: usize, count: usize) -> Vec<MenuItem> {
    let can_earlier = reorder_target_index(index, count, ReorderAction::MoveEarlier).is_some();
    let can_later = reorder_target_index(index, count, ReorderAction::MoveLater).is_some();
    vec![
        MenuAction::new(MENU_MOVE_EARLIER, tr("Move Earlier"))
            .disabled(!can_earlier)
            .into(),
        MenuAction::new(MENU_MOVE_LATER, tr("Move Later"))
            .disabled(!can_later)
            .into(),
        MenuAction::new(MENU_MOVE_START, tr("Move to Start"))
            .disabled(!can_earlier)
            .into(),
        MenuAction::new(MENU_MOVE_END, tr("Move to End"))
            .disabled(!can_later)
            .into(),
    ]
}

/// Maps a menu action ID emitted by `reorder_menu_items` back to `ReorderAction`.
pub(crate) fn reorder_action_from_menu_id(id: &str) -> Option<ReorderAction> {
    match id {
        MENU_MOVE_EARLIER => Some(ReorderAction::MoveEarlier),
        MENU_MOVE_LATER => Some(ReorderAction::MoveLater),
        MENU_MOVE_START => Some(ReorderAction::MoveToStart),
        MENU_MOVE_END => Some(ReorderAction::MoveToEnd),
        _ => None,
    }
}

/// Wires focusability, visible focus ring, AccessKit set position/size, and
/// focused keyboard reorder shortcuts onto a reorderable `Stateful<Div>`.
pub(crate) fn configure_reorderable_item(
    el: Stateful<Div>,
    axis: ReorderAxis,
    index: usize,
    count: usize,
    focus: &FocusHandle,
    on_reorder: impl Fn(ReorderAction, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let keep_focus = focus.clone();
    el.track_focus(focus)
        .tab_index(0)
        .aria_position_in_set(index + 1)
        .aria_size_of_set(count)
        .focus_visible(|s| s.border_2().border_color(accent_color()))
        .on_key_down(move |event, window, cx| {
            if let Some(action) = reorder_action_from_key(event, axis) {
                cx.stop_propagation();
                on_reorder(action, window, cx);
                window.focus(&keep_focus, cx);
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Keystroke, Modifiers};

    fn alt_key(name: &str, shift: bool) -> KeyDownEvent {
        KeyDownEvent {
            keystroke: Keystroke {
                modifiers: Modifiers {
                    alt: true,
                    shift,
                    ..Default::default()
                },
                key: name.into(),
                key_char: None,
            },
            is_held: false,
            prefer_character_input: false,
        }
    }

    #[test]
    fn target_index_respects_bounds() {
        assert_eq!(reorder_target_index(0, 0, ReorderAction::MoveLater), None);
        assert_eq!(reorder_target_index(0, 1, ReorderAction::MoveLater), None);
        assert_eq!(reorder_target_index(0, 3, ReorderAction::MoveEarlier), None);
        assert_eq!(reorder_target_index(0, 3, ReorderAction::MoveToStart), None);
        assert_eq!(
            reorder_target_index(0, 3, ReorderAction::MoveLater),
            Some(1)
        );
        assert_eq!(
            reorder_target_index(0, 3, ReorderAction::MoveToEnd),
            Some(2)
        );
        assert_eq!(
            reorder_target_index(2, 3, ReorderAction::MoveEarlier),
            Some(1)
        );
        assert_eq!(
            reorder_target_index(2, 3, ReorderAction::MoveToStart),
            Some(0)
        );
        assert_eq!(reorder_target_index(2, 3, ReorderAction::MoveLater), None);
        assert_eq!(reorder_target_index(2, 3, ReorderAction::MoveToEnd), None);
        assert_eq!(reorder_target_index(5, 3, ReorderAction::MoveEarlier), None);
    }

    #[test]
    fn apply_reorder_moves_items_and_rejects_out_of_bounds() {
        let mut items = vec!["a", "b", "c"];
        assert!(apply_reorder(&mut items, 0, 2));
        assert_eq!(items, vec!["b", "c", "a"]);
        assert!(apply_reorder(&mut items, 2, 1));
        assert_eq!(items, vec!["b", "a", "c"]);
        assert!(!apply_reorder(&mut items, 1, 1));
        assert!(!apply_reorder(&mut items, 3, 0));
        assert!(!apply_reorder(&mut items, 0, 3));
    }

    #[test]
    fn key_mapping_matches_axis_and_menu_ids_round_trip() {
        assert_eq!(
            reorder_action_from_key(&alt_key("left", false), ReorderAxis::Horizontal),
            Some(ReorderAction::MoveEarlier)
        );
        assert_eq!(
            reorder_action_from_key(&alt_key("right", false), ReorderAxis::Horizontal),
            Some(ReorderAction::MoveLater)
        );
        assert_eq!(
            reorder_action_from_key(&alt_key("left", true), ReorderAxis::Horizontal),
            Some(ReorderAction::MoveToStart)
        );
        assert_eq!(
            reorder_action_from_key(&alt_key("right", true), ReorderAxis::Horizontal),
            Some(ReorderAction::MoveToEnd)
        );
        assert_eq!(
            reorder_action_from_key(&alt_key("up", false), ReorderAxis::Vertical),
            Some(ReorderAction::MoveEarlier)
        );
        assert_eq!(
            reorder_action_from_key(&alt_key("down", false), ReorderAxis::Vertical),
            Some(ReorderAction::MoveLater)
        );
        assert_eq!(
            reorder_action_from_key(&alt_key("home", false), ReorderAxis::Vertical),
            Some(ReorderAction::MoveToStart)
        );
        assert_eq!(
            reorder_action_from_key(&alt_key("end", false), ReorderAxis::Horizontal),
            Some(ReorderAction::MoveToEnd)
        );
        assert_eq!(
            reorder_action_from_key(&alt_key("up", false), ReorderAxis::Horizontal),
            None
        );

        assert_eq!(
            reorder_action_from_menu_id(MENU_MOVE_EARLIER),
            Some(ReorderAction::MoveEarlier)
        );
        assert_eq!(
            reorder_action_from_menu_id(MENU_MOVE_LATER),
            Some(ReorderAction::MoveLater)
        );
        assert_eq!(
            reorder_action_from_menu_id(MENU_MOVE_START),
            Some(ReorderAction::MoveToStart)
        );
        assert_eq!(
            reorder_action_from_menu_id(MENU_MOVE_END),
            Some(ReorderAction::MoveToEnd)
        );
        assert_eq!(reorder_action_from_menu_id("other"), None);
    }
}
