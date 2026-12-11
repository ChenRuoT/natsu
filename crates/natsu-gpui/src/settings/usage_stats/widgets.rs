//! usageChartParts.tsx: the card, segmented control, tooltip and the text a
//! chart canvas paints.
use crate::theme::*;
use gpui::{
    AnyElement, App, Div, FontWeight, Hsla, Pixels, Point, Role, SharedString, TextRun, Window,
    div, point, prelude::*, px,
};
use natsu_core::provider::Kind;

/// `text-[12px] leading-relaxed`.
pub(super) const RELAXED_12: f32 = 19.5;

/// HARNESS_TITLE, or the raw ID for a provider Natsu no longer knows.
pub(super) fn provider_title(provider: &str) -> SharedString {
    Kind::parse(provider)
        .map(|kind| SharedString::from(kind.label()))
        .unwrap_or_else(|| SharedString::from(provider.to_owned()))
}

/// The settings card surface.
pub(super) fn card() -> Div {
    div()
        .min_w_0()
        .overflow_hidden()
        .rounded_xl()
        .border_1()
        .border_color(content(0.1))
        .bg(content(0.03))
}

/// A titled card, laid out like a settings group.
pub(super) fn section(
    id: &'static str,
    title: &'static str,
    description: Option<SharedString>,
    action: Option<AnyElement>,
    children: Vec<AnyElement>,
) -> AnyElement {
    div()
        .id(SharedString::from(format!("usage-section-{id}")))
        .debug_selector(move || format!("usage-{id}"))
        .role(Role::Region)
        .aria_label(title)
        .min_w_0()
        .pt_8()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_end()
                .gap_x_4()
                .gap_y_2()
                .pb(px(10.))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .min_w(px(256.))
                        .child(
                            div()
                                .text_size(px(13.))
                                .line_height(px(19.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(content(1.))
                                .child(title),
                        )
                        .when_some(description, |d, text| {
                            d.child(
                                div()
                                    .mt_1()
                                    .max_w(px(672.))
                                    .text_size(px(12.))
                                    .line_height(px(RELAXED_12))
                                    .text_color(content(0.45))
                                    .child(text),
                            )
                        }),
                )
                .when_some(action, |d, action| {
                    d.child(div().flex_shrink_0().pb(px(2.)).child(action))
                }),
        )
        .child(card().children(children))
        .into_any_element()
}

/// One option of a segmented control: its value, text and provider mark.
pub(super) struct Choice<T> {
    pub value: T,
    pub label: SharedString,
    pub provider: Option<String>,
}
impl<T> Choice<T> {
    pub fn text(value: T, label: impl Into<SharedString>) -> Self {
        Self {
            value,
            label: label.into(),
            provider: None,
        }
    }
}

/// The settings segmented control: options sized to their text.
pub(super) fn segmented<T: PartialEq + Clone + 'static>(
    id: &'static str,
    label: &'static str,
    value: &T,
    options: Vec<Choice<T>>,
    change: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    div()
        .id(SharedString::from(format!("usage-{id}")))
        .role(Role::RadioGroup)
        .aria_label(label)
        .flex()
        .flex_shrink_0()
        .max_w_full()
        .gap(px(2.))
        .rounded_md()
        .border_1()
        .border_color(content(0.1))
        .p(px(2.))
        .text_size(px(12.))
        .line_height(px(16.))
        .children(options.into_iter().enumerate().map(|(index, option)| {
            let selected = &option.value == value;
            let change = change.clone();
            let picked = option.value.clone();
            div()
                .id(SharedString::from(format!("usage-{id}-{index}")))
                .debug_selector(move || format!("usage-{id}-{index}"))
                .role(Role::RadioButton)
                .aria_label(option.label.clone())
                .aria_selected(selected)
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(6.))
                .whitespace_nowrap()
                .rounded(px(5.))
                .px(px(10.))
                .py_1()
                .cursor_pointer()
                .map(|d| {
                    if selected {
                        d.bg(content(0.1)).text_color(content(1.))
                    } else {
                        d.text_color(content(0.5))
                            .hover(|s| s.text_color(content(1.)))
                    }
                })
                .when_some(option.provider, |d, provider| {
                    d.child(provider_icon(&provider, 14.))
                })
                .child(option.label)
                .on_click(move |_, window, cx| change(picked.clone(), window, cx))
        }))
        .into_any_element()
}

/// ChartTooltip: a readout beside `x`, opening toward the roomier side.
pub(super) fn tooltip(x: f32, y: f32, width: f32, children: Vec<AnyElement>) -> AnyElement {
    let flip = x > width / 2.;
    let room = ((if flip { x } else { width - x }) - 12.).max(120.);
    div()
        .absolute()
        .top(px(y))
        .map(|d| {
            if flip {
                d.right(px(width - x + 12.))
            } else {
                d.left(px(x + 12.))
            }
        })
        .max_w(px(room.min(304.)))
        .rounded_lg()
        .border_1()
        .border_color(content(0.1))
        .bg(background_base())
        .shadow_lg()
        .px(px(10.))
        .py_2()
        .text_size(px(12.))
        .line_height(px(17.))
        .text_color(content(1.))
        .flex()
        .flex_col()
        .children(children)
        .into_any_element()
}

/// TooltipRow: the name, then its value.
pub(super) fn tooltip_row(
    mark: Option<AnyElement>,
    name: impl Into<SharedString>,
    value: impl Into<SharedString>,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .children(mark)
        .child(
            div()
                .min_w_0()
                .flex_1()
                .truncate()
                .text_color(content(0.6))
                .child(name.into()),
        )
        .child(
            div()
                .pl_3()
                .font_weight(FontWeight::MEDIUM)
                .child(value.into()),
        )
        .into_any_element()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Align {
    Start,
    Middle,
    End,
}

fn shape(text: &str, size: f32, color: Hsla, window: &mut Window) -> gpui::ShapedLine {
    let mut font = window.text_style().font();
    font.features = crate::right_panel::tabular();
    let run = TextRun {
        len: text.len(),
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text.to_owned().into(), px(size), &[run], None)
}

/// The width `text` takes at `size`.
pub(super) fn measure(text: &str, size: f32, window: &mut Window) -> f32 {
    if text.is_empty() {
        return 0.;
    }
    shape(text, size, content(1.), window).width.as_f32()
}

/// Paints one line with its vertical centre at `at.y`, like SVG `<text>`
/// with `text-anchor`.
pub(super) fn paint_text(
    text: &str,
    at: Point<Pixels>,
    align: Align,
    size: f32,
    color: Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    if text.is_empty() {
        return;
    }
    let line = shape(text, size, color, window);
    let width = line.width.as_f32();
    let shift = match align {
        Align::Start => 0.,
        Align::Middle => width / 2.,
        Align::End => width,
    };
    let height = size * 1.3;
    let _ = line.paint(
        at - point(px(shift), px(height / 2.)),
        px(height),
        gpui::TextAlign::Left,
        None,
        window,
        cx,
    );
}
