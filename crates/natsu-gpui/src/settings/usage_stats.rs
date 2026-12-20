//! Settings › Statistics.
//! The figures come from `natsu_core::usage::statistics`; this module only
//! loads turns, keeps the page's choices and draws them.
mod activity;
mod frontier;
mod table;
#[cfg(test)]
mod tests;
mod widgets;

use crate::swarm::Tip;
use crate::{
    input::{self, Input},
    popover::AnchorSlot,
    runtime::{Database, locked},
    theme::*,
};
use gpui::{
    AnyElement, App, Context, Entity, FontWeight, Global, Render, Role, SharedString, Subscription,
    Task, Window, div, prelude::*, px,
};
use natsu_core::{
    i18n::{locale, tr, tr_fmt},
    usage::statistics::{
        self as stats, Expense, Format, MODEL_RATES_KEY, Metric, ModelEfficiency, Range, Rates,
        Summary, UsageTurn,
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
use widgets::{Choice, segmented};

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
fn load_turns(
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
    if metric == Metric::Cost {
        crate::swarm::mist(alpha)
    } else {
        crate::swarm::glacier(alpha)
    }
}

fn range_label(range: Range) -> &'static str {
    match range {
        Range::Day => tr("24 hours"),
        Range::Week => tr("7 days"),
        Range::Month => tr("30 days"),
        Range::Year => tr("365 days"),
    }
}

fn metric_label(metric: Metric) -> &'static str {
    match metric {
        Metric::Input => tr("Input tokens"),
        Metric::Output => tr("Output tokens"),
        Metric::Cache => tr("Cache hit rate"),
        Metric::Cost => tr("Turn cost"),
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
    fields: HashMap<(String, bool), Entity<Input>>,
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
    fn update_rate(&mut self, key: &str, input: bool, value: String, cx: &mut Context<Self>) {
        let unchanged = self
            .rates
            .get(key)
            .is_some_and(|rate| (if input { &rate.input } else { &rate.output }) == &value);
        if unchanged {
            return;
        }
        self.rates.set(key, input, value);
        self.rates_version = self.rates_version.wrapping_add(1);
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
            for input in [true, false] {
                if self.fields.contains_key(&(key.clone(), input)) {
                    continue;
                }
                let label = tr_fmt(
                    if input {
                        "{provider} {model} input rate"
                    } else {
                        "{provider} {model} output rate"
                    },
                    &[("provider", &provider), ("model", &model)],
                );
                let saved = self
                    .rates
                    .get(&key)
                    .map(|rate| {
                        if input {
                            rate.input.clone()
                        } else {
                            rate.output.clone()
                        }
                    })
                    .unwrap_or_default();
                let field = cx.new(|cx| {
                    let mut field = Input::field(label, "—", content(0.25), cx);
                    field.set_font_size(12.);
                    field.set_text(saved, cx);
                    field
                });
                let rate_key = key.clone();
                self._subscriptions.push(cx.subscribe(
                    &field,
                    move |this, field, _: &input::Changed, cx| {
                        let value = field.read(cx).content.to_string();
                        this.update_rate(&rate_key, input, value, cx);
                    },
                ));
                self.fields.insert((key.clone(), input), field);
            }
        }
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let range = segmented(
            "range",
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
                label: widgets::provider_title(provider),
                provider: Some(provider.clone()),
            }));
            segmented(
                "provider",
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
                div()
                    .id("usage-refresh")
                    .flex_shrink_0()
                    .debug_selector(|| "usage-refresh".into())
                    .role(Role::Button)
                    .aria_label(tr("Refresh"))
                    .size(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .cursor_pointer()
                    .text_color(content(0.45))
                    .hover(|s| s.bg(content(0.1)).text_color(content(1.)))
                    .child(icon("refresh-cw", 14.).text_color(if spinning {
                        content(0.9)
                    } else {
                        content(0.45)
                    }))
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
    }
}

impl UsageStats {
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
            .children(Metric::ALL.into_iter().enumerate().map(|(index, metric)| {
                let selected = self.metric == metric;
                let (value, note) = tile(metric, &self.figures.summary, format);
                div()
                    .id(SharedString::from(format!("usage-metric-{index}")))
                    .debug_selector(move || format!("usage-metric-{index}"))
                    .role(Role::Tab)
                    .aria_label(metric_label(metric))
                    .aria_selected(selected)
                    .tip(note.clone())
                    .min_w_0()
                    .rounded_lg()
                    .px_3()
                    .py_2()
                    .cursor_pointer()
                    .map(|d| {
                        if selected {
                            d.bg(metric_accent(metric, 0.10))
                        } else {
                            d.hover(|s| s.bg(content(0.05)))
                        }
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_size(px(11.))
                            .line_height(px(16.))
                            .text_color(content(if selected { 0.9 } else { 0.6 }))
                            .when(selected, |d| {
                                d.child(
                                    div()
                                        .size(px(6.))
                                        .rounded_full()
                                        .bg(metric_accent(metric, 1.)),
                                )
                            })
                            .child(metric_label(metric)),
                    )
                    .child(
                        div()
                            .truncate()
                            .font_features(crate::right_panel::tabular())
                            .text_size(px(20.))
                            .line_height(px(26.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(content(0.95))
                            .child(value),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .line_height(px(16.))
                            .text_color(content(0.55))
                            .child(note),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.metric = metric;
                        this.hover.trend = None;
                        cx.notify();
                    }))
            }))
            .into_any_element()
    }
}
