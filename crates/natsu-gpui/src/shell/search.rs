use super::*;
use crate::search::{Event, SearchView, Sources};
use natsu_core::search::Target;

pub(super) struct Open {
    pub(super) view: Entity<SearchView>,
    /// Floating command panel rather than a page with its own tab.
    pub(super) panel: bool,
    restore: Option<FocusHandle>,
    _events: Subscription,
}

impl Shell {
    /// Search is open as a page that replaces the workspace.
    pub(super) fn search_page(&self) -> bool {
        self.app_search.as_ref().is_some_and(|s| !s.panel)
    }
    /// The panel floats over whatever is open, like Quick Open, so nothing
    /// underneath is left or rearranged while searching.
    pub(super) fn search_modal(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.app_search.as_ref().filter(|s| s.panel)?;
        let viewport = window.viewport_size();
        let width = 680f32.min(viewport.width.as_f32() - 32.);
        let anchor = Anchor::Point(gpui::point(
            px((viewport.width.as_f32() - width) / 2.),
            px((viewport.height.as_f32() * 0.14).max(32.)),
        ));
        let weak = cx.weak_entity();
        Some(
            div()
                .absolute()
                .size_full()
                .child(crate::modal::scrim("app-search-scrim"))
                .child(
                    popover("app-search-modal", anchor)
                        .modal_surface(self.workspace.boxy_layout())
                        .width(width)
                        .gap(0.)
                        .priority(80)
                        .on_dismiss(move |window, cx| {
                            let _ = weak.update(cx, |this, cx| this.close_app_search(window, cx));
                        })
                        .child(open.view.clone()),
                )
                .into_any_element(),
        )
    }
    pub(super) fn leave_app_search(&mut self, cx: &mut Context<Self>) {
        if let Some(search) = self.app_search.take() {
            self.saved_search = Some(search.view.read(cx).draft(cx));
        }
    }
    /// Close search after opening a target without pulling focus back from it.
    fn dismiss_app_search_for_open(&mut self, cx: &mut Context<Self>) {
        if let Some(search) = self.app_search.take() {
            self.saved_search = Some(search.view.read(cx).draft(cx));
            self.update_chat_visibility(cx);
            if let Some(tab) = self.active_title_tab(cx) {
                self.remember_title_tab(tab);
            }
            self.persist(cx);
            self.invalidate_chrome(cx);
            cx.notify();
        }
    }
    pub(super) fn close_search_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_title_tabs(&[TitleTab::Search], None, window, cx);
    }
    pub(super) fn search_title_tab(
        &self,
        width: f32,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let active = self.app_search.is_some();
        let close = active || width >= TAB_CLOSE_MIN_WIDTH;
        div()
            .id("search-title-tab")
            .debug_selector(|| "search-title-tab".into())
            .group("search-title-tab")
            .role(Role::Tab)
            .aria_label(tr("Search"))
            .aria_selected(active)
            .cursor_pointer()
            .w(px(width))
            .h(px(TITLE_BAR_HEIGHT))
            .flex_shrink_0()
            .flex()
            .items_center()
            .relative()
            .child(
                title_tab_plate(active, false)
                    .text_color(content(if active { 1. } else { 0.5 }))
                    .w_full()
                    .min_w_0()
                    .when(close && width >= TAB_CLOSE_MIN_WIDTH, |d| d.pr_7())
                    .when(width < NARROW_TAB, |d| {
                        d.px(px(((width - TAB_TILE.w) / 2.).max(0.)))
                    })
                    .gap(px(TAB_TILE_GAP))
                    .group_hover("search-title-tab", |s| {
                        s.text_color(content(1.)).bg(title_tab_fill(active, true))
                    })
                    .child(mark_tile(
                        &TAB_TILE,
                        Face::Neutral,
                        icon("search", 14.).text_color(crate::tab_tile::tile_ink()),
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(px(TITLE_TAB_TEXT_SIZE))
                            .child(tr("Search")),
                    ),
            )
            .when(close, |d| {
                d.child(
                    div()
                        .id("close-search-tab")
                        .debug_selector(|| "close-search-tab".into())
                        .role(Role::Button)
                        .aria_label(tr("Close Search"))
                        .absolute()
                        .right_1()
                        .top(px(10.))
                        .size(px(20.))
                        .rounded_sm()
                        .flex()
                        .items_center()
                        .justify_center()
                        .opacity(0.)
                        .group_hover("search-title-tab", |s| s.opacity(1.))
                        .hover(|s| s.bg(content(0.1)))
                        .child(icon("close", 12.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .tab_index(0)
                        .focus_visible(crate::theme::focus_ring)
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.close_search_tab(window, cx);
                        })),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event, _, cx| this.start_tab_drag(TitleTab::Search, event, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.open_menu(
                        MenuTarget::SearchTab,
                        Anchor::Point(event.position),
                        window,
                        cx,
                    )
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.close_search_tab(window, cx);
                }),
            )
            .tab_index(0)
            .focus_visible(crate::theme::focus_ring)
            .on_click(cx.listener(|this, _, window, cx| {
                if std::mem::take(&mut this.skip_tab_click) {
                    return;
                }
                this.open_app_search(window, cx);
            }))
    }
    pub(super) fn close_app_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(search) = self.app_search.take() {
            self.saved_search = Some(search.view.read(cx).draft(cx));
            self.update_chat_visibility(cx);
            if let Some(restore) = search.restore {
                window.focus(&restore, cx);
            } else {
                self.focus_active(window, cx);
            }
            if let Some(tab) = self.active_title_tab(cx) {
                self.remember_title_tab(tab);
            }
            self.persist(cx);
            self.invalidate_chrome(cx);
            cx.notify();
        }
    }
    pub(super) fn open_app_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(search) = &self.app_search {
            window.focus(&search.view.focus_handle(cx), cx);
            return;
        }
        let panel = self.workspace.preferences.search_panel;
        self.close_menu(cx);
        if panel {
            if self.quick_open.is_some() {
                self.close_quick_open(window, cx);
            }
        } else {
            self.close_preview(cx);
            self.leave_app_views(cx);
            if let Some(monos) = &self.monos {
                monos.update(cx, |m, cx| m.close(cx));
            }
            if self.settings.is_some() {
                self.close_settings(window, cx);
            }
        }
        self.navigation_revision += 1;
        let restore = window.focused(cx);
        let conversations = self
            .sessions
            .values()
            .cloned()
            .chain(
                self.monos
                    .as_ref()
                    .map(|m| m.read(cx).search_conversations())
                    .unwrap_or_default(),
            )
            .collect::<Vec<_>>();
        let mut summaries: HashMap<_, _> = self
            .order
            .iter()
            .map(|&id| (id, self.session_metadata(id, cx).summary.clone()))
            .collect();
        summaries.extend(
            conversations
                .iter()
                .map(|s| (s.read(cx).summary.id, s.read(cx).summary.clone())),
        );
        let summaries = summaries.into_values().collect();
        let live = conversations
            .iter()
            // A paged Mono's saved search covers turns not loaded yet.
            .filter(|s| {
                s.read(cx).history_loaded() && s.read(cx).transcript.read(cx).history_complete()
            })
            .map(|s| {
                (
                    s.read(cx).summary.id,
                    Arc::new(s.read(cx).transcript.read(cx).history_rows().to_vec()),
                )
            })
            .collect();
        let cwd = self.working_copy().to_owned();
        let store = self.store.clone();
        let projects = self.workspace.projects.clone();
        let recent = self
            .workspace
            .recent_files
            .get(&cwd)
            .cloned()
            .unwrap_or_default();
        let view = cx.new(|cx| {
            SearchView::new(
                cwd,
                store,
                Sources {
                    summaries,
                    live,
                    projects,
                    recent,
                    classic: self.workspace.boxy_layout(),
                    panel,
                    logos: self
                        .workspace
                        .project_appearance
                        .iter()
                        .filter_map(|(path, a)| a.logo.clone().map(|logo| (path.clone(), logo)))
                        .collect(),
                },
                cx,
            )
        });
        if let Some(draft) = self.saved_search.clone() {
            view.update(cx, |v, cx| v.restore_draft(draft, cx));
        }
        let events = cx.subscribe_in(
            &view,
            window,
            |this, search_view, event: &Event, window, cx| match event {
                Event::Close => this.close_app_search(window, cx),
                Event::Open(target, query) => match target {
                    Target::Conversation(id) => {
                        this.close_app_search(window, cx);
                        this.open_search_session(*id, None, window, cx);
                    }
                    Target::Message { session, row } => {
                        this.close_app_search(window, cx);
                        this.open_search_session(*session, Some((*row, query.clone())), window, cx);
                    }
                    Target::File { path, location } => {
                        let cwd = this.working_copy().to_owned();
                        let opened = this.try_open_review(
                            crate::review::ReviewTab::File {
                                cwd,
                                path: path.clone(),
                            },
                            window,
                            cx,
                        );
                        match (opened, this.active_review(cx)) {
                            (Ok(()), Some(pane)) => {
                                if let Some((line, column)) = location {
                                    pane.update(cx, |p, cx| {
                                        p.navigate_file(*line as usize, *column as usize, cx)
                                    });
                                }
                                this.dismiss_app_search_for_open(cx);
                            }
                            (Err(error), _) => {
                                search_view.update(cx, |v, cx| v.set_open_error(Some(error), cx));
                            }
                            (Ok(()), None) => {
                                search_view.update(cx, |v, cx| {
                                    v.set_open_error(
                                        Some(tr("Could not open this file").into()),
                                        cx,
                                    )
                                });
                            }
                        }
                    }
                    Target::Project(path) => {
                        this.close_app_search(window, cx);
                        this.select_project(path.clone(), window, cx);
                    }
                },
            },
        );
        window.focus(&view.focus_handle(cx), cx);
        self.app_search = Some(Open {
            view,
            panel,
            restore,
            _events: events,
        });
        if panel {
            cx.notify();
            return;
        }
        self.remember_title_tab(TitleTab::Search);
        self.reveal_active_tab(cx);
        self.update_chat_visibility(cx);
        self.persist(cx);
        self.invalidate_chrome(cx);
        cx.notify();
    }
    fn open_search_session(
        &mut self,
        id: i64,
        jump: Option<(usize, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(view) = self.ensure_session(id, cx) {
            self.open(id, window, cx);
            if let Some((row, query)) = jump {
                view.update(cx, |v, cx| v.reveal_search(row, query, cx));
            }
            return;
        }
        if let Some(monos) = &self.monos
            && let Some(view) = monos.update(cx, |m, cx| m.open_search_session(id, window, cx))
        {
            if let Some((row, query)) = jump {
                view.update(cx, |v, cx| v.reveal_search(row, query, cx));
            }
            return;
        }
        let store = self.store.clone();
        let revision = self.navigation_revision;
        let work = cx.background_executor().spawn(async move {
            locked(&store)?
                .sessions()?
                .into_iter()
                .find(|s| s.id == id)
                .ok_or_else(|| tr("Conversation no longer exists").to_owned())
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.navigation_revision != revision {
                    return;
                }
                match result {
                    Ok(summary) => {
                        this.add(summary, cx);
                        this.open(id, window, cx);
                        if let Some((row, query)) = jump {
                            this.sessions[&id].update(cx, |v, cx| v.reveal_search(row, query, cx));
                        }
                    }
                    Err(error) => {
                        this.error = Some(error);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }
    pub(super) fn sync_mono_search(&mut self, cx: &mut Context<Self>) {
        let Some(search) = &self.app_search else {
            return;
        };
        let views = self
            .monos
            .as_ref()
            .map(|m| m.read(cx).search_conversations())
            .unwrap_or_default();
        for view in views {
            let transcript = view.read(cx).transcript.read(cx);
            if !transcript.history_complete() {
                continue;
            }
            let rows = Arc::new(transcript.history_rows().to_vec());
            let summary = view.read(cx).summary.clone();
            search
                .view
                .update(cx, |v, cx| v.update_session(summary, rows, cx));
        }
    }
    pub(super) fn sync_search_session(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(search) = &self.app_search else {
            return;
        };
        let Some(session) = self.sessions.get(&id) else {
            return;
        };
        let session = session.read(cx);
        let transcript = session.transcript.read(cx);
        if !transcript.history_complete() {
            return;
        }
        let summary = session.summary.clone();
        let rows = Arc::new(transcript.history_rows().to_vec());
        search
            .view
            .update(cx, |v, cx| v.update_session(summary, rows, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    #[gpui::test]
    fn app_search_restores_draft_and_opens_cross_project_result(cx: &mut TestAppContext) {
        cx.update(|cx| {
            input::bind(cx);
            super::super::bind_keys(cx);
            cx.set_reduce_motion(true);
        });
        let (window, a, b) = crate::shell::tests::window(cx);
        window
            .update(cx, |shell, w, cx| {
                shell.open(b, w, cx);
                let input = shell.sessions[&b].read(cx).input.clone();
                input.update(cx, |i, cx| i.set_text("preserve this draft".into(), cx));
                w.focus(&input.focus_handle(cx), cx);
                shell.sessions[&a]
                    .update(cx, |v, _| v.summary.title = "Needle conversation".into());
                shell.focus_search(w, cx);
            })
            .unwrap();
        cx.run_until_parked();
        cx.refresh().unwrap();
        window
            .update(cx, |shell, w, cx| {
                let view = &shell.app_search.as_ref().unwrap().view;
                assert!(view.focus_handle(cx).is_focused(w));
            })
            .unwrap();
        cx.simulate_keystrokes(window.into(), "escape");
        cx.run_until_parked();
        window
            .update(cx, |shell, w, cx| {
                assert!(shell.app_search.is_none());
                let input = &shell.sessions[&b].read(cx).input;
                assert_eq!(input.read(cx).content, "preserve this draft");
                assert!(input.focus_handle(cx).is_focused(w));
                shell.focus_search(w, cx);
            })
            .unwrap();
        cx.run_until_parked();
        cx.simulate_input(window.into(), "Needle");
        cx.run_until_parked();
        cx.simulate_keystrokes(window.into(), "enter");
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                assert!(shell.app_search.is_none());
                assert_eq!(shell.workspace.active, Some(a));
                assert_eq!(shell.workspace.project, "/work/another-project");
                assert_eq!(
                    shell.sessions[&b].read(cx).input.read(cx).content,
                    "preserve this draft"
                );
            })
            .unwrap();
    }
    #[gpui::test]
    fn app_search_shares_tab_sizing_order_cycle_and_close(cx: &mut TestAppContext) {
        cx.update(|cx| {
            input::bind(cx);
            super::super::bind_keys(cx);
            cx.set_reduce_motion(true);
        });
        let (window, _, _) = crate::shell::tests::window(cx);
        window
            .update(cx, |shell, w, cx| {
                for _ in 0..10 {
                    let summary = locked(&shell.store)
                        .unwrap()
                        .create("codex", &shell.workspace.project)
                        .unwrap();
                    let id = summary.id;
                    shell.add(summary, cx);
                    shell.open(id, w, cx);
                }
                shell.open_app_search(w, cx);
                assert_eq!(shell.visible_tabs(cx).last(), Some(&TitleTab::Search));
                assert_eq!(shell.active_title_tab(cx), Some(TitleTab::Search));
            })
            .unwrap();
        cx.run_until_parked();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let strip = visual.debug_bounds("title-tab-strip").unwrap();
        let search = visual.debug_bounds("search-title-tab").unwrap();
        let new = visual.debug_bounds("new-tab").unwrap();
        assert!(
            new.right() <= strip.right(),
            "Search and every session must fit before the new-tab button"
        );
        assert!(search.right() <= new.left());
        assert!(
            new.left() - search.right() <= px(4.5),
            "Search uses the same 2px gap and button margin"
        );
        assert_eq!(search.size.width, px(SELECTED_TAB_MIN_WIDTH));
        window
            .update(visual, |shell, w, cx| {
                assert_eq!(shell.tab_scroll.max_offset().x, px(0.));
                shell.cycle(-1, w, cx);
                assert!(shell.app_search.is_none());
                assert!(matches!(
                    shell.active_title_tab(cx),
                    Some(TitleTab::Session(_))
                ));
                shell.cycle(1, w, cx);
                assert!(shell.app_search.is_some());
                shell.reorder_title_tab(&TitleTab::Search, 0, cx);
                assert_eq!(shell.visible_tabs(cx).first(), Some(&TitleTab::Search));
                shell.run_title_tab_menu(TitleTab::Search, "right", w, cx);
                assert_eq!(shell.visible_tabs(cx), vec![TitleTab::Search]);
                assert!(shell.app_search.is_some());
                shell.close_search_tab(w, cx);
                assert!(!shell.workspace.title_order.contains(&TitleTab::Search));
                assert!(shell.app_search.is_none() && shell.saved_search.is_none());
            })
            .unwrap();
        visual.run_until_parked();
    }
    #[gpui::test]
    fn tab_cycles_search_scopes_without_leaving_the_field(cx: &mut TestAppContext) {
        use natsu_core::search::Scope;
        cx.update(|cx| {
            input::bind(cx);
            super::super::bind_keys(cx);
            cx.set_reduce_motion(true);
        });
        for panel in [false, true] {
            let (window, _, _) = crate::shell::tests::window(cx);
            window
                .update(cx, |shell, window, cx| {
                    shell.workspace.preferences.search_panel = panel;
                    shell.open_app_search(window, cx);
                })
                .unwrap();
            cx.run_until_parked();
            let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
            visual.simulate_input("scope query");
            for (key, scope) in [
                ("tab", Scope::Conversations),
                ("tab", Scope::Files),
                ("tab", Scope::Projects),
                ("tab", Scope::All),
                ("shift-tab", Scope::Projects),
                ("shift-tab", Scope::Files),
                ("shift-tab", Scope::Conversations),
                ("shift-tab", Scope::All),
            ] {
                visual.simulate_keystrokes(key);
                window
                    .update(visual, |shell, window, cx| {
                        let search = &shell.app_search.as_ref().unwrap().view;
                        assert_eq!(
                            search.read(cx).draft(cx),
                            ("scope query".into(), scope),
                            "panel={panel}"
                        );
                        assert!(search.focus_handle(cx).is_focused(window));
                    })
                    .unwrap();
            }
        }
    }

    #[gpui::test]
    fn search_panel_preference_floats_over_the_workspace_without_a_tab(cx: &mut TestAppContext) {
        cx.update(|cx| {
            input::bind(cx);
            super::super::bind_keys(cx);
            cx.set_reduce_motion(true);
        });
        let (window, _, active) = crate::shell::tests::window(cx);
        let tabs = window
            .update(cx, |shell, w, cx| {
                assert!(
                    !shell.workspace.preferences.search_panel,
                    "search opens as a page by default"
                );
                shell.workspace.preferences.search_panel = true;
                let tabs = shell.visible_tabs(cx);
                shell.open_app_search(w, cx);
                tabs
            })
            .unwrap();
        cx.run_until_parked();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        assert!(visual.debug_bounds("app-search").is_some());
        assert!(visual.debug_bounds("title-tab-strip").is_some());
        window
            .update(visual, |shell, _, cx| {
                assert!(!shell.search_page());
                assert_eq!(shell.visible_tabs(cx), tabs);
                assert!(!shell.workspace.title_order.contains(&TitleTab::Search));
                assert_eq!(shell.active_title_tab(cx), Some(TitleTab::Session(active)));
            })
            .unwrap();
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        window
            .update(visual, |shell, w, cx| {
                assert!(shell.app_search.is_none());
                assert!(shell.saved_search.is_some());
                // Switching back to the page style takes effect on the next open.
                shell.workspace.preferences.search_panel = false;
                shell.open_app_search(w, cx);
                assert!(shell.search_page());
                assert_eq!(shell.active_title_tab(cx), Some(TitleTab::Search));
            })
            .unwrap();
    }

    #[gpui::test]
    fn search_file_open_with_no_active_chat_opens_file_at_match(cx: &mut TestAppContext) {
        cx.update(|cx| {
            input::bind(cx);
            super::super::bind_keys(cx);
            cx.set_reduce_motion(true);
        });
        let (window, _, _) = crate::shell::tests::window(cx);
        let folder = std::env::temp_dir().join(format!("natsu-issue-82-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let target = folder.join("sample.txt");
        std::fs::write(&target, "alpha\nbeta needle\ngamma\n").unwrap();
        let cwd = folder.to_string_lossy().into_owned();
        let view = window
            .update(cx, |shell, w, cx| {
                shell.workspace.project = cwd.clone();
                shell.workspace.tabs.clear();
                shell.workspace.active = None;
                shell.open_app_search(w, cx);
                let view = shell.app_search.as_ref().unwrap().view.clone();
                view.update(cx, |v, cx| {
                    v.restore_draft(("needle".into(), natsu_core::search::Scope::All), cx);
                });
                view
            })
            .unwrap();
        // Emit outside `window.update` so GPUI delivers the subscription to Shell.
        cx.update(|cx| {
            view.update(cx, |_, cx| {
                cx.emit(Event::Open(
                    Target::File {
                        path: "sample.txt".into(),
                        location: Some((2, 6)),
                    },
                    "needle".into(),
                ));
            });
        });
        cx.run_until_parked();
        window
            .update(cx, |shell, w, cx| {
                assert!(
                    shell.active_review(cx).is_some(),
                    "opening a file from search with workspace.active = None must open a review pane"
                );
                assert!(
                    shell.app_search.is_none(),
                    "search closes after the file pane is opened"
                );
                assert_eq!(
                    shell.saved_search.as_ref().map(|(q, _)| q.as_str()),
                    Some("needle"),
                    "returning to search retains the last query"
                );
                assert!(
                    shell.visible_tabs(cx).contains(&TitleTab::Search),
                    "Search tab remains in the tab strip"
                );
                // Re-open Search via the tab: query is restored.
                shell.open_title_tab(&TitleTab::Search, w, cx);
                let reopened = shell.app_search.as_ref().unwrap().view.clone();
                assert_eq!(reopened.read(cx).draft(cx).0, "needle");
            })
            .unwrap();
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[gpui::test]
    fn search_file_open_across_project_switch_and_top_bar_mode_keeps_search_and_results(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            input::bind(cx);
            super::super::bind_keys(cx);
            cx.set_reduce_motion(true);
        });
        let (window, _, session_a) = crate::shell::tests::window(cx);
        let dir = std::env::temp_dir().join(format!("natsu-issue-82-proj-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let proj_a = dir.join("a");
        let proj_b = dir.join("b");
        std::fs::create_dir_all(&proj_a).unwrap();
        std::fs::create_dir_all(&proj_b).unwrap();
        std::fs::write(proj_a.join("hit.txt"), "one\nneedle two\nthree\n").unwrap();
        let cwd_a = proj_a.to_string_lossy().into_owned();
        let cwd_b = proj_b.to_string_lossy().into_owned();
        let view = window
            .update(cx, |shell, w, cx| {
                shell.workspace.classic_layout = false;
                shell.workspace.preferences.search_panel = false;
                shell.workspace.preferences.file_tabs = "workspace".into();
                shell.workspace.projects = vec![cwd_a.clone(), cwd_b.clone()];
                shell.workspace.project = cwd_a.clone();
                if let Some(s) = shell.sessions.get(&session_a) {
                    s.update(cx, |v, _| v.summary.cwd = cwd_a.clone());
                }
                if let Some(s) = shell.session_summaries.get_mut(&session_a) {
                    s.cwd = cwd_a.clone();
                }
                // Open Search in project A, enter query, switch to B, then back to A.
                shell.open_app_search(w, cx);
                shell.app_search.as_ref().unwrap().view.update(cx, |v, cx| {
                    v.restore_draft(("needle".into(), natsu_core::search::Scope::All), cx);
                });
                shell.select_project(cwd_b.clone(), w, cx);
                shell.select_project(cwd_a.clone(), w, cx);
                assert!(shell.app_search.is_some());
                assert!(
                    shell.workspace.active.is_none(),
                    "returning to a project whose remembered tab is Search leaves active empty"
                );
                shell.app_search.as_ref().unwrap().view.clone()
            })
            .unwrap();
        cx.update(|cx| {
            view.update(cx, |_, cx| {
                cx.emit(Event::Open(
                    Target::File {
                        path: "hit.txt".into(),
                        location: Some((2, 1)),
                    },
                    "needle".into(),
                ));
            });
        });
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                let pane = shell
                    .active_review(cx)
                    .expect("file opens in top-bar mode even when active was None");
                assert!(pane.read(cx).state.chat_hidden);
                assert!(shell.app_search.is_none());
                assert_eq!(
                    shell.saved_search.as_ref().map(|(q, _)| q.as_str()),
                    Some("needle")
                );
            })
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn search_keeps_results_and_shows_error_when_file_open_fails(cx: &mut TestAppContext) {
        cx.update(|cx| {
            input::bind(cx);
            super::super::bind_keys(cx);
            cx.set_reduce_motion(true);
        });
        let (window, _, _) = crate::shell::tests::window(cx);
        let view = window
            .update(cx, |shell, w, cx| {
                shell.workspace.tabs.clear();
                shell.workspace.active = None;
                shell.start_onboarding(w, cx);
                shell.open_app_search(w, cx);
                shell.app_search.as_ref().unwrap().view.clone()
            })
            .unwrap();
        cx.update(|cx| {
            view.update(cx, |_, cx| {
                cx.emit(Event::Open(
                    Target::File {
                        path: "missing.txt".into(),
                        location: None,
                    },
                    "missing".into(),
                ));
            });
        });
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                assert!(shell.active_review(cx).is_none());
                assert!(
                    shell.app_search.is_some(),
                    "search stays open when opening the file fails"
                );
                let error = shell
                    .app_search
                    .as_ref()
                    .unwrap()
                    .view
                    .read(cx)
                    .open_error();
                assert!(
                    error.is_some(),
                    "search records a one-line error when opening fails"
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn quick_open_and_file_explorer_open_files_when_all_chat_tabs_are_closed(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            input::bind(cx);
            super::super::bind_keys(cx);
            cx.set_reduce_motion(true);
        });
        let (window, _, _) = crate::shell::tests::window(cx);
        let dir = std::env::temp_dir().join(format!("natsu-issue-82-qo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("alpha.txt"), "hello\nmatch line\n").unwrap();
        std::fs::write(dir.join("beta.txt"), "world\nexplorer match\n").unwrap();
        let cwd = dir.to_string_lossy().into_owned();
        let picker = window
            .update(cx, |shell, w, cx| {
                shell.workspace.project = cwd.clone();
                shell.workspace.tabs.clear();
                shell.workspace.active = None;
                // Quick Open path
                shell.open_quick_open(false, w, cx);
                shell.quick_open.as_ref().unwrap().picker.clone()
            })
            .unwrap();
        cx.update(|cx| {
            picker.update(cx, |_, cx| {
                cx.emit(crate::quick_open::Picked::File("alpha.txt".into()));
            });
        });
        cx.run_until_parked();
        let explorer = window
            .update(cx, |shell, w, cx| {
                assert!(
                    shell.active_review(cx).is_some(),
                    "Quick Open opens a file even when all chat tabs are closed"
                );
                assert!(shell.quick_open.is_none());

                // File Explorer path (close everything again)
                shell.workspace.tabs.clear();
                shell.workspace.active = None;
                shell.reviews.clear();
                shell.workspace.reviews.clear();
                shell.ensure_right_panel(w, cx);
                shell
                    .right_panel
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .explorer
                    .clone()
            })
            .unwrap();
        cx.update(|cx| {
            explorer.update(cx, |_, cx| {
                cx.emit(crate::explorer::OpenFile("beta.txt".into()));
            });
        });
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                assert!(
                    shell.active_review(cx).is_some(),
                    "File Explorer opens a file even when all chat tabs are closed"
                );
            })
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
