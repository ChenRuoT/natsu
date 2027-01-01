//! Shared accessible splitter primitive and single-pointer step controls.
//!
//! Unifies keyboard resizing (Arrow, Shift+Arrow, Home, End, Enter), AccessKit
//! `Role::Splitter` metadata and actions (`Increment`, `Decrement`, `SetValue`),
//! visible keyboard focus rings, and a compact single-click step popover
//! (WCAG 2.2 SC 2.5.7, SC 2.1.1, SC 2.4.7, SC 4.1.2).
use crate::{
    popover::{Align, Anchor, AnchorSlot, Side, popover},
    theme::{accent_color, content},
};
use gpui::{
    AnyElement, App, CursorStyle, Div, ElementId, FocusHandle, KeyDownEvent, MouseButton,
    SharedString, Stateful, Window, accesskit, div, prelude::*, px,
};
use natsu_core::i18n::tr;
use std::rc::Rc;

/// Orientation of a splitter divider (matches WAI-ARIA `separator` / AccessKit).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SplitterOrientation {
    /// Vertical divider separating left/right panes, adjusted with Left/Right arrows.
    Vertical,
    /// Horizontal divider separating top/bottom panes, adjusted with Up/Down arrows.
    Horizontal,
}

impl SplitterOrientation {
    pub(crate) fn accesskit(self) -> accesskit::Orientation {
        match self {
            Self::Vertical => accesskit::Orientation::Vertical,
            Self::Horizontal => accesskit::Orientation::Horizontal,
        }
    }

    pub(crate) fn cursor(self) -> CursorStyle {
        match self {
            Self::Vertical => CursorStyle::ResizeLeftRight,
            Self::Horizontal => CursorStyle::ResizeUpDown,
        }
    }

    pub(crate) fn popover_side(self) -> Side {
        match self {
            Self::Vertical => Side::Right,
            Self::Horizontal => Side::Top,
        }
    }
}

/// Numeric bounds, step increments, and direction semantics for a splitter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SplitterMetrics {
    pub value: f32,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    pub step: f32,
    pub large_step: f32,
    /// When `true`, moving Left/Up increases the value (e.g. right sidebar,
    /// review pane, bottom dock, or bottom commit graph).
    pub invert_axis: bool,
}

impl SplitterMetrics {
    pub(crate) fn pixels(value: f32, min: f32, max: f32, default: f32, invert_axis: bool) -> Self {
        Self {
            value,
            min,
            max: max.max(min),
            default,
            step: 16.,
            large_step: 64.,
            invert_axis,
        }
    }

    pub(crate) fn ratio(value: f32, min: f32, max: f32, default: f32, invert_axis: bool) -> Self {
        Self {
            value,
            min,
            max: max.max(min),
            default,
            step: 0.025,
            large_step: 0.1,
            invert_axis,
        }
    }
}

/// Discrete resize operation produced by keyboard, AccessKit, or step buttons.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SplitterAction {
    Step(f32),
    Set(f32),
    Min,
    Max,
    Reset,
}

/// Applies `action` to `metrics`, clamping to `[min, max]` and optionally rounding.
pub(crate) fn apply_splitter_action(
    metrics: SplitterMetrics,
    action: SplitterAction,
    round: bool,
) -> f32 {
    let max = metrics.max.max(metrics.min);
    let raw = match action {
        SplitterAction::Step(delta) => metrics.value + delta,
        SplitterAction::Set(value) => value,
        SplitterAction::Min => metrics.min,
        SplitterAction::Max => max,
        SplitterAction::Reset => metrics.default,
    };
    let clamped = raw.clamp(metrics.min, max);
    if round { clamped.round() } else { clamped }
}

/// Maps a focused splitter keystroke to a `SplitterAction`.
///
/// Ignores events with Control, Alt, or Platform modifiers so global workspace
/// and OS shortcuts never collide with splitter stepping.
pub(crate) fn splitter_action_from_key(
    event: &KeyDownEvent,
    orientation: SplitterOrientation,
    metrics: SplitterMetrics,
) -> Option<SplitterAction> {
    let m = event.keystroke.modifiers;
    if m.control || m.alt || m.platform || m.function {
        return None;
    }
    let step = if m.shift {
        metrics.large_step
    } else {
        metrics.step
    };
    let sign = if metrics.invert_axis { -1. } else { 1. };
    match (orientation, event.keystroke.key.as_str()) {
        (SplitterOrientation::Vertical, "left") | (SplitterOrientation::Horizontal, "up") => {
            Some(SplitterAction::Step(-step * sign))
        }
        (SplitterOrientation::Vertical, "right") | (SplitterOrientation::Horizontal, "down") => {
            Some(SplitterAction::Step(step * sign))
        }
        (_, "home") => Some(SplitterAction::Min),
        (_, "end") => Some(SplitterAction::Max),
        (_, "enter") => Some(SplitterAction::Reset),
        _ => None,
    }
}

/// Thin divider hairline inside a splitter handle: invisible at rest, revealed
/// on hover, active drag, or keyboard focus.
pub(crate) fn resize_border(vertical: bool, active: bool) -> Div {
    div()
        .absolute()
        .bg(content(0.12))
        .opacity(if active { 1. } else { 0. })
        .group_hover("resize-handle", |s| s.opacity(1.))
        .map(|d| {
            if vertical {
                d.top_0()
                    .h_full()
                    .left(gpui::relative(0.5))
                    .ml(px(-0.5))
                    .w(px(1.))
            } else {
                d.left_0()
                    .w_full()
                    .top(gpui::relative(0.5))
                    .mt(px(-0.5))
                    .h(px(1.))
            }
        })
}

/// Shared accessible splitter builder wrapping `Stateful<Div>`.
pub(crate) struct AccessibleSplitter {
    el: Stateful<Div>,
}

impl AccessibleSplitter {
    pub(crate) fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        orientation: SplitterOrientation,
        metrics: SplitterMetrics,
        focus: &FocusHandle,
        anchor: &AnchorSlot,
        on_action: impl Fn(SplitterAction, &mut Window, &mut App) + 'static,
    ) -> Self {
        let on_action = Rc::new(on_action);
        let key_action = on_action.clone();
        let key_focus = focus.clone();
        let inc_action = on_action.clone();
        let inc_focus = focus.clone();
        let dec_action = on_action.clone();
        let dec_focus = focus.clone();
        let set_action = on_action;
        let set_focus = focus.clone();

        let el = div()
            .id(id)
            .group("resize-handle")
            .track_focus(focus)
            .tab_index(0)
            .role(accesskit::Role::Splitter)
            .aria_label(label)
            .aria_orientation(orientation.accesskit())
            .aria_numeric_value(f64::from(metrics.value))
            .aria_min_numeric_value(f64::from(metrics.min))
            .aria_max_numeric_value(f64::from(metrics.max))
            .aria_numeric_value_step(f64::from(metrics.step))
            .cursor(orientation.cursor())
            .focus_visible(|s| {
                s.border_2()
                    .border_color(accent_color())
                    .bg(accent_color().opacity(0.22))
                    .rounded(px(2.))
            })
            .child(anchor.probe())
            .on_key_down(move |event, window, cx| {
                if let Some(action) = splitter_action_from_key(event, orientation, metrics) {
                    cx.stop_propagation();
                    key_action(action, window, cx);
                    window.focus(&key_focus, cx);
                }
            })
            .on_a11y_action(accesskit::Action::Increment, move |_, window, cx| {
                inc_action(SplitterAction::Step(metrics.step), window, cx);
                window.focus(&inc_focus, cx);
            })
            .on_a11y_action(accesskit::Action::Decrement, move |_, window, cx| {
                dec_action(SplitterAction::Step(-metrics.step), window, cx);
                window.focus(&dec_focus, cx);
            })
            .on_a11y_action(accesskit::Action::SetValue, move |data, window, cx| {
                if let Some(accesskit::ActionData::NumericValue(value)) = data {
                    set_action(SplitterAction::Set(*value as f32), window, cx);
                    window.focus(&set_focus, cx);
                }
            });
        Self { el }
    }

    pub(crate) fn into_div(self) -> Stateful<Div> {
        self.el
    }
}

/// Compact single-pointer step controls anchored to an active splitter
/// (WCAG 2.2 SC 2.5.7, Technique G219).
#[allow(clippy::too_many_arguments)]
pub(crate) fn splitter_step_popover(
    id: impl Into<ElementId>,
    label: SharedString,
    orientation: SplitterOrientation,
    metrics: SplitterMetrics,
    anchor: AnchorSlot,
    focus: FocusHandle,
    on_action: impl Fn(SplitterAction, &mut Window, &mut App) + 'static,
    on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let on_action = Rc::new(on_action);
    let can_decrease = metrics.value > metrics.min + 1e-4;
    let can_increase = metrics.value + 1e-4 < metrics.max;
    let can_reset = (metrics.value - metrics.default).abs() > 1e-4;

    let step_button = |btn_id: &'static str,
                       text: SharedString,
                       aria: SharedString,
                       enabled: bool,
                       action: SplitterAction| {
        let on_action = on_action.clone();
        let focus = focus.clone();
        div()
            .id(btn_id)
            .debug_selector(move || btn_id.into())
            .role(accesskit::Role::Button)
            .aria_label(aria)
            .h(px(26.))
            .min_w(px(28.))
            .px(px(8.))
            .rounded_md()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(12.))
            .text_color(if enabled { content(0.9) } else { content(0.35) })
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(content(0.08)).text_color(content(1.)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        on_action(action, window, cx);
                        window.focus(&focus, cx);
                    })
            })
            .child(text)
    };

    popover(id, Anchor::Slot(anchor.clone()))
        .side(orientation.popover_side())
        .align(Align::Center)
        .gap(6.)
        .padding(8.)
        .priority(80)
        .without_animation()
        .ignore(anchor)
        .on_dismiss(on_dismiss)
        .child(
            div()
                .id("splitter-step-controls")
                .debug_selector(|| "splitter-step-controls".into())
                .role(accesskit::Role::Group)
                .aria_label(label)
                .p(px(4.))
                .flex()
                .items_center()
                .gap(px(4.))
                .child(step_button(
                    "splitter-step-decrease",
                    "−".into(),
                    tr("Decrease size").into(),
                    can_decrease,
                    SplitterAction::Step(-metrics.step),
                ))
                .child(step_button(
                    "splitter-step-reset",
                    tr("Reset").into(),
                    tr("Reset size").into(),
                    can_reset,
                    SplitterAction::Reset,
                ))
                .child(step_button(
                    "splitter-step-increase",
                    "+".into(),
                    tr("Increase size").into(),
                    can_increase,
                    SplitterAction::Step(metrics.step),
                )),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Keystroke, Modifiers};

    fn key(name: &str, shift: bool) -> KeyDownEvent {
        KeyDownEvent {
            keystroke: Keystroke {
                modifiers: Modifiers {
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
    fn splitter_action_clamps_and_rounds_pixel_and_ratio_metrics() {
        let px_metrics = SplitterMetrics::pixels(260., 200., 560., 260., false);
        assert_eq!(
            apply_splitter_action(px_metrics, SplitterAction::Step(16.), true),
            276.
        );
        assert_eq!(
            apply_splitter_action(px_metrics, SplitterAction::Step(-200.), true),
            200.
        );
        assert_eq!(
            apply_splitter_action(px_metrics, SplitterAction::Step(500.), true),
            560.
        );
        assert_eq!(
            apply_splitter_action(px_metrics, SplitterAction::Min, true),
            200.
        );
        assert_eq!(
            apply_splitter_action(px_metrics, SplitterAction::Max, true),
            560.
        );
        assert_eq!(
            apply_splitter_action(px_metrics, SplitterAction::Reset, true),
            260.
        );

        let ratio = SplitterMetrics::ratio(0.5, 0.15, 0.85, 0.5, true);
        assert!(
            (apply_splitter_action(ratio, SplitterAction::Step(0.025), false) - 0.525).abs() < 1e-6
        );
        assert!(
            (apply_splitter_action(ratio, SplitterAction::Set(0.99), false) - 0.85).abs() < 1e-6
        );
        assert!(
            (apply_splitter_action(ratio, SplitterAction::Set(0.01), false) - 0.15).abs() < 1e-6
        );
    }

    #[test]
    fn splitter_key_mapping_respects_orientation_shift_inversion_and_modifiers() {
        let normal = SplitterMetrics::pixels(260., 200., 560., 260., false);
        assert_eq!(
            splitter_action_from_key(&key("right", false), SplitterOrientation::Vertical, normal),
            Some(SplitterAction::Step(16.))
        );
        assert_eq!(
            splitter_action_from_key(&key("left", true), SplitterOrientation::Vertical, normal),
            Some(SplitterAction::Step(-64.))
        );
        assert_eq!(
            splitter_action_from_key(&key("up", false), SplitterOrientation::Vertical, normal),
            None
        );
        assert_eq!(
            splitter_action_from_key(&key("home", false), SplitterOrientation::Vertical, normal),
            Some(SplitterAction::Min)
        );
        assert_eq!(
            splitter_action_from_key(&key("end", false), SplitterOrientation::Vertical, normal),
            Some(SplitterAction::Max)
        );
        assert_eq!(
            splitter_action_from_key(&key("enter", false), SplitterOrientation::Vertical, normal),
            Some(SplitterAction::Reset)
        );

        let inverted = SplitterMetrics::pixels(300., 240., 500., 300., true);
        assert_eq!(
            splitter_action_from_key(&key("left", false), SplitterOrientation::Vertical, inverted),
            Some(SplitterAction::Step(16.))
        );
        assert_eq!(
            splitter_action_from_key(&key("up", false), SplitterOrientation::Horizontal, inverted),
            Some(SplitterAction::Step(16.))
        );

        // Modified shortcuts (Alt/Ctrl/Cmd) are left to workspace/OS handlers.
        let mut alt_left = key("left", false);
        alt_left.keystroke.modifiers.alt = true;
        assert_eq!(
            splitter_action_from_key(&alt_left, SplitterOrientation::Vertical, normal),
            None
        );
    }
}
