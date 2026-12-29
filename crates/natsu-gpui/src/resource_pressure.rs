// ResourcePressureNotice.tsx: a footer chip while the machine is under
// pressure, opening the running work Natsu owns so it can be stopped.
use crate::{popover::AnchorSlot, right_panel::spinner, theme::*};
use gpui::{
    AnyElement, Context, EventEmitter, FocusHandle, FontWeight, Role, ScrollHandle, SharedString,
    Task, Window, div, prelude::*, px, rgb,
};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::resources::{self, OwnedProcess, Pressure, Sample};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const TICK: Duration = Duration::from_millis(500);
const POLL: Duration = Duration::from_secs(3);
pub(crate) const MAX_HISTORY: usize = 60;
const AMBER: u32 = 0xfbbf24;
const EMERALD: u32 = 0x10b981;
const RED: u32 = 0xf87171;

/// A single bounded resource sample kept for Settings → Diagnostics.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ResourceSample {
    pub(crate) timestamp_secs: u64,
    pub(crate) cpu_percent: Option<f64>,
    pub(crate) memory: resources::MemoryUsage,
    pub(crate) stall_share: f64,
    pub(crate) pressure_active: bool,
}

/// Recent resource samples and current pressure state published for Settings → Diagnostics.
#[derive(Clone, Debug, Default)]
pub(crate) struct ResourceHistory {
    pub(crate) samples: Vec<ResourceSample>,
    pub(crate) active: bool,
    pub(crate) reasons: Vec<resources::Reason>,
}
impl gpui::Global for ResourceHistory {}

/// What the dialog shows for a session that owns running work.
pub(crate) struct SessionInfo {
    pub(crate) title: SharedString,
    pub(crate) provider: String,
}

/// Native turns run one provider process each; stopping it is stopping the turn.
#[derive(Clone)]
pub(crate) struct StopSession(pub(crate) i64);

/// Publish the existing sample to the board; no OS probes during rendering.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct LatestMemory(pub(crate) resources::MemoryUsage);
impl gpui::Global for LatestMemory {}
impl LatestMemory {
    pub(crate) fn high(self) -> bool {
        self.0.pressure().is_some_and(|level| level >= 2)
    }

    pub(crate) fn label(self) -> String {
        let mut parts = Vec::new();
        if let Some(ram) = self.0.physical_percent {
            parts.push(tr_fmt("RAM {n}%", &[("n", &ram)]));
        }
        if let Some(commit) = self.0.commit_percent {
            parts.push(tr_fmt("Commit {n}%", &[("n", &commit)]));
        }
        if let Some(level) = self.0.kernel_pressure {
            parts.push(
                match level {
                    0 | 1 => tr("Normal memory pressure"),
                    2 => tr("High memory pressure"),
                    _ => tr("Critical memory pressure"),
                }
                .to_owned(),
            );
        }
        parts.join(" · ")
    }
}

#[derive(Clone)]
pub(crate) enum MemoryNotice {
    High(String),
    Recovered,
}

/// Background throttling is expected and must never be counted as UI stalls.
fn stall_sample(focused: bool, working: bool, stalls: f64) -> Option<f64> {
    if focused {
        Some(stalls)
    } else if working {
        Some(0.)
    } else {
        None
    }
}

pub(crate) struct ResourceMonitor {
    memory_pressure: Pressure,
    memory_announced: bool,
    pressure: Pressure,
    history: VecDeque<ResourceSample>,
    open: bool,
    classic: bool,
    processes: Vec<OwnedProcess>,
    parked: Vec<OwnedProcess>,
    loading: bool,
    error: Option<String>,
    stop_error: Option<String>,
    stopping: Option<String>,
    expanded: HashSet<i64>,
    trigger: FocusHandle,
    dialog: FocusHandle,
    previous_focus: Option<FocusHandle>,
    bounds: AnchorSlot,
    scroll: ScrollHandle,
    _sampler: Option<Task<()>>,
    refresh: Option<Task<()>>,
}
impl EventEmitter<StopSession> for ResourceMonitor {}
impl EventEmitter<MemoryNotice> for ResourceMonitor {}
impl ResourceMonitor {
    pub(crate) fn new(
        activity: impl Fn(&gpui::App) -> (bool, bool) + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        // Tests drive `observe` directly rather than the machine's load.
        let sampler = (!cfg!(test)).then(|| {
            cx.spawn(async move |this, cx| {
                let mut last_tick = Instant::now();
                let mut last_poll = last_tick;
                let mut stalls = Duration::ZERO;
                let mut was_focused = false;
                let mut notice_pending = false;
                loop {
                    cx.background_executor().timer(TICK).await;
                    let now = Instant::now();
                    let late = now
                        .saturating_duration_since(last_tick)
                        .saturating_sub(TICK);
                    last_tick = now;
                    if late > Duration::from_millis(100) {
                        stalls += late;
                    }
                    let elapsed = now.duration_since(last_poll);
                    if elapsed < POLL {
                        continue;
                    }
                    let stall_share = (stalls.as_secs_f64() / elapsed.as_secs_f64()).min(1.);
                    stalls = Duration::ZERO;
                    last_poll = now;
                    // Use the workspace window's own activation state, the
                    // same signal the system notification policy consumes.
                    let (focused, working) = cx.update(|cx| activity(cx));
                    let stall_share = if was_focused { stall_share } else { 0. };
                    was_focused = focused;
                    // Finish withdrawing a notification even if the last
                    // background job just ended and the app is still hidden.
                    let Some(stall_share) =
                        stall_sample(focused, working || notice_pending, stall_share)
                    else {
                        if this
                            .update(cx, |this, _| {
                                this.pressure.pause();
                                this.memory_pressure.pause();
                            })
                            .is_err()
                        {
                            break;
                        }
                        continue;
                    };
                    let usage = cx
                        .background_executor()
                        .spawn(async { resources::usage() })
                        .await;
                    last_tick = Instant::now();
                    let sample = Sample { usage, stall_share };
                    let Ok(pending) = this.update(cx, |this, cx| {
                        this.observe(sample, now, !focused, cx);
                        this.memory_announced
                    }) else {
                        break;
                    };
                    notice_pending = pending;
                }
            })
        });
        Self {
            memory_pressure: Pressure::default(),
            memory_announced: false,
            pressure: Pressure::default(),
            history: VecDeque::with_capacity(MAX_HISTORY),
            open: false,
            classic: false,
            processes: Vec::new(),
            parked: Vec::new(),
            loading: false,
            error: None,
            stop_error: None,
            stopping: None,
            expanded: HashSet::new(),
            trigger: cx.focus_handle(),
            dialog: cx.focus_handle(),
            previous_focus: None,
            bounds: AnchorSlot::default(),
            scroll: ScrollHandle::new(),
            _sampler: sampler,
            refresh: None,
        }
    }
    fn observe(&mut self, sample: Sample, now: Instant, background: bool, cx: &mut Context<Self>) {
        let memory = LatestMemory(sample.usage.memory);
        let changed = cx.try_global::<LatestMemory>() != Some(&memory);
        if changed {
            cx.set_global(memory);
        }
        // CPU load must neither consume the memory notification cooldown
        // nor keep a recovered memory warning on the desktop.
        self.memory_pressure.sample(
            Sample {
                usage: resources::Usage {
                    memory: memory.0,
                    cpu_percent: None,
                },
                stall_share: 0.,
            },
            now,
        );
        let before = (self.pressure.active, self.pressure.reasons.clone());
        self.pressure.sample(sample, now);
        let timestamp_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        if self.history.len() >= MAX_HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(ResourceSample {
            timestamp_secs,
            cpu_percent: sample.usage.cpu_percent,
            memory: sample.usage.memory,
            stall_share: sample.stall_share,
            pressure_active: self.pressure.active,
        });
        cx.set_global(ResourceHistory {
            samples: self.history.iter().copied().collect(),
            active: self.pressure.active,
            reasons: self.pressure.reasons.clone(),
        });
        // Enter only on sustained memory pressure, even if CPU alone had
        // already enabled the chip. Never issue a StopSession automatically.
        if background && self.memory_pressure.active && memory.high() && !self.memory_announced {
            self.memory_announced = true;
            cx.emit(MemoryNotice::High(memory.label()));
        } else if !self.memory_pressure.active && self.memory_announced {
            self.memory_announced = false;
            cx.emit(MemoryNotice::Recovered);
        }
        if changed && self.pressure.active
            || before != (self.pressure.active, self.pressure.reasons.clone())
        {
            cx.notify();
        }
    }
    #[cfg(test)]
    pub(crate) fn saturate(&mut self, cx: &mut Context<Self>) {
        let high = Sample {
            usage: resources::Usage {
                cpu_percent: Some(97.),
                memory: resources::MemoryUsage {
                    kernel_pressure: Some(4),
                    ..Default::default()
                },
            },
            stall_share: 0.,
        };
        let start = Instant::now();
        for s in 0..3 {
            self.observe(high, start + Duration::from_secs(s * 3), false, cx);
        }
    }
    pub(crate) fn set_classic(&mut self, classic: bool, cx: &mut Context<Self>) {
        if self.classic != classic {
            self.classic = classic;
            cx.notify();
        }
    }
    /// The chip shows only under pressure; the dialog stays until closed.
    pub(crate) fn chip_shown(&self) -> bool {
        self.pressure.active
    }
    pub(crate) fn is_open(&self) -> bool {
        self.open
    }
    pub(crate) fn measured_height(&self) -> Option<f32> {
        self.bounds.get().map(|b| b.size.height.as_f32())
    }
    fn reasons(&self) -> String {
        self.pressure
            .reasons
            .iter()
            .map(|r| match r {
                resources::Reason::Cpu => tr("High CPU usage"),
                resources::Reason::Memory => tr("Low available memory"),
                resources::Reason::Stalls => tr("Slow response"),
            })
            .collect::<Vec<_>>()
            .join(" · ")
    }
    pub(crate) fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            return;
        }
        self.previous_focus = window.focused(cx).filter(|f| *f != self.trigger);
        self.open = true;
        self.loading = true;
        self.error = None;
        self.stop_error = None;
        window.focus(&self.dialog, cx);
        self.refresh(cx);
        cx.notify();
    }
    pub(crate) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.open = false;
        self.refresh = None;
        self.processes.clear();
        self.parked.clear();
        self.expanded.clear();
        let focus = self.previous_focus.take();
        if self.pressure.active {
            window.focus(focus.as_ref().unwrap_or(&self.trigger), cx);
        } else if let Some(focus) = focus {
            window.focus(&focus, cx);
        }
        cx.notify();
    }
    /// Lists owned processes now, then every 3s while the dialog is open.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refresh = Some(cx.spawn(async move |this, cx| {
            loop {
                let rows = cx
                    .background_executor()
                    .spawn(async { resources::running_work() })
                    .await;
                if this
                    .update(cx, |this, cx| {
                        this.loading = false;
                        this.stopping = None;
                        match rows {
                            Ok(rows) => {
                                this.processes = stable_order(&this.processes, rows.active);
                                this.parked = stable_order(&this.parked, rows.parked);
                                this.error = None;
                            }
                            Err(error) => this.error = Some(error),
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(POLL).await;
            }
        }));
    }
    fn stop_session(&mut self, id: i64, cx: &mut Context<Self>) {
        self.stop_error = None;
        self.stopping = Some(format!("session:{id}"));
        cx.emit(StopSession(id));
        self.refresh(cx);
        cx.notify();
    }
    fn stop_tool(&mut self, pid: u32, identity: String, cx: &mut Context<Self>) {
        self.stop_error = None;
        self.stopping = Some(identity.clone());
        // A user's stop request must not wait behind the next listing.
        let work = cx
            .background_executor()
            .spawn(async move { resources::stop_tool(pid, &identity) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = result {
                    this.stopping = None;
                    this.stop_error = Some(error);
                }
                this.refresh(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The dialog body, inside the shell's modal surface.
    pub(crate) fn dialog(
        &mut self,
        sessions: &HashMap<i64, SessionInfo>,
        terminals: &[String],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = self.pressure.active;
        let mut reasons = self.reasons();
        if let Some(memory) = cx.try_global::<LatestMemory>().filter(|m| m.high()) {
            reasons.push_str(&format!(" · {}", memory.label()));
        }
        let mut groups: Vec<(i64, Vec<&OwnedProcess>)> = Vec::new();
        for process in &self.processes {
            match groups.iter_mut().find(|(id, _)| *id == process.session) {
                Some((_, rows)) => rows.push(process),
                None => groups.push((process.session, vec![process])),
            }
        }
        let empty = groups.is_empty() && self.parked.is_empty() && terminals.is_empty();
        let busy = self.stopping.is_some();
        let list_height = 320f32.min(window.viewport_size().height.as_f32() * 0.45);
        let error_line = |id: &'static str, text: &'static str| {
            div()
                .id(id)
                .role(Role::Alert)
                .mt_3()
                .text_size(px(12.))
                .text_color(rgb(RED))
                .child(text)
        };
        div()
            .id("resource-dialog")
            .debug_selector(|| "resource-dialog".into())
            .role(Role::Dialog)
            .aria_label(tr("Running work"))
            .track_focus(&self.dialog)
            .relative()
            .flex()
            .flex_col()
            .text_color(content(1.))
            .child(self.bounds.layout_probe())
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close(window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            // Modal.tsx's header.
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_start()
                    .gap_2()
                    .px_4()
                    .pt_3()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .pt(px(2.))
                            .text_size(px(16.))
                            .line_height(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr("Running work")),
                    )
                    .child(
                        icon_button("close-running-work", tr("Close"), "close")
                            .size(px(28.))
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    ),
            )
            .child(
                div()
                    .p_4()
                    .text_size(px(13.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(10.))
                            .rounded_lg()
                            .bg(content(0.04))
                            .px_3()
                            .py(px(10.))
                            .child(
                                div().mt(px(2.)).child(if active {
                                    icon("circle-alert", 16.).text_color(rgb(AMBER))
                                } else {
                                    icon("check", 16.).text_color(rgb(EMERALD))
                                }),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .text_size(px(12.))
                                    .child(div().font_weight(FontWeight::MEDIUM).child(if active {
                                        reasons
                                    } else {
                                        tr("Usage is back to normal").into()
                                    }))
                                    .child(
                                        div()
                                            .mt(px(2.))
                                            .line_height(px(19.5))
                                            .text_color(content(0.55))
                                            .child(if active {
                                                tr("Things may feel slower. Stop work you no longer need.")
                                            } else {
                                                tr("The slowdown has cleared. You can close this window.")
                                            }),
                                    ),
                            ),
                    )
                    .when(self.error.is_some(), |d| {
                        d.child(error_line(
                            "resource-load-error",
                            tr("Couldn't load running work. Trying again…"),
                        ))
                    })
                    .when(self.stop_error.is_some(), |d| {
                        d.child(error_line(
                            "resource-stop-error",
                            tr("Couldn't stop this work. Please try again."),
                        ))
                    })
                    .when(self.loading && empty, |d| {
                        d.child(
                            div()
                                .id("resource-loading-status")
                                .role(Role::Status)
                                .py_8()
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap_2()
                                .text_size(px(12.))
                                .text_color(content(0.5))
                                .child(spinner("resource-loading", "loader", 14.))
                                .child(tr("Checking running work…")),
                        )
                    })
                    .when(
                        !self.loading && empty && self.error.is_none(),
                        |d| {
                            d.child(
                                div()
                                    .py_6()
                                    .text_center()
                                    .text_size(px(12.))
                                    .line_height(px(19.5))
                                    .text_color(content(0.5))
                                    .child(if active {
                                        tr("No running work found in Natsu. Other apps may be using these resources.")
                                    } else {
                                        tr("No running work found in Natsu.")
                                    }),
                            )
                        },
                    )
                    .when(!empty, |d| {
                        let count = groups.len();
                        let mut rows: Vec<AnyElement> = groups
                            .iter()
                            .enumerate()
                            .map(|(ix, (id, rows))| {
                                self.session_group(ix, *id, rows, sessions.get(id), busy, cx)
                            })
                            .collect();
                        // A parked CLI can already have been reused by a new turn.
                        // These and the terminal's labels are read-only, never Stop targets.
                        rows.extend(self.parked.iter().map(|process| {
                            let title = sessions.get(&process.session)
                                .map(|s| s.title.to_string())
                                .filter(|title| !title.is_empty())
                                .unwrap_or_else(|| process.command.clone());
                            extra_work(("idle-provider", process.pid as usize), tr("Idle CLI"), &title, &format_memory(process.memory_bytes))
                        }));
                        rows.extend(terminals.iter().enumerate().map(|(ix, title)| extra_work(("resource-terminal", ix), tr("Terminal"), title, "")));
                        d.child(
                            div()
                                .mt_4()
                                .mb_1()
                                .text_size(px(11.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(content(0.45))
                                .child(if count == 0 { tr("Other processes").into() } else if count == 1 {
                                    tr_fmt("{count} session running", &[("count", &count)])
                                } else {
                                    tr_fmt("{count} sessions running", &[("count", &count)])
                                }),
                        )
                        .child(
                            div()
                                .id("running-sessions")
                                .role(Role::List)
                                .aria_label(tr("Running sessions"))
                                .max_h(px(list_height))
                                .overflow_y_scroll()
                                .track_scroll(&self.scroll)
                                .children(rows),
                        )
                        .when(count > 0, |d| d.child(
                            div()
                                .mt_3()
                                .pt_3()
                                .border_t_1()
                                .border_color(content(0.07))
                                .text_size(px(11.))
                                .text_color(content(0.4))
                                .child(tr("Stopping work keeps your conversations saved.")),
                        ))
                    }),
            )
            .into_any_element()
    }

    fn session_group(
        &self,
        ix: usize,
        id: i64,
        rows: &[&OwnedProcess],
        session: Option<&SessionInfo>,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title: SharedString = session
            .map(|s| s.title.clone())
            .unwrap_or_else(|| tr("Background work").into());
        let memory: u64 = rows.iter().map(|r| r.memory_bytes).sum();
        let expanded = self.expanded.contains(&id);
        let stopping_session = self.stopping.as_deref() == Some(&format!("session:{id}"));
        div()
            .id(("resource-session", id as u64))
            .role(Role::ListItem)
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
                            .child(match session {
                                Some(s) => provider_icon(&s.provider, 14.).into_any_element(),
                                None => icon("circle-alert", 14.).into_any_element(),
                            }),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(title.clone()),
                    )
                    .when(session.is_some(), |d| {
                        d.child(
                            div()
                                .id(("stop-session", id as u64))
                                .role(Role::Button)
                                .aria_label(tr_fmt("Stop session {title}", &[("title", &title)]))
                                .h(px(28.))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .rounded_md()
                                .bg(content(0.06))
                                .px(px(10.))
                                .text_size(px(12.))
                                .text_color(content(0.7))
                                .map(|d| {
                                    if busy {
                                        d.opacity(0.4)
                                    } else {
                                        d.cursor_pointer()
                                            .hover(|s| s.bg(red(0.1)).text_color(rgb(RED)))
                                            .tab_index(0)
                                            .focus_visible(crate::theme::focus_ring)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.stop_session(id, cx)
                                            }))
                                    }
                                })
                                .when(stopping_session, |d| {
                                    d.child(spinner(
                                        ("stop-session-spin", id as u64),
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
                    .id(("resource-processes", id as u64))
                    .role(Role::Button)
                    .aria_expanded(expanded)
                    .ml(px(34.))
                    .mt(px(2.))
                    .flex()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .text_size(px(11.))
                    .text_color(content(0.45))
                    .hover(|s| s.text_color(content(0.75)))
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
                            &[("count", &rows.len()), ("memory", &format_memory(memory))],
                        )
                    } else {
                        tr_fmt(
                            "{count} processes · {memory} memory",
                            &[("count", &rows.len()), ("memory", &format_memory(memory))],
                        )
                    })
                    .tab_index(0)
                    .focus_visible(crate::theme::focus_ring)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.expanded.remove(&id) {
                            this.expanded.insert(id);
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
                        .border_color(content(0.07))
                        .flex()
                        .flex_col()
                        .gap_2()
                        .children(rows.iter().map(|process| {
                            self.process_row(process, &title, session.is_some(), busy, cx)
                        })),
                )
            })
            .into_any_element()
    }

    fn process_row(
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
        let stopping = self.stopping.as_deref() == Some(identity.as_str());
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
                            .text_color(content(0.65))
                            .child(process.command.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(10.))
                            .text_color(content(0.4))
                            .child(format!(
                                "{:.0}% CPU · {} · PID {pid}",
                                process.cpu_percent,
                                format_memory(process.memory_bytes)
                            )),
                    ),
            )
            .child(
                div()
                    .id(("stop-process", pid as u64))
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
                    .text_color(content(0.5))
                    .map(|d| {
                        if disabled {
                            d.opacity(0.4)
                        } else {
                            d.cursor_pointer()
                                .hover(|s| s.bg(red(0.1)).text_color(rgb(RED)))
                                .tab_index(0)
                                .focus_visible(crate::theme::focus_ring)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if agent {
                                        this.stop_session(session, cx);
                                    } else {
                                        this.stop_tool(pid, identity.clone(), cx);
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
}

impl Render for ResourceMonitor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.pressure.active;
        let classic = self.classic;
        let open = self.open;
        div().when(shown, |d| {
            d.child(
                div()
                    .id("resource-pressure-chip")
                    .debug_selector(|| "resource-pressure-chip".into())
                    .role(Role::Button)
                    .aria_label(tr("High resource usage"))
                    .aria_description(tr_fmt(
                        "{reasons} · Review running work",
                        &[("reasons", &self.reasons())],
                    ))
                    .aria_expanded(open)
                    .track_focus(&self.trigger)
                    .tab_index(0)
                    .h(px(20.))
                    .map(|d| {
                        if classic {
                            d.px(px(6.)).rounded_md()
                        } else {
                            d.px_2().rounded_full()
                        }
                    })
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(6.))
                    .whitespace_nowrap()
                    .text_size(px(11.))
                    .cursor_pointer()
                    .map(|d| {
                        if open {
                            d.bg(content(0.08)).text_color(content(1.))
                        } else {
                            d.text_color(content(0.55))
                        }
                    })
                    .hover(|s| s.bg(content(0.08)).text_color(content(1.)))
                    .child(icon("circle-alert", 14.).text_color(rgb(AMBER)))
                    .child(tr("High usage"))
                    .focus_visible(crate::theme::focus_ring)
                    .on_click(cx.listener(|this, _, window, cx| this.open(window, cx)))
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            this.open(window, cx);
                            cx.stop_propagation();
                        }
                    })),
            )
        })
    }
}

fn red(alpha: f32) -> gpui::Hsla {
    let mut color: gpui::Hsla = rgb(RED).into();
    color.a = alpha;
    color
}

fn extra_work(
    id: (&'static str, usize),
    kind: &'static str,
    title: &str,
    memory: &str,
) -> AnyElement {
    div()
        .id(id)
        .debug_selector(move || format!("{}-{}", id.0, id.1))
        .role(Role::ListItem)
        .flex()
        .items_center()
        .gap_2()
        .py_2()
        .border_t_1()
        .border_color(content(0.07))
        .text_size(px(12.))
        .child(div().flex_shrink_0().text_color(content(0.6)).child(kind))
        .child(div().flex_1().min_w_0().truncate().child(title.to_owned()))
        .child(
            div()
                .flex_shrink_0()
                .text_color(content(0.7))
                .child(memory.to_owned()),
        )
        .into_any_element()
}

/// Keep controls under the pointer while CPU usage changes between polls:
/// known processes keep their place and sessions keep their order.
pub(crate) fn stable_order(
    previous: &[OwnedProcess],
    rows: Vec<OwnedProcess>,
) -> Vec<OwnedProcess> {
    let mut remaining: Vec<Option<OwnedProcess>> = rows.into_iter().map(Some).collect();
    let mut ordered = Vec::new();
    for old in previous {
        if let Some(row) = remaining
            .iter_mut()
            .find(|row| row.as_ref().is_some_and(|r| r.identity == old.identity))
        {
            ordered.extend(row.take());
        }
    }
    ordered.extend(remaining.into_iter().flatten());
    let mut sessions: Vec<i64> = Vec::new();
    for row in previous {
        if !sessions.contains(&row.session) {
            sessions.push(row.session);
        }
    }
    let rank = |id: i64| {
        sessions
            .iter()
            .position(|s| *s == id)
            .unwrap_or(sessions.len())
    };
    // A stable sort keeps the order above within each session.
    ordered.sort_by_key(|row| rank(row.session));
    ordered
}

pub(crate) fn format_memory(bytes: u64) -> String {
    let mb = bytes as f64 / 1024. / 1024.;
    if mb >= 1024. {
        format!("{:.1} GB", mb / 1024.)
    } else if mb < 1. {
        "<1 MB".into()
    } else {
        format!("{} MB", mb.round())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use natsu_core::resources::Usage;

    fn row(pid: u32, session: i64, cpu: f64) -> OwnedProcess {
        OwnedProcess {
            pid,
            identity: pid.to_string(),
            session,
            command: format!("process {pid}"),
            cpu_percent: cpu,
            memory_bytes: 0,
            agent: false,
        }
    }

    #[test]
    fn known_rows_keep_their_place_as_usage_changes() {
        let first = vec![row(1, 10, 90.), row(2, 20, 50.), row(3, 10, 10.)];
        let first = stable_order(&[], first);
        let next = vec![
            row(3, 10, 99.),
            row(4, 30, 80.),
            row(2, 20, 70.),
            row(1, 10, 1.),
        ];
        let pids: Vec<_> = stable_order(&first, next).iter().map(|r| r.pid).collect();
        assert_eq!(pids, [1, 3, 2, 4]);
    }

    #[test]
    fn memory_reads_like_the_react_dialog() {
        assert_eq!(format_memory(512 * 1024), "<1 MB");
        assert_eq!(format_memory(300 * 1024 * 1024), "300 MB");
        assert_eq!(format_memory(3 * 1024 * 1024 * 1024 / 2), "1.5 GB");
    }

    #[gpui::test]
    fn background_memory_alerts_once_without_stopping_then_recovers(cx: &mut gpui::TestAppContext) {
        assert_eq!(stall_sample(true, false, 0.4), Some(0.4));
        assert_eq!(stall_sample(false, true, 0.4), Some(0.));
        assert_eq!(stall_sample(false, false, 0.4), None);
        let monitor = cx.new(|cx| ResourceMonitor::new(|_| (false, true), cx));
        let mut notices = cx.events::<MemoryNotice, _>(&monitor);
        let mut stops = cx.events::<StopSession, _>(&monitor);
        let start = Instant::now();
        let high = Sample {
            usage: Usage {
                cpu_percent: Some(5.),
                memory: resources::MemoryUsage {
                    physical_percent: Some(50),
                    commit_percent: Some(93),
                    kernel_pressure: None,
                },
            },
            stall_share: 0.,
        };
        for i in 0..3 {
            monitor.update(cx, |m, cx| m.observe(high, start + POLL * i, false, cx));
        }
        assert!(notices.try_recv().is_err());
        for i in 3..7 {
            monitor.update(cx, |m, cx| m.observe(high, start + POLL * i, true, cx));
        }
        assert!(
            matches!(notices.try_recv(), Ok(MemoryNotice::High(reason)) if reason.contains("93%") && reason.contains("50%"))
        );
        assert!(notices.try_recv().is_err());
        let cpu_only = Sample {
            usage: Usage {
                cpu_percent: Some(97.),
                memory: resources::MemoryUsage {
                    physical_percent: Some(40),
                    commit_percent: Some(60),
                    kernel_pressure: None,
                },
            },
            stall_share: 0.,
        };
        for i in 7..13 {
            monitor.update(cx, |m, cx| {
                m.observe(cpu_only, start + POLL * i, true, cx);
                assert!(m.pressure.active, "the CPU warning is independent");
            });
        }
        assert!(matches!(notices.try_recv(), Ok(MemoryNotice::Recovered)));
        for i in 13..16 {
            monitor.update(cx, |m, cx| m.observe(high, start + POLL * i, true, cx));
        }
        assert!(
            notices.try_recv().is_err(),
            "a new burst inside the cooldown is suppressed"
        );
        // Pressure was first confirmed on the third reading (t=6s).
        monitor.update(cx, |m, cx| m.observe(high, start + POLL * 21, true, cx));
        assert!(notices.try_recv().is_err());
        monitor.update(cx, |m, cx| m.observe(high, start + POLL * 22, true, cx));
        assert!(matches!(notices.try_recv(), Ok(MemoryNotice::High(_))));
        assert!(stops.try_recv().is_err());
    }

    #[gpui::test]
    fn chip_opens_running_work_and_escape_restores_focus(cx: &mut gpui::TestAppContext) {
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| ResourceMonitor::new(|_| (true, false), cx))
            })
            .unwrap()
        });
        window
            .update(cx, |monitor, w, cx| {
                let high = Sample {
                    usage: Usage {
                        cpu_percent: Some(97.),
                        memory: resources::MemoryUsage {
                            kernel_pressure: Some(4),
                            ..Default::default()
                        },
                    },
                    stall_share: 0.,
                };
                let start = Instant::now();
                for s in 0..3 {
                    monitor.observe(high, start + Duration::from_secs(s * 3), false, cx);
                }
                assert!(monitor.chip_shown());
                assert_eq!(monitor.reasons(), "High CPU usage · Low available memory");
                w.focus(&monitor.trigger, cx);
            })
            .unwrap();
        cx.run_until_parked();
        cx.simulate_keystrokes(window.into(), "enter");
        cx.run_until_parked();
        window
            .update(cx, |monitor, w, cx| {
                assert!(monitor.is_open());
                assert!(monitor.dialog.is_focused(w));
                monitor.close(w, cx);
                assert!(!monitor.is_open());
                assert!(monitor.trigger.is_focused(w));
            })
            .unwrap();
    }

    #[gpui::test]
    fn resource_history_is_bounded_and_published_as_global(cx: &mut gpui::TestAppContext) {
        let monitor = cx.new(|cx| ResourceMonitor::new(|_| (true, false), cx));
        let start = Instant::now();
        for i in 0..(MAX_HISTORY + 15) {
            let sample = Sample {
                usage: Usage {
                    cpu_percent: Some((i % 100) as f64),
                    memory: resources::MemoryUsage {
                        physical_percent: Some(40),
                        commit_percent: Some(50),
                        kernel_pressure: None,
                    },
                },
                stall_share: 0.01,
            };
            monitor.update(cx, |m, cx| {
                m.observe(sample, start + POLL * (i as u32), false, cx)
            });
        }
        cx.update(|cx| {
            let history = cx.global::<ResourceHistory>();
            assert_eq!(history.samples.len(), MAX_HISTORY);
            assert_eq!(history.samples.first().unwrap().cpu_percent, Some(15.));
            assert_eq!(
                history.samples.last().unwrap().cpu_percent,
                Some(((MAX_HISTORY + 14) % 100) as f64)
            );
            assert!(!history.active);
        });
    }
}
