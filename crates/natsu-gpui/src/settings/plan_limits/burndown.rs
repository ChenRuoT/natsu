//! The picked window's burndown curve, in the place of the trend and as tall.
//! What was measured is a solid Glacier line; what is projected is a dashed
//! line in the risk's colour over a shaded stretch from now to the reset.
use super::{
    Meter, PlanLimits,
    plot::{
        ChartContent, ChartPlot, LEFT, RIGHT, attach_hover, dash, display_value, dot,
        measured_line, stretches, stroke_mark, time_axis, trace, unrecorded,
    },
    widgets::{
        critical_color, format_clock_time, rate_text, recorded_samples_in_cycle, risk_bar_color,
    },
};
use crate::{
    popover::AnchorSlot,
    settings::charts::{Align, measure, paint_text, paint_tick, tooltip, tooltip_row},
    swarm::Tip,
    theme::*,
};
use gpui::{
    AnyElement, App, Bounds, Context, Div, FontWeight, Hsla, PathBuilder, Pixels, Point, Role,
    Window, canvas, div, fill, point, prelude::*, px, size,
};
use natsu_core::{
    i18n::{tr, tr_fmt},
    usage::forecast::{self, BurndownCurve, BurndownPoint, ForecastSource, Pace, WindowForecast},
};
use std::sync::Arc;

/// Plot geometry below the shared left and right edges.
const TOP: f32 = 24.;
const BOTTOM: f32 = 126.;
const HEIGHT: f32 = 148.;
/// The figures under the curve. With them it is as tall as the trend, so the
/// table stays where it is when a window is picked.
const DETAILS: f32 = 42.;
/// The line over either chart.
pub(super) const HEADER: f32 = 34.;

fn measured() -> Hsla {
    crate::swarm::glacier(1.)
}

/// The figures under the pointer at `frac` of the window.
struct Readout {
    at_ms: i64,
    /// Usage at this time, or the nearest sample when it is close enough.
    actual: Option<BurndownPoint>,
    /// Between two samples too far apart to say.
    unrecorded: bool,
    pace_used: f64,
    projected_used: Option<f64>,
}

fn readout(curve: &BurndownCurve, frac: f32) -> Readout {
    let frac = f64::from(frac.clamp(0., 1.));
    let span = (curve.window_end_ms - curve.window_start_ms).max(1) as f64;
    let at_ms = curve.window_start_ms + (span * frac).round() as i64;
    let between = curve
        .actual
        .windows(2)
        .find(|pair| pair[0].at_ms <= at_ms && at_ms <= pair[1].at_ms);
    let gap = between.is_some_and(|pair| pair[0].unrecorded_until(&pair[1]));
    // Beside a gap only the sample under the pointer counts.
    let tolerance = (span * if gap { 0.01 } else { 0.08 }).max(60_000.) as i64;
    let nearest = || {
        curve
            .actual
            .iter()
            .min_by_key(|p| (p.at_ms - at_ms).abs())
            .filter(|p| {
                (p.at_ms - at_ms).abs() <= tolerance && at_ms <= curve.now_ms + (span * 0.02) as i64
            })
            .copied()
    };
    let actual = match between {
        // A level stretch keeps few samples, so read the line between them.
        Some([a, b]) if !gap => {
            let share = (at_ms - a.at_ms) as f64 / (b.at_ms - a.at_ms).max(1) as f64;
            Some(BurndownPoint {
                at_ms,
                used_percent: a.used_percent + (b.used_percent - a.used_percent) * share,
            })
        }
        _ => nearest(),
    };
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
        unrecorded: gap && actual.is_none(),
        actual,
        pace_used: frac * 100.,
        projected_used,
    }
}

fn format_quota_percent(used_percent: f64, show_remaining: bool) -> String {
    let shown = format!("{:.0}", display_value(used_percent, show_remaining));
    if show_remaining {
        tr_fmt("{percent}% left", &[("percent", &shown)])
    } else {
        tr_fmt("{percent}% used", &[("percent", &shown)])
    }
}

/// Pure data-driven summary for the plan limits burndown curve.
pub(crate) fn burndown_summary(data: &PlotData) -> String {
    let curve = &data.curve;
    let show_remaining = data.show_remaining;
    let mut parts = vec![tr("Burndown curve").to_owned()];

    let measured_used = curve
        .actual
        .last()
        .map(|p| p.used_percent)
        .unwrap_or(curve.forecast.used_percent);
    let measured = format_quota_percent(measured_used, show_remaining);
    parts.push(tr_fmt("Measured {value}", &[("value", &measured)]));

    if curve.forecast.hits_limit_before_reset {
        parts.push(tr("Projected to reach limit before reset").to_owned());
    } else if let Some(projected_end) = curve.forecast.projected_end_percent {
        let clamped = projected_end.clamp(0., 100.);
        let projected = format_quota_percent(clamped, show_remaining);
        parts.push(tr_fmt("Projected {value}", &[("value", &projected)]));
    } else if let Some(last_proj) = curve.projection.last() {
        let projected = format_quota_percent(last_proj.used_percent, show_remaining);
        parts.push(tr_fmt("Projected {value}", &[("value", &projected)]));
    }

    if let Some(pace) = curve.forecast.pace {
        let pace_label = match pace {
            Pace::Under => tr("Under pace"),
            Pace::On => tr("On pace"),
            Pace::Ahead => tr("Ahead"),
        };
        parts.push(pace_label.to_owned());
    }
    if let Some(elapsed) = curve.forecast.elapsed_share {
        let even = format_quota_percent((elapsed * 100.).clamp(0., 100.), show_remaining);
        parts.push(tr_fmt("Even pace {value}", &[("value", &even)]));
    }

    parts.join(". ")
}

#[derive(Clone, PartialEq)]
pub(super) struct PlotData {
    pub(super) curve: BurndownCurve,
    pub(super) show_remaining: bool,
    pub(super) projected: Hsla,
}

impl PlotData {
    fn paint(&self, hover: Option<f32>, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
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

        time_axis(
            origin,
            (curve.window_start_ms, curve.window_end_ms),
            right,
            BOTTOM,
            window,
            cx,
        );

        if let Some(frac) = hover {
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
        if let Some(sample) = hover.and_then(|frac| readout(curve, frac).actual) {
            dot(spot(&sample), 5., measured(), window);
        }
    }

    /// The samples as a smooth line over a light fill down to the axis, with no
    /// fill where nothing was recorded.
    fn paint_measured(
        &self,
        x: &impl Fn(i64) -> f32,
        y: &impl Fn(f64) -> f32,
        at: &impl Fn(f32, f32) -> Point<Pixels>,
        window: &mut Window,
    ) {
        let samples = &self.curve.actual;
        let place = |p: &BurndownPoint| (x(p.at_ms), y(p.used_percent));
        let origin = at(0., 0.);
        for stretch in stretches(samples).filter(|stretch| stretch.len() > 1) {
            let points: Vec<_> = stretch.iter().map(place).collect();
            let (first, last) = (points[0], points[points.len() - 1]);
            let mut area = PathBuilder::fill();
            area.move_to(at(first.0, BOTTOM));
            area.line_to(at(first.0, first.1));
            trace(&mut area, origin, &points);
            area.line_to(at(last.0, BOTTOM));
            area.close();
            if let Ok(area) = area.build() {
                window.paint_path(area, measured().opacity(0.12));
            }
        }
        measured_line(origin, samples, place, measured(), window);
        // Newest first; a sample that would touch the last mark is left to the line.
        let mut edge = f32::INFINITY;
        for p in samples.iter().rev().map(place) {
            if edge - p.0 >= 9. {
                dot(at(p.0, p.1), 3.5, measured(), window);
                edge = p.0;
            }
        }
    }
}

fn legend(projected: Option<Hsla>, gaps: bool) -> Div {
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
        .text_size(px(11.))
        .line_height(px(16.))
        .text_color(content(0.55))
        .child(entry(stroke_mark(measured(), false), tr("Measured")))
        .when(gaps, |d| {
            let mark = stroke_mark(unrecorded(measured()), false);
            d.child(entry(mark, tr("Not recorded")))
        })
        .children(projected.map(|color| entry(stroke_mark(color, true), tr("Projected"))))
        .child(entry(stroke_mark(content(0.3), true), tr("Even pace")))
        .child(entry(stroke_mark(critical_color(0.6), false), tr("Limit")))
}

/// The forecast behind the row's figures, which would crowd it.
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

/// Cached lightweight Burndown header/details metadata so hover repaints skip
/// `build_burndown_with_forecast` and `recorded_samples_in_cycle`.
#[derive(Clone)]
pub(super) struct CachedBurndown {
    has_curve: bool,
    has_history: bool,
    projected: Option<Hsla>,
    gaps: bool,
    recorded: Option<usize>,
}

impl PlanLimits {
    pub(super) fn prepare_burndown(
        &mut self,
        meter: &Meter,
        now: i64,
        cx: &mut Context<Self>,
    ) -> CachedBurndown {
        #[cfg(test)]
        {
            self.burndown_build_count += 1;
        }
        let (w, f) = (&meter.window, &meter.forecast);
        let samples = self.sample_slice(&meter.key);
        let curve = forecast::build_burndown_with_forecast(w, now, *f, &meter.cycle_samples);
        // Without a reset there is no cycle to count samples in.
        let recorded = w
            .resets_at
            .map(|_| recorded_samples_in_cycle(&meter.cycle_samples, samples));
        match curve {
            Some(curve) if curve.has_history => {
                let projected = risk_bar_color(f.risk).opacity(1.);
                let shown = (curve.projection.len() == 2).then_some(projected);
                let gaps = stretches(&curve.actual).count() > 1;
                let data = PlotData {
                    curve,
                    show_remaining: self.show_remaining,
                    projected,
                };
                self.chart.update(cx, |plot, cx| {
                    plot.set_content(ChartContent::Burndown(Arc::new(data)), cx);
                });
                CachedBurndown {
                    has_curve: true,
                    has_history: true,
                    projected: shown,
                    gaps,
                    recorded,
                }
            }
            other => {
                self.chart
                    .update(cx, |plot, cx| plot.set_content(ChartContent::Empty, cx));
                CachedBurndown {
                    has_curve: other.is_some(),
                    has_history: false,
                    projected: None,
                    gaps: false,
                    recorded,
                }
            }
        }
    }

    pub(super) fn render_burndown(
        &self,
        meter: &Meter,
        cached: &CachedBurndown,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (w, f) = (&meter.window, &meter.forecast);
        let details =
            div()
                .min_h(px(DETAILS))
                .pt_1()
                .pl(px(LEFT))
                .flex()
                .flex_wrap()
                .gap_x_6()
                .gap_y_2()
                .font_features(crate::right_panel::tabular())
                .line_height(px(16.))
                .children(details(f, w.minutes, cached.recorded).into_iter().map(
                    |(label, value)| {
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
                    },
                ));
        let (legend, body) = if cached.has_history {
            (
                Some(legend(cached.projected, cached.gaps)),
                self.chart.clone().into_any_element(),
            )
        } else {
            let reason = if cached.has_curve {
                tr(
                    "The curve appears after two samples in this window. Each refresh adds one when usage has changed.",
                )
            } else if f.reset_due {
                tr("Window reset passed — refresh for new quota.")
            } else {
                tr("Reset time unavailable; burndown chart and forecast are disabled.")
            };
            let note = div()
                .h(px(HEIGHT))
                .flex()
                .items_center()
                .justify_center()
                .px_4()
                .text_size(px(12.))
                .line_height(px(19.5))
                .text_color(content(0.45))
                .child(reason);
            (None, note.into_any_element())
        };
        let back = div()
            .id("limits-chart-back")
            .debug_selector(|| "limits-chart-back".into())
            .role(Role::Button)
            .aria_label(tr("Show every window"))
            .tip(tr("Show every window"))
            .size(px(20.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(content(0.1)))
            .child(icon("x", 12.).text_color(content(0.5)))
            .tab_index(0)
            .focus_visible(crate::theme::focus_ring)
            .on_click(cx.listener(|this, _, _, cx| this.select(None, cx)));
        div()
            .id("limits-burndown")
            .debug_selector(|| "limits-burndown".into())
            .role(Role::Region)
            .aria_label(tr("Burndown curve"))
            .min_w_0()
            .child(
                div()
                    .min_h(px(HEADER))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .child(provider_icon(meter.kind.id(), 14.))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(content(0.95))
                                    .child(format!("{} · {}", meter.name, meter.title)),
                            )
                            .child(back),
                    )
                    .children(legend),
            )
            .child(body)
            .child(details)
            .into_any_element()
    }
}

pub(super) fn render_plot(
    data: Arc<PlotData>,
    hover: Option<f32>,
    slot: &AnchorSlot,
    cx: &mut Context<ChartPlot>,
) -> AnyElement {
    let show_remaining = data.show_remaining;
    let projected = data.projected;
    let curve = &data.curve;
    let card = hover.map(|frac| {
        let width = slot.get().map_or(640., |b| b.size.width.as_f32()).max(160.);
        let at = readout(curve, frac);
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
        if at.unrecorded {
            rows.push(tooltip_row(
                Some(stroke_mark(unrecorded(measured()), false)),
                tr("Measured"),
                tr("Not recorded").to_owned(),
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
    let summary = burndown_summary(&data);
    let paint_data = Arc::clone(&data);
    let el = crate::visuals::a11y::accessible_canvas("limits-burndown-chart", summary, None)
        .debug_selector(|| "limits-burndown-chart".into())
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
        .children(card);
    attach_hover(el, slot.clone(), cx).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use natsu_core::usage::{QuotaSample, Window};

    #[test]
    fn a_gap_is_not_read_as_measured_and_a_level_stretch_is() {
        let hour = 60 * 60_000_i64;
        let reset = 200 * hour;
        let start = reset - 168 * hour;
        let sample = |hours: i64, used_percent| QuotaSample {
            recorded_at: start + hours * hour,
            used_percent,
            resets_at: Some(reset),
        };
        // Level for 40 hours, then closed for 30 while usage went on.
        let samples = [sample(10, 20.), sample(50, 20.), sample(80, 60.)];
        let window = Window {
            used_percent: 60.,
            minutes: 10_080,
            resets_at: Some(reset),
        };
        let now = start + 80 * hour;
        let curve = forecast::build_burndown(&window, now, now, &samples).unwrap();
        let at = |hours: f32| readout(&curve, hours / 168.);
        let used = |hours: f32| at(hours).actual.map(|p| p.used_percent);

        // The nearest sample is too far to stand for this time; the line is not.
        assert_eq!(used(30.), Some(20.));
        assert!(!at(30.).unrecorded);
        assert_eq!(used(65.), None);
        assert!(at(65.).unrecorded);
        // At its edge the sample itself is under the pointer.
        assert_eq!(used(79.), Some(60.));
        assert!(!at(79.).unrecorded);
        // After now there is nothing to have recorded.
        assert!(!at(120.).unrecorded);
    }

    #[test]
    fn burndown_summary_reflects_measured_projected_pace_and_display_mode() {
        let hour = 60 * 60_000_i64;
        let reset = 200 * hour;
        let start = reset - 100 * hour;
        let samples = [
            QuotaSample {
                recorded_at: start + 10 * hour,
                used_percent: 10.,
                resets_at: Some(reset),
            },
            QuotaSample {
                recorded_at: start + 50 * hour,
                used_percent: 60.,
                resets_at: Some(reset),
            },
        ];
        let window = Window {
            used_percent: 60.,
            minutes: 6_000,
            resets_at: Some(reset),
        };
        let now = start + 50 * hour;
        let curve = forecast::build_burndown(&window, now, now, &samples).unwrap();

        let used_mode = burndown_summary(&PlotData {
            curve: curve.clone(),
            show_remaining: false,
            projected: measured(),
        });
        assert!(used_mode.contains("Burndown curve"));
        assert!(used_mode.contains("Measured 60% used"));
        assert!(used_mode.contains("Ahead"));
        assert!(used_mode.contains("Even pace 50% used"));

        let remaining_mode = burndown_summary(&PlotData {
            curve,
            show_remaining: true,
            projected: measured(),
        });
        assert!(remaining_mode.contains("Measured 40% left"));
        assert!(remaining_mode.contains("Even pace 50% left"));
        assert_ne!(used_mode, remaining_mode);
    }
}
