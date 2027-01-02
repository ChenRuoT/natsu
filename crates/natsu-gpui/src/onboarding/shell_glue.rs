//! The shell's side of first-launch onboarding: it shows the setup in place
//! of the workspace, applies each preference as it changes, and opens the
//! chosen folders (with their imported conversations) when setup ends.
//!
//! Declared from `shell.rs` as a child module so it can reach the shell's
//! private state; the setup itself lives in `crate::onboarding`.
use super::*;
use crate::onboarding::{Onboarding, OnboardingEvent};

pub(super) struct State {
    pub(super) view: Entity<Onboarding>,
    _events: Subscription,
    _step_watch: Subscription,
}

impl Shell {
    /// Shows the setup over the workspace. Call once, for a database
    /// `natsu_core::onboarding::needed` says has never been used.
    pub(crate) fn start_onboarding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let prefs = self.workspace.preferences.clone();
        let view = cx.new(|cx| Onboarding::new(store, prefs, cx));
        // Restore listed the launch folder as a project. It is only the
        // fallback when setup ends without a chosen folder.
        self.workspace.projects.clear();
        self.show_onboarding(view, window, cx);
        // Also what the quit hook saves if the window closes mid-setup.
        self.save_state(cx);
    }

    /// The workspace as saved. During setup no project is: setup is not done
    /// until a saved project or session says the database is in use.
    pub(super) fn saved_workspace(&self) -> String {
        if self.onboarding.is_none() {
            return serde_json::to_string(&self.workspace).unwrap();
        }
        let mut state = serde_json::to_value(&self.workspace).unwrap();
        state["project"] = "".into();
        state["projects"] = serde_json::json!([]);
        state["archived_projects"] = serde_json::json!([]);
        state.to_string()
    }

    pub(super) fn show_onboarding(
        &mut self,
        view: Entity<Onboarding>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let events = cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
            OnboardingEvent::Preferences(prefs) => {
                this.workspace.preferences = *prefs.clone();
                this.apply_preferences(cx);
                this.persist(cx);
                this.invalidate_chrome(cx);
                cx.notify();
            }
            OnboardingEvent::Done(paths) => this.finish_onboarding(paths.clone(), window, cx),
        });
        let mut step_was = view.read(cx).step;
        let step_watch = cx.observe(&view, move |_, view, cx| {
            let step = view.read(cx).step;
            if step != step_was {
                step_was = step;
                cx.notify();
            }
        });
        window.focus(&view.focus_handle(cx), cx);
        self.onboarding = Some(State {
            view,
            _events: events,
            _step_watch: step_watch,
        });
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn onboarding_open(&self) -> bool {
        self.onboarding.is_some()
    }

    fn finish_onboarding(
        &mut self,
        paths: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Ok(store) = locked(&self.store)
            && let Err(error) = natsu_core::onboarding::finish(&store)
        {
            eprintln!("Cannot record that setup finished: {error}");
        }
        self.onboarding = None;
        self.adopt_imported_sessions(cx);
        // Nothing chosen: the launch folder, as on any launch without setup.
        let paths = if paths.is_empty() {
            vec![self.workspace.project.clone()]
        } else {
            paths
        };
        for path in &paths {
            self.workspace.add_project(path);
        }
        // An empty local folder opens an editor without a history entry.
        self.select_project(paths[0].clone(), window, cx);
        self.persist(cx);
        self.invalidate_chrome(cx);
        cx.notify();
    }

    /// Conversations the setup imported into the database since launch.
    fn adopt_imported_sessions(&mut self, cx: &mut Context<Self>) {
        let summaries = match locked(&self.store).and_then(|store| store.sessions()) {
            Ok(summaries) => summaries,
            Err(error) => {
                eprintln!("Cannot read imported conversations: {error}");
                return;
            }
        };
        for summary in summaries {
            if self.session_summaries.contains_key(&summary.id)
                || self
                    .monos
                    .as_ref()
                    .is_some_and(|m| m.read(cx).is_mono_session(summary.id))
            {
                continue;
            }
            self.order.push(summary.id);
            self.session_summaries.insert(summary.id, summary);
        }
        self.notify_sidebar(cx);
    }

    /// The setup in place of the workspace, while it is open.
    pub(super) fn onboarding_root(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let view = self.onboarding.as_ref()?.view.clone();
        let prefs = self.workspace.preferences.clone();
        view.update(cx, |view, cx| view.set_preferences(&prefs, cx));
        let root = div()
            .id("natsu-first-launch")
            .relative()
            .size_full()
            .bg(shell_fill())
            .text_color(content(1.))
            .font_family(crate::fonts::UI)
            .on_action(
                cx.listener(|this, _: &crate::MenuQuit, window, cx| this.request_quit(window, cx)),
            )
            .on_action(cx.listener(|this, _: &crate::Quit, window, cx| {
                this.handle_quit_shortcut(false, window, cx)
            }))
            .capture_key_up(cx.listener(|this, event: &gpui::KeyUpEvent, _, cx| {
                this.handle_quit_key_up(event, cx);
            }))
            .on_modifiers_changed(cx.listener(
                |this, event: &gpui::ModifiersChangedEvent, _, cx| {
                    this.handle_quit_modifiers_changed(event, cx);
                },
            ))
            .child(view)
            // Sign in… opens the accounts dialog above the setup.
            .children(crate::accounts::get(cx))
            .children(crate::command_run::get(cx))
            .children(self.quit_shortcut_notice(cx).map(|notice| {
                gpui::deferred(
                    div()
                        .absolute()
                        .top(px(12.))
                        .right(px(12.))
                        .w(px(360.))
                        .max_w(px((self.viewport_width - 24.).max(0.)))
                        .flex()
                        .flex_col()
                        .items_end()
                        .child(notice),
                )
                .with_priority(110)
            }));
        #[cfg(target_os = "linux")]
        let caption = self.client_decorations;
        #[cfg(target_os = "windows")]
        let caption = WINDOWS_CONTROLS;
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        let root = root
            .when(caption && !self.fullscreen, |root| {
                root.child(window_chrome::controls(
                    window,
                    cx.listener(|this, _, window, cx| this.request_quit(window, cx)),
                ))
            })
            .children(window_chrome::resize_handles(window));
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        let _ = window;
        Some(root.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, WindowHandle};
    use natsu_core::store::Store;
    use std::sync::{Arc, Mutex};

    fn shell_for(store: Store, cx: &mut TestAppContext) -> WindowHandle<Shell> {
        let summaries = store.sessions().unwrap();
        let database = Arc::new(Mutex::new(store));
        cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| Shell::new(database, summaries, "/work/natsu".into(), None, cx))
            })
            .unwrap()
        })
    }

    fn assert_fresh_editor(shell: &Shell, project: &str, cx: &App) -> i64 {
        let id = shell.workspace.active.expect("setup should open an editor");
        let editor = shell.sessions[&id].read(cx);
        assert_eq!(editor.summary.cwd, project);
        assert!(!editor.summary.has_messages);
        let store = locked(&shell.store).unwrap();
        assert!(store.sessions().unwrap().is_empty());
        // Restart before the first send. Restore the selected folder and
        // discard the transient tab whose ID has no history entry.
        let saved = store.ui_state().unwrap().unwrap();
        let restored = Workspace::restore(Some(&saved), &[], "/different-launch-folder");
        assert_eq!(restored.project, project);
        assert!(restored.projects.iter().any(|p| p == project));
        assert!(restored.active.is_none());
        assert!(restored.tabs.is_empty());
        assert!(natsu_core::onboarding::completed(&store));
        assert!(!natsu_core::onboarding::needed(&store));
        id
    }

    #[gpui::test]
    fn quitting_during_setup_asks_about_a_running_install(cx: &mut TestAppContext) {
        let store = Store::open_natsu(std::path::Path::new(":memory:")).unwrap();
        let window = shell_for(store, cx);
        window
            .update(cx, |shell, window, cx| {
                shell.start_onboarding(window, cx);
                crate::command_run::open(
                    crate::command_run::Request {
                        title: "Install Example".into(),
                        subject: "Example".into(),
                        command: "example --install",
                        page: "https://example.com",
                        program: Arc::new(|| Ok(("example".into(), Vec::new()))),
                        check: Arc::new(|| false),
                        succeeded: std::rc::Rc::new(|_| {}),
                        next: None,
                    },
                    window,
                    cx,
                );
            })
            .unwrap();
        cx.run_until_parked();
        let cx = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        let run = cx.debug_bounds("command-run-start").unwrap().center();
        cx.simulate_click(run, gpui::Modifiers::default());
        cx.run_until_parked();
        cx.dispatch_action(crate::MenuQuit);
        cx.run_until_parked();
        let (_, detail) = cx.pending_prompt().expect("quitting asks first");
        assert!(detail.contains("Install Example"), "{detail}");
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
    }

    #[gpui::test]
    fn onboarding_shows_on_a_fresh_store_and_not_after_it_is_done(cx: &mut TestAppContext) {
        let store = Store::open_natsu(std::path::Path::new(":memory:")).unwrap();
        assert!(natsu_core::onboarding::needed(&store));
        let window = shell_for(store, cx);
        window
            .update(cx, |shell, window, cx| shell.start_onboarding(window, cx))
            .unwrap();
        cx.refresh().unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                assert!(shell.onboarding_open());
                let view = shell.onboarding.as_ref().unwrap().view.clone();
                view.update(cx, |view, cx| view.skip(cx));
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                assert!(!shell.onboarding_open());
                assert_eq!(shell.workspace.projects, ["/work/natsu"]);
                assert_eq!(shell.workspace.project, "/work/natsu");
                assert_fresh_editor(shell, "/work/natsu", cx);
            })
            .unwrap();
        cx.refresh().unwrap();
        cx.run_until_parked();
    }

    #[gpui::test]
    fn closing_mid_setup_leaves_nothing_and_setup_shows_again(cx: &mut TestAppContext) {
        let store = Store::open_natsu(std::path::Path::new(":memory:")).unwrap();
        let window = shell_for(store, cx);
        window
            .update(cx, |shell, window, cx| shell.start_onboarding(window, cx))
            .unwrap();
        cx.refresh().unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                let view = shell.onboarding.as_ref().unwrap().view.clone();
                view.update(cx, |view, cx| {
                    view.change(cx, |prefs| prefs.ui_font = "serif".into());
                });
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, _| {
                assert!(shell.onboarding_open());
                // What the quit hook writes when the window closes now.
                let quit = shell.latest_state.lock().unwrap().clone();
                let store = locked(&shell.store).unwrap();
                let saved = store.ui_state().unwrap().unwrap();
                for raw in [&quit, &saved] {
                    let state: serde_json::Value = serde_json::from_str(raw).unwrap();
                    assert_eq!(state["project"], "");
                    assert_eq!(state["projects"], serde_json::json!([]));
                    assert_eq!(state["preferences"]["ui_font"], "serif");
                }
                store.save_ui_state(&quit).unwrap();
                assert!(store.sessions().unwrap().is_empty());
                // The next launch asks again.
                assert!(natsu_core::onboarding::needed(&store));
            })
            .unwrap();
    }

    #[gpui::test]
    fn a_used_store_never_asks_for_setup(cx: &mut TestAppContext) {
        let store = Store::open_natsu(std::path::Path::new(":memory:")).unwrap();
        store.create("codex", "/work/natsu").unwrap();
        assert!(!natsu_core::onboarding::needed(&store));
        let window = shell_for(store, cx);
        cx.refresh().unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, _| assert!(!shell.onboarding_open()))
            .unwrap();
    }

    #[gpui::test]
    fn setup_preferences_apply_to_the_workspace_and_chosen_folders_open(cx: &mut TestAppContext) {
        let store = Store::open_natsu(std::path::Path::new(":memory:")).unwrap();
        let window = shell_for(store, cx);
        window
            .update(cx, |shell, window, cx| shell.start_onboarding(window, cx))
            .unwrap();
        cx.refresh().unwrap();
        cx.run_until_parked();
        let folder = std::env::temp_dir().join(format!("natsu-onboarding-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = natsu_core::onboarding::local_project(&folder.to_string_lossy()).unwrap();
        window
            .update(cx, |shell, _, cx| {
                let view = shell.onboarding.as_ref().unwrap().view.clone();
                view.update(cx, |view, cx| {
                    view.change(cx, |prefs| prefs.ui_font = "serif".into());
                });
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                assert_eq!(shell.workspace.preferences.ui_font, "serif");
                assert_eq!(cx.global::<crate::settings::Preferences>().ui_font, "serif");
                let view = shell.onboarding.as_ref().unwrap().view.clone();
                view.update(cx, |_, cx| {
                    cx.emit(OnboardingEvent::Done(vec![path.clone()]))
                });
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                assert!(!shell.onboarding_open());
                // Only the chosen folder: not the launch folder too.
                assert_eq!(shell.workspace.projects, std::slice::from_ref(&path));
                assert_eq!(shell.workspace.project, path);
                let id = assert_fresh_editor(shell, &path, cx);
                let mut store = locked(&shell.store).unwrap();
                let mut transcript = natsu_core::transcript::Transcript::default();
                transcript.begin("user");
                transcript.append("first prompt");
                store.write_rows(id, 0, &transcript.rows).unwrap();
                let next = transcript.begin("assistant");
                transcript.append("reply");
                store
                    .write_rows(id, next, &transcript.rows[next..])
                    .unwrap();
                let sessions = store.sessions().unwrap();
                assert_eq!(sessions.len(), 1);
                assert_eq!(sessions[0].id, id);
                assert_eq!(sessions[0].cwd, path);
            })
            .unwrap();
        let _ = std::fs::remove_dir_all(folder);
    }
}
