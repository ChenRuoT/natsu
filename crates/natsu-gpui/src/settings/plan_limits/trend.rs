//! Every provider's usage in one chart, under the overview tiles: a line per
//! quota on one time axis, solid up to now and dashed on to its reset.
use super::{
    AccountEntry, PlanLimits,
    plot::{LEFT, RIGHT, dash, display_value, dot, line, stroke_mark, time_axis},
    widgets::{critical_color, format_clock_time, group_title, window_title},
};
use crate::{
    settings::charts::{
        Align, Choice, measure, paint_text, paint_tick, segmented, series_color, tooltip,
        tooltip_row,
    },
    theme::*,
};
use gpui::{
    AnyElement, App, Bounds, Context, FontWeight, Hsla, MouseMoveEvent, Pixels, Role, SharedString,
    Window, canvas, div, fill, point, prelude::*, px, size,
};
use natsu_core::{
    i18n::{tr, tr_fmt},
    provider::Kind,
    usage::{
        self, QuotaSample, QuotaSampleKey,
        forecast::{BurndownPoint, CYCLE_MATCH_TOLERANCE_MS, RESET_DROP_PP, build_burndown},
    },
};
use std::collections::HashSet;

const TOP: f32 = 24.;
const BOTTOM: f32 = 204.;
const HEIGHT: f32 = 226.;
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

/// One quota's line.
pub(super) struct Series {
    /// The quota this belongs to, which keeps its colour on both axes.
    slot: String,
    kind: Kind,
    account: String,
    name: SharedString,
    minutes: u64,
    window: SharedString,
    color: Hsla,
    used: f64,
    /// A line for each cycle; the drop at a reset is not joined.
    cycles: Vec<Vec<BurndownPoint>>,
    /// Now, then the limit if it is reached, then the reset.
    future: Vec<BurndownPoint>,
    resets_at: Option<i64>,
}

impl Series {
    pub(super) fn account(&self) -> (Kind, String) {
        (self.kind, self.account.clone())
    }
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
            drop > RESET_DROP_PP
                || (drop > 0. && moved)
                || (expired && moved && last.used_percent > 0.)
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

struct Plot {
    start: i64,
    end: i64,
    now: i64,
    show_remaining: bool,
    hover: Option<f32>,
    /// The muted lines first, so one in focus stays on top.
    lines: Vec<(PlotLine, bool)>,
}

#[derive(Clone)]
struct PlotLine {
    color: Hsla,
    cycles: Vec<Vec<BurndownPoint>>,
    future: Vec<BurndownPoint>,
}

impl Plot {
    fn x(&self, at: i64, right: f32) -> f32 {
        let share = (at - self.start) as f64 / (self.end - self.start).max(1) as f64;
        LEFT + share.clamp(0., 1.) as f32 * (right - LEFT)
    }

    fn y(&self, used: f64) -> f32 {
        BOTTOM - display_value(used, self.show_remaining) as f32 / 100. * (BOTTOM - TOP)
    }

    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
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
        if let Some(frac) = self.hover {
            window.paint_quad(fill(
                Bounds::new(
                    at(LEFT + frac * (right - LEFT) - 0.5, TOP),
                    size(px(1.), px(BOTTOM - TOP)),
                ),
                content(0.2),
            ));
        }

        for (series, muted) in &self.lines {
            let color = series.color.opacity(if *muted { 0.24 } else { 1. });
            let width = if *muted { 1.5 } else { 2. };
            for cycle in &series.cycles {
                let points: Vec<_> = cycle
                    .iter()
                    .map(|p| (self.x(p.at_ms, right), self.y(p.used_percent)))
                    .collect();
                if let [only] = points.as_slice() {
                    dot(at(only.0, only.1), 3.5, color, window);
                }
                line(origin, &points, width, color, window);
            }
            for pair in series.future.windows(2) {
                let spot = |p: &BurndownPoint| at(self.x(p.at_ms, right), self.y(p.used_percent));
                dash(
                    spot(&pair[0]),
                    spot(&pair[1]),
                    (5., 4.),
                    width,
                    color,
                    window,
                );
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
        // When each quota resets, over its ring where there is room. The lines
        // in focus come last, so they are asked first.
        let mut taken = vec![(now_label - half, now_label + half, 9.)];
        for (series, muted) in self.lines.iter().rev() {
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
            if *muted || !taken.iter().all(clear) {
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
        if let Some(frac) = self.hover {
            let time = self.time(frac);
            for (series, muted) in &self.lines {
                if !muted && let Some(used) = series.value(time, self.now) {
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

impl PlotLine {
    fn value(&self, at: i64, now: i64) -> Option<f64> {
        let measured = || self.cycles.iter().find_map(|cycle| value_at(cycle, at));
        if at > now {
            value_at(&self.future, at)
        } else {
            // The projection starts at the last reading, which may be older.
            measured().or_else(|| value_at(&self.future, at))
        }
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

    /// A line for every quota the table lists, in its order.
    pub(super) fn trend_series(&mut self, entries: &[AccountEntry], now: i64) -> Vec<Series> {
        let mut out = Vec::new();
        for entry in entries {
            let Some(snapshot) = &entry.state.snapshot else {
                continue;
            };
            let (provider, billing) = (entry.kind.id(), entry.key.billing.as_str());
            let several = entries.iter().filter(|e| e.kind == entry.kind).count() > 1;
            let mut base = entry.kind.label().to_owned();
            if several {
                base = format!("{base} · {}", entry.label);
            }
            let mut quotas = Vec::new();
            for w in super::summary_windows(snapshot) {
                let key = QuotaSampleKey::summary(provider, &entry.id, billing, w.minutes);
                quotas.push((key, base.clone(), String::new(), None, w));
            }
            for group in &snapshot.groups {
                for item in &group.windows {
                    let key = QuotaSampleKey::grouped(
                        provider,
                        &entry.id,
                        billing,
                        &group.name,
                        &item.id,
                        item.window.minutes,
                    );
                    let name = format!("{base} · {}", group_title(&group.name));
                    let label = item.label.as_deref();
                    quotas.push((key, name, group.name.clone(), label, &item.window));
                }
            }
            let mut taken = HashSet::new();
            for (key, name, scope, label, w) in quotas {
                let window = window_title(w.minutes, label);
                let mut slot = format!("{provider}/{}/{billing}/{scope}", entry.id);
                // A second window on the same axis needs its own colour.
                if !taken.insert((slot.clone(), Span::of(w.minutes) == Span::Long)) {
                    slot = format!("{slot}/{}", key.window_id);
                }
                let samples = self.sample_slice(&key);
                let live = QuotaSample {
                    recorded_at: snapshot.updated_at,
                    used_percent: w.used_percent,
                    resets_at: w.resets_at,
                };
                let newer = samples
                    .last()
                    .is_none_or(|last| last.recorded_at < live.recorded_at);
                let cycles = cycles(samples.iter().copied().chain(newer.then_some(live)));
                let future = future(w, snapshot.updated_at, now, samples);
                out.push(Series {
                    color: self.trend_color(&slot),
                    slot,
                    kind: entry.kind,
                    account: entry.id.clone(),
                    name: name.into(),
                    minutes: w.minutes,
                    window,
                    used: w.used_percent,
                    cycles,
                    future,
                    resets_at: w.resets_at.filter(|at| *at > now),
                });
            }
        }
        out
    }

    /// The chart with its legend; nothing when no quota was read.
    pub(super) fn trend(
        &mut self,
        mut series: Vec<Series>,
        now: i64,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let has = |span| series.iter().any(|s| Span::of(s.minutes) == span);
        let both = has(Span::Long) && has(Span::Short);
        let span = match self.trend_span {
            Some(span) if both => span,
            _ if has(Span::Long) => Span::Long,
            _ => Span::Short,
        };
        let switch = both.then(|| {
            // Name the window when every line on that axis has the same one.
            let title = |span, mixed: &'static str| -> SharedString {
                let mut lengths = series
                    .iter()
                    .map(|s| s.minutes)
                    .filter(|m| Span::of(*m) == span);
                let first = lengths.next().unwrap_or_default();
                if lengths.all(|m| m == first) {
                    window_title(first, None)
                } else {
                    mixed.into()
                }
            };
            let this = cx.weak_entity();
            segmented(
                "limits-trend-span",
                tr("Chart windows"),
                &span,
                vec![
                    Choice::text(Span::Long, title(Span::Long, tr("Long windows"))),
                    Choice::text(Span::Short, title(Span::Short, tr("Short windows"))),
                ],
                move |span, _, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.trend_span = Some(span);
                        this.trend_hover = None;
                        cx.notify();
                    });
                },
            )
        });
        series.retain(|s| Span::of(s.minutes) == span);
        if series.is_empty() {
            return None;
        }
        let (start, end) = domain(&series, now);
        for s in &mut series {
            s.cycles = clip(std::mem::take(&mut s.cycles), start);
        }
        let focus = self
            .trend_focus
            .clone()
            .filter(|slot| series.iter().any(|s| s.slot == *slot));
        let legend = self.trend_legend(&series, switch.is_some(), focus.as_deref(), cx);
        let chart = self.trend_plot(&series, (start, end), focus.as_deref(), now, cx);
        Some(
            div()
                .id("limits-trend")
                .debug_selector(|| "limits-trend".into())
                .role(Role::Region)
                .aria_label(tr("Usage by provider"))
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap_3()
                        .pb_2()
                        .child(legend)
                        .children(switch.map(|d| div().flex_shrink_0().child(d))),
                )
                .child(chart)
                .into_any_element(),
        )
    }

    /// Each line's mark, name and figure; one can be singled out.
    fn trend_legend(
        &self,
        series: &[Series],
        switch: bool,
        focus: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // The switch beside it already names a length every line shares.
        let unnamed = !switch || series.iter().any(|s| s.window != series[0].window);
        let entries = series.iter().enumerate().map(|(i, s)| {
            let selected = focus == Some(s.slot.as_str());
            let slot = s.slot.clone();
            let shown = display_value(s.used, self.show_remaining);
            div()
                .id(("limits-trend-series", i))
                .debug_selector(move || format!("limits-trend-series-{i}"))
                .role(Role::Button)
                .aria_label(SharedString::from(format!(
                    "{} · {} · {shown:.0}%",
                    s.name, s.window
                )))
                .aria_toggled(if selected {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(5.))
                .px(px(6.))
                .py(px(2.))
                .cursor_pointer()
                .hover(|d| d.bg(content(0.05)))
                .when(selected, |d| d.bg(content(0.08)))
                .when(focus.is_some() && !selected, |d| d.opacity(0.5))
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
                .on_click(cx.listener(move |this, _, _, cx| {
                    let same = this.trend_focus.as_ref() == Some(&slot);
                    this.trend_focus = (!same).then(|| slot.clone());
                    cx.notify();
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

    fn trend_plot(
        &mut self,
        series: &[Series],
        (start, end): (i64, i64),
        focus: Option<&str>,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let slot = self.trend_slot.clone();
        let show_remaining = self.show_remaining;
        let muted = |s: &Series| focus.is_some_and(|slot| slot != s.slot);
        let mut lines: Vec<_> = series
            .iter()
            .map(|s| {
                let line = PlotLine {
                    color: s.color,
                    cycles: s.cycles.clone(),
                    future: s.future.clone(),
                };
                (line, muted(s))
            })
            .collect();
        lines.sort_by_key(|(_, muted)| !muted);
        let plot = Plot {
            start,
            end,
            now,
            show_remaining,
            hover: self.trend_hover,
            lines,
        };
        let width = slot.get().map(|b| b.size.width.as_f32().max(160.));
        let badges = width.map(|width| {
            let last = |s: &Series| s.cycles.last().and_then(|c| c.last()).copied();
            let ended: Vec<_> = series.iter().filter_map(|s| Some((s, last(s)?))).collect();
            let wanted: Vec<f32> = ended.iter().map(|(_, p)| plot.y(p.used_percent)).collect();
            let half = BADGE / 2.;
            ended
                .iter()
                .zip(spread(&wanted, BADGE + 2.))
                .map(|((s, p), y)| {
                    div()
                        .absolute()
                        .left(px(plot.x(p.at_ms, width - RIGHT) - half))
                        .top(px(y - half))
                        .size(px(BADGE))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(background_base())
                        .border_1()
                        .border_color(s.color)
                        .when(muted(s), |d| d.opacity(0.3))
                        .child(provider_icon(s.kind.id(), 10.))
                })
                .collect::<Vec<_>>()
        });
        let card = self.trend_hover.zip(width).map(|(frac, width)| {
            let at = plot.time(frac);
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
            let mut values: Vec<_> = series
                .iter()
                .filter_map(|s| {
                    let line = PlotLine {
                        color: s.color,
                        cycles: s.cycles.clone(),
                        future: s.future.clone(),
                    };
                    Some((s, line.value(at, now)?))
                })
                .collect();
            values.sort_by(|a, b| b.1.total_cmp(&a.1));
            if values.is_empty() {
                rows.push(div().child(tr("No data")).into_any_element());
            }
            rows.extend(values.into_iter().map(|(s, used)| {
                let mark = div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(6.))
                    .child(stroke_mark(s.color, at > now))
                    .child(provider_icon(s.kind.id(), 12.));
                tooltip_row(
                    Some(mark.into_any_element()),
                    s.name.clone(),
                    format!("{:.0}%", display_value(used, show_remaining)),
                )
            }));
            let x = LEFT + frac * (width - RIGHT - LEFT);
            tooltip(x, TOP, width, rows)
        });
        div()
            .id("limits-trend-chart")
            .debug_selector(|| "limits-trend-chart".into())
            .role(Role::Image)
            .aria_label(tr("Usage by provider"))
            .relative()
            .w_full()
            .h(px(HEIGHT))
            .child(slot.layout_probe())
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| plot.paint(bounds, window, cx),
                )
                .size_full(),
            )
            .children(badges.into_iter().flatten())
            .children(card)
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let Some(bounds) = slot.get() else { return };
                let x = (event.position.x - bounds.origin.x).as_f32();
                let right = bounds.size.width.as_f32().max(160.) - RIGHT;
                let next = (LEFT..=right)
                    .contains(&x)
                    .then(|| (x - LEFT) / (right - LEFT));
                if next != this.trend_hover {
                    this.trend_hover = next;
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !hovered && this.trend_hover.take().is_some() {
                    cx.notify();
                }
            }))
            .into_any_element()
    }
}

/// Where the quota goes from its last reading: to the limit if it gets there,
/// where it stays, and to the reset.
fn future(
    w: &usage::Window,
    updated_at: i64,
    now: i64,
    samples: &[QuotaSample],
) -> Vec<BurndownPoint> {
    let Some(curve) = build_burndown(w, updated_at, now, samples) else {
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
        let points = future(&window(90.), now, now, &[]);
        assert_eq!(points.len(), 3);
        assert!(points[1].at_ms < now + hour);
        assert_eq!(points[2].at_ms, now + hour);
        assert_eq!(points[2].used_percent, 100.);
        assert_eq!(future(&window(100.), now, now, &[]).len(), 2);
    }

    #[test]
    fn marks_that_would_overlap_are_spread_inside_the_plot() {
        let placed = spread(&[BOTTOM, 50., BOTTOM - 1.], 20.);
        assert_eq!(placed, [BOTTOM, 50., BOTTOM - 20.]);
    }
}
