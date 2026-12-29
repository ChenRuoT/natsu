//! Settings layout, search targets and preview bindings for Natsu UI.
use super::{Preferences, SettingsView, SliderKind};
use gpui::{AnyElement, App, Context, FontWeight, SharedString, div, prelude::*, px};
use natsu_ui::{Divider, Group, RADIUS, Row, Segmented, Slider, Switch};
impl SettingsView {
    /// A titled group. Its rows are told apart by hairlines. What explains a
    /// setting belongs in its row, where a glass page has a veil behind text.
    pub(super) fn kit_group(
        &self,
        title: &'static str,
        lead: Option<AnyElement>,
        rows: Vec<AnyElement>,
        cx: &App,
    ) -> AnyElement {
        let mut group = Group::new();
        for (i, row) in rows.into_iter().enumerate() {
            group = group.when(i > 0, |g| g.child(Divider)).child(row);
        }
        div()
            .pb(px(super::preview::GAP))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(natsu_ui::ActiveTheme::theme(cx).text)
                    .child(title),
            )
            .children(lead)
            .child(group)
            .into_any_element()
    }

    /// `groups`, whose first one left room for the sample at its top, with the
    /// sample over them. It stays in sight until they have scrolled away.
    pub(super) fn kit_pinned(&self, sample: AnyElement, groups: Vec<AnyElement>) -> AnyElement {
        let y = -self.scroll.offset().y.as_f32();
        let pin = self.pin.get();
        let shift = pin.shift(y, self.scroll.bounds().size.height.as_f32());
        let probe = self.kit_probe(|pin, top, height| {
            pin.start = top;
            pin.end = top + height
        });
        div()
            .relative()
            .child(probe)
            .children(groups)
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(pin.slot - pin.start + shift))
                    .rounded(natsu_ui::GROUP)
                    .when(shift > 0., |d| d.shadow_lg())
                    .block_mouse_except_scroll()
                    .child(sample),
            )
            .into_any_element()
    }

    /// The room for the sample.
    pub(super) fn kit_slot(&self) -> AnyElement {
        div()
            .relative()
            .h(px(super::preview::HEIGHT))
            .child(self.kit_probe(|pin, top, _| pin.slot = top))
            .into_any_element()
    }

    /// Notes where its parent is in the page, and draws again if that is news.
    fn kit_probe(&self, note: impl Fn(&mut super::preview::Pin, f32, f32) + 'static) -> AnyElement {
        let (pin, scroll) = (self.pin.clone(), self.scroll.clone());
        gpui::canvas(
            move |bounds, window, _| {
                let top = bounds.top() - scroll.bounds().top() - scroll.offset().y;
                let mut now = pin.get();
                note(&mut now, top.as_f32(), bounds.size.height.as_f32());
                if pin.replace(now) != now {
                    window.request_animation_frame()
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
        .size_full()
        .into_any_element()
    }

    /// Where the search can land: `body` with a wash over it while it is found.
    pub(super) fn kit_target(
        &self,
        id: &'static str,
        body: impl IntoElement,
        cx: &App,
    ) -> AnyElement {
        div()
            .debug_selector(move || format!("settings-row-{id}"))
            .relative()
            .mx(px(-8.))
            .px(px(8.))
            .rounded(RADIUS)
            .when(self.flashing(Some(id)), |d| {
                d.bg(natsu_ui::ActiveTheme::theme(cx).wash)
            })
            .child(self.reveal_probe(id))
            .child(body)
            .into_any_element()
    }

    /// One setting: what it is called, what it does, and its control.
    pub(super) fn kit_row(
        &self,
        id: &'static str,
        label: &'static str,
        detail: impl Into<SharedString>,
        control: impl IntoElement,
        cx: &App,
    ) -> AnyElement {
        self.kit_target(id, Row::new(label).detail(detail).child(control), cx)
    }

    /// One of a few saved values. Each option is a value and its label.
    pub(super) fn kit_choice<const N: usize>(
        &self,
        id: &'static str,
        label: &'static str,
        value: &str,
        options: [(&'static str, &'static str); N],
        cx: &mut Context<Self>,
        change: impl Fn(&mut Self, &'static str, &mut Context<Self>) + 'static,
    ) -> Segmented {
        crate::ui::segmented(id, label, value, &options, cx, change)
    }

    pub(super) fn kit_switch(
        &self,
        id: &'static str,
        label: &'static str,
        on: bool,
        cx: &mut Context<Self>,
        change: impl Fn(&mut Preferences, bool) + 'static,
    ) -> Switch {
        Switch::new(id, label, on).on_change(
            cx.listener(move |this, on: &bool, _, cx| this.update(cx, |p| change(p, *on))),
        )
    }

    /// A slider and its value. `blocked` says why it cannot be moved.
    pub(super) fn kit_level(
        &self,
        kind: SliderKind,
        unit: &'static str,
        blocked: Option<&'static str>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (min, max) = kind.range();
        let span = (max - min) as f32;
        let value = kind.get(&self.prefs);
        let t = natsu_ui::ActiveTheme::theme(&**cx);
        div()
            .w(px(248.))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div().flex_1().min_w_0().child(
                    Slider::new(
                        kind.id(),
                        kind.label(),
                        value.saturating_sub(min) as f32 / span,
                    )
                    .step(if span > 100. { 5. } else { 1. } / span)
                    .when_some(blocked, |s, why| s.disabled(why))
                    .on_change(cx.listener(move |this, at: &f32, _, cx| {
                        let value = min + (at * span).round() as u32;
                        if kind.get(&this.prefs) != value {
                            this.update(cx, |p| kind.set(p, value));
                        }
                    })),
                ),
            )
            .child(
                div()
                    .w(px(38.))
                    .flex_none()
                    .text_right()
                    .text_size(natsu_ui::CONTROL)
                    .text_color(if blocked.is_some() {
                        t.secondary
                    } else {
                        t.text
                    })
                    .child(format!("{value}{unit}")),
            )
    }
}
