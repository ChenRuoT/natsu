//! Sidebar navigation can replace a tab without closing its conversation.
use super::*;

impl Shell {
    pub(super) fn click_sidebar_session(
        &mut self,
        id: i64,
        event: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let modifiers = event.modifiers();
        self.select_sidebar_session(id, modifiers, window, cx);
        if event.click_count() == 2 && !modifiers.control && !modifiers.platform && !modifiers.shift
        {
            self.keep_preview_tab(id, cx);
        }
    }

    pub(super) fn is_preview_tab(&self, id: i64) -> bool {
        self.preview_tab
            .as_ref()
            .is_some_and(|(preview, _)| *preview == id)
    }

    pub(super) fn keep_preview_tab(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.is_preview_tab(id) {
            self.preview_tab = None;
            self.invalidate_chrome(cx);
            cx.notify();
        }
    }

    // Never displace a pinned tab, split, dirty editor or pending composer.
    // A running provider is owned by the conversation, not the tab.
    fn replaceable_chat(&self, id: i64, cx: &App) -> bool {
        self.workspace.tab_of(id) == Some(id)
            && !self.workspace.layouts.contains_key(&id)
            && !self.tab_pinned(&TitleTab::Session(id))
            && self.session_summaries.contains_key(&id)
            && !self.deleting.contains(&id)
            && !self.session_metadata(id, cx).has_saved_draft()
            && !self
                .sessions
                .get(&id)
                .is_some_and(|view| view.read(cx).has_unsent_input(cx))
            && !self
                .reviews
                .get(&id)
                .is_some_and(|review| review.read(cx).unsaved_files(cx))
    }

    pub(super) fn prune_preview_tab(&mut self, cx: &mut Context<Self>) {
        if let Some((id, _)) = &self.preview_tab
            && (self.workspace.preferences.session_tabs != "smart"
                || !self.replaceable_chat(*id, cx))
        {
            self.preview_tab = None;
            self.invalidate_chrome(cx);
        }
    }

    pub(crate) fn open_sidebar_session(
        &mut self,
        id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.tab_of(id).is_some()
            || self.is_detached(id)
            || !self.session_summaries.contains_key(&id)
            || self.deleting.contains(&id)
        {
            self.open(id, window, cx);
            return;
        }
        self.prune_preview_tab(cx);
        let smart = self.workspace.preferences.session_tabs == "smart";
        let candidate = match self.workspace.preferences.session_tabs.as_str() {
            "reuse" => self.active_title_tab(cx).and_then(|tab| tab.session()),
            "smart" => self.preview_tab.as_ref().map(|(id, _)| *id).or_else(|| {
                let id = self.active_title_tab(cx)?.session()?;
                if !self.session_summaries.contains_key(&id) {
                    return None;
                }
                let chat = self.session_metadata(id, cx);
                (!chat.summary.has_messages && !chat.busy).then_some(id)
            }),
            _ => {
                self.open(id, window, cx);
                return;
            }
        };
        if let Some(from) = candidate
            && self.replaceable_chat(from, cx)
            && self.session_metadata(from, cx).summary.cwd
                == self.session_metadata(id, cx).summary.cwd
            && natsu_core::files::path_key(self.session_working_copy(from, cx))
                == natsu_core::files::path_key(self.session_working_copy(id, cx))
        {
            self.workspace.swap_session(from, id);
            self.replace_title_tab_key(from, id);
        }
        // Skip open()'s fallback search for an empty pane. A split or pinned
        // tab must stay intact even when one of its chats is still blank.
        self.navigation_revision += 1;
        self.activate_session(id, window, cx);
        if smart
            && self.replaceable_chat(id, cx)
            && let Some(chat) = self.sessions.get(&id)
        {
            // Keep the tab permanently on first input, even if the user then
            // sends or clears the text. No draft is persisted by this policy.
            let input = chat.read(cx).input.clone();
            let changed = cx.subscribe(&input, move |this, input, _: &input::Changed, cx| {
                if !input.read(cx).content.is_empty() {
                    this.keep_preview_tab(id, cx);
                }
            });
            self.preview_tab = Some((id, changed));
            self.invalidate_chrome(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    fn add_chat(shell: &mut Shell, cx: &mut Context<Shell>) -> i64 {
        let mut summary = locked(&shell.store)
            .unwrap()
            .create("codex", &shell.workspace.project)
            .unwrap();
        summary.has_messages = true;
        let id = summary.id;
        shell.add(summary, cx);
        id
    }

    #[gpui::test]
    fn sidebar_reuse_keeps_working_sessions_and_protects_drafts_and_pins(cx: &mut TestAppContext) {
        let (win, other, current) = super::super::tests::window(cx);
        win.update(cx, |shell, w, cx| {
            assert_eq!(shell.workspace.preferences.session_tabs, "new");
            let a = add_chat(shell, cx);
            let b = add_chat(shell, cx);
            let c = add_chat(shell, cx);
            shell.sessions[&current].update(cx, |chat, _| {
                chat.summary.has_messages = true;
                chat.busy = true;
            });
            let mut expected = shell.workspace.tabs.clone();
            let slot = expected.iter().position(|id| *id == current).unwrap();
            shell.workspace.preferences.session_tabs = "reuse".into();
            shell.select_sidebar_session(a, Default::default(), w, cx);
            expected[slot] = a;
            assert_eq!(shell.workspace.tabs, expected);
            assert!(shell.sessions[&current].read(cx).busy);
            assert!(shell.workspace.tabs.contains(&other));
            shell.sessions[&a]
                .read(cx)
                .input
                .clone()
                .update(cx, |input, cx| {
                    input.set_text("unsent".into(), cx);
                });
            shell.open_sidebar_session(b, w, cx);
            assert!(shell.workspace.tabs.contains(&a));
            assert_eq!(shell.sessions[&a].read(cx).input.read(cx).content, "unsent");
            shell.toggle_pin_tab(TitleTab::Session(b), cx);
            shell.open_sidebar_session(c, w, cx);
            assert!(shell.workspace.tabs.contains(&b));
            assert_eq!(shell.workspace.active, Some(c));
            shell.open_sidebar_session(a, w, cx);
            assert_eq!(
                shell.workspace.tabs.iter().filter(|id| **id == a).count(),
                1
            );
            assert!(shell.workspace.tabs.contains(&c));
        })
        .unwrap();
    }

    #[gpui::test]
    fn smart_preview_reuses_one_slot_until_kept_or_edited(cx: &mut TestAppContext) {
        let (win, _, current) = super::super::tests::window(cx);
        let (a, b, c) = win
            .update(cx, |shell, w, cx| {
                shell.workspace.preferences.session_tabs = "smart".into();
                shell.sessions[&current].update(cx, |chat, _| chat.summary.has_messages = true);
                let a = add_chat(shell, cx);
                let b = add_chat(shell, cx);
                let c = add_chat(shell, cx);
                shell.open_sidebar_session(a, w, cx);
                assert!(shell.is_preview_tab(a));
                shell.open_sidebar_session(b, w, cx);
                assert!(shell.workspace.tabs.contains(&current));
                assert!(!shell.workspace.tabs.contains(&a));
                assert!(shell.is_preview_tab(b));
                shell.keep_preview_tab(b, cx);
                shell.open_sidebar_session(a, w, cx);
                assert!(shell.workspace.tabs.contains(&b));
                assert!(shell.is_preview_tab(a));
                let input = shell.sessions[&a].read(cx).input.clone();
                input.update(cx, |field, cx| field.set_text("keep".into(), cx));
                (a, b, c)
            })
            .unwrap();
        cx.run_until_parked();
        win.update(cx, |shell, w, cx| {
            assert!(!shell.is_preview_tab(a));
            let input = shell.sessions[&a].read(cx).input.clone();
            input.update(cx, |field, cx| field.set_text(String::new(), cx));
            shell.open_sidebar_session(c, w, cx);
            assert!(shell.workspace.tabs.contains(&a));
            assert!(shell.workspace.tabs.contains(&b));
            assert!(shell.is_preview_tab(c));
        })
        .unwrap();
    }
}
