//! LiveAgentsPreview.tsx: the sidebar's card of working and unseen finished
//! sessions, across every project.
use super::*;

const WAITING_CAP: usize = 2;
// Tailwind amber-400 and emerald-400.
const AMBER: u32 = 0xfbbf24;
const EMERALD: u32 = 0x34d399;

#[derive(Debug, Default, PartialEq, Eq)]
struct ActivitySummary {
    waiting: usize,
    working: usize,
    done: usize,
    any_done_succeeded: bool,
}

impl ActivitySummary {
    fn from_agents(agents: &[LiveAgent]) -> Self {
        let mut summary = Self::default();
        for agent in agents {
            if agent.needs_approval {
                summary.waiting += 1;
            } else if let Some(outcome) = agent.outcome {
                summary.done += 1;
                if outcome == Outcome::Done {
                    summary.any_done_succeeded = true;
                }
            } else {
                summary.working += 1;
            }
        }
        summary
    }

    fn collapsed_rows(&self) -> usize {
        self.waiting.min(WAITING_CAP)
    }

    fn can_expand(&self) -> bool {
        let total = self.waiting + self.working + self.done;
        total > self.collapsed_rows()
    }

    /// Concise localized summary of the remaining (or all non-waiting) agents.
    fn summary_line(&self) -> String {
        let mut parts = Vec::new();
        let extra_waiting = self.waiting.saturating_sub(WAITING_CAP);
        if extra_waiting > 0 {
            parts.push(tr_fmt("{n} more", &[("n", &extra_waiting)]));
        }
        if self.working > 0 {
            parts.push(tr_fmt("{n} working", &[("n", &self.working)]));
        }
        if self.done > 0 {
            parts.push(tr_fmt("{n} done", &[("n", &self.done)]));
        }
        parts.join(" · ")
    }

    /// Localized accessible name reflecting the true status counts.
    fn aria_label(&self) -> String {
        let mut parts = Vec::new();
        if self.waiting > 0 {
            parts.push(tr_fmt("{n} waiting for you", &[("n", &self.waiting)]));
        }
        if self.working > 0 {
            parts.push(tr_fmt("{n} working", &[("n", &self.working)]));
        }
        if self.done > 0 {
            parts.push(tr_fmt("{n} done", &[("n", &self.done)]));
        }
        parts.join(", ")
    }
}

struct LiveAgent {
    id: i64,
    cwd: String,
    provider: String,
    title: String,
    activity: String,
    started_at: Option<u64>,
    duration_ms: Option<u64>,
    needs_approval: bool,
    /// How its turn ended; `None` while it works.
    outcome: Option<Outcome>,
}

/// liveAgents.ts's formatLiveElapsed.
fn live_elapsed(ms: u64) -> String {
    let seconds = ((ms + 500) / 1000).max(1);
    if seconds < 60 {
        return format!("{seconds}s");
    }
    let (minutes, rest) = (seconds / 60, seconds % 60);
    if minutes < 60 {
        return if rest > 0 {
            format!("{minutes}m {rest}s")
        } else {
            format!("{minutes}m")
        };
    }
    let (hours, rest) = (minutes / 60, minutes % 60);
    if rest > 0 {
        format!("{hours}h {rest}m")
    } else {
        format!("{hours}h")
    }
}

/// Milliseconds until `live_elapsed` shows something else for a run this old:
/// labels count seconds for the first hour and minutes after that.
fn next_label_change(ms: u64) -> u64 {
    // live_elapsed rounds to the nearest second.
    let shown = ms + 500;
    let step = if shown >= 3_600_000 { 60_000 } else { 1_000 };
    step - shown % step
}

impl Shell {
    fn live_agents(&self, cx: &App) -> Vec<LiveAgent> {
        let mut agents: Vec<_> = self
            .order
            .iter()
            .filter_map(|id| {
                // Swarm members and Orchestrator workers belong under their lead's
                // rail, never as independent rows in Working.
                if self.orchestration_worker(*id) {
                    return None;
                }
                let view = self.sessions.get(id)?.read(cx);
                let outcome = self.unseen_finished.get(id).copied().filter(|_| !view.busy);
                if view.summary.archived || !(view.responding() || outcome.is_some()) {
                    return None;
                }
                let (tool, started_at, duration_ms) =
                    view.transcript.read(cx).live_turn(&view.summary.cwd);
                let needs_approval = view.needs_approval();
                Some(LiveAgent {
                    id: *id,
                    cwd: view.summary.cwd.clone(),
                    provider: view.summary.provider.clone(),
                    title: view.display_title(),
                    activity: if needs_approval {
                        tr("Need approval").into()
                    } else if let Some(outcome) = outcome {
                        outcome.label().into()
                    } else {
                        tool.unwrap_or_else(|| tr("Working").into())
                    },
                    started_at,
                    duration_ms: duration_ms.filter(|_| outcome.is_some()),
                    needs_approval,
                    outcome,
                })
            })
            .collect();
        // compareLiveAgents: approvals first, finished last, then oldest first.
        agents.sort_by_key(|a| {
            (
                !a.needs_approval,
                a.outcome.is_some(),
                a.started_at.unwrap_or(u64::MAX),
            )
        });
        agents
    }

    pub(super) fn live_agents_preview(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let agents = if self.workspace.preferences.working_agents
            && self.workspace.sidebar_activity_visible
        {
            self.live_agents(cx)
        } else {
            Vec::new()
        };
        let shown = !agents.is_empty();
        self.live_marks
            .retain(|id, _| shown && agents.iter().any(|a| a.id == *id && a.outcome.is_none()));
        let ticking = shown
            && agents
                .iter()
                .any(|a| a.outcome.is_none() && a.started_at.is_some());
        let now = natsu_core::time::now_ms();
        self.live_next_change = agents
            .iter()
            .filter(|a| a.outcome.is_none())
            .filter_map(|a| a.started_at)
            .map(|at| next_label_change(now.saturating_sub(at)))
            .min()
            .unwrap_or(1000);
        if !ticking {
            self.live_tick = None;
        } else if self.live_tick.is_none() {
            self.live_tick = Some(cx.spawn(async move |this, cx| {
                loop {
                    let Ok(wait) = this.update(cx, |this, _| this.live_next_change) else {
                        break;
                    };
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(wait.max(50)))
                        .await;
                    // The card only matters while someone is looking at the app.
                    let result = this.update(cx, |this, cx| {
                        if crate::pulse::app_active(cx) {
                            this.notify_sidebar(cx);
                        }
                    });
                    if result.is_err() {
                        break;
                    }
                }
            }));
        }
        if !shown {
            self.live_agents_expanded = false;
            return None;
        }
        let summary = ActivitySummary::from_agents(&agents);
        let can_expand = summary.can_expand();
        if !can_expand {
            self.live_agents_expanded = false;
        }
        let expanded = self.live_agents_expanded;
        let visible_count = if expanded {
            agents.len()
        } else {
            summary.collapsed_rows()
        };
        let now = natsu_core::time::now_ms();
        let cards: Vec<_> = agents
            .into_iter()
            .take(visible_count)
            .map(|agent| self.live_agent_card(agent, now, cx))
            .collect();
        let summary_line = summary.summary_line();
        let dot_color: gpui::Hsla = if summary.waiting > 0 {
            rgb(AMBER).into()
        } else if summary.working > 0 {
            accent_color()
        } else if summary.any_done_succeeded {
            rgb(EMERALD).into()
        } else {
            rgb(crate::session_mark::FAILED).into()
        };
        let header: AnyElement = if summary.waiting > 0 {
            div()
                .flex()
                .items_center()
                .gap_2()
                .px(px(14.))
                .py_1p5()
                .child(
                    div()
                        .size(px(6.))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(dot_color),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(content(0.65))
                        .child(tr("Waiting for you")),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(content(0.45))
                        .child(summary.waiting.to_string()),
                )
                .into_any_element()
        } else {
            div()
                .id("live-agents-more")
                .debug_selector(|| "live-agents-more".into())
                .group("live-agents-more")
                .role(Role::Button)
                .aria_expanded(expanded)
                .tab_index(0)
                .focus_visible(crate::theme::focus_ring)
                .cursor_pointer()
                .w_full()
                .flex()
                .items_center()
                .gap_2()
                .px(px(14.))
                .py_1p5()
                .hover(|s| s.bg(content(0.08)))
                .child(
                    div()
                        .size(px(6.))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(dot_color),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(content(0.65))
                        .child(summary_line.clone()),
                )
                .child(
                    icon(
                        if expanded {
                            "chevron-up"
                        } else {
                            "chevron-down"
                        },
                        12.,
                    )
                    .text_color(content(0.5))
                    .group_hover("live-agents-more", |s| s.text_color(content(1.))),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.live_agents_expanded = !this.live_agents_expanded;
                    this.notify_sidebar(cx);
                }))
                .into_any_element()
        };
        let show_footer_toggle = can_expand && (summary.waiting > 0 || expanded);
        Some(
            div()
                .id("live-agents")
                .debug_selector(|| "sidebar-activity-card".into())
                .role(Role::Group)
                .aria_label(summary.aria_label())
                .flex_shrink_0()
                .px_2()
                .when(self.workspace.boxy_layout(), |d| d.pb_2())
                .child(
                    div()
                        .overflow_hidden()
                        .rounded_lg()
                        .bg(content(0.05))
                        .child(header)
                        .when(!cards.is_empty(), |d| {
                            d.child(
                                div()
                                    .id("live-agents-list")
                                    .flex()
                                    .flex_col()
                                    .gap_px()
                                    .px_1()
                                    .when(!show_footer_toggle, |d| d.pb_1())
                                    .when(expanded, |d| d.max_h(px(360.)).overflow_y_scroll())
                                    .children(cards),
                            )
                        })
                        .when(show_footer_toggle, |d| {
                            let toggle_id = if summary.waiting > 0 {
                                "live-agents-more"
                            } else {
                                "live-agents-less"
                            };
                            d.child(
                                div()
                                    .id(toggle_id)
                                    .debug_selector(move || toggle_id.into())
                                    .group("live-agents-toggle")
                                    .role(Role::Button)
                                    .aria_expanded(expanded)
                                    .cursor_pointer()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .gap_1()
                                    .px_2()
                                    .py_1p5()
                                    .text_size(px(11.))
                                    .text_color(content(0.5))
                                    .hover(|s| s.bg(content(0.08)).text_color(content(1.)))
                                    .child(
                                        icon(
                                            if expanded {
                                                "chevron-up"
                                            } else {
                                                "chevron-down"
                                            },
                                            12.,
                                        )
                                        .text_color(content(0.5))
                                        .group_hover("live-agents-toggle", |s| {
                                            s.text_color(content(1.))
                                        }),
                                    )
                                    .child(if expanded {
                                        tr("Show less").to_owned()
                                    } else {
                                        summary_line
                                    })
                                    .tab_index(0)
                                    .focus_visible(crate::theme::focus_ring)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.live_agents_expanded = !this.live_agents_expanded;
                                        this.notify_sidebar(cx);
                                    })),
                            )
                        }),
                )
                .into_any(),
        )
    }

    fn live_agent_card(
        &mut self,
        agent: LiveAgent,
        now: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = agent.id;
        let project = self.project_label(&agent.cwd);
        let elapsed = if agent.outcome.is_some() {
            agent.duration_ms.map(live_elapsed)
        } else {
            agent
                .started_at
                .map(|at| live_elapsed(now.saturating_sub(at)))
        };
        let selected = self.selected_sessions.contains(&id)
            || (self.workspace.active == Some(id) && !self.mono_active(cx));
        let status: AnyElement = if agent.needs_approval {
            icon("alert-circle", 12.)
                .text_color(rgb(AMBER))
                .into_any_element()
        } else if let Some(outcome) = agent.outcome {
            match outcome {
                Outcome::Done => icon("check", 12.).text_color(rgb(EMERALD)),
                Outcome::Failed => {
                    icon("circle-x", 12.).text_color(rgb(crate::session_mark::FAILED))
                }
            }
            .into_any_element()
        } else {
            let provider = agent.provider.clone();
            let mark = self
                .live_marks
                .entry(id)
                .or_insert_with(|| {
                    cx.new(|cx| {
                        let mut mark = SessionMark::tab(provider.clone());
                        mark.set(&provider, MarkState::Working, cx);
                        mark
                    })
                })
                .clone();
            div()
                .size(px(12.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .child(mark)
                .into_any_element()
        };
        let label = [
            Some(agent.title.clone()),
            Some(project.clone()),
            Some(agent.activity.clone()),
            elapsed.clone(),
        ]
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
        div()
            .id(("live-agent", id as usize))
            .debug_selector(move || format!("live-agent-{id}"))
            .role(Role::Button)
            .aria_label(label)
            .cursor_pointer()
            .w_full()
            .flex()
            .flex_col()
            .rounded_md()
            .px_2()
            .py_1p5()
            .when(selected, |d| d.bg(content(0.1)))
            .when(!selected, |d| d.hover(|s| s.bg(content(0.08))))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(self.project_mark(&agent.cwd, 8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.))
                            .line_height(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(content(1.))
                            .child(agent.title),
                    ),
            )
            .child(
                div()
                    .mt_1()
                    .pl_4()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .text_size(px(11.))
                    .line_height(px(14.))
                    .text_color(if agent.needs_approval {
                        rgb(AMBER).into()
                    } else {
                        match agent.outcome {
                            Some(Outcome::Done) => rgb(EMERALD).into(),
                            Some(Outcome::Failed) => rgb(crate::session_mark::FAILED).into(),
                            None => content(0.5),
                        }
                    })
                    .child(status)
                    .child(div().min_w_0().truncate().child(agent.activity)),
            )
            .child(
                div()
                    .mt_1()
                    .pl_4()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .text_size(px(11.))
                    .line_height(px(14.))
                    .text_color(content(0.45))
                    .child(provider_icon(&agent.provider, 12.))
                    .child(div().flex_1().min_w_0().truncate().child(project))
                    .children(elapsed.map(|elapsed| div().flex_shrink_0().child(elapsed))),
            )
            .tab_index(0)
            .focus_visible(crate::theme::focus_ring)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.selected_sessions.clear();
                this.selection_anchor = Some(id);
                this.open(id, window, cx);
                this.invalidate_chrome(cx);
                cx.notify();
            }))
            .into_any()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::swarm::host::UiCommand;
    use gpui::TestAppContext;
    use natsu_core::agent::Settings;

    fn add_session(shell: &mut Shell, cwd: &str, title: &str, cx: &mut Context<Shell>) -> i64 {
        let mut summary = locked(&shell.store).unwrap().create("codex", cwd).unwrap();
        summary.title = title.into();
        let _ = locked(&shell.store).unwrap().title(summary.id, title);
        let id = summary.id;
        shell.add(summary, cx);
        shell.sessions[&id].update(cx, |s, _| {
            s.summary.has_messages = true;
        });
        id
    }

    #[gpui::test]
    fn working_follows_the_last_chat_and_respects_both_visibility_settings(
        cx: &mut TestAppContext,
    ) {
        let (window, a, b) = crate::shell::tests::window(cx);
        window
            .update(cx, |shell, _, cx| {
                shell.workspace.preferences.working_agents = true;
                shell.workspace.sidebar_activity_visible = true;
                shell.unseen_finished.clear();
                shell.sessions[&a].update(cx, |s, _| s.busy = true);
                shell.sessions[&b].update(cx, |s, _| s.busy = true);
                assert!(shell.live_agents_preview(cx).is_some());
                shell.sessions[&b].update(cx, |s, _| s.busy = false);
                assert!(shell.live_agents_preview(cx).is_some());
                shell.sessions[&a].update(cx, |s, _| s.busy = false);
                assert!(shell.live_agents_preview(cx).is_none());
                shell.unseen_finished.insert(a, Outcome::Failed);
                assert!(shell.live_agents_preview(cx).is_some());
                assert_eq!(shell.live_agents(cx)[0].activity, "Failed");
                shell.unseen_finished.clear();
                shell.sessions[&a].update(cx, |s, cx| {
                    s.busy = true;
                    s.push_test_approval("req", "Approve?", cx);
                });
                assert!(shell.live_agents(cx)[0].needs_approval);
                assert!(shell.live_agents_preview(cx).is_some());
                shell.workspace.preferences.working_agents = false;
                assert!(shell.live_agents_preview(cx).is_none());
                shell.workspace.preferences.working_agents = true;
                shell.workspace.sidebar_activity_visible = false;
                assert!(shell.live_agents_preview(cx).is_none());
            })
            .unwrap();
    }

    #[gpui::test]
    fn swarm_members_never_appear_in_working_before_or_after_summary_or_when_done(
        cx: &mut TestAppContext,
    ) {
        let (window, lead, standalone) = crate::shell::tests::window(cx);
        window
            .update(cx, |shell, _, cx| {
                shell.workspace.preferences.working_agents = true;
                shell.workspace.sidebar_activity_visible = true;
                shell.sessions[&lead].update(cx, |s, _| s.busy = false);
                shell.sessions[&standalone].update(cx, |s, _| s.busy = false);
                shell.unseen_finished.clear();

                // First turn: members arrive via UiCommand::Member BEFORE any
                // team summary (UiCommand::Changed) refreshes orchestration_summaries.
                let project = shell.workspace.project.clone();
                let (m1_summary, _) = locked(&shell.store)
                    .unwrap()
                    .create_team_session("member-1", "codex", &project)
                    .unwrap();
                let (m2_summary, _) = locked(&shell.store)
                    .unwrap()
                    .create_team_session("member-2", "codex", &project)
                    .unwrap();
                let (m1, m2) = (m1_summary.id, m2_summary.id);
                shell.swarm_ui(
                    UiCommand::Member {
                        lead: Some(lead),
                        id: "member-1".into(),
                        summary: m1_summary,
                        settings: Box::new(Settings::default()),
                        created: true,
                    },
                    cx,
                );
                shell.swarm_ui(
                    UiCommand::Member {
                        lead: Some(lead),
                        id: "member-2".into(),
                        summary: m2_summary,
                        settings: Box::new(Settings::default()),
                        created: true,
                    },
                    cx,
                );
                assert!(shell.orchestration_summaries.is_empty());
                assert!(shell.orchestration_worker(m1));
                assert!(shell.orchestration_worker(m2));

                // Members alone must never show the card.
                shell.sessions[&m1].update(cx, |s, _| s.busy = true);
                shell.sessions[&m2].update(cx, |s, _| s.busy = true);
                assert!(shell.live_agents(cx).is_empty());
                assert!(shell.live_agents_preview(cx).is_none());

                // Lead + one working standalone chat produce exactly two rows,
                // with the lead shown once and members excluded.
                shell.sessions[&lead].update(cx, |s, _| s.busy = true);
                shell.sessions[&standalone].update(cx, |s, _| s.busy = true);
                let ids: Vec<i64> = shell.live_agents(cx).into_iter().map(|a| a.id).collect();
                assert_eq!(ids.len(), 2);
                assert!(ids.contains(&lead));
                assert!(ids.contains(&standalone));
                assert!(!ids.contains(&m1) && !ids.contains(&m2));

                // Unseen finished members and members needing approval never appear
                // in Working or inflate overflow counts.
                shell.sessions[&m1].update(cx, |s, cx| {
                    s.busy = true;
                    s.push_test_approval("req-1", "Approve tool?", cx);
                });
                shell.sessions[&m2].update(cx, |s, _| s.busy = false);
                shell.unseen_finished.insert(m2, Outcome::Done);

                let extra_1 = add_session(shell, "/other-project", "Other 1", cx);
                let extra_2 = add_session(shell, "/other-project", "Other 2", cx);
                let extra_3 = add_session(shell, "/third-project", "Other 3", cx);
                shell.sessions[&extra_1].update(cx, |s, cx| {
                    s.busy = true;
                    s.push_test_approval("req-2", "Need approval", cx);
                });
                shell.sessions[&extra_2].update(cx, |s, _| s.busy = true);
                shell.unseen_finished.insert(extra_3, Outcome::Done);

                let agents = shell.live_agents(cx);
                let ids: Vec<i64> = agents.iter().map(|a| a.id).collect();
                assert_eq!(ids.len(), 5, "only lead + 4 independent chats: {ids:?}");
                assert!(!ids.contains(&m1) && !ids.contains(&m2));
                // Sorting preserved: approval first, done last.
                assert_eq!(agents.first().unwrap().id, extra_1);
                assert_eq!(agents.last().unwrap().id, extra_3);
            })
            .unwrap();
    }

    #[gpui::test]
    fn resumed_swarm_members_loaded_from_store_stay_excluded_from_working(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!(
            "natsu-live-agents-resumed-{}-{}",
            std::process::id(),
            natsu_core::time::now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("natsu.db");
        let (lead, m1, m2, standalone) = {
            let store = natsu_core::store::Store::open_natsu(&path).unwrap();
            let lead = store.create("claude", "/project").unwrap().id;
            let standalone = store.create("codex", "/project").unwrap().id;
            let (m1, _) = store
                .create_team_session("swarm-m1", "codex", "/project")
                .unwrap();
            let (m2, _) = store
                .create_team_session("swarm-m2", "codex", "/project")
                .unwrap();
            let lead_id = store.persisted_session_id(lead).unwrap();
            let run = serde_json::json!({
                "version": 1,
                "id": "run-1",
                "leadId": lead_id,
                "status": "paused",
                "members": [
                    {"name": "core", "sessionId": "swarm-m1", "harness": "codex", "model": "gpt", "state": "idle"},
                    {"name": "ui", "sessionId": "swarm-m2", "harness": "codex", "model": "gpt", "state": "idle"}
                ]
            });
            store
                .save_swarm("run-1", &lead_id, &run.to_string())
                .unwrap();
            (lead, m1.id, m2.id, standalone)
        };
        let reopened = natsu_core::store::Store::open_natsu(&path).unwrap();
        let sessions = reopened.sessions().unwrap();
        let metadata = reopened.session_sidebar_metadata(&["/project".into()]);
        assert_eq!(metadata.orchestration_workers.get(&m1), Some(&lead));
        assert_eq!(metadata.orchestration_workers.get(&m2), Some(&lead));
        assert!(metadata.orchestrations[&lead].swarm);

        let store = std::sync::Arc::new(std::sync::Mutex::new(reopened));
        let window = cx.update(|cx| {
            crate::input::bind(cx);
            cx.set_global(crate::settings::Preferences::default());
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| {
                    Shell::new_with_metadata(store, sessions, "/project".into(), None, metadata, cx)
                })
            })
            .unwrap()
        });
        window
            .update(cx, |shell, _, cx| {
                shell.ensure_session(m1, cx);
                shell.ensure_session(m2, cx);
                shell.ensure_session(standalone, cx);
                shell.workspace.preferences.working_agents = true;
                shell.workspace.sidebar_activity_visible = true;
                shell.sessions[&m1].update(cx, |s, _| s.busy = true);
                shell.sessions[&m2].update(cx, |s, _| s.busy = false);
                shell.unseen_finished.insert(m2, Outcome::Done);
                shell.sessions[&standalone].update(cx, |s, _| s.busy = true);
                let ids: Vec<i64> = shell.live_agents(cx).into_iter().map(|a| a.id).collect();
                assert_eq!(ids, vec![standalone]);
                assert!(shell.live_agents_preview(cx).is_some());
            })
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn activity_summary_splits_waiting_working_and_done_and_caps_collapsed_rows(
        cx: &mut TestAppContext,
    ) {
        let (window, a, b) = crate::shell::tests::window(cx);
        window
            .update(cx, |shell, _, cx| {
                shell.workspace.preferences.working_agents = true;
                shell.workspace.sidebar_activity_visible = true;
                shell.unseen_finished.clear();
                let c = add_session(shell, "/project", "Chat C", cx);
                let d = add_session(shell, "/project", "Chat D", cx);

                // 1 waiting, 1 working, 2 done -> 1 collapsed row and "1 working · 2 done".
                shell.sessions[&a].update(cx, |s, cx| {
                    s.busy = true;
                    s.push_test_approval("req-a", "Approve?", cx);
                });
                shell.sessions[&b].update(cx, |s, _| s.busy = true);
                shell.sessions[&c].update(cx, |s, _| s.busy = false);
                shell.sessions[&d].update(cx, |s, _| s.busy = false);
                shell.unseen_finished.insert(c, Outcome::Done);
                shell.unseen_finished.insert(d, Outcome::Done);

                let summary = ActivitySummary::from_agents(&shell.live_agents(cx));
                assert_eq!(summary.waiting, 1);
                assert_eq!(summary.working, 1);
                assert_eq!(summary.done, 2);
                assert_eq!(summary.collapsed_rows(), 1);
                assert!(summary.can_expand());
                assert_eq!(summary.summary_line(), "1 working · 2 done");
                assert_eq!(summary.aria_label(), "1 waiting for you, 1 working, 2 done");

                // 3 waiting + 1 working -> capped at 2 waiting rows + "1 more · 1 working".
                shell.unseen_finished.clear();
                shell.sessions[&c].update(cx, |s, cx| {
                    s.busy = true;
                    s.push_test_approval("req-c", "Approve?", cx);
                });
                shell.sessions[&d].update(cx, |s, cx| {
                    s.busy = true;
                    s.push_test_approval("req-d", "Approve?", cx);
                });
                let summary = ActivitySummary::from_agents(&shell.live_agents(cx));
                assert_eq!(summary.waiting, 3);
                assert_eq!(summary.working, 1);
                assert_eq!(summary.collapsed_rows(), 2);
                assert_eq!(summary.summary_line(), "1 more · 1 working");

                // 10 working chats -> 0 collapsed rows, single summary line "10 working".
                for id in [a, c, d] {
                    shell.sessions[&id].update(cx, |s, _| s.busy = false);
                }
                for ix in 0..9 {
                    let id = add_session(shell, "/project", &format!("Worker {ix}"), cx);
                    shell.sessions[&id].update(cx, |s, _| s.busy = true);
                }
                let summary = ActivitySummary::from_agents(&shell.live_agents(cx));
                assert_eq!(summary.waiting, 0);
                assert_eq!(summary.working, 10);
                assert_eq!(summary.done, 0);
                assert_eq!(summary.collapsed_rows(), 0);
                assert!(summary.can_expand());
                assert_eq!(summary.summary_line(), "10 working");
            })
            .unwrap();
    }
}
