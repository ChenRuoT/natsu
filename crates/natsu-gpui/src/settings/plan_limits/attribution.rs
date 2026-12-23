//! What used an open window: the turns Natsu saved during it, by model and by
//! project, under the window's burndown curve. The turns are read only while a
//! window is open, on a worker.
use super::PlanLimits;
use crate::{accounts, settings::usage_stats::load_turns, swarm::Tip, theme::*};
use gpui::{
    AnyElement, App, Context, Div, FontWeight, Role, SharedString, Task, div, prelude::*, px,
    relative,
};
use natsu_core::{
    accounts as core_accounts,
    i18n::{locale, tr, tr_fmt},
    onboarding::project_name,
    usage::{
        QuotaSampleKey,
        attribution::{Attribution, Share, attributable, attribute},
        statistics::{self as stats, UsageTurn},
    },
};
use std::{
    collections::HashMap,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

/// Rows per list; the rest are summed in one line.
const ROWS: usize = 4;

/// The saved turns and what they came to for each open window.
#[derive(Default)]
pub(super) struct WindowUse {
    turns: Option<Vec<UsageTurn>>,
    /// How far back `turns` reach.
    since: i64,
    error: Option<String>,
    /// Newer turns may exist. The old figures stay up until they are read.
    stale: bool,
    load: Option<(Arc<AtomicBool>, Task<()>)>,
    figures: HashMap<QuotaSampleKey, (Span, Rc<Attribution>)>,
}

#[derive(Clone, Copy, PartialEq)]
struct Span {
    start: i64,
    end: i64,
    sole_account: bool,
}

impl WindowUse {
    /// Reads the turns again the next time an open window is drawn.
    pub(super) fn expire(&mut self) {
        self.stale = true;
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

impl PlanLimits {
    fn load_window_use(&mut self, start: i64, cx: &mut Context<Self>) {
        let state = &mut self.window_use;
        let reaches = state.since <= start && (state.turns.is_some() || state.error.is_some());
        if state.load.is_some() || (reaches && !state.stale) {
            return;
        }
        let Some(center) = accounts::get(cx) else {
            return;
        };
        let since = if state.turns.is_some() {
            state.since.min(start)
        } else {
            start
        };
        let store = center.read(cx).store();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let work = cx
            .background_executor()
            .spawn(async move { load_turns(&store, since, &flag) });
        let task = cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                let state = &mut this.window_use;
                state.load = None;
                state.since = since;
                state.figures.clear();
                match result {
                    Ok(turns) => {
                        state.turns = Some(turns);
                        state.error = None;
                    }
                    Err(error) => {
                        state.turns = None;
                        state.error = Some(error);
                    }
                }
                cx.notify();
            });
        });
        state.stale = false;
        state.load = Some((cancel, task));
    }

    /// The figures for `[start, end)`; `None` while they are being read.
    fn window_figures(
        &mut self,
        key: &QuotaSampleKey,
        span: Span,
    ) -> Option<Result<Rc<Attribution>, String>> {
        let state = &mut self.window_use;
        if state.since > span.start {
            return None;
        }
        if let Some(error) = &state.error {
            return Some(Err(error.clone()));
        }
        let turns = state.turns.as_ref()?;
        if let Some((known, figures)) = state.figures.get(key)
            && *known == span
        {
            return Some(Ok(figures.clone()));
        }
        let figures = Rc::new(attribute(
            turns,
            key,
            span.sole_account,
            span.start,
            span.end,
        ));
        state.figures.insert(key.clone(), (span, figures.clone()));
        Some(Ok(figures))
    }

    /// `None` for a window that names no models Natsu knows, or has no reset
    /// ahead to count back from.
    pub(super) fn attribution(
        &mut self,
        key: &QuotaSampleKey,
        minutes: u64,
        resets_at: Option<i64>,
        now: i64,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let end = resets_at.filter(|at| *at > now)?;
        if minutes == 0 || !attributable(key) {
            return None;
        }
        let span = Span {
            start: end.saturating_sub((minutes as i64).saturating_mul(60_000)),
            end,
            sole_account: sole_account(&key.provider, cx),
        };
        self.load_window_use(span.start, cx);
        let figures = self.window_figures(key, span);
        let id = format!("{}-{}-{}", key.provider, key.account_id, key.window_id);
        let format = stats::Format::new(locale());
        let note = |text: SharedString| {
            div()
                .pt_1()
                .max_w(px(672.))
                .text_size(px(11.))
                .line_height(px(16.))
                .text_color(content(0.45))
                .child(text)
        };
        let (summary, body) = match figures {
            None => (None, note(tr("Loading…").into())),
            Some(Err(error)) => (
                None,
                div().child(
                    note(tr("Could not read the saved turns.").into())
                        .id(SharedString::from(format!("limits-use-error-{id}")))
                        .tip(error),
                ),
            ),
            Some(Ok(use_)) if use_.total.turns == 0 => (
                None,
                note(tr("Natsu saved no turns in this window. Use elsewhere on this account is not listed.").into()),
            ),
            Some(Ok(use_)) => {
                let total = &use_.total;
                let mut parts = vec![
                    tr_fmt("{count} tokens", &[("count", &format.compact(total.tokens()))]),
                    if total.turns == 1 {
                        tr("1 turn").to_owned()
                    } else {
                        tr_fmt("{count} turns", &[("count", &total.turns)])
                    },
                ];
                parts.extend(total.cache_rate().map(|rate| {
                    let percent = format!("{rate:.0}");
                    tr_fmt("{percent}% of input cached", &[("percent", &percent)])
                }));
                let whole = total.tokens();
                let models = shares(
                    &format!("limits-use-models-{id}"),
                    format!("limits-use-models-{}", key.window_id),
                    tr("Models"),
                    &use_.models,
                    whole,
                    |name| match name {
                        Some(name) => (name.to_owned().into(), None),
                        None => (tr("Unrecorded model").into(), None),
                    },
                );
                let projects = shares(
                    &format!("limits-use-projects-{id}"),
                    format!("limits-use-projects-{}", key.window_id),
                    tr("Projects"),
                    &use_.projects,
                    whole,
                    |path| match path {
                        Some(path) => (project_name(path).into(), Some(path.to_owned().into())),
                        None => (tr("No project").into(), None),
                    },
                );
                let lists = div()
                    .pt_2()
                    .grid()
                    .grid_cols(if self.stacked() { 1 } else { 2 })
                    .gap_x_8()
                    .gap_y_3()
                    .child(models)
                    .child(projects);
                (
                    Some(parts.join(" · ")),
                    div()
                        .child(lists)
                        .child(note(tr("Counts turns saved by Natsu on this computer. Use elsewhere also draws on this quota, and providers weigh models differently, so tokens do not convert to a share of it.").into()).pt_2()),
                )
            }
        };
        let selector = format!("limits-use-{}", key.window_id);
        Some(
            div()
                .id(SharedString::from(format!("limits-use-{id}")))
                .debug_selector(move || selector.clone())
                .role(Role::Region)
                .aria_label(tr("Used in Natsu during this window"))
                .mt_4()
                .pt_3()
                .border_t_1()
                .border_color(content(0.05))
                .min_w_0()
                .font_features(crate::right_panel::tabular())
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_baseline()
                        .gap_x_3()
                        .gap_y_1()
                        .line_height(px(16.))
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(content(0.85))
                                .child(tr("Used in Natsu during this window")),
                        )
                        .children(summary.map(|text| {
                            div()
                                .text_size(px(11.))
                                .text_color(content(0.55))
                                .child(text)
                        })),
                )
                .child(body)
                .into_any_element(),
        )
    }
}

/// One ranked list: name, a bar for its part of the window's tokens, and the
/// tokens. `label` gives a name's text and its tooltip.
fn shares(
    id: &str,
    selector: String,
    title: &'static str,
    shares: &[Share],
    whole: f64,
    label: impl Fn(Option<&str>) -> (SharedString, Option<SharedString>),
) -> Div {
    let format = stats::Format::new(locale());
    // One left over is a row of its own rather than "Other (1)".
    let shown = if shares.len() > ROWS + 1 {
        ROWS
    } else {
        shares.len()
    };
    let (top, rest) = shares.split_at(shown);
    let row = |index: usize, (name, tip): (SharedString, Option<SharedString>), tokens: f64| {
        let share = if whole > 0. { tokens / whole } else { 0. };
        let percent = share * 100.;
        let percent = if percent > 0. && percent < 1. {
            "<1%".to_owned()
        } else {
            format!("{percent:.0}%")
        };
        div()
            .id(SharedString::from(format!("{id}-{index}")))
            .flex()
            .items_center()
            .gap_3()
            .min_h(px(24.))
            .text_size(px(12.))
            .line_height(px(16.))
            .when_some(tip, |d, tip| d.tip(tip))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(content(0.85))
                    .child(name),
            )
            .child(
                div()
                    .w(px(72.))
                    .h(px(4.))
                    .flex_shrink_0()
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
                    .w(px(56.))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .whitespace_nowrap()
                    .text_color(content(0.7))
                    .child(format.compact(tokens)),
            )
            .child(
                div()
                    .w(px(36.))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .text_color(content(0.55))
                    .child(percent),
            )
    };
    let other = (!rest.is_empty()).then(|| {
        let tokens = rest.iter().map(|share| share.totals.tokens()).sum();
        let name = tr_fmt("Other ({count})", &[("count", &rest.len())]);
        row(shown, (name.into(), None), tokens)
    });
    div()
        .debug_selector(move || selector.clone())
        .min_w_0()
        .child(
            div()
                .pb_1()
                .text_size(px(11.))
                .line_height(px(16.))
                .text_color(content(0.45))
                .child(title),
        )
        .children(
            top.iter().enumerate().map(|(index, share)| {
                row(index, label(share.name.as_deref()), share.totals.tokens())
            }),
        )
        .children(other)
}
