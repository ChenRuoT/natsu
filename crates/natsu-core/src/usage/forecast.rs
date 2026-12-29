//! Pure consumption pacing and forecast calculations for subscription quota
//! windows. Supports both Phase 1 cumulative-average degradation (zero storage
//! required) and Phase 2 same-cycle EWMA recent burn-rate forecasting with
//! burndown curve generation.
use super::{QuotaSample, Snapshot, Window};

/// Neutral band around linear elapsed time (matches T3 Code's ±5 pp pace rule).
pub const PACE_BAND_PP: f64 = 5.0;
/// Snapshots older than 30 minutes are marked stale for forecast confidence.
pub const STALE_AFTER_MS: i64 = 30 * 60_000;
/// Minimum consumed share before projecting end-of-window usage or ETA.
pub const MIN_USED_FOR_PROJECTION: f64 = 2.0;
/// Minimum valid same-cycle observations needed before using EWMA.
pub const MIN_EWMA_SAMPLES: usize = 3;
/// Ignore sub-10s intervals when computing instantaneous burn rates.
const MIN_INTERVAL_MS: i64 = 10_000;
/// Within one cycle, a drop larger than 10 pp indicates a reset/rollback.
pub const RESET_DROP_PP: f64 = 10.0;
/// Ignore sub-0.05 percentage-point jitter when deciding whether usage changed.
pub const MIN_PERCENT_DELTA: f64 = 0.05;
/// Tolerance for matching `resets_at` across API jitter (±60 s).
pub const CYCLE_MATCH_TOLERANCE_MS: i64 = 60_000;
/// Readings come every 15 minutes while Natsu runs. Further apart than this,
/// it was closed, asleep or could not read the quota.
pub const UNRECORDED_AFTER_MS: i64 = 45 * MINUTE_MS;
/// Threshold below which an EWMA rate is treated as a flat plateau.
const ZERO_RATE_EPS: f64 = 1e-4;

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

/// Which estimation method produced the burn rate and projection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForecastSource {
    /// Phase 1 fallback: `used_percent / elapsed_time`.
    CumulativeAverage,
    /// Phase 2 recent rate: time-weighted EWMA over same-cycle `quota_samples`.
    EwmaRecent,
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
    /// Burn rate in percent per hour (when baseline is ready; may be 0.0 for flat EWMA).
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
    /// Whether this forecast used same-cycle EWMA samples or cumulative average.
    pub source: ForecastSource,
    /// Number of valid same-cycle observations included in the active baseline.
    pub sample_count: usize,
}

/// One time/percent coordinate on a burndown curve.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BurndownPoint {
    pub at_ms: i64,
    pub used_percent: f64,
}

impl BurndownPoint {
    /// Whether nobody knows how usage got from this reading to the `next` one of
    /// its cycle. Equal readings are known however far apart: usage only grows
    /// within a cycle, so there was none.
    pub fn unrecorded_until(&self, next: &Self) -> bool {
        next.at_ms.saturating_sub(self.at_ms) > UNRECORDED_AFTER_MS
            && (next.used_percent - self.used_percent).abs() >= MIN_PERCENT_DELTA
    }
}

/// Pure rendering data model for a quota window's burndown chart.
#[derive(Clone, Debug, PartialEq)]
pub struct BurndownCurve {
    pub window_start_ms: i64,
    pub window_end_ms: i64,
    pub now_ms: i64,
    /// Observed same-cycle samples sorted ascending by `at_ms`.
    pub actual: Vec<BurndownPoint>,
    /// Straight even-pace reference line from `(start, 0%)` to `(end, 100%)`.
    pub reference: [BurndownPoint; 2],
    /// Extrapolated projection segment from current point to 100% or window end.
    pub projection: Vec<BurndownPoint>,
    /// Forecast summary backing this curve.
    pub forecast: WindowForecast,
    /// Exhaustion threshold (100% used).
    pub threshold_percent: f64,
    /// True when at least two observed points exist in the current cycle.
    pub has_history: bool,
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

/// Minimum total time span covered by same-cycle samples before trusting EWMA.
pub fn min_ewma_span_ms(minutes: u64) -> i64 {
    match minutes {
        0..=360 => 15 * MINUTE_MS,
        361..=1_440 => 30 * MINUTE_MS,
        1_441..=10_080 => 2 * HOUR_MS,
        _ => 6 * HOUR_MS,
    }
}

/// Half-life for time-weighted EWMA rate smoothing.
fn ewma_half_life_ms(minutes: u64) -> f64 {
    match minutes {
        0..=360 => (45 * MINUTE_MS) as f64,
        361..=1_440 => (3 * HOUR_MS) as f64,
        1_441..=10_080 => (12 * HOUR_MS) as f64,
        _ => (48 * HOUR_MS) as f64,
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

fn sanitize_percent(value: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, 100.0)
    } else {
        0.0
    }
}

/// Filter, deduplicate, and rollback-truncate historical observations to match
/// the current window cycle.
pub fn cycle_samples(
    window: &Window,
    updated_at: i64,
    now: i64,
    samples: &[QuotaSample],
) -> Vec<QuotaSample> {
    let Some(target_reset) = window.resets_at else {
        return Vec::new();
    };
    if target_reset <= now {
        return Vec::new();
    }
    let length_ms = (window.minutes as i64).saturating_mul(MINUTE_MS);
    let min_time = if length_ms > 0 {
        target_reset
            .saturating_sub(length_ms)
            .saturating_sub(CYCLE_MATCH_TOLERANCE_MS)
    } else {
        0
    };
    let max_time = now.saturating_add(CYCLE_MATCH_TOLERANCE_MS);

    let mut filtered: Vec<QuotaSample> = samples
        .iter()
        .copied()
        .filter(|s| {
            s.recorded_at > 0
                && s.recorded_at >= min_time
                && s.recorded_at <= max_time
                && s.used_percent.is_finite()
                && s.resets_at.is_some_and(|at| {
                    at.saturating_sub(target_reset).abs() <= CYCLE_MATCH_TOLERANCE_MS
                })
        })
        .map(|s| QuotaSample {
            recorded_at: s.recorded_at,
            used_percent: s.used_percent.clamp(0.0, 100.0),
            resets_at: s.resets_at,
        })
        .collect();

    filtered.sort_by_key(|s| s.recorded_at);

    // Collapse duplicate timestamps, keeping the latest observation at each ms.
    let mut deduped: Vec<QuotaSample> = Vec::with_capacity(filtered.len());
    for s in filtered {
        if let Some(last) = deduped.last_mut() {
            if last.recorded_at == s.recorded_at {
                *last = s;
                continue;
            }
        }
        deduped.push(s);
    }

    // If the live snapshot extends past the last persisted sample, include it.
    let live_used = sanitize_percent(window.used_percent);
    if updated_at > 0 && updated_at <= max_time && window.used_percent.is_finite() {
        if let Some(last) = deduped.last_mut() {
            if updated_at > last.recorded_at {
                deduped.push(QuotaSample {
                    recorded_at: updated_at,
                    used_percent: live_used,
                    resets_at: Some(target_reset),
                });
            } else if updated_at == last.recorded_at {
                last.used_percent = live_used;
                last.resets_at = Some(target_reset);
            }
        }
    }

    // Truncate pre-rollback samples if usage dropped sharply mid-cycle (e.g. reset credit).
    let mut start_idx = 0usize;
    for i in 1..deduped.len() {
        if deduped[i - 1].used_percent - deduped[i].used_percent > RESET_DROP_PP {
            start_idx = i;
        }
    }
    if start_idx > 0 {
        deduped.drain(0..start_idx);
    }

    deduped
}

/// Compute time-weighted EWMA burn rate (%/hour) from sanitized same-cycle samples.
/// Returns `None` if sample count or time span is insufficient.
fn ewma_burn_rate(samples: &[QuotaSample], minutes: u64) -> Option<f64> {
    if samples.len() < MIN_EWMA_SAMPLES {
        return None;
    }
    let span = samples
        .last()?
        .recorded_at
        .saturating_sub(samples.first()?.recorded_at);
    if span < min_ewma_span_ms(minutes) {
        return None;
    }
    let half_life = ewma_half_life_ms(minutes);
    let ln2 = std::f64::consts::LN_2;
    let mut ewma: Option<f64> = None;

    for pair in samples.windows(2) {
        let dt_ms = pair[1].recorded_at.saturating_sub(pair[0].recorded_at);
        if dt_ms < MIN_INTERVAL_MS {
            continue;
        }
        let dt_hours = dt_ms as f64 / HOUR_MS as f64;
        if dt_hours <= 0.0 || !dt_hours.is_finite() {
            continue;
        }
        // Small negative jitter (>= -RESET_DROP_PP) counts as zero incremental burn.
        let delta = (pair[1].used_percent - pair[0].used_percent).max(0.0);
        let inst_rate = delta / dt_hours;
        if !inst_rate.is_finite() {
            continue;
        }
        ewma = Some(match ewma {
            None => inst_rate,
            Some(prev) => {
                let alpha = (1.0 - (-ln2 * dt_ms as f64 / half_life).exp()).clamp(0.0, 1.0);
                alpha * inst_rate + (1.0 - alpha) * prev
            }
        });
    }

    ewma.filter(|r| r.is_finite() && *r >= 0.0)
}

fn compute_eta(
    used: f64,
    remaining: f64,
    rate_per_hour: f64,
    now: i64,
    resets_at: Option<i64>,
) -> (Option<i64>, bool) {
    if used >= 100.0 || rate_per_hour <= ZERO_RATE_EPS {
        return (None, false);
    }
    let hours_left = remaining / rate_per_hour;
    let ms_left = (hours_left * HOUR_MS as f64).round();
    if ms_left.is_finite() && ms_left >= 0.0 && ms_left <= (i64::MAX / 4) as f64 {
        let eta_at = now.saturating_add(ms_left as i64);
        let before_reset = resets_at.is_some_and(|r| eta_at < r);
        (Some(eta_at), before_reset)
    } else {
        (None, false)
    }
}

/// Phase 1 zero-storage forecast wrapper (always uses cumulative average).
pub fn forecast(window: &Window, updated_at: i64, now: i64) -> WindowForecast {
    forecast_with_samples(window, updated_at, now, &[])
}

/// Forecast using same-cycle EWMA samples when sufficient, gracefully falling
/// back to Phase 1 cumulative average otherwise.
pub fn forecast_with_samples(
    window: &Window,
    updated_at: i64,
    now: i64,
    samples: &[QuotaSample],
) -> WindowForecast {
    if window.resets_at.is_some_and(|at| at <= now) {
        return forecast_with_cycle_samples(window, updated_at, now, &[]);
    }
    let active_samples = cycle_samples(window, updated_at, now, samples);
    forecast_with_cycle_samples(window, updated_at, now, &active_samples)
}

/// Forecast from already-filtered same-cycle samples (from [`cycle_samples`]),
/// avoiding redundant sample scans when the caller also builds a burndown curve.
pub fn forecast_with_cycle_samples(
    window: &Window,
    updated_at: i64,
    now: i64,
    active_samples: &[QuotaSample],
) -> WindowForecast {
    let used = sanitize_percent(window.used_percent);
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
            source: ForecastSource::CumulativeAverage,
            sample_count: 0,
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

    let sample_count = active_samples.len();

    let ewma = if window.resets_at.is_some() {
        ewma_burn_rate(active_samples, window.minutes)
    } else {
        None
    };

    let (
        source,
        baseline_ready,
        burn_rate_per_hour,
        projected_end_percent,
        eta_ms,
        hits_limit_before_reset,
    ) = if let Some(rate) = ewma {
        let rate_clean = if rate <= ZERO_RATE_EPS { 0.0 } else { rate };
        let remaining_hours = remaining_ms.unwrap_or(0).max(0) as f64 / HOUR_MS as f64;
        let projected = if used >= 100.0 {
            100.0
        } else {
            (used + rate_clean * remaining_hours).max(used)
        };
        let (eta, hits) = compute_eta(used, remaining, rate_clean, now, window.resets_at);
        if used <= 0.0 && rate_clean <= ZERO_RATE_EPS {
            // Completely unused window: keep pace visible without inventing a projection.
            (ForecastSource::EwmaRecent, false, None, None, None, false)
        } else {
            (
                ForecastSource::EwmaRecent,
                true,
                Some(rate_clean),
                Some(projected),
                eta,
                hits,
            )
        }
    } else {
        let ready = elapsed_ms
            .is_some_and(|elapsed| elapsed >= min_baseline_ms(window.minutes) && elapsed > 0)
            && used >= MIN_USED_FOR_PROJECTION;
        match (ready, elapsed_share, elapsed_ms) {
            (true, Some(elapsed), Some(elapsed_ms_i64)) if elapsed > 0.0 => {
                let elapsed_hours = elapsed_ms_i64 as f64 / HOUR_MS as f64;
                let rate_per_hour = used / elapsed_hours;
                let projected = used / elapsed;
                let (eta, hits) =
                    compute_eta(used, remaining, rate_per_hour, now, window.resets_at);
                (
                    ForecastSource::CumulativeAverage,
                    true,
                    Some(rate_per_hour),
                    Some(projected),
                    eta,
                    hits,
                )
            }
            _ => (
                ForecastSource::CumulativeAverage,
                false,
                None,
                None,
                None,
                false,
            ),
        }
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
        source,
        sample_count,
    }
}

/// Build a burndown curve for UI rendering. Returns `None` when the window lacks
/// a valid duration, lacks `resets_at`, or has already passed its reset time.
pub fn build_burndown(
    window: &Window,
    updated_at: i64,
    now: i64,
    samples: &[QuotaSample],
) -> Option<BurndownCurve> {
    let window_end_ms = window.resets_at?;
    let length_ms = (window.minutes as i64).saturating_mul(MINUTE_MS);
    if length_ms <= 0 || window_end_ms <= now {
        return None;
    }
    let active = cycle_samples(window, updated_at, now, samples);
    let forecast = forecast_with_cycle_samples(window, updated_at, now, &active);
    build_burndown_with_forecast(window, now, forecast, &active)
}

/// Build a burndown curve reusing an already-computed [`WindowForecast`] and
/// [`cycle_samples`] output so callers do not scan samples multiple times.
pub fn build_burndown_with_forecast(
    window: &Window,
    now: i64,
    forecast: WindowForecast,
    active: &[QuotaSample],
) -> Option<BurndownCurve> {
    let window_end_ms = window.resets_at?;
    let length_ms = (window.minutes as i64).saturating_mul(MINUTE_MS);
    if length_ms <= 0 || window_end_ms <= now {
        return None;
    }
    let window_start_ms = window_end_ms.saturating_sub(length_ms);
    let clamped_now = now.clamp(window_start_ms, window_end_ms);

    let actual: Vec<BurndownPoint> = active
        .iter()
        .map(|s| BurndownPoint {
            at_ms: s.recorded_at.clamp(window_start_ms, window_end_ms),
            used_percent: s.used_percent.clamp(0.0, 100.0),
        })
        .collect();
    let has_history = actual.len() >= 2;

    let reference = [
        BurndownPoint {
            at_ms: window_start_ms,
            used_percent: 0.0,
        },
        BurndownPoint {
            at_ms: window_end_ms,
            used_percent: 100.0,
        },
    ];

    let mut projection = Vec::new();
    if forecast.baseline_ready && forecast.used_percent < 100.0 {
        let anchor = actual.last().copied().unwrap_or(BurndownPoint {
            at_ms: clamped_now,
            used_percent: forecast.used_percent,
        });
        if anchor.at_ms < window_end_ms {
            let end_point = if forecast.hits_limit_before_reset {
                if let Some(eta) = forecast
                    .eta_ms
                    .filter(|&e| e > anchor.at_ms && e < window_end_ms)
                {
                    BurndownPoint {
                        at_ms: eta,
                        used_percent: 100.0,
                    }
                } else {
                    let end_used = forecast
                        .projected_end_percent
                        .unwrap_or(anchor.used_percent)
                        .clamp(0.0, 100.0);
                    BurndownPoint {
                        at_ms: window_end_ms,
                        used_percent: end_used,
                    }
                }
            } else {
                let end_used = forecast
                    .projected_end_percent
                    .unwrap_or(anchor.used_percent)
                    .clamp(0.0, 100.0);
                BurndownPoint {
                    at_ms: window_end_ms,
                    used_percent: end_used,
                }
            };
            projection.push(anchor);
            projection.push(end_point);
        }
    }

    Some(BurndownCurve {
        window_start_ms,
        window_end_ms,
        now_ms: clamped_now,
        actual,
        reference,
        projection,
        forecast,
        threshold_percent: 100.0,
        has_history,
    })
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

    fn sample(offset_ms: i64, used_percent: f64, resets_at: Option<i64>) -> QuotaSample {
        QuotaSample {
            recorded_at: NOW + offset_ms,
            used_percent,
            resets_at,
        }
    }

    #[test]
    fn insufficient_samples_fall_back_to_cumulative_average() {
        let reset = Some(NOW + 240 * MINUTE_MS); // 5h window, 1h elapsed
        let w = win(40.0, 300, Some(240 * MINUTE_MS));
        // Only 2 samples (< MIN_EWMA_SAMPLES = 3)
        let f = forecast_with_samples(
            &w,
            NOW,
            NOW,
            &[sample(-30 * MINUTE_MS, 20.0, reset), sample(0, 40.0, reset)],
        );
        assert_eq!(f.source, ForecastSource::CumulativeAverage);
        assert_eq!(f.sample_count, 2);
        assert!(f.baseline_ready);
        assert!((f.burn_rate_per_hour.unwrap() - 40.0).abs() < 0.01);

        // 3 samples, but total span 10m (< 15m min_ewma_span for 5h window)
        let short = forecast_with_samples(
            &w,
            NOW,
            NOW,
            &[
                sample(-10 * MINUTE_MS, 30.0, reset),
                sample(-5 * MINUTE_MS, 35.0, reset),
                sample(0, 40.0, reset),
            ],
        );
        assert_eq!(short.source, ForecastSource::CumulativeAverage);
        assert_eq!(short.sample_count, 3);
    }

    #[test]
    fn ewma_weights_recent_burst_above_cumulative_average() {
        // 5h window, 2h elapsed, 3h left.
        // Slow first 90m (+10%), then burst in last 30m (+30% => 60%/h recent rate).
        let reset = Some(NOW + 180 * MINUTE_MS);
        let w = win(40.0, 300, Some(180 * MINUTE_MS));
        let samples = [
            sample(-120 * MINUTE_MS, 0.0, reset),
            sample(-90 * MINUTE_MS, 3.0, reset),
            sample(-60 * MINUTE_MS, 6.0, reset),
            sample(-30 * MINUTE_MS, 10.0, reset),
            sample(0, 40.0, reset),
        ];
        let f = forecast_with_samples(&w, NOW, NOW, &samples);
        assert_eq!(f.source, ForecastSource::EwmaRecent);
        assert!(f.baseline_ready);
        assert_eq!(f.sample_count, 5);
        // Cumulative average is only 40%/2h = 20%/h; EWMA must sit well above it.
        assert!(
            f.burn_rate_per_hour.unwrap() > 25.0,
            "expected EWMA > 25%/h, got {:?}",
            f.burn_rate_per_hour
        );
        assert!(f.hits_limit_before_reset);
        assert!(f.projected_end_percent.unwrap() > 100.0);
    }

    #[test]
    fn ewma_flat_plateau_reports_zero_rate_and_lasts_until_reset() {
        let reset = Some(NOW + 180 * MINUTE_MS);
        let w = win(35.0, 300, Some(180 * MINUTE_MS));
        let samples = [
            sample(-60 * MINUTE_MS, 35.0, reset),
            sample(-30 * MINUTE_MS, 35.0, reset),
            sample(0, 35.0, reset),
        ];
        let f = forecast_with_samples(&w, NOW, NOW, &samples);
        assert_eq!(f.source, ForecastSource::EwmaRecent);
        assert!(f.baseline_ready);
        assert_eq!(f.burn_rate_per_hour, Some(0.0));
        assert_eq!(f.projected_end_percent, Some(35.0));
        assert_eq!(f.eta_ms, None);
        assert!(!f.hits_limit_before_reset);
    }

    #[test]
    fn resets_at_change_and_mid_cycle_rollback_truncate_old_baseline() {
        let reset = Some(NOW + 200 * MINUTE_MS);
        let old_reset = Some(NOW - 100 * MINUTE_MS);
        let w = win(20.0, 300, Some(200 * MINUTE_MS));

        // Old cycle samples must be ignored completely, while ±1s jitter matches.
        let samples = [
            sample(-90 * MINUTE_MS, 90.0, old_reset),
            sample(-60 * MINUTE_MS, 95.0, old_reset),
            sample(-30 * MINUTE_MS, 10.0, reset.map(|r| r + 1_000)),
            sample(-15 * MINUTE_MS, 15.0, reset.map(|r| r - 1_000)),
            sample(0, 20.0, reset),
        ];
        let active = cycle_samples(&w, NOW, NOW, &samples);
        assert_eq!(active.len(), 3);
        assert_eq!(active[0].used_percent, 10.0);

        // Mid-cycle rollback (e.g. reset credit consumed while resets_at stayed identical).
        let rolled = [
            sample(-60 * MINUTE_MS, 60.0, reset),
            sample(-45 * MINUTE_MS, 85.0, reset),
            sample(-30 * MINUTE_MS, 5.0, reset), // drop of 80 pp > 10 pp
            sample(-15 * MINUTE_MS, 12.0, reset),
            sample(0, 20.0, reset),
        ];
        let after = cycle_samples(&w, NOW, NOW, &rolled);
        assert_eq!(after.len(), 3);
        assert_eq!(after[0].used_percent, 5.0);
        let f = forecast_with_samples(&w, NOW, NOW, &rolled);
        assert_eq!(f.source, ForecastSource::EwmaRecent);
        assert!(f.burn_rate_per_hour.unwrap().is_finite());
    }

    #[test]
    fn handles_duplicate_timestamps_and_float_anomalies() {
        let reset = Some(NOW + 200 * MINUTE_MS);
        let w = win(f64::NAN, 300, Some(200 * MINUTE_MS));
        let samples = [
            sample(-30 * MINUTE_MS, f64::INFINITY, reset),
            sample(-30 * MINUTE_MS, -5.0, reset),
            sample(-20 * MINUTE_MS, 10.0, reset),
            sample(-20 * MINUTE_MS, 12.0, reset), // duplicate ts -> keep 12.0
            sample(0, 140.0, reset),              // clamped to 100.0
        ];
        let active = cycle_samples(&w, NOW, NOW, &samples);
        assert_eq!(active.len(), 3);
        assert_eq!(active[0].used_percent, 0.0);
        assert_eq!(active[1].used_percent, 12.0);
        assert_eq!(active[2].used_percent, 100.0);
    }

    #[test]
    fn only_a_long_change_is_unrecorded() {
        let at = |minutes: i64, used_percent| BurndownPoint {
            at_ms: NOW + minutes * MINUTE_MS,
            used_percent,
        };
        let from = at(0, 20.0);
        // Two polls missed, then a night without Natsu.
        assert!(!from.unrecorded_until(&at(45, 30.0)));
        assert!(from.unrecorded_until(&at(600, 30.0)));
        // Usage that did not move was not spent meanwhile.
        assert!(!from.unrecorded_until(&at(600, 20.0)));
    }

    #[test]
    fn burndown_curve_handles_projection_plateau_and_degradation() {
        // Missing reset or past reset => None
        assert!(build_burndown(&win(40.0, 300, None), NOW, NOW, &[]).is_none());
        assert!(build_burndown(&win(40.0, 300, Some(-1_000)), NOW, NOW, &[]).is_none());

        // Cold start (< 30m elapsed, 1 sample) => curve exists, no misleading projection
        let cold_reset = Some(NOW + 285 * MINUTE_MS);
        let cold = build_burndown(
            &win(10.0, 300, Some(285 * MINUTE_MS)),
            NOW,
            NOW,
            &[sample(0, 10.0, cold_reset)],
        )
        .unwrap();
        assert!(!cold.has_history);
        assert!(cold.projection.is_empty());

        // Fast EWMA burn => projection ends at 100% before window_end_ms
        let reset = Some(NOW + 180 * MINUTE_MS);
        let w = win(50.0, 300, Some(180 * MINUTE_MS));
        let samples = [
            sample(-60 * MINUTE_MS, 10.0, reset),
            sample(-30 * MINUTE_MS, 30.0, reset),
            sample(0, 50.0, reset),
        ];
        let curve = build_burndown(&w, NOW, NOW, &samples).unwrap();
        assert!(curve.has_history);
        assert_eq!(curve.actual.len(), 3);
        assert_eq!(curve.reference[0].used_percent, 0.0);
        assert_eq!(curve.reference[1].used_percent, 100.0);
        assert_eq!(curve.projection.len(), 2);
        assert_eq!(curve.projection[1].used_percent, 100.0);
        assert!(curve.projection[1].at_ms < curve.window_end_ms);

        // Flat plateau => horizontal projection to window end
        let flat_samples = [
            sample(-60 * MINUTE_MS, 30.0, reset),
            sample(-30 * MINUTE_MS, 30.0, reset),
            sample(0, 30.0, reset),
        ];
        let flat = build_burndown(
            &win(30.0, 300, Some(180 * MINUTE_MS)),
            NOW,
            NOW,
            &flat_samples,
        )
        .unwrap();
        assert_eq!(flat.projection.len(), 2);
        assert_eq!(flat.projection[1].at_ms, flat.window_end_ms);
        assert_eq!(flat.projection[1].used_percent, 30.0);
    }

    #[test]
    fn deduplicated_forecast_and_burndown_helpers_match_public_entrypoints() {
        let reset = Some(NOW + 180 * MINUTE_MS);
        let cases: Vec<(Window, Vec<QuotaSample>)> = vec![
            // Normal EWMA burst hitting limit before reset
            (
                win(50.0, 300, Some(180 * MINUTE_MS)),
                vec![
                    sample(-90 * MINUTE_MS, 5.0, reset),
                    sample(-60 * MINUTE_MS, 10.0, reset),
                    sample(-30 * MINUTE_MS, 30.0, reset),
                    sample(0, 50.0, reset),
                ],
            ),
            // Flat plateau
            (
                win(30.0, 300, Some(180 * MINUTE_MS)),
                vec![
                    sample(-60 * MINUTE_MS, 30.0, reset),
                    sample(-30 * MINUTE_MS, 30.0, reset),
                    sample(0, 30.0, reset),
                ],
            ),
            // Cold start (1 sample)
            (
                win(10.0, 300, Some(285 * MINUTE_MS)),
                vec![sample(0, 10.0, Some(NOW + 285 * MINUTE_MS))],
            ),
            // Exhausted window
            (
                win(100.0, 300, Some(60 * MINUTE_MS)),
                vec![
                    sample(-60 * MINUTE_MS, 80.0, Some(NOW + 60 * MINUTE_MS)),
                    sample(0, 100.0, Some(NOW + 60 * MINUTE_MS)),
                ],
            ),
            // Missing reset
            (win(40.0, 300, None), vec![]),
            // Past reset
            (win(40.0, 300, Some(-1_000)), vec![]),
        ];

        for (w, samples) in cases {
            let expected_forecast = forecast_with_samples(&w, NOW, NOW, &samples);
            let active = cycle_samples(&w, NOW, NOW, &samples);
            let actual_forecast = forecast_with_cycle_samples(&w, NOW, NOW, &active);
            assert_eq!(actual_forecast, expected_forecast);

            let expected_curve = build_burndown(&w, NOW, NOW, &samples);
            let actual_curve = build_burndown_with_forecast(&w, NOW, actual_forecast, &active);
            assert_eq!(actual_curve, expected_curve);
        }
    }
}
