//! Settings › Plan limits.
//! Subscription quotas, pacing and forecasts for every provider and account,
//! drawn with the parts Statistics uses. Reads only the shared `Accounts`
//! cache unless the user explicitly clicks Refresh.
mod attribution;
mod burndown;
mod plot;
mod table;
#[cfg(test)]
mod tests;
mod trend;
pub(crate) mod widgets;

use crate::{
    accounts::{
        self, Accounts, Cached, Key,
        claude_quota::{Answer, notice_view},
        resets,
    },
    popover::AnchorSlot,
    settings::charts::{Choice, metric_tile, segmented, toolbar_action},
    swarm::Tip,
    theme::*,
};
use gpui::{
    AnyElement, Context, EventEmitter, Render, Role, SharedString, Subscription, Task, Window, div,
    prelude::*, px,
};
use natsu_core::{
    accounts as core_accounts,
    i18n::{tr, tr_fmt},
    provider::Kind,
    usage::{
        self, QuotaSample, QuotaSampleKey,
        forecast::{self, Risk},
    },
};
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use widgets::{
    duration_text, format_clock_time, ok_color, risk_bar_color, warning_color, window_title,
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
    suggestion: Option<(core_accounts::Account, accounts::Status)>,
    needs_attention: bool,
    reset_action: Option<resets::ResetAction>,
}

impl AccountEntry {
    /// Nothing to show for this account yet: it is not connected, or no one
    /// has asked for its quota. A failed check still counts as something.
    fn idle(&self) -> bool {
        self.state.snapshot.is_none()
            && match &self.state.error {
                Some(error) => error.unavailable,
                None => !self.state.fetching,
            }
    }
}

/// Where the question about reading Claude's quota appears: by the Refresh
/// that raised it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum QueryPlace {
    Page,
    #[default]
    Provider,
}

#[derive(Default)]
struct Overview {
    soonest_eta: Option<(i64, String, Risk)>,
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
    confirm_query: bool,
    query_place: QueryPlace,
    revealed_emails: HashSet<(Kind, String)>,
    expanded_windows: HashSet<QuotaSampleKey>,
    history: HashMap<QuotaSampleKey, Vec<QuotaSample>>,
    chart_slots: HashMap<QuotaSampleKey, AnchorSlot>,
    window_use: attribution::WindowUse,
    hover: Option<(QuotaSampleKey, f32)>,
    last_sample_revision: u64,
    history_loading: bool,
    history_reload_queued: bool,
    /// Which windows the trend shows; the long ones until one is picked.
    trend_span: Option<trend::Span>,
    trend_focus: Option<String>,
    trend_hover: Option<f32>,
    trend_colors: HashMap<String, usize>,
    trend_slot: AnchorSlot,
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
                    this.window_use.expire();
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
            confirm_query: false,
            query_place: QueryPlace::default(),
            revealed_emails: Default::default(),
            expanded_windows: Default::default(),
            history: HashMap::new(),
            chart_slots: HashMap::new(),
            window_use: Default::default(),
            hover: None,
            last_sample_revision: initial_rev,
            history_loading: false,
            history_reload_queued: false,
            trend_span: None,
            trend_focus: None,
            trend_hover: None,
            trend_colors: HashMap::new(),
            trend_slot: AnchorSlot::default(),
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

    /// Too narrow for the table's columns: each window stacks its figures.
    fn stacked(&self) -> bool {
        self.frame
            .get()
            .is_some_and(|bounds| bounds.size.width < px(700.))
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
        self.ask_for_quota(Kind::Claude, QueryPlace::Page, cx);
        self.window_use.expire();
        cx.notify();
    }

    fn refresh_provider(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let Some(center) = accounts::get(cx) else {
            return;
        };
        center.update(cx, |center, cx| {
            self.refresh_provider_inner(center, kind, true, cx);
        });
        self.ask_for_quota(kind, QueryPlace::Provider, cx);
        self.window_use.expire();
        cx.notify();
    }

    /// A Claude token login reports its quota only in a reply. Refresh has
    /// checked the login; ask before sending the message that reads the rest.
    fn ask_for_quota(&mut self, kind: Kind, place: QueryPlace, cx: &gpui::App) {
        if accounts::get(cx).is_some_and(|center| center.read(cx).may_ask_for_quota(kind)) {
            self.confirm_query = true;
            self.query_place = place;
        }
    }

    fn query_notice(&self, place: QueryPlace, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.query_place != place {
            return None;
        }
        let notice = accounts::get(cx)?
            .read(cx)
            .quota_notice(self.confirm_query)?;
        let this = cx.weak_entity();
        Some(
            notice_view("limits-claude-quota", notice, move |answer, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.confirm_query = answer == Answer::Retry;
                    if let Some(center) = accounts::get(cx) {
                        center.update(cx, |center, cx| match answer {
                            Answer::Send => center.query_claude_quota(cx),
                            Answer::Close => center.close_quota_notice(cx),
                            Answer::Retry => {}
                        });
                    }
                    cx.notify();
                });
            })
            .into_any_element(),
        )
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
            return (Vec::new(), Overview::default());
        };
        let center = center_entity.read(cx);
        let mut entries = Vec::new();
        let mut soonest_eta: Option<(i64, String, Risk)> = None;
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
                    label: "Default account".into(),
                }]
            };
            for account in account_list {
                let key = Key::new(kind, center.profile(&account.id), None);
                let state = center.usage.get(&key).cloned().unwrap_or_default();
                let identity = center.shown_identity(kind, &account.id);
                let plan = identity.and_then(|id| id.plan.clone());
                let email = identity.and_then(|id| id.email.clone());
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
                // A provider that was never connected needs no attention.
                let has_error = state.error.as_ref().is_some_and(|e| !e.unavailable);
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
                            && soonest_eta.as_ref().is_none_or(|(cur, ..)| eta < *cur)
                        {
                            soonest_eta = Some((eta, name.clone(), f.risk));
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
                    label: widgets::account_label(&account),
                    id: account.id,
                    key,
                    state,
                    plan,
                    email,
                    suggestion,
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

    fn toolbar(&self, any_fetching: bool, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let mode = segmented(
            "limits-display-mode",
            tr("Meter display"),
            &self.show_remaining,
            vec![
                Choice::text(false, tr("Used")),
                Choice::text(true, tr("Remaining")),
            ],
            move |remaining, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.show_remaining = remaining;
                    cx.emit(PlanLimitsEvent::SetShowRemaining(remaining));
                    cx.notify();
                });
            },
        );
        let this = cx.weak_entity();
        let filter = segmented(
            "limits-filter",
            tr("Filter accounts"),
            &self.filter,
            vec![
                Choice::text(FilterMode::All, tr("All")),
                Choice::text(FilterMode::AtRisk, tr("At risk")),
            ],
            move |filter, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.filter = filter;
                    cx.notify();
                });
            },
        );
        div()
            .flex()
            .items_start()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .gap_x_3()
                    .gap_y_2()
                    .child(mode)
                    .child(filter),
            )
            .child(
                toolbar_action(
                    "limits-toggle-mask",
                    tr("Mask account emails"),
                    "eye",
                    self.mask_emails,
                )
                .aria_toggled(if self.mask_emails {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .tip(tr("Mask account emails"))
                .when(self.mask_emails, |d| d.bg(content(0.06)))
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
                toolbar_action(
                    "limits-refresh-all",
                    tr("Refresh"),
                    "refresh-cw",
                    any_fetching,
                )
                .tip(tr("Refresh"))
                .on_click(cx.listener(|this, _, _, cx| this.refresh_all(cx))),
            )
            .into_any_element()
    }

    fn overview_tiles(&self, overview: &Overview, now: i64) -> AnyElement {
        struct Tile {
            label: &'static str,
            value: String,
            note: String,
            mark: Option<gpui::Hsla>,
            urgent: bool,
        }
        let soonest = match &overview.soonest_eta {
            Some((at, label, risk)) => {
                let clock = format_clock_time(*at, now);
                Tile {
                    label: tr("Soonest limit"),
                    value: duration_text(at.saturating_sub(now)),
                    note: tr_fmt("{target} · {time}", &[("target", label), ("time", &clock)]),
                    mark: Some(risk_bar_color(*risk).opacity(1.)),
                    urgent: true,
                }
            }
            None => Tile {
                label: tr("Soonest limit"),
                value: "—".into(),
                note: tr("No window projected to hit 100%").into(),
                mark: None,
                urgent: false,
            },
        };
        let reset = match &overview.earliest_reset {
            Some((at, label)) => (
                duration_text(at.saturating_sub(now)),
                tr_fmt(
                    "{target} · {time}",
                    &[("target", label), ("time", &format_clock_time(*at, now))],
                ),
            ),
            None => ("—".into(), tr("No active reset timers").into()),
        };
        let healthy = overview.attention_count == 0;
        let tiles = [
            soonest,
            Tile {
                label: tr("Earliest reset"),
                value: reset.0,
                note: reset.1,
                mark: None,
                urgent: false,
            },
            Tile {
                label: tr("Needs attention"),
                value: overview.attention_count.to_string(),
                note: if overview.latest_updated_at == 0 {
                    tr("No quota data yet").into()
                } else if healthy {
                    tr("All tracked accounts look healthy").into()
                } else {
                    tr("Ahead of pace, low, or error").into()
                },
                mark: match (overview.latest_updated_at, healthy) {
                    (_, false) => Some(warning_color(1.)),
                    (0, true) => None,
                    (_, true) => Some(ok_color(1.)),
                },
                urgent: false,
            },
            Tile {
                label: tr("Banked resets"),
                value: overview.banked_resets.to_string(),
                note: if overview.banked_resets > 0 {
                    tr("Codex resets ready to use").into()
                } else {
                    tr("No banked resets available").into()
                },
                mark: None,
                urgent: false,
            },
        ];
        div()
            .id("limits-overview")
            .role(Role::Region)
            .aria_label(tr("Plan limits overview"))
            .mt_4()
            .min_w_0()
            .grid()
            .grid_cols(if self.narrow() { 2 } else { 4 })
            .gap_1p5()
            .children(tiles.into_iter().enumerate().map(|(index, tile)| {
                let frame = div()
                    .id(SharedString::from(format!("limits-kpi-{index}")))
                    .when_some(tile.mark.filter(|_| tile.urgent), |d, color| {
                        d.bg(color.opacity(0.1))
                    });
                metric_tile(
                    frame,
                    tile.label,
                    tile.value,
                    tile.note,
                    tile.mark,
                    tile.urgent,
                )
            }))
            .into_any_element()
    }

    /// When the figures were read, where Statistics puts its period.
    fn updated_line(&self, overview: &Overview, any_fetching: bool, now: i64) -> AnyElement {
        let updated = (overview.latest_updated_at > 0).then(|| {
            match (now - overview.latest_updated_at).max(0) / 60_000 {
                0 => tr("Updated just now").to_owned(),
                minutes @ 1..60 => tr_fmt("Updated {minutes}m ago", &[("minutes", &minutes)]),
                minutes => tr_fmt("Updated {hours}h ago", &[("hours", &(minutes / 60))]),
            }
        });
        let parts: Vec<String> = updated
            .into_iter()
            .chain(any_fetching.then(|| tr("Refreshing…").to_owned()))
            .collect();
        div()
            .id("limits-updated")
            .role(Role::Status)
            .py_2()
            .min_h(px(32.))
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(content(0.45))
            .child(parts.join(" · "))
            .into_any_element()
    }
}

impl Render for PlanLimits {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = usage::now_ms();
        let (entries, overview) = self.collect_entries(now, cx);
        let any_fetching = entries.iter().any(|e| e.state.fetching);
        let at_risk = self.filter == FilterMode::AtRisk;
        let mut series = self.trend_series(&entries, now);
        if at_risk {
            let calm: HashSet<_> = entries
                .iter()
                .filter(|entry| !entry.needs_attention)
                .map(|entry| (entry.kind, entry.id.clone()))
                .collect();
            series.retain(|s| !calm.contains(&s.account()));
        }
        let trend = self.trend(series, now, cx);

        // Providers in `Kind::ALL` order; one with nothing to show on any of
        // its accounts goes to the quiet list below the table.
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
        if at_risk {
            for (_, accounts) in &mut metered {
                accounts.retain(|entry| entry.needs_attention);
            }
            metered.retain(|(_, accounts)| !accounts.is_empty());
        }

        let windows = self.windows_section(metered, now, cx);
        div()
            .id("plan-limits-page")
            .debug_selector(|| "plan-limits-page".into())
            .relative()
            .min_w_0()
            .child(self.frame.layout_probe())
            .child(self.toolbar(any_fetching, cx))
            .children(
                self.query_notice(QueryPlace::Page, cx)
                    .map(|notice| div().mt_3().child(notice)),
            )
            .child(self.overview_tiles(&overview, now))
            .child(self.updated_line(&overview, any_fetching, now))
            .children(trend)
            .child(windows)
            .when(!at_risk && !idle.is_empty(), |d| {
                d.child(self.idle_section(idle, cx))
            })
            .child(self.unmetered_section(cx))
    }
}

/// The summary windows that no group repeats. They are the tightest of the
/// groups, so an equal one would only show the same quota twice.
fn summary_windows(snapshot: &usage::Snapshot) -> impl Iterator<Item = &usage::Window> {
    snapshot.windows.iter().filter(|w| {
        !snapshot
            .groups
            .iter()
            .flat_map(|g| &g.windows)
            .any(|item| item.window == **w)
    })
}

fn mask_email(email: &str) -> String {
    let Some((local, domain)) = email.split_once('@') else {
        return "•••".into();
    };
    let prefix: String = local.chars().take(2).collect();
    format!("{prefix}•••@{domain}")
}
