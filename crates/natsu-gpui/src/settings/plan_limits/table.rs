//! The quota table: a header row for each provider, a row for each window and
//! the burndown curve under a selected one. Below it, the providers with
//! nothing to show.
use super::{
    AccountEntry, FilterMode, PlanLimits, PlanLimitsEvent, QueryPlace, error_text, mask_email,
    widgets::{
        account_label, duration_text, format_clock_time, group_title, pace_bar, rate_text,
        recorded_samples, risk_ink, status_mark, window_title,
    },
};
use crate::{
    accounts::{self, resets},
    settings::{
        charts::{empty, heading, section},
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
    i18n::{tr, tr_fmt},
    provider::Kind,
    usage::{
        self, QuotaSampleKey,
        forecast::{self, Risk, WindowForecast},
    },
};

/// Column widths; the usage column takes the rest.
const WINDOW: f32 = 188.;
const STATUS: f32 = 104.;
const RESET: f32 = 116.;
const LIMIT: f32 = 128.;
/// Where a provider's name starts: the row's inset, its mark and the gap.
const INSET: f32 = 24.;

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

/// A muted line inside a provider's block, level with its name.
fn block_row() -> Div {
    div()
        .border_t_1()
        .border_color(content(0.05))
        .pl(px(8. + INSET))
        .pr_2()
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
    pub(super) fn windows_section(
        &mut self,
        providers: Vec<(Kind, Vec<AccountEntry>)>,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let any_window = providers.iter().any(|(_, accounts)| {
            accounts.iter().any(|entry| {
                entry
                    .state
                    .snapshot
                    .as_ref()
                    .is_some_and(|s| !s.windows.is_empty() || !s.groups.is_empty())
            })
        });
        let description = any_window.then(|| {
            tr("Select a window to see its burndown curve. The mark on each bar shows an even pace.")
                .into()
        });
        let mut children = Vec::new();
        if providers.is_empty() {
            let at_risk = self.filter == FilterMode::AtRisk;
            children.push(
                empty(if at_risk {
                    tr("No accounts are currently at risk.")
                } else {
                    tr("No quota data yet. Refresh to check every provider.")
                })
                .flex_col()
                .items_center()
                .gap_3()
                .when(at_risk, |d| {
                    d.child(
                        secondary_button("limits-show-all", tr("Show all accounts"), false, false)
                            .debug_selector(|| "limits-show-all".into())
                            .child(tr("Show all accounts"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.filter = FilterMode::All;
                                cx.notify();
                            })),
                    )
                })
                .into_any_element(),
            );
        } else {
            if any_window && !self.stacked() {
                children.push(
                    div()
                        .flex()
                        .items_center()
                        .px_2()
                        .pt(px(10.))
                        .pb_2()
                        .text_size(px(11.))
                        .text_color(content(0.45))
                        .child(heading(tr("Window"), Some(WINDOW), true).pl(px(INSET)))
                        .child(heading(
                            if self.show_remaining {
                                tr("Remaining")
                            } else {
                                tr("Used")
                            },
                            None,
                            true,
                        ))
                        .child(heading(tr("Status"), Some(STATUS), true))
                        .child(heading(tr("Resets in"), Some(RESET), true))
                        .child(heading(tr("Reaches limit in"), Some(LIMIT), true))
                        .into_any_element(),
                );
            }
            for (kind, accounts) in providers {
                children.push(self.provider_block(kind, accounts, now, cx));
            }
        }
        section(
            "limits-windows",
            tr("Quota windows"),
            description,
            None,
            children,
        )
    }

    fn provider_block(
        &mut self,
        kind: Kind,
        accounts: Vec<AccountEntry>,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fetching = accounts.iter().any(|a| a.state.fetching);
        let several = accounts.len() > 1;
        let detail = if several {
            div()
                .text_size(px(11.))
                .text_color(content(0.5))
                .child(tr_fmt("{count} accounts", &[("count", &accounts.len())]))
        } else {
            self.account_detail(&accounts[0], now, cx)
        };
        let header = div()
            .border_t_1()
            .border_color(content(0.08))
            .px_2()
            .pt(px(10.))
            .pb(px(6.))
            .flex()
            .items_center()
            .gap_2()
            .child(provider_icon(kind.id(), 16.))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x_2()
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(content(1.))
                            .child(kind.label()),
                    )
                    .child(detail),
            )
            .child(self.refresh_action(kind, fetching, cx));
        div()
            .id(SharedString::from(format!("limits-provider-{}", kind.id())))
            .debug_selector(move || format!("limits-provider-{}", kind.id()))
            .role(Role::Region)
            .aria_label(kind.label())
            .min_w_0()
            .pb_2()
            .when(fetching, |d| d.opacity(0.6))
            .child(header)
            .children(accounts.into_iter().map(|entry| {
                let name = several.then(|| {
                    block_row()
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(content(0.8))
                                .child(entry.label.clone()),
                        )
                        .child(self.account_detail(&entry, now, cx))
                });
                div()
                    .children(name)
                    .children(self.account_rows(entry, now, cx))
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
            .size(px(24.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(content(0.1)))
            .child(icon("refresh-cw", 12.).text_color(content(if fetching { 0.9 } else { 0.45 })))
            .on_click(cx.listener(move |this, _, _, cx| this.refresh_provider(kind, cx)))
    }

    /// Plan, account name, email and a stale note after a provider's name.
    fn account_detail(&self, entry: &AccountEntry, now: i64, cx: &mut Context<Self>) -> Div {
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
                .cursor_pointer()
                .rounded_sm()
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
                .into_any_element()
        });
        let text = |text: String| div().child(text).into_any_element();
        let named =
            core_accounts::PROVIDERS.contains(&entry.kind) && entry.state.snapshot.is_some();
        let parts: Vec<AnyElement> = entry
            .plan
            .clone()
            .map(text)
            .into_iter()
            .chain(named.then(|| text(entry.label.clone())))
            .chain(email)
            .collect();
        let stale = entry
            .state
            .snapshot
            .as_ref()
            .is_some_and(|s| forecast::is_stale(s.updated_at, now));
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .text_size(px(11.))
            .line_height(px(17.))
            .text_color(content(0.5))
            .children(parts.into_iter().enumerate().map(|(i, part)| {
                div()
                    .flex()
                    .when(i > 0, |d| d.child(div().px(px(5.)).child("·")))
                    .child(part)
            }))
            .when(stale, |d| {
                d.child(
                    div()
                        .ml_2()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_color(warning_ink())
                        .child(icon("clock", 11.).text_color(warning_ink()))
                        .child(tr("Stale snapshot")),
                )
            })
    }

    fn account_rows(
        &mut self,
        entry: AccountEntry,
        now: i64,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        let snapshot = entry.state.snapshot.as_ref();
        let has_quota = snapshot.is_some_and(|s| !s.windows.is_empty() || !s.groups.is_empty());

        if entry.kind == Kind::Claude && entry.id == core_accounts::DEFAULT {
            rows.extend(self.query_notice(QueryPlace::Provider, cx).map(|notice| {
                div()
                    .pl(px(8. + INSET))
                    .pr_2()
                    .pb_2()
                    .child(notice)
                    .into_any_element()
            }));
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

        if let Some(snapshot) = snapshot {
            let (provider, billing) = (entry.kind.id(), entry.key.billing.as_str());
            let updated_at = snapshot.updated_at;
            for w in super::summary_windows(snapshot) {
                let key = QuotaSampleKey::summary(provider, &entry.id, billing, w.minutes);
                let title = window_title(w.minutes, None);
                rows.push(self.window_row(key, title, w, updated_at, now, cx));
            }
            for group in &snapshot.groups {
                rows.push(
                    block_row()
                        .pt(px(8.))
                        .pb(px(4.))
                        .text_size(px(11.))
                        .text_color(content(0.55))
                        .child(group_title(&group.name))
                        .into_any_element(),
                );
                for item in &group.windows {
                    let w = &item.window;
                    let key = QuotaSampleKey::grouped(
                        provider,
                        &entry.id,
                        billing,
                        &group.name,
                        &item.id,
                        w.minutes,
                    );
                    let title = window_title(w.minutes, item.label.as_deref());
                    rows.push(self.window_row(key, title, w, updated_at, now, cx));
                }
            }
            if let Some(balance) = snapshot.extra_usage_balance {
                rows.push(
                    block_row()
                        .justify_between()
                        .text_color(content(0.6))
                        .child(tr("Extra usage balance"))
                        .child(
                            div()
                                .font_features(crate::right_panel::tabular())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(content(0.95))
                                .child(format!("${balance:.2}")),
                        )
                        .into_any_element(),
                );
            }
        }
        rows.extend(self.suggestion_row(&entry, cx));
        rows.extend(self.banked_resets(&entry, cx));
        rows
    }

    fn window_row(
        &mut self,
        key: QuotaSampleKey,
        title: SharedString,
        w: &usage::Window,
        updated_at: i64,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let f = self.window_forecast(&key, w, updated_at, now);
        let expanded = self.expanded_windows.contains(&key);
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
        let chevron = div()
            .w(px(16.))
            .flex_shrink_0()
            .flex()
            .justify_center()
            .child(
                icon(
                    if expanded {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    },
                    12.,
                )
                .text_color(content(0.45)),
            );
        let bar = div()
            .flex_1()
            .min_w_0()
            .child(pace_bar(&f, self.show_remaining, 6.));
        let rate = f
            .burn_rate_per_hour
            .filter(|_| f.baseline_ready && !f.reset_due)
            .map(|rate| rate_text(rate, w.minutes));
        let clock = w
            .resets_at
            .filter(|at| *at > now)
            .map(|at| (duration_text(at - now), format_clock_time(at, now)));
        let (limit, limit_note, hits) = limit_text(w, &f, now, self.show_remaining);

        let selector = format!("limits-window-{}-{}", key.provider, key.window_id);
        let label = tr_fmt(
            if expanded {
                "Hide burndown curve for {window}"
            } else {
                "Show burndown curve for {window}"
            },
            &[("window", &title)],
        );
        let toggle = key.clone();
        let row = div()
            .id(SharedString::from(format!(
                "limits-window-{}-{}-{}",
                key.provider, key.account_id, key.window_id
            )))
            .debug_selector(move || selector.clone())
            .role(Role::Button)
            .aria_label(label)
            .border_t_1()
            .border_color(content(0.05))
            .px_2()
            .py(px(7.))
            .font_features(crate::right_panel::tabular())
            .text_size(px(12.))
            .cursor_pointer()
            .map(|d| {
                if expanded {
                    d.bg(content(0.05))
                } else {
                    d.hover(|s| s.bg(content(0.05)))
                }
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.expanded_windows.remove(&toggle) {
                    this.expanded_windows.insert(toggle.clone());
                    this.window_use.expire();
                } else if this.hover.as_ref().is_some_and(|(k, _)| k == &toggle) {
                    this.hover = None;
                }
                cx.notify();
            }));
        let row = if stacked {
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
            row.flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(chevron)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(content(1.))
                                .child(title),
                        )
                        .child(status_mark(&f))
                        .child(figure),
                )
                .child(div().pl(px(INSET)).flex().child(bar))
                .child(
                    div()
                        .pl(px(INSET))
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
                        ),
                )
        } else {
            let (reset, reset_note) = match clock {
                Some((left, at)) => (left, at),
                None if f.reset_due => ("—".into(), tr("Reset due").into()),
                None => ("—".into(), tr("No reset time").into()),
            };
            row.min_h(px(47.))
                .flex()
                .items_center()
                .child(
                    div()
                        .w(px(WINDOW))
                        .flex_shrink_0()
                        .pr_2()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(chevron)
                        .child(two_lines(title.to_string(), content(1.), rate)),
                )
                .child(
                    div()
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
                    div()
                        .w(px(STATUS))
                        .flex_shrink_0()
                        .px_2()
                        .child(status_mark(&f)),
                )
                .child(div().w(px(RESET)).flex_shrink_0().px_2().child(two_lines(
                    reset,
                    content(0.9),
                    Some(reset_note),
                )))
                .child(div().w(px(LIMIT)).flex_shrink_0().px_2().child(two_lines(
                    limit,
                    if hits { ink } else { content(0.7) },
                    limit_note,
                )))
        };

        let panel = expanded.then(|| {
            let samples = self.sample_slice(&key);
            let curve = forecast::build_burndown(w, updated_at, now, samples);
            // Without a reset there is no cycle to count samples in.
            let recorded = w
                .resets_at
                .map(|_| recorded_samples(w, updated_at, now, samples));
            let used = self.attribution(&key, w.minutes, w.resets_at, now, cx);
            self.burndown_panel(key, &f, w.minutes, curve, recorded, cx)
                .children(used)
        });
        div().child(row).children(panel).into_any_element()
    }

    fn suggestion_row(&self, entry: &AccountEntry, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (suggested, status) = entry.suggestion.as_ref()?;
        let (kind, id, project) = (entry.kind, suggested.id.clone(), self.project.clone());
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
                        SharedString::from(format!("limits-switch-{}-{}", kind.id(), id)),
                        tr("Switch"),
                        false,
                        false,
                    )
                    .ml_auto()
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

    fn banked_resets(&self, entry: &AccountEntry, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if entry.kind != Kind::Codex {
            return Vec::new();
        }
        let action = entry.reset_action.as_ref();
        let busy = action.is_some_and(resets::ResetAction::applying);
        let key = &entry.key;
        let mut out: Vec<AnyElement> = resets::rows(entry.state.snapshot.as_ref())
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
                block_row()
                    .child(div().text_color(content(0.8)).child(row.title))
                    .child(actions.ml_auto())
                    .into_any_element()
            })
            .collect();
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

    /// Providers with a quota that show none yet, one quiet row each.
    pub(super) fn idle_section(
        &self,
        providers: Vec<(Kind, Vec<AccountEntry>)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows =
            providers
                .into_iter()
                .map(|(kind, accounts)| {
                    let fetching = accounts.iter().any(|a| a.state.fetching);
                    let error = accounts.iter().find_map(|a| a.state.error.as_ref());
                    let (mark, state, detail) = match error {
                        Some(error) => (
                            content(0.4),
                            tr("Not connected"),
                            Some(error_text(&error.message)),
                        ),
                        None => (content(0.25), tr("Not checked yet"), None),
                    };
                    div()
                        .id(SharedString::from(format!("limits-idle-{}", kind.id())))
                        .debug_selector(move || format!("limits-idle-{}", kind.id()))
                        .border_t_1()
                        .border_color(content(0.05))
                        .px_2()
                        .py(px(6.))
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .child(provider_icon(kind.id(), 16.))
                        .child(
                            div()
                                .w(px(WINDOW - INSET - 8.))
                                .flex_shrink_0()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(content(0.85))
                                .child(kind.label()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .px_2()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_x_3()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .text_color(content(0.7))
                                        .child(div().size(px(6.)).rounded_full().bg(mark))
                                        .child(state),
                                )
                                .children(detail.map(|text| {
                                    div().min_w_0().text_color(content(0.45)).child(text)
                                })),
                        )
                        .child(self.refresh_action(kind, fetching, cx))
                        .into_any_element()
                })
                .collect();
        section(
            "limits-idle",
            tr("No quota to show"),
            Some(tr("Sign in with the provider's CLI, then refresh it here.").into()),
            None,
            rows,
        )
    }

    pub(super) fn unmetered_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let marks = div()
            .flex()
            .flex_wrap()
            .gap_x_4()
            .gap_y_2()
            .px_2()
            .text_size(px(12.))
            .text_color(content(0.6))
            .children(
                Kind::ALL
                    .into_iter()
                    .filter(|k| !k.quota_probe())
                    .map(|kind| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(provider_icon(kind.id(), 14.))
                            .child(kind.label())
                    }),
            );
        let action = secondary_button(
            "limits-open-statistics",
            tr("Open Statistics"),
            false,
            false,
        )
        .debug_selector(|| "limits-open-statistics".into())
        .child(icon("chart-square", 12.))
        .child(tr("Open Statistics"))
        .on_click(cx.listener(|_, _, _, cx| cx.emit(PlanLimitsEvent::OpenStatistics)));
        section(
            "limits-unmetered",
            tr("Providers without plan limits"),
            Some(
                tr("These providers use API keys or unmetered sessions. View token volume and estimated costs in Statistics.")
                    .into(),
            ),
            Some(action.into_any_element()),
            vec![marks.into_any_element()],
        )
    }
}
