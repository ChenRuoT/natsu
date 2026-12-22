//! Settings › Plan limits.
//! Real-time subscription quota monitoring, multi-provider/multi-account
//! overview, pacing markers, and consumption forecasts. Reads only the shared
//! `Accounts` cache unless the user explicitly clicks Refresh.
mod burndown;
#[cfg(test)]
mod tests;
pub(crate) mod widgets;

use crate::{
    accounts::{self, Accounts, Cached, Key, resets},
    popover::AnchorSlot,
    settings::widgets::{primary_button, secondary_button},
    theme::*,
};
use gpui::{
    AnyElement, Context, EventEmitter, FontWeight, Render, Role, SharedString, Subscription, Task,
    Window, div, prelude::*, px,
};
use natsu_core::{
    accounts as core_accounts,
    i18n::{tr, tr_fmt},
    provider::Kind,
    usage::{
        self, QuotaSample, QuotaSampleKey, WindowGroup,
        forecast::{self, ForecastSource, Risk},
    },
};
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use widgets::{
    format_clock_time, format_eta_summary, ok_color, pace_bar, reset_countdown_label, risk_ink,
    status_chip, window_title,
};

pub(crate) enum PlanLimitsEvent {
    OpenStatistics,
    SetShowRemaining(bool),
    SetMaskEmails(bool),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum FilterMode {
    #[default]
    All,
    AtRisk,
}

/// Display-only error translation for Antigravity quota failures (mirrors `usage_footer`).
fn error_text(message: &str) -> String {
    use natsu_core::usage::antigravity as agy;
    match message {
        agy::CLI_UNAVAILABLE => tr("Install or update the Antigravity CLI, then refresh."),
        agy::SIGN_IN_REQUIRED => tr("Run agy acp --login in your terminal, then refresh."),
        agy::TIMED_OUT => {
            tr("Quota check timed out. Check your sign-in with agy acp --login and try again.")
        }
        agy::UNAVAILABLE => tr("The CLI did not report quota for this account."),
        agy::ERROR => tr("Could not check Antigravity quota. Try refreshing."),
        _ => return message.to_owned(),
    }
    .to_owned()
}

struct AccountEntry {
    kind: Kind,
    id: String,
    label: String,
    key: Key,
    state: Cached,
    plan: Option<String>,
    email: Option<String>,
    status: accounts::Status,
    suggestion: Option<(core_accounts::Account, accounts::Status)>,
    worst_risk: Option<Risk>,
    needs_attention: bool,
    reset_action: Option<resets::ResetAction>,
}

struct Overview {
    soonest_eta: Option<(i64, String)>,
    earliest_reset: Option<(i64, String)>,
    attention_count: usize,
    banked_resets: u64,
    latest_updated_at: i64,
}

pub(crate) struct PlanLimits {
    filter: FilterMode,
    show_remaining: bool,
    mask_emails: bool,
    project: String,
    confirm_reset: Option<(Key, String)>,
    revealed_emails: HashSet<(Kind, String)>,
    expanded_windows: HashSet<QuotaSampleKey>,
    history: HashMap<QuotaSampleKey, Vec<QuotaSample>>,
    chart_slots: HashMap<QuotaSampleKey, AnchorSlot>,
    hover: Option<(QuotaSampleKey, f32)>,
    last_sample_revision: u64,
    history_loading: bool,
    history_reload_queued: bool,
    frame: AnchorSlot,
    _clock: Task<()>,
    _accounts_obs: Option<Subscription>,
}

impl EventEmitter<PlanLimitsEvent> for PlanLimits {}

impl PlanLimits {
    pub(crate) fn new(
        show_remaining: bool,
        mask_emails: bool,
        project: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let clock = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(30))
                    .await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        let accounts_obs = accounts::get(cx).map(|center| {
            cx.observe(&center, |this, center, cx| {
                let rev = center.read(cx).sample_revision;
                if rev != this.last_sample_revision {
                    this.schedule_history_reload(cx);
                }
                cx.notify();
            })
        });
        let initial_rev = accounts::get(cx)
            .map(|c| c.read(cx).sample_revision)
            .unwrap_or(0);
        let mut view = Self {
            filter: FilterMode::All,
            show_remaining,
            mask_emails,
            project,
            confirm_reset: None,
            revealed_emails: Default::default(),
            expanded_windows: Default::default(),
            history: HashMap::new(),
            chart_slots: HashMap::new(),
            hover: None,
            last_sample_revision: initial_rev,
            history_loading: false,
            history_reload_queued: false,
            frame: AnchorSlot::default(),
            _clock: clock,
            _accounts_obs: accounts_obs,
        };
        view.schedule_history_reload(cx);
        view
    }

    fn schedule_history_reload(&mut self, cx: &mut Context<Self>) {
        let Some(center) = accounts::get(cx) else {
            return;
        };
        if self.history_loading {
            self.history_reload_queued = true;
            return;
        }
        let store = center.read(cx).store();
        let revision = center.read(cx).sample_revision;
        let since = usage::now_ms().saturating_sub(45 * 24 * 60 * 60_000);
        self.history_loading = true;
        let work = cx.background_executor().spawn(async move {
            let Ok(guard) = crate::runtime::locked(&store) else {
                return Err("Store unavailable".to_owned());
            };
            guard.all_quota_samples(since)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.history_loading = false;
                this.last_sample_revision = revision;
                match result {
                    Ok(map) => this.history = map,
                    Err(err) => eprintln!("Failed to load quota sample history: {err}"),
                }
                if this.history_reload_queued {
                    this.history_reload_queued = false;
                    this.schedule_history_reload(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn sample_slice(&self, key: &QuotaSampleKey) -> &[QuotaSample] {
        self.history.get(key).map_or(&[], Vec::as_slice)
    }

    fn window_forecast(
        &self,
        sample_key: &QuotaSampleKey,
        w: &usage::Window,
        updated_at: i64,
        now: i64,
    ) -> forecast::WindowForecast {
        forecast::forecast_with_samples(w, updated_at, now, self.sample_slice(sample_key))
    }

    pub(crate) fn sync_prefs(&mut self, show_remaining: bool, mask_emails: bool, project: &str) {
        self.show_remaining = show_remaining;
        if self.mask_emails != mask_emails {
            self.mask_emails = mask_emails;
            if mask_emails {
                self.revealed_emails.clear();
            }
        }
        if self.project != project {
            self.project = project.to_owned();
        }
    }

    fn narrow(&self) -> bool {
        self.frame
            .get()
            .is_some_and(|bounds| bounds.size.width < px(640.))
    }

    fn compact_row(&self) -> bool {
        self.frame
            .get()
            .is_some_and(|bounds| bounds.size.width < px(520.))
    }

    fn refresh_all(&mut self, cx: &mut Context<Self>) {
        let Some(center) = accounts::get(cx) else {
            return;
        };
        center.update(cx, |center, cx| {
            for kind in Kind::ALL.into_iter().filter(|k| k.quota_probe()) {
                self.refresh_provider_inner(center, kind, true, cx);
            }
        });
        cx.notify();
    }

    fn refresh_provider(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let Some(center) = accounts::get(cx) else {
            return;
        };
        center.update(cx, |center, cx| {
            self.refresh_provider_inner(center, kind, true, cx);
        });
        cx.notify();
    }

    fn refresh_provider_inner(
        &self,
        center: &mut Accounts,
        kind: Kind,
        force: bool,
        cx: &mut Context<Accounts>,
    ) {
        if core_accounts::PROVIDERS.contains(&kind) {
            center.load_provider(kind, force, cx);
        } else {
            let key = Key::new(kind, center.profile(core_accounts::DEFAULT), None);
            center.refresh(key, force, cx);
        }
    }

    fn collect_entries(&self, now: i64, cx: &gpui::App) -> (Vec<AccountEntry>, Overview) {
        let Some(center_entity) = accounts::get(cx) else {
            return (
                Vec::new(),
                Overview {
                    soonest_eta: None,
                    earliest_reset: None,
                    attention_count: 0,
                    banked_resets: 0,
                    latest_updated_at: 0,
                },
            );
        };
        let center = center_entity.read(cx);
        let mut entries = Vec::new();
        let mut soonest_eta: Option<(i64, String)> = None;
        let mut earliest_reset: Option<(i64, String)> = None;
        let mut attention_count = 0usize;
        let mut banked_resets = 0u64;
        let mut latest_updated_at = 0i64;

        for kind in Kind::ALL.into_iter().filter(|k| k.quota_probe()) {
            let account_list = if core_accounts::PROVIDERS.contains(&kind) {
                center.book.list(kind)
            } else {
                vec![core_accounts::Account {
                    id: core_accounts::DEFAULT.into(),
                    provider: kind.id().into(),
                    label: tr("Default account").into(),
                }]
            };
            for account in account_list {
                let key = Key::new(kind, center.profile(&account.id), None);
                let state = center.usage.get(&key).cloned().unwrap_or_default();
                let identity = center.shown_identity(kind, &account.id);
                let plan = identity.and_then(|id| id.plan.clone());
                let email = identity.and_then(|id| id.email.clone());
                let status = center.status(kind, &account.id);
                let suggestion = core_accounts::PROVIDERS
                    .contains(&kind)
                    .then(|| center.suggestion(kind, &account.id))
                    .flatten()
                    .map(|suggested| {
                        let s = center.status(kind, &suggested.id);
                        (suggested, s)
                    });
                let worst_risk = state.snapshot.as_ref().and_then(|snap| {
                    snap.windows
                        .iter()
                        .map(|w| {
                            let sk = QuotaSampleKey::summary(
                                kind.id(),
                                &account.id,
                                &key.billing,
                                w.minutes,
                            );
                            self.window_forecast(&sk, w, snap.updated_at, now).risk
                        })
                        .chain(snap.groups.iter().flat_map(|g| {
                            g.windows.iter().map(|item| {
                                let sk = QuotaSampleKey::grouped(
                                    kind.id(),
                                    &account.id,
                                    &key.billing,
                                    &g.name,
                                    &item.id,
                                    item.window.minutes,
                                );
                                self.window_forecast(&sk, &item.window, snap.updated_at, now)
                                    .risk
                            })
                        }))
                        .max()
                });
                let has_error = state.error.is_some();
                let needs_attention = has_error || worst_risk.is_some_and(|r| r >= Risk::Watch);
                if needs_attention {
                    attention_count += 1;
                }
                if let Some(snap) = &state.snapshot {
                    if snap.updated_at > latest_updated_at {
                        latest_updated_at = snap.updated_at;
                    }
                    if kind == Kind::Codex
                        && let Some(credits) = &snap.reset_credits
                    {
                        banked_resets = banked_resets.saturating_add(credits.available_count);
                    }
                    for w in &snap.windows {
                        let sk = QuotaSampleKey::summary(
                            kind.id(),
                            &account.id,
                            &key.billing,
                            w.minutes,
                        );
                        let f = self.window_forecast(&sk, w, snap.updated_at, now);
                        let name = format!("{} · {}", kind.label(), window_title(w.minutes, None));
                        if f.hits_limit_before_reset
                            && let Some(eta) = f.eta_ms
                            && soonest_eta.as_ref().is_none_or(|(cur, _)| eta < *cur)
                        {
                            soonest_eta = Some((eta, name.clone()));
                        }
                        if let Some(at) = w.resets_at
                            && at > now
                            && earliest_reset.as_ref().is_none_or(|(cur, _)| at < *cur)
                        {
                            earliest_reset = Some((at, name));
                        }
                    }
                }
                let reset_action = center.reset_actions.get(&key).cloned();
                entries.push(AccountEntry {
                    kind,
                    id: account.id,
                    label: account.label,
                    key,
                    state,
                    plan,
                    email,
                    status,
                    suggestion,
                    worst_risk,
                    needs_attention,
                    reset_action,
                });
            }
        }

        (
            entries,
            Overview {
                soonest_eta,
                earliest_reset,
                attention_count,
                banked_resets,
                latest_updated_at,
            },
        )
    }

    fn toolbar(
        &self,
        overview: &Overview,
        any_fetching: bool,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let updated = if overview.latest_updated_at > 0 {
            match (now - overview.latest_updated_at).max(0) / 60_000 {
                0 => tr("Updated just now").to_owned(),
                minutes @ 1..60 => tr_fmt("Updated {minutes}m ago", &[("minutes", &minutes)]),
                minutes => tr_fmt("Updated {hours}h ago", &[("hours", &(minutes / 60))]),
            }
        } else {
            tr("Cached view").into()
        };

        let weak = cx.weak_entity();
        let mode_control = segmented_control(
            "limits-display-mode",
            tr("Meter display"),
            self.show_remaining,
            vec![(false, tr("Used")), (true, tr("Remaining"))],
            move |remaining, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.show_remaining = remaining;
                    cx.emit(PlanLimitsEvent::SetShowRemaining(remaining));
                    cx.notify();
                });
            },
        );

        let weak = cx.weak_entity();
        let filter_control = segmented_control(
            "limits-filter",
            tr("Filter accounts"),
            self.filter,
            vec![
                (FilterMode::All, tr("All")),
                (FilterMode::AtRisk, tr("At risk")),
            ],
            move |filter, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.filter = filter;
                    cx.notify();
                });
            },
        );

        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_x_3()
            .gap_y_2()
            .pb_4()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(mode_control)
                    .child(filter_control),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .font_features(crate::right_panel::tabular())
                            .text_size(px(11.))
                            .text_color(content(0.4))
                            .child(updated),
                    )
                    .child(
                        secondary_button(
                            "limits-toggle-mask",
                            tr("Mask account emails"),
                            false,
                            false,
                        )
                        .gap(px(5.))
                        .when(self.mask_emails, |d| {
                            d.bg(content(0.08)).text_color(content(0.95))
                        })
                        .child(icon("eye", 12.))
                        .child(tr("Mask emails"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            let next = !this.mask_emails;
                            this.mask_emails = next;
                            if next {
                                this.revealed_emails.clear();
                            }
                            cx.emit(PlanLimitsEvent::SetMaskEmails(next));
                            cx.notify();
                        })),
                    )
                    .child(
                        secondary_button("limits-refresh-all", tr("Refresh"), false, false)
                            .gap(px(5.))
                            .child(icon("refresh-cw", 12.).text_color(content(if any_fetching {
                                0.9
                            } else {
                                0.6
                            })))
                            .child(if any_fetching {
                                tr("Refreshing…")
                            } else {
                                tr("Refresh")
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_all(cx))),
                    ),
            )
            .into_any_element()
    }

    fn overview_tiles(&self, overview: &Overview, now: i64) -> AnyElement {
        let eta_tile = match &overview.soonest_eta {
            Some((at, label)) => {
                let rem = usage::duration(at.saturating_sub(now));
                let clock = format_clock_time(*at, now);
                (
                    rem,
                    if clock.is_empty() {
                        label.clone()
                    } else {
                        tr_fmt("{target} · {time}", &[("target", label), ("time", &clock)])
                    },
                    Some(warning_ink()),
                )
            }
            None => (
                tr("On track").into(),
                tr("No window projected to hit 100%").into(),
                None,
            ),
        };
        let reset_tile = match &overview.earliest_reset {
            Some((at, label)) => (usage::duration(at.saturating_sub(now)), label.clone(), None),
            None => ("—".into(), tr("No active reset timers").into(), None),
        };
        let attention_tile = if overview.attention_count == 0 {
            (
                "0".into(),
                tr("All tracked accounts look healthy").into(),
                Some(ok_color(1.)),
            )
        } else {
            (
                overview.attention_count.to_string(),
                tr("Ahead of pace, low, or error").into(),
                Some(warning_ink()),
            )
        };
        let credits_tile = (
            overview.banked_resets.to_string(),
            if overview.banked_resets > 0 {
                tr("Codex resets ready to use").into()
            } else {
                tr("No banked resets available").into()
            },
            None,
        );

        let tiles = [
            (tr("Soonest limit"), eta_tile.0, eta_tile.1, eta_tile.2),
            (
                tr("Earliest reset"),
                reset_tile.0,
                reset_tile.1,
                reset_tile.2,
            ),
            (
                tr("Needs attention"),
                attention_tile.0,
                attention_tile.1,
                attention_tile.2,
            ),
            (
                tr("Banked resets"),
                credits_tile.0,
                credits_tile.1,
                credits_tile.2,
            ),
        ];

        div()
            .id("limits-overview")
            .role(Role::Region)
            .aria_label(tr("Plan limits overview"))
            .grid()
            .grid_cols(if self.narrow() { 2 } else { 4 })
            .gap_2()
            .pb_6()
            .children(
                tiles
                    .into_iter()
                    .enumerate()
                    .map(|(i, (label, value, note, tint))| {
                        div()
                            .id(SharedString::from(format!("limits-kpi-{i}")))
                            .min_w_0()
                            .rounded_lg()
                            .border_1()
                            .border_color(content(0.06))
                            .bg(content(0.03))
                            .px_3()
                            .py(px(10.))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .line_height(px(16.))
                                    .text_color(content(0.45))
                                    .child(label),
                            )
                            .child(
                                div()
                                    .mt(px(2.))
                                    .truncate()
                                    .font_features(crate::right_panel::tabular())
                                    .text_size(px(20.))
                                    .line_height(px(26.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tint.unwrap_or_else(|| content(0.95)))
                                    .child(value),
                            )
                            .child(
                                div()
                                    .mt(px(2.))
                                    .truncate()
                                    .text_size(px(11.))
                                    .line_height(px(16.))
                                    .text_color(content(0.45))
                                    .child(note),
                            )
                    }),
            )
            .into_any_element()
    }

    fn provider_card(
        &mut self,
        kind: Kind,
        accounts: Vec<AccountEntry>,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fetching = accounts.iter().any(|a| a.state.fetching);
        let worst = accounts.iter().filter_map(|a| a.worst_risk).max();
        let has_error = accounts.iter().any(|a| a.state.error.is_some());
        let header_badge = if has_error {
            Some(
                div()
                    .rounded_full()
                    .bg(widgets::warning_color(0.14))
                    .px(px(6.))
                    .py(px(2.))
                    .text_size(px(10.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(warning_ink())
                    .child(tr("Check error")),
            )
        } else {
            worst.filter(|r| *r >= Risk::Watch).map(|r| {
                let (text, ink, bg) = match r {
                    Risk::Exhausted => (
                        tr("Exhausted"),
                        widgets::critical_color(1.),
                        widgets::critical_color(0.14),
                    ),
                    Risk::Critical => (
                        tr("Critical"),
                        widgets::critical_color(1.),
                        widgets::critical_color(0.12),
                    ),
                    _ => (
                        tr("Ahead / low"),
                        warning_ink(),
                        widgets::warning_color(0.14),
                    ),
                };
                div()
                    .rounded_full()
                    .bg(bg)
                    .px(px(6.))
                    .py(px(2.))
                    .text_size(px(10.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(ink)
                    .child(text)
            })
        };

        let count = accounts.len();
        div()
            .id(SharedString::from(format!("limits-provider-{}", kind.id())))
            .debug_selector(move || format!("limits-provider-{}", kind.id()))
            .rounded_xl()
            .border_1()
            .border_color(content(0.06))
            .bg(content(0.025))
            .overflow_hidden()
            .child(
                div()
                    .px_4()
                    .py(px(12.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .size_7()
                                    .flex_shrink_0()
                                    .rounded_lg()
                                    .bg(content(0.05))
                                    .border_1()
                                    .border_color(content(0.06))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(provider_icon(kind.id(), 16.)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(content(0.95))
                                            .child(kind.label()),
                                    )
                                    .when(count > 1, |d| {
                                        d.child(
                                            div()
                                                .rounded_full()
                                                .bg(content(0.06))
                                                .px(px(6.))
                                                .py(px(1.))
                                                .font_features(crate::right_panel::tabular())
                                                .text_size(px(10.))
                                                .text_color(content(0.5))
                                                .child(tr_fmt(
                                                    "{count} accounts",
                                                    &[("count", &count)],
                                                )),
                                        )
                                    })
                                    .children(header_badge),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("limits-refresh-{}", kind.id())))
                            .role(Role::Button)
                            .aria_label(tr_fmt(
                                "Refresh {provider} limits",
                                &[("provider", &kind.label())],
                            ))
                            .size_7()
                            .rounded_md()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(content(if fetching { 0.9 } else { 0.45 }))
                            .cursor_pointer()
                            .hover(|s| s.bg(content(0.08)).text_color(content(1.)))
                            .child(icon("refresh-cw", 13.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.refresh_provider(kind, cx);
                            })),
                    ),
            )
            .children(
                accounts
                    .into_iter()
                    .map(|entry| self.account_section(entry, now, cx)),
            )
            .into_any_element()
    }

    fn account_section(
        &mut self,
        entry: AccountEntry,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let multi = core_accounts::PROVIDERS.contains(&entry.kind);
        let revealed = !self.mask_emails
            || self
                .revealed_emails
                .contains(&(entry.kind, entry.id.clone()));
        let email_element = entry.email.clone().map(|email| {
            let shown = if revealed { email } else { mask_email(&email) };
            let kind = entry.kind;
            let id = entry.id.clone();
            div()
                .id(SharedString::from(format!(
                    "limits-email-{}-{}",
                    kind.id(),
                    id
                )))
                .role(Role::Button)
                .aria_label(if revealed {
                    tr("Hide account email")
                } else {
                    tr("Reveal account email")
                })
                .cursor_pointer()
                .rounded_sm()
                .px_1()
                .text_size(px(11.))
                .text_color(content(0.45))
                .hover(|s| s.bg(content(0.06)).text_color(content(0.85)))
                .child(shown)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let key = (kind, id.clone());
                    if !this.revealed_emails.remove(&key) {
                        this.revealed_emails.insert(key);
                    }
                    cx.notify();
                }))
        });

        let has_windows = entry
            .state
            .snapshot
            .as_ref()
            .is_some_and(|s| !s.windows.is_empty());
        let has_groups = entry
            .state
            .snapshot
            .as_ref()
            .is_some_and(|s| !s.groups.is_empty());
        let updated_at = entry.state.snapshot.as_ref().map_or(0, |s| s.updated_at);
        let stale = entry
            .state
            .snapshot
            .as_ref()
            .is_some_and(|s| forecast::is_stale(s.updated_at, now));
        let loading =
            entry.state.fetching || (entry.state.snapshot.is_none() && entry.state.error.is_none());

        let error_banner = entry.state.error.as_ref().map(|err| {
            let message = error_text(&err.message);
            let title = if has_windows || has_groups {
                tr("Refresh failed — showing last snapshot:")
            } else if err.unavailable {
                tr("Not connected:")
            } else {
                tr("Usage unavailable:")
            };
            div()
                .mb_3()
                .rounded_lg()
                .border_1()
                .border_color(if err.unavailable {
                    widgets::critical_color(0.25)
                } else {
                    widgets::warning_color(0.25)
                })
                .bg(if err.unavailable {
                    widgets::critical_color(0.08)
                } else {
                    widgets::warning_color(0.08)
                })
                .px_3()
                .py_2()
                .text_size(px(11.))
                .line_height(px(16.))
                .text_color(if err.unavailable {
                    widgets::critical_color(1.)
                } else {
                    warning_ink()
                })
                .child(format!("{title} {message}"))
        });

        let extra_balance = entry
            .state
            .snapshot
            .as_ref()
            .and_then(|s| s.extra_usage_balance)
            .map(|balance| {
                div()
                    .mt_2()
                    .flex()
                    .items_center()
                    .justify_between()
                    .rounded_lg()
                    .bg(content(0.035))
                    .border_1()
                    .border_color(content(0.05))
                    .px_3()
                    .py(px(8.))
                    .text_size(px(12.))
                    .child(
                        div()
                            .text_color(content(0.6))
                            .child(tr("Extra usage balance")),
                    )
                    .child(
                        div()
                            .font_features(crate::right_panel::tabular())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(content(0.9))
                            .child(format!("${balance:.2}")),
                    )
            });

        let suggestion_row = entry
            .suggestion
            .as_ref()
            .map(|(suggested, suggested_status)| {
                let kind = entry.kind;
                let id = suggested.id.clone();
                let project = self.project.clone();
                div()
                    .mt_2()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .rounded_lg()
                    .bg(content(0.035))
                    .border_1()
                    .border_color(content(0.06))
                    .px_3()
                    .py(px(8.))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(11.))
                            .child(
                                div()
                                    .text_color(content(0.45))
                                    .child(tr("Suggested fallback:")),
                            )
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(content(0.9))
                                    .child(suggested.label.clone()),
                            )
                            .child(accounts::ui::status_label(suggested_status).text_size(px(11.))),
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
            });

        let banked = self.banked_resets_section(&entry, cx);

        div()
            .border_t_1()
            .border_color(content(0.04))
            .px_4()
            .py(px(12.))
            .when(
                multi || entry.plan.is_some() || email_element.is_some() || stale,
                |d| {
                    d.child(
                        div()
                            .pb_3()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(content(0.85))
                                            .child(entry.label.clone()),
                                    )
                                    .children(entry.plan.clone().map(|plan| {
                                        div()
                                            .rounded_sm()
                                            .bg(content(0.06))
                                            .px(px(6.))
                                            .py(px(1.))
                                            .text_size(px(10.))
                                            .text_color(content(0.55))
                                            .child(plan)
                                    }))
                                    .children(email_element)
                                    .when(stale, |d| {
                                        d.child(
                                            div()
                                                .rounded_sm()
                                                .bg(widgets::warning_color(0.12))
                                                .px(px(6.))
                                                .py(px(1.))
                                                .text_size(px(10.))
                                                .text_color(warning_ink())
                                                .child(tr("Stale snapshot")),
                                        )
                                    }),
                            )
                            .child(accounts::ui::status_label(&entry.status).text_size(px(11.))),
                    )
                },
            )
            .children(error_banner)
            .when(
                !has_windows && !has_groups && entry.state.error.is_none(),
                |d| {
                    d.child(div().text_size(px(12.)).text_color(content(0.45)).child(
                        if let Some(auth) =
                            entry.state.snapshot.as_ref().and_then(|s| s.claude_auth)
                        {
                            tr(auth.label())
                        } else if loading {
                            tr("Loading usage…")
                        } else {
                            tr("No quota snapshot loaded yet. Click Refresh to check.")
                        },
                    ))
                },
            )
            .when(has_windows, |d| {
                let windows = entry.state.snapshot.as_ref().unwrap().windows.clone();
                let provider = entry.kind.id();
                let account_id = entry.id.clone();
                let billing = entry.key.billing.clone();
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .children(windows.iter().map(|w| {
                            let sk =
                                QuotaSampleKey::summary(provider, &account_id, &billing, w.minutes);
                            self.window_row(sk, None, w, updated_at, now, cx)
                        })),
                )
            })
            .when(has_groups, |d| {
                let groups = entry.state.snapshot.as_ref().unwrap().groups.clone();
                let provider = entry.kind.id();
                let account_id = entry.id.clone();
                let billing = entry.key.billing.clone();
                d.child(
                    div()
                        .mt_4()
                        .pt_3()
                        .border_t_1()
                        .border_color(content(0.04))
                        .flex()
                        .flex_col()
                        .gap_3()
                        .children(groups.into_iter().map(|group| {
                            self.group_section(
                                provider,
                                &account_id,
                                &billing,
                                group,
                                updated_at,
                                now,
                                cx,
                            )
                        })),
                )
            })
            .children(extra_balance)
            .children(suggestion_row)
            .children(banked)
            .into_any_element()
    }

    fn group_section(
        &mut self,
        provider: &str,
        account_id: &str,
        billing: &str,
        group: WindowGroup,
        updated_at: i64,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scope = group.name.clone();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(content(0.4))
                    .child(group.name),
            )
            .child(
                div()
                    .pl_3()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .children(group.windows.iter().map(|item| {
                        let sk = QuotaSampleKey::grouped(
                            provider,
                            account_id,
                            billing,
                            &scope,
                            &item.id,
                            item.window.minutes,
                        );
                        self.window_row(
                            sk,
                            item.label.as_deref(),
                            &item.window,
                            updated_at,
                            now,
                            cx,
                        )
                    })),
            )
            .into_any_element()
    }

    fn window_row(
        &mut self,
        sample_key: QuotaSampleKey,
        custom_label: Option<&str>,
        w: &usage::Window,
        updated_at: i64,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let samples = self.sample_slice(&sample_key);
        let f = forecast::forecast_with_samples(w, updated_at, now, samples);
        let title = window_title(w.minutes, custom_label);
        let expanded = self.expanded_windows.contains(&sample_key);
        let shown = if self.show_remaining {
            f.remaining_percent
        } else {
            f.used_percent
        };
        let percent_text = {
            let p = format!("{shown:.0}");
            if self.show_remaining {
                tr_fmt("{percent}% left", &[("percent", &p)])
            } else {
                tr_fmt("{percent}% used", &[("percent", &p)])
            }
        };
        let reset_cd = reset_countdown_label(w, now);

        let mut meta: Vec<SharedString> = Vec::new();
        if f.reset_due {
            meta.push(tr("Window reset passed — refresh for new quota").into());
        } else if w.resets_at.is_none() {
            meta.push(tr("Reset time unavailable; forecast disabled").into());
        } else if !f.baseline_ready {
            if f.used_percent <= 0.0 {
                meta.push(tr("No usage recorded in this window").into());
            } else {
                meta.push(tr("Collecting baseline for forecast…").into());
            }
        } else {
            if let Some(rate) = f.burn_rate_per_hour {
                if rate == 0.0 && f.source == ForecastSource::EwmaRecent {
                    meta.push(tr("Flat burn rate").into());
                } else {
                    meta.push(
                        tr_fmt(
                            "Burn {rate}",
                            &[("rate", &forecast::format_rate(rate, w.minutes))],
                        )
                        .into(),
                    );
                }
            }
            if let Some(projected) = f.projected_end_percent {
                meta.push(
                    tr_fmt(
                        "Projected {percent}%",
                        &[("percent", &format!("{projected:.0}"))],
                    )
                    .into(),
                );
            }
            if f.hits_limit_before_reset
                && let Some(eta) = f.eta_ms
            {
                meta.push(
                    tr_fmt(
                        "Hits 100% in {eta}",
                        &[("eta", &format_eta_summary(eta, now))],
                    )
                    .into(),
                );
            } else if f.used_percent < 100.0 {
                meta.push(tr("Lasts until reset").into());
            }
            meta.push(
                match f.source {
                    ForecastSource::EwmaRecent => tr("EWMA"),
                    ForecastSource::CumulativeAverage => tr("Cumulative avg"),
                }
                .into(),
            );
        }
        if let Some(daily) = f.daily_budget_percent {
            meta.push(
                tr_fmt(
                    "Daily budget {percent}%/d",
                    &[("percent", &format!("{daily:.1}"))],
                )
                .into(),
            );
        }
        if let Some(at) = w.resets_at
            && at > now
        {
            let clock = format_clock_time(at, now);
            if !clock.is_empty() {
                meta.push(tr_fmt("Resets {time}", &[("time", &clock)]).into());
            }
        }
        if let Some(gap) = f.pace_gap_pp
            && f.baseline_ready
        {
            let sign = if gap >= 0. { "+" } else { "" };
            meta.push(tr_fmt("Pace {gap} pp", &[("gap", &format!("{sign}{gap:.0}"))]).into());
        }

        let compact = self.compact_row();
        let meta_line = div()
            .mt(px(5.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_2()
            .gap_y_px()
            .font_features(crate::right_panel::tabular())
            .text_size(px(11.))
            .line_height(px(16.))
            .text_color(if f.hits_limit_before_reset && f.risk >= Risk::Watch {
                risk_ink(f.risk)
            } else {
                content(0.45)
            })
            .children(meta.into_iter().enumerate().map(|(i, part)| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(i > 0, |d| {
                        d.child(div().text_color(content(0.25)).child("·"))
                    })
                    .child(part)
            }));

        let head_left = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .when(!compact, |d| d.w(px(176.)).flex_shrink_0())
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(
                        icon(
                            if expanded {
                                "chevron-down"
                            } else {
                                "chevron-right"
                            },
                            11.,
                        )
                        .flex_shrink_0()
                        .text_color(content(0.4)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(content(0.85))
                            .child(title.clone()),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .font_features(crate::right_panel::tabular())
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(content(0.95))
                    .child(percent_text),
            );

        let bar = div()
            .min_w_0()
            .flex_1()
            .child(pace_bar(&f, self.show_remaining, 8.));

        let head_right = div()
            .flex()
            .items_center()
            .justify_end()
            .gap_2()
            .when(!compact, |d| d.w(px(164.)).flex_shrink_0())
            .child(status_chip(&f))
            .child(
                div()
                    .flex_shrink_0()
                    .font_features(crate::right_panel::tabular())
                    .text_size(px(11.))
                    .text_color(content(0.5))
                    .child(reset_cd),
            );

        let toggle_key = sample_key.clone();
        let row_id = SharedString::from(format!(
            "limits-window-{}-{}-{}",
            sample_key.provider, sample_key.account_id, sample_key.window_id
        ));
        let row_selector = format!(
            "limits-window-{}-{}",
            sample_key.provider, sample_key.window_id
        );
        let aria_label = if expanded {
            tr_fmt("Hide burndown curve for {window}", &[("window", &title)])
        } else {
            tr_fmt("Show burndown curve for {window}", &[("window", &title)])
        };

        let header_row = div()
            .id(row_id)
            .debug_selector(move || row_selector.clone())
            .role(Role::Button)
            .aria_label(aria_label)
            .cursor_pointer()
            .rounded_md()
            .mx(px(-6.))
            .px(px(6.))
            .py(px(4.))
            .hover(|s| s.bg(content(0.04)))
            .flex()
            .flex_col()
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.expanded_windows.remove(&toggle_key) {
                    this.expanded_windows.insert(toggle_key.clone());
                } else if this.hover.as_ref().is_some_and(|(k, _)| k == &toggle_key) {
                    this.hover = None;
                }
                cx.notify();
            }))
            .map(|d| {
                if compact {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(head_left)
                            .child(head_right),
                    )
                    .child(div().mt_2().child(bar))
                    .child(meta_line)
                } else {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_4()
                            .child(head_left)
                            .child(bar)
                            .child(head_right),
                    )
                    .child(div().pl(px(192.)).child(meta_line))
                }
            });

        let panel = expanded.then(|| {
            let curve =
                forecast::build_burndown(w, updated_at, now, self.sample_slice(&sample_key));
            let hover_frac = self
                .hover
                .as_ref()
                .filter(|(k, _)| k == &sample_key)
                .map(|(_, frac)| *frac);
            let slot = self
                .chart_slots
                .entry(sample_key.clone())
                .or_default()
                .clone();
            let weak_move = cx.weak_entity();
            let weak_exit = cx.weak_entity();
            let element = burndown::burndown_panel(
                sample_key,
                &f,
                curve,
                self.show_remaining,
                hover_frac,
                slot,
                move |key, frac, cx| {
                    let _ = weak_move.update(cx, |this, cx| {
                        let changed = this
                            .hover
                            .as_ref()
                            .is_none_or(|(k, f)| k != &key || (*f - frac).abs() > 0.004);
                        if changed {
                            this.hover = Some((key, frac));
                            cx.notify();
                        }
                    });
                },
                move |key, cx| {
                    let _ = weak_exit.update(cx, |this, cx| {
                        if this.hover.as_ref().is_some_and(|(k, _)| k == &key) {
                            this.hover = None;
                            cx.notify();
                        }
                    });
                },
            );
            if compact {
                element
            } else {
                div().pl(px(192.)).child(element).into_any_element()
            }
        });

        div()
            .flex()
            .flex_col()
            .child(header_row)
            .children(panel)
            .into_any_element()
    }

    fn banked_resets_section(
        &self,
        entry: &AccountEntry,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if entry.kind != Kind::Codex {
            return None;
        }
        let rows = resets::rows(entry.state.snapshot.as_ref());
        let action = entry.reset_action.as_ref();
        if rows.is_empty() && action.is_none() {
            return None;
        }
        let busy = action.is_some_and(resets::ResetAction::applying);
        let key = entry.key.clone();
        Some(
            div()
                .mt_3()
                .pt_3()
                .border_t_1()
                .border_color(content(0.04))
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(content(0.45))
                        .child(tr("Banked resets"))
                        .child(
                            div()
                                .font_features(crate::right_panel::tabular())
                                .child(tr_fmt("{count} available", &[("count", &rows.len())])),
                        ),
                )
                .children(rows.into_iter().map(|row| {
                    let confirming = self
                        .confirm_reset
                        .as_ref()
                        .is_some_and(|(k, r)| *k == key && *r == row.key);
                    let row_key = row.key.clone();
                    let row_key_apply = row.key.clone();
                    let key_confirm = key.clone();
                    let key_apply = key.clone();
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .rounded_lg()
                        .bg(content(0.03))
                        .border_1()
                        .border_color(content(0.05))
                        .px_3()
                        .py(px(6.))
                        .text_size(px(11.))
                        .child(div().text_color(content(0.8)).child(row.title))
                        .child(if confirming {
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    secondary_button(
                                        SharedString::from(format!(
                                            "limits-reset-cancel-{row_key}"
                                        )),
                                        tr("Cancel"),
                                        false,
                                        busy,
                                    )
                                    .child(tr("Cancel"))
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.confirm_reset = None;
                                            cx.notify();
                                        },
                                    )),
                                )
                                .child(
                                    primary_button(
                                        SharedString::from(format!(
                                            "limits-reset-apply-{row_key_apply}"
                                        )),
                                        tr("Confirm reset"),
                                        busy,
                                    )
                                    .child(tr("Confirm"))
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.confirm_reset = None;
                                            if let Some(center) = accounts::get(cx) {
                                                center.update(cx, |center, cx| {
                                                    center.consume_reset(
                                                        key_apply.clone(),
                                                        &row_key_apply,
                                                        cx,
                                                    );
                                                });
                                            }
                                            cx.notify();
                                        },
                                    )),
                                )
                                .into_any_element()
                        } else {
                            secondary_button(
                                SharedString::from(format!("limits-reset-use-{row_key}")),
                                tr("Use reset"),
                                false,
                                busy,
                            )
                            .child(tr("Use reset"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.confirm_reset = Some((key_confirm.clone(), row_key.clone()));
                                cx.notify();
                            }))
                            .into_any_element()
                        })
                }))
                .children(action.and_then(|a| a.message()).map(|msg| {
                    div()
                        .id("limits-reset-result")
                        .role(Role::Status)
                        .text_size(px(11.))
                        .text_color(
                            if action.is_some_and(|a| a.result.as_ref().is_some_and(Result::is_err))
                            {
                                warning_ink()
                            } else {
                                content(0.65)
                            },
                        )
                        .child(msg.to_owned())
                }))
                .into_any_element(),
        )
    }

    fn unmetered_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let providers: Vec<Kind> = Kind::ALL.into_iter().filter(|k| !k.quota_probe()).collect();
        div()
            .id("limits-unmetered")
            .debug_selector(|| "limits-unmetered".into())
            .mt_6()
            .rounded_xl()
            .border_1()
            .border_color(content(0.05))
            .bg(content(0.02))
            .px_4()
            .py_3()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex_basis(px(280.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(content(0.7))
                            .child(tr("Providers without plan limits")),
                    )
                    .child(
                        div()
                            .mt_1()
                            .text_size(px(11.))
                            .line_height(px(16.))
                            .text_color(content(0.45))
                            .child(tr(
                                "These providers use API keys or unmetered sessions. View token volume and estimated costs in Statistics.",
                            )),
                    )
                    .child(
                        div()
                            .mt_2()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .children(providers.into_iter().map(|kind| {
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .rounded_full()
                                    .bg(content(0.04))
                                    .border_1()
                                    .border_color(content(0.05))
                                    .px_2()
                                    .py(px(2.))
                                    .text_size(px(11.))
                                    .text_color(content(0.55))
                                    .child(provider_icon(kind.id(), 12.))
                                    .child(kind.label())
                            })),
                    ),
            )
            .child(
                secondary_button("limits-open-statistics", tr("Open Statistics"), false, false)
                    .debug_selector(|| "limits-open-statistics".into())
                    .gap(px(6.))
                    .child(icon("chart-square", 12.))
                    .child(tr("Open Statistics"))
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.emit(PlanLimitsEvent::OpenStatistics);
                    })),
            )
            .into_any_element()
    }
}

impl Render for PlanLimits {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = usage::now_ms();
        let (entries, overview) = self.collect_entries(now, cx);
        let any_fetching = entries.iter().any(|e| e.state.fetching);

        // Group entries by provider in `Kind::ALL` order.
        let mut cards = Vec::new();
        let mut by_provider: std::collections::HashMap<Kind, Vec<AccountEntry>> =
            std::collections::HashMap::new();
        for entry in entries {
            if self.filter == FilterMode::AtRisk && !entry.needs_attention {
                continue;
            }
            by_provider.entry(entry.kind).or_default().push(entry);
        }
        for kind in Kind::ALL.into_iter().filter(|k| k.quota_probe()) {
            if let Some(group) = by_provider.remove(&kind) {
                cards.push(self.provider_card(kind, group, now, cx));
            }
        }

        div()
            .id("plan-limits-page")
            .debug_selector(|| "plan-limits-page".into())
            .relative()
            .min_w_0()
            .child(self.frame.layout_probe())
            .child(self.toolbar(&overview, any_fetching, now, cx))
            .child(self.overview_tiles(&overview, now))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .when(cards.is_empty(), |d| {
                        d.child(
                            div()
                                .rounded_xl()
                                .border_1()
                                .border_color(content(0.06))
                                .bg(content(0.025))
                                .px_4()
                                .py_6()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(content(0.75))
                                        .child(if self.filter == FilterMode::AtRisk {
                                            tr("No accounts are currently at risk.")
                                        } else {
                                            tr("No subscription quota providers found.")
                                        }),
                                )
                                .when(self.filter == FilterMode::AtRisk, |d| {
                                    d.child(
                                        secondary_button(
                                            "limits-show-all",
                                            tr("Show all accounts"),
                                            false,
                                            false,
                                        )
                                        .child(tr("Show all accounts"))
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.filter = FilterMode::All;
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                }),
                        )
                    })
                    .children(cards),
            )
            .child(self.unmetered_section(cx))
    }
}

fn segmented_control<T: Copy + PartialEq + 'static>(
    id: &'static str,
    label: &'static str,
    value: T,
    options: Vec<(T, &'static str)>,
    change: impl Fn(T, &mut gpui::App) + Clone + 'static,
) -> AnyElement {
    div()
        .id(id)
        .role(Role::RadioGroup)
        .aria_label(label)
        .flex()
        .gap(px(2.))
        .rounded_md()
        .bg(content(0.035))
        .p(px(2.))
        .text_size(px(12.))
        .line_height(px(16.))
        .children(options.into_iter().enumerate().map(|(index, (opt, text))| {
            let selected = opt == value;
            let change = change.clone();
            div()
                .id(SharedString::from(format!("{id}-{index}")))
                .debug_selector(move || format!("{id}-{index}"))
                .role(Role::RadioButton)
                .aria_label(text)
                .aria_selected(selected)
                .flex_shrink_0()
                .whitespace_nowrap()
                .rounded(px(5.))
                .px_2p5()
                .py_1()
                .cursor_pointer()
                .map(|d| {
                    if selected {
                        d.bg(content(0.1)).text_color(content(1.))
                    } else {
                        d.text_color(content(0.5))
                            .hover(|s| s.bg(content(0.05)).text_color(content(1.)))
                    }
                })
                .child(text)
                .on_click(move |_, _, cx| change(opt, cx))
        }))
        .into_any_element()
}

fn mask_email(email: &str) -> String {
    let Some((local, domain)) = email.split_once('@') else {
        return "•••".into();
    };
    let prefix: String = local.chars().take(2).collect();
    format!("{prefix}•••@{domain}")
}
