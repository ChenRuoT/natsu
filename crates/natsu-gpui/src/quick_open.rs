//! Cmd+P's project-file search and `>` command palette.
use crate::{input, theme::*};
use gpui::{
    Context, Entity, EventEmitter, FocusHandle, Focusable, Role, Subscription, Window, div,
    prelude::*, px,
};
use natsu_core::i18n::tr;
use natsu_core::{composer, files::ProjectFile};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy)]
pub(crate) enum Command {
    New,
    Project,
    Model,
    Settings,
    Sidebar,
    Panel,
    Terminal,
    Layout,
    WorkspaceStyle,
    FocusMainContent,
    Plan,
    Operator,
    Orchestrator,
}
pub(crate) const LAYOUT_SHORTCUT: &str = if cfg!(target_os = "macos") {
    "⌘⇧L"
} else {
    "Ctrl+Shift+L"
};
pub(crate) const FOCUS_MAIN_SHORTCUT: &str = if cfg!(target_os = "macos") {
    "⌘⌥M"
} else {
    "Ctrl+Alt+M"
};

pub(crate) fn layout_target(classic: bool) -> &'static str {
    if classic {
        tr("Switch to Focused layout")
    } else {
        tr("Switch to Classic layout")
    }
}

const COMMANDS: &[(Command, &str, &str)] = &[
    (Command::New, "New conversation", "⌘N"),
    (Command::Project, "Open project", "⌘O"),
    (Command::Model, "Switch model", "⌘."),
    (Command::Settings, "Open settings", "⌘,"),
    (Command::Sidebar, "Toggle sidebar", "⌘B"),
    (Command::Panel, "Toggle files and changes", "⌘⇧B"),
    (Command::Terminal, "Toggle terminal", "⌘J"),
    (Command::Layout, "Switch workspace layout", LAYOUT_SHORTCUT),
    (
        Command::WorkspaceStyle,
        "Switch rounded or boxy workspace",
        "⌘⌥L",
    ),
    (
        Command::FocusMainContent,
        "Focus main content",
        FOCUS_MAIN_SHORTCUT,
    ),
    (Command::Plan, "Toggle Plan mode", ""),
    (Command::Operator, "Toggle Operator", ""),
    (Command::Orchestrator, "Toggle Orchestrator", ""),
];
pub(crate) enum Picked {
    File(String),
    Command(Command),
    Dismiss,
}
#[derive(Clone)]
struct Row {
    label: String,
    detail: String,
    path: Option<String>,
    command: Option<Command>,
}
pub(crate) struct QuickOpen {
    classic: bool,
    pub(crate) search: Entity<input::Input>,
    files: Vec<ProjectFile>,
    rows: Vec<Row>,
    active: usize,
    scroll: gpui::ScrollHandle,
    loading: bool,
    error: Option<String>,
    cancel: Arc<AtomicBool>,
    dialog_focus: FocusHandle,
    _changed: Subscription,
}
impl EventEmitter<Picked> for QuickOpen {}
impl Focusable for QuickOpen {
    fn focus_handle(&self, cx: &gpui::App) -> FocusHandle {
        self.search.focus_handle(cx)
    }
}
impl Drop for QuickOpen {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
impl QuickOpen {
    pub(crate) fn new(cwd: String, palette: bool, classic: bool, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            input::Input::field(
                tr("Go to file or run a command"),
                tr("Search files by name…  (> for commands)"),
                content(0.35),
                cx,
            )
        });
        if palette {
            search.update(cx, |input, cx| input.set_text(">".into(), cx));
        }
        let changed = cx.subscribe(&search, |this, _, _: &input::Changed, cx| {
            this.active = 0;
            this.rank(cx);
            cx.notify();
        });
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let work = cx.background_executor().spawn(async move {
            natsu_core::files::list_project_files_sync_cancellable(&cwd, Some(&flag))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(files) => this.files = files,
                    Err(e) => this.error = Some(e),
                };
                this.rank(cx);
                cx.notify();
            });
        })
        .detach();
        let mut this = Self {
            classic,
            search,
            files: Vec::new(),
            rows: Vec::new(),
            active: 0,
            scroll: gpui::ScrollHandle::new(),
            loading: true,
            error: None,
            cancel,
            dialog_focus: cx.focus_handle(),
            _changed: changed,
        };
        this.rank(cx);
        this
    }
    pub(crate) fn set_classic(&mut self, classic: bool, cx: &mut Context<Self>) {
        if self.classic != classic {
            self.classic = classic;
            self.rank(cx);
            cx.notify();
        }
    }
    fn rank(&mut self, cx: &gpui::App) {
        let query = self.search.read(cx).content.trim();
        self.rows = if let Some(query) = query.strip_prefix('>') {
            let mut commands: Vec<_> = COMMANDS
                .iter()
                .filter_map(|(command, label, hint)| {
                    let display = match command {
                        Command::Layout => layout_target(self.classic),
                        _ => tr(label),
                    };
                    let score = composer::score(query.trim(), label).or_else(|| {
                        if matches!(command, Command::Layout) {
                            composer::score(query.trim(), display)
                        } else {
                            None
                        }
                    });
                    score.map(|score| {
                        (
                            score,
                            Row {
                                label: display.into(),
                                detail: if cfg!(target_os = "macos") {
                                    (*hint).into()
                                } else {
                                    hint.replace('⌘', "Ctrl+").replace('⇧', "Shift+")
                                },
                                path: None,
                                command: Some(*command),
                            },
                        )
                    })
                })
                .collect();
            commands.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
            commands.into_iter().map(|(_, row)| row).collect()
        } else {
            composer::rank_files(&self.files, query, 80)
                .into_iter()
                .map(|file| Row {
                    label: file.name.clone(),
                    detail: file.relative.clone(),
                    path: Some(file.path.clone()),
                    command: None,
                })
                .collect()
        };
        self.active = self.active.min(self.rows.len().saturating_sub(1));
        self.scroll.scroll_to_item(self.active);
    }
    pub(crate) fn set_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.error = error;
        cx.notify();
    }
    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if !self.rows.is_empty() {
            self.active =
                (self.active as isize + delta).rem_euclid(self.rows.len() as isize) as usize;
            self.scroll.scroll_to_item(self.active);
            cx.notify();
        }
    }
    fn pick(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.search.read(cx).is_composing() {
            return;
        }
        if let Some(row) = self.rows.get(ix) {
            if let Some(path) = &row.path {
                cx.emit(Picked::File(path.clone()));
            } else if let Some(command) = row.command {
                cx.emit(Picked::Command(command));
            }
        }
    }
}
#[cfg(test)]
#[gpui::test]
fn layout_command_names_the_target_and_tracks_changes(cx: &mut gpui::TestAppContext) {
    let cwd = std::env::temp_dir().join("natsu-test-missing-palette-root");
    let picker = cx.new(|cx| QuickOpen::new(cwd.to_string_lossy().into_owned(), true, false, cx));
    picker.update(cx, |picker, cx| {
        for (classic, target) in [
            (false, "Switch to Classic layout"),
            (true, "Switch to Focused layout"),
        ] {
            picker.set_classic(classic, cx);
            for query in ["layout", "Switch workspace layout", tr(target)] {
                picker
                    .search
                    .update(cx, |input, cx| input.set_text(format!(">{query}"), cx));
                picker.rank(cx);
                let row = picker
                    .rows
                    .iter()
                    .find(|r| matches!(r.command, Some(Command::Layout)))
                    .unwrap();
                assert_eq!(row.label, tr(target));
                assert_eq!(row.detail, LAYOUT_SHORTCUT);
            }
        }
    });
}

impl Render for QuickOpen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .map(|(ix, row)| {
                div()
                    .id(("quick-open-row", ix))
                    .role(Role::ListItem)
                    .aria_label(row.detail.clone())
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .flex()
                    .gap_2p5()
                    .items_center()
                    .bg(if self.active == ix {
                        content(0.1)
                    } else {
                        content(0.)
                    })
                    .hover(|s| s.bg(content(0.07)))
                    .child(if row.path.is_some() {
                        crate::file_icons::file_type_icon(&row.label, false, false, 18.)
                    } else {
                        icon("sparkles", 16.).into_any_element()
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(13.))
                            .child(div().truncate().child(row.label.clone()))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(content(0.4))
                                    .truncate()
                                    .child(row.detail.clone()),
                            ),
                    )
                    .tab_index(0)
                    .focus_visible(crate::theme::focus_ring)
                    .on_click(cx.listener(move |this, _, _, cx| this.pick(ix, cx)))
                    .into_any_element()
            })
            .collect();
        crate::modal::dialog_shell(
            "quick-open",
            tr("Go to file or run a command"),
            &self.dialog_focus,
        )
        .w_full()
        .flex()
        .flex_col()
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
        .on_action(cx.listener(|_, _: &crate::shell::DismissMenu, _, cx| {
            cx.emit(Picked::Dismiss);
            cx.stop_propagation();
        }))
        .child(
            div()
                .px_4()
                .py_3()
                .border_b_1()
                .border_color(content(0.08))
                .flex()
                .items_center()
                .gap_2p5()
                .child(icon("search", 16.).text_color(content(0.5)))
                .child(div().flex_1().min_w_0().child(self.search.clone())),
        )
        .when(!self.rows.is_empty(), |d| {
            d.when_some(self.error.clone(), |d, error| {
                d.child(
                    live_alert("quick-open-error")
                        .debug_selector(|| "quick-open-error".into())
                        .aria_label(error.clone())
                        .px_4()
                        .py_1p5()
                        .border_b_1()
                        .border_color(content(0.08))
                        .text_size(px(12.))
                        .text_color(content(0.85))
                        .child(error),
                )
            })
        })
        .child(
            div()
                .id("quick-open-results")
                .role(Role::ListBox)
                .aria_label(tr("Results"))
                .p_1p5()
                .max_h(px(380.))
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .children(rows)
                .when(self.rows.is_empty(), |d| {
                    let is_error = !self.loading && self.error.is_some();
                    let message = if self.loading {
                        tr("Loading project files…").to_owned()
                    } else {
                        self.error
                            .clone()
                            .unwrap_or_else(|| tr("No results").into())
                    };
                    d.child(
                        live_region(
                            if is_error {
                                "quick-open-empty-error"
                            } else {
                                "quick-open-empty-status"
                            },
                            is_error,
                        )
                        .aria_label(message.clone())
                        .px_3()
                        .py_6()
                        .text_size(px(13.))
                        .text_color(content(0.45))
                        .child(message),
                    )
                }),
        )
        .child(
            div()
                .px_4()
                .py_2()
                .border_t_1()
                .border_color(content(0.07))
                .text_size(px(10.))
                .text_color(content(0.35))
                .child(tr("↑ ↓ navigate    ↵ open    Esc close    > commands")),
        )
    }
}
