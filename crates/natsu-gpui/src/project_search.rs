//! ProjectSearch.tsx: content search inside the Explorer, scoped to its checkout.
use crate::{
    file_icons::file_type_icon,
    input::{self, Input},
    right_panel::{RED_400, spinner, stroke, tabular},
    theme::*,
};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, HighlightStyle,
    ListAlignment, ListState, Role, SharedString, StyledText, Subscription, Task, Window, div,
    list, prelude::*, px, rgb,
};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::search::project::{self, SearchMatch, SearchOptions};
use std::{
    collections::HashMap,
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

fn accent(alpha: f32) -> gpui::Hsla {
    let mut color = accent_color();
    color.a = alpha;
    color
}

pub(crate) enum SearchEvent {
    Open {
        cwd: String,
        matched: SearchMatch,
        pin: bool,
    },
    Close,
}

enum SearchRow {
    GroupHeader {
        name: SharedString,
        relative: SharedString,
        count_label: SharedString,
    },
    Match {
        source: SearchMatch,
        preview_trimmed: SharedString,
        highlight: Option<Range<usize>>,
        line_label: SharedString,
        aria_label: SharedString,
        is_last_in_group: bool,
    },
}

struct MatchGroup {
    relative: String,
    name: String,
    matches: Vec<(SearchMatch, Option<Range<usize>>)>,
}

fn build_rows(
    matches: Vec<SearchMatch>,
    ranges: Vec<Option<Range<usize>>>,
) -> (Vec<SearchRow>, usize, usize) {
    let mut groups: Vec<MatchGroup> = Vec::new();
    let mut by_path = HashMap::new();
    let count = matches.len();
    for (source, highlight) in matches
        .into_iter()
        .zip(ranges.into_iter().chain(std::iter::repeat(None)))
    {
        let index = *by_path.entry(source.path.clone()).or_insert_with(|| {
            let index = groups.len();
            groups.push(MatchGroup {
                name: source
                    .relative
                    .rsplit('/')
                    .next()
                    .unwrap_or(&source.relative)
                    .to_owned(),
                relative: source.relative.clone(),
                matches: Vec::new(),
            });
            index
        });
        groups[index].matches.push((source, highlight));
    }
    let file_count = groups.len();
    let mut rows = Vec::with_capacity(file_count + count);
    for group in groups {
        let match_count = group.matches.len();
        let relative: SharedString = group.relative.into();
        rows.push(SearchRow::GroupHeader {
            name: group.name.into(),
            relative: relative.clone(),
            count_label: match_count.to_string().into(),
        });
        for (index, (source, highlight)) in group.matches.into_iter().enumerate() {
            let preview_trimmed: SharedString = source.preview.trim_end().to_owned().into();
            let line_label: SharedString = source.line.to_string().into();
            let aria_label: SharedString =
                format!("{}:{} {}", relative, source.line, source.preview).into();
            rows.push(SearchRow::Match {
                source,
                preview_trimmed,
                highlight,
                line_label,
                aria_label,
                is_last_in_group: index + 1 == match_count,
            });
        }
    }
    (rows, file_count, count)
}

fn first_match_index(rows: &[SearchRow]) -> Option<usize> {
    rows.iter()
        .position(|row| matches!(row, SearchRow::Match { .. }))
}

pub(crate) struct ProjectSearch {
    cwd: String,
    active: bool,
    query: Entity<Input>,
    include: Entity<Input>,
    exclude: Entity<Input>,
    case_sensitive: bool,
    whole_word: bool,
    regex: bool,
    loading: bool,
    error: Option<String>,
    rows: Vec<SearchRow>,
    file_count: usize,
    count: usize,
    truncated: bool,
    cancel: Arc<AtomicBool>,
    debounce: Option<Task<()>>,
    list: ListState,
    _subscriptions: Vec<Subscription>,
    #[cfg(test)]
    rendered_rows: std::cell::RefCell<Vec<usize>>,
}

impl EventEmitter<SearchEvent> for ProjectSearch {}

impl Focusable for ProjectSearch {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.query.focus_handle(cx)
    }
}

impl Drop for ProjectSearch {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

impl ProjectSearch {
    pub(crate) fn new(cwd: String, active: bool, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| {
            let mut input = Input::field(tr("Search"), tr("Search"), content(0.35), cx);
            input.set_font_size(12.);
            input
        });
        let include = cx.new(|cx| {
            let mut input = Input::field(
                tr("files to include"),
                tr("files to include"),
                content(0.35),
                cx,
            );
            input.set_font_size(11.);
            input
        });
        let exclude = cx.new(|cx| {
            let mut input = Input::field(
                tr("files to exclude"),
                tr("files to exclude"),
                content(0.35),
                cx,
            );
            input.set_font_size(11.);
            input
        });
        let subscriptions = [&query, &include, &exclude]
            .into_iter()
            .map(|input| cx.subscribe(input, |this, _, _: &input::Changed, cx| this.refresh(cx)))
            .collect();
        Self {
            cwd,
            active,
            query,
            include,
            exclude,
            case_sensitive: false,
            whole_word: false,
            regex: false,
            loading: false,
            error: None,
            rows: Vec::new(),
            file_count: 0,
            count: 0,
            truncated: false,
            cancel: Arc::new(AtomicBool::new(false)),
            debounce: None,
            list: ListState::new(0, ListAlignment::Top, px(240.)),
            _subscriptions: subscriptions,
            #[cfg(test)]
            rendered_rows: std::cell::RefCell::new(Vec::new()),
        }
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        self.query.update(cx, |input, cx| {
            let length = input.content.len();
            input.select_range(0..length, cx);
        });
        window.focus(&self.query.focus_handle(cx), cx);
    }

    pub(crate) fn is_composing(&self, cx: &App) -> bool {
        [&self.query, &self.include, &self.exclude]
            .into_iter()
            .any(|input| input.read(cx).is_composing())
    }

    pub(crate) fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active != active {
            self.active = active;
            self.refresh(cx);
        }
    }

    pub(crate) fn set_root(&mut self, cwd: String, cx: &mut Context<Self>) {
        if self.cwd != cwd {
            self.cwd = cwd;
            self.rows.clear();
            self.file_count = 0;
            self.count = 0;
            self.list.reset(0);
            self.refresh(cx);
        }
    }

    fn options(&self, cx: &App) -> SearchOptions {
        let filter = |input: &Entity<Input>| {
            let text = input.read(cx).content.trim();
            (!text.is_empty()).then(|| text.to_owned())
        };
        SearchOptions {
            cwd: self.cwd.clone(),
            query: self.query.read(cx).content.trim().to_owned(),
            case_sensitive: self.case_sensitive,
            whole_word: self.whole_word,
            regex: self.regex,
            include: filter(&self.include),
            exclude: filter(&self.exclude),
            search_id: String::new(),
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.cancel.store(true, Ordering::Release);
        self.cancel = Arc::new(AtomicBool::new(false));
        self.debounce = None;
        self.loading = false;
        self.error = None;
        self.truncated = false;
        let options = self.options(cx);
        if options.query.is_empty() || self.cwd.is_empty() || self.cwd == "~" {
            self.rows.clear();
            self.file_count = 0;
            self.count = 0;
            self.list.reset(0);
            cx.notify();
            return;
        }
        if self.active {
            let check = self.cancel.clone();
            self.debounce = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                if !check.load(Ordering::Acquire) {
                    let _ = this.update(cx, |this, cx| this.start(options, cx));
                }
            }));
        }
        cx.notify();
    }

    fn start(&mut self, options: SearchOptions, cx: &mut Context<Self>) {
        self.loading = true;
        let flag = self.cancel.clone();
        let check = flag.clone();
        let work = cx.background_executor().spawn(async move {
            let result =
                project::search_project(std::path::Path::new(&options.cwd), &options, &flag)?;
            let ranges = project::preview_ranges(&result.matches, &options);
            let (rows, file_count, count) = build_rows(result.matches, ranges);
            Ok::<_, String>((rows, file_count, count, result.truncated))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            if check.load(Ordering::Acquire) {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok((rows, file_count, count, truncated)) => {
                        this.rows = rows;
                        this.file_count = file_count;
                        this.count = count;
                        this.truncated = truncated;
                    }
                    Err(error) => {
                        this.rows.clear();
                        this.file_count = 0;
                        this.count = 0;
                        this.error = Some(error);
                    }
                }
                this.list.reset(this.rows.len());
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn pick(&self, row_index: usize, pin: bool, cx: &mut Context<Self>) {
        if let Some(SearchRow::Match { source, .. }) = self.rows.get(row_index) {
            cx.emit(SearchEvent::Open {
                cwd: self.cwd.clone(),
                matched: source.clone(),
                pin,
            });
        }
    }

    fn pick_first(&self, pin: bool, cx: &mut Context<Self>) {
        if let Some(row_index) = first_match_index(&self.rows) {
            self.pick(row_index, pin, cx);
        }
    }

    fn render_row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        #[cfg(test)]
        self.rendered_rows.borrow_mut().push(ix);

        match self.rows.get(ix) {
            Some(SearchRow::GroupHeader {
                name,
                relative,
                count_label,
            }) => div()
                .w_full()
                .min_w_0()
                .flex_shrink_0()
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.))
                        .px_2()
                        .py(px(6.))
                        .child(file_type_icon(name.as_ref(), false, false, 16.))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_size(px(12.))
                                .child(name.clone()),
                        )
                        .child(
                            div()
                                .rounded_full()
                                .bg(accent(0.2))
                                .px(px(6.))
                                .py(px(2.))
                                .text_size(px(10.))
                                .font_features(tabular())
                                .text_color(accent_color())
                                .child(count_label.clone()),
                        ),
                )
                .child(
                    div()
                        .truncate()
                        .px_2()
                        .pb_1()
                        .text_size(px(10.))
                        .text_color(content(0.4))
                        .child(relative.clone()),
                )
                .into_any_element(),
            Some(SearchRow::Match {
                preview_trimmed,
                highlight,
                line_label,
                aria_label,
                is_last_in_group,
                ..
            }) => {
                let text = StyledText::new(preview_trimmed.clone()).with_highlights(
                    highlight.clone().map(|range| {
                        (
                            range,
                            HighlightStyle {
                                background_color: Some(accent(0.35)),
                                color: Some(content(1.)),
                                ..Default::default()
                            },
                        )
                    }),
                );
                div()
                    .id(("project-search-match", ix))
                    .role(Role::Button)
                    .aria_label(aria_label.clone())
                    .w_full()
                    .min_w_0()
                    .when(*is_last_in_group, |d| d.border_b_1().border_color(stroke()))
                    .flex()
                    .items_start()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .hover(|s| s.bg(content(0.05)))
                    .child(
                        div()
                            .w(px(28.))
                            .flex_shrink_0()
                            .pt(px(1.))
                            .text_align(gpui::TextAlign::Right)
                            .font_family("monospace")
                            .font_features(tabular())
                            .text_size(px(11.))
                            .text_color(content(0.35))
                            .child(line_label.clone()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .font_family("monospace")
                            .text_size(px(11.))
                            .line_height(px(20.))
                            .text_color(content(0.8))
                            .child(text),
                    )
                    .tab_index(0)
                    .focus_visible(crate::theme::focus_ring)
                    .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                        this.pick(ix, event.click_count() >= 2, cx);
                    }))
                    .into_any_element()
            }
            None => div().into_any_element(),
        }
    }

    fn toggle(
        id: &'static str,
        label: &'static str,
        path: &'static str,
        active: bool,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label)
            .aria_selected(active)
            .size(px(24.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(2.))
            .text_color(content(if active { 1. } else { 0.4 }))
            .when(active, |d| d.bg(content(0.1)))
            .hover(|s| s.bg(content(0.1)).text_color(content(0.7)))
            .child(icon(path, 14.))
    }

    fn filter(input: Entity<Input>) -> AnyElement {
        div()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .flex()
            .rounded(px(6.))
            .border_1()
            .border_color(content(0.1))
            .bg(content(0.05))
            .px_2()
            .py(px(6.))
            .child(div().min_w_0().flex_1().child(input))
            .into_any_element()
    }
}

impl Render for ProjectSearch {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.cwd.is_empty() || self.cwd == "~" {
            return div()
                .px_3()
                .py_2()
                .text_size(px(12.))
                .text_color(content(0.5))
                .child(tr("No project folder"))
                .into_any_element();
        }
        let status = if self.loading {
            tr("Searching…").to_owned()
        } else if let Some(error) = &self.error {
            error.clone()
        } else if self.query.read(cx).content.trim().is_empty() {
            tr("Type to search across the project").to_owned()
        } else if self.count == 0 {
            tr("No results").to_owned()
        } else {
            tr_fmt(
                "{count} {results} in {files} {file_word}{limited}",
                &[
                    ("count", &self.count),
                    (
                        "results",
                        &tr(if self.count == 1 { "result" } else { "results" }),
                    ),
                    ("files", &self.file_count),
                    (
                        "file_word",
                        &tr(if self.file_count == 1 {
                            "file"
                        } else {
                            "files"
                        }),
                    ),
                    (
                        "limited",
                        &if self.truncated { tr(" (limited)") } else { "" },
                    ),
                ],
            )
        };
        let entity = cx.entity().clone();
        div()
            .id("explorer-project-search")
            .debug_selector(|| "explorer-project-search".into())
            .role(Role::TabPanel)
            .aria_label(tr("Search in files"))
            .size_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .text_color(content(1.))
            .capture_action(cx.listener(|this, _: &input::Submit, window, cx| {
                if !this.query.read(cx).is_composing()
                    && this.query.focus_handle(cx).is_focused(window)
                {
                    this.pick_first(false, cx);
                    cx.stop_propagation();
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &crate::shell::DismissMenu, _, cx| {
                if !this.is_composing(cx) {
                    cx.emit(SearchEvent::Close);
                }
                cx.stop_propagation();
            }))
            .child(
                div()
                    .flex_shrink_0()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px(px(6.))
                    .py_1()
                    .border_b_1()
                    .border_color(stroke())
                    .child(
                        div()
                            .id("project-search-back")
                            .role(Role::Button)
                            .aria_label(tr("Back to files"))
                            .size(px(28.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .text_color(content(0.5))
                            .hover(|s| s.bg(content(0.1)).text_color(content(1.)))
                            .child(icon("chevron-left", 16.))
                            .tab_index(0)
                            .focus_visible(crate::theme::focus_ring)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(SearchEvent::Close))),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(content(0.55))
                            .child(tr("Search in files")),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_2()
                    .border_b_1()
                    .border_color(stroke())
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_1()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(content(0.1))
                            .bg(content(0.05))
                            .pl_2()
                            .pr_1()
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .py(px(6.))
                                    .child(self.query.clone()),
                            )
                            .child(
                                Self::toggle(
                                    "project-search-case",
                                    tr("Match case"),
                                    "case-sensitive",
                                    self.case_sensitive,
                                )
                                .tab_index(0)
                                .focus_visible(crate::theme::focus_ring)
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.case_sensitive = !this.case_sensitive;
                                        this.refresh(cx);
                                    },
                                )),
                            )
                            .child(
                                Self::toggle(
                                    "project-search-word",
                                    tr("Match whole word"),
                                    "whole-word",
                                    self.whole_word,
                                )
                                .tab_index(0)
                                .focus_visible(crate::theme::focus_ring)
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.whole_word = !this.whole_word;
                                        this.refresh(cx);
                                    },
                                )),
                            )
                            .child(
                                Self::toggle(
                                    "project-search-regex",
                                    tr("Use regular expression"),
                                    "regex",
                                    self.regex,
                                )
                                .tab_index(0)
                                .focus_visible(crate::theme::focus_ring)
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.regex = !this.regex;
                                        this.refresh(cx);
                                    },
                                )),
                            ),
                    )
                    .child(Self::filter(self.include.clone()))
                    .child(Self::filter(self.exclude.clone())),
            )
            .child({
                let is_error = !self.loading && self.error.is_some();
                live_region(
                    if is_error {
                        "project-search-status-error"
                    } else {
                        "project-search-status"
                    },
                    is_error,
                )
                .aria_label(status.clone())
                .min_h(px(32.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py(px(6.))
                .text_size(px(11.))
                .text_color(if self.error.is_some() {
                    rgb(RED_400).into()
                } else {
                    content(0.45)
                })
                .when(self.loading, |d| {
                    d.child(spinner("project-search-spinner", "loader", 12.))
                })
                .child(div().min_w_0().flex_1().child(status))
            })
            .child(
                div()
                    .id("project-search-results")
                    .min_h_0()
                    .min_w_0()
                    .flex_1()
                    .child(
                        list(self.list.clone(), move |ix, _, cx| {
                            entity.update(cx, |this, cx| this.render_row(ix, cx))
                        })
                        .size_full(),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, size};
    use std::cell::RefCell;
    use std::rc::Rc;

    fn sample_match(file_idx: usize, line: u32, preview: &str) -> SearchMatch {
        let relative = format!("src/dir_{}/file_{}.rs", file_idx % 5, file_idx);
        SearchMatch {
            path: format!("/repo/{relative}"),
            relative,
            line,
            column: 1,
            preview: preview.to_owned(),
        }
    }

    #[test]
    fn build_rows_handles_empty_results() {
        let (rows, file_count, count) = build_rows(Vec::new(), Vec::new());
        assert!(rows.is_empty());
        assert_eq!(file_count, 0);
        assert_eq!(count, 0);
        assert_eq!(first_match_index(&rows), None);
    }

    #[test]
    fn build_rows_single_file_single_match_precomputes_labels() {
        let m = SearchMatch {
            path: "/repo/src/lib.rs".into(),
            relative: "src/lib.rs".into(),
            line: 42,
            column: 5,
            preview: "    fn needle() {}   ".into(),
        };
        let (rows, file_count, count) = build_rows(vec![m], vec![Some(7..13)]);
        assert_eq!(file_count, 1);
        assert_eq!(count, 1);
        assert_eq!(rows.len(), 2);
        assert_eq!(first_match_index(&rows), Some(1));

        match &rows[0] {
            SearchRow::GroupHeader {
                name,
                relative,
                count_label,
            } => {
                assert_eq!(name.as_ref(), "lib.rs");
                assert_eq!(relative.as_ref(), "src/lib.rs");
                assert_eq!(count_label.as_ref(), "1");
            }
            _ => panic!("expected group header at index 0"),
        }

        match &rows[1] {
            SearchRow::Match {
                source,
                preview_trimmed,
                highlight,
                line_label,
                aria_label,
                is_last_in_group,
            } => {
                assert_eq!(source.line, 42);
                assert_eq!(preview_trimmed.as_ref(), "    fn needle() {}");
                assert_eq!(*highlight, Some(7..13));
                assert_eq!(line_label.as_ref(), "42");
                assert_eq!(aria_label.as_ref(), "src/lib.rs:42     fn needle() {}   ");
                assert!(*is_last_in_group);
            }
            _ => panic!("expected match row at index 1"),
        }
    }

    #[test]
    fn build_rows_multiple_files_and_max_matches_500() {
        let mut matches = Vec::with_capacity(500);
        let mut ranges = Vec::with_capacity(500);
        // 50 files x 10 matches each = 500 matches, interleaved to verify grouping by path.
        for line in 1..=10u32 {
            for file in 0..50usize {
                matches.push(sample_match(file, line * 3, "let needle = 1;  "));
                ranges.push(Some(4..10));
            }
        }
        let (rows, file_count, count) = build_rows(matches, ranges);
        assert_eq!(file_count, 50);
        assert_eq!(count, 500);
        assert_eq!(rows.len(), 550);
        assert_eq!(first_match_index(&rows), Some(1));

        for file in 0..50usize {
            let header_ix = file * 11;
            match &rows[header_ix] {
                SearchRow::GroupHeader {
                    name,
                    relative,
                    count_label,
                } => {
                    assert_eq!(name.as_ref(), format!("file_{file}.rs"));
                    assert_eq!(
                        relative.as_ref(),
                        format!("src/dir_{}/file_{file}.rs", file % 5)
                    );
                    assert_eq!(count_label.as_ref(), "10");
                }
                _ => panic!("expected group header at {header_ix}"),
            }
            for offset in 0..10usize {
                let match_ix = header_ix + 1 + offset;
                match &rows[match_ix] {
                    SearchRow::Match {
                        preview_trimmed,
                        line_label,
                        aria_label,
                        is_last_in_group,
                        ..
                    } => {
                        let expected_line = (offset as u32 + 1) * 3;
                        assert_eq!(preview_trimmed.as_ref(), "let needle = 1;");
                        assert_eq!(line_label.as_ref(), expected_line.to_string());
                        assert_eq!(
                            aria_label.as_ref(),
                            format!(
                                "src/dir_{}/file_{file}.rs:{expected_line} let needle = 1;  ",
                                file % 5
                            )
                        );
                        assert_eq!(*is_last_in_group, offset == 9);
                    }
                    _ => panic!("expected match row at {match_ix}"),
                }
            }
        }
    }

    #[gpui::test]
    fn virtualized_list_only_renders_viewport_and_overdraw_rows_for_500_matches(
        cx: &mut TestAppContext,
    ) {
        let mut matches = Vec::with_capacity(500);
        let mut ranges = Vec::with_capacity(500);
        for file in 0..50usize {
            for line in 1..=10u32 {
                matches.push(sample_match(file, line, "let needle = 1;"));
                ranges.push(Some(4..10));
            }
        }
        let (rows, file_count, count) = build_rows(matches, ranges);
        let total_rows = rows.len();
        assert_eq!(total_rows, 550);

        let opened: Rc<RefCell<Vec<(String, u32, bool)>>> = Rc::new(RefCell::new(Vec::new()));
        let opened_sink = opened.clone();

        let window = cx.open_window(size(px(360.), px(420.)), |_, cx| {
            let mut search = ProjectSearch::new("/repo".into(), true, cx);
            search.rows = rows;
            search.file_count = file_count;
            search.count = count;
            search.list.reset(search.rows.len());
            search
        });
        let view = window.entity(cx).unwrap();
        cx.update(|cx| {
            cx.subscribe(&view, move |_, event: &SearchEvent, _| {
                if let SearchEvent::Open { matched, pin, .. } = event {
                    opened_sink
                        .borrow_mut()
                        .push((matched.relative.clone(), matched.line, *pin));
                }
            })
            .detach();
        });
        cx.refresh().unwrap();
        cx.run_until_parked();

        window
            .update(cx, |search, _, cx| {
                let rendered = search.rendered_rows.borrow();
                assert!(
                    !rendered.is_empty(),
                    "expected visible search rows to render"
                );
                let max_rendered = rendered.iter().copied().max().unwrap_or(0);
                assert!(
                    rendered.len() < total_rows / 4,
                    "expected virtualized list to render only viewport + overdraw rows, rendered {} of {total_rows}",
                    rendered.len()
                );
                assert!(
                    max_rendered < total_rows / 4,
                    "expected max rendered row index ({max_rendered}) to stay near top viewport of {total_rows} rows"
                );

                // pick_first skips index 0 (GroupHeader) and opens row 1 (first Match).
                search.pick_first(false, cx);
                // pick on GroupHeader (index 0) is a safe no-op.
                search.pick(0, true, cx);
                // pick on a Match with pin=true opens pinned.
                search.pick(2, true, cx);
            })
            .unwrap();
        cx.run_until_parked();

        assert_eq!(
            opened.borrow().as_slice(),
            &[
                ("src/dir_0/file_0.rs".to_owned(), 1, false),
                ("src/dir_0/file_0.rs".to_owned(), 2, true),
            ]
        );

        // set_root clears rows and resets ListState item count to 0.
        window
            .update(cx, |search, _, cx| {
                search.set_root("/other-repo".into(), cx);
                assert!(search.rows.is_empty());
                assert_eq!(search.file_count, 0);
                assert_eq!(search.count, 0);
                assert_eq!(search.list.item_count(), 0);
                // pick_first on empty results is a safe no-op.
                search.pick_first(false, cx);
            })
            .unwrap();
        cx.run_until_parked();
        assert_eq!(opened.borrow().len(), 2);
    }
}
