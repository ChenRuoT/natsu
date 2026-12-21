//! Pure consumption pacing and forecast calculations for subscription quota
//! windows. Zero storage required: computes everything from
//! `{ used_percent, minutes, resets_at, updated_at }` with strict cold-start
//! and missing-data degradation.
use super::{Snapshot, Window};

/// Neutral band around linear elapsed time (matches T3 Code's ±5 pp pace rule).
pub const PACE_BAND_PP: f64 = 5.0;
/// Snapshots older than 30 minutes are marked stale for forecast confidence.
pub const STALE_AFTER_MS: i64 = 30 * 60_000;
/// Minimum consumed share before projecting end-of-window usage or ETA.
pub const MIN_USED_FOR_PROJECTION: f64 = 2.0;

const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const DAY_MS: i64 = 24 * HOUR_MS;

/// Where current consumption sits relative to even pacing through the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    Under,
    On,
    Ahead,
}

/// Ordered risk level across a quota window, account, or provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Risk {
    Normal,
    Watch,
    Critical,
    Exhausted,
}

/// Derived pacing and forecast metrics for one quota window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowForecast {
    pub used_percent: f64,
    pub remaining_percent: f64,
    /// Fraction of the window already elapsed, clamped to `0.0..=1.0`.
    pub elapsed_share: Option<f64>,
    /// `used_percent - elapsed_share * 100.0`.
    pub pace_gap_pp: Option<f64>,
    pub pace: Option<Pace>,
    /// Cumulative burn rate in percent per hour (when baseline is ready and > 0).
    pub burn_rate_per_hour: Option<f64>,
    /// Unclamped projected usage percent at window end (may exceed 100%).
    pub projected_end_percent: Option<f64>,
    /// Projected Unix ms timestamp when consumption reaches 100%.
    pub eta_ms: Option<i64>,
    /// True when `eta_ms` lands strictly before `resets_at`.
    pub hits_limit_before_reset: bool,
    /// Remaining daily percent budget for multi-day windows (≥ 2 days).
    pub daily_budget_percent: Option<f64>,
    pub risk: Risk,
    pub reset_due: bool,
    pub baseline_ready: bool,
    pub stale: bool,
}

impl WindowForecast {
    /// Position of the even-pace tick as a fraction `0.0..=1.0` from the left.
    pub fn pace_tick(&self, show_remaining: bool) -> Option<f64> {
        let elapsed = self.elapsed_share?;
        Some(if show_remaining {
            (1.0 - elapsed).clamp(0.0, 1.0)
        } else {
            elapsed.clamp(0.0, 1.0)
        })
    }

    /// Time left until projected exhaustion from `now`, if hitting limit before reset.
    pub fn eta_remaining_ms(&self, now: i64) -> Option<i64> {
        if !self.hits_limit_before_reset {
            return None;
        }
        self.eta_ms.map(|eta| eta.saturating_sub(now))
    }
}

/// Minimum elapsed time before extrapolating a window's cumulative rate.
pub fn min_baseline_ms(minutes: u64) -> i64 {
    match minutes {
        0..=360 => 30 * MINUTE_MS,
        361..=1_440 => HOUR_MS,
        1_441..=10_080 => 6 * HOUR_MS,
        _ => 12 * HOUR_MS,
    }
}

/// Margin before exhaustion where an ETA turns `Critical`.
pub fn critical_eta_margin_ms(minutes: u64) -> i64 {
    match minutes {
        0..=360 => 30 * MINUTE_MS,
        361..=1_440 => 2 * HOUR_MS,
        1_441..=10_080 => 12 * HOUR_MS,
        _ => 24 * HOUR_MS,
    }
}

pub fn is_stale(updated_at: i64, now: i64) -> bool {
    updated_at > 0 && now.saturating_sub(updated_at) > STALE_AFTER_MS
}

pub fn forecast(window: &Window, updated_at: i64, now: i64) -> WindowForecast {
    let used = if window.used_percent.is_finite() {
        window.used_percent.clamp(0.0, 100.0)
    } else {
        0.0
    };
    let remaining = (100.0 - used).clamp(0.0, 100.0);
    let stale = is_stale(updated_at, now);
    let reset_due = window.resets_at.is_some_and(|at| at <= now);

    // If a reset timestamp already passed, avoid projecting stale usage forward.
    if reset_due {
        return WindowForecast {
            used_percent: used,
            remaining_percent: remaining,
            elapsed_share: None,
            pace_gap_pp: None,
            pace: None,
            burn_rate_per_hour: None,
            projected_end_percent: None,
            eta_ms: None,
            hits_limit_before_reset: false,
            daily_budget_percent: None,
            risk: Risk::Normal,
            reset_due: true,
            baseline_ready: false,
            stale,
        };
    }

    let length_ms = (window.minutes as i64).saturating_mul(MINUTE_MS);
    let (elapsed_share, elapsed_ms, remaining_ms) = match window.resets_at {
        Some(resets_at) if length_ms > 0 => {
            let rem = resets_at.saturating_sub(now).clamp(0, length_ms);
            let elapsed = length_ms.saturating_sub(rem);
            (
                Some(elapsed as f64 / length_ms as f64),
                Some(elapsed),
                Some(rem),
            )
        }
        _ => (None, None, None),
    };

    let pace_gap_pp = elapsed_share.map(|e| used - e * 100.0);
    let pace = pace_gap_pp.map(|gap| {
        if gap > PACE_BAND_PP {
            Pace::Ahead
        } else if gap < -PACE_BAND_PP {
            Pace::Under
        } else {
            Pace::On
        }
    });

    let baseline_ready = elapsed_ms
        .is_some_and(|elapsed| elapsed >= min_baseline_ms(window.minutes) && elapsed > 0)
        && used >= MIN_USED_FOR_PROJECTION;

    let (burn_rate_per_hour, projected_end_percent, eta_ms, hits_limit_before_reset) =
        match (baseline_ready, elapsed_share, elapsed_ms) {
            (true, Some(elapsed), Some(elapsed_ms_i64)) if elapsed > 0.0 => {
                let elapsed_hours = elapsed_ms_i64 as f64 / HOUR_MS as f64;
                let rate_per_hour = used / elapsed_hours;
                let projected = used / elapsed;
                let (eta, hits) = if used < 100.0 && rate_per_hour > 0.0 {
                    let hours_left = remaining / rate_per_hour;
                    let ms_left = (hours_left * HOUR_MS as f64).round();
                    if ms_left.is_finite() && ms_left >= 0.0 && ms_left <= (i64::MAX / 4) as f64 {
                        let eta_at = now.saturating_add(ms_left as i64);
                        let before_reset = window.resets_at.is_some_and(|r| eta_at < r);
                        (Some(eta_at), before_reset)
                    } else {
                        (None, false)
                    }
                } else {
                    (None, false)
                };
                (Some(rate_per_hour), Some(projected), eta, hits)
            }
            _ => (None, None, None, false),
        };

    let daily_budget_percent = if window.minutes >= 2_880 && used < 100.0 {
        remaining_ms.map(|rem| {
            let days_left = (rem as f64 / DAY_MS as f64).max(1.0);
            remaining / days_left
        })
    } else {
        None
    };

    let risk = if used >= 100.0 {
        Risk::Exhausted
    } else if used >= 90.0
        || (hits_limit_before_reset
            && eta_ms.is_some_and(|eta| {
                eta.saturating_sub(now) <= critical_eta_margin_ms(window.minutes)
            }))
    {
        Risk::Critical
    } else if used >= 80.0
        || pace == Some(Pace::Ahead)
        || projected_end_percent.is_some_and(|p| p >= 95.0)
    {
        Risk::Watch
    } else {
        Risk::Normal
    };

    WindowForecast {
        used_percent: used,
        remaining_percent: remaining,
        elapsed_share,
        pace_gap_pp,
        pace,
        burn_rate_per_hour,
        projected_end_percent,
        eta_ms,
        hits_limit_before_reset,
        daily_budget_percent,
        risk,
        reset_due: false,
        baseline_ready,
        stale,
    }
}

/// Highest risk across a snapshot's windows (including model groups if present).
pub fn worst_risk(snapshot: &Snapshot, now: i64) -> Option<Risk> {
    snapshot
        .windows
        .iter()
        .chain(
            snapshot
                .groups
                .iter()
                .flat_map(|g| g.windows.iter().map(|item| &item.window)),
        )
        .map(|w| forecast(w, snapshot.updated_at, now).risk)
        .max()
}

/// Soonest projected exhaustion timestamp across a snapshot's windows.
pub fn soonest_eta(snapshot: &Snapshot, now: i64) -> Option<i64> {
    snapshot
        .windows
        .iter()
        .filter_map(|w| {
            let f = forecast(w, snapshot.updated_at, now);
            f.hits_limit_before_reset.then_some(f.eta_ms).flatten()
        })
        .min()
}

/// Compact rate string: `%/h` for short windows (< 2 days), `%/d` for multi-day.
pub fn format_rate(burn_rate_per_hour: f64, minutes: u64) -> String {
    if minutes >= 2_880 {
        format!("{:.1}%/d", burn_rate_per_hour * 24.0)
    } else {
        format!("{burn_rate_per_hour:.1}%/h")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::{WindowGroup, WindowGroupItem};

    const NOW: i64 = 1_800_000_000_000;

    fn win(used_percent: f64, minutes: u64, resets_in_ms: Option<i64>) -> Window {
        Window {
            used_percent,
            minutes,
            resets_at: resets_in_ms.map(|delta| NOW + delta),
        }
    }

    #[test]
    fn pace_band_matches_plus_minus_five_points() {
        // 5h window, halfway elapsed (2h30m left)
        let half = 150 * MINUTE_MS;
        assert_eq!(
            forecast(&win(44.9, 300, Some(half)), NOW, NOW).pace,
            Some(Pace::Under)
        );
        assert_eq!(
            forecast(&win(45.0, 300, Some(half)), NOW, NOW).pace,
            Some(Pace::On)
        );
        assert_eq!(
            forecast(&win(55.0, 300, Some(half)), NOW, NOW).pace,
            Some(Pace::On)
        );
        assert_eq!(
            forecast(&win(55.1, 300, Some(half)), NOW, NOW).pace,
            Some(Pace::Ahead)
        );
    }

    #[test]
    fn cold_start_suppresses_projection_and_eta() {
        // 5h window, only 20m elapsed (< 30m minimum)
        let f = forecast(&win(15.0, 300, Some(280 * MINUTE_MS)), NOW, NOW);
        assert!(!f.baseline_ready);
        assert_eq!(f.projected_end_percent, None);
        assert_eq!(f.eta_ms, None);
        assert!(!f.hits_limit_before_reset);
        assert_eq!(f.pace, Some(Pace::Ahead));

        // 5h window, 2h elapsed, but only 1.5% used (< 2% minimum)
        let tiny = forecast(&win(1.5, 300, Some(180 * MINUTE_MS)), NOW, NOW);
        assert!(!tiny.baseline_ready);
        assert_eq!(tiny.projected_end_percent, None);
        assert_eq!(tiny.eta_ms, None);

        // Weekly window, 5h elapsed (< 6h minimum)
        let wk = forecast(
            &win(10.0, 10_080, Some((10_080 - 300) * MINUTE_MS)),
            NOW,
            NOW,
        );
        assert!(!wk.baseline_ready);
        assert_eq!(wk.eta_ms, None);
    }

    #[test]
    fn projects_exhaustion_before_reset_and_flags_critical_eta() {
        // 5h window, 1h elapsed, 60% used => 60%/h => 40% left => ETA in 40m (critical? 40m > 30m => Watch)
        let watch = forecast(&win(60.0, 300, Some(240 * MINUTE_MS)), NOW, NOW);
        assert!(watch.baseline_ready);
        assert!((watch.projected_end_percent.unwrap() - 300.0).abs() < 0.01);
        assert!(watch.hits_limit_before_reset);
        assert_eq!(watch.eta_remaining_ms(NOW), Some(40 * MINUTE_MS));
        assert_eq!(watch.risk, Risk::Watch);

        // 5h window, 1h elapsed, 80% used => 80%/h => 20% left => ETA in 15m (<= 30m => Critical)
        let crit = forecast(&win(80.0, 300, Some(240 * MINUTE_MS)), NOW, NOW);
        assert!(crit.hits_limit_before_reset);
        assert_eq!(crit.eta_remaining_ms(NOW), Some(15 * MINUTE_MS));
        assert_eq!(crit.risk, Risk::Critical);
    }

    #[test]
    fn under_pace_weekly_window_reports_daily_budget_and_no_hit() {
        // 7d window, 2d elapsed, 20% used => 10%/d => projected 70%, 80% left over 5d = 16%/d
        let f = forecast(&win(20.0, 10_080, Some(5 * DAY_MS)), NOW, NOW);
        assert!(f.baseline_ready);
        assert_eq!(f.pace, Some(Pace::Under));
        assert_eq!(f.risk, Risk::Normal);
        assert!(!f.hits_limit_before_reset);
        assert!((f.projected_end_percent.unwrap() - 70.0).abs() < 0.01);
        assert!((f.daily_budget_percent.unwrap() - 16.0).abs() < 0.01);
        assert_eq!(
            format_rate(f.burn_rate_per_hour.unwrap(), 10_080),
            "10.0%/d"
        );
    }

    #[test]
    fn missing_reset_zero_burn_and_past_reset_degrade_safely() {
        let missing = forecast(&win(50.0, 300, None), NOW, NOW);
        assert_eq!(missing.elapsed_share, None);
        assert_eq!(missing.pace, None);
        assert_eq!(missing.eta_ms, None);
        assert_eq!(missing.risk, Risk::Normal);

        let zero = forecast(&win(0.0, 300, Some(150 * MINUTE_MS)), NOW, NOW);
        assert!(!zero.baseline_ready);
        assert_eq!(zero.burn_rate_per_hour, None);
        assert_eq!(zero.eta_ms, None);
        assert_eq!(zero.pace, Some(Pace::Under));

        let due = forecast(&win(99.0, 300, Some(-1_000)), NOW, NOW);
        assert!(due.reset_due);
        assert_eq!(due.risk, Risk::Normal);
        assert_eq!(due.eta_ms, None);
        assert_eq!(due.pace, None);
    }

    #[test]
    fn stale_exhausted_and_worst_risk_across_groups() {
        let stale = forecast(
            &win(40.0, 300, Some(150 * MINUTE_MS)),
            NOW - STALE_AFTER_MS - 1,
            NOW,
        );
        assert!(stale.stale);

        let exhausted = forecast(&win(100.0, 300, Some(60 * MINUTE_MS)), NOW, NOW);
        assert_eq!(exhausted.risk, Risk::Exhausted);
        assert_eq!(exhausted.remaining_percent, 0.0);
        assert_eq!(exhausted.eta_ms, None);

        let snapshot = Snapshot {
            windows: vec![win(20.0, 10_080, Some(5 * DAY_MS))],
            groups: vec![WindowGroup {
                name: "Gemini".into(),
                windows: vec![WindowGroupItem {
                    id: "gemini-5h".into(),
                    label: Some("5-hour limit".into()),
                    window: win(95.0, 300, Some(120 * MINUTE_MS)),
                }],
            }],
            updated_at: NOW,
            ..Default::default()
        };
        assert_eq!(worst_risk(&snapshot, NOW), Some(Risk::Critical));
    }

    #[test]
    fn pace_tick_flips_for_remaining_mode() {
        let f = forecast(&win(30.0, 300, Some(90 * MINUTE_MS)), NOW, NOW);
        assert!((f.pace_tick(false).unwrap() - 0.7).abs() < 0.001);
        assert!((f.pace_tick(true).unwrap() - 0.3).abs() < 0.001);
    }
}
