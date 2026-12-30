//! Charts drawn as dithered cells: bar, area, line, stat, gauge, donut,
//! heatmap and progress.
use super::{
    a11y::{accessible_canvas, accessible_hoverable},
    color,
    dither::{
        Align, CELL, Curve, Grid, Label, Motion, Scale, compact, crosshair, glow, glowing_line,
        inked, marker, pointer, readout, swatch,
    },
};
use crate::theme::content;
use gpui::{
    AnyElement, App, Bounds, FontWeight, Hsla, IntoElement, Pixels, SharedString, Window, canvas,
    div, point, prelude::*, px,
};
use natsu_core::{
    i18n::{tr, tr_fmt},
    visual::{ChartKind, Series, Slice, ThemeColor},
};

/// Axis type: the shared mono caption.
fn axis() -> Label {
    Label::mono(10., content(0.45))
}

fn fit_label(font: &Label, text: &str, room: f32, window: &mut Window) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    if text.is_empty() || font.measure(text, window) <= room {
        return text.to_owned();
    }
    if font.measure("…", window) > room {
        return String::new();
    }
    // Search grapheme boundaries, measuring the ellipsis together with the
    // prefix so kerning, font fallback and combining characters are respected.
    let ends = text
        .grapheme_indices(true)
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    let fit =
        ends.partition_point(|&end| font.measure(&format!("{}…", &text[..end]), window) <= room);

    format!("{}…", &text[..ends[fit.saturating_sub(1)]])
}

fn ring_width(inner: f32, offset: f32) -> f32 {
    // Chord at the edge of the text furthest from the centre, clear of ink.
    2. * ((inner - CELL).max(0.).powi(2) - (offset + 8.).powi(2))
        .max(0.)
        .sqrt()
}

fn faint(color: Hsla, alpha: f32) -> Hsla {
    let mut c = color;
    c.a = alpha;
    c
}

/// Bars and areas fade from their top edge toward the axis.
const BAR_LEVEL: f32 = 0.75;
const BAR_FLOOR: f32 = 0.125;
const BAR_FADE: f32 = 0.7;
const MAX_BAR: f32 = 36.;
const AREA_LEVEL: f32 = 0.625;
/// Area coverage by depth below the line, as a share of the plot height.
const AREA_BANDS: [(f32, f32); 5] = [
    (0.05, 1.),
    (0.13, 0.8),
    (0.25, 0.65),
    (0.4, 0.5),
    (0.6, 0.35),
];
const AREA_REST: f32 = 0.2;

/// A value for a readout: compact, to two decimals at most.
fn reading(value: f64) -> String {
    compact(value, 0.01)
}

fn format_gauge_value(value: f64, unit: Option<&str>) -> String {
    match unit {
        Some("%") => format!("{}%", compact(value, 1.)),
        Some(unit) => format!("{} {unit}", compact(value, 0.1)),
        None => compact(value, 0.1),
    }
}

/// Pure data-driven summary for cartesian `Bar`, `Line`, and `Area` charts.
pub(crate) fn chart_summary(kind: ChartKind, series: &[Series], labels: &[String]) -> String {
    const MAX_SERIES: usize = 4;
    let kind_name = match kind {
        ChartKind::Bar => tr("Bar chart"),
        ChartKind::Line => tr("Line chart"),
        ChartKind::Area => tr("Area chart"),
    };
    let has_values = series
        .iter()
        .any(|s| s.values.iter().any(|v| v.is_finite()));
    if series.is_empty() || !has_values {
        return format!("{kind_name}. {}", tr("No data"));
    }
    let mut parts = vec![tr_fmt(
        "{kind}, {count} series",
        &[("kind", &kind_name), ("count", &series.len())],
    )];
    let non_empty_labels: Vec<&str> = labels
        .iter()
        .map(String::as_str)
        .filter(|l| !l.trim().is_empty())
        .collect();
    if let (Some(first), Some(last)) = (non_empty_labels.first(), non_empty_labels.last()) {
        if first == last {
            parts.push((*first).to_owned());
        } else {
            parts.push(tr_fmt(
                "from {start} to {end}",
                &[("start", first), ("end", last)],
            ));
        }
    }
    for s in series.iter().take(MAX_SERIES) {
        let finite: Vec<f64> = s.values.iter().copied().filter(|v| v.is_finite()).collect();
        if finite.is_empty() {
            continue;
        }
        let name = if s.label.trim().is_empty() {
            tr("Value")
        } else {
            s.label.as_str()
        };
        if finite.len() == 1 {
            parts.push(tr_fmt(
                "{label}: {value}",
                &[("label", &name), ("value", &reading(finite[0]))],
            ));
        } else {
            let first = finite[0];
            let last = *finite.last().unwrap();
            let min = finite.iter().copied().fold(f64::INFINITY, f64::min);
            let max = finite.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            parts.push(tr_fmt(
                "{label}: {first} to {last}, min {min}, max {max}",
                &[
                    ("label", &name),
                    ("first", &reading(first)),
                    ("last", &reading(last)),
                    ("min", &reading(min)),
                    ("max", &reading(max)),
                ],
            ));
        }
    }
    if series.len() > MAX_SERIES {
        parts.push(tr_fmt(
            "+{count} more",
            &[("count", &(series.len() - MAX_SERIES))],
        ));
    }
    parts.join(". ")
}

/// Pure data-driven summary for a sparkline trend. Uses final data values,
/// never animation interpolation frames.
pub(crate) fn trend_summary(values: &[f64]) -> String {
    let finite: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if finite.is_empty() {
        return format!("{}. {}", tr("Trend"), tr("No data"));
    }
    if finite.len() == 1 {
        return tr_fmt(
            "{label}: {value}",
            &[("label", &tr("Trend")), ("value", &reading(finite[0]))],
        );
    }
    let first = finite[0];
    let last = *finite.last().unwrap();
    let min = finite.iter().copied().fold(f64::INFINITY, f64::min);
    let max = finite.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let direction = if (last - first).abs() <= 1e-9 {
        tr("flat")
    } else if last > first {
        tr("rising")
    } else {
        tr("falling")
    };
    tr_fmt(
        "Trend, {count} points, {direction}, {first} to {last}, min {min}, max {max}",
        &[
            ("count", &finite.len()),
            ("direction", &direction),
            ("first", &reading(first)),
            ("last", &reading(last)),
            ("min", &reading(min)),
            ("max", &reading(max)),
        ],
    )
}

/// Pure data-driven summary for a radial gauge. Uses the target `value` rather
/// than the animated needle reading so AccessKit stays stable during entrance.
pub(crate) fn gauge_summary(
    label: &str,
    value: f64,
    min: f64,
    max: f64,
    unit: Option<&str>,
) -> String {
    let reading_text = format_gauge_value(value, unit);
    let min_text = compact(min, 1.);
    let max_text = compact(max, 1.);
    let trimmed = label.trim();
    if trimmed.is_empty() {
        tr_fmt(
            "Gauge: {value}, range {min} to {max}",
            &[
                ("value", &reading_text),
                ("min", &min_text),
                ("max", &max_text),
            ],
        )
    } else {
        tr_fmt(
            "{label}: {value}, range {min} to {max}",
            &[
                ("label", &trimmed),
                ("value", &reading_text),
                ("min", &min_text),
                ("max", &max_text),
            ],
        )
    }
}

/// Pure data-driven summary for a donut chart ring. Summarizes the center
/// reading, slice count, and top shares so it complements the adjacent legend
/// without verbatim repetition.
pub(crate) fn donut_summary(slices: &[Slice], label: Option<&str>, total_reading: &str) -> String {
    const MAX_SLICES: usize = 3;
    let total: f64 = slices
        .iter()
        .map(|s| {
            if s.value.is_finite() {
                s.value.max(0.)
            } else {
                0.
            }
        })
        .sum();
    let header = match label.map(str::trim).filter(|l| !l.is_empty()) {
        Some(name) => tr_fmt(
            "{label}: {value}",
            &[("label", &name), ("value", &total_reading)],
        ),
        None => tr_fmt(
            "{label}: {value}",
            &[("label", &tr("Donut chart")), ("value", &total_reading)],
        ),
    };
    if slices.is_empty() || total <= 0. {
        return format!("{header}. {}", tr("No data"));
    }
    let mut ranked: Vec<&Slice> = slices
        .iter()
        .filter(|s| s.value.is_finite() && s.value > 0.)
        .collect();
    ranked.sort_by(|a, b| b.value.total_cmp(&a.value));
    let mut parts = vec![
        header,
        tr_fmt("{count} slices", &[("count", &ranked.len())]),
    ];
    let mut top: Vec<String> = ranked
        .iter()
        .take(MAX_SLICES)
        .map(|s| {
            let share = format!("{:.0}", s.value / total * 100.);
            tr_fmt(
                "{label} {share}%",
                &[("label", &s.label.as_str()), ("share", &share)],
            )
        })
        .collect();
    if ranked.len() > MAX_SLICES {
        top.push(tr_fmt(
            "+{count} more",
            &[("count", &(ranked.len() - MAX_SLICES))],
        ));
    }
    parts.push(top.join(", "));
    parts.join(". ")
}

/// Pure data-driven summary for a heatmap grid, including dimensions, label
/// spans, active cell count, peak coordinate, and intensity encoding (WCAG F13).
pub(crate) fn heatmap_summary(values: &[Vec<f64>], rows: &[String], columns: &[String]) -> String {
    let row_count = values.len();
    let col_count = values.iter().map(Vec::len).max().unwrap_or(0);
    if row_count == 0 || col_count == 0 {
        return format!("{}. {}", tr("Heatmap"), tr("No data"));
    }
    let mut parts = vec![tr_fmt(
        "{rows} by {cols} heatmap",
        &[("rows", &row_count), ("cols", &col_count)],
    )];
    let row_names: Vec<&str> = rows
        .iter()
        .map(String::as_str)
        .filter(|s| !s.trim().is_empty())
        .collect();
    if let (Some(first), Some(last)) = (row_names.first(), row_names.last())
        && first != last
    {
        parts.push(tr_fmt(
            "rows {start} to {end}",
            &[("start", first), ("end", last)],
        ));
    }
    let col_names: Vec<&str> = columns
        .iter()
        .map(String::as_str)
        .filter(|s| !s.trim().is_empty())
        .collect();
    if let (Some(first), Some(last)) = (col_names.first(), col_names.last())
        && first != last
    {
        parts.push(tr_fmt(
            "columns {start} to {end}",
            &[("start", first), ("end", last)],
        ));
    }
    let mut active = 0usize;
    let mut peak: Option<(usize, usize, f64)> = None;
    for (r, row) in values.iter().enumerate() {
        for (c, &v) in row.iter().enumerate() {
            if v.is_finite() && v > 0. {
                active += 1;
                if peak.is_none_or(|(_, _, best)| v > best) {
                    peak = Some((r, c, v));
                }
            }
        }
    }
    if let Some((r, c, v)) = peak {
        let row_label = rows
            .get(r)
            .filter(|s| !s.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| format!("#{}", r + 1));
        let col_label = columns
            .get(c)
            .filter(|s| !s.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| format!("#{}", c + 1));
        let coord = format!("{row_label} · {col_label}");
        parts.push(tr_fmt(
            "{active} active cells, peak {value} at {coord}",
            &[
                ("active", &active),
                ("value", &reading(v)),
                ("coord", &coord),
            ],
        ));
        parts.push(tr("Darker cells indicate higher values").to_owned());
    } else {
        parts.push(tr("No data").to_owned());
    }
    parts.join(". ")
}

/// Clips a curve's points to those left of `x`, ending exactly there.
fn drawn_to(points: &[[f32; 2]], curve: &Curve, x: f32) -> Vec<[f32; 2]> {
    let mut out: Vec<[f32; 2]> = points.iter().copied().filter(|p| p[0] <= x).collect();
    if x > curve.first_x() && x < curve.last_x() {
        out.push([x, curve.at(x)]);
    }
    out
}

pub(super) fn chart(
    kind: ChartKind,
    series: Vec<Series>,
    labels: Vec<String>,
    height: f32,
    motion: Motion,
    id: SharedString,
) -> AnyElement {
    let summary = chart_summary(kind, &series, &labels);
    let legend = (series.len() > 1).then(|| {
        div()
            .flex()
            .flex_wrap()
            .gap_x_4()
            .gap_y_1()
            .children(series.iter().map(|s| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(11.))
                    .font_family(crate::fonts::mono())
                    .text_color(content(0.6))
                    .child(swatch(color(&s.color)))
                    .child(s.label.clone())
            }))
    });
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            accessible_hoverable(id, summary, None)
                .w_full()
                .h(px(height))
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, cx| {
                            window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                                cartesian(kind, &series, &labels, bounds, motion, window, cx)
                            })
                        },
                    )
                    .size_full(),
                ),
        )
        .children(legend)
        .into_any_element()
}

fn cartesian(
    kind: ChartKind,
    series: &[Series],
    labels: &[String],
    bounds: Bounds<Pixels>,
    motion: Motion,
    window: &mut Window,
    cx: &mut App,
) {
    let bars = matches!(kind, ChartKind::Bar);
    let count = series
        .iter()
        .map(|s| s.values.len())
        .max()
        .unwrap_or(0)
        .max(labels.len());
    if count == 0 {
        return;
    }
    let values = series.iter().flat_map(|s| s.values.iter().copied());
    let scale = Scale::nice(values, !matches!(kind, ChartKind::Line));
    let ticks = scale.ticks();
    let tick_labels: Vec<String> = ticks.iter().map(|t| scale.label(*t)).collect();
    let longest = tick_labels.iter().map(|l| l.len()).max().unwrap_or(1) as f32;
    let width = bounds.size.width.as_f32();
    let height = bounds.size.height.as_f32();
    let left = (longest * 6.1).ceil() + 10.;
    // Room above the plot for the highlighted bar's value.
    let top = if bars { 16. } else { 8. };
    let right = width - if bars { 0. } else { 6. };
    let grid = Grid::new(
        bounds.origin + point(px(left), px(top)),
        right - left,
        height - top - 22.,
    );
    let plot_w = grid.cols as f32 * CELL;
    let plot_h = grid.rows as f32 * CELL;
    let origin = grid.origin;
    let y_of = |v: f64| scale.depth(v) * plot_h;
    let band = plot_w / count as f32;
    let x_of = |i: usize| {
        if bars {
            band * (i as f32 + 0.5)
        } else if count <= 1 {
            plot_w / 2.
        } else {
            i as f32 * plot_w / (count - 1) as f32
        }
    };

    // Grid lines and ticks.
    for (tick, label) in ticks.iter().zip(&tick_labels) {
        let y = y_of(*tick).round();
        window.paint_quad(gpui::fill(
            Bounds::new(
                origin + point(px(0.), px(y)),
                gpui::size(px(plot_w), px(1.)),
            ),
            content(0.07),
        ));
        axis().paint(
            label,
            origin + point(px(-10.), px(y)),
            Align::Right,
            window,
            cx,
        );
    }
    // Show short ticks more densely, without dropping more long names
    // than the previous 72 px spacing did.
    let spacing = labels
        .iter()
        .map(|label| axis().measure(label, window) + 4.)
        .fold(4., f32::max)
        .min(72.);
    let stride = (count as f32 / (plot_w / spacing).floor().max(1.))
        .ceil()
        .max(1.) as usize;
    for (i, label) in labels.iter().enumerate().step_by(stride) {
        let align = if bars || count == 1 {
            Align::Center
        } else if i == 0 {
            Align::Left
        } else if i + 1 == count {
            Align::Right
        } else {
            Align::Center
        };
        // Keep labels inside the midpoints between visible neighbours.
        let x = x_of(i);
        let left = if i >= stride {
            (x_of(i - stride) + x) / 2.
        } else {
            0.
        };
        let right = if i + stride < labels.len() {
            (x_of(i + stride) + x) / 2.
        } else {
            plot_w
        };
        let room = match align {
            Align::Left => right - x,
            Align::Right => x - left,
            Align::Center => 2. * (x - left).min(right - x),
        };
        let label = fit_label(&axis(), label, room - 4., window);
        axis().paint(
            &label,
            origin + point(px(x_of(i)), px(plot_h + 13.)),
            align,
            window,
            cx,
        );
    }

    let hover = pointer(bounds, window)
        .map(|(x, y)| (x - (origin.x - bounds.origin.x).as_f32(), y))
        .filter(|(x, _)| (0. ..=plot_w).contains(x));
    let title = |i: usize| {
        labels
            .get(i)
            .cloned()
            .unwrap_or_else(|| format!("#{}", i + 1))
    };
    let rows = |i: usize| -> Vec<(Hsla, String, String)> {
        series
            .iter()
            .filter_map(|s| {
                let v = s.values.get(i)?;
                Some((color(&s.color), s.label.clone(), reading(*v)))
            })
            .collect()
    };
    if bars {
        let hovered = hover.map(|(x, _)| ((x / band) as usize).min(count - 1));
        if let Some(i) = hovered {
            // A soft column behind the hovered category.
            window.paint_quad(gpui::fill(
                Bounds::new(
                    origin + point(px(band * i as f32), px(0.)),
                    gpui::size(px(band), px(plot_h)),
                ),
                content(0.04),
            ));
        }
        bar_marks(
            series, count, &scale, &grid, band, hovered, motion, window, cx,
        );
        if let Some(i) = hovered {
            let peak = series
                .iter()
                .filter_map(|s| s.values.get(i))
                .copied()
                .fold(f64::MIN, f64::max);
            readout(
                &title(i),
                &rows(i),
                origin
                    + point(
                        px(band * (i as f32 + 0.5)),
                        px(y_of(peak).min(plot_h - 20.)),
                    ),
                bounds,
                window,
                cx,
            );
        }
        return;
    }
    let points: Vec<Vec<[f32; 2]>> = series
        .iter()
        .map(|s| {
            s.values
                .iter()
                .enumerate()
                .map(|(i, v)| [x_of(i), y_of(*v)])
                .collect()
        })
        .collect();
    let curves: Vec<Curve> = points.iter().map(|p| Curve::new(p)).collect();
    // Lines draw in from the left; areas fill in behind them.
    let reach = motion.at(0., 900., window, cx) * plot_w;
    if matches!(kind, ChartKind::Area) {
        let baseline = y_of(scale.min.max(0.));
        let colors: Vec<Hsla> = series.iter().map(|s| color(&s.color)).collect();
        // A wash of each colour under its area stands in for bloom.
        for (curve, color) in curves.iter().zip(&colors) {
            let mut area: Vec<[f32; 2]> = curve
                .samples(4.)
                .into_iter()
                .filter(|p| p[0] <= reach)
                .collect();
            if let (Some(first), Some(last)) = (area.first().copied(), area.last().copied()) {
                area.push([last[0], baseline]);
                area.push([first[0], baseline]);
                let wash = faint(*color, if super::dither::light() { 0.04 } else { 0.07 });
                super::paint_path(&area, origin, 1., 0., true, wash, window);
            }
        }
        grid.paint(window, |col, row| {
            let (x, y) = Grid::center(col, row);
            if y > baseline || x > reach {
                return None;
            }
            // Later series sit in front, as stacked paper would.
            let (index, curve) = curves
                .iter()
                .enumerate()
                .rev()
                .find(|(_, c)| x >= c.first_x() && x <= c.last_x() && y >= c.at(x))?;
            let depth = (y - curve.at(x)) / plot_h.max(1.);
            let lead = (2. * CELL / plot_h.max(1.)).max(AREA_BANDS[0].0);
            let share = if depth < lead {
                1.
            } else {
                AREA_BANDS
                    .iter()
                    .find(|(d, _)| depth < *d)
                    .map_or(AREA_REST, |(_, s)| *s)
            };
            let tone = (AREA_LEVEL * share * 16.).round() / 16.;
            inked(col, row, tone).then_some(colors[index])
        });
    }
    let hovered = hover.map(|(x, _)| {
        if count <= 1 {
            0
        } else {
            ((x / plot_w) * (count - 1) as f32).round() as usize
        }
    });
    if let Some(i) = hovered {
        crosshair(origin, x_of(i), plot_h, window);
    }
    for (curve, (s, points)) in curves.iter().zip(series.iter().zip(&points)) {
        let c = color(&s.color);
        let samples = drawn_to(&curve.samples(2.), curve, reach);
        glowing_line(&samples, origin, 2., c, window);
        // The end marker rides the head of the line as it draws in.
        let head = if reach >= curve.last_x() {
            points.last().copied()
        } else {
            samples.last().copied()
        };
        if hovered.is_none()
            && let Some(head) = head
        {
            marker(
                window,
                origin + point(px(head[0]), px(head[1])),
                2. * CELL,
                c,
            );
        }
        if let Some(p) = hovered.and_then(|i| points.get(i)) {
            marker(window, origin + point(px(p[0]), px(p[1])), 2. * CELL, c);
        }
    }
    if let Some(i) = hovered {
        let top = points
            .iter()
            .filter_map(|p| p.get(i))
            .map(|p| p[1])
            .fold(plot_h, f32::min);
        readout(
            &title(i),
            &rows(i),
            origin + point(px(x_of(i)), px(top)),
            bounds,
            window,
            cx,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn bar_marks(
    series: &[Series],
    count: usize,
    scale: &Scale,
    grid: &Grid,
    band: f32,
    hovered: Option<usize>,
    motion: Motion,
    window: &mut Window,
    cx: &mut App,
) {
    let plot_h = grid.rows as f32 * CELL;
    let n = series.len().max(1);
    let width_px = ((band * 0.7 - CELL * (n - 1) as f32) / n as f32).min(MAX_BAR);
    let wide = (width_px / CELL).round().max(1.) as i32;
    let group = wide * n as i32 + (n as i32 - 1);
    let row_of = |v: f64| ((scale.depth(v) * plot_h) / CELL).round() as i32;
    let zero = row_of(scale.min.max(0.).min(scale.max));
    let last = count - 1;
    let fade = (grid.rows as f32 * BAR_FADE).max(1.);
    // Each column's bar, if any: (top row, bottom row, series, category).
    let mut columns: Vec<Option<(i32, i32, usize, usize)>> = vec![None; grid.cols.max(0) as usize];
    let mut last_top = None;
    let mut settled = true;
    for i in 0..count {
        // Each group rises from the axis, a beat after the one before.
        let rise = motion.at((i as f32 * 30.).min(360.), 700., window, cx);
        settled &= rise >= 1.;
        let start = ((band * (i as f32 + 0.5)) / CELL - group as f32 / 2.).round() as i32;
        for (j, s) in series.iter().enumerate() {
            let Some(value) = s.values.get(i) else {
                continue;
            };
            let end = zero + ((row_of(*value) - zero) as f32 * rise).round() as i32;
            let (top, bottom) = (end.min(zero), end.max(zero));
            let first = start + j as i32 * (wide + 1);
            for col in first..first + wide {
                if let Some(slot) = columns.get_mut(col as usize) {
                    *slot = Some((top, bottom, j, i));
                }
            }
            if i == last {
                last_top = Some(top);
            }
        }
    }
    let colors: Vec<Hsla> = series.iter().map(|s| color(&s.color)).collect();
    grid.paint(window, |col, row| {
        let (top, bottom, j, i) = columns.get(col as usize).copied().flatten()?;
        if row < top || row >= bottom {
            return None;
        }
        let depth = (row - top) as f32;
        let mut tone = BAR_LEVEL - (BAR_LEVEL - BAR_FLOOR) * (depth / fade).min(1.);
        // The hovered group lights up: a denser dither, never solid.
        if hovered == Some(i) {
            tone = 0.5 + tone * 0.5;
        }
        (row == top || inked(col, row, tone)).then_some(colors[j])
    });
    // With one series, the latest value is written over its bar once it has
    // risen. A group's value would be ambiguous.
    if let ([s], Some(top)) = (series, last_top)
        && settled
        && hovered.is_none()
        && let Some(value) = s.values.get(last)
    {
        Label::mono(10., content(0.9)).paint(
            &compact(*value, scale.step / 10.),
            grid.origin + point(px(band * (last as f32 + 0.5)), px(top as f32 * CELL - 9.)),
            Align::Center,
            window,
            cx,
        );
    }
}

/// The sparkline under a stat: a line over bands that step lighter downward.
pub(super) fn trend(values: Vec<f64>, tint: Hsla, motion: Motion, id: SharedString) -> AnyElement {
    const HEIGHT: f32 = 56.;
    const LEVELS: [f32; 4] = [10. / 16., 6. / 16., 3. / 16., 1. / 16.];
    const DEPTH: f32 = 7.;
    let summary = trend_summary(&values);
    accessible_canvas(id, summary, None)
        .w_full()
        .h(px(HEIGHT))
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, cx| {
                    if values.len() < 2 {
                        return;
                    }
                    let grid = Grid::new(bounds.origin, bounds.size.width.as_f32(), HEIGHT);
                    let width = grid.cols as f32 * CELL;
                    let height = grid.rows as f32 * CELL;
                    let low = values.iter().copied().fold(f64::MAX, f64::min);
                    let high = values.iter().copied().fold(f64::MIN, f64::max);
                    let range = if high > low { high - low } else { 1. };
                    let (top, floor) = (6., height * 0.3);
                    let points: Vec<[f32; 2]> = values
                        .iter()
                        .enumerate()
                        .map(|(i, v)| {
                            [
                                i as f32 / (values.len() - 1) as f32 * width,
                                top + (1. - ((v - low) / range) as f32) * (height - top - floor),
                            ]
                        })
                        .collect();
                    let curve = Curve::new(&points);
                    let reach = motion.at(150., 900., window, cx) * width;
                    grid.paint(window, |col, row| {
                        let (x, y) = Grid::center(col, row);
                        let depth = y - curve.at(x);
                        if depth < 0. || x > reach {
                            return None;
                        }
                        let tone = LEVELS[((depth / DEPTH) as usize).min(LEVELS.len() - 1)];
                        inked(col, row, tone).then_some(tint)
                    });
                    let samples = drawn_to(&curve.samples(2.), &curve, reach);
                    glowing_line(&samples, grid.origin, 1.5, tint, window);
                    if let Some(end) = samples.last() {
                        marker(
                            window,
                            grid.origin + point(px(end[0].min(width - CELL)), px(end[1])),
                            2. * CELL,
                            tint,
                        );
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// A signed change drawn with an arrow in the good or bad colour.
pub(super) fn delta(text: &str, lower_is_better: bool) -> AnyElement {
    let down = text.starts_with('-') || text.starts_with('−');
    let tone = color(if down != lower_is_better {
        &ThemeColor::Negative
    } else {
        &ThemeColor::Positive
    });
    div()
        .flex()
        .items_center()
        .gap_1()
        .flex_shrink_0()
        .text_size(px(12.))
        .font_family(crate::fonts::mono())
        .text_color(tone)
        .child(if down { "▼" } else { "▲" })
        .child(text.to_owned())
        .into_any_element()
}

/// Splits a leading signed change off a stat's detail: "+12.4% vs last
/// month" becomes ("+12.4%", "vs last month").
pub(super) fn split_delta(detail: &str) -> Option<(&str, &str)> {
    let mut chars = detail.chars();
    let sign = chars.next()?;
    if !matches!(sign, '+' | '-' | '−') || !chars.next()?.is_ascii_digit() {
        return None;
    }
    let (delta, rest) = detail.split_once(' ').unwrap_or((detail, ""));
    Some((delta, rest.trim()))
}

/// A radial dial of dithered blocks.
#[allow(clippy::too_many_arguments)]
pub(super) fn gauge(
    label: String,
    value: f64,
    min: f64,
    max: f64,
    unit: Option<String>,
    token: ThemeColor,
    motion: Motion,
    id: SharedString,
) -> AnyElement {
    const SEGMENTS: usize = 36;
    const SPAN: f32 = 270.;
    const START: f32 = -135.;
    let summary = gauge_summary(&label, value, min, max, unit.as_deref());
    let ratio = ((value - min) / (max - min)).clamp(0., 1.) as f32;
    let format = move |value: f64| format_gauge_value(value, unit.as_deref());
    let size = 220f32;
    let outer = size / 2. - 1. - CELL;
    let height = size / 2. + (outer + CELL) * std::f32::consts::FRAC_1_SQRT_2 + 18.;
    accessible_canvas(id, summary, None)
        .w_full()
        .h(px(height))
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, cx| {
                    let tint = color(&token);
                    let size = size.min(bounds.size.width.as_f32());
                    let left = ((bounds.size.width.as_f32() - size) / 2.).round();
                    let grid = Grid::new(bounds.origin + point(px(left), px(0.)), size, height);
                    let center = (size / 2., size / 2.);
                    let outer = size / 2. - 1. - CELL;
                    let thickness = ((size * 0.12) / CELL).round().max(2.) * CELL;
                    let inner = outer - thickness;
                    let step = SPAN / SEGMENTS as f32;
                    let middle = outer - thickness / 2.;
                    let gap = (2. / middle).to_degrees();
                    // The blocks fill in one by one as the reading counts up.
                    let grow = motion.at(0., 1000., window, cx);
                    let filled = ratio * grow * SEGMENTS as f32;
                    let reading = format(min + (value - min) * grow as f64);
                    let active = (filled - 1e-6).ceil().max(0.) as usize;
                    let track = faint(tint, 0.14);
                    grid.paint(window, |col, row| {
                        let (x, y) = Grid::center(col, row);
                        let (dx, dy) = (x - center.0, y - center.1);
                        let r = (dx * dx + dy * dy).sqrt();
                        if r < inner || r > outer + CELL {
                            return None;
                        }
                        let angle = dx.atan2(-dy).to_degrees();
                        let along = angle - START;
                        if !(0. ..SPAN).contains(&along) {
                            return None;
                        }
                        let index = (along / step) as usize;
                        let within = along - index as f32 * step;
                        if within < gap / 2. || within > step - gap / 2. {
                            return None;
                        }
                        let head = active > 0 && index == active - 1;
                        // The block at the value steps out a cell, like a needle.
                        if r > outer && !head {
                            return None;
                        }
                        if index >= active {
                            return Some(track);
                        }
                        if head {
                            let part = (filled - index as f32).clamp(0., 1.);
                            if within > gap / 2. + (step - gap) * part.max(0.15) {
                                return (r <= outer).then_some(track);
                            }
                            return Some(tint);
                        }
                        let tone = (1. - (active - 1 - index) as f32 / 16.).max(9. / 16.);
                        inked(col, row, tone).then_some(tint)
                    });
                    let at = |dx: f32, dy: f32| {
                        grid.origin + point(px(center.0 + dx), px(center.1 + dy))
                    };
                    Label::sans((size * 0.15).round(), content(1.), FontWeight::SEMIBOLD).paint(
                        &reading,
                        at(0., -4.),
                        Align::Center,
                        window,
                        cx,
                    );
                    let font = Label::sans(12., content(0.6), FontWeight::NORMAL);
                    let caption =
                        fit_label(&font, &label, ring_width(inner, size * 0.1 + 6.), window);
                    font.paint(&caption, at(0., size * 0.1 + 6.), Align::Center, window, cx);
                    let ends = middle * std::f32::consts::FRAC_1_SQRT_2;
                    for (dx, value) in [(-ends, min), (ends, max)] {
                        axis().paint(
                            &compact(value, 1.),
                            at(dx, ends + thickness / 2. + 12.),
                            Align::Center,
                            window,
                            cx,
                        );
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// Parts of a whole as a dithered ring with a legend.
pub(super) fn donut(
    slices: Vec<Slice>,
    label: Option<String>,
    value: Option<String>,
    motion: Motion,
    id: SharedString,
) -> AnyElement {
    const SIZE: f32 = 184.;
    const FLOOR: f32 = 3. / 16.;
    let total: f64 = slices.iter().map(|s| s.value.max(0.)).sum();
    let total_reading = value.unwrap_or_else(|| {
        let s = format!("{total:.0}");
        if total.abs() >= 1e4 {
            // 106000 → 106,000: the hole has room for the full figure.
            let digits: Vec<char> = s.chars().collect();
            let mut out = String::new();
            for (i, c) in digits.iter().enumerate() {
                if i > 0 && (digits.len() - i).is_multiple_of(3) && c.is_ascii_digit() {
                    out.push(',');
                }
                out.push(*c);
            }
            out
        } else {
            compact(total, 0.1)
        }
    });
    let summary = donut_summary(&slices, label.as_deref(), &total_reading);
    let legend = div()
        .flex_1()
        .min_w(px(140.))
        .max_w(px(320.))
        .flex()
        .flex_col()
        .gap_2()
        .children(slices.iter().map(|s| {
            let share = if total > 0. {
                s.value / total * 100.
            } else {
                0.
            };
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_size(px(12.))
                .child(swatch(color(&s.color)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(content(0.8))
                        .child(s.label.clone()),
                )
                .child(
                    div()
                        .font_family(crate::fonts::mono())
                        .text_color(content(0.5))
                        .child(format!("{} · {share:.0}%", compact(s.value, 0.1))),
                )
        }));
    let ring = canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let grid = Grid::new(bounds.origin, SIZE, SIZE);
            let half = (grid.cols as f32 * CELL) / 2.;
            let outer = half - 2. * CELL;
            let inner = outer - ((SIZE * 0.17) / CELL).round() * CELL;
            // The ring sweeps round from twelve o'clock.
            let sweep = motion.at(0., 900., window, cx) * std::f32::consts::TAU;
            let angle_of = |dx: f32, dy: f32| {
                let a = dx.atan2(-dy);
                if a < 0. { a + std::f32::consts::TAU } else { a }
            };
            let mut edges = Vec::new();
            let mut running = 0.;
            for s in &slices {
                edges.push((running / total.max(1e-9)) as f32 * std::f32::consts::TAU);
                running += s.value.max(0.);
            }
            let shown = slices.iter().filter(|s| s.value > 0.).count();
            // The hovered slice stays bright and the others dim.
            let hovered = pointer(bounds, window).and_then(|(x, y)| {
                let (dx, dy) = (x - half, y - half);
                let r = (dx * dx + dy * dy).sqrt();
                (r >= inner - CELL && r <= outer + CELL)
                    .then(|| edges.iter().rposition(|e| angle_of(dx, dy) >= *e))
                    .flatten()
            });
            let colors: Vec<Hsla> = slices
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    let c = color(&s.color);
                    if hovered.is_some_and(|h| h != i) {
                        faint(c, 0.25)
                    } else {
                        c
                    }
                })
                .collect();
            grid.paint(window, |col, row| {
                let (x, y) = Grid::center(col, row);
                let (dx, dy) = (x - half, y - half);
                let r = (dx * dx + dy * dy).sqrt();
                if r < inner || r > outer {
                    return None;
                }
                let angle = angle_of(dx, dy);
                if angle > sweep {
                    return None;
                }
                let index = edges.iter().rposition(|e| angle >= *e)?;
                let mut outline = r > outer - CELL || r < inner + CELL;
                if shown > 1 {
                    // Distance in cells from the nearest slice edge.
                    let near = edges
                        .iter()
                        .zip(&slices)
                        .filter(|(_, s)| s.value > 0.)
                        .map(|(e, _)| {
                            let d = (angle - e).abs();
                            let d = d.min(std::f32::consts::TAU - d);
                            if d > std::f32::consts::FRAC_PI_2 {
                                f32::MAX
                            } else {
                                r * d.sin() / CELL
                            }
                        })
                        .fold(f32::MAX, f32::min);
                    if near < 0.75 {
                        return None;
                    }
                    outline |= near < 1.75;
                }
                let depth = (outer - r) / (outer - inner);
                let tone = FLOOR + (1. - FLOOR) * (1. - depth).powf(1.4);
                (outline || inked(col, row, tone)).then_some(colors[index])
            });
            let center = grid.origin + point(px(half), px(half));
            // The middle names the hovered slice, else the whole.
            let (caption, figure, share) = match hovered.and_then(|h| slices.get(h)) {
                Some(s) => (
                    Some(s.label.clone()),
                    reading(s.value),
                    Some(format!("{:.0}%", s.value / total.max(1e-9) * 100.)),
                ),
                None => (label.clone(), total_reading.clone(), None),
            };
            if let Some(caption) = &caption {
                let caption = fit_label(
                    &axis(),
                    &caption.to_uppercase(),
                    ring_width(inner, 16.),
                    window,
                );
                axis().paint(
                    &caption,
                    center - point(px(0.), px(16.)),
                    Align::Center,
                    window,
                    cx,
                );
            }
            let fit = ((inner * 2. - 16.) / (figure.chars().count().max(1) as f32 * 0.62)).min(26.);
            Label::sans(fit.floor(), content(1.), FontWeight::SEMIBOLD).paint(
                &figure,
                center + point(px(0.), px(if caption.is_some() { 4. } else { 0. })),
                Align::Center,
                window,
                cx,
            );
            if let Some(share) = share {
                axis().paint(
                    &share,
                    center + point(px(0.), px(24.)),
                    Align::Center,
                    window,
                    cx,
                );
            }
        },
    )
    .size_full();
    div()
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_6()
        .child(
            accessible_hoverable(id, summary, None)
                .size(px(SIZE))
                .flex_shrink_0()
                .child(ring),
        )
        .child(legend)
        .into_any_element()
}

/// One Bayer tile per row, with a one-cell gap. Columns can widen for labels.
const SQUARE: i32 = 4;
const PITCH: i32 = SQUARE + 1;

fn heatmap_spacing(
    available: f32,
    width: i32,
    rows: &[String],
    columns: &[String],
    window: &mut Window,
) -> (f32, i32) {
    let mut widest = |names: &[String]| {
        names
            .iter()
            .map(|name| axis().measure(name, window))
            .fold(0., f32::max)
    };
    let names = widest(rows);
    let gutter = if names > 0. {
        // Preserve the original calendar capacity on dense maps.
        let spare = available - (width * PITCH - 1) as f32 * CELL;
        (names.ceil() + 6.).min(spare.max(34.)).min(available / 3.)
    } else {
        0.
    };
    let wanted = ((widest(columns) + 4.) / CELL).ceil() as i32;
    let capacity = ((available - gutter) / CELL).floor() as i32 / width.max(1);
    (gutter, wanted.min(capacity).max(PITCH))
}

pub(super) fn heatmap(
    values: Vec<Vec<f64>>,
    rows: Vec<String>,
    columns: Vec<String>,
    token: ThemeColor,
    motion: Motion,
    id: SharedString,
) -> AnyElement {
    let summary = heatmap_summary(&values, &rows, &columns);
    let width = values.first().map_or(0, Vec::len) as i32;
    let top = if columns.is_empty() { 0. } else { 18. };
    let height = top + (values.len() as i32 * PITCH * CELL as i32) as f32;
    let high = values
        .iter()
        .flatten()
        .copied()
        .fold(0f64, f64::max)
        .max(1e-9);
    let map = canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let tint = color(&token);
            let track = content(0.07);
            let (gutter, step) =
                heatmap_spacing(bounds.size.width.as_f32(), width, &rows, &columns, window);
            let grid = Grid::new(
                bounds.origin + point(px(gutter), px(top)),
                bounds.size.width.as_f32() - gutter,
                height - top,
            );
            let pitch = PITCH as f32 * CELL;
            // A narrow heatmap keeps its latest columns, as calendars do.
            let column_pitch = step as f32 * CELL;
            let fits = ((grid.cols + 1) / step).min(width);
            if fits == 0 {
                return;
            }
            let skip = (width - fits).max(0);
            // Each column's dither thickens in, left to right.
            let levels: Vec<f32> = (0..fits)
                .map(|c| motion.at(c as f32 * 14., 420., window, cx))
                .collect();
            let hovered = pointer(bounds, window).and_then(|(x, y)| {
                let (x, y) = (x - gutter, y - top);
                if x < 0. || y < 0. {
                    return None;
                }
                let (c, r) = ((x / column_pitch) as i32, (y / pitch) as i32);
                (c < fits && (r as usize) < values.len()).then_some((c, r))
            });
            grid.paint(window, |col, row| {
                let (x, y) = (col % step, row % PITCH);
                if x >= step - 1 || y >= SQUARE || col / step >= fits {
                    return None;
                }
                let v = *values
                    .get((row / PITCH) as usize)?
                    .get((col / step + skip) as usize)?;
                if v <= 0. {
                    return Some(track);
                }
                let mut tone = (0.25 + 0.75 * (v / high) as f32) * levels[(col / step) as usize];
                // The hovered square lights up, still dithered.
                if hovered == Some((col / step, row / PITCH)) {
                    tone = (tone + 0.3).min(14. / 16.);
                }
                let tone = (tone * 16.).round() / 16.;
                Some(if inked(x, y, tone) { tint } else { track })
            });
            for (i, label) in rows.iter().enumerate() {
                let label = fit_label(&axis(), label, gutter - 4., window);
                axis().paint(
                    &label,
                    grid.origin
                        + point(
                            px(-gutter),
                            px(i as f32 * pitch + SQUARE as f32 * CELL / 2.),
                        ),
                    Align::Left,
                    window,
                    cx,
                );
            }
            // Each new label (a month over its weeks) is written where it
            // starts, when it clears the one before.
            let mut previous = None;
            let mut next = 0.;
            for (i, label) in columns.iter().skip(skip as usize).enumerate() {
                let x = i as f32 * column_pitch;
                if label.is_empty() || x < next || previous == Some(label) {
                    continue;
                }
                previous = Some(label);
                let caption = fit_label(&axis(), label, grid.cols as f32 * CELL - x - 1., window);
                next = x
                    + 4.
                    + axis().paint(
                        &caption,
                        grid.origin + point(px(x), px(-top / 2.)),
                        Align::Left,
                        window,
                        cx,
                    );
            }
            if let Some((c, r)) = hovered
                && let Some(v) = values
                    .get(r as usize)
                    .and_then(|row| row.get((c + skip) as usize))
            {
                let name = [
                    rows.get(r as usize).cloned(),
                    columns.get((c + skip) as usize).cloned(),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ");
                let square = SQUARE as f32 * CELL;
                readout(
                    &name,
                    &[(tint, natsu_core::i18n::tr("Value").into(), reading(*v))],
                    grid.origin
                        + point(
                            px((c + 1) as f32 * column_pitch - CELL),
                            px(r as f32 * pitch + square / 2.),
                        ),
                    bounds,
                    window,
                    cx,
                );
            }
        },
    )
    .size_full();
    accessible_hoverable(id, summary, None)
        .w_full()
        .h(px(height))
        .child(map)
        .into_any_element()
}

/// A dithered progress bar with a solid head.
pub(super) fn progress(
    label: String,
    value: f64,
    max: f64,
    detail: Option<String>,
    token: ThemeColor,
    motion: Motion,
) -> AnyElement {
    let ratio = (value / max).clamp(0., 1.) as f32;
    let bar = canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let tint = color(&token);
            let track = faint(tint, 0.14);
            let grid = Grid::new(bounds.origin, bounds.size.width.as_f32(), 3. * CELL);
            let grow = motion.at(0., 800., window, cx);
            let head = (grid.cols as f32 * ratio * grow).round() as i32;
            if head > 0 {
                glow(
                    window,
                    Bounds::new(
                        grid.origin,
                        gpui::size(px(head as f32 * CELL), px(3. * CELL)),
                    ),
                    tint,
                    0.3,
                );
            }
            grid.paint(window, |col, row| {
                if col >= head {
                    return Some(track);
                }
                // A comet: sparse at the start, solid at the head.
                let tone = 0.3 + 0.7 * (col as f32 / head.max(1) as f32).powf(1.5);
                Some(if col >= head - 3 || inked(col, row, tone) {
                    tint
                } else {
                    track
                })
            });
        },
    )
    .w_full()
    .h(px(3. * CELL));
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_baseline()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(13.))
                        .child(label),
                )
                .child(
                    div()
                        .font_family(crate::fonts::mono())
                        .text_size(px(12.))
                        .text_color(content(0.55))
                        .child(format!("{:.0}%", ratio * 100.)),
                ),
        )
        .child(bar)
        .children(detail.map(|d| div().text_size(px(12.)).text_color(content(0.55)).child(d)))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn heatmap_names_fit_and_calendar_keeps_its_weeks(cx: &mut gpui::TestAppContext) {
        cx.add_empty_window().update(|window, _| {
            let font = axis();
            for (rows, columns) in [
                (
                    [
                        "Frontend", "Backend", "Docs", "Design", "Release", "Support",
                    ],
                    ["September", "October", "November", "December", "January"],
                ),
                (
                    [
                        "前端团队",
                        "后端团队",
                        "文档",
                        "设计",
                        "发布管理",
                        "技术支持",
                    ],
                    ["2022", "2023", "2024", "2025", "2026"],
                ),
            ] {
                let rows = rows.map(String::from);
                let columns = columns.map(String::from);
                for available in [786., 420.] {
                    let (gutter, step) = heatmap_spacing(available, 5, &rows, &columns, window);
                    assert!(rows.iter().all(|r| font.measure(r, window) <= gutter - 4.));
                    assert!(
                        columns
                            .iter()
                            .all(|c| font.measure(c, window) <= step as f32 * CELL - 4.)
                    );
                    assert!(gutter + 5. * step as f32 * CELL <= available);
                }
            }
            let (gutter, step) = heatmap_spacing(
                786.,
                50,
                &["Wed".into()],
                &vec!["September".into(); 50],
                window,
            );
            assert!(gutter + 50. * step as f32 * CELL <= 786.);
            let (gutter, step) = heatmap_spacing(420., 50, &["Wednesday".into()], &[], window);
            assert!(gutter <= 34.);
            assert_eq!(step, 5);
        });
    }

    #[gpui::test]
    fn measured_captions_keep_graphemes_and_fit_inside_rings(cx: &mut gpui::TestAppContext) {
        cx.add_empty_window().update(|window, _| {
            for font in [axis(), Label::sans(12., content(0.6), FontWeight::NORMAL)] {
                let text = "前端团队每月发布情况统计和数据分析以及过去一年的服务质量和稳定性趋势";
                for room in [30., 60., ring_width(55., 16.), ring_width(79., 28.)] {
                    let short = fit_label(&font, text, room, window);
                    assert!(short.ends_with('…'));
                    assert!(font.measure(&short, window) <= room);
                }
                assert_eq!(fit_label(&font, "Docs", 120., window), "Docs");
                assert_eq!(fit_label(&font, text, 0., window), "");
                let width = font.measure("e\u{301}…", window);
                assert_eq!(fit_label(&font, "e\u{301}abcd", width, window), "e\u{301}…");
            }
        });
    }
    #[test]
    fn stat_details_lend_their_leading_change_to_the_delta() {
        assert_eq!(
            super::split_delta("+12.4% vs last month"),
            Some(("+12.4%", "vs last month"))
        );
        assert_eq!(super::split_delta("-3"), Some(("-3", "")));
        assert_eq!(super::split_delta("requests per day"), None);
        assert_eq!(super::split_delta("+ more"), None);
    }

    #[test]
    fn chart_summary_covers_empty_single_multi_series_and_updates() {
        let empty = chart_summary(ChartKind::Bar, &[], &[]);
        assert!(empty.contains("Bar chart"));
        assert!(empty.contains("No data"));

        let s1 = Series {
            label: "Revenue".into(),
            values: vec![10., 25., 18., 42.],
            color: ThemeColor::Series1,
        };
        let labels = vec!["Q1".into(), "Q2".into(), "Q3".into(), "Q4".into()];
        let first = chart_summary(ChartKind::Line, std::slice::from_ref(&s1), &labels);
        assert!(first.contains("Line chart, 1 series"));
        assert!(first.contains("from Q1 to Q4"));
        assert!(first.contains("Revenue: 10 to 42, min 10, max 42"));

        // Updating data changes the summary immediately (prevents WCAG F20).
        let mut s1_updated = s1;
        s1_updated.values[3] = 99.;
        let updated = chart_summary(ChartKind::Line, &[s1_updated], &labels);
        assert_ne!(first, updated);
        assert!(updated.contains("max 99"));

        // More than 4 series truncates with "+N more".
        let many: Vec<Series> = (1..=6)
            .map(|i| Series {
                label: format!("S{i}"),
                values: vec![i as f64],
                color: ThemeColor::Series1,
            })
            .collect();
        let multi = chart_summary(ChartKind::Area, &many, &[]);
        assert!(multi.contains("Area chart, 6 series"));
        assert!(multi.contains("S1: 1"));
        assert!(multi.contains("S4: 4"));
        assert!(!multi.contains("S5:"));
        assert!(multi.contains("+2 more"));
    }

    #[test]
    fn trend_summary_reports_direction_range_and_edge_cases() {
        assert!(trend_summary(&[]).contains("No data"));
        assert_eq!(trend_summary(&[42.]), "Trend: 42");
        let up = trend_summary(&[10., 5., 20., 30.]);
        assert!(up.contains("4 points"));
        assert!(up.contains("rising"));
        assert!(up.contains("10 to 30"));
        assert!(up.contains("min 5, max 30"));
        let down = trend_summary(&[30., 12.]);
        assert!(down.contains("falling"));
        let flat = trend_summary(&[7., 7., 7.]);
        assert!(flat.contains("flat"));
    }

    #[test]
    fn gauge_summary_reports_target_value_not_animation_frame() {
        let pct = gauge_summary("CPU load", 72., 0., 100., Some("%"));
        assert_eq!(pct, "CPU load: 72%, range 0 to 100");
        let custom = gauge_summary("Latency", 12.5, 0., 50., Some("ms"));
        assert_eq!(custom, "Latency: 12.5 ms, range 0 to 50");
        let unlabeled = gauge_summary("  ", 8., 0., 10., None);
        assert_eq!(unlabeled, "Gauge: 8, range 0 to 10");
    }

    #[test]
    fn donut_summary_includes_total_top_slices_and_truncation() {
        let empty = donut_summary(&[], Some("Tokens"), "0");
        assert!(empty.contains("Tokens: 0"));
        assert!(empty.contains("No data"));

        let slices = vec![
            Slice {
                label: "Claude".into(),
                value: 50.,
                color: ThemeColor::Series1,
            },
            Slice {
                label: "Codex".into(),
                value: 30.,
                color: ThemeColor::Series2,
            },
            Slice {
                label: "Gemini".into(),
                value: 15.,
                color: ThemeColor::Series3,
            },
            Slice {
                label: "Other".into(),
                value: 5.,
                color: ThemeColor::Series4,
            },
        ];
        let summary = donut_summary(&slices, Some("Usage"), "100");
        assert!(summary.contains("Usage: 100"));
        assert!(summary.contains("4 slices"));
        assert!(summary.contains("Claude 50%"));
        assert!(summary.contains("Codex 30%"));
        assert!(summary.contains("Gemini 15%"));
        assert!(!summary.contains("Other 5%"));
        assert!(summary.contains("+1 more"));
    }

    #[test]
    fn heatmap_summary_reports_dimensions_peak_and_color_meaning() {
        let empty = heatmap_summary(&[], &[], &[]);
        assert!(empty.contains("No data"));

        let zeros = heatmap_summary(
            &[vec![0., 0.]],
            &["Mon".into()],
            &["W1".into(), "W2".into()],
        );
        assert!(zeros.contains("1 by 2 heatmap"));
        assert!(zeros.contains("No data"));

        let values = vec![vec![0., 3., 1.], vec![2., 9., 0.]];
        let rows = vec!["Mon".into(), "Tue".into()];
        let cols = vec!["W1".into(), "W2".into(), "W3".into()];
        let summary = heatmap_summary(&values, &rows, &cols);
        assert!(summary.contains("2 by 3 heatmap"));
        assert!(summary.contains("rows Mon to Tue"));
        assert!(summary.contains("columns W1 to W3"));
        assert!(summary.contains("4 active cells, peak 9 at Tue · W2"));
        assert!(summary.contains("Darker cells indicate higher values"));
    }
}
