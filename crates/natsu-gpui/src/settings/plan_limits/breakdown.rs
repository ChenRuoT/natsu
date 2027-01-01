//! What used the quotas: the turns Natsu saved, by model or by project, in the
//! place of the window table. A picked window narrows them to its cycle. The
//! turns are read on a worker and summed once per reading.
use super::{
    AccountEntry, Meter, PlanLimits, View,
    table::{ROW, block_row, cell, number},
};
use crate::{
    accounts,
    settings::{
        charts::{empty, heading, provider_title},
        usage_stats::load_turns,
    },
    swarm::Tip,
    theme::*,
};
use chrono::Local;
use gpui::{
    AnyElement, App, Context, Div, FontWeight, Role, SharedString, Stateful, Task, div, prelude::*,
    px, relative,
};
use natsu_core::{
    accounts as core_accounts,
    i18n::{locale, tr, tr_fmt},
    onboarding::project_name,
    provider::Kind,
    usage::{
        QuotaSampleKey,
        attribution::{Attribution, Share, attributable, attribute, recorded},
        quota_estimate,
        statistics::{self as stats, Range, Totals, UsageTurn},
    },
};
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

/// Rows before the rest are summed in one line, which opens them.
const ROWS: usize = 8;
/// Column widths; the name takes the rest.
const SHARE: f32 = 156.;
const TOKENS: f32 = 84.;
const QUOTA: f32 = 148.;
const TURNS: f32 = 64.;
const CACHED: f32 = 84.;
/// Turns finished while the page is open show up after this long.
const REREAD_MS: i64 = 5 * 60_000;

/// The saved turns and what they came to for each window and period.
#[derive(Default)]
pub(super) struct WindowUse {
    turns: Option<Vec<UsageTurn>>,
    /// How far back `turns` reach.
    since: i64,
    read_at: i64,
    error: Option<String>,
    /// Newer turns may exist. The old figures stay up until they are read.
    stale: bool,
    load: Option<(Arc<AtomicBool>, Task<()>)>,
    windows: HashMap<QuotaSampleKey, (Span, Rc<Attribution>)>,
    periods: HashMap<Range, Rc<Attribution>>,
    /// The last seven days of the providers without a plan limit.
    unmetered: Option<Rc<Attribution>>,
}

#[derive(Clone, Copy, PartialEq)]
struct Span {
    start: i64,
    end: i64,
    sole_account: bool,
}

/// What Natsu can say about a window's cycle.
pub(super) enum Figures {
    /// It names no models Natsu knows, or has no reset ahead to count from.
    Uncounted,
    Loading,
    Failed(String),
    Ready(Rc<Attribution>),
}

impl WindowUse {
    /// Reads the turns again the next time the page is drawn.
    pub(super) fn expire(&mut self) {
        self.stale = true;
    }

    #[cfg(test)]
    pub(super) fn turns_by_window(&self) -> Vec<u64> {
        let figures = self.windows.values();
        figures.map(|(_, figures)| figures.total.turns).collect()
    }
}

impl Drop for WindowUse {
    fn drop(&mut self) {
        if let Some((cancel, _)) = &self.load {
            cancel.store(true, Ordering::Release);
        }
    }
}

/// Whether every turn of `provider` ran on one account, so that a turn saved
/// without its account is no guess.
fn sole_account(provider: &str, cx: &App) -> bool {
    core_accounts::PROVIDERS
        .iter()
        .find(|kind| kind.id() == provider)
        .is_none_or(|kind| {
            accounts::get(cx).is_some_and(|center| center.read(cx).book.list(*kind).len() == 1)
        })
}

fn span(meter: &Meter, now: i64, cx: &App) -> Option<Span> {
    let end = meter.window.resets_at.filter(|at| *at > now)?;
    let length = (meter.window.minutes as i64).saturating_mul(60_000);
    (length > 0 && attributable(&meter.key)).then(|| Span {
        start: end.saturating_sub(length),
        end,
        sole_account: sole_account(&meter.key.provider, cx),
    })
}

fn metered(provider: &str) -> bool {
    Kind::parse(provider).is_some_and(Kind::quota_probe)
}

/// `42 turns · 88% of input cached`.
pub(super) fn turns_note(total: &Totals) -> String {
    let turns = if total.turns == 0 && total.subagents > 0. {
        tr("Used only by subagents").to_owned()
    } else if total.turns == 1 {
        tr("1 turn").to_owned()
    } else {
        tr_fmt("{count} turns", &[("count", &total.turns)])
    };
    match total.cache_rate() {
        Some(rate) => {
            let percent = format!("{rate:.0}");
            let cached = tr_fmt("{percent}% of input cached", &[("percent", &percent)]);
            format!("{turns} · {cached}")
        }
        None => turns,
    }
}

/// The windows an account's plan comes down to: its longest, or the longest of
/// each model group when no window covers them all.
fn plan_windows(entries: &[AccountEntry]) -> Vec<&Meter> {
    let mut out = Vec::new();
    for entry in entries {
        let shared = entry.meters.iter().any(|meter| meter.scope.is_none());
        let mut seen = HashSet::new();
        for meter in entry.meters.iter().filter(|m| !shared || m.scope.is_none()) {
            if seen.insert(&meter.scope) {
                let same = entry.meters.iter().filter(|m| m.scope == meter.scope);
                out.extend(same.max_by_key(|m| m.window.minutes));
            }
        }
    }
    out
}

impl PlanLimits {
    /// Has the turns every figure on the page needs, reading them if not.
    pub(super) fn load_window_use(
        &mut self,
        entries: &[AccountEntry],
        now: i64,
        cx: &mut Context<Self>,
    ) {
        let period = |range| stats::range_start(&Local, now, range);
        let needed = entries
            .iter()
            .flat_map(|entry| &entry.meters)
            .filter_map(|meter| span(meter, now, cx).map(|span| span.start))
            .chain([period(Range::Week), period(self.range)])
            .min()
            .unwrap_or(now);
        let state = &mut self.window_use;
        let read = state.turns.is_some() || state.error.is_some();
        // The start of a period moves on with the clock; what was read reaches
        // back far enough for a while.
        let fresh = !state.stale && now - state.read_at < REREAD_MS;
        if state.load.is_none()
            && !(read && fresh && state.since <= needed)
            && let Some(center) = accounts::get(cx)
        {
            let store = center.read(cx).store();
            let cancel = Arc::new(AtomicBool::new(false));
            let flag = cancel.clone();
            let work = cx
                .background_executor()
                .spawn(async move { load_turns(&store, needed, &flag) });
            let task = cx.spawn(async move |this, cx| {
                let result = work.await;
                let _ = this.update(cx, |this, cx| {
                    let state = &mut this.window_use;
                    state.load = None;
                    state.since = needed;
                    state.windows.clear();
                    state.periods.clear();
                    state.unmetered = None;
                    (state.turns, state.error) = match result {
                        Ok(turns) => (Some(turns), None),
                        Err(error) => (None, Some(error)),
                    };
                    cx.notify();
                });
            });
            state.stale = false;
            state.read_at = now;
            state.load = Some((cancel, task));
        }
        let Some(turns) = &state.turns else { return };
        for range in [Range::Week, self.range] {
            let start = period(range);
            if state.since <= start && !state.periods.contains_key(&range) {
                let figures = recorded(turns, metered, start, i64::MAX);
                state.periods.insert(range, Rc::new(figures));
            }
        }
        if state.unmetered.is_none() {
            let start = period(Range::Week);
            let figures = recorded(turns, |provider| !metered(provider), start, i64::MAX);
            state.unmetered = Some(Rc::new(figures));
        }
    }

    /// The metered providers' turns in a period; `None` while they are read.
    pub(super) fn recorded(&self, range: Range) -> Option<Result<Rc<Attribution>, String>> {
        let state = &self.window_use;
        match &state.error {
            Some(error) => Some(Err(error.clone())),
            None => state.periods.get(&range).cloned().map(Ok),
        }
    }

    /// The tokens of a provider without a plan limit in the last seven days.
    pub(super) fn unmetered_tokens(&self, provider: &str) -> Option<f64> {
        let models = &self.window_use.unmetered.as_ref()?.models;
        let own = models
            .iter()
            .filter(|m| m.providers.iter().any(|p| p == provider));
        Some(own.map(|m| m.totals.tokens()).sum())
    }

    /// What a window's current cycle used.
    pub(super) fn window_figures(&mut self, meter: &Meter, now: i64, cx: &App) -> Figures {
        let Some(span) = span(meter, now, cx) else {
            return Figures::Uncounted;
        };
        let state = &mut self.window_use;
        if let Some(error) = &state.error {
            return Figures::Failed(error.clone());
        }
        let Some(turns) = state.turns.as_ref().filter(|_| state.since <= span.start) else {
            return Figures::Loading;
        };
        if let Some((known, figures)) = state.windows.get(&meter.key)
            && *known == span
        {
            return Figures::Ready(figures.clone());
        }
        let figures = Rc::new(attribute(
            turns,
            &meter.key,
            span.sole_account,
            span.start,
            span.end,
        ));
        state
            .windows
            .insert(meter.key.clone(), (span, figures.clone()));
        Figures::Ready(figures)
    }

    /// The model or project list: its heading, its rows and what `~` means.
    pub(super) fn breakdown(
        &mut self,
        entries: &[AccountEntry],
        selected: Option<&Meter>,
        now: i64,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let message = |text| vec![empty(text).into_any_element()];
        let failed = |error: String| {
            let text = empty(tr("Could not read the saved turns."));
            vec![text.id("limits-use-error").tip(error).into_any_element()]
        };
        let figures = match selected {
            Some(meter) => match self.window_figures(meter, now, cx) {
                Figures::Uncounted => {
                    return message(tr(
                        "Natsu cannot tell which turns count toward this window.",
                    ));
                }
                Figures::Loading => return message(tr("Loading…")),
                Figures::Failed(error) => return failed(error),
                Figures::Ready(figures) => figures,
            },
            None => match self.recorded(self.range) {
                None => return message(tr("Loading…")),
                Some(Err(error)) => return failed(error),
                Some(Ok(figures)) => figures,
            },
        };
        if figures.total.turns == 0 && figures.total.subagents == 0. {
            return message(if selected.is_some() {
                tr(
                    "Natsu saved no turns in this window. Use elsewhere on this account is not listed.",
                )
            } else {
                tr("No saved turns with token usage in this period.")
            });
        }

        let models = self.view == View::Models;
        let list = |figures: &Attribution| {
            if models {
                figures.models.clone()
            } else {
                figures.projects.clone()
            }
        };
        // Each limit a row may have drawn on, with its list.
        let limits: Vec<(Meter, Totals, Vec<Share>)> = match selected {
            Some(meter) => vec![meter],
            None => plan_windows(entries),
        }
        .into_iter()
        .filter_map(|meter| match self.window_figures(meter, now, cx) {
            Figures::Ready(figures) => Some((meter.clone(), figures.total, list(&figures))),
            _ => None,
        })
        .collect();

        // Names come first: a small page moves the last two columns into the
        // tokens tooltip and leaves the provider to its icon.
        let narrow = self.stacked();
        let shares = list(&figures);
        let whole = figures.total.tokens();
        // One left over is a row of its own rather than "Other (1)".
        let shown = if self.all_rows || shares.len() <= ROWS + 1 {
            shares.len()
        } else {
            ROWS
        };
        let col_count = if narrow { 4 } else { 6 };
        let rest = &shares[shown..];
        let has_more = !rest.is_empty() || (self.all_rows && shares.len() > ROWS + 1);
        let row_count = 1 + shown + usize::from(has_more);
        let mut table_rows = vec![
            div()
                .id("limits-breakdown-header")
                .role(Role::Row)
                .aria_row_index(1)
                .flex()
                .items_center()
                .pt(px(10.))
                .pb_2()
                .text_size(px(11.))
                .text_color(content(0.45))
                .child(heading(
                    "limits-breakdown-col-name",
                    1,
                    if models { tr("Model") } else { tr("Project") },
                    None,
                    true,
                ))
                .child(heading(
                    "limits-breakdown-col-share",
                    2,
                    tr("Token share"),
                    Some(SHARE),
                    true,
                ))
                .child(heading(
                    "limits-breakdown-col-tokens",
                    3,
                    tr("Tokens"),
                    Some(TOKENS),
                    false,
                ))
                .child(heading(
                    "limits-breakdown-col-quota",
                    4,
                    tr("Limit used (est.)"),
                    Some(QUOTA),
                    false,
                ))
                .when(!narrow, |d| {
                    d.child(heading(
                        "limits-breakdown-col-turns",
                        5,
                        tr("Turns"),
                        Some(TURNS),
                        false,
                    ))
                    .child(heading(
                        "limits-breakdown-col-cached",
                        6,
                        tr("Cached"),
                        Some(CACHED),
                        false,
                    ))
                })
                .into_any_element(),
        ];
        for (index, share) in shares[..shown].iter().enumerate() {
            let estimates: Vec<(&Meter, f64)> = limits
                .iter()
                .filter_map(|(meter, total, shares)| {
                    let part = shares.iter().find(|part| part.key == share.key)?;
                    let used = meter.forecast.used_percent;
                    let points = quota_estimate::points(used, &part.totals, total)?;
                    Some((meter, points))
                })
                .collect();
            let (name, tip) = match (&share.name, models) {
                (Some(name), true) => {
                    let provider = provider_title(&share.providers[0]);
                    (name.clone(), Some(format!("{provider} · {name}")))
                }
                (None, true) => (tr("Unrecorded model").into(), None),
                (Some(path), false) => (project_name(path), Some(path.clone())),
                (None, false) => (tr("No project").into(), None),
            };
            let label = div()
                .id(SharedString::from(format!("limits-use-name-{index}")))
                .debug_selector(move || format!("limits-use-name-{index}"))
                .role(Role::Cell)
                .aria_column_index(1)
                .flex_1()
                .min_w_0()
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .when_some(tip, |d, tip| d.tip(tip))
                .when(models, |d| d.child(provider_icon(&share.providers[0], 16.)))
                .when(!models, |d| {
                    d.child(icon("folder", 14.).text_color(content(0.4)))
                })
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(content(1.))
                        .child(name),
                )
                .when(models && !narrow, |d| {
                    let provider = provider_title(&share.providers[0]);
                    d.child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.))
                            .text_color(content(0.45))
                            .child(provider),
                    )
                })
                .when(!models, |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .gap_1()
                            .children(share.providers.iter().map(|p| provider_icon(p, 12.))),
                    )
                });
            table_rows.push(
                use_row(index)
                    .child(label)
                    .child(share_cell(index, &share.totals, whole))
                    .child(tokens_cell(index, &share.totals))
                    .child(estimate_cell(index, &estimates, selected.is_some()))
                    .when(!narrow, |d| d.children(counts(index, &share.totals)))
                    .into_any_element(),
            );
        }
        if has_more {
            let mut totals = Totals::default();
            for share in rest {
                totals.input += share.totals.input;
                totals.output += share.totals.output;
                totals.turns += share.totals.turns;
                totals.reads += share.totals.reads;
                totals.eligible += share.totals.eligible;
            }
            let text = if rest.is_empty() {
                tr("Show fewer").to_owned()
            } else {
                tr_fmt("Other ({count})", &[("count", &rest.len())])
            };
            let mark = if rest.is_empty() {
                "chevron-up"
            } else {
                "chevron-down"
            };
            table_rows.push(
                use_row(shown)
                    .debug_selector(|| "limits-use-more".into())
                    .cursor_pointer()
                    .text_color(content(0.6))
                    .child(
                        div()
                            .id("limits-use-more-name")
                            .role(Role::Cell)
                            .aria_column_index(1)
                            .flex_1()
                            .min_w_0()
                            .px_2()
                            .child(
                                div()
                                    .id("limits-use-more-toggle")
                                    .role(Role::Button)
                                    .aria_label(text.clone())
                                    .aria_expanded(rest.is_empty())
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w(px(16.))
                                            .flex()
                                            .justify_center()
                                            .child(icon(mark, 12.).text_color(content(0.45))),
                                    )
                                    .child(text)
                                    .tab_index(0)
                                    .focus_visible(crate::theme::focus_ring)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.all_rows = !this.all_rows;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .when(!rest.is_empty(), |d| {
                        d.child(share_cell(shown, &totals, whole))
                            .child(tokens_cell(shown, &totals))
                            .child(
                                cell(QUOTA)
                                    .id("limits-use-more-quota")
                                    .role(Role::Cell)
                                    .aria_column_index(4),
                            )
                            .when(!narrow, |d| d.children(counts(shown, &totals)))
                    })
                    .tab_index(0)
                    .focus_visible(crate::theme::focus_ring)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.all_rows = !this.all_rows;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        vec![
            div()
                .id("limits-breakdown-table")
                .role(Role::Table)
                .aria_label(if models { tr("Models") } else { tr("Projects") })
                .aria_row_count(row_count)
                .aria_column_count(col_count)
                .children(table_rows)
                .into_any_element(),
            block_row()
                .id("limits-estimate-note")
                .border_t_1()
                .border_color(content(0.05))
                .text_size(px(11.))
                .text_color(content(0.45))
                .child(tr("~ is a rough estimate for each limit's current cycle, as if the account were used only in Natsu."))
                .tip(tr("What the provider reports as used is split among the turns Natsu saved in that cycle: by reported cost when every turn has one, otherwise by tokens. Providers do not publish how they weigh models."))
                .into_any_element(),
        ]
    }
}

fn use_row(index: usize) -> Stateful<Div> {
    div()
        .id(SharedString::from(format!("limits-use-{index}")))
        .debug_selector(move || format!("limits-use-{index}"))
        .role(Role::Row)
        .aria_row_index(index + 2)
        .min_h(px(ROW))
        .flex()
        .items_center()
        .border_t_1()
        .border_color(content(0.05))
        .font_features(crate::right_panel::tabular())
        .text_size(px(12.))
        .line_height(px(16.))
        .hover(|s| s.bg(content(0.05)))
}

/// A bar and a percentage for a row's part of the listed tokens.
fn share_cell(index: usize, totals: &Totals, whole: f64) -> Stateful<Div> {
    let share = if whole > 0. {
        totals.tokens() / whole
    } else {
        0.
    };
    let percent = share * 100.;
    let text = if percent > 0. && percent < 1. {
        "<1%".to_owned()
    } else {
        format!("{percent:.0}%")
    };
    cell(SHARE)
        .id(SharedString::from(format!("limits-use-share-{index}")))
        .role(Role::Cell)
        .aria_column_index(2)
        .flex()
        .items_center()
        .gap(px(10.))
        .child(
            div()
                .flex_1()
                .h(px(6.))
                .rounded_full()
                .bg(content(0.1))
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(relative(share.clamp(0., 1.) as f32))
                        .rounded_full()
                        .bg(crate::swarm::glacier(1.)),
                ),
        )
        .child(
            div()
                .w(px(32.))
                .flex_shrink_0()
                .flex()
                .justify_end()
                .text_color(content(0.7))
                .child(text),
        )
}

fn tokens_cell(index: usize, totals: &Totals) -> Stateful<Div> {
    let format = stats::Format::new(locale());
    number(TOKENS, format.compact(totals.tokens()))
        .id(SharedString::from(format!("limits-use-tokens-{index}")))
        .role(Role::Cell)
        .aria_column_index(3)
        .tip(format!(
            "{}\n{}",
            format.number(totals.tokens().round()),
            turns_note(totals)
        ))
}

fn counts(index: usize, totals: &Totals) -> [Stateful<Div>; 2] {
    let cached = totals.cache_rate();
    [
        number(
            TURNS,
            match totals.turns {
                0 => "—".into(),
                turns => turns.to_string(),
            },
        )
        .id(SharedString::from(format!("limits-use-turns-{index}")))
        .role(Role::Cell)
        .aria_column_index(5),
        number(
            CACHED,
            cached.map_or_else(|| "—".into(), |rate| format!("{rate:.0}%")),
        )
        .id(SharedString::from(format!("limits-use-cached-{index}")))
        .role(Role::Cell)
        .aria_column_index(6),
    ]
}

/// How much of each limit a row took. With one limit in question its name goes
/// without saying; otherwise the two largest are shown and the tooltip has all.
fn estimate_cell(index: usize, estimates: &[(&Meter, f64)], single: bool) -> Stateful<Div> {
    let mut ranked = estimates.to_vec();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    let tip: Vec<String> = ranked
        .iter()
        .map(|(meter, points)| {
            let points = quota_estimate::text(*points);
            format!("{} · {} {points}", meter.name, meter.title)
        })
        .collect();
    let more = ranked.len().saturating_sub(2);
    cell(QUOTA)
        .id(SharedString::from(format!("limits-use-quota-{index}")))
        .debug_selector(move || format!("limits-use-quota-{index}"))
        .role(Role::Cell)
        .aria_column_index(4)
        .flex()
        .items_center()
        .justify_end()
        .gap_2()
        .text_color(content(0.85))
        .when(ranked.is_empty(), |d| d.child("—"))
        .when(!tip.is_empty(), |d| d.tip(tip.join("\n")))
        .children(ranked.into_iter().take(2).map(|(meter, points)| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .when(!single, |d| d.child(provider_icon(meter.kind.id(), 12.)))
                .child(quota_estimate::text(points))
        }))
        .when(more > 0, |d| {
            d.child(div().text_color(content(0.45)).child(format!("+{more}")))
        })
}
