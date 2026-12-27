//! Usage Statistics, ported from src/features/settings/model/usageStatistics.ts.
//! Turns come from [`crate::store::Store::usage_turns`]; everything here is
//! pure so the native page and its tests share one implementation.
//!
//! Model keys are `JSON.stringify([provider, model])`, the exact keys the
//! desktop wrote into `natsu.statistics.modelRates`, so custom rates carry over.
mod cache;
mod format;
mod scale;
#[cfg(test)]
mod tests;

pub use format::Format;
pub use scale::{linear_scale, log_scale, positive_scale, Scale};

use chrono::{Duration, NaiveDate, TimeZone};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap};

/// The sidecar setting (and the desktop `localStorage` key it is imported
/// from) holding custom per-model rates.
pub const MODEL_RATES_KEY: &str = "natsu.statistics.modelRates";

const HOUR: i64 = 60 * 60 * 1000;

/// A turn's token accounting, as saved in a user block's `turnMetrics`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Metrics {
    pub input_tokens: Option<f64>,
    pub output_tokens: Option<f64>,
    pub cache_read_tokens: Option<f64>,
    pub cache_write_tokens: Option<f64>,
    pub cache_hit_percent: Option<f64>,
    pub cost_usd: Option<f64>,
    /// The output whose writing could be timed, and the milliseconds it took.
    pub timed_output_tokens: Option<f64>,
    pub timed_output_ms: Option<f64>,
}
impl Metrics {
    /// Missing or non-numeric fields are absent, as `?? 0` / `!= null` read them.
    pub fn from_json(value: &Value) -> Self {
        let number = |key: &str| value.get(key).and_then(Value::as_f64);
        Self {
            input_tokens: number("inputTokens"),
            output_tokens: number("outputTokens"),
            cache_read_tokens: number("cacheReadTokens"),
            cache_write_tokens: number("cacheWriteTokens"),
            cache_hit_percent: number("cacheHitPercent"),
            cost_usd: number("costUsd"),
            timed_output_tokens: number("timedOutputTokens"),
            timed_output_ms: number("timedOutputMs"),
        }
    }
    /// Output tokens per second while the model wrote.
    fn speed(&self) -> Option<f64> {
        let tokens = self.timed_output_tokens.filter(|tokens| *tokens > 0.)?;
        let ms = self.timed_output_ms.filter(|ms| *ms > 0.)?;
        Some(tokens * 1000. / ms)
    }
}

/// One metered prompt: `session_usage_turns`'s projection of a user block.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UsageTurn {
    pub id: Option<String>,
    /// Unix milliseconds the turn started.
    pub at: i64,
    pub provider: String,
    /// The concrete model that answered, or the picked one when unknown.
    pub model: Option<String>,
    /// The model id picked for the turn. It can be an alias such as
    /// `claude:opus`, whose rates still price the model behind it.
    pub alias: Option<String>,
    pub metrics: Metrics,
    /// The session's project folder.
    pub project: String,
    /// The account it ran on. `None` when the session has since moved to
    /// another provider, so its account says nothing about this turn.
    pub account: Option<String>,
    /// Only what one model used in the turn's subagents. It adds tokens and
    /// cost, but it is not another turn.
    pub subagent: bool,
}
impl UsageTurn {
    /// The store's row as the turn itself, when it was metered, and an entry
    /// for every model its subagents used.
    pub fn with_subagents(value: &Value) -> Vec<Self> {
        let Some(turn) = Self::from_json(value) else {
            return Vec::new();
        };
        let used = value.get("subagents").and_then(Value::as_array);
        let subagents = used.into_iter().flatten().map(|used| {
            let model = used.get("model").and_then(Value::as_str);
            Self {
                model: model.map(str::to_owned),
                // The turn's own model keeps the alias it was picked by.
                alias: if model == turn.model.as_deref() {
                    turn.alias.clone()
                } else {
                    model.and_then(claude_alias)
                },
                metrics: Metrics::from_json(used),
                subagent: true,
                ..turn.clone()
            }
        });
        let metered = value.get("metrics").is_some_and(Value::is_object);
        let mut rows: Vec<Self> = subagents.collect();
        if metered {
            rows.insert(0, turn);
        }
        rows
    }
    /// The store's `json_object` row. `None` without a start time.
    pub fn from_json(value: &Value) -> Option<Self> {
        let at = value.get("at").and_then(Value::as_f64)?;
        let text = |key: &str| value.get(key).and_then(Value::as_str);
        Some(Self {
            project: text("project").unwrap_or_default().to_owned(),
            account: (text("harness") == text("provider")).then(|| {
                text("account")
                    .filter(|id| !id.is_empty())
                    .unwrap_or(crate::accounts::DEFAULT)
                    .to_owned()
            }),
            id: value.get("id").and_then(Value::as_str).map(str::to_owned),
            at: at as i64,
            provider: value
                .get("provider")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            model: value
                .get("model")
                .and_then(Value::as_str)
                .map(str::to_owned),
            alias: text("alias").map(str::to_owned),
            metrics: value
                .get("metrics")
                .map(Metrics::from_json)
                .unwrap_or_default(),
            subagent: false,
        })
    }
}

/// The alias that picks a Claude model, whose saved rates also price the
/// subagents that ran on it.
fn claude_alias(model: &str) -> Option<String> {
    let (family, _) = model.strip_prefix("claude:claude-")?.split_once('-')?;
    Some(format!("claude:{family}"))
}

/// `JSON.stringify([provider, model])`.
pub fn model_key(provider: &str, model: Option<&str>) -> String {
    serde_json::to_string(&(provider, model)).unwrap_or_default()
}

/// Which field of a model's [`Rate`] is being read or updated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RateField {
    Input,
    Output,
    CacheRead,
    CacheWrite,
}
impl RateField {
    pub const ALL: [RateField; 4] = [
        RateField::Input,
        RateField::Output,
        RateField::CacheRead,
        RateField::CacheWrite,
    ];
}

/// A model's USD rates per million tokens, as typed. A blank cache rate
/// follows the input rate at the vendor's cache discount.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rate {
    pub input: String,
    pub output: String,
    pub cache_read: String,
    pub cache_write: String,
}
impl Rate {
    pub fn field(&self, field: RateField) -> &str {
        match field {
            RateField::Input => &self.input,
            RateField::Output => &self.output,
            RateField::CacheRead => &self.cache_read,
            RateField::CacheWrite => &self.cache_write,
        }
    }
    fn field_mut(&mut self, field: RateField) -> &mut String {
        match field {
            RateField::Input => &mut self.input,
            RateField::Output => &mut self.output,
            RateField::CacheRead => &mut self.cache_read,
            RateField::CacheWrite => &mut self.cache_write,
        }
    }
}

fn parse_rate_number(text: &str) -> Option<f64> {
    let text = text.trim();
    (!text.is_empty())
        .then(|| text.parse::<f64>().ok())
        .flatten()
        .filter(|v| v.is_finite() && *v >= 0.)
}

/// The model whose tokens are priced.
#[derive(Clone, Copy)]
struct Priced<'a> {
    provider: &'a str,
    model: &'a str,
    alias: Option<&'a str>,
    subagent: bool,
}

/// A turn's tokens by how they are billed.
struct Billed {
    input: f64,
    output: f64,
    cache_read: f64,
    cache_write: f64,
}

/// Custom rates by model key, in the desktop's saved shape:
/// `{"[\"claude\",\"claude:opus\"]": {"input": "15", "output": "75"}}`,
/// with optional `cacheRead` / `cacheWrite` USD per million token overrides.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rates(pub BTreeMap<String, Rate>);
impl Rates {
    /// Unreadable text is no rates, like `loadRates`.
    pub fn parse(raw: &str) -> Self {
        let Ok(Value::Object(entries)) = serde_json::from_str::<Value>(raw) else {
            return Self::default();
        };
        let text = |entry: &Value, field: &str| {
            entry
                .get(field)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        Self(
            entries
                .iter()
                .filter(|(_, entry)| entry.is_object())
                .map(|(key, entry)| {
                    (
                        key.clone(),
                        Rate {
                            input: text(entry, "input"),
                            output: text(entry, "output"),
                            cache_read: text(entry, "cacheRead"),
                            cache_write: text(entry, "cacheWrite"),
                        },
                    )
                })
                .collect(),
        )
    }
    pub fn to_json(&self) -> String {
        let map: Map<String, Value> = self
            .0
            .iter()
            .map(|(key, rate)| {
                let mut obj = Map::new();
                obj.insert("input".into(), Value::String(rate.input.clone()));
                obj.insert("output".into(), Value::String(rate.output.clone()));
                if !rate.cache_read.is_empty() {
                    obj.insert("cacheRead".into(), Value::String(rate.cache_read.clone()));
                }
                if !rate.cache_write.is_empty() {
                    obj.insert("cacheWrite".into(), Value::String(rate.cache_write.clone()));
                }
                (key.clone(), Value::Object(obj))
            })
            .collect();
        Value::Object(map).to_string()
    }
    pub fn get(&self, key: &str) -> Option<&Rate> {
        self.0.get(key)
    }
    /// `updateRate`: set one field, keeping the others.
    pub fn set(&mut self, key: &str, field: RateField, value: String) {
        *self.0.entry(key.to_owned()).or_default().field_mut(field) = value;
    }
    /// What prices `field` while the model has no rate of its own: the one
    /// typed for the alias it was picked by, or for cached tokens the input
    /// rate at the vendor's discount.
    pub fn inherited(
        &self,
        provider: &str,
        model: &str,
        alias: Option<&str>,
        field: RateField,
    ) -> Option<f64> {
        let model = Priced {
            provider,
            model,
            alias,
            subagent: false,
        };
        self.fallback(model, field)
    }
    /// The USD rate that prices `field`: the one typed for the model, or else
    /// what a blank one stands for.
    fn rate(&self, of: Priced, field: RateField) -> Option<f64> {
        match self.typed(of.provider, of.model, field) {
            Some(text) => parse_rate_number(text).or_else(|| self.discounted(of, field)),
            None => self.fallback(of, field),
        }
    }
    fn fallback(&self, of: Priced, field: RateField) -> Option<f64> {
        of.alias
            .filter(|alias| *alias != of.model)
            .and_then(|alias| self.typed(of.provider, alias, field))
            .and_then(parse_rate_number)
            .or_else(|| self.discounted(of, field))
    }
    fn typed(&self, provider: &str, model: &str, field: RateField) -> Option<&str> {
        self.get(&model_key(provider, Some(model)))
            .map(|rate| rate.field(field))
            .filter(|text| !text.trim().is_empty())
    }
    fn discounted(&self, of: Priced, field: RateField) -> Option<f64> {
        let cache = cache::multipliers(of.provider, of.model, of.subagent);
        let multiplier = match field {
            RateField::Input | RateField::Output => return None,
            RateField::CacheRead => cache.read,
            RateField::CacheWrite => cache.write,
        };
        Some(self.rate(of, RateField::Input)? * multiplier)
    }
    /// A turn's cost in USD at the list price, with cached tokens priced as
    /// input, and at the actual one. `None` without an input and output rate.
    fn estimate(&self, of: Priced, tokens: &Billed) -> Option<(f64, f64)> {
        let rate = |field| self.rate(of, field);
        let input = rate(RateField::Input)?;
        let output = tokens.output * rate(RateField::Output)?;
        let list = (tokens.input + tokens.cache_read + tokens.cache_write) * input + output;
        let actual = tokens.input * input
            + tokens.cache_read * rate(RateField::CacheRead)?
            + tokens.cache_write * rate(RateField::CacheWrite)?
            + output;
        Some((list / 1e6, actual / 1e6))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Range {
    #[default]
    Day,
    Week,
    Month,
    Year,
}
impl Range {
    pub const ALL: [Range; 4] = [Range::Day, Range::Week, Range::Month, Range::Year];
    pub fn id(self) -> &'static str {
        match self {
            Range::Day => "24h",
            Range::Week => "7d",
            Range::Month => "30d",
            Range::Year => "365d",
        }
    }
    pub fn buckets(self) -> usize {
        match self {
            Range::Day => 24,
            Range::Week => 7,
            Range::Month => 30,
            Range::Year => 365,
        }
    }
    pub fn hourly(self) -> bool {
        self == Range::Day
    }
}

fn local_date<Tz: TimeZone>(tz: &Tz, ms: i64) -> NaiveDate {
    tz.timestamp_millis_opt(ms)
        .earliest()
        .map(|time| time.date_naive())
        .unwrap_or_default()
}

/// Local midnight, or the first local time after it when a clock change
/// skips midnight (as `setHours(0, 0, 0, 0)` does).
fn midnight<Tz: TimeZone>(tz: &Tz, date: NaiveDate) -> i64 {
    (0..24)
        .find_map(|hour| {
            tz.from_local_datetime(&date.and_hms_opt(hour, 0, 0)?)
                .earliest()
        })
        .map(|time| time.timestamp_millis())
        .unwrap_or_default()
}

/// `rangeStart`: 24 hours back, or local midnight `buckets - 1` days back.
pub fn range_start<Tz: TimeZone>(tz: &Tz, end: i64, range: Range) -> i64 {
    if range.hourly() {
        return end - 24 * HOUR;
    }
    let days = range.buckets() as i64 - 1;
    midnight(tz, local_date(tz, end) - Duration::days(days))
}

/// `activityBuckets`: each bucket's start.
pub fn activity_buckets<Tz: TimeZone>(tz: &Tz, start: i64, range: Range) -> Vec<i64> {
    let first = local_date(tz, start);
    (0..range.buckets())
        .map(|index| {
            if range.hourly() {
                start + index as i64 * HOUR
            } else {
                midnight(tz, first + Duration::days(index as i64))
            }
        })
        .collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Totals {
    pub input: f64,
    pub output: f64,
    pub reads: f64,
    /// Input of turns that report their cache, the cache rate's denominator.
    pub eligible: f64,
    pub reported: f64,
    /// Undiscounted estimated cost (all input tokens priced at the input rate).
    pub estimated: f64,
    /// Cache-adjusted estimated cost (cache reads and writes priced at their rates).
    pub actual_estimated: f64,
    /// Net cache savings (`estimated - actual_estimated`) across priced turns.
    pub savings: f64,
    pub turns: u64,
    pub priced: u64,
    /// Estimates for turns or subagents that report cache reads or writes.
    pub cache_priced: u64,
    /// Output that has a cost, the denominator for cost per unit of output.
    pub priced_output: f64,
    /// Tokens the turns' subagents used, already part of `input` and `output`.
    pub subagents: f64,
    /// Any of the tokens have a cost, those of subagents included.
    pub costed: bool,
}
impl Totals {
    pub fn tokens(&self) -> f64 {
        self.input + self.output
    }
    /// Undiscounted cost (reported + undiscounted estimates).
    pub fn cost(&self) -> Option<f64> {
        self.costed.then_some(self.reported + self.estimated)
    }
    /// Cache-adjusted actual cost (reported + cache-discounted estimates).
    pub fn actual_cost(&self) -> Option<f64> {
        self.costed.then_some(self.reported + self.actual_estimated)
    }
    /// Either actual or undiscounted cost depending on `actual`.
    pub fn cost_for(&self, actual: bool) -> Option<f64> {
        if actual {
            self.actual_cost()
        } else {
            self.cost()
        }
    }
    /// Either actual or undiscounted estimated cost depending on `actual`.
    pub fn estimated_for(&self, actual: bool) -> f64 {
        if actual {
            self.actual_estimated
        } else {
            self.estimated
        }
    }
    /// Cache hit rate in percent.
    pub fn cache_rate(&self) -> Option<f64> {
        (self.eligible > 0.).then_some(100. * self.reads / self.eligible)
    }
    /// Net USD saved by prompt caching across cache-reporting estimated turns.
    pub fn cache_savings(&self) -> Option<f64> {
        (self.cache_priced > 0).then_some(self.savings)
    }
    pub(super) fn add(&mut self, turn: &Counted) {
        self.input += turn.input;
        self.output += turn.output;
        if turn.subagent {
            self.subagents += turn.input + turn.output;
        } else {
            self.turns += 1;
        }
        if turn.cache_reported {
            self.eligible += turn.input;
            self.reads += turn.reads;
        }
        if let Some(cost) = turn.cost {
            self.costed = true;
            self.priced += u64::from(!turn.subagent);
            self.priced_output += turn.output;
            if turn.reported {
                self.reported += cost;
            } else {
                let actual = turn.actual_cost.unwrap_or(cost);
                self.estimated += cost;
                self.actual_estimated += actual;
                if turn.cache_reported || turn.writes > 0. {
                    self.cache_priced += 1;
                    self.savings += cost - actual;
                }
            }
        }
    }
}

pub(super) struct Counted {
    input: f64,
    output: f64,
    reads: f64,
    writes: f64,
    cache_reported: bool,
    cost: Option<f64>,
    actual_cost: Option<f64>,
    reported: bool,
    subagent: bool,
}

/// A turn's tokens with cached input counted alike for every provider: only
/// Codex already includes it. `rates` price a turn that reports no cost.
pub(super) fn count(row: &UsageTurn, rates: Option<&Rates>) -> Counted {
    let m = &row.metrics;
    let raw_input = m.input_tokens.unwrap_or(0.);
    let reads = m.cache_read_tokens.unwrap_or(0.);
    let writes = m.cache_write_tokens.unwrap_or(0.);
    let (fresh_input, effective_reads, input) = if row.provider == "codex" {
        // Codex's `inputTokens` already includes `cacheReadTokens`.
        let effective_reads = reads.min(raw_input).max(0.);
        let fresh = (raw_input - effective_reads).max(0.);
        (fresh, effective_reads, raw_input + writes)
    } else {
        (raw_input, reads, raw_input + writes + reads)
    };
    let output = m.output_tokens.unwrap_or(0.);
    let estimated = rates.zip(row.model.as_deref()).and_then(|(rates, model)| {
        let tokens = Billed {
            input: fresh_input,
            output,
            cache_read: effective_reads,
            cache_write: writes,
        };
        let of = Priced {
            provider: &row.provider,
            model,
            alias: row.alias.as_deref(),
            subagent: row.subagent,
        };
        rates.estimate(of, &tokens)
    });
    Counted {
        input,
        output,
        reads,
        writes,
        // Every provider whose subagents are counted reports their cache.
        cache_reported: m.cache_hit_percent.is_some() || reads > 0. || row.subagent,
        cost: m.cost_usd.or_else(|| estimated.map(|(list, _)| list)),
        actual_cost: m.cost_usd.or_else(|| estimated.map(|(_, actual)| actual)),
        reported: m.cost_usd.is_some(),
        subagent: row.subagent,
    }
}

/// Forked transcripts retain the original user block and submission time;
/// the last copy wins and the first one keeps its place. What a turn's
/// subagents used is told apart by model.
pub(super) fn unique_turns(rows: &[UsageTurn]) -> Vec<&UsageTurn> {
    let mut order: Vec<&UsageTurn> = Vec::new();
    let mut seen = HashMap::new();
    for row in rows {
        let subagent = row.subagent.then_some(row.model.as_deref());
        let key = (row.id.as_deref(), row.at, subagent);
        match seen.get(&key) {
            Some(&at) => order[at] = row,
            None => {
                seen.insert(key, order.len());
                order.push(row);
            }
        }
    }
    order
}

/// One provider and model's figures in the period.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelUsage {
    pub key: String,
    pub provider: String,
    pub model: Option<String>,
    /// The picked id of the model's first turn; its rates apply where the
    /// model has none of its own.
    pub alias: Option<String>,
    pub totals: Totals,
    /// By bucket start.
    pub activity: BTreeMap<i64, Totals>,
    /// Output tokens per second of every timed turn.
    pub speeds: Vec<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub total: Totals,
    /// By bucket start; only buckets with turns.
    pub activity: BTreeMap<i64, Totals>,
    /// In order of each model's first turn.
    pub models: Vec<ModelUsage>,
    /// Indices into `models`, in order of each model's first timed turn.
    timed: Vec<usize>,
}
impl Summary {
    pub fn model(&self, key: &str) -> Option<&ModelUsage> {
        self.models.iter().find(|model| model.key == key)
    }
    /// The model table's order: most tokens first.
    pub fn ranked(&self) -> Vec<&ModelUsage> {
        let mut models: Vec<_> = self.models.iter().collect();
        models.sort_by(|a, b| b.totals.tokens().total_cmp(&a.totals.tokens()));
        models
    }
}

/// `summarize`: totals overall, per bucket and per model within the range.
pub fn summarize<Tz: TimeZone>(
    tz: &Tz,
    rows: &[UsageTurn],
    end: i64,
    range: Range,
    rates: &Rates,
) -> Summary {
    let since = range_start(tz, end, range);
    let mut summary = Summary::default();
    let mut index: HashMap<String, usize> = HashMap::new();
    for row in unique_turns(rows) {
        if row.at < since || row.at > end {
            continue;
        }
        let key = model_key(&row.provider, row.model.as_deref());
        let counted = count(row, Some(rates));
        let bucket = if range.hourly() {
            since + ((row.at - since) / HOUR).min(23) * HOUR
        } else {
            midnight(tz, local_date(tz, row.at))
        };
        let at = *index.entry(key.clone()).or_insert_with(|| {
            summary.models.push(ModelUsage {
                key,
                provider: row.provider.clone(),
                model: row.model.clone(),
                alias: row.alias.clone(),
                ..Default::default()
            });
            summary.models.len() - 1
        });
        let model = &mut summary.models[at];
        model.totals.add(&counted);
        model.activity.entry(bucket).or_default().add(&counted);
        summary.total.add(&counted);
        summary.activity.entry(bucket).or_default().add(&counted);
        if let Some(speed) = row.metrics.speed() {
            if model.speeds.is_empty() {
                summary.timed.push(at);
            }
            model.speeds.push(speed);
        }
    }
    summary
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Metric {
    #[default]
    Input,
    Output,
    Cache,
    Savings,
    Cost,
    ActualCost,
}
impl Metric {
    pub const ALL: [Metric; 4] = [Metric::Input, Metric::Output, Metric::Cache, Metric::Cost];
    /// The values add up, so a model is a part of each column.
    pub fn stacked(self) -> bool {
        self != Metric::Cache
    }
    /// Whether the metric is denominated in USD.
    pub fn is_money(self) -> bool {
        matches!(self, Metric::Savings | Metric::Cost | Metric::ActualCost)
    }
}

/// `bucketValue`: `None` where the metric has nothing to measure.
pub fn bucket_value(bucket: Option<&Totals>, metric: Metric) -> Option<f64> {
    match metric {
        Metric::Cache => bucket.and_then(Totals::cache_rate),
        Metric::Savings => bucket.map_or(Some(0.), Totals::cache_savings),
        Metric::Cost => bucket.map_or(Some(0.), Totals::cost),
        Metric::ActualCost => bucket.map_or(Some(0.), Totals::actual_cost),
        Metric::Input => Some(bucket.map_or(0., |b| b.input)),
        Metric::Output => Some(bucket.map_or(0., |b| b.output)),
    }
}

fn quantile(sorted: &[f64], q: f64) -> f64 {
    let at = (sorted.len() - 1) as f64 * q;
    let low = at.floor() as usize;
    let high = at.ceil() as usize;
    sorted[low] + (sorted[high] - sorted[low]) * (at - low as f64)
}

/// How a model ran here, with the size of the task divided out. Per-turn cost
/// and duration mostly restate how much was asked of the model, so the cost is
/// taken per unit of output and the speed only while the model wrote.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelEfficiency {
    pub key: String,
    pub provider: String,
    pub model: String,
    /// Timed turns behind the speed figures.
    pub turns: usize,
    /// Median output tokens per second of a turn, without tools and waits.
    pub speed: f64,
    pub speed_low: f64,
    pub speed_high: f64,
    /// USD per thousand output tokens over priced turns (undiscounted).
    pub cost: Option<f64>,
    /// Cache-adjusted USD per thousand output tokens over priced turns.
    pub actual_cost: Option<f64>,
    /// Input tokens read for each output token.
    pub load: Option<f64>,
}
impl ModelEfficiency {
    pub fn cost_for(&self, actual: bool) -> Option<f64> {
        if actual {
            self.actual_cost
        } else {
            self.cost
        }
    }
}

pub fn model_efficiency(summary: &Summary) -> Vec<ModelEfficiency> {
    summary
        .timed
        .iter()
        .filter_map(|&at| {
            let usage = &summary.models[at];
            let model = usage.model.clone()?;
            let mut sorted = usage.speeds.clone();
            sorted.sort_by(f64::total_cmp);
            let totals = &usage.totals;
            Some(ModelEfficiency {
                key: usage.key.clone(),
                provider: usage.provider.clone(),
                model,
                turns: sorted.len(),
                speed: quantile(&sorted, 0.5),
                speed_low: quantile(&sorted, 0.25),
                speed_high: quantile(&sorted, 0.75),
                cost: (totals.priced_output > 0.)
                    .then_some((totals.reported + totals.estimated) / totals.priced_output * 1000.),
                actual_cost: (totals.priced_output > 0.).then_some(
                    (totals.reported + totals.actual_estimated) / totals.priced_output * 1000.,
                ),
                load: (totals.output > 0.).then_some(totals.input / totals.output),
            })
        })
        .collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Expense {
    #[default]
    Cost,
    Load,
}
impl Expense {
    fn of(self, point: &ModelEfficiency, actual_cost: bool) -> Option<f64> {
        match self {
            Expense::Cost => point.cost_for(actual_cost),
            Expense::Load => point.load,
        }
    }
}

/// Fewer timed turns than this is too little to rank a model on.
pub const FRONTIER_MIN_TURNS: usize = 3;
/// A lead smaller than this ratio is within the noise of a few dozen turns.
pub const FRONTIER_MARGIN: f64 = 1.1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// No ranked model is at least as fast and as lean.
    Frontier,
    /// One is, but by less than the margin on both counts.
    Near,
    /// One is, clearly.
    Beaten,
    /// Too few turns to rank either way.
    Sparse,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FrontierPoint {
    pub point: ModelEfficiency,
    pub expense: f64,
    pub status: Status,
    /// The model with the largest lead over this one, when any leads on both.
    pub rival: Option<ModelEfficiency>,
}
impl FrontierPoint {
    /// The rival's expense on the same axis.
    pub fn rival_expense(&self, expense: Expense) -> Option<f64> {
        self.rival_expense_for(expense, false)
    }
    /// The rival's expense on the same axis, using actual or list cost.
    pub fn rival_expense_for(&self, expense: Expense, actual_cost: bool) -> Option<f64> {
        self.rival
            .as_ref()
            .and_then(|rival| expense.of(rival, actual_cost))
    }
}

/// Faster is better and a lower expense is better. Sorted by expense, so the
/// `Frontier` points trace the staircase from lean and slow to costly and fast.
pub fn efficiency_frontier(points: &[ModelEfficiency], expense: Expense) -> Vec<FrontierPoint> {
    efficiency_frontier_for(points, expense, false)
}

/// Like [`efficiency_frontier`], choosing between undiscounted and cache-adjusted
/// cost when `expense` is [`Expense::Cost`].
pub fn efficiency_frontier_for(
    points: &[ModelEfficiency],
    expense: Expense,
    actual_cost: bool,
) -> Vec<FrontierPoint> {
    let placed: Vec<(&ModelEfficiency, f64)> = points
        .iter()
        .filter_map(|point| {
            expense
                .of(point, actual_cost)
                .filter(|value| *value > 0.)
                .map(|value| (point, value))
        })
        .collect();
    let ranked: Vec<_> = placed
        .iter()
        .filter(|(point, _)| point.turns >= FRONTIER_MIN_TURNS)
        .collect();
    let mut result: Vec<FrontierPoint> = placed
        .iter()
        .map(|&(point, own)| {
            if point.turns < FRONTIER_MIN_TURNS {
                return FrontierPoint {
                    point: point.clone(),
                    expense: own,
                    status: Status::Sparse,
                    rival: None,
                };
            }
            let mut rival: Option<&ModelEfficiency> = None;
            let mut lead = 0.;
            for &&(other, other_expense) in &ranked {
                if std::ptr::eq(other, point)
                    || other_expense > own
                    || other.speed < point.speed
                    || (other_expense == own && other.speed == point.speed)
                {
                    continue;
                }
                let by = (other.speed / point.speed).max(own / other_expense);
                if by > lead {
                    lead = by;
                    rival = Some(other);
                }
            }
            FrontierPoint {
                point: point.clone(),
                expense: own,
                status: match rival {
                    None => Status::Frontier,
                    Some(_) if lead >= FRONTIER_MARGIN => Status::Beaten,
                    Some(_) => Status::Near,
                },
                rival: rival.cloned(),
            }
        })
        .collect();
    result.sort_by(|a, b| {
        a.expense
            .total_cmp(&b.expense)
            .then(b.point.speed.total_cmp(&a.point.speed))
    });
    result
}
