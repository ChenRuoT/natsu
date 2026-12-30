//! Settings → Diagnostics: permanent in-app troubleshooting view for resource
//! history, managed subprocesses, real-time logs, profiling switches, and
//! allowlisted diagnostic summary export.
use crate::{
    app_log::{self, LogEntry},
    frame_log,
    input::{self, Input},
    memory_log,
    resource_pressure::{self, LatestMemory, ResourceHistory, ResourceSample},
    right_panel::spinner,
    settings::{
        Section, SettingsEvent, SettingsView,
        widgets::{note, red, secondary_button},
    },
    theme::*,
};
use gpui::{
    AnyElement, ClipboardItem, Context, Entity, FontWeight, ListAlignment, ListState, Role,
    SharedString, Subscription, Task, div, list, prelude::*, px, rgb,
};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::resources::{self, OwnedProcess};
use std::{collections::HashSet, time::Duration};

const PROCESS_POLL: Duration = Duration::from_secs(3);
const LOG_POLL: Duration = Duration::from_secs(1);
const COPIED_RESET: Duration = Duration::from_secs(2);

const AMBER: u32 = 0xfbbf24;
const EMERALD: u32 = 0x10b981;
const RED: u32 = 0xf87171;
const SKY: u32 = 0x38bdf8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum LogLevelFilter {
    #[default]
    All,
    WarnPlus,
    ErrorOnly,
}

impl LogLevelFilter {
    fn id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::WarnPlus => "warn",
            Self::ErrorOnly => "error",
        }
    }

    fn from_id(id: &str) -> Self {
        match id {
            "warn" => Self::WarnPlus,
            "error" => Self::ErrorOnly,
            _ => Self::All,
        }
    }

    fn matches(self, level: log::Level) -> bool {
        match self {
            Self::All => true,
            Self::WarnPlus => level <= log::Level::Warn,
            Self::ErrorOnly => level <= log::Level::Error,
        }
    }
}

const LOG_LIST_VIEWPORT_HEIGHT: f32 = 280.;
const LOG_LIST_OVERDRAW: f32 = 160.;

struct PreparedLogEntry {
    seq: u64,
    level: log::Level,
    timestamp: SharedString,
    formatted: SharedString,
    target_lower: String,
    message_lower: String,
}

impl PreparedLogEntry {
    fn from_entry(entry: LogEntry) -> Self {
        let formatted: SharedString = format!("{}: {}", entry.target, entry.message).into();
        let target_lower = entry.target.to_lowercase();
        let message_lower = entry.message.to_lowercase();
        Self {
            seq: entry.seq,
            level: entry.level,
            timestamp: entry.timestamp.into(),
            formatted,
            target_lower,
            message_lower,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LogFilterCacheKey {
    revision: u64,
    level: LogLevelFilter,
    query: String,
}

pub(in crate::settings) struct DiagnosticsState {
    processes: Vec<OwnedProcess>,
    parked: Vec<OwnedProcess>,
    loading: bool,
    error: Option<String>,
    stop_error: Option<String>,
    stopping: Option<String>,
    expanded: HashSet<i64>,
    process_poll: Option<Task<()>>,

    log_level: LogLevelFilter,
    log_filter: Option<Entity<Input>>,
    log_query: String,
    log_entries: Vec<PreparedLogEntry>,
    log_revision: u64,
    filtered_log_cache_key: Option<LogFilterCacheKey>,
    filtered_log_indices: Vec<usize>,
    filtered_log_seqs: Vec<u64>,
    auto_scroll: bool,
    log_list: ListState,
    log_poll: Option<Task<()>>,
    _log_events: Vec<Subscription>,
    #[cfg(test)]
    filter_recompute_count: usize,
    #[cfg(test)]
    rendered_log_row_count: usize,

    copied: bool,
    preview: Option<String>,
    copied_reset: Option<Task<()>>,
    memory_snapshot: Option<String>,
}

impl Default for DiagnosticsState {
    fn default() -> Self {
        Self {
            processes: Vec::new(),
            parked: Vec::new(),
            loading: false,
            error: None,
            stop_error: None,
            stopping: None,
            expanded: HashSet::new(),
            process_poll: None,
            log_level: LogLevelFilter::All,
            log_filter: None,
            log_query: String::new(),
            log_entries: Vec::new(),
            log_revision: 0,
            filtered_log_cache_key: None,
            filtered_log_indices: Vec::new(),
            filtered_log_seqs: Vec::new(),
            auto_scroll: true,
            log_list: ListState::new(0, ListAlignment::Top, px(LOG_LIST_OVERDRAW)),
            log_poll: None,
            _log_events: Vec::new(),
            #[cfg(test)]
            filter_recompute_count: 0,
            #[cfg(test)]
            rendered_log_row_count: 0,
            copied: false,
            preview: None,
            copied_reset: None,
            memory_snapshot: None,
        }
    }
}

impl DiagnosticsState {
    fn sync_prepared_entries(&mut self, incoming: Vec<LogEntry>) {
        if incoming.is_empty() {
            self.log_entries.clear();
            return;
        }
        if !self.log_entries.is_empty()
            && let Some(drop_front) = self
                .log_entries
                .iter()
                .position(|entry| entry.seq == incoming[0].seq)
        {
            let overlap = self.log_entries.len() - drop_front;
            if incoming.len() >= overlap
                && self.log_entries[drop_front..]
                    .iter()
                    .zip(&incoming[..overlap])
                    .all(|(existing, next)| existing.seq == next.seq)
            {
                if drop_front > 0 {
                    self.log_entries.drain(..drop_front);
                }
                self.log_entries.extend(
                    incoming
                        .into_iter()
                        .skip(overlap)
                        .map(PreparedLogEntry::from_entry),
                );
                return;
            }
        }
        self.log_entries = incoming
            .into_iter()
            .map(PreparedLogEntry::from_entry)
            .collect();
    }

    fn ensure_filtered_logs(&mut self) -> bool {
        if let Some(key) = &self.filtered_log_cache_key
            && key.revision == self.log_revision
            && key.level == self.log_level
            && key.query == self.log_query
        {
            return false;
        }

        let filter_criteria_changed = self
            .filtered_log_cache_key
            .as_ref()
            .is_none_or(|key| key.level != self.log_level || key.query != self.log_query);

        #[cfg(test)]
        {
            self.filter_recompute_count += 1;
        }

        let needle = self.log_query.trim().to_lowercase();
        let mut new_indices = Vec::new();
        let mut new_seqs = Vec::new();
        for (ix, entry) in self.log_entries.iter().enumerate() {
            if self.log_level.matches(entry.level)
                && (needle.is_empty()
                    || entry.message_lower.contains(&needle)
                    || entry.target_lower.contains(&needle))
            {
                new_indices.push(ix);
                new_seqs.push(entry.seq);
            }
        }

        let list_changed = if !filter_criteria_changed
            && !self.filtered_log_seqs.is_empty()
            && !new_seqs.is_empty()
            && let Some(drop_front) = self
                .filtered_log_seqs
                .iter()
                .position(|&seq| seq == new_seqs[0])
        {
            let overlap = self.filtered_log_seqs.len() - drop_front;
            if new_seqs.len() >= overlap
                && self.filtered_log_seqs[drop_front..] == new_seqs[..overlap]
            {
                if drop_front > 0 {
                    self.log_list.splice(0..drop_front, 0);
                }
                let append_count = new_seqs.len() - overlap;
                if append_count > 0 {
                    self.log_list.splice(overlap..overlap, append_count);
                }
                drop_front > 0 || append_count > 0
            } else {
                self.log_list.reset(new_seqs.len());
                true
            }
        } else if self.filtered_log_seqs != new_seqs || self.log_list.item_count() != new_seqs.len()
        {
            self.log_list.reset(new_seqs.len());
            true
        } else {
            false
        };

        self.filtered_log_indices = new_indices;
        self.filtered_log_seqs = new_seqs;
        self.filtered_log_cache_key = Some(LogFilterCacheKey {
            revision: self.log_revision,
            level: self.log_level,
            query: self.log_query.clone(),
        });

        if list_changed && self.auto_scroll && !self.filtered_log_indices.is_empty() {
            self.log_list.scroll_to_end();
        }
        true
    }
}

impl SettingsView {
    pub(in crate::settings) fn watch_diagnostics(&mut self, cx: &mut Context<Self>) {
        if self.section != Section::Diagnostics {
            return;
        }
        self.ensure_diagnostics_log_filter(cx);
        self.sync_diagnostics_logs();
        self.start_diagnostics_process_poll(cx);
        self.start_diagnostics_log_poll(cx);
    }

    pub(in crate::settings) fn leave_diagnostics(&mut self) {
        self.diagnostics.preview = None;
        self.diagnostics.process_poll = None;
        self.diagnostics.log_poll = None;
        self.diagnostics.stopping = None;
    }

    fn ensure_diagnostics_log_filter(&mut self, cx: &mut Context<Self>) {
        if self.diagnostics.log_filter.is_some() {
            return;
        }
        let input = cx.new(|cx| {
            let mut input = Input::field(tr("Filter logs"), tr("Filter logs"), content(0.35), cx);
            input.set_font_size(12.);
            input
        });
        let sub = cx.subscribe(&input, |this, input, _: &input::Changed, cx| {
            this.diagnostics.log_query = input.read(cx).content.to_string();
            this.diagnostics.ensure_filtered_logs();
            cx.notify();
        });
        self.diagnostics.log_filter = Some(input);
        self.diagnostics._log_events = vec![sub];
    }

    fn sync_diagnostics_logs(&mut self) -> bool {
        let rev = app_log::revision();
        if rev != self.diagnostics.log_revision || self.diagnostics.log_entries.is_empty() {
            let entries = app_log::recent_entries();
            let changed = rev != self.diagnostics.log_revision
                || entries.len() != self.diagnostics.log_entries.len();
            self.diagnostics.log_revision = rev;
            if changed {
                self.diagnostics.sync_prepared_entries(entries);
                self.diagnostics.ensure_filtered_logs();
            }
            return changed;
        }
        false
    }

    fn start_diagnostics_process_poll(&mut self, cx: &mut Context<Self>) {
        self.diagnostics.loading =
            self.diagnostics.processes.is_empty() && self.diagnostics.parked.is_empty();
        self.diagnostics.error = None;
        self.diagnostics.process_poll = Some(cx.spawn(async move |this, cx| {
            loop {
                let rows = cx
                    .background_executor()
                    .spawn(async { resources::running_work() })
                    .await;
                if this
                    .update(cx, |this, cx| {
                        if this.section != Section::Diagnostics {
                            this.diagnostics.process_poll = None;
                            return;
                        }
                        this.diagnostics.loading = false;
                        this.diagnostics.stopping = None;
                        match rows {
                            Ok(rows) => {
                                this.diagnostics.processes = resource_pressure::stable_order(
                                    &this.diagnostics.processes,
                                    rows.active,
                                );
                                this.diagnostics.parked = resource_pressure::stable_order(
                                    &this.diagnostics.parked,
                                    rows.parked,
                                );
                                this.diagnostics.error = None;
                            }
                            Err(error) => this.diagnostics.error = Some(error),
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(PROCESS_POLL).await;
            }
        }));
    }

    fn start_diagnostics_log_poll(&mut self, cx: &mut Context<Self>) {
        self.diagnostics.log_poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LOG_POLL).await;
                let keep_going = this
                    .update(cx, |this, cx| {
                        if this.section != Section::Diagnostics {
                            this.diagnostics.log_poll = None;
                            return false;
                        }
                        if this.sync_diagnostics_logs() {
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        }));
    }

    fn diagnostics_stop_session(&mut self, id: i64, cx: &mut Context<Self>) {
        self.diagnostics.stop_error = None;
        self.diagnostics.stopping = Some(format!("session:{id}"));
        cx.emit(SettingsEvent::StopSession(id));
        self.start_diagnostics_process_poll(cx);
        cx.notify();
    }

    fn diagnostics_stop_tool(&mut self, pid: u32, identity: String, cx: &mut Context<Self>) {
        self.diagnostics.stop_error = None;
        self.diagnostics.stopping = Some(identity.clone());
        let work = cx
            .background_executor()
            .spawn(async move { resources::stop_tool(pid, &identity) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = result {
                    this.diagnostics.stopping = None;
                    this.diagnostics.stop_error = Some(error);
                }
                if this.section == Section::Diagnostics {
                    this.start_diagnostics_process_poll(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn copy_diagnostics_summary(&mut self, cx: &mut Context<Self>) {
        if let Some(summary) = self.diagnostics.preview.take() {
            cx.write_to_clipboard(ClipboardItem::new_string(summary));
            self.diagnostics.copied = true;
            self.diagnostics.copied_reset = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(COPIED_RESET).await;
                let _ = this.update(cx, |this, cx| {
                    this.diagnostics.copied = false;
                    cx.notify();
                });
            }));
        } else {
            self.diagnostics.copied_reset = None;
            self.diagnostics.copied = false;
            self.diagnostics.preview = Some(build_summary(
                crate::notifications::updater::version(),
                cx.try_global::<ResourceHistory>(),
                cx.try_global::<LatestMemory>().copied(),
                &self.diagnostics.processes,
                &self.diagnostics.parked,
                self.ctx.diagnostics_terminals.len(),
            ));
        }
        cx.notify();
    }

    fn open_log_folder(&self, cx: &mut Context<Self>) {
        let Some(dir) = app_log::log_dir() else {
            return;
        };
        let _ = std::fs::create_dir_all(&dir);
        let target = app_log::log_file_path()
            .filter(|file| file.exists())
            .unwrap_or(dir);
        cx.reveal_path(&target);
    }

    pub(super) fn diagnostics_page(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.ensure_diagnostics_log_filter(cx);
        vec![
            self.diagnostics_resources_group(cx),
            self.diagnostics_processes_group(cx),
            self.diagnostics_logs_group(cx),
            self.diagnostics_profiling_group(cx),
        ]
    }

    fn diagnostics_resources_group(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let history = cx.try_global::<ResourceHistory>().cloned();
        let latest_memory = cx.try_global::<LatestMemory>().copied();
        let samples: &[ResourceSample] = history.as_ref().map_or(&[], |h| h.samples.as_slice());
        let latest = samples.last().copied();
        let active = history.as_ref().is_some_and(|h| h.active);
        let reasons_text = history
            .as_ref()
            .map(|h| {
                h.reasons
                    .iter()
                    .map(|r| match r {
                        resources::Reason::Cpu => tr("High CPU usage"),
                        resources::Reason::Memory => tr("Low available memory"),
                        resources::Reason::Stalls => tr("Slow response"),
                    })
                    .collect::<Vec<_>>()
                    .join(" · ")
            })
            .unwrap_or_default();

        let cpu_value = latest
            .and_then(|s| s.cpu_percent)
            .map(|v| format!("{v:.0}%"))
            .unwrap_or_else(|| "—".into());
        let memory_value = latest
            .map(|s| LatestMemory(s.memory).label())
            .filter(|s| !s.is_empty())
            .or_else(|| latest_memory.map(|m| m.label()).filter(|s| !s.is_empty()))
            .unwrap_or_else(|| "—".into());
        let stall_value = latest
            .map(|s| format!("{:.1}%", s.stall_share * 100.))
            .unwrap_or_else(|| "—".into());

        let copied = self.diagnostics.copied;
        let label = if self.diagnostics.preview.is_some() {
            tr("Copy summary")
        } else {
            tr("Preview summary")
        };
        let copy_action = secondary_button(
            "diagnostics-copy-summary",
            if copied { tr("Copied") } else { label },
            false,
            false,
        )
        .debug_selector(|| "diagnostics-copy-summary".into())
        .child(icon(if copied { "check" } else { "response-copy" }, 13.))
        .child(if copied { tr("Copied") } else { label })
        .on_click(cx.listener(|this, _, _, cx| this.copy_diagnostics_summary(cx)))
        .into_any_element();

        let status_banner = div()
            .px_4()
            .py(px(12.))
            .flex()
            .items_center()
            .gap(px(10.))
            .child(if active {
                icon("circle-alert", 16.).text_color(rgb(AMBER))
            } else {
                icon("check", 16.).text_color(rgb(EMERALD))
            })
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(content(1.))
                            .child(if active {
                                if reasons_text.is_empty() {
                                    tr("High usage").into()
                                } else {
                                    SharedString::from(reasons_text)
                                }
                            } else {
                                tr("System resources are healthy").into()
                            }),
                    )
                    .child(
                        div()
                            .mt(px(2.))
                            .text_size(px(11.))
                            .text_color(content(0.45))
                            .child(if samples.is_empty() {
                                tr("Collecting resource samples every 3 seconds…").into()
                            } else {
                                SharedString::from(tr_fmt(
                                    "Showing last {count} samples (3s interval)",
                                    &[("count", &samples.len())],
                                ))
                            }),
                    ),
            )
            .into_any_element();

        let metrics_row = div()
            .px_4()
            .py_3()
            .border_t_1()
            .border_color(content(0.07))
            .grid()
            .grid_cols(3)
            .gap_3()
            .child(metric_tile(tr("CPU"), cpu_value))
            .child(metric_tile(tr("Memory usage"), memory_value))
            .child(metric_tile(tr("UI stall share"), stall_value))
            .into_any_element();

        let history_chart = if samples.is_empty() {
            note(tr("No resource samples recorded yet."))
        } else {
            let cpu_bars: Vec<AnyElement> = samples
                .iter()
                .map(|sample| {
                    let pct = sample.cpu_percent.unwrap_or(0.).clamp(0., 100.) as f32;
                    let height = (pct / 100. * 32.).max(2.);
                    let color = if pct >= 85. {
                        rgb(RED)
                    } else if pct >= 65. {
                        rgb(AMBER)
                    } else {
                        rgb(SKY)
                    };
                    div()
                        .flex_1()
                        .h(px(height))
                        .rounded_t(px(1.5))
                        .bg(color)
                        .into_any_element()
                })
                .collect();
            let peak_cpu = samples
                .iter()
                .filter_map(|s| s.cpu_percent)
                .fold(0.0_f64, f64::max);
            let peak_stall = samples
                .iter()
                .map(|s| s.stall_share * 100.)
                .fold(0.0_f64, f64::max);
            div()
                .px_4()
                .py_3()
                .border_t_1()
                .border_color(content(0.07))
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(11.))
                        .text_color(content(0.5))
                        .child(tr("Recent CPU history"))
                        .child(tr_fmt(
                            "Peak CPU {cpu}% · Peak stall {stall}%",
                            &[
                                ("cpu", &format!("{peak_cpu:.0}")),
                                ("stall", &format!("{peak_stall:.1}")),
                            ],
                        )),
                )
                .child(
                    div()
                        .h(px(36.))
                        .px_1()
                        .pt_1()
                        .rounded_md()
                        .bg(content(0.03))
                        .border_1()
                        .border_color(content(0.06))
                        .flex()
                        .items_end()
                        .gap(px(2.))
                        .children(cpu_bars),
                )
                .into_any_element()
        };

        self.group(
            Some("diagnostics-resources"),
            true,
            tr("System & resource status"),
            Some(
                tr("Current CPU, memory pressure, and UI responsiveness over recent samples.")
                    .into(),
            ),
            Some(copy_action),
            {
                let mut rows = vec![];
                if let Some(summary) = &self.diagnostics.preview {
                    rows.push(note(summary.clone()));
                }
                rows.extend([status_banner, metrics_row, history_chart]);
                rows
            },
        )
    }

    fn diagnostics_processes_group(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let mut groups: Vec<(i64, Vec<OwnedProcess>)> = Vec::new();
        for process in &self.diagnostics.processes {
            match groups.iter_mut().find(|(id, _)| *id == process.session) {
                Some((_, rows)) => rows.push(process.clone()),
                None => groups.push((process.session, vec![process.clone()])),
            }
        }
        let parked = self.diagnostics.parked.clone();
        let terminals = self.ctx.diagnostics_terminals.clone();
        let empty = groups.is_empty() && parked.is_empty() && terminals.is_empty();
        let busy = self.diagnostics.stopping.is_some();

        let refresh_btn =
            secondary_button("diagnostics-refresh-processes", tr("Refresh"), false, false)
                .child(icon("refresh-cw", 12.))
                .child(tr("Refresh"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.start_diagnostics_process_poll(cx);
                    cx.notify();
                }))
                .into_any_element();

        let mut children: Vec<AnyElement> = Vec::new();
        if self.diagnostics.error.is_some() {
            children.push(
                div()
                    .id("diagnostics-process-error")
                    .role(Role::Alert)
                    .px_4()
                    .py_2()
                    .text_size(px(12.))
                    .text_color(rgb(RED))
                    .child(tr("Couldn't load running work. Trying again…"))
                    .into_any_element(),
            );
        }
        if self.diagnostics.stop_error.is_some() {
            children.push(
                div()
                    .id("diagnostics-stop-error")
                    .role(Role::Alert)
                    .px_4()
                    .py_2()
                    .text_size(px(12.))
                    .text_color(rgb(RED))
                    .child(tr("Couldn't stop this work. Please try again."))
                    .into_any_element(),
            );
        }

        if self.diagnostics.loading && empty {
            children.push(
                div()
                    .id("diagnostics-processes-loading")
                    .role(Role::Status)
                    .px_4()
                    .py_6()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .text_size(px(12.))
                    .text_color(content(0.5))
                    .child(spinner("diagnostics-loading-spin", "loader", 14.))
                    .child(tr("Checking running work…"))
                    .into_any_element(),
            );
        } else if empty && self.diagnostics.error.is_none() {
            children.push(
                div()
                    .debug_selector(|| "diagnostics-processes-empty".into())
                    .child(note(tr("No running work found in Natsu.")))
                    .into_any_element(),
            );
        } else if !empty {
            for (ix, (session_id, rows)) in groups.iter().enumerate() {
                children.push(self.diagnostics_session_group(ix, *session_id, rows, busy, cx));
            }
            for process in &parked {
                let title = self
                    .ctx
                    .diagnostics_sessions
                    .get(&process.session)
                    .map(|(t, _)| t.clone())
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| process.command.clone());
                children.push(readonly_work_row(
                    ("diagnostics-idle-cli", process.pid as usize),
                    tr("Idle CLI"),
                    &format!("{title} (PID {})", process.pid),
                    &resource_pressure::format_memory(process.memory_bytes),
                    !groups.is_empty(),
                ));
            }
            for (ix, title) in terminals.iter().enumerate() {
                children.push(readonly_work_row(
                    ("diagnostics-terminal", ix),
                    tr("Terminal"),
                    title,
                    "",
                    !groups.is_empty() || !parked.is_empty() || ix > 0,
                ));
            }
            if !groups.is_empty() {
                children.push(
                    div()
                        .px_4()
                        .py_2()
                        .border_t_1()
                        .border_color(content(0.07))
                        .text_size(px(11.))
                        .text_color(content(0.4))
                        .child(tr("Stopping work keeps your conversations saved."))
                        .into_any_element(),
                );
            }
        }

        self.group(
            Some("diagnostics-processes"),
            false,
            tr("Managed subprocesses"),
            Some(
                tr("Active agents, tool subprocesses, and idle CLIs managed by Natsu. Polled every 3 seconds while open.")
                    .into(),
            ),
            Some(refresh_btn),
            children,
        )
    }

    fn diagnostics_session_group(
        &self,
        ix: usize,
        id: i64,
        rows: &[OwnedProcess],
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let session = self.ctx.diagnostics_sessions.get(&id);
        let title: SharedString = session
            .map(|(t, _)| t.clone().into())
            .filter(|t: &SharedString| !t.is_empty())
            .unwrap_or_else(|| tr("Background work").into());
        let provider = session.map(|(_, p)| p.as_str());
        let memory: u64 = rows.iter().map(|r| r.memory_bytes).sum();
        let expanded = self.diagnostics.expanded.contains(&id);
        let stopping_session =
            self.diagnostics.stopping.as_deref() == Some(&format!("session:{id}"));

        div()
            .id(("diagnostics-session", id as u64))
            .role(Role::ListItem)
            .px_4()
            .py_3()
            .when(ix > 0, |d| d.border_t_1().border_color(content(0.07)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .size(px(24.))
                            .flex_shrink_0()
                            .rounded_md()
                            .bg(content(0.05))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(match provider {
                                Some(p) => provider_icon(p, 14.).into_any_element(),
                                None => icon("circle-alert", 14.).into_any_element(),
                            }),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(content(1.))
                            .child(title.clone()),
                    )
                    .when(session.is_some(), |d| {
                        d.child(
                            div()
                                .id(("diagnostics-stop-session", id as u64))
                                .role(Role::Button)
                                .aria_label(tr_fmt("Stop session {title}", &[("title", &title)]))
                                .h(px(26.))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .rounded_md()
                                .bg(content(0.06))
                                .px(px(10.))
                                .text_size(px(12.))
                                .text_color(content(0.75))
                                .map(|d| {
                                    if busy {
                                        d.opacity(0.4)
                                    } else {
                                        d.tab_index(0)
                                            .focus_visible(crate::theme::focus_ring)
                                            .cursor_pointer()
                                            .hover(|s| s.bg(red(0.1)).text_color(rgb(RED)))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.diagnostics_stop_session(id, cx)
                                            }))
                                    }
                                })
                                .when(stopping_session, |d| {
                                    d.child(spinner(
                                        ("diagnostics-stop-session-spin", id as u64),
                                        "loader",
                                        12.,
                                    ))
                                })
                                .child(if stopping_session {
                                    tr("Stopping…")
                                } else {
                                    tr("Stop")
                                }),
                        )
                    }),
            )
            .child(
                div()
                    .id(("diagnostics-expand-session", id as u64))
                    .role(Role::Button)
                    .aria_expanded(expanded)
                    .tab_index(0)
                    .focus_visible(crate::theme::focus_ring)
                    .ml(px(34.))
                    .mt(px(4.))
                    .flex()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .text_size(px(11.))
                    .text_color(content(0.5))
                    .hover(|s| s.text_color(content(0.8)))
                    .child(icon(
                        if expanded {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        12.,
                    ))
                    .child(if rows.len() == 1 {
                        tr_fmt(
                            "{count} process · {memory} memory",
                            &[
                                ("count", &rows.len()),
                                ("memory", &resource_pressure::format_memory(memory)),
                            ],
                        )
                    } else {
                        tr_fmt(
                            "{count} processes · {memory} memory",
                            &[
                                ("count", &rows.len()),
                                ("memory", &resource_pressure::format_memory(memory)),
                            ],
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.diagnostics.expanded.remove(&id) {
                            this.diagnostics.expanded.insert(id);
                        }
                        cx.notify();
                    })),
            )
            .when(expanded, |d| {
                d.child(
                    div()
                        .ml(px(34.))
                        .mt_2()
                        .pl(px(10.))
                        .border_l_1()
                        .border_color(content(0.08))
                        .flex()
                        .flex_col()
                        .gap_2()
                        .children(rows.iter().map(|process| {
                            self.diagnostics_process_row(
                                process,
                                &title,
                                session.is_some(),
                                busy,
                                cx,
                            )
                        })),
                )
            })
            .into_any_element()
    }

    fn diagnostics_process_row(
        &self,
        process: &OwnedProcess,
        title: &SharedString,
        has_session: bool,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (pid, agent, session) = (process.pid, process.agent, process.session);
        let identity = process.identity.clone();
        let disabled = busy || (agent && !has_session);
        let stopping = self.diagnostics.stopping.as_deref() == Some(identity.as_str());
        div()
            .flex()
            .min_w_0()
            .items_center()
            .gap_2()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .truncate()
                            .font_family(crate::fonts::mono())
                            .text_size(px(11.))
                            .text_color(content(0.75))
                            .child(process.command.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(10.))
                            .text_color(content(0.45))
                            .child(format!(
                                "{:.0}% CPU · {} · PID {pid}",
                                process.cpu_percent,
                                resource_pressure::format_memory(process.memory_bytes)
                            )),
                    ),
            )
            .child(
                div()
                    .id(("diagnostics-stop-process", pid as u64))
                    .role(Role::Button)
                    .aria_label(if agent {
                        tr_fmt(
                            "Stop agent for {title} (PID {pid})",
                            &[("title", title), ("pid", &pid)],
                        )
                    } else {
                        tr_fmt(
                            "Stop build/tool for {title} (PID {pid})",
                            &[("title", title), ("pid", &pid)],
                        )
                    })
                    .flex_shrink_0()
                    .rounded_sm()
                    .px(px(6.))
                    .py_1()
                    .text_size(px(11.))
                    .text_color(content(0.55))
                    .map(|d| {
                        if disabled {
                            d.opacity(0.4)
                        } else {
                            d.tab_index(0)
                                .focus_visible(crate::theme::focus_ring)
                                .cursor_pointer()
                                .hover(|s| s.bg(red(0.1)).text_color(rgb(RED)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if agent {
                                        this.diagnostics_stop_session(session, cx);
                                    } else {
                                        this.diagnostics_stop_tool(pid, identity.clone(), cx);
                                    }
                                }))
                        }
                    })
                    .child(if stopping {
                        tr("Stopping…")
                    } else {
                        tr("Stop")
                    }),
            )
            .into_any_element()
    }

    fn diagnostics_logs_group(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let log_dir_display = app_log::log_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| tr("Unavailable").into());
        let has_log_dir = app_log::log_dir().is_some();

        let open_dir_btn = secondary_button(
            "diagnostics-open-log-dir",
            tr("Open log folder"),
            false,
            !has_log_dir,
        )
        .debug_selector(|| "diagnostics-open-log-dir".into())
        .child(icon("folder-open", 13.))
        .child(tr("Open log folder"))
        .when(has_log_dir, |d| {
            d.on_click(cx.listener(|this, _, _, cx| this.open_log_folder(cx)))
        })
        .into_any_element();

        let auto_scroll = self.diagnostics.auto_scroll;
        let scroll_btn = secondary_button(
            "diagnostics-toggle-autoscroll",
            if auto_scroll {
                tr("Pause auto-scroll")
            } else {
                tr("Resume auto-scroll")
            },
            false,
            false,
        )
        .child(icon(
            if auto_scroll {
                "queue-pause"
            } else {
                "queue-play"
            },
            12.,
        ))
        .child(if auto_scroll {
            tr("Pause")
        } else {
            tr("Resume")
        })
        .on_click(cx.listener(|this, _, _, cx| {
            this.diagnostics.auto_scroll = !this.diagnostics.auto_scroll;
            if this.diagnostics.auto_scroll {
                this.diagnostics.ensure_filtered_logs();
                if !this.diagnostics.filtered_log_indices.is_empty() {
                    this.diagnostics.log_list.scroll_to_end();
                }
            }
            cx.notify();
        }));

        let level_filter = self.segmented(
            "diagnostics-log-level",
            tr("Log level filter"),
            self.diagnostics.log_level.id(),
            &[
                ("all", tr("All")),
                ("warn", tr("Warn+")),
                ("error", tr("Error")),
            ],
            cx,
            |this, v, cx| {
                this.diagnostics.log_level = LogLevelFilter::from_id(v);
                this.diagnostics.ensure_filtered_logs();
                cx.notify();
            },
        );

        let filter_input = self.diagnostics.log_filter.clone();
        let toolbar = div()
            .px_4()
            .py_3()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(level_filter)
            .when_some(filter_input, |d, input| {
                d.child(
                    div()
                        .min_w(px(160.))
                        .flex_1()
                        .rounded_md()
                        .border_1()
                        .border_color(content(0.1))
                        .bg(content(0.03))
                        .px_2()
                        .py(px(3.))
                        .child(input),
                )
            })
            .child(scroll_btn)
            .into_any_element();

        self.diagnostics.ensure_filtered_logs();

        let log_list = if self.diagnostics.log_entries.is_empty() {
            div()
                .debug_selector(|| "diagnostics-logs-empty".into())
                .border_t_1()
                .border_color(content(0.07))
                .child(note(tr("No warnings or errors recorded in this session.")))
                .into_any_element()
        } else if self.diagnostics.filtered_log_indices.is_empty() {
            div()
                .border_t_1()
                .border_color(content(0.07))
                .child(note(tr("No log entries match the current filter.")))
                .into_any_element()
        } else {
            div()
                .id("diagnostics-log-list")
                .debug_selector(|| "diagnostics-log-list".into())
                .border_t_1()
                .border_color(content(0.07))
                .h(px(LOG_LIST_VIEWPORT_HEIGHT))
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .child(
                    list(
                        self.diagnostics.log_list.clone(),
                        cx.processor(|this, ix, _, _| this.render_diagnostics_log_row(ix)),
                    )
                    .size_full()
                    .px_3()
                    .py_2(),
                )
                .into_any_element()
        };

        let path_footer = div()
            .px_4()
            .py_2()
            .border_t_1()
            .border_color(content(0.07))
            .flex()
            .items_center()
            .gap_2()
            .text_size(px(11.))
            .text_color(content(0.45))
            .child(tr("Log directory:"))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .font_family(crate::fonts::mono())
                    .text_color(content(0.65))
                    .child(log_dir_display),
            )
            .into_any_element();

        self.group(
            Some("diagnostics-logs"),
            false,
            tr("Recent logs & errors"),
            Some(
                tr("In-memory ring buffer of recent warnings, errors, and platform window logs (up to 1,000 entries).")
                    .into(),
            ),
            Some(open_dir_btn),
            vec![toolbar, log_list, path_footer],
        )
    }

    fn render_diagnostics_log_row(&mut self, ix: usize) -> AnyElement {
        let Some(&entry_ix) = self.diagnostics.filtered_log_indices.get(ix) else {
            return div().into_any_element();
        };
        let Some(entry) = self.diagnostics.log_entries.get(entry_ix) else {
            return div().into_any_element();
        };
        #[cfg(test)]
        {
            self.diagnostics.rendered_log_row_count += 1;
        }
        div()
            .w_full()
            .min_w_0()
            .when(ix > 0, |d| d.pt(px(4.)))
            .child(render_log_entry(entry))
            .into_any_element()
    }

    fn diagnostics_profiling_group(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let frame_path = frame_log::active_path();
        let memory_path = memory_log::active_path();

        let frame_desc = match &frame_path {
            Some(path) => tr_fmt(
                "Writing frame timings to {path}",
                &[("path", &path.display())],
            ),
            None => {
                tr("Set NATSU_FRAME_LOG=1 on launch or start logging for this session.").to_owned()
            }
        };
        let frame_control = if frame_path.is_some() {
            status_badge(tr("Active"), EMERALD)
        } else {
            secondary_button(
                "diagnostics-enable-frame-log",
                tr("Start logging"),
                false,
                false,
            )
            .child(tr("Start logging"))
            .on_click(cx.listener(|_, _, _, cx| {
                let _ = frame_log::enable_now(cx);
                cx.notify();
            }))
            .into_any_element()
        };

        let memory_desc = match &memory_path {
            Some(path) => tr_fmt(
                "Writing memory samples to {path}",
                &[("path", &path.display())],
            ),
            None => tr(
                "Set NATSU_MEMORY_LOG=1 on launch, start logging, or capture a one-time snapshot.",
            )
            .to_owned(),
        };
        let mut memory_controls = vec![
            secondary_button(
                "diagnostics-capture-memory",
                tr("Capture snapshot"),
                false,
                false,
            )
            .child(tr("Capture snapshot"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.diagnostics.memory_snapshot = Some(memory_log::snapshot_line());
                cx.notify();
            }))
            .into_any_element(),
        ];
        if memory_path.is_some() {
            memory_controls.push(status_badge(tr("Active"), EMERALD));
        } else {
            memory_controls.push(
                secondary_button(
                    "diagnostics-enable-memory-log",
                    tr("Start logging"),
                    false,
                    false,
                )
                .child(tr("Start logging"))
                .on_click(cx.listener(|_, _, _, cx| {
                    let _ = memory_log::enable_now(cx);
                    cx.notify();
                }))
                .into_any_element(),
            );
        }

        let mut rows = vec![
            self.row(
                None,
                true,
                "NATSU_FRAME_LOG",
                Some(frame_desc.into()),
                vec![frame_control],
            ),
            self.row(
                None,
                false,
                "NATSU_MEMORY_LOG",
                Some(memory_desc.into()),
                memory_controls,
            ),
        ];
        if let Some(snapshot) = &self.diagnostics.memory_snapshot {
            rows.push(
                div()
                    .px_4()
                    .py_2()
                    .border_t_1()
                    .border_color(content(0.07))
                    .font_family(crate::fonts::mono())
                    .text_size(px(11.))
                    .text_color(content(0.7))
                    .child(snapshot.clone())
                    .into_any_element(),
            );
        }

        self.group(
            Some("diagnostics-profiling"),
            false,
            tr("Performance profiling"),
            Some(tr("Advanced frame and memory readouts written to the app log directory.").into()),
            None,
            rows,
        )
    }
}

fn metric_tile(label: &'static str, value: String) -> AnyElement {
    div()
        .rounded_lg()
        .bg(content(0.03))
        .border_1()
        .border_color(content(0.06))
        .px_3()
        .py_2()
        .child(
            div()
                .text_size(px(11.))
                .text_color(content(0.45))
                .child(label),
        )
        .child(
            div()
                .mt(px(2.))
                .truncate()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(content(1.))
                .child(value),
        )
        .into_any_element()
}

fn status_badge(label: &'static str, color: u32) -> AnyElement {
    div()
        .rounded_full()
        .bg(content(0.05))
        .px_2()
        .py(px(2.))
        .flex()
        .items_center()
        .gap(px(5.))
        .text_size(px(11.))
        .text_color(rgb(color))
        .child(div().size(px(6.)).rounded_full().bg(rgb(color)))
        .child(label)
        .into_any_element()
}

fn readonly_work_row(
    id: (&'static str, usize),
    kind: &'static str,
    title: &str,
    memory: &str,
    bordered: bool,
) -> AnyElement {
    div()
        .id(id)
        .role(Role::ListItem)
        .px_4()
        .py_2()
        .when(bordered, |d| d.border_t_1().border_color(content(0.07)))
        .flex()
        .items_center()
        .gap_2()
        .text_size(px(12.))
        .child(div().flex_shrink_0().text_color(content(0.55)).child(kind))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(content(0.85))
                .child(title.to_owned()),
        )
        .when(!memory.is_empty(), |d| {
            d.child(
                div()
                    .flex_shrink_0()
                    .text_color(content(0.55))
                    .child(memory.to_owned()),
            )
        })
        .into_any_element()
}

fn render_log_entry(entry: &PreparedLogEntry) -> AnyElement {
    let (badge_color, level_label): (gpui::Hsla, &'static str) = match entry.level {
        log::Level::Error => (rgb(RED).into(), "ERROR"),
        log::Level::Warn => (rgb(AMBER).into(), "WARN"),
        log::Level::Info => (rgb(SKY).into(), "INFO"),
        log::Level::Debug => (content(0.55), "DEBUG"),
        log::Level::Trace => (content(0.4), "TRACE"),
    };
    div()
        .id(("diagnostics-log-row", entry.seq))
        .w_full()
        .min_w_0()
        .flex()
        .items_start()
        .gap_2()
        .rounded_sm()
        .px_2()
        .py(px(3.))
        .hover(|s| s.bg(content(0.04)))
        .font_family(crate::fonts::mono())
        .text_size(px(11.))
        .line_height(px(16.))
        .child(
            div()
                .flex_shrink_0()
                .text_color(content(0.4))
                .child(entry.timestamp.clone()),
        )
        .child(
            div()
                .w(px(40.))
                .flex_shrink_0()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(badge_color)
                .child(level_label),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .text_color(content(0.85))
                .child(entry.formatted.clone()),
        )
        .into_any_element()
}

#[cfg(test)]
pub(super) fn filter_log_entries<'a>(
    entries: &'a [LogEntry],
    level: LogLevelFilter,
    query: &str,
) -> Vec<&'a LogEntry> {
    let needle = query.trim().to_lowercase();
    entries
        .iter()
        .filter(|entry| {
            level.matches(entry.level)
                && (needle.is_empty()
                    || entry.message.to_lowercase().contains(&needle)
                    || entry.target.to_lowercase().contains(&needle))
        })
        .collect()
}

// Unix ps supplies untrusted argv. Only emit static names, even for argv[0].
fn process_label(command: &str) -> &'static str {
    let name = command
        .split_ascii_whitespace()
        .next()
        .unwrap_or_default()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    [
        "claude",
        "codex",
        "node",
        "python",
        "python3",
        "git",
        "bash",
        "sh",
        "pwsh",
        "powershell",
        "cmd",
        "agy",
        "dsh",
        "grok",
        "opencode",
        "rg",
        "cargo",
        "rustc",
        "bun",
        "pi",
        "omp",
        "fx",
        "hermes",
        "devin",
        "cursor-agent",
    ]
    .into_iter()
    .find(|&known| known == name)
    .unwrap_or("other")
}

pub(super) fn build_summary(
    version: &str,
    history: Option<&ResourceHistory>,
    latest_memory: Option<LatestMemory>,
    processes: &[OwnedProcess],
    parked: &[OwnedProcess],
    terminal_count: usize,
) -> String {
    let mut lines = Vec::new();
    let profile = if cfg!(debug_assertions) {
        "dev"
    } else {
        "release"
    };
    lines.push("Natsu Diagnostics Summary".to_owned());
    lines.push(format!(
        "App: {version} ({profile}) · OS: {}/{}",
        std::env::consts::OS,
        std::env::consts::ARCH
    ));

    lines.push(String::new());
    lines.push("## Resources".to_owned());
    if let Some(h) = history {
        lines.push(format!(
            "Pressure: {}",
            if h.active { "active" } else { "normal" }
        ));
        if let Some(last) = h.samples.last() {
            let cpu = last
                .cpu_percent
                .map_or_else(|| "n/a".into(), |c| format!("{c:.1}%"));
            let mem = LatestMemory(last.memory).label();
            let mem = if mem.is_empty() { "n/a".into() } else { mem };
            lines.push(format!(
                "Latest: CPU {cpu} · Memory {mem} · UI stall {:.1}% ({} samples)",
                last.stall_share * 100.,
                h.samples.len()
            ));
        }
    } else if let Some(mem) = latest_memory {
        lines.push(format!("Memory: {}", mem.label()));
    } else {
        lines.push("No resource samples yet.".to_owned());
    }

    lines.push(String::new());
    lines.push("## Managed Processes".to_owned());
    lines.push(format!(
        "Active: {} · Idle CLIs: {} · Terminals: {terminal_count}",
        processes.len(),
        parked.len()
    ));
    for p in processes {
        let kind = if p.agent { "agent" } else { "tool" };
        lines.push(format!(
            "- [{kind}] session={} pid={} cpu={:.0}% mem={} name={}",
            p.session,
            p.pid,
            p.cpu_percent,
            resource_pressure::format_memory(p.memory_bytes),
            process_label(&p.command)
        ));
    }
    for p in parked {
        lines.push(format!(
            "- [idle-cli] session={} pid={} mem={} name={}",
            p.session,
            p.pid,
            resource_pressure::format_memory(p.memory_bytes),
            process_label(&p.command)
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{Preferences, SettingsContext};
    use gpui::{
        Bounds, TestAppContext, VisualTestContext, WindowBounds, WindowOptions, point, size,
    };

    #[test]
    fn summary_excludes_untrusted_text() {
        let history = ResourceHistory {
            samples: vec![ResourceSample {
                timestamp_secs: 1,
                cpu_percent: Some(24.5),
                memory: resources::MemoryUsage {
                    physical_percent: Some(52),
                    commit_percent: None,
                    kernel_pressure: None,
                },
                stall_share: 0.012,
                pressure_active: false,
            }],
            active: false,
            reasons: Vec::new(),
        };
        let processes = vec![OwnedProcess {
            pid: 4242,
            identity: "4242:1".into(),
            session: 7,
            command: "/Users/alice/bin/claude --api-key fixture1 https://example.invalid/?access_token=fixture2 bearer fixture3 API_KEY=fixture4".into(),
            cpu_percent: 12.0,
            memory_bytes: 128 * 1024 * 1024,
            agent: true,
        }];

        let summary = build_summary("1.2.3", Some(&history), None, &processes, &processes, 1);
        assert!(summary.contains("App: 1.2.3"));
        assert!(summary.contains("Pressure: normal"));
        assert!(summary.contains("pid=4242"));
        assert!(summary.contains("name=claude"));
        assert!(!summary.contains("fixture"));
        assert_eq!(process_label("API_KEY=fixture node"), "other");
        assert!(!summary.contains("alice"));
    }

    #[test]
    fn filter_log_entries_applies_level_and_keyword() {
        let entries = vec![
            LogEntry {
                seq: 1,
                timestamp: "t1".into(),
                level: log::Level::Info,
                target: "gpui_linux::window".into(),
                message: "GPU ready".into(),
            },
            LogEntry {
                seq: 2,
                timestamp: "t2".into(),
                level: log::Level::Warn,
                target: "natsu_gpui::mcp".into(),
                message: "MCP slow startup".into(),
            },
            LogEntry {
                seq: 3,
                timestamp: "t3".into(),
                level: log::Level::Error,
                target: "natsu_gpui::mcp".into(),
                message: "MCP crashed".into(),
            },
        ];
        assert_eq!(
            filter_log_entries(&entries, LogLevelFilter::All, "").len(),
            3
        );
        assert_eq!(
            filter_log_entries(&entries, LogLevelFilter::WarnPlus, "").len(),
            2
        );
        assert_eq!(
            filter_log_entries(&entries, LogLevelFilter::ErrorOnly, "").len(),
            1
        );
        assert_eq!(
            filter_log_entries(&entries, LogLevelFilter::WarnPlus, "crashed").len(),
            1
        );
    }

    #[gpui::test]
    fn diagnostics_page_renders_empty_states_and_stops_polling_when_left(cx: &mut TestAppContext) {
        app_log::clear_for_test();
        let window = cx.update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(1200.), px(800.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| {
                    cx.new(|cx| {
                        let mut view = SettingsView::new(
                            Section::Diagnostics,
                            Preferences::default(),
                            SettingsContext::default(),
                            cx,
                        );
                        view.discovery_task = None;
                        view.discovery_loading = false;
                        view
                    })
                },
            )
            .unwrap()
        });
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();

        assert!(visual.debug_bounds("diagnostics-copy-summary").is_some());
        assert!(visual.debug_bounds("diagnostics-open-log-dir").is_some());
        assert!(visual.debug_bounds("diagnostics-logs-empty").is_some());

        window
            .update(visual, |view, _, cx| {
                assert!(view.diagnostics.process_poll.is_some());
                assert!(view.diagnostics.log_poll.is_some());

                // Record a log entry and verify live sync + copy summary to clipboard.
                app_log::record_for_test(
                    log::Level::Error,
                    "natsu_gpui::mcp",
                    "Failed starting /Users/alice/mcp-server https://example.invalid/?access_token=fixture1 bearer fixture2 --api-key fixture3 API_KEY=fixture4",
                );
                assert!(view.sync_diagnostics_logs());
                view.copy_diagnostics_summary(cx);
                let preview = view.diagnostics.preview.clone().unwrap();
                assert!(!view.diagnostics.copied);
                view.copy_diagnostics_summary(cx);
                assert!(view.diagnostics.copied);
                let copied = cx
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .expect("summary copied to clipboard");
                assert!(copied.contains("Natsu Diagnostics Summary"));
                assert_eq!(copied, preview);
                assert!(!copied.contains("Failed starting"));
                assert!(!copied.contains("alice"));
                assert!(!copied.contains("fixture"));

                view.select_section(Section::General, cx);
                assert!(view.diagnostics.process_poll.is_none());
                assert!(view.diagnostics.log_poll.is_none());
            })
            .unwrap();
        app_log::clear_for_test();
    }

    fn open_diagnostics_window(cx: &mut TestAppContext) -> gpui::WindowHandle<SettingsView> {
        cx.update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(1200.), px(800.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| {
                    cx.new(|cx| {
                        let mut view = SettingsView::new(
                            Section::Diagnostics,
                            Preferences::default(),
                            SettingsContext::default(),
                            cx,
                        );
                        view.discovery_task = None;
                        view.discovery_loading = false;
                        view
                    })
                },
            )
            .unwrap()
        })
    }

    #[test]
    fn diagnostics_log_filter_cache_hits_and_invalidates_on_key_change() {
        let mut state = DiagnosticsState::default();
        let initial = vec![
            LogEntry {
                seq: 1,
                timestamp: "t1".into(),
                level: log::Level::Info,
                target: "gpui_linux::window".into(),
                message: "GPU ready".into(),
            },
            LogEntry {
                seq: 2,
                timestamp: "t2".into(),
                level: log::Level::Warn,
                target: "natsu_gpui::mcp".into(),
                message: "MCP slow startup".into(),
            },
            LogEntry {
                seq: 3,
                timestamp: "t3".into(),
                level: log::Level::Error,
                target: "natsu_gpui::mcp".into(),
                message: "MCP crashed".into(),
            },
        ];

        state.log_revision = 1;
        state.sync_prepared_entries(initial.clone());
        assert!(state.ensure_filtered_logs());
        assert_eq!(state.filter_recompute_count, 1);
        assert_eq!(state.filtered_log_indices, vec![0, 1, 2]);
        assert_eq!(state.log_list.item_count(), 3);

        // Cache hit when (log_revision, log_level, log_query) are unchanged.
        assert!(!state.ensure_filtered_logs());
        assert_eq!(state.filter_recompute_count, 1);

        // Level change invalidates cache.
        state.log_level = LogLevelFilter::WarnPlus;
        assert!(state.ensure_filtered_logs());
        assert_eq!(state.filter_recompute_count, 2);
        assert_eq!(state.filtered_log_indices, vec![1, 2]);
        assert_eq!(state.log_list.item_count(), 2);
        assert!(!state.ensure_filtered_logs());
        assert_eq!(state.filter_recompute_count, 2);

        // Mixed-case query matches pre-lowercased fields.
        state.log_query = "  CRASHED ".into();
        assert!(state.ensure_filtered_logs());
        assert_eq!(state.filter_recompute_count, 3);
        assert_eq!(state.filtered_log_indices, vec![2]);
        assert_eq!(state.log_list.item_count(), 1);

        // Clearing query invalidates cache and restores matches.
        state.log_query.clear();
        assert!(state.ensure_filtered_logs());
        assert_eq!(state.filter_recompute_count, 4);
        assert_eq!(state.filtered_log_indices, vec![1, 2]);
        assert_eq!(state.log_list.item_count(), 2);

        // Ring-buffer eviction from front + new tail append reuses overlapping entries.
        let mut next = initial[1..].to_vec();
        next.push(LogEntry {
            seq: 4,
            timestamp: "t4".into(),
            level: log::Level::Error,
            target: "natsu_gpui::runtime".into(),
            message: "Worker exited".into(),
        });
        state.log_revision = 2;
        state.sync_prepared_entries(next);
        assert!(state.ensure_filtered_logs());
        assert_eq!(state.filter_recompute_count, 5);
        assert_eq!(state.filtered_log_seqs, vec![2, 3, 4]);
        assert_eq!(state.log_list.item_count(), 3);
    }

    #[gpui::test]
    fn diagnostics_log_list_virtualizes_large_buffer_and_skips_refilter_on_unrelated_redraw(
        cx: &mut TestAppContext,
    ) {
        app_log::clear_for_test();
        for i in 0..app_log::MAX_MEMORY_ENTRIES {
            let level = match i % 3 {
                0 => log::Level::Info,
                1 => log::Level::Warn,
                _ => log::Level::Error,
            };
            app_log::record_for_test(
                level,
                "natsu_gpui::diagnostics_test",
                &format!("Log message #{i} for virtualization verification"),
            );
        }

        let window = open_diagnostics_window(cx);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();

        let list_bounds = visual
            .debug_bounds("diagnostics-log-list")
            .expect("diagnostics-log-list should be rendered");
        assert_eq!(list_bounds.size.height, px(LOG_LIST_VIEWPORT_HEIGHT));

        let recomputes_after_initial = window
            .update(visual, |view, _, cx| {
                assert_eq!(
                    view.diagnostics.log_entries.len(),
                    app_log::MAX_MEMORY_ENTRIES
                );
                assert_eq!(
                    view.diagnostics.filtered_log_indices.len(),
                    app_log::MAX_MEMORY_ENTRIES
                );
                assert_eq!(
                    view.diagnostics.log_list.item_count(),
                    app_log::MAX_MEMORY_ENTRIES
                );
                assert!(
                    view.diagnostics.log_list.logical_scroll_top().item_ix > 900,
                    "auto-scroll should position list near the end"
                );
                let recomputes = view.diagnostics.filter_recompute_count;
                // Simulate unrelated redraw (e.g., 3s process poll calling cx.notify()).
                view.diagnostics.rendered_log_row_count = 0;
                cx.notify();
                recomputes
            })
            .unwrap();

        visual.run_until_parked();

        window
            .update(visual, |view, _, _| {
                assert_eq!(
                    view.diagnostics.filter_recompute_count, recomputes_after_initial,
                    "unrelated redraw must not recompute filtered log cache"
                );
                assert!(
                    view.diagnostics.rendered_log_row_count > 0
                        && view.diagnostics.rendered_log_row_count <= 40,
                    "virtualized list should render only visible + overdraw rows, got {}",
                    view.diagnostics.rendered_log_row_count
                );
            })
            .unwrap();

        app_log::clear_for_test();
    }

    #[gpui::test]
    fn diagnostics_log_list_preserves_scroll_when_paused_and_resumes_to_bottom(
        cx: &mut TestAppContext,
    ) {
        app_log::clear_for_test();
        for i in 0..app_log::MAX_MEMORY_ENTRIES {
            app_log::record_for_test(
                log::Level::Warn,
                "natsu_gpui::scroll_test",
                &format!("Entry #{i}"),
            );
        }

        let window = open_diagnostics_window(cx);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();

        let pinned_seq = window
            .update(visual, |view, _, cx| {
                view.diagnostics.auto_scroll = false;
                view.diagnostics.log_list.scroll_to(gpui::ListOffset {
                    item_ix: 200,
                    offset_in_item: px(0.),
                });
                let seq = view.diagnostics.filtered_log_seqs[200];
                cx.notify();
                seq
            })
            .unwrap();
        visual.run_until_parked();

        // Append 5 new logs, evicting 5 from the front of the 1,000-entry ring buffer.
        for i in 0..5 {
            app_log::record_for_test(
                log::Level::Error,
                "natsu_gpui::scroll_test",
                &format!("New entry #{i}"),
            );
        }

        window
            .update(visual, |view, _, cx| {
                assert!(view.sync_diagnostics_logs());
                assert_eq!(
                    view.diagnostics.log_list.item_count(),
                    app_log::MAX_MEMORY_ENTRIES
                );
                let scroll_top = view.diagnostics.log_list.logical_scroll_top();
                assert_eq!(
                    scroll_top.item_ix, 195,
                    "paused scroll position should shift cleanly with front eviction instead of jumping to bottom"
                );
                assert_eq!(view.diagnostics.filtered_log_seqs[scroll_top.item_ix], pinned_seq);

                // Resume auto-scroll and verify immediate jump to bottom.
                view.diagnostics.auto_scroll = true;
                view.diagnostics.log_list.scroll_to_end();
                cx.notify();
            })
            .unwrap();
        visual.run_until_parked();

        window
            .update(visual, |view, _, _| {
                assert!(
                    view.diagnostics.log_list.logical_scroll_top().item_ix > 900,
                    "resuming auto-scroll should immediately scroll to the bottom"
                );
            })
            .unwrap();

        app_log::clear_for_test();
    }

    #[gpui::test]
    fn diagnostics_log_list_wraps_long_messages_across_multiple_lines(cx: &mut TestAppContext) {
        app_log::clear_for_test();
        app_log::record_for_test(log::Level::Info, "natsu_gpui::wrap", "short line");
        let long_msg = "long diagnostic stack trace segment ".repeat(20);
        app_log::record_for_test(log::Level::Error, "natsu_gpui::wrap", &long_msg);

        let window = open_diagnostics_window(cx);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();

        window
            .update(visual, |view, _, _| {
                let short_bounds = view
                    .diagnostics
                    .log_list
                    .bounds_for_item(0)
                    .expect("short log row should be laid out");
                let long_bounds = view
                    .diagnostics
                    .log_list
                    .bounds_for_item(1)
                    .expect("long log row should be laid out");
                assert!(
                    long_bounds.size.height > short_bounds.size.height,
                    "long log message should wrap across multiple lines ({:?} vs {:?})",
                    long_bounds.size.height,
                    short_bounds.size.height
                );
            })
            .unwrap();

        app_log::clear_for_test();
    }
}
