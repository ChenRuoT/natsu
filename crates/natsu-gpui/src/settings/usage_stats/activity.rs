//! Usage activity: totals, smooth per-model trends and calendar heatmaps.
use super::{ChartMode, UsageStats, metric_accent, metric_label};
use crate::settings::charts::{Align, limited_slope, paint_text, paint_tick, tooltip, tooltip_row};
use crate::{heatmap, swarm::Tip, theme::*, visuals::dither::hoverable};
use chrono::{Datelike, Local, NaiveDateTime, TimeZone};
use gpui::{
    AnyElement, Bounds, Corners, Hsla, MouseMoveEvent, PathBuilder, Pixels, Role, SharedString,
    Window, canvas, div, fill, point, prelude::*, px, size,
};
use natsu_core::{
    i18n::{tr, tr_fmt},
    usage::statistics::{self as stats, Format, Metric, Range, Scale},
};
use std::{cell::RefCell, rc::Rc};

/// Plot geometry, as the SVG's.
const LEFT: f32 = 44.;
const TOP: f32 = 8.;
const BOTTOM: f32 = 152.;
const HEIGHT: f32 = 174.;

fn local(at: i64) -> NaiveDateTime {
    Local
        .timestamp_millis_opt(at)
        .earliest()
        .map(|time| time.naive_local())
        .unwrap_or_default()
}

/// `useMetricFormat`: `axis` drops the padding a round tick has no use for.
fn metric_text(format: Format, metric: Metric, value: f64, axis: bool) -> String {
    match metric {
        Metric::Cache => format.percent(value),
        Metric::Savings | Metric::Cost | Metric::ActualCost if axis => format.usd_axis(value),
        Metric::Savings | Metric::Cost | Metric::ActualCost => format.money(value),
        Metric::Input | Metric::Output => format.compact(value),
    }
}

/// Keep the refined metric palette and average opacity of each band. The
/// two shades share the same hue and vary only in the 4×4 Bayer pattern.
fn paint_bucket(
    window: &mut Window,
    metric: Metric,
    level: Option<usize>,
    base: Bounds<Pixels>,
    interaction: Option<(&heatmap::Frame, usize)>,
) {
    let band = level.unwrap_or(0);
    let tone = band as f32 / 4.;
    let alpha = [0., 0.25, 0.45, 0.7, 1.][band];
    let mut tint = metric_accent(metric, alpha + (1. - tone) * 0.6);
    let mut track = if band == 0 {
        content(0.06)
    } else {
        metric_accent(metric, alpha - tone * 0.6)
    };
    let tile = interaction.map_or(base, |(frame, slot)| {
        frame.tile(slot, base, &mut tint, &mut track)
    });
    if level.is_none() {
        window.paint_quad(gpui::quad(
            tile,
            heatmap::radius(tile),
            track,
            px(1.),
            content(0.2),
            gpui::BorderStyle::Dashed,
        ));
    } else {
        heatmap::paint(window, tile, tone, tint, track, base.size);
    }
}

#[derive(Clone)]
struct Sample {
    at: i64,
    time: String,
    value: Option<f64>,
    /// The emphasised model's part of `value`.
    part: Option<f64>,
}

/// Pure data-driven summary for the Usage activity trend chart.
fn usage_trend_summary(
    metric: Metric,
    samples: &[Sample],
    format: Format,
    blank: bool,
    empty_text: &str,
) -> String {
    let header = metric_label(metric).to_owned();
    if blank || samples.is_empty() {
        return format!("{header}. {empty_text}");
    }
    let mut parts = vec![header];
    if let (Some(first), Some(last)) = (samples.first(), samples.last())
        && !first.time.is_empty()
        && !last.time.is_empty()
    {
        if first.time == last.time {
            parts.push(first.time.clone());
        } else {
            parts.push(tr_fmt(
                "from {start} to {end}",
                &[("start", &first.time), ("end", &last.time)],
            ));
        }
    }
    let values: Vec<(&Sample, f64)> = samples
        .iter()
        .filter_map(|s| s.value.filter(|v| v.is_finite()).map(|v| (s, v)))
        .collect();
    if values.is_empty() {
        parts.push(empty_text.to_owned());
        return parts.join(". ");
    }
    if metric.stacked() {
        let total: f64 = values.iter().map(|(_, v)| *v).sum();
        let total_text = metric_text(format, metric, total, false);
        parts.push(tr_fmt("Total {value}", &[("value", &total_text)]));
    }
    if let Some((peak_sample, peak_val)) = values
        .iter()
        .copied()
        .max_by(|(_, a), (_, b)| a.total_cmp(b))
    {
        let peak_text = metric_text(format, metric, peak_val, false);
        parts.push(tr_fmt(
            "Peak {value} ({time})",
            &[("value", &peak_text), ("time", &peak_sample.time)],
        ));
    }
    if let Some((_, latest_val)) = values.last().copied() {
        let latest_text = metric_text(format, metric, latest_val, false);
        parts.push(tr_fmt("Latest {value}", &[("value", &latest_text)]));
    }
    parts.join(". ")
}

struct Curve {
    values: Vec<Option<f64>>,
    color: Hsla,
    muted: bool,
}

// Equally spaced samples, so a slope is the plain difference.
fn tangent(before: Option<f64>, value: f64, after: Option<f64>) -> f64 {
    limited_slope(before.map(|a| value - a), after.map(|b| b - value))
}

/// Columns, or a line, with their ticks: what the canvas paints.
struct Trend {
    samples: Vec<Sample>,
    scale: Scale,
    ticks: Vec<(f64, String)>,
    labels: Vec<(usize, String)>,
    curves: Vec<Curve>,
    blank: bool,
    emphasis: bool,
    hover: Option<usize>,
    accent: Hsla,
}

fn rounded_column(
    bounds: Bounds<Pixels>,
    radius: f32,
    downward: bool,
    color: Hsla,
    window: &mut Window,
) {
    let corners = if downward {
        Corners {
            top_left: px(0.),
            top_right: px(0.),
            bottom_left: px(radius),
            bottom_right: px(radius),
        }
    } else {
        Corners {
            top_left: px(radius),
            top_right: px(radius),
            bottom_left: px(0.),
            bottom_right: px(0.),
        }
    };
    window.paint_quad(fill(bounds, color).corner_radii(corners));
}

impl Trend {
    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut gpui::App) {
        let origin = bounds.origin;
        let width = bounds.size.width.as_f32().max(160.);
        let right = width - 4.;
        let count = self.samples.len().max(1);
        let band = (right - LEFT) / count as f32;
        let gap = if band >= 8. {
            (band * 0.3).min(6.)
        } else if band >= 3. {
            1.
        } else {
            0.
        };
        let bar = (band - gap).min(24.);
        let x = |i: usize| LEFT + band * (i as f32 + 0.5);
        let y = |v: f64| BOTTOM - self.scale.at(v) as f32 * (BOTTOM - TOP);
        let at = |x: f32, y: f32| origin + point(px(x), px(y));
        let zero = y(0.).clamp(TOP, BOTTOM);

        let ticks: Vec<&(f64, String)> = if self.blank {
            self.ticks.iter().take(1).collect()
        } else {
            self.ticks.iter().collect()
        };
        for (value, text) in ticks {
            let baseline = *value == 0. || (*value == self.scale.min && self.scale.min >= 0.);
            paint_tick(origin, LEFT, right, y(*value), baseline, text, window, cx);
        }
        if let Some(hover) = self.hover {
            window.paint_quad(
                fill(
                    Bounds::new(
                        at(LEFT + band * hover as f32, TOP),
                        size(px(band), px(BOTTOM - TOP)),
                    ),
                    content(0.06),
                )
                .corner_radii(px(3.)),
            );
        }
        let column = |i: usize, v: f64| {
            if v >= 0. {
                let h = (zero - y(v)).max(if v > 0. { 1.5 } else { 0. });
                let radius = 3f32.min(bar / 2.).min(h);
                (
                    Bounds::new(at(x(i) - bar / 2., zero - h), size(px(bar), px(h))),
                    radius,
                    false,
                )
            } else {
                let h = (y(v) - zero).max(1.5);
                let radius = 3f32.min(bar / 2.).min(h);
                (
                    Bounds::new(at(x(i) - bar / 2., zero), size(px(bar), px(h))),
                    radius,
                    true,
                )
            }
        };
        if self.curves.is_empty() {
            for (i, sample) in self.samples.iter().enumerate() {
                if self.emphasis
                    && let Some(value) = sample.value.filter(|v| *v != 0.)
                {
                    let (bounds, radius, downward) = column(i, value);
                    rounded_column(bounds, radius, downward, content(0.15), window);
                }
                let drawn = if self.emphasis {
                    sample.part
                } else {
                    sample.value
                };
                if let Some(value) = drawn.filter(|v| *v != 0.) {
                    let (bounds, radius, downward) = column(i, value);
                    // Keep the top at the exact value. A short halftone tail
                    // softens wide columns without a per-pixel cost on long ranges.
                    let h = bounds.size.height.as_f32();
                    if !downward && bar >= 10. && h > 12. && self.hover != Some(i) {
                        use crate::visuals::dither::{Grid, inked};
                        rounded_column(bounds, radius, false, self.accent.opacity(0.68), window);
                        let depth = h.min(48.);
                        let inset = (bar % crate::visuals::dither::CELL) * 0.5;
                        let grid = Grid::new(bounds.origin + point(px(inset), px(0.)), bar, depth);
                        grid.paint(window, |col, row| {
                            let strength = 1. - row as f32 / grid.rows as f32;
                            (row > 0 && inked(col, row, strength)).then_some(self.accent)
                        });
                        rounded_column(
                            Bounds::new(bounds.origin, size(px(bar), px(3.))),
                            radius,
                            false,
                            self.accent,
                            window,
                        );
                    } else {
                        rounded_column(bounds, radius, downward, self.accent, window);
                    }
                }
            }
        } else {
            for curve in &self.curves {
                let color = curve.color.opacity(if curve.muted { 0.24 } else { 1. });
                let mut path = PathBuilder::stroke(px(if curve.muted { 1.5 } else { 2. }));
                let mut any = false;
                let mut dots = Vec::new();
                let mut previous = None;
                for (i, &value) in curve.values.iter().enumerate() {
                    let Some(v) = value else {
                        previous = None;
                        continue;
                    };
                    let next = curve.values.get(i + 1).copied().flatten();
                    let slope = tangent(previous.map(|(v, _)| v), v, next);
                    let p = at(x(i), y(v));
                    if let Some((prev, prev_slope)) = previous {
                        path.cubic_bezier_to(
                            p,
                            at(x(i - 1) + band / 3., y(prev + prev_slope / 3.)),
                            at(x(i) - band / 3., y(v - slope / 3.)),
                        );
                        any = true;
                    } else {
                        path.move_to(p);
                    }
                    let isolated = previous.is_none() && next.is_none();
                    if isolated || self.hover == Some(i) || (count <= 31 && self.curves.len() == 1)
                    {
                        dots.push((p, self.hover == Some(i)));
                    }
                    previous = Some((v, slope));
                }
                if any && let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
                for (center, hovered) in dots {
                    let r = if hovered { 5. } else { 3.5 };
                    window.paint_quad(
                        fill(
                            Bounds::new(center - point(px(r), px(r)), size(px(2. * r), px(2. * r))),
                            color,
                        )
                        .corner_radii(px(r))
                        .border_widths(px(1.5))
                        .border_color(background_base()),
                    );
                }
            }
        }
        // Labels are skipped evenly once they would touch.
        let spacing = match self.labels.as_slice() {
            [first, second, ..] => (second.0 - first.0) as f32 * band,
            _ => right - LEFT,
        };
        let every = ((58. / spacing).ceil() as usize).max(1);
        for (n, (i, text)) in self.labels.iter().enumerate() {
            if n % every != 0 {
                continue;
            }
            let label_x = x(*i);
            let align = if label_x < LEFT + 16. {
                Align::Start
            } else if label_x > right - 16. {
                Align::End
            } else {
                Align::Middle
            };
            paint_text(
                text,
                at(label_x, HEIGHT - 9.),
                align,
                10.,
                content(0.45),
                window,
                cx,
            );
        }
    }
}

impl UsageStats {
    fn samples(&self, buckets: &[i64], format: Format) -> Vec<Sample> {
        let summary = &self.figures.summary;
        let emphasis = self.emphasis().and_then(|key| summary.model(key));
        let hourly = self.range.hourly();
        buckets
            .iter()
            .enumerate()
            .map(|(i, &at)| {
                let mut time = format.date(local(at));
                if hourly {
                    let next = buckets.get(i + 1).copied().unwrap_or(self.end);
                    time = format!(
                        "{time} · {} – {}",
                        format.clock(local(at)),
                        format.clock(local(next))
                    );
                }
                Sample {
                    at,
                    time,
                    value: stats::bucket_value(summary.activity.get(&at), self.metric),
                    part: emphasis.and_then(|model| {
                        stats::bucket_value(model.activity.get(&at), self.metric)
                    }),
                }
            })
            .collect()
    }

    fn model_label(&self, key: &str) -> SharedString {
        self.figures
            .summary
            .model(key)
            .and_then(|model| model.model.clone())
            .map(SharedString::from)
            .unwrap_or_else(|| tr("Unrecorded model").into())
    }

    pub(super) fn activity(&mut self, cx: &mut gpui::Context<Self>) -> AnyElement {
        let format = self.format();
        let start = stats::range_start(&Local, self.end, self.range);
        let buckets = stats::activity_buckets(&Local, start, self.range);
        let samples = self.samples(&buckets, format);
        let hourly = self.range.hourly();
        let emphasis = self.emphasis().map(str::to_owned);
        let style = self.chart_switch(
            "chart-style",
            tr("Chart style"),
            [(tr("Trend"), tr("Trend")), (tr("Heatmap"), tr("Heatmap"))],
            ChartMode::Heatmap,
            cx,
        );
        let grouping = self.chart_switch(
            "grouping",
            tr("Model grouping"),
            [
                (tr("Combine"), tr("Combine all models")),
                (tr("Split"), tr("Show a line for each model")),
            ],
            ChartMode::ByModel,
            cx,
        );
        let active = self.figures.summary.activity.len();
        let clear = emphasis.as_ref().map(|key| {
            div()
                .id("usage-clear-model")
                .debug_selector(|| "usage-clear-model".into())
                .role(Role::Button)
                .aria_label(tr("Clear filter"))
                .tip(tr("Clear filter"))
                .cursor_pointer()
                .flex()
                .min_w_0()
                .items_center()
                .gap_1()
                .rounded_md()
                .px_2()
                .py_1()
                .bg(content(0.06))
                .hover(|s| s.bg(crate::right_panel::selection()))
                .text_color(content(0.85))
                .text_size(px(12.))
                .child(div().min_w_0().truncate().child(self.model_label(key)))
                .child(icon("x", 12.))
                .tab_index(0)
                .focus_visible(crate::theme::focus_ring)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.selected = None;
                    this.hover.trend = None;
                    cx.notify();
                }))
        });
        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .py_2()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(content(0.45))
                    .child(format!(
                        "{} – {}",
                        format.date(local(start)),
                        format.date(local(self.end))
                    ))
                    .child(div().px(px(6.)).child("·"))
                    .child(if hourly {
                        tr_fmt("{count} active hours", &[("count", &active)])
                    } else {
                        tr_fmt("{count} active days", &[("count", &active)])
                    }),
            )
            .children(clear);
        let plot = match self.chart {
            ChartMode::Heatmap => self.heatmap(samples, emphasis.is_some(), format),
            ChartMode::Trend | ChartMode::ByModel => self.trend(samples, emphasis, format, cx),
        };
        div()
            .mt_4()
            .min_w_0()
            .id("usage-activity")
            .role(Role::Region)
            .aria_label(tr("Usage activity"))
            .child(self.metric_tabs(cx))
            .child(header)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(style)
                    .child(div().flex_1().min_w_0().child(plot))
                    .child(grouping),
            )
            .into_any_element()
    }

    // Heatmap and per-model lines are mutually exclusive variants of the default trend.
    fn chart_switch(
        &self,
        id: &'static str,
        label: &'static str,
        options: [(&'static str, &'static str); 2],
        variant: ChartMode,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let accent = metric_accent(self.metric, 1.);
        div()
            .id(SharedString::from(format!("usage-{id}")))
            .role(Role::RadioGroup)
            .aria_label(label)
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(2.))
            .p(px(2.))
            .rounded_lg()
            .bg(content(0.035))
            .children(options.into_iter().enumerate().map(|(index, (text, tip))| {
                let selected = (self.chart == variant) == (index == 1);
                let latin = text.is_ascii();
                div()
                    .id(SharedString::from(format!("usage-{id}-{index}")))
                    .debug_selector(move || format!("usage-{id}-{index}"))
                    .role(Role::RadioButton)
                    .aria_label(tip)
                    .aria_selected(selected)
                    .tip(tip)
                    .cursor_pointer()
                    .rounded_md()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .w(px(26.))
                    .h(px(if latin { 83. } else { 64. }))
                    .text_size(px(if latin { 11. } else { 12. }))
                    .line_height(px(if latin { 11. } else { 16. }))
                    .map(|d| {
                        if selected {
                            d.bg(accent.opacity(0.16))
                                .text_color(content(0.95))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                        } else {
                            d.text_color(content(0.55))
                                .hover(|s| s.bg(content(0.06)).text_color(content(0.95)))
                        }
                    })
                    .children(text.chars().map(|ch| div().child(ch.to_string())))
                    .tab_index(0)
                    .focus_visible(crate::theme::focus_ring)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !selected {
                            this.chart = if index == 1 {
                                variant
                            } else {
                                ChartMode::Trend
                            };
                            this.hover.trend = None;
                            cx.notify();
                        }
                    }))
            }))
            .into_any_element()
    }

    pub(super) fn model_color(&self, key: &str) -> Hsla {
        match self.model_colors[key] {
            0 => crate::swarm::glacier(1.),
            1 => crate::swarm::mist(1.),
            i => {
                let hue = (0.46 + (i - 2) as f32 * 0.381966).fract();
                gpui::hsla(hue, 0.64, if is_light() { 0.41 } else { 0.68 }, 1.)
            }
        }
    }

    fn curves(&self, samples: &[Sample], emphasis: Option<&str>) -> Vec<Curve> {
        if self.chart != ChartMode::ByModel {
            if self.metric.stacked() {
                return Vec::new();
            }
            return vec![Curve {
                values: samples
                    .iter()
                    .map(|s| if emphasis.is_some() { s.part } else { s.value })
                    .collect(),
                color: metric_accent(self.metric, 1.),
                muted: false,
            }];
        }
        let mut curves: Vec<_> = self
            .figures
            .summary
            .models
            .iter()
            .map(|model| {
                let measured = stats::bucket_value(Some(&model.totals), self.metric).is_some();
                let values = samples
                    .iter()
                    .map(|sample| {
                        if measured {
                            stats::bucket_value(model.activity.get(&sample.at), self.metric)
                        } else {
                            None
                        }
                    })
                    .collect();
                Curve {
                    values,
                    color: self.model_color(&model.key),
                    muted: emphasis.is_some_and(|key| key != model.key),
                }
            })
            .collect();
        // Draw the selected model last so an overlapping line cannot hide it.
        curves.sort_by_key(|curve| !curve.muted);
        curves
    }

    fn trend(
        &mut self,
        samples: Vec<Sample>,
        emphasis: Option<String>,
        format: Format,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let metric = self.metric;
        let split = self.chart == ChartMode::ByModel;
        let curves = self.curves(&samples, emphasis.as_deref());
        let peak = if split {
            curves
                .iter()
                .flat_map(|c| c.values.iter().flatten())
                .copied()
                .fold(0., f64::max)
        } else {
            samples.iter().filter_map(|s| s.value).fold(0., f64::max)
        };
        let floor = if split {
            curves
                .iter()
                .flat_map(|c| c.values.iter().flatten())
                .copied()
                .fold(0., f64::min)
        } else {
            samples.iter().filter_map(|s| s.value).fold(0., f64::min)
        };
        let scale = if metric == Metric::Cache {
            Scale::fixed(vec![0., 50., 100.], 0., 100.)
        } else if floor < 0. {
            stats::linear_scale(floor, peak.max(0.), 3)
        } else {
            stats::linear_scale(0., if peak > 0. { peak } else { 1. }, 3)
        };
        let ticks = scale
            .ticks
            .iter()
            .map(|v| (*v, metric_text(format, metric, *v, true)))
            .collect();
        let labels = samples
            .iter()
            .enumerate()
            .filter_map(|(i, sample)| {
                let at = local(sample.at);
                match self.range {
                    Range::Day => (i % 6 == 0).then(|| format.clock(at)),
                    Range::Year => (at.day() == 1).then(|| format.month(at)),
                    Range::Week | Range::Month => Some(format.day(at)),
                }
                .map(|text| (i, text))
            })
            .collect();
        let blank = if metric == Metric::Cache {
            !curves.iter().any(|c| c.values.iter().any(Option::is_some))
        } else {
            peak == 0. && floor == 0.
        };
        let hover = self.hover.trend.filter(|i| *i < samples.len());
        let readout = hover.map(|i| {
            let sample = &samples[i];
            // A rate has no parts, so an emphasised model replaces the overall figure.
            let shown = if !split && emphasis.is_some() && !metric.stacked() {
                sample.part
            } else {
                sample.value
            };
            let mut rows = vec![
                div()
                    .text_color(content(0.6))
                    .child(sample.time.clone())
                    .into_any_element(),
                div()
                    .mb_1()
                    .text_size(px(13.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(
                        shown
                            .map(|v| metric_text(format, metric, v, false))
                            .unwrap_or_else(|| tr("No data").into()),
                    )
                    .into_any_element(),
            ];
            let mut models: Vec<_> = self
                .figures
                .summary
                .models
                .iter()
                .filter_map(|model| {
                    let bucket = model.activity.get(&sample.at)?;
                    let value = stats::bucket_value(Some(bucket), metric)?;
                    Some((&model.key, value))
                })
                .collect();
            models.sort_by(|(ka, a), (kb, b)| {
                (emphasis.as_ref() == Some(kb))
                    .cmp(&(emphasis.as_ref() == Some(ka)))
                    .then_with(|| b.total_cmp(a))
            });
            for (key, value) in models.iter().take(5) {
                let highlighted = emphasis.as_deref() == Some(key.as_str());
                rows.push(tooltip_row(
                    Some(
                        div()
                            .h(px(2.))
                            .w(px(10.))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(if split {
                                self.model_color(key)
                            } else if highlighted {
                                metric_accent(metric, 1.)
                            } else {
                                content(0.25)
                            })
                            .into_any_element(),
                    ),
                    self.model_label(key),
                    metric_text(format, metric, *value, false),
                ));
            }
            if models.len() > 5 {
                rows.push(
                    div()
                        .pl(px(18.))
                        .text_color(content(0.45))
                        .child(tr_fmt(
                            "Other models: {count}",
                            &[("count", &(models.len() - 5))],
                        ))
                        .into_any_element(),
                );
            }
            let band_width = self
                .trend_plot
                .get()
                .map(|b| b.size.width.as_f32())
                .unwrap_or(640.)
                .max(160.);
            let band = (band_width - 4. - LEFT) / samples.len().max(1) as f32;
            tooltip(LEFT + band * (i as f32 + 0.5), TOP, band_width, rows)
        });
        let empty_text = match metric {
            Metric::Cost | Metric::ActualCost => tr("No priced turns in this period."),
            Metric::Savings => tr("No cache savings in this period."),
            Metric::Cache => tr("No data"),
            _ => tr("No saved turns with token usage in this period."),
        };
        let summary = usage_trend_summary(metric, &samples, format, blank, empty_text);
        let count = samples.len();
        let trend = Trend {
            samples,
            scale,
            ticks,
            labels,
            curves,
            blank,
            emphasis: emphasis.is_some(),
            hover,
            accent: metric_accent(metric, 1.),
        };
        let slot = self.trend_plot.clone();
        crate::visuals::a11y::accessible_canvas("usage-trend", summary, None)
            .debug_selector(|| "usage-trend".into())
            .relative()
            .w_full()
            .h(px(HEIGHT))
            .child(self.trend_plot.layout_probe())
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| trend.paint(bounds, window, cx),
                )
                .size_full(),
            )
            .when(blank, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(LEFT))
                        .right_0()
                        .top(px((TOP + BOTTOM) / 2. - 9.))
                        .flex()
                        .justify_center()
                        .text_size(px(12.))
                        .text_color(content(0.45))
                        .child(empty_text),
                )
            })
            .children(readout)
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let Some(bounds) = slot.get() else { return };
                let x = (event.position.x - bounds.origin.x).as_f32();
                let y = (event.position.y - bounds.origin.y).as_f32();
                let width = bounds.size.width.as_f32().max(160.);
                let inside = (TOP..=HEIGHT).contains(&y) && (LEFT..=width - 4.).contains(&x);
                let next = inside.then(|| {
                    let band = (width - 4. - LEFT) / count.max(1) as f32;
                    (((x - LEFT) / band).floor().max(0.) as usize).min(count.saturating_sub(1))
                });
                if next != this.hover.trend {
                    this.hover.trend = next;
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !hovered && this.hover.trend.take().is_some() {
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    /// Calendar: hours in a row, a week of days, a month by week, or a year of
    /// GitHub-style week columns.
    fn heatmap(&self, mut samples: Vec<Sample>, emphasis: bool, format: Format) -> AnyElement {
        let metric = self.metric;
        let peak = samples.iter().filter_map(|s| s.value).fold(0., f64::max);
        if emphasis {
            for sample in &mut samples {
                sample.value = sample.part;
            }
        }
        let levels: Vec<_> = samples
            .iter()
            .map(|sample| {
                sample.value.map(|value| {
                    let intensity = if metric == Metric::Cache {
                        value / 100.
                    } else if peak > 0. {
                        value.max(0.).ln_1p() / peak.ln_1p()
                    } else {
                        0.
                    };
                    ((4. * intensity).ceil() as i32).clamp(0, 4) as usize
                })
            })
            .collect();
        let year = self.range == Range::Year;
        let month = self.range == Range::Month;
        let cell_height = if year { 12. } else { 20. };
        let cell_min = if year { 9. } else { 12. };
        let title = |sample: &Sample| {
            format!(
                "{} · {}",
                sample.time,
                sample
                    .value
                    .map(|v| metric_text(format, metric, v, false))
                    .unwrap_or_else(|| tr("No data").into())
            )
        };
        // Keep each accessible tooltip target in the original flex layout.
        // Prepaint records the real rectangles, including the year's scroll offset.
        let cells = Rc::new(RefCell::new(vec![Bounds::default(); samples.len()]));
        let cell = |index: usize, sample: &Sample| {
            let cells = cells.clone();
            let label = title(sample);
            div()
                .id(SharedString::from(format!("usage-cell-{index}")))
                .role(Role::Image)
                .aria_label(label.clone())
                .tip(label)
                .debug_selector(move || format!("usage-cell-{index}"))
                .h(px(cell_height))
                .min_w(px(cell_min))
                .when(month, |d| d.flex_1())
                .when(!month, |d| d.w_full().flex_shrink_0())
                .child(
                    canvas(
                        move |bounds, _, _| cells.borrow_mut()[index] = bounds,
                        |_, _, _, _| {},
                    )
                    .size_full(),
                )
                .into_any_element()
        };
        let axis = |text: String| {
            div()
                .whitespace_nowrap()
                .text_size(px(10.))
                .line_height(px(10.))
                .text_color(content(0.45))
                .child(text)
        };
        let weekday_name = |day: u32| {
            // 2024-01-07 was a Sunday.
            format.weekday(
                chrono::NaiveDate::from_ymd_opt(2024, 1, 7 + day)
                    .unwrap()
                    .and_hms_opt(12, 0, 0)
                    .unwrap(),
            )
        };
        let offset = samples
            .first()
            .map(|s| local(s.at).weekday().num_days_from_sunday() as usize)
            .unwrap_or(0);
        let grid: AnyElement = if year {
            let weeks = (samples.len() + offset).div_ceil(7);
            let mut columns = Vec::new();
            for week in 0..weeks {
                let mut label = None;
                let mut cells = Vec::new();
                for day in 0..7 {
                    let slot = week * 7 + day;
                    match slot
                        .checked_sub(offset)
                        .and_then(|i| samples.get(i).map(|s| (i, s)))
                    {
                        Some((i, sample)) => {
                            let date = local(sample.at);
                            if (date.day() == 1 || (i == 0 && date.day() <= 7)) && week < weeks - 1
                            {
                                label = Some(format.month(date));
                            }
                            cells.push(cell(i, sample));
                        }
                        None => cells.push(
                            div()
                                .h(px(cell_height))
                                .min_w(px(cell_min))
                                .flex_shrink_0()
                                .into_any_element(),
                        ),
                    }
                }
                columns.push(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(cell_min))
                        .gap(px(heatmap::GAP))
                        .child(
                            div()
                                .h(px(18.))
                                .flex()
                                .items_center()
                                .children(label.map(axis)),
                        )
                        .children(cells)
                        .into_any_element(),
                );
            }
            let names = div()
                .flex()
                .flex_col()
                .gap(px(heatmap::GAP))
                .pr(px(6.))
                .child(div().h(px(18.)))
                .children((0..7).map(|day| {
                    div()
                        .h(px(cell_height))
                        .flex()
                        .items_center()
                        .children((day % 2 == 1).then(|| axis(weekday_name(day))))
                }));
            div()
                .flex()
                .gap(px(heatmap::GAP))
                .child(names)
                .children(columns)
                .into_any_element()
        } else if month {
            let weeks = (samples.len() + offset).div_ceil(7);
            let header = div()
                .flex()
                .gap(px(heatmap::GAP))
                .child(div().w(px(36.)).flex_shrink_0())
                .children((0..7).map(|day| {
                    div()
                        .flex_1()
                        .min_w(px(cell_min))
                        .h(px(18.))
                        .flex()
                        .items_center()
                        .child(axis(weekday_name(day)))
                }));
            let rows = (0..weeks).map(|week| {
                let mut label = None;
                let cells: Vec<AnyElement> = (0..7)
                    .map(|day| {
                        let slot = week * 7 + day;
                        match slot
                            .checked_sub(offset)
                            .and_then(|i| samples.get(i).map(|s| (i, s)))
                        {
                            Some((i, sample)) => {
                                if i == 0 || day == 0 {
                                    label = Some(format.day(local(sample.at)));
                                }
                                cell(i, sample)
                            }
                            None => div()
                                .h(px(cell_height))
                                .min_w(px(cell_min))
                                .flex_1()
                                .into_any_element(),
                        }
                    })
                    .collect();
                div()
                    .flex()
                    .gap(px(heatmap::GAP))
                    .child(
                        div()
                            .w(px(36.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .children(label.map(axis)),
                    )
                    .children(cells)
            });
            div()
                .flex()
                .flex_col()
                .gap(px(heatmap::GAP))
                .child(header)
                .children(rows)
                .into_any_element()
        } else {
            let hourly = self.range.hourly();
            div()
                .flex()
                .gap(px(heatmap::GAP))
                .children(samples.iter().enumerate().map(|(i, sample)| {
                    let at = local(sample.at);
                    let label = if hourly {
                        (i % 4 == 0).then(|| format.clock(at))
                    } else {
                        Some(format.weekday(at))
                    };
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(cell_min))
                        .gap(px(heatmap::GAP))
                        .child(
                            div()
                                .h(px(18.))
                                .flex()
                                .items_center()
                                .children(label.map(axis)),
                        )
                        .child(cell(i, sample))
                }))
                .into_any_element()
        };
        let slot = move |i: usize| if year || month { offset + i } else { i * 7 };
        let layer = canvas(
            |bounds, w, _| w.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
            move |_, hitbox, w, cx| {
                let targets = cells.clone();
                let frame = heatmap::frame(w, cx, hitbox, move |position| {
                    targets
                        .borrow()
                        .iter()
                        .position(|b| b.dilate(px(heatmap::GAP / 2.)).contains(&position))
                        .map(slot)
                });
                for (i, base) in cells.borrow().iter().copied().enumerate() {
                    paint_bucket(w, metric, levels[i], base, Some((&frame, slot(i))));
                }
            },
        )
        .absolute()
        .inset_0()
        .size_full();
        let grid = hoverable(format!("usage-heatmap-{}", self.range.id()).into())
            .relative()
            .when(year, |d| {
                d.min_w(px(42.
                    + (samples.len() + offset).div_ceil(7) as f32
                        * (cell_min + heatmap::GAP)))
            })
            .p(px(heatmap::GAP))
            .child(grid)
            .child(layer);
        let grid = if year {
            div()
                .id("usage-heatmap-scroll")
                .overflow_x_scroll()
                .pb_1()
                .child(grid)
                .into_any_element()
        } else {
            grid.into_any_element()
        };
        let missing = samples.iter().any(|s| s.value.is_none());
        let legend = div()
            .mt(px(10.))
            .flex()
            .items_center()
            .justify_end()
            .gap_1()
            .text_size(px(10.))
            .text_color(content(0.45))
            .child(div().pr(px(2.)).child(tr("Less")))
            .children((0..=4).map(move |level| {
                canvas(
                    |_, _, _| {},
                    move |bounds, _, w, _| paint_bucket(w, metric, Some(level), bounds, None),
                )
                .size(px(10.))
            }))
            .child(div().pl(px(2.)).child(tr("More")))
            .when(missing, |d| {
                d.child(
                    div()
                        .ml_2()
                        .size(px(10.))
                        .rounded(px(3.))
                        .border_1()
                        .border_dashed()
                        .border_color(content(0.2)),
                )
                .child(tr("No data"))
            });
        div()
            .debug_selector(|| "usage-heatmap".into())
            .child(grid)
            .child(legend)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};
    use serde_json::json;

    #[test]
    fn curve_tangents_flatten_extrema_and_limit_steep_transitions() {
        assert_eq!(tangent(Some(2.), 8., Some(1.)), 0.);
        assert_eq!(tangent(Some(4.), 0., Some(8.)), 0.);
        assert_eq!(tangent(Some(0.), 1., Some(90.)), 1.);
        assert_eq!(tangent(Some(90.), 1., Some(0.)), -1.);
        assert_eq!(tangent(None, 3., None), 0.);
    }

    #[gpui::test]
    fn split_uses_each_models_buckets_and_preserves_missing_rates(cx: &mut TestAppContext) {
        let page = cx.new(UsageStats::new);
        page.update(cx, |page, _| {
            let at = stats::range_start(&Local, page.end, Range::Day);
            let buckets = stats::activity_buckets(&Local, at, Range::Day);
            let turn = |id: &str, metrics| {
                stats::UsageTurn::from_json(&json!({
                    "id": id, "at": at, "provider": "codex", "model": id, "metrics": metrics,
                }))
                .unwrap()
            };
            page.rows = Some(std::sync::Arc::new(vec![
                turn("a", json!({"inputTokens":30, "cacheReadTokens":10})),
                turn("b", json!({"inputTokens":90})),
            ]));
            page.chart = ChartMode::ByModel;
            page.recompute();
            let samples = page.samples(&buckets, page.format());
            let curves = page.curves(&samples, None);
            assert_eq!(curves.len(), 2);
            assert_eq!(curves[0].values[0], Some(30.));
            assert_eq!(curves[1].values[0], Some(90.));
            assert_eq!(samples[0].value, Some(120.));
            page.metric = Metric::Cache;
            let samples = page.samples(&buckets, page.format());
            let curves = page.curves(&samples, Some(&page.figures.summary.models[0].key));
            assert!(curves[0].muted && !curves[1].muted);
            assert!(curves[0].values.iter().all(Option::is_none));
            assert!(curves[1].values[0].is_some());
            assert_eq!(curves[1].values[1], None);
        });
    }

    #[test]
    fn usage_trend_summary_reports_totals_peaks_latest_and_blank_state() {
        let format = Format::new(natsu_core::i18n::Locale::En);
        let blank = usage_trend_summary(
            Metric::Cost,
            &[],
            format,
            true,
            "No priced turns in this period.",
        );
        assert_eq!(blank, "Turn cost. No priced turns in this period.");

        let samples = vec![
            Sample {
                at: 1,
                time: "Dec 1".into(),
                value: Some(1_000.),
                part: None,
            },
            Sample {
                at: 2,
                time: "Dec 2".into(),
                value: Some(4_500.),
                part: None,
            },
            Sample {
                at: 3,
                time: "Dec 3".into(),
                value: Some(2_000.),
                part: None,
            },
        ];
        let tokens = usage_trend_summary(
            Metric::Input,
            &samples,
            format,
            false,
            "No saved turns with token usage in this period.",
        );
        assert!(tokens.contains("Input tokens"));
        assert!(tokens.contains("from Dec 1 to Dec 3"));
        assert!(tokens.contains("Total 7.5K"));
        assert!(tokens.contains("Peak 4.5K (Dec 2)"));
        assert!(tokens.contains("Latest 2K"));

        // Non-stacked rate metric omits Total and reports Peak + Latest.
        let rates = vec![
            Sample {
                at: 1,
                time: "Dec 1".into(),
                value: Some(40.),
                part: None,
            },
            Sample {
                at: 2,
                time: "Dec 2".into(),
                value: Some(85.),
                part: None,
            },
        ];
        let cache = usage_trend_summary(Metric::Cache, &rates, format, false, "No data");
        assert!(cache.contains("Cache hit rate"));
        assert!(!cache.contains("Total "));
        assert!(cache.contains("Peak 85% (Dec 2)"));
        assert!(cache.contains("Latest 85%"));
    }
}
