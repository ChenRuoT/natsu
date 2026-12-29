//! What the burndown curve and the trend of every provider draw with: the
//! time axis, the smooth line and its marks.
use super::{burndown, trend};
use crate::{
    popover::AnchorSlot,
    settings::charts::{Align, limited_slope, measure, paint_text},
    theme::*,
};
use chrono::{Duration, Local, NaiveDateTime, NaiveTime, TimeZone};
use gpui::{
    AnyElement, App, Bounds, Context, Div, Hsla, MouseMoveEvent, PathBuilder, Pixels, Point,
    Render, Stateful, Window, div, fill, point, prelude::*, px, size,
};
use natsu_core::{
    i18n::locale,
    usage::{forecast::BurndownPoint, statistics::Format},
};
use std::sync::Arc;

/// The plot's side edges; the left one matches Statistics' trend.
pub(super) const LEFT: f32 = 44.;
pub(super) const RIGHT: f32 = 12.;

pub(super) fn dash(
    from: Point<Pixels>,
    to: Point<Pixels>,
    (on, off): (f32, f32),
    width: f32,
    color: Hsla,
    window: &mut Window,
) {
    let mut path = PathBuilder::stroke(px(width)).dash_array(&[px(on), px(off)]);
    path.move_to(from);
    path.line_to(to);
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// A point on the curve, ringed with the page's colour as Statistics' are.
pub(super) fn dot(center: Point<Pixels>, radius: f32, color: Hsla, window: &mut Window) {
    window.paint_quad(
        fill(
            Bounds::new(
                center - point(px(radius), px(radius)),
                size(px(radius * 2.), px(radius * 2.)),
            ),
            color,
        )
        .corner_radii(px(radius))
        .border_widths(px(1.5))
        .border_color(background_base()),
    );
}

pub(super) fn display_value(used_percent: f64, show_remaining: bool) -> f64 {
    let used = used_percent.clamp(0., 100.);
    if show_remaining { 100. - used } else { used }
}

/// Round local times between `start` and `end`, about `most` of them, with
/// whether they are whole days.
pub(super) fn time_ticks(start: i64, end: i64, most: usize) -> (Vec<i64>, bool) {
    let hours = ((end - start).max(1) as f64 / 3_600_000.).max(1.);
    let step = [1i64, 2, 3, 6, 12, 24, 48, 72, 120, 168, 240]
        .into_iter()
        .find(|step| hours / *step as f64 <= most.max(1) as f64)
        .unwrap_or(720);
    let Some(first) = Local.timestamp_millis_opt(start).earliest() else {
        return (Vec::new(), false);
    };
    let mut at = first.naive_local().date().and_time(NaiveTime::MIN);
    let mut ticks = Vec::new();
    while ticks.len() < 64 {
        if let Some(ms) = Local.from_local_datetime(&at).earliest() {
            let ms = ms.timestamp_millis();
            if ms >= end {
                break;
            }
            if ms > start {
                ticks.push(ms);
            }
        }
        at += Duration::hours(step);
    }
    (ticks, step >= 24)
}

pub(super) fn local(at: i64) -> NaiveDateTime {
    Local
        .timestamp_millis_opt(at)
        .earliest()
        .map(|time| time.naive_local())
        .unwrap_or_default()
}

/// The local times under a plot whose baseline is at `bottom`.
pub(super) fn time_axis(
    origin: Point<Pixels>,
    (start, end): (i64, i64),
    right: f32,
    bottom: f32,
    window: &mut Window,
    cx: &mut App,
) {
    let format = Format::new(locale());
    let span = (end - start).max(1) as f64;
    let most = ((right - LEFT) / 64.) as usize;
    let (ticks, days) = time_ticks(start, end, most.min(8));
    for ms in ticks {
        let time = local(ms);
        let text = if !days {
            format.clock(time)
        } else if span <= 8. * 86_400_000. {
            format.weekday(time)
        } else {
            format.day(time)
        };
        let half = measure(&text, 10., window) / 2.;
        let x = LEFT + ((ms - start) as f64 / span) as f32 * (right - LEFT);
        if x - half < LEFT || x + half > right {
            continue;
        }
        window.paint_quad(fill(
            Bounds::new(
                origin + point(px(x - 0.5), px(bottom)),
                size(px(1.), px(3.)),
            ),
            content(0.15),
        ));
        paint_text(
            &text,
            origin + point(px(x), px(bottom + 13.)),
            Align::Middle,
            10.,
            content(0.45),
            window,
            cx,
        );
    }
}

/// Continues `path` from the first of `points` through the rest, without
/// overshooting any of them.
pub(super) fn trace(path: &mut PathBuilder, origin: Point<Pixels>, points: &[(f32, f32)]) {
    let slope = |a: &(f32, f32), b: &(f32, f32)| {
        let run = b.0 - a.0;
        (run > 0.01).then(|| f64::from((b.1 - a.1) / run))
    };
    let tangents: Vec<f32> = (0..points.len())
        .map(|i| {
            let before = i.checked_sub(1).and_then(|p| slope(&points[p], &points[i]));
            let after = points.get(i + 1).and_then(|next| slope(&points[i], next));
            limited_slope(before, after) as f32
        })
        .collect();
    let at = |x: f32, y: f32| origin + point(px(x), px(y));
    for i in 1..points.len() {
        let (a, b) = (points[i - 1], points[i]);
        let third = (b.0 - a.0) / 3.;
        path.cubic_bezier_to(
            at(b.0, b.1),
            at(a.0 + third, a.1 + tangents[i - 1] * third),
            at(b.0 - third, b.1 - tangents[i] * third),
        );
    }
}

/// A smooth solid line through `points`.
pub(super) fn line(
    origin: Point<Pixels>,
    points: &[(f32, f32)],
    width: f32,
    color: Hsla,
    window: &mut Window,
) {
    let [first, _, ..] = points else { return };
    let mut path = PathBuilder::stroke(px(width));
    path.move_to(origin + point(px(first.0), px(first.1)));
    trace(&mut path, origin, points);
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// How a line looks where nothing was recorded.
pub(super) fn unrecorded(color: Hsla) -> Hsla {
    color.opacity(0.4)
}

/// The stretches of `points` recorded without a gap, in order.
pub(super) fn stretches(points: &[BurndownPoint]) -> impl Iterator<Item = &[BurndownPoint]> {
    points.chunk_by(|a, b| !a.unrecorded_until(b))
}

/// A line through a cycle's readings: solid where they follow each other, thin
/// and faint from the last one before a gap to the first one after it.
pub(super) fn measured_line(
    origin: Point<Pixels>,
    points: &[BurndownPoint],
    spot: impl Fn(&BurndownPoint) -> (f32, f32),
    color: Hsla,
    window: &mut Window,
) {
    let mut before: Option<(f32, f32)> = None;
    for stretch in stretches(points) {
        let spots: Vec<_> = stretch.iter().map(&spot).collect();
        if let Some(from) = before {
            line(origin, &[from, spots[0]], 1., unrecorded(color), window);
        }
        line(origin, &spots, 2., color, window);
        before = spots.last().copied();
    }
}

/// Prepared plot data owned by [`ChartPlot`] so pointer hover updates re-render
/// only the plot surface without notifying `PlanLimits`.
#[derive(Clone, PartialEq)]
pub(super) enum ChartContent {
    Empty,
    Trend(Arc<trend::PlotData>),
    Burndown(Arc<burndown::PlotData>),
}

/// Interactive Trend / Burndown plot surface isolated as a child GPUI entity.
/// Mount it without `.cached`: `PlanLimits` sets its content while rendering,
/// and a notification from inside a draw does not reach that frame.
pub(super) struct ChartPlot {
    content: ChartContent,
    hover: Option<f32>,
    slot: AnchorSlot,
    #[cfg(test)]
    pub(super) render_count: usize,
}

impl ChartPlot {
    pub(super) fn new() -> Self {
        Self {
            content: ChartContent::Empty,
            hover: None,
            slot: AnchorSlot::default(),
            #[cfg(test)]
            render_count: 0,
        }
    }

    pub(super) fn set_content(&mut self, next: ChartContent, cx: &mut Context<Self>) {
        if self.content == next {
            return;
        }
        if std::mem::discriminant(&self.content) != std::mem::discriminant(&next) {
            self.hover = None;
        }
        self.content = next;
        cx.notify();
    }

    pub(super) fn clear_hover(&mut self, cx: &mut Context<Self>) {
        if self.hover.take().is_some() {
            cx.notify();
        }
    }

    #[cfg(test)]
    pub(super) fn hover(&self) -> Option<f32> {
        self.hover
    }

    #[cfg(test)]
    pub(super) fn slot(&self) -> &AnchorSlot {
        &self.slot
    }
}

impl Render for ChartPlot {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.render_count += 1;
        }
        match &self.content {
            ChartContent::Empty => div().into_any_element(),
            ChartContent::Trend(data) => {
                trend::render_plot(Arc::clone(data), self.hover, &self.slot, cx)
            }
            ChartContent::Burndown(data) => {
                burndown::render_plot(Arc::clone(data), self.hover, &self.slot, cx)
            }
        }
    }
}

/// Attaches mouse-move and hover-leave listeners that update only [`ChartPlot`].
pub(super) fn attach_hover(
    el: Stateful<Div>,
    slot: AnchorSlot,
    cx: &mut Context<ChartPlot>,
) -> Stateful<Div> {
    el.on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
        let Some(bounds) = slot.get() else { return };
        let x = (event.position.x - bounds.origin.x).as_f32();
        let right = bounds.size.width.as_f32().max(160.) - RIGHT;
        let next = (LEFT..=right)
            .contains(&x)
            .then_some((x - LEFT) / (right - LEFT));
        if next != this.hover {
            this.hover = next;
            cx.notify();
        }
    }))
    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
        if !hovered && this.hover.take().is_some() {
            cx.notify();
        }
    }))
}

/// A short stretch of a line, for the legend and the readout.
pub(super) fn stroke_mark(color: Hsla, dashed: bool) -> AnyElement {
    let bar = |width: f32| {
        div()
            .w(px(width))
            .h(px(2.))
            .flex_shrink_0()
            .rounded_full()
            .bg(color)
    };
    if dashed {
        div()
            .flex()
            .flex_shrink_0()
            .gap(px(2.))
            .child(bar(4.))
            .child(bar(4.))
            .into_any_element()
    } else {
        bar(10.).into_any_element()
    }
}
