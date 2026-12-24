//! The `Intl.NumberFormat` and `Intl.DateTimeFormat` output the desktop page
//! shows, for English and Simplified Chinese.
use crate::i18n::Locale;
use chrono::{Datelike, NaiveDateTime};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub locale: Locale,
}

/// Half away from zero to `digits` decimals, like Intl's `halfExpand`.
fn round_to(value: f64, digits: i32) -> f64 {
    let scale = 10f64.powi(digits);
    (value * scale).round() / scale
}

/// `1234567.5` → `1,234,567.5`.
fn group(text: &str) -> String {
    let (sign, text) = text
        .strip_prefix('-')
        .map_or(("", text), |rest| ("-", rest));
    let (whole, fraction) = text
        .split_once('.')
        .map_or((text, None), |(w, f)| (w, Some(f)));
    let mut out = String::new();
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    match fraction {
        Some(fraction) => format!("{sign}{out}.{fraction}"),
        None => format!("{sign}{out}"),
    }
}

/// Between `min` and `max` fraction digits, without grouping.
fn digits(value: f64, min: usize, max: usize) -> String {
    let text = format!("{:.*}", max, round_to(value, max as i32));
    let Some((whole, fraction)) = text.split_once('.') else {
        return text;
    };
    let mut fraction = fraction.trim_end_matches('0').to_owned();
    while fraction.len() < min {
        fraction.push('0');
    }
    let whole = if whole == "-0" { "0" } else { whole };
    if fraction.is_empty() {
        whole.to_owned()
    } else {
        format!("{whole}.{fraction}")
    }
}

/// At most `count` significant digits, trailing zeros dropped.
fn significant(value: f64, count: i32) -> String {
    if value == 0. || !value.is_finite() {
        return "0".into();
    }
    let magnitude = value.abs().log10().floor() as i32;
    let decimals = count - 1 - magnitude;
    if decimals > 0 {
        let rounded = round_to(value, decimals);
        // Rounding may carry into a new digit (0.0996 → 0.1).
        let magnitude = rounded.abs().log10().floor() as i32;
        digits(rounded, 0, (count - 1 - magnitude).max(0) as usize)
    } else {
        let scale = 10f64.powi(-decimals);
        format!("{:.0}", (value / scale).round() * scale)
    }
}

const WEEKDAYS_ZH: [&str; 7] = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];

impl Format {
    pub fn new(locale: Locale) -> Self {
        Self { locale }
    }
    fn chinese(self) -> bool {
        self.locale == Locale::ZhCn
    }

    /// `notation: "compact", maximumFractionDigits: 1`.
    pub fn compact(self, value: f64) -> String {
        let units: &[(f64, &str)] = if self.chinese() {
            &[(1e12, "万亿"), (1e8, "亿"), (1e4, "万")]
        } else {
            &[(1e12, "T"), (1e9, "B"), (1e6, "M"), (1e3, "K")]
        };
        let size = value.abs();
        let sign = if value < 0. { "-" } else { "" };
        // The unit the value reaches, moved up when rounding carries into
        // the next one: 999.96 reads 1K and 999,960 reads 1M.
        let mut pick = units.iter().position(|&(unit, _)| size >= unit);
        let reaches = |index: usize| round_to(size, 1) >= units[index].0;
        match pick {
            None if reaches(units.len() - 1) => pick = Some(units.len() - 1),
            Some(index)
                if index > 0
                    && round_to(size / units[index].0, 1) * units[index].0
                        >= units[index - 1].0 =>
            {
                pick = Some(index - 1)
            }
            _ => {}
        }
        match pick {
            Some(index) => {
                let (unit, suffix) = units[index];
                format!("{sign}{}{suffix}", digits(round_to(size / unit, 1), 0, 1))
            }
            None => digits(value, 0, 1),
        }
    }
    /// `maximumFractionDigits: 1`, grouped.
    pub fn number(self, value: f64) -> String {
        group(&digits(value, 0, 1))
    }
    /// Exactly one fraction digit, grouped: the speed column.
    pub fn speed(self, value: f64) -> String {
        group(&digits(value, 1, 1))
    }
    /// `maximumSignificantDigits: 2`: a ratio.
    pub fn ratio(self, value: f64) -> String {
        group(&significant(value, 2))
    }
    /// A rate in percent, `maximumFractionDigits: 1`.
    pub fn percent(self, value: f64) -> String {
        format!("{}%", digits(value, 0, 1))
    }
    /// USD for a total: cents from a dollar up, two significant digits below.
    pub fn money(self, value: f64) -> String {
        if value < 0. {
            return format!("-{}", self.money(-value));
        }
        if value >= 1. || value == 0. {
            format!("${}", group(&digits(value, 2, 2)))
        } else {
            self.usd_fine(value)
        }
    }
    /// USD with two significant digits: a cost per unit.
    pub fn usd_fine(self, value: f64) -> String {
        if value < 0. {
            return format!("-{}", self.usd_fine(-value));
        }
        format!("${}", group(&significant(value, 2)))
    }
    /// USD for an axis tick: no padding a round tick has no use for.
    pub fn usd_axis(self, value: f64) -> String {
        if value < 0. {
            return format!("-{}", self.usd_axis(-value));
        }
        format!("${}", group(&digits(value, 0, 6)))
    }
    /// Plain ungrouped USD rate per million tokens for rate placeholders.
    pub fn rate(self, value: f64) -> String {
        digits(value, 0, 4)
    }

    /// `{month: "short", day: "numeric", year: "numeric"}`.
    pub fn date(self, at: NaiveDateTime) -> String {
        if self.chinese() {
            at.format("%Y年%-m月%-d日").to_string()
        } else {
            at.format("%b %-d, %Y").to_string()
        }
    }
    /// `{month: "numeric", day: "numeric"}`.
    pub fn day(self, at: NaiveDateTime) -> String {
        at.format("%-m/%-d").to_string()
    }
    /// `{month: "short"}`.
    pub fn month(self, at: NaiveDateTime) -> String {
        if self.chinese() {
            at.format("%-m月").to_string()
        } else {
            at.format("%b").to_string()
        }
    }
    /// `{weekday: "short"}`.
    pub fn weekday(self, at: NaiveDateTime) -> String {
        if self.chinese() {
            WEEKDAYS_ZH[at.weekday().num_days_from_sunday() as usize].to_owned()
        } else {
            at.format("%a").to_string()
        }
    }
    /// `{hour: "2-digit", minute: "2-digit", hourCycle: "h23"}`.
    pub fn clock(self, at: NaiveDateTime) -> String {
        at.format("%H:%M").to_string()
    }
}
