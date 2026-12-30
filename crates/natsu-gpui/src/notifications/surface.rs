//! Stationary notification glass, matching GlassBackdrop and the native popover.
use crate::theme::*;
use gpui::{Div, div, prelude::*, px};

pub(crate) fn backdrop(radius: f32) -> impl IntoElement {
    crate::modal::surface(radius)
}
pub(crate) fn glass_frame() -> Div {
    div()
        .relative()
        .w(px(340.))
        .max_w_full()
        .rounded(px(12.))
        .text_color(content(1.))
        .child(natsu_ui::cast(px(12.), crate::popover::shadow()))
        .child(backdrop(12.))
}

/// Shared shell for the compact cards in the top-right notification stack.
pub(crate) fn toast_frame() -> Div {
    glass_frame()
        .w_full()
        .occlude()
        .border_1()
        .border_dashed()
        .border_color(content(0.2))
}
