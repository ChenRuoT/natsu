//! Desktop archive intent. Remote requests and internal Mono cleanup have
//! their own lifecycle and continue to use toggle_archive directly.
use super::*;

#[derive(Default)]
pub(super) struct State {
    pub(super) armed: Option<i64>,
    prompting: bool,
    undo: Option<Undo>,
}

struct Undo {
    id: i64,
    reopen: bool,
    _expiry: gpui::Task<()>,
}

#[derive(Clone, Copy)]
pub(super) enum Feedback {
    Silent,
    OfferUndo,
    Reopen,
    ReopenPinned,
}

impl Shell {
    pub(super) fn click_archive(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if !self.session_summaries.contains_key(&id) || self.archiving.contains(&id) {
            return;
        }
        let chat = self.session_metadata(id, cx);
        if chat.summary.archived {
            self.toggle_archive(id, cx);
        } else if chat.busy || chat.needs_approval() || self.archive.armed == Some(id) {
            self.request_archive_sessions(vec![id], window, cx).detach();
        } else {
            self.archive.armed = Some(id);
            self.notify_sidebar(cx);
        }
    }

    /// The returned task finishes when the decision is made, so a linked
    /// activity notice can then track the existing asynchronous store write.
    pub(super) fn request_archive_sessions(
        &mut self,
        mut ids: Vec<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Task<()> {
        self.archive.armed = None;
        let mut seen = HashSet::new();
        ids.retain(|id| seen.insert(*id) && self.can_archive(*id, cx));
        if ids.is_empty() || self.archive.prompting {
            return gpui::Task::ready(());
        }
        let running = |id| {
            let chat = self.session_metadata(id, cx);
            chat.busy || chat.needs_approval()
        };
        if !ids.iter().copied().any(running) {
            self.archive_selection(ids, cx);
            return gpui::Task::ready(());
        }
        let title = match ids.as_slice() {
            [id] => tr_fmt(
                "Archive “{title}”?",
                &[("title", &self.session_metadata(*id, cx).display_title())],
            ),
            _ => tr_fmt("Archive {count} conversations?", &[("count", &ids.len())]),
        };
        self.archive.prompting = true;
        let prompt = window.prompt(
            gpui::PromptLevel::Critical,
            &title,
            Some(tr("Running work will stop and pending requests will be dismissed. Undo cannot restart the work.")),
            &[
                gpui::PromptButton::cancel(tr("Cancel")),
                gpui::PromptButton::new(tr("Archive")),
            ],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let confirmed = prompt.await == Ok(1);
            let _ = this.update(cx, |this, cx| {
                this.archive.prompting = false;
                if confirmed {
                    this.archive_selection(ids, cx);
                }
            });
        })
    }

    fn can_archive(&self, id: i64, cx: &App) -> bool {
        self.session_summaries.contains_key(&id)
            && !self.deleting.contains(&id)
            && !self.archiving.contains(&id)
            && !self.session_metadata(id, cx).summary.archived
    }

    fn archive_selection(&mut self, ids: Vec<i64>, cx: &mut Context<Self>) {
        // Never toggle an already archived chat back if another window acted
        // while the sheet was open. Keep the original selection throughout.
        let feedback = if ids.len() == 1 {
            Feedback::OfferUndo
        } else {
            Feedback::Silent
        };
        for id in ids {
            if self.can_archive(id, cx) {
                self.set_session_archived(id, true, feedback, cx);
            }
        }
    }

    pub(super) fn archive_feedback(
        &mut self,
        id: i64,
        feedback: Feedback,
        was_open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.archive.undo.as_ref().is_some_and(|undo| undo.id == id) {
            self.archive.undo = None;
        }
        match feedback {
            Feedback::Silent => return,
            Feedback::Reopen => self.open(id, window, cx),
            Feedback::ReopenPinned => {
                self.open(id, window, cx);
                if let Some(tab) = self.workspace.tab_of(id).map(TitleTab::Session)
                    && !self.tab_pinned(&tab)
                {
                    self.toggle_pin_tab(tab, cx);
                }
            }
            Feedback::OfferUndo => {
                let expiry = cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(8))
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        this.archive.undo = None;
                        cx.notify();
                    });
                });
                self.archive.undo = Some(Undo {
                    id,
                    reopen: was_open,
                    _expiry: expiry,
                });
            }
        }
        cx.notify();
    }

    pub(super) fn undo_archive(&mut self, cx: &mut Context<Self>) {
        if let Some(undo) = self.archive.undo.take() {
            let id = undo.id;
            if self.session_summaries.contains_key(&id)
                && !self.deleting.contains(&id)
                && self.session_metadata(id, cx).summary.archived
            {
                let feedback = if undo.reopen {
                    Feedback::Reopen
                } else {
                    Feedback::Silent
                };
                self.set_session_archived(id, false, feedback, cx);
            }
            cx.notify();
        }
    }

    pub(super) fn archive_notice(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let id = self.archive.undo.as_ref()?.id;
        let summary = self.session_summaries.get(&id)?;
        if !summary.archived {
            return None;
        }
        let text = tr_fmt(
            "Archived “{title}”",
            &[("title", &self.session_metadata(id, cx).display_title())],
        );
        Some(
            div()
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
                        .id("undo-archive")
                        .role(Role::Button)
                        .aria_label(tr("Undo"))
                        .flex_shrink_0()
                        .cursor_pointer()
                        .text_color(content(0.9))
                        .hover(|s| s.underline())
                        .child(tr("Undo"))
                        .tab_index(0)
                        .focus_visible(crate::theme::focus_ring)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.archive.undo.as_ref().is_some_and(|undo| undo.id == id) {
                                this.undo_archive(cx);
                            }
                        })),
                )
                .into_any_element(),
        )
    }
}
