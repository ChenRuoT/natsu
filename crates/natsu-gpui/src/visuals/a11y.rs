//! Shared accessibility helpers for canvas-based charts and images.
//!
//! GPUI's `canvas` element cannot host accessible child nodes directly, and
//! GPUI requires a stateful container (`div().id(...)`) to attach AccessKit
//! roles and labels. Every chart or image canvas therefore uses one of these
//! helpers to bind `Role::Image` and a data-driven `aria_label`. Placing core
//! conclusions in `aria_label` (with optional supplementary text in
//! `aria_description`) ensures consistent announcements across macOS
//! VoiceOver, Windows UIA, and Linux AT-SPI.

use super::dither::hoverable;
use gpui::{Div, ElementId, InteractiveElement, Role, SharedString, Stateful, div, prelude::*};
use natsu_core::i18n::tr;

/// A stateful container for an image element with `Role::Image` and an
/// explicit `aria_label`.
pub(crate) fn accessible_image(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    div().id(id).role(Role::Image).aria_label(label)
}

/// A stateful container for a `canvas` chart or vector drawing with
/// `Role::Image`, an explicit `aria_label`, and an optional `aria_description`.
pub(crate) fn accessible_canvas(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    description: Option<SharedString>,
) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Image)
        .aria_label(label)
        .when_some(description, |d, desc| d.aria_description(desc))
}

/// A hoverable `canvas` container (built on [`hoverable`]) that repaints on
/// pointer movement while exposing `Role::Image` and data-driven text to
/// assistive technologies.
pub(crate) fn accessible_hoverable(
    id: SharedString,
    label: impl Into<SharedString>,
    description: Option<SharedString>,
) -> Stateful<Div> {
    hoverable(id)
        .role(Role::Image)
        .aria_label(label)
        .when_some(description, |d, desc| d.aria_description(desc))
}

/// Returns the trimmed alt text for an image, falling back to a localized
/// `"Image"` label when `alt` is empty or whitespace-only.
pub(crate) fn image_alt_label(alt: &str) -> SharedString {
    let trimmed = alt.trim();
    if trimmed.is_empty() {
        tr("Image").into()
    } else {
        SharedString::from(trimmed.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Element;

    #[test]
    fn image_alt_label_uses_trimmed_alt_or_localized_fallback() {
        assert_eq!(
            image_alt_label("  Architecture diagram  "),
            "Architecture diagram"
        );
        assert_eq!(image_alt_label(""), "Image");
        assert_eq!(image_alt_label("   \n\t "), "Image");
    }

    #[test]
    fn accessible_builders_populate_accesskit_role_label_and_description() {
        let img = accessible_image("test-img", "Diagram");
        assert_eq!(img.a11y_role(), Some(Role::Image));
        let mut node = gpui::accesskit::Node::new(Role::Image);
        img.write_a11y_info(&mut node);
        assert_eq!(node.label(), Some("Diagram"));
        assert_eq!(node.description(), None);

        let canvas = accessible_canvas(
            "test-canvas",
            "Line chart, 1 series",
            Some("Updated live".into()),
        );
        assert_eq!(canvas.a11y_role(), Some(Role::Image));
        let mut node = gpui::accesskit::Node::new(Role::Image);
        canvas.write_a11y_info(&mut node);
        assert_eq!(node.label(), Some("Line chart, 1 series"));
        assert_eq!(node.description(), Some("Updated live"));

        let hover = accessible_hoverable("test-hover".into(), "Heatmap summary", None);
        assert_eq!(hover.a11y_role(), Some(Role::Image));
        let mut node = gpui::accesskit::Node::new(Role::Image);
        hover.write_a11y_info(&mut node);
        assert_eq!(node.label(), Some("Heatmap summary"));
    }
}
