//! Subscription usage, ported from rateLimits.ts and src-tauri/rate_limits.rs.
//! Blocking probes belong on a worker. Credentials are read only, never rotated.
pub mod antigravity;
pub mod attribution;
pub(crate) mod claude;
pub use claude::{
    clear_token_windows as clear_claude_token_windows, query as claude_query,
    query_token_windows as query_claude_token_windows,
    record_stream_windows as record_claude_token_windows,
    restore_token_windows as restore_claude_token_windows, token_windows as claude_token_windows,
    ClaudeAuth,
};
mod devin;
pub mod forecast;
mod opencode;
mod pi;
pub mod quota_estimate;
pub mod statistics;
pub mod subagents;

use crate::{catalog, provider::Kind};
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Window {
    pub used_percent: f64,
    pub minutes: u64,
    pub resets_at: Option<i64>,
}
impl Window {
    pub fn label(&self) -> String {
        match self.minutes {
            300 => "5h".into(),
            1_440 => "1d".into(),
            10_080 => "wk".into(),
            43_200 => "mo".into(),
            n if n % 60 == 0 => format!("{}h", n / 60),
            n => format!("{n}m"),
        }
    }
    pub fn countdown(&self, now: i64) -> String {
        self.resets_at
            .map(|at| duration(at.saturating_sub(now)))
            .unwrap_or_else(|| self.label())
    }
    pub fn reset_label(&self, now: i64) -> String {
        match self.resets_at {
            Some(at) if at <= now => "Resets now".into(),
            Some(at) => format!("Resets in {}", duration(at - now)),
            None => format!("{} window", self.label()),
        }
    }
}

/// One quota bucket inside a named model family or scoped window group.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WindowGroupItem {
    pub id: String,
    #[serde(default)]
    pub label: Option<String>,
    pub window: Window,
}

/// Optional per-model-family or scoped quota groups behind the summary windows.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WindowGroup {
    pub name: String,
    pub windows: Vec<WindowGroupItem>,
}

/// Stable logical identity for a persisted quota window sample series.
#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct QuotaSampleKey {
    pub provider: String,
    pub account_id: String,
    pub billing: String,
    pub window_id: String,
}

impl QuotaSampleKey {
    pub fn summary(provider: &str, account_id: &str, billing: &str, minutes: u64) -> Self {
        Self {
            provider: provider.to_owned(),
            account_id: account_id.to_owned(),
            billing: billing.to_owned(),
            window_id: summary_window_id(minutes),
        }
    }

    pub fn grouped(
        provider: &str,
        account_id: &str,
        billing: &str,
        scope: &str,
        item_id: &str,
        minutes: u64,
    ) -> Self {
        Self {
            provider: provider.to_owned(),
            account_id: account_id.to_owned(),
            billing: billing.to_owned(),
            window_id: group_window_id(scope, item_id, minutes),
        }
    }
}

/// One persisted observation for a quota window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QuotaSample {
    pub recorded_at: i64,
    pub used_percent: f64,
    pub resets_at: Option<i64>,
}

/// Full record written to the `quota_samples` SQLite table.
#[derive(Clone, Debug, PartialEq)]
pub struct QuotaSampleRecord {
    pub key: QuotaSampleKey,
    pub scope: String,
    pub label: String,
    pub minutes: u64,
    pub resets_at: Option<i64>,
    pub used_percent: f64,
    pub recorded_at: i64,
}

/// Canonical `window_id` for a top-level summary window.
pub fn summary_window_id(minutes: u64) -> String {
    format!("window:{minutes}m")
}

/// Canonical `window_id` for a grouped model-family or scoped quota window.
pub fn group_window_id(scope: &str, item_id: &str, minutes: u64) -> String {
    let trimmed_scope = scope.trim();
    let trimmed_id = item_id.trim();
    let id = if trimmed_id.is_empty() {
        format!("{minutes}m")
    } else {
        trimmed_id.to_owned()
    };
    format!("group:{trimmed_scope}:{id}")
}

/// Expand a quota snapshot into persistable sample records for both summary
/// windows and preserved model/scoped groups.
pub fn snapshot_samples(
    provider: &str,
    account_id: &str,
    billing: &str,
    snapshot: &Snapshot,
) -> Vec<QuotaSampleRecord> {
    let recorded_at = if snapshot.updated_at > 0 {
        snapshot.updated_at
    } else {
        now_ms()
    };
    let mut records = Vec::with_capacity(
        snapshot.windows.len()
            + snapshot
                .groups
                .iter()
                .map(|g| g.windows.len())
                .sum::<usize>(),
    );
    for w in &snapshot.windows {
        if w.minutes == 0 || !w.used_percent.is_finite() {
            continue;
        }
        records.push(QuotaSampleRecord {
            key: QuotaSampleKey::summary(provider, account_id, billing, w.minutes),
            scope: String::new(),
            label: String::new(),
            minutes: w.minutes,
            resets_at: w.resets_at,
            used_percent: w.used_percent.clamp(0.0, 100.0),
            recorded_at,
        });
    }
    for group in &snapshot.groups {
        let scope = group.name.trim();
        for item in &group.windows {
            if item.window.minutes == 0 || !item.window.used_percent.is_finite() {
                continue;
            }
            records.push(QuotaSampleRecord {
                key: QuotaSampleKey::grouped(
                    provider,
                    account_id,
                    billing,
                    scope,
                    &item.id,
                    item.window.minutes,
                ),
                scope: scope.to_owned(),
                label: item.label.clone().unwrap_or_default(),
                minutes: item.window.minutes,
                resets_at: item.window.resets_at,
                used_percent: item.window.used_percent.clamp(0.0, 100.0),
                recorded_at,
            });
        }
    }
    records
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Snapshot {
    pub windows: Vec<Window>,
    /// Per-model-family or scoped windows (e.g. Antigravity families, Claude scoped weekly caps).
    #[serde(default)]
    pub groups: Vec<WindowGroup>,
    pub updated_at: i64,
    #[serde(default)]
    pub reset_credits: Option<ResetCredits>,
    #[serde(default)]
    pub extra_usage_balance: Option<f64>,
    #[serde(default)]
    pub identity: Option<crate::accounts::Identity>,
    /// The default Claude account signs in some way other than claude.ai:
    /// the usage endpoint has nothing, and the account shows this instead.
    #[serde(default)]
    pub claude_auth: Option<ClaudeAuth>,
}
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct ResetCredits {
    pub available_count: u64,
    pub credits: Vec<ResetCredit>,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ResetCredit {
    pub id: String,
    pub status: String,
    pub reset_type: String,
    pub granted_at: Option<i64>,
    pub expires_at: Option<i64>,
    pub title: Option<String>,
    pub description: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Limit {
    pub resets_at: Option<i64>,
    pub resume_at_reset: bool,
}
/// Consent for one retry, tied to the prompt and execution context at arming.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ResumeGrant {
    pub id: String,
    pub provider: String,
    pub account: String,
    pub model: Option<String>,
    pub cwd: String,
    pub reset: Option<i64>,
    pub prompt: Option<(Option<u64>, String)>,
}
impl ResumeGrant {
    pub fn prompt_key(rows: &[crate::transcript::Row]) -> Option<(Option<u64>, String)> {
        rows.iter()
            .rev()
            .find(|r| r.is_prompt())
            .map(|r| (r.sent_at, crate::mono::files::content_hash(&r.text)))
    }
}
impl Limit {
    /// Manual continuation becomes available when the reported reset passes.
    pub fn waiting(&self, now: i64) -> bool {
        self.resets_at.is_some_and(|at| at > now)
    }
    pub fn from_error(message: &str) -> Option<Self> {
        // Claude's synthetic assistant errors use this code before the result
        // frame arrives. Ordinary transient HTTP 429s must remain retryable.
        if message.trim().eq_ignore_ascii_case("rate_limit") {
            return Some(Self::default());
        }
        static PATTERN: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        let pattern=PATTERN.get_or_init(||regex::Regex::new(r"(?i)(?:usage|spending|monthly|weekly|daily)[ _]limit[ _](?:reached|exceeded)|(?:quota|credits?) (?:exceeded|exhausted|depleted|reached)|insufficient[_ ](?:quota|credits)|hit your (?:(?:usage|session) )?limit|credit balance is too low|reached (?:its|your) usage limit").unwrap());
        pattern.is_match(message).then(|| Self {
            resets_at: parse_resets_in(message, now_ms()),
            resume_at_reset: false,
        })
    }
    /// Extra-usage refusals fall back to the subscription and do not stop a turn.
    pub fn from_claude_info(info: &Value) -> Option<Self> {
        (info["status"] == "rejected"
            && info["isUsingOverage"] != true
            && info["rateLimitType"] != "overage")
            .then(|| Self {
                resets_at: timestamp(&info["resetsAt"]),
                resume_at_reset: false,
            })
    }
    pub fn resume_due(&self, now: i64, busy: bool) -> bool {
        !busy
            && self.resume_at_reset
            && self
                .resets_at
                .is_some_and(|at| now >= at.saturating_add(30_000))
    }
}
/// Where agy's quota error starts in a reply, and the limit it reports. agy
/// ends the turn normally and writes the error itself, as a last line `⚠ …`.
/// Prose about quotas, however short, is not that line.
pub fn antigravity_quota_notice(text: &str) -> Option<(usize, Limit)> {
    let trimmed = text.trim_end();
    let start = trimmed.rfind('\n').map_or(0, |at| at + 1);
    let error = trimmed[start..].strip_prefix("⚠ ")?;
    static EXHAUSTED: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let limit = Limit::from_error(error).or_else(|| {
        EXHAUSTED
            .get_or_init(|| regex::Regex::new(r"(?i)resource_?exhausted").unwrap())
            .is_match(error)
            .then(Limit::default)
    })?;
    Some((start, limit))
}
/// Parses relative reset countdowns such as `Resets in 4h36m24s` or
/// `Resets in 33m41s` into an epoch-millisecond timestamp relative to `now_ms`.
pub fn parse_resets_in(message: &str, now_ms: i64) -> Option<i64> {
    static RESETS_IN: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static COMPONENT: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let resets_in = RESETS_IN
        .get_or_init(|| regex::Regex::new(r"(?i)\bresets\s+in\s+((?:\d+\s*[dhms]\s*)+)").unwrap());
    let component = COMPONENT.get_or_init(|| regex::Regex::new(r"(?i)(\d+)\s*([dhms])").unwrap());
    let span = resets_in.captures(message)?.get(1)?.as_str();
    let mut total_secs: i64 = 0;
    for cap in component.captures_iter(span) {
        let value: i64 = cap.get(1)?.as_str().parse().ok()?;
        let unit = cap.get(2)?.as_str().to_ascii_lowercase();
        let mult = match unit.as_str() {
            "d" => 86_400,
            "h" => 3_600,
            "m" => 60,
            "s" => 1,
            _ => continue,
        };
        total_secs = total_secs.checked_add(value.checked_mul(mult)?)?;
    }
    (total_secs > 0)
        .then(|| total_secs.checked_mul(1_000))
        .flatten()
        .and_then(|ms| now_ms.checked_add(ms))
}
#[derive(Clone, Debug)]
pub struct FetchError {
    pub message: String,
    pub unavailable: bool,
}
impl FetchError {
    fn unavailable(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            unavailable: true,
        }
    }
    fn failed(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            unavailable: false,
        }
    }
}

impl FetchError {
    /// Whether this says the sign-in itself no longer works. A failed or slow
    /// request does not, and neither does an account without a usage plan.
    pub fn signed_out(&self) -> bool {
        // The second form is what the probes in this module report.
        is_auth_failure(&self.message) || self.message.starts_with("Sign in with ")
    }
}

/// Returns `true` when an error message indicates the user is signed out or
/// their credentials / refresh token have expired and require signing in again.
pub fn is_auth_failure(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    [
        "not signed in",
        "not authenticated",
        "authentication required",
        "please log in",
        "please login",
        "no longer signed in",
        "refresh_token_reused",
        "refresh token was already used",
        "access token could not be refreshed",
        "sign in again",
    ]
    .iter()
    .any(|phrase| lower.contains(phrase))
}

fn classify_codex_error(message: String) -> FetchError {
    let lower = message.to_ascii_lowercase();
    if is_auth_failure(&message) || lower.contains("not installed") {
        FetchError::unavailable("Sign in with codex login, then refresh usage.")
    } else {
        FetchError::failed(message)
    }
}

pub fn fetch(kind: Kind) -> Result<Snapshot, FetchError> {
    fetch_for(kind, &Default::default(), None)
}
pub fn fetch_for(
    kind: Kind,
    profile: &crate::accounts::Profile,
    model: Option<&str>,
) -> Result<Snapshot, FetchError> {
    if kind == Kind::Devin {
        return fetch_devin();
    }
    if kind == Kind::OpenCode {
        return fetch_opencode();
    }
    if kind == Kind::Pi {
        return fetch_pi(model);
    }
    if kind == Kind::Antigravity {
        return antigravity::fetch();
    }
    if !kind.subscription_usage() {
        return Err(FetchError::unavailable(format!(
            "No subscription usage is available for {}.",
            kind.label()
        )));
    }
    if kind == Kind::Claude {
        return claude::fetch_for(profile);
    }
    let value = catalog::codex_request(profile, "account/rateLimits/read", serde_json::json!({}))
        .map_err(classify_codex_error)?;
    let snapshot = parse_codex(&value);
    if snapshot.windows.is_empty() && snapshot.reset_credits.is_none() {
        return Err(FetchError::unavailable(
            "No Codex subscription usage available for this account.",
        ));
    }
    Ok(snapshot)
}

fn fetch_devin() -> Result<Snapshot, FetchError> {
    let version =
        crate::accounts::login::cli_output(Kind::Devin, &["--version"], &Default::default())
            .map_err(FetchError::unavailable)?;
    let version = regex::Regex::new(r"\d+(?:\.\d+)+")
        .unwrap()
        .find(&version)
        .ok_or_else(|| FetchError::failed("Devin CLI version unknown"))?
        .as_str();
    let result =
        devin::fetch_sync(env!("CARGO_PKG_VERSION"), version).map_err(FetchError::failed)?;
    let Some(usage) = result.usage else {
        let message = result
            .error
            .unwrap_or_else(|| "Devin usage unavailable".into());
        return Err(if result.status == "unavailable" {
            FetchError::unavailable(message)
        } else {
            FetchError::failed(message)
        });
    };
    let mut windows = Vec::new();
    for (remaining, resets_at, minutes) in [
        (usage.daily_remaining_percent, usage.daily_resets_at, 1440),
        (
            usage.weekly_remaining_percent,
            usage.weekly_resets_at,
            10080,
        ),
    ] {
        if let Some(remaining) = remaining.filter(|n| n.is_finite()) {
            windows.push(Window {
                used_percent: (100. - remaining).clamp(0., 100.),
                minutes,
                resets_at,
            });
        }
    }
    Ok(Snapshot {
        windows,
        updated_at: now_ms(),
        extra_usage_balance: usage
            .extra_usage_balance_micros
            .map(|n| n as f64 / 1_000_000.),
        identity: Some(crate::accounts::Identity {
            name: usage.name,
            email: usage.email,
            plan: usage.plan,
            organization: None,
        }),
        ..Default::default()
    })
}
fn fetch_opencode() -> Result<Snapshot, FetchError> {
    let result = opencode::fetch().map_err(FetchError::failed)?;
    if result.status != "ok" {
        let message = result
            .error
            .unwrap_or_else(|| "OpenCode Go usage unavailable".into());
        return Err(if result.status == "unavailable" {
            FetchError::unavailable(message)
        } else {
            FetchError::failed(message)
        });
    }
    let value: Value = serde_json::from_str(result.body.as_deref().unwrap_or(""))
        .map_err(|_| FetchError::failed("OpenCode Go response was not JSON"))?;
    let snapshot = parse_opencode(&value);
    if snapshot.windows.is_empty() {
        return Err(FetchError::failed(
            "OpenCode Go usage response was unexpected",
        ));
    }
    Ok(snapshot)
}
fn parse_opencode(value: &Value) -> Snapshot {
    let value = value.get("usage").unwrap_or(value);
    Snapshot {
        windows: [("rolling", 300), ("weekly", 10080), ("monthly", 43200)]
            .into_iter()
            .filter_map(|(key, minutes)| {
                let raw = &value[key];
                if !matches!(raw["status"].as_str(), Some("ok" | "rate-limited")) {
                    return None;
                }
                window(raw, minutes, &["percent", "usedPercent"])
            })
            .collect(),
        updated_at: now_ms(),
        ..Default::default()
    }
}
fn fetch_pi(model: Option<&str>) -> Result<Snapshot, FetchError> {
    let model = model.unwrap_or("").trim_start_matches("pi:");
    let billing = if model.starts_with("anthropic/") {
        pi::PiUsageProvider::Anthropic
    } else if model.starts_with("openai-codex/") {
        pi::PiUsageProvider::OpenaiCodex
    } else {
        return Err(FetchError::unavailable(
            "Subscription usage is unavailable for this Pi model",
        ));
    };
    match pi::fetch_pi_usage(billing) {
        pi::PiUsageResult::Ok { windows } => Ok(Snapshot {
            windows: [windows.session, windows.weekly]
                .into_iter()
                .flatten()
                .map(|w| Window {
                    used_percent: w.used_percent,
                    minutes: w.window_minutes,
                    resets_at: w.resets_at.map(|n| n as i64),
                })
                .collect(),
            updated_at: now_ms(),
            ..Default::default()
        }),
        pi::PiUsageResult::Unavailable { message } => Err(FetchError::unavailable(message)),
        pi::PiUsageResult::Error { message } => Err(FetchError::failed(message)),
    }
}
pub fn consume_reset(
    profile: &crate::accounts::Profile,
    credit: Option<&str>,
) -> Result<String, String> {
    let mut params = serde_json::json!({"idempotencyKey": crate::accounts::request_id()});
    if let Some(credit) = credit {
        params["creditId"] = credit.into();
    }
    let result = catalog::codex_request(profile, "account/rateLimitResetCredit/consume", params)?;
    match result["outcome"].as_str() {
        Some(outcome @ ("reset" | "nothingToReset" | "noCredit" | "alreadyRedeemed")) => {
            Ok(outcome.into())
        }
        _ => Err("Codex returned an unknown reset result".into()),
    }
}
impl Snapshot {
    pub fn headroom(&self, now: i64) -> Option<f64> {
        self.windows
            .iter()
            .map(|w| {
                if w.resets_at.is_some_and(|at| at <= now) {
                    100.
                } else {
                    100. - w.used_percent.clamp(0., 100.)
                }
            })
            .reduce(f64::min)
    }
    pub fn exhausted_reset(&self) -> Option<i64> {
        let exhausted: Vec<_> = self
            .windows
            .iter()
            .filter(|w| w.used_percent >= 100.)
            .collect();
        if exhausted.is_empty() || exhausted.iter().any(|w| w.resets_at.is_none()) {
            None
        } else {
            exhausted.iter().filter_map(|w| w.resets_at).max()
        }
    }
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}
pub fn duration(ms: i64) -> String {
    if ms <= 0 {
        return "now".into();
    }
    let minutes = ms / 60_000;
    let hours = minutes / 60;
    if hours >= 24 {
        let days = hours / 24;
        let rest = hours % 24;
        if rest > 0 {
            format!("{days}d {rest}h")
        } else {
            format!("{days}d")
        }
    } else if hours > 0 {
        let rest = minutes % 60;
        if rest > 0 {
            format!("{hours}h {rest}m")
        } else {
            format!("{hours}h")
        }
    } else {
        format!("{minutes}m")
    }
}
fn number(value: &Value, keys: &[&str]) -> Option<f64> {
    keys.iter()
        .find_map(|key| value[*key].as_f64().filter(|v| v.is_finite()))
}
fn timestamp(value: &Value) -> Option<i64> {
    let numeric = value
        .as_f64()
        .or_else(|| value.as_str()?.parse::<f64>().ok());
    if let Some(n) = numeric.filter(|n| n.is_finite() && *n > 0.) {
        return Some(if n > 10_000_000_000. { n } else { n * 1000. } as i64);
    }
    chrono::DateTime::parse_from_rfc3339(value.as_str()?)
        .ok()
        .map(|d| d.timestamp_millis())
}
fn window(value: &Value, minutes: u64, percent_keys: &[&str]) -> Option<Window> {
    Some(Window {
        used_percent: number(value, percent_keys)?.clamp(0., 100.),
        minutes,
        resets_at: timestamp(&value["resetsAt"]).or_else(|| timestamp(&value["resets_at"])),
    })
}
fn parse_codex(value: &Value) -> Snapshot {
    let wrapper = value.get("rateLimits").unwrap_or(value);
    let mut windows: Vec<Window> = Vec::new();
    // An explicitly identified window always wins over a positional fallback.
    for fallback_pass in [false, true] {
        for (key, fallback) in [("primary", 300), ("secondary", 10_080)] {
            let raw = &wrapper[key];
            let classified =
                number(raw, &["windowDurationMins", "window_duration_mins"]).and_then(|n| {
                    [300_u64, 10_080, 43_200]
                        .into_iter()
                        .find(|m| (n - *m as f64).abs() <= 1.)
                });
            if classified.is_none() != fallback_pass {
                continue;
            }
            let minutes = classified.unwrap_or(fallback);
            if !windows.iter().any(|w| w.minutes == minutes) {
                if let Some(w) = window(
                    raw,
                    minutes,
                    &["usedPercent", "used_percent", "used_percentage"],
                ) {
                    windows.push(w);
                }
            }
        }
    }
    windows.sort_by_key(|w| w.minutes);
    Snapshot {
        windows,
        updated_at: now_ms(),
        reset_credits: parse_reset_credits(value),
        ..Default::default()
    }
}
fn parse_claude(value: &Value) -> Result<Snapshot, FetchError> {
    if !value.is_object() {
        return Err(FetchError::failed("Claude usage response was unexpected."));
    }
    let windows = [("five_hour", 300), ("seven_day", 10_080)]
        .into_iter()
        .filter_map(|(key, minutes)| {
            window(
                &value[key],
                minutes,
                &["utilization", "used_percentage", "usedPercent"],
            )
        })
        .collect::<Vec<_>>();
    let scoped = value
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, raw)| {
            let suffix = key.strip_prefix("seven_day_")?;
            if suffix.is_empty() || !raw.is_object() {
                return None;
            }
            let w = window(
                raw,
                10_080,
                &["utilization", "used_percentage", "usedPercent"],
            )?;
            let pretty = suffix
                .split('_')
                .filter(|part| !part.is_empty())
                .map(|part| {
                    let mut chars = part.chars();
                    match chars.next() {
                        Some(first) => first.to_uppercase().to_string() + chars.as_str(),
                        None => String::new(),
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
            Some(WindowGroupItem {
                id: key.clone(),
                label: Some(pretty),
                window: w,
            })
        })
        .collect::<Vec<_>>();
    let groups = if scoped.is_empty() {
        Vec::new()
    } else {
        vec![WindowGroup {
            name: "Model weekly limits".into(),
            windows: scoped,
        }]
    };
    if windows.is_empty() && groups.is_empty() {
        return Err(FetchError::unavailable(
            "No Claude subscription usage available for this account.",
        ));
    }
    Ok(Snapshot {
        windows,
        groups,
        updated_at: now_ms(),
        ..Default::default()
    })
}

fn parse_reset_credits(value: &Value) -> Option<ResetCredits> {
    let raw = value
        .get("rateLimitResetCredits")
        .or_else(|| value.get("rate_limit_reset_credits"))?;
    let count = number(raw, &["availableCount", "available_count"])?;
    let credits = raw["credits"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let id = row["id"].as_str().filter(|s| !s.trim().is_empty())?;
            Some(ResetCredit {
                id: id.into(),
                status: row["status"]
                    .as_str()
                    .filter(|s| matches!(*s, "available" | "redeeming" | "redeemed"))
                    .unwrap_or("unknown")
                    .into(),
                reset_type: if row["resetType"] == "codexRateLimits" {
                    "codexRateLimits"
                } else {
                    "unknown"
                }
                .into(),
                granted_at: timestamp(
                    row.get("grantedAt")
                        .or_else(|| row.get("granted_at"))
                        .unwrap_or(&Value::Null),
                ),
                expires_at: timestamp(
                    row.get("expiresAt")
                        .or_else(|| row.get("expires_at"))
                        .unwrap_or(&Value::Null),
                ),
                title: row["title"].as_str().map(str::to_owned),
                description: row["description"].as_str().map(str::to_owned),
            })
        })
        .collect();
    Some(ResetCredits {
        available_count: count.max(0.).floor() as u64,
        credits,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn explicit_codex_windows_win_before_positional_fallbacks() {
        let snapshot = parse_codex(
            &json!({"primary":{"usedPercent":99},"secondary":{"usedPercent":12,"windowDurationMins":300}}),
        );
        assert_eq!(snapshot.windows.len(), 1);
        assert_eq!(snapshot.windows[0].used_percent, 12.);
        let snapshot = parse_codex(
            &json!({"primary":{"usedPercent":44,"windowDurationMins":10080},"secondary":{"usedPercent":88}}),
        );
        assert_eq!(snapshot.windows.len(), 1);
        assert_eq!(snapshot.windows[0].used_percent, 44.);
    }
    #[test]
    fn reset_credit_details_keep_aliases_and_unknown_statuses() {
        let credits = parse_reset_credits(&json!({"rate_limit_reset_credits":{"available_count":2.9,"credits":[
            {"id":"a","status":"available","resetType":"codexRateLimits","expires_at":1800000000},
            {"id":"b","status":"future-status","resetType":"future-type","grantedAt":"2026-10-18T12:30:00Z"},
            {"id":""}
        ]}})).unwrap();
        assert_eq!(credits.available_count, 2);
        assert_eq!(credits.credits.len(), 2);
        assert_eq!(credits.credits[0].expires_at, Some(1_800_000_000_000));
        assert_eq!(credits.credits[1].status, "unknown");
        assert_eq!(credits.credits[1].reset_type, "unknown");
        assert!(parse_reset_credits(&json!({"rateLimitResetCredits":{"credits":[]}})).is_none());
    }
    #[test]
    fn exhausted_accounts_wait_for_all_windows_and_resume_only_when_armed() {
        let mut snapshot = Snapshot {
            windows: vec![
                Window {
                    used_percent: 100.,
                    minutes: 300,
                    resets_at: Some(100_000),
                },
                Window {
                    used_percent: 100.,
                    minutes: 10080,
                    resets_at: Some(200_000),
                },
            ],
            ..Default::default()
        };
        assert_eq!(snapshot.headroom(99_000), Some(0.));
        assert_eq!(snapshot.headroom(150_000), Some(0.));
        assert_eq!(snapshot.headroom(200_000), Some(100.));
        assert_eq!(snapshot.exhausted_reset(), Some(200_000));
        snapshot.windows[1].resets_at = None;
        assert_eq!(snapshot.exhausted_reset(), None);
        let mut limit = Limit {
            resets_at: Some(200_000),
            resume_at_reset: false,
        };
        assert!(!limit.resume_due(230_000, false));
        limit.resume_at_reset = true;
        assert!(!limit.resume_due(229_999, false));
        assert!(!limit.resume_due(230_000, true));
        assert!(limit.resume_due(230_000, false));
        assert!(Limit::from_error("usage_limit_reached").is_some());
        assert!(Limit::from_error("insufficient_quota").is_some());
        assert!(Limit::from_error("rate_limit").is_some());
        assert!(Limit::from_error("You've hit your session limit · resets 5:30pm").is_some());
        let agy = Limit::from_error(
            "⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 4h36m24s.",
        )
        .expect("Antigravity quota reached message must match");
        assert!(agy.resets_at.is_some());
        assert_eq!(
            parse_resets_in("Resets in 4h36m24s.", 1_000_000),
            Some(1_000_000 + (4 * 3600 + 36 * 60 + 24) * 1_000)
        );
        assert_eq!(
            parse_resets_in("Resets in 33m41s.", 500_000),
            Some(500_000 + (33 * 60 + 41) * 1_000)
        );
        assert_eq!(parse_resets_in("No reset time here", 500_000), None);
        for (reply, start) in [
            ("\n⚠ Individual quota reached. Resets in 33m41s.\n", 1),
            ("Read 12 files.\n⚠ RESOURCE_EXHAUSTED (code 429)", 15),
        ] {
            assert_eq!(antigravity_quota_notice(reply).unwrap().0, start, "{reply}");
        }
        for reply in [
            "Done. The banner now appears when the provider reports quota exceeded.",
            "⚠ Two tests are still failing.",
            "⚠ Individual quota reached.\nThat is the line agy prints.",
            "agy prints `⚠ Individual quota reached.`",
        ] {
            assert!(antigravity_quota_notice(reply).is_none(), "{reply}");
        }
        assert!(Limit::from_error("429: rate limit exceeded, retry in 3 seconds").is_none());
        assert!(Limit::from_error("Network timeout").is_none());
    }
    #[test]
    fn opencode_go_requires_known_window_statuses() {
        let snapshot = parse_opencode(
            &json!({"usage":{"rolling":{"status":"ok","percent":15,"resetsAt":"1800000000"},"weekly":{"status":"rate-limited","percent":100},"monthly":{"status":"future","percent":20}}}),
        );
        assert_eq!(snapshot.windows.len(), 2);
        assert_eq!(snapshot.windows[0].resets_at, Some(1_800_000_000_000));
        assert_eq!(snapshot.windows[1].minutes, 10080);
    }

    #[test]
    fn codex_classifies_swapped_and_monthly_windows() {
        let snapshot = parse_codex(&json!({"rateLimits": {
            "primary": {"usedPercent": 35, "windowDurationMins": 10080, "resetsAt": 1800000000},
            "secondary": {"used_percent": 105, "window_duration_mins": 300, "resets_at": 1800000000000_i64}
        }}));
        assert_eq!(snapshot.windows.len(), 2);
        assert_eq!(snapshot.windows[0].minutes, 300);
        assert_eq!(snapshot.windows[0].used_percent, 100.);
        assert_eq!(snapshot.windows[1].minutes, 10_080);
        assert_eq!(snapshot.windows[0].resets_at, snapshot.windows[1].resets_at);
        let monthly =
            parse_codex(&json!({"primary": {"usedPercent": 12, "windowDurationMins": 43200}}));
        assert_eq!(monthly.windows[0].label(), "mo");
        assert!(parse_codex(&json!({"primary": {"usedPercent": "bad"}}))
            .windows
            .is_empty());
    }
    #[test]
    fn claude_parses_iso_resets_and_rejects_empty_responses() {
        let snapshot = parse_claude(&json!({
            "five_hour": {"utilization": 23.4, "resets_at": "2026-10-18T12:30:00Z"},
            "seven_day": {"utilization": -2, "resets_at": null}
        }))
        .unwrap();
        assert_eq!(snapshot.windows[0].used_percent, 23.4);
        assert_eq!(snapshot.windows[0].resets_at, Some(1792326600000));
        assert_eq!(snapshot.windows[1].used_percent, 0.);
        assert!(parse_claude(&json!({})).unwrap_err().unavailable);
        assert!(!parse_claude(&json!(null)).unwrap_err().unavailable);

        let scoped = parse_claude(&json!({
            "five_hour": {"utilization": 12.0, "resets_at": "2026-10-18T12:30:00Z"},
            "seven_day": {"utilization": 40.0, "resets_at": "2026-10-25T12:30:00Z"},
            "seven_day_sonnet": {"utilization": 65.0, "resets_at": "2026-10-25T12:30:00Z"}
        }))
        .unwrap();
        assert_eq!(scoped.groups.len(), 1);
        assert_eq!(scoped.groups[0].windows.len(), 1);
        assert_eq!(scoped.groups[0].windows[0].id, "seven_day_sonnet");
        assert_eq!(scoped.groups[0].windows[0].label.as_deref(), Some("Sonnet"));
        assert_eq!(scoped.groups[0].windows[0].window.used_percent, 65.0);
    }
    #[test]
    fn reset_countdowns_match_the_footer() {
        for (ms, expected) in [
            (0, "now"),
            (-1, "now"),
            (47 * 60_000, "47m"),
            (234 * 60_000, "3h 54m"),
            (9060 * 60_000, "6d 7h"),
        ] {
            assert_eq!(duration(ms), expected);
        }
        let w = Window {
            used_percent: 4.,
            minutes: 300,
            resets_at: None,
        };
        assert_eq!(w.countdown(0), "5h");
    }

    #[test]
    fn codex_auth_failures_and_refresh_token_expiry_are_classified_as_unavailable() {
        let auth_messages = [
            "Your access token could not be refreshed because your refresh token was already used. Please log out and sign in again.",
            "refresh_token_reused",
            "Refresh token was already used",
            "Access token could not be refreshed",
            "Session expired, please sign in again",
            "not signed in",
            "not authenticated",
            "authentication required",
            "please log in",
            "please login",
            "no longer signed in",
        ];
        for message in auth_messages {
            assert!(is_auth_failure(message), "expected auth failure: {message}");
            let err = classify_codex_error(message.into());
            assert!(err.unavailable, "expected unavailable: {message}");
            assert!(!err.message.trim_start().starts_with('{'));
            assert_eq!(err.message, "Sign in with codex login, then refresh usage.");
            assert!(err.signed_out());
        }
        // No plan to report is not a broken sign-in.
        assert!(!FetchError::unavailable(
            "No Codex subscription usage available for this account."
        )
        .signed_out());

        assert!(!is_auth_failure("Codex CLI not installed"));
        assert!(classify_codex_error("Codex CLI not installed".into()).unavailable);

        for transient in [
            "Codex usage request timed out or exited",
            "Offline",
            "503 Service Unavailable",
        ] {
            assert!(
                !is_auth_failure(transient),
                "unexpected auth failure: {transient}"
            );
            let err = classify_codex_error(transient.into());
            assert!(!err.unavailable, "unexpected unavailable: {transient}");
            assert!(!err.signed_out(), "unexpected sign-out: {transient}");
            assert_eq!(err.message, transient);
        }
    }
}
