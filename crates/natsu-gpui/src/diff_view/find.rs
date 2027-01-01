//! In-page find bar and virtualized match navigation for DiffView.
use super::*;
use gpui::{Entity, Toggled};
use std::{ops::Range, time::Duration};

const FIND_DEBOUNCE_MS: u64 = 80;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Match {
    pub(super) file_id: SharedString,
    pub(super) block: usize,
    pub(super) line: usize,
    pub(super) range: Range<usize>,
}

pub(super) struct State {
    pub(super) input: Entity<Input>,
    pub(super) query: String,
    pub(super) match_case: bool,
    pub(super) matches: Vec<Match>,
    pub(super) by_line: HashMap<(SharedString, usize, usize), Range<usize>>,
    pub(super) selected: usize,
    pub(super) job: Option<Task<()>>,
    ticket: Arc<()>,
    pending_step: Option<isize>,
    _subscription: Subscription,
}

fn collect_matches(
    files: &[DiffFile],
    query: &str,
    match_case: bool,
    ticket: &std::sync::Weak<()>,
) -> Vec<Match> {
    let Some(pattern) = natsu_core::search::literal_pattern(query, match_case) else {
        return vec![];
    };
    let mut matches = Vec::new();
    for file in files {
        if file.binary || file.too_large || file.empty_message.is_some() {
            continue;
        }
        for (b, block) in file.blocks.iter().enumerate() {
            let Block::Hunk { lines, .. } = block else {
                continue;
            };
            for (i, line) in lines.iter().enumerate() {
                if line.kind == LineKind::Hunk {
                    continue;
                }
                if ticket.strong_count() == 0 {
                    return Vec::new();
                }
                let text = expand_tabs(&line.text);
                for range in pattern.find_iter(&text).map(|m| m.range()) {
                    matches.push(Match {
                        file_id: file.id.clone(),
                        block: b,
                        line: i,
                        range,
                    });
                }
            }
        }
    }
    matches
}

fn index_by_line(matches: &[Match]) -> HashMap<(SharedString, usize, usize), Range<usize>> {
    let mut by_line: HashMap<(SharedString, usize, usize), Range<usize>> = HashMap::new();
    for (idx, m) in matches.iter().enumerate() {
        by_line
            .entry((m.file_id.clone(), m.block, m.line))
            .or_insert(idx..idx)
            .end = idx + 1;
    }
    by_line
}

fn search_background(current: bool) -> Hsla {
    let mut color: Hsla = if current {
        accent_color()
    } else {
        rgb(0xe2c08d).into()
    };
    color.a = if current { 0.62 } else { 0.46 };
    color
}

/// Merge syntax highlight spans with search match backgrounds without overlapping ranges.
pub(super) fn mark_line_styles(
    text_len: usize,
    styles: Vec<(Range<usize>, HighlightStyle)>,
    matches: &[(Range<usize>, bool)],
) -> Vec<(Range<usize>, HighlightStyle)> {
    if matches.is_empty() || text_len == 0 {
        return styles;
    }
    // Both inputs are ordered, disjoint byte spans. Advance each cursor once.
    let (mut i, mut j, mut pos) = (0, 0, 0);
    let mut out = Vec::with_capacity(styles.len() + matches.len());
    while pos < text_len {
        while i < styles.len() && styles[i].0.end <= pos {
            i += 1;
        }
        while j < matches.len() && matches[j].0.end <= pos {
            j += 1;
        }
        let mut end = text_len;
        let mut style = HighlightStyle::default();
        if let Some((r, s)) = styles.get(i) {
            if r.start <= pos {
                style = *s;
                end = end.min(r.end);
            } else {
                end = end.min(r.start);
            }
        }
        if let Some((r, current)) = matches.get(j) {
            if r.start <= pos {
                style.background_color = Some(search_background(*current));
                end = end.min(r.end);
            } else {
                end = end.min(r.start);
            }
        }
        out.push((pos..end, style));
        pos = end;
    }
    out
}

impl DiffView {
    pub(super) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.files.is_empty() {
            return;
        }
        if let Some(find) = &self.find {
            find.input.update(cx, |input, cx| {
                input.select_range(0..input.content.len(), cx)
            });
            window.focus(&find.input.focus_handle(cx), cx);
            return;
        }
        let label = tr("Find in diff");
        let field = cx.new(|cx| Input::field(label, label, content(0.45), cx));
        let subscription = cx.subscribe(&field, |this, _, _: &input::Changed, cx| {
            this.on_find_input_changed(cx);
        });
        window.focus(&field.focus_handle(cx), cx);
        self.find = Some(State {
            input: field,
            query: String::new(),
            match_case: false,
            matches: Vec::new(),
            by_line: HashMap::new(),
            selected: 0,
            job: None,
            ticket: Arc::new(()),
            pending_step: None,
            _subscription: subscription,
        });
        cx.notify();
    }

    pub(super) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.take().is_some() {
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    fn is_find_composing(&self, cx: &App) -> bool {
        self.find
            .as_ref()
            .is_some_and(|f| f.input.read(cx).is_composing())
    }

    fn on_find_input_changed(&mut self, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else { return };
        find.query = find.input.read(cx).content.to_string();
        self.schedule_find(true, cx);
    }

    pub(super) fn schedule_find(&mut self, changed: bool, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else { return };
        find.job = None;
        find.ticket = Arc::new(());
        let ticket = Arc::downgrade(&find.ticket);
        let previous = if changed {
            find.pending_step = None;
            None
        } else {
            find.matches.get(find.selected).cloned()
        };
        let old_index = if changed { 0 } else { find.selected };
        find.selected = 0;
        let old = (
            std::mem::take(&mut find.matches),
            std::mem::take(&mut find.by_line),
        );
        if !old.0.is_empty() {
            cx.background_executor()
                .spawn(async move { drop(old) })
                .detach();
        }
        cx.notify();
        if find.query.is_empty() || self.files.is_empty() {
            find.pending_step = None;
            return;
        }
        let query = find.query.clone();
        let match_case = find.match_case;
        let files = self.files.clone();
        find.job = Some(cx.spawn(async move |this, cx| {
            if changed {
                cx.background_executor()
                    .timer(Duration::from_millis(FIND_DEBOUNCE_MS))
                    .await;
            }
            let check = ticket.clone();
            let (matches, by_line, index) = cx
                .background_executor()
                .spawn(async move {
                    let matches = collect_matches(&files, &query, match_case, &check);
                    let index = previous
                        .and_then(|prev| matches.iter().position(|m| *m == prev))
                        .unwrap_or_else(|| old_index.min(matches.len().saturating_sub(1)));
                    let by_line = index_by_line(&matches);
                    (matches, by_line, index)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(find) = &mut this.find else { return };
                if !ticket.ptr_eq(&Arc::downgrade(&find.ticket)) {
                    return;
                }
                find.job = None;
                find.matches = matches;
                find.by_line = by_line;
                let step = find.pending_step.take();
                if !find.matches.is_empty() {
                    find.selected = step.map_or(index, |n| {
                        n.rem_euclid(find.matches.len() as isize) as usize
                    });
                    if changed || step.is_some() {
                        this.reveal_current_match(cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn step_find(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.is_find_composing(cx) {
            return;
        }
        let Some(find) = &mut self.find else { return };
        if find.job.is_some() {
            // The first Enter accepts the pending first result. Shift-Enter starts at the end.
            find.pending_step = Some(find.pending_step.map_or(delta.min(0), |n| n + delta));
            return;
        }
        if find.matches.is_empty() {
            return;
        }
        find.selected =
            (find.selected as isize + delta).rem_euclid(find.matches.len() as isize) as usize;
        self.reveal_current_match(cx);
        cx.notify();
    }

    fn toggle_match_case(&mut self, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else { return };
        find.match_case = !find.match_case;
        self.schedule_find(true, cx);
    }

    fn reveal_current_match(&mut self, cx: &mut Context<Self>) {
        let Some(m) = self
            .find
            .as_ref()
            .and_then(|f| f.matches.get(f.selected))
            .cloned()
        else {
            return;
        };
        let Some(&file_ix) = self.by_id.get(&m.file_id) else {
            return;
        };
        if self.open.insert(m.file_id.clone()) {
            self.rebuild(cx);
        }
        let Some(row_ix) = self.rows.iter().position(|r| {
            r.file == file_ix
                && matches!(
                    r.kind,
                    RowKind::Line { block, line, .. } if block == m.block && line == m.line
                )
        }) else {
            return;
        };
        self.pending = None;
        self.scroll_to_px(self.offsets[row_ix] - FILE_HEADER - 8.);
        self.reveal_match_horizontally(file_ix, &m);
    }

    fn reveal_match_horizontally(&mut self, file_ix: usize, m: &Match) {
        let lane = self.lane_width();
        if lane <= 0. {
            return;
        }
        let Some(line) = self
            .files
            .get(file_ix)
            .and_then(|f| f.blocks.get(m.block))
            .and_then(|b| b.lines().get(m.line))
        else {
            return;
        };
        let text = expand_tabs(&line.text);
        if m.range.end > text.len()
            || !text.is_char_boundary(m.range.start)
            || !text.is_char_boundary(m.range.end)
        {
            return;
        }
        let start_col = diff::visual_columns(&text[..m.range.start]) as f32;
        let end_col = diff::visual_columns(&text[..m.range.end]) as f32;
        let char_w = self.char_width.get().unwrap_or(7.5);
        // Code lane has pl_3() (12px) left padding.
        let match_left = 12. + start_col * char_w;
        let match_right = 12. + end_col * char_w;
        if match_left < self.scroll_x + 24. || match_right > self.scroll_x + lane - 24. {
            let target_x = (match_left - lane * 0.25).max(0.);
            self.scroll_x = target_x.clamp(0., self.max_scroll_x());
        }
    }

    pub(super) fn mark_find_styles(
        &self,
        file_id: &SharedString,
        block: usize,
        line: usize,
        text_len: usize,
        styles: Vec<(Range<usize>, HighlightStyle)>,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let Some(find) = &self.find else {
            return styles;
        };
        let Some(indices) = find.by_line.get(&(file_id.clone(), block, line)) else {
            return styles;
        };
        let line_matches: Vec<(Range<usize>, bool)> = indices
            .clone()
            .filter_map(|idx| {
                let m = find.matches.get(idx)?;
                Some((m.range.clone(), idx == find.selected))
            })
            .collect();
        mark_line_styles(text_len, styles, &line_matches)
    }

    pub(super) fn find_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let find = self.find.as_ref()?;
        let count = find.matches.len();
        let has_query = !find.query.is_empty();
        let bad = has_query && find.job.is_none() && count == 0;
        let status = if !has_query {
            String::new()
        } else if count == 0 {
            if find.job.is_some() {
                String::new()
            } else {
                tr("No matches").into()
            }
        } else {
            tr_fmt(
                "{current} of {total}{more}",
                &[
                    ("current", &(find.selected + 1)),
                    ("total", &count.min(999)),
                    ("more", &if count > 999 { "+" } else { "" }),
                ],
            )
        };
        let match_case = find.match_case;
        Some(
            div()
                .id("diff-find")
                .debug_selector(|| "diff-find".into())
                .key_context("DiffFind")
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_1()
                .h(px(36.))
                .px_3()
                .border_b_1()
                .border_color(stroke())
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .capture_action(cx.listener(|this, _: &input::Submit, _, cx| {
                    if !this.is_find_composing(cx) {
                        this.step_find(1, cx);
                        cx.stop_propagation();
                    }
                }))
                .capture_action(cx.listener(|this, _: &input::Newline, _, cx| {
                    if !this.is_find_composing(cx) {
                        this.step_find(-1, cx);
                        cx.stop_propagation();
                    }
                }))
                .on_action(cx.listener(|this, _: &DismissFind, window, cx| {
                    if !this.is_find_composing(cx) {
                        this.close_find(window, cx);
                    }
                }))
                .child(icon("search", 14.).text_color(content(0.6)))
                .child(
                    div()
                        .h(px(26.))
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .items_center()
                        .px_2()
                        .rounded_md()
                        .border_1()
                        .border_color(if bad {
                            rgb(0xf87171).opacity(0.55).into()
                        } else {
                            content(0.1)
                        })
                        .bg(content(0.06))
                        .child(div().flex_1().min_w_0().child(find.input.clone()))
                        .child(
                            live_status("diff-find-status")
                                .aria_label(status.clone())
                                .flex_shrink_0()
                                .min_w(px(72.))
                                .text_right()
                                .text_size(px(11.))
                                .font_features(tabular())
                                .text_color(if bad {
                                    rgb(0xf87171).into()
                                } else {
                                    content(0.5)
                                })
                                .child(status),
                        ),
                )
                .child(
                    div()
                        .id("diff-find-match-case")
                        .role(Role::Button)
                        .aria_label(tr("Match Case"))
                        .aria_toggled(if match_case {
                            Toggled::True
                        } else {
                            Toggled::False
                        })
                        .tab_index(0)
                        .focus_visible(crate::theme::focus_ring)
                        .size(px(24.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_md()
                        .font_family(crate::fonts::mono())
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(content(if match_case { 1. } else { 0.6 }))
                        .when(match_case, |d| d.bg(accent_color().opacity(0.25)))
                        .hover(|s| s.bg(content(0.1)))
                        .child("Aa")
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_match_case(cx))),
                )
                .child(
                    tool_button(
                        "diff-find-prev",
                        tr("Previous Match"),
                        "chevron-up",
                        count > 0,
                    )
                    .when(count > 0, |d| {
                        d.tab_index(0)
                            .focus_visible(crate::theme::focus_ring)
                            .on_click(cx.listener(|this, _, _, cx| this.step_find(-1, cx)))
                    }),
                )
                .child(
                    tool_button(
                        "diff-find-next",
                        tr("Next Match"),
                        "chevron-down",
                        count > 0,
                    )
                    .when(count > 0, |d| {
                        d.tab_index(0)
                            .focus_visible(crate::theme::focus_ring)
                            .on_click(cx.listener(|this, _, _, cx| this.step_find(1, cx)))
                    }),
                )
                .child(
                    tool_button("diff-find-close", tr("Close Search"), "x", true)
                        .tab_index(0)
                        .focus_visible(crate::theme::focus_ring)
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

    fn diff_file(id: &str, original: &str, current: &str) -> DiffFile {
        let unified = diff::build_unified_file(original, current, 3);
        DiffFile {
            id: id.to_owned().into(),
            path: format!("/r/{id}"),
            label: id.into(),
            binary: false,
            too_large: false,
            empty_message: None,
            additions: unified.additions,
            deletions: unified.deletions,
            blocks: Arc::new(unified.blocks),
            can_stage: true,
            can_discard: true,
            can_stage_hunk: true,
        }
    }

    #[test]
    fn mark_line_styles_merges_active_and_inactive_matches_with_syntax_without_overlap() {
        let text = "é alpha beta alpha";
        let syntax = vec![(
            0..text.len(),
            HighlightStyle {
                color: Some(rgb(0xaabbcc).into()),
                ..Default::default()
            },
        )];
        let matches = vec![(3..8, true), (14..19, false)];
        let merged = mark_line_styles(text.len(), syntax, &matches);
        // Verify sorted, non-overlapping, covering full range.
        assert_eq!(merged.first().unwrap().0.start, 0);
        assert_eq!(merged.last().unwrap().0.end, text.len());
        for pair in merged.windows(2) {
            assert_eq!(pair[0].0.end, pair[1].0.start);
        }
        // Syntax color preserved everywhere.
        assert!(merged.iter().all(|(_, s)| s.color.is_some()));
        let active_bg = search_background(true);
        let inactive_bg = search_background(false);
        assert_eq!(
            merged
                .iter()
                .find(|(r, _)| *r == (3..8))
                .unwrap()
                .1
                .background_color,
            Some(active_bg)
        );
        assert_eq!(
            merged
                .iter()
                .find(|(r, _)| *r == (14..19))
                .unwrap()
                .1
                .background_color,
            Some(inactive_bg)
        );
    }

    #[test]
    fn dense_matches_split_syntax_linearly() {
        let ranges: Vec<_> = (0..20000).map(|i| (i..i + 1, i == 41)).collect();
        let merged = mark_line_styles(ranges.len(), vec![], &ranges);
        assert_eq!(merged.len(), ranges.len());
        assert_eq!(merged[41].1.background_color, Some(search_background(true)));
    }

    #[gpui::test]
    fn diff_find_opens_selects_all_cycles_across_files_and_dismisses(cx: &mut TestAppContext) {
        let window = cx.update(|cx| {
            input::bind(cx);
            bind(cx);
            cx.open_window(Default::default(), |_, cx| cx.new(DiffView::new))
                .unwrap()
        });
        window
            .update(cx, |view, w, cx| {
                let mut bin = diff_file("bin.png", "", "");
                bin.binary = true;
                view.set_files(
                    vec![
                        diff_file(
                            "a.rs",
                            "let alpha = 1;\n",
                            "let alpha = 2;\nlet Alpha = 3;\n",
                        ),
                        bin,
                        diff_file("b.rs", "fn beta() {}\n", "fn alpha_beta() {}\n"),
                    ],
                    cx,
                );
                w.focus(&view.focus_handle(cx), cx);
            })
            .unwrap();
        cx.run_until_parked();

        let find_key = if cfg!(target_os = "macos") {
            "cmd-f"
        } else {
            "ctrl-f"
        };
        cx.simulate_keystrokes(window.into(), find_key);
        cx.run_until_parked();
        window
            .update(cx, |view, w, cx| {
                let find = view.find.as_ref().expect("find bar open");
                assert!(find.input.focus_handle(cx).is_focused(w));
            })
            .unwrap();

        cx.simulate_input(window.into(), "alpha");
        cx.simulate_keystrokes(window.into(), "enter");
        cx.run_until_parked();
        cx.executor()
            .advance_clock(Duration::from_millis(FIND_DEBOUNCE_MS + 20));
        cx.run_until_parked();

        window
            .update(cx, |view, _, _| {
                let find = view.find.as_ref().unwrap();
                // a.rs has 3 occurrences (del alpha, add alpha, add Alpha), b.rs has 1 (add alpha_beta)
                assert_eq!(find.matches.len(), 4);
                assert_eq!(find.selected, 0);
                assert_eq!(find.matches[0].file_id, "a.rs");
                assert_eq!(find.matches[3].file_id, "b.rs");
            })
            .unwrap();

        let next_key = if cfg!(target_os = "macos") {
            "cmd-g"
        } else {
            "ctrl-g"
        };
        let prev_key = if cfg!(target_os = "macos") {
            "cmd-shift-g"
        } else {
            "ctrl-shift-g"
        };
        for (key, expected) in [
            ("enter", 1),
            ("f3", 2),
            (next_key, 3),
            ("enter", 0),
            ("shift-enter", 3),
            ("shift-f3", 2),
            (prev_key, 1),
        ] {
            cx.simulate_keystrokes(window.into(), key);
            cx.run_until_parked();
            window
                .update(cx, |view, _, _| {
                    assert_eq!(view.find.as_ref().unwrap().selected, expected, "key {key}");
                })
                .unwrap();
        }

        // Pressing Cmd+F / Ctrl+F again selects all text in the find input so typing replaces it.
        cx.simulate_keystrokes(window.into(), find_key);
        cx.simulate_input(window.into(), "beta");
        cx.run_until_parked();
        window
            .update(cx, |view, w, cx| {
                let find = view.find.as_ref().unwrap();
                let input = find.input.read(cx);
                assert!(input.focus_handle(cx).is_focused(w));
                assert_eq!(input.content, "beta");
            })
            .unwrap();

        // Escape dismisses the find bar and restores focus to DiffView.
        cx.simulate_keystrokes(window.into(), "escape");
        cx.run_until_parked();
        window
            .update(cx, |view, w, cx| {
                assert!(view.find.is_none());
                assert!(view.focus_handle(cx).is_focused(w));
            })
            .unwrap();
    }

    #[gpui::test]
    fn diff_find_expands_collapsed_file_and_scrolls_horizontally(cx: &mut TestAppContext) {
        let padding: String = (0..50).map(|i| format!("filler line {i}\n")).collect();
        let padding_edited = padding.replace("filler line 25\n", "filler line 25 edited\n");
        let wide_old = format!("{}old_tail\n", "x".repeat(200));
        let wide_new = format!("{}needle_far_right\n", "x".repeat(200));
        let window = cx.update(|cx| {
            input::bind(cx);
            bind(cx);
            cx.open_window(
                gpui::WindowOptions {
                    window_bounds: Some(gpui::WindowBounds::Windowed(Bounds::new(
                        gpui::point(px(0.), px(0.)),
                        gpui::size(px(500.), px(300.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| cx.new(DiffView::new),
            )
            .unwrap()
        });
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        window
            .update(visual, |view, w, cx| {
                view.set_files(
                    vec![
                        diff_file("first.rs", &padding, &padding_edited),
                        diff_file("second.rs", &wide_old, &wide_new),
                    ],
                    cx,
                );
                // Collapse second.rs before searching.
                view.toggle(1, cx);
                assert!(!view.open.contains("second.rs"));
                w.focus(&view.focus_handle(cx), cx);
            })
            .unwrap();
        visual.run_until_parked();

        let find_key = if cfg!(target_os = "macos") {
            "cmd-f"
        } else {
            "ctrl-f"
        };
        visual.simulate_keystrokes(find_key);
        visual.simulate_input("needle_far_right");
        visual.run_until_parked();
        visual
            .executor()
            .advance_clock(Duration::from_millis(FIND_DEBOUNCE_MS + 20));
        visual.run_until_parked();

        window
            .update(visual, |view, _, _| {
                let find = view.find.as_ref().unwrap();
                assert_eq!(find.matches.len(), 1);
                assert_eq!(find.matches[0].file_id, "second.rs");
                assert!(view.open.contains("second.rs"));
                assert!(view.scroll_x > 0.);
                assert!(find.job.is_none());
            })
            .unwrap();
    }

    #[gpui::test]
    fn diff_find_match_case_and_refresh_recomputes_safely(cx: &mut TestAppContext) {
        let window = cx.update(|cx| {
            input::bind(cx);
            bind(cx);
            cx.open_window(Default::default(), |_, cx| cx.new(DiffView::new))
                .unwrap()
        });
        window
            .update(cx, |view, w, cx| {
                // Empty file list: open_find is a safe no-op.
                view.open_find(w, cx);
                assert!(view.find.is_none());

                let mut too_large = diff_file("huge.rs", "Needle\n", "needle\n");
                too_large.too_large = true;
                view.set_files(
                    vec![
                        diff_file("a.rs", "alpha\nNeedle\n", "needle\nNeedle\nNeedle\n"),
                        too_large,
                    ],
                    cx,
                );
                view.open_find(w, cx);
            })
            .unwrap();
        cx.simulate_input(window.into(), "Needle");
        cx.run_until_parked();
        cx.executor()
            .advance_clock(Duration::from_millis(FIND_DEBOUNCE_MS + 20));
        cx.run_until_parked();

        window
            .update(cx, |view, _, cx| {
                // Case-insensitive: matches del "Needle", add "needle", add "Needle" (3 total; huge.rs skipped).
                assert_eq!(view.find.as_ref().unwrap().matches.len(), 3);
                view.toggle_match_case(cx);
                assert!(view.find.as_ref().unwrap().matches.is_empty());
            })
            .unwrap();
        cx.run_until_parked();
        cx.executor()
            .advance_clock(Duration::from_millis(FIND_DEBOUNCE_MS + 20));
        cx.run_until_parked();
        window
            .update(cx, |view, _, cx| {
                // Case-sensitive: matches only del "Needle" and add "Needle" (2 total).
                assert_eq!(view.find.as_ref().unwrap().matches.len(), 2);
                view.step_find(1, cx);
                assert_eq!(view.find.as_ref().unwrap().selected, 1);

                // Refresh diff with fewer matches: selected clamps safely.
                view.set_files(vec![diff_file("a.rs", "other\n", "Needle\n")], cx);
                assert!(view.find.as_ref().unwrap().matches.is_empty());
            })
            .unwrap();
        cx.run_until_parked();
        cx.executor()
            .advance_clock(Duration::from_millis(FIND_DEBOUNCE_MS + 20));
        cx.run_until_parked();
        window
            .update(cx, |view, _, cx| {
                assert_eq!(view.find.as_ref().unwrap().matches.len(), 1);
                assert_eq!(view.find.as_ref().unwrap().selected, 0);

                // Unload clears matches safely.
                view.unload(cx);
                assert!(view.find.as_ref().unwrap().matches.is_empty());
                assert_eq!(view.find.as_ref().unwrap().selected, 0);
            })
            .unwrap();
    }
}
