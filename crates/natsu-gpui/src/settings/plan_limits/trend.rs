//! Every provider's usage in one chart, while no window is picked: a line per
//! quota on one time axis, solid up to now and dashed on to its reset.
use super::{
    Meter, PlanLimits,
    plot::{
        ChartContent, ChartPlot, LEFT, RIGHT, attach_hover, dash, display_value, dot,
        measured_line, stretches, stroke_mark, time_axis, unrecorded,
    },
    widgets::{critical_color, format_clock_time, window_title},
};
use crate::{
    popover::AnchorSlot,
    settings::charts::{
        Align, Choice, measure, paint_text, paint_tick, segmented, series_color, tooltip,
        tooltip_row,
    },
    theme::*,
};
use gpui::{
    AnyElement, App, Bounds, Context, FontWeight, Hsla, Pixels, Role, SharedString, Window, canvas,
    div, fill, point, prelude::*, px, size,
};
use natsu_core::{
    i18n::{tr, tr_fmt},
    provider::Kind,
    usage::{
        self, QuotaSample, QuotaSampleKey,
        forecast::{
            BurndownPoint, CYCLE_MATCH_TOLERANCE_MS, RESET_DROP_PP, UNRECORDED_AFTER_MS,
            WindowForecast, build_burndown_with_forecast,
        },
    },
};
use std::{collections::HashSet, sync::Arc};

const TOP: f32 = 24.;
const BOTTOM: f32 = 168.;
const HEIGHT: f32 = 190.;
/// The provider mark at the end of a measured line.
const BADGE: f32 = 18.;
const MINUTE_MS: i64 = 60_000;
const DAY_MS: i64 = 24 * 60 * MINUTE_MS;

/// Windows of a similar length share a time axis; hours and weeks do not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Span {
    Long,
    Short,
}

impl Span {
    fn of(minutes: u64) -> Self {
        if minutes > 1_440 {
            Self::Long
        } else {
            Self::Short
        }
    }
}

/// Cached lightweight legend/switch metadata so hover repaints skip `trend_series`,
/// `cycles`, `future`, and `clip`.
#[derive(Clone)]
pub(super) struct CachedTrend {
    span: Span,
    switch_titles: Option<(SharedString, SharedString)>,
    legend: Vec<LegendItem>,
}

#[derive(Clone)]
struct LegendItem {
    key: QuotaSampleKey,
    kind: Kind,
    name: SharedString,
    window: SharedString,
    color: Hsla,
    used: f64,
}

/// One quota's line.
pub(super) struct Series {
    key: QuotaSampleKey,
    kind: Kind,
    name: SharedString,
    minutes: u64,
    window: SharedString,
    pub(super) color: Hsla,
    used: f64,
    /// A line for each cycle; the drop at a reset is not joined.
    cycles: Vec<Vec<BurndownPoint>>,
    /// Now, then the limit if it is reached, then the reset.
    future: Vec<BurndownPoint>,
    resets_at: Option<i64>,
}

/// Splits readings, oldest first, where the quota was reset between two.
fn cycles(samples: impl IntoIterator<Item = QuotaSample>) -> Vec<Vec<BurndownPoint>> {
    let mut out: Vec<Vec<BurndownPoint>> = Vec::new();
    let mut last: Option<QuotaSample> = None;
    for sample in samples {
        let used = sample.used_percent.clamp(0., 100.);
        let new = last.is_none_or(|last| {
            let drop = last.used_percent - used;
            let expired = last.resets_at.is_some_and(|at| at <= sample.recorded_at);
            let moved = match (last.resets_at, sample.resets_at) {
                (Some(a), Some(b)) => (a - b).abs() > CYCLE_MATCH_TOLERANCE_MS,
                (a, b) => a != b,
            };
            // Between two idle readings far apart, a cycle may have come and gone.
            let apart = sample.recorded_at - last.recorded_at > UNRECORDED_AFTER_MS;
            drop > RESET_DROP_PP
                || (drop > 0. && moved)
                || (expired && moved && (last.used_percent > 0. || apart))
        });
        let point = BurndownPoint {
            at_ms: sample.recorded_at,
            used_percent: used,
        };
        match out.last_mut() {
            Some(cycle) if !new => cycle.push(point),
            _ => out.push(vec![point]),
        }
        last = Some(sample);
    }
    out
}

/// The value at `at` on the straight line between the points around it.
fn value_at(points: &[BurndownPoint], at: i64) -> Option<f64> {
    points.windows(2).find_map(|pair| {
        let (a, b) = (pair[0], pair[1]);
        (a.at_ms <= at && at <= b.at_ms).then(|| {
            let run = (b.at_ms - a.at_ms).max(1) as f64;
            a.used_percent + (b.used_percent - a.used_percent) * (at - a.at_ms) as f64 / run
        })
    })
}

/// Drops what came before `start`, cutting the line that crosses it.
fn clip(cycles: Vec<Vec<BurndownPoint>>, start: i64) -> Vec<Vec<BurndownPoint>> {
    cycles
        .into_iter()
        .filter_map(|points| {
            let edge = value_at(&points, start).map(|used_percent| BurndownPoint {
                at_ms: start,
                used_percent,
            });
            let kept: Vec<_> = edge
                .into_iter()
                .chain(points.into_iter().filter(|p| p.at_ms > start))
                .collect();
            (!kept.is_empty()).then_some(kept)
        })
        .collect()
}

/// The stretch of time the chart shows: back over one window, or a day for
/// windows of hours, and on to the last reset. It starts at the first reading
/// when there are few, so a new install does not get an empty chart.
fn domain(series: &[Series], now: i64) -> (i64, i64) {
    let longest = series.iter().map(|s| s.minutes).max().unwrap_or(0) as i64 * MINUTE_MS;
    let back = longest.clamp(DAY_MS, 14 * DAY_MS);
    let first = series
        .iter()
        .flat_map(|s| s.cycles.iter().flatten())
        .map(|p| p.at_ms)
        .min()
        .unwrap_or(now);
    let start = first.clamp(now - back, now - back / 7);
    let end = series
        .iter()
        .filter_map(|s| s.resets_at)
        .max()
        .unwrap_or(now)
        .clamp(now + (now - start) / 12, now + back);
    (start, end)
}

/// Pure data-driven summary for the multi-provider plan limits trend chart.
pub(crate) fn trend_summary(data: &PlotData) -> String {
    const MAX_PROVIDERS: usize = 5;
    let header = tr("Usage by provider").to_owned();
    let mut ranked: Vec<(&str, f64)> = data
        .lines
        .iter()
        .filter_map(|line| {
            let latest = line
                .cycles
                .last()
                .and_then(|cycle| cycle.last())
                .or_else(|| line.future.first())?;
            latest
                .used_percent
                .is_finite()
                .then_some((line.name.as_ref(), latest.used_percent))
        })
        .collect();
    if ranked.is_empty() {
        return format!("{header}. {}", tr("No data"));
    }
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut items: Vec<String> = ranked
        .iter()
        .take(MAX_PROVIDERS)
        .map(|(name, used)| {
            let shown = format!("{:.0}", display_value(*used, data.show_remaining));
            let value = if data.show_remaining {
                tr_fmt("{percent}% left", &[("percent", &shown)])
            } else {
                tr_fmt("{percent}% used", &[("percent", &shown)])
            };
            tr_fmt("{label}: {value}", &[("label", name), ("value", &value)])
        })
        .collect();
    if ranked.len() > MAX_PROVIDERS {
        items.push(tr_fmt(
            "+{count} more",
            &[("count", &(ranked.len() - MAX_PROVIDERS))],
        ));
    }
    format!("{header}. {}", items.join(", "))
}

#[derive(Clone, PartialEq)]
pub(super) struct PlotData {
    pub(super) start: i64,
    pub(super) end: i64,
    pub(super) now: i64,
    pub(super) show_remaining: bool,
    pub(super) lines: Vec<PlotLine>,
}

#[derive(Clone, PartialEq)]
pub(super) struct PlotLine {
    pub(super) kind: Kind,
    pub(super) name: SharedString,
    pub(super) color: Hsla,
    pub(super) cycles: Vec<Vec<BurndownPoint>>,
    pub(super) future: Vec<BurndownPoint>,
}

impl PlotData {
    fn x(&self, at: i64, right: f32) -> f32 {
        let share = (at - self.start) as f64 / (self.end - self.start).max(1) as f64;
        LEFT + share.clamp(0., 1.) as f32 * (right - LEFT)
    }

    fn y(&self, used: f64) -> f32 {
        BOTTOM - display_value(used, self.show_remaining) as f32 / 100. * (BOTTOM - TOP)
    }

    fn paint(&self, hover: Option<f32>, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let origin = bounds.origin;
        let right = bounds.size.width.as_f32().max(160.) - RIGHT;
        let at = |x: f32, y: f32| origin + point(px(x), px(y));
        let now_x = self.x(self.now, right);

        // Everything after now is a projection.
        window.paint_quad(fill(
            Bounds::new(at(now_x, TOP), size(px(right - now_x), px(BOTTOM - TOP))),
            content(0.035),
        ));
        for shown in [0., 25., 50., 75., 100.] {
            paint_tick(
                origin,
                LEFT,
                right,
                BOTTOM - shown / 100. * (BOTTOM - TOP),
                shown == 0.,
                &format!("{shown:.0}%"),
                window,
                cx,
            );
        }
        window.paint_quad(fill(
            Bounds::new(at(LEFT, self.y(100.) - 0.5), size(px(right - LEFT), px(1.))),
            critical_color(0.6),
        ));
        window.paint_quad(fill(
            Bounds::new(
                at(now_x - 0.5, TOP - 6.),
                size(px(1.), px(BOTTOM - TOP + 6.)),
            ),
            content(0.3),
        ));
        let text = tr("Now");
        let half = measure(text, 10., window) / 2.;
        let now_label = now_x.clamp(LEFT + half, right - half);
        paint_text(
            text,
            at(now_label, 9.),
            Align::Middle,
            10.,
            content(0.7),
            window,
            cx,
        );
        time_axis(origin, (self.start, self.end), right, BOTTOM, window, cx);
        if let Some(frac) = hover {
            window.paint_quad(fill(
                Bounds::new(
                    at(LEFT + frac * (right - LEFT) - 0.5, TOP),
                    size(px(1.), px(BOTTOM - TOP)),
                ),
                content(0.2),
            ));
        }

        for series in &self.lines {
            let color = series.color;
            for cycle in &series.cycles {
                let spot = |p: &BurndownPoint| (self.x(p.at_ms, right), self.y(p.used_percent));
                measured_line(origin, cycle, spot, color, window);
                // A reading with none beside it has no line to show it.
                for stretch in stretches(cycle) {
                    if let [only] = stretch {
                        let (x, y) = spot(only);
                        dot(at(x, y), 3.5, color, window);
                    }
                }
            }
            for pair in series.future.windows(2) {
                let spot = |p: &BurndownPoint| at(self.x(p.at_ms, right), self.y(p.used_percent));
                dash(spot(&pair[0]), spot(&pair[1]), (5., 4.), 2., color, window);
            }
            let count = series.future.len();
            for (i, p) in series.future.iter().enumerate().skip(1) {
                if p.at_ms > self.end {
                    continue;
                }
                let spot = at(self.x(p.at_ms, right), self.y(p.used_percent));
                if i + 1 == count {
                    ring(spot, color, window);
                } else {
                    dot(spot, 4., color, window);
                }
            }
        }
        // When each quota resets, over its ring where there is room.
        let mut taken = vec![(now_label - half, now_label + half, 9.)];
        for series in &self.lines {
            let Some(last) = series.future.last().filter(|p| p.at_ms <= self.end) else {
                continue;
            };
            let clock = format_clock_time(last.at_ms, self.now);
            let text = tr_fmt("Resets {time}", &[("time", &clock)]);
            let half = measure(&text, 10., window) / 2.;
            let x = self
                .x(last.at_ms, right)
                .clamp(LEFT + half, right + RIGHT - half);
            // On the side the line does not come from: what is left falls.
            let spot = self.y(last.used_percent);
            let y = if self.show_remaining && spot + 20. < BOTTOM {
                spot + 13.
            } else {
                (spot - 13.).max(9.)
            };
            let clear = |(from, to, line): &(f32, f32, f32)| {
                x + half + 6. < *from || x - half - 6. > *to || (y - line).abs() > 12.
            };
            if !taken.iter().all(clear) {
                continue;
            }
            taken.push((x - half, x + half, y));
            paint_text(
                &text,
                at(x, y),
                Align::Middle,
                10.,
                content(0.7),
                window,
                cx,
            );
        }
        if let Some(frac) = hover {
            let time = self.time(frac);
            for series in &self.lines {
                if let Some((used, true)) = series.value(time, self.now) {
                    let spot = at(LEFT + frac * (right - LEFT), self.y(used));
                    dot(spot, 4.5, series.color, window);
                }
            }
        }
    }

    fn time(&self, frac: f32) -> i64 {
        self.start + ((self.end - self.start) as f64 * f64::from(frac)).round() as i64
    }
}

pub(super) fn render_plot(
    data: Arc<PlotData>,
    hover: Option<f32>,
    slot: &AnchorSlot,
    cx: &mut Context<ChartPlot>,
) -> AnyElement {
    let width = slot.get().map(|b| b.size.width.as_f32().max(160.));
    let badges = width.map(|width| {
        let last = |line: &PlotLine| line.cycles.last().and_then(|c| c.last()).copied();
        let ended: Vec<_> = data
            .lines
            .iter()
            .filter_map(|line| Some((line, last(line)?)))
            .collect();
        let wanted: Vec<f32> = ended.iter().map(|(_, p)| data.y(p.used_percent)).collect();
        let half = BADGE / 2.;
        ended
            .iter()
            .zip(spread(&wanted, BADGE + 2.))
            .map(|((line, p), y)| {
                div()
                    .absolute()
                    .left(px(data.x(p.at_ms, width - RIGHT) - half))
                    .top(px(y - half))
                    .size(px(BADGE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(background_base())
                    .border_1()
                    .border_color(line.color)
                    .child(provider_icon(line.kind.id(), 10.))
            })
            .collect::<Vec<_>>()
    });
    let card = hover.zip(width).map(|(frac, width)| {
        let at = data.time(frac);
        let now = data.now;
        let show_remaining = data.show_remaining;
        let mut rows = vec![
            div()
                .mb_1()
                .flex()
                .gap_1()
                .text_color(content(0.6))
                .child(format_clock_time(at, now))
                .when(at > now, |d| d.child("·").child(tr("Projected")))
                .into_any_element(),
        ];
        let mut values: Vec<_> = data
            .lines
            .iter()
            .filter_map(|line| Some((line, line.value(at, now)?)))
            .collect();
        values.sort_by(|a, b| b.1.0.total_cmp(&a.1.0));
        if values.is_empty() {
            rows.push(div().child(tr("No data")).into_any_element());
        }
        rows.extend(values.into_iter().map(|(line, (used, recorded))| {
            let color = if recorded {
                line.color
            } else {
                unrecorded(line.color)
            };
            let mark = div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(6.))
                .child(stroke_mark(color, at > now))
                .child(provider_icon(line.kind.id(), 12.));
            tooltip_row(
                Some(mark.into_any_element()),
                line.name.clone(),
                if recorded {
                    format!("{:.0}%", display_value(used, show_remaining))
                } else {
                    tr("Not recorded").to_owned()
                },
            )
        }));
        let x = LEFT + frac * (width - RIGHT - LEFT);
        tooltip(x, TOP, width, rows)
    });
    let summary = trend_summary(&data);
    let paint_data = Arc::clone(&data);
    let el = crate::visuals::a11y::accessible_canvas("limits-trend-chart", summary, None)
        .debug_selector(|| "limits-trend-chart".into())
        .relative()
        .w_full()
        .h(px(HEIGHT))
        .child(slot.width_probe(cx.entity_id()))
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, cx| paint_data.paint(hover, bounds, window, cx),
            )
            .size_full(),
        )
        .children(badges.into_iter().flatten())
        .children(card);
    attach_hover(el, slot.clone(), cx).into_any_element()
}

impl PlotLine {
    /// The line's height at `at`, and whether that is a figure to quote: across
    /// a gap in the readings it is only where the line happens to run.
    fn value(&self, at: i64, now: i64) -> Option<(f64, bool)> {
        let projected = || Some((value_at(&self.future, at)?, true));
        if at > now {
            return projected();
        }
        let measured = self.cycles.iter().find_map(|cycle| {
            let used = value_at(cycle, at)?;
            let recorded = stretches(cycle).any(|stretch| {
                let (first, last) = (stretch[0], stretch[stretch.len() - 1]);
                (first.at_ms..=last.at_ms).contains(&at)
            });
            Some((used, recorded))
        });
        // The projection starts at the last reading, which may be older.
        measured.or_else(projected)
    }
}

/// The hollow mark where a quota resets.
fn ring(center: gpui::Point<Pixels>, color: Hsla, window: &mut Window) {
    window.paint_quad(
        fill(
            Bounds::new(center - point(px(4.), px(4.)), size(px(8.), px(8.))),
            background_base(),
        )
        .corner_radii(px(4.))
        .border_widths(px(2.))
        .border_color(color),
    );
}

/// Vertical centres for marks that want `wanted`, at least `gap` apart and
/// inside the plot, in the order given.
fn spread(wanted: &[f32], gap: f32) -> Vec<f32> {
    let mut order: Vec<usize> = (0..wanted.len()).collect();
    order.sort_by(|a, b| wanted[*a].total_cmp(&wanted[*b]));
    let mut out = vec![0.; wanted.len()];
    let mut above = f32::NEG_INFINITY;
    for &i in &order {
        out[i] = wanted[i].max(above + gap);
        above = out[i];
    }
    let mut below = BOTTOM + gap;
    for &i in order.iter().rev() {
        out[i] = out[i].min(below - gap);
        below = out[i];
    }
    out
}

impl PlanLimits {
    /// The colour of a quota, the same for as long as the page is open.
    fn trend_color(&mut self, slot: &str) -> Hsla {
        let next = self.trend_colors.len();
        series_color(*self.trend_colors.entry(slot.to_owned()).or_insert(next))
    }

    /// Which span the trend chart currently displays, and whether both spans exist.
    pub(super) fn active_span(&self, meters: &[&Meter]) -> (Span, bool) {
        let has = |span| meters.iter().any(|m| Span::of(m.window.minutes) == span);
        let both = has(Span::Long) && has(Span::Short);
        let span = match self.trend_span {
            Some(span) if both => span,
            _ if has(Span::Long) => Span::Long,
            _ => Span::Short,
        };
        (span, both)
    }

    /// A line for every quota on the active `span` that the table lists, in its order.
    pub(super) fn trend_series(&mut self, meters: &[&Meter], span: Span, now: i64) -> Vec<Series> {
        let mut taken = HashSet::new();
        let mut out = Vec::new();
        for meter in meters {
            let (key, w) = (&meter.key, &meter.window);
            let meter_span = Span::of(w.minutes);
            // The quota keeps its colour on both axes; a second window on the
            // same axis needs its own.
            let mut slot = format!(
                "{}/{}/{}/{}",
                key.provider,
                key.account_id,
                key.billing,
                meter.scope.as_deref().unwrap_or_default()
            );
            if !taken.insert((slot.clone(), meter_span == Span::Long)) {
                slot = format!("{slot}/{}", key.window_id);
            }
            let color = self.trend_color(&slot);
            if meter_span != span {
                continue;
            }
            let samples = self.sample_slice(key);
            let live = QuotaSample {
                recorded_at: meter.updated_at,
                used_percent: w.used_percent,
                resets_at: w.resets_at,
            };
            let newer = samples
                .last()
                .is_none_or(|last| last.recorded_at < live.recorded_at);
            let cycles = cycles(samples.iter().copied().chain(newer.then_some(live)));
            let future = future(w, now, meter.forecast, &meter.cycle_samples);
            out.push(Series {
                color,
                key: key.clone(),
                kind: meter.kind,
                name: meter.name.clone(),
                minutes: w.minutes,
                window: meter.title.clone(),
                used: w.used_percent,
                cycles,
                future,
                resets_at: w.resets_at.filter(|at| *at > now),
            });
        }
        out
    }

    /// Recomputes Trend plot data and caches lightweight legend metadata; called only
    /// when account data, history, filter, selection, span, or display mode changes.
    pub(super) fn prepare_trend(
        &mut self,
        meters: &[&Meter],
        now: i64,
        cx: &mut Context<Self>,
    ) -> Option<CachedTrend> {
        #[cfg(test)]
        {
            self.trend_build_count += 1;
        }
        let (span, both) = self.active_span(meters);
        let switch_titles = both.then(|| {
            // Name the window when every line on that axis has the same one.
            let title = |span, mixed: &'static str| -> SharedString {
                let mut lengths = meters
                    .iter()
                    .map(|m| m.window.minutes)
                    .filter(|m| Span::of(*m) == span);
                let first = lengths.next().unwrap_or_default();
                if lengths.all(|m| m == first) {
                    window_title(first, None)
                } else {
                    mixed.into()
                }
            };
            (
                title(Span::Long, tr("Long windows")),
                title(Span::Short, tr("Short windows")),
            )
        });
        let mut series = self.trend_series(meters, span, now);
        if series.is_empty() {
            self.chart
                .update(cx, |plot, cx| plot.set_content(ChartContent::Empty, cx));
            return None;
        }
        let (start, end) = domain(&series, now);
        for s in &mut series {
            s.cycles = clip(std::mem::take(&mut s.cycles), start);
        }
        let legend = series
            .iter()
            .map(|s| LegendItem {
                key: s.key.clone(),
                kind: s.kind,
                name: s.name.clone(),
                window: s.window.clone(),
                color: s.color,
                used: s.used,
            })
            .collect();
        let lines = series
            .into_iter()
            .map(|s| PlotLine {
                kind: s.kind,
                name: s.name,
                color: s.color,
                cycles: s.cycles,
                future: s.future,
            })
            .collect();
        let data = PlotData {
            start,
            end,
            now,
            show_remaining: self.show_remaining,
            lines,
        };
        self.chart.update(cx, |plot, cx| {
            plot.set_content(ChartContent::Trend(Arc::new(data)), cx);
        });
        Some(CachedTrend {
            span,
            switch_titles,
            legend,
        })
    }

    /// The chart with its legend; nothing when no quota was read.
    pub(super) fn render_trend(&self, cached: &CachedTrend, cx: &mut Context<Self>) -> AnyElement {
        let switch = cached.switch_titles.as_ref().map(|(long, short)| {
            let this = cx.weak_entity();
            segmented(
                "limits-trend-span",
                tr("Chart windows"),
                &cached.span,
                vec![
                    Choice::text(Span::Long, long.clone()),
                    Choice::text(Span::Short, short.clone()),
                ],
                move |span, _, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.trend_span = Some(span);
                        this.chart.update(cx, |plot, cx| plot.clear_hover(cx));
                        cx.notify();
                    });
                },
            )
        });
        let legend = self.trend_legend(&cached.legend, switch.is_some(), cx);
        div()
            .id("limits-trend")
            .debug_selector(|| "limits-trend".into())
            .role(Role::Region)
            .aria_label(tr("Usage by provider"))
            .min_w_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .min_h(px(super::burndown::HEADER))
                    .child(legend)
                    .children(switch.map(|d| div().flex_shrink_0().child(d))),
            )
            .child(self.chart.clone())
            .into_any_element()
    }

    /// Each line's mark, name and figure; a click opens that window's curve.
    fn trend_legend(
        &self,
        series: &[LegendItem],
        switch: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // The switch beside it already names a length every line shares.
        let unnamed = !switch || series.iter().any(|s| s.window != series[0].window);
        let entries = series.iter().enumerate().map(|(i, s)| {
            let key = s.key.clone();
            let shown = display_value(s.used, self.show_remaining);
            div()
                .id(("limits-trend-series", i))
                .debug_selector(move || format!("limits-trend-series-{i}"))
                .role(Role::Button)
                .aria_label(SharedString::from(format!(
                    "{} · {} · {shown:.0}%",
                    s.name, s.window
                )))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(5.))
                .px(px(6.))
                .py(px(2.))
                .cursor_pointer()
                .hover(|d| d.bg(content(0.05)))
                .child(stroke_mark(s.color, false))
                .child(provider_icon(s.kind.id(), 13.))
                .child(div().text_color(content(0.85)).child(s.name.clone()))
                .when(unnamed, |d| {
                    d.child(div().text_color(content(0.45)).child(s.window.clone()))
                })
                .child(
                    div()
                        .font_features(crate::right_panel::tabular())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(content(0.95))
                        .child(format!("{shown:.0}%")),
                )
                .tab_index(0)
                .focus_visible(crate::theme::focus_ring)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select(Some(key.clone()), cx);
                }))
        });
        div()
            .flex_1()
            .min_w_0()
            .ml(px(-6.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_2()
            .gap_y_1()
            .text_size(px(12.))
            .line_height(px(18.))
            .children(entries)
            .into_any_element()
    }
}

/// Where the quota goes from its last reading: to the limit if it gets there,
/// where it stays, and to the reset.
fn future(
    w: &usage::Window,
    now: i64,
    forecast: WindowForecast,
    cycle_samples: &[QuotaSample],
) -> Vec<BurndownPoint> {
    let Some(curve) = build_burndown_with_forecast(w, now, forecast, cycle_samples) else {
        return Vec::new();
    };
    let full = |at_ms| BurndownPoint {
        at_ms,
        used_percent: 100.,
    };
    let mut points = curve.projection;
    if w.used_percent >= 100. {
        points = vec![full(curve.now_ms)];
    }
    if let Some(last) = points.last()
        && last.used_percent >= 100.
        && last.at_ms < curve.window_end_ms
    {
        points.push(full(curve.window_end_ms));
    }
    points
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(recorded_at: i64, used_percent: f64, resets_at: i64) -> QuotaSample {
        QuotaSample {
            recorded_at,
            used_percent,
            resets_at: Some(resets_at),
        }
    }

    #[test]
    fn a_reset_starts_a_new_line_and_jitter_does_not() {
        let hour = 60 * MINUTE_MS;
        let lines = cycles([
            sample(hour, 10., 5 * hour),
            sample(2 * hour, 30., 5 * hour + 1_000),
            sample(6 * hour, 4., 10 * hour),
            sample(7 * hour, 9., 10 * hour),
        ]);
        let used: Vec<Vec<f64>> = lines
            .iter()
            .map(|line| line.iter().map(|p| p.used_percent).collect())
            .collect();
        assert_eq!(used, [vec![10., 30.], vec![4., 9.]]);
        // An idle quota whose reset keeps moving stays one line.
        let idle = cycles((1..4).map(|i| sample(i * hour, 0., (i + 5) * hour)));
        assert_eq!(idle.len(), 1);
        // Unless it was not read for longer than its window.
        let closed = cycles([sample(0, 0., 5 * hour), sample(9 * hour, 0., 14 * hour)]);
        assert_eq!(closed.len(), 2);
    }

    #[test]
    fn a_gap_in_the_readings_has_no_figure() {
        let quarter = 15 * MINUTE_MS;
        let reset = 1_000 * quarter;
        // Closed from the third reading to the fourth, 40 quarters later.
        let line = PlotLine {
            kind: Kind::Claude,
            name: "Claude".into(),
            color: gpui::black(),
            cycles: cycles([
                sample(0, 10., reset),
                sample(quarter, 12., reset),
                sample(2 * quarter, 14., reset),
                sample(42 * quarter, 54., reset),
                sample(43 * quarter, 55., reset),
            ]),
            future: Vec::new(),
        };
        assert_eq!(line.cycles.len(), 1);
        assert_eq!(stretches(&line.cycles[0]).count(), 2);
        let now = 43 * quarter;
        assert_eq!(line.value(quarter, now), Some((12., true)));
        assert_eq!(line.value(22 * quarter, now), Some((34., false)));
        assert_eq!(line.value(42 * quarter, now), Some((54., true)));
    }

    #[test]
    fn the_line_is_cut_where_the_axis_starts() {
        let hour = 60 * MINUTE_MS;
        let lines = cycles([sample(0, 0., 9 * hour), sample(2 * hour, 20., 9 * hour)]);
        let lines = clip(lines, hour);
        assert_eq!(lines[0][0].at_ms, hour);
        assert_eq!(lines[0][0].used_percent, 10.);
        assert!(clip(lines, 3 * hour).is_empty());
    }

    #[test]
    fn a_quota_that_runs_out_stays_full_until_it_resets() {
        let hour = 60 * MINUTE_MS;
        let now = 100 * hour;
        let window = |used_percent| usage::Window {
            used_percent,
            minutes: 300,
            resets_at: Some(now + hour),
        };
        let run = |w: usage::Window| {
            let f = natsu_core::usage::forecast::forecast_with_samples(&w, now, now, &[]);
            future(&w, now, f, &[])
        };
        let points = run(window(90.));
        assert_eq!(points.len(), 3);
        assert!(points[1].at_ms < now + hour);
        assert_eq!(points[2].at_ms, now + hour);
        assert_eq!(points[2].used_percent, 100.);
        assert_eq!(run(window(100.)).len(), 2);
    }

    #[test]
    fn marks_that_would_overlap_are_spread_inside_the_plot() {
        let placed = spread(&[BOTTOM, 50., BOTTOM - 1.], 20.);
        assert_eq!(placed, [BOTTOM, 50., BOTTOM - 20.]);
    }

    #[test]
    fn trend_summary_ranks_providers_handles_empty_and_truncates() {
        let empty = trend_summary(&PlotData {
            start: 0,
            end: 100,
            now: 50,
            show_remaining: false,
            lines: vec![],
        });
        assert_eq!(empty, "Usage by provider. No data");

        let mk = |name: &'static str, used: f64| PlotLine {
            kind: Kind::Claude,
            name: name.into(),
            color: Hsla::black(),
            cycles: vec![vec![BurndownPoint {
                at_ms: 40,
                used_percent: used,
            }]],
            future: vec![],
        };
        let summary = trend_summary(&PlotData {
            start: 0,
            end: 100,
            now: 50,
            show_remaining: false,
            lines: vec![
                mk("Codex", 25.),
                mk("Claude", 80.),
                mk("Gemini", 60.),
                mk("Cursor", 50.),
                mk("Grok", 40.),
                mk("Devin", 10.),
            ],
        });
        assert!(summary.contains("Usage by provider"));
        assert!(summary.contains("Claude: 80% used"));
        assert!(summary.contains("Codex: 25% used"));
        assert!(!summary.contains("Devin"));
        assert!(summary.contains("+1 more"));
        // Ranked highest usage first.
        assert!(summary.find("Claude").unwrap() < summary.find("Gemini").unwrap());

        let remaining = trend_summary(&PlotData {
            start: 0,
            end: 100,
            now: 50,
            show_remaining: true,
            lines: vec![mk("Claude", 80.)],
        });
        assert!(remaining.contains("Claude: 20% left"));
    }
}
