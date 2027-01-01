//! The standard modal: a light scrim that fades in, a frosted 16px card that
//! rises into place, and the dialog buttons every modal shares. Light themes
//! paint the card opaque. `window.prompt` renders through [`prompt_builder`],
//! so confirmations use the same card as every other modal.
use crate::theme::*;
use gpui::{
    Animation, AnimationElement, AnimationExt, App, Context, Div, ElementId, EventEmitter,
    FocusHandle, Focusable, FontWeight, Hsla, KeyDownEvent, MouseButton, PromptButton,
    PromptHandle, PromptLevel, PromptResponse, RenderablePromptHandle, Role, SharedString,
    Stateful, Window, canvas, div, prelude::*, px,
};
use std::time::Duration;

pub(crate) const RADIUS: f32 = 16.;
/// Backdrop blur behind the card, in points.
#[cfg(any(target_os = "macos", target_os = "windows"))]
const BLUR: f32 = 24.;
const ENTER: Duration = Duration::from_millis(200);
const RISE: f32 = 6.;
/// The card's rule, the same 10% hairline as popovers.
pub(crate) const BORDER: f32 = 0.1;

fn ease_out(t: f32) -> f32 {
    1. - (1. - t).powi(3)
}

/// Dims the window just enough to separate the card while the content
/// behind keeps its colour through the blur.
pub(crate) fn scrim_color() -> Hsla {
    black(if is_light() { 0.18 } else { 0.35 })
}

/// Fades a full-window scrim in. The caller sizes and positions `scrim`
/// (usually `absolute().inset_0()`), and wires dismissal.
pub(crate) fn backdrop<E: Styled + IntoElement + 'static>(
    id: impl Into<ElementId>,
    scrim: E,
) -> AnimationElement<E> {
    scrim.with_animation(id, Animation::new(ENTER).with_easing(ease_out), |el, t| {
        let mut color = scrim_color();
        color.a *= t;
        el.bg(color)
    })
}

/// A full-window scrim layer, for a modal parent that is already
/// `absolute().inset_0()`. Add it before the card so the card paints above.
pub(crate) fn scrim(id: impl Into<ElementId>) -> AnimationElement<Div> {
    backdrop(id, div().absolute().inset_0())
}

/// Lifts a modal overlay out of the pane that renders it, so its scrim covers
/// the whole window and a flex-centred card centres on the window rather than
/// the pane. Popovers opened inside it (priority 40 and up) still draw above.
pub(crate) fn window_overlay(window: &Window, overlay: impl IntoElement) -> impl IntoElement {
    let size = window.viewport_size();
    gpui::deferred(
        gpui::anchored()
            .position(gpui::point(px(0.), px(0.)))
            .child(div().relative().w(size.width).h(size.height).child(overlay)),
    )
    .with_priority(30)
}

/// Fades a card in while it rises a few points into place.
pub(crate) fn enter<E: Styled + IntoElement + 'static>(
    id: impl Into<ElementId>,
    card: E,
) -> AnimationElement<E> {
    card.with_animation(id, Animation::new(ENTER).with_easing(ease_out), |el, t| {
        el.relative().opacity(t).top(px(RISE * (1. - t)))
    })
}

/// The frosted (or, in light themes, opaque) fill painted behind a card's
/// content. Place it first inside a `relative()` card with matching corners.
pub(crate) fn surface(radius: f32) -> impl IntoElement {
    let light = is_light();
    let mut tint = pane_fill();
    tint.a = 0.55;
    let opaque = floating_fill();
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            let quad = if light {
                gpui::fill(bounds, opaque)
            } else {
                gpui::fill(bounds, tint)
                    .border_color(gpui::backdrop_blur_marker(BLUR * window.scale_factor()))
            };
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            let quad = {
                let _ = (light, tint);
                gpui::fill(bounds, opaque)
            };
            window.paint_quad(quad.corner_radii(px(radius)));
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// A dialog card: frosted surface, hairline rule, soft shadow and `p-5`.
pub(crate) fn card() -> Div {
    div()
        .relative()
        .w(px(360.))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(content(BORDER))
        .shadow(vec![
            gpui::BoxShadow::new(px(0.), px(24.), black(if is_light() { 0.12 } else { 0.3 }))
                .blur_radius(px(48.))
                .spread_radius(px(-12.)),
        ])
        .child(surface(RADIUS - 1.))
        .text_color(content(1.))
}
/// The padded column inside a [`card`].
pub(crate) fn card_body() -> Div {
    div().relative().p(px(20.)).flex().flex_col()
}
pub(crate) fn title(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(15.))
        .line_height(px(20.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(content(1.))
        .child(text.into())
}
pub(crate) fn body(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(13.))
        .line_height(px(19.))
        .text_color(content(0.6))
        .child(text.into())
}
/// The right-aligned button row closing a dialog.
pub(crate) fn actions() -> Div {
    div()
        .mt(px(20.))
        .flex()
        .justify_end()
        .items_center()
        .gap(px(8.))
}

/// Captures the previously focused element before a dialog opens and restores
/// it when the dialog closes.
#[derive(Default)]
pub(crate) struct DialogFocus {
    previous: Option<FocusHandle>,
}

impl DialogFocus {
    pub(crate) fn capture(&mut self, window: &Window, cx: &App) {
        self.previous = window.focused(cx);
    }

    pub(crate) fn restore(&mut self, window: &mut Window, cx: &mut App) {
        if let Some(previous) = self.previous.take() {
            window.focus(&previous, cx);
        }
    }
}

/// Steps keyboard focus to the next or previous tab stop strictly inside
/// `container`, wrapping without escaping to background panes.
pub(crate) fn step_focus_within(
    container: &FocusHandle,
    back: bool,
    window: &mut Window,
    cx: &mut App,
) {
    window.focus_within(container, back, cx);
}

/// Base accessible dialog shell: sets `Role::Dialog`, a required localized
/// `aria_label`, `track_focus`, and `tab_group`. Use this when a dialog
/// implements custom `Tab` handling (such as explicit focus-stop lists or
/// scope switching); otherwise prefer [`dialog_shell`].
pub(crate) fn dialog_shell_base(
    id: impl Into<ElementId>,
    aria_label: impl Into<SharedString>,
    focus: &FocusHandle,
) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Dialog)
        .aria_label(aria_label.into())
        .track_focus(focus)
        .tab_group()
        // Workspace region shortcuts must not move focus behind an overlay.
        .on_action(|_: &crate::shell::FocusNextRegion, _, cx| cx.stop_propagation())
        .on_action(|_: &crate::shell::FocusPreviousRegion, _, cx| cx.stop_propagation())
        .on_action(|_: &crate::shell::FocusMainContent, _, cx| cx.stop_propagation())
}

/// Shared accessible dialog shell: sets `Role::Dialog`, a required localized
/// `aria_label`, `track_focus`, `tab_group`, and traps `Tab`/`Shift-Tab`
/// focus cycling within the dialog.
pub(crate) fn dialog_shell(
    id: impl Into<ElementId>,
    aria_label: impl Into<SharedString>,
    focus: &FocusHandle,
) -> Stateful<Div> {
    let trap_next = focus.clone();
    let trap_prev = focus.clone();
    let trap_key = focus.clone();
    dialog_shell_base(id, aria_label, focus)
        .on_action(move |_: &crate::shell::FocusNext, window, cx| {
            cx.stop_propagation();
            step_focus_within(&trap_next, false, window, cx);
        })
        .on_action(move |_: &crate::shell::FocusPrevious, window, cx| {
            cx.stop_propagation();
            step_focus_within(&trap_prev, true, window, cx);
        })
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            if event.keystroke.key == "tab" {
                cx.stop_propagation();
                step_focus_within(&trap_key, event.keystroke.modifiers.shift, window, cx);
            }
        })
}

fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .focusable()
        .tab_index(0)
        .focus_visible(crate::a11y::focus_ring)
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .h(px(32.))
        .px(px(14.))
        .rounded(px(9.))
        .text_size(px(13.))
        .whitespace_nowrap()
        .child(label)
}
/// Quiet text that gains a soft wash on hover, for Cancel and the like.
pub(crate) fn ghost_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    button(id, label)
        .text_color(content(0.6))
        .hover(|s| s.bg(content(0.07)).text_color(content(1.)))
}
/// A quiet destructive action, like Delete beside Cancel.
pub(crate) fn danger_ghost_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    button(id, label)
        .text_color(danger(1.))
        .hover(|s| s.bg(danger(0.1)))
}
/// The filled confirming action: content ink with the inverse text.
pub(crate) fn primary_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    let mut ink = floating_fill();
    ink.a = 1.;
    button(id, label)
        .bg(content(0.92))
        .text_color(ink)
        .font_weight(FontWeight::MEDIUM)
        .hover(|s| s.bg(content(0.8)))
}
/// A destructive confirmation.
pub(crate) fn danger_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    button(id, label)
        .bg(danger(1.))
        .text_color(gpui::white())
        .font_weight(FontWeight::MEDIUM)
        .hover(|s| s.bg(danger(0.85)))
}
/// Disables a dialog button without changing its size.
pub(crate) fn disabled(button: Stateful<Div>, disabled: bool) -> Stateful<Div> {
    if disabled {
        button.opacity(0.4).disabled_control()
    } else {
        button.cursor_pointer()
    }
}
fn danger(alpha: f32) -> Hsla {
    gpui::hsla(0., 0.66, if is_light() { 0.5 } else { 0.47 }, alpha)
}

/// Lays `card` over the window behind a fading scrim. A press on the scrim
/// calls `on_dismiss`; the card itself swallows presses.
pub(crate) fn overlay(
    id: &'static str,
    card: impl IntoElement,
    on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    backdrop(
        SharedString::from(format!("{id}-scrim")),
        div()
            .id(SharedString::from(format!("{id}-overlay")))
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                on_dismiss(window, cx)
            })
            .child(enter(
                SharedString::from(format!("{id}-card")),
                div()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(card),
            )),
    )
}

/// The action returns 0, cancellation returns 1, in every language.
pub(crate) fn confirm_buttons(action: impl Into<SharedString>) -> [PromptButton; 2] {
    [
        PromptButton::new(action),
        PromptButton::cancel(natsu_core::i18n::tr("Cancel")),
    ]
}

/// `cx.set_prompt_builder` target: renders `window.prompt` as a standard
/// modal rather than a native sheet.
pub(crate) fn prompt_builder(
    level: PromptLevel,
    message: &str,
    detail: Option<&str>,
    actions: &[PromptButton],
    handle: PromptHandle,
    window: &mut Window,
    cx: &mut App,
) -> RenderablePromptHandle {
    let view = cx.new(|cx| Prompt {
        level,
        message: message.to_owned().into(),
        detail: detail.map(|d| d.to_owned().into()),
        actions: actions.to_vec(),
        focus: cx.focus_handle(),
        buttons: actions.iter().map(|_| cx.focus_handle()).collect(),
    });
    handle.with_view(view, window, cx)
}

pub(crate) struct Prompt {
    level: PromptLevel,
    message: SharedString,
    detail: Option<SharedString>,
    actions: Vec<PromptButton>,
    focus: FocusHandle,
    /// One per action, for Tab and Return.
    buttons: Vec<FocusHandle>,
}
impl EventEmitter<PromptResponse> for Prompt {}
impl Focusable for Prompt {
    /// What has the focus when the prompt opens: Cancel, when an answer would
    /// destroy something.
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.cancel()
            .filter(|_| self.destructive())
            .map_or(&self.focus, |ix| &self.buttons[ix])
            .clone()
    }
}
impl Prompt {
    /// A single acknowledgement is safe to dismiss. With multiple choices,
    /// never guess which action is safe from its position or translated label.
    fn cancel(&self) -> Option<usize> {
        self.actions
            .iter()
            .position(PromptButton::is_cancel)
            .or_else(|| (self.actions.len() == 1).then_some(0))
    }
    /// Return chooses the first non-cancel answer, as AppKit's default button.
    fn default(&self) -> Option<usize> {
        self.actions.iter().position(|a| !a.is_cancel())
    }
    fn destructive(&self) -> bool {
        // Critical confirmations use the danger style, single-button alerts do not.
        self.level == PromptLevel::Critical && self.actions.len() > 1
    }
    /// The answers from left to right: Cancel first, the default one last.
    fn order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.actions.len()).collect();
        order.sort_by_key(|ix| (!self.actions[*ix].is_cancel(), std::cmp::Reverse(*ix)));
        order
    }
    /// Moves the focus along the buttons, and never out of the prompt.
    fn focus_button(&self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let order = self.order();
        let len = order.len();
        if len == 0 {
            return;
        }
        let at = order
            .iter()
            .position(|ix| self.buttons[*ix].is_focused(window));
        let next = match (at, back) {
            (Some(at), false) => (at + 1) % len,
            (Some(at), true) => (at + len - 1) % len,
            (None, false) => 0,
            (None, true) => len - 1,
        };
        window.focus(&self.buttons[order[next]], cx);
        cx.notify();
    }
    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let choice = match event.keystroke.key.as_str() {
            "escape" => self.cancel(),
            // Return presses the focused button. Without one it gives the
            // default answer, but never one that destroys something.
            "enter" => self
                .buttons
                .iter()
                .position(|button| button.is_focused(window))
                .or_else(|| self.default().filter(|_| !self.destructive())),
            "space" => self
                .buttons
                .iter()
                .position(|button| button.is_focused(window)),
            "tab" => {
                self.focus_button(event.keystroke.modifiers.shift, window, cx);
                None
            }
            _ => return,
        };
        cx.stop_propagation();
        if let Some(ix) = choice {
            cx.emit(PromptResponse(ix));
        }
    }
}
impl Render for Prompt {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let default = self.default();
        let buttons = self.order().into_iter().map(|ix| {
            let action = &self.actions[ix];
            let label = action.label().clone();
            let id = ("prompt-action", ix);
            let button = if action.is_cancel() || Some(ix) != default {
                ghost_button(id, label)
            } else if self.destructive() {
                danger_button(id, label).debug_selector(|| "prompt-danger".into())
            } else {
                primary_button(id, label)
            };
            button
                .track_focus(&self.buttons[ix])
                .tab_index(0)
                .border_2()
                .border_color(gpui::transparent_black())
                .focus(|s| s.border_color(content(0.8)))
                // A label can carry a branch name.
                .max_w_full()
                .overflow_hidden()
                .cursor_pointer()
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(PromptResponse(ix))))
        });
        let cancel = self.cancel();
        let card = card().child(
            card_body()
                .child(title(self.message.clone()))
                .when_some(self.detail.clone(), |d, detail| {
                    d.child(body(detail).mt(px(6.)))
                })
                .child(actions().flex_wrap().children(buttons)),
        );
        dialog_shell_base("prompt-dialog", self.message.clone(), &self.focus)
            .size_full()
            .key_context("Prompt")
            // GPUI dispatches bound actions before raw key events. Consume the
            // workspace action here even when no answer is safe to select.
            .on_action(cx.listener(|this, _: &crate::shell::DismissMenu, _, cx| {
                cx.stop_propagation();
                if let Some(ix) = this.cancel() {
                    cx.emit(PromptResponse(ix));
                }
            }))
            // The workspace binds Tab too, and would move the focus behind the
            // prompt.
            .on_action(
                cx.listener(|this, _: &crate::shell::FocusNext, window, cx| {
                    cx.stop_propagation();
                    this.focus_button(false, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::shell::FocusPrevious, window, cx| {
                    cx.stop_propagation();
                    this.focus_button(true, window, cx);
                }),
            )
            .on_key_down(cx.listener(Self::key))
            .child(overlay("prompt", card, {
                let entity = cx.weak_entity();
                move |_, cx| {
                    if let Some(ix) = cancel {
                        let _ = entity.update(cx, |_, cx| cx.emit(PromptResponse(ix)));
                    }
                }
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn dismissing_an_untyped_choice_never_selects_the_last_action(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_prompt_builder(prompt_builder));
        let window = cx.add_window(|_, _| gpui::Empty);
        let mut answer = window
            .update(cx, |_, window, cx| {
                window.prompt(PromptLevel::Warning, "删除？", None, &["取消", "删除"], cx)
            })
            .unwrap();
        cx.run_until_parked();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        assert_eq!(answer.try_recv(), Ok(None));
    }

    #[gpui::test]
    fn localized_cancel_first_confirms_only_with_the_action(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_prompt_builder(prompt_builder));
        let window = cx.add_window(|_, _| gpui::Empty);
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        for (cancel, action) in [("取消", "删除"), ("取消", "重置"), ("Cancel", "Reset")] {
            // Return presses the focused button, which is Cancel until Tab.
            for (input, expected) in [
                ("escape", 0),
                ("outside", 0),
                ("enter", 0),
                ("tab enter", 1),
                ("tab shift-tab enter", 0),
                ("tab tab enter", 0),
                ("click", 1),
            ] {
                let mut answer = window
                    .update(visual, |_, window, cx| {
                        window.prompt(
                            PromptLevel::Critical,
                            "Mono",
                            None,
                            &[PromptButton::cancel(cancel), PromptButton::new(action)],
                            cx,
                        )
                    })
                    .unwrap();
                visual.run_until_parked();
                let danger = visual.debug_bounds("prompt-danger").unwrap();
                match input {
                    "outside" => {
                        visual.simulate_click(gpui::point(px(2.), px(2.)), Default::default())
                    }
                    "click" => visual.simulate_click(danger.center(), Default::default()),
                    key => visual.simulate_keystrokes(key),
                }
                visual.run_until_parked();
                assert_eq!(answer.try_recv(), Ok(Some(expected)), "{action}: {input}");
            }
        }
    }

    #[gpui::test]
    fn prompts_answer_with_keys_and_buttons_in_sheet_order(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_prompt_builder(prompt_builder));
        let window = cx.add_window(|_, _| gpui::Empty);
        let mut answer = window
            .update(cx, |_, window, cx| {
                window.prompt(
                    PromptLevel::Warning,
                    "Delete?",
                    None,
                    &["Delete", "Cancel"],
                    cx,
                )
            })
            .unwrap();
        cx.run_until_parked();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        assert_eq!(answer.try_recv(), Ok(Some(1)));
        let mut answer = window
            .update(visual, |_, window, cx| {
                window.prompt(
                    PromptLevel::Info,
                    "Continue?",
                    Some("Detail"),
                    &["OK", "Cancel"],
                    cx,
                )
            })
            .unwrap();
        visual.run_until_parked();
        visual.simulate_keystrokes("enter");
        visual.run_until_parked();
        assert_eq!(answer.try_recv(), Ok(Some(0)));
    }

    struct BackgroundHost {
        trigger: FocusHandle,
        other: FocusHandle,
    }

    impl Render for BackgroundHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .flex()
                .gap_2()
                .child(
                    div()
                        .id("bg-trigger")
                        .track_focus(&self.trigger)
                        .tab_index(0)
                        .child("Trigger"),
                )
                .child(
                    div()
                        .id("bg-other")
                        .track_focus(&self.other)
                        .tab_index(0)
                        .child("Other"),
                )
        }
    }

    #[gpui::test]
    fn prompt_traps_tab_focus_activates_with_space_and_restores_prior_focus(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| cx.set_prompt_builder(prompt_builder));
        let (host, visual) = cx.add_window_view(|_, cx| BackgroundHost {
            trigger: cx.focus_handle(),
            other: cx.focus_handle(),
        });
        let trigger = host.read_with(visual, |h, _| h.trigger.clone());
        let other = host.read_with(visual, |h, _| h.other.clone());
        visual.update(|window, cx| window.focus(&trigger, cx));
        visual.run_until_parked();
        assert!(visual.update(|window, _| trigger.is_focused(window)));

        // Open a destructive prompt: focus moves inside the prompt (Cancel first).
        let mut answer = visual.update(|window, cx| {
            window.prompt(
                PromptLevel::Critical,
                "Delete branch?",
                Some("This cannot be undone."),
                &confirm_buttons("Delete"),
                cx,
            )
        });
        visual.run_until_parked();
        assert!(!visual.update(|window, _| trigger.is_focused(window)));
        assert!(!visual.update(|window, _| other.is_focused(window)));

        // Pressing Tab and Shift-Tab cycles only within prompt buttons and never
        // escapes to background elements.
        for stroke in ["tab", "tab", "shift-tab"] {
            visual.simulate_keystrokes(stroke);
            visual.run_until_parked();
            assert!(!visual.update(|window, _| trigger.is_focused(window)));
            assert!(!visual.update(|window, _| other.is_focused(window)));
        }

        // After Cancel -> Tab (Delete) -> Tab (Cancel) -> Shift-Tab (Delete),
        // Space activates the focused Delete button (index 0) and restores focus.
        visual.simulate_keystrokes("space");
        visual.run_until_parked();
        assert_eq!(answer.try_recv(), Ok(Some(0)));
        assert!(visual.update(|window, _| trigger.is_focused(window)));

        // Opening another prompt and pressing Escape also restores prior focus.
        let mut dismissed = visual.update(|window, cx| {
            window.prompt(
                PromptLevel::Critical,
                "Reset settings?",
                None,
                &confirm_buttons("Reset"),
                cx,
            )
        });
        visual.run_until_parked();
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        assert_eq!(dismissed.try_recv(), Ok(Some(1)));
        assert!(visual.update(|window, _| trigger.is_focused(window)));
    }

    struct DialogShellHost {
        bg: FocusHandle,
        dialog: FocusHandle,
        first: FocusHandle,
        second: FocusHandle,
        saved: DialogFocus,
        open: bool,
    }

    impl Render for DialogShellHost {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .child(
                    div()
                        .id("shell-bg")
                        .track_focus(&self.bg)
                        .tab_index(0)
                        .child("Background"),
                )
                // Wrapping must work even in a busy workspace with hundreds of stops.
                .children((0usize..300).map(|i| div().id(("background", i)).tab_index(0)))
                .when(self.open, |root| {
                    root.child(
                        dialog_shell("test-dialog", "Test dialog", &self.dialog)
                            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                                if event.keystroke.key == "escape" {
                                    this.open = false;
                                    this.saved.restore(window, cx);
                                    cx.notify();
                                }
                            }))
                            .child(
                                div()
                                    .id("dialog-first")
                                    .track_focus(&self.first)
                                    .tab_index(0)
                                    .child("First"),
                            )
                            .child(
                                div()
                                    .id("dialog-second")
                                    .track_focus(&self.second)
                                    .tab_index(0)
                                    .child("Second"),
                            ),
                    )
                })
        }
    }

    #[gpui::test]
    fn dialog_shell_traps_tab_and_shift_tab_within_dialog_and_restores_focus(
        cx: &mut TestAppContext,
    ) {
        let (host, visual) = cx.add_window_view(|_, cx| DialogShellHost {
            bg: cx.focus_handle().tab_stop(true),
            dialog: cx.focus_handle(),
            first: cx.focus_handle().tab_stop(true),
            second: cx.focus_handle().tab_stop(true),
            saved: DialogFocus::default(),
            open: false,
        });
        let bg = host.read_with(visual, |h, _| h.bg.clone());
        let first = host.read_with(visual, |h, _| h.first.clone());
        let second = host.read_with(visual, |h, _| h.second.clone());

        visual.update(|window, cx| {
            window.focus(&bg, cx);
        });
        visual.run_until_parked();
        assert!(visual.update(|window, _| bg.is_focused(window)));

        // Open dialog, capturing prior focus and focusing first dialog stop.
        host.update_in(visual, |this, window, cx| {
            this.saved.capture(window, cx);
            this.open = true;
            window.focus(&this.first, cx);
            cx.notify();
        });
        visual.run_until_parked();
        assert!(visual.update(|window, _| first.is_focused(window)));

        // Tab cycles first -> second -> first without escaping to `bg`.
        visual.simulate_keystrokes("tab");
        visual.run_until_parked();
        assert!(visual.update(|window, _| second.is_focused(window)));
        assert!(!visual.update(|window, _| bg.is_focused(window)));

        visual.simulate_keystrokes("tab");
        visual.run_until_parked();
        assert!(visual.update(|window, _| first.is_focused(window)));
        assert!(!visual.update(|window, _| bg.is_focused(window)));

        // Shift-Tab wraps back to second without escaping to `bg`.
        visual.simulate_keystrokes("shift-tab");
        visual.run_until_parked();
        assert!(visual.update(|window, _| second.is_focused(window)));
        assert!(!visual.update(|window, _| bg.is_focused(window)));

        // Escape closes dialog and restores focus to `bg`.
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        assert!(visual.update(|window, _| bg.is_focused(window)));
    }
}
