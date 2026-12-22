//! The burndown curve under a selected window, drawn as Statistics' trend.
//! What was measured is a solid Glacier line; what is projected is a dashed
//! line in the risk's colour over a shaded stretch from now to the reset.
use super::{
    PlanLimits,
    widgets::{critical_color, format_clock_time, rate_text, risk_bar_color},
};
use crate::{
    settings::charts::{
        Align, limited_slope, measure, paint_text, paint_tick, tooltip, tooltip_row,
    },
    theme::*,
};
use chrono::{Duration, Local, NaiveDateTime, NaiveTime, TimeZone};
use gpui::{
    AnyElement, App, Bounds, Context, Div, FontWeight, Hsla, MouseMoveEvent, PathBuilder, Pixels,
    Point, Role, SharedString, Window, canvas, div, fill, point, prelude::*, px, size,
};
use natsu_core::{
    i18n::{locale, tr, tr_fmt},
    usage::{
        QuotaSampleKey,
        forecast::{BurndownCurve, BurndownPoint, ForecastSource, WindowForecast},
        statistics::Format,
    },
};

/// Plot geometry; the left edge and the axis match Statistics' trend.
const LEFT: f32 = 44.;
const RIGHT: f32 = 12.;
const TOP: f32 = 24.;
const BOTTOM: f32 = 168.;
const HEIGHT: f32 = 190.;

fn measured() -> Hsla {
    crate::swarm::glacier(1.)
}

fn dash(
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
fn dot(center: Point<Pixels>, radius: f32, color: Hsla, window: &mut Window) {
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

fn display_value(used_percent: f64, show_remaining: bool) -> f64 {
    let used = used_percent.clamp(0., 100.);
    if show_remaining { 100. - used } else { used }
}

/// Round local times between `start` and `end`, about `most` of them, with
/// whether they are whole days.
fn time_ticks(start: i64, end: i64, most: usize) -> (Vec<i64>, bool) {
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

fn local(at: i64) -> NaiveDateTime {
    Local
        .timestamp_millis_opt(at)
        .earliest()
        .map(|time| time.naive_local())
        .unwrap_or_default()
}

/// The figures under the pointer at `frac` of the window.
struct Readout {
    at_ms: i64,
    /// The nearest sample, when one is close enough to stand for this time.
    actual: Option<BurndownPoint>,
    pace_used: f64,
    projected_used: Option<f64>,
}

fn readout(curve: &BurndownCurve, frac: f32) -> Readout {
    let frac = f64::from(frac.clamp(0., 1.));
    let span = (curve.window_end_ms - curve.window_start_ms).max(1) as f64;
    let at_ms = curve.window_start_ms + (span * frac).round() as i64;
    let tolerance = (span * 0.08).max(60_000.) as i64;
    let actual = curve
        .actual
        .iter()
        .min_by_key(|p| (p.at_ms - at_ms).abs())
        .filter(|p| {
            (p.at_ms - at_ms).abs() <= tolerance && at_ms <= curve.now_ms + (span * 0.02) as i64
        })
        .copied();
    let projected_used = match curve.projection.as_slice() {
        [from, to] if at_ms >= from.at_ms && at_ms <= to.at_ms && to.at_ms > from.at_ms => {
            let t = (at_ms - from.at_ms) as f64 / (to.at_ms - from.at_ms) as f64;
            Some(from.used_percent + (to.used_percent - from.used_percent) * t)
        }
        [_, to] if at_ms > to.at_ms && curve.forecast.hits_limit_before_reset => Some(100.),
        _ => None,
    };
    Readout {
        at_ms,
        actual,
        pace_used: frac * 100.,
        projected_used,
    }
}

struct Plot {
    curve: BurndownCurve,
    show_remaining: bool,
    hover: Option<f32>,
    projected: Hsla,
}

impl Plot {
    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let curve = &self.curve;
        let origin = bounds.origin;
        let right = bounds.size.width.as_f32().max(160.) - RIGHT;
        let span = (curve.window_end_ms - curve.window_start_ms).max(1) as f64;
        let x = |ms: i64| {
            let share = ((ms - curve.window_start_ms) as f64 / span).clamp(0., 1.);
            LEFT + share as f32 * (right - LEFT)
        };
        let y = |used: f64| {
            BOTTOM - display_value(used, self.show_remaining) as f32 / 100. * (BOTTOM - TOP)
        };
        let at = |x: f32, y: f32| origin + point(px(x), px(y));
        let spot = |p: &BurndownPoint| at(x(p.at_ms), y(p.used_percent));
        let muted = content(0.45);
        let now_x = x(curve.now_ms);

        // Everything after now is a projection.
        window.paint_quad(fill(
            Bounds::new(at(now_x, TOP), size(px(right - now_x), px(BOTTOM - TOP))),
            content(0.035),
        ));
        for shown in [0., 50., 100.] {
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
        // Even use, corner to corner.
        dash(
            spot(&curve.reference[0]),
            spot(&curve.reference[1]),
            (2., 4.),
            1.,
            content(0.3),
            window,
        );
        // The limit is solid, so only the projection reads as a guess.
        window.paint_quad(fill(
            Bounds::new(at(LEFT, y(100.) - 0.5), size(px(right - LEFT), px(1.))),
            critical_color(0.6),
        ));

        // The reset closes the window; "now" splits it.
        window.paint_quad(fill(
            Bounds::new(
                at(right - 1., TOP - 6.),
                size(px(2.), px(BOTTOM - TOP + 6.)),
            ),
            content(0.45),
        ));
        window.paint_quad(fill(
            Bounds::new(
                at(now_x - 0.5, TOP - 6.),
                size(px(1.), px(BOTTOM - TOP + 6.)),
            ),
            content(0.3),
        ));
        let clock = format_clock_time(curve.window_end_ms, curve.now_ms);
        let reset = tr_fmt("Resets {time}", &[("time", &clock)]);
        let reset_left = right - measure(&reset, 10., window);
        paint_text(
            &reset,
            at(right, 9.),
            Align::End,
            10.,
            content(0.7),
            window,
            cx,
        );
        let now = tr("Now");
        let half = measure(now, 10., window) / 2.;
        if now_x + half + 8. < reset_left {
            paint_text(
                now,
                at(now_x.max(LEFT + half), 9.),
                Align::Middle,
                10.,
                content(0.7),
                window,
                cx,
            );
        }

        let format = Format::new(locale());
        let most = ((right - LEFT) / 64.) as usize;
        let (ticks, days) = time_ticks(curve.window_start_ms, curve.window_end_ms, most.min(8));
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
            let tick_x = x(ms);
            if tick_x - half < LEFT || tick_x + half > right {
                continue;
            }
            window.paint_quad(fill(
                Bounds::new(at(tick_x - 0.5, BOTTOM), size(px(1.), px(3.))),
                content(0.15),
            ));
            paint_text(
                &text,
                at(tick_x, HEIGHT - 9.),
                Align::Middle,
                10.,
                muted,
                window,
                cx,
            );
        }

        if let Some(frac) = self.hover {
            let hover_x = LEFT + frac.clamp(0., 1.) * (right - LEFT);
            window.paint_quad(fill(
                Bounds::new(at(hover_x - 0.5, TOP), size(px(1.), px(BOTTOM - TOP))),
                content(0.2),
            ));
        }

        self.paint_measured(&x, &y, &at, window);
        if let [from, to] = curve.projection.as_slice() {
            let (from, to) = (spot(from), spot(to));
            dash(from, to, (5., 4.), 2., self.projected, window);
            dot(to, 4., self.projected, window);
            if curve.forecast.hits_limit_before_reset
                && let Some(eta) = curve.forecast.eta_ms
            {
                let text = tr_fmt(
                    "Limit at {time}",
                    &[("time", &format_clock_time(eta, curve.now_ms))],
                );
                let eta_x = x(eta);
                let room = eta_x + 10. + measure(&text, 11., window) < right - 6.;
                paint_text(
                    &text,
                    at(
                        if room { eta_x + 10. } else { eta_x - 10. },
                        y(100.) + if self.show_remaining { -11. } else { 11. },
                    ),
                    if room { Align::Start } else { Align::End },
                    11.,
                    content(0.85),
                    window,
                    cx,
                );
            }
        }
        if let Some(sample) = self.hover.and_then(|frac| readout(curve, frac).actual) {
            dot(spot(&sample), 5., measured(), window);
        }
    }

    /// The samples as a smooth line over a light fill down to the axis.
    fn paint_measured(
        &self,
        x: &impl Fn(i64) -> f32,
        y: &impl Fn(f64) -> f32,
        at: &impl Fn(f32, f32) -> Point<Pixels>,
        window: &mut Window,
    ) {
        let points: Vec<(f32, f32)> = self
            .curve
            .actual
            .iter()
            .map(|p| (x(p.at_ms), y(p.used_percent)))
            .collect();
        let (Some(first), Some(last)) = (points.first(), points.last()) else {
            return;
        };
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
        let trace = |path: &mut PathBuilder| {
            for i in 1..points.len() {
                let (a, b) = (points[i - 1], points[i]);
                let third = (b.0 - a.0) / 3.;
                path.cubic_bezier_to(
                    at(b.0, b.1),
                    at(a.0 + third, a.1 + tangents[i - 1] * third),
                    at(b.0 - third, b.1 - tangents[i] * third),
                );
            }
        };
        if points.len() > 1 {
            let mut area = PathBuilder::fill();
            area.move_to(at(first.0, BOTTOM));
            area.line_to(at(first.0, first.1));
            trace(&mut area);
            area.line_to(at(last.0, BOTTOM));
            area.close();
            if let Ok(area) = area.build() {
                window.paint_path(area, measured().opacity(0.12));
            }
            let mut line = PathBuilder::stroke(px(2.));
            line.move_to(at(first.0, first.1));
            trace(&mut line);
            if let Ok(line) = line.build() {
                window.paint_path(line, measured());
            }
        }
        // Newest first; a sample that would touch the last mark is left to the line.
        let mut edge = f32::INFINITY;
        for p in points.iter().rev() {
            if edge - p.0 >= 9. {
                dot(at(p.0, p.1), 3.5, measured(), window);
                edge = p.0;
            }
        }
    }
}

/// A short stretch of a line, for the legend and the readout.
fn stroke_mark(color: Hsla, dashed: bool) -> AnyElement {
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

fn legend(projected: Option<Hsla>) -> Div {
    let entry = |mark: AnyElement, text: &'static str| {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(mark)
            .child(text)
    };
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x_4()
        .gap_y_1()
        .pb_1()
        .text_size(px(11.))
        .text_color(content(0.55))
        .child(entry(stroke_mark(measured(), false), tr("Measured")))
        .children(projected.map(|color| entry(stroke_mark(color, true), tr("Projected"))))
        .child(entry(stroke_mark(content(0.3), true), tr("Even pace")))
        .child(entry(stroke_mark(critical_color(0.6), false), tr("Limit")))
}

/// The forecast behind the row's figures, which no longer crowd it.
fn details(
    f: &WindowForecast,
    minutes: u64,
    recorded: Option<usize>,
) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    if f.baseline_ready && !f.reset_due {
        if let Some(rate) = f.burn_rate_per_hour {
            let flat = rate == 0. && f.source == ForecastSource::EwmaRecent;
            out.push((
                tr("Burn rate"),
                if flat {
                    tr("Flat").into()
                } else {
                    rate_text(rate, minutes)
                },
            ));
        }
        if let Some(percent) = f.projected_end_percent {
            let percent = format!("{percent:.0}");
            out.push((
                tr("Projected at reset"),
                tr_fmt("{percent}% used", &[("percent", &percent)]),
            ));
        }
        if let Some(gap) = f.pace_gap_pp {
            let gap = format!("{gap:+.0}");
            out.push((
                tr("Against even pace"),
                tr_fmt("{gap} pp", &[("gap", &gap)]),
            ));
        }
    }
    if let Some(daily) = f.daily_budget_percent {
        out.push((tr("Daily budget"), rate_text(daily / 24., minutes)));
    }
    if f.baseline_ready && !f.reset_due {
        out.push((
            tr("Based on"),
            match f.source {
                ForecastSource::EwmaRecent => tr("Recent rate (EWMA)"),
                ForecastSource::CumulativeAverage => tr("Average so far"),
            }
            .into(),
        ));
    }
    out.extend(recorded.map(|count| (tr("Samples"), count.to_string())));
    out
}

impl PlanLimits {
    pub(super) fn burndown_panel(
        &mut self,
        key: QuotaSampleKey,
        f: &WindowForecast,
        minutes: u64,
        curve: Option<BurndownCurve>,
        recorded: Option<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = format!("{}-{}-{}", key.provider, key.account_id, key.window_id);
        let selector = format!("limits-burndown-panel-{}", key.window_id);
        let details = div()
            .flex()
            .flex_wrap()
            .gap_x_6()
            .gap_y_2()
            .font_features(crate::right_panel::tabular())
            .line_height(px(16.))
            .children(
                details(f, minutes, recorded)
                    .into_iter()
                    .map(|(label, value)| {
                        div()
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(content(0.45))
                                    .child(label),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(content(0.85))
                                    .child(value),
                            )
                    }),
            );
        let body = match curve {
            Some(curve) if curve.has_history => {
                let projected = risk_bar_color(f.risk).opacity(1.);
                let shown = (curve.projection.len() == 2).then_some(projected);
                div()
                    .child(legend(shown))
                    .child(self.plot(key, &id, curve, projected, cx))
            }
            other => div()
                .pb_1()
                .max_w(px(672.))
                .text_size(px(12.))
                .line_height(px(19.5))
                .text_color(content(0.45))
                .child(if other.is_some() {
                    tr("The curve appears after two samples in this window. Each refresh adds one when usage has changed.")
                } else if f.reset_due {
                    tr("Window reset passed — refresh for new quota.")
                } else {
                    tr("Reset time unavailable; burndown chart and forecast are disabled.")
                }),
        };
        div()
            .id(SharedString::from(format!("limits-burndown-panel-{id}")))
            .debug_selector(move || selector.clone())
            .role(Role::Region)
            .aria_label(tr("Burndown curve"))
            .min_w_0()
            .pt_3()
            .pb_4()
            .map(|d| {
                if self.stacked() {
                    d.px_2()
                } else {
                    d.pl(px(32.)).pr_2()
                }
            })
            .child(body)
            .child(details.pt_2())
            .into_any_element()
    }

    fn plot(
        &mut self,
        key: QuotaSampleKey,
        id: &str,
        curve: BurndownCurve,
        projected: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let slot = self.chart_slots.entry(key.clone()).or_default().clone();
        let hover = self
            .hover
            .as_ref()
            .filter(|(k, _)| *k == key)
            .map(|(_, frac)| *frac);
        let show_remaining = self.show_remaining;
        let card = hover.map(|frac| {
            let width = slot.get().map_or(640., |b| b.size.width.as_f32()).max(160.);
            let at = readout(&curve, frac);
            let percent = |used: f64| format!("{:.0}%", display_value(used, show_remaining));
            let headline = at.actual.map(|p| p.used_percent).or(at.projected_used);
            let mut rows = vec![
                div()
                    .text_color(content(0.6))
                    .child(format_clock_time(at.at_ms, curve.now_ms))
                    .into_any_element(),
            ];
            rows.extend(headline.map(|used| {
                let shown = format!("{:.0}", display_value(used, show_remaining));
                div()
                    .mb_1()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if show_remaining {
                        tr_fmt("{percent}% left", &[("percent", &shown)])
                    } else {
                        tr_fmt("{percent}% used", &[("percent", &shown)])
                    })
                    .into_any_element()
            }));
            if let Some(sample) = at.actual {
                rows.push(tooltip_row(
                    Some(stroke_mark(measured(), false)),
                    tr("Measured"),
                    percent(sample.used_percent),
                ));
            }
            if let Some(used) = at.projected_used {
                rows.push(tooltip_row(
                    Some(stroke_mark(projected, true)),
                    tr("Projected"),
                    percent(used),
                ));
            }
            rows.push(tooltip_row(
                Some(stroke_mark(content(0.3), true)),
                tr("Even pace"),
                percent(at.pace_used),
            ));
            let x = LEFT + frac * (width - RIGHT - LEFT);
            tooltip(x, TOP, width, rows)
        });
        let plot = Plot {
            curve,
            show_remaining,
            hover,
            projected,
        };
        let selector = format!("limits-burndown-chart-{}", key.window_id);
        let left_key = key.clone();
        div()
            .id(SharedString::from(format!("limits-burndown-chart-{id}")))
            .debug_selector(move || selector.clone())
            .role(Role::Image)
            .aria_label(tr("Burndown curve"))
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
            .children(card)
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let Some(bounds) = slot.get() else { return };
                let x = (event.position.x - bounds.origin.x).as_f32();
                let right = bounds.size.width.as_f32().max(160.) - RIGHT;
                let next = (LEFT..=right)
                    .contains(&x)
                    .then(|| (key.clone(), (x - LEFT) / (right - LEFT)));
                if next != this.hover {
                    this.hover = next;
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if !hovered && this.hover.as_ref().is_some_and(|(k, _)| *k == left_key) {
                    this.hover = None;
                    cx.notify();
                }
            }))
            .into_any_element()
    }
}
