//! The composer's searchable BranchPicker and existing-worktree list.
use crate::{input, popover, theme::*};
use gpui::{
    AnyElement, Context, Entity, EventEmitter, FocusHandle, Focusable, Role, Subscription, Window,
    div, prelude::*, px,
};
use natsu_core::git::{self, Snapshot};
use natsu_core::i18n::{tr, tr_fmt};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Branch,
    Base,
    Worktree,
}

pub(crate) enum Picked {
    Changed,
    Base(String),
    Worktree(String),
    Dismissed,
}
pub(crate) struct GitPicker {
    cwd: PathBuf,
    mode: Mode,
    selected: Option<String>,
    state: Option<Snapshot>,
    current_worktrees: HashSet<String>,
    canonical_resolved: bool,
    search: Entity<input::Input>,
    active: usize,
    busy: bool,
    existing_only: bool,
    error: Option<String>,
    dialog_focus: FocusHandle,
    _changed: Subscription,
}

fn resolve_current_worktrees(cwd: &Path, worktrees: &[git::Worktree]) -> HashSet<String> {
    if worktrees.is_empty() {
        return HashSet::new();
    }
    let Ok(canonical_cwd) = std::fs::canonicalize(cwd) else {
        return HashSet::new();
    };
    worktrees
        .iter()
        .filter(|tree| {
            std::fs::canonicalize(&tree.path)
                .ok()
                .is_some_and(|path| path == canonical_cwd)
        })
        .map(|tree| tree.path.clone())
        .collect()
}
#[derive(Clone)]
enum Choice {
    Branch(git::Branch),
    Create(String),
    Worktree(git::Worktree),
}
impl EventEmitter<Picked> for GitPicker {}
impl GitPicker {
    pub(crate) fn new(
        cwd: PathBuf,
        mode: Mode,
        selected: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| {
            input::Input::field(
                if mode == Mode::Worktree {
                    tr("Search working copies")
                } else {
                    tr("Search branches")
                },
                if mode == Mode::Worktree {
                    tr("Search working copies…")
                } else {
                    tr("Search branches…")
                },
                content(0.4),
                cx,
            )
        });
        let changed = cx.subscribe(&search, |this, _, _: &input::Changed, cx| {
            this.active = 0;
            cx.notify();
        });
        let state = crate::git_cache::get(&cwd.to_string_lossy());
        let cached_worktrees = state.as_ref().map(|state| state.worktrees.clone());
        let load_cwd = cwd.clone();
        let work = cx.background_executor().spawn(async move {
            match crate::git_cache::load(&load_cwd) {
                Ok(state) => {
                    let current_worktrees = resolve_current_worktrees(&load_cwd, &state.worktrees);
                    (Ok(state), current_worktrees)
                }
                Err(error) => {
                    let current_worktrees = cached_worktrees
                        .as_deref()
                        .map(|worktrees| resolve_current_worktrees(&load_cwd, worktrees))
                        .unwrap_or_default();
                    (Err(error), current_worktrees)
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let (result, current_worktrees) = work.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(state) => this.state = Some(state),
                    Err(error) => this.error = Some(error),
                }
                this.current_worktrees = current_worktrees;
                this.canonical_resolved = true;
                cx.notify();
            });
        })
        .detach();
        Self {
            cwd,
            mode,
            selected,
            state,
            current_worktrees: HashSet::new(),
            canonical_resolved: false,
            search,
            active: 0,
            busy: false,
            existing_only: false,
            error: None,
            dialog_focus: cx.focus_handle(),
            _changed: changed,
        }
    }
    pub(crate) fn focus(&self, cx: &gpui::App) -> FocusHandle {
        self.search.focus_handle(cx)
    }
    pub(crate) fn mode(&self) -> Mode {
        self.mode
    }
    /// WorkspacePicker's submenu contains available linked copies; the parent
    /// already offers the project folder through Current checkout.
    pub(crate) fn existing_worktrees(mut self) -> Self {
        self.existing_only = true;
        self
    }
    fn is_worktree_selected(&self, tree: &git::Worktree) -> bool {
        if self.existing_only {
            self.selected.as_deref().is_some_and(|path| {
                natsu_core::files::path_key(path) == natsu_core::files::path_key(&tree.path)
            })
        } else if self.canonical_resolved {
            self.current_worktrees.contains(&tree.path)
        } else {
            natsu_core::files::path_key(&self.cwd.to_string_lossy())
                == natsu_core::files::path_key(&tree.path)
        }
    }
    fn choices(&self, cx: &gpui::App) -> Vec<Choice> {
        let query = self.search.read(cx).content.trim().to_owned();
        let needle = query.to_lowercase();
        let Some(state) = &self.state else {
            return Vec::new();
        };
        if self.mode == Mode::Worktree {
            return state
                .worktrees
                .iter()
                .filter(|tree| !self.existing_only || (!tree.main && !tree.missing))
                .filter(|tree| {
                    format!(
                        "{} {}",
                        tree.branch.as_deref().unwrap_or("detached"),
                        tree.path
                    )
                    .to_lowercase()
                    .contains(&needle)
                })
                .cloned()
                .map(Choice::Worktree)
                .collect();
        }
        let mut choices: Vec<_> = state
            .branches
            .iter()
            .filter(|branch| {
                format!("{} {}", branch.name, branch.remote.as_deref().unwrap_or(""))
                    .to_lowercase()
                    .contains(&needle)
            })
            .cloned()
            .map(Choice::Branch)
            .collect();
        if self.mode == Mode::Branch
            && !query.is_empty()
            && !state
                .branches
                .iter()
                .any(|b| b.remote.is_none() && b.name == query)
        {
            choices.push(Choice::Create(query));
        }
        choices
    }
    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.active = self
            .active
            .saturating_add_signed(delta)
            .min(self.choices(cx).len().saturating_sub(1));
        cx.notify();
    }
    fn pick(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(choice) = self.choices(cx).get(ix).cloned() else {
            return;
        };
        match choice {
            Choice::Worktree(tree) => {
                if !tree.missing {
                    cx.emit(Picked::Worktree(tree.path));
                }
            }
            Choice::Branch(branch) if self.mode == Mode::Base => {
                cx.emit(Picked::Base(
                    branch.remote.map_or(branch.name.clone(), |remote| {
                        format!("{remote}/{}", branch.name)
                    }),
                ));
            }
            Choice::Branch(branch)
                if branch.remote.is_none()
                    && self.state.as_ref().and_then(|s| s.current.as_ref())
                        == Some(&branch.name) =>
            {
                cx.emit(Picked::Dismissed)
            }
            choice => {
                self.busy = true;
                self.error = None;
                let cwd = self.cwd.clone();
                let work = cx.background_executor().spawn(async move {
                    match choice {
                        Choice::Branch(branch) => git::checkout(&cwd, &branch),
                        Choice::Create(name) => git::create_branch(&cwd, &name),
                        _ => unreachable!(),
                    }
                });
                cx.spawn(async move |this, cx| {
                    let result = work.await;
                    let _ = this.update(cx, |this, cx| {
                        this.busy = false;
                        match result {
                            Ok(()) => cx.emit(Picked::Changed),
                            Err(error) => this.error = Some(error),
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }
}
impl gpui::Render for GitPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let choices = self.choices(cx);
        let empty = choices.is_empty();
        let rows: Vec<AnyElement> = choices
            .into_iter()
            .enumerate()
            .map(|(ix, choice)| {
                let (label, detail, selected, disabled, path) = match choice {
                    Choice::Branch(branch) => {
                        let full = branch
                            .remote
                            .as_ref()
                            .map_or(branch.name.clone(), |r| format!("{r}/{}", branch.name));
                        let selected = if self.mode == Mode::Base {
                            self.selected.as_ref() == Some(&full)
                        } else {
                            branch.remote.is_none()
                                && self.state.as_ref().and_then(|s| s.current.as_ref())
                                    == Some(&branch.name)
                        };
                        (branch.name, branch.remote, selected, false, "git-branch")
                    }
                    Choice::Create(name) => (
                        tr_fmt("Create branch ‘{name}’", &[("name", &name)]),
                        None,
                        false,
                        false,
                        "plus",
                    ),
                    Choice::Worktree(tree) => {
                        let selected = self.is_worktree_selected(&tree);
                        (
                            tree.branch.unwrap_or_else(|| {
                                tr_fmt(
                                    "Detached {head}",
                                    &[("head", &tree.head.chars().take(7).collect::<String>())],
                                )
                            }),
                            Some(if tree.main {
                                tr("Project folder").into()
                            } else {
                                tree.path
                            }),
                            selected,
                            tree.missing,
                            if tree.main {
                                "git-branch"
                            } else {
                                "folder-tree"
                            },
                        )
                    }
                };
                div()
                    .id(("git-option", ix))
                    .debug_selector(move || format!("git-option-{ix}"))
                    .role(Role::ListBoxOption)
                    .aria_label(label.clone())
                    .aria_selected(selected)
                    .flex_shrink_0()
                    .min_h(px(32.))
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_color(content(if disabled || self.busy { 0.35 } else { 0.9 }))
                    .when(ix == self.active, |d| d.bg(content(0.08)))
                    .child(icon(path, 14.).text_color(content(0.5)))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(div().truncate().text_size(px(12.)).child(label))
                            .when_some(detail, |d, detail| {
                                d.child(
                                    div()
                                        .truncate()
                                        .text_size(px(10.))
                                        .text_color(content(0.4))
                                        .child(detail),
                                )
                            }),
                    )
                    .when(selected, |d| d.child(icon("check-2", 14.)))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered {
                            this.active = ix;
                            cx.notify();
                        }
                    }))
                    .tab_index(0)
                    .focus_visible(crate::theme::focus_ring)
                    .on_click(cx.listener(move |this, _, _, cx| this.pick(ix, cx)))
                    .into_any_element()
            })
            .collect();
        let existing_only = self.existing_only;
        let label = if existing_only {
            tr("Existing worktrees")
        } else if self.mode == Mode::Worktree {
            tr("Working copies")
        } else if self.mode == Mode::Base {
            tr("Worktree base branch")
        } else {
            tr("Branches")
        };
        crate::modal::dialog_shell("git-picker", label, &self.dialog_focus)
            .debug_selector(move || {
                if existing_only {
                    "existing-worktrees-submenu".into()
                } else {
                    "git-picker".into()
                }
            })
            .key_context("GitPicker")
            .w_full()
            .when(!existing_only, |d| d.h_full())
            .when(existing_only, |d| d.max_h(px(320.)))
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .capture_action(cx.listener(|this, _: &input::Left, window, cx| {
                if this.existing_only && this.search.read(cx).content.is_empty() {
                    window.dispatch_action(Box::new(popover::CloseSubmenu), cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &input::Up, _, cx| {
                this.step(-1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &input::Down, _, cx| {
                this.step(1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &input::Submit, _, cx| {
                this.pick(this.active, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|_, _: &popover::Cancel, _, cx| {
                cx.emit(Picked::Dismissed);
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(|_, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.emit(Picked::Dismissed);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex_shrink_0()
                    .h(px(36.))
                    .px(px(12.))
                    .border_b_1()
                    .border_color(content(0.07))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon("search", 14.).text_color(content(0.4)))
                    .child(div().flex_1().min_w_0().child(self.search.clone())),
            )
            .child(
                div()
                    .id("git-choices")
                    .role(Role::ListBox)
                    .aria_label(tr("Working copy options"))
                    .when(!existing_only, |d| d.flex_1())
                    .when(existing_only, |d| d.max_h(px(284.)))
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(4.))
                    .flex()
                    .flex_col()
                    .children(rows)
                    .when(empty, |d| {
                        d.child(
                            div()
                                .p(px(12.))
                                .text_size(px(12.))
                                .text_color(content(0.45))
                                .child(if self.state.is_none() && self.error.is_none() {
                                    tr("Loading…")
                                } else if existing_only
                                    && self.search.read(cx).content.trim().is_empty()
                                {
                                    tr("No existing worktrees")
                                } else {
                                    tr("No matches")
                                }),
                        )
                    }),
            )
            .when(self.mode == Mode::Branch, |d| {
                d.child(
                    div()
                        .px(px(12.))
                        .py(px(6.))
                        .text_size(px(10.))
                        .text_color(content(0.4))
                        .child(tr("Type a new name to create a branch")),
                )
            })
            .when_some(self.error.clone(), |d, error| {
                d.child(
                    div()
                        .p(px(10.))
                        .text_size(px(11.))
                        .text_color(gpui::rgb(0xf87171))
                        .child(error),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn all_picker_modes_start_with_cached_choices_and_keep_them_after_refresh_failure(
        cx: &mut TestAppContext,
    ) {
        let cwd = "/nonexistent/natsu-cached-git-picker";
        crate::git_cache::remember(
            cwd,
            &Snapshot {
                current: Some("main".into()),
                branches: vec![
                    git::Branch {
                        name: "main".into(),
                        remote: None,
                    },
                    git::Branch {
                        name: "feature".into(),
                        remote: None,
                    },
                ],
                worktrees: vec![git::Worktree {
                    path: cwd.into(),
                    branch: Some("main".into()),
                    main: true,
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        let pickers: Vec<_> = [Mode::Branch, Mode::Base, Mode::Worktree]
            .into_iter()
            .map(|mode| {
                let picker = cx.new(|cx| GitPicker::new(cwd.into(), mode, None, cx));
                picker.update(cx, |view, cx| {
                    assert!(
                        view.state.is_some(),
                        "choices are available before any background work"
                    );
                    assert_eq!(
                        view.choices(cx).len(),
                        if mode == Mode::Worktree { 1 } else { 2 }
                    );
                });
                picker
            })
            .collect();
        cx.run_until_parked();
        for picker in pickers {
            picker.update(cx, |view, cx| {
                assert!(view.error.is_some());
                assert!(
                    !view.choices(cx).is_empty(),
                    "a failed refresh retains usable choices"
                );
            });
        }
        assert!(crate::git_cache::get(cwd).is_some());
    }

    fn temp_test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "natsu-git-picker-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn resolve_current_worktrees_handles_missing_and_real_paths() {
        let root = temp_test_dir("missing-and-real");
        let real_wt = root.join("real");
        let other_wt = root.join("other");
        let missing_wt = root.join("missing");
        std::fs::create_dir_all(&real_wt).unwrap();
        std::fs::create_dir_all(&other_wt).unwrap();

        let worktrees = vec![
            git::Worktree {
                path: real_wt.to_string_lossy().into_owned(),
                branch: Some("main".into()),
                main: true,
                ..Default::default()
            },
            git::Worktree {
                path: other_wt.to_string_lossy().into_owned(),
                branch: Some("feature".into()),
                ..Default::default()
            },
            git::Worktree {
                path: missing_wt.to_string_lossy().into_owned(),
                branch: Some("gone".into()),
                missing: true,
                ..Default::default()
            },
        ];

        let missing_cwd = root.join("deleted-cwd");
        assert!(resolve_current_worktrees(&missing_cwd, &worktrees).is_empty());

        let resolved = resolve_current_worktrees(&real_wt, &worktrees);
        assert_eq!(resolved.len(), 1);
        assert!(resolved.contains(&real_wt.to_string_lossy().into_owned()));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn resolve_current_worktrees_matches_symlinked_cwd() {
        let root = temp_test_dir("symlink-helper");
        let real_wt = root.join("real");
        let other_wt = root.join("other");
        let link_cwd = root.join("link");
        std::fs::create_dir_all(&real_wt).unwrap();
        std::fs::create_dir_all(&other_wt).unwrap();
        std::os::unix::fs::symlink(&real_wt, &link_cwd).unwrap();

        let worktrees = vec![
            git::Worktree {
                path: real_wt.to_string_lossy().into_owned(),
                branch: Some("main".into()),
                main: true,
                ..Default::default()
            },
            git::Worktree {
                path: other_wt.to_string_lossy().into_owned(),
                branch: Some("feature".into()),
                ..Default::default()
            },
        ];

        let resolved = resolve_current_worktrees(&link_cwd, &worktrees);
        assert_eq!(resolved.len(), 1);
        assert!(resolved.contains(&real_wt.to_string_lossy().into_owned()));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[gpui::test]
    fn worktree_picker_precomputes_canonical_selection_and_handles_refresh_failure(
        cx: &mut TestAppContext,
    ) {
        let root = temp_test_dir("picker-refresh-fallback");
        let real_wt = root.join("real");
        let other_wt = root.join("other");
        let missing_wt = root.join("missing");
        std::fs::create_dir_all(&real_wt).unwrap();
        std::fs::create_dir_all(&other_wt).unwrap();

        #[cfg(unix)]
        let cwd = {
            let link = root.join("link");
            std::os::unix::fs::symlink(&real_wt, &link).unwrap();
            link
        };
        #[cfg(not(unix))]
        let cwd = real_wt.clone();

        let real_tree = git::Worktree {
            path: real_wt.to_string_lossy().into_owned(),
            branch: Some("main".into()),
            main: true,
            ..Default::default()
        };
        let other_tree = git::Worktree {
            path: other_wt.to_string_lossy().into_owned(),
            branch: Some("feature".into()),
            ..Default::default()
        };
        let missing_tree = git::Worktree {
            path: missing_wt.to_string_lossy().into_owned(),
            branch: Some("gone".into()),
            missing: true,
            ..Default::default()
        };

        let cwd_str = cwd.to_string_lossy().into_owned();
        crate::git_cache::remember(
            &cwd_str,
            &Snapshot {
                current: Some("main".into()),
                worktrees: vec![real_tree.clone(), other_tree.clone(), missing_tree.clone()],
                ..Default::default()
            },
        );

        let window = cx.add_window(|_, cx| GitPicker::new(cwd.clone(), Mode::Worktree, None, cx));
        let picker = window.root(cx).unwrap();

        picker.read_with(cx, |view, _| {
            assert!(!view.existing_only);
            assert!(!view.canonical_resolved);
            assert!(view.current_worktrees.is_empty());
            #[cfg(unix)]
            assert!(
                !view.is_worktree_selected(&real_tree),
                "symlink cwd falls back to pure in-memory path_key before background resolution"
            );
            #[cfg(not(unix))]
            assert!(view.is_worktree_selected(&real_tree));
            assert!(!view.is_worktree_selected(&other_tree));
        });

        let visual = gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();

        picker.read_with(&visual, |view, _| {
            assert!(
                view.error.is_some(),
                "non-git temp dir triggers refresh failure"
            );
            assert!(view.canonical_resolved);
            assert!(view.current_worktrees.contains(&real_tree.path));
            assert!(!view.current_worktrees.contains(&other_tree.path));
            assert!(!view.current_worktrees.contains(&missing_tree.path));
            assert!(view.is_worktree_selected(&real_tree));
            assert!(!view.is_worktree_selected(&other_tree));
            assert!(!view.is_worktree_selected(&missing_tree));
        });

        let _ = std::fs::remove_dir_all(&root);
    }

    #[gpui::test]
    fn worktree_picker_degrades_safely_when_cwd_is_missing(cx: &mut TestAppContext) {
        let cwd = "/nonexistent/natsu-missing-worktree-picker";
        let tree = git::Worktree {
            path: cwd.into(),
            branch: Some("main".into()),
            main: true,
            ..Default::default()
        };
        crate::git_cache::remember(
            cwd,
            &Snapshot {
                current: Some("main".into()),
                worktrees: vec![tree.clone()],
                ..Default::default()
            },
        );

        let window = cx.add_window(|_, cx| GitPicker::new(cwd.into(), Mode::Worktree, None, cx));
        let picker = window.root(cx).unwrap();

        picker.read_with(cx, |view, _| {
            assert!(!view.canonical_resolved);
            assert!(
                view.is_worktree_selected(&tree),
                "first frame uses pure in-memory path_key before canonical resolution"
            );
        });

        let visual = gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();

        picker.read_with(&visual, |view, _| {
            assert!(view.error.is_some());
            assert!(view.canonical_resolved);
            assert!(view.current_worktrees.is_empty());
            assert!(
                !view.is_worktree_selected(&tree),
                "missing cwd resolves to unselected without panicking"
            );
        });
    }
}
