//! Bridge the host's preferences and current frame to Natsu UI.
use crate::{settings::Preferences, theme::*};
use gpui::{
    App, Context, ElementId, Entity, Focusable, Global, Rgba, SharedString, Window, div,
    prelude::*, px,
};
use natsu_ui::{Accent, ActiveTheme, Cover, Material, Mode, Reach, Segmented, Theme, Veil};

pub(crate) fn hex(color: impl Into<Rgba>) -> u32 {
    u32::from(color.into()) >> 8
}

/// Setting a global wakes its observers, so only when it says something new.
fn keep<G: Global + PartialEq>(value: G, cx: &mut App) {
    if cx.try_global::<G>() != Some(&value) {
        cx.set_global(value)
    }
}

/// What a card adds to the glass under it. The window and the page already hide
/// part of the desktop, so a card brings only what its own setting asks beyond
/// that. Painted in full on top, the opacity would count twice.
pub(crate) fn card_veil(p: &Preferences) -> Veil {
    let open = (1. - shell_fill().a) * (1. - inset_pane_fill().a);
    Veil::total(p.card_opacity.min(100) as f32 / 100., 1. - open)
}

/// Hands the library the colors of this very frame. A project's own theme and
/// the blend between two themes come with them.
pub(crate) fn adopt(p: &Preferences, inset: bool, cx: &mut App) {
    let light = is_light();
    let accent = Accent::Own(hex(accent_color()));
    let mut theme = Theme::new(if light { Mode::Light } else { Mode::Dark }, accent)
        .with_ground(page_ground(inset))
        .with_bloom(accent.bloom())
        .with_face(crate::fonts::ui_face());
    let glass = inset_pane_fill().a < 1.;
    if glass {
        // What shines through takes contrast away. The quieter ink has little,
        // and gets as strong as the text when a card is hardly there.
        let clear = (0.7 - p.card_opacity as f32 / 100.) / 0.3;
        theme.secondary = theme.text.opacity(0.84 + 0.16 * clear.clamp(0., 1.));
        keep(card_veil(p), cx);
    }
    keep(theme, cx);
    keep(Cover::new(p.overlay_opacity.min(100) as f32 / 100.), cx);
    // Light themes paint what floats opaque, and so does a system without
    // transparency effects.
    keep(
        if light || !glass_available() {
            Material::Solid
        } else {
            Material::Frosted
        },
        cx,
    );
    // Over a glass page, groups are a veil that text stays readable on.
    keep(if glass { Reach::Window } else { Reach::Sidebar }, cx);
}

/// Bind a persisted option key to a segmented control, keeping labels localizable.
pub(crate) fn segmented<V: 'static>(
    id: impl Into<ElementId>,
    label: &'static str,
    value: &str,
    options: &[(&'static str, &str)],
    cx: &Context<V>,
    change: impl Fn(&mut V, &'static str, &mut Context<V>) + 'static,
) -> Segmented {
    let selected = options.iter().position(|(v, _)| *v == value).unwrap_or(0);
    let values: Vec<_> = options.iter().map(|(v, _)| *v).collect();
    Segmented::new(
        id,
        label,
        options
            .iter()
            .map(|(_, s)| SharedString::from(s.to_string())),
        selected,
    )
    .on_change(cx.listener(move |this, index: &usize, _, cx| change(this, values[*index], cx)))
}

/// The library's text box around an input of the host, which keeps its own
/// undo, context menu and completions.
#[derive(IntoElement)]
pub(crate) struct Field {
    input: Entity<crate::input::Input>,
    icon: Option<&'static str>,
    invalid: bool,
    disabled: bool,
}
pub(crate) fn field(input: &Entity<crate::input::Input>) -> Field {
    Field {
        input: input.clone(),
        icon: None,
        invalid: false,
        disabled: false,
    }
}
impl Field {
    pub fn icon(mut self, path: &'static str) -> Self {
        self.icon = Some(path);
        self
    }
    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}
impl RenderOnce for Field {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let focused = self.input.focus_handle(cx).is_focused(window);
        div()
            .w_full()
            .min_w_0()
            .min_h(natsu_ui::HEIGHT)
            .px(px(7.))
            .py(px(3.))
            .flex()
            .items_center()
            .gap(px(7.))
            .rounded(natsu_ui::RADIUS)
            // Always there, so the focus never moves the layout.
            .border_2()
            .border_color(if self.invalid {
                t.danger
            } else if focused {
                t.focus
            } else {
                gpui::transparent_black()
            })
            .bg(t.fill)
            .text_color(t.text)
            .when(!focused && !self.disabled, |d| {
                d.hover(move |s| s.bg(t.fill_hover))
            })
            .when(self.disabled, |d| d.opacity(0.62))
            .when_some(self.icon, |d, path| {
                d.child(natsu_ui::Icon::custom(path).small().ink(t.secondary))
            })
            .child(div().flex_1().min_w_0().child(self.input))
    }
}
