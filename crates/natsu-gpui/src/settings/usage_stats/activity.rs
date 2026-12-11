//! UsageActivityChart.tsx: columns for an amount that adds up, a line for a
//! rate, or a calendar heatmap.
use super::{
    ChartMode, UsageStats, metric_accent, metric_label,
    widgets::{self, Align, Choice, paint_text, segmented, tooltip, tooltip_row},
};
use crate::{swarm::Tip, theme::*};
use chrono::{Datelike, Local, NaiveDateTime, TimeZone};
use gpui::{
    AnyElement, Bounds, Corners, Hsla, MouseMoveEvent, PathBuilder, Pixels, Role, SharedString,
    Window, canvas, div, fill, point, prelude::*, px, size,
};
use natsu_core::{
    i18n::{tr, tr_fmt},
    usage::statistics::{self as stats, Format, Metric, Range, Scale},
};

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
        Metric::Cost if axis => format.usd_axis(value),
        Metric::Cost => format.money(value),
        Metric::Input | Metric::Output => format.compact(value),
    }
}

#[derive(Clone)]
struct Sample {
    at: i64,
    time: String,
    value: Option<f64>,
    /// The emphasised model's part of `value`.
    part: Option<f64>,
    models: Vec<(String, f64)>,
}

/// Columns, or a line, with their ticks: what the canvas paints.
struct Trend {
    samples: Vec<Sample>,
    scale: Scale,
    ticks: Vec<(f64, String)>,
    labels: Vec<(usize, String)>,
    stacked: bool,
    emphasis: bool,
    hover: Option<usize>,
    accent: Hsla,
}

fn rounded_column(bounds: Bounds<Pixels>, radius: f32, color: Hsla, window: &mut Window) {
    window.paint_quad(fill(bounds, color).corner_radii(Corners {
        top_left: px(radius),
        top_right: px(radius),
        bottom_left: px(0.),
        bottom_right: px(0.),
    }));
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
        let blank = self.samples.iter().all(|s| s.value.is_none_or(|v| v == 0.));
        let ticks: Vec<&(f64, String)> = if blank {
            self.ticks.iter().take(1).collect()
        } else {
            self.ticks.iter().collect()
        };
        for (value, text) in ticks {
            let line_y = y(*value);
            let color = if *value == self.scale.min {
                content(0.15)
            } else {
                content(0.08)
            };
            window.paint_quad(fill(
                Bounds::new(at(LEFT, line_y - 0.5), size(px(right - LEFT), px(1.))),
                color,
            ));
            paint_text(
                text,
                at(LEFT - 8., line_y),
                Align::End,
                10.,
                content(0.45),
                window,
                cx,
            );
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
        let drawn: Vec<Option<f64>> = self
            .samples
            .iter()
            .map(|s| if self.emphasis { s.part } else { s.value })
            .collect();
        let column = |i: usize, v: f64| {
            let h = (BOTTOM - y(v)).max(if v > 0. { 1.5 } else { 0. });
            let radius = 3f32.min(bar / 2.).min(h);
            (
                Bounds::new(at(x(i) - bar / 2., BOTTOM - h), size(px(bar), px(h))),
                radius,
            )
        };
        if self.stacked {
            for (i, sample) in self.samples.iter().enumerate() {
                if self.emphasis
                    && let Some(value) = sample.value.filter(|v| *v > 0.)
                {
                    let (bounds, radius) = column(i, value);
                    rounded_column(bounds, radius, content(0.15), window);
                }
                if let Some(value) = drawn[i].filter(|v| *v > 0.) {
                    let (bounds, radius) = column(i, value);
                    rounded_column(bounds, radius, self.accent, window);
                }
            }
        } else {
            let mut path = PathBuilder::stroke(px(2.));
            let mut any = false;
            for (i, value) in drawn.iter().enumerate() {
                let Some(value) = value else { continue };
                let p = at(x(i), y(*value));
                if i == 0 || drawn[i - 1].is_none() {
                    path.move_to(p);
                } else {
                    path.line_to(p);
                    any = true;
                }
            }
            if any && let Ok(path) = path.build() {
                window.paint_path(path, self.accent);
            }
            for (i, value) in drawn.iter().enumerate() {
                let Some(value) = value else { continue };
                let isolated = (i == 0 || drawn[i - 1].is_none())
                    && drawn.get(i + 1).is_none_or(Option::is_none);
                if self.samples.len() > 31 && self.hover != Some(i) && !isolated {
                    continue;
                }
                let r = if self.hover == Some(i) { 5. } else { 4. };
                let center = at(x(i), y(*value));
                window.paint_quad(
                    fill(
                        Bounds::new(center - point(px(r), px(r)), size(px(2. * r), px(2. * r))),
                        self.accent,
                    )
                    .corner_radii(px(r))
                    .border_widths(px(2.))
                    .border_color(background_base()),
                );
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
                let mut models: Vec<(String, f64)> = summary
                    .models
                    .iter()
                    .filter_map(|model| {
                        let bucket = model.activity.get(&at)?;
                        stats::bucket_value(Some(bucket), self.metric)
                            .filter(|v| *v != 0.)
                            .map(|value| (model.key.clone(), value))
                    })
                    .collect();
                models.sort_by(|a, b| b.1.total_cmp(&a.1));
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
                    models,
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

    pub(super) fn activity_card(&mut self, cx: &mut gpui::Context<Self>) -> AnyElement {
        let format = self.format();
        let start = stats::range_start(&Local, self.end, self.range);
        let buckets = stats::activity_buckets(&Local, start, self.range);
        let samples = self.samples(&buckets, format);
        let hourly = self.range.hourly();
        let emphasis = self.emphasis().map(str::to_owned);
        let this = cx.weak_entity();
        let style = segmented(
            "chart-style",
            tr("Chart style"),
            &self.chart,
            vec![
                Choice::text(ChartMode::Trend, tr("Trend")),
                Choice::text(ChartMode::Heatmap, tr("Heatmap")),
            ],
            move |mode, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.chart = mode;
                    cx.notify();
                });
            },
        );
        let active = self.figures.summary.activity.len();
        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .pb_3()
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
                    })
                    .when_some(emphasis.clone(), |d, key| {
                        d.child(div().px(px(6.)).child("·"))
                            .child(div().text_color(content(0.7)).child(self.model_label(&key)))
                    }),
            )
            .child(style);
        let plot = match self.chart {
            ChartMode::Heatmap => self.heatmap(samples, emphasis.is_some(), format),
            ChartMode::Trend => self.trend(samples, emphasis, format, cx),
        };
        widgets::card()
            .mt_4()
            .id("usage-activity")
            .role(Role::Region)
            .aria_label(tr("Usage activity"))
            .child(self.metric_tabs(cx))
            .child(div().px_4().pb(px(14.)).pt_3().child(header).child(plot))
            .into_any_element()
    }

    fn trend(
        &mut self,
        samples: Vec<Sample>,
        emphasis: Option<String>,
        format: Format,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let metric = self.metric;
        let peak = samples.iter().filter_map(|s| s.value).fold(0., f64::max);
        let scale = if metric == Metric::Cache {
            Scale::fixed(vec![0., 50., 100.], 0., 100.)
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
        let blank = samples.iter().all(|s| s.value.is_none_or(|v| v == 0.));
        let stacked = metric.stacked();
        let hover = self.hover.trend.filter(|i| *i < samples.len());
        let readout = hover.map(|i| {
            let sample = &samples[i];
            // A rate has no parts, so an emphasised model replaces the overall figure.
            let shown = if emphasis.is_some() && !stacked {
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
            for (key, value) in sample.models.iter().take(5) {
                let highlighted = emphasis.as_deref() == Some(key.as_str());
                rows.push(tooltip_row(
                    Some(
                        div()
                            .h(px(2.))
                            .w(px(10.))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(if highlighted {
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
            if sample.models.len() > 5 {
                rows.push(
                    div()
                        .pl(px(18.))
                        .text_color(content(0.45))
                        .child(tr_fmt(
                            "Other models: {count}",
                            &[("count", &(sample.models.len() - 5))],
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
            Metric::Cost => tr("No priced turns in this period."),
            Metric::Cache => tr("No data"),
            _ => tr("No saved turns with token usage in this period."),
        };
        let count = samples.len();
        let trend = Trend {
            samples,
            scale,
            ticks,
            labels,
            stacked,
            emphasis: emphasis.is_some(),
            hover,
            accent: metric_accent(metric, 1.),
        };
        let slot = self.trend_plot.clone();
        div()
            .id("usage-trend")
            .debug_selector(|| "usage-trend".into())
            .role(Role::Image)
            .aria_label(metric_label(metric))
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
        let accent = metric_accent(metric, 1.);
        let tone = |value: Option<f64>| -> Hsla {
            let intensity = if metric == Metric::Cache {
                value.unwrap_or(0.) / 100.
            } else {
                (value.unwrap_or(0.)).ln_1p() / (if peak > 0. { peak } else { 1. }).ln_1p()
            };
            match ((4. * intensity).ceil() as i32).clamp(0, 4) {
                0 => content(0.06),
                1 => metric_accent(metric, 0.25),
                2 => metric_accent(metric, 0.45),
                3 => metric_accent(metric, 0.7),
                _ => accent,
            }
        };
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
        let cell = |index: usize, sample: &Sample| {
            div()
                .id(SharedString::from(format!("usage-cell-{index}")))
                .role(Role::Image)
                .aria_label(title(sample))
                .tip(title(sample))
                .h(px(cell_height))
                .min_w(px(cell_min))
                .flex_1()
                .rounded(px(3.))
                .bg(tone(sample.value))
                .when(sample.value.is_none(), |d| {
                    d.border_1().border_dashed().border_color(content(0.2))
                })
                .hover(|s| s.border_1().border_color(content(0.4)))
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
                                .flex_1()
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
                        .gap(px(3.))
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
                .gap(px(3.))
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
                .id("usage-heatmap-scroll")
                .overflow_x_scroll()
                .pb_1()
                .child(div().flex().gap(px(3.)).child(names).children(columns))
                .into_any_element()
        } else if month {
            let weeks = (samples.len() + offset).div_ceil(7);
            let header = div()
                .flex()
                .gap(px(3.))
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
                    .gap(px(3.))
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
                .gap(px(3.))
                .child(header)
                .children(rows)
                .into_any_element()
        } else {
            let hourly = self.range.hourly();
            div()
                .flex()
                .gap(px(3.))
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
                        .gap(px(3.))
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
            .children(
                [None, Some(0.25), Some(0.45), Some(0.7), Some(1.)]
                    .into_iter()
                    .map(|alpha| {
                        div().size(px(10.)).rounded(px(3.)).bg(match alpha {
                            None => content(0.06),
                            Some(alpha) => metric_accent(metric, alpha),
                        })
                    }),
            )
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
