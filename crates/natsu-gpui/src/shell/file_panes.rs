//! File panes share the session pane tree and title strip. Moving a pane
//! transfers its entity, preserving dirty documents, selection and scroll.
use super::*;

impl Shell {
    pub(super) fn open_link_file(
        &mut self,
        link: crate::file_editor::FileLink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let selected = link.single().cloned();
        let choose = selected.is_none().then(|| link.prompt(window, cx));
        cx.spawn_in(window, async move |this, cx| {
            let target = match choose {
                Some(prompt) => prompt.await,
                None => selected,
            };
            let Some(target) = target else { return };
            let location = target.location;
            let resolved = cx
                .background_executor()
                .spawn(async move { target.checkout() })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                let (cwd, path) = match resolved {
                    Ok(pair) => pair,
                    Err(error) => {
                        this.error = Some(error);
                        cx.notify();
                        return;
                    }
                };
                this.open_review(crate::review::ReviewTab::File { cwd, path }, window, cx);
                // Keep the Mono tab and live conversation while opening the file
                // through the usual independent pane navigation.
                if this.mono_active(cx)
                    && let Some(owner) = this.workspace.active
                    && let Some(pane) = this.independent_file_pane(owner, cx)
                {
                    this.open_file_pane(pane, window, cx);
                }
                if let Some((line, column)) = location
                    && let Some(pane) = this.active_review(cx)
                {
                    pane.update(cx, |pane, cx| pane.navigate_file(line, column, cx));
                }
            });
        })
        .detach();
    }

    /// A title-bar file gets its own pane without moving the chat's attached
    /// review or replacing another file's editor. Closed panes retain edits.
    pub(super) fn open_title_file(
        &mut self,
        tab: &crate::review::ReviewTab,
        owner_pane: i64,
        pin: Option<bool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let owner = self.workspace.session_for_pane(owner_pane);
        if !self.session_summaries.contains_key(&owner) || self.deleting.contains(&owner) {
            return false;
        }
        let eligible = |pane: i64| {
            let session = self.workspace.session_for_pane(pane);
            self.session_summaries.contains_key(&session)
                && !self.deleting.contains(&session)
                && self.session_metadata(session, cx).summary.cwd == self.workspace.project
                && self.in_worktree_scope(pane, cx)
        };
        let existing = self.workspace.review_owners.keys().copied().find(|id| {
            eligible(*id)
                && self
                    .reviews
                    .get(id)
                    .map(|v| &v.read(cx).state)
                    .or_else(|| self.workspace.reviews.get(id))
                    .is_some_and(|r| r.tabs.iter().any(|t| t.same_tab(tab)))
        });
        let target = existing.or_else(|| {
            if pin != Some(false) {
                return None;
            }
            self.workspace.review_owners.keys().copied().find(|id| {
                self.workspace.tab_of(*id).is_some()
                    && eligible(*id)
                    && self
                        .reviews
                        .get(id)
                        .is_some_and(|v| v.read(cx).reusable_preview(cx))
            })
        });
        let (id, review) = if let Some(id) = target {
            let Some(review) = self.review_for(id, cx) else {
                return false;
            };
            (id, review)
        } else {
            let id = self.workspace.next_pane_id();
            self.workspace.review_owners.insert(id, owner);
            let state = crate::review::ReviewState {
                chat_hidden: true,
                ..Default::default()
            };
            (id, self.make_review(id, state, cx))
        };
        review.update(cx, |review, cx| {
            review.open_file(tab.clone(), pin.unwrap_or(true), cx);
            review.set_visible(true, cx);
        });
        self.workspace
            .reviews
            .insert(id, review.read(cx).state.clone());
        self.open_file_pane(id, window, cx);
        true
    }

    pub(super) fn independent_file_pane(&mut self, id: i64, cx: &mut Context<Self>) -> Option<i64> {
        let pane = self.take_review_pane(id, cx)?;
        self.workspace.open(pane);
        Some(pane)
    }

    /// On a committed chat drop, leave its file surface in the original
    /// layout slot and give the existing conversation its own movable pane.
    pub(super) fn separate_session_review(
        &mut self,
        id: i64,
        cx: &mut Context<Self>,
    ) -> Option<i64> {
        if self.workspace.reviews.get(&id)?.chat_hidden {
            return None;
        }
        let pane = self.take_review_pane(id, cx)?;
        self.workspace.swap_session(id, pane);
        self.workspace.open(id);
        Some(pane)
    }

    /// A chat can be dropped on its attached file, but never on itself.
    pub(super) fn session_review_hit(&self, id: i64, position: Point<Pixels>) -> Option<Edge> {
        let state = self.workspace.reviews.get(&id)?;
        if state.chat_hidden {
            return None;
        }
        let bounds = self.split_bounds.get(&id)?.get()?;
        let width = bounds.size.width.as_f32();
        let rect = Rect {
            x: width * (1. - state.ratio),
            y: 0.,
            w: width * state.ratio,
            h: bounds.size.height.as_f32(),
        };
        let x = (position.x - bounds.left()).as_f32();
        let y = (position.y - bounds.top()).as_f32();
        (bounds.contains(&position) && x >= rect.x)
            .then(|| crate::pane_layout::edge_from_point(x, y, rect))
    }

    fn take_review_pane(&mut self, id: i64, cx: &mut Context<Self>) -> Option<i64> {
        if self.workspace.review_owners.contains_key(&id)
            || self
                .workspace
                .reviews
                .get(&id)
                .is_some_and(|r| r.chat_hidden)
        {
            return Some(id);
        }
        let review = self.reviews.remove(&id)?;
        let pane = self.workspace.next_pane_id();
        self.workspace.review_owners.insert(pane, id);
        self.workspace.reviews.remove(&id);
        self.reviews.insert(pane, review.clone());
        self.review_slide = None;
        review.update(cx, |r, cx| {
            r.state.chat_hidden = true;
            r.set_deferred(false, cx);
            cx.emit(crate::review::ReviewEvent::Changed);
            cx.notify();
        });
        self.workspace
            .reviews
            .insert(pane, review.read(cx).state.clone());
        Some(pane)
    }

    pub(super) fn open_file_pane(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let owner = self.workspace.session_for_pane(id);
        if self.deleting.contains(&owner) {
            return;
        }
        let Some(session) = self.ensure_session(owner, cx) else {
            return;
        };
        self.workspace.project = session.read(cx).summary.cwd.clone();
        let leaving_overlay =
            self.mono_active(cx) || self.active_app_view.is_some() || self.app_search.is_some();
        if let Some(monos) = &self.monos {
            monos.update(cx, |m, cx| m.close(cx));
        }
        self.navigation_revision += 1;
        self.leave_app_views(cx);
        self.leave_app_search(cx);
        self.close_preview(cx);
        self.workspace.open(id);
        self.workspace
            .project_focus
            .insert(self.workspace.project.clone(), id);
        self.record_worktree_session(id, cx);
        self.history.record(id);
        self.review_focused = true;
        if leaving_overlay {
            self.update_chat_visibility(cx);
            self.invalidate_chrome(cx);
        }
        if let Some(review) = self.review_for(id, cx) {
            review.update(cx, |r, cx| r.focus_active(window, cx));
        }
        self.remember_title_tab(TitleTab::Session(self.workspace.tab_of(id).unwrap()));
        self.reveal_active_tab(cx);
        self.persist(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{review::ReviewTab, shell::tests::window};
    use gpui::{EntityInputHandler, TestAppContext, VisualTestContext, point};

    #[gpui::test]
    fn file_provenance_opens_linked_bytes_and_git_after_reload_and_sidebar_switch(
        cx: &mut TestAppContext,
    ) {
        use natsu_core::{store::Store, tool::ToolCall, transcript::Transcript};
        use std::{fs, path::Path, process::Command};
        let root =
            std::env::temp_dir().join(format!("natsu-file-origin-{}", natsu_core::mono::new_id()));
        #[cfg(unix)]
        let root = root
            .parent()
            .unwrap()
            .canonicalize()
            .unwrap()
            .join(root.file_name().unwrap());
        let a = root.join("a");
        let b = root.join("b");
        let db = root.join("history.db");
        fs::create_dir_all(&a).unwrap();
        let git = |cwd: &Path, args: &[&str]| {
            let out = Command::new("git")
                .current_dir(cwd)
                .args([
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.com",
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.autocrlf=false",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&a, &["init", "-q"]);
        fs::write(a.join("same.txt"), "base A\n").unwrap();
        git(&a, &["add", "same.txt"]);
        git(&a, &["commit", "-qm", "initial"]);
        git(&a, &["worktree", "add", "--detach", b.to_str().unwrap()]);
        fs::write(b.join("same.txt"), "base B\n").unwrap();
        git(&b, &["commit", "-qam", "change B"]);
        fs::write(a.join("same.txt"), "bytes A\n").unwrap();
        fs::write(b.join("same.txt"), "bytes B\n").unwrap();
        let id = {
            let mut store = Store::open_natsu(&db).unwrap();
            let session = store.create("codex", a.to_str().unwrap()).unwrap();
            let mut t = Transcript::default();
            t.begin("user");
            t.append("Compare files");
            let mut tool = ToolCall::new("read", "commandExecution");
            tool.input = serde_json::json!({"command":"cat same.txt","cwd":b}).to_string();
            tool.state = natsu_core::tool::ToolState::Completed;
            t.begin("tool");
            t.append(&serde_json::to_string(&tool).unwrap());
            t.begin("assistant");
            t.append("[result](same.txt:1:3)");
            store.write_rows(session.id, 0, &t.rows).unwrap();
            let mut settings = store.agent_settings(session.id).unwrap().unwrap();
            settings.turns.entry(1).or_default().execution_cwd =
                Some(a.to_string_lossy().into_owned());
            let inventory = natsu_core::git::inventory::Inventory::read(&a).unwrap();
            for (path, tool) in [(&a, None), (&b, Some("read".to_owned()))] {
                settings.turns.get_mut(&1).unwrap().checkouts.push(
                    natsu_core::git::inventory::Visit {
                        tree: inventory.at(path.to_str().unwrap()).unwrap().clone(),
                        tool,
                    },
                );
            }
            store.save_agent_settings(session.id, &settings).unwrap();
            session.id
        };
        let (link_a, link_b) = {
            let store = Store::open_natsu(&db).unwrap();
            let rows = store.load(id).unwrap().rows;
            let turns = store.agent_settings(id).unwrap().unwrap().turns;
            assert_eq!(turns[&1].execution_cwd.as_deref(), a.to_str());
            let view = cx.new(|_| crate::transcript::TranscriptView::new());
            view.update(cx, |view, cx| {
                view.file_link_base = Some(b.to_string_lossy().into_owned());
                view.set_turns(turns);
                view.patch(0, rows, cx);
                let direct = view.reply_context(1, 1).link("same.txt", None);
                view.file_link_base = Some(a.to_string_lossy().into_owned());
                let context = view.reply_context(1, 2);
                let tree = crate::markdown_model::parse_full("[result](same.txt:1:3)");
                let mut row = crate::markdown::rows(&tree.blocks[0].block).remove(0);
                crate::markdown::bind_file_links(&mut row, &context);
                let crate::markdown::Part::Text { runs, .. } = row.part else {
                    panic!()
                };
                let link = runs[0].style.file.as_ref().unwrap().as_ref().clone();
                assert_eq!(link.single().unwrap().location, Some((1, 3)));
                (direct, link)
            })
        };
        cx.update(|cx| cx.set_reduce_motion(true));
        assert_eq!(
            link_a.single().unwrap().path,
            a.join("same.txt").to_string_lossy()
        );
        assert_eq!(
            link_b.single().unwrap().path,
            b.join("same.txt").to_string_lossy()
        );
        let (window, _, session) = window(cx);
        window
            .update(cx, |shell, w, cx| {
                w.focus(
                    &shell.sessions[&session].read(cx).input.focus_handle(cx),
                    cx,
                );
            })
            .unwrap();
        cx.run_until_parked();
        for (link, selected, expected, bytes, original) in [
            (link_a, &b, &a, "bytes A\n", "base A\n"),
            (link_b.clone(), &a, &b, "bytes B\n", "base B\n"),
        ] {
            window
                .update(cx, |shell, w, cx| {
                    shell.git.update(cx, |git, cx| {
                        git.set_project(selected.to_string_lossy().into_owned(), cx)
                    });
                    w.dispatch_action(Box::new(crate::file_editor::OpenPath(link)), cx);
                })
                .unwrap();
            cx.run_until_parked();
            window
                .update(cx, |shell, _, cx| {
                    let review = shell
                        .active_review(cx)
                        .unwrap_or_else(|| panic!("no active review: {:?}", shell.error));
                    let editor = review.read(cx).active_editor().unwrap();
                    let editor = editor.read(cx);
                    assert_eq!(editor.input.read(cx).content.as_ref(), bytes);
                    assert_eq!(
                        editor.test_git_source(),
                        (expected.to_str().unwrap(), Some(original))
                    );
                })
                .unwrap();
        }
        git(&a, &["worktree", "remove", "--force", b.to_str().unwrap()]);
        assert!(link_b.single().unwrap().clone().checkout().is_err());
        window
            .update(cx, |shell, w, cx| {
                shell.open_link_file(link_b.clone(), w, cx);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, _| {
                assert!(
                    shell
                        .error
                        .as_deref()
                        .is_some_and(|message| message.contains(b.to_str().unwrap()))
                );
            })
            .unwrap();
        git(&a, &["worktree", "add", "--detach", b.to_str().unwrap()]);
        assert!(b.join("same.txt").is_file());
        assert!(link_b.single().unwrap().clone().checkout().is_err());
        assert_eq!(fs::read(a.join("same.txt")).unwrap(), b"bytes A\n");
        fs::remove_dir_all(root).unwrap();
    }

    #[gpui::test]
    fn top_bar_files_preserve_chat_review_and_reuse_only_clean_previews(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (window, _, owner) = window(cx);
        window
            .update(cx, |shell, w, cx| {
                let cwd = shell.workspace.project.clone();
                let file = |path: &str| ReviewTab::File {
                    cwd: cwd.clone(),
                    path: path.into(),
                };
                shell.open_review(file("attached.txt"), w, cx);
                let attached = shell.active_review(cx).unwrap();
                assert_eq!(shell.workspace.active, Some(owner));
                shell.workspace.preferences.file_tabs = "workspace".into();
                shell.open_review(file("one.txt"), w, cx);
                let first = shell.workspace.active.unwrap();
                let original = shell.active_review(cx).unwrap();
                assert_ne!(first, owner);
                assert_eq!(shell.workspace.session_for_pane(first), owner);
                assert!(original.read(cx).state.chat_hidden);
                shell.open_review(file("two.txt"), w, cx);
                let second = shell.workspace.active.unwrap();
                assert_ne!(first, second);
                assert!(shell.workspace.tab_of(first).is_some());
                assert_eq!(shell.reviews[&owner], attached);
                shell.open_review(file("one.txt"), w, cx);
                assert_eq!(shell.active_review(cx).unwrap(), original);
                shell.open_review_with_preview(file("three.txt"), Some(false), w, cx);
                let preview = shell.workspace.active.unwrap();
                shell.open_review_with_preview(file("four.txt"), Some(false), w, cx);
                assert_eq!(shell.workspace.active, Some(preview));
                shell.open_review(file("four.txt"), w, cx);
                shell.open_review_with_preview(file("five.txt"), Some(false), w, cx);
                assert_ne!(shell.workspace.active, Some(preview));
                assert_eq!(shell.reviews[&preview].read(cx).state.tabs.len(), 1);
                shell.workspace.close(first);
                shell.open_review(file("one.txt"), w, cx);
                assert_eq!(shell.active_review(cx).unwrap(), original);
            })
            .unwrap();
    }

    #[gpui::test]
    fn mono_file_link_opens_visible_editor_and_preserves_its_chat(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (window, _, session) = window(cx);
        let folder =
            std::env::temp_dir().join(format!("natsu-mono-file-link-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("README.md").to_string_lossy().into_owned();
        std::fs::write(&path, "# Heading\nsecond line\nthird line\n").unwrap();
        window
            .update(cx, |shell, w, cx| {
                shell
                    .mono_manager()
                    .update(cx, |m, cx| m.create(Vec::new(), w, cx));
            })
            .unwrap();
        cx.run_until_parked();
        let (mono, chat) = window
            .update(cx, |shell, _, cx| {
                assert!(shell.mono_active(cx));
                let mono = shell.active_title_tab(cx).unwrap();
                let chat = shell.mono_manager().read(cx).chat().unwrap();
                chat.read(cx).input.clone().update(cx, |input, cx| {
                    input.set_text("Keep my Mono draft".into(), cx)
                });
                (mono, chat)
            })
            .unwrap();
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        assert!(
            visual.debug_bounds("mono-composer").is_some(),
            "the action starts in the visible Mono"
        );
        window
            .update(visual, |_, w, cx| {
                w.dispatch_action(
                    Box::new(crate::file_editor::OpenPath(
                        crate::file_editor::FileContext::default()
                            .link(&format!("{path}:2:3"), None),
                    )),
                    cx,
                );
            })
            .unwrap();
        visual.run_until_parked();
        assert!(
            visual.debug_bounds("review-tab-strip").is_some(),
            "the file pane is rendered"
        );
        assert!(visual.debug_bounds("mono-composer").is_none());
        let (pane, editor) = window
            .update(visual, |shell, w, cx| {
                assert!(!shell.mono_active(cx));
                let pane = shell.workspace.active.unwrap();
                assert_ne!(pane, session, "the file has its own title tab");
                assert_eq!(shell.workspace.session_for_pane(pane), session);
                assert!(shell.visible_tabs(cx).contains(&mono));
                assert!(shell.visible_tabs(cx).contains(&TitleTab::Session(session)));
                let review = shell.active_review(cx).unwrap();
                assert!(review.read(cx).state.chat_hidden);
                let editor = review
                    .read(cx)
                    .active_editor()
                    .expect("the file editor is mounted");
                assert_eq!(editor.read(cx).path, path);
                assert!(
                    editor.read(cx).focus_handle(cx).contains_focused(w, cx),
                    "focus is inside the visible editor"
                );
                assert_eq!(
                    editor.read(cx).input.read(cx).selection_range(),
                    12..12,
                    "line and column survive navigation"
                );
                editor.read(cx).input.clone().update(cx, |input, cx| {
                    input.replace_text_in_range(None, "unsaved", w, cx)
                });
                shell.open_title_tab(&mono, w, cx);
                (pane, editor)
            })
            .unwrap();
        visual.run_until_parked();
        assert!(visual.debug_bounds("mono-composer").is_some());
        window
            .update(visual, |shell, w, cx| {
                assert_eq!(shell.active_title_tab(cx), Some(mono.clone()));
                let restored = shell.mono_manager().read(cx).chat().unwrap();
                assert_eq!(
                    restored, chat,
                    "the original live Mono conversation is retained"
                );
                assert_eq!(
                    restored.read(cx).input.read(cx).content.as_ref(),
                    "Keep my Mono draft"
                );
                assert!(restored.read(cx).input.focus_handle(cx).is_focused(w));
                w.dispatch_action(
                    Box::new(crate::file_editor::OpenPath(
                        crate::file_editor::FileContext::default().link(&path, None),
                    )),
                    cx,
                );
            })
            .unwrap();
        visual.run_until_parked();
        window
            .update(visual, |shell, w, cx| {
                assert_eq!(shell.workspace.active, Some(pane));
                let reopened = shell
                    .active_review(cx)
                    .unwrap()
                    .read(cx)
                    .active_editor()
                    .unwrap();
                assert_eq!(
                    reopened, editor,
                    "reopening keeps the existing dirty editor"
                );
                assert!(reopened.read(cx).dirty);
                assert!(reopened.read(cx).focus_handle(cx).contains_focused(w, cx));
                assert!(shell.visible_tabs(cx).contains(&mono));
            })
            .unwrap();
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn file_word_wrap_is_shared_and_persisted_across_restart(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (window, _, session) = window(cx);
        let folder = std::env::temp_dir().join(format!("natsu-wrap-prefs-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for file in ["one.txt", "two.txt"] {
            std::fs::write(folder.join(file), "a long line ".repeat(50)).unwrap();
        }
        window
            .update(cx, |shell, w, cx| {
                shell.open_review(
                    ReviewTab::File {
                        cwd: shell.workspace.project.clone(),
                        path: folder.join("one.txt").to_string_lossy().into_owned(),
                    },
                    w,
                    cx,
                );
            })
            .unwrap();
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        window
            .update(visual, |_, w, cx| {
                w.dispatch_action(Box::new(crate::file_editor::ToggleWordWrap), cx)
            })
            .unwrap();
        visual.run_until_parked();
        window
            .update(visual, |shell, w, cx| {
                assert!(!shell.workspace.preferences.file_word_wrap);
                assert!(
                    !shell.reviews[&session]
                        .read(cx)
                        .active_editor()
                        .unwrap()
                        .read(cx)
                        .input
                        .read(cx)
                        .word_wrap()
                );
                shell.open_review(
                    ReviewTab::File {
                        cwd: shell.workspace.project.clone(),
                        path: folder.join("two.txt").to_string_lossy().into_owned(),
                    },
                    w,
                    cx,
                );
            })
            .unwrap();
        visual.run_until_parked();
        let (store, summaries, saved, project) = window
            .update(visual, |shell, _, cx| {
                assert!(
                    !shell.reviews[&session]
                        .read(cx)
                        .active_editor()
                        .unwrap()
                        .read(cx)
                        .input
                        .read(cx)
                        .word_wrap(),
                    "new files inherit the setting"
                );
                let store = locked(&shell.store).unwrap();
                let saved = store.ui_state().unwrap();
                let persisted: Workspace = serde_json::from_str(saved.as_ref().unwrap()).unwrap();
                assert!(!persisted.preferences.file_word_wrap);
                (
                    shell.store.clone(),
                    store.sessions().unwrap(),
                    saved,
                    shell.workspace.project.clone(),
                )
            })
            .unwrap();
        let restored = visual.update(|_, cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| Shell::new(store, summaries, project, saved, cx))
            })
            .unwrap()
        });
        visual.run_until_parked();
        visual.refresh().unwrap();
        restored
            .update(visual, |shell, _, cx| {
                assert!(!shell.workspace.preferences.file_word_wrap);
                let editor = shell.reviews[&session].read(cx).active_editor().unwrap();
                assert!(
                    !editor.read(cx).input.read(cx).word_wrap(),
                    "restart restores the setting"
                );
            })
            .unwrap();
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn numbered_shortcuts_return_from_file_only_tabs_to_sessions(cx: &mut TestAppContext) {
        cx.update(|cx| {
            bind_keys(cx);
            cx.set_reduce_motion(true);
        });
        let modifier = if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "ctrl"
        };
        // File-only tabs can retain a hidden chat or be detached from it.
        for detached in [false, true] {
            let (window, first, session) = window(cx);
            let file = window
                .update(cx, |shell, w, cx| {
                    shell.sessions[&first]
                        .update(cx, |s, _| s.summary.cwd = shell.workspace.project.clone());
                    shell.open(first, w, cx);
                    shell.open_review(
                        ReviewTab::File {
                            cwd: shell.workspace.project.clone(),
                            path: "/missing/shortcut-test.txt".into(),
                        },
                        w,
                        cx,
                    );
                    shell.open_review(
                        ReviewTab::Changes {
                            cwd: shell.workspace.project.clone(),
                            path: None,
                            staged: None,
                        },
                        w,
                        cx,
                    );
                    let file = if detached {
                        let file = shell.independent_file_pane(first, cx).unwrap();
                        shell.workspace.close(first);
                        shell.reorder_title_tab(&TitleTab::Session(file), 0, cx);
                        file
                    } else {
                        shell.reviews[&first].update(cx, |r, cx| {
                            r.state.chat_hidden = true;
                            cx.emit(crate::review::ReviewEvent::Changed);
                        });
                        first
                    };
                    shell.open(session, w, cx);
                    assert_eq!(
                        shell.visible_tabs(cx),
                        [TitleTab::Session(file), TitleTab::Session(session)]
                    );
                    file
                })
                .unwrap();
            let visual = &mut VisualTestContext::from_window(window.into(), cx);
            visual.run_until_parked();
            for (nested_tab, restored) in [(1, false), (0, false), (1, true)] {
                if restored {
                    window
                        .update(visual, |shell, _, _| {
                            // A restored tab has saved state before its pane is mounted.
                            shell.reviews.remove(&file);
                            shell.workspace.reviews.get_mut(&file).unwrap().active = nested_tab;
                        })
                        .unwrap();
                }
                visual.simulate_keystrokes(&format!("{modifier}-1"));
                visual.run_until_parked();
                window
                    .update(visual, |shell, _, _| {
                        assert_eq!(shell.workspace.active, Some(file));
                    })
                    .unwrap();
                if nested_tab == 0 {
                    let tab = visual.debug_bounds("file-tab-0").unwrap();
                    visual.simulate_click(tab.center(), Default::default());
                    visual.run_until_parked();
                }
                visual.simulate_keystrokes(&format!("{modifier}-2"));
                visual.run_until_parked();
                window
                    .update(visual, |shell, w, cx| {
                        assert_eq!(
                            shell.workspace.active,
                            Some(session),
                            "Cmd+2 returns from nested tab {nested_tab} (detached={detached}, restored={restored})"
                        );
                        assert!(
                            shell.sessions[&session]
                                .read(cx)
                                .input
                                .focus_handle(cx)
                                .is_focused(w)
                        );
                    })
                    .unwrap();
            }
        }
    }

    #[gpui::test]
    fn session_pane_grip_detaches_and_redocks_preserving_chat_and_dirty_files(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            bind_keys(cx);
            cx.set_reduce_motion(true);
        });
        let (window, _, session) = window(cx);
        let path =
            std::env::temp_dir().join(format!("natsu-chat-pane-drag-{}.txt", std::process::id()));
        std::fs::write(&path, "original\n").unwrap();
        let (chat, review) = window
            .update(cx, |shell, w, cx| {
                let chat = shell.sessions[&session].clone();
                chat.read(cx).input.clone().update(cx, |input, cx| {
                    input.set_text("Keep this draft".into(), cx);
                });
                shell.open_review(
                    ReviewTab::File {
                        cwd: shell.workspace.project.clone(),
                        path: path.to_string_lossy().into_owned(),
                    },
                    w,
                    cx,
                );
                (chat, shell.reviews[&session].clone())
            })
            .unwrap();
        cx.run_until_parked();
        let editor = window
            .update(cx, |_, w, cx| {
                let editor = review.read(cx).active_editor().unwrap();
                editor.read(cx).input.clone().update(cx, |input, cx| {
                    input.replace_text_in_range(None, "unsaved ", w, cx);
                });
                editor
            })
            .unwrap();
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let grip_selector = Box::leak(format!("drag-session-pane-{session}").into_boxed_str());
        let grip = visual.debug_bounds(grip_selector).unwrap().center();

        // Clicks, tiny moves, self drops, outside drops and Escape do not
        // split the attached file from its session.
        for end in [
            grip,
            grip + point(px(2.), px(0.)),
            grip + point(px(30.), px(0.)),
            point(px(6.), px(100.)),
        ] {
            visual.simulate_mouse_down(grip, MouseButton::Left, Default::default());
            visual.simulate_mouse_move(end, MouseButton::Left, Default::default());
            visual.simulate_mouse_up(end, MouseButton::Left, Default::default());
        }
        let strip = visual
            .debug_bounds(Box::leak(format!("title-tab-{session}").into_boxed_str()))
            .unwrap();
        let before = point(strip.left() + px(8.), strip.center().y);
        visual.simulate_mouse_down(grip, MouseButton::Left, Default::default());
        visual.simulate_mouse_move(before, MouseButton::Left, Default::default());
        visual.simulate_keystrokes("escape");
        visual.simulate_mouse_up(before, MouseButton::Left, Default::default());
        window
            .update(visual, |shell, _, _| {
                assert!(shell.workspace.review_owners.is_empty());
                assert_eq!(shell.reviews[&session], review);
                assert!(shell.pane_drag.is_none());
            })
            .unwrap();

        // Pulling the chat onto the title strip leaves the file in its tab.
        visual.simulate_mouse_down(grip, MouseButton::Left, Default::default());
        visual.simulate_mouse_move(before, MouseButton::Left, Default::default());
        visual.simulate_mouse_up(before, MouseButton::Left, Default::default());
        visual.run_until_parked();
        let file = window
            .update(visual, |shell, w, cx| {
                let file = *shell.workspace.review_owners.keys().next().unwrap();
                assert_eq!(
                    shell.visible_tabs(cx),
                    [TitleTab::Session(session), TitleTab::Session(file)]
                );
                assert_eq!(shell.workspace.active, Some(session));
                assert!(!shell.reviews.contains_key(&session));
                assert_eq!(shell.reviews[&file], review);
                shell.open(file, w, cx);
                file
            })
            .unwrap();
        visual.run_until_parked();

        // Redock the session next to the file, then reorder it with its grip.
        let tab = visual
            .debug_bounds(Box::leak(format!("title-tab-{session}").into_boxed_str()))
            .unwrap()
            .center();
        let bounds = window
            .update(visual, |shell, _, _| shell.pane_bounds.get().unwrap())
            .unwrap();
        let right = point(bounds.right() - px(12.), bounds.center().y);
        visual.simulate_mouse_down(tab, MouseButton::Left, Default::default());
        visual.simulate_mouse_move(right, MouseButton::Left, Default::default());
        visual.simulate_mouse_up(right, MouseButton::Left, Default::default());
        visual.run_until_parked();
        window
            .update(visual, |shell, _, _| {
                assert_eq!(shell.workspace.layout(file).leaf_ids(), [file, session]);
            })
            .unwrap();
        let grip = visual.debug_bounds(grip_selector).unwrap().center();
        let left = point(bounds.left() + px(12.), bounds.center().y);
        visual.simulate_mouse_down(grip, MouseButton::Left, Default::default());
        visual.simulate_mouse_move(left, MouseButton::Left, Default::default());
        visual.simulate_mouse_up(left, MouseButton::Left, Default::default());
        visual.run_until_parked();
        window
            .update(visual, |shell, _, cx| {
                assert_eq!(shell.workspace.layout(file).leaf_ids(), [session, file]);
                assert_eq!(shell.workspace.active, Some(session));
                assert_eq!(shell.sessions[&session], chat);
                assert_eq!(
                    chat.read(cx).input.read(cx).content.as_ref(),
                    "Keep this draft"
                );
                assert_eq!(shell.reviews[&file], review);
                assert_eq!(review.read(cx).active_editor().unwrap(), editor);
                assert!(editor.read(cx).dirty);
                let saved = serde_json::to_string(&shell.workspace).unwrap();
                let sessions: Vec<_> = shell
                    .sessions
                    .iter()
                    .map(|(id, s)| (*id, s.read(cx).summary.cwd.clone()))
                    .collect();
                let restored =
                    Workspace::restore(Some(&saved), &sessions, &shell.workspace.project);
                assert_eq!(restored.layout(file), shell.workspace.layout(file));
                assert_eq!(restored.active, Some(session));
                assert_eq!(restored.review_owners, shell.workspace.review_owners);
            })
            .unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[gpui::test]
    fn session_pane_grip_places_chat_on_each_edge_of_its_attached_file(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
            let (window, _, session) = window(cx);
            window
                .update(cx, |shell, w, cx| {
                    shell.open_review(
                        ReviewTab::File {
                            cwd: shell.workspace.project.clone(),
                            path: "/tmp/chat-pane-edge.rs".into(),
                        },
                        w,
                        cx,
                    );
                })
                .unwrap();
            let visual = &mut VisualTestContext::from_window(window.into(), cx);
            visual.run_until_parked();
            let grip = visual
                .debug_bounds(Box::leak(
                    format!("drag-session-pane-{session}").into_boxed_str(),
                ))
                .unwrap()
                .center();
            let file_bounds = visual.debug_bounds("review-frame").unwrap();
            let end = match edge {
                Edge::Left => point(file_bounds.left() + px(12.), file_bounds.center().y),
                Edge::Right => point(file_bounds.right() - px(12.), file_bounds.center().y),
                Edge::Top => point(file_bounds.center().x, file_bounds.top() + px(12.)),
                Edge::Bottom => point(file_bounds.center().x, file_bounds.bottom() - px(12.)),
            };
            visual.simulate_mouse_down(grip, MouseButton::Left, Default::default());
            visual.simulate_mouse_move(end, MouseButton::Left, Default::default());
            window
                .update(visual, |shell, _, _| {
                    assert_eq!(
                        shell.pane_drag.as_ref().unwrap().over,
                        Some((session, edge))
                    );
                })
                .unwrap();
            visual.simulate_mouse_up(end, MouseButton::Left, Default::default());
            visual.run_until_parked();
            window
                .update(visual, |shell, _, _| {
                    let file = *shell.workspace.review_owners.keys().next().unwrap();
                    let tab = shell.workspace.tab_of(session).unwrap();
                    let leaves = shell.workspace.layout(tab).leaves();
                    let chat_rect = leaves.iter().find(|l| l.id == session).unwrap().rect;
                    let file_rect = leaves.iter().find(|l| l.id == file).unwrap().rect;
                    assert_eq!(shell.workspace.active, Some(session));
                    assert!(match edge {
                        Edge::Left => chat_rect.x < file_rect.x,
                        Edge::Right => chat_rect.x > file_rect.x,
                        Edge::Top => chat_rect.y < file_rect.y,
                        Edge::Bottom => chat_rect.y > file_rect.y,
                    });
                })
                .unwrap();
        }
    }

    #[gpui::test]
    fn file_pane_grip_detaches_and_redocks_without_recreating_dirty_editors(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (window, _, session) = window(cx);
        let path = std::env::temp_dir().join(format!("natsu-pane-drag-{}.txt", std::process::id()));
        std::fs::write(&path, "original\n").unwrap();
        let file = path.to_string_lossy().into_owned();
        let review = window
            .update(cx, |shell, w, cx| {
                shell.open_review(
                    ReviewTab::File {
                        cwd: shell.workspace.project.clone(),
                        path: file.clone(),
                    },
                    w,
                    cx,
                );
                shell.reviews[&session].clone()
            })
            .unwrap();
        cx.run_until_parked();
        let editor = window
            .update(cx, |_, w, cx| {
                let editor = review.read(cx).active_editor().unwrap();
                let input = editor.read(cx).input.clone();
                input.update(cx, |i, cx| i.replace_text_in_range(None, "unsaved ", w, cx));
                editor
            })
            .unwrap();
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let grip = visual.debug_bounds("drag-file-pane").unwrap().center();
        // A click and a drop outside the workspace leave the pane attached.
        visual.simulate_mouse_down(grip, MouseButton::Left, Default::default());
        visual.simulate_mouse_up(grip, MouseButton::Left, Default::default());
        visual.simulate_mouse_down(grip, MouseButton::Left, Default::default());
        let outside = point(px(6.), px(100.));
        visual.simulate_mouse_move(outside, MouseButton::Left, Default::default());
        visual.simulate_mouse_up(outside, MouseButton::Left, Default::default());
        visual.run_until_parked();
        window
            .update(visual, |shell, _, _| {
                assert!(shell.workspace.review_owners.is_empty());
                assert_eq!(shell.reviews[&session], review);
            })
            .unwrap();
        let tab = visual
            .debug_bounds(Box::leak(format!("title-tab-{session}").into_boxed_str()))
            .unwrap();
        let drop = point(tab.left() + px(8.), tab.center().y);
        visual.simulate_mouse_down(grip, MouseButton::Left, Default::default());
        visual.simulate_mouse_move(drop, MouseButton::Left, Default::default());
        window
            .update(visual, |shell, _, _| {
                assert_eq!(shell.pane_drag.as_ref().unwrap().insert, Some(0));
            })
            .unwrap();
        visual.simulate_mouse_up(drop, MouseButton::Left, Default::default());
        visual.run_until_parked();
        let pane = window
            .update(visual, |shell, _, cx| {
                let pane = shell.workspace.active.unwrap();
                assert!(pane < 0);
                assert_eq!(shell.workspace.session_for_pane(pane), session);
                assert!(!shell.reviews.contains_key(&session));
                assert_eq!(shell.reviews[&pane], review);
                assert_eq!(review.read(cx).active_editor().unwrap(), editor);
                assert!(editor.read(cx).dirty);
                assert_eq!(
                    shell.visible_tabs(cx),
                    [TitleTab::Session(pane), TitleTab::Session(session)]
                );
                assert_eq!(
                    shell.tab_copy(pane, cx).headline,
                    path.file_name().unwrap().to_string_lossy()
                );
                let saved = serde_json::to_string(&shell.workspace).unwrap();
                let sessions: Vec<_> = shell
                    .sessions
                    .iter()
                    .map(|(id, s)| (*id, s.read(cx).summary.cwd.clone()))
                    .collect();
                let restored =
                    Workspace::restore(Some(&saved), &sessions, &shell.workspace.project);
                assert_eq!(restored.active, Some(pane));
                assert_eq!(restored.tabs, shell.workspace.tabs);
                assert_eq!(restored.review_owners, shell.workspace.review_owners);
                pane
            })
            .unwrap();
        assert!(
            visual
                .debug_bounds(Box::leak(format!("title-tab-{pane}").into_boxed_str()))
                .is_some()
        );

        // A closed title tab retains its dirty documents for reopening.
        window
            .update(visual, |shell, w, cx| shell.close(pane, w, cx))
            .unwrap();
        visual.run_until_parked();
        window
            .update(visual, |shell, w, cx| {
                assert!(shell.workspace.tab_of(pane).is_none());
                shell.open_review(
                    ReviewTab::File {
                        cwd: shell.workspace.project.clone(),
                        path: file.clone(),
                    },
                    w,
                    cx,
                );
                assert_eq!(shell.workspace.active, Some(pane));
                assert_eq!(shell.reviews[&pane], review);
                assert_eq!(review.read(cx).active_editor().unwrap(), editor);
                assert!(editor.read(cx).dirty);
            })
            .unwrap();
        visual.run_until_parked();

        // The independent file tab can be pulled back into a split.
        window
            .update(visual, |shell, w, cx| shell.open(session, w, cx))
            .unwrap();
        visual.run_until_parked();
        let tab = visual
            .debug_bounds(Box::leak(format!("title-tab-{pane}").into_boxed_str()))
            .unwrap()
            .center();
        let bounds = window
            .update(visual, |shell, _, _| shell.pane_bounds.get().unwrap())
            .unwrap();
        let left = point(bounds.left() + px(12.), bounds.center().y);
        visual.simulate_mouse_down(tab, MouseButton::Left, Default::default());
        visual.simulate_mouse_move(left, MouseButton::Left, Default::default());
        visual.simulate_mouse_up(left, MouseButton::Left, Default::default());
        visual.run_until_parked();
        window
            .update(visual, |shell, _, cx| {
                assert_eq!(shell.workspace.layout(session).leaf_ids(), [pane, session]);
                assert_eq!(shell.reviews[&pane], review);
                assert!(editor.read(cx).dirty);
            })
            .unwrap();

        // Its grip also reorders panes within the split.
        let grip = visual.debug_bounds("drag-file-pane").unwrap().center();
        let right = point(bounds.right() - px(12.), bounds.center().y);
        visual.simulate_mouse_down(grip, MouseButton::Left, Default::default());
        visual.simulate_mouse_move(right, MouseButton::Left, Default::default());
        visual.simulate_mouse_up(right, MouseButton::Left, Default::default());
        visual.run_until_parked();
        window
            .update(visual, |shell, _, cx| {
                assert_eq!(shell.workspace.layout(session).leaf_ids(), [session, pane]);
                assert_eq!(review.read(cx).active_editor().unwrap(), editor);
                assert!(editor.read(cx).dirty);
                let saved = serde_json::to_string(&shell.workspace).unwrap();
                let sessions: Vec<_> = shell
                    .sessions
                    .iter()
                    .map(|(id, s)| (*id, s.read(cx).summary.cwd.clone()))
                    .collect();
                let restored =
                    Workspace::restore(Some(&saved), &sessions, &shell.workspace.project);
                assert_eq!(restored.layout(session).leaf_ids(), [session, pane]);
                assert_eq!(restored.active, Some(pane));
                let remaining: Vec<_> = sessions
                    .into_iter()
                    .filter(|(id, _)| *id != session)
                    .collect();
                let pruned = Workspace::restore(Some(&saved), &remaining, &shell.workspace.project);
                assert!(!pruned.review_owners.contains_key(&pane));
                assert!(!pruned.reviews.contains_key(&pane));
                assert!(pruned.tab_of(pane).is_none());
            })
            .unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[gpui::test]
    fn file_tab_drag_reorders_and_keeps_the_selected_editor(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (window, _, session) = window(cx);
        let review = window
            .update(cx, |shell, w, cx| {
                for name in ["a.rs", "b.rs", "c.rs"] {
                    shell.open_review(
                        ReviewTab::File {
                            cwd: shell.workspace.project.clone(),
                            path: format!("/tmp/{name}"),
                        },
                        w,
                        cx,
                    );
                }
                shell.reviews[&session].clone()
            })
            .unwrap();
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let first = visual.debug_bounds("file-tab-0").unwrap();
        let last = visual.debug_bounds("file-tab-2").unwrap();
        let start = point(first.left() + px(20.), first.center().y);
        let end = start + point(last.left() - first.left(), px(0.));
        visual.simulate_mouse_down(start, MouseButton::Left, Default::default());
        let editor = window
            .update(visual, |_, _, cx| review.read(cx).active_editor().unwrap())
            .unwrap();
        visual.simulate_mouse_move(end, MouseButton::Left, Default::default());
        visual.simulate_mouse_up(end, MouseButton::Left, Default::default());
        visual.run_until_parked();
        window
            .update(visual, |shell, _, cx| {
                let state = &review.read(cx).state;
                assert_eq!(
                    state.tabs.iter().map(ReviewTab::label).collect::<Vec<_>>(),
                    ["b.rs", "c.rs", "a.rs"]
                );
                assert_eq!(state.active, 2);
                assert_eq!(shell.workspace.reviews[&session].active, 2);
                assert_eq!(review.read(cx).active_editor().unwrap(), editor);
            })
            .unwrap();
    }

    #[gpui::test]
    fn file_pane_grip_places_an_embedded_review_on_each_edge(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (window, _, session) = window(cx);
        let review = window
            .update(cx, |shell, w, cx| {
                shell.open_review(
                    ReviewTab::File {
                        cwd: shell.workspace.project.clone(),
                        path: "/tmp/pane-edge.rs".into(),
                    },
                    w,
                    cx,
                );
                shell.reviews[&session].clone()
            })
            .unwrap();
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        for edge in [Edge::Left, Edge::Top, Edge::Bottom, Edge::Right] {
            let grip = visual.debug_bounds("drag-file-pane").unwrap().center();
            let target = visual
                .debug_bounds(Box::leak(format!("pane-{session}").into_boxed_str()))
                .unwrap_or_else(|| {
                    window
                        .update(visual, |shell, _, _| shell.pane_bounds.get().unwrap())
                        .unwrap()
                });
            let end = match edge {
                Edge::Left => point(target.left() + px(12.), target.center().y),
                Edge::Right => point(target.right() - px(12.), target.center().y),
                Edge::Top => point(target.center().x, target.top() + px(12.)),
                Edge::Bottom => point(target.center().x, target.bottom() - px(12.)),
            };
            visual.simulate_mouse_down(grip, MouseButton::Left, Default::default());
            visual.simulate_mouse_move(end, MouseButton::Left, Default::default());
            visual.simulate_mouse_up(end, MouseButton::Left, Default::default());
            visual.run_until_parked();
            window
                .update(visual, |shell, _, _| {
                    let pane = shell.workspace.active.unwrap();
                    assert_eq!(shell.workspace.review_owners.len(), 1);
                    assert_eq!(shell.reviews[&pane], review);
                    assert!(!shell.workspace.reviews.contains_key(&session));
                    let leaves = shell.workspace.layout(session).leaves();
                    let chat = leaves.iter().find(|l| l.id == session).unwrap().rect;
                    let file = leaves.iter().find(|l| l.id == pane).unwrap().rect;
                    assert!(match edge {
                        Edge::Left => file.x < chat.x,
                        Edge::Right => file.x > chat.x,
                        Edge::Top => file.y < chat.y,
                        Edge::Bottom => file.y > chat.y,
                    });
                })
                .unwrap();
        }
    }
}
