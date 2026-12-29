//! The Appearance page's sample: a small Natsu window over the hydrangea
//! garden. It shows what the page changes and the page itself does not, like
//! message bubbles, the send button, diff colors and how much shines through.
use super::Preferences;
use crate::theme::*;
use gpui::{AnyElement, Hsla, Role, SharedString, canvas, div, prelude::*, px};
use natsu_core::i18n::tr;
use natsu_ui::HydrangeaGarden;

pub(super) const HEIGHT: f32 = 236.;
/// Below every group of the page.
pub(super) const GAP: f32 = 28.;
const RADIUS: f32 = 10.;

/// Places in the page, from the top of all that scrolls.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Pin {
    /// Of everything the sample belongs to.
    pub start: f32,
    pub end: f32,
    /// Of the sample itself.
    pub slot: f32,
}
impl Pin {
    /// How far the sample moves down to stay in a page `view` tall that is
    /// scrolled by `y`. A low window needs the room for the settings.
    pub(super) fn shift(self, y: f32, view: f32) -> f32 {
        if view < HEIGHT * 2.2 {
            return 0.;
        }
        let last = (self.end - GAP - self.slot - HEIGHT).max(0.);
        (y - self.slot).clamp(0., last)
    }
}

/// The window's own fill. Over glass it blurs the garden as Windows and macOS
/// blur the desktop.
fn sheet(fill: Hsla, radius: f32) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let quad = gpui::fill(bounds, fill).corner_radii(px(radius));
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            let quad = if fill.a < 1. {
                quad.border_color(gpui::backdrop_blur_marker(22. * window.scale_factor()))
            } else {
                quad
            };
            window.paint_quad(quad);
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

fn bar(width: f32, alpha: f32) -> impl IntoElement {
    div()
        .h(px(5.))
        .w(px(width))
        .flex_none()
        .rounded_full()
        .bg(content(alpha))
}

fn rail() -> impl IntoElement {
    let row = |width, on: bool| {
        div()
            .h(px(22.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(7.))
            .rounded(px(6.))
            .when(on, |d| d.bg(content(0.1)))
            .child(
                div()
                    .size(px(8.))
                    .flex_none()
                    .rounded(px(2.5))
                    .bg(content(if on { 0.7 } else { 0.35 })),
            )
            .child(bar(width, if on { 0.7 } else { 0.35 }))
    };
    div()
        .w(px(148.))
        .flex_none()
        .h_full()
        .p(px(10.))
        .flex()
        .flex_col()
        .gap(px(3.))
        .child(row(58., false))
        .child(row(76., true))
        .child(row(48., false))
        .child(row(68., false))
}

fn diff_line(add: bool, text: SharedString) -> impl IntoElement {
    div()
        .h(px(19.))
        .flex()
        .items_center()
        .bg(diff_background(add, false))
        .child(
            div()
                .w(px(20.))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(diff_background(add, true))
                .text_color(diff_foreground(add))
                .child(if add { "+" } else { "-" }),
        )
        .child(div().px(px(8.)).truncate().child(text))
}

/// `inset` is the rounded card of the Focused layout.
pub(super) fn window_preview(p: &Preferences, inset: bool) -> AnyElement {
    let frame = shell_fill();
    let image = p
        .chat_background
        .as_ref()
        .filter(|path| p.chat_background_scope == "all" && std::path::Path::new(path).is_file());
    let (send, arrow) = primary_action(true).unwrap_or((content(1.), background_base()));
    let sent = crate::ui::hex(send);
    let chat = div()
        .relative()
        .size_full()
        .flex()
        .flex_col()
        .gap(px(8.))
        .px(px(16.))
        .py(px(12.))
        .child(
            div()
                .self_end()
                .max_w_full()
                .px(px(11.))
                .py(px(5.))
                .rounded(px(10.))
                .bg(user_bubble_fill())
                .child(tr("Use my accent color for the send button")),
        )
        .child(tr("Done. The button now follows the theme."))
        .child(
            div()
                .rounded(px(6.))
                .overflow_hidden()
                .font_family(crate::fonts::mono())
                .text_size(px(11.))
                .child(diff_line(false, "background: #8a8a8a;".into()))
                .child(diff_line(true, format!("background: #{sent:06x};").into())),
        )
        .child(div().flex_1())
        .child(
            div()
                .h(px(34.))
                .flex_none()
                .pl(px(12.))
                .pr(px(6.))
                .flex()
                .items_center()
                .rounded(px(10.))
                .border_1()
                .border_color(composer_border(false))
                .bg(composer_fill())
                .child(
                    div()
                        .flex_1()
                        .truncate()
                        .text_color(content(0.5))
                        .child(tr("Ask for a change")),
                )
                .child(
                    div()
                        .size(px(22.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(send)
                        .child(icon("mono-arrow-up", 13.).text_color(arrow)),
                ),
        );
    let pane = div()
        .relative()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .map(|d| {
            if inset {
                d.my(px(7.))
                    .mr(px(7.))
                    .rounded(px(RADIUS - 3.))
                    .border_1()
                    .border_color(content(0.08))
                    .bg(inset_pane_fill())
            } else {
                d.rounded_r(px(RADIUS)).bg(body_fill())
            }
        })
        .children(image.map(|path| {
            div().absolute().inset_0().child(
                crate::image_memory::preview(std::path::PathBuf::from(path))
                    .size_full()
                    .object_fit(gpui::ObjectFit::Cover)
                    .opacity(p.chat_background_session as f32 / 100.),
            )
        }))
        .child(chat);
    div()
        .id("appearance-preview")
        .debug_selector(|| "appearance-preview".into())
        .role(Role::Image)
        .aria_label(tr("Preview of these settings"))
        .relative()
        .h(px(HEIGHT))
        .w_full()
        .rounded(natsu_ui::GROUP)
        .overflow_hidden()
        .bg(background_base())
        .text_size(px(12.))
        .line_height(px(17.))
        .text_color(content(1.))
        // A still picture. Settings should not draw frames while nobody acts.
        .child(
            div().absolute().inset_0().child(
                HydrangeaGarden::new("appearance-garden")
                    .paused(true)
                    .strength(1.),
            ),
        )
        .child(
            div()
                .absolute()
                .top(px(18.))
                .bottom(px(18.))
                .left(px(36.))
                .right(px(36.))
                .child(sheet(frame, RADIUS))
                .child(
                    div()
                        .relative()
                        .size_full()
                        .flex()
                        .rounded(px(RADIUS))
                        .border_1()
                        .border_color(content(0.12))
                        .child(rail())
                        .child(pane),
                ),
        )
        .into_any_element()
}
