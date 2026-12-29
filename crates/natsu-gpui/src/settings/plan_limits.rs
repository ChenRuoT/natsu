//! Settings › Plan limits: a dashboard that fits one screen. Four tiles, one
//! chart and one table, which lists the quota windows or, for the same place
//! on the page, what the turns saved by Natsu used by model or by project.
//! Picking a window points the chart and those lists at it. Reads only the
//! shared `Accounts` cache unless the user explicitly clicks Refresh.
mod breakdown;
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
    AnyElement, Context, EventEmitter, Live, Render, Role, SharedString, Subscription, Task,
    Window, div, prelude::*, px,
};
use natsu_core::{
    accounts as core_accounts,
    i18n::{locale, tr, tr_fmt},
    provider::Kind,
    usage::{
        self, QuotaSample, QuotaSampleKey,
        forecast::{self, Risk, WindowForecast},
        statistics::{Format, Range},
    },
};
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use widgets::{
    duration_text, format_clock_time, group_title, ok_color, risk_bar_color, warning_color,
    window_title,
};

/// A window at least this tall has room for the chart over a full table.
const ROOM_FOR_CHART: f32 = 900.;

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

/// What the table lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum View {
    #[default]
    Providers,
    Models,
    Projects,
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
    meters: Vec<Meter>,
}

/// One quota window of an account, as the tiles, the chart and the table show
/// it.
#[derive(Clone)]
struct Meter {
    key: QuotaSampleKey,
    kind: Kind,
    /// The provider, its account when there are several, and the model group.
    name: SharedString,
    /// The CLI's name of the model group.
    scope: Option<String>,
    title: SharedString,
    window: usage::Window,
    updated_at: i64,
    forecast: WindowForecast,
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
    soonest_eta: Option<(i64, Meter)>,
    earliest_reset: Option<(i64, Meter)>,
    attention_count: usize,
    latest_updated_at: i64,
}

pub(crate) struct PlanLimits {
    filter: FilterMode,
    view: View,
    /// The period of the model and project lists while no window is picked.
    range: Range,
    /// The window the chart and those lists are about; every one for `None`.
    selected: Option<QuotaSampleKey>,
    /// The user's choice; by default the chart shows where it has room.
    chart_open: Option<bool>,
    /// Lists every model or project instead of the largest.
    all_rows: bool,
    /// By default the quiet providers show only when there is nothing else.
    idle_open: Option<bool>,
    unmetered_open: bool,
    show_remaining: bool,
    mask_emails: bool,
    project: String,
    confirm_reset: Option<(Key, String)>,
    confirm_query: bool,
    query_place: QueryPlace,
    revealed_emails: HashSet<(Kind, String)>,
    history: HashMap<QuotaSampleKey, Vec<QuotaSample>>,
    window_use: breakdown::WindowUse,
    /// The pointer over the chart, as a part of its width.
    hover: Option<f32>,
    last_sample_revision: u64,
    history_loading: bool,
    history_reload_queued: bool,
    /// Which windows the trend shows; the long ones until one is picked.
    trend_span: Option<trend::Span>,
    trend_colors: HashMap<String, usize>,
    chart_slot: AnchorSlot,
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
            view: View::Providers,
            range: Range::Week,
            selected: None,
            chart_open: None,
            all_rows: false,
            idle_open: None,
            unmetered_open: false,
            show_remaining,
            mask_emails,
            project,
            confirm_reset: None,
            confirm_query: false,
            query_place: QueryPlace::default(),
            revealed_emails: Default::default(),
            history: HashMap::new(),
            window_use: Default::default(),
            hover: None,
            last_sample_revision: initial_rev,
            history_loading: false,
            history_reload_queued: false,
            trend_span: None,
            trend_colors: HashMap::new(),
            chart_slot: AnchorSlot::default(),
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

    /// Too narrow for every column of the table: each window stacks its figures.
    fn stacked(&self) -> bool {
        self.frame
            .get()
            .is_some_and(|bounds| bounds.size.width < px(860.))
    }

    /// Points the chart and the lists at a window, or back at all of them.
    fn select(&mut self, key: Option<QuotaSampleKey>, cx: &mut Context<Self>) {
        if key.is_some() && self.chart_open == Some(false) {
            self.chart_open = None;
        }
        self.selected = key;
        self.hover = None;
        self.all_rows = false;
        cx.notify();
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
        let mut overview = Overview::default();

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
            let several = account_list.len() > 1;
            for account in account_list {
                let label = widgets::account_label(&account);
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
                let base = if several {
                    format!("{} · {label}", kind.label())
                } else {
                    kind.label().to_owned()
                };
                let meters = self.meters(kind, &account.id, &key.billing, &base, &state, now);
                let worst_risk = meters.iter().map(|meter| meter.forecast.risk).max();
                // A provider that was never connected needs no attention.
                let has_error = state.error.as_ref().is_some_and(|e| !e.unavailable);
                let needs_attention = has_error || worst_risk.is_some_and(|r| r >= Risk::Watch);
                if needs_attention {
                    overview.attention_count += 1;
                }
                if let Some(snapshot) = &state.snapshot {
                    overview.latest_updated_at =
                        overview.latest_updated_at.max(snapshot.updated_at);
                }
                for meter in &meters {
                    let f = &meter.forecast;
                    if f.hits_limit_before_reset
                        && let Some(eta) = f.eta_ms
                        && overview
                            .soonest_eta
                            .as_ref()
                            .is_none_or(|(at, _)| eta < *at)
                    {
                        overview.soonest_eta = Some((eta, meter.clone()));
                    }
                    if let Some(reset) = meter.window.resets_at.filter(|at| *at > now)
                        && overview
                            .earliest_reset
                            .as_ref()
                            .is_none_or(|(at, _)| reset < *at)
                    {
                        overview.earliest_reset = Some((reset, meter.clone()));
                    }
                }
                let reset_action = center.reset_actions.get(&key).cloned();
                entries.push(AccountEntry {
                    kind,
                    label,
                    id: account.id,
                    key,
                    state,
                    plan,
                    email,
                    suggestion,
                    needs_attention,
                    reset_action,
                    meters,
                });
            }
        }
        (entries, overview)
    }

    /// An account's windows in the order its snapshot has them.
    fn meters(
        &self,
        kind: Kind,
        account: &str,
        billing: &str,
        base: &str,
        state: &Cached,
        now: i64,
    ) -> Vec<Meter> {
        let Some(snapshot) = &state.snapshot else {
            return Vec::new();
        };
        let updated_at = snapshot.updated_at;
        let meter = |key: QuotaSampleKey, scope: Option<&str>, label, w: &usage::Window| Meter {
            kind,
            name: match scope {
                Some(scope) => format!("{base} · {}", group_title(scope)).into(),
                None => base.to_owned().into(),
            },
            scope: scope.map(str::to_owned),
            title: window_title(w.minutes, label),
            window: w.clone(),
            updated_at,
            forecast: self.window_forecast(&key, w, updated_at, now),
            key,
        };
        let shared = summary_windows(snapshot).map(|w| {
            let key = QuotaSampleKey::summary(kind.id(), account, billing, w.minutes);
            meter(key, None, None, w)
        });
        let grouped = snapshot.groups.iter().flat_map(|group| {
            group.windows.iter().map(|item| {
                let w = &item.window;
                let key = QuotaSampleKey::grouped(
                    kind.id(),
                    account,
                    billing,
                    &group.name,
                    &item.id,
                    w.minutes,
                );
                meter(key, Some(&group.name), item.label.as_deref(), w)
            })
        });
        shared.chain(grouped).collect()
    }

    fn toolbar(
        &self,
        overview: &Overview,
        fetching: bool,
        chart: bool,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
        let pressed = |on: bool| {
            if on {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            }
        };
        let chart_label = if chart {
            tr("Hide chart")
        } else {
            tr("Show chart")
        };
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(div().flex_1().min_w_0().flex().child(mode))
            .child(self.updated_line(overview, fetching, now))
            .child(
                toolbar_action("limits-toggle-chart", chart_label, "chart-square", chart)
                    .aria_toggled(pressed(chart))
                    .tip(chart_label)
                    .when(chart, |d| d.bg(content(0.06)))
                    .tab_index(0)
                    .focus_visible(crate::theme::focus_ring)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.chart_open = Some(!chart);
                        this.hover = None;
                        cx.notify();
                    })),
            )
            .child(
                toolbar_action(
                    "limits-toggle-mask",
                    tr("Mask account emails"),
                    "eye",
                    self.mask_emails,
                )
                .aria_toggled(pressed(self.mask_emails))
                .tip(tr("Mask account emails"))
                .when(self.mask_emails, |d| d.bg(content(0.06)))
                .tab_index(0)
                .focus_visible(crate::theme::focus_ring)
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
                toolbar_action("limits-refresh-all", tr("Refresh"), "refresh-cw", fetching)
                    .tip(tr("Refresh"))
                    .tab_index(0)
                    .focus_visible(crate::theme::focus_ring)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_all(cx))),
            )
            .into_any_element()
    }

    /// The figures to act on first. Each tile leads to what it is about.
    fn overview_tiles(&self, overview: &Overview, now: i64, cx: &mut Context<Self>) -> AnyElement {
        #[derive(Clone)]
        enum Lead {
            Window(QuotaSampleKey),
            AtRisk,
            Models,
        }
        struct Tile {
            label: &'static str,
            value: String,
            note: String,
            mark: Option<gpui::Hsla>,
            strong: bool,
            lead: Option<Lead>,
        }
        let at = |at: i64, meter: &Meter| {
            let target = format!("{} · {}", meter.kind.label(), meter.title);
            let time = format_clock_time(at, now);
            tr_fmt("{target} · {time}", &[("target", &target), ("time", &time)])
        };
        let soonest = match &overview.soonest_eta {
            Some((eta, meter)) => Tile {
                label: tr("Soonest limit"),
                value: duration_text(eta.saturating_sub(now)),
                note: at(*eta, meter),
                mark: Some(risk_bar_color(meter.forecast.risk).opacity(1.)),
                strong: true,
                lead: Some(Lead::Window(meter.key.clone())),
            },
            None => Tile {
                label: tr("Soonest limit"),
                value: "—".into(),
                note: tr("No window projected to hit 100%").into(),
                mark: None,
                strong: false,
                lead: None,
            },
        };
        let reset = match &overview.earliest_reset {
            Some((reset, meter)) => Tile {
                label: tr("Earliest reset"),
                value: duration_text(reset.saturating_sub(now)),
                note: at(*reset, meter),
                mark: None,
                strong: false,
                lead: Some(Lead::Window(meter.key.clone())),
            },
            None => Tile {
                label: tr("Earliest reset"),
                value: "—".into(),
                note: tr("No active reset timers").into(),
                mark: None,
                strong: false,
                lead: None,
            },
        };
        let filtered = self.filter == FilterMode::AtRisk;
        let healthy = overview.attention_count == 0;
        let attention = Tile {
            label: tr("Needs attention"),
            value: overview.attention_count.to_string(),
            note: if filtered {
                tr("Showing only these accounts").into()
            } else if overview.latest_updated_at == 0 {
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
            strong: filtered,
            lead: (filtered || !healthy).then_some(Lead::AtRisk),
        };
        let (value, note) = match self.recorded(Range::Week) {
            None => ("—".into(), tr("Loading…").into()),
            Some(Err(_)) => ("—".into(), tr("Could not read the saved turns.").into()),
            Some(Ok(week)) => (
                Format::new(locale()).compact(week.total.tokens()),
                breakdown::turns_note(&week.total),
            ),
        };
        let week = Tile {
            label: tr("Tokens, last 7 days"),
            value,
            note,
            mark: None,
            strong: false,
            lead: Some(Lead::Models),
        };
        div()
            .id("limits-overview")
            .role(Role::Region)
            .aria_label(tr("Plan limits overview"))
            .mt_3()
            .min_w_0()
            .grid()
            .grid_cols(if self.stacked() { 2 } else { 4 })
            .gap_1p5()
            .children(
                [soonest, reset, attention, week]
                    .into_iter()
                    .enumerate()
                    .map(|(index, tile)| {
                        let wash = tile
                            .strong
                            .then(|| tile.mark.unwrap_or(content(1.)).opacity(0.1));
                        let frame = div()
                            .id(SharedString::from(format!("limits-kpi-{index}")))
                            .debug_selector(move || format!("limits-kpi-{index}"))
                            .when_some(wash, |d, color| d.bg(color))
                            .when_some(tile.lead, |d, lead| {
                                d.role(Role::Button)
                                    .aria_label(format!("{} {}", tile.label, tile.value))
                                    .cursor_pointer()
                                    .when(!tile.strong, |d| d.hover(|s| s.bg(content(0.05))))
                                    .tab_index(0)
                                    .focus_visible(crate::theme::focus_ring)
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| match lead.clone() {
                                            Lead::Window(key) => this.select(Some(key), cx),
                                            Lead::AtRisk => {
                                                this.filter = match this.filter {
                                                    FilterMode::All => FilterMode::AtRisk,
                                                    FilterMode::AtRisk => FilterMode::All,
                                                };
                                                this.view = View::Providers;
                                                cx.notify();
                                            }
                                            Lead::Models => {
                                                if this.view == View::Providers {
                                                    this.view = View::Models;
                                                }
                                                this.range = Range::Week;
                                                this.select(None, cx);
                                            }
                                        },
                                    ))
                            });
                        metric_tile(
                            frame,
                            tile.label,
                            tile.value,
                            tile.note,
                            tile.mark,
                            tile.strong,
                        )
                    }),
            )
            .into_any_element()
    }

    /// When the figures were read.
    fn updated_line(&self, overview: &Overview, fetching: bool, now: i64) -> AnyElement {
        let text = if fetching {
            tr("Refreshing…").to_owned()
        } else if overview.latest_updated_at == 0 {
            String::new()
        } else {
            match (now - overview.latest_updated_at).max(0) / 60_000 {
                0 => tr("Updated just now").to_owned(),
                minutes @ 1..60 => tr_fmt("Updated {minutes}m ago", &[("minutes", &minutes)]),
                minutes => tr_fmt("Updated {hours}h ago", &[("hours", &(minutes / 60))]),
            }
        };
        div()
            .id("limits-updated")
            .role(Role::Status)
            // It ages every minute, which is not news.
            .aria_live(Live::Off)
            .pr_2()
            .whitespace_nowrap()
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(content(0.45))
            .child(text)
            .into_any_element()
    }
}

impl Render for PlanLimits {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = usage::now_ms();
        let (entries, overview) = self.collect_entries(now, cx);
        self.load_window_use(&entries, now, cx);
        let fetching = entries.iter().any(|e| e.state.fetching);
        let selected = self.selected.as_ref().and_then(|key| {
            let mut meters = entries.iter().flat_map(|entry| &entry.meters);
            meters.find(|meter| meter.key == *key).cloned()
        });

        let room = window.viewport_size().height >= px(ROOM_FOR_CHART);
        let open = self.chart_open.unwrap_or(room || selected.is_some());
        let chart = open.then(|| match &selected {
            Some(meter) => Some(self.burndown(meter, now, cx)),
            None => {
                let at_risk = self.filter == FilterMode::AtRisk;
                let shown = entries.iter().filter(|e| !at_risk || e.needs_attention);
                let meters: Vec<&Meter> = shown.flat_map(|entry| &entry.meters).collect();
                let series = self.trend_series(&meters, now);
                self.trend(series, now, cx)
            }
        });
        let table = self.table(entries, selected, now, cx);
        div()
            .id("plan-limits-page")
            .debug_selector(|| "plan-limits-page".into())
            .relative()
            .min_w_0()
            .child(self.frame.width_probe(cx.entity_id()))
            .child(self.toolbar(&overview, fetching, open, now, cx))
            .children(
                self.query_notice(QueryPlace::Page, cx)
                    .map(|notice| div().mt_3().child(notice)),
            )
            .child(self.overview_tiles(&overview, now, cx))
            .children(chart.flatten().map(|chart| div().mt_3().child(chart)))
            .child(table)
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
