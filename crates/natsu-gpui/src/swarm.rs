//! The native Swarm (docs/swarm.md). The domain and engine live in
//! `natsu_core::swarm`; this module is the GPUI side: the plan card and the
//! board in the lead's conversation, the catalog a plan chooses from and the
//! user's model preferences. The shell drives the engine (`shell/swarm.rs`).
pub(crate) mod board;
pub(crate) mod card;
pub(crate) mod catalog;
pub(crate) mod host;
pub(crate) mod selection;

pub(crate) use card::{SwarmCard, SwarmCommand};

use gpui::{Hsla, SharedString, hsla, prelude::*, rgb};
use natsu_core::swarm::{LEAD, SwarmMember, USER};

/// A plain hover hint, like a `title` attribute.
pub(crate) trait Tip {
    fn tip(self, text: impl Into<SharedString>) -> Self;
}
impl Tip for gpui::Stateful<gpui::Div> {
    fn tip(self, text: impl Into<SharedString>) -> Self {
        let text = text.into();
        self.tooltip(move |_, cx| cx.new(|_| TipView(text.clone())).into())
    }
}
struct TipView(SharedString);
impl gpui::Render for TipView {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        gpui::div()
            .max_w(gpui::px(320.))
            .px_2()
            .py_1()
            .rounded_md()
            .bg(crate::theme::pane_fill())
            .border_1()
            .border_color(crate::theme::content(0.15))
            .text_size(gpui::px(12.))
            .text_color(crate::theme::content(1.))
            .child(self.0.clone())
    }
}

/// Warning ink must remain legible over light surfaces.
pub(crate) fn amber(alpha: f32) -> Hsla {
    crate::theme::warning_ink().opacity(alpha)
}

fn hex(value: u32, alpha: f32) -> Hsla {
    let mut color: Hsla = rgb(value).into();
    color.a = alpha;
    color
}

/// The brand's Glacier: the crown colour on dark surfaces, the rim on light.
pub(crate) fn glacier(alpha: f32) -> Hsla {
    hex(
        if crate::theme::is_light() {
            0x57a5e6
        } else {
            0x83c5fe
        },
        alpha,
    )
}

/// The brand's Mist.
pub(crate) fn mist(alpha: f32) -> Hsla {
    hex(
        if crate::theme::is_light() {
            0xd97da4
        } else {
            0xf3a1c2
        },
        alpha,
    )
}

/// SwarmBoard's `hueOf`: the lead is Glacier, the user Mist, members cycle
/// through six hues; `None` for an author no longer on the roster.
pub(crate) fn author_color(members: &[SwarmMember], name: &str) -> Option<Hsla> {
    if name == LEAD {
        return Some(glacier(1.));
    }
    if name == USER {
        return Some(mist(1.));
    }
    const HUES: [f32; 6] = [165., 275., 28., 95., 52., 318.];
    let index = members.iter().position(|member| member.name == name)?;
    let (saturation, lightness) = if crate::theme::is_light() {
        (0.62, 0.34)
    } else {
        (0.55, 0.66)
    };
    Some(hsla(
        HUES[index % HUES.len()] / 360.,
        saturation,
        lightness,
        1.,
    ))
}
