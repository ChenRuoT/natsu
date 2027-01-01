//! The parts Statistics and Plan limits share: section, segmented control,
//! metric tile, table heading, tooltip and what a chart canvas paints.
use crate::theme::*;
use gpui::{
    AnyElement, App, Bounds, Div, ElementId, FontWeight, Hsla, Pixels, Point, Role, SharedString,
    Stateful, TextRun, Window, div, fill, point, prelude::*, px, size,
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

/// Align related rows with their heading on the page surface.
pub(super) fn section(
    id: &'static str,
    title: &'static str,
    description: Option<SharedString>,
    action: Option<AnyElement>,
    children: Vec<AnyElement>,
) -> AnyElement {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .role(Role::Region)
        .aria_label(title)
        .min_w_0()
        .pt_6()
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
                        .flex_basis(px(256.))
                        .child(
                            div()
                                .id(SharedString::from(format!("{id}-heading")))
                                .role(Role::Heading)
                                .aria_level(2)
                                .text_size(px(12.))
                                .line_height(px(19.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(content(0.85))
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
        .children(children)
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
        .id(id)
        .role(Role::RadioGroup)
        .aria_label(label)
        .flex()
        .flex_wrap()
        .max_w_full()
        .gap(px(2.))
        .rounded_md()
        .bg(content(0.035))
        .p(px(2.))
        .text_size(px(12.))
        .line_height(px(16.))
        .children(options.into_iter().enumerate().map(|(index, option)| {
            let selected = &option.value == value;
            let change = change.clone();
            let picked = option.value.clone();
            div()
                .id(SharedString::from(format!("{id}-{index}")))
                .debug_selector(move || format!("{id}-{index}"))
                .role(Role::RadioButton)
                .aria_label(option.label.clone())
                .aria_selected(selected)
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(6.))
                .whitespace_nowrap()
                .rounded(px(5.))
                .px_2()
                .py_1()
                .cursor_pointer()
                .map(|d| {
                    if selected {
                        d.bg(content(0.1)).text_color(content(1.))
                    } else {
                        d.text_color(content(0.5))
                            .hover(|s| s.bg(content(0.05)).text_color(content(1.)))
                    }
                })
                .when_some(option.provider, |d, provider| {
                    d.child(provider_icon(&provider, 14.))
                })
                .child(option.label)
                .tab_index(0)
                .focus_visible(crate::theme::focus_ring)
                .on_click(move |_, window, cx| change(picked.clone(), window, cx))
        }))
        .into_any_element()
}

/// A toolbar's square icon action, such as Refresh.
pub(super) fn toolbar_action(
    id: &'static str,
    label: &'static str,
    path: &'static str,
    active: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex_shrink_0()
        .debug_selector(move || id.into())
        .role(Role::Button)
        .aria_label(label)
        .size(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .cursor_pointer()
        .text_color(content(0.45))
        .hover(|s| s.bg(content(0.1)).text_color(content(1.)))
        .child(icon(path, 14.).text_color(content(if active { 0.9 } else { 0.45 })))
}

/// The label, figure and note of a metric tile. `mark` is the dot before the
/// label; a `strong` tile is the selected or urgent one.
pub(super) fn metric_tile(
    tile: Stateful<Div>,
    label: &'static str,
    value: String,
    note: String,
    mark: Option<Hsla>,
    strong: bool,
) -> Stateful<Div> {
    tile.min_w_0()
        .rounded_lg()
        .px_3()
        .py_2()
        .child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .text_size(px(11.))
                .line_height(px(16.))
                .text_color(content(if strong { 0.9 } else { 0.6 }))
                .children(mark.map(|color| div().size(px(6.)).rounded_full().bg(color)))
                .child(label),
        )
        .child(
            div()
                .truncate()
                .font_features(crate::right_panel::tabular())
                .text_size(px(20.))
                .line_height(px(26.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(content(0.95))
                .child(value),
        )
        .child(
            div()
                .text_size(px(11.))
                .line_height(px(16.))
                .text_color(content(0.55))
                .child(note),
        )
}

/// A table's column title; without a width the column takes the rest.
pub(super) fn heading(
    id: impl Into<ElementId>,
    col: usize,
    text: &'static str,
    width: Option<f32>,
    left: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::ColumnHeader)
        .aria_column_index(col)
        .px_2()
        .whitespace_nowrap()
        .map(|d| match width {
            Some(width) => d.w(px(width)).flex_shrink_0(),
            None => d.flex_1().min_w_0(),
        })
        .when(!left, |d| d.flex().justify_end())
        .child(text)
}

/// The centred line a section shows when it has nothing to list.
pub(super) fn empty(text: &'static str) -> Div {
    div()
        .px_4()
        .py_8()
        .flex()
        .justify_center()
        .text_size(px(12.))
        .text_color(content(0.45))
        .child(text)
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
        .px_2()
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

/// The colour of the `index`-th line of a chart that compares things. The
/// brand's two, then three that stay apart from them and from each other with
/// any colour vision, on both themes, and are not a status colour. More lines
/// than that are grey and rest on their marks.
pub(super) fn series_color(index: usize) -> Hsla {
    let (light, dark) = match index {
        0 => return crate::swarm::glacier(1.),
        1 => return crate::swarm::mist(1.),
        2 => (0xa454d7, 0xa377d3),
        3 => (0x628202, 0x8dab54),
        4 => (0x2c518e, 0x2564e0),
        _ => return content(0.5),
    };
    gpui::rgb(if is_light() { light } else { dark }).into()
}

/// A horizontal gridline with its value on the left; the baseline is stronger.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_tick(
    origin: Point<Pixels>,
    left: f32,
    right: f32,
    y: f32,
    baseline: bool,
    text: &str,
    window: &mut Window,
    cx: &mut App,
) {
    window.paint_quad(fill(
        Bounds::new(
            origin + point(px(left), px(y - 0.5)),
            size(px(right - left), px(1.)),
        ),
        content(if baseline { 0.15 } else { 0.08 }),
    ));
    paint_text(
        text,
        origin + point(px(left - 8.), px(y)),
        Align::End,
        10.,
        content(0.45),
        window,
        cx,
    );
}

/// The tangent between two neighbouring slopes. The smaller one bounds both
/// control points to their interval; a peak or valley is horizontal.
pub(super) fn limited_slope(left: Option<f64>, right: Option<f64>) -> f64 {
    match (left, right) {
        (Some(left), Some(right)) if left.signum() == right.signum() => {
            left.signum() * left.abs().min(right.abs())
        }
        (Some(_), Some(_)) | (None, None) => 0.,
        (Some(slope), None) | (None, Some(slope)) => slope,
    }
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
