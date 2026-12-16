//! SidebarWorktreeSwitcher.tsx's Working copies flyout. The composer keeps its
//! own branch picker; this panel selects the project's workspace scope.
use crate::{
    input, popover,
    runtime::{Database, locked},
    theme::*,
};
use gpui::{
    Context, Entity, EventEmitter, FocusHandle, Focusable, Role, ScrollHandle, Subscription,
    Window, div, prelude::*, px,
};
use natsu_core::{
    files::path_key,
    git::{self, Snapshot},
    i18n::{tr, tr_fmt},
};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct WorktreeFocus {
    pub path: String,
    pub branch: Option<String>,
}
#[derive(Clone)]
pub(crate) struct TabSession {
    pub id: i64,
    pub tab: i64,
    pub cwd: String,
    pub workspace: Option<String>,
    pub busy: bool,
}
pub(crate) struct PreviewSession {
    pub title: String,
    pub provider: String,
    pub path: String,
    pub project: String,
    pub branch: Option<String>,
    pub model: Option<String>,
    pub archived: bool,
    pub removed: bool,
    pub current: bool,
    pub busy: bool,
    pub waiting: bool,
}

impl PreviewSession {
    fn checkout(&self, state: &Snapshot) -> Option<usize> {
        if self.removed {
            return None;
        }
        state
            .worktrees
            .iter()
            .enumerate()
            .filter(|(_, tree)| natsu_core::files::is_equal_or_inside(&self.path, &tree.path))
            .max_by_key(|(_, tree)| tree.path.len())
            .filter(|(_, tree)| !tree.missing)
            .map(|(index, _)| index)
    }

    fn matches(&self, query: &str) -> bool {
        query.is_empty()
            || [
                self.title.as_str(),
                &self.path,
                &self.provider,
                self.branch.as_deref().unwrap_or_default(),
                self.model.as_deref().unwrap_or_default(),
            ]
            .iter()
            .any(|field| field.to_lowercase().contains(query))
    }
}

pub(crate) enum Event {
    Preview,
    Selected(Option<WorktreeFocus>),
    Metadata(Vec<(i64, Option<String>)>),
    Dismissed,
}
#[derive(Clone)]
struct Row {
    path: String,
    branch: Option<String>,
    /// The "All checkouts" entry: no workspace filter, the whole project.
    all: bool,
    label: String,
    detail: String,
}
fn rows(cwd: &str, state: Option<&Snapshot>, query: &str) -> Vec<Row> {
    let main = state.and_then(|s| s.worktrees.iter().find(|t| t.main));
    let mut rows = vec![
        Row {
            path: cwd.to_owned(),
            branch: None,
            all: true,
            label: tr("All checkouts").into(),
            detail: tr("Every checkout · all sessions").into(),
        },
        Row {
            path: cwd.to_owned(),
            branch: main.and_then(|t| t.branch.clone()),
            all: false,
            label: main
                .and_then(|t| t.branch.clone())
                .unwrap_or_else(|| tr("Project folder").into()),
            detail: tr("Project folder").into(),
        },
    ];
    rows.extend(
        state
            .into_iter()
            .flat_map(|s| &s.worktrees)
            .filter(|t| !t.main && !t.missing)
            .map(|t| Row {
                path: t.path.clone(),
                branch: t.branch.clone(),
                all: false,
                label: t.branch.clone().unwrap_or_else(|| {
                    tr_fmt(
                        "Detached {head}",
                        &[("head", &t.head.chars().take(7).collect::<String>())],
                    )
                }),
                detail: pretty_path(&t.path),
            }),
    );
    let needle = query.trim().to_lowercase();
    rows.retain(|r| {
        format!("{}\n{}\n{}", r.label, r.detail, r.path)
            .to_lowercase()
            .contains(&needle)
    });
    rows
}
/// "{count} open tab(s)", with ", working" while a turn runs in them.
fn open_tabs_label(count: usize, busy: bool) -> String {
    match (count == 1, busy) {
        (true, false) => tr_fmt("{count} open tab", &[("count", &count)]),
        (false, false) => tr_fmt("{count} open tabs", &[("count", &count)]),
        (true, true) => tr_fmt("{count} open tab, working", &[("count", &count)]),
        (false, true) => tr_fmt("{count} open tabs, working", &[("count", &count)]),
    }
}
fn pretty_path(path: &str) -> String {
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from)
        && let Ok(rest) = Path::new(path).strip_prefix(home)
    {
        return format!("~/{}", rest.display());
    }
    path.into()
}
#[derive(Default)]
struct Tabs {
    tabs: HashSet<i64>,
    busy: bool,
}
fn tab_stats(
    sessions: &[TabSession],
    paths: Option<&HashMap<i64, Option<String>>>,
    project: &str,
) -> HashMap<String, Tabs> {
    let mut tabs: HashMap<String, Tabs> = HashMap::new();
    for session in sessions {
        let path = session.workspace.as_deref().unwrap_or_else(|| {
            match paths.and_then(|paths| paths.get(&session.id)) {
                // An explicit cleared membership returns to the project folder.
                Some(path) => path.as_deref().unwrap_or(project),
                None => &session.cwd,
            }
        });
        let stats = tabs.entry(path_key(path)).or_default();
        stats.tabs.insert(session.tab);
        stats.busy |= session.busy;
    }
    tabs
}
pub(crate) struct WorktreeSwitcher {
    cwd: String,
    focused: Option<WorktreeFocus>,
    state: Option<Snapshot>,
    search: Entity<input::Input>,
    active: usize,
    scroll: ScrollHandle,
    creating: bool,
    load_error: Option<String>,
    error: Option<String>,
    tabs: HashMap<String, Tabs>,
    preview: Option<Vec<PreviewSession>>,
    show_archived: bool,
    preview_limit: usize,
    _changed: Subscription,
}
impl EventEmitter<Event> for WorktreeSwitcher {}
impl WorktreeSwitcher {
    pub(crate) fn new(
        cwd: String,
        focused: Option<WorktreeFocus>,
        sessions: Vec<TabSession>,
        ids: Vec<i64>,
        store: Database,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| {
            let mut input = input::Input::field(
                tr("Search working copies"),
                tr("Search or create a worktree..."),
                content(0.35),
                cx,
            );
            input.set_font_size(13.);
            input
        });
        let changed = cx.subscribe(&search, |this, _, _: &input::Changed, cx| {
            this.active = 0;
            this.preview_limit = 40;
            this.scroll.scroll_to_item(0);
            this.error = None;
            cx.notify();
        });
        let state = crate::git_cache::get(&cwd);
        let tabs = tab_stats(&sessions, None, &cwd);
        let folder = cwd.clone();
        let work = cx
            .background_executor()
            .spawn(async move { crate::git_cache::load(Path::new(&folder)) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(state) => {
                        this.state = Some(state);
                        this.load_error = None;
                    }
                    Err(error) => this.load_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        // Session membership is metadata, not a reason to load every agent's
        // settings (which restores full desktop transcripts and turn receipts).
        // It must also never hold up the independent Git list.
        if !ids.is_empty() {
            let work = cx.background_executor().spawn(async move {
                let paths = locked(&store)?.session_worktrees()?;
                Ok::<_, String>(
                    ids.into_iter()
                        .map(|id| (id, paths.get(&id).cloned().flatten()))
                        .collect::<Vec<_>>(),
                )
            });
            cx.spawn(async move |this, cx| {
                let result = work.await;
                let _ = this.update(cx, |this, cx| {
                    match result {
                        Ok(paths) => {
                            let workspaces: HashMap<_, _> = paths.iter().cloned().collect();
                            this.tabs = tab_stats(&sessions, Some(&workspaces), &this.cwd);
                            cx.emit(Event::Metadata(paths));
                        }
                        Err(error) => this.error = Some(error),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        Self {
            cwd,
            focused,
            state,
            search,
            active: 0,
            scroll: ScrollHandle::new(),
            creating: false,
            load_error: None,
            error: None,
            tabs,
            preview: None,
            show_archived: false,
            preview_limit: 40,
            _changed: changed,
        }
    }
    pub(crate) fn focus(&self, cx: &gpui::App) -> FocusHandle {
        self.search.focus_handle(cx)
    }
    fn query(&self, cx: &gpui::App) -> String {
        self.search.read(cx).content.trim().to_owned()
    }
    fn can_create(&self, cx: &gpui::App) -> bool {
        self.preview.is_none()
            && self.state.is_some()
            && self.load_error.is_none()
            && !self.query(cx).is_empty()
            && rows(&self.cwd, self.state.as_ref(), &self.query(cx)).is_empty()
    }
    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.creating || self.preview.is_some() {
            return;
        }
        let count = rows(&self.cwd, self.state.as_ref(), &self.query(cx)).len();
        self.active = self
            .active
            .saturating_add_signed(delta)
            .min(count.saturating_sub(1));
        self.scroll.scroll_to_item(self.active);
        cx.notify();
    }
    fn pick(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.creating || self.preview.is_some() {
            return;
        }
        if let Some(row) = rows(&self.cwd, self.state.as_ref(), &self.query(cx)).get(index) {
            cx.emit(Event::Selected((!row.all).then(|| WorktreeFocus {
                path: row.path.clone(),
                branch: row.branch.clone(),
            })));
        } else if self.can_create(cx) {
            self.create(cx);
        }
    }
    fn create(&mut self, cx: &mut Context<Self>) {
        if !self.can_create(cx) || self.creating {
            return;
        }
        let branch = self.query(cx);
        let cwd = self.focused.as_ref().map_or(&self.cwd, |f| &f.path).clone();
        self.creating = true;
        self.error = None;
        let work = cx
            .background_executor()
            .spawn(async move { git::create_named_worktree(Path::new(&cwd), &branch) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.creating = false;
                match result {
                    Ok(tree) => cx.emit(Event::Selected(Some(WorktreeFocus {
                        path: tree.path,
                        branch: tree.branch,
                    }))),
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
impl WorktreeSwitcher {
    pub(crate) fn show_preview(&mut self, sessions: Vec<PreviewSession>, cx: &mut Context<Self>) {
        self.preview = Some(sessions);
        self.scroll.scroll_to_item(0);
        cx.notify();
    }

    fn preview_groups(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let (Some(sessions), Some(state)) = (&self.preview, &self.state) else {
            return Vec::new();
        };
        let query = self.query(cx).to_lowercase();
        let trees = &state.worktrees;
        let mut groups = vec![Vec::new(); trees.len() + 1];
        for session in sessions {
            if let Some(ix) = session.checkout(state) {
                groups[ix].push(session);
            } else if trees
                .iter()
                .any(|tree| natsu_core::files::is_equal_or_inside(&session.project, &tree.path))
            {
                groups[trees.len()].push(session);
            }
        }
        let mut result = Vec::new();
        let mut left = self.preview_limit;
        let mut more = false;
        for (ix, group) in groups.into_iter().enumerate() {
            let (label, path) = if let Some(tree) = trees.get(ix) {
                if tree.missing {
                    continue;
                }
                (
                    tree.branch.clone().unwrap_or_else(|| {
                        tr_fmt(
                            "Detached {head}",
                            &[("head", &tree.head.chars().take(7).collect::<String>())],
                        )
                    }),
                    tree.path.clone(),
                )
            } else {
                if group.is_empty() {
                    continue;
                }
                (tr("Unavailable working copies").to_owned(), String::new())
            };
            let tree_matches = query.is_empty()
                || label.to_lowercase().contains(&query)
                || path.to_lowercase().contains(&query);
            if !tree_matches && !group.iter().any(|s| s.matches(&query)) {
                continue;
            }
            let archived = group.iter().filter(|s| s.archived).count();
            let counts = tr_fmt(
                "{active} active · {archived} archived",
                &[
                    ("active", &(group.len() - archived)),
                    ("archived", &archived),
                ],
            );
            let mut card = div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .p_2()
                .gap_1()
                .border_b_1()
                .border_color(content(0.08))
                .text_size(px(12.))
                .child(div().text_color(accent_color()).child(label))
                .when(!path.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(10.))
                            .text_color(content(0.6))
                            .child(path),
                    )
                })
                .child(div().text_color(content(0.6)).child(counts));
            for session in group {
                if (session.archived && !self.show_archived && query.is_empty())
                    || (!tree_matches && !session.matches(&query))
                {
                    continue;
                }
                if left == 0 {
                    more = true;
                    break;
                }
                left -= 1;
                let mut tags = vec![session.provider.clone()];
                if let Some(model) = &session.model {
                    tags.push(model.clone());
                }
                if let Some(branch) = &session.branch {
                    tags.push(tr_fmt("Recorded branch: {branch}", &[("branch", branch)]));
                }
                if session.archived {
                    tags.push(tr("Archived").to_owned());
                }
                if session.waiting {
                    tags.push(tr("Waiting for approval").to_owned());
                } else if session.busy {
                    tags.push(tr("Working").to_owned());
                }
                if ix == trees.len() {
                    tags.push(session.path.clone());
                }
                card = card.child(
                    div()
                        .pl_2()
                        .border_l_1()
                        .border_color(if session.current {
                            accent_color()
                        } else {
                            content(0.14)
                        })
                        .child(div().child(session.title.clone()))
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(content(0.6))
                                .child(tags.join(" · ")),
                        ),
                );
            }
            result.push(card.into_any_element());
        }
        if result.is_empty() {
            result.push(
                div()
                    .p_2()
                    .child(tr("No matching working copies"))
                    .into_any_element(),
            );
        }
        if more {
            result.push(
                div()
                    .id("map-more")
                    .role(Role::Button)
                    .cursor_pointer()
                    .p_2()
                    .text_size(px(12.))
                    .child(tr("Show more sessions"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.preview_limit += 40;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        result
    }
}
impl Render for WorktreeSwitcher {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = rows(&self.cwd, self.state.as_ref(), &self.query(cx));
        let preview = self.preview.is_some();
        let empty = !preview && rows.is_empty();
        let rows = if preview { Vec::new() } else { rows };
        let can_create = self.can_create(cx);
        div()
            .id("worktree-switcher")
            .debug_selector(|| "worktree-switcher".into())
            .role(Role::Dialog)
            .aria_label(tr("Working copies"))
            .key_context("WorktreeSwitcher")
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .capture_action(cx.listener(|this, _: &input::Down, _, cx| {
                this.step(1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &input::Up, _, cx| {
                this.step(-1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &input::Submit, _, cx| {
                this.pick(this.active, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &popover::Cancel, _, cx| {
                if !this.creating {
                    cx.emit(Event::Dismissed);
                }
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    if !this.creating {
                        cx.emit(Event::Dismissed);
                    }
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .debug_selector(|| "worktree-switcher-search".into())
                    .h(px(44.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .border_b_1()
                    .border_color(content(0.07))
                    .px_3()
                    .child(icon("search-01", 16.).text_color(content(0.45)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .when(self.creating, |d| d.opacity(0.6))
                            .child(self.search.clone()),
                    ),
            )
            .when(
                self.state.as_ref().is_some_and(|s| !s.worktrees.is_empty())
                    && !self.creating
                    && self.load_error.is_none(),
                |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_between()
                            .px_3()
                            .py_2()
                            .text_size(px(12.))
                            .child(
                                div()
                                    .id("workspace-map")
                                    .role(Role::Button)
                                    .cursor_pointer()
                                    .text_color(accent_color())
                                    .child(if preview {
                                        tr("Back to switcher")
                                    } else {
                                        tr("View workspace map")
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.preview.take().is_none() {
                                            cx.emit(Event::Preview);
                                        }
                                        this.scroll.scroll_to_item(0);
                                        cx.notify();
                                    })),
                            )
                            .when(preview && self.query(cx).is_empty(), |d| {
                                d.child(
                                    div()
                                        .id("map-archives")
                                        .role(Role::Button)
                                        .cursor_pointer()
                                        .child(if self.show_archived {
                                            tr("Hide archived")
                                        } else {
                                            tr("Show archived")
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_archived = !this.show_archived;
                                            cx.notify();
                                        })),
                                )
                            }),
                    )
                },
            )
            .child(
                div()
                    .id("worktree-switcher-list")
                    .role(Role::ListBox)
                    .aria_label(tr("Working copies"))
                    .min_h_0()
                    .max_h(px(314.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .p(px(6.))
                    .flex()
                    .flex_col()
                    .when(self.state.is_none() && self.load_error.is_none(), |d| {
                        d.child(
                            div()
                                .debug_selector(|| "worktree-switcher-loading".into())
                                .flex()
                                .items_center()
                                .gap_2()
                                .p_2()
                                .text_size(px(12.))
                                .text_color(content(0.5))
                                .child(icon("loader", 14.))
                                .child(tr("Loading working copies…")),
                        )
                    })
                    .children(self.preview_groups(cx))
                    .children(rows.into_iter().enumerate().map(|(index, row)| {
                        let selected = if row.all {
                            self.focused.is_none()
                        } else {
                            self.focused
                                .as_ref()
                                .is_some_and(|focus| path_key(&focus.path) == path_key(&row.path))
                        };
                        let is_project = row.path == self.cwd;
                        let all_stats = row.all.then(|| {
                            self.tabs.values().fold(Tabs::default(), |mut all, t| {
                                all.tabs.extend(&t.tabs);
                                all.busy |= t.busy;
                                all
                            })
                        });
                        let stats = if row.all {
                            all_stats.as_ref()
                        } else {
                            self.tabs.get(&path_key(&row.path))
                        };
                        div()
                            .id(("working-copy", index))
                            .debug_selector(|| format!("working-copy-{index}"))
                            .role(Role::ListBoxOption)
                            .aria_label(tr_fmt(
                                "{label} · {detail}",
                                &[("label", &row.label), ("detail", &row.detail)],
                            ))
                            .aria_description(row.path)
                            .aria_selected(selected)
                            .flex_shrink_0()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap_2()
                            .rounded_md()
                            .px_2()
                            .py(px(6.))
                            .text_color(content(1.))
                            .when(self.creating, |d| d.opacity(0.4))
                            .when(!self.creating, |d| d.cursor_pointer())
                            .map(|d| {
                                if self.active == index {
                                    d.bg(content(0.1))
                                } else {
                                    d.hover(|s| s.bg(content(0.05)))
                                }
                            })
                            .child(
                                icon(
                                    if row.all {
                                        "dashboard"
                                    } else if is_project {
                                        "git-branch"
                                    } else {
                                        "folder-tree"
                                    },
                                    14.,
                                )
                                .text_color(content(0.5)),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(12.))
                                            .line_height(px(18.))
                                            .child(row.label),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(10.))
                                            .line_height(px(15.))
                                            .text_color(content(0.4))
                                            .child(row.detail),
                                    ),
                            )
                            .when_some(stats.filter(|s| !s.tabs.is_empty()), |d, stats| {
                                d.child(
                                    div()
                                        .id(("working-copy-stats", index))
                                        .role(Role::Label)
                                        .aria_label(open_tabs_label(stats.tabs.len(), stats.busy))
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .text_size(px(11.))
                                        .text_color(content(0.4))
                                        .when(stats.busy, |d| {
                                            d.child(
                                                div()
                                                    .size(px(6.))
                                                    .rounded_full()
                                                    .bg(accent_color()),
                                            )
                                        })
                                        .child(stats.tabs.len().to_string()),
                                )
                            })
                            .when(selected, |d| {
                                d.child(icon("check", 14.).text_color(content(1.)))
                            })
                            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                if *hovered && !this.creating {
                                    this.active = index;
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| this.pick(index, cx)))
                    }))
                    .when(self.state.is_some() && empty, |d| {
                        d.child(
                            div()
                                .px(px(10.))
                                .py_5()
                                .text_center()
                                .text_size(px(12.))
                                .text_color(content(0.45))
                                .child(tr("No matching working copies")),
                        )
                    }),
            )
            .when_some(
                self.error.clone().or_else(|| self.load_error.clone()),
                |d, error| {
                    d.child(
                        div()
                            .id("worktree-switcher-error")
                            .role(Role::Alert)
                            .px_2()
                            .py_2()
                            .text_size(px(11.))
                            .text_color(gpui::rgb(0xf87171))
                            .child(error),
                    )
                },
            )
            .when(can_create, |d| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .border_t_1()
                        .border_color(content(0.07))
                        .p(px(6.))
                        .child(
                            div()
                                .id("create-sidebar-worktree")
                                .debug_selector(|| "create-sidebar-worktree".into())
                                .role(Role::Button)
                                .aria_label(tr_fmt(
                                    "Create worktree {query}",
                                    &[("query", &self.query(cx))],
                                ))
                                .h(px(36.))
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .rounded_lg()
                                .px(px(10.))
                                .text_size(px(13.))
                                .text_color(content(0.75))
                                .when(self.creating, |d| d.opacity(0.6))
                                .when(!self.creating, |d| {
                                    d.cursor_pointer()
                                        .hover(|s| s.bg(content(0.08)).text_color(content(1.)))
                                })
                                .child(icon(if self.creating { "loader" } else { "plus" }, 16.))
                                .child(tr_fmt(
                                    "Create worktree {query}",
                                    &[("query", &self.query(cx))],
                                ))
                                .on_click(cx.listener(|this, _, _, cx| this.create(cx))),
                        ),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use natsu_core::{git::Worktree, store::Store};
    use std::{
        cell::RefCell,
        rc::Rc,
        sync::{Arc, Mutex},
    };
    fn snapshot() -> Snapshot {
        Snapshot {
            worktrees: vec![
                Worktree {
                    path: "/repo/project".into(),
                    branch: Some("main".into()),
                    main: true,
                    ..Default::default()
                },
                Worktree {
                    path: "/repo/project-worktrees/feature".into(),
                    branch: Some("feature".into()),
                    ..Default::default()
                },
                Worktree {
                    path: "/repo/project-worktrees/detached".into(),
                    head: "123456789abc".into(),
                    ..Default::default()
                },
                Worktree {
                    path: "/repo/project-worktrees/gone".into(),
                    branch: Some("gone".into()),
                    missing: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }
    #[test]
    fn archived_history_matches_the_saved_branch_and_never_reattaches_on_path_reuse() {
        let state = snapshot();
        let mut session = PreviewSession {
            title: "Review".into(),
            provider: "codex".into(),
            project: "/repo/project".into(),
            path: "/repo/project-worktrees/feature/sub".into(),
            archived: true,
            removed: false,
            branch: Some("OLD/topic".into()),
            model: None,
            busy: false,
            waiting: false,
            current: false,
        };
        assert_eq!(session.checkout(&state), Some(1));
        assert!(session.matches("old/topic"));
        assert!(!session.matches("other"));
        session.removed = true;
        assert_eq!(session.checkout(&state), None);
        session.removed = false;
        session.path = "/repo/project-worktrees/gone".into();
        assert_eq!(session.checkout(&state), None);
    }
    #[test]
    fn rows_match_the_react_main_entry_filter_and_detached_names() {
        let state = snapshot();
        let all = rows("/repo/project", Some(&state), "");
        assert_eq!(all.len(), 4);
        assert!(all[0].all);
        assert_eq!(all[0].label, "All checkouts");
        assert_eq!(all[0].detail, "Every checkout · all sessions");
        assert!(!all[1].all);
        assert_eq!(all[1].label, "main");
        assert_eq!(all[1].detail, "Project folder");
        assert_eq!(all[1].path, "/repo/project");
        assert_eq!(all[3].label, "Detached 1234567");
        assert_eq!(rows("/repo/project", Some(&state), "FEATURE").len(), 1);
        assert_eq!(
            rows(
                "/repo/project",
                Some(&state),
                "/repo/project-worktrees/detached"
            )
            .len(),
            1
        );
        assert!(rows("/repo/project", Some(&state), "new-copy").is_empty());
    }
    #[gpui::test]
    fn cached_worktrees_show_before_metadata_and_membership_never_loads_full_settings(
        cx: &mut TestAppContext,
    ) {
        let cwd = "/nonexistent/natsu-cached-worktree-menu";
        let feature = format!("{cwd}-feature");
        crate::git_cache::remember(
            cwd,
            &Snapshot {
                worktrees: vec![
                    Worktree {
                        path: cwd.into(),
                        branch: Some("main".into()),
                        main: true,
                        ..Default::default()
                    },
                    Worktree {
                        path: feature.clone(),
                        branch: Some("feature".into()),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
        );
        let store = Store::open(Path::new(":memory:")).unwrap();
        let session = store.create("codex", cwd).unwrap();
        // Membership remains readable even when full turn metadata cannot be
        // deserialized. The old per-session agent_settings call fails here.
        store
            .save_setting(
                &format!("agent:{}", session.id),
                &serde_json::json!({
                    "worktree_cwd": feature, "turns": "not a turn map"
                })
                .to_string(),
            )
            .unwrap();
        assert!(store.agent_settings(session.id).is_err());
        let view = cx.new(|cx| {
            WorktreeSwitcher::new(
                cwd.into(),
                None,
                vec![TabSession {
                    id: session.id,
                    tab: session.id,
                    cwd: cwd.into(),
                    workspace: None,
                    busy: true,
                }],
                vec![session.id],
                Arc::new(Mutex::new(store)),
                cx,
            )
        });
        view.update(cx, |view, _| {
            assert_eq!(rows(cwd, view.state.as_ref(), "").len(), 3);
            assert_eq!(view.tabs[&path_key(cwd)].tabs.len(), 1);
        });
        cx.run_until_parked();
        view.update(cx, |view, _| {
            assert!(
                view.state.is_some(),
                "a Git refresh failure keeps the cached worktrees"
            );
            assert!(
                view.error.is_none(),
                "membership needs no full agent settings"
            );
            assert_eq!(view.tabs[&path_key(&feature)].tabs.len(), 1);
            assert!(view.tabs[&path_key(&feature)].busy);
        });
    }
    #[test]
    fn cleared_membership_moves_cached_tab_counts_back_to_project_folder() {
        let sessions = vec![TabSession {
            id: 1,
            tab: 1,
            cwd: "/repo-feature".into(),
            workspace: None,
            busy: false,
        }];
        assert!(tab_stats(&sessions, None, "/repo").contains_key("/repo-feature"));
        let paths = HashMap::from([(1, None)]);
        let tabs = tab_stats(&sessions, Some(&paths), "/repo");
        assert!(tabs.contains_key("/repo"));
        assert!(!tabs.contains_key("/repo-feature"));
        let mut pinned = sessions;
        pinned[0].workspace = Some("/repo-selected".into());
        for paths in [None, Some(&paths)] {
            let tabs = tab_stats(&pinned, paths, "/repo");
            assert!(tabs.contains_key("/repo-selected"));
            assert!(!tabs.contains_key("/repo-feature"));
            assert!(!tabs.contains_key("/repo"));
        }
    }
    #[gpui::test]
    fn search_keyboard_selection_and_create_footer_match_the_flyout(cx: &mut TestAppContext) {
        cx.update(input::bind);
        let store = Arc::new(Mutex::new(Store::open(Path::new(":memory:")).unwrap()));
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| {
                    WorktreeSwitcher::new(
                        "/repo/project".into(),
                        Some(WorktreeFocus {
                            path: "/repo/project-worktrees/feature".into(),
                            branch: Some("feature".into()),
                        }),
                        Vec::new(),
                        Vec::new(),
                        store,
                        cx,
                    )
                })
            })
            .unwrap()
        });
        let picked = Rc::new(RefCell::new(Vec::new()));
        let target = picked.clone();
        let entity = window
            .update(cx, |view, w, cx| {
                w.focus(&view.focus(cx), cx);
                cx.entity()
            })
            .unwrap();
        let _subscription = cx.update(|cx| {
            cx.subscribe(&entity, move |_, event, cx| {
                if let Event::Selected(focus) = event {
                    target.borrow_mut().push(focus.clone());
                }
                let _ = cx;
            })
        });
        cx.run_until_parked();
        window
            .update(cx, |view, _, cx| {
                view.state = Some(snapshot());
                view.load_error = None;
                view.error = None;
                cx.notify();
            })
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        assert_eq!(
            visual
                .debug_bounds("worktree-switcher-search")
                .unwrap()
                .size
                .height,
            px(44.)
        );
        assert_eq!(
            visual.debug_bounds("working-copy-1").unwrap().size.height,
            px(45.)
        );
        visual.simulate_input("Detached");
        visual.run_until_parked();
        assert!(visual.debug_bounds("working-copy-1").is_none());
        visual.simulate_keystrokes("enter");
        visual.run_until_parked();
        assert_eq!(
            picked.borrow().as_slice(),
            [Some(WorktreeFocus {
                path: "/repo/project-worktrees/detached".into(),
                branch: None
            })]
        );
        visual.simulate_keystrokes(&crate::test_keys::chord("cmd-a"));
        visual.simulate_input("new-copy");
        visual.run_until_parked();
        assert!(visual.debug_bounds("create-sidebar-worktree").is_some());
    }
}
