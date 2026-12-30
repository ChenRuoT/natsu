//! Shared visual building blocks for Plan limits and UsageFooter.
//! Follows Natsu's existing design language (`content(alpha)`, `tabular()`,
//! `warning_ink()`, Glacier accent, explicit non-color cues).
use crate::theme::*;
use chrono::{Local, TimeZone};
use gpui::{AnyElement, FontWeight, Hsla, SharedString, div, prelude::*, px, relative, rgb};
use natsu_core::{
    accounts::{Account, DEFAULT},
    i18n::{locale, tr, tr_fmt},
    usage::{
        self, QuotaSample,
        forecast::{self, Pace, Risk, WindowForecast},
        statistics::Format,
    },
};
use std::collections::HashSet;

/// Theme-safe critical red ink/bar color.
pub(crate) fn critical_color(alpha: f32) -> Hsla {
    let mut c: Hsla = rgb(if is_light() { 0xdc2626 } else { 0xf87171 }).into();
    c.a = alpha;
    c
}

/// Theme-safe amber warning ink/bar color.
pub(crate) fn warning_color(alpha: f32) -> Hsla {
    let mut c: Hsla = rgb(if is_light() { 0xd97706 } else { 0xfbbf24 }).into();
    c.a = alpha;
    c
}

/// Theme-safe healthy emerald dot color.
pub(crate) fn ok_color(alpha: f32) -> Hsla {
    let mut c: Hsla = rgb(if is_light() { 0x059669 } else { 0x34d399 }).into();
    c.a = alpha;
    c
}

/// Fill color for a quota progress bar by ordered risk level.
pub(crate) fn risk_bar_color(risk: Risk) -> Hsla {
    match risk {
        Risk::Normal => crate::swarm::glacier(if is_light() { 0.85 } else { 0.8 }),
        Risk::Watch => warning_color(if is_light() { 0.85 } else { 0.9 }),
        Risk::Critical | Risk::Exhausted => critical_color(0.95),
    }
}

/// Text/icon ink for a risk level (contrast-safe on light and dark themes).
pub(crate) fn risk_ink(risk: Risk) -> Hsla {
    match risk {
        Risk::Normal => content(0.55),
        Risk::Watch => warning_ink(),
        Risk::Critical | Risk::Exhausted => critical_color(1.),
    }
}

/// The icon, label, ink and wash of a quota's risk or pace state.
fn status(forecast: &WindowForecast) -> (&'static str, &'static str, Hsla, Hsla) {
    if forecast.reset_due {
        ("clock", tr("Reset due"), content(0.55), content(0.06))
    } else {
        match forecast.risk {
            Risk::Exhausted => (
                "alert-circle",
                tr("Exhausted"),
                critical_color(1.),
                critical_color(0.14),
            ),
            Risk::Critical => (
                "shield-alert",
                tr("Critical"),
                critical_color(1.),
                critical_color(0.12),
            ),
            Risk::Watch => match forecast.pace {
                Some(Pace::Ahead) => (
                    "alert-circle",
                    tr("Ahead"),
                    warning_ink(),
                    warning_color(0.14),
                ),
                _ => (
                    "alert-circle",
                    tr("Tight"),
                    warning_ink(),
                    warning_color(0.14),
                ),
            },
            Risk::Normal => match forecast.pace {
                Some(Pace::Under) => (
                    "check-circle-2",
                    tr("Under pace"),
                    ok_color(1.),
                    ok_color(0.12),
                ),
                Some(Pace::On) => (
                    "check-circle-2",
                    tr("On pace"),
                    content(0.65),
                    content(0.06),
                ),
                Some(Pace::Ahead) => (
                    "alert-circle",
                    tr("Ahead"),
                    warning_ink(),
                    warning_color(0.14),
                ),
                None => ("clock", tr("Tracked"), content(0.55), content(0.06)),
            },
        }
    }
}

/// The state as a table cell: an icon and a word, so it never rests on
/// colour alone.
pub(super) fn status_mark(forecast: &WindowForecast) -> AnyElement {
    let (icon_name, label, ink, _) = status(forecast);
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(5.))
        .text_size(px(12.))
        .line_height(px(17.))
        .when(forecast.risk >= Risk::Watch, |d| {
            d.font_weight(FontWeight::MEDIUM)
        })
        .text_color(ink)
        .child(icon(icon_name, 12.).text_color(ink))
        .child(label)
        .into_any_element()
}

/// The state as a chip, for the footer's window cards.
pub(crate) fn status_chip(forecast: &WindowForecast) -> AnyElement {
    let (icon_name, label, ink, bg) = status(forecast);
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(4.))
        .rounded_full()
        .bg(bg)
        .px(px(6.))
        .py(px(2.))
        .text_size(px(10.))
        .line_height(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(ink)
        .child(icon(icon_name, 10.).text_color(ink))
        .child(label)
        .into_any_element()
}

/// Horizontal quota bar with an optional even-pace tick mark.
/// The tick sits over a contrasting notch so it stays legible on dark, light,
/// and translucent surfaces (inspired by T3 Code's `paceMarkStyles`).
pub(crate) fn pace_bar(forecast: &WindowForecast, show_remaining: bool, height: f32) -> AnyElement {
    let shown = if show_remaining {
        forecast.remaining_percent
    } else {
        forecast.used_percent
    }
    .clamp(0., 100.) as f32;
    let tick = forecast.pace_tick(show_remaining).map(|t| t as f32);
    let fill = risk_bar_color(forecast.risk);
    let notch = floating_fill();
    div()
        .relative()
        .w_full()
        .h(px(height))
        .flex()
        .items_center()
        .child(
            div()
                .relative()
                .w_full()
                .h(px(height))
                .rounded_full()
                .bg(content(0.1))
                .overflow_hidden()
                .when(shown > 0., |d| {
                    d.child(
                        div()
                            .h_full()
                            .w(relative(shown / 100.))
                            .rounded_full()
                            .bg(fill),
                    )
                }),
        )
        .when_some(tick, |d, at| {
            let clamped = at.clamp(0.015, 0.985);
            d.child(
                div()
                    .absolute()
                    .top(px(-2.))
                    .bottom(px(-2.))
                    .left(relative(clamped))
                    .ml(px(-2.))
                    .w(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(notch)
                    .rounded_full()
                    .child(div().w(px(1.5)).h_full().rounded_full().bg(content(0.85))),
            )
        })
        .into_any_element()
}

/// Format an upcoming Unix ms timestamp concisely in local time.
pub(crate) fn format_clock_time(ms: i64, now: i64) -> String {
    let local = |ms| {
        Local
            .timestamp_millis_opt(ms)
            .single()
            .map(|at| at.naive_local())
    };
    let Some(at) = local(ms) else {
        return String::new();
    };
    let format = Format::new(locale());
    let days = local(now).map_or(0, |now| (at.date() - now.date()).num_days());
    match days {
        0 => format.clock(at),
        -6..=6 => format!("{} {}", format.weekday(at), format.clock(at)),
        _ => format!("{} {}", format.day(at), format.clock(at)),
    }
}

/// `usage::duration` in the interface language.
pub(super) fn duration_text(ms: i64) -> String {
    let minutes = ms.max(0) / 60_000;
    let (days, hours) = (minutes / 1_440, minutes / 60 % 24);
    let rest = minutes % 60;
    match (days, hours, rest) {
        (0, 0, _) => tr_fmt("{minutes}m", &[("minutes", &rest)]),
        (0, _, 0) => tr_fmt("{hours}h", &[("hours", &hours)]),
        (0, _, _) => tr_fmt(
            "{hours}h {minutes}m",
            &[("hours", &hours), ("minutes", &rest)],
        ),
        (_, 0, _) => tr_fmt("{days}d", &[("days", &days)]),
        _ => tr_fmt("{days}d {hours}h", &[("days", &days), ("hours", &hours)]),
    }
}

/// `Window::reset_label` in the interface language.
pub(crate) fn reset_text(window: &usage::Window, now: i64) -> String {
    match window.resets_at {
        Some(at) if at <= now => tr("Resets now").into(),
        Some(at) => tr_fmt(
            "Resets in {duration}",
            &[("duration", &duration_text(at - now))],
        ),
        None => tr("No reset time").into(),
    }
}

/// `forecast::format_rate` in the interface language.
pub(super) fn rate_text(per_hour: f64, minutes: u64) -> String {
    if minutes >= 2_880 {
        let rate = format!("{:.1}", per_hour * 24.);
        tr_fmt("{rate}%/day", &[("rate", &rate)])
    } else {
        tr_fmt("{rate}%/h", &[("rate", &format!("{per_hour:.1}"))])
    }
}

/// How many of a window's already-filtered cycle samples came from the store.
/// The curve also draws the reading in memory, which may not be saved.
pub(super) fn recorded_samples_in_cycle(cycle: &[QuotaSample], samples: &[QuotaSample]) -> usize {
    if cycle.is_empty() || samples.is_empty() {
        return 0;
    }
    let saved: HashSet<i64> = samples.iter().map(|s| s.recorded_at).collect();
    cycle
        .iter()
        .filter(|point| saved.contains(&point.recorded_at))
        .count()
}

/// How many of a window's samples in this cycle came from the store. The
/// curve also draws the reading in memory, which may not be saved.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn recorded_samples(
    window: &usage::Window,
    updated_at: i64,
    now: i64,
    samples: &[QuotaSample],
) -> usize {
    let cycle = forecast::cycle_samples(window, updated_at, now, samples);
    recorded_samples_in_cycle(&cycle, samples)
}

/// Human-friendly ETA string for KPI tiles and sub-lines.
pub(crate) fn format_eta_summary(eta_ms: i64, now: i64) -> String {
    let duration = duration_text(eta_ms.saturating_sub(now));
    let clock = format_clock_time(eta_ms, now);
    if clock.is_empty() {
        duration
    } else {
        tr_fmt(
            "{duration} ({time})",
            &[("duration", &duration), ("time", &clock)],
        )
    }
}

/// An account's name; the default account's saved name is a fixed English one.
pub(crate) fn account_label(account: &Account) -> String {
    if account.id == DEFAULT && account.label == "Default account" {
        tr("Default account").into()
    } else {
        account.label.clone()
    }
}

/// A model group's name. Only names known to come from a CLI are translated.
pub(super) fn group_title(name: &str) -> SharedString {
    match name {
        "Gemini Models" => tr("Gemini Models").into(),
        "Claude and GPT models" => tr("Claude and GPT models").into(),
        _ => name.to_owned().into(),
    }
}

/// A window's title: the CLI's own name for it, unless that only spells out
/// the window's length.
pub(crate) fn window_title(minutes: u64, custom: Option<&str>) -> SharedString {
    let plain = matches!(
        (minutes, custom.map(str::trim)),
        (_, None | Some(""))
            | (
                10_080,
                Some("Weekly Limit Remaining" | "Weekly Limit" | "Weekly quota")
            )
            | (
                300,
                Some("Five Hour Limit Remaining" | "Five Hour Limit" | "5-hour quota")
            )
    );
    if let Some(label) = custom.filter(|_| !plain) {
        return label.to_owned().into();
    }
    match minutes {
        300 => tr("5-hour limit").into(),
        1_440 => tr("Daily limit").into(),
        10_080 => tr("Weekly limit").into(),
        43_200 => tr("Monthly limit").into(),
        n if n > 0 && n % 60 == 0 => tr_fmt("{hours}h window", &[("hours", &(n / 60))]).into(),
        n if n > 0 => tr_fmt("{minutes}m window", &[("minutes", &n)]).into(),
        _ => tr("Usage limit").into(),
    }
}
