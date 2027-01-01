use super::*;
impl Shell {
    pub(super) fn configure_quick_composer(&mut self, cx: &mut Context<Self>) {
        let before = self.quick.error.clone();
        if let Some(receiver) = self.quick.configure(&self.workspace.preferences) {
            self.quick.task = Some(cx.spawn(async move |this, cx| {
                while receiver.recv().await.is_ok() {
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.toggle_quick_composer(window, cx)
                    });
                }
            }));
        }
        if self.quick.error != before {
            self.mark_settings_context_dirty();
        }
    }
    fn toggle_quick_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(handle) = self.quick.window
            && handle
                .update(cx, |view, window, cx| {
                    let shown = view.shown();
                    if shown {
                        view.dismiss(window, cx);
                    }
                    shown
                })
                .unwrap_or(false)
        {
            return;
        }
        self.show_quick_composer(window, cx);
    }
    /// The project and model a fresh show starts from: the last launch while
    /// its project is still open, else the current project's defaults.
    fn quick_choice(&self, cx: &App) -> crate::quick_composer::Launch {
        let cwd = self.workspace.project.clone();
        let new = self.new_chat_choice(&cwd);
        let initial = crate::quick_composer::Launch::choice(
            cwd.clone(),
            new.kind,
            new.model,
            crate::conversation::default_access(cx),
        );
        let mut choice = self
            .quick
            .last
            .clone()
            .filter(|v| self.workspace.projects.contains(&v.cwd))
            .unwrap_or(initial);
        choice.access = crate::conversation::default_access(cx);
        choice
    }
    /// The menu bar's Quick Composer: brings the composer forward rather
    /// than dismissing it, and never raises the workspace window.
    pub(super) fn show_quick_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let choice = self.quick_choice(cx);
        let projects = self.workspace.projects.clone();
        let appearance = self.workspace.project_appearance.clone();
        if let Some(handle) = self.quick.window
            && handle
                .update(cx, |view, window, cx| {
                    view.reopen(projects.clone(), appearance.clone(), choice.clone(), cx);
                    crate::window_title::sync_window_title(window, &view.window_title(cx));
                    view.focus(window, cx);
                })
                .is_ok()
        {
            return;
        }
        let display = cx.primary_display();
        let size = gpui::size(
            px(crate::quick_composer::WIDTH),
            px(crate::quick_composer::INITIAL_HEIGHT),
        );
        // Centered, a little down from the top of the work area, like Spotlight.
        let bounds = match &display {
            Some(display) => {
                let area = display.visible_bounds();
                gpui::Bounds {
                    origin: gpui::point(
                        area.origin.x + (area.size.width - size.width) / 2.,
                        area.origin.y + area.size.height * crate::quick_composer::TOP_FRACTION,
                    ),
                    size,
                }
            }
            None => gpui::Bounds::centered(None, size, cx),
        };
        let handle = cx.open_window(
            gpui::WindowOptions {
                window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
                display_id: display.map(|d| d.id()),
                kind: gpui::WindowKind::PopUp,
                titlebar: None,
                is_resizable: false,
                is_minimizable: false,
                window_background: crate::theme::window_backdrop(true),
                app_id: Some("com.chenruot.natsu.quick-composer".into()),
                ..Default::default()
            },
            move |window, cx| {
                #[cfg(all(target_os = "macos", not(test)))]
                crate::traffic_lights::floating_panel(window, false);
                let view = cx.new(|cx| {
                    crate::quick_composer::QuickComposer::new(projects, appearance, choice, cx)
                });
                let title = view.read(cx).window_title(cx);
                crate::window_title::sync_window_title(window, &title);
                view.update(cx, |v, cx| v.focus(window, cx));
                view
            },
        );
        match handle {
            Ok(handle) => {
                let view = handle.update(cx, |_, _, cx| cx.entity()).unwrap();
                self.quick.events = Some(cx.subscribe_in(
                    &view,
                    window,
                    move |this, _, launch: &crate::quick_composer::Launch, window, cx| {
                        this.quick.last = Some(crate::quick_composer::Launch {
                            prompt: String::new(),
                            attachments: Vec::new(),
                            staged_attachments: Vec::new(),
                            ..launch.clone()
                        });
                        let _ = handle.update(cx, |view, window, cx| view.dismiss(window, cx));
                        this.launch_quick_composer(launch.clone(), window, cx);
                    },
                ));
                self.quick.window = Some(handle);
            }
            Err(e) => {
                self.quick.error = Some(e.to_string());
                self.mark_settings_context_dirty();
            }
        }
    }
    fn launch_quick_composer(
        &mut self,
        launch: crate::quick_composer::Launch,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let store = self.store.clone();
        let mut choice = launch.clone();
        let attachments = std::mem::take(&mut choice.attachments);
        crate::pickers::remember_model(choice.kind, choice.model.clone(), cx);
        let account = crate::accounts::get(cx)
            .map(|a| a.read(cx).selected(launch.kind, &launch.cwd))
            .unwrap_or_default();
        let work = cx.background_executor().spawn(async move {
            let store = locked(&store)?;
            let summary = store.create(choice.kind.id(), &choice.cwd)?;
            let settings = natsu_core::agent::Settings {
                account,
                model: choice.model,
                access: choice.access,
                effort: choice.effort,
                fast: choice.fast,
                new_worktree: choice.new_worktree,
                worktree_base: choice.worktree_base,
                worktree_cwd: choice.worktree_cwd,
                ..Default::default()
            };
            store.save_agent_settings(summary.id, &settings)?;
            let attachments = store.adopt_attachments(
                summary.id,
                &crate::quick_composer::paste_staging_dir(),
                attachments,
                &choice.staged_attachments,
            )?;
            Ok::<_, String>((summary, settings, attachments))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok((summary, settings, attachments)) => {
                    let id = summary.id;
                    if !this.workspace.projects.contains(&launch.cwd) {
                        this.workspace.projects.push(launch.cwd.clone());
                    }
                    this.add(summary, cx);
                    this.sessions[&id].update(cx, |v, cx| {
                        v.quick_attach(attachments, cx);
                        v.quick_submit(launch.prompt, settings, cx)
                    });
                    this.order.retain(|i| *i != id);
                    this.order.insert(0, id);
                    if launch.foreground {
                        this.workspace.project = launch.cwd;
                        this.close_settings(window, cx);
                        this.activate_session(id, window, cx);
                        #[cfg(all(windows, not(test)))]
                        super::tray_window::show(window, cx);
                        window.activate_window();
                        cx.activate(true);
                    }
                    this.invalidate_chrome(cx);
                    this.persist(cx);
                    cx.notify();
                }
                Err(e) => {
                    this.error = Some(e);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use natsu_core::agent::AccessMode;

    #[gpui::test]
    fn sending_with_another_access_leaves_the_default_alone(cx: &mut TestAppContext) {
        let (window, _, _) = super::super::tests::window(cx);
        cx.update(|cx| cx.set_global(crate::settings::Preferences::default()));
        window
            .update(cx, |shell, window, cx| {
                let mut launch = shell.quick_choice(cx);
                assert_eq!(launch.access, AccessMode::Supervised);
                launch.access = AccessMode::FullAccess;
                launch.prompt = "/draft fix the build".into();
                launch.foreground = false;
                shell.quick.last = Some(launch.clone());
                shell.launch_quick_composer(launch, window, cx);
                assert_eq!(shell.quick_choice(cx).access, AccessMode::Supervised);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                let new = shell.sessions[&shell.order[0]].read(cx);
                assert_eq!(new.settings.access, AccessMode::FullAccess);
                assert_eq!(
                    crate::conversation::default_access(cx),
                    AccessMode::Supervised
                );
                assert_eq!(shell.workspace.preferences.default_access, None);
            })
            .unwrap();
    }

    #[gpui::test]
    fn quick_composer_window_title_tracks_project_selection(cx: &mut TestAppContext) {
        let (window, _, _) = super::super::tests::window(cx);
        cx.update(|cx| cx.set_global(crate::settings::Preferences::default()));
        let quick = window
            .update(cx, |shell, window, cx| {
                shell.workspace.project = "/tmp/demo-project".into();
                shell.workspace.projects =
                    vec!["/tmp/demo-project".into(), "/tmp/other-app".into()];
                shell.show_quick_composer(window, cx);
                shell.quick.window.expect("quick composer window opened")
            })
            .unwrap();
        cx.run_until_parked();
        quick
            .update(cx, |_, window, _| {
                assert_eq!(
                    crate::window_title::synced_title(window).as_deref(),
                    Some("demo-project — Natsu")
                );
            })
            .unwrap();
        let mut next_choice = window
            .update(cx, |shell, _, cx| shell.quick_choice(cx))
            .unwrap();
        next_choice.cwd = "/tmp/other-app".into();
        quick
            .update(cx, |view, _, cx| {
                view.reopen(
                    vec!["/tmp/other-app".into()],
                    Default::default(),
                    next_choice,
                    cx,
                );
            })
            .unwrap();
        cx.run_until_parked();
        quick
            .update(cx, |_, window, _| {
                assert_eq!(
                    crate::window_title::synced_title(window).as_deref(),
                    Some("other-app — Natsu")
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn shell_window_title_tracks_view_priority_and_transitions(cx: &mut TestAppContext) {
        let (window, _, _) = super::super::tests::window(cx);
        window
            .update(cx, |shell, _, cx| {
                shell.workspace.preferences.window_title = "full".into();
                shell.apply_preferences(cx);
                cx.notify();
            })
            .unwrap();
        cx.run_until_parked();

        // Active conversation + project
        window
            .update(cx, |shell, window, cx| {
                let active_id = shell
                    .workspace
                    .active
                    .map(|pane| shell.workspace.session_for_pane(pane))
                    .expect("active session");
                let chat = shell.sessions[&active_id].read(cx);
                let chat_title = chat.display_title();
                let project = crate::workspace::project_name(&chat.summary.cwd);
                assert_eq!(
                    crate::window_title::synced_title(window).as_deref(),
                    Some(crate::window_title::format_title(&[&chat_title, &project]).as_str())
                );
                // Switch to AppView::Inbox
                shell.active_app_view = Some(crate::workspace::AppView::Inbox);
                cx.notify();
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, window, cx| {
                assert_eq!(
                    crate::window_title::synced_title(window).as_deref(),
                    Some("Inbox — Natsu")
                );
                // Open Settings (higher priority than AppView)
                shell.open_settings(crate::settings::Section::Appearance, window, cx);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, window, cx| {
                assert_eq!(
                    crate::window_title::synced_title(window).as_deref(),
                    Some("Appearance — Settings — Natsu")
                );
                // Switch Settings section
                shell.select_settings(crate::settings::Section::General, cx);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, window, cx| {
                assert_eq!(
                    crate::window_title::synced_title(window).as_deref(),
                    Some("General — Settings — Natsu")
                );
                // Start Onboarding (highest priority)
                shell.start_onboarding(window, cx);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |_, window, _| {
                assert_eq!(
                    crate::window_title::synced_title(window).as_deref(),
                    Some("Appearance — Setup — Natsu")
                );
            })
            .unwrap();
    }
}
