//! Settings › Statistics.
//! The figures come from `natsu_core::usage::statistics`; this module only
//! loads turns, keeps the page's choices and draws them.
mod activity;
mod frontier;
mod table;
#[cfg(test)]
mod tests;

use crate::swarm::Tip;
use crate::{
    input::{self, Input},
    popover::AnchorSlot,
    runtime::{Database, locked},
    settings::charts::{Choice, metric_tile, provider_title, segmented, toolbar_action},
    theme::*,
};
use gpui::{
    AnyElement, App, Context, Entity, Global, MouseButton, Render, Role, SharedString,
    Subscription, Task, Window, div, prelude::*, px,
};
use natsu_core::{
    i18n::{locale, tr, tr_fmt},
    usage::statistics::{
        self as stats, Expense, Format, MODEL_RATES_KEY, Metric, ModelEfficiency, Range, RateField,
        Rates, Summary, UsageTurn,
    },
};
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

/// Where the page reads turns and keeps its rates. The shell installs it.
#[derive(Clone)]
pub(crate) struct Source {
    store: Database,
    /// The desktop's `natsu.statistics.modelRates`, as imported into the
    /// workspace's preference metadata, until Natsu saves its own copy.
    imported: Option<String>,
}
impl Global for Source {}
impl Source {
    pub(crate) fn install(store: Database, metadata: Option<&Value>, cx: &mut App) {
        let imported = metadata
            .and_then(|metadata| metadata.get(MODEL_RATES_KEY))
            .and_then(Value::as_str)
            .map(str::to_owned);
        cx.set_global(Self { store, imported });
    }
}

/// The saved rates: the sidecar copy, else the imported desktop copy.
fn load_rates(store: &natsu_core::store::Store, imported: Option<&str>) -> Rates {
    match store.setting(MODEL_RATES_KEY) {
        Ok(Some(raw)) => Rates::parse(&raw),
        _ => imported.map(Rates::parse).unwrap_or_default(),
    }
}

/// Turns since `since`, read on a WAL reader so the writer stays free.
pub(super) fn load_turns(
    store: &Database,
    since: i64,
    cancel: &Arc<AtomicBool>,
) -> Result<Vec<UsageTurn>, String> {
    let reader = locked(store)?.search_reader()?;
    match reader {
        Some(reader) => reader.usage_turns_cancellable(since, cancel),
        None => locked(store)?.usage_turns_cancellable(since, cancel),
    }
}

fn aggregate(
    rows: &[UsageTurn],
    provider_filter: Option<&str>,
    end: i64,
    range: Range,
    rates: &Rates,
) -> Figures {
    let filtered: Vec<UsageTurn>;
    let rows: &[UsageTurn] = match provider_filter {
        Some(provider) => {
            filtered = rows
                .iter()
                .filter(|row| row.provider == provider)
                .cloned()
                .collect();
            &filtered
        }
        None => rows,
    };
    let summary = stats::summarize(&chrono::Local, rows, end, range, rates);
    let efficiency = stats::model_efficiency(&summary);
    Figures {
        summary,
        efficiency,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ChartMode {
    #[default]
    Trend,
    ByModel,
    Heatmap,
}
impl ChartMode {
    fn default_for(range: Range) -> Self {
        if range == Range::Year {
            ChartMode::Heatmap
        } else {
            ChartMode::Trend
        }
    }
}

/// Glacier counts volume and proportions, Mist counts money: docs/brand.md.
pub(crate) fn metric_accent(metric: Metric, alpha: f32) -> gpui::Hsla {
    if metric.is_money() {
        crate::swarm::mist(alpha)
    } else {
        crate::swarm::glacier(alpha)
    }
}

pub(super) fn range_label(range: Range) -> &'static str {
    match range {
        Range::Day => tr("24 hours"),
        Range::Week => tr("7 days"),
        Range::Month => tr("30 days"),
        Range::Year => tr("365 days"),
    }
}

pub(super) fn metric_label(metric: Metric) -> &'static str {
    match metric {
        Metric::Input => tr("Input tokens"),
        Metric::Output => tr("Output tokens"),
        Metric::Cache => tr("Cache hit rate"),
        Metric::Savings => tr("Cache savings"),
        Metric::Cost => tr("Turn cost"),
        Metric::ActualCost => tr("Actual cost"),
    }
}

/// Everything drawn from the turns for the current choices.
#[derive(Default)]
struct Figures {
    summary: Summary,
    efficiency: Vec<ModelEfficiency>,
}

#[derive(Default)]
struct Hover {
    /// The trend column under the pointer.
    trend: Option<usize>,
    /// The frontier point under the pointer, by model key.
    point: Option<String>,
}

pub(crate) struct UsageStats {
    /// The period's end; Refresh moves it to now.
    end: i64,
    range: Range,
    chart: ChartMode,
    metric: Metric,
    /// When true, slot 2 shows cache savings instead of cache hit rate.
    cache_as_savings: bool,
    /// When true, slot 3 (and the model table + efficiency frontier) shows
    /// cache-discounted actual cost instead of undiscounted list cost.
    cost_as_actual: bool,
    expense: Expense,
    rates: Rates,
    rates_open: bool,
    rows: Option<Arc<Vec<UsageTurn>>>,
    /// Earliest cutoff covered by `rows`.
    loaded_since: Option<i64>,
    loading: bool,
    request_id: u64,
    cancel: Option<Arc<AtomicBool>>,
    error: Option<String>,
    storage_error: bool,
    rates_version: u64,
    provider: Option<String>,
    selected: Option<String>,
    providers: Vec<String>,
    figures: Figures,
    // Keep each model's colour across provider and date changes.
    model_colors: HashMap<String, usize>,
    hover: Hover,
    /// The page's width, for the narrow layout.
    frame: AnchorSlot,
    trend_plot: AnchorSlot,
    frontier_plot: AnchorSlot,
    frontier_marks: std::rc::Rc<std::cell::RefCell<Vec<(String, f32, f32)>>>,
    fields: HashMap<(String, RateField), Entity<Input>>,
    _load: Option<Task<()>>,
    _save: Option<Task<()>>,
    /// The newest rates waiting to be saved. A save takes it while holding
    /// the store, so an earlier save that runs late writes nothing.
    pending_rates: Arc<std::sync::Mutex<Option<String>>>,
    _subscriptions: Vec<Subscription>,
}

impl UsageStats {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let range = Range::Day;
        let mut this = Self {
            end: natsu_core::time::now_ms() as i64,
            range,
            chart: ChartMode::default_for(range),
            metric: Metric::Input,
            cache_as_savings: false,
            cost_as_actual: false,
            expense: Expense::Cost,
            rates: Rates::default(),
            rates_open: false,
            rows: None,
            loaded_since: None,
            loading: true,
            request_id: 0,
            cancel: None,
            error: None,
            storage_error: false,
            rates_version: 0,
            provider: None,
            selected: None,
            providers: Vec::new(),
            figures: Figures::default(),
            model_colors: HashMap::new(),
            hover: Hover::default(),
            frame: AnchorSlot::default(),
            trend_plot: AnchorSlot::default(),
            frontier_plot: AnchorSlot::default(),
            frontier_marks: Default::default(),
            fields: HashMap::new(),
            _load: None,
            _save: None,
            pending_rates: Arc::default(),
            _subscriptions: Vec::new(),
        };
        this.load(true, cx);
        this
    }

    fn format(&self) -> Format {
        Format::new(locale())
    }

    /// Read turns for the selected interval up to now; the first load also
    /// reads the saved rates. Aggregation runs off the UI thread, and starting
    /// a new load cancels any older SQLite scan.
    fn load(&mut self, with_rates: bool, cx: &mut Context<Self>) {
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.request_id = self.request_id.wrapping_add(1);
        let request = self.request_id;
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        self.end = natsu_core::time::now_ms() as i64;
        let end = self.end;
        let range = self.range;
        let requested_provider = self.provider.clone();
        let initial_rates = self.rates.clone();
        let rates_version = self.rates_version;
        self.error = None;
        self.loading = true;
        let Some(source) = cx.try_global::<Source>().cloned() else {
            self.loading = false;
            self.cancel = None;
            self.error = Some(tr("Session store unavailable").into());
            cx.notify();
            return;
        };
        let since = stats::range_start(&chrono::Local, end, range);
        let work_cancel = cancel.clone();
        let work = cx.background_executor().spawn(async move {
            let rates = with_rates.then(|| {
                locked(&source.store)
                    .map(|store| load_rates(&store, source.imported.as_deref()))
                    .unwrap_or_else(|_| {
                        source
                            .imported
                            .as_deref()
                            .map(Rates::parse)
                            .unwrap_or_default()
                    })
            });
            let turns = load_turns(&source.store, since, &work_cancel);
            if work_cancel.load(Ordering::Acquire) {
                return None;
            }
            let effective_rates = rates.as_ref().unwrap_or(&initial_rates);
            let payload = turns.map(|turns| {
                let mut providers: Vec<String> = turns.iter().map(|t| t.provider.clone()).collect();
                providers.sort();
                providers.dedup();
                let filter = requested_provider
                    .as_deref()
                    .filter(|p| providers.iter().any(|known| known == p));
                let figures = aggregate(&turns, filter, end, range, effective_rates);
                (Arc::new(turns), providers, figures)
            });
            Some((payload, rates))
        });
        self._load = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.request_id != request || cancel.load(Ordering::Acquire) {
                    return;
                }
                this.cancel = None;
                let Some((turns, rates)) = result else {
                    return;
                };
                let rates_changed = this.rates_version != rates_version;
                if let Some(rates) = rates
                    && !rates_changed
                {
                    this.rates = rates;
                }
                match turns {
                    Ok((rows, providers, figures)) => {
                        this.providers = providers;
                        this.rows = Some(rows);
                        this.loaded_since = Some(since);
                        if !rates_changed && this.range == range && this.end == end {
                            for model in &figures.summary.models {
                                let index = this.model_colors.len();
                                this.model_colors.entry(model.key.clone()).or_insert(index);
                            }
                            this.figures = figures;
                            this.hover = Hover::default();
                        } else {
                            this.recompute();
                        }
                    }
                    Err(error) => {
                        this.error = Some(error);
                        this.recompute();
                    }
                }
                this.loading = false;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The provider filter, while that provider still has turns.
    fn provider_filter(&self) -> Option<&str> {
        self.provider
            .as_deref()
            .filter(|p| self.providers.iter().any(|known| known == p))
    }

    fn recompute(&mut self) {
        let rows = self.rows.clone().unwrap_or_default();
        let figures = aggregate(
            &rows,
            self.provider_filter(),
            self.end,
            self.range,
            &self.rates,
        );
        for model in &figures.summary.models {
            let index = self.model_colors.len();
            self.model_colors.entry(model.key.clone()).or_insert(index);
        }
        self.figures = figures;
        self.hover = Hover::default();
    }

    /// The selected model, while it has turns in the period.
    fn emphasis(&self) -> Option<&str> {
        self.selected
            .as_deref()
            .filter(|key| self.figures.summary.model(key).is_some())
    }

    fn toggle_model(&mut self, key: &str, cx: &mut Context<Self>) {
        self.selected = (self.emphasis() != Some(key)).then(|| key.to_owned());
        self.hover.trend = None;
        cx.notify();
    }

    fn narrow(&self) -> bool {
        self.frame
            .get()
            .is_some_and(|bounds| bounds.size.width < px(640.))
    }

    fn set_range(&mut self, range: Range, cx: &mut Context<Self>) {
        if range == self.range {
            return;
        }
        self.range = range;
        if self.chart != ChartMode::ByModel {
            self.chart = ChartMode::default_for(range);
        }
        let needed = stats::range_start(&chrono::Local, self.end, range);
        if self.loaded_since.is_some_and(|have| have <= needed) {
            self.recompute();
            cx.notify();
        } else {
            self.load(false, cx);
        }
    }

    fn set_provider(&mut self, provider: Option<String>, cx: &mut Context<Self>) {
        self.provider = provider;
        self.recompute();
        cx.notify();
    }

    /// `updateRate`: apply at once, then keep it in the sidecar.
    fn update_rate_field(
        &mut self,
        key: &str,
        field: RateField,
        value: String,
        cx: &mut Context<Self>,
    ) {
        let unchanged = self
            .rates
            .get(key)
            .is_some_and(|rate| rate.field(field) == value);
        if unchanged {
            return;
        }
        self.rates.set_field(key, field, value);
        self.rates_version = self.rates_version.wrapping_add(1);
        if field == RateField::Input {
            self.sync_cache_placeholders(key, cx);
        }
        self.recompute();
        let json = self.rates.to_json();
        let Some(source) = cx.try_global::<Source>().cloned() else {
            self.storage_error = true;
            cx.notify();
            return;
        };
        *self.pending_rates.lock().unwrap_or_else(|e| e.into_inner()) = Some(json);
        let pending = self.pending_rates.clone();
        let work = cx.background_executor().spawn(async move {
            let store = locked(&source.store)?;
            let latest = pending.lock().unwrap_or_else(|e| e.into_inner()).take();
            match latest {
                Some(json) => store.save_setting(MODEL_RATES_KEY, &json),
                // A later save already wrote the newest rates.
                None => Ok(()),
            }
        });
        self._save = Some(cx.spawn(async move |this, cx| {
            let saved = work.await;
            let _ = this.update(cx, |this, cx| {
                this.storage_error = saved.is_err();
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn cache_placeholder(
        &self,
        key: &str,
        provider: &str,
        model: &str,
        field: RateField,
    ) -> SharedString {
        if let Some((read, write)) = self.rates.default_cache_rates(key, provider, Some(model)) {
            let value = match field {
                RateField::CacheRead => read,
                RateField::CacheWrite => write,
                _ => return "—".into(),
            };
            return self.format().rate(value).into();
        }
        "—".into()
    }

    fn sync_cache_placeholders(&self, key: &str, cx: &mut Context<Self>) {
        let Some((provider, model)) = self
            .figures
            .summary
            .model(key)
            .and_then(|u| u.model.as_deref().map(|m| (u.provider.as_str(), m)))
        else {
            return;
        };
        for field in [RateField::CacheRead, RateField::CacheWrite] {
            if let Some(input) = self.fields.get(&(key.to_owned(), field)) {
                let placeholder = self.cache_placeholder(key, provider, model, field);
                input.update(cx, |input, cx| input.set_placeholder(placeholder, cx));
            }
        }
    }

    /// The rate fields for each named model, made when the editor opens.
    fn ensure_fields(&mut self, cx: &mut Context<Self>) {
        let keys: Vec<(String, String, String)> = self
            .figures
            .summary
            .models
            .iter()
            .filter_map(|m| {
                m.model
                    .clone()
                    .map(|model| (m.key.clone(), m.provider.clone(), model))
            })
            .collect();
        for (key, provider, model) in keys {
            for field_kind in [
                RateField::Input,
                RateField::Output,
                RateField::CacheRead,
                RateField::CacheWrite,
            ] {
                let placeholder = self.cache_placeholder(&key, &provider, &model, field_kind);
                if let Some(existing) = self.fields.get(&(key.clone(), field_kind)) {
                    if matches!(field_kind, RateField::CacheRead | RateField::CacheWrite) {
                        existing.update(cx, |input, cx| input.set_placeholder(placeholder, cx));
                    }
                    continue;
                }
                let template = match field_kind {
                    RateField::Input => "{provider} {model} input rate",
                    RateField::Output => "{provider} {model} output rate",
                    RateField::CacheRead => "{provider} {model} cache read rate",
                    RateField::CacheWrite => "{provider} {model} cache write rate",
                };
                let label = tr_fmt(template, &[("provider", &provider), ("model", &model)]);
                let saved = self
                    .rates
                    .get(&key)
                    .map(|rate| rate.field(field_kind).to_owned())
                    .unwrap_or_default();
                let field = cx.new(|cx| {
                    let mut field = Input::field(label, placeholder, content(0.25), cx);
                    field.set_font_size(12.);
                    field.set_text(saved, cx);
                    field
                });
                let rate_key = key.clone();
                self._subscriptions.push(cx.subscribe(
                    &field,
                    move |this, field, _: &input::Changed, cx| {
                        let value = field.read(cx).content.to_string();
                        this.update_rate_field(&rate_key, field_kind, value, cx);
                    },
                ));
                self.fields.insert((key.clone(), field_kind), field);
            }
        }
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let range = segmented(
            "usage-range",
            tr("Time range"),
            &self.range,
            Range::ALL
                .into_iter()
                .map(|range| Choice::text(range, range_label(range)))
                .collect(),
            move |range, _, cx| {
                let _ = this.update(cx, |this, cx| this.set_range(range, cx));
            },
        );
        let providers = (self.providers.len() > 1).then(|| {
            let this = cx.weak_entity();
            let mut options = vec![Choice::text(None, tr("All providers"))];
            options.extend(self.providers.iter().map(|provider| Choice {
                value: Some(provider.clone()),
                label: provider_title(provider),
                provider: Some(provider.clone()),
            }));
            segmented(
                "usage-provider",
                tr("Provider"),
                &self.provider_filter().map(str::to_owned),
                options,
                move |provider, _, cx| {
                    let _ = this.update(cx, |this, cx| this.set_provider(provider, cx));
                },
            )
        });
        let spinning = self.loading && self.rows.is_some();
        div()
            .flex()
            .items_start()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .gap_x_3()
                    .gap_y_2()
                    .child(range)
                    .children(providers),
            )
            .child(
                toolbar_action("usage-refresh", tr("Refresh"), "refresh-cw", spinning)
                    .on_click(cx.listener(|this, _, _, cx| this.load(false, cx))),
            )
            .into_any_element()
    }
}

impl Drop for UsageStats {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Release);
        }
    }
}

impl Render for UsageStats {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.rates_open {
            self.ensure_fields(cx);
        }
        let body: AnyElement = if let Some(error) = &self.error {
            let retry_missing_rates = self.rows.is_none();
            div()
                .id("usage-error")
                .role(Role::Alert)
                .pt_4()
                .flex()
                .items_center()
                .gap_3()
                .text_size(px(13.))
                .text_color(content(0.7))
                .child(tr_fmt("Could not load usage. {error}", &[("error", error)]))
                .child(
                    div()
                        .id("usage-retry")
                        .role(Role::Button)
                        .aria_label(tr("Retry"))
                        .px_2p5()
                        .py_1()
                        .rounded_md()
                        .bg(content(0.08))
                        .text_size(px(12.))
                        .text_color(content(0.9))
                        .cursor_pointer()
                        .hover(|s| s.bg(content(0.14)))
                        .child(tr("Retry"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.load(retry_missing_rates, cx);
                        })),
                )
                .into_any_element()
        } else if self.rows.is_none() {
            div()
                .id("usage-loading")
                .role(Role::Status)
                .pt_4()
                .text_size(px(12.))
                .text_color(content(0.45))
                .child(tr("Loading usage…"))
                .into_any_element()
        } else {
            div()
                .when(self.loading, |d| d.opacity(0.6))
                .child(self.activity(cx))
                .child(self.model_usage(cx))
                .child(self.frontier(cx))
                .into_any_element()
        };
        div()
            .id("usage-statistics")
            .debug_selector(|| "usage-statistics".into())
            .relative()
            .min_w_0()
            .child(self.frame.layout_probe())
            .child(self.toolbar(cx))
            .child(body)
    }
}

/// A metric tile's figure and note.
fn tile(metric: Metric, summary: &Summary, format: Format) -> (String, String) {
    let total = &summary.total;
    match metric {
        Metric::Input => (
            format.compact(total.input),
            tr("Includes cache reads and writes").into(),
        ),
        Metric::Output => (
            format.compact(total.output),
            tr_fmt("{count} metered turns", &[("count", &total.turns)]),
        ),
        Metric::Cache => (
            total
                .cache_rate()
                .map(|rate| format!("{rate:.1}%"))
                .unwrap_or_else(|| "—".into()),
            tr("Across cache-reporting input").into(),
        ),
        Metric::Savings => {
            let savings = total.cache_savings();
            let note = match savings {
                Some(saved) if saved > 0. && total.estimated > 0. => tr_fmt(
                    "Saved {percent} vs. list price",
                    &[("percent", &format.percent(100. * saved / total.estimated))],
                ),
                _ => tr("Compared to uncached input rate").into(),
            };
            (
                savings
                    .map(|saved| format.money(saved))
                    .unwrap_or_else(|| "—".into()),
                note,
            )
        }
        Metric::Cost => (
            total
                .cost()
                .map(|cost| format.money(cost))
                .unwrap_or_else(|| "—".into()),
            tr_fmt(
                "{priced} of {turns} turns priced",
                &[("priced", &total.priced), ("turns", &total.turns)],
            ),
        ),
        Metric::ActualCost => (
            total
                .actual_cost()
                .map(|cost| format.money(cost))
                .unwrap_or_else(|| "—".into()),
            tr_fmt(
                "{priced} of {turns} turns priced",
                &[("priced", &total.priced), ("turns", &total.turns)],
            ),
        ),
    }
}

fn tile_tip(metric: Metric, note: &str) -> String {
    match metric {
        Metric::Cache => format!("{note} · {}", tr("Right-click for cache savings")),
        Metric::Savings => format!("{note} · {}", tr("Right-click for cache hit rate")),
        Metric::Cost => format!("{note} · {}", tr("Right-click for actual cost")),
        Metric::ActualCost => format!("{note} · {}", tr("Right-click for list cost")),
        Metric::Input | Metric::Output => note.to_owned(),
    }
}

impl UsageStats {
    fn visible_metrics(&self) -> [Metric; 4] {
        [
            Metric::Input,
            Metric::Output,
            if self.cache_as_savings {
                Metric::Savings
            } else {
                Metric::Cache
            },
            if self.cost_as_actual {
                Metric::ActualCost
            } else {
                Metric::Cost
            },
        ]
    }

    fn toggle_cache_slot(&mut self, cx: &mut Context<Self>) {
        self.cache_as_savings = !self.cache_as_savings;
        if matches!(self.metric, Metric::Cache | Metric::Savings) {
            self.metric = if self.cache_as_savings {
                Metric::Savings
            } else {
                Metric::Cache
            };
            self.hover.trend = None;
        }
        cx.notify();
    }

    fn toggle_cost_slot(&mut self, cx: &mut Context<Self>) {
        self.cost_as_actual = !self.cost_as_actual;
        if matches!(self.metric, Metric::Cost | Metric::ActualCost) {
            self.metric = if self.cost_as_actual {
                Metric::ActualCost
            } else {
                Metric::Cost
            };
            self.hover.trend = None;
        }
        self.hover.point = None;
        cx.notify();
    }

    fn metric_tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        let narrow = self.narrow();
        let format = self.format();
        div()
            .id("usage-metrics")
            .role(Role::TabList)
            .aria_label(tr("Metric"))
            .min_w_0()
            .grid()
            .grid_cols(if narrow { 2 } else { 4 })
            .gap_1p5()
            .children(
                self.visible_metrics()
                    .into_iter()
                    .enumerate()
                    .map(|(index, metric)| {
                        let selected = self.metric == metric;
                        let (value, note) = tile(metric, &self.figures.summary, format);
                        let tip = tile_tip(metric, &note);
                        let tile = div()
                            .id(SharedString::from(format!("usage-metric-{index}")))
                            .debug_selector(move || format!("usage-metric-{index}"))
                            .role(Role::Tab)
                            .aria_label(metric_label(metric))
                            .aria_selected(selected)
                            .tip(tip)
                            .cursor_pointer()
                            .map(|d| {
                                if selected {
                                    d.bg(metric_accent(metric, 0.10))
                                } else {
                                    d.hover(|s| s.bg(content(0.05)))
                                }
                            });
                        let mark = selected.then(|| metric_accent(metric, 1.));
                        metric_tile(tile, metric_label(metric), value, note, mark, selected)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.metric = metric;
                                this.hover.trend = None;
                                cx.notify();
                            }))
                            .when(index == 2, |d| {
                                d.on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.toggle_cache_slot(cx);
                                    }),
                                )
                            })
                            .when(index == 3, |d| {
                                d.on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.toggle_cost_slot(cx);
                                    }),
                                )
                            })
                    }),
            )
            .into_any_element()
    }
}
