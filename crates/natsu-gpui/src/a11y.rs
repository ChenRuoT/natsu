//! Shared accessible widget builders enforcing WCAG 2.2 SC 4.1.2 (Name, Role,
//! Value) semantics at compile time.
//!
//! Sliders, switches, and checkboxes across `natsu-gpui` should be constructed
//! through [`a11y_slider`], [`a11y_switch`], and [`a11y_checkbox`] so every
//! control exposes a localized accessible name, proper AccessKit role/value
//! attributes, and assistive-technology action handlers.

use gpui::{
    AccessibleAction, App, Div, ElementId, Role, SharedString, Stateful, Toggled, Window, div,
    prelude::*,
};

/// Outline without changing measured layout.
pub(crate) fn focus_ring(style: gpui::StyleRefinement) -> gpui::StyleRefinement {
    style.shadow(vec![gpui::BoxShadow {
        color: crate::theme::content(0.85),
        offset: Default::default(),
        blur_radius: gpui::px(0.),
        spread_radius: gpui::px(2.),
        inset: false,
    }])
}

/// Numeric value, bounds, and step for an accessible slider control.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SliderSpec {
    pub value: f64,
    pub min: f64,
    pub max: f64,
    pub step: f64,
}

impl SliderSpec {
    pub(crate) fn normalized(self) -> Self {
        let min = if self.min.is_finite() { self.min } else { 0.0 };
        let max = if self.max.is_finite() && self.max >= min {
            self.max
        } else {
            min
        };
        let step = if self.step.is_finite() && self.step > 0.0 {
            self.step
        } else {
            1.0
        };
        let value = if self.value.is_finite() {
            self.value.clamp(min, max)
        } else {
            min
        };
        Self {
            value,
            min,
            max,
            step,
        }
    }

    pub(crate) fn incremented(self) -> f64 {
        let spec = self.normalized();
        (spec.value + spec.step).clamp(spec.min, spec.max)
    }

    pub(crate) fn decremented(self) -> f64 {
        let spec = self.normalized();
        (spec.value - spec.step).clamp(spec.min, spec.max)
    }

    pub(crate) fn parse_set_value(self, data: Option<&gpui::accesskit::ActionData>) -> Option<f64> {
        let spec = self.normalized();
        let raw = match data {
            Some(gpui::accesskit::ActionData::NumericValue(v)) => Some(*v),
            Some(gpui::accesskit::ActionData::Value(s)) => s.parse::<f64>().ok(),
            _ => None,
        };
        raw.filter(|v| v.is_finite())
            .map(|v| v.clamp(spec.min, spec.max))
    }
}

/// Converts a boolean checked/on state to AccessKit [`Toggled`].
pub(crate) fn toggled(on: bool) -> Toggled {
    if on { Toggled::True } else { Toggled::False }
}

/// Shared accessible slider builder.
///
/// Emits `Role::Slider`, localized `aria_label`, numeric value/min/max/step,
/// keyboard focusability (`focusable` + `tab_index(0)`), and `on_a11y_action`
/// handlers for `Increment`, `Decrement`, and `SetValue`.
pub(crate) fn a11y_slider(
    id: impl Into<ElementId>,
    aria_label: impl Into<SharedString>,
    spec: SliderSpec,
    on_change: impl Fn(f64, &mut Window, &mut App) + Clone + 'static,
) -> Stateful<Div> {
    let spec = spec.normalized();
    let inc = on_change.clone();
    let dec = on_change.clone();
    let set = on_change;

    div()
        .id(id)
        .role(Role::Slider)
        .aria_label(aria_label.into())
        .aria_numeric_value(spec.value)
        .aria_min_numeric_value(spec.min)
        .aria_max_numeric_value(spec.max)
        .aria_numeric_value_step(spec.step)
        .focusable()
        .tab_index(0)
        .focus_visible(focus_ring)
        .on_a11y_action(AccessibleAction::Increment, move |_, window, cx| {
            inc(spec.incremented(), window, cx);
        })
        .on_a11y_action(AccessibleAction::Decrement, move |_, window, cx| {
            dec(spec.decremented(), window, cx);
        })
        .on_a11y_action(AccessibleAction::SetValue, move |data, window, cx| {
            if let Some(next) = spec.parse_set_value(data) {
                set(next, window, cx);
            }
        })
}

/// Standard one-dimensional keyboard controls. Color pickers and other
/// sliders with custom key mappings use the underlying builder directly.
pub(crate) fn linear_slider(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    spec: SliderSpec,
    change: impl Fn(f64, &mut Window, &mut App) + Clone + 'static,
) -> Stateful<Div> {
    let spec = spec.normalized();
    a11y_slider(id, label, spec, change.clone()).on_key_down(move |event, window, cx| {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let next = match event.keystroke.key.as_str() {
            "right" | "up" => spec.incremented(),
            "left" | "down" => spec.decremented(),
            "home" => spec.min,
            "end" => spec.max,
            _ => return,
        };
        cx.stop_propagation();
        if next != spec.value {
            change(next, window, cx);
        }
    })
}

/// Shared accessible switch builder.
///
/// Emits `Role::Switch`, localized `aria_label`, `aria_toggled`, and click /
/// assistive-technology click handlers that pass the toggled boolean state.
pub(crate) fn a11y_switch(
    id: impl Into<ElementId>,
    aria_label: impl Into<SharedString>,
    checked: bool,
    on_toggle: impl Fn(bool, &mut Window, &mut App) + Clone + 'static,
) -> Stateful<Div> {
    let click_toggle = on_toggle.clone();
    let a11y_toggle = on_toggle;
    div()
        .id(id)
        .role(Role::Switch)
        .aria_label(aria_label.into())
        .aria_toggled(toggled(checked))
        .tab_index(0)
        .focus_visible(focus_ring)
        .on_click(move |_, window, cx| click_toggle(!checked, window, cx))
        .on_a11y_action(AccessibleAction::Click, move |_, window, cx| {
            a11y_toggle(!checked, window, cx);
        })
}

/// Shared accessible checkbox builder.
///
/// Emits `Role::CheckBox`, localized `aria_label`, `aria_toggled`, and click /
/// assistive-technology click handlers that pass the toggled boolean state.
pub(crate) fn a11y_checkbox(
    id: impl Into<ElementId>,
    aria_label: impl Into<SharedString>,
    checked: bool,
    on_toggle: impl Fn(bool, &mut Window, &mut App) + Clone + 'static,
) -> Stateful<Div> {
    let click_toggle = on_toggle.clone();
    let a11y_toggle = on_toggle;
    div()
        .id(id)
        .role(Role::CheckBox)
        .aria_label(aria_label.into())
        .aria_toggled(toggled(checked))
        .tab_index(0)
        .focus_visible(focus_ring)
        .on_click(move |_, window, cx| click_toggle(!checked, window, cx))
        .on_a11y_action(AccessibleAction::Click, move |_, window, cx| {
            a11y_toggle(!checked, window, cx);
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Render, TestAppContext};

    #[test]
    fn slider_spec_clamps_steps_and_parses_set_value() {
        let spec = SliderSpec {
            value: 120.0,
            min: 0.0,
            max: 100.0,
            step: 5.0,
        };
        assert_eq!(spec.normalized().value, 100.0);
        assert_eq!(spec.incremented(), 100.0);
        assert_eq!(spec.decremented(), 95.0);
        assert_eq!(
            spec.parse_set_value(Some(&gpui::accesskit::ActionData::NumericValue(42.5))),
            Some(42.5)
        );
        assert_eq!(
            spec.parse_set_value(Some(&gpui::accesskit::ActionData::NumericValue(-10.0))),
            Some(0.0)
        );
        assert_eq!(
            spec.parse_set_value(Some(&gpui::accesskit::ActionData::Value("60".into()))),
            Some(60.0)
        );
        assert_eq!(
            spec.parse_set_value(Some(&gpui::accesskit::ActionData::Value("bad".into()))),
            None
        );
    }

    struct WidgetHarness {
        activations: usize,
        switch_on: bool,
        checkbox_on: bool,
        slider_value: f64,
    }

    impl Render for WidgetHarness {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let switch_entity = cx.weak_entity();
            let checkbox_entity = cx.weak_entity();
            let slider_entity = cx.weak_entity();
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    a11y_switch(
                        "test-switch",
                        "Notifications",
                        self.switch_on,
                        move |next, _, cx| {
                            let _ = switch_entity.update(cx, |this, cx| {
                                this.activations += 1;
                                this.switch_on = next;
                                cx.notify();
                            });
                        },
                    )
                    .debug_selector(|| "test-switch".into())
                    .w(gpui::px(40.))
                    .h(gpui::px(20.)),
                )
                .child(
                    a11y_checkbox(
                        "test-checkbox",
                        "Draft",
                        self.checkbox_on,
                        move |next, _, cx| {
                            let _ = checkbox_entity.update(cx, |this, cx| {
                                this.activations += 1;
                                this.checkbox_on = next;
                                cx.notify();
                            });
                        },
                    )
                    .debug_selector(|| "test-checkbox".into())
                    .w(gpui::px(40.))
                    .h(gpui::px(20.)),
                )
                .child(
                    crate::modal::disabled(
                        crate::modal::primary_button("disabled", "Disabled"),
                        true,
                    )
                    .debug_selector(|| "disabled".into())
                    .on_click(|_, _, _| panic!("disabled button activated")),
                )
                .child(
                    linear_slider(
                        "test-slider",
                        "Opacity",
                        SliderSpec {
                            value: self.slider_value,
                            min: 0.0,
                            max: 100.0,
                            step: 10.0,
                        },
                        move |next, _, cx| {
                            let _ = slider_entity.update(cx, |this, cx| {
                                this.slider_value = next;
                                cx.notify();
                            });
                        },
                    )
                    .debug_selector(|| "test-slider".into())
                    .w(gpui::px(120.))
                    .h(gpui::px(20.)),
                )
        }
    }

    #[gpui::test]
    fn keyboard_activation_is_single_and_disabled_controls_are_skipped(cx: &mut TestAppContext) {
        let (view, visual) = cx.add_window_view(|_, _| WidgetHarness {
            activations: 0,
            switch_on: false,
            checkbox_on: false,
            slider_value: 50.0,
        });
        visual.run_until_parked();
        let bounds = visual.debug_bounds("disabled").unwrap();
        visual.simulate_click(bounds.center(), Default::default());
        for (count, key) in [(1, "space"), (2, "enter")] {
            visual.update(|window, cx| window.focus_next(cx));
            visual.run_until_parked();
            visual.simulate_keystrokes(key);
            visual.simulate_event(gpui::KeyUpEvent {
                keystroke: gpui::Keystroke::parse(key).unwrap(),
            });
            visual.run_until_parked();
            assert_eq!(view.read_with(visual, |v, _| v.activations), count);
        }
        assert!(view.read_with(visual, |v, _| v.switch_on && v.checkbox_on));
        visual.update(|window, cx| window.focus_next(cx));
        visual.run_until_parked();
        for (key, expected) in [("right", 60.), ("end", 100.), ("left", 90.), ("home", 0.)] {
            visual.simulate_keystrokes(key);
            visual.run_until_parked();
            assert_eq!(view.read_with(visual, |v, _| v.slider_value), expected);
        }
    }

    #[gpui::test]
    fn shared_switch_and_checkbox_toggle_on_click(cx: &mut TestAppContext) {
        let (view, visual) = cx.add_window_view(|_, _| WidgetHarness {
            activations: 0,
            switch_on: false,
            checkbox_on: false,
            slider_value: 50.0,
        });
        visual.run_until_parked();

        let switch_bounds = visual.debug_bounds("test-switch").unwrap();
        visual.simulate_click(switch_bounds.center(), Default::default());
        visual.run_until_parked();
        assert!(view.read_with(visual, |v, _| v.switch_on));

        let checkbox_bounds = visual.debug_bounds("test-checkbox").unwrap();
        visual.simulate_click(checkbox_bounds.center(), Default::default());
        visual.run_until_parked();
        assert!(view.read_with(visual, |v, _| v.checkbox_on));
    }
}
