//! UsageFrontier.tsx: output speed against the expense of each unit of output.
use super::UsageStats;
use crate::{
    settings::charts::{
        Align, Choice, empty, measure, paint_text, paint_tick, provider_title, section, segmented,
        tooltip, tooltip_row,
    },
    theme::*,
};
use gpui::{
    AnyElement, App, Bounds, Context, FontWeight, MouseMoveEvent, PathBuilder, Pixels, Role,
    SharedString, Window, canvas, div, fill, point, prelude::*, px, size,
};
use natsu_core::{
    i18n::{tr, tr_fmt},
    usage::statistics::{
        self as stats, Expense, Format, FrontierPoint, ModelEfficiency, Scale, Status,
    },
};
use std::{cell::RefCell, rc::Rc};

const LEFT: f32 = 44.;
const TOP: f32 = 30.;
const BOTTOM: f32 = 238.;
const HEIGHT: f32 = 276.;
/// The pointer's reach around a point, as the SVG's 14px hit circle.
const REACH: f32 = 14.;

#[derive(Clone, Copy)]
struct Box2 {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}
fn overlaps(a: Box2, b: Box2) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

/// Puts each name beside its point where it touches no mark or other name. A
/// name with nowhere to go is left out; the tooltip and the model table have it.
fn place_labels(
    points: &[(f32, f32, f32, bool)],
    bounds: Box2,
    marks: &[Box2],
) -> Vec<Option<Box2>> {
    let dots: Vec<Box2> = points
        .iter()
        .map(|&(x, y, _, _)| Box2 {
            x: x - 7.,
            y: y - 7.,
            w: 14.,
            h: 14.,
        })
        .collect();
    let mut taken = marks.to_vec();
    let mut placed = vec![None; points.len()];
    let mut order: Vec<usize> = (0..points.len()).collect();
    order.sort_by_key(|&i| !points[i].3);
    for i in order {
        let (x, y, w, _) = points[i];
        let h = 16.;
        let found = [
            (x + 10., y - h / 2.),
            (x - 10. - w, y - h / 2.),
            (x + 7., y - 7. - h),
            (x - 7. - w, y - 7. - h),
            (x + 7., y + 7.),
            (x - 7. - w, y + 7.),
        ]
        .into_iter()
        .map(|(x, y)| Box2 { x, y, w, h })
        .find(|candidate| {
            candidate.x >= bounds.x
                && candidate.x + candidate.w <= bounds.x + bounds.w
                && candidate.y >= bounds.y
                && candidate.y + candidate.h <= bounds.y + bounds.h
                && !taken.iter().any(|other| overlaps(*candidate, *other))
                && !dots
                    .iter()
                    .enumerate()
                    .any(|(n, dot)| n != i && overlaps(*candidate, *dot))
        });
        if let Some(found) = found {
            taken.push(found);
            placed[i] = Some(found);
        }
    }
    placed
}

/// Widens a domain that spans less than 1.6x, so small gaps are not drawn large.
fn domain(low: f64, high: f64) -> (f64, f64) {
    let pad = 1.12f64.max((1.6 / (high / low)).sqrt());
    (low / pad, high * pad)
}

fn expense_text(format: Format, expense: Expense, value: f64) -> String {
    match expense {
        Expense::Cost => format.usd_fine(value),
        Expense::Load => format.number(value),
    }
}

struct Plot {
    points: Vec<FrontierPoint>,
    expense: Expense,
    actual_cost: bool,
    format: Format,
    active: Option<String>,
    selected: Option<String>,
    /// Where each point was drawn, relative to the plot, for the pointer.
    marks: Rc<RefCell<Vec<(String, f32, f32)>>>,
}

impl Plot {
    fn scales(&self) -> (Scale, Scale) {
        let each = |pick: fn(&FrontierPoint) -> f64| -> Vec<f64> {
            if self.points.is_empty() {
                vec![1.]
            } else {
                self.points.iter().map(pick).collect()
            }
        };
        let min = |v: Vec<f64>| v.into_iter().fold(f64::INFINITY, f64::min);
        let max = |v: Vec<f64>| v.into_iter().fold(f64::NEG_INFINITY, f64::max);
        let (low, high) = domain(
            min(each(|p| p.point.speed_low)),
            max(each(|p| p.point.speed_high)),
        );
        let ys = stats::linear_scale(low, high, 4);
        let (low, high) = domain(min(each(|p| p.expense)), max(each(|p| p.expense)));
        let xs = stats::positive_scale(low, high);
        (xs, ys)
    }

    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let origin = bounds.origin;
        let width = bounds.size.width.as_f32().max(160.);
        let right = width - 12.;
        let (xs, ys) = self.scales();
        let x = |v: f64| LEFT + xs.at(v) as f32 * (right - LEFT);
        let y = |v: f64| BOTTOM - ys.at(v) as f32 * (BOTTOM - TOP);
        let at = |x: f32, y: f32| origin + point(px(x), px(y));
        let muted = content(0.45);
        paint_text(
            tr("Output speed (tokens/s)"),
            at(0., 12.),
            Align::Start,
            10.,
            muted,
            window,
            cx,
        );
        paint_text(
            if self.expense == Expense::Cost {
                if self.actual_cost {
                    tr("Actual cost per 1K output tokens (USD)")
                } else {
                    tr("Cost per 1K output tokens (USD)")
                }
            } else {
                tr("Input tokens read per output token")
            },
            at(right, HEIGHT - 8.),
            Align::End,
            10.,
            muted,
            window,
            cx,
        );
        for &value in &ys.ticks {
            paint_tick(
                origin,
                LEFT,
                right,
                y(value),
                value == ys.min,
                &self.format.number(value),
                window,
                cx,
            );
        }
        let every = ((52. / ((right - LEFT) / (xs.ticks.len().saturating_sub(1)).max(1) as f32))
            .ceil() as usize)
            .max(1);
        for (i, &value) in xs.ticks.iter().enumerate() {
            if i % every != 0 {
                continue;
            }
            let align = if i == 0 {
                Align::Start
            } else if i == xs.ticks.len() - 1 {
                Align::End
            } else {
                Align::Middle
            };
            paint_text(
                &expense_text(self.format, self.expense, value),
                at(x(value), BOTTOM + 15.),
                align,
                10.,
                muted,
                window,
                cx,
            );
        }
        let edge: Vec<&FrontierPoint> = self
            .points
            .iter()
            .filter(|p| p.status == Status::Frontier)
            .collect();
        // Everything below and to the right of the staircase is beaten by a
        // point on it.
        let next_x = |i: usize| edge.get(i + 1).map_or(xs.max, |p| p.expense);
        if let Some(first) = edge.first() {
            let mut area = PathBuilder::fill();
            area.move_to(at(x(first.expense), BOTTOM));
            let mut line = PathBuilder::stroke(px(1.5));
            line.move_to(at(x(first.expense), y(first.point.speed)));
            for (i, p) in edge.iter().enumerate() {
                area.line_to(at(x(p.expense), y(p.point.speed)));
                area.line_to(at(x(next_x(i)), y(p.point.speed)));
                line.line_to(at(x(p.expense), y(p.point.speed)));
                line.line_to(at(x(next_x(i)), y(p.point.speed)));
            }
            area.line_to(at(x(xs.max), BOTTOM));
            area.close();
            if let Ok(area) = area.build() {
                window.paint_path(area, content(0.035));
            }
            if let Ok(line) = line.build() {
                window.paint_path(line, crate::swarm::glacier(0.6));
            }
        }
        for p in &self.points {
            let px_ = x(p.expense);
            let (top, bottom) = (y(p.point.speed_high), y(p.point.speed_low));
            window.paint_quad(
                fill(
                    Bounds::new(at(px_ - 1., top), size(px(2.), px((bottom - top).max(0.)))),
                    if matches!(p.status, Status::Frontier | Status::Near) {
                        crate::swarm::glacier(0.4)
                    } else {
                        content(0.15)
                    },
                )
                .corner_radii(px(1.)),
            );
        }
        let mut marks = Vec::new();
        for p in &self.points {
            let (cx_, cy) = (x(p.expense), y(p.point.speed));
            marks.push((p.point.key.clone(), cx_, cy));
            if self.selected.as_deref() == Some(p.point.key.as_str()) {
                window.paint_quad(
                    fill(
                        Bounds::new(at(cx_ - 9., cy - 9.), size(px(18.), px(18.))),
                        content(0.),
                    )
                    .corner_radii(px(9.))
                    .border_widths(px(1.))
                    .border_color(content(0.65)),
                );
            }
            let r = if self.active.as_deref() == Some(p.point.key.as_str()) {
                6.5
            } else {
                5.
            };
            let (fill_color, stroke, border) = match p.status {
                Status::Sparse => (background_base(), content(0.45), 1.5),
                Status::Beaten => (content(0.4), background_base(), 2.),
                Status::Frontier | Status::Near => {
                    (crate::swarm::glacier(1.), background_base(), 2.)
                }
            };
            window.paint_quad(
                fill(
                    Bounds::new(at(cx_ - r, cy - r), size(px(2. * r), px(2. * r))),
                    fill_color,
                )
                .corner_radii(px(r))
                .border_widths(px(border))
                .border_color(stroke),
            );
        }
        let names: Vec<(f32, f32, f32, bool)> = self
            .points
            .iter()
            .map(|p| {
                (
                    x(p.expense),
                    y(p.point.speed),
                    measure(&p.point.model, 11., window) + 4.,
                    p.status == Status::Frontier,
                )
            })
            .collect();
        let mut blocked: Vec<Box2> = Vec::new();
        for (i, p) in edge.iter().enumerate() {
            let (ex, ey) = (x(p.expense), y(p.point.speed));
            blocked.push(Box2 {
                x: ex - 2.,
                y: ey,
                w: 4.,
                h: if i > 0 {
                    y(edge[i - 1].point.speed) - ey
                } else {
                    0.
                },
            });
            blocked.push(Box2 {
                x: ex,
                y: ey - 2.,
                w: x(next_x(i)) - ex,
                h: 4.,
            });
        }
        for p in &self.points {
            blocked.push(Box2 {
                x: x(p.expense) - 2.,
                y: y(p.point.speed_high),
                w: 4.,
                h: y(p.point.speed_low) - y(p.point.speed_high),
            });
        }
        let placed = place_labels(
            &names,
            Box2 {
                x: LEFT + 2.,
                y: TOP - 22.,
                w: right - LEFT,
                h: BOTTOM - TOP + 20.,
            },
            &blocked,
        );
        for (p, place) in self.points.iter().zip(placed) {
            let Some(place) = place else { continue };
            let strong = matches!(p.status, Status::Frontier | Status::Near);
            paint_text(
                &p.point.model,
                at(place.x + 2., place.y + place.h / 2.),
                Align::Start,
                11.,
                content(if strong { 0.85 } else { 0.55 }),
                window,
                cx,
            );
        }
        *self.marks.borrow_mut() = marks;
    }
}

impl UsageStats {
    fn verdict(&self, p: &FrontierPoint, expense: Expense, actual_cost: bool) -> String {
        let format = self.format();
        match (p.status, &p.rival) {
            (Status::Sparse, _) => tr("Too few timed turns to compare.").into(),
            (Status::Frontier, _) | (_, None) => {
                tr("No other model here is both faster and leaner.").into()
            }
            (Status::Near, Some(rival)) => tr_fmt(
                "Within 10% of {model} on both counts, so the two rank together.",
                &[("model", &rival.model)],
            ),
            (Status::Beaten, Some(rival)) => tr_fmt(
                "{model} is faster and leaner: {speed}× the speed at {expense}× the expense.",
                &[
                    ("model", &rival.model),
                    ("speed", &format.ratio(rival.speed / p.point.speed)),
                    (
                        "expense",
                        &format.ratio(
                            p.rival_expense_for(expense, actual_cost)
                                .unwrap_or(p.expense)
                                / p.expense,
                        ),
                    ),
                ],
            ),
        }
    }

    pub(super) fn frontier(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let format = self.format();
        let actual = self.cost_as_actual;
        let models: &[ModelEfficiency] = &self.figures.efficiency;
        let priced = models.iter().any(|m| m.cost_for(actual).is_some());
        let expense = if priced { self.expense } else { Expense::Load };
        let points = stats::efficiency_frontier_for(models, expense, actual);
        let model_count = self
            .figures
            .summary
            .models
            .iter()
            .filter(|m| m.model.is_some())
            .count();
        let missing = model_count.saturating_sub(points.len());
        let this = cx.weak_entity();
        let action = priced.then(|| {
            segmented(
                "usage-expense",
                tr("Expense"),
                &expense,
                vec![
                    Choice::text(Expense::Cost, tr("Cost")),
                    Choice::text(Expense::Load, tr("Tokens")),
                ],
                move |choice, _, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.expense = choice;
                        this.hover.point = None;
                        cx.notify();
                    });
                },
            )
        });
        let mut body = div().pb_2().pt_2();
        if points.is_empty() {
            body = body.child(empty(tr(
                "A model appears here once a turn records how fast it wrote.",
            )));
        } else {
            let dot = |color: gpui::Hsla, ring: bool| {
                div().size(px(8.)).rounded_full().map(|d| {
                    if ring {
                        d.border_1().border_color(color)
                    } else {
                        d.bg(color)
                    }
                })
            };
            let entry = |mark: gpui::Div, text: &'static str| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(mark)
                    .child(text)
            };
            let legend = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x_4()
                .gap_y_1()
                .pb_1()
                .text_size(px(11.))
                .text_color(content(0.55))
                .child(entry(
                    dot(crate::swarm::glacier(1.), false),
                    tr("On the frontier"),
                ))
                .when(points.iter().any(|p| p.status == Status::Beaten), |d| {
                    d.child(entry(dot(content(0.35), false), tr("Beaten on both")))
                })
                .when(points.iter().any(|p| p.status == Status::Sparse), |d| {
                    d.child(entry(dot(content(0.45), true), tr("Too few turns")))
                })
                .child(entry(
                    div().h(px(12.)).w(px(2.)).rounded_full().bg(content(0.25)),
                    tr("Line: speed of the middle half of turns"),
                ))
                .child(
                    div()
                        .ml_auto()
                        .text_color(content(0.45))
                        .child(tr("Upper left is better")),
                );
            let active = self
                .hover
                .point
                .clone()
                .filter(|key| points.iter().any(|p| &p.point.key == key));
            let marks: Rc<RefCell<Vec<(String, f32, f32)>>> = self.frontier_marks.clone();
            let shown = active.as_ref().and_then(|key| {
                let p = points.iter().find(|p| &p.point.key == key)?;
                let (_, x, y) = marks.borrow().iter().find(|m| &m.0 == key).cloned()?;
                Some((p.clone(), x, y))
            });
            let width = self
                .frontier_plot
                .get()
                .map(|b| b.size.width.as_f32())
                .unwrap_or(640.)
                .max(160.);
            let readout = shown.map(|(p, x, y)| {
                let rows = vec![
                    div()
                        .mb_1()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(provider_icon(&p.point.provider, 14.))
                        .child(p.point.model.clone())
                        .into_any_element(),
                    tooltip_row(
                        None,
                        tr("Output speed"),
                        tr_fmt(
                            "{value} tokens/s",
                            &[("value", &format.number(p.point.speed))],
                        ),
                    ),
                    tooltip_row(
                        None,
                        tr("Middle half of turns"),
                        format!(
                            "{} – {}",
                            format.number(p.point.speed_low),
                            format.number(p.point.speed_high)
                        ),
                    ),
                    tooltip_row(
                        None,
                        if expense == Expense::Cost {
                            if actual {
                                tr("Actual cost per 1K output")
                            } else {
                                tr("Cost per 1K output")
                            }
                        } else {
                            tr("Input per output token")
                        },
                        expense_text(format, expense, p.expense),
                    ),
                    tooltip_row(None, tr("Timed turns"), p.point.turns.to_string()),
                    div()
                        .mt(px(6.))
                        .pt(px(6.))
                        .border_t_1()
                        .border_color(content(0.1))
                        .text_color(content(0.6))
                        .child(self.verdict(&p, expense, actual))
                        .into_any_element(),
                ];
                tooltip(x, (y - 14.).min(BOTTOM - 120.), width, rows)
            });
            let summary: Vec<String> = points
                .iter()
                .map(|p| {
                    [
                        format!("{} / {}", provider_title(&p.point.provider), p.point.model),
                        tr_fmt(
                            "{value} tokens/s",
                            &[("value", &format.number(p.point.speed))],
                        ),
                        if expense == Expense::Cost {
                            tr_fmt(
                                "{value} per 1K output tokens",
                                &[("value", &expense_text(format, expense, p.expense))],
                            )
                        } else {
                            tr_fmt(
                                "{value} input tokens per output token",
                                &[("value", &expense_text(format, expense, p.expense))],
                            )
                        },
                        self.verdict(p, expense, actual),
                    ]
                    .join(" · ")
                })
                .collect();
            let plot = Plot {
                points,
                expense,
                actual_cost: actual,
                format,
                active,
                selected: self.emphasis().map(str::to_owned),
                marks: marks.clone(),
            };
            let slot = self.frontier_plot.clone();
            let hit = move |position: gpui::Point<Pixels>| {
                let bounds = slot.get()?;
                let x = (position.x - bounds.origin.x).as_f32();
                let y = (position.y - bounds.origin.y).as_f32();
                marks
                    .borrow()
                    .iter()
                    .map(|(key, mx, my)| (key, (mx - x).hypot(my - y)))
                    .filter(|(_, distance)| *distance <= REACH)
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(key, _)| key.clone())
            };
            let click = hit.clone();
            body = body.child(legend).child(
                div()
                    .id("usage-frontier-plot")
                    .debug_selector(|| "usage-frontier-plot".into())
                    .role(Role::Group)
                    .aria_label(SharedString::from(format!(
                        "{}. {}",
                        tr("Output speed against the expense of each unit of output"),
                        summary.join(". ")
                    )))
                    .relative()
                    .w_full()
                    .h(px(HEIGHT))
                    .child(self.frontier_plot.layout_probe())
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, cx| plot.paint(bounds, window, cx),
                        )
                        .size_full(),
                    )
                    .children(readout)
                    .when(self.hover.point.is_some(), |d| d.cursor_pointer())
                    .tab_index(0)
                    .focus_visible(crate::theme::focus_ring)
                    .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                        if let Some(key) = click(event.position()) {
                            this.toggle_model(&key, cx);
                        }
                    }))
                    .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                        let next = hit(event.position);
                        if next != this.hover.point {
                            this.hover.point = next;
                            cx.notify();
                        }
                    }))
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        if !hovered && this.hover.point.take().is_some() {
                            cx.notify();
                        }
                    })),
            );
        }
        if missing > 0 {
            body = body.child(
                div()
                    .pt_2()
                    .text_size(px(11.))
                    .text_color(content(0.45))
                    .child(if expense == Expense::Cost {
                        tr_fmt(
                            "Models left out for lack of a cost or timed turns: {count}",
                            &[("count", &missing)],
                        )
                    } else {
                        tr_fmt(
                            "Models left out for lack of timed turns: {count}",
                            &[("count", &missing)],
                        )
                    }),
            );
        }
        section(
            "usage-frontier",
            tr("Efficiency frontier"),
            Some(tr("Output speed against what each unit of output takes, so the size of the task cancels out. No other model is both faster and leaner than one on the frontier. The rest have to earn their place on quality, which usage data cannot measure. Speed counts only the time the model was writing.").into()),
            action,
            vec![body.into_any_element()],
        )
    }
}
