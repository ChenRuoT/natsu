//! Bridge the host's preferences and current frame to Natsu UI.
use crate::{settings::Preferences, theme::*};
use gpui::{App, Context, ElementId, Global, Rgba, SharedString};
use natsu_ui::{Accent, Material, Mode, Reach, Segmented, Theme, Veil};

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
