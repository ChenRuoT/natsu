//! Shared visual building blocks for Plan limits and UsageFooter.
//! Follows Natsu's existing design language (`content(alpha)`, `tabular()`,
//! `warning_ink()`, Glacier accent, explicit non-color cues).
use crate::theme::*;
use chrono::{Datelike, Local, TimeZone};
use gpui::{AnyElement, FontWeight, Hsla, SharedString, div, prelude::*, px, relative, rgb};
use natsu_core::{
    i18n::{tr, tr_fmt},
    usage::{
        self,
        forecast::{Pace, Risk, WindowForecast},
    },
};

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

/// Short localized label for a quota risk or pace state.
pub(crate) fn status_chip(forecast: &WindowForecast) -> AnyElement {
    let (icon_name, label, ink, bg): (&'static str, &'static str, Hsla, Hsla) =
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
                        tr("Running low"),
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
        };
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
                .bg(content(0.09))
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
    let Some(dt) = Local.timestamp_millis_opt(ms).single() else {
        return String::new();
    };
    let Some(now_dt) = Local.timestamp_millis_opt(now).single() else {
        return dt.format("%H:%M").to_string();
    };
    if dt.date_naive() == now_dt.date_naive() {
        dt.format("%H:%M").to_string()
    } else if (dt.date_naive() - now_dt.date_naive()).num_days() < 7 {
        format!("{} {}", dt.format("%a"), dt.format("%H:%M"))
    } else {
        format!("{}/{} {}", dt.month(), dt.day(), dt.format("%H:%M"))
    }
}

/// Human-friendly ETA string for KPI tiles and sub-lines.
pub(crate) fn format_eta_summary(eta_ms: i64, now: i64) -> String {
    let rem = eta_ms.saturating_sub(now);
    let dur = usage::duration(rem);
    let clock = format_clock_time(eta_ms, now);
    if clock.is_empty() {
        dur
    } else {
        tr_fmt(
            "{duration} ({time})",
            &[("duration", &dur), ("time", &clock)],
        )
    }
}

/// Standardized window title by duration minutes.
pub(crate) fn window_title(minutes: u64, custom: Option<&str>) -> SharedString {
    if let Some(label) = custom.filter(|s| !s.trim().is_empty()) {
        return SharedString::from(label.to_owned());
    }
    SharedString::from(match minutes {
        300 => tr("5-hour limit"),
        1_440 => tr("Daily limit"),
        10_080 => tr("Weekly limit"),
        43_200 => tr("Monthly limit"),
        n if n > 0 && n % 60 == 0 => {
            return SharedString::from(tr_fmt("{hours}h window", &[("hours", &(n / 60))]));
        }
        n if n > 0 => {
            return SharedString::from(tr_fmt("{minutes}m window", &[("minutes", &n)]));
        }
        _ => tr("Usage limit"),
    })
}

/// Localized reset text for the right side of a window row.
pub(crate) fn reset_countdown_label(window: &usage::Window, now: i64) -> String {
    match window.resets_at {
        Some(at) if at <= now => tr("Resets now").into(),
        Some(at) => usage::duration(at - now),
        None => tr("No reset time").into(),
    }
}
