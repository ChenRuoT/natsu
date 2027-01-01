//! The one table under the chart. By provider it has a row for each quota
//! window, beside the account it belongs to; `breakdown` lists the same quotas
//! by model or by project. The quiet providers wait behind a button.
use super::{
    AccountEntry, FilterMode, Meter, PlanLimits, PlanLimitsEvent, QueryPlace, View,
    breakdown::{Figures, turns_note},
    error_text, mask_email,
    widgets::{
        account_label, duration_text, format_clock_time, group_title, pace_bar, rate_text,
        risk_ink, status_mark,
    },
};
use crate::{
    accounts::{self, resets},
    settings::{
        charts::{Choice, empty, heading, segmented},
        usage_stats::range_label,
        widgets::{primary_button, secondary_button},
    },
    swarm::Tip,
    theme::*,
};
use gpui::{
    AnyElement, Context, Div, FontWeight, Hsla, Role, SharedString, Stateful, div, prelude::*, px,
};
use natsu_core::{
    accounts as core_accounts,
    i18n::{locale, tr, tr_fmt},
    provider::Kind,
    usage::{
        self,
        forecast::{self, Risk, WindowForecast},
        statistics::{Format, Range},
    },
};

/// Column widths; the usage column takes the rest.
const PROVIDER: f32 = 196.;
const WINDOW: f32 = 128.;
const STATUS: f32 = 92.;
const RESET: f32 = 108.;
const LIMIT: f32 = 116.;
const TOKENS: f32 = 76.;
/// The height of a row with one line of text.
pub(super) const ROW: f32 = 34.;

/// A table cell of a fixed width, inset as `heading` is.
pub(super) fn cell(width: f32) -> Div {
    div().w(px(width)).flex_shrink_0().px_2()
}

pub(super) fn number(width: f32, text: String) -> Div {
    cell(width)
        .flex()
        .justify_end()
        .whitespace_nowrap()
        .text_color(content(0.85))
        .child(text)
}

/// A cell's figure over its note, as Statistics' model column.
fn two_lines(primary: String, ink: Hsla, note: Option<String>) -> Div {
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .child(
            div()
                .truncate()
                .text_size(px(12.))
                .line_height(px(17.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(ink)
                .child(primary),
        )
        .children(note.map(|note| {
            div()
                .truncate()
                .text_size(px(11.))
                .line_height(px(15.))
                .text_color(content(0.5))
                .child(note)
        }))
}

/// When the window is projected to run out, with the reason when it is not.
fn limit_text(
    w: &usage::Window,
    f: &WindowForecast,
    now: i64,
    show_remaining: bool,
) -> (String, Option<String>, bool) {
    let none = || "—".to_owned();
    if f.reset_due {
        return (none(), Some(tr("Refresh for new quota").into()), false);
    }
    if f.used_percent >= 100. {
        return (
            tr("Exhausted").into(),
            Some(tr("Until it resets").into()),
            true,
        );
    }
    if f.hits_limit_before_reset
        && let Some(eta) = f.eta_ms
    {
        return (
            duration_text(eta.saturating_sub(now)),
            Some(format_clock_time(eta, now)),
            true,
        );
    }
    if f.used_percent <= 0. {
        return (none(), Some(tr("No usage yet").into()), false);
    }
    if w.resets_at.is_none() {
        return (none(), Some(tr("No forecast").into()), false);
    }
    if !f.baseline_ready {
        return (none(), Some(tr("Collecting baseline").into()), false);
    }
    (
        tr("Lasts to reset").into(),
        f.projected_end_percent.map(|used| {
            if show_remaining {
                let left = format!("{:.0}", (100. - used).max(0.));
                tr_fmt("Projected {percent}% left", &[("percent", &left)])
            } else {
                tr_fmt(
                    "Projected {percent}%",
                    &[("percent", &format!("{used:.0}"))],
                )
            }
        }),
        false,
    )
}

/// A muted line under the rows it belongs to.
pub(super) fn block_row() -> Div {
    div()
        .px_2()
        .py(px(6.))
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x_3()
        .gap_y_1()
        .text_size(px(12.))
        .line_height(px(17.))
}

impl PlanLimits {
    pub(super) fn table(
        &mut self,
        entries: Vec<AccountEntry>,
        selected: Option<Meter>,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let bar = self.table_bar(selected.as_ref(), cx);
        let rows = if self.view == View::Providers {
            self.windows(entries, now, cx)
        } else {
            self.breakdown(&entries, selected.as_ref(), now, cx)
        };
        div()
            .id("limits-table")
            .debug_selector(|| "limits-table".into())
            .role(Role::Region)
            .aria_label(tr("Quota windows"))
            .mt_3()
            .min_w_0()
            .child(bar)
            .children(rows)
            .into_any_element()
    }

    /// What the table lists and, on the right, what it is narrowed to.
    fn table_bar(&self, selected: Option<&Meter>, cx: &mut Context<Self>) -> Div {
        let this = cx.weak_entity();
        let view = segmented(
            "limits-view",
            tr("Group usage by"),
            &self.view,
            vec![
                Choice::text(View::Providers, tr("Providers")),
                Choice::text(View::Models, tr("Models")),
                Choice::text(View::Projects, tr("Projects")),
            ],
            move |view, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.view = view;
                    this.all_rows = false;
                    cx.notify();
                });
            },
        );
        let narrowed = match (self.view, selected) {
            (View::Providers, _) => (self.filter == FilterMode::AtRisk).then(|| {
                secondary_button("limits-show-all", tr("Show all accounts"), false, false)
                    .debug_selector(|| "limits-show-all".into())
                    .child(tr("Show all accounts"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.filter = FilterMode::All;
                        cx.notify();
                    }))
                    .into_any_element()
            }),
            (_, Some(meter)) => Some(
                div()
                    .id("limits-scope")
                    .debug_selector(|| "limits-scope".into())
                    .role(Role::Button)
                    .aria_label(tr("Show every window"))
                    .tip(tr("Show every window"))
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded_md()
                    .bg(content(0.06))
                    .px_2()
                    .py(px(6.))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(content(0.85))
                    .hover(|s| s.bg(content(0.1)))
                    .child(provider_icon(meter.kind.id(), 14.))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(format!("{} · {}", meter.name, meter.title)),
                    )
                    .child(icon("x", 12.).text_color(content(0.5)))
                    .on_click(cx.listener(|this, _, _, cx| this.select(None, cx)))
                    .into_any_element(),
            ),
            (_, None) => {
                let this = cx.weak_entity();
                Some(segmented(
                    "limits-range",
                    tr("Time range"),
                    &self.range,
                    [Range::Day, Range::Week, Range::Month]
                        .into_iter()
                        .map(|range| Choice::text(range, range_label(range)))
                        .collect(),
                    move |range, _, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.range = range;
                            this.all_rows = false;
                            cx.notify();
                        });
                    },
                ))
            }
        };
        div()
            .min_h(px(30.))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_x_3()
            .gap_y_2()
            .child(view)
            .children(narrowed)
    }

    /// A row for each quota window, then the quiet providers' buttons.
    fn windows(
        &mut self,
        entries: Vec<AccountEntry>,
        now: i64,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        // Providers in `Kind::ALL` order; one with nothing to show on any of
        // its accounts is quiet.
        let mut providers: Vec<(Kind, Vec<AccountEntry>)> = Vec::new();
        for entry in entries {
            match providers.last_mut() {
                Some((kind, accounts)) if *kind == entry.kind => accounts.push(entry),
                _ => providers.push((entry.kind, vec![entry])),
            }
        }
        let (idle, mut metered): (Vec<_>, Vec<_>) = providers
            .into_iter()
            .partition(|(_, accounts)| accounts.iter().all(AccountEntry::idle));
        let at_risk = self.filter == FilterMode::AtRisk;
        if at_risk {
            for (_, accounts) in &mut metered {
                accounts.retain(|entry| entry.needs_attention);
            }
            metered.retain(|(_, accounts)| !accounts.is_empty());
        }

        let nothing = metered.is_empty();
        let stacked = self.stacked();
        let mut out = Vec::new();
        let mut row_index = 2usize;
        if nothing {
            let text = if at_risk {
                tr("No accounts are currently at risk.")
            } else {
                tr("No quota data yet. Refresh to check every provider.")
            };
            out.push(empty(text).into_any_element());
        } else if stacked {
            for (kind, accounts) in metered {
                out.push(self.provider_block(kind, accounts, now, &mut row_index, cx));
            }
        } else {
            let used = if self.show_remaining {
                tr("Remaining")
            } else {
                tr("Used")
            };
            let meter_rows: usize = metered
                .iter()
                .flat_map(|(_, accounts)| accounts.iter())
                .map(|entry| entry.meters.len())
                .sum();
            let header = div()
                .id("limits-windows-header")
                .role(Role::Row)
                .aria_row_index(1)
                .flex()
                .items_center()
                .pt(px(10.))
                .pb_2()
                .text_size(px(11.))
                .text_color(content(0.45))
                .child(heading(
                    "limits-col-provider",
                    1,
                    tr("Provider"),
                    Some(PROVIDER),
                    true,
                ))
                .child(heading(
                    "limits-col-window",
                    2,
                    tr("Window"),
                    Some(WINDOW),
                    true,
                ))
                .child(heading("limits-col-used", 3, used, None, true))
                .child(heading(
                    "limits-col-status",
                    4,
                    tr("Status"),
                    Some(STATUS),
                    true,
                ))
                .child(heading(
                    "limits-col-reset",
                    5,
                    tr("Resets in"),
                    Some(RESET),
                    true,
                ))
                .child(heading(
                    "limits-col-limit",
                    6,
                    tr("Reaches limit in"),
                    Some(LIMIT),
                    true,
                ))
                .child(heading(
                    "limits-col-tokens",
                    7,
                    tr("Tokens"),
                    Some(TOKENS),
                    false,
                ));
            let blocks: Vec<AnyElement> = metered
                .into_iter()
                .map(|(kind, accounts)| {
                    self.provider_block(kind, accounts, now, &mut row_index, cx)
                })
                .collect();
            out.push(
                div()
                    .id("limits-windows-table")
                    .role(Role::Table)
                    .aria_label(tr("Quota windows"))
                    .aria_row_count(1 + meter_rows)
                    .aria_column_count(7)
                    .child(header)
                    .children(blocks)
                    .into_any_element(),
            );
        }
        if !at_risk {
            out.extend(self.quiet_providers(idle, nothing, cx));
        }
        out
    }

    /// A provider's accounts, each a cell beside the rows of its windows.
    fn provider_block(
        &mut self,
        kind: Kind,
        accounts: Vec<AccountEntry>,
        now: i64,
        row_index: &mut usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fetching = accounts.iter().any(|a| a.state.fetching);
        let several = accounts.len() > 1;
        let stacked = self.stacked();
        div()
            .id(SharedString::from(format!("limits-provider-{}", kind.id())))
            .debug_selector(move || format!("limits-provider-{}", kind.id()))
            .role(Role::Region)
            .aria_label(kind.label())
            .min_w_0()
            .when(fetching, |d| d.opacity(0.6))
            .children(accounts.into_iter().enumerate().map(|(index, entry)| {
                let refresh = (index == 0).then(|| self.refresh_action(kind, fetching, cx));
                let account = self.account_cell(&entry, several, refresh, now, cx);
                div()
                    .border_t_1()
                    .border_color(content(0.08))
                    .flex()
                    .when(stacked, |d| d.flex_col())
                    .child(if stacked {
                        account.w_full()
                    } else {
                        account.w(px(PROVIDER))
                    })
                    .child(
                        div()
                            .min_w_0()
                            .map(|d| if stacked { d.w_full() } else { d.flex_1() })
                            .children(self.account_rows(entry, now, row_index, cx)),
                    )
            }))
            .into_any_element()
    }

    fn refresh_action(&self, kind: Kind, fetching: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let label = tr_fmt("Refresh {provider} limits", &[("provider", &kind.label())]);
        div()
            .id(SharedString::from(format!("limits-refresh-{}", kind.id())))
            .debug_selector(move || format!("limits-refresh-{}", kind.id()))
            .role(Role::Button)
            .aria_label(label.clone())
            .tip(label)
            .size(px(20.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(content(0.1)))
            .child(icon("refresh-cw", 12.).text_color(content(if fetching { 0.9 } else { 0.35 })))
            .on_click(cx.listener(move |this, _, _, cx| this.refresh_provider(kind, cx)))
    }

    /// The provider over its account, plan and email.
    fn account_cell(
        &self,
        entry: &AccountEntry,
        several: bool,
        refresh: Option<Stateful<Div>>,
        now: i64,
        cx: &mut Context<Self>,
    ) -> Div {
        let account = (entry.kind, entry.id.clone());
        let revealed = !self.mask_emails || self.revealed_emails.contains(&account);
        let email = entry.email.as_ref().map(|email| {
            div()
                .id(SharedString::from(format!(
                    "limits-email-{}-{}",
                    entry.kind.id(),
                    entry.id
                )))
                .role(Role::Button)
                .aria_label(if revealed {
                    tr("Hide account email")
                } else {
                    tr("Reveal account email")
                })
                .min_w_0()
                .truncate()
                .cursor_pointer()
                .hover(|s| s.text_color(content(0.85)))
                .child(if revealed {
                    email.clone()
                } else {
                    mask_email(email)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.revealed_emails.remove(&account) {
                        this.revealed_emails.insert(account.clone());
                    }
                    cx.notify();
                }))
        });
        let snapshot = entry.state.snapshot.as_ref();
        let stale = snapshot.is_some_and(|s| forecast::is_stale(s.updated_at, now));
        let balance = snapshot.and_then(|s| s.extra_usage_balance);
        let named: Vec<String> = several
            .then(|| entry.label.clone())
            .into_iter()
            .chain(entry.plan.clone())
            .collect();
        let note = || {
            div()
                .min_w_0()
                .flex()
                .text_size(px(11.))
                .line_height(px(15.))
                .text_color(content(0.5))
        };
        div()
            .flex_shrink_0()
            .px_2()
            .py(px(5.))
            .flex()
            .gap_2()
            .child(div().pt_px().child(provider_icon(entry.kind.id(), 16.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.))
                                    .line_height(px(17.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(content(1.))
                                    .child(entry.kind.label()),
                            )
                            .when(stale, |d| {
                                d.child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "limits-stale-{}-{}",
                                            entry.kind.id(),
                                            entry.id
                                        )))
                                        .role(Role::Image)
                                        .aria_label(tr("Stale snapshot"))
                                        .flex_shrink_0()
                                        .tip(tr("Stale snapshot"))
                                        .child(icon("clock", 11.).text_color(warning_ink())),
                                )
                            })
                            .children(refresh.map(|button| button.ml_auto())),
                    )
                    .when(!named.is_empty() || email.is_some(), |d| {
                        let gap = !named.is_empty() && email.is_some();
                        d.child(
                            note()
                                .when(!named.is_empty(), |d| {
                                    d.child(div().min_w_0().truncate().child(named.join(" · ")))
                                })
                                .when(gap, |d| {
                                    d.child(div().flex_shrink_0().px(px(4.)).child("·"))
                                })
                                .children(email),
                        )
                    })
                    .children(balance.map(|balance| {
                        note()
                            .gap(px(4.))
                            .font_features(crate::right_panel::tabular())
                            .child(tr("Extra usage balance"))
                            .child(format!("${balance:.2}"))
                    })),
            )
    }

    fn account_rows(
        &mut self,
        entry: AccountEntry,
        now: i64,
        row_index: &mut usize,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows: Vec<AnyElement> = Vec::new();
        for meter in &entry.meters {
            let current_row = *row_index;
            *row_index += 1;
            rows.push(
                self.window_row(meter, current_row, now, cx)
                    .into_any_element(),
            );
        }
        let snapshot = entry.state.snapshot.as_ref();
        let has_quota = !entry.meters.is_empty();

        if entry.kind == Kind::Claude && entry.id == core_accounts::DEFAULT {
            rows.extend(
                self.query_notice(QueryPlace::Provider, cx)
                    .map(|notice| div().p_2().child(notice).into_any_element()),
            );
        }
        if let Some(error) = &entry.state.error {
            let title = if has_quota {
                tr("Refresh failed — showing last snapshot:")
            } else if error.unavailable {
                tr("Not connected:")
            } else {
                tr("Usage unavailable:")
            };
            rows.push(
                block_row()
                    .id(SharedString::from(format!(
                        "limits-error-{}-{}",
                        entry.kind.id(),
                        entry.id
                    )))
                    .debug_selector({
                        let id = format!("limits-error-{}-{}", entry.kind.id(), entry.id);
                        move || id.clone()
                    })
                    .role(Role::Alert)
                    .text_color(warning_ink())
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .gap(px(6.))
                            .child(
                                div()
                                    .pt(px(2.))
                                    .child(icon("alert-circle", 12.).text_color(warning_ink())),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .child(format!("{title} {}", error_text(&error.message))),
                            ),
                    )
                    .into_any_element(),
            );
        } else if !has_quota {
            rows.push(
                block_row()
                    .text_color(content(0.45))
                    .child(match snapshot.and_then(|s| s.claude_auth) {
                        Some(usage::ClaudeAuth::OauthToken) => {
                            tr("Signed in with a Claude token. Refresh to read its quota.")
                        }
                        Some(auth) => tr(auth.label()),
                        None if entry.state.fetching => tr("Loading usage…"),
                        None => tr("No quota snapshot loaded yet. Click Refresh to check."),
                    })
                    .into_any_element(),
            );
        }

        rows.extend(self.cooldown_row(&entry, now, cx));
        rows.extend(self.suggestion_row(&entry, cx));
        rows.extend(self.banked_resets(&entry, cx));
        // The account's own line already divides it from the one above.
        rows.into_iter()
            .enumerate()
            .map(|(index, row)| {
                div()
                    .when(index > 0, |d| d.border_t_1().border_color(content(0.05)))
                    .child(row)
                    .into_any_element()
            })
            .collect()
    }

    fn window_row(
        &mut self,
        meter: &Meter,
        row_index: usize,
        now: i64,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (key, w, f) = (&meter.key, &meter.window, &meter.forecast);
        let title = meter.title.clone();
        let selected = self.selected.as_ref() == Some(key);
        let stacked = self.stacked();
        let shown = if self.show_remaining {
            f.remaining_percent
        } else {
            f.used_percent
        };
        let ink = if f.risk >= Risk::Watch {
            risk_ink(f.risk)
        } else {
            content(0.95)
        };
        let figure = div()
            .flex_shrink_0()
            .text_size(px(16.))
            .line_height(px(20.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(ink)
            .child(format!("{shown:.0}%"));
        let bar = div()
            .flex_1()
            .min_w_0()
            .child(pace_bar(f, self.show_remaining, 6.));
        let rate = f
            .burn_rate_per_hour
            .filter(|_| f.baseline_ready && !f.reset_due)
            .map(|rate| rate_text(rate, w.minutes));
        let note = match &meter.scope {
            Some(scope) => Some(group_title(scope).to_string()),
            None => rate,
        };
        let (tokens, tokens_tip) = match self.window_figures(meter, now, cx) {
            Figures::Uncounted => ("—".to_owned(), None),
            Figures::Loading => ("…".to_owned(), None),
            Figures::Failed(error) => ("—".to_owned(), Some(error)),
            Figures::Ready(figures) => (
                Format::new(locale()).compact(figures.total.tokens()),
                Some(turns_note(&figures.total)),
            ),
        };
        let clock = w
            .resets_at
            .filter(|at| *at > now)
            .map(|at| (duration_text(at - now), format_clock_time(at, now)));
        let (limit, limit_note, hits) = limit_text(w, f, now, self.show_remaining);

        // The stacked layout has no column heading, so the figure names its unit.
        let tokens = if stacked {
            div().child(tr_fmt("{count} tokens", &[("count", &tokens)]))
        } else {
            number(TOKENS, tokens)
        }
        .id(SharedString::from(format!(
            "limits-tokens-{}-{}-{}",
            key.provider, key.account_id, key.window_id
        )))
        .when_some(tokens_tip, |d, tip| d.tip(tip));

        let selector = format!("limits-window-{}-{}", key.provider, key.window_id);
        let label = tr_fmt(
            if selected {
                "Hide burndown curve for {window}"
            } else {
                "Show burndown curve for {window}"
            },
            &[("window", &title)],
        );
        let toggled = if selected {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        };
        let toggle = key.clone();
        let row = div()
            .id(SharedString::from(format!(
                "limits-window-{}-{}-{}",
                key.provider, key.account_id, key.window_id
            )))
            .debug_selector(move || selector.clone())
            .py(px(4.))
            .font_features(crate::right_panel::tabular())
            .text_size(px(12.))
            .cursor_pointer()
            .map(|d| {
                if selected {
                    d.bg(crate::right_panel::selection())
                } else {
                    d.hover(|s| s.bg(content(0.05)))
                }
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                let same = this.selected.as_ref() == Some(&toggle);
                this.select((!same).then(|| toggle.clone()), cx);
            }));
        if stacked {
            let reset = match &clock {
                Some((left, at)) => tr_fmt(
                    "Resets in {duration} · {time}",
                    &[("duration", left), ("time", at)],
                ),
                None if f.reset_due => tr("Reset due").into(),
                None => tr("No reset time").into(),
            };
            let limit = match f.eta_ms.filter(|_| hits && f.hits_limit_before_reset) {
                Some(eta) => Some(tr_fmt(
                    "Limit in {duration} · {time}",
                    &[
                        ("duration", &duration_text(eta.saturating_sub(now))),
                        ("time", &format_clock_time(eta, now)),
                    ],
                )),
                None if limit == "—" => limit_note,
                None => Some(limit),
            };
            row.role(Role::Button)
                .aria_label(label)
                .aria_toggled(toggled)
                .px_2()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_baseline()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(content(1.))
                                        .child(title),
                                )
                                .children(note.map(|note| {
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(11.))
                                        .text_color(content(0.5))
                                        .child(note)
                                })),
                        )
                        .child(status_mark(f))
                        .child(figure),
                )
                .child(div().flex().child(bar))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .justify_between()
                        .gap_x_3()
                        .text_size(px(11.))
                        .line_height(px(16.))
                        .text_color(content(0.55))
                        .child(reset)
                        .children(
                            limit.map(|text| div().when(hits, |d| d.text_color(ink)).child(text)),
                        )
                        .child(tokens),
                )
        } else {
            let (reset, reset_note) = match clock {
                Some((left, at)) => (left, at),
                None if f.reset_due => ("—".into(), tr("Reset due").into()),
                None => ("—".into(), tr("No reset time").into()),
            };
            let cell_key = format!("{}-{}-{}", key.provider, key.account_id, key.window_id);
            let button_toggle = key.clone();
            row.role(Role::Row)
                .aria_row_index(row_index)
                .min_h(px(41.))
                .flex()
                .items_center()
                .child(
                    cell(WINDOW)
                        .id(SharedString::from(format!("limits-cell-window-{cell_key}")))
                        .role(Role::Cell)
                        .aria_column_index(2)
                        .child(
                            div()
                                .id(SharedString::from(format!(
                                    "limits-window-toggle-{cell_key}"
                                )))
                                .role(Role::Button)
                                .aria_label(label)
                                .aria_toggled(toggled)
                                .min_w_0()
                                .child(two_lines(title.to_string(), content(1.), note))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    let same = this.selected.as_ref() == Some(&button_toggle);
                                    this.select((!same).then(|| button_toggle.clone()), cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("limits-cell-used-{cell_key}")))
                        .role(Role::Cell)
                        .aria_column_index(3)
                        .flex_1()
                        .min_w_0()
                        .px_2()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(bar)
                        .child(div().w(px(48.)).flex().justify_end().child(figure)),
                )
                .child(
                    cell(STATUS)
                        .id(SharedString::from(format!("limits-cell-status-{cell_key}")))
                        .role(Role::Cell)
                        .aria_column_index(4)
                        .child(status_mark(f)),
                )
                .child(
                    cell(RESET)
                        .id(SharedString::from(format!("limits-cell-reset-{cell_key}")))
                        .role(Role::Cell)
                        .aria_column_index(5)
                        .child(two_lines(reset, content(0.9), Some(reset_note))),
                )
                .child(
                    cell(LIMIT)
                        .id(SharedString::from(format!("limits-cell-limit-{cell_key}")))
                        .role(Role::Cell)
                        .aria_column_index(6)
                        .child(two_lines(
                            limit,
                            if hits { ink } else { content(0.7) },
                            limit_note,
                        )),
                )
                .child(tokens.role(Role::Cell).aria_column_index(7))
        }
    }

    fn cooldown_row(
        &self,
        entry: &AccountEntry,
        now: i64,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let cd = entry.cooldown.as_ref()?;
        let remaining = cd.remaining_ms(now);
        if remaining <= 0 {
            return None;
        }
        let kind = entry.kind;
        let id = entry.id.clone();
        let duration = duration_text(remaining);
        let text = match cd.reason {
            accounts::failover::FailureKind::QuotaExhausted => tr_fmt(
                "Failover cooldown (quota) · {duration}",
                &[("duration", &duration)],
            ),
            accounts::failover::FailureKind::ProviderError => tr_fmt(
                "Failover cooldown (error) · {duration}",
                &[("duration", &duration)],
            ),
        };
        Some(
            block_row()
                .child(icon("clock", 12.).text_color(warning_ink()))
                .child(div().text_color(warning_ink()).child(text))
                .child(
                    secondary_button(
                        SharedString::from(format!("limits-probe-{}-{}", kind.id(), id)),
                        tr("Probe now"),
                        false,
                        false,
                    )
                    .ml_auto()
                    .child(tr("Probe now"))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        if let Some(center) = accounts::get(cx) {
                            center.update(cx, |center, cx| {
                                center.allow_probe_for_account(kind, &id, cx);
                            });
                        }
                    })),
                )
                .into_any_element(),
        )
    }

    fn suggestion_row(&self, entry: &AccountEntry, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (suggested, status) = entry.suggestion.as_ref()?;
        let (kind, id, project) = (entry.kind, suggested.id.clone(), self.project.clone());
        let auto_on = self.auto_failover_account;
        Some(
            block_row()
                .child(
                    div()
                        .text_color(content(0.45))
                        .child(tr("Suggested fallback:")),
                )
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(content(0.95))
                        .child(account_label(suggested)),
                )
                .child(accounts::ui::status_label(status).text_size(px(11.)))
                .child(
                    secondary_button(
                        SharedString::from(format!("limits-auto-switch-{}-{}", kind.id(), id)),
                        tr("Auto-switch accounts"),
                        auto_on,
                        false,
                    )
                    .ml_auto()
                    .child(if auto_on {
                        tr("Auto-switch: On")
                    } else {
                        tr("Auto-switch: Off")
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let next = !this.auto_failover_account;
                        this.auto_failover_account = next;
                        cx.emit(PlanLimitsEvent::SetAutoFailoverAccount(next));
                        cx.notify();
                    })),
                )
                .child(
                    secondary_button(
                        SharedString::from(format!("limits-switch-{}-{}", kind.id(), id)),
                        tr("Switch"),
                        false,
                        false,
                    )
                    .child(tr("Switch"))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        if let Some(center) = accounts::get(cx) {
                            center.update(cx, |center, cx| {
                                center.choose(kind, id.clone(), project.clone(), None, cx);
                            });
                        }
                    })),
                )
                .into_any_element(),
        )
    }

    /// Banked resets side by side, then how the last one went.
    fn banked_resets(&self, entry: &AccountEntry, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if entry.kind != Kind::Codex {
            return Vec::new();
        }
        let action = entry.reset_action.as_ref();
        let busy = action.is_some_and(resets::ResetAction::applying);
        let key = &entry.key;
        let resets: Vec<Div> = resets::rows(entry.state.snapshot.as_ref())
            .into_iter()
            .map(|row| {
                let confirming = self
                    .confirm_reset
                    .as_ref()
                    .is_some_and(|(k, r)| k == key && *r == row.key);
                let (row_key, apply_key, account) = (row.key.clone(), row.key.clone(), key.clone());
                let actions = if confirming {
                    div()
                        .flex()
                        .gap_1p5()
                        .child(
                            secondary_button(
                                SharedString::from(format!("limits-reset-cancel-{row_key}")),
                                tr("Cancel"),
                                false,
                                busy,
                            )
                            .child(tr("Cancel"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirm_reset = None;
                                cx.notify();
                            })),
                        )
                        .child(
                            primary_button(
                                SharedString::from(format!("limits-reset-apply-{row_key}")),
                                tr("Confirm reset"),
                                busy,
                            )
                            .child(tr("Confirm"))
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.confirm_reset = None;
                                    if let Some(center) = accounts::get(cx) {
                                        center.update(cx, |center, cx| {
                                            center.consume_reset(account.clone(), &apply_key, cx);
                                        });
                                    }
                                    cx.notify();
                                },
                            )),
                        )
                } else {
                    div().child(
                        secondary_button(
                            SharedString::from(format!("limits-reset-use-{row_key}")),
                            tr("Use reset"),
                            false,
                            busy,
                        )
                        .child(tr("Use reset"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.confirm_reset = Some((account.clone(), row_key.clone()));
                            cx.notify();
                        })),
                    )
                };
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_color(content(0.7)).child(row.title))
                    .child(actions)
            })
            .collect();
        let mut out = Vec::new();
        if !resets.is_empty() {
            out.push(block_row().gap_x_6().children(resets).into_any_element());
        }
        if let Some(message) = action.and_then(|a| a.message()) {
            let failed = action.is_some_and(|a| a.result.as_ref().is_some_and(Result::is_err));
            out.push(
                block_row()
                    .id("limits-reset-result")
                    .role(Role::Status)
                    .text_color(if failed { warning_ink() } else { content(0.65) })
                    .child(message.to_owned())
                    .into_any_element(),
            );
        }
        out
    }

    /// The providers with no quota to show, each kind behind its button.
    fn quiet_providers(
        &self,
        idle: Vec<(Kind, Vec<AccountEntry>)>,
        nothing: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let idle_open = self.idle_open.unwrap_or(nothing);
        let toggle = |id: &'static str, text: &'static str, count: usize, open: bool| {
            let text = tr_fmt(text, &[("count", &count)]);
            div()
                .id(id)
                .debug_selector(move || id.into())
                .role(Role::Button)
                .aria_label(text.clone())
                .aria_expanded(open)
                .flex()
                .items_center()
                .gap_1()
                .rounded_md()
                .px_2()
                .py_1()
                .cursor_pointer()
                .text_color(content(0.55))
                .hover(|s| s.bg(content(0.05)).text_color(content(1.)))
                .child(
                    icon(
                        if open {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        12.,
                    )
                    .text_color(content(0.45)),
                )
                .child(text)
        };
        let unmetered: Vec<Kind> = Kind::ALL.into_iter().filter(|k| !k.quota_probe()).collect();
        let buttons = div()
            .border_t_1()
            .border_color(content(0.08))
            .py(px(6.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .text_size(px(12.))
            .line_height(px(16.))
            .when(!idle.is_empty(), |d| {
                d.child(
                    toggle(
                        "limits-toggle-idle",
                        "Not connected ({count})",
                        idle.len(),
                        idle_open,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.idle_open = Some(!idle_open);
                        cx.notify();
                    })),
                )
            })
            .child(
                toggle(
                    "limits-toggle-unmetered",
                    "No plan limits ({count})",
                    unmetered.len(),
                    self.unmetered_open,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.unmetered_open = !this.unmetered_open;
                    cx.notify();
                })),
            )
            .child(
                secondary_button(
                    "limits-open-statistics",
                    tr("Open Statistics"),
                    false,
                    false,
                )
                .debug_selector(|| "limits-open-statistics".into())
                .ml_auto()
                .child(icon("chart-square", 12.))
                .child(tr("Open Statistics"))
                .on_click(cx.listener(|_, _, _, cx| cx.emit(PlanLimitsEvent::OpenStatistics))),
            );

        let row = |id: String, kind: Kind, mark: Hsla, state: &'static str| {
            let selector = id.clone();
            div()
                .id(SharedString::from(id))
                .debug_selector(move || selector.clone())
                .min_h(px(ROW))
                .border_t_1()
                .border_color(content(0.05))
                .flex()
                .items_center()
                .text_size(px(12.))
                .line_height(px(17.))
                .child(
                    cell(PROVIDER)
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(provider_icon(kind.id(), 16.))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(content(0.8))
                                .child(kind.label()),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .px_2()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_color(content(0.6))
                        .child(div().size(px(6.)).rounded_full().bg(mark))
                        .child(state),
                )
        };
        let mut out = vec![buttons.into_any_element()];
        if idle_open {
            out.extend(idle.into_iter().map(|(kind, accounts)| {
                let fetching = accounts.iter().any(|a| a.state.fetching);
                let error = accounts.iter().find_map(|a| a.state.error.as_ref());
                let (mark, state, detail) = match error {
                    Some(error) => (
                        content(0.4),
                        tr("Not connected"),
                        error_text(&error.message),
                    ),
                    None => (
                        content(0.25),
                        tr("Not checked yet"),
                        tr("Sign in with the provider's CLI, then refresh it here.").into(),
                    ),
                };
                row(format!("limits-idle-{}", kind.id()), kind, mark, state)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px_2()
                            .text_color(content(0.45))
                            .child(detail),
                    )
                    .child(div().px_2().child(self.refresh_action(kind, fetching, cx)))
                    .into_any_element()
            }));
        }
        if self.unmetered_open {
            let format = Format::new(locale());
            out.extend(unmetered.into_iter().map(|kind| {
                let tokens = self.unmetered_tokens(kind.id());
                let used = match tokens.filter(|tokens| *tokens > 0.) {
                    Some(tokens) => format.compact(tokens),
                    None => "—".into(),
                };
                row(
                    format!("limits-unmetered-{}", kind.id()),
                    kind,
                    content(0.25),
                    tr("No plan limits"),
                )
                .child(div().flex_1())
                .child(
                    number(TOKENS, used)
                        .id(SharedString::from(format!(
                            "limits-unmetered-tokens-{}",
                            kind.id()
                        )))
                        .tip(tr("Tokens, last 7 days")),
                )
                .into_any_element()
            }));
        }
        out
    }
}
