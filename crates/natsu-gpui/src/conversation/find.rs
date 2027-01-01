//! Find in one transcript. Keep the query separate from the composer and
//! use the same absolute message positions as cross-project search.
use super::*;
use gpui::{App, KeyBinding, Task, actions};
use natsu_core::search::MessageMatcher;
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

struct UnreadCache {
    epoch: u64,
    before: Option<i64>,
    offset: usize,
    hits: Vec<usize>,
}

struct LoadedCache {
    epoch: u64,
    revision: u64,
    hits: Vec<usize>,
}

enum UnreadPlan {
    Cached {
        before: Option<i64>,
        offset: usize,
        hits: Vec<usize>,
    },
    Fetch {
        before: i64,
        read: crate::transcript::HistoryPager,
    },
}

pub(super) struct State {
    input: Entity<input::Input>,
    query: String,
    matcher: Option<Arc<MessageMatcher>>,
    unread_cache: Option<UnreadCache>,
    loaded_cache: Option<LoadedCache>,
    rows: Vec<usize>,
    selected: usize,
    revision: u64,
    searching: bool,
    failed: bool,
    job: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
    #[cfg(test)]
    last_cloned_rows: usize,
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
            matcher: None,
            unread_cache: None,
            loaded_cache: None,
            rows: vec![],
            selected: 0,
            revision: self.transcript.read(cx).text_revision,
            searching: false,
            failed: false,
            job: None,
            _subscriptions: [changed, transcript],
            #[cfg(test)]
            last_cloned_rows: 0,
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
            find.matcher = MessageMatcher::new(&find.query).map(Arc::new);
            find.unread_cache = None;
            find.loaded_cache = None;
            find.rows.clear();
            find.selected = 0;
            #[cfg(test)]
            {
                find.last_cloned_rows = 0;
            }
            self.transcript.update(cx, |view, cx| view.clear_search(cx));
        }
        find.searching = find.matcher.is_some();
        find.failed = false;
        cx.notify();
        let Some(matcher) = find.matcher.clone() else {
            return;
        };
        // The task belongs to this field. Changing the text or closing the
        // bar drops it, so an old read cannot jump to a stale match.
        find.job =
            Some(
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(if reset { 100 } else { 350 }))
                        .await;
                    let Ok(Some((
                        epoch,
                        revision,
                        unread_plan,
                        loaded_base,
                        incremental,
                        loaded_rows,
                    ))) = this.update(cx, |this, cx| {
                        let find = this.find.as_mut()?;
                        let view = this.transcript.read(cx);
                        let revision = view.text_revision;
                        let epoch = view.history_epoch();
                        let older = view.unread_history();
                        let current_before = older.as_ref().map(|(before, _)| *before);
                        let unread_plan = match &find.unread_cache {
                            Some(cache)
                                if cache.epoch == epoch && cache.before == current_before =>
                            {
                                UnreadPlan::Cached {
                                    before: current_before,
                                    offset: cache.offset,
                                    hits: cache.hits.clone(),
                                }
                            }
                            _ => match older {
                                Some((before, read)) => UnreadPlan::Fetch { before, read },
                                None => UnreadPlan::Cached {
                                    before: None,
                                    offset: 0,
                                    hits: Vec::new(),
                                },
                            },
                        };
                        let dirty_from = find
                            .loaded_cache
                            .as_ref()
                            .and_then(|cache| view.search_dirty_from(cache.epoch, cache.revision));
                        let (loaded_base, incremental, loaded_rows) = match dirty_from {
                            Some(from) => (from, true, view.history_rows()[from..].to_vec()),
                            None => (0, false, view.history_rows().to_vec()),
                        };
                        #[cfg(test)]
                        {
                            find.last_cloned_rows = loaded_rows.len();
                        }
                        Some((
                            epoch,
                            revision,
                            unread_plan,
                            loaded_base,
                            incremental,
                            loaded_rows,
                        ))
                    })
                    else {
                        return;
                    };
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            let (unread_before, unread_offset, unread_hits) = match unread_plan {
                                UnreadPlan::Cached {
                                    before,
                                    offset,
                                    hits,
                                } => (before, offset, hits),
                                UnreadPlan::Fetch { before, read } => {
                                    let page = read(before, true)?;
                                    let offset = page.rows.len();
                                    let hits = matcher.matching_rows(&page.rows);
                                    (Some(before), offset, hits)
                                }
                            };
                            let tail_hits = if loaded_rows.is_empty() {
                                Vec::new()
                            } else {
                                matcher
                                    .matching_rows(&loaded_rows)
                                    .into_iter()
                                    .map(|row| row + loaded_base)
                                    .collect()
                            };
                            Ok::<_, String>((unread_before, unread_offset, unread_hits, tail_hits))
                        })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        let Some(find) = this.find.as_mut() else {
                            return;
                        };
                        let previous = find.rows.get(find.selected).copied();
                        match result {
                            Ok((unread_before, unread_offset, unread_hits, tail_hits)) => {
                                let mut loaded_hits = if incremental {
                                    let mut prev = find
                                        .loaded_cache
                                        .take()
                                        .map(|cache| cache.hits)
                                        .unwrap_or_default();
                                    let keep = prev.partition_point(|&row| row < loaded_base);
                                    prev.truncate(keep);
                                    prev
                                } else {
                                    Vec::new()
                                };
                                loaded_hits.extend(tail_hits);
                                let mut rows =
                                    Vec::with_capacity(unread_hits.len() + loaded_hits.len());
                                rows.extend_from_slice(&unread_hits);
                                rows.extend(loaded_hits.iter().map(|&row| row + unread_offset));
                                find.unread_cache = Some(UnreadCache {
                                    epoch,
                                    before: unread_before,
                                    offset: unread_offset,
                                    hits: unread_hits,
                                });
                                find.loaded_cache = Some(LoadedCache {
                                    epoch,
                                    revision,
                                    hits: loaded_hits,
                                });
                                find.failed = false;
                                find.rows = rows;
                            }
                            Err(_) => {
                                find.failed = true;
                                find.rows.clear();
                            }
                        }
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
                }),
            );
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
                .child({
                    let is_error = !find.query.is_empty() && find.failed;
                    live_region(
                        if is_error {
                            "chat-find-status-error"
                        } else {
                            "chat-find-status"
                        },
                        is_error,
                    )
                    .aria_label(status.clone())
                    .text_size(px(12.))
                    .text_color(content(0.7))
                    .truncate()
                    .child(status)
                })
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

    fn cont_row(role: &str, text: &str) -> Row {
        Row {
            role: role.into(),
            text: text.into(),
            first: false,
            sent_at: None,
            delivered: false,
        }
    }

    fn open_test_chat(cx: &mut TestAppContext) -> gpui::WindowHandle<Conversation> {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let mut summary = store.create("codex", "/work").unwrap();
        summary.has_messages = true;
        cx.update(|cx| {
            input::bind(cx);
            bind_find(cx);
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| Conversation::new(summary, Arc::new(Mutex::new(store)), cx))
            })
            .unwrap()
        })
    }

    #[gpui::test]
    fn chat_find_caches_unread_history_and_scans_streaming_tail_incrementally(
        cx: &mut TestAppContext,
    ) {
        use natsu_core::search::matching_message_rows;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let window = open_test_chat(cx);
        let pager_calls = Arc::new(AtomicUsize::new(0));
        let unread_rows = vec![
            row("user", "archived intro"),
            row("assistant", "archived answer"),
        ];
        window
            .update(cx, |chat, w, cx| {
                chat.loaded = true;
                w.focus(&chat.input.focus_handle(cx), cx);
                chat.transcript.update(cx, |view, cx| {
                    let mut rows = Vec::new();
                    for i in 0..40 {
                        rows.push(row("user", &format!("turn {i}")));
                        rows.push(row("assistant", &format!("reply {i}")));
                    }
                    view.patch(0, rows, cx);
                    let calls = pager_calls.clone();
                    let unread = unread_rows.clone();
                    view.set_history_pager(
                        Some(2),
                        Some(Arc::new(move |before, all| {
                            assert_eq!(before, 2);
                            assert!(all);
                            calls.fetch_add(1, Ordering::SeqCst);
                            Ok(HistoryPage {
                                rows: unread.clone(),
                                ..Default::default()
                            })
                        })),
                    );
                });
            })
            .unwrap();
        cx.run_until_parked();

        // Open find and search for a needle not yet present so unread history remains paged.
        let shortcut = if cfg!(target_os = "macos") {
            "cmd-f"
        } else {
            "ctrl-f"
        };
        cx.simulate_keystrokes(window.into(), shortcut);
        cx.simulate_input(window.into(), "needle");
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(110));
        cx.run_until_parked();
        window
            .update(cx, |chat, _, _| {
                let find = chat.find.as_ref().unwrap();
                assert!(find.rows.is_empty());
                assert_eq!(pager_calls.load(Ordering::SeqCst), 1);
                assert_eq!(find.last_cloned_rows, 80);
            })
            .unwrap();

        // Multiple streaming tail patches must NOT re-read unread history and must only clone the tail.
        for step in 0..4 {
            window
                .update(cx, |chat, _, cx| {
                    chat.transcript.update(cx, |view, cx| {
                        view.patch(80, vec![row("assistant", &format!("streaming {step}"))], cx);
                    });
                })
                .unwrap();
            cx.run_until_parked();
            cx.executor().advance_clock(Duration::from_millis(360));
            cx.run_until_parked();
            window
                .update(cx, |chat, _, _| {
                    let find = chat.find.as_ref().unwrap();
                    assert!(find.rows.is_empty());
                    assert_eq!(
                        pager_calls.load(Ordering::SeqCst),
                        1,
                        "unread pager must be read only once across streaming tail patches"
                    );
                    assert_eq!(find.last_cloned_rows, 1);
                })
                .unwrap();
        }

        // Now clear pager so history is complete and test incremental tail match mutations:
        // 1) tail new match, 2) tail match overwritten/removed, 3) multi-row continuation (`first: false`).
        window
            .update(cx, |chat, _, cx| {
                chat.transcript.update(cx, |view, _| {
                    view.set_history_pager(None, None);
                });
                chat.transcript.update(cx, |view, cx| {
                    view.patch(80, vec![row("assistant", "first nee")], cx);
                });
            })
            .unwrap();
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(360));
        cx.run_until_parked();
        window
            .update(cx, |chat, _, cx| {
                let find = chat.find.as_ref().unwrap();
                let oracle =
                    matching_message_rows(chat.transcript.read(cx).history_rows(), "needle");
                assert_eq!(find.rows, oracle);
                assert!(find.rows.is_empty());
            })
            .unwrap();

        // Append continuation row (`first: false`) completing "needle" across row 80 + 81.
        window
            .update(cx, |chat, _, cx| {
                chat.transcript.update(cx, |view, cx| {
                    view.patch(81, vec![cont_row("assistant", "dle split")], cx);
                });
            })
            .unwrap();
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(360));
        cx.run_until_parked();
        window
            .update(cx, |chat, _, cx| {
                let find = chat.find.as_ref().unwrap();
                let oracle =
                    matching_message_rows(chat.transcript.read(cx).history_rows(), "needle");
                assert_eq!(oracle, [80]);
                assert_eq!(find.rows, oracle);
                assert_eq!(
                    find.last_cloned_rows, 2,
                    "must align back to first: true row 80"
                );
            })
            .unwrap();

        // Overwrite continuation row so the match disappears.
        window
            .update(cx, |chat, _, cx| {
                chat.transcript.update(cx, |view, cx| {
                    view.patch(81, vec![cont_row("assistant", "ver mind")], cx);
                });
            })
            .unwrap();
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(360));
        cx.run_until_parked();
        window
            .update(cx, |chat, _, cx| {
                let find = chat.find.as_ref().unwrap();
                let oracle =
                    matching_message_rows(chat.transcript.read(cx).history_rows(), "needle");
                assert!(oracle.is_empty());
                assert_eq!(find.rows, oracle);
                assert_eq!(find.last_cloned_rows, 2);
            })
            .unwrap();
    }

    #[gpui::test]
    fn chat_find_invalidates_on_prepend_replace_overflow_and_retries_after_error(
        cx: &mut TestAppContext,
    ) {
        use natsu_core::search::matching_message_rows;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        let window = open_test_chat(cx);
        let should_fail = Arc::new(AtomicBool::new(true));
        let pager_calls = Arc::new(AtomicUsize::new(0));
        window
            .update(cx, |chat, w, cx| {
                chat.loaded = true;
                w.focus(&chat.input.focus_handle(cx), cx);
                chat.transcript.update(cx, |view, cx| {
                    let mut rows = vec![row("user", "hello"), row("assistant", "alpha hit")];
                    for i in 0..30 {
                        rows.push(row("user", &format!("filler q {i}")));
                        rows.push(row("assistant", &format!("filler a {i}")));
                    }
                    view.patch(0, rows, cx);
                    let fail = should_fail.clone();
                    let calls = pager_calls.clone();
                    view.set_history_pager(
                        Some(2),
                        Some(Arc::new(move |before, all| {
                            assert_eq!(before, 2);
                            assert!(all);
                            calls.fetch_add(1, Ordering::SeqCst);
                            if fail.load(Ordering::SeqCst) {
                                Err("db locked".into())
                            } else {
                                Ok(HistoryPage {
                                    rows: vec![
                                        row("user", "alpha earlier"),
                                        row("assistant", "unrelated"),
                                    ],
                                    ..Default::default()
                                })
                            }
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
        cx.simulate_input(window.into(), "alpha");
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(110));
        cx.run_until_parked();
        window
            .update(cx, |chat, _, _| {
                let find = chat.find.as_ref().unwrap();
                assert!(find.failed);
                assert!(find.rows.is_empty());
                assert!(find.unread_cache.is_none());
                assert!(find.loaded_cache.is_none());
                assert_eq!(pager_calls.load(Ordering::SeqCst), 1);
            })
            .unwrap();

        // Next patch after pager recovers must retry and succeed, then reveal_saved_search prepends history.
        should_fail.store(false, Ordering::SeqCst);
        window
            .update(cx, |chat, _, cx| {
                chat.transcript.update(cx, |view, cx| {
                    view.patch(62, vec![row("user", "alpha tail")], cx);
                });
            })
            .unwrap();
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(360));
        cx.run_until_parked();
        window
            .update(cx, |chat, _, cx| {
                let find = chat.find.as_ref().unwrap();
                assert!(!find.failed);
                assert_eq!(find.rows, [0, 3, 64]);
                assert!(chat.transcript.read(cx).history_complete());
                let oracle =
                    matching_message_rows(chat.transcript.read(cx).history_rows(), "alpha");
                assert_eq!(find.rows, oracle);
            })
            .unwrap();

        // replace_history must invalidate cached hits and rescan cleanly.
        window
            .update(cx, |chat, _, cx| {
                chat.transcript.update(cx, |view, cx| {
                    view.replace_history(
                        vec![row("user", "fresh"), row("assistant", "alpha replaced")],
                        cx,
                    );
                });
            })
            .unwrap();
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(360));
        cx.run_until_parked();
        window
            .update(cx, |chat, _, cx| {
                let find = chat.find.as_ref().unwrap();
                let oracle =
                    matching_message_rows(chat.transcript.read(cx).history_rows(), "alpha");
                assert_eq!(oracle, [1]);
                assert_eq!(find.rows, oracle);
            })
            .unwrap();

        // Exceeding the bounded patch log (> 256 patches) must safely fall back to full rescan.
        window
            .update(cx, |chat, _, cx| {
                chat.transcript.update(cx, |view, cx| {
                    for i in 0..270 {
                        let text = if i == 0 {
                            "alpha overflow".to_owned()
                        } else {
                            format!("tick {i}")
                        };
                        view.patch(2 + usize::from(i > 0), vec![row("assistant", &text)], cx);
                    }
                });
            })
            .unwrap();
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(360));
        cx.run_until_parked();
        window
            .update(cx, |chat, _, cx| {
                let find = chat.find.as_ref().unwrap();
                let rows = chat.transcript.read(cx).history_rows();
                let oracle = matching_message_rows(rows, "alpha");
                assert_eq!(find.rows, oracle);
                assert_eq!(find.last_cloned_rows, rows.len());
            })
            .unwrap();
    }

    #[gpui::test]
    fn chat_find_long_history_incremental_clones_only_tail_rows(cx: &mut TestAppContext) {
        use natsu_core::search::matching_message_rows;

        let window = open_test_chat(cx);
        let total_rows = 2_000usize;
        window
            .update(cx, |chat, w, cx| {
                chat.loaded = true;
                w.focus(&chat.input.focus_handle(cx), cx);
                chat.transcript.update(cx, |view, cx| {
                    let mut rows = Vec::with_capacity(total_rows);
                    for i in 0..(total_rows / 2) {
                        rows.push(row("user", &format!("Long prompt {i} with context")));
                        let body = if i % 100 == 0 {
                            format!("Long reply {i} mentioning benchmark_token here")
                        } else {
                            format!("Long reply {i} with ordinary prose")
                        };
                        rows.push(row("assistant", &body));
                    }
                    view.patch(0, rows, cx);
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
        cx.simulate_input(window.into(), "benchmark_token");
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(110));
        cx.run_until_parked();
        window
            .update(cx, |chat, _, cx| {
                let find = chat.find.as_ref().unwrap();
                let oracle = matching_message_rows(
                    chat.transcript.read(cx).history_rows(),
                    "benchmark_token",
                );
                assert_eq!(find.rows, oracle);
                assert_eq!(find.last_cloned_rows, total_rows);
            })
            .unwrap();

        // Streaming update to the tail message only clones that single row.
        window
            .update(cx, |chat, _, cx| {
                chat.transcript.update(cx, |view, cx| {
                    view.patch(
                        total_rows - 1,
                        vec![row("assistant", "Updated tail with benchmark_token")],
                        cx,
                    );
                });
            })
            .unwrap();
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(360));
        cx.run_until_parked();
        window
            .update(cx, |chat, _, cx| {
                let find = chat.find.as_ref().unwrap();
                let oracle = matching_message_rows(
                    chat.transcript.read(cx).history_rows(),
                    "benchmark_token",
                );
                assert_eq!(find.rows, oracle);
                assert_eq!(find.last_cloned_rows, 1);
            })
            .unwrap();
    }
}
