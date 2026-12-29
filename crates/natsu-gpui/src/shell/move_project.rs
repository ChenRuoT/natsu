//! Move one or more idle local sessions to another local project via a
//! searchable project picker modal.
use super::*;

pub(super) struct MoveProjectDialog {
    pub(super) ids: Vec<i64>,
    pub(super) source_cwd: String,
    pub(super) query: Entity<input::Input>,
    pub(super) active: usize,
    pub(super) error: Option<SharedString>,
    _events: Vec<Subscription>,
}

pub(super) struct MoveProjectNotice {
    pub(super) target_cwd: String,
    pub(super) session_id: i64,
    pub(super) count: usize,
    pub(super) title: String,
    _expiry: gpui::Task<()>,
}

impl Shell {
    pub(super) fn session_is_remote(&self, id: i64, cx: &App) -> bool {
        self.session_metadata(id, cx)
            .summary
            .cwd
            .starts_with("remote://")
    }

    pub(super) fn session_is_running(&self, id: i64, cx: &App) -> bool {
        let chat = self.session_metadata(id, cx);
        chat.busy || chat.needs_approval()
    }

    pub(super) fn open_move_project_dialog(
        &mut self,
        mut ids: Vec<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_preview(cx);
        let mut seen = HashSet::new();
        ids.retain(|id| {
            seen.insert(*id)
                && self.session_summaries.contains_key(id)
                && !self.deleting.contains(id)
                && !self.archiving.contains(id)
        });
        if ids.is_empty() {
            return;
        }
        if let Some(message) = self.move_project_block_reason(&ids, cx) {
            self.error = Some(message.into());
            cx.notify();
            return;
        }
        let source_cwd = self.session_metadata(ids[0], cx).summary.cwd.clone();
        let query = cx.new(|cx| {
            input::Input::field(
                tr("Search projects"),
                tr("Search projects..."),
                content(0.35),
                cx,
            )
        });
        let events = vec![
            cx.subscribe(&query, |this, _, _: &input::Changed, cx| {
                if let Some(dialog) = &mut this.move_project_dialog {
                    dialog.active = 0;
                    dialog.error = None;
                    cx.notify();
                }
            }),
            cx.subscribe_in(
                &query,
                window,
                |this, _, _: &input::Submitted, window, cx| {
                    this.confirm_active_move_project(window, cx);
                },
            ),
        ];
        window.focus(&query.read(cx).focus_handle(cx), cx);
        self.move_project_dialog = Some(MoveProjectDialog {
            ids,
            source_cwd,
            query,
            active: 0,
            error: None,
            _events: events,
        });
        cx.notify();
    }

    pub(super) fn close_move_project_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.move_project_dialog.take().is_some() {
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    fn move_project_block_reason(&self, ids: &[i64], cx: &App) -> Option<&'static str> {
        if ids.iter().any(|id| self.session_is_remote(*id, cx)) {
            return Some(tr("Remote sessions cannot be moved to a local project."));
        }
        if ids.iter().any(|id| self.session_is_running(*id, cx)) {
            return Some(if ids.len() > 1 {
                tr("Stop running work or resolve pending approvals before moving these sessions.")
            } else {
                tr("Stop running work or resolve pending approvals before moving this session.")
            });
        }
        None
    }

    pub(super) fn move_project_candidates(
        &self,
        dialog: &MoveProjectDialog,
        cx: &App,
    ) -> Vec<String> {
        let query = dialog.query.read(cx).content.trim().to_lowercase();
        let excluded: HashSet<String> = std::iter::once(dialog.source_cwd.clone())
            .chain(
                dialog
                    .ids
                    .iter()
                    .filter(|id| self.session_summaries.contains_key(id))
                    .map(|id| self.session_metadata(*id, cx).summary.cwd.clone()),
            )
            .collect();
        let mut seen = HashSet::new();
        self.workspace
            .projects
            .iter()
            .filter(|path| {
                !path.starts_with("remote://")
                    && !excluded.contains(*path)
                    && seen.insert((*path).clone())
            })
            .filter(|path| {
                query.is_empty()
                    || format!("{}\n{}", self.project_label(path), path)
                        .to_lowercase()
                        .contains(&query)
            })
            .cloned()
            .collect()
    }

    fn step_move_project(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self
            .move_project_dialog
            .as_ref()
            .map(|dialog| self.move_project_candidates(dialog, cx).len())
            .unwrap_or(0);
        if count == 0 {
            return;
        }
        if let Some(dialog) = &mut self.move_project_dialog {
            dialog.active = (dialog.active as isize + delta).clamp(0, count as isize - 1) as usize;
            cx.notify();
        }
    }

    fn confirm_active_move_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.move_project_dialog.as_ref().and_then(|dialog| {
            let candidates = self.move_project_candidates(dialog, cx);
            candidates
                .get(dialog.active)
                .or_else(|| candidates.first())
                .cloned()
        });
        if let Some(target_cwd) = target {
            self.confirm_move_sessions_to_project(target_cwd, window, cx);
        }
    }

    pub(super) fn confirm_move_sessions_to_project(
        &mut self,
        target_cwd: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ids) = self
            .move_project_dialog
            .as_ref()
            .map(|dialog| dialog.ids.clone())
        else {
            return;
        };
        if let Some(message) = self.move_project_block_reason(&ids, cx) {
            if let Some(dialog) = &mut self.move_project_dialog {
                dialog.error = Some(message.into());
            }
            cx.notify();
            return;
        }
        self.close_move_project_dialog(window, cx);
        self.move_sessions_to_project(ids, target_cwd, window, cx);
    }

    pub(super) fn move_sessions_to_project(
        &mut self,
        mut ids: Vec<i64>,
        target_cwd: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut seen = HashSet::new();
        ids.retain(|id| {
            seen.insert(*id)
                && self.session_summaries.contains_key(id)
                && !self.deleting.contains(id)
                && !self.archiving.contains(id)
        });
        if ids.is_empty() {
            return;
        }
        if let Some(message) = self.move_project_block_reason(&ids, cx) {
            self.error = Some(message.into());
            cx.notify();
            return;
        }
        let store = self.store.clone();
        let move_ids = ids.clone();
        let target = target_cwd.clone();
        let work = cx
            .background_executor()
            .spawn(async move { locked(&store)?.move_sessions_to_project(&move_ids, &target) });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(outcome) => this.apply_moved_sessions(outcome, target_cwd, window, cx),
                Err(error) => {
                    this.error = Some(tr_fmt(
                        "Could not move session: {error}",
                        &[("error", &error)],
                    ));
                    this.invalidate_chrome(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn apply_moved_sessions(
        &mut self,
        outcome: natsu_core::store::MoveSessionsResult,
        target_cwd: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if outcome.moved.is_empty() {
            return;
        }
        let mut moved_ids = Vec::with_capacity(outcome.moved.len());
        let mut first_title = String::new();
        for moved in outcome.moved {
            let id = moved.session.id;
            moved_ids.push(id);
            if first_title.is_empty() {
                first_title = self.session_metadata(id, cx).display_title();
            }
            self.session_summaries.insert(id, moved.session.clone());
            self.session_worktrees.insert(id, None);
            if let Some(view) = self.sessions.get(&id).cloned() {
                view.update(cx, |session, cx| {
                    session.project_moved(moved.session, moved.settings, cx);
                });
            }
            if self.workspace.project_focus.get(&moved.old_cwd) == Some(&id) {
                self.workspace.project_focus.remove(&moved.old_cwd);
            }
            if self
                .workspace
                .tab_of(id)
                .is_some_and(|tab| self.workspace.layout(tab).is_split())
            {
                self.workspace.close_pane(id);
            }
            self.refresh_detached_for_session(id, cx);
            self.refresh_session_mark(id, cx);
        }
        for (old_cwd, groups) in outcome.updated_groups {
            self.groups.insert(old_cwd, groups);
        }
        self.selected_sessions.retain(|id| !moved_ids.contains(id));
        if self
            .selection_anchor
            .is_some_and(|anchor| moved_ids.contains(&anchor))
        {
            self.selection_anchor = None;
        }
        if self.workspace.project != target_cwd
            && self
                .workspace
                .active
                .is_some_and(|active| moved_ids.contains(&active))
        {
            let current_project = self.workspace.project.clone();
            self.workspace.active = self.project_session_candidate(&current_project, cx);
            if let Some(next) = self.workspace.active {
                self.activate_session(next, window, cx);
            } else {
                self.ensure_project_session(window, cx);
            }
        }
        let first_id = moved_ids[0];
        let count = moved_ids.len();
        let expiry = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(8))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.move_project_notice = None;
                cx.notify();
            });
        });
        self.move_project_notice = Some(MoveProjectNotice {
            target_cwd,
            session_id: first_id,
            count,
            title: first_title,
            _expiry: expiry,
        });
        self.invalidate_chrome(cx);
        self.notify_sidebar(cx);
        self.persist(cx);
        cx.notify();
    }

    pub(super) fn move_project_notice(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let notice = self.move_project_notice.as_ref()?;
        let project_label = self.project_label(&notice.target_cwd);
        let text = if notice.count > 1 {
            tr_fmt(
                "Moved {count} sessions to {project}",
                &[("count", &notice.count), ("project", &project_label)],
            )
        } else {
            tr_fmt(
                "Moved “{title}” to {project}",
                &[("title", &notice.title), ("project", &project_label)],
            )
        };
        let session_id = notice.session_id;
        Some(
            div()
                .id("move-project-notice")
                .debug_selector(|| "move-project-notice".into())
                .flex()
                .items_center()
                .gap_3()
                .max_w_full()
                .p_3()
                .rounded_lg()
                .bg(pane_fill())
                .border_1()
                .border_color(content(0.15))
                .text_size(px(13.))
                .child(div().min_w_0().truncate().child(text))
                .child(
                    div()
                        .id("move-project-open-target")
                        .debug_selector(|| "move-project-open-target".into())
                        .role(Role::Button)
                        .aria_label(tr("Open project"))
                        .flex_shrink_0()
                        .cursor_pointer()
                        .text_color(content(0.9))
                        .hover(|s| s.underline())
                        .child(tr("Open project"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.move_project_notice = None;
                            this.open(session_id, window, cx);
                        })),
                )
                .into_any_element(),
        )
    }

    pub(super) fn move_project_modal(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dialog = self.move_project_dialog.as_ref()?;
        let multiple = dialog.ids.len() > 1;
        let heading = if multiple {
            tr_fmt(
                "Move {count} sessions to project",
                &[("count", &dialog.ids.len())],
            )
        } else {
            tr("Move to project").to_owned()
        };
        let subtitle = if multiple {
            tr_fmt("Move {count} sessions", &[("count", &dialog.ids.len())])
        } else {
            self.session_metadata(dialog.ids[0], cx).display_title()
        };
        let candidates = self.move_project_candidates(dialog, cx);
        let active = dialog.active.min(candidates.len().saturating_sub(1));
        let query_empty = dialog.query.read(cx).content.trim().is_empty();
        let viewport = window.viewport_size();
        let width = 420f32.min(viewport.width.as_f32() - 24.);
        let weak = cx.weak_entity();
        let results: AnyElement = if candidates.is_empty() {
            div()
                .id("move-project-empty")
                .debug_selector(|| "move-project-empty".into())
                .py_6()
                .px_3()
                .text_center()
                .text_size(px(12.))
                .text_color(content(0.45))
                .child(if query_empty {
                    tr("No other local projects")
                } else {
                    tr("No matching projects")
                })
                .into_any_element()
        } else {
            div()
                .id("move-project-results")
                .debug_selector(|| "move-project-results".into())
                .role(Role::ListBox)
                .max_h(px(260.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(2.))
                .children(candidates.into_iter().enumerate().map(|(ix, path)| {
                    let is_active = ix == active;
                    let label = self.project_label(&path);
                    let parent = crate::pickers::pretty_parent(&path);
                    let path_for_click = path.clone();
                    div()
                        .id(("move-project-option", ix))
                        .debug_selector(move || format!("move-project-option-{ix}"))
                        .role(Role::ListBoxOption)
                        .aria_label(label.clone())
                        .aria_description(path.clone())
                        .aria_selected(is_active)
                        .cursor_pointer()
                        .flex_shrink_0()
                        .px(px(10.))
                        .py(px(7.))
                        .rounded(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .text_color(content(if is_active { 1. } else { 0.8 }))
                        .when(is_active, |d| d.bg(content(0.1)))
                        .when(!is_active, |d| {
                            d.hover(|s| s.bg(content(0.05)).text_color(content(1.)))
                        })
                        .child(
                            div()
                                .size(px(16.))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(self.project_mark(&path, 14.)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(label),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(11.))
                                        .text_color(content(0.45))
                                        .child(if parent.is_empty() { path } else { parent }),
                                ),
                        )
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            if *hovered
                                && let Some(dialog) = &mut this.move_project_dialog
                                && dialog.active != ix
                            {
                                dialog.active = ix;
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.confirm_move_sessions_to_project(
                                path_for_click.clone(),
                                window,
                                cx,
                            );
                        }))
                }))
                .into_any_element()
        };

        let search_field = div()
            .h(px(36.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded_md()
            .border_1()
            .border_color(if dialog.error.is_some() {
                rgba(0xf8717199).into()
            } else {
                content(0.1)
            })
            .bg(content(0.05))
            .text_size(px(13.))
            .text_color(content(1.))
            .child(icon("search", 13.).text_color(content(0.4)))
            .child(div().flex_1().min_w_0().child(dialog.query.clone()));

        Some(
            div()
                .absolute()
                .size_full()
                .child(crate::modal::scrim("move-project-scrim"))
                .child(
                    popover("move-project-modal", Anchor::Center)
                        .modal_surface(self.workspace.boxy_layout())
                        .width(width)
                        .gap(0.)
                        .priority(60)
                        .on_dismiss(move |window, cx| {
                            let _ = weak
                                .update(cx, |this, cx| this.close_move_project_dialog(window, cx));
                        })
                        .child(
                            div()
                                .id("move-project-dialog")
                                .debug_selector(|| "move-project-dialog".into())
                                .role(Role::Dialog)
                                .aria_label(heading.clone())
                                .flex()
                                .flex_col()
                                .on_key_down(cx.listener(
                                    |this, event: &gpui::KeyDownEvent, window, cx| {
                                        match event.keystroke.key.as_str() {
                                            "down" => {
                                                cx.stop_propagation();
                                                this.step_move_project(1, cx);
                                            }
                                            "up" => {
                                                cx.stop_propagation();
                                                this.step_move_project(-1, cx);
                                            }
                                            "enter" => {
                                                cx.stop_propagation();
                                                this.confirm_active_move_project(window, cx);
                                            }
                                            _ => {}
                                        }
                                    },
                                ))
                                .child(
                                    div()
                                        .px_4()
                                        .pt_4()
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_size(px(14.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(content(1.))
                                                .child(heading),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .text_color(content(0.5))
                                                .truncate()
                                                .child(subtitle),
                                        ),
                                )
                                .child(
                                    div()
                                        .p_4()
                                        .flex()
                                        .flex_col()
                                        .gap_3()
                                        .child(search_field)
                                        .when_some(dialog.error.clone(), |d, error| {
                                            d.child(
                                                div()
                                                    .text_size(px(12.))
                                                    .text_color(rgb(0xf87171))
                                                    .child(error),
                                            )
                                        })
                                        .child(results),
                                )
                                .child(
                                    div().px_4().pb_3().flex().justify_end().child(
                                        div()
                                            .id("move-project-cancel")
                                            .role(Role::Button)
                                            .cursor_pointer()
                                            .px_3()
                                            .py_1p5()
                                            .rounded_md()
                                            .text_size(px(12.))
                                            .text_color(content(0.75))
                                            .hover(|s| s.bg(content(0.08)).text_color(content(1.)))
                                            .child(tr("Cancel"))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.close_move_project_dialog(window, cx);
                                            })),
                                    ),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext, WindowHandle};
    use natsu_core::store::Store;

    fn setup_move_test(cx: &mut TestAppContext) -> (WindowHandle<Shell>, i64, i64, i64) {
        let mut store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let a = store.create("claude", "/repo-a").unwrap().id;
        let b = store.create("codex", "/repo-a").unwrap().id;
        let remote = store.create("claude", "/repo-a").unwrap().id;
        store.title(a, "Auth investigation").unwrap();
        store.title(b, "Secondary cleanup").unwrap();
        store.set_pinned(&[a], true).unwrap();
        store.set_reminders(&[a], 1_900_000_000_000).unwrap();
        store
            .write_rows(
                a,
                0,
                &[
                    natsu_core::transcript::Row {
                        role: "user".into(),
                        text: "Trace login middleware".into(),
                        first: true,
                        sent_at: None,
                        delivered: false,
                    },
                    natsu_core::transcript::Row {
                        role: "assistant".into(),
                        text: "Found middleware issue.".into(),
                        first: true,
                        sent_at: None,
                        delivered: false,
                    },
                ],
            )
            .unwrap();
        let mut groups = natsu_core::session_groups::Groups::default();
        groups.create_folder(&[a, b], "folder-a".into());
        store.save_groups("/repo-a", &groups).unwrap();

        let mut summaries = store.sessions().unwrap();
        if let Some(summary) = summaries.iter_mut().find(|s| s.id == remote) {
            summary.cwd = "remote://host-1/repo-r".into();
        }
        let store = Arc::new(Mutex::new(store));
        let window = cx.add_window(|window, cx| {
            let mut shell = Shell::new(store, summaries, "/repo-a".into(), None, cx);
            shell.workspace.projects = vec![
                "/repo-a".into(),
                "/repo-b".into(),
                "/repo-gamma".into(),
                "remote://host-1/repo-r".into(),
            ];
            shell.workspace.project = "/repo-a".into();
            shell.open(a, window, cx);
            shell
        });
        cx.run_until_parked();
        (window, a, b, remote)
    }

    #[gpui::test]
    fn move_project_menu_picker_filter_handoff_and_jump_notice(cx: &mut TestAppContext) {
        let (window, a, b, remote) = setup_move_test(cx);
        window
            .update(cx, |shell, w, cx| {
                // Local session menu includes "move-project"; remote session menu hides it.
                let local_actions: Vec<_> = shell
                    .session_menu_items(a, cx)
                    .into_iter()
                    .filter_map(|item| match item {
                        MenuItem::Action(action) => Some(action.id),
                        _ => None,
                    })
                    .collect();
                assert!(local_actions.iter().any(|id| id == "move-project"));

                let remote_actions: Vec<_> = shell
                    .session_menu_items(remote, cx)
                    .into_iter()
                    .filter_map(|item| match item {
                        MenuItem::Action(action) => Some(action.id),
                        _ => None,
                    })
                    .collect();
                assert!(!remote_actions.iter().any(|id| id == "move-project"));

                // Open modal via session menu.
                shell.run_menu(MenuTarget::Session(a), "move-project", None, w, cx);
                let dialog = shell
                    .move_project_dialog
                    .as_ref()
                    .expect("move project dialog should open");
                let candidates = shell.move_project_candidates(dialog, cx);
                // Excludes current project (/repo-a) and remote project.
                assert_eq!(
                    candidates,
                    vec!["/repo-b".to_string(), "/repo-gamma".to_string()]
                );

                // Filter by query.
                dialog
                    .query
                    .update(cx, |input, cx| input.set_text("gamma".into(), cx));
                let filtered =
                    shell.move_project_candidates(shell.move_project_dialog.as_ref().unwrap(), cx);
                assert_eq!(filtered, vec!["/repo-gamma".to_string()]);

                // Confirm active filtered candidate.
                shell.confirm_active_move_project(w, cx);
                assert!(shell.move_project_dialog.is_none());
            })
            .unwrap();
        cx.run_until_parked();

        // Verify in-memory state, persistence, folder removal, handoff brief, and notice.
        window
            .update(cx, |shell, w, cx| {
                assert_eq!(shell.session_summaries[&a].cwd, "/repo-gamma");
                assert!(shell.session_summaries[&a].provider_id.is_none());
                assert!(shell.session_summaries[&a].pinned);
                assert_eq!(shell.session_summaries[&a].title, "Auth investigation");
                assert!(shell.groups["/repo-a"].folder_of(a).is_none());
                assert!(shell.groups["/repo-a"].folder_of(b).is_some());
                assert_eq!(shell.reminders.len(), 1);
                assert_eq!(shell.reminders[0].session_id, a);
                assert!(shell.move_project_notice.is_some());
                assert_eq!(
                    shell.move_project_notice.as_ref().unwrap().target_cwd,
                    "/repo-gamma"
                );

                // Handoff brief is ready on the moved session.
                let handoff = shell.sessions[&a]
                    .read(cx)
                    .settings
                    .handoff
                    .as_ref()
                    .expect("moved session with history must have handoff");
                assert_eq!(
                    handoff.reason,
                    natsu_core::agent::SwitchReason::ProjectMoved
                );
                assert!(handoff.brief.contains("Trace login middleware"));

                // Opening target via notice switches project and opens moved session.
                shell.move_project_notice = None;
                shell.open(a, w, cx);
                assert_eq!(shell.workspace.project, "/repo-gamma");
                assert_eq!(shell.workspace.active, Some(a));
            })
            .unwrap();

        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("handoff-preview-card").is_some());
    }

    #[gpui::test]
    fn move_project_blocks_busy_approval_and_remote_sessions(cx: &mut TestAppContext) {
        let (window, a, b, remote) = setup_move_test(cx);
        window
            .update(cx, |shell, w, cx| {
                // 1. Busy session is blocked.
                shell.sessions[&a].update(cx, |chat, _| chat.busy = true);
                shell.open_move_project_dialog(vec![a], w, cx);
                assert!(shell.move_project_dialog.is_none());
                assert!(shell.error.is_some());
                shell.error = None;
                shell.sessions[&a].update(cx, |chat, _| chat.busy = false);

                // 2. Session waiting for approval is blocked.
                shell.sessions[&a].update(cx, |chat, cx| {
                    chat.push_test_approval("req-1", "Run a command?", cx);
                });
                shell.open_move_project_dialog(vec![a, b], w, cx);
                assert!(shell.move_project_dialog.is_none());
                assert!(shell.error.is_some());
                shell.error = None;

                // 3. Remote session is blocked even if called directly.
                shell.open_move_project_dialog(vec![remote], w, cx);
                assert!(shell.move_project_dialog.is_none());
                assert!(shell.error.is_some());

                // Verify store was never modified.
                let stored: std::collections::HashMap<_, _> = locked(&shell.store)
                    .unwrap()
                    .sessions()
                    .unwrap()
                    .into_iter()
                    .map(|s| (s.id, s))
                    .collect();
                assert_eq!(stored[&a].cwd, "/repo-a");
                assert_eq!(stored[&b].cwd, "/repo-a");
                assert_eq!(
                    shell.session_metadata(remote, cx).summary.cwd,
                    "remote://host-1/repo-r"
                );
            })
            .unwrap();
    }
}
