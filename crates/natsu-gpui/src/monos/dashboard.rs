//! The Overview tab: who the Mono is and what it is doing, its code
//! contributions as a dithered calendar, today's numbers, what runs next and
//! what it made today.
mod lens;
use super::*;
use crate::heatmap;
use crate::right_panel::{DIFF_ADD, DIFF_DEL, format_integer, tabular};
use crate::runtime::{Database, locked};
use crate::visuals::dither::{Align, CELL, Grid, Label, Motion, readout};
use chrono::{DateTime, Datelike, Duration as Days, Local, NaiveDate};
use gpui::{Bounds, Div, FontWeight, Hsla, canvas, point, size};
use natsu_core::contributions::{self, Contribution, Kind};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::time::{now_ms, relative};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;

/// One day of a Mono's code contributions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Day {
    pub date: NaiveDate,
    pub commits: u32,
    pub reviews: u32,
    pub opened: u32,
    pub merged: u32,
    pub additions: u32,
    pub deletions: u32,
}
impl Day {
    fn empty(date: NaiveDate) -> Self {
        Self {
            date,
            commits: 0,
            reviews: 0,
            opened: 0,
            merged: 0,
            additions: 0,
            deletions: 0,
        }
    }
    /// Commits, reviews, and pull requests opened or merged each count once;
    /// lines never do.
    pub fn count(&self) -> u32 {
        self.commits + self.reviews + self.opened + self.merged
    }
}

/// Weeks of history the graph can show; a narrow panel keeps the latest.
const WEEKS: i64 = 26;
const DAY_MS: u64 = 24 * 60 * 60 * 1000;
/// How long loaded contributions are shown before they are read again.
const FRESH: std::time::Duration = std::time::Duration::from_secs(30);
/// How often opened pull requests are checked on GitHub for merging.
const LANDED_EVERY: std::time::Duration = std::time::Duration::from_secs(15 * 60);
/// The marker a session's saved history has been scanned under.
const SCANNED: &str = "contributions-scanned:";

/// A Mono's contributions as the Overview shows them.
pub(super) struct Loaded {
    at: Instant,
    days: Arc<Vec<Day>>,
    /// Pull requests merged today, by the Mono or after it opened them.
    merged_today: usize,
    landed_checked: Instant,
}

/// Every day from the graph's first Sunday through `today`, with what was
/// contributed on it.
pub(super) fn days_from(items: &[Contribution], today: NaiveDate) -> Vec<Day> {
    let start = first_day(today);
    let mut days: Vec<Day> = (0..=(today - start).num_days())
        .map(|i| Day::empty(start + Days::days(i)))
        .collect();
    for item in items {
        let Some(date) = local_day(item.at) else {
            continue;
        };
        let Some(day) = (date >= start)
            .then(|| (date - start).num_days() as usize)
            .and_then(|ix| days.get_mut(ix))
        else {
            continue;
        };
        match item.kind {
            Kind::Commit => {
                day.commits += 1;
                day.additions += item.additions as u32;
                day.deletions += item.deletions as u32;
            }
            Kind::Review => day.reviews += 1,
            Kind::Opened => day.opened += 1,
            Kind::Merged => day.merged += 1,
            Kind::Landed => {}
        }
    }
    days
}

/// Distinct pull requests merged on `day`, whether the Mono merged them or
/// they merged after it opened them.
pub(super) fn merged_on(items: &[Contribution], day: NaiveDate) -> usize {
    items
        .iter()
        .filter(|c| matches!(c.kind, Kind::Merged | Kind::Landed))
        .filter(|c| local_day(c.at) == Some(day))
        .map(|c| c.reference.as_str())
        .collect::<HashSet<_>>()
        .len()
}

/// What a saved tool call must mention to possibly be a contribution.
const MENTIONS: [&str; 4] = ["git commit", "git -C", "gh pr", "pull_request"];

// Only the primary and habit conversations are callers. A notification
// subscription is neither evidence of ownership nor a delegation chain.
fn callers(mono: &Mono) -> impl Iterator<Item = i64> + '_ {
    mono.session_id
        .into_iter()
        .chain(mono.habit_sessions.iter().copied())
}

fn owned_launches(mono: &Mono) -> impl Iterator<Item = i64> + '_ {
    mono.launches
        .iter()
        .filter(|l| l.owned)
        .map(|l| l.session_id)
}

struct Owner {
    selected: bool,
    roots: Vec<i64>,
    launches: Vec<i64>,
}

impl Owner {
    fn new(mono: &Mono, selected: bool) -> Self {
        Self {
            selected,
            roots: callers(mono).collect(),
            launches: owned_launches(mono).collect(),
        }
    }
}

fn contribution_sessions(store: &Database, owners: Vec<Owner>) -> Vec<i64> {
    let links = locked(store)
        .and_then(|db| db.contribution_links())
        .unwrap_or_default();
    let mut mine = HashSet::new();
    let mut others = HashSet::new();
    for Owner {
        selected,
        roots,
        launches,
    } in owners
    {
        let ids = if selected { &mut mine } else { &mut others };
        ids.extend(launches.into_iter().filter(|id| !links.contains_key(id)));
        for caller in roots {
            ids.insert(caller);
            ids.extend(
                links
                    .iter()
                    .filter_map(|(&child, &parent)| (parent == caller).then_some(child)),
            );
            if let Ok(db) = locked(store)
                && let Ok(starts) = db.mono_contribution_starts(caller)
            {
                ids.extend(starts.into_iter().filter(|id| !links.contains_key(id)));
            }
        }
    }
    // Ambiguous ownership must never credit the same child to two Monos.
    let mut sessions: Vec<_> = mine.difference(&others).copied().collect();
    sessions.sort_unstable();
    sessions
}

/// Finds the contributions in a session's saved history, once. Later ones
/// are recorded as its turns run. Sessions that never ran a matching command
/// are ruled out by SQLite and never loaded.
fn scan(store: &Database, session: i64) {
    let key = format!("{SCANNED}{session}");
    let (rows, cwd, at, upgrade) = {
        let Ok(store) = locked(store) else { return };
        let Ok(marker) = store.setting(&key) else {
            return;
        };
        if marker.as_deref() == Some("2") {
            return;
        }
        // v1 already replayed conventional calls. Replaying old amends can
        // overwrite a newer commit, so only inspect newly supported ACP calls.
        let upgrade = marker.is_some();
        let needles: &[&str] = if upgrade { &["CommandLine"] } else { &MENTIONS };
        if !store.session_mentions(session, needles).unwrap_or(true) {
            let _ = store.save_setting(&key, "2");
            return;
        }
        let Ok(Some(summary)) = store.mono_session(session) else {
            return;
        };
        let Ok(transcript) = store.load(session) else {
            return;
        };
        let mut rows = transcript.rows;
        let Ok(before) = store.history_before(session) else {
            return;
        };
        if let Some(before) = before {
            let Ok(page) = store.load_before(session, before, true) else {
                return;
            };
            rows.splice(0..0, page.rows);
        }
        (rows, summary.cwd, summary.updated_at, upgrade)
    };
    // Git runs without the store lock.
    let resolved: Vec<_> = rows
        .iter()
        .filter(|row| row.role == "tool")
        .filter(|row| MENTIONS.iter().any(|w| row.text.contains(w)))
        .filter_map(|row| serde_json::from_str::<natsu_core::tool::ToolCall>(&row.text).ok())
        .filter(|tool| {
            !upgrade
                || (tool.input.contains("CommandLine") && tool.presentation().command.is_none())
        })
        .flat_map(|tool| contributions::found(&tool))
        .filter(|found| !upgrade || !found.amend)
        .map(|found| {
            let item = contributions::resolve(&found, session, std::path::Path::new(&cwd), at);
            (item, found.amend)
        })
        .collect();
    if let Ok(store) = locked(store) {
        for (item, amend) in resolved {
            if store.record_contribution(&item, amend).is_err() {
                return;
            }
        }
        let _ = store.save_setting(&key, "2");
    }
}

/// Records pull requests the Mono opened that have merged since. Few, recent
/// and in the background: each asks GitHub.
fn check_landed(store: &Database, sessions: &[i64]) {
    let since = now_ms().saturating_sub(30 * 24 * 60 * 60 * 1000);
    let Ok(items) = locked(store).and_then(|s| s.contributions(sessions, since)) else {
        return;
    };
    let settled: HashSet<&str> = items
        .iter()
        .filter(|c| matches!(c.kind, Kind::Merged | Kind::Landed))
        .map(|c| c.reference.as_str())
        .collect();
    for opened in items
        .iter()
        .filter(|c| c.kind == Kind::Opened && !settled.contains(c.reference.as_str()))
        .take(10)
    {
        if let Ok(Some(at)) = contributions::merged_at(&opened.reference) {
            let landed = Contribution {
                kind: Kind::Landed,
                at,
                ..opened.clone()
            };
            if let Ok(store) = locked(store) {
                let _ = store.record_contribution(&landed, false);
            }
        }
    }
}

/// The Sunday that opens the graph's first week.
fn first_day(today: NaiveDate) -> NaiveDate {
    today - Days::days(today.weekday().num_days_from_sunday() as i64) - Days::weeks(WEEKS - 1)
}

/// Calendar intensity, 0 for an empty day and 1 to 4 by quartile of the
/// Mono's own active days, so a quiet Mono still shows contrast.
pub(super) fn levels(days: &[Day]) -> Vec<u8> {
    let mut active: Vec<u32> = days.iter().map(Day::count).filter(|c| *c > 0).collect();
    active.sort_unstable();
    let at = |q: f32| {
        active
            .get(((active.len() as f32 * q) as usize).min(active.len().saturating_sub(1)))
            .copied()
            .unwrap_or(0)
    };
    let cuts = [at(0.25), at(0.5), at(0.75)];
    days.iter()
        .map(|d| match d.count() {
            0 => 0,
            c => 1 + cuts.iter().filter(|cut| c > **cut).count() as u8,
        })
        .collect()
}

/// Consecutive days with a contribution, ending today or yesterday.
pub(super) fn streak(days: &[Day]) -> usize {
    let mut tail = days.iter().rev().peekable();
    // Today still counts as open until it ends.
    if tail.peek().is_some_and(|d| d.count() == 0) {
        tail.next();
    }
    tail.take_while(|d| d.count() > 0).count()
}

pub(super) fn local_day(ms: u64) -> Option<NaiveDate> {
    DateTime::from_timestamp_millis(ms as i64).map(|t| t.with_timezone(&Local).date_naive())
}

/// Dithered tone per level: a quarter of the cells up to every cell.
const TONES: [f32; 5] = [0., 0.25, 0.5, 0.75, 1.];
/// Each day is a square of 4×4 dither cells, a cell apart.
const SQUARE: i32 = 4;
const PITCH: i32 = 5;
const GUTTER: f32 = 28.;
const MONTHS: f32 = 18.;
const LEGEND: f32 = 22.;

/// Pure data-driven summary for the Mono contributions calendar heatmap.
pub(crate) fn contributions_summary(days: &[Day]) -> String {
    let Some((first, last)) = days.first().zip(days.last()) else {
        return format!("{}. {}", tr("Contributions calendar"), tr("No data"));
    };
    let start = first.date.format("%b %-d, %Y").to_string();
    let end = last.date.format("%b %-d, %Y").to_string();
    let mut parts = vec![
        tr("Contributions calendar").to_owned(),
        tr_fmt("from {start} to {end}", &[("start", &start), ("end", &end)]),
    ];
    let mut total: u32 = 0;
    let mut active_days: usize = 0;
    let mut peak: Option<(NaiveDate, u32)> = None;
    for day in days {
        let count = day.count();
        if count > 0 {
            total += count;
            active_days += 1;
            if peak.is_none_or(|(_, best)| count > best) {
                peak = Some((day.date, count));
            }
        }
    }
    if let Some((peak_date, peak_count)) = peak {
        let peak_day = peak_date.format("%b %-d").to_string();
        parts.push(tr_fmt(
            "{total} contributions across {active} active days",
            &[("total", &total), ("active", &active_days)],
        ));
        parts.push(tr_fmt(
            "peak {count} on {date}",
            &[("count", &peak_count), ("date", &peak_day)],
        ));
        parts.push(tr("Darker squares indicate more contributions").to_owned());
    } else {
        parts.push(tr("No contributions").to_owned());
    }
    parts.join(". ")
}

/// The contribution calendar: weeks as columns, Sunday to Saturday down,
/// each day a Bayer-dithered square in the Mono's colour.
fn graph(days: Arc<Vec<Day>>, tint: Hsla, motion: Motion) -> AnyElement {
    let summary = contributions_summary(&days);
    let levels = levels(&days);
    let start = days.first().map(|d| d.date);
    let height = MONTHS + (7 * PITCH) as f32 * CELL + LEGEND;
    let map = canvas(
        |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
        move |bounds, hitbox, window, cx| {
            let Some(start) = start else { return };
            let track = content(0.07);
            let pitch = PITCH as f32 * CELL;
            let square = SQUARE as f32 * CELL;
            let grid = Grid::new(
                bounds.origin + point(px(GUTTER), px(MONTHS)),
                bounds.size.width.as_f32() - GUTTER,
                7. * pitch,
            );
            let weeks = (days.len() as i32 + 6) / 7;
            // A narrow panel keeps the latest weeks, as calendars do.
            let fits = ((grid.cols + PITCH - SQUARE) / PITCH).clamp(1, weeks);
            let skip = weeks - fits;
            let first = skip as usize * 7;
            let count = days.len() - first;
            let frame = heatmap::frame(window, cx, hitbox, move |position| {
                lens::hit(position - grid.origin, count).map(|i| first + i)
            });
            let mut anchor = None;
            for c in 0..fits {
                let grown = motion.at(c as f32 * 12., 420., window, cx);
                for r in 0..7 {
                    let ix = first + (c * 7 + r) as usize;
                    let Some(&level) = levels.get(ix) else { break };
                    let base = Bounds::new(
                        grid.origin + point(px(c as f32 * pitch), px(r as f32 * pitch)),
                        size(px(square), px(square)),
                    );
                    let (mut tint, mut track) = (tint, track);
                    let tile = frame.tile(ix, base, &mut tint, &mut track);
                    let tone = (TONES[level as usize] * grown * 16.).round() / 16.;
                    heatmap::paint(window, tile, tone, tint, track, base.size);
                    if frame.hovered == Some(ix) {
                        anchor = Some((ix, tile.center()));
                    }
                }
            }
            let axis = Label::mono(10., content(0.45));
            for (r, name) in [(1, tr("Mon")), (3, tr("Wed")), (5, tr("Fri"))] {
                axis.paint(
                    name,
                    grid.origin + point(px(-GUTTER), px(r as f32 * pitch + square / 2.)),
                    Align::Left,
                    window,
                    cx,
                );
            }
            // A month is named over the first week that starts in it.
            let mut last_at = f32::MIN;
            for c in 0..fits {
                let week = start + Days::weeks((c + skip) as i64);
                let label_month = c == 0 || week.day() <= 7;
                let x = c as f32 * pitch;
                if !label_month || x - last_at < 30. {
                    continue;
                }
                last_at = x;
                axis.paint(
                    &week.format("%b").to_string(),
                    grid.origin + point(px(x), px(-MONTHS / 2.)),
                    Align::Left,
                    window,
                    cx,
                );
            }
            // Less ▫▪▪▪▪ More, flush right under the latest weeks.
            let legend_y = grid.origin.y.as_f32() + 7. * pitch + LEGEND / 2. + 2.;
            let more = Label::mono(10., content(0.4));
            let edge = (grid.origin.x.as_f32() + fits as f32 * pitch - CELL).round();
            more.paint(
                tr("More"),
                point(px(edge), px(legend_y)),
                Align::Right,
                window,
                cx,
            );
            let right = edge - more.measure(tr("More"), window) - 6.;
            let swatches = (right - 5. * pitch + CELL).round();
            more.paint(
                tr("Less"),
                point(px(swatches - 6.), px(legend_y)),
                Align::Right,
                window,
                cx,
            );
            for (i, tone) in TONES.into_iter().enumerate() {
                let tile = Bounds::new(
                    point(
                        px(swatches + i as f32 * pitch),
                        px((legend_y - square / 2.).round()),
                    ),
                    size(px(square), px(square)),
                );
                heatmap::paint(window, tile, tone, tint, track, tile.size);
            }
            if let Some((ix, center)) = anchor {
                let d = &days[ix];
                let mut rows: Vec<(Hsla, String, String)> = vec![];
                if d.count() == 0 {
                    rows.push((track, tr("Contributions").into(), tr("None").into()));
                } else {
                    for (name, n) in [
                        (tr("Commits"), d.commits),
                        (tr("Reviews"), d.reviews),
                        (tr("PRs opened"), d.opened),
                        (tr("PRs merged"), d.merged),
                    ] {
                        if n > 0 {
                            rows.push((tint, name.into(), n.to_string()));
                        }
                    }
                    rows.push((
                        content(0.3),
                        tr("Lines").into(),
                        format!("+{} −{}", d.additions, d.deletions),
                    ));
                }
                // readout flips horizontally. On a narrow panel neither side
                // may fit, so give it space above or below the active tile.
                let title = d.date.format("%a, %b %-d").to_string();
                let label = Label::sans(12., track, FontWeight::NORMAL);
                let value = Label::mono(12., track);
                let names = rows
                    .iter()
                    .map(|(_, n, _)| label.measure(n, window))
                    .fold(0., f32::max);
                let values = rows
                    .iter()
                    .map(|(_, _, v)| value.measure(v, window))
                    .fold(0., f32::max);
                let width = (52. + names + values).max(axis.measure(&title, window) + 20.);
                let area = lens::readout_area(bounds, window.content_mask().bounds, center, width);
                readout(&title, &rows, center, area, window, cx);
            }
        },
    )
    .size_full();
    crate::visuals::a11y::accessible_hoverable("mono-contributions-graph".into(), summary, None)
        .debug_selector(|| "mono-contributions-graph".into())
        .w_full()
        .h(px(height))
        .child(map)
        .into_any_element()
}

/// How far list rows reach past the section's edge: their hover fill gets
/// room around the content, which still lines up with the section labels.
const ROW_HANG: f32 = 6.;

fn section(title: &'static str) -> Div {
    div()
        .flex_shrink_0()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .px_1()
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(content(0.4))
                .child(title),
        )
}

fn tile(value: AnyElement, label: &'static str) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .px_3()
        .py(px(10.))
        .rounded_lg()
        .border_1()
        .border_color(content(0.05))
        .bg(content(0.03))
        .flex()
        .flex_col()
        .gap_0p5()
        .child(value)
        .child(
            div()
                .text_size(px(11.))
                .text_color(content(0.45))
                .truncate()
                .child(label),
        )
}

fn figure(text: String) -> Div {
    div()
        .text_size(px(20.))
        .line_height(px(26.))
        .font_weight(FontWeight::SEMIBOLD)
        .font_features(tabular())
        .text_color(content(0.95))
        .child(text)
}

impl Monos {
    /// The Mono's contributions as last loaded, reloading them in the
    /// background once they are stale. Drawing never touches the store.
    /// Returns `None` while the initial load is still in flight.
    pub(super) fn contributions_for(
        &mut self,
        mono: &Mono,
        today: NaiveDate,
        cx: &mut Context<Self>,
    ) -> Option<(Arc<Vec<Day>>, usize)> {
        let loaded = self.contributions.get(&mono.id);
        let stale = loaded.is_none_or(|l| l.at.elapsed() > FRESH);
        if stale && self.contributions_loading.insert(mono.id.clone()) {
            let landed = loaded.is_none_or(|l| l.landed_checked.elapsed() > LANDED_EVERY);
            let owners = self
                .roster
                .monos
                .iter()
                .map(|m| Owner::new(m, m.id == mono.id))
                .collect();
            let store = self.store.clone();
            let id = mono.id.clone();
            let work = cx.background_executor().spawn(async move {
                let sessions = contribution_sessions(&store, owners);
                for session in &sessions {
                    scan(&store, *session);
                }
                if landed {
                    check_landed(&store, &sessions);
                }
                let since = DateTime::<Local>::from_naive_utc_and_offset(
                    first_day(today).and_hms_opt(0, 0, 0).unwrap_or_default(),
                    *Local::now().offset(),
                )
                .timestamp_millis()
                .max(0) as u64;
                let items = locked(&store)
                    .and_then(|s| s.contributions(&sessions, since.saturating_sub(DAY_MS)))
                    .unwrap_or_default();
                (days_from(&items, today), merged_on(&items, today), landed)
            });
            cx.spawn(async move |this, cx| {
                let (days, merged_today, landed) = work.await;
                let _ = this.update(cx, |this, cx| {
                    this.contributions_loading.remove(&id);
                    let landed_checked = match this.contributions.get(&id) {
                        Some(old) if !landed => old.landed_checked,
                        _ => Instant::now(),
                    };
                    this.contributions.insert(
                        id,
                        Loaded {
                            at: Instant::now(),
                            days: Arc::new(days),
                            merged_today,
                            landed_checked,
                        },
                    );
                    cx.notify();
                });
            })
            .detach();
        }
        self.contributions
            .get(&mono.id)
            .map(|l| (l.days.clone(), l.merged_today))
    }

    pub(super) fn dashboard(
        &mut self,
        mono: &Mono,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let shown = match &self.dashboard_shown {
            Some((id, at)) if *id == mono.id => *at,
            _ => {
                let at = Instant::now();
                self.dashboard_shown = Some((mono.id.clone(), at));
                at
            }
        };
        let now = now_ms();
        let today = Local::now().date_naive();
        let tint: Hsla = rgb(mono.color).into();
        let views = self
            .owner
            .upgrade()
            .map(|owner| owner.read(cx).mono_session_views(cx))
            .unwrap_or_default();
        let mine: Vec<_> = views
            .iter()
            .filter(|v| mono.launches.iter().any(|l| l.session_id == v.id))
            .collect();
        let state = self
            .chats
            .get(&mono.id)
            .map(|chat| chat.read(cx).mono_status())
            .unwrap_or("idle");
        let busy: Vec<_> = mine.iter().filter(|v| v.busy).collect();
        let state = match state {
            "idle" if !busy.is_empty() => "working",
            s => s,
        };

        // Identity, with a live line about what it is doing right now.
        let (live, ticker) = match (state, busy.first()) {
            ("needs-you", _) => (true, tr("Waiting for your input").to_string()),
            (_, Some(v)) if busy.len() > 1 => (
                true,
                tr_fmt(
                    "Working on {title} +{count} more",
                    &[("title", &v.title), ("count", &(busy.len() - 1))],
                ),
            ),
            (_, Some(v)) => (true, tr_fmt("Working on {title}", &[("title", &v.title)])),
            ("working", None) => (true, tr("Thinking…").to_string()),
            _ => match mine.iter().map(|v| v.updated_at).max().filter(|t| *t > 0) {
                Some(at) => (
                    false,
                    tr_fmt(
                        "Idle · last active {time} ago",
                        &[("time", &relative(at, now))],
                    ),
                ),
                None => (false, tr("Idle").to_string()),
            },
        };
        let header = div()
            .flex_shrink_0()
            .w_full()
            .min_w_0()
            .px_4()
            .pt_4()
            .pb_3()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .size(px(48.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(avatar::avatar(
                        &mono.mascot,
                        mono.color,
                        state,
                        44.,
                        state == "idle",
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(15.))
                            .line_height(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(content(1.))
                            .child(mono.label()),
                    )
                    .child(
                        div()
                            .debug_selector(|| "mono-dashboard-ticker".into())
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_size(px(12.))
                            .text_color(if state == "needs-you" {
                                accent_color()
                            } else {
                                content(0.55)
                            })
                            .when(live, |d| {
                                d.child(div().size(px(6.)).flex_shrink_0().rounded_full().bg(
                                    if state == "needs-you" {
                                        accent_color()
                                    } else {
                                        tint
                                    },
                                ))
                            })
                            .child(div().min_w_0().truncate().child(ticker)),
                    ),
            );

        let loaded_contributions = self.contributions_for(mono, today, cx);
        let contributions = match &loaded_contributions {
            None => section(tr("Contributions")).child(
                div()
                    .debug_selector(|| "mono-contributions-loading".into())
                    .px_1()
                    .py_2()
                    .text_size(px(12.))
                    .text_color(content(0.45))
                    .child(tr("Loading…")),
            ),
            Some((days, _)) => {
                let total: u32 = days.iter().map(Day::count).sum();
                if total == 0 {
                    section(tr("Contributions")).child(
                        div()
                            .debug_selector(|| "mono-contributions-empty".into())
                            .px_1()
                            .py_2()
                            .text_size(px(12.))
                            .text_color(content(0.45))
                            .child(tr(
                                "Commits, reviews, and PRs will appear here once it has worked.",
                            )),
                    )
                } else {
                    let streak = streak(days);
                    section(tr("Contributions"))
                        .child(
                            div()
                                .px_1()
                                .flex()
                                .items_end()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .font_features(tabular())
                                        .text_color(content(0.9))
                                        .child(format_integer(total as i64)),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(content(0.5))
                                        .child(tr("in the last 6 months")),
                                )
                                .when(streak > 1, |d| {
                                    d.child(
                                        div()
                                            .ml_auto()
                                            .text_size(px(11.))
                                            .font_features(tabular())
                                            .text_color(content(0.5))
                                            .child(tr_fmt(
                                                "{streak}-day streak",
                                                &[("streak", &streak)],
                                            )),
                                    )
                                }),
                        )
                        .child(graph(days.clone(), accent_color(), Motion(shown)))
                }
            }
        };

        // Today's numbers: code from contributions, work from the Mono.
        let sessions_today = mine
            .iter()
            .filter(|v| local_day(v.updated_at) == Some(today))
            .count();
        let ran_today = habits_ran_today(&self.habits, today);
        let still_today = self
            .habits
            .iter()
            .filter(|h| h.enabled && h.next_run_at > now && local_day(h.next_run_at) == Some(today))
            .count();
        let today_tiles = match &loaded_contributions {
            None => section(tr("Today")).child(
                div()
                    .debug_selector(|| "mono-today-loading".into())
                    .px_1()
                    .py_2()
                    .text_size(px(12.))
                    .text_color(content(0.45))
                    .child(tr("Loading…")),
            ),
            Some((days, merged_today)) => {
                let total: u32 = days.iter().map(Day::count).sum();
                let has_activity = total > 0
                    || *merged_today > 0
                    || sessions_today > 0
                    || ran_today > 0
                    || still_today > 0
                    || !mine.is_empty();
                if !has_activity {
                    section(tr("Today")).child(
                        div()
                            .debug_selector(|| "mono-today-empty".into())
                            .px_1()
                            .py_2()
                            .text_size(px(12.))
                            .text_color(content(0.45))
                            .child(tr(
                                "Today’s PRs, line changes, sessions, and habits will appear here once it has worked.",
                            )),
                    )
                } else {
                    let today_stats = *days.last().expect("the graph always includes today");
                    let lines =
                        div()
                            .flex()
                            .items_end()
                            .gap_1p5()
                            .text_size(px(20.))
                            .line_height(px(26.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .font_features(tabular())
                            .child(div().text_color(rgb(DIFF_ADD)).child(format!(
                                "+{}",
                                format_integer(today_stats.additions as i64)
                            )))
                            .child(div().text_color(rgb(DIFF_DEL)).child(format!(
                                "−{}",
                                format_integer(today_stats.deletions as i64)
                            )));
                    section(tr("Today"))
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .child(tile(
                                    figure(merged_today.to_string()).into_any_element(),
                                    tr("PRs merged"),
                                ))
                                .child(tile(lines.into_any_element(), tr("Lines changed"))),
                        )
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .child(tile(
                                    figure(sessions_today.to_string()).into_any_element(),
                                    tr("Sessions"),
                                ))
                                .child(tile(
                                    figure(format!("{ran_today}/{}", ran_today + still_today))
                                        .into_any_element(),
                                    tr("Habits run"),
                                )),
                        )
                }
            }
        };

        // Up next: the soonest scheduled habits, running ones first.
        let mut upcoming: Vec<_> = self
            .habits
            .iter()
            .filter(|h| h.enabled || self.habit_running_since(h).is_some())
            .map(|h| (self.habit_running_since(h), h))
            .collect();
        upcoming.sort_by_key(|(running, h)| (running.is_none(), h.next_run_at));
        let up_next = section(tr("Up next")).children(upcoming.is_empty().then(|| {
            div()
                .px_1()
                .text_size(px(12.))
                .line_height(px(18.))
                .text_color(content(0.45))
                .child(tr_fmt(
                    "Nothing scheduled. Ask {mono} to put recurring work on a habit.",
                    &[("mono", &mono.label())],
                ))
                .into_any_element()
        }));
        let up_next = up_next.children(upcoming.into_iter().take(3).map(|(running, h)| {
            let id = h.id.clone();
            let at = local_day(h.next_run_at);
            // Today's runs give their time, later ones their weekday.
            let when = match running {
                Some(since) => tr_fmt("Running · {since}", &[("since", &relative(since, now))]),
                None => {
                    let day = DateTime::from_timestamp_millis(h.next_run_at as i64)
                        .map(|t| {
                            let t = t.with_timezone(&Local);
                            t.format(if at == Some(today) { "%H:%M" } else { "%a" })
                                .to_string()
                        })
                        .unwrap_or_default();
                    match relative(now, h.next_run_at.max(now)) {
                        soon if soon == "now" => tr_fmt("{day} · soon", &[("day", &day)]),
                        later => tr_fmt("{day} · in {later}", &[("day", &day), ("later", &later)]),
                    }
                }
            };
            div()
                .id(SharedString::from(format!("mono-dashboard-habit-{id}")))
                .role(Role::Button)
                .aria_label(h.name.clone())
                .mx(px(-ROW_HANG))
                .px(px(ROW_HANG + 4.))
                .py_2()
                .rounded_md()
                .flex()
                .items_center()
                .gap_2()
                .hover(|s| s.bg(content(0.05)))
                .child(
                    div()
                        .size(px(28.))
                        .flex_shrink_0()
                        .rounded_md()
                        .bg(content(0.06))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(if running.is_some() {
                            div()
                                .size(px(8.))
                                .rounded_full()
                                .bg(tint)
                                .into_any_element()
                        } else {
                            icon("clock", 14.)
                                .text_color(content(0.6))
                                .into_any_element()
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(content(0.85))
                                .child(h.name.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(11.))
                                .text_color(content(0.45))
                                .child(h.schedule.label()),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.))
                        .font_features(tabular())
                        .text_color(if running.is_some() {
                            tint
                        } else {
                            content(0.4)
                        })
                        .child(when),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.route = Some(Route::Habit(id.clone()));
                    cx.notify();
                }))
        }));

        // New today: what the Mono wrote, newest first.
        let mut fresh: Vec<_> = mono
            .documents
            .iter()
            .filter(|d| local_day(d.created_at) == Some(today))
            .collect();
        fresh.sort_by_key(|d| std::cmp::Reverse(d.created_at));
        let new_today = section(tr("New today")).children(fresh.is_empty().then(|| {
            div()
                .px_1()
                .text_size(px(12.))
                .text_color(content(0.45))
                .child(tr("Nothing new yet today."))
                .into_any_element()
        }));
        let new_today = new_today.children(fresh.into_iter().take(4).map(|doc| {
            let id = doc.id.clone();
            div()
                .id(SharedString::from(format!("mono-dashboard-doc-{id}")))
                .role(Role::Button)
                .aria_label(doc.title.clone())
                .mx(px(-ROW_HANG))
                .px(px(ROW_HANG + 4.))
                .py_2()
                .rounded_md()
                .flex()
                .items_center()
                .gap_2()
                .hover(|s| s.bg(content(0.05)))
                .child(
                    div()
                        .size(px(28.))
                        .flex_shrink_0()
                        .rounded_md()
                        .bg(content(0.06))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("file", 14.).text_color(content(0.6))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(content(0.85))
                                .child(doc.title.clone()),
                        )
                        .when(!doc.summary.trim().is_empty(), |d| {
                            d.child(
                                div()
                                    .truncate()
                                    .text_size(px(11.))
                                    .text_color(content(0.45))
                                    .child(doc.summary.clone()),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.))
                        .text_color(content(0.4))
                        .child(relative(doc.created_at, now)),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.route = Some(Route::Document(id.clone()));
                    cx.notify();
                }))
        }));

        div()
            .id("mono-dashboard")
            .debug_selector(|| "mono-dashboard".into())
            .size_full()
            .min_w_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .px_3()
                    .pt_2()
                    .pb_6()
                    .flex()
                    .flex_col()
                    .gap_6()
                    .child(contributions)
                    .child(today_tiles)
                    .child(up_next)
                    .child(new_today),
            )
            .into_any_element()
    }
}

fn habits_ran_today(habits: &[Habit], today: NaiveDate) -> usize {
    habits
        .iter()
        .map(|h| {
            h.runs
                .iter()
                .filter(|r| r.outcome != "failed" && local_day(r.at) == Some(today))
                .count()
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(count: u32) -> Day {
        Day {
            date: NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
            commits: count,
            reviews: 0,
            opened: 0,
            merged: 0,
            additions: 0,
            deletions: 0,
        }
    }

    fn at(date: NaiveDate, hour: u32) -> u64 {
        date.and_hms_opt(hour, 0, 0)
            .unwrap()
            .and_local_timezone(Local)
            .unwrap()
            .timestamp_millis() as u64
    }

    fn item(kind: Kind, reference: &str, at: u64) -> Contribution {
        Contribution {
            session: 1,
            kind,
            reference: reference.into(),
            at,
            additions: 10,
            deletions: 2,
        }
    }

    #[test]
    fn mono_contribution_recovers_owned_history_and_excludes_subscriptions() {
        use natsu_core::{
            store::Store,
            tool::{ToolCall, ToolState},
        };
        // An in-memory shared store has no native contribution sidecar.
        let dir = std::env::temp_dir().join(format!("mono-contributions-{}", mono::new_id()));
        std::fs::create_dir(&dir).unwrap();
        let mut db = Store::open_natsu(&dir.join("natsu.db")).unwrap();
        let root = db.create("codex", "/mono").unwrap().id;
        let child = db.create("codex", "/repo").unwrap().id;
        let other = db.create("codex", "/repo").unwrap().id;
        let mut tool = ToolCall::new("start", "natsu_app:app");
        tool.state = ToolState::Completed;
        tool.input = serde_json::json!({"action":"sessions.start"}).to_string();
        let receipt = serde_json::json!({"ok":true,"result":{"accepted":true,"sessionId":child}});
        tool.output =
            serde_json::json!({"content":[{"type":"text","text":receipt.to_string()}]}).to_string();
        let mut rows = db.load(root).unwrap();
        rows.begin("tool");
        rows.rows[0].text = serde_json::to_string(&tool).unwrap();
        db.write_rows(root, 0, &rows.rows).unwrap();
        assert_eq!(db.mono_contribution_starts(root).unwrap(), vec![child]);
        let mut tool = ToolCall::new("commit", "other");
        tool.state = ToolState::Completed;
        tool.input = serde_json::json!({"CommandLine":"git commit -m fix"}).to_string();
        tool.output = "[main 3f2a91c] fix".into();
        rows.rows[0].text = serde_json::to_string(&tool).unwrap();
        db.write_rows(child, 0, &rows.rows).unwrap();
        db.save_setting(&format!("{SCANNED}{child}"), "1").unwrap();
        let store = Arc::new(std::sync::Mutex::new(db));
        let mut mono = Mono {
            session_id: Some(root),
            ..Default::default()
        };
        mono.launches.push(natsu_core::mono::Launch {
            session_id: other,
            owned: false,
            cwd: "/repo".into(),
            harness: "codex".into(),
            model: None,
            title: String::new(),
            completed: false,
            dismissed: false,
            notify_on_complete: true,
            request_id: None,
            origin_session_id: Some(root),
            origin_turn: 1,
        });
        let sessions = contribution_sessions(&store, vec![Owner::new(&mono, true)]);
        assert_eq!(sessions.len(), 2);
        assert!(sessions.contains(&child));
        assert!(!sessions.contains(&other));
        scan(&store, child);
        scan(&store, child);
        assert_eq!(
            locked(&store)
                .unwrap()
                .contributions(&sessions, 0)
                .unwrap()
                .len(),
            1
        );
        locked(&store)
            .unwrap()
            .save_started_link(child, other)
            .unwrap();
        let second = Mono {
            habit_sessions: vec![other],
            ..Default::default()
        };
        let sessions = contribution_sessions(
            &store,
            vec![Owner::new(&mono, true), Owner::new(&second, false)],
        );
        assert_eq!(sessions, vec![root]);
        let sessions = contribution_sessions(
            &store,
            vec![Owner::new(&mono, false), Owner::new(&second, true)],
        );
        assert_eq!(sessions.len(), 2);
        assert!(sessions.contains(&child));
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn days_cover_whole_weeks_and_count_each_kind() {
        let today = NaiveDate::from_ymd_opt(2026, 10, 29).unwrap();
        let yesterday = today - Days::days(1);
        let items = [
            item(Kind::Commit, "a", at(today, 9)),
            item(Kind::Commit, "b", at(today, 10)),
            item(Kind::Review, "acme/app#1@x", at(today, 11)),
            item(Kind::Opened, "acme/app#2", at(yesterday, 12)),
            item(Kind::Landed, "acme/app#2", at(today, 13)),
            item(Kind::Merged, "acme/app#3", at(today, 14)),
            // Older than the graph.
            item(Kind::Commit, "c", at(today - Days::weeks(40), 9)),
        ];
        let days = days_from(&items, today);
        assert_eq!(days.first().unwrap().date.weekday(), chrono::Weekday::Sun);
        assert_eq!(days.len() as i64, (WEEKS - 1) * 7 + 5);
        let last = days.last().unwrap();
        assert_eq!((last.commits, last.reviews, last.merged), (2, 1, 1));
        assert_eq!((last.additions, last.deletions), (20, 4));
        // Landing counts toward merged pull requests, not contributions.
        assert_eq!(last.count(), 4);
        assert_eq!(days[days.len() - 2].opened, 1);
        assert_eq!(days.iter().map(Day::count).sum::<u32>(), 5);
        assert_eq!(merged_on(&items, today), 2);
        assert_eq!(merged_on(&items, yesterday), 0);
    }

    #[test]
    fn levels_split_active_days_by_quartile() {
        let days: Vec<_> = [0, 1, 2, 3, 4, 5, 6, 7, 8].into_iter().map(day).collect();
        assert_eq!(levels(&days), [0, 1, 1, 1, 2, 2, 3, 3, 4]);
        assert_eq!(levels(&[day(0), day(0)]), [0, 0]);
        assert_eq!(levels(&[day(3)]), [1]);
    }

    #[test]
    fn streaks_count_back_from_today_or_yesterday() {
        let run = |counts: &[u32]| streak(&counts.iter().map(|c| day(*c)).collect::<Vec<_>>());
        assert_eq!(run(&[1, 0, 2, 3, 1]), 3);
        assert_eq!(run(&[1, 2, 3, 0]), 3);
        assert_eq!(run(&[1, 0, 0]), 0);
    }

    #[gpui::test]
    fn hovering_last_sunday_keeps_the_four_ink_dots_in_their_tile(cx: &mut gpui::TestAppContext) {
        struct Calendar;
        impl Render for Calendar {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let mut days = days_from(&[], NaiveDate::from_ymd_opt(2026, 12, 21).unwrap());
                let sunday = days.len() - 2;
                days[sunday].commits = 1;
                div().w(px(440.)).child(graph(
                    Arc::new(days),
                    rgb(0x479ce8).into(),
                    Motion(Instant::now()),
                ))
            }
        }

        cx.update(|cx| cx.set_reduce_motion(true));
        let (_, visual) = cx.add_window_view(|_, _| Calendar);
        visual.simulate_scale_factor_change(1.5);
        visual.run_until_parked();
        let graph = visual.debug_bounds("mono-contributions-graph").unwrap();
        let center = graph.origin + point(px(GUTTER + 25. * 15. + 6.), px(MONTHS + 6.));
        let dots = |visual: &mut gpui::VisualTestContext, zoom: f32| {
            visual.update(|w, _| {
                let scale = w.scale_factor();
                let mut result = Vec::new();
                for quad in w.painted_quads() {
                    let x = quad.bounds.left().0 - center.x.as_f32() * scale;
                    let y = quad.bounds.top().0 - center.y.as_f32() * scale;
                    // Select by the fixed day pitch, then check all four edges
                    // against the zoomed tile, allowing half a device pixel for snapping.
                    let half_pitch = PITCH as f32 * CELL * scale / 2.;
                    if (x + quad.bounds.size.width.0 / 2.).abs() <= half_pitch
                        && (y + quad.bounds.size.height.0 / 2.).abs() <= half_pitch
                        && quad.background == Hsla::from(rgb(0x479ce8)).into()
                    {
                        let limit = SQUARE as f32 * CELL * zoom * scale / 2. + 0.5;
                        assert!(x >= -limit && x + quad.bounds.size.width.0 <= limit);
                        assert!(y >= -limit && y + quad.bounds.size.height.0 <= limit);
                        result.push((x, y));
                    }
                }
                result
            })
        };
        let before = dots(visual, 1.);
        assert_eq!(before.len(), 4);
        visual.simulate_mouse_move(center, None, Default::default());
        visual.run_until_parked();
        let after = dots(visual, 1.23);
        assert_eq!(after.len(), 4);
        assert_ne!(before, after);
        // Reduced motion gives a colour response only, with no lingering
        // animation or layout change even when clicking repeatedly.
        for _ in 0..2 {
            visual.simulate_mouse_down(center, MouseButton::Left, Default::default());
            visual.run_until_parked();
            assert!(
                dots(visual, 1.23).is_empty(),
                "pressed dots use a lighter tint"
            );
            visual.simulate_mouse_up(center, MouseButton::Left, Default::default());
            visual.run_until_parked();
            assert_eq!(dots(visual, 1.23), after);
        }
        assert_eq!(visual.debug_bounds("mono-contributions-graph"), Some(graph));
        visual.simulate_mouse_move(graph.origin, None, Default::default());
        visual.run_until_parked();
        assert_eq!(dots(visual, 1.), before);
    }

    #[test]
    fn contributions_summary_reports_span_totals_peak_and_empty_states() {
        let empty = contributions_summary(&[]);
        assert!(empty.contains("Contributions calendar"));
        assert!(empty.contains("No data"));

        let d1 = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        let d2 = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
        let d3 = NaiveDate::from_ymd_opt(2026, 12, 3).unwrap();
        let quiet = contributions_summary(&[Day::empty(d1), Day::empty(d2)]);
        assert!(quiet.contains("from Dec 1, 2026 to Dec 2, 2026"));
        assert!(quiet.contains("No contributions"));

        let mut active1 = Day::empty(d1);
        active1.commits = 2;
        let mut active2 = Day::empty(d3);
        active2.commits = 4;
        active2.reviews = 1;
        let populated = contributions_summary(&[active1, Day::empty(d2), active2]);
        assert!(populated.contains("from Dec 1, 2026 to Dec 3, 2026"));
        assert!(populated.contains("7 contributions across 2 active days"));
        assert!(populated.contains("peak 5 on Dec 3"));
        assert!(populated.contains("Darker squares indicate more contributions"));
    }

    #[test]
    fn habits_ran_today_excludes_failed_and_other_day_runs() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
        let yesterday = today - Days::days(1);
        let run_at = |date: NaiveDate, hour: u32, outcome: &str| natsu_core::mono::habits::Run {
            at: at(date, hour),
            duration_ms: 1_000,
            outcome: outcome.into(),
            report: None,
            error: (outcome == "failed").then(|| "CLI signed out".into()),
            execution_cwd: None,
            operation_dirs: Vec::new(),
        };
        let mut h1 = Habit::new(
            "Morning".into(),
            "Check PRs".into(),
            natsu_core::mono::habits::Schedule::default(),
            at(yesterday, 8),
        )
        .unwrap();
        h1.runs = vec![
            run_at(today, 9, "posted"),
            run_at(today, 10, "failed"),
            run_at(yesterday, 9, "posted"),
        ];
        let mut h2 = Habit::new(
            "Quiet check".into(),
            "Watch CI".into(),
            natsu_core::mono::habits::Schedule::default(),
            at(yesterday, 8),
        )
        .unwrap();
        h2.runs = vec![run_at(today, 11, "quiet"), run_at(today, 12, "failed")];
        assert_eq!(habits_ran_today(&[h1, h2], today), 2);
    }
}
