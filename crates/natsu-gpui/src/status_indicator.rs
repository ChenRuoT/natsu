//! Shared accessible status, risk, and radio indicator primitives for GPUI.
//!
//! Each primitive encodes state with both colour and a distinct non-colour visual
//! cue (shape, outline, or icon) plus localized status text helpers, satisfying
//! WCAG 2.2 SC 1.4.1 (Use of Color), G14, G111, and G182.

use crate::theme::{accent_color, content, icon};
use gpui::{Div, Hsla, Svg, div, prelude::*, px, rgb};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::usage::forecast::Risk;

/// Mono agent activity state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MonoStatus {
    Working,
    NeedsYou,
    Idle,
}

impl MonoStatus {
    pub(crate) fn from_str(state: &str) -> Self {
        match state {
            "working" => Self::Working,
            "needs-you" => Self::NeedsYou,
            _ => Self::Idle,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Working => tr("Working"),
            Self::NeedsYou => tr("Needs you"),
            Self::Idle => tr("Idle"),
        }
    }
}

/// Localized status label for a Mono state string (`"working"`, `"needs-you"`, or idle).
pub(crate) fn mono_status_label(state: &str) -> &'static str {
    MonoStatus::from_str(state).label()
}

/// Compact Mono status badge combining colour with distinct shapes/outlines:
/// - `working`: solid filled circle in the Mono's colour
/// - `needs-you`: rounded-square alert badge in accent colour with a crisp `!` mark
/// - `idle`: hollow outlined ring
pub(crate) fn mono_status_badge(state: &str, mono_color: u32, cut_bg: Hsla, size: f32) -> Div {
    let status = MonoStatus::from_str(state);
    match status {
        MonoStatus::Working => div()
            .size(px(size))
            .flex_shrink_0()
            .rounded_full()
            .border_1()
            .border_color(cut_bg)
            .bg(rgb(mono_color)),
        MonoStatus::NeedsYou => {
            let stroke = (size * 0.18).clamp(1.25, 2.0);
            let bar_h = (size * 0.34).clamp(2.2, 4.0);
            let dot = stroke;
            let gap = (size * 0.08).clamp(0.75, 1.5);
            div()
                .size(px(size))
                .flex_shrink_0()
                .rounded(px((size * 0.25).clamp(1.5, 3.0)))
                .border_1()
                .border_color(cut_bg)
                .bg(accent_color())
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(gap))
                .child(div().w(px(stroke)).h(px(bar_h)).rounded_full().bg(cut_bg))
                .child(div().size(px(dot)).rounded_full().bg(cut_bg))
        }
        MonoStatus::Idle => div()
            .size(px(size))
            .flex_shrink_0()
            .rounded_full()
            .bg(cut_bg)
            .border(px(1.5))
            .border_color(content(0.45)),
    }
}

/// Side-question (`/btw`) thread status.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BtwStatus {
    Running,
    Error,
    Completed,
}

impl BtwStatus {
    pub(crate) fn from_str(status: &str) -> Option<Self> {
        match status {
            "draft" => None,
            "running" => Some(Self::Running),
            "error" => Some(Self::Error),
            _ => Some(Self::Completed),
        }
    }

    pub(crate) fn icon_path(self) -> &'static str {
        match self {
            Self::Running => "loader-03",
            Self::Error => "circle-x",
            Self::Completed => "check-circle",
        }
    }

    pub(crate) fn color(self) -> Hsla {
        match self {
            Self::Running => rgb(0xfcd34d).into(),
            Self::Error => rgb(0xfca5a5).into(),
            Self::Completed => rgb(0x6ee7b7).into(),
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Running => tr("Running"),
            Self::Error => tr("Error"),
            Self::Completed => tr("Completed"),
        }
    }
}

/// Icon + colour indicator for a `/btw` thread tab. Returns `None` for drafts.
pub(crate) fn btw_status_indicator(status: &str, size: f32) -> Option<Svg> {
    let status = BtwStatus::from_str(status)?;
    Some(icon(status.icon_path(), size).text_color(status.color()))
}

/// Accessible label for a `/btw` tab, appending localized status for non-draft threads.
pub(crate) fn btw_tab_aria_label(question: Option<&str>, status: &str) -> String {
    let base = question.unwrap_or(tr("New question"));
    match BtwStatus::from_str(status) {
        Some(status) => tr_fmt(
            "{question}, {status}",
            &[("question", &base), ("status", &status.label())],
        ),
        None => base.to_owned(),
    }
}

/// Quota risk severity shown on the project rail.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum QuotaRiskLevel {
    Exhausted,
    Critical,
    Attention,
}

impl QuotaRiskLevel {
    pub(crate) fn from_summary(worst: Option<Risk>, has_error: bool) -> Option<Self> {
        match worst {
            Some(Risk::Exhausted) => Some(Self::Exhausted),
            Some(Risk::Critical) => Some(Self::Critical),
            Some(Risk::Watch) => Some(Self::Attention),
            _ if has_error => Some(Self::Attention),
            _ => None,
        }
    }

    pub(crate) fn icon_path(self) -> &'static str {
        match self {
            Self::Exhausted | Self::Critical => "shield-alert",
            Self::Attention => "alert-circle",
        }
    }

    pub(crate) fn color(self) -> Hsla {
        use crate::settings::plan_limits::widgets::{critical_color, warning_color};
        match self {
            Self::Exhausted | Self::Critical => critical_color(1.),
            Self::Attention => warning_color(1.),
        }
    }

    /// Short visible risk label for the expanded Plan limits row.
    pub(crate) fn short_label(self) -> &'static str {
        match self {
            Self::Exhausted => tr("Exhausted"),
            Self::Critical => tr("Critical"),
            Self::Attention => tr("Warning"),
        }
    }
}

/// Icon + colour indicator for a quota risk level.
pub(crate) fn quota_risk_icon(level: QuotaRiskLevel, size: f32) -> Svg {
    icon(level.icon_path(), size).text_color(level.color())
}

/// Accessible radio indicator primitive:
/// - unselected: hollow outlined ring
/// - selected: accent-bordered ring containing a solid inner dot
pub(crate) fn radio_indicator(selected: bool, size: f32) -> Div {
    let inner = (size * 0.5).round().max(4.);
    div()
        .size(px(size))
        .flex_shrink_0()
        .rounded_full()
        .border(px(1.5))
        .border_color(if selected {
            accent_color()
        } else {
            content(0.35)
        })
        .flex()
        .items_center()
        .justify_center()
        .when(selected, |d| {
            d.child(div().size(px(inner)).rounded_full().bg(accent_color()))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mono_status_parses_and_labels_all_states() {
        assert_eq!(MonoStatus::from_str("working"), MonoStatus::Working);
        assert_eq!(MonoStatus::from_str("needs-you"), MonoStatus::NeedsYou);
        assert_eq!(MonoStatus::from_str("idle"), MonoStatus::Idle);
        assert_eq!(MonoStatus::from_str("other"), MonoStatus::Idle);

        assert_eq!(mono_status_label("working"), "Working");
        assert_eq!(mono_status_label("needs-you"), "Needs you");
        assert_eq!(mono_status_label("idle"), "Idle");
    }

    #[test]
    fn btw_status_maps_distinct_icons_and_aria_labels() {
        assert_eq!(BtwStatus::from_str("draft"), None);
        assert_eq!(
            BtwStatus::from_str("running").map(BtwStatus::icon_path),
            Some("loader-03")
        );
        assert_eq!(
            BtwStatus::from_str("error").map(BtwStatus::icon_path),
            Some("circle-x")
        );
        assert_eq!(
            BtwStatus::from_str("done").map(BtwStatus::icon_path),
            Some("check-circle")
        );

        assert_eq!(btw_tab_aria_label(None, "draft"), "New question");
        assert_eq!(
            btw_tab_aria_label(Some("Why did this fail?"), "running"),
            "Why did this fail?, Running"
        );
        assert_eq!(
            btw_tab_aria_label(Some("Why did this fail?"), "error"),
            "Why did this fail?, Error"
        );
        assert_eq!(
            btw_tab_aria_label(Some("Why did this fail?"), "done"),
            "Why did this fail?, Completed"
        );
    }

    #[test]
    fn quota_risk_level_maps_distinct_icons_and_short_labels() {
        assert_eq!(QuotaRiskLevel::from_summary(None, false), None);

        let exhausted = QuotaRiskLevel::from_summary(Some(Risk::Exhausted), false).unwrap();
        assert_eq!(exhausted.icon_path(), "shield-alert");
        assert_eq!(exhausted.short_label(), "Exhausted");

        let critical = QuotaRiskLevel::from_summary(Some(Risk::Critical), false).unwrap();
        assert_eq!(critical.icon_path(), "shield-alert");
        assert_eq!(critical.short_label(), "Critical");

        let watch = QuotaRiskLevel::from_summary(Some(Risk::Watch), false).unwrap();
        assert_eq!(watch.icon_path(), "alert-circle");
        assert_eq!(watch.short_label(), "Warning");

        let error_only = QuotaRiskLevel::from_summary(None, true).unwrap();
        assert_eq!(error_only, QuotaRiskLevel::Attention);
        assert_eq!(error_only.icon_path(), "alert-circle");
    }
}
