use super::*;
use crate::quick_open::{Command, Picked, QuickOpen};
pub(super) struct Open {
    pub(super) picker: Entity<QuickOpen>,
    restore: Option<FocusHandle>,
    _events: Subscription,
}
impl Shell {
    pub(super) fn close_quick_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(open) = self.quick_open.take() {
            if let Some(restore) = open.restore {
                window.focus(&restore, cx);
            } else {
                self.focus_active(window, cx);
            }
        }
        cx.notify();
    }
    pub(super) fn open_quick_open(
        &mut self,
        palette: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let restore = self
            .quick_open
            .as_ref()
            .and_then(|o| o.restore.clone())
            .or_else(|| window.focused(cx));
        self.close_menu(cx);
        self.close_preview(cx);
        let picker = cx.new(|cx| {
            QuickOpen::new(
                self.working_copy().to_owned(),
                palette,
                self.workspace.classic_layout,
                cx,
            )
        });
        let events = cx.subscribe_in(
            &picker,
            window,
            |this, picker_view, event: &Picked, window, cx| match event {
                Picked::File(path) => {
                    let cwd = this.working_copy().to_owned();
                    match this.try_open_review(
                        crate::review::ReviewTab::File {
                            cwd,
                            path: path.clone(),
                        },
                        window,
                        cx,
                    ) {
                        Ok(()) if this.active_review(cx).is_some() => {
                            this.quick_open = None;
                            cx.notify();
                        }
                        Err(error) => {
                            picker_view.update(cx, |p, cx| p.set_error(Some(error), cx));
                        }
                        Ok(()) => {
                            picker_view.update(cx, |p, cx| {
                                p.set_error(Some(tr("Could not open this file").into()), cx)
                            });
                        }
                    }
                }
                Picked::Command(command) => {
                    this.close_quick_open(window, cx);
                    match command {
                        Command::New => window.dispatch_action(Box::new(NewCodex), cx),
                        Command::Project => window.dispatch_action(Box::new(OpenProject), cx),
                        Command::Model => window.dispatch_action(Box::new(SwitchModel), cx),
                        Command::Settings => window.dispatch_action(Box::new(OpenSettings), cx),
                        Command::Sidebar => window.dispatch_action(Box::new(ToggleSidebar), cx),
                        Command::Panel => window.dispatch_action(Box::new(ToggleRightPanel), cx),
                        Command::Terminal => window.dispatch_action(Box::new(ToggleTerminal), cx),
                        Command::Layout => window.dispatch_action(Box::new(ToggleLayout), cx),
                        Command::WorkspaceStyle => {
                            window.dispatch_action(Box::new(ToggleWorkspaceStyle), cx)
                        }
                        Command::FocusMainContent => {
                            window.dispatch_action(Box::new(FocusMainContent), cx)
                        }
                        Command::Plan | Command::Operator | Command::Orchestrator => {
                            if let Some(view) =
                                this.workspace.active.and_then(|id| this.sessions.get(&id))
                            {
                                view.update(cx, |v, cx| {
                                    v.toggle_mode(
                                        match command {
                                            Command::Plan => "plan",
                                            Command::Operator => "operator",
                                            _ => "orchestrator",
                                        },
                                        cx,
                                    )
                                });
                            }
                        }
                    }
                }
                Picked::Dismiss => this.close_quick_open(window, cx),
            },
        );
        window.focus(&picker.focus_handle(cx), cx);
        self.quick_open = Some(Open {
            picker,
            restore,
            _events: events,
        });
        cx.notify();
    }
    pub(super) fn quick_open_modal(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.quick_open.as_ref()?;
        let viewport = window.viewport_size();
        let width = 560f32.min(viewport.width.as_f32() - 32.);
        let anchor = Anchor::Point(gpui::point(
            px((viewport.width.as_f32() - width) / 2.),
            px((viewport.height.as_f32() * 0.16).max(32.)),
        ));
        let weak = cx.weak_entity();
        Some(
            div()
                .absolute()
                .size_full()
                .child(crate::modal::scrim("quick-open-scrim"))
                .child(
                    popover("quick-open-modal", anchor)
                        .modal_surface(self.workspace.boxy_layout())
                        .width(width)
                        .gap(0.)
                        .priority(80)
                        .on_dismiss(move |window, cx| {
                            let _ = weak.update(cx, |this, cx| this.close_quick_open(window, cx));
                        })
                        .child(open.picker.clone()),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    #[gpui::test]
    fn titlebar_search_opens_files_and_sidebar_search_opens_global_search(cx: &mut TestAppContext) {
        let (window, _, active) = crate::shell::tests::window(cx);
        window
            .update(cx, |shell, _, cx| {
                let input = shell.sessions[&active].read(cx).input.clone();
                input.update(cx, |input, cx| input.set_text("keep this draft".into(), cx));
            })
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        for classic in [false, true] {
            window
                .update(visual, |shell, _, cx| {
                    shell.workspace.classic_layout = classic;
                    shell.invalidate_chrome(cx);
                    cx.notify();
                })
                .unwrap();
            visual.run_until_parked();
            let search = visual.debug_bounds("titlebar-file-search").unwrap();
            visual.simulate_click(search.center(), Default::default());
            visual.run_until_parked();
            window
                .update(visual, |shell, w, cx| {
                    assert!(shell.quick_open.is_some());
                    assert!(shell.app_search.is_none());
                    assert_eq!(
                        shell.sessions[&active].read(cx).input.read(cx).content,
                        "keep this draft"
                    );
                    shell.close_quick_open(w, cx);
                })
                .unwrap();
            visual.run_until_parked();
            let search = visual
                .debug_bounds(if classic {
                    "sidebar-search-field"
                } else {
                    "sidebar-search-button"
                })
                .unwrap();
            visual.simulate_click(search.center(), Default::default());
            visual.run_until_parked();
            window
                .update(visual, |shell, w, cx| {
                    assert!(shell.app_search.is_some());
                    assert!(shell.quick_open.is_none());
                    shell.close_app_search(w, cx);
                })
                .unwrap();
            visual.run_until_parked();
        }
    }
    #[gpui::test]
    fn cmd_p_and_command_palette_preserve_the_composer_draft(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::input::bind(cx);
            super::super::bind_keys(cx);
            crate::popover::bind(cx);
        });
        let (window, _, active) = crate::shell::tests::window(cx);
        window
            .update(cx, |shell, w, cx| {
                let input = shell.sessions[&active].read(cx).input.clone();
                input.update(cx, |i, cx| i.set_text("keep this draft".into(), cx));
                w.focus(&input.focus_handle(cx), cx);
            })
            .unwrap();
        let modifier = if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "ctrl"
        };
        cx.simulate_keystrokes(window.into(), &format!("{modifier}-p"));
        cx.run_until_parked();
        window
            .update(cx, |shell, _, _| assert!(shell.quick_open.is_some()))
            .unwrap();
        cx.simulate_keystrokes(window.into(), "escape");
        cx.run_until_parked();
        window
            .update(cx, |shell, w, cx| {
                assert!(shell.quick_open.is_none());
                let input = &shell.sessions[&active].read(cx).input;
                assert_eq!(input.read(cx).content, "keep this draft");
                assert!(input.focus_handle(cx).is_focused(w));
            })
            .unwrap();
        cx.simulate_keystrokes(window.into(), &format!("{modifier}-shift-p"));
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                assert_eq!(
                    shell
                        .quick_open
                        .as_ref()
                        .unwrap()
                        .picker
                        .read(cx)
                        .search
                        .read(cx)
                        .content,
                    ">"
                )
            })
            .unwrap();
    }

    #[gpui::test]
    fn quick_open_from_search_switches_to_file_tab_and_preserves_search(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::input::bind(cx);
            super::super::bind_keys(cx);
            crate::popover::bind(cx);
            cx.set_reduce_motion(true);
        });
        let dir =
            std::env::temp_dir().join(format!("natsu-issue-82-qo-search-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("README.md"), "# Natsu\nneedle line\n").unwrap();
        let cwd = dir.to_string_lossy().into_owned();

        for (classic, file_tabs, search_panel) in [
            (false, "workspace", false),
            (false, "pane", false),
            (true, "workspace", false),
            (true, "pane", false),
            (false, "workspace", true),
        ] {
            let (window, _, session) = crate::shell::tests::window(cx);
            let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
            let picker = window
                .update(visual, |shell, w, cx| {
                    shell.workspace.classic_layout = classic;
                    shell.workspace.preferences.file_tabs = file_tabs.into();
                    shell.workspace.preferences.search_panel = search_panel;
                    shell.workspace.project = cwd.clone();
                    if let Some(s) = shell.sessions.get(&session) {
                        s.update(cx, |v, _| v.summary.cwd = cwd.clone());
                    }
                    if let Some(s) = shell.session_summaries.get_mut(&session) {
                        s.cwd = cwd.clone();
                    }
                    shell.open(session, w, cx);
                    shell.open_app_search(w, cx);
                    shell.app_search.as_ref().unwrap().view.update(cx, |v, cx| {
                        v.restore_draft(("README".into(), natsu_core::search::Scope::All), cx);
                    });
                    shell.invalidate_chrome(cx);
                    cx.notify();
                    shell.open_quick_open(false, w, cx);
                    shell.quick_open.as_ref().unwrap().picker.clone()
                })
                .unwrap();
            visual.run_until_parked();
            visual.update(|_, cx| {
                picker.update(cx, |_, cx| {
                    cx.emit(Picked::File("README.md".into()));
                });
            });
            visual.run_until_parked();
            window
                .update(visual, |shell, w, cx| {
                    let ctx = format!(
                        "classic={classic} file_tabs={file_tabs} search_panel={search_panel}"
                    );
                    assert!(shell.quick_open.is_none(), "Quick Open closes ({ctx})");
                    assert!(
                        shell.app_search.is_none(),
                        "Search closes when Quick Open opens a file ({ctx})"
                    );
                    assert!(
                        !shell.search_page(),
                        "Search page is no longer active ({ctx})"
                    );
                    let active_pane = shell.workspace.active.expect("a pane is active");
                    let review = shell
                        .active_review(cx)
                        .unwrap_or_else(|| panic!("file pane is active ({ctx})"));
                    if file_tabs == "workspace" {
                        assert_ne!(active_pane, session, "workspace mode opens own tab ({ctx})");
                        assert!(review.read(cx).state.chat_hidden, "{ctx}");
                    } else {
                        assert_eq!(active_pane, session, "pane mode attaches to owner ({ctx})");
                        assert!(!review.read(cx).state.chat_hidden, "{ctx}");
                    }
                    assert!(
                        matches!(shell.active_title_tab(cx), Some(TitleTab::Session(_))),
                        "active title tab switches away from Search ({ctx}), got {:?}",
                        shell.active_title_tab(cx)
                    );
                    let editor = review
                        .read(cx)
                        .active_editor()
                        .unwrap_or_else(|| panic!("file editor is mounted ({ctx})"));
                    assert!(
                        editor.read(cx).focus_handle(cx).contains_focused(w, cx),
                        "focus moves into the opened editor ({ctx})"
                    );
                    assert_eq!(
                        shell.saved_search.as_ref().map(|(q, _)| q.as_str()),
                        Some("README"),
                        "Search query draft is preserved ({ctx})"
                    );
                    if !search_panel {
                        assert!(
                            shell.visible_tabs(cx).contains(&TitleTab::Search),
                            "Search tab remains in tab strip ({ctx})"
                        );
                        shell.open_title_tab(&TitleTab::Search, w, cx);
                    } else {
                        shell.open_app_search(w, cx);
                    }
                    let reopened = shell.app_search.as_ref().unwrap().view.clone();
                    assert_eq!(reopened.read(cx).draft(cx).0, "README", "{ctx}");
                })
                .unwrap();
            if !search_panel {
                visual.run_until_parked();
                assert!(
                    visual.debug_bounds("app-search").is_some(),
                    "reopened Search renders"
                );
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn quick_open_from_app_views_and_split_switches_to_file_pane(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::input::bind(cx);
            super::super::bind_keys(cx);
            crate::popover::bind(cx);
            cx.set_reduce_motion(true);
        });
        let dir =
            std::env::temp_dir().join(format!("natsu-issue-82-qo-apps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("README.md"), "# Natsu\n").unwrap();
        let cwd = dir.to_string_lossy().into_owned();

        for file_tabs in ["pane", "workspace"] {
            for view in [
                app_views::AppView::Inbox,
                app_views::AppView::Notes,
                app_views::AppView::Automations,
            ] {
                let (window, _, session) = crate::shell::tests::window(cx);
                let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
                let picker = window
                    .update(visual, |shell, w, cx| {
                        shell.workspace.classic_layout = false;
                        shell.workspace.preferences.file_tabs = file_tabs.into();
                        shell.workspace.project = cwd.clone();
                        if let Some(s) = shell.sessions.get(&session) {
                            s.update(cx, |v, _| v.summary.cwd = cwd.clone());
                        }
                        if let Some(s) = shell.session_summaries.get_mut(&session) {
                            s.cwd = cwd.clone();
                        }
                        shell.open(session, w, cx);
                        match view {
                            app_views::AppView::Board => shell.open_board(w, cx),
                            app_views::AppView::Inbox => shell.open_inbox(w, cx),
                            app_views::AppView::Notes => shell.open_notes(w, cx),
                            app_views::AppView::Automations => shell.open_automations(w, cx),
                        }
                        shell.open_quick_open(false, w, cx);
                        shell.quick_open.as_ref().unwrap().picker.clone()
                    })
                    .unwrap();
                visual.run_until_parked();
                visual.update(|_, cx| {
                    picker.update(cx, |_, cx| {
                        cx.emit(Picked::File("README.md".into()));
                    });
                });
                visual.run_until_parked();
                window
                    .update(visual, |shell, w, cx| {
                        let ctx = format!("view={view:?} file_tabs={file_tabs}");
                        assert!(shell.quick_open.is_none(), "{ctx}");
                        assert!(
                            shell.active_app_view.is_none(),
                            "app view closes when Quick Open opens a file ({ctx})"
                        );
                        assert!(
                            matches!(shell.active_title_tab(cx), Some(TitleTab::Session(_))),
                            "active tab switches to session/file ({ctx}), got {:?}",
                            shell.active_title_tab(cx)
                        );
                        let review = shell.active_review(cx).unwrap();
                        let editor = review.read(cx).active_editor().unwrap();
                        assert!(
                            editor.read(cx).focus_handle(cx).contains_focused(w, cx),
                            "focus moves into editor ({ctx})"
                        );
                    })
                    .unwrap();
            }
        }

        // Split (side-by-side) tab: switch to Search, then Quick Open a file.
        let (window, first, second) = crate::shell::tests::window(cx);
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        let picker = window
            .update(visual, |shell, w, cx| {
                shell.workspace.classic_layout = false;
                shell.workspace.preferences.file_tabs = "pane".into();
                shell.workspace.project = cwd.clone();
                for id in [first, second] {
                    if let Some(s) = shell.sessions.get(&id) {
                        s.update(cx, |v, _| v.summary.cwd = cwd.clone());
                    }
                    if let Some(s) = shell.session_summaries.get_mut(&id) {
                        s.cwd = cwd.clone();
                    }
                }
                shell.open(first, w, cx);
                shell
                    .workspace
                    .split(second, crate::pane_layout::SplitDir::Right);
                shell.workspace.open(second);
                let split_tab = shell.workspace.tab_of(second).unwrap();
                shell.open_app_search(w, cx);
                shell.app_search.as_ref().unwrap().view.update(cx, |v, cx| {
                    v.restore_draft(("split-query".into(), natsu_core::search::Scope::All), cx);
                });
                shell.open_quick_open(false, w, cx);
                (split_tab, shell.quick_open.as_ref().unwrap().picker.clone())
            })
            .unwrap();
        let (split_tab, picker) = picker;
        visual.run_until_parked();
        visual.update(|_, cx| {
            picker.update(cx, |_, cx| {
                cx.emit(Picked::File("README.md".into()));
            });
        });
        visual.run_until_parked();
        window
            .update(visual, |shell, w, cx| {
                assert!(shell.app_search.is_none());
                assert_eq!(
                    shell.active_title_tab(cx),
                    Some(TitleTab::Session(split_tab))
                );
                let editor = shell
                    .active_review(cx)
                    .unwrap()
                    .read(cx)
                    .active_editor()
                    .unwrap();
                assert!(editor.read(cx).focus_handle(cx).contains_focused(w, cx));
                assert_eq!(
                    shell.saved_search.as_ref().map(|(q, _)| q.as_str()),
                    Some("split-query")
                );
            })
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
