//! Burndown curve panel for an expanded Plan limits window row.
//! Renders observed same-cycle samples, even-pace reference line, projected
//! extrapolation segment, 100% exhaustion threshold, and lightweight hover
//! readouts using Natsu's GPUI canvas primitives.
use super::widgets::{critical_color, format_clock_time, risk_bar_color};
use crate::{popover::AnchorSlot, theme::*};
use gpui::{
    AnyElement, App, Bounds, FontWeight, Hsla, MouseMoveEvent, PathBuilder, Pixels, Point, Role,
    SharedString, TextRun, Window, canvas, div, fill, point, prelude::*, px, size,
};
use natsu_core::{
    i18n::{tr, tr_fmt},
    usage::{
        QuotaSampleKey,
        forecast::{BurndownCurve, ForecastSource, WindowForecast},
    },
};

const PAD_LEFT: f32 = 38.;
const PAD_RIGHT: f32 = 12.;
const PAD_TOP: f32 = 14.;
const PAD_BOTTOM: f32 = 22.;
const CHART_HEIGHT: f32 = 122.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Align {
    Start,
    Middle,
    End,
}

fn shape_line(text: &str, size: f32, color: Hsla, window: &mut Window) -> gpui::ShapedLine {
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

fn paint_text(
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
    let line = shape_line(text, size, color, window);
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

fn paint_dashed_line(
    from: Point<Pixels>,
    to: Point<Pixels>,
    dash: f32,
    gap: f32,
    width: f32,
    color: Hsla,
    window: &mut Window,
) {
    let dx = (to.x - from.x).as_f32();
    let dy = (to.y - from.y).as_f32();
    let len = (dx * dx + dy * dy).sqrt();
    if len <= 0.5 || dash <= 0. {
        return;
    }
    let ux = dx / len;
    let uy = dy / len;
    let mut builder = PathBuilder::stroke(px(width));
    let mut dist = 0.;
    let mut segments = 0usize;
    while dist < len {
        let end = (dist + dash).min(len);
        builder.move_to(point(from.x + px(ux * dist), from.y + px(uy * dist)));
        builder.line_to(point(from.x + px(ux * end), from.y + px(uy * end)));
        segments += 1;
        dist += dash + gap;
    }
    if segments > 0
        && let Ok(path) = builder.build()
    {
        window.paint_path(path, color);
    }
}

fn paint_dot(center: Point<Pixels>, radius: f32, color: Hsla, window: &mut Window) {
    window.paint_quad(
        fill(
            Bounds::new(
                center - point(px(radius), px(radius)),
                size(px(radius * 2.), px(radius * 2.)),
            ),
            color,
        )
        .corner_radii(px(radius)),
    );
}

fn display_value(used_percent: f64, show_remaining: bool) -> f64 {
    let clamped = used_percent.clamp(0.0, 100.0);
    if show_remaining {
        100.0 - clamped
    } else {
        clamped
    }
}

fn legend_item(label: &'static str, color: Hsla, dashed: bool) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(5.))
        .text_size(px(10.))
        .text_color(content(0.5))
        .child(if dashed {
            div()
                .flex()
                .items_center()
                .gap(px(2.))
                .child(div().w(px(5.)).h(px(1.5)).rounded_full().bg(color))
                .child(div().w(px(5.)).h(px(1.5)).rounded_full().bg(color))
        } else {
            div()
                .flex()
                .items_center()
                .child(div().w(px(12.)).h(px(2.)).rounded_full().bg(color))
        })
        .child(label)
        .into_any_element()
}

pub(super) fn source_badge(forecast: &WindowForecast) -> AnyElement {
    let (label, tinted) = match forecast.source {
        ForecastSource::EwmaRecent => (tr("Recent rate (EWMA)"), true),
        ForecastSource::CumulativeAverage => (tr("Cumulative avg estimate"), false),
    };
    div()
        .rounded_full()
        .bg(if tinted {
            crate::swarm::glacier(if is_light() { 0.12 } else { 0.16 })
        } else {
            content(0.06)
        })
        .px(px(6.))
        .py(px(1.))
        .text_size(px(10.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(if tinted {
            crate::swarm::glacier(if is_light() { 0.95 } else { 0.9 })
        } else {
            content(0.55)
        })
        .child(label)
        .into_any_element()
}

struct HoverReadout {
    x_px: f32,
    at_ms: i64,
    actual_used: Option<f64>,
    pace_used: f64,
    projected_used: Option<f64>,
}

fn compute_hover(curve: &BurndownCurve, frac: f32, width: f32) -> HoverReadout {
    let clamped = frac.clamp(0.0, 1.0);
    let span_ms = (curve.window_end_ms - curve.window_start_ms).max(1) as f64;
    let at_ms = curve.window_start_ms + (span_ms * clamped as f64).round() as i64;
    let pace_used = (clamped as f64 * 100.0).clamp(0.0, 100.0);

    // Nearest observed sample when hovering up to `now` (within 8% of window width).
    let actual_used = if at_ms <= curve.now_ms + (span_ms * 0.02) as i64 {
        let tolerance = (span_ms * 0.08).max(60_000.0) as i64;
        curve
            .actual
            .iter()
            .min_by_key(|p| p.at_ms.saturating_sub(at_ms).abs())
            .filter(|p| p.at_ms.saturating_sub(at_ms).abs() <= tolerance)
            .map(|p| p.used_percent)
    } else {
        None
    };

    let projected_used = if curve.projection.len() == 2 {
        let p0 = curve.projection[0];
        let p1 = curve.projection[1];
        if at_ms >= p0.at_ms && at_ms <= p1.at_ms && p1.at_ms > p0.at_ms {
            let t = (at_ms - p0.at_ms) as f64 / (p1.at_ms - p0.at_ms) as f64;
            Some((p0.used_percent + (p1.used_percent - p0.used_percent) * t).clamp(0.0, 100.0))
        } else if at_ms > p1.at_ms && curve.forecast.hits_limit_before_reset {
            Some(100.0)
        } else {
            None
        }
    } else {
        None
    };

    let plot_w = (width - PAD_LEFT - PAD_RIGHT).max(1.0);
    HoverReadout {
        x_px: PAD_LEFT + clamped * plot_w,
        at_ms,
        actual_used,
        pace_used,
        projected_used,
    }
}

fn tooltip_card(
    readout: &HoverReadout,
    width: f32,
    now_ms: i64,
    show_remaining: bool,
    accent: Hsla,
) -> AnyElement {
    let flip = readout.x_px > width / 2.0;
    let mut rows: Vec<AnyElement> = Vec::new();
    let fmt_pct = |used: f64| format!("{:.0}%", display_value(used, show_remaining));

    if let Some(actual) = readout.actual_used {
        rows.push(tooltip_row(accent, false, tr("Actual"), fmt_pct(actual)));
    }
    rows.push(tooltip_row(
        content(0.4),
        true,
        tr("Even pace"),
        fmt_pct(readout.pace_used),
    ));
    if let Some(proj) = readout.projected_used {
        rows.push(tooltip_row(accent, true, tr("Projected"), fmt_pct(proj)));
    }

    let time_label = {
        let clock = format_clock_time(readout.at_ms, now_ms);
        if clock.is_empty() {
            tr("Now").to_owned()
        } else {
            clock
        }
    };

    div()
        .absolute()
        .top(px(8.))
        .map(|d| {
            if flip {
                d.right(px((width - readout.x_px + 10.).max(8.)))
            } else {
                d.left(px((readout.x_px + 10.).max(8.)))
            }
        })
        .rounded_lg()
        .border_1()
        .border_color(content(0.1))
        .bg(background_base())
        .shadow_lg()
        .px_2p5()
        .py_1p5()
        .flex()
        .flex_col()
        .gap(px(2.))
        .text_size(px(10.))
        .child(
            div()
                .font_features(crate::right_panel::tabular())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(content(0.85))
                .child(time_label),
        )
        .children(rows)
        .into_any_element()
}

fn tooltip_row(color: Hsla, dashed: bool, label: &'static str, value: String) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .text_color(content(0.55))
                .child(
                    div()
                        .w(px(8.))
                        .h(px(2.))
                        .rounded_full()
                        .bg(color.opacity(if dashed { 0.7 } else { 1.0 })),
                )
                .child(label),
        )
        .child(
            div()
                .font_features(crate::right_panel::tabular())
                .font_weight(FontWeight::MEDIUM)
                .text_color(content(0.9))
                .child(value),
        )
        .into_any_element()
}

fn paint_curve(
    curve: &BurndownCurve,
    show_remaining: bool,
    hover_frac: Option<f32>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let origin = bounds.origin;
    let width = bounds.size.width.as_f32().max(180.);
    let plot_left = PAD_LEFT;
    let plot_right = width - PAD_RIGHT;
    let plot_top = PAD_TOP;
    let plot_bottom = CHART_HEIGHT - PAD_BOTTOM;
    let plot_w = (plot_right - plot_left).max(1.);
    let plot_h = (plot_bottom - plot_top).max(1.);
    let span = (curve.window_end_ms - curve.window_start_ms).max(1) as f64;

    let x_of = |ms: i64| {
        let t = ((ms - curve.window_start_ms) as f64 / span).clamp(0.0, 1.0) as f32;
        plot_left + t * plot_w
    };
    let y_of = |used_pct: f64| {
        let v = (display_value(used_pct, show_remaining) / 100.0).clamp(0.0, 1.0) as f32;
        plot_bottom - v * plot_h
    };
    let at = |x: f32, y: f32| origin + point(px(x), px(y));

    // Horizontal gridlines at 0%, 50%, 100%
    for pct in [0.0_f64, 50.0, 100.0] {
        let gy = y_of(pct);
        let is_limit = (pct - 100.0).abs() < 0.1;
        if is_limit {
            paint_dashed_line(
                at(plot_left, gy),
                at(plot_right, gy),
                4.,
                3.,
                1.,
                critical_color(0.45),
                window,
            );
        } else {
            window.paint_quad(fill(
                Bounds::new(at(plot_left, gy - 0.5), size(px(plot_w), px(1.))),
                content(if pct == 0.0 { 0.14 } else { 0.07 }),
            ));
        }
        let label = format!("{:.0}%", display_value(pct, show_remaining));
        paint_text(
            &label,
            at(plot_left - 6., gy),
            Align::End,
            9.5,
            if is_limit {
                critical_color(0.85)
            } else {
                content(0.42)
            },
            window,
            cx,
        );
    }

    // Even-pace reference diagonal
    paint_dashed_line(
        at(
            x_of(curve.reference[0].at_ms),
            y_of(curve.reference[0].used_percent),
        ),
        at(
            x_of(curve.reference[1].at_ms),
            y_of(curve.reference[1].used_percent),
        ),
        4.,
        4.,
        1.,
        content(0.24),
        window,
    );

    // Current time vertical marker
    let now_x = x_of(curve.now_ms);
    paint_dashed_line(
        at(now_x, plot_top),
        at(now_x, plot_bottom),
        3.,
        3.,
        1.,
        content(0.25),
        window,
    );
    if now_x - plot_left > 34. && plot_right - now_x > 34. {
        paint_text(
            tr("Now"),
            at(now_x, plot_bottom + 11.),
            Align::Middle,
            9.5,
            content(0.5),
            window,
            cx,
        );
    }

    // X-axis start and reset labels
    let start_label = format_clock_time(curve.window_start_ms, curve.now_ms);
    let end_label = format_clock_time(curve.window_end_ms, curve.now_ms);
    paint_text(
        &start_label,
        at(plot_left, plot_bottom + 11.),
        Align::Start,
        9.5,
        content(0.42),
        window,
        cx,
    );
    paint_text(
        &end_label,
        at(plot_right, plot_bottom + 11.),
        Align::End,
        9.5,
        content(0.42),
        window,
        cx,
    );

    let line_color = risk_bar_color(curve.forecast.risk);

    // Soft area fill underneath actual curve
    if curve.actual.len() >= 2 {
        let base_y = y_of(0.0);
        let mut area = PathBuilder::fill();
        let first = curve.actual[0];
        area.move_to(at(x_of(first.at_ms), base_y));
        for p in &curve.actual {
            area.line_to(at(x_of(p.at_ms), y_of(p.used_percent)));
        }
        let last = *curve.actual.last().unwrap();
        area.line_to(at(x_of(last.at_ms), base_y));
        area.close();
        if let Ok(path) = area.build() {
            window.paint_path(path, line_color.opacity(0.11));
        }
    }

    // Actual polyline
    if curve.actual.len() >= 2 {
        let mut line = PathBuilder::stroke(px(2.));
        for (i, p) in curve.actual.iter().enumerate() {
            let pt = at(x_of(p.at_ms), y_of(p.used_percent));
            if i == 0 {
                line.move_to(pt);
            } else {
                line.line_to(pt);
            }
        }
        if let Ok(path) = line.build() {
            window.paint_path(path, line_color);
        }
    }

    // Sample dots (suppressed if too dense)
    if curve.actual.len() <= 24 {
        for p in &curve.actual {
            paint_dot(
                at(x_of(p.at_ms), y_of(p.used_percent)),
                2.5,
                line_color,
                window,
            );
        }
    } else if let Some(last) = curve.actual.last() {
        paint_dot(
            at(x_of(last.at_ms), y_of(last.used_percent)),
            3.,
            line_color,
            window,
        );
    }

    // Projected dashed segment
    if curve.projection.len() == 2 {
        let p0 = curve.projection[0];
        let p1 = curve.projection[1];
        paint_dashed_line(
            at(x_of(p0.at_ms), y_of(p0.used_percent)),
            at(x_of(p1.at_ms), y_of(p1.used_percent)),
            5.,
            4.,
            1.5,
            line_color.opacity(0.85),
            window,
        );
        let end_color = if curve.forecast.hits_limit_before_reset {
            critical_color(1.)
        } else {
            line_color.opacity(0.85)
        };
        paint_dot(
            at(x_of(p1.at_ms), y_of(p1.used_percent)),
            3.,
            end_color,
            window,
        );
    }

    // Hover crosshair
    if let Some(frac) = hover_frac {
        let hx = plot_left + frac.clamp(0.0, 1.0) * plot_w;
        window.paint_quad(fill(
            Bounds::new(at(hx - 0.5, plot_top), size(px(1.), px(plot_h))),
            content(0.32),
        ));
    }
}

pub(super) fn burndown_panel(
    sample_key: QuotaSampleKey,
    forecast: &WindowForecast,
    curve: Option<BurndownCurve>,
    show_remaining: bool,
    hover_frac: Option<f32>,
    slot: AnchorSlot,
    on_hover_move: impl Fn(QuotaSampleKey, f32, &mut App) + Clone + 'static,
    on_hover_exit: impl Fn(QuotaSampleKey, &mut App) + Clone + 'static,
) -> AnyElement {
    let line_color = risk_bar_color(forecast.risk);
    let count_text = if forecast.sample_count > 0 {
        Some(tr_fmt(
            "{count} samples",
            &[("count", &forecast.sample_count)],
        ))
    } else {
        None
    };

    let header = div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(content(0.75))
                        .child(tr("Burndown curve")),
                )
                .when(forecast.baseline_ready, |d| d.child(source_badge(forecast)))
                .children(count_text.map(|text| {
                    div()
                        .font_features(crate::right_panel::tabular())
                        .text_size(px(10.))
                        .text_color(content(0.45))
                        .child(text)
                })),
        )
        .when(curve.as_ref().is_some_and(|c| c.has_history), |d| {
            d.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .child(legend_item(tr("Actual"), line_color, false))
                    .child(legend_item(tr("Even pace"), content(0.32), true))
                    .child(legend_item(tr("Projected"), line_color.opacity(0.85), true)),
            )
        });

    let body: AnyElement = match curve {
        None => {
            let msg = if forecast.reset_due {
                tr("Window reset passed — refresh for new quota.")
            } else {
                tr("Reset time unavailable; burndown chart and forecast are disabled.")
            };
            div()
                .rounded_md()
                .border_1()
                .border_color(content(0.05))
                .bg(content(0.015))
                .px_3()
                .py_3()
                .text_size(px(11.))
                .text_color(content(0.5))
                .child(msg)
                .into_any_element()
        }
        Some(curve) if !curve.has_history => div()
            .rounded_md()
            .border_1()
            .border_color(content(0.05))
            .bg(content(0.015))
            .px_3()
            .py_3()
            .text_size(px(11.))
            .text_color(content(0.5))
            .child(tr_fmt(
                "Collecting samples for the burndown curve ({count} recorded so far).",
                &[("count", &curve.actual.len())],
            ))
            .into_any_element(),
        Some(curve) => {
            let width = slot
                .get()
                .map(|b| b.size.width.as_f32())
                .unwrap_or(480.)
                .max(180.);
            let readout = hover_frac.map(|frac| {
                let info = compute_hover(&curve, frac, width);
                tooltip_card(&info, width, curve.now_ms, show_remaining, line_color)
            });
            let paint_curve_data = curve.clone();
            let slot_move = slot.clone();
            let key_move = sample_key.clone();
            let key_exit = sample_key.clone();
            let chart_selector = format!("limits-burndown-chart-{}", sample_key.window_id);
            let exit_move = on_hover_exit.clone();
            div()
                .id(SharedString::from(format!(
                    "limits-burndown-chart-{}-{}-{}",
                    sample_key.provider, sample_key.account_id, sample_key.window_id
                )))
                .debug_selector(move || chart_selector.clone())
                .relative()
                .w_full()
                .h(px(CHART_HEIGHT))
                .child(slot.layout_probe())
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, (), window, cx| {
                            paint_curve(
                                &paint_curve_data,
                                show_remaining,
                                hover_frac,
                                bounds,
                                window,
                                cx,
                            );
                        },
                    )
                    .size_full(),
                )
                .children(readout)
                .on_mouse_move(move |event: &MouseMoveEvent, _, cx| {
                    let Some(bounds) = slot_move.get() else {
                        return;
                    };
                    let width = bounds.size.width.as_f32().max(180.);
                    let plot_w = (width - PAD_LEFT - PAD_RIGHT).max(1.);
                    let local_x = (event.position.x - bounds.origin.x).as_f32();
                    if local_x < PAD_LEFT || local_x > width - PAD_RIGHT {
                        exit_move(key_move.clone(), cx);
                    } else {
                        let frac = ((local_x - PAD_LEFT) / plot_w).clamp(0.0, 1.0);
                        on_hover_move(key_move.clone(), frac, cx);
                    }
                })
                .on_hover(move |hovered: &bool, _, cx| {
                    if !hovered {
                        on_hover_exit(key_exit.clone(), cx);
                    }
                })
                .into_any_element()
        }
    };

    let panel_id = SharedString::from(format!(
        "limits-burndown-panel-{}-{}-{}",
        sample_key.provider, sample_key.account_id, sample_key.window_id
    ));
    let selector_id = format!("limits-burndown-panel-{}", sample_key.window_id);
    div()
        .id(panel_id)
        .debug_selector(move || selector_id.clone())
        .role(Role::Region)
        .aria_label(tr("Burndown curve"))
        .mt_2()
        .rounded_lg()
        .border_1()
        .border_color(content(0.05))
        .bg(content(0.02))
        .px_3()
        .py_2p5()
        .flex()
        .flex_col()
        .gap_2()
        .child(header)
        .child(body)
        .into_any_element()
}
