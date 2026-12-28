//! Find in one transcript. Keep the query separate from the composer and
//! use the same absolute message positions as cross-project search.
use super::*;
use gpui::{App, KeyBinding, Task, actions};
use natsu_core::search::matching_message_rows;
use std::time::Duration;

actions!(conversation, [FindInChat, DismissChatFind]);

pub(crate) fn bind_find(cx: &mut App) {
    let key = if cfg!(target_os = "macos") {
        "cmd-f"
    } else {
        "ctrl-f"
    };
    cx.bind_keys([
        KeyBinding::new(key, FindInChat, Some("Session")),
        KeyBinding::new("escape", DismissChatFind, Some("ChatFind")),
    ]);
}

pub(super) struct State {
    input: Entity<input::Input>,
    query: String,
    rows: Vec<usize>,
    selected: usize,
    revision: u64,
    searching: bool,
    failed: bool,
    job: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

impl Conversation {
    pub(super) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.summary.has_messages && self.settings.mono.is_none() {
            return;
        }
        if let Some(find) = &self.find {
            find.input.update(cx, |input, cx| {
                input.select_range(0..input.content.len(), cx)
            });
            window.focus(&find.input.focus_handle(cx), cx);
            return;
        }
        let label = tr("Find in this chat");
        let field = cx.new(|cx| input::Input::field(label, label, content(0.45), cx));
        let changed = cx.subscribe(&field, |this, _, _: &input::Changed, cx| {
            this.search_chat(true, cx);
        });
        let transcript = cx.observe(&self.transcript, |this, view, cx| {
            if this.find.as_ref().is_some_and(|f| {
                !f.query.is_empty() && !f.searching && f.revision != view.read(cx).text_revision
            }) {
                this.search_chat(false, cx);
            }
        });
        window.focus(&field.focus_handle(cx), cx);
        self.find = Some(State {
            input: field,
            query: String::new(),
            rows: vec![],
            selected: 0,
            revision: self.transcript.read(cx).text_revision,
            searching: false,
            failed: false,
            job: None,
            _subscriptions: [changed, transcript],
        });
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        self.transcript.update(cx, |view, cx| view.clear_search(cx));
        window.focus(&self.input.focus_handle(cx), cx);
        cx.notify();
    }

    fn search_chat(&mut self, reset: bool, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else { return };
        if reset {
            find.job = None;
            find.query = find.input.read(cx).content.trim().to_owned();
            find.rows.clear();
            find.selected = 0;
            self.transcript.update(cx, |view, cx| view.clear_search(cx));
        }
        find.searching = !find.query.is_empty();
        find.failed = false;
        cx.notify();
        if !find.searching {
            return;
        }
        let query = find.query.clone();
        // The task belongs to this field. Changing the text or closing the
        // bar drops it, so an old read cannot jump to a stale match.
        find.job = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(if reset { 100 } else { 350 }))
                .await;
            let Ok((revision, rows, older)) = this.update(cx, |this, cx| {
                let view = this.transcript.read(cx);
                (
                    view.text_revision,
                    view.history_rows().to_vec(),
                    view.unread_history(),
                )
            }) else {
                return;
            };
            let result = cx
                .background_executor()
                .spawn(async move {
                    let mut hits = vec![];
                    let mut offset = 0;
                    if let Some((before, read)) = older {
                        let page = read(before, true)?;
                        offset = page.rows.len();
                        hits = matching_message_rows(&page.rows, &query);
                    }
                    hits.extend(
                        matching_message_rows(&rows, &query)
                            .into_iter()
                            .map(|row| row + offset),
                    );
                    Ok::<_, String>(hits)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(find) = this.find.as_mut() else {
                    return;
                };
                let previous = find.rows.get(find.selected).copied();
                find.failed = result.is_err();
                find.rows = result.unwrap_or_default();
                find.selected = previous
                    .and_then(|row| find.rows.binary_search(&row).ok())
                    .unwrap_or(0);
                find.revision = revision;
                find.searching = false;
                if find.rows.is_empty() {
                    this.transcript.update(cx, |view, cx| view.clear_search(cx));
                } else if previous != find.rows.get(find.selected).copied() {
                    this.show_find_hit(cx);
                }
                // Coalesce streaming patches without starving a long-running search.
                if this.transcript.read(cx).text_revision != revision {
                    this.search_chat(false, cx);
                }
                cx.notify();
            });
        }));
    }

    fn show_find_hit(&mut self, cx: &mut Context<Self>) {
        let Some(find) = &self.find else { return };
        if let Some(&row) = find.rows.get(find.selected) {
            self.transcript.update(cx, |view, cx| {
                view.reveal_saved_search(row, &find.query, cx)
            });
        }
    }

    fn step_find(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else { return };
        if find.rows.is_empty() || find.input.read(cx).is_composing() {
            return;
        }
        find.selected =
            (find.selected as isize + delta).rem_euclid(find.rows.len() as isize) as usize;
        self.show_find_hit(cx);
        cx.notify();
    }

    pub(super) fn find_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let find = self.find.as_ref()?;
        let count = find.rows.len();
        let status = if find.query.is_empty() {
            String::new()
        } else if find.failed {
            tr("Could not search older messages").into()
        } else if find.searching && count == 0 {
            tr("Searching…").into()
        } else if count == 0 {
            tr("No matches").into()
        } else {
            tr_fmt(
                "{current} of {count} messages",
                &[("current", &(find.selected + 1)), ("count", &count)],
            )
        };
        Some(
            div()
                .id("chat-find")
                .debug_selector(|| "chat-find".into())
                .key_context("ChatFind")
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_1()
                .h(px(38.))
                .px_3()
                .border_b_1()
                .border_color(content(0.09))
                .capture_action(cx.listener(|this, _: &input::Submit, _, cx| {
                    this.step_find(1, cx);
                    cx.stop_propagation();
                }))
                .capture_action(cx.listener(|this, _: &input::Newline, _, cx| {
                    this.step_find(-1, cx);
                    cx.stop_propagation();
                }))
                .on_action(cx.listener(|this, _: &DismissChatFind, window, cx| {
                    if !this
                        .find
                        .as_ref()
                        .is_some_and(|f| f.input.read(cx).is_composing())
                    {
                        this.close_find(window, cx);
                    }
                }))
                .child(icon("search", 14.).text_color(content(0.6)))
                .child(div().flex_1().min_w_0().px_1().child(find.input.clone()))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(content(0.7))
                        .truncate()
                        .child(status),
                )
                .child(
                    icon_button_enabled(
                        "chat-find-prev",
                        tr("Previous matching message"),
                        "chevron-up",
                        count > 0,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.step_find(-1, cx))),
                )
                .child(
                    icon_button_enabled(
                        "chat-find-next",
                        tr("Next matching message"),
                        "chevron-down",
                        count > 0,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.step_find(1, cx))),
                )
                .child(
                    icon_button("chat-find-close", tr("Close Search"), "close")
                        .on_click(cx.listener(|this, _, window, cx| this.close_find(window, cx))),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use natsu_core::{
        store::{HistoryPage, Store},
        transcript::Row,
    };
    use std::sync::Mutex;

    fn row(role: &str, text: &str) -> Row {
        Row {
            role: role.into(),
            text: text.into(),
            first: true,
            sent_at: None,
            delivered: false,
        }
    }

    #[gpui::test]
    fn chat_find_cycles_across_unread_pages_updates_live_and_keeps_the_draft(
        cx: &mut TestAppContext,
    ) {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let mut summary = store.create("codex", "/work").unwrap();
        summary.has_messages = true;
        let window = cx.update(|cx| {
            input::bind(cx);
            bind_find(cx);
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| Conversation::new(summary, Arc::new(Mutex::new(store)), cx))
            })
            .unwrap()
        });
        window
            .update(cx, |chat, w, cx| {
                chat.loaded = true;
                chat.input
                    .update(cx, |field, cx| field.set_text("我的草稿".into(), cx));
                w.focus(&chat.input.focus_handle(cx), cx);
                chat.transcript.update(cx, |view, cx| {
                    let mut rows = vec![row("user", "a question"), row("assistant", "当前内存")];
                    for _ in 0..30 {
                        rows.extend([
                            row("user", "later question"),
                            row("assistant", "later reply"),
                        ]);
                    }
                    view.patch(0, rows, cx);
                    view.set_history_pager(
                        Some(2),
                        Some(Arc::new(|before, all| {
                            assert_eq!(before, 2);
                            assert!(all);
                            Ok(HistoryPage {
                                rows: vec![
                                    row("user", "内存用量"),
                                    row("assistant", "early answer"),
                                ],
                                ..Default::default()
                            })
                        })),
                    );
                });
            })
            .unwrap();
        cx.run_until_parked();
        let shortcut = if cfg!(target_os = "macos") {
            "cmd-f"
        } else {
            "ctrl-f"
        };
        cx.simulate_keystrokes(window.into(), shortcut);
        cx.run_until_parked();
        window
            .update(cx, |chat, w, cx| {
                assert!(
                    chat.find
                        .as_ref()
                        .unwrap()
                        .input
                        .focus_handle(cx)
                        .is_focused(w)
                );
            })
            .unwrap();
        cx.simulate_input(window.into(), "内存");
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(110));
        cx.run_until_parked();
        window
            .update(cx, |chat, _, cx| {
                let find = chat.find.as_ref().unwrap();
                assert_eq!(find.rows, [0, 3]);
                assert_eq!(find.selected, 0);
                assert!(chat.transcript.read(cx).history_complete());
            })
            .unwrap();
        for (key, at) in [("enter", 1), ("enter", 0), ("shift-enter", 1)] {
            cx.simulate_keystrokes(window.into(), key);
            cx.run_until_parked();
            window
                .update(cx, |chat, _, _| {
                    assert_eq!(chat.find.as_ref().unwrap().selected, at)
                })
                .unwrap();
        }
        window
            .update(cx, |chat, _, cx| {
                chat.transcript.update(cx, |view, cx| {
                    view.patch(62, vec![row("user", "内存更新")], cx)
                });
            })
            .unwrap();
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(360));
        cx.run_until_parked();
        window
            .update(cx, |chat, _, _| {
                let find = chat.find.as_ref().unwrap();
                assert_eq!(find.rows, [0, 3, 64]);
                assert_eq!(find.selected, 1);
            })
            .unwrap();
        cx.simulate_keystrokes(window.into(), shortcut);
        cx.simulate_input(window.into(), "没找到");
        cx.simulate_keystrokes(window.into(), "escape");
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.run_until_parked();
        window
            .update(cx, |chat, w, cx| {
                assert!(chat.find.is_none());
                assert!(chat.input.focus_handle(cx).is_focused(w));
                assert_eq!(chat.input.read(cx).content, "我的草稿");
                assert!(!chat.busy);
            })
            .unwrap();
    }
}
