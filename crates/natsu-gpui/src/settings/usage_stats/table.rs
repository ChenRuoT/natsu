//! StatisticsPage.tsx's Model usage card: the table and its rate editor.
use super::{
    UsageStats,
    widgets::{provider_title, section},
};
use crate::{swarm::Tip, theme::*};
use gpui::{AnyElement, Context, FontWeight, Role, SharedString, div, prelude::*, px, relative};
use natsu_core::i18n::{tr, tr_fmt};

/// Column widths; the model column takes the rest.
const NUMBER: f32 = 64.;
const SHARE: f32 = 148.;
const SPEED: f32 = 64.;
const COST: f32 = 72.;

impl UsageStats {
    pub(super) fn model_usage(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let format = self.format();
        let summary = &self.figures.summary;
        let total = summary.total;
        let ranked = summary.ranked();
        // The speed column gives way first; the frontier below carries the figure.
        let narrow = self.narrow();
        let description = (!ranked.is_empty()).then(|| {
            let mut text = tr("Select a model to pick it out in the chart above.").to_owned();
            if total.priced > 0 {
                text.push(' ');
                text.push_str(&tr_fmt(
                    "Reported {reported} · Estimated {estimated}",
                    &[
                        ("reported", &format.money(total.reported)),
                        ("estimated", &format.money(total.estimated)),
                    ],
                ));
            }
            SharedString::from(text)
        });
        if ranked.is_empty() {
            return section(
                "model-usage",
                tr("Model usage"),
                description,
                None,
                vec![
                    div()
                        .px_4()
                        .py_8()
                        .flex()
                        .justify_center()
                        .text_size(px(12.))
                        .text_color(content(0.45))
                        .child(tr("No saved turns with token usage in this period."))
                        .into_any_element(),
                ],
            );
        }
        let emphasis = self.emphasis().map(str::to_owned);
        let tokens = total.tokens();
        let heading = |text: &'static str, width: Option<f32>, left: bool| {
            div()
                .px_2()
                .whitespace_nowrap()
                .map(|d| match width {
                    Some(width) => d.w(px(width)).flex_shrink_0(),
                    None => d.flex_1().min_w_0(),
                })
                .when(!left, |d| d.flex().justify_end())
                .child(text)
        };
        let header = div()
            .flex()
            .items_center()
            .pl_2()
            .pr_2()
            .pt(px(10.))
            .pb_2()
            .text_size(px(11.))
            .text_color(content(0.45))
            .child(heading(tr("Model"), None, true))
            .child(heading(tr("Turns"), Some(NUMBER), false))
            .child(heading(tr("Input"), Some(NUMBER), false))
            .child(heading(tr("Output"), Some(NUMBER), false))
            .child(heading(tr("Token share"), Some(SHARE), true))
            .when(!narrow, |d| {
                d.child(heading(tr("tokens/s"), Some(SPEED), false))
            })
            .child(heading(tr("Cost"), Some(COST), false));
        let rows: Vec<AnyElement> = ranked
            .iter()
            .enumerate()
            .map(|(index, usage)| {
                let key = usage.key.clone();
                let m = usage.totals;
                let share = if tokens > 0. {
                    100. * m.tokens() / tokens
                } else {
                    0.
                };
                let pace = self.figures.efficiency.iter().find(|e| e.key == usage.key);
                let selected = emphasis.as_deref() == Some(usage.key.as_str());
                let number = |column: &str, text: String, tip: Option<String>| {
                    div()
                        .id(SharedString::from(format!("usage-cell-{index}-{column}")))
                        .w(px(NUMBER))
                        .flex_shrink_0()
                        .px_2()
                        .flex()
                        .justify_end()
                        .whitespace_nowrap()
                        .map(|d| match tip {
                            Some(tip) => d.tip(tip),
                            None => d,
                        })
                        .child(text)
                };
                let model_name = usage
                    .model
                    .clone()
                    .map(SharedString::from)
                    .unwrap_or_else(|| tr("Unrecorded model").into());
                div()
                    .id(SharedString::from(format!("usage-model-{index}")))
                    .debug_selector(move || format!("usage-model-{index}"))
                    .role(Role::Button)
                    .aria_label(model_name.clone())
                    .aria_toggled(if selected {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .tip(tr("Show this model in the chart"))
                    .flex()
                    .items_center()
                    .px_2()
                    .py(px(10.))
                    .border_t_1()
                    .border_color(content(0.05))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .map(|d| {
                        if selected {
                            d.bg(content(0.08))
                        } else {
                            d.hover(|s| s.bg(content(0.03)))
                        }
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px_2()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .size(px(28.))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_lg()
                                    .border_1()
                                    .map(|d| {
                                        if selected {
                                            d.bg(crate::swarm::glacier(0.2))
                                                .border_color(crate::swarm::glacier(0.4))
                                        } else {
                                            d.bg(content(0.05)).border_color(content(0.06))
                                        }
                                    })
                                    .child(provider_icon(&usage.provider, 14.)),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(content(1.))
                                            .child(model_name),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(content(0.45))
                                            .child(provider_title(&usage.provider)),
                                    ),
                            ),
                    )
                    .child(number("turns", m.turns.to_string(), None))
                    .child(number(
                        "input",
                        format.compact(m.input),
                        Some(format.number(m.input.round())),
                    ))
                    .child(number(
                        "output",
                        format.compact(m.output),
                        Some(format.number(m.output.round())),
                    ))
                    .child(
                        div()
                            .w(px(SHARE))
                            .flex_shrink_0()
                            .px_2()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .id(SharedString::from(format!("usage-share-{index}")))
                                    .role(Role::ProgressIndicator)
                                    .aria_label(tr("Token share"))
                                    .flex_1()
                                    .h(px(6.))
                                    .rounded_full()
                                    .bg(content(0.1))
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .h_full()
                                            .w(relative((share / 100.).clamp(0., 1.) as f32))
                                            .rounded_full()
                                            .bg(crate::swarm::glacier(1.)),
                                    ),
                            )
                            .child(
                                div()
                                    .w(px(44.))
                                    .flex_shrink_0()
                                    .flex()
                                    .justify_end()
                                    .text_color(content(0.7))
                                    .child(format!("{share:.1}%")),
                            ),
                    )
                    .when(!narrow, |d| {
                        d.child(
                            div()
                                .w(px(SPEED))
                                .flex_shrink_0()
                                .px_2()
                                .flex()
                                .justify_end()
                                .whitespace_nowrap()
                                .text_color(content(0.7))
                                .child(
                                    pace.map(|p| format.speed(p.speed))
                                        .unwrap_or_else(|| "—".into()),
                                ),
                        )
                    })
                    .child(
                        div()
                            .w(px(COST))
                            .flex_shrink_0()
                            .px_2()
                            .flex()
                            .justify_end()
                            .whitespace_nowrap()
                            .child(
                                m.cost()
                                    .map(|c| format.money(c))
                                    .unwrap_or_else(|| "—".into()),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected =
                            (this.emphasis() != Some(key.as_str())).then(|| key.clone());
                        this.hover.trend = None;
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        let table = div()
            .id("usage-model-table")
            .overflow_x_scroll()
            .child(div().min_w(px(480.)).child(header).children(rows));
        let rates = self.rate_editor(cx);
        section(
            "model-usage",
            tr("Model usage"),
            description,
            None,
            vec![table.into_any_element(), rates],
        )
    }

    fn rate_editor(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let open = self.rates_open;
        let toggle = div()
            .id("usage-rates-toggle")
            .debug_selector(|| "usage-rates-toggle".into())
            .role(Role::Button)
            .aria_label(tr("Estimate missing costs"))
            .aria_expanded(open)
            .flex()
            .w_full()
            .items_center()
            .gap_2()
            .px_4()
            .py(px(10.))
            .cursor_pointer()
            .text_size(px(12.))
            .text_color(content(0.6))
            .hover(|s| s.text_color(content(1.)))
            .child(icon(
                if open {
                    "chevron-down"
                } else {
                    "chevron-right"
                },
                14.,
            ))
            .child(tr("Estimate missing costs"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.rates_open = !this.rates_open;
                cx.notify();
            }));
        let body = open.then(|| {
            let models: Vec<(String, String, String)> = self
                .figures
                .summary
                .ranked()
                .iter()
                .filter_map(|m| {
                    m.model
                        .clone()
                        .map(|model| (m.key.clone(), m.provider.clone(), model))
                })
                .collect();
            let field = |this: &Self, key: &str, input: bool| {
                let label = if input { tr("input") } else { tr("output") };
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_color(content(0.45))
                    .child(label)
                    .children(this.fields.get(&(key.to_owned(), input)).map(|field| {
                        div()
                            .w(px(80.))
                            .h(px(26.))
                            .px_2()
                            .flex()
                            .items_center()
                            .rounded_md()
                            .border_1()
                            .border_color(content(0.1))
                            .text_color(content(1.))
                            .child(field.clone())
                    }))
            };
            div()
                .px_4()
                .pb(px(14.))
                .child(
                    div()
                        .max_w(px(672.))
                        .pb_3()
                        .text_size(px(12.))
                        .line_height(px(super::widgets::RELAXED_12))
                        .text_color(content(0.45))
                        .child(tr(
                            "Enter blended USD rates per million tokens. The input rate includes cached tokens. Estimates apply to turns without a reported cost.",
                        )),
                )
                .child(div().flex().flex_col().gap_2().children(models.iter().map(
                    |(key, provider, model)| {
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_x_4()
                            .gap_y(px(6.))
                            .text_size(px(12.))
                            .child(
                                div()
                                    .min_w(px(160.))
                                    .flex_1()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .text_color(content(0.8))
                                    .child(provider_icon(provider, 14.))
                                    .child(model.clone()),
                            )
                            .child(field(self, key, true))
                            .child(field(self, key, false))
                    },
                )))
                .when(self.storage_error, |d| {
                    d.child(
                        div()
                            .id("usage-rates-error")
                            .role(Role::Alert)
                            .pt_2()
                            .text_size(px(12.))
                            .child(tr("Rates apply for this view. Local storage is unavailable.")),
                    )
                })
        });
        div()
            .border_t_1()
            .border_color(content(0.05))
            .child(toggle)
            .children(body)
            .into_any_element()
    }
}
