//! LiveFoldTitle's "running in background": once the agent has answered with
//! commands or subagents still going, they sit on the composer's ledge above
//! the message queue until they finish or the agent picks the thread back up.
use super::*;
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::provider::BackgroundTask;

const ROW_HEIGHT: f32 = 38.;
/// More rows than this scroll inside the card.
const VISIBLE_ROWS: f32 = 4.;
const LIVE: u32 = 0x4ade80;

#[derive(Default)]
pub(super) struct BackgroundTasks {
    pub tasks: Vec<BackgroundTask>,
    pub stopping: std::collections::HashMap<String, u64>,
    next_stop: u64,
    pub collapsed: bool,
    pub motion: composer_shelf::Motion,
}

impl Conversation {
    pub(super) fn set_background(&mut self, tasks: Vec<BackgroundTask>, cx: &mut Context<Self>) {
        let animate = !cx.reduce_motion();
        for task in &tasks {
            if !self.background.tasks.iter().any(|old| old.id == task.id) {
                self.background
                    .motion
                    .insert(&task.id, self.background.tasks.is_empty(), animate);
            }
        }
        self.background
            .stopping
            .retain(|id, _| tasks.iter().any(|task| task.id == *id));
        self.background.tasks = tasks;
        cx.notify();
    }

    pub(super) fn clear_background(&mut self) {
        self.background.tasks.clear();
        self.background.stopping.clear();
    }

    pub(super) fn stop_background_task(&mut self, task_id: String, cx: &mut Context<Self>) {
        if !self.background.tasks.iter().any(|task| task.id == task_id)
            || self.background.stopping.contains_key(&task_id)
        {
            return;
        }
        let Some(controls) = &self.controls else {
            return;
        };
        self.background.next_stop = self.background.next_stop.wrapping_add(1);
        let ticket = self.background.next_stop;
        if controls
            .send(Control {
                id: ticket.to_string(),
                decision: Decision::StopTask(task_id.clone()),
            })
            .is_err()
        {
            return;
        }
        self.background.stopping.insert(task_id.clone(), ticket);
        // A closed task disappears in set_background. Missing acknowledgements must
        // leave a retry path without a stale timeout unlocking a newer attempt.
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(10))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.background.stopping.get(&task_id) == Some(&ticket) {
                    this.background.stopping.remove(&task_id);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn stop_all_background_tasks(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<String> = self
            .background
            .tasks
            .iter()
            .map(|task| task.id.clone())
            .collect();
        for id in ids {
            self.stop_background_task(id, cx);
        }
    }

    pub(super) fn background_shelf(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let width = self.composer_anchor.get().map(|bounds| bounds.size.width);
        let tasks = &self.background.tasks;
        self.background.motion.retain(
            tasks.iter().map(|task| task.id.as_str()),
            !cx.reduce_motion() && width.is_some(),
        );
        if tasks.is_empty() {
            return div().into_any_element();
        }
        // Over a queued message the card tucks in behind it, a deck of two.
        let inset = if self.follow_ups.state.messages.is_empty() {
            px(8.)
        } else {
            px(20.)
        };
        let card_width = (width.unwrap_or_default() - inset * 2.).max(px(0.));
        let row_width = (card_width - px(22.)).max(px(0.));
        let count = tasks.len();
        // A lone task folds into the header: its title takes the subtitle's
        // place and its clock sits at the end, so the card stays one row.
        let single = (count == 1).then(|| &tasks[0]);
        let collapsible = count > 1;
        let collapsed = collapsible && self.background.collapsed;
        let title = if count == 1 {
            tr("Running in background").to_owned()
        } else {
            tr_fmt("{count} tasks running in background", &[("count", &count)])
        };
        let agent = Kind::from_id(&self.summary.provider).label();
        let header = div()
            .id("background-tasks-header")
            .debug_selector(|| "background-tasks-header".into())
            .role(Role::Button)
            .aria_label(title.clone())
            .when(collapsible, |d| d.aria_expanded(!collapsed))
            .h(px(30.))
            .flex()
            .items_center()
            .gap(px(8.))
            .when(collapsible, |d| {
                d.cursor_pointer()
                    .tab_index(0)
                    .focus_visible(crate::theme::focus_ring)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.background.collapsed = !this.background.collapsed;
                        cx.notify();
                    }))
            })
            .child(
                div()
                    .size(px(16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(crate::session_mark::spinner(
                        "background-tasks-spinner",
                        crate::pulse::Rate::Half,
                    )),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(content(0.8))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(title),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(content(0.35))
                    .child(if let Some(task) = single {
                        task.description.clone()
                    } else if collapsed {
                        tasks
                            .iter()
                            .map(|task| task.description.as_str())
                            .collect::<Vec<_>>()
                            .join(" · ")
                    } else {
                        tr_fmt("{agent} continues when they finish", &[("agent", &agent)])
                    }),
            )
            .when_some(single, |d, task| {
                let stopping = self.background.stopping.contains_key(&task.id);
                let task_id = task.id.clone();
                let label = tr("Stop background task");
                d.child(live_clock(task)).child(stop_task_button(
                    SharedString::from(format!("background-stop-{}", task.id)),
                    format!("background-stop-{}", task.id),
                    tr("Stop"),
                    label,
                    stopping,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.stop_background_task(task_id.clone(), cx);
                    }),
                ))
            })
            .when(collapsible, |d| {
                let all_stopping = tasks
                    .iter()
                    .all(|task| self.background.stopping.contains_key(&task.id));
                d.child(stop_task_button(
                    SharedString::from("background-tasks-stop-all"),
                    "background-tasks-stop-all".into(),
                    tr("Stop all"),
                    tr("Stop all background tasks"),
                    all_stopping,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.stop_all_background_tasks(cx);
                    }),
                ))
                .child(
                    div()
                        .size(px(20.))
                        .flex_shrink_0()
                        .rounded_md()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(content(0.45))
                        .hover(|s| s.bg(content(0.08)).text_color(content(0.9)))
                        .child(icon(
                            if collapsed {
                                "chevron-up"
                            } else {
                                "chevron-down-2"
                            },
                            12.,
                        )),
                )
            });
        let rows = div()
            .id("background-tasks-rows")
            .max_h(px(ROW_HEIGHT * VISIBLE_ROWS))
            .overflow_y_scroll()
            .children(tasks.iter().map(|task| {
                let stopping = self.background.stopping.contains_key(&task.id);
                let row = background_row(task, stopping, cx);
                self.background.motion.row(&task.id, row, row_width, window)
            }));
        let card = composer_shelf::card("background-tasks-card", self.classic_layout)
            .role(Role::Group)
            .aria_label(tr("Background tasks"))
            .child(header)
            .when(!collapsed && single.is_none(), |d| d.child(rows));
        composer_shelf::shelf("background-tasks")
            .px(inset)
            .child(self.background.motion.card(card, card_width, window))
            .into_any_element()
    }
}

fn background_row(
    task: &BackgroundTask,
    stopping: bool,
    cx: &mut Context<Conversation>,
) -> gpui::Stateful<gpui::Div> {
    let task_id = task.id.clone();
    let stop_aria = tr_fmt(
        "Stop background task: {description}",
        &[("description", &task.description)],
    );
    div()
        .id(SharedString::from(format!("background-{}", task.id)))
        .debug_selector({
            let id = task.id.clone();
            move || format!("background-task-{id}")
        })
        .role(Role::Group)
        .aria_label(tr_fmt(
            "Background task: {description}",
            &[("description", &task.description)],
        ))
        .min_h(px(ROW_HEIGHT))
        .flex()
        .items_center()
        .gap(px(10.))
        .border_t_1()
        .border_color(content(0.05))
        .child(
            div()
                .size(px(24.))
                .flex_shrink_0()
                .rounded(px(7.))
                .bg(content(0.07))
                .text_color(content(0.6))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(if task.agent { "bot" } else { "terminal" }, 13.)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .truncate()
                        .text_color(content(0.8))
                        .child(task.description.clone()),
                )
                .when_some(task.command.clone(), |d, command| {
                    d.child(
                        div()
                            .truncate()
                            .font_family(crate::fonts::mono())
                            .text_size(px(11.))
                            .text_color(content(0.4))
                            .child(format!("$ {}", first_line(&command))),
                    )
                }),
        )
        .child(live_clock(task))
        .child(stop_task_button(
            SharedString::from(format!("background-stop-{}", task.id)),
            format!("background-stop-{}", task.id),
            tr("Stop"),
            stop_aria,
            stopping,
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.stop_background_task(task_id.clone(), cx);
            }),
        ))
}

fn stop_task_button(
    id: SharedString,
    selector: String,
    label: impl Into<SharedString>,
    aria_label: impl Into<SharedString>,
    stopping: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || selector.clone())
        .role(Role::Button)
        .aria_label(aria_label.into())
        .h(px(22.))
        .px(px(7.))
        .flex_shrink_0()
        .rounded_md()
        .flex()
        .items_center()
        .gap(px(4.))
        .text_size(px(11.))
        .text_color(content(if stopping { 0.3 } else { 0.55 }))
        .when(!stopping, |d| {
            d.tab_index(0)
                .focus_visible(crate::theme::focus_ring)
                .cursor_pointer()
                .hover(|s| s.bg(content(0.08)).text_color(content(0.9)))
                .on_click(on_click)
        })
        .child(icon("square", 9.))
        .child(label.into())
}

/// Elapsed time beside a breathing green dot.
fn live_clock(task: &BackgroundTask) -> impl IntoElement {
    let started_at = task.started_at;
    crate::pulse::looping(
        SharedString::from(format!("background-clock-{}", task.id)),
        std::time::Duration::from_millis(2_000),
        crate::pulse::Rate::Low,
        move |phase| {
            let ms = natsu_core::time::now_ms().saturating_sub(started_at);
            // A slow breath: the dot swells and its halo fades out.
            let breath = 0.5 - 0.5 * (phase * std::f32::consts::TAU).cos();
            let live: gpui::Hsla = gpui::rgb(LIVE).into();
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(content(0.45))
                        .child(elapsed(ms)),
                )
                .child(
                    div()
                        .size(px(12.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(live.opacity(0.25 * (1. - breath)))
                        .child(
                            div()
                                .size(px(6.))
                                .rounded_full()
                                .bg(live.opacity(0.65 + 0.35 * breath)),
                        ),
                )
        },
    )
}

fn first_line(command: &str) -> &str {
    command
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or(command)
        .trim()
}

/// A ticking clock, so seconds stay padded once minutes appear.
fn elapsed(ms: u64) -> String {
    let seconds = ms / 1000;
    if seconds < 60 {
        return format!("{seconds}s");
    }
    let (minutes, rest) = (seconds / 60, seconds % 60);
    if minutes < 60 {
        return format!("{minutes}m {rest:02}s");
    }
    format!("{}h {:02}m", minutes / 60, minutes % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};
    use natsu_core::store::Store;
    use std::sync::Mutex;

    fn task(id: &str, agent: bool) -> BackgroundTask {
        BackgroundTask {
            id: id.into(),
            description: format!("Task {id}"),
            agent,
            command: (!agent).then(|| "npm run dev".into()),
            started_at: natsu_core::time::now_ms(),
        }
    }

    #[gpui::test]
    fn background_work_sits_on_the_ledge_steers_new_messages_and_clears_on_stop(
        cx: &mut TestAppContext,
    ) {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let summary = store.create("claude", "/tmp").unwrap();
        let window = cx.update(|cx| {
            input::bind(cx);
            cx.set_reduce_motion(true);
            cx.set_global(crate::settings::Preferences {
                follow_up: "queue".into(),
                ..Default::default()
            });
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| {
                    let mut view = Conversation::new(summary, Arc::new(Mutex::new(store)), cx);
                    view.loaded = true;
                    view.summary.has_messages = true;
                    view.busy = true;
                    view.set_background(vec![task("dev", false), task("review", true)], cx);
                    view
                })
            })
            .unwrap()
        });
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("background-task-dev").is_some());
        assert!(visual.debug_bounds("background-task-review").is_some());

        window
            .update(visual, |view, _, cx| {
                // Quitting waits for the review, not for the dev server.
                assert!(view.unfinished());
                view.set_background(vec![task("dev", false)], cx);
                assert!(!view.unfinished());
                view.set_background(vec![task("dev", false), task("review", true)], cx);
            })
            .unwrap();
        let header = visual.debug_bounds("background-tasks-header").unwrap();
        visual.simulate_click(header.center(), Default::default());
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("background-task-dev").is_none());
        assert!(visual.debug_bounds("background-tasks-header").is_some());

        window
            .update(visual, |view, _, cx| {
                view.enqueue_follow_up("Is the server up?".into(), None, cx);
                assert!(
                    view.follow_ups.state.messages[0].steer,
                    "a message must not wait behind a server that never ends"
                );
                view.stop(natsu_core::agent::StopReason::Composer, cx);
                assert!(view.background.tasks.is_empty());
            })
            .unwrap();
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("background-tasks-header").is_none());
    }

    #[gpui::test]
    fn a_lone_task_folds_into_the_header(cx: &mut TestAppContext) {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let summary = store.create("claude", "/tmp").unwrap();
        let window = cx.update(|cx| {
            cx.set_reduce_motion(true);
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| {
                    let mut view = Conversation::new(summary, Arc::new(Mutex::new(store)), cx);
                    view.loaded = true;
                    view.summary.has_messages = true;
                    view.set_background(vec![task("dev", false)], cx);
                    view
                })
            })
            .unwrap()
        });
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("background-tasks-header").is_some());
        assert!(visual.debug_bounds("background-task-dev").is_none());
    }

    #[test]
    fn elapsed_reads_as_a_running_clock() {
        assert_eq!(elapsed(4_200), "4s");
        assert_eq!(elapsed(72_000), "1m 12s");
        assert_eq!(elapsed(3_660_000), "1h 01m");
        assert_eq!(first_line("\n  npm run dev\nsecond"), "npm run dev");
    }

    #[gpui::test]
    fn mono_view_renders_background_shelf_only_when_tasks_are_active(cx: &mut TestAppContext) {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let summary = store.create("claude", "/tmp").unwrap();
        let window = cx.update(|cx| {
            cx.set_reduce_motion(true);
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| {
                    let mut view = Conversation::new(summary, Arc::new(Mutex::new(store)), cx);
                    view.loaded = true;
                    view.summary.has_messages = true;
                    view.settings.mono = Some(natsu_core::agent::MonoContext {
                        mono: Default::default(),
                        root: "/tmp".into(),
                        executable: "/tmp/natsu".into(),
                    });
                    view
                })
            })
            .unwrap()
        });
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("mono-composer").is_some());
        assert!(
            visual.debug_bounds("background-tasks-header").is_none(),
            "no shelf when no background tasks are running"
        );

        window
            .update(visual, |view, _, cx| {
                view.set_background(vec![task("grep", false)], cx);
            })
            .unwrap();
        visual.refresh().unwrap();
        let shelf = visual
            .debug_bounds("background-tasks-header")
            .expect("Mono view must render background_shelf when tasks are running");
        let composer = visual.debug_bounds("mono-composer").unwrap();
        assert!(
            shelf.bottom() <= composer.top() + px(16.),
            "background shelf should sit above the Mono composer"
        );
    }

    #[gpui::test]
    fn yielded_turn_decouples_escape_and_mobile_stop_while_card_stops_individual_or_all_tasks(
        cx: &mut TestAppContext,
    ) {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let summary = store.create("claude", "/tmp").unwrap();
        let (controls_tx, controls_rx) = std::sync::mpsc::channel();
        let window = cx.update(|cx| {
            input::bind(cx);
            cx.set_reduce_motion(true);
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| {
                    let mut view = Conversation::new(summary, Arc::new(Mutex::new(store)), cx);
                    view.loaded = true;
                    view.summary.has_messages = true;
                    view.busy = true;
                    view.yielded = true;
                    view.controls = Some(controls_tx);
                    view.set_background(vec![task("dev", false), task("review", true)], cx);
                    view
                })
            })
            .unwrap()
        });
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.refresh().unwrap();

        window
            .update(visual, |view, _, cx| {
                // While yielded, the conversation is no longer actively responding.
                assert!(!view.responding());
                assert_eq!(view.mobile_run_id(), None);

                // Escape and mobile cancel must not terminate background tasks while yielded.
                view.stop_if_responding(natsu_core::agent::StopReason::Escape, cx);
                view.mobile_stop(None, cx);
                assert!(
                    view.busy,
                    "yielded turn must stay open after Escape/mobile cancel"
                );
                assert!(!view.stopping);
                assert_eq!(view.background.tasks.len(), 2);
            })
            .unwrap();

        // Clicking a single task's Stop button sends Decision::StopTask for only that task
        // without collapsing the card or stopping the turn.
        let stop_dev = visual
            .debug_bounds("background-stop-dev")
            .expect("per-task stop button should render");
        visual.simulate_click(stop_dev.center(), Default::default());
        visual.refresh().unwrap();
        let control = controls_rx.try_recv().expect("StopTask should be sent");
        assert!(matches!(control.decision, Decision::StopTask(ref id) if id == "dev"));
        assert!(controls_rx.try_recv().is_err());
        assert!(
            visual.debug_bounds("background-task-review").is_some(),
            "clicking per-task stop must not collapse the card"
        );

        // Clicking Stop all sends Decision::StopTask for the remaining unstopped task
        // without collapsing the card.
        let stop_all = visual
            .debug_bounds("background-tasks-stop-all")
            .expect("stop-all button should render in multi-task header");
        visual.simulate_click(stop_all.center(), Default::default());
        visual.refresh().unwrap();
        let control = controls_rx
            .try_recv()
            .expect("remaining task StopTask should be sent");
        assert!(matches!(control.decision, Decision::StopTask(ref id) if id == "review"));
        assert!(controls_rx.try_recv().is_err());
        assert!(
            visual.debug_bounds("background-task-review").is_some(),
            "clicking Stop all must not toggle collapse"
        );

        // When actively responding (not yielded), Escape still stops the turn with StopReason::Escape.
        window
            .update(visual, |view, _, cx| {
                view.yielded = false;
                assert!(view.responding());
                assert!(view.mobile_run_id().is_some());
                view.stop_if_responding(natsu_core::agent::StopReason::Escape, cx);
                assert!(view.stopping);
                assert!(!view.busy);
                assert_eq!(
                    *view.stop_reason.lock().unwrap(),
                    Some(natsu_core::agent::StopReason::Escape)
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn background_stop_recovers_after_timeout_and_disconnect(cx: &mut TestAppContext) {
        let db = Store::open(Path::new(":memory:")).unwrap();
        let summary = db.create("claude", "/tmp").unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let view = cx.new(|cx| Conversation::new(summary, Arc::new(Mutex::new(db)), cx));
        view.update(cx, |v, cx| {
            v.controls = Some(tx);
            v.set_background(vec![task("dev", false)], cx);
            v.stop_background_task("dev".into(), cx);
            assert!(v.background.stopping.contains_key("dev"));
        });
        cx.run_until_parked();
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(11));
        cx.run_until_parked();
        drop(rx);
        view.update(cx, |v, cx| {
            assert!(v.background.stopping.is_empty());
            v.stop_background_task("dev".into(), cx);
            assert!(v.background.stopping.is_empty());
        });
    }

    #[gpui::test]
    fn single_background_task_header_stop_button_sends_stop_task(cx: &mut TestAppContext) {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let summary = store.create("claude", "/tmp").unwrap();
        let (controls_tx, controls_rx) = std::sync::mpsc::channel();
        let window = cx.update(|cx| {
            cx.set_reduce_motion(true);
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| {
                    let mut view = Conversation::new(summary, Arc::new(Mutex::new(store)), cx);
                    view.loaded = true;
                    view.summary.has_messages = true;
                    view.busy = true;
                    view.yielded = true;
                    view.controls = Some(controls_tx);
                    view.set_background(vec![task("solo", false)], cx);
                    view
                })
            })
            .unwrap()
        });
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.refresh().unwrap();

        let stop_solo = visual
            .debug_bounds("background-stop-solo")
            .expect("single-task header stop button should render");
        visual.simulate_click(stop_solo.center(), Default::default());
        visual.refresh().unwrap();
        let control = controls_rx.try_recv().expect("StopTask should be sent");
        assert!(matches!(control.decision, Decision::StopTask(ref id) if id == "solo"));
        window
            .update(visual, |view, _, _| {
                assert!(
                    view.busy,
                    "stopping a single background task must not cancel the turn"
                );
                assert!(!view.stopping);
            })
            .unwrap();
    }
}
